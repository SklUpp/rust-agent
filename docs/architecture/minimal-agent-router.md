---
title: "Минимальный агент с роутером (`mini-agent`)"
kind: architecture
status: draft
date: 2026-12-21
updated: 2026-12-21
domain: core
---

# Минимальный агент с роутером (`mini-agent`)

Статус: **draft / проект первого вертикального среза**. Это не замена
[слоистой архитектуры](native-android-agent-architecture.md) и не нормативное решение до
утверждения пользователем. Цель — минимальный, но корректный агент, который можно собрать,
проверить и расширять без наследования текущих связей `aragent`/`pi-agent`.

Входы, принятые для этого среза:

- Платформа — нативный Android-агент, но Rust-ядро остаётся переносимым и не знает Android/JNI.
- Провайдер — только loopback-роутер (`router-android`, OpenAI-compatible `/v1/chat/completions`);
  прямые провайдеры и выбор моделей через каталог в v0 не входят.
- Старый код `crates/aragent`, `crates/pi-agent`, `crates/aragent-jni`, `crates/pi-*` и
  `android/` **остаётся в репозитории без изменений**, но не является зависимостью минимальной
  сборки и не вызывается из неё. Новый код добавляется в существующие корни (`crates/`,
  `android/`) двумя новыми элементами без переноса/удаления старого.
- Политика подтверждений следует действующему `D04`/`D50`: по умолчанию действие разрешено без
  интерактивного подтверждения; если политика требует `ask`, без управляющего клиента или после
  ухода UI в фон возвращается немедленный отказ (`DeniedUnattended`), без таймера и авто-разрешения.

## 1. Минимальный объём (v0)

Пользователь может:

1. увидеть список сессий, создать/открыть/удалить сессию;
2. отправить текст в активную сессию и увидеть потоковый ответ модели и финальное сообщение;
3. отменить выполняющийся turn;
4. дать модели выполнить `read`, `write`, `edit` или `bash` в одном app-private workspace;
5. перезапустить приложение и восстановить сессию из журнала без автоматического продолжения
   turn;
6. увидеть типизированную ошибку, если роутер недоступен или запрос отклонён политикой.

В v0 **не входят**: отдельный процесс `:server` с AIDL, SQLite-индекс и поиск, ветвление/fork,
компакция, сабагенты/task/hub, память, skills, MCP, LSP, plugins, hooks, eval, изображения,
web-поиск, SAF import/export, WebView-панель управления роутером, прямые провайдеры, каталог
моделей, несколько одновременно активных сессий и несколько параллельных turn.

## 2. Архитектура v0

```mermaid
flowchart LR
  UI["android/mini-app :mini-app<br/>Compose ChatScreen + ViewModel"]
  HOST["android/mini-app<br/>MiniAgentService (FGS) + MiniAgentJni"]
  CORE["crates/mini-agent<br/>L0 domain + L1 ports + L2 engine + protocol"]
  ADAPTERS["crates/mini-agent-jni<br/>L3 adapters: JSONL/workspace/exec/router + L4 JNI"]
  ROUTER[":router<br/>router-android librouter.so<br/>loopback OpenAI-compatible"]
  FS[("app-private filesDir<br/>sessions/*.jsonl + workspaces/default")]

  UI -->|JSON commands| HOST
  HOST -->|JSON events| UI
  HOST --> CORE
  CORE --> ADAPTERS
  ADAPTERS --> FS
  ADAPTERS -->|HTTP 127.0.0.1 + Bearer| ROUTER
```

Границы:

- `mini-agent` (L0–L2 + чистые типы протокола) не импортирует Android, JNI, HTTP, файловую
  систему, SQLite или `aragent`/`pi-agent`. Он принимает порты L1 и отдаёт типизированные
  команды/события.
- `mini-agent-jni` (L3/L4) реализует порты: JSONL-журнал с lock, workspace, shell, router
  HTTP/SSE, approval-канал, JSON-кодек протокола и тонкую JNI-оболочку (`catch_unwind`,
  redaction, очередь событий). Доменных правил здесь нет.
- `android/mini-app` — минимальная Compose-сборка с тем же `minSdk 26`/`targetSdk 28` и
  правилами Android из слоистой архитектуры. Она добавляется в существующий Android-проект
  (`android/settings.gradle.kts`) и не зависит от старых `:app`, `:feature:*`, `:core:data`,
  `:core:native`. Тема и примитивы переиспользуются из `:core:ui`; минимальные router-классы
  копируются из `:core:native` (старые файлы не перемещаются и не удаляются).
- Роутер — существующий `router-android` как отдельный процесс/бинарь за контрактом
  `127.0.0.1` + OpenAI-compatible API. Rust-крейты не импортируют Go-код и не зависят от
  `CLIProxyAPI` напрямую.

**Осознанное упрощение v0:** ядро исполняется в процессе `:app` (внутри
`MiniAgentService`/JNI), а не в отдельном `:server` с AIDL. Шов протокола сохранён: перенос
engine в `:server` позже меняет только host-адаптер и не меняет core, JSON-схему и UI-код.

## 3. Дерево новых единиц и изоляция

```text
crates/mini-agent/                 L0–L2 + типы протокола (новый член существующего workspace)
crates/mini-agent-jni/             L3/L4: JSONL, workspace, exec, router HTTP/SSE, JNI (новый член)
android/mini-app/                  новая минимальная app-сборка в существующем android/ (dev.aragent.mini)
├── build.gradle.kts               application, minSdk 26/targetSdk 28, Compose, :core:ui, jniLibs
└── src/main/
    ├── AndroidManifest.xml        Activity, MiniAgentService (FGS), RouterService (:router)
    ├── kotlin/dev/aragent/mini/   MainActivity, ChatScreen, ViewModel, MiniAgentJni, MiniAgentService
    ├── kotlin/dev/aragent/core/nativebridge/
    │                              минимальные копии RouterJni/RouterService/RouterClient/RouterIpc/NativeLog
    └── jniLibs/arm64-v8a/         libminiagent.so + librouter.so (копируются CI)

router-android/                    существующий внешний роутер; не переписывается
```

Изменения в существующих файлах — только подключение новых единиц: `Cargo.toml` (члены
workspace), `android/settings.gradle.kts` (`:mini-app`), `.github/workflows/android-apk.yml`
(сборка `mini-agent-jni` и `:mini-app`), `Cargo.lock` (от новых пакетов, без новых внешних
зависимостей). Старые `crates/*`, `android/`-модули, их исходники и CI-джобы не удаляются и не
перемещаются; старый APK `dev.aragent.app` и его данные не затрагиваются. Минимальный CI-набор
собирает только `mini-agent`/`mini-agent-jni` и `android/mini-app` (плюс существующий роутер как
внешний артефакт).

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
события с `seq`, начиная с 1. В v0 пять типов событий:

```jsonl
{"type":"session.header","v":1,"session_id":"01J8Z...","created_at":1766300000000,"workspace":"default"}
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
| `Shell` | `exec(command, timeout, cancel)` | `/system/bin/sh -c` adapter | без секретов в env, kill process group, лимит вывода |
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
   определения четырёх tools; отправить `stream=true` в роутер.
3. Потоковые дельты отдавать как transient `assistant.delta`. По завершении записать
   `assistant.message` (текст и/или `tool_calls`).
4. Если `tool_calls` пусты — записать `turn.finished {status:"completed"}`.
5. Иначе для каждого вызова по порядку:
   - проверить имя и schema аргументов; неизвестный tool → `tool.result` с `ok:false`,
     `InvalidRequest`;
   - вычислить `Policy`; при `ask` запросить UI; отказ → `tool.result` с `Denied`;
   - выполнить tool; записать `tool.result` с ограниченным результатом или ошибкой;
   - перейти к следующей итерации модели. `max_steps` (конфиг, по умолчанию 8) завершает turn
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
| `read` | `path`, опционально `offset`, `limit` | читает UTF-8 текст в пределах workspace; максимальный размер/сдвиг ограничены |
| `write` | `path`, `content` | атомарная запись: temp в том же каталоге → `fsync` → `rename`; лимит размера |
| `edit` | `path`, `old`, `new` | замена ровно одного вхождения; 0 или >1 совпадений — ошибка без записи |
| `bash` | `command` | `/system/bin/sh -c` в workspace, timeout по умолчанию 30 с, лимит stdout/stderr |

Workspace по умолчанию — `<data_root>/workspaces/default`, права `0700`; файлы — `0600`.
`..`, абсолютные пути, выход через symlink и не-UTF-8 для текстовых операций отклоняются.
В v0 нет параллельных запишетелей: один активный turn выполняет tools последовательно в одном
workspace.

`bash` — это same-UID процесс, а не security sandbox: он видит доступные файлы процесса.
Поэтому окружение очищается (без API-ключей/секретов; только безопасный `PATH` и `HOME` внутри
workspace), вывод ограничивается, процесс запускается в отдельной группе и убивается всей группой
при отмене/timeout. Системный `/system/bin/sh` проверяется capability-пробой; при отсутствии —
`UnsupportedCapability`, без скрытого fallback.

Политика v0:

- `read` разрешён;
- `write`/`edit`/`bash` по умолчанию разрешены согласно D04, но конфиг хоста может перевести их
  в `ask` (или явный `deny` для отдельного tool);
- при `ask` без foreground UI или при уходе `MainActivity` в фон запрос немедленно становится
  `DeniedUnattended`; ответы `approval.respond` одноразовые и привязаны к `request_id`;
- никакие project-файлы/инструкции/расширения в v0 policy не добавляют.

## 8. Роутер и модель

`RouterModelGateway` — единственный `ModelGateway` v0:

- endpoint: `base_url` от хоста (`http://127.0.0.1:<port>`), путь `POST /v1/chat/completions`;
- заголовок `Authorization: Bearer <api_key>`; ключ хранится в Android host/Keystore и никогда
  не попадает в журнал, UI-состояние, prompt или окружение `bash`;
- запрос: `model` из конфигурации, `messages`, `tools` (OpenAI function schema), `tool_choice:
  "auto"`, `stream: true`; `model` не угадывается и не подменяется при ошибке;
- разбор SSE: `choices[0].delta.content` → текст, `delta.tool_calls` накапливаются по индексу
  до финального `assistant.message`, `[DONE]` закрывает поток; malformed JSON/SSE → `Protocol`;
- ошибки: 401/403 → `AuthRejected`, 429 → `RateLimited`, 4xx → `InvalidRequest`, 5xx/network →
  `Unavailable`/`Network`; тело ошибки обрезается и редактируется;
- redirects выключены; HTTP разрешён только для loopback; proxy environment не используется;
  автоматических retry в v0 нет (только явное действие пользователя).

Роутер — отдельный процесс/бинарь: его запуск и health относятся к Android host-адаптеру
(`RouterService`/`RouterSupervisor`). Если роутер не запущен или упал, сессии и журнал остаются
доступными, а `turn.prompt` возвращает типизированную `Unavailable` (`RouterUnavailable`) без
молчаливого перехода на другой endpoint. Management-панель/WebView в v0 не входит.

## 9. Протокол host ↔ UI/JNI

Транспорт v0 — JSON-объекты через JNI callback; этот же JSON-кодек использует `mini-agent-cli`
для тестов. Схема не зависит от Binder и может быть переведена на NDJSON/AIDL без изменения core.

Команда:

```json
{"v":1,"id":"cmd-1","method":"turn.prompt","params":{"session_id":"01J8Z...","prompt_id":"01J8Z...P","text":"..."}}
```

Ответ: `{"v":1,"id":"cmd-1","ok":true,"result":...}` либо
`{"v":1,"id":"cmd-1","ok":false,"error":{"code":"...","message":"...","retryable":false}}`.

Методы v0:

| Метод | Результат |
|---|---|
| `session.list` | `SessionSummary[]` (id, created_at, workspace, active-флаг) |
| `session.create` | создаёт файл/заголовок и открывает сессию; возвращает snapshot |
| `session.open` | закрывает активную, открывает указанную, возвращает snapshot истории и recovery-предупреждение |
| `session.delete` | закрывает активную при совпадении и идемпотентно удаляет файл; ошибки lock — `Conflict` |
| `turn.prompt` | принимает `prompt_id` + текст; возвращает `turn_id` или `Conflict` |
| `turn.cancel` | отменяет активный turn; идемпотентно |
| `approval.respond` | одноразовый ответ на `request_id`; устаревший → `Conflict`/`NotFound` |

События (callback):

- `turn.started` — `{session_id, turn_id}`;
- `assistant.delta` — transient `{session_id, turn_id, text}`;
- `assistant.message` — durable `{session_id, seq, turn_id, text, tool_calls?}`;
- `tool.started` — transient `{session_id, call_id, name}`;
- `tool.result` — durable `{session_id, seq, call_id, ok, content?, error?}`;
- `approval.requested` — `{request_id, session_id, call_id, tool, summary}`;
- `turn.finished` — durable `{session_id, seq, turn_id, status, error?, reason?}`.

Ошибки команд используют канонические классы:
`InvalidRequest`, `NotFound`, `Conflict`, `Cancelled`, `Timeout`, `Network`, `AuthRejected`,
`RateLimited`, `Unavailable`, `Denied`, `Protocol`, `Internal`. `SessionBusy` проецируется как
`Conflict`, `RouterUnavailable` — как `Unavailable` с безопасным `details.reason`; неизвестный
клиентский код не трактуется как успех. `approval.requested` не является durable-событием и не
переживает перезапуск; после рестарта никто не подтверждает разрешение автоматически.

## 10. Android host и минимальный UI

- `MiniAgentService` — foreground service (`specialUse` на API 34+, как в слоистой архитектуре)
  в процессе `:app`; владеет JNI-инициализацией, очередью команд и lifecycle runtime.
  UI и сервис находятся в одном процессе v0; `MainActivity` связана с сервисом локально.
- `MiniAgentJni` вызывает только четыре операции: `init(config)`, `send(command)`,
  `setForegroundActive(active)`, `shutdown()`. Все JNI-вызовы защищены `catch_unwind`; события
  отправляются в Kotlin через потокобезопасный callback и буферизуются в bounded queue.
- `RouterService` (`:router`) запускает существующий `librouter.so`; host передаёт агенту
  только loopback base URL и opaque API-key. Если `:router` недоступен, UI показывает
  состояние «роутер недоступен»; открытие/удаление сессий продолжает работать.
- Единственный экран `ChatScreen` (Material 3): выбор/создание/удаление сессии, лента
  сообщений, потоковый ответ, карточки tool, поле ввода, Send/Cancel, модальный диалог
  approval, баннер ошибки. ViewModel хранит только UI-проекцию; после create/open/delete
  список перечитывается из `session.list`, а не правится локальной эвристикой.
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
| Роутер недоступен/500/таймаут | `Unavailable`/`Network`/`Timeout`; журнал не повреждается, fallback отсутствует, retry только вручную |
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
   fake router + тест потока, tool cycle, отмены и отсутствия retry.
4. **M3 — Android host:** `android/mini-app` + JNI + `MiniAgentService` + `ChatScreen`; JVM-тесты
   ViewModel/JSON и smoke-проверка запуска; сборка и 16 KB/ELF проверки в CI. `MiniAgentService`
   и минимальные router-классы добавляются в `mini-app`; старые `:core:native`/`:app` остаются
   нетронутыми и не подключаются.
5. **M4 — реальный роутер:** существующий `router-android` как отдельный процесс; smoke на
   устройстве/эмуляторе: список/создание/открытие/удаление, prompt, tool, cancel, роутер down,
   фон/approval; фиксировать фактические ограничения Android/OEM.

Расширение после v0 идёт без переписывания core: индекс — за `SessionLog`; сабагенты —
`kind=worker` и дочерний журнал; компакция — событие `context.compacted`; MCP/LSP/плагины —
через `ExtensionHost`; `:server` — через Binder-адаптер того же JSON-протокола; прямые
провайдеры — через новый `ModelGateway` adapter.

## 13. Открытые решения перед реализацией

- [ ] Утвердить добавление `crates/mini-agent` + `crates/mini-agent-jni` в существующий Cargo
      workspace и `:mini-app` в существующий Android-проект, временный `applicationId`
      (`dev.aragent.mini`); старые модули не удаляются и не подключаются.
- [ ] Утвердить v0-набор tools (`read`/`write`/`edit`/`bash`) и `Ask`-режим для write/edit/bash
      (при сохранении D04 allow-default в host-конфиге).
- [ ] Утвердить перенос отдельного `:server`/AIDL на следующий этап (v0 — один `:app` процесса
      с JNI, за тем же JSON-протоколом).
- [ ] Утвердить лимиты v0: максимальный размер сообщения/результата, `max_steps`, таймаут
      `bash`, число отображаемых сессий.
- [ ] Утвердить, что управление роутером/WebView-панель в v0 отсутствует; роутер — внешний
      процесс и источник модели/ключей.

Связанные документы:
[слоистая архитектура](native-android-agent-architecture.md),
[решения D04/D50](../decisions/architecture-decisions.md),
[Android APK design](android-apk-agent-design.md).
