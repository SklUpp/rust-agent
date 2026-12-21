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
  subgraph APP["Android приложение dev.aragent.mini"]
    UI["MiniChatScreen / MiniChatViewModel<br/>:58"] --> RT["AndroidMiniAgentRuntime<br/>:39"]
    CRED["MiniRouterCredentials<br/>:15"] --> RT
    CFG["MiniRouterConfig<br/>:16"] --> RT
  end

  subgraph SERVER["Процесс :server (AIDL IMiniAgent)"]
    SVC["MiniAgentService<br/>:14"] --> JNI["MiniAgentJni<br/>:4"]
    JNI --> BR["Bridge<br/>bridge.rs:27"]
    BR --> HOST["AppHost<br/>engine.rs:644"]
    HOST --> ACT["SessionActor<br/>engine.rs:86"]
    ACT --> TOOLS["ToolPolicy / AndroidShell / Workspace<br/>policy.rs:37 / shell.rs:17 / workspace.rs:12"]
    ACT --> APPROVE["ApprovalQueue<br/>approval.rs:23"]
    ACT --> STORE["JsonlSessionStore<br/>store.rs:17"]
    HOST --> GW["RouterModelGateway<br/>router.rs:75"]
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
  title mini-agent: от UI до сессии и инструментов

  Container(ui, "MiniChatScreen / MiniChatViewModel", "Kotlin, Compose", "UI-состояние, модели, сообщения, approval")
  Container(apprt, "AndroidMiniAgentRuntime", "Kotlin, AIDL", "Запуск router/server, drainEvents")
  Container(svc, "MiniAgentService", "Kotlin, :server", "FGS + IMiniAgent")
  Container(jni, "MiniAgentJni + Bridge", "Rust, mini-agent-jni", "JNI envelope, Protocol, events")
  Container(host, "AppHost / SessionActor", "Rust, mini-agent", "Turn loop, policy, tools")
  Container(store, "JsonlSessionStore", "Rust", "JSONL journal + flock")
  Container(router, "RouterModelGateway", "Rust", "OpenAI-compatible SSE, models.list")

  Rel(ui, apprt, "request / state")
  Rel(apprt, svc, "AIDL IMiniAgent")
  Rel(svc, jni, "JNI")
  Rel(jni, host, "JSON command")
  Rel(host, store, "append / open_writer")
  Rel(host, router, "stream / list_models")

  Component(approval, "ApprovalQueue", "Rust", "oneshot + fail-closed")
  Component(policy, "ToolPolicy", "Rust", "read=Allow, write/edit/bash=Ask")
  Component(shell, "AndroidShell", "Rust", "bounded /system/bin/sh")
  Component(workspace, "AppPrivateWorkspace", "Rust", "path checks, atomic writes")
  Component(routerlib, "librouter.so", "Go", "127.0.0.1:8299")

  Rel(host, approval, "Ask")
  Rel(host, policy, "evaluate")
  Rel(host, shell, "bash")
  Rel(host, workspace, "read/write/edit")
  Rel(router, routerlib, "HTTP loopback")
```

## Якоря CodeGraph

| Элемент C4 | Символ и файл | Назначение |
|---|---|---|
| Host / UI | `MiniChatViewModel` — `android/mini-app/src/main/kotlin/dev/aragent/mini/MiniChatViewModel.kt:58` | `StateFlow` состояния, команды и события |
| Host / UI | `MiniChatScreen` — `android/mini-app/src/main/kotlin/dev/aragent/mini/MiniChatScreen.kt:38` | Compose-экран |
| Runtime bridge | `AndroidMiniAgentRuntime` — `android/mini-app/src/main/kotlin/dev/aragent/mini/AndroidMiniAgentRuntime.kt:39` | AIDL-клиент и запуск `:router` |
| Process `:server` | `MiniAgentService` — `android/mini-app/src/main/kotlin/dev/aragent/mini/MiniAgentService.kt:14` | FGS + `IMiniAgent.Stub` |
| JNI | `MiniAgentJni` — `android/mini-app/src/main/kotlin/dev/aragent/mini/MiniAgentJni.kt:4`; `Bridge` — `crates/mini-agent-jni/src/bridge.rs:27` | JSON-команды/события |
| Engine | `AppHost` — `crates/mini-agent/src/engine.rs:644`; `SessionActor` — `crates/mini-agent/src/engine.rs:86` | turn loop, writer lease |
| Tools | `ToolPolicy` — `crates/mini-agent/src/policy.rs:37`; `AndroidShell` — `crates/mini-agent-jni/src/shell.rs:17`; `AppPrivateWorkspace` — `crates/mini-agent-jni/src/workspace.rs:12` | policy/exec/files |
| Approval | `ApprovalQueue` — `crates/mini-agent-jni/src/approval.rs:23` | approval fail-closed |
| Persistence | `JsonlSessionStore` — `crates/mini-agent-jni/src/store.rs:17` | JSONL + `.lock` |
| Provider | `RouterModelGateway` — `crates/mini-agent-jni/src/router.rs:75` | `/v1/models`, SSE |
| Router | `RouterService` — `android/mini-app/src/main/kotlin/dev/aragent/core/nativebridge/RouterService.kt:19`; `RouterJni` — `android/mini-app/src/main/kotlin/dev/aragent/core/nativebridge/RouterJni.kt:10` | `librouter.so` |

## Легаси-контур (не подключён к `mini-app`)

| Элемент | CodeGraph-якорь | Статус |
|---|---|---|
| Старый JNI | `AragentJni` — `android/core/native/.../AragentJni.kt:30` | не входит в mini-agent |
| Старый runtime | `Bridge` — `crates/aragent-jni/src/bridge.rs:88`; `RpcHost` — `crates/aragent/src/rpc/mode.rs:781`; `RpcSession` — `crates/aragent/src/rpc/session.rs:295` | не входит |
| Старый loop | `PiAgentRunner` — `crates/aragent/src/runtime.rs:234`; `AgentLoop` — `crates/pi-agent/src/loop.rs:945`; `Supervisor` — `crates/pi-agent/src/supervisor.rs:525` | не входит |

Связанные C4-документы: [контейнеры](c4-containers.md), [компоненты](c4-components-runtime.md),
[минимальный агент](minimal-agent-router.md).
