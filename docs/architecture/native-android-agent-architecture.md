---
title: "Слоистая архитектура нативного Android-агента"
kind: architecture
status: draft
date: 2026-12-21
updated: 2026-12-21
domain: core
---

# Слоистая архитектура нативного Android-агента

Статус: **draft / архитектурный проект**. Документ не является нормативным решением до утверждения
пользователем и внесения новых решений в [журнал решений](../decisions/architecture-decisions.md)
или [целевой журнал](../decisions/omp-discussion-2026-11-29.md). Текущая реализация зафиксирована в
[handoff](../status/handoff.md), [C4-снимке](c4-context.md) и
[Android APK design](android-apk-agent-design.md); их факты не переписываются этим проектом.

Ход работы и ветви исследования записаны в
[worklog](../status/layered-architecture-design-worklog.md). Входные решения, зафиксированные перед
проектированием: Android-поставка только `Flavor B` (`minSdk 26`, `targetSdk 28`, `arm64-v8a`,
sideload/F-Droid, без Google Play); отдельные процессы `:server` (app-server + FGS) и `:router`;
UI — тонкий клиент; канонический JSONL event log на сессию + пересобираемый SQLite-индекс;
app-private workspace + SAF import/export; провайдеры сейчас router-only с заделом под catalog/wire;
гибридная модель расширений; Shizuku/root/Termux — только opt-in break-glass.

Термины `цель`, `факт`, `историческое` и `отложено` используются в смысле
[docs/README](../README.md). Слова «должен» ниже означают архитектурное требование к реализации;
пометка **[открыто]** — вопрос, который ещё нельзя считать решённым.

## 1. Назначение и внешние ограничения

Проект задаёт чистый, переносимый Rust-центр (`L0`–`L2`) для нативного Android-агента, который
можно использовать из `:server`, CLI/TUI, ACP и тестов без Android/JNI-зависимостей ядра.

Ограничения-инварианты, общие для всех слоёв:

- **Один центр истины — append-only журнал событий сессии.** SQLite-индекс, проекции UI и
  производные кэши удаляемы и пересобираемы; они не являются владельцем истории.
- **Ядро не знает Android, JNI, Compose, Go-роутер, HTTP или SQLite.** Платформа, транспорт и
  хранилище подключаются через порты `L1`.
- **Same-UID — не граница безопасности.** Отдельные процессы и worktree дают отказоустойчивость,
  но не защищают от кода с тем же UID. Реальная граница — app sandbox и `isolatedProcess`; политика
  инструментов — отдельная ось, а не OS sandbox.
- **Один writer на сессию.** Lease принадлежит владельцу сессии и освобождается синхронно;
  обработчики, тулы, подписки и UI не удерживают writer после закрытия сессии.
- **Побочные эффекты не повторяются автоматически.** Сначала фиксируется намерение/вход, затем
  эффект и результат. Потеря ответа не превращается в «не выполнен» или «выполнен»: внутренний
  признак неопределённого исхода блокирует авто-retry, но не вводит нового пользовательского
  статуса (см. D16).
- **Policy fail-closed.** `deny > ask > allow`; deny нельзя отменить другим слоем; проектный слой
  может только сузить права; в фоне и при отсутствии UI запрос `ask` становится `deny`.
- **Секреты не пересекают модельные, логовые и UI-границы.** Внутри ядра — только непрозрачные
  ссылки; значения хранятся в Keystore/credential-адаптере; логи и ошибки редактируются на выходе.
- **Без автоматического продолжения после запуска/сбоя.** Восстанавливается только сохранённое
  состояние; продолжение — явное действие пользователя/клиента (D16).
- **Поставка не зависит от Google Play/GMS.** `Flavor B` собирается и ставится sideload/F-Droid;
  license/notice и 16 KB alignment входят в CI-гейты.

## 2. Дерево архитектуры проекта

Документ описывает **архитектуру проекта** — кода, модулей, процессов и развёртывания. Каталог
`docs/` является документацией о проекте и не является архитектурным слоем или компонентом
runtime. Ветви исследования и журнал проектирования вынесены в
[worklog](../status/layered-architecture-design-worklog.md); ниже — дерево кода и сборки.

```text
rust-agent/                              проект (слои L0–L4 определены в §3)
├── crates/                              Rust workspace
│   ├── aragent-domain/                  L0: доменные типы, события, инварианты, policy-решения
│   ├── aragent-ports/                   L1: контракты на границе ядра (без реализаций)
│   ├── aragent-engine/                  L2: runtime/loop, context, tools, subagents, workspace,
│   │                                       providers, extensions — применение (application) правил
│   ├── aragent-app-server/              L2: AppServer, SessionRegistry/SessionActor, команды/события
│   │                                       (транспорт-нейтрально, без wire-кодеков)
│   ├── aragent-transport/               L3a: driving adapters — Binder/NDJSON/ACP controllers/codecs,
│   │                                       CLI/stdio adapters, UI-протокольные адаптеры
│   ├── aragent-store-jsonl/             L3b: driven adapters — JSONL writer/lease, rebuildable SQLite index,
│   │                                       blobs, workspace FS, SAF gateway, export
│   ├── aragent-providers/               L3b: catalog/overlay/discovery, wire adapters, HTTP/SSE, resolver,
│   │                                       router client, auth/credential adapters
│   ├── aragent-extensions/              L3b: MCP/LSP/plugin hosts, trust store, discovery, isolated clients
│   ├── aragent-platform-adapters/       L3b: exec/process, Keystore, logging/redaction, diagnostics
│   ├── aragent-jni/                     L4: JNI host + Android service/AIDL bridge — composition root :server
│   ├── aragent-cli/ и aragent (bin)      L4: CLI/TUI/ACP entry points, composition roots
│   ├── pi-ast, pi-grep-pattern, pi-walker, pi-shell, pi-builtins,
│   │   pi-iso, pi-vcs, pi-sys, vendor/brush-core  reusable libraries / driven adapters
│   └── router-android/                  L4: отдельный Go-процесс :router (CLIProxyAPI, c-shared)

android/                                 Android APK
├── :app                                 L4: presentation host + composition root (Activity/NavHost, DI, theme)
├── :feature:chat|projects|sessions|router  L4: presentation — Compose screens + ViewModel state holders (UDF)
├── :core:ui                             L4: presentation support — Material 3 tokens/components/icons
├── :core:data                           L3a: UI-facing protocol client adapter, DTO, repositories/connection
└── :core:native                         L4 host + L3b platform adapters: AIDL/JNI host, FGS, router client,
                                           Keystore/log

docs/                                    документация о проекте (не слой и не импортируется кодом)
scripts/, .github/                       CI/проверки и утилиты (не runtime-компоненты)
```

Границы процессов (`:app`, `:server`, `:router`) — развёртывание и отказоустойчивость, а не
слои бизнес-логики. `:app`/`:feature:*` — presentation (UI) слой Android-приложения; Rust-ядро
работает в `:server`, а `:router` — внешний Go-процесс за адаптером `RouterControl`.

## 3. Слои и правила зависимостей

### 3.1 Слои проекта (уточнение)

Нумерация L0–L4 — рабочая шкала зависимостей **проекта**, а не утверждение, что Clean Architecture
или Android architecture состоят из пяти уровней. Канонические модели:

- **Hexagonal (Cockburn):** домен/приложение — `inside`, порты лежат на границе `inside`, снаружи
  находятся `primary/driving` и `secondary/driven` адаптеры. Порты — контракты ядра, а не слой
  бизнес-правил.
- **Clean Architecture:** Entities и Use Cases (`application business rules`) — внутри;
  Interface Adapters и Frameworks & Drivers — снаружи; dependency rule направлен только внутрь.
- **Android official (Guide to app architecture):** UI layer (Compose + ViewModel/state holders,
  UDF), Data layer (repositories/data sources), optional Domain layer (use cases) и SSOT. Эти слои
  описывают **Android-клиент**, а не серверный Rust-движок.

Поэтому в нашем проекте:

- **L1 Ports — не бизнес-слой**, а граница ядра: интерфейсы/DTO, владеемые L2/L0 и вынесенные в
  отдельный crate ради инверсии зависимостей. L1 не содержит поведения, I/O и адаптеров.
- **L3 разделён на L3a Driving (primary) adapters и L3b Driven (secondary) adapters.** Это два
  разных направления адаптеров; они не импортируют друг друга. Смешивать их в одном «L3» нельзя:
  driving-адаптеры вызывают use cases L2, а driven-адаптеры реализуют порты L1 и вызываются из L2
  только через порты.
- **L4 разделён на composition roots/hosts и presentation/UI.** `:server`, CLI/ACP entry points,
  `:router`, тесты и `:app` как composition root — хосты/композиция; `:app`/`:feature:*`/`:core:ui`
  как Compose UI + ViewModels — presentation. UI-код зависит от L3a (протокол/DTO), но не от Rust L2.
- **`docs/` не является архитектурным слоем проекта.** Оно документирует код, модули, процессы и
  решения, не импортируется кодом и не является runtime-компонентом.

| Слой | Содержимое | Зависит от | Запрещено |
|---|---|---|---|
| **L0 Domain** | opaque ID/ULID, `EventEnvelope`, состояние сессии/turn/task, сообщения, policy-решения, схемы и тиры инструментов, типы каталога моделей, ошибки, бюджеты | ничего (std/core) | I/O, async runtime, Android, reqwest, rusqlite, БД, UI, глобальные синглтоны |
| **L1 Ports / contracts** (граница ядра, не слой поведения) | трейты и DTO на швах: `EventLog`, `SessionIndex`, `BlobStore`, `WorkspaceFs`, `ProcessHost`, `ExecBackend`, `ModelGateway`, `CredentialStore`, `ApprovalChannel`, `ExtensionHost`, `RouterControl`, `Clock`, `LogSink` | L0 | конкретные адаптеры; бизнес-логика; хранение состояния в трейте |
| **L2 Application / Engine** | `AppServer`, `SessionRegistry`/`SessionActor`, `TurnCoordinator`, `ContextService`, `SubagentService`, `ToolExecutor`, `PolicyEngine`, `WorkspaceCoordinator`, `ProviderService`, `ExtensionManager`, `RecoveryService` | L0, L1 | импорт L3a/L3b/L4; Android/JNI; сетевые/файловые вызовы напрямую; хранение session-объектов в глобальных реестрах без владельца |
| **L3a Driving / primary adapters** | Binder/AIDL, NDJSON/stdio, ACP and CLI codecs/controllers; UI protocol client/repositories/DTO-адаптеры (`:core:data`) | L2 (вызов use cases), L0 (DTO), при необходимости L1 | бизнес-правила; прямые вызовы driven-адаптеров L3b; хранение session state вне L2; импорт UI |
| **L3b Driven / secondary adapters** | JSONL/SQLite/blob/FS/SAF, HTTP/SSE/wire, router client, exec/isolatedProcess, MCP/LSP clients, Keystore/redaction/log | L1 (реализует порты), L0 | импорт L2/L3a/L4; бизнес-решения; удержание session-writer в callback/статических полях |
| **L4 Composition roots / hosts / presentation** | `:server` composer + FGS/JNI, `:router` Go process, CLI/TUI/ACP entry points, tests; Android `:app`/`:feature:*` Compose + ViewModel + `:core:ui`; `:core:native` platform host | L0–L3; UI — только L3a/DTO | бизнес-логика в Activity/Service/композиции; direct UI→L2; передача секретов в UI/модель; canonical state в Android-компонентах |

**Направление зависимостей (исправлено):**

- Внутри ядра: `L2 → L1 → L0`; L1 зависит только от L0; L0 не зависит ни от чего. L2 не импортирует
  L3a, L3b или L4 и конкретные адаптеры.
- **Driving adapters (L3a)** направлены внутрь: декодируют вход и вызывают use cases L2, используя
  DTO L0; они не содержат бизнес-правил и не импортируют L3b.
- **Driven adapters (L3b)** реализуют порты L1 и используют L0; L2 знает только порт L1. Конкретный
  L3b выбирается и внедряется composition root L4.
- **L4 composition roots** создают engine и адаптеры и связывают их; `:app` UI как presentation
  зависит от L3a-клиента/DTO, но не от Rust-движка. Адаптеры L3a и L3b не импортируют друг друга.
- Один адаптер может реализовывать несколько портов, но не должен становиться владельцем доменного
  состояния. Глобальные синглтоны и service locator в L0–L2 запрещены; зависимости передаются явно.

```mermaid
flowchart TB
  UI["L4 · Presentation / Android UI<br/>:app + :feature:* + :core:ui<br/>Compose, ViewModels/state holders, UDF"]
  HOST["L4 · Composition roots / hosts<br/>:server FGS + JNI + DI · :router Go<br/>CLI/TUI/ACP entries · tests"]
  L3A["L3a · Driving / primary adapters<br/>Binder/NDJSON/ACP controllers/codecs · CLI/stdio<br/>UI protocol client/repositories (:core:data)"]
  L3B["L3b · Driven / secondary adapters<br/>JSONL/SQLite/blobs · providers HTTP/wire · exec/isolatedProcess<br/>MCP/LSP · Keystore/log/redaction"]
  L2["L2 · Application / Engine<br/>AppServer · SessionActor · Turn/Context · Tools/Policy<br/>Workspace · Providers · Extensions"]
  L1["L1 · Ports / contracts (owned by core)<br/>interfaces + boundary DTOs"]
  L0["L0 · Domain<br/>IDs, events, state machines, policy decisions, catalog types, errors"]

  UI --> L3A
  HOST --> L2
  HOST --> L3A
  HOST --> L3B
  L3A --> L2
  L3A --> L0
  L3B --> L1
  L3B --> L0
  L2 --> L1
  L2 --> L0
  L1 --> L0
```

### 3.2 Соответствие каноническим моделям и правила Android architecture

| Наш уровень | Hexagonal (Cockburn) | Clean Architecture | Android official |
|---|---|---|---|
| **L0 Domain** | inside / domain model | Entities / enterprise business rules | Domain model (не Android-приложение; ядро на серверной стороне) |
| **L1 Ports** | ports on the inside boundary (primary/secondary ports) | gateways/interfaces у use cases/entities | Контракты между слоями; не UI/Data-слой и не бизнес-слой |
| **L2 Engine/AppServer** | inside: application use cases | Application Business Rules / Use Cases | Серверный use-case/domain-слой; Android optional Domain layer — другое понятие на клиенте |
| **L3a Driving adapters** | primary/driving adapters | Interface Adapters (controllers) + input gateways | UI→Data-граница: `:core:data` protocol client/repositories, Binder/ACP/CLI transport |
| **L3b Driven adapters** | secondary/driven adapters | Interface Adapters (gateways/presenters) + Frameworks & Drivers | Data layer (repositories/data sources) на стороне engine; HTTP/FS/SQLite/exec |
| **L4 Hosts / composition / presentation** | outside/application entry + composition | Frameworks & Drivers + composition root | Android UI layer (Compose, ViewModel, state holders, UDF) + компоненты Android/DI/FGS-хост |

**Android rules (Developer.android.com — Guide to app architecture, Architecture recommendations):**

1. **UDF:** ViewModel/state holder отдаёт `uiState: StateFlow`; UI отправляет события вниз, состояние
   течёт вниз. Compose читает состояние через `collectAsStateWithLifecycle()`; ViewModel не держит
   `Activity`/`Context`/`Resources` и lifecycle-типы.
2. **SSOT:** каноническое состояние сессий/turns живёт в app-server + JSONL-журнале; Android
   repository/ViewModel/StateFlow — производные проекции. Activity/Service/Composable не владеют
   каноническим состоянием; после пересоздания/переподключения состояние восстанавливается из
   протокола/журнала.
3. **UI слой не знает Rust:** `:app`/`:feature:*`/`:core:ui` не импортируют L2/L3b Rust, JNI,
   `AgentConnection`, AIDL и Binder-типы напрямую; они зависят от `:core:data` (DTO/репозитории/
   протокольный клиент) и `:core:ui`.
4. **Android Data layer = `:core:data` (L3a для UI):** repositories и protocol client скрывают
   AIDL/JNI/JSON-детали; ViewModel не вызывает data source/сеть/JNI напрямую. Business policy,
   approval, turn-инварианты и budget-решения остаются в Rust L2, не дублируются в Kotlin.
5. **Optional Android Domain layer** (use cases) не обязателен: для нашего клиента достаточно
   protocol/repositories; если появится нетривиальная UI-only логика, её место — Kotlin use case
   слой, но не перенос L2-правил.
6. **State holders:** screen-level ViewModel на destination; для переиспользуемых Compose-компонентов
   — plain state holder/hoisted state. Не использовать `AndroidViewModel`/Application в ViewModel
   без явной причины.
7. **Modules:** `:app` — composition root + presentation host; `:feature:*` зависят только от
   `:core:data` и `:core:ui`; `:core:ui` не зависит от data/domain; `:core:data` без Compose/Android
   UI; `:core:native` — platform host/adapters без UI; `:app` может зависеть от `:core:native` для
   packaging/manifest и внедрения (DI), но UI-код feature-модулей не импортирует его. Циклы
   запрещены; публичный API модуля минимален (`implementation` по умолчанию, `api` только осознанно).
8. **DI:** constructor injection и явный composition root; Hilt не вводится автоматически, пока не
   принято отдельное решение — существующие зависимости и явная композиция сохраняются.

### 3.3 Целевые модули/крейты и соответствие текущему коду

Выделение в отдельные крейты — целевая форма; на миграции допускаются модули внутри существующих
пакетов, если правила зависимостей проверяются CI. Не каждая строка таблицы обязана стать новым
crate сразу; колонка «слой» — архитектурная роль, а не размер каталога.

| Целевой модуль/крейт | Слой | Текущие корни/файлы-доноры | Роль |
|---|---|---|---|
| `aragent-domain` | L0 | `crates/aragent/src/{session.rs,session_store.rs}` типы; `crates/pi-agent/src/{state.rs,provider.rs}` типы | события, сессии, сообщения, turn/task, policy, tool schema, ошибки |
| `aragent-ports` | L1 | новые трейты; `crates/pi-agent/src/{tool.rs,durable.rs,process_broker/}` швы | все внешние контракты (без реализаций) |
| `aragent-engine` | L2 | `crates/pi-agent/src/{loop.rs,compaction.rs,supervisor.rs,subagent_lifecycle.rs,tools/}`; оркестрация `crates/aragent/src/runtime.rs` | loop, context, turn, subagents, tools pipeline, providers/extensions orchestration, recovery |
| `aragent-app-server` | L2 | `crates/aragent/src/rpc/session.rs` оркестрация, `rpc/mode.rs` app-server фасад | команды/события и владение сессиями транспорт-нейтрально; без wire-кодеков |
| `aragent-transport` | L3a | `crates/aragent/src/rpc/{frame.rs,event_wire.rs,host_tools.rs}`, `crates/aragent/src/acp/`, `crates/aragent-jni` client side | NDJSON/Binder/ACP/CLI codecs и controllers; преобразуют вход в вызовы L2 |
| `aragent-store-jsonl` | L3b | `crates/aragent/src/{session_store.rs,durable_session.rs,session_export.rs}` (замена SQLite-канона) | JSONL writer/lease, SQLite index, blobs, workspace FS, SAF gateway, export |
| `aragent-providers` | L3b | `crates/pi-agent/src/{provider.rs,provider_anthropic.rs,provider_ollama.rs,provider/}`, `crates/aragent/src/{catalog.rs,local_models.rs}`, `crates/aragent/src/rpc/auth.rs` | catalog, wire adapters, router client, auth/redaction |
| `aragent-extensions` | L3b | `crates/pi-agent/src/{mcp/,lsp/}`, `crates/aragent/src/trust.rs` | MCP/LSP/plugins/hosts, trust store, discovery |
| `aragent-platform-adapters` | L3b | `crates/pi-sys`, `crates/pi-iso`, `crates/pi-vcs`; `crates/aragent/src/{local_cmd.rs,auth/error.rs}`; Keystore/log bridges | exec/process, FGS capability bridge, Keystore, redaction/log/ diagnostics |
| `aragent-jni` | L4 | `crates/aragent-jni/src/*`; `android/core/native` host side | JNI lifecycle, Android host bridge, AIDL service side, composition root `:server` |
| `router-android` | L4 | `router-android/*`, `android/core/data/router/*` (client boundary) | Go CPA process, loopback endpoint, management bridge |
| Android `:core:data` | L3a (UI client) | `android/core/data/src/main/kotlin/dev/aragent/core/data/**`; текущий `AgentConnection` в `:app` | protocol client, DTO, repositories/state flows для UI; без Compose и business policy |
| `pi-agent` / `aragent` | L2/L3a/L3b/L4 переходно | как сегодня, но с запретом новых зависимостей L2→L3a/L3b/L4 | постепенная экстракция; новые фичи сразу кладутся в целевой слой |

Текущие `pi-ast`, `pi-grep-pattern`, `pi-walker`, `pi-shell`, `pi-builtins`, `pi-iso`, `pi-vcs`,
`pi-sys` и `vendor/brush-core` остаются переиспользуемыми библиотеками/адаптерами; доменное ядро
не должно зависеть от них напрямую. Переходные границы `rpc/` в `aragent` сейчас смешивают
оркестрацию и wire-кодеки: при миграции оркестрация остаётся в `aragent-app-server` (L2), а
кодеки/контроллеры выносятся в `aragent-transport` (L3a).

## 4. L0 — доменное ядро

Ядро задаёт типы и инварианты, из которых выводится всё остальное. Оно не знает ни формата файла
журнала, ни SQLite, ни HTTP, ни Binder.

### 4.1 Идентичность, агрегаты и события

- `SessionId`, `EventId`, `TurnId`, `MessageId`, `ToolCallId`, `SubagentId`, `WorkspaceId`,
  `ProviderId`, `ModelKey`, `ExtensionId` — непрозрачные типы (для генерируемых ID — ULID).
  `:` не используется как разделитель в ID; kind/parent задаются полями, а не синтаксисом.
- `Session` — агрегат с неизменяемыми `id`, `kind` (`user | worker`), `parent_session_id`,
  `created_at` и проектируемой из событий мета-информацией (`title`, `workspace_id`, активная
  ветвь, статус). Сессия не бывает «открыта» или «закрыта» в домене: это свойство жизни runtime.
- `WorkSession` (`kind=user`) — пользовательская ветвь/диалог. `WorkerSession` (`kind=worker`) —
  дочерняя сессия субагента, всегда с `parent_session_id` и владельцем-родителем. `kind` и
  `parent_session_id` неизменяемы. Пользовательский fork также может иметь `parent_session_id`
  как провенанс; фильтр пользовательского списка — по `kind=user`, а не по `parent_session_id`.
- Событие домена — `EventEnvelope`: `seq` (непрерывный с 1 в пределах сессии), `event_id` (ULID),
  `parent_event_id` (родитель в дереве диалога), `type`, `ts_ms`, `causation_id`/`correlation_id`,
  `schema_version`, `payload`. Append-only: событие не переписывается и не удаляется; откат
  ветвления — новый `parent_event_id`/новый leaf, а не удаление событий.
- Дерево диалога: события образуют дерево (`parent_event_id`), а активная ветвь — указатель
  `leaf_event_id`. Переключение ветви — явное событие/состояние сессии, которое можно
  реконструировать после рестарта; порядок `seq` — сквозной порядок записи, не порядок ветви.
- Сообщения и инструменты — типизированные события:
  - `message.created` (роль, content-блоки, модель/провайдер для ассистента, usage);
  - `tool.started` (id вызова, tool id, валидированные аргументы; начало обработки/намерение, а не
    разрешение и не запуск side effect), `tool.completed` / `tool.failed` (включая
    `PolicyDenied`/`ApprovalDenied`) / `tool.cancelled`;
  - `turn.started` / `turn.finished` (статус `completed|failed|cancelled` и причина);
  - `context.compacted` (границы, ссылка на summary-blob, стратегия);
  - `session.branch_summary`, `session.head_changed`, `subagent.spawned`, `subagent.finished`.
- **Побочный эффект не начинается без записи намерения.** Перед policy/approval и исполнением
  tool runtime фиксирует `tool.started`; после возврата — терминальное событие. Если процесс умер
  между ними, при восстановлении вызов остаётся незавершённым и **не повторяется автоматически**
  (см. D16). Отказ policy/approval также получает терминальное `tool.failed`, иначе модель и
  replay не увидят результата вызова. Внутренний признак неопределённого исхода используется
  только для запрета авто-повтора и reconciliation; пользовательского статуса «неизвестно» ядро
  не вводит.
- **Секреты не входят в payload событий.** Payload содержит только ссылки/артефакты и
  отредактированные представления; значения секретов принадлежат хранилищу секретов.

### 4.2 Формат и контракт хранения

Каноническая единица хранения — **append-only JSONL-файл на сессию**; SQLite и любые проекции —
производные. Формат ниже — проектируемый контракт (поля/имена типов подлежат фиксации в
отдельной схеме; версия обязательна в заголовке и каждом конверте).

```jsonl
{"t":"session.header","schema":1,"session_id":"01J...","kind":"user","parent_session_id":null,"workspace_id":"01J...","created_at":1766300000000}
{"seq":1,"event_id":"01J...A","parent_event_id":null,"type":"message.created","ts_ms":1766300000001,"data":{"message_id":"01J...","role":"user","content":[{"type":"text","text":"..."}]}}
{"seq":2,"event_id":"01J...B","parent_event_id":"01J...A","type":"tool.started","ts_ms":1766300000002,"data":{"call_id":"01J...","tool":"fs.read","args":{"path":"src/lib.rs"}}}
{"seq":3,"event_id":"01J...C","parent_event_id":"01J...B","type":"tool.completed","ts_ms":1766300000003,"data":{"call_id":"01J...","status":"ok","result_ref":"blob:sha256:..."}}
```

Инварианты формата и записи:

- `seq` начинается с 1, монотонен и не имеет пропусков; запись принимает `expected_seq` и
  отклоняет конфликт. `event_id` уникален; повтор с тем же `event_id`/idempotency key и тем же
  содержимым идемпотентен, с другим содержимым — конфликт.
- Заголовок фиксирует `schema`, `session_id`, `kind`, `parent_session_id`, `workspace_id`;
  неизвестная версия схемы → отказ записи (read-only/open-as-new запрещён). Событие сначала
  дописывается durable-адаптером, потом становится видимым подписчикам; подписчик не может увидеть
  то, чего нет в логе.
- Один сессионный writer lease удерживает эксклюзивный OS-lock на sidecar `<session>.lock`;
  lease/generation записывается для диагностики и защиты от устаревшего писателя. Lock снимается
  синхронно при закрытии сессии/остановке writer-потока; OS снимает lock при смерти процесса.
- Запись идёт чанками/строками с политикой durability, определённой в адаптере (`fsync`/групповой
  `fsync`); без явного `fsync` приложение обещает только software-crash durability, а не
  сохранность при потере питания. Политика не прячется в домене, но тестируется.
- Big payload не встраивается в JSONL: content-addressed `BlobStore` (`sha256`) + ссылки
  `blob:sha256:<hex>`; `BlobStore` дедуплицирует и не удаляет объект, пока на него есть ссылка.
- **Восстановление при открытии:** скан до последней целой строки; недописанный хвост сохраняется
  в отдельный quarantine-артефакт для диагностики и не становится событием; неполные tool-call
  выявляются fold’ом; `head`/ветвь восстанавливаются из событий; индекс помечается dirty и
  пересобирается. Автопродолжение turn запрещено.
- **Fork:** новая сессия получает новый `SessionId` и копию префикса до границы (скопированные
  события получают новые `event_id`, новый `session_id`, `seq` с 1 и provenance на исходные
  `session_id`/`event_id`; `parent_event_id` переводится на скопированного родителя; blob-ссылки
  общие). Исходная сессия не изменяется. **Компакция:** `context.compacted` фиксирует границу и summary-blob;
  исходные события остаются в логе; активный контекст строится как последний валидный summary +
  события после границы. **Branch summary** — отдельное событие для навигации по дереву.
- **Удаление:** идемпотентно; удаление пользовательской сессии удаляет её `kind=worker` потомков
  в одной операции координатора, но не `kind=user` форки/независимые сессии. Worker-сессия не
  удаляется отдельной пользовательской командой; worker-сирота после сбоя допускается только как
  диагностический случай для GC/cleanup, а не как скрытая строка UI. Активную сессию с writer lease
  удалять нельзя: сначала явный close/cancel; UI может удалить только после подтверждения runtime.
- **Индекс:** SQLite (`filesDir/.../index.db`) содержит только производные строки
  (`sessions`, `session_events` при необходимости, counts/head/last_seq, `schema_meta`) и может
  быть удалён/пересобран из JSONL. Индекс не является владельцем истины и не хранит секреты.
  Ошибка индекса не ломает запись события: лог остаётся каноническим, индекс помечается dirty.

Основание выбора: dual-surface модель Codex (rollout JSONL как durable replay-формат + SQLite
как queryable metadata index) и опыт оригинального TypeScript OMP, где JSONL дерево
(`id/parentId/leafId`) является основой сессии. В отличие от `SqlSessionStorage` в TS-оригинале
(хранение готового JSONL как blob в SQL без реляционных запросов), наш SQLite — именно
пересобираемый индекс. (См. [Codex rollout](https://github.com/openai/codex/blob/main/codex-rs/rollout/src/recorder.rs),
[Codex thread-store](https://github.com/openai/codex/blob/main/codex-rs/thread-store/src/local/mod.rs);
локальные якоря TS-оригинала: `packages/coding-agent/src/session/session-storage.ts:15-74`,
`packages/coding-agent/src/session/sql-session-storage.ts:13-22`.)

## 5. L1 — порты и контракты

Порты — единственный шов между engine и внешним миром. Они возвращают доменные типы/ошибки и не
раскрывают SQL/HTTP/Binder/Android. Для тестов каждый порт имеет in-memory/fake реализацию.

| Порт | Назначение и ключевые операции | Адаптеры (L3b/L4) | Инварианты |
|---|---|---|---|
| `EventLog` | `open_writer(session, lease) -> SessionWriter`; `append(expected_seq, envelope)`; `replay(session, after_seq, limit)`; `scan(session)`; `truncate_damaged_tail` (только при открытии) | JSONL/файлы; in-memory (tests) | один writer, `seq` без разрывов, commit-before-publish, durable до ответа `append` |
| `SessionIndex` | `list/query/search summaries`; `upsert`; `mark_dirty/rebuild`; `delete` (идемпотентно) | rebuildable SQLite; in-memory | не источник истины; ошибка не теряет события; фильтр `kind`/`parent` в API, а не в UI |
| `BlobStore` | `put(bytes) -> BlobRef`; `get(BlobRef)`; `retain/release`; GC | app-private content-addressed FS | content-addressed, атомарная запись temp+rename, GC только по refcount/живым ссылкам |
| `WorkspaceFs` | список/чтение/запись/rename/stat; пути относительно capability-root; `snapshot/restore`; версия файла | FS adapter + SAF import/export gateway | нет выхода за root; нет symlink escape; write — temp+fsync+rename; версия для конфликта |
| `ProcessHost` / `ExecBackend` | `probe()` capabilities; spawn с argv/env-allowlist/cwd/FD; stdout/stderr/PTY; timeout/cancel/kill-tree; exit info | system/bundled exec, in-process, isolatedProcess host, optional Termux/Shizuku/root | capability-probed; без shell-конкатенации; без секретов в env; процесс-группа и reap; лимиты |
| `ModelGateway` | `stream(request, cancel) -> ModelStream`; `capabilities`; нормализованные события/ошибки | router HTTP/SSE; future direct wire adapters | один контракт для router/direct; диалект по `ResolvedModel`; никаких имён моделей в UI |
| `CredentialStore` | выдать `CredentialRef`/opaque handle; использовать секрет только внутри адаптера; refresh/revoke | Android Keystore adapter; router-managed credentials; in-memory tests | секрет не пересекает L0/L2/UI/event/log; single-flight refresh; scope per provider/router |
| `ApprovalChannel` | `request(ApprovalRequest, cancel) -> AllowOnce/AllowAlways/Deny` | Android UI Binder; ACP `session/request_permission`; headless deny | не engine policy; отсутствие UI/фон → deny; ответ только на конкретный request id |
| `ExtensionHost` | discovery/trusted descriptors; `call_tool`; `list_changed`; health; revoke | MCP remote/stdio, LSP, bundled plugin isolatedProcess | недоверенное = isolated/remote; аннотации — данные; изменения manifest → re-approval |
| `RouterControl` | start/stop/health/connect; получить loopback endpoint+token handle | Android `:router` service bridge | router loopback-only; токен только opaque; падение router — typed unavailable, без silent fallback |
| `Clock`, `LogSink`/`DiagnosticsSink`, `ConfigSource` | время/таймеры; структурированные события и redaction; слои конфигурации | Android/JNI, CLI/TUI, tests | монотонные часы для таймаутов; логи не содержат секретов/полных payload по умолчанию |

Порт не должен владеть сессионным состоянием в глобальной переменной. Любые внутренние URL/URI
(`artifact://`, `history://`, `skill://`, `mcp://` и т. п.) регистрируются **instance-scoped
router’ом сессии** и исчезают при её закрытии; глобальных singleton-реестров, удерживающих
`Arc<Session>`/`Arc<Writer>`, быть не должно (ср. проблемное место TS: `InternalUrlRouter.instance()`
и `activeSkills` в `packages/coding-agent/src/internal-urls/router.ts:1-57`).

## 6. L2 — app-server, runtime и контекст

### 6.1 AppServer и владение сессией

- `AppServer` — долгоживущий сервис `:server`: принимает команды, держит `SessionRegistry`,
  подписки, `RouterControl`, `ProviderService`, `ExtensionManager`, `ConfigStore`, `LogSink`.
  Его состояние — runtime-состояние; durability — только JSONL+index.
- `SessionRegistry` владеет `SessionActor` по `SessionId`. `SessionActor` — единственный владелец
  `SessionWriter` (lease), сессионного дерева в памяти, `InternalUrlRouter`, подписок и
  выполняющегося turn. Никто вне actor не хранит `Arc<SessionWriter>`/`Session` для записи.
- **Open/switch/close:**
  1. `session.open` ищет существующего actor’а; если его нет — acquires `flock` sidecar и открывает
     writer. Если сессию держит другой процесс/actor — `SessionBusy` (типизированная ошибка с
     безопасной диагностикой, не redacted-искажённым ID в пользовательском тексте).
  2. `switch_session` — это смена активного представления/подписки клиента, а не перенос writer
     между глобальным store’ом. Две разные сессии имеют разные lock-файлы и не конфликтуют;
     одна и та же сессия переиспользует actor. Старый actor закрывается только явной командой
     close/eviction после завершения turn или явной отмены.
  3. `session.close` сначала отменяет/дожидается turn в пределах бюджета, закрывает writer-поток
     (flush/join), освобождает lease и удаляет actor из реестра; фоновые задачи держат только
     `SessionEventSink` (sender) и `SessionId`, не `Arc<SessionWriter>`. Если задача ещё жива,
     она получает `SessionClosed` и не может воскресить writer.
  4. UI-список после delete/create/close обновляется из `session.list`/события индекса — UI не
     удаляет строки локальной эвристикой; worker-сессии не входят в пользовательский список
     (`kind=user`), но доступны по явному запросу под parent.
- `SessionActor` не держит ссылок или каналов на UI/подписчиков после их отключения. Медленный
  подписчик получает разрыв с `ResyncRequired`; durable-события при этом не теряются.
- **Migrations/format:** старый `sessions.db` (schema v7) не становится каноном. Переходный
  dual-read адаптер импортирует пользовательские сессии/форки в JSONL+blobs и строит индекс; worker
  сессии помечаются `kind=worker` и наследуют parent; после проверки эквивалентности index и
  replay старый путь записи отключается. Планы/сроки — отдельная реализация; архитектурный запрет:
  нельзя иметь два конкурирующих writer-механизма на одну сессию после cutover.

### 6.2 Turn: состояние, порядок и отмена

Состояние turn живёт в actor’е и проецируется в события:

```text
Idle → PreparingContext → StreamingModel → RunningTools → StreamingModel → … → Completed
        │                      │               │
        └──────────────────────┴───────────────┴→ Cancelling → Cancelled/Failed
```

- Команды `turn.prompt`, `turn.steer`, `turn.followup`, `turn.cancel`, `approval.respond`
  принимают `request_id`; изменяющие команды — `idempotency_key`. Повтор с тем же ключом и тем же
  телом возвращает исходный результат; другое тело — конфликт.
- **Порядок side effects:** валидация команды → `turn.started`/сообщение пользователя durable →
  вызов модели (стрим не является durable по дельтам) → для каждого tool: `tool.started`
  durable → policy/approval → исполнение → `tool.completed|failed|cancelled` durable →
  следующая итерация → финальное `message.created` + `turn.finished`. Если клиент отключился,
  turn не отменяется; подписка восстанавливается курсором.
- **Стрим и reconnection:** дельты модели — transient (не пишутся по каждой дельте). При
  подписке с `after_seq` сервер отдаёт replay durable-событий, затем `synced` с watermark и
  подключает live tail с буфером; текущий незавершённый частичный ответ передаётся как snapshot
  actor’а. Backpressure ограничен: при переполнении очереди подписчик отключается и переподключается
  с курсором, а не теряет committed события. Это согласуется с ACP v2 `session/resume`
  (`replayFrom` включительно, `replay_complete`) и transport-neutral контрактами Codex App Server.
- **Отмена:** отмена turn отменяет все дочерние операции (модель, tools, subagents) по дереву;
  уже начатый tool не считается отменённым, пока не записан его терминальный статус. Если отмена
  пришла во время необратимого внешнего вызова — записывается незавершённое/неопределённое
  состояние, авто-retry запрещён; пользователь/политика решает, что делать.
- **Ошибки:** единая taxonomy (`InvalidRequest`, `NotFound`, `Conflict`, `Cancelled`, `Timeout`,
  `Network`, `AuthRequired`, `AuthRejected`, `RateLimited`, `Quota`, `Overloaded`, `ContextOverflow`,
  `UnsupportedCapability`, `ContentFilter`, `Denied`, `Protocol`, `Unavailable`, `Internal`).
  `PolicyDenied`/`ApprovalDenied` — подкатегории `Denied`; `SessionBusy` → `Conflict`;
  `RouterUnavailable`/`ProviderUnavailable`/`PrivilegeUnavailable` → `Unavailable` с
  безопасными `details`; `ResyncRequired` — control-сигнал подписки, не код команды.
  Транспортные ошибки адаптируются в taxonomy,
  а не протекают в UI. `ContextOverflow` может вызвать одну явную компакцию/повтор по политике,
  только до видимого вывода и только если модель не начала side effects; иначе — ошибка.
- **Восстановление:** при re-open actor пересобирает fold, выявляет незавершённые turn/tool,
  отдаёт состояние `recovery` подписчикам и блокирует автоматический continue. Пользователь
  может явно продолжить новым действием (например, попросить повторить/завершить) — runtime не
  придумывает результат за него. Основание: DASP draft-01 (`uncertain` блокирует повторное
  исполнение до reconciliation, checkpoint = cursor+state+dedupe) и ACP v2 retry-классы.

### 6.3 Контекст, компакция и субагенты

- **ContextService** — отдельный от loop компонент. Он строит `ModelContext` из активной ветви
  журнала, применяет replay-политику (исключение отказавших/невалидных сообщений), учитывает
  токен-бюджеты и capabilities модели, формирует стабильный системный префикс и вставляет
  summary последней компакции. Raw журнал при этом не мутирует.
- **Стабильный префикс:** system prompt/инструкции/схемы tools, не меняющиеся в пределах сессии,
  идут первыми; история дописывается append-only; изменение префикса (смена модели/tools)
  фиксируется как явное событие/ревизия контекста, чтобы не ломать кэш/провайдерский prompt-cache
  без причины. Инфильтрация refusal/sensitive/reasoning-политики выполняется в одном месте
  (`replay-policy`) до отправки модели; приватные поля провайдера сохраняются, но не пересылаются
  между несовместимыми wire-диалектами.
- **Компакция:** решение «когда» (порог/overflow/ручная команда) принимает Control; исполнение —
  ContextService. Результат — событие `context.compacted` с `summary_blob`, границей и
  стратегией; полные исходные события остаются для аудита и fork. Поддерживается одна
  каноническая модель результата; варианты стратегий (summary/pruning) не плодят несовместимые
  informal-протоколы. При ошибке суммаризации журнал и контекст не меняются.
- **Субагенты:** `SubagentService` создаёт `WorkerSession` (`kind=worker`, `parent_session_id`,
  `parent_turn_id`) с собственным JSONL и lock; запускает изолированный loop с подмножеством
  tools/policy/бюджета. Контекст по умолчанию `fresh`; `fork` — копия префикса родителя; общий
  изменяемый контекст не используется. Результат возвращается родителю как `subagent_result`
  (summary + artifact refs), а не весь транскрипт. Вложенность/параллелизм/токены ограничены
  бюджетом; отмена родителя отменяет всё дерево; worker не может расширить права или
  игнорировать parent policy. `kind=worker` фильтруется из пользовательского списка; отдельной
  пользовательской командой не удаляется, а удаление идёт через очистку родителя/GC и допускает
  сирот только как диагностический случай, не как скрытую гонку.
- **Планирование/бюджеты:** `TurnBudget` (max steps, elapsed, tokens, tool calls, child
  processes, output bytes) проверяется до каждого шага; исчерпание — типизированная ошибка/
  остановка, а не бесконечный цикл. Рекомендуемая сила контекстной изоляции и tool-scoped
  cancellation перенесена из TS-оригинала (`agent-loop.ts:36-47,2344-2614`; `AppendOnlyLog`/
  `StablePrefix`), но без глобальных синглтонов и без дублирующих compaction-путей.

## 7. Инструменты, политика, workspace и изоляция

### 7.1 Контракт инструмента и реестр

- `ToolDescriptor`: `tool_id` (namespaced, например `fs.read`, `mcp.<server>.<tool>`), `version`,
  `source`, `input_schema` (JSON Schema), `output_schema?`, `effect_class` (`read|write|exec`),
  `requires_workspace`, `cancellable`, `default_timeout`, `max_output_bytes`, `origin`
  (`builtin|mcp|plugin|lsp`). Схемы валидируются на границе; аргументы неизвестного tool не
  исполняются.
- Реестр — снимок на turn (builtin + доверенные/одобренные extension tools). Новый/изменённый
  extension tool не получает доверие автоматически; при `tools/list_changed` или drift
  schema/manifest старые approvals инвалидируются. Аннотации MCP (`readOnlyHint` и т. п.) —
  отображаемые hints, не основание для разрешения; MCP tool по умолчанию имеет tier `exec` и
  проходит policy/approval (исключение — явно согласованный пользовательский server/policy).
- `ToolExecutor` — единственный choke-point исполнения. Поток:

```text
validate args → normalize/prepare final args → append tool.started (durable; намерение, не разрешение и не side effect)
→ PolicyEngine.evaluate → [ApprovalBroker if ask]
→ deny/approval timeout/background: append terminal tool.failed (PolicyDenied/ApprovalDenied); без executor
→ allow: sandbox/executor → stream bounded output/artifacts → append terminal tool event
→ возврат результата / ошибки
```

  `tool.started` — durable intent и «начало обработки», а не разрешение и не запуск side effect.
  Поэтому policy/approval и отказ (`tool.failed` с `PolicyDenied`/`ApprovalDenied`) происходят
  внутри этой durable-границы: модель и replay получают результат вызова без исполнения tool.
  Policy применяется к **финальным** аргументам после нормализации (wrapper extension не может
  обойти gate, поменяв аргументы после проверки). Таймаут/отмена не отменяют уже записанный
  terminal статус; повторный вызов того же `call_id` идемпотентен, новый вызов получает новый ID.
  Если процесс умер между `tool.started` и terminal-событием, восстановление считает вызов
  незавершённым и не повторяет его автоматически; отказ policy/approval всегда получает terminal.

### 7.2 Политика и approval

`PolicyEngine::evaluate(RequestContext) -> Decision` — чистая детерминированная функция без UI,
сети и мутаций. Вход: actor/session/turn, subagent chain, tool id/tier, финальные аргументы,
workspace, origin слоя, trust state, режим работы (foreground/background), бюджет.

- **Решётка решений** `Allow < Ask < Deny`; общий итог — join (самое строгое). `Deny` нельзя
  отменить ни project-конфигом, ни `allow_always`, ни subagent’ом. Project-supplied конфигурация
  может только добавить `deny`/`ask` (сузить), но не выдавать `allow` и не включать секреты.
  Host baseline задаёт пользовательская настройка/режим (включая Yolo там, где он выбран
  пользователем); новые слои (session/agent/subagent/extension) только сужают.
- **ApprovalBroker** — отдельный порт/канал: отправляет `ApprovalRequest` в UI/ACP, проверяет
  ответ по `request_id`/scope, не хранит правила. `AllowAlways` допустим только в user-scope,
  не project-scope и не в фоне; в ACP `allow_always` требует явного scope/подтверждения. Если
  UI нет (headless/фон/разрыв), `ask` немедленно становится `deny`; уход приложения в фон во
  время запроса — `deny`. Stale/duplicate ответы игнорируются.
- **Subagent** получает `effective_policy = intersection(parent, agent_profile)`; он не может
  поднять tier, расширить allow или запросить `AllowAlways` шире родителя. Бюджеты также
  умножаются/делятся и проверяются на каждом шаге.
- Отрицание — типизированный `PolicyDenied`/`ApprovalDenied` с безопасным объяснением, а не
  проглатывание ошибки. Аудит решения (tool id, decision, layer, request id — без секретов)
  доступен в диагностике.

### 7.3 Workspace, файлы и SAF

- **Единственный владелец дерева** — `WorkspaceCoordinator` (L2 application service, не L1-порт)
  в `:server`. Пути (`filesDir/files/...`) приватны приложению; UI/расширения получают не
  «открой путь», а capability/FD или операции через порт. В workspace не запускается код
  автоматически из discovered config/skills/plugins; исполнение — только через явный `exec`-
  инструмент и policy.
- **Lease:** один mutating owner на workspace (владелец — сессия/turn); параллельные сессии
  работают read-only или получают `WorkspaceBusy`. Порядок захвата блокировок фиксирован
  (`session writer → workspace lease`), чтобы исключить цикл; WorkspaceCoordinator никогда не
  открывает session writer, удерживая workspace lease. File-version guard (хэш/mtime) отклоняет
  запись, если файл изменён с момента чтения; конфликт возвращается явно.
- **Изолированные worker’ы:** получают снимок workspace (копия/снимок в отдельном дереве) и
  работают в нём; интеграция — явный трёхсторонний merge `base/ours/theirs` с отчётом конфликтов.
  Снимок создаётся под текущим writer lease; коммит интеграции выполняется только после повторного
  получения/подтверждения write lease; при занятом workspace — typed `WorkspaceBusy`, не
  параллельная запись. Git worktree/merge — возможный адаптер; single-writer и явный merge
  остаются инвариантами и без Git. Никакого автоматического overwrite или скрытого
  last-write-wins.
- **Атомарность:** temp-файл в той же ФС + `fsync` + `rename`; запись крупных результатов — в
  blobs/артефакты; kill/disk-full восстанавливаются без порчи уже записанных файлов. Пути
  нормализуются и проверяются относительно capability-root, symlink-побеги запрещены; проверка
  пути после открытия (где доступна — dirfd/`openat`), абсолютные/`..` пути отклоняются.
- **SAF:** импорт/экспорт — отдельный Android-адаптер (`SafGateway`) с `ACTION_OPEN_DOCUMENT`/
  `ACTION_OPEN_DOCUMENT_TREE` и persistable URI grant. Провайдер может отозвать/переместить
  документ, не даёт POSIX-семантики (rename/fsync/symlink/exec) и не является live workspace;
  импорт копирует данные в app-private workspace с лимитами и проверкой путей, экспорт создаёт
  копию. UI запускает picker; передача потока/URI в `:server` — через явный Binder/FD-контракт,
  а не путём в чужой процесс. Широкие `MANAGE_EXTERNAL_STORAGE`/legacy storage разрешения в
  целевой поставке не нужны и должны быть удалены (см. миграцию).

### 7.4 Исполнение, процессы и границы изоляции

Главный факт для проектирования: **same-UID процессы (`:app`, `:server`, `:router`, дочерний
shell) — не security boundary**, а fault/resource isolation. Реальные границы — UID/SELinux
sandbox приложения, `isolatedProcess` (отдельный UID, без permissions/сети/app-data), а
опционально — внешние привилегированные тиры. Таблица ниже фиксирует ожидания:

| Механизм | Что действительно даёт | Чего не даёт / что помнить |
|---|---|---|
| App sandbox (UID + SELinux + seccomp + FBE) | Изоляция приложений от других приложений/пользователей; CE-данные недоступны до unlock | Не изолирует процессы одного UID; не защищает от root/компрометации ядра |
| `isolatedProcess` service | Отдельный UID, без permissions, без сети и app-data «по пути»; обмен через Binder и явно переданные FD | Не даёт файлов/сети; переданный FD/сокет — capability, которую нельзя «отозвать» без close; нужен broker |
| Отдельный процесс `:router`/`:server` | Fault isolation, lifecycle, отдельный VM/память | Тот же UID/SELinux/доступ к filesDir; не песочница |
| `targetSdk 28` legacy exec | `untrusted_app_27` разрешает exec из app home (W^X не enforced) | При target 29+ запрещено; это attack surface; на Android 16/17 all-app ограничения (Doze, 16KB, phantom killer, quotas, memory) всё равно действуют |
| `no_new_privs` + seccomp / Landlock (probe) | Усиление ограничений; Landlock — непривилегированное сужение FS; на GKI 6.12 поддержка есть | На старых ядрах (например 5.4) Landlock может быть `ENOSYS`; не отменяет SELinux и не даёт прав; всегда runtime probe |
| FD (`ParcelFileDescriptor`) | Явная передача capability между процессами | Передача сокета = передача сети; directory FD — не список разрешённых файлов; владелец обязан закрывать |
| Root / Shizuku / Termux (opt-in) | Расширенные возможности вне sandbox (shell UID 2000/root; Termux RUN_COMMAND) | Ломают границу доверия; Shizuku надо перезапускать после reboot; Termux — отдельный UID; никогда не обязательны |

- **`ExecBackend`** — capability-tier: `InProcess` (встроенные Rust tools), `EmbeddedRuntime`
  (CPython/QuickJS/WASM в JNI), `SystemShell`/`BundledCLI` (для Flavor B), `IsolatedProcess`.
  Backend объявляет `probe()` (доступные бинари/ABI/exec/разрешения); без успешного probe
  команда возвращает `UnsupportedCapability`. Никаких скрытых fallback на небезопасный backend.
- **ProcessHost супервизор:** argv-only без shell-конкатенации; минимальный env allowlist
  (никаких токенов/ключей; явные секреты только через opaque FD/credential adapter, если это
  вообще нужно); cwd внутри workspace; PID-группа + kill-tree по timeout/cancel; reap zombies;
  bounded concurrency и лимит дочерних процессов (AOSP phantom limit по умолчанию 32 на систему;
  не полагаться на него как на API); stdout/stderr ограничены по байтам и стримятся в артефакты;
  PTY — только явный режим. Процесс-ребёнок без привязки к actor’у не должен переживать close
  дольше бюджета; после смерти `:server` состояние восстанавливается из журнала, а не из
  потерянного процесса.
- **Root/Shizuku/Termux адаптеры:** включаются только явным пользовательским consent, хранят
  per-tool allowlist и отзываемы; результаты помечаются как недоверенные; секреты в их окружение
  не передаются; при отсутствии/отзыве доступа — typed `PrivilegeUnavailable`, baseline не
  деградирует в скрытую эскалацию. `:server` не запускает постоянный root-daemon.

## 8. Провайдеры, модели, транспорт и аутентификация

### 8.1 Границы слоя

Опыт оригинального TypeScript OMP показывает полезное разделение: `packages/catalog` — только
данные/политики моделей (bundled snapshot, descriptors, capabilities, discovery defaults),
`packages/ai` — исполняемые wire-адаптеры, реестр API, auth и типизированные ошибки
(`packages/ai/src/stream.ts:871,1432`, `packages/ai/src/error/classes.ts`), `packages/agent` —
переносимый loop, `packages/coding-agent` — композиция и сессии. Rust-форк `omp2` следует той же
линии, объявляя journal authority и отдельные `omp-catalog`/`omp-ai`. Мы переносим эту границу и
не переносим монолитный `AgentSession`/глобальные синглтоны.

| Компонент | Ответственность | Не делает | Шов/порт |
|---|---|---|---|
| **CatalogService** | собирает bundled snapshot + user overrides + discovery/cache (router/remote), отдаёт `ProviderDescriptor`/`ModelDescriptor`, `source`, `stale`, `updated_at` | не выполняет сетевые вызовы моделей, не владеет ключами | `catalog` data + `ProviderCatalog` port |
| **ModelResolver** | выбирает `ResolvedModel` по явному workspace/role/session/default, проверяет capabilities (context, tools, reasoning, modalities) | не угадывает модель по имени провайдера и не делает silent fallback | `ModelResolver` в L2 |
| **ModelGateway** | единый контракт стриминга (`request`, `cancel`, нормализованные deltas/usage/errors) | не знает UI, сессий и policy | `ModelGateway` port |
| **WireAdapter** | выбирает диалект по `ResolvedModel.wire`; кодирует request, декодирует SSE/JSON, сохраняет provider-opaque поля, классифицирует ошибки | не выбирает модель и не хранит credentials | driven-адаптеры L3b |
| **Auth/CredentialStore** | выдаёт узкие `CredentialRef`/handles; single-flight refresh; scope/router vs direct | не отдаёт raw secret в L2/L0/UI/event/log | `CredentialStore` port + Keystore adapter |
| **RouterControl** | запускает/проверяет `:router`, даёт loopback endpoint и auth handle | не является policy engine; не вызывает provider напрямую из engine | `RouterControl` port + Android adapter |
| **ProviderService** | связывает resolver + gateway + catalog для turn; публикует только безопасные views/errors | не хранит историю сессий | L2 application |

**Сейчас (router-only):** единственный зарегистрированный адаптер — `RouterProvider` через
OpenAI-compatible loopback CPA (`model-router/<model>`); router владеет OAuth/обновлением
подписочных ключей. UI получает только проекцию каталога/моделей (без списков моделей,
захардкоженных в Compose). `:router` — обязательный на этом этапе: если он не готов/упал,
запрос возвращает типизированную `RouterUnavailable`/`ProviderUnavailable`, без молчаливого
перехода на прямой провайдер. Отсутствие router для не-router провайдера не требуется после
появления direct-адаптеров.

**Задел на будущее:** новый провайдер или wire — это регистрация preset/wire-адаптера и, при
необходимости, credential scope; UI/app-server/loop не меняются. Direct-провайдеры получают
собственные Keystore-записи и не делят refresh с router. Wire-диалект определяется
`ResolvedModel`, неизвестный диалект — ошибка, а не эвристика. Per-model capabilities
(`supports_tools`, `supports_images`, `context_window`, `reasoning`) проверяются до отправки;
неизвестная capability — консервативное `false`/ошибка, а не оптимистичное предположение.
Сессия записывает provider/model/wire в события сообщений и не перепривязывается молча при
изменении настроек.

### 8.2 Ошибки, повторы и поток

- Нормализованная taxonomy использует классы §6.2 без локальных дублей: аутентификация
  (`AuthRequired`/`AuthRejected`), `RateLimited`/`Quota`, `Overloaded`, `ContextOverflow`,
  `InvalidRequest`, `UnsupportedCapability`, `Network`, `Timeout`, `Cancelled`, `Protocol`,
  `ContentFilter`, `Denied`/`Unavailable`/`Internal`. Каждая ошибка содержит класс
  retryability и безопасное сообщение; сырые тела/заголовки не попадают в модель/логи без
  redaction.
- Повтор допустим только до первого видимого вывода, в пределах одного request/turn и по
  явной политике; после появления видимых дельт или side effect — никакого автоматического
  повтора. `ContextOverflow` допускает одну явную компакцию/повтор по политике (см. §6.2).
  `401`/refresh — один single-flight refresh; бесконечных retry нет. Для lost response
  действует `UnknownOutcome` (DASP draft-01) и reconciliation, а не повтор.
- Провайдерские opaque поля (reasoning/thinking/signature/encrypted_content) сохраняются в
  событиях для replay своей wire, но не транслируются в другой диалект и не попадают в
  summary как обычный текст. Redaction/секреты — общий выходной слой.

## 9. Расширения, доверие, секреты и threat model

### 9.1 Классы расширений и trust gate

Политика и trust store — свойство **хоста (`:server`)**, а не расширения. Проектный конфиг —
данные репозитория, а не источник полномочий. Это прямое следствие анализа реальных агентов
(Claude Code project trust, Codex project hooks/trust, Gemini trusted folders, OpenCode
project plugins/permissions): даже зрелые системы с трудом удерживают границу, если грузят
project-local config/hooks/plugins без явного доверия; original OMP TS загружает project
extensions безусловно (его `isProjectTrusted()` — stub), поэтому эту модель нельзя
копировать.

| Класс | Что допускается | Trust gate | Исполнение/изоляция |
|---|---|---|---|
| **Bundled tools/skills** | Встроенные tools, инструкции/скиллы из APK | Подпись/сборка APK; включаются сборкой | In-process Rust; policy всё равно применяется |
| **Remote MCP** | Streamable HTTP MCP server по явному добавлению | Явный consent на server + OAuth 2.1/PKCE/resource; tool schema/digest approval | Сетевой клиент в L3; credentials только `CredentialRef`; server не получает пути/секреты |
| **User-installed MCP (stdio)** | Явно добавленный пользователем локальный server | Явный consent + показ команды/env; повторный consent при изменении fingerprint | Same-UID (или изолированный, если пользователь выбрал); env allowlist; не security boundary |
| **Project-supplied MCP/LSP/hooks/plugins** | В v1 **не запускаются автоматически** | Нет implicit trust; для MCP — только remote+consent; локальные — только явное пользовательское подтверждение с показывает границы или isolated | По умолчанию отключены; при разрешении — isolated/remote, не same-UID без предупреждения |
| **Project skills/rules/instructions** | Контекстные данные/инструкции | Читаются как данные с provenance; не создают разрешений; внешние импорты требуют явного подтверждения | В контекст модели; инструкция не может выдать `allow` |
| **Hooks** | В v1 off; в будущем — только structured; bundled/isolated | Отдельный consent; fingerprint; fail-closed при ошибке/таймауте | Не могут одобрять tool call; не исполняются до policy |
| **Plugins** | В v1 только bundled-signed; сторонние/auto-update отложены | Digest/signature; re-consent при изменении | Отдельный `isolatedProcess` + AIDL capability broker; никаких in-process JS |
| **LSP** | По умолчанию off; bundled/user-trusted | Явное включение; fingerprint; env allowlist | Процесс под supervisором; нет автоскачивания |

Trust store (`crates/aragent/src/trust.rs` — текущий донор) должен хранить fingerprint
(команда/URL поставляемой поверхности, manifest digest), workspace scope и версию согласия;
изменение fingerprint/несовпадение версии/подмена manifest → `Invalidated`/fail-closed, а не
предупреждение. Project layer не может расширять policy; только сужать. Настройки доверия
хранятся вне workspace (app-private) и не синхронизируются с репозиторием.

### 9.2 MCP, OAuth и опасные расширения

- Транспорт: `stdio` для явно установленного локального server; Streamable HTTP по
  MCP-спецификации **2026-07-28**: JSON/SSE, stateless/stateful режимы, optional `Mcp-Session-Id`
  и resumability по `Last-Event-ID` (сессия — транспортный механизм, **не** аутентификация и не
  доменная `session_id` агента), `MCP-Protocol-Version` в заголовке запросов; `GET`/SSE
  lifecycle определяется сервером (405, если поток не предлагается); `Origin` проверяется;
  HTTP — только по HTTPS (loopback-исключение — только если его разрешает конкретный
  провайдер/протокол); 404 на `Mcp-Session-Id` означает новый `initialize`, а не продолжение
  старой сессии.
- OAuth/Identity: OAuth 2.1 + PKCE `S256`, RFC 8707 `resource`, metadata discovery RFC 9728/8414,
  проверка `iss` при наличии (RFC 9207), state single-use, loopback redirect только для
  разрешённых localhost-портов; client registration — CIMD/предрегистрация (DCR deprecated с
  2026-07-28); scope выбирается явно; запрет token passthrough, токены в Keystore и никогда в
  URL, query, event/log или модели. Server tools вызываются только через `ExtensionHost` и policy.
- Tool identity включает server id + tool name + schema digest. `notifications/tools/list_changed`,
  изменение `inputSchema`/описания или реконнект после сбоя → re-enumeration/list subscription и
  повторный gate для новых/изменённых tools; аннотации MCP (`readOnlyHint`, `destructiveHint`,
  `openWorldHint`) — недоверенные hints и не участвуют в авторизации. `sampling` и
  server-to-client requests (`roots/list`, `sampling`, `elicitation`) в v1 выключены; в
  2026-07-28 sampling отмечен deprecated (SEP-2577), а прежние server-initiated requests заменены
  MRTR (Multi Round-Trip Requests) с `InputRequiredResult`; включение позже — только явный
  opt-in, UI consent, schema allowlist, без запросов паролей/API-ключей и без исполнения server
  tools вне policy.
- Локальный stdio MCP/extension получает права процесса с тем же UID. Это осознанно слабая
  граница: не давайте ему секреты окружения; держите его за `ExtensionHost`, ограничивайте
  cwd/ресурсы, а project-supplied не запускайте без явного решения пользователя. Если нужна
  изоляция — только `isolatedProcess`/remote, с потерей доступа к workspace по пути и сети
  (сеть — через broker).

### 9.3 Секреты, `allowBackup` и Android-контроли

- Секреты (router OAuth/API state, MCP tokens, provider keys, signing material) хранятся в
  Android Keystore-обёрнутом хранилище (`RouterKeyStore` уже использует AES-GCM ключ Keystore —
  `android/core/data/.../RouterKeyStore.kt:17-24`); ключ non-exportable. Между процессами и
  слоями передаются только opaque handles/ref’ы; redaction (`known_secrets` + pattern) применяется
  к событиям, логам, экспорту, ошибкам и диагностике. Паттерны не заменяют запрет логировать
  payload.
- Android 17 (target 37+) вводит per-app лимит ключей Keystore (50 000 для target 37+, 200 000
  для target ≤36; исключение при превышении); не создавать ключ на каждую сессию/токен, держать
  ограниченный набор назначений и обрабатывать quota-error, не трактуя его как потерю секрета.
  `allowBackup=false` сохраняется. Если backup когда-либо будет включён, `dataExtractionRules`
  (API 31+) и `fullBackupContent` (≤30) обязаны исключить credentials, router state, sessions,
  logs, workspace и ключи; по умолчанию они также не являются резервной копией пользовательских
  проектов. Android Keystore защищает ключ at-rest, но не от кода внутри того же UID/root.
- Manifest hardening: `exported=false` для внутренних сервисов/провайдеров/ресиверов; явные
  intent-filter только для нужных deep links с валидацией; `PendingIntent` только immutable
  (и явные mutable где реально нужно, в API 34+); WebView для router management — только
  loopback + токен, `allowFileAccess=false`, `allowContentAccess=false`, без
  `addJavascriptInterface` для недоверенного контента; внешние OAuth — Custom Tabs, не WebView.
- Network Security Config: cleartext только для `127.0.0.1`/`localhost` (and `[::1]` при
  необходимости), никакого `usesCleartextTraffic=true`; loopback router — ephemeral port +
  per-launch token + проверка `Host`/`Origin`. Loopback не security boundary: любой same-UID
  процесс может попытаться к нему подключиться, поэтому token обязателен; `:router` слушает
  `127.0.0.1`, не `0.0.0.0`. Android 17 блокирует cross-profile loopback и вводит
  `ACCESS_LOCAL_NETWORK` (runtime-разрешение, только target 37+); наш loopback-путь не требует
  LAN-разрешения, а LAN-доступ в будущем должен быть явным opt-in и target-gated.
- Threat model (сводно): промпт-инъекция из репозитория/веб/MCP пытается вызвать tools →
  policy + approval + отсутствие auto-trust project; вредоносный MCP server возвращает данные/
  rug pull → schema digest + re-approval + изоляция транспорта; скомпрометированный same-UID
  процесс/UI/плагин читает память и loopback → не считать его границей, изолировать
  untrusted-код в `isolatedProcess`/remote, секреты не держать в UI; злонамеренный/отозванный
  SAF provider → копия с проверкой путей и лимитов, чтение через поток; root-компрометация
  устройства → принять как вне модели угрозы (не обещать защиту); потеря/убийство процесса →
  durable JSONL + recovery без auto-continue.
- Чего нельзя обещать: same-UID изоляцию, защиту от root, «неограниченно долгую» работу в
  фоне без Doze/OEM/phantom-killer последствий, неотличимость secret от кода в своём процессе,
  остановку rug pull без повторного гейта. Эти ограничения должны быть явно отражены в UI и
  документации.

## 10. Протоколы и адаптеры интерфейсов

### 10.1 Единый app-server протокол

Протокол — транспортно-нейтральный набор команд/ответов/событий (JSON-объекты; подписки с
курсором). Он не является REST-слоем и не зависит от Android. CLI/ACP/UI/Binder — тонкие
адаптеры, не содержащие policy и не хранящие доменное состояние.

- **Команды:** `handshake/initialize` (версия, capabilities, клиент), `session.list/get/create/
  open/close/delete/fork/branch`, `turn.prompt/steer/followup/cancel`, `approval.respond`,
  `session.subscribe/unsubscribe`, `workspace.list/import/export/bind`, `provider.catalog/
  refresh`, `extension.list/trust/revoke`, `router.status/start/managementSession`,
  `diagnostics.tail/export`.
- **Команда:** `{v, id, request_id, method, params, idempotency_key?}`; **ответ:** `{id, ok,
  result|error:{code,message,details?,retryable?}}`; **событие подписки:** `{subscription_id,
  seq?/cursor?, event}`. `seq` есть только у durable event/`cursor` проекции; transient
  `message.delta` не является durable и помечен `transient`.
- **Идемпотентность:** side-effecting команды требуют `idempotency_key`; повтор того же ключа
  с тем же телом возвращает прежний результат, с иным телом — `Conflict`. `request_id` —
  корреляция/трассировка, не ключ идемпотентности. `approval.respond` одноразовый и привязан
  к `request_id`/scope; повтор/устаревший ответ → `Conflict/NotFound`. Health/query команды
  безопасны для повтора; команды без ключа явно помечены как not-safe-to-retry.
- **Ошибки и ретраи:** стабильные коды — полный набор канонических классов §6.2
  (`InvalidRequest`, `NotFound`, `Conflict`, `Cancelled`, `Timeout`, `Network`, `AuthRequired`,
  `AuthRejected`, `RateLimited`, `Quota`, `Overloaded`, `ContextOverflow`, `UnsupportedCapability`,
  `ContentFilter`, `Denied`, `Protocol`, `Unavailable`, `Internal`) + класс retryability
  (`never`, `backoff`, `refresh_then_retry`, `idempotent_only`). `PolicyDenied`/`ApprovalDenied`
  проецируются как `Denied` с `details.reason`; `SessionBusy`/`RouterUnavailable`/
  `ProviderUnavailable`/`PrivilegeUnavailable` — `Unavailable` с `details` (или `Conflict` для
  `SessionBusy`); `ResyncRequired` — отдельный control-сигнал подписки, не код команды. Неизвестный код клиент
  трактует как ошибку выполнения, а не «успех/повтор». Транспортные сбои не маскируются под
  доменные.
- **Replay/reconnect:** подписка принимает `after_seq`/cursor; сервер отдаёт durable replay
  строго после курсора, затем `synced` (watermark), затем live. Дубликаты дедуплицируются по
  `event_id`; разрыв подписки не отменяет turn. Медленный клиент с ограниченной очередью
  отключается с `ResyncRequired`, но committed-события не теряются. Начальный snapshot содержит
  текущую проекцию/незавершённый частичный вывод actor’а, чтобы reconnect не терял видимый
  текст.
- **Версионирование:** `v` в handshake, `schema_version` в событиях/снапшотах; более новая
  версия сервера/клиента несовместима без явного migration path; неизвестные event types
  сохраняются, но не интерпретируются как разрешение/статус; неизвестные критичные команды —
  ошибка. Capability negotiation фиксирует, поддерживает ли клиент approvals/streaming/subagents.

### 10.2 Транспортные адаптеры

- **Binder/AIDL (`:app` ↔ `:server`):** small calls use typed AIDL parcels with `request_id`,
  version and error mapping; большие payload/история/файлы — через `ParcelFileDescriptor`
  (pipe/socket pair) или `SharedMemory`, а не через `Parcel`: Binder-буфер фиксирован ~1 MB на
  процесс, `TransactionTooLargeException` неоднозначна по частичному эффекту. `oneway`
  callback допустим для событий, но порядок гарантируется только в пределах одного IBinder и
  нужен явный буфер/курсор. Биндинг thread-safe, `linkToDeath`/`unlinkToDeath`,
  `onBindingDied` → unbind + rebind, `DeadObjectException` → typed `Unavailable` + resync.
- **NDJSON stdio (CLI/TUI/tests):** тот же протокол, построчный JSON с ограничением размера
  строки; большие данные — ссылками/arc file; CLI host создаёт engine локально (без Android
  JNI) и использует fs/no-op adapters. Это даёт unit/integration тесты без эмулятора.
- **ACP adapter:** реализует ACP v2 lifecycle (`initialize`, `session/new`, `session/resume`
  с `replayFrom`, `session/close`, `session/list`, `session/request_permission`,
  `session/prompt` и т. д.) поверх того же app-server; ACP-клиент не становится policy
  engine: он только получает `ApprovalRequest` и возвращает выбор. `allow_always` — только
  допустимый scope; subagent/fork mapping следует ACP-требованиям (child не активен на
  соединении, анонсируется родителю). ACP `replayFrom` включителен, внутренний `after_seq`
  эксклюзивен: адаптер явно переводит курсор (не передаёт его as-is) и завершает replay
  `replay_complete`. Ошибки проецируются из общей taxonomy §6.2.
- **UI adapter (Compose `:app`):** ViewModel/Repository — тонкая проекция протокола и
  локального кэша представления; не содержит модели провайдеров, policy или записи сессий.
  После delete/switch/close список и открытая сессия перечитываются из app-server/событий,
  чтобы исключить stale-строки (текущий баг `SessionsViewModel.deleteSession` — урок).

## 11. Хосты, процессы и Android-интеграция

### 11.1 Топология

```mermaid
flowchart LR
  UI[":app<br/>Compose UI<br/>тонкий Binder-клиент"] -->|AIDL + события/курсор| SRV[":server<br/>FGS specialUse<br/>libaragent.so + app-server"]
  SRV -->|JSONL + lock + blobs| FS[("app-private filesDir<br/>sessions / workspaces / index")]
  SRV -->|запуск/health + loopback token| R[":router<br/>Go CLIProxyAPI v8.1.17"]
  R -->|HTTPS| EXT["LLM providers"]
  SRV -->|SAF import/export via host adapter| SAF["SAF picker / DocumentProvider"]
  SRV -->|Binder + FD capability| ISO["isolatedProcess<br/>untrusted extensions/plugins"]
  CLI["CLI/TUI/ACP host<br/>same app-server protocol"] --> PROTO["NDJSON codec"]
  SRV --- PROTO
  R -->|management UI<br/>loopback + token| UI
```

- **`:server`** — владелец runtime-состояния: `libaragent.so`/JNI host, `AgentForegroundService`
  (`specialUse`), `RpcHost`-преемник, JSONL/index/workspace, providers/extension managers,
  Keystore adapter, router supervisor. Только он открывает `filesDir` на запись для сессий и
  workspace. UI не загружает `libaragent.so` и не имеет прямого JNI-доступа к двигателю.
- **`:app`** — Compose UI, Binder-клиент, локальные презентационные кэши, SAF picker,
  уведомления/разрешения, lifecycle UI. Через Binder получает только проекции/события и
  показывает состояние `Starting/Reconnecting/Degraded`; не хранит ключи и не пишет JSONL.
- **`:router`** — отдельный Go-процесс (`librouter.so`/CPA), запускается/контролируется
  `:server`; loopback endpoint (ephemeral `127.0.0.1` + per-launch token) и management-сессия
  с токеном. Он не доверенный policy-сервис и не получает доступ к workspace; его падение —
  typed `RouterUnavailable`, без silent fallback. Provider OAuth loopback callback может
  требовать фиксированных портов (зависит от выбранного provider flow); это отдельный
  loopback-listener с проверкой state/PKCE и явной обработкой занятого порта, а не повод
  открывать server API на `0.0.0.0`.
- **`isolatedProcess`** — отдельный UID 99xxx, без permissions/сети/app-data; используется
  только для недоверенного/плагинного кода через Binder/FD capability broker. `:server` сам
  выполняет сетевые/файловые операции, если они нужны расширению.

### 11.2 FGS, lifecycle и деградация

- Реализовать `specialUse`: `FOREGROUND_SERVICE` + `FOREGROUND_SERVICE_SPECIAL_USE` и
  `<property android:name="android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE" value="..."/>`;
  начать FGS только из foreground Activity/разрешённого исключения, с обработкой
  `ForegroundServiceStartNotAllowedException` и `ForegroundServiceDidNotStartInTimeException`.
  Для target 28 часть target-gated ограничений API 34+ не enforced, но использование
  `specialUse` и явный lifecycle сохраняют совместимость с будущими target и делают
  поведение предсказуемым; `shortService`/`dataSync`/`mediaProcessing` не подходят для
  долгого агента. Таймауты `dataSync`/`mediaProcessing` (6 ч/24 ч на target 35+) и их общий
  лимит — аргумент против этих типов.
- `POST_NOTIFICATIONS` (API 33+) не блокирует старт FGS, но при отказе FGS-уведомление не
  видно в шторке (остаётся в Task Manager); UI обязан показать состояние сервиса и не
  считать отсутствие уведомления фатальным. Для target ≤32 системный диалог канала показывается
  при старте activity — заранее создавать channel и объяснять.
- Doze/App Standby/App Freezer/LMK/phantom-killer действуют regardless target. Планировщик
  идемпотентен и не держит неограниченное число forked children; лимит AOSP
  `DEFAULT_MAX_PHANTOM_PROCESSES = 32` общий на устройство (меняется DeviceConfig/OEM).
  Android 17 (сначала Pixel) добавляет per-app memory limits; до Android 17 QPR2 (API 37.2)
  причина выхода — `REASON_OTHER` с `getDescription()` вида `MemoryLimiter:...`, в QPR2+ —
  `REASON_MEMORY_LIMITER` (17). Оба варианта должны отображаться как memory-limit причина
  смерти, а не «зависание». `:server` пишет причину/последний checkpoint; `:app` может читать
  `ApplicationExitInfo` (API 30+) для диагностики; причины смерти UI отображает как typed
  состояние, а не «зависло».
- **Смерть/рестарт:** пользователь после reboot/force-stop не должен автоматически
  продолжать turn; приложение восстанавливает список/состояние и открывает сессию по запросу.
  Direct Boot: CE-хранилище недоступно до unlock; сервис не пытается читать/писать CE до
  `ACTION_USER_UNLOCKED` и не держит в DE секреты/сессии. Смерть `:app` не завершает
  `:server`/turn; смерть `:server` переводит UI в `Reconnecting` и перечитывает состояние.
- **Переподключение:** `bindService(BIND_AUTO_CREATE|BIND_IMPORTANT)`, синхронизация
  состояния по `subscribe`, `onServiceDisconnected` (может быть временным) и `onBindingDied`
  (нужен rebind), death recipient на каждом Binder. `BIND_IMPORTANT` поднимает приоритет
  bind-клиента, но не заменяет FGS/не гарантирует жизнь после смерти UI.

### 11.3 Манифест, хранилища и сеть (целевые изменения)

- `minSdk 26`, `targetSdk 28`, `compileSdk 37/37.1`, `arm64-v8a`, Flavor B; `extractNativeLibs=true`
  и `useLegacyPackaging=true` сохраняются для распаковки bundled runtime/native; все ELF
  (Rust/Go/CPython/QuickJS, включая Go c-shared) и zip-выравнивание обязаны пройти 16 KB
  проверку; на Android 16 compatibility mode не является заменой. `nativeLibraryDir` — только
  источник подписанных/упакованных библиотек.
- Удалить широкие storage-разрешения и legacy storage-режимы как основу (`MANAGE_EXTERNAL_STORAGE`,
  `READ/WRITE_EXTERNAL_STORAGE`, `requestLegacyExternalStorage`) — целевой workspace находится в
  app-private `filesDir`, а пользовательский доступ идёт через SAF import/export. Допустимо
  оставить legacy-опции только как отдельный явно согласованный adapter/feature (не baseline).
- `networkSecurityConfig` с cleartext только для `localhost`/`127.0.0.1`; `allowBackup=false`;
  все внутренние service/receiver/provider `exported=false`; явные AIDL interfaces с проверкой
  `Binder.getCallingUid()` для L2; `PendingIntent` immutable. Deep links (`aragent://` и т. п.)
  валидируют параметры и не дают доступа к произвольным путям/командам.
- SAF picker и URI-grant выполняет `:app` UI-adapter; `:server` получает поток/FD через
  Binder или копирует содержимое через host adapter в app-private workspace. Никаких файловых
  путей из SAF в домене.

### 11.4 Runtime probe (обязательно на устройстве)

Не выводить поведение только из `Build.VERSION`; перед включением возможностей выполнить
probe и записать результат в диагностику: фактический `targetSdk`/SELinux-контекст
(`untrusted_app_27`), `is isolatedProcess` UID/`isolated_app`, `execve` из filesDir (legacy)
и запрет workspace-исполнения политикой, Landlock ABI/`ENOSYS`, наличия `pidfd`/`seccomp`
(ожидания зависят от ядра 4.4–6.18), `nativeLibraryDir`/`extractNativeLibs`, `PAGE_SIZE`/16 KB,
FGS start/`onTimeout`/battery optimization, `POST_NOTIFICATIONS`, phantom process limit/OEM,
per-app memory limit (QPR2 `REASON_MEMORY_LIMITER`/pre-QPR2 `REASON_OTHER` description) и
Android 17 LAN permission/cross-profile loopback,
Keystore quota/key behavior, Binder/FD лимиты, SAF grant/persist/revoke, cleartext loopback,
`ApplicationExitInfo`, Keystore доступность после unlock. Результаты — evidence, а не
предположения.

## 12. Кросс-слои: логи, конфигурация, тесты, миграция

### 12.1 Observability и логи

- `DiagnosticsSink`/`LogSink` — порт; события структурированы (`ts`, `level`, `category`,
  `session_id?`, `turn_id?`, `request_id?`, `tool_call_id?`, `event`), без payload по умолчанию.
  Redaction применяется к сообщению/полям на выходе (известные секреты + паттерны), включая
  ошибки JNI/Binder/ACP и экспорт диагностики. Логи не являются канонической историей и не
  смешиваются с JSONL сессии; crash/exit-причины агрегируются в диагностику.
- Уровни/категории: `Aragent*` на Android + structured host log; debug-режим требует явного
  opt-in и действующей redaction; секреты не логируются даже в debug. Ротация/лимит объёма
  в app-private/caches, без записи в world-readable места.

### 12.2 Конфигурация

- Слои: bundled defaults → user settings (app-private, Keystore для секретов) → trusted
  workspace config (только сужение policy) → session overrides → runtime/CLI флаги. Каждый
  слой имеет provenance и версию; неизвестные поля не дают полномочий. Перезагрузка
  конфигурации не мутирует активный turn задним числом; изменения применяются к следующему
  шагу/новой сессии с явным событием/уведомлением. Списки моделей/провайдеров — данные
  catalog, а не константы UI; проектные секреты не подхватываются.

### 12.3 Тестовая матрица (по слоям)

| Слой/инвариант | Проверка | Критерий |
|---|---|---|
| L0/формат событий | property/round-trip тесты JSON-конвертов, неизвестные поля, версия схемы | нет потери событий; неизвестная версия отказана на запись |
| EventLog writer | конкурентные append, два процесса/потока, facet lease, `expected_seq`, `fsync` crash injection | один writer; `SessionBusy` вместо гонки; после kill lock освобождён |
| Recovery/индекс | обрыв строки, незавершённый `tool.started`, delete/rebuild SQLite, dirty index | хвост не становится событием; auto-continue отсутствует; индекс пересобирается |
| Fork/branch/compact | replay до/после fork, дерево с переключением leaf, компакция с сохранением исходных событий | контекст детерминирован; полная история доступна; summary не теряет данные |
| Runtime/turn | отмена во всех фазах, reconnect/backpressure, duplicate idempotency key, unknown outcome | нет двойного side effect; committed события не теряются; авто-retry запрещён |
| Policy/approval | truth table слоёв `deny > ask > allow`, project narrowing, background/no UI, subagent intersection, stale approval, terminal `tool.failed` для deny | deny не обходится; фон → deny; subagent не расширяет права; denial виден модели/replay без side effect |
| Workspace | symlink/`..`/абсолютные пути, disk-full, concurrent writer, snapshot+3-way merge, SAF revoke | нет выхода за root; конфликт явный; атомарная запись; SAF не live FS |
| Exec/isolation | argv-only/env scrub, kill-tree, limit children, probe fail, FD capability, `isolatedProcess` | нет секретов в env; нет зависших процессов; недоступность capability → typed error |
| Extensions | manifest fingerprint invalidation, `tools/list_changed`, MCP 2026-07-28 transport/version/Origin, OAuth PKCE/state/resource/CIMD, MRTR/InputRequiredResult (server-initiated requests) disabled в v1, token redaction | изменённый tool требует re-approval; токены не в логах; fail-closed; project-supplied не исполняется |
| Providers | wire fixture/golden stream, error taxonomy §6.2, capability mismatch, overflow, router down | диалект не подменяется; неизвестный wire — ошибка; нет silent fallback/retry после вывода |
| Protocol/Binder | NDJSON schema, reconnect replay cursor (ACP `replayFrom`→`after_seq`), large payload via FD, `TransactionTooLarge`, death/rebind | дубликаты дедуплицированы; большие данные не идут через Parcel; UI переживает rebind |
| Android host | device probes §11.4, FGS start/timeout, Doze/LMK, per-app memory limit/Android 17 LAN permission, Direct Boot, SAF, network config, Keystore quota | поведение подтверждено на устройстве/OEM матрице; ограничения отражены в UI |
| Packaging/CI | 16 KB ELF/zip, `cargo deny`, docs lint, arm64, sideload install | artifact валиден; нет GMS/Play-зависимости; документация не дрейфует |

### 12.4 Миграция с текущего кода (направления, не план реализации)

1. **Зафиксировать контракты L0/L1** и добавить тесты передменами; ввести `aragent-domain`/
   `ports`/`engine` за существующими API, чтобы `rpc`/Android начали работать через app-server
   protocol facade без единовременного переписывания UI.
2. **Хранилище:** реализовать JSONL writer + sidecar lock + blob store + rebuildable SQLite
   index рядом с `sessions.db`; написать one-way importer (сессии/форки/worker→`kind=worker`,
   parent), проверить replay/export/delete equivalence; затем cutover, после которого старый
   `DurableWriter`/root lease отключается. Пока переходный период — запретить двойную запись в
   одну сессию; dev/CI могут открывать legacy read-only.
3. **Процессная топология:** вынести `AgentForegroundService` и Rust runtime в `:server`
   (AIDL + event subscription), перевести `:app` на клиентский Repository/ViewModel без JNI;
   `RouterService`/`:router` оставить отдельным процессом и поднять под supervisor `:server`.
   Сначала протокол drill на NDJSON-тестах, затем Binder/FD adapter.
4. **Провайдеры/расширения:** оставить router-only, но вынести `ModelProvider` за
   `ModelGateway`; добавить catalog view/resolver и typed errors; extension trust/policy
   поставить до включения project-local MCP/LSP; hooks/plugins/discovery — после отдельного
   threat model.
5. **Очистка:** удалить legacy storage permissions, shared DB writer/root lease, глобальные
   `internal_urls`/session singletons, UI-локальное удаление списков; закрыть их regression
   тестами из §12.3. Тяжёлые сборки/CI проверки — на GitHub Actions (Termux ограничения
   см. в `docs/architecture/ui-redesign.md`), локально — лёгкие smoke/probe.

### 12.5 Открытые вопросы и риски

- **[открыто] Точная JSONL-схема и стратегия миграций** (набор типов событий, версионирование
  полей, как хранить ветвь/leaf, формат compaction/branch-summary, правила coalesce/fork
  provenance) — заморозить в отдельном контракте до реализации.
- **[открыто] Durability-политика** `fsync`/group commit и поведение при потере питания vs
  software crash; нужны замеры на Android FS; без явного выбора не обещать power-loss
  durability.
- **[открыто] Binder-транспорт для больших потоков**: FD/pipe vs SharedMemory, chunking и
  лимиты; проверить на устройстве/нагрузке.
- **[открыто] `:server`/`:router` lifecycle target 28 vs будущие targetSdk**, OEM (Samsung/
  Xiaomi/Huawei) убийства, лимит phantom processes, Android 17 memory limiter и cross-profile
  loopback; фиксировать probe-матрицей.
- **[открыто] Провайдерский план direct** (какие wire-семейства и порядок), а также
  фиксированные OAuth callback-порты и их коллизии; router-only остаётся текущим состоянием.
- **[открыто] Изоляция расширений на Android без root**: `isolatedProcess` не даёт файлов/сети;
  нужен ли отдельный broker-контракт для project-local MCP/LSP или в v1 только remote/явно
  доверенные? (рекомендация: remote/opt-in trusted, hooks off).
- **[открыто] Workspace snapshots/merge implementation** (copy vs content-addressed/overlay),
  retention/GC и пользовательский UX конфликтов; Git не должен быть скрытой зависимостью.
- **[открыто] Поведение `unknown outcome`**: как UI/пользователь выполняет reconciliation
  без введения запрещённого специального статуса (D16); нужен продуктовый язык.
- **[открыто] Плагины/подписанный marketplace**, OAuth-CIMD вместо DCR, MRTR/
  `InputRequiredResult` (server-to-client input requests) и sampling — отложены до отдельного
  threat model и не входят в v1.

### 12.6 Источники (первичные)

- Android: [App sandbox](https://source.android.com/docs/security/app-sandbox),
  [processes and threads](https://developer.android.com/guide/components/processes-and-threads),
  [Service element/`isolatedProcess`](https://developer.android.com/guide/topics/manifest/service-element#isolatedprocess),
  [FGS types](https://developer.android.com/develop/background-work/services/fgs/service-types),
  [FGS timeout](https://developer.android.com/develop/background-work/services/fgs/timeout),
  [background-start restrictions](https://developer.android.com/develop/background-work/services/fgs/restrictions-bg-start),
  [Network Security Config](https://developer.android.com/privacy-and-security/security-config),
  [SAF](https://developer.android.com/training/data-storage/shared/documents-files),
  [FBE](https://source.android.com/docs/security/features/encryption/file-based),
  [16 KB pages](https://developer.android.com/guide/practices/page-sizes),
  [Android 10 W^X](https://developer.android.com/about/versions/10/behavior-changes-10#removed-execute-permission),
  [Android 17 behavior changes](https://developer.android.com/about/versions/17/behavior-changes-all),
  [Local network permission](https://developer.android.com/privacy-and-security/local-network-permission),
  [Termux RUN_COMMAND](https://github.com/termux/termux-app/wiki/RUN_COMMAND-Intent),
  [Shizuku API](https://github.com/RikkaApps/Shizuku-API),
  [Magisk details](https://topjohnwu.github.io/Magisk/details.html).
- Протоколы/архитектура: [Codex App Server](https://learn.chatgpt.com/docs/app-server),
  [Codex App Server README](https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md),
  [ACP v2 overview](https://agentclientprotocol.com/protocol/v2/overview),
  [ACP v2 session setup](https://agentclientprotocol.com/protocol/v2/session-setup),
  [ACP v2 subagents](https://agentclientprotocol.com/protocol/v2/subagents),
  [MCP Streamable HTTP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http),
  [MCP authorization 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization),
  [MCP tools 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/server/tools),
  [MCP MRTR 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/mrtr),
  [MCP security best practices 2026-07-28](https://modelcontextprotocol.io/docs/2026-07-28/tutorials/security/security_best_practices),
  [DASP recovery draft](https://dasp-protocol.github.io/dasp/specification/recovery.html).
- Экосистемные доверительные практики: [Claude Code permissions](https://code.claude.com/docs/en/permissions),
  [Claude Code plugin security](https://code.claude.com/docs/en/plugins/security),
  [Codex approvals/security](https://learn.chatgpt.com/docs/agent-approvals-security),
  [Gemini CLI trusted folders](https://github.com/google-gemini/gemini-cli/blob/HEAD/docs/cli/trusted-folders.md),
  [OpenCode permissions](https://opencode.ai/docs/permissions/),
  [OpenCode plugins](https://opencode.ai/docs/build/plugins);
  оригинальный TypeScript OMP и omp2 — локальные исходники (`~/omp-work/packages/...`,
  `~/tmp/omp2-src/crates/...`) и документация `docs/session-tree-plan.md`, `compaction.md`,
  `rpc.md`, `approval-mode.md`.
- Канонические архитектурные модели и правила Android:
  [Hexagonal Architecture (Cockburn)](https://alistair.cockburn.us/hexagonal-architecture/),
  [The Clean Architecture (Martin)](https://blog.cleancoder.com/uncle-bob/2012/08/13/the-clean-architecture.html),
  [Guide to app architecture](https://developer.android.com/topic/architecture),
  [Architecture recommendations](https://developer.android.com/topic/architecture/recommendations),
  [Modularization guide](https://developer.android.com/topic/modularization),
  [UI layer state holders](https://developer.android.com/topic/architecture/ui-layer/stateholders).
- Внутренние факты-доноры: [agent-architecture](agent-architecture.md),
  [android-apk-agent-design](android-apk-agent-design.md), [C4 context](c4-context.md),
  [worklog](../status/layered-architecture-design-worklog.md).
