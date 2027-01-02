use std::{
	collections::{HashMap, VecDeque},
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, AtomicU32, Ordering},
	},
	time::{Duration, Instant},
};

use serde_json::Value;
use tokio::sync::watch;

use crate::{
	args::summarize_tool_with,
	context_build::prepended_first_user,
	domain::{
		AgentEvent, ApiError, AssistantMessageData, ErrorCode, EventKind, Message, MessageRole,
		ModelDelta, ModelRequest, ModelResponse, ModelUsage, Result, RosterLatch, ToolCall,
		ToolDefinition, TurnStatus, estimate_tools_tokens, now_ms, roster_fingerprint,
	},
	edit_core::EditMode,
	engine::{SessionActor, is_shared_tool},
	hooks::{BeforeToolCall, HookDecision, HookPipeline, StreamRuleMatch},
	policy::PolicyAction,
	ports::{
		CancelSignal, DeltaCallback, EventSink, ModelGateway, PromptRecord, ToolExecution,
		ToolRegistry, ValidatedCall, add_usage, is_cancelled, wait_cancelled,
	},
	repetition::{
		EXACT_CYCLE_REDIRECT, LoopGuard, LoopSignal, NormalizedExchange, RepetitionLimits,
		TOOL_LOOP_REDIRECT,
	},
	tool_scheduler::subjects_for_call,
};

/// Lead time, in steps, for the ephemeral subagent budget reminder
/// attached to the tail of `request.messages` before the hard stop.
const SUBAGENT_REMINDER_LEAD_STEPS: usize = 2;

/// Ephemeral tail notice for the parent max_steps wrap-up request
/// (tools disabled, never journaled).
pub(crate) const WRAP_UP_NOTICE: &str =
	"<system-reminder>Step limit reached (max_steps). Tools are disabled for this final step; \
	 provide a concise summary of progress, remaining work, and blockers now.</system-reminder>";

/// Hard cap on wrap-up refunds per turn: a refunded wrap-up step
/// (context-overflow compaction retry, signature recovery, or TTSR
/// injection) restores wrap-up eligibility at most this many times,
/// so repeated overflow/TTSR signals cannot loop the final step
/// forever — past the cap the next boundary fails `max_steps`.
const MAX_WRAP_UP_REFUNDS: usize = 2;

/// Builds the model-facing tool roster from the registry and edit mode.
/// Shared by the per-turn roster latch and the session-open context
/// breakdown estimate so both see the same schema transforms.
pub(crate) fn roster_definitions(
	registry: &ToolRegistry,
	edit_mode: EditMode,
) -> Vec<ToolDefinition> {
	roster_definitions_filtered(registry, edit_mode, &[])
}

/// [`roster_definitions`] minus every tool named in `disabled`
/// (the `tools.disabled` config key): the schema never reaches
/// the model, so prefix tokens drop and no refused calls occur.
pub(crate) fn roster_definitions_filtered(
	registry: &ToolRegistry,
	edit_mode: EditMode,
	disabled: &[String],
) -> Vec<ToolDefinition> {
	let mut definitions = registry.definitions();
	if !disabled.is_empty() {
		definitions.retain(|definition| !disabled.iter().any(|name| name == &definition.name));
	}
	// Hashline trap: outside Hashline mode the `edit`
	// schema must not advertise the `{input}` form the
	// runtime would reject; inside it, drop the replace
	// keys and describe only the hashline payload.
	if edit_mode != EditMode::Hashline {
		for definition in &mut definitions {
			if definition.name == "edit" {
				if let Some(properties) = definition
					.parameters
					.get_mut("properties")
					.and_then(Value::as_object_mut)
				{
					properties.remove("input");
				}
				if let Some(cut) = definition.description.find(" In Hashline mode") {
					definition.description.truncate(cut);
				}
			}
		}
	} else {
		for definition in &mut definitions {
			if definition.name == "edit" {
				if let Some(properties) = definition
					.parameters
					.get_mut("properties")
					.and_then(Value::as_object_mut)
				{
					properties.remove("old");
					properties.remove("new");
					properties.remove("edits");
				}
				definition.description =
					"Apply a hashline {input} payload of [PATH#TAG] sections.".to_string();
			}
		}
	}
	definitions
}

/// Hard cap on one retry sleep: a provider-supplied `Retry-After`
/// (or any computed backoff) must never park a turn unbounded.
const MAX_RETRY_SLEEP: Duration = Duration::from_secs(60);

/// Bounded exact-cycle injection-retry budget per turn.
const MAX_EXACT_CYCLE_INJECTIONS: usize = 2;

/// Max retries allowed after consecutive thinking-only stream cutoffs
/// (reasoning deltas emitted, then a retryable stream error) per step.
const MAX_THINKING_ONLY_RETRIES: u32 = 1;

/// Why a successful provider completion carried no usable public answer
/// (donor `EmptyCompletionKind`, classification precedence preserved).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EmptyCompletionKind {
	/// No content-bearing signal occurred.
	NoContent,
	/// Text was emitted but contained only Unicode whitespace.
	WhitespaceOnly,
	/// Reasoning was emitted but no visible text or tool call followed.
	ThinkingOnly,
	/// A block/delta began but produced no content.
	EmptyBlocks,
}

impl EmptyCompletionKind {
	/// Donor wire/log string form (`empty.rs:217-226`).
	pub(crate) const fn as_str(self) -> &'static str {
		match self {
			Self::NoContent => "no-content",
			Self::WhitespaceOnly => "whitespace-only",
			Self::ThinkingOnly => "thinking-only",
			Self::EmptyBlocks => "empty-blocks",
		}
	}

	/// Engine reason-token form used in `empty_stop/<kind>`.
	pub(crate) const fn reason_tag(self) -> &'static str {
		match self {
			Self::NoContent => "no_content",
			Self::WhitespaceOnly => "whitespace_only",
			Self::ThinkingOnly => "thinking_only",
			Self::EmptyBlocks => "empty_blocks",
		}
	}
}

/// Classifies one empty stop from available response/stream signals using
/// the donor precedence: reasoning, then any text (whitespace-only), then an
/// opened-but-empty block, else no content at all.
fn classify_empty_completion(
	response_text: &str,
	streamed_text: &str,
	reasoning: &str,
	saw_block: bool,
) -> EmptyCompletionKind {
	if reasoning
		.chars()
		.any(|character| !character.is_whitespace())
	{
		return EmptyCompletionKind::ThinkingOnly;
	}
	if !response_text.is_empty() || !streamed_text.is_empty() {
		return EmptyCompletionKind::WhitespaceOnly;
	}
	if saw_block {
		return EmptyCompletionKind::EmptyBlocks;
	}
	EmptyCompletionKind::NoContent
}

/// Bounded retry guidance appended to the request after an exact-cycle signal.
fn exact_cycle_guidance(attempt: usize, maximum: usize) -> String {
	format!("{EXACT_CYCLE_REDIRECT}\nAttempt #{attempt}/{maximum}")
}

/// Folds one non-final attempt's billed usage into `pending_usage`.
/// Untimed `output_tokens` (`generation_ms.is_none()`) are dropped so
/// the final `output_tokens / generation_ms` tok/s numerator cannot mix
/// them with timed attempts; billed input/cost/timing still fold. This
/// normalization happens per attempt before aggregation, so mixed
/// timed+untimed pending attempts keep only the timed output tokens.
fn add_pending_attempt_usage(pending: &mut Option<ModelUsage>, usage: &ModelUsage) {
	if usage.generation_ms.is_none() && usage.output_tokens.is_some() {
		let mut normalized = usage.clone();
		normalized.output_tokens = None;
		add_usage(pending, &normalized);
	} else {
		add_usage(pending, usage);
	}
}

/// Interactive-approval floor for dynamic MCP tools (ATT-46): an
/// `mcp__*` call must never be allowed through a non-Prompt mode, in
/// either the sequential or the shared parallel batch path.
fn mcp_prompt_floor_error(name: &str, mode: crate::policy::PermissionMode) -> Option<ApiError> {
	(name.starts_with("mcp__") && !matches!(mode, crate::policy::PermissionMode::Prompt)).then(
		|| ApiError::new(ErrorCode::Denied, "mcp tool requires interactive approval (prompt mode)"),
	)
}

/// Guidance journaled for tools skipped when a steer lands mid-batch:
/// the call never ran, so its effect must not be assumed done or
/// verified — the model has to re-emit it if still needed.
const STEER_SKIPPED_GUIDANCE: &str = "tool call skipped: new user message arrived before this \
                                      call ran; remaining tools in this batch were not executed; \
                                      this call did NOT run and was NOT verified — do not assume \
                                      its effect happened; re-emit it if still needed";

/// Retry sleep for a 1-based `attempt`: exponential backoff
/// (500ms doubling, exponent capped) plus jitter, floored by the
/// provider's `Retry-After`, capped at [`MAX_RETRY_SLEEP`].
fn retry_sleep(attempt: u32, retry_after: Duration, jitter_ms: u64, cap: Duration) -> Duration {
	Duration::from_millis((500u64 << attempt.saturating_sub(1).min(4)) + jitter_ms)
		.max(retry_after)
		.min(cap.min(MAX_RETRY_SLEEP))
}

/// Whether a provider `HTTP 400` rejection is a thinking/tool-signature
/// mismatch our one-shot recovery may clear. Normalizes the message by
/// stripping backticks and lowercasing, then matches ONLY the known
/// Anthropic/Gemini signature rejection phrases — never the benign
/// missing/expected-thinking diagnostics, which a clear cannot fix.
#[must_use]
pub(crate) fn is_signature_retryable_error(error: &ApiError) -> bool {
	if error.code != ErrorCode::InvalidRequest {
		return false;
	}
	let normalized: String = error
		.message
		.chars()
		.filter(|ch| *ch != '`')
		.flat_map(char::to_lowercase)
		.collect();
	[
		"invalid signature in thinking block",
		"bound to a different conversation",
		"invalid thought signature",
		"corrupted thought signature",
	]
	.iter()
	.any(|needle| normalized.contains(needle))
}

/// A repeated-call warning awaiting attachment to the tool result of
/// the next model request. Anchored to the assistant entry's journal
/// seq and the call's position inside that message so
/// `sanitize_in_place` id rewrites (`c1` -> `c1#2`) resolve to the
/// post-sanitize call id.
struct PendingLoopWarning {
	/// Journal seq of the assistant entry that emitted the repeated call.
	seq_index:  u64,
	/// Position of the call within the assistant message's `tool_calls`.
	call_index: usize,
	/// Call id to look up in the model request; refreshed to the
	/// post-sanitize id before the next request is built.
	call_id:    String,
}

/// Mutable per-turn bookkeeping folded across steps/attempts of one
/// `run_turn`: step and empty-stop counters plus billed usage/reasoning
/// from failed or empty attempts awaiting a journal fold.
pub(crate) struct TurnState {
	steps: usize,
	max_steps: usize,
	pub(crate) empty_stops: usize,
	pending_usage: Option<ModelUsage>,
	pub(crate) pending_reasoning: String,
	/// 1-based LLM-request ordinal within the current turn (0 before the
	/// first request; increments per issued request including retries).
	pub(crate) step_index: u32,
	/// Consecutive identical tool-call detector (donor repetition guard);
	/// lives with the turn so rewind/turn-end starts it fresh.
	loop_guard: LoopGuard,
	/// Mutation epoch last observed by [`Self::loop_guard`]; a change
	/// resets the guard so a mutating tool result restarts detection.
	loop_guard_epoch: Option<u32>,
	/// Repeated calls awaiting their warning line in the next request.
	pending_loop_warnings: VecDeque<PendingLoopWarning>,
	/// Tool exchanges (`name\0arguments\0result`) accumulated for the
	/// current step, observed by the cross-turn guard after the batch.
	step_exchanges: Vec<NormalizedExchange>,
	/// Ephemeral tail reminder for the current step (subagent roles only):
	/// consumed by `request_with_loop_warnings` and attached to a copied
	/// request message list, never to journal state.
	subagent_reminder: Option<String>,
	/// Resolved soft step cap for subagent sessions (spawner-set via
	/// config); `None` keeps the legacy near-hard-cap reminder window.
	pub(crate) soft_cap: Option<usize>,
	/// Exact-cycle injection-retries already spent in this turn (cap
	/// [`MAX_EXACT_CYCLE_INJECTIONS`]).
	exact_cycle_injections: usize,
	/// Whether the single max_steps wrap-up request was already granted.
	wrap_up_used: bool,
	/// How many times a refunded wrap-up step restored eligibility
	/// in this turn (cap [`MAX_WRAP_UP_REFUNDS`]).
	wrap_up_refunds: usize,
	/// True while the next/current request is that wrap-up step.
	pub(crate) wrap_up_active: bool,
}

impl TurnState {
	pub(crate) fn new(max_steps: usize) -> Self {
		Self {
			steps: 0,
			max_steps,
			empty_stops: 0,
			pending_usage: None,
			pending_reasoning: String::new(),
			step_index: 0,
			loop_guard: LoopGuard::new(RepetitionLimits::default()),
			loop_guard_epoch: None,
			pending_loop_warnings: VecDeque::new(),
			step_exchanges: Vec::new(),
			subagent_reminder: None,
			soft_cap: None,
			exact_cycle_injections: 0,
			wrap_up_used: false,
			wrap_up_refunds: 0,
			wrap_up_active: false,
		}
	}

	/// Records one tool exchange for the cross-turn guard, in step
	/// order, from the journaled tool result text.
	pub(crate) fn record_step_exchange(&mut self, call: &ToolCall, result_text: &str) {
		let unit = format!("{}\u{0}{}\u{0}{result_text}", call.name, call.arguments);
		self
			.step_exchanges
			.push(NormalizedExchange::from_unit(&unit));
	}

	/// Takes the exchanges accumulated for the completed step.
	pub(crate) fn take_step_exchanges(&mut self) -> Vec<NormalizedExchange> {
		std::mem::take(&mut self.step_exchanges)
	}

	/// Resolves pending loop warnings to their post-sanitize call ids
	/// by looking each anchored assistant entry up in `history`.
	pub(crate) fn resolve_pending_loop_warnings(&mut self, history: &[crate::domain::HistoryEntry]) {
		// Expire warnings whose anchored assistant entry is gone (or
		// lost the call slot): the anchor cannot reappear within the
		// turn, and retaining the stale raw id could attach the
		// warning to a later unrelated call reusing that id.
		self.pending_loop_warnings.retain(|warning| {
			history.iter().any(|entry| {
				entry.seq == warning.seq_index
					&& entry.message.tool_calls.get(warning.call_index).is_some()
			})
		});
		for warning in &mut self.pending_loop_warnings {
			if let Some(entry) = history.iter().find(|entry| entry.seq == warning.seq_index)
				&& let Some(call) = entry.message.tool_calls.get(warning.call_index)
			{
				warning.call_id = call.id.clone();
			}
		}
	}

	/// Gives back one step of budget (TTSR retry: the interrupted
	/// attempt must not consume the step it is retrying). A refunded
	/// wrap-up step never incremented `steps`, so the count stays at
	/// `max_steps` and eligibility is restored (the next boundary
	/// re-grants the tools-disabled step) up to
	/// [`MAX_WRAP_UP_REFUNDS`] times; past the cap eligibility stays
	/// spent at the same count, so the next boundary fails
	/// `max_steps` instead of looping on repeated overflow/TTSR.
	pub(crate) fn refund_step(&mut self) {
		if self.wrap_up_active {
			self.wrap_up_active = false;
			if self.wrap_up_refunds < MAX_WRAP_UP_REFUNDS {
				self.wrap_up_refunds += 1;
				self.wrap_up_used = false;
			}
			return;
		}
		self.steps = self.steps.saturating_sub(1);
	}

	/// Marks one LLM request as issued and returns its 1-based ordinal.
	pub(crate) fn begin_request(&mut self) -> u32 {
		self.step_index = self.step_index.saturating_add(1);
		self.step_index
	}
}

/// Successful stream result plus the per-attempt collector snapshot the
/// post-response paths read (reasoning fallback, timing stamps).
pub(crate) struct ResponseReceipt {
	response:           ModelResponse,
	attempt_reasoning:  String,
	attempt_text:       String,
	saw_block:          bool,
	first_delta_at:     Option<Instant>,
	decode_ms:          Option<u64>,
	attempt_started_at: Instant,
}

impl ResponseReceipt {
	/// Per-step textual progress: any visible assistant text in this
	/// step's response resets the cross-turn repetition streak.
	pub(crate) fn textual_progress(&self) -> bool {
		!self.response.text.trim().is_empty()
	}
}

/// Outcome of the retry/backoff stream loop for one step.
pub(crate) enum AttemptOutcome {
	Response(ResponseReceipt),
	Cancelled,
	Terminal { error: ApiError, emitted: bool },
	Ttsr { matches: Vec<StreamRuleMatch> },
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
	sink:              Arc<dyn EventSink>,
	hooks:             Arc<HookPipeline>,
	registry:          Arc<ToolRegistry>,
	session_id:        Arc<str>,
	turn_id:           Arc<str>,
	attempt_reasoning: Arc<Mutex<String>>,
	attempt_text:      Arc<Mutex<String>>,
	attempt_tool_args: Arc<Mutex<HashMap<usize, String>>>,
	ttsr_matches:      Arc<Mutex<Vec<StreamRuleMatch>>>,
	ttsr_fired:        Arc<AtomicBool>,
	exact_fired:       Arc<AtomicBool>,
	child_cancel:      Arc<watch::Sender<bool>>,
	stream_attempt:    Arc<AtomicU32>,
	/// 1-based LLM-request ordinal of the attempt currently streaming;
	/// copied onto ephemeral delta events so live consumers can group
	/// them into the same step as the durable assistant/tool rows.
	step_index:        Arc<AtomicU32>,
	/// Substantive emission (non-whitespace text or any tool-argument
	/// delta): the only irreversible output that vetoes a retry.
	attempt_emitted:   Arc<AtomicBool>,
	first_delta_at:    Arc<Mutex<Option<Instant>>>,
	decode:            Arc<Mutex<DecodeSpan>>,
	saw_block:         Arc<AtomicBool>,
	exact_guard:       Arc<Mutex<LoopGuard>>,
	exact_signal:      Arc<Mutex<Option<LoopSignal>>>,
}

/// Per-gap cap on stall-filtered decode timing: network waits and provider
/// stalls longer than this contribute at most the cap, never the wall time.
const MAX_DECODE_GAP_MS: u64 = 2_500;

/// Minimum accumulated decode span reported as a fallback measurement;
/// shorter spans are below the footer-rate floor anyway.
const MIN_DECODE_MS: u64 = 100;

/// Accumulates content-delta gaps within one stream attempt. A single
/// buffered burst has one instant (zero span) and returns `None` instead of
/// fabricating throughput; distinct instants and the minimum sum filter
/// sub-100ms noise.
#[derive(Debug, Default)]
struct DecodeSpan {
	last:              Option<Instant>,
	distinct_instants: u64,
	sum_ms:            u64,
}

impl DecodeSpan {
	fn observe(&mut self, now: Instant) {
		match self.last {
			None => {
				self.last = Some(now);
				self.distinct_instants = 1;
			},
			Some(last) if now != last => {
				self.distinct_instants = self.distinct_instants.saturating_add(1);
				let gap_ms =
					u64::try_from(now.saturating_duration_since(last).as_millis()).unwrap_or(u64::MAX);
				self.sum_ms = self.sum_ms.saturating_add(gap_ms.min(MAX_DECODE_GAP_MS));
				self.last = Some(now);
			},
			Some(_) => {},
		}
	}

	fn finish(&self) -> Option<u64> {
		(self.distinct_instants >= 2 && self.sum_ms >= MIN_DECODE_MS).then_some(self.sum_ms)
	}
}

/// Records freshly fired stream-rule matches for this attempt:
/// returns `true` when any matched (the caller then cancels the
/// per-attempt child stream and stops emitting further deltas).
fn note_stream_matches(
	matches: &Mutex<Vec<StreamRuleMatch>>,
	fired: &AtomicBool,
	child_cancel: &watch::Sender<bool>,
	new_matches: Vec<StreamRuleMatch>,
) -> bool {
	if new_matches.is_empty() {
		return false;
	}
	matches
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.extend(new_matches);
	fired.store(true, Ordering::Relaxed);
	let _ = child_cancel.send(true);
	true
}

impl DeltaCollector {
	fn new(
		sink: Arc<dyn EventSink>,
		hooks: Arc<HookPipeline>,
		session_id: Arc<str>,
		turn_id: Arc<str>,
		registry: Arc<ToolRegistry>,
	) -> Self {
		let (child_cancel, _rx) = watch::channel(false);
		Self {
			sink,
			hooks,
			registry,
			session_id,
			turn_id,
			attempt_reasoning: Arc::new(Mutex::new(String::new())),
			attempt_text: Arc::new(Mutex::new(String::new())),
			attempt_tool_args: Arc::new(Mutex::new(HashMap::new())),
			ttsr_matches: Arc::new(Mutex::new(Vec::new())),
			ttsr_fired: Arc::new(AtomicBool::new(false)),
			exact_fired: Arc::new(AtomicBool::new(false)),
			child_cancel: Arc::new(child_cancel),
			stream_attempt: Arc::new(AtomicU32::new(0)),
			step_index: Arc::new(AtomicU32::new(0)),
			attempt_emitted: Arc::new(AtomicBool::new(false)),
			first_delta_at: Arc::new(Mutex::new(None)),
			decode: Arc::new(Mutex::new(DecodeSpan::default())),
			saw_block: Arc::new(AtomicBool::new(false)),
			exact_guard: Arc::new(Mutex::new(LoopGuard::new(RepetitionLimits::default()))),
			exact_signal: Arc::new(Mutex::new(None)),
		}
	}

	fn child_receiver(&self) -> watch::Receiver<bool> {
		self.child_cancel.subscribe()
	}

	fn child_sender(&self) -> Arc<watch::Sender<bool>> {
		Arc::clone(&self.child_cancel)
	}

	fn run_check(&self, digest: Option<&str>, entries: &[String]) -> bool {
		let new_matches =
			self
				.hooks
				.check_stream_rules(&self.session_id, &self.turn_id, digest, entries);
		note_stream_matches(&self.ttsr_matches, &self.ttsr_fired, &self.child_cancel, new_matches)
	}

	fn matches_snapshot(&self) -> Vec<StreamRuleMatch> {
		self
			.ttsr_matches
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	/// Final-response TTSR projection: checks the response text and
	/// reasoning (buffer as both digest and sole entry, so digest
	/// rules and entry rules both fire) plus each parsed tool call
	/// through its registry matcher projection. Returns every match
	/// recorded for this attempt (streaming checks included).
	fn check_response(&self, response: &ModelResponse) -> Vec<StreamRuleMatch> {
		if !response.text.is_empty() {
			let entries = vec![response.text.clone()];
			self.run_check(Some(&response.text), &entries);
		}
		let reasoning = if response.reasoning.trim().is_empty() {
			self.reasoning_snapshot()
		} else {
			response.reasoning.clone()
		};
		if !reasoning.is_empty() {
			let entries = vec![reasoning.clone()];
			self.run_check(Some(&reasoning), &entries);
		}
		for call in &response.tool_calls {
			if let Some(tool) = self.registry.by_name(&call.name) {
				let digest = tool.matcher_digest(&call.arguments);
				let entries = tool.matcher_entries(&call.arguments);
				self.run_check(digest.as_deref(), &entries);
			}
		}
		self.matches_snapshot()
	}

	/// Builds the delta callback handed to the gateway; body moved
	/// verbatim from the former inline closure in `run_turn`.
	fn callback(&self) -> DeltaCallback {
		let sink = Arc::clone(&self.sink);
		let hooks = Arc::clone(&self.hooks);
		let session_id = Arc::clone(&self.session_id);
		let turn_id = Arc::clone(&self.turn_id);
		let attempt_reasoning = Arc::clone(&self.attempt_reasoning);
		let attempt_text = Arc::clone(&self.attempt_text);
		let attempt_tool_args = Arc::clone(&self.attempt_tool_args);
		let ttsr_matches = Arc::clone(&self.ttsr_matches);
		let ttsr_fired = Arc::clone(&self.ttsr_fired);
		let exact_fired = Arc::clone(&self.exact_fired);
		let child_cancel = Arc::clone(&self.child_cancel);
		let stream_attempt = Arc::clone(&self.stream_attempt);
		let step_index = Arc::clone(&self.step_index);
		let attempt_emitted = Arc::clone(&self.attempt_emitted);
		let first_delta_at = Arc::clone(&self.first_delta_at);
		let decode = Arc::clone(&self.decode);
		let saw_block = Arc::clone(&self.saw_block);
		let exact_guard = Arc::clone(&self.exact_guard);
		let exact_signal = Arc::clone(&self.exact_signal);
		Arc::new(move |delta: ModelDelta| {
			// After a TTSR match or exact-cycle fire the child stream
			// is cancelled and no further deltas are emitted (the
			// step retries clean).
			if ttsr_fired.load(Ordering::Relaxed) || exact_fired.load(Ordering::Relaxed) {
				return;
			}
			saw_block.store(true, Ordering::Relaxed);
			let has_content = match &delta {
				ModelDelta::Text(text) | ModelDelta::Reasoning(text) => !text.is_empty(),
				ModelDelta::ToolArguments { id, name, arguments_delta, .. } => {
					!arguments_delta.is_empty()
						|| id.as_ref().is_some_and(|value| !value.is_empty())
						|| name.as_ref().is_some_and(|value| !value.is_empty())
				},
			};
			if has_content {
				// Measure decode gaps before any TTSR/exact-cycle gate
				// or `sink.emit`: bridge overflow drops downstream
				// events and must never corrupt the timing.
				let now = Instant::now();
				let mut slot = first_delta_at
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				if slot.is_none() {
					*slot = Some(now);
				}
				drop(slot);
				decode
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.observe(now);
			}
			// L3 check on the accumulated buffer (digest + sole entry)
			// before anything is emitted for this delta: the check
			// runs on the borrowed buffer under the same lock — no
			// whole-buffer clone and no entries allocation per token.
			match delta {
				ModelDelta::Text(text) => {
					if !text.is_empty() {
						let fired = {
							let mut slot = attempt_text
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner);
							slot.push_str(&text);
							let new_matches = hooks.check_buffer(&session_id, &turn_id, &slot);
							note_stream_matches(&ttsr_matches, &ttsr_fired, &child_cancel, new_matches)
						};
						if fired {
							return;
						}
						// Exact-cycle observation runs only when TTSR
						// did not fire this step; the signal is handled
						// after the attempt finishes so TTSR keeps
						// priority and user cancel is checked first.
						if let Some(signal) = exact_guard
							.lock()
							.unwrap_or_else(std::sync::PoisonError::into_inner)
							.observe_exact_cycle(&text)
						{
							let mut slot = exact_signal
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner);
							if slot.is_none() {
								*slot = Some(signal);
							}
							drop(slot);
							exact_fired.store(true, Ordering::Relaxed);
							// Abort the runaway stream now instead of
							// billing to the provider's finish (TTSR
							// parity); the Err branch consults the
							// stored signal after cancel checks.
							let _ = child_cancel.send(true);
							return;
						}
						if !text.trim().is_empty() {
							attempt_emitted.store(true, Ordering::Relaxed);
						}
						sink.emit(AgentEvent::AssistantDelta {
							session_id: Arc::clone(&session_id),
							turn_id: Arc::clone(&turn_id),
							text,
							step_index: step_index.load(Ordering::Relaxed),
						});
					}
				},
				ModelDelta::Reasoning(text) => {
					if !text.is_empty() {
						let fired = {
							let mut slot = attempt_reasoning
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner);
							slot.push_str(&text);
							let new_matches = hooks.check_buffer(&session_id, &turn_id, &slot);
							note_stream_matches(&ttsr_matches, &ttsr_fired, &child_cancel, new_matches)
						};
						if fired {
							return;
						}
						sink.emit(AgentEvent::AssistantReasoningDelta {
							session_id: Arc::clone(&session_id),
							turn_id: Arc::clone(&turn_id),
							text,
							step_index: step_index.load(Ordering::Relaxed),
						});
					}
				},
				ModelDelta::ToolArguments { slot, id, name, arguments_delta } => {
					if !arguments_delta.is_empty()
						|| id.as_ref().is_some_and(|value| !value.is_empty())
						|| name.as_ref().is_some_and(|value| !value.is_empty())
					{
						if !arguments_delta.is_empty() {
							let fired = {
								let mut map = attempt_tool_args
									.lock()
									.unwrap_or_else(std::sync::PoisonError::into_inner);
								let entry = map.entry(slot).or_default();
								entry.push_str(&arguments_delta);
								let new_matches = hooks.check_buffer(&session_id, &turn_id, entry);
								note_stream_matches(&ttsr_matches, &ttsr_fired, &child_cancel, new_matches)
							};
							if fired {
								return;
							}
						}
						attempt_emitted.store(true, Ordering::Relaxed);
						sink.emit(AgentEvent::ToolArgumentsDelta {
							session_id: Arc::clone(&session_id),
							turn_id: Arc::clone(&turn_id),
							slot,
							attempt: stream_attempt.load(Ordering::Relaxed),
							call_id: id.unwrap_or_default(),
							name: name.unwrap_or_default(),
							arguments_delta,
							step_index: step_index.load(Ordering::Relaxed),
						});
					}
				},
			}
		})
	}

	fn set_step_index(&self, step_index: u32) {
		self.step_index.store(step_index, Ordering::Relaxed);
	}

	/// Resets per-attempt collector state; returns the attempt start.
	fn begin_attempt(&self) -> Instant {
		// Per-attempt (retry) reset: buffers, TTSR matches/fired flag
		// and the child cancel all restart, and `reset_buffer` clears
		// any transient stream-buffer state in the pipeline (a
		// documented no-op today; per-session repeat state survives).
		self
			.attempt_reasoning
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clear();
		self
			.attempt_text
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clear();
		self
			.attempt_tool_args
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clear();
		self
			.ttsr_matches
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clear();
		self.ttsr_fired.store(false, Ordering::Relaxed);
		self.exact_fired.store(false, Ordering::Relaxed);
		let _ = self.child_cancel.send(false);
		self.hooks.reset_buffer();
		*self
			.first_delta_at
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = None;
		*self
			.decode
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = DecodeSpan::default();
		// Retry reset: reasoning/text/tool buffers, decode span, TTFT
		// stamp, substantive-emission flag and saw_block all restart so
		// an uncommitted failed attempt never leaks into the next one.
		self.attempt_emitted.store(false, Ordering::Relaxed);
		self.saw_block.store(false, Ordering::Relaxed);
		self
			.exact_guard
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.reset();
		*self
			.exact_signal
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = None;
		Instant::now()
	}

	fn reasoning_snapshot(&self) -> String {
		self
			.attempt_reasoning
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	fn text_snapshot(&self) -> String {
		self
			.attempt_text
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	fn saw_block(&self) -> bool {
		self.saw_block.load(Ordering::Relaxed)
	}

	/// Returns the captured exact-cycle signal, forcing one final
	/// exact-suffix scan for cycles completed after the last cadence scan.
	fn exact_cycle_signal(&self) -> Option<LoopSignal> {
		let stored = self
			.exact_signal
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone();
		if stored.is_some() {
			return stored;
		}
		let signal = self
			.exact_guard
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.finish_exact_cycle();
		if signal.is_some() {
			*self
				.exact_signal
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner) = signal.clone();
		}
		signal
	}

	fn first_delta(&self) -> Option<Instant> {
		*self
			.first_delta_at
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn decode_ms(&self) -> Option<u64> {
		self
			.decode
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.finish()
	}

	/// Whether this attempt produced substantive output (non-whitespace
	/// text or tool-argument deltas). Reasoning and whitespace-only text
	/// deltas never set it, so they do not veto a retry.
	fn emitted(&self) -> bool {
		self.attempt_emitted.load(Ordering::Relaxed)
	}

	/// Whether this attempt produced reasoning but no substantive
	/// output: a thinking-only cutoff, retryable at most once.
	fn thinking_only(&self) -> bool {
		!self.reasoning_snapshot().trim().is_empty() && !self.emitted()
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
		self
			.journal_pending_attempt_usage(
				turn_id,
				model,
				&state.pending_usage,
				&state.pending_reasoning,
			)
			.await?;
		self
			.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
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
		self
			.journal_pending_attempt_usage(
				turn_id,
				model,
				&state.pending_usage,
				&state.pending_reasoning,
			)
			.await?;
		self
			.finish_turn(turn_id, TurnStatus::Failed, error, reason)
			.await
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
			let wrap_up_enabled = self
				.config
				.live_config
				.read()
				.map(|live| live.execution_wrap_up_enabled)
				.unwrap_or(true);
			if wrap_up_enabled
				&& !state.wrap_up_used
				&& !crate::app_host::is_subagent_session_id(&self.session_id)
			{
				state.wrap_up_used = true;
				state.wrap_up_active = true;
			} else {
				return Ok(Some(
					self
						.finish_failed_pending(turn_id, model, state, None, Some("max_steps".to_string()))
						.await,
				));
			}
		} else {
			state.steps += 1;
			state.wrap_up_active = false;
		}
		tracing::debug!(
			ev = "turn.step",
			turn_id = %turn_id,
			model = %model,
			step = state.steps,
			max_steps = state.max_steps,
		);
		// Steer boundary (OMP TS `agent-loop.ts:1040-1044,1449-1458`):
		// fold queued steers in before this model call, after the
		// previous tool batch. Cancel/max-steps above leave the queue
		// intact for the follow-up drain at the actor loop top.
		self
			.absorb_steers(turn_id, shared_records, cancel, state)
			.await?;
		if is_cancelled(cancel) {
			return Ok(Some(self.finish_cancelled(turn_id, model, state).await));
		}
		// Compaction boundary: previous step's tool batch is done and
		// the last assistant usage may have crossed the threshold —
		// never mid-tool-execution. Cheap no-op below threshold.
		self
			.maybe_compact_history(model, turn_id, cancel, system_tokens)
			.await;
		if is_cancelled(cancel) {
			return Ok(Some(self.finish_cancelled(turn_id, model, state).await));
		}
		// Ephemeral subagent step-budget reminder, staged for the request
		// build: at or past the resolved soft cap a wrap-up reminder goes
		// into the tail of the copied model request only (never journal,
		// steer queue, `system_messages`, or the tool roster). Sessions
		// without a resolved soft cap keep the legacy window two steps
		// before the hard cap.
		state.subagent_reminder = if crate::app_host::is_subagent_session_id(&self.session_id) {
			let step = state.steps;
			let max_steps = state.max_steps;
			let threshold = state.soft_cap.unwrap_or_else(|| {
				max_steps
					.saturating_sub(SUBAGENT_REMINDER_LEAD_STEPS)
					.max(1)
			});
			if step > threshold {
				let remaining = max_steps.saturating_sub(step);
				Some(format!(
					"<system-reminder>Subagent step budget: step {step} reached the soft limit \
					 {threshold}; wrap up and return findings now. Hard stop at step {max_steps} \
					 ({remaining} step(s) left).</system-reminder>"
				))
			} else {
				None
			}
		} else {
			None
		};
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
	) -> ModelRequest {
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
		let mut messages = Arc::clone(&self.history_messages);
		if self.cross_turn_warning_pending {
			// Donor cross-turn surface: warn once on the first
			// request after the streak trips, never block the call.
			// Attach to the last Tool (fallback User) message on a
			// copy so the system prefix and `messages[0]` stay stable
			// for the provider KV cache.
			self.cross_turn_warning_pending = false;
			let messages = Arc::make_mut(&mut messages);
			let target = messages
				.iter()
				.rposition(|message| message.role == MessageRole::Tool)
				.or_else(|| {
					messages
						.iter()
						.rposition(|message| message.role == MessageRole::User)
				});
			if let Some(index) = target {
				let message = &mut messages[index];
				if !message.text.contains(TOOL_LOOP_REDIRECT) {
					if !message.text.is_empty() {
						message.text.push('\n');
					}
					message.text.push_str(TOOL_LOOP_REDIRECT);
				}
			}
		}
		// Derive the first-user override from the request snapshot so a
		// redirect attached to that slot is not dropped on the wire.
		let first_user_override =
			prepended_first_user(&messages, &self.workspace_name, self.session_created_at);
		// Latched roster: rebuilt only when the model changes, so
		// steps share one `Arc` instead of re-serializing schemas.
		let edit_mode = self.effective_edit_mode(model);
		let (tools, fingerprint) = match &self.roster_latch {
			Some(latch)
				if latch.model == model
					&& latch.edit_mode == edit_mode
					&& latch.tools_disabled == self.latched.tools_disabled =>
			{
				(Arc::clone(&latch.tools), latch.fingerprint)
			},
			_ => {
				let definitions =
					roster_definitions_filtered(&self.registry, edit_mode, &self.latched.tools_disabled);
				let tools: Arc<[ToolDefinition]> = Arc::from(definitions);
				let fingerprint = roster_fingerprint(&tools);
				let tools_tokens = estimate_tools_tokens(&tools);
				self.roster_latch = Some(RosterLatch {
					model: model.to_string(),
					edit_mode,
					base_edit_mode: self.latched.edit_mode,
					tools_disabled: self.latched.tools_disabled.clone(),
					tools: Arc::clone(&tools),
					fingerprint,
					tools_tokens,
				});
				(tools, fingerprint)
			},
		};
		ModelRequest {
			model: model.to_string(),
			system_messages,
			messages,
			first_user_override,
			tools,
			roster_fingerprint: fingerprint,
			thinking_level: thinking_level.map(str::to_string),
			max_output_tokens,
		}
	}

	/// Consumes one step's stream with the retry policy: transient
	/// errors retry with exponential backoff (`Retry-After` floor),
	/// vetoed only after substantive output (non-whitespace text or
	/// tool-argument deltas); thinking-only cutoffs retry at most once
	/// and whitespace-only text never vetoes. `Retry-After` above
	/// `execution.retry_sleep_cap_secs` fails fast without sleeping.
	/// Retry keys are re-read from the live config per attempt. Billed
	/// usage from failed attempts folds into `state`; uncommitted
	/// reasoning from a retried attempt is discarded. Cancelled and
	/// terminal outcomes return for the caller to journal and finish.
	pub(crate) async fn consume_attempt(
		model: Arc<dyn ModelGateway>,
		sink: Arc<dyn EventSink>,
		hooks: Arc<HookPipeline>,
		registry: Arc<ToolRegistry>,
		session_id: &str,
		live_config: Arc<std::sync::RwLock<crate::config::AppConfig>>,
		turn_id: &str,
		cancel: &CancelSignal,
		request: &ModelRequest,
		state: &mut TurnState,
	) -> AttemptOutcome {
		// No `&self`: the actor future must stay `Send`, and
		// SessionActor is not Sync (writer is Send-only), so nothing
		// actor-borrowed may live across the stream await. The
		// request shares the actor's `Arc` history snapshot
		// instead, so it is `Send` outright.
		let collector = DeltaCollector::new(
			sink.clone(),
			hooks,
			Arc::from(session_id),
			Arc::from(turn_id),
			registry,
		);
		let on_delta = collector.callback();
		let loop_request = Self::request_with_loop_warnings(request, state);
		let base_request = loop_request.as_ref().unwrap_or(request);
		let mut cycle_guidance: Option<String> = None;
		let mut attempt = 0u32;
		let mut thinking_only_retries = 0u32;
		let mut attempt_started_at = Instant::now();
		loop {
			// Live retry keys are re-read per attempt so a config reload
			// reaches the next retry without reopening the session.
			let (stream_retries, retry_sleep_cap, retry_on_thinking_only) = {
				let live = live_config
					.read()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				(
					live.execution_stream_retries,
					Duration::from_secs(live.execution_retry_sleep_cap_secs),
					live.execution_retry_on_thinking_only,
				)
			};
			collector.set_step_index(state.begin_request());
			attempt_started_at = collector.begin_attempt();
			// Per-attempt child cancel: the gateway sees this signal,
			// a forwarder mirrors the outer cancel into it, and a
			// TTSR match in the delta callback sets it directly so
			// the provider stream aborts mid-flight.
			let child_receiver = collector.child_receiver();
			let child_sender = collector.child_sender();
			let mut outer_cancel = cancel.clone();
			let forwarder = tokio::spawn(async move {
				wait_cancelled(&mut outer_cancel).await;
				let _ = child_sender.send(true);
			});
			let stream_request = match &cycle_guidance {
				Some(guidance) => {
					let mut patched = base_request.clone();
					Arc::make_mut(&mut patched.messages).push(Message::user(guidance.clone()));
					patched
				},
				None => base_request.clone(),
			};
			// A cancel that landed after the previous attempt's
			// check (retry continues land here) must not record or
			// send another request; pending usage/reasoning from
			// the aborted attempt is already folded.
			if is_cancelled(cancel) {
				return AttemptOutcome::Cancelled;
			}
			let stream_result = model
				.stream(stream_request, child_receiver, on_delta.clone())
				.await;
			forwarder.abort();
			match stream_result {
				Ok(response) => {
					let matches = collector.check_response(&response);
					if !matches.is_empty() {
						if let Some(usage) = &response.usage {
							add_pending_attempt_usage(&mut state.pending_usage, usage);
						}
						let reasoning = if response.reasoning.trim().is_empty() {
							collector.reasoning_snapshot()
						} else {
							response.reasoning.clone()
						};
						if !reasoning.trim().is_empty() {
							state.pending_reasoning = reasoning;
						}
						return AttemptOutcome::Ttsr { matches };
					}
					// User cancel keeps first priority over exact-cycle
					// recovery; fold billed evidence before returning.
					if is_cancelled(cancel) {
						if let Some(usage) = &response.usage {
							add_pending_attempt_usage(&mut state.pending_usage, usage);
						}
						let reasoning = if response.reasoning.trim().is_empty() {
							collector.reasoning_snapshot()
						} else {
							response.reasoning.clone()
						};
						if !reasoning.trim().is_empty() {
							state.pending_reasoning = reasoning;
						}
						return AttemptOutcome::Cancelled;
					}
					// Capped exact-cycle injection-retry: only after TTSR
					// and cancel had their chance. Once the per-turn cap
					// is spent the response is accepted as-is.
					// Once the attempt emitted substantive output,
					// replaying it as a loop injection would duplicate
					// visible text — accept the response as-is.
					if !collector.emitted()
						&& let Some(signal) = collector.exact_cycle_signal()
					{
						if state.exact_cycle_injections < MAX_EXACT_CYCLE_INJECTIONS {
							state.exact_cycle_injections += 1;
							let injection = state.exact_cycle_injections;
							tracing::warn!(
								ev = "loop.exact_cycle",
								turn_id = %turn_id,
								repetitions = signal.repetitions,
								fingerprint = signal.fingerprint,
								injection = injection,
								max_injections = MAX_EXACT_CYCLE_INJECTIONS,
							);
							if let Some(usage) = &response.usage {
								add_pending_attempt_usage(&mut state.pending_usage, usage);
							}
							let reasoning = if response.reasoning.trim().is_empty() {
								collector.reasoning_snapshot()
							} else {
								response.reasoning.clone()
							};
							if !reasoning.trim().is_empty() {
								state.pending_reasoning = reasoning;
							}
							cycle_guidance =
								Some(exact_cycle_guidance(injection, MAX_EXACT_CYCLE_INJECTIONS));
							continue;
						}
						tracing::warn!(
							ev = "loop.exact_cycle_capped",
							turn_id = %turn_id,
							repetitions = signal.repetitions,
							fingerprint = signal.fingerprint,
							injections = state.exact_cycle_injections,
						);
					}
					return AttemptOutcome::Response(ResponseReceipt {
						response,
						attempt_reasoning: collector.reasoning_snapshot(),
						attempt_text: collector.text_snapshot(),
						saw_block: collector.saw_block(),
						first_delta_at: collector.first_delta(),
						decode_ms: collector.decode_ms(),
						attempt_started_at,
					});
				},
				Err(error) => {
					// Billed usage/reasoning from this failed attempt
					// (attached to the error by the gateway) joins the
					// pending fold so retry/terminal paths count it.
					if let Some(usage) = Self::usage_from_error_details(&error) {
						add_pending_attempt_usage(&mut state.pending_usage, &usage);
					}
					{
						let reasoning = collector.reasoning_snapshot();
						if !reasoning.trim().is_empty() {
							state.pending_reasoning = reasoning;
						}
					}
					// TTSR outranks Cancelled/Terminal: a match aborted
					// the child stream (its error reads Cancelled) but
					// the step retries with the injection instead of
					// finishing. Usage/reasoning folded above survive,
					// and an emitted delta never vetoes this path.
					let matches = collector.matches_snapshot();
					if !matches.is_empty() {
						return AttemptOutcome::Ttsr { matches };
					}
					if is_cancelled(cancel) {
						return AttemptOutcome::Cancelled;
					}
					// Our own exact-cycle abort surfaces uniformly as
					// Cancelled from the gateway: gate on that code so
					// a real provider error racing the abort keeps its
					// identity (retryable/terminal classification below)
					// instead of becoming guidance retries.
					if error.code == ErrorCode::Cancelled
						&& !is_cancelled(cancel)
						&& let Some(signal) = collector.exact_cycle_signal()
					{
						let emitted = collector.emitted();
						if !emitted && state.exact_cycle_injections < MAX_EXACT_CYCLE_INJECTIONS {
							state.exact_cycle_injections += 1;
							let injection = state.exact_cycle_injections;
							tracing::warn!(
								ev = "loop.exact_cycle",
								turn_id = %turn_id,
								repetitions = signal.repetitions,
								fingerprint = signal.fingerprint,
								injection = injection,
								max_injections = MAX_EXACT_CYCLE_INJECTIONS,
							);
							// Retry: the aborted attempt's reasoning is
							// uncommitted and must not leak forward.
							state.pending_reasoning.clear();
							cycle_guidance =
								Some(exact_cycle_guidance(injection, MAX_EXACT_CYCLE_INJECTIONS));
							continue;
						}
						tracing::warn!(
							ev = "loop.exact_cycle_capped",
							turn_id = %turn_id,
							repetitions = signal.repetitions,
							fingerprint = signal.fingerprint,
							injections = state.exact_cycle_injections,
							emitted = emitted,
						);
						// Our own exact-cycle abort: once output was
						// already emitted or the injection cap is spent,
						// this is a terminal protocol failure, never a
						// user cancellation (the Ok branch accepts the
						// capped response instead).
						return AttemptOutcome::Terminal {
							error: ApiError::new(
								ErrorCode::Protocol,
								"exact cycle persisted after capped retries",
							),
							emitted,
						};
					}
					if error.code == ErrorCode::Cancelled {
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
					// `Retry-After` above the configured cap: the
					// provider is asking us to wait longer than the
					// turn may be parked; fail fast instead of sleeping.
					let retry_after_over_cap = retry_after > retry_sleep_cap;
					let emitted = collector.emitted();
					let thinking_only = collector.thinking_only();
					let thinking_only_blocked = thinking_only
						&& (!retry_on_thinking_only
							|| thinking_only_retries >= MAX_THINKING_ONLY_RETRIES);
					if emitted
						|| !retryable
						|| attempt >= stream_retries
						|| retry_after_over_cap
						|| thinking_only_blocked
					{
						// Billed usage from earlier empty attempts and
						// this failed attempt belongs in the journal.
						tracing::warn!(
							ev = "model.terminal_error",
							turn_id = %turn_id,
							attempt = attempt,
							error_code = ?error.code,
							emitted = emitted,
							retryable = retryable,
							retry_after_over_cap = retry_after_over_cap,
							thinking_only = thinking_only,
							thinking_only_blocked = thinking_only_blocked,
						);
						return AttemptOutcome::Terminal { error, emitted };
					}
					attempt += 1;
					if thinking_only {
						thinking_only_retries = thinking_only_retries.saturating_add(1);
					}
					collector.note_retry(attempt);
					// The failed attempt is not committed: its uncommitted
					// reasoning must not leak into the next attempt/journal
					// (billed usage stays folded above; begin_attempt also
					// clears the collector's per-attempt reasoning/decode).
					state.pending_reasoning.clear();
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
					let backoff = retry_sleep(attempt, retry_after, jitter_ms, retry_sleep_cap);
					let delay_ms = u64::try_from(backoff.as_millis()).unwrap_or(u64::MAX);
					tracing::warn!(
						ev = "model.retry",
						turn_id = %turn_id,
						attempt = attempt,
						backoff_ms = delay_ms,
						error_code = ?error.code,
						stream_retries = stream_retries,
						thinking_only = thinking_only,
					);
					// Surface the wait so the UI can show a cancellable
					// retry status; the select below aborts on cancel.
					sink.emit(AgentEvent::RetryWait {
						session_id: session_id.to_string(),
						turn_id: turn_id.to_string(),
						attempt,
						delay_ms,
						reason: error.code.as_str().to_string(),
					});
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

	/// Appends the donor loop guidance as a warning line to each pending
	/// repeated call's tool result message in the request about to be
	/// streamed, and appends the staged ephemeral subagent reminder as a
	/// tail user message. Conservative: the journal and the call itself
	/// are never touched; only the model's next view of that request
	/// gains them. Returns `None` (no clone) when neither is pending.
	fn request_with_loop_warnings(
		request: &ModelRequest,
		state: &mut TurnState,
	) -> Option<ModelRequest> {
		let reminder = state.subagent_reminder.take();
		if state.pending_loop_warnings.is_empty() && reminder.is_none() {
			return None;
		}
		let mut patched = request.clone();
		let messages = Arc::make_mut(&mut patched.messages);
		state.pending_loop_warnings.retain(|warning| {
			let Some(message) = messages.iter_mut().rev().find(|message| {
				message.role == MessageRole::Tool
					&& message.tool_call_id.as_deref() == Some(warning.call_id.as_str())
			}) else {
				return true;
			};
			if !message.text.contains(TOOL_LOOP_REDIRECT) {
				if !message.text.is_empty() {
					message.text.push('\n');
				}
				message.text.push_str(TOOL_LOOP_REDIRECT);
			}
			false
		});
		if let Some(reminder) = reminder {
			messages.push(Message::user(reminder));
		}
		Some(patched)
	}

	/// Observes one response's tool calls through the donor guard: the
	/// unit is the tool name, serialized arguments and mutation epoch,
	/// so consecutive identical calls trip at the donor threshold and
	/// the tripping call's result gets the warning line on the next
	/// request. A changed epoch resets the guard.
	fn note_tool_call_repetitions(
		tool_calls: &[ToolCall],
		state: &mut TurnState,
		mutation_epoch: u32,
		assistant_seq: u64,
	) {
		if state.loop_guard_epoch != Some(mutation_epoch) {
			state.loop_guard.reset();
			state.loop_guard_epoch = Some(mutation_epoch);
		}
		for (call_index, call) in tool_calls.iter().enumerate() {
			let unit = format!("{}\u{0}{}\u{0}{mutation_epoch}", call.name, call.arguments);
			if let Some(signal) = state.loop_guard.observe(&unit) {
				tracing::warn!(
					ev = "loop.tool_repetition",
					tool = %call.name,
					call_id = %call.id,
					repetitions = signal.repetitions,
					fingerprint = signal.fingerprint,
				);
				state.pending_loop_warnings.push_back(PendingLoopWarning {
					seq_index: assistant_seq,
					call_index,
					call_id: call.id.clone(),
				});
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
			attempt_text,
			saw_block,
			first_delta_at,
			decode_ms,
			attempt_started_at,
		} = receipt;
		if is_cancelled(cancel) {
			if let Some(usage) = &response.usage {
				add_pending_attempt_usage(&mut state.pending_usage, usage);
			}
			if state.pending_reasoning.trim().is_empty() {
				state.pending_reasoning = if !response.reasoning.trim().is_empty() {
					response.reasoning.clone()
				} else {
					attempt_reasoning.clone()
				};
			}
			return Ok(AssistantOutcome::Finished(self.finish_cancelled(turn_id, model, state).await));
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
		// Native provider generation timing wins; the stall-filtered
		// decode-span fallback only fills an absent value.
		if usage.generation_ms.is_none() {
			usage.generation_ms = decode_ms;
		}

		let mut assistant_data = AssistantMessageData {
			text:       response.text,
			tool_calls: response.tool_calls,
			reasoning:  if response.reasoning.trim().is_empty() {
				attempt_reasoning
			} else {
				response.reasoning
			},
			usage:      response.usage,
			model:      Some(model.to_string()),
			synthetic:  false,
			step_index: state.step_index,
		};
		if state.wrap_up_active {
			// Tools were disabled for this final step; ignore any stray
			// tool calls so the turn ends with the model's summary text.
			assistant_data.tool_calls.clear();
		}
		// Actionable = visible text or tool calls (OMP TS
		// `turn-recovery.ts:666-674`): reasoning alone is an empty
		// stop (no signature-backed thinking exists on this wire),
		// retried a few times, then terminal — never a silent
		// successful completion (`turn-recovery.ts:675-750`).
		if assistant_data.text.trim().is_empty() && assistant_data.tool_calls.is_empty() {
			let kind = classify_empty_completion(
				&assistant_data.text,
				&attempt_text,
				&assistant_data.reasoning,
				saw_block,
			);
			if let Some(usage) = &assistant_data.usage {
				add_pending_attempt_usage(&mut state.pending_usage, usage);
			}
			if !assistant_data.reasoning.trim().is_empty() {
				state.pending_reasoning = assistant_data.reasoning.clone();
			}
			state.empty_stops += 1;
			if state.empty_stops < 3 {
				tracing::warn!(
					ev = "turn.empty_stop",
					turn_id = %turn_id,
					empty_stops = state.empty_stops,
					kind = kind.as_str(),
					reason_tag = kind.reason_tag(),
				);
				return Ok(AssistantOutcome::Continue);
			}
			// Stop boundary: a queued steer forces another model call
			// in this turn (OMP TS `agent-loop.ts:1455-1458,1478-1483`).
			if self
				.absorb_steers(turn_id, shared_records, cancel, state)
				.await?
			{
				return Ok(AssistantOutcome::Continue);
			}
			if is_cancelled(cancel) {
				return Ok(AssistantOutcome::Finished(
					self.finish_cancelled(turn_id, model, state).await,
				));
			}
			let reason = format!("empty_stop/{}", kind.reason_tag());
			tracing::warn!(
				ev = "turn.empty_stop",
				turn_id = %turn_id,
				empty_stops = state.empty_stops,
				kind = kind.as_str(),
				reason_tag = kind.reason_tag(),
				terminal = true,
			);
			let mut error = ApiError::new(
				ErrorCode::Protocol,
				format!(
					"provider returned an empty response (no text or tool calls) 3 times; giving up \
					 ({reason}; kind={})",
					kind.as_str()
				),
			);
			error.details = Some(serde_json::json!({
				"kind": kind.as_str(),
				"empty_completion": kind.reason_tag(),
				"empty_stops": state.empty_stops,
			}));
			return Ok(AssistantOutcome::Finished(
				self
					.finish_failed_pending(turn_id, model, state, Some(error), Some(reason))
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
		let assistant_event = self
			.append_event_with_context(
				EventKind::AssistantMessage {
					turn_id: turn_id.to_string(),
					data:    assistant_data.clone(),
				},
				response_usage,
			)
			.await?;
		if !assistant_data.tool_calls.is_empty() {
			Self::note_tool_call_repetitions(
				&assistant_data.tool_calls,
				state,
				self.mutation_epoch,
				assistant_event.seq,
			);
		}

		if assistant_data.tool_calls.is_empty() {
			// Post-assistant compaction check (last usage just
			// journaled): runs before turn.finished so a crossing
			// compacts this turn, not the next one.
			self
				.maybe_compact_history(model, turn_id, cancel, system_tokens)
				.await;
			// Stop boundary (OMP TS `agent-loop.ts:1455-1458,1478-1483`):
			// steering forces another turn in the same run; without a
			// steer the turn completes. A late steer landing after this
			// check but before turn.finished is drained as a follow-up
			// by the actor loop top.
			if self
				.absorb_steers(turn_id, shared_records, cancel, state)
				.await?
			{
				return Ok(AssistantOutcome::Continue);
			}
			if is_cancelled(cancel) {
				return Ok(AssistantOutcome::Finished(
					self.finish_cancelled(turn_id, model, state).await,
				));
			}
			return Ok(AssistantOutcome::Finished(
				self
					.finish_turn(turn_id, TurnStatus::Completed, None, None)
					.await,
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
		state: &mut TurnState,
	) -> Result<BatchOutcome> {
		self.note_active_model(model);
		if truncated {
			// OMP parity: a length-truncated response may carry partial
			// tool calls — never execute them; journal skipped results
			// with guidance and let the model continue with smaller pieces.
			tracing::warn!(
				ev = "tools.truncated_batch_skipped",
				turn_id = %turn_id,
				count = tool_calls.len(),
			);
			let guidance = "tool call skipped: response truncated (finish_reason=length); do not \
			                re-emit the same large payload — split it into smaller pieces";
			for call in tool_calls {
				self
					.append_step_tool_result(
						turn_id,
						model,
						call,
						&ToolExecution::failed(ApiError::invalid_request(guidance)),
						false,
						state,
						cancel,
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
				self
					.append_step_tool_result(
						turn_id,
						model,
						call,
						&ToolExecution::failed(ApiError::cancelled()),
						false,
						state,
						cancel,
					)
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
				for remaining in &tool_calls[call_index..] {
					self
						.append_step_tool_result(
							turn_id,
							model,
							remaining,
							&ToolExecution::failed(ApiError::invalid_request(STEER_SKIPPED_GUIDANCE)),
							false,
							state,
							cancel,
						)
						.await?;
				}
				break;
			}

			// A maximal run of consecutive shared-concurrency calls
			// (registry `Tool::concurrency`, len > 1) runs through a
			// sequential pre-pass then one concurrent launch. The
			// pre-pass is, per call in original order: L1 mutators ->
			// `ToolStarted` (post-mutation args) -> empty-id check ->
			// `prepare_depth0_call` -> L2 gates -> `Policy::evaluate`.
			// (Sequential `execute_call` gates before prepare; the
			// prepare-before-gate order here is deliberate for the
			// parallel path.) `Allow` calls are validated for the
			// concurrent executor; consecutive `Allow` segments run
			// concurrently in original order, while an `Ask` call is
			// deferred and executed sequentially at its own position
			// between segments. `Deny`, prepare errors, empty ids and
			// gate blocks synthesize their failure here. Every outcome
			// is journaled through `append_tool_result` (L1 after / L0
			// observers) in original `tool_calls` order under the final
			// post-mutation call. A run of one and non-`Shared` calls
			// keep the unchanged sequential path below.
			if is_shared_tool(&self.registry, &call.name) {
				let mut run_end = call_index;
				while run_end < tool_calls.len()
					&& is_shared_tool(&self.registry, &tool_calls[run_end].name)
				{
					run_end += 1;
				}
				if run_end - call_index > 1 {
					tracing::info!(
						ev = "tools.shared_batch",
						sid = %self.session_id,
						turn_id = %turn_id,
						start_index = call_index,
						count = run_end - call_index,
					);
					/// `Done` carries whether the tool actually executed
					/// (false for blocks/denials/prepare failures), so
					/// project `PostToolUse` fires only for real runs.
					enum SlotOutcome {
						Done(ToolExecution, bool),
						Launch(ValidatedCall),
						Approval(ValidatedCall),
					}
					struct Slot {
						final_call: ToolCall,
						outcome:    SlotOutcome,
					}
					let mut slots: Vec<Slot> = Vec::new();
					for (offset, run_call) in tool_calls[call_index..run_end].iter().enumerate() {
						if cancelled || is_cancelled(cancel) {
							cancelled = true;
							slots.push(Slot {
								final_call: run_call.clone(),
								outcome:    SlotOutcome::Done(
									ToolExecution::failed(ApiError::cancelled()),
									false,
								),
							});
							continue;
						}
						if (call_index + offset > 0) && self.has_pending_steer() {
							slots.push(Slot {
								final_call: run_call.clone(),
								outcome:    SlotOutcome::Done(
									ToolExecution::failed(ApiError::invalid_request(STEER_SKIPPED_GUIDANCE)),
									false,
								),
							});
							continue;
						}
						let mut arguments = run_call.arguments.clone();
						if self.hooks.has_tool_hooks() {
							let subjects = crate::policy::call_subjects(&run_call.name, &arguments);
							self.hooks.run_before_mutators(&mut BeforeToolCall {
								session_id: &self.session_id,
								turn_id,
								call_id: &run_call.id,
								tool: &run_call.name,
								arguments: &mut arguments,
								subjects,
							});
						}
						let final_call = ToolCall {
							id:                run_call.id.clone(),
							name:              run_call.name.clone(),
							arguments:         arguments.clone(),
							thought_signature: run_call.thought_signature.clone(),
						};
						self.emit(AgentEvent::ToolStarted {
							session_id:   self.session_id.clone(),
							call_id:      run_call.id.clone(),
							name:         run_call.name.clone(),
							arguments:    arguments.clone(),
							args_summary: summarize_tool_with(&self.registry, &run_call.name, &arguments),
							ts:           Some(now_ms()),
							step_index:   state.step_index,
						});
						if run_call.id.trim().is_empty() {
							slots.push(Slot {
								final_call,
								outcome: SlotOutcome::Done(
									ToolExecution::failed(ApiError::invalid_request("missing tool call id")),
									false,
								),
							});
							continue;
						}
						let prepared = match crate::engine::prepare_depth0_call(
							&self.registry,
							&run_call.name,
							&arguments,
							&self.config,
						) {
							Ok(prepared) => prepared,
							Err(error) => {
								tracing::warn!(
									ev = "tool.prepare_failed",
									sid = %self.session_id,
									turn_id = %turn_id,
									cid = %run_call.id,
									tool = %run_call.name,
									error_code = ?error.code,
								);
								slots.push(Slot {
									final_call,
									outcome: SlotOutcome::Done(ToolExecution::failed(error), false),
								});
								continue;
							},
						};
						if let HookDecision::Block { reason } = self.hooks.run_gates(
							&self.session_id,
							turn_id,
							&run_call.id,
							&run_call.name,
							&arguments,
						) {
							slots.push(Slot {
								final_call,
								outcome: SlotOutcome::Done(
									ToolExecution::failed(ApiError::new(ErrorCode::Denied, reason)),
									false,
								),
							});
							continue;
						}
						{
							let hooks = Arc::clone(&self.hooks);
							if let HookDecision::Block { reason } = hooks
								.project_pre_tool(
									&self.session_id,
									turn_id,
									&run_call.id,
									&run_call.name,
									&arguments,
									cancel,
								)
								.await
							{
								slots.push(Slot {
									final_call,
									outcome: SlotOutcome::Done(
										ToolExecution::failed(ApiError::new(ErrorCode::Denied, reason)),
										false,
									),
								});
								continue;
							}
						}
						if let Some(error) = mcp_prompt_floor_error(prepared.name(), self.policy.mode()) {
							tracing::info!(
								ev = "policy.deny",
								turn_id = %turn_id,
								cid = %run_call.id,
								tool = %prepared.name(),
							);
							slots.push(Slot {
								final_call,
								outcome: SlotOutcome::Done(ToolExecution::failed(error), false),
							});
							continue;
						}
						let subjects = subjects_for_call(
							&prepared,
							&self.staging_store,
							self.workspace.guest_mount(),
						);
						let outcome = match self.policy.evaluate_subjects_parsed_known(
							&subjects,
							prepared.parsed(),
							prepared.arguments(),
							true,
						) {
							// Explicit Allow overrides for `mcp__*` still
							// route through the approval path so
							// roster/Prompt/AllowAlways re-checks run.
							PolicyAction::Allow => {
								if prepared.name().starts_with("mcp__") {
									SlotOutcome::Approval(prepared)
								} else {
									SlotOutcome::Launch(prepared)
								}
							},
							PolicyAction::Deny => {
								tracing::info!(
									ev = "policy.deny",
									turn_id = %turn_id,
									cid = %run_call.id,
									tool = %prepared.name(),
								);
								let message = match self
									.policy
									.denial_hint(prepared.name(), prepared.arguments())
								{
									Some(hint) => format!("tool denied by policy: {hint}"),
									None => "tool denied by policy".to_string(),
								};
								SlotOutcome::Done(
									ToolExecution::failed(ApiError::new(ErrorCode::Denied, message)),
									false,
								)
							},
							PolicyAction::Ask => {
								tracing::info!(
									ev = "policy.ask",
									turn_id = %turn_id,
									cid = %run_call.id,
									tool = %prepared.name(),
								);
								SlotOutcome::Approval(prepared)
							},
						};
						slots.push(Slot { final_call, outcome });
					}
					let mut slot_index = 0;
					while slot_index < slots.len() {
						if (call_index + slot_index) > 0
							&& !(cancelled || is_cancelled(cancel))
							&& self.has_pending_steer()
						{
							for remaining in &mut slots[slot_index..] {
								if !matches!(remaining.outcome, SlotOutcome::Done(..)) {
									remaining.outcome = SlotOutcome::Done(
										ToolExecution::failed(ApiError::invalid_request(
											STEER_SKIPPED_GUIDANCE,
										)),
										false,
									);
								}
							}
							break;
						}
						if matches!(slots[slot_index].outcome, SlotOutcome::Approval(_)) {
							let final_call = slots[slot_index].final_call.clone();
							let replaced = std::mem::replace(
								&mut slots[slot_index].outcome,
								SlotOutcome::Done(ToolExecution::failed(ApiError::cancelled()), false),
							);
							if let SlotOutcome::Approval(prepared) = replaced {
								let (execution, approval_executed) = if cancelled || is_cancelled(cancel) {
									(ToolExecution::failed(ApiError::cancelled()), false)
								} else {
									self
										.execute_after_approval(
											prepared,
											turn_id,
											&final_call,
											cancel,
											&mut cancelled,
										)
										.await
								};
								if execution
									.error
									.as_ref()
									.is_some_and(|error| error.code == ErrorCode::Cancelled)
								{
									cancelled = true;
								}
								slots[slot_index].outcome = SlotOutcome::Done(execution, approval_executed);
							}
							slot_index += 1;
							continue;
						}
						if matches!(slots[slot_index].outcome, SlotOutcome::Launch(_)) {
							let mut launch: Vec<(String, ValidatedCall)> = Vec::new();
							let mut launch_slots: Vec<usize> = Vec::new();
							while slot_index < slots.len()
								&& !matches!(slots[slot_index].outcome, SlotOutcome::Approval(_))
							{
								if matches!(slots[slot_index].outcome, SlotOutcome::Launch(_)) {
									let replaced = std::mem::replace(
										&mut slots[slot_index].outcome,
										SlotOutcome::Done(
											ToolExecution::failed(ApiError::cancelled()),
											false,
										),
									);
									if let SlotOutcome::Launch(prepared) = replaced {
										launch.push((slots[slot_index].final_call.id.clone(), prepared));
										launch_slots.push(slot_index);
									}
								}
								slot_index += 1;
							}
							if !launch.is_empty() {
								let launch_cancelled = cancelled || is_cancelled(cancel);
								let launched = if launch_cancelled {
									launch
										.iter()
										.map(|_| ToolExecution::failed(ApiError::cancelled()))
										.collect::<Vec<_>>()
								} else {
									tracing::debug!(
										ev = "tools.shared_launch",
										turn_id = %turn_id,
										count = launch.len(),
									);
									let (ctx, _buffer) = self.make_tool_context(cancel, None, turn_id);
									let (call_progress, flush_sink) = self.live_call_progress(&launch);
									let window = self.config.live_app_config().execution_read_only_window;
									Self::execute_read_only_run_concurrent_live(
										ctx,
										launch,
										cancel,
										window,
										call_progress,
										flush_sink,
									)
									.await
								};
								for (index, execution) in launch_slots.into_iter().zip(launched) {
									slots[index].outcome = SlotOutcome::Done(execution, !launch_cancelled);
								}
							}
							continue;
						}
						slot_index += 1;
					}
					for slot in &slots {
						let fallback;
						let (execution, slot_executed) = match &slot.outcome {
							SlotOutcome::Done(execution, executed) => (execution, *executed),
							SlotOutcome::Launch(_) | SlotOutcome::Approval(_) => {
								fallback =
									ToolExecution::failed(ApiError::internal("read-only tool task failed"));
								(&fallback, false)
							},
						};
						if execution
							.error
							.as_ref()
							.is_some_and(|error| error.code == ErrorCode::Cancelled)
						{
							cancelled = true;
						}
						self
							.append_step_tool_result(
								turn_id,
								model,
								&slot.final_call,
								execution,
								slot_executed,
								state,
								cancel,
							)
							.await?;
					}
					call_index = run_end;
					continue;
				}
			}

			let executed = self
				.execute_call(turn_id, call, cancel, &mut cancelled)
				.await?;
			// Journal the final (post-mutator) call so after-tool
			// hooks and observers see the arguments that ran.
			let final_call = ToolCall {
				id:                call.id.clone(),
				name:              call.name.clone(),
				arguments:         executed.arguments,
				thought_signature: call.thought_signature.clone(),
			};
			self
				.append_step_tool_result(
					turn_id,
					model,
					&final_call,
					&executed.execution,
					executed.executed,
					state,
					cancel,
				)
				.await?;
			call_index += 1;
		}

		if cancelled || is_cancelled(cancel) {
			return Ok(BatchOutcome::Finished(self.finish_cancelled(turn_id, model, state).await));
		}
		Ok(BatchOutcome::Continue)
	}

	/// Journals one tool result then records the journaled exchange
	/// (`name\0arguments\0result`) for the cross-turn guard.
	async fn append_step_tool_result(
		&mut self,
		turn_id: &str,
		model: &str,
		call: &ToolCall,
		execution: &ToolExecution,
		executed: bool,
		state: &mut TurnState,
		cancel: &CancelSignal,
	) -> Result<()> {
		self
			.append_tool_result(turn_id, call, execution, executed, cancel)
			.await?;
		// Composed tools (`task`) return child model usage. Journal it
		// immediately as an accounting-only synthetic row so turn/session
		// totals include it, parent ContextUsage never inflates from it,
		// and batch cancel/max_steps cannot drop it. The row carries the
		// parent turn model, never the child's, so `TurnSummary.model`
		// stays the parent's. Other tools keep the pending fold onto the
		// next assistant row.
		if let Some(usage) = &execution.usage {
			if call.name == "task" {
				self.append_synthetic_usage(turn_id, model, usage).await?;
			} else {
				add_pending_attempt_usage(&mut state.pending_usage, usage);
			}
		}
		let result_text = self
			.history
			.last()
			.map(|entry| entry.message.text.clone())
			.unwrap_or_default();
		state.record_step_exchange(call, &result_text);
		Ok(())
	}

	/// Cross-turn loop observation for one completed step (donor
	/// `SurfaceCommitted`): the call itself is never blocked; a trip
	/// surfaces the redirect warning once on the next request. The
	/// lazy `write_tree` snapshot runs only for a repeat candidate
	/// after an `Exec` tool result.
	pub(crate) async fn observe_cross_turn_step(
		&mut self,
		state: &mut TurnState,
		textual_progress: bool,
		turn_id: &str,
		cancel: &CancelSignal,
	) {
		let exchanges = state.take_step_exchanges();
		// Empty-stop retries commit nothing: observing them would
		// reset the streak via the guard's empty-exchanges contract.
		if exchanges.is_empty() && !textual_progress {
			return;
		}
		if textual_progress || exchanges.is_empty() {
			let _ = self.cross_turn_guard.observe(
				textual_progress,
				&exchanges,
				self.mutation_epoch,
				None,
				self.exec_since_tree,
			);
			return;
		}
		let exec_since_tree = self.exec_since_tree;
		if is_cancelled(cancel) {
			return;
		}
		let tree_oid = if exec_since_tree && self.cross_turn_guard.is_candidate(&exchanges) {
			self.git.write_tree(&self.session_id).await.ok()
		} else {
			None
		};
		// Cancelled during the snapshot: leave exec_since_tree set so
		// the next non-cancelled step retries, and never observe.
		if is_cancelled(cancel) {
			return;
		}
		if tree_oid.is_some() {
			self.exec_since_tree = false;
		}
		if let Some(signal) = self.cross_turn_guard.observe(
			false,
			&exchanges,
			self.mutation_epoch,
			tree_oid.as_deref(),
			exec_since_tree,
		) {
			tracing::warn!(
				ev = "loop.cross_turn_repetition",
				turn_id = %turn_id,
				repetitions = signal.repetitions,
				fingerprint = signal.fingerprint,
			);
			self.cross_turn_warning_pending = true;
		}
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
		assert_eq!(
			retry_sleep(1, Duration::from_secs(3600), 0, Duration::from_secs(60)),
			Duration::from_secs(60)
		);
		assert_eq!(
			retry_sleep(1, Duration::from_secs(5), 0, Duration::from_secs(60)),
			Duration::from_secs(5)
		);
		assert_eq!(
			retry_sleep(5, Duration::ZERO, 250, Duration::from_secs(60)),
			Duration::from_millis(8250)
		);
		assert_eq!(
			retry_sleep(1, Duration::from_secs(3600), 0, Duration::from_secs(10)),
			Duration::from_secs(10)
		);
	}

	#[test]
	fn refund_restores_wrap_up_eligibility_up_to_hard_cap() {
		let mut state = TurnState::new(3);
		state.steps = 3;
		// Each granted wrap-up step that is refunded (overflow/TTSR)
		// restores eligibility without moving the step count, until
		// the hard cap; past it eligibility stays spent at max_steps.
		for _ in 0..MAX_WRAP_UP_REFUNDS {
			state.wrap_up_used = true;
			state.wrap_up_active = true;
			state.refund_step();
			assert!(!state.wrap_up_used, "refund restores wrap-up eligibility");
			assert!(!state.wrap_up_active);
			assert_eq!(state.steps, 3, "wrap-up never incremented steps");
		}
		state.wrap_up_used = true;
		state.wrap_up_active = true;
		state.refund_step();
		assert!(state.wrap_up_used, "cap exhausted: eligibility stays spent");
		assert!(!state.wrap_up_active);
		assert_eq!(state.steps, 3, "no step is handed back past the cap");
		// A normal (non-wrap-up) refund still returns one step.
		state.refund_step();
		assert_eq!(state.steps, 2);
	}

	#[test]
	fn step_index_increments_per_request_and_turn_summary_sums_usage() {
		use crate::{
			domain::{JournalEvent, TurnStatus},
			session_actor::TurnAccumulator,
		};

		let mut state = TurnState::new(4);
		let mut accounting = TurnAccumulator::new("t-1".to_string(), 1, 1000);
		for (step, input) in [(1u32, 10u64), (2, 20)] {
			let step_index = state.begin_request();
			assert_eq!(step_index, step);
			let event = JournalEvent {
				seq:      u64::from(step) + 1,
				event_id: format!("e-{step}"),
				ts:       1000 + u64::from(step),
				kind:     EventKind::AssistantMessage {
					turn_id: "t-1".to_string(),
					data:    AssistantMessageData {
						text: "answer".to_string(),
						tool_calls: Vec::new(),
						reasoning: String::new(),
						usage: Some(ModelUsage {
							input_tokens: Some(input),
							output_tokens: Some(5),
							..Default::default()
						}),
						model: Some("m-1".to_string()),
						synthetic: false,
						step_index,
					},
				},
			};
			accounting.record_event(&event);
		}
		let summary = accounting.into_summary(TurnStatus::Completed, 3, 2000);
		assert_eq!(summary.turn_id, "t-1");
		assert_eq!(summary.status, "completed");
		assert_eq!(summary.started_at, 1000);
		assert_eq!(summary.finished_at, Some(2000));
		assert_eq!(summary.seq_start, 1);
		assert_eq!(summary.seq_end, Some(3));
		let usage = summary.usage.expect("summed usage");
		assert_eq!(usage.input_tokens, Some(30));
		assert_eq!(usage.output_tokens, Some(10));
	}

	struct VecSink(Arc<Mutex<Vec<AgentEvent>>>);

	impl EventSink for VecSink {
		fn emit(&self, event: AgentEvent) {
			self.0.lock().expect("events").push(event);
		}
	}

	#[test]
	fn exact_cycle_fire_gates_remaining_deltas_until_next_attempt() {
		let events = Arc::new(Mutex::new(Vec::new()));
		let collector = DeltaCollector::new(
			Arc::new(VecSink(Arc::clone(&events))),
			Arc::new(HookPipeline::new()),
			Arc::from("s"),
			Arc::from("t"),
			Arc::new(ToolRegistry::new(vec![])),
		);
		let on_delta = collector.callback();
		let unit: String = ('a'..='z').chain('A'..='S').collect();
		let runaway = unit.repeat(4);
		on_delta(ModelDelta::Text(runaway));
		assert!(collector.exact_cycle_signal().is_some(), "exact cycle fires");
		assert!(!collector.emitted(), "fired delta must not mark the attempt emitted");
		assert!(events.lock().expect("events").is_empty(), "fired delta must not reach the sink");

		on_delta(ModelDelta::Text("tail".to_string()));
		on_delta(ModelDelta::Reasoning("tail".to_string()));
		assert!(
			events.lock().expect("events").is_empty(),
			"deltas after the exact-cycle fire are dropped"
		);

		let _ = collector.begin_attempt();
		assert!(collector.exact_cycle_signal().is_none(), "next attempt resets the signal");
		on_delta(ModelDelta::Text("fresh".to_string()));
		assert_eq!(events.lock().expect("events").len(), 1);
	}

	#[test]
	fn first_delta_at_ignores_empty_deltas() {
		let collector = DeltaCollector::new(
			Arc::new(NullSink),
			Arc::new(HookPipeline::new()),
			Arc::from("s"),
			Arc::from("t"),
			Arc::new(ToolRegistry::new(vec![])),
		);
		let on_delta = collector.callback();
		on_delta(ModelDelta::Text(String::new()));
		on_delta(ModelDelta::Reasoning(String::new()));
		on_delta(ModelDelta::ToolArguments {
			slot:            0,
			id:              None,
			name:            None,
			arguments_delta: String::new(),
		});
		assert!(collector.first_delta().is_none(), "empty deltas must not stamp TTFT");
		on_delta(ModelDelta::Text("hi".to_string()));
		assert!(collector.first_delta().is_some());

		let _ = collector.begin_attempt();
		on_delta(ModelDelta::Reasoning("thinking".to_string()));
		assert!(collector.first_delta().is_some());
		assert!(collector.decode_ms().is_none(), "a single delta has no decode span");
	}

	#[test]
	fn decode_span_burst_and_single_instant_stay_none() {
		let base = Instant::now();
		let mut single = DecodeSpan::default();
		single.observe(base);
		assert_eq!(single.finish(), None, "one content delta cannot measure a span");

		let mut burst = DecodeSpan::default();
		burst.observe(base);
		burst.observe(base);
		burst.observe(base);
		assert_eq!(burst.finish(), None, "same-instant burst adds no span");

		// Two distinct instants under the 100ms floor stay hidden.
		let mut short = DecodeSpan::default();
		short.observe(base);
		short.observe(base + Duration::from_millis(99));
		assert_eq!(short.finish(), None);
		short.observe(base + Duration::from_millis(100));
		assert_eq!(short.finish(), Some(100));
	}

	#[test]
	fn decode_span_caps_long_stalls_at_2500ms_not_250ms() {
		let base = Instant::now();
		let mut span = DecodeSpan::default();
		span.observe(base);
		span.observe(base + Duration::from_millis(10_000));
		assert_eq!(span.finish(), Some(2_500), "stall gap caps at 2500ms");
		span.observe(base + Duration::from_millis(20_000));
		assert_eq!(span.finish(), Some(5_000), "each capped gap still sums");
	}

	#[test]
	fn reasoning_deltas_count_as_decode_instants_and_reset_per_attempt() {
		let collector = DeltaCollector::new(
			Arc::new(NullSink),
			Arc::new(HookPipeline::new()),
			Arc::from("s"),
			Arc::from("t"),
			Arc::new(ToolRegistry::new(vec![])),
		);
		let on_delta = collector.callback();
		on_delta(ModelDelta::Reasoning(String::new()));
		on_delta(ModelDelta::Text(String::new()));
		on_delta(ModelDelta::ToolArguments {
			slot:            0,
			id:              None,
			name:            None,
			arguments_delta: String::new(),
		});
		{
			let span = collector
				.decode
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			assert!(span.last.is_none(), "empty content deltas never anchor the span");
		}
		on_delta(ModelDelta::Reasoning("think".to_string()));
		{
			let span = collector
				.decode
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			assert_eq!(span.distinct_instants, 1, "reasoning delta anchors decode timing");
		}
		std::thread::sleep(Duration::from_millis(110));
		on_delta(ModelDelta::Reasoning("more".to_string()));
		let measured = collector
			.decode_ms()
			.expect("two reasoning deltas yield decode_ms");
		assert!((100..=MAX_DECODE_GAP_MS).contains(&measured), "measured={measured}");

		let _ = collector.begin_attempt();
		assert!(collector.decode_ms().is_none(), "next attempt resets decode state");
	}

	#[test]
	fn loop_warning_attaches_to_the_matching_tool_result_in_the_next_request() {
		let mut state = TurnState::new(4);
		let call = ToolCall {
			id:                "c1".to_string(),
			name:              "bash".to_string(),
			arguments:         serde_json::json!({"command": "ls"}),
			thought_signature: None,
		};
		for call_index in 0..4 {
			SessionActor::note_tool_call_repetitions(std::slice::from_ref(&call), &mut state, 3, 7);
			if call_index < 3 {
				assert!(state.pending_loop_warnings.is_empty(), "call {call_index} must not trip");
			}
		}
		assert_eq!(state.pending_loop_warnings.len(), 1);
		let request = ModelRequest {
			model:               "m".to_string(),
			system_messages:     vec![Message::system("ctx")],
			messages:            Arc::new(vec![
				Message::user("ask"),
				Message::tool("c1".to_string(), "ok".to_string()),
			]),
			first_user_override: None,
			tools:               Arc::from(Vec::<crate::domain::ToolDefinition>::new()),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		};
		let original_first = request.messages[0].text.clone();
		let original_system = request.system_messages[0].text.clone();
		let patched = SessionActor::request_with_loop_warnings(&request, &mut state)
			.expect("pending warning patches the request");
		assert!(patched.messages[1].text.contains("tool_loop_detected"));
		assert_eq!(patched.messages[0].text, original_first, "messages[0] must stay byte-stable");
		assert_eq!(
			patched.system_messages[0].text, original_system,
			"pending warning must not touch system_messages"
		);
		assert_eq!(patched.system_messages.len(), request.system_messages.len());
		assert!(
			!request.messages[1].text.contains("tool_loop_detected"),
			"the shared history snapshot must stay untouched"
		);
		assert!(state.pending_loop_warnings.is_empty());
	}

	#[test]
	fn thinking_and_whitespace_deltas_do_not_mark_attempt_emitted() {
		let collector = DeltaCollector::new(
			Arc::new(NullSink),
			Arc::new(HookPipeline::new()),
			Arc::from("s"),
			Arc::from("t"),
			Arc::new(ToolRegistry::new(vec![])),
		);
		let on_delta = collector.callback();
		on_delta(ModelDelta::Reasoning("plan".to_string()));
		assert!(!collector.emitted(), "reasoning delta is not substantive");
		assert!(collector.thinking_only(), "reasoning without text/tools is thinking-only");
		on_delta(ModelDelta::Text(" \n\t".to_string()));
		assert!(!collector.emitted(), "whitespace-only text is not substantive");
		assert!(collector.thinking_only(), "thinking plus whitespace stays thinking-only");
		on_delta(ModelDelta::Text("answer".to_string()));
		assert!(collector.emitted(), "non-whitespace text is substantive");
		assert!(!collector.thinking_only(), "visible text ends thinking-only");

		let _ = collector.begin_attempt();
		assert!(collector.reasoning_snapshot().is_empty(), "reasoning reset");
		assert!(collector.text_snapshot().is_empty(), "text reset");
		assert!(!collector.emitted(), "emitted flag reset");
		assert!(!collector.thinking_only(), "thinking-only reset");
		{
			let mut decode = collector
				.decode
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			let base = Instant::now();
			decode.observe(base);
			decode.observe(base + Duration::from_millis(250));
		}
		assert_eq!(collector.decode_ms(), Some(250), "two instants measure a span");
		let _ = collector.begin_attempt();
		assert!(collector.decode_ms().is_none(), "begin_attempt clears decode_ms");

		let tool = DeltaCollector::new(
			Arc::new(NullSink),
			Arc::new(HookPipeline::new()),
			Arc::from("s"),
			Arc::from("t"),
			Arc::new(ToolRegistry::new(vec![])),
		);
		let on_delta = tool.callback();
		on_delta(ModelDelta::ToolArguments {
			slot:            0,
			id:              Some("c1".to_string()),
			name:            None,
			arguments_delta: String::new(),
		});
		assert!(tool.emitted(), "tool-argument identity delta is substantive");
	}
}
