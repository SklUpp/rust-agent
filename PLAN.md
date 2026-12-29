# План A–E: чистый минимальный стек `~/rust-agent`

Источник: задача владельца от 2026-12-29 (ATT). Роль: старший Rust/Android-инженер репозитория.
Цель этой ветки работ: довести стек до чистого, точного и самодостаточного минимума (блоки A–E), после чего агент через CLI сможет сам дорабатывать свой репозиторий по `AGENTS.md` и `PLAN.md`.

## Жёсткие правила

1. Никакой лишней обвязки сверх перечисленных пунктов (НЕ добавлять `evalgate`, `StopGate`, `VerificationRecord`, `DiscoveryProbe`, `displays[]`, `ZIP`, `Sidecar`).
2. `aragent-engine` остаётся 100% переносимым: 0 зависимостей на Android/JNI/HTTP/SQLite/gix/rmcp/russh/omp-*; после блока A — 0 `std::fs` в production-коде `aragent-engine/src/`.
3. Криптография строго `rustls-no-provider` + `ring`; Android `.so` строго `panic = "unwind"`, `opt-level = 3`, `strip`, 16 KB ELF alignment.
4. Идти строго по блокам A → B → C → D → E. Один подпункт = один атомарный коммит + двойное саморевью. После каждого блока — короткий отчёт и остановка на гейте (CI должен быть зелёным).
5. Локальные проверки в Termux: `rustfmt --check`, `ktlint --editorconfig .editorconfig`, `python3 scripts/gen-protocol-dto.py --check`, `python3 scripts/enumerate-contracts.py --check`, `python3 .github/scripts/check-docs.py`, `git diff --check`. На Linux-хосте с тулчейном дополнительно `cargo test --locked` и `cargo clippy --locked`.

Статус аудита на момент записи (HEAD `2d5b7885` + гейт `fd2dd194`): ничего в A/B полностью не DONE. Ближайшее: disjoint-разбор usage, live usage на `assistant.message`, android-хост переключает `android-grammars`, `std::fs` в движке ещё есть, `core-grammars` в `aragent-engine/Cargo.toml` ещё не переключён.

---

## БЛОК A — Точные токены (без `cache_write`), `step_index`, `TurnSummary` и чистый фундамент (Rust)

### A.1 Учёт токенов без `cache_write`
Файлы: `aragent-android/src/router/sse/usage.rs`, `aragent-engine/src/ports/folds.rs`, `domain.rs`.

- В `usage.rs`: свести вход к двум непересекающимся полям — `input_tokens` (uncached, включая любой `cache_write`/`cache_creation`, если провайдер его шлёт) и `cache_read_tokens`. Инвариант на любом провайдере: `total_prompt = input_tokens + cache_read_tokens`.
- В `ports/folds.rs`: при чтении старых `.jsonl` с `cache_write_tokens` складывать его в `input_tokens` для обратной совместимости.
- Починить `ContextUsage` на `last_usage`: `used_tokens = input_tokens + cache_read_tokens`.

### A.2 Авторитетный `TurnSummary` и `step_index` из движка
Файлы: `domain.rs`, `session_actor.rs`, `turn_loop.rs`, `ports/folds.rs`, `protocol.rs`.

- Добавить `step_index: u32` (1-based порядковый номер LLM-запроса внутри `turn_id`) в события `assistant.message`, `tool.started`, `tool.result` (опционально при десериализации старых журналов).
- Накапливать `TurnSummary` (суммы `input_tokens`, `output_tokens`, `cache_read_tokens` по ВСЕМ запросам хода, включая шаги без текста, ретраи и компактизацию) прямо в `SessionActor` и отдавать его в `TurnFinished` (плюс live-usage на каждом `AssistantMessage`). Live и `session.open` должны сходиться до 1 токена.

### A.3 Вынос `std::fs` из `aragent-engine/src/skills.rs` и `android-grammars` в `aragent-engine`

- Ввести async-трейт `SkillReader` в `ports.rs`, перенести файловое чтение скилла (`spawn_blocking` + `O_NOFOLLOW` + containment + кап 256 KiB) в `aragent-android/src/skills.rs`, удалить `std::fs` из `aragent-engine/src/skills.rs`.
- В `crates/aragent-engine/Cargo.toml` перевести `pi-ast` с `core-grammars` на `android-grammars` (`core + kotlin + java`, +0 байт в APK).

### A.4 Тест-харнесс ядра
Файлы: `aragent-engine/src/engine/tests.rs`, `app_host.rs`, `session_actor.rs`.

- Проапгрейдить `ScriptedModel` до delta-скриптов (`Text`/`Reasoning`/`ToolArguments` + терминальные ошибки до/после первой дельты + cancel-aware stall) и записать `ModelRequest` для ассертов.
- Покрыть тестами: 0 ретраев после первой видимой дельты (`committed == true`), `fold_open_session == apply_history_event` (вкл. шаги без текста, rewind, fork, compaction), точный `step_index` и инвариант `input_tokens + cache_read_tokens`.

---

## БЛОК B — Контекст, KV-кэш, схемы тулов и промптинг (Rust)

### B.1 `BandAssembler`
Файлы: `context_build.rs`, `session_actor.rs`, `app_host.rs`.

- Передать `session_created_at` из `SessionHeader.created_at` в `SessionActor::new` и вычислять дату первого user-сообщения из него (переход через `00:00 UTC` не ломает KV-кэш).
- Разделить системный контекст на 4 полосы (`Frozen`, `Stable`, `Dynamic`, `Volatile`) с `BandHash([u8; 32])`: `Frozen` (системный промпт) и `Stable` (`SYSTEM.md`, `RULES.md`/`AGENTS.md`, `skills_index` ≤4 KiB, repo-id) защёлкиваются при открытии сессии; `Dynamic` (`memory_index` ≤4 KiB) обновляется только на границе `compaction`/rewind; `Volatile` идёт в хвост.
- Перед сборкой проверить `router.rs::chat_request_body` (как уходят `system_messages`) и добавить тесты: double-render determinism + неизменность `Frozen`/`Stable` хешей при смене `Volatile`/`Dynamic`.

### B.2 `RosterLatch` и кэш `tools` в `router.rs`
Файлы: `domain.rs`, `session_actor.rs`, `turn_loop.rs`, `router.rs`.

- Перевести `ModelRequest.tools` на `Arc<[ToolDefinition]>`, защёлкивать ростер и `roster_fingerprint` на первом запросе сессии (пересборка только при смене модели).
- В `router.rs` заменить кэш `TOOLS_JSON` по `&'static` указателю на кэш по `roster_fingerprint` (чтобы per-actor ростеры и субагенты не пересобирали JSON на каждом шаге).

### B.3 Закрытие багов схем и ответов тулов (по реальному логу)

- **Hashline-ловушка в `EditMode::Replace`:** физически исключить параметр `input` (`[PATH#HASH]`) из JSON-схемы `edit` в режиме `Replace`; при ошибочной передаче `input` возвращать прямую ошибку: использовать `apply_patch` (для атомарной правки нескольких файлов) или параллельные вызовы `edit` с `path`+`edits`.
- Сжать описания JSON-схем всех 23 инструментов (убрать дубли и воду — снизить старт с 4.8k токенов на `"hi"` до ≤3.2–3.5k без потери точности и `additionalProperties: false`).
- В `todo`: возвращать модели в `content` только компактный текстовый `summary` (убрать дублирующий JSON, он уже в `details`).
- В `read`: отделить информационную заметку `"Note: interpreted as N paths"` от реальных предупреждений (`details.warnings`), чтобы UI не рисовал ложный `▲ 1`.

### B.4 Модульный системный промпт и `steer`
Файлы: `aragent-engine/prompts/`, `engine.rs`, `turn_loop.rs`.

- Заменить однострочный дефолтный `system_prompt` на компактные шаблоны (`include_str!`): поиск (`find`/`glob`/`grep`/`ast_grep`) → адресный `read` по диапазонам/`:outline` + `;`-батчинг; VFS (`artifact://`, `git://`, `skill://` — обязательное чтение подходящего скилла, `memory://`); `edit` vs `apply_patch` vs `write`; на Android использовать `$TMPDIR`/workspace вместо `/tmp`; поощрение параллельных `Shared`-вызовов.
- В `turn_loop.rs` усилить текст `Abort::Skipped` при `steer` mid-batch: модель не должна считать пропущенный инструмент выполненным или проверенным.

---

## БЛОК C — Цикл правок, VFS, верификация и субагенты `PR 4.7a` (Rust)

### C.1 Оптимизация `edit_core/virtual.rs` + `pi-ast` дельта-сенсор синтаксиса

- Убрать повторное чтение файла с диска внутри одного синхронного `edit`/`apply_patch` батча (сохранить перечитку и `before_hash` для staged `ast_edit` в `StagingStore`).
- При 0 совпадений в `edit` отдавать актуальный фрагмент файла с номерами строк.
- Подключить `aragent-engine/src/syntax_check.rs` на базе `pi-ast` (`android-grammars`): сравнение числа синтаксических `ERROR`/`MISSING` узлов **до и после правки** в памяти (0 доп. I/O); предупреждать только при появлении **новых** ошибок (`file:line` в вывод тула и `details.warnings`).

### C.2 VFS, `:outline`, `output_sink` и чистый поиск

- В `tools/read.rs`: добавить per-target селектор `:outline` (строго сигнатуры + диапазоны строк, чтобы файл вроде `big_module.py` сжимался ~10× вместо выгрузки 120 функций целиком), добавить `Workspace::probe_literal_path` (файлы с `:` в имени), bounded `list()` на пустой схеме (`read("artifact://")`, `read("skill://")`, `read("memory://")`) и смонтировать `MemoryUrlHandler` (`memory://`).
- Доподключить `output_sink` к `git`, `ast_grep`, `ast_edit`, `session_search` (сохранить head-only `read` и `spill_allowed = false` на `artifact://`).
- В `pi-walker`/`find`: добавить дефолтный игнор `__pycache__`, `*.pyc`, `.aragent-tmp`; перевести plain `collect()` на bounded streaming при заданном `limit`; проверить `CancelSignal` в циклах `file_search.rs`; проставить `read_only = true` в async read-вызовах `pi-vcs` и сделать `release_gix_after_op` настраиваемым в `AndroidGitPort`.

### C.3 Анти-цикл по дереву (`GitPort::write_tree` + `LoopGuard`)

- Пробросить `pi-vcs::write_tree` в `GitPort` + `AndroidGitPort`; ввести счётчик `mutation_epoch` в `SessionActor` (ленивый `write_tree` только при кандидате повтора после `bash`/`eval`).
- Портировать `AttemptRepetitionGuard` и `CrossTurnLoopGuard` из `~/tmp/omp2-src/crates/ai/src/recovery/repetition.rs` (MIT + атрибуция) с гейтом по неизменному `(mutation_epoch, tree_oid)`.

### C.4 Субагенты `PR 4.7a` (`Explorer` и `Reviewer`)

- `AgentRole::{Main, Explorer, Reviewer}` (`Explorer` — `fast`-слот, read-only subset; `Reviewer` — `default`-слот, fresh context, read-only + diff).
- `TaskTool` с `MAX_SPAWN_DEPTH = 2` (исключение `task` из subset на пределе), cancel-safe `Semaphore` (`Reject` на low-RAM Android / `Queue` на Linux).
- Запуск ребёнка как изолированного `SessionActor` со свежими сторами, `ToolRegistry::subset` и `BridgingEventSink` (сырые события ребёнка НЕ идут в родительский UI, в родительский `ToolProgress` идут только строки `[<child-id>] <tool>`).
- Каскадная отмена вниз (`parent_cancel → child_cancel`), salvage-конверт при отмене/таймауте и суммирование `ModelUsage` ребёнка в родительский ход.

---

## БЛОК D — Android UI: `Turn → Step`, футер `in / out / cache_read` и фиксы скриншотов (Kotlin)

### D.1 Футер хода и TopBar
Файлы: `ChatTurnFooter.kt`, `AgentChatViewModel.kt`, `AgentChatScreen.kt`, `AgentSheets.kt`.

- Синхронизировать `ProtocolDtos.kt` (`gen-protocol-dto.py`) под `step_index` и `TurnSummary` из блока A.
- В `AgentChatViewModel`: накапливать usage КАЖДОГО `AgentEvent.AssistantMessage` (включая `text == ""`) и принимать итоговый `TurnSummary` из `TurnFinished` — live = reopen на 100%.
- В `ChatTurnFooter`: слева `время | длительность`, справа **строго только `in`, `out`, `cache_read`** (убрать `cache_write`, убрать `tok/s`, убрать лишние раскрытия; числа никогда не режутся на 392 dp).
- Починить `ctx <1%%` → `ctx <1%` в TopBar. В `SessionInfoSheet` чётко разделить текущий контекст и суммарный расход сессии (`in`, `out`, `cache_read`).

### D.2 Деление чата на `Turn → Step`
Файлы: `TimelineProjector.kt`, `TurnDigest.kt`, `AgentChatScreen.kt`.

- Разделить ленту на явные ходы (`Turn`: запрос пользователя → хронология шагов → футер хода, чёткая визуальная граница между ходами).
- Внутри `Turn` группировать инструменты **строго по фактическому `step_index` (один запрос модели = один шаг)**:
  - 1 тул в шаге → отдельная строка без обёртки группы;
  - 2+ тулов в одном шаге → одна компактная группа этого шага;
  - соседние разные шаги НЕ сливать в один общий мешок;
  - никакого деления по категориям/точкам, никаких пилюль `×1` и никаких красных заливок заголовков групп.

### D.3 Исправление визуальных багов со скриншотов и device-рисков

- Убрать литерал `[doc]` из multi-file `Read` (перенести счётчик файлов в слот 3 справа, имена — в слот 2).
- Убрать цветные `FileIcons` из заголовков тулов (оставить одну монохромную иконку тула) и заменить жёсткую обрезку имён (`m....txt`, `.../write`) на адаптивный `weight(1f)`.
- Убрать ложный `▲ 1` на информационных заметках `read`; вернуть монохром имени упавшего тула (красный только иконка ошибки + фон тела ошибки).
- Починить карточку `Find` (в слоте 2 и вводе — `query`, в слоте 3 — реальное число совпадений `count`, а не `20 readme` / `limit: 20`).
- В `Write`: убрать пустой левый отступ gutter (~48dp → прижать к левому краю по разрядности номера строки); добавить `1px` разделитель между `io-input` и `io-output`; выровнять зазор в `.stat` (`[clock] 125ms`).
- Починить `yolo : none` в `ChatStatusBar`: отделить `PermissionMode` от `ThinkingLevel`, перенести выбор мышления в статус-бар рядом с моделью и убрать лишний ряд `Мышление: none ▾` из композера.
- Закрыть UI-риски на устройстве: единый `awaitEachGesture` + `semantics` на ручке композера, `expanded || fieldOverflow`, `NestedScrollConnection`, убрать `animateContentSize` с контейнера текстового поля; stacked fullview на `LazyColumn` + `TextMeasurer` (без `0.601`), Copy в заголовке секции; потоковый SAF-импорт (`OpenDocument("*/*")` + magic bytes/UTF-8 проверка + нормализация MIME в `text/plain`/`application/json` + стрим в staging ≤128 KiB RAM) + единое правило `supports_images`; поправить контраст/отступ FAB `[↓]`.

---

## БЛОК E — Точка запуска Self-Hosting (`aragent-cli` + рельсы безопасности)

### E.1 `crates/aragent-cli` (~250–300 LOC)

- Минимальный CLI поверх `AppHost` и переносимых хост-адаптеров (`--workspace <dir>`, `--model <id>`, `--max-steps 100`, `--permission-mode <mode>`, `--api-url` / `--api-key` для прямого API или локального CPA), потоковый вывод в stdout/stderr и корректная обработка `SIGINT` → `turn.cancel`.

### E.2 Рельсы безопасности в `Policy`

- Дополнить жёсткий `Ask` на `.aragent/hooks/**` защитой `.github/workflows/**`, `deny.toml` и запретом `git push --force` / `git reset --hard` на `main`.

### E.3 Контракт для самодоработки (`AGENTS.md` + `PLAN.md`)

- Актуализировать `AGENTS.md` (инварианты архитектуры, обязательные проверки, правило «1 задача = 1 ветка/PR + обязательный прогон `Reviewer` до коммита») и вынести все отложенные модули (`SettingsCatalog` + `AutoProfile`, `aragent-host`, `aragent-daemon` UDS, `aragent-mcp`, `aragent-ssh`, `aragent-codegraph`, `Hash-Todo`, `PR 4.7b`) в `PLAN.md`.
- Провести контрольный прогон: собрать `aragent-cli`, запустить его на отдельной ветке `~/rust-agent` на 1 небольшой реальной задаче из `PLAN.md` и проверить полный цикл до зелёного CI.

---

## Отложенные модули (вне блоков A–E)

Каждый пункт — сознательная отсрочка: не начинать без явного решения владельца.

| Модуль | Почему отложен | Что разблокирует |
|---|---|---|
| `SettingsCatalog` + `AutoProfile` | Каталожных настроек ещё нет в UI/протоколе; профиль подбирать не к чему | E.1 CLI + экран настроек |
| `aragent-host` | Хост-адаптеры пока живут в `aragent-android` (работают на desktop через rlib) | Выделение общих адаптеров при втором потребителе CLI |
| `aragent-daemon` (UDS) | CLI напрямую держит `AppHost`; демон нужен только для мульти-клиентности | Второй клиент (TUI/IDE) поверх одного процесса |
| `aragent-mcp` | MCP-хост не входит в минимальный стек; rmcp запрещён в движке | Решение по порту MCP в хост-крейт |
| `aragent-ssh` | Удалённый доступ не нужен для self-hosting на устройстве | Сценарий «агент на другой машине» |
| `aragent-codegraph` | Codegraph MCP уже подключён снаружи; свой граф в кодовой базе не строится | Потребность в офлайн-графе без MCP |
| `Hash-Todo` | Todo на hashline-строках поверх существующего `todo` | Опыт использования текущего todo в CLI-прогоне |
| PR 4.7b | Расширение субагентов после PR 4.7a (C.4): роли, лимиты, очередь | Завершение 4.7a и контрольный прогон E.3 |
