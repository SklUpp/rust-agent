---
title: "Реализация минимального агента с роутером (`aragent-engine`): точечное переиспользование"
kind: architecture
status: draft
date: 2026-12-21
updated: 2026-12-29
domain: core
---

# Реализация `aragent-engine` с точечным переиспользованием

> **Актуальность (2026-12-27).** §§1–13 — проект v0 (2026-12-21/23), ниже
> §14 — живой журнал. Текущий код: registry из **14 tools** (добавлен
> `apply_patch`, `58c0cef6`/`147750e2`), все 14 схем closed
> (`additionalProperties:false`), header v2; после консолидации CI
> (`6d960ad1`/`3610ec69`) все джобы агента живут в одном
> `android-apk.yml` (`agent-apk`, `:agent-app:assembleRelease`), а
> `agent-ci.yml` удалён; `docs-lint.yml` остаётся отдельным;
> UI-контейнеры — `status/chat-containers-unification.md`; старый `design-patterns.md` — архив вне git
> (описание UI в §9 ниже — исторический v0). См. §14 и
> `docs/archive/deferred-implementation-plan.md`.
> **Консолидация (2026-12-29):** Phase 1 удалил legacy-стек
> (`crates/{aragent,aragent-jni,pi-agent,pi-iso,pi-grep-pattern}`,
> `android/app`, `android/feature/*`, `:core/{data,native}`);
> донорская история — локальный тег `archive/pre-legacy-cleanup`.
> Текущий registry — 23 tools
> (`crates/aragent-engine/src/tools/mod.rs`); исторические
> «14 tools» ниже — снимки своих дат. Канонический forward-план —
> `status/unified-continuation-plan.md`.
> **UI/редактор (2026-12-27, цель):** лимит Output/Thinking-превью —
> `BlockMaxHeight=300dp` (в исторических пунктах §7/§9 ниже ещё
> упоминается 280dp — superseded); Output/Diff — радиус 8dp на всех
> углах; hashline в `edit_core` — полный порт OMP TS 18.1.5 (Option B,
> `pi-ast` для block ops; `status/omp-hashline-reuse-decision.md`,
> `status/edit-modes-design.md`).

Документ описывает, как реализован v0 из
[минимального агента](../archive/minimal-agent-router.md), не удаляя, не перемещая и не ломая
существующий runtime. Новое добавляется отдельными единицами, а проверенные части
переиспользуются: persistent shell — через workspace-крейт `pi-shell` (brush); TLS/SSE и
atomic-write helpers — локально адаптированные копии из `pi-agent` (без зависимости от
крейта `pi-agent`); общие презентационные компоненты чата вынесены из `feature:chat` в
`:core:chat-ui` и используются и старым чатом, и `agent-app`.

## 1. Принцип изменений

| Что | Решение | Почему |
|---|---|---|
| Старые крейты `crates/aragent`, `crates/pi-agent`, `crates/aragent-jni` | Не удалять, не переименовывать и не линковать целиком в новый APK; `pi-agent` не является dependency `aragent-android` | Минимум движений и нулевой риск регрессий старого APK |
| `crates/pi-shell` | Использовать как dependency `crates/aragent-android` для persistent brush-shell | Не писать shell с нуля; переиспользовать проверенный OMP/Aragent shell |
| Код `pi-agent` (TLS/SSE/atomic-write helpers) | Локально адаптированные копии в `aragent-android` (`router/tls.rs`, `router/sse.rs`, atomic helpers `workspace.rs`) с атрибуцией | Переиспользовать реализацию без тяжёлой связи с полным агентом |
| Старые Android-модули `:app`, `:core:data`, `:core:native` | Не подключать к `:agent-app`; менять только импорты вынесенных общих UI-типов в `AppNavHost` | Старый runtime/сервисы не попадают в новый APK |
| Общие компоненты чата `:feature:chat` | Вынести презентационные модели/карточки/composer/model picker в новый `:core:chat-ui`; `feature:chat` и `agent-app` используют его | UI строится на частичной базе Aragent без дублирования и без тяги `:core:data` в agent-app |
| Панель авторизации провайдеров `:feature:router` | Вынести `RouterScreen`/guard/status parser/строки в новый `:core:router-ui`; legacy `RouterViewModel` и `agent-app` Providers screen используют его | Провайдеры/OAuth управляются через существующую management-панель роутера, а не пишутся заново |
| Новый Rust-код | Два новых члена существующего Cargo workspace: `crates/aragent-engine` и `crates/aragent-android` | Не создавать отдельный workspace; переиспользовать `Cargo.toml`/`Cargo.lock`/CI-профиль |
| Новый Android-код | Новый модуль `android/agent-app` (`dev.aragent.agent`) + `android/core/chat-ui` + `android/core/router-ui` в существующем Gradle-проекте | Переиспользовать Gradle wrapper, version catalog, `compileSdk`, `:core:ui` |
| Роутер | Использовать существующий `router-android`/`librouter.so` без изменений | Отдельный процесс; Go-код не связывать с Rust |
| Небольшие router-классы Kotlin (`RouterJni`, `RouterService`, `RouterClient`, `RouterIpc`, `NativeLog`) | Скопировать в `agent-app` (с сохранением JNI-пакета `dev.aragent.core.nativebridge`), оригиналы не перемещать | JNI-символы `librouter.so` привязаны к имени пакета/класса; копия изолирует новый APK от `:core:native` |
| Существующие файлы, которые всё же меняются | `Cargo.toml`/`Cargo.lock`, `crates/aragent-android/Cargo.toml` (workspace `pi-shell`/`flume`), `android/settings.gradle.kts` (`:agent-app`, `:core:chat-ui`, `:core:router-ui`), `android/feature/chat/**`, `android/feature/router/**` и `AppNavHost.kt` (переход на общие UI-типы), `.github/workflows/agent-ci.yml` и `.github/workflows/android-apk.yml` (agent-джобы; legacy gated `-PincludeLegacy=true`) | Минимальный diff в общих точках; legacy-поведение сохраняется |

Новых внешних зависимостей в v0 не добавляется: используются уже объявленные workspace-крейты
(`serde`, `serde_json`, `tokio`, `reqwest`, `futures`, `thiserror`, `libc`, `jni`, `pi-shell`,
`flume`, `async-trait`, `pi-walker`, `pi-ast`, `regex`) и уже подключённые Android-библиотеки Compose/Lifecycle/Coroutines/Serialization.
ID генерируются из времени/pid/атомарного счётчика (без `ulid`/`rand`).

## 2. Изменения существующих файлов (исчерпывающий список)

1. `Cargo.toml`: добавить в `members` пути `crates/aragent-engine`, `crates/aragent-android`.
   Остальные члены оставить как есть.
2. `Cargo.lock`: обновить записи новых пакетов и их workspace-зависимостей (`pi-shell`,
   `flume`); новых версий внешних зависимостей не добавлять.
3. `crates/aragent-android/Cargo.toml`: подключить workspace-крейты `pi-shell`, `flume`,
   `rustls`, `webpki-roots` для переиспользованных адаптеров.
4. `android/settings.gradle.kts`: добавить `include(":agent-app")`, `include(":core:chat-ui")`
   и `include(":core:router-ui")`. Существующие include не менять.
5. `android/feature/chat/**`, `android/feature/router/**` и
   `android/app/src/main/kotlin/dev/aragent/app/AppNavHost.kt`: перевести импорты вынесенных в
   `:core:chat-ui`/`:core:router-ui` моделей/композаблов/строк на общие модули; поведение
   старого чата и legacy `RouterViewModel` не менять. `feature/chat/build.gradle.kts` подключает
   `:core:chat-ui`, а `feature/router/build.gradle.kts` — `:core:router-ui` как `api` (общие
   типы входят в публичный API feature).
6. `.github/workflows/agent-ci.yml`: сборка `aragent-android`, upload
   `libaragent_android.so` и отдельная джоба `agent-apk` (см. §10). Legacy-воркфлоу
   `android-apk.yml` с 2026-12-26 также содержит `agent-apk` (сборка
   `:agent-app:assembleRelease`); legacy-модули в нём gated `-PincludeLegacy=true`.
7. Документация: эта страница, архитектурный документ, C4-карта и запись в worklog; код старых
   агентных крейтов/модулей не редактируется, кроме перехода UI-импортов.

Никаких удалений и перемещений файлов старого runtime нет; добавляются новые файлы/модули.
`git status` для старой части должен показывать только перечисленные строки.

## 3. Rust-часть: файлы и ответственность

### 3.1 `crates/aragent-engine/` (L0–L2, без I/O и Android)

```text
crates/aragent-engine/Cargo.toml        serde, serde_json, thiserror, tokio (mpsc/select only), async-trait
src/lib.rs                          публичные модули; реэкспорт ключевых типов
src/domain.rs                       SessionId/EventId/TurnId, Message, ToolCall, ToolResult,
                                    TurnStatus, ErrorCode, TurnError
src/ports.rs                        async traits: SessionLog, SessionWriter, Workspace,
                                    Shell, ModelGateway, Approval, Policy, EventSink
src/policy.rs                       default policy: YOLO — все 14 tools Allow; Ask/Deny
                                    только через явный PolicyConfig; deny>ask>allow; approval request типизирован
src/protocol.rs                     WireCommand/WireResponse/WireEvent + JSON-схема v=1
src/engine.rs                       SessionActor + AppHost: один активный actor, команды,
                                    отмена, approval routing, recovery-проекция; turn-loop,
                                    compaction, context build, todo, diff, args — отдельными модулями
                                    (turn_loop.rs, compaction.rs, context_build.rs, todo.rs, diff.rs, args.rs, tools/)
тесты: inline в модулях (отдельного tests/ нет): fake ports, порядок событий, cancel,
                                    policy, prompt_id, max_steps, interrupted tool, switch/delete
```

Правила внутри крейта:

- `domain.rs`, `policy.rs`, `ports.rs` не импортируют `tokio`/`serde_json::to_value`-детали
  хоста и не знают путь/HTTP/Android.
- `engine.rs` допускает `tokio` только для `mpsc`/`select!` и `async` orchestration, но
  работает только через порты; адаптеры в тестах — in-memory.
- `protocol.rs` содержит только типы/сериализацию; сам транспорт (JNI callback или NDJSON CLI
  для тестов) задаётся снаружи.

### 3.2 `crates/aragent-android/` (L3/L4)

```text
crates/aragent-android/Cargo.toml    aragent-engine, pi-shell, flume, tokio, reqwest, rustls,
                                    webpki-roots, futures, serde, serde_json, libc,
                                    thiserror, jni (cfg android), async-trait, pi-walker, pi-ast, regex
src/lib.rs                          модули; pub use bridge::Bridge
src/store.rs                        JsonlSessionStore: list/open_writer/replay/delete,
                                    SessionWriter, flock-lease, fsync, partial-tail recovery
                                    (+ store/journal.rs, store/meta.rs)
src/workspace.rs                    AppPrivateWorkspace: root guard, path normalization,
                                    symlink containment, bounded read/edit, atomic write
                                    helpers adapted from pi-agent
src/shell.rs                        PiShellAdapter: persistent pi_shell::Shell (brush),
                                    workspace cwd, timeout/cancel, bounded tail collector
src/policy.rs                       BashAwarePolicy: ToolPolicy + pi_shell BashPolicy
src/router.rs                       RouterModelGateway: loopback reqwest client, /v1/models,
                                    stream/error mapping, key redaction
src/router/tls.rs                   adapted pi-agent rustls/webpki client helper
src/router/sse.rs                   точка входа SSE (+ sse/framing.rs, sse/accumulator.rs, sse/usage.rs)
src/approval.rs                     ApprovalQueue/oneshot + foreground gate (DeniedUnattended)
src/ask.rs                          AskCoordinator-адаптер (ask tool)
src/file_search.rs / web_search.rs  адаптеры glob/grep/ast и web_search
src/bridge.rs                       pure-Rust host bridge (no JNI): init/send_command/
                                    set_foreground_active/shutdown; protocol dispatch + sink queue
src/jni.rs                          #[cfg(target_os = "android")] JNI methods for
                                    dev.aragent.agent.AgentNative; catch_unwind, redaction
тесты: inline в модулях (отдельного tests/ нет)
```

`crates/aragent-android` **не зависит** от `aragent`, `pi-agent`, `aragent-jni` или
`aragent-jni`/`pi-agent` как крейтов. Разрешено и используется точечное переиспользование:
`pi-shell` — прямая workspace-зависимость для persistent shell; TLS/SSE/atomic-write код из
`pi-agent` скопирован/адаптирован локально с атрибуцией и не тянет остальной `pi-agent`.
`Cargo.toml` для Android содержит `[lib] name = "aragent_android", crate-type = ["cdylib", "rlib"]`,
чтобы CI получал `libaragent_android.so`; для desktop-тестов `rlib` достаточно.

### 3.3 Сессия: writer-lease и actor

`JsonlSessionStore::open_writer(session_id)`:

1. Проверить `SessionId` (только `[A-Za-z0-9._-]`, не `.`/`..`), путь
   `<sessions_dir>/<id>.jsonl`.
2. Открыть/создать файл и sidecar `<id>.jsonl.lock`; взять эксклюзивный `flock` (через `libc`
   на Unix). Второй `open_writer` получает `Conflict`/`SessionBusy` немедленно (без ожидания).
3. Прочитать существующий журнал:
   - заголовок `session.header` проверяется и не перезаписывается;
   - строки после заголовка декодируются в события; проверяется непрерывность `seq`;
   - если в конце нет `\n` или последняя строка невалидна — обрезать только незавершённый хвост
     до последней завершённой строки (не создавать событие из мусора) и `sync_all`;
   - битый заголовок/дыра `seq` в середине — `Corrupt`, открытие не продолжается.
4. Продолжить `seq = last_seq + 1`; writer хранит только `File` + `SessionId` + `next_seq`.
   Writer не клонируется и живёт внутри `SessionActor`, не отдаётся в `SessionLog`/UI/tools.

`SessionActor` — одна `tokio::spawn` задача на активную сессию. Она владеет writer, историей,
`CancellationToken` и принимает `ActorCommand` через `mpsc`. Во время turn она не уходит в
отдельную задачу: turn future poll-ится в `select!` вместе с очередью команд, поэтому:

- `turn.cancel` сразу отменяет HTTP-поток/процесс и доводит terminal-события;
- `session.open`/`session.delete`/`shutdown` сначала отменяют turn, ждут его завершения,
  закрывают writer (drop + release `flock`) и только потом открывают/удаляют следующую сессию;
- после ответа на switch/delete старых ссылок на writer нет; фоновых задач, удерживающих lock,
  не создаётся;
- `approval.respond` маршрутизируется в `ApprovalQueue` по `request_id`, даже пока turn ждёт
  approval.

`AppHost` (L2) хранит `Option<SessionActor>` и `JsonlSessionStore`. Команды:

- `session.list` — читает только завершённые `.jsonl` (не `.lock`/`.tmp`), парсит заголовок;
  возвращает `SessionSummary` без полной истории;
- `session.create` — генерирует ID, создаёт заголовок, открывает actor;
- `session.open` — закрывает текущий actor (cancel → wait → drop), открывает новый, отдаёт
  снапшот и `recovery`-предупреждение;
- `session.delete` — закрывает actor, если id совпадает, затем удаляет `.jsonl` и lock; если
  файл уже отсутствует, возвращает успех (идемпотентно); если lock занят сторонним writer —
  `Conflict`;
- `turn.prompt` — в idle выполняется сразу; во время активного хода новый prompt
  ставится в FIFO-очередь/steer (не отклоняется): ход подхватывает steer на границе
  шага; очередь видна в UI (`queue.list`/`queue.drop`). Идемпотентность по `prompt_id`
  в пределах истории сессии: повтор с тем же текстом возвращает существующий `turn_id`
  (в том числе пока turn ещё выполняется), другой текст — `Conflict`;
  зарегистрированный prompt восстанавливается из журнала.
- `session.open` возвращает `session`, `interrupted_calls` (незавершённые `call_id`) и
  `interrupted_turns` (turn без terminal-события); UI показывает их без автоповтора.

### 3.4 Turn и tool-цикл

1. Проверить idle, `prompt_id`, лимиты; записать `user.message`.
2. Собрать историю для модели: system prompt из конфига + durable-сообщения; для
   незавершённых tool_calls из восстановленного журнала добавить **в запрос**, не в журнал,
   синтетические `tool`-сообщения `interrupted before execution; not retried` (иначе
   OpenAI-совместимый провайдер отклонит историю с assistant.tool_calls без tool result).
3. `RouterModelGateway::stream` → дельты `ModelDelta::Text`/`ModelDelta::Reasoning` в transient
   `assistant.delta`/`assistant.reasoning_delta`; накопить текст, reasoning и `tool_calls` по
   `index`; по `[DONE]` записать `assistant.message` с `reasoning` и provider `usage`
   (`input_tokens`/`output_tokens`/`cache_read_tokens`/`cache_write_tokens`, если пришли).
4. Нет tool_calls — `turn.finished { completed }`.
5. Для каждого tool_call по порядку: проверить имя, только известные ключи и типы/лимиты
   аргументов **до** policy/approval; policy; при `ask` запросить approval; выполнить; записать
   `tool.result` (успех или `ok:false` с каноническим кодом); следующая итерация модели.
6. `max_steps` (по умолчанию 50) → `turn.finished { failed, reason: "max_steps" }`; ошибка
   провайдера → `turn.finished { failed, code/message }`; cancel → убить процесс группы,
   записать `Cancelled` для незавершённых tool_call’ов и `turn.finished { cancelled }`.
7. Durable live-события (`assistant.message`, `tool.result`, `turn.finished`) несут `ts` из
   `JournalEvent.ts`; replay-записи `assistant.message` дополнительно сохраняют `reasoning` и
   `usage` в `data` (optional serde-поля, старые журналы читаются без изменений).

Любой сбой до `turn.finished` оставляет открытый turn; при следующем `open` он показывается как
прерванный. Автоматического prompt/continue/retry нет.

## 4. Хранилище, workspace, shell, router — конкретные решения

### 4.1 JSONL и пути

- Каталоги: `<filesDir>/agent/sessions/` и `<filesDir>/agent/workspace/default/`; создаются с
  правами `0700`, файлы — `0600`.
- Формат и durable-виды событий — как в [дизайне](../archive/minimal-agent-router.md#42-jsonl-журнал):
  заголовок + шесть видов (сообщения, завершение хода, результат тула, переименование
  сессии, compaction); `seq` с 1 без разрывов.
- Запись события: одна строка JSON + `\n`; `write_all` + `sync_data` (в v0 допустимо
  `sync_data` на каждое событие; групповой commit — открытый вопрос для оптимизации позже).
- При ошибке append/sync writer откатывает файл к прежнему размеру (`set_len` + `sync_data`);
  если откат не удался, writer помечается poisoned и последующие append возвращают `Internal`.
  Журнал ограничен размером (32 МиБ); превышение — `Conflict`.
- `list` не читает `.db`, старые `sessions.db`/`.jsonl` с `:` в имени не трогает; header
  читается с лимитом 4 KiB, файлы не мутируются.
- Чтение журнала сначала валидирует header/UTF-8/строки на bytes; обрезание неполного
  последнего line (без `\n`) делается только при `open_writer` после успешной валидации
  префикса. Битый header/полная последняя строка → `Corrupt` без изменения файла. Журнал и
  lock создаются сразу с режимом `0600`; `list` — read-only.

### 4.2 Workspace

- `Workspace` принимает только относительный путь; запрещены `..`, абсолютный путь, NUL,
  выход за root после `canonicalize`. Root canonicalize’ится при открытии.
- Для существующего файла `canonicalize` обязан начинаться с canonical root; для нового —
  проверяется canonical родительского каталога и отсутствие symlink-компонентов. Атомарная
  запись не следует финальному symlink: canonical parent проверяется на принадлежность root до
  создания temp/rename; symlink-target отклоняется. (Same-UID shell не является security
  boundary, но прямые symlink-побеги и подмена target закрыты.)
- `read`: bounded-read UTF-8 (`File::open` + лимит 4 MiB, а не metadata-check-then-read),
  опциональные `offset`/`limit` строк; ошибка при превышении лимитов; выбранный диапазон
  собирается в одну строку за один проход без промежуточного `Vec`.
- `write`: temp-файл в том же каталоге (`.<name>.tmp-<nonce>`), запись, `fsync`, `rename`,
  `fsync` каталога; при ошибке temp удаляется. Atomic helpers адаптированы из
  `crates/pi-agent/src/tools/mod.rs` с сохранением exclusive-temp/abort-guard/mode-before-rename.
- `edit`: bounded-read как у `read`, ровно одно вхождение `old`; 0 или >1 — `InvalidRequest` без
  записи; затем атомарная запись как у `write`.

### 4.3 Shell (`bash`)

- `PiShellAdapter` реализует `aragent_engine::Shell` поверх persistent `pi_shell::Shell` (brush) из
  OMP/Aragent: один экземпляр на workspace/сессию, `cd`/exported variables сохраняются между
  вызовами. При инициализации создаются workspace и `.aragent-tmp`.
- `pi_shell` фильтрует ambient environment до platform essentials; host добавляет только
  `HOME=<workspace>` и `TMPDIR=<workspace>/.aragent-tmp`. API-ключи/секреты хоста в shell не
  попадают.
- cwd впервые материализованной сессии пиннится к workspace; адаптер отслеживает успешную
  инициализацию сам (а не полагается на `snapshot_state`), поэтому отмена до выполнения первой
  команды не оставляет последующие команды в default cwd процесса. После clean completion
  persistent `cd`/export сохраняются; после cancel/timeout/session reset следующий вызов снова
  пиннит workspace.
- Timeout по умолчанию 300 с (хост `PiShellAdapter`; аргумент тула может переопределить)
  передаётся в `ShellRunOptions.timeout_ms` и `CancelToken`; отмена из
  `aragent_engine::wait_cancelled` переводится в `AbortToken::Signal`. `result.cancelled`
  → `Cancelled`, `result.timed_out` → `ShellOutput.timed_out`.
- Вывод собирается через bounded `flume` канал в `BoundedText` (адаптирован из
  `pi-agent/src/tools/mod.rs`): хранится tail до `max_output_bytes` (256 KiB) с явным маркером
  усечения; collector дренирует все чанки, память не растёт. Chunk-deque (8 KiB чанки,
  offset-дренирование) сохраняет точный tail и UTF-8 границы без O(cap) сдвига строки на каждом
  чанке. `exit_code != 0` → `ok:false` (`CommandFailed`) с собранным выводом, не внутренняя
  ошибка.

### 4.4 RouterModelGateway

- URL только loopback (`127.0.0.0/8`, `::1`, `localhost`), и для `http`, и для `https`; без
  credentials/query/fragment; путь `/v1/chat/completions`; redirects отключены, proxy environment
  не используется, HTTP/1.1 rustls-клиент собран через helper, адаптированный из
  `pi-agent/src/tls.rs` (ring provider + webpki-roots).
- Запрос: `model` из конфига, `messages` (system prompt + durable history), `tools` (OpenAI
  function schema для 14 tools: read, write, edit, apply_patch, bash, glob, grep, ast_grep,
  todo, think, web_search, ask, ast_edit, eval), `tool_choice: "auto"`, `stream: true`,
  `stream_options: {"include_usage": true}`; заголовок `Authorization: Bearer <key>`.
  Транслятор `stream_options` просит роутер прислать финальный usage chunk; ответ без него
  остаётся валидным (метрики показываются как `—`).
- Таймауты: connect/response headers 10/30 с, idle-ожидание SSE-чанка 60 с, список моделей 30 с;
  таймаут маппится в `Timeout`. Отмена проверяется до/во время ожидания заголовков, каждого
  чанка и записи дельт.
- Ответ роутера обрабатывается по `Content-Type`: `application/json` читается ограниченно и
  разбирается как non-stream completion (включая ошибки и tool calls, если роутер проигнорировал
  `stream: true`), `text/event-stream` идёт через SSE parser; при неизвестном типе первый
  значимый байт определяет JSON (`{`/`[`) или SSE, не теряя prefix и не нарушая лимиты/отмену.
- SSE-парсер и аккумулятор адаптированы из `crates/pi-agent/src/provider.rs`
  (`parse_sse_line`, `sse_stream`, `StreamAssembler` → локальный `StreamAccumulator` в
  `router/sse.rs`): `data:`-поля, `choices[].delta.content`/`reasoning`/`reasoning_content`/
  `refusal`/`tool_calls` (string, null и text-parts content; отсутствующий `index` определяется
  по id/позиции/слоту; повторные/разрезанные id и name склеиваются без дублей; interleaved
  indexes не смешиваются), `usage` (включая `prompt_tokens`/`completion_tokens` и
  detailed/cache read/write поля; `ModelUsage` хранит только присутствующие счётчики),
  `finish_reason`, `[DONE]` и синтетический terminal chunk при EOF после `finish_reason`.
  Non-stream JSON completion разбирает те же поля `message.content`/`reasoning`/`refusal`/
  `tool_calls` и `usage`, а также errors/tool calls, если роутер проигнорировал `stream: true`.
  Битые/неизвестные строки, non-object frame, дубли id tool call, невалидные JSON/не-object
  аргументы → `Protocol`. Терминальный `finish_reason=stop`/`end` без текста/tool calls не
  ошибка (как в pi-agent `StreamAssembler`): reasoning-only и полностью пустой stop дают
  успешный `ModelResponse` с сохранением reasoning/usage; пустой поток без benign stop,
  refusal, error и `length`/`max_tokens` по-прежнему диагностируются как ошибка. Полностью
  пустой stop engine завершает Completed без assistant-сообщения, reasoning-only stop пишет
  assistant с reasoning, а `sanitize_history` выбрасывает пустые assistant без tool calls из
  следующего запроса, поэтому дальнейшие сообщения не блокируются. Non-stream JSON-ошибки получают
  ограниченный body snippet, который редактируется до обрезки. Лимиты: строка/накопление/тело
  ответа 4 MiB, длина provider error ограничивается после redaction. Framing читает полные
  строки индексами из буфера и дренирует префикс один раз за chunk; delta-content передаётся
  owned-строкой без лишней копии.
- `/v1/models`: только `GET /v1/models`; тело ограничено 4 МиБ; backend дедуплицирует ID
  по id (последний выигрывает); UI сортирует естественным порядком и берёт первый
  отсортированным как default (пустые ID не считаются валидной моделью в UI).
- Ошибки: 401/403 → `AuthRejected`; 404 → `NotFound`; 409 → `Conflict`; 408/504/таймаут →
  `Unavailable`/`Network`. Router-level retry/fallback нет; engine повторяет стрим
  ограниченно (default 2, exponential backoff; в журнал пишется только финальный провал).
  Для non-2xx тело читается ограниченно (16 KiB, deadline 2 с, отмена), редактируется ключ и
  control-символы, обрезается до 500 символов и попадает в `ApiError.details`; при ошибке
  чтения остаётся базовый HTTP-статус.
- Ключ редактируется во всех сообщениях/деталях ошибок **до** обрезки до 500 символов, чтобы
  фрагмент ключа на границе обрезки не утёк в журнал/UI. `Debug` для `RouterConfig` печатает
  `api_key: "<redacted>"`.

### 4.5 Policy/approval

- Трейт `Policy` возвращает `Allow | Ask | Deny`; порядок `deny > ask > allow`.
- default (с 2026-12-22, выбор пользователя): **yolo** — все инструменты `Allow` без
  подтверждения (supersedes прежний `read=Allow`, `write/edit/bash=Ask` от 2026-12-21);
  явный `PolicyConfig` с `Ask`/`Deny` по-прежнему поддерживается. `Ask` без активного UI
  или после фона → немедленный отказ (`Denied`/fail-closed), если `Ask` вообще возникнет.
- `BashAwarePolicy` оборачивает `ToolPolicy` и `pi_shell::policy::BashPolicy`: built-in
  destructive-правила (`Forbidden`) всегда дают `Deny` и не перебиваются yolo; tier
  `Prompt` следует матрице (при дефолтном `Allow` пропускается, при явном `Ask` спрашивает);
  пустые/битые аргументы `bash` → `Deny`.
- `ApprovalQueue` хранит `request_id → oneshot`; `approval.respond` одноразовый; неизвестный/
  устаревший id → `NotFound`; ошибка не превращается в успех. `request`, `respond` и переход
  foreground проверяют/меняют состояние под одним mutex: `set_foreground(false)` атомарно
  запрещает новые запросы и завершает все ожидающие отказом; `respond` в фоне не может
  разрешить pending-запрос.

## 5. Протокол host ↔ UI

Строковый JSON без зависимости от транспорта. Команды:

```json
{"v":1,"id":"cmd-1","method":"turn.prompt","params":{"session_id":"...","prompt_id":"...","text":"..."}}
```

Ответ:

```json
{"v":1,"id":"cmd-1","ok":true,"result":{...}}
{"v":1,"id":"cmd-1","ok":false,"error":{"code":"Unavailable","message":"...","details":{...}}}
```

События:

```json
{"v":1,"kind":"event","type":"assistant.delta","session_id":"...","turn_id":"...","text":"..."}
{"v":1,"kind":"event","type":"assistant.reasoning_delta","session_id":"...","turn_id":"...","text":"..."}
{"v":1,"kind":"event","type":"approval.requested","request_id":"...","session_id":"...","call_id":"...","tool":"bash","summary":"...","arguments":{...}}
```

Durable-события (`assistant.message`, `tool.result`, `turn.finished`) дополнительно несут
`seq` и `ts`; `assistant.message` также несёт optional `reasoning` и `usage`
(`input_tokens`/`output_tokens`/`cache_read_tokens`/`cache_write_tokens`). `tool.result` для
успешного `edit` дополнительно несёт optional `edit_context_before`/`edit_context_after`:
до 3 строк вокруг заменённого блока из pre-edit файла; after-context расширяется по следующим
closing-bracket-only строкам (упрощённая лексическая замена OMP TS `findBlockContextLines`:
без tree-sitter enclosing-opener границ и без gap-rows). Transient события
(`assistant.delta`, `assistant.reasoning_delta`, `tool.started`, `approval.requested`) — без
`seq` и `ts`.
Методы — из дизайна плюс реализованные расширения (`session.list/create/open/delete/rename/
fork/rewind`, `turn.prompt/cancel`, `approval.respond`, `ask.respond`, `queue.list/drop`,
`models.list`; ошибки `InvalidRequest`, `NotFound`, `Conflict`, `Cancelled`, `Timeout`,
`Network`, `AuthRejected`, `RateLimited`, `Unavailable`, `Denied`, `Protocol`, `Internal`).

`bridge::Bridge` реализует:

- `init_runtime(config_json, sink) -> String` — `{"ok":true}`/ошибка; создаёт `AppHost`;
- `send_command(raw) -> String` — валидирует JSON, маршрутизирует, отвечает через `sink` или
  возвращает envelope (в JNI-режиме события и ответы уходят в callback sink, как в
  существующем `AragentJni`);
- `set_foreground_active(bool)`;
- `shutdown()` — закрывает actor/ожидает завершения и освобождает writer;
- `get_state`/`get_messages` не нужны: v0 UI получает снапшот в ответе `session.open` и
  продолжает из событий; при переподключении UI делает `session.open`.

## 6. JNI

- Класс Kotlin: `package dev.aragent.agent; internal object AgentNative` с методами
  `initRuntime(sessionsDir, workspaceDir, routerUrl, apiKey): String`,
  `request(raw): String`, `drainEvents(): String`, `setForeground(active)`, `shutdown()`.
- `libaragent_android.so` экспортирует символы `Java_dev_aragent_agent_AgentNative_*`.
- JNI-модуль повторяет проверенный паттерн `crates/aragent-jni`: статический `Mutex<Option<Arc<Bridge>>>`,
  `with_env` + `catch_unwind` на каждом входе, `ThrowRuntimeExAndDefault`, panic не пересекает
  JNI. События актора складываются в std `mpsc` внутри `Bridge`; `drainEvents` отдаёт
  накопленный JSON-массив при периодическом опросе (без обратного вызова в JVM).
- `apiKey` передаётся как аргумент init в `RouterModelGateway` и не логируется; ответы/ошибки
  не содержат ключ. Ключи роутера создаются/хранятся в Android Keystore-обёрнутом
  `RouterCredentials` (`AES/GCM`, `EncryptedSharedPreferences`-совместимый формат).
- `System.loadLibrary("aragent_android")` при первом вызове в процессе `:server`; загрузка только из
  APK/nativeLibraryDir, без извлечения и исполнения библиотек из `filesDir`.

## 7. Android `agent-app`, общие `:core:chat-ui` и `:core:router-ui`

### 7.1 Новый модуль и манифест

- `android/agent-app/build.gradle.kts`: application plugin, namespace `dev.aragent.agent`,
  `applicationId = "dev.aragent.agent"`, `minSdk 26`, `targetSdk 28`, `compileSdk 37` + minor 1,
  `compileOptions` 17, `ndk abiFilters arm64-v8a`, `packaging.jniLibs.useLegacyPackaging = true`.
- Зависимости: Compose BOM, `activity-compose`, `material3`, `lifecycle-viewmodel-compose`,
  `lifecycle-runtime-compose`, `kotlinx-coroutines-android`, `kotlinx-serialization-json`,
  `material-icons-core` (без `material-icons-extended`), `:core:ui` для
  `AragentTheme`/`Tokens`/базовых примитивов, `:core:chat-ui` для общих компонентов чата и
  `:core:router-ui` для management-панели провайдеров. Не подключать `:core:native`,
  `:core:data`, `:feature:*`, `:app`.
- `AndroidManifest.xml`: `allowBackup=false`, `INTERNET` + `POST_NOTIFICATIONS` + `FOREGROUND_SERVICE` +
  `FOREGROUND_SERVICE_SPECIAL_USE` (без storage/legacy permissions), cleartext только для
  `127.0.0.1`/`localhost`, `MainActivity` exported, `AgentService` и `RouterService`
  exported=false; `AgentService` — FGS `specialUse` с property
  `PROPERTY_SPECIAL_USE_FGS_SUBTYPE` (значение `coding_agent`); `RouterService` — `android:process=":router"`.
- `jniLibs/arm64-v8a/` не коммитить бинарники: CI копирует `libaragent_android.so` и `librouter.so`.

### 7.2 Общий UI `android/core/chat-ui` и `android/core/router-ui`

- `android/core/chat-ui` (namespace/package `dev.aragent.core.chatui`) зависит от `:core:ui` и
  Compose, но не от `:core:data`, RPC или ViewModel. Он подключается в `settings.gradle.kts` и
  используется одновременно legacy `feature:chat` и `agent-app`.
- Из `feature:chat` **перенесены** (не дублированы) `ChatMessage`, `ToolRun` (+
  `isBenignSkip()`), `ChatModelOption`, `ChatTimelineItem` (`Message`/`Tool`/`BashResult`),
  `UserMessageBubble`, `AssistantMessageCard`, `ToolExecutionCard`, `ModelPickerSheet`,
  `ChatComposerCore` и необходимые строковые ресурсы. `feature:chat` подключает модуль как
  `api` (общие типы входят в публичный API feature и доступны `:app`); legacy-файлы обновляют
  импорты и не содержат вторых копий этих компонентов.
- `ChatComposerCore` принимает `enabled` (поле ввода/Stop), `sendEnabled` (отправка/IME Send),
  `maxLines = 6` (поле растёт с вводом до лимита и дальше скроллится) и `applyImePadding`
  (по умолчанию `true` для legacy-вызовов; `agent-app` передаёт `false` и применяет
  `imePadding()` один раз к колонке чата, включая нижний `ChatStatusBar`). При отсутствии модели
  ввод остаётся доступным, блокируется только отправка; IME Send и кнопка Stop сохраняются.
  `ModelPickerSheet` сохраняет порядок переданных моделей и фильтрует только по
  пользовательскому поиску; при `onOpenRouter=null` router-кнопки скрыты.
- `ToolExecutionCard` — OMP-стиль без нормализации текста: заголовок только название
  инструмента; акцент заголовка/иконки по смыслу: running — primary, правки
  (write/edit/apply_patch/ast_edit) — success, чтение/поиск — нейтральный onSurfaceVariant,
  failed — error, benign-interrupted — onSurfaceVariant; без иконок-галочек/спиннеров
  и без текстов статуса/времени/`Truncated`;
  для `edit` заголовок `edit:<path> [diff]` (fallback `edit [diff]`, путь также из legacy
  hashline/patch payloads). Секции ввода/вывода динамические до предела: в свёрнутом виде
  каждая занимает высоту контента до равной capped-высоты (56dp; при превышении обеими —
  50/50), в развёрнутом — до 280dp (историческое v0; цель 2026-12-27 — 300dp, см. шапку), разделены только divider без текстовых labels; пустая
  секция не рендерится (нет висячего divider). Результат `ok` у `write`/`edit` не показывается
  (и не копируется) как служебный статус; `Details`, видимых copy-кнопок и структурированных
  Args/Changes/Code/Output подписей нет. Тап по блоку разворачивает полные verbatim секции с
  независимым вертикальным скроллом, long-press открывает меню с раздельным Copy input /
  Copy output. Отображение: `bash` — точная команда, `write` — точный `content`, `edit` — одна
  diff-секция (context-before, `-old`, `+new`, context-after; failed edit дополнительно
  показывает output-секцию с ошибкой), остальные инструменты — сырые args JSON и сырой
  `eval` — только язык в свёрнутом виде. Backend отдаёт 14 tools (read/write/edit/
  apply_patch/bash/glob/grep/ast_grep/todo/think/web_search/ask/ast_edit/eval); рендереры покрывают все
  имена registry, generic-форма — только fallback для неизвестных имён. В завершённом
  turn карточки живут внутри раскрывающегося `TurnDigest` над финальным ответом
  (категории studied/changed/ran/executed-code/other/errors-fixed; running-turn
  сохраняет живые карточки); пути показываются относительно workspace (`LocalWorkspaceRoot`).
  стиле время не рисуется. Ошибки запросов, failed turn и failed tool results пишутся в logcat
  (`AragentAgent`: Log.e для request/turn failed, Log.w для cancelled/interrupted и tool
  failures) без prompt/args/output; live `assistant.message` дополнительно fallback-ится на
  `data.tool_calls` и на создание сообщения при потерянном streaming-id, чтобы пост-tool
  ответы не терялись.
- `ChatMessage`/`ToolRun` получили optional `createdAt` (в конце конструктора, default `null`
  для совместимости), а `ChatTimelineItem` — без изменения sealed-иерархии. `UserMessageBubble`
  и `AssistantMessageCard` при переданных `MessageMenuActions` работают в компактном режиме:
  без заголовка роли, кнопок copy/overflow и per-message footer; карточки одинаково
  full-width на одной стороне и различаются фоном/весом. Для legacy-вызовов с
  `menuActions == null` сохраняются прежние заголовок, `SelectionContainer` и
  `LegacyMessageFooter` с временем/токенами сообщения. (ATT-24, 2026-12-30:
по плану `SelectionContainer` из ленты удаляется волной 2.3 —
выделение только модальным листом; per-message footer удаляется
волной 2.1 — один `ChatTurnFooter` на ход.) Long-press по сообщению открывает
  anchored `DropdownMenu` с **Copy**, **Quote** (optional `onQuote`), **Fork from message** и
  **Roll back to here**; Copy/Quote работают локально, Fork/Roll back — реализованные
  backend-команды (`session.fork`/`session.rewind`; rewind с подтверждением усекает журнал).
  (свёрнут до 64dp / развёрнут до 280dp — историческое v0, цель 300dp; внутренний `verticalScroll`, автоскролл к последнему
  reasoning при стриме) и не рисует пустые tool-call-only assistant сообщения. В `agent-app`
  время и токены вынесены в `ChatTurnFooter`: один footer на turn после завершения активного
  turn (время старта + длительность, агрегированные in/out/cache read/write, `—` при
  отсутствии usage, outcome Completed/Cancelled/Interrupted/Failed); активность определяется
  флагом `state.running` для последнего turn, поэтому оборванный tool не подавляет footer.
  `ChatStatusBar` — **однострачный** бар под composer: статусная иконка, кликабельная
  модель, короткий workspace (fallback — короткий id сессии), текст активности и
  `ctx <N>%` только когда backend отдаёт процент (при неизвестном ctx сегмент скрыт,
  без `ctx —`). Composer caption с моделью убран — модель больше не дублируется внизу
  экрана. Текстовый статус и агрегированные `in/out` токены в баре заменены на
  иконки/контекст; legacy-параметры `status`/`active`/`tokensIn`/`tokensOut`/`cacheRead`/
  `cacheWrite` сохранены в сигнатуре для совместимости. Публичные сигнатуры общих
  компонентов сохранены для legacy.
- Хром экрана чата в `agent-app`: непрозрачный top bar (кнопка меню; статистика сессии —
  клик по сегменту workspace в статус-баре открывает `SessionInfoSheet` с секцией Usage)
  вместо плавающих FAB и бывшего stats `Popup` (удалён 2026-12-23, см. §14); live-строка хода
  (spinner + Running `<tool>`/Thinking) в конце ленты при `state.running`; кнопка меню
  прячет клавиатуру (`LocalSoftwareKeyboardController.hide()`) перед `onOpenSidebar()`.
  Send остаётся доступен при streaming (очередь steer в VM) рядом с отдельной Stop.
  Отступы приведены к минимальной шкале: гаттеры экрана 8dp,
  внутренности карточек — токены md/sm (унификация spec U, 2026-12-23), секции инструментов 10dp,
  футер turn без горизонтального паддинга (выравнивание по гаттеру); touch targets >=48dp и
  одноразовый `imePadding` колонки сохранены.
- `android/core/router-ui` (namespace/package `dev.aragent.core.routerui`) выносит из
  `feature:router` в общий модуль: `RouterScreen`, `RouterUiState`, `RouterErrorCodes`,
  `OAuthCallbackPort`, `RouterStatusParser`/`RouterStatusSnapshot`, `RouterUrlGuard` и строки
  `router_*`. Модуль не зависит от `:core:data`: логи WebView идут через локальный
  `android.util.Log`, URL guard по умолчанию сохраняет legacy-порт `8199`
  (`RouterUrlGuard.DEFAULT_PORT`), а agent-app явно передаёт `expectedPort = 8299` в state/parser.
  Legacy `feature:router` оставляет у себя `RouterViewModel` поверх `AgentRepository`, обновляет
  импорты на shared типы, а `feature:router` подключает `:core:router-ui` как `api`.
  `RouterScreen` сохраняет loopback guard, HttpOnly-cookie обмен через заголовки
  `Authorization`/`X-Management-Key`, блокировку опасных WebView-настроек и открытие внешних
  OAuth-ссылок в системном браузере; management secret не попадает в JS/DOM/логи.

### 7.2.1 Заимствованные UI-паттерны Antigravity / Hermes / opencode web (2026-12-22)

Пользователь разрешил ориентироваться на UI вышедших агентов и при необходимости уходить в
кастомный интерфейс; заимствуются только interaction/layout-паттерны, без копирования кода,
с адаптацией под Compose/M3 и токены `:core:ui`. Референсы: Antigravity Mobile (docs/blog),
Hermes Android (chat-presentation/Talaria), opencode web (`sst/opencode` `packages/app`,
`packages/ui`).

| Источник | Что заимствуем | Что не заимствуем |
|---|---|---|
| Antigravity Mobile | компактная строка текущей активности/ожидания над composer; inline approval-карточка с аргументами и одной рукой для Allow/Deny; Quote ответа в composer; статусная семантика Needs you → Running → Finished | облачный dashboard/remote control, push, плагины/OAuth, широкоэкранные панели на этом этапе |
| Hermes Android | единый current-activity bar (`Using <tool>`, `Thinking…`, `Waiting for approval`) без спиннера у ошибок/неопределённого исхода; завершение только по `turn.finished`/stop reason; раскрытие reasoning/tools сохраняется при обновлениях | quiet mode с полным скрытием reasoning/tools; сервер-специфичные допущения |
| opencode web | turn как контейнер с per-turn footer (статус, время, длительность, токены); tool row с running-title, компактным subtitle/аргументами, отдельной error-оформленной карточкой и сохранением expand; визуальная идея per-turn summary | правые user-бабблы, hover-only действия, web message-nav и сводка changed files без backend diff-статистики |

Этап 1 (реализовано 2026-12-22, только UI на текущем backend, без новых wire-полей):
**Статус 2026-12-23:** пункт 1 (`ChatActivityBar`) superseded feedback-проходом — компонент удалён, активность показывают live-строка хода в ленте и однострачный статус-бар; пункты 2–5 действуют (см. §7.2).
1. `ChatActivityBar.kt` (`ChatActivity`, `ChatActivityBar`) над composer: выводится из
   `state.running`, `state.cancelling`, активного `ToolRun.running` и streaming-сообщения
   (`text` → `Responding…`, иначе `Thinking…`); при approval заменяется inline-карточкой,
   чтобы не дублировать ожидание. Терминальные ошибки/отмены остаются в timeline
   notice/turn footer без спиннера.
2. `ApprovalCard` в `AgentSheets.kt` вместо модального `ApprovalDialog`: tool/args/copy,
   предупреждение, полноширинные Allow/Deny внизу, блокировка на `approvalSubmitting`;
   карточка ограничена `heightIn(max = 280.dp)` с внутренним скроллом, `summary`/`error`
   обрезаются до 3 строк, args preview — до 96dp. Scoped-разрешения (`Allow for conversation`)
   не показываются до backend-поддержки.
3. `ChatTurnFooter.kt`: к времени/длительности/токенам добавлен `ChatTurnOutcome`
   (`Completed`/`Cancelled`/`Interrupted`/`Failed`), выведенный в `AgentChatScreen` из
   `role=status/cancel` и `assistant.errorMessage/stopReason`; tool failures сами по себе не
   переводят turn в Failed.
4. `ToolExecutionCard` в `ChatToolCards.kt` по OMP TS (`modes/components/tool-execution.ts`,
   `edit/renderer.ts`, `tools/bash.ts`): title-only заголовок, статус только цветом (без
   галочек/статусных иконок), динамические секции до capped-высоты без labels и без служебных
   текстов (`ok` у write/edit скрыт), tap-to-expand и long-press Copy input/Copy output;
   `edit` — diff-секция с backend context (3 строки + closing-bracket-only расширение),
   failed edit показывает ошибку в output-секции.
5. `MessageMenuActions.onQuote` (optional, default `null` для совместимости): пункт **Quote** в
   long-press меню вызывает `AgentChatViewModel.quoteMessage()` и вставляет `> …` цитату
   (cap 2000 символов) в draft composer; range selection в compact-сообщениях не возвращается,
   т.к. `SelectionContainer` перехватывает long-press.
   (ATT-24 волна 2.3 снимает это ограничение по плану: SelectionContainer
   из ленты убирается, long-press ведёт верхний контекстный-bar.)

Backend-гейтированные паттерны (не имитируются фиктивно): todo/steps checklist и scoped
approval требуют событий/полей backend; changed-files summary и per-turn model metadata
требуют diff/model данных; fork/rewind реализованы backend+UI (см. §7.2).

### 7.3 Router-классы

Скопировать из `android/core/native/src/main/kotlin/dev/aragent/core/nativebridge/` в
`android/agent-app/src/main/kotlin/dev/aragent/core/nativebridge/`:

- `RouterJni.kt` — оставить package `dev.aragent.core.nativebridge`, чтобы совпали JNI-символы
  `librouter.so`;
- `RouterService.kt`, `RouterClient.kt`, `RouterIpc.kt`, `NativeLog.kt` — только необходимая
  часть (start/stop/status + Messenger), без упоминаний `AragentJni`/`AgentForegroundService`.

Оригиналы не менять и не удалять. `agent-app` не зависит от `:core:native`, поэтому в новый
APK попадают только эти минимальные классы и `librouter.so`; `libaragent.so` не нужен.

### 7.4 Activity/UI/Service

- `AgentService : Service()` в отдельном процессе `:server` (`android:process=":server"`):
  - FGS `specialUse` (`PROPERTY_SPECIAL_USE_FGS_SUBTYPE=coding_agent`) с
    `startForeground` в `onStartCommand`;
  - `onCreate`/lazy init: `AgentNative.initRuntime(sessionsDir, workspaceDir, routerUrl, apiKey)`
    по вызову `IAgentService.initRuntime`;
  - `IAgentService` (AIDL) методы: `initRuntime`, `request(raw)`, `drainEvents()`,
    `setForeground(active)`, `shutdown()`;
  - ошибки JNI не пересекают binder: сервис возвращает JSON-ошибки/`[]`;
  - `RouterService` — отдельный процесс `:router`; скопированные `RouterClient`/`RouterService`
    поднимают/останавливают `librouter.so` через Messenger.
- `AndroidAgentRuntime` в процессе приложения (`AgentRuntime` seam):
  - поднимает `RouterService`, строит `RouterConfig` (loopback `127.0.0.1:8299`, локальные
    `api-keys` и `remote-management`); ошибка/таймаут старта роутера не блокирует `:server`:
    он инициализируется с известным loopback URL `RouterConfig.defaultBaseUrl()`. До запуска
    роутера `models.list` завершается типизированной ошибкой `Network`/`Timeout`, а `turn.prompt`
    принимается и затем присылает событие `turn.finished` со статусом `failed` и той же
    ошибкой (не синхронным `Unavailable`); Providers остаётся доступен;
  - привязывается к `AgentService` через `IAgentService.Stub.asInterface`, вызывает
    `initRuntime` (idempotent reattach, если `:server` уже инициализирован), затем проксирует
    `request`/`drainEvents`/`setForeground`/`shutdown`;
  - для Providers screen проксирует router lifecycle/status (`routerStatus`/`startRouter`/
    `stopRouter`) и отдаёт management secret только по отдельному вызову
    `managementSecret()`; IPC-вызовы `RouterClient` выполняются на IO вне mutex; секрет не
    логируется и не попадает в UiState; `cleanupLocked()` увеличивает `routerLifecycle`, а
    router-операции проверяют аренду клиента и поколение до/после конфигурации и IPC, поэтому
    поздний вызов не может перепривязать/запустить `RouterService` после `close()`;
    `RouterClient.unbind()` помечает клиент закрытым (односторонне), после чего `bind()` и
    `request()` не выполняют автоматический rebind;
  - при ошибке инициализации отписывается и останавливает роутер.
- `MainActivity`: Compose + `AragentTheme`; `onStart`/`onStop` вызывают
  `setForeground(true/false)` (fail-closed approval); `onDestroy` при `isFinishing` закрывает
  runtime; ViewModel создаётся через `ViewModelProvider` (без лишних Activity-ktx зависимостей).
- `AgentChatViewModel` (`StateFlow<AgentChatUiState>`):
  - на старте: `connect()`, `models.list` (backend дедуплицирует ID по id; UI сортирует
    естественным порядком, выбранная по умолчанию — первая отсортированная; выбор модели —
    через `ModelPickerSheet`, без free-text поля и hardcoded chips), `session.create`, затем цикл `drainEvents` с адаптивной задержкой:
    120 мс в foreground при активном turn/approval/Providers/`sessionBusy`, 400 мс в idle,
    1000 мс в background (опрос не отменяется, входящие события не теряются; `pollWake`
    просыпает цикл при возврате foreground); события парсятся из JSON на `Dispatchers.IO`,
    а последовательные `assistant.delta` в одном drain-батче склеиваются в одну вставку без
    O(N) `map` по всему timeline;
  - `assistant.delta` принимается только при активном принятом `turn.started` для текущей
    сессии; при open/create/delete/disconnect/reset transient-сообщение и `activeTurnStarted`
    сбрасываются. Для replay `session.open` вычисляется max `seq` и watermark текущей сессии:
    live durable-события (`assistant.message`/`tool.result`/`turn.finished`) с `seq <=
    watermark` игнорируются, принятые обновляют watermark и `sessionInfo.lastSeq`
    (TTSR carve-out: journal watermark включает `ttsr_injection`, но live
    seq этого события не продвигает клиентский replay watermark —
    `ProtocolEventDecoder.kt:86-91`, как `SessionRenamed`);
  - `sessionInfo` (`UiSessionInfo`) хранит `workspace`, `createdAt`, `lastSeq` и счётчики
    `interruptedCalls`/`interruptedTurns` из snapshot при open/create; `UiSession` из
    `session.list` содержит `workspace`, а также опциональные `title`, `lastActivityAt`
    (`last_activity_at`/`updated_at`), `fileSizeBytes` (`file_size_bytes`/`size_bytes`) и
    `model` — при отсутствии полей UI показывает fallback (имя папки/короткий id, created time,
    `—`, текущая модель для активной сессии). `cancelling` взводится сразу при `cancelTurn`
    (повторный cancel во время отмены и без активного turn игнорируется), сбрасывается при
    ошибке `turn.cancel`, `turn.finished`, disconnect/reset/open/create/delete и новом prompt;
    pending approval при запросе отмены не скрывается, пока backend не завершит turn;
  - лента хранится как общий `List<ChatTimelineItem>` из `:core:chat-ui` (не локальный
    дубликат); `tool.started`/`tool.result` заполняют `ToolRun.args`/`argsSummary` из
    `assistant.message.tool_calls` и сохраняют их между live-событием и replay;
    `ToolRun.truncated` и `editContextBefore`/`editContextAfter` переносятся из
    `tool.result`, `UiApproval.args` заполняется аргументами соответствующего call из
    `knownToolCalls` для inline approval-карточки;
  - действия: `newSession`, `openSession`, `deleteSession`, `renameSession`, `reconnect`,
    `sendMessage`, `cancelTurn`, `respondApproval`, `quoteMessage`, `setForeground`, `disconnect`,
    `refreshModels`, `openProviders`/`closeProviders`; после create/open/delete список сессий
    перечитывается через `session.list`; `session.open` восстанавливает историю из
    durable-событий и показывает прерванные tool calls; при удалении текущей сессии создаётся
    новая; `NotFound` при open/delete освежает список; `renameSession` отправляет durable
    backend-команду `session.rename` (live-событие `session.renamed`, журнал) — локального
    in-memory override больше нет.
  - Providers flow: `router: RouterUiState` с `expectedPort = RouterConfig.DEFAULT_PORT`
    (8299) и `providerOpen`; `refreshRouterStatus`/`startRouter`/`stopRouter`/`dismissRouterError`
    повторяют legacy-семантику (`RouterStatusParser`, poll до 30×500 мс, коды
    `RouterErrorCodes`), `providerManagementSecret()` отдаёт секрет в метод экрана без
    сохранения в state/логах; secret prefetch-ится на `Dispatchers.IO` после connect и
    кешируется в памяти, чтобы composition не обращался к Keystore синхронно; `closeProviders`
    отменяет poll/refresh, но не router; при
    `onCleared`/`disconnect` оба job отменяются. Refresh идёт отдельным job с токеном и
    `routerGeneration`: start/stop/open/close увеличивают поколение и отменяют refresh, поэтому
    устаревший ответ не перезапишет `busy`/running; ошибка refresh не меняет `busy`. Успех
    `stopRouter` — только код `0`; ненулевой результат (`-1`: timeout/ошибка shutdown) даёт
    `STOP_FAILED` без очистки ошибки статусом;
  - события: `assistant.delta` потоково дописывает transient-сообщение; новый
    `assistant.reasoning_delta` наполняет `ChatMessage.thinking` (перед reasoning буферизованный
    text-flush сохраняет порядок); `assistant.message` фиксирует финальный текст/reasoning,
    заменяет streaming-сообщение и переносит `usage` (`tokensIn`/`tokensOut`/`cacheRead`/
    `cacheWrite`) и `ts`; `tool.started`/`tool.result` обновляют карточку по `call_id` и
    `ts`; `approval.requested` показывает inline approval-карточку Allow/Deny над composer;
    `turn.finished` закрывает turn, показывает ошибку/отмену; replay `session.open` читает
    `ts`/reasoning/usage из durable событий и синтетически помечает interrupted calls/turns;
  - при `connecting` показывается spinner; ошибки — в error banner с Dismiss; при потере
    соединения persistent Retry-экран не исчезает после Dismiss ошибки; автоскролл срабатывает
    на новое сообщение, footer turn и смену сессии; composer ограничен `maxLines`, отправляет по
    IME Send, остаётся доступным для ввода при подключённой сессии без модели и показывает
    `CircularProgressIndicator`/disabled stop, пока `cancelling`; сообщения в compact-режиме
    открывают long-press меню (Copy/Quote/Fork/Roll back), отменённый turn показывается
    нейтральным статусом; сессии и их мутации блокируются на `sessionBusy`/`running`.
- `AgentChatScreen` (экран Material 3, `AgentSheets.kt` — sheet-компоненты и inline
  `ApprovalCard`, `AgentSidebar.kt` — боковое меню) использует `:core:chat-ui`:
  `UserMessageBubble`, `AssistantMessageCard`, `ToolExecutionCard`, `ModelPickerSheet`,
  `ChatComposerCore`, `ChatTurnFooter`, `ChatStatusBar` и `MessageMenuActions` (standalone
  `ChatActivityBar` удалён: активность показывают live-строка хода в ленте и статус-бар).
  Вверху — непрозрачный top bar: кнопка `Menu` открывает `ModalNavigationDrawer`/
  `AgentSidebar` (прячет IME перед открытием); статистика сессии — клик по сегменту
  workspace в статус-баре открывает `SessionInfoSheet` (секция Usage; бывший stats
  `Popup` удалён 2026-12-23, см. §14). В меню перенесено всё содержимое бывшего overflow-меню:
  Sessions, Providers, Cancel turn (во время running); пункты Refresh models, New session
  и Session info из меню удалены. New session и Session info встроены в `SessionsSheet`
  (header), Refresh models остаётся только в `ModelPickerSheet`. Под composer расположен
  **однострачный** `ChatStatusBar`: статусная иконка (`Ready`/`Working`/`Paused`; Paused при
  открытом inline approval), кликабельная модель, короткий workspace (fallback — короткий
  id сессии), текст активности и `ctx <N>%` только при известном проценте (сегмент скрыт,
  пока backend его не отдаёт). Текстовый статус и старые `in/out` токены в баре не выводятся
  (параметры `status`/`active`/`tokensIn`/`tokensOut`/`cacheRead`/`cacheWrite` сохранены для
  совместимости).
  `Timeline` группируется по turn (начало — `user` message); после завершённого
  turn добавляется `ChatTurnFooter` с outcome/временем/длительностью и агрегированными
  токенами, а per-message время/токены не показываются; разделители внутри футера —
  вертикальные `|`, не точки. Live-строка хода в конце ленты при `state.running`
  показывает spinner и `Running <tool>…`/`Thinking…`; над composer — только inline
  `ApprovalCard` с args-copy и Allow/Deny. Long-press сообщения открывает anchored меню
  Copy/Quote/Fork/Roll back, а не модальный диалог; Copy и Quote работают локально,
  Fork/Roll back — реализованные backend-команды. `SessionsSheet` (`ModalBottomSheet`)
  — единый прокручиваемый `LazyColumn` с header (refresh, Session info, New session),
  поиском по id/workspace/title, переключателем **All projects / Current folder** (фильтр по
  workspace текущей сессии клиентский), error/loading/empty/no-match и строками сессий.
  Строка сессии показывает: название (title или имя папки/короткий id), путь workspace,
  `Last activity <время> | Size <размер>`, `Model <модель>`, badge Current. Действия —
  long-press по строке открывает меню **Rename**/**Delete** (пункты 48dp); отдельных
  иконочных кнопок в строке нет. Открытие/удаление идут через существующие
  `session.open`/`session.delete`; переименование — durable backend-команда `session.rename`.
  `SessionInfoSheet` открывается из header `SessionsSheet`, показывает connection/status, id и
  workspace с copy-кнопками, created time, `lastSeq`, interrupted counts и live-счётчики
  транскрипта (user/assistant/tool/failed/truncated) из `state.timeline`; `failedTools` не
  считает benign interrupted/cancelled tools ошибками. Inline `ApprovalCard` показывает
  tool/callId/summary, bounded scrollable monospace-аргументы с copy и предупреждение о
  мутирующих tools; действия блокируются на `approvalSubmitting`. При `providerOpen` экран
  показывает компактный inline Back над `RouterScreen` из `:core:router-ui` с management
  secret в параметре композабла (не в UiState/логах); `Back` вызывает `closeProviders`. Без
  свободного ввода model ID/SAF/pickers и без мёртвых контролов. Отступы чат-экрана приведены
  к единой сетке: внешние поля ленты 12dp, внутренние поля карточек/тулов/composer 12dp по
  горизонтали, вертикальные интервалы 6–8dp; legacy-компоненты сохраняют прежний вид при
  вызове без `menuActions`.
- Общий `ModelPickerSheet` использует уникальный row key (provider/modelId/index), чтобы
  duplicate model IDs от `/v1/models` не ломали LazyColumn; `RouterScreen` WebView пропускает
  только loopback management origin (плюс нужные `data:`/`about:`/`blob:` схемы), блокирует
  прочие http(s) subresources/redirects, а `RouterScreenLog` редактирует query/fragment/
  userinfo, ограничивает длину сообщений и не логирует секреты/cookies/заголовки.
- Ограничения: в `agent-app` `imePadding()` применяется один раз к внешней колонке чата
  (`padding(innerPadding).consumeWindowInsets(innerPadding).imePadding()`), composer получает
  `applyImePadding = false`, поэтому нижний `ChatStatusBar` остаётся над клавиатурой;
  inline `ApprovalCard` ограничена высотой 280dp с внутренним скроллом, чтобы не вытеснять
  composer/status bar при IME; `SessionsSheet` применяет `imePadding()` к собственному
  `LazyColumn`; `LazyColumn` с ключами по id (`session-…` для строк сессий); никаких
  `Context`/путей в UI-модели (кроме фабрики ViewModel) и секретов в логируемых полях;
  `:core:native` и старый `:app`/`:feature:*`/`:core:data` не подключаются к `agent-app`.
  Провайдеры авторизуются через переиспользованную loopback WebView-панель роутера
  (OAuth-ссылки — во внешний браузер); management secret передаётся только в заголовок
  загрузки панели.
- Backend-ограничения v0: fork/rewind реализованы (`session.fork`/`session.rewind`;
  rewind усекает журнал от точки сообщения) — UI вызывает backend-команды, snackbar-заглушек
  нет. `session.list` возвращает `id`/`created_at`/`workspace`/`title`/`last_activity_at`/
  `file_size_bytes`/`model`; отсутствующие опциональные поля UI показывает
  fallback-значениями. `session.rename` — durable-команда (live `session.renamed`);
  переименование не является локальным. `models.list` несёт metadata моделей (context
  window, display name, owner), engine считает ctx% в снапшот/live-события; `ChatStatusBar`
  показывает ctx-сегмент только при известном проценте. Refresh models намеренно оставлен
  только в `ModelPickerSheet` (кнопка refresh в header `SessionsSheet` обновляет только
  список сессий); New session и Session info доступны из header `SessionsSheet`.
  `Refresh models`, `New session`, `Session info` удалены из бокового меню согласно
  дизайну; `Cancel turn` остаётся в меню только при `state.running`.

## 7.5. Стабильность кода и типизированные границы

Перенос кода и новые файлы подчиняются уровням из архитектурного документа
([§2.1](../archive/minimal-agent-router.md#21-уровни-кода-и-стабильность-типов)):

- **A — стабильные контракты:** `crates/aragent-engine/src/{domain,ports,protocol}.rs`,
  `android/core/router-ui` (`RouterUrlGuard`, `RouterStatusParser`, `RouterStatusSnapshot`,
  `RouterErrorCodes`), `AgentRuntime`; публичные модели/сигнатуры `core/chat-ui`.
  `ports::ModelGateway/Shell/Workspace/Policy/Approval` не знают о JNI, деталях транспорта
  или Compose. Wire/JSON декодируется на границе в типы портов/событий; наружу не отдаётся
  неструктурированный JSON, кроме аргументов инструментов.
- **B — переиспользуемые механизмы/адаптеры:** `PiShellAdapter` (`pi-shell`), TLS/SSE-код
  `aragent-android/src/router/{tls,sse}.rs` (источник — `crates/pi-agent`), `AppPrivateWorkspace`,
  `JsonlSessionStore`, `BashPolicy`-адаптер, `core/chat-ui` и `core/router-ui` WebView-оболочка.
  Они реализуют A-порты, не знают о `AgentChatViewModel`/экранах и не содержат продуктовых
  сценариев, кроме подписей переиспользуемых UI-компонентов.
- **C — часто редактируемая логика:** `ToolPolicy`/`PolicyConfig` (матрица разрешений),
  turn loop в `engine.rs`, `AgentChatViewModel`/`AgentChatScreen`, `feature:chat` screen,
  `feature:router/RouterViewModel`, строки конкретного экрана. Зависит от A/B, но не наоборот.
  `AgentChatViewModel` остаётся единственной точкой сборки UI-проекции: он разбирает wire в
  `ChatMessage`/`ToolRun`/`RouterUiState` и отдаёт типизированные колбэки общему UI.

Типизация при переносе обязательна: новые межмодульные функции используют типизированные
`data class`/`sealed`/`enum` и port-типы, а не `String`/`Map` с JSON-содержимым; ошибки —
коды `ErrorCode`/`RouterErrorCodes`; управление состоянием — через колбэки/`StateFlow`, без
передачи Compose/Context в стабильные механизмы. Если часто меняемая часть живёт в одном файле
с механизмом, она выносится в отдельный тип/адаптер, а не примешивается в стабильный код.

## 8. Конфигурация runtime v0

Фактический вызов `initRuntime(sessionsDir, workspaceDir, routerUrl, apiKey)` из Android:

```text
sessionsDir   = <filesDir>/agent/sessions
workspaceDir  = <filesDir>/agent/workspace/default
routerUrl     = http://127.0.0.1:8299  (loopback base URL from RouterService status)
apiKey        = случайный 256-bit ключ, зашифрованный Keystore-ключом (AES/GCM)
```

Rust `Bridge::new(...)` создаёт `JsonlSessionStore`, `AppPrivateWorkspace`,
`PiShellAdapter(300_000 ms, 256 KiB)` поверх `pi_shell::Shell`, `RouterModelGateway` и
`BashAwarePolicy` (`ToolPolicy` + `pi_shell::policy::BashPolicy`) с дефолтами:

- `max_steps = 50`, `stream_retries = 2`, `max_output_bytes = 262144`, `max_text_bytes = 1048576`;
- policy: yolo по умолчанию (все инструменты `Allow`); destructive bash дополнительно
  запрещён `BashPolicy` (`Forbidden`); при фоне `ApprovalQueue` отвечает отказом явному `Ask`;
- список моделей запрашивается только через `models.list` → `GET /v1/models`; backend
  дедуплицирует ID по id, UI сортирует естественным порядком (default — первый
  отсортированный), приложение не хардкодит ID моделей, выбор идёт через общий `ModelPickerSheet`.

`api_key` не логируется и редактируется до обрезки текста ошибок. Временный порт/ключ роутера
создаётся agent-app при первом запуске; если роутер не поднят,
`models.list`/`turn.prompt` возвращают типизированную ошибку `Unavailable`/`Network`.

## 9. Stepping-порядок реализации

Работы разбиты на маленькие коммиты; на каждом шаге можно остановиться и проверить только
затронутый участок:

1. **M0a — каркас workspace:** правка `Cargo.toml`, пустые `aragent-engine`/`aragent-android`
   с `cargo test -p aragent-engine -p aragent-android` (позже наполняются).
2. **M0b — domain/ports/protocol/engine + fake adapters:** unit-тесты поведения actor, policy,
   prompt idempotency, отмены, max_steps, recovery-проекции; `cargo test -p aragent-engine`.
3. **M1 — JSONL store + workspace:** `open_writer` flock/recovery/partial tail, list/create/
   delete/switch, path guard, atomic write/edit; `cargo test -p aragent-android`.
4. **M2 — router + shell + approval:** SSE fixtures, error mapping, tool loop integration,
   persistent `pi-shell` adapter (timeout/output cap), approval fail-closed; `cargo test -p
   aragent-android` + targeted bridge tests. Только после этого — JNI wrapper.
5. **M3 — JNI bridge:** `src/jni.rs` + host bridge tests (без эмулятора), затем сборка
   `aragent-android` под `aarch64-linux-android` в CI; проверить символы и 16 KB ELF.
6. **M4 — Android:** `:agent-app` + копии router-классов + service/activity/ViewModel/UI на
   общих `:core:chat-ui` и `:core:router-ui`; JVM unit tests (ViewModel/reducer/JSON), Compose
   previews; CI `:agent-app:assembleRelease` и `testDebugUnitTest`, а также сборка
   legacy `:app` после перехода на общие UI-модули.
7. **M5 — CI integration:** `agent-apk` job + артефакт APK; smoke на устройстве/эмуляторе:
   list/create/open/delete, prompt, tool, cancel, router down, activity→background при
   approval; зафиксировать результат в worklog.

## 10. CI (отдельная ветка `agent/main`)

Новый контур развивается в ветке `agent/main` с собственным workflow
`.github/workflows/agent-ci.yml`; legacy-джобы остаются в `android-apk.yml` и запускаются на
`feat/android-apk`:

- `agent-engine-tests` (Rust cache + pinned toolchain) запускает
  `cargo nextest run --no-fail-fast --locked -p aragent-engine -p aragent-android`;
- `agent-cli` (matrix `host` + `android-arm64`, не блокирует `agent-apk`) собирает legacy
  CLI `arag` из `crates/aragent` в `--profile ci`: Linux x86_64 и Android arm64 с NDK r27c,
  `llvm-strip`, проверкой ELF и 16 KB alignment; публикует `arag-<target>` с sha256 и
  `COMMIT_SHA.txt` на 14 дней для терминального тестирования;
- `agent-native` параллельно с тестами собирает `libaragent_android.so` (Rust Android target,
  llvm-strip, `check-16kb-elf.sh`) и публикует артефакт `agent-native-lib`; это вынесено из
  `agent-apk`, чтобы холодная сборка native-библиотеки не находилась на критическом пути после
  тестовых джоб;
- `router-android` ставит Go по `router-android/go.mod`, один раз готовит patched CLIProxyAPI
  source и plugin shim (раньше `prepare-cpa.sh` вызывался дважды), проверяет Go-модуль, собирает
  и проверяет 16 KB alignment `librouter.so`, публикует `android-router-lib`;
- `router-android` дополнительно собирает community provider-плагин OpenCode Go
  (`dillonzq/cpa-opencode-go` v0.4.3, MIT; pinned source, `scripts/build-opencode-plugin.sh`,
  `replace` на patched `.cpa-src` v8.1.17, android/arm64 c-shared, 16 KB gate) и встраивает
  `.so` в `librouter.so` через android-only `go:embed` (`opencode_plugin_embed_android.go`;
  host-сборка — nil-stub). Router при каждом старте извлекает плагин в
  `<cfg.Plugins.Dir>/android/arm64/cpa-opencode-go.so` (при дефолтном Dir это
  `<stateDir>/plugins/android/arm64/...`; 0700, atomic), кроме явного
  `ARAGENT_OPENCODE_GO_PLUGIN=0` (тогда instance отключается и `.so` удаляется).
  Безусловное извлечение нужно, чтобы management-панель видела плагин в списке
  (`ListPlugins`) и могла сохранить ключ как у провайдеров: CPA management API
  (`PutPluginConfig`/`PatchPluginConfig`) сам пишет `plugins.configs.cpa-opencode-go`
  в `config.yaml`. Гейт загрузки: явный env `ARAGENT_OPENCODE_GO_PLUGIN` (`1`/`0`) решает
  всё; без него — наличие `OPENCODE_GO_API_KEY` в env процесса router или включённого
  `plugins.configs.cpa-opencode-go` в конфиге; при живом гейте router ставит
  `Plugins.Enabled=true` и форсит instance в `enabled`. При env-ключе без готовой записи
  в конфиг router сам добавляет `plugins.configs.cpa-opencode-go` с
  `api-keys: [{value: "${OPENCODE_GO_API_KEY}"}]` (в том числе в существующий `config.yaml`).
  Лицензии плагина и `dillonzq/apix` v0.4.0 (MIT) лежат в `router-android/plugin-licenses/`
  и попадают в APK-notices через audit-job. App-side инжекция реализована: пользовательский
  ключ хранится в запечатанном `RouterCredentials` (слот `opencode_go_key`, только ввод
  пользователем — без автогенерации), поле ввода — в экране провайдеров; при старте роутера
  ключ передаётся из основного процесса полем `KEY_OPENCODE_KEY` стартового Messenger-вызова
  (хранилище в `:router` не читается — SharedPreferences не когерентны между процессами),
  `RouterService` ставит `Os.setenv("OPENCODE_GO_API_KEY", …)`, пустой ключ — `unsetenv`;
  значение нигде не логируется, применяется со следующего старта роутера.
  Путь через management-панель остаётся фолбэком.
- `android-unit-tests` запускает только новые модули:
  `:agent-app:testDebugUnitTest`, `:core:chat-ui:testDebugUnitTest`,
  `:core:router-ui:testDebugUnitTest`, `:core:ui:testDebugUnitTest`;
- `agent-apk` (`needs: [agent-engine-tests, agent-native, build-native-eval, router-android,
  android-unit-tests]`) скачивает native-артефакты одним шагом (`pattern: "*-lib"`,
  `merge-multiple: true`), копирует их в `android/agent-app/src/main/jniLibs/arm64-v8a/`
  (только `*_python`-суффиксные crypto-копии: наличие `libcrypto_python.so`/`libssl_python.so`
  обязательно — стейджинг падает без них; plain-копии не поставляются), собирает только
  `:agent-app:assembleRelease`; проверяет наличие `libaragent_android.so`, `librouter.so`,
  `libaragent_py.so`, `libaragent_qjs.so`, `libpython3.14.so`, `assets/python314.zip`,
  `classes.dex` и sha256; загружает release APK (`agent-apk`, единственный APK-артефакт) и sha256;
- оптимизации CI (проверены по GitHub/Gradle docs и release notes на 2026-12-21):
  - все actions обновлены на Node 24-совместимые majors (`checkout@v7`, `cache@v6`,
    `setup-java@v6`, `setup-go@v7`, `upload-artifact@v7`, `download-artifact@v8`,
    `setup-gradle@v6`, `setup-ndk@v1.6.0`), убраны Node 20 deprecation-предупреждения;
  - NDK r27c кэшируется через `actions/cache@v6` по пути
    `${{ runner.tool_cache }}/ndk/${{ env.NDK_VERSION }}` до вызова `nttld/setup-ndk@v1.6.0`;
    встроенный `local-cache` действия не используется, потому что открытый дефект действия с
    симлинками NDK при копировании (`setup-ndk#547`); при восстановлении кэша `setup-ndk`
    находит NDK в tool cache без повторной загрузки;
  - Rust/Gradle/Go/SDK кэши разделены между джобами; Gradle использует enhanced cache
    `setup-gradle@v6` с `cache-cleanup: on-success` и записью на push в `agent/main`;
  - артефакты хранятся 7 дней; APK не пережимается повторно (`compression-level: 0`), native
    библиотеки — `compression-level: 1`;
  - checkout выполняет `persist-credentials: false`; workflow concurrency отменяет устаревшие
    запуски;
  - `docs-lint.yml` запускается только при изменениях `docs/**`, `*.md`, `check-docs.py` или
    самого workflow; `agent-ci.yml` пропускает docs-only изменения;
- legacy `rust-host-tests`, `build-android-apk` и `license-audit` в
  `agent-ci.yml` не входят и остаются в `feat/android-apk`; `build-native-eval` входит в
  `agent-ci.yml` как зависимость `agent-apk`.

## 11. Проверки и критерии готовности

```bash
# локально/в CI (только новые пакеты, без всего workspace)
cargo fmt --check -p aragent-engine -p aragent-android   # или rustfmt на новых файлах
cargo test -p aragent-engine
cargo test -p aragent-android
# Android — только в CI/где разрешён Gradle
./gradlew :agent-app:testDebugUnitTest :agent-app:assembleRelease
# документация
python3 .github/scripts/check-docs.py
```

Обязательные тесты v0 (новые, без переписывания старых):

- JSONL: заголовок/seq/дубликаты `prompt_id`, обрыв последней строки, битый заголовок/строка,
  read-only `list`, concurrent `open_writer` → `Conflict`, switch/delete освобождают lock;
- turn: streaming → durable `assistant.message`, tool loop, неизвестный tool → `InvalidRequest`,
  валидация аргументов до policy/approval, `max_steps`, cancel до/во время tool, interrupted
  tool не исполняется повторно;
- policy: allow/ask/deny, `deny > ask > allow`, фон/нет UI → `DeniedUnattended`, одноразовый
  approval, `BashAwarePolicy` + `pi-shell` forbidden commands;
- workspace: `..`/absolute/symlink/path traversal, атомарный `write`, `edit` 0/2 вхождений,
  range-read без лишних аллокаций;
- router: SSE fixture, ошибки 401/429/5xx/таймаут, отсутствие redirect (engine retry стрима
  ограничен — default 2, см. §4.4), redaction ключа
- Android JVM (реализовано): `RouterConfigTest` (loopback/status/config/секрет),
  `RouterUrlGuardTest` и `RouterLogSanitizerTest` (санитизация заголовков, cookies, data/blob);
  reducer по `seq`/watermark, refresh списка после delete и типизированные ошибки UI-состояния
  пока не покрыты отдельными JVM-тестами и не заявляются покрытыми;
- CI/ELF: `libaragent_android.so` 16 KB aligned, `librouter.so` 16 KB aligned, оба в APK.

## 12. Что не делать в рамках минимальной реализации

- Не удалять и не перемещать старые `crates/*`, `android/*`, `router-android/*`.
- Не линковать полные legacy runtime (`pi-agent`, `aragent`, `aragent-jni`, `:core:native`,
  `:app`, `:feature:*`, `:core:data`) в новые крейты/`agent-app`. Точечное переиспользование
  разрешено: `pi-shell` как dependency, локально адаптированные копии TLS/SSE/atomic helpers,
  общий `:core:chat-ui` для UI.
- Не добавлять `material-icons-extended`, свободный WebView вне `:core:router-ui` (панель
  провайдеров), SAF/pickers, notification actions с approval-кнопкой, SQLite-индекс,
  subagents, MCP/LSP/произвольные plugins/hooks, прямые провайдеры, свободный ввод model ID в
  обход router-списка. (Auto-compaction, eval и model catalog реализованы последующими
  пакетами — см. §14; ручной `/compact` по-прежнему отложен.)
- Не менять AI-ключи/модели и не зашивать секреты в ресурсы, журнал, тесты или логи.
- Backend-разрывы с OMP TS (аудит 2026-12-22; закрыто последующими пакетами, см. §14):
  wire-методы сейчас `session.list/create/open/delete/rename/fork/rewind`,
  `turn.prompt/cancel`, `approval.respond`, `ask.respond`, `queue.list/drop`, `models.list`.
  Реализованы: context window в `models.list` + ctx% в снапшоте, per-turn model metadata,
  метаданные `session.list` (title/activity/size/model), durable rename, fork/rewind,
  auto-compaction, tool details/diff-stats. Остаётся отложенным (parked, решения
  пользователя нет): scoped approvals/tier-таксономия (дефолт YOLO, Ask только явным
  конфигом), ручной `/compact`, `/v1/search` в Go-роутере, `followUpMode`, cost price
  table, CAS blob-store вложений, skills wiring, UI framework switch (Jetpack Compose).

## 13. Решения (согласованы и реализованы)

Решения пользователя (2026-12-21), зафиксированные для реализации:

- [x] Схема изменений: два новых Rust-крейта в существующем workspace + `android/agent-app`
      в существующем Gradle-проекте; старый код не удаляется и не подключается.
- [x] Копирование 5 минимальных router-классов в `agent-app` вместо зависимости от
      `:core:native`.
- [x] `:agent-app` applicationId `dev.aragent.agent`, `allowBackup=false`.
- [x] Политика v0: изначально `read=Allow`, `write/edit/bash=Ask` (2026-12-21); superseded
      2026-12-22 выбором пользователя — YOLO (все 14 tools `Allow`, Ask/Deny только явным
      `PolicyConfig`); при фоне/отсутствии явного `Ask` — немедленный `DeniedUnattended`;
      лимиты `max_steps=50`, `stream_retries=2`, `bash_timeout_ms=300000`,
      `max_output_bytes=262144`.
- [x] Engine в отдельном процессе `:server` через AIDL (`IAgentService`); `:router` — отдельный
      процесс с `librouter.so`.
- [x] Модель не хардкодится и не подменяется приложением: `models.list` запрашивает
      `/v1/models` у локального роутера, backend дедуплицирует ID по id, UI сортирует
      естественным порядком (default — первый отсортированный); UI выбирает модель
      через общий `ModelPickerSheet` (без free-text поля и hardcoded chips).
- [x] Точечное переиспользование: `pi-shell` для persistent shell; адаптированные TLS/SSE/
      atomic-write helpers из `pi-agent` без линковки `pi-agent`; `:core:chat-ui` из
      `feature:chat` и `:core:router-ui` из `feature:router` как общие UI-базы.
- [x] Авторизация провайдеров в agent-app — через переиспользованную loopback
      management-панель роутера (`RouterScreen` из `:core:router-ui` по кнопке Providers),
      management secret из Keystore передаётся только в заголовок загрузки панели, внешние
      OAuth-ссылки открываются в системном браузере.
- [x] Стандартный нейминг нового контура (2026-12-21, вариант A): `crates/aragent-engine`,
      `crates/aragent-android` (`libaragent_android.so`), `:agent-app` /
      `dev.aragent.agent`; legacy-модули не переименовываются.
- [x] Хранилище сессий — JSONL-канон на сессию (вариант A 2026-12-21); SQLite-индекс не
      реализован и не является каноном (journal-only); SQLite-per-session не используется.
- [x] Для v0 принята доверенная same-UID модель shell (вариант A): политика YOLO
      (2026-12-22), явный `Ask` в фоне fail-closed; sandbox/broker — следующий слой.
- [x] Workspace v0 — только app-private (`<filesDir>/agent/...`, вариант A); shared-storage
      и SAF-импорт отложены.

Фактическая реализация (2026-12-21): `crates/aragent-engine`, `crates/aragent-android`,
`android/core/chat-ui`, `android/agent-app`; подробности ниже в §6–§8 приведены в соответствие с
кодом.

## 14. Отступления от задуманного и недоделки (2026-12-22)

Зафиксировано по пакетам Context, Models и UI-правок; раздел — источник правды о расхождениях
с референсной спецификацией, а не описание идеала.

### Бюджет шагов и роутер

- `max_steps` по умолчанию поднят с 8 до 50 по прямому указанию пользователя. Автопродолжение
  после исчерпания бюджета **не** реализовано: ход завершается ошибкой `max_steps`, как раньше.
- Причина падения процесса роутера под нагрузкой **не установлена** (нет дампа/лога с устройства).
  Исправлены только долговечность секретов (`RouterCredentials`: единственный экземпляр на процесс,
  синхронный `commit()`) и устаревший кэш management-ключа в панели. Для корня нужен `logcat`.
- Впрыск `OPENCODE_GO_API_KEY` из приложения в процесс роутера реализован (см. выше):
  ключ вводится в экране провайдеров, хранится запечатанным, ставится в env процесса
  `:router` при старте; пустой ключ снимает переменную, явный `ARAGENT_OPENCODE_GO_PLUGIN=0`
  по-прежнему перекрывает всё.

### Context assembly

- Пустой `system_prompt` в конфигурации означает «нет базового блока» (прежняя семантика,
  сохранена ради тестов и хостинга), а не откат на bundled default из референсной схемы.
  В проде конфигурация по умолчанию содержит default-строку, поэтому промпт присутствует.
- `SYSTEM.md` читается только из `<ws>/.omp/SYSTEM.md` и только при пустом config-промпте;
  пользовательские каталоги, `.aragent`-вариант и цепочка legacy не покрыты в первой версии.
- Обход `AGENTS.md` по предкам выше корня рабочей папки и пользовательские `RULES.md`/`AGENTS.md`
  отложены: порт `Workspace` не выходит за корень рабочей папки.
- Не реализованы: `PERSONALITY.md`, импорты `@path`, каталоги навыков и правил, дерево рабочей
  папки, инвентарь инструментов в тексте промпта (схемы инструментов уже идут провайдеру отдельно).
- Лимиты 8 файлов / 16 КиБ на файл / 64 КиБ суммарно — минимальные ограничения этой реализации;
  у TS-эталона байтового лимита на context-файлы нет.
- `sanitize_history` по-прежнему синтезирует tool-result для висячих вызовов; TS вырезает висячие
  вызовы. Сохранено прежнее (провайдер-безопасное) поведение.
- История при сборке не усекается и не компактится: полный клон на каждый шаг. Compaction —
  отдельная секция.
- В блоке рабочей папки и префиксе даты метка — имя рабочей папки (`workspace`), не абсолютный путь: порт его не отдаёт. Дата в префиксе — UTC, локальный часовой пояс не учитывается.
- Файлы контекста перечитываются каждый ход без сессионного кэша.

### Models metadata

- Локальная таблица окон контекста по семействам моделей **не** добавлена: авторитетных чисел
  в референсах нет, выдумывать нельзя. Неизвестное окно — `None`, процент контекста скрыт.
- Патч CPA `0006-models-metadata-passthrough.patch` пропускает `display_name`,
  `context_length`, `max_context_length`, `max_completion_tokens` в обычный ответ `/v1/models`, когда
  реестр их предоставляет (поля условные; внутренние вроде `metadata_model_id`
  по-прежнему срезаются). До патча фильтр `OpenAIModels` срезал все три поля
  и процент контекста в статус-баре мог оставаться скрытым.
- Цена, reasoning и модальности по этому пути недоступны (конвертация CPA их отбрасывает,
  плагин цену исключает) и не имитируются.
- `display_name`/`owned_by` с провода разбираются и показываются в выборе модели: заголовок —
  отображаемое имя (иначе идентификатор), подпись — провайдер, выделение текущей — по
  идентификатору модели либо подписи вызывающего модуля (общий пикер у двух модулей), поиск
  учитывает все три строки.

### Интерфейс

- Экран сессий переделан по скринам OMP: плоские плотные строки без карточек и кнопок действий —
  маркер и метка текущей сессии, заголовок, справа относительный возраст, размер и модель,
  второй строкой путь workspace; открытие — касанием, переименование и удаление — длинным
  нажатием (меню). Маркеры статуса OMP (тег/эмодзи, interrupted, aborted, fork, error) не
  воспроизводятся: таких полей в метаданных сессии бэкенда (`UiSession`) нет, остаются только
  текущая сессия и пустые метаданные как прочерк/пропуск.
- Кнопка статистики сессии: токены суммируются по загруженной ленте; размер и время обновления
  берутся из метаданных списка сессий и могут отсутствовать либо устаревать.
- Строка todo скрывается при отсутствии активных статусов; текст «все задачи выполнены» стал
  фактически недостижимым (оставлен в коде для полноты).
- Визуальной проверки на устройстве не было: только удалённая компиляция и тесты в CI.

### Разделение логики между backend и UI

- Правило (2026-12-22): вся более-менее критичная логика — в backend (движок и шлюз), в UI остаётся
  только представление и лёгкие производные исключительно для отображения. Следствия уже применены:
  сборка контекста и префикс даты/рабочей папки — движок; нормализация usage-токенов — разбор роутера;
  метаданные моделей отдаёт backend (`models.list`). Производные только для показа (процент контекста
  из последнего usage, счётчики статистики сессии) остаются в UI и при расхождении с backend-истиной
  не должны влиять на ход работы. Состояние `todo` из UI вынесено: движок пишет структурированные
  `details` (фазы со статусами) в журнальное событие и живое `tool.result` рядом с текстовым
  содержимым для модели; интерфейс читает фазы из `details` и лишь выбирает текущую задачу и рисует
  глифы (старые журналы без `details` читаются фолбэком по тексту результата).
- Инвентарь дальнейших кандидатов на вынос (аудит 2026-12-22): процент контекста уже считает
  движок (`ContextUsage` в снимке сессии и живом `assistant.message`: токены запроса последнего
  ответа — вход плюс чтение/запись кэша, как `calculatePromptTokens` в OMP TS
  `packages/agent/src/compaction/compaction.ts:256-260`, — к окну модели из общего кэша хоста,
  наполняемого из `models.list` (журнал пишется до вычисления контекста; сетевых вызовов в
  пути записи нет, неизвестное окно — только `used_tokens` без процента); интерфейс только
  показывает готовый процент). Отступление от OMP TS:
  оригинал (`getContextUsage`, `packages/coding-agent/src/session/session-stats.ts:256-264`)
  дополнительно оценивает рост после последнего ответа и pending-контекст в дробном проценте;
  в минимальном стеке нет токенизатора/оценщика, процент целый и считается по последнему ответу.
  Сводки ходов и статистика сессии уже свёрнуты движком в снимок (`turns`/`stats` в
  `SessionSnapshot`, fold в `ports.rs`); панель статистики интерфейса читает поля снимка с
  живыми приращениями от событий.
  Проекция ленты уже свёрнута движком в снимок (`timeline` в `SessionSnapshot`, fold
  `project_timeline` в `ports.rs`: сообщения, инструменты на месте вызова с результатом,
  уведомления о завершении ходов); воспроизведение в UI идёт по проекции снимка (пустые пузыри
  ассистента пропускаются, незавершённые инструменты рендерятся плейсхолдерами interrupted,
  completed без ошибки — без уведомления), старая свёртка по событиям — фолбэк для снимков без `timeline`;
  аргументы запуска инструмента уже едут в живом событии `tool.started` (полные аргументы и
  сводка движка); аргументы запроса подтверждения едут полем провода в событии
  `approval.requested` (сами уровни подтверждений вне объёма работ). Классификация «безобидного пропуска» уже переведена на код ошибки с
  провода (`Cancelled` — пропуск; неизвестный непустой код — жёсткий отказ), подстрочный разбор
  остался только фолбэком при пустом коде. Номер события журнала едет полем `seq` модели
  сообщения интерфейса (воспроизведение и живое событие); форк из сообщения предпочитает его
  боковой карте идентификаторов, которая остаётся фолбэком для уведомлений и оптимистичных
  сообщений. Форматирование, глифы, прокрутка и поиск по уже загруженным спискам остаются в UI.
- Футеры ходов интерфейса присоединяют сводку движка из `snapshot.turns` по `turnId`
  пользовательского сообщения хода (`ChatMessage.turnId` заполняется в воспроизведении —
  проекция снимка и старая свёртка); исход, токены и время берутся из сводки движка
  послойно с локальным фолбэком, живые ходы без сводки снимка остаются локально производными
  до переоткрытия сессии. Маппер проекции для инструментов сохраняет не-объектное значение
  `arguments` строкой (паритет со старым разбором).
- Живой обработчик `assistant.message` не перезаписывает аргументы из `tool.started`
  выводами из `tool_calls` провайдера (регистрация только при пустых известных аргументах);
  живые сообщения ассистента проставляют `turnId` из события.
- Паритет текущей реализации с OMP TS: числа инструментов принимают интегральные float
  с полом; `limit=0` клампится вместо отказа; edit нормализует CRLF/BOM, отклоняет
  no-op правки, ошибка множественного совпадения называет строки; карточка инструмента
  показывает «Output truncated» и якорит превью к хвосту вывода; мёртвый пункт rollback
  убран из меню сообщения (rewind — отдельная секция карты, форк уже есть); форк из
  сообщения разрешён во время хода; состояние todo восстанавливается при переоткрытии
  из журнала (`ToolResultData.name` + fold в `ports.rs`), снимок несёт `last_model`,
  интерфейс применяет его при открытии, если модель ещё в списке; пустые ответы модели
  повторяются до трёх раз вместо тихого завершения хода; разбор usage безусловно
  вычитает кэш-счётчики и знает верхний `cached_tokens`/`cachedContentTokenCount`
  (фикс двойного учёта в проценте контекста); разбор моделей терпит записи без `id`
  и голый массив, знает `max_completion_tokens`, вложенные `limit`/`model_info`,
  клампит выход окном контекста; сборка контекста: fence-aware дедупликация
  непрерывной подстрокой блоков, `.omp/SYSTEM.md` — кастомизация поверх базовой
  подсказки, корневые слоты `CLAUDE.md`/`GEMINI.md`, вводная формулировка следования
  правилам; сбои записи запечатанных кредов логируются (значение из памяти при этом
  не сбрасывается, иначе ключи перегенерировались бы при каждом чтении).
  Список моделей интерфейса сортируется по естественному алфавитно-цифровому порядку
  (`model-2` раньше `model-10`), модель по умолчанию — первая в этом порядке.
- Надёжность цикла хода и полнота статистики: ответы с `finish_reason=length` не
  исполняют частичные вызовы инструментов (синтетические skipped-результаты с
  подсказкой резать payload; битый JSON аргументов при length терпится пустым
  объектом на стороне аккамулятора); транзиентные ошибки провайдера
  (`Network`/`RateLimited`/`Timeout`/`Unavailable`) повторяются до
  `EngineConfig.stream_retries` раз с экспоненциальным backoff от 500 мс строго
  до журналирования; дельты неудачной попытки заменяет финальное сообщение ассистента;
  `finish_reason` ответа модели проброшен до движка. Сводки ходов считают вызовы
  из ассистент-сообщений (оборванные вызовы видны в футере), `SessionStats` несёт
  `tool_calls` и сквозной `reasoning_tokens` (sse → fold `add_usage` → панель
  статистики интерфейса, включая живой инкремент).
  Незавершённый streaming-пузырь без durable-сообщения (провал/отмена/пустой ход
  после попыток) отбрасывается интерфейсом на `turn.finished`, а не застывает на экране.
- Инструменты и видимость восстановления: bash принимает `timeout` в секундах
  (OMP-паритет: кламп 1..=3600, 0 отключает таймаут, отсутствие — хостовый дефолт,
  поднятый с 30 с до 300 с); читающие инструменты (`read`/`glob`/`grep`/`ast_grep`)
  усекаются построчно с бюджетом 50 KiB / 3000 строк и нотисом со счётчиками вместо
  разреза посреди строки (bash сохраняет хвостовую семантику хостового адаптера);
  при открытии сессии с прерванными вызовами или ходами лента показывает
  сворачиваемый баннер со счётчиками (раньше было видно только в шите информации).
- Очередь follow-up: prompt во время хода принимается движком в сессионную очередь
  (идемпотентность по `prompt_id` работает и для queued с `seq=None`, запись
  появляется в журнале только при дренировании после `turn.finished` в новый ход);
  отдельная отмена хода очередь не сбрасывает, завершение актора/переоткрытие —
  сбрасывает (queued не персистится); интерфейс разрешает отправку во время хода
  без оптимистичного пузыря — движок эмитит живое `user.message` (durable-тип
  с seq и prompt_id), интерфейс дедуплицирует оптимистичный пузырь по prompt_id
  и регистрирует seq для форка; отказ queued-запроса не трогает running-ход
  (восстанавливает черновик и откатывает инкремент статистики).
- Инструменты, пачка 20: think возвращает `details: {"recorded": true}`
  (OMP `think.ts`); bash-результат дополняется нотисами в контенте —
  `(no output)`, `Command timed out`, `[Exit code: N]`/`unknown` (OMP `bash.ts`),
  семантика ok/error прежняя; валидация todo отклоняет пустые имена фаз
  и пустые `items` (OMP `atLeastLength(1)`); glob/grep/ast_grep принимают
  списки путей через `;` (`split_path_list` в движке: корни опрашиваются
  по очереди, glob дедуплицирует и режется общим limit, grep/ast_grep
  отбрасывают «No matches found» пустых корней; limit/skip grep/ast_grep
  применяются к каждому корню отдельно); у хост-сканирования
  появились дедлайны — glob 5 с, grep/ast_grep 30 с (OMP `glob.ts`/`grep.ts`),
  превышение отдаёт `ErrorCode::Timeout` вместо вечного скана до отмены.
- Повреждённый журнал: разбор префиксный — валидные события до первой битой
  строки (битый JSON, разрыв seq, не-UTF8, пустая строка), битый заголовок —
  прежняя жёсткая ошибка; открытие такой сессии read-only: снимок строится
  из префикса (`SessionSnapshot.corrupt`/`OpenedSession.corrupt`), актор
  не запускается, писатель отклоняет append с `Corrupt`, байты журнала
  не трогаются (сохранность вместо ремонта); интерфейс показывает баннер
  и блокирует отправку (кнопка композера disabled). Fork из повреждённой
  сессии копирует валидный префикс.
- Rename во время хода: движок ставит заголовок в очередь актора
  (`pending_rename`, последний выигрывает), отвечает сразу и журнально
  применяет на вершине цикла после хода (ошибка append возвращает заголовок
  в очередь); интерфейс разрешает rename при running и обновляет заголовок
  списка по живому `session.renamed`. Отмена хода очередь не сбрасывает,
  завершение актора — сбрасывает.
- Knob `gitignore` у glob/grep (OMP `glob.ts`/`grep.ts`): необязательный
  boolean, по умолчанию true; проброшен через порт `FileSearch`
  (`GrepRequest.gitignore`, параметр `list_files`) в хост-walker;
  `gitignore: false` находит игнорируемые файлы (`.env` и подобные).
  ast_grep остаётся с gitignore=true (его внутренний `list_files`).
- Дубли моделей в списке провайдера дедуплицируются по id (последнее
  вхождение выигрывает — как кэш окон движка при вставке по порядку списка);
  пустые id для совместимости сохраняются. Knob `gitignore` покрыт
  хост-тестом: игнорируемый файл виден только при `gitignore: false`.
- Бюджет grep по файлам: многофайловый поиск обрезает выдачу до 20 строк
  на файл (OMP `grep.ts`), чтобы один горячий файл не съедал общий лимит;
  в вывод добавляется подсказка про сужение запроса или пагинацию через
  `skip`. Однофайловый поиск бюджету не подчиняется (только общий лимит).
- Текст ошибки провайдера в карточке сообщения капится до 8 непустых строк
  с разворотом по тапу (OMP `MAX_TRANSCRIPT_ERROR_LINES`); todo-бар показывает
  `blocked` раньше `pending`; fork без известного seq завершается неудачей
  вместо молчаливого копирования всего журнала.
- Карточки инструментов: цель (путь/паттерн) рядом с именем в шапке
  (`read:<path>`, `grep:<pattern> in <path>` и т.п.), входная секция
  аргументов модели больше не рендерится (осталась только в копии по
  long-press); превью — одна секция результата, todo-вызов структурирован
  по фазам из `details`; вложенный скролл превью и thinking поглощает
  остаток жеста (`blockParentScrollConnection`), экран больше не уезжает
  в конце внутренней прокрутки; свёрнутый thinking без минимальной
  высоты 48dp; todo-окно группирует задачи по фазам с заголовками
  `фаза done/total`.
- Аргументы инструментов рендерятся как в OMP: свёрнуто — одна строка
  `└─ key=value, …` под шапкой, развёрнуто — секция `Args` читаемыми
  строками (bash/write/think — дословная полезная нагрузка); diff-edit
  и todo своих тел не дублируют. Reasoning в форме массива частей
  склеивается как content-части, а не выбрасывается (иначе слова вокруг
  потерянного куска слипаются). Кэш-токены: нормализация в точности как
  TS `calculateOpenAIUsageAccounting` и legacy `normalize_usage`
  (input = prompt − cacheRead − cacheWrite, DeepSeek-стиль только hit),
  двойного счёта в парсе/фолде/живой статистике не найдено; панель
  показывает кумулятив по сессии, процент контекста — последний ответ.
  Nested-scroll получает остаток жеста, только когда превью реально
  прокручивается; упавший todo показывает свою ошибку первой строкой.
- Текстовая схема ленты: карточки инструментов и пузырь пользователя
  без рамок/фонов — шапка строкой, тело с отступом 18dp;
  сообщения раскрываемые —
  assistant по markdown-блокам (лимит 3), user по строкам (лимит 4),
  переключатель «Show more/less» с ролью кнопки; футер хода — полная
  дата-время `yyyy-MM-dd HH:mm:ss`, prompt = input+cacheWrite, кэш
  только при >0, добавлена скорость `⚡ X.X/s`.
- Фаза чата в интерфейсе типизирована (`UiPhase` вместо свободной строки статуса движка);
  строковый статус остаётся только у управляющей плоскости роутера (`RouterUiState`).
- Выравнивание по скриншотам OMP: имя инструмента — отдельной строкой
  (`Read`, `Edit [diff]`), цель (путь/паттерн/команда bash) — следующей
  строкой с отступом; все переключатели раскрытия — иконками
  (`ExpandMore/ExpandLess` с contentDescription), тексты остались только
  в статусных местах; todo-фазы с римскими номерами и ветвями `├─/└─`,
  развёрнута только первая незавершённая фаза; футер хода одной строкой
  `дата ↘ in ↷ out 💾 cache ⏱ dur ⚡ rate/s` без делителя, исход — только
  при не-Completed. Группировка grep по файлам и слияние одноимённых
  вызовов подряд — в следующей пачке по тем же скриншотам.
- Вывод grep деревом по файлам и слияние одноимённых вызовов: строки вида
  `path:line: текст` (контекст — `path:line-`) группируются по файлу,
  заголовки файлов с `├─/└─`, совпадения с отступом `│  `, трейлеры хоста
  (`[...]` caps/skipped) — дословно после групп; разбора нет — сырой вывод
  как раньше (презентационная правка `primaryText` в `ChatToolCards`).
  Подряд идущие вызовы с одним именем в ходу сливаются в
  `TimelineRow.ToolGroup`: карточка `Name (N)`, в свёрнутом виде цели —
  ветвями `├─/└─`, в раскрытом — стопка полных карточек (свои тоглы и меню).
- CPA `/v1/models` metadata pass-through: патч серии `router-android/patches/cpa/0006-*`
  (применяется `prepare-cpa.sh` глобом `patches/cpa/*.patch`) снимает фильтрацию
  `OpenAIModels` для `display_name`/`context_length`/`max_context_length`/`max_completion_tokens` при
  наличии в реестре; Rust-сторона (`parse_models`, `router.rs`) эти поля уже
  разбирала с фолбэками — оживлён только CPA-слой, ничего не вырезано.
- Steer чата: сообщение во время хода поглощается на границе шага в тот же
  ход (`absorb_steers`, журнал `user.message` под running turn_id; VM —
  пузырь по живому событию, restore черновика при отказе отправки).
  Отступления от OMP: нет mid-batch прерывания инструментов; absorb-all
  вместо `one-at-a-time`; steer сохраняет модель бегущего хода. Не
  реализовано: настройки `steeringMode`/`followUpMode`/`interruptMode`.
- Cancel очереди: пользовательский abort (`turn.cancel`) сбрасывает
  pending-очередь (OMP `clearQueue({forInterrupt})`) — queued prompt'ы не
  исполняются follow-up'ами, их `prompt_id` снова пригодны; restore
  черновика при abort-drop в UI не подключён (нет уведомления о дропе).
- Параллельные read-only инструменты: подряд идущие `read/glob/grep/ast_grep`
  (все прошли preflight и Allow) выполняются конкурентно (JoinSet, до 4
  одновременно), `ToolStarted` — в call-order, результаты в журнал — в
  call-order; мутирующие вызовы строго последовательны.
- Аудит backend↔UI по реализованным функциям (OMP TS/omp2): закрыты мелочи —
  fork из corrupt-журнала явной ошибкой `Corrupt` (torn tail corrupt не
  считается), список сессий по last-activity, `op` в error-details todo,
  approval-prompt до 2000 симв., retry не воскрешает stale thinking
  (reasoning копится по попыткам в движке), todo-бар: closed =
  completed+abandoned и blocker из details. Остальное — отдельными срезами:
  `tool.update`, видимая очередь, header-corrupt в списке, метаданные
  моделей в пикере, подмножество контекста, TTFT/стоимость, elapsed
  инструментов, картинки в деталях, streaming-аргументы. Реализованное, но
  не подключённое (pi-agent ToolUpdate/held-steering, legacy ModelInfo/
  PromptAssembly/RPC-статистика, `:app` chat-wiring, approval machinery при
  безусловном YOLO) сохранено как есть и помечено здесь, не вырезано.
- Частичный вывод инструментов (`tool.update`): pi-shell стримит чанки —
  адаптер хоста пробрасывает их в движок (`Shell::exec_with_progress`),
  коалесцирование 100 мс, событие `tool.update` (delta-append, без журнала)
  в VM копит `ToolRun.partialOutput` (кап 32 КиБ), карточка показывает его
  у running-инструментов; финальный `tool.result` авторитарен и чистит
  partial. Реализованное-в-pi-agent `ToolUpdate` подключено, не вырезано.
- Видимая очередь: провод `queue.list`/`queue.drop(prompt_id)` (FIFO,
  drop только не-журналированных, prompt_id снова пригоден), чипы над
  композером с удалением и restore текста в черновик; после abort
  `queue.list` — источник правды, исчезнувшие чипы восстанавливают тексты
  в черновик (OMP `clearQueue` restore). `followUpMode` one-at-a-time не
  сделан: absorb дренирует всё, фолбэк-ход идёт своим turn'ом.
- Header-corrupt сессии не исчезают: `session.list` включает их с
  `corrupt=true` (метаданные — из имени файла и метаданных ФС, журнал
  целиком не читается), бейдж Corrupt в списке, rename запрещён, delete
  работает; открытие — read-only снапшот с баннером при salvageable
  заголовке, иначе ясная ошибка `Corrupt`. Legacy JNI-путь списка флаг не
  отдаёт (помечено, не вырезано).
- Elapsed инструментов: `ToolRun.startedAt/finishedAt`, провод
  `TimelineItem::Tool.finished_at`, заголовок завершённой карточки с
  длительностью (`Read · 1.2s`); replay-старт — ts сообщения с вызовами
  (durability tool.started в журнале нет), live-ticking нет.
- Картинки инструментов: `details.images` хоста (read/MCP, base64
  `{data,mimeType}`) рендерятся миниатюрами в раскрытых карточках
  (bounded decode вне main-потока, ≤512px; битый ввод прячется молча);
  collapsed остаётся текстом. Producer'ы не вырезаны — путь-based формы
  не выдумывались (в хосте их нет).
- Глубина сборки контекста: порт `external_context_files` (user-level
  `RULES.md`/`AGENTS.md` + подъём по предкам `AGENTS.md`/`CLAUDE.md`/
  `GEMINI.md`, far→near, nearest-wins дедуп containment'ом, капы
  tail-priority); date/cwd без гейта на непустой контекст. Skills в
  engine-хосте нет — пробел помечен в коде, legacy skills не подключён
  и не вырезан.
- Метаданные моделей сквозняком: `ModelInfo.reasoning/input/cost`
  (аддитивно, tolerant-парсер роутера: OMP + OpenRouter pricing формы),
  бейджи `◆`/`vision`/`ctx` в пикере только при наличии данных; cost
  несётся, но без бейджа (единицы апстрима неоднозначны). CPA-патч
  `0006` расширен пробросом `reasoning/input/cost/pricing/capabilities`.
- Usage-глубина: TTFT/duration по попыткам в движке, cache-read отдельно
  от cache-write в футере и статистике, `total_tokens`, throughput по
  сумме per-request длительностей (гейт >100мс). Cost/premium_requests
  проброшены провод→UI, но скрыты без источника у провайдера — таблица
  цен не выдумывалась.
- Streaming tool args: SSE-аккумулятор уже резолвил слоты — теперь эмитит
  `ModelDelta::ToolArguments` → эфемерное `tool.arguments_delta` (без
  журнала) → VM-превью аргументов running edit/write до завершения
  (OMP unbalanced-removal stripping); финал авторитарен, превью-строки
  без финала дропаются на `turn.finished`.
- Фикс ревью (P2): `merge_prompt_records` ре-консилит in-turn удаления
  seq-None записей — mid-turn `queue.drop` follow-up'а из прошлого хода
  оставляет prompt_id retryable (раньше оставалась stale-запись).
- Tools срез 2: `web_search` (порт `WebSearchPort`, адаптер — POST
  `{router}/v1/search` с ключом роутера; локальный Go-роутер эндпоинт не
  отдаёт — честный 404 до поддержки гейтом, фолбэков нет), `ask`
  (roundtrip вопрос→VM-карточка→ответ, background→cancelled, без
  выдуманных ответов), `ast_edit` (preview→`write xd://resolve`
  hash-gated по всем файлам — предпроверка всех файлов до первой записи,
  0 записей при любом stale, `StagingStore` cap 4 + generation / `xd://reject`), `eval` (только stateless
  `py` через python3; js/rb/jl отклоняются явно). Неподключённые порты
  хоста остаются unavailable-default и помечены, не вырезаны.
- Attachments: вложения промпта (≤4, ≤2MiB; картинки png/jpeg/webp/gif,
  text-файлы UTF-8) — провод/journal/provider: image_url для
  vision-моделей, placeholder `[Image #N attached]` для text-only
  (молча не срезается), файлы — fenced text; пикер картинок в Android,
  миниатюры в композере/пузырях/replay. Inline base64 в журнале (≤~10.7MiB
  на промпт) — blob-store (CAS как в omp2) осознанно отложен.
  (Superseded 2026-12-25: CAS BlobStore внедрён в batch 3;
  вложения хранятся ссылками на блобы, осиротевшие блобы сбираются GC.)
- Rewind: `session.rewind {seq}` усекает журнал перед целевым user-
  сообщением (running-ход отменяется сначала, abort-drop очереди),
  текст возвращается в черновик; VM — действие в меню сообщения +
  destructive-confirm. Fork не тронут; corrupt-сессии отклоняются.
- Compaction: автосвёртка при ≥85% окна (OMP-резерв 15%): суммаризация
  префикса одним вызовом модели, событие `session.compacted`, хвост и
  prompt-записи сохранены, single-flight, только на границах шагов;
  `tokens_after` — chars/4 оценка, ручного `/compact` нет (v1).
- Показ инструментов (вариант A, решение пользователя): свёрнуто —
  заголовок + ровно одна строка входа с middle-truncation (голова…хвост,
  хвост сохраняет расширение файла), без output-превью и без дублей
  args; раскрыто — wrap по словам без горизонтальной прокрутки и без
  scroll-боксов с обрезкой, вход один раз семантическими полями;
  несколько вызовов — вложенные tree-строки под родителем `Name (N)` в
  обоих состояниях. Ответы агента всегда раскрыты (текст и ошибки —
  без свёртки), thinking остаётся сворачиваемым. Рамки возвращены
  только блокам инструментов/thinking (разные фоновые оттенки,
  минимальные отступы); user-сообщения выровнены вправо. Todo:
  свёрнуто — чистая одна строка без артефактов; раскрыто — полностью
  только редактируемая зона вызова (изменённые пункты и их фазы),
  остальные фазы — глобальные заголовки. Длительность — OMP
  `formatDuration` от ms (`123ms`/`1.5s`/`30m15s`/`2h30m`).
- Diff в `edit`/`ast_edit`: движок генерирует numbered diff
  (`-12|…`/`+13|…`/` 12|…`, контекст 2 строки, форма OMP `edit/diff.ts`)
  в `details.diff` + `firstChangedLine`; UI предпочитает его синтезу из
  args. Форма ast_edit — склеенные per-file блоки.
- `eval`/PATH: pi-shell при заданном `PREFIX` дописывает `$PREFIX/bin`
  в начало PATH оболочки (приложение наследует PATH не из Termux);
  при exit 127 в eval — явная подсказка про установку python в Termux.
  Если python в Termux не установлен, это среда пользователя, не код.
- Ключ OpenCode Go: auto-start роутера при connect передаёт сохранённый
  ключ (раньше шёл пустой default); Go-сторона сравнивает fingerprint
  ключа (хеш, без материала в логах) с запущенным экземпляром и при
  различии перезапускает роутер вместо same-config early-return;
  сохранение ключа при работающем роутере перезапускает его сразу.
  Поле ввода ключа на экране providers убрано по решению пользователя
  (ключ уже сохранён); хранимая credential-логика сохранена.
- Логи роутера: репозиторий читает lumberjack-ротации
  (`main-<timestamp>.log`) и понимает upstream-формат timestamp
  `[2026-12-23 20:14:04]` (секунды, без долей; старый regex требовал
  миллисекунды); строки viewer'а в `:app` раскрываются по тапу.
  В `:agent-app` viewer логов отсутствует — отложен пользователем.
- Отложено (решения пользователя «на потом»): векторизация динамичных
  глифов (эмодзи footer'а и т.п.) — вопрос с вариантами; сборка только
  одного вида APK в CI; viewer логов в agent-app.
- Паритет-аудит поверхностности (2026-12-22, аудиты по областям;
  стабов `unimplemented!/todo!` нет нигде — расхождения семантические).
  Исправлено батч A: очередь `ast_edit` newest-first + retain failed
  при partial (раньше resolve применял устаревшее превью и терял
  остаток; reject на пустой очереди — no-op успех); `write/edit`
  сохраняют права существующего файла, shebang получает +x (раньше
  форсился 0600); grep-контекст без дублей строк и limit считает
  только match-строки; `todo`: пустой `items:[]` на `view` не падает,
  `storage:"session"`; `eval timeout=0` отключает дедлайн (как OMP);
  алиасы `web_search` (`max_tokens` accept-only, `num_search_results`
  → `limit`); `bash cwd` — subshell `(cd -- … && …)`, cwd сессии не
  сдвигается; `read` файлов >4 MiB — оконное чтение строк вместо
  полного reject'а (edit-пути по-прежнему bounded-reject).
  Исправлено батч C: кап журнала 32 MiB → 256 MiB (единая константа
  для append/read/fork; «кирпич» при экстремальных сессиях отложен,
  не устранён — настоящий фикс CAS blob-store, отложен ранее),
  (Superseded 2026-12-25: CAS BlobStore внедрён; кап журнала
  остаётся как защита, основной путь экстремальных сессий — блобы.)
  `MAX_EVENT_LINE_BYTES` 1 MiB → 16 MiB (meta-список больше не
  пропускает большие строки молча в норме), убрана перезапись meta
  на каждый append (heal-on-size-mismatch покрывает список),
  prompt-records: без клона всей мапы каждый ход (take/drain),
  эвикция старейших за пределами 512 (retry эвикнутого prompt_id
  повторно исполняется — осознанный обмен).
- НЕ сделано, батч B (компакция, глубина): вход суммаризатора режется
  по голове на 256 KiB (недавние решения теряются из summary; нужен
  оконный план по OMP `compaction.ts:871-937` + per-result обрезка);
  cut только по user-границе (гигантский ход не компактится —
  нужен assistant-cut из OMP `findCutPoint`); триггер требует usage
  + окно из `models.list` (окно не персистится: после рестарта до
  первого `models.list` компакция молча не срабатывает; нужен
  локальный floor по оценке + overflow-retry); фейлы компакции —
  только `eprintln!`, без retry-бюджета и без видимости в UI; нет
  капа выхода summary (`maxTokens` в `ModelRequest` отсутствует —
  возможен anti-loop тупик); сериализация входа теряет reasoning и
  вложения, user-текст с `</conversation>` может сломать фрейминг.
- НЕ сделано, батч D (форматы/режимы): `read` не умеет
  картинки/PDF/листинги каталогов/селекторы/`file://`-URI (OMP
  `read.ts` умеет; модель не может смотреть скриншоты по пути);
  `edit` без fuzzy fallback и без patch/hashline-режимов; `bash`
  без `pty`/`async`/`env` (явно отклоняются, не молча); grep: строки
  trim'ятся и режутся на 200 символов, `multiline+context` теряет
  контекст, бинарники ищутся lossy-UTF8, капы по файлам вместо
  total-matches как у OMP (2000 файлов с алфавитной обрезкой);
  `glob` с несколькими путями падает целиком при первом отсутствующем;
  смешанные line-endings в `edit` (доминантный CRLF в файле из одного
  CRLF — detect по уму не сделан); тексты `write/edit` кап 1 MiB при
  чтении 4 MiB (асимметрия); `ast_edit` кап 200 файлов/вызов (legacy
  1000) без пометки об обрезке; IO-ошибки хоста схлопнуты в Internal.
- НЕ сделано, прочее по аудиту: `ask` без таймаута вопроса и без
  «Chat about this» (было в legacy — потеряно при переносе); fork по
  wire возможен по любому seq посреди batch'а, rewind — на
  steer-сообщение (UI эти пути не использует); неизвестный kind
  события в журнале (от нового билда) уводит сессию в read-only
  вместо per-event деградации; статистика сессии считает и
  компактированную-away часть (OMP считает post-compaction контекст);
  wire-буфер `bridge.rs` не ограничен при фоновом ходе; `queue.list`
  при мёртвом акторе маскируется под пустую очередь.
- Типографика: динамичные глифы векторизованы в `AragentIcons`
  (footer: `ArrowDownRight`/`ArrowDownCurvedRight`/`FloppyDisk`/
  `Clock`/`Bolt` — футер теперь Row сегментов иконка+значение;
  шевроны thinking/todo — `ExpandLess/ExpandMore`). Исключения
  оставлены текстом осознанно: `✓` внутри сгенерированных
  plain-text блоков todo (векторизация потребовала бы перестройки
  текстовых генераторов) и `◆` бейджа reasoning в пикере моделей
  (склеенная строка бейджей; U+2713/U+25C6 рендерятся стабильно,
  не эмодзи). Статичные иконки и раньше были векторами.
- CI APK: собирается только `:agent-app:assembleRelease` (решение
  пользователя); debug-сборка agent-app и весь job полного `:app`
  удалены из `android-apk.yml`. Юнит-тесты и остальные job'ы без
  изменений.
- Вложенность инструментов OMP TS изучена (2026-12-22): generic
  `session.executeTool` нет — инструменты захватывают `ToolSession`
  с registry и напрямую вызывают `.execute()` внутреннего; loop
  событий вложенных вызовов не эмитит (один внешний ряд, рендер
  внутренним рендерером, результат в `details.xdev.inner`).
  `read` grep/sed не запускает (селекторы строк — по байтам в памяти);
  видимая вложенность — read self-recursion multi-path
  (`displayReadTargets`) и `xd://` dispatch из `write`.
  Решение пользователя: шов вложенности (ToolInvoker + generic
  `xd://`) — позже, в батче D; `read` multi-path части туда же.
- Пакет фиксов глубокого аудита корректности (2026-12-23, 6 аудитов
  областей, P1 не найдено): loop — retry вето после эмиссии дельт,
  empty-stop теперь Failed-терминал (reasoning-only считается пустым),
  учёт usage провальных попыток, steer посреди batch пропускает
  непрошедшие инструменты, завершённый инструмент не перезаписывается
  cancel'ом, dismiss ask прерывает ход, Retry-After уважается,
  `ToolStarted` до валидации; контекст — `Message.reasoning` с
  replay в wire (`reasoning_content`), sanitize вырезает orphan/
  duplicate tool-results и дедуплицирует call-id по всей истории,
  summary обёрнут в `<summary>`-fence, оценка токенов считает
  reasoning и вложения, пустой summary даёт маркер; wire — post-finish
  grace 2.5 c вместо discard по idle-timeout, `[DONE]`-only benign,
  in-band ошибки мапятся в retryable-классы, кап ответа 64 MiB,
  object-аргументы deep-merge, usage из `choices[0]`, SSE-фрейминг
  по событиям (multi-`data:`, ping-frames), кумулятивный reasoning,
  толерантный `parse_models`, кэш image-gate на модель; инструменты —
  `read` offset 1-based и байт-точная выдача (CRLF/финальный newline),
  EOF-сигналы, eval timeout по умолчанию 30 c, OMP-тексты notice
  (`Command exited with code`/`[Command timed out after …]`),
  whitespace-only `edit.old`/`grep.pattern`, кап grep внутри файла,
  glob с `/`-суффиксом каталогов и абсолютными путями без silent
  brace-repair, `web_search.temperature`, ask без капов,
  `ast_edit` recheck хеша per-file перед записью, mode-маска `0o7777`,
  todo с пустой фазой; журнал — torn-хвост восстанавливается и
  пишется дальше, header-salvage возвращает body-события и лечит
  заголовок, rename применяется на shutdown/loop-top, пустые сессии
  сортируются по `created_at`, `corrupt` в списке точен (seq-gap,
  oversize), fsync каталога после create/fork/delete/meta, стриминговый
  разбор без загрузки журнала целиком, fork-boundary fold в
  summaries/timeline, `fork at_seq=0` ошибка; UI/VM — compaction-note
  не считается Failed, черновики per-session, cold-start открывает
  последнюю сессию, rewind-epoch против гонки поллинга, steer не
  дробит футер хода, локальная длительность футера, `restoredDraft`
  без ведущих переводов строк, rewind не затирает новый ввод,
  `sendEnabled` учитывает `sessionBusy`, очистка `pendingPartialArgs`,
  restore-модели вне списка, идемпотентный close, resync при битом
  durable-payload, пустой ask сразу cancelled. Ревью UI: найденный при
  ревью P2 в epoch-гарде (гард не срабатывал после unsuppress) и P3
  закрыты отдельными микро-фиксами с пере-ревью того же ревьюера. Принятые остатки:
  `rewindTargetSessionId`
  один слот (второй rewind по другой сессии до возобновления stale-batch
  перетирает цель; нужен парс-suspend через два полных rewind-цикла) и
  пропуск resync во время живого хода (битый durable-payload теряется до
  ручного reopen — сознательный трейдофф против разрушения живого хода).
  НЕ сделано по-прежнему:
  глубина компакции (батч B), форматы/режимы и шов вложенности
  (батч D), скрытые хвосты аудитов (ask timeout, wire-буфер bridge,
  статистика post-compaction и др. — см. выше).
- Пакет по жалобам пользователя (2026-12-23): diff — `write` при
  перезаписи теперь даёт numbered diff (гейт 4 MiB; создание файла —
  без diff), `edit` при упавшем re-read синтезирует post в памяти
  вместо тихого пропуска, бейдж `[diff]` по факту наличия diff-строк,
  в свёрнутой карточке видны первые строки diff (single 3, grouped 2);
  дедуп по двухсекционной OMP-схеме (ATT-24 волна 1.2 supersedes схему:
  единый ToolContainer, дедуп шапки сохранён) — аргумент объявления в шапке
  (`Name · target`) один раз, expanded = результат + вторичные
  `k: v` только для необъявленных аргументов (per-kind наборы;
  grouped прячет branch-label при раскрытии; think без `------`;
  ask без блока questions; write без sentence-строки; read без
  `[path#tag]`-шапки; terminal-mode без raw-JSON при sole-arg);
  `TodoFloatingBar` — только компактная строка (источник-карточка
  всегда в ленте). Отступы урезаны по инвентаризации (список/markdown
  spacedBy 8→4, bodyMedium 20→18sp, mono tool/diff 16→14sp, code
  padding 12→8, min-height карточек 40→36 / веток и thinking-header
  32→20, футер 0/2). Кэш (B1–B6): context% от pre-fold usage попытки
  (синтетика пропущена и в live, и в reopen-скане), `parse_usage`
  портирован на legacy `normalize_usage`/`firstPositiveNumber`
  (zero-skip, DeepSeek-условия OMP), billed usage стримовых ошибок
  и всех cancel/max_steps выходов доходит до фолдов (typed
  `{"usage"}` в details ошибки), usage компакционного вызова в
  `ContextCompacted.usage` (serde default — старые журналы читаются),
  синтетика не попадает в timeline-проекцию. Eval: standalone APK
  шипит bundled CPython (PIE `libaragent_py.so` + `python314.zip`,
  provisioning в agent-app по образцу легаси `AragentJni`, стейджинг
  в обоих workflow, проброс `PYTHONHOME/PYTHONPATH/LD_LIBRARY_PATH`
  в pi-shell сессии); подсказка Termux заменена нейтральной.
  Принятые остатки ревью: usage упавшего компакционного вызова
  теряется (нет turn-контекста для accounting-строки); reopen-context
  регулярной строки со сложенными попытками считается от суммы
  (pre-fold поле не персистится); job `build-native-eval`
  продублирован в двух workflow (ручная синхронизация скриптов,
  APK ждёт 45-мин сборку CPython); `$ORIGIN`/symlink load-path
  интерпретатора требует on-device проверки (`python3 -c 'import sys'`).
- Пакет декомпозиции/оптимизации (2026-12-23, по проекту
  `decomposition-optimization-plan.md`, архив вне git): фаза 1 — move-only
  извлечения (`todo.rs`/`diff.rs`/`context_build.rs`/`args.rs`,
  `ports/{sanitize,history,folds}.rs`, `ToolPresentation.kt` +
  первые JVM-тесты презентации, `RichContent` split); perf —
  sanitize-once с clean-трекингом на append-сайтах актора,
  оценка токенов без аллокаций (`json_len` walk, base64
  `len*3/4`), компакция без двойной оценки хвоста и с
  инкрементальным капом входной строки; разрезы `store/{journal,
  meta}` и `router/sse/{framing,accumulator,usage}`; VM —
  `DraftStore`/`RewindController`/`AskCoordinator` (PollEngine и
  EventReducer не вынесены: сцепление с `_state`/каналами
  дороже выигрыша — осознанный остаток); фаза 2b — tool-реестр:
  `trait Tool` в ports (по образцу легаси `pi-agent/src/tool.rs`
  и OMP `AgentTool`), все 14 инструментов мигрированы,
  `concurrency` из трейта вместо name-match'ей, generic
  `xd://<tool>` через `ToolInvoker` (глубина ≤8, вложенное в
  `details.nested`/`details.xdev.inner`, policy только на
  depth 0); фаза 3 — `run_turn` 536→78 строк, хелперы в
  `turn_loop.rs`, `maybe_compact_history` → `compaction.rs`.
  Легаси удалялось пакетом S0–S3 и возвращено целиком по слову
  пользователя (revert одним коммитом; git-история сохраняла
  всё в любом случае). Provenance-комментарии на удалённые
  было пути легаси при восстановлении снова валидны.
  Cow-overlay: `ModelRequest.messages` — `Cow<[Message]>` с
  borrow истории актора на шаг (клон только первого
  user-сообщения под date/cwd-препенд, `first_user_override`);
  `consume_attempt` без `&self` ради `Send`-future актора
  (writer `Send`-only).
- Пакет UI-долгов/токенов/стиля (2026-12-23): карточки
  (minHeight 36→20dp, заголовки SemiBold 15sp, mono 13/18,
  `[+N/−M]` вместо слова diff, редуktor группы + `stateSaver`,
  пороговый скролл-гейт thinking 120dp, статус-бар — один
  левый индикатор, токен-строка карточки = футер `↘=in+W`);
  токены (B2 zero-write детект на обоих уровнях, B3 merge
  usage по полям, B5 session total = in+out+R+W, B6a billed
  usage компакции Err/empty через `turn_id` в synthetic ряд,
  B4 legacy `normalize_usage` выровнен с роутером); стиль
  (типографика поднята по шкале темы, токены → CompositionLocal,
  dp-литералы в 11 файлах chat-ui/core-ui/agent 221→69,
  `Formatters` дедуплицирован, `AragentAlpha`; backend: todo
  Result→ApiError, poison-стиль, clippy warn unwrap/expect).
  Конвенции закреплены в `docs/status/patterns.md`. Остатки:
  B1 inclusive-`prompt_tokens` ждёт захвата сырого CPA-фрейма
  с устройства; `log`-фасад и удаление мёртвого `thiserror`
  заблокированы CI `--locked` до первого обновления
  `Cargo.lock`; Err-ветка B6a без теста (empty покрыта).
- Prototype package (2026-12-23): assembled interface from the user
  mockup set implemented in Compose — icon-only card actions
  (Copy→Check 2s feedback, Bash Stop/Copy, error expand), inline turn
  digest (verb aggregation, same-target errors-fixed rule, span
  duration fallback), context-group label (Gathered context ·
  N reads · M searches) with maximal consecutive context-run merging,
  group running progress N/M, grep expanded grouping + highlight +
  trailer with 40-line cap and Show-all disclosure, long-press user
  menu (Copy/Quote/Edit (rewind)/Branch via fork/Share), jump-to-latest
  pill, composer model caption, turn-end meta (per-message model +
  duration + Copy), compaction divider, rate-limit card
  (`retry_after_ms` anchored to local receipt, ticking countdown,
  switch-model), context ≥90% warn (no compress button — parked),
  disconnect card icon retry. OpenCode web UI patterns reviewed
  (anomalyco/opencode v1.19.6). Reviewer blockers fixed (grep regex
  context lines, rate-limit session-switch leak, server-ts deadline
  anchor). Residuals: error-card Retry skipped (no resend-last-user
  API in VM); per-tool stop is turn-level; single→group expansion
  morph loses state at the grouping moment (documented, stable
  after); paced streaming deferred (VM risk); Share chooser
  title/flags and copy live-region polish deferred.
- Crash-fix + CI slimming + visible/mockup-essence pass
  (2026-12-23): device crash `IndexOutOfBoundsException: No group 4`
  fixed — `GREP_LINE_REGEX` had 3 groups vs 4-way destructured
  (marker capture added); agent-ci ships a single release APK
  (`agent-apk` artifact, debug removed), both workflows stage only
  `_python` crypto libs (NEEDED-verified, plain copies had no
  consumers, staging asserts presence) — APK 55→53 MB; `librouter.so`
  already stripped via Go `-s -w` (87 MB is code+runtime).
  `:core:chat-ui:testDebugUnitTest` joined agent-ci, surfacing
  never-compiled tests: Saver member-extension call-shape fixes
  (non-suspend in runtime-saveable 1.13.1, implicit dispatch
  receiver, nullable save unwrapped for restore), helper timestamp
  pass-through, highlight expectation corrected to 14..17. Visible
  pass: digest row is now a bordered card (Checklist icon), finished
  elapsed muted, centered empty state (icon + pre-existing hint;
  suggestion chips/invented headline removed — no placeholder
  texts). Essence pass vs the assembled prototype: digest verb rows
  jump to the first tool of their category (same-target fixed-error
  ids tracked in `summarizeTurnDigest`), collapsed digest
  files/diff chip, jump FAB unseen-below count, todo header
  aggregate done/total fallback. Thinking elapsed intentionally
  skipped (message duration ≠ thinking duration). Review-gate
  incident: batches were pushed unreviewed; ReviewerStackA
  REQUEST-CHANGES (P2 jump target) → fixed → APPROVE before push
  (`5657e04`); review-before-push re-asserted for any range incl.
  micro-fixes. CI `51275275899` green; single APK verified by
  sha256. Residual: on-device smoke pending (grep card, python
  eval, router key flow).
- Device-feedback pass (2026-12-23): user device complaints addressed in
  `3875d12` + review fixes `4d50e60` — completed-turn tool cards live
  inside the digest above the answer (expandable categories
  studied/changed/ran/executed-code/other/errors-fixed, English plurals,
  eval no longer lost from counts); single-line status bar (status ·
  clickable model · workspace · activity · ctx%, ctx hidden when unknown,
  composer caption removed); opaque top bar replaces floating menu/stats
  buttons (stats panel in Popup); live running/thinking row at feed end;
  Send visible next to Stop while streaming (existing VM steer queue);
  meaning-based category accents (running=primary, edits=success,
  reads=neutral, errors=red); 48dp card/thinking headers, quiet borderless
  thinking, 24dp turn gap; bash/eval bodies horizontal-scroll without
  wrap; workspace-relative paths via `LocalWorkspaceRoot`; recursive
  inline markdown (code inside bold/italic); ttft/duration/rate moved
  into turn-footer details (tokens tap to expand), legacy per-message
  duration/ttft dropped; today timestamps `HH:mm`; attach disabled only
  for known text-only models (empty modalities = allowed). ReviewerFeedbackA:
  REQUEST-CHANGES (two lost closing braces, failing new test predicate,
  stats panel growing the header, empty-modality attach regression,
  benign tools hidden by count gating, eval language-only failure key,
  menu not hiding IME, stale todo insets) → all fixed → APPROVE. CI
  `51293042848` green; APK `~/apk/agent-4d50e60` sha256 verified.
  Residual: on-device visual smoke pending.
- From-scratch mockups + deep docs audit (2026-12-23): by direct user order, three new
  chat UI directions designed independently of the assembled prototype and OMP screenshots —
  A Ledger (Swiss editorial), B Sheet (soft M3 sheets), C Console (terminal). Deliverables
  outside the repo: Compose source `~/tmp/compose-mockups/ChatMockups.kt` (394 lines,
  foundation/material3 only, not compiled — no Android SDK on Termux; Android Studio
  previews render it) and web page `~/tmp/mockups-web/index.html` (MockupWebA, 515 lines,
  self-contained, interactive). Nothing implemented in the app; direction pick pending with
  the user (implementation-plan R16). Same day: deep documentation audit against HEAD
  `4d50e60` (three read-only scouts) — normative §§1–13 of this document and
  `minimal-agent-router.md` corrected (13 tools, YOLO default, `max_steps=50`, bash
  timeout 300 s, stream retries=2, queued steer prompts, `agent-ci.yml` topology with
  `build-native-eval`/`agent-cli`, single release APK, digest-contained cards, single-line
  status bar, opaque top bar with stats Popup, durable rename/fork/rewind, models metadata
  with ctx%); decisions/plan/contracts/patterns/ui-plan/roadmap/blueprint/decomposition
  re-dated or annotated with dated supersessions. Journal entries above unchanged.
  Residual: docs delta awaits reviewer APPROVE before push; on-device smoke still pending.
- Mockup direction corrected (2026-12-23, later same day): the from-scratch
  Ledger/Sheet/Console set was rejected by the user as a direction. Mockups were
  redirected to the CURRENT interface (`agent-app` + `:core:chat-ui`) refined per
  Compose/Kotlin/Material3 guidelines (theme tokens, typography roles instead of ad-hoc
  sizes, 48dp targets, semantics, stable LazyColumn keys, state hoisting). Deliverables evolved
  v2 (MockupWebB) → v4 (MockupElabA): `~/tmp/mockups-web-v4/index.html` (98,444 bytes at v4.3,
  self-contained; four states: streaming / completed digest / approval+stats Popup /
  SessionsSheet; design proposals D1–D6 labelled in adjacent `NOTES.md`). Review rounds by
  ReviewerMockupB: three REQUEST-CHANGES → fidelity fixes → final re-review APPROVE on v4.3.
  Still exploration outside the repo; nothing implemented in the app. Implementation-plan R16 +
  ui-plan updated accordingly.
- UI research adoption + card unification (2026-12-23): package `a1880b8` adopted
  Compose/M3 research findings (`~/tmp/ui-research/guides.md`, `prior-art.md`):
  single `snapshotFlow` drives stick-to-bottom/jump-pill; LazyColumn `contentType`
  per row kind (entry/digest/footer/toolgroup); floating stats Popup deleted — the
  status-bar workspace segment now opens `SessionInfoSheet`, which gained a Usage
  section (model/turns/tokens/reasoning/cache/cost/premium/size/updated, timeline
  fallbacks when `sessionStats` is null); digest header duration removed (footer
  details only); `stabilizeStreamingDiffLines` strips trailing partial removals/`@@`
  while a tool runs (header counts use stabilized lines, unit-tested); approval
  preview diff-first via `ApprovalArgsPreview` (Arguments label+copy only in the
  raw-args fallback; call_id behind a Details disclosure); queued chips label
  `Steering` whenever the turn runs (incl. pending approval), `Queued` only idle;
  streaming Send announced as steer; model picker scrolls to current; empty state
  lists ≤3 recent sessions (48dp chevron rows, remembered sort); live-status row is
  a polite live region with merged descendants. ReviewerUiAdoptA: two
  REQUEST-CHANGES rounds (3 compile errors, stats data loss vs deleted popup,
  chip semantics, chat-ui CopyIconButton signature) → fixes → APPROVE on
  `cc53d46..026a174`. Follow-up `026a174` unified card chrome per web mockup v6
  spec U (one container/border/shape/header language: surfaceContainer + 1dp
  outlineVariant + small radius, md/sm padding, labelMedium titles, 48dp headers,
  iconSm slots; current-session tint kept as state) — mockups `~/tmp/mockups-web-v5`
  (adoption, MockupElabA-2) → `~/tmp/mockups-web-v6` (unification + v6.1 annotation
  corrections). OpenCode serve (`packages/desktop`, Rust/WASM UI) reconciled by
  source (`~/tmp/ui-research/opencode-serve.md`): one dispatch + one chrome with
  per-type bodies — matches spec U; permission/question are composer docks (our
  ApprovalCard/AskCard already dock above the composer). Residual: on-device visual
  smoke of the unified cards pending; R16 direction pick still open with the user.
- Expanded tool-card unification (2026-12-23, user directive: collapsed always one
  line with a per-tool header; expanded one section language): collapsed headers
  unchanged (ast_grep joins the Search icon branch); expanded body of every card
  (single/grouped/digest-hosted) restructured in `ExpandedToolPreview` —
  Target (full untruncated target; bash `$ command`; ast_edit paths joined) → Facts
  (`key: value` segments, scalar non-default metadata whitelist pinned to engine
  schemas: grep shows `case: false` only (engine default true), bash timeout≠300,
  web_search limit alias-deduped, read offset≠0; generic k:v fallback for custom
  tools, never raw JSON) → Payload (write content / think thoughts / eval code,
  divider above, uniform 40-line cap + ShowAll) → Body (diff now also 40-capped;
  failed edit shows error text from `outputText` under a divider after the diff)
  → images → truncated notice (moved inside the preview, grouped included).
  Digest summary/verb rows forced to one line (ellipsis). `ToolPresentation` gains
  `targetLine`/`factsLines`; `secondaryArgsPresentation` narrowed to payload-only;
  new ToolPresentationTest facts/payload/target assertions (existing expectations
  untouched). First CI compile of the range (`51325262057` docs run green;
  `51325262035` agent-ci red on Android JVM tests) caught a missing
  `material3.Surface` import in `ChatToolCards.kt` from `a1880b8` — inspection
  review had missed it; fixed in `278baac`. Mockup v7 (`~/tmp/mockups-web-v7`)
  reflects the implemented expanded layout. Residual: on-device smoke pending.
- Uniformity round 2 + research completion (2026-12-23): user directives — facts
  segments are bare values (`120s`, `!gitignore`, bare flag words; no `key:` labels),
  body first line deduped against target/collapsed (bash `$ cmd` echo dropped,
  unit-tested), composer has ONE face-swapping primary button (Send idle/steer,
  Stop while streaming with empty draft, spinner while aborting — replaces parallel
  Send+Stop), footer tokens render `↑` in / `↓` out (a11y wording unchanged),
  ApprovalCard trimmed (title = tool name; Tool-label row and always-on mutation
  warning removed with their strings). Sessions run-length: evidenced no-op (no
  running-duration display exists; age renders `now` under 60s). Research brought to
  full coverage of both projects: `~/tmp/ui-research/opencode-web.md` addendum
  (navigation/model picker/composer/connection states/notifications + native note,
  12-surface coverage checklist; anomalyco/opencode `0ba8cb0`) and
  `opencode-mobile-next.md` addendum (51-module inventory, settings/search/review/
  voice/notification gaps, sessions-home deep-dive; Eslamasabry/opencode-mobile-next
  `c9ef9ec` — local clone partial, anchors pinned via raw URLs). Mockup v8
  (`~/tmp/mockups-web-v8`) draws the same round-2 spec (strict one-line collapsed
  incl. edit, values-only facts, single-face composer, ↑/↓ footer, trimmed
  approval). Adoption candidates from completed research (approval stack
  pinning/counter, diff gap-folding, header facts segments, tail-keep output caps,
  model-picker favorites/recents, typed connection states) queued for user
  selection; nothing adopted silently. Residual: on-device smoke pending.
- Research adoption round — все пакеты (2026-12-23, выбраны пользователем): approval
  stack (очередь в `AskCoordinator` — движок держит до 4 pending approvals
  (`approval.rs:16`), клиент раньше затирал один слот; теперь deduped
  `pendingApprovals` с продвижением головы по respond success/NotFound и очисткой
  при сбросе сессии, теги waiting-age, закреплённые Deny/Allow вне скролл-тела,
  счётчик 1-of-N + свёрнутые строки очереди, взаимоисключающие лица Approval/Ask
  с тап-переключением фокуса; Always-allow исключён по припаркованному решению о
  tiers; receipt-morph skipped как косметика), карточки (facts-сегменты в свёрнутом
  заголовке после цели, expanded Target только при обрезке, diff gap-folding со
  строками `hidden: N` и тонами 10%, tail-keep кап для shell-вывода, shimmer только
  по глаголу, общий `FoldVisibility` spring для раскрываемых тел), picker/sessions/
  connection (favorites/recents≤5/sticky-группы и ranking поиска в
  `ModelPickerSheet`, группировка Right-now/Recent(20)/Earlier в `SessionsSheet`
  с inline Allow/Deny для головы очереди и бейджем Needs-you,
  `ChatStatusKind.Unreachable` «Not answering» из UiPhase Disconnected/Error;
  Stopped пропущен по доказательствам — `disconnect()` не ставит маркера).
  Мокап v9 (`~/tmp/mockups-web-v9`) отражает adoption-раунд. Остаток: on-device smoke ожидает.
- Requirements closure (2026-12-24): digest перестроен в плоский список конкретных
  инструментов (корзины категорий, «N actions»/«Other actions» и diff-тоталы удалены;
  тап по строке инструмента раскрывает его карточку сразу под строкой); свёрнутые
  edit-карточки — только заголовок (превью `take(3)`/`take(2)` удалены); eval
  агентский `title` становится сегментом заголовка (у bash/read аргумента названия
  в схемах движка нет — заголовок почищен вместо него: expanded Target для
  read/bash/shell скрыт; аудит дублей тела сверх bash-эхo: grep/read/web_search
  заголовок в теле не дублируют); diff full-view диалог из раскрытого тела;
  `ChatStatusKind.Stopped` через маркер `userStopped` (`disconnect()` ставит,
  `start()` сбрасывает; латентен сегодня — единственный вызывающий `disconnect()`
  есть `MainActivity.onDestroy` при finishing); approval receipt-morph (лицо
  Sent на 1.2 c перед следующей головой очереди). Sessions/picker заморожены
  по указанию пользователя («пока не брать») — inline-Ask из строки сессии снят
  вместе с заморозкой. Остаток: on-device smoke (APK `258c831`+) ожидает;
  локально оставлен sparse-снимок mobile-next @ `c9ef9ec` (полный checkout
  остановлен по указанию пользователя — исследование самодостаточно).
  Мокап v10 (`~/tmp/mockups-web-v10`) отражает closure-раунд (плоский digest,
  header-only collapsed, full-view diff, receipt).
- Fix-раунд по QA-отчёту с устройства (2026-12-24): шапки карточек ровно 48dp
  (контейнер без вертикальных отступов; тела дышат своими отступами); digest
  раскрывается плоским списком отдельных карточек подряд (без группы
  «Gathered context» и без вложенности; bash не дублируется), summary —
  «N actions completed» + файлы; свёрнутая группа — только заголовок (дети только в раскрытом виде);
  live-строка без спиннера (текст; thinking — курсив), статус-бар без
  activity-текста (только иконка) — дубль статуса убран с обеих поверхностей;
  отмена показывается один раз — в подвале хода; Ask раскрывается сам с
  кнопками ответа (причина отмен вопросов по коду: не таймаут и не Stop —
  Android-очередь ждёт без таймаута и дрейнится при уходе в фон);
  заголовки нейтральны (цвет только у иконки статуса и `+/−` диффа);
  имена инструментов с `://` очеловечены (`xd://resolve` → `Resolve`),
  `init` в todo-фактах опущен; Write payload переносится по строкам;
  упавший web_search показывает причину ошибки из details; thinking
  приглушён (labelSmall, 75%) и мельче ответа; разделители `·` заменены
  на `|` во всём UI (включая замороженные sessions — только литерал).
- QA followup (2026-12-24): видимые copy-кнопки в карточках инструментов убраны
  (копирование — long-press меню); шевроны раскрытия убраны (тап по карточке/строке,
  доступность сохранена невидимой семантикой); todo-заголовок без ведущего
  многоточия и без дубля содержимого (только прогресс `done/total`, тело без
  изменений); имя группы «Gathered context» удалено — группы выглядят как обычные
  карточки (глагол + счётчик + дерево детей); summary «Completed» показывает
  сегменты по файлам: actions completed | files changed | files studied
  (distinct, только ненулевые); строка ввода composer больше не обособлена
  (поле прозрачно на поверхности строки). Мокап v13 отражает раунд.
- Fix-волна по ревью QA followup и требованиям пользователя (2026-12-24):
  todo failure-target выводится из аргументов (op/задачи — разные задачи не
  матчатся), подписи строк todo в группах берутся из фактов; TalkBack:
  `stateDescription` вместо `contentDescription` (подпись строки не
  перекрывается); агентное имя тула (eval `title`) — только сегментом
  заголовка, без имени сегмент отсутствует полностью (fallback на язык
  убран); realtime elapsed в заголовках выполняющихся карточек — тик 1с от
  `startedAt`, по завершении статичный elapsed как раньше. Мокап v14.
- Router auth fix (2026-12-24): после stop/start роутер не аутентифицировался
  в OpenCode Go. Корень: Kotlin `Os.setenv` в `:router`-процессе после старта
  Go-рантайма невидим для Go `os.Getenv` (Go читает собственный снапшот
  environ на старте процесса) — плагин `cpa-opencode-go` оставался выключен,
  fingerprint ключа всегда пустой. Эмпирически подтверждено: тест
  C.setenv→Go `os.Getenv` пуст; полный цикл
  parse→merge→persist→CPA-save→merge при этом невиновен (`api-keys` с
  `${OPENCODE_GO_API_KEY}` сохраняется). Фикс: ключ едет полем `openCodeKey`
  в envelope стартового конфига, Go применяет/снимает его своим
  `os.Setenv`/`Unsetenv` до fingerprint и инжекта плагина; IPC-параметр
  ключа и `Os.setenv` удалены. Регрессия —
  `TestParseStartInputEnvelopeOpenCodeKey` (присутствующий пустой ключ
  очищает ранее применённый).
- Router local-auth fix (2026-12-24, уточнение пользователя — ключ именно
  локальный, в сам роутер): панельный session-cookie — одноразовый nonce на
  старт, а `RouterPanelWebView` перезагружался только при смене `panelUrl`
  (идентичен после stop/start) → скомпонованная панель держала протухший
  cookie и management-вызовы получали 401. Теперь панель перезагружается с
  auth-заголовками на каждом фронте stopped→running. Движковая
  аутентификация (api-key + management secret) полным циклом
  start→stop→start в одном процессе подтверждена тестом
  `TestStartStopStartKeepsLocalAuth`; смена только ключа при работающем
  роутере перезапускает инстанс (identity envelope без `openCodeKey`),
  неуспешный старт откатывает env.
- UI-волны по device-QA (2026-12-24): Ask — кнопки вне скролла (не
  сплющиваются клавиатурой), `clearFocus` при появлении вопроса, выбора по
  умолчанию нет, markdown в вариантах рендерится текстом, хаптик при вопросе;
  карточки — `ast_edit` diff один раз (+сегмент `Proposed`, пока правка не
  применена), todo без progress-строк в теле, время <1с в заголовках не
  показывается, fullscreen-иконка diff в заголовке секции, вложенные блоки
  без рамок, error-wrap, `animateContentSize`; лента — пилюля скролла справа
  без джиттера (гистерезис «полностью видимый последний элемент»), todo-бар
  в потоке (не перекрывает текст), copy-кнопка под сообщениями удалена
  (остаётся long-press), токены подвала — в деталях, thinking без суффикса
  «N chars» (длительность thinking из модели не выводится — нет штампов;
  хелпер готов, строка убрана), имя модели без провайдер-префикса, body —
  `FontWeight.Normal`, пузырь пользователя без рамки (20dp), todo-иконка
  чек-лист, таблица по тапу открывается на весь экран, хаптик по завершении
  долгого хода (≥30с). Строки UI остаются английскими (язык приложения не
  менялся). Мокап v15.
- Hybrid adoption (2026-12-24): пользователь загрузил набор спокойных
  макетов (`Calm*`/`Quiet*`: приглушённый тёмный M3, безрамочные строки,
  текстовый дайджест); сравнительный мокап v16 (A его Calm / B наш v15 /
  C гибрид) — пользователь выбрал **гибрид**. В коде: тёмная схема переведена
  на спокойную M3-baseline рампу (`#141218` фон, `#211F26`/`#2B2930`
  поверхности, `#49454F` hairline, `#E6E0E9`/`#CAC4D0` текст, приглушённый
  baseline primary `#D0BCFF`), `shapes.small` 8dp→14dp (все spec-U карточки
  мягче), поле композера — пилюля 28dp на `surfaceContainerHigh` (док-бар
  прежний), пузырь пользователя `#4A4458`. Светлая схема и extended
  статус-цвета не тронуты. Структура/механики v15 сохранены полностью.
  Основной референс — мокап v17.
- Reversals по прямому указанию пользователя (2026-12-24, supersede части
  пунктов выше): токены возврата в свёрнутую строку подвала сообщения
  (`↑in ↓out` + длительность видны всегда; детали — прочее без дублей);
  время инструментов снова с миллисекунд (`3ms`/`500ms` видны, <1с не
  скрывается); фон блока thinking убран (остаётся курсив заголовка и текста,
  без контура); пузырь пользователя — на extended-цвете `userMessageBg`
  (был `surfaceContainer`) с минимальной стандартной высотой 48dp.
- Thinking/startup fixes (2026-12-24): стартовая проверка доступности убрана —
  `connect()` больше не блокируется на верифицированном старте роутера
  (90s таймаут IPC + Go readiness poll): роутер стартует fire-and-forget на
  runtime-scope, движок инициализируется по дефолтному loopback URL сразу;
  рантайм-поллинг статуса и reconnect сохранены. Thinking при раскрытии
  открывается с начала текста (раньше программный скролл в конец на каждом
  апдейте стрима); заголовок и тело блока — курсив (уже был), блок выделен
  лёгким оттенком `surfaceContainerLow` без контура со скруглением 14dp;
  заголовок карточки тула `think` — курсивом. Legacy-гейт в `:app`
  (`AgentConnection`, 20×500ms) не тронут — в standalone APK не входит.
- Streaming dock + scroll-yank RCA (2026-12-24): текст агента стримится из
  нижнего дока — индикатор (thinking/verb/cancelling) и хвост текста
  (последние 12 строк, plain text; финальный markdown — в ленте после
  завершения) закреплены над композером, текст «поднимается» от индикатора,
  док ленту не скроллит. Резкий дёрг вниз во время streaming/thinking
  разобран комплексно: исполнитель — анимированный эффект на любое
  изменение `turnRows` при stick=true; stick залипал, потому что сброса не
  было, когда последний элемент ниже экрана без активного скролла
  (`atContentEnd` форсил stick на коротком контенте, рост thinking уводил
  конец ниже экрана — stale true сохранялся). Фикс: чистая машина
  `nextStickToBottom` на каждой эмиссии снапшота (включая недостававший
  clear), анимированный эффект удалён (анимация осталась только на тап
  пилюли и отправку своего сообщения), мгновенный follow при закреплении
  сохранён. Мокап v18.
- UI polish (2026-12-24): ripple раскрываемых блоков рисуется по форме
  всего блока (clip по радиусу карточки на заголовках single/grouped/digest
  и thinking, extraSmall на строках-детях), а не прямоугольником текста;
  текст раскрываемого блока появляется синхронно с раскрытием
  (`foldContentAlpha`: виден только после 55% хода анимации); у каждого
  тула — индикатор исполнения/завершения в заголовке (спиннер/check/error/
  точка по состоянию), у группового заголовка и дайджеста — общий
  агрегатный; композер приглушён до обычного вида (док сливается с фоном
  чата, пилюля поля — `surfaceContainer` с hairline-рамкой); список операций
  в дайджесте обёрнут в контейнер чуть иного тона (`surfaceContainerLow`,
  без рамки), сами карточки операций — как обычно в чате. Мокап v21.
- Agent-feedback fixes (2026-12-24, по разбору записи экрана на v20):
  approval-экран в коде уже «один запрос + счётчик + свёрнутая очередь»
  (стопка была только в мокапе); кнопка Allow переведена в tonal-стиль
  (Answer в Ask остаётся filled primary — две главные кнопки не спорят);
  поле ввода после steer очищается синхронно (проверено; при неудаче
  черновик восстанавливается); live-строка больше не дублирует карточку
  запущенного тула («Running Bash…» скрывается, когда карточка уже в ленте);
  бейдж «Needs you» — warning-жёлтый вместо красного; Session info —
  компактные числа (`52.9k`) и имя workspace без полного пути (копия — полный
  путь); полноэкранный diff — номера строк по ханкам и переключатель
  переноса. Мокап v22.
- Indicators end + dimming + tone cards (2026-12-24): индикаторы
  исполнения/завершения перенесены в конец строки заголовка (single,
  grouped, дети групп, агрегат дайджеста перед шевроном); вложенные
  действия: незавершённые — приглушённый текст (`onSurfaceVariant`),
  завершённые — обычный текст (todo-строки по глифам классификатора,
  строки детей групп по `toolStatusKind`); пузырь пользователя — на всю
  ширину с естественной высотой (убраны 48dp-минимум и 360dp-кап);
  карточка approval — жёлтоватый фон `warningContainer` без обводки;
  карточки сессий и секции Session info — только фоновый тон без контура
  (пользователь точечно разморозил стайлинг сессий под этот пункт);
  недавние сессии на пустом экране — фоном без контура. Мокап v23.

- QA-батч по записям экрана + AMOLED (2026-12-24, supersede частей выше;
  норматив — `design-patterns.md`): карточки без обводки (заливка);
  список actions сегментируется текстом агента, заголовок live — имя
  текущего инструмента, финал — «N actions \| M files changed» (>0),
  одиночное действие без списка; thinking — слияние смежных, полоса в
  заголовке и теле (blank-строка без полосы), жёлтая только в стриминге;
  live-строки «Thinking…» над вводом нет (streaming-dock только);
  пузырь пользователя вправо/по тексту ≤85%/min48, нейтральный оттенок
  `#1C1C1C` (не цвет); поле ввода без заливки, обводка только в фокусе;
  статус-строка ~24dp; заголовок панели — имя сессии; кэш в подвале
  всегда (cacheWrite свёрнут в in); parent-верификация требований
  поймала потерю сегмента ↑in (ключ сегмента) и подпись «cache r» —
  фикс `246886a`. Тёмная схема AMOLED (`ThemeAmoledA`), семантика и
  бренд сохранены. Мокап v25. Диапазон `e80d3d1..5555d2c` + эти доки.
- Headers/pills/states + левые полосы (2026-12-24, supersede частей выше;
  норматив — `design-patterns.md` §§2–4, 6–7): жирным только имя
  инструмента/блока, форматы `Имя: …` (`Edit: <путь>`, `Read (N files)`,
  `Glob: <pattern> \| <count?> \| <путь?>`, `Bash: \| $ <cmd>`,
  `Grep: <pattern> \| <путь?>`, `Todo: <задача>`); акцент имени =
  состояние (failed — красный, running — жёлтый, pending — тусклый,
  успех — обычный оттенок без зелёного); индивидуальные индикаторы у
  одиночных карточек и элементов списка убраны, агрегат — только в
  заголовке дайджеста; время выполнения — пилюля на верхнем контуре
  карточки/дайджеста/детей; тело блока уже заголовка (`sm` поверх `md`);
  строки todo-тела: выполнено раньше — тускло, только что — зелёное
  перечёркнутое, выполняется — обычным, ожидание — тускло; дайджест —
  явная кнопка раскрытия в заголовке; кнопка прыжка к новым сообщениям —
  по центру низа ленты; цветные фоны выделений заменены оттенками от
  чёрного + левой полосой 3dp в цвет состояния (diff-строки,
  approval-receipt, error-баннеры; grep-инлайн — нейтральный фон +
  жёлтый текст). Мокап v26 — реализованное; v28 — before/after
  унификации на ревью (v27 superseded).
- Pill/HeaderExpand/Picker (2026-12-24, supersede частей выше; норматив —
  `design-patterns.md` §§2–3, 6–7, 9): time-pill переехала с верхнего
  правого контура на **нижний левый** (карточки/дайджест/дети, сдвиг 10dp —
  половина высоты пилюли); явная кнопка раскрытия блока из заголовка
  дайджеста убрана (тап по заголовку, шеврон-индикатор); вместо неё —
  кнопка раскрытия **содержимого заголовка**: видна только у заголовка,
  только при раскрытом блоке и только при усечении заголовка,
  раскрывает заголовок в многострочный, тело сдвигается (строки
  `tool_expand_header`/`tool_collapse_header` EN/RU); пикер моделей —
  строки на нейтральных фонах, контур только на активной/выбранной
  строке (последний цветной фон-контейнер `secondaryContainer` убран).
  Мокап v28 правится в v29 под эти правила.
- Fix-раунд ревью + todo-кнопка, без генерируемых названий (2026-12-24,
  supersede частей выше): ревьюер `ReviewerRound3A` — REQUEST-CHANGES по
  `f09f5a3..6ea7232` (P0: неверный токен размера, импорт `height`,
  аннотации `@Composable`, `stringResource` в semantics-лямбде; P0 раскладка:
  `LeftStripe` в плоском `Box` ломал высоту баннеров — везде
  `IntrinsicSize.Max`); фиксы — `FixRound3A`, кнопка раскрытия плавающего
  todo-бара — `TodoBarBtnA`. Из заголовков инструментов убраны
  генерируемые названия (eval `title`, фолбэки `name`/`title`/`task`;
  `intent` в заголовках не рендерился) — только конкретные данные.
  Акцент по состоянию — теперь и в тексте имени, не только в иконке;
  счётчики заголовков плюрализуются ресурсами (RU). Мокапы: v33 собран,
  ревью v32 — REQUEST-CHANGES; мокапы на паузе по указанию пользователя.
- CI-раунды диапазона + E1 (2026-12-24): push до `52ad2f5` (паттерны
  §§10–16 остаются локально без пуша по указанию пользователя) →
  CI `51624293815`: синтаксис `?.let{} else if` в `todoLineTitle`
  (фикс if/else, `fd46636`); CI `51624864794`: компиляция зелёная,
  3 юнит-теста — joiner шапки Read и groupedChildLabel eval (`7a38e1f`);
  там же E1: невидимые тач-слои 48dp у удаления вложения, сегментов
  статус-бара и caption композера (`fc6bc08`). Остатки проекта
  (зарегистрированы в `design-patterns.md` §§10–16): размеры иконок
  спейсинг-токеном `lg` (~10 мест), `heightIn(48)` на кнопках,
  вложенный `animateContentSize`, `ExpandMore`-глифы вне двух кнопок,
  цветные фоны сессий (`secondaryContainer`/`StatusPill`), разнобой
  `sheetState`, отсутствие `tnum`. Mono-токенизация и Ask-selectable
  закрыты 2026-12-24 (`645e1b6`).
- Коррекция к буллету выше (2026-12-24, supersede его утверждений про
  тач-слои и mono): «невидимые тач-слои» для статус-бара и caption
  композера не работают — `minimumInteractiveComponentSize`
  резервирует 48dp в раскладке; оба места возвращены в
  зарегистрированные отклонения, вложение закрыто оверлей-кнопкой 48dp
  (`412f2f2`). Mono-токенизация завершена свипом по актуальным модулям
  (`18d4620`); `android/feature/*` — legacy-остатки вне правила.
- QA-раунд 3 (2026-12-24): пилюли времени вернулись из контура в заголовок
  (перед кнопкой раскрытия; ход — второй пилюлей в дайджесте, у элементов
  списка — в их шапках); Bash без черты; Grep — `pattern in path | matches
  | skipped` (skipped из трейлера движка); AstEdit единым с Edit (визуальный
  diff, без слова «changes», diff-токен `+12/−3`); thinking без полос тела,
  части — Divider с пустыми строками; Ask/Todo с пустыми шапками, todo —
  счётчик и отступы вместо дерева; заголовок раскрывается полностью (фикс
  предобрезки сегментов + saveable); подвал без черты (пробелы); композер
  без общей заливки дока; scrim 48dp-градиент вне последнего сообщения;
  пикер — только контур 2dp на выбранной, без подписей секций; выделение
  текста — по блокам (лаг whole-turn контейнера), инлайн-код нейтральный.
  Разделители перебраны опросом пользователя: оставлены все, кроме
  bash-черты и подвальной. Отступы: секции ближе к краям блока, контент
  глубже в секциях (см. design-patterns §3).
- Аудит 2026-12-24 (внешний файл, не в git): P0 закрыты в этом батче —
  xd:// обход политики (гейт в ActorToolInvoker), самоотравление jsonl
  (CAS BlobStore + truncate-guard), батч AIDL (parcel-бюджет + has_more),
  отравление image_cache, синхронный FS на Tokio (spawn_blocking),
  model_windows warmup. Открыто: Arc\<str\> вложения, типизированные
  SSE-структуры, eval kernel (этап 2), compaction reserve-guard.
- Snapshot parcel budget: ответы session.open/fork ограничены 384KiB
  эвизией (снапшот — UI-facing проекция; история провайдера строится из
  journal). Эвизия: крупнейшие вложения → sentinel, халвинг строк,
  сброс старейших строк/туров. Residual: гигантские JSON-ключи и
  identity-строки не эвидятся (adversarial-класс).
- fsync-политика: sync только на TurnFinished/ContextCompacted
  (контракт OMP «no fsync», rollback сохранён); мета-операции синкаются.
- ContainedRoot: единая проверка путей (Reject/Strip × Fail/Ok,
  canonical recheck); bash cwd клампится в воркспейс; буквальный
  `cd` в команде модели не гейтится (residual).
- Legacy-стек отделён от сборки по умолчанию (Cargo default-members,
  Gradle -PincludeLegacy), код сохранён.
- Контракт: ProtocolDtos.kt генерится из protocol.rs (CI --check);
  миграция request-билдеров на DTO выполнена (12 точек, DtoMigrate1A);
  response-парсеры пока на JsonObject (follow-up).
- Blob GC: при удалении сессии удаляются осиротевшие блобы
  (referenced-set по остающимся сессиям, grace 60с).
- Attachment.data_base64: String → Arc<str> (wire идентичен).
- SSE: типизированный envelope (choices/delta/tool_calls) как
  primary path; Value-путь сохранён как fallback на расхождениях
  ленивости (non-primary non-object choice, дубли ключей).

### Не завершено / не решено (2026-12-25)

- Eval этап 2 реализован (9ba9f792 + фиксы f1dbea57..081c2a43):
  py-kernel вырезан в aragent-android eval_kernel (решение
  пользователя: extract); per-call по умолчанию, session-режим —
  env ARAGENT_EVAL_SESSION=1; RevEvalA APPROVE. Retained kernels:
  RAII busy-lease на слот, idle-eviction (tick 300с, окно 1800с),
  dispose_all при shutdown хоста.
- Response-парсеры не мигрированы на DTO (follow-up после этапа 2).
- Генератор DTO не эмитит unit-params классы: models.list и
  session.list остались на ручных билдерах {}.
- SSE Value-fallback: удаление отложено до аудита divergence-кейсов.
- Ревью диапазонов после 3908fc0f: RevDtoA APPROVE (25a3513e +
  ac968b73); RevSseA APPROVE (896a0235 + 596b3697); RevStoreUiA
  APPROVE (401f9fe6..3151788e); RevEvalA APPROVE
  (0bca732b..081c2a43); все диапазоны APPROVE; CI-фиксы
  3c9efc5d/511b2aea/9cb76bda/549f27bb — APPROVE.
- Push выполнен (2026-12-25): remote agent/main = 3121a16a;
  CI run 51689912025 ALL SUCCESS (host tests, native build,
  JVM tests, cargo-deny, APK, docs-lint); APK
  ~/apk/agent-3121a16a (54,984,682 B, sha256 cfbb27ed…b772).
  Push-range собран cherry-pick на временной ветке без локальных
  pattern-коммитов (§§10–16 остались в локальном дереве).
- Остаток: on-device smoke нового APK (QA-гейт пользователя).
- Принятые, но не начатые: нет. Parked-решения (approval tiers,
  /v1/search в Go, followUpMode, skills wiring, cost table,
  manual /compact) не трогать без явной команды пользователя.
- pi-builtins: android-shell фича срезает 20 утилит из shipped shell;
  выигрыш ограничен утилами, чьи зависимости не нужны keep-набору.
- QA-батч после 3121a16a (2026-12-25; supersede fade/footer/stick/ask/todo/токенов
  выше): fade — единый непрерывный градиент 36dp на `background` без
  offset-ступеньки, пик smoothstep от snapshot-дистанции (рампа 48dp);
  `animateScrollToItem(animationSpec)` заменён на `animateScrollBy`
  (параметр отсутствует в доказуемых upstream foundation);
  viewport-shrink — семантика предыдущей эмиссии (не running-max);
  `programmaticScroll` захватывается внутри snapshot; stick idle
  никогда не снимает пин по дистанции (рост последней строки),
  снимает только активный user-scroll; футер: duration отдельным
  неусекаемым текстом, время эллипсится с полным текстом в
  semantics; ask-cancelled: единый детект шапки, тело подавляет
  вывод при всех cancel-кодах и не протекает через fallback при
  пустых questions, живой AskCard остаётся красным и disabled;
  todo: иконка статуса в баре и теле (blocked — `!` в квадрате),
  сырые глифы/checkbox-ы строк срезаются, кнопка бара 40dp;
  digest: single-child cancelled получает те же square+stripe,
  дублирующие одинаковые exec/turn пилюли подавлены; stream-filter
  не прячет thinking-only строки и не дублирует text+thinking в доке;
  unfinished snapshot-tool: output пуст (без фабрикации
  `interrupted: <callId>`), finishedAt=call ts, 0ms-пилюля подавлена.
- Usage-нормализация A–G (2026-12-25, supersede прежнего inclusive-only
  чтения): exclusive-форма F детектируется по prompt==miss (включая
  hit только в details), Responses-inclusive E — по counted-полям в
  `input_tokens_details` (пустой объект форму D не переворачивает),
  explicit write — first-positive цепочка. Расхождение с замороженным
  pi-agent намеренное и зафиксировано в docs/status/patterns.md.
- Row8-проверка планнера (2026-12-25): все текущие
  `ToolExecution::failed` несут ApiError с кодом, но blank-code
  достижим в replay исторических журналов и snapshot без error-объекта;
  подстрочный fallback `isBenignSkip` сохранён осознанно.
- Принятые остатки аудитов (2026-12-25, не дефекты батча): fade при
  стриме висит над StreamingDock, а не над полем ввода; пилюля прыжка
  без AnimatedVisibility; эллипсис target/grep-строк тела — по дизайну;
  светлая/dynamic схемы ненейтральны осознанно (brand-owned);
  compact-thinking без inline-выделения — решение владельца;
  thinking в compact не копируется (меню копирует только text);
  legacy feature/chat футер эллипсит tok/s (legacy-путь заморожен).
- План разделения UI/backend (UiBackendSplitA, 2026-12-25): Phase 0.5
  characterization-тесты VM и measurement-контракт Phase 2
  (duration_ms инструментов, ts в live-событиях, finished_at
  прерванных) запускаются отдельными агентами после этого коммита;
  пуш — только после ревью по областям.
- Решения унификации по скаутам (2026-12-25; временный док
  ~/tmp/unification-decisions-2026-12-25.md): крейты base64 0.22 и uuid
  1.26 обёртками в domain.rs (lock-версии; дрейфы trailing-bits и
  порядка unique_id приняты), httpdate 1.0.4 (надмножество форматов
  принято), clipboard всех сайтов на официальный LocalClipboard,
  RouterConfig сливается в :core:router-ui с параметром порта.
  Исполнение — волнами после ревью диапазона; до исполнения это
  принятые, не начатые работы.
- Ограничения на момент записи: log-фасад по-прежнему отложен
  (решение 2026-12-23), унифицируется только sink; thiserror мёртв
  только в engine (в android используется в EvalError).
  Cargo.lock для рёбер base64/uuid/httpdate обновлён (684cc7f1:
  httpdate 1.0.4 добавлен, uuid 1.26.1 под Rust 1.88). Kotlin-consumption
  duration_ms/ts и Phase 0.5 characterization-тесты выполнены.
- Запушено `b096e9d8` (2026-12-25; диапазон после `3121a16a` без
  локальных design-patterns §§10-16): QA-аудиты, usage A–G, Phase 0.5
  тесты VM, measurement-контракт, средняя волна унификации
  (крейты base64/uuid/httpdate, clipboard, :core:json, меню/tnum),
  simplifier ×2. Ревью по областям APPROVE (RevScrollVmA,
  RevCardsFooterA, RevRustTokensA). CI run 51709362052 зелёный
  (после фиксов redact_text/host-log/ClipEntry/deref/RFC850-теста);
  APK `~/apk/agent-b096e9d8/` 54,989,334 B, sha256 `5524d628…eac71e8`.
  Локально в agent/main поверх пуша: тривиальные delta-ханки
  (мёртвые импорты/SpanStyle-строка) уедут следующим пушем.
- Волна типізації UI/UX и слияние конфига (2026-12-25, supersede
  «принятые, не начатые работы» выше): программные решения Q-A/Q-B/
  Q5 исполнены — SessionRow/ModelPickerRow на шаблоне ListRowItem
  (row56, selected-семантика; замороженные поверхности разморожены
  явной командой), все confirm-кнопки тональные, RouterConfigs
  слит в :core:router-ui с обязательным параметром порта
  (8299/8199, JSON байт-в-байт по приложениям), AragentMenuItem/
  AragentAlertDialog/ExpandableSection адоптированы, иконки на
  токенах iconSmMd/iconMdLg, brand-purple убран из состояния
  (working-точка — warning, выбранная сессия — нейтральный контейнер).
  Анимация статус-бара: уже (шаг 8dp, кластер 24dp) и построение
  треугольником в середине сворачивания (apex-lift по
  sin(pi*collapse)) перед слиянием в одну точку. Дельта запушена
  поверх b096e9d8 отдельным push-ready (design-patterns локальный).
  Архивы вне репозитория: компактный tar.xz и repomix-сплиты по
  категориям <=2MB в ~/repomix-out/ (security-чек repomix отключён:
  иначе файлы с секретоподобными строками молча выпадают).
- Запушена дельта `4a3446f0` (2026-12-25; поверх `b096e9d8`, push-ready
  без design-patterns): волна типізації + слияние RouterConfigs +
  тональные кнопки + анимация статус-бара + simplify-3 (ревью
  RevCardsFooterA APPROVE-WITH-NITS на `35118314..91ab988e`, nit
  убран). CI: промежуточный `51715729788` (112a2749) и финальный
  `51717765679` (4a3446f0) зелёные; APK `~/apk/agent-4a3446f0/`
  54,986,930 B, sha256 `4bab7676…e14603`. Итерации CI по пути:
  LocalTextStyle unresolved, SessionRow meta joinToString потерян.
- QA-партия по фидбеку пользователя (2026-12-25, два раунда стриминга;
  ревью RevScrollVmA/RevCardsFooterA double-pass APPROVE):
  футер хода — все токен-сегменты intrinsic без эллипсиса (давление на
  время), длительность переехала в TimePill у левого времени, нижний
  отступ md оставлен (решение пользователя по нитам ревью);
  стриминг — dock над композером восстановлен после неудачной in-feed
  попытки, tail-pin починен (snapshotFlow по maxValue вместо гонки
  с первым layout), dock виден только при pinned-to-bottom, а
  viewportGrew-guard в stick-машине запрещает layout-induced re-pin
  (в т.ч. посреди drag); шапки карточек — центровка в 48dp-band,
  раскрытие заголовка FlowRow-сегментами под шапкой (имя запинено,
  bash/eval-команда скроллится своим сегментом, кнопка только при
  переполнении), кнопка раскрытия слита с таблеткой времени
  (standalone — только fallback без длительности), голой цифре
  аргумента (glob count) — иконка BarChart + tnum; дайджест-шапка:
  chevron сразу после stats, время с дальнего края; вложенный
  animateContentSize у карточек убран (тройная пружина в дайджесте
  давала медленное подтягивание блоков при раскрытии).
  Архивы: компактный tar.xz пересобирается; repomix-сплиты УДАЛЕНЫ
  по прямому указанию пользователя (supersede запись выше про
  ~/repomix-out — там остался только repomix.config.json).
- Запушена QA-партия `26f21b91` (2026-12-25; поверх `4a3446f0`,
  push-ready без design-patterns): футер/dock/шапки как выше, ревью
  RevScrollVmA + RevCardsFooterA APPROVE на диапазонах. CI run
  `51722513490`: первый прогон упал на flake
  `fork_of_open_writer_and_torn_tail_succeeds` (гонка fork vs flush
  писателя, Rust не тронут), rerun --failed зелёный; APK
  `~/apk/agent-26f21b91/` 54,987,986 B, sha256 `0368c656…95f563`.

### Правила процесса и UI из рабочих сессий (2026-12-25)

Зафиксировано по ходу сессий; ранее жило только в контексте агента.

Процесс:

- Review-before-push: диапазон пуша ревьюится целиком; HEAD пуша
  обязан совпадать с последним просмотренным SHA. Зелёный CI
  ревью не заменяет. Свежий ревьюер на пакет; ревью режутся на
  диапазоны с явным basis (from..to) и исключёнными областями;
  ревьюеры диапазонов могут идти параллельно (явный запрос
  пользователя — исключение из правила ниже).
- Агенты: без больших параллельных пачек (немного, малыми волнами,
  последовательно). Параллельность — только для явно независимых
  срезов и по запросу пользователя.
- Конфликты и проблемы — к пользователю: при конфликте решений,
  неоднозначности или проблеме агент останавливается и спрашивает,
  а не выбирает сам (повторено пользователем дважды за сессию).
- Push: ровно ОДИН фоновый CI-watcher на пуш, привязан к точному
  run id. APK после зелёного CI скачивается и сверяется sha256
  с манифестом.
- Termux: локальные cargo/gradle запрещены; допустимы только
  лёгкие проверки (diff --check, rustfmt, grep, brace-balance).
  CI — первый настоящий компилятор; статус таких коммитов CI-pending.
- design-patterns §§10–16 — локальный каталог без пуша: push-range
  собирается cherry-pick на временную ветку push-ready без
  pattern-коммитов, временная ветка удаляется после пуша.
- Датированные журналы в доках не переписываются: verbatim +
  датированные supersession-буллеты.
- Мокапы на паузе (v33 последний, разобран в STUDY.md); возобновлять
  только по явному запросу.

UI (правила пользователя, часть не отражена в design-patterns):

- Цвет = состояние: насыщенный цвет только жёлтый (warning:
  работа/анимация/ожидание) и семантические исходы (зелёный
  успех, красный ошибка); всё остальное — нейтральные чёрные
  оттенки (R=G=B).
- Цветные заливки запрещены: вместо них чёрно-серая заливка +
  3dp LeftStripe в семантическом цвете (diff-строки, approval
  receipt, баннеры, composer stop; исключение grep-span —
  нейтральный фон + warning-текст).
- Сгенерированные названия запрещены: заголовки инструментов —
  имя инструмента + конкретные данные (путь/паттерн/команда/счёт/
  язык); поля title/intent/name/task как fallback не используются.
- Разделитель в шапках — `|` (исключения QA зафиксированы в
  design-patterns); свёрнутая карточка — одна строка заголовка.
- Раскрытие: блок — по тапу, заголовок — только кнопкой (одна
  кнопка, не две: аффордансы контента и шеврона взаимоисключающи);
  развёрнутая шапка сохраняет верхний и нижний паддинги.
- Время элемента: пилюля времени — на элементе (fallback createdAt);
  дубль времени по вертикали в шапке tool-list запрещён.
- Thinking: один блок на текстовую фазу; tool-записи merge не рвут.
- Сессии/пикер заморожены, кроме явных команд пользователя
  (стилизация — только по явным tone/frame-командам).
- Выделение текста: по-блочные контейнеры (trade-off подтверждён
  пользователем: лаг перетаскивания важнее сквозного выделения).

### Ask/router hardening и UI QA-батч (2026-12-25, продолжение)

Весь пакет — после независимого двойного ревью (PASS 1/PASS 2),
пуш только при `last-reviewed SHA == HEAD`.

Ask (`AskCoordinator`, agent-app):

- Ответ оптимистично скрывает карточку в момент тапа; при ошибке
  запроса карточка восстанавливается с ошибкой (`restoreOnError`),
  но только если ответ ещё актуален.
- Актуальность определяет generation-guard: монотонный
  `askGeneration` + захваченные до очистки generation и sessionId.
  Устаревший ответ не воскрешает карточку и не пишет error/
  askSubmitting в текущее состояние.
- Generation инвалидируется синхронно на КАЖДОМ внешнем сбросе
  ask в VM через `askCoordinator.invalidateAsk()` (session
  open/reset/switch, send, foreground-off, disconnect,
  `tool.result` своей карточки, `turn.finished`, rewound) —
  collector переходов состояния остаётся только страховочным:
  после optimistic clear переход null→null невидим коллектору.
- Malformed ask (нет парсимых questions) авто-отменяется запросом;
  если в момент события был валидный pending ask, исход
  авто-отмены полностью подавляется (`suppressOutcome`), состояние
  не трогается. Generation при этом не инкрементируется.
- Тесты: `AskCoordinatorTest` (stale vs newer ask, session change,
  restore-on-error, external clear после optimistic, malformed
  suppress).

Router:

- Resume после смерти процесса: `MainActivity.onResume` повторно
  зовёт bootstrap при STOPPED; `pendingBootstrap` не сбрасывается;
  панель перечитывает статус на ON_RESUME и перезагружает WebView
  с auth-заголовками (URL только через `RouterUrlGuard`).
- Секрет панели не удалён (выбор пользователя): при рассинхроне
  секрета (Keystore-key loss) живой роутер перезапускается с
  нашим конфигом. Проба идентичности в `AgentConnection`:
  verified ТОЛЬКО по payload `status:"running"`; `different
  configuration` → stop+start и повторная проба; starting/
  stopping/пустые тела — inconclusive, retry без verified.
- `RouterViewModel`: все писатели статуса (refresh, итерации poll,
  результат start) идут через issue-token `statusRequestSeq`:
  результат применяется только если его токен всё ещё последний
  выданный. `refresh()` НЕ отменяет cold-start poll; failure-
  писатели условны (не даунгрейдят running, терминальный
  NOT_READY только вне running, applyStatus чистит transient
  NOT_READY/UNAVAILABLE). Fail-fast poll для start сохранён.
- Тесты: `RouterViewModelTest` (refresh во время cold-start poll
  доходит до running; refresh failure не кладёт running; stale
  poll payload не перезаписывает refresh-running) — модуль
  `:feature:router` legacy-only, запуск с `-PincludeLegacy=true`.

UI (chat-ui, этот батч + хвосты прошлого):

- Уведомление `AgentService` получило кнопку Stop
  (`ACTION_STOP` → явный shutdown native + stopForeground +
  stopSelf; одного stopSelf мало — сервис bound, onDestroy до
  unbind не достигается).
- Заголовок tool-карточки: раскрытая шапка пинится к верху —
  иконка и имя остаются на первой строке при росте FlowRow;
  свёрнутая шапка центрируется по вертикали как раньше. Кнопка
  раскрытия шапки больше НЕ вшита в пилюлю времени: она стоит
  отдельным блоком прямо под пилюлей, склеена без зазора
  (supersession merged-chevron).
- Тело карточки: `OutputDivider` (два правила + подпись Output)
  между вводной секцией (args/code) и результатом.
- read: в шапке только счётчик файлов в скобках; facts
  offset/limit убраны; суффикс диапазона в body-line — только из
  реальных offset/limit аргументов, никогда не выводится из
  пронумерованных строк тела (без диапазона — ни цифр, ни
  двоеточия).
- edit diff: левые LeftStripe-полосы на diff-строках УБРАНЫ
  (supersession правила «3dp LeftStripe в diff-строках» выше;
  вид строки несёт gutter-знак +/− и номер). Инлайн-diff теперь
  горизонтально прокручивается (`softWrap=false`), как и
  полноэкранный вид; approval-args команды не переносятся.
- Анимации раскрытия: FoldVisibility и размер дайджеста — tween
  200 мс вместо spring (конец точно в цели: нет пиксельного
  схлопывания после исчезновения; подтяжка блоков быстрая).
  Alpha тела FoldVisibility читается в draw-фазе
  (`graphicsLayer{}`), без рекомпозиции поддерева каждый кадр.
- Footer turn'а: одна `TimePill` (время+длительность слиты),
  метрики FlowRow без ellipsis по сегментам, верхний паддинг 0.
- Streaming: `StreamingDock` припинен над композером только при
  `running && stickToBottom`; thinking-строки остаются в ленте,
  текст карточки в compact подавляется; `viewportGrew`-guard
  не даёт dock'у перепрыгнуть непрочитанное при росте вьюпорта.
- Пуш пакета (2026-12-25): `26f21b91..f39ec91c` через push-ready
  (design-patterns локально). CI #10/#11 упали на компиляции
  (починены: скобка SelectionContainer, запятая read-ветки,
  импорт dp в футере, `.build()` у Notification.Action); CI #12
  — Rust store-тест `valid_prefix_before_torn_final_line`
  упал один раз на неизменном Rust-дереве и прошёл на rerun
  (флейк). APK (CI #12): 54 988 442 B,
  sha256 `8f952b86…e89e3b98`, `~/apk/agent-f39ec91c/`.
- Ветки консолидированы в одну `main` (решение пользователя):
  remote `agent/main` и `feat/*` удалены, default→main;
  локальные §§10–16 design-patterns извлечены в игнорируемый
  `design-patterns.local.md` в корне репозитория (tracked-файл
  на main — только §§1–9); push-ready больше не нужен.
  Автор коммитов закреплён в конфиге репозитория (SklUpp);
  уже запушенные копии части коммитов остались под старым
  именем автора (force-push rewrite не делался).

### Стриминг, карточки и отступы (2026-12-25, QA-батч)

- Лента реверснута (`reverseLayout=true`, строки `asReversed()`):
  index 0 (новейшая строка) прибит к низу вьюпорта, рост/append
  толкают старые блоки вверх в layout-фазе — follow-скролл
  `scrollToItem(total-1, MAX)` удалён. Док: фиксированная высота
  320dp (не растёт построчно), один tail-пиннинг коллектор на
  время жизни, короткий текст снизу. Снапшот и `remainingScrollEstimatePx`
  зеркалированы (bottom-семантика); jump/send — `animateScrollBy(-estimate)`
  + clamp `scrollBy(-1e6)`. При смене сессии — pin на index 0;
  при append, пока пользователь читает, — компенсация дрейфа
  якоря (best-effort, средняя высота строки).
- Заголовок карточки: Top-alignment по `expanded` (только блок,
  не headerExpanded) — иконка/имя не сползают при раскрытии
  заголовка; кнопка раскрытия сдвинута на 12dp вверх (шеврон
  почти касается таблетки времени, хит-зона 48dp сохранена).
- Аргументы инструментов рендерятся markdown (`MarkdownText`) в
  payload и approval-превью; `ask` — verbatim. Thinking-блок
  сворачивается через `FoldVisibility` (было мгновенно);
  fold/digest tween 200→120 мс для быстрой подтяжки блоков.
- Внутренние отступы секций карточек/дайджеста/сообщений/thinking
  подняты на ступень (xxs→xs, xs/dense→sm, sm→md, md→lg).
- Пуш 04a270e5..44f9eed0: CI #13 (`51746008988`) упал на
  компиляции — не хватало импорта
  `androidx.compose.foundation.gestures.scrollBy` (extension);
  фикс 44f9eed0, все воркфлоу зелёные. APK: 54 992 966 B,
  sha256 `4979211c…21eeb9d`, `~/apk/agent-44f9eed0/`.

### Стриминг-скролл, рендер тулов и обрезка (2026-12-25, QA-батч 2)

- Скролл (reverseLayout): удалена компенсация дрейфа якоря
  (знак уводил вверх к прошлому ответу); follow-флаг: drag
  сбрасывает, возврат к новейшему концу (`!canScrollBackward`)
  включает; при росте числа строк и follow — `scrollToItem(0)`
  без анимации (рост index-0 строки якорит низ layout'ом).
  Отправка — один `animateScrollToItem(0)` (был стек
  animate+snap — двойной отскок); сессионный pin без clamp;
  `StreamingDock` снова content-sized `heightIn(max=320dp)`.
- Стриминг-текст рендерится markdown сразу (без сырых `**`/```);
  незакрытый fence парсер трактует как код до конца, без потерь.
  Полоса thinking нейтральная (onSurface активный /
  onSurfaceVariant@60% завершён) — жёлтой вспышки нет.
- Карточки: шапка всегда полная, ленивый перенос без висячего
  отступа, грамматика OMP `Icon Name: args meta` (двоеточие+пробел,
  `$ cd … &&` dim-префикс, OMP-формы фактов `case:insensitive`,
  `gitignore:false`, `skip:N`); удалены обе кнопки раскрытия
  (шеврон шапки и inline Show all) и таблетка времени в шапке.
  Обрезка: аргументы и вывод команды — последние 15 строк,
  grep/glob/ast_grep/find — первые 20 совпадений, diff — 40;
  скрытое за строкой `… N earlier lines, showing M of Y` (+ кнопка
  `OpenInNew` → полноэкранный `FullScreenDialog` с полным текстом);
  read и ask-аргументы не режутся.
- Палитра тул-синтаксиса (яркостная шкала OMP) —
  `ToolSyntaxColors` в core/ui, инъекция через
  `LocalToolSyntaxColors` (провайдер `AragentTheme`, без
  захардкоженного дефолта; переопределение
  `AragentTheme(toolSyntaxColors = …)`, настроек пока нет),
  задокументирована в design-patterns.md §17.
- Rust grep: `lines[i].trim()` → `trim_end()` в
  `file_search.rs` — отступы строк сохранены (регресс-тест
  `grep_preserves_leading_indentation_...`).
- Пуш QA-батча 2 (2026-12-25): `6e5c63c1` (фича), `f21f98fe` +
  `8046cb5f` (фикс регресс-теста: `ends_with`), `1b99b998` +
  `069dd9cd` + `8652e6db` (удалён воркфлоу Standalone runtime —
  падал на флейке `task_process_kill`; триггеры всех воркфлоу
  на `main` поправлены). CI на `8652e6db`: Aragent CI success,
  Android APK success, docs-lint success. APK: 54 995 790 B,
  sha256 `87f70f2e…95433af31`, `~/apk/agent-8652e6db/`.
  Ревью: `RevMainDeltaA` APPROVE-WITH-NITS → `RevQaBatch2`
  (reviewer) REQUEST-CHANGES → APPROVE после правок доков/KDoc.

- QA-батч 3 (2026-12-25): `c43648cd` — `FoldVisibility`
  раскрывается только вниз (`expandFrom`/`shrinkTowards = Top`),
  единый `FOLD_DURATION_MS = 220` + `FastOutSlowInEasing` для
  alpha и высоты; из дайджеста убран дублирующий
  `animateContentSize(120)`; `fc9e1be2` — заголовки карточек
  центрируются по вертикали (`Arrangement.Center` /
  `CenterVertically`); `f965471d` — технические диагностики grep
  (`searched first 4 MiB`, `Search limit reached`, `N file(s)
  capped`, `skipped: unreadable`, `Skipped missing paths`,
  `grep timeout`, `grep output truncated`, past-end) скрыты из
  тела/trailer; `No matches found (N file(s) skipped…)` сохраняет
  сообщение без скобок; заголовок skipped по-прежнему из сырого
  trailer; `4fa83285` — упавшие (не benign) инструменты показывают
  ошибку вместо секции вывода (diff/grep/read/primary), убрано
  слово `Changes` (ресурс `tool_changes` удалён), отступ тела
  карточки lg→sm, grep скрывает заголовок единственного файла,
  совпадающего с искомым путём в шапке (`grepPath`,
  `shouldHideGrepGroupHeader`). Ревью `RevFoldA`: REQUEST-CHANGES
  (`tween<Int>` → `IntSize`) → APPROVE; `grep` REQUEST-CHANGES
  (тест, timeout, inline skip) → APPROVE; батч APPROVE-WITH-NITS
  (KDoc поправлены). CI на `4fa83285`: Aragent CI `51774207633`
  success; Android APK `51774207774` упал на известном флейке
  `task_process_kill::sigkill_after_admission_abandons_once_and_does_not_reexecute`
  → `gh run rerun --failed` → success. APK: 54 995 322 B,
  sha256 `4d4195b2…4225f9bf`, `~/apk/agent-4fa83285/`.

- Фолд-компенсация в обратном `LazyColumn` (2026-12-25):
  `4025660b` — `FoldVisibility` переписан на `Layout` с
  пофреймовой высотой/альфой (`withFrameNanos`, 220 мс,
  `FastOutSlowInEasing`) и `FoldScrollCompensation` /
  `LocalFoldScrollCompensation`: раскрытие держит верхнюю кромку
  закреплённой через `dispatchRawDelta` с учётом `roomBelow`
  (минимум 48dp), бюджета consumed-пикселей и вложенных
  `FoldRefundGroup` (refund при сворачивании/`takeAll`,
  `rememberSaveable` для `compensatedPx`); интервалы
  `Arrangement.spacedBy` убраны из карточки и перенесены в тело
  фолда; `AgentChatScreen` предоставляет компенсацию из
  `remember(listState, state.sessionId)`, `follow=false` при
  раскрытии. Ревью `RevFoldA` — APPROVE. `6366c9ae` — фикс
  компиляции (`CompositionLocalProvider` импорт, видимость
  `FoldRefundGroup.Entry`). CI на `6366c9ae`: Aragent CI
  `51789151549` success, Android APK `51789151452` success
  (APK не скачивался — перекрыт следующим батчем).

- Отложенный пакет L1/L2/L3/L11 + UI-аудит (2026-12-25):
  `f9626330f5` engine (rewind `RewindTracker`, compaction guard,
  sanitize/history, todo target validation, `bash_command_with_cwd`
  subshell, single-pass truncate, folds/diff/domain, tool argument
  fixes, L3b tests), `058727dea8` pi-shell (cancel lost-wakeup и
  compare-exchange, policy quoting/wrapper, env fallback, output
  buffer reuse, dead-state `x`, minimizer feature gate),
  `7269cef38c` aragent-android (non-blocking `ChannelSink` +
  `bridge.overflow`, `PendingGate`, approval/ask emit вне
  pending-lock, sanitized log, store temp/atomic fixes, eval magic
  deny + runner encoding/bash/`_magic_who`, dead eval session/types,
  SSE single parse, router caches, web_search hardening),
  `583bc56ce6` Android UI (ModelPicker prefs/scroll gate, TableBlock
  expand affordance, markdown/footer/WebView cleanup, edge-to-edge/
  strings, regex/formatter/tool presentation). Документы:
  `f590c2a211`. Ревью `RevDeferredBatch1` — APPROVE после двух
  проходов; security audit `SecurityAuditBatch` (independent) —
  3 findings: escape-cost mismatch `domain.rs` fixed `38458edb`,
  test-only `retained_count` restored `ad00b524`, control-event drop
  under backlog accepted documented fail-closed residual (Wave A).
  Overflow/session.status доработка: `6ae3f62619` read-only
  `session.status` RPC, `7f33e820b9` Kotlin marker/resync + status
  probe + helper tests, `ProtocolDtos.kt` regenerated; review
  APPROVE-WITH-NITS (residual nits: bound probe timeout, explicit
  active/match flag, accepted-events liveness). CI-фиксы: `05493691`
  stream delta pattern/eval schema test, `1cb12b38` non-boolean
  status, `19803166` `booleanOrNull` import, `7857cde3` pi-shell
  pin binding, `7f9fa87e` SSE wire structs, `db57deb6`/`fa643856`/
  `23081d4b` docs, `443716d2` multi-thread gate tests.
  Exact-SHA `443716d25d`: Aragent CI `51802684050` success, Android
  APK `51802683994` success. APK: 54 756 642 B, sha256
  `6b820da95d60acfe8122f8ca3ee30f8434d68c009b38858d6c2b1f577d4f5aa3`,
  `~/apk/agent-443716d2/`; manifest + `libarm64-v8a` native libs +
  `python314.zip` verified. Решения D1 B+/D4 strict v1/D2-D3
  временные baseline, старые сессии без совместимости, prelude split
  и шесть швов — `docs/archive/consolidated-audit-and-research.md`
  §10, план волн —
  `docs/archive/deferred-implementation-plan.md` (self-review
  PlannerGlobalPlan).

- Пакет Wave A1/A0 + D1 B+ / D2-D3 брифы (2026-12-25):
  `be01293d` + `ca641406` eval-kernel prelude split
  (`prelude_core.py`/`prelude_bridge.py`, `languages.rs`, `kernel.rs`,
  `port.rs`: runtime-гейт `PI_TOOL_BRIDGE_URL`, merged child env в
  startup-вызовах, `bridge_prelude_enabled`, runtime-тесты present/
  absent/blank + startup env, PATH-safe fake shell); `9e496bc4` +
  `34f931c4` + `04cbf42b` A0 (`bridge.rs` bounded EventQueue reserve
  64 control-слотов, non-blocking `emit`, exported `parcel_cost`,
  `session.status` read-only fingerprint + engine 2s timeout,
  `AgentChatViewModel` resync/pending fence + `overflowProbeEligible`
  и acceptance-предикаты с тестами); `e41fce3b` + `34f931c4` B2
  (`:core:router-bridge` выделен из agent-app/native, `RouterClient`
  переписан на HandlerThread + CompletableDeferred, C launcher/CI
  пути перенесены, `build-aragent-lib` удалён); `2c1c06c0` +
  `ba33069b` + `5066e68f` + `2ce6b9e7` D2/D3 decision briefs и
  согласование плана A1/D3 anchors. Ревью: `RevWaveA1Prelude` —
  APPROVE после fix delta; `RevWaveB2B3` — APPROVE после anchor
  refresh; `RevWaveA0Bridge` — APPROVE-WITH-NITS (KDoc spacing nits,
  unreachable suppression combo note; non-blocking). Аудит/план:
  `docs/archive/consolidated-audit-and-research.md`,
  `docs/archive/deferred-implementation-plan.md`. CI: первый push
  `88079e4a` упал на `Android JVM unit tests`
  (`sessionStatusMissingOrMalformedSignalIsInconclusive` — строковые
  JSON-булевы принимались за true); исправлено `fdacf6cf` (строгий
  `strictBooleanField` для `active`/`matched`/`running`). Exact-SHA
  `fdacf6cf`: Aragent CI `51810996957` success, Android APK
  `51810996942` success. APK: `~/apk/agent-fdacf6cf/agent-app-release.apk`,
  54 754 318 B, sha256
  `40e6108d9b72991a6a8677f4f9c8647af413d297368570eeb2acc622a5b99582`
  (sidecar совпал; `lib/arm64-v8a/*.so`, `python314.zip`,
  `AndroidManifest.xml` проверены).

- Пакет Wave A2–A7 / UI / CI / B1 / L10a (2026-12-25):
  `41abe62b`+`35911958` (A2 bounded-канал eval-kernel + teardown/sweeper),
  `135a974e` (A4/L6 типизированный Shell cwd), `5b724aec`+`3adfceac`+
  `78456e91` (A6 token-aware magic scanner + `Policy::denial_hint`),
  `26bc6df4`+`b1cd1745` (A3 `spawn_blocking` store/staging + SSE/тест
  таймаута), `e7f2b302`+`348b5742`+`fc2f80f7` (A7/D3 временный baseline
  1-based read offset, `path:10-20`, prelude/UI синхронизация),
  `84589c6a`+`42803c9a` (L8 стабильность Compose, IO prefs, spinner),
  `7b881a78` (L11a SSE single parser, image cache TTL, dead weight),
  `5d59f7f2`+`fdca5863` (C1a Kotlin: удалены `replayTimeline` и
  bare-array fallback), `cecc7ba6`+`967a04d7`+`86a0dd3e` (CI: py_compile,
  Rust report-only fmt/clippy, Android report-only lint, transform тесты),
  `687d4fc3` (B1/D4 strict v1: `deny_unknown_fields` всех Params +
  `Attachment`/`AskAnswer`, обязательный `Tool::validate`, 8 top-level +
  4 nested closed schemas, тесты), `70fa3d5a` (L10a kotlinx.serialization
  parser cutover), `2aa2022f` (исправлен SSE usage-тест). Ревью:
  A3/A7/L8/CI/2aa2022f APPROVE, L11a/C1a Kotlin/B1/L10a
  APPROVE-WITH-NITS. Остаточные: `session.list`/`models.list` без Params
  (документировано в `gen-protocol-dto.py`), `Attachment` strict-риск,
  prelude read inline smoke не оформлен отдельным Python-тестом.
  Аудит/план: `docs/archive/deferred-implementation-plan.md`.
  CI: `fdca5863` упал на одном SSE-тесте (`51816560080`), исправлен
  `2aa2022f`; `008b561d` упал на Android JVM compile
  (`ToolPresentation.kt:80` `mapValues` на Set), исправлен `5d5685dc`
  (`entries.associate`). Exact-SHA `5d5685dc`: Aragent CI `51818832610`
  success, Android APK `51818832613` success; APK
  `~/apk/agent-5d5685dc/agent-app-release.apk`, 54 733 542 B, sha256
  `a6530a959f6febab6d6f4fac6b6f481801eb08f619815a8fc0909acaef817412`
  (sidecar совпал; native libs + `python314.zip` проверены).

- Пакет C1a Rust P1 + L9a (2026-12-25, локально, готов к push):
  `4e8f6c29` (C1a Rust P1: удалены `salvage_journal`/
  `heal_header_file`/`salvage_header_value`, строгий отказ open на
  corrupt/unsupported без перезаписи, `SessionMeta.corrupt: bool`,
  `corrupt_summary` без healing, тесты legacy/v2/torn/meta;
  `RevWaveC1aRust` APPROVE), `85acf16a`+`69fdac0b`+`3fddddd6` (L9a:
  нейтральные поверхности/LeftStripe/state-color, `Local*` токены,
  единые `Formatters.kt` с кэшированным `DateTimeFormatter` и
  исправленной binary `formatSessionSize` B/KB/MB/GB, ресурсы EN/RU,
  `formatSessionTime`/`formatSessionSize` тесты, выравнивание
  дизайн-доки; `RevWaveCL9a` APPROVE-WITH-NITS, nit локали теста
  исправлен `3fddddd6`). Exact-SHA `fb7d0838`: Aragent CI `51822719423`
  success (включая Rust fmt/clippy job), Android APK `51822719413`
  success, docs-lint `51822719496` success; APK
  `~/apk/agent-fb7d0838/agent-app-release.apk`, 54 736 350 B, sha256
  `cdc0b013ec30b199144c7c825e75946387d0dc274983675cbb8f44e242391ffd`
  (sidecar совпал; native libs + `python314.zip` проверены).
  `56637637` (L9b: `drawBehind`-полоса заменена `LeftStripe` overlay,
  `InlineApprovalRow` кнопки как `ApprovalCard`) — `RevWaveCL9b`
  APPROVE; push `83f7addd` (L9b + docs): Aragent CI `51824098674`
  success, Android APK `51824098709` success, docs-lint `51824098654`
  success; APK sha verification rolled into next push. C1b-1
  `4f31493b`/`6d921196`/`776e194c` — `RevWaveC1b1` APPROVE после P0 fix
  (`ToolPolicy::Clone` snapshot, удалён unused re-export, KDoc);
  `PolicyConfig` overrides под `RwLock`, `HistoryEntry`/`parent_seq`,
  `SESSION_HEADER_VERSION = 2`, `ToolContext` trim, модули `pub(crate)`;
  `ModelRequest.messages` остаётся owned-снимком (отложено). L10b Slice A
  `a509e167`/`7dbb6484` — `RevWaveCL10b` APPROVE: чистый
  `ToolRendererRegistry` ведёт card/digest/context классификацию, generic
  fallback/`xd://`/uppercase сохранены, content synthesis и legacy
  `feature/chat` не тронуты. Scout PASS 2 C1c/C1d готов. Push
  `7cf35f6b` (C1b-1 + L10b + docs): exact-SHA Aragent CI
  `51826045879` success (включая Rust fmt/clippy, host tests, Android
  JVM), Android APK `51826045909` success, docs-lint `51826045865`
  success; APK `~/apk/agent-7cf35f6b/agent-app-release.apk`, 54 737 514
  B, sha256 `d2c217809219002ee67ddf311c35edaa864027c68bd1731f581dae493e4df42f`
  (sidecar совпал; native libs + `python314.zip` проверены).
  2026-12-26: решения D2=A (финал), D3=C (финал), C1c/C1d/C1b-2b
  одобрены; briefs и план обновлены. Pushed and verified through
  `8e36be0b`: C1c WorkspaceManager `ec7ba5f6`/`76521891`
  (`RevWaveC1cWorkspace` APPROVE после P0 фикса закрывающей скобки trait;
  canonical path + strict allowlist, canonical header на create, legacy
  `"default"` reject на open, bounded 4-bundle LRU, bundle-порты/eval
  kernel, backend-only); C1b-2b similar `abacbb53`/`85362732`/`9e8d257b`
  (`RevWaveC1b2Similar` APPROVE-WITH-NITS; bounded Myers golden tests);
  D2 final tabular `8a2125ec` (`RevWaveD2Final` APPROVE; Rust/Python
  таблицы совпадают, hint/token-aware сохранены); C1d ModelSeams
  `ca4527dc` (`RevWaveC1dSeams` APPROVE-WITH-NITS: complete_oneshot,
  optional prompt fields/validation, провода только при Some, 400
  non-retry, DTO regen, btw исключён); diff hunk ellipsis
  `ced693d5`/`3c861e24` (`RevWaveDiffEllipsis` APPROVE после фиксов:
  `…` между ханками, counted cap, Android parser/dedupe); journal
  durability `54a24a4f`/`8e36be0b` (`RevWaveJournalFlush` APPROVE-WITH-
  NITS→APPROVE: await Tokio AsyncWriteExt::flush после write_all, no
  fsync, rollback on error; fixes intermittent store tests). Intermediate
  CI failures (`517ced05`/`5f5579ba`/`3c861e24`) were diff golden/fixture
  borrow + store test visibility; exact-SHA `8e36be0b`: Aragent CI
  `51913980432` success; Android APK `51913980479` success on attempt 2
  (attempt 1 only known flaky `task_process_kill::sigkill_after_admission...`);
  APK `~/apk/agent-8e36be0b/agent-app-release.apk`, 54 801 098 B, sha256
  `650c39931adf7300b50d7b68f538bd0eba43414bf57e1e02343dbdaae686d889`
  (sidecar совпал; native libs + `python314.zip` проверены). Reviewed
  locally, next push: C1b-2a `bf6c99f4`/`80787d16` (`RevWaveC1b2a`
  APPROVE-WITH-NITS: Tool::summarize seam, 20-case + boundary caps,
  TypedTool split to tracked C1b-2c DEFERRED); C8/L11a `c6559ec5`
  (`RevWaveC8L11a` APPROVE-WITH-NITS: decoded attachment TTL + oldest
  eviction; image_cache уже bounded; eval dead items blocked
  kernel.rs/port.rs); C4 `a7ab840b` (`RevWaveC4` APPROVE-WITH-NITS:
  LocalToolPresentations reuse, remembered derivations, @Immutable audit).
  Pushed and verified through `492f340d` (C1b-2a/C8/L11a/C4): Aragent CI
  `51916108447` success, Android APK `51916108458` success, docs-lint
  `51916108495` success; APK `~/apk/agent-492f340d/agent-app-release.apk`,
  54 802 462 B, sha256
  `f44fa5fd8c300b6807917ca897947642de21d46733d5267de77398ec7754d916`
  (sidecar matched). Reviewed locally, next push: C6 `8fbea7c5`
  (`RevWaveC6` APPROVE: stripeAwareShape moved to core.ui, unused tinted
  tokens removed, Router busy warning, exact token reads, legacy compat
  intact); C8 eval-kernel dead `06e25083` (`RevWaveC8EvalDead` APPROVE:
  dead stdin_requested/execution_count/UnknownLanguage removed,
  KernelFrame kept, frozen pi-agent untouched); C2 Typed IPC `46661fb1`
  + fix `3b69663a` (`RevWaveC2` REQUEST-CHANGES→APPROVE after P0 zero-field
  object, P1 test type args, P2 tolerant `TimelineItemListSerializer`
  with unknown-kind regression; residuals live-event→C3, legacy alias
  tolerance, silent skip). C3 thin ViewModel `369de2b1` + fixes
  `a471a60c`/`242c61b7` (`RevWaveC3` REQUEST-CHANGES→APPROVE-WITH-NITS:
  thin units extracted with API parity, decode import and projector test
  fixed). Push `822561b1..242c61b7` initially failed CI on C2 compile/tests
  (`51918761626`, `51921250840`) and was fixed in `d5c8c05a`; exact-SHA
  `d5c8c05a` green: Aragent CI `51963238198`, APK `51963238279`. Container
  planner `PlanChatContainers` implemented through `9fea897f`..`171dadd7`
  (see `docs/status/chat-containers-unification.md` §2). Previously
  pushed batch 2026-12-26 (`8fbea7c5`, `06e25083`, `46661fb1`, `3b69663a`
  + docs) failed CI on C2 compile issues, partly fixed in `a471a60c`;
  final compile fix `d5c8c05a` (above).
  Interactive container prototype + stripe palette landed (`d8a9f365`,
  `8c0f144d`, `d76979f4`, `aa3ac465`; docs-lint `51962935461` success).
  UI conformance batch `733cfea6` (Ask custom option), `4d372d46` (stripes)
  with fixes `72ef6c1b`/`1ebd5d71`/`67152f5d`/`67afa32c`, `e9eeddbe`
  (list-child cards + Ask read-only custom label), backend `04c465c8`
  (Ask formatter preserves selected+custom). Reviews: RevUiAskCustom
  APPROVE-WITH-NITS, RevUiStripeThinkingDigest APPROVE-WITH-NITS,
  RevUiToolListChild APPROVE (after P1/P2 fixes), RevBackendAskFormatter
  APPROVE-WITH-NITS. Local UI/docs/lint batch after `d8a9f365`:
  `e6e46d37` AskOptionRow, `0a36edd1` Ask spacing, `3f5261c7`/`38a75d78`
  stripe primitive + token inset (RevUiStripeUnification correct),
  `3fe7275f` details facts in read/edit headers, `fdd975a2` agent text
  bare block (RevUiAgentText PASS), `dabab6af`/`95183004`/`61e74085`
  report-only Kotlin ktlint JAR + detekt CI (RevCiKotlinLint correct),
  `ee869016` approval preview block stack, `ef5e8fc5` Ask label regression
  tests, `171dadd7` read header count from resolved `readTargets` +
  approval/staged rail fixes (RevUiFixesApprovalStaged APPROVE),
  `bbe346d8` L10b remainder (RevL10bRemainder APPROVE). Exact-SHA
  `67afa32c` green: Aragent CI `51965494154`, Android APK `51965494132`,
  docs-lint `51965494139`. Local C4b UI/DataStore seam `7a98f440` +
  review fixes `7306be09` (RevC4bUiDataStore APPROVE-WITH-NITS: corruption
  handlers, generation fence, credential ordering, model-picker write
  scope; P3 migration integration test residual), docs sync + C8 dead
  helpers `c9c2ba87`, DataStore test import fix `51844d52`. Exact-SHA
  `51844d52` green: Aragent CI `51980549124`, Android APK `51980549151`,
  docs-lint `51980027641` on `04363151`; APK artifact
  `~/apk/agent-51844d52/agent-app-release.apk` (54,989,937 B, sha256
  `a4c52ca30e93161a76ce3339b3580466311e41e8f544b493597d7b94d7fc932d`
  verified).
- **2026-12-27.** UI-батч `e15c346c` (плоские тела тул-карточек с
  прямыми рельсами, thinking italic/preview/height, streaming-фиксы
  footer/context/todo, Ask hint/drafts/IME, ModelPicker insets, diff
  line numbering/apply_patch Add parsing, staged ast_edit accent,
  нормализация/локализация шапок, viewer gating, digest auto-expand,
  multi-file diff default expanded; ревью-вердикты —
  `review-registry.md`). Exact-SHA `e15c346c` зелёный на прежнем
  Android APK workflow `51998238756`; APK
  `~/apk/agent-e15c346c/agent-app-release.apk` sha256
  `21fa5f18fe031fa70eaafea42ff6171bad65688c2ae0b868dab1b56e7e74f979`.
  Формат/стиль: nightly rustfmt по `crates/aragent-engine/{diff.rs,
  engine.rs,tools/apply_patch.rs}` (`52cb0c5b`), `.editorconfig`
  (`e8089452`, refined `71868ec3`; ktlint `intellij_idea`, Rust tabs,
  Markdown trailing spaces). CI-консолидация: `agent-ci.yml` влит в
  `android-apk.yml` (`6d960ad1`, `3610ec69`) — один workflow на `main`;
  `76021cbe` обновил README/versions.env. Single-workflow прогон
  `android-apk.yml` на `76021cbe` зелёный (`52000307986`, docs-lint
  `52000308009`); APK `~/apk/agent-76021cbe/agent-app-release.apk`
  (55,008,601 B, sha256
  `d4891f424c8084902f83763f8907bff158ed03e3b444534db545eb0309752c35`).

- **2026-12-27 (PR 2.3 local + решения до merge).** Локально на `main`:
  `atomic_write` (`2cf4825d`/`7247eb86`), PR 2.3 engine v1
  (`bd3870a9`), OMP-compatible xxh32 + rollback POSIX mode
  (`d444a7206f`), UI hashline test (`c9a759b8c5`), docs sync
  (`38cd293c87`, `fc3235fdbd`, `a6053eae3c`); review/push pending.
  Reuse-First Gate применён и зафиксирован как постоянное правило
  Waves 2–4 (>150 LOC): перед нетривиальной подсистемой проверять
  готовый Rust-крейт/модуль OMP и чистые алгоритмы `crates/pi-agent`,
  MIT/совместимый донор вендорить/портировать с тестами, с нуля — только
  по доказанной несовместимости с явным согласованием. Решение по
  hashline — Option B, полный порт OMP TS `@oh-my-pi/hashline` 18.1.5
  (`omp2` — refinement cross-check; официальный OMP `v19.8.14`
  `b5d5c078…` — Rust-rewrite reference) в `edit_core`: payload BOM
  strip, single-pass `stripHashlinePrefixes`, lenient parser, 40-line/
  512-column seen-line guard, block ops через одобренную зависимость
  `pi-ast` (`pi_ast::block::block_range_at`), recovery remap,
  per-session clipboard-регистры, stale-tag diagnostics, upstream
  vectors; v1 `PUT >0` удалён (`<1` head); `enforce_seen_lines=true`
  fail-closed явной ошибкой до PR 2.5; `edit_variants` — до паритета с
  донором; атрибуция — root LICENSE (три держателя MIT) + per-file
  headers + `THIRD-PARTY-NOTICES.txt`. UI polish 2026-12-27 (все четыре
  угла Output/Diff 8dp + padding 10×8dp, `BlockMaxHeight=300dp`, Read
  viewer всегда + overflow для остальных с badge backdrop, заголовки без
  двоеточия, `xd resolve`/`xd reject`, unified display names, plain
  write + line count, staged chip вместо output-рейла, без оранжевой
  полосы, compact gutter `+N`/`-N`, two-column grep/AstGrep, segment
  ellipsis, mono 11.5–12sp/16.5sp, Thinking italic muted, facts после
  args, dedupe AstEdit stats, sync-icon без overlap, Markdown prose
  non-bold + inline-code pills, expanded Input wrap, gap 6dp,
  стабильный contentPadding/FAB) — in progress одним агентским
  проходом, не landed. Детали: `status/omp-hashline-reuse-decision.md`,
  `status/unified-continuation-plan.md`,
  `status/chat-containers-unification.md` §1, `archive/pr15-pr23-implementation-summary.md`.
- **2026-12-27 (PR 2.4 local).** Локально на `main` реализован диапазон
  `cb93ba5d..665ef4ecee`: HookPipeline mutator/gate split, TTSR
  `ttsr_injection`+step refund, `ErrorCode::ContextOverflow`,
  `StagingStore` cap-4/generation + D7 stop-on-stale + removal of
  `ast_edit {op}`, compaction RAII/`fast_model`/4096/halving×2,
  hashline tails ROW_CAP-80/wide-indent-verified.
  Final review и exact-SHA CI — pending; run-id не записан, не
  бэкфиллить из PR 2.3 runs. PR 2.5 не начат.
- **2026-12-29 (Phase 1 + docs consolidation).** Legacy-стек удалён
  (`3e8f5537`); один канонический forward-план
  (`status/unified-continuation-plan.md`, Фаза 2 — только после
  подтверждения владельца); датированные аудиты/RFC/scout-verbatim
  перенесены в `docs/archive/`; `check-docs.py` теперь проверяет
  supersession-метаданные, когерентность жизненного цикла, дубли
  индексных строк и запрет root-`*.md` вне `docs/`. §§1–13 выше
  сохраняют свои даты; текущие факты — код/тесты и этот §14.
- **2026-12-30 (ATT-19..22 + docs-sync).** Дополнения 2–5 приземлены;
  журнал §14 далее не ведётся как второй реестр фактов — single source
  фактов исполнения: `../status/plan-execution-state.md`, отклонений
  от §§1–13 — `PLAN.md` Supplement 2–5.

Связанные документы:
[минимальный агент](../archive/minimal-agent-router.md),
слоистая архитектура (архив вне git: `docs/architecture/native-android-agent-architecture.md`),
[решения D04/D50](../decisions/architecture-decisions.md).
