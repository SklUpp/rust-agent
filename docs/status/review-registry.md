---
title: "Сводный реестр находок аудита (сквозной ревью-леджер)"
kind: status
status: active
date: 2026-12-25
updated: 2026-12-25
domain: android
---

# Consolidated audit finding registry (2026-12-25)

Cross-crate review ledger transcribed from reviewer reports (chunks 02a–04 + pi-shell + chat-ui + legacy).
Status legend: findings are **open** unless a later fix batch resolves them; check code before acting.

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
- `compaction.rs` — no cooldown after a summarizer error (hits the model every step); manual reset of `compaction_in_flight` instead of RAII; drops reasoning/attachments; does not escape `</conversation>`; trims only at `User`; does not trigger before `models.list`.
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
- `tools/write.rs#wrap_nested` — duplicates `details` inside `details["nested"][0]` (2^d growth on nested `xd://`); formats `error.code` via `Debug`; redundant `std::mem::take`.
- `tools/bash.rs` — allows absolute/`..` cwd and packs it into the command string.
- `tools/web_search.rs` — `description()` tells the model to read URLs with `read`, which cannot read URLs; `Exclusive` concurrency.
- `tools/think.rs` — `Exclusive` concurrency instead of `Shared`.
- `tools/ask.rs` — does not bounds-check `recommended` (`0..options.len()`); with ≥2 questions `custom_input` discards `selected_options`.
- `tools/ast_edit.rs` — `validate()` accepts the internal `op: resolve|reject` form at depth 0 (triggers `Policy::Ask` before rejection); `truncate_head` on the constant `"No replacements made"`.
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

- [engine-review-chunk-02bc.md](engine-review-chunk-02bc.md)
- [engine-review-chunk-03.md](engine-review-chunk-03.md)
- [ui-review-chunk-04.md](ui-review-chunk-04.md)
