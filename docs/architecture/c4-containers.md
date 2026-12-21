---
title: "C4 Containers — Aragent"
kind: architecture
status: active
date: 2026-12-21
updated: 2026-12-21
domain: core
---

# C4 Container — контейнеры APK и runtime

Диаграмма уровня C4 Container: два Android-процесса, Rust-runtime, Go-роутер и хранилище.
Детали процессов — в [android-apk-agent-design.md](android-apk-agent-design.md).

```mermaid
C4Container
  title Контейнеры Aragent

  Person(user, "Пользователь")

  System_Boundary(apk, "Android APK dev.aragent.app") {
    Container(ui, "Compose UI", "Kotlin, Jetpack Compose", "Экраны Chat, Projects, Sessions, Router и shell")
    Container(data, "Data layer", "Kotlin, :core:data", "AgentRepository, DTO, SAF, логи")
    Container(svc, "AgentForegroundService", "Android Service, :core:native", "Держит runtime и Binder-интерфейс")
    Container(jni, "libaragent.so", "Rust, aragent-jni + aragent", "Bridge, RpcHost, RpcSession, PiAgentRunner")
    Container(router, "librouter.so", "Go c-shared, CLIProxyAPI v8", "Loopback OpenAI-совместимый роутер 127.0.0.1:8199")
    ContainerDb(db, "SQLite хранилище", "sessions.db, agent.db", "Сессии, ветки, сообщения, executions, admissions")
  }

  System_Ext(providers, "LLM providers", "OpenAI, Anthropic, Ollama и др.")

  Rel(user, ui, "Использует", "Touch / Compose")
  Rel(ui, data, "Отправляет команды и читает состояние", "StateFlow / suspend")
  Rel(data, svc, "Вызывает AgentBackend", "Binder")
  Rel(svc, jni, "Вызывает JNI и принимает FrameSink", "JNI callback")
  Rel(jni, db, "Читает и пишет сессии", "SQLite")
  Rel(jni, router, "Отправляет inference-запросы", "HTTP loopback")
  Rel(router, providers, "Проксирует запросы", "HTTPS")
```

## Контейнеры

| Контейнер | Реализация | Точки входа |
|---|---|---|
| Compose UI | `:app`, `:feature:*`, `:core:ui` | `android/app/src/main/kotlin/dev/aragent/app/AppNavHost.kt` |
| Data layer | `:core:data` | `AgentRepository` (`AgentRepository.kt:60`), `AgentBackend` (`:24`) |
| AgentForegroundService | `:core:native` | `AgentForegroundService.kt:26`, `AragentJni.kt:47` |
| `libaragent.so` | `crates/aragent-jni`, `crates/aragent` | `bridge.rs:88`, `rpc/mode.rs:781`, `rpc/session.rs:295` |
| `librouter.so` | `router-android/` | `cabi.go:15`, `router.go:174` |
| SQLite | `crates/aragent/src/session_store.rs` | схема v7, таблица `sessions` (`:64`) |
