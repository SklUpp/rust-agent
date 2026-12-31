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

---

## Дополнение: стабилизация и закрытие аудита (Этапы 1–5)

База аудита — `bdc3e08f`. Порядок строгий 1 → 5, один подпункт = один
атомарный коммит, после каждого — двойное саморевью (компиляция/Send-Sync/
контракты/тесты; security/edge-cases/KV-cache/отмена) и лёгкие гейты Termux
(`rustfmt --check`, `gen-protocol-dto.py --check`,
`enumerate-contracts.py --check`, `check-docs.py`, `git diff --check`);
`cargo test/clippy --locked` — на CI. Запрещено: сущности сверх плана
(`evalgate`, `StopGate`, `Sidecar` и т.п.), крейты `omp-*`, `std::fs` в
`aragent-engine/src/`.

### Этап 1 (P0) — тесты ReadTool

- `validate`/`prepare`/`parse_read_request_unprobed` всегда выполняют
  probe-независимые проверки: `validate_read_range` при `offset`/`limit`
  (в т.ч. `;`-список, селектор), `summarize` + `offset`/`limit` → ошибка,
  VFS-схема (`artifact://…`) + `offset`/`limit`/`summarize` → ошибка.
- Probe-зависимые комбинации (`path:10-20`+offset, `a;b`+offset, `a;;b`,
  `:outline`+offset/limit/summarize) проходят `prepare` (literal probe в
  `execute` решает) и строго отклоняются в probed-пути +
  `read_summarize_flag` после probe.
- 5 тестов приведены к контракту: static-ошибки — через `validate`,
  probe-зависимые — через `execute`/`execute_parsed` на `MemoryWorkspace`.

### Этап 2 (P1) — Security Gate, SSRF, VFS, схема edit

- 2.1 Policy: `call_subjects("edit")` объединяет пути из `path` и `input`;
  hashline-цели включают `MV <dest>` (кавычки — как `scan_move_dest`);
  `protected_write` снимает `guest_mount`-префикс. BashAwarePolicy: хардкод
  `Deny` на `git reset --hard` и force-push в `main|HEAD|HEAD:main|
  refs/heads/main` (tokenize по `; && || | \n` с учётом кавычек и `git -C`);
  `git_guard_action` — тот же refspec-разбор. Регрессии на все обходы.
- 2.2 SSRF: SIIT-фикс `ipv6_is_blocked`
  (`segments[..6] == [0,0,0,0,0xffff,0]`) + векторы
  `::ffff:0:127.0.0.1`, `::ffff:0:169.254.169.254`, `64:ff9b::…`,
  `64:ff9b:1::…`, `2002:7f00:0001::1`.
- 2.3 VFS: `MemoryPort::get` (default через `recall`+поиск по id;
  `SqliteMemoryPort` — через `store.get_visible`, NotFound→`None`);
  `MemoryUrlHandler::resolve` зовёт `get`; интеграционный тест на реальном
  `SqliteMemoryPort`. `artifact://` с пустым `host` → листинг через
  `internal_urls.resolve` (+тест). Probed-расщепление селектора через
  `ctx.internal_urls.split_selector`; `http(s)` — не резать `:PORT` без
  пути (оба кейса тестами).
- 2.4 Hashline-ловушка: `parse_form` без `parse_hashline` (только строка +
  размер); парсинг строго после проверки режима в `execute_hashline`.
  `turn_loop::build_model_request`: в Hashline-режиме из схемы `edit`
  убирать `old`/`new`/`edits` + описание активного режима. Тест:
  `edit {"input": "*** Begin Patch…"}` в Replace-режиме → ошибка режима с
  подсказкой про `apply_patch`.

### Этап 3 (P1) — ядро

- 3.1 `output_sink`: индексное сравнение в `bound_output_text` (пустая
  строка не обрывает хвост); `clamped_any` при обрезке строки +
  маркер `… [line truncated]` + `needs_spill = spill_allowed`;
  char-boundary fallback в `fit_transport`; `SessionExportTool` через
  `bound_output`. Тесты: пустые строки head/tail, 20 KiB строка, export.
- 3.2 BandAssembler: отменённый ход не защёлкивает `latched_bands`
  (проверка после `memory.index`/`build_bands`) + тест. `system_messages`:
  совместимость с CPA/OpenAI/Anthropic/Gemini; если не гарантирована —
  склейка в одно `role:"system"` через `\n\n` с сохранением префикса
  `Frozen + Stable`.
- 3.3 LoopGuard: `mutation_epoch` инкремент только на `FsWrite|VcsWrite`;
  `Exec` → `exec_since_tree`; наблюдение CrossTurn на уровне шагов
  (`textual_progress` per-step, без `turn_start_history_len`); ленивое
  `write_tree` без сброса на 2-м повторе (3× `bash ls` → триггер; 3× bash с
  изменением файла → НЕ триггерит). Внутриходовый `pending_loop_warnings`
  привязан к seq/call_id после `sanitize_in_place`; сброс при росте
  `mutation_epoch`. `STEER_SKIPPED_GUIDANCE` — `content: None`.
- 3.4 `router.rs supports_images`: tri-state `image_cache` согласована с UI
  (`input: None` не кэширует ложный `false`); `usage.rs`:
  `prompt_tokens == Some(0)` + `input_tokens > 0` не теряет токены.
- 3.5 `eval_kernel cell_env`: свериться с `runner.py`; при потере
  переменных передавать согласованный `runtime.env` (без секретов) + тест.

### Этап 4 (P2) — утечки и мелочи

- 4.1 `ArtifactStore::dispose_session` в `FsArtifactStore` (удаление +
  `next_ids`), вызовы из `WorkspaceManager::dispose_session` и fallback
  `AppHost::session.delete`; тест квоты.
- 4.2 `:outline`: `outline_declaration_end` без диапазона следующей
  функции (`block_range_at`), Go `func` + Kotlin `data/enum/sealed/value`/
  `companion object`; тесты short+long, Kotlin/Python.
- 4.3 `bridge.rs`: единая бухгалтерия `plain_utf16_cost+2` в
  `EventQueue::try_push`; `EventDrain` при `overflow_pending` всё равно
  проверяет `overflow_take` и поднимает durable-маркер.
- 4.4 `file_search.rs`: `ast_candidates_sync` — unranked `walk_entries` +
  30 с; `grep_text_sync` multiline — `is_match`/`find_iter` с cancel и
  бюджетом `+1`.
- 4.5 Мелочи: `memory_store recent_index` (`sep`, `budget==0`),
  `replace_commit_failure` без `NOT applied` при `still_applied`,
  `fuzzy_candidate` порог 0.4, `TurnFinished.seq_end` ≡ fold,
  `app_host` rewind неактивной сессии → best-effort `git.restore_checkpoint`.

### Этап 5 — C.4 (PR 4.7a) после зелёных Этапов 1–4

- `AgentRole::{Main, Explorer, Reviewer}`: Explorer на `fast_model`
  (fallback — текущая), subset `read, glob, grep, ast_grep, find, git,
  recall, session_search`; Reviewer — основная модель, свежий контекст,
  subset + `git` diff.
- `TaskTool` 24-м в реестре Main; исключён из `subset` при
  `depth >= MAX_SPAWN_DEPTH (2)`.
- Семафор host-уровня: `Reject` на low-RAM Android / `Queue` на Linux
  (`HostRamProfile` в `bridge.rs`).
- Изолированный дочерний `SessionActor`, свежие InMemory-сторы без
  засорения `sessions_dir`; `BridgingEventSink` (в родителя — только
  `[<child-id>] <tool>` прогресс); каскад `parent_cancel → child_cancel`;
  salvage-конверт при отмене/ошибке; `ModelUsage` суммируется в родителя.
- Тесты на ScriptedModel: глубина, изоляция UI-событий, каскад, сумма
  usage, отказ семафора.

Примечание: Этап 5 (reconciliation) приземлён (`65011a6e`, `15f796eb`,
`662149cc`) — role subsets Explorer/Reviewer read-only, `Reject`/`Queue` по
`HostRamProfile`, свежий InMemory-журнал ребёнка, synthetic usage-строки,
salvage-конверт.

## Дополнение 2: целевые исправления поверх `662149cc` (ATT 19, 2026-12-30)

Атомарные коммиты (1 группа = 1 коммит, Conventional Commits), строго по
`AGENTS.md`: без сущностей вне плана и без отложенных модулей
(`aragent-host`, `aragent-daemon`, `aragent-mcp`, `aragent-ssh`,
`SettingsCatalog`, `PR 4.7b` не трогать); `aragent-engine` 100% переносим
(0 `std::fs` в `crates/aragent-engine/src/`); криптография строго
`rustls-no-provider` + `ring`; в Kotlin не переименовывать и не перемещать
между файлами функции из `.github/detekt-baseline.xml`.

1. **[P0/P1] Policy & Git rails** (`aragent-engine/src/policy.rs`,
   `aragent-android/src/policy.rs`, `crates/pi-shell/src/policy.rs`):
   единый `pub fn is_protected_path` (hooks/workflows/deny.toml incl.
   абсолютных и `..` форм) для `protected_write` и
   `shell_token_is_protected` без дубля; `MV:<dest>` — пропускать `:`
   в `hashline_move_dest` по образцу `scan_move_dest`;
   `forced_push_action` — `nonflags.get(1..).unwrap_or(&[])` (нет паники
   на голом `--force`), `--all`/`--mirror` с force → `Deny`;
   `bash_git_action -> Option<PolicyAction>` со сворачиванием ВСЕХ
   сегментов (`Deny > Ask`, без раннего Ask-возврата); basename бинарника
   git через `rsplit('/')`; `git_guard_action` не зависит от порядка
   ключей JSON (`op` отдельно, `reset`+`--hard` → `Deny`,
   `push` → `forced_push_action`); `bash_protected_write` — состояние
   внутри сегмента + `rm`/`unlink` как пишущие команды; pi-shell
   `git_decision` распознаёт `+refspec` и `--force-with-lease=<spec>`
   (уровень Prompt). Тесты на все перечисленные обходы.
2. **[P1] Субагенты** (engine `ports/tool_scheduler/task/app_host/
   turn_loop/session_actor`, `engine/tests/subagents.rs`): модель родителя
   `ToolContext → SubagentRequest.parent_model` (Explorer:
   `fast_model`→parent; Reviewer: parent, `list_models()` только если
   пуст); `AppHost.hooks` как `Arc<Mutex<Arc<HookPipeline>>>`, свежий
   снапшот в spawn; usage субагента — отдельная синтетическая строка
   (`synthetic: true`, `model: None`/parent, не затирая
   `TurnSummary.model`) сразу в `append_step_tool_result` (пробросить
   `model: &str`); прогресс `[{child_id}] {summary}` (~120 байт
   char-boundary из `args_summary`, фолбэк на имя, без дублирования);
   рефакторинг `SessionPorts` для `SessionActor::new` и присваиваний
   (единый путь `open_session_actor`/`supervise_subagent`);
   `apply_rewind` сбрасывает `cross_turn_warning_pending`. Тесты:
   наследование модели Reviewer, не-раздувание `last_context`,
   сохранение usage при отмене, `set_hooks` после открытия виден ребёнку.
3. **[P1] LoopGuard, KV-кэш, untracked, компактизация todo**
   (`repetition.rs`, `turn_loop.rs`, `compaction.rs`, android `git.rs`):
   потоковый `NormalizedExchange { hash, normalized_len, prefix ≤16 KiB }`
   вместо схлопывания >16 KiB в `""` (строить в
   `TurnState::record_step_exchange`); `TOOL_LOOP_REDIRECT` не в
   `system_messages`, а к последнему Tool/User сообщению через
   `Arc::make_mut` на копии (KV-кэш `messages[0]` не сбрасывается);
   `AndroidGitPort::write_tree_sync` дополняет tree_oid хешем
   отсортированных неигнорируемых untracked `(path, size, mtime_ns)`
   без изменения формата чекпоинтов; компактизация прокидывает сводку
   непустого todo в промпт суммаризатора. Тесты: 3 разных >16 KiB не
   триггерят, 3 одинаковых — триггерят; warning не меняет `messages[0]`.
4. **[P1] pi-walker, output_sink, pi-ast outline, syntax_check**:
   walker — `limit: None` проба + тест точного совпадения
   (`limited_entries == 0`); `bound_output_text` — двухпроходная
   потоковая схема без материализации (CRLF/trailing `\n`/пустые строки/
   20 KiB строка); `pi-ast::outline_code(code, path)` однопроходная по
   распарсенному дереву (fallback на текст при `!parsed`/пустом списке,
   все тесты read.rs зелёные, Go-фича `android-grammars` сверена) +
   тесты на `// fn fake()` и многострочные сигнатуры; `syntax_check` —
   первая *новая* ошибочная строка (мультимножество after vs before у
   `first_changed_line`); `syntax_delta` подключён к обычным
   workspace-записям `write` (исключая `xd://`).
5. **[P1] aragent-cli, router, web_search**: `remote_client_builder()`
   на rustls+ring+webpki при `allow_remote_api_url` (loopback без
   изменений); `validate_base_url` разрешает чистый путь (`/v1`,
   `/api/v1`, `/v1beta/openai`), отклоняет query/fragment/userinfo/`..`,
   сборка без дубля `/v1`; CLI — `SqliteMemoryPort`+`scan_skills`,
   `Queue`, флаги `--fast-model/--thinking/--resume` (session.open),
   StdoutSink (`streamed.swap(false)`, статистика хода в TurnFinished),
   StdinApproval при не-TTY — warn + сразу `Deny`; DDG-парсер достаёт
   `href` из всего тега `<a …result__a…>` вне зависимости от порядка
   атрибутов.
6. **[P1/P2] Android UI**: DetailsFacts (`read`: badge=число warnings,
   lines=warnings+notes; `write`: поддержать `details.warnings`);
   TimelineProjector (summary по `turnId`; инкрементальное кэширование
   завершённых ходов при стриминге с инвалидацией по префиксу/
   `turnSummaries`/`running` + тесты streaming/steer/rewind/поздний
   summary); AgentChatScreen — тонкий `HorizontalDivider` на границе
   хода; SessionInfoSheet — секции «Текущий контекст» и «Суммарный
   расход сессии» с cache hit rate; `chat_status_context_under_one`
   без `%%`; ChatToolCards (`headerExternalAction` write/read,
   убрать `"[doc] "`, `isAsk` → `expandedInputContent = null`,
   презентация `task`: роль+prompt в слоте 2, Markdown-отчёт когда
   готово); ChatTurnFooter без тикера на завершённых ходах;
   AgentChatViewModel (`ContextCompacted.usage` в sessionStats,
   `reasoning == false` → без `customThinkingLevel`).
7. **[P3] Промпт, схемы, документация**: `:outline` в
   `prompts/system.md` («Search first, then read narrowly»); убрать
   дубли `description()`/`schema()` в `task.rs` и `web_fetch.rs`;
   актуализировать `task` в `docs/contracts/execution-contract.md`;
   убрать устаревшее примечание про C.4/`632fd77d` в PLAN.md.

После каждого коммита и перед пушем: Termux-гейты (`rustfmt --check`
тронутых `.rs`, `ktlint` тронутых `.kt`, `gen-protocol-dto.py --check`,
`enumerate-contracts.py --check`, `check-docs.py`, `git diff --check`);
на CI/host: `cargo test --locked` затронутых крейтов, clippy, gradle
тесты и detekt (недоступное локально — CI-pending).

## Дополнение 3: доводка поверх `cd3cf477` (ATT 20, 2026-12-30)

Фазы строго по порядку (0 → 1 → гейт CI → 2 (E.3) → 3 по согласованию); один
подпункт = один атомарный коммит; после каждого коммита — независимый
read-only `Reviewer` (ship/fix-first) + лёгкие Termux-гейты; тяжёлые сборки
только CI (исключение — минимальный `Cargo.lock` в 1.2). Запрещённая обвязка:
`evalgate`/`StopGate`/`Sidecar`/`SlotAssembler`, per-turn prune,
`ReasoningStallGuard`, второй JSON-протокол, TUI-пикеры, кэш мёртвого
`compile_pattern`, правки рабочего pi-walker, мутация JSONL на записи.
Порты — с атрибуцией в `THIRD-PARTY-NOTICES.txt` в том же коммите; сигнатуры
из detekt-baseline не менять.

### Фаза 0 — быстрые хвосты (3 независимых коммита)
- **0.1** `fix(ui): treat Denied tool outcomes separately from failed
  errorsFixed`: `Denied` исключить из failed-счётчиков и errorsFixed-леджера
  (`TurnDigest.kt`), не пряча причину на карточке (монохром Denied ≠ Failed);
  `ChatModels.kt`/`ChatToolCards.kt` + тесты Denied vs Cancelled vs Failed.
  Реальное `errorCode` на проводе проверить по коду, не вслепую в benign.
- **0.2** `fix(ui): remove remaining [doc] literals from tool headers`:
  `rg '\[doc\]' android/` (минимум `ToolPresentation.kt:958`); имена слот 2,
  счётчик слот 3; регрессионный тест отсутствия `[doc]` в заголовках.
- **0.3** `fix(cli): detect loopback by host and print session id to stderr`:
  loopback определять по хосту URL (не по `Err(_)`), loopback+`/v1` путь →
  loopback-клиент, `GatewayWebSearch` не теряется; после
  create/open печатать `[session] <id>` в stderr; non-TTY stdin → чистый
  отказ апрувов без зависания.

### Фаза 1 — фундамент/безопасность
- **1.1** `fix(router): classify ContextOverflow across HTTP and SSE +
  redact error shapes + disable remote redirects` (`router.rs`,
  `sse/framing.rs`, `tls.rs`, THIRD-PARTY): remote-клиенту
  `redirect::Policy::none()`; классификатор `ContextOverflow` по тексту
  message до обрезки (паттерны omp2-src `error.rs`, MIT-атрибуция); HTTP 413
  → overflow только при явных token/context-словах; `redact_secrets` до
  обрезки в `sanitize_error_detail`. Проверить `turn_loop.rs`: при
  `ContextOverflow` на обычном шаге без реактивной компактизации — добавить
  1-кратную реактивную компактизацию+повтор (`committed == false`, сжимаемая
  история) с тестом на ScriptedModel. Тесты: 400/SSE→overflow, 413 без
  token-текста ≠ overflow, чужие `sk-`/`ghp_` редактируются, remote без
  редиректов.
- **1.2** `chore(policy): unify workspace brush-parser to 0.4.0` (строго
  перед 1.3): workspace `0.3`→`0.4.0`, минимальный lock-diff; убрать
  `SourceInfo` из `Parser::new` (`pi-shell/policy.rs:885`,
  `minimizer/plan.rs:82`); `ExtendedTest(test, redirects)` — обходить
  redirects, не игнорировать. Проверка: в lockfile ровно одна версия.
- **1.3** `refactor(policy): evaluate android bash rails on pi-shell AST
  with 64 KiB cap` (строго после 1.2): `MAX_POLICY_COMMAND_BYTES=64KiB` до
  парсинга → fail-closed Prompt; публичные `segments()`/`redirects()`
  (subshells, `$(...)`, heredocs, ExtendedTest redirects); android
  `bash_git_action`+`bash_protected_write` на AST, лексический
  `shell_segments` удалить; покрытие: reset/force/refspec/lease на
  main→Deny иначе Ask, `-C/path`, `-c`, `VAR=`, `env`, `command`,
  `/usr/bin/git`, редиректы, `cp/mv/tee/sed -i/dd of=`, `..`-нормализация
  protected-путей; `ParseError`/oversize → fail-closed Ask под YOLO. Тесты:
  `$(git push -f origin main)`, `[[ x ]] > deny.toml`, `-C/repo`, `env git`,
  >64 KiB.
- **1.4** `fix(subagents)`: роль-лимиты `EXPLORER_MAX_STEPS=25` /
  `REVIEWER_MAX_STEPS=35`, сверху `min(role_cap, parent.max_steps)`;
  ephemeral `<system-reminder>` в хвост `request.messages` за 2 шага до
  лимита (не system_messages, не steer-очередь, tools без изменений);
  почистить префикс `[s-sub-<uuid>]` в `SubagentBridgeSink`; тесты
  (лимит роли, ephemeral не в журнале, system_messages неизменны).
- **1.5** `fix(edit)`: patch identity-split по codex (context-строки без
  переписывания отступов/окончаний; атрибуция Apache-2.0) + EOF
  trailing-empty retry в `apply_hunks`.
- **1.6** `fix(edit)`: Ambiguous → первые 2 совпадения ±1 строка, кап 1 KiB
  (`floor_char_boundary`); already-applied подсказка только при
  нетривиальном `new` (trim ≥12 или многострочный, `new != old`); тесты
  (>2 матчей, UTF-8 под капом, короткий `new` без подсказки).

Гейт после Фазы 1: лёгкие проверки + ревью каждого коммита, пуш, полностью
зелёный CI (cargo test/clippy, gradle, detekt, 16 KB ELF/APK).

### Фаза 2 — E.3 контрольный прогон
`aragent-cli` на отдельной ветке `~/rust-agent`: yolo, явные model/url/key,
маленькая реальная задача из Фазы 3 (рекоменд.: 3.1 CLI `--json` через
`protocol::encode_event` либо 3.2 `input_limit`); полный цикл AGENTS/PLAN →
правки → `[session] <id>` → Reviewer-субагент → проверки → зелёный CI ветки.

### Фаза 3 — по согласованию (строго по одной задаче)
1. CLI `--json` (`encode_event` JSONL) + `--continue` + превью аргументов.
2. `ModelInfo.input_limit` + адаптивный порог (инвариант input+cache_read).
3. Единый сканер секретов в engine (`secrets.rs`) + редакция на экспорте
   (журнал на записи не мутировать; Kotlin-паритет комментарием/тестом).
4. Warn-only omission-детектор (сначала write, потом edit; FP-тесты).
5. `observe_exact_cycle`/`finish_exact_cycle` (capped injection ≤2, TTSR
   выше приоритетом, user-cancel не перехватывать).
6. Pre-pass компакции (option b) — только после замеров и строго внутри
   `maybe_compact_history` при пробитом пороге, с fold-parity тестом.

## Статус исполнения (2026-12-30)

Блоки A–E, Дополнения 1–3 (стабилизация, ATT-19, ATT-20) и Дополнение 4
(ATT-21, волны 1–4; волна 5 — частично, дизайнерская партия 1) приземлены. По
Дополнению 5 (ATT-22) волны 1–4 — **done**; волна 5: 5.1–5.3 done,
5.4 — только мокап, 5.5 — outline/salvage done, fd lazy уже реализован,
artifacts scan отложен; 5.6 — гейт квоты эндпоинта и живого устройства.
Гейт CI и фаза 2
(E.3) — в процессе; фаза 3 — по согласованию. Реестр по коммитам и остатки:
`docs/status/plan-execution-state.md`.

## Дополнение 4: развитие по волнам (ATT-21, 2026-12-30)

База записи — `71362dd6`; фактически исполняется поверх `3c96eb2e`
(thought_signature-фикс + консолидация доков запушены, CI идёт).
Инварианты — как в Дополнениях 1–3 + запрет TUI-крейтов
(`ratatui`/`crossterm`) и GPL/MPL-кода (Zed, nucleo, CodeSide).
Один подпункт = один коммит + Reviewer + Termux-гейты; тяжёлый CI —
после каждой волны. Пуш — только после зелёного гейта текущей волны.

### Волна 1 — бюджеты, контекст, восстановление

- **1.1** `feat(subagents): configurable soft step budget with hard
  multiplier and wrap-up`: `SubagentConfig` в `EngineConfig` — бюджеты
  **общие на всех субагентов** (`soft_steps=25`, `hard_step_multiplier=1.5`
  clamp ≥1.0, `max_spawn_depth=2`, `max_concurrent`, `semaphore_policy`),
  роли — только вложенные переопределения `roles.{explorer,reviewer}.soft_steps: Option`
  (None = общий дефолт; дефолт: reviewer=35 вложенно); спавнер:
  `soft_cap = min(role_budget, parent_cap)`,
  `hard_cap = ceil(soft_cap * multiplier).min(parent_cap)`; ephemeral
  wrap-up reminder в хвост `request.messages` на `step >= soft_cap`;
  hard-stop в salvage на `step >= hard_cap`; CLI-флаги
  `--max-spawn-depth/--subagent-soft-steps/--explorer-soft-steps/--reviewer-soft-steps/--subagent-hard-multiplier`;
  тесты ScriptedModel (soft 100%, hard salvage на 1.5×, override).
  (Дизайн уточнён владельцем 2026-12-30: без привязки полей к именам ролей.)
- **1.2** `feat(compaction): add ModelInfo.input_limit, reserve math, and
  manual session.compact RPC`: `input_limit: Option<u64>` в `ModelInfo`
  (+парсинг в router при раздельном input/output); порог
  `usable = input_limit - min(20_000, max_output)`,
  `min(percent_trigger, usable_trigger)` в инварианте input+cache_read
  (формула opencode `overflow.ts` @ec3ae17e, MIT, реимплементация
  ветки `limit.input`; атрибуция в `THIRD-PARTY-NOTICES.txt`);
  RPC `session.compact`
  single-flight + CLI `--compact`; тесты.
- **1.3** `feat(compaction): KV-safe pre-pass collapse of superseded tool
  results inside compact_history`: projection-only pre-pass
  (`superseded_read_results` в сборке summarizer-входа) строго внутри
  `compact_history`;
  superseded read-выводы → маркер; хвост/todo/skill не трогать; журнал
  не мутировать (fold parity); атрибуция omp-ts `pruning.ts` (MIT); тесты.
- **1.4** `feat(engine): classify EmptyCompletion kinds and wire capped
  exact-cycle recovery`: `EmptyCompletionKind::{NoContent, WhitespaceOnly,
  ThinkingOnly, EmptyBlocks}` (порт omp2-src `empty.rs`, MIT); причина в
  `finish_failed_pending` + логи, лимит 3 повтора; подключить
  `observe_exact_cycle`/`finish_exact_cycle` capped ≤2 (TTSR выше,
  user-cancel не перехватывать); тесты на 4 вида + кап + cancel.

### Волна 2 — безопасность, Edit/AST, CLI

- **2.1** `refactor(security): unify secret shape scanner in engine and
  redact on session export`: единый `engine/secrets.rs` (0 std::fs;
  паттерны memory_store/log + ~20 форм: PEM, `://user:pass@`, Slack/Discord
  webhooks, GCP SA `private_key`; атрибуция gitleaks subset, MIT);
  перевести router/memory_store/log; редакция строго на export-пути
  (JSONL и Markdown; журнал verbatim); тесты.
- **2.2** `feat(edit): warn-only omission placeholder detector for write
  and edit`: компактный детектор (`// ... rest of ...` и т.п.), только
  code-расширения; warn в `warnings` write (перезапись)/edit; FP-тесты
  (строки, комментарии, markdown); атрибуция THIRD-PARTY при порте.
- **2.3** `feat(ast,find): improve outline signature fidelity via map_code
  and clean-room fuzzy path scorer`: имена из `map_code` при сохранении
  точных диапазонов outline; `score_path` — clean-room subsequence с
  бонусами границ слов/camelCase (без nucleo/MPL); unit-тесты.
- **2.4** `feat(cli): add --format json, --continue, session list, approval
  diff-preview, and TTY AskPort`: JSONL через `protocol::encode_event`;
  `--continue`; `--resume` без аргумента = таблица сессий (без TUI);
  diff-превью апрувов (кап ~120 строк, через `redact_secrets`);
  `StdinAskPort` при TTY (non-TTY — Cancelled); пустой `--api-key`
  на loopback разрешён.

### Волна 3 — Approval Scope, feedback, origin

- **3.1** `feat(approval): add always-scope preview, reject-with-feedback,
  origin, and approval tiers`: `ApprovalPrompt { always_patterns,
  origin, tier Routine|ActionRequired }`;
  `ApprovalDecision::{Allow, AllowAlways{patterns}, Deny,
  DenyWithFeedback{reason}, Cancelled}`; in-memory кэш AllowAlways
  (запоминаются только паттерны, предложенные промптом; protected-
  записи паттерны не предлагают; не обходит Deny/protected_write);
  причина DenyWithFeedback — в ToolResult; UI/CLI: превью скоупа,
  ввод причины, бейдж origin, различие tier; AskCoordinator:
  Dismiss/Esc — текущий запрос, Stop — вся очередь (submitting
  снимается по последней отправке) (+тесты); реализация по этой
  спецификации (паттерны permission.tsx/approval-подходов доноров
  opencode/codex адаптированы, код не портировался — запись в
  THIRD-PARTY-NOTICES не требуется).

### Волна 4 — Subagent drill-in

- **4.1** `feat(subagents): persist child sessions with parent_session_id
  for full drill-in`: поле в `SessionHeader`; дочерние сессии в основной
  SessionLog; `session.list`/search скрывают child по умолчанию,
  `session.open`/cancel/steer по id разрешены; каскадный delete;
  `child_session_id` в details task-событий; тесты.
- **4.2** `feat(ui): full subagent drill-in screen reusing main chat
  interface and logic`: группировка по `child_session_id` в карточке
  task; стек сессий в ViewModel с полным ChatContent (live, Stop,
  steer); плашка «← Родитель · Explorer [shortId]»; unit-тесты стека.

### Волна 5 — UI-полировка и E.3

- **5.1** `feat(ui): manual compaction UX, 3-way rewind with compare diff,
  and collapsed exec preview`: кнопка компактизации (≥85% ctx,
  single-flight, «было N → стало M»); rewind 3-way (чат/файлы/оба) с
  diff-превью; collapsed exec preview head+tail; тап по folded approval
  скроллит к карточке по call_id.
- **5.2** Контрольный прогон E.3 на отдельной ветке: `--format json`,
  `--continue`, Reviewer-субагент, зелёный CI ветки.

## Дополнение 5: комплексная доводка (ATT-22, 2026-12-30)

Поверх `42334c1b` (ATT-19/20/21 Волны 1–4, дизайнерская партия 1 и
параллельный CI уже в дереве — закрытое не ломать: `ctx <1%`, нет
`[doc]`, нет `CheckCircle` в пикере, `Denied != Failed`,
`thought_signature`, `soft == hard` в `subagents.rs`). Нормативный
ориентир UI — `opencode serve` поверх AMOLED-монохрома и одной шапки
«≡ Aragent · ctx <1%»; верхние вкладки Session/Changes/More и двойная
шапка не переносятся. Кнопки — только иконками, без текстовых
подписей (текст допустим только как `contentDescription` для
скринридеров); текстовые метки остаются лишь у не-кнопочных
элементов (разделители, плейсхолдеры, мета-текст, заголовки шитов).
Инварианты и процесс — как в шапке дополнения
(1 подпункт = 1 коммит + Reviewer + лёгкие Termux-гейты; тяжёлые
сборки на CI после волны; engine переносим; журнал на записи не
мутируется; токены `input + cache_read`).

**Статус (2026-12-30):** 1.1–1.4, 2.1–2.2, 3.1–3.3, 4.1–4.2 — done;
5.1–5.3 — done (`4550751c`, `bc50949d`, `7c47a6ad` + ревью-фиксы);
5.4 — только мокап (реализация остановлена владельцем; вход — сайдбар);
5.5 — outline (`e9cfed9e`) и salvage usage (`cc9c5e0e`) done, fd lazy уже
реализован (`SqliteMemoryPort`), artifacts scan отложен (нужен
delete-метод порта + скан ссылок); 5.6 — заблокирован квотой эндпоинта
и отсутствием устройства.

### Волна 1 — Безопасность, движок, CLI, 90 Гц, RAM, диагностика

- **1.1** `fix(security): word boundaries and separators in Rust token
  shape scanner`: `secrets.rs` — `is_word_boundary_before` в
  `prefixed_run`/`jwt_at`/webhooks; коротким префиксам (`sk`/`pk`/`rk`/
  `tok`) явный разделитель и порог тела 11; голые `key`/`secret`/
  `token`/`password` без `=`/`:` из token-shapes убрать (их ловит
  `redact_key_values`); паритет с `LogRedactor.kt`; тесты: идентификаторы
  (`workspace_manager` и др.) нетронуты, токены/JWT/PEM/webhooks режутся.
- **1.2** `fix(cli,policy,engine): promptless --compact, root-scoped
  AllowAlways, cycle delta gate, sid logs, edit error hint`: CLI
  `--compact` без `read_prompt`; `[a] allow always` скрывать при пустых
  `always_patterns` + fail-closed на ввод `a`; `Policy::clear_allow_always`
  сбрасывается при `policy.set`, удалении и смене **корневой** сессии
  (`active_root_session_id`), не при drill-in `s-sub-*`; `Deny`/
  `protected_write` не ослаблять; `DeltaCollector.exact_fired` ранний
  return (как `ttsr_fired`); `sid` в `tool.result`/`tools.shared_batch`/
  `tool.prepare_failed`; текст ошибки невалидной комбинации ключей
  `edit` — 1 строка допустимых форм (≤13 600 Б схемы); тесты на все 5.
- **1.3** `fix(ui,perf): eliminate scroll follow-state ping-pong and
  filter FrameMetrics sentinels`: 3-состоянная машина; пока
  `isScrollInProgress` — удержание `USER_INTERACTING`; `gesture_up` —
  только флаг отрыва из `PINNED_FOLLOW`; финал (с гистерезисом ~24dp)
  один раз при остановке; лог только при `next != prev`; FrameMetrics:
  отбрасывать `durNs <= 0`, `Long.MAX_VALUE`, `> 60s` до порога и rollup;
  тесты: 30 кадров свайпа = 2 перехода; фильтр sentinel.
- **1.4** `fix(diagnostics,router): exclude SwipeUpClean from crashes,
  cap Go router RAM, quiet cold-start models fetch`: в `crashes/` только
  реальные аварии (не `SwipeUpClean`/`status==0`/`USER_REQUESTED`/
  `USER_STOPPED`/`REASON_OTHER 13`; имена для `reason >= 13`); Go:
  `debug.SetMemoryLimit(88 MiB)` (80–96, никогда <64) +
  `SetGCPercent(50)` до HTTP-старта, уважая env-override (замер PSS
  :router 157.5 МБ); `/v1/models` на холодном старте — ожидание порта
  или тихий retry 100/250/500 мс на `lvl=D`, `lvl=E` после исчерпания.

### Волна 2 — Markdown-парсер и inline-code

- **2.1** `fix(chat-ui): CommonMark code-span precedence over bold/italic
  in Markdown parser`: однопроходный inline-сканер, code spans в высшем
  приоритете; поиск закрывающих `**/__/*/~~`/ссылок перепрыгивает code
  spans; регрессии `**3. \`glob\` — \`**/*\`**`, вложенные бэктики,
  незакрытый бэктик.
- **2.2** `fix(chat-ui): OpenCode-style subtle inline-code pills and
  unclipped code-block header buttons`: шапку код-блока — компактные
  кликабельные элементы (`minHeight 34dp`, `CenterVertically`) вместо
  Material `TextButton`; inline-code — вариант A (`drawBehind`-
  прямоугольники по `onTextLayout`, без `background` в `SpanStyle`,
  `0.88em` JetBrains Mono) или fallback B (мягкая подложка alpha
  0.45–0.55); без `InlineTextContent`.

### Волна 3 — OpenCode-лента и карточки тулов

- **3.1** `feat(chat-ui): OpenCode-style semantic step group, dense tool
  rows, rich Thought block, inline errors`: семантическая сводка
  `TurnDigest` по типам вызовов (до 2 категорий + `+K`), цвет всегда
  нейтральный, ошибки — красный бейдж `×N` справа (только `Failed`);
  единая ось `1.5dp`, `paddingStart 12dp`, шаг `4dp`; свёрнутые строки
  тулов 32–36dp; точечная ошибка 1–3 строки с красной полосой `2dp` и
  копированием; блок `Мысль` (`paddingStart 12dp`, ленивый MarkdownText
  внутри, 0 парсинга пока свёрнуто).
- **3.2** `feat(chat-ui): two-compartment expanded Bash card, live
  output scroll, kill FullView tap-bug, default Bash wrap off`:
  двухсекционный контейнер (команда/вывод, копирование в каждой);
  тап по телу никогда не открывает FullView (точки входа — `↗` и
  «Показать полностью ↗»); `ScrollableBlockBody` — внутренний скролл
  с отдачей жеста на границах, фейд только при `canScrollForward`,
  сигнатуру не менять; FullView для bash/git/eval `wrap=false` по
  умолчанию.
- **3.3** `feat(ui): OpenCode message actions (copy/branch/rewind),
  assistant footer with tok/s, model-change divider, bottom-right
  scroll-down`: действия под пузырём пользователя (Копировать/
  Ответвить/Перемотать + время 1 строкой); футер ассистента — копировать
  слева, длительность + `ток/с` (при `output>=5`, `duration>=500ms`),
  справа `↑/↓/кэш` без `$`; разделитель смены модели в
  `TimelineProjector` (кэш префикса сохранить); кнопка `↓` в правом
  нижнем углу (`36dp`), видна при отскролле `>160dp`.

### Волна 4 — Композер, меню, пикер, иконки, i18n, доки

- **4.1** `feat(ui): OpenCode composer with steer/stop state,
  active-state dropdowns, aligned ModelPickerSheet`: карточка `16dp`;
  во время хода плейсхолдер «Добавьте последующее сообщение…», пилюля
  «■ Остановить» (с текстом — стоп+steer-отправка); точку статуса не
  показывать при нормальном соединении; кнопка отправки приглушена
  (`onSurface` ~88%); меню thinking/permissionMode — активный пункт
  отмечен, подписи локализованы, thinking скрыт при `reasoning==false`;
  `ModelPickerSheet` — иконки возможностей в метаданные справа, без
  текстового дубля `зрение`, плейсхолдер поиска 1 строкой, спиннер
  `16dp/2dp`.
- **4.2** `fix(ui,docs): stroke Diagnostics icon, sidebar polish,
  localized ages & errors, empty state, docs sync`: контурная иконка
  диагностики; удалить `Tune`-заглушку в сайдбаре, объединить тему+
  `AMOLED` в одну строку, `.clip` на контейнер недавних сессий,
  приглушить `(i)`; `formatRelativeAge` локализован (EN/RU), ошибка
  drill-in в ресурсы, пустой экран — 2-строчные элементы; синхронизация
  `pr-d-interface-rules.md`, `PLAN.md`, `plan-execution-state.md`
  (закрыть P3 `InMemorySessionLog::fork`).

### Волна 5 — После зелёного CI Волн 1–4

- **5.1** `feat(ui): manual compaction UX, FoldedApproval scroll-link,
  360dp ApprovalCard layout`: кнопка `Сжать контекст` + баннер при
  `ctx ≥ 85%` (single-flight, «Контекст сжат: N → M»); тап по
  `FoldedApprovalRow` раскрывает `TurnDigest` и скроллит к `call_id`;
  кнопки `ApprovalCard` — `FlowRow`/2 яруса (baseline обновить).
- **5.2** `feat(rewind): 3-way rewind (both/chat_only/files_only) with
  bounded diff preview`: `SessionRewindParams.mode` опционален
  (`both` по умолчанию); `files_only` без обрезки журнала (+`mutation_epoch`);
  `session.rewind_preview` ≤64 KiB через `GitPort`; 3-режимный диалог.
- **5.3** `feat(context): estimated ContextBreakdown in ContextUsage and
  SessionInfoSheet visual breakdown`: опциональный `ContextBreakdown
  {system,tools,conversation,tool_results,summary, estimated:true}` +
  DTO; счёт только на границах пересчёта `ContextUsage`, `tools_tokens`
  кэшируется в `roster_latch`; сегмент-полоса + легенда с пометкой
  «~оценка» рядом с авторитетным `used_tokens`.
- **5.4** (опционально) `feat(workspace): read-only All files bottom
  sheet`: шит дерева воркспейса через ограниченный read-only
  `workspace.list` RPC поверх `FileSearch`/`pi-walker`, без вкладок.
- **5.5** P3-точечно: `outline_code` skip аннотаций; salvage usage с
  compaction/synthetic; fd lazy memory store; скан artifacts в
  `restore_inactive_rewind_checkpoint`.
  (disposition 2026-12-30: outline + salvage — done, см. статус выше;
  fd lazy — уже ленивый `SqliteMemoryPort`; artifacts scan — отложен
  до дизайна порта.)
- **5.6** Верификация: E.3 перезапуск (гейт — квота эндпоинта) и живой
  Device Smoke (≤3 `follow_transition`/свайп, 0 `durMs>60s`, 0 крашей
  после SwipeUpClean, PSS :router ≤100 МБ, 90 Гц, SAF, drill-in+
  `AllowAlways`, рендер `**3. \`glob\` — \`**/*\`**`, FullView без wrap,
  `ApprovalCard` 360dp).

## Дополнение 6 — ATT-24: полная доводка UI/UX Android-клиента (2026-12-30)

**Статус:** волны 1.1–4.2 — done (все SHIP; компиляция и тесты
подтверждены CI, см. ниже); волна 5 — docs-sync по `pr-d-interface-rules.md`,
`PLAN.md`, `plan-execution-state.md` выполнен; чеклист приёмки:
7 PASS, 2 PENDING (360dp+1.3x, обе темы — визуальные проверки на
устройстве) — результаты в `plan-execution-state.md`, раздел
ATT-24. CI — run `52782231176` на `0551ae15df`: success (Rust,
Gradle compile/tests, detekt, ktlint, lint, APK). Предшественники
`52777941485`/`52776244680` — failure компиляции, закрыты
фиксами `c3468684`, `f58e1735`, `0551ae15df`. Правила процесса —
как в Supplement 5 + добавки брифа: 1 подпункт = 1 атомарный коммит
+ независимый Reviewer + Termux-гейты (rustfmt/ktlint/DTO/контракты/
docs/diff-check); тяжёлое — CI. Никаких заглушек/TODO/дублирующего UI;
0 захардкоженных цветов вне темы (обе темы AMOLED+Light контрастны);
новые компоненты — чистыми файлами (`ToolContainer.kt`,
`ToolMetaPills.kt`, `SyntaxHighlighter.kt`, `FullViewSheet.kt`,
`MessageActionBar.kt`, `ContextUsedPopup.kt`, `ComposerPanel.kt`),
без новых подавлений detekt-baseline; зоны касания ≥48dp
(`minimumInteractiveComponentSize()`); метрики — `tnum`/моноширинно.
Правок `aragent-engine` нет, кроме точечного фикса ниже и проверки
статуса `Прервано`, если баг на стороне движка.

**Supersession:** решения ATT-24 заменяют конфликтующие UI-нормы
`docs/specs/chat-ui-design-system.md` (§§6, 8, 9, 12),
`docs/status/chat-containers-unification.md` (§§1.1–1.2) и UI-пункты
Supplement 5 (3.2 two-compartment Bash, 3.3 per-message actions/footer,
4.1 композер) — docs-sync волны 5 по плану охватывает только
`pr-d-interface-rules.md`, `PLAN.md` и `plan-execution-state.md`;
прочие нормативные доки — вне объёма волны 5 (это производное
решение исполнения, Supplement 6; в дословном брифе
Supplement 7 отдельного поручения про них нет).

**Решённые пункты владельца (2026-12-30, реализованы):** меню `⋮`
у ассистента — «Копировать как текст» (plain-text strip) и
«Ответвить отсюда» (существующий путь fork); пометка `??Ответвить`
снята — `Fork` привязан к ресурсу `message_branch_here`
(`Ответвить`/`Branch from here`); кнопка сжатия — контурный
`AragentIcons.Outlined.ServerStack` (стек серверных блоков), не
`History`. cache/fresh по последнему ходу и FAB
`min(240dp, viewport ленты)` владельцем приняты как есть;
подсветка `input` у Bash/Eval включена (stdout plain — ок);
светлая тема `CodeBlockCard` — инверсия тонов принята, контраст
проверяется на Device Smoke.

**Поправка локации `Some(128)` (верифицировано по коду):** сырого
`Debug`-формата exit в `crates/aragent-android/src/shell.rs` нет;
источник — `crates/aragent-engine/src/tools/bash.rs:238`
(`command exited with {:?}` → `Some(128)`). Фикс 1.1 правит её.

**Добавка владельца про иконки:** иконки рисовать/брать векторами по
примеру данных, дважды проверять корректность отображения, отдельный
дизайнер-агент на иконки файлов в духе VS Code при отсутствии
спецификации в плане. Контракт имён: `AragentIcons.Outlined.FileSheet`
(простой контур листа, не `FileCopy`), `AragentIcons.Outlined.GrepMatch`
(пустой кружок сверху + стрелка снизу), Folder/Subject/Memory — по
существующим Material-именам из `AragentIcons.kt`.

### Волны и коммиты

- **1.1** `fix(shell,ui): format exit code without Some(...) and replace
  tool headers with icon meta pills`: exit-формат (`bash.rs:238`) +
  unit-тест; набор контурных иконок 12–13dp в `AragentIcons.kt`
  (дизайнер-агент) + новый `ToolMetaPills.kt` (пилюли справа:
  Read `[≡] N|a-b`/`[📄] N`, Write `[📄] N | [≡] M`, Edit `+a/-d`,
  Bash/Eval время без иконки и без `×1`, Grep `[📄] N | [⭡○] M`,
  Glob `[📁] N`, Task Explorer/Reviewer+индикатор, Memory `[▣] N|[✓/⊘]`,
  Todo/Ask счётчики, Git/Web иконки; ошибка — красная пилюля одним
  словом/числом, кап ≤2× числовой пилюли); unit-тесты форматирования.
- **1.2** `fix(chat-ui): unified input/output tool container, real nested
  scroll, header-only FullView, no expand jump`: новый `ToolContainer.kt`;
  единая шапка (без иконки тула, тул тусклым жирным, ↗ только в шапке
  при overflow/truncated/tabs>1 — плавающие дубли удалить с `rg`-доказательством,
  шеврон; перенос input по реальному `TextMeasurer`-overflow);
  единый бордер `outlineVariant` r8 (без чёрной щели), input без фона
  всегда wrap, output приглушённый + gutter + плавающая Wrap-иконка,
  ошибки красным текстом на обычном фоне; multi-file Read строки ≥48dp →
  FullView на вкладке файла; настоящий nested vertical+horiz скролл
  (потолки input ~120dp/output ~220–240dp, перехват только при
  `maxValue>0` в направлении жеста) + fade-полоса скролла; тело в одном
  `item(key=callId)`, `toggleExpand` → `USER_INSPECTING` до изменения;
  unit-тесты nested/overflow/follow-state.
- **1.3** `feat(chat-ui): tabbed FullView with tool title, file paths,
  dynamic gutter and unified icon order`: новый `FullViewSheet.kt` +
  модель `FullViewTab`; шапка тул+путь + `[Wrap][Copy][×]`; вкладки
  multi-file и Bash/Eval (Команда/Вывод), `1/N`, независимые gutter/copy;
  gutter по числу цифр max-строки; `wrap=false` дефолт Bash/Eval/Git;
  unit-тесты разбиения вкладок.
- **2.1** `feat(chat-ui): compact turn-only footer on every turn and fix
  false Interrupted status`: удалить `AssistantMessageFooter` полностью
  (`rg`=0); один сжатый `ChatTurnFooter` под каждым ходом (слева время
  `14:39:28`, справа `↑in ↓out [cache] speed`, tnum, без обрезки 360dp/
  1.3x, скорость скрывается первой); починить ложное `Прервано`
  (`TimelineProjector`/`AgentChatViewModel`) + регрессионный тест.
- **2.2** `feat(chat-ui): semantic group headers with dynamic overflow +K
  and aligned feed axes`: категории Explored/Ran/Edited/Web searches/
  Fetched/Subagents/Memory/Todo/Asked через strings; `SubcomposeLayout`/
  `TextMeasurer` — только целые категории + `+K` + шеврон; глагол тусклый,
  число обычное; выровнять левую ось, полоса группы только вдоль карточек;
  unit-тесты группировки и +K.
- **2.3** `feat(ui): unified top contextual action bar on long-press and
  lag-free text selection modal`: удалить `UserMessageActionsRow` и
  копирование из футеров (`rg`=0); убрать `SelectionContainer` с ленты;
  новый `MessageActionBar.kt` — верхний контекстный бар по long-press
  (User: ←/Копировать/Выделить/??Ответвить/Перемотать без History;
  Assistant: ←/Копировать Markdown/Выделить/⋮), модальный лист выделения
  одного сообщения (Копировать/Цитировать `> ...` в композер);
  unit-тесты выбора/закрытия/цитаты.
- **3.1** `feat(ui): unified 2-row Gemini-style composer with 4-state
  indicator, smooth growth and bottom-center jump FAB`: новый
  `ComposerPanel.kt` поверх `ChatComposerCore`/`ChatStatusBar`: 2 ряда
  в окне с рамкой, `[+]`, единый `BasicTextField` (Enter=`\n`, send кнопкой/
  Ctrl+Enter, `×` удалён), рост до 280dp с `animateContentSize` + fullscreen
  handle без пересоздания поля; нижний ряд: 4-state индикатор
  (idle/working/waiting/error), блок модель+thinking (2 тап-зоны ≥48dp),
  режим разрешений одним словом (YOLO/Авто/Спрос/Чтение); оверхед-баннер
  сессии над композером со стеком Composer→Approval→Banner→TodoBar(48dp);
  FAB `[↓]` низ-центр, показ только >240dp/>1 экрана.
- **3.2** `feat(ui): enlarged real-scale TopBar ctx bar, Context Used
  popup, server-stack compact popover, TopBar scrim`: новый
  `ContextUsedPopup.kt`; ctx-бар реальной доли `context_window`
  (мин. риска 2dp, разделение cache/fresh), кликабельный; попап:
  тремап `ContextBreakdown` + сноска о масштабировании, `Added over time`
  график по `TurnSummary.usage`, списки Session/Setup & rules; кнопка
  сжатия (стек серверов) + confirm-popover; scrim 8–12dp + hairline при
  `canScrollBackward`.
- **4.1** `feat(chat-ui): async monochrome foreground syntax highlighting
  across tools and Markdown`: новый `SyntaxHighlighter.kt`
  (`Dispatchers.Default`, LRU `(lang,hash)`, порог ≤500 строк/≤64КБ);
  языки Kotlin/Rust/Python/JS/TS/JSON/YAML/TOML/Bash/SQL/HTML/XML/CSS/C/C++/Go/Java;
  только foreground 3–4 монохромных оттенка темы, 0 цветных фонов; дифф-строки:
  `+`/`-` цвета главенствуют. Unit-тесты токенизатор/кэш/порог.
- **4.2** `feat(chat-ui): drawBehind inline-code pills, unified Markdown
  special containers, 90Hz Compose optimizations`: inline-code на
  `drawBehind` r4 с разбиением по визуальным строкам + кэш layoutResult;
  отступ после списков; спецконтейнеры: файл-иконка+путь `…/dir/file.py`,
  `[Wrap][Copy]`, шапка темнее output но светлее чата, без пустой 34dp
  полосы; `LazyLayoutCacheWindow(150/100dp)` + `contentType`; приглушить
  разделитель ходов; `HapticFeedback` на раскрытие/копирование/композер/Stop.
- **Волна 5:** docs-sync (`pr-d-interface-rules.md`, `PLAN.md`,
  `plan-execution-state.md`) + обязательный чеклист: `rg`=0 для
  `AssistantMessageFooter`, плавающих `↗`, `UserMessageActionsRow`,
  `SelectionContainer` вокруг `LazyColumn`, `Some(` в exit-сообщениях,
  захардкоженных `#000/#FFF` в новых файлах; проверки 360dp+1.3x, обе
  темы, CI (Rust+Gradle+detekt+ktlint).

---

## Supplement 7 (ATT-25): оригинальное поручение владельца — эталон сверки

Записано дословно 2026-12-30 по поручению владельца («запиши план и
исполняй»). Supplement 6 выше — производный план исполнения; при
расхождениях эталоном сверки является этот текст. Отклонения кода от
него перечислены в `docs/status/plan-execution-state.md` (ATT-24) и
исправляются без послаблений.

Выполни полную доводку UI/UX Android-клиента (и точечный фикс
`Some(128)` в `aragent-android/src/shell.rs`) строго по 5 волнам ниже.

### 0. Жёсткие правила и границы исполнения (нельзя срезать углы)

1. **Процесс:** 1 волна = атомарные коммиты по подпунктам
   (Conventional Commits, автор
   `SklUpp <243209465+SklUpp@users.noreply.github.com>`). После каждого
   коммита — независимый read-only `Reviewer` + лёгкие Termux-гейты
   (`rustfmt --edition 2024 --check`, `ktlint --editorconfig .editorconfig`,
   `python3 scripts/gen-protocol-dto.py --check`,
   `python3 scripts/enumerate-contracts.py --check`,
   `python3 .github/scripts/check-docs.py`, `git diff --check`).
   Тяжёлые сборки/тесты — на CI.
2. **Анти-халтура:**
   - Никаких заглушек, `TODO`, демо-данных или оставленного рядом
     старого дублирующего UI (удалять старые ветки полностью и
     подтверждать `rg`).
   - Никаких захардкоженных цветов (`Color.Black`/`Color.White`/`0xFF...`)
     вне темы — обе темы (**AMOLED** и **Light**) обязаны оставаться
     контрастными.
   - Новые компоненты выносить в чистые файлы (`ToolContainer.kt`,
     `ToolMetaPills.kt`, `SyntaxHighlighter.kt`, `FullViewSheet.kt`,
     `MessageActionBar.kt`, `ContextUsedPopup.kt`, `ComposerPanel.kt`),
     **не добавляя новых подавлений** в `.github/detekt-baseline.xml`
     (обновлять baseline только при неизбежном изменении существующей
     сигнатуры).
   - Никаких правок в `aragent-engine` (кроме проверки статуса
     `Прервано`, если баг на стороне движка; 0 `std::fs`, токенный
     инвариант `total_prompt = input_tokens + cache_read_tokens`,
     0 `$` в футерах).
   - Все интерактивные элементы обязаны иметь невидимую зону касания
     `≥ 48dp` (`minimumInteractiveComponentSize()`).
   - Все числа метрик (время, проценты, токены, скорость, счётчики
     пилюль, номера строк) рендерить с `fontFeatureSettings = "tnum"`
     или моноширинным шрифтом.
3. **Перед правкой обязательно прочитать локально:** `ChatToolCards.kt`,
   `ToolPresentation.kt`, `BlockContainers.kt`, `FullTextDialog` /
   `ReadWritePresentation.kt`, `TurnDigest.kt`, `ChatTurnFooter.kt`,
   `ChatTimelineComponents.kt`, `TimelineProjector.kt`,
   `ChatComposerCore.kt`, `ChatStatusBar.kt`, `AgentChatScreen.kt`,
   `AgentChatViewModel.kt`, `AgentSheets.kt`, `RichContent.kt`,
   `AragentIcons.kt`, `FollowScrollMachine.kt`,
   `crates/aragent-android/src/shell.rs`.

### ВОЛНА 1 — Единый контейнер тулов, скролл `1b`, пилюли, прыжок раскрытия и `FullView`

#### 1.1 `fix(shell,ui): format exit code without Some(...) and replace tool headers with icon meta pills`

- **`crates/aragent-android/src/shell.rs`:** заменить сырой `Debug`-вывод
  `Some(128)` на чистое `exit 128` (плюс unit-тест).
- **`AragentIcons.kt` + `ToolMetaPills.kt`:** создать единый набор
  простых контурных иконок `12–13dp` (`Outlined`):
  - **Иконка файла** (один простой контур листа, **НЕ `FileCopy`**) —
    используется везде для файлов (`Read` мульти, `Write`, `Edit`
    мульти, `Grep`, `Git`, Markdown файловые контейнеры).
  - **Иконка строк** (3 простые линии `Subject`/`FormatAlignLeft`).
  - **Иконка `Glob`/`Find`:** простая контурная папка (`Folder`).
  - **Иконка `Grep`/`AstGrep` вхождений:** кастомный
    `AragentIcons.GrepMatch` — пустой кружочек сверху, в который снизу
    входит стрелка.
  - **Иконка `Memory`:** простая контурная иконка памяти/чипа
    (`Memory`, не сложный мозг).
  - **Время (`Bash`/`Eval`):** **без иконки**.
- **Пилюли справа в шапке (`surfaceContainerHigh`, `radius 6dp`, без
  рамки, `tnum`, без текстовых единиц):**
  - `Read` (1 файл): `[≡] N` или `[≡] a-b` (дефис); `Read` (мульти):
    `[📄] N`.
  - `Write`: `[📄] N | [≡] M`.
  - `Edit`/`ApplyPatch`/`AstEdit`: `+a/-d` (приглушённый
    зелёный/красный), если мульти — `[📄] N | +a/-d`.
  - `Bash`/`Eval`: `198 мс` (без иконки, удалить ложный бейдж `×1`).
  - `Grep`/`AstGrep`: `[📄] N | [⭡○] M`.
  - `Glob`/`Find`: `[📁] N`.
  - `Task`: `Explorer`/`Reviewer` (в live — `Explorer | [особый 10dp
    индикатор активности] <текущий тул>` с throttle `250–300ms` и
    `AnimatedContent`; после завершения второй слот схлопывается,
    2-й финальный статус отложен).
  - `Memory`: `[▣] N | [✓]` или `[▣] N | [⊘]` (ошибки как в
    `Bash`/`Eval`).
  - `Todo`: `[☑] done/total`; `Ask`: `[?] answered/total`.
  - `Git`: только иконки (`[⑂] branch` или `[📄] N`); `WebSearch`:
    `[🌐] N`; `WebFetch`: `[🔗] size/code`.
  - **Ошибка (любой тул):** красная пилюля с **одним словом** или
    **числом** (`128`, `Timeout`, `Denied`, `Parse`); жёсткий кап
    ширины `≤ 2×` ширины стандартной числовой пилюли, остаток режется
    с фейдом/многоточием.
- Unit-тесты на форматирование всех типов пилюль и обрезку длинной
  строки ошибки.

#### 1.2 `fix(chat-ui): unified input/output tool container, real nested scroll, header-only FullView, no expand jump`

- **Шапка тула (единая для свёрнутого и раскрытого вида):**
  - Слева **убрать иконку инструмента**; название тула — **жирным и
    тусклым тоном** (приглушённее основного текста и `input`), рядом
    `input` обычной яркости.
  - В свёрнутом виде `input` режется по правилам с адаптацией под тип
    тула (`edit`/`read`/`bash`, пути усекать с начала `…/dir/file`).
  - Справа: пилюли из 1.1, **динамическая `↗`** (показывается **только**
    при `inputOverflows || outputOverflows || isTruncated ||
    tabs.size > 1`, строго в шапке — **полностью удалить** все
    плавающие дубли `↗` поверх текста кода и вывода, проверить `rg`!),
    и постоянный шеврон справа.
  - **Перенос `input` при раскрытии:** измерять реальное переполнение
    1 строки шапки (`TextMeasurer`/`SubcomposeLayout`, НЕ
    `length > 30`!) с учётом пилюль, `↗` и шеврона. Если не влезает —
    `input` целиком переезжает в верхний отсек `input` контейнера.
- **Сборка `input`/`output` (единая для `Bash`, `Eval`, `Read`,
  `Write`, `Edit`, `ApplyPatch`, `AstEdit` и остальных):**
  - Вся сборка обёрнута в **тонкий, неяркий, небелый border**
    (`outlineVariant`, `radius 8dp`); тем же бордером разделяются
    `input` и `output` (убрать 2 отдельные карточки с чёрной щелью
    в `Bash`).
  - **`input`:** без собственного фона (фон темы), текст обычной
    яркости, выравнивание строго по левому краю с минимальными
    отступами, **всегда переносится** (`wrap = true`).
  - **`output`:** с тональным фоном, текст **приглушённой яркости**
    (как заголовок инструмента), левое выравнивание без пустой верхней
    полосы, компактный динамический gutter номеров строк для
    `Read`/`Write`/`Edit`, **плавающая иконка `Wrap`** справа сверху
    (с явной подсветкой ON/OFF, полупрозрачной подложкой и лёгким
    затуханием при скролле).
  - **Ошибки:** красный текст ошибки на **обычном** для своей секции
    фоне (убрать бордовый фон на весь `stdout` у `Bash`).
  - **Multi-file `Read`:** монохромная простая иконка файла (убрать
    синие иконки), высота каждой строки файла `≥ 48dp`, путь
    `…/dir/file` + диапазон (`10-55`), тап открывает `FullView` сразу
    на вкладке этого файла.
- **Реальный рабочий скролл (`1b`) внутри `input`/`output`:**
  - Потолок высоты (`input` ~`120dp`, `output` ~`220–240dp`) +
    `NestedScrollConnection`, потребляющий вертикальный жест **только
    если `maxValue > 0` и можно скроллиться в направлении жеста**, и
    отдающий его `LazyColumn` на границах. Короткие блоки
    (`maxValue == 0`) никогда не перехватывают прокрутку ленты.
  - В `output` при `wrap = false` работает горизонтальный скролл (не
    рвёт `ls -la` и таблицы).
  - Рисовать **тонкую затухающую микро-полосу прокрутки** через
    `drawWithContent` при активном скролле (fade-out ~800ms).
- **Устранить прыжок при раскрытии/сворачивании:**
  - Шапка и раскрытое тело обязаны жить внутри **одного
    `item(key = callId)`** в `LazyColumn` (не менять индексы соседних
    `items`).
  - При ручном `toggleExpand` переводить `FollowScrollMachine` в
    `USER_INSPECTING` до изменения состояния и запрещать программный
    доскролл.
- Unit-тесты на `NestedScrollConnection` (короткий vs длинный блок,
  границы), overflow-перенос `input` и стабильность состояния
  `FollowScrollMachine` при `toggleExpand`.

#### 1.3 `feat(chat-ui): tabbed FullView with tool title, file paths, dynamic gutter and unified icon order`

- Унифицировать `FullViewSheet` через модель `FullViewTab(title,
  fullPath, content, language, startLine, isDiff, defaultWrap)`.
- Шапка: имя инструмента + полный путь/имя активной вкладки + единый
  порядок иконок `[Wrap (ON/OFF)] [Копировать] [×]` (синхронизировать
  порядок с код-блоками в чате) + тонкий разделитель под шапкой.
- Для multi-file (`Read`/`Write`/`Edit`/`ApplyPatch`/`AstEdit`) —
  горизонтальные прокручиваемые вкладки с позицией `1/N` (для
  `Bash`/`Eval` — вкладки `Команда` / `Вывод`; при 1 вкладке полосу
  вкладок не показывать). У каждой вкладки независимая нумерация строк
  и копирование только активной вкладки.
- Ширина колонки номеров строк (gutter) рассчитывается строго по числу
  цифр максимальной строки + тонкая вертикальная граница; `wrap =
  false` по умолчанию для `Bash`/`Eval`/`Git`.
- Unit-тесты на разбиение вкладок multi-file
  `Read`/`Write`/`Edit` и `Bash` (без склейки и пустых строк).

### ВОЛНА 2 — Единый футер хода, семантические заголовки групп и верхний бар действий

#### 2.1 `feat(chat-ui): compact turn-only footer on every turn and fix false Interrupted status`

- **Удалить `AssistantMessageFooter`** полностью (под промежуточными
  фразами и в конце хода — проверить `rg`!).
- Рендерить **один сжатый `ChatTurnFooter` под каждым `turn`**
  независимо от состава выхода (один тул / один текст / thinking +
  тулы + текст / только тулы).
- Вёрстка без пустых провалов, выравнивание частей по краям контента,
  `tnum`, без обрезки на `360dp` (и `fontScale 1.3x`):
  - **Слева:** только время (`14:39:28`, без длительности операции).
  - **Справа:** `↑ in` · `↓ out` · `[иконка кэша] cache` · `скорость`
    (`116 т/с` / `t/s`). Всё остальное убрать (в т.ч. копирование из
    футера и `длит`). При экстремальной нехватке ширины скрывать
    `скорость`, никогда не резать `in`/`out`/`cache` и время.
- Диагностировать и починить баг, при котором завершённый ответ
  ассистента помечается статусом `Прервано` в `TimelineProjector` /
  `AgentChatViewModel` + регрессионный тест.

#### 2.2 `feat(chat-ui): semantic group headers with dynamic overflow +K and aligned feed axes`

- Перевести заголовки групп действий (`TurnDigest.kt`) на
  семантические категории (через `strings.xml` / компактные метки):
  - `Explored` + `N searches` (`read`, `grep`, `glob`, `find`)
  - `Ran` + `N commands` (`bash`, `eval`, `git`)
  - `Edited` + `N files` (`edit`, `write`, `apply_patch`, `ast_edit`)
  - `Web searches` + `N` (`web_search`)
  - `Fetched` + `N pages` (`web_fetch`)
  - `Subagents` + `N` (`task`)
  - `Memory` + `N` (`memory`, `session_search`)
  - `Todo` + `N` (`todo`, с числом)
  - `Asked` + `N` (`ask`)
- Склейка через `·`. Реализовать пошаговый подбор помещающихся
  категорий (`SubcomposeLayout`/`TextMeasurer`), чтобы в строку
  попадали **только целые категории** без обрезки посреди слова, а всё
  непоместившееся складывалось в числовой индикатор `+K` (оставшихся
  операций) + шеврон в конце.
- Типографика: статус/глагол (`Explored`, `Ran`, `Edited`,
  `Subagents`…) — **тусклым** (как имя тула), число + доп. текст
  (`2 commands`, `3 files`, `5 searches`) — **обычной яркости**.
- Выровнять левую ось ленты (убрать выступы иконок и смещения);
  вертикальную полосу группы рисовать **только вдоль вложенных
  карточек** (не вдоль шапки группы); вложенные шевроны сделать
  визуально приглушённее группового.
- Unit-тесты на группировку всех категорий и динамический `+K`
  overflow.

#### 2.3 `feat(ui): unified top contextual action bar on long-press and lag-free text selection modal`

- **Удалить** дублирующую строку кнопок под сообщениями
  (`UserMessageActionsRow`) и остатки кнопок копирования из футеров
  (`rg`-проверка).
- **Убрать** `SelectionContainer` с `LazyColumn` и карточек сообщений
  в ленте (убирает лаги скролла и конфликт жестов).
- По долгому тапу на сообщение пользователя или ассистента:
  - подсвечивать выбранное сообщение и открывать **верхний
    контекстный action bar** поверх `TopBar` (`BackHandler` и тап вне
    сообщения закрывают бар);
  - **Пользователь:** `[←]` · `[Копировать]` ·
    `[Выделить / Цитировать]` · `[Ответвить]` ·
    `[Перемотать (иконка Undo/Replay без циферблата — НЕ History из
    TopBar!)]`;
  - **Ассистент:** `[←]` · `[Копировать Markdown]` ·
    `[Выделить / Цитировать]` · `[⋮]` (`Копировать как текст`,
    `Ответвить отсюда`).
- **`[Выделить / Цитировать]`:** открывает лёгкий модальный лист с
  текстом **одного этого сообщения** в нативном `SelectionContainer`
  и двумя кнопками (`Копировать`, `Цитировать в чат` → вставка
  `> ...` в композер).
- Unit-тесты на состояния выбора сообщения, закрытие и вставку
  цитаты.

### ВОЛНА 3 — Единый 2-рядный композер, оверхед-баннер, FAB `[↓]`, `TopBar` `ctx` и попап

#### 3.1 `feat(ui): unified 2-row Gemini-style composer with 4-state indicator, smooth growth and bottom-center jump FAB`

- Пересобрать `ChatComposerCore.kt` + `ChatStatusBar.kt` в **единый
  контейнер-окно из 2 рядов** с тонкой рамкой `outlineVariant` и
  `navigationBarsPadding()`:
  - **Верхний ряд:** `[+]` слева, единый `BasicTextField`
    (`TextFieldState`) по центру (`ImeAction.Default` — Enter
    вставляет `\n`, отправка по кнопке и `Ctrl+Enter`; черновик
    нормальной яркости; сброс фантомного курсора при скрытии IME),
    спокойный тональный `[>]/[■]` справа (не ослепляющий белый круг).
    **Кнопку очистки `×` удалить полностью.**
  - При росте текста `[+]` и `[>]/[■]` остаются прижаты к **низу**
    верхнего ряда (`Alignment.Bottom`). Поле плавно
    (`animateContentSize`) растёт вверх до потолка **`250–300dp`**
    (например, `280dp`) с тонкой затухающей микро-полосой прокрутки;
    на пределе появляется верхняя шапка с ручкой `—` для
    полноэкранного разворачивания **без пересоздания `BasicTextField`
    и потери фокуса IME**.
  - **Нижний ряд внутри того же окна:**
    - 4-состоянный индикатор: `idle` (спокойная точка), `working`
      (пульсация), `waiting` (ожидание approval/ask/retry —
      акцентный/янтарный), `error` (красный);
    - единый визуальный блок `модель + thinking` с минимальным
      обособлением и 2 тап-зонами (`≥ 48dp` по высоте): модель →
      `ModelPickerSheet`, `thinking` (скрыт при `reasoning == false`) →
      всплывающее меню со всеми доступными уровнями + `off` + `свой`;
    - режим разрешений **одним коротким словом** (`YOLO`, `Авто`,
      `Спрос`, `Чтение`) с минимальным обособлением → выпадающий
      список (исправляет обрезку `Разрешить вс`).
- **Оверхед-баннер сессии над композером:** компактный выплывающий
  вверх блок с кнопкой закрытия `×` справа для статусов/ошибок уровня
  сессии (сжатие `N → M`, rewind, ошибка/ретрай). Жёсткий стек снизу
  вверх: `Composer` → `Approval` → `OverheadBanner` →
  `TodoFloatingBar (48dp)`.
- **FAB `[↓]`:** перенести в **низ по центру** над доком
  (`Modifier.graphicsLayer`, `34–36dp` полупрозрачный круг),
  показывать только при отскролле вверх `> 240dp` / `> 1` экрана.

#### 3.2 `feat(ui): enlarged real-scale TopBar ctx bar, Context Used popup, server-stack compact popover, TopBar scrim`

- **`TopBar` `ctx`-бар:** увеличить по ширине и высоте; рисовать
  **реальную долю от `context_window`** (убрать баг 100%-заполнения
  при `<1%`, оставив видимую минимальную риску `2dp` при `used > 0`)
  с визуальным разделением `cache_read` и свежего ввода внутри
  заполненной части. Сделать кликабельным.
- **Попап `Context used` по тапу на `ctx` (`ContextUsedPopup.kt`):**
  компактный шит/попап по структуре референса:
  - `Context used` тремап по категориям из `ContextBreakdown` +
    честная сноска о масштабировании оценки к `input + cache_read`
    провайдера (0 демо-хардкода);
  - `Added over time` (`Added | Total | Cache`) — столбчатый график,
    построенный прямо в Kotlin по завершённым `TurnSummary.usage`
    текущей сессии;
  - списки `Session` и `Setup & rules` с полосами и процентами.
- **Кнопка сжатия рядом с `ctx`:** иконка **вертикального стека
  серверов** (`Dns`/`Storage` контурная); тап открывает компактный
  dropdown/popover с подтверждением (`Сжать контекст?` + текущий
  процент/токены).
- **Граница `TopBar`:** `8–12dp` верхний градиентный scrim + `0.5dp`
  hairline при `canScrollBackward == true` (убирает распиливание
  текста под шапкой).

### ВОЛНА 4 — Монохромная подсветка синтаксиса, Markdown-контейнеры и 90–120 Гц

#### 4.1 `feat(chat-ui): async monochrome foreground syntax highlighting across tools and Markdown`

- Реализовать чистый Kotlin-лексер (`SyntaxHighlighter.kt`) на
  `Dispatchers.Default` (`produceState`) с LRU-кэшем `(lang, hash)` и
  порогом `≤ 500 строк && ≤ 64 КБ` (выше — plain text).
- Поддерживаемые языки: Kotlin, Rust, Python, JS/TS, JSON, YAML/TOML,
  Bash/Shell, SQL, HTML/XML/CSS, C/C++/Go/Java.
- Только **foreground-цвет текста** (3–4 сдержанных монохромных оттенка
  из темы, 0 цветных фонов): применить в `Read`, `Write`, `FullView`,
  Markdown код-блоках с языком, `Eval` (`input`), `Bash` (`input`
  команды/флаги/строки/пайпы), контекстных строках
  `Edit`/`ApplyPatch`/`AstEdit` (на `+`/`-` строках диффа главными
  остаются приглушённый зелёный/красный).
- Unit-тесты на токенизацию, кэш и порог >500 строк.

#### 4.2 `feat(chat-ui): drawBehind inline-code pills, unified Markdown special containers, 90Hz Compose optimizations`

- **Inline-code (`RichContent.kt`):** перевести на скруглённые
  `drawBehind`-пилюли (`radius 4dp`, мягкая альфа) с разбиением по
  визуальным строкам (`getLineForOffset(start)..getLineForOffset(end)`,
  кэш `remember(layoutResult, annotated)`) и вертикальным
  центрированием одиночных вставок. Увеличить межпараграфный отступ
  после маркированных списков.
- **Спецконтейнеры Markdown (код-блоки / файловые блоки):** в шапке
  простая иконка файла + путь, **срезанный в начале**
  (`…/dir/file.py`), единый порядок кнопок `[Wrap (ON/OFF)]
  [Копировать]`; шапка/`input`-блок чуть **темнее `output`**, но
  **светлее фона чата**, плюс та же тонкая рамка и разделитель;
  компактные отступы и отсутствие пустой 34dp полосы у безымянных
  блоков.
- **90–120 Гц и полировка:** подключить
  `LazyLayoutCacheWindow(ahead = 150.dp, behind = 100.dp)` +
  `contentType` для каждого вида строк `LazyColumn`; приглушить
  разделитель между ходами; добавить лёгкий `HapticFeedback` на
  раскрытие тулов, копирование, разворачивание композера и
  `Stop`/`Approval`.

### ВОЛНА 5 — Синхронизация документации и контрольный чеклист приёмки

- Обновить `docs/status/pr-d-interface-rules.md`, `PLAN.md` и
  `docs/status/plan-execution-state.md` под новую визуальную
  спецификацию (иконочные пилюли, единый контейнер `input`/`output`,
  верхний контекстный бар, 2-рядный композер, попап `Context used`).
- **Обязательный чеклист самопроверки перед сдачей:**
  1. `rg` подтверждает: `0` вхождений `AssistantMessageFooter`, `0`
     плавающих дублей `↗` внутри тел тулов, `0` вхождений
     `UserMessageActionsRow`, `0` `SelectionContainer` вокруг
     `LazyColumn`, `0` `Some(` в сообщениях об ошибках `shell.rs`,
     `0` захардкоженных `#000`/`#FFF` в новых файлах.
  2. На `360dp` и `fontScale = 1.3x`: футер не обрезается, нижний ряд
     композера не обрезается (`Разрешить вс` невозможен),
     семантический заголовок группы не рвётся посреди слова, красная
     пилюля ошибки `≤ 2×` ширины числовой.
  3. Проверены обе темы (**AMOLED** и **Light**) и все unit-тесты на
     CI (Rust + Gradle + detekt + ktlint).

…иконки нарисовать/взять векторы по примеру данных (дважды проверить
корректность отображения) + отдельного агента на иконки файлов по
примеру visual code иконок, если в плане не сказано.

---

## Supplement 8 (ATT-26): повторная выдача брифа ATT-25

2026-12-30 владелец повторно выдал тот же бриф (ATT id=26, «запиши
план и исполняй») с той же хвостовой добавкой про иконки. Текст
волн 0–5 совпадает с Supplement 7 по контрольным фразам дословно;
новых требований нет, эталоном сверки остаётся Supplement 7.
Исполнение волн 1–5 и strict-сверки с Supplement 7: коммиты
`852afb22` (срез A), `1d0e0b76` (срез C), `b9a37175` (срез B),
`307d1864` (parent fixes), `0fd1fce6` (запись Supplement 7);
вердикты StrictAtt25Audit (FIX-FIRST, 36 отклонений) →
ReviewStrictBlock (FIX-FIRST) → ReviewStrictBlock2 (SHIP). Открыто:
5.6 E.3 (квота эндпоинта) и Device Smoke (установка APK — по команде
владельца). Хвостовая добавка про иконки файлов: план §1.1
предписывает простую контурную иконку листа везде для файлов, а
`docs/specs/chat-ui-design-system.md` запрещает графику vscode-icons
(CC BY-SA 4.0) — конфликт буквального §1.1 с добавкой. Владелец
добавку подтвердил повторно (ATT-26 + отдельное указание искать
аналоги и не глушить конфликты): приоритет у добавки для шапок
файлов, пилюли §1.1 остаются контурными. Аналоги по лицензиям:
Material Icon Theme и Catppuccin — MIT (первоисточники проверены);
арт vscode-icons — CC BY-SA, копирование запрещено. Отдельный
дизайнер-агент рисует/берёт векторы только из MIT-источников или
оригинальные, с двойной проверкой отображения; прежний цветной
набор `FileIcons` (Material donor) удалён в `307d1864` как
осиротевший и заменяется новым с записью в `THIRD-PARTY-NOTICES.txt`.

---

## Supplement 9 (ATT-27): Фазы 1–2 комплексной доводки (2026-12-30)

Записано по «запиши план и исполняй» (ATT id=27). База брифа —
`307d1864`; фактический HEAD — `14096918` (strict/UI/icon батч).
Конфликт с ранее данным «никаких кодовых правок по ресёрчу B1–B6 до
Device Smoke» разрешён последней явной командой ATT-27: правки,
перечисленные в ATT-27, исполняются; прочие выводы ресёрча остаются
только отчётом до Device Smoke.

**Правила (§0):** 1 подпункт = 1 атомарный коммит + независимый
Reviewer + Termux-гейты (`rustfmt --check`, `ktlint`, DTO/контракты
`--check`, `check-docs.py`, `git diff --check`); тяжёлое — CI после
каждой фазы. Инварианты: engine prod 0 `std::fs`, 0
Android/JNI/HTTP/SQLite/gix/rmcp/russh/omp-*; `rustls-no-provider` +
`ring`, 16 KB ELF; `total_prompt = input + cache_read`, футер `↑ in` =
чистый `input_tokens` отдельно от `cache_read`, 0 `$`, 0 живого
`cache_write`; `ProtocolDtos.kt` только через `gen-protocol-dto.py`;
detekt-baseline без новых подавлений; рабочий JSONL при записи не
трогать; таблицу `memory_embeddings` НЕ удалять (Фаза 5).
**Вне плана (§0.3):** OMP Retry/`preserve-and-continue`, пайплайн
правок (`edit_model_overrides`/Hashline refresh), `ContextMasked`,
Shadow Git (кроме `<ref>.lock` + delete на `session.delete`), живые
хуки/TTSR, `EmbeddingPort`/passages, `5.4 All files`, `aragent-mcp`.

**Фаза 1 — срочные баги (4 коммита):**
- **1.1** `fix(ui): cache ToolContainer/Footer measurements, fix composer cursor jumps, tune Compose 1.13 cacheWindow`:
  `ToolContainer.kt:540-654` измерения в `remember(totalWidthPx, title, …, expanded)`;
  `ChatTurnFooter.kt:245-268` `measure` в `remember(...)`;
  `ChatToolCards.kt:2187` кап строк в `collapsedOutputOverflow`;
  `ChatComposerCore.kt:199-215` + `MessageActionBar.kt:125-133` —
  `TextFieldValue` привязан к `sessionId` (курсор в конец черновика),
  синк `fieldValue` только при `draft != fieldValue.text` (не ломать
  IME-композицию), курсор после вставки цитаты/`@path`
  (`replaceAtToken:654-655`, `@` не отбрасывает хвост после курсора);
  `AgentChatScreen.kt:1594-1599` `LazyLayoutCacheWindow(aheadFraction =
  0.5f, behindFraction = 0.2f)`; тесты курсора/overflow.
- **1.2** `fix(ui): ApprovalSheet X-collapse, Ask FIFO queue, disconnect settle, Rewind DiffLinesView, Steer mini-bar & 3 group badges`:
  `(X)` (`AgentSheets.kt:483-486`, `AgentChatScreen.kt:2203`,
  `AskCoordinator.kt:232-233`) сворачивает в `FoldedApprovalRow`,
  никогда не `respondApproval(DENY)`;
  `AskCoordinator.kt:140-201` FIFO `pendingAsks` по образцу
  `enqueueApproval`, `cancelAskWithoutCard` бьёт только свой
  `requestId`; `AgentChatViewModel.kt:757-794` disconnect гасит
  `ToolRun(running=true)` → `Cancelled/Skipped`, чистит
  approval/ask/pending (паритет `live == reopen`);
  Rewind (`AgentChatScreen.kt:319-462`) — stats из `preview.diff`
  (исключая `+++`/`---`, `≈` при `truncated`), пустой дифф →
  `Both`/`FilesOnly` disabled + форсированный `ChatOnly`, вместо
  сырого `Text` существующий `DiffLinesView`;
  Steer-мини-бар (`ComposerPanel.kt`, `ChatComposerCore.kt`,
  `AgentChatViewModel.kt:2303-2393`): свёрнут `»` + превью + `+N` +
  шеврон (≥48dp), раскрыт — `QueuedPromptChip` с `×`;
  `dropQueuedPrompt(promptId, restoreToDraft=true)`, `×` в мини-баре
  — `false` (без возврата в поле, без редактирования); при `running`
  визуально отличить steer-режим (акцентная рамка, `primaryContainer`
  на send `[>]`, ввод `»` в плейсхолдере);
  бейджи `TurnDigest` (`TurnDigest.kt`): `warningCount`
  (`presentation.warnings.badgeCount`, settled only), `skippedCount`
  (`benignSkip || denied`); в `TurnDigestHeaderRow` — unweighted
  siblings после `Text(weight(1f))` перед шевроном: `[⊘] N` красный
  failed, `[⚠] N` жёлтый warning, `[»] N` нейтральный skipped;
  нули не рендерятся, `contentDescription` каждому; тесты на всё.
- **1.3** `fix(engine,ui): pending_gates in SessionStatusResult, 15s AskCoordinator fence, fix false Interrupted fold`:
  `ApprovalPort`/`AskPort` defaulted `pending_approvals()`/
  `pending_ask()` (реализация в `PendingGate`);
  `PendingGateView` + `#[serde(default, skip_serializing_if =
  "Vec::is_empty")] pending_gates` (сортировка по `request_id`) в
  `SessionStatusResult` (`protocol.rs:363-369`), заполнение
  `app_host.rs:614-660`; регенерация `ProtocolDtos.kt`;
  повторный `respond` → `ErrorCode::NotFound` (+тест);
  `AskCoordinator.kt` + `AgentChatViewModel.kt:2697-2707,2885-2928`:
  `withTimeoutOrNull(15_000)` + generation/attempt-fence,
  `pendingOverflowSinceMs` (только первый маркер) + проба
  `session.status` (дедуп по `request_id`; `running=false` → snapshot
  resync; `running=true && gates.isEmpty()` → стрим не сбрасывать);
  ложное `Interrupted`: `ports/folds.rs:497-518` различать live-снимок
  (`open`) и reopen (`interrupted`); `TimelineProjector.kt:281-292,1244-1295`
  — `Cancelled` не перебивается префиксом `"interrupted: "`; тесты Rust+Kotlin.
- **1.4** `fix(host,diagnostics,security): defer evicted kernel disposal, drop Bridge initial_bundle pin, crash filter 14/17/18/LMK, RouterLogSanitizer`:
  `app_host.rs:442-466` + `workspace_manager.rs` — `dispose_kernels`
  выселенных воркспейсов после `close_active()` (образец
  `session.open:474-480`); `bridge.rs:1430-1433` — без
  `manager.initial_bundle()` в `Bridge::new` (`UnavailableShell` до
  `workspace_resolver`; `initial_bundle()` остаётся для CLI);
  `ProcessDiagnostics.kt:319-345,422-442` — без требования
  `status != 0`; `isCrashExit` += `CRASH(4)`, `CRASH_NATIVE(5)`,
  `ANR(6)`, `LOW_MEMORY(3)`, `EXCESSIVE_RESOURCE_USAGE(9)`,
  `REASON_FREEZER(14)`, `REASON_MEMORY_LIMITER(17)`,
  `REASON_ANOMALY(18)` (SDK 37.2 литералы), `REASON_SIGNALED(2)` при
  `SIGKILL(9)`, `REASON_OTHER(13)` при
  `description.contains("MemoryLimiter")`; сохранить исключение
  `SwipeUpClean`/`USER_REQUESTED`/`USER_STOPPED`; `exitReasonName`
  для 17/18 + тесты; `:core:router-ui` += `implementation(project(
  ":core:diagnostics"))`, `RouterLogSanitizer.redactMessage` гоняет
  `LogRedactor.redact()` до URL-strip/cap (union паттернов) + тест.

**Фаза 2 — AppConfig/YOLO/Go/хранилище/generation_ms (4 коммита):**
- **2.1** `feat(config,policy): flat AppConfig with presets, remove HostRamProfile, true YOLO with editable deny_patterns, drop eval tokenizer`:
  удалить `HostRamProfile` (`bridge.rs:1244-1307`), `RamProfile.kt` +
  тест, `total_mem_mb` из `AgentService.kt`/`AgentNative.kt`/`jni.rs`/
  `Bridge::new`; плоский `AppConfig` (`crates/aragent-engine/src/
  config.rs`, 0 `std::fs`, загрузка в хосте): пресеты `economy`/
  `balanced`(дефолт)/`unrestricted`; дефолты balanced: semaphore
  `Queue`, `max_spawn_depth=2`, `max_cached_workspaces=4`,
  `snapshot_cap_bytes=16MiB`, `read_only_window=4`, `worker_threads=4`/
  `max_blocking_threads=32`, `max_steps` 100/40/50 (родитель/Explorer/
  Reviewer); Class K защёлкивается на старте сессии (+ `edit_mode` в
  ключ `RosterLatch`), Class L — `Arc<RwLock<AppConfig>>` на лету;
  загрузка `<app_data>/config.toml` / `~/.aragent/config.toml` /
  проектный `<workspace>/.aragent/config.toml` со строгой
  санитизацией (проектный не меняет `permissions.mode`, не ослабляет
  `deny_patterns`, не повышает trust);
  честный YOLO: `mode: RwLock<PermissionMode>` в `BashAwarePolicy`,
  `permissions.deny_patterns` в обеих политиках (дефолт: `rm -rf /`,
  `--no-preserve-root`, fork-bomb, `mkfs`, `dd` на `/dev/*`,
  `shutdown`/`reboot`; редактируемо до `[]`); Yolo — только
  `deny_patterns` (все хардкод `Ask`/`Deny` → `Allow`); Accept/Prompt
  хардкод `Deny` → `Ask` (Deny только из ReadOnly-матрицы и
  пользовательских паттернов); `protected_paths` из `AppConfig`;
  `Policy::denial_hint` в обеих политиках;
  удалить Python-токенизатор `eval` (`policy.rs:416-1380`: `Tok`,
  `scan_string`, `tokenize`, `normalize_paren_callees`,
  `shell_rm_rf_rootish`, `scan_eval_tokens`, `eval_protected_write` +
  тесты; общие `bash_protected_write`/`is_protected_path` не трогать);
  `permissions.eval_non_yolo` (Ask в Accept/Prompt, Deny в ReadOnly,
  Allow в Yolo с `deny_patterns`); обновить pinned-тесты политики +
  тесты санитизации/`deny_patterns`.
- **2.2** `fix(router): configurable Go memory/GC tuning, fail-open env fix, sync.Once and CI host tests`:
  `router-android/patches/cpa/0002-android-runtime.patch` (+проверить
  `0005`): дефолт `128 MiB` + `GOGC=75` с env-конфигом; fail-open →
  откат на Android-дефолт (невалидное и `0`), `off` →
  `math.MaxInt64`; `sync.Once` на `ApplyRuntimeTuning()`; чистые
  функции парсинга в host-компилируемый файл + `*_test.go`, прогон в
  `.github/workflows/android-apk.yml`.
- **2.3** `fix(storage,memory,vcs,shell,cli): artifact LRU & orphan sweep, Blob/tmp hygiene, drop recall UPDATE, ref lockfile, head+tail shell, CLI ask retry, cleanup`:
  `artifacts.rs` — свип осиротевших `artifacts/<sid>` на старте, LRU
  только неактивных (`pin` в `ArtifactMeta` защищает; активную
  сессию не выселять), `AtomicU64` размер вместо `stored_bytes()`,
  чистка `next_ids`; `store/blob.rs` — свип `.gc-*`/`.evict-*` старше
  grace, `evict_to_budget` и на dedupe-hit;
  `eval_kernel/languages.rs:62-95` — удаление неактуальных
  `runner-*.py` после стейджинга + свип `>24ч` в `.aragent-tmp`;
  `memory_store.rs` — убрать `UPDATE access_count` из `recall`
  (транзакция `DEFERRED`), TTL-батч-очистка,
  `auto_vacuum=INCREMENTAL`, `wal_checkpoint(TRUNCATE)` при закрытии
  (`memory_embeddings` не трогать!);
  `pi-vcs mutate.rs:2011-2022` + `aragent-android git.rs` — атомарный
  `<ref>.lock` (`create_new` → write+sync → rename, `.lock` при
  ошибке удалить) + чистка `refs/aragent/checkpoints/<sid>/*` на
  `session.delete`; `pi-shell` тест `sleep 60 >&2 &` на 2с drain +
  `BoundedText` head+tail в `aragent-android shell.rs:402`
  (`ceil_char_boundary`, точный `omitted_bytes`);
  `aragent-cli main.rs:730-745` — переспрос вопроса при непарсибельном
  токене multi-select `ask` (EOF/non-TTY — чистый выход);
  удалить осиротевший `packages/coding-agent/` (rg-подтверждение) +
  статус-доки.
- **2.4** `feat(engine,protocol,ui): ModelUsage.generation_ms (native timings + stall-filtered decode_ms)`:
  `domain.rs:1618` `generation_ms: Option<u64>` (serde default/skip) +
  `folds.rs:8-52` суммирование как `duration_ms` + регенерация DTO;
  host-парсинг `timings.predicted_ms` | `eval_duration/1e6`
  (`router/sse/{sse,framing,accumulator,usage}.rs`);
  fallback `decode_ms` в `DeltaCollector` до `sink.emit`: гэпы между
  контент-дельтами (`Text|Reasoning|non-empty ToolArguments`) с капом
  **2_500 ms** (не 250), `Some(sum)` только при ≥2 инстансов и
  `sum ≥ 100 ms`, штамп только при `usage.generation_ms.is_none()`;
  `AgentChatViewModel.kt` + `ChatTurnFooter.kt:59-106,228` —
  `tokensOut*1000/(generationMs ?: requestDurationMs)`, скрывать при
  `tokensOut<5` или `duration<100ms`, проверить `↑ in` = чистый
  `input_tokens`; тесты Rust+Kotlin (парсинг, reasoning-дельты, пауза
  >2.5с, burst→None, `add_usage`, footer rate).

**Гейт приёмки:** Termux-гейты + ревью каждого коммита; полный
зелёный CI после фаз (Rust test/clippy, Go host-тесты `:router`,
Gradle unit, ktlint, detekt, 16 KB ELF/APK); локально убрать
нетрекаемый `crates/aragent/.graphtrail/`.

## Supplement 10 (ATT-27/2.1): дизайн AppConfig — финальная редакция владельца (2026-12-31)

**Статус:** дизайн записан по данным владельца; реализация 2.1 —
после подтверждения владельца (пауза «2.1 не делать пока» снята
только для проектирования). Сверка утверждений редакции с кодом на
HEAD `af13b927` выполнена; расхождения зафиксированы в §4 ниже и
обязательны к учёту в реализации.

### 1. [tools] расширен до 4 ручек

Отключение через `permissions.tool_overrides = { eval = "deny" }`
оставляет JSON-схему в `ModelRequest`: токены префикса + холостые
вызовы. Поэтому:

- `tools.disabled` (`Vec<String>`, дефолт `[]`, NextSession, AddOnly
  в проекте): имена вырезаются из `roster_definitions()` на старте
  сессии, наследуются субагентами. Опечатка → `ConfigWarning` с
  did you mean? (Levenshtein ≤ 2 по реестру). Обязателен в ключе
  `RosterLatch` рядом с `model` и `edit_mode` (KV-кэш).
- `tools.bash_timeout_secs` (u64, дефолт 300, 10..=3600, Live,
  проект Allow): дефолт bash, когда модель не передала `timeout`.
- `tools.eval_timeout_secs` (u64, дефолт 30, 5..=3600, Live, Allow):
  дефолт eval (уже есть `DEFAULT_EVAL_TIMEOUT_SECS` в
  `crates/aragent-engine/src/engine.rs:265`).
- `tools.git_bin` (`Option<String>`, None, Live, Forbid в проекте):
  явный путь к бинарнику git для `AndroidGitPort`.

### 2. Откаты (дубли и мёртвые ключи)

- `permissions.eval_non_yolo` — убран: конфликт с `tool_overrides`
  (Accept/Prompt → Ask для eval как bash; Yolo → Allow; ручная
  правка политики = `tool_overrides`).
- `web.search_enabled` — убран: дубль `tools.disabled = ["web_search"]`.
  В `[web]` остаются `search_fallback_ddg`, `fetch_allow_local`.
- `memory.allow_from_external_content` — откачен в Фазу 3/4: taint-
  трекинга ходов в движке нет (проверено: `taint`/`external_content`
  = 0 совпадений в `crates/aragent-engine/src`).
- `execution.exact_cycle_injections` — константа (уже есть:
  `MAX_EXACT_CYCLE_INJECTIONS = 2`, `turn_loop.rs:92`).
- `subagents.hard_step_multiplier` — константа 1.5 (поле
  `SubagentConfig` + CLI-флаг остаются поверх, без ключа конфига).

Оставлены после перепроверки: `memory.enabled` (false = нет тула
memory* И нет пассивной инъекции `memory_index` в промпт) и
`discovery.skills` (false = нет scan_skills и нет чтения `skill://`).

### 3. Состав AppConfig (таблица владельца дословно)

| Секция | Ключи (дефолт) | Scope | В проекте |
|---|---|---|---|
| [permissions] (fail-closed при ошибке парсинга) | mode ("yolo"), tool_overrides ({}) | Live | Forbid |
| | deny_commands (катастроф. список; [] = выкл.), protected_paths ([".aragent/hooks/**", ".github/workflows/**", "deny.toml"]) | Live | AddOnly |
| [tools] | disabled ([] — имена из реестра) | NextSession | AddOnly |
| | bash_timeout_secs (300), eval_timeout_secs (30) | Live | Allow |
| | git_bin (None) | Live | Forbid |
| [execution] | max_steps (100), stream_retries (5), read_only_window (4), retry_sleep_cap_secs (60), thinking_level (None) | Live | Allow |
| [subagents] | max_depth (2), max_concurrent (4), explorer_steps (40), reviewer_steps (50), finish_timeout_secs (300) | Live | Allow |
| [compaction] | threshold_percent (85), keep_recent_tokens (20000), max_output_tokens (4096) | Live | Allow |
| | fast_model (None) | Live | Forbid |
| [edit] | mode ("replace"), enforce_seen_lines (false) | NextSession | Allow |
| | syntax_check (true) | Live | Allow |
| [context] | context_files (true), max_file_bytes (16384), max_total_bytes (65536), skills_index_bytes (4096), memory_index_bytes (4096) | NextSession | Allow |
| | append_system_prompt (None) | NextSession | Forbid |
| [checkpoints] | per_turn (true) | Live | Allow |
| [memory] | enabled (true), recall_limit (20) | Live | Allow |
| [web] | search_fallback_ddg (true) | Live | Allow |
| | fetch_allow_local (false) | Live | Forbid |
| [discovery] | skills (true) | NextSession | Allow |
| | project_config (true) | Live | Forbid |

### 4. Сверка с кодом: расхождения (обязательны к учёту)

1. **Число ключей: 38, не 28.** Таблица §3 содержит 38 ключей
   (4+4+5+5+4+3+6+1+2+2+2). Владелец заявлял «28 живых» —
   расхождение арифметики; план реализует таблицу дословно, число
   подтвердить не требуется, но зафиксировано.
2. **Реестр шире списка владельца.** Живой реестр: 23 builtin
   (`read, write, edit, apply_patch, bash, glob, grep, ast_grep,
   todo, think, web_search, ask, ast_edit, eval, git, web_fetch,
   find, retain, recall, reflect, memory_edit, session_search,
   session_export` — `tools/mod.rs`, тест
   `all_seventeen_schemas_closed_and_reject_unknown_args`) + тул
   `task` от AppHost = 24. Владелец пропустил `think`,
   `retain`, `recall`, `reflect`, `memory_edit`, `session_export`;
   имени `memory` в реестре НЕТ (это `retain/recall/reflect/
   memory_edit`). Валидация `tools.disabled` — по фактическому
   реестру; `memory` даст did-you-mean предупреждение.
3. **`edit_mode` в `RosterLatch` сейчас НЕТ.** `RosterLatch`
   (`domain.rs:228`) = {model, tools, fingerprint, tools_tokens};
   ключ переиспользования — только `model` (`turn_loop.rs:972`),
   хотя `roster_definitions(registry, edit_mode)` принимает
   edit_mode. Реализация добавляет В ОБА поля: `edit_mode` и
   `tools_disabled` в ключ latch (тройной/четверной ключ:
   model + edit_mode + tools_disabled).
4. **`tools.disabled` пока негде применять:** ростер строится в
   `turn_loop.rs:43` (`roster_definitions`) и дублируется в
   `app_host.rs:1365` (context breakdown) — фильтр применяется в
   ОБОИХ местах через общий путь; вызов отключённого тула
   отклоняет `prepare_call`/реестр до политики (невидимый тул =
   unknown tool). Наследование субагентами: `TaskTool` спавнит с
   тем же реестром/конфигом актора — проверить при реализации.
5. **`[web]` ключи ещё не реализованы:** `search_fallback_ddg` и
   `fetch_allow_local` в коде отсутствуют (gateway:
   `GatewayWebSearch`/`GatewayWebFetch`, `bridge.rs:1504-1540`).
   Реализация обязана их подключить (fallback DDG при ошибке
   основного провайдера; allow_local = разрешить private/loopback
   fetch), иначе это те же «мёртвые ключи», против которых
   откатили `memory.allow_from_external_content`.
6. **Хардкоды под ключи [context]:** `memory_index_bytes` (4096)
   уже как литерал `4 * 1024` в `memory_band`
   (`context_build.rs:95`); `skills_index_bytes` — кап при сборке
   индекса скиллов (точку сборки индекса найти при реализации;
   `discovery.skills=false` режет и индекс, и резолв `skill://`
   в `internal_url.rs:551`). `context_files` уже поле конфига
   (`engine.rs:162`, дефолт true).
7. **toml уже в зависимостях:** `toml = "1.1"`
   (`Cargo.toml:297`, workspace) — парсинг через `toml::Table`
   без `serde_ignored`/`deny_unknown_fields`: per-field salvage
   на обычных полях, did-you-mean на неизвестных ключах и именах
   тулов, жёсткий fail-closed ТОЛЬКО на ошибке внутри
   `[permissions]` (ошибочный permissions ≠ тихий yolo: откат к
   безопасному режиму + `ConfigWarning`).

### 5. Тонкие места перед кодом

- Порядок: `tools.disabled` режет ростер ДО политики;
  `tool_overrides` управляет только видимыми тулами.
- `deny_commands`: проверка строго по командам bash/eval и
  границам токенов (`read("mkfs.rs")`, `grep("shutdown")` никогда
  не срабатывают) — переиспользовать токенизацию субъектов
  `policy.rs`.
- Проектный файл: только `<workspace_root>/.aragent/config.toml`,
  без обхода родителей; Forbid режется с `ConfigWarning`, AddOnly
  (deny_commands, protected_paths, tools.disabled) только
  дополняют глобальные. Граница из Supplement 9 §0.1 сохранена:
  проектный конфиг не меняет `permissions.mode`, не ослабляет
  `deny_patterns`, не меняет `router.*`/эндпоинты, не повышает
  hook trust.
- Вне config.toml остаются: `:ui` DataStore (theme_mode,
  last_session_id, verbose_until_epoch_ms, DraftStore,
  agent_router_keys), константы (:router 128 MiB + GOGC=75,
  Tokio 4/32, snapshot_cap 16 MiB, max_cached_workspaces 4,
  artifacts/blob_cas 256 MiB, SessionLimits, Binder-лимиты) и
  CLI-флаги (`--untrusted`, `--no-memory`, `--no-web`, `--config`).

### 6. Блок коммитов реализации (после подтверждения владельца)

- **C1 `feat(config)`:** типы AppConfig (38 ключей §3), парсер
  `toml::Table` (salvage, did-you-mean Levenshtein ≤ 2,
  fail-closed [permissions]), scope-разметка Live/NextSession,
  merge проекта (Allow/AddOnly/Forbid) + unit-тесты. Только
  engine/portable, без `std::fs` в проде (чтение файла — через
  порт в android-крейт).
- **C2 `feat(tools)`:** `tools.disabled` (реестр-фильтр в обоих
  местах ростера, `RosterLatch` +edit_mode+disabled,
  наследование субагентами), `bash_timeout_secs`/
  `eval_timeout_secs` дефолты в движке, `git_bin` проброс в
  `AndroidGitPort`.
- **C3 `feat(execution,context,memory,discovery)`:** подключение
  ключей §3 к существующим полям/константам (max_steps,
  stream_retries, read_only_window, retry_sleep_cap,
  thinking_level, subagents×5, compaction×4, edit×3,
  context×6 с заменой хардкода 4 KiB на `memory_index_bytes`,
  checkpoints.per_turn, memory.enabled/recall_limit,
  discovery.skills/project_config). Каждый ключ — реальное место
  применения, 0 мёртвых полей.
- **C4 `feat(web,host)`:** `search_fallback_ddg` +
  `fetch_allow_local` в gateway (bridge), обнаружение
  `<ws>/.aragent/config.toml` при открытии воркспейса, CLI
  `--config`, документация референса конфига.

Гейты на каждый коммит: независимый ревьюер (SHIP до push),
`rustfmt --edition 2024 --check`, `gen-protocol-dto.py --check`
(если тронут протокол), `enumerate-contracts.py --check`,
`check-docs.py`, `git diff --check`; фаза — зелёный CI целиком
(Rust test/clippy, Go host-тесты, Gradle unit, ktlint, detekt,
APK). CI на этапе дизайна: прогон `52823820844` на `af13b927` —
провалился (E0425 `memory_store.rs:1724`, 2 fence-теста);
фикс `9ffbb79595`, повторный прогон после push.

## Supplement 11 (ATT-29): предыдущий UI/UX-план — сверка с текущим кодом (2026-12-31)

**Статус:** ATT-29 (5 волн UI/UX + фикс `Some(128)`) — предыдущий
приоритет; свежий план AppConfig (Supplement 10 + детальный план
коммитов 1–4) исполняется первым. Данный supplement фиксирует
сверку чеклиста ATT-29 Волны 5 §1 с HEAD на момент записи, чтобы
не дублировать уже выполненную работу при возврате к нему.

### Сверка чеклиста приёмки ATT-29 с кодом

| Проверка | Результат на HEAD | Доказательство |
|---|---|---|
| `AssistantMessageFooter` = 0 | ✅ выполнено | `rg -o` по `agent-app/src/main` = 0 |
| `UserMessageActionsRow` = 0 | ✅ выполнено | `rg -o` = 0 (верхний action bar по долгому тапу — Волна 2.3 ATT-29) |
| `SelectionContainer` вокруг `LazyColumn` | ✅ выполнено | вызовы только вокруг отдельных текстовых блоков (info-шиты, FullView, модалка выделения, args-превью тула, error-блок), не вокруг ленты — актуальный список файлов перепроверен в ATT-31 |
| `Some(` в сообщениях ошибок `shell.rs` (exit 128) | ✅ выполнено по сути | сырой `Some(128)` в выводе отсутствует (`rg 'exit 128\|Some\(128\)'` = 0); оставшиеся `Some(` — конструкторы опций, не формат вывода |
| Плавающие дубли `↗` в телах тулов | ✅ выполнено (ATT-26 icons) | `OpenInNew`/`CallSplit` в `ChatToolCards.kt`/`RichContent.kt` — только в шапках; drill-иконка `CallSplit` ≠ FullView `OpenInNew` |
| 0 хардкода `#000`/`#FFF` в новых файлах | ✅ выполнено | `FileTypeIcons.kt`: `Color(0x…)`/`0xFF…` = 0 (компонентный конструктор `argbColor`) |
| Полный текст ATT-29 | записан в Supplement 6/7/8 | этот supplement — только сверка чеклиста, не повторный текст брифа |

Иконки файлов: выполнены по ATT-29 addendum (отдельный designer-
агент, оригинальные векторы в `FileTypeIcons.kt`, двойная проверка
отображения через локальный kotlinc+compose repro) — см.
Supplement 8 и коммиты `234b3d63`/`4aed3e61`.

**Приоритет исполнения:** Supplement 10 (свежий план AppConfig,
приоритет 1) → детальный план коммитов 1–4 (приоритет 2, при
конфликтах побеждает свежий) → ATT-29 остаток (Device Smoke 5.6,
hit-контроль) по мере гейтов владельца.

## Supplement 12 (ATT-30): решения владельца + фактический статус Фаз 1–2 (2026-12-31)

**Статус:** записаны решения владельца по открытым Q1–Q3 и сверка
фактического состояния кода на HEAD `60d334b7` с планами Supplement
9/10. Больше не переспрашивать; отклонения чинятся по этому списку.

### Решения владельца (закрывают Q1–Q3)

- **Q1 (icon-only):** текстовые кнопки в `ApprovalCard`/`AskSheet`
  (`AgentSheets.kt`) — документированное исключение ради ясности
  деструктивных действий. Норма «кнопки только иконками» остаётся
  для остальных поверхностей; исключение не расширять без записи
  здесь.
- **Q2 (Hooks/TTSR):** вне плана Фаз 1–2 (Supplement 9 §0.3).
  Фаза 4: единая система agent + project hooks с SHA-256 ask
  trust; TTSR — отдельным решением Фазы 4.
- **Q3 (checkpoint GC):** Shadow Git вне плана, кроме минимального
  страхующего `<ref>.lock` + удаление на `session.delete`
  (Фаза 2.3, Supplement 9 §0.1/§0.3). Полная GC-политика — Фаза 4
  (Shadow Git вне `.git`).

### Сверка Фаз 1–2 с кодом (HEAD `60d334b7`, перед ATT-30)

| Пункт | Факт |
|---|---|
| Фаза 1 (4 коммита Supplement 9) | ✅ приземлена (`482d04cd` и др.) |
| 2.1 Rust AppConfig (C1–C4) | ✅ в HEAD, CI зелёный `52848178445` |
| 2.1 JNI/`total_mem_mb` | ✅ удалён полностью; сигнатуры Rust↔Kotlin совпадают (4 строки) |
| 2.1 `config.*` RPC | ⚠️ bridge есть, Kotlin-обёртки не было → добавлена в ATT-30 |
| 2.1 миграция prefs `permission_mode` | ⚠️ prefs затеняли config → одноразовая миграция добавлена в ATT-30 |
| 2.1 CLI `--untrusted/--no-memory/--no-web/--config`, `config init/show` | ✅ в HEAD (`aragent-cli`) |
| 2.2 Go router (env fail-open, `sync.Once`, host-тесты) | ✅ `77ba4cfe` (патч 0002: 128 MiB + GOGC=75 через `androidenv.ApplyRuntimeTuning`, env-переопределяемо) |
| 2.3 артефакты (LRU/orphan sweep, Blob CAS, `<ref>.lock`+delete, `sleep 60 >&2 &`, head+tail, multi-select retry, нет `packages/coding-agent/`) | ✅ `fb852449`; insuring lock на delete отсутствовал → добавлен в ATT-30 |
| 2.3 memory (`IMMEDIATE UPDATE` в recall удалён, `memory_embeddings` не тронута) | ✅ `fb852449` (`recall_does_not_write_access_stats`) |
| 2.4 `generation_ms` + stall-cap 2500 + `ChatTurnFooter.kt` | ✅ `94e4e4f6` |
| CI paths-filter пропускает Kotlin/Android jobs при Rust-only диффах | ⚠️ факт: зелёный CI без Kotlin не доказывает Kotlin-часть; при Kotlin-диффах jobs запускаются (проверено ATT-30 push) |

### Найденные ATT-30 пробелы (исправлены отдельными коммитами)

1. `config.patch` перезаписывал global `config.toml` только
   текстом патча (терялись секции/ключи/комментарии) → слияние
   по секциям; нетронутые секции verbatim, в затронутых —
   построчно (sibling-ключи и комментарии сохраняются,
   меняются только строки ключей из патча); результат
   перепарсивается перед записью. Осознанный компромисс без
   `toml_edit`: комментарии внутри затронутой секции на
   перерендеренных строках нормализуются.
2. Deny-matcher пропускал `rm -fr /`, `rm -f -r /`,
   `/sbin/mkfs.btrfs`, `rm -rf /*`, `rm -rf /tmp/..` в Yolo →
   развёртка/канонизация флагов, basename-матч, root-resolving.
3. `<ref>.lock` на `delete_checkpoints` отсутствовал → пропуск
   залоченных ref'ов.
4. Go router: бюджеты 128 MiB/GOGC=75 уже применяет патч 0002
   на первом старте; дублирующий `init()` из ATT-30 убран по
   ревью (второй источник правды не нужен).
5. Kotlin: нет обёртки `config.*` и миграции prefs → добавлены.

**Остаётся за владельцем:** Device Smoke (билд APK + явное «го»),
5.6 E.3 при восстановлении квоты `api.orcarouter.ai`, Фаза 3+.

## Supplement 13 (ATT-31): приоритет планов — по порядку поступления (2026-12-31)

**Статус:** правило владельца, supersedes прежний порядок
«свежий план wins» в Supplement 10/11. При конфликтах действует
порядок поступления, а не возраст документа сам по себе:

1. Инструкции владельца в текущей сессии (новейшие — высший
   приоритет, переопределяют документы ниже).
2. Поздние дополнения/брифы в этом файле (Supplement 12/11/10 →
   9 → 8 → 7…) — позднее побеждает ранее.
3. Ранние разделы PLAN.md (блоки A–E, дополнения 1–6).
4. Производные статус-доки (`docs/status/*`) — ниже исходного
   текста плана; при конфликте побеждает план, статус-док
   синхронизируется последним.
5. Код и его тесты на HEAD — факт, не норма: расхождение кода
   с планом чинится в пользу высшего приоритета выше.

Следствие: спор «только у раскрытого блока» (pr-d, п.4) vs
«единая шапка свёрнутого и раскрытого» (Supplement 7, п.2) —
действует Supplement 7, пока владелец не скажет иное. Записи
Supplement 10 §2 об откатах остаются в силе как поздняя запись
внутри Supplement 10.
