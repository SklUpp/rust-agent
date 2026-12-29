---
title: "Large deferred-work plan (agent handoff)"
kind: archive
status: superseded
date: 2026-12-25
updated: 2026-12-29
superseded_by: "docs/status/unified-continuation-plan.md"
archived_reason: "execution moved to the Waves A-C record and the unified forward plan"
domain: cross-platform
---

# Large deferred-work plan (for agents)
> **SUPERSEDED (2026-12-27, archived; path updated 2026-12-29):** execution moved to `docs/archive/deferred-implementation-plan.md` (Waves A–C record; streams L1–L11 below mostly DONE there, L11b/C1b-2c still tracked) and the forward plan `docs/status/unified-continuation-plan.md`. This file is the 2026-12-25/26 agent-handoff snapshot — do not use as the current plan.


Finding sources: [review-registry.md](../status/review-registry.md),
[improvement-roadmap-vs-original.md](improvement-roadmap-vs-original.md),
`decomposition-optimization-plan.md` (архив вне git).
Small/medium fixes run as stream 0 and must not overlap files with the packages below.

**Статус (2026-12-27, указатель):** PR 2.3 v1 приземлён локально
(`bd3870a9`/`d444a7206f`/`c9a759b8c5`), review/push pending; полный
порт hashline OMP TS 18.1.5 (Option B, `pi-ast`) и UI polish 2026-12-27
— in progress, не landed. См. `omp-hashline-reuse-decision.md`,
`unified-continuation-plan.md`, `chat-containers-unification.md` §1.
Утверждения ниже на 2026-12-26 — исторический снимок плана.

**Статус исполнения (2026-12-26, HEAD `171dadd7` + docs):** Gate 0, Wave A
(A0–A7), B1/B2/B3, C1a–C1d, C2/C3/C4/C5/C6/C7 Slice A и C8/L11a (включая
аудит `eval_kernel` dead helpers) закрыты и записаны в
`deferred-implementation-plan.md`/`review-registry.md`/§14. 13→14 tools:
`apply_patch` добавлен `58c0cef6`/`147750e2`; `android-apk.yml` содержит
`agent-apk` (legacy-only формулировки ниже устарели). `C4b` (DataStore
UI seam) и остаток `L10b` выполняются отдельными пакетами; `L11b`/C1b-2c
остаются отложенными. Потоки ниже — исходный план; перед работой сверять
с `deferred-implementation-plan.md` и кодом.

## Package rules

- One agent per package, edits only its listed files; shared files (`ports.rs`, `protocol.rs`,
  `ChatToolCards.kt`, `AgentChatViewModel.kt`) are split into sequential steps, never parallelized.
- No local `cargo`/`gradle`/`kotlinc` on Termux: allowed `git diff --check`, `rustfmt` on touched `.rs`,
  `python3 scripts/gen-protocol-dto.py --check`; compilation/tests are CI-only.
- Mandatory double pass on own diff (PASS 1 compile/API, PASS 2 behavior/edge cases), then `reviewer` agent on
  the exact file/commit range before push. Green CI does not replace review.
- Preserve existing test behavior; when a contract intentionally changes, update tests and docs.
- End each package with an entry in `docs/architecture/minimal-agent-router-implementation.md` §14.

## Streams and dependencies

```
Gate 0 (exact-SHA CI green + APK verified + §14) ── hard blocker before waves
Wave A tails: bridge control-event priority + session.status follow-ups,
  prelude_core/prelude_bridge split, eval kernel bounded channel/teardown,
  spawn_blocking FS, L6 typed cwd (independent) ── parallel disjoint files
Wave B: D4 strict v1 Rust pack; D1 B+ router-bridge/CI pack;
  D2/D3 only after separate briefs approved
Wave C: L5a (domain/ports/ToolContext/PolicyConfig/TypedTool/diff/policy)
        → L4 (typed *Result/event DTO + generator)
        → L7 (RouterSessionController, ProtocolEventDecoder, ChatStateReducer,
              TimelineProjector; thin AgentChatViewModel)
        and UI: L8 (stability/state/main-thread I/O)
        → L10a (ToolJsonParser → kotlinx.serialization.json)
        → L9 (unified design system) + L10b (ToolRendererRegistry)
        with extension seams: WorkspaceManager, dynamic tool generation,
        optional capability ports, extensible ModelGateway, UI shell/settings
L11b legacy feature closure ── after D1; only UI/local domain helpers migrated,
  no :core:data RPC / AgentConnection / pi-agent
```

## L1 — Runtime/bridge P0 (Rust `crates/aragent-android`) — DONE (A0/A2/A3; Gate 0; см. deferred plan)

- **Goal:** remove deadlock and starvation on the 2-thread Tokio runtime; make temp/FS/channel handling race-safe.
- **Files:** `bridge.rs`, `approval.rs`, `ask.rs`, `store/{meta.rs,journal.rs,blob.rs}`, `eval_kernel/{kernel.rs,port.rs,languages.rs}`.
- **Steps:**
  1. `ChannelSink::emit`: replace blocking `SyncSender::send` on Tokio workers with non-blocking `try_send` + explicit
     resync/overflow marker (or a dedicated writer thread). Move `sink.emit` out of `pending.lock()` in
     `ApprovalQueue::request` / `AskQueue::ask` (insert pending first, emit after unlock while keeping the
     emit-before-respond invariant, or a double-check that the entry is still pending).
  2. Collapse `ApprovalQueue`/`AskQueue` into a generic `PendingGate<T>` (near-identical ~100-line implementations).
  3. Move sync `std::fs` adapter calls off Tokio workers (`spawn_blocking`/blocking executor): `store::{create,delete,fork}`,
     `workspace::{write_text,resolve_new_file}`, `stage_runner`.
  4. Unique temp names (pid/atomic counter) for `write_meta`, `heal_header_file`, `stage_runner`; atomic rename.
  5. `eval_kernel/kernel.rs`: bounded frame channel, abort reader/stderr-drain in `shutdown()`; `port.rs#ensure_sweeper`
     stops on `dispose_all()`; `CellCollector` reuses `BoundedText` from `shell.rs`.
  6. Tests: channel tests exist; add temp-race, repeated-shutdown and sweeper-stop coverage.
- **Acceptance:** no `SyncSender::send` under `pending.lock()`; CI `cargo test -p aragent-android` green; reviewer confirms
  no remaining deadlock path.
- **Risks:** `try_send` overflow semantics (must emit explicit resync/error, not silent event loss); align with Kotlin
  Binder batch cap.

## L2 — Eval policy P0 (Rust `aragent-android` policy + runner.py) — DONE (A6 baseline + D2=A final)

- **Goal:** close the `BashAwarePolicy` bypass through IPython magics (`!cmd`, `%%bash`, `%pip`, `%run`, `%writefile`, `%load`).
- **Files:** `crates/aragent-android/src/policy.rs`, `eval_kernel/runners/runner.py`, `eval_kernel/runners/prelude.py`.
- **Steps:**
  1. Fix the contract: either disable shell magics in the Android runner (safest) or translate them into commands checked
     through the same `BashPolicy` before execution. Record the decision in docs/ADR.
  2. Sync `rm -rf ~` verdict between bash and eval (currently `Allow` vs `Deny`); cover `rm -rf /..`.
  3. `runner.py`: `errors="replace"`, `_resolve_bash` must not hardcode `/bin/bash`, fix precedence bug in `_magic_who`.
  4. `prelude.py`: trim dead host-bridge code (28 KB parsed per per-call eval) keeping actually available helpers; verify
     eval tests do not depend on removed functions.
- **Acceptance:** policy/eval tests green in CI; no magic yields `Allow` bypassing BashPolicy; cold-start eval no longer
  parses removed code.
- **Risks:** `prelude.py` semantics — verify eval results, exceptions and output handling.

## L3 — Engine core P0/P1 (Rust `crates/aragent-engine`) — mostly DONE (B1, C1b-1/C1b-2a, D3, C2; см. статус выше)

- **Goal:** close remaining correctness/contract gaps after the current batch.
- **Files:** `protocol.rs`, `args.rs`, `engine.rs`, `turn_loop.rs`, `compaction.rs`, `context_build.rs`,
  `ports/{folds.rs,history.rs,sanitize.rs}`, `domain.rs`, `policy.rs`, `todo.rs`, `tools/*`, `lib.rs`.
- **Already in the current batch (verify in review):** `Retry-After` cap, `first_delta_at`, pair-start for
  truncated/cancelled/steer, `ContextOverflow` retry, `eval` exit-shell fallback, ask recommended, write nested,
  ast_edit depth-0, fork actor stop, rewind validation before cancel, append_event error, diff prefix/suffix, folds/domain.
- **Remaining large items:**
  1. `protocol.rs`: `#[serde(deny_unknown_fields)]` on every `*Params` (compatibility risk — see open decisions);
     typed `*Result` instead of hand-built `json!` (L4).
  2. `args.rs#bash_command_with_cwd`: `(cd -- ... && cmd)` must not run the tail in the old cwd when `cd` fails (use a
     group/`|| exit`), reject absolute/`..` cwd at engine level.
  3. `todo.rs`: `done/drop/rm` without `task`/`phase` must be a validation error, never "apply to every phase".
  4. `tools/*`: remove double arg parsing (`validate` + `execute`) via `ParsedArgs`; unify `read.offset` base with
     `AppPrivateWorkspace`; `glob.hidden` default matches KDoc; `web_search` description must not recommend `read` for URLs;
     `think`/`web_search` use `Shared` concurrency.
  5. `compaction.rs`: summarizer-error cooldown, RAII for `compaction_in_flight`, escape `</conversation>`, keep
     reasoning/attachments, trigger before `models.list`.
  6. `context_build.rs`: attach `Date/Workspace` to the first real user message, skip empty project-context header,
     use `Clock` instead of `SystemTime::now()`.
  7. `policy.rs`: replace 13 `PolicyConfig` fields with `default + overrides: HashMap<String, PolicyAction>`.
  8. `lib.rs`: internal modules `pub(crate) mod` (public surface: domain/ports/EngineConfig/AppHost only).
- **Acceptance:** engine tests green in CI; new test per contract (cwd, todo default, unknown fields, offset, policy overrides).
- **Risks:** offset migration, unknown-fields compatibility, compaction regressions on long sessions.

## L4 — Typed IPC (Rust protocol → Kotlin DTO) — DONE (C2; live events migrated in Wave 1 closeout 2026-12-27)

- **Goal:** remove manual `JsonObject` parsing of responses/events and the one-way schema.
- **Files:** `crates/aragent-engine/src/{protocol.rs,engine.rs,domain.rs}`, `scripts/gen-protocol-dto.py`,
  `android/agent-app/.../ProtocolDtos.kt`, `AgentChatViewModel.kt` (decoder first), tests.
- **Steps:**
  1. Declare typed `*Result` structs in Rust for all response methods (session.list/create/open/delete/rename/fork/rewind,
     turn.prompt/cancel, queue.list/drop, approval.respond, ask.respond, models.list) and typed `AgentEvent`; keep the
     wire JSON byte-identical (compare existing test snapshots).
  2. Extend `gen-protocol-dto.py` to emit result and event DTOs into `ProtocolDtos.kt`; enforce `--check` in CI.
  3. Kotlin: add typed decoder on `kotlinx.serialization` (already a dependency in `agent-app`) beside the old path;
     migrate group by group (sessions → models → events → queue/approval/ask) and delete manual branches.
  4. Remove the manual `JsonObject` response/event parsing from `AgentChatViewModel`.
- **Acceptance:** generator `--check` in CI; Kotlin decoder unit tests (valid/unknown-field/error); generated DTOs used
  by the VM; wire snapshots unchanged.
- **Risks:** large volume; incremental per-command commits with review. Depends on L3 (`protocol.rs`).

## L5 — Core boundary and OCP (Rust `aragent-engine`) — DONE (C1b-1/C1b-2a; generic TypedTool C1b-2c DEFERRED)

- **Goal:** clean `ports.rs`/tool context, remove circular dependencies and hardcoded switches.
- **Steps:**
  1. Move `Todo*`/`StagedAstEdit*`/`ToolProgressBuffer` out of `ports.rs` into `todo.rs`/`tools/ast_edit.rs`; drop
     circular re-exports.
  2. `ToolContext` (21 fields): remove `cancel_slot` (Ask returns an outcome/flag in `ToolExecution`), dead `model`,
     `outer_approved`, `PhantomData<&'a ()>`; split into smaller ports where needed.
  3. Move `summarize_tool_capped` into trait `Tool::summarize`; `PolicyConfig` per L3.7.
  4. `domain.rs`: string roles/statuses/kinds → enums (`MessageRole`, `TurnStatus`, `AttachmentKind`);
     `SessionId/TurnId/EventId` newtypes without wire changes.
  5. Public surface of `lib.rs` (L3.8).
- **Acceptance:** engine/UI contract tests green; no private types in `ports.rs`; no `dead_code` warnings.
- **Risks:** touches many tests/instruments; land in reviewed sub-steps. Depends on L3/L4.

## L6 — Typed cwd for Shell (Rust) — DONE (A4 `135a974e`)

- **Goal:** remove "pack cwd into string + reverse parse" (`args.rs#bash_command_with_cwd` ↔ `shell.rs#parse_wrapped_cwd`).
- **Steps:** add `cwd: Option<&str>` to the typed `Shell::exec_with_progress` request (or `ShellExecRequest`); `BashTool`
  passes cwd as a field; adapter validates through `ContainedRoot`; delete `parse_wrapped_cwd`; update tests.
- **Depends on:** L3.2/L5 (can be merged into L3.2 owner). **Acceptance:** relative/absolute/`..` cwd handling tested;
  shell/args tests updated.

## L7 — God-ViewModel and UI business logic extraction (Kotlin `agent-app`) — DONE (C3 `369de2b1` + fixes)

- **Goal:** split `AgentChatViewModel` (~3.7k lines, 4 roles); move timeline projection/todo parsing/autoscroll policy out of
  composables.
- **Steps:**
  1. Extract `RouterController` (start/stop/poll/router snapshot/models) and `ProtocolEventDecoder` (typed after L4) from
     the VM, keeping public methods/state stable so the screen does not change.
  2. Extract `ChatTimelineProjector` (buildTimelineRows, mergeConsecutiveThinking, summarizeTurn, todo parsing, timeline rows)
     into `core/chat-ui` or a dedicated class; composables only render state.
  3. Move scroll policy (`follow`, programmatic-scroll accounting, thresholds) into a `ChatScrollState`/VM-level holder;
     remove `programmaticScrollCount` from composition.
  4. Tests: existing + new unit tests for projector/router controller (JVM-friendly).
- **Acceptance:** `AgentChatScreen.kt` has no `summarizeTurn`/JSON/todo parsing; VM below ~2k lines; CI tests green.
- **Risks:** scroll/streaming regressions — device QA via axui/video. Depends on L4.

## L8 — Compose stability, state and sync I/O (Kotlin UI) — DONE (C4 `a7ab840b`; C4b DataStore/pending в работе)

- **Goal:** remove recomposition issues and main-thread blocking.
- **Steps:**
  1. `@Immutable` on `AgentChatUiState`, `ChatMessage`, `ToolRun`, `ChatModelOption`, `ChatAttachment`, `Ui*` models;
     immutable collections where cheap.
  2. String discriminants → enums (`themeMode`, `status`, `role`, `kind`, `errorCode`); `ToolRun.isBenignSkip()` uses a
     typed error code/flag instead of substring heuristics.
  3. `ModelPickerSheet`: move SharedPreferences read out of composition (provider/VM/async remember), stop scrolling on
     every search character (debounce/only on result change), remove duplicate TalkBack `contentDescription` on favorite.
  4. `AgentChatScreen`: `providerManagementSecret()` must not run in `remember(...)` on the UI thread; `formatSessionTime`
     uses a cached `DateTimeFormatter`; `PendingAttachmentStrip` keys by stable id, not `index+hashCode`.
  5. `TurnDigest`/`ToolExecutionCard`: eliminate double `buildToolPresentation` (build once in digest and pass it down).
  6. `TableBlock`: resolve `SelectionContainer` cell vs whole-table `.clickable` conflict; add `SelectionContainer` in
     `FullScreenDialog`; single TalkBack focus in `TodoFloatingBar`.
- **Acceptance:** compile/tests in CI; per-component review; device visual check. **Risks:** `@Immutable` may hide real
  mutations — audit all mutation sites.

## L9 — Design-system unification (Kotlin `core/ui` + screens) — DONE (C6 `8fbea7c5`; L8/L9a/L9b batches)

- **Goal:** one active design system for `agent-app` without legacy singletons or colored fills; keep legacy build
  (`-PincludeLegacy=true`) compiling.
- **Steps:**
  1. Inventory: `LocalAragent*Tokens` vs `Aragent*Tokens`; `Components.kt`/`StatusComponents.kt` (colored backgrounds,
     hardcoded strings), `RouterScreen`, `ChatComposerCore`, `ChatMessageCards`/`TimelineComponents`, `TurnDigest` (manual
     stripe), `ModelPickerSheet`.
  2. Introduce one token set (AMOLED ramp from `chat-containers-unification.md`); migrate new screens to `Local*Tokens`; keep legacy
     tokens only as a compatibility layer for `:app`.
  3. Replace colored backgrounds (`secondaryContainer`/`errorContainer`) in active screens with neutral surfaces +
     `LeftStripe` and semantic colors only for state/errors; localize hardcoded strings (`Details`, `Dismiss`, `All projects`).
  4. Replace raw `DropdownMenuItem`/manual `drawBehind` stripes with shared primitives; icons use
     `LocalAragentDimensTokens`; align padding/touch targets to 48dp.
- **Acceptance:** all `agent-app` screens use unified tokens/components; legacy opt-in build unaffected; device visual check.
- **Risks:** touches nearly every screen — land per-screen reviewed commits. After L8.

## L10 — Tool presentation registry and JSON parser (Kotlin `chat-ui`) — DONE (L10a `70fa3d5a`, C7 Slice A, L10b remainder)

- **Goal:** remove duplicated `when (toolName)` switches across files, hand-written `ToolJsonParser`, engine default drift.
- **Steps:**
  1. Unified `ToolPresentationSpec` registry (title, facts, icon, body renderer, truncation) replacing switches in
     `ToolPresentation.kt`, `ChatToolCards.kt` (`toolIconFor`), `TurnDigest.kt` (`failureTarget`).
  2. Replace `ToolJsonParser` with `kotlinx.serialization` (`JsonElement`/DTO) — add dependency to `core/chat-ui` or reuse
     `core/json`; delete the 140-line parser.
  3. Defaults: `eval.timeout` = 30 (matches engine), `withoutWorkspaceRoot` boundary `/` check, glob `hidden`.
  4. Hoist `Regex` to static `val`; `DiffLinesView` indexes `lineNumbers` by `lines`, not `rows`; `remember` heavy pure
     helpers; unify `formatSessionSize`/`formatSessionBytes`/`formatTokens` in `Formatters.kt`.
- **Acceptance:** `ToolPresentationTest` + new tests; no `ToolJsonParser`; no `Regex(...)` in hot paths.
- **Depends on:** L7/L8; not parallel with L9 in `chat-ui`.

## L11 — Dead weight and split-brain cleanup (Rust/Kotlin, parallel) — L11a DONE (partial + C8 audit); L11b pending

- **Goal:** remove unused code from the mobile artifact and freeze the split-brain decision.
- **Steps:**
  1. `aragent-android/eval_kernel/{session,types}.rs`: drop dead pi-agent methods/types (`adopt`, `execution_lease`,
     `live`, `evict`, `touch`, `generation`, `EvalBackendId`, extra `EvalError` variants) and single-variant `EvalLanguage`.
  2. `store/journal.rs`: drop `serde_json::to_value` on every `append()` (only UserMessage/overflow), share the line
     scanner with `meta.rs`, log `sync_dir` failures instead of silent `let _ =`.
  3. `router/sse/framing.rs`: remove the double `Value` wrapper/duplicate `*_value` parser (or restore a single fast path).
  4. `router.rs`: TTL/invalidation for `image_cache`/`model_windows`; cache attachment base64 decoding.
  5. Duplicates `agent-app` vs `core/native`/`feature/*`: legacy stack is frozen (`-PincludeLegacy=true`), do not
     sync new infrastructure; extracting shared `RouterClient`/`NativeLog`/`RouterCredentials` only if the user confirms.
     `RouterUrlGuard.DEFAULT_PORT = 8199` is intentional legacy (confirmed); agent-app passes 8299 explicitly.
  6. `pi-shell/minimizer`: feature-gate (already in current batch — verify).
- **Acceptance:** CI green; `.so`/eval cold-start not larger; lint/deny clean.

## Global research backlog (deferred; prepare before each stream)

Do not start these from memory or previous reports. Before each stream, run a fresh
read-only scout pass that independently re-fetches the current upstream OMP TypeScript
source at a pinned commit/tag and re-inspects the local code, then record an ADR or
options table with pros/cons before edits.

- **L4 typed IPC research:** OMP TS protocol/event schemas, generated types and
  forward-compatibility rules; compare `protocol.rs`, `gen-protocol-dto.py`,
  `ProtocolDtos.kt`, and manual `AgentChatViewModel` parsing.
- **L5 core boundary/OCP research:** OMP TS tool registry/context/policy composition;
  map against `ports.rs`, `ToolContext`, `ToolRegistry`, `PolicyConfig`.
- **L6 typed cwd research:** OMP TS shell/exec cwd contract and error semantics; map
  against `args.rs#bash_command_with_cwd` and `shell.rs#parse_wrapped_cwd` plus
  Android `ContainedRoot`.
- **L7 God-ViewModel research:** OMP TS agent/session/controller and event-projection
  boundaries; map against `AgentChatViewModel` and `AgentChatScreen` composables.
- **L8 Compose stability research:** local measurement/audit of recomposition, `@Immutable`
  mutation sites, string discriminants, sync I/O in composition, debounce/scroll keys.
- **L9 design-system research:** local token/component inventory and `chat-containers-unification.md`
  audit for legacy vs AMOLED/`LeftStripe` primitives; requires L8 decisions.
- **L10 tool presentation research:** OMP TS tool renderers/summary/facts and JSON
  parsing primitives; map against `ToolPresentation.kt`, `ChatToolCards.kt`, `TurnDigest.kt`.
- **L11b legacy stack research:** depends on the legacy-stack decision and the
  `LegacyStackAudit` inventory; do not merge legacy and new code before deciding.

## Decisions (2026-12-25)

1. **Legacy stack — DECIDED B+:** keep legacy frozen behind `-PincludeLegacy=true`,
   extract `:core:router-bridge` (canonical agent-app `RouterClient`, rewrite off
   `MainLooper + Thread.sleep` to `HandlerThread` with `quitSafely()` in `unbind()`
   + `CompletableDeferred`), move `aragent_py_launcher.c`/CI staging paths, delete
   orphan `build-aragent-lib`, preserve `RouterJni` keep-rules. Frozen legacy does
   not block L9 `core:ui/chat-ui` cleanup. Later mine only UI/local domain helpers
   (`WorkspaceSafRepository`, `ProjectsPaneLayout`, `WorkspaceFileIndex`,
   `SessionTreeSheet`, ZIP/HTML export, `LogsViewerPane`, `/slash`/`/btw`/`!bash`),
   never `:core:data` RPC, `AgentConnection`, or pi-agent.
2. **Eval magics — DECIDED 2026-12-26: `D2=A`** — full Deny on Android +
   explicit hint to use `bash`, tabular Rust/Python rules, port
   `_magic_line_indices`, do not open `%pip`/`%load`/`%run`/`%%writefile`
   (`8a2125ec`, `docs/status/eval-magics-decision-brief.md` §6; previously
   deferred, temporary baseline superseded).
3. **`read.offset` — DECIDED 2026-12-26: `D3=C`** — compatibility bridge
   (strictly 1-based args, `0` error, negative without limit → tail, inline
   selector alias compatible with `prelude.py`, conflict errors;
   `docs/status/read-offset-decision-brief.md` §6; code
   `tools/read.rs:368-385`; previously deferred, temporary baseline
   superseded).
4. **`deny_unknown_fields` — DECIDED strict v1:** add `#[serde(deny_unknown_fields)]`
   to all `*Params` + envelope, close remaining 8 tool schemas with
   `additionalProperties:false`, remove permissive default `Tool::validate -> Ok(())`,
   list accepted keys in unknown-key errors, add registry tests; never copy OMP
   drop-and-proceed.
5. **Old sessions — DECIDED no backward compatibility:** bump journal header version
   without migrators; remove `replayTimeline`, bare-array fallback in
   `parseEventBatch`, `corrupt: Option<bool>`, heavy
   `salvage_journal`/`heal_header_file` (keep torn-tail recovery only), double
   `EvalBackendId` parsing.
6. **Growth points — DECIDED keep, don't cut:** split `prelude.py` into
   `prelude_core.py` (always loaded) + `prelude_bridge.py` (only when
   `PI_TOOL_BRIDGE_URL` is present); keep `EvalLanguage` (qjs),
   `ChatTimelineItem.BashResult`, shared `:core:ui` primitives, and
   `pi-shell::minimizer` behind its Cargo feature.
7. **Process gates:** Gate 0 + light validation + reviewer gate; no local
   cargo/gradle/kotlinc; scouts must do two research passes; review exact range
   before push; explicit approval for new dependencies (`pi-ast` and `similar`
   already exist in workspace).

### Six extension seams for Wave C

- Multi-workspace `WorkspaceManager` in `aragent-android` replacing single
  `workspace_dir` in `Bridge::new`; per-project cache of
  `ContainedRoot`/`Workspace`/`FileSearch`/`Shell`.
- Dynamic tools in `router.rs`: registry generation tags instead of
  `std::ptr::eq` against static `&'static [ToolDefinition]` (unblocks MCP/plugins).
- Optional capability ports on `AppHost` (`SubagentPort`, `McpPort`, `MemoryPort`,
  `ArtifactPort`, `SettingsPort`) via `Option<Arc<...>>` setters, not ToolContext.
- Extensible `ModelGateway`: optional `thinking_level`/`max_output_tokens` in
  `ModelRequest` + shared stateless `complete_oneshot()`.
- UI shell/settings ownership: process-level `AgentRuntime` owner, sealed
  `AppDestination` replacing screen booleans, async DataStore for prefs (secrets
  stay in Keystore).
- Legacy transfer boundary per decision 1 above.

Full evidence, pros/cons, double-pass research, security audit and external proposal
caveats: [consolidated-audit-and-research.md](consolidated-audit-and-research.md)
(§10 is authoritative for the latest confirmed wave plan and seams).
