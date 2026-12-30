---
title: "Скауты глубокого аудита после ATT-22 целиком (PlanScout, ScoutBase, A, B, C, D)"
kind: status
status: active
date: 2026-12-30
updated: 2026-12-30
domain: cross-platform
---

# Скауты глубокого аудита после ATT-22 — целиком, без сжатия

Read-only выходы шести скаутов глубокого аудита (2026-12-30;
ScoutBase/A/B/C/D — HEAD `0dcfd3f1`, PlanScout — родительский `1c56acf3`),
воспроизведённые дословно (verbatim) из сессионных файлов агентов:
`Att22PlanScout`, `Att22ScoutBase`, `Att22ScoutA`, `Att22ScoutB`,
`Att22ScoutC`, `Att22ScoutD`. Ничего не сокращено и не обрезано;
консолидированный аудит — `deep-audit-att22-2026-12-30.md`.
Тела скаутов обёрнуты в sentinels `BEGIN/END <name>` для машинной
проверки дословности (diff извлечённого тела с оригиналом пуст).


## Att22PlanScout

<!-- BEGIN Att22PlanScout -->
# Supplement 5 (ATT-22) coverage audit — `~/rust-agent`

**HEAD audited:** `1c56acf38fe3530bb409e050c820980a9b9cde0a` (`fix(ui): show jump pill…`, git:// status: clean at audit start, so working tree == HEAD; assumption stated per scope). Plan located at `PLAN.md:593` («Дополнение 5», not “Supplement 5”), slices at `PLAN.md:610-700`. Read-only: no edits, no builds.

## Per-slice table

| Slice | Status | Code anchor | Test anchor | Doc-vs-code discrepancy |
|---|---|---|---|---|
| 1.1 secrets word boundaries | **done** | `crates/aragent-engine/src/secrets.rs:312 is_word_boundary_before`, `:292 prefixed_run(…,11)` for sk/pk/rk/tok, `:257/269/550/568` boundary gates in jwt/webhooks; Kotlin parity `android/…/LogRedactorTest.kt:203` | `secrets.rs:781 token_shapes_require_word_boundary_and_separator`, `:758 plain_identifiers_are_not_redacted` (`workspace_manager`), `:691 bare_suffix_keys…` | none |
| 1.2 CLI/policy/delta/sid/edit-hint | **done** | Promptless compact: `crates/aragent-cli/src/main.rs:125,256-263,566-569`; root-scoped clear: `app_host.rs:1108 active_root_session_id,:1120 clear_allow_always_on_root_open`, `policy.rs:735 clear_allow_always`; `turn_loop.rs:489` exact_fired early-return; sid logs `turn_loop.rs:1581,1660`, `tool_scheduler.rs:180 tool.prepare_failed`; edit hint `tools/edit.rs:22-23 INVALID_FORM_ERROR` | `main.rs:874 compact_never_reads_the_prompt`, `:857/860` allow-always hide/show; `policy.rs:1007 clear_allow_always_forgets_cache…`; `edit.rs:1052 invalid_key_combinations_share_one_line_form_hint` | none found; `tool.result` sid spot-checked via `tools.shared_batch`/`tool.prepare_failed` sites |
| 1.3 scroll machine + FrameMetrics | **done** | `android/agent-app/…/FollowScrollMachine.kt:7,35`, `:17 onGestureUp`, `:55 onScrollStopped` (hysteresis settle); sentinel filter `FrameMetricsMonitor.kt:19-24 isValidFrameDurationNs` (`>0`, `≠Long.MAX_VALUE`, ≤60s), applied `:117` | `FollowScrollMachineTest.kt:24`, `FrameMetricsMonitorTest.kt:8` (+HEAD `1c56acf3` pins) | HEAD commit deviates knowingly: jump-pill uses 24dp band while `USER_INSPECTING`, 160dp elsewhere (`AgentChatScreen.kt` call site) — plan’s flat 160dp wording superseded |
| 1.4 crashes filter / Go RAM / cold models | **done** (impl. relocated) | Crash filter `ProcessDiagnostics.kt:28 SWIPE_UP_CLEAN_MARKER,:319-345 isCrashExit` (status≠0, reason≥13 naming via `exitReasonName:422-442`); Go caps `router-android/patches/cpa/0002-android-runtime.patch:27-28` (`88<<20`, GC 50), env override `:102-115`; cold-models retry is **Kotlin-side**: `RouterSessionController.kt:369 primeModels`, `:542 MODEL_COLD_START_RETRY_DELAYS_MS=[100,250,500]` | `ProcessDiagnosticsTest.kt:25 zeroStatusAndSwipeUpCleanAreNotCrashes`; `RouterSessionControllerTest.kt:265 primeModelsRetriesUntilModelsLand`. No Go test for the patch | Plan says Go-side models wait/retry (`lvl=D/E`); code implements Kotlin prime-before-connect instead — functionally equivalent, wording stale. PSS ≤100MB claim unverifiable from source |
| 2.1 CommonMark code-span precedence | **done** | `android/core/ui/…/RichContent.kt:517` comment + `:528 findInlineCodeSpans`, delimiter search skips spans `:688` | `UiHelpersTest.kt:142` regression `"**3. \`glob\` — \`**/*\`**"` | none |
| 2.2 inline-code pills / header buttons | **done** | `RichContent.kt:958-963 appendInlineCodePill` (variant A `drawBehind`, 0.88em); header action `minHeight` `:1033 CODE_HEADER_ACTION_MIN_SIZE_DP`; no `InlineTextContent` hits | commit `4ddaa130` pin; `UiHelpersTest.kt:98` pill padding | none |
| 3.1 semantic digest / Thought | **done** | `TurnDigest.kt:53 TurnDigest,:102 digestSummaryEntries` (≤2 + `+K`), `:385-391` Failed-only `×N`, `:317` Denied excluded; `ThinkingBlock` `ChatTimelineComponents.kt:794` — collapsed = plain-string topic, `MarkdownText` only in `expandedBody` | `ChatToolCardsTurnDigestTest.kt:267ff` denied-vs-failed pins, `PrototypeLogicTest.kt:274 thinkingTopic…` | none material; commit `6b6878d3` simplified collapsed state to single-line topic (plan intent preserved) |
| 3.2 two-compartment Bash / ScrollableBlockBody | **done** | `BlockContainers.kt:316 ScrollableBlockBody` (fade on `canScrollForward` `:68`, `TailFollowState:512`); input/output slots `ChatToolCards.kt:1670,1732,1828`; no-wrap families `:443-444` (bash/git/eval) | `BlockContainersTest.kt:171,199,245 TailFollowState` | none found |
| 3.3 message actions / footer / divider / ↓ | **done** | `ChatTimelineComponents.kt:246,275 UserMessageActionsRow`; footer gates `:558-577` (≥5 tok, ≥500ms → tok/s), strings `chat_metrics_rate`; divider `TimelineProjector.kt:522,572`, render `AgentChatScreen.kt:1648,2498`; scroll-down FAB in `AgentChatScreen.kt` (threshold per 1.3 note) | `TimelineModelDividerTest.kt:30 modelDividerInsertedOnConsecutiveAssistantModelChange`; `Formatters.kt:86 formatRate` | none |
| 4.1 composer / ModelPicker | **done** (one deviation) | `ChatComposerCore.kt:100 COMPOSER_SEND_BUTTON_ALPHA=0.88f`, `:121 ComposerAction.Stop`, `:460-467` Stop **icon** + steer label; thinking hidden at `reasoning==false`: `ChatModels.kt:153`, `ModelPickerSheet.kt:510` | `ModelPickerLogicTest.kt:43` (`reasoning=false`) | Plan 4.1 literally specifies text pill «■ Остановить»; code uses icon-only Stop (matches Supplement-5 icon directive, contradicts 4.1 literal wording) |
| 4.2 Diagnostics icon / sidebar / i18n / docs | **done** | Stroke icon `AragentIcons.kt:1239-1242 Outlined.Diagnostics`; **zero** `Tune` hits in `android/`; `formatRelativeAge` `Formatters.kt:181` EN/RU | docs cite bucket tests for `formatRelativeAge`; `AppDestinationRestoreTest.kt:25` diagnostics route | P3 `InMemorySessionLog::fork` divergence documented in `plan-execution-state.md` (test-double only) — verified plausible, prod `store.rs:291 fork_sync` checks bounds |
| 5.1 manual compaction UX / FoldedApproval / ApprovalCard | **done** | `CompactionUx.kt:7` banner ≥85%, `:19 canRequestManualCompaction` single-flight, `:32` feedback pair; VM `AgentChatViewModel.kt:1209-1223 session.compact`; scroll-link `AgentChatScreen.kt:879`, `FoldedApprovalRow AgentSheets.kt:286`; actions `AgentSheets.kt:623-655` | `CompactionUxTest.kt:19-31` (84/85 boundary, guards) | Plan says `FlowRow`; code uses two-tier `Row` (comment `:623`) — functionally equivalent, literal wording not met |
| 5.2 3-way rewind + bounded preview | **done** | `domain.rs:137 RewindMode`; cap `protocol.rs:9,16 truncate_rewind_preview` (64KiB); host `app_host.rs:855,898`; Kotlin `ProtocolDtos.kt:534,610`, 3-mode dialog `AgentChatScreen.kt:166-294` | `engine/tests/staging.rs:295,350`, `tools_exec.rs:1113`, `mod.rs:288-308`; `ProtocolDtosTest.kt:71-93` | none |
| 5.3 ContextBreakdown | **done** | `domain.rs:1652 ContextBreakdown{estimated}`, builder `ports/history.rs:149-165`, `session_actor.rs:1215 context_breakdown` reuses latched `tools_tokens` (`turn_loop.rs:905-916 roster_latch`); UI `ContextBreakdownUi.kt:53` slices + meter (`AgentChatScreen.kt:1311`, `AgentSheets.kt:2043`) | `turn_loop_core.rs:489 roster_latch_caches_tools_tokens_and_breakdown_reuses_it`; `ContextBreakdownUiTest.kt:7`; `ProtocolDtosTest.kt:124-147` | none |
| 5.4 read-only All-files sheet (optional) | **missing** | grep `workspace.list\|All files\|WorkspaceList` over `crates;android`: no relevant hits | — | Consistent with “wave 5 not started” text by accident; no code |
| 5.5 P3 point fixes | **partial** | Done sub-item: outline annotation skip `crates/pi-ast/src/outline.rs:59`. Not found: salvage usage incl. compaction/synthetic tokens (only envelope test `tools/task.rs:802`), lazy-store fd (`memory_store.rs` no fd/Lazy hit), artifacts scan (current `restore_inactive_rewind_checkpoint app_host.rs:1014-1041` restores `CheckpointRef` directly, no artifacts list) | `read.rs:2322 outline_decorated_kotlin_declarations_skip_annotations` | Docs list all four as open P3s; code shows 1/4 done |
| 5.6 E.3 rerun + Device Smoke | **missing** (verification) | Only plumbing + gated CI step `.github/workflows/android-apk.yml:215-227` (`if: env.ARAGENT_E3_API_KEY != ''`); no smoke script/results in `scripts/`; metrics plumbing exists (FrameMetrics caps, `ProcessDiagnostics.samplePssKb`) but no recorded 90Hz/PSS/SAF/Binder run | — | `plan-execution-state.md:77` itself: “секретов в репозитории нет”, endpoint quota gate |

## Closed invariants (verified by grep)

| Invariant | Verdict | Anchor |
|---|---|---|
| `ctx <1%` (no misleading 0%) | holds | `ChatStatusBar.kt:61`, strings `chat_status_context_under_one_percent` (EN/RU), `AgentChatScreen.kt:1295` |
| no `[doc]` markers | holds in prod | only test assertions `ToolCardQaTest.kt:64,92,558`, `ToolPresentationTest.kt:2017` |
| no `CheckCircle` in model picker | holds | grep `CheckCircle` over `android/`: **0 matches** |
| `Denied != Failed` | holds | `TurnDigest.kt:317,385-389`; tests `ChatToolCardsTurnDigestTest.kt:267-299` |
| `thought_signature` capture+echo | holds | `domain.rs:176`, `accumulator.rs:346`, `router.rs:1681-1682`; tests `router.rs:2269 wire_message_echoes_gemini_thought_signature`, `sse.rs:238` |
| `soft == hard` at parent cap (scope’s `subagents.rs` = tests file) | holds by construction | `engine.rs:138-150 caps()`: `hard.min(parent_cap).max(soft)` ⇒ equal when parent caps |
| engine portability (no `std::fs` in prod) | holds | only `edit_core/hashline/snapshot.rs:609-619` inside tests |
| icon-only buttons in new UI | **partial** | new composer/chat chrome is icon-only, but `AgentSheets.kt:631-660` ApprovalCard (`OutlinedButton`/`Button`/`TextButton` with text: Deny/Allow/AllowAlways/StopAll) and Ask sheet `:1071+` use text buttons — inherited ATT-21 Wave-3 spec, contradicts the absolute rule in Supplement-5 header and `pr-d-interface-rules.md` |

## Doc-vs-code discrepancies (ranked gaps/risks)

1. **Stale Wave-5 status (both docs wrong at HEAD).** `PLAN.md` Supplement-5 status (~`:603`) and `docs/status/plan-execution-state.md` (“волна 5 (5.1–5.6) — не начата”) claim 5.1–5.6 not started. Reality at `1c56acf3`: 5.1 `4550751c` (+`6a0a9b1f`,`2ec04e57`), 5.2 `bc50949d` (+`de912b21`,`f090f46e`,`98dfa65b`,`e7a19af4`), 5.3 `7c47a6ad` are landed and tested. Commit registry in `plan-execution-state.md` omits all of these.
2. **5.6 verification entirely pending** — no device-smoke evidence in repo (90Hz, ≤3 follow transitions/swipe, PSS :router ≤100MB, SAF, drill-in+AllowAlways on device); E.3 CI step is secret-gated and secrets are absent. This is the release gate, currently unevidenced in-tree.
3. **5.5 P3s**: 3 of 4 sub-items (salvage usage tokens, lazy fd, artifacts scan) have no code anchor; only outline annotation-skip landed. Risk: silently carried as “wave 5 done” once docs are fixed.
4. **5.4 missing** (optional per plan): no `workspace.list` RPC, no All-files sheet.
5. **Icon-only absolutism vs ApprovalCard/Ask text buttons** (`AgentSheets.kt:631-660,1071+`) and 4.1’s literal text Stop pill vs icon-only Stop (`ChatComposerCore.kt:460`) — docs assert a rule the approval surfaces (by ATT-21 design) violate.
6. **1.4 Go RAM patch has no test** and cold-models retry lives Kotlin-side, not Go-side as worded; PSS figure (157.5MB→≤100MB) is a doc claim with no in-repo measurement artifact.
7. Minor wording drift: 5.1 “FlowRow” = two-tier `Row` in code; 1.3 scroll-down threshold is state-dependent at HEAD, not flat 160dp.

**Bottom line:** Waves 1–4 and Wave-5 slices 5.1–5.3 are genuinely implemented with pinning tests at HEAD `1c56acf3`; 5.4 is absent (optional), 5.5 is 1/4, 5.6 is unevidenced — and both status docs incorrectly report all of Wave 5 as not started.
<!-- END Att22PlanScout -->

## Att22ScoutBase

<!-- BEGIN Att22ScoutBase -->
# Section 3 scout: HEAD snapshot + donor availability (`~/rust-agent`)

## 1. HEAD

- HEAD `main` = **`0dcfd3f19ba2078d49b4d4aaf7330b9f0bc21be4`** (2026-12-30, SklUpp) — “fix(chat-ui): gate mod-3 discard on older same-marker opener; drop text-node merge” (`.git/logs/HEAD:-1`; `git://log?limit=40`).
- Working tree **clean** at scout time (`git://status`); not dirty — audit committed HEAD directly, no parallel-edit caveat needed.
- **Local-ahead of `origin/main`: 3 commits, 0 behind** (`git://status`; `git://log/origin/main..HEAD`):
  - `e7a19af4` fix(rewind): clone tracker before actor spawn; per-line hunk limit; AllowAlways clear-after-join
  - `1c56acf3` fix(ui): show jump pill for inspecting settle beyond repin band; pin machine/frame cells
  - `0dcfd3f1` fix(chat-ui): gate mod-3 discard on older same-marker opener; drop text-node merge
- `AGENTS.md` (repo root; `~/AGENTS.md` does **not** exist — checked, not found):
  - Engine portability hard rule: zero Android/JNI/HTTP/SQLite/gix/rmcp/russh/`omp-*` deps, zero `std::fs` in prod under `crates/aragent-engine/src/`, access only via `Workspace`/`SessionLog` ports — `AGENTS.md:10-14`.
  - Token invariant: `total_prompt = input_tokens + cache_read_tokens`; cache writes fold into `input_tokens` at parse; `cache_write_tokens` legacy-journal only — `AGENTS.md:19-22`.
  - Donor rule: port only with MIT attribution in `THIRD-PARTY-NOTICES.txt`; never depend on `omp-*` crates — `AGENTS.md:23-25`.
  - Deferred modules list mirrors PLAN — `AGENTS.md:66-73`.
- `PLAN.md` Supplement 5 (ATT-22): status line says waves 1–4 (1.1–1.4, 2.1–2.2, 3.1–3.3, 4.1–4.2) done, **5.1–5.6 “not started”** — `PLAN.md:613-615`. **Stale vs HEAD:** wave-5 items have since landed locally — 5.1 manual compaction `4550751c`, 5.2 3-way rewind `bc50949d`, 5.3 `ContextBreakdown` `7c47a6ad` (all in last-40 log, `4550751c`/`bc50949d`/`7c47a6ad` predate the 3 local-ahead commits). Wave-5 scope (5.4 All-files sheet, 5.5 P3s, 5.6 verification) at `PLAN.md:704-738` — 5.4–5.6 not evidenced in log.
- Deferred modules table (outside blocks A–E, owner-decision gated): `SettingsCatalog`+`AutoProfile`, `aragent-host`, `aragent-daemon`(UDS), `aragent-mcp`, `aragent-ssh`, `aragent-codegraph`, `Hash-Todo`, PR 4.7b — `PLAN.md:153-166`.
- `THIRD-PARTY-NOTICES.txt` (488KB, generated by `cargo about` + `cargo deny`, policy `about.toml`/`deny.toml`): project MIT (`:9`), vendored **rmcp 3.9.0 Apache-2.0** (`:37`, `crates/vendor/rmcp/LICENSE`), vendored **brush-core 0.5.0 MIT** (`:258`) — `THIRD-PARTY-NOTICES.txt:1-10,36-38,257-259`. Note rmcp vendored on disk but patch commented out pending MCP port (`Cargo.toml:20-23`).

## 2. Prior audits on disk

`docs/status/` (mtimes relative to 2026-12-30; filename dates where given):
- `final-audit-2026-12-30.md` (8h ago), `behavior-ux-architecture-audit-2026-12-29.md`, `qa-eval-architecture-audit-2026-12-29.md`, `reuse-first-donor-audit-2026-12-29.md` (all 18h ago), `pr23-pre-merge-re-audit.md` (2d), plus non-audit status docs (`plan-execution-state.md`, `unified-continuation-plan.md`, `review-registry.md`, `agent-registry.md`, decision briefs, `opencode-settings-analysis.md`, `omp-ts-version-diff-2026-12-27.md`, `router-cpa-update-2026-12-27.md`, `go-router-ram-measurement-a3.md`, `implementation-plan.md`).
- `docs/archive/`: `architecture-audit-2026-12-29-part1/part2.md`, `consolidated-audit-and-research.md`, `cache-tokens-audit-2026-12-28.md`, `ui-scroll-cards-audit-2026-12-28.md`, `audit-wave0-2-linux-env-2026-12-27.md`, `pr-d-mockup-audit-2026-12-28.md`, scout dossiers/packs (`scout-dossier-6..10`, `pack-1..6`, `scout-reuse-*`, `scout-qa-block*`, etc.).
- `~/tmp/`: **no audit files** (`*audit*` glob empty); `~/tmp/research-v3/` holds div1–div5 research docs (9h ago, donor pins at `div2-rust.md:2-3`, `div3-ts.md:6-7`, `div4-policy.md:3`) — these are the freshest donor-audit evidence, postdating `final-audit-2026-12-30.md`.

## 3. Donor availability

| Donor | Local path | Exists / git | SHA (from `.git/logs/HEAD`) | License (verified) | Notes |
|---|---|---|---|---|---|
| can1357/oh-my-pi (omp2, Rust) | `~/tmp/omp2-src` | Yes, branch `omp2`, remote can1357/oh-my-pi (`…/.git/config`) | `2f92f3b5aa2035d21c9f016f9ff6350795e5685a` | MIT, Stencil Labs 2026 (`LICENSE:1-3`) | Clone-log single entry |
| blyzer/oh-my-pi fork (omp2) | `~/tmp/omp2-blyzer` | Yes, branch `omp2`, remote blyzer/oh-my-pi | `c2ebfb06edba75fdf42a744e1c8f903519789072` | MIT (M. Zechner / C. Bölük / Stencil) (`LICENSE:1-5`) | Fork of omp2-src; larger tree per `docs/status/reuse-first-donor-audit-2026-12-29.md:25-26` |
| can1357/oh-my-pi (TS, main) | `~/omp-ts-latest` | Yes, **shallow**, branch `main` | `a5437f9f4403f4ea4347352bea1a2b22e7a82cd5` | MIT (same three holders) (`LICENSE:1-5`) | `.git/shallow` present |
| anomalyco/opencode | `~/tmp/research-v3/repos/opencode` | Git only — **no working tree** (only `.git/`) | `418c99bd82be067ebaec3d25342bebd88345e23c` (remote recorded as `sst/opencode`, pre-rename) | Not on disk; MIT per `research-v3/div3-ts.md:7` | Shallow clone 9h ago |
| google-gemini/gemini-cli | `~/tmp/research-v3/repos/gemini-cli` | Git only, no checkout | `d27a9316881a8e3d9d63bdfc8576422b0cd0a9d1` | Not on disk; Apache-2.0 per `div3-ts.md:7` | |
| Aider-AI/aider | `~/tmp/research-v3/repos/aider` | Git only, no checkout | `5dc9490bb35f9729ef2c95d00a19ccd30c26339c` | Not on disk; Apache-2.0, holder unresolved per `div3-ts.md:7` | ⚠ attribution holder gap |
| cline/cline | `~/tmp/research-v3/repos/cline` | Git only, no checkout | `9989d14323e87ca176c90916100e9437751b9129` | Not on disk; Apache-2.0 per `div3-ts.md:7` | |
| continuedev/continue | `~/tmp/research-v3/repos/continue` | Git only, no checkout | `5522c6f44ca0ac3528b37244818fbfa39b5af470` | Not on disk; Apache-2.0 per `div3-ts.md:7` | |
| RooCodeInc/Roo-Code | `~/tmp/research-v3/repos/Roo-Code` | Git only, no checkout | `b867ec9145750d0ae1ff7f02d35406e9bf2a0b16` | Not on disk; Apache-2.0 per `div3-ts.md:7` | |
| plandex (extra, not in brief list) | `~/tmp/research-v3/repos/plandex` | Git only, no checkout | `e2d772072efadbe41d2946d97d79be55532dbab5` | Not on disk; MIT per `div3-ts.md:7` | SHA “not pinned this round” per `div3-ts.md:6` |
| openai/codex | — | **No local clone** (glob found only `~/.codex/` config dir, not a repo) | Pin only: `cfbdbdcc4a6308425c91e70d30fca332f1bdd530` (GitHub API, `research-v3/div2-rust.md:2`, `div4-policy.md:3`) | Apache-2.0 ©2025 OpenAI per `div2-rust.md:3` | **Gap**: no local source; codex-derived patterns already in-tree per PLAN (edit identity-split, `PLAN.md:448`) |
| aaif-goose/goose | — | **No local clone** | Pin only: `250d77def390b48065d22aa8841e1404361b69d8` (`div2-rust.md:2`) | Apache-2.0 ©2024 Block per `div2-rust.md:3` | **Gap** |
| brush (reubeno/brush) | in-tree `crates/vendor/brush-core` | Vendored, locally patched | Upstream pin `2e017b03…` per `div4-policy.md:3` (not a git checkout) | MIT ©2024 reuben olinsky, verified (`crates/vendor/brush-core/LICENSE:1-7`); notices `:258` | Wired via `[patch.crates-io]` (`Cargo.toml:18-19`); dual-version 0.3/0.4 issue flagged `docs/status/final-audit-2026-12-30.md:25` |

All research-v3 clones are shallow with empty working trees — license files are **not locally verifiable**; license cells above for those rows rest on `research-v3/div*.md` secondary evidence, marked as such. Apache-2.0 donors are within the brief’s allowlist (MIT/Apache/BSD/ISC/Unlicense); no GPL/MPL donor is proposed for porting (zed GPL explicitly pattern-only, `div2-rust.md:8`).

## 4. Workspace / health map

Workspace members (`Cargo.toml:4-14`, defaults engine+android `Cargo.toml:17`; legacy `aragent`/`aragent-jni`/`pi-agent` etc. removed, snapshot at tag `archive/pre-legacy-cleanup`, `Cargo.toml:15-19`; on-disk `crates/aragent/` holds only `.graphtrail/` residue, no `Cargo.toml`):

- `crates/aragent-engine` — portable core (ports-only IO, token/spill/compaction logic); invariants at `AGENTS.md:10-22`.
- `crates/aragent-android` — JNI host/cdylib `libaragent.so` (`aragent_android`, `Cargo.toml:11` in crate; profile `Cargo.toml:63-73`), Android policy rails.
- `crates/aragent-cli` — minimal CLI over `AppHost` (`PLAN.md:141`); `--json/--continue` work item `PLAN.md:547-549`.
- `crates/pi-ast` — AST/outline (`outline_code`, MIT, `crates/pi-ast/Cargo.toml:5`).
- `crates/pi-builtins` — brush in-process builtins/coreutils (MIT, `crates/pi-builtins/Cargo.toml:17,21`).
- `crates/pi-shell` — embedded brush shell + `BashAwarePolicy` approval rules (MIT, `crates/pi-shell/Cargo.toml:5`).
- `crates/pi-sys` — syscalls/low-level plumbing (MIT, `crates/pi-sys/Cargo.toml:5`).
- `crates/pi-vcs` — VCS/git port backing rewind preview (MIT, `crates/pi-vcs/Cargo.toml:5`).
- `crates/pi-walker` — workspace walker/FileSearch (MIT, `crates/pi-walker/Cargo.toml:5`; cf. `PLAN.md:725`).
- `crates/vendor/brush-core` — vendored+patched brush-core 0.5.0 (MIT, `Cargo.toml:15-36` in crate).

Android modules (`android/settings.gradle.kts:22-30`): `:agent-app`, `:core:ui`, `:core:chat-ui`, `:core:router-ui`, `:core:json`, `:core:diagnostics`, `:core:router-bridge` (+ opt-in `:benchmark`). Also in-tree: `router-android/` (Go router + OpenCode plugin embed), `packages/coding-agent/` (legacy).

**Recent landing zones (last 40 commits, all 2026-12-30):** chat-ui/markdown dominant (OpenCode composer, message actions, Bash card, CommonMark mod-3 fixes — most of `git://log?limit=40`); rewind wave (3-way rewind + preview bounding, ~6 commits); compaction/context (`4550751c`, `7c47a6ad`); diagnostics + secrets/policy hardening (brush unify pending per `final-audit-2026-12-30.md:25,92`); scroll follow-state; CI parallelization (`42334c1b`). Engine-core churn is mostly rewind/compaction-adjacent — no new subsystems beyond deferred list.

**Gaps flagged:** codex + goose have no local clone (API pins only); research-v3 donors have no working-tree checkout (license unverifiable locally, aider holder unresolved); PLAN Supplement-5 status line lags HEAD by the wave-5 commits.
<!-- END Att22ScoutBase -->

## Att22ScoutA

<!-- BEGIN Att22ScoutA -->
# Section 3 / Direction A — base fix + donor availability (`~/rust-agent`, read-only)

**Assumption:** audited committed HEAD as observed; working tree reported **clean** at audit time (`git://`: clean), despite brief's parallel-parent warning. No builds/tests run.

## Base snapshot

- HEAD: `0dcfd3f1` (2026-12-30) `fix(chat-ui): gate mod-3 discard on older same-marker opener; drop text-node merge`
- Ahead of `origin/main` (`git://log/origin/main..HEAD`):
  - `0dcfd3f1` fix(chat-ui) mod-3 discard gate
  - `1c56acf3` fix(ui) jump pill / pin machine-frame cells
  - `e7a19af4` fix(rewind) clone tracker before actor spawn; per-line hunk limit; AllowAlways clear-after-join
- Landing zones, last 40: chat-UI/markdown rendering (dominant), rewind 3-way + compaction UX, context breakdown estimate, composer/model-picker, diagnostics/secrets/policy hardening, CI parallel jobs.
- `PLAN.md`: Blocks A–E + Supplements 1–4 landed; Supplement 5 (ATT-22) waves 1–3 + 4.1–4.2 done, wave 5 (5.1–5.6) not started (`PLAN.md:480-483,593+`). Deferred modules table `PLAN.md:153-168` (SettingsCatalog/AutoProfile, host, daemon UDS, mcp, ssh, codegraph, Hash-Todo, PR 4.7b) — unchanged, owner-gated.
- `THIRD-PARTY-NOTICES.txt:1-40`: MIT project license; vendored rmcp 3.9.0 Apache-2.0 declared separately. Donor attribution discipline per `AGENTS.md:28-30` (MIT attribution, no `omp-*` deps).

## Prior audits found

- `docs/status/final-audit-2026-12-30.md` — snapshot at `cd3cf477` (stale vs HEAD; many items since landed via ATT-21/22, verified below where relevant)
- `docs/status/plan-execution-state.md` (active; inherited P3-risk list used as hypothesis source below)
- `docs/status/{behavior-ux-architecture,qa-eval-architecture,reuse-first-donor}-audit-2026-12-29.md`, `omp-ts-version-diff-2026-12-27.md`, `router-cpa-update-2026-12-27.md`, `go-router-ram-measurement-a3.md`
- `docs/archive/`: ~40 scout/audit files dated 2026-12-27…29 (architecture-audit parts 1–2, cache-tokens, scout-dossier-6/7/8, pack-1…6, etc.)
- `~/tmp/research-v3/div{1..5}-*.md` (9h old at audit)

## Donor availability

| Path | Exists | SHA | License | Notes |
|---|---|---|---|---|
| `~/tmp/omp2-src` (can1357/oh-my-pi, branch `omp2`, shallow) | yes, working tree | `2f92f3b5aa2035d21c9f016f9ff6350795e5685a` | MIT (`LICENSE:1`) | Primary Rust donor; used for empty/repetition/agent-loop comparisons |
| `~/tmp/omp2-blyzer` (blyzer/oh-my-pi fork) | yes, working tree | `c2ebfb06edba75fdf42a744e1c8f903519789072` | `LICENSE` present (1.1 KB) | Fork of same upstream; not deep-compared this pass |
| `~/omp-ts-latest` (can1357/oh-my-pi TS+Rust) | yes, working tree | `a5437f9f4403f4ea4347352bea1a2b22e7a82cd5` | `LICENSE` present (1.1 KB) | TS donor (`packages/coding-agent`) |
| `~/tmp/research-v3/repos/opencode` (sst/opencode) | `.git` only, **no working tree** | `418c99bd82be067ebaec3d25342bebd88345e23c` | unverifiable (no checkout) | **Gap: donor-unavailable** |
| `~/tmp/research-v3/repos/cline` | `.git` only | `9989d14323e87ca176c90916100e9437751b9129` | unverifiable | **Gap** |
| `~/tmp/research-v3/repos/aider` | `.git` only | `5dc9490bb35f9729ef2c95d00a19ccd30c26339c` | unverifiable | **Gap** |
| `~/tmp/research-v3/repos/gemini-cli` | `.git` only | `d27a9316881a8e3d9d63bdfc8576422b0cd0a9d1` | unverifiable | **Gap** |
| `~/tmp/research-v3/repos/{continue,Roo-Code}` | `.git` only | not recorded | unverifiable | **Gap** |
| `openai/codex`, `aaif-goose/goose` | no clone found under `~/tmp` | — | — | **Gap** |
| `brush` (upstream) | no standalone clone; vendored in-tree | `crates/vendor/brush-core` v0.5.0 | MIT (`crates/vendor/brush-core/Cargo.toml:27`) | Unified via workspace patch (`Cargo.toml:29`) |

No clones performed (per brief). GPL/MPL donors (Zed/nucleo/CodeSide) remain idea-only per `PLAN.md` Supplement 4 header.

## Workspace module map

- `crates/aragent-engine` — portable core: turn loop, context bands, compaction, tools, policy, secrets (`Cargo.toml:3`)
- `crates/aragent-android` — Android host adapters: router/SSE, shell/JNI bridge, store/journal, policy wrapper, eval kernel, web_fetch/search (`Cargo.toml:4`)
- `crates/aragent-cli` — Termux CLI over `AppHost` (`Cargo.toml:5`)
- `crates/pi-shell` — brush-based shell + AST policy (`Cargo.toml:8`)
- `crates/pi-builtins` — coreutils/fd-style builtins (`Cargo.toml:7`)
- `crates/pi-ast` — tree-sitter outline/map/summary (`Cargo.toml:6`)
- `crates/pi-sys`, `crates/pi-vcs`, `crates/pi-walker` — syscalls, git, filesystem walk (`Cargo.toml:9-11`)
- `crates/vendor/brush-core` — vendored brush 0.5.0 (`Cargo.toml:12,29`)
- `android/{core,agent-app,benchmark}` — Kotlin app, `router-android/` Go router embed

## Confirmed defects / divergences

### D1. Parent `max_steps` hard-fails with no wrap-up request — **Take Now**
- Rust: `crates/aragent-engine/src/turn_loop.rs:785-791` — `steps >= max_steps` → immediate `finish_failed_pending("max_steps")`. Only subagent sessions get an ephemeral wrap-up reminder (`turn_loop.rs:823-842`, and only when `step > threshold`).
- Donor: `~/tmp/omp2-src/crates/agent/src/loop.rs:235-262` — `RunControl::permits_request` grants **one wrap-up request** at `started == maximum` carrying a durable notice (`request_budget_notice=true` by default).
- Effect: parent turns hitting 50 (Android) / 100 (CLI) steps die abruptly with no final summary/salvage text.
- Risks: KV-cache — negligible if implemented like the subagent reminder (ephemeral tail message on the copied request, never journaled/prefix-mutating, cf. `turn_loop.rs:817-822`). RAM nil. Regression: one extra billed request per maxed turn.
- Verdict: **Take Now** (small, donor-aligned).

### D2. Eval literal-wrap evades the Prompt tier — **Fix Now**
- Rust: `crates/aragent-android/src/policy.rs:1368-1378` — `eval`/`exec`/`compile` prompt **only when** `single_str_first_arg(...).is_none()` (dynamic arg). A literal `eval("__import__('os').system('id')")` does not prompt, and string interiors are never scanned (`policy.rs:468-478` documented tokenizer limits: f-string fields unscanned, `getattr(os,"system")` indirection not reconstructed). Direct `os.system(...)` call does prompt (`policy.rs:1310-1311`).
- Donor: no comparable eval-AST policy found in `~/omp-ts-latest/packages/coding-agent/src` (TS eval is a cell tool, different surface) — **donor gap**; defect rests on rust-agent's own stated intent (`policy.rs:1300-1302`, Prompt as floor above YOLO).
- Effect: destructive payloads wrapped in a literal `eval("…")` bypass the destructive-pattern Prompt tier under an Allow/YOLO matrix.
- Risks: KV/RAM nil. Regression/UX: prompting on every `eval`/`exec` callee adds approval friction — but that is the documented tier intent.
- Verdict: **Fix Now** (prompt on any such callee, or recursively scan literal contents).

### D3. Edit mode error surfaces only after approval — **Take Now**
- Rust: prepare path `crates/aragent-engine/src/tools/edit.rs:204-212` (`parse_form` = shape/size only, no mode check) → scheduler `crates/aragent-engine/src/tool_scheduler.rs:175` prepare → `:192` policy → `:280` approval request → `:332` run → mode check at `edit.rs:470-476`.
- Effect: an Ask prompt is spent on a call deterministicallyguaranteed to fail the mode check. Frequency is low (roster schema strips `input` outside Hashline mode, `turn_loop.rs:46-69`), hence P3. Already tracked: `docs/status/plan-execution-state.md` inherited risks ("Stage 2.4: ошибка режима edit может всплыть после approval под Ask").
- Risks: KV/RAM nil. Fix requires threading `edit_settings.mode` into prepare/scheduler (prepare signature lacks it today).
- Verdict: **Take Now** (small plumbing).

### D4. `:outline` annotation skip breaks on multi-line attributes — **Fix Now**
- Rust: `crates/pi-ast/src/outline.rs:59-67` — skip loop advances only while lines start with `@`/`#[`. A multi-line Rust attribute (`#[derive(\n…\n)]`) stops mid-attribute: signature/range taken from the wrong line, or the declaration dropped if the skip runs to EOF (`signature_at` returns `None`).
- Donor: no donor line verified this pass (pi-ast is itself the port surface) — internal-logic defect, confirmed by reading.
- Effect: `read :outline` returns wrong signatures/ranges for decorated Rust declarations. Already tracked as P3 in `docs/status/plan-execution-state.md`.
- Risks: nil KV/RAM (read-side only).
- Verdict: **Fix Now** (bracket-aware skip + regression test).

## Hypotheses (not confirmed)

### H1. Subagent `thinking_level` never inherited — **Measure First**
- `crates/aragent-engine/src/app_host.rs:1816` hardcodes `thinking_level: None`; `SubagentRequest` (`crates/aragent-engine/src/tools/task.rs:124-141`) carries `parent_model`/`parent_max_steps` but no thinking, and `ToolContext` (`crates/aragent-engine/src/ports.rs:928,972`) has no thinking field to inherit from. Model inheritance itself works (`app_host.rs:1759-1767`, explorer → fast_model → parent model).
- Donor check: grep for thinking inheritance in `~/tmp/omp2-src/crates/agent/src` returned no matches — **donor-unavailable/unverified**, so intent is unclear (may be deliberate cost-saving for fast-role children).
- Effect if unintended: children silently run provider-default thinking regardless of the parent's UI setting (cost/quality/RAM surprise).
- Verdict: **Measure First** (confirm product intent before threading through `ToolContext` → `TaskArgs` → spawn).

### H2. Subagent salvage usage may miss compaction/synthetic tokens — **Measure First**
- Bridge accounting: `crates/aragent-engine/src/app_host.rs:1640-1665` (usage from `AssistantMessage` events, prefers `TurnFinished` summary), incomplete path `app_host.rs:1704-1725` uses `state.usage` only. Whether child compaction summarizer usage (journaled as synthetic rows in the child) reaches the bridge sink on the kill-mid-turn path was not verified.
- Tracked as inherited P3 in `docs/status/plan-execution-state.md` ("Неполный salvage-путь: usage без compaction/synthetic токенов").
- Effect if real: parent turn rollup undercounts child spend after compaction + cancel/kill.
- Verdict: **Measure First** (ScriptedModel test: child compacts, then cancel; assert parent usage).

### H3. Empty-stop counter not reset by steer absorption — **Take Now (tiny)**
- `crates/aragent-engine/src/turn_loop.rs:1361-1382`: after the 3rd empty stop, a queued steer returns `Continue` without resetting `empty_stops`; the next empty response is terminal instead of a fresh 3-strike budget. (For stops 1–2 the early `Continue` is behaviourally equivalent because loop-top `turn_step_boundary` absorbs steers/cancel — `turn_loop.rs:801-804`.)
- Donor classification itself matches (see clean zone below); counter-reset semantics are rust-specific and unverified against donor.
- Effect: rare (steer landing exactly after strike 3 + one more empty provider reply).
- Verdict: **Take Now** (one-line reset + harness test) — or **Skip** if owner prefers strict strike counting.

## Checked clean (no divergence found)

- **Engine portability invariant:** grep for `std::fs|reqwest|rusqlite|gix|omp-` in `crates/aragent-engine/src` hits only `edit_core/hashline/snapshot.rs:609-619` (test code) — prod clean, per `AGENTS.md:15-19`.
- **Token invariant:** `total_prompt = input + cache_read`; cache-write folds into input at fold time and is never emitted live (`crates/aragent-engine/src/ports/folds.rs:29-35`, `domain.rs:1346`); pinned by `crates/aragent-engine/src/engine/tests/turn_loop_core.rs:441-443`.
- **Retry pre/post first delta:** retry vetoed after any emitted delta, narrow retryable set, capped backoff (`turn_loop.rs:87-89,1149-1173`).
- **ContextOverflow HTTP + SSE + reactive:** classifier in both hops (`crates/aragent-android/src/router.rs:794-845`, `router/sse/framing.rs:201-202,554-555`); one-shot reactive compaction on uncommitted step (`session_actor.rs:1824-1827`); summarizer halve-retry (`compaction.rs:612-630`). (Final-audit `cd3cf477` "lost" finding is resolved.)
- **Empty-stop classification:** precedence matches donor `~/tmp/omp2-src/crates/ai/src/recovery/empty.rs:124-135` incl. non-whitespace thinking test (`empty.rs:195-197` vs `turn_loop.rs:138-152`); 3-strike terminal with kind/reason tags (`turn_loop.rs:1361-1408`).
- **Length-truncated tool calls:** batch skipped, guidance journaled, never executed (`turn_loop.rs:1488-1510`).
- **Steer mid-batch + queue:** not-yet-started calls skipped with journaled guidance, running call never aborted (`turn_loop.rs:1533-1552`); queue semantics in `queue.rs:26-97`.
- **LoopGuard / CrossTurn / exact-cycle:** capped ≤2 injections, TTSR outranks, user-cancel outranks (`turn_loop.rs:91-93,489,1030-1070`); donor hooks at `omp2-src/crates/ai/src/recovery/repetition.rs:216-227,333+`.
- **KV bands:** Frozen/Stable latched with hashes, Dynamic refreshed only at compaction/rewind boundary, Volatile is tail-only (`context_build.rs:48-72`); date/cwd reminder pinned to session `created_at` to avoid midnight KV break (`context_build.rs:129-140`). No mid-history/system mutation found outside compaction boundaries — any future system-prompt edit idea must be treated as KV-reset-risk.
- **ModelInfo / compaction threshold:** `input_limit` split present (`domain.rs:1474`); usable cap = limit − min(20k, max_output), percent-or-usable trigger (`compaction.rs:310-337,437-448`).
- **Fold parity architecture:** single `apply_history_event` (`ports/history.rs:200`) backs both `fold_open_session` (`ports/folds.rs:121,157`) and the live actor; synthetic rows excluded from history but folded for usage (`history.rs:232-244`, `folds.rs:190-196`); compaction cut semantics documented + implemented (`history.rs:250-290`). Live-vs-replay parity for rewind/`files_only` relies on journal-untouched files-only path (`app_host.rs:851-887`) — no divergence spotted in this pass, not exhaustively proven.
- **Tools:** read selectors/`:outline`/literal probe/VFS schemes (`tools/read.rs:65-71,343-344`); syntax_check delta-only warn (`syntax_check.rs:80-94`); `ast_edit`+`StagingStore` generation-guarded resolve/reject (`tools/ast_edit.rs:65-170,432-463`); output spill/budgets (`output_sink.rs:108-210`); todo phases restored from journal (`ports/history.rs:313+`).
- **Subagents:** role subsets fail-closed (`tools/task.rs:44-96`), depth cap via registry exclusion (`task.rs:88-96`), semaphore Reject/Queue with nested-never-queue deadlock guard (`task.rs:181-248,325-333`), soft/hard caps + ephemeral reminder (`app_host.rs:1796-1804`), journal isolation via persisted child sessions + `parent_session_id` (`domain.rs:537`, drill-in `app_host.rs:433-519`), progress bridge (`app_host.rs:1628-1645`).
- **Security:** protected paths + hashline `MV` dest subjects (`policy.rs:235-319,391-410,524` both crates' rails per `AGENTS.md:31-40`); pi-shell AST policy with 64 KiB fail-closed cap (`crates/pi-shell/src/policy.rs:53,369-392`) — final-audit remainder landed; `web_fetch` SSRF post-DNS pinning, manual redirects (`crates/aragent-android/src/web_fetch.rs:7-11,64-71`); unified `redact_secrets` across router errors/log/memory/export (`secrets.rs:94`, `router.rs:995,1037`, `log.rs:213`, `memory_store.rs:1029`, `tools/session_search.rs:130,245`) with journal kept verbatim by design.

**Unverified zones (donor-unavailable, not declared clean):** `opencode`/`cline`/`aider`/`gemini-cli`/`continue`/`Roo-Code`/`codex`/`goose` comparisons (empty `.git`-only clones); TS-donor equivalents for eval policy and subagent thinking inheritance.
<!-- END Att22ScoutA -->

## Att22ScoutB

<!-- BEGIN Att22ScoutB -->
# Direction B audit — Android Compose UI/UX + CLI UX (read-only)

Base: `HEAD 0dcfd3f1` (2026-12-30), clean tree, `main` 3 ahead of `origin/main` (`git://status`). Recent landing zones (last 40): rewind 3-way + preview bounds, context-breakdown/compaction UX, OpenCode-style composer + message actions, scroll/follow-machine pinning, approval queue polish.

## Donor availability

| Donor | Path | SHA / branch | License | Notes |
|---|---|---|---|---|
| can1357/oh-my-pi (Rust) | `~/tmp/omp2-src` | `2f92f3b5` / `omp2` | MIT (`LICENSE:1`) | Full checkout |
| blyzer/oh-my-pi | `~/tmp/omp2-blyzer` | `c2ebfb06` / `omp2` | MIT | Full checkout |
| can1357/oh-my-pi (TS/TUI) | `~/omp-ts-latest` | `a5437f9f` / `main` | MIT | Full checkout; session-stats donor verified at `packages/coding-agent/src/session/session-stats.ts:209-216,242-258` |
| sst/opencode | `~/tmp/research-v3/repos/opencode` | `418c99bd` / `dev` | not materialized | `blob:none` partial clone, worktree empty (`.git` only) — no UI facts usable |
| continuedev/continue | `~/tmp/research-v3/repos/continue` | `5522c6f4` / `main` | not materialized | partial clone, same gap |
| Aider-AI/aider | `~/tmp/research-v3/repos/aider` | `5dc9490b` / `main` | not materialized | partial clone, same gap |
| cline/cline | `~/tmp/research-v3/repos/cline` | `9989d143` / `main` | not materialized | partial clone, same gap |
| google-gemini/gemini-cli | `~/tmp/research-v3/repos/gemini-cli` | `d27a9316` / `main` | not materialized | partial clone, same gap |
| RooCodeInc/Roo-Code | `~/tmp/research-v3/repos/Roo-Code` | `b867ec91` / `main` | not materialized | partial clone, same gap |
| plandex-ai/plandex | `~/tmp/research-v3/repos/plandex` | `main` (ref not resolved) | not materialized | partial clone, same gap |
| openai/codex, aaif-goose/goose, brush (standalone) | — | — | — | No local clone found under `~/tmp` or `~/` — **gap, no donor UI facts asserted** |

Workspace: `Cargo.toml:2-17` — engine, android host, cli, pi-ast/builtins/shell/sys/vcs/walker, vendor brush-core; Android: `agent-app`, `core/chat-ui`, `core/ui`, `core/{json,diagnostics,router-ui,router-bridge}`, benchmark.

## (a) Real UX bugs / live-vs-reopen divergences

1. **Disconnect leaves running tools spinning forever. Verdict: Fix Now.**
   `handleDisconnected` (`AgentChatViewModel.kt:3010-3050`) calls `finishStreaming`, which only clears `streaming` on *messages* (`ChatStateReducer.kt:34-41`). Running `ToolRun` rows stay `running=true` until a resync replaces the timeline. On reopen the same rows become cancelled placeholders (`TimelineProjector.kt:385-415`, `errorCode="Cancelled"`). Effect: permanent running pill in the disconnected/offline view; live≠reopen. Fix: settle running tools in `finishStreaming` path (running=false, Cancelled).

2. **Approval "dismiss" X actually denies the queue head. Verdict: Fix Now.**
   The X `IconButton` (`AgentSheets.kt:482-490`) calls `dismissApproval()` = `respondApproval(DENY)` for the head only (`AskCoordinator.kt:200-210` comment: "Dismiss = deny the queue head only"). Collapse already exists separately via swipe-to-minimize (`AgentSheets.kt:223-245,458`). Effect: user tapping ✕ expecting minimize silently denies a possibly destructive-gated tool and advances the queue.

3. **Concurrent `ask` requests overwrite each other — no queue. Verdict: Fix Now.**
   Approvals enqueue in receipt order (`AskCoordinator.kt:60-70`), but `onAskRequested` replaces `state.ask` wholesale (`AskCoordinator.kt:140-170`). A second ask (e.g. parallel subagents) destroys the first card; its engine gate waits until its tool-result invalidates. Fix: mirror the approval queue.

4. **Cancelled/interrupted tools render as Failed (taxonomy conflation). Verdict: Fix Now.**
   Only Denied has its own kind; benign skips (cancelled/aborted/interrupted, `ChatModels.kt:254-256`) fall through `toolStatusKind` to `Failed` (`ChatToolCards.kt:322-340`), while the digest explicitly excludes them from failure counts (`TurnDigest.kt:246-257,319-323`). Reopen unfinished snapshot tools are exactly this shape (`errorCode=Cancelled`). Effect: red failed header, but digest/footer don't count it — contradictory signals. Fix: add a Cancelled kind.

5. **Live cancelled-ask card lingers; reopen shows none. Verdict: Measure First.**
   Live `TurnFinished(Cancelled)` keeps `ask.copy(cancelled=true)` (VM turn-finished branch, `AgentChatViewModel.kt:3660-3760`); on reopen there is no pending ask and the ask tool body renders empty (`AskPresentation.kt:122-124`). Transient divergence until next session/ask.

6. **Live SessionStats counters are estimates that only self-heal on snapshot. Verdict: Measure First.**
   Live `turn.started` increments `turns` (`AgentChatViewModel.kt:3178-3189`), `user.message` increments only on the append branch (optimistic-existing branch doesn't, `:3218-3274`), assistant/tool increments in decoder/VM. Reopen replaces all from the engine fold. Any double/missed increment shows wrong Session Info until resync. No invariant breach found in totals math itself (below).

7. **CLI: one typo cancels all ask questions. Verdict: Measure First.**
   `collect_answers` multi-select: a single unparsable/out-of-range token returns `None` → whole ask `Cancelled` (`crates/aragent-cli/src/main.rs:730-745`). Single-select invalid input becomes free text instead — inconsistent.

## (b) High-ROI mobile UX (392dp)

1. **IME Enter always sends; no newline path in expanded composer. Verdict: Take Now.**
   `ImeAction.Send` unconditionally (`ChatComposerCore.kt:336-350`), even expanded (`maxLines=Int.MAX_VALUE`). Users can't insert a newline via soft keyboard; while streaming, Enter accidentally steers. Fix: `ImeAction.Default` when expanded.

2. **Deny-reason field always rendered above approval actions. Verdict: Take Now.**
   Persistent `OutlinedTextField` + two-tier buttons (`AgentSheets.kt:620-665`). At 392dp this eats ~56dp of the card for a field most approvals don't need. Fix: reveal the field after tapping Deny (two-step confirm), keeping `DenyWithFeedback` parity with CLI `r <reason>` (`main.rs:540-563`).

3. **TodoFloatingBar tap target is 30dp. Verdict: Take Now.**
   Row height `30.dp` clickable (`AgentChatScreen.kt:2392-2413`), below the 48dp touch-target token used elsewhere. Fix: `minimumInteractiveComponentSize()` like the FAB (`AgentChatScreen.kt:1692-1699`).

4. **Prefix cache still rescans O(n) per streaming delta. Verdict: Measure First.**
   `projectFeed` caches history turns/rows (`TimelineProjector.kt:40-97`), but `splitTimelineTurns` + structural `prefix ==` equality run over the whole timeline every delta (`:65-79`). On long sessions this is the per-token cost. Fix candidate: memoize split by timeline identity/size-prefix.

5. **Diff fold gaps are dead text on mobile. Verdict: Take Now.**
   Gap rows render static "···" with the expand handler deliberately unwired (`ChatToolCards.kt:4049,4074-4091`), though hoisted gap state exists (`:4043-4047`). Inspecting folded context forces FullView. Wire tap-to-expand.

## (c) Conscious Android-vs-desktop differences — do NOT port

- **Keyboard-first approval shortcuts** (CLI `y/a/r`, `main.rs:540-563`): Android labeled buttons are correct for touch; keep.
- **Cost/`$` in desktop-style footers**: deliberately removed — turn footer "cost/premium segments removed from UI" (`ChatTurnFooter.kt:315`), assistant footer "never cost" (`ChatTimelineComponents.kt:612-614`). Keep.
- **Blocking stdin approval/ask** (CLI TTY-gated, fail-closed non-TTY `main.rs:465-485,682-700`) and **prompt-from-stdin consuming EOF**: correct batch semantics; Android's queued sheet/card model is the mobile equivalent. Don't port stdin blocking.
- **Hover/multi-pane/desktop diff chrome**: tap-expand + `FullTextDialog` virtualized LazyColumn (`ChatToolCards.kt:800-806`) + jump FAB (`AgentChatScreen.kt:1685-1720`) are the right mobile shapes.
- **OMP TS `totalTokens` display framing** (`omp-ts-latest/.../session-stats.ts:209-216`): donor for the *invariant only*, not for footer presentation.

## Checked clean (invariants hold)

- **Denied≠Failed**: `isDenied()` distinct (`ChatModels.kt:246-247`), own `Denied` kind (`ChatToolCards.kt:329-336`), digest exclusion (`TurnDigest.kt:246-257,317-319`), reason preserved (not benign-skip-suppressed).
- **No `$` in footer**: turn + assistant footers cost-free (`ChatTurnFooter.kt:315`, `ChatTimelineComponents.kt:596,612-614`); CLI usage line has no cost (`main.rs:356-368`).
- **`total_prompt = input + cache_read` everywhere**: engine (`domain.rs:1344-1351`), DTO (`ProtocolDtos.kt:176-184`), CLI `format_usage` (`main.rs:361-365`), Android cache-hit (`AgentSheets.kt:2183-2185`), live stats fold (`ProtocolEventDecoder.kt` `usageTotalTokens`/`accumulateAssistantStats`). Reasoning never added separately.
- **Live/reopen TurnSummary parity**: one shared mapper (`AgentChatViewModel.kt:297-321`), live upsert (`:323-335`), projector treats settled engine summary as authoritative over local sums (`TimelineProjector.kt:1255-1271`), `outcomeForStatus` covers completed/failed/cancelled/interrupted (`:1276-1283`). Live wire `TurnStatus` has no Interrupted (`ProtocolDtos.kt:572-580`) — interrupted is fold-derived on reopen only, by design.
- **Prefix caching correctness**: key includes prefix+summaries+running, invalidates on rewind/new segment/turn end (`TimelineProjector.kt:52-97`). (Per-delta O(n) scan remains — item b4.)
- **Step grouping parity**: live `tool.started`/result carry `stepIndex` with `>0` guards (VM `:3410-3430`, `:3600-3650`); reopen threads `item.stepIndex` (`TimelineProjector.kt:360-415`); step-0 attaches to current step in both paths.
- **Approval queue UX (minus A2)**: head + folded queued rows with position/total, receipt face, Stop-all = deny-all vs dismiss-one semantics are distinct in the coordinator (`AskCoordinator.kt:60-70,200-230`); 360dp-safe two-tier action layout (`AgentSheets.kt:624-660`); scroll-link to the gated tool call (`AgentChatScreen.kt:1927-1970`).
- **Composer**: IME padding (`ChatComposerCore.kt:233`), IME-action send optimistic clear/restore (`:172-185`), drag-handle expand only when hidden content exists (`:196-205,236-243`), slash/at bars (`:251-284`), queued-chip drop is server-confirmed via `queue.drop` (no optimistic duplicate, `AgentChatViewModel.kt:2310-2423`), vision gate `supportsImagesOrNullModelPermit` (`AgentChatScreen.kt:795-796,2040-2050`).
- **Scroll/FAB**: follow-state machine + 160dp jump threshold (`ChatScrollPolicy.kt`), FAB hidden while pinned, programmatic-scroll guard prevents flapping.
- **CLI modes**: `--format json` = pure JSONL on stdout, human logs on stderr (`main.rs:374-386`); `--resume` listing, `--continue` latest-for-workspace, `--compact` single-flight (`main.rs:120-130,230-268`); SIGINT first=forward `turn.cancel`, second=exit 130 (`main.rs:274-283`); exit 0 only on Completed (`main.rs:100-110`); approval preview redacts before budgeting (`main.rs:605-665`).
- **Icon-only buttons**: composer send/stop, copy actions, FAB, footer copy are icon-only with content descriptions (`ChatComposerCore.kt:400-460`, `ChatTimelineComponents.kt:637-643`, `ChatToolCards.kt:894-902`). (Approval Deny/Allow are text buttons — intentional destructive-action clarity, item c1.)
- **Default permission mode `yolo`** is consistent CLI↔Android (`main.rs:64-65`, `AgentPreferences.kt:170,257`) — noted, not a divergence.

No builds/tests run (read-only scout).
<!-- END Att22ScoutB -->

## Att22ScoutC

<!-- BEGIN Att22ScoutC -->
# Direction C — Blind-spot registry (`~/rust-agent` @ HEAD `0dcfd3f1`, 2026-12-30, clean tree, 3 ahead of origin/main)

P0 = data loss / crash / unbounded growth in normal operation. None confirmed at P0. Confirmed = code-read proof; `[H]` = hypothesis needing runtime confirmation.

## Confirmed defects

**P1 — pi-vcs checkpoints accumulate forever, no GC/prune/delete.**
Every turn creates one: `session_actor.rs:732-744` (`create_turn_checkpoint` before `user_seq`'s turn), `pi-vcs/src/git/mutate.rs:408-413` writes tree+blobs+loose ref `refs/aragent/checkpoints/<session>/<seq>` (`mutate.rs:31-32,1225-1228`). The `GitPort` trait exposes only create/restore (`ports.rs:1804-1806`); no delete/prune/pack anywhere in `crates/pi-vcs/src` (grep: only `write_checkpoint_ref:412`, `read_checkpoint_tree:426`). Session delete does not touch checkpoints (`app_host.rs:496-503` disposes resolver/kernel/artifacts only). Loose objects + one loose-ref file per turn per session grow monotonically in user repos' `.git/`.

**P1 — Hooks/TTSR are dead code in production.**
`HookPipeline` is fully wired in-engine (`tool_scheduler.rs:128-145`, `session_actor.rs:693,1487,1808`, `app_host.rs:211,221-230` `set_hooks`, TTSR journaling `domain.rs:729-735`), but no production caller installs one: grep over all crates finds `set_hooks`/`HookPipeline::new` only in `engine/tests/{hooks,ttsr,subagents}.rs` (e.g. `subagents.rs:794-797`). `.aragent/hooks/**` is a protected path (`policy.rs:494-537`) but no loader ever reads it — hook scripts are never executed, TTSR stream rules never fire on-device.

**P1 — Artifact store: reject-not-evict at budget; crash orphans never swept.**
`artifacts.rs:44-48` 256 MiB whole-store budget, `put` rejects past it (`artifacts.rs:186-188`) with no eviction of old artifacts. Cleanup exists only as `dispose_session_sync` (`artifacts.rs:325-355`), reached only via explicit session delete (`app_host.rs:496-503`). Artifact dirs orphaned by crash/corruption/session-file removal outside the delete RPC count against `stored_bytes()` forever (`artifacts.rs:84-105`).

**P2 — Blob CAS GC runs only on session delete.**
`store.rs:248-286` (`delete_sync` → `gc_unreferenced`, best-effort, aborts entirely if any journal unreadable via `referenced_blob_shas:394+`). Grace window 60 s (`blob.rs:157`). Blobs put-but-never-journaled (crash between `put` and append, `blob.rs:58-77` documents the race) accumulate until the next delete anywhere. `[H]` `evict_to_budget` (`blob.rs:216+`) caller not verified in this pass.

**P2 — Memory DB grows without bound; TTL is read-filter only.**
Expired rows are filtered at recall (`memory_store.rs:463-464,498-499`) but never deleted; no `VACUUM`/purge found (grep `VACUUM|prune` empty). `memory_embeddings` table DDL retained (`memory_store.rs:133-144`) while header states embeddings machinery was dropped (`:5-7`) — dead schema. Every recall does an Immediate-txn `access_count` bump per hit (`:467-490`) — write amplification on the turn-context path.

**P2 — `.aragent-tmp` has no quota or sweep.**
Created at workspace construction (`workspace.rs:65-67`), used as shell+eval `TMPDIR` (`shell.rs:54-59`, `eval_kernel/env.rs:129`, `port.rs:238`). `stage_runner` keys runner copies by content hash and never removes superseded ones (`eval_kernel/languages.rs:62-95`). User code inherits the dir as TMPDIR — nothing bounds its growth.

**P2 — Checkpoint ref writes are non-atomic.**
`write_loose_ref` is a plain `fs::write` (`mutate.rs:2011-2022`): no `.lock` file, no temp+rename (contrast `atomic_write.rs:91-155` CommitGate used elsewhere). Crash or concurrent same-token create can leave a torn ref file.

**P2 — DDG fallback parser is hand-rolled HTML string-matching.**
`web_search.rs:385+` `parse_duckduckgo_html` scans for `result__a`/`result__snippet` substrings. Any DDG markup change silently yields zero results → `Unavailable`. Single attempt, no retry/backoff (`web_search.rs:248-290`). Fallback trigger itself is honest: only Network/`404`/5xx fall back (`:309-320`); auth/429/timeout/cancel surface as errors.

**P2 — Contract generators are regex-brittle by design.**
`gen-protocol-dto.py:17-19` falls back to `JsonElement` for any unrecognized type (silent fidelity loss, no warning); hand-maintained `FIELD_SERIALIZERS` (`:~100`). `enumerate-contracts.py:18-27` self-documents blind spots: documented-but-absent methods in a *new* namespace are missed; bare code-span tool mentions are too ambiguous to flag as stale.

**P2 — detekt baseline is a debt magnet.**
`.github/detekt-baseline.xml` is 1195 lines / ~1190 suppressed issues (`:1-4`), including `CyclomaticComplexMethod` on the central `AgentChatViewModel.applyEvent`/`sendMessage`/`startPolling` and `ComplexCondition` on the overflow-resync fence itself (`:6`). New complexity lands suppressed instead of refactored.

**P2 — Secrets redaction exists in ≥3 copies.**
Engine scanner `crates/aragent-engine/src/secrets.rs:92-100`, Android router `redact_text` (`crates/aragent-android/src/router.rs:1002`, reused by `web_search.rs:128-130`), Kotlin `LogRedactor.kt:18,99` (+ `RouterLogSanitizer.kt:76`). Parity is test-maintained only (cf. commit `9fceab59`); drift = leak on one surface.

**P3 — pi-ast Android grammar coverage is intentionally narrow; cache diagnostics dead.**
Only 12 core grammars + Java/Kotlin link on Android (`pi-ast/src/language/parsers.rs:1-8`); `from_path` never hands out other languages in that build (documented, but a coverage ceiling for non-Kotlin/Java workspaces). `parse_cache_stats`/`clear_parse_cache` (`parse_cache.rs:235-249`) have no production callers (tests only, `block.rs:758+`) — unbounded-age static cache (`parse_cache.rs:184-186`) with no observability hookup.

**P3 — Minor in-process leaks / scans.**
`FsArtifactStore` `next_ids: HashMap` (`artifacts.rs:52-58`) entry removed only on dispose; `stored_bytes()` full-tree scan on every `put` (`artifacts.rs:84-105,186`) is O(store) per write. Fork refuses corrupt journals (`store.rs:291+` `fork_sync` corrupt → error) while open yields a read-only writer (`journal.rs:819-846`) — inconsistent degradation.

## Hypotheses `[H]`

- **P2** Workspace eviction disposes only eval kernels (`workspace_manager.rs:284-298,314-324`); per-bundle shell-session state relies on Arc drop of the evicted bundle — leak if a clone survives in a live session.
- **P2** Persistent eval kernel: runner manages only `PI_SESSION_FILE`/`PI_ARTIFACTS_DIR` env keys (`runner.py:527-551`); user `os.environ`/`sys.path` mutations persist across cells in session mode (by-design persistence vs cross-cell leak is undecided in docs).
- **P2** Bridge-overflow resync while a turn is running is deferred behind an idle fence (`AgentChatViewModel.kt:629-630,2690-2694`); a continuously-streaming turn can indefinitely postpone the durable-drop resync. By design, but no timeout bound found.
- **P3** No `onConfigurationChanged`/`ConnectivityManager` handling anywhere in `android/` (grep empty): rotation/process-death recovery rests entirely on ViewModel survival + persisted destination (`AgentChatScreen.kt:197`, `AgentChatViewModel.kt:693-705`). Loopback router makes network-change impact low.
- **P3** Memory recall quality ceiling: FTS5 bm25 only, no embeddings (`memory_store.rs:5-7,440-465`); `recent_index` hard-caps at 64 rows / 4 KiB (`:493-510`).

## Checked-clean zones

- **Bridge queue/resync:** bounded by count + bytes + per-event parcel cap — `bridge.rs:35` (1024), `:45-57` (control reserve, 4 MiB), `:393` `MAX_EVENT_PARCEL_BYTES` = `domain.rs:796` `SNAPSHOT_PARCEL_BUDGET_BYTES` (384 KiB); durable overflow marker goes at batch head, counters merged atomically (`bridge.rs:493-565`); Kotlin resync on sight (`ProtocolEventDecoder.kt:147-155`).
- **HostRamProfile::LOW:** 8 MiB snapshot cap, 2 cached workspaces, 2 workers/16 blocking, subagent `Reject` (`bridge.rs:1249-1312`; `ports.rs:54-55`).
- **JNI:** panic hook + `catch_unwind` at boundary (`jni.rs:24-85`); service stop kills `:server` process rather than leaving a dead binding (`AgentService.kt:171-195`); RouterService bounded latch stop, 1250 ms (`RouterService.kt:76-105,143-147`).
- **Journal:** streaming capped parse, torn-tail recovery (unterminated final line dropped, prefix kept), corrupt → lock-holding `ReadOnlyWriter` (`journal.rs:885-895,819-846`); CAS verify-on-read (`blob.rs:128-142`), trash-rename GC race guard (`blob.rs:180-210`).
- **Eval kernel lifecycle:** `kill_on_drop` + `setsid` (`kernel.rs:185-200`), bounded graceful→TERM→KILL shutdown (`kernel.rs:520-565`), runner parent-death watchdog (`runner.py:555-580`), idle sweeper 1800 s (`port.rs:254-285`), busy-lease RAII prevents eviction races (`session.rs:52-110`).
- **File search/walker:** deadlines 5 s glob / 30 s grep with heartbeat cancel (`file_search.rs:94-100,270-288`), file/match/output caps (`:57-82`); walker `follow_links=Never` default (`pi-walker/lib.rs:591`) with symlink-ancestor loop guard (`:2767-2771,2887-2892`).
- **Invariants:** `panic="unwind"` release+android-apk (`Cargo.toml:51,78`); `rustls-no-provider`+ring (`Cargo.toml:285-289`); engine `std::fs` only in tests (`edit_core/hashline/snapshot.rs:609-619`); session-delete disposal chain wired (`app_host.rs:496-503`).

## Base / donor snapshot (context)

HEAD `0dcfd3f1` (2026-12-30); local-ahead of origin/main: `0dcfd3f1`, `1c56acf3`, `e7a19af4`. Last-40 landing zones: chat-ui/markdown, rewind (3-way + bounded preview), UI/compaction, approval policy, diagnostics/secrets parity.

| Donor | Local path | SHA (packed origin ref) | License file |
|---|---|---|---|
| can1357/oh-my-pi (Rust) | `~/tmp/omp2-src` | `2f92f3b5` (omp2) | present (root listing) |
| can1357/oh-my-pi (blyzer) | `~/tmp/omp2-blyzer` | `c2ebfb06` (omp2) | not opened |
| can1357/oh-my-pi (TS) | `~/omp-ts-latest` | `a5437f9f` (main) | present (root listing) |
| continuedev/continue | `~/tmp/research-v3/repos/continue` | `5522c6f4` | not checked |
| Aider-AI/aider | `…/repos/aider` | `5dc9490b` | not checked |
| cline/cline | `…/repos/cline` | `9989d143` | not checked |
| google-gemini/gemini-cli | `…/repos/gemini-cli` | `d27a9316` | not checked |
| anomalyco/opencode | `…/repos/opencode` | `418c99bd` (dev) | not checked |
| RooCodeInc/Roo-Code | `…/repos/Roo-Code` | `b867ec91` | not checked |
| openai/codex, aaif-goose/goose | — | **no local clone (gap)** | — |
| brush | vendored in-tree `crates/vendor/brush-core` | n/a | see `THIRD-PARTY-NOTICES.txt:1-11` (MIT, generated) |

Prior audits: `docs/status/final-audit-2026-12-30.md`, `behavior-ux-architecture-audit-2026-12-29.md`, `qa-eval-architecture-audit-2026-12-29.md`, `reuse-first-donor-audit-2026-12-29.md`, `docs/archive/consolidated-audit-and-research.md`, `architecture-audit-2026-12-29-part1/2.md`, `scout-poll-drain-overflow.md`; `~/tmp/research-v3/div{1..5}-*.md`. PLAN Supplement 5 (ATT-22): waves 1–4 done, wave 5 not started (`PLAN.md:480-485,593-610`); deferred modules list `PLAN.md:153-170`.

## Module map

- `crates/aragent-engine` — portable core (no fs/JNI/SQLite), ports/traits, tools, turn loop.
- `crates/aragent-android` — Bridge/JNI, JSONL store+CAS blobs, SQLite memory, eval kernel, artifacts, router gateway.
- `crates/aragent-cli` — desktop CLI over AppHost.
- `crates/pi-ast` — tree-sitter grammars/outline/ast-edit ops + parse cache.
- `crates/pi-builtins` — coreutils-style shell builtins host.
- `crates/pi-shell` — brush-based shell + policy tiers.
- `crates/pi-sys` — platform/syscall shims.
- `crates/pi-vcs` — gix-backed git (checkpoints/diff/mutate), CLI fallback for network ops.
- `crates/pi-walker` — cancellable directory walker/file search.
- `crates/vendor/brush-core` — vendored shell core (patched).
- `android/agent-app` — UI process, AgentService (`:server`), diagnostics.
- `android/core/{ui,chat-ui,router-ui,json,diagnostics,router-bridge}` — design system, chat rendering, router Panel UI, wire JSON, logging/redaction, RouterService (`:router`).
- `router-android/` — Go router (`librouter.so`).

No edits, no builds run.
<!-- END Att22ScoutC -->

## Att22ScoutD

<!-- BEGIN Att22ScoutD -->
# Direction D — Deferred / Rejected re-evaluation vs HEAD `0dcfd3f1` (2026-12-30)

Base: `main` `0dcfd3f` (`git://`), working tree clean at scout time, 3 commits ahead of `origin/main` (`git://status`; inferred ahead-set = `0dcfd3f1, 1c56acf3, e7a19af4`). Norm: `PLAN.md:159-166` (deferred table), `docs/status/plan-execution-state.md:126-131` (still not started). **Doc drift:** `plan-execution-state.md` says Supplement-5 Wave 5 “не начата”, but HEAD already landed 5.1 (`4550751c` manual compaction), 5.2 (`bc50949d` 3-way rewind), 5.3 (`7c47a6ad` ContextBreakdown) — several “rejected” items below are implemented *after* that status snapshot.

Score key: **P**ain × **T**oken/KV impact × **S**ize/.so·RAM × regression **R**isk × **M**aintenance (H/M/L; for implemented rows = residual value of doing more).

## Table 1 — Deferred modules (`PLAN.md:159-166`)

| Item | Verdict | Evidence at HEAD | Blocker / return condition | Score |
|---|---|---|---|---|
| `SettingsCatalog`+`AutoProfile` | **Still Defer** | No `SettingsCatalog/AutoProfile/getSettingsCatalog` symbol in `crates/`+`android/` (grep 0; only stale claim `docs/status/opencode-settings-analysis.md:165`). Ad-hoc keys only: `AgentPreferences.kt:249-253` (last_session/theme/permission/thinking). `HostRamProfile` is hard-coded thresholds, not a catalog: `bridge.rs:1246-1285` | Prereq named in PLAN (“экран настроек”) still absent. Return when owner approves a settings surface + protocol DTO; AutoProfile then = `HostRamProfile` values exposed, ~no engine change | P:L · T:0 · S:L · R:M (wire churn) · M:H if premature |
| `aragent-host` | **Still Defer** (closest to ready) | No such crate in workspace members `Cargo.toml:2-12`. But 2nd consumer now exists: `crates/aragent-cli/Cargo.toml:12` depends directly on `aragent-android` (misnomer, works via rlib) | PLAN trigger “второй потребитель” technically met (CLI E.1 done), ROI still ≈0: extraction = move-only churn, risk breaking JNI+CLI wiring. Return on 3rd consumer or desktop-specific divergence | P:L · T:0 · S:0 · R:H (refactor) · M:M |
| `aragent-daemon` (UDS) | **Still Defer** | No `UnixListener/UnixStream` UDS server in `crates/` (grep only vendored `rmcp`). CLI holds `AppHost` in-process: `aragent-cli/src/main.rs:259` (`session.compact` direct), Android via JNI bridge | Missing prereq unchanged: no 2nd client (TUI/IDE) over one process; Android+CLI don’t share a process. Return exactly when a second client is scheduled | P:0 · T:0 · S:M (runtime+IPC) · R:H · M:H |
| `aragent-mcp` | **Still Defer** (blocker moved) | `rmcp` vendored on disk `crates/vendor/rmcp/` but **not** a workspace member/dep; patch commented out `Cargo.toml:27-29` (“rmcp patch re-enabled together with the MCP port”). Engine ban intact: `PLAN.md:162` | Prereq now = owner decision + `aragent-host` port (PLAN:162). Donor cost dropped (vendored, MIT), but linking rmcp into `.so` is the cost. Return: explicit owner go + host-crate decision | P:M (external tools) · T:M (tool schemas) · S:H · R:H · M:H |
| `aragent-ssh` | **Still Defer** | No `russh`/SSH dep or crate anywhere in `crates/`+`Cargo.toml` (grep 0 outside vendor) | No pain on-device (PLAN:163). Return only on “agent on another machine” scenario; then prefer external `ssh` subprocess over linked russh (.so cost) | P:0 · T:0 · S:H · R:M · M:H |
| `aragent-codegraph` | **Still Defer** (near Permanent-Reject as own crate) | No crate; external Codegraph MCP in use (`.codegraph/codegraph.db` present in tree). In-engine lightweight substitute exists: `pi-ast/src/map.rs:80 map_code`, `pi-ast/src/outline.rs:19 outline_code` | Duplication + index RAM for an already-covered, externally-served need. Return only on offline-no-MCP requirement; even then reuse `pi-ast`, don’t build a graph DB | P:L · T:M (saves reads) · S:M · R:M · M:H |
| `Hash-Todo` | **Still Defer** | `crates/aragent-engine/src/tools/todo.rs` has 0 `hashline/HASH` hits (grep); plain todo shipped (B.3 summary-only return, `PLAN.md` B.3) | PLAN prereq = “опыт использования текущего todo в CLI-прогоне” — E.3 control run still gated (endpoint quota, `plan-execution-state.md` Phase-2 note). Return: E.3 done + observed todo-edit pain | P:L · T:L · S:0 · R:L · M:L |
| PR 4.7b | **Still Defer, narrowed** (much already absorbed) | 4.7a done + budgets/persistence landed under ATT-21: `SubagentConfig` soft/hard (`engine.rs:77-103`), persistent child sessions/drill-in (Wave 4). Remaining gap: `AgentRole` = only `Main/Explorer/Reviewer` `tools/task.rs:36-40`, `parse_child` rejects all else `:53-58`; no `Worker`, no detached/hub delivery | Original trigger (“завершение 4.7a”) met, but the *remaining* scope (write-capable Worker + detached delivery) has no pain evidence and highest safety risk. Return: E.3 complete + concrete write-child use case with policy design | P:L · T:M · S:L · R:H · M:H |

## Table 2 — Previously rejected / deferred ideas

| Idea | Verdict | Evidence at HEAD | Notes / return condition | Score |
|---|---|---|---|---|
| Pre-pass micro-compaction at boundary | **Implemented (narrowed variant)** | Projection-only inside `compact_history` summarizer assembly: `compaction.rs:482-490`; `superseded_read_results:214`, marker `:179-182`; journal/history untouched | The *boundary-every-turn* variant stays **Permanent Reject**: KV-cache invalidation at Dynamic re-latch + fold-parity break (`final-audit-2026-12-30.md:31,105` struck per-turn prune). Current form only fires when compaction threshold already hit | P:M · T:H saved (summarizer input) · S:0 · R:L · M:L |
| `input_limit` split | **Implemented** | `domain.rs:1474,1688` `ModelInfo.input_limit: Option<u64>`; reserve math `compaction.rs:310-336` (`usable = input_limit − min(20_000, max_output)`), trigger `:440-452`; router parse `aragent-android/src/router.rs:1281,1308`; test `engine/tests/compaction.rs:526` | — | P:H · T:H (avoids overflow) · S:0 · R:L |
| `EmptyCompletion` | **Implemented** | `turn_loop.rs:97-151` `EmptyCompletionKind::{NoContent,WhitespaceOnly,ThinkingOnly,EmptyBlocks}` + `classify_empty_completion`; wired via `empty_stops` counter (`:215`), donor-attributed (`THIRD-PARTY-NOTICES.txt:9841`) | — | P:M · T:L · S:0 · R:L |
| `exact_cycle` capped retry | **Implemented** | Hooks `repetition.rs:117-127` (`observe/finish_exact_cycle`); injection counter `turn_loop.rs:223`, guidance `:155`; tests `engine/tests/turn_loop_core.rs:686` (≤2/turn), `:732` (never intercepts user-cancel) | Warn-only wiring remains correctly struck (`final-audit:104`); shipped form is capped injection, TTSR outranks | P:M · T:M · S:0 · R:L |
| Omission detector | **Implemented (warn-only)** | `edit_core/omission.rs:1,35,121`; wired `tools/edit.rs:260-265,315,379,520`, `tools/write.rs:211-214`; FP tests `edit.rs:839`, `write.rs:620,658` (create-new does not warn) | Blocking variant = Permanent Reject (FP risk on legitimate ellipses); warn-only is what shipped | P:M · T:M (cuts retry turns) · S:0 · R:L |
| Unified `secrets.rs` + redact-on-export | **Implemented** | `secrets.rs:65,94` (`redact_secrets`, structural JSON redaction `redact_export_value`); export paths `aragent-android/src/store/search.rs:225,264`, `tools/session_search.rs:245,503`; router/memory/log consolidated (`router.rs:995+`, `memory_store.rs:1079` re-export) | Write-time journal redaction stays **Permanent Reject** (replay/KV parity, `final-audit:108`); redaction is export-only by design | P:H · T:0 · S:0 · R:L |
| Scoped `Always` + reject-with-feedback | **Implemented** | `ports.rs:2125-2143` (`always_patterns`, `AllowAlways/DenyWithFeedback`); cache `policy.rs:541,633,735`; context `tool_scheduler.rs:268-285`; root-scoped clear `app_host.rs:95,1120` + ATT-22 fail-closed on empty patterns `aragent-cli/src/main.rs:482-543`; Kotlin tier `AgentSheets.kt:421` | ATT-22 hardening (patterns re-checked after `protected_write`, cleared on root-session switch) already applied — no remaining gap | P:M · T:L · S:0 · R:M (policy) |
| Manual `/compact` | **Implemented** | `compaction.rs:340-361` `manual_compact` single-flight; RPC `app_host.rs:606-612`; CLI `--compact` promptless `main.rs:259`; Kotlin `AgentChatViewModel.kt:1209-1236`, banner ≥85% `CompactionUx.kt:7,16`, `AgentChatScreen.kt:1729` | Landed in Wave 5.1 after the status doc was written | P:M · T:H · S:0 · R:L |
| 3-way rewind + Compare | **Implemented** | `domain.rs:133-144` `RewindMode::{Both,ChatOnly,FilesOnly}`; bounded compare = `session.rewind_preview` ≤64 KiB `protocol.rs:9-16`, `app_host.rs:600-612,894-941`; Kotlin dialog + diff render `AgentChatScreen.kt:166-171,374-381`; mid-turn `files_only` rejected (`de912b21`) | “Compare” shipped as preview-diff, not a separate named Compare screen — functionally equivalent | P:M · T:0 · S:0 · R:M |
| Collapsed bash | **Implemented** | `ChatToolCards.kt:444-458` (`FULL_VIEW_NO_WRAP_TOOLS`, two-compartment shell card), collapsed preview `:1462`; test `ChatUiMachinesTest.kt:520` (collapsed = command only) | ATT-22 Wave 3.2 | P:M · T:0 · S:0 · R:L |
| `MarkdownBuffer` | **Implemented (equivalent, no such class)** | 0 hits for `MarkdownBuffer` in `android/`; instead token-tree builder `RichContent.kt:517-524` (`buildInlineNodes`, code-span precedence, `92e59831`/`3303dab6`) + `MarkdownParser.kt`/`MarkdownCache.kt` exist | A literal mutable streaming buffer would fight the token-tree design; requirement (correct inline parsing under streaming) is met | P:M · T:0 · S:L (Kotlin heap) · R:L |
| Justification in policy rules | **Still Defer** (partial cousin exists) | `PolicyAction` is a bare enum, no reason field: `policy.rs:10-15`. Only a per-tool static hint hook: trait default `ports.rs:2597`, consumed `tool_scheduler.rs:208-211,686-688`, `turn_loop.rs:1710-1713`; no production override found (grep `fn denial_hint` = trait + 1 test `aragent-android/src/policy.rs:1821`) → most denies render bare `"tool denied by policy"` | Return: E.3/log evidence of Deny-confusion. Cost is a serde-visible enum→struct change touching the lattice (`policy.rs:17-33`) — do it as its own wire-versioned step, not piggybacked | P:M · T:0 · S:L · R:M · M:M |
| LAN CIDR in `web_fetch` | **Implemented as block; allow-exception Permanent Reject** | `web_fetch.rs:64-92` blocks `10/8`, `172.16/12`, `192.168/16`, CGNAT `100.64/10`, link-local/metadata `169.254/16`; v6 ULA/link-local/mapped/translated `:93-145`; resolved-answer validation `:162+` | Allowing any LAN CIDR exception = SSRF hole reachable by prompt-injected fetch — invariant reject. If the original idea was “block LAN”, it shipped | P:H · T:0 · S:0 · R:L (removal = H) |
| Fuzzy path score | **Implemented** | `tools/find.rs:192` `score_path`, `:231` `fuzzy_subsequence_score` (boundary/camel bonuses, gap costs); tests `:685-695`. Clean-room — no nucleo/MPL (per PLAN Supplement 4 ban) | — | P:M · T:M (fewer wrong reads) · S:0 · R:L |
| Outline via `map_code` | **Implemented** | `pi-ast/src/outline.rs:19-35` (`outline_code` takes names from `map_code:80`, keeps exact ranges; text fallback `:113`); consumed `tools/read.rs:339-344` (`:outline` selector) | — | P:M · T:H (~10× on large files) · S:0 · R:L |
| `depth=1` on low-RAM | **Still Defer** (alternative shipped) | `MAX_SPAWN_DEPTH=2` global `tools/task.rs:19`, config `engine.rs:99`, CLI-overridable `main.rs:151-152` — **not** RAM-derived. Low-RAM alternative shipped: `bridge.rs:594-595` LOW→`Reject` semaphore (HIGH→`Queue`), thread/workspace caps `:581-592,1246-1285` | Return condition is cheap (~5 LOC: wire `HostRamProfile::LOW → max_spawn_depth=1` at host construction) but needs evidence first: measured OOM/ANR/PSS blowup from depth-2 nesting on a low-RAM device. Sequential depth-2 still spins 2 actors; Reject only caps concurrency | P:L · T:0 · S:M saved · R:L · M:L |

**Net:** of 16 rejected/deferred ideas, 12 are Implemented at HEAD (mostly ATT-21 Waves 1–3 + ATT-22 Waves 3/5), 1 is Implemented-as-block with the allow-variant permanently rejected (LAN CIDR), and only 2 remain genuinely open — policy justification (needs wire change + pain evidence) and low-RAM depth=1 (needs measurement; cheap to add). All 8 deferred modules remain correctly deferred; `aragent-host` is the only one whose stated trigger (2nd consumer) is now technically met, with near-zero ROI against refactor risk.
<!-- END Att22ScoutD -->
