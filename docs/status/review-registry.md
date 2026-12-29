---
title: "Сводный реестр находок аудита (сквозной ревью-леджер)"
kind: status
status: active
date: 2026-12-25
updated: 2026-12-29
domain: cross-platform
---

# Consolidated audit finding registry (2026-12-25)

Cross-crate review ledger transcribed from reviewer reports (chunks 02a–04 + pi-shell + chat-ui + legacy).

> **Consolidation (2026-12-29):** the legacy stack was deleted in
> Phase 1; legacy sections below are historical snapshot text only.
> Current forward queue lives in `docs/status/unified-continuation-plan.md`.
Status legend: findings are **open** unless a later fix batch resolves them; check code before acting.
`## Verified-closed since Gate 0` maps resolved ledger bullets to commits/code anchors; ledger text below is
kept as the historical audit snapshot unless a fix is listed there.

## Gate 0 batch status (2026-12-25, HEAD `443716d2`)

Verified-fixed in the pushed batch (engine `f9626330`, pi-shell `058727de`,
aragent-android `7269cef3`, UI `583bc56c`, overflow `6ae3f626`/`7f33e820`,
security `38458edb`/`ad00b524`, CI fixes `05493691..443716d2`): rewind
validation/tracker, compaction guard+cooldown, sanitize/history sequencing,
todo target validation and args bash subshell/truncate, tool argument
hardening, non-blocking ChannelSink/PendingGate, eval magic deny and runner
fixes, store temp/atomic fixes, dead eval session/types, SSE typed single
parse, router cache TTL, web_search hardening, cancel lost-wakeup/policy/
shell env/dead-state/minimizer gate, UI prefs/TableBlock/footer/WebView/
edge-to-edge/strings, tool presentation grep/noise and error handling.
Accepted residuals / still open for Wave A–C:
- low: bounded bridge channel drops interactive control events under full
  backlog (fail-closed, documented); Wave A adds reserved/priority control
  path;
- overflow nits: bound status-probe timeout, explicit active/match flag,
  liveness only on post-`applyEvents` accepted events;
- engine `parcel_cost` duplicate in `bridge.rs` vs exported domain helper;
- C1a old-session no-compat cleanup, C1b core boundary, C4b UI owner,
  and all remaining items below remain open unless verified closed by code.

Items below remain the historical ledger; check code before acting.

## Wave A/B package status (2026-12-25, HEAD after `2ce6b9e7`)

Verified-fixed in the next reviewed batch (A0/A1/B2/B3):
- A1 prelude split (`be01293d`/`ca641406`), **superseded by Q4**:
  `prelude_core.py` + `prelude_bridge.py` and runtime
  `PI_TOOL_BRIDGE_URL` gating were intermediate; Q4 (2026-12-27) deleted
  `prelude_bridge.py` and all bridge env/plumbing, leaving pure-Python
  `prelude_core.py` only. Old prelude rows above are historical.
- A0 bridge/status (`9e496bc4`/`34f931c4`/`04cbf42b`): bounded
  priority-reserved `EventQueue`, non-blocking `emit`, engine
  `status_view_with_timeout` 2s bound, VM `overflowProbeEligible`
  quiet-window restart, acceptance predicates/tests; prior overflow
  nits closed.
- B2 router-bridge (`e41fce3b`/`34f931c4`): `:core:router-bridge`
  module extracted, `RouterClient` HandlerThread +
  `CompletableDeferred` with interrupt-safe `awaitBind`, CI C launcher
  paths moved, orphan `build-aragent-lib` removed.
- B3 decision briefs (`2c1c06c0`/`ba33069b`/`5066e68f`/`2ce6b9e7`):
  D2/D3 options, temporary baselines and anchors synced; decisions
  D1 B+ / D4 strict v1 recorded in consolidated audit.
- **Wave A2–A7 / UI / CI package (reviewed, pushed before `2aa2022f`)**:
  A2 bounded channel/teardown `41abe62b`/`35911958`; A4 typed cwd
  `135a974e`; A6 token-aware magic scanner + policy `denial_hint`
  `5b724aec`/`3adfceac`/`78456e91`; A3 spawn_blocking `26bc6df4` +
  SSE/timeout fixes `b1cd1745`; A7/D3 brief implementation
  `e7f2b302`/`348b5742`/`fc2f80f7`; L8 `84589c6a`/`42803c9a`; L11a
  `7b881a78`; C1a Kotlin fallback removal `5d59f7f2`/`fdca5863`; CI
  linters `cecc7ba6`/`967a04d7`/`86a0dd3e` + test fix `2aa2022f`.
  Reviewer verdicts: A3 APPROVE, A7 APPROVE, L8 APPROVE, L11a
  APPROVE-WITH-NITS, C1a Kotlin APPROVE-WITH-NITS, CI APPROVE.
- **B1/D4 strict v1 `687d4fc3` — APPROVE-WITH-NITS (RevWaveB1)**:
  `protocol.rs` `deny_unknown_fields` on envelope/all 13 `*Params`,
  `domain.rs` closed `Attachment`/`AskAnswer`, required
  `Tool::validate`, 8 top-level + 4 nested closed schemas, accepted-key
  errors/tests; `session.list`/`models.list` param-less residual
  documented in `scripts/gen-protocol-dto.py:11-13`; `Attachment`
  unknown-field forward-compat/journal risk accepted; KDoc nit fixed.
- **L10a ToolJsonParser replacement `70fa3d5a` — APPROVE-WITH-NITS
  (RevWaveCL10a; `2aa2022f` APPROVE; compile fix `5d5685dc` APPROVE)**:
  kotlinx.serialization clean cutover in ToolPresentation/ChatToolCards,
  `JsonObject.entries.associate` compile fix, analyzer tests and chat-ui
  dependency wiring; prelude read display retains path:-N tail form.
- **Exact-SHA `5d5685dc`**: Aragent CI `51818832610` success, Android
  APK `51818832613` success; APK `~/apk/agent-5d5685dc/` verified
  (54 733 542 B, sha256 `a6530a95…ef817412`).
- **C1a Rust P1 `4e8f6c29` — APPROVE (`RevWaveC1aRust`)**: removed
  salvage/heal/journal prelude types, strict corrupt open without
  rewriting, `SessionMeta.corrupt: bool`, bounded non-mutating
  `corrupt_summary`, tests meta/corrupt/v2/torn/fork; header version
  untouched (still v1 until C1b-1); no Kotlin/frozen edits.
- **L9a `85acf16a`/`69fdac0b`/`3fddddd6` — APPROVE-WITH-NITS
  (`RevWaveCL9a`)**: neutralized fills, `Local*` tokens,
  `Formatters.kt` consolidation + corrected binary units + locale-safe
  boundary tests, EN/RU resource parity, docs alignment; no
  ToolPresentation/VM/TurnDigest edits.
- **Exact-SHA `fb7d0838`**: Aragent CI `51822719423` success (Rust
  format/clippy job included), Android APK `51822719413` success,
  docs-lint `51822719496` success; APK `~/apk/agent-fb7d0838/` verified
  (54 736 350 B, sha256 `cdc0b013…391ffd`).
- **L9b `56637637` — APPROVE (`RevWaveCL9b`)**: TurnDigest cancelled
  stripes via `LeftStripe` intrinsic overlay (square corners preserved),
  InlineApprovalRow OutlinedButton/FilledTonalButton parity; pushed in
  `83f7addd` (CI `51824098674`/APK `51824098709`/docs `51824098654`
  success); intrinsic visual QA device-pending.
- **C1b-1 `4f31493b`/`6d921196`/`776e194c` — APPROVE (`RevWaveC1b1`)**:
  initial REQUEST-CHANGES on P0 `ToolPolicy` `Clone` derive over `RwLock`
  (fixed via manual snapshot `Clone`), unused `StagedAstEditFile`
  re-export and stale KDoc resolved; `PolicyConfig` default+overrides,
  `HistoryEntry`/`parent_seq`, header v2 single bump, type moves, module
  visibility verified. Residual: `ModelRequest.messages` materialized
  `Cow<[Message]>` per step (documented deferral).
- **L10b Slice A `a509e167`/`7dbb6484` — APPROVE (`RevWaveCL10b`)**:
  pure internal `ToolRendererRegistry` classification facets, generic
  fallback/exact lowercase lookup, `xd://` and uppercase parity; icon
  mapping test coverage P3 fixed by `7dbb6484`; content synthesis and
  legacy `feature/chat` untouched.
- **Two-pass scouts C1c/C1d completed at `776e194c`**: C1c resolves
  per-workspace bundles (resolver optional fallback, `WorkspaceBundle`,
  manager cache keyed by canonical root, dispose fan-out), C1d keeps
  static `TOOLS_JSON`/`ptr::eq`, add defaulted `complete_oneshot` and
  optional prompt fields; open product decisions recorded in deferred
  plan.
- **Exact-SHA `7cf35f6b`**: Aragent CI `51826045879` success, Android APK
  `51826045909` success, docs-lint `51826045865` success; APK
  `~/apk/agent-7cf35f6b/` verified (54,737,514 B, sha256
  `d2c21780…3e4df42f`).
- **C1c `ec7ba5f6`/`76521891` — APPROVE (`RevWaveC1cWorkspace`)**:
  P0 unclosed `WorkspaceResolver` trait brace fixed; canonical absolute
  workspace ids + strict registered-root allowlist, default/empty create
  stores canonical header, legacy `"default"` rejected on open, bounded
  4-bundle LRU with active pinning/dispose outside lock, bundle-driven
  actor ports/eval kernel, absent-resolver fallback preserved; no Kotlin/
  JNI schema changes; tests cover manager/engine edges. `initial_bundle`
  evicted-drop observation documented non-blocking (called once on empty
  cache).
- **C1b-2b `similar` `abacbb53`/`85362732`/`9e8d257b` —
  APPROVE-WITH-NITS (`RevWaveC1b2Similar`)**: lockfile edge missing (P0)
  fixed in `85362732`; Myers heuristic comment corrected; added unequal
  Replace and repeated-middle goldens; final wording nit fixed
  `9e8d257b`. Bounded Myers non-minimality on hard inputs (>256-edit
  threshold) documented tradeoff; RawMyers not used.
- **D2 final `8a2125ec` — APPROVE (`RevWaveD2Final`)**: single tabular
  denied-magic mapping each in Rust/Python (pip/run/load line, bash/
  writefile cell), wrong-form/!cmd/assignment/hint semantics unchanged,
  token-aware multiline handling untouched, table/parity tests added.
- **D2=A and D3=C final decisions approved 2026-12-26**; briefs updated;
  C1c/C1d/C1b-2b decisions recorded in deferred plan and consolidated
  audit.
- **C1d `ca4527dc` — APPROVE-WITH-NITS (`RevWaveC1dSeams`)**: defaulted
  `ModelGateway::complete_oneshot` + compaction caller, optional prompt
  `thinking_level`/`max_output_tokens` (trimmed non-empty ≤64 no-control,
  nonzero max), wire fields only when Some, queue/steer propagation,
  provider 400 non-retry verified, DTO generator clean, legacy btw
  excluded. Nits: queued-prompt integration coverage shallow; a few long
  lines (report-only fmt).
- **Diff hunk ellipsis `ced693d5`/`3c861e24` — APPROVE after P2 fixes
  (`RevWaveDiffEllipsis`)**: `…` between non-adjacent numbered hunks and
  separated plain change runs; changed-line-only cap avoids dangling
  separator; Android embedded/`ast_edit` parser treats `…` as Context and
  dedupes; golden + ToolPresentation tests. Earlier CI failures were
  golden expectation (`517ced05`/`5f5579ba`) and test fixture borrow
  (`517ced05`), all resolved.
- **Journal durability `54a24a4f`/`8e36be0b` — APPROVE-WITH-NITS→APPROVE
  (`RevWaveJournalFlush`)**: Tokio `fs::File::write_all` queues blocking
  write; `append` now awaits `AsyncWriteExt::flush` (no fsync) before
  acknowledging and rolls back on error; regression test immediate
  visibility; fixes intermittent store test read-after-append failures.
  Exact-SHA `8e36be0b`: Aragent CI `51913980432` success; Android APK
  `51913980479` success on attempt 2 (attempt 1 only known flaky
  `aragent::task_process_kill::sigkill_after_admission_abandons_once_and_does_not_reexecute`);
  APK verified 54,801,098 B sha256 `650c39931adf…686d889`.
- **C1b-2a `bf6c99f4`/`80787d16` — APPROVE-WITH-NITS (`RevWaveC1b2a`)**:
  object-safe defaulted `Tool::summarize`, args delegation via shared
  registry, byte-identical 12 overrides/caps, 20-case + boundary cap
  tests; generic TypedTool pipeline explicitly split to tracked
  C1b-2c DEFERRED (plan amended; D4/B1 closed schemas + per-tool helpers).
- **C8/L11a `c6559ec5` — APPROVE-WITH-NITS (`RevWaveC8L11a`)**:
  decoded attachment cache TTL + prune/oldest-evict at bound 16,
  overwrite/failure/concurrency safe, tests for expiry/eviction;
  image_cache already TTL+bounded; SSE helper dedup rejected as
  behavior-divergent; dead eval_kernel items blocked on kernel.rs/port.rs.
- **Reference prototype + stripe palette `d8a9f365`/`8c0f144d` — docs/UI
  (docs-lint `51962935461` success, `d76979f4`; contract drift
  `apply_patch` documented `d76979f4`, contract enumeration 14/14)**:
  `docs/Chat Containers Interactive Prototype.html` (working interactive
  prototype; `(1).html` archived); docs/status/chat-containers-unification.md
  §1.5/§2/D-UI-8..10, design-patterns §18, edit-modes D-EDIT-5; prototype
  chrome (theme/mode switches, 1→2+ sandbox, Reset/Running, Ask popup
  button) explicitly excluded from app UI; `apply_patch` is edit
  multi-file variant, not a separate system. `AragentStripeColors` /
  `LocalAragentStripeColors` wired settings-ready through
  `AragentTheme(stripeColors=…)` + `AgentChatScreen(stripeColors=…)`; CI
  fix `d5c8c05a` (ports.rs `copied()` + `BlockStackScope.alignBy`
  no-ops): Aragent CI `51963238198` success, Android APK `51963238279`
  success; later docs wording `aa3ac465`.
- **Ask custom option `733cfea6` — APPROVE-WITH-NITS
  (`RevUiAskCustom`)**: single-select radio / multi-select checkbox
  «Custom answer…» + auto-focus input, blank-custom validation blocks
  submit, deselect hides/clears, saveable state keyed by requestId,
  wire `custom_input` only (no sentinel), 4 pure tests; P3s: focus
  `runCatching` hides false, custom strings still literals; residuals:
  reserved label in engine ask.rs, optionless-question schema,
  duplicate question ids, multi-question engine formatter (fixed below).
- **Thinking/digest stripes `4d372d46` + fixes `72ef6c1b`/`67152f5d`/
  `67afa32c` — APPROVE-WITH-NITS (`RevUiStripeThinkingDigest`)**:
  4dp rounded rail via `Modifier.verticalStripeRail` (drawBehind, RTL
  aware) + 12dp start inset; gray thinkingActive/Idle, blue
  listActive/Idle from `digest.isRunning`; list outer fill/border
  removed; thinking card border transparent, body fill none, italic
  preserved. P0/P1 intrinsic-measurement crash on SubcomposeLayout
  fixed by replacing `IntrinsicSize.Max` Row with drawBehind; P2 RTL
  and missing `LayoutDirection` import fixed. P3 remains: rail/inset
  alignment between thinking (inside AssistantMessageCard 8dp padding)
  and digest at feed edge.
- **List-child cards + Ask read-only label `e9eeddbe` + fixes
  `1ebd5d71`/`72ef6c1b` — APPROVE (`RevUiToolListChild`)**:
  `BlockStack`/`UnifiedBlockCard` defaulted `bordered`/`containerFill`,
  `LocalInActionsList` provided only around multi-tool digest body,
  collapsed list child transparent/borderless, expanded child
  `surfaceContainerLow`, failed children keep red contour
  (`bordered = !inList || failed`), standalone/single-tool unchanged;
  Ask read-only renders ready options + localized `✓ Custom answer:`
  line (values/values-ru), `customAnswerLabel` passed through digest
  summaries; tests updated. Residuals: add regression tests for list
  context/failed contour/Russian label.
- **Backend Ask formatter `04c465c8` — APPROVE-WITH-NITS
  (`RevBackendAskFormatter`)**: `format_ask_answers` preserves both
  selected_options and custom_input in multi-question format, single-
  question output byte-identical; 6 tests; P3s: duplicated assertion
  in ordering test, comment says diverges only from OMP TS (legacy
  pi-agent had same early return). Residual: raw custom text quoted
  without escaping (pre-existing, no parser depends).
- **C4 `a7ab840b` — APPROVE-WITH-NITS (`RevWaveC4`)**: internal
  `LocalToolPresentations` reuses gated digest presentations (blank id/
  gate fallback), remembered diffStats/showsProposed/labels, audited
  `@Immutable` annotations + GrepFileGroup copy, gated-reuse test;
  non-blocking residuals (Resources identity, GrepGroups trailer list,
  sealed TimelineRow annotation).

- **C6 L9 design-system `8fbea7c5` — APPROVE (`RevWaveC6`)**:
  stripeAwareShape moved verbatim to core.ui, caller/import migration
  clean, removed tinted tokens unused, Router busy dot warning semantic,
  exact token reads, lone-provider KDoc accurate, legacy compat intact;
  device visual QA remains pending.
- **C8 eval-kernel dead items `06e25083` — APPROVE (`RevWaveC8EvalDead`)**:
  dead stdin_requested/write-only execution_count/unreachable
  UnknownLanguage removed with evidence, KernelFrame retained for runner
  wire, exhaustive arms and frozen pi-agent untouched.
- **C2 Typed IPC `46661fb1` + fix `3b69663a` — REQUEST-CHANGES → APPROVE
  (`RevWaveC2`)**: fixed P0 generator zero-field `data class` → `object`
  (`EmptyResult` regenerated), P1 explicit `<SessionStatusResult>` type
  args in `ProtocolDtosTest`, P2 per-row tolerant
  `TimelineItemListSerializer` on `SessionSnapshot.timeline` with
  unknown-kind regression test; `gen-protocol-dto.py --check` OK. Nits:
  skipped rows are silent (old path logged), serializer map is
  same-package resolution.

- **C3 thin ViewModel `369de2b1` + fixes `a471a60c`/`242c61b7` —
  REQUEST-CHANGES → APPROVE-WITH-NITS (`RevWaveC3`)**: P0 wrong
  `kotlinx.serialization.decodeFromJsonElement` import fixed in
  `ProtocolEventDecoder.kt`/`ProtocolDtosTest.kt`; P1
  `TimelineProjectorTest` interrupted-row expects timeline ts (15L) and
  new empty-timeline case covers injected clock (999L); Rust
  `EmptyResult {}` literal fixed. Extraction parity verified for router
  fencing, event decode/coalescing, state reducer, timeline projector,
  scroll policy/guard; nits: unused `applyModels`, log tag literal,
  device QA pending.
- **UI conformance batch (local through `171dadd7`)**:
  `9fea897f` tool/thinking cards on block containers (`RevUiToolCards`
  APPROVE); `733cfea6` Ask custom option
  (`RevUiAskCustom` APPROVE-WITH-NITS); `e9eeddbe`/`1ebd5d71` list-child +
  Ask read-only label (`RevUiToolListChild` APPROVE); `04c465c8` backend Ask
  formatter (`RevBackendAskFormatter` APPROVE-WITH-NITS); `e6e46d37` Ask
  localization (`RevUiAskLocalization` APPROVE); `3f5261c7`/`38a75d78`
  stripe primitive unification (`RevUiStripeUnification` correct);
  `fdd975a2` agent text bare block (`RevUiAgentText` PASS);
  `dabab6af6d`/`95183004bb`/`61e74085` report-only Kotlin lint + jar/cache
  fixes (`RevCiKotlinLint` correct).
- **Tool details/approval/staged batch `3fe7275f`/`171dadd7`**:
  `RevUiToolDetails` found P2 staged fill/rail painted on inner scroll content
  and P3 askAnswersOf predicate mismatch; `RevUiApprovalBlock` found P0
  intrinsic crash (`BlockStack` SubcomposeLayout inside `IntrinsicSize.Max`)
  and P2 nested-scroll gate blocking approval sheet; `RevUiRegressionTests`
  correct with P3 test-name/isolation nit. Fixes landed in `171dadd7`
  (`PromptCardShell` matchParentSize stripe, `BlockSlot` containerFill/
  leadingRailColor, `nestedScrollGate=false` for approval preview,
  shared `isAskBodyCancelled`, readTargets header count); final
  `RevUiFixesApprovalStaged` **APPROVE** (no P0–P3 findings, static only).
- **L10b remainder `bbe346d8` — `RevL10bRemainder` APPROVE** (no P0–P3):
  registry Ask/web_fetch facets, diff sourceIndex + dynamic gutter (measured
  digit width, min 32dp), two regex hoists, `todoDisplayText` boundary strip,
  glob `hidden` default true + schema/KDoc, `formatTokens` dedup. Residuals:
  static-only (CI first compiler); `glob.rs` tests pin schema but not the
  execution default; one test's null-override assertion is weak; no Compose
  runtime test for gutter width.
- **C4b UI seam `7a98f440`/`7306be09` — `RevC4bUiDataStore`
  REQUEST-CHANGES → APPROVE-WITH-NITS** (delta re-review `7306be09`):
  initial P0 missing `advanceUntilIdle` import in
  `RouterSessionControllerTest`, P1 model-picker persistence cancelled on
  sheet dismissal, P2 stale OpenCode-key save generation fence and
  credential memory/disk ordering, P2 DataStore corruption handlers + IO
  guards. All P0–P2 fixed in `7306be09` (new stale-save regression test).
  P3 residual: SharedPreferencesMigration integration test not added (no
  Robolectric/instrumentation dependency); device upgrade QA required for
  `agent_last_session`, encrypted `agent_router_keys`, `model_picker`.
  Non-blocking nits: read IOException currently looks like absent store in
  `RouterCredentials` (transient read failure can rotate generated keys);
  save/clear generation also invalidates state update after concurrent
  start/stop. Static-only review; CI first compiler.

Review verdicts: A1 APPROVE, B2/B3 APPROVE, A0 APPROVE-WITH-NITS.
Remaining open items below still require code verification.

## Verified-closed since Gate 0 (2026-12-26)

Ledger bullets below still describe the original 2026-12-25 audit; these
items were verified fixed in code/commits (do not treat the corresponding
old bullets as open):

- `policy.rs` `PolicyConfig` 13 hardcoded fields → `{default, overrides}`
  under `RwLock` (C1b-1 `4f31493b`; `policy.rs:47-93`).
- `args.rs#summarize_tool_capped` 13-tool match → defaulted `Tool::summarize`
  seam with registry delegation (C1b-2a `bf6c99f4`; `ports.rs:861`,
  `args.rs:357-373`).
- `lib.rs` internal modules `pub mod` → `pub(crate)` with public re-exports
  (C1b-1; `lib.rs:12-23`).
- `protocol.rs` `deny_unknown_fields` on `*Params` + typed `*Result` DTOs
  (B1 `687d4fc3`, C2 `46661fb1`/`3b69663a`; `protocol.rs`, generator).
- Journal header v1 → `SESSION_HEADER_VERSION = 2` single bump (C1b-1;
  `domain.rs:386-433`).
- `Retry-After` cap, `first_delta_at` empty-delta guard, `ContextOverflow`
  retry (Gate 0 engine batch; `turn_loop.rs:24-30,130`). Layer note
  (PR 2.4): summarizer-level overflow halving×2 exists
  (`compaction.rs:42-44,360-364`); turn-level force-compact→retry is
  still open (see `turn_loop.rs` bullet below).
- Bridge blocking send under `pending.lock()` + `#[cfg(android)]` log gate
  (A0 `9e496bc4`/`34f931c4`; non-blocking `EventQueue::try_push`, log module
  unconditional `store/blob.rs:280`).
- Eval magic policy bypass (A6 + D2=A `8a2125ec`; **final Q4 2026-12-27**:
  the IPython magic parser/registry and `DENIED_EVAL_MAGICS` were removed;
  `runner.py` is pure Python and shell/file magics are denied structurally).
- `read.offset` 0-based schema vs 1-based impl (A7 D3=C `e7f2b302`/`348b5742`/
  `fc2f80f7`; schema `read.rs:368-385`, workspace `workspace.rs:296`).
- Journal per-event `sync_data` (journal flush fix `54a24a4f`/`8e36be0b`;
  `store/journal.rs:197-217`); durable cap is 256 MiB (`store.rs:39`).
- Tool schemas closed for all current 14 tools (B1 + `apply_patch` addition
  `58c0cef6`; `tools/mod.rs` closed-schema test).
- `think`/`web_search` concurrency `Shared` (`tools/think.rs:38-40`,
  `tools/web_search.rs:46-48`).
- C8 eval-kernel dead items: `stdin_requested`, write-only `execution_count`,
  `UnknownLanguage` removed (`06e25083`); follow-up audit removed unused
  `staged_runner_path`/`session_mode()` (see deferred plan C8).
- UI batch and container unification: `4d372d46`/`e9eeddbe`/`3fe7275f`/
  `171dadd7`/`bbe346d8` (verdicts in batch status above); legacy
  `feature/chat` remains frozen and untouched.
- UI alignment batch `e15c346c` (mockup convergence): flat tool bodies/
  straight rails, thinking italic/preview/height, streaming footer/context/
  todo fixes, Ask hint/drafts/IME, ModelPicker insets, diff line numbering/
  apply_patch Add parsing, staged ast_edit accent, header normalization/
  localization/viewer gating, digest auto-expand and multi-file default
  expansion. Reviews: RevPresentationUi APPROVE (2 findings fixed),
  RevStreamingUi APPROVE (todo-status test fixed), RevDiffNumbersUi APPROVE,
  RevFollowupA2 APPROVE, RevFollowupB APPROVE, RevContainersUi READY,
  RevFormatterStyle APPROVE, RevCiMerge APPROVE-WITH-NITS (nits resolved in
  `76021cbe`); tests cover diff parsing/todo counters/headers/Ask/streaming.
- Formatter/CI: `.editorconfig` (`e8089452`, refined `71868ec3`) keeps
  ktlint `intellij_idea` with Rust tabs/Markdown trailing-space overrides;
  nightly rustfmt output (`52cb0c5b`, formatting only); single CI `android-apk.yml`
  after deleting duplicate `agent-ci.yml` (`6d960ad1`, `3610ec69`), docs
  references synced (`76021cbe`). Single-workspace CI on `76021cbe`
  green (`52000307986`, docs-lint `52000308009`), APK
  `~/apk/agent-76021cbe/agent-app-release.apk` sha256
  `d4891f424c8084902f83763f8907bff158ed03e3b444534db545eb0309752c35`.
- Compaction manual `compaction_in_flight` reset → RAII `CompactionGuard`
  (`compaction.rs:49-65`, acquired `:296`; PR 2.4 `e53bcd05`).
  Also verified closed: 60 s summarizer cooldown, reasoning/attachment
  metadata in summarizer input, `</conversation>` escaping,
  assistant-boundary cut fallback, pre-`models.list` fallback window.
- `write.rs#wrap_nested` details duplication (2^d) → inner details merged
  at top level, second copy inside `details["nested"][0]` removed
  (`write.rs#wrap_nested`).
- `ast_edit validate()` accepting internal `op` at depth 0 → closed schema
  rejects `op` as unknown key (`ast_edit.rs:231-233`); `"No replacements
  made"` is a plain success string, no `truncate_head` (`ast_edit.rs:278`).

Still open from the ledger (verified not covered): `context_build`
Clock/date attachment, double arg parsing in `tools/*`, remaining
`web_search` description check, legacy `feature/*` items, and items tracked
in `docs/archive/deferred-implementation-plan.md` §Risks/open decisions.

## crates/aragent-engine

- `args.rs#bash_command_with_cwd` — `(cd -- '<dir>' && <cmd>)` runs the `;`/`||` tail in the old cwd if `cd` fails; does not constrain absolute/`..` cwd.
- `args.rs#truncate_head` — double `text.lines()` pass on a line up to 4 MiB.
- `args.rs#summarize_tool_capped` — hardcoded match over 13 tools (OCP violation).
- `engine.rs#session.fork` — reads the file over a live, non-stopped `SessionActor` (cause of a CI flake).
- `engine.rs#session.rewind` — sends `signal_cancel` and waits 1 s before validating `seq`, aborting a live turn on an invalid request.
- `engine.rs#run_queued` — silently swallows an `append_event(UserMessage)` error after `Ok(turn_id)` was already returned to the client.
- `engine.rs` — dead write-only field `SessionActor::running` and unused import `serde::{Deserialize, Serialize}`.
- `turn_loop.rs` — `Retry-After` is not capped (a turn can sleep for hours).
- `turn_loop.rs#DeltaCollector` — records `first_delta_at` before checking `!text.is_empty()` (false `ttft_ms`).
- `turn_loop.rs#run_tool_batch` — `truncated`/`cancelled`/steer mid-batch branches write `ToolResult` without a preceding `ToolStarted`.
- `turn_loop.rs` — no `ContextOverflow → force-compact → 1 retry` and no bounded continue for a text-only `finish_reason=length`; dead init of `attempt_started_at`.
- `context_build.rs` — `Date`/`Workspace` attached to the compaction summary instead of the first real user message; inserts the project-context header even with an empty file list; `SystemTime::now()` bypasses `Clock`.
- `ports/folds.rs` — `result_call_ids`/`tool_index` not scoped to a turn: a repeated `call_id` hides `interrupted` and leaves `finished: false`; `synthetic: true` counted in `assistant_messages`/`last_model`; wrappers (`interrupted_turns` etc.) re-fold the entire `fold_open_session`.
- `ports/history.rs` & `ports/sanitize.rs` — quadratic `evict_oldest_prompt_records` (>512); parallel `history`/`history_seqs` (desync permanently disables compaction); duplicate `is_todo` with `folds.rs`; unused `HashSet` import.
- `domain.rs` — mixes bytes/chars/UTF-16 in `elide_to_parcel_budget` (words 37..=72 B stop phases before the floor); `snapshot_parcel_cost` double-escapes quotes (+15–30%); weak typing (`SessionId`/`TurnId`/`EventId` = `String`, mixed `String`/`Arc<str>`, string `kind`/`role`/`status`); stale KDoc.
- `diff.rs` — allocates a 4 MiB LCS table without trimming common prefix/suffix and degrades to index-zip above 1M cells.
- `policy.rs` — 13 hardcoded fields in `PolicyConfig` + match in `ToolPolicy` (OCP violation).
- `ports.rs` — private `Todo*`/`StagedAstEdit*`/`ToolProgressBuffer` types in the ports layer + circular re-export; "fat" `ToolContext` (21 fields, `cancel_slot` for one `AskTool`, dead `model`/`outer_approved`/`PhantomData`); truncated KDoc for `list_files`.
- `protocol.rs` — no `#[serde(deny_unknown_fields)]` on `*Params`; responses hand-built with `json!` instead of typed `*Result`.
- `lib.rs` — internal modules (`args`, `compaction`, `context_build`, `diff`, `todo`, `turn_loop`) exposed via `pub mod`.
- `todo.rs` — `Done`/`Drop`/`Rm` without `task`/`phase` silently apply to every task in every phase.
- `tools/eval.rs` — shell fallback runs `exit $__ec` and kills the persistent pi-shell; `schema()` documents timeout default 120 s while the actual default is 30 s.
- `tools/bash.rs` — allows absolute/`..` cwd and packs it into the command string.
- `tools/web_search.rs` — `description()` tells the model to read URLs with `read`, which cannot read URLs; `Exclusive` concurrency.
- `tools/think.rs` — `Exclusive` concurrency instead of `Shared`.
- `tools/ask.rs` — does not bounds-check `recommended` (`0..options.len()`); with ≥2 questions `custom_input` discards `selected_options`.
- `tools/edit.rs` — reads the file three times (`pre_edit`, inside `edit_text`, `post_edit`); `\r` stays in `edit_context` vs trimmed in `numbered_diff`.
- `tools/read.rs` — schema `offset` is 0-based (`minimum: 0`) while `AppPrivateWorkspace` is 1-based.
- `tools/glob.rs` — default `hidden = true` contradicts `FileSearch::list_files` KDoc and is undocumented in the schema; O(N²) dedupe via `Vec::contains`.
- `tools/*` (all 13) — JSON arguments parsed twice (`validate()` and `execute()`).

## crates/aragent-android

- `lib.rs` + `store/blob.rs` — `#[cfg(target_os = "android")] mod jni` breaks non-Android host builds because `blob.rs` unconditionally calls `crate::jni::log_error`.
- `policy.rs` + `eval_kernel/runners/runner.py` — `BashAwarePolicy` bypass in eval via IPython magics (`!cmd`, `%%bash`, `%pip`, `%run`, `%writefile`, `%load`) translated before Python AST; asymmetry: `rm -rf ~` is `Allow` in bash vs `Deny` in eval.
- `eval_kernel/runners/runner.py` — hardcoded `/bin/bash` (absent on Android); `errors="strict"` fails cells on non-UTF-8; operator precedence bug in `_magic_who`.
- `bridge.rs` + `approval.rs` + `ask.rs` — blocking `SyncSender::send` on a 2-thread Tokio runtime under `pending.lock()` deadlocks `set_foreground(false)` and starves the runtime when the channel fills.
- `store/meta.rs`, `store/journal.rs`, `eval_kernel/languages.rs` — fixed temp names (`meta.tmp`, `heal.tmp`) and non-atomic `fs::write` in `stage_runner` (races on parallel calls).
- `store.rs`, `workspace.rs`, `eval_kernel/kernel.rs` — sync `std::fs` (`create`, `delete`, `fork`, `resolve_new_file`, `stage_runner`) on Tokio workers without `spawn_blocking`.
- `eval_kernel/kernel.rs` — `mpsc::unbounded_channel` for frames (OOM risk); `reader`/`stderr_drain` not aborted in `shutdown()`.
- `eval_kernel/port.rs` — `ensure_sweeper` task never stops on `dispose_all()`; `CellCollector` O(cap) drain instead of `BoundedText`.
- `eval_kernel/runners/prelude.py` — 28 KB of dead host-bridge code parsed on every per-call eval.
- `eval_kernel/{session,types}.rs` — dead methods/types from pi-agent (`adopt`, `execution_lease`, `live`, `evict`, `touch`, `generation`, `EvalBackendId`, 4 `EvalError` variants) and single-variant `EvalLanguage::Py`.
- `workspace.rs` — 1-based offset diverges from the 0-based `ReadTool` schema.
- `web_search.rs` — no loopback URL check, no `content_length()` check, no control-char collapsing in error details.
- `store/meta.rs` — `SessionMeta::apply` counts `synthetic: true` in `message_count` and overwrites `model`.
- `store/journal.rs` — `serde_json::to_value` on every `append()` (only needed for `UserMessage`/overflow); duplicate line-scanning loop with `meta.rs`; 7 silent `let _ = sync_dir(...)`.
- `router/sse/framing.rs` — "typed" `ChunkEnvelope` deserializes via `Option::<Value>::deserialize` + `from_value` (anti-optimization) and keeps 300 lines of duplicate `*_value`.
- `router.rs` — re-decodes base64 file attachments every step; `image_cache` and `model_windows` have no TTL/invalidation.
- `shell.rs` — fragile reverse parsing `parse_wrapped_cwd` instead of a typed `cwd` on the `Shell` port.
- Duplication/encapsulation — duplicate `parcel_cost`, `runner_hash`, `ApprovalQueue`/`AskQueue`, `positive`/`integral_count`; all 12 modules exposed as `pub mod` in `lib.rs`.

## crates/pi-shell

- `cancel.rs` — lost wakeup in `Flag::wait` (`notified()` not pinned + `enable()` before checking `cause()`); `abort()` uses `swap` instead of compare-exchange, overwriting the original `AbortReason`.
- `policy.rs` — bypasses via partial quoting (`r'm' -rf /`, `> /etc/'passwd'`, `| s'h'`), wrapper flags (`command -p rm -rf /`), `bash -c -- '...'`, and missed `rm -rf /..`.
- `policy.rs` — recompiles Regex on every `evaluate()` in `interceptor_rule_matches` and `glob_regex`.
- `process.rs` — on Android `Process::status()` checks only `start_time` without state (`Z`/`X`) in `/proc/{pid}/stat`, treating zombies as alive.
- `shell.rs` — `apply_env_fallback` unconditionally sets the Windows workaround `env="$env"` on Linux/Android (breaks POSIX `$env` checks).
- `shell.rs` — `read_output_bytes` allocates `vec![0u8; 65536]` per chunk and retains 64 KB capacity inside `Bytes`; `try_run` duplicates `ShellStateSnapshot::capture`; duplicated read loops `read_output*` and `run_shell_oneshot*`.
- `lib.rs` / `minimizer.rs` — minimizer compiled unconditionally into the Android `.so` though always disabled.

## android/agent-app and android/core/{ui,router-ui,nativebridge}

- `AgentChatViewModel.kt` + `AgentChatScreen.kt` — `providerManagementSecret()` ignores the cache and hits Keystore on the UI thread; God-VM (~164 KB); double `parseToolCalls` on `assistant.message`; `formatSessionTime` recreates `SimpleDateFormat` per call.
- `AgentChatScreen.kt` — `StreamingDock` visible when scrolled up and scrolls before `maxValue` updates; double TalkBack focus in `TodoFloatingBar`; `PendingAttachmentStrip` uses `index + hashCode()` as `produceState` keys.
- `AskCoordinator.kt` + `AgentSheets.kt` — no `askGeneration` guard; auto-cancel of a malformed `ask.requested` may clobber the live question; `AskCard` keeps the left stripe yellow instead of red when `ask.cancelled == true`.
- `AndroidAgentRuntime.kt` — `routerStartScope` not cancelled in `close()`.
- `AgentService.kt` — hardcoded notification strings, no Stop button.
- `MainActivity.kt` (agent-app) — missing `enableEdgeToEdge()`.
- `ProtocolDtos.kt` — generates only the 12 request-params; all responses and events are parsed manually by string keys.
- `RouterClient.kt` — `Handler(Looper.getMainLooper())` + `Thread.sleep(50)` + `runBlocking` (deadlock/freeze risk); copy in `:core:native` lacks `@Volatile closed` and `@Synchronized unbind()`.
- `NativeLog.kt` — writes to file/logcat without redacting secrets.
- `AgentForegroundService.kt#onDestroy` — `routerClient.unbind()` nulls the messenger before `client.stop()` runs on `workExecutor`.
- `RouterScreen.kt` — popup WebView leaked on `about:blank`; legacy `Aragent*Tokens`; spacing tokens on icons; raw `DropdownMenuItem`.
- `RouterUrlGuard.kt` — `DEFAULT_PORT = 8199` diverges from `RouterConfig.DEFAULT_PORT = 8299`.
- `MarkdownParser.kt` — compiles 2 Regex + `listOf` per line inside the loop; Heading misses `#####`/`######`; bulletMatch misses `+`.
- `MarkdownCache.kt` — inline cache key tied to Compose `Color`; global `synchronized` held for the entire parse.
- `RichContent.kt#TableBlock` — `SelectionContainer` in cells conflicts with the table's `.clickable`; the `FullScreenDialog` table lacks `SelectionContainer`.
- `StatusComponents.kt` — 3 Regex per `summarizeError`; hardcoded `"Details"`/`"Dismiss"`; spacing token `lg` on icons; colored `ErrorBannerCard`/`NoticeBanner` backgrounds.
- `Formatters.kt` — `DateTimeFormatter.ofPattern` recreated per `formatChatTime()`.
- Duplication/stability — duplicate `formatSessionSize`/`formatSessionBytes` outside `Formatters.kt`; duplicated `RouterConfig`/`RouterCredentials`/`PythonProvisioning` and 5 `nativebridge` files in `:agent-app`; no `@Immutable` on `AgentChatUiState`/`Ui*`; string discriminants (`themeMode`, `status`, `role`, `kind`).
- Deviations from `design-patterns.md` / `patterns.md` — legacy `Aragent*Tokens` singletons and colored backgrounds (`secondaryContainer`/`errorContainer`) in `Components.kt`; `SessionRow` with `LeftStripe(primary)` and warning on `Current`/`›`; `heightIn(min = touchTarget)` on dialog `TextButton`s; `Button` in `InlineApprovalRow` vs `FilledTonalButton` in `ApprovalCard`; spacing `lg` on the `TimelineNotice` icon; AMOLED tone drift (`06/10/1A/24` vs `05/0B/11/17`); `iconButton = 20.dp` vs spec; redundant `titleSmall.copy(SemiBold)` in `FullScreenDialog`.

## android/core/chat-ui

- `ToolPresentation.kt#withoutWorkspaceRoot` — `startsWith(prefix)` without a `/` boundary trims a neighbouring directory (`/ws2/a` with `/ws → 2/a`).
- `ToolPresentation.kt` — default `eval.timeout = 120` instead of 30; Regex compiled inside 6 functions per call; 140 lines of hand-rolled `ToolJsonParser` while kotlinx.serialization exists.
- `ChatToolCards.kt#DiffLinesView` — `lineNumbers?.getOrNull(rowIndex)` indexed by `rows` (with `Gap`) instead of `lines`.
- `ChatToolCards.kt` — `diffStatsOf`/`restPlain`/`insertHeaderBreaks` without `remember`; raw `DropdownMenuItem`; hardcoded `14.dp`/`48.dp`.
- `TurnDigest.kt` — double `buildToolPresentation` (first in `summarizeTurnDigest`, then `ToolExecutionCard`); manual red stripe via `drawBehind` + `RoundedCornerShape(0.dp)` instead of `LeftStripe` + `stripeAwareShape`.
- `ChatMessageCards.kt` — `startActivity(Intent.createChooser(...))` without `runCatching`; dead `thinkingDurationLabel(null)`; spacing `lg` on icons; raw `DropdownMenuItem`.
- `ChatComposerCore.kt` — spacing `lg` on the Close icon; hardcoded `22.dp`; dead `enabled && !cancelling`.
- `ModelPickerSheet.kt` — synchronous `SharedPreferences` read in composition; duplicate TalkBack `contentDescription` on the favourite button; `LaunchedEffect` scrolls on every search character; hardcoded `48.dp`.
- `ChatTurnFooter.kt` — footer clickable even when `detailSegments` is empty.
- `ChatModels.kt` — no `@Immutable` on `ChatMessage`/`ToolRun`/`ChatModelOption`/`ChatAttachment`; `isBenignSkip()` allocates two `listOf` per call.

## Legacy android/feature/* (reference only)

- `ChatViewModel.kt#startTool` — syntax error (unclosed paren in `ToolRun(...)`).
- `ProjectsViewModel.kt#refresh` — file I/O (`workspaces.projects()`) on the UI thread.
- `feature/chat/ChatToolCards.kt` & `SessionsScreen.kt` — Regex compiled per call (`TerminalToolLine`, `stripSnapshotHeaderF`) and duplicate `formatTokens`.

## Related chunk summaries

- `engine-review-chunk-02bc.md` (архив вне git)
- `engine-review-chunk-03.md` (архив вне git)
- `ui-review-chunk-04.md` (архив вне git)

## Architecture and pattern findings (cross-cutting review notes, 2026-12-25)

These are structural, not one-line bugs; each needs a scoped design pass before code.
User directive: record here and process like the rest of the deferred backlog
(small by orchestrator, medium by agents; large/conflict-prone -> ask).

### Architecture
- Split-brain between the new and legacy Android stacks: `agent-app`
  (aragent-engine/aragent-android) and `app` (`feature/*`/`core/nativebridge`) live side by
  side. Infrastructure (`RouterClient`, `RouterService`, `NativeLog`, `PythonProvisioning`,
  `RouterConfig`, `RouterCredentials`) is copied between them and already drifting
  (`@Volatile closed` only in agent-app/RouterClient; `RouterUrlGuard.DEFAULT_PORT = 8199`
  vs `RouterConfig.DEFAULT_PORT = 8299`).
- One-way IPC typing: `protocol.rs` + codegen `ProtocolDtos.kt` cover only incoming
  `*Params`; responses and events are untyped JSON parsed manually by string keys in
  `AgentChatViewModel`. Schema drift (`read.offset`, `eval.timeout`) is only caught at runtime.
- Blurred core/tool-detail boundary: `ports.rs` holds private todo/ast_edit types;
  `ToolContext` grew to 21 fields and hands `AskTool` a direct `cancel_slot` of the actor
  (a tool cancels the turn instead of returning an outcome); `lib.rs` in aragent-engine and
  aragent-android exposes internal modules via `pub mod`.
- Layers coupled through string parsing instead of types: the engine packs `bash.cwd` into
  a command string (`cd -- '...' && ...`) and `PiShellAdapter` parses it back via
  `parse_wrapped_cwd`; `BashAwarePolicy` and `runner.py` share no syntax contract, so
  IPython magics bypass policy.
- Backpressure mixed with sync I/O on a 2-thread Tokio runtime: in aragent-android one tiny
  pool hosts network streams, synchronous `std::fs` (store, workspace, stage_runner) and
  blocking `SyncSender::send` under the `ApprovalQueue`/`AskQueue` mutex; a client that stops
  draining events can paralyze the runtime.
- God-ViewModel with partial decomposition: `AgentChatViewModel` (~164 KB) still owns router
  lifecycle, polling, protocol parsing, prompt queue and chat state; extracted `DraftStore`,
  `RewindController`, `AskCoordinator` cover only the periphery.
- Dead weight in the mobile build: `pi-shell::minimizer` (disabled but compiled into the
  `.so`), 28 KB `prelude.py` dead host-bridge code parsed on every per-call eval, unused
  `eval_kernel/{session,types}.rs` methods.

### UI/UX architecture
- Business logic and rendering mixed in composables: `AgentChatScreen.kt` builds the turn
  projection (`buildTimelineRows`, `mergeConsecutiveThinking`, `summarizeTurn`), parses JSON
  todo and runs the ref-counted programmaticScrollCount scroll machine inside the UI tree;
  `ToolPresentation.kt` duplicates engine domain defaults and output formats.
- Two incompatible design-system versions in one `core/ui`: legacy `Aragent*Tokens`
  singletons and colored M3 fills (`errorContainer`/`secondaryContainer` in
  `Components.kt`/`StatusComponents.kt`) next to the new AMOLED style (`LeftStripe` +
  neutral surfaces). Screen files (`RouterScreen`, `ChatComposerCore`, `ChatMessageCards`,
  `TurnDigest`) mix old/new primitives (raw `DropdownMenuItem`, manual `drawBehind`,
  spacing tokens for icons).
- Compose stability/main-thread load: key models (`AgentChatUiState`, `ChatMessage`,
  `ToolRun`, `ChatModelOption`, `UiSession`) lack `@Immutable` and carry plain `List`/`Map`;
  `TurnDigest`/`ToolExecutionCard` call `buildToolPresentation` twice; `ModelPickerSheet`
  and `AgentChatScreen` read SharedPreferences/Keystore synchronously in composition.
- Interaction/a11y conflicts: `StreamingDock` detached from scroll state; `TableBlock`
  cell `SelectionContainer` conflicts with `.clickable` and the fullscreen dialog has no
  selection; duplicate focus/contentDescription zones in `TodoFloatingBar` and
  `ModelPickerRow`; `ChatTurnFooter` clickability ignores empty details.

### Patterns and design
- OCP violation around the tool set: despite `trait Tool` + `ToolRegistry`, tool lists are
  hardcoded in `PolicyConfig`/`ToolPolicy`, `ToolPresentation.kt`, `ChatToolCards.kt`
  (`toolIconFor`) and `TurnDigest.kt`.
- Stringly-typed state and text heuristics: roles, statuses, attachment kinds, theme and
  error codes are strings (`role`, `status`, `kind`, `themeMode`, `errorCode`);
  `ToolRun.isBenignSkip()` and `summarizeTurn` recover semantics from error substrings
  instead of typed enums.
- Hand-rolled parsers/local duplicates where primitives exist: 140-line `ToolJsonParser` in
  `ToolPresentation.kt` with kotlinx.serialization available; 450-line hand-written Python
  tokenizer in `aragent-android/policy.rs`; double `ChunkEnvelope`->`Value` wrapper in
  `router/sse/framing.rs`; duplicate `ApprovalQueue`/`AskQueue`, `CellCollector`/`BoundedText`,
  `formatSessionSize`/`formatSessionBytes`/`formatTokens`, `parcel_cost`, `runner_hash`.
- Asymmetric contracts and duplicated work: `Tool::validate`/`Tool::execute` parse the same
  `Value` twice in all 13 tools; `todo.rs` requires an explicit target for block/unblock but
  silently applies done/drop/rm to the whole plan without one; `MarkdownParser`,
  `ToolPresentation`, `StatusComponents` and `pi-shell/policy.rs` compile Regex inside hot
  calls instead of static/cached values.
