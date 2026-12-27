---
title: "Waves 1.5-4 implementation plan: Core Hardening, fastproot Linux Env, OMP slice (2026-12-27)"
kind: status
status: active
date: 2026-12-27
updated: 2026-12-27
domain: cross-platform
---

# Implementation plan — Waves 1.5 → 4 (Core Hardening, fastproot Linux Env, targeted OMP slice)

Repository: `rust-agent`. Task baseline: `HEAD bd8e259ec6` after Wave 0–1
closeout. Local reference checkout for `fastproot` development is
`~/tmp/fastproot` (never vendored into this repo).

## Working mode and rules (mandatory)

1. Execute the plan strictly **one PR per iteration**:
   `PR 1.5 → Wave 2 (PR 2.1–2.5) → Wave 3 (PR 3.1–3.3) → Wave 4
   (PR 4.1–4.8)`. Do not skip ahead or start the next PR before the
   current one is closed.
2. Before each PR, verify the actual code of the touched files in the
   repository; do not rely on memory or old signatures.
3. **CI is the first compiler:** locally in Termux run only light checks
   (`rustfmt --check`, `ktlint`, `py_compile`,
   `scripts/gen-protocol-dto.py --check`,
   `scripts/enumerate-contracts.py --check`,
   `.github/scripts/check-docs.py`, `git diff --check`). Do not run local
   heavy `cargo`/`gradlew`/`kotlinc` builds.
4. **Review before push:** double pass (first compile/API/contracts,
   explicitly verifying platform `#[cfg(unix)]`/`#[cfg(target_os = "android")]`
   imports and feature gates; then behavior/edges/security); fixes are
   re-reviewed; green CI does not replace review. `enumerate-contracts.py`
   checks method/tool names only, not argument schemas — schema drift
   (`apply_patch {input}` vs `{patch}`, `edit {input}`) requires manual
   review and tests.
5. **After green CI**, download the APK strictly via
   `gh run download <run-id> -n agent-apk -R SklUpp/rust-agent --dir ~/apk/agent-<shortsha>`
   and verify `.sha256`.
6. **Documentation and hygiene:** `docs/contracts/*.md` are always
   current; canonical git author is
   `SklUpp <243209465+SklUpp@users.noreply.github.com>`. Once every
   ~30–40 commits, run a unification and deadweight audit.
7. **Frozen areas:** legacy `android/feature/*`, `:app`, `:core:data`,
   `:core:native` (behind `-PincludeLegacy=true`) and `crates/pi-agent/`
   must not be edited without a separate decision. Chrome from
   `docs/Chat Containers Interactive Prototype.html` (demo buttons,
   theme/sandbox switches, Reset/Running/Idle) must not be ported into
   the app.
8. Do not re-ask fixed product decisions below. Stop and ask the user
   **only** on a real blocker or code conflict.

## Fixed product and architectural decisions (do not change)

- **Q1–Q6 (already accepted in Waves 0–1):** single read-only `Ask` card;
  external search with free DuckDuckGo fallback (`router/tls.rs` stays);
  pending `approval`/`ask` survive backgrounding; `eval_kernel` defaults to
  session-mode with pure Python and no IPython magics; Phase 2: `D6 =
  apply_patch {input}` + `patch` alias, `D7 = ast_edit` stop-on-stale,
  `D1 = OMP-compatible xxh32(normalize, 0) & 0xFFFF` (BOM stripped before
  hashing; `xxhash-rust` is already in workspace; revised 2026-12-27 from
  FNV-1a to OMP parity), `enforce_seen_lines = false`; `openCodeKey` from
  `RouterScreen` into the OpenCode Go CPA plugin; `AskQuestion.hint` in the
  schema.
- **Crate boundaries (violation = PR rejection):**
  - `aragent-engine` — 100% portable core: **zero** dependencies on
    Android, JNI, HTTP/`reqwest`, SQLite, `fastproot`, or legacy
    `pi-agent`.
  - `aragent-android` — L3 port adapters and L4 `jni.rs`; strict Binder
    budgets (`MAX_EVENT_BATCH_PARCEL_BYTES = 512 KiB`,
    `SNAPSHOT_PARCEL_BUDGET_BYTES = 384 KiB`).
  - `eval` (`AndroidEvalKernel`) stays on native bionic Python
    (`libaragent_py.so`) and is **never** wrapped in `fastproot`.
- **Unified role system (without UI bloat):**
  - Settings expose only 2 model slots: `default` (main) and optional
    `fast` (falls back to `default`).
  - Unified `AgentRole` profiles: `main` (`default`, all tools), `explorer`
    (`fast`, read-only, `max_steps = 15`), `worker` (`default`, all tools,
    `max_steps = 20`), `reviewer` (`default`, read-only + diff). Service
    oneshot tasks (`compaction`, `title`, `memory_reflect`) use `fast`.
- **Tools, batches, and parallelism:**
  - Additional tools: `think` (private scratchpad), `todo` (phase
    tracker), `apply_patch` (alias `patch`, an edit variant, not a separate
    UI card), `web_fetch`, `task` (subagents),
    `retain`/`recall`/`reflect`/`memory_edit`, `session_search`, built-in
    `brush` (`PiShellAdapter` as fallback).
  - Parallel batch execution by model: `concurrency: Shared | Exclusive`
    (up to 4 `Shared` in parallel; `Exclusive` runs sequentially; results
    are always written to history in the original `tool_calls` order; on
    `steering`, remaining calls in the batch receive a skipped result).
- **Editing and Hashline:**
  - `EditEngine` supports modes `Replace`, `ApplyPatch`, and toggleable
    `Hashline` (`[path#TAG]` + `N:` + `SnapshotStore`,
    `enforce_seen_lines = false` by default). `WriteTool` must strip
    copied hashline prefixes (`stripHashlinePrefixes`).
- **Unified layered hook system (`HookPipeline` in `aragent-engine`):**
  - **L0 Observer** (`on_turn_start`, `on_turn_end`, `on_tool_result`);
    **L1 Mutator** (`before_model_call`, `before_tool_call -> args`,
    `after_tool_call`); **L2 Gate** (`Policy`, `ApprovalPort`,
    `before_tool_call -> block`); **L3 Stream Interceptor** (Stream Rules /
    TTSR by `matcherDigest` / `matcherEntries`, limit `<= 1` trigger per
    rule **per session** (reset on `rewind` and compaction),
    `ttsr_injection` written to the journal).
- **Configs — explicit import only:** no automatic inheritance from
  `.claude`/`.cursor`/`.codex` at startup; an explicit import screen in
  settings with preview and migration of MCP secrets into
  `RouterCredentials.kt` (Keystore AES-GCM).
- **Memory:** OMP-style API (`retain` / `recall` / `reflect` /
  `memory_edit`, `memory://root`, `memory://<id>`) + `MemoryStore` port in
  `aragent-engine` + local SQLite/FTS5 backend (`mnemopi` approach) in
  `aragent-android` (`user` and `project` banks, index `<= 4 KiB` in
  `context_build.rs`).
- **Rewind with code:** in Git projects use private refs
  `refs/aragent/checkpoints/<session_id>/<turn_seq>` via `git write-tree`
  (without touching `HEAD`/branches/index); outside Git use the file undo
  log from `EditEngine`/`WriteTool` with an explicit warning about `bash`
  side effects.
- **Agent Hub:** active-worker indicator in the chat status bar →
  BottomSheet with worker list (role, status, `lastIntent`, tokens/cost,
  live transcript on demand, `Steer` and `Kill` buttons for an individual
  worker without cancelling the parent).
- **Composer and UX:** slash commands (`/compact`, `/model`, `/think`,
  `/plan`, `/review`, `/rewind`, `/skill:<name>`, `/export`, `/clear`) +
  fuzzy `@` mentions of files (on a `WorkspaceFileIndex` ported from the
  frozen `:core:data` into `:agent-app`, not by unfreezing `:core:data`)
  and skills; smooth
  Markdown/code streaming with auto-scroll detachment, diff/artifact
  viewer, context/cost indicator, session/project export.
- **Background, network, and Android:**
  - Persistent FGS notification + `PARTIAL_WAKE_LOCK` (with safety timeout
    and guaranteed release) + interactive `ApprovalRequested`
    notifications (preview + Allow/Deny) and `AskRequested` notifications
    (question + quick options + `RemoteInput`) directly from the shade +
    UX prompt to disable battery optimization and a note about Phantom
    Process Killer.
  - `ConnectivityManager.NetworkCallback` updates `FP_DNS` on network
    change; retry in `turn_loop.rs` with backoff and `Retry-After` + UI
    reconnect banner.
- **Linux Env (B1–B5):**
  - Engine: `fastproot` (seccomp `RET_TRAP` + `SIGSYS` + `svc` patching +
    `libfp_preload.so`, no `ptrace`, `arm64-v8a`).
  - Release model: open-source APK with `targetSdk 28` and
    `useLegacyPackaging = true`.
  - Rootfs: minimal ready `arm64` image + optional extended images loaded
    on user request.
  - `bash` mode: persistent shell inside `fastproot`; ordinary commands,
    env manipulation and networking inside the isolated rootfs are allowed
    (YOLO default + hard-deny in `BashAwarePolicy`).
  - Projects: **local directories only** (do not use or pull in SAF);
    local multi-projects live under `filesDir/agent/workspace/<id>`.
- **Contract with `fastproot` (hard decoupling):**
  - No C-code vendoring: pin a release tag + `SHA256SUMS.txt` in CI,
    lockstep trio
    `jniLibs/arm64-v8a/{libfastproot.so, libfastproot_loader.so,
    libfp_preload.so}` with `p_align >= 0x4000` check and
    `THIRD_PARTY_NOTICES.md` verification (upstream `LICENSE` is currently
    absent from the pinned checkout and is included automatically if a
    future tag adds one; ADR 0008: `FP_LAUNCH_ABI` validated at startup).
  - All work is isolated in `crates/aragent-android/src/fastproot.rs`:
    only public CLI (`--clean-env`, `--kill-on-exit`, `-0`, `-r`, `-b`,
    `-w`, `--probe`, `--doctor`) and public env (`FP_TMP_DIR`, `FP_DNS`,
    `FP_RESOLV_CONF`, `FASTPROOT_LOADER`).
  - Forbidden: touching `.fp-*`, `FpConfig`, `__FP_*`, `FP_CFG_*`, or
    launching `libfastproot_loader.so` directly.
  - Layout: `filesDir/linux/{rootfs/<profile>, overlays/<profile>, tmp}`
    (ready for future `--overlay`).
  - Never mount `sessions/`, `router/`, `config/` into the rootfs; never
    pass `openCodeKey`/MCP secrets into guest env.
  - Process budget (accounting for `:router` + `cliproxy-plugin-shim`): at
    most 1–2 live guest shells; guest env sets `MAKEFLAGS=-j2`,
    `CARGO_BUILD_JOBS=2`, `OMP_NUM_THREADS=2`, `HOME=/root`, `TMPDIR=/tmp`,
    `TERM=dumb`, `LANG=C.UTF-8`. Account for Phantom Process Killer (~32
    processes).
  - On failed `--probe` or missing rootfs, fall back transparently to
    `PiShellAdapter` (`brush-core`).
- **OMP target slice:** `Thinking-level UI`, `web_fetch`, `Skills`, `Rich
  display` from `eval`, `Python-to-Tool Bridge`, `MCP`, `Subagents`,
  `Memory`. Interactive terminal is **not** implemented until a separate
  request.

## Hard architectural boundaries (violation = PR rejection)

### 1. Decoupling from the evolving `fastproot`

`fastproot` evolves independently; never couple to its internals. The
distribution, contact point, forbidden surfaces, preflight/fallback, layout,
and resource/security rules from the fixed decision above are binding for
every PR. Placeholder `.fp-*` names written as `.fp-rt-*`, `.fp-cfg-*`,
`.fp-ro-*`, `.fp-svc-*`, `.fp.l2s.*`, `.fp-wh` are equally forbidden.

### 2. Crate and budget boundaries

- `aragent-engine` stays portable: **zero** dependencies on Android, JNI,
  HTTP/reqwest, SQLite, `fastproot`, or legacy `crates/{aragent, pi-agent}`.
- `aragent-android` implements L3 adapters and the JNI bridge; respect
  Binder budgets (`MAX_EVENT_BATCH_PARCEL_BYTES = 512 KiB`,
  `SNAPSHOT_PARCEL_BUDGET_BYTES = 384 KiB`).
- Do not move legacy `:core:data`, RPC, or `supervisor.rs` from `pi-agent`
  wholesale — take only clean algorithms/parsers from legacy.
- `eval` (`AndroidEvalKernel`) stays on native bionic Python
  (`libaragent_py.so`), never wrapped in `fastproot`.

## PR roadmap (strict order)

### Wave 1.5 — Tail closure and safety nets

- **PR 1.5 (completed in `2c4bc13d`, `85f88266`, `312e2504`,
  `85972541`, `f431a3a3`):**
  1. `android/agent-app`: malformed `ask.requested` is not dropped but
     sends `ask.respond(cancelled = true)` with stale-batch and
     active-session/suppression checks.
  2. Remove dead `isDurableEventType`, keep `durableSeqOrNull` as the single
     source; tests cover all 5 durable and all 10 ephemeral `AgentEvent`
     variants.
  3. `crates/pi-ast`: expand Kotlin/Java tag-query tests and inter-file
     `RepoMap` coverage (ensure Java tests are enabled under
     `android-grammars`); add
     `cargo nextest run -p pi-ast --no-default-features --features android-grammars`
     step to `.github/workflows/android-apk.yml`.

### Wave 2 — Core Hardening + Guest-Path Seam + Hooks + Parallel Batches

- **PR 2.1 (`ValidatedCall`, `Workspace`, `guest_mount`, `HookPipeline`):**
  - `prepare_call` / `ValidatedCall` for all tools, `ToolLimits`,
    `BoundedFile::Whole | TooLarge` (remove string 4 MiB markers),
    propagate `CancelSignal` into FS operations.
  - **Audit note (2026-12-27):** this is **validate-once, not typed
    parse-once**. `ValidatedCall` (`ports.rs:1052-1093`) stores
    `arguments: Value` and every tool re-extracts/parses args in
    `execute` (`write.rs:66-67`, `edit.rs:143-158`,
    `apply_patch.rs:479-503`, `bash.rs:64-102`, `read.rs:361-375`,
    `ast_edit.rs:113-155`, `ask.rs:93-107`). Policy and execute can still
    diverge on argument interpretation (parser differential risk on
    `write`/xd://, `edit`, `apply_patch`, `bash`). Do not claim parse-once
    closed for these tools; add a typed `PreparedArgs`/`Arc<dyn Any>`
    seam to the post-Wave-2 audit list.
  - `ContainedRoot` with optional `guest_mount: Option<String>` (exact
    mapping `"/workspace"` and `"/workspace/"` → `host_root` while keeping
    hard `canonicalize` + `starts_with` and rejecting paths outside
    `/workspace`).
  - Layered hook framework `HookPipeline` (L0–L3) + parallel batch
    scheduler (`Shared` up to 4 / `Exclusive` sequentially) + `think` and
    `todo` in `aragent-engine`.
  - **Audit note (2026-12-27):** parallel Shared batches are currently
    disabled when any tool mutator or gate is registered
    (`has_tool_hooks()` = mutators/gates only; observers and stream rules
    do not disable it) — `engine.rs:1870-1875`,
    `read_only_call_is_concurrent_eligible`; fix is scheduled in PR 2.4
    below, not deferred to Wave 4.
- **PR 2.2 (typed `FileSearch` + shared `;` splitter):**
  - Move the brace/escape path splitter from `tools/read.rs` into
    `aragent-engine/src/args.rs`.
  - Convert `FileSearch` (`file_search.rs`) to typed
    `GrepOutput`/`AstGrepOutput`/`GlobOutput` with global `skip`/`limit`
    across all roots and `details` for UI; remove string sentinels
    `"No matches found"`. Keep `FollowLinks::Never` in `pi-walker`.
- **PR 2.3 (`EditEngine`, `VirtualWorkspace`, `apply_patch` D6, `Hashline`):**
  - Extract shared `atomic_write` for `workspace.rs` and `store/blob.rs`
    (**landed** in `2cf4825d` + compile fix `7247eb86`); engine part
    **landed** in `bd3870a9`; follow-up `d444a7206f` adds OMP-compatible
    xxh32 tags and original-mode rollback restore; UI hashline test
    `c9a759b8c5` (review pending).
  - `EditEngine` in `aragent-engine/src/edit_core/`: `DecodedText` (BOM +
    per-line EOL without converting mixed endings to CRLF, reject NUL),
    ladder `Exact → TrailingSpace → UniformIndentShift` without ambiguity
    fall-through (>1 match = error), `VirtualWorkspace` `prepare-all` +
    compensating rollback.
  - `apply_patch {input}` + permanent `patch` alias (exactly one key
    required; both present even if equal = error); support `Hashline` mode
    in `EditEngine` + `stripHashlinePrefixes` in `WriteTool`; update
    `ToolPresentation.kt` and `docs/contracts/`.
  - **Hashline tag single source:** `tag = format!("{:04X}", xxh32(normalize(text), 0) & 0xFFFF)`
    per D1 (OMP-compatible, seed 0; `xxhash-rust` already a workspace
    dependency); `normalize` strips BOM before hashing (matches legacy
    `strip_bom` + OMP `normalizeFileHashText`), trims trailing `[ \t\r]`
    per line, normalizes EOL to `\n`, and preserves a terminal newline
    in the hashed text (it changes the tag like in OMP, even though it is
    not an addressable line); header format `[path#TAG]` must match
    `READ_SNAPSHOT_HEADER_REGEX` (`^\[([^#\]]+)#([^\]]+)\]\s*$`) and be
    the one implementation reused by read/SnapshotStore in PR 2.5.
    Pinned vectors: `""` → `5D05`, `"a\nb\n"` → `9A46`, `"a\nb"` → `6540`
    (same for CRLF/trailing spaces/BOM); include stale tag test.
  - **Schema conflict guard:** `EditMode` is explicit (from settings);
    Hashline `{input}` is accepted by `edit` only when mode == Hashline
    and explicitly rejected otherwise — no auto-routing/fallback.
    `apply_patch` keeps canonical `{input}` + `{patch}` alias; all strict
    closed schemas and `ToolPresentation.kt` must be updated together.
    `stripHashlinePrefixes` is required in the same PR.
  - **Rollback acceptance:** rollback writes/removes must run with
    cancellation disabled (a CancelSignal during commit must not abort
    rollback and leave a half-applied patch); commit keeps original bytes
    and POSIX mode in memory so delete/move rollback restores originals;
    failure messages/details must truthfully report rolled-back vs
    partially-rolled-back state (replace the legacy "files N..n already
    applied / NOT applied" wording on rollback paths).
  - **Review checklist (PR 2.3):** verify single tag algorithm, no
    `edit`/`apply_patch` schema conflict, WriteTool stripping, rollback
    edge cases above, contract/plan sync (`execution-contract.md` D6
    `{input}` + `patch` alias, draft wording removed), and the preserved
    Hashline `ToolPresentationTest` patch re-applied and exercised in CI
    (unstaged copy was removed from `main` on 2026-12-27 to keep the tree
    clean; patch saved at `~/tmp/pr23-hashline-toolpresentation-test.patch`).
- **PR 2.4 (`StagingStore` D7 + `compaction.rs` + Retry/Stream Rules):**
  - `StagingStore` (`StagedBatch`, `generation`, cap 4, strict
    stop-on-stale D7 before the first write, symmetric JSON `reject`, real
    `ErrorCode`; remove internal `op` from `AstEditTool`).
  - **HookPipeline × parallel batches (audit 2026-12-27):** remove
    `!has_tool_hooks()` from parallel eligibility. Split
    `before_tool_call` into `run_before_mutators` + `run_gates` and pass
    `ValidatedCall` into `execute_read_only_run_concurrent`. Run the
    sequential pre-pass over a Shared read-only run: L1 mutators →
    `prepare_call` (ValidatedCall) → L2 gates → Policy; then execute only
    I/O in parallel (JoinSet); then run L1 `after_tool_call` → L0
    `on_tool_result` → journal sequentially in original `tool_calls`
    order. Tests: two concurrent reads with mutator+gate+observer (mutated
    args reach execute, gate Block prevents execution, observer gets
    both results in call order); stream-rules-only pipeline remains
    parallel.
  - **Compaction — existing code inventory first (do not duplicate):**
    `crates/aragent-engine/src/compaction.rs` already has threshold
    85% / keep 20k, `find_compaction_cut` (boundaries only before User,
    fallback Assistant; never cuts at `MessageRole::Tool` via walk guard),
    window last_context/known/128k, 60s cooldown, manual
    `compaction_in_flight` bool (Send constraint documented at
    `:247-251`), and `turn_loop.rs` `retry_sleep` already caps
    `Retry-After` at 60s (test at `turn_loop.rs:759`). Before PR 2.4
    starts, diff-check and keep these; implement only the missing parts:
    summarizer input truncation from tail / halving on `ContextOverflow`,
    `fast` model slot, `max_output_tokens`, Send-safe RAII guard for
    `compaction_in_flight`, and replace `eprintln!` diagnostics.
  - Wire L3 Stream Rules with `ttsr_injection`; limit `<= 1` trigger
    **per session** (reset on `rewind` and compaction), not per
    `(session_id, turn_id)` — a per-turn limit would let one rule fire on
    every turn and burn tokens. Keep `retry_sleep`/`Retry-After` behavior
    already present (verify, do not duplicate).
- **PR 2.5 (passive `SnapshotStore` + Rewind Checkpoints):**
  - Session-scoped `SnapshotStore` (cap 16–24 MiB, `content_tag` using the
    same `edit_core` xxh32 tag implementation, `LineIntervalSet`,
    `enforce_seen_lines = false`, reset on `rewind`); external drift
    detection after `bash`/`git` and returning the current fragment on 0
    matches in `edit`; read-side `[path#TAG]` output compatible with
    `READ_SNAPSHOT_HEADER_REGEX` and round-trip tests against EditEngine.
  - Checkpoint hook for `session.rewind` (private git refs
    `refs/aragent/checkpoints/...` + fallback undo-log outside Git).
  - **Post-Wave-2 audit (after PR 2.5, before Wave 3):** unification /
    deadweight audit (~30–40 commits), CI stability audit (reported
    rerun for legacy `task_process_kill::sigkill_after_admission_abandons_once_and_does_not_reexecute`
    at `crates/aragent/tests/task_process_kill.rs:338`; documented
    `daemon_broker_smoke` has no matching test name in current tree —
    verify actual broker test names), typed parse-once seam for
    ValidatedCall (`PreparedArgs`/`Arc<dyn Any>`), host-path leak in
    `WalkerFileSearch` error/fallback branches when `guest_mount` is
    active, CPA `SupportedInputModalities`/`Thinking` passthrough in
    `model_registry.go` + `0006`, and schema-drift review checklist.

### Wave 3 — Linux Env on `fastproot` + Local Projects + Android Background/Network

- **PR 3.1 (package `fastproot`, `fastproot.rs`, `LinuxEnvProvisioning.kt`):**
  - CI: stage the lockstep trio `libfastproot*.so` by release tag +
    `SHA256SUMS.txt`, verify `p_align >= 0x4000`, verify
    `THIRD_PARTY_NOTICES.md` (and include `LICENSE` when present upstream),
    and stage the minimal `arm64` Alpine minirootfs.
  - `crates/aragent-android/src/fastproot.rs` (CLI wrapper + `--probe` JSON
    parser).
  - `LinuxEnvProvisioning.kt`: safe tar extraction (reject `..`, host
    absolute paths, traversal/escaping hardlinks/symlinks), SHA-256,
    atomic staging, optional image loading, rootfs reset (never set
    `done=true` on error).
- **PR 3.2 (`FastProotShellAdapter` + `WorkspaceManager` + `EvalTool` guard):**
  - `crates/aragent-android/src/linux_shell.rs`: persistent `/bin/sh` in
    `fastproot`, framing by per-call UUID marker
    (`__ARAGENT_DONE_<uuid>__`), `BoundedText`, `kill_process_group` +
    reset on cancel/timeout/EOF, at most 1–2 live guest shells.
  - Forbid shell fallback in `EvalTool` when `eval_kernel`/`guest_mount` is
    active, so `eval` never goes to `fastproot`.
  - `WorkspaceManager`: when `--probe` succeeds and rootfs exists, build
    `ContainedRoot` with `guest_mount = Some("/workspace")` +
    `FastProotShellAdapter`; otherwise fall back to `PiShellAdapter`. Pass
    `workspace_name = "/workspace"` into `context_build.rs` when Linux Env
    is active.
  - **Guest-path leak check (audit 2026-12-27):** `with_guest_mount` has no
    production caller yet (`paths.rs:117-121`; tests only). Before
    enabling it in PR 3.2, ensure `WalkerFileSearch` never emits host
    absolute paths in single-file grep headers or error/fallback branches
    (`file_search.rs:113-119,192-194` currently use absolute fallback);
    emit only relative or guest paths (`/workspace/...`) when
    `guest_mount` is active.
  - `ConnectivityManager.NetworkCallback` → update `FP_DNS` on network
    change.
- **PR 3.3 (local multi-projects + Linux Env UI + FGS/notifications/WakeLock):**
  - Dynamic registration/removal of local roots under
    `filesDir/agent/workspace/<id>` without SAF + `ProjectsPaneLayout.kt`
    + **Linux Environment** settings screen (`--probe` status, size,
    rootfs load/reset, `fastproot` / built-in `brush` switch).
  - Persistent FGS notification + `PARTIAL_WAKE_LOCK` (safety timeout,
    guaranteed release) + interactive `ApprovalRequested` notifications
    (preview + Allow/Deny) and `AskRequested` notifications (question +
    quick options + `RemoteInput`) + battery optimization UX prompt +
    Phantom Process Killer note + UI reconnect banner on network loss.

### Wave 4 — targeted OMP slice

- **PR 4.1 (CPA metadata fix + Thinking-level UI + Slash/`@` composer):**
  - Patch `router-android` (`model_registry.go` /
    `0006-models-metadata-passthrough.patch`) so `/v1/models` returns
    `input_modalities`, `output_modalities`, `thinking`, `reasoning`
    (fixes Vision and unlocks Thinking UI). **Wave 4 radar (audit
    2026-12-27):** the real source is the gitignored generated checkout
    `router-android/.cpa-src/internal/registry/model_registry.go`
    (`convertModelToMap("openai")` at `:2137-2191` emits only
    id/object/owned_by/created/type/display_name/version/description/
    context_length/max_context_length/max_completion_tokens/
    supported_parameters — no `supportedInputModalities`, `supportedOutputModalities`,
    `reasoning`, or `thinking`). Patch `0006` only forwards lowercase keys
    that the openai branch never sets. Fix the tracked patch/source to
    emit and forward `supportedInputModalities`, `supportedOutputModalities`,
    `reasoning`, `thinking` (and/or the lowercase aliases router.rs reads)
    before UI work.
  - In `crates/aragent-android/src/router.rs`: parse `thinking` from
    `/v1/models` and map `"off"` → `"none"` for CPA.
  - Reasoning-level selector in the composer (hidden when
    `reasoning == Some(false)`), slash commands (`/compact`, `/model`,
    `/think`, `/plan`, `/review`, `/rewind`, `/skill:...`, `/export`,
    `/clear`), and fuzzy `@` autocomplete via a `WorkspaceFileIndex`
    ported into `:agent-app` from the frozen `:core:data` legacy copy.
- **PR 4.2 (`web_fetch`):**
  - URL pipeline matching OMP `tools/fetch.ts` contract (range support and
    `:raw`, post-DNS SSRF blocking of loopback/private/link-local/metadata
    IPs on each of `<= 5` redirects, 4 MiB cap, shared HTML→Markdown
    converter with `eval_kernel/output.rs`).
- **PR 4.3 (`Skills` + explicit config import):**
  - Port `SkillStore`/`SkillSnapshot`/frontmatter into `aragent-engine`
    (clean, without `pi-agent`) + adapter in `aragent-android`
    (`skill://` via `ContainedRoot`, index `<= 4 KiB` in
    `context_build.rs`).
  - Manual import screen (`.mcp.json`, `SKILL.md`, `CLAUDE.md`/`AGENTS.md`)
    with preview and migration of MCP secrets into Keystore.
- **PR 4.4 (Rich Display from `eval`):**
  - Propagate `displays` into `ToolExecution.details["displays"]`; extend
    `BlobStore` strictly on `tool.result -> data.details.displays[]`
    (image) + elision in `SessionSnapshot::elide_to_parcel_budget` at step
    (a); render in `ChatToolCards.kt` + full-screen diff/image/artifact
    viewer.
- **PR 4.5 (Python-to-Tool Bridge over NDJSON):**
  - Bidirectional NDJSON `tool_call`/`tool_result` frames over
    stdin/stdout in `runner.py` (duplicate fd 1 + capture-pipe for raw
    stdout of child processes, resolve `Future` in `_read_stdin`
    without deadlock) and `eval_kernel/kernel.rs`; route every call
    through `ActorToolInvoker` (full policy/approval/`CancelSignal`).
- **PR 4.6 (MCP client):**
  - Thin client over vendored `rmcp` + `McpPort` in `aragent-engine`
    (`mcp__<server>__<tool>`), HTTP/SSE (secrets in
    `RouterCredentials.kt`, redirects forbidden, 16 MiB limit) + `stdio`
    inside `fastproot` (`<= 3` servers, clean `shutdown`).
- **PR 4.7 (`Subagents` + `ArtifactStore` + `Agent Hub`):**
  - `ArtifactStore` (`artifact://<id>`, range reads `:1-3000` /
    `:raw:1-3000`, automatic spill of large tool outputs).
  - `TaskTool` in `aragent-engine` on unified `AgentRole` (`depth <= 1`,
    parallelism `<= 2`, shared `CancelSignal`) + `agent()`/`completion()`
    in the Python prelude.
  - Mobile **Agent Hub** (status-bar indicator → BottomSheet with worker
    role/status, tokens/cost, live transcript on demand, `Steer`/`Kill`
    per worker without cancelling the parent).
- **PR 4.8 (`Memory` + `session_search` + Export):**
  - `MemoryStore` (`retain`, `recall`, `reflect`, `memory_edit`,
    `memory://root`, `memory://<id>`) on SQLite + FTS5 (`user` and
    `project` banks).
  - Streaming `session_search` over `.jsonl` with a cache keyed by
    `journal_len`.
  - Export session (Markdown/JSONL) and project (tar/zip).

## Mandatory gates after every PR

1. `cargo fmt --check` and `cargo clippy --workspace --all-targets`
   (including Android features).
2. `cargo nextest run` for the touched crates (including `-p pi-ast
   --no-default-features --features android-grammars` and `-p aragent-engine
   -p aragent-android`).
3. Kotlin unit tests (`./gradlew :agent-app:testDebugUnitTest` and touched
   `:core:*`).
4. `python3 scripts/gen-protocol-dto.py --check` (after any change to
   `protocol.rs` / `domain.rs`, first regenerate without `--check`).
5. `python3 scripts/enumerate-contracts.py --check` (when adding/renaming
   methods or tools, update `docs/contracts/*.md` in lockstep).
6. `python3 .github/scripts/check-docs.py`.

## Execution start and recording status

- Start each PR by reading the current state of the touched files (for
  example PR 1.5 touched `ProtocolEventDecoder.kt`,
  `AgentChatViewModel.kt`, `AskCoordinator.kt`,
  `crates/pi-ast/src/map.rs`, and
  `.github/workflows/android-apk.yml`).
- Task baseline: `bd8e259ec6` (Wave 0–1 closeout).
- **PR 1.5 is closed** on `main` at `f431a3a3` (pushed):
  - `2c4bc13d` decodes all live events through generated `AgentEvent`
    DTOs (PR 1.5 item 1).
  - `85f88266` hoisted typed event fields out of state lambdas.
  - `312e2504` cancels malformed `ask.requested` and removes dead
    `isDurableEventType`.
  - `85972541` adds Kotlin/Java tag-query `RepoMap` tests and the
    `pi-ast --features android-grammars` CI step.
  - `f431a3a3` closes reviewer P3 nits.
  - CI run `52019281475` succeeded; APK verified at
    `~/apk/agent-f431a3a3/agent-app-release.apk` (`.sha256` OK).
- **PR 2.1 is closed** on `main` at `7987624f` (pushed, CI green):
  - `0b222df5` plan fold, `5b913e5f` guest mount, `009e0a2c` bounded
    whole-file read, `df775049` hook pipeline, `657ef056` actor/batch
    wiring, `5e8f65fe` cache-only usage fix, `2679cafe`/`6528a454`/
    `77dba2c4`/`7987624f` review fixes and tool-card/timeline fixes.
  - Reviewer verdicts: `RevPr21Android` APPROVE-WITH-NITS (nit fixed),
    `RevPr21CoreFix` APPROVE-WITH-NITS (nits fixed), `RevUiPr21Final`
    APPROVE.
  - CI run `52041711703` succeeded (after one rerun of the flaky legacy
    `daemon_broker_smoke`/`task_process_kill` tests); APK verified at
    `~/apk/agent-7987624f/agent-app-release.apk` (`.sha256` OK).
- **PR 2.2 is closed** on `main` at `90ed1608` (pushed, CI green):
  - `c12f1e1e` converts `FileSearch` to typed
    `GrepOutput`/`AstGrepOutput`/`GlobOutput`, moves the path splitter
    into `args.rs`, and adds global `skip`/`limit` accounting.
  - `90ed1608` closes `RevPr22` review findings: overlapping-root glob
    over-fetch, single-file grep skip, aggregated zero-match
    diagnostics with legacy priority, mixed-root diagnostics, and
    `outputTruncated` trailer overflow.
  - Reviewer `RevPr22` verdict: APPROVE (two fix rounds). CI run
    `52049014384` and docs-lint run `52049014449` succeeded; APK
    verified at `~/apk/agent-90ed1608/agent-app-release.apk`
    (`.sha256` OK).
- **Next PR (in progress, local commits; review/push pending):** `PR 2.3`
  (`EditEngine`, `VirtualWorkspace`, `apply_patch` D6, `Hashline`):
  - `2cf4825d` + `7247eb86`: shared `atomic_write` in `aragent-android`.
  - `bd3870a9`: `edit_core` (`DecodedText`, `EditEngine`, `Hashline`,
    `VirtualWorkspace` prepare-all + compensating rollback), `apply_patch`
    D6 `{input}` + permanent `patch` alias, `EditMode::{Replace, ApplyPatch,
    Hashline}`, `WriteTool` `stripHashlinePrefixes`, strict closed schemas.
  - `d444a7206f`: OMP-compatible `xxh32` content tags (BOM-stripped,
    workspace dependency) + original POSIX mode restore on rollback via
    `Workspace::file_mode`/`write_text_with_mode` with tests.
  - `c9a759b8c5`: chat-ui hashline `edit` presentation regression test.
- Local `fastproot` reference checkout: `~/tmp/fastproot` (not vendored).
