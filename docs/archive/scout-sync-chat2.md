---
title: "Scout report (verbatim): Sync Chat 2 code audit at HEAD cf13a46c"
kind: archive
status: superseded
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "verbatim scout evidence; stale sync snapshot, open tails carried into the unified plan"
date: 2026-12-29
updated: 2026-12-29
domain: cross-platform
---

# Scout report — Sync Chat 2 (verbatim, agent ScoutSyncChat2)

Source: read-only scout output, 2026-12-29, HEAD cf13a46c. Distilled brief:
`docs/status/sync-brief-chat2-code-2026-12-29.md`. Parent verified after:
`adb devices` empty personally; minimizer in `aragent-android/Cargo.toml:22`
personally.

## Full scout output

HEAD observed: `cf13a46c` (origin `f3858ee2` +2 local: 74bfe9d2 slash/@
autocomplete, cf13a46c stale-guard fix). Frozen zones are LEGACY — excluded
below except where noted.

### §1 Waves 0–3 open items (per-item verdict)

W0-G1 CLOSED — `crates/aragent-android/src/eval_kernel/kernel.rs:40` 8 MiB
frame cap; oversize drained+dropped `:727-767`, explicit drop note `:392`;
`runners/runner.py:78-104` blob elision >1 MiB → `blob:elided`.

W0-G2 CLOSED — `crates/aragent-android/src/eval_kernel/port.rs:76-77`
MAX_DISPLAY_OUTPUTS=32 / MAX_DISPLAY_BYTES=16 MiB; rejects set truncated.

W0-G3 CLOSED — `RouterService.kt:71-110` stop posted to handler thread,
CountDownLatch 1250 ms (`:141` STOP_LATCH_TIMEOUT_MS) ≤1.5 s, then
quitSafely — no RouterJni.stop on Main.

W1-G4 CLOSED — `bridge.rs:359-364,427-433` RawValue envelope, no JNI
re-escape; single parse on Kotlin side (`AndroidAgentRuntime.kt:58-65`);
VM poll consumes directly (`AgentChatViewModel.kt:3049`, parseEventBatch
once).

W1-G5 CLOSED — `bridge.rs:368` REQUEST_RESPONSE_CAP_BYTES=512 KiB; oversized
request() reply → structured TooLarge `:371-379` (id preserved). Kotlin
catches TransactionTooLargeException (`AndroidAgentRuntime.kt:330-342`).
Note: caps in play — batch 512 KiB (`MAX_EVENT_BATCH_PARCEL_BYTES`),
single-event 384 KiB admission (`MAX_EVENT_PARCEL_BYTES`).

W2-A9 PARTIAL — ranked path bounded heap O(limit):
`pi-walker/src/lib.rs:1089-1152` collect_ranked_streaming BinaryHeap,
`:1182-1186` worst-on-top; BUT plain `collect()` at `:777-790` still
materialises the full walk. limit==0 fix CLOSED:
`crates/aragent-engine/src/file_search.rs:349-352` clears before is_file().

pi-vcs read_only PARTIAL — `--no-optional-locks` flag (`git/cli.rs:80`,
applied `:100-107` when read_only) plus `GIT_OPTIONAL_LOCKS=0` env for ALL
runs (`:136,257`), so read paths are covered even where flag unset.
run_sync hardcodes read_only=true (`git/read.rs:942-966`, `mutate.rs:1946`).
Async `run()` callers still pass read_only=false — CLI paths are covered by
env inheritance, not the flag. `patch.rs`: RunOptions NOT FOUND.

W3-RECALL CLOSED — `memory_store.rs:440,457-459` SELECT+bump in one
Immediate transaction (transaction_with_behavior), not autocommit loop.

W3-ATTACH CLOSED — SSOT in engine: `domain.rs:153`
MAX_ATTACHMENT_BYTES=16 MiB (+NAME_CHARS=255); `SessionResult.limits`
(`protocol.rs:242-259`, set `app_host.rs:350,358,422`); Kotlin const exists
in VM but engine limits override via applyEngineAttachmentLimits
(`AgentChatViewModel.kt:801-850`). No live duplicate drift.

TTSR duplicate names (hooks.rs): OPEN — no dedup found;
`ToolRegistry::new` (`ports.rs:1284-1302`) stores Vec as-is, `by_name`
first-match. Duplicates silently first-wins.

0%-modules PARTIAL — tests exist: `edit_core/hashline/budget.rs:48`,
`mismatch.rs:91`, `queue.rs:217`, `:core:router-bridge` RouterIpcTest.kt.
NOT FOUND: inline #[test] in `app_host.rs` / `session_actor.rs`
(integration coverage only).

### §2 PR-L diagnostics blind spots

- NDJSON rotate/tracing: CLOSED-with-edge — `log.rs:1008-1032`, gzip failure
  restores segment; if the rename-to-raw itself fails the segment is lost (`:1021`).
- set_verbose: CLOSED — `DiagLog.kt:121`, UI `AgentDiagnosticsScreen.kt:114,119`,
  wired `log.rs:151-153`.
- clearLogs: CLOSED — `DiagnosticsExporter.kt:81-95` truncates + reopens
  append (`log.rs:966-978`).
- zip export: CLOSED — `DiagnosticsExporter.kt:28-79` (flush → temp zip →
  FileProvider share).
- Settings screen: CLOSED — `AgentDiagnosticsScreen.kt:59-61,204`
  (verbose toggle + clear actions route to exporter).

Nothing found broken-and-unwired on HEAD.

### §3 Post-Wave-2 tails

| # | Item | Verdict | Anchor |
|---|---|---|---|
| 1 | 3 host-path leaks WalkerFileSearch | CLOSED (anchors moved) | `file_search.rs:104-113` sanitize_host_paths; display_rel fallback `:140-151`. User-supplied subpath echoed in NotFound `:126-129` — not a host leak |
| 2 | Argument-dependent Policy::evaluate | MOVED to host | Engine trait `ports.rs:2261`; engine impl ignores args (`policy.rs:128`); Android BashAwarePolicy is arg-aware for bash/eval only (`policy.rs:70-94`); hard Forbidden deny unoverridable `:57-64` |
| 3 | Per-actor Arc<ToolRegistry> | PARTIAL | Field exists `session_actor.rs:112`; instance is static shared singleton `tools/mod.rs:95-96` (shared_registry) |
| 4 | Cancellation into spawn_blocking (AppPrivateWorkspace) | PARTIAL | `*_cancelled` variants + select! (`workspace.rs:565-663`); blocked thread itself not interrupted — abandoned |
| 5 | pi-shell/minimizer feature | OPEN (docs≠fact) | `pi-shell/Cargo.toml:38-44` minimizer opt-in; BUT `aragent-android/Cargo.toml:22` enables `features=["minimizer"]` — shipped .so carries full minimizer impl, contradicting the slim-stub comment |
| 6 | EvalTool decoupling from shell_adapter | PARTIAL/MOVED | `tools/eval.rs:19-25` primary EvalKernelPort; legacy shell fallback preserved |
| 7 | edit_core is_read_metadata_line | MOVED/CLOSED | `prefixes.rs` NOT FOUND; logic in `parser.rs:1127-1132`, `mod.rs:175-216` |
| 8 | edit_core numbers_count_up_by_one | CLOSED | `hashline/mod.rs:157-172,194` |
| 9 | edit_core PUT>0 reject test | CLOSED | `hashline/mod.rs:1471-1484` |
| 10 | edit_core SEEN_LINE_REVEAL_ROW_CAP=80 | CLOSED | `hashline/mod.rs:219-221` (2×40) |
| 11 | edit_core adjust_indentation | CLOSED | `text.rs:598-632` + test `:784` |
| 12 | edit_core fuzzy.rs strategies | MOVED/CLOSED | No fuzzy.rs; rung in `replace.rs:55,356,403`; `text.rs:267,796` |

### §4 Android lifecycle / RAM

- AgentService.kt: PARTIAL_WAKE_LOCK NOT FOUND; no separate
  NotificationManager.notify() — notification is foreground-service only
  with Stop action (`:130-175`); NotificationManager used solely for
  channel create (`:245-249`). Interactive notifications / RemoteInput NOT FOUND.
- RouterConfigs.kt: CLOSED — explicit port, loopback-only (`:26-76`).
- adb: NO_DEVICE (scout had no shell tool to run `adb devices`; parent
  verified empty afterwards — dumpsys meminfo not taken, so device-side
  RAM/wakelock criteria remain unproven).

### §5 Coordination hooks

Sync with Chat1: ToolWarnings details ride the same parcel caps
(384 KiB single-event admission) — oversize warnings become overflow
drops + resync, never Binder loss. OutputSink (Chat3): display caps
`port.rs:76-77` (32 / 16 MiB), eval display text cap 8000
(`eval_kernel/output.rs:17`). Threshold sync verified: G5 = 512 KiB
(`bridge.rs:368`), G3 latch = 1250 ms (`RouterService.kt:141`) — both
as pinned by the RFC gate.
