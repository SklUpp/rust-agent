use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::{
	compaction::{CompactionOptions, CompactionOutcome, CompactionReport, Compactor},
	delivery::BackgroundResultSink,
	durable::{
		DURABILITY_ADMISSION_FAILURE_CODE, DURABILITY_FAILURE_CODE, DURABILITY_UNKNOWN_OUTCOME_CODE,
		DurableError,
	},
	mailbox::{Mailbox, format_incoming},
	provider::{ModelProvider, ProviderError, StreamAssembler, ToolChoice},
	tokenizer::Tokenizer,
	state::{
		AgentConfig, AgentContext, AgentShell, AgentState, ContentPart, Exhaustion, Message, Role,
		SoftToolRequirement, StopReason, TokenUsage, ToolApprover, ToolCall, ToolPolicy, ToolResult,
		TurnResult, TurnStatus,
	},
	tools::{registry::ToolRegistry, scheduler::ToolScheduler},
};

/// Messages that must survive compaction even when over budget.
const MIN_RECENT_MESSAGES: usize = 4;
/// `AgentConfig.max_turns == UNLIMITED_TURNS` disables the turn ceiling.
pub const UNLIMITED_TURNS: usize = 0;

/// How many queued steering injections to release at one turn boundary.
///
/// `All` drains every pending injection (historical Wave-1 default).
/// `OneAtATime` releases exactly one `InjectMessage` per boundary and keeps the
/// rest buffered in FIFO order for later boundaries (OMP `one-at-a-time`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SteeringMode {
	/// Release every pending steering injection at the boundary.
	#[default]
	All,
	/// Release one steering injection per boundary; preserve FIFO order.
	OneAtATime,
}


/// Terminal status for an assistant message.
///
/// An explicit provider reason wins over the tool-call heuristic so truncation
/// (`length`), refusal/error text and abort survive instead of becoming `stop`.
fn assistant_status(message: &Message, tool_use: bool) -> TurnStatus {
	match message.stop_reason {
		Some(StopReason::Length) => TurnStatus::Length,
		Some(StopReason::Error) => TurnStatus::Error(
			message
				.error_message
				.clone()
				.unwrap_or_else(|| "provider error".to_string()),
		),
		Some(StopReason::Aborted) => TurnStatus::Aborted,
		Some(StopReason::ToolUse) => TurnStatus::ToolUse,
		Some(StopReason::Stop) | None => {
			if tool_use {
				TurnStatus::ToolUse
			} else {
				TurnStatus::EndTurn
			}
		},
	}
}

/// Tool result recorded for calls that were cancelled before producing output.
///
/// OpenAI history requires every `tool_call` to be answered, so an interrupted
/// batch is closed with this marker instead of leaving orphan calls behind.
pub const INTERRUPTED_TOOL_RESULT: &str = "[Tool execution interrupted by user]";

/// Validate `details.images` into content parts for one tool result.
///
/// Single source of truth for the policy: the provider request, the live
/// `tool_execution_end` frame and the RPC child turn's `toolResults` all go
/// through it. `Err` names why a payload was rejected, so callers decide the
/// fallout: the loop fails the result closed, wire-only views drop the images.
pub fn tool_image_parts_of(result: &ToolResult) -> Result<Vec<ContentPart>, String> {
	image_parts_from_details(result.details.as_ref())
}

/// Durability detail marker carried by a tool result, if any.
fn durability_code(result: &ToolResult) -> Option<&str> {
	result
		.details
		.as_ref()
		.and_then(|details| details.get("code"))
		.and_then(serde_json::Value::as_str)
}

/// Validate a `details.images` payload into content parts.
///
/// Single source of truth for the policy shared by the live provider request,
/// the `tool_execution_end` frame, the RPC child turn, and durable replay of
/// rows whose images were archived under `details` rather than content parts.
pub fn image_parts_from_details(
	details: Option<&serde_json::Value>,
) -> Result<Vec<ContentPart>, String> {
	let Some(images) = details
		.and_then(|details| details.get("images"))
		.and_then(serde_json::Value::as_array)
	else {
		return Ok(Vec::new());
	};
	let mut parts = Vec::with_capacity(images.len());
	for image in images {
		let data = image.get("data").and_then(serde_json::Value::as_str);
		let mime = image
			.get("mimeType")
			.or_else(|| image.get("mime_type"))
			.and_then(serde_json::Value::as_str);
		match (data, mime) {
			(Some(data), Some(mime)) => {
				parts.push(ContentPart::image(data, mime)?);
			},
			_ => return Err("image entry needs base64 `data` and `mimeType`".to_string()),
		}
	}
	Ok(parts)
}

/// Per-call image map for the provider request. Invalid payloads fail closed:
/// the tool result becomes an error and the image is not attached, so a bad
/// kernel payload cannot break every later request in the turn.
fn tool_image_parts(
	results: &mut [ToolResult],
) -> std::collections::HashMap<String, Vec<ContentPart>> {
	let mut by_call = std::collections::HashMap::new();
	for result in results {
		match tool_image_parts_of(result) {
			Ok(parts) if !parts.is_empty() => {
				by_call.insert(result.tool_call_id.clone(), parts);
			},
			Ok(_) => {},
			Err(error) => {
				result.is_error = true;
				result.content = format!("{}\n\n[image payload rejected: {error}]", result.content);
			},
		}
	}
	by_call
}

/// Metadata the loop hands the turn-end consumer with each ack request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnAckRequest {
	/// Message count before the finished assistant message was appended.
	pub turn_start: usize,
	/// Message count after the finished turn (assistant + tool results) was appended.
	pub message_count: usize,
}

/// In-memory branch cut for sessions without persistence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InMemoryRewind {
	/// Live-loop messages to keep (checkpoint position, inclusive). Only the
	/// loop applies this count; the session mirror may be uncompacted.
	pub keep: usize,
	/// Provider tool-call id of the checkpoint result. Session mirrors locate
	/// the cut by this id so compaction/steering cannot shift it.
	pub checkpoint_tool_call_id: Option<String>,
	/// Rendered `branch_summary` context (user role).
	pub summary: String,
	/// Rendered retained rewind report (developer/system role).
	pub report: String,
}

/// Conversation rewrite requested by the turn-end consumer.
#[derive(Debug, Clone, PartialEq)]
pub enum TurnRewrite {
	/// Replace the whole live conversation (persisted branch rebuild).
	Replace(Vec<Message>),
	/// Truncate at `keep` and append the summary/report (no-session mode).
	InMemory(InMemoryRewind),
}

/// Result of the async turn-end handshake. `Default` means unchanged.
///
/// Besides journaling/rewind, the session owner may steer the dialog at this
/// boundary: replace the provider for the rest of the dialog, inject hidden
/// guidance with a stable identity, or scrub guidance it consumed. The loop
/// keeps the replacement in a dialog-local variable; `AgentLoop::provider`
/// is never mutated, so concurrent turns cannot observe each other's switch.
#[derive(Clone)]
pub struct TurnAckDecision {
	pub rewrite: Option<TurnRewrite>,
	/// Run another provider request instead of ending the dialog.
	pub continue_turn: bool,
	/// Warning to append for the continuation turn.
	pub warning: Option<String>,
	/// Hidden guidance appended after the journaled batch and before the next
	/// provider request, in this order.
	pub guidance: Vec<Message>,
	/// Remove live guidance carrying this identity (consumed steering).
	pub scrub_custom_type: Option<String>,
	/// Provider for the remaining requests of this dialog.
	pub provider: Option<Arc<dyn ModelProvider>>,
	/// Context budget of the replacement model, when it differs from the one
	/// the run started with.
	pub context_limit: Option<usize>,
	/// Replace the live tool selection before the next provider request.
	/// Hiding is deliberately a delta: mounted MCP/host tools that were never
	/// in the config allowlist must not be filtered by an exhaustive snapshot.
	pub tool_selection: Option<TurnToolSelection>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnToolSelection {
	/// Internal tool names to remove from schemas and execution.
	Hide(Vec<String>),
}

impl Default for TurnAckDecision {
	fn default() -> Self {
		Self {
			rewrite: None,
			continue_turn: false,
			warning: None,
			guidance: Vec::new(),
			scrub_custom_type: None,
			provider: None,
			context_limit: None,
			tool_selection: None,
		}
	}
}

impl std::fmt::Debug for TurnAckDecision {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("TurnAckDecision")
			.field("rewrite", &self.rewrite)
			.field("continue_turn", &self.continue_turn)
			.field("warning", &self.warning)
			.field("guidance", &self.guidance)
			.field("scrub_custom_type", &self.scrub_custom_type)
			.field("provider", &self.provider.as_ref().map(|_| "<provider>"))
			.field("context_limit", &self.context_limit)
			.field("tool_selection", &self.tool_selection)
			.finish()
	}
}

#[derive(Debug)]
struct PendingTurnAck {
	request: TurnAckRequest,
	reply: oneshot::Sender<TurnAckDecision>,
}

/// One-shot per-turn rendezvous between the agent loop and the session owner.
///
/// The loop registers a request before emitting `TurnEnd`, then awaits the
/// decision while still inside its async task; the session consumer (on its own
/// thread) persists the batch and replies before the next provider request.
/// Dropping/never replying unblocks the loop via stream cancellation.
#[derive(Debug, Default)]
pub struct TurnAck {
	pending: Mutex<Option<PendingTurnAck>>,
}

impl TurnAck {
	#[must_use]
	pub fn new() -> Arc<Self> {
		Arc::new(Self::default())
	}

	/// Register the turn about to end and return the decision receiver.
	pub fn begin(&self, request: TurnAckRequest) -> oneshot::Receiver<TurnAckDecision> {
		let (reply, rx) = oneshot::channel();
		*self
			.pending
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = Some(PendingTurnAck { request, reply });
		rx
	}

	/// Take the pending request (consumer side) and its metadata.
	#[must_use]
	pub fn take(&self) -> Option<(TurnAckRequest, oneshot::Sender<TurnAckDecision>)> {
		self
			.pending
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.take()
			.map(|pending| (pending.request, pending.reply))
	}

	/// Reply to the pending turn. Returns `false` when there is none.
	#[must_use]
	pub fn finish(&self, decision: TurnAckDecision) -> bool {
		self
			.take()
			.is_some_and(|(_, reply)| reply.send(decision).is_ok())
	}

	/// Drop a pending reply so the loop stops waiting (cancellation/error path).
	pub fn cancel(&self) {
		drop(
			self
				.pending
				.lock()
				.unwrap_or_else(|poison| poison.into_inner())
				.take(),
		);
	}
}

/// Live event emitted while a dialog runs.
///
/// Only assistant text is streamed: tool calls are delivered finalized, in the
/// `TurnResult` that closes the turn. Consumers accumulate `delta` themselves,
/// so no O(n²) full-text clones travel over the channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentEvent {
	/// Incremental assistant text, exactly as the provider streamed it.
	MessageUpdate { delta: String },
	/// Incremental public provider reasoning (TS `thinking_delta`), separate
	/// from [`Self::MessageUpdate`] so the answer text is never polluted.
	ThinkingUpdate { delta: String },
	/// Provider finalization (assembler.finish()), BEFORE tool batch runs. Once per assistant message.
	MessageEnd { message: Message, status: TurnStatus },
	/// Tool invocation started before batch execution.
	ToolStart { id: String, name: String, arguments: serde_json::Value },
	/// Partial tool output reported while the tool still runs (TS
	/// `tool_execution_update`). Sent by the tool through
	/// [`crate::state::AgentContext::report_progress`] on the same queue as
	/// `ToolStart`/`ToolEnd`, so an update always precedes its own end.
	ToolUpdate { id: String, name: String, args: serde_json::Value, partial: serde_json::Value },
	/// Tool invocation finished with result or error. `images` are the validated
	/// `details.images` parts the provider request will carry, so the host wire
	/// sees exactly what the model sees.
	ToolEnd {
		id: String,
		name: String,
		result: String,
		is_error: bool,
		images: Vec<ContentPart>,
		/// Structured result details (TS `AgentToolResult.details`), replayed on
		/// the wire verbatim and persisted with the tool result.
		details: Option<serde_json::Value>,
	},
	/// After tool results resolved (or immediately when tool_calls empty / on abort). Once per assistant message.
	TurnEnd { message: Message, tool_results: Vec<ToolResult>, status: TurnStatus },
	/// A user message accepted from the steering channel, exactly as it entered
	/// the history. Emitted only after acceptance — never for a queued message
	/// that was not injected — so the host can persist it at that position and
	/// mirror it instead of losing the accepted instruction.
	UserSteer { parts: Vec<ContentPart> },
	/// One finished background result was injected as a user message at this
	/// boundary. Emitted after the message is in history, exactly once per
	/// `id`: the supervisor's consumption mark is the only authority, and the
	/// same id can never arrive through auto-delivery and the hub snapshot path.
	/// `usage` is the child's summed provider report (`None` = unreported), so a
	/// host accounts it once per id instead of re-deriving it from the text.
	/// `result_key` is the durable accounting key (`resultKey` when present,
	/// else `id`); it is absent only for a sink with no supervisor behind it.
	BackgroundResult {
		id: String,
		result_key: Option<String>,
		text: String,
		usage: Option<TokenUsage>,
	},
}

/// Announce one accepted steering message to the host event stream.
async fn announce_user_steer(events: &Option<mpsc::Sender<AgentEvent>>, parts: &[ContentPart]) {
	if let Some(sink) = events {
		let _ = sink
			.send(AgentEvent::UserSteer { parts: parts.to_vec() })
			.await;
	}
}

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
	#[error("Max turns exceeded: {0}")]
	MaxTurnsExceeded(usize),
	#[error("Execution interrupted by steering")]
	Interrupted,
	/// Interruption whose supervisor already named the cause (for example the
	/// `--max-time` deadline). The reason travels with the error so a caller
	/// never has to re-derive it from a second clock.
	#[error("{0}")]
	InterruptedReason(String),
	#[error("Model provider error: {0}")]
	Provider(#[from] ProviderError),
	#[error("Durable session write failed: {0}")]
	Durable(String),
	/// A durable write may have committed although its outcome was never
	/// observed (cancelled await, writer stopped before replying). The run
	/// stops; the write must never be retried automatically.
	#[error("Durable session write outcome unknown: {0}")]
	DurableUnknownOutcome(String),
	#[error("Internal error: {0}")]
	Internal(String),
}

impl AgentError {
	/// True when a durable write may have committed but its outcome is unknown.
	#[must_use]
	pub fn is_durable_unknown_outcome(&self) -> bool {
		matches!(self, Self::DurableUnknownOutcome(_))
	}
}

impl From<DurableError> for AgentError {
	fn from(error: DurableError) -> Self {
		if error.is_unknown_outcome() {
			Self::DurableUnknownOutcome(error.to_string())
		} else {
			Self::Durable(error.to_string())
		}
	}
}

/// Control event to steer or interrupt a running dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteeringEvent {
	Interrupt,
	/// An interrupt whose reason the supervisor already knows (for example the
	/// `--max-time` deadline). The loop records it as the aborted turn's
	/// `errorMessage` instead of the generic user-interrupt label.
	InterruptWithReason(String),
	/// Exact user parts (text and images) injected as one user message, so a
	/// steering image survives instead of being flattened to text. A durable
	/// peer message carries its delivery id so the boundary can consume the
	/// row atomically with the history append.
	InjectMessage {
		parts: Vec<ContentPart>,
		delivery_id: Option<String>,
	},
}

/// One accepted steering injection with its optional durable delivery row.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SteeringInjection {
	parts: Vec<ContentPart>,
	delivery_id: Option<String>,
}

/// Events drained from the steering channel at one point in time.
#[derive(Default)]
struct Steering {
	injections: Vec<SteeringInjection>,
	interrupted: bool,
	/// Supervisor-supplied reason for the interrupt (for example the
	/// `--max-time` deadline). A later interrupt never replaces an earlier
	/// reason, so the first terminal cause wins.
	reason: Option<String>,
}

impl Steering {
	fn absorb(&mut self, event: SteeringEvent) {
		match event {
			SteeringEvent::Interrupt => self.interrupted = true,
			SteeringEvent::InterruptWithReason(reason) => {
				self.interrupted = true;
				if self.reason.is_none() {
					self.reason = Some(reason);
				}
			},
			SteeringEvent::InjectMessage { parts, delivery_id } => {
				self
					.injections
					.push(SteeringInjection { parts, delivery_id });
			},
		}
	}

	/// Drain whatever is already queued, without awaiting new events.
	fn drain(rx: &mut mpsc::Receiver<SteeringEvent>) -> Self {
		let mut steering = Self::default();
		while let Ok(event) = rx.try_recv() {
			steering.absorb(event);
		}
		steering
	}

}

/// Push steering injections onto the shared FIFO (back).
fn enqueue_held(
	held: &Mutex<VecDeque<SteeringInjection>>,
	items: impl IntoIterator<Item = SteeringInjection>,
) {
	let Ok(mut guard) = held.lock() else {
		return;
	};
	guard.extend(items);
}

/// Release from the shared FIFO according to [`SteeringMode`].
///
/// `All` drains every pending injection (FIFO). `OneAtATime` pops exactly one
/// from the front and leaves the rest queued for later boundaries / turn-ends.
fn release_held(
	held: &Mutex<VecDeque<SteeringInjection>>,
	mode: SteeringMode,
) -> Vec<SteeringInjection> {
	let Ok(mut guard) = held.lock() else {
		return Vec::new();
	};
	match mode {
		SteeringMode::All => guard.drain(..).collect(),
		SteeringMode::OneAtATime => guard.pop_front().into_iter().collect(),
	}
}

/// Fold any leftover `pending_injections` into the shared FIFO, then release
/// according to [`SteeringMode`].
///
/// Mid-stream `InjectMessage` events enqueue on `held_steering` and leave
/// `pending_injections` empty; every terminal path MUST call this so
/// `SteeringMode::All` still appends/persists those injections before return.
fn drain_turn_steering(
	held: &Mutex<VecDeque<SteeringInjection>>,
	pending: Vec<SteeringInjection>,
	mode: SteeringMode,
) -> Vec<SteeringInjection> {
	enqueue_held(held, pending);
	release_held(held, mode)
}

/// Outcome of one tool batch.
struct BatchOutcome {
	results: Vec<ToolResult>,
	injections: Vec<SteeringInjection>,
	interrupted: bool,
	/// Supervisor-supplied interrupt reason, so the synthetic results of a
	/// cancelled batch record the real cause instead of the user label.
	interrupt_reason: Option<String>,
}

/// Upstream `MAX_SOFT_TOOL_ESCALATIONS`: abort instead of forcing forever.
const MAX_SOFT_TOOL_ESCALATIONS: u32 = 3;

/// Loop-local soft requirement lifecycle (upstream `SoftToolRequirementState`).
///
/// The host only peeks the queue head; everything that must not leak between
/// prompts or child agents — the reminder sent for a head, the one-request
/// force, and the escalation budget — lives here for exactly one dialog run.
#[derive(Default)]
struct SoftRequirementState {
	head: Option<(u64, u64)>,
	force_next: bool,
	escalations: u32,
}

impl SoftRequirementState {
	/// Adopt the current head. Returns `true` when it changed (or first
	/// appeared), which is exactly when the reminder is injected.
	fn sync(&mut self, requirement: Option<&SoftToolRequirement>) -> bool {
		match requirement {
			Some(requirement) => {
				let head = (requirement.id, requirement.generation);
				if self.head == Some(head) {
					return false;
				}
				self.head = Some(head);
				self.force_next = false;
				self.escalations = 0;
				true
			},
			None => {
				self.head = None;
				self.force_next = false;
				self.escalations = 0;
				false
			},
		}
	}
}

/// Marks a loop's agent present in the shared mailbox while the dialog runs.
/// Root (`Main`) turns and detached child loops both register here, so a peer
/// `hub wait` can tell whether its counterpart still exists.
struct PresenceGuard {
	mailbox: Arc<Mailbox>,
	agent: String,
}

impl PresenceGuard {
	fn install(peer_inbox: &Option<(Arc<Mailbox>, String)>) -> Option<Self> {
		let (mailbox, agent) = peer_inbox.as_ref()?;
		mailbox.set_agent_active(agent, true);
		Some(Self { mailbox: Arc::clone(mailbox), agent: agent.clone() })
	}
}

impl Drop for PresenceGuard {
	fn drop(&mut self) {
		self.mailbox.set_agent_active(&self.agent, false);
	}
}

/// Cut the live conversation after the checkpoint tool batch (all sibling
/// results of that assistant message). The anchor is located in the *current*
/// live messages, so it only works while compaction retained that result;
/// once pruned, the stale `keep` fallback runs (it may
/// clamp to a no-op or land inside the retained region). The fallback never
/// splits an assistant tool call from its results or leaves a dangling trailing
/// call, so the degraded live context is still structurally valid; the mirror
/// cut remains anchored and the next prompt self-heals.
fn apply_in_memory_cut(messages: &mut Vec<Message>, rewind: &InMemoryRewind) {
	let keep = rewind
		.checkpoint_tool_call_id
		.as_deref()
		.and_then(|id| tool_batch_end(messages, id))
		.unwrap_or_else(|| repair_tool_batch_boundary(messages, rewind.keep))
		.min(messages.len());
	messages.truncate(keep);
	if !rewind.summary.is_empty() {
		let mut msg = Message::user(rewind.summary.clone());
		msg.custom_type = Some(crate::tools::checkpoint::BRANCH_SUMMARY_CUSTOM_TYPE.to_string());
		messages.push(msg);
	}
	if !rewind.report.is_empty() {
		messages.push(Message::system(rewind.report.clone()));
	}
}

/// End (exclusive) of the tool-result group owned by the assistant message
/// that issued `tool_call_id`, or `None` when either side is absent.
#[must_use]
pub fn tool_batch_end(messages: &[Message], tool_call_id: &str) -> Option<usize> {
	let result_position = messages
		.iter()
		.rposition(|message| message.tool_call_id.as_deref() == Some(tool_call_id))?;
	let assistant_position = messages[..result_position].iter().rposition(|message| {
		message.role == Role::Assistant
			&& message
				.tool_calls
				.iter()
				.any(|call| call.id == tool_call_id)
	})?;
	let call_ids: std::collections::HashSet<&str> = messages[assistant_position]
		.tool_calls
		.iter()
		.map(|call| call.id.as_str())
		.collect();
	let mut end = assistant_position + 1;
	while end < messages.len()
		&& messages[end].role == Role::Tool
		&& messages[end]
			.tool_call_id
			.as_deref()
			.is_some_and(|id| call_ids.contains(id))
	{
		end += 1;
	}
	Some(end)
}

/// Pair-safe fallback cut: finish a partially kept tool-result run and drop a
/// dangling trailing assistant tool call.
#[must_use]
pub fn repair_tool_batch_boundary(messages: &[Message], keep: usize) -> usize {
	let mut keep = keep.min(messages.len());
	// Cutting inside a tool-result run would strand the assistant tool call;
	// finish the whole batch instead.
	if keep > 0 && keep < messages.len() && messages[keep].role == Role::Tool {
		while keep < messages.len() && messages[keep].role == Role::Tool {
			keep += 1;
		}
	}
	// A kept assistant tool call whose results were cut away is also invalid.
	if keep > 0 {
		let last = &messages[keep - 1];
		let next = messages.get(keep);
		if last.role == Role::Assistant
			&& !last.tool_calls.is_empty()
			&& next.is_none_or(|next| next.role != Role::Tool)
		{
			keep -= 1;
		}
	}
	keep
}

/// Apply a session-owner reply to the live conversation. `Replace` restores
/// the owner's retained context wholesale (no dependency on a pruned anchor);
/// `InMemory` cuts at the checkpoint result when still present.
fn apply_turn_decision(
	messages: &mut Vec<Message>,
	rewrite: Option<TurnRewrite>,
	warning: Option<String>,
) -> bool {
	let mut continue_turn = false;
	match rewrite {
		Some(TurnRewrite::Replace(mut replacement)) => {
			if let Some(system) = messages
				.first()
				.filter(|message| message.role == Role::System)
				.cloned()
			{
				if replacement
					.first()
					.is_none_or(|message| message.role != Role::System)
				{
					replacement.insert(0, system);
				}
			}
			*messages = replacement;
			continue_turn = true;
		},
		Some(TurnRewrite::InMemory(rewind)) => {
			apply_in_memory_cut(messages, &rewind);
			continue_turn = true;
		},
		None => {},
	}
	if let Some(warning) = warning
		&& !warning.is_empty()
	{
		messages.push(Message::system(warning));
		continue_turn = true;
	}
	continue_turn
}

/// Apply the dialog-steering half of a turn-end reply: scrub consumed guidance
/// first (so a re-injected identity survives), then move to the replacement
/// provider, then append the new guidance. Provider replacement is local to
/// the running dialog; no shared loop state is mutated.
fn apply_turn_boundary(
	messages: &mut Vec<Message>,
	active_provider: &mut Arc<dyn ModelProvider>,
	context_limit: &mut usize,
	guidance: Vec<Message>,
	scrub_custom_type: Option<String>,
	provider: Option<Arc<dyn ModelProvider>>,
	replacement_context_limit: Option<usize>,
) -> bool {
	let mut rewrote = false;
	if let Some(custom_type) = scrub_custom_type.as_deref() {
		let before = messages.len();
		messages.retain(|message| message.custom_type.as_deref() != Some(custom_type));
		rewrote |= messages.len() != before;
	}
	if let Some(provider) = provider {
		*active_provider = provider;
	}
	if let Some(limit) = replacement_context_limit {
		*context_limit = limit;
	}
	if !guidance.is_empty() {
		messages.extend(guidance);
		rewrote = true;
	}
	rewrote
}

/// Synthetic result for a call that must never run (TS
/// `createSyntheticToolResultMessage`). The assistant's tool_use still needs a
/// paired tool_result, so truncated and terminal turns persist this instead of
/// executing partial arguments or leaving an orphan call.
fn synthetic_tool_result(call: &ToolCall, reason: &str, error_message: Option<&str>) -> ToolResult {
	let text = match reason {
		"aborted" => "Tool execution was aborted",
		"length" => {
			"Tool call was not executed because the assistant hit its output token limit (stop_reason: length) before the arguments could complete; the recorded arguments are truncated and unsafe to run. Do NOT retry by re-emitting the same large payload — split the work into several smaller tool calls (e.g. for `write`/`edit`, write the first chunk then append the rest with subsequent `edit` insert ops, or break the file into multiple `write` targets)"
		},
		"error" => {
			"Tool call was not executed because the provider stream ended with an error before the tool could run"
		},
		_ => "Tool call was not executed because the assistant ended its turn",
	};
	let content = match error_message {
		Some(error) => format!("{text}: {error}"),
		None => format!("{text}."),
	};
	let source = match reason {
		"aborted" => "assistant_stop_aborted",
		"length" => "assistant_stop_length",
		"error" => "assistant_stop_error",
		_ => "assistant_stop_skipped",
	};
	let mut details = serde_json::json!({
		"__synthetic": true,
		"source": source,
		"executed": false,
	});
	if reason == "error"
		&& let Some(error) = error_message
	{
		details["upstreamError"] = serde_json::Value::String(error.to_string());
	}
	ToolResult {
		tool_call_id: call.id.clone(),
		content,
		is_error: true,
		terminate: false,
		details: Some(details),
	}
}

/// Pair every assistant tool_call with a synthetic result, emitting the same
/// start/end frames a real execution would (TS `createAbortedToolResult`), so
/// the host's tool counters and history stay consistent without side effects.
async fn pair_skipped_tool_calls(
	assistant: &Message,
	reason: &str,
	error_message: Option<&str>,
	events: Option<&mpsc::Sender<AgentEvent>>,
	messages: &mut Vec<Message>,
) -> Vec<ToolResult> {
	let mut results = Vec::with_capacity(assistant.tool_calls.len());
	for call in &assistant.tool_calls {
		let result = synthetic_tool_result(call, reason, error_message);
		if let Some(events_sink) = events {
			let _ = events_sink
				.send(AgentEvent::ToolStart {
					id: call.id.clone(),
					name: call.name.clone(),
					arguments: call.arguments.clone(),
				})
				.await;
			let _ = events_sink
				.send(AgentEvent::ToolEnd {
					id: result.tool_call_id.clone(),
					name: call.name.clone(),
					result: result.content.clone(),
					is_error: true,
					images: Vec::new(),
					details: result.details.clone(),
				})
				.await;
		}
		messages.push(Message::tool_with_status(
			&result.tool_call_id,
			&call.name,
			&result.content,
			true,
		));
		results.push(result);
	}
	results
}

/// A provider request that produced no accepted turn. An interrupt carries the
/// partial message and the supervisor's reason so the caller can journal the
/// aborted turn and surface the exact cause; every other failure stays opaque
/// except for the partial response worth publishing.
enum NextAssistantError {
	Interrupted { message: Message, reason: Option<String> },
	Failed { error: AgentError, terminal: Option<(Message, TurnStatus)> },
}

impl NextAssistantError {
	fn interrupted(message: Message, reason: Option<String>) -> Self {
		Self::Interrupted { message, reason }
	}
}

impl From<ProviderError> for NextAssistantError {
	fn from(error: ProviderError) -> Self {
		Self::Failed { error: AgentError::Provider(error), terminal: None }
	}
}

/// Build the abort error for a suppressed turn: a supervisor reason stays
/// attached; a bare interrupt keeps the historical unit variant.
fn interrupt_error(reason: Option<String>) -> AgentError {
	match reason {
		Some(reason) => AgentError::InterruptedReason(reason),
		None => AgentError::Interrupted,
	}
}

/// Stamp an interrupted assistant message with its terminal reason. A reason
/// supplied by the supervisor (for example the `--max-time` deadline) is
/// recorded verbatim; a bare interrupt is a user interrupt.
/// True when a failed assistant attempt already exposed user-visible output
/// (streamed text/thinking, tool calls, or a persisted partial draft). Overflow
/// compact+retry must not run after that point.
fn overflow_attempt_emitted_output(terminal: Option<&(Message, TurnStatus)>) -> bool {
	let Some((message, status)) = terminal else {
		return false;
	};
	if !message.content.is_empty() {
		return true;
	}
	if !message.tool_calls.is_empty() {
		return true;
	}
	if message.parts.iter().any(|part| match part {
		ContentPart::Text { text } => !text.is_empty(),
		ContentPart::Thinking { thinking, .. } => !thinking.is_empty(),
		ContentPart::RedactedThinking { data } => !data.is_empty(),
		ContentPart::ToolCall { .. } => true,
		_ => false,
	}) {
		return true;
	}
	matches!(
		status,
		TurnStatus::ToolUse | TurnStatus::Length | TurnStatus::EndTurn
	)
}

/// Strictly smaller compaction budget after a provider context-overflow reject.
fn overflow_force_budget(context_limit: usize, estimated_tokens: usize) -> usize {
	let three_quarters = estimated_tokens.saturating_mul(3) / 4;
	let shrunk = if three_quarters == 0 {
		context_limit.saturating_mul(3) / 4
	} else {
		three_quarters.min(context_limit.saturating_sub(1))
	};
	shrunk.max(1).min(context_limit.saturating_sub(1).max(1))
}

fn interrupted_message(mut message: Message, reason: Option<String>) -> Message {
	// A completed assistant (tool_use/stop) keeps its terminal reason; cancel
	// during the tool batch is recorded on the turn/tool outcomes separately.
	if !matches!(
		message.stop_reason,
		Some(StopReason::ToolUse | StopReason::Stop)
	) {
		message.stop_reason = Some(StopReason::Aborted);
	}
	if message.error_message.is_none() {
		message.error_message =
			Some(reason.unwrap_or_else(|| "Interrupted by user".to_string()));
	} else if let Some(reason) = reason {
		message.error_message = Some(reason);
	}
	message
}

/// C4-specific pre-dispatch gate for one assistant response.
///
/// The advisor installs this so a quarantined turn never reaches `run_tools`.
/// The default loop has no guard, so every other caller keeps the exact
/// historical behavior. `history` is the provider history before this assistant
/// message; it already contains the tool results of the current update.
pub trait AssistantGuard: Send + Sync {
	fn guard(&self, message: &mut Message, history: &[Message]);
}

/// Agent execution engine: provider turn, tool batch, repeat.
pub struct AgentLoop {
	config: AgentConfig,
	provider: Arc<dyn ModelProvider>,
	scheduler: ToolScheduler,
	registry: ToolRegistry,
	/// Finished background results injected as user messages at turn boundaries.
	background_results: Option<Arc<dyn BackgroundResultSink>>,
	/// Peer mailbox drained into the same boundary messages.
	peer_inbox: Option<(Arc<Mailbox>, String)>,
	/// Session-owned staged-preview policy (peeked from the registry).
	policy: Option<Arc<dyn ToolPolicy>>,
	/// Host-injected durability boundary. Every model request and tool effect
	/// is ordered behind an ordinary awaited write; there is no ack protocol.
	durable: Option<Arc<dyn crate::durable::DurableBoundary>>,
	/// Turn-end persistence/rewind handshake with the session owner.
	turn_ack: Option<Arc<TurnAck>>,
	/// Session plan-mode guard copied into every tool call context of this run.
	plan: Option<Arc<dyn crate::state::PlanModeGuard>>,
	/// Session-owned conflict history, when the host outlives a single turn.
	/// Without it each run starts from an empty per-context history.
	conflicts: Option<Arc<crate::tools::conflict::ConflictHistory>>,
	/// One persistent shell per agent instance. A loop constructed fresh for a
	/// child gets its own; a host that outlives turns replaces it with the
	/// session-owned handle, never with the parent's.
	shell: Option<Arc<AgentShell>>,
	/// Detached plan continuation: history already carries the persisted
	/// developer reminder, so no caller message is appended and the first
	/// request is the policy's one-shot forced choice.
	continuation: bool,
	/// Optional C4 assistant-response gate; `None` for every non-advisor caller.
	assistant_guard: Option<Arc<dyn AssistantGuard>>,
	/// Trusted subprocess hooks. `Stop` runs here; the scheduler owns the tool
	/// events for the same engine.
	hooks: Option<Arc<crate::hooks::HookEngine>>,
	/// Host hook invoked with the live conversation at every turn boundary and,
	/// after a prune, with the index mapping it applied. Owners journal there,
	/// so a compaction can only drop turns that are already on disk.
	turn_observer: Option<TurnObserver>,
	/// Compaction policy for this run: recent-token floor, supersede/shake
	/// passes, and the soft-cut fallback. Hosts replace it from settings.
	compaction: CompactionOptions,
	/// Steering release policy at turn boundaries. Wave-1 default is `All`.
	steering_mode: SteeringMode,
	/// Shared FIFO of unconsumed steering injections.
	///
	/// Mid-turn `InjectMessage` events only enqueue here. Release happens at
	/// turn boundaries / turn-end via [`release_held`]. Wave 2 hosts MUST call
	/// [`Self::take_held_steering`] after `run` returns — `AgentLoop` is built
	/// fresh per run (`runtime.rs`), so anything left here is otherwise lost.
	held_steering: Mutex<VecDeque<SteeringInjection>>,
	/// Boot nanos for stream-attempt identity (`{boot_nanos}-{counter}`).
	/// Attempts stay unique across process restarts reusing a branch, so a
	/// new stream can never alias a recovered fragment's attempt.
	stream_boot_nanos: u64,
	/// Per-stream counter for attempt identity. Incremented once per
	/// `next_assistant` call; a single stream per branch keeps flush and
	/// terminal on the same attempt.
	stream_attempts: std::sync::atomic::AtomicU64,
}

/// Host hook for [`AgentLoop::with_turn_observer`].
///
/// `flush` is called at every turn boundary and, after a prune, with the
/// compaction report: the messages are the compacted ones and the owner must
/// remap its write cursor with [`CompactionReport::remap`].
///
/// The return value is durability: `false` means accepted messages are not yet
/// on disk, so the loop must not compact (an unwritten turn would be lost).
pub trait TurnObserverHook: Send + Sync {
	fn flush(&self, messages: &[Message], prune: Option<CompactionReport>) -> bool;

	/// Persist in-place tool-result rewrites that carried no soft-cut report.
	///
	/// The default is honest for observers that only append: they have no way
	/// to rewrite already-journaled lines and the loop's durable boundary is
	/// expected to handle its own copy.
	fn compacted_rewrites(
		&self,
		messages: &[Message],
		prune: Option<CompactionReport>,
		_rewritten_indices: &[usize],
	) -> bool {
		// Append-only observers still need the soft-cut cursor remap.
		self.flush(messages, prune)
	}
}

impl<F> TurnObserverHook for F
where F: Fn(&[Message], Option<CompactionReport>) -> bool + Send + Sync
{
	fn flush(&self, messages: &[Message], prune: Option<CompactionReport>) -> bool {
		self(messages, prune)
	}
}

/// Shared hook installed on an [`AgentLoop`].
pub type TurnObserver = Arc<dyn TurnObserverHook>;

impl AgentLoop {
	pub fn new(
		config: AgentConfig,
		provider: Arc<dyn ModelProvider>,
		registry: ToolRegistry,
	) -> Self {
		let scheduler = ToolScheduler::new(registry.clone());
		let policy = registry.policy();
		Self {
			config,
			provider,
			scheduler,
			registry,
			background_results: None,
			peer_inbox: None,
			policy,
			durable: None,
			turn_ack: None,
			plan: None,
			conflicts: None,
			shell: Some(Arc::new(AgentShell::new())),
			continuation: false,
			assistant_guard: None,
			hooks: None,
			turn_observer: None,
			compaction: CompactionOptions::default(),
			steering_mode: SteeringMode::All,
			held_steering: Mutex::new(VecDeque::new()),
			stream_boot_nanos: std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.map(|d| d.as_nanos() as u64)
				.unwrap_or(0),
			stream_attempts: std::sync::atomic::AtomicU64::new(0),
		}
	}

	pub fn with_approver(
		config: AgentConfig,
		provider: Arc<dyn ModelProvider>,
		registry: ToolRegistry,
		approver: Arc<dyn ToolApprover>,
	) -> Self {
		let scheduler = ToolScheduler::with_approver(registry.clone(), approver);
		let policy = registry.policy();
		Self {
			config,
			provider,
			scheduler,
			registry,
			background_results: None,
			peer_inbox: None,
			policy,
			durable: None,
			turn_ack: None,
			plan: None,
			conflicts: None,
			shell: Some(Arc::new(AgentShell::new())),
			continuation: false,
			assistant_guard: None,
			hooks: None,
			turn_observer: None,
			compaction: CompactionOptions::default(),
			steering_mode: SteeringMode::All,
			held_steering: Mutex::new(VecDeque::new()),
			stream_boot_nanos: std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.map(|d| d.as_nanos() as u64)
				.unwrap_or(0),
			stream_attempts: std::sync::atomic::AtomicU64::new(0),
		}
	}

	/// Install the C4 pre-dispatch assistant gate for this advisor loop only.
	#[must_use]
	pub fn with_assistant_guard(mut self, guard: Option<Arc<dyn AssistantGuard>>) -> Self {
		self.assistant_guard = guard;
		self
	}

	/// Install the shared subprocess hook engine for this run. Tool events are
	/// forwarded to the scheduler; `Stop` is handled by the loop itself.
	#[must_use]
	pub fn with_hooks(mut self, hooks: Option<Arc<crate::hooks::HookEngine>>) -> Self {
		self.scheduler.set_hooks(hooks.clone());
		self.hooks = hooks;
		self
	}

	/// Install the session plan-mode guard for this run; it rides on every
	/// tool-call [`AgentContext`], so concurrent sessions never share it.
	#[must_use]
	pub fn with_plan(mut self, plan: Option<Arc<dyn crate::state::PlanModeGuard>>) -> Self {
		self.plan = plan;
		self
	}

	/// Mount the session-owned conflict history so `conflict://<N>` ids minted
	/// in one turn stay resolvable in later turns of the same session.
	#[must_use]
	pub fn with_conflicts(
		mut self,
		conflicts: Option<Arc<crate::tools::conflict::ConflictHistory>>,
	) -> Self {
		self.conflicts = conflicts;
		self
	}

	/// Mount the session-owned persistent shell. `None` makes the default
	/// persistent `BashTool` reject foreground commands; an explicit
	/// `BashTool::legacy_one_shot` remains available to embedders.
	#[must_use]
	pub fn with_shell(mut self, shell: Option<Arc<AgentShell>>) -> Self {
		self.shell = shell;
		self
	}

	/// Mark this run as the detached plan-reminder continuation: no new caller
	/// message is appended and the first request uses the policy's forced
	/// choice once.
	#[must_use]
	pub fn with_continuation(mut self, continuation: bool) -> Self {
		self.continuation = continuation;
		self
	}

	/// Attach the host-injected durability boundary. Message writes are awaited
	/// at the loop boundary and intent/outcome writes around every tool effect.
	#[must_use]
	pub fn with_durable(
		mut self,
		durable: Option<Arc<dyn crate::durable::DurableBoundary>>,
	) -> Self {
		self.scheduler.set_durable(durable.clone());
		self.durable = durable;
		self
	}

	/// The attached durability boundary, if this loop writes to a durable
	/// session (used by the lifecycle actor to consume accepted peer mail).
	#[must_use]
	pub fn durable_boundary(&self) -> Option<&Arc<dyn crate::durable::DurableBoundary>> {
		self.durable.as_ref()
	}

	/// Attach the per-turn ack channel used by the session owner for
	/// persistence and checkpoint/rewind context replacement.
	#[must_use]
	pub fn with_turn_ack(mut self, ack: Arc<TurnAck>) -> Self {
		self.turn_ack = Some(ack);
		self
	}

	/// Register the supervisor's exactly-once background result sink. Without
	/// this the task tool remains synchronous, because a detached job would have
	/// no one to deliver its result to.
	#[must_use]
	pub fn with_background_results(mut self, sink: Arc<dyn BackgroundResultSink>) -> Self {
		self.background_results = Some(sink);
		self
	}

	/// Drain peer mail addressed to `agent_id` into turn-boundary messages.
	#[must_use]
	pub fn with_peer_inbox(mut self, mailbox: Arc<Mailbox>, agent_id: impl Into<String>) -> Self {
		self.peer_inbox = Some((mailbox, agent_id.into()));
		self
	}

	/// Install a host hook called with the live conversation at every turn
	/// boundary and, after a prune, with the index mapping it applied. The owner
	/// journals accepted messages there, so every turn compaction removes is
	/// already durable and the cursor can be remapped exactly.
	#[must_use]
	pub fn with_turn_observer(mut self, observer: Option<TurnObserver>) -> Self {
		self.turn_observer = observer;
		self
	}

	/// Replace the compaction policy for this run (settings-derived thresholds
	/// and passes). Defaults keep the donor's recent-token floor and shake step.
	#[must_use]
	pub fn with_compaction(mut self, compaction: CompactionOptions) -> Self {
		self.compaction = compaction;
		self
	}

	/// Set how many queued steering injections release at each turn boundary.
	///
	/// Wave-1 default is [`SteeringMode::All`]. Wave-2 wires RPC/config into this.
	#[must_use]
	pub fn with_steering_mode(mut self, mode: SteeringMode) -> Self {
		self.steering_mode = mode;
		self
	}

	/// Current steering release policy.
	#[must_use]
	pub fn steering_mode(&self) -> SteeringMode {
		self.steering_mode
	}

	/// Drain every unconsumed steering injection as [`SteeringEvent`]s (FIFO).
	///
	/// Wave 2 (`runtime.rs` / RPC) MUST call this after `run` returns and
	/// re-queue the events on the next dialog's steering channel. `AgentLoop`
	/// is constructed fresh per run, so leaving items here strands them.
	pub fn take_held_steering(&self) -> Vec<SteeringEvent> {
		let Ok(mut guard) = self.held_steering.lock() else {
			return Vec::new();
		};
		guard
			.drain(..)
			.map(|injection| SteeringEvent::InjectMessage {
				parts: injection.parts,
				delivery_id: injection.delivery_id,
			})
			.collect()
	}

	/// Number of unconsumed steering injections still parked on this loop.
	#[must_use]
	pub fn held_steering_len(&self) -> usize {
		self.held_steering.lock().map(|guard| guard.len()).unwrap_or(0)
	}

	/// Push undelivered background results and buffered peer mail as user
	/// messages. Called only between turns, so history never has an unanswered
	/// tool call. Each delivered result also reaches the host as
	/// [`AgentEvent::BackgroundResult`] once per id, carrying the child's
	/// reported usage so root accounting never parses the envelope.
	async fn inject_boundary_messages(
		&self,
		state: &mut AgentState,
		events: Option<&mpsc::Sender<AgentEvent>>,
	) -> Result<Vec<String>, AgentError> {
		let mut delivery_ids = Vec::new();
		if let Some(sink) = &self.background_results {
			for delivery in sink.take_background_deliveries() {
				if self.durable.is_some() && delivery.delivery_id.is_some() {
					continue;
				}
				state.messages.push(Message::user(delivery.text.clone()));
				if let Some(delivery_id) = delivery.delivery_id {
					delivery_ids.push(delivery_id);
				}
				if let Some(events) = events {
					let _ = events
						.send(AgentEvent::BackgroundResult {
							id: delivery.id,
							result_key: delivery.result_key,
							text: delivery.text,
							usage: delivery.usage,
						})
						.await;
				}
			}
		}
		if let Some((mailbox, agent_id)) = &self.peer_inbox {
			for message in mailbox.inbox(agent_id, false) {
				let user = Message::user(format_incoming(&message));
				if let (Some(delivery_id), Some(durable)) =
					(message.delivery_id.as_deref(), &self.durable)
				{
					// The row and the history append commit together; a crash
					// cannot leave a receipted message that replay repeats.
					durable
						.consume_peer_delivery(delivery_id, &user)
						.await
						.map_err(AgentError::from)?;
				}
				state.messages.push(user);
			}
		}
		Ok(delivery_ids)
	}

	/// Append one accepted steering injection, consuming its durable peer row
	/// atomically first. Callers persist the preceding history before this so
	/// the consumed row chains after it instead of jumping ahead.
	async fn accept_injection(
		&self,
		state: &mut AgentState,
		injection: SteeringInjection,
	) -> Result<(), AgentError> {
		let message = Message::user_with_parts(injection.parts);
		if let (Some(delivery_id), Some(durable)) = (injection.delivery_id.as_deref(), &self.durable)
		{
			durable
				.consume_peer_delivery(delivery_id, &message)
				.await
				.map_err(AgentError::from)?;
		}
		state.messages.push(message);
		Ok(())
	}
	/// Await host durability for the conversation. A failed write is terminal:
	/// the caller must not issue the next model request or start another tool
	/// effect on top of unpersisted history.
	async fn persist_conversation(&self, messages: &[Message]) -> Result<(), AgentError> {
		let Some(durable) = &self.durable else {
			return Ok(());
		};
		durable
			.persist_messages(messages)
			.await
			.map_err(AgentError::from)
	}

	/// Mark delivery rows as present in the persisted conversation.
	async fn mark_deliveries_delivered(&self, delivery_ids: &[String]) -> Result<(), AgentError> {
		if delivery_ids.is_empty() {
			return Ok(());
		}
		let Some(durable) = &self.durable else {
			return Ok(());
		};
		durable
			.mark_deliveries_delivered(delivery_ids)
			.await
			.map_err(AgentError::from)
	}

	/// Mark deliveries the provider request actually consumed. Only called after
	/// a response, never on inbox take.
	async fn mark_deliveries_processed(&self, delivery_ids: &[String]) -> Result<(), AgentError> {
		if delivery_ids.is_empty() {
			return Ok(());
		}
		let Some(durable) = &self.durable else {
			return Ok(());
		};
		durable
			.mark_deliveries_processed(delivery_ids)
			.await
			.map_err(AgentError::from)
	}

	/// Tell the owner that a checkpoint/branch rewrite replaced the live
	/// conversation from durable state. The next write appends only the new
	/// tail; the rewritten prefix is never duplicated.
	async fn resync_conversation(&self, messages: &[Message]) -> Result<(), AgentError> {
		let Some(durable) = &self.durable else {
			return Ok(());
		};
		durable
			.resync_messages(messages)
			.await
			.map_err(AgentError::from)
	}

	async fn persist_compaction(
		&self,
		messages: &[Message],
		outcome: &CompactionOutcome,
	) -> Result<(), AgentError> {
		let Some(durable) = &self.durable else {
			return Ok(());
		};
		durable
			.compacted_rewrites(messages, outcome.report.as_ref(), &outcome.rewritten_indices)
			.await
			.map_err(AgentError::from)
	}

	/// Amend the active turn's assistant record with its terminal status in durable storage.
	async fn finish_turn(
		&self,
		stop_reason: &str,
		error_message: Option<&str>,
	) -> Result<(), AgentError> {
		let Some(durable) = &self.durable else {
			return Ok(());
		};
		durable
			.finish_turn(stop_reason, error_message)
			.await
			.map_err(AgentError::from)
	}

	fn begin_turn_ack(
		&self,
		turn_start: usize,
		message_count: usize,
	) -> Option<oneshot::Receiver<TurnAckDecision>> {
		self
			.turn_ack
			.as_ref()
			.map(|ack| ack.begin(TurnAckRequest { turn_start, message_count }))
	}

	/// Await the session owner's reply. Cancellation or a dropped stream unblocks
	/// with the default (unchanged) decision so the loop can fail safely.
	async fn await_turn_ack(
		&self,
		receiver: Option<oneshot::Receiver<TurnAckDecision>>,
		cancellation_token: &CancellationToken,
	) -> TurnAckDecision {
		let Some(receiver) = receiver else {
			return TurnAckDecision::default();
		};
		tokio::select! {
			decision = receiver => decision.unwrap_or_default(),
			() = cancellation_token.cancelled() => TurnAckDecision::default(),
		}
	}

	/// Apply a session-owner rewrite to the live conversation. A replacement
	/// keeps the leading system message; an in-memory cut prefers the
	/// checkpoint tool-call anchor and falls back to a pair-safe `keep`.
	fn apply_turn_rewrite(
		&self,
		messages: &mut Vec<Message>,
		rewrite: Option<TurnRewrite>,
		warning: Option<String>,
	) -> bool {
		apply_turn_decision(messages, rewrite, warning)
	}

	/// Apply a typed tool-selection replacement at the turn boundary. It
	/// changes both the schemas and execution immediately, before the next
	/// provider request in this dialog.
	fn apply_turn_tools(&self, selection: Option<TurnToolSelection>) {
		if let Some(TurnToolSelection::Hide(names)) = selection {
			self.scheduler.hide_tools(names);
		}
	}

	/// Run turns without emitting live events.
	pub async fn run_dialog(
		&self,
		user_input: &str,
		state: &mut AgentState,
		steering_rx: Option<mpsc::Receiver<SteeringEvent>>,
	) -> Result<Vec<TurnResult>, AgentError> {
		self
			.run_dialog_with(user_input, state, steering_rx, None)
			.await
	}

	/// Run turns until the assistant answers without tool calls or the turn budget runs out.
	///
	/// With `events` set, the assistant turn is requested as a provider stream and
	/// every text delta is forwarded as [`AgentEvent::MessageUpdate`] the moment
	/// it arrives; tool calls still arrive only in the returned [`TurnResult`].
	/// The channel is bounded by the caller, so a slow consumer applies
	/// backpressure instead of growing memory. The consumer must therefore
	/// drain the channel concurrently (or size it for a full turn): a stalled
	/// consumer blocks the turn.
	///
	/// History invariants: every assistant `tool_call` is followed by exactly one
	/// tool message with the same id, and injected user messages are appended
	/// after a completed tool batch, never between an assistant call and its
	/// results.
	pub async fn run_dialog_with(
		&self,
		user_input: &str,
		state: &mut AgentState,
		steering_rx: Option<mpsc::Receiver<SteeringEvent>>,
		events: Option<mpsc::Sender<AgentEvent>>,
	) -> Result<Vec<TurnResult>, AgentError> {
		self
			.run_dialog_message(Message::user(user_input), state, steering_rx, events)
			.await
	}

	/// Run turns with a pre-constructed user message (supporting text and image parts).
	pub async fn run_dialog_message(
		&self,
		user_message: Message,
		state: &mut AgentState,
		mut steering_rx: Option<mpsc::Receiver<SteeringEvent>>,
		events: Option<mpsc::Sender<AgentEvent>>,
	) -> Result<Vec<TurnResult>, AgentError> {
		self
			.run_dialog_message_with_cancel(
				user_message,
				state,
				steering_rx.as_mut(),
				events,
				CancellationToken::new(),
			)
			.await
	}

	/// Like [`Self::run_dialog_message`], but with a caller-owned cancellation
	/// token so a supervisor can stop the loop (and its in-flight tools) directly.
	///
	/// The steering receiver is borrowed, not moved: a long-lived owner (the
	/// revived child actor) keeps it across dialogs, so a message that missed
	/// its last step boundary is still readable instead of being dropped with
	/// the channel.
	pub async fn run_dialog_message_with_cancel(
		&self,
		user_message: Message,
		state: &mut AgentState,
		mut steering_rx: Option<&mut mpsc::Receiver<SteeringEvent>>,
		events: Option<mpsc::Sender<AgentEvent>>,
		cancellation_token: CancellationToken,
	) -> Result<Vec<TurnResult>, AgentError> {
		// The configured prompt belongs at the head of the history; resumed
		// sessions may already carry messages, so test for the role, not emptiness.
		if let Some(system) = &self.config.system_prompt
			&& state
				.messages
				.first()
				.is_none_or(|message| message.role != Role::System)
		{
			state.messages.insert(0, Message::system(system.clone()));
		}
		if !self.continuation {
			state.messages.push(user_message);
		}
		let _presence = PresenceGuard::install(&self.peer_inbox);
		let mut pending_delivery_ids = Vec::new();
		let ctx = AgentContext::with_approver(
			self.config.cwd.clone(),
			cancellation_token.clone(),
			self.scheduler.approver().cloned(),
		)
		.with_progress(events.clone())
		.with_plan(self.plan.clone());
		let ctx = match &self.conflicts {
			Some(conflicts) => ctx.with_conflicts(Arc::clone(conflicts)),
			None => ctx,
		};
		let shell = self.shell.as_ref().map(|shell| shell.handle(&ctx.env));
		let ctx = ctx.with_shell(shell);
		let mut turn_results = Vec::new();
		let mut soft = SoftRequirementState::default();
		let mut continuation_pending = self.continuation;
		// Dialog-local provider: a turn-end decision may replace it for the rest
		// of this dialog. `self.provider` stays the initial value, so concurrent
		// turns of the same loop never observe one another's switch.
		let mut active_provider: Arc<dyn ModelProvider> = Arc::clone(&self.provider);
		// Context budget follows a provider replacement for the rest of the dialog.
		let mut context_limit = self.config.context_limit;
		// Only peer rows accepted before this dialog started are replayed here.
		// Rows accepted while it runs belong to the in-memory mailbox/steering
		// queues and must not be consumed twice.
		let peer_replay_cutoff_ms = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.map(|duration| duration.as_millis() as i64)
			.unwrap_or_default();

		// A `Stop` hook that already forced one continuation must not loop on
		// the follow-up request; Claude Code reports the same state as
		// `stop_hook_active`.
		let mut stop_hook_active = false;
		while self.config.max_turns == UNLIMITED_TURNS
			|| state.total_turns < self.config.max_turns
		{
			if let Some(rx) = steering_rx.as_deref_mut() {
				let drained = Steering::drain(rx);
				// New arrivals go to the back of the shared FIFO; release policy
				// then pops from the front so streaming leftovers stay ahead of
				// later tool-batch arrivals.
				enqueue_held(&self.held_steering, drained.injections);
				let released = release_held(&self.held_steering, self.steering_mode);
				// Accepted sends were already receipted: hand them to the state
				// before an interrupt can end the dialog, or they would be lost
				// while their `injected` receipt stands. The preceding history is
				// durable first so an atomically consumed peer row chains after it.
				if !released.is_empty() {
					self.persist_conversation(&state.messages).await?;
				}
				for injection in released {
					announce_user_steer(&events, &injection.parts).await;
					self.accept_injection(state, injection).await?;
				}
				if drained.interrupted {
					// Accepted sends were already receipted: make the injected
					// rows durable before the dialog unwinds, so a host reload
					// does not lose what the supervisor accepted.
					cancellation_token.cancel();
					self.persist_conversation(&state.messages).await?;
					return Err(interrupt_error(drained.reason));
				}
			}
			// Persist preceding messages in order before appending worker completions.
			self.persist_conversation(&state.messages).await?;

			// Authoritative durable worker completions recovery/accept checkpoint:
			// Consumes pending worker deliveries atomically in SQLite before provider request.
			let mut worker_delivery_ids = Vec::new();
			if let Some(durable) = &self.durable {
				let recovered = durable
					.accept_pending_worker_deliveries()
					.await
					.map_err(AgentError::from)?;
				for delivery in recovered {
					if let Some(sink) = &self.background_results {
						sink.acknowledge_delivery(&delivery.delivery_id);
					}
					state.messages.push(delivery.message);
					if let Some(events) = events.as_ref() {
						let _ = events
							.send(AgentEvent::BackgroundResult {
								id: delivery.worker_id,
								result_key: delivery.result_key,
								text: delivery.text,
								usage: delivery.usage,
							})
							.await;
					}
					worker_delivery_ids.push(delivery.delivery_id);
				}
			}

			// Results that settled while the previous assistant turn ran land
			// before this one, exactly once (ephemeral background results and peer-mail).
			let ephemeral_and_peer_ids = self
				.inject_boundary_messages(state, events.as_ref())
				.await?;

			// Peer mail accepted by the host but never appended before a crash:
			// each row is consumed atomically and appended here, in order. Mail
			// already drained from the live mailbox was consumed above, so it is
			// not replayed twice.
			if let Some(durable) = &self.durable {
				let replayed = durable
					.accept_pending_peer_deliveries(peer_replay_cutoff_ms)
					.await
					.map_err(AgentError::from)?;
				for delivery in replayed {
					state.messages.push(delivery.message);
				}
			}

			// Unconfirmed delivery IDs (delivered-but-unprocessed on reopen) matching active messages
			let unconfirmed_ids = if let Some(durable) = &self.durable {
				durable
					.unconfirmed_delivery_ids(&state.messages)
					.await
					.map_err(AgentError::from)?
			} else {
				Vec::new()
			};

			// Peek the session queue before compaction so the reminder is part
			// of this request and stays in the newest history. A requirement
			// naming a tool this registry does not offer is dropped silently
			// (upstream `agent.ts` gate): no reminder and no invalid force.
			let soft_req = self
				.policy
				.as_ref()
				.and_then(|policy| policy.requirement())
				.filter(|requirement| self.registry.get(&requirement.tool_name).is_some());
			if continuation_pending {
				// The reminder is already persisted; adopt the head without
				// injecting it a second time.
				soft.sync(soft_req.as_ref());
			} else if !cancellation_token.is_cancelled()
				&& soft.sync(soft_req.as_ref())
				&& let Some(requirement) = &soft_req
			{
				state.messages.push(requirement.reminder.clone());
			}

			// Ordinary awaited durability: every complete user/assistant message
			// accepted so far must be on disk before the next provider request.
			// A failure stops the run; there is no ack handshake and no silent
			// "persistence disabled" downgrade.
			self.persist_conversation(&state.messages).await?;
			// Delivered means the target conversation persisted the message, not
			// that a mailbox or queue handed it out. Only marks peer-mail delivery IDs;
			// worker completions are marked atomically during consume_delivery in SQLite.
			let mut to_mark_delivered = std::mem::take(&mut pending_delivery_ids);
			to_mark_delivered.extend(ephemeral_and_peer_ids.clone());
			self.mark_deliveries_delivered(&to_mark_delivered).await?;
			pending_delivery_ids.extend(worker_delivery_ids);
			pending_delivery_ids.extend(to_mark_delivered);
			pending_delivery_ids.extend(unconfirmed_ids);
			let request_delivery_ids = std::mem::take(&mut pending_delivery_ids);
			// Durable before destructive: the owner journals everything accepted
			// so far. If that write failed, the prune below is skipped — dropping
			// a turn the transcript does not hold would lose it silently. The next
			// boundary retries, and the run keeps every message meanwhile.
			let durable = self
				.turn_observer
				.as_ref()
				.is_none_or(|observer| observer.flush(&state.messages, None));
			if durable && self.compaction.enabled && self.compaction.mid_turn_enabled {
				let model = self.provider.model().unwrap_or("");
				let options = CompactionOptions {
					min_recent_messages: MIN_RECENT_MESSAGES,
					..self.compaction.clone()
				};
				let (compacted, outcome) =
					Compactor::compact_outcome_for_model_with_options(
						model,
						&state.messages,
						context_limit,
						&options,
					);
				state.messages = compacted;
				// The rewrite is destructive even though its input is durable: the
				// owner must remap its write cursor to the new index space, never
				// infer the rewrite from lengths (they can match again). Content-only
				// rewrites carry no report but still need journaling.
				if let Some(observer) = &self.turn_observer
					&& (outcome.report.is_some() || !outcome.rewritten_indices.is_empty())
					&& !observer.compacted_rewrites(
						&state.messages,
						outcome.report,
						&outcome.rewritten_indices,
					)
				{
					eprintln!(
						"warning: compaction rewrite was not durable; the owner must retry it \
						 before the next destructive pass"
					);
				}
				if outcome.report.is_some() || !outcome.rewritten_indices.is_empty() {
					self.persist_compaction(&state.messages, &outcome).await?;
				}
			}

			if cancellation_token.is_cancelled() {
				return Err(AgentError::Interrupted);
			}
			let hidden = self.scheduler.hidden();
			let schemas = self.registry.schemas_excluding(&hidden);
			// A compliant turn pays zero tool_choice change; only the escalated
			// turn forces a choice, and only for the single request below. The
			// policy owns that choice: a staged preview names `write`, while the
			// plan gate requires any tool call.
			let mut tool_choice = match (&soft_req, soft.force_next) {
				(Some(requirement), true) => {
					soft.force_next = false;
					self
						.policy
						.as_ref()
						.map_or(ToolChoice::Tool { name: requirement.tool_name.clone() }, |policy| {
							policy.choice(requirement)
						})
				},
				_ => ToolChoice::Auto,
			};
			if continuation_pending {
				continuation_pending = false;
				if let (Some(policy), Some(requirement)) = (self.policy.as_ref(), soft_req.as_ref()) {
					// One-shot upstream `required`: consuming it also spends the
					// policy's escalation budget so an ignored reply yields.
					tool_choice = policy.choice(requirement);
					soft.escalations = policy.escalation_limit(requirement);
					soft.force_next = false;
				}
			}
			let mut pending_injections = Vec::new();
			let mut overflow_retried = false;
			let mut assistant = loop {
				match self
					.next_assistant(
						&active_provider,
						&state.messages,
						&schemas,
						&tool_choice,
						events.as_ref(),
						&cancellation_token,
						steering_rx.as_deref_mut(),
						&mut pending_injections,
					)
					.await
				{
					Ok(assistant) => break Ok(assistant),
					Err(NextAssistantError::Failed { error, terminal })
						if !overflow_retried
							&& matches!(&error, AgentError::Provider(err) if err.is_context_overflow())
							&& self.compaction.enabled
							&& !overflow_attempt_emitted_output(terminal.as_ref()) =>
					{
						// Confirmed context overflow with no user-visible stream yet:
						// compact once (forced smaller budget), then retry exactly once.
						overflow_retried = true;
						let durable = self
							.turn_observer
							.as_ref()
							.is_none_or(|observer| observer.flush(&state.messages, None));
						if !durable {
							break Err(NextAssistantError::Failed { error, terminal });
						}
						let model = active_provider.model().unwrap_or("");
						let options = CompactionOptions {
							min_recent_messages: MIN_RECENT_MESSAGES,
							..self.compaction.clone()
						};
						let estimated = Tokenizer::count_messages_for_model(model, &state.messages);
						// Provider rejected even when local estimate was under the
						// configured budget: force a strictly smaller target.
						let overflow_budget = overflow_force_budget(context_limit, estimated);
						let before_len = state.messages.len();
						let (compacted, outcome) =
							Compactor::compact_outcome_for_model_with_options(
								model,
								&state.messages,
								overflow_budget,
								&options,
							);
						if outcome.report.is_none()
							&& outcome.rewritten_indices.is_empty()
							&& compacted.len() >= before_len
						{
							break Err(NextAssistantError::Failed { error, terminal });
						}
						state.messages = compacted;
						if let Some(observer) = &self.turn_observer
							&& (outcome.report.is_some() || !outcome.rewritten_indices.is_empty())
							&& !observer.compacted_rewrites(
								&state.messages,
								outcome.report.clone(),
								&outcome.rewritten_indices,
							)
						{
							eprintln!(
								"warning: overflow compaction rewrite was not durable; the owner must retry it before the next destructive pass"
							);
						}
						if outcome.report.is_some() || !outcome.rewritten_indices.is_empty() {
							self.persist_compaction(&state.messages, &outcome).await?;
						}
						continue;
					}
					other => break other,
				}
			};
			let mut assistant = match assistant
			{
				Ok(assistant) => assistant,
				Err(NextAssistantError::Interrupted { message: partial, reason }) => {
					// `next_assistant` stamped the abort reason; journal the turn
					// and its accepted injections before any terminal event, so
					// the host's reload on `TurnEnd` sees exactly what is durable.
					// A partial turn carries no tool calls (they never resolved),
					// so no synthetic result can pair.
					state.messages.push(partial.clone());
					self.persist_conversation(&state.messages).await?;
					let turn_injections = drain_turn_steering(
						&self.held_steering,
						pending_injections,
						self.steering_mode,
					);
					for injection in &turn_injections {
						let message = Message::user_with_parts(injection.parts.clone());
						if let (Some(delivery_id), Some(durable)) =
							(injection.delivery_id.as_deref(), &self.durable)
						{
							durable
								.consume_peer_delivery(delivery_id, &message)
								.await
								.map_err(AgentError::from)?;
						}
						state.messages.push(message);
					}
					self.persist_conversation(&state.messages).await?;
					if let Some(sink) = events.as_ref() {
						let _ = sink
							.send(AgentEvent::MessageEnd {
								message: partial.clone(),
								status: TurnStatus::Aborted,
							})
							.await;
					}
					for injection in &turn_injections {
						announce_user_steer(&events, &injection.parts).await;
					}
					if let Some(sink) = events.as_ref() {
						let _ = sink
							.send(AgentEvent::TurnEnd {
								message: partial,
								tool_results: Vec::new(),
								status: TurnStatus::Aborted,
							})
							.await;
					}
					return Err(interrupt_error(reason));
				},
				Err(NextAssistantError::Failed { error, terminal }) => {
					// The hub receipted these sends as `injected`; a turn that dies
					// mid-request must still journal them before it surfaces, or a
					// host reload loses accepted steering.
					let turn_injections = drain_turn_steering(
						&self.held_steering,
						pending_injections,
						self.steering_mode,
					);
					for injection in &turn_injections {
						let message = Message::user_with_parts(injection.parts.clone());
						if let (Some(delivery_id), Some(durable)) =
							(injection.delivery_id.as_deref(), &self.durable)
						{
							durable
								.consume_peer_delivery(delivery_id, &message)
								.await
								.map_err(AgentError::from)?;
						}
						state.messages.push(message);
					}
					self.persist_conversation(&state.messages).await?;
					if let Some((partial, status)) = terminal {
						if let Some(sink) = events.as_ref() {
							let _ = sink
								.send(AgentEvent::MessageEnd {
									message: partial.clone(),
									status: status.clone(),
								})
								.await;
						}
						for injection in &turn_injections {
							announce_user_steer(&events, &injection.parts).await;
						}
						if let Some(sink) = events.as_ref() {
							let _ = sink
								.send(AgentEvent::TurnEnd {
									message: partial,
									tool_results: Vec::new(),
									status,
								})
								.await;
						}
					} else {
						for injection in &turn_injections {
							announce_user_steer(&events, &injection.parts).await;
						}
					}
					return Err(error);
				},
			};
			// The provider accepted this request and returned a response; only now
			// are its delivery rows consumed by the model.
			self
				.mark_deliveries_processed(&request_delivery_ids)
				.await?;
			if let Some(guard) = &self.assistant_guard {
				guard.guard(&mut assistant, &state.messages);
			}
			let turn_start = state.messages.len();
			state.messages.push(assistant.clone());
			state.total_turns += 1;
			// The complete assistant turn (including its tool-call ids) is durable
			// before any tool effect starts. A failure here prevents the batch.
			self.persist_conversation(&state.messages).await?;

			// A turn is compliant only when it calls the required tool and
			// nothing else, mirroring the forced request that can emit only
			// that tool. A required+detour batch is non-compliant so detour
			// side effects never run while the preview is still pending.
			let soft_non_compliant = soft_req.as_ref().is_some_and(|requirement| {
				assistant.tool_calls.is_empty()
					|| !assistant.tool_calls.iter().all(|call| {
						self
							.policy
							.as_ref()
							.is_some_and(|policy| policy.satisfies(requirement, call))
					})
			});

			if let Some(events_sink) = events.as_ref() {
				let status =
					assistant_status(&assistant, !assistant.tool_calls.is_empty() || soft_non_compliant);
				let _ = events_sink
					.send(AgentEvent::MessageEnd { message: assistant.clone(), status })
					.await;
			}

			// TS `agent-loop.ts`: a terminal provider turn never runs tools.
			// `error`/`aborted` still pair every call with a synthetic result so
			// history stays answerable, but no side effect runs and no further
			// provider request is issued.
			if matches!(assistant.stop_reason, Some(StopReason::Error | StopReason::Aborted)) {
				let reason = if assistant.stop_reason == Some(StopReason::Aborted) {
					"aborted"
				} else {
					"error"
				};
				let results = pair_skipped_tool_calls(
					&assistant,
					reason,
					assistant.error_message.as_deref(),
					events.as_ref(),
					&mut state.messages,
				)
				.await;
				// Synthetic results answer the assistant's calls; persist them so a
				// reopen does not reconstruct the turn as a dangling call.
				self.persist_conversation(&state.messages).await?;
				let turn_injections = drain_turn_steering(
					&self.held_steering,
					pending_injections,
					self.steering_mode,
				);
				let ack_rx =
					self.begin_turn_ack(turn_start, state.messages.len() + turn_injections.len());
				if let Some(events_sink) = events.as_ref() {
					let _ = events_sink
						.send(AgentEvent::TurnEnd {
							message: assistant.clone(),
							tool_results: results.clone(),
							status: assistant_status(&assistant, false),
						})
						.await;
				}
				for injection in turn_injections {
					announce_user_steer(&events, &injection.parts).await;
					self.accept_injection(state, injection).await?;
				}
				self.persist_conversation(&state.messages).await?;
				let decision = self.await_turn_ack(ack_rx, &cancellation_token).await;
				// A terminal provider turn ends the dialog: journaling/rewind still
				// apply, but a provider swap or guidance must not start another turn.
				let TurnAckDecision { rewrite, warning, .. } = decision;
				if self.apply_turn_rewrite(&mut state.messages, rewrite, warning) {
					self.resync_conversation(&state.messages).await?;
				}
				turn_results.push(TurnResult {
					message: assistant,
					tool_results: results,
					is_completed: true,
				});
				return Ok(turn_results);
			}

			if soft_non_compliant && let Some(requirement) = &soft_req {
				let limit = self
					.policy
					.as_ref()
					.map_or(MAX_SOFT_TOOL_ESCALATIONS, |policy| policy.escalation_limit(requirement));
				let exhausted = soft.escalations >= limit;
				let yield_to_user = exhausted
					&& assistant.tool_calls.is_empty()
					&& self
						.policy
						.as_ref()
						.is_some_and(|policy| policy.exhaustion(requirement) == Exhaustion::EndTurn);
				if yield_to_user {
					// The policy asks for a normal hand-back instead of an abort.
					// Dropping the head lets the end-turn path below run unchanged.
					soft.escalations = 0;
					soft.force_next = false;
				} else {
					if exhausted {
						// The assistant turn is already in `state`: pair every call
						// with a synthetic result (a replay must not see a dangling
						// tool call) and keep the asides this request absorbed, whose
						// `injected` receipts are already out, before aborting.
						pair_skipped_tool_calls(
							&assistant,
							"requirement",
							None,
							events.as_ref(),
							&mut state.messages,
						)
						.await;
						self.persist_conversation(&state.messages).await?;
						let turn_injections = drain_turn_steering(
							&self.held_steering,
							pending_injections,
							self.steering_mode,
						);
						for injection in turn_injections {
							announce_user_steer(&events, &injection.parts).await;
							self.accept_injection(state, injection).await?;
						}
						self.persist_conversation(&state.messages).await?;
						return Err(AgentError::Internal(format!(
							"Soft tool requirement '{}' was not satisfied after \
							 {limit} forced turns; aborting to avoid an unbounded force loop.",
							requirement.tool_name
						)));
					}
					let notice = format!(
						"Not executed: call the `{}` tool to resolve the pending action before using other tools.",
						requirement.tool_name
					);
					let mut results = Vec::with_capacity(assistant.tool_calls.len());
					for call in &assistant.tool_calls {
						if let Some(events_sink) = events.as_ref() {
							let _ = events_sink
								.send(AgentEvent::ToolStart {
									id: call.id.clone(),
									name: call.name.clone(),
									arguments: call.arguments.clone(),
								})
								.await;
							let _ = events_sink
								.send(AgentEvent::ToolEnd {
									id: call.id.clone(),
									name: call.name.clone(),
									result: notice.clone(),
									is_error: true,
									images: Vec::new(),
									details: None,
								})
								.await;
						}
						let result = ToolResult {
							tool_call_id: call.id.clone(),
							content: notice.clone(),
							is_error: true,
							terminate: false,
							details: None,
						};
						state.messages.push(Message::tool_with_status(
							&result.tool_call_id,
							&call.name,
							&result.content,
							true,
						));
						results.push(result);
					}
					soft.force_next = true;
					soft.escalations += 1;
					// The ack must exist before `TurnEnd` is published: the consumer
					// takes it while handling that event and the loop would wait
					// forever on a registration that came later. The boundary already
					// counts the injections journaled below, in this same block.
					let turn_injections = drain_turn_steering(
						&self.held_steering,
						pending_injections,
						self.steering_mode,
					);
					let ack_rx =
						self.begin_turn_ack(turn_start, state.messages.len() + turn_injections.len());
					if let Some(events_sink) = events.as_ref() {
						let _ = events_sink
							.send(AgentEvent::TurnEnd {
								message: assistant.clone(),
								tool_results: results.clone(),
								status: assistant_status(&assistant, true),
							})
							.await;
					}
					// After `TurnEnd`, for the same reason as the end-turn path: the
					// assistant/tool tail is journaled first, the injected user chains
					// behind it.
					self.persist_conversation(&state.messages).await?;
					for injection in turn_injections {
						announce_user_steer(&events, &injection.parts).await;
						self.accept_injection(state, injection).await?;
					}
					let decision = self.await_turn_ack(ack_rx, &cancellation_token).await;
					let TurnAckDecision {
						rewrite,
						warning,
						continue_turn: _,
						guidance,
						scrub_custom_type,
						provider,
						context_limit: replacement_context_limit,
						tool_selection: replacement_tools,
					} = decision;
					if self.apply_turn_rewrite(&mut state.messages, rewrite, warning) {
						self.resync_conversation(&state.messages).await?;
					}
					self.apply_turn_tools(replacement_tools);
					if apply_turn_boundary(
						&mut state.messages,
						&mut active_provider,
						&mut context_limit,
						guidance,
						scrub_custom_type,
						provider,
						replacement_context_limit,
					) {
						self.resync_conversation(&state.messages).await?;
					}
					turn_results.push(TurnResult {
						message: assistant,
						tool_results: results,
						is_completed: false,
					});
					continue;
				}
			}

			// A `length` truncation cannot be replayed: the trailing tool_use
			// arguments may be incomplete. Pair each call with a synthetic
			// skipped result and re-sample, exactly like TS `agent-loop.ts`.
			if assistant.stop_reason == Some(StopReason::Length) && !assistant.tool_calls.is_empty() {
				let results = pair_skipped_tool_calls(
					&assistant,
					"length",
					None,
					events.as_ref(),
					&mut state.messages,
				)
				.await;
				// Synthetic results answer the assistant's calls; persist them so a
				// reopen does not reconstruct the turn as a dangling call.
				self.persist_conversation(&state.messages).await?;
				let turn_injections = drain_turn_steering(
					&self.held_steering,
					pending_injections,
					self.steering_mode,
				);
				let ack_rx =
					self.begin_turn_ack(turn_start, state.messages.len() + turn_injections.len());
				if let Some(events_sink) = events.as_ref() {
					let _ = events_sink
						.send(AgentEvent::TurnEnd {
							message: assistant.clone(),
							tool_results: results.clone(),
							status: assistant_status(&assistant, true),
						})
						.await;
				}
				for injection in turn_injections {
					announce_user_steer(&events, &injection.parts).await;
					self.accept_injection(state, injection).await?;
				}
				let decision = self.await_turn_ack(ack_rx, &cancellation_token).await;
				let TurnAckDecision {
					rewrite,
					warning,
					continue_turn: _,
					guidance,
					scrub_custom_type,
					provider,
					context_limit: replacement_context_limit,
					tool_selection: replacement_tools,
				} = decision;
				if self.apply_turn_rewrite(&mut state.messages, rewrite, warning) {
					self.resync_conversation(&state.messages).await?;
				}
				self.apply_turn_tools(replacement_tools);
				if apply_turn_boundary(
					&mut state.messages,
					&mut active_provider,
					&mut context_limit,
					guidance,
					scrub_custom_type,
					provider,
					replacement_context_limit,
				) {
					self.resync_conversation(&state.messages).await?;
				}
				turn_results.push(TurnResult {
					message: assistant,
					tool_results: results,
					is_completed: false,
				});
				continue;
			}

			if assistant.tool_calls.is_empty() {
				// The model tried to stop, but a hook requires another turn. The
				// blocked assistant message is still a finished turn: it goes
				// through the normal `TurnAck` handshake below, then the feedback
				// message continues the dialog.
				let mut stop_feedback = None;
				if !stop_hook_active
					&& !cancellation_token.is_cancelled()
					&& let Some(hooks) = &self.hooks
					&& let Some(reason) = hooks.stop(false).await.blocked
				{
					stop_hook_active = true;
					stop_feedback = Some(reason);
				}
				// Register the ack before publishing `TurnEnd` (the consumer takes
				// it there), and count the injections this block journals next so
				// the boundary is final when the host sees it.
				let turn_injections = drain_turn_steering(
					&self.held_steering,
					pending_injections,
					self.steering_mode,
				);
				let ack_rx =
					self.begin_turn_ack(turn_start, state.messages.len() + turn_injections.len());
				// The assistant entry reaches the journal through `TurnEnd`, so it
				// is emitted before the injected users: an accepted steering message
				// must chain after the message it interrupted, not before it.
				if let Some(events_sink) = events.as_ref() {
					let _ = events_sink
						.send(AgentEvent::TurnEnd {
							message: assistant.clone(),
							tool_results: Vec::new(),
							status: assistant_status(&assistant, false),
						})
						.await;
				}
				for injection in turn_injections {
					announce_user_steer(&events, &injection.parts).await;
					self.accept_injection(state, injection).await?;
				}
				self.persist_conversation(&state.messages).await?;
				let decision = self.await_turn_ack(ack_rx, &cancellation_token).await;
				// A turn-end rewrite replaces the live conversation; inject the
				// Stop feedback after it so the continuation actually sees it.
				let stop_feedback = stop_feedback.filter(|_| !cancellation_token.is_cancelled());
				let TurnAckDecision {
					rewrite,
					warning,
					continue_turn,
					guidance,
					scrub_custom_type,
					provider,
					context_limit: replacement_context_limit,
					tool_selection: replacement_tools,
				} = decision;
				let mut continue_turn = continue_turn;
				let rewrote = self.apply_turn_rewrite(&mut state.messages, rewrite, warning);
				continue_turn |= rewrote;
				if rewrote {
					self.resync_conversation(&state.messages).await?;
				}
				self.apply_turn_tools(replacement_tools);
				if apply_turn_boundary(
					&mut state.messages,
					&mut active_provider,
					&mut context_limit,
					guidance,
					scrub_custom_type,
					provider,
					replacement_context_limit,
				) {
					self.resync_conversation(&state.messages).await?;
				}
				let stop_blocked = stop_feedback.is_some();
				if let Some(reason) = stop_feedback {
					let feedback = format!("Stop hook feedback: {reason}");
					// Host mirrors append `UserSteer` parts to their non-durable
					// history, so the injected feedback survives the next turn.
					announce_user_steer(&events, &[ContentPart::text(feedback.clone())]).await;
					state.messages.push(Message::user(feedback));
					self.persist_conversation(&state.messages).await?;
				}
				turn_results.push(TurnResult {
					message: assistant,
					tool_results: Vec::new(),
					is_completed: !continue_turn && !stop_blocked,
				});
				if (continue_turn || stop_blocked) && !cancellation_token.is_cancelled() {
					continue;
				}
				return Ok(turn_results);
			}

			if let Some(events_sink) = events.as_ref() {
				for call in &assistant.tool_calls {
					let _ = events_sink
						.send(AgentEvent::ToolStart {
							id: call.id.clone(),
							name: call.name.clone(),
							arguments: call.arguments.clone(),
						})
						.await;
				}
			}

			let mut outcome = self
				.run_tools(&assistant.tool_calls, &ctx, &cancellation_token, steering_rx.as_deref_mut())
				.await;
			let image_parts = tool_image_parts(&mut outcome.results);

			if let Some(events_sink) = events.as_ref() {
				let tool_names: std::collections::HashMap<&str, &str> = assistant
					.tool_calls
					.iter()
					.map(|c| (c.id.as_str(), c.name.as_str()))
					.collect();
				for result in &outcome.results {
					let name = tool_names
						.get(result.tool_call_id.as_str())
						.copied()
						.unwrap_or("tool");
					let _ = events_sink
						.send(AgentEvent::ToolEnd {
							id: result.tool_call_id.clone(),
							name: name.to_string(),
							result: result.content.clone(),
							is_error: result.is_error,
							images: image_parts
								.get(&result.tool_call_id)
								.cloned()
								.unwrap_or_default(),
							details: result.details.clone(),
						})
						.await;
				}
			}

			// A batch may carry several durability failures: an unknown outcome
			// outranks a clean admission/finish failure in any call order, because
			// the write may have committed.
			let durability_unknown = outcome.results.iter().find_map(|result| {
				let code = durability_code(result)?;
				(code == DURABILITY_UNKNOWN_OUTCOME_CODE)
					.then(|| (code.to_string(), result.content.clone()))
			});
			let durability_failure = durability_unknown.or_else(|| {
				outcome.results.iter().find_map(|result| {
					let code = durability_code(result)?;
					if code == DURABILITY_FAILURE_CODE || code == DURABILITY_ADMISSION_FAILURE_CODE {
						Some((code.to_string(), result.content.clone()))
					} else {
						None
					}
				})
			});

			let tool_names: std::collections::HashMap<&str, &str> = assistant
				.tool_calls
				.iter()
				.map(|c| (c.id.as_str(), c.name.as_str()))
				.collect();
			for result in &outcome.results {
				let code = durability_code(result);
				if code == Some(DURABILITY_FAILURE_CODE)
					|| code == Some(DURABILITY_UNKNOWN_OUTCOME_CODE)
				{
					// Post-effect or unknown-outcome durability failure: the effect
					// may have run, or the write may have committed unseen. Never
					// store a synthetic toolResult; the unresolved intent in the
					// store must remain unmasked.
					continue;
				}
				let name = tool_names
					.get(result.tool_call_id.as_str())
					.copied()
					.unwrap_or("tool");
				match image_parts.get(&result.tool_call_id) {
					Some(parts) => state.messages.push(Message::tool_with_status_and_parts(
						&result.tool_call_id,
						name,
						&result.content,
						parts.clone(),
						result.is_error,
					)),
					None => state.messages.push(Message::tool_with_status(
						&result.tool_call_id,
						name,
						&result.content,
						result.is_error,
					)),
				}
			}

			if let Some((code, error)) = durability_failure {
				// Stop before another model request or next tool effect.
				// For admission failure, the safe not-started toolResult was pushed
				// and is persisted here so resume does not see a dangling call.
				// For a failure or unknown outcome, only completed tools were pushed.
				let unknown = code == DURABILITY_UNKNOWN_OUTCOME_CODE;
				if let Err(AgentError::DurableUnknownOutcome(persist_error)) =
					self.persist_conversation(&state.messages).await
				{
					// The final conversation flush may itself have committed unseen;
					// never downgrade that to the clean tool failure.
					return Err(AgentError::DurableUnknownOutcome(format!(
						"{error}; conversation write outcome unknown: {persist_error}"
					)));
				}
				if unknown {
					return Err(AgentError::DurableUnknownOutcome(error));
				}
				return Err(AgentError::Durable(error));
			}
			// A tool may cancel the turn itself (interactive `ask` cancel/abort).
			// TS ToolAbortError interrupts the whole turn; never issue another
			// provider request merely because the tool returned an Aborted result.
			let cancelled = outcome.interrupted || cancellation_token.is_cancelled();
			if cancelled {
				assistant = interrupted_message(assistant, outcome.interrupt_reason.clone());
				state.messages[turn_start] = assistant.clone();
				// The message keeps its completed provider reason (tool_use/stop)
				// so replay can pair the persisted tool results; the durable turn
				// itself terminated aborted and must be amended as such.
				self
					.finish_turn("aborted", assistant.error_message.as_deref())
					.await?;
			}
			let status = if cancelled {
				TurnStatus::Aborted
			} else {
				assistant_status(&assistant, true)
			};

			// Ack first (the consumer takes it on `TurnEnd`), with the boundary
			// already counting the injections journaled right after it.
			// Stream leftovers already sit at the front of held_steering; tool-batch
			// arrivals append to the back so FIFO stays [stream…][tools…].
			enqueue_held(
				&self.held_steering,
				pending_injections.into_iter().chain(outcome.injections),
			);
			let turn_injections = release_held(&self.held_steering, self.steering_mode);
			let injection_count = turn_injections.len();
			let ack_rx = self.begin_turn_ack(turn_start, state.messages.len() + injection_count);
			// Injected messages land after the tool responses and after the turn
			// tail is journaled, so the history stays valid and the accepted user
			// chains behind the messages it interrupted.
			for injection in turn_injections {
				announce_user_steer(&events, &injection.parts).await;
				self.accept_injection(state, injection).await?;
			}
			// Accepted steering is a user message; make it durable before the
			// owner is acked and before `TurnEnd` publishes, so a host reload at
			// that boundary sees the injected rows.
			self.persist_conversation(&state.messages).await?;
			if let Some(events_sink) = events.as_ref() {
				let _ = events_sink
					.send(AgentEvent::TurnEnd {
						message: assistant.clone(),
						tool_results: outcome.results.clone(),
						status,
					})
					.await;
			}
			let decision = self.await_turn_ack(ack_rx, &cancellation_token).await;
			let TurnAckDecision {
				rewrite,
				warning,
				continue_turn: _,
				guidance,
				scrub_custom_type,
				provider,
				context_limit: replacement_context_limit,
				tool_selection: replacement_tools,
			} = decision;
			if self.apply_turn_rewrite(&mut state.messages, rewrite, warning) {
				self.resync_conversation(&state.messages).await?;
			}
			self.apply_turn_tools(replacement_tools);
			if apply_turn_boundary(
				&mut state.messages,
				&mut active_provider,
				&mut context_limit,
				guidance,
				scrub_custom_type,
				provider,
				replacement_context_limit,
			) {
				self.resync_conversation(&state.messages).await?;
			}

			let should_terminate = outcome.results.iter().any(|r| r.terminate);

			turn_results.push(TurnResult {
				message: assistant,
				tool_results: outcome.results,
				is_completed: should_terminate,
			});

			if cancelled {
				cancellation_token.cancel();
				return Err(interrupt_error(outcome.interrupt_reason));
			}

			if should_terminate {
				return Ok(turn_results);
			}
		}

		Err(AgentError::MaxTurnsExceeded(self.config.max_turns))
	}

	/// Execute one tool batch, honouring steering while it runs.
	///
	/// Results come back in call order, one per call: a call that produced no
	/// result (interrupted batch) gets a synthetic one so history never has an
	/// orphan `tool_call`.
	async fn run_tools(
		&self,
		calls: &[ToolCall],
		ctx: &AgentContext,
		cancellation_token: &CancellationToken,
		mut steering_rx: Option<&mut mpsc::Receiver<SteeringEvent>>,
	) -> BatchOutcome {
		let execute = self.scheduler.execute_batch(calls, ctx);
		tokio::pin!(execute);

		let mut outcome = BatchOutcome {
			results: Vec::new(),
			injections: Vec::new(),
			interrupted: false,
			interrupt_reason: None,
		};
		let mut finished = false;
		let mut rx_open = steering_rx.is_some();

		while !finished {
			match steering_rx.as_deref_mut() {
				Some(rx) if rx_open => {
					tokio::select! {
						biased;
						event = rx.recv() => match event {
							Some(SteeringEvent::InjectMessage { parts, delivery_id }) => {
								enqueue_held(
								&self.held_steering,
								[SteeringInjection { parts, delivery_id }],
							);
							},
							Some(SteeringEvent::Interrupt) => outcome.interrupted = true,
							Some(SteeringEvent::InterruptWithReason(reason)) => {
								outcome.interrupted = true;
								outcome.interrupt_reason.get_or_insert(reason);
							},
							None => rx_open = false,
						},
						batch = execute.as_mut() => {
							outcome.results = batch;
							finished = true;
						},
					}
				},
				_ => {
					outcome.results = execute.as_mut().await;
					finished = true;
				},
			}

			if outcome.interrupted && !finished {
				// Abort in-flight work, then collect whatever the tools reported.
				cancellation_token.cancel();
				outcome.results = execute.as_mut().await;
				finished = true;
			}
		}

		let mut ordered = Vec::with_capacity(calls.len());
		// A cancelled batch never produced these results; the synthetic row is
		// the durable record of the cancellation, so it carries the supervisor's
		// reason (`max time exceeded`) instead of the generic user label.
		let interrupt_text = outcome
			.interrupt_reason
			.as_deref()
			.unwrap_or(INTERRUPTED_TOOL_RESULT);
		for call in calls {
			match outcome
				.results
				.iter()
				.find(|result| result.tool_call_id == call.id)
			{
				Some(result) => ordered.push(result.clone()),
				None => ordered.push(ToolResult {
					tool_call_id: call.id.clone(),
					content: interrupt_text.to_string(),
					is_error: true,
					terminate: false,
					details: None,
				}),
			}
		}
		outcome.results = ordered;
		outcome
	}

	/// Stamp the provider's configured source route on a produced message.
	///
	/// Signed/redacted reasoning is only replayable to the provider/model that
	/// issued it, so the route must travel with the message instead of being
	/// inferred later from a session default. The provider is the dialog-local
	/// active one, not necessarily the one the loop was constructed with.

	fn with_source(provider: &Arc<dyn ModelProvider>, mut message: Message) -> Message {
		if message.api.is_none() {
			message.api = provider.api().map(str::to_string);
		}
		if message.provider.is_none() {
			message.provider = provider.provider().map(str::to_string);
		}
		if message.model.is_none() {
			message.model = provider.model().map(str::to_string);
		}
		message
	}

	/// Terminal assistant message for `attempt`: sourced like
	/// [`Self::with_source`] plus the stream-attempt marker, so the durable
	/// store can clear exactly the draft this stream wrote. Every return
	/// path of `next_assistant` builds its terminal through here; mirror
	/// writes elsewhere carry no marker and never clear.
	fn terminal_message(
		provider: &Arc<dyn ModelProvider>,
		message: Message,
		attempt: &str,
	) -> Message {
		let mut message = Self::with_source(provider, message);
		message.stream_attempt = Some(attempt.to_string());
		message
	}
	/// Flush snapshot text as a branch-scoped durable draft.
	///
	/// Returns `Some(outcome)` when the flush itself failed and the turn must
	/// end: the caller returns it directly. `None` means the draft is fresh
	/// (or there is no durable boundary / nothing to write yet). The draft
	/// carries text only, never tool calls; completion clears it atomically.
	async fn flush_stream_draft_text(
		&self,
		text: &str,
		attempt: &str,
		provider: &Arc<dyn ModelProvider>,
	) -> Option<Result<Message, NextAssistantError>> {
		let durable = self.durable.as_ref()?;
		if text.is_empty() {
			return None;
		}
		if let Err(err) = durable.persist_partial_assistant(text, attempt).await {
			let partial = Self::terminal_message(provider, Message::assistant(text), &attempt);
			let status = TurnStatus::Error(err.to_string());
			return Some(Err(NextAssistantError::Failed {
				error: AgentError::from(err),
				terminal: Some((partial, status)),
			}));
		}
		None
	}

	/// Ask the provider for one assistant turn.
	///
	/// With an event sink the turn is streamed, so text reaches the consumer
	/// before the turn finishes; without one it is a single completion request
	/// and nothing but the final message is produced.
	async fn next_assistant(
		&self,
		provider: &Arc<dyn ModelProvider>,
		messages: &[Message],
		schemas: &[serde_json::Value],
		tool_choice: &ToolChoice,
		events: Option<&mpsc::Sender<AgentEvent>>,
		cancellation_token: &CancellationToken,
		mut steering_rx: Option<&mut mpsc::Receiver<SteeringEvent>>,
		injections: &mut Vec<SteeringInjection>,
	) -> Result<Message, NextAssistantError> {
		// Stream attempt identity (`{boot_nanos}-{counter}`): flushes carry
		// it so the store can tell this stream's draft from a recovered
		// fragment of an older attempt, and the terminal assistant carries
		// it so only the corresponding terminal clears. Boot nanos keep
		// attempts unique across process restarts reusing a branch.
		let attempt = format!(
			"{}-{}",
			self.stream_boot_nanos,
			self
				.stream_attempts
				.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
		);
		if cancellation_token.is_cancelled() {
			return Err(NextAssistantError::interrupted(
				interrupted_message(Message::assistant(""), None),
				None,
			));
		}
		let Some(events) = events else {
			let complete_fut = provider.complete(messages, schemas, tool_choice);
			tokio::pin!(complete_fut);
			loop {
				match steering_rx.as_deref_mut() {
					Some(rx) => {
						tokio::select! {
							biased;
							_ = cancellation_token.cancelled() => return Err(NextAssistantError::interrupted(interrupted_message(Message::assistant(""), None), None)),
							event = rx.recv() => match event {
								Some(event @ (SteeringEvent::Interrupt | SteeringEvent::InterruptWithReason(_))) => {
									cancellation_token.cancel();
									let reason = match event {
										SteeringEvent::InterruptWithReason(reason) => Some(reason),
										_ => None,
									};
									return Err(NextAssistantError::interrupted(
										interrupted_message(Message::assistant(""), reason.clone()),
										reason,
									));
								}
								Some(SteeringEvent::InjectMessage { parts, delivery_id }) => {
									enqueue_held(
									&self.held_steering,
									[SteeringInjection { parts, delivery_id }],
								);
								}
								None => {
									tokio::select! {
										_ = cancellation_token.cancelled() => return Err(NextAssistantError::interrupted(interrupted_message(Message::assistant(""), None), None)),
										res = &mut complete_fut => return Ok(Self::terminal_message(provider, res?, &attempt)),
									}
								}
							},
							res = &mut complete_fut => return Ok(Self::terminal_message(provider, res?, &attempt)),
						}
					},
					None => {
						tokio::select! {
							_ = cancellation_token.cancelled() => return Err(NextAssistantError::interrupted(interrupted_message(Message::assistant(""), None), None)),
							res = &mut complete_fut => return Ok(Self::terminal_message(provider, res?, &attempt)),
						}
					},
				}
			}
		};

		let stream_fut = provider.stream(messages, schemas, tool_choice);
		tokio::pin!(stream_fut);
		let mut stream = loop {
			match steering_rx.as_deref_mut() {
				Some(rx) => {
					tokio::select! {
						biased;
						_ = cancellation_token.cancelled() => {
							let partial = interrupted_message(Message::assistant(""), None);
							return Err(NextAssistantError::interrupted(partial, None));
						},
						event = rx.recv() => match event {
							Some(event @ (SteeringEvent::Interrupt | SteeringEvent::InterruptWithReason(_))) => {
								cancellation_token.cancel();
								let reason = match event {
									SteeringEvent::InterruptWithReason(reason) => Some(reason),
									_ => None,
								};
								let partial = interrupted_message(Message::assistant(""), reason.clone());
								return Err(NextAssistantError::interrupted(partial, reason));
							}
							Some(SteeringEvent::InjectMessage { parts, delivery_id }) => {
								enqueue_held(
									&self.held_steering,
									[SteeringInjection { parts, delivery_id }],
								);
							}
							None => {
								tokio::select! {
									_ = cancellation_token.cancelled() => return Err(NextAssistantError::interrupted(interrupted_message(Message::assistant(""), None), None)),
									res = &mut stream_fut => break res?,
								}
							}
						},
						res = &mut stream_fut => break res?,
					}
				},
				None => {
					tokio::select! {
						_ = cancellation_token.cancelled() => {
							let partial = interrupted_message(Message::assistant(""), None);
							return Err(NextAssistantError::interrupted(partial, None));
						},
						res = &mut stream_fut => break res?,
					}
				},
			}
		};

		let mut assembler = StreamAssembler::new();
		let mut done = false;
		let mut rx_open = steering_rx.is_some();
		// Bounded periodic durability for the in-progress stream. Normalized
		// once so a bad config cannot spam the store or stall recovery.
		let partial_cfg = self.config.stream_partial.normalized();
		let mut chunks_since_flush = 0usize;
		let mut chunks_since_snapshot = 0usize;
		// Memory tier: running text refreshed every `memory_snapshot_chunks`
		// chunks. Flush and interrupt paths read this instead of rebuilding
		// the partial message from the assembler on every use.
		let mut memory_snapshot = String::new();
		// Stall deadline: fires even when neither chunks nor steering events
		// arrive, so the disk draft is at most one interval stale. Reset on
		// every flush; recreated implicitly by re-entering the select.
		let mut idle_flush = Box::pin(tokio::time::sleep(partial_cfg.flush_interval()));

		while !done {
			let next_chunk = match steering_rx.as_deref_mut() {
				Some(rx) if rx_open => {
					tokio::select! {
							biased;
							_ = cancellation_token.cancelled() => {
								// Cancellation still preserves the fragment: flush
								// the latest text, then report the interrupt. A
								// failed flush fails the turn closed with the
								// flush error instead of silently losing text.
								memory_snapshot = assembler.finish_partial().content;
								if let Some(outcome) = self.flush_stream_draft_text(&memory_snapshot, &attempt, provider).await {
									return outcome;
								}
								let partial = interrupted_message(Self::terminal_message(provider, assembler.finish_partial(), &attempt), None);
								return Err(NextAssistantError::interrupted(partial, None));
							},
							event = rx.recv() => match event {
								Some(event @ (SteeringEvent::Interrupt | SteeringEvent::InterruptWithReason(_))) => {
									cancellation_token.cancel();
									let reason = match event {
										SteeringEvent::InterruptWithReason(reason) => Some(reason),
										_ => None,
									};
									memory_snapshot = assembler.finish_partial().content;
									if let Some(outcome) = self.flush_stream_draft_text(&memory_snapshot, &attempt, provider).await {
										return outcome;
									}
									let partial = interrupted_message(
										Self::terminal_message(provider, assembler.finish_partial(), &attempt),
										reason.clone(),
									);
									return Err(NextAssistantError::interrupted(partial, reason));
								}
								Some(SteeringEvent::InjectMessage { parts, delivery_id }) => {
									enqueue_held(
									&self.held_steering,
									[SteeringInjection { parts, delivery_id }],
								);
									continue;
								}
								None => {
									rx_open = false;
									continue;
								}
							},
							chunk = stream.next() => chunk,
							_ = &mut idle_flush => {
								// Stalled stream: refresh the memory snapshot, flush
								// it as the disk draft, and re-arm the deadline.
								// A failed flush fails the turn closed.
								memory_snapshot = assembler.finish_partial().content;
								chunks_since_snapshot = 0;
								if let Some(outcome) = self.flush_stream_draft_text(&memory_snapshot, &attempt, provider).await {
									return outcome;
								}
								chunks_since_flush = 0;
								let deadline = tokio::time::Instant::now() + partial_cfg.flush_interval();
								idle_flush.as_mut().reset(deadline);
								continue;
							},
					}
				},
				_ => {
					tokio::select! {
						_ = cancellation_token.cancelled() => {
							memory_snapshot = assembler.finish_partial().content;
							if let Some(outcome) = self.flush_stream_draft_text(&memory_snapshot, &attempt, provider).await {
								return outcome;
							}
							let partial = interrupted_message(Self::terminal_message(provider, assembler.finish_partial(), &attempt), None);
							return Err(NextAssistantError::interrupted(partial, None));
						},
						chunk = stream.next() => chunk,
						_ = &mut idle_flush => {
							memory_snapshot = assembler.finish_partial().content;
							chunks_since_snapshot = 0;
							if let Some(outcome) = self.flush_stream_draft_text(&memory_snapshot, &attempt, provider).await {
								return outcome;
							}
							chunks_since_flush = 0;
							let deadline = tokio::time::Instant::now() + partial_cfg.flush_interval();
							idle_flush.as_mut().reset(deadline);
							continue;
						},
					}
				},
			};

			let Some(chunk) = next_chunk else {
				break;
			};
			let chunk = match chunk {
				Ok(c) => c,
				Err(err) => {
					// Persist the latest partial before returning: the error
					// ends this stream, so the draft must reflect it. A failed
					// flush fails the turn closed with the flush error.
					memory_snapshot = assembler.finish_partial().content;
					if let Some(outcome) = self
						.flush_stream_draft_text(&memory_snapshot, &attempt, provider)
						.await
					{
						return outcome;
					}
					let partial = Self::terminal_message(provider, assembler.finish_partial(), &attempt);
					let status = TurnStatus::Error(err.to_string());
					return Err(NextAssistantError::Failed {
						error: err.into(),
						terminal: Some((partial, status)),
					});
				},
			};
			// TS `openai-completions.ts:1160-1192` handles a chunk's reasoning
			// before its content, so reasoning-first here keeps block order and
			// `contentIndex` order identical for a chunk that carries both.
			if let Some(delta) = &chunk.reasoning
				&& !delta.is_empty()
			{
				let _ = events
					.send(AgentEvent::ThinkingUpdate { delta: delta.clone() })
					.await;
			}
			if let Some(delta) = &chunk.content
				&& !delta.is_empty()
			{
				let _ = events
					.send(AgentEvent::MessageUpdate { delta: delta.clone() })
					.await;
			}
			done = chunk.is_done;
			if let Err(err) = assembler.push(&chunk) {
				memory_snapshot = assembler.finish_partial().content;
				if let Some(outcome) = self
					.flush_stream_draft_text(&memory_snapshot, &attempt, provider)
					.await
				{
					return outcome;
				}
				let partial = Self::terminal_message(provider, assembler.finish_partial(), &attempt);
				let status = TurnStatus::Error(err.to_string());
				return Err(NextAssistantError::Failed {
					error: err.into(),
					terminal: Some((partial, status)),
				});
			}
			// Memory tier: refresh the snapshot every `memory_snapshot_chunks`
			// chunks so flush and interrupt paths reuse it instead of
			chunks_since_snapshot += 1;
			if chunks_since_snapshot >= partial_cfg.memory_snapshot_chunks {
				memory_snapshot = assembler.finish_partial().content;
				chunks_since_snapshot = 0;
			}
			// Disk tier: flush the branch-scoped draft when the chunk knob
			// fires. The snapshot is refreshed first when dirty, so the disk
			// draft is always latest — independent of the memory cadence (a
			// wide `memory_snapshot_chunks` with `persist_every_chunks = 1`
			// still persists every chunk). The stall timer resets only when
			// text was actually written; an empty no-op leaves the deadline
			// alone so a stalled stream cannot postpone recovery forever. A
			// failed flush fails the turn closed: silent durability loss is
			// worse than an error.
			chunks_since_flush += 1;
			if chunks_since_flush >= partial_cfg.persist_every_chunks {
				if chunks_since_snapshot > 0 {
					memory_snapshot = assembler.finish_partial().content;
					chunks_since_snapshot = 0;
				}
				if !memory_snapshot.is_empty() {
					if let Some(outcome) = self
						.flush_stream_draft_text(&memory_snapshot, &attempt, provider)
						.await
					{
						return outcome;
					}
					chunks_since_flush = 0;
					let deadline = tokio::time::Instant::now() + partial_cfg.flush_interval();
					idle_flush.as_mut().reset(deadline);
				}
			}
			if done {
				break;
			}
		}

		if !done {
			memory_snapshot = assembler.finish_partial().content;
			if let Some(outcome) = self
				.flush_stream_draft_text(&memory_snapshot, &attempt, provider)
				.await
			{
				return outcome;
			}
			let partial = Self::terminal_message(provider, assembler.finish_partial(), &attempt);
			let err_msg = "stream ended before completion".to_string();
			let status = TurnStatus::Error(err_msg.clone());
			return Err(NextAssistantError::Failed {
				error: ProviderError::Protocol(err_msg).into(),
				terminal: Some((partial, status)),
			});
		}
		let partial = Self::terminal_message(provider, assembler.finish_partial(), &attempt);
		let message = match assembler.finish() {
			Ok(message) => Self::terminal_message(provider, message, &attempt),
			Err(err) => {
				if let Some(outcome) = self
					.flush_stream_draft_text(&partial.content, &attempt, provider)
					.await
				{
					return outcome;
				}
				let status = TurnStatus::Error(err.to_string());
				return Err(NextAssistantError::Failed {
					error: err.into(),
					terminal: Some((partial, status)),
				});
			},
		};
		Ok(message)
	}
}

#[cfg(test)]
mod live_cut_tests {
	use super::*;
	use crate::state::ToolCall;

	fn call(id: &str, name: &str) -> ToolCall {
		ToolCall { id: id.to_string(), name: name.to_string(), arguments: serde_json::json!({}) }
	}

	#[test]
	fn unknown_durable_outcome_keeps_its_agent_error_marker() {
		let error = AgentError::from(DurableError::unknown_outcome("writer stopped before replying"));
		assert!(matches!(error, AgentError::DurableUnknownOutcome(_)), "{error}");
		assert!(error.is_durable_unknown_outcome(), "{error}");
		assert!(error.to_string().contains("outcome unknown"), "{error}");

		let clean = AgentError::from(DurableError::new("session store busy"));
		assert!(matches!(clean, AgentError::Durable(_)), "{clean}");
		assert!(!clean.is_durable_unknown_outcome(), "{clean}");
	}

	#[test]
	fn anchor_cuts_after_checkpoint_ignoring_stale_keep() {
		let mut messages = vec![
			Message::system("sys"),
			Message::user("investigate"),
			Message::assistant_with_tools("", vec![call("cp", "checkpoint")]),
			Message::tool_with_status("cp", "checkpoint", "Checkpoint: map it", false),
			Message::user("injected boundary"),
			Message::assistant("steering answer"),
			Message::user("wrap up"),
			Message::assistant_with_tools("", vec![call("rw", "rewind")]),
			Message::tool_with_status("rw", "rewind", "Rewind requested.", false),
		];
		let rewind = InMemoryRewind {
			keep: 7,
			checkpoint_tool_call_id: Some("cp".to_string()),
			summary: "Summary".to_string(),
			report: "Report".to_string(),
		};
		apply_in_memory_cut(&mut messages, &rewind);
		let text = messages
			.iter()
			.map(|message| message.content.as_str())
			.collect::<Vec<_>>()
			.join("\n");
		assert!(text.contains("Checkpoint: map it"));
		assert!(text.contains("Report"));
		assert!(!text.contains("injected"));
		assert!(!text.contains("steering"));
		assert_eq!(messages.last().expect("report").role, Role::System);
	}

	#[test]
	fn missing_anchor_fallback_does_not_split_tool_batch() {
		let mut messages = vec![
			Message::system("sys"),
			Message::user("investigate"),
			Message::assistant_with_tools("", vec![call("a", "read")]),
			Message::tool_with_status("a", "read", "first", false),
			Message::tool_with_status("a", "read", "second", false),
		];
		let rewind = InMemoryRewind {
			keep: 3,
			checkpoint_tool_call_id: Some("compacted-away".to_string()),
			summary: String::new(),
			report: String::new(),
		};
		apply_in_memory_cut(&mut messages, &rewind);
		assert_eq!(messages.len(), 5, "whole tool batch retained");
		assert_eq!(messages[2].tool_calls[0].id, "a");
		assert_eq!(messages[3].tool_call_id.as_deref(), Some("a"));
		assert_eq!(messages[4].tool_call_id.as_deref(), Some("a"));
	}

	#[test]
	fn missing_anchor_fallback_drops_dangling_trailing_call() {
		let mut messages = vec![
			Message::system("sys"),
			Message::user("investigate"),
			Message::assistant_with_tools("", vec![call("x", "read")]),
		];
		let rewind = InMemoryRewind {
			keep: 3,
			checkpoint_tool_call_id: Some("compacted-away".to_string()),
			summary: String::new(),
			report: String::new(),
		};
		apply_in_memory_cut(&mut messages, &rewind);
		assert_eq!(messages.len(), 2);
		assert_eq!(messages.last().expect("user").role, Role::User);
	}

	#[test]
	fn anchored_cut_keeps_sibling_results_of_checkpoint_batch() {
		let mut messages = vec![
			Message::system("sys"),
			Message::user("investigate"),
			Message::assistant_with_tools("", vec![call("cp", "checkpoint"), call("read", "read")]),
			Message::tool_with_status("cp", "checkpoint", "Checkpoint: map it", false),
			Message::tool_with_status("read", "read", "sibling contents", false),
			Message::assistant("secret exploration"),
		];
		let rewind = InMemoryRewind {
			keep: 3,
			checkpoint_tool_call_id: Some("cp".to_string()),
			summary: "Retained summary".to_string(),
			report: "Retained report".to_string(),
		};
		apply_in_memory_cut(&mut messages, &rewind);
		let text = messages
			.iter()
			.map(|message| message.content.as_str())
			.collect::<Vec<_>>()
			.join("\n");
		assert!(text.contains("sibling contents"), "sibling result kept");
		assert!(text.contains("Checkpoint: map it"));
		assert!(!text.contains("secret"), "later exploration cut");
		assert_eq!(messages.last().expect("report").content, "Retained report");
	}

	#[test]
	fn compacted_away_anchor_replaced_from_mirror_in_current_run() {
		// The owner's uncompacted retained branch (mirror after its cut).
		let retained = vec![
			Message::user("investigate"),
			Message::assistant_with_tools("", vec![call("cp", "checkpoint")]),
			Message::tool_with_status("cp", "checkpoint", "Checkpoint: map it", false),
			Message::user("Retained summary"),
			Message::system("Retained report"),
		];
		// Compaction pruned the checkpoint result: no live anchor remains.
		let mut live = vec![
			Message::system("sys"),
			Message::system("[System notice: earlier turns pruned]"),
			Message::user("exploration"),
			Message::assistant("secret exploration"),
		];
		assert!(
			live
				.iter()
				.all(|message| message.tool_call_id.as_deref() != Some("cp"))
		);
		let decision = TurnAckDecision {
			rewrite: Some(TurnRewrite::Replace(retained.clone())),
			..TurnAckDecision::default()
		};
		assert!(apply_turn_decision(&mut live, decision.rewrite, decision.warning));
		assert_eq!(live.first().expect("system").content, "sys");
		let text = live
			.iter()
			.map(|message| message.content.as_str())
			.collect::<Vec<_>>()
			.join("\n");
		assert!(text.contains("Checkpoint: map it"));
		assert!(text.contains("Retained report"));
		assert!(!text.contains("exploration"));
		assert!(!text.contains("secret"));
	}

	#[test]
	fn tool_images_are_validated_and_invalid_payloads_fail_closed() {
		let mut results = vec![
			ToolResult {
				tool_call_id: "ok".to_string(),
				content: "one image".to_string(),
				is_error: false,
				terminate: false,
				details: Some(serde_json::json!({
					"images": [{
						"type": "image",
						"data": "iVBORw0KGgo=",
						"mimeType": "image/png",
					}],
				})),
			},
			ToolResult {
				tool_call_id: "bad".to_string(),
				content: "broken".to_string(),
				is_error: false,
				terminate: false,
				details: Some(serde_json::json!({
					"images": [{ "data": "not base64!!", "mimeType": "image/png" }],
				})),
			},
		];
		let parts = tool_image_parts(&mut results);
		assert_eq!(parts.len(), 1);
		assert_eq!(parts["ok"].len(), 1);
		assert!(parts["ok"][0].is_image());
		assert!(!results[0].is_error);
		assert!(results[1].is_error, "invalid image fails closed");
		assert!(results[1].content.contains("image payload rejected"));
		assert!(!parts.contains_key("bad"));
	}

	#[test]
	fn turn_boundary_scrubs_consumed_guidance_then_injects_and_swaps_provider() {
		let first: Arc<dyn ModelProvider> = Arc::new(
			crate::provider::http::OpenAiCompatibleProvider::new(
				"http://127.0.0.1:9/v1",
				"key",
				"model-a",
			)
			.expect("first provider"),
		);
		let replacement: Arc<dyn ModelProvider> = Arc::new(
			crate::provider::http::OpenAiCompatibleProvider::new(
				"http://127.0.0.1:9/v1",
				"key",
				"model-b",
			)
			.expect("replacement provider"),
		);
		let mut active = Arc::clone(&first);
		let mut context_limit = 100_000;
		let mut messages = vec![
			Message::user("go"),
			Message::guidance("prewalk-plan", "consumed nudge"),
			Message::guidance("prewalk-continue", "keep me"),
		];
		apply_turn_boundary(
			&mut messages,
			&mut active,
			&mut context_limit,
			vec![
				Message::guidance("prewalk-checklist", "checklist"),
				Message::guidance("prewalk-plan", "fresh nudge"),
			],
			Some("prewalk-plan".to_string()),
			Some(Arc::clone(&replacement)),
			Some(32_000),
		);
		assert_eq!(context_limit, 32_000, "replacement budget follows the provider");
		assert!(Arc::ptr_eq(&active, &replacement), "dialog switched provider");
		assert!(!Arc::ptr_eq(&active, &first));
		let identities: Vec<Option<&str>> = messages
			.iter()
			.map(|message| message.custom_type.as_deref())
			.collect();
		assert_eq!(
			identities,
			vec![None, Some("prewalk-continue"), Some("prewalk-checklist"), Some("prewalk-plan")],
			"scrub precedes injection, so a refreshed identity survives"
		);
		assert_eq!(messages.last().expect("fresh nudge").content, "fresh nudge");
	}
}

#[cfg(test)]
mod steering_parts_tests {
	use super::*;

	/// A steering message must reach the model chat with its exact parts: an
	/// image is never flattened to text or dropped at the channel boundary.
	#[test]
	fn injected_message_keeps_text_and_image_parts() {
		let parts = vec![
			ContentPart::text("look at this"),
			ContentPart::image("aW1n", "image/png").expect("valid image part"),
		];
		let (tx, mut rx) = mpsc::channel(4);
		tx.try_send(SteeringEvent::InjectMessage { parts: parts.clone(), delivery_id: None })
			.expect("steering channel must accept a message");
		let steering = Steering::drain(&mut rx);
		assert!(!steering.interrupted, "an injected message is not an interrupt");
		assert_eq!(steering.injections.len(), 1);
		assert_eq!(steering.injections[0].parts, parts);
		let injected = steering
			.injections
			.into_iter()
			.next()
			.expect("one injection");
		let message = Message::user_with_parts(injected.parts);
		assert_eq!(message.parts, parts);
		assert!(message.has_image(), "steering image must survive into the chat");
	}

	/// A reason that arrives through `absorb` is the source of the aborted
	/// turn's label and the surfaced error; a later interrupt must not replace
	/// the first terminal cause.
	#[test]
	fn all_mode_drains_mid_stream_injection_on_text_only_exit() {
		// Mid-stream InjectMessage only enqueues on held_steering. The text-only
		// (no-tool) terminal path must drain via drain_turn_steering(All) so the
		// injection is processed and held_steering ends empty — matching pre-change
		// pending_injections behavior under the default SteeringMode::All.
		let held: Mutex<VecDeque<SteeringInjection>> = Mutex::new(VecDeque::new());
		enqueue_held(
			&held,
			[SteeringInjection {
				parts: vec![ContentPart::text("steer mid-stream")],
				delivery_id: None,
			}],
		);
		assert_eq!(held.lock().expect("lock").len(), 1);

		// Empty pending_injections (as next_assistant now leaves it) + All mode.
		let released = drain_turn_steering(&held, Vec::new(), SteeringMode::All);
		assert_eq!(released.len(), 1);
		match &released[0].parts[0] {
			ContentPart::Text { text } => assert_eq!(text, "steer mid-stream"),
			other => panic!("expected text part, got {other:?}"),
		}
		assert!(
			held.lock().expect("lock").is_empty(),
			"All mode must leave held_steering empty after text-only exit"
		);
	}

	#[test]
	fn one_at_a_time_fifo_preserves_stream_then_tool_order() {
		let held: Mutex<VecDeque<SteeringInjection>> = Mutex::new(VecDeque::new());
		let label = |name: &str| SteeringInjection {
			parts: vec![ContentPart::text(name)],
			delivery_id: None,
		};
		let text_of = |injection: &SteeringInjection| match &injection.parts[0] {
			ContentPart::Text { text } => text.clone(),
			other => panic!("expected text part, got {other:?}"),
		};

		// Stream phase enqueues [A, B] to the back.
		enqueue_held(&held, [label("A"), label("B")]);
		// Tool phase appends [C, D] behind them → FIFO [A, B, C, D].
		enqueue_held(&held, [label("C"), label("D")]);
		// Turn-end OneAtATime releases A; leftovers stay B, C, D.
		let first = release_held(&held, SteeringMode::OneAtATime);
		assert_eq!(first.len(), 1);
		assert_eq!(text_of(&first[0]), "A");

		let mut order = Vec::new();
		for _ in 0..3 {
			let next = release_held(&held, SteeringMode::OneAtATime);
			assert_eq!(next.len(), 1);
			order.push(text_of(&next[0]));
		}
		assert_eq!(order, ["B", "C", "D"]);
		assert!(held.lock().expect("lock").is_empty());
	}

	#[test]
	fn absorb_keeps_the_first_interrupt_reason() {
		let mut steering = Steering::default();
		steering.absorb(SteeringEvent::Interrupt);
		steering.absorb(SteeringEvent::InterruptWithReason("max time exceeded".to_string()));
		steering.absorb(SteeringEvent::InterruptWithReason("late duplicate".to_string()));
		assert!(steering.interrupted);
		assert_eq!(steering.reason.as_deref(), Some("max time exceeded"));
	}
}

#[cfg(test)]
mod tests_overflow_ladder {
	use super::overflow_force_budget;

	#[test]
	fn forced_budget_is_strictly_smaller_than_the_estimate() {
		assert_eq!(overflow_force_budget(200_000, 100_000), 75_000);
		assert!(overflow_force_budget(200_000, 100_000) < 100_000);
	}

	#[test]
	fn tiny_windows_keep_a_positive_budget() {
		assert_eq!(overflow_force_budget(1, 10), 1);
		assert_eq!(overflow_force_budget(0, 0), 1);
		// Never equal to the window: the retry must target something smaller.
		assert!(overflow_force_budget(4, 100_000) < 4);
	}
}
