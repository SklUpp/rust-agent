---
title: "Архитектурный и performance-аудит репозитория (7 блоков, read-only)"
kind: status
status: active
date: 2026-12-29
updated: 2026-12-29
domain: runtime
---

# Архитектурный аудит rust-agent @ 67bd6665 (2026-12-29)

Семь параллельных read-only скаутов (Блоки 1–7) + координаторная сверка
якорей на HEAD. Коммитов аудита нет; правок кода по итогам этого документа
не вносилось.

## 1. Снимок репозитория и Executive Summary

- Ветка `main`, HEAD `67bd6665`, дерево чистое (`git status -sb`).
- LOC по языкам (без target/build/.gradle): **rs 966 файлов / 776673**,
  **kt 205 / 70794**, **go 13 / 3800**, **aidl 1 / 9**, **sh 5 / 1298**.
  Rust-часть на ~90% — legacy-стек (`aragent`, `pi-*`, `vendor/rmcp`),
  исключённый из default-members (`Cargo.toml:19-21`).
- Изоляция `aragent-engine`: **PASS** — прямые зависимости только
  async-trait/base64/pi-ast(core-grammars)/serde(_json)/similar/tokio/
  tracing/uuid/xxhash-rust (`crates/aragent-engine/Cargo.toml:11-20`);
  поиск `(jni|android|reqwest|hyper|rusqlite|sqlite|fastproot|proot)`
  даёт 5 попаданий — все комментарии/документация
  (`context_build.rs:120`, `domain.rs:178`, `engine.rs:4227,4430`,
  `hooks.rs:25`).

**Топ-5 критических проблем:**

1. **P0 IPC-RAM:** очередь событий `:server` ограничена только числом
   (960/1024, `bridge.rs:30-43`), без байтового капа: при паузe дренажа
   до ~960×256KiB ≈ 240MiB закодированных `String` в RAM процесса.
2. **P0 TTL-loss:** одно событие >512KiB возвращается-разово без
   сплита (`bridge.rs:305-310`, остаточный риск признан в
   `bridge.rs:862-873`), а `max_text_bytes=1MiB` (`engine.rs:105`)
   гарантирует такие события возможны; не-снапшотные `request()`-ответы
   (models ≤4MiB `router.rs:627`) вообще без капа, TTL там трактуется
   как потеря соединения (`AndroidAgentRuntime.kt:327`) vs drain
   сохраняет соединение (`:341`).
3. **P0 RAM-профиль не доходит до Go:** Kotlin знает totalMem
   (`RamProfile.kt:15-18` → `AgentService.kt:66-77`), но `GOMEMLIMIT`
   роутера всегда 192MiB (`patches/cpa/0002-android-runtime.patch:27`),
   shim 64MiB (`0001:616`); на 4ГБ устройстве Go живёт по 8ГБ-лимиту.
4. **P1 горячий путь стрима — 18 стадий** на одно `assistant.delta`:
   2 Rust-сериализации, 3 Kotlin-десериализации одного пейлоада,
   ≥5 полных копий + 2=UTF-16 crossings (Блок 2, таблица §3.1).
5. **P1 notices не попадают в APK:** `license-audit` собирает и гейтит
   `THIRD-PARTY-NOTICES.apk.txt` (`android-apk.yml:748,1027-1054`),
   но job `agent-apk` (`:1244-1420`) его не скачивает и в `assets/`
   не копирует (копируются только `python314.zip`/`cacert.pem`).

## 2. Карта модулей, зависимости и God-files

Манифесты: `Cargo.toml` (14 workspace-членов, default —
`aragent-engine`+`aragent-android`), 14 crate-манифестов,
`android/settings.gradle.kts` (7 активных модулей: `:agent-app`,
`:core:ui/:chat-ui/:router-ui/:json/:diagnostics/:router-bridge`;
legacy `:app/:core:native/:core:data/:feature:*` — только с
`-PincludeLegacy=true`), `router-android/go.mod` (CPA v8.1.38 +
replace на `./.cpa-src`).

Топ файлов репозитория (LOC): `aragent/session_store.rs` 15090,
`aragent/runtime.rs` 13874, `vendor/rmcp/transport/auth.rs` 10742,
`pi-builtins/sed.rs` 9635 — всё legacy/vendor. **Дефолтный путь:**

| Файл | LOC | Слой | Перегруженность |
|---|---|---|---|
| `aragent-engine/src/engine.rs` | 11408 | ядро | SessionActor (16 `pub(crate)` полей `:404-508`) + AppHost + RPC-диспетчер в одном файле |
| `a
...[truncated 10432 chars]