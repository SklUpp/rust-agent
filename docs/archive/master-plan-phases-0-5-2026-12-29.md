---
title: "Master plan Phases 0-5: stack efficiency, legacy cleanup, context/KV, VFS depth, verification, subagents"
kind: archive
status: superseded
date: 2026-12-29
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "verbatim master-plan Phases 0-5 merged into the canonical unified plan (2026-12-29 consolidation); Phases 0-1 done, Phase 2+ queue carried forward"
domain: cross-platform
---

# Мастер-план Фаз 0–5 (verbatim, 2026-12-29)

РОЛЬ: Главный системный архитектор и инженер-исполнитель репозитория `~/rust-agent`.
ЦЕЛЬ: Последовательно, атомарными PR довести текущий стек `~/rust-agent` (база HEAD `532f82c4`) до максимальной эффективности, надёжности и чистоты:
- **Фаза 0 (`1-fix`):** закрыть компиляцию, дыры Security Gate, баг `2–16 MiB` вложений и привязки к `shared_registry()`;
- **Фаза 1 (Legacy Cleanup):** безопасно извлечь нужные донорские артефакты и удалить мёртвое легаси с синхронизацией `deny.toml` и CI-гейтами;
- **Фаза 2 (Контекст + KV-кэш + Промптинг):** `BandAssembler` (`Frozen/Stable/Dynamic/Volatile` + `BandHash`), `RosterLatch`, защёлка даты, модульный системный промпт, рефакторинг `skills.rs` без `std::fs` в async, усиленный `Abort::Skipped`;
- **Фаза 3 (Глубина стека, `edit`, VFS, параллелизм):** оптимизация `edit_core/virtual.rs`, `:outline` + literal `:` probe + bounded `list()` + `memory://`, `OutputSink → artifact://` на генерируемых выводах, `details.displays[]`, `pi-walker` и `file_search` cancel, `pi-vcs` read-only/gix tuning;
- **Фаза 4 (Статическая и динамическая верификация):** дельта-сенсор синтаксиса `pi-ast`, `write_tree` OID + `CrossTurnLoopGuard` + `AttemptRepetitionGuard`, property/golden-тесты ядра и локальные тесты `app_host`/`session_actor`;
- **Фаза 5 (Субагенты PR 4.7a):** `AgentRole` (`Explorer`/`Reviewer`), `TaskTool`, изолированный дочерний `SessionActor` с бриджующим `EventSink`, `MAX_SPAWN_DEPTH=2`, `Semaphore` (`Reject`/`Queue`), salvage-конверт и агрегация `ModelUsage`.

ЖЕСТКИЕ ИНВАРИАНТЫ:
1. `aragent-engine` остаётся 100% переносимым (0 зависимостей на Android, JNI, HTTP/`reqwest`, SQLite/`rusqlite`, `gix`, `rmcp`, `russh`, `fastproot`, `omp-*`, legacy).
2. НЕ подключать крейты `omp-*` из `~/tmp/omp2-src` / `~/tmp/omp2-blyzer` как Cargo-зависимости; переносить только чистые алгоритмы и структуры с MIT-атрибуцией в `THIRD-PARTY-NOTICES.txt`.
3. Криптография строго `rustls-no-provider` + `ring` (без `aws-lc-rs`); для Android `.so` строго сохранять `panic = "unwind"`, `opt-level = 3`, `strip` и 16 KB ELF alignment (`p_align >= 16384`).
4. НЕ трогать HOT-файлы UI-ветки Чата 1 (`ChatToolCards.kt`, `ToolPresentation.kt`, `RichContent.kt`, `TimelineProjector.kt`). В `AgentChatScreen.kt` разрешено править ТОЛЬКО `readPickedImage` и `PendingAttachmentStrip` в Фазе 0.
5. Сборка и проверки: в Termux не запускать тяжёлые `cargo`/`gradlew` сборки (использовать `rustfmt --check`, `ktlint --editorconfig .editorconfig`, `python3 scripts/gen-protocol-dto.py --check`, `python3 scripts/enumerate-contracts.py --check`, `python3 .github/scripts/check-docs.py`, `git diff --check`); на Linux-хосте с тулчейном обязательно прогонять `cargo test --locked`, `cargo clippy --locked` и проверку `cargo tree`.
6. Перед началом правок каждой фазы сверять фактические строки на HEAD. Один подпункт = один атомарный коммит + двойное саморевью (Pass 1: compile/API/Send/contracts; Pass 2: security/edge-cases/KV-cache/cancel).

---

## ШАГ 0 (READ-ONLY PREFLIGHT — ВЫПОЛНИТЬ ПЕРВЫМ И ОСТАНОВИТЬСЯ НА ГЕЙТЕ)
Ничего не изменяя на диске, проверь 5 фактов на текущем HEAD:
1. `git status -sb && git rev-parse --short HEAD`
2. Прочитай `crates/aragent-engine/src/output_sink.rs` и найди все его вызовы в `crates/` (что реально подключено, а что нет).
3. Прочитай `crates/aragent-engine/src/edit_core/virtual.rs` (подтверди фактические точки повторного чтения файлов) и `crates/aragent-android/src/log.rs` около `:1008-1035` (статус потери сегмента при провале `rename`).
4. Проверь через `Cargo.toml` (и `cargo tree --locked` при наличии), какие крейты зависят от `pi-iso`, `pi-grep-pattern`, `aragent`, `aragent-jni`, `pi-agent`, а также какие файлы в `.github/workflows/`, `scripts/`, `deny.toml`, `about.toml` ссылаются на legacy-крейты или `-PincludeLegacy`.
5. Проверь список грамматик `pi-ast` для `core-grammars` vs `android-grammars` (`crates/pi-ast/Cargo.toml`).

Выведи короткий Preflight-отчёт (до 40 строк) и точный список коммитов Фаз 0–5, затем **ОСТАНОВИСЬ** и дождись подтверждения пользователя (или стартуй с Фазы 0, если пользователь дал команду на запуск без гейта).

---

## ФАЗА 0 — Доводка `1-fix` (компиляция, Security Gate, вложения, `shared_registry`)
- **0.1 Compile fix (`tool_scheduler.rs`):** исправить импорт `tools::{execute_todo_with_state, prepare_call_with}` для `ActorToolInvoker::invoke`.
- **0.2 Security Gate (`policy.rs`, `ports.rs`, `turn_loop.rs`, `tool_scheduler.rs`, `android/policy.rs`):**
  - в `call_subjects`:
    - `apply_patch`: извлечь ВСЕ пути из `input`/`patch` (`*** Add/Update/Delete File:`, `*** Move to:`, `+++ b/` / `--- a/`) как `Capability::FsWrite`;
    - `ast_edit`: извлечь ВСЕ пути из `paths[]`/`path` как `Capability::FsWrite`;
    - multi-file Hashline `edit` (без top-level `path`): извлечь все `[path#TAG]` заголовки из `input` как `Capability::FsWrite`;
    - `write xd://resolve`: в `SessionActor` добавлять `Capability::FsWrite` для всех путей из текущей `self.staging_store`;
    - `git`: читать глагол из `args["op"]` (с fallback на `operation`/`command`);
    - в `batch_subjects` использовать `args::split_path_list_escaped`, нормализовать `\` → `/` и проверять `[".aragent", "hooks"]` без учёта ASCII-регистра;
  - добавить в `Policy` defaulted-метод `evaluate_subjects_parsed(&self, subjects, parsed, raw_args)` (с жёстким `hooks_dir_write` → `Ask` floor и делегацией в `evaluate_parsed`) и перевести на него `turn_loop.rs` / `tool_scheduler.rs` (убрать двойной парсинг в `BashAwarePolicy`).
  - Покрыть security-тестами каждый из 6 векторов выше.
- **0.3 UI вложения `2–16 MiB` (`AgentChatScreen.kt` — только 2 функции):**
  - `readPickedImage`: поднять предел чтения до `maxOf(maxAttachmentBytes, maxStagedAttachmentBytes) + 1`, чтобы файлы `2–16 MiB` доходили до стейджинга;
  - `PendingAttachmentStrip`: при пустом `dataBase64` и непустом `stagedPath` (с проверкой отсутствия `/` и `..`) декодировать миниатюру `maxPx = 256` на `Dispatchers.Default` из `filesDir/agent/staging/<stagedPath>`.
- **0.4 Отвязка от `shared_registry()`:** перевести `is_shared_tool` (`engine.rs`), `DeltaCollector::check_response` (`turn_loop.rs`), `summarize_tool_with`/`approval_prompt_text_with` (`args.rs`) на `&self.registry`, добавить `PolicyConfig::action_for_known(&self, tool, known)` (`policy.rs`) + тест с кастомным `Shared`-тулом.
- **0.5 Хвост `log.rs:1021`:** закрыть потерю сегмента NDJSON при сбое `rename-to-raw` + unit-test.

---

## ФАЗА 1 — Зачистка легаси и CI-барьеры чистоты
- **1.1 Страховка и извлечение:**
  - зафиксировать текущее состояние тегом (или предложить пользователю `git tag archive/pre-legacy-cleanup`, не пуша без разрешения);
  - перенести `crates/pi-agent/src/eval/runners/runner_qjs.js` (407 LOC) в `crates/aragent-android/src/eval_kernel/runners/runner_qjs.js` (пока без подключения к `EvalLanguage`, как готовый чистый ассет под PR 4.4);
  - убедиться, что `crates/vendor/rmcp` остаётся нетронутым; если `crates/pi-agent/src/mcp/` решено сохранить — вынести его в отдельный не-default крейт-черновик или зафиксировать ссылку на тег.
- **1.2 Удаление мёртвых крейтов и Android-модулей:**
  - удалить из `Cargo.toml` и дерева `crates/aragent`, `crates/aragent-jni`, `crates/pi-agent` (плюс `pi-iso` / `pi-grep-pattern`, ТОЛЬКО если Preflight подтвердил 0 обратных ссылок из активного стека);
  - удалить legacy Android (`android/app`, `android/feature/*`, `android/core/data`, `android/core/native`) и ветку `includeLegacy` из `android/settings.gradle.kts` (предварительно проверив, что ни один активный скрипт/CI-job на них не ссылается);
  - почистить неиспользуемые записи в root `[workspace.dependencies]` и обновить `Cargo.lock`.
- **1.3 Синхронизация лицензий и CI-гейт портативности:**
  - ОБЯЗАТЕЛЬНО синхронизировать `deny.toml` и `about.toml` (из-за `unused-allowed-license = "deny"` удаление legacy-зависимостей сделает часть исключений неиспользуемыми);
  - добавить в CI проверку изоляции `aragent-engine` (запрещённые зависимости `jni`, `rusqlite`, `reqwest`, `gix`, `rmcp`, `russh`, `aws-lc-rs` не могут попасть в граф `aragent-engine`);
  - перенести устаревшие статус-планы в `docs/archive/`, оставив один актуальный мастер-план.

---

## ФАЗА 2 — Контекст (`BandAssembler` + `RosterLatch`), `skills` I/O и промптинг инструментов
- **2.1 Четыре полосы контекста (`context_build.rs` + `session_actor.rs`):**
  - портировать чистую модель полос (`Frozen`, `Stable`, `Dynamic`, `Volatile`) + `BandHash([u8; 32])` (паттерн `~/tmp/omp2-blyzer/crates/agent/src/prompt/slots.rs`, без `omp-dom`/`omp-scribe`, с MIT-атрибуцией):
    - `Frozen`: конвенции, системный промпт инструментов/VFS/верификации;
    - `Stable` (защёлка на open сессии): `SYSTEM.md`, внешняя цепочка `RULES.md`/`AGENTS.md`, `skills_index` (≤4 KiB), однострочная идентификация репо (`root`, `head`, `branch`);
    - `Dynamic` (обновляется только на `compaction`/reset границе): `memory_index` (≤4 KiB), активный план;
    - `Volatile` (хвост): `Date (UTC)` / `Workspace` (дату защёлкивать на старте сессии из `SessionHeader.created_at` или actor open, чтобы переход через `00:00 UTC` не ломал кэш message 0; при реальной смене даты в длинной сессии добавлять одноразовую заметку в свежий ход), свежие уведомления о внешних правках файлов `(path, tag)`;
  - добавить двойной рендер в тестах (проверка детерминизма полос) и логирование `prefix_stable_bytes` + `band_hashes` в `tracing`.
- **2.2 `RosterLatch` (`session_actor.rs`, `turn_loop.rs`, `domain.rs`):**
  - перевести `ModelRequest.tools` с `Cow<[ToolDefinition]>` на `Arc<[ToolDefinition]>` (ноль клонов на шаг);
  - защёлкивать `Arc<[ToolDefinition]>` и `roster_fingerprint` на первом запросе сессии (паттерн `~/tmp/omp2-blyzer/crates/agent/src/roster.rs`, ADR 0024); пересборка только при явной смене модели/роута или монотонном расширении на границе хода.
- **2.3 Убрать синхронный `std::fs` из `aragent-engine/src/skills.rs`:**
  - перенести чтение тела `SKILL.md` (`open_skill`) за трейт `SkillReader` (или порт хоста с `spawn_blocking`), оставив в `aragent-engine` чистый парсер frontmatter, `SkillSnapshot` и рендер индекса.
- **2.4 Промптинг инструментов и `steer`:**
  - заменить однострочный `EngineConfig::default().system_prompt` на модульные встроенные шаблоны (`include_str!`), явно обучающие модель: (а) `find`/`glob`/`grep`/`ast_grep` → адресный `read` по диапазонам/`:outline` + `;`-батчинг; (б) `artifact://<id>:raw:1-N`, `git://`, `skill://<name>` (*"Matching skill → MUST read `skill://<name>` before acting"*), `memory://`; (в) правки через `edit` (Hashline/Replace) вместо `write`, проверка результата, запрет слепого повтора упавшего вызова; (г) поощрение параллельных независимых `Shared`-вызовов;
  - усилить текст `Abort::Skipped` при `steer` mid-batch в `turn_loop.rs`: *"Do not count this skipped result as completed work or verification. After the queued message is handled on the next step, retry the skipped tool if it is still needed"*;
  - отревизировать JSON-схемы всех 23 тулов на компактность и отсутствие дублирования с системным промптом.

---

## ФАЗА 3 — Оптимизация `edit`, VFS, `OutputSink`, `displays[]` и параллелизм
- **3.1 Оптимизация `edit` (`edit_core/`):**
  - устранить подтверждённое Preflight-ом двойное чтение файлов в `edit_core/virtual.rs` (одно чтение в буфер батча + верификация `stable_text_hash` перед атомарной записью);
  - при 0 совпадений в `edit` отдавать ближайший актуальный фрагмент с номерами строк (экономит лишний `read`-ход).
- **3.2 VFS и `read` (`internal_url.rs`, `tools/read.rs`, `ports.rs`, `app_host.rs`):**
  - добавить лёгкий `Workspace::probe_literal_path` и закрыть `read.rs:61-68` через алгоритм `split_path_and_selector_preferring_literal` (`~/tmp/omp2-src/crates/tools/src/read/selector.rs:476`);
  - добавить per-target селектор `:outline` поверх `pi_ast::summary::summarize_code` (совместимо с `summarize: true`, позволяет смешивать `a.rs:outline;b.rs:1-40` в одном батче);
  - добавить bounded deterministic `list()` в `InternalUrlHandler`/`InternalUrlRouter` для пустой схемы (`read("artifact://")`, `read("skill://")`, `read("memory://")`);
  - реализовать `MemoryUrlHandler` (~100 LOC, `MAX_RECORDS=100`, `MAX_BYTES=1 MiB`) поверх `MemoryPort` и смонтировать `memory://` в `app_host.rs`.
- **3.3 `OutputSink → artifact://` (строго с учётом `read` инварианта!):**
  - подключить `output_sink` (60% head / 25% tail по границам строк и UTF-8, `512 B/line` clamp, контроль `parcel_cost ≤ 256 KiB` + футер `artifact://<id>:raw:1-...`) к **генерируемым выводам** (`bash`, `eval`, `grep`, `glob`, `find`, `web_fetch`, `git`, `session_search`);
  - **НЕ менять** `read` локальных файлов на middle-elision — `read` обязан сохранять head-only усечение с `:nextOffset-`, чтобы `SnapshotStore::seen_lines` и `emitted_whole_lines` остались точными; для `artifact://` обязательно `spill_allowed = false`.
- **3.4 Rich Display `displays[]` и потоковый ZIP-экспорт:**
  - в `eval_kernel/port.rs` и `EvalKernelOutcome` перестать терять структурированные `EvalDisplayOutput`: пробрасывать ограниченные `details.displays[]` (5 вариантов: `Json`, `ImageData`, `Image(blob_sha)`, `Markdown`, `Status`, большие >1 KiB — через `BlobStore`), сохраняя текстовый summary для LLM;
  - расширить `SessionSearchPort::export` потоковым `Zip` (`io::copy` в `ZipWriter`, без загрузки всех файлов в RAM).
- **3.5 Параллелизм и I/O:**
  - перевести plain `pi-walker::collect()` на bounded streaming при заданном лимите и прокинуть проверку `CancelSignal` внутрь циклов `file_search.rs` (`grep`/`ast_grep`);
  - проставить `read_only = true` на оставшихся async read-вызовах `pi-vcs`, сделать `release_gix_after_op: bool` настраиваемым параметром `AndroidGitPort` (дефолт `true` на compact Android, `false` на high-RAM/Linux).

---

## ФАЗА 4 — Статическая и динамическая верификация (ядро + тесты + CI)
- **4.1 Пост-правочный `pi-ast` синтаксический сенсор (дельта-режим):**
  - реализовать чистую проверку синтаксиса через `pi-ast` после успешных `edit`/`write`/`apply_patch` (поддержать `android-grammars` через порт/конфигурацию фич, чтобы Kotlin/Java тоже проверялись на Android);
  - ОБЯЗАТЕЛЬНО считать **дельту новых `ERROR`-узлов** (до vs после правки), чтобы не шуметь на предсуществующих ошибках; при появлении новых ошибок дописывать компактную диагностику (`file:line`) в вывод тула и `details.warnings`.
- **4.2 `write_tree` OID и `CrossTurnLoopGuard` / `AttemptRepetitionGuard`:**
  - пробросить `pi-vcs::write_tree` в `ports::GitPort` + `AndroidGitPort`;
  - ввести в `SessionActor` дешёвый счётчик `mutation_epoch: u64` (бампается на любой мутирующий тул), чтобы не звать `write_tree` на каждом вызове;
  - портировать из `~/tmp/omp2-blyzer/crates/ai/src/recovery/repetition.rs` (MIT + атрибуция):
    1) `AttemptRepetitionGuard` (детектор зацикливания внутри стрима с исключением чистых цифр/пунктуации),
    2) `CrossTurnLoopGuard` (канонический JSON без intent-метаданных), **дополненный гейтом по неизменному `tree_oid` / `mutation_epoch`** (ленивый вызов `write_tree` только при совпадении кандидата после `bash`/`eval`);
  - добавить опциональный `StopGate` (выключен по умолчанию — Zero-Overhead Fast-Path), проверяющий свежесть `criteria.json` по `tree_oid`.
- **4.3 Тестовый щит ядра:**
  - добавить локальные инвариантные тесты в `app_host.rs` и `session_actor.rs` (`history_clean`, `pending_tool_calls`, compaction cooldown, rewind reset);
  - добавить property/golden-тесты: (a) `SessionSnapshot::elide_to_parcel_budget` всегда `≤ 384 KiB` на произвольных Unicode/control-строках; (b) 100% эквивалентность `apply_history_event` и `fold_open_session`; (c) `edit_core/hashline` BOM/CRLF/rollback; (d) `policy.rs` Python-токенизатор; (e) `pi-walker` ranked + `limit=0`;
  - завести минимальный Linux eval-набор (5–10 детерминированных сценариев на фейковых/тестовых репо для проверки шагов, `prefix_stable_bytes` и отсутствия циклов).

---

## ФАЗА 5 — Субагенты (`PR 4.7a`: read-only `Explorer` / `Reviewer`)
- Доноры алгоритмов: `~/tmp/omp2-src/crates/agent/prompts/{roles/scout.md,roles/reviewer.md,subagent/system.md}`, `~/omp-ts-latest/packages/coding-agent/src/task/{parallel.ts,types.ts}` (`canSpawnAtDepth`), `~/tmp/omp2-blyzer/crates/driver/src/subagent/spawn.rs:1526-1562` (`allocate_id`).
- Реализовать в `aragent-engine`:
  - `AgentRole`: `Main`, `Explorer` (`fast` слот, read-only subset: `read`, `glob`, `grep`, `ast_grep`, `find`, `git`), `Reviewer` (`default` слот, read-only + diff, fresh context), задел `Worker` (отключён до 4.7b);
  - `TaskTool` с отдельной глубиной `MAX_SPAWN_DEPTH = 2` (не путать с `MAX_NESTED_DEPTH = 8`; при достижении лимита `task` исключается из subset ребёнка);
  - `tokio::sync::Semaphore` с настраиваемым `max_subagents` (дефолт 2) и `OverflowMode::Reject | Queue` (`Reject` по умолчанию на 4 ГБ Android);
  - запуск ребёнка как изолированного `SessionActor` (клонированные `Arc` портов, **свежие** `todo`/`staging`/`snapshots`/`hashline_registers`, суженный `ToolRegistry::subset`, **отдельный бриджующий `EventSink`**, который НЕ пробрасывает сырые события ребёнка в родительский UI, а шлёт только компактный `[child-id] <tool>` в родительский `ToolProgress` — нулевые изменения `ProtocolDtos.kt` и UI);
  - каскадная отмена: `parent_cancel → child_cancel` (biased `select!` по `watch::Receiver<bool>`), отмена/таймаут ребёнка не отменяет родителя;
  - возврат результата: `Settled` конверт с `ModelUsage` (агрегируется вверх) + `<output>` через `OutputSink → artifact://`, а при отмене/таймауте — salvage-формат `[cancelled after N req, M tok — last activity: "…"]`.
- Тесты: изоляция сторов, fail-closed subset (ребёнок не может вызвать `write`/`bash`), `MAX_SPAWN_DEPTH=2`, `Semaphore` reject-over-limit, каскадная отмена + salvage-конверт, отсутствие утечки сырых событий ребёнка в родительский `EventSink`.

---

## ФОРМАТ ОТЧЁТА ПОСЛЕ КАЖДОГО PR
После завершения каждого атомарного PR выдавай короткую карточку:
1. `PR ID / Фаза / Commit SHA`
2. Изменённые файлы (кратко)
3. Результаты локальных проверок / тестов / CI-статус
4. Подтверждённые инварианты (портативность `aragent-engine`, Security Gate, `deny.toml`, KV-кэш) и готовность к следующему шагу.

---

## ШАГ 0 PREFLIGHT (2026-12-29, HEAD `ebb0b604`, локально ahead 2)

1. `main...origin/main [ahead 2]` (`e5991e97`, `ebb0b604` — CI-оптимизации, пуш после этого preflight). CI ран `52508611086` (`5530fd8c`) — success; APK `~/apk/agent-5530fd8c/` 67 242 864 Б, sha256 OK.
2. `output_sink::bound_output` подключён: `bash:150`, `eval:292,342`, `grep:256`, `glob:115`, `find:425`, `web_fetch:127`. `read` — head-only + spill оригинала в артефакт (инвариант Phase 3.3 уже соблюдён). НЕ подключён: `git`, `ast_grep`, `ast_edit`, `ask`, `memory_edit` (Phase 3.3 доберёт генерируемые).
3. `edit_core/virtual.rs`: чтение батча `load`/`read_whole` (`:133`) + повторное чтение в `verify_source_unchanged` (`:285`, `read_whole_cancelled` + сравнение с expected) — двойное чтение подтверждено (Phase 3.1). `log.rs:1008-1035`: провал rename сохраняет live-файл (`restored`), провал gzip восстанавливает raw обратно — потеря сегмента закрыта (`c8502b61`), Phase 0.5 = NOTHING TO DO.
4. Точные обратные зависимости (dep-строки): `pi-iso` ← только `pi-agent`; `pi-grep-pattern` ← только `aragent`; `aragent` ← только `aragent-jni`; `pi-agent` ← {`aragent`, `aragent-jni`}; `aragent-jni` ← никто. Активный стек (`aragent-engine` + `aragent-android`): **0 зависимостей на legacy** (совпадения grep в их Cargo.toml — комментарии). Ссылки вне графа: CI matrix legs тестируют legacy (`android-apk.yml:106,109`), notices читает `crates/pi-agent/src/utok/data/LICENSE.ctok` (`:871`), android-lint собирает `:core:native` с `-PincludeLegacy=true` (`:1343`); `deny.toml`/`about.toml` прямых ссылок на крейты не содержат (grep пуст). `settings.gradle.kts:27` гейтит `android/{app,feature,core/data,core/native}` — все 4 каталога на месте.
5. `pi-ast`: `core-grammars` = bash, c, cpp, go, javascript, json, md, python, rust, toml-ng, typescript, yaml; `android-grammars` = core + kotlin + java (`Cargo.toml:83`); `default` = core + full-grammars.

### Статус Фаз и список коммитов

- **Фаза 0 — DONE:** 0.1 `001160da`; 0.2 `cfd8b2f1` + `90d244b7` + `5530fd8c` (+ CI-fallout `fbb8cfae`, `a2141a51`); 0.3 `cfd8b2f1` (+ `StagedThumbnail.kt` в `fbb8cfae`); 0.4 `cfd8b2f1` + wiring `action_for_known` в `90d244b7`; 0.5 закрыто ранее `c8502b61` (верифицировано в п.3).
- **CI-оптимизации (вне фаз):** `e5991e97` + `ebb0b604` (local ahead, этот пуш).
- **Фаза 1:** 1.1 локальный тег `archive/pre-legacy-cleanup` на `5530fd8c` + копирование `runner_qjs.js` в `aragent-android` (+ `vendor/rmcp` не трогать, `pi-agent/mcp` — ссылка на тег); 1.2 удаление 5 крейтов одним коммитом (граф замкнут внутри legacy) + Android legacy + `includeLegacy` + чистка workspace deps + `Cargo.lock`; 1.3 `deny.toml`/`about.toml` sync + CI-гейт изоляции engine + `docs/archive/`.
- **Фаза 2:** 2.1 BandAssembler+BandHash; 2.2 RosterLatch (`Arc<[ToolDefinition]>`); 2.3 SkillReader (убрать `std::fs` из `skills.rs`); 2.4 модульный промпт `include_str!` + `Abort::Skipped` текст + аудит схем 23 тулов.
- **Фаза 3:** 3.1 virtual single-read + zero-match фрагмент; 3.2 literal probe + `:outline` + bounded `list()` + `MemoryUrlHandler`; 3.3 output_sink для `git` (+`session_search` когда появится); 3.4 `details.displays[]` + streaming Zip export; 3.5 walker bounded/cancel + pi-vcs `read_only` + `release_gix_after_op` param.
- **Фаза 4:** 4.1 pi-ast delta-сенсор ERROR-узлов; 4.2 `write_tree` OID + `mutation_epoch` + `AttemptRepetitionGuard`/`CrossTurnLoopGuard` + `StopGate`; 4.3 invariant/property/golden тесты + минимальный eval-набор.
- **Фаза 5:** PR 4.7a — `AgentRole`+`TaskTool`+изолированный child `SessionActor`+bridge `EventSink`+`Semaphore`+salvage (атомарно, саб-коммиты внутри).

**ГЕЙТ:** старт Фазы 1 — после подтверждения пользователя (Фаза 0 уже закрыта до preflight, вопреки базе `532f82c4` в тексте плана).

### Уточнения владельца (гейт после preflight, 2026-12-29)

- **Фаза 3.1** (`virtual.rs:133/:285`): убрать избыточное повторное чтение внутри одного атомарного батча без ослабления TOCTOU/stale-проверки для staged `ast_edit`.
- **Фаза 3.3** (`output_sink`): доподключить `git`, `ast_grep`, `ast_edit`; проверить `session_search`/`session_export` (`ask` и `memory_edit` пропустить); убедиться, что `read("artifact://...")` работает с `spill_allowed = false`.
- **Фаза 4.1** (`pi-ast` сенсор): перевести `aragent-engine/Cargo.toml` на `android-grammars` (`core + kotlin + java`), чтобы сенсор и host-тесты движка сразу покрывали Kotlin и Java (на APK это даёт +0 байт).
- **Фаза 1 execution notes:** `zip` в `[workspace.dependencies]` сохранён под Фазу 3.4; `[patch.crates-io] rmcp` закомментирован (vendor-каталог на диске сохранён); продюсеры артефактов (`router-android`, `build-native-*`, `license-audit`) не гейтятся path-filter'ом; нотарисы без ctok-правила (токенизатор был только в удалённом `pi-agent`).
