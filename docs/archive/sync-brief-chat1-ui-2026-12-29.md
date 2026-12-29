---
title: "Sync Brief → Chat 1 (UI / Design) at HEAD cf13a46c (2026-12-29)"
kind: archive
status: superseded
date: 2026-12-29
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "stale sync snapshot at cf13a46c; open tails carried into the unified plan, UI facts live in code and chat-ui spec"
domain: android
---

# SYNC BRIEF → Chat 1 (UI / Design)

HEAD `cf13a46c` (origin `f3858ee2` +2 local: slash/@ `74bfe9d2`, stale-guard
`cf13a46c`; compile-fix `0d94938e` локально поверх). Дельта от `83dc70bc`:
35 коммитов. CI `52478947536` на `f3858ee2` — FAILURE (Rust clippy/host-tests,
латентные поломки декомпозиции; Kotlin все джобы зелёные); фикс `0d94938e`
не запушен. Аудит read-only по коду, не по докам.

## Размеры файлов (строк)

ToolPresentation.kt 1813 · ChatToolCards.kt 3828 · AgentChatViewModel.kt 3124 ·
TimelineProjector.kt 1004 · ChatStateReducer.kt 198 · RichContent.kt 736 ·
MarkdownCache.kt 230 · DetailsRetention.kt 64 · ProtocolEventDecoder.kt 475 ·
ToolRendererRegistry.kt 263 (существует, `ToolRendererRegistry:119`,
`specFor(name,args):246`) · FileIcons.kt 163 · ChatComposerCore.kt 548 ·
ChatModels.kt 210.

## Недавний шип (проверено в коде)

- Thinking-селектор: `ChatModels.kt:140` `effectiveThinkingLevels()`; VM
  `thinkingLevel` + ladder-reset; `ThinkingLevelRow` в ChatComposerCore.
  Скрыт при `reasoning==false`; declared побеждают; `reasoning==true` без
  levels → fallback none/low/medium/high; undeclared → скрыт.
- Slash-меню + `@`-autocomplete: бары в ChatComposerCore (`slashQuery`/
  `atToken`/`replaceAtToken`); standalone `WorkspaceFileIndex.kt:11` в
  agent-app (класс) — НЕ LEGACY `:core:data` object (заморожен).
- W2-UI-LOCK: `MarkdownCache.kt:170-183` парсинг вне
  `synchronized(markdownCacheLock)` (лок только get/put).
- `RichContent.kt:89-94` lastBlocks по prefix-extend `lastBlocksText`.
- DetailsRetention 8 MiB (`DetailsRetention.kt:16,30-64`); wired на snapshot
  (`AgentChatViewModel.kt:885` keepId="") + upsert (`ChatStateReducer.kt:30`).

## 90 Hz / UI RAM

- ✅ MarkdownCache lock, stale lastBlocks, DetailsRetention-on-snapshot — закрыты.
- ⚠️ Двойной подсчёт `output+partialOutput` vs 64 Ki (`ChatToolCards.kt:173-177`)
  — латентный: поля взаимоисключающие (`ChatModels.kt:72-79`, fallback `:182-184`).
- `text+delta` (`ChatStateReducer.kt:80-90`) митигирован коалесценцией декодера
  per-batch (`ProtocolEventDecoder.kt:389-410`), poll 120 мс.
- ❌ Scroll-компенсация при вставке шапки выше вьюпорта — NOT FOUND
  (`ChatScrollPolicy` follow-state only; `timelineDataRevision` исключает
  expansion). Для плоской группировки нужна новая логика.

## PR-D 23 хвоста

Источник: `docs/archive/scout-prd-diff-2026-12-28.md` «Really remaining tails»;
`docs/status/pr-d-mockup-audit-2026-12-28.md:52-86` — pre-package snapshot.

- Закрыты (a): 1 thinking dividers (`ChatTimelineComponents.kt:573-582`) ·
  2 digest Folder/Clock (`TurnDigest.kt:520-531`) · 4/5 TopBar ctx-pill
  (`AgentChatScreen.kt:967-981`) · 11 todo counters (`ChatToolCards.kt:2994-3042`) ·
  17 surface step mostly (`AragentTheme.kt:424-425,466-467`) · 19 mdLink
  монохром (`RichContent.kt:130-132`; остаток — синяя wrap-кнопка `:687`).
- Снят монохромом (c): 20 — нет 1dp red frame, только errSurface/L1
  (`ChatToolCards.kt:1467-1472,2280`); рамок `.io-output`/`.file-card` в app нет.
- Актуальны (b): 3 running footer live duration (`ChatTurnFooter.kt:153-154`) ·
  6 status-bar diagnostics slot partial (`ChatStatusBar.kt:111,229-230`) ·
  7 TodoFloatingBar unverified (`AgentChatScreen.kt:1867`) · 8 ast_grep `meta:`
  дропаются inline (`ChatToolCards.kt:371-375`; MatchRing `:2641`) · 9 glob flow ·
  10 multi-write accordions (`:2078`) · 12 Ask slot3 glyph · 13 Ask sheet tab sync ·
  14 read multi clickability · 15 Models modality partial (`ModelPickerSheet.kt:459`) ·
  16 composer send/stop deviations · 18 muted tokens unwired (`AragentTheme.kt:74`
  vs live alpha75 `ChatTimelineComponents.kt:571`) · 21 FullText custom tab strip
  (`ChatToolCards.kt:685`) · 22 dead ticker code (`:224,241,322`) · 23 empty-state partial.

## ToolWarnings (Rust ↔ Kotlin)

`details.rs` Serialize-only, `deny_unknown_fields` — NOT FOUND. Поля: read
`notes/notesTruncated :214-220` · edit `warnings/warningsTruncated :287-309` ·
ast_edit `parseErrors/parseErrorsTruncated :349-352` · glob только `count/limit
:33-38` (Kotlin выводит truncated из `count>=limit`) · grep
`skippedUnreadable/oversizedFiles/cappedFiles/limitReached/outputTruncated :53-62` ·
ast_grep `parseErrorsTotal/limitReached :77-80`. Kotlin: `DetailsFacts.kt:131`
`buildToolWarnings`; `ToolPresentation.kt:207,775`. Маркер
`[grep output truncated]` — константа с обеих сторон
(`GrepWebPresentation.kt:185-188`, `file_search.rs:67,627`).

## Плоская автогруппировка (10 с / +2 с) — готовность

Структура готова: `TimelineProjector.kt:394-456` flat TimelineRow, header —
own LazyItem; run-группировка `:520+`; timestamps `ChatModels.kt:54-63`.
Временнóй логики НЕТ (grep 10_000/2000 = 0). Левая полоса 0px: прецедент
`TurnDigest.kt:466-486` stripe at edge + `AgentChatScreen.kt:1127-1145`.
Expanded-state готов: `AgentChatScreen.kt:600-610` rememberSaveable(sessionId).

## Координация

HOT: AgentChatViewModel.kt (4 потока), ChatToolCards.kt + RichContent.kt (2–3).
Чаты 2/3 пересекаются через TimelineProjector/ChatModels (группировка),
ToolPresentation/DetailsFacts (warnings), ProtocolEventDecoder/ChatStateReducer
(стриминг), ChatComposerCore. LEGACY заморожен: android/app, android/feature/*,
`:core:data`, `:core:native`, crates/pi-agent, crates/aragent, crates/aragent-jni.
