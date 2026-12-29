---
title: "Deferred implementation plan (Waves A-C, post-Gate 0)"
kind: archive
status: superseded
date: 2026-12-25
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "Waves A-C execution record closed; forward plan is the unified plan"
domain: cross-platform
---

# Deferred implementation plan (Waves A-C, post-Gate 0)
> Forward plan: `docs/status/unified-continuation-plan.md`. This file remains the Waves A–C execution record (referenced by implementation §14 and the registries); its 2026-12-25 inputs now live under `docs/archive/`.
> **Superseded snapshot (2026-12-28):** PR 2.4/2.5 sections below predate closure `52121037351`/`52253693488` recorded in the unified plan; PR-L/PR-D and packages 1-9 live only in the unified plan, master plan and audit docs. Read status claims here as historical.

Inputs: `docs/archive/consolidated-audit-and-research.md` (§10 authoritative at the time),
`docs/archive/large-work-plan.md` ("Decisions (2026-12-25)"),
`docs/status/review-registry.md`,
`docs/architecture/minimal-agent-router-implementation.md` §14.
Authored by PlannerGlobalPlan, reconciled against HEAD
`23081d4b3cc32fc2d2ee02a66d6d5aa0da7e06d1` (2026-12-25), updated after two
self-review passes (first REQUEST-CHANGES findings applied, final APPROVE).
Latest pushed HEAD is `55ae12ff61` (Wave 0–1 tail batch, 2026-12-27); the
UI alignment batch `e15c346c` and formatter/CI style commits are below it
(see §Current status and `unified-continuation-plan.md`). The prior pushed green
`51844d52` (DataStore test import fix) sat on top of `04363151` (docs
status), `c9c2ba87` (docs/C8 audit), `7306be09` (C4b review fixes),
`7a98f440` (C4b) and `bbe346d8` (L10b remainder), on top of `67afa32c`;
includes UI conformance batch, CI lint, C4b DataStore/UI seam and docs.
Gate 0 was closed at `443716d25db911ce93e9f0d581aea82e102c0a12`. User
decisions (2026-12-26): C1c 1.1A/1.2-no-alias/1.3A/1.4B/1.5A, C1d
2.1A/2.2A/2.3A/2.4A, C1b-2 `similar` approved as separate short package,
D2=A final, D3=C final. No local
`cargo`/`gradle`/`kotlinc` builds on Termux; local formatter checks only
for Rust (`rustfmt --check` touched `.rs`), plus static checks (`git diff
--check`, `py_compile`, DTO/docs checks). Linters (`clippy`, `ktlint`,
`detekt`, Android lint) run report-only (`continue-on-error`) in
`android-apk.yml`; `.editorconfig` pins ktlint to `intellij_idea` (Rust
tabs, Markdown trailing spaces preserved). Local ktlint uses
`ktlint_code_style = intellij_idea` and exits 0 on the Android tree.

## Current status (2026-12-27, pushed through `76021cbe`; CI green)

> **Update 2026-12-27 (later):** локальные коммиты PR 2.3 v1
> (`bd3870a9`, `d444a7206f`, `c9a759b8c5`) присутствуют на `main`,
> review/push pending. Полный порт hashline OMP TS 18.1.5 (Option B,
> `pi-ast`) и UI polish — in progress, не landed. См.
> `omp-hashline-reuse-decision.md`, `unified-continuation-plan.md`.
> Пункты «Open/deferred» про `apply_patch {input}/{patch}` и `N notes`
> закрыты: D6 решён/реализован в PR 2.3; `notes` удалены из UI
> (QA 2026-12-27).
> **PR 2.4 update (2026-12-27):** реализован локально
> `cb93ba5d..665ef4ecee` (HookPipeline split, TTSR, StagingStore D7,
> compaction guard/`fast_model`, hashline tails); final review +
> exact-SHA CI pending, run-id не записан. Waves A–C ниже не менялись.
> **PR 2.5 update (2026-12-27):** реализован `631e69ba..80c6350e`
> (SnapshotStore+мингтинг, GitPort+`git` tool+checkpoint hook,
> SessionMeta, native git ELF/D83, gix 0.91); все пакеты одобрены
> ревью, exact-SHA CI pending на HEAD. Отложено внутри скоупа:
> undo-лог вне Git, сетевые git-операции через ELF + Keystore-токены.

- **UI alignment batch `e15c346c`**: flat tool bodies/straight rails,
  thinking italic/preview/height and streaming footer/context/todo
  status fixes, Ask hint/drafts/IME and ModelPicker insets, diff
  line-numbering/apply_patch Add parsing, staged ast_edit accent,
  header normalization/localization/viewer gating, digest auto-expand
  and multi-file diffs default expanded; tests and review verdicts in
  `review-registry.md`. Exact-SHA `e15c346c` green on the pre-merge
  Android APK workflow `51998238756` (APK artifact
  `~/apk/agent-e15c346c/agent-app-release.apk`, sha256
  `21fa5f18fe031fa70eaafea42ff6171bad65688c2ae0b868dab1b56e7e74f979`).
- **Formatter/style and CI consolidation**: nightly rustfmt on
  `crates/aragent-engine/{diff.rs,engine.rs,tools/apply_patch.rs}`
  (`52cb0c5b`), `.editorconfig` (`e8089452`, refined `71868ec3`), and the
  duplicate `agent-ci.yml` merged into `android-apk.yml` (`6d960ad1`,
  `3610ec69`) so one CI runs on `main`; `76021cbe` fixes README/
  versions.env references. Single-workspace `android-apk.yml` run for
  `76021cbe` succeeded (`52000307986`); docs-lint `52000308009` success;
  APK `~/apk/agent-76021cbe/agent-app-release.apk` (55,008,601 B, sha256
  `d4891f424c8084902f83763f8907bff158ed03e3b444534db545eb0309752c35`
  verified against `.sha256` sidecar).
- **Prior pushed green `51844d52`**: Aragent CI `51980549124` success,
  Android APK `51980549151` success, docs-lint `51980027641` success on
  `04363151`; APK artifact `~/apk/agent-51844d52/agent-app-release.apk`
  (54,989,937 B, sha256 `a4c52ca30e93161a76ce3339b3580466311e41e8f544b493597d7b94d7fc932d`
  verified against `.sha256` sidecar). Prior pushed green `67afa32c`
  (CI `51965494154`, APK `51965494132`, docs-lint `51965494139`).
- **Pushed batch `67afa32c..51844d52`**: `bfd0e357` docs UI batch,
  `e6e46d37` Ask option row, `3f5261c7` stripe primitive unification,
  `3fe7275f` details facts, `38a75d78` LeftStripe inset, `0a36edd1` Ask
  spacing, `fdd975a2` agent text bare block, `dabab6af` Kotlin lint CI,
  `95183004` ktlint jar, `ee869016` approval preview block stack,
  `ef5e8fc5` Ask label tests, `61e74085` cache bump, `171dadd7` read
  header/approval/staged rail fixes, `bbe346d8` L10b remainder (registry
  facets, diff sourceIndex/dynamic gutter, regex hoists, glob schema,
  formatTokens dedup; `RevL10bRemainder` APPROVE), `7a98f440` C4b
  DataStore/seam, `7306be09` C4b review fixes, `c9c2ba87` docs sync + C8
  audit, `04363151` review/status docs, `51844d52` DataStore test import
  fix. CI for `04363151` failed on obsolete test imports; fixed in
  `51844d52`. All review verdicts in `review-registry.md`.
- **C4b (implemented, APPROVE-WITH-NITS, pushed)**: `7a98f440` landed and
  `7306be09` addressed `RevC4bUiDataStore` findings (P0 test import, P1
  model-picker persistence across sheet dismissal, P2 async key generation
  fence + credential memory/disk ordering, P2 DataStore corruption
  handlers + IO guards); delta re-review APPROVE-WITH-NITS. P3 migration
  integration test remains a residual without Robolectric/instrumentation
  dependency; device upgrade QA still required. User approved `androidx.datastore:datastore-preferences:1.3.0`;
  process-level `AragentApplication` runtime owner, sealed `AppDestination`,
  DataStore migration for last-session/model-picker/encrypted router keys,
  async `AgentRuntime` secret/session methods. Multi-process constraint:
  DataStore is read/written **only by the UI process**; `:server`/`:router`
  must receive config/credentials via IPC/args and never open DataStore.
  Reviewed; CI/APK green on `51844d52`.
- **C8 closed**: code audit at `171dadd7` found no remaining dead eval-kernel
  API beyond two unused helpers (`staged_runner_path` in `kernel.rs`,
  `session_mode()` accessor in `port.rs`), removed in `c9c2ba87`; retained `KernelFrame.execution_count` (runner wire),
  `EvalLanguage`/`is_alive`/`pid`/`stderr_tail` (production/tests). L11b
  remains pending.
- **Resolved L10b choices**: glob `hidden` default **true** kept and schema
  clarified (`glob.rs`), eval timeout already 30, minimal content-facet
  migration approved, `formatTokens` dedup done, `formatSizeKb` left as-is.
- **Open/deferred decisions**: legacy `feature/chat` tool-row migration
  (deferred); C4b multi-process boundary and RouterCredentials migration
  validation; L11b/C1b-2c. **Closed (2026-12-27):** diff stripe tokens
  used since `e15c346c` (`diffAdded`/`diffRemoved` 3dp rails + tint,
  `errorRail` red); D6 `apply_patch {input}` + `patch` alias decided and
  landed in PR 2.3; `N notes` removed from read header per QA.

## Batch status (historical 2026-12-26, HEAD `242c61b7` + docs)

- **Landed and pushed through `fb7d0838`**:
  - C1a Rust P1 `4e8f6c29` (`RevWaveC1aRust` APPROVE); L9a
    `85acf16a`/`69fdac0b`/`3fddddd6` (`RevWaveCL9a` APPROVE-WITH-NITS).
  - Exact-SHA `fb7d0838`: Aragent CI `51822719423` success (including
    Rust fmt/clippy job), Android APK `51822719413` success, docs-lint
    `51822719496` success; APK `~/apk/agent-fb7d0838/` verified
    (54,736,350 B, sha256 `cdc0b013…391ffd`).
- **Pushed through `83f7addd` (CI green)**: L9b `56637637`
  (`RevWaveCL9b` APPROVE: TurnDigest cancelled stripes via intrinsic
  `LeftStripe` overlay, InlineApprovalRow OutlinedButton/FilledTonalButton
  parity; device intrinsic visual QA pending). Exact-SHA `83f7addd`:
  Aragent CI `51824098674` success, Android APK `51824098709` success,
  docs-lint `51824098654` success.
- **Landed and pushed through `7cf35f6b` (CI/APK verified)**:
  - C1b-1 `4f31493b` + `6d921196` + `776e194c` — `RevWaveC1b1`
    APPROVE after P0 fix (manual `ToolPolicy::Clone` config snapshot
    because `RwLock` is not `Clone`; unused re-export removed; KDoc fixed):
    `PolicyConfig { default, overrides }` under `RwLock`, unknown-tool
    Deny preserved; `Todo*` → `todo.rs`, `StagedAstEdit*` →
    `tools/ast_edit.rs`, `ToolProgressBuffer` engine-local, dead
    `ToolContext` fields removed; `HistoryEntry { seq, parent_seq, message }`
    merged history path; `SESSION_HEADER_VERSION = 2` single bump
    (v1 parseable display only, rejected by validate); `lib.rs` modules
    `pub(crate)` with public re-exports. Residual: `ModelRequest.messages`
    deliberately stays materialized `Cow<[Message]>` (deferred conversion);
    per-step owned vector replaces zero-clone borrow.
  - L10b Slice A `a509e167` + `7dbb6484` — `RevWaveCL10b` APPROVE after
    icon-mapping test coverage: pure internal `ToolRendererRegistry`
    (`iconKind`/`bodyKind`/`commandMode`/digest bucket/failure target/
    header flags) drives ChatToolCards, TurnDigest, context wrappers;
    exact lowercase full-name lookup with generic fallback, `xd://` and
    uppercase behavior preserved, ChatToolCards/TurnDigest name-switch
    dispatch removed; content synthesis `when`s and legacy `feature/chat`
    untouched; `ToolRendererRegistryTest` pins table, fallback, digest
    gates, headers, grouped label, every icon branch.
  - Exact-SHA `7cf35f6b` (docs commit on top): Aragent CI `51826045879`
    success (all 7 jobs incl. Rust fmt/clippy, host tests, Android JVM),
    Android APK `51826045909` success (all 7 jobs), docs-lint
    `51826045865` success; APK `~/apk/agent-7cf35f6b/` verified
    (54,737,514 B, sha256
    `d2c217809219002ee67ddf311c35edaa864027c68bd1731f581dae493e4df42f`,
    sidecar matched; native libs + `python314.zip` present).
- **Pushed through `8e36be0b` (CI/APK verified; intermediate failures fixed)**:
  - C1c WorkspaceManager `ec7ba5f6` + brace fix `76521891` —
    `RevWaveC1cWorkspace` APPROVE after P0 unclosed trait brace fixed:
    canonical absolute workspace ids with strict registered-root allowlist,
    create missing/empty/`"default"` writes canonical `workspace_id` into
    header, open rejects legacy `"default"`, backend-only (no Kotlin
    changes), bounded 4-bundle LRU with active pinning and disposal
    outside lock, close-then-fail accepted; actor wired to bundle
    workspace/shell/file_search/eval kernel; absent-resolver fallback
    preserves prior behavior; engine/manager tests cover switching, allowlist,
    LRU, dispose fan-out, corrupt-open bypass.
  - C1b-2b `similar` diff `abacbb53` + `85362732` + `9e8d257b` —
    `RevWaveC1b2Similar` APPROVE-WITH-NITS (threshold comment fixed and
    lock edge added): `similar = "3.2.0"` lock edge, bounded Myers middle
    replaces LCS/zip, DiffOp/public formats preserved, golden tests for
    identity, insert/delete/replace, unequal Replace, repeated middle,
    CRLF, caps, large shift, details. Documented trade: bounded Myers is
    non-minimal on hard inputs (>256-edit heuristic threshold); RawMyers
    rejected to bound pathological work.
  - D2 final `8a2125ec` — `RevWaveD2Final` APPROVE: Rust/Python tabular
    denied-magic rules (pip/run/load line, bash/writefile cell), behavior
    and hint unchanged, token-aware multiline handling untouched, parity
    tests added. D3=C final baseline already in A7; briefs approved.
  - C1d ModelSeams `ca4527dc` — `RevWaveC1dSeams` APPROVE-WITH-NITS:
    defaulted `ModelGateway::complete_oneshot`, compaction first caller;
    optional `thinking_level`/`max_output_tokens` on ModelRequest and
    additive prompt params, bounded trimmed non-empty ≤64 no-control
    `Option<String>` and nonzero max, wire `reasoning_effort` +
    `max_completion_tokens` only when Some, `None` byte-identical,
    queue/steer propagation, provider 400 non-retry (InvalidRequest ends
    failed after 1 call), DTO regen checked, legacy `btw` excluded.
    Residual P3: queued-prompt integration coverage shallow; a few long
    lines (report-only fmt).
  - Diff hunk ellipsis `ced693d5` + cap/dedupe fix `3c861e24` —
    `RevWaveDiffEllipsis` APPROVE after P2 fixes: numbered diff emits `…`
    between non-adjacent hunks, plain preview separates change runs,
    plain cap counts changed lines only (no dangling separator),
    Android embedded/as_edit diff parsing treats `…` as Context and
    dedupes it; golden + ToolPresentation tests.
  - Journal durability `54a24a4f` + comment `8e36be0b` —
    `RevWaveJournalFlush` APPROVE-WITH-NITS→APPROVE: `tokio::fs::File`
    queued writes could be read before completion; `append` now awaits
    `AsyncWriteExt::flush` (write completion, no fsync) and rolls back on
    error; regression test `append_is_in_page_cache_before_returning`.
    This fixed intermittent store test failures (`rewind...`,
    `tool_call...`, `typed_container...`) seen on earlier SHAs; first APK
    attempt failed only known flaky
    `aragent::task_process_kill::sigkill_after_admission_abandons_once_and_does_not_reexecute`,
    rerun passed.
  - Exact-SHA `8e36be0b`: Aragent CI `51913980432` success (all jobs
    incl. Rust fmt/clippy, host tests, Android JVM); Android APK
    `51913980479` success on attempt 2; APK `~/apk/agent-8e36be0b/`
    verified (54,801,098 B, sha256
    `650c39931adf7300b50d7b68f538bd0eba43414bf57e1e02343dbdaae686d889`,
    sidecar matched; native libs + `python314.zip` present).
- **Pushed and verified through `492f340d` (CI/APK green)**:
  - Exact-SHA `492f340d`: Aragent CI `51916108447` success (all jobs
    incl. Rust fmt/clippy, host tests, Android JVM); Android APK
    `51916108458` success; docs-lint `51916108495` success; APK
    `~/apk/agent-492f340d/` verified (54,802,462 B, sha256
    `f44fa5fd8c300b6807917ca897947642de21d46733d5267de77398ec7754d916`,
    sidecar matched). Contains reviewed C1b-2a `bf6c99f4`/`80787d16`,
    C8/L11a `c6559ec5`, C4 `a7ab840b` (verdicts below) plus docs.
- **Reviewed and pushed later (CI/APK verified through `492f340d`/`67afa32c`; historical batch list)**:
  - C6 L9 design-system `8fbea7c5` — `RevWaveC6` APPROVE:
    `stripeAwareShape` moved verbatim to core.ui `Components.kt` with
    all callers/imports updated and orphan imports removed; unused tinted
    `toolPendingBg`/`toolSuccessBg`/`toolErrorBg` removed (zero refs);
    Router busy dot uses `statusColors.warning` (working/warning
    semantics); exact-value token reads (xs=4dp, sm=8dp, iconSmMd=16dp);
    provider KDoc documents sole Local*Tokens inventory; legacy compat
    fields/globals untouched; local-only validation, device visual QA
    still pending.
  - C8 eval-kernel dead items `06e25083` — `RevWaveC8EvalDead` APPROVE:
    removed `KernelExecuteResult.stdin_requested` (always false/unread),
    write-only `execution_count`, unreachable `EvalError::UnknownLanguage`
    and match arm; `KernelFrame.execution_count` retained for runner wire;
    exhaustive wildcard arms preserved; frozen pi-agent untouched.
  - C2 Typed IPC `46661fb1` + fix `3b69663a` — `RevWaveC2`
    APPROVE after P0–P2 fixes: typed `*Result` structs + `result_value()`,
    engine dispatch fully migrated, generator emits results/sealed DTOs/
    enums and zero-field `object`s, Kotlin typed decode for session/
    snapshot/turn/queue/models with old parse helpers removed; generator
    marks `SessionSnapshot.timeline` with tolerant
    `TimelineItemListSerializer` (unknown/future kinds skip per row; one
    regression test covers known+unknown mix); explicit decode type args
    fixed in `ProtocolDtosTest`. Residuals: legacy models.list alias
    tolerance dropped, unknown timeline rows skip silently (old path
    logged); live-event path migrated to generated `AgentEvent` in
    Wave 1 closeout (2026-12-27, see `unified-continuation-plan.md`).

- **Previously reviewed locally, now pushed in `492f340d`**:
  - C1b-2a summarize/OCP seam `bf6c99f4` + `80787d16` —
    `RevWaveC1b2a` APPROVE-WITH-NITS after P3 test fix: defaulted
    object-safe `Tool::summarize` (no private ports types), `args.rs`
    delegates via shared registry with unknown-name fallback, all 12
    overrides preserve former format/caps (160/2000), characterization
    test pins 20 cases + caps+boundaries; wire/policy untouched. Generic
    `TypedTool` split to tracked **C1b-2c DEFERRED** (plan amended) due
    D4/B1 closed schemas + per-tool helpers; requires separate brief.
  - C8/L11a decoded attachment cache `c6559ec5` — `RevWaveC8L11a`
    APPROVE-WITH-NITS: cache entries invalidate after `MODEL_CACHE_TTL`,
    prune expired then evict one oldest at bound 16 (existing-key
    overwrite safe, failures uncached), tests for expiry/eviction;
    image_cache already TTL+bounded; SSE helpers intentionally divergent
    (no unsafe dedup); eval_kernel dead items (`stdin_requested`,
    `execution_count`, `EvalError::UnknownLanguage`) identified but
    blocked on `kernel.rs`/`port.rs` (not edited).
  - C4 chat-ui stability `a7ab840b` — `RevWaveC4` APPROVE-WITH-NITS:
    digest reuses gated `ToolPresentation`s via internal
    `LocalToolPresentations` (blank ids skipped, running-shell gates
    fallback, caller labels); `diffStats`/`showsProposed`/digest labels
    remembered; missing `@Immutable` annotations added with audited
    immutable producers, `GrepFileGroup.matches` copies builder list;
    test for gated reuse; no UI grammar/string/wire change.
  - C3 thin ViewModel `369de2b1` + fixes `a471a60c`/`242c61b7` —
    `RevWaveC3` REQUEST-CHANGES→APPROVE-WITH-NITS: extracted
    `RouterSessionController`, `ProtocolEventDecoder`, `ChatStateReducer`,
    `TimelineProjector` (incl. rows grouping), `ChatScrollPolicy` +
    `ProgrammaticScrollGuard`; public VM API preserved; fixes corrected
    `kotlinx.serialization.json.decodeFromJsonElement` import, Rust
    `EmptyResult {}` literal, and TimelineProjectorTest timestamp (15L) +
    clock-fallback case. Nits: unused `RouterSessionController.applyModels`,
    hardcoded responseError log tag, device visual QA pending.
- **Planner output (historical; implemented through `171dadd7`)**:
  - `PlanChatContainers` delivered a phased typed-container plan (policy
    `ToolBlockPolicy`/`BlockContentPolicy`, shared `BlockContainers`/
    `ScrollableBlockBody`/`BlockViewerButton`, nested `ThresholdScrollGate`
    move, in-place wrap/scroll, bash one-line clipped header + expanded
    Input sub-block, viewer threshold). User answered: **scope all chat
    blocks**, viewer only near comfortable-reading threshold (~200 rows
    for vertical, always for horizontal). Implementation and remaining
    gaps — `chat-containers-unification.md` §2.

## Goal and non-goals

Goal: pass Gate 0 on exact-SHA CI/APK, then execute Wave A (system tails),
Wave B (D1 B+, D4 strict v1, D2/D3 temporary baselines), Wave C (corrected
refactor graph with six extension seams) as bounded single-owner packages
with reviewer gates.

Non-goals: adding new dependencies/crates without explicit approval; local
builds; deleting/merging the legacy stack; implementing final D2/D3 approval
modes before their separate briefs are approved; treating the external
architecture proposal as already validated.

## Gate 0 — DONE (closed at `443716d2`)

Verified state:
- `main == origin/main` at `443716d25db911ce93e9f0d581aea82e102c0a12`;
  the Gate 0 closeout commit records §14, review-registry, consolidated,
  README index, and this plan.
- Exact-SHA Aragent CI run `51802684050` for `443716d2` is **success**
  (all jobs green, including Build Aragent APK).
- Android APK workflow run `51802683994` for `443716d2` is **success**
  (all jobs green, including Build Aragent APK).
- APK downloaded from `51802684050` (`-n agent-apk`) to
  `~/apk/agent-443716d2/`: `agent-app-release.apk`, 54,756,642 bytes,
  sha256 `6b820da95d60acfe8122f8ca3ee30f8434d68c009b38858d6c2b1f577d4f5aa3`
  matches sidecar; manifest and `lib/arm64-v8a/{libaragent_android,
  libaragent_py, libaragent_qjs, librouter}.so` + `assets/python314.zip`
  verified.
- Earlier runs for `23081d4b` (`51802373345`, `51802373373`) were superseded;
  fix commits after `c914213a`: `05493691` (engine stream delta/schema test),
  `1cb12b38` (UI non-boolean status), `19803166` (booleanOrNull import),
  `7857cde3` (pi-shell notified pin), `7f9fa87e` (SSE tool-call wire structs),
  `db57deb6`/`fa643856`/`23081d4b` docs, `443716d2` (multi-thread gate tests).
- Gate 0 code/CI/APK conditions are satisfied; §14, registry, consolidated,
  this plan and README were committed/pushed and docs-lint confirmed them.
  Later batches are tracked in Batch status above.

## Process gates (every package)

- One owner per package; edits only listed files. Shared files
  (`ports.rs`, `protocol.rs`, `args.rs`, `engine.rs`, `kernel.rs`,
  `AgentChatViewModel.kt`, `ChatToolCards.kt`, `ToolPresentation.kt`,
  `TurnDigest.kt`, §14, review-registry) are strictly sequential.
- Light validation only: `git diff --check`, `rustfmt` on touched `.rs`,
  `python3 scripts/gen-protocol-dto.py --check`; compilation/tests via CI.
- Double pass own diff (PASS 1 compile/API, PASS 2 behavior/edges), then
  independent reviewer on exact file/commit range; exact-range approval
  before push; no push without user approval.
- Two-pass scout before each deferred stream.
- End each package with a §14 entry and review-registry status update.

## Wave A — system tails and temporary baselines (A0–A7 DONE)

### A0. Bridge follow-ups + parcel_cost de-duplication — DONE (`9e496bc4`, `34f931c4`, `04cbf42b`)
- Files: `crates/aragent-android/src/bridge.rs`,
  `crates/aragent-engine/src/engine.rs`,
  `crates/aragent-engine/src/protocol.rs`,
  `crates/aragent-engine/src/domain.rs`,
  `android/agent-app/src/main/kotlin/dev/aragent/agent/AgentChatViewModel.kt`,
  tests (`ViewModelContractTest.kt`, `bridge.rs:274-280`).
- Changes: priority/reserved capacity for `ApprovalRequested`/`AskRequested`/
  `TurnFinished` (keep `bridge.overflow` semantics); bound the
  `session.status` probe timeout while holding `sessionBusy`; explicit
  active/match flag from engine for mismatch vs idle; liveness only for
  post-`applyEvents` accepted events. Export a general engine helper for
  parcel cost (existing `json_string_utf16_units` is private at
  `domain.rs:774-788`; `snapshot_parcel_cost` is `pub(crate)` at `:798`) and
  replace duplicate `bridge.rs#parcel_cost` (`:89-100`); document/verify
  behavior change: bridge currently counts BS/FF conservatively as 6
  (`bridge.rs:89-100`) while engine counts them as 2 (`domain.rs:774-788`);
  confirm budget safety and add tests for the difference.
- Acceptance: bridge tests for full-channel control admission/ordering;
  UI resync tests; parcel-cost parity/budget tests; CI green.
- Order: before B1 (shared `protocol.rs`/`engine.rs`). Risk: channel
  semantics vs Kotlin `EventBatch`; Binder batch cap.

### A1. Split prelude (do not delete) — DONE (`be01293d`, `ca641406`), superseded by Q4
- **Current state (Q4, 2026-12-27):** `prelude_bridge.py` and
  `PI_TOOL_BRIDGE_URL` plumbing were removed; the eval runner is pure
  Python and `prelude_core.py` is the only prelude shipped. The historical
  A1 split below is retained for traceability.
- Files: `crates/aragent-android/src/eval_kernel/runners/prelude.py` →
  new `prelude_core.py` + `prelude_bridge.py` (bridge file later deleted);
  `crates/aragent-android/src/eval_kernel/languages.rs` (`PY_PRELUDE_CORE`/
  `PY_PRELUDE_BRIDGE`, `BRIDGE_URL_ENV`, `bridge_prelude_enabled`,
  `ScriptAssets`); `eval_kernel/kernel.rs` (`build_child_env`, startup
  `run_startup(..., env)` calls); `eval_kernel/port.rs`
  (`bridge_extra_env`/`host_bridge_env`, `KernelSpawn.extra_env`,
  per-cell env); `runner.py:887` env allowlist (unchanged); eval tests.
- Changes: core always loaded (`display`, endpoint-free local helpers, and
  minimal unavailable-fallbacks for bridge-dependent names so no helper
  name is ever missing); bridge helpers (`tool`, `completion`, `agent`,
  `_bridge_call`, `_concurrency_limit`, `_Budget`/`budget`) loaded only when
  `PI_TOOL_BRIDGE_URL` is present and non-blank. Endpoint-free helpers (`env`,
  local read/write/output, URI/path resolution, `parallel`/`pipeline`, `log`,
  `phase`) stay in core because they do not use the host bridge on Android
  and moving them would regress cold cells with `NameError`. Kernel spawn
  uses `.env_clear().envs(&env)` with `extra_env` merged at `kernel.rs`
  (`build_child_env`); host propagation forwards only `PI_TOOL_BRIDGE_URL`
  through `port.rs` `bridge_extra_env`/`host_bridge_env` (runner allowlist
  alone is insufficient), and startup executions receive the merged child
  env so the runner does not strip the managed key before prelude execution.
  Runtime tests cover merged-env propagation, startup env visibility, and
  present/absent/blank gating; runtime decision, not compile-time.
- Acceptance: cold-start parses only core; bridge loads when env set and not
  otherwise; no missing-helper regressions; env propagation test green.
- Order: before A7 (prelude read helper) and C8 (prelude references). Risk:
  init order and `_omp_display` injection; host env propagation is now
  implemented and covered by runtime tests (`bridge_extra_env`/startup env).

### A2. Eval kernel bounded channel + teardown — DONE (`41abe62b`, `35911958`)
- Files: `eval_kernel/kernel.rs` (`mpsc::unbounded_channel` `:185`,
  `shutdown` `:465-515`, `read_frames`/`drain_stderr`), `eval_kernel/port.rs`
  (`ensure_sweeper` `:200-213`, `dispose_all` `:288-292`),
  `eval_kernel/session.rs`.
- Changes: bounded frame channel with explicit overflow error path; abort
  reader/stderr_drain in `shutdown()`; stop sweeper on `dispose_all`; tests
  for overflow, repeated shutdown, sweeper stop.
- Order: after A1 one owner (shared `kernel.rs`/`languages.rs`; not parallel).

### A3. Move sync std::fs to spawn_blocking — DONE (`26bc6df4`; workspace part in A7)
- Files: `crates/aragent-android/src/store.rs` (`create` `:347`, `delete`
  `:372`, `fork` `:418`), `workspace.rs` (`write_text` `:360` /
  `resolve_new_file` `:125`), `eval_kernel/kernel.rs:112` +
  `eval_kernel/languages.rs:59` (`stage_runner`).
- Changes: wrap sync bodies in `spawn_blocking`, map blocking errors,
  preserve lock scope (no guards across `.await`), keep diagnostics.
- Acceptance: CI tests green; no sync fs on listed async paths.
- Order: after A2 on shared kernel/languages files.

### A4. L6 typed cwd — DONE (`135a974e`)
- Files: `crates/aragent-engine/src/ports.rs` (Shell trait),
  `args.rs:151-170` (`bash_command_with_cwd` + tests),
  `tools/bash.rs:76,93`, `crates/aragent-android/src/shell.rs:157-180,219-300`
  (`parse_wrapped_cwd` removal), Shell test doubles in `engine.rs`.
- Changes: typed `cwd` field on Shell request; `BashTool` passes cwd; adapter
  validates via `ContainedRoot::resolve_cwd`; delete reverse parsing.
- Acceptance: cwd/containment tests; no `parse_wrapped_cwd`.
- Order: sequential with B1 (shared `ports.rs`/`args.rs`); A4 → B1.

### A6. D2 baseline — DONE and FINAL (Option A, approved 2026-12-26; `5b724aec`, `3adfceac`, `78456e91`, `86a0dd3e`)
- Files: `crates/aragent-android/src/policy.rs` (token-based
  `rejected_eval_magic` at `:933-958`; parity tests `:1204`),
  `eval_kernel/runners/runner.py` (`transform_cell` raw-line scanner
  `:273-373`; magic registry `:273-525`).
- Changes: keep full Deny on Android for shell/file magics + explicit model
  hint to use `bash`; port token-aware `_magic_line_indices` only into
  `runner.py#transform_cell`, which is the raw physical-line scanner with
  multiline-string corruption risk. `policy.rs` is already token-based
  (`Tok::Str` in `rejected_eval_magic`) and must NOT be described as a raw
  scanner; keep its token logic and add parity tests for multiline-string
  fixtures. Keep rules tabular for future approval modes; do not open
  `%pip`/`%load`/`%run`/`%%writefile`.
- Acceptance: magic cells refused with hint; multiline-string fixtures not
  mis-scanned; policy/eval tests green.
- Risk: runner/policy scanner divergence; coordinate with A1 on runner.py
  (shared-file order A1 → A6).

### A7. D3 compatibility bridge — DONE and FINAL (Option C, approved 2026-12-26; `e7f2b302`, `348b5742`, `fc2f80f7`)
- Files: `crates/aragent-engine/src/tools/read.rs` (`:24-45`),
  `crates/aragent-engine/src/ports.rs` (`Workspace::read_text` currently
  `offset: Option<usize>` at `:145-146`),
  `crates/aragent-engine/src/args.rs` (`optional_usize` rejects negatives at
  `:56`), `crates/aragent-engine/src/engine.rs` (`MemoryWorkspace`
  `:3125-3145`; `Workspace` test doubles `:3126,5910,7536`),
  `crates/aragent-engine/src/tools/eval.rs:273` (Workspace test double),
  `crates/aragent-android/src/workspace.rs:270-290`,
  `android/core/chat-ui/src/main/kotlin/dev/aragent/core/chatui/ToolPresentation.kt:2046-2055`,
  `prelude_core.py` read helper (after A1), tests.
- Changes: strictly 1-based; `0` is an error; negative offset without limit
  means tail (requires Workspace trait + args parsing support, not just
  read tool); accept `path:10-20` inline selector compatible with prelude
  (define grammar/conflict rules: selector vs explicit offset/limit, and
  colon-containing paths; prelude currently only builds selectors for
  delegated URLs at `:142-149`); sync schema/`MemoryWorkspace`/
  `ToolPresentation`; frozen pi-agent untouched (document residual).
- Resolved semantics: negative offset with explicit `limit` errors; inline
  selectors conflict with explicit offset/limit; selector grammar is
  `path:N`, `path:N-M`, `path:N-`, `path:-N`; colon paths remain literal
  unless suffix matches the grammar; negative tail display renders
  `path:-N`; prelude matches `\n`-only segments and beyond-EOF messages.
- Order: strictly before B1 (shared `tools/read.rs`, `ports.rs`, `args.rs`),
  after A1; shared-file order `ports.rs` A4 → A7 → B1, `prelude_core.py`
  A1 → A7.

## Wave B — decided packages and briefs

### B1. D4 strict v1 — DONE `687d4fc3`, `RevWaveB1` APPROVE-WITH-NITS (all 14 current tools closed)
- Files: `protocol.rs` (`#[serde(deny_unknown_fields)]` on `CommandEnvelope`
  and all `*Params`), `crates/aragent-engine/src/domain.rs` (nested wire
  structs `Attachment` at `:159`, `AskAnswer` at `:495`),
  `ports.rs` (remove default `Tool::validate -> Ok(())` `:640-642`; update
  compile-driven test/fake `Tool` implementations too, not only
  `tools/mod.rs`), `args.rs` (`ensure_only_keys` `:367-375` names accepted
  keys), all `tools/*.rs` (add `additionalProperties:false` to `ast_grep`,
  `bash`, `edit`, `glob`, `grep`, `read`, `todo`, `write`; close nested
  objects), engine tests, `tools/mod.rs` registry tests.
- Exact tests: unknown field on envelope and every `*Params`; typo
  `sessionId` on `turn.cancel`/`queue.list`/`queue.drop`; registry asserts all
  current schemas closed (14 tools after `apply_patch`) and every tool rejects
  unknown keys listing accepted keys; compile catches missing `validate`;
  `gen-protocol-dto.py --check`.
- Non-goals: no OMP drop-and-proceed; no frozen pi-agent changes.
- Order: after A0, A4, A7. Shared-file order: `domain.rs`
  A0 → B1 → C1a → C1b → C2. Risk: intentional breaking v1 (no out-of-tree
  client evidenced; document).

### B2. D1 B+ router bridge extraction + CI cleanup — DONE (`e41fce3b`, `34f931c4`)
- New module `android/core/router-bridge/`: move canonical agent-app
  `RouterClient`/`RouterService`/`RouterIpc`/`RouterJni`/`NativeLog` preserving
  Kotlin package `dev.aragent.core.nativebridge`. `NativeLog` is currently
  `internal object NativeLog` in both copies (`agent-app/...:17`,
  `core/native/...:17`) and imported cross-module (`AndroidAgentRuntime.kt:9`,
  `PythonProvisioning.kt:5`, `AgentForegroundService.kt:46`,
  `AragentJni.kt:49`); moving it to a standalone module requires making it
  public or exposing a public logging facade/wrapper.
- `:core:native` is inside `if (includeLegacy)` (`settings.gradle.kts:33-40`);
  add `:core:router-bridge` to the **unconditional** includes at
  `settings.gradle.kts:28-32` because `:agent-app` depends on it in default
  builds. New module uses a distinct Gradle namespace (Kotlin package stays
  `dev.aragent.core.nativebridge`) and declares its own
  `kotlinx.coroutines.android` dependency (`RouterClient` imports
  `CompletableDeferred`, `runBlocking`, `withTimeoutOrNull` at
  `RouterClient.kt:14-16`). `RouterService` is declared in **both** manifests
  (`agent-app/src/main/AndroidManifest.xml:38`,
  `core/native/src/main/AndroidManifest.xml:16`); new module manifest declares
  it once and both old declarations are deleted.
- Consumer keep-rule for `RouterJni` (`agent-app/proguard-rules.pro:3`); delete
  duplicate copies in agent-app and `:core:native` in the same commit as
  dependency add; `agent-app/build.gradle.kts`, `core/native/build.gradle.kts`
  wiring; legacy `:core:native` keeps `AragentJni`/`FrameSink` rules.
- `RouterClient` rewrite (agent-app anchors `:47,129,163`): `HandlerThread`
  reply handler, `CompletableDeferred` for bind/pending instead of
  `Thread.sleep(50)`, `quitSafely()` in `unbind()`, keep one-way `closed`
  fence; caller-side blocking documented (no MainLooper); update call sites.
- CI/launcher: move `android/app/src/main/cpp/aragent_py_launcher.c` to
  `android/agent-app/src/main/cpp/`; update staging paths in
  `agent-ci.yml:321-322,442,461,469` and
  `android-apk.yml:292-293,413,432,438`; delete orphan `build-aragent-lib`
  (`android-apk.yml:160-228`; `agent-apk` needs at `:831` does not reference
  it); add/verify legacy compile step.
- Record: legacy frozen behind `-PincludeLegacy=true`; does not block L9;
  transfer allowlist (UI/local domain helpers only; never `:core:data` RPC,
  `AgentConnection`, pi-agent).
- Acceptance: CI green, APK verified, reviewer approve. Parallel to Wave A/C1.

### B3. D2/D3 briefs — DONE (`2c1c06c0`, `ba33069b`, `5066e68f`, `2ce6b9e7`); decisions APPROVED 2026-12-26 (D2=A, D3=C)
- Docs-only, parallel; final option changes only after explicit approval.
  Temporary baselines A6/A7 proceed independently.

## Wave C — structural refactor and seams (corrected graph)

### C1a. Old-session / no-backward-compatibility cleanup
- **Kotlin P2/P3 DONE** (`5d59f7f2`, KDoc `fdca5863`): bare-array
  `parseEventBatch` fallback removed/`EventBatchParserTest` updated;
  `replayTimeline` and snapshot fallback deleted; comments aligned.
- **Rust P1 pending after B1** (exclusive file owners; do not touch frozen
  pi-agent): `crates/aragent-android/src/store/journal.rs`
  (`salvage_header_value`, `salvaged_header_from_value`, `SalvagedJournal`,
  `salvage_journal`, `heal_header_file`; keep torn-tail recovery),
  `store.rs:180-228` header-heal branch, `store/meta.rs:32`
  (`corrupt: Option<bool>` → bool and callers), `store.rs` list/open paths;
  keep `ParsedJournal.corrupt: bool` and `meta::corrupt_summary`/`empty()`
  behavior adjusted to new bool; tests converted (header fixture v2 heal test
  becomes clean-remove; legacy-journal test stays v1; unrecoverable header
  behavior already matches). Do **not** bump `SessionHeader` version here —
  wire schema changes land in C1b-1 (`domain.rs`), single bump there.
- Note: `EvalBackendId` is absent from active Rust tree (only frozen
  `crates/pi-agent/src/eval/types.rs:72-116`); no removal item for active
  code. Active kernel is Python-only (`eval_kernel/types.rs:12`).
- Acceptance: Rust P1 removes salvage/heal with no dead imports/tests;
  torn-tail recovery and corrupt-middle read-only prefix still pass; old
  header v2 is rejected as corrupt/unsupported by existing `validate`; no
  legacy fallback remains in active Kotlin. Tests updated in write set.
- Order: Rust P1 after A2/A3 and B1 (shared `domain.rs`/store/meta boundaries);
  explicit `C1a → C1b`; before C2/C3.

### C1b-1. L5a domain/ports/PolicyConfig boundary (safety split) — DONE (`4f31493b`, `6d921196`, `776e194c`)
- **Header version bump + schema changes here** (`domain.rs`: `SessionHeader`
  v2 only once; **`HistoryEntry` definition with `parent_seq: Option<u64>`**;
  no newtypes/enums yet — defer `AttachmentKind`/role/status enums and
  `SessionId`/`TurnId`/`EventId` newtypes to C1b-2 because they change
  whole-journal deserialization/prompt rejection). Files: `domain.rs`,
  `ports.rs` (move `Todo*` to `todo.rs`, `StagedAstEdit*` to
  `tools/ast_edit.rs`, `ToolProgressBuffer` engine-local; slim `ToolContext`
  by deleting dead `model`/`outer_approved`, keep live `parent_call_id` and
  `cancel_slot`), `ports/history.rs`, `ports/folds.rs`, `compaction.rs`,
  `sanitize.rs`, `engine.rs` (merge parallel `Vec<Message>` + `history_seqs`
  into `HistoryEntry`; all history ops through actor; observe/unsupported
  version errors), `policy.rs` (`default` + `overrides` under `RwLock`,
  snapshot in sync `evaluate`, convert android tests to overrides),
  `lib.rs` `pub(crate)`, tests. `ModelRequest.messages` may become
  `Cow<[HistoryEntry]>` with `iter_messages()` (android consumes messages
  only via iter; zero gateway edits).
- Scout-verified hazards: keep `parent_call_id` (live approval fallback),
  `Tool::validate`/Policy default semantics confirm; `AttachmentKind` enum
  would corrupt journals on unknown kinds; header v2 has zero Kotlin impact
  (`parseSessionHeader` ignores `v`; protocol envelope v1 unchanged).
- Order: after C1a Rust P1; before C1b-2/C2.

### C1b-2a. L5a tools/OCP boundary — DONE (`bf6c99f4`); TypedTool pipeline split to C1b-2c
- Files: `args.rs` (`summarize` via `Tool::summarize`),
  `tools/ast_edit.rs`, `tools/todo.rs`, `ports.rs`/tool modules, `lib.rs`,
  tests; deferred domain enums/newtypes and
  `ToolContext` lifetime/cancel conversion if approved; `similar` diff is
  NOT part of this package (see C1b-2b). D2=A final means the existing
  token-aware policy/runner rules stay (tabular rules), no pi-ast
  tokenizer migration is required.
- Landed: defaulted `Tool::summarize` (object-safe, no private types in
  ports.rs) and `args::summarize_tool_capped` delegation; all 12 tool
  overrides preserve former args.rs match formats/caps, wire JSON and
  policy untouched; characterization test pins 20 cases and both caps.
- **Scope amendment (2026-12-26):** the generic `TypedTool` typed-args
  pipeline is split to **C1b-2c (deferred, tracked)** because D4 strict v1
  (B1) already closed all schemas and every tool uses shared
  parse/validate helpers; a generic typed execute rework has no
  wire-visible gain without a separate design, and must not be smuggled
  into the summarize seam. C1b-2a is complete as the summarize/OCP seam.
- Acceptance: contract tests green; wire JSON unchanged; no private types
  in ports.rs; no dead-code warnings; separate reviewer pass.
- Order: after C1c/C1d to avoid `ports.rs`/`engine.rs` overlap; before C2.

### C1b-2c. TypedTool typed-args pipeline — DEFERRED (tracked follow-up)
- Deferred split from C1b-2a (2026-12-26): design a typed argument
  decode/validate/execute adapter over the existing per-tool `Value`
  schemas and shared parse helpers (protocol `*Params` live in
  `protocol.rs`; tools use manual `Value` schemas; only
  `Attachment`/`AskAnswer` in `domain.rs` carry `deny_unknown_fields`)
  without changing wire JSON, error text, or existing per-tool parse
  helpers.
- Prerequisite: explicit brief/decision on whether tools migrate to typed
  params and how validation errors remain byte-compatible. Do not mix
  with C1b-2a, C2, or policy changes.
- Files if approved: `ports.rs`/tool modules/`args.rs`/tests.

### C1b-2b. `similar` diff package — DONE (`abacbb53`, `85362732`, `9e8d257b`), APPROVED 2026-12-26
- Files: `crates/aragent-engine/Cargo.toml` (workspace `similar = "3.1.0"`
  edge), `crates/aragent-engine/src/diff.rs`, tests.
- Approved with golden/characterization tests first; keep `diff_ops`/
  `diff_lines_from_ops`/`numbered_diff_from_ops` formats and line
  numbering; do not mix with TypedTool/summarize. Independent of C1c/
  C1d shared-file ordering.
- Order: parallel with C1c; before C2.

### C1c. WorkspaceManager seam — DONE (`ec7ba5f6`, `76521891`)
- Files: `crates/aragent-android/src/bridge.rs:382,398-442` (including
  `AndroidEvalKernel` construction with initial `workspace_dir` at `:440-443`),
  `crates/aragent-android/src/jni.rs:110-130`,
  `crates/aragent-engine/src/{ports.rs,engine.rs}` (session workspace switch;
  tool context workspace update). Confirmed seam: `ToolContext` needs no
  change if `open_session` builds the actor from a resolved bundle.
- Scout PASS 2 minimal design: new `WorkspaceBundle { workspace_id,
  workspace, shell, file_search, eval_kernel: Option<Arc<dyn EvalKernelPort>> }`
  + `WorkspaceResolver` (`resolve(&str)`, async `dispose_session`/
  `dispose_all`, no-op defaults) beside `EvalKernelPort` in `ports.rs`;
  `AppHost` gets `Mutex<Option<Arc<dyn WorkspaceResolver>>>` +
  `set_workspace_resolver` (constructor signatures unchanged). `session.create`
  resolves before `lifecycle_gate`/`close_active`; `session.open` resolves
  after the corrupt-snapshot branch from `snapshot.header.workspace`; fallback
  preserves singleton fields when no resolver installed (keeps `unsupported
  workspace` rejection for current tests). New android `workspace_manager.rs`
  caches canonical bundles, reuses seeded shell pinned Python, validates
  workspace names **before any mkdir/canonicalize filesystem side effect**
  (journal headers are persisted untrusted-ish input), snapshots cache under
  lock and disposes concurrently outside the lock; per-workspace
  dispose_session is no-op on non-owning bundles. `Bridge::new`/JNI
  signatures unchanged; wire seeded arcs as fallback ports.
  **Approved 2026-12-26:** canonical absolute path + strict allowlist of
  registered roots (initial Bridge seeds only canonical `workspace_dir`;
  no arbitrary header paths); `session.create` missing/empty/`"default"`
  resolves immediately and stores canonical `workspace_id` in
  `SessionHeader.workspace`; old literal `"default"` headers are rejected
  on open (no UI alias; old v1 journals already rejected by header v2);
  backend-only (VM/Kotlin unchanged); bounded cache of 3–4 bundles (LRU,
  evict oldest inactive and dispose outside lock); open keeps close-then-
  fail behavior.
- Changes: replace single `workspace_dir` in `Bridge::new` with cache keyed
  by canonical path (`ContainedRoot`/`Workspace`/`FileSearch`/`Shell`);
  `session.create(workspace)` and `session.open` switch project without
  restart, and must also update the eval kernel/user-context/tool-context
  workspace, not only the four named caches. Requires its own scout pass;
  medium-large.
- Order: after C1b; coordinate `engine.rs` with C2.

### C1d. Rust seams (dynamic tools, capability ports, ModelGateway) — DONE (`ca4527dc`)
- **Scout PASS 2 demotions**: dynamic registry/generation (`router.rs`
  `TOOLS_JSON`/`ptr::eq`) has no producer today (static `LazyLock` only,
  empty slice guard precedes `ptr::eq`); **do not invent generation
  machinery now** — keep static cache and revisit when a real dynamic
  producer (MCP/plugins) lands. Optional capability ports (`SubagentPort`/
  `McpPort`/`MemoryPort`/`ArtifactPort`/`SettingsPort`): do **not** declare
  empty traits now; follow `set_eval_kernel` `Option<Arc<...>>` pattern
  when first consumer lands.
- **Minimal C1d now**: add defaulted `ModelGateway::complete_oneshot`
  (wraps `stream`, noop delta; compaction `compaction.rs:280` becomes first
  caller; legacy `btw` if ported is future second caller, do not build
  speculatively); add optional `thinking_level: Option<String>` +
  `max_output_tokens: Option<u64>` to `ModelRequest` (`domain.rs:1290`,
  update 7 literals incl. tests) and additive `#[serde(default)]` fields on
  `TurnPromptParams`/`TurnPromptInput`/`build_model_request`; validate
  non-empty thinking and nonzero max tokens; emit only when `Some` as
  `reasoning_effort` + `max_completion_tokens` in `router.rs:1212` while
  `None` keeps byte-identical existing wire/tests. All 13 `ModelGateway`
  impls unaffected by defaulted method.
- **Approved 2026-12-26:** wire names `reasoning_effort` +
  `max_completion_tokens` only when `Some` (verify through CLIProxyAPI
  before enabling UI); `thinking_level` is `Option<String>` trimmed,
  non-empty, ≤64 chars, no control chars, and provider 400 must not be
  retried endlessly (verify retry classification); per-prompt fields on
  `TurnPromptParams`/`TurnPromptInput`, copied through steer/queue
  handling; legacy `btw` is NOT included in C1d.
- Acceptance: wire/request tests; additive fields default-safe; no behavior
  change to current turns; no new crates.

### C2. L4 typed IPC
- Files: `crates/aragent-engine/src/{protocol.rs,engine.rs,domain.rs}`,
  `scripts/gen-protocol-dto.py`,
  `android/agent-app/src/main/kotlin/dev/aragent/agent/ProtocolDtos.kt`,
  `AgentChatViewModel.kt` (decoder first), tests.
- Changes: typed `*Result` structs for every response and typed event DTOs;
  optional `session.status` active/match field from A0; wire JSON
  byte-identical (snapshots); generator emits results/events; Kotlin typed
  decoder migrated group by group, delete manual parsing; no
  `aragent-protocol` crate without approval.
- Order: after C1b (+C1c/C1d coordination on engine.rs).

### C3. L7 thin ViewModel
- Files: `AgentChatViewModel.kt` (3948 lines; class `:275`), `AgentChatScreen.kt`
  (`:473,529,2060,2151`), new extracted classes + tests.
- Changes: RouterSessionController, ProtocolEventDecoder, ChatStateReducer,
  TimelineProjector; move scroll policy out of composition; remove
  projection/JSON/todo parsing from screen; device visual QA.
- Order: after C2.

### C4. L8 Compose stability and sync I/O — DONE (`84589c6a`, `a7ab840b`)
- Files: `core/chat-ui/.../{ChatModels.kt:3-88,ModelPickerSheet.kt:147-148,
  ChatToolCards.kt,ChatComposerCore.kt,ChatTurnFooter.kt,
  ChatTimelineComponents.kt}`, `core/ui/.../RichContent.kt:162-190`,
  `AgentChatScreen.kt:290-291`, `TurnDigest.kt:112`,
  `android/core/ui/src/main/kotlin/dev/aragent/core/ui/Formatters.kt`.
- Changes: `@Immutable` + stable collections, typed discriminants,
  prefs/Keystore out of composition, cached formatters, stable keys,
  TableBlock selection/focus, remove double `buildToolPresentation`.
- Order: no parallel chat-ui edits; before C5. Risk: `@Immutable` masking
  mutations — audit sites.

### C4b. UI seam (process runtime owner, AppDestination, DataStore) — DONE (`7a98f440` + `7306be09`)
- Files: `AgentRuntime.kt`, `AndroidAgentRuntime.kt`, `AgentChatViewModel.kt`,
  `AgentChatScreen.kt`, `AndroidManifest.xml`, `MainActivity.kt`/factory,
  new `AragentApplication`/navigation/destination files, prefs classes,
  `ModelPickerSheet.kt` in `core/chat-ui`. The existing `:server` process
  (`AgentService.kt`, `IAgentService.aidl`) is out of scope unless the client
  runtime ownership change requires a protocol/IPC change; moving client
  ownership to Application does not touch them.
- **Approved dependency (2026-12-26):** `androidx.datastore:datastore-preferences:1.3.0`
  in `agent-app` and `core/chat-ui`. DataStore migration replaces
  SharedPreferences for `agent_last_session`, `model_picker` (favorites/
  recents) and `agent_router_keys` (encrypted blobs only; Keystore alias/
  format preserved); `SharedPreferencesMigration` runs once per store.
- **Multi-process invariant:** only the UI process reads/writes DataStore;
  `:server` and `:router` must not open the same DataStore files and get
  config/credentials via existing IPC/arguments. Application runtime is lazy
  so secondary-process `Application` instances do not start runtime/native/
  prefs.
- Changes: process-level `AgentRuntime` owner integrated with the existing
  `:server` process, not another in-process singleton; sealed `AppDestination`
  replacing `sessionsOpen`/`providerOpen` (avoid Navigation Compose dependency
  unless separately approved); async suspend `AgentRuntime` secret/session
  methods; no Keystore/DataStore access on main thread.
- Order: after C4; coordinate screens with C6/C7. Review/CI pending (local
  implementation commits `7a98f440` + `7306be09`; `RevC4bUiDataStore`
  APPROVE-WITH-NITS on delta `7306be09`; pushed green in `51844d52`).

### C5. L10a ToolJsonParser -> kotlinx.serialization.json — DONE `70fa3d5a` (APPROVE-WITH-NITS; clean cutover in ToolPresentation/ChatToolCards)
- Files: `ToolPresentation.kt:62,243,777,875,948,960,1299,1407,1460`,
  `core/chat-ui/build.gradle.kts`, tests (`ToolPresentationTest.kt`,
  `ChatUiMachinesTest.kt`).
- Changes: replace hand parser; keep ~30-line partial-string helper only;
  preserve malformed/extra JSON tolerance fixtures. Dependency wiring:
  `android/core/json/build.gradle.kts:21` uses `implementation(...)`, so
  `:core:chat-ui` cannot see `JsonElement` through `:core:json` unless that
  module switches to `api(...)`; either make `:core:json` `api` or add
  `implementation(libs.kotlinx.serialization.json)` (catalog entry
  `android/gradle/libs.versions.toml:48`) to chat-ui and state the choice.
- Order: after C4; strictly before C6/C7 (serial chat-ui).

### C6. L9 design system unification
- Files: `core/ui/.../{AragentTheme.kt:156,211-255,Components.kt:234,
  StatusComponents.kt:70,167,Templates.kt,SearchField.kt}`, concrete
  `Formatters.kt` under
  `android/core/ui/src/main/kotlin/dev/aragent/core/ui/Formatters.kt`,
  `core/router-ui/.../RouterScreen.kt:80-82,111-112`, chat-ui/agent-app
  screens.
- Changes: one `Local*Tokens` system; `AragentMenuItem`; `LeftStripe` +
  `stripeAwareShape`; neutral AMOLED; no colored container fills; legacy
  tokens only as `:app` compatibility; 48dp targets/localized strings.
- Order: serial with C7 on shared chat-ui files; device visual QA.

### C7. L10b ToolRendererRegistry — DONE (Slice A `a509e167`/`7dbb6484`; remainder `bbe346d8`)
- Files: `ToolPresentation.kt`, `ChatToolCards.kt`, `TurnDigest.kt`, new
  `ToolRendererRegistry.kt`, `SessionsScreen.kt`, `glob.rs`/`ports.rs` KDoc,
  tests.
- Slice A landed: pure classification registry (`iconKind`, `bodyKind`,
  `commandMode`, digest bucket, failure target, header/body flags) drives
  card/digest/context dispatch with normalized full-name lookup
  (`toolIdentity`: trim/lowercase, `xd://resolve|reject` mapped by args
  to `write` or `apply_patch`) and generic fallback; `ToolPresentationTest` + new `ToolRendererRegistryTest`
  goldens; legacy `feature/chat` grouping untouched.
- Remainder landed (`bbe346d8`, `RevL10bRemainder` APPROVE): registry
  `ToolBodyKind.Ask` + explicit `web_fetch` spec + `showHeaderValueTokens`;
  commandMode check replaces name set; hoisted hot regexes; `todoDisplayText`
  leading-boundary root stripping; `DiffDisplayRow.Line.sourceIndex` (folded
  gaps keep source lines) + `diffRowDisplayNumber`/`diffGutterDigits`;
  dynamic measured gutter width (min 32dp, stable across gap expansion);
  glob `hidden` default true kept and schema/KDoc clarified; duplicate
  `formatTokens` removed from `SessionsScreen`; content synthesis `when`s
  kept (minimal facet migration per decision).
- Order: after C5, serial with C6 on shared chat-ui files.

### C8. L11a dead weight + L11b legacy boundary — L11a DONE (partial `c6559ec5` + audit closed); L11b pending
- L11a (after A2/A3): `eval_kernel/{session.rs,types.rs}` dead methods/types
  — active kernel is Python-only (`EvalLanguage` at `types.rs:4,12`; do NOT
  claim qjs belongs to it; QuickJS (`qjs`) lives in frozen
  `crates/pi-agent/src/eval/languages.rs:27-28,44-53,71-75` and must not be
  touched), `store/journal.rs:248` direct serialize (keep blob/truncate
  behavior), `router/sse/framing.rs` duplicate `*_value` helpers verify
  (`parse_sse_data_value` / `parse_completion_json_value` at `:1432,1526`),
  `router.rs` attachment decode: already cached/bounded (`:96-121,1167-1188`,
  `DECODED_ATTACHMENT_MAX_ENTRIES = 16`) — do NOT list as re-decoded each
  step; actual residual is positive `image_cache` entries never expire
  (`:108-114`) and decoded cache clears wholesale when full. Keep
  `EvalLanguage`, `ChatTimelineItem.BashResult`, shared `:core:ui`
  primitives, and `pi-shell::minimizer` behind its Cargo feature.
- **C8 eval-kernel dead-code audit closed (2026-12-26):** checked
  `eval_kernel/{kernel.rs,port.rs,session.rs,types.rs,mod.rs}` and all call
  sites. `stdin_requested`, write-only `execution_count`, unreachable
  `UnknownLanguage` were removed in `06e25083`; follow-up audit found two
  remaining unused helpers (`staged_runner_path` in `kernel.rs`,
  `session_mode()` accessor in `port.rs`) and removed them in `c9c2ba87`.
  Retained as used: `KernelFrame.execution_count` (runner wire),
  `EvalLanguage` (`Py`/token/display_name), `Kernel::is_alive`/`pid`/
  `stderr_tail` (production/tests), `parse_eval_session_env`/
  `eval_session_enabled`, `SessionRegistry` API (port/tests). `rg` confirms
  zero references to removed symbols; static only, CI first compiler.
- L11b (after B2): transfer only `WorkspaceSafRepository`,
  `ProjectsPaneLayout`, `WorkspaceFileIndex`, `SessionTreeSheet`, ZIP/HTML
  export, `LogsViewerPane`, `/slash`/`/btw`/`!bash`; never `:core:data` RPC,
  `AgentConnection`, pi-agent.

## Critical path and parallelization

- Completed: Gate 0; Wave A A0–A7; Wave B B1/B2/B3; L8/L11a partial;
  C1a Kotlin + Rust; C1b-1; C1b-2a summarize/OCP seam; C1b-2b `similar`;
  C1c; C1d; C4; C5/L10a; C7 Slice A; L9a/L9b; D2=A/D3=C finals;
  journal durability fix `54a24a4f`/`8e36be0b`; diff hunk ellipsis
  `ced693d5`/`3c861e24`; C6 `8fbea7c5`; C8 eval dead items `06e25083`;
  C2 Typed IPC `46661fb1`/`3b69663a`; C3 thin ViewModel
  `369de2b1`/`a471a60c`/`242c61b7`; chat-container refactor
  `9fea897f`/`dbf52471` (unified tool/thinking cards on shared BlockSlot primitives; BlockStack removed in Wave 1,
  visible-children/RTL fixes). Reference prototype confirmed —
  `docs/status/pr-d-hybrid-monochrome-mockup.html` (UI follows it as
  reference; prototype-only chrome excluded; `apply_patch` rendered as
  `Edit` multi-file). Stripe palette `AragentStripeColors`/
  `LocalAragentStripeColors` wired settings-ready in working tree.
  Landed UI conformance batch (reviewed): Ask «Свой вариант…»
  (`733cfea6`), thinking/digest stripes (`4d372d46` + `72ef6c1b`/
  `67152f5d`/`67afa32c`), list-child cards + Ask read-only custom label
  (`e9eeddbe` + `1ebd5d71`), backend Ask formatter (`04c465c8`).
  Pending: new read/edit details consumption, full card parity with
  prototype, regression tests for list-context/failed contour/Russian
  Ask label, reserved label/optionless ask.rs follow-ups, C4b UI seam,
  L10b remaining slice (content/defaults), C8/L11b legacy transfer,
  C1b-2c TypedTool deferred design; C8 blocked eval dead items
  (`kernel.rs`/`port.rs`) need authorization.
- Critical path: C3 → C4b → C6 → L10b remainder → C8/L11b; container
  refactor done, prototype-conformance UI follows the confirmed prototype.
  C7 Slice A done; C1b-2c is deferred and not on the active path.
- Parallelizable lanes when files are disjoint: C2 (engine/protocol/
  generator/decoder) with C6 (UI tokens/primitives, no VM/ProtocolDtos);
  C8/L11a done except blocked kernel/port dead-code; C8/L11b after B2
  (legacy boundary); C4b after C3; L10b remainder after C6.
- Shared-file order:
  - `kernel.rs`/`languages.rs`: A1 → A2 → A3.
  - `ports.rs`: A4 → A7 → B1 → C1b-1 → C1b-2a → C1b-2c (deferred) →
    C2.
  - `args.rs`: A4 → A7 → B1 → C1b-2a.
  - `engine.rs`: A0 → A4/A7 → B1 → C1a Rust → C1b-1 → C1b-2a →
    C1c/C1d → C2.
  - `domain.rs`: A0 → B1 → C1b-1 (header bump + HistoryEntry) → C2.
  - `store/{journal,meta}.rs`: C1a Rust P1 + `54a24a4f` flush wait only;
    no B1/A7 overlap.
  - `C1c/C1d/B1`: B1 must land before C1a Rust; C1c/C1d/C7 must be
    scheduled explicitly after their predecessors (do not fold into C2/C3).
  - `bridge.rs`: A0 → C1c.
  - `AgentChatViewModel.kt`: A0 → C1a → C2 → C3 → C4 → C4b.
  - VM/screen: C3 → C4 → C4b; chat-ui: C4 → C5 → C6/C7 (all serial).
- Reviewer/light-validation gates and user decision checkpoints as above;
  new dependency approval required for DataStore, Navigation Compose, and
  any external crate swap not already in workspace (`pi-ast`, `similar` are
  in workspace; confirm edge approval).

## Risks and open decisions

- **Resolved / no longer blocking**: Gate 0 green and recorded (`443716d2`);
  A1 host env propagation done and runtime-tested; A7 D3 semantics
  implemented (negative+limit errors; selector conflicts/colon rules; empty
  file tail message; `path:-N` display); B2 unconditional Gradle include +
  public `NativeLog`/facade done; C1a Kotlin fallback removed; C5 clean
  cutover done; CI test fix `2aa2022f` approved.
- **Resolved 2026-12-26:** D2=A final (full Deny + bash hint + tabular
  rules); D3=C final (compatibility bridge); C1c approved (canonical path +
  strict allowlist, no legacy default alias, backend-only, bounded LRU
  cache of 3–4 bundles, close-then-fail); C1d approved (`reasoning_effort`/
  `max_completion_tokens` only when Some, bounded `Option<String>` ≤64 no
  control chars, per-prompt fields copied to steer/queue, 400 non-retry
  verified, legacy `btw` excluded); `similar` dependency edge approved as
  separate C1b-2b package.
- **Resolved 2026-12-26:** L10b remainder implemented (`bbe346d8`):
  glob `hidden` default true kept, eval timeout already 30, minimal
  content-facet migration, `formatTokens` dedup, dynamic diff gutter;
  C4b approved DataStore 1.3.0. Diff stripe tokens were later wired in
  `e15c346c` (`diffAdded`/`diffRemoved` 3dp rails + tint, `errorRail`
  red rail; see `chat-containers:306`) — the earlier "unused/deferred"
  note is superseded.
- **Open/deferred decisions:** legacy `feature/chat` tool-row migration
  (deferred); C4b multi-process/credentials migration QA; L11b and
  C1b-2c. **Closed (2026-12-27):** D6 `apply_patch` `{input}` + `patch`
  alias decided/implemented in PR 2.3; `N notes` removed from read header.
- **Dependency approvals:** DataStore `1.3.0` approved for C4b; Navigation
  Compose and any new crates still require explicit approval; `similar` edge
  approved for C1b-2b; `pi-ast` tokenizer migration not required under D2=A;
  `PolicyConfig`/ToolPolicy API settled in C1b-1.
- **Old journals** become unreadable by design after C1b-1 bump; UI must
  surface unsupported version cleanly; restore/legacy migrations not planned.
- **C4b/C7 ownership**: keep `AgentService.kt`/`IAgentService.aidl` out of
  C4b unless IPC changes; schedule C7 explicitly after C6 and keep
  `AgentChatScreen.kt`/`AgentChatViewModel.kt` owners disjoint across
  C3/C4/C4b/L9.

## Evidence

- `docs/archive/consolidated-audit-and-research.md:15-38,480-551`;
  `docs/archive/large-work-plan.md:20-60,258-314`;
  `docs/status/review-registry.md:15-70`;
  `docs/architecture/minimal-agent-router-implementation.md:998-1123,2440-2499`.
- Current batch commits: A2 `41abe62b`, A4 `135a974e`, A6 `5b724aec`/
  `3adfceac`/`78456e91`, A3 `26bc6df4`/`b1cd1745`, A7
  `e7f2b302`/`348b5742`/`fc2f80f7`, L8 `84589c6a`/`42803c9a`, L11a
  `7b881a78`, C1a Kotlin `5d59f7f2`/`fdca5863`, C1a Rust P1 `4e8f6c29`,
  B1 `687d4fc3`, C5 `70fa3d5a`, L9a `85acf16a`/`69fdac0b`/`3fddddd6`,
  L9b `56637637`, C1b-1 `4f31493b`/`6d921196`/`776e194c`, L10b Slice A
  `a509e167`/`7dbb6484`; chat-container refactor `9fea897f`/`dbf52471`;
  reference prototype `docs/status/pr-d-hybrid-monochrome-mockup.html`
  (старый `(1).html` — история); stripe palette tokens
  `AragentStripeColors`/`LocalAragentStripeColors` (`AragentTheme.kt`/
  `AgentChatScreen.kt`); status docs `4d2a0a9a`; local UI batch
  `9fea897f`..`171dadd7`, CI lint `dabab6af6d`/`95183004bb`/`61e74085`,
  L10b remainder `bbe346d8`, C4b `7a98f440`/`7306be09`, docs/C8 `c9c2ba87`,
  DataStore test fix `51844d52`; pushed green `51844d52` (CI `51980549124`,
  APK `51980549151`, docs-lint `51980027641` on `04363151`; APK sha256
  `a4c52ca30e93161a76ce3339b3580466311e41e8f544b493597d7b94d7fc932d`).
- Prior Gate 0 commits: `443716d25d`, `23081d4b`, `7f9fa87e`, `19803166`,
  `7857cde3`, `db57deb6`, `fa643856`, `1cb12b38`, `05493691`, `c914213a`,
  `ad00b524`, `38458edb`, `7f33e820`, `6ae3f626`.
- CI: Gate 0 `51802684050`/`51802683994` success; Wave A/B/A7/L8/L11a/C1a
  batch `fdca5863` had host failure `51816560080` fixed by `2aa2022f`;
  final batch `51844d52`: CI `51980549124` success, APK `51980549151`
  success (artifact sha256 `a4c52ca3…fc932d`), docs-lint `51980027641`
  success on `04363151`.
- Code anchors: `prelude.py`, `languages.rs:18-32`, `kernel.rs:119,127-138,
  150-155,185,465-515,620-670`, `port.rs:200-213,224,288-292,310`,
  `runner.py:273-525,887`, `policy.rs:16-84,922-958,1204`,
  `store/journal.rs:248,828,851`, `store.rs:180-185,334-470`,
  `store/meta.rs:32`, `domain.rs:13-15,159,362-407,495,774-800,1225,1278,
  1423`, `ports.rs:145-146,336-380,512-640,740-765`, `ports/history.rs:
  64-75,132-207`, `args.rs:56,151-170,367-375,388`, `tools/read.rs:24-45`,
  `workspace.rs:270-290,338-394`, `engine.rs:185,352,434,454,465-515,511,
  735,2088,2373,3125-3145`, `bridge.rs:34-58,89-100,274-280,382,398-443`,
  `router.rs:96-121,111-145,269-345,1144,1167-1188,1248`,
  `AndroidAgentRuntime.kt:49-59`, `EventBatchParserTest.kt:31-34`,
  `AgentChatViewModel.kt:275,962,1337,1490,1538,2431-2665,2764,3684-3705`,
  `AgentChatScreen.kt:473,529,2060,2151`, `ToolPresentation.kt:62,243,777,
  2046-2055`, `ChatModels.kt:3,32,48,88`, `ModelPickerSheet.kt:147-148`,
  `TurnDigest.kt:93,112,155`, `AragentTheme.kt:156,211-255`,
  `android/core/ui/src/main/kotlin/dev/aragent/core/ui/Formatters.kt`,
  `settings.gradle.kts:28-40`, `android/core/native/build.gradle.kts:6`,
  `.github/workflows/agent-ci.yml:321-322,442,461,469,538-552`,
  `.github/workflows/android-apk.yml:160-228,292-293,413,432,438,831,931-943`,
  `Cargo.toml:314`, `crates/aragent-android/Cargo.toml:27`,
  `crates/pi-ast/Cargo.toml:11-19,70-76`.
