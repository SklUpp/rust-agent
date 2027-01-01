use std::{
	collections::HashMap,
	future::Future,
	pin::Pin,
	sync::{Arc, Mutex},
	time::Instant,
};

use serde_json::Value;

use crate::{
	args::{approval_prompt_text_with, summarize_tool_with},
	domain::{AgentEvent, ApiError, ApprovalTier, ErrorCode, Result, ToolCall, now_ms},
	edit_core::EditSettings,
	engine::{SessionActor, elapsed_ms, prepare_depth0_call},
	hooks::{AfterToolCall, BeforeToolCall, HookDecision, HookPipeline},
	policy::PolicyAction,
	ports::{
		ApprovalDecision, ApprovalPort, ApprovalPrompt, CancelSignal, EventSink, MAX_NESTED_DEPTH,
		ParsedArgs, Policy, ToolContext, ToolExecution, ToolInvoker, ToolProgress, ValidatedCall,
		is_cancelled, wait_cancelled,
	},
	tools::{execute_todo_with_state, prepare_call_with},
};

/// Policy subjects for a prepared call: the plain extraction, plus
/// — for a `write` resolving a staged batch (`xd://resolve`) — one
/// `FsWrite` subject per file actually sitting in the staging
/// store, so a staged write into a gated tree (hooks dir) is
/// judged on its real targets, not the `xd://` scheme path.
/// `FsWrite` paths under the guest mount root (e.g.
/// `/workspace/deny.toml`) are stripped to workspace-relative form
/// before any policy consumer sees them.
pub(crate) fn subjects_for_call(
	prepared: &ValidatedCall,
	staging: &crate::tools::StagingStore,
	guest_mount: Option<&str>,
) -> Vec<crate::policy::CallSubject> {
	let mut subjects = crate::policy::call_subjects(prepared.name(), prepared.arguments());
	if matches!(prepared.parsed(), ParsedArgs::Write { device_name: Some(name), .. } if name.eq_ignore_ascii_case("resolve"))
	{
		for batch in staging.snapshot() {
			for file in &batch.files {
				subjects.push(crate::policy::fs_write_subject(prepared.name(), &file.path));
			}
		}
	}
	if let Some(mount) = guest_mount
		.map(|mount| mount.trim_end_matches('/'))
		.filter(|mount| !mount.is_empty())
	{
		let prefix = format!("{mount}/");
		for subject in &mut subjects {
			if subject.capability != crate::policy::Capability::FsWrite {
				continue;
			}
			let stripped = subject
				.canonical_path
				.as_deref()
				.and_then(|path| path.strip_prefix(&prefix))
				.map(str::to_string);
			if let Some(stripped) = stripped {
				subject.canonical_path = Some(stripped);
			}
		}
	}
	subjects
}

/// Approval prompt context derived from call subjects: remembered
/// patterns, subagent origin, and tier (protected writes and
/// exec-capable subjects are `ActionRequired`).
fn approval_context(
	subjects: &[crate::policy::CallSubject],
	session_id: &str,
	protected: bool,
) -> (Vec<String>, Option<String>, ApprovalTier) {
	let tier = if protected
		|| subjects
			.iter()
			.any(|subject| subject.capability == crate::policy::Capability::Exec)
	{
		ApprovalTier::ActionRequired
	} else {
		ApprovalTier::Routine
	};
	let origin = session_id
		.strip_prefix("s-sub-")
		.map(|_| crate::app_host::short_subagent_id(session_id).to_string());
	// Protected writes always prompt (cache recompute), so offering
	// rememberable patterns for them would promise persistence that
	// can never take effect.
	let patterns = if protected {
		Vec::new()
	} else {
		crate::policy::subject_patterns(subjects)
	};
	(patterns, origin, tier)
}

/// Buffered live-progress state for one bash call: the progress
/// callback appends chunks and emits at most once per
/// `TOOL_UPDATE_MIN_INTERVAL`; the engine flushes the tail after
/// exec returns. Engine-local (no longer a `ToolContext` field):
/// `make_tool_context` returns it alongside the context for the
/// caller's post-exec flush.
pub(crate) struct ToolProgressBuffer {
	pub pending:   String,
	pub last_emit: Option<Instant>,
}

/// One executed depth-0 call: its execution plus the final
/// (post-mutator) arguments it ran with, so the journaled result
/// (`append_tool_result`) and live consumers report the mutated
/// call rather than the model's raw `ToolCall`.
pub(crate) struct ExecutedCall {
	pub execution: ToolExecution,
	pub arguments: Value,
	/// True when the tool actually ran (false for hook/policy/
	/// approval blocks and prepare failures): project `PostToolUse`
	/// rules fire only for calls that executed.
	pub executed:  bool,
}

impl SessionActor {
	pub(crate) async fn execute_call(
		&mut self,
		turn_id: &str,
		call: &ToolCall,
		cancel: &CancelSignal,
		cancelled: &mut bool,
	) -> Result<ExecutedCall> {
		// L1/L2 tool hooks run before validation so a mutator can repair
		// arguments and a gate can reject without side effects; the
		// prepared call always sees the final (post-mutation) args, and
		// the returned `ExecutedCall` carries them so the journaled
		// result and live events report the mutated call.
		let mut arguments = call.arguments.clone();
		let mut blocked_reason: Option<String> = None;
		if self.hooks.has_tool_hooks() {
			let subjects = crate::policy::call_subjects(&call.name, &arguments);
			let decision = self.hooks.before_tool_call(&mut BeforeToolCall {
				session_id: &self.session_id,
				turn_id,
				call_id: &call.id,
				tool: &call.name,
				arguments: &mut arguments,
				subjects,
			});
			if let HookDecision::Block { reason } = decision {
				blocked_reason = Some(reason);
			}
		}
		if blocked_reason.is_none() && self.hooks.has_project_hooks() {
			let hooks = Arc::clone(&self.hooks);
			if let HookDecision::Block { reason } = hooks
				.project_pre_tool(&self.session_id, turn_id, &call.id, &call.name, &arguments, cancel)
				.await
			{
				blocked_reason = Some(reason);
			}
		}
		// `ToolStarted` after the mutator pass but before
		// validation/policy, carrying the final arguments, so denied
		// or invalid calls pair start+result for live consumers too
		// (journal unchanged; the concurrent read-only path emits its
		// own starts and never reaches here).
		self.emit(AgentEvent::ToolStarted {
			session_id:   self.session_id.clone(),
			call_id:      call.id.clone(),
			name:         call.name.clone(),
			arguments:    arguments.clone(),
			args_summary: summarize_tool_with(&self.registry, &call.name, &arguments),
			ts:           Some(now_ms()),
			step_index:   self.current_step_index,
		});
		if call.id.trim().is_empty() {
			return Ok(ExecutedCall {
				execution: ToolExecution::failed(ApiError::invalid_request("missing tool call id")),
				arguments,
				executed: false,
			});
		}
		if let Some(reason) = blocked_reason {
			return Ok(ExecutedCall {
				execution: ToolExecution::failed(ApiError::new(ErrorCode::Denied, reason)),
				arguments,
				executed: false,
			});
		}
		// MCP gate (ATT-45 8.2): dynamic `mcp__*` calls fail closed
		// unless the live roster proves the server enabled + trusted
		// with no rug-pull and the tool enabled + not denied. This
		// runs before prepare/policy so an untrusted, changed,
		// removed, or unpinned tool can never reach the port, even
		// when a stale proxy still sits in the actor registry.
		if call.name.starts_with("mcp__") {
			if let Some(reason) = mcp_call_block_reason(&self.mcp, &call.name).await {
				tracing::info!(
					ev = "mcp.call_blocked",
					sid = %self.session_id,
					turn_id = %turn_id,
					cid = %call.id,
					tool = %call.name,
					reason = %reason,
				);
				return Ok(ExecutedCall {
					execution: ToolExecution::failed(ApiError::new(ErrorCode::Denied, reason)),
					arguments,
					executed: false,
				});
			}
			// MCP calls always require interactive approval; a YOLO or
			// Accept `Allow` verdict must not bypass the Prompt mode floor
			// (mirrors the nested `xd://` invoker and approval path).
			if !matches!(self.policy.mode(), crate::policy::PermissionMode::Prompt) {
				return Ok(ExecutedCall {
					execution: ToolExecution::failed(ApiError::new(
						ErrorCode::Denied,
						"mcp tool requires interactive approval (prompt mode)",
					)),
					arguments,
					executed: false,
				});
			}
		}
		let prepared = match prepare_depth0_call(&self.registry, &call.name, &arguments, &self.config)
		{
			Ok(prepared) => prepared,
			Err(error) => {
				tracing::warn!(
					ev = "tool.prepare_failed",
					sid = %self.session_id,
					turn_id = %turn_id,
					cid = %call.id,
					tool = %call.name,
					error_code = ?error.code,
				);
				return Ok(ExecutedCall {
					execution: ToolExecution::failed(error),
					arguments,
					executed: false,
				});
			},
		};
		if matches!(prepared.parsed(), ParsedArgs::EditHashline { .. }) {
			let mode = if self.turn_model.is_empty() {
				self.latched.edit_mode
			} else {
				self.effective_edit_mode(&self.turn_model)
			};
			if mode != crate::edit_core::EditMode::Hashline {
				let message = format!(
					"edit {{input}} (hashline) requires Hashline edit mode, current mode is {}; use \
					 apply_patch for an atomic multi-file edit, or parallel edit calls with path+edits \
					 for same-file batches",
					mode.label()
				);
				return Ok(ExecutedCall {
					execution: ToolExecution::failed(ApiError::invalid_request(message)),
					arguments,
					executed: false,
				});
			}
		}
		let subjects =
			subjects_for_call(&prepared, &self.staging_store, self.workspace.guest_mount());
		let mut action = self.policy.evaluate_subjects_parsed_known(
			&subjects,
			prepared.parsed(),
			prepared.arguments(),
			true,
		);
		// MCP calls always require interactive approval. Even an
		// explicit `Allow` verdict (e.g. a per-tool override in Prompt
		// mode) is routed through the approval path; non-Prompt modes
		// already failed closed above.
		if call.name.starts_with("mcp__") && action == PolicyAction::Allow {
			action = PolicyAction::Ask;
		}
		match action {
			PolicyAction::Deny => {
				tracing::info!(
					ev = "policy.deny",
					turn_id = %turn_id,
					cid = %call.id,
					tool = %prepared.name(),
				);
				let message = match self
					.policy
					.denial_hint(prepared.name(), prepared.arguments())
				{
					Some(hint) => format!("tool denied by policy: {hint}"),
					None => "tool denied by policy".to_string(),
				};
				return Ok(ExecutedCall {
					execution: ToolExecution::failed(ApiError::new(ErrorCode::Denied, message)),
					arguments,
					executed: false,
				});
			},
			PolicyAction::Ask => {
				tracing::info!(
					ev = "policy.ask",
					turn_id = %turn_id,
					cid = %call.id,
					tool = %prepared.name(),
				);
				let (execution, executed) = self
					.execute_after_approval(prepared, turn_id, call, cancel, cancelled)
					.await;
				return Ok(ExecutedCall { execution, arguments, executed });
			},
			PolicyAction::Allow => {},
		}

		// Started already emitted above (after the mutator pass).
		let execution = self
			.run_prepared(prepared, cancel, turn_id, &call.id, cancelled)
			.await;
		Ok(ExecutedCall { execution, arguments, executed: true })
	}

	/// Runs one prepared call after an interactive approval (`Ask`
	/// policy verdict): prompts through the approval port, then
	/// executes on `Allow`. Shared by the sequential path and the
	/// parallel-`Shared` pre-pass, where an `Ask` call executes
	/// sequentially in place instead of joining the concurrent run.
	/// Fail-closed MCP roster gate (ATT-45 8.2): `Some(reason)` when
	/// an `mcp__<server>__<tool>` call must not reach the port.
	/// Delegates to [`mcp_call_block_reason`] so the sequential,
	/// approval, parallel-batch, and nested-`xd://` paths share one
	/// definition.

	pub(crate) async fn execute_after_approval(
		&mut self,
		prepared: ValidatedCall,
		turn_id: &str,
		call: &ToolCall,
		cancel: &CancelSignal,
		cancelled: &mut bool,
	) -> (ToolExecution, bool) {
		// MCP calls always prompt for approval: only Prompt mode is
		// allowed (Yolo/Accept fail closed in `execute_call` and the
		// nested invoker), MCP approvals are never remembered as
		// `AllowAlways`, and an explicit Allow override is routed
		// here as Ask. The full-arguments prompt is unavoidable for
		// an external-server tool; non-MCP calls are untouched.
		if prepared.name().starts_with("mcp__")
			&& !matches!(self.policy.mode(), crate::policy::PermissionMode::Prompt)
		{
			return (
				ToolExecution::failed(ApiError::new(
					ErrorCode::Denied,
					"mcp tool requires interactive approval (prompt mode)",
				)),
				false,
			);
		}
		let subjects =
			subjects_for_call(&prepared, &self.staging_store, self.workspace.guest_mount());
		// Remembered approvals skip the prompt, but protected
		// writes always prompt regardless of the cache.
		if !self.policy.protected_floor(&subjects) && self.policy.allow_always_matches(&subjects) {
			// A remembered approval skips the prompt, so MCP trust
			// must be re-verified here just like after an interactive
			// Allow: a rug-pull/disable since the approval still
			// fails closed before the port.
			if prepared.name().starts_with("mcp__") {
				if let Some(reason) = mcp_call_block_reason(&self.mcp, prepared.name()).await {
					tracing::info!(
						ev = "approval.decision",
						cid = %call.id,
						tool = %prepared.name(),
						decision = "mcp_blocked_after_approval",
						reason = %reason,
					);
					return (ToolExecution::failed(ApiError::new(ErrorCode::Denied, reason)), false);
				}
			}
			tracing::info!(
				ev = "approval.remembered",
				turn_id = %turn_id,
				cid = %call.id,
				tool = %prepared.name(),
			);
			return (
				self
					.run_prepared(prepared, cancel, turn_id, &call.id, cancelled)
					.await,
				true,
			);
		}
		let (mut always_patterns, origin, tier) =
			approval_context(&subjects, &self.session_id, self.policy.protected_floor(&subjects));
		// MCP approvals are never remembered: AllowAlways is not
		// offered and any client-supplied pattern is filtered out.
		if prepared.name().starts_with("mcp__") {
			always_patterns.clear();
		}
		let offered_patterns = always_patterns.clone();
		let prompt = ApprovalPrompt {
			session_id: self.session_id.clone(),
			call_id: call.id.clone(),
			tool: prepared.name().to_string(),
			summary: approval_prompt_text_with(&self.registry, prepared.name(), prepared.arguments()),
			arguments: prepared.arguments().clone(),
			always_patterns,
			origin,
			tier,
		};
		let decision = self.approval.request(prompt, cancel.clone()).await;
		// MCP trust can change while the prompt is open (rug-pull,
		// disable, rebuild): re-verify against the live roster after
		// approval, before any port call. Non-MCP calls skip this.
		if prepared.name().starts_with("mcp__")
			&& matches!(decision, ApprovalDecision::Allow | ApprovalDecision::AllowAlways { .. })
		{
			if let Some(reason) = mcp_call_block_reason(&self.mcp, prepared.name()).await {
				tracing::info!(
					ev = "approval.decision",
					cid = %call.id,
					tool = %prepared.name(),
					decision = "mcp_blocked_after_approval",
					reason = %reason,
				);
				return (ToolExecution::failed(ApiError::new(ErrorCode::Denied, reason)), false);
			}
		}
		let decision_label = match &decision {
			ApprovalDecision::Allow => "allow",
			ApprovalDecision::AllowAlways { .. } => "allow_always",
			ApprovalDecision::Deny => "deny",
			ApprovalDecision::DenyWithFeedback { .. } => "deny_with_feedback",
			ApprovalDecision::Cancelled => "cancelled",
		};
		tracing::info!(
			ev = "approval.decision",
			turn_id = %turn_id,
			cid = %call.id,
			tool = %prepared.name(),
			decision = decision_label,
		);
		match decision {
			ApprovalDecision::Allow => (
				self
					.run_prepared(prepared, cancel, turn_id, &call.id, cancelled)
					.await,
				true,
			),
			ApprovalDecision::AllowAlways { patterns } => {
				// Only patterns the prompt actually offered may be
				// remembered; the wire decision is client-controlled.
				// MCP calls are never remembered (re-prompt every call).
				if !prepared.name().starts_with("mcp__") {
					let remembered: Vec<String> = patterns
						.into_iter()
						.filter(|pattern| offered_patterns.contains(pattern))
						.collect();
					self.policy.record_allow_always(&remembered);
				}
				(
					self
						.run_prepared(prepared, cancel, turn_id, &call.id, cancelled)
						.await,
					true,
				)
			},
			ApprovalDecision::Deny => {
				(ToolExecution::failed(ApiError::new(ErrorCode::Denied, "approval denied")), false)
			},
			ApprovalDecision::DenyWithFeedback { reason } => (
				ToolExecution::failed(ApiError::new(
					ErrorCode::Denied,
					format!("approval denied: {reason}"),
				)),
				false,
			),
			ApprovalDecision::Cancelled => {
				*cancelled = true;
				(ToolExecution::failed(ApiError::cancelled()), false)
			},
		}
	}

	/// Executes one prepared call and normalizes the outcome:
	/// `Err` becomes a failed execution (cancelled when the outer
	/// signal fired), and a missing duration is stamped with the
	/// dispatch elapsed. A completed execution keeps its real result
	/// even if cancel landed while it ran.
	async fn run_prepared(
		&mut self,
		prepared: ValidatedCall,
		cancel: &CancelSignal,
		turn_id: &str,
		call_id: &str,
		cancelled: &mut bool,
	) -> ToolExecution {
		let started_at = Instant::now();
		let mut execution = match self
			.execute_validated(prepared, cancel, turn_id, call_id)
			.await
		{
			Ok(execution) => execution,
			Err(error) => {
				if is_cancelled(cancel) || error.code == ErrorCode::Cancelled {
					*cancelled = true;
					ToolExecution::failed(ApiError::cancelled())
				} else {
					ToolExecution::failed(error)
				}
			},
		};
		if execution.duration_ms.is_none() {
			execution.duration_ms = Some(elapsed_ms(started_at));
		}
		execution
	}

	/// Executes one preflighted run of consecutive read-only calls with at
	/// most `MAX_CONCURRENT_READ_ONLY_TOOLS` in flight (sliding window over
	/// a `JoinSet`). The caller has already validated every call into an
	/// owned [`ValidatedCall`] (paired with its call id for the nested
	/// `parent_call_id` wiring) and emitted `ToolStarted` for every call
	/// in call order; results are returned indexed by call position
	/// (not completion order) so the caller can journal them in call
	/// order. No name re-resolution or argument re-validation happens
	/// here. Each task races its port call against `wait_cancelled` on a
	/// cloned `CancelSignal`: `FileSearch` methods also receive the signal
	/// directly, while the `Workspace::read_text` port takes no signal, so
	/// the race is what drops an in-flight read promptly on cancellation
	/// (shutdown drops the `JoinSet`, aborting any stragglers).
	pub(crate) async fn execute_read_only_run_concurrent(
		ctx_template: ToolContext<'static>,
		calls: Vec<(String, ValidatedCall)>,
		cancel: &CancelSignal,
		window: usize,
	) -> Vec<ToolExecution> {
		Self::execute_read_only_run_concurrent_core(
			ctx_template,
			calls,
			cancel,
			window,
			std::collections::VecDeque::new(),
			None,
		)
		.await
	}

	/// Live-progress variant used by `run_tool_batch`: every task
	/// gets its own `ctx.call_id` plus a sink-bound `ctx.progress`
	/// (buffered `tool.update` events keyed by that call and flushed
	/// on completion), so parallel calls — notably concurrent `task`
	/// spawns reporting child progress through `ctx.progress` —
	/// stream live progress attributed to the right call instead of
	/// sharing the template's noop sink.
	///
	/// Per-call progress sinks for one concurrent batch. Sync by design
	/// (no `&self` across an await): building them in a separate step
	/// keeps the `tokio::spawn`ed actor future `Send` — a `&self`
	/// borrow would require `SessionActor: Sync`, which the
	/// non-`Sync` `SessionWriter` port rules out.
	pub(crate) fn live_call_progress(
		&self,
		calls: &[(String, ValidatedCall)],
	) -> (
		std::collections::VecDeque<(ToolProgress, Arc<Mutex<ToolProgressBuffer>>)>,
		Option<Arc<dyn EventSink>>,
	) {
		let call_progress = calls
			.iter()
			.map(|(call_id, _)| {
				if call_id.trim().is_empty() {
					let buffer = Arc::new(Mutex::new(ToolProgressBuffer {
						pending:   String::new(),
						last_emit: None,
					}));
					(ToolProgress::noop(), buffer)
				} else {
					let (callback, buffer) = self.tool_progress_callback(call_id);
					(ToolProgress::from_callback(callback), buffer)
				}
			})
			.collect();
		(call_progress, Some(Arc::clone(&self.sink)))
	}

	pub(crate) async fn execute_read_only_run_concurrent_live(
		ctx_template: ToolContext<'static>,
		calls: Vec<(String, ValidatedCall)>,
		cancel: &CancelSignal,
		window: usize,
		call_progress: std::collections::VecDeque<(ToolProgress, Arc<Mutex<ToolProgressBuffer>>)>,
		flush_sink: Option<Arc<dyn EventSink>>,
	) -> Vec<ToolExecution> {
		Self::execute_read_only_run_concurrent_core(
			ctx_template,
			calls,
			cancel,
			window,
			call_progress,
			flush_sink,
		)
		.await
	}

	async fn execute_read_only_run_concurrent_core(
		ctx_template: ToolContext<'static>,
		calls: Vec<(String, ValidatedCall)>,
		cancel: &CancelSignal,
		window: usize,
		mut call_progress: std::collections::VecDeque<(ToolProgress, Arc<Mutex<ToolProgressBuffer>>)>,
		flush_sink: Option<Arc<dyn EventSink>>,
	) -> Vec<ToolExecution> {
		let window = window.clamp(1, 8);
		let session_id = ctx_template.session_id.clone();
		let mut buffers: HashMap<usize, (Arc<Mutex<ToolProgressBuffer>>, String)> = HashMap::new();
		let total = calls.len();
		let mut results: Vec<Option<ToolExecution>> = (0..total).map(|_| None).collect();
		let mut pending: std::collections::VecDeque<(String, ValidatedCall)> = calls.into();
		let mut join_set = tokio::task::JoinSet::new();
		let mut next_index = 0usize;
		while next_index < total || !join_set.is_empty() {
			while next_index < total && join_set.len() < window {
				let index = next_index;
				next_index += 1;
				let Some((call_id, prepared)) = pending.pop_front() else {
					break;
				};
				let mut ctx = ctx_template.clone();
				ctx.call_id = Some(call_id.clone()).filter(|id| !id.trim().is_empty());
				ctx.parent_call_id = Some(call_id);
				if let Some((progress, buffer)) = call_progress.pop_front() {
					ctx.progress = progress;
					buffers.insert(index, (buffer, ctx.call_id.clone().unwrap_or_default()));
				}
				let mut cancel_wait = cancel.clone();
				let tool_cancel = cancel.clone();
				ctx.cancel = tool_cancel.clone();
				join_set.spawn(async move {
					let started_at = Instant::now();
					let result = tokio::select! {
						biased;
						result = prepared.execute(&ctx) => result,
						_ = wait_cancelled(&mut cancel_wait) => Err(ApiError::cancelled()),
					};
					let duration_ms = elapsed_ms(started_at);
					let mut execution = match result {
						Ok(execution) => execution,
						Err(error) => {
							if is_cancelled(&tool_cancel) || error.code == ErrorCode::Cancelled {
								ToolExecution::failed(ApiError::cancelled())
							} else {
								ToolExecution::failed(error)
							}
						},
					};
					execution.duration_ms = Some(duration_ms);
					(index, execution)
				});
			}
			match join_set.join_next().await {
				Some(Ok((index, execution))) => {
					results[index] = Some(execution);
					if let (Some(sink), Some((buffer, call_id))) = (&flush_sink, buffers.remove(&index))
					{
						let text = {
							let mut buffer = buffer
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner);
							std::mem::take(&mut buffer.pending)
						};
						if !text.is_empty() {
							sink.emit(AgentEvent::ToolUpdate {
								session_id: session_id.clone(),
								call_id,
								text,
							});
						}
					}
				},
				Some(Err(_join_error)) => {
					// Panicked/aborted task: its slot stays `None` and is
					// filled with an internal error below.
				},
				None => break,
			}
		}
		results
			.into_iter()
			.map(|slot| {
				slot.unwrap_or_else(|| {
					ToolExecution::failed(ApiError::internal("read-only tool task failed"))
				})
			})
			.collect()
	}

	pub(crate) async fn execute_tool(
		&mut self,
		name: &str,
		args: &Value,
		cancel: &CancelSignal,
	) -> Result<ToolExecution> {
		self.execute_tool_inner(name, args, cancel, "").await
	}

	/// Builds the `ToolContext` for one (possibly nested) tool call
	/// plus its engine-local progress buffer: ports and shared
	/// state cloned from the actor's single owners; a non-empty
	/// `call_id` wires the buffered live-progress sink (the buffer
	/// is flushed by `execute_tool_inner` after exec, so an update
	/// always precedes its `tool.result`); direct callers without a
	/// call id get `None`.
	/// `turn_id` is captured into the nested invoker (the context
	/// carries no turn field) so nested hook calls report the turn.
	pub(crate) fn make_tool_context(
		&self,
		cancel: &CancelSignal,
		call_id: Option<String>,
		turn_id: &str,
	) -> (ToolContext<'static>, Option<Arc<Mutex<ToolProgressBuffer>>>) {
		let mut ctx = ToolContext::new(
			Arc::clone(&self.workspace),
			Arc::clone(&self.file_search),
			cancel.clone(),
			self.config.tool_limits(),
		)
		.with_model(self.turn_model.clone());
		ctx.shell = Arc::clone(&self.shell);
		ctx.ask = Arc::clone(&self.ask);
		ctx.web_search = Arc::clone(&self.web_search);
		ctx.web_fetch = Arc::clone(&self.web_fetch);
		ctx.memory = Arc::clone(&self.memory);
		ctx.embeddings = Arc::clone(&self.embeddings);
		ctx.artifact_store = Arc::clone(&self.artifact_store);
		ctx.internal_urls = Arc::clone(&self.internal_urls);
		ctx.eval_kernel = self.eval_kernel.clone();
		ctx.snapshots = Arc::clone(&self.snapshots);
		ctx.git = Arc::clone(&self.git);
		ctx.session_search = Arc::clone(&self.session_search);
		ctx.mcp = Arc::clone(&self.mcp);
		ctx.todo_state = Arc::clone(&self.todo_phases);
		ctx.staging_store = Arc::clone(&self.staging_store);
		ctx.hashline_registers = Arc::clone(&self.hashline_registers);
		ctx.hashline_failures = Arc::clone(&self.hashline_failures);
		ctx.thinking_level = self.turn_thinking_level.clone();
		let live = self.config.live_app_config();
		// ATT-45 7.3 gate inputs: session taint snapshot + live
		// `memory.allow_from_external_content` (Live scope — read
		// here per call so a config reload applies immediately).
		ctx.external_content_tainted = self.external_content_tainted;
		ctx.allow_from_external_content = live.memory_allow_from_external_content;
		let mode = if self.turn_model.is_empty() {
			self.latched.edit_mode
		} else {
			self.effective_edit_mode(&self.turn_model)
		};
		ctx.edit_settings = EditSettings {
			mode,
			enforce_seen_lines: self.latched.enforce_seen_lines,
			syntax_check: live.edit_syntax_check,
			hashline_post_context_lines: live.edit_hashline_post_context_lines.min(40),
			hashline_fallback_after: live.edit_hashline_fallback_after,
			apply_patch_available: !self
				.latched
				.tools_disabled
				.iter()
				.any(|name| name == "apply_patch"),
		};
		ctx.session_id = self.session_id.clone();
		ctx.session_max_steps = Some(self.config.max_steps.min(live.execution_max_steps).max(1));
		ctx.workspace_name = self.workspace_name.clone();
		ctx.call_id = call_id.clone().filter(|id| !id.is_empty());
		ctx.parent_call_id = ctx.call_id.clone();
		ctx.cancel_slot = Some(Arc::clone(&self.cancel_slot));
		ctx.invoker = Arc::new(ActorToolInvoker {
			policy:   Arc::clone(&self.policy),
			approval: Arc::clone(&self.approval),
			hooks:    Arc::clone(&self.hooks),
			registry: Arc::clone(&self.registry),
			mcp:      Arc::clone(&self.mcp),
			turn_id:  turn_id.to_string(),
		});
		let buffer = match &ctx.call_id {
			Some(id) => {
				let (callback, buffer) = self.tool_progress_callback(id);
				ctx.progress = ToolProgress::from_callback(callback);
				Some(buffer)
			},
			None => None,
		};
		(ctx, buffer)
	}

	/// Registry dispatch for every tool (Phase 2b: the former
	/// `execute_tool_inner` match arms live in `crate::tools`). A
	/// non-empty `call_id` (the live `execute_call` path) wires shell
	/// progress to `tool.update` events; direct callers pass "" and
	/// keep the buffered path.
	pub(crate) async fn execute_tool_inner(
		&mut self,
		name: &str,
		args: &Value,
		cancel: &CancelSignal,
		call_id: &str,
	) -> Result<ToolExecution> {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		let prepared = match crate::tools::prepare_call_with(
			&self.registry,
			name,
			args,
			self.config.tool_limits(),
		) {
			Ok(prepared) => prepared,
			Err(error) => {
				tracing::warn!(
					ev = "tool.prepare_failed",
					sid = %self.session_id,
					cid = %call_id,
					tool = %name,
					error_code = ?error.code,
				);
				return Err(error);
			},
		};
		self.execute_validated(prepared, cancel, "", call_id).await
	}

	/// Dispatch an already-validated call: builds the per-call
	/// context (wiring live progress for a non-empty `call_id`),
	/// runs the prepared tool exactly once, flushes buffered
	/// progress, and stamps the dispatch duration.
	async fn execute_validated(
		&mut self,
		prepared: ValidatedCall,
		cancel: &CancelSignal,
		turn_id: &str,
		call_id: &str,
	) -> Result<ToolExecution> {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		let (ctx, buffer) = self.make_tool_context(
			cancel,
			Some(call_id.to_string()).filter(|id| !id.is_empty()),
			turn_id,
		);
		let started_at = Instant::now();
		let result = prepared.execute(&ctx).await;
		if let Some(buffer) = &buffer {
			self.flush_tool_progress(buffer, call_id);
		}
		result.map(|mut execution| {
			execution.duration_ms = Some(elapsed_ms(started_at));
			execution
		})
	}

	/// Todo execution over the shared state (the `TodoTool` impl in
	/// `crate::tools::todo`); kept for the actor tests that drive the
	/// state machine directly.
	pub(crate) fn execute_todo(&self, args: &Value) -> ToolExecution {
		execute_todo_with_state(&self.todo_phases, args)
	}
}

/// Engine-side `ToolInvoker` for `xd://` dispatch: the passed context
/// already carries the actor's ports/state `Arc`s (built by
/// `make_tool_context`). Beyond the registry lookup, argument
/// validation, and the depth guard, every nested target re-runs the
/// same tool-hook pass and policy/approval gate as a depth-0 call in
/// `execute_call`: `before_tool_call` mutators/gates run on the
/// nested target's arguments before validation and policy (a gate
/// `Block` denies the nested call), policy/approval then judge the
/// validated (post-mutation) args, and `after_tool_call` mutators
/// revise a successful nested execution before it folds into the
/// outer result. Nested early failures (depth/cancel/validation,
/// gate/policy/approval denial, or `prepared.execute` returning
/// `Err`) propagate as `Err` before `after_tool_call`; the outer
/// call's own `after_tool_call` still sees the resulting failure.
/// The outer call's approval of e.g. `write` must not
/// silently authorize a nested `bash`. Observer `on_tool_result`
/// does not fire for nested calls (their result is never journaled
/// on its own; the outer `append_tool_result` fires it once), so no
/// duplicate journal events arise. There is no staged-preview
/// exemption: `xd://resolve`/`xd://reject` never reach this invoker
/// (the write tool handles them directly over the staging store),
/// and every nested target that does arrive — including a nested
/// `ast_edit` ops call — runs hooks and the policy/approval gate.
/// Depth bounds recursion: each nesting level clones this invoker
/// (same `Arc` pipeline, same captured `turn_id`) with `depth + 1`.
struct ActorToolInvoker {
	policy:   Arc<dyn Policy>,
	approval: Arc<dyn ApprovalPort>,
	hooks:    Arc<HookPipeline>,
	registry: Arc<crate::ports::ToolRegistry>,
	mcp:      Arc<dyn crate::ports::McpPort>,
	turn_id:  String,
}

/// Fail-closed MCP roster gate (ATT-45 8.2): `Some(reason)` when
/// an `mcp__<server>__<tool>` call must not reach the port —
/// invalid exposed name, roster lookup failure, unknown/disabled/
/// untrusted/rugged-pulled server, or unknown/disabled/denied tool.
/// `None` means the live roster proves the call callable; policy
/// and approval still judge it afterwards (and approval is
/// re-verified through this gate, since trust can change while
/// the prompt is open). Shared by the depth-0 sequential path, the
/// parallel-batch pre-pass, and the nested `xd://` invoker.
async fn mcp_call_block_reason(
	port: &Arc<dyn crate::ports::McpPort>,
	name: &str,
) -> Option<String> {
	let Some((server, raw_tool)) = crate::tools::parse_mcp_exposed_name(name) else {
		return Some(format!("invalid mcp tool name: {name}"));
	};
	let servers = match port.list_servers().await {
		Ok(servers) => servers,
		Err(_) => return Some("mcp server roster unavailable".to_string()),
	};
	let Some(view) = servers.iter().find(|view| view.id == server) else {
		return Some(format!("mcp server not found: {server}"));
	};
	if !view.enabled {
		return Some(format!("mcp server disabled: {server}"));
	}
	if !view.trusted {
		return Some(format!("mcp server untrusted: {server}"));
	}
	if view.rug_pull {
		return Some(format!("mcp server tool set changed (rug pull): {server}"));
	}
	let Some(listed) = view.tools.iter().find(|tool| tool.exposed_name == name) else {
		return Some(format!("mcp tool not listed: {name}"));
	};
	if listed.denied {
		return Some(format!("mcp tool denied by budget/policy: {name}"));
	}
	if !listed.enabled {
		return Some(format!("mcp tool disabled: {name}"));
	}
	// Cross-check the parsed segments against the roster entry:
	// a host that lists a tool under a different exposed name
	// must not be callable through a remapped identity.
	if listed.name != raw_tool {
		return Some(format!("mcp tool name mismatch: {name}"));
	}
	None
}

impl ToolInvoker for ActorToolInvoker {
	fn invoke<'a>(
		&'a self,
		name: &'a str,
		args: Value,
		ctx: ToolContext<'a>,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			if ctx.depth >= MAX_NESTED_DEPTH {
				return Err(ApiError::invalid_request(format!(
					"xd:// nesting depth exceeds maximum ({MAX_NESTED_DEPTH})"
				)));
			}
			if is_cancelled(&ctx.cancel) {
				return Err(ApiError::cancelled());
			}
			// Nested calls carry no id of their own: hooks and the
			// approval prompt report the outer call's id.
			let nested_call_id = ctx
				.call_id
				.clone()
				.or_else(|| ctx.parent_call_id.clone())
				.unwrap_or_default();
			let mut args = args;
			if self.hooks.has_tool_hooks() {
				let subjects = crate::policy::call_subjects(name, &args);
				let decision = self.hooks.before_tool_call(&mut BeforeToolCall {
					session_id: &ctx.session_id,
					turn_id: &self.turn_id,
					call_id: &nested_call_id,
					tool: name,
					arguments: &mut args,
					subjects,
				});
				if let HookDecision::Block { reason } = decision {
					return Err(ApiError::new(ErrorCode::Denied, reason));
				}
			}
			{
				let hooks = Arc::clone(&self.hooks);
				if let HookDecision::Block { reason } = hooks
					.project_pre_tool(
						&ctx.session_id,
						&self.turn_id,
						&nested_call_id,
						name,
						&args,
						&ctx.cancel,
					)
					.await
				{
					return Err(ApiError::new(ErrorCode::Denied, reason));
				}
			}
			let prepared = match prepare_call_with(&self.registry, name, &args, ctx.limits) {
				Ok(prepared) => prepared,
				Err(error) => {
					tracing::warn!(
						ev = "tool.prepare_failed",
						sid = %ctx.session_id,
						turn_id = %self.turn_id,
						cid = %nested_call_id,
						tool = %name,
						error_code = ?error.code,
					);
					return Err(error);
				},
			};
			// MCP gate mirrors depth-0 `execute_call`: nested
			// `xd://mcp__*` dispatch (e.g. via `write`) must fail
			// closed on the live roster before policy/approval, and
			// MCP calls additionally require Prompt mode (interactive
			// approval) exactly like `execute_after_approval`.
			// Non-MCP nested calls are untouched.
			if name.starts_with("mcp__") {
				if let Some(reason) = mcp_call_block_reason(&self.mcp, name).await {
					tracing::info!(
						ev = "mcp.call_blocked",
						sid = %ctx.session_id,
						turn_id = %self.turn_id,
						cid = %nested_call_id,
						tool = %name,
						reason = %reason,
					);
					return Err(ApiError::new(ErrorCode::Denied, reason));
				}
				if !matches!(self.policy.mode(), crate::policy::PermissionMode::Prompt) {
					return Err(ApiError::new(
						ErrorCode::Denied,
						"mcp tool requires interactive approval (prompt mode)",
					));
				}
			}
			let subjects =
				subjects_for_call(&prepared, &ctx.staging_store, ctx.workspace.guest_mount());
			let mut action = self.policy.evaluate_subjects_parsed_known(
				&subjects,
				prepared.parsed(),
				prepared.arguments(),
				true,
			);
			// Nested MCP calls require the same interactive approval
			// floor as depth-0: never execute a bare Allow verdict.
			if name.starts_with("mcp__") && action == PolicyAction::Allow {
				action = PolicyAction::Ask;
			}
			match action {
				PolicyAction::Deny => {
					tracing::info!(
						ev = "policy.deny",
						turn_id = %self.turn_id,
						cid = %nested_call_id,
						tool = %name,
					);
					let message = match self.policy.denial_hint(name, prepared.arguments()) {
						Some(hint) => format!("tool denied by policy: {hint}"),
						None => "tool denied by policy".to_string(),
					};
					return Err(ApiError::new(ErrorCode::Denied, message));
				},
				PolicyAction::Ask => {
					tracing::info!(
						ev = "policy.ask",
						turn_id = %self.turn_id,
						cid = %nested_call_id,
						tool = %name,
					);
					let remembered = !self.policy.protected_floor(&subjects)
						&& self.policy.allow_always_matches(&subjects);
					if remembered {
						// A remembered approval skips the prompt:
						// re-verify the MCP roster before executing,
						// mirroring `execute_after_approval`.
						if name.starts_with("mcp__") {
							if let Some(reason) = mcp_call_block_reason(&self.mcp, name).await {
								tracing::info!(
									ev = "approval.decision",
									cid = %nested_call_id,
									tool = %name,
									decision = "mcp_blocked_after_approval",
									reason = %reason,
								);
								return Err(ApiError::new(ErrorCode::Denied, reason));
							}
						}
					}
					if !remembered {
						let (mut always_patterns, origin, tier) = approval_context(
							&subjects,
							&ctx.session_id,
							self.policy.protected_floor(&subjects),
						);
						if name.starts_with("mcp__") {
							always_patterns.clear();
						}
						let offered_patterns = always_patterns.clone();
						let prompt = ApprovalPrompt {
							session_id: ctx.session_id.clone(),
							call_id: nested_call_id.clone(),
							tool: name.to_string(),
							summary: approval_prompt_text_with(&self.registry, name, prepared.arguments()),
							arguments: prepared.arguments().clone(),
							always_patterns,
							origin,
							tier,
						};
						match self.approval.request(prompt, ctx.cancel.clone()).await {
							ApprovalDecision::Allow => {
								// Re-verify the live roster after an
								// interactive Allow (trust may have
								// changed while the prompt was open),
								// mirroring depth-0.
								if name.starts_with("mcp__") {
									if let Some(reason) = mcp_call_block_reason(&self.mcp, name).await {
										tracing::info!(
											ev = "approval.decision",
											cid = %nested_call_id,
											tool = %name,
											decision = "mcp_blocked_after_approval",
											reason = %reason,
										);
										return Err(ApiError::new(ErrorCode::Denied, reason));
									}
								}
								tracing::info!(
									ev = "approval.decision",
									turn_id = %self.turn_id,
									cid = %nested_call_id,
									tool = %name,
									decision = "allow",
								);
							},
							ApprovalDecision::AllowAlways { patterns } => {
								// MCP approvals are never remembered.
								if !name.starts_with("mcp__") {
									let remembered: Vec<String> = patterns
										.into_iter()
										.filter(|pattern| offered_patterns.contains(pattern))
										.collect();
									self.policy.record_allow_always(&remembered);
								}
								// Trust can change while the prompt is
								// open: re-verify before executing,
								// mirroring depth-0 approval re-check.
								if name.starts_with("mcp__") {
									if let Some(reason) = mcp_call_block_reason(&self.mcp, name).await {
										tracing::info!(
											ev = "approval.decision",
											cid = %nested_call_id,
											tool = %name,
											decision = "mcp_blocked_after_approval",
											reason = %reason,
										);
										return Err(ApiError::new(ErrorCode::Denied, reason));
									}
								}
								tracing::info!(
									ev = "approval.decision",
									turn_id = %self.turn_id,
									cid = %nested_call_id,
									tool = %name,
									decision = "allow_always",
								);
							},
							ApprovalDecision::Deny => {
								tracing::info!(
									ev = "approval.decision",
									turn_id = %self.turn_id,
									cid = %nested_call_id,
									tool = %name,
									decision = "deny",
								);
								return Err(ApiError::new(ErrorCode::Denied, "approval denied"));
							},
							ApprovalDecision::DenyWithFeedback { reason } => {
								tracing::info!(
									ev = "approval.decision",
									turn_id = %self.turn_id,
									cid = %nested_call_id,
									tool = %name,
									decision = "deny_with_feedback",
								);
								return Err(ApiError::new(
									ErrorCode::Denied,
									format!("approval denied: {reason}"),
								));
							},
							ApprovalDecision::Cancelled => {
								tracing::info!(
									ev = "approval.decision",
									turn_id = %self.turn_id,
									cid = %nested_call_id,
									tool = %name,
									decision = "cancelled",
								);
								return Err(ApiError::cancelled());
							},
						}
					}
				},
				PolicyAction::Allow => {},
			}
			let mut child = ctx.clone();
			child.depth = ctx.depth + 1;
			child.parent_call_id = ctx.call_id.clone().or_else(|| ctx.parent_call_id.clone());
			child.progress = ToolProgress::noop();
			let mut execution = prepared.execute(&child).await?;
			self.hooks.after_tool_call(&mut AfterToolCall {
				session_id: &ctx.session_id,
				turn_id:    &self.turn_id,
				call_id:    &nested_call_id,
				tool:       name,
				arguments:  &args,
				execution:  &mut execution,
			});
			// Project PostToolUse for nested calls: the depth-0
			// append path never sees these, and PreToolUse pending
			// hints were already queued for this call id.
			{
				let hooks = Arc::clone(&self.hooks);
				hooks
					.project_post_tool(
						&ctx.session_id,
						&self.turn_id,
						&nested_call_id,
						name,
						&args,
						&mut execution,
						&ctx.cancel,
					)
					.await;
			}
			Ok(execution)
		})
	}
}
