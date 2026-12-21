---
title: "C4 Dynamic — выполнение turn"
kind: architecture
status: active
date: 2026-12-21
updated: 2026-12-21
domain: runtime
---

# C4 Dynamic — прохождение одного turn

Диаграмма уровня C4 Dynamic для пути «пользовательский prompt → события в UI».

```mermaid
C4Dynamic
  title Динамика выполнения пользовательского turn

  Container(ui, "Compose UI", "Kotlin")
  Container(svc, "AgentForegroundService", "Android Service")
  Container(jni, "Bridge / RpcHost", "Rust JNI")
  Container(session, "RpcSession", "Rust")
  Container(runner, "PiAgentRunner", "Rust")
  Container(loop, "AgentLoop", "pi-agent")
  Container(router, "librouter.so", "Go")
  ContainerDb(db, "sessions.db", "SQLite")

  Rel(ui, svc, "1. prompt через AgentRepository", "Binder")
  Rel(svc, jni, "2. sendCommand JSON", "JNI")
  Rel(jni, session, "3. dispatch команды", "RpcHost")
  Rel(session, runner, "4. запуск turn", "AgentRunner")
  Rel(runner, loop, "5. модель и tool loop", "AgentLoop")
  Rel(loop, router, "6. inference-запрос", "HTTP loopback")
  Rel(session, db, "7. сохранение turn", "DurableSession")
  Rel(jni, ui, "8. message_update и tool_execution_*", "FrameSink → SharedFlow")
```

## Шаги

1. `AgentRepository.send(...)` кодирует RPC-команду и вызывает `AgentBackend.sendCommand` —
   реализацию даёт `AgentConnection` (`android/app/.../AgentConnection.kt:176`).
2. Команда проходит через Binder `AgentForegroundService.AgentBinder` и JNI
   `AragentJni.sendCommand` в `Bridge::send_command` (`crates/aragent-jni/src/bridge.rs:144`).
3. `RpcHost` диспетчеризует кадр в `RpcSession`; тот запускает turn через `PiAgentRunner`.
4. `PiAgentRunner` собирает запрос модели и уходит в `librouter.so` по loopback
   `OpenAI-compatible` HTTP (либо к direct-provider при включённой фиче).
5. `AgentLoop` исполняет tool calls через `ToolRegistry`; субагенты идут через `Supervisor`.
6. События `message_update`, `tool_execution_*` возвращаются через `FrameSink` JNI-колбэк,
   `AragentJni.frames` (`SharedFlow`) и `AgentRepository.frames`.
7. Персистентность turn выполняется через `RpcSession`/`DurableSession` в `sessions.db`.
