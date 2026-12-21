---
title: "C4 Context — Aragent"
kind: architecture
status: active
date: 2026-12-21
updated: 2026-12-21
domain: core
---

# C4 Context — система и окружение

Диаграмма уровня C4 Context по текущему дереву `feat/android-apk`. Источник фактов — код
`crates/`, `android/`, `router-android/`; нормативные границы продукта — в
[agent-architecture.md](agent-architecture.md).

```mermaid
C4Context
  title Контекст системы Aragent

  Person(user, "Пользователь", "Разработчик на Android или Termux/Linux")
  System(aragent, "Aragent", "Мобильный APK dev.aragent.app и standalone CLI arag: LLM-агент, инструменты, сессии")
  System_Ext(providers, "LLM providers", "Внешние API моделей через OpenAI-совместимый протокол")
  System_Ext(android, "Android OS", "FGS, Binder, WebView, Storage Access Framework")
  System_Ext(devhost, "MCP и LSP серверы", "Внешние процессы, запускаемые агентом")

  Rel(user, aragent, "Работает с чатом, сессиями, проектами и роутером", "UI / CLI")
  Rel(aragent, android, "Использует сервисы, файлы и WebView", "Android API")
  Rel(aragent, providers, "Отправляет запросы к моделям", "HTTPS / OpenAI API")
  Rel(aragent, devhost, "Вызывает инструменты MCP и LSP", "stdio / JSON-RPC")
```

## Участники

- Пользователь работает через Compose-интерфейс APK (`android/app`) либо через CLI `arag`
  (`crates/aragent/src/main.rs`).
- LLM-провайдеры доступны через встроенный Go-роутер `librouter.so` или напрямую через
  `direct-providers` (`crates/pi-agent/src/provider_anthropic.rs`, `provider_ollama.rs`).
- Android OS предоставляет foreground service, Binder IPC, WebView и SAF.
- MCP/LSP-серверы запускаются как внешние процессы (`crates/pi-agent/src/mcp/`,
  `crates/pi-agent/src/lsp/`).
