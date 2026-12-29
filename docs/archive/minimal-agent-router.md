---
title: "Минимальный агент с роутером (`aragent-engine`)"
kind: archive
status: superseded
date: 2026-12-21
updated: 2026-12-29
superseded_by: "docs/architecture/minimal-agent-router-implementation.md"
archived_reason: "v0 project design superseded by the implementation spec and its section 14 living log"
domain: core
---

# Минимальный агент с роутером (`aragent-engine`)

> **Актуальность (2026-12-27).** Документ — проект v0 (2026-12-21/23);
> текущее состояние — код и `docs/architecture/minimal-agent-router-implementation.md` §14.
> В частности: registry из **14 tools** (добавлен `apply_patch`, `58c0cef6`),
> все схемы closed; после консолидации CI (`6d960ad1`/`3610ec69`)
> единственный workflow `android-apk.yml` содержит `agent-apk` (не legacy-only),
> `agent-ci.yml` удалён; `docs-lint.yml` остаётся отдельным;
> UI-контейнеры — `status/chat-containers-unification.md`; header журнала — v2
> (`SESSION_HEADER_VERSION = 2`). Упоминания «13 tools»/старых UI-правил
> ниже — исторический снимок v0 (пример header ниже обновлён на `"v":2`,
> остальное тело — как в v0).

Статус: **draft / проект первого вертикального среза**. Это не замена
слоистой архитектуры (архив вне git: `docs/architecture/native-android-agent-architecture.md`) и не нормативное решение до
утверждения пользователем. Цель — минимальный, но корректный агент, который можно собрать,
проверить и расширять, **точечно переиспользуя** проверенные части существующего кода вместо
написания дубликатов с нуля.

Входы, принятые для этого среза:

- Платформа — нативный Android-агент, но Rust-ядро остаётся переносимым и не знает Android/JNI.
- Провайдер — только loopback-роутер (`router-android`, OpenAI-compatible `/v1/chat/completions`);
  прямые провайдеры и выбор моделей через каталог в v0 не входят.
- Точечное переиспользование существующего кода разрешено и применяется:
  - L3-адаптер shell зависит от workspace-крейта `pi-shell` (persistent brush-shell);
  - TLS-клиент, SSE-парсер/аккумулятор и atomic-write helpers адаптированы из `pi-agent`
    локальными копиями в `aragent-android` (без зависимости от крейта `pi-agent`);
  - презентационные компоненты чата вынесены из `feature:chat` в общий `:core:chat-ui`,
    который используют и старый чат, и `agent-app`;
  - панель авторизации провайдеров (management WebView роутера, loopback guard, status parser,
    OAuth callback ports) вынесена из `feature:router` в общий `:core:router-ui`, который
    используют legacy RouterScreen и `agent-app` Providers screen.
  Старые агентные runtime/крейты (`crates/aragent`, `crates/pi-agent`, `crates/aragent-jni`)
  целиком не подключаются и не удаляются; полные legacy `:app`, `:feature:*`, `:core:data`,
  `:core:native` в новый APK не линкуются.
- Политика подтверждений: **yolo по умолчанию** (все инструменты `Allow`, выбор пользователя
  2026-12-22; прежний v0-дефолт `write/edit/bash=Ask` отменён); approvals policy tiers не
  делаем. `pi_shell::policy::BashPolicy` дополнительно хард-запрещает destructive-команды
  (`Forbidden`) поверх yolo; при явном `Ask` без управляющего клиента или после ухода UI в
  фон возвращается немедленный отказ (`DeniedUnattended`), без таймера и авто-разрешения.

## 1. Минимальный объём (v0)

Пользователь может:

1. увидеть список сессий, создать/открыть/удалить сессию;
2. отправить текст в активную сессию и увидеть потоковый ответ модели и финальное сообщение;
3. отменить выполняющийся turn;
4. дать модели выполнить инструменты registry (`read`, `write`, `edit`, `bash`, `glob`, `grep`, `ast_grep`, `todo`, `think`, `web_search`, `ask`, `ast_edit`, `eval`) в одном app-private workspace;
5. перезапустить приложение и восстановить сессию из журнала без автоматического продолжения
   turn;
6. увидеть типизированную ошибку, если роутер недоступен или запрос отклонён политикой;
7. авторизовать провайдеров (OAuth/API-ключи) через локальную management-панель роутера.

В v0 **не входят** (исходный объём; ряд пунктов реализован последующими пакетами — см.
implementation §14): SQLite-индекс и поиск, сабагенты/task/hub, память, skills wiring, MCP,
LSP, произвольные plugins, hooks, CAS-хранилище вложений, ручной `/compact`, SAF
import/export, прямые провайдеры, несколько одновременно активных сессий и несколько
параллельных turn. Реализовано сверх исходного v0: fork/rewind, auto-компакция, eval,
web-поиск, изображения (attachments), каталог моделей с metadata. Единственное исключение —
встроенный pinned provider-плагин OpenCode Go (`cpa-opencode-go`, см. implementation-документ).

## 2. Архитектура v0

```mermaid
flowchart LR
  UI["android/agent-app :agent-app<br/>Compose AgentChatScreen + ViewModel"]
  CHATUI["android/core/chat-ui<br/>общие компоненты чата из feature:chat"]
  HOST["процесс :server<br/>AgentService (FGS) + AgentNative"]
  CORE["crates/aragent-engine<br/>L0 domain + L1 ports + L2 engine + protocol"]
  ADAPTERS["crates/aragent-android<br/>L3: JSONL/workspace/pi-shell/adapted router + L4 JNI"]
  ROUTER[":router<br/>router-android librouter.so<br/>loopback OpenAI-compatible"]
  FS[("app-private filesDir<br/>sessions/*.jsonl + workspaces/default")]

  UI --> CHATUI
  UI -->|JSON commands via AIDL| HOST
  HOST -->|JSON events| UI
  HOST --> CORE
  CORE --> ADAPTERS
  ADAPTERS --> FS
  ADAPTERS -->|HTTP 127.0.0.1 + Bearer| ROUTER
```

Границы:

- `aragent-engine` (L0–L2 + чистые типы протокола) не импортирует Android, JNI, HTTP, файловую
  систему, SQLite или legacy-агентные крейты. Он принимает порты L1 и отдаёт типизированные
  команды/события.
- `aragent-android` (L3/L4) реализует порты: JSONL-журнал с lock, workspace, shell, router
  HTTP/SSE, approval-канал, JSON-кодек протокола и тонкую JNI-оболочку (`catch_unwind`,
  redaction, очередь событий). Доменных правил здесь нет. Переиспользование точечное: shell —
  адаптер над `pi_shell::Shell`; atomic-write helpers и TLS/SSE-транспорт — локально
  адаптированные копии из `pi-agent` (`router/tls.rs`, `router/sse.rs`), без зависимости от
  крейта `pi-agent`/`aragent`/`aragent-jni`.
- `android/agent-app` — минимальная Compose-сборка с тем же `minSdk 26`/`targetSdk 28` и
  правилами Android из слоистой архитектуры. Она добавляется в существующий Android-проект
  (`android/settings.gradle.kts`) и зависит от `:core:ui`, общего `:core:chat-ui` и
  `:core:router-ui`; от старых `:app`, `:feature:*`, `:core:data`, `:core:native` не зависит.
  Минимальные router-классы копируются из `:core:native` (старые файлы не перемещаются и не
  удаляются).
- `android/core/chat-ui` (пакет `dev.aragent.core.chatui`) — презентационные компоненты чата,
  вынесенные из `android/feature/chat`: `ChatMessage`, `ToolRun`, `ChatModelOption`,
  `ChatTimelineItem`, карточки сообщений/tool, `ModelPickerSheet`, `ChatComposerCore` и строковые
  ресурсы. Модуль не зависит от `:core:data`/RPC/ViewModel; его используют и legacy-чат, и
  `agent-app`. В `feature:chat` и `AppNavHost` изменены только импорты вынесенных типов.
- `android/core/router-ui` (пакет `dev.aragent.core.routerui`) — переиспользованная
  management-панель роутера из `android/feature/router`: `RouterScreen`, `RouterUiState`,
  `RouterStatusParser`, `RouterUrlGuard`, `RouterErrorCodes`, `OAuthCallbackPort` и строковые
  ресурсы. Не зависит от `:core:data`/RPC; legacy `RouterViewModel` и `agent-app` используют её
  с разными `expectedPort` (8199 legacy / 8299 agent-app). Панель открывается только по loopback URL
  `http://<loopback>:<port>/management.html`; management secret передаётся в `Authorization`/
  `X-Management-Key` при загрузке и не попадает в JS/DOM (роутер обменивает его на HttpOnly
  cookie); внешние OAuth-ссылки открываются в системном браузере.
- Роутер — существующий `router-android` как отдельный процесс/бинарь за контрактом
  `127.0.0.1` + OpenAI-compatible API. Rust-крейты не импортируют Go-код и не зависят от
  `CLIProxyAPI` напрямую.

**Осознанное упрощение v0:** engine исполняется в отдельном процессе `:server`
(`AgentService` + AIDL `IAgentService`), а роутер — в отдельном процессе `:router`. Шов
JSON-протокола сохранён: замена транспорта (JNI/AIDL/NDJSON) не меняет core, JSON-схему и
UI-код.

## 2.1. Уровни кода и стабильность типов

Код разделяется не только по слоям, но и по **частоте изменений**, чтобы редкие и стабильные
контракты не зависели от быстро меняющейся логики. При переносе кода из legacy/OMP сохраняется
это разделение: стабильный механизм выносится в переиспользуемый модуль, а изменчивая
продуктовая обвязка остаётся в host/feature.

| Уровень | Частота изменений | Что входит | Правило зависимостей |
|---|---|---|---|
| **A. Контракты и стабильные типы** | Редко; менять только осознанно | `domain.rs`/`ports.rs`/`protocol.rs` (wire v1, error codes, порты); `ModelGateway`/`Shell`/`Workspace`/`Policy`; `RouterUrlGuard`, `RouterStatusParser`/`RouterStatusSnapshot`; `AgentRuntime`; публичные сигнатуры `ChatComposerCore`/`ModelPickerSheet`/`ToolExecutionCard` | Не зависят от B/C; изменение требует проверки обоих host'ов и совместимости протокола |
| **B. Переиспользуемые механизмы и адаптеры** | Низкая/средняя; код переносится из legacy/OMP | `PiShellAdapter` поверх `pi-shell`; локальные TLS/SSE из `pi-agent`; `AppPrivateWorkspace` (path guard/atomic); `JsonlSessionStore`; `:core:chat-ui`; `:core:router-ui` (`RouterScreen` + WebView guard); AIDL/JNI composition | Зависят от A; C может зависеть от B через A |
| **C. Часто редактируемая логика и экран** | Высокая | `ToolPolicy`/`PolicyConfig` и `BashAwarePolicy` (матрица разрешений), turn loop/prompt в `engine.rs`, `AgentChatViewModel`/`AgentChatScreen`, `RouterViewModel`, legacy `ChatScreen`/`Composer`, UI-тексты и порядок элементов | Может менять поведение и тексты, но не типы A и не реализацию B; не протекает вниз |

Практические правила при написании и переносе:

- Зависимости идут только `C → B → A`. Стабильный разбор URL/статуса, TLS/SSE, shell-адаптер
  и презентационные компоненты не импортируют ViewModel, RPC, `:core:data` или policy-матрицу.
- Граница между уровнями типизирована: сырой JSON/строки декодируются на краю (wire decoder,
  `RouterStatusParser`) в типизированные `data class`/`enum`/sealed-типы; порты принимают
  `ModelRequest`, `ShellOutput`, `RouterStatusSnapshot`, `RouterUiState`, а не произвольные
  `Map`/JSON. Ошибки передаются кодом (`ErrorCode`, `RouterErrorCodes`), а не только текстом.
- Изменчивое поведение (матрица approval, лимиты/шаги, тексты, условная логика экрана) не
  зашивается в стабильные механизмы; для него есть `PolicyConfig`, `EngineConfig` и колбэки
  composable. Изменение C не должно требовать правок A/B.
- При переносе из legacy выносится только стабильная часть (presentational component/parser/
  механизм); feature-state, навигация, RPC-lifecycle и screen-specific контролы остаются в
  legacy `feature:*` или в `agent-app`. Оригинальные legacy-модули не удаляются; перенесённые
  файлы получают ссылку на источник.
- Если изменчивый экран разрастается (например, `AgentChatViewModel` уже совмещает wire-decode,
  router-controller и chat-state), следующим шагом выделяются отдельные типизированные
  контроллеры/декодеры без изменения уровня A; общие типы при этом не расширяются UI-полями.

## 3. Дерево новых единиц и изоляция

```text
crates/aragent-engine/                 L0–L2 + типы протокола (новый член существующего workspace)
crates/aragent-android/             L3/L4: JSONL, workspace, PiShellAdapter (pi-shell), BashAwarePolicy,
                                   router (adapted TLS/SSE), JNI (новый член)
android/core/chat-ui/              общие презентационные компоненты чата из feature:chat:
                                   ChatMessage/ToolRun/ChatModelOption/ChatTimelineItem,
                                   UserMessageBubble/AssistantMessageCard/ToolExecutionCard,
                                   ModelPickerSheet/ChatComposerCore + strings
android/core/router-ui/            общая management-панель роутера из feature:router:
                                   RouterScreen, RouterUiState, RouterStatusParser,
                                   RouterUrlGuard, RouterErrorCodes + strings
android/feature/chat/              legacy-чат, переведённый на импорты :core:chat-ui (поведение сохранено)
android/feature/router/            legacy RouterViewModel, переведённый на импорты :core:router-ui
android/agent-app/                  новая минимальная app-сборка в существующем android/ (dev.aragent.agent)
├── build.gradle.kts               application, minSdk 26/targetSdk 28, Compose, :core:ui,
│                                  :core:chat-ui, :core:router-ui, jniLibs
└── src/main/
    ├── AndroidManifest.xml        Activity, AgentService (:server FGS), RouterService (:router)
    ├── kotlin/dev/aragent/agent/   MainActivity, AgentChatScreen, ViewModel, AgentNative, AgentService
    ├── kotlin/dev/aragent/core/nativebridge/
    │                              минимальные копии RouterJni/RouterService/RouterClient/RouterIpc/NativeLog
    └── jniLibs/arm64-v8a/         libaragent_android.so + librouter.so (копируются CI)

router-android/                    существующий внешний роутер; не переписывается
```

Изменения в существующих файлах: `Cargo.toml` (члены workspace), `Cargo.lock` (записи новых
зависимостей), `crates/aragent-android/Cargo.toml` (`pi-shell`/`flume` из workspace),
`android/settings.gradle.kts` (`:agent-app`, `:core:chat-ui`, `:core:router-ui`),
`android/feature/chat/**`, `android/feature/router/**` и
`android/app/src/main/kotlin/dev/aragent/app/AppNavHost.kt` (переход на общие UI-типы
`:core:chat-ui`/`:core:router-ui`), `.github/workflows/agent-ci.yml` (сборка aragent-engine
и `:agent-app`; `android-apk.yml` также содержит `agent-apk`), документация. Старые `crates/*` (включая `aragent`, `pi-agent`, `pi-shell`)
не удаляются и не перемещаются; старые Android-модули, не участвующие в extraction UI, не
меняются; старый APK `dev.aragent.app` и его данные не затрагиваются. Минимальный CI-набор
собирает `aragent-engine`/`aragent-android` и `android/agent-app`, а также проверяет сборку legacy
`:app` после перехода на `:core:chat-ui`/`:core:router-ui`.

## 4. Доменная модель и формат журнала

### 4.1 Типы

- `SessionId`, `EventId`, `TurnId`, `ToolCallId` — непрозрачные монотонные ID без `:` и
  разделителей путей (в v0 — время/pid/счётчик без новой зависимости; ULID-совместимый формат
  можно ввести позже, не меняя контракт). Имена файлов строятся только как
  `<session_id>.jsonl`.
- `Session` — агрегат: `id`, `created_at`, `workspace` (`default` в v0), проекция сообщений и
  статуса; каноническое состояние — только журнал.
- `Message` — `role` (`system|user|assistant|tool`), `text`, опциональные `tool_calls` у
  assistant и `tool_call_id` у tool.
- `ToolCall` — `{id, name, arguments}`; `ToolResult` — `{call_id, ok, content, error?}`.
- `TurnStatus` — `Completed | Cancelled | Failed`; `TurnError` — `{code, message}` по
  канонической taxonomy.

### 4.2 JSONL-журнал

Файл сессии — `<data_root>/sessions/<session_id>.jsonl`. Первая строка — заголовок, далее
события с `seq`, начиная с 1. Durable-виды событий (актуально на 2026-12-23): заголовок + шесть —

```jsonl
{"type":"session.header","v":2,"session_id":"01J8Z...","created_at":1766300000000,"workspace":"default"}
{"seq":1,"event_id":"01J8Z...A","ts":1766300000001,"type":"user.message","turn_id":"01J8Z...T","data":{"text":"Прочитай Cargo.toml"}}
{"seq":2,"event_id":"01J8Z...B","ts":1766300000100,"type":"assistant.message","turn_id":"01J8Z...T","data":{"text":"","tool_calls":[{"id":"call_1","name":"read","arguments":{"path":"Cargo.toml"}}]}}
{"seq":3,"event_id":"01J8Z...C","ts":1766300000120,"type":"tool.result","turn_id":"01J8Z...T","data":{"call_id":"call_1","ok":true,"content":"..."}}
{"seq":4,"event_id":"01J8Z...D","ts":1766300000200,"type":"turn.finished","turn_id":"01J8Z...T","data":{"status":"completed"}}
```

Правила:

- `assistant.message` записывается только после завершения потокового ответа модели; дельты
  модели (`assistant.delta`) — transient и в журнал не пишутся.
- `tool.result` записывается для каждого `tool_call` из `assistant.message`, включая отказ
  политики и отмену (`ok:false`, канонический код).
- `turn.finished` закрывает turn. Если пользовательский turn не закрыт, при открытии он
  считается прерванным; автоматического продолжения нет.
- `seq` непрерывен, `event_id` уникален. При повторном `turn.prompt` с тем же `prompt_id`
  возвращается существующий `turn_id`; с другим телом — `Conflict`.
- Заголовок и события не содержат секретов; большие результаты инструментов обрезаются по
  лимиту с явной пометкой `truncated`.

## 5. Порты L1 и адаптеры L3

| Порт | Операции v0 | Реализация по умолчанию | Инвариант |
|---|---|---|---|
| `SessionLog` | `create`, `list`, `open_writer(id)`, `replay(id)`, `delete(id)` | `JsonlSessionStore` | один writer на сессию; writer принадлежит только активному actor |
| `Workspace` | `read_text`, `write_text`, `edit_text` по относительному пути | `AppPrivateWorkspace` | путь только внутри root, без `..`/symlink-побегов; запись атомарна |
| `Shell` | `exec(command, timeout, cancel)` | `PiShellAdapter` поверх `pi-shell` (persistent brush-shell) | без секретов в env; timeout/отмена через `pi-shell`; лимит вывода 256 KiB tail |
| `ModelGateway` | `stream(request, cancel)` | `RouterModelGateway` | один loopback OpenAI-compatible endpoint; без скрытого fallback |
| `Approval` | `ask(request, cancel)` | Android UI канал; без UI → deny | один ответ на `request_id`; фон → немедленный deny |
| `Policy` | `decide(tool, args, context)` | минимальная policy | `deny > ask > allow`; фон/нет UI превращает `ask` в deny |
| `Clock` | `now_ms` | system clock | timestamp не является ключом идемпотентности |

`SessionWriter` не покидает `SessionSession`: его нельзя клонировать, передавать в tool/подписку
или хранить в глобальном реестре. События наружу публикуются через отдельный `EventSink`.

## 6. Runtime и один turn

`SessionSession` — actor-задача, которая единолично владеет `SessionWriter`, историей и токеном
отмены. Она обрабатывает команды через `select!`; turn выполняется внутри этой же задачи, а не в
отдельной фоновой задаче, поэтому закрытие сессии не может оставить второй writer.

Алгоритм `turn.prompt`:

1. Проверить активную сессию, idle-состояние, `prompt_id` и лимиты. Записать `user.message`.
2. Отправить `turn.started` и собрать `ModelRequest`: system prompt v0 + сообщения из журнала +
   определения 14 tools (read/write/edit/apply_patch/bash/glob/grep/ast_grep/todo/think/
   web_search/ask/ast_edit/eval); отправить `stream=true` в роутер.
3. Потоковые дельты отдавать как transient `assistant.delta`. По завершении записать
   `assistant.message` (текст и/или `tool_calls`).
4. Если `tool_calls` пусты — записать `turn.finished {status:"completed"}`.
5. Иначе для каждого вызова по порядку:
   - проверить имя и schema аргументов; неизвестный tool → `tool.result` с `ok:false`,
     `InvalidRequest`;
   - вычислить `Policy`; при `ask` запросить UI; отказ → `tool.result` с `Denied`;
   - выполнить tool; записать `tool.result` с ограниченным результатом или ошибкой;
   - перейти к следующей итерации модели. `max_steps` (конфиг, по умолчанию 50) завершает turn
     с `status:"failed"` и `reason:"max_steps"` без автоматического продолжения.
6. При ошибке провайдера/протокола записать `turn.finished {status:"failed", error:...}`.
   При отмене — убить процесс tool при необходимости, записать `tool.result` с `Cancelled` для
   ещё не завершённых вызовов и `turn.finished {status:"cancelled"}`.

Правила отмены и сбоя:

- Отмена во время модели обрывает HTTP-поток; частичный текст не становится durable-событием.
- Если процесс умер между `assistant.message` с `tool_calls` и `tool.result`, при открытии
  сессии вызов показывается как прерванный и **не исполняется повторно**; модель получает
  синтетическое пояснение только в контексте следующего явного turn.
- Открытие/переключение сессии идёт через `Close` текущего actor: отмена → ожидание завершения
  turn → `sync`/закрытие writer → release lock → открытие следующего. Никаких фоновых ссылок
  на старый writer после ответа на команду.

## 7. Инструменты, workspace и политика

Минимальный реестр v0:

| Tool | Аргументы | Поведение |
|---|---|---|
| `read` | `path`, опционально `offset`, `limit` | читает UTF-8 текст в пределах workspace bounded-read с лимитом 4 MiB; смещение/лимит строк ограничены |
| `write` | `path`, `content` | атомарная запись: temp в том же каталоге → `fsync` → `rename`; helpers адаптированы из `pi-agent`, root проверяется до temp/rename; лимит размера |
| `edit` | `path`, `old`, `new` | замена ровно одного вхождения; 0 или >1 совпадений — ошибка без записи; bounded-read как у `read` |
| `bash` | `command` | persistent `pi_shell::Shell` (brush) на workspace/сессию: `cd`/export сохраняются между вызовами; timeout 300 с + `CancelToken`; общий bounded collector (256 KiB tail + маркер усечения) |
| остальные registry | по схемам тулов | `glob`, `grep`, `ast_grep`, `todo`, `think`, `web_search`, `ask`, `ast_edit`, `eval` (stateless) — схемы в `aragent-engine`, адаптеры в `aragent-android`; детали — implementation §4.4/§7.2 |

Workspace по умолчанию — `<data_root>/workspaces/default`, права `0700`; файлы — `0600`.
`..`, абсолютные пути, выход через symlink (включая parent/target) и не-UTF-8 для текстовых
операций отклоняются. В v0 нет параллельных писателей: один активный turn выполняет tools
последовательно в одном workspace.

`bash` — это same-UID процесс, а не security sandbox: он видит доступные файлы процесса.
`pi-shell` фильтрует ambient environment до platform essentials; host добавляет только `HOME`
и `TMPDIR` внутри workspace, поэтому API-ключи/секреты не попадают в shell. Постоянная сессия
brush-shell выполняется с cwd в workspace; при отмене/timeout действуют правила `pi-shell`
(сброс сессии/остановка команды), без собственного `/system/bin/sh` fallback. Вывод ограничен
256 KiB tail с явным маркером; память не растёт неограниченно.

Политика v0:

- все инструменты по умолчанию разрешены (**yolo**, выбор пользователя 2026-12-22; прежний
  дефолт `write/edit/bash=Ask` отменён); `Ask`/`Deny` возможны только явным `PolicyConfig`;
- `BashAwarePolicy` объединяет `ToolPolicy` и `pi_shell::policy::BashPolicy`: встроенные
  `Forbidden` (destructive-команды) не могут быть ослаблены матрицей; `Prompt` становится
  `Ask`, только если матрица не вернула `Deny`; битые/пустые аргументы `bash` отклоняются;
  действует порядок `deny > ask > allow`;
- при `ask` без foreground UI или при уходе `MainActivity` в фон запрос немедленно становится
  `DeniedUnattended`; ответы `approval.respond` одноразовые и привязаны к `request_id`;
- никакие project-файлы/инструкции/расширения в v0 policy не добавляют.

## 8. Роутер и модель

`RouterModelGateway` — единственный `ModelGateway` v0:

- endpoint: `base_url` от хоста (`http://127.0.0.1:<port>`), путь `POST /v1/chat/completions`;
- заголовок `Authorization: Bearer <api_key>`; ключ хранится в Android host/Keystore и никогда
  не попадает в журнал, UI-состояние, prompt или окружение `bash`; redaction выполняется до
  обрезки текста ошибки;
- запрос: `model` из конфигурации, `messages`, `tools` (OpenAI function schema), `tool_choice:
  "auto"`, `stream: true`; `model` не угадывается и не подменяется при ошибке;
- TLS-клиент (`router/tls.rs`) и SSE-парсер/аккумулятор (`router/sse.rs`) адаптированы из
  существующего `pi-agent` (`tls.rs`, `provider.rs`): rustls + webpki roots; разбор
  `choices[].delta.content`/`reasoning` и `delta.tool_calls` по `index`; `[DONE]` или
  `finish_reason` закрывает поток; битые/неизвестные кадры, дубли id tool call и невалидные
  аргументы → `Protocol`, но benign `finish_reason=stop`/`end` без текста/tool calls не
  ошибка (reasoning-only/пустой stop завершается успешно и не блокирует следующие сообщения);
  лимиты строки/накопления/ответа — 4 MiB;
- ошибки: 401/403 → `AuthRejected`, 404 → `NotFound`, 409 → `Conflict`, 408/504/таймаут →
  `Timeout`, 429 → `RateLimited`, 4xx → `InvalidRequest`, 5xx/network →
  `Unavailable`/`Network`; тело ошибки обрезается после redaction;
- redirects выключены; HTTP/HTTPS разрешены только для loopback; proxy environment не
  используется; router-level retry нет — engine повторяет стрим ограниченно (default 2, exponential backoff);
- `/v1/models` (`GET`) ограничен 4 MiB; backend дедуплицирует ID по id (последний выигрывает),
  UI сортирует естественным порядком (default — первый отсортированный).

Роутер — отдельный процесс/бинарь: его запуск и health относятся к Android host-адаптеру
(`RouterService`/`RouterSupervisor`). Если роутер не запущен или упал, сессии и журнал остаются
доступными, а `turn.prompt` возвращает типизированную `Unavailable` (`RouterUnavailable`) без
молчаливого перехода на другой endpoint.

Авторизация провайдеров v0 переиспользует существующую management-панель роутера (решение
пользователя 2026-12-21):

- в APK уже есть loopback `/management.html` с OAuth/API-key управлением из `router-android`;
- общий `:core:router-ui` (`RouterScreen`, `RouterUrlGuard`, `RouterStatusParser`) вынесен из
  legacy `feature:router`; `agent-app` открывает его из бокового меню (кнопка меню в top bar),
  передавая management secret из Keystore только в HTTP-заголовок загрузки (роутер меняет его
  на HttpOnly cookie; секрет не попадает в JS/DOM/логи/UI state);
- WebView разрешён только для точного loopback `/management.html` и hash-навигации SPA;
  внешние `https://` OAuth-ссылки уходят в системный браузер; redirect/popup на сторонние
  адреса блокируются; JavaScript/domStorage включены только локально, file/content access
  выключены, mixed content запрещён;
- Providers screen может остановить/запустить router-процесс (как legacy), ожидая status
  running/baseUrl; после остановки агент остаётся подключён, но запросы к модели получают
  `Network/Unavailable` до повторного запуска.

## 9. Протокол host ↔ UI/JNI

Транспорт v0 — JSON-объекты через JNI callback; этот же JSON-кодек пригоден для будущего CLI-хоста и тестов. Схема не зависит от Binder и может быть переведена на NDJSON/AIDL без изменения core.

Команда:

```json
{"v":1,"id":"cmd-1","method":"turn.prompt","params":{"session_id":"01J8Z...","prompt_id":"01J8Z...P","text":"..."}}
```

Ответ: `{"v":1,"id":"cmd-1","ok":true,"result":...}` либо
`{"v":1,"id":"cmd-1","ok":false,"error":{"code":"...","message":"...","details":"...","retry_after_ms":1000}}`.

Методы v0 (актуальный набор):

| Метод | Результат |
|---|---|
| `session.list` | `SessionSummary[]` (id, created_at, workspace, title, last_activity_at, file_size_bytes, model, message_count, corrupt) |
| `session.create` | создаёт файл/заголовок и открывает сессию; возвращает snapshot |
| `session.open` | закрывает активную, открывает указанную, возвращает snapshot истории и recovery-предупреждение |
| `session.delete` | закрывает активную при совпадении и идемпотентно удаляет файл; ошибки lock — `Conflict` |
| `session.rename` | durable-переименование (live `session.renamed`, журнал) |
| `session.fork` | форк сессии от сообщения (fork provenance) |
| `session.rewind` | откат журнала к точке сообщения (с подтверждением в UI) |
| `turn.prompt` | принимает `prompt_id` + текст; в idle выполняется, во время хода — FIFO-очередь/steer; возвращает `turn_id` или `Conflict` |
| `turn.cancel` | отменяет активный turn; идемпотентно |
| `approval.respond` | одноразовый ответ на `request_id`; устаревший → `Conflict`/`NotFound` |
| `ask.respond` | ответ на `ask.requested` |
| `queue.list` / `queue.drop` | список/удаление queued-steer prompt'ов активного хода |
| `models.list` | модели loopback-роутера с metadata (context window, display name, owner) |

События (callback):

- `turn.started` — `{session_id, turn_id}`;
- `assistant.delta` — transient `{session_id, turn_id, text}`;
- `assistant.reasoning_delta` — transient `{session_id, turn_id, text}`;
- `assistant.message` — durable `{session_id, seq, ts, turn_id, text, tool_calls?, reasoning?, usage?}`;
- `tool.started` — transient `{session_id, call_id, name, arguments, args_summary?}`;
- `tool.result` — durable `{session_id, seq, ts, call_id, ok, content?, error?, truncated, details?, edit_context_before?, edit_context_after?}` (`details` — структурированный результат инструмента, напр. фазы `todo`; `edit_context_*` — только успешный `edit`: до 3 строк контекста вокруг замены из pre-edit файла, after-context с closing-bracket-only расширением);
- `approval.requested` — `{request_id, session_id, call_id, tool, summary, arguments}`;
- `turn.finished` — durable `{session_id, seq, ts, turn_id, status, error?, reason?}`.
- `tool.update` — transient прогресс выполнения тула по ходу;
- `ask.requested` — запрос ответа ask-инструмента;
- `session.renamed` / `session.compacted` — durable-зеркала переименования и компакции.

`usage` — optional provider-счётчики (`input_tokens`, `output_tokens`, `cache_read_tokens`,
`cache_write_tokens`), `reasoning` — накопленный reasoning ответа, если провайдер его отдал.
Старые журналы без этих полей читаются за счёт serde defaults; fork/rewind
(`session.fork`/`session.rewind`) реализованы последующими пакетами.

Ошибки команд используют канонические классы:
`InvalidRequest`, `NotFound`, `Conflict`, `Cancelled`, `Timeout`, `Network`, `AuthRejected`,
`RateLimited`, `Unavailable`, `Denied`, `Protocol`, `Internal`. `SessionBusy` проецируется как
`Conflict`, `RouterUnavailable` — как `Unavailable` с безопасным `details.reason`; неизвестный
клиентский код не трактуется как успех. `approval.requested` не является durable-событием и не
переживает перезапуск; после рестарта никто не подтверждает разрешение автоматически.

## 10. Android host и минимальный UI

- `AgentService` — foreground service (`specialUse` на API 34+, как в слоистой архитектуре)
  в отдельном процессе `:server`; владеет JNI-инициализацией, очередью команд и lifecycle
  runtime. UI работает в процессе приложения и общается с сервисом через AIDL `IAgentService`.
- `AgentNative` вызывает четыре операции: `initRuntime`, `request`, `drainEvents`,
  `setForeground`, `shutdown`. Все JNI-вызовы защищены `catch_unwind`; события отправляются в
  Kotlin через потокобезопасную очередь.
- `RouterService` (`:router`) запускает существующий `librouter.so`; host передаёт агенту
  только loopback base URL и opaque API-key. Если `:router` недоступен, UI показывает
  состояние «роутер недоступен»; открытие/удаление сессий продолжает работать.
- Единственный основной экран `AgentChatScreen` (Material 3) построен на общих компонентах
  `:core:chat-ui` (`UserMessageBubble`, `AssistantMessageCard`, `ToolExecutionCard`,
  `ChatTurnFooter`, `ChatStatusBar`, `ModelPickerSheet`, `ChatComposerCore`) и примитивах
  `:core:ui`: вверху непрозрачный top bar — кнопка меню (`Menu`, прячет IME) открывает
  `ModalNavigationDrawer`/`AgentSidebar` с Sessions, Providers и Cancel turn (во время
  running); справа в top bar — статистика сессии в `Popup` (панель не растягивает хедер).
  New session и Session info встроены в header `SessionsSheet`, Refresh models остался
  только в `ModelPickerSheet`. Под composer — **однострачный** `ChatStatusBar`: иконка
  статуса Ready/Working/Paused, кликабельная модель, короткий workspace (fallback —
  короткий id сессии), текст активности и `ctx N%` только при известном проценте.
  Текстовые статусы и `in/out` токены в баре не выводятся; composer caption с моделью убран.
  Лента группирует сообщения по turn: сообщения full-width на одной стороне, различаются
  фоном/весом; long-press открывает anchored меню Copy/Quote/Fork/Roll back (Fork/Roll back —
  реализованные backend-команды `session.fork`/`session.rewind`), а время, длительность,
  outcome и агрегированные токены показываются один раз в `ChatTurnFooter` под каждым
  завершённым turn; разделители — вертикальные `|`. Thinking сворачивается и внутренне
  скроллится с автоскроллом при стриме; tool-карточки — OMP-стиль: заголовок только название
  инструмента (`edit:<path> [diff]` для edit), акцент по смыслу (running — primary, правки —
  success, чтение — нейтральный, failed — error; без галочек и текстов статусов; `ok` у
  write/edit не показывается), входная/выходная секции динамические до capped-высоты (при
  превышении обеими — 50/50) без нормализации команд/вывода, тап разворачивает, long-press
  копирует input/output раздельно; `eval` в свёрнутом виде показывает только язык. Backend
  отдаёт 14 tools registry (включая `apply_patch`); в завершённом turn карточки живут внутри раскрывающегося
  `TurnDigest` над финальным ответом (категории studied/changed/ran/code/other/
  errors-fixed), running-turn показывает живые карточки; пути — относительно workspace.
  Request/turn/tool failures при этом пишутся warning/error в logcat (`AragentAgent`) без
  содержимого prompt/args/output. Верхний анимированный progress-bar удалён; live-строка
  хода (spinner + Running `<tool>`/Thinking) — в конце ленты при running, кнопка меню
  прячет клавиатуру при открытии, отступы экрана — минимальная 8/10dp шкала при сохранении
  48dp touch targets. Send остаётся доступен при streaming (steer-очередь в VM) рядом с
  отдельной Stop; inline `ApprovalCard` с args-copy и Allow/Deny — над composer.
  `SessionsSheet` — единый прокручиваемый `LazyColumn` с header (refresh, Session info,
  New session), поиском, фильтром All projects/Current folder и строками сессий: название,
  путь workspace, `Last activity | Size`, модель; действия Rename/Delete — long-press меню
  строки (48dp), отдельных иконочных кнопок нет. Rename — durable `session.rename`;
  title/activity/size/model в `session.list` отдаются backend (fallback при отсутствии).
  Send/Stop и выбор модели через `ModelPickerSheet` строго из `models.list` (router
  `/v1/models`; backend дедуплицирует ID, UI сортирует естественным порядком), без hardcoded
  chips и free-text поля. ViewModel хранит только UI-проекцию; после create/open/delete
  список перечитывается из `session.list`, а не правится локальной эвристикой. Providers
  открывает `RouterScreen` из `:core:router-ui` (management WebView/OAuth/API-ключи) с
  inline Back и router status/lifecycle через runtime-адаптер
  (`routerStatus`/`startRouter`/`stopRouter`), не храня management secret в UI state.
- **Ориентиры UI (2026-12-22):** заимствуются только interaction-паттерны: у Antigravity
  Mobile — activity/approval-строка над composer, inline approval и Quote; у Hermes Android —
  единый current-activity bar и семантика завершения только по `turn.finished`; у opencode web —
  turn как контейнер с per-turn footer и компактные tool-rows с error-состоянием. Не берутся
  облачный dashboard, quiet mode со скрытием reasoning/tools, правые user-бабблы, hover-only
  действия и changed-files summary без backend-данных. Допускается кастомный Compose-интерфейс
  в рамках M3/токенов `:core:ui`; заимствованный код не копируется.
- Lifecycle: `onStop`/фон вызывает `setForegroundActive(false)` до того, как UI станет
  недоступен; `onStart` — `true`. После убийства процесса приложение восстанавливает список и
  последнюю открытую сессию **только по явному открытию**, не запускает prompt автоматически.
- Манифест/сеть v0: `allowBackup=false`, только app-private storage, без legacy storage
  permissions, cleartext только для `127.0.0.1`/`localhost`, внутренние service/receiver
  `exported=false`. Все ELF/zip обязаны проходить 16 KB alignment CI.

## 11. Инварианты и краевые случаи (приёмочный чеклист)

| Ситуация | Требуемое поведение |
|---|---|
| Два writer’а на один файл | `flock` на `<session_id>.jsonl.lock`; второй получает `Conflict`/busy, событие не пишется |
| Смерть/обрыв между `assistant.message` и `tool.result` | При открытии вызов помечен прерванным; повторного исполнения нет |
| Оборванная последняя строка JSONL | Читается только до последней валидной строки; хвост не становится событием; writer продолжает с корректного `seq` |
| Повтор `prompt_id` | Тот же текст — возвращается прежний `turn_id`, второй записи нет; другой текст — `Conflict` |
| Удаление активной сессии | Сначала cancel/close/release writer, затем идемпотентное удаление; ошибка lock → `Conflict`, сессия остаётся открытой |
| Switch на другую сессию | Старый actor закрыт до открытия нового; writer старой сессии не удерживается фоновой задачей |
| Отмена во время tool | Процесс убивается группой, для незавершённых вызовов пишется `Cancelled`, turn завершается `cancelled` |
| Фон/нет UI во время `ask` | Немедленный `DeniedUnattended`, ответ приходит в журнал как `tool.result ok:false` |
| Роутер недоступен/500/таймаут | `Unavailable`/`Network`/`Timeout`; журнал не повреждается, fallback отсутствует; engine retry стрима ограничен (default 2) |
| Модель вернула неизвестный tool/битый аргумент | `tool.result ok:false` с `InvalidRequest`; процесс/файл не изменяются |
| Путь `..`, абсолютный путь, symlink-побег | Отказ до открытия файла; workspace root не покидается |
| Огромный вывод tool/модели | Ограничение байтов, явная пометка `truncated`/ошибка лимита; память не растёт неограниченно |
| Секрет в конфиге/ошибке роутера | Не попадает в журнал, лог, prompt, UI или env `bash`; redaction на выходе |
| Legacy-данные | `sessions.db`/старые файлы не читаются и не мигрируются в v0; старый APK/код не подключён |

## 12. Тесты и этапы реализации

1. **M0 — core-skeleton:** domain types, ports, actor, fake adapters; unit-тесты порядка
   событий, отмены, policy, лимитов и повторного `prompt_id`.
2. **M1 — persistence/workspace:** JSONL writer/replay/lock/delete, workspace path guard,
   atomic write; тесты повреждённого хвоста, конкурентного lock, switch/delete.
3. **M2 — router/model loop:** SSE fixtures, tool-call accumulation, error mapping, таймауты;
  fake router + тест потока, tool cycle, отмены и ограниченного retry стрима (default 2).
4. **M3 — Android host:** `android/agent-app` + JNI + `AgentService` (:server) +
  `AgentChatScreen`; общий `:core:chat-ui` из `feature:chat`; отдельный workflow `agent-ci.yml`
  с джобами `agent-engine-tests`/`agent-native`/`build-native-eval`/`agent-apk`/`agent-cli`/
  `android-unit-tests` и `router-android` (release-only APK `agent-apk`); smoke-проверка
   запуска; сборка и 16 KB/ELF проверки в CI. Минимальные router-классы
   добавляются в `agent-app`; старые `:core:native`/`:app`/`:feature:*` не подключаются напрямую
   к `agent-app` (кроме общих UI-модулей, извлечённых из них).
5. **M4 — реальный роутер:** существующий `router-android` как отдельный процесс; smoke на
   устройстве/эмуляторе: список/создание/открытие/удаление, prompt, tool, cancel, роутер down,
   фон/approval; фиксировать фактические ограничения Android/OEM.

Расширение после v0 идёт без переписывания core: индекс — за `SessionLog`; сабагенты —
`kind=worker` и дочерний журнал; компакция — событие `session.compacted`; MCP/LSP/плагины —
через `ExtensionHost`; `:server` — через Binder-адаптер того же JSON-протокола; прямые
провайдеры — через новый `ModelGateway` adapter.

## 13. Решения (согласованы для реализации)

- [x] Добавлены `crates/aragent-engine` + `crates/aragent-android` в существующий Cargo workspace,
      `:agent-app` и общий `:core:chat-ui` в существующий Android-проект; `applicationId`
      `dev.aragent.agent`; старые модули не удаляются, не подключаются целиком к `agent-app`.
- [x] v0-набор tools: `read`/`write`/`edit`/`bash`; реестр расширен до 14 tools
      (включая `apply_patch`) последующими пакетами; политика изначально `read=Allow`, `write/edit/bash=Ask`,
      superseded 2026-12-22 — YOLO (все tools `Allow`); фоновый отказ `DeniedUnattended`
      для явного `Ask`; destructive bash дополнительно ограничен `pi-shell` `BashPolicy`.
- [x] Engine в отдельном процессе `:server` через AIDL (`IAgentService`); `:router` — отдельный
      процесс с `librouter.so`; JSON-протокол сохраняется.
- [x] Лимиты: `max_steps=50`, `stream_retries=2`, `bash_timeout_ms=300000`,
      `max_output_bytes=262144` (256 KiB), bounded-read 4 MiB, SSE/model-list limit 4 MiB.
- [x] Авторизация провайдеров выполняется через переиспользованную локальную management-панель
      роутера (`:core:router-ui` из `feature:router` + Providers screen в agent-app), а не через
      ручную правку config; модели запрашиваются только через `GET /v1/models` loopback-роутера
      (backend дедуплицирует ID по id, UI сортирует естественным порядком) и показываются
      в общем `ModelPickerSheet` (без hardcoded списка).
- [x] Точечное переиспользование: `pi-shell` как dependency L3 для persistent bash; локально
      адаптированные TLS/SSE/atomic-write helpers из `pi-agent` без линковки `pi-agent`;
      `:core:chat-ui` из `feature:chat` как общая UI-база.

Связанные документы:
слоистая архитектура (архив вне git: `docs/architecture/native-android-agent-architecture.md`),
[решения D04/D50](../decisions/architecture-decisions.md),
Android APK design (`docs/architecture/android-apk-agent-design.md`, архив вне git).
