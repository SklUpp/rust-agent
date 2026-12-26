---
title: "Unified continuation plan Q1-Q6, Waves 0-4 (2026-12-27)"
kind: status
status: active
date: 2026-12-27
updated: 2026-12-27
domain: cross-platform
---

# Unified continuation plan — Q1–Q6, Waves 0–4

Repo record of the user-provided unified continuation plan of 2026-12-27.
Scope: everything except the Wave 4 `targetSdk > 28` raise, which the user
explicitly deferred. Implementation policy: isolated agents, up to 6
concurrently, review gate before push.

Baseline: HEAD `392f62d9` at the time of recording, which already includes
`e15c346c` ("fix(ui): align tool cards with approved mockups"). Wave 0/1
Android items below must be re-verified against that commit before any
reimplementation; work already present there is not duplicated.

Status of this record (updated 2026-12-27 after Wave 0/1 closeout):
**Wave 0 and Wave 1 are closed** at HEAD `55ae12ff`/`bd8e259e` (see
"Wave 0–1 closeout" below). Waves 2–4 remain pending until their own
steps land them; the Wave 4 `targetSdk > 28` raise remains deferred by
explicit user decision.

## 1. Fixed product decisions (do not re-ask)

- **Q1 (Ask in feed):** single read-only card per
  `docs/Chat Containers Interactive Prototype.html` (questions + hints +
  selected options + `✓ Свой вариант:`), no second duplicate slot.
- **Q2 (web_search):** external search with free DuckDuckGo as default
  fallback on 404/gateway absence; keep
  `crates/aragent-android/src/router/tls.rs` (rustls + ring + webpki-roots).
- **Q3 (approval/ask in background):** on `onStop()` keep pending requests
  queued (no auto-approve); reset only on timeout / turn cancel / shutdown.
- **Q4 (eval_kernel):** session mode enabled by default
  (`ARAGENT_EVAL_SESSION` default true); remove IPython magics and parser
  from `runner.py` + `DENIED_EVAL_MAGICS` from `policy.rs` (pure Python).
- **Q5 (Phase 2 contracts):** D6 = `apply_patch {input}` + permanent `patch`
  alias; D7 = `ast_edit` stop-on-stale; D1 = FNV-1a (no new dependency);
  `enforce_seen_lines = false` by default.
- **Q6 (openCodeKey and AskQuestion.hint):** keep `openCodeKey` plumbing
  from router UI to CPA plugin OpenCode Go and expose in `RouterScreen`;
  add optional `hint` field to Rust `AskQuestion` and regenerate
  `ProtocolDtos.kt`.

## 2. Visual audit (12 screenshots)

- Incomplete Russian localization (`values-ru/strings.xml` only 11 strings):
  English leaks `Message` (composer), `waiting 2s` (AskSheet), `50 lim 50`
  (Glob), `User selected:` (Ask feed).
- Ask duplicate/raw output (`ChatToolCards.kt`): both `User selected: ...`
  and `1. ...` shown.
- Extra chevron/collapsible inside modal `AskSheet` (`AgentSheets.kt`):
  `AskCard` renders `PromptCardShell` with chevron in bottom sheet.
- Empty 48dp MoreVert row above every assistant answer and Thinking block
  (`ChatTimelineComponents.kt`).
- Write card (`ChatToolCards.kt`): header lacks filename (unlike Edit);
  body `draft: hello from write tool` rendered bold proportional instead of
  monospace code.
- Mid-line clipping in `ScrollableBlockBody` (`BlockContainers.kt`): Glob
  top line / Bash bottom line cut in half without soft fade; `[↗]` floats
  over text on right.
- Over-bold weight with Android 12+ Bold Text: assistant body and headers
  overly bold due to direct `SemiBold`/`Bold` bypassing
  `normalizedFontWeight`.
- Bottom jump FAB (`↓ N`) overlaps right side of cards: AstGrep (`meta:`)
  and long Todo items.

Note: `e15c346c` (already in the baseline HEAD) touched the mockup-related
UI files above. Which of these eight items remain open is to be confirmed
by the Android step against current HEAD, not assumed from this list.

## 3. Wave 0 — critical bugs, CI gates, contract sync

### CI (`.github/workflows/android-apk.yml`)

- Add `android-unit-tests` to `agent-apk.needs`. **Done with this record.**
- Add `-p pi-ast` to host nextest. **Done with this record.**

### Android critical

- `ChatToolCards.kt` + `ToolPresentation.kt`: `isAsk` → single read-only
  card per prototype (Q1); add `"apply_patch" -> "ApplyPatch"` to
  `toolDisplayName`; `TodoBodyView` counter `Row` → `FlowRow`; Write shows
  filename in header and monospace code in body.
- `AgentChatViewModel.kt`: `createSession()` initialize
  `sessionStats = UiSessionStats()` instead of `null`; on
  `assistant.message` update `totalTokens`, `cost`, `premiumRequests`,
  `durationMs`, and set `model` in the `messageId != null` branch too.
- `TimelineProjector.kt` + `AgentChatViewModel.kt` + `ChatToolCards.kt`:
  propagate `duration_ms` from `TimelineItem.Tool` and live `tool.result`
  into `ToolRun`; remove computing from `finishedAt - startedAt`.
- `AgentService.kt` + `AndroidAgentRuntime.kt`: on notification
  `ACTION_STOP` notify UI of stop (Stopped/Disconnected + `unbindService`)
  so UI does not hang on dead native runtime.
- `ModelPickerPreferences.kt`: add
  `corruptionHandler = ReplaceFileCorruptionHandler { emptyPreferences() }`.
- `RouterScreen.kt`: replace `LocalContext.current as? LifecycleOwner`
  with `LocalLifecycleOwner.current`; hook up `saveOpenCodeKey` /
  `clearOpenCodeKey` from `AgentChatScreen.kt` (Q6).
- `BlockContainers.kt`: resolve conflict between outer
  `Modifier.clickable` and `SelectionContainer` in `ScrollableBlockBody`.
- `PythonProvisioning.kt`: do not set `done = true` when `python314.zip`
  extraction fails.
- `android/agent-app/src/main/res/values-ru/strings.xml` + `:core:chat-ui`
  RU resources: translate `composer_placeholder_message`,
  `approval_waiting_seconds/minutes`, Glob (`lim`), and remaining
  active-screen strings.

### Rust critical

- `aragent-android/src/web_search.rs`: implement free DuckDuckGo HTML
  fallback on 404/unavailability of `/v1/search` loopback gateway (Q2),
  keep `tls.rs`.
- `aragent-engine/src/diff.rs` + `tools/edit.rs`: add LF normalization in
  `edit_context` and `replacen` fallback branch.
- `aragent-engine/src/args.rs` + `ports.rs`: check `args.is_object()` in
  `ensure_only_keys`; remove `max_text_bytes: usize::MAX` from
  `ToolContext::new`.
- `aragent-engine/src/policy.rs` + `Cargo.toml`: replace hardcoded
  `KNOWN_TOOLS` with `shared_registry().by_name(tool)`; remove unused
  `thiserror` from `aragent-engine/Cargo.toml`.
- `aragent-engine/src/domain.rs` + `tools/ask.rs`: add optional
  `hint: Option<String>` to `AskQuestion`; run
  `python3 scripts/gen-protocol-dto.py` (Q6).

**DoD Wave 0:** green CI (`android-unit-tests` + `pi-ast` +
`gen-protocol-dto.py --check` + `enumerate-contracts.py --check`); tests
for `sessionStats`, `model` during streaming, `duration_ms`, `isAsk`,
DuckDuckGo fallback, `ACTION_STOP`.

## 4. Wave 1 — simplifications, perf, debt cleanup

### Simplification / IPC

- `RouterCredentials.kt`: remove Keystore AES-GCM for local loopback
  tokens `api_key`/`management_secret` (keep Keystore only for user
  `openCodeKey`).
- `aragent-android/src/approval.rs` + `ask.rs` + `MainActivity.kt`: do not
  reject pending approval/ask on `onStop()` (Q3); remove double
  `lock_pending` in `PendingGate::register`.
- `RouterClient.kt` + `AndroidAgentRuntime.kt`: convert `start`/`stop`/
  `status` from `runBlocking` to suspend; cancel `routerStartScope` in
  `close()`.
- `store/{meta,blob,journal}.rs`: remove `sync_all`/`sync_dir` from cache
  write `write_meta`; simplify `BlobStore::gc_unreferenced`; move
  `BlobStore`/`write_meta` to `spawn_blocking`; in `journal.rs#append`
  skip `serde_json::to_value` for events without nesting.

### eval_kernel cleanup (Q4)

- Enable session mode by default in `eval_kernel/port.rs`; wire
  `Kernel::start_with_timeout` from remaining `request.timeout_ms`.
- Delete `prelude_bridge.py`, `PI_TOOL_BRIDGE_URL` plumbing, dead helpers
  in `prelude_core.py` (`output()`, `_apply_query`, `PI_EVAL_LOCAL_ROOTS`,
  bridge stubs).
- Delete IPython magic parser/registry from `runner.py` and
  `DENIED_EVAL_MAGICS` from `policy.rs`.

Note on Q4 vs the D2 brief: `docs/status/eval-magics-decision-brief.md`
records the 2026-12-26 decision (Option A: full Deny for shell/file
magics). Q4 supersedes the *implementation shape* (pure Python, no magic
parser at all) without reopening the deny posture; the Wave 1 eval_kernel
step must reconcile both texts when it lands.

### Android UI/ViewModel perf & cleanup

- `AgentChatViewModel.kt` + `ProtocolEventDecoder.kt`: switch live events
  to generated `AgentEvent` (`ProtocolDtos.kt`), remove legacy fallbacks
  (`data.*`, camelCase usage), delete dead `fetchModels()` and duplicate
  `modelProviders`/`modelDisplayNames` maps.
- `AgentChatScreen.kt` + `ChatScrollPolicy.kt`: collapse double
  `stickToBottom` + `follow` automaton into one `follow`.
- `AgentSheets.kt`: remove collapsible `PromptCardShell` inside modal
  `AskSheet`.
- `ChatStatusBar.kt`: move `StatusWaveDotIndicator` to Canvas (0
  recompositions while generating).
- `ChatTimelineComponents.kt` + `BlockContainers.kt`: ThinkingBlock
  `flat = true`, `bordered = false`; ApprovalArgsPreview on `Surface` and
  delete `BlockStack`; remove empty 48dp MoreVert row in
  `AssistantMessageCard(compact = true)`.
- `ToolPresentation.kt` + `ChatToolCards.kt`: parse `detailsJson` once in
  `buildToolPresentation`, extract `isStaged` and constant Regex, wrap
  `fileLineNumbers` in `remember`; apply `normalizedFontWeight` to direct
  `FontWeight`.
- Delete dead code: duplicate `ThresholdScrollGate`, `GroupExpansion*`,
  `groupedChildLabel*`, `insertHeaderBreaks`, `TruncatedFooterKind`,
  `TurnDigest.outcome/digestIsCancelled`.

### Rust core perf

- `turn_loop.rs`: remove per-step cloning of `Vec<Message>` (use
  `Arc<[Message]>`/`Cow`).
- `router.rs`: stop hashing full 2.7 MiB base64 strings in cache.

### Docs sync

- Fix duplicate `updated:` in `eval-magics-decision-brief.md` and
  `read-offset-decision-brief.md`. **Done with this record.**
- Update `design-patterns.md`, `deferred-implementation-plan.md`,
  `patterns.md`, `review-registry.md`, `chat-containers-unification.md`.
  **Done (2026-12-27, HEAD `bd8e259e`)**; facts described from code at
  that HEAD, historical notes retained.

### Wave 0–1 closeout (2026-12-27)

- CI gates landed: `android-unit-tests` in `agent-apk.needs`, `-p pi-ast`
  in host nextest, `gen-protocol-dto.py --check` +
  `enumerate-contracts.py --check` gated; `check-docs.py` green.
- Android critical + UI/perf/cleanup landed: single-card Ask, Write
  filename/mono, MESSAGE/Glob/Todo/RU localization parity, `sessionStats`/
  `model`/`duration_ms` propagation, `ACTION_STOP` routing + disconnect,
  `ModelPickerPreferences` corruption handler, `RouterScreen` lifecycle +
  `openCodeKey`, `BlockStack` removal, `normalizedFontWeight` on remaining
  direct weights, `detailsJson` parse-once, dead-code cleanup.
- Live-event path now decodes every generated `AgentEvent` at
  `ProtocolEventDecoder.decodeAgentEvent` and dispatches typed events in
  `AgentChatViewModel.applyEvent`/`AskCoordinator` (manual raw event
  field parsing removed; malformed/legacy `data.*`/camelCase frames are
  dropped, not reconstructed). `bridge.overflow` stays a raw marker
  stripped before DTO decode.
- Rust core Wave 0/1 landed: DuckDuckGo search fallback, LF normalization,
  `ensure_only_keys` object check + limits, `KNOWN_TOOLS` via registry,
  `AskQuestion.hint`, approval/ask background retention, eval_kernel
  session-mode default + pure-Python Q4 surface, store fast paths
  (`BlobStore::gc_unreferenced` keeps its 60 s grace/trash safety by
  design), `turn_loop` `Arc<Vec<Message>>` mirror (no per-step message
  clones), router cache keys without full base64 hashing.
- Documented residuals (not blockers for Wave 2): `Tap-to-viewer` final
  pass in `BlockContainers.kt` has no automated Compose UI test (manual/
  instrumented check only); `TurnDigest`/`ChatTimelineComponents` unit
  tests cover logic but not device rendering; a few legacy terminology in
  older historical docs remains marked as history.

## 5. Wave 2 — Phase 2 Core Hardening (PR 2.1–PR 2.5)

- **PR 2.1 (ValidatedCall + Workspace seam):** single parse-once
  `prepare_call` for all 14 tools; `ToolLimits`;
  `Workspace::resolve_path`; `BoundedFile::Whole | TooLarge` (no string
  4 MiB marker); `CancelSignal` in FS operations.
- **PR 2.2 (typed FileSearch + shared `;` splitter):** move brace/escape
  splitter from `tools/read.rs` into `args.rs`; structured
  `GrepOutput`/`AstGrepOutput`/`GlobOutput` with global skip across all
  roots and details for UI (drop `"No matches found"` sentinels).
- **PR 2.3 (EditEngine + VirtualWorkspace + apply_patch D6):** move
  matching from `workspace.rs#edit_text_sync` into
  `aragent-engine/src/edit_core/` over `write_atomic_sync` (shared
  `atomic_write` with `workspace.rs` and `store/blob.rs`); `DecodedText`
  (BOM + per-line EOL without converting mixed files to CRLF + reject
  NUL); ladder `Exact -> TrailingSpace -> UniformIndentShift` without
  ambiguity fall-through; `VirtualWorkspace` prepare-all + best-effort
  compensating rollback; `apply_patch {input}` + permanent alias `patch`
  (Q5).
- **PR 2.4 (StagingStore for ast_edit + compaction.rs):** `StagedBatch`
  with `generation: u64`, depth cap 4, `Vec<ByteEdit>` + `base_hash`,
  fail-fast stop-on-stale (D7), symmetric JSON reject, propagate real
  `ErrorCode`; in `file_search.rs#ast_edit_preview_sync` exact UTF-8 read
  via `BoundedFile` instead of lossy `read_capped` and avoid 5s mtime
  sorting; in `compaction.rs` truncate input from tail,
  `max_output_tokens`, RAII guard `compaction_in_flight`, structured
  diagnostics instead of `eprintln!`.
- **PR 2.5 (passive SnapshotStore):** session-scoped (reset on rewind, cap
  16–24 MiB, `LineIntervalSet`, `Arc<str>`), external drift detection
  (bash/git), return actual file fragment on 0 matches in edit
  (`enforce_seen_lines = false` default, Q5).

## 6. Wave 3 — high-ROI extensions (after Wave 2)

- Secret scrubbing on `ModelGateway::stream`: port `KnownSecrets` from
  legacy.
- RepoMap / bounded workspace tree: with Kotlin/Java tag tests in
  `pi-ast`.
- Plan mode: over `Policy::evaluate` without new tools/protocol changes.
- Read-only Skills (`skill://` containment): after trust model is fixed.
- PR6 (ToolProfile + code_search/exp_edit): strictly feature-flagged with
  session-header profile pin and kill criteria by measurements.

## 7. Wave 4 — product tails and Android SDK perspective

- Thinking-level UI: after verifying passthrough in CLIProxyAPI.
- Legacy UI migration (L11b): `WorkspaceSafRepository`,
  `ProjectsPaneLayout`, `WorkspaceFileIndex`, `LogsViewerPane` (without
  `:core:data`/RPC/`pi-agent`).
- **DEFERRED by user:** raising targetSdk > 28 preparation.
  (`libaragent_py.so`/`libaragent_qjs.so` already W^X-compatible;
  requires explicit `sh`/`python3` instead of `./script` in writable
  workspace and device QA of C4b migration — do not start now.)
