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

## Working mode (mandatory)

1. Execute the plan strictly **one PR per iteration** (start with Wave 1.5,
   then PR 2.1, PR 2.2, and so on).
2. **Do not move to the next PR** until the current PR passes every local
   check and is recorded with a report (what changed, tests added, gate
   results, risks).
3. Before each PR, briefly re-check the actual code of the touched files; do
   not rely on assumptions.
4. Do not re-ask fixed product decisions below. Stop and ask the user
   **only** on a real blocker or code conflict.

## Fixed product decisions (do not change)

- **Q1–Q6 (already accepted in Waves 0–1):** single read-only `Ask` card;
  external search with free DuckDuckGo fallback (`router/tls.rs` stays);
  pending `approval`/`ask` survive backgrounding; `eval_kernel` defaults to
  session-mode with pure Python and no IPython magics; Phase 2: `D6 =
  apply_patch {input}` + `patch` alias, `D7 = ast_edit` stop-on-stale,
  `D1 = FNV-1a`, `enforce_seen_lines = false`; `openCodeKey` from
  `RouterScreen` into the OpenCode Go CPA plugin; `AskQuestion.hint` in the
  schema.
- **Linux Env (B1–B5):**
  - Engine: `fastproot` (seccomp `RET_TRAP` + `SIGSYS` + `svc` patching +
    `libfp_preload.so`, no `ptrace`, `arm64-v8a`).
  - Release model: open-source APK with `targetSdk 28` and
    `useLegacyPackaging = true`.
  - Rootfs: minimal ready `arm64` image + optional extended images loaded on
    user request.
  - `bash` mode: persistent shell inside `fastproot`; ordinary commands,
    env manipulation and networking inside the isolated rootfs are allowed
    (YOLO default + hard-deny in `BashAwarePolicy`).
  - Projects: **local directories only** (do not use or pull in SAF).
- **OMP target slice:** `Thinking-level UI`, `web_fetch`, `Skills`, `Rich
  display` from `eval`, `Python-to-Tool Bridge`, `MCP`, `Subagents`,
  `Memory`. Interactive terminal is **not** implemented until a separate
  request.

## Hard architectural boundaries (violation = PR rejection)

### 1. Decoupling from the evolving `fastproot`

`fastproot` evolves independently; never couple to its internals:

- **Distribution:** pin a `fastproot` release tag + `SHA256SUMS.txt` in CI
  and download/package the lockstep trio
  `jniLibs/arm64-v8a/{libfastproot.so, libfastproot_loader.so,
  libfp_preload.so}` from one release (ADR 0008: `FP_LAUNCH_ABI` validated
  at startup). Never vendor `fastproot` C code into `rust-agent`.
- **Contact point:** all `fastproot` interaction is isolated in one module,
  `crates/aragent-android/src/fastproot.rs`. Only the public CLI
  (`--clean-env`, `--kill-on-exit`, `-0`, `-r`, `-b`, `-w`, `--probe`,
  `--doctor`) and public env (`FP_TMP_DIR`, `FP_DNS`, `FP_RESOLV_CONF`,
  `FASTPROOT_LOADER`) are allowed.
- **Forbidden:** reading/writing `.fp-rt-*`, `.fp-cfg-*`, `.fp-ro-*`,
  `.fp-svc-*`, `.fp.l2s.*`, `.fp-wh`, `FpConfig`, passing `__FP_*` /
  `FP_CFG_*`, or launching `libfastproot_loader.so` directly.
- **Preflight and degradation:** check availability via `libfastproot.so
  --probe` (JSON). On probe error or missing rootfs, fall back transparently
  to `PiShellAdapter` (`brush-core`).
- **Filesystem layout for future features (`--overlay`):**
  `filesDir/linux/rootfs/<profile>`, `filesDir/linux/overlays/<profile>`,
  `filesDir/linux/tmp` (separate from workspace `.aragent-tmp`).
- **Android security and resources:** never mount `sessions/`, `router/`,
  `config/` into the rootfs and never pass `openCodeKey`/MCP secrets into
  guest env. Account for Phantom Process Killer (~32 processes): at most
  1–2 active guest shells; set guest env `MAKEFLAGS=-j2`,
  `CARGO_BUILD_JOBS=2`, `OMP_NUM_THREADS=2`. Check `p_align >= 0x4000`
  (16 KiB) for shipped ELFs in CI.

### 2. Crate and budget boundaries

- `aragent-engine` stays fully portable: **zero** dependencies on Android,
  JNI, HTTP/reqwest, SQLite, `fastproot`, or legacy `crates/{aragent,
  pi-agent}`.
- `aragent-android` implements L3 adapters and the JNI bridge; respect
  Binder budgets (`MAX_EVENT_BATCH_PARCEL_BYTES = 512 KiB`,
  `SNAPSHOT_PARCEL_BUDGET_BYTES = 384 KiB`).
- Do not move legacy `:core:data`, RPC, or `supervisor.rs` from `pi-agent`
  wholesale — take only clean algorithms/parsers from legacy.
- `eval` (`AndroidEvalKernel`) stays on native bionic Python
  (`libaragent_py.so`), never wrapped in `fastproot`.

## PR roadmap (strict order)

### Wave 1.5 — Tail closure and safety nets

- **PR 1.5:**
  1. `android/agent-app`: migrate the remaining
     `AgentChatViewModel.applyEvent` and
     `AskCoordinator.{onApprovalRequested, onAskRequested}` branches from
     manual `JsonObject` handling to generated `AgentEvent`
     (`ProtocolDtos.kt`), preserving safe skipping of unknown event types.
  2. `crates/pi-ast`: add unit tests for tag queries / `RepoMap` for Kotlin
     and Java; add `cargo nextest run -p pi-ast --no-default-features --features
     android-grammars` to `.github/workflows/android-apk.yml`.

### Wave 2 — Core Hardening + Guest-Path Seam

- **PR 2.1 (`ValidatedCall` + `Workspace` + `guest_mount`):**
  - Introduce parse-once `prepare_call` / `ValidatedCall` for all 14 tools,
    `ToolLimits`, `BoundedFile::Whole | TooLarge` (remove string 4 MiB
    markers), propagate `CancelSignal` into FS operations.
  - In `crates/aragent-android/src/paths.rs` (`ContainedRoot`) add optional
    `guest_mount: Option<String>` (map exact `"/workspace"` and prefix
    `"/workspace/"` → `host_root` before lexical checks, while preserving
    hard `canonicalize` + `starts_with(host_root)` and rejecting paths
    outside `/workspace`).
- **PR 2.2 (typed `FileSearch` + shared `;` splitter):**
  - Move the brace/escape path splitter from `tools/read.rs` into
    `aragent-engine/src/args.rs`.
  - Convert `FileSearch` (`file_search.rs`) to typed
    `GrepOutput`/`AstGrepOutput`/`GlobOutput` with global `skip` across all
    roots and `details` for UI; remove string sentinels `"No matches
    found"`. Keep `FollowLinks::Never` in `pi-walker`.
- **PR 2.3 (`EditEngine` + `VirtualWorkspace` + `apply_patch` D6):**
  - Extract shared `atomic_write` for `workspace.rs` and `store/blob.rs`.
  - Move matching from `workspace.rs#edit_text_sync` into
    `aragent-engine/src/edit_core/`: `DecodedText` (BOM + per-line EOL
    without converting mixed endings to CRLF, reject NUL), ladder `Exact →
    TrailingSpace → UniformIndentShift` without ambiguity fall-through
    (>1 match = error), `VirtualWorkspace` prepare-all + compensating
    rollback.
  - Add tool `apply_patch {input}` + permanent `patch` alias; update
    `ToolPresentation.kt` and `docs/contracts/`.
- **PR 2.4 (`StagingStore` D7 + `compaction.rs`):**
  - `StagedBatch` (`generation: u64`, depth cap 4, `Vec<ByteEdit>` +
    `base_hash`, fail-fast stop-on-stale D7 before the first write,
    symmetric JSON `reject`, real `ErrorCode`).
  - In `file_search.rs#ast_edit_preview_sync`: strict UTF-8 read via
    `BoundedFile` instead of lossy `read_capped`, remove extra mtime
    sorting.
  - In `compaction.rs`: truncate summarizer input from the head (keeping
    the tail before the cut), pass `max_output_tokens`, `Send`-safe RAII
    guard for `compaction_in_flight`, remove `eprintln!`.
- **PR 2.5 (passive `SnapshotStore`):**
  - Session-scoped cache (reset on `rewind`, cap 16–24 MiB,
    `LineIntervalSet`, `Arc<str>`), external drift detection (after
    `bash`/`git`) and returning the current fragment on 0 matches in `edit`
    (`enforce_seen_lines = false`).

### Wave 3 — Linux Env on `fastproot` + local projects

- **PR 3.1 (package `fastproot`, `fastproot.rs` and
  `LinuxEnvProvisioning.kt`):**
  - CI: stage the lockstep trio `libfastproot*.so` (verify SHA-256 and
    `p_align >= 0x4000`) and the minimal `arm64` Alpine minirootfs tarball;
    check/record `LICENSE` in `fastproot` and `THIRD_PARTY_NOTICES.md`.
  - `crates/aragent-android/src/fastproot.rs`: CLI wrapper + `--probe` JSON
    parser.
  - `LinuxEnvProvisioning.kt`: safe tar extraction (reject `..`, host
    absolute paths, escaping hardlinks/symlinks; atomic staging → target;
    never set `done=true` on error), DNS from `ConnectivityManager`
    (`FP_DNS`), optional image loader by SHA-256, rootfs reset.
- **PR 3.2 (`FastProotShellAdapter` + integration in `WorkspaceManager`):**
  - New `crates/aragent-android/src/linux_shell.rs` implementing `Shell`:
    persistent `libfastproot.so --clean-env --kill-on-exit -0 -r <rootfs>
    -b <host_ws>:/workspace -b <host_tmp>:/tmp -w /workspace /bin/sh`.
  - Command framing by per-call UUID marker (`printf
    '\n__ARAGENT_DONE_<uuid>__ %d\n' "$?"`), live `on_progress` +
    `BoundedText`, `cwd` in a subshell with guest ↔ host translation,
    `kill_process_group` + reset on cancel/timeout/EOF.
  - In `WorkspaceManager`: when `--probe` succeeds and rootfs exists, build
    `ContainedRoot` with `guest_mount = Some("/workspace")` +
    `FastProotShellAdapter` (keep no more than 1–2 live guest shells);
    otherwise fall back to `PiShellAdapter`. Pass `workspace_name =
    "/workspace"` into `context_build.rs` when Linux Env is active.
- **PR 3.3 (local multi-projects without SAF + Linux Env UI):**
  - Dynamic registration/removal of local roots under
    `filesDir/agent/workspace/<id>` in `WorkspaceManager`/`Bridge`.
  - Port `ProjectsPaneLayout.kt` into `agent-app` (without SAF).
  - Add a **Linux Environment** block in settings (`--probe` status, size,
    rootfs load/reset, `fastproot` / built-in `brush` switch).

### Wave 4 — targeted OMP slice

- **PR 4.1 (Thinking-level UI):** `off/low/medium/high` selector in the
  composer → `TurnPromptParams.thinking_level`; integration test for
  `reasoning_effort` passthrough through `router-android` /
  `cpa-opencode-go`; hide for models with `reasoning == Some(false)`.
- **PR 4.2 (`web_fetch`):** tool `web_fetch {url, max_bytes?, raw?}` +
  adapter `aragent-android/src/web_fetch.rs` on `router/tls.rs`, post-DNS
  SSRF blocking (loopback/private/link-local/metadata IP on every redirect,
  max 5 redirects), 4 MiB cap, shared HTML→Markdown converter with
  `eval_kernel/output.rs`.
- **PR 4.3 (`Skills`):** port `SkillSnapshot`/frontmatter into
  `aragent-engine` (clean, without `pi-agent`), scan
  `.omp/skills/**/SKILL.md` and `<configDir>/skills/**/SKILL.md`, ≤ 4 KiB
  index in `context_build.rs`, read `read("skill://<name>")` through
  `ContainedRoot`.
- **PR 4.4 (Rich Display from `eval`):** propagate `displays` from
  `EvalKernelPort` into `ToolExecution.details["displays"]`; extend
  `BlobStore` strictly for `tool.result -> data.details.displays[]` (image)
  and elision in `SessionSnapshot::elide_to_parcel_budget` at step (a);
  render images/JSON/Markdown/status in `ChatToolCards.kt`.
- **PR 4.5 (Python-to-Tool Bridge over NDJSON):** bidirectional
  `tool_call`/`tool_result` frames over `stdin`/`stdout` in `runner.py`
  (resolve `Future` in `_read_stdin` thread without deadlock) and
  `eval_kernel/kernel.rs`; dispatch through `ActorToolInvoker` (full
  `validate`/`Policy`/`ApprovalPort`/`MAX_NESTED_DEPTH` checks);
  `prelude_bridge.py` with `tool.<name>(**kwargs)` and `output()`.
- **PR 4.6 (MCP client):** port thin client over vendored `rmcp` into
  `aragent-android/src/mcp.rs` + `McpPort` in `aragent-engine` (prefix
  `mcp__<server>__<tool>`); HTTP/SSE transports (secrets in
  `RouterCredentials.kt`) and `stdio` inside `fastproot` (≤ 3 servers,
  clean `shutdown`).
- **PR 4.7 (`Subagents` + `ArtifactStore`):** `ArtifactStore`
  (`artifact://<id>` under `<sessions_dir>/artifacts/<session_id>/`);
  clean `TaskTool` in `aragent-engine` (`depth <= 1`, parallelism `<= 2`,
  `max_steps = 15`, shared `CancelSignal`, read-only `explorer` option);
  add `agent()` and `completion()` to `prelude_bridge.py`.
- **PR 4.8 (`Memory` + `session_search`):** tool `memory {op, scope}`
  (`<configDir>/memory/` and `.aragent/memory/`, ≤ 4 KiB index in
  `context_build.rs`) and streaming `session_search {query, limit?}` with a
  cache keyed by `journal_len`.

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

## Execution start: PR 1.5

Start with **PR 1.5**: check the current state of `ProtocolEventDecoder.kt`,
`AgentChatViewModel.kt`, `AskCoordinator.kt`, `crates/pi-ast/src/map.rs`,
and `.github/workflows/android-apk.yml`; write a short edit plan and
implement PR 1.5. Work may be parallelized with isolated agents; keep the
one-PR-at-a-time gate and report per-PR results.

## Recording status

- Task baseline: `bd8e259ec6` (Wave 0–1 closeout).
- At recording, `main` is `2c4bc13d`; PR 1.5 item 1 (live event migration
  to generated `AgentEvent`) is already landed. PR 1.5 item 2 (`pi-ast`
  Kotlin/Java tag/RepoMap tests + CI `android-grammars` check) and the
  reviewer P2/P3 follow-ups remain.
- Local `fastproot` reference checkout: `~/tmp/fastproot` (not vendored).
