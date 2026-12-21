---
title: "Реализация минимального агента с роутером (`mini-agent`): минимальные движения"
kind: architecture
status: draft
date: 2026-12-21
updated: 2026-12-21
domain: core
---

# Реализация `mini-agent` с минимальными движениями

Документ описывает, как реализовать v0 из
[минимального агента](minimal-agent-router.md), не удаляя, не перемещая и не ломая
существующий код. Всё новое добавляется отдельными единицами; старое остаётся в репозитории
как есть и просто **не подключается** к новой сборке.

## 1. Принцип изменений

| Что | Решение | Почему |
|---|---|---|
| Старые крейты `crates/aragent`, `crates/pi-agent`, `crates/aragent-jni`, `crates/pi-*` | Не трогать, не удалять, не переименовывать; не включать в граф зависимостей новых крейтов | Минимум движений и нулевой риск регрессий старого APK |
| Старые Android-модули `:app`, `:feature:*`, `:core:data`, `:core:native` | Не трогать; новая app-сборка их не подключает | Реализация старого агента и его сервисы не попадают в новый APK |
| Новый Rust-код | Два новых члена существующего Cargo workspace: `crates/mini-agent` и `crates/mini-agent-jni` | Не создавать отдельный workspace; переиспользовать `Cargo.toml`/`Cargo.lock`/CI-профиль |
| Новый Android-код | Один новый модуль `android/mini-app` (`dev.aragent.mini`) в существующем Gradle-проекте | Переиспользовать Gradle wrapper, version catalog, `compileSdk`, `:core:ui` |
| Роутер | Использовать существующий `router-android`/`librouter.so` без изменений | Отдельный процесс; Go-код не связывать с Rust |
| Небольшие router-классы Kotlin (`RouterJni`, `RouterService`, `RouterClient`, `RouterIpc`, `NativeLog`) | Скопировать в `mini-app` (с сохранением JNI-пакета `dev.aragent.core.nativebridge`), оригиналы не перемещать | JNI-символы `librouter.so` привязаны к имени пакета/класса; копия изолирует новый APK от `:core:native` |
| Существующие файлы, которые всё же меняются | Только подключение нового: `Cargo.toml` (members), `Cargo.lock`, `android/settings.gradle.kts` (`include(":mini-app")`), `.github/workflows/android-apk.yml` (мини-джобы/шаги) | Минимальный diff в общих точках |

Новых внешних зависимостей в v0 не добавляется: используются уже объявленные workspace-крейты
(`serde`, `serde_json`, `tokio`, `reqwest`, `futures`, `thiserror`, `libc`, `jni`) и уже
подключённые Android-библиотеки Compose/Lifecycle/Coroutines/Serialization. ID генерируются из
времени/pid/атомарного счётчика (без `ulid`/`rand`).

## 2. Изменения существующих файлов (исчерпывающий список)

1. `Cargo.toml`: добавить в `members` пути `crates/mini-agent`, `crates/mini-agent-jni`.
   Остальные члены оставить как есть.
2. `Cargo.lock`: обновить только записи новых пакетов (генерируется Cargo при первой сборке; новых
   версий внешних зависимостей нет).
3. `android/settings.gradle.kts`: добавить `include(":mini-app")`. Существующие include не
   менять.
4. `.github/workflows/android-apk.yml`: добавить сборку `mini-agent-jni`, upload
   `libminiagent.so` и отдельную джобу `mini-apk` (см. §10). Существующие джобы и `:app` не
   ломать.
5. Документация: эта страница и запись в worklog; код старых модулей не редактируется.

Никаких удалений и перемещений файлов нет. `git status` для старой части должен показывать только
перечисленные строки.

## 3. Rust-часть: файлы и ответственность

### 3.1 `crates/mini-agent/` (L0–L2, без I/O и Android)

```text
crates/mini-agent/Cargo.toml        serde, serde_json, thiserror, tokio (mpsc/select only)
src/lib.rs                          публичные модули; реэкспорт ключевых типов
src/domain.rs                       SessionId/EventId/TurnId, Message, ToolCall, ToolResult,
                                    TurnStatus, ErrorCode, TurnError
src/ports.rs                        async traits: SessionLog, SessionWriter, WorkspacePort,
                                    ShellPort, ModelGateway, ApprovalPort, PolicyPort, EventSink
src/policy.rs                       default policy: allow read; write/edit/bash по D04 + ask
                                    override; deny>ask>allow; approval request типизирован
src/protocol.rs                     WireCommand/WireResponse/WireEvent + JSON-схема v=1
src/engine.rs                       SessionActor + AppHost: один активный actor, turn-loop,
                                    команды, отмена, approval routing, recovery-проекция
tests/engine.rs                     fake ports: порядок событий, cancel, policy, prompt_id,
                                    max_steps, interrupted tool, switch/delete
```

Правила внутри крейта:

- `domain.rs`, `policy.rs`, `ports.rs` не импортируют `tokio`/`serde_json::to_value`-детали
  хоста и не знают путь/HTTP/Android.
- `engine.rs` допускает `tokio` только для `mpsc`/`select!` и `async` orchestration, но
  работает только через порты; адаптеры в тестах — in-memory.
- `protocol.rs` содержит только типы/сериализацию; сам транспорт (JNI callback или NDJSON CLI
  для тестов) задаётся снаружи.

### 3.2 `crates/mini-agent-jni/` (L3/L4)

```text
crates/mini-agent-jni/Cargo.toml    mini-agent, tokio, reqwest, futures, serde_json, libc,
                                    thiserror, jni (cfg unix/android)
src/lib.rs                          модули; pub use bridge::Bridge
src/store.rs                        JsonlSessionStore: list/open_writer/replay/delete,
                                    SessionWriter, flock-lease, fsync, partial-tail recovery
src/workspace.rs                    AppPrivateWorkspace: root guard, path normalization,
                                    symlink check, read/write/edit, atomic write
src/shell.rs                        AndroidShell: /system/bin/sh -c, env cleanup, output cap,
                                    process group kill, timeout/cancel
src/router.rs                       RouterModelGateway: reqwest loopback client, SSE parser,
                                    error mapping, no redirect/proxy/retry
src/approval.rs                     ApprovalQueue/oneshot + foreground gate (DeniedUnattended)
src/bridge.rs                       pure-Rust host bridge (no JNI): init/send_command/
                                    set_foreground_active/shutdown; protocol dispatch + sink queue
src/jni.rs                          #[cfg(target_os = "android")] JNI methods for
                                    dev.aragent.mini.MiniAgentJni; catch_unwind, redaction
tests/store.rs, tests/workspace.rs, tests/router.rs, tests/bridge.rs
```

`crates/mini-agent-jni` must not depend on `aragent`, `pi-agent`, `pi-*` or `aragent-jni`.
`Cargo.toml` для Android содержит `[lib] name = "miniagent", crate-type = ["cdylib", "rlib"]`,
чтобы CI получал `libminiagent.so`; для desktop-тестов `rlib` достаточно.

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
- `turn.prompt` — только в idle; идемпотентность по `prompt_id` в пределах истории сессии:
  повтор с тем же текстом возвращает существующий `turn_id` (в том числе пока turn ещё
  выполняется), другой текст — `Conflict`; зарегистрированный prompt восстанавливается из
  журнала. Повторный `turn.prompt` без известного `prompt_id`, пока turn активен, — `Conflict`;
- `session.open` возвращает `session`, `interrupted_calls` (незавершённые `call_id`) и
  `interrupted_turns` (turn без terminal-события); UI показывает их без автоповтора.

### 3.4 Turn и tool-цикл

1. Проверить idle, `prompt_id`, лимиты; записать `user.message`.
2. Собрать историю для модели: system prompt из конфига + durable-сообщения; для
   незавершённых tool_calls из восстановленного журнала добавить **в запрос**, не в журнал,
   синтетические `tool`-сообщения `interrupted before execution; not retried` (иначе
   OpenAI-совместимый провайдер отклонит историю с assistant.tool_calls без tool result).
3. `RouterModelGateway::stream` → дельты в transient `assistant.delta`; накопить текст и
   `tool_calls` по `index`; по `[DONE]` записать `assistant.message`.
4. Нет tool_calls — `turn.finished { completed }`.
5. Для каждого tool_call по порядку: проверить имя, только известные ключи и типы/лимиты
   аргументов **до** policy/approval; policy; при `ask` запросить approval; выполнить; записать
   `tool.result` (успех или `ok:false` с каноническим кодом); следующая итерация модели.
6. `max_steps` (по умолчанию 8) → `turn.finished { failed, reason: "max_steps" }`; ошибка
   провайдера → `turn.finished { failed, code/message }`; cancel → убить процесс группы,
   записать `Cancelled` для незавершённых tool_call’ов и `turn.finished { cancelled }`.

Любой сбой до `turn.finished` оставляет открытый turn; при следующем `open` он показывается как
прерванный. Автоматического prompt/continue/retry нет.

## 4. Хранилище, workspace, shell, router — конкретные решения

### 4.1 JSONL и пути

- Каталоги: `<filesDir>/mini/sessions/` и `<filesDir>/mini/workspaces/default/`; создаются с
  правами `0700`, файлы — `0600`.
- Формат и пять типов событий — как в [дизайне](minimal-agent-router.md#42-jsonl-журнал);
  заголовок один, `seq` с 1 без разрывов.
- Запись события: одна строка JSON + `\n`; `write_all` + `sync_data` (в v0 допустимо
  `sync_data` на каждое событие; групповой commit — открытый вопрос для оптимизации позже).
- При ошибке append/sync writer откатывает файл к прежнему размеру (`set_len` + `sync_data`);
  если откат не удался, writer помечается poisoned и последующие append возвращают `Internal`.
  Журнал ограничен размером (32 МиБ); превышение — `Conflict`.
- `list` не читает `.db`, старые `sessions.db`/`.jsonl` с `:` в имени не трогает.

### 4.2 Workspace

- `WorkspacePort` принимает только относительный путь; запрещены `..`, абсолютный путь, NUL,
  выход за root после `canonicalize`. Root canonicalize’ится при открытии.
- Для существующего файла `canonicalize` обязан начинаться с canonical root; для нового —
  проверяется canonical родительского каталога и отсутствие symlink-компонентов.
- `read`: UTF-8, опциональные `offset`/`limit` строк; ошибка при превышении лимитов.
- `write`: temp-файл в том же каталоге (`.<name>.tmp-<nonce>`), запись, `fsync`, `rename`,
  `fsync` каталога; при ошибке temp удаляется.
- `edit`: ровно одно вхождение `old`; 0 или >1 — `InvalidRequest` без записи; затем атомарная
  запись как у `write`.

### 4.3 Shell (`bash`)

- Запуск `/system/bin/sh -c <command>` с `cwd = workspace/default`, `env_clear()` +
  только безопасные `PATH=/system/bin:/system/xbin:/vendor/bin`, `HOME=<workspace>`,
  `TMPDIR=<workspace>/.tmp`; никаких ключей/конфигов из процесса.
- Дочерний процесс в новой группе (`setsid`/process group); при timeout/cancel — `kill(-pgid,
  SIGKILL)` и ожидание. Таймаут по умолчанию 30 с.
- stdout/stderr читаются ограниченно общим атомарным бюджетом (256 KiB суммарно); превышение
  обрезает вывод и возвращает `truncated: true` + `ok:false`/предупреждение по контракту;
  память не растёт. После kill/timeout reader-задачи ограничены grace-таймаутом и aborted.
- Числовой код возврата ≠ 0 → `ok:false` с `code="CommandFailed"` и обрезанным stderr; это не
  panic и не внутренняя ошибка.
- Проверка наличия `/system/bin/sh` при инициализации; иначе `UnsupportedCapability`.

### 4.4 RouterModelGateway

- URL только loopback (`127.0.0.0/8`, `::1`, `localhost`), и для `http`, и для `https`; без
  credentials/query/fragment; путь `/v1/chat/completions`; redirects отключены, proxy environment
  не используется.
- Запрос: `model` из конфига, `messages` (system prompt + durable history), `tools` (OpenAI
  function schema для 4 tools), `tool_choice: "auto"`, `stream: true`; заголовок
  `Authorization: Bearer <key>`.
- Таймауты: connect/response headers 10/30 с, idle-ожидание SSE-чанка 60 с, список моделей 30 с;
  таймаут маппится в `Timeout`.
- SSE-парсер: события по пустой строке, multi-line `data:`, поля `choices[].delta.content` и
  `delta.tool_calls[]` (сборка по `index`, id/name/arguments), `[DONE]`; неизвестные/битые кадры —
  `Protocol`; лимиты буфера/размера (4 МиБ) защищают память.
- `/v1/models`: только `GET /v1/models`; тело ограничено 4 МиБ; возвращаются ID в порядке
  роутера без сортировки/фильтрации/дедупликации (весь ответ — данные модели).
- Ошибки: 401/403 → `AuthRejected`; 429 → `RateLimited`; 4xx → `InvalidRequest`; 5xx/сетевые →
  `Unavailable`/`Network`; таймаут → `Timeout`, HTTP 408 → `Timeout`. Retry/fallback отсутствуют
  (только новое действие пользователя).
- Ключ и URL редактируются на выходе; в лог/события не попадают.

### 4.5 Policy/approval

- `PolicyPort` возвращает `Allow | Ask | Deny`; порядок `deny > ask > allow`.
- v0 default: `read=Allow`; `write/edit/bash=Ask` (выбрано пользователем, 2026-12-21);
  `Ask` без активного UI/после фона → немедленный отказ (`Denied`/fail-closed).
- `ApprovalQueue` хранит `request_id → oneshot`; `approval.respond` одноразовый; неизвестный/
  устаревший id → `NotFound`; ошибка не превращается в успех. При `set_foreground(false)` все
  ожидающие запросы немедленно завершаются отказом.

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
{"v":1,"kind":"event","type":"approval.requested","request_id":"...","session_id":"...","call_id":"...","tool":"bash","summary":"..."}
```

Durable-события (`assistant.message`, `tool.result`, `turn.finished`) дополнительно несут
`seq`; transient (`assistant.delta`, `tool.started`, `approval.requested`) — без `seq`.
Методы/ошибки — строго из дизайна (`session.list/create/open/delete`, `turn.prompt/cancel`,
`approval.respond`; `InvalidRequest`, `NotFound`, `Conflict`, `Cancelled`, `Timeout`, `Network`,
`AuthRejected`, `RateLimited`, `Unavailable`, `Denied`, `Protocol`, `Internal`).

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

- Класс Kotlin: `package dev.aragent.mini; internal object MiniAgentJni` с методами
  `initRuntime(sessionsDir, workspaceDir, routerUrl, apiKey): String`,
  `request(raw): String`, `drainEvents(): String`, `setForeground(active)`, `shutdown()`.
- `libminiagent.so` экспортирует символы `Java_dev_aragent_mini_MiniAgentJni_native*`.
- JNI-модуль повторяет проверенный паттерн `crates/aragent-jni`: статический `Mutex<Option<Arc<Bridge>>>`,
  `with_env` + `catch_unwind` на каждом входе, `ThrowRuntimeExAndDefault`, panic не пересекает
  JNI. События актора складываются в std `mpsc` внутри `Bridge`; `drainEvents` отдаёт
  накопленный JSON-массив при периодическом опросе (без обратного вызова в JVM).
- `apiKey` передаётся как аргумент init в `RouterModelGateway` и не логируется; ответы/ошибки
  не содержат ключ. Ключи роутера создаются/хранятся в Android Keystore-обёрнутом
  `MiniRouterCredentials` (`AES/GCM`, `EncryptedSharedPreferences`-совместимый формат).
- `System.loadLibrary("miniagent")` при первом вызове в процессе `:server`; загрузка только из
  APK/nativeLibraryDir, без извлечения и исполнения библиотек из `filesDir`.

## 7. Android `mini-app`

### 7.1 Новый модуль и манифест

- `android/mini-app/build.gradle.kts`: application plugin, namespace `dev.aragent.mini`,
  `applicationId = "dev.aragent.mini"`, `minSdk 26`, `targetSdk 28`, `compileSdk 37` + minor 1,
  `compileOptions` 17, `ndk abiFilters arm64-v8a`, `packaging.jniLibs.useLegacyPackaging = true`.
- Зависимости: Compose BOM, `activity-compose`, `material3`, `lifecycle-viewmodel-compose`,
  `lifecycle-runtime-compose`, `kotlinx-coroutines-android`, `kotlinx-serialization-json`,
  `material-icons-core` (без `material-icons-extended`), `:core:ui` для
  `AragentTheme`/`Tokens`/базовых примитивов. Не подключать `:core:native`, `:core:data`,
  `:feature:*`, `:app`.
- `AndroidManifest.xml`: `allowBackup=false`, `INTERNET` + `FOREGROUND_SERVICE` +
  `FOREGROUND_SERVICE_SPECIAL_USE` (без storage/legacy permissions), cleartext только для
  `127.0.0.1`/`localhost`, `MainActivity` exported, `MiniAgentService` и `RouterService`
  exported=false; `MiniAgentService` — FGS `specialUse` с property
  `PROPERTY_SPECIAL_USE_FGS_SUBTYPE`; `RouterService` — `android:process=":router"`.
- `jniLibs/arm64-v8a/` не коммитить бинарники: CI копирует `libminiagent.so` и `librouter.so`.

### 7.2 Router-классы

Скопировать из `android/core/native/src/main/kotlin/dev/aragent/core/nativebridge/` в
`android/mini-app/src/main/kotlin/dev/aragent/core/nativebridge/`:

- `RouterJni.kt` — оставить package `dev.aragent.core.nativebridge`, чтобы совпали JNI-символы
  `librouter.so`;
- `RouterService.kt`, `RouterClient.kt`, `RouterIpc.kt`, `NativeLog.kt` — только необходимая
  часть (start/stop/status + Messenger), без упоминаний `AragentJni`/`AgentForegroundService`.

Оригиналы не менять и не удалять. `mini-app` не зависит от `:core:native`, поэтому в новый
APK попадают только эти минимальные классы и `librouter.so`; `libaragent.so` не нужен.

### 7.3 Activity/UI/Service

- `MiniAgentService : Service()` в отдельном процессе `:server` (`android:process=":server"`):
  - FGS `specialUse` (`PROPERTY_SPECIAL_USE_FGS_SUBTYPE=minimal_coding_agent`) с
    `startForeground` в `onStartCommand`;
  - `onCreate`/lazy init: `MiniAgentJni.initRuntime(sessionsDir, workspaceDir, routerUrl, apiKey)`
    по вызову `IMiniAgent.initRuntime`;
  - `IMiniAgent` (AIDL) методы: `initRuntime`, `request(raw)`, `drainEvents()`,
    `setForeground(active)`, `shutdown()`;
  - ошибки JNI не пересекают binder: сервис возвращает JSON-ошибки/`[]`;
  - `RouterService` — отдельный процесс `:router`; скопированные `RouterClient`/`RouterService`
    поднимают/останавливают `librouter.so` через Messenger.
- `AndroidMiniAgentRuntime` в процессе приложения (`MiniAgentRuntime` seam):
  - поднимает `RouterService`, строит `MiniRouterConfig` (loopback `127.0.0.1:8299`, локальные
    `api-keys` и `remote-management`), получает `baseUrl` из `status: running`;
  - привязывается к `MiniAgentService` через `IMiniAgent.Stub.asInterface`, вызывает
    `initRuntime`, затем проксирует `request`/`drainEvents`/`setForeground`/`shutdown`;
  - при ошибке инициализации отписывается и останавливает роутер.
- `MainActivity`: Compose + `AragentTheme`; `onStart`/`onStop` вызывают
  `setForeground(true/false)` (fail-closed approval); `onDestroy` при `isFinishing` закрывает
  runtime; ViewModel создаётся через `ViewModelProvider` (без лишних Activity-ktx зависимостей).
- `MiniChatViewModel` (`StateFlow<MiniChatUiState>`):
  - на старте: `connect()`, `models.list` (ID моделей из `/v1/models` без сортировки/фильтра);
    поле ввода model ID + chips моделей; `session.create`; затем периодический `drainEvents`
    каждые 120 мс;
  - действия: `newSession`, `openSession`, `deleteSession`, `reconnect`, `sendMessage`,
    `cancelTurn`, `respondApproval`, `setForeground`, `disconnect`; после create/open/delete
    список сессий перечитывается через `session.list`; `session.open` восстанавливает историю из
    durable-событий и показывает прерванные tool calls; при удалении текущей сессии создаётся
    новая; `NotFound` при open/delete освежает список;
  - события: `assistant.delta` потоково дописывает transient-сообщение; `assistant.message`
    фиксирует финальный текст; `tool.started`/`tool.result` обновляют карточку по `call_id`;
    `approval.requested` открывает диалог Allow/Deny; `turn.finished` закрывает turn и
    показывает ошибку/отмену;
  - при `connecting` показывается spinner; ошибки — в error banner с Dismiss; при потере
    соединения persistent Retry-экран не исчезает после Dismiss ошибки; диалог сессий имеет
    loading/error состояния и подтверждение удаления; автоскролл срабатывает на новое сообщение
    и смену сессии; composer ограничен `maxLines` и отправляет по IME Send; сообщения selectable,
    отменённый turn показывается нейтральным статусом; кнопки сессий блокируются на `sessionBusy`.
- `MiniChatScreen` (один экран Material 3): top bar с New/Cancel, поле model ID, chips моделей,
  лента сообщений (user/assistant/tool/status), поле ввода + Send, AlertDialog approval.
  Без WebView/router settings/SAF/filesystem picker.
- Ограничения: `imePadding()`, `LazyColumn` с ключами по id; никаких `Context`/путей в UI-модели
  (кроме фабрики ViewModel), `:core:native` и старый `:app` не подключаются.

## 8. Конфигурация runtime v0

Фактический вызов `initRuntime(sessionsDir, workspaceDir, routerUrl, apiKey)` из Android:

```text
sessionsDir   = <filesDir>/agent/sessions
workspaceDir  = <filesDir>/agent/workspace/default
routerUrl     = http://127.0.0.1:8299  (loopback base URL from RouterService status)
apiKey        = случайный 256-bit ключ, зашифрованный Keystore-ключом (AES/GCM)
```

Rust `Bridge::new(...)` создаёт `JsonlSessionStore`, `AppPrivateWorkspace`,
`AndroidShell(30_000 ms, 256 KiB)`, `RouterModelGateway` и `ToolPolicy` с дефолтами:

- `max_steps = 8`, `max_output_bytes = 262144`, `max_text_bytes = 1048576`;
- policy: `read=Allow`, `write/edit/bash=Ask`; при фоне `ApprovalQueue` отвечает отказом;
- список моделей запрашивается только через `models.list` → `GET /v1/models`; приложение не
  хардкодит, не сортирует и не фильтрует ID моделей.

`api_key` не логируется. Временный порт/ключ роутера создаётся mini-приложением при первом
запуске; если роутер не поднят, `models.list`/`turn.prompt` возвращают типизированную ошибку
`Unavailable`/`Network`.

## 9. Stepping-порядок реализации

Работы разбиты на маленькие коммиты; на каждом шаге можно остановиться и проверить только
затронутый участок:

1. **M0a — каркас workspace:** правка `Cargo.toml`, пустые `mini-agent`/`mini-agent-jni`
   с `cargo test -p mini-agent -p mini-agent-jni` (позже наполняются).
2. **M0b — domain/ports/protocol/engine + fake adapters:** unit-тесты поведения actor, policy,
   prompt idempotency, отмены, max_steps, recovery-проекции; `cargo test -p mini-agent`.
3. **M1 — JSONL store + workspace:** `open_writer` flock/recovery/partial tail, list/create/
   delete/switch, path guard, atomic write/edit; `cargo test -p mini-agent-jni`.
4. **M2 — router + shell + approval:** SSE fixtures, error mapping, tool loop integration,
   process group/timeout/output cap, foreground deny; `cargo test -p mini-agent-jni` +
   targeted bridge tests. Только после этого — JNI wrapper.
5. **M3 — JNI bridge:** `src/jni.rs` + host bridge tests (без эмулятора), затем сборка
   `mini-agent-jni` под `aarch64-linux-android` в CI; проверить символы и 16 KB ELF.
6. **M4 — Android:** `:mini-app` + копии router-классов + service/activity/ViewModel/UI;
   JVM unit tests (ViewModel/reducer/JSON), Compose previews; CI `:mini-app:assembleDebug/
   assembleRelease` и `testDebugUnitTest`.
7. **M5 — CI integration:** `mini-apk` job + артефакт APK; smoke на устройстве/эмуляторе:
   list/create/open/delete, prompt, tool, cancel, router down, activity→background при
   approval; зафиксировать результат в worklog.

## 10. CI (минимальная добавка)

В `.github/workflows/android-apk.yml`:

- расширить Rust-джобу: после `-p aragent-jni` добавить
  `cargo build --profile android-apk --locked -p mini-agent-jni --target aarch64-linux-android`,
  взять `target/.../android-apk/libminiagent.so`, прогнать `llvm-strip` +
  `scripts/check-16kb-elf.sh`, upload artifact `libminiagent.so` (не переименовывать в
  `libaragent.so`; новый файл отдельный);
- новая джоба `mini-apk` (Ubuntu + NDK/Java как у существующей Android-джобы): скачать
  `libminiagent.so` и существующий `librouter.so`, скопировать в
  `android/mini-app/src/main/jniLibs/arm64-v8a/`, `chmod +x gradlew`, затем
  `./gradlew --no-daemon --stacktrace :mini-app:testDebugUnitTest :mini-app:assembleDebug
  :mini-app:assembleRelease`; проверить наличие `libminiagent.so` и `librouter.so` в APK;
  upload `mini-app-debug.apk`, `mini-app-release.apk`, sha256;
- старые Android-джобы не удалять и не менять их критерии; если нужно ограничить нагрузку,
  новая джоба зависит от Go/Rust артефактов и не запускает старую `:app`-сборку повторно.

## 11. Проверки и критерии готовности

```bash
# локально/в CI (только новые пакеты, без всего workspace)
cargo fmt --check -p mini-agent -p mini-agent-jni   # или rustfmt на новых файлах
cargo test -p mini-agent
cargo test -p mini-agent-jni
# Android — только в CI/где разрешён Gradle
./gradlew :mini-app:testDebugUnitTest :mini-app:assembleDebug
# документация
python3 .github/scripts/check-docs.py
```

Обязательные тесты v0 (новые, без переписывания старых):

- JSONL: заголовок/seq/дубликаты `prompt_id`, обрыв последней строки, битый заголовок,
  concurrent `open_writer` → `Conflict`, switch/delete освобождают lock;
- turn: streaming → durable `assistant.message`, tool loop, неизвестный tool → `InvalidRequest`,
  `max_steps`, cancel до/во время tool, interrupted tool не исполняется повторно;
- policy: allow/ask/deny, `deny > ask > allow`, фон/нет UI → `DeniedUnattended`, одноразовый
  approval;
- workspace: `..`/absolute/symlink/path traversal, атомарный `write`, `edit` 0/2 вхождений;
- router: SSE fixture, ошибки 401/429/5xx/таймаут, отсутствие retry/redirect, redaction ключа;
- Android JVM: reducer событий по `seq` (deltas не durable), refresh списка после delete,
  типизированные ошибки в UI state;
- CI/ELF: `libminiagent.so` 16 KB aligned, `librouter.so` 16 KB aligned, оба в APK.

## 12. Что не делать в рамках минимальной реализации

- Не удалять и не перемещать старые `crates/*`, `android/*`, `router-android/*`.
- Не подключать `pi-agent`, `aragent`, `aragent-jni`, `:core:native`, `:app`, `:feature:*` к
  новым крейтам/`mini-app`.
- Не добавлять `material-icons-extended`, WebView, SAF/pickers, notification actions с
  approval-кнопкой, SQLite, compaction, subagents, MCP/LSP/plugins/hooks, eval, прямые
  провайдеры, catalog, `:server`/AIDL.
- Не менять AI-ключи/модели и не зашивать секреты в ресурсы, журнал, тесты или логи.

## 13. Решения, которые нужно подтвердить перед стартом кода

Решения пользователя (2026-12-21), зафиксированные для реализации:

- [x] Схема изменений: два новых Rust-крейта в существующем workspace + `android/mini-app`
      в существующем Gradle-проекте; старый код не удаляется и не подключается.
- [x] Копирование 5 минимальных router-классов в `mini-app` вместо зависимости от
      `:core:native`.
- [x] `:mini-app` applicationId `dev.aragent.mini`, `allowBackup=false`.
- [x] Политика v0: `read=Allow`, `write/edit/bash=Ask`; при фоне/отсутствии UI — немедленный
      `DeniedUnattended`; лимиты `max_steps=8`, `bash_timeout_ms=30000`,
      `max_output_bytes=262144`.
- [x] Engine в отдельном процессе `:server` через AIDL (`IMiniAgent`); `:router` — отдельный
      процесс с `librouter.so`.
- [x] Модель не хардкодится и не фильтруется приложением: `models.list` запрашивает
      `/v1/models` у локального роутера и возвращает ID; UI показывает их и позволяет ввести
      model ID.

Фактическая реализация (2026-12-21): `crates/mini-agent`, `crates/mini-agent-jni`,
`android/mini-app`; подробности ниже в §6–§8 приведены в соответствие с кодом.

Связанные документы:
[минимальный агент](minimal-agent-router.md),
[слоистая архитектура](native-android-agent-architecture.md),
[решения D04/D50](../decisions/architecture-decisions.md).
