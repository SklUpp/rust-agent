---
title: "C4 Components — Rust runtime"
kind: architecture
status: active
date: 2026-12-21
updated: 2026-12-21
domain: runtime
---

# C4 Component — внутренности Rust-runtime

Диаграмма уровня C4 Component для `libaragent.so`: путь от JNI-команды до агентного цикла,
инструментов и персистентности.

```mermaid
C4Component
  title Компоненты libaragent.so и pi-agent

  Container(ui, "Compose UI", "Kotlin", "Экраны и ViewModel")
  Container(router, "librouter.so", "Go", "Локальный OpenAI-совместимый роутер")
  ContainerDb(db, "sessions.db", "SQLite", "Долговременное состояние")

  Container_Boundary(runtime, "libaragent.so") {
    Component(bridge, "Bridge", "Rust, aragent-jni", "JNI entry points, FrameSink, catch_unwind")
    Component(rpchost, "RpcHost", "Rust, rpc/mode.rs", "Команды, очередь событий, транспортно-нейтральный цикл")
    Component(session, "RpcSession", "Rust, rpc/session.rs", "Состояние сессии, turn pump, host tools")
    Component(runner, "PiAgentRunner", "Rust, runtime.rs", "Мост RPC в pi-agent, конфиг и провайдеры")
    Component(loop, "AgentLoop", "Rust, pi-agent/loop.rs", "Основной цикл модели и tool calls")
    Component(supervisor, "Supervisor", "Rust, pi-agent/supervisor.rs", "Дочерние агенты, lifecycle, отмена")
    Component(tools, "ToolRegistry", "Rust, pi-agent/tools", "Bash, Read, Edit, MCP, LSP, Task и др.")
    Component(durable, "DurableSession", "Rust, durable_session.rs", "Writer lease, персистентность, восстановление")
  }

  Rel(ui, bridge, "Отправляет команды через JNI", "JSON frames")
  Rel(bridge, rpchost, "Передаёт входящие кадры", "Rust call")
  Rel(rpchost, session, "Вызывает команды сессии", "Rust call")
  Rel(session, runner, "Запускает turn", "AgentRunner")
  Rel(runner, loop, "Выполняет цикл", "AgentLoop")
  Rel(loop, tools, "Вызывает инструменты", "Tool trait")
  Rel(runner, supervisor, "Управляет субагентами", "Rust API")
  Rel(session, durable, "Сохраняет состояние", "DurableSession")
  Rel(durable, db, "Читает и пишет", "SQLite")
  Rel(runner, router, "Запрашивает модель", "HTTP")
  Rel(bridge, ui, "Отправляет события", "FrameSink → SharedFlow")
```

## Компоненты

- `Bridge` (`crates/aragent-jni/src/bridge.rs:88`) — JNI-граница: `init_runtime`, `send_command`,
  `list_sessions`, `delete_session`, `shutdown_runtime`; все ответы в JSON-конверте.
- `RpcHost` (`crates/aragent/src/rpc/mode.rs:781`) — транспортно-нейтральный хост RPC,
  отделён от stdio-транспорта.
- `RpcSession` (`crates/aragent/src/rpc/session.rs:295`) — долгоживущее состояние сессии,
  turn pump, host tools/URIs, subagents.
- `PiAgentRunner` (`crates/aragent/src/runtime.rs:234`) — реализация `AgentRunner` поверх
  `pi-agent`, выбор провайдера, реестр инструментов, MCP/LSP.
- `AgentLoop` (`crates/pi-agent/src/loop.rs:945`) и `Supervisor`
  (`crates/pi-agent/src/supervisor.rs:525`) — цикл модели и управление дочерними агентами.
- `DurableSession` (`crates/aragent/src/durable_session.rs`) и `sessions.db`
  (`crates/aragent/src/session_store.rs:64`) — SQLite-персистентность и writer lease.
