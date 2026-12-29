---
title: "Sync Brief → Chat 2 (Code / Waves / PR-L) at HEAD cf13a46c (2026-12-29)"
kind: archive
status: superseded
date: 2026-12-29
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "stale sync snapshot at cf13a46c; open tails carried into the unified plan"
domain: cross-platform
---

# SYNC BRIEF → Chat 2 (Код / Оптимизация / PR-L / Post-Wave-2)

HEAD `cf13a46c` (+ локальный compile-fix `0d94938e`), origin `f3858ee2`.
Дельта от `83dc70bc`: 35 коммитов. CI `52478947536` на `f3858ee2`: FAILURE —
Rust clippy + host tests (латентные compile-breaks), Kotlin все джобы зелёные;
фикс `0d94938e` не запушен. Замороженные зоны — LEGACY, не активный стек.

## Волны 0–3 (проверено по коду)

- W0-G1 CLOSED: `eval_kernel/kernel.rs:40` 8 MiB frame cap, oversize drained
  `:727-767`, drop note `:392`; `runners/runner.py:78-104` blob elision.
- W0-G2 CLOSED: `eval_kernel/port.rs:76-77` displays 32 / 16 MiB.
- W0-G3 CLOSED: `RouterService.kt:71-110`, latch 1250 мс (`:141`) ≤1.5 с ✓.
- W1-G4 CLOSED: `bridge.rs:359-364,427-433` RawValue без re-escape; Kotlin
  single-parse (`AndroidAgentRuntime.kt:58-65`).
- W1-G5 CLOSED: `bridge.rs:368` 512 KiB TooLarge `:371-379`; Kotlin
  TransactionTooLarge fallback (`AndroidAgentRuntime.kt:330-342`).
- W2-A9 PARTIAL: ranked bounded heap O(limit) (`pi-walker/lib.rs:1089-1152`);
  plain `collect()` (`:777-790`) всё ещё матери-materializes весь walk.
  `limit==0` CLOSED (`file_search.rs:349-352` до `is_file()`).
- pi-vcs read_only PARTIAL: `--no-optional-locks` (`git/cli.rs:80,100-107`) при
  read_only + env `GIT_OPTIONAL_LOCKS=0` всем (`:136,257`); sync-чтения через
  `run_sync(...,true)` (`read.rs:942-966`, `mutate.rs:1946`). Async `run()`
  вызывающие — `read_only=false`, только env. В `patch.rs` RunOptions NOT FOUND.
- W3-RECALL CLOSED: `memory_store.rs:440,457-459` Immediate tx.
- W3-ATTACH CLOSED: SSOT `domain.rs:153`; `SessionResult.limits`
  (`protocol.rs:242-259`); Kotlin const — fallback (`AgentChatViewModel.kt:801-850`).
- TTSR дубли (`hooks.rs`): OPEN — дедупа нет; `ToolRegistry::new`
  (`ports.rs:1284-1302`) хранит Vec как есть, `by_name` first-match.
- 0%-модули PARTIAL: тесты `budget.rs:48`, `mismatch.rs:91`, `queue.rs:217`,
  RouterIpcTest.kt есть; `#[test]` в app_host.rs/session_actor.rs NOT FOUND.

## PR-L диагностика

- set_verbose CLOSED: `DiagLog.kt:121`, `log.rs:151-153`.
- clearLogs CLOSED: `DiagnosticsExporter.kt:81-95`; reopen-append `log.rs:966-978`.
- Zip CLOSED: `DiagnosticsExporter.kt:28-79` (flush → temp zip → FileProvider share).
- NDJSON rotate CLOSED с краем: `log.rs:1008-1032` gzip-fail восстанавливает
  сегмент; упал rename-to-raw → сегмент теряется (`:1021`).
- Экран настроек CLOSED: `AgentDiagnosticsScreen.kt:59-61,204`.
- Сломанного-неподключённого на HEAD не найдено.

## Post-Wave-2 хвосты

| Пункт | Статус | Якорь |
|---|---|---|
| 3 утечки host-путей WalkerFileSearch | CLOSED | `file_search.rs:104-113` sanitize, `:140-151` display_rel; user-subpath в NotFound `:126-129` — не leak |
| Policy::evaluate аргумент-зависимая | MOVED в host | `ports.rs:2261`; engine игнорит args (`policy.rs:128`); android bash/eval (`policy.rs:70-94`) |
| Per-actor Arc\<ToolRegistry\> | PARTIAL | поле `session_actor.rs:112`, инстанс — shared синглтон `tools/mod.rs:95-96` |
| spawn_blocking отмена AppPrivateWorkspace | PARTIAL | `workspace.rs:565-663` select!; blocked-поток бросается, не прерывается |
| pi-shell minimizer | OPEN (docs≠факт) | `aragent-android/Cargo.toml:22` включает `minimizer` — .so шипит полный minimizer вопреки slim-комментарию в pi-shell |
| EvalTool от shell_adapter | PARTIAL/MOVED | `tools/eval.rs:19-25` primary EvalKernelPort; legacy fallback сохранён |
| edit_core is_read_metadata_line | MOVED/CLOSED | `prefixes.rs` нет; `parser.rs:1127-1132`, `mod.rs:175-216` |
| edit_core numbers_count_up_by_one | CLOSED | `hashline/mod.rs:157-172,194` |
| edit_core PUT>0 тест | CLOSED | `hashline/mod.rs:1471-1484` |
| edit_core SEEN_LINE_REVEAL_ROW_CAP=80 | CLOSED | `hashline/mod.rs:219-221` |
| edit_core adjust_indentation | CLOSED | `text.rs:598-632`, тест `:784` |
| edit_core fuzzy стратегии | MOVED/CLOSED | `fuzzy.rs` нет; `replace.rs:55,356,403`, `text.rs:267,796` |

## Android Lifecycle / RAM

`AgentService.kt`: PARTIAL_WAKE_LOCK NOT FOUND; отдельного notify() нет
(foreground + Stop `:130-175`); RemoteInput NOT FOUND. `RouterConfigs.kt:26-76`
CLOSED. `adb devices` — пусто: NO_DEVICE (проверено лично; dumpsys не снимался,
device E2E не доказан).

## Координация / пороги

G5=512 KiB ✓ (`bridge.rs:368`), batch 512 KiB, single-event 384 KiB; G3=1250 мс ✓
(`RouterService.kt:141`). ToolWarnings Чаты 1 едут в тех же parcel-капах —
oversize = overflow drop + resync. OutputSink Чаты 3: капы `port.rs:76-77`
(32/16 MiB), `output.rs:17` 8000-char; дрейфа констант не найдено.
