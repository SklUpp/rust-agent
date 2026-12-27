use std::{
	collections::HashMap,
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, AtomicU32, Ordering},
	},
	time::{Duration, Instant},
};

use crate::{
	args::summarize_tool,
	context_build::prepended_first_user,
	domain::{
		AgentEvent, ApiError, AssistantMessageData, ErrorCode, EventKind, Message, ModelDelta,
		ModelRequest, ModelResponse, ModelUsage, Result, ToolCall, TurnStatus, now_ms,
	},
	engine::{SessionActor, is_shared_tool},
	ports::{
		CancelSignal, DeltaCallback, EventSink, ModelGateway, PromptRecord, ToolExecution, add_usage,
		is_cancelled, tool_definitions, wait_cancelled,
	},
};

/// Hard cap on one retry sleep: a provider-supplied `Retry-After`
/// (or any computed backoff) must never park a turn unbounded.
const MAX_RETRY_SLEEP: Duration = Duration::from_secs(60);

/// Retry sleep for a 1-based `attempt`: exponential backoff
/// (500ms doubling, exponent capped) plus jitter, floored by the
/// provider's `Retry-After`, capped at [`MAX_RETRY_SLEEP`].
fn retry_sleep(attempt: u32, retry_after: Duration, jitter_ms: u64) -> Duration {
	Duration::from_millis((500u64 << attempt.saturating_sub(1).min(4)) + jitter_ms)
		.max(retry_after)
		.min(MAX_RETRY_SLEEP)
}

/// Mutable per-turn bookkeeping folded across steps/attempts of one
/// `run_turn`: step and empty-stop counters plus billed usage/reasoning
/// from failed or empty attempts awaiting a journal fold.
pub(crate) struct TurnState {
	steps: usize,
	max_steps: usize,
	empty_stops: usize,
	pending_usage: Option<ModelUsage>,
	pending_reasoning: String,
}

impl TurnState {
	pub(crate) fn new(max_steps: usize) -> Self {
		Self {
			steps: 0,
			max_steps,
			empty_stops: 0,
			pending_usage: None,
			pending_reasoning: String::new(),
		}
	}
}

/// Successful stream result plus the per-attempt collector snapshot the
/// post-response paths read (reasoning fallback, TTFT stamp).
pub(crate) struct ResponseReceipt {
	response: ModelResponse,
	attempt_reasoning: String,
	first_delta_at: Option<Instant>,
	attempt_started_at: Instant,
}

/// Outcome of the retry/backoff stream loop for one step.
pub(crate) enum AttemptOutcome {
	Response(ResponseReceipt),
	Cancelled,
	Terminal { error: ApiError },
}

/// Disposition after journaling (or empty-stop handling of) one
/// assistant response.
pub(crate) enum AssistantOutcome {
	Continue,
	Finished(Result<()>),
	Tools { tool_calls: Vec<ToolCall>, truncated: bool },
}

/// Disposition after one tool batch.
pub(crate) enum BatchOutcome {
	Continue,
	Finished(Result<()>),
}

/// Streaming delta sink state for one step's attempts: owns the shared
/// reasoning buffer, attempt counters and first-delta stamp the
/// `on_delta` callback writes and the retry loop reads. Extracted from
/// the inline closure previously built inside `run_turn`.
struct DeltaCollector {
	sink: Arc<dyn EventSink>,
	session_id: Arc<str>,
	turn_id: Arc<str>,
	attempt_reasoning: Arc<Mutex<String>>,
	stream_attempt: Arc<AtomicU32>,
	attempt_emitted: Arc<AtomicBool>,
	first_delta_at: Arc<Mutex<Option<Instant>>>,
}

impl DeltaCollector {
	fn new(sink: Arc<dyn EventSink>, session_id: Arc<str>, turn_id: Arc<str>) -> Self {
		Self {
			sink,
			session_id,
			turn_id,
			attempt_reasoning: Arc::new(Mutex::new(String::new())),
			stream_attempt: Arc::new(AtomicU32::new(0)),
			attempt_emitted: Arc::new(AtomicBool::new(false)),
			first_delta_at: Arc::new(Mutex::new(None)),
		}
	}

	/// Builds the delta callback handed to the gateway; body moved
	/// verbatim from the former inline closure in `run_turn`.
	fn callback(&self) -> DeltaCallback {
		let sink = Arc::clone(&self.sink);
		let session_id = Arc::clone(&self.session_id);
		let turn_id = Arc::clone(&self.turn_id);
		let attempt_reasoning = Arc::clone(&self.attempt_reasoning);
		let stream_attempt = Arc::clone(&self.stream_attempt);
		let attempt_emitted = Arc::clone(&self.attempt_emitted);
		let first_delta_at = Arc::clone(&self.first_delta_at);
		Arc::new(move |delta: ModelDelta| {
			// Only a delta that will actually be emitted counts as
			// the first delta (TTFT); empty provider chunks must
			// not stamp `first_delta_at` early.
			let has_content = match &delta {
				ModelDelta::Text(text) | ModelDelta::Reasoning(text) => !text.is_empty(),
				ModelDelta::ToolArguments { id, name, arguments_delta, .. } => {
					!arguments_delta.is_empty()
						|| id.as_ref().is_some_and(|value| !value.is_empty())
						|| name.as_ref().is_some_and(|value| !value.is_empty())
				},
			};
			if has_content {
				let mut slot = first_delta_at
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				if slot.is_none() {
					*slot = Some(Instant::now());
				}
			}
			match delta {
				ModelDelta::Text(text) => {
					if !text.is_empty() {
						attempt_emitted.store(true, Ordering::Relaxed);
						sink.emit(AgentEvent::AssistantDelta {
							session_id: Arc::clone(&session_id),
							turn_id: Arc::clone(&turn_id),
							text,
						});
					}
				},
				ModelDelta::Reasoning(text) => {
					if !text.is_empty() {
						attempt_emitted.store(true, Ordering::Relaxed);
						attempt_reasoning
							.lock()
							.unwrap_or_else(std::sync::PoisonError::into_inner)
							.push_str(&text);
						sink.emit(AgentEvent::AssistantReasoningDelta {
							session_id: Arc::clone(&session_id),
							turn_id: Arc::clone(&turn_id),
							text,
						});
					}
				},
				ModelDelta::ToolArguments { slot, id, name, arguments_delta } => {
					// Ephemeral preview only (see the variant docs):
					// forward identity + raw fragment; the parsed
					// arguments in the final response supersede it.
					if !arguments_delta.is_empty()
						|| id.as_ref().is_some_and(|value| !value.is_empty())
						|| name.as_ref().is_some_and(|value| !value.is_empty())
					{
						attempt_emitted.store(true, Ordering::Relaxed);
						sink.emit(AgentEvent::ToolArgumentsDelta {
							session_id: Arc::clone(&session_id),
							turn_id: Arc::clone(&turn_id),
							slot,
							attempt: stream_attempt.load(Ordering::Relaxed),
							call_id: id.unwrap_or_default(),
							name: name.unwrap_or_default(),
							arguments_delta,
						});
					}
				},
			}
		})
	}

	/// Resets per-attempt collector state; returns the attempt start.
	fn begin_attempt(&self) -> Instant {
		self.attempt_reasoning
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clear();
		*self.first_delta_at
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = None;
		self.attempt_emitted.store(false, Ordering::Relaxed);
		Instant::now()
	}

	fn reasoning_snapshot(&self) -> String {
		self.attempt_reasoning
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	fn first_delta(&self) -> Option<Instant> {
		*self.first_delta_at
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn emitted(&self) -> bool {
		self.attempt_emitted.load(Ordering::Relaxed)
	}

	fn note_retry(&self, attempt: u32) {
		self.stream_attempt.store(attempt, Ordering::Relaxed);
	}
}

impl SessionActor {
	/// Journals pending attempt usage/reasoning, then finishes the turn
	/// cancelled. Shared by every cancel boundary in the turn loop.
	pub(crate) async fn finish_cancelled(
		&mut self,
		turn_id: &str,
		model: &str,
		state: &TurnState,
	) -> Result<()> {
		self.journal_pending_attempt_usage(
			turn_id,
			model,
			&state.pending_usage,
			&state.pending_reasoning,
		)
		.await?;
		self.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
			.await
	}

	/// Journals pending attempt usage/reasoning, then finishes the turn
	/// failed with the given error/reason.
	pub(crate) async fn finish_failed_pending(
		&mut self,
		turn_id: &str,
		model: &str,
		state: &TurnState,
		error: Option<ApiError>,
		reason: Option<String>,
	) -> Result<()> {
		self.journal_pending_attempt_usage(
			turn_id,
			model,
			&state.pending_usage,
			&state.pending_reasoning,
		)
		.await?;
		self.finish_turn(turn_id, TurnStatus::Failed, error, reason).await
	}

	/// Loop-top step boundary: cancel/max-steps guards, step increment,
	/// steer absorption, compaction, and their cancel rechecks, in the
	/// original order. `Some(result)` is the finished turn's result to
	/// return; `None` proceeds to the model call.
	pub(crate) async fn turn_step_boundary(
		&mut self,
		state: &mut TurnState,
		model: &str,
		turn_id: &str,
		cancel: &CancelSignal,
		shared_records: &Arc<Mutex<HashMap<String, PromptRecord>>>,
		system_tokens: u64,
	) -> Result<Option<Result<()>>> {
		if is_cancelled(cancel) {
			return Ok(Some(self.finish_cancelled(turn_id, model, state).await));
		}
		if state.steps >= state.max_steps {
			return Ok(Some(
				self.finish_failed_pending(
					turn_id,
					model,
					state,
					None,
					Some("max_steps".to_string()),
				)
				.await,
			));
		}
		state.steps += 1;
		// Steer boundary (OMP TS `agent-loop.ts:1040-1044,1449-1458`):
		// fold queued steers in before this model call, after the
		// previous tool batch. Cancel/max-steps above leave the queue
		// intact for the follow-up drain at the actor loop top.
		self.absorb_steers(turn_id, shared_records, cancel).await?;
		if is_cancelled(cancel) {
			return Ok(Some(self.finish_cancelled(turn_id, model, state).await));
		}
		// Compaction boundary: previous step's tool batch is done and
		// the last assistant usage may have crossed the threshold —
		// never mid-tool-execution. Cheap no-op below threshold.
		self.maybe_compact_history(model, turn_id, cancel, system_tokens).await;
		if is_cancelled(cancel) {
			return Ok(Some(self.finish_cancelled(turn_id, model, state).await));
		}
		Ok(None)
	}

	/// Builds one step's model request: owned system context blocks
	/// plus the stored (sanitized-by-caller) history entries'
	/// messages, with the date/cwd reminder carried as a
	/// first-user override. The history messages come from the
	/// actor's shared mirror (`history_messages`): syncing clones
	/// only entries appended since the last build, and the request
	/// itself clones just the `Arc`, never the messages — so it
	/// stays `Send` outright across the gateway await.
	pub(crate) fn build_model_request(
		&mut self,
		model: &str,
		context_blocks: &[String],
		thinking_level: Option<&str>,
		max_output_tokens: Option<u64>,
	) -> ModelRequest<'static> {
		let system_messages: Vec<Message> = context_blocks
			.iter()
			.map(|block| Message::system(block.clone()))
			.collect();
		// Sanitize-once gate is the caller's (`run_turn`): the stored
		// entries are sanitized at open and re-sanitized in place only
		// after a dirtying live append, so this build syncs the mirror
		// from them as-is. The date/cwd reminder is unconditional (OMP
		// `date-cwd-reminder.ts` behavior via `prepended_first_user`).
		self.sync_history_messages();
		let first_user_override = prepended_first_user(&self.history_messages, &self.workspace_name);
		ModelRequest {
			model: model.to_string(),
			system_messages,
			messages: Arc::clone(&self.history_messages),
			first_user_override,
			tools: std::borrow::Cow::Borrowed(tool_definitions()),
			thinking_level: thinking_level.map(str::to_string),
			max_output_tokens,
		}
	}

	/// Consumes one step's stream with the retry policy: transient
	/// errors retry with exponential backoff (`Retry-After` floor),
	/// vetoed after any live delta was emitted; cancelled and terminal
	/// outcomes return for the caller to journal and finish. Billed
	/// usage/reasoning from failed attempts folds into `state`.
	pub(crate) async fn consume_attempt(
		model: Arc<dyn ModelGateway>,
		sink: Arc<dyn EventSink>,
		session_id: &str,
		stream_retries: u32,
		turn_id: &str,
		cancel: &CancelSignal,
		request: &ModelRequest<'_>,
		state: &mut TurnState,
	) -> AttemptOutcome {
		// No `&self`: the actor future must stay `Send`, and
		// SessionActor is not Sync (writer is Send-only), so nothing
		// actor-borrowed may live across the stream await. The
		// request shares the actor's `Arc` history snapshot
		// instead, so it is `Send` outright.
		let collector = DeltaCollector::new(sink, Arc::from(session_id), Arc::from(turn_id));
		let on_delta = collector.callback();
		let mut attempt = 0u32;
		let mut attempt_started_at = Instant::now();
		loop {
			attempt_started_at = collector.begin_attempt();
			match model.stream(request.clone(), cancel.clone(), on_delta.clone()).await {
				Ok(response) => {
					return AttemptOutcome::Response(ResponseReceipt {
						response,
						attempt_reasoning: collector.reasoning_snapshot(),
						first_delta_at: collector.first_delta(),
						attempt_started_at,
					});
				},
				Err(error) => {
					// Billed usage/reasoning from this failed attempt
					// (attached to the error by the gateway) joins the
					// pending fold so retry/terminal paths count it.
					if let Some(usage) = Self::usage_from_error_details(&error) {
						add_usage(&mut state.pending_usage, &usage);
					}
					{
						let reasoning = collector.reasoning_snapshot();
						if !reasoning.trim().is_empty() {
							state.pending_reasoning = reasoning;
						}
					}
					if is_cancelled(cancel) || error.code == ErrorCode::Cancelled {
						return AttemptOutcome::Cancelled;
					}
					// OMP parity (narrower): retry transient provider
					// errors before anything is journaled, with
					// exponential backoff; auth/protocol failures
					// surface immediately. A retry after any live
					// delta was emitted is vetoed (OMP TS
					// `turn-recovery.ts:1091`): emitted deltas are
					// irreversible on the wire and carry no attempt
					// discriminator for text/reasoning, so replaying
					// the request would splice both attempts live.
					let retryable = matches!(
						error.code,
						ErrorCode::Network
							| ErrorCode::RateLimited
							| ErrorCode::Timeout
							| ErrorCode::Unavailable
							| ErrorCode::Conflict
					);
					let retry_after =
						std::time::Duration::from_millis(error.retry_after_ms.unwrap_or(0));
					if collector.emitted() || !retryable || attempt >= stream_retries {
						// Billed usage from earlier empty attempts and
						// this failed attempt belongs in the journal.
						return AttemptOutcome::Terminal { error };
					}
					attempt += 1;
					collector.note_retry(attempt);
					// Exponential backoff plus up-to-250ms jitter (from
					// wall-clock nanos; no extra dependency) so concurrent
					// retries de-synchronize. `retry_after` stays a floor.
					let jitter_ms = u64::try_from(
						std::time::SystemTime::now()
							.duration_since(std::time::UNIX_EPOCH)
							.map(|elapsed| elapsed.as_nanos() % 250)
							.unwrap_or(0),
					)
					.unwrap_or(0);
					let backoff = retry_sleep(attempt, retry_after, jitter_ms);
					let mut cancel_wait = cancel.clone();
					tokio::select! {
						_ = tokio::time::sleep(backoff) => {},
						_ = wait_cancelled(&mut cancel_wait) => {
							return AttemptOutcome::Cancelled;
						},
					}
				},
			}
		}
	}

	/// Post-response disposition for one successful attempt: cancel
	/// recheck, timing stamps, empty-stop policy, pending-usage fold,
	/// assistant journal append, and the no-tool-calls stop boundary.
	/// `Finished` carries the already-awaited `finish_turn` result.
	pub(crate) async fn journal_assistant_response(
		&mut self,
		receipt: ResponseReceipt,
		state: &mut TurnState,
		model: &str,
		turn_id: &str,
		cancel: &CancelSignal,
		shared_records: &Arc<Mutex<HashMap<String, PromptRecord>>>,
		system_tokens: u64,
	) -> Result<AssistantOutcome> {
		let ResponseReceipt {
			mut response,
			attempt_reasoning,
			first_delta_at,
			attempt_started_at,
		} = receipt;
		if is_cancelled(cancel) {
			if let Some(usage) = &response.usage {
				add_usage(&mut state.pending_usage, usage);
			}
			if state.pending_reasoning.trim().is_empty() {
				state.pending_reasoning = if !response.reasoning.trim().is_empty() {
					response.reasoning.clone()
				} else {
					attempt_reasoning.clone()
				};
			}
			return Ok(AssistantOutcome::Finished(
				self.finish_cancelled(turn_id, model, state).await,
			));
		}
		let truncated = response.finish_reason.as_deref().is_some_and(|reason| {
			reason.eq_ignore_ascii_case("length") || reason.eq_ignore_ascii_case("max_tokens")
		});
		// Per-request timing (OMP TS usage-row.ts:61-69): stamp the
		// successful attempt's TTFT/duration onto its usage so turn
		// folds can sum durations and footers can show TTFT when
		// measured. A usage-less response gains a timing-only record
		// (measured values only — no token counts are invented).
		let usage = response.usage.get_or_insert_with(ModelUsage::default);
		if usage.ttft_ms.is_none() {
			usage.ttft_ms = first_delta_at.map(|at| {
				u64::try_from(at.duration_since(attempt_started_at).as_millis()).unwrap_or(u64::MAX)
			});
		}
		if usage.duration_ms.is_none() {
			usage.duration_ms =
				Some(u64::try_from(attempt_started_at.elapsed().as_millis()).unwrap_or(u64::MAX));
		}

		let mut assistant_data = AssistantMessageData {
			text: response.text,
			tool_calls: response.tool_calls,
			reasoning: if response.reasoning.trim().is_empty() {
				attempt_reasoning
			} else {
				response.reasoning
			},
			usage: response.usage,
			model: Some(model.to_string()),
			synthetic: false,
		};
		// Actionable = visible text or tool calls (OMP TS
		// `turn-recovery.ts:666-674`): reasoning alone is an empty
		// stop (no signature-backed thinking exists on this wire),
		// retried a few times, then terminal — never a silent
		// successful completion (`turn-recovery.ts:675-750`).
		if assistant_data.text.trim().is_empty() && assistant_data.tool_calls.is_empty() {
			if let Some(usage) = &assistant_data.usage {
				add_usage(&mut state.pending_usage, usage);
			}
			if !assistant_data.reasoning.trim().is_empty() {
				state.pending_reasoning = assistant_data.reasoning.clone();
			}
			state.empty_stops += 1;
			if state.empty_stops < 3 {
				return Ok(AssistantOutcome::Continue);
			}
			// Stop boundary: a queued steer forces another model call
			// in this turn (OMP TS `agent-loop.ts:1455-1458,1478-1483`).
			if self.absorb_steers(turn_id, shared_records, cancel).await? {
				return Ok(AssistantOutcome::Continue);
			}
			if is_cancelled(cancel) {
				return Ok(AssistantOutcome::Finished(
					self.finish_cancelled(turn_id, model, state).await,
				));
			}
			return Ok(AssistantOutcome::Finished(
				self.finish_failed_pending(
					turn_id,
					model,
					state,
					Some(ApiError::new(
						ErrorCode::Protocol,
						"provider returned an empty response (no text or tool calls) 3 times; giving up",
					)),
					Some("empty_stop".to_string()),
				)
				.await,
			));
		}
		// Fold billed usage from earlier empty attempts into this
		// journaled assistant so turn/session folds count it. The
		// pre-fold clone is this attempt's own usage: it (not the
		// folded sum) drives context percent/compaction.
		let response_usage = assistant_data.usage.clone();
		if let Some(pending) = state.pending_usage.take() {
			add_usage(&mut assistant_data.usage, &pending);
		}
		state.pending_reasoning.clear();
		state.empty_stops = 0;
		self.append_event_with_context(
			EventKind::AssistantMessage {
				turn_id: turn_id.to_string(),
				data: assistant_data.clone(),
			},
			response_usage,
		)
		.await?;

		if assistant_data.tool_calls.is_empty() {
			// Post-assistant compaction check (last usage just
			// journaled): runs before turn.finished so a crossing
			// compacts this turn, not the next one.
			self.maybe_compact_history(model, turn_id, cancel, system_tokens).await;
			// Stop boundary (OMP TS `agent-loop.ts:1455-1458,1478-1483`):
			// steering forces another turn in the same run; without a
			// steer the turn completes. A late steer landing after this
			// check but before turn.finished is drained as a follow-up
			// by the actor loop top.
			if self.absorb_steers(turn_id, shared_records, cancel).await? {
				return Ok(AssistantOutcome::Continue);
			}
			if is_cancelled(cancel) {
				return Ok(AssistantOutcome::Finished(
					self.finish_cancelled(turn_id, model, state).await,
				));
			}
			return Ok(AssistantOutcome::Finished(
				self.finish_turn(turn_id, TurnStatus::Completed, None, None).await,
			));
		}
		Ok(AssistantOutcome::Tools { tool_calls: assistant_data.tool_calls, truncated })
	}

	/// Executes one assistant step's tool batch: truncated responses
	/// journal skipped results without executing; otherwise the
	/// steer-mid-batch skip, concurrent read-only runs and sequential
	/// calls run in order, ending cancelled if cancel landed.
	pub(crate) async fn run_tool_batch(
		&mut self,
		turn_id: &str,
		model: &str,
		cancel: &CancelSignal,
		tool_calls: &[ToolCall],
		truncated: bool,
		state: &TurnState,
	) -> Result<BatchOutcome> {
		if truncated {
			// OMP parity: a length-truncated response may carry partial
			// tool calls — never execute them; journal skipped results
			// with guidance and let the model continue with smaller pieces.
			let guidance = "tool call skipped: response truncated (finish_reason=length); do not re-emit the same large payload — split it into smaller pieces";
			for call in tool_calls {
				self.append_tool_result(
					turn_id,
					call,
					&ToolExecution::failed(ApiError::invalid_request(guidance)),
				)
				.await?;
			}
			return Ok(BatchOutcome::Continue);
		}

		let mut cancelled = false;
		let mut call_index = 0usize;
		while call_index < tool_calls.len() {
			let call = &tool_calls[call_index];
			if cancelled || is_cancelled(cancel) {
				cancelled = true;
				self.append_tool_result(turn_id, call, &ToolExecution::failed(ApiError::cancelled()))
					.await?;
				call_index += 1;
				continue;
			}

			// Steer mid-batch (OMP TS `agent.ts:994-998`,
			// `agent-loop.ts:2447`): once at least one tool ran, a
			// pending steer skips every not-yet-started call in
			// this batch (journaled as skipped, in call order) and
			// ends the batch; the steer is absorbed at the loop-top
			// boundary as usual. The running tool is never aborted
			// for a steer.
			if call_index > 0 && self.has_pending_steer() {
				let guidance = "tool call skipped: new user message arrived before this call ran; remaining tools in this batch were not executed";
				for remaining in &tool_calls[call_index..] {
					let execution = ToolExecution {
						ok: false,
						content: Some(guidance.to_string()),
						error: Some(ApiError::invalid_request(guidance)),
						truncated: false,
						edit_context_before: None,
						edit_context_after: None,
						details: None,
						duration_ms: None,
					};
					self.append_tool_result(turn_id, remaining, &execution).await?;
				}
				break;
			}

			// A maximal run of consecutive shared-concurrency calls
			// (registry `Tool::concurrency`) that all pass the
			// `execute_call` preflight runs concurrently, bounded by
			// `MAX_CONCURRENT_READ_ONLY_TOOLS`. Anything else —
			// mutating tools, a run of one, ineligible calls
			// (`Ask`/`Deny`/invalid) — falls through to the unchanged
			// sequential `execute_call` path below, so mixed batches
			// keep their relative order and sequential semantics.
			if is_shared_tool(&call.name) {
				let mut run_end = call_index;
				while run_end < tool_calls.len()
					&& is_shared_tool(&tool_calls[run_end].name)
					&& self.read_only_call_is_concurrent_eligible(&tool_calls[run_end])
				{
					run_end += 1;
				}
				if run_end - call_index > 1 {
					let run = &tool_calls[call_index..run_end];
					// `ToolStarted` in call order, before any execution
					// (all of them, like tools a model listed together).
					for run_call in run {
						self.emit(AgentEvent::ToolStarted {
							session_id: self.session_id.clone(),
							call_id: run_call.id.clone(),
							name: run_call.name.clone(),
							arguments: run_call.arguments.clone(),
							args_summary: summarize_tool(&run_call.name, &run_call.arguments),
							ts: Some(now_ms()),
						});
					}
					let (ctx, _buffer) = self.make_tool_context(cancel, None, turn_id);
					let executions =
						Self::execute_read_only_run_concurrent(ctx, run, cancel).await;
					// Append results in CALL order, not completion
					// order: the journal pairs each result with its
					// assistant call, and history/timeline folds assume
					// results follow the calls in emitted order.
					for (run_call, execution) in run.iter().zip(executions) {
						// Completed executions keep their real result
						// even if cancel landed while they ran; the
						// batch still ends cancelled before the next
						// not-started tool.
						if execution
							.error
							.as_ref()
							.is_some_and(|error| error.code == ErrorCode::Cancelled)
						{
							cancelled = true;
						}
						self.append_tool_result(turn_id, run_call, &execution).await?;
					}
					call_index = run_end;
					continue;
				}
			}

			let executed = self.execute_call(turn_id, call, cancel, &mut cancelled).await?;
			// Journal the final (post-mutator) call so after-tool
			// hooks and observers see the arguments that ran.
			let final_call = ToolCall {
				id: call.id.clone(),
				name: call.name.clone(),
				arguments: executed.arguments,
			};
			self.append_tool_result(turn_id, &final_call, &executed.execution).await?;
			call_index += 1;
		}

		if cancelled || is_cancelled(cancel) {
			return Ok(BatchOutcome::Finished(
				self.finish_cancelled(turn_id, model, state).await,
			));
		}
		Ok(BatchOutcome::Continue)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	struct NullSink;

	impl EventSink for NullSink {
		fn emit(&self, _event: AgentEvent) {}
	}

	#[test]
	fn retry_sleep_caps_at_sixty_seconds_and_honors_smaller_retry_after() {
		assert_eq!(retry_sleep(1, Duration::from_secs(3600), 0), Duration::from_secs(60));
		assert_eq!(retry_sleep(1, Duration::from_secs(5), 0), Duration::from_secs(5));
		assert_eq!(retry_sleep(5, Duration::ZERO, 250), Duration::from_millis(8250));
	}

	#[test]
	fn first_delta_at_ignores_empty_deltas() {
		let collector =
			DeltaCollector::new(Arc::new(NullSink), Arc::from("s"), Arc::from("t"));
		let on_delta = collector.callback();
		on_delta(ModelDelta::Text(String::new()));
		on_delta(ModelDelta::Reasoning(String::new()));
		on_delta(ModelDelta::ToolArguments {
			slot: 0,
			id: None,
			name: None,
			arguments_delta: String::new(),
		});
		assert!(collector.first_delta().is_none(), "empty deltas must not stamp TTFT");
		on_delta(ModelDelta::Text("hi".to_string()));
		assert!(collector.first_delta().is_some());

		let _ = collector.begin_attempt();
		on_delta(ModelDelta::Reasoning("thinking".to_string()));
		assert!(collector.first_delta().is_some());
	}
}
