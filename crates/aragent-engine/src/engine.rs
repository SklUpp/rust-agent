use std::{
	collections::{HashMap, HashSet},
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

pub use crate::compaction::{COMPACTION_KEEP_RECENT_TOKENS, COMPACTION_THRESHOLD_PERCENT};
pub(crate) use crate::session_actor::SessionActor;
use crate::{
	args::*,
	context_build::*,
	diff::*,
	domain::{
		AgentEvent, ApiError, AskAnswer, AskQuestion, AssistantMessageData, ContextUsage, ErrorCode,
		EventKind, HistoryEntry, JournalEvent, Message, MessageRole, ModelDelta, ModelRequest,
		ModelUsage, Result, SessionSnapshot, ToolCall, ToolResultData, TurnFinishedData, TurnStatus,
		UserMessageData, now_ms, unique_id, validate_session_id,
	},
	edit_core::EditMode,
	hooks::{
		AfterToolCall, BeforeModelCall, BeforeToolCall, HookDecision, HookPipeline, ToolResultEvent,
		TurnEndEvent, TurnStartEvent,
	},
	policy::PolicyAction,
	ports::{
		ARTIFACT_SCHEME, ApprovalDecision, ApprovalPort, ApprovalPrompt, ArtifactStore,
		ArtifactUrlHandler, AskOutcome, AskPort, AskPrompt, CancelSignal, CheckpointRef,
		DEFAULT_SNAPSHOT_CAP_BYTES, DeltaCallback, EvalKernelPort, EventSink, FileSearch, GitPort,
		GrepRequest, InternalUrlHandler, InternalUrlRouter, MemoryPort, ModelGateway, OpenedSession,
		Policy, PromptRecord, SessionLog, SessionWriter, Shell, ShellProgressCallback,
		SkillUrlHandler, SnapshotStore, ToolConcurrency, ToolExecution, ToolLimits, ToolRegistry,
		UnavailableArtifactStore, UnavailableAskPort, UnavailableGitPort, UnavailableMemoryPort,
		UnavailableWebFetchPort, UnavailableWebSearchPort, ValidatedCall, WebFetchPort,
		WebSearchPort, WebSearchRequest, Workspace, WorkspaceBundle, WorkspaceResolver,
		ensure_known_tool, history_snapshot_from_events, stable_text_hash,
	},
	protocol::{
		ApprovalRespondParams, AskRespondParams, EmptyResult, ModelsListResult, QueueDropParams,
		QueueDropResult, QueueEntryResult, QueueListParams, QueueListResult, SessionCreateParams,
		SessionDeleteParams, SessionDeleteResult, SessionForkParams, SessionListResult,
		SessionOpenParams, SessionRenameParams, SessionRenameResult, SessionResult,
		SessionRewindParams, SessionRewindResult, SessionStatusParams, SessionStatusResult,
		TurnCancelParams, TurnPromptParams, TurnPromptResult, invalid_method, parse_params,
		result_value,
	},
	todo::*,
	tools::{SubagentSemaphorePolicy, parse_ask_questions, prepare_call_with},
	turn_loop::{BatchOutcome, TurnState},
};
/// Tunables shared by the engine and host adapters.
#[derive(Debug, Clone)]
pub struct EngineConfig {
	pub max_steps: usize,
	pub stream_retries: u32,
	pub max_output_bytes: usize,
	pub max_text_bytes: usize,
	pub default_workspace: String,
	pub system_prompt: String,
	pub append_system_prompt: Option<String>,
	pub context_files: bool,
	/// Context percent (last assistant usage vs model window) at or above
	/// which history is compacted. 85% mirrors OMP TS
	/// `effectiveReserveTokens` = max(15%·window, 16384)
	/// (~/omp-work/packages/agent/src/compaction/compaction.ts:307-308;
	/// prompt-token accounting `calculatePromptTokens` at :256-260):
	/// compact when the prompt would leave less than the 15% reserve.
	pub compaction_threshold_percent: u32,
	/// Estimated tokens of recent history kept verbatim across a
	/// compaction (OMP TS default `keepRecentTokens: 20000`,
	/// compaction.ts:214). Clamped to a quarter of the model window at
	/// trigger time so the kept tail fits under the threshold.
	pub compaction_keep_recent_tokens: u64,
	/// Model used for compaction summarization instead of the turn's
	/// model when set (cheaper/faster summarizer); `None` (default)
	/// falls back to the current turn model. Empty strings also fall
	/// back, so a blank host setting never invents a model id.
	pub fast_model: Option<String>,
	/// Edit mode for the `edit` tool (`Replace` by default; see
	/// `edit_core::EditMode`). Explicit setting only: the engine
	/// never routes modes by model and never falls back silently.
	pub edit_mode: EditMode,
	/// Require hashline edits to target lines recorded as seen
	/// in the session's [`crate::ports::SnapshotStore`] (recorded
	/// by the read/edit tools). Default `false`; when `true`,
	/// hashline editing fails closed for unrecorded lines.
	pub enforce_seen_lines: bool,
	/// Byte cap for the session's hashline snapshot store (default
	/// [`DEFAULT_SNAPSHOT_CAP_BYTES`] = 8 MiB, the low-RAM profile;
	/// hosts on 8+ GB devices raise this to 24 MiB).
	pub snapshot_cap_bytes: usize,
	/// Max consecutive read-only tool calls in flight in one shared
	/// run: hosts pick by footprint tier (2 on low-RAM devices,
	/// 4 on high-RAM). Clamped to 1..=8 at use.
	pub max_concurrent_read_only_tools: usize,
	/// Maximum subagent spawn nesting depth (PLAN C.4 `MAX_SPAWN_DEPTH`).
	/// A child at this depth never receives `task` in its registry subset.
	pub max_spawn_depth: u32,
	/// Maximum concurrently running subagents; overflow behavior follows
	/// [`Self::subagent_semaphore_policy`].
	pub max_concurrent_subagents: usize,
	/// Overflow policy for [`Self::max_concurrent_subagents`]: `Reject`
	/// fails fast (low-RAM Android default), `Queue` waits for a slot.
	pub subagent_semaphore_policy: SubagentSemaphorePolicy,
}

impl Default for EngineConfig {
	fn default() -> Self {
		Self {
			max_steps: 50,
			stream_retries: 2,
			max_output_bytes: 262_144,
			max_text_bytes: 1_048_576,
			default_workspace: "default".to_string(),
			system_prompt: include_str!("../prompts/system.md").to_string(),
			append_system_prompt: None,
			context_files: true,
			compaction_threshold_percent: COMPACTION_THRESHOLD_PERCENT,
			compaction_keep_recent_tokens: COMPACTION_KEEP_RECENT_TOKENS,
			edit_mode: EditMode::Replace,
			enforce_seen_lines: false,
			snapshot_cap_bytes: DEFAULT_SNAPSHOT_CAP_BYTES,
			max_concurrent_read_only_tools: MAX_CONCURRENT_READ_ONLY_TOOLS,
			max_spawn_depth: crate::tools::MAX_SPAWN_DEPTH,
			max_concurrent_subagents: crate::tools::DEFAULT_MAX_CONCURRENT_SUBAGENTS,
			subagent_semaphore_policy: SubagentSemaphorePolicy::Reject,
			fast_model: None,
		}
	}
}

impl EngineConfig {
	#[must_use]
	pub fn tool_limits(&self) -> ToolLimits {
		ToolLimits::new(self.max_output_bytes, self.max_text_bytes)
	}
}

pub(crate) type CancelSlot = Arc<Mutex<Option<watch::Sender<bool>>>>;

pub(crate) const SHUTDOWN_TURN_GRACE: Duration = Duration::from_secs(1);

/// Upper bound for one `session.status` actor probe (channel send +
/// reply await). The actor answers `Status` promptly from both its
/// idle loop and its mid-turn select, so this fires only on a wedged
/// actor; bounding it keeps the RPC — and the Android Binder call
/// carrying it — finite. The timeout shape (matched, not active) is
/// inconclusive for callers, never an idle confirmation.
pub(crate) const SESSION_STATUS_TIMEOUT: Duration = Duration::from_secs(2);

/// Minimum spacing between live `tool.update` events for one running
/// tool. OMP TS coalesces live tool-block repaints to its spinner-glyph
/// cadence (80ms, `tool-execution.ts:266` `SPINNER_RENDER_INTERVAL_MS`);
/// 100ms here matches the Android poll interval. Chunks inside the
/// window coalesce into the next update instead of flooding the event
/// channel (and recomposing the card) per pipe read.
pub(crate) const TOOL_UPDATE_MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Force-emit threshold for tool progress: a fast producer cannot grow
/// the coalesced buffer without bound between timed emits.
pub(crate) const TOOL_UPDATE_CAP: usize = 64 * 1024;

/// Max not-yet-journaled steers/follow-ups queued behind the running
/// (or just-finished) turn in `pending_followups`. Beyond the cap the
/// newest submission is rejected (queued ones are kept, FIFO intact).
pub(crate) const MAX_PENDING_FOLLOWUPS: usize = 8;

/// Max consecutive read-only tool calls from one assistant step executed
/// concurrently (bounded in-flight window in
/// `execute_read_only_run_concurrent`).
const MAX_CONCURRENT_READ_ONLY_TOOLS: usize = 4;
/// Eval timeout bounds (OMP eval.ts:97), shared with `args`.
pub(crate) const DEFAULT_EVAL_TIMEOUT_SECS: usize = 30;
pub(crate) const MAX_EVAL_TIMEOUT_SECS: usize = 3600;

pub(crate) fn signal_cancel(cancel_slot: &CancelSlot) {
	if let Some(cancel) = cancel_slot
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.as_ref()
	{
		let _ = cancel.send(true);
	}
}

/// Read-only actor liveness snapshot (`session.status`): answered
/// by whichever loop currently owns the actor, never disturbing
/// the turn, queue, journal, or cancel state.
#[derive(Debug, Clone)]
pub(crate) struct SessionStatusView {
	pub(crate) running: bool,
	pub(crate) turn_id: Option<String>,
}

/// One bounded `session.status` probe against a matched actor:
/// `Some(view)` only when the actor answered within `timeout`.
/// Send failure, a dropped reply, and timeout all collapse to
/// `None`, which the caller maps to matched-but-not-active — never
/// a falsely active/idle answer.
pub(crate) async fn status_view_with_timeout(
	tx: &mpsc::Sender<ActorCommand>,
	timeout: Duration,
) -> Option<SessionStatusView> {
	let (reply_tx, reply_rx) = oneshot::channel();
	let probe = async {
		tx.send(ActorCommand::Status { reply: reply_tx })
			.await
			.ok()?;
		reply_rx.await.ok()
	};
	tokio::time::timeout(timeout, probe).await.ok().flatten()
}

pub(crate) use crate::queue::{
	ActiveSession, ActorCommand, QueuedPrompt, QueuedPromptView, RewindTracker, TurnInterrupt,
	TurnPromptInput, drop_queued, drop_seq_none_record, followup_queue_full_error, snapshot_queue,
	try_enqueue_followup,
};

/// Wall-clock milliseconds elapsed since `started_at`, saturating at
/// `u64::MAX` (mirrors the `ModelUsage` duration idiom in `turn_loop`).
pub(crate) fn elapsed_ms(started_at: Instant) -> u64 {
	u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
}

// Borrowed/adapted from crates/aragent/src/rpc/session.rs:4008-4013 (legacy
// aragent, kept in place).
pub(crate) fn clean_title(name: &str) -> String {
	let cleaned = name.trim().replace(['\r', '\n'], " ");
	let truncated: String = cleaned.chars().take(200).collect();
	truncated.trim().to_string()
}
pub(crate) fn validate_prompt(input: &mut TurnPromptInput, max_text_bytes: usize) -> Result<()> {
	if input.prompt_id.trim().is_empty() {
		return Err(ApiError::invalid_request("prompt_id must not be empty"));
	}
	if input.prompt_id.len() > max_text_bytes {
		return Err(ApiError::invalid_request("prompt_id exceeds maximum size"));
	}
	if input.text.trim().is_empty() && input.attachments.is_empty() {
		return Err(ApiError::invalid_request("prompt text must not be empty"));
	}
	if input.text.len() > max_text_bytes {
		return Err(ApiError::invalid_request("prompt text exceeds maximum size"));
	}
	if input.model.trim().is_empty() {
		return Err(ApiError::invalid_request("model must not be empty"));
	}
	if input.model.len() > max_text_bytes {
		return Err(ApiError::invalid_request("model exceeds maximum size"));
	}
	// `thinking_level` limit is in chars (counted with
	// `chars().count()`), unlike the byte-based text limits above:
	// it is a short provider token, and the approved bound is
	// "at most 64 characters". The stored value is normalized to
	// its trimmed form so the model request carries exactly what
	// was validated.
	if let Some(level) = &input.thinking_level {
		let trimmed = level.trim();
		if trimmed.is_empty() {
			return Err(ApiError::invalid_request("thinking_level must not be empty"));
		}
		if trimmed.chars().count() > 64 {
			return Err(ApiError::invalid_request("thinking_level exceeds 64 characters"));
		}
		if trimmed.chars().any(char::is_control) {
			return Err(ApiError::invalid_request(
				"thinking_level must not contain control characters",
			));
		}
		let normalized = trimmed.to_string();
		input.thinking_level = Some(normalized);
	}
	if input.max_output_tokens == Some(0) {
		return Err(ApiError::invalid_request("max_output_tokens must not be zero"));
	}
	if input.attachments.len() > crate::domain::MAX_ATTACHMENTS {
		return Err(ApiError::invalid_request(format!(
			"too many attachments: {} (maximum {})",
			input.attachments.len(),
			crate::domain::MAX_ATTACHMENTS
		)));
	}
	for attachment in &input.attachments {
		attachment.validate()?;
	}
	Ok(())
}

/// Whether `name` is a migrated tool whose registry concurrency is
/// `Shared` (replaces the former `is_read_only_tool` name list:
/// eligibility is the tool's own declared class).
pub(crate) fn is_shared_tool(registry: &ToolRegistry, name: &str) -> bool {
	matches!(registry.by_name(name).map(|tool| tool.concurrency()), Some(ToolConcurrency::Shared))
}

/// Depth-0 preparation preserving the historical error ordering:
/// unknown tool, then non-object arguments, then the tool's own
/// validation inside `prepare_call`. There is no internal `ast_edit`
/// `{op}` form to reject specially anymore — `op` fails `ast_edit`'s
/// closed-schema validation like any other unknown key, at every
/// depth; staged batches resolve via `write xd://resolve|reject`.
pub(crate) fn prepare_depth0_call(
	registry: &crate::ports::ToolRegistry,
	name: &str,
	args: &Value,
	config: &EngineConfig,
) -> Result<ValidatedCall> {
	if registry.by_name(name).is_none() {
		return Err(ApiError::invalid_request(format!("unknown tool: {name}")));
	}
	if !args.is_object() {
		return Err(ApiError::invalid_request("tool arguments must be an object"));
	}
	prepare_call_with(registry, name, args, config.tool_limits())
}

/// Test-only shorthand for depth-0 argument validation (the
/// production paths prepare through `prepare_depth0_call` directly).
/// Stays in `engine`: its only callers are this module's tests, so it
/// does not move to `tool_scheduler`.
#[cfg(test)]
fn validate_tool_arguments(name: &str, args: &Value, config: &EngineConfig) -> Result<()> {
	prepare_depth0_call(crate::tools::shared_registry(), name, args, config).map(|_| ())
}

pub use crate::app_host::AppHost;

pub(crate) fn project_journal_event(
	session_id: &str,
	event: &JournalEvent,
	context: Option<ContextUsage>,
) -> Option<AgentEvent> {
	match &event.kind {
		EventKind::UserMessage { turn_id, data } => Some(AgentEvent::UserMessage {
			session_id:  session_id.to_string(),
			seq:         event.seq,
			ts:          event.ts,
			turn_id:     turn_id.clone(),
			text:        data.text.clone(),
			prompt_id:   data.prompt_id.clone(),
			attachments: data.attachments.clone(),
		}),
		EventKind::AssistantMessage { data, .. } if data.synthetic => None,
		EventKind::AssistantMessage { turn_id, data } => Some(AgentEvent::AssistantMessage {
			session_id: session_id.to_string(),
			seq: event.seq,
			ts: event.ts,
			turn_id: turn_id.clone(),
			text: data.text.clone(),
			tool_calls: data.tool_calls.clone(),
			reasoning: data.reasoning.clone(),
			usage: data.usage.clone(),
			model: data.model.clone(),
			context,
			step_index: data.step_index,
		}),
		EventKind::ToolResult { data, .. } => Some(AgentEvent::ToolResult {
			session_id:          session_id.to_string(),
			seq:                 event.seq,
			ts:                  event.ts,
			call_id:             data.call_id.clone(),
			ok:                  data.ok,
			content:             data.content.clone(),
			error:               data.error.clone(),
			truncated:           data.truncated,
			edit_context_before: data.edit_context_before.clone(),
			edit_context_after:  data.edit_context_after.clone(),
			details:             data.details.clone(),
			duration_ms:         data.duration_ms,
			step_index:          data.step_index,
		}),
		EventKind::TurnFinished { turn_id, data } => Some(AgentEvent::TurnFinished {
			session_id: session_id.to_string(),
			seq:        event.seq,
			ts:         event.ts,
			turn_id:    turn_id.clone(),
			status:     data.status,
			error:      data.error.clone(),
			reason:     data.reason.clone(),
			summary:    data.summary.clone(),
		}),
		EventKind::SessionRenamed { title } => Some(AgentEvent::SessionRenamed {
			session_id: session_id.to_string(),
			seq:        event.seq,
			ts:         event.ts,
			title:      title.clone(),
		}),
		EventKind::ContextCompacted {
			summary,
			compacted_until_seq,
			tokens_before,
			tokens_after,
			model,
			usage,
		} => Some(AgentEvent::ContextCompacted {
			session_id: session_id.to_string(),
			seq: event.seq,
			ts: event.ts,
			summary: summary.clone(),
			compacted_until_seq: *compacted_until_seq,
			tokens_before: *tokens_before,
			tokens_after: *tokens_after,
			model: model.clone(),
			usage: usage.clone(),
			context,
		}),
		EventKind::TtsrInjection { turn_id, rules, .. } => Some(AgentEvent::TtsrInjection {
			session_id: session_id.to_string(),
			seq:        event.seq,
			ts:         event.ts,
			turn_id:    turn_id.clone(),
			rules:      rules.clone(),
		}),
	}
}

pub(crate) async fn close_active_session(active: ActiveSession) {
	signal_cancel(&active.cancel_slot);
	let (reply_tx, reply_rx) = oneshot::channel();
	if active
		.tx
		.send(ActorCommand::Shutdown { reply: reply_tx })
		.await
		.is_ok()
	{
		let _ = reply_rx.await;
	}
	let _ = active.join.await;
}

#[cfg(test)]
mod tests;
