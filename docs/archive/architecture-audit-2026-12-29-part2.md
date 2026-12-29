---
title: "Архитектурный аудит rust-agent (часть 2: конфликты, реестр P0–P2, тесты и порядок рефакторинга)"
kind: archive
status: superseded
date: 2026-12-29
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "audit snapshot at 67bd6665; findings carried into the RFC record and unified plan"
domain: runtime
---

# Архитектурный аудит rust-agent @ 67bd6665 — часть 2 (2026-12-29)

Часть 1 (`architecture-audit-2026-12-29-part1.md`): снимок, карта
модулей, послойные факты. Здесь — §§4–6 шаблона аудита.

## 4. Перекрёстные конфликты и дублирование логики

| Слой A | Слой B | Суть | Риск |
|---|---|---|---|
| `engine.rs:105` `max_text_bytes=1MiB` | `bridge.rs:229` cap 512KiB | одиночное событие 512KiB–1MiB не влезает в parcel | P0 TTL-loss |
| `bridge.rs:30` queue cap только числом | `engine.rs:103` payload ≤256KiB × 960 | нет байт-капа очереди | P0 RAM ~240MiB |
| `domain.rs:872` snapshot accounting (serialized) | `bridge.rs:244` batch accounting (escaped-raw) | две формулы одного конверта | расхождение у границы капа |
| `bridge.rs:47-54` control = approval/ask/TurnFinished | `AgentChatViewModel.kt:1960ff` resync только idle | durable ToolResult/AssistantMessage не control | при флуде дроп; зависший `running` до probe-окна |
| `RamProfile.kt:15` totalMem известен | `RouterConfigs.kt:34-71` env не эмитит; Go фикс 192MiB (`0002:27`) | RAM-профиль обрезан на границе Kotlin→Go | P0 на 4ГБ |
| `AgentChatViewModel.kt:332` 2MiB attachment | `domain.rs:153` `MAX_ATTACHMENT_BYTES` | дублированные константы без единого источника | дрейф при правке одной |
| `file_search.rs:581` `[grep output truncated]` | `ToolPresentation.kt:2950` та же строка | вербатим-дубль маркера | смена одной стороны ломает парсинг |
| `ToolPresentation.kt:31,53,65` kt-truncate 52 | `args.rs:270`/`diff.rs:134,252` (200 и 500!)/`file_search.rs:64`/`output.rs:17` (8000) | 5+ независимых транкейтеров, две константы diff | несогласованные обрезки |
| `ToolPresentation.kt:2876` normalizeGrepPath | `paths.rs:92`/`file_search.rs:1126`/`parser.rs:653` | 4 нормализатора путей (`./`-strip только в kt) | разные ключи группировки |
| `tokio full` workspace (`Cargo.toml:318`) | engine нужен подмножеству | фичи `signal/net/process` в portable-ядре | размер/поверхность |
| desktop `memory_store.rs` (PRAGMA полные) | android-порт (Блок 4) | риск потерять `memories_fts_au` при порте mnemopi-схемы | stale FTS при UPDATE |

## 5. Единый реестр проблем (P0 → P1 → P2)

| ID | Sev | Кат. | Локация | Проблема и доказательство | Фикс |
|---|---|---|---|---|---|
| A1 | P0 | RAM/IPC | `bridge.rs:30-43,107-210` | очередь без байт-капа; ~240MiB worst-case при паузе drain | byte-budget очередь (sum parcel_cost ≤ N MiB), drop-oldest по байтам |
| A2 | P0 | IPC | `bridge.rs:305-310,862-873`; `engine.rs:105` | oversized-одиночка >512KiB → TTL, событие потеряно до resync | cap `max_text_bytes` ≤ 384KiB для event-пейлоадов ИЛИ сплит assistant.delta на границе; `request()` TTL-семантика = drain (не disconnect) |
| A3 | P0 | RAM | `0002:27`, `0001:616`, `RouterConfigs.kt:34-71` | GOMEMLIMIT не зависит от RAM-профиля | форвард totalMem в env/router config при старте; 128MiB/48MiB на LOW |
| A4 | P0 | Arch | `android-apk.yml:1244-1420` vs `:748` | notices не в APK | download-artifact license-audit → `assets/THIRD-PARTY-NOTICES.apk.txt` в agent-apk job |
| A5 | P1 | CPU/IPC | `jni.rs:183-192` | JNI re-escape всего батча (ser#2) | нативный `Vec<String>` через JNI-массив вместо JSON-конверта |
| A6 | P1 | CPU | `AgentChatViewModel.kt:1853-1875` (deser#3) + `:59-70` (deser#2) | конверт парсится дважды | один parse в runtime, проброс JsonObject |
| A7 | P1 | CPU | `turn_loop.rs:268-285` | whole-buffer clone на каждую дельту для TTSR | инкрементальный matcher по суффиксу (без полного клона) |
| A8 | P1 | CPU/RAM | `ChatStateReducer.appendDetailedDelta` (`AgentChatViewModel.kt:2175-2203`) | O(len) copy бабла × ~8/s | StringBuilder-аккумулятор в проекторе, материализовать на flush |
| A9 | P1 | RAM | `file_search.rs:215-230,336` | collect всего дерева до truncate | cap записей в walker-адаптере (limit+margin) |
| A10 | P1 | Arch | `bridge.rs:815-820` + `engine.rs:161` | 2 worker-thread vs JoinSet-окно 4; blocking_threads дефолт 512 | `worker_threads(4)` при окне 4 или окно=2; `blocking_threads(32)` явно |
| A11 | P1 | Crash/Arch | `pi-vcs/git.rs:~30-47` (android `git.rs`), `cli.rs:106-107` | нет общей блокировки git; index.lock не обрабатывается | per-repo async Mutex в AndroidGitPort; read-only CLI всегда с `--no-optional-locks` |
| A12 | P1 | RAM | `eval_kernel/kernel.rs:698-712` | frame-size check после полной буферизации строки | take-limit на line reader (MAX+1) |
| A13 | P1 | CPU | `ChatToolCards.kt:1677`, `RichContent.kt:81` | Markdown/tool-JSON parse на Main при каждом chunk | parse в `Dispatchers.Default` с кэш-ключом по id+rev; stable-prefix уже есть — расширить |
| A14 | P2 | Size | `Cargo.toml:318` `tokio/full` | лишние фичи в engine | сузить workspace-фичи tokio до используемых |
| A15 | P2 | Size | cargo duplicates (`base64`, `bitflags`, `nix`) | две версии в графе android | унифицировать через workspace deps при следующем апдейте |
| A16 | P2 | RAM | `blob.rs:128-150` | диск-CAS без total-cap | суммарный cap + GC по размеру при старте |
| A17 | P2 | Arch | `git.rs:47` OnceLock Repo | gix-кэш без бюджета на жизнь процесса | лимит кэша/переоткрытие по размеру репо |
| A18 | P2 | IPC | `RouterService.kt:66-70` | onDestroy quitSafely до stop-post | stop синхронно до quit |
| A19 | P2 | Arch | `android/app` дубль модуля | второй APK-модуль в дереве | удалить или задокументировать frozen-статус в settings |
| A20 | P2 | Crash | release debug-подпись (`build.gradle.kts:47`) | релизный APK подписан debug-ключом | release keystore вне репо |

## 6. Карта тестов и безопасный порядок рефакторинга

Покрыто хорошо: engine inline-тесты в 35 файлах (`domain/engine/
protocol/diff/args/compaction/hooks/policy/edit_core`), android 29
файлов, bridge-тесты (`bridge.rs:348+`), Kotlin: agent-app 29 файлов,
chat-ui 15, ui 5. Go: `ca_test.go` 8 + `router_test.go` 10+ тестов.

**Нулевое покрытие (evidence: grep `#[test]|@Test` = 0):**
`crates/aragent-android/src/jni.rs` (вся JNI-граница!),
`crates/aragent-engine/src/{details.rs,context_build.rs,lib.rs}`,
`:core:router-bridge`, `:core:native`, `:app`, `:benchmark`.
Мёртвый код: `#[allow(dead_code)]` в default-крейтах — 1
(`log.rs:150`); TODO/FIXME/HACK в проде ≈ **0** (единственный хит —
тест-строка). Characterization-нужды перед распилом: jni.rs-обёртки
(через fake env сложно — нужен хотя бы smoke), details.rs
сериализация, context_build компоновка.

**Порядок волн (безопасно относительно PR 4.x Блока 4):**

1. **До/параллельно с Блоком 4 (P0):** A4 (notices в APK — 1 шаг CI),
   A3 (GOMEMLIMIT по RAM-профилю — образец уже есть в Rust-профиле),
   A1+A2 (байт-кап очереди + TTL-семантика request()).
2. **Сразу после Блока 4 (P1):** A5+A6 (один parse-контур JNI→VM),
   A7 (TTSR без whole-clone), A8 (аккумулятор дельт в проекторе),
   A10 (worker_threads под окно).
3. **Параллельно/после (P1/P2):** A9/A12/A13 (лимиты чтения и parse на
   Default), A11 (git-mutex), A14–A20 (фичи, дубли, диск-капы,
   onDestroy, дубль-модуль, подпись).
4. **Перед распилом god-files:** characterization-тесты на jni.rs,
   details.rs, context_build.rs; затем `engine.rs` (11408) и
   `ToolPresentation.kt` (4301) — по подсистемам за тестами.
