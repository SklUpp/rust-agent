---
title: "Master plan: PR 2.4 → Core hardening → External tracks (2026-12-27)"
kind: status
status: historical
date: 2026-12-27
updated: 2026-12-30
domain: cross-platform
---

# Master plan — Plan Sync, PR 2.4 → Core, External Tracks

Repository: `rust-agent`. Plan baseline: `HEAD 571bae1a` on `main`
(PR 2.3 hashline port and its post-review fixes, `2229019d` chat UI
polish/timeline/tool cards, `bbb1207f` router v8.1.38/token accounting,
`c12685db` docs sync). PR 2.4 (`cb93ba5d..665ef4ecee`) and PR 2.5
(`631e69ba..80c6350e`) are closed and verified against green CI run
`52121037351` (`32801670`) with APK `~/apk/agent-32801670/agent-app-release.apk`
(62,832,640 bytes, sha256 `573d95a97bfc9f5389634e02132130f4c69139be5d9c1e155ed493f584ec81ff`).
CI optimization + chat-ui QA alignment landed and verified on green
run `52253693488` (`7784ba4b`, all 18 jobs): fail-fast
`kotlin-compile` gate, per-module `android-unit-tests` matrix,
separate `android-lint`, split Python/QuickJS native jobs, split
rust-host legs, NDK + prepared-CPA caches; APK
`~/apk/agent-7784ba4b/agent-app-release.apk` (62,876,280 bytes,
sha256 `6456af4154c3e17bf895a67db9efc2070e6690e2894a7c919a039321ede72c2e`,
verified `OK` via `sha256sum -c`).
`fastproot` is `~/tmp/fastproot` (never vendored here).

This document is the authoritative continuation plan after the
2026-12-27 master-plan sync. It replaces the earlier Wave 1.5–4 plan
text; `status/omp-hashline-reuse-decision.md` remains the detailed
decision record for the hashline port and `status/chat-containers-unification.md`
remains the normative UI detail record.

## Consolidated forward queue (2026-12-29)

This file is the single canonical forward plan. The verbatim Phases 0–5
master plan is archived at `docs/archive/master-plan-phases-0-5-2026-12-29.md`;
its Phase 2–5 checklist is carried here. The dated RFC, architecture
audits and sync snapshots are evidence under `docs/archive/`, not
competing plans. Code and tests remain the source of factual state.

- **Phase 0 — closed:** `1-fix` compile/security wiring, attachment
  ceilings, `shared_registry` subjects; `log.rs` rotation was already
  loss-safe (verified no-op).
- **Phase 1 — done:** local tag `archive/pre-legacy-cleanup`,
  unwired `runner_qjs.js` copy under `aragent-android`, legacy crates
  (`aragent`, `aragent-jni`, `pi-agent`, `pi-iso`, `pi-grep-pattern`)
  and legacy Android modules deleted (`3e8f5537`), unused workspace
  deps pruned, `zip` retained for 3.4, `rmcp` vendor kept on disk with
  its patch line commented, `deny.toml`/`about.toml` synced, engine
  isolation CI gate added.
- **Local UI package:** digest/format/permission-mode/custom-thinking
  commits are local ahead of `origin/main`; push waits for the fresh
  independent review verdict, then CI + APK verification.
- **Phase 2 gate:** start only after owner confirmation following
  docs consolidation and the UI-package push.
- **Phase 2 — context/KV/prompting:** 2.1 `BandAssembler`
  (`Frozen`/`Stable`/`Dynamic`/`Volatile` + `BandHash`, double-render
  determinism tests); 2.2 `RosterLatch` (`Arc<[ToolDefinition]>`);
  2.3 remove async `std::fs` from `skills.rs` via `SkillReader`;
  2.4 modular `include_str!` system prompt, strengthened
  `Abort::Skipped` steer text, 23-tool schema audit.
- **Phase 3 — edit/VFS/output depth:** 3.1 single-read in
  `virtual.rs` without weakening TOCTOU/stale checks for staged
  `ast_edit`, plus nearest-fragment on zero-match; 3.2 literal probe,
  `:outline`, bounded `list()`, `MemoryUrlHandler`; 3.3 extend
  `output_sink` to `git`/`ast_grep`/`ast_edit`, check
  `session_search`/`session_export` (skip `ask`/`memory_edit`), keep
  `read` head-only and `artifact://` spill disallowed; 3.4
  `details.displays[]` + streaming ZIP export; 3.5 bounded walker/
  cancel, `pi-vcs` `read_only`, configurable gix-handle release.
- **Phase 4 — verification:** 4.1 `pi-ast` ERROR-delta sensor with
  `aragent-engine` on `android-grammars` (owner clarification);
  4.2 `write_tree` OID + `mutation_epoch` repetition guards +
  optional `StopGate`; 4.3 invariant/property/golden tests and a
  minimal deterministic eval set (see historical QA audit).
- **Phase 5 — subagents PR 4.7a:** read-only `Explorer`/`Reviewer`,
  `TaskTool`, spawn-depth/semaphore gates, isolated child
  `SessionActor`, bridged `EventSink`, cascade cancel + salvage.
- **Open tails carried from the archived RFC:** W1-G4 JNI re-escape,
  W1-G5, W2-UI-LOCK, W2-A9 (+ `read_only` audit),
  W3-RECALL/ATTACH/TRUNC+MARKER/TESTS; A3 stays frozen until device
  measurements; A20 signing is an owner action; PR 4.4 stays stopped
  until the Security Gate.

## Stage 0 — Plan Sync (this commit)

- Rewrite this plan to match the master roadmap (sections I–V below).
- Fix the official OMP `v19.8.14` tag SHA in this plan and in
  `docs/status/omp-hashline-reuse-decision.md` to
  `b5d5c0788df0edc83b960a1765eae2158de9b53e`
  (`3766207235...` is only the earlier catalog-PR merge / historical
  audit pin, never the tag).
- Run docs-only light checks: `python3 .github/scripts/check-docs.py`,
  `python3 scripts/enumerate-contracts.py --check`,
  `python3 scripts/gen-protocol-dto.py --check`, `git diff --check`.

## Mandatory working mode

1. Execute **one PR per iteration** in strict order:
   `PR 2.4 → PR 2.5 → Post-Wave-2 Audit → Phase 2 PRs 4.0–4.6 →
   External Tracks A–D`. Do not start the next PR until the current PR
   has double self-review, green CI, and a verified APK `.sha256`.
2. Before each PR, verify the actual code of the touched files at
   `HEAD`; do not rely on memory or stale signatures.
3. **CI is the first compiler.** In Termux never run heavy local
   `cargo build/test/nextest`, `gradlew`, or `kotlinc`. Locally run
   only light checks: nightly `rustfmt --check` parse on touched Rust,
   `ktlint --editorconfig .editorconfig` on touched Kotlin,
   `python3 -m py_compile` on Python, `scripts/gen-protocol-dto.py
   --check` (regenerate first after `protocol.rs`/`domain.rs`
   changes), `scripts/enumerate-contracts.py --check`,
   `.github/scripts/check-docs.py`, `git diff --check`, and a clean
   `git status`.
4. **Double self-review before push:**
   - *Pass 1 — Compile/API/Contract:* signatures, imports (especially
     `#[cfg(unix)]` / `#[cfg(target_os = "android")]`), future
     `Send`-ness, update `docs/contracts/*.md` and this plan in
     lockstep, license files (`deny.toml`/`about.toml`).
   - *Pass 2 — Edge cases/Security/UX:* cancel-safety, no host-path
     leaks, no `Policy`/`Approval` bypass, Binder/RAM budgets,
     deterministic tests.
5. **Independent reviewer gate:** a reviewer returns
   APPROVE/APPROVE-WITH-NITS for the exact reviewed range before push
   (unless the user explicitly orders a push earlier); fixes are
   re-reviewed by the same reviewer. Green CI does not replace review.
6. **After green CI:** confirm both `android-apk.yml` and
   `docs-lint.yml` are green (do not swallow failures), download the
   APK only with
   `gh run download <run-id> -n agent-apk -R SklUpp/rust-agent --dir ~/apk/agent-<shortsha>`
   and verify the `.sha256` sidecar. Record commit SHA, CI run ID, and
   APK path in this plan, then mark the PR closed.
7. **Docs and hygiene:** `docs/contracts/*.md` are always current;
   canonical git author is
   `SklUpp <243209465+SklUpp@users.noreply.github.com>`. Every
   ~30–40 commits run a unification/deadweight audit. No junk files
   (`rustc-ice-*.txt`, `B0===`, `.trash-*`) in the tree.
8. **Legacy is deleted (Phase 1):** the legacy crates and Android
   modules (`crates/{aragent,aragent-jni,pi-agent,pi-iso,pi-grep-pattern}`,
   `android/app`, `android/feature/*`, `:core/{data,native}`) no
   longer exist in the tree; donor access is via the local tag
   `archive/pre-legacy-cleanup` only, never as engine dependencies.
   `crates/vendor/rmcp` stays on disk with its patch line commented
   until the MCP port. Do not port prototype chrome from
   `docs/Chat Containers Interactive Prototype.html` (demo buttons,
   theme/sandbox switches, Reset/Running/Idle).
9. Ask the user only on a real blocker or code conflict. Never
   re-ask fixed product decisions below.

## I. Hard architectural boundaries (violation = PR rejection)

### 1. `aragent-engine` portability

`aragent-engine` has **zero** dependencies on Android, JNI, HTTP
(`reqwest`), SQLite (`rusqlite`), `fastproot`, `gix`, `russh`,
`rmcp`, or the deleted legacy stack (donor history only at tag
`archive/pre-legacy-cleanup`). All platform/network/storage
capabilities live behind ports in `ports.rs` with L3 implementations
in `aragent-android`.

### 2. Android platform profile (`agent-app`)

- `minSdk = 26`, `targetSdk = 28`, `abiFilters = ["arm64-v8a"]`,
  `useLegacyPackaging = true`.
- Three processes: UI (`dev.aragent.agent`), `:server`
  (`AgentService`), `:router` (`RouterService`).
- Every packaged `.so` and PIE ELF must pass
  `.github/scripts/check-16kb-elf.sh` (`PT_LOAD p_align >= 0x4000`,
  no `ld-linux`, no non-bionic `NEEDED`).
- APK budget: comfortably under 200–300 MB; heavy images/packages are
  lazy-downloaded on user request with mandatory SHA-256 verification.

### 3. Adaptive RAM profile (4 GB minimum, auto-detect via `ActivityManager`)

- **`4 GB` profile:** router `GOMEMLIMIT=128MiB` (not 192MiB),
  `plugin_shim` `GOMEMLIMIT=48MiB` (not 64MiB),
  `SnapshotStore = 8 MiB`, `MAX_CACHED_WORKSPACES = 2`, `1` guest
  shell, `task.maxConcurrency = 2`, `MAKEFLAGS=-j2`,
  `CARGO_BUILD_JOBS=2`.
- **`8+ GB` profile:** `192MiB` / `64MiB`, `SnapshotStore = 24 MiB`,
  `MAX_CACHED_WORKSPACES = 4`; lifting subagent limits to `4–8` only
  under the Phantom Process Killer Gate.

### 4. Binder budgets (always preserved)

- Event batch: `MAX_EVENT_BATCH_PARCEL_BYTES = 512 KiB` (UTF-16 × 2).
- Snapshot reply: `SNAPSHOT_PARCEL_BUDGET_BYTES = 384 KiB`.
- Event channel: `EVENT_CHANNEL_CAP = 1024`,
  `CONTROL_EVENT_RESERVE = 64`.
- `ProtocolEventDecoder.kt::durableSeqOrNull()` remains on the 5
  watermark events (`SessionRenamed` is intentionally excluded).

### 5. Cryptography and Termux compatibility

In `reqwest`, `russh`, and every TLS/SSH client use
`rustls-no-provider` + `ring`; never enable `aws-lc-rs` (breaks Termux
builds and duplicates crypto providers).

### 6. Security, secrets, and hooks

- User secrets (`openCodeKey`, Git HTTPS tokens, search/MCP/remote
  API keys, SSH keys) are **write-only** in `RouterCredentials`
  (Android Keystore `AES/GCM/NoPadding`, names validated by
  `^[A-Z0-9_]+$`). Never write them into `config.yaml`,
  `.git/config`, URLs, chat history, or guest env; never overwrite a
  working key before the candidate passes validation.
- No hidden auto-inheritance from `.claude`, `.cursor`, `.opencode`,
  `.gemini`; only explicit UI import with preview.
- **Hooks Security Gate:** hook format is Claude Code compatible
  (`hooks.json`), but a silent `exit 0` means "no objection" (continue
  normal `Policy`/`Approval`). Project or agent-authored hooks **cannot**
  return `allow` to bypass `Approval`/hard-deny. Any write/edit under
  `.aragent/hooks/` always requires explicit `Approval` with a diff,
  even under YOLO.
- For CLI inside `fastproot` (e.g. `claude`), use a separate revocable
  non-management CPA `api-keys` key limited to `/v1/*`; never expose
  `management_secret`.

### 7. License gate D83 (`deny.toml` / `about.toml` / `THIRD-PARTY-NOTICES.apk.txt`)

- Rust crates globally reject GPL/AGPL/LGPL in `deny.toml` /
  `about.toml` (including `GPL-2.0-with-linking-exception`).
- Separate ELF binaries executed via `fork`/`exec` without linking into
  our `.so` (native bionic `git`) are allowed only through D83: an ADR
  in `docs/decisions/architecture-decisions.md`, `COPYING` and
  dependency licenses in `THIRD-PARTY-NOTICES.apk.txt`, pinned versions
  + SHA-256 source tarballs, and a public build script in the repo.
- File icons: use only MIT **Material Icon Theme `5.41.0`**; never use
  `vscode-icons` graphics (CC BY-SA 4.0).

## II. Reuse-First Gate (permanent rule for every PR)

Before writing any nontrivial subsystem (`> 150 LOC`), check:
1. Fresh upstream OMP: tag **`v19.8.14` =
   `b5d5c0788df0edc83b960a1765eae2158de9b53e`**, `main =
   a5437f9f4403f4ea4347352bea1a2b22e7a82cd5`; frozen TypeScript
   hashline authority `@oh-my-pi/hashline 18.1.5` (`~/tmp/omp-ts-hashline-18.1.5/package/src`).
2. In-repo donors: clean crates `crates/{pi-vcs,pi-ast,pi-shell,pi-walker,pi-sys}`
   and read-only modules in `crates/{pi-agent,aragent}`.
3. Order of choice: **(A)** connect/vendor a clean MIT crate →
   **(B)** port the clean module + test vectors behind our port →
   **(C)** implement from scratch **only** after proving
   closure/platform incompatibility and recording the rationale in this
   plan before coding.

**Recorded Reuse-First decisions:**

- `edit_core/hashline`: **Option B** — clean port with MIT attribution
  in `THIRD-PARTY-NOTICES.txt`; `omp-edit` rejected (`omp-vfs` /
  `omp-xfs` / `omp-ast` closure). Landed in `b2937a95` + review fixes
  `5becb880`/`571bae1a`; details in
  `status/omp-hashline-reuse-decision.md`.
- **Local `GitPort`:** reuse `crates/pi-vcs` (update to `gix >= 0.91.0`
  + SHA-pinned `clone`). Network Git uses a separate native bionic `git`
  ELF under D83 (see PR 2.5).
- **Subagents (`TaskTool`):** Gate clause-3 rejection of wholesale OMP
  `task/executor.ts` (~6800 LOC, Bun/IRC/OAuth/MCP) and
  `pi-agent/tools/task.rs` (6499 LOC + legacy closure); port only clean
  algorithms (`parallel.ts` semaphore, `ArtifactManager`,
  `canSpawnAtDepth`, ID allocator) over our `SessionActor`.
- **MCP:** port clean `crates/pi-agent/src/mcp/` (`rmcp 3.9.0`) into
  `aragent-android` without legacy runtime (Track B).
- **Hooks / Skills / Memory / HTML→MD / Minimizer / JS runner / `@file`:**
  port/adapt `pi-agent/src/hooks.rs`, `aragent/src/skills.rs`,
  `aragent/src/memory_store.rs` (including fixing the missing
  `facts_au` trigger), `eval/output.rs::html_to_markdown`, enable the
  `minimizer` feature of `pi-shell`, use `runner_qjs.js` over the
  already-built `libaragent_qjs.so`, and copy standalone
  `WorkspaceFileIndex.kt` without connecting `:core:data`.

## III. Mandatory verification gates on every PR

1. Never run heavy local builds in Termux (`cargo build/test/nextest`,
   `gradlew`, `kotlinc`); CI is the compiler and test runner.
2. Mandatory light local checks before push:
   - `rustfmt --check` on touched Rust files;
   - `ktlint --editorconfig .editorconfig` on touched Kotlin files;
   - `python3 -m py_compile` on touched Python files;
   - `python3 scripts/gen-protocol-dto.py --check` (regenerate first
     after `protocol.rs`/`domain.rs` changes);
   - `python3 scripts/enumerate-contracts.py --check`;
   - `python3 .github/scripts/check-docs.py`;
   - `git diff --check` and clean `git status`.
3. Double self-review (Pass 1 compile/API/contract, Pass 2
   edge/security/UX) before push; independent reviewer gate per
   working mode.
4. Green CI (`android-apk.yml` + `docs-lint.yml`), APK download and
   `.sha256` verification per working mode.

## IV. Fixed product and architectural decisions

- **Q1–Q6 (already accepted):** single read-only `Ask` card; external
  search with free DuckDuckGo fallback (`router/tls.rs` stays);
  pending `approval`/`ask` survive backgrounding; `eval_kernel`
  defaults to session-mode with pure Python and no IPython magics;
  Phase 2 `D6 = apply_patch {input}` + `patch` alias, `D7 = ast_edit`
  stop-on-stale, `D1 = OMP-compatible xxh32(normalize, 0) & 0xFFFF`
  (BOM stripped before hashing, `xxhash-rust` workspace dependency),
  `enforce_seen_lines = false`; `openCodeKey` from `RouterScreen` into
  the OpenCode Go CPA plugin; `AskQuestion.hint` in the schema.
- **Crate boundaries:** `aragent-engine` portable core (zero Android,
  JNI, HTTP, SQLite, `fastproot`, `gix`, `russh`, `rmcp`, legacy
  deps); `aragent-android` L3 adapters + L4 `jni.rs`; `eval`
  (`AndroidEvalKernel`) stays on native bionic Python
  (`libaragent_py.so`) and is never wrapped in `fastproot`.
- **Unified roles:** only two model slots in settings: `default` and
  optional `fast` (falls back to `default`). `AgentRole`: `main`
  (`default`, all tools), `explorer` (`fast`, read-only,
  `max_steps = 15`), `worker` (`default`, all tools,
  `max_steps = 20`), `reviewer` (`default`, read-only + diff).
  Oneshot `compaction`/`title`/`memory_reflect` use `fast`.
- **Tools and parallel batches:** `think`, `todo`, `apply_patch`
  (alias `patch`, an edit variant — not a separate UI card),
  `web_fetch`, `task` (subagents), `retain`/`recall`/`reflect`/
  `memory_edit`, `session_search`, built-in `brush` (`PiShellAdapter`
  fallback). Batch concurrency `Shared` up to 4 in parallel,
  `Exclusive` sequentially, history in original `tool_calls` order;
  on steering, remaining batch calls get a skipped result.
- **Editing/Hashline:** `EditEngine` modes `Replace`, `ApplyPatch`,
  toggleable `Hashline` (`[path#TAG]` + `N:` + `SnapshotStore`,
  `enforce_seen_lines = false` default). No auto-routing/fallback;
  explicit mode from settings; strict closed schemas; relative paths
  only; `WriteTool` strips copied hashline prefixes. Hashline full
  port is landed; `SEEN_LINE_REVEAL_ROW_CAP = 80` + wide/unverified
  branch and the remaining `edit_core` tails landed in PR 2.4
  (`hashline/mod.rs:223,227-251`).
- **Hooks (`HookPipeline` in `aragent-engine`):** L0 Observer
  (`on_turn_start`, `on_turn_end`, `on_tool_result`); L1 Mutator
  (`before_model_call`, `run_before_mutators(call)` (`hooks.rs:333`),
  `after_tool_call`); L2 Gate (`Policy`, `ApprovalPort`,
  `run_gates(...) -> HookDecision` (`hooks.rs:342`); sequential
  `before_tool_call` is the composition of both (`hooks.rs:365-368`));
  L3 Stream Interceptor (TTSR by `matcherDigest`/`matcherEntries`,
  `repeat_gap=None` once per session / `Some(gap)` re-eligible after
  ≥gap completed turns, `reset_session` on rewind/compaction,
  `ttsr_injection` written to journal). Hooks Security Gate applies
  (section I.6).
- **Configs:** explicit import only; no auto-inheritance; UI import
  preview with MCP secrets migrated to Keystore.
- **Memory:** OMP-style `retain`/`recall`/`reflect`/`memory_edit`,
  `memory://root`, `memory://<id>`, `MemoryStore` port, local
  SQLite/FTS5 (`mnemopi` approach, `user`/`project` banks, missing
  `facts_au` trigger added, index `<= 4 KiB` in `context_build.rs`).
- **Rewind with code:** Git projects use private refs
  `refs/aragent/checkpoints/<session_id>/<turn_seq>` via git
  `write_tree` (never touch `HEAD`/branches/index); outside Git use
  file undo-log from `EditEngine`/`WriteTool` with explicit bash
  side-effect warning.
- **Agent Hub:** active-worker indicator in the chat status bar →
  BottomSheet with role, status, `lastIntent`, tokens/cost, live
  transcript on demand, `Steer`/`Kill` per worker without cancelling
  the parent.
- **Composer/UX:** slash commands (`/compact`, `/model`, `/think`,
  `/plan`, `/review`, `/rewind`, `/skill:<name>`, `/export`, `/clear`)
  + fuzzy `@` mentions of files (`WorkspaceFileIndex` ported standalone
  into `:agent-app`) and skills; smooth Markdown/code streaming with
  auto-scroll detachment, diff/artifact viewer, context/cost indicator,
  session/project export.
- **UI polish target (landed `2229019d` + status-slot test `571bae1a`):**
  Output/Diff containers `RoundedCornerShape(8.dp)` and symmetric
  padding; `BlockMaxHeight=300dp`; shorter expandable rail; standard
  green/red diff only; staged `ast_edit` header chip; normal `write`
  plain content + written line count (no diff); headers without
  trailing colon; unified display names (`Web search`, `AST grep`,
  `AST edit`); `xd://resolve/reject` shown as `xd resolve`/`xd reject`;
  facts after arguments; single-file `ast_edit` stats deduped; Read
  external-open viewer; expanded Input wraps; 6dp Input/Output gap;
  Thinking italic muted; Markdown prose non-bold; compact diff gutter;
  segment `/` path ellipsis; mono 11.5–12sp/16.5sp; status bar 40dp /
  touch 36dp with fixed 24dp indicator slot; MD3
  `CircularProgressIndicator`; model-picker overscroll guard;
  streaming block order and stable end-of-stream scroll; FAB never
  covers content. Normative detail:
  `docs/status/chat-containers-unification.md` §1.
- **Background/network/Android:** persistent FGS notification +
  `PARTIAL_WAKE_LOCK` (timeout + guaranteed release) + interactive
  `ApprovalRequested`/`AskRequested` notifications (Allow/Deny,
  quick options, `RemoteInput`) + battery-optimization prompt +
  Phantom Process Killer note; `ConnectivityManager.NetworkCallback`
  updates `FP_DNS`; `turn_loop.rs` backoff/`Retry-After` + reconnect
  banner.
- **Linux Env (B1–B5):** `fastproot` arm64 (`seccomp RET_TRAP` +
  `SIGSYS` + `svc` patching + `libfp_preload.so`, no `ptrace`);
  open-source APK `targetSdk 28` + `useLegacyPackaging=true`; minimal
  `arm64` rootfs + optional lazy images; persistent `/bin/sh` inside
  `fastproot` with YOLO default + `BashAwarePolicy` hard-deny; local
  projects only (no SAF); local projects under
  `filesDir/agent/workspace/<id>`.
- **`fastproot` contract:** pin release tag + `SHA256SUMS.txt`; fetch
  lockstep trio `jniLibs/arm64-v8a/{libfastproot.so,
  libfastproot_loader.so, libfp_preload.so}` from one release
  (requires LICENSE + tag `v0.2.0` upstream); verify `p_align >= 0x4000`;
  all interaction isolated in `crates/aragent-android/src/fastproot.rs`
  using only public CLI (`--clean-env`, `--kill-on-exit`, `-0`, `-r`,
  `-b`, `-w`, `--probe`, `--doctor`) and public env (`FP_TMP_DIR`,
  `FP_DNS`, `FP_RESOLV_CONF`, `FASTPROOT_LOADER`); never touch
  `.fp-*`/`FpConfig`/`__FP_*`/`FP_CFG_*` or launch the loader directly;
  layout `filesDir/linux/{rootfs/<profile>, overlays/<profile>, tmp}`;
  never mount `sessions/`, `router/`, `config/` into rootfs or pass
  `openCodeKey`/MCP secrets into guest env; process budget (phantom
  killer ~32): max 1–2 live guest shells, `MAKEFLAGS=-j2`,
  `CARGO_BUILD_JOBS=2`, `OMP_NUM_THREADS=2`, `HOME=/root`,
  `TMPDIR=/tmp`, `TERM=dumb`, `LANG=C.UTF-8`; fallback to
  `PiShellAdapter` if `--probe` fails or rootfs missing.
- **OMP target slice:** `Thinking-level UI`, `web_fetch`, `Skills`,
  `Rich display` from `eval`, Python-to-Tool Bridge, `MCP`,
  `Subagents`, `Memory`. Interactive terminal is out of scope until a
  separate request.
- **Deferred:** `targetSdk > 28` is explicitly postponed.

## V. Roadmap

### Completed baseline (Wave 0–1 + Wave 2 through PR 2.3)

- Waves 0–1 closeout at `bd8e259e`: CI gates
  (`android-unit-tests` in `agent-apk.needs`, `-p pi-ast` nextest,
  DTO/contract checks), Android critical fixes (single-card Ask, Write
  filename/mono, RU localization parity, `sessionStats`/`model`,
  `duration_ms`, `ACTION_STOP`, `ModelPickerPreferences` corruption
  handler, `RouterScreen` lifecycle/`openCodeKey`, dead-code cleanup),
  Rust core fixes, docs synced.
- **PR 1.5 closed** (`f431a3a3`): generated `AgentEvent` DTO migration,
  malformed `ask.requested` cancelled, dead `isDurableEventType`
  removed, Kotlin/Java pi-ast tag-query/RepoMap tests, CI
  `--features android-grammars`. CI `52019281475`; APK verified.
- **PR 2.1 closed** (`7987624f`): `ValidatedCall`, `Workspace`,
  `guest_mount`, bounded `read_whole`, layered hook pipeline L0–L3,
  actor/batch wiring, cache-only usage fix, UI alignments. Reviewers
  `RevPr21Android`/`RevPr21CoreFix`/`RevUiPr21Final` approved after
  nits; CI `52041711703`; APK verified.
- **PR 2.2 closed** (`90ed1608`): structured
  `GrepOutput`/`AstGrepOutput`/`GlobOutput`, shared brace/escape `;`
  splitter in `args.rs`, global skip/limit, `FollowLinks::Never`,
  typed ports without string sentinels. Reviewer `RevPr22` APPROVE;
  CI `52049014384` + docs-lint `52049014449`; APK verified.
- **PR 2.3 landed and pushed** (`2cf4825d`, `7247eb86`, `bd3870a9`,
  `d444a7206f`, `c9a759b8c5`, `b2937a95`, `fc3235fd`, `5becb880`,
  `571bae1a`): shared `atomic_write`, `edit_core` `DecodedText`/
  `EditEngine`/`VirtualWorkspace` prepare-all + compensating rollback,
  `apply_patch {input}` + permanent `patch` alias, OMP-compatible
  `xxh32` content tags and mode restore, full 11-file hashline port
  (Option B; `pi-ast` `core-grammars` dependency), `edit_variants`
  upstream parity, hashline review fixes (BOM row preservation,
  literal regex parity, read metadata notices, write-prefix metadata
  filtering, block-in-snapshot resolution, head/tail drift warning,
  cancellation propagation). Reviewer `RevHashlineFresh` returned
  CHANGES; fixes are committed/pushed in `5becb880`/`571bae1a`, fresh
  re-review (`RevHashlineFixes`) pending. CI on `571bae1a`:
  docs-lint `52088790891` success, Android APK `52088790835` tracked
  after sync (APK not yet verified here).
- **UI/router batch landed:** `2229019d` chat UI polish, streaming
  timeline/tool cards; `bbb1207f` CLIProxyAPI v8.1.38 update and
  router model/token accounting fixes; `571bae1a` fixed status slot
  `ChatStatusBarIndicatorSlotWidth = 24.dp` + `ChatStatusBarSlotTest`.
  `docs/status/omp-hashline-reuse-decision.md` records the full
  hashline provenance and donor authority.

### Phase 1 — Close Wave 2 (strict order)

#### PR 2.4 — `HookPipeline` × Parallel, `StagingStore` (D7), L3 TTSR, `compaction.rs`, `edit_core` tails

**Status: CLOSED (`cb93ba5d..665ef4ecee`, integration fixes `35ad7f15be`
and `665ef4ecee`).** Verified on combined green CI `52121037351`
(`32801670`, APK `~/apk/agent-32801670/agent-app-release.apk`, sha256
`573d95a97bfc9f5389634e02132130f4c69139be5d9c1e155ed493f584ec81ff`).
All five items landed:

1. **`HookPipeline` × parallel `Shared` batches — done.**
   `hooks.rs` split into `run_before_mutators(call)` (`hooks.rs:333`)
   and `run_gates(...) -> HookDecision` (`hooks.rs:342`); sequential
   `before_tool_call` = composition (`hooks.rs:365-368`). `turn_loop.rs`
   runs `Shared` sequences through a sequential pre-pass (L1 mutators
   → prepare → L2 gates → policy); `Allow` launches concurrently
  (window 4), `Ask` is deferred and executed sequentially at its
  original position between `Allow` segments; results are
   journaled via after-hooks/L0 in original `tool_calls` order.
2. **`StagingStore` (D7) + removal of internal `ast_edit {op}` —
   done.** Cap 4 with oldest eviction (`ast_edit.rs:18,126-128`),
   monotonic `generation` bumped on stage/pop/clear/finish
   (`ast_edit.rs:89-93,123,139,161,170`), `finish_resolve` stale-start
   guard (`ast_edit.rs:144-163,559`). D7 stop-on-stale: recheck
   hashes of all batch files before the first write, 0 writes on any
   stale/too-large/unreadable (`ast_edit.rs:468-526`); write failure
   retains failed + unattempted only (`:528-559`); symmetric reject
   JSON (`:337-374`). No internal `ast_edit {op}` form (closed schema
   rejects `op`, `ast_edit.rs:231-233`); resolve/reject dispatch
   directly in the write tool (`write.rs:113-116`). Bounded strict
   UTF-8 preview read landed in `da99ce99`.
3. **L3 Stream Rules (TTSR) — done (`cb93ba5d`).**
   `reset_buffer()` is a documented no-op; `reset_session(session)`
   on rewind/compaction (`hooks.rs:428-442`). `repeat_gap=None` =
   once per session; `Some(gap)` = re-eligible after ≥gap completed
   turns (`Some(0)`≡`Some(1)`); per-session in-memory state capped at
   64 sessions (`hooks.rs:196-198`). Journal `ttsr_injection` +
   interrupted-step refund (`engine.rs:1696-1712`); live event
   carries `rules` only (`domain.rs:1682-1690`).
4. **`compaction.rs` — done (`e53bcd05`).** RAII `CompactionGuard`
   replaces manual `compaction_in_flight` reset; input head-truncated
   to 256 KiB chars with explicit marker, fresh tail kept
   (`compaction.rs:24,47,84-99`); `max_output_tokens=4096` (`:41,356`);
   overflow halvings = 2 retries after the first call (`:42-44,360-364`);
   `fast_model` empty-string falls back to the turn model
   (`:337-341`, config `engine.rs:81`).
5. **`edit_core` tails — done.** `is_read_metadata_line` covers
   `N-M: ...`, "More lines in…", oversized notice and re-read suffix
   (`parser.rs:1065-1132`); `numbers_count_up_by_one` gate in
   write-strip (`mod.rs:159-175,196`); `SEEN_LINE_REVEAL_ROW_CAP=80`
   (`mod.rs:223`) + wide/unverified branches (`mod.rs:227-251,310-320`,
   columns-not-bytes in `b3455195`); landing-shift divergence
   documented (`apply.rs:293-308`, commit `8c16c924`). Indent
   (`adjust_indentation`, tab↔space) was already-satisfied pre-range
   (`text.rs:595-599`, `replace.rs:463-467`) — verified only, not
   ported in PR 2.4.

#### PR 2.5 — `SnapshotStore`, `GitPort` (`pi-vcs` + `gix >= 0.91.0`), native bionic `git` ELF (D83), `SessionMeta`

**Status: CLOSED (`631e69ba..80c6350e` + CI/CSPRNG fixes `8c00d5d3`..`32801670`).**
All packages review-approved (WP-0/WP-1a/WP-1b/WP-2a/WP-2b/WP-3/WP-4/gix);
verified on green CI `52121037351` (`32801670`, APK
`~/apk/agent-32801670/agent-app-release.apk`, sha256
`573d95a97bfc9f5389634e02132130f4c69139be5d9c1e155ed493f584ec81ff`).
Landed: gix prerequisite (`b1543585`: 0.91.0, corrected features, network transports off);
WP-0 seams + RAM profile (`GitPort` trait, `ToolContext.snapshots/
git`, JNI `total_mem_mb`); WP-1a `SnapshotStore` core (instance cap,
`LineIntervalSet`, unified xxh32 tag, `snapshot_key`); WP-1b
minting (read `[path#TAG]` in Hashline mode only, `NO_FULL_LINE=0`
sentinel, post-commit publish, move `relocate` provenance, 0-match
fragment); WP-2a `pi-vcs` hardening (pinned `git_bin`, absolute
`$PREFIX`, SHA/ref validation, checkpoint primitives, packed-refs
restore, unmerged refusal); WP-2b `AndroidGitPort` + read-only
`git` tool (15th tool) + per-turn checkpoint hook (seq = turn user
seq, state-before-turn; restore failure logged); WP-3 `SessionMeta`/
`SessionSummary` additive fields; WP-4 native git ELF build
script/CI/provisioning (D83). **Deferred inside PR 2.5 scope:**
undo-log outside Git (rewind outside a repo restores the journal
only — fail-closed, no file undo); network git operations via the
ELF (clone/fetch/push) and Keystore-token injection — provisioning
exports paths only, never credentials; `find` tool (Wave 4, PR 4.2).

1. **`SnapshotStore`:** passive cache with adaptive cap `8 MiB` on
   4 GB / `24 MiB` on 8+ GB RAM, shared `content_tag` with
   `edit_core/hashline`, `LineIntervalSet`, `enforce_seen_lines=false`
   default, reset on `rewind`; read-side `[path#TAG]` compatible with
   `READ_SNAPSHOT_HEADER_REGEX`, drift detection after bash/git,
   actual fragment on 0 matches in `edit`.
2. **Local `GitPort` (`crates/pi-vcs`):**
   - Update root `Cargo.toml` `gix` `0.85` → **`>= 0.91.0`**
     (CVE-2026-147644, CVE-2026-150678, CVE-2026-147645).
   - `crates/pi-vcs/src/git/cli.rs`: validate 40/64-hex SHA on `clone`
     (CVE-2026-86063), explicit pinned `git_bin: Option<PathBuf>` +
     env profile (never bare `Command::new("git")`).
   - Define `ports::GitPort` in `aragent-engine` (`repo_info`, `status`,
     `diff`, `log`, `read_blob`, `tracked_and_changed_files`,
     `create_checkpoint`, `restore_checkpoint`) and implement in
     `aragent-android/src/git.rs` over `pi-vcs`.
   - Read-only `git` tool (`ToolConcurrency::Shared`) + Rewind
     checkpoints via `write_tree` into private refs
     `refs/aragent/checkpoints/<session>/<turn_seq>` (never touch
     `HEAD`/index) + undo-log outside Git.
3. **Native bionic `git` ELF for network operations under D83:**
   - CI build (`aarch64-linux-android24-clang`,
     `-Wl,-z,max-page-size=16384`, `check-16kb-elf.sh`):
     `libaragent_git.so` + `libaragent_git_https.so` (static
     `libcurl` + TLS + `zlib`, no third-party `.so`) +
     `assets/cacert.pem`.
   - Provisioning in `:server` (next to `PythonProvisioning.kt`):
     symlinks `filesDir/bin/git`,
     `filesDir/libexec/git-core/git-remote-http(s)`, env
     `GIT_EXEC_PATH`, `GIT_SSL_CAINFO`, `GIT_CONFIG_NOSYSTEM=1`,
     `GIT_TEMPLATE_DIR=""`, `GIT_TERMINAL_PROMPT=0`.
   - HTTPS tokens strictly from Keystore (`RouterCredentials`) via
     one-shot `http.extraHeader` / in-memory `GIT_ASKPASS` with stderr
     redaction.
   - D83 closure: ADR in `architecture-decisions.md`, `COPYING`
     (GPLv2) + `curl`/TLS/`zlib`/CA licenses in
     `THIRD-PARTY-NOTICES.apk.txt`, SHA-256 pins of source tarballs and
     public build script.
4. **`SessionMeta` (`store/meta.rs` + `domain.rs`):** additive fields
   `pinned`, `archived`, `fork_of`, `last_turn_status`
   (`#[serde(default)]`) for `Sessions` without reading `.jsonl`.

#### Post-Wave-2 Audit PR (immediately after PR 2.5)

**Status: CLOSED (`9e2a0891..848abaec`, incl. review fixes `18f5427c`,
CI fixes `33fd0e00`, `output_modalities` passthrough `848abaec`).**
Fresh reviewer `RevPostWave2`: REQUEST-CHANGES → fixes → APPROVE-WITH-NITS.
Verified on green CI run `52158757306` (`848abaec`, all 10 jobs success;
detekt gated via `.github/detekt-baseline.xml`), APK
`~/apk/agent-848abaec/agent-app-release.apk` (62,849,700 bytes, sha256
`9584ce3b182df6c9c861dec87eadecac29bd6c0fb88158a405fb47480f59da43`).
Device-pending (not code): CPA live smoke (`model(level)`/`usage`) and
PSS measurement on a 4 GB device — do not touch GOMEMLIMIT before PSS.

- Convert `ValidatedCall` (`ports.rs:1079-1126`) to typed `ParsedArgs`
  (remove duplicate `Value` parsing in
  `write`/`edit`/`apply_patch`/`bash`/`read`/`ast_edit`/`ask`) and
  pass parsed args into `Policy::evaluate`.
- Close 3 confirmed host-path leaks in
  `aragent-android/src/file_search.rs` (`:117` `display_rel`, `:193`
  `walk_entries`, `:936` `grep_target`).
- Enable the `minimizer` feature of `pi-shell` in
  `aragent-android/Cargo.toml` (`shellMinimizer.enabled`).
- CPA v8.1.38: `go mod tidy` in `router-android` (align
  `moego v0.1.0-alpha.6`), rebuild `cpa-opencode-go.so` + shim, patch
  `model_registry.go` (`convertModelToMap("openai")`) +
  `0006-models-metadata-passthrough.patch` to pass
  `input_modalities`, `output_modalities`, `thinking`, `reasoning`
  (fixes Vision and unlocks Thinking UI).
- CI hardening: add `license-audit` and `rust-host-tests` to release
  gates, log APK size in bytes (`stat -c%s`), expand
  `enumerate-contracts.py` to check mandatory argument schemas, fix
  flaky `task_process_kill::sigkill_after_admission_abandons_once_and_does_not_reexecute`.

### Phase 2 — Local Core expansion (no external blockers)

#### PR 4.0 (Early slice 4.7a)

- `ArtifactStore` port + Android implementation (`artifact://<id>`,
  spill on overflow + range reads `:1-3000` / `:raw:1-3000`) +
  `OutputSink` middle-elision and column-cap (port OMP
  `tools/streaming-output.ts`).
- `AgentRole` (`main`/`explorer`/`worker`/`reviewer`, two slots
  `default`/`fast`), per-actor `Arc<ToolRegistry>` (replace static
  `tool_definitions()`), read-only `TaskTool` (`explorer`/`reviewer`,
  `Semaphore(2)`, ephemeral writer, fresh `todo`/`ast`/`hashline`,
  suppressed sink, progress via `ToolProgress`, no `ProtocolDtos.kt`
  changes).

#### PR 4.1 — Thinking/Vision UX + Slash/`@` + File Icons

- `router.rs`: parse `thinking` from `/v1/models`, map `"off"` →
  `"none"`, verify host-vs-plugin `reasoning_suffix` against a live
  `cpa-opencode-go.so`.
- `ChatComposerCore.kt`: Thinking selector (hidden when
  `reasoning == Some(false)`), Slash menu, fuzzy `@` autocomplete
  (copy standalone `WorkspaceFileIndex.kt` without `:core:data`).
- `core/ui/FileIcons.kt`: ~100 MIT VectorDrawable XML from
  **Material Icon Theme 5.41.0** (`tint = Color.Unspecified`, resolve
  path up to suffix `:ranges`), integrate into `ChatToolCards.kt` and
  `@` bar.

#### PR 4.2 — `read` URL/summary + local `web_fetch` + `find`

- `read`: scheme dispatcher `artifact://`, `git://`, `skill://`,
  `memory://`, `http(s)://`; `read.summarize` over
  `crates/pi-ast/src/summary.rs` (`android-grammars`).
- Local `web_fetch`: in-process `html_to_markdown`
  (`pi-agent/eval/output.rs:39`) + post-DNS SSRF protection + 4 MiB
  cap + spill into `ArtifactStore` over `router/tls.rs`.
- `find` tool: `GitPort` cascade
  (`git_scope: all|tracked|changed|staged|diff:<rev>|recent:<N>`) +
  `pi-walker` + `pi-ast` `RepoMap`; default `lexical` mode (<150 ms) +
  optional `semantic` on `fast` slot with hard `find.timeoutMs`.

#### PR 4.3 — `Skills` + explicit import + Rich Display

- `SkillStore` (port from `aragent/src/skills.rs`, `skill://`, index
  budget `<= 4 KiB` in `context_build.rs`), UI manual import of
  `.mcp.json` / `SKILL.md` / `AGENTS.md` / `hooks.json` with
  Claude/Gemini alias mapping.
- Rich Display from `eval`: `BlobStore` on
  `tool.result -> details.displays[]` + elision under 384 KiB +
  full-screen artifact viewer.

#### PR 4.4 — Python TTB + `hooks.json` on Python/`qjs`

- Bidirectional NDJSON `tool_call`/`tool_result` in
  `eval_kernel/runners/runner.py` (over existing `fd 1` capture and
  `_read_stdin`) + `kernel.rs` through `ActorToolInvoker`.
- Execute user hooks `hooks.json` (port `pi-agent/src/hooks.rs`) on
  built-in `libaragent_py.so` and `libaragent_qjs.so`
  (`runner_qjs.js`) with strict Hooks Security Gate enforcement.

#### PR 4.5 — Local `Memory` + `session_search` + Export

- `MemoryStore` (`retain`/`recall`/`reflect`/`memory_edit`,
  `memory://`): port `aragent/src/memory_store.rs` / `mnemopi`
  SQLite FTS5 (`rusqlite 0.33.0`, **must add missing `facts_au`
  trigger**).
- Streaming `session_search` (O(1) iterator over
  `store/journal.rs::read_line_capped`) and session export
  (`Markdown`/`JSONL`).

#### PR 4.6 — Android UX: `Settings`, `Sessions`, `Projects`, FGS/WakeLock/Notifications

- Catalog-driven `Settings` via JSON-RPC (`settings.catalog` /
  `settings.set` in `IAgentService.request` with live reload in
  `AppHost` + DataStore for UI prefs + Keystore write-only secrets +
  expert mode + Global/Project scopes + `aragent://` deep links).
- `Sessions` screen (from `SessionMeta`,
  `Текущий / Все / Архив`, pin/rename/fork/archive/delete, highlight
  >50 MB) and local multi-projects
  (`filesDir/agent/workspace/<id>`, no SAF).
- Adaptive 4 GB RAM profile + `AgentService`: `PARTIAL_WAKE_LOCK`
  (15 min timeout), intercept `approval.requested`/`ask.requested` in
  `:server`, interactive notifications with buttons + `RemoteInput`,
  battery-optimization UX prompt.

### Phase 3 — External tracks (after ports exist, any order; do not block Phase 2)

#### Track A — Linux Env (`fastproot`)

Unblocked only after `fastproot` repo adds `LICENSE` and tag
`v0.2.0` (`jnilibs` zip + `SHA256SUMS.txt`). Includes
`fastproot.rs`, `LinuxEnvProvisioning.kt` (must delete/clean
`etc/resolv.conf` in rootfs so `FP_DNS` works), `FastProotShellAdapter`,
forbid `EvalTool` shell fallback when `guest_mount` active,
`ContainedRoot::with_guest_mount("/workspace")`, `NetworkCallback` in
`AgentService`, `GitGuardHook`, `tools.commands` (including
`gh`/`glab`/`claude` with separate non-management loopback
`cli_api_key`), Phantom Process Killer Gate (default 1 shell /
2 workers). All `fastproot` contract rules in section IV apply.

#### Track B — External providers (MCP + Search + Remote Memory + Expert Orchestration)

Port `crates/pi-agent/src/mcp/` (`rmcp 3.9.0`, `<= 3` servers) into
`aragent-android`; Search chain (`Tavily`, `Brave`, `Exa`,
self-hosted `SearXNG` with LAN SSRF allowlist, `Parallel`, `DDG`) +
`Firecrawl`/`Jina`; Remote Memory (`Hindsight` HTTP + remote
embeddings API in `mnemopi` + `Sharpshooter`); Expert `advisor`/
`prewalk` and `retry.fallbackChains`.

#### Track C — Full Subagents (`PR 4.7b`) + `Agent Hub`

`worker` with bash, batch `tasks[]`, `yield`/`outputSchema`, new
ephemeral `subagent.*` `AgentEvent`s + regenerate `ProtocolDtos.kt`,
mobile `Agent Hub` BottomSheet (`Steer`/`Kill`), `agent()`/
`completion()` in Python prelude. Reuse-First Gate rejects wholesale
OMP `task/executor.ts` / `pi-agent/tools/task.rs`; port only clean
algorithms over `SessionActor`.

#### Track D — Hybrid Self-Hosted + SSH + Forge API

- Headless `aragent-server` over `aragent-engine` (WSS + HTTP/SSE
  fallback + SSH `direct-tcpip` tunnel,
  `session.subscribe { session_id, after_seq }` by durable seq,
  idempotent `client_msg_id`) + `RemoteAgentRuntime : AgentRuntime` in
  `agent-app`.
- Agentless SSH (`SshWorkspace`/`SshFileSearch`/`SshShell`/`SshGit`
  on `russh` with `ring` + `russh-sftp`, key-only, host-key pinning in
  Keystore, checksum-guarded write-back).
- Native Forge tools `github` / `gitlab` (REST/GraphQL, Device Flow
  OAuth in Keystore, auth-namespaced cache).

## Current execution state / next step

- Phase 0 Plan Sync: this document and the v19.8.14 SHA/status note
  in `docs/status/omp-hashline-reuse-decision.md` were committed as
  the plan-sync baseline (`571bae1a`).
- PR 2.4: CLOSED `cb93ba5d..665ef4ecee` (hooks/TTSR/StagingStore/
  compaction/hashline tails + integration fixes); verified on combined
  green CI `52121037351` (`32801670`).
- PR 2.5: CLOSED `631e69ba..80c6350e` + CI/CSPRNG fixes
  `8c00d5d3..32801670`; verified on green CI `52121037351` (`32801670`,
  APK sha256 `573d95a97bfc9f5389634e02132130f4c69139be5d9c1e155ed493f584ec81ff`).
  Undo-log outside Git and network-git via ELF deferred (PR 2.5 status).
- Post-Wave-2 Audit PR: CLOSED `9e2a0891..848abaec`; verified on green
  CI `52158757306` (`848abaec`, APK `~/apk/agent-848abaec/`, sha256
  `9584ce3b182df6c9c861dec87eadecac29bd6c0fb88158a405fb47480f59da43`).
  Typed `ParsedArgs`, argument-aware policy, ask hardening, per-actor
  registry, leak redaction, cancel propagation, minimizer, eval
  decoupling, CPA 0006/0007 metadata, enumerate-contracts schema check,
  gating lints (detekt baseline), flake hardening. Device-pending:
  CPA live smoke + 4 GB PSS measurement.
- Chat UI batch (scroll/cards/cache audit fixes, sidebar cancel-turn
  removal, StreamingDock removal): CLOSED `d0c57869..ccdd905d`
  (CardsFix, ScrollFix, parent batch `46c1d3c2`, dock removal
  `cb6a57e0`, detekt/test fixes `9fd46655`, bare-path split fix
  `ccdd905d`); reviewer `RevUiBatch` APPROVE on base batch, nit
  delta, and dock removal. Verified on green CI `52174259956`
  (`ccdd905d`, all 10 jobs success), APK
  `~/apk/agent-ccdd905d/agent-app-release.apk` (62,848,756 bytes,
  sha256 `3908827673ff524cf90a10f97c00784a69d188323241384c592a19a0d3b42277`,
  sidecar `sha256sum -c` OK). Audit dossiers:
  `docs/archive/ui-scroll-cards-audit-2026-12-28.md`,
  `docs/archive/cache-tokens-audit-2026-12-28.md`. Device-pending:
  streaming/end-turn smoothness + per-chunk recomposition cost on
  the dockless feed, CPA live smoke, 4 GB PSS measurement.
- PR-L (Logging & Diagnostics): CLOSED `11c5ab7a..5dec1aa3`
  (`:core:diagnostics` NDJSON/FlightRecorder/LogRedactor/квоты,
  Rust tracing subscriber + panic dumps, FrameMetrics/FollowState/
  PSS/ANR/exit-reasons, тихие catch закрыты, FileProvider +
  DiagnosticsExporter + 4-элементный Diagnostics UI). Двойное
  ревью тремя срезами + parent fixes (atomic gzip, redactor parity
  Rust↔Kotlin, LevelFilter/NewApi CI fixes). Зелёный CI
  `52265045122` (все джобы; docs-lint `52263630568`), APK
  `~/apk/agent-5dec1aa3/agent-app-release.apk` (62,971,148 bytes,
  sha256 `cbe244e38adbd778bce9ad65f3ce115f783a42e2806e71ee2d54294f64da98af`,
  `sha256sum -c` OK).
- Chat UI design-system PR: CLOSED. Standard в
  `docs/specs/chat-ui-design-system.md` (reverseLayout=false,
  FollowState, isActive-инвариант, архетипы/3-слотовая шапка,
  ToolDetails-контракт); реализация блоки 1–4 + walker skip
  `.aragent-tmp` закрыты (todo 21/21), зелёный CI `52253693488`,
  APK `~/apk/agent-7784ba4b/` (sha256 OK).
- Next step (мастер-план 2026-12-28, дословно:
  `docs/archive/master-plan-pr-l-pr-d-2026-12-28.md`, дельта:
  `docs/archive/master-plan-pr-l-pr-d-delta-2026-12-28.md`):
  Этап 1 — PR-L (Logging & Diagnostics: `:core:diagnostics`, NDJSON
  на процесс, Flight Recorder, LogRedactor, Rust tracing subscriber,
  краши/ANR/FrameMetrics, тихие catch, экспорт .zip) до зелёного CI
  и APK; Этап 2 — PR-D (Visual Design System: акцент `#8AB4F8`,
  Graphite, шрифты Inter/JetBrains Mono, MetaDivider без точек,
  MIT FileIcons, подсветка, ссылки http/https, detailsFactsOf,
  D83 OFL/MIT) до зелёного CI и APK. Затем PR 4.0 (Phase 2,
  `ArtifactStore` + `OutputSink`, `AgentRole` + read-only `TaskTool`,
  Reuse-First Gate) as before.
- PR-D (Visual Design System): CLOSED. Коммиты `619a9695`, `5e46cc4d`,
  `67ddf0ce`, `eccced29`, `a81922de` (тема/мокап-лестница L0–L4,
  Graphite, Inter/JetBrains Mono, MetaDivider, MIT FileIcons,
  подсветка, markdown-ссылки http/https, detailsFactsOf,
  FullTextDialog-вкладки, user bubble variant A по мокапу,
  D83-аудит). Двойное ревью (`RevPrDFollowup` REQUEST-CHANGES →
  PASS после фиксов). Зелёный CI `52300425423` (все джобы), APK
  `~/apk/agent-a81922de/agent-app-release.apk` (63,898,676 bytes,
  sha256 `7fa198f60dc0482e2d4329be377d9fda0edd3f46934988ee873756e96e417ff5`,
  `sha256sum -c` OK). Q-GREP-ICON закрыт follow-up коммитом (иконка
  `MatchRing` перед числом совпадений grep).
- PR-D пакеты 1–9 (External/рельс/шапки/тела/live/футер/оболочка/
  листы/токены по решениям владельца в
  `docs/archive/pr-d-mockup-audit-2026-12-28.md`): CLOSED. Коммиты
  `df266eaf..650a861d` (стек-dialog, без рельса тела + линия + L1,
  яркость primary + курсив `in` + иконки glob/web/ask/git, тела
  Read/Glob/Grep-аккордеоны/AST warn/Write номера/Edit разрыв/Git
  slot3/Todo метки/Ask тон/Web URL, спиннеры live + muted thinking,
  векторные стрелки футера без cost/premium, статус-бар 24dp +
  композер L2, code-card/table L1/L2, монохром чата + errSurface +
  muted/disabled). Зелёный CI `52347005336` (все джобы), APK
  `~/apk/agent-650a861d/agent-app-release.apk` (63,903,540 bytes,
  sha256 `32e9345e93e4284c5c89f6246d4073711ac402bb5c4545a4140394be6a8222f4`,
  `  sha256sum -c` OK). Scout-досье: `scout-vfs-integration.md`,
  `scout-app-server-distribution.md`, `scout-project-completeness.md`.
- Блоки 1–3 мастер-очереди (Poll/drain F1/F2/F8 + PR-L логи;
  Shell+Tokens, Cards+Cleanup; контракт): CLOSED на HEAD
  (`3652188a..563e54af`). Решения владельца: темы только
  AMOLED+Light (Graphite/System/Dynamic удалены, legacy-
  значения нормализуются в AMOLED); outline alpha из мокапа
  (.12/.26); диагностика — в боковом меню, не в статус-баре;
  ctx-pill — в TopBar (65% amber / 85% red). Контракт: typed
  `bridge.overflow` (strip-first сохранён, F1/F2/F8 целы),
  типизированные `details` (Option+skip_serializing_if,
  applied/failed раздельно, без deny_unknown_fields; git и
  write-xd отложены как json! с обоснованием), non-object
  details не дропаются в TimelineProjector, TurnSummary
  авторитетен в движке (backend verbatim при status != "open",
  локальный fallback только для legacy). Ревьюеры:
  `AcceptableWildfowl` PASS-WITH-NITS (срез C), `FreshPuma`
  PASS-WITH-NITS (срез A),   `SpatialLemming` PASS-WITH-NITS
  (срез B); все P3-находки применены.
- Блок 4 CLOSED `a0c185d7..b4f13036` + merge-фиксы: 4.1
  ArtifactStore + InternalUrlRouter ( FsArtifactStore, symlink-
  safe put/read_ranges, `artifact://` в router, spill-анкеры в
  shell/eval отложены); 4.2a web_fetch (SSRF: 6to4/NAT64/Teredo
  заблокированы) + find (limit=0 clamp, early truncation);
  4.2b skills + SQLite FTS5 memory (все три триггера сохранены,
  `facts_au` не удалён; live-cancel watcher в artifact put;
  `skills_snapshot` default fallback). `settings.catalog/
  set` — BLOCKED: нужна legacy `aragent` crate (config_cmd
  3905 + config 7107 строк), запрещена в `aragent-android`;
  engine config-reload seam отсутствует. CI-зелёный прогон
  `52387321297` на `c833482d` (clippy + все host tests + engine
  tests), APK `~/apk/agent-c833482d/agent-app-release.apk`
  (64,663,296 bytes, sha256
  `7d8fad551944501fd7f14b425882a944390835a886d82db267ab7d6d2473017a`,
  `sha256sum -c` OK). PR 4.4 (qjs + hooks.json) остаётся на
  стопе до Security Gate.
- Волна 1 (IPC/Binder v2, аудит A1/A2 + durable overflow)
  начата: байт-бюджет очереди событий 4 MiB для ordinary
  событий (control/durable освобождены, count-cap сохранён);
  `ToolResult/AssistantMessage/UserMessage/ContextCompacted`
  помечены control — delta-флад не дропает durable-карточки;
  `request()` TTL-семантика: oversized ответ не рвёт соединение
  (как drainEvents). Единая `parcel_cost` уже делегирует в
  engine (`json_string_utf16_units` ×2 +4) для events и snapshot.
  Durable-дроп: второй счётчик в sink (durable-инкремент строго
  перед общим, SeqCst), `BridgeOverflow.durable_dropped`
  (пропускается при 0, DTO перегенерирован); маркер с
  `durable_dropped > 0` идёт головой следующего батча, poll-цикл
  ресинкает снимок до применения бэклога (те же гейты, что у
  pending-overflow; провал оставляет pending-метку). Coalescing
  дельт уже существовал (StringBuilder на батч в
  ProtocolEventDecoder); single-parse: poll-fence больше не
  декодирует события второй раз (raw type-sniff
  `isDurableOrOverflowRaw`). Остаток Волны 1: нет
  (byte-budget, durable-маркер, TTL-семантика, unified
  parcel_cost, single-parse — закрыты). CI-
  зелёный прогон `52402497572` на `f7041a76`, APK
  `~/apk/agent-f7041a76/agent-app-release.apk` (64,665,128 bytes,
  sha256 `5941e551...44b17f`, `sha256sum -c` OK). Следующий шаг —
  Волна 2 закрыта `0558dc27..40afba9b` + `f09b886f` (docs):
  A7 TTSR — borrowed-buffer check без клонов на токен
  (`check_buffer`, срезы без аллокаций); A8 — бюджет удержания
  `detailsJson` 8 Mi chars в `upsertTool` (эвикция старых finished,
  файл `DetailsRetention.kt`); A9 — `WalkRequest.limit` cap в
  walker-адаптере (glob limit×8+256, grep ×2 headroom); A10 —
  worker/blocking threads по профилю (LOW 2/16, HIGH 4/32); A11 —
  per-repo git mutex в `AndroidGitPort` (serialize внутри
  spawn_blocking; `--no-optional-locks` уже был в pi-vcs); A13 —
  long markdown parse на Dispatchers.Default с plain fallback
  (>8 Ki chars, `rememberMarkdownBlocks`). A3 — только runbook
  замеров (`docs/status/go-router-ram-measurement-a3.md`): лимиты
  Go не тронуты до данных с устройства (`dumpsys meminfo` +
  `GODEBUG=gctrace=1`); найдены два расходящихся источника
  (192MiB прямой путь / 64MiB shim) — свести после замеров.
  CI-зелёный прогон `52412056994` на `40afba9b`, APK
  `~/apk/agent-40afba9b/agent-app-release.apk` (64,668,768 bytes,
  sha256 `b1a0d100...5f627`, `sha256sum -c` OK).
- Re-review `563e54af..4180bdac` (3 независимых ревьюера:
  Rust/Kotlin/security) — все находки перепроверены по коду,
  фиксы `b95dca89` + `0259d4b5`: walker cap откатан (limit
  резал path-ordered до mtime-ранжирования — нужен bounded
  ranked top-K в pi-walker, follow-up); overflow — один packed
  atomic word (durable ≤ dropped всегда); control byte-cap =
  budget + 4 MiB reserve; ephemeral backlog не реплеится на
  свежий снимок (fence по `durableResyncDone`); нет двойного
  resync-resync в одном poll; `canResyncOverflowNow` +`running`/
  `inFlightTurnRpcs`; memory port на spawn_blocking; artifact
  handler в fallback-сессиях; live-cancel put → Cancelled;
  retention budget одним проходом; markdown без сброса в plain
  при стриме; SSRF: спец-диапазоны v4 + local NAT64 + SIIT;
  skills: без symlink-dir и с cap 256 KiB; ast_grep:
  skip ≤ 10k, per-file матчи ограничены в pi-ast; UTF-8
  truncate в memory index — panic устранён. CI-зелёный прогон
  `52454265919` на `9755ca6d`, APK
  `~/apk/agent-9755ca6d/agent-app-release.apk` (64,681,140 bytes,
  sha256 `ecb80184...0b759`, `sha256sum -c` OK).
- Волна 3 (контракты и распил god-файлов) — в работе по факту HEAD
  `32355fc8`: A4 notices в APK (`aaa76ec0`), A9 bounded ranked
  walker selection, A14 сужение tokio features, A16 cap CAS
  256 MiB с eviction aged unreferenced, A17 честная фиксация
  удержанного gix handle (follow-up на pi-vcs API), characterization
  tests для details/context_build/jni wire helpers (`fd85dfd3`,
  `32355fc8`). Декомпозиция Kotlin: K1 `ToolTruncation.kt`, K2
  `TodoPresentation.kt`, K3 `JsonAccess.kt`, K4
  `GrepWebPresentation.kt`, K5 `DetailsFacts.kt` (Composable остался
  в hub), K6 `ReadWritePresentation.kt`, K7a `AskPresentation.kt`;
  hub `ToolPresentation.kt` 4301 → 1813 строк. Декомпозиция Rust:
  E1 `queue.rs`, E2 `tool_scheduler.rs`; `engine.rs` 10802 строк,
  из них production примерно до строки 2846 и 7956 строк тестов.
  Baseline detekt очищен от 239 stale ID (1781 → 1542), локальный
  verify и ktlint зелёные; финальный CI/APK по `32355fc8` —
  CI-pending на момент записи.
- Волна 3 закрыта по коду (CI/APK — прогон после пуша HEAD):
  E4 `app_host.rs` (952 строки, `c280c7b8`), E3 `session_actor.rs`
  (1552 строки, `47d77f45`; `engine.rs` — production-hub 423 строки +
  `engine/tests.rs` 7826 строк, `f4f491e3`). A8 remainder:
  `capTailAppend`/`capTailAppend3` без материализации
  `current + addition` при переполнении cap, хелперы вынесены в
  `StreamBufferCaps.kt` (detekt TooManyFunctions). A13 remainder:
  large-card presentation off-Main с fallback (`f3247cfd`; фикс
  CI-падения `52466475300` — `ecca83c1`: дубль импорта
  `Dispatchers`, spread-ключи `remember`/`produceState` заменены
  явными 14 ключами, baseline ID исправлен на
  `private fun applyEvent`). A17: `release_gix_handle` в pi-vcs
  (`Mutex<Option<ThreadSafeRepository>>` вместо `OnceLock`), Android
  релизит handle внутри `op_lock` после каждой операции
  (`dc7ce19f` + P1-фикс `def265d3`, независимый ревьюер ship); между
  операциями порт удерживает только discovery-пути. A15: единым
  движением переведены пины base64 0.23 (workspace), sha2 0.11
  (только `aragent-android`), parking_lot 0.13 (workspace +
  `pi-builtins`) — `186faa96`; дубли-группы 85 → 85 (без новых),
  пары старых версий удерживают вне-writeset транзитивные
  (`jaq-std` → base64 0.22, `pi-builtins` sha2 0.10+asm и `uucore`
  0.8 → sha2 0.10, `cached`/`prodash` → parking_lot 0.12) — все
  workspace-edges переведены. Декомпозиция Kotlin K1–K7a: hub
  `ToolPresentation.kt` 4301 → 1813 строк (сверено HEAD).
  План↔код сверка (HEAD `186faa96`): engine deps чисты (только
  facade `tracing`, без Android/JNI/HTTP/SQLite/gix), профиль
  minSdk 26/targetSdk 28/arm64-v8a/useLegacyPackaging точен,
  Binder-константы 512 KiB/384 KiB/1024 точны, `settings.catalog`
  отсутствует в коде (BLOCKED как записано).
- Честные остатки (не имитировать закрытыми): A20 release signing
  всё ещё `debug` (`build.gradle.kts:49`) — нужен release keystore
  владельца вне репо + CI secrets, внешнее действие владельца;
  A3 GOMEMLIMIT — только runbook замеров, лимиты не тронуты до
  `dumpsys meminfo` + `GODEBUG=gctrace=1` с устройства (в коде shim
  64 MiB по умолчанию, прямой путь 192 MiB — свести после замеров;
  нормативные 128/48 MiB из §I.3 кодом не достигнуты); PR 4.4
  (qjs + hooks.json) остаётся на стопе до Security Gate; PR 4.0
  `AgentRole`/read-only `TaskTool` целиком не реализованы (Block 4
  закрыл только 4.1 ArtifactStore/InternalUrlRouter и 4.2a/b срезы).
- Исправления статусов по сверке с кодом (DOC-FIX, 2026-12-29; полный
  разбор — `docs/archive/rfc-four-wave-architecture-2026-12-29.md`): A5 JNI re-escape
  конверта НЕ устранён (`jni.rs:174`, хвост W1-G4); A6 текстовый
  double-parse остался (конверт в runtime + событие в VM
  `AgentChatViewModel.kt:1880`; закрыт только fence DTO-decode);
  A8 ассистент-дельта по-прежнему `text + delta`
  (`ChatStateReducer.kt:81,122`) — закрыты только tool-буферы;
  A9 ranked действует в адаптере, walker внутри всё ещё материализует
  дерево (`pi-walker/lib.rs:793-822`); A2 oversized `request()`-ответы
  по-прежнему теряются (верхний кап 1 MiB в `engine.rs:106` не снижен,
  сплита в артефакт нет). Гейт RFC пройден (решения владельца):
  G4 = RawValue + plain UTF-16 `parcel_cost`; G5 порог 512 KiB;
  A8 → W2-UI-LOCK (MarkdownCache double-checked, DetailsRetention на
  пути снапшота, ключ `lastBlocks`); G3 latch 1.0–1.5 с; A9 heap после
  W2-TEST (+ `limit==0` при `is_file()`); аудит `read_only` в W2-TEST;
  A3 отложен до замеров; PR 4.4 стоп; A20 вне код-цикла. Фаза 3:
  DOC-FIX → W0-G1 → W0-G2 → W0-G3.
- Дельта-разбор vs исходный 4-волновой план (2026-12-29, решения
  владельца; принятое НЕ является долгом): A1 единый бюджет 4 MiB +
  4 MiB control-reserve ПРИНЯТ (12 MiB HIGH отклонён — resync при
  паузе UI дешевле; коалесценция живёт в Kotlin-декодере на poll-тик).
  A11 std-mutex вместо tokio-Mutex ПРИНЯТ (строже, все 9 операций).
  A17 release-after-op вместо LRU ПРИНЯТ (0 удержанной памяти в простое).
  `rpc_dispatch.rs` отдельным файлом НЕ выделяется — принято
  (`engine.rs` 11408 → 423 уже достигнута). A14/A15/A19 хвосты
  ПРИНЯТЫ закрытыми (транзитивные дубли jaq-std/uucore/gix не форкаем;
  `tokio-util/full` — P2 позже; `:app` отключён решением владельца).
  PRAGMA-дефолты MemoryStore (`mmap_size=0`, `cache_size`) ПРИНЯТЫ как
  дефолты SQLite; `synchronous=FULL` оставлен осознанно. `diff.rs`
  200/500 — два wire-формата, не долг. pi-agent нормализаторы —
  legacy desktop, не долг. Реальный остаток: W1-G4, W1-G5, W2-UI-LOCK,
  W2-A9 (+`read_only` аудит), W3-RECALL/ATTACH/TRUNC+MARKER/TESTS.
  Заморожено до живых замеров: A3 и параграфный стриминг (A8).
