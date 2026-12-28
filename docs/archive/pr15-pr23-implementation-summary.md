---
title: "PR 1.5 -> PR 2.3 implementation summary (2026-12-27)"
kind: archive
status: superseded
date: 2026-12-27
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "сводка PR 1.5-2.3 — исторический снимок на 7247eb86"
domain: cross-platform
---

# Сводка реализации: PR 1.5 → PR 2.3 (v1 local commits landed; review/push pending; full port not landed), Waves 1.5–2

> **Обновление после завершения ImplPr23Engine2 (2026-12-27).**
> Базовый аудит ниже снят на `7247eb86`; текущее состояние `main`:
> `2cf4825d` + `7247eb86` (`atomic_write`) → `bd3870a9` (PR 2.3 engine)
> → `d444a7206f` (OMP-compatible xxh32 + rollback POSIX mode)
> → `c9a759b8c5` (UI hashline test) → `38cd293c87` (docs sync)
> → `fc3235fdbd` (terminal-newline hash fix) → `a6053eae3c` (vector docs).
> Review/push PR 2.3 pending. См. также `pr23-pre-merge-re-audit.md` и
> `edit-modes-design.md`.
>
> **Post-summary update (2026-12-27, before merge):** the self-written
> hashline v1 described below is superseded by the Reuse-First Gate
> decision `omp-hashline-reuse-decision.md` — full port of fresh OMP TS
> `@oh-my-pi/hashline` 18.1.5 into `edit_core` (payload BOM strip,
> single-pass `stripHashlinePrefixes`, lenient parser, 40-line/512-column
> seen-line guard, block ops via the approved `pi-ast` dependency,
> recovery remap, per-session clipboard registers, stale-tag diagnostics,
> upstream vectors); v1 `PUT >0` is removed in favor of TS `<1` head.
> `edit_variants` fuzzy/parser/CAS port closes donor divergences. PR 2.3
> review findings (P1 EOF append, P2 replace no-op/indent, P2 move
> failure attribution) are being fixed. UI polish decisions are in
> `chat-containers-unification.md` §1 / `unified-continuation-plan.md`.
> Implementation in progress; not landed/committed/pushed.

- Baseline: `bd8e259ec6` (Wave 0–1 closeout)
- HEAD baseline аудита: `7247eb86` (на момент первой редакции,
  `0 ahead / 0 behind`); текущий `main` — локальная ветка PR 2.3 surface
  tip на момент обновления (`bd3870a9`/`d444a7206f`/`c9a759b8c5`/
  `38cd293c87`/`fc3235fdbd`/`a6053eae3c`), review/push pending
- Дата аудита: 2026-12-27
- Диапазон: 27 коммитов, 83 файла, +7029/−6214 (`git diff --stat bd8e259ec6..HEAD`)
  - В объём входят массовые удаления архивных документов в `2679cafe`
    (≈ −4000 строк docs) — гигиена документации, не фичи.
- Метод: два прохода. Pass 1 — `git log`/`git diff --stat`, план
  (`docs/status/unified-continuation-plan.md`), контракты
  (`docs/contracts/execution-contract.md`), реестр агентов
  (`docs/status/agent-registry.md`). Pass 2 — сверка каждого утверждения
  с фактическим кодом/тестами HEAD (codegraph/grep/read): символы, схемы
  инструментов, места использования.
- Сборки и тесты не запускались (read-only аудит, Termux-light only).
  CI-статусы ниже — как записано в плане, локально не перепроверялись.

## 0. Инвентаризация коммитов диапазона

### PR 1.5 (закрыт на `f431a3a3`)

| SHA | Суть |
|---|---|
| `c2795f91` | style(chat-ui): drop unused HorizontalDivider import |
| `2c4bc13d` | refactor(app): decode all live events through generated AgentEvent DTOs |
| `85f88266` | refactor(app): hoist typed event fields out of state lambdas |
| `08677cf7` | docs(status): rewrite continuation plan for Waves 1.5-4 |
| `312e2504` | fix(app): cancel malformed asks and remove dead durable classifier |
| `85972541` | test(pi-ast): cover Kotlin/Java tag queries and android-grammars CI |
| `f431a3a3` | chore: address PR 1.5 review nits |

### PR 2.1 (закрыт на `7987624f`, включая UI/docs-сопутствующие коммиты окна)

| SHA | Суть |
|---|---|
| `0b222df5` | docs(plan): fold full Waves 1.5-4 spec into continuation plan |
| `5b913e5f` | feat(paths): map absolute guest paths under optional guest mount |
| `df775049` | feat(engine): add layered hook pipeline (L0–L3) |
| `020f2c05` | docs(plan): address plan review findings |
| `009e0a2c` | feat(workspace): add bounded read_whole for whole-file reads |
| `657ef056` | feat(engine): wire hook pipeline through actor and batch dispatch |
| `5e8f65fe` | fix(chat-ui): treat cache-only usage as known prompt tokens |
| `607c7cf8` | fix(engine): close PR 2.1 review findings |
| `d59406b1` | fix(engine): complete PR 2.1 hook and tool review fixes |
| `bd49cdd8` | fix(chat-ui): align tool cards and timeline with prototype |
| `2679cafe` | docs: archive stale plans and sync active norms |
| `6528a454` | fix(engine): drop Debug bound in prepare_call tests |
| `77dba2c4` | test(chat-ui): fix ToolCardQaTest compile errors |
| `7987624f` | fix(chat-ui): align ast_edit target and section tests |

### PR 2.2 (закрыт на `90ed1608`)

| SHA | Суть |
|---|---|
| `7ebe5f29` | docs(plan): mark PR 2.1 closed and PR 2.2 in progress |
| `c12f1e1e` | refactor(file_search): return structured glob and grep outputs |
| `90ed1608` | fix(file_search): close PR 2.2 review findings |
| `79097e37` | docs(plan): close PR 2.2 and register PR 2.3 scout |

### PR 2.3 — landed commits (базовый срез `7247eb86` + последующие engine/docs; см. §4.2/§5.1)

| SHA | Суть |
|---|---|
| `2cf4825d` | feat(android): add shared atomic write primitive |
| `7247eb86` | fix(android): import OpenOptionsExt for atomic write |
| `bd3870a9` | feat(edit): PR 2.3 engine (EditEngine/VirtualWorkspace/apply_patch D6/Hashline) |
| `d444a7206f` | fix(edit): OMP xxh32 content tags + rollback POSIX mode restore |
| `c9a759b8c5` | test(chat-ui): hashline edit presentation |
| `38cd293c87` | docs: PR 2.3 contracts/plan/audit sync |
| `fc3235fdbd` | fix(edit): preserve terminal newline in content tag hash |
| `a6053eae3c` | docs: correct xxh32 terminal-newline vectors |

## 1. PR 1.5 — tail closure and safety nets

### Реализовано

1. **Typed DTO-миграция live-событий.** Все живые события декодируются
   через сгенерированные `AgentEvent` DTO, а не ручным парсингом JSON:
   - `decodeAgentEvent` через `liveEventJson.decodeFromJsonElement<AgentEvent>()`
     — `android/agent-app/src/main/kotlin/dev/aragent/agent/ProtocolEventDecoder.kt:180-181`;
   - декодер с коалесценцией delta/reasoning и stale-batch fence —
     `ProtocolEventDecoder.kt:304-406`;
   - `85f88266` вынес typed-поля событий из state-лямбд в
     `AgentChatViewModel.kt` / `TimelineProjector.kt`.
2. **Malformed `ask.requested` не теряется, а отменяется.** Если кадр не
   прошёл строгий DTO-декод, но `request_id` извлекается и батч не stale,
   вызывается `onMalformedAsk` (`ProtocolEventDecoder.kt:347-353`); хост
   применяет session/suppression guard, и `AskCoordinator` отправляет
   `ask.respond(cancelled=true)`
   (`AskCoordinator.kt:172-182`, `AgentChatViewModel.kt:2073`).
   Раньше такой ask завис бы без карточки.
3. **Удалён мёртвый `isDurableEventType`.** Единственный источник —
   `durableSeqOrNull()` (`ProtocolEventDecoder.kt:91-98`, 5 durable-вариантов:
   AssistantMessage, UserMessage, ToolResult, TurnFinished, ContextCompacted).
4. **pi-ast Kotlin/Java.** Тесты tag-query → RepoMap definitions/references:
   Kotlin — `crates/pi-ast/src/map.rs:1274`, Java — `crates/pi-ast/src/map.rs:1309`
   (assert-ы: `used_tags`, parsed без ошибок, refs ≥ 1).

### Файлы/области

- `android/agent-app/src/main/kotlin/dev/aragent/agent/ProtocolEventDecoder.kt`
- `android/agent-app/src/main/kotlin/dev/aragent/agent/AskCoordinator.kt`
- `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentChatViewModel.kt`
- `android/agent-app/src/main/kotlin/dev/aragent/agent/TimelineProjector.kt`
- `crates/pi-ast/src/map.rs`
- `.github/workflows/android-apk.yml`

### Тесты и CI

- `ProtocolEventDecoderTest.kt:26,39,45-66` — durable/ephemeral-разбиение,
  malformed-ask dispatch; `AssistantReasoningDelta` и `ToolArgumentsDelta`
  добавлены в ephemeral-исключения в `f431a3a3`.
- `AskCoordinatorTest.kt:220` — `malformedAskRequestSendsCancelledResponseWithoutCard`.
- `AskHintTest.kt`, `ViewModelContractTest.kt`, `AttachmentParserTest.kt`,
  `RowsGroupingTest.kt`, `TimelineProjectorTest.kt`.
- CI: добавлен шаг `cargo nextest run -p pi-ast --no-default-features
  --features android-grammars` — `.github/workflows/android-apk.yml:62-65`
  (коммит `85972541`). В плане записан успешный run `52019281475` и
  проверенный APK `~/apk/agent-f431a3a3/agent-app-release.apk` (`.sha256` OK).

### Contract/doc sync

- План обновлён в тех же коммитах (`2c4bc13d`, `f431a3a3`).
- Контракты не затронуты — поверхность протокола не менялась.

## 2. PR 2.1 — ValidatedCall / Workspace / guest_mount / HookPipeline

### Реализовано

#### 2.1.1 Validate-once `prepare_call` / `ValidatedCall` (typed parse-once — открыто)

- `prepare_call` — `crates/aragent-engine/src/tools/mod.rs:81-94`:
  object-shape check → registry lookup → tool `validate` под `ToolLimits`.
- `ValidatedCall` — `crates/aragent-engine/src/ports.rs:1052-1093`: несёт
  tool + name + arguments (сырой `serde_json::Value`) + limits +
  concurrency; dispatch не повторяет `validate`/lookup по имени.
- **Важно (audit ScoutPr23Audit):** это validate-once, а не typed
  parse-once: `Tool::execute` в каждом инструменте (включая write/edit/
  apply_patch/bash) снова парсит JSON-аргументы. Для рисковых инструментов
  parser differential между policy и execute остаётся открытым до
  отдельного typed `ParsedArgs` (вынесено в post-Wave-2 аудит).
- Depth-0 путь сохраняет историческую очерёдность ошибок через
  `prepare_depth0_call` (`engine.rs:2284-2300`), включая internal-отказ
  `ast_edit {op}` на глубине 0.
- Nested `xd://`-вызовы идут через тот же `prepare_call` и тот же
  hook/policy-гейт (`engine.rs:2133-2180`); единственное исключение —
  staged-preview resolve/reject (`engine.rs:2102-2105`).

#### 2.1.2 `ToolLimits`

- Единое значение caps `max_output_bytes` / `max_text_bytes` —
  `ports.rs:807-820`; пробрасывается в контекст вызова, prepared call и
  execution context не могут разойтись в caps.

#### 2.1.3 `BoundedFile` и замена строковых маркеров

- `enum BoundedFile { Whole(String), TooLarge { limit } }` — `ports.rs:464-467`.
- Default `read_whole` — `ports.rs:499-501`.
- Потребители вместо 4 MiB-строковых маркеров: `tools/edit.rs:167,221`,
  `tools/apply_patch.rs:328,362,380`, `tools/ast_edit.rs:286`,
  `tools/write.rs:110-112`, Android `workspace.rs:312`
  (`WHOLE_FILE_READ_LIMIT`).
- Android-реализация `read_whole` — `crates/aragent-android/src/workspace.rs`.

#### 2.1.4 `CancelSignal` в FS-операциях

- Cancel-aware варианты порта (`read_text_cancelled`,
  `read_whole_cancelled`, `write_text_cancelled`, `edit_text_cancelled`,
  `ports.rs:532-573`).
- Использование инструментами: `read.rs:275`, `write.rs:110,119`,
  `edit.rs:163,175,185,253`, `apply_patch.rs:325,349,358,373,397,406`,
  `ast_edit.rs:330,360`, `eval.rs:145`.

#### 2.1.5 `ContainedRoot` + `guest_mount`

- `crates/aragent-android/src/paths.rs:104-147`: конструктор
  `with_guest_mount(root, Option<&str>)`, нормализация trailing slash,
  точный маппинг `/workspace` и `/workspace/…` → host root.
- Сохранены жёсткие инварианты: `canonicalize` при конструировании,
  lexical-нормализация с отказом ParentDir/RootDir/Prefix
  (`paths.rs:179-188`), recheck `starts_with(root)` после resolve
  (`paths.rs:293-295`). Чужие абсолютные пути по-прежнему отклоняются.
- Тесты: `paths.rs:752-790` (`guest_mount_default_none_and_validation`,
  `guest_mount_lexical_translation`, `guest_mount_resolve_existing_and_parent_create`).
- **Ограничение:** в production-коде `with_guest_mount(Some("/workspace"))`
  пока никто не вызывает (grep находит только конструктор и тесты в
  `paths.rs`) — это шов для PR 3.2, а не подключённая фича.

#### 2.1.6 `HookPipeline` (L0–L3)

- Модуль `crates/aragent-engine/src/hooks.rs` (создан `df775049`, +846):
  - L0 Observer (`on_turn_start`/`on_turn_end`/`on_tool_result`);
  - L1 Mutator (`before_model_call`, `before_tool_call -> args`,
    `after_tool_call`);
  - L2 Gate (`before_tool_call -> Block`, первое блокирующее решение побеждает);
  - L3 Stream Rules (`StreamRule`, лимит ≤1 срабатывание на правило
    per `(session_id, turn_id)`, in-memory).
  - Семантика и ограничения — `hooks.rs:1-19`; структура — `:180-187`;
    mutator→gate проход — `:297-315`.
- Подключение: `AppHost::set_hooks` (`engine.rs:2398`), снимок пайплайна
  при открытии сессии, `on_turn_start` (`engine.rs:1583`), `before_tool_call`
  ДО валидации (`engine.rs:1751`, nested — `:2134`), `after_tool_call` /
  `on_tool_result` в `execute_call`. Экспорт типов — `lib.rs:30`.
- **L3 пока каркас:** `check_stream_rules` существует в `hooks.rs`, но в
  `turn_loop.rs` не вызывается, `ttsr_injection` в журнал не пишется
  (прямо указано в `hooks.rs:15-19` — scope PR 2.4).

#### 2.1.7 Параллельные батчи

- Классификация `ToolConcurrency::{Shared, Exclusive}` (`ports.rs:751`,
  default `Exclusive`); Shared объявлен у read/glob/grep/ast_grep/think/web_search.
- Диспетчер (`turn_loop.rs:673-703`): максимальная серия последовательных
  Shared-вызовов запускается параллельно с окном
  `MAX_CONCURRENT_READ_ONLY_TOOLS = 4` (`engine.rs:136`, JoinSet sliding
  window — `engine.rs:1887-1955`); результаты пишутся в журнал строго в
  исходном порядке `tool_calls`, а не в порядке завершения.
- Exclusive, одиночные и ineligible (Ask/Deny/invalid) вызовы — последовательный
  путь; eligibility = `!has_tool_hooks && id non-empty && prepare ok && policy Allow`
  (`engine.rs:1870-1876`). Замена именного списка: `is_shared_tool` через
  `tool.concurrency()` (`engine.rs:2267-2275`).
- Steer посреди батча: не стартовавшие вызовы получают skipped-результат,
  батч завершается (`turn_loop.rs:652-670`).
- Зафиксированные семантические следствия: регистрация tool-хуков отключает
  конкурентный путь (батч сериализуется) — `engine.rs:1871`.

#### 2.1.8 Сопутствующие UI-правки окна PR 2.1

- `bd49cdd8`, `7987624f`: ToolCards/timeline — `ToolPresentation.kt`,
  `ChatToolCards.kt`, `TurnDigest.kt`, `AgentChatScreen.kt`.
- `5e8f65fe`: cache-only usage трактуется как known prompt tokens
  (`router/sse.rs`, `router/sse/usage.rs`).
- `2679cafe`: архивация stale-планов и синхронизация активных норм
  (массовое удаление docs).

### Тесты

- `prepare_call_rejects_non_object_unknown_and_invalid_args`,
  `validated_call_executes_with_prepared_arguments` — `tools/mod.rs:164-193`.
- Hook-тесты (mutator/gate/turn/model) — `engine.rs:9675-9940`;
  `tool hooks must disable the hookless concurrent path` — `engine.rs:9733`.
- `consecutive_read_only_calls_run_concurrently_and_journal_in_call_order`
  — `engine.rs:6925`; `concurrent_read_only_run_stamps_duration_ms` — `:9096`.
- Guest-mount тесты — `paths.rs:752-790`; bounded-read — `workspace.rs`
  (TooLarge на 5 MiB файле).
- В плане: вердикты `RevPr21Android` APPROVE-WITH-NITS, `RevPr21CoreFix`
  APPROVE-WITH-NITS, `RevUiPr21Final` APPROVE; CI run `52041711703`
  (после одного rerun флаки `process_contracts::broker_owned_*`/`task_process_kill`);
  APK `~/apk/agent-7987624f/` проверен.

### Contract/doc sync

- `think`/`todo` уже были в реестре baseline (файлы `tools/think.rs`,
  `tools/todo.rs` в диапазоне не создавались); PR 2.1 добавил им
  Shared-конкурентность и путь через `prepare_call`. Таблица
  `docs/contracts/execution-contract.md:113-114` соответствует коду.
- План: `0b222df5` (fold Waves 1.5-4), `020f2c05`, `7ebe5f29` (mark closed).

## 3. PR 2.2 — typed FileSearch + shared `;` splitter

### Реализовано

#### 3.1 Типизированные выходы порта

- `GrepOutput { text, matches, matching_files, files_searched,
  skipped_unreadable, oversized_files, capped_files, limit_reached,
  output_truncated }` — `ports.rs:649-662`.
- `AstGrepOutput { text, total_matches, matches_returned, files_searched,
  parse_errors, parse_errors_total, limit_reached }` — `ports.rs:664-676`.
- `GlobOutput { paths }` — `ports.rs:678-682`.
- Сигнатуры порта `FileSearch::{list_files, grep_text, ast_grep_text,
  ast_edit_preview}` — `ports.rs:695-745`.
- Адаптер `WalkerFileSearch` (spawn_blocking) —
  `crates/aragent-android/src/file_search.rs:840-907`.

#### 3.2 Path splitter в engine

- `split_path_list_escaped` / `split_path_list` —
  `crates/aragent-engine/src/args.rs:15,54-59`: brace/escape-aware
  (`a{b;c};d`, `a\;b`, `a\{b\}c;d`), юнит-тесты — `args.rs:74-97`.
- Логика удалена из `tools/read.rs` (−54 строки в `c12f1e1e`).

#### 3.3 Глобальные skip/limit по всем корням

- Tool-слой grep/ast_grep/glob агрегирует per-root выходы, дедупит
  overlapping roots; лимиты и skip действуют глобально.
- Review-фиксы `90ed1608`: overlapping-root glob не голодает по лимиту,
  single-file grep уважает skip, zero-match диагностика с legacy-приоритетом,
  mixed-root диагностика для grep/ast_grep, `outputTruncated` отражает
  trailer overflow.

#### 3.4 Убраны строковые сентинелы на уровне порта

- Адаптер возвращает пустой `text` при нуле совпадений; legacy-формулировку
  синтезирует tool-слой (`ports.rs:713-717`). Пустой glob даёт
  `"No files found matching pattern"` (`engine.rs:8363`).
- `FollowLinks::Never` в walker сохранён — `file_search.rs:165`.

### Файлы (ключевые)

- `crates/aragent-android/src/file_search.rs`, `crates/aragent-android/src/paths.rs`
- `crates/aragent-engine/src/{ports.rs,args.rs,engine.rs}`,
  `tools/{grep,ast_grep,glob,read,edit,bash,eval,apply_patch,mod}.rs`
- `android/core/chat-ui/.../ToolPresentation.kt` (мелкий фикс в `90ed1608`)

### Тесты

- `execute_search_tools_global_limit_skip_and_details` — `engine.rs:8397`.
- `file_root_grep_skip_and_overlapping_glob_limits_are_global` — `engine.rs:8521`.
- Zero-match/mixed-root/trailer-overflow кейсы — `tools/grep.rs:288-340`;
  parse-error mixed-root кейсы — `tools/ast_grep.rs`.

### Contract/doc sync

- `docs/contracts/execution-contract.md:110-112` обновлён в обоих коммитах
  (`c12f1e1e`, `90ed1608`) и соответствует коду: поля `details`
  (`count`/`limit` у glob; `matches`/`matchingFiles`/`filesSearched`/
  `skippedUnreadable`/`oversizedFiles`/`cappedFiles`/`limitReached`/
  `outputTruncated`/`skip`/`limit` у grep; `totalMatches`/`matchesReturned`/
  `filesSearched`/`parseErrorsTotal`/`limitReached`/`skip` у ast_grep),
  глобальные skip/limit, 2000-file scan cap, окно ast_grep 50.
- В плане: финальный APPROVE ревьюера `RevPr22` после двух раундов фиксов,
  CI runs `52049014384` + docs-lint `52049014449`, APK
  `~/apk/agent-90ed1608/` проверен. Реестр: `docs/status/agent-registry.md`
  (строки `RevPr22`, `ScoutPr23`).

## 4. PR 2.3 — landed (atomic_write + engine + follow-up)

### 4.1 `atomic_write` (коммиты `2cf4825d` + `7247eb86`, `aragent-android`)

- Новый модуль `crates/aragent-android/src/atomic_write.rs` (~390 строк
  после `7247eb86`, включая `#[cfg(unix)] use std::os::unix::fs::OpenOptionsExt`):
  - единый примитив: temp в целевом каталоге (`create_new`, bounded retry
    ≤64 по уникальным тегам) → chunked write по 64 KiB с cancel-check
    перед чанком → `sync_all` → re-apply mode → atomic rename →
    sync родительского каталога; инварианты — `atomic_write.rs:1-24`;
  - `AtomicWriteOptions { mode, sync_dir, cancelled, commit_gate }` —
    `:53-72`; политика без неявных дефолтов у обоих вызывающих;
  - `CommitGate` — cancel-vs-rename без окна гонки (`:74-123`):
    abort после commit не удаляет приземлённый файл;
  - `DirSync::{BestEffort, Required}` (`:44-50`): workspace — BestEffort
    (legacy), blob store — Required (legacy).
- Потребители мигрированы:
  - `crates/aragent-android/src/workspace.rs` (import `:10`,
    комментарий о вынесении `:733`, вызов `:801`);
  - `crates/aragent-android/src/store/blob.rs` (import `:13`, вызов `:83`,
    racing-put tolerance сохранена политикой вызывающего).
- Регистрация модуля: `crates/aragent-android/src/lib.rs:7`.
- `7247eb86` — компиляционный фикс: unix-импорт
  `std::os::unix::fs::OpenOptionsExt` (`atomic_write.rs:38`), +3 строки.

Это первый пункт PR 2.3 из плана; engine-часть ниже приземлилась в `bd3870a9`.

### 4.2 Engine-часть PR 2.3 (`bd3870a9`, review pending)

- `crates/aragent-engine/src/edit_core/` (`text.rs`/`replace.rs`/`patch.rs`/
  `hashline.rs`/`virtual.rs`/`mod.rs`): `DecodedText` (BOM + построчные EOL без
  конвертации смешанных окончаний, запрет NUL), лестница
  `Exact → TrailingSpace → UniformIndentShift` (строгое отсутствие
  ambiguity fall-through), `EditEngine`, `Hashline` v1 (`PUT/CUT/gap/REM/MV`,
  mode-gated), `VirtualWorkspace` prepare-all + compensating rollback
  (rollback без cancel; отчёт `rolledBack`/`notRolledBack`).
- `tools/apply_patch.rs`: D6 `{input}` канонический + постоянный алиас
  `patch` (ровно один ключ), envelope V4A, prepare-all + rollback.
- `tools/edit.rs`: `EditMode::{Replace, ApplyPatch, Hashline}`
  (`default = Replace`, `enforce_seen_lines = false`), hashline `{input}`
  принимается только в Hashline; режимы без auto-routing/fallback.
- `tools/write.rs`: `stripHashlinePrefixes` для скопированных моделью
  префиксов (ветка `xd://` не тронута).
- `d444a7206f`: content tag переведён на OMP-compatible
  `xxh32(normalize(text), 0) & 0xFFFF` (BOM stripped before hashing;
  `xxhash-rust` уже был в workspace), rollback восстанавливает точные
  POSIX-биты `0o7777` через `Workspace::file_mode` /
  `write_text_with_mode` (тесты move/delete rollback в
  `edit_core/virtual.rs` и host test в `aragent-android/src/workspace.rs`).
- `fc3235fdbd`: terminal newline preserved in hashed normalized text per
  OMP `normalizeFileHashText`; pinned vectors `""` → `5D05`,
  `"a\nb\n"` → `9A46`, `"a\nb"` → `6540` (docs vectors updated in
  `a6053eae3c`).
- `c9a759b8c5`: UI regression test hashline `edit` presentation в
  `ToolPresentationTest.kt` (details `mode: "hashline"`).

## 5. In-progress / uncommitted / not-yet-landed

### 5.1 PR 2.3 engine-часть — приземлена локально (`bd3870a9`, `d444a7206f`)

- `edit_core`, D6 `apply_patch {input}` + `patch` алias, `WriteTool`
  `stripHashlinePrefixes` и hashline-режим присутствуют в `main` на момент
  обновления; review и push ещё не завершены.
- SnapshotStore/read-side snapshot-теги/дрейф/rewind — PR 2.5 (не
  приземлялись); `enforce_seen_lines=true` в PR 2.3 fail-closed с явной
  ошибкой.

### 5.2 Uncommitted / pending (рабочее дерево)

- На `main` больше нет unstaged `ToolPresentationTest.kt`; исходный патч
  сохранён в `~/tmp/pr23-hashline-toolpresentation-test.patch` и перенесён
  в `c9a759b8c5` (details `mode: "hashline"`).
- Docs-правки PR 2.3 закоммичены (`38cd293c87`, `a6053eae3c`); остаётся
  review/push PR 2.3.

### 5.3 PR 2.4 / 2.5 — не начаты

- L3 Stream Rules не подключены к стримингу, `ttsr_injection` не журналится
  (`hooks.rs:15-19` — явный долг PR 2.4).
- Внутренняя форма `ast_edit {op}` всё ещё жива (`tools/mod.rs:76-79`,
  `engine.rs:2292-2296`, nested-exemption `engine.rs:2102-2105`) — удаление
  и `StagingStore` (D7 stop-on-stale, cap 4, symmetric JSON reject) — PR 2.4.
- `compaction.rs` в engine уже существует с baseline (в диапазоне не
  менялся) — фактический остаток scope PR 2.4 по компакции перепроверить
  по коду, а не по формулировке плана. В плане PR 2.4 также: никогда не
  резать на `MessageRole::Tool`, окно суммаризатора, `fast` model slot,
  `max_output_tokens`, RAII guard `compaction_in_flight`. В `turn_loop.rs`
  уже есть `retry_sleep` (cap 60 s, уважает меньший Retry-After) с тестами —
  остаток retry-scope уточнить до старта PR.
- PR 2.5: passive `SnapshotStore` (cap 16–24 MiB, `content_tag`,
  `LineIntervalSet`, `enforce_seen_lines=false`, reset on rewind) и
  checkpoint-хук rewind (private git refs
  `refs/aragent/checkpoints/<session>/<turn_seq>`) — отсутствуют.

## 6. Сквозные инварианты, подтверждённые по коду

- Границы крейтов соблюдены: `aragent-engine` не зависит от Android/JNI/
  HTTP/SQLite/fastproot/pi-agent; `HookPipeline` использует только
  `std` + `crate::domain`/`crate::ports` (`hooks.rs:18-19`).
- Binder-бюджеты android-слоя (512 KiB event batch / 384 KiB snapshot)
  этим диапазоном не затронуты.
- `eval` остаётся native bionic Python и не обёрнут в guest-окружение;
  guest_mount — только шов (см. 2.1.5).
- Замороженные зоны (`android/feature/*`, `:app`, `:core:data`,
  `:core:native`, `crates/pi-agent`) в диапазоне не редактировались;
  изменения `pi-ast` ограничены тестами `map.rs` и CI-шагом.

## 7. Проверенные пробелы и риски для PR 2.3–2.5 и следующих PR

1. **PR 2.3, engine (landed `bd3870a9` + `d444a7206f`, review pending).**
   `EditEngine`/`VirtualWorkspace`/`DecodedText` (BOM, per-line EOL без
   конвертации mixed→CRLF, reject NUL), лестница
   `Exact → TrailingSpace → UniformIndentShift` (без ambiguity fall-through,
   >1 совпадение = ошибка), prepare-all + compensating rollback
   (`rolledBack`/`notRolledBack`, mode restore) реализованы. Остаётся
   review/CI; SnapshotStore/read-теги — PR 2.5.
2. **PR 2.3, wire-контракт D6 (landed `bd3870a9`, docs synced).**
   `{input}` канонический + постоянный алиас `patch` (ровно один ключ);
   `edit_core::hashline` — единственный алгоритм тега
   `xxh32(normalize, 0) & 0xFFFF`, BOM stripped; hashline-режим движка +
   `stripHashlinePrefixes` в `WriteTool`; `ToolPresentationTest.kt` покрыт
   `c9a759b8c5`. `scripts/enumerate-contracts.py --check` по-прежнему
   сверяет только имена методов/инструментов, не аргументы — schema drift
   ловится ревью/тестами, не скриптом.
3. **PR 2.4, L3.** Подключение Stream Rules к стримингу в `turn_loop.rs` +
   durable `ttsr_injection`; текущий in-memory лимит ≤1 привязан к
   `(session_id, turn_id)` — перенести на per-session со сбросом на
   rewind/compaction; retry-политика (`retry_sleep` уже есть) — уточнить
   существующий объём перед реализацией.
4. **PR 2.4, D7.** Удаление internal `op` из `AstEditTool` затрагивает
   `xd://resolve` exemption в nested invoker (`engine.rs:2102-2105`) —
   трогать парой; `StagingStore` stop-on-stale до первой записи.
5. **PR 2.5, SnapshotStore.** Проектировать вместе с hashline из PR 2.3
   (общий `content_tag`), иначе тег придётся переделывать. Дрифт после
   bash/git и откат вне Git через undo-log — по плану.
6. **Guest mount не подключён.** Production-вызовов
   `with_guest_mount(Some("/workspace"))` нет (только тесты `paths.rs`) —
   PR 3.2 обязан построить `ContainedRoot` с `"/workspace"` при активном
   Linux Env, пробросить `workspace_name="/workspace"` в `context_build.rs`
   и не дать `EvalTool` ходить в shell-fallback при активном guest_mount.
7. **Hooks × parallelism.** Любая регистрация tool-хуков молча
   сериализует батчи (`engine.rs:1871`) — корректно, но перфоманс-риск при
   появлении реальных mutator-хостов; задокументировано в `engine.rs:1862-1869`.
8. **Doc lag (закрыт обновлением 2026-12-27).**
   - Execution-status плана обновлён: `2cf4825d`, `7247eb86`,
     `bd3870a9`, `d444a7206f`, `c9a759b8c5` учтены; PR 2.3 — review/push
     pending.
   - Шапка `docs/contracts/execution-contract.md` обновлена: статус
     `active`, фактический контракт активного контура отделён от
     исторического предложения; D6 `{input}` + `patch` alias и PR 2.3
     details зафиксированы.
9. **Непроверенное локально.** Проходящие тесты и CI runs зафиксированы
   только наличием тестового кода и записями плана (runs `52019281475`,
   `52041711703`, `52049014384`/`52049014449`); локальных прогонов в этом
   аудите не было. PR 2.3 engine/UI изменения ждут CI + review.

## 8. Источники

- Диапазон: `git log bd8e259ec6..HEAD`, `git diff --stat bd8e259ec6..HEAD`,
  per-commit stat для `2c4bc13d`, `312e2504`, `85972541`, `f431a3a3`,
  `5b913e5f`, `009e0a2c`, `df775049`, `657ef056`, `c12f1e1e`, `90ed1608`,
  `79097e37`, `2cf4825d`, `7247eb86`, `bd3870a9`, `d444a7206f`, `c9a759b8c5`;
  `git status` (на момент обновления docs/PR 2.3 review — pending).
- Документы: `docs/status/unified-continuation-plan.md` (roadmap,
  mandatory gates, execution status `:382-419`),
  `docs/contracts/execution-contract.md:108-114`,
  `docs/status/agent-registry.md` (RevPr22, ScoutPr23).
- Код (Pass 2): `crates/aragent-engine/src/{ports.rs,hooks.rs,engine.rs,
  turn_loop.rs,args.rs,lib.rs}`, `tools/{mod,apply_patch,edit,write,read,
  grep,ast_grep,glob,ast_edit,eval,bash}.rs`;
  `crates/aragent-android/src/{paths.rs,file_search.rs,workspace.rs,
  atomic_write.rs,store/blob.rs,lib.rs}`;
  `crates/pi-ast/src/map.rs`; `.github/workflows/android-apk.yml`;
  `android/agent-app/.../{ProtocolEventDecoder,AskCoordinator,
  AgentChatViewModel}.kt`;
  `android/core/chat-ui/.../ToolPresentation.kt`.

## Addendum (2026-12-27): PR 2.4 supersedes §5.3 statements above

PR 2.4 implemented locally in `cb93ba5d..665ef4ecee`: TTSR wired
(`engine.rs:1696-1712`, journal `ttsr_injection`), `{op}` removed
(`ast_edit.rs:231-233` + direct `write xd://resolve|reject` dispatch
`write.rs:113-116`), `StagingStore` cap 4/generation/D7 stop-on-stale;
final review + exact-SHA CI pending. PR 2.5 still not started. Body
above remains the dated PR 1.5→2.3 snapshot.
