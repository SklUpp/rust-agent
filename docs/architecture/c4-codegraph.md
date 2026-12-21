---
title: "C4 + CodeGraph — объединённая карта Aragent"
kind: architecture
status: active
date: 2026-12-21
updated: 2026-12-21
domain: core
---

# C4 + CodeGraph

Объединённая карта: C4-уровни (контейнеры и компоненты) связаны с фактическими
символами из локального индекса CodeGraph (`.codegraph/codegraph.db`). Снимок индекса
на 2026-12-21: **786 файлов, 39 764 узла, 170 082 связи**; якоря получены через
`codegraph query` / `codegraph node`, обновление — `codegraph sync`.

## Контейнеры и процессы

```mermaid
flowchart TB
  subgraph APP["Android приложение dev.aragent.agent"]
    UI["AgentChatScreen / AgentChatViewModel<br/>AgentChatScreen.kt:68 / AgentChatViewModel.kt:76"] --> RT["AndroidAgentRuntime<br/>AndroidAgentRuntime.kt:41"]
    UI --> CHATUI["Shared :core:chat-ui<br/>ChatModels.kt / ChatComposerCore.kt"]
    UI --> RUI["Shared :core:router-ui<br/>RouterScreen.kt:95"]
    CRED["RouterCredentials<br/>RouterCredentials.kt"] --> RT
    CFG["RouterConfig<br/>RouterConfig.kt"] --> RT
  end

  subgraph SERVER["Процесс :server (AIDL IAgentService)"]
    SVC["AgentService<br/>AgentService.kt:18"] --> JNI["AgentNative<br/>AgentNative.kt"]
    JNI --> BR["Bridge<br/>bridge.rs:32"]
    BR --> HOST["AppHost<br/>engine.rs:764"]
    HOST --> ACT["SessionActor<br/>engine.rs:100"]
    ACT --> TOOLS["ToolPolicy / PiShellAdapter / BashAwarePolicy / Workspace<br/>aragent-engine policy.rs:37 / shell.rs:28 / policy.rs:12 / workspace.rs:17"]
    ACT --> APPROVE["ApprovalQueue<br/>approval.rs:23"]
    ACT --> STORE["JsonlSessionStore<br/>store.rs:23"]
    HOST --> GW["RouterModelGateway<br/>router.rs:79 (+ adapted tls/sse)"]
  end

  subgraph ROUTER["Процесс :router"]
    RCLIENT["RouterClient<br/>RouterClient.kt:25"] --> RSVC["RouterService<br/>RouterService.kt:19"]
    RSVC --> RJNI["RouterJni<br/>RouterJni.kt:10"]
    RJNI --> ROUTERLIB["librouter.so<br/>Go c-shared"]
  end

  RT -->|"AIDL Binder"| SVC
  RT -->|"Messenger start/status"| RCLIENT
  RT -->|"JNI"| JNI
  GW -->|"HTTP loopback /v1"| ROUTERLIB
  STORE --> FILES[("JSONL + .lock<br/>filesDir/agent/sessions")]
  ROUTERLIB --> EXT[("LLM providers<br/>HTTPS")]
```

## Компоненты минимального агента

```mermaid
C4Component
  title aragent-engine: от UI до сессии и инструментов

  Container(ui, "AgentChatScreen / AgentChatViewModel", "Kotlin, Compose", "UI-состояние, модели, сообщения, approval")
  Container(apprt, "AndroidAgentRuntime", "Kotlin, AIDL", "Запуск router/server, drainEvents")
  Container(svc, "AgentService", "Kotlin, :server", "FGS + IAgentService")
  Container(jni, "AgentNative + Bridge", "Rust, aragent-android", "JNI envelope, Protocol, events")
  Container(host, "AppHost / SessionActor", "Rust, aragent-engine", "Turn loop, policy, tools")
  Container(store, "JsonlSessionStore", "Rust", "JSONL journal + flock")
  Container(router, "RouterModelGateway", "Rust", "OpenAI-compatible SSE, models.list")

  Rel(ui, apprt, "request / state")
  Rel(apprt, svc, "AIDL IAgentService")
  Rel(svc, jni, "JNI")
  Rel(jni, host, "JSON command")
  Rel(host, store, "append / open_writer")
  Rel(host, router, "stream / list_models")

  Component(approval, "ApprovalQueue", "Rust", "oneshot + fail-closed")
  Component(policy, "BashAwarePolicy + ToolPolicy", "Rust", "read=Allow; write/edit/bash=Ask; pi-shell BashPolicy forbidden")
  Component(shell, "PiShellAdapter", "Rust + pi-shell", "persistent brush-shell; 30s timeout; 256 KiB tail")
  Component(workspace, "AppPrivateWorkspace", "Rust", "path/symlink guards, bounded read, atomic write")
  Component(routerlib, "librouter.so", "Go", "127.0.0.1:8299")
  Component(chatui, "shared :core:chat-ui", "Kotlin, Compose", "moved presentational chat components from feature:chat")
  Component(routerui, "shared :core:router-ui", "Kotlin, Compose", "moved RouterScreen/guard/parser from feature:router")

  Rel(routerlib, routerui, "loopback /management.html + OAuth")
  Rel(ui, chatui, "reuse")
  Rel(ui, routerui, "Providers panel")

  Rel(host, approval, "Ask")
  Rel(host, policy, "evaluate")
  Rel(host, shell, "bash")
  Rel(host, workspace, "read/write/edit")
  Rel(router, routerlib, "HTTP loopback")
```

## Якоря CodeGraph

| Элемент C4 | Символ и файл | Назначение |
|---|---|---|
| Host / UI | `AgentChatUiState` — `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentChatViewModel.kt:54`; `AgentChatViewModel` — `:76`; `AgentChatScreen` — `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentChatScreen.kt:68` | `StateFlow` состояния, команды, события, Compose-экран |
| Shared UI | `ChatComposerCore` — `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ChatComposerCore.kt:37`; `ChatModels.kt:3,20,50` (`ChatMessage`/`ToolRun`/`ChatTimelineItem`); `UserMessageBubble`/`AssistantMessageCard`/`ToolExecutionCard`/`ModelPickerSheet` | перенесено из `feature:chat`, без `:core:data` |
| Shared router UI | `RouterScreen` — `android/core/router-ui/src/main/kotlin/dev/aragent/core/routerui/RouterScreen.kt:95`; `RouterUiState` — `RouterModels.kt:10`; `RouterStatusParser` — `RouterStatusParser.kt:15`; `RouterUrlGuard` — `RouterUrlGuard.kt:7` | перенесено из `feature:router`; Providers/OAuth через loopback |
| Runtime bridge | `AndroidAgentRuntime` — `android/agent-app/src/main/kotlin/dev/aragent/agent/AndroidAgentRuntime.kt:41`; `AgentRuntime` — `AgentRuntime.kt`; `RouterClient` — `android/agent-app/src/main/kotlin/dev/aragent/core/nativebridge/RouterClient.kt:25` | AIDL-клиент, запуск/status `:router`, drainEvents |
| Process `:server` | `AgentService` — `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentService.kt:18` | FGS + `IAgentService.Stub` |
| JNI | `AgentNative` — `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentNative.kt`; `Bridge` — `crates/aragent-android/src/bridge.rs:32` | JSON-команды/события |
| Engine | `AppHost` — `crates/aragent-engine/src/engine.rs:764`; `SessionActor` — `crates/aragent-engine/src/engine.rs:100` | turn loop, writer lease |
| Tools | `ToolPolicy` — `crates/aragent-engine/src/policy.rs:37`; `PiShellAdapter` — `crates/aragent-android/src/shell.rs:28`; `BashAwarePolicy` — `crates/aragent-android/src/policy.rs:12`; `AppPrivateWorkspace` — `crates/aragent-android/src/workspace.rs:17` | policy/exec/files |
| Approval | `ApprovalQueue` — `crates/aragent-android/src/approval.rs:23` | approval fail-closed |
| Persistence | `JsonlSessionStore` — `crates/aragent-android/src/store.rs:23` | JSONL + `.lock` |
| Provider | `RouterModelGateway` — `crates/aragent-android/src/router.rs:79`; `router/tls.rs`, `router/sse.rs` | `/v1/models`, SSE (adapted from `pi-agent`) |
| Router | `RouterService` — `android/agent-app/src/main/kotlin/dev/aragent/core/nativebridge/RouterService.kt:19`; `RouterJni` — `.../RouterJni.kt:10` | `librouter.so` |

## Легаси-контур (не подключён к `agent-app`)

| Элемент | CodeGraph-якорь | Статус |
|---|---|---|
| Старый JNI | `AragentJni` — `android/core/native/.../AragentJni.kt:30` | не входит в aragent-engine |
| Старый runtime | `Bridge` — `crates/aragent-jni/src/bridge.rs:88`; `RpcHost` — `crates/aragent/src/rpc/mode.rs:781`; `RpcSession` — `crates/aragent/src/rpc/session.rs:295` | не входит |
| Старый loop | `PiAgentRunner` — `crates/aragent/src/runtime.rs:234`; `AgentLoop` — `crates/pi-agent/src/loop.rs:945`; `Supervisor` — `crates/pi-agent/src/supervisor.rs:525` | не входит |

Связанные C4-документы: [контейнеры](c4-containers.md), [компоненты](c4-components-runtime.md),
[минимальный агент](minimal-agent-router.md).
