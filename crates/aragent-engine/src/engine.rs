use std::{
	collections::HashMap,
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, AtomicU32, Ordering},
	},
	time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
	domain::{
		AgentEvent, ApiError, AskAnswer, AskOption, AskQuestion, AssistantMessageData, ContextUsage,
		ErrorCode, EventKind, JournalEvent, Message, MessageRole, ModelDelta, ModelRequest,
		ModelUsage, Result, SessionSnapshot, ToolCall, ToolResultData, TurnFinishedData, TurnStatus,
		UserMessageData, unique_id, validate_session_id,
	},
	policy::PolicyAction,
	ports::{
		ApprovalDecision, ApprovalPort, ApprovalPrompt, AskOutcome, AskPort, AskPrompt,
		COMPACTION_SUMMARY_PREFIX, CancelSignal, DeltaCallback, EventSink, FileSearch, GrepRequest,
		ModelGateway, OpenedSession, Policy, PromptRecord, SessionLog, SessionWriter, Shell,
		ShellProgressCallback, UnavailableAskPort, UnavailableWebSearchPort, WebSearchPort,
		WebSearchRequest, Workspace, add_usage, apply_history_event, compaction_summary_message,
		ensure_known_tool, estimate_message_tokens, evict_oldest_prompt_records,
		history_snapshot_from_events, interrupted_tool_calls, interrupted_turns, is_cancelled,
		sanitize_history, stable_text_hash, todo_phases_from_events, tool_definitions,
		wait_cancelled,
	},
	protocol::{
		ApprovalRespondParams, AskRespondParams, QueueDropParams, QueueListParams,
		SessionCreateParams, SessionDeleteParams, SessionForkParams, SessionOpenParams,
		SessionRenameParams, SessionRewindParams, TurnCancelParams, TurnPromptParams, invalid_method,
		parse_params,
	},
};

/// Default compaction trigger percent (`EngineConfig` override wins).
/// 85% = leave the OMP TS 15%-of-window reserve
/// (`effectiveReserveTokens`, compaction.ts:307-308).
pub const COMPACTION_THRESHOLD_PERCENT: u32 = 85;
/// Default kept-tail estimate across a compaction (OMP TS
/// `keepRecentTokens: 20000`, compaction.ts:214).
pub const COMPACTION_KEEP_RECENT_TOKENS: u64 = 20_000;
/// Cap on the serialized dropped prefix sent to the summarizer
/// (chars/4 ≈ 65k tokens worst case). Local guard only, no TS bound.
const MAX_COMPACTION_INPUT_CHARS: usize = 256 * 1024;
/// Dedicated compaction summarization prompt (OMP TS
/// `prompts/compaction-summary.md` + `SUMMARIZATION_SYSTEM_PROMPT`,
/// compaction.ts:847-930 `generateSummary`, narrowed to one call with a
/// structured goals/decisions/files/next-steps shape).
const COMPACTION_SYSTEM_PROMPT: &str = "You summarize coding-agent conversations so the agent can continue with only your summary plus recent messages. Be faithful: never invent goals, decisions, files, or results that are not in the conversation. Write a compact structured summary with exactly these sections:\n## Goals\n## Decisions\n## Files and commands\n## Current state\n## Next steps\nInclude concrete file paths, identifiers, and error messages where they matter. Omit pleasantries and verbatim tool output unless a specific value must be preserved.";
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
}

impl Default for EngineConfig {
	fn default() -> Self {
		Self {
			max_steps:         50,
			stream_retries:   2,
			max_output_bytes:  262_144,
			max_text_bytes:    1_048_576,
			default_workspace: "default".to_string(),
			system_prompt:     "You are a coding agent. Use the provided tools to inspect and modify files inside the workspace; never invent tool results.".to_string(),
			append_system_prompt: None,
			context_files:      true,
			compaction_threshold_percent: COMPACTION_THRESHOLD_PERCENT,
			compaction_keep_recent_tokens: COMPACTION_KEEP_RECENT_TOKENS,
		}
	}
}

type CancelSlot = Arc<Mutex<Option<watch::Sender<bool>>>>;

const SHUTDOWN_TURN_GRACE: Duration = Duration::from_secs(1);

/// Minimum spacing between live `tool.update` events for one running
/// tool. OMP TS coalesces live tool-block repaints to its spinner-glyph
/// cadence (80ms, `tool-execution.ts:266` `SPINNER_RENDER_INTERVAL_MS`);
/// 100ms here matches the Android poll interval. Chunks inside the
/// window coalesce into the next update instead of flooding the event
/// channel (and recomposing the card) per pipe read.
const TOOL_UPDATE_MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Force-emit threshold for tool progress: a fast producer cannot grow
/// the coalesced buffer without bound between timed emits.
const TOOL_UPDATE_CAP: usize = 64 * 1024;

/// Buffered live-progress state for one bash call. The progress
/// callback appends chunks and emits at most once per
/// [`TOOL_UPDATE_MIN_INTERVAL`]; the engine flushes the tail after
/// exec returns, so an update always precedes its `tool.result` on
/// the same ordered sink queue (pi-agent `report_progress` ordering
/// guarantee, crates/pi-agent/src/state.rs:1813-1819).
struct ToolProgressBuffer {
	pending: String,
	last_emit: Option<Instant>,
}

/// Legacy search limits (crates/pi-agent/src/tools/mod.rs:112-122):
/// glob default/max 200, grep max matches 100, grep context clamp 20.
const DEFAULT_GLOB_LIMIT: usize = 200;
const MAX_GLOB_LIMIT: usize = 200;
const MAX_GREP_MATCHES: usize = 100;
const MAX_GREP_CONTEXT: usize = 20;

/// Max consecutive read-only tool calls from one assistant step executed
/// concurrently (bounded in-flight window in
/// `execute_read_only_run_concurrent`).
const MAX_CONCURRENT_READ_ONLY_TOOLS: usize = 4;

/// Slice-2 caps (OMP/legacy schemas carry no explicit ceilings; these bound
/// prompt/answer payloads): ast_edit ops/paths, and the default
/// web_search/eval limits (legacy web_search.rs:53-55 defaults).
const MAX_AST_EDIT_OPS: usize = 16;
const MAX_AST_EDIT_PATHS: usize = 64;
const DEFAULT_WEB_SEARCH_LIMIT: usize = 10;
const MAX_WEB_SEARCH_LIMIT: usize = 20;
const DEFAULT_EVAL_TIMEOUT_SECS: usize = 30;
const MAX_EVAL_TIMEOUT_SECS: usize = 3600;
/// Option labels the ask UI owns itself (OMP TS ask.ts:18-25; legacy
/// crates/pi-agent/src/tools/ask.rs:18-25).
const RESERVED_ASK_LABELS: [&str; 3] = ["Other (type your own)", "Chat about this", "Next →"];

/// One staged ast_edit file awaiting `write xd://resolve` (legacy
/// PendingStore/staged_ops shape, crates/pi-agent/src/tools/pending.rs:1-12):
/// the preview-time content hash gates the apply.
#[derive(Debug, Clone)]
struct StagedAstEditFile {
	path: String,
	before_hash: u64,
	before: String,
	after: String,
	replacements: u32,
}

#[derive(Debug, Clone)]
struct StagedAstEdit {
	label: String,
	files: Vec<StagedAstEditFile>,
}

fn signal_cancel(cancel_slot: &CancelSlot) {
	if let Some(cancel) = cancel_slot
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.as_ref()
	{
		let _ = cancel.send(true);
	}
}

enum ActorCommand {
	Prompt { input: TurnPromptInput, reply: oneshot::Sender<Result<(String, Option<u64>)>> },
	Rename { title: String, reply: oneshot::Sender<Result<()>> },
	QueueList { reply: oneshot::Sender<Vec<QueuedPromptView>> },
	QueueDrop { prompt_id: String, reply: oneshot::Sender<bool> },
	Rewind { seq: u64, reply: oneshot::Sender<Result<String>> },
	Shutdown { reply: oneshot::Sender<()> },
}

/// Wire view of one queued prompt (`queue.list`): the pre-generated
/// follow-up turn id — a steer absorbed mid-turn is journaled under the
/// running turn instead, so `turn_id` here is delivery-pending, not final.
#[derive(Debug, Clone)]
struct QueuedPromptView {
	prompt_id: String,
	text: String,
	turn_id: String,
	attachments: Vec<crate::domain::Attachment>,
}

fn snapshot_queue(
	queue: &Mutex<std::collections::VecDeque<QueuedPrompt>>,
) -> Vec<QueuedPromptView> {
	queue
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.iter()
		.map(|queued| QueuedPromptView {
			prompt_id: queued.input.prompt_id.clone(),
			text: queued.input.text.clone(),
			turn_id: queued.turn_id.clone(),
			attachments: queued.input.attachments.clone(),
		})
		.collect()
}

/// Removes the queued prompt with `prompt_id`, if still queued, and drops
/// its seq-None idempotency record (from `shared` when given — the
/// mid-turn steer map — and from `own` when given) so the prompt_id is
/// retryable. FIFO of the others is preserved. Returns whether a queued
/// prompt was removed; journaled/absorbed prompts never match because
/// absorption removes them from the queue (a steer already drained into
/// `absorb_steers`' local batch is likewise missed and journals normally).
fn drop_queued(queue: &Mutex<std::collections::VecDeque<QueuedPrompt>>, prompt_id: &str) -> bool {
	let mut locked = queue
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	let Some(position) = locked.iter().position(|q| q.input.prompt_id == prompt_id) else {
		return false;
	};
	locked.remove(position);
	true
}

fn drop_seq_none_record(records: &Mutex<HashMap<String, PromptRecord>>, prompt_id: &str) {
	let mut locked = records
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	if locked
		.get(prompt_id)
		.is_some_and(|record| record.seq.is_none())
	{
		locked.remove(prompt_id);
	}
}

enum TurnInterrupt {
	Finished(Result<()>),
	Shutdown,
	/// A rewind arrived mid-turn: the turn was cancelled and wound down;
	/// applying the truncation is the caller's job (it owns `&mut self`
	/// after the turn future is dropped).
	Rewind {
		seq: u64,
		reply: oneshot::Sender<Result<String>>,
	},
}

struct TurnPromptInput {
	prompt_id: String,
	text: String,
	model: String,
	attachments: Vec<crate::domain::Attachment>,
}

/// A prompt accepted while a turn is running (steer) or while an idle
/// follow-up is already pending: journaled only when delivered — steered
/// into the running turn at the next model-call boundary (after the
/// current tool batch; OMP TS `agent-loop.ts:1449-1458,1478-1483` folds
/// steering into the same run, and `agent-session.ts:5758-5770` routes a
/// streaming prompt with `streamingBehavior: "steer"` there), or drained
/// as its own follow-up turn after the current turn if cancel/failure/
/// max-steps ends the turn first. Session-local until journaled: lost on
/// shutdown, kept across cancel. `turn_id` is the pre-generated follow-up
/// turn id, used only on that fallback path; a steer absorbed mid-turn is
/// journaled under the running turn's id instead.
struct QueuedPrompt {
	input: TurnPromptInput,
	turn_id: String,
}

// PromptRecord is defined in ports.rs next to the fold that rebuilds it.

struct ActiveSession {
	session_id: String,
	tx: mpsc::Sender<ActorCommand>,
	join: tokio::task::JoinHandle<()>,
	cancel_slot: CancelSlot,
}

/// One active session actor. It is the only owner of the writable journal
/// writer, so switching or deleting a session deterministically releases the
/// sidecar lock.
struct SessionActor {
	session_id: String,
	writer: Box<dyn SessionWriter>,
	history: Vec<Message>,
	/// Journal seq parallel to `history` (invariant maintained by the
	/// single `apply_history_event` fold): compaction cuts and the
	/// journaled `compacted_until_seq` read this vector.
	history_seqs: Vec<u64>,
	/// Context load of the latest assistant reply (or of the latest
	/// compaction's summary+tail estimate), rebuilt on open. The
	/// compaction trigger reads its percent.
	last_context: Option<ContextUsage>,
	/// Single-flight guard: set for the whole summarize+journal span so
	/// a re-entrant trigger (stop boundary then loop top) cannot run a
	/// second compaction over the same crossing. The actor is
	/// sequential (`&mut self`), so this is belt-and-braces.
	compaction_in_flight: bool,
	prompt_records: HashMap<String, PromptRecord>,
	model: Arc<dyn ModelGateway>,
	workspace: Arc<dyn Workspace>,
	workspace_name: String,
	shell: Arc<dyn Shell>,
	file_search: Arc<dyn FileSearch>,
	policy: Arc<dyn Policy>,
	approval: Arc<dyn ApprovalPort>,
	ask: Arc<dyn AskPort>,
	web_search: Arc<dyn WebSearchPort>,
	/// Staged ast_edit previews awaiting write xd://resolve|reject
	/// (session-scoped like the legacy PendingStore; newest applies first —
	/// legacy `crates/pi-agent/src/tools/pending.rs:267,291-295`).
	ast_pending: Vec<StagedAstEdit>,
	sink: Arc<dyn EventSink>,
	config: EngineConfig,
	/// In-memory todo phases (crates/pi-agent/src/tools/todo.rs state machine,
	/// adapted): restored from durable todo tool results on open
	/// (`ports::todo_phases_from_events`), then kept in memory.
	todo_phases: Vec<TodoPhase>,
	model_windows: Arc<std::sync::RwLock<HashMap<String, u64>>>,
	running: Arc<AtomicBool>,
	cancel_slot: CancelSlot,
	pending_followups: Arc<std::sync::Mutex<std::collections::VecDeque<QueuedPrompt>>>,
	/// Rename requested mid-turn (last wins); answered immediately,
	/// journaled at the loop top after the turn finishes.
	pending_rename: Arc<std::sync::Mutex<Option<String>>>,
}

/// Context-file assembly caps (minimal-adapter decisions, no TS equivalent
/// bound exists upstream; these only guard prompt size): at most 8 files,
/// 16 KiB per file, 64 KiB of context-file content per request.
const MAX_CONTEXT_FILES: usize = 8;
const MAX_CONTEXT_FILE_BYTES: usize = 16 * 1024;
const MAX_CONTEXT_TOTAL_BYTES: usize = 64 * 1024;

/// Size gate for write-overwrite diffs: mirrors the host workspace read
/// cap (`MAX_READ_BYTES` in aragent-android's workspace, 4 MiB). Past it
/// the host returns a windowed (partial) read, so a diff would be wrong;
/// oversized sides skip the diff instead.
const MAX_DIFF_SOURCE_BYTES: usize = 4 * 1024 * 1024;

fn civil_from_days(z_in: i64) -> (i64, u32, u32) {
	// Howard Hinnant's civil_from_days algorithm (public domain formula).
	let z = z_in + 719_468;
	let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
	let doe = (z - era * 146_097) as u64;
	let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
	let y = yoe as i64 + era * 400;
	let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
	let mp = (5 * doy + 2) / 153;
	let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
	let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
	(y + if month <= 2 { 1 } else { 0 }, month, d)
}

fn current_date_ymd() -> String {
	let days = std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.map(|d| d.as_secs() / 86400)
		.unwrap_or(0) as i64;
	let (year, month, day) = civil_from_days(days);
	format!("{year:04}-{month:02}-{day:02}")
}

/// Prepends the deterministic date/cwd reminder to a copy of the first user
/// message (OMP TS `date-cwd-reminder.ts` behavior): never journaled, keeps
/// the system blocks byte-stable across steps of a turn.
fn prepend_date_cwd(history: &mut [Message], cwd: &str) {
	if let Some(first) = history.iter_mut().find(|m| m.role == MessageRole::User) {
		first.text =
			format!("Date (UTC): {}\nWorkspace: {}\n\n{}", current_date_ymd(), cwd, first.text);
	}
}

fn truncate_context_bytes(text: &str, max: usize) -> String {
	if text.len() <= max {
		return text.to_string();
	}
	let mut end = max;
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	format!("{}[...truncated]", &text[..end])
}

fn context_paragraphs(text: &str) -> Vec<String> {
	// Fence-aware block split (OMP parity): blank lines inside ``` fences
	// do not split blocks; blocks compare trim-only, not whitespace-joined.
	let mut blocks: Vec<String> = Vec::new();
	let mut current: Vec<&str> = Vec::new();
	let mut in_fence = false;
	for line in text.lines() {
		if line.trim_start().starts_with("```") {
			in_fence = !in_fence;
		}
		if line.trim().is_empty() && !in_fence {
			if !current.is_empty() {
				blocks.push(current.join("\n"));
				current.clear();
			}
		} else {
			current.push(line);
		}
	}
	if !current.is_empty() {
		blocks.push(current.join("\n"));
	}
	blocks
		.into_iter()
		.map(|block| block.trim().to_string())
		.filter(|block| !block.is_empty())
		.collect()
}

impl SessionActor {
	fn new(
		session_id: String,
		writer: Box<dyn SessionWriter>,
		history: Vec<Message>,
		history_seqs: Vec<u64>,
		prompt_records: HashMap<String, PromptRecord>,
		last_context: Option<ContextUsage>,
		todo_phases: Vec<TodoPhase>,
		model: Arc<dyn ModelGateway>,
		workspace: Arc<dyn Workspace>,
		workspace_name: String,
		shell: Arc<dyn Shell>,
		file_search: Arc<dyn FileSearch>,
		policy: Arc<dyn Policy>,
		approval: Arc<dyn ApprovalPort>,
		sink: Arc<dyn EventSink>,
		config: EngineConfig,
		model_windows: Arc<std::sync::RwLock<HashMap<String, u64>>>,
		running: Arc<AtomicBool>,
		cancel_slot: CancelSlot,
	) -> Self {
		Self {
			session_id,
			writer,
			history,
			history_seqs,
			prompt_records,
			last_context,
			compaction_in_flight: false,
			model,
			workspace,
			workspace_name,
			shell,
			file_search,
			todo_phases,
			model_windows,
			policy,
			approval,
			ask: Arc::new(UnavailableAskPort),
			web_search: Arc::new(UnavailableWebSearchPort),
			ast_pending: Vec::new(),
			sink,
			config,
			running,
			cancel_slot,
			pending_followups: Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new())),
			pending_rename: Arc::new(std::sync::Mutex::new(None)),
		}
	}

	async fn run(mut self, mut rx: mpsc::Receiver<ActorCommand>) {
		loop {
			self.apply_pending_rename().await;
			while let Some(queued) = self.pop_followup() {
				if matches!(self.run_queued(&queued, &mut rx).await, TurnInterrupt::Shutdown) {
					self.apply_pending_rename().await;
					return;
				}
			}
			let Some(command) = rx.recv().await else {
				self.apply_pending_rename().await;
				break;
			};
			match command {
				ActorCommand::Shutdown { reply } => {
					self.apply_pending_rename().await;
					let _ = reply.send(());
					break;
				},
				ActorCommand::QueueList { reply } => {
					let _ = reply.send(snapshot_queue(&self.pending_followups));
				},
				ActorCommand::QueueDrop { prompt_id, reply } => {
					// Idle-side queue (follow-ups queued behind a pending
					// one): same drop semantics as mid-turn, OMP TS
					// `agent-session.ts:6861-6866` getQueuedMessages /
					// `6873-6907` popLastQueuedMessage read/remove the
					// not-yet-delivered queues.
					let dropped = drop_queued(&self.pending_followups, &prompt_id);
					if dropped
						&& self
							.prompt_records
							.get(&prompt_id)
							.is_some_and(|record| record.seq.is_none())
					{
						self.prompt_records.remove(&prompt_id);
					}
					let _ = reply.send(dropped);
				},
				ActorCommand::Rename { title, reply } => {
					// Adapted from legacy title_change append (crates/aragent/src/rpc/session.rs:4015-4038, kept in place): the durable entry replays in order, so the latest rename wins in listings.
					let result = self
						.append_event(EventKind::SessionRenamed { title })
						.await
						.map(|_| ());
					let _ = reply.send(result);
				},
				ActorCommand::Rewind { seq, reply } => {
					let result = self.apply_rewind(seq).await;
					let _ = reply.send(result);
				},
				ActorCommand::Prompt { input, reply } => {
					let existing = self.prompt_records.get(&input.prompt_id).map(|record| {
						if record.text == input.text && record.attachments == input.attachments {
							Ok((record.turn_id.clone(), record.seq))
						} else {
							Err(ApiError::conflict(
								"prompt_id already used with different text or attachments",
							))
						}
					});
					if let Some(result) = existing {
						let _ = reply.send(result);
						continue;
					}
					if let Err(error) = validate_prompt(&input, self.config.max_text_bytes) {
						let _ = reply.send(Err(error));
						continue;
					}
					if !self
						.pending_followups
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner)
						.is_empty()
					{
						// Follow-ups are already queued: keep FIFO order.
						let queued_turn_id = unique_id("t");
						self.prompt_records.insert(
							input.prompt_id.clone(),
							PromptRecord {
								text: input.text.clone(),
								turn_id: queued_turn_id.clone(),
								attachments: input.attachments.clone(),
								seq: None,
							},
						);
						self.pending_followups
							.lock()
							.unwrap_or_else(std::sync::PoisonError::into_inner)
							.push_back(QueuedPrompt { input, turn_id: queued_turn_id.clone() });
						let _ = reply.send(Ok((queued_turn_id, None)));
						continue;
					}
					let turn_id = unique_id("t");
					self.running.store(true, Ordering::SeqCst);
					let append = self
						.append_event(EventKind::UserMessage {
							turn_id: turn_id.clone(),
							data: UserMessageData {
								text: input.text.clone(),
								prompt_id: Some(input.prompt_id.clone()),
								attachments: input.attachments.clone(),
							},
						})
						.await;
					let user_seq = match append {
						Ok(event) => Some(event.seq),
						Err(error) => {
							self.running.store(false, Ordering::SeqCst);
							let _ = reply.send(Err(error));
							continue;
						},
					};
					// prompt_records was updated by the fold inside
					// append_event -> apply_history (ports::apply_history_event).
					let (cancel_tx, cancel_rx) = watch::channel(false);
					*self.lock_cancel_slot() = Some(cancel_tx);
					let _ = reply.send(Ok((turn_id.clone(), user_seq)));
					self.emit(AgentEvent::TurnStarted {
						session_id: self.session_id.clone(),
						turn_id: turn_id.clone(),
					});
					let (outcome, shared_records, was_cancelled) = self
						.run_turn_interactive(&input, &turn_id, cancel_rx, &mut rx)
						.await;
					self.merge_prompt_records(&shared_records);
					match outcome {
						TurnInterrupt::Finished(result) => {
							if let Err(error) = result {
								let _ = self
									.finish_turn(&turn_id, TurnStatus::Failed, Some(error), None)
									.await;
							}
							if was_cancelled {
								self.drop_pending_followups();
							}
							*self.lock_cancel_slot() = None;
							self.running.store(false, Ordering::SeqCst);
						},
						TurnInterrupt::Rewind { seq, reply } => {
							*self.lock_cancel_slot() = None;
							self.running.store(false, Ordering::SeqCst);
							let result = self.apply_rewind(seq).await;
							let _ = reply.send(result);
						},
						TurnInterrupt::Shutdown => {
							*self.lock_cancel_slot() = None;
							self.running.store(false, Ordering::SeqCst);
							self.apply_pending_rename().await;
							break;
						},
					}
				},
			}
		}
	}

	fn pop_followup(&self) -> Option<QueuedPrompt> {
		self.pending_followups
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.pop_front()
	}

	/// User abort (OMP `clearQueue({forInterrupt})`, agent-session.ts:6834-6848):
	/// queued prompts are dropped, not executed as follow-ups, and their
	/// prompt_ids become retryable. Clients reconcile from `queue.list`
	/// after the cancelled finish (prompt_ids absent from the list were
	/// dropped) and restore those texts to the draft.
	fn drop_pending_followups(&mut self) {
		let dropped: Vec<QueuedPrompt> = self
			.pending_followups
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.drain(..)
			.collect();
		for queued in dropped {
			let stale = self
				.prompt_records
				.get(&queued.input.prompt_id)
				.is_some_and(|record| record.seq.is_none());
			if stale {
				self.prompt_records.remove(&queued.input.prompt_id);
			}
		}
	}

	/// Truncate this session's journal before the user message at `seq`
	/// (exclusive) and rebuild actor state from the kept prefix. The writer
	/// validates the target before dropping any byte, so a rejection leaves
	/// history, queue, and journal untouched. On success, not-yet-journaled
	/// work does not survive (abort-drop semantics, cf.
	/// `drop_pending_followups` above): queued prompts are dropped and the
	/// pending mid-turn rename is cleared. Emits `session.rewound` so
	/// clients reload the snapshot and restore the returned text to the
	/// composer draft.
	async fn apply_rewind(&mut self, seq: u64) -> Result<String> {
		let rewound = self.writer.truncate_before(seq).await?;
		self.drop_pending_followups();
		*self.pending_rename.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
		let folded = history_snapshot_from_events(&rewound.events);
		self.history = folded.messages;
		self.prompt_records = folded.prompt_records;
		self.todo_phases = todo_phases_from_events(&rewound.events)
			.into_iter()
			.filter_map(|value| serde_json::from_value(value).ok())
			.collect();
		// Keep history_seqs parallel to history (the compaction guard
		// compares lengths) and drop pre-rewind context/pending state:
		// the discarded tail must not feed the next compaction cut.
		self.history_seqs = folded.history_seqs;
		self.last_context = None;
		self.compaction_in_flight = false;
		self.ast_pending.clear();
		self.emit(AgentEvent::SessionRewound {
			session_id: self.session_id.clone(),
			target_seq: seq,
			text: rewound.text.clone(),
		});
		Ok(rewound.text)
	}

	async fn run_queued(
		&mut self,
		queued: &QueuedPrompt,
		rx: &mut mpsc::Receiver<ActorCommand>,
	) -> TurnInterrupt {
		let input = &queued.input;
		let turn_id = queued.turn_id.clone();
		self.running.store(true, Ordering::SeqCst);
		if self
			.append_event(EventKind::UserMessage {
				turn_id: turn_id.clone(),
				data: UserMessageData {
					text: input.text.clone(),
					prompt_id: Some(input.prompt_id.clone()),
					attachments: input.attachments.clone(),
				},
			})
			.await
			.is_err()
		{
			// Mirror the idle prompt path: nothing was started, the
			// queued prompt is dropped with the journal error.
			if self
				.prompt_records
				.get(&input.prompt_id)
				.is_some_and(|record| record.seq.is_none())
			{
				self.prompt_records.remove(&input.prompt_id);
			}
			self.running.store(false, Ordering::SeqCst);
			return TurnInterrupt::Finished(Ok(()));
		}
		let (cancel_tx, cancel_rx) = watch::channel(false);
		*self.lock_cancel_slot() = Some(cancel_tx);
		self.emit(AgentEvent::TurnStarted {
			session_id: self.session_id.clone(),
			turn_id: turn_id.clone(),
		});
		let (outcome, shared_records, was_cancelled) = self
			.run_turn_interactive(input, &turn_id, cancel_rx, rx)
			.await;
		*self.lock_cancel_slot() = None;
		self.running.store(false, Ordering::SeqCst);
		self.merge_prompt_records(&shared_records);
		if was_cancelled {
			self.drop_pending_followups();
		}
		match outcome {
			TurnInterrupt::Finished(Err(error)) => {
				let _ = self
					.finish_turn(&turn_id, TurnStatus::Failed, Some(error), None)
					.await;
				TurnInterrupt::Finished(Ok(()))
			},
			TurnInterrupt::Rewind { seq, reply } => {
				let result = self.apply_rewind(seq).await;
				let _ = reply.send(result);
				TurnInterrupt::Finished(Ok(()))
			},
			other @ (TurnInterrupt::Finished(Ok(())) | TurnInterrupt::Shutdown) => other,
		}
	}

	async fn run_turn_interactive(
		&mut self,
		input: &TurnPromptInput,
		turn_id: &str,
		cancel: CancelSignal,
		rx: &mut mpsc::Receiver<ActorCommand>,
	) -> (TurnInterrupt, Arc<std::sync::Mutex<HashMap<String, PromptRecord>>>, bool) {
		// Move (not clone) the record map into the shared slot the turn and
		// the mid-turn command loop reconcile against; `self.prompt_records`
		// starts empty and only gains fold-inserted records during the turn.
		let records = Arc::new(std::sync::Mutex::new(std::mem::take(&mut self.prompt_records)));
		let followups = Arc::clone(&self.pending_followups);
		let pending_rename = Arc::clone(&self.pending_rename);
		let max_text_bytes = self.config.max_text_bytes;
		let cancel_slot = self.cancel_slot.clone();
		let records_for_turn = Arc::clone(&records);
		// Snapshot taken the moment the turn future completes (below):
		// a `turn.cancel` landing after the turn already finished must
		// not drop the queue (idle/finished turns are a no-op), while a
		// cancel of a genuinely running turn keeps today's drop.
		let cancel_snapshot = cancel.clone();
		let turn = self.run_turn(input, turn_id, cancel, &records_for_turn);
		tokio::pin!(turn);
		loop {
			tokio::select! {
				result = &mut turn => {
					let was_cancelled = *cancel_snapshot.borrow();
					return (TurnInterrupt::Finished(result), records, was_cancelled);
				},
				command = rx.recv() => {
					match command {
						Some(ActorCommand::Prompt { input, reply }) => {
							let existing = {
								let locked = records
									.lock()
									.unwrap_or_else(std::sync::PoisonError::into_inner);
								locked.get(&input.prompt_id).map(|record| {
									if record.text == input.text && record.attachments == input.attachments {
										Ok((record.turn_id.clone(), record.seq))
									} else {
										Err(ApiError::conflict("prompt_id already used with different text or attachments"))
									}
								})
							};
							if let Some(response) = existing {
								let _ = reply.send(response);
								continue;
							}
							if let Err(error) = validate_prompt(&input, max_text_bytes) {
								let _ = reply.send(Err(error));
								continue;
							}
							// Steer queue (OMP TS `agent-session.ts:5758-5770`
							// streaming prompt with `streamingBehavior:
							// "steer"`): accepted now with the running turn's
							// id and an idempotency record (seq=None) the
							// turn updates once the steer is journaled at the
							// next model-call boundary. If cancel/failure/
							// max-steps ends the turn first, the queue is
							// drained as follow-ups at the actor loop top
							// (pre-generated turn_id); cancel keeps it,
							// shutdown drops it. Absorbed steers keep the
							// running turn's model; their own model is dropped.
							let queued_turn_id = unique_id("t");
							records
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner)
								.insert(
									input.prompt_id.clone(),
									PromptRecord {
										text: input.text.clone(),
										turn_id: turn_id.to_string(),
										attachments: input.attachments.clone(),
										seq: None,
									},
								);
							followups
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner)
								.push_back(QueuedPrompt { input, turn_id: queued_turn_id });
							let _ = reply.send(Ok((turn_id.to_string(), None)));
						},
						Some(ActorCommand::QueueList { reply }) => {
							let _ = reply.send(snapshot_queue(&followups));
						},
						Some(ActorCommand::QueueDrop { prompt_id, reply }) => {
							// Mid-turn steer drop: remove from the shared
							// queue and its seq-None record from the shared
							// map merged back after the turn (OMP TS
							// `agent-session.ts:6873-6907`
							// popLastQueuedMessage removes the queued user
							// message). Already-absorbed steers are out of
							// the queue and unaffected.
							let dropped = drop_queued(&followups, &prompt_id);
							if dropped {
								drop_seq_none_record(&records, &prompt_id);
							}
							let _ = reply.send(dropped);
						},
						Some(ActorCommand::Rename { title, reply }) => {
							// Queued like follow-ups: answered now, journaled
							// at the loop top after this turn (last wins).
							*pending_rename
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner) = Some(title);
							let _ = reply.send(Ok(()));
						},
						Some(ActorCommand::Rewind { seq, reply }) => {
							// Cancel the running turn first (abort-drop: the
							// caller drops queued prompts when applying the
							// rewind), wind it down within the shutdown grace,
							// then hand the truncation to the caller — the
							// turn future still borrows `self` here.
							signal_cancel(&cancel_slot);
							let _ = tokio::time::timeout(SHUTDOWN_TURN_GRACE, &mut turn).await;
							return (TurnInterrupt::Rewind { seq, reply }, records, false);
						},
						Some(ActorCommand::Shutdown { reply }) => {
							signal_cancel(&cancel_slot);
							let _ = tokio::time::timeout(SHUTDOWN_TURN_GRACE, &mut turn).await;
							let _ = reply.send(());
							return (TurnInterrupt::Shutdown, records, false);
						},
						None => {
							signal_cancel(&cancel_slot);
							let _ = tokio::time::timeout(SHUTDOWN_TURN_GRACE, &mut turn).await;
							return (TurnInterrupt::Shutdown, records, false);
						},
					}
				},
			}
		}
	}

	fn take_pending_rename(&self) -> Option<String> {
		self.pending_rename
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.take()
	}

	fn stash_pending_rename(&self, title: String) {
		*self.pending_rename
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = Some(title);
	}

	/// Journals a stashed mid-turn rename (last wins), re-stashing on
	/// journal error. Called at the actor loop top and on every shutdown
	/// path (idle/shutdown command, channel close, post-turn shutdown)
	/// so a rename acked mid-turn is durable before the actor exits —
	/// session switch/delete close the actor through the same shutdown
	/// command, so they inherit the apply. Idle renames never stash
	/// (journaled synchronously in the Rename arm) and need no apply.
	async fn apply_pending_rename(&mut self) {
		if let Some(title) = self.take_pending_rename() {
			if self.append_event(EventKind::SessionRenamed { title: title.clone() }).await.is_err() {
				self.stash_pending_rename(title);
			}
		}
	}

	fn merge_prompt_records(
		&mut self,
		shared: &Arc<std::sync::Mutex<HashMap<String, PromptRecord>>>,
	) {
		// Drain the shared map taken at turn start back by move (no payload
		// clones): records folded into `self` during the turn (absorbed
		// steers, seq `Some`) win over their shared duplicates. Seq-`None`
		// entries dropped mid-turn (queue.drop / absorb journal-error) are
		// already absent from shared, so they stay absent here and their
		// prompt_ids remain retryable.
		let mut locked = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		for (prompt_id, record) in locked.drain() {
			self.prompt_records.entry(prompt_id).or_insert(record);
		}
		drop(locked);
		evict_oldest_prompt_records(&mut self.prompt_records);
	}

	fn lock_cancel_slot(&self) -> std::sync::MutexGuard<'_, Option<watch::Sender<bool>>> {
		self
			.cancel_slot
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn emit(&self, event: AgentEvent) {
		self.sink.emit(event);
	}

	/// Builds the `Shell` progress callback for one running call: each
	/// chunk appends to the shared buffer and, once the coalescing
	/// window has passed, emits one delta `tool.update`. The returned
	/// buffer is flushed by [`Self::flush_tool_progress`] after exec.
	fn tool_progress_callback(
		&self,
		call_id: &str,
	) -> (ShellProgressCallback, Arc<Mutex<ToolProgressBuffer>>) {
		let buffer =
			Arc::new(Mutex::new(ToolProgressBuffer { pending: String::new(), last_emit: None }));
		let sink = Arc::clone(&self.sink);
		let session_id = self.session_id.clone();
		let call_id = call_id.to_string();
		let callback_buffer = Arc::clone(&buffer);
		let callback: ShellProgressCallback = Arc::new(move |chunk: String| {
			if chunk.is_empty() {
				return;
			}
			let text = {
				let mut buffer = callback_buffer
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				buffer.pending.push_str(&chunk);
				match buffer.last_emit {
					Some(at)
						if at.elapsed() < TOOL_UPDATE_MIN_INTERVAL
							&& buffer.pending.len() <= TOOL_UPDATE_CAP =>
					{
						None
					},
					_ => {
						buffer.last_emit = Some(Instant::now());
						Some(std::mem::take(&mut buffer.pending))
					},
				}
			};
			if let Some(text) = text {
				sink.emit(AgentEvent::ToolUpdate {
					session_id: session_id.clone(),
					call_id: call_id.clone(),
					text,
				});
			}
		});
		(callback, buffer)
	}

	/// Emits any coalesced tail as the final `tool.update` for a call.
	/// Called before the durable `tool.result` is journaled, so the
	/// update/result order on the sink queue is always start, updates,
	/// result — and each update is keyed by `call_id`, which keeps
	/// ordering safe even if a future producer runs tools concurrently.
	fn flush_tool_progress(&self, buffer: &Arc<Mutex<ToolProgressBuffer>>, call_id: &str) {
		let text = {
			let mut buffer = buffer
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			std::mem::take(&mut buffer.pending)
		};
		if !text.is_empty() {
			self.emit(AgentEvent::ToolUpdate {
				session_id: self.session_id.clone(),
				call_id: call_id.to_string(),
				text,
			});
		}
	}

	fn cached_window(&self, model_id: &str) -> Option<u64> {
		self.model_windows.read().ok()?.get(model_id).copied()
	}

	fn context_for(&self, data: &AssistantMessageData) -> Option<ContextUsage> {
		// Synthetic rows carry folded multi-attempt usage, never a
		// single prompt: they must not drive context percent or the
		// compaction trigger.
		if data.synthetic {
			return None;
		}
		let usage = data.usage.as_ref().filter(|usage| usage.has_token_counts())?;
		Some(self.context_for_usage(usage, data.model.as_deref()))
	}

	fn context_for_usage(&self, usage: &ModelUsage, model: Option<&str>) -> Option<ContextUsage> {
		if !usage.has_token_counts() {
			return None;
		}
		let window = model
			.filter(|id| !id.is_empty())
			.and_then(|id| self.cached_window(id));
		Some(ContextUsage::from_usage(usage, window))
	}

	async fn append_event(&mut self, kind: EventKind) -> Result<JournalEvent> {
		self.append_event_with_context(kind, None).await
	}

	/// `context_usage` is the responding attempt's own (pre-fold) usage
	/// for a regular assistant row whose journaled usage may also carry
	/// folded pending attempts: context percent describes that one
	/// request, exactly like OMP's last-assistant-message usage.
	async fn append_event_with_context(
		&mut self,
		kind: EventKind,
		context_usage: Option<ModelUsage>,
	) -> Result<JournalEvent> {
		let event = self.writer.append(kind).await?;
		self.apply_history(&event);
		let context = match &event.kind {
			EventKind::AssistantMessage { data, .. } => match &context_usage {
				Some(usage) if !data.synthetic => {
					self.context_for_usage(usage, data.model.as_deref())
				},
				_ => self.context_for(data),
			},
			EventKind::ContextCompacted { tokens_after, model, .. } => {
				let window = model
					.as_deref()
					.filter(|id| !id.is_empty())
					.and_then(|id| self.cached_window(id))
					.or_else(|| self.last_context.as_ref().and_then(|ctx| ctx.window));
				let percent = window.map(|w| {
					u32::try_from((*tokens_after).saturating_mul(100) / w.max(1)).unwrap_or(100)
				});
				Some(ContextUsage { used_tokens: *tokens_after, window, percent })
			},
			_ => None,
		};
		if let Some(ctx) = &context {
			self.last_context = Some(ctx.clone());
		}
		self.emit_journal_event(&event, context);
		Ok(event)
	}

	fn apply_history(&mut self, event: &JournalEvent) {
		// Live incremental fold: delegates to the single ports.rs match
		// shared with bulk replay, so history/prompt_records cannot drift.
		apply_history_event(
			&mut self.history,
			&mut self.history_seqs,
			&mut self.prompt_records,
			event,
		);
	}

	/// Automatic history compaction, run only at step boundaries (loop
	/// top before a model request and the no-tool-calls stop boundary),
	/// never while a tool batch executes. Trigger: the last assistant
	/// usage percent (`last_context`, the same computation live events
	/// and `SessionSnapshot.context` use) reaches
	/// `config.compaction_threshold_percent` (default 85; OMP TS
	/// reserves 15% of the window, `effectiveReserveTokens`
	/// compaction.ts:307-308). Retention: walk back over per-message
	/// estimates until the kept tail reaches the keep-recent budget,
	/// cutting only at a user boundary so a turn (assistant + its tool
	/// results) is never split — deliberately narrower than OMP TS
	/// `findCutPoint` (compaction.ts:504-563). The dropped prefix is
	/// summarized with one dedicated model call through the existing
	/// gateway port; success journals one `session.compacted` event
	/// (the fold then replaces the prefix with the framed summary),
	/// failure/cancel/empty keeps the original history untouched and
	/// logs to stderr only — no fake summary, no journal event.
	/// Single-flight via `compaction_in_flight`; corrupt/read-only
	/// sessions never reach an actor, so they never compact.
	async fn maybe_compact_history(
		&mut self,
		model_id: &str,
		cancel: &CancelSignal,
		system_tokens: u64,
	) {
		if self.compaction_in_flight {
			return;
		}
		let Some(ctx) = self.last_context.clone() else {
			return;
		};
		let Some(window) = ctx.window.filter(|w| *w > 0) else {
			return;
		};
		// Cross-multiply instead of comparing the integer-floored
		// display percent: 84.9% of the window must still trigger an
		// 85% threshold only when it truly reaches it.
		if ctx.used_tokens.saturating_mul(100)
			< u64::from(self.config.compaction_threshold_percent).saturating_mul(window)
		{
			return;
		}
		if self.history_seqs.len() != self.history.len() || self.history.len() < 2 {
			return;
		}
		let keep_recent = self
			.config
			.compaction_keep_recent_tokens
			.max(1)
			.min((window / 4).max(1));
		let mut acc = 0u64;
		let mut cut_idx = None;
		for idx in (0..self.history.len()).rev() {
			acc = acc.saturating_add(estimate_message_tokens(&self.history[idx]));
			if acc >= keep_recent && self.history[idx].role == MessageRole::User && idx > 0 {
				cut_idx = Some(idx);
				break;
			}
		}
		let Some(cut_idx) = cut_idx else { return; };
		// Anti re-trigger loop: a prefix holding only the previous
		// summary has nothing new to fold into it.
		let dropped_has_real = self.history[..cut_idx]
			.iter()
			.any(|message| !message.text.starts_with(COMPACTION_SUMMARY_PREFIX));
		if !dropped_has_real {
			return;
		}
		let compacted_until_seq = self.history_seqs[cut_idx - 1];
		let mut previous_summary: Option<String> = None;
		let mut conversation = String::new();
		for message in &self.history[..cut_idx] {
			if message.text.starts_with(COMPACTION_SUMMARY_PREFIX) {
				previous_summary = Some(Self::unwrap_summary_fence(
					message.text[COMPACTION_SUMMARY_PREFIX.len()..].trim(),
				));
				continue;
			}
			let role = match message.role {
				MessageRole::System => "system",
				MessageRole::User => "user",
				MessageRole::Assistant => "assistant",
				MessageRole::Tool => "tool",
			};
			conversation.push_str(&format!("[{role}] {}\n", message.text));
			for call in &message.tool_calls {
				conversation.push_str(&format!(
					"[tool call] {} {}\n",
					call.name, call.arguments
				));
			}
		}
		if conversation.len() > MAX_COMPACTION_INPUT_CHARS {
			let mut end = MAX_COMPACTION_INPUT_CHARS;
			while end > 0 && !conversation.is_char_boundary(end) {
				end -= 1;
			}
			conversation.truncate(end);
			conversation.push_str("\n[…truncated for summarization]");
		}
		let mut user_prompt = String::new();
		if let Some(previous) = &previous_summary {
			user_prompt.push_str(&format!(
				"<previous-summary>\n{previous}\n</previous-summary>\n\nUpdate that summary with the new conversation below: merge, do not nest headings.\n\n"
			));
		}
		user_prompt.push_str(&format!(
			"<conversation>\n{conversation}\n</conversation>\n\nWrite the structured summary now (Goals / Decisions / Files and commands / Current state / Next steps)."
		));
		let tokens_before = ctx.used_tokens;
		let tail_tokens: u64 = self.history[cut_idx..]
			.iter()
			.map(estimate_message_tokens)
			.sum();
		self.compaction_in_flight = true;
		let request = ModelRequest {
			model: model_id.to_string(),
			messages: vec![Message::system(COMPACTION_SYSTEM_PROMPT), Message::user(user_prompt)],
			tools: Vec::new(),
		};
		let result = self
			.model
			.stream(request, cancel.clone(), Arc::new(|_| {}))
			.await;
		let (summary, compaction_usage) = match result {
			Ok(response) => (response.text.trim().to_string(), response.usage),
			Err(error) => {
				eprintln!("[compaction] summarization failed, history kept: {error}");
				self.compaction_in_flight = false;
				return;
			},
		};
		if summary.is_empty() {
			eprintln!("[compaction] summarization returned empty, history kept");
			self.compaction_in_flight = false;
			return;
		}
		let tokens_after = estimate_message_tokens(&compaction_summary_message(&summary))
			.saturating_add(tail_tokens)
			.saturating_add(system_tokens);
		let appended = self
			.append_event(EventKind::ContextCompacted {
				summary,
				compacted_until_seq,
				tokens_before,
				tokens_after,
				model: Some(model_id.to_string()),
				usage: compaction_usage,
			})
			.await;
		self.compaction_in_flight = false;
		if let Err(error) = appended {
			eprintln!("[compaction] journal append failed, history kept: {error}");
		}
	}

	/// Strips the `<summary>` fence `compaction_summary_message` wraps a
	/// journaled summary in, so a second compaction re-summarizes the raw
	/// summary text instead of the framed presentation copy.
	fn unwrap_summary_fence(text: &str) -> String {
		let trimmed = text.trim();
		let inner = trimmed
			.strip_prefix("<summary>")
			.map(str::trim)
			.unwrap_or(trimmed);
		let inner = inner
			.strip_suffix("</summary>")
			.map(str::trim)
			.unwrap_or(inner);
		inner.to_string()
	}

	fn emit_journal_event(&self, event: &JournalEvent, context: Option<ContextUsage>) {
		if let Some(live) = project_journal_event(&self.session_id, event, context) {
			self.emit(live);
		}
	}

	async fn finish_turn(
		&mut self,
		turn_id: &str,
		status: TurnStatus,
		error: Option<ApiError>,
		reason: Option<String>,
	) -> Result<()> {
		self
			.append_event(EventKind::TurnFinished {
				turn_id: turn_id.to_string(),
				data: TurnFinishedData { status, error, reason },
			})
			.await
			.map(|_| ())
	}

	async fn read_context_file(workspace: &Arc<dyn Workspace>, path: &str) -> Option<String> {
		match workspace.read_text(path, None, None).await {
			Ok(content) if !content.trim().is_empty() => Some(content),
			_ => None,
		}
	}

	/// Builds the ordered system blocks for one turn (adapted observable
	/// behavior from OMP TS `system-prompt.ts` build order, narrowed to the
	/// workspace port): base block, then one workspace block holding cwd,
	/// model, context files and the append prompt. A non-blank config
	/// prompt wins and the workspace `.omp/SYSTEM.md` is added as a
	/// customization block after it; a blank config prompt falls through to
	/// base block (existing host/test semantics). Out-of-workspace context
	/// files come from the host adapter (`external_context_files` port):
	/// user-level files first (least authoritative), then ancestor
	/// AGENTS.md-family files farthest → nearest, then this workspace's own
	/// files — cumulative per OMP depth semantics
	/// (`system-prompt.ts:451-490` depth sort, closer last; legacy ancestor
	/// walk `crates/aragent/src/prompts.rs:572-601`), with paragraph
	/// containment dedupe below keeping the nearest restatement. Skills
	/// listing (OMP `loadSkills`, `system-prompt.ts:786-806,956` filter) is
	/// omitted: no skills source exists in the engine host crates
	/// (`aragent-engine`/`aragent-android` have no skills discovery); legacy
	/// `crates/aragent` skills code is not wired to this host — documented
	/// gap, no listing invented here.
	async fn build_context_blocks(
		workspace: Arc<dyn Workspace>,
		config: &EngineConfig,
		workspace_name: &str,
		model: &str,
	) -> Vec<String> {
		let system_prompt = config.system_prompt.clone();
		let context_files = config.context_files;
		let append_config = config.append_system_prompt.clone();
		let workspace_name = workspace_name.to_string();
		let mut blocks = Vec::new();
		let config_blank = system_prompt.trim().is_empty();
		let base = if !config_blank {
			Some(system_prompt)
		} else {
			Self::read_context_file(&workspace, ".omp/SYSTEM.md").await
		};
		if let Some(base) = base {
			blocks.push(base);
		}
		// OMP parity: a workspace SYSTEM.md customizes the base prompt
		// rather than replacing it, so it is added as its own block when
		// the config prompt is in use (blank-config fallback keeps the
		// existing host/test semantics above).
		if !config_blank {
			if let Some(custom) = Self::read_context_file(&workspace, ".omp/SYSTEM.md").await {
				if !custom.trim().is_empty() {
					blocks.push(custom);
				}
			}
		}
		let mut files: Vec<(String, String)> = Vec::new();
		if context_files {
			// Host-resolved external chain (user-level, then ancestors
			// far → near); blank contents render as absent.
			for (path, content) in workspace.external_context_files().await {
				if !content.trim().is_empty() {
					files.push((path, content));
				}
			}
			let pairs =
				[(".aragent/RULES.md", ".omp/RULES.md"), (".aragent/AGENTS.md", ".omp/AGENTS.md")];
			for (first, second) in pairs {
				if let Some(content) = Self::read_context_file(&workspace, first).await {
					files.push((first.to_string(), content));
				} else if let Some(content) = Self::read_context_file(&workspace, second).await {
					files.push((second.to_string(), content));
				}
			}
			if let Some(content) = Self::read_context_file(&workspace, "AGENTS.md").await {
				files.push(("AGENTS.md".to_string(), content));
			}
			for extra in ["CLAUDE.md", "GEMINI.md"] {
				if let Some(content) = Self::read_context_file(&workspace, extra).await {
					files.push((extra.to_string(), content));
				}
			}
			// Dedupe by paragraph containment: an earlier (less
			// authoritative) file whose paragraphs all reappear in a
			// later file is dropped (legacy `dedupe_context_files`).
			let paragraphs: Vec<Vec<String>> = files
				.iter()
				.map(|(_, content)| context_paragraphs(content))
				.collect();
			let mut kept: Vec<(String, String)> = Vec::new();
			for (index, (path, content)) in files.into_iter().enumerate() {
				let mine = &paragraphs[index];
				let contained = !mine.is_empty()
					&& paragraphs.iter().skip(index + 1).any(|later| {
						later.len() >= mine.len()
							&& later.windows(mine.len()).any(|window| window == mine.as_slice())
					});
				if !contained {
					kept.push((path, content));
				}
			}
			// Caps keep the most authoritative tail (list order is
			// least → most authoritative): drop from the front to fit the
			// file count, then spend the byte budget from the tail back.
			// When caps do not bind (the common case) output is unchanged.
			if kept.len() > MAX_CONTEXT_FILES {
				kept.drain(..kept.len() - MAX_CONTEXT_FILES);
			}
			let mut total = 0usize;
			let mut chosen: Vec<(String, String)> = Vec::new();
			for (path, content) in kept.into_iter().rev() {
				let text = truncate_context_bytes(&content, MAX_CONTEXT_FILE_BYTES);
				if total + text.len() > MAX_CONTEXT_TOTAL_BYTES {
					break;
				}
				total += text.len();
				chosen.push((path, text));
			}
			chosen.reverse();
			files = chosen;
		}
		let mut append = match &append_config {
			Some(value) if !value.trim().is_empty() => Some(value.clone()),
			_ => None,
		};
		if append.is_none() {
			append = Self::read_context_file(&workspace, ".aragent/APPEND_SYSTEM.md").await;
		}
		if append.is_none() {
			append = Self::read_context_file(&workspace, ".omp/APPEND_SYSTEM.md").await;
		}
		if !blocks.is_empty() || !files.is_empty() || append.is_some() {
			let mut block = format!("## Workspace\n- workspace: {}\n\nThe following project context files are part of the workspace instructions and MUST be followed:", workspace_name);
			if !model.trim().is_empty() {
				block.push_str(&format!("\n- Model: {}", model.trim()));
			}
			for (path, content) in &files {
				block.push_str(&format!("\n<file path=\"{}\">\n{}\n</file>", path, content.trim()));
			}
			if let Some(append) = &append {
				block.push_str("\n\n");
				block.push_str(append.trim());
			}
			blocks.push(block);
		}
		blocks
	}

	/// Journals every queued steer into history under the running turn
	/// (OMP TS `agent-loop.ts:1449-1458`: steering is folded into the next
	/// model call of the same run; a steer forces another iteration at the
	/// stop boundary instead of finishing). Returns whether any steer was
	/// absorbed. Steers arriving during the awaits stay queued for the
	/// next boundary. On a journal error the failed steer's idempotency
	/// record (still seq=None) is dropped from both record maps so the
	/// prompt_id may be retried, unabsorbed steers are requeued in FIFO
	/// order ahead of newer arrivals, and the error fails the turn.
	async fn absorb_steers(
		&mut self,
		turn_id: &str,
		shared_records: &Arc<std::sync::Mutex<HashMap<String, PromptRecord>>>,
		cancel: &CancelSignal,
	) -> Result<bool> {
		if is_cancelled(cancel) {
			return Ok(false);
		}
		let mut pending: std::collections::VecDeque<QueuedPrompt> = self
			.pending_followups
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.drain(..)
			.collect();
		let mut absorbed = false;
		while let Some(steer) = pending.pop_front() {
			if is_cancelled(cancel) {
				let mut queue = self
					.pending_followups
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				while let Some(rest) = pending.pop_back() {
					queue.push_front(rest);
				}
				queue.push_front(steer);
				return Ok(absorbed);
			}
			let append = self
				.append_event(EventKind::UserMessage {
					turn_id: turn_id.to_string(),
					data: UserMessageData {
						text: steer.input.text.clone(),
						prompt_id: Some(steer.input.prompt_id.clone()),
						attachments: steer.input.attachments.clone(),
					},
				})
				.await;
			match append {
				Ok(event) => {
					let mut shared = shared_records
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner);
					shared.insert(
						steer.input.prompt_id.clone(),
						PromptRecord {
							text: steer.input.text.clone(),
							turn_id: turn_id.to_string(),
							attachments: steer.input.attachments.clone(),
							seq: Some(event.seq),
						},
					);
					evict_oldest_prompt_records(&mut shared);
					absorbed = true;
				},
				Err(error) => {
					if self
						.prompt_records
						.get(&steer.input.prompt_id)
						.is_some_and(|record| record.seq.is_none())
					{
						self.prompt_records.remove(&steer.input.prompt_id);
					}
					let mut shared = shared_records
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner);
					if shared
						.get(&steer.input.prompt_id)
						.is_some_and(|record| record.seq.is_none())
					{
						shared.remove(&steer.input.prompt_id);
					}
					drop(shared);
					let mut queue = self
						.pending_followups
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner);
					while let Some(rest) = pending.pop_back() {
						queue.push_front(rest);
					}
					return Err(error);
				},
			}
		}
		Ok(absorbed)
	}

	/// Whether a steer is queued right now (mid-batch skip probe; the
	/// queue itself is drained only at the loop-top boundary).
	fn has_pending_steer(&self) -> bool {
		!self
			.pending_followups
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.is_empty()
	}

	/// Usage a gateway attached to a failed attempt's error details as
	/// typed `{"usage": {...}}` JSON (router stream errors): billed
	/// tokens the provider already reported before the failure.
	fn usage_from_error_details(error: &ApiError) -> Option<ModelUsage> {
		let usage: ModelUsage = serde_json::from_value(error.details.as_ref()?.get("usage")?.clone()).ok()?;
		(usage.has_token_counts() || usage.cost.is_some() || usage.premium_requests.is_some())
			.then_some(usage)
	}

	/// Journals billed usage (and any reasoning) accumulated from
	/// empty attempts as a synthetic assistant row before a terminal
	/// failure, so journal folds count tokens the provider billed even
	/// though no actionable reply was produced. No-op when nothing was
	/// billed and no reasoning is carried.
	async fn journal_pending_attempt_usage(
		&mut self,
		turn_id: &str,
		model: &str,
		usage: &Option<ModelUsage>,
		reasoning: &str,
	) -> Result<()> {
		let billed = usage.as_ref().is_some_and(|usage| {
			usage.has_token_counts() || usage.cost.is_some() || usage.premium_requests.is_some()
		});
		if !billed && reasoning.trim().is_empty() {
			return Ok(());
		}
		self
			.append_event(EventKind::AssistantMessage {
				turn_id: turn_id.to_string(),
				data: AssistantMessageData {
					text: String::new(),
					tool_calls: Vec::new(),
					reasoning: reasoning.to_string(),
					usage: usage.clone(),
					model: Some(model.to_string()),
					synthetic: true,
				},
			})
			.await
			.map(|_| ())
	}

	async fn run_turn(
		&mut self,
		input: &TurnPromptInput,
		turn_id: &str,
		cancel: CancelSignal,
		shared_records: &Arc<std::sync::Mutex<HashMap<String, PromptRecord>>>,
	) -> Result<()> {
		let max_steps = self.config.max_steps.max(1);
		let mut steps = 0usize;
		let mut empty_stops = 0usize;
		// Usage billed by failed/empty attempts in this turn, folded
		// into the next journaled assistant (or a terminal-failure
		// assistant) so journal folds count every billed token.
		let mut pending_usage: Option<ModelUsage> = None;
		let mut pending_reasoning = String::new();
		let context_blocks = Self::build_context_blocks(
			Arc::clone(&self.workspace),
			&self.config,
			&self.workspace_name,
			&input.model,
		)
		.await;
		let system_tokens: u64 = context_blocks
			.iter()
			.map(|block| u64::try_from(block.len() / 4).unwrap_or(u64::MAX))
			.sum();
		loop {
			if is_cancelled(&cancel) {
				self.journal_pending_attempt_usage(turn_id, &input.model, &pending_usage, &pending_reasoning).await?;
				return self
					.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
					.await;
			}
			if steps >= max_steps {
				self.journal_pending_attempt_usage(turn_id, &input.model, &pending_usage, &pending_reasoning).await?;
				return self
					.finish_turn(turn_id, TurnStatus::Failed, None, Some("max_steps".to_string()))
					.await;
			}
			steps += 1;
			// Steer boundary (OMP TS `agent-loop.ts:1040-1044,1449-1458`):
			// fold queued steers in before this model call, after the
			// previous tool batch. Cancel/max-steps above leave the queue
			// intact for the follow-up drain at the actor loop top.
			self.absorb_steers(turn_id, shared_records, &cancel).await?;
			if is_cancelled(&cancel) {
				self.journal_pending_attempt_usage(turn_id, &input.model, &pending_usage, &pending_reasoning).await?;
				return self
					.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
					.await;
			}
			// Compaction boundary: previous step's tool batch is done and
			// the last assistant usage may have crossed the threshold —
			// never mid-tool-execution. Cheap no-op below threshold.
			self
				.maybe_compact_history(&input.model, &cancel, system_tokens)
				.await;
			if is_cancelled(&cancel) {
				self.journal_pending_attempt_usage(turn_id, &input.model, &pending_usage, &pending_reasoning).await?;
				return self
					.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
					.await;
			}

			let mut messages: Vec<Message> = context_blocks
				.iter()
				.map(|block| Message::system(block.clone()))
				.collect();
			let mut history = sanitize_history(&self.history);
			// Date/cwd reminder is unconditional (OMP `date-cwd-reminder.ts`
			// behavior via `prepend_date_cwd`): it must not depend on any
			// context block existing.
			prepend_date_cwd(&mut history, &self.workspace_name);
			messages.extend(history);
			let request =
				ModelRequest { model: input.model.clone(), messages, tools: tool_definitions() };
			let attempt_reasoning = Arc::new(std::sync::Mutex::new(String::new()));
			// Retry attempt counter shared with the delta closure: a
			// retried stream reuses tool slots, so `tool.arguments_delta`
			// previews are keyed by attempt as well as slot.
			let stream_attempt = Arc::new(AtomicU32::new(0));
			// Any live delta emitted by the current attempt (text,
			// reasoning, or tool-arguments preview): a retryable error
			// after emission must not replay the request, because the
			// already-emitted deltas cannot be retracted (OMP TS
			// `turn-recovery.ts:1091` replay-unsafe veto).
			let attempt_emitted = Arc::new(AtomicBool::new(false));
			// First-delta stamp for this step's attempts (reset per
			// attempt below); measured TTFT is attempt-start → first
			// `on_delta` fire (OMP TS usage-row.ts:61-63).
			let first_delta_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
			let on_delta: DeltaCallback = {
				let sink = self.sink.clone();
				let session_id = self.session_id.clone();
				let attempt_reasoning = Arc::clone(&attempt_reasoning);
				let stream_attempt = Arc::clone(&stream_attempt);
				let attempt_emitted = Arc::clone(&attempt_emitted);
				let first_delta_at = Arc::clone(&first_delta_at);
				let turn_id = turn_id.to_string();
				Arc::new(move |delta: ModelDelta| {
					{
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
								session_id: session_id.clone(),
								turn_id: turn_id.clone(),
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
								session_id: session_id.clone(),
								turn_id: turn_id.clone(),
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
								session_id: session_id.clone(),
								turn_id: turn_id.clone(),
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
			};
			let mut attempt = 0u32;
			let mut attempt_started_at = Instant::now();
			let mut response = loop {
				attempt_reasoning
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.clear();
				*first_delta_at
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner) = None;
				attempt_emitted.store(false, Ordering::Relaxed);
				attempt_started_at = Instant::now();
				match self
					.model
					.stream(request.clone(), cancel.clone(), on_delta.clone())
					.await
				{
					Ok(response) => break response,
					Err(error) => {
						// Billed usage/reasoning from this failed attempt
						// (attached to the error by the gateway) joins the
						// pending fold so retry/terminal paths count it.
						if let Some(usage) = Self::usage_from_error_details(&error) {
							add_usage(&mut pending_usage, &usage);
						}
						{
							let reasoning = attempt_reasoning
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner)
								.clone();
							if !reasoning.trim().is_empty() {
								pending_reasoning = reasoning;
							}
						}
						if is_cancelled(&cancel) || error.code == ErrorCode::Cancelled {
							self.journal_pending_attempt_usage(turn_id, &input.model, &pending_usage, &pending_reasoning).await?;
							return self
								.finish_turn(
									turn_id,
									TurnStatus::Cancelled,
									None,
									Some("cancelled".to_string()),
								)
								.await;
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
						if attempt_emitted.load(Ordering::Relaxed)
							|| !retryable || attempt >= self.config.stream_retries
						{
							// Billed usage from earlier empty attempts and
							// this failed attempt belongs in the journal.
							self
								.journal_pending_attempt_usage(
									turn_id,
									&input.model,
									&pending_usage,
									&pending_reasoning,
								)
								.await?;
							return self
								.finish_turn(turn_id, TurnStatus::Failed, Some(error), None)
								.await;
						}
						attempt += 1;
						stream_attempt.store(attempt, Ordering::Relaxed);
						let backoff = std::time::Duration::from_millis(500u64 << (attempt - 1).min(4))
							.max(retry_after);
						let mut cancel_wait = cancel.clone();
						tokio::select! {
							_ = tokio::time::sleep(backoff) => {},
							_ = wait_cancelled(&mut cancel_wait) => {
								self.journal_pending_attempt_usage(turn_id, &input.model, &pending_usage, &pending_reasoning).await?;
								return self
									.finish_turn(
										turn_id,
										TurnStatus::Cancelled,
										None,
										Some("cancelled".to_string()),
									)
									.await;
							},
						}
					},
				}
			};
			if is_cancelled(&cancel) {
				if let Some(usage) = &response.usage {
					add_usage(&mut pending_usage, usage);
				}
				if pending_reasoning.trim().is_empty() {
					pending_reasoning = if !response.reasoning.trim().is_empty() {
						response.reasoning.clone()
					} else {
						attempt_reasoning
							.lock()
							.unwrap_or_else(std::sync::PoisonError::into_inner)
							.clone()
					};
				}
				self.journal_pending_attempt_usage(turn_id, &input.model, &pending_usage, &pending_reasoning).await?;
				return self
					.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
					.await;
			}
			let truncated = response.finish_reason.as_deref().is_some_and(|reason| {
				reason.eq_ignore_ascii_case("length") || reason.eq_ignore_ascii_case("max_tokens")
			});
			// Per-request timing (OMP TS usage-row.ts:61-69): stamp the
			// successful attempt's TTFT/duration onto its usage so turn
			// folds can sum durations and footers can show TTFT when
			// measured. A usage-less response gains a timing-only record
			// (measured values only — no token counts are invented).
			let first_delta = *first_delta_at.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
			let usage = response.usage.get_or_insert_with(ModelUsage::default);
			if usage.ttft_ms.is_none() {
				usage.ttft_ms = first_delta.map(|at| {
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
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner)
						.clone()
				} else {
					response.reasoning
				},
				usage: response.usage,
				model: Some(input.model.clone()),
				synthetic: false,
			};
			// Actionable = visible text or tool calls (OMP TS
			// `turn-recovery.ts:666-674`): reasoning alone is an empty
			// stop (no signature-backed thinking exists on this wire),
			// retried a few times, then terminal — never a silent
			// successful completion (`turn-recovery.ts:675-750`).
			if assistant_data.text.trim().is_empty() && assistant_data.tool_calls.is_empty() {
				if let Some(usage) = &assistant_data.usage {
					add_usage(&mut pending_usage, usage);
				}
				if !assistant_data.reasoning.trim().is_empty() {
					pending_reasoning = assistant_data.reasoning.clone();
				}
				empty_stops += 1;
				if empty_stops < 3 {
					continue;
				}
				// Stop boundary: a queued steer forces another model call
				// in this turn (OMP TS `agent-loop.ts:1455-1458,1478-1483`).
				if self.absorb_steers(turn_id, shared_records, &cancel).await? {
					continue;
				}
				if is_cancelled(&cancel) {
					self.journal_pending_attempt_usage(turn_id, &input.model, &pending_usage, &pending_reasoning).await?;
					return self
						.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
						.await;
				}
				self
					.journal_pending_attempt_usage(
						turn_id,
						&input.model,
						&pending_usage,
						&pending_reasoning,
					)
					.await?;
				return self
					.finish_turn(
						turn_id,
						TurnStatus::Failed,
						Some(ApiError::new(
							ErrorCode::Protocol,
							"provider returned an empty response (no text or tool calls) 3 times; giving up",
						)),
						Some("empty_stop".to_string()),
					)
					.await;
			}
			// Fold billed usage from earlier empty attempts into this
			// journaled assistant so turn/session folds count it. The
			// pre-fold clone is this attempt's own usage: it (not the
			// folded sum) drives context percent/compaction.
			let response_usage = assistant_data.usage.clone();
			if let Some(pending) = pending_usage.take() {
				add_usage(&mut assistant_data.usage, &pending);
			}
			pending_reasoning.clear();
			empty_stops = 0;
			self
				.append_event_with_context(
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
				self
					.maybe_compact_history(&input.model, &cancel, system_tokens)
					.await;
				// Stop boundary (OMP TS `agent-loop.ts:1455-1458,1478-1483`):
				// steering forces another turn in the same run; without a
				// steer the turn completes. A late steer landing after this
				// check but before turn.finished is drained as a follow-up
				// by the actor loop top.
				if self.absorb_steers(turn_id, shared_records, &cancel).await? {
					continue;
				}
				if is_cancelled(&cancel) {
					self.journal_pending_attempt_usage(turn_id, &input.model, &pending_usage, &pending_reasoning).await?;
					return self
						.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
						.await;
				}
				return self
					.finish_turn(turn_id, TurnStatus::Completed, None, None)
					.await;
			}
			if truncated {
				// OMP parity: a length-truncated response may carry partial
				// tool calls — never execute them; journal skipped results
				// with guidance and let the model continue with smaller pieces.
				let guidance = "tool call skipped: response truncated (finish_reason=length); do not re-emit the same large payload — split it into smaller pieces";
				for call in &assistant_data.tool_calls {
					self.append_tool_result(
						turn_id,
						call,
						&ToolExecution::failed(ApiError::invalid_request(guidance)),
					)
					.await?;
				}
				continue;
			}

			let mut cancelled = false;
			let tool_calls = &assistant_data.tool_calls;
			let mut call_index = 0usize;
			while call_index < tool_calls.len() {
				let call = &tool_calls[call_index];
				if cancelled || is_cancelled(&cancel) {
					cancelled = true;
					self
						.append_tool_result(turn_id, call, &ToolExecution::failed(ApiError::cancelled()))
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
						};
						self
							.append_tool_result(turn_id, remaining, &execution)
							.await?;
					}
					break;
				}

				// A maximal run of consecutive read-only calls (see
				// `is_read_only_tool`) that all pass the `execute_call`
				// preflight runs concurrently, bounded by
				// `MAX_CONCURRENT_READ_ONLY_TOOLS`. Anything else —
				// mutating tools, a run of one, ineligible calls
				// (`Ask`/`Deny`/invalid) — falls through to the unchanged
				// sequential `execute_call` path below, so mixed batches
				// keep their relative order and sequential semantics.
				if is_read_only_tool(&call.name) {
					let mut run_end = call_index;
					while run_end < tool_calls.len()
						&& is_read_only_tool(&tool_calls[run_end].name)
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
							});
						}
						let ports = ReadOnlyPorts {
							workspace: Arc::clone(&self.workspace),
							file_search: Arc::clone(&self.file_search),
							max_output_bytes: self.config.max_output_bytes,
						};
						let executions =
							Self::execute_read_only_run_concurrent(ports, run, &cancel).await;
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

				let execution = self.execute_call(call, &cancel, &mut cancelled).await?;
				self.append_tool_result(turn_id, call, &execution).await?;
				call_index += 1;
			}

			if cancelled || is_cancelled(&cancel) {
				self.journal_pending_attempt_usage(turn_id, &input.model, &pending_usage, &pending_reasoning).await?;
				return self
					.finish_turn(turn_id, TurnStatus::Cancelled, None, Some("cancelled".to_string()))
					.await;
			}
		}
	}

	async fn append_tool_result(
		&mut self,
		turn_id: &str,
		call: &ToolCall,
		execution: &ToolExecution,
	) -> Result<()> {
		self
			.append_event(EventKind::ToolResult {
				turn_id: turn_id.to_string(),
				data: ToolResultData {
					call_id: call.id.clone(),
					name: Some(call.name.clone()),
					ok: execution.ok,
					content: execution.content.clone(),
					error: execution.error.clone(),
					truncated: execution.truncated,
					edit_context_before: execution.edit_context_before.clone(),
					edit_context_after: execution.edit_context_after.clone(),
					details: execution.details.clone(),
				},
			})
			.await
			.map(|_| ())
	}

	async fn execute_call(
		&mut self,
		call: &ToolCall,
		cancel: &CancelSignal,
		cancelled: &mut bool,
	) -> Result<ToolExecution> {
		// `ToolStarted` at entry, before validation/policy, so denied or
		// invalid calls pair start+result for live consumers too
		// (journal unchanged; the concurrent read-only path emits its
		// own starts and never reaches here).
		self.emit(AgentEvent::ToolStarted {
			session_id: self.session_id.clone(),
			call_id: call.id.clone(),
			name: call.name.clone(),
			arguments: call.arguments.clone(),
			args_summary: summarize_tool(&call.name, &call.arguments),
		});
		if call.id.trim().is_empty() {
			return Ok(ToolExecution::failed(ApiError::invalid_request("missing tool call id")));
		}
		if let Err(error) = validate_tool_arguments(&call.name, &call.arguments, &self.config) {
			return Ok(ToolExecution::failed(error));
		}
		let action = self.policy.evaluate(&call.name, &call.arguments);
		match action {
			PolicyAction::Deny => {
				return Ok(ToolExecution::failed(ApiError::new(
					ErrorCode::Denied,
					"tool denied by policy",
				)));
			},
			PolicyAction::Ask => {
				let prompt = ApprovalPrompt {
					session_id: self.session_id.clone(),
					call_id: call.id.clone(),
					tool: call.name.clone(),
					summary: approval_prompt_text(&call.name, &call.arguments),
					arguments: call.arguments.clone(),
				};
				match self.approval.request(prompt, cancel.clone()).await {
					ApprovalDecision::Allow => {},
					ApprovalDecision::Deny => {
						return Ok(ToolExecution::failed(ApiError::new(
							ErrorCode::Denied,
							"approval denied",
						)));
					},
					ApprovalDecision::Cancelled => {
						*cancelled = true;
						return Ok(ToolExecution::failed(ApiError::cancelled()));
					},
				}
			},
			PolicyAction::Allow => {},
		}

		// Started already emitted at entry (above).
		let execution = match self
			.execute_tool_inner(&call.name, &call.arguments, cancel, &call.id)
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
		// A completed execution keeps its real result even if cancel
		// landed while it ran; the batch loop ends cancelled before
		// the next not-started tool.
		Ok(execution)
	}

	/// A read-only call may join a concurrent run only under the same
	/// preconditions `execute_call` checks before emitting `ToolStarted`:
	/// non-empty id, valid arguments, and an unconditional `Allow` policy
	/// verdict. `Ask` (interactive approval) and `Deny` calls stay on the
	/// sequential path, which re-checks them and preserves their exact
	/// legacy result/event behavior.
	fn read_only_call_is_concurrent_eligible(&self, call: &ToolCall) -> bool {
		!call.id.trim().is_empty()
			&& validate_tool_arguments(&call.name, &call.arguments, &self.config).is_ok()
			&& self.policy.evaluate(&call.name, &call.arguments) == PolicyAction::Allow
	}

	/// Executes one preflighted run of consecutive read-only calls with at
	/// most `MAX_CONCURRENT_READ_ONLY_TOOLS` in flight (sliding window over
	/// a `JoinSet`). The caller has already emitted `ToolStarted` for every
	/// call in call order; results are returned indexed by call position
	/// (not completion order) so the caller can journal them in call
	/// order. Each task races its port call against `wait_cancelled` on a
	/// cloned `CancelSignal`: `FileSearch` methods also receive the signal
	/// directly, while the `Workspace::read_text` port takes no signal, so
	/// the race is what drops an in-flight read promptly on cancellation
	/// (shutdown drops the `JoinSet`, aborting any stragglers).
	async fn execute_read_only_run_concurrent(
		ports_template: ReadOnlyPorts,
		calls: &[ToolCall],
		cancel: &CancelSignal,
	) -> Vec<ToolExecution> {
		let mut results: Vec<Option<ToolExecution>> = calls.iter().map(|_| None).collect();
		let mut join_set = tokio::task::JoinSet::new();
		let mut next_index = 0usize;
		while next_index < calls.len() || !join_set.is_empty() {
			while next_index < calls.len() && join_set.len() < MAX_CONCURRENT_READ_ONLY_TOOLS {
				let index = next_index;
				next_index += 1;
				let ports = ReadOnlyPorts {
					workspace: Arc::clone(&ports_template.workspace),
					file_search: Arc::clone(&ports_template.file_search),
					max_output_bytes: ports_template.max_output_bytes,
				};
				let name = calls[index].name.clone();
				let args = calls[index].arguments.clone();
				let mut cancel_wait = cancel.clone();
				let tool_cancel = cancel.clone();
				join_set.spawn(async move {
					let result = tokio::select! {
						biased;
						result = ports.execute_read_only_tool(&name, &args, &tool_cancel) => result,
						_ = wait_cancelled(&mut cancel_wait) => Err(ApiError::cancelled()),
					};
					let execution = match result {
						Ok(execution) => execution,
						Err(error) => {
							if is_cancelled(&tool_cancel) || error.code == ErrorCode::Cancelled {
								ToolExecution::failed(ApiError::cancelled())
							} else {
								ToolExecution::failed(error)
							}
						},
					};
					(index, execution)
				});
			}
			match join_set.join_next().await {
				Some(Ok((index, execution))) => results[index] = Some(execution),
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

	async fn execute_tool(
		&mut self,
		name: &str,
		args: &Value,
		cancel: &CancelSignal,
	) -> Result<ToolExecution> {
		self.execute_tool_inner(name, args, cancel, "").await
	}

	/// A non-empty `call_id` (the live `execute_call` path) wires shell
	/// progress to `tool.update` events in the bash branch; direct
	/// callers pass "" and keep the buffered path.
	async fn execute_tool_inner(
		&mut self,
		name: &str,
		args: &Value,
		cancel: &CancelSignal,
		call_id: &str,
	) -> Result<ToolExecution> {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		if is_read_only_tool(name) {
			let ports = ReadOnlyPorts {
				workspace: Arc::clone(&self.workspace),
				file_search: Arc::clone(&self.file_search),
				max_output_bytes: self.config.max_output_bytes,
			};
			return ports.execute_read_only_tool(name, args, cancel).await;
		}
		let max = self.config.max_output_bytes;
		match name {
			"write" => {
				let path = required_nonempty_str(args, "path")?;
				let content = required_str(args, "content")?;
				// Staged-action devices (legacy pending.rs RESOLVE/REJECT):
				// writing a reason to xd://resolve applies the head staged
				// ast_edit preview; xd://reject discards it. Neither ever
				// touches a workspace file at that literal path.
				let device = path.trim();
				if device.eq_ignore_ascii_case("xd://resolve") {
					return self.execute_ast_edit_resolve(content).await;
				}
				if device.eq_ignore_ascii_case("xd://reject") {
					return Ok(self.execute_ast_edit_reject(content));
				}
				// Overwrite diff (mirror of the edit arm): pre-read the
				// current content so the result can carry a numbered
				// diff. Bounded by MAX_DIFF_SOURCE_BYTES on both sides —
				// an oversized pre-read (the host workspace window-reads
				// past its read cap, so the text would be partial) or an
				// oversized new content skips the diff silently, and a
				// failed pre-read (new file) keeps the plain `ok` result.
				let pre_write = if content.len() <= MAX_DIFF_SOURCE_BYTES {
					self.workspace
						.read_text(path, None, None)
						.await
						.ok()
						.filter(|pre| pre.len() <= MAX_DIFF_SOURCE_BYTES)
				} else {
					None
				};
				self.workspace.write_text(path, content).await?;
				Ok(match pre_write {
					Some(pre_write) => {
						ToolExecution::success("ok".to_string(), false)
							.with_details(Some(details_with_diff(path, &pre_write, content)))
					},
					None => ToolExecution::success("ok".to_string(), false),
				})
			},
			"edit" => {
				let path = required_nonempty_str(args, "path")?;
				let old = required_present_str(args, "old")?;
				let new = required_str(args, "new")?;
				let pre_edit = self.workspace.read_text(path, None, None).await?;
				self.workspace.edit_text(path, old, new).await?;
				let (edit_context_before, edit_context_after) = edit_context(&pre_edit, old);
				// Numbered diff (OMP TS generateDiffString shaped, see
				// numbered_diff): prefer the post-edit bytes over an
				// args-synthesized diff; a failed re-read synthesizes the
				// post-edit bytes in memory instead (`edit_text` guarantees
				// exactly one occurrence, so `replacen` reproduces it) —
				// no extra IO and the diff is never dropped silently.
				let post_edit = match self.workspace.read_text(path, None, None).await {
					Ok(post_edit) => post_edit,
					Err(_) => pre_edit.replacen(old, new, 1),
				};
				let details = details_with_diff(path, &pre_edit, &post_edit);
				Ok(ToolExecution::success("ok".to_string(), false)
					.with_edit_context(edit_context_before, edit_context_after)
					.with_details(Some(details)))
			},
			"bash" => {
				let command = required_nonempty_str(args, "command")?;
				// OMP parity (bash.ts:319-342): `cwd` is always in the schema
				// and runs the command in a subshell, so the persistent
				// shell's cwd is untouched. `pty`/`async` are documented
				// remaining gaps: true values are rejected explicitly, not
				// silently ignored (false keeps the default behavior).
				ensure_bash_pty_async_supported(args)?;
				let cwd = optional_str(args, "cwd")?;
				if cwd.is_some_and(|value| value.trim().is_empty()) {
					return Err(ApiError::invalid_request("bash cwd must not be empty"));
				}
				let wrapped;
				let command = if let Some(cwd) = cwd {
					wrapped = bash_command_with_cwd(command, cwd, self.workspace.root());
					wrapped.as_str()
				} else {
					command
				};
				// OMP parity: model-settable timeout in seconds, clamped
				// 1..=3600 (TOOL_TIMEOUTS.bash); 0 disables; absent = host default.
				let timeout = optional_usize(args, "timeout")?.map(|seconds| {
					if seconds == 0 {
						std::time::Duration::ZERO
					} else {
						std::time::Duration::from_secs(u64::try_from(seconds.min(3600)).unwrap_or(3600))
					}
				});
				let (progress, progress_buffer) = if call_id.is_empty() {
					(None, None)
				} else {
					let (callback, buffer) = self.tool_progress_callback(call_id);
					(Some(callback), Some(buffer))
				};
				let outcome = self
					.shell
					.exec_with_progress(command, timeout, cancel.clone(), progress)
					.await;
				if let Some(buffer) = &progress_buffer {
					self.flush_tool_progress(buffer, call_id);
				}
				let output = outcome?;
				// Completed output keeps its real result even if cancel
				// landed while the command ran (entry check above stays).
				let combined = combine_output(&output);
				let (mut content, truncated) = truncate_text(&combined, max);
				if content.is_empty() {
					content = "(no output)".to_string();
				}
				// OMP bash.ts append rules: the (possibly "(no output)")
				// body always gains `\n\nCommand exited with code {n}` on
				// nonzero exit; timeouts gain the bracketed seconds line.
				if output.timed_out {
					content.push_str("\n\n");
					content.push_str(&command_timeout_notice(timeout));
				} else if let Some(code) = output.exit_code {
					if code != 0 {
						content.push_str(&format!("\n\nCommand exited with code {code}"));
					}
				} else {
					content.push_str("\n[Exit code: unknown]");
				}
				let mut execution = ToolExecution {
					ok: true,
					content: Some(content),
					error: None,
					truncated,
					edit_context_before: None,
					edit_context_after: None,
					details: None,
				};
				execution.truncated = execution.truncated || output.truncated;
				if output.timed_out {
					execution.ok = false;
					execution.error = Some(ApiError::new(ErrorCode::Timeout, "command timed out"));
				} else if output.exit_code != Some(0) {
					execution.ok = false;
					execution.error = Some(ApiError::new(
						ErrorCode::CommandFailed,
						format!("command exited with {:?}", output.exit_code),
					));
				}
				Ok(execution)
			},
			// todo: state machine adapted from crates/pi-agent/src/tools/todo.rs
			// (phases init/start/done/block/append/view and friends); state is
			// the actor's in-memory Vec, result is the JSON phases text.
			"todo" => Ok(self.execute_todo(args)),
			// think: stateless scratchpad adapted from
			// crates/pi-agent/src/tools/think.rs:51-62 — the result is the
			// opaque legacy marker and the thoughts are never stored.
			"think" => {
				let _ = required_str(args, "thoughts")?;
				Ok(ToolExecution::success("------".to_string(), false)
					.with_details(Some(json!({"recorded": true}))))
			},
			// web_search: one configured gateway via the WebSearchPort
			// (legacy gateway_search, crates/pi-agent/src/tools/web_search.rs
			// :644-695; OMP formatForLLM shape comes from the adapter).
			// Sequential path on purpose: network latency must not hold a
			// concurrent read-only slot.
			"web_search" => {
				let query = required_nonempty_str(args, "query")?.trim().to_string();
				let recency = optional_str(args, "recency")?.map(str::to_string);
				// OMP schema aliases (web/search/index.ts:42-48):
				// `num_search_results` aliases `limit` (explicit `limit` wins);
				// `max_tokens` is accepted for schema parity — this host's
				// gateway has no token knob to forward, and engine output
				// truncation still bounds the result.
				let _ = optional_usize(args, "max_tokens")?;
				// `temperature` likewise: accepted, validated as a number, ignored.
				let _ = optional_f64(args, "temperature")?;
				let limit = optional_usize(args, "limit")?
					.or(optional_usize(args, "num_search_results")?)
					.map(|value| {
						if value == 0 {
							DEFAULT_WEB_SEARCH_LIMIT
						} else {
							value.clamp(1, MAX_WEB_SEARCH_LIMIT)
						}
					})
					.unwrap_or(DEFAULT_WEB_SEARCH_LIMIT);
				let request =
					WebSearchRequest { query: query.clone(), recency: recency.clone(), limit };
				let text = self.web_search.search(&request, cancel.clone()).await?;
				// Completed search keeps its real result even if cancel
				// landed while it ran (entry check above stays).
				let (content, truncated) = truncate_head(&text, max);
				let mut details = json!({"query": query, "backend": "gateway"});
				if let Some(recency) = recency {
					details["recency"] = json!(recency);
				}
				Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
			},
			// ask: exclusive interactive round-trip (OMP ask.ts; legacy
			// crates/pi-agent/src/tools/ask.rs:408-518 narrowed to
			// selected/custom answers — no note/timed_out/chat-redirect).
			"ask" => {
				let questions = parse_ask_questions(args)?;
				let prompt = AskPrompt {
					session_id: self.session_id.clone(),
					call_id: call_id.to_string(),
					questions: questions.clone(),
				};
				match self.ask.ask(prompt, cancel.clone()).await {
					AskOutcome::Cancelled => {
						// Dismissed/unavailable ask aborts the turn (OMP
						// TS `ask.ts` `context.abort()`): signal the
						// running turn's cancel watch via the slot so the
						// batch ends instead of executing remaining tools.
						// No-op outside a live turn (direct test calls).
						signal_cancel(&self.cancel_slot);
						Ok(ToolExecution {
						ok: false,
						content: Some("(cancelled)".to_string()),
						error: Some(ApiError::cancelled()),
						truncated: false,
						edit_context_before: None,
						edit_context_after: None,
						details: Some(json!({"cancelled": true})),
						})
					},
					AskOutcome::Answered(answers) => {
						if answers.len() != questions.len()
							|| answers.iter().zip(&questions).any(|(a, q)| a.id != q.id)
						{
							return Err(ApiError::internal(
								"ask dialog returned answers that do not match the requested questions",
							));
						}
						let content = format_ask_answers(&questions, &answers);
						let details = json!({
							"questions": serde_json::to_value(&questions).unwrap_or(Value::Null),
							"answers": serde_json::to_value(&answers).unwrap_or(Value::Null),
						});
						let (content, truncated) = truncate_text(&content, max);
						Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
					},
				}
			},
			// ast_edit: dry-run preview staged in-session (legacy
			// crates/pi-agent/src/tools/ast_edit.rs:137-382 plain-line
			// rendering; no hashline tags in this slice).
			"ast_edit" => {
				let ops = parse_ast_edit_ops(args)?;
				let paths = parse_ast_edit_paths(args)?;
				let preview = self.file_search.ast_edit_preview(&ops, &paths, cancel.clone()).await?;
				Ok(self.stage_ast_edit(preview, max))
			},
			// eval: stateless python3 cell via Workspace+Shell ports
			// (OMP eval py backend narrowed: no persistent kernel, no
			// js/rb/jl, reset is a no-op — see tool description).
			"eval" => {
				let code = required_str(args, "code")?;
				// OMP parity (eval.ts:97): timeout 0 disables the cell
				// deadline (Duration::ZERO = no deadline in the shell port).
				let timeout = eval_timeout_duration(args)?;
				let file = format!("{}{}", ".aragent-eval-", unique_id("e"));
				let file = format!("{file}.py");
				self.workspace.write_text(&file, code).await?;
				// The shared shell's cwd drifts after `cd`, so run the
				// cell by absolute path when the workspace exposes its
				// root; rm runs even when python3 is missing/fails so no
				// temp cell is left behind on a shell that supports rm.
				let target = self
					.workspace
					.root()
					.map(|root| root.join(&file).to_string_lossy().into_owned())
					.unwrap_or_else(|| file.clone());
				let quoted = shell_single_quote(&target);
				let command = format!("python3 -u {quoted}; __ec=$?; rm -f {quoted}; exit $__ec");
				let outcome = self.shell.exec(&command, Some(timeout), cancel.clone()).await;
				// Cleanup runs on a fresh uncancelled token: with the
				// turn's token the shell would refuse to start after a
				// cancel and the temp cell would survive.
				let cleanup_cancel = watch::channel(false).1;
				if outcome.is_err() {
					let _ = self
						.shell
						.exec(
							&format!("rm -f {quoted}"),
							Some(Duration::from_secs(10)),
							cleanup_cancel.clone(),
						)
						.await;
				}
				let output = outcome?;
				if output.timed_out || is_cancelled(cancel) {
					let _ = self
						.shell
						.exec(
							&format!("rm -f {quoted}"),
							Some(Duration::from_secs(10)),
							cleanup_cancel.clone(),
						)
						.await;
				}
				let combined = combine_output(&output);
				let (mut content, truncated) = truncate_text(&combined, max);
				// OMP eval.ts append rules: a nonzero exit appends
				// `\n\nCommand exited with code {n}` to real output, or
				// stands alone when there is none (no "(no output)"
				// placeholder); timeouts append the bracketed line.
				if output.timed_out {
					let notice = command_timeout_notice(Some(timeout));
					if content.is_empty() {
						content = notice;
					} else {
						content.push_str("\n\n");
						content.push_str(&notice);
					}
				} else if let Some(code) = output.exit_code {
					if code != 0 {
						if content.is_empty() {
							content = format!("Command exited with code {code}");
						} else {
							content.push_str(&format!("\n\nCommand exited with code {code}"));
						}
						if code == 127 {
							content.push_str("\nbundled python3 unavailable in this build");
						}
					} else if content.is_empty() {
						content = "(no output)".to_string();
					}
				} else {
					if content.is_empty() {
						content = "(no output)".to_string();
					}
					content.push_str("\n[Exit code: unknown]");
				}
				let mut details = json!({"language": "py", "stateless": true});
				if let Some(code) = output.exit_code {
					details["exit_code"] = json!(code);
				}
				if output.timed_out {
					details["timed_out"] = json!(true);
				}
				let mut execution = ToolExecution {
					ok: true,
					content: Some(content),
					error: None,
					truncated: truncated || output.truncated,
					edit_context_before: None,
					edit_context_after: None,
					details: Some(details),
				};
				if output.timed_out {
					execution.ok = false;
					execution.error = Some(ApiError::new(ErrorCode::Timeout, "eval timed out"));
				} else if output.exit_code != Some(0) {
					execution.ok = false;
					execution.error = Some(ApiError::new(
						ErrorCode::CommandFailed,
						format!("eval exited with {:?}", output.exit_code),
					));
				}
				Ok(execution)
			},
			_ => Err(ApiError::invalid_request(format!("unknown tool: {name}"))),
		}
	}

	/// Adapted from the legacy `TodoTool::execute`
	/// (crates/pi-agent/src/tools/todo.rs execute): resolve params (with the
	/// missing-`op` inference), apply to a clone, discard the whole batch on
	/// any error, normalize the single in-progress pointer, and commit only
	/// on success. The result content is the JSON details text (legacy
	/// `details`) including the rendered summary, so generic tool cards show
	/// phases/statuses verbatim; storage is `session` (OMP todo.ts:61,868:
	/// the actor is journal-backed and todo results are restored on reopen
	/// via `todo_phases_from_events`).
	fn execute_todo(&mut self, args: &Value) -> ToolExecution {
		let previous = self.todo_phases.clone();
		let params = match resolve_todo_params(args, !previous.is_empty()) {
			Ok(params) => params,
			Err(message) => {
				let details = json!({"op": args.get("op").and_then(Value::as_str).unwrap_or("view"), "phases": previous, "storage": "session", "error": message});
				let content = serde_json::to_string(&details).unwrap_or_default();
				let message = details["error"]
					.as_str()
					.unwrap_or("invalid todo arguments")
					.to_string();
				return ToolExecution {
					ok: false,
					content: Some(content),
					error: Some(ApiError::invalid_request(message)),
					truncated: false,
					edit_context_before: None,
					edit_context_after: None,
					details: Some(details),
				};
			},
		};
		let op = params.op.unwrap_or(TodoOp::View);
		let read_only = op == TodoOp::View;
		let (updated, errors) = if read_only {
			(Vec::new(), Vec::new())
		} else {
			apply_todo_params(&previous, &params)
		};
		let failed = !errors.is_empty();
		let changed = !read_only && !failed;
		let effective = if changed { &updated } else { &previous };
		let summary = format_todo_summary(effective, &errors, read_only);
		let mut details = json!({
			"op": op.as_str(),
			"phases": effective,
			"storage": "session",
			"summary": summary,
		});
		if changed {
			let completed = todo_completion_transitions(&previous, &updated);
			if !completed.is_empty() {
				details["completedTasks"] = serde_json::to_value(&completed).unwrap_or(Value::Null);
			}
			self.todo_phases = updated;
		}
		let content = serde_json::to_string(&details).unwrap_or_default();
		if failed {
			ToolExecution {
				ok: false,
				content: Some(content),
				error: Some(ApiError::invalid_request(format!(
					"todo operation failed: {}",
					errors.join("; ")
				))),
				truncated: false,
				edit_context_before: None,
				edit_context_after: None,
				details: Some(details),
			}
		} else {
			ToolExecution::success(content, false).with_details(Some(details))
		}
	}

	/// Stage a dry-run ast_edit preview for a later write xd://resolve
	/// (legacy preview_pending_notice + plain-line rendering,
	/// crates/pi-agent/src/tools/ast_edit.rs:60-66,814-859 narrowed: no
	/// hashline tags). An unchanged preview stages nothing.
	fn stage_ast_edit(
		&mut self,
		preview: crate::ports::AstEditPreview,
		max: usize,
	) -> ToolExecution {
		let total_replacements: u32 = preview.files.iter().map(|f| f.replacements).sum();
		let mut details = json!({
			"applied": false,
			"totalReplacements": total_replacements,
			"filesTouched": preview.files.len(),
			"filesSearched": preview.files_searched,
			"files": preview.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
		});
		if !preview.parse_errors.is_empty() {
			details["parseErrors"] = json!(preview.parse_errors);
		}
		if preview.files.is_empty() {
			let content = truncate_head("No replacements made", max).0;
			return ToolExecution::success(content, false).with_details(Some(details));
		}
		let label = format!(
			"AST Edit: {} replacement{} in {} file{}",
			total_replacements,
			if total_replacements == 1 { "" } else { "s" },
			preview.files.len(),
			if preview.files.len() == 1 { "" } else { "s" },
		);
		let mut lines = vec![
			"Staged as a proposal — files NOT modified yet. To apply: write a one-sentence reason to xd://resolve. To discard: write to xd://reject.".to_string(),
			String::new(),
			label.clone(),
		];
		let mut staged_files = Vec::with_capacity(preview.files.len());
		let mut diff_parts: Vec<String> = Vec::with_capacity(preview.files.len());
		for file in &preview.files {
			lines.push(String::new());
			lines.push(format!(
				"{} ({} replacement{}):",
				file.path,
				file.replacements,
				if file.replacements == 1 { "" } else { "s" }
			));
			let ops = diff_ops(&file.before, &file.after);
			lines.extend(diff_lines_from_ops(&ops));
			let (file_diff, _) = numbered_diff_from_ops(&ops);
			if !file_diff.is_empty() {
				diff_parts.push(format!("{}\n{file_diff}", file.path));
			}
			staged_files.push(StagedAstEditFile {
				path: file.path.clone(),
				before_hash: file.before_hash,
				before: file.before.clone(),
				after: file.after.clone(),
				replacements: file.replacements,
			});
		}
		// Multi-file details.diff: per-file numbered blocks joined under a
		// bare path header line (choice: no angle brackets/count suffix, so
		// headers stay distinguishable from `-n|`/`+n|`/` n|` rows).
		if !diff_parts.is_empty() {
			details["diff"] = json!(diff_parts.join("\n\n"));
		}
		if !preview.parse_errors.is_empty() {
			lines.push(String::new());
			lines.push("Parse issues:".to_string());
			for error in &preview.parse_errors {
				lines.push(format!("- {error}"));
			}
		}
		self.ast_pending.push(StagedAstEdit { label, files: staged_files });
		let (content, truncated) = truncate_head(&lines.join("\n"), max);
		ToolExecution::success(content, truncated).with_details(Some(details))
	}

	fn execute_ast_edit_reject(&mut self, reason: &str) -> ToolExecution {
		// Legacy pending.rs reject: discard the newest staged preview;
		// with nothing pending this succeeds (the requested end-state
		// already holds) instead of erroring.
		let reason = reason.trim();
		let Some(staged) = self.ast_pending.pop() else {
			return ToolExecution::success(
				"Nothing to reject; no pending action remains.".to_string(),
				false,
			)
			.with_details(Some(json!({"discarded": false, "action": "discard", "reason": reason})));
		};
		let content = if reason.is_empty() {
			format!("Discarded: {}.", staged.label)
		} else {
			format!("Discarded: {}. Reason: {reason}", staged.label)
		};
		ToolExecution::success(content, false)
			.with_details(Some(json!({"discarded": true, "label": staged.label})))
	}

	/// Apply the newest staged preview (legacy pending.rs resolve,
	/// crates/pi-agent/src/tools/pending.rs:267-295): each file's hash is
	/// re-verified immediately before that file is written (TOCTOU); a
	/// stale file is retained as failed while the others proceed. A
	/// failure mid-apply is reported as a partial apply (never a
	/// transaction) and the failed files stay pending for retry or a
	/// later reject.
	async fn execute_ast_edit_resolve(&mut self, reason: &str) -> Result<ToolExecution> {
		let Some(staged) = self.ast_pending.last().cloned() else {
			return Ok(ToolExecution {
				ok: false,
				content: Some("No staged ast_edit preview to apply.".to_string()),
				error: Some(ApiError::invalid_request("no staged ast_edit preview")),
				truncated: false,
				edit_context_before: None,
				edit_context_after: None,
				details: None,
			});
		};
		let mut applied: Vec<String> = Vec::new();
		let mut diff_parts: Vec<String> = Vec::new();
		let mut failed: Vec<String> = Vec::new();
		let mut failed_files: Vec<StagedAstEditFile> = Vec::new();
		for file in &staged.files {
			// Re-verify this file's hash immediately before writing it:
			// a change since the preview (or an unreadable file) makes
			// only this file failed/retained; the rest still proceed.
			let fresh = matches!(
				self.workspace.read_text(&file.path, None, None).await,
				Ok(current) if stable_text_hash(&current) == file.before_hash
			);
			if !fresh {
				failed.push(format!("{}: changed since preview (stale)", file.path));
				failed_files.push(file.clone());
				continue;
			}
			match self.workspace.write_text(&file.path, &file.after).await {
				Ok(()) => {
					applied.push(file.path.clone());
					let (file_diff, _) = numbered_diff(&file.before, &file.after);
					if !file_diff.is_empty() {
						diff_parts.push(format!("{}\n{file_diff}", file.path));
					}
				},
				Err(error) => {
					failed.push(format!("{}: {error}", file.path));
					failed_files.push(file.clone());
				},
			}
		}
		if failed_files.is_empty() {
			self.ast_pending.pop();
		} else if let Some(pending) = self.ast_pending.last_mut() {
			// Applied files are done; only the failed remainder stays staged.
			pending.files = failed_files;
		}
		let reason = reason.trim();
		let mut content = format!(
			"Applied: {} ({} file{}). Reason: {reason}",
			staged.label,
			applied.len(),
			if applied.len() == 1 { "" } else { "s" }
		);
		if !failed.is_empty() {
			content.push_str(&format!(
				"\nPartial apply — {} file(s) failed to write: {}. The failed files remain staged; retry with xd://resolve or discard with xd://reject.",
				failed.len(),
				failed.join("; ")
			));
		}
		let ok = failed.is_empty();
		let mut details = json!({
			"applied": applied,
			"failed": failed,
			"retained": !ok,
			"label": staged.label,
		});
		if !diff_parts.is_empty() {
			details["diff"] = json!(diff_parts.join("\n\n"));
		}
		Ok(ToolExecution {
			ok,
			content: Some(content),
			error: if ok {
				None
			} else {
				Some(ApiError::internal("ast_edit apply partially failed"))
			},
			truncated: false,
			edit_context_before: None,
			edit_context_after: None,
			details: Some(details),
		})
	}
}

/// Owned read-only ports extracted from `SessionActor::execute_tool` so a
/// run of consecutive read-only calls can execute concurrently without
/// sharing the actor (the only writable journal owner). The `read` arm
/// uses only `Workspace::read_text`; `glob`/`grep`/`ast_grep` use only
/// `FileSearch` methods, which take a `CancelSignal` (ports.rs) and never
/// write. Mutating arms (`write`/`edit`/`bash`/`todo`/`think`) stay in
/// `execute_tool` on the sequential path.
struct ReadOnlyPorts {
	workspace: Arc<dyn Workspace>,
	file_search: Arc<dyn FileSearch>,
	max_output_bytes: usize,
}

impl ReadOnlyPorts {
	async fn execute_read_only_tool(
		&self,
		name: &str,
		args: &Value,
		cancel: &CancelSignal,
	) -> Result<ToolExecution> {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		let max = self.max_output_bytes;
		match name {
			"read" => {
				let path = required_nonempty_str(args, "path")?;
				let offset = optional_usize(args, "offset")?;
				let limit = optional_usize(args, "limit")?.map(|limit| limit.max(1));
				let text = self.workspace.read_text(path, offset, limit).await?;
				let (content, truncated) = truncate_head(&text, max);
				Ok(ToolExecution::success(content, truncated))
			},
			// glob: legacy defaults/clamps adapted from
			// crates/pi-agent/src/tools/mod.rs:4025-4044 (DEFAULT_GLOB_LIMIT =
			// MAX_GLOB_LIMIT = 200, :112-113) and drain of the walker through
			// the FileSearch port; empty result keeps the legacy message
			// "No files found matching pattern" (:4335).
			"glob" => {
				let pattern = required_nonempty_str(args, "pattern")?;
				let include_hidden = optional_bool(args, "hidden")?.unwrap_or(true);
				let gitignore = optional_bool(args, "gitignore")?.unwrap_or(true);
				let limit = optional_usize(args, "limit")?
					.unwrap_or(DEFAULT_GLOB_LIMIT)
					.clamp(1, MAX_GLOB_LIMIT);
				let mut files: Vec<String> = Vec::new();
				for root in split_path_list(optional_str(args, "path")?) {
					let found = self.file_search.list_files(
						Some(pattern),
						root.as_deref(),
						include_hidden,
						gitignore,
						limit,
						cancel.clone(),
					).await?;
					for file in found {
						if !files.contains(&file) {
							files.push(file);
						}
					}
					if files.len() >= limit {
						break;
					}
				}
				files.truncate(limit);
				let joined = if files.is_empty() {
					"No files found matching pattern".to_string()
				} else {
					files.join("\n")
				};
				let (content, truncated) = truncate_head(&joined, max);
				Ok(ToolExecution::success(content, truncated))
			},
			// grep: defaults adapted from crates/pi-agent/src/tools/mod.rs:4410-4417
			// (case-sensitive, no multiline/context, limit clamped to
			// MAX_GREP_MATCHES = 100, context clamped to 20 at :4415); the
			// regex walk and 2000-file / 4 MiB caps live in the FileSearch adapter.
			"grep" => {
				let pattern = required_present_str(args, "pattern")?;
				let case_sensitive = optional_bool(args, "case")?.unwrap_or(true);
				let multiline = optional_bool(args, "multiline")?.unwrap_or(false);
				let gitignore = optional_bool(args, "gitignore")?.unwrap_or(true);
				let context = optional_usize(args, "context")?
					.unwrap_or(0)
					.min(MAX_GREP_CONTEXT);
				let limit = optional_usize(args, "limit")?
					.unwrap_or(MAX_GREP_MATCHES)
					.clamp(1, MAX_GREP_MATCHES);
				let skip = optional_usize(args, "skip")?.unwrap_or(0);
				let mut sections: Vec<String> = Vec::new();
				for root in split_path_list(optional_str(args, "path")?) {
					let request = GrepRequest {
						pattern: pattern.to_string(),
						sub_path: root,
						case_sensitive,
						multiline,
						context,
						limit,
						skip,
						gitignore,
					};
					let text = self.file_search.grep_text(&request, cancel.clone()).await?;
					if text != "No matches found" {
						sections.push(text);
					}
				}
				let text = if sections.is_empty() {
					"No matches found".to_string()
				} else {
					sections.join("\n")
				};
				let (content, truncated) = truncate_head(&text, max);
				Ok(ToolExecution::success(content, truncated))
			},
			// ast_grep: plain path adapted from crates/pi-agent/src/tools/ast_grep.rs
			// run_ast_grep (pat trimmed, skip must be non-negative; the fixed
			// 50-match window and candidate filtering live in the adapter).
			"ast_grep" => {
				let pat = required_str(args, "pat")?.trim().to_string();
				let skip = optional_usize(args, "skip")?.unwrap_or(0);
				let mut sections: Vec<String> = Vec::new();
				for root in split_path_list(optional_str(args, "path")?) {
					let text = self
						.file_search
						.ast_grep_text(&pat, root.as_deref(), skip, cancel.clone())
						.await?;
					if text != "No matches found" {
						sections.push(text);
					}
				}
				let text = if sections.is_empty() {
					"No matches found".to_string()
				} else {
					sections.join("\n")
				};
				let (content, truncated) = truncate_head(&text, max);
				Ok(ToolExecution::success(content, truncated))
			},
			_ => Err(ApiError::invalid_request(format!("unknown tool: {name}"))),
		}
	}
}

#[derive(Debug)]
struct ToolExecution {
	ok: bool,
	content: Option<String>,
	error: Option<ApiError>,
	truncated: bool,
	edit_context_before: Option<String>,
	edit_context_after: Option<String>,
	details: Option<Value>,
}

impl ToolExecution {
	fn success(content: String, truncated: bool) -> Self {
		Self {
			ok: true,
			content: Some(content),
			error: None,
			truncated,
			edit_context_before: None,
			edit_context_after: None,
			details: None,
		}
	}

	fn with_edit_context(mut self, before: Option<String>, after: Option<String>) -> Self {
		self.edit_context_before = before;
		self.edit_context_after = after;
		self
	}

	fn with_details(mut self, details: Option<Value>) -> Self {
		self.details = details;
		self
	}

	fn failed(error: ApiError) -> Self {
		Self {
			ok: false,
			content: None,
			error: Some(error),
			truncated: false,
			edit_context_before: None,
			edit_context_after: None,
			details: None,
		}
	}
}

// ── Todo state machine ────────────────────────────────────────────────────
// Adapted from crates/pi-agent/src/tools/todo.rs (types :29-95, helpers
// :97-360, apply/summary :361-600, params resolution :595-660): phased
// tasks addressed by exact content, one in-progress task at a time, whole
// batch discarded on any error. Dropped from legacy: RwLock storage wrapper
// and session restore/journaling (this slice is in-memory on the actor).
// The legacy `details` value is threaded as structured `details` on the
// tool result and also folded into the JSON content text for the model.

/// Phase name used by a flat `items` init when no `phase` is given
/// (crates/pi-agent/src/tools/todo.rs DEFAULT_INIT_PHASE).
const DEFAULT_TODO_INIT_PHASE: &str = "Tasks";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TodoStatus {
	Pending,
	InProgress,
	Completed,
	Abandoned,
	Blocked,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct TodoItem {
	content: String,
	status: TodoStatus,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	blocker: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct TodoPhase {
	name: String,
	tasks: Vec<TodoItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum TodoOp {
	Init,
	Start,
	Done,
	Rm,
	Drop,
	Block,
	Unblock,
	Append,
	View,
}

impl TodoOp {
	fn as_str(self) -> &'static str {
		match self {
			Self::Init => "init",
			Self::Start => "start",
			Self::Done => "done",
			Self::Rm => "rm",
			Self::Drop => "drop",
			Self::Block => "block",
			Self::Unblock => "unblock",
			Self::Append => "append",
			Self::View => "view",
		}
	}
}

#[derive(Debug, Clone, Serialize)]
struct TodoCompletionTransition {
	phase: String,
	content: String,
}

#[derive(Debug, Clone, Deserialize)]
struct TodoInitListEntry {
	phase: String,
	items: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct TodoParams {
	op: Option<TodoOp>,
	list: Option<Vec<TodoInitListEntry>>,
	task: Option<String>,
	phase: Option<String>,
	items: Option<Vec<String>>,
	reason: Option<String>,
}

fn todo_non_empty(value: &Option<String>) -> Option<&str> {
	value.as_deref().filter(|value| !value.is_empty())
}

fn find_todo_task(phases: &[TodoPhase], content: &str) -> Option<(usize, usize)> {
	for (phase_index, phase) in phases.iter().enumerate() {
		if let Some(task_index) = phase.tasks.iter().position(|task| task.content == content) {
			return Some((phase_index, task_index));
		}
	}
	None
}

fn find_todo_phase(phases: &[TodoPhase], name: &str) -> Option<usize> {
	phases.iter().position(|phase| phase.name == name)
}

fn resolve_todo_task(
	phases: &[TodoPhase],
	content: Option<&str>,
	errors: &mut Vec<String>,
) -> Option<(usize, usize)> {
	let Some(content) = content else {
		errors.push("Missing task content".to_string());
		return None;
	};
	match find_todo_task(phases, content) {
		Some(hit) => Some(hit),
		None => {
			if is_todo_task_id(content) {
				errors.push(format!(
					"Task \"{content}\" not found. Tasks are referenced by content, not by IDs — pass the task's full text from the previous result."
				));
			} else {
				let total_tasks: usize = phases.iter().map(|phase| phase.tasks.len()).sum();
				let hint = if total_tasks == 0 {
					" (todo list is empty — was it replaced or not yet created?)"
				} else {
					""
				};
				errors.push(format!("Task \"{content}\" not found{hint}"));
			}
			None
		},
	}
}

fn is_todo_task_id(content: &str) -> bool {
	let Some(rest) = content.strip_prefix("task-") else {
		return false;
	};
	!rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit())
}

fn resolve_todo_phase(
	phases: &[TodoPhase],
	name: Option<&str>,
	errors: &mut Vec<String>,
) -> Option<usize> {
	let Some(name) = name else {
		errors.push("Missing phase name".to_string());
		return None;
	};
	let hit = find_todo_phase(phases, name);
	if hit.is_none() {
		errors.push(format!("Phase \"{name}\" not found"));
	}
	hit
}

/// Resolved task targets for `done`/`drop`/`block`/`unblock`: one task, every
/// task in one phase, or every task in the list when neither target is given.
fn todo_task_targets(
	phases: &[TodoPhase],
	params: &TodoParams,
	errors: &mut Vec<String>,
) -> Vec<(usize, usize)> {
	if let Some(task) = todo_non_empty(&params.task) {
		return resolve_todo_task(phases, Some(task), errors)
			.into_iter()
			.collect();
	}
	if let Some(phase) = todo_non_empty(&params.phase) {
		return match resolve_todo_phase(phases, Some(phase), errors) {
			Some(index) => (0..phases[index].tasks.len())
				.map(|task| (index, task))
				.collect(),
			None => Vec::new(),
		};
	}
	phases
		.iter()
		.enumerate()
		.flat_map(|(phase, value)| (0..value.tasks.len()).map(move |task| (phase, task)))
		.collect()
}

fn init_todo_phases(params: &TodoParams, errors: &mut Vec<String>) -> Vec<TodoPhase> {
	let list = match &params.list {
		Some(list) => list.clone(),
		None => match &params.items {
			Some(items) if !items.is_empty() => vec![TodoInitListEntry {
				phase: params
					.phase
					.clone()
					.unwrap_or_else(|| DEFAULT_TODO_INIT_PHASE.to_string()),
				items: items.clone(),
			}],
			_ => {
				errors.push("Missing list for init operation".to_string());
				return Vec::new();
			},
		},
	};
	let mut seen_phases = std::collections::HashSet::new();
	let mut seen_tasks = std::collections::HashSet::new();
	for entry in &list {
		if !seen_phases.insert(entry.phase.clone()) {
			errors.push(format!("Duplicate phase \"{}\" in init list", entry.phase));
		}
		for content in &entry.items {
			if !seen_tasks.insert(content.clone()) {
				errors.push(format!("Duplicate task \"{content}\" in init list"));
			}
		}
	}
	list
		.into_iter()
		.map(|entry| TodoPhase {
			name: entry.phase,
			tasks: entry
				.items
				.into_iter()
				.map(|content| TodoItem { content, status: TodoStatus::Pending, blocker: None })
				.collect(),
		})
		.collect()
}

fn append_todo_items(phases: &mut Vec<TodoPhase>, params: &TodoParams, errors: &mut Vec<String>) {
	let Some(phase_name) = todo_non_empty(&params.phase) else {
		errors.push("Missing phase name for append operation".to_string());
		return;
	};
	let Some(items) = params.items.as_ref().filter(|items| !items.is_empty()) else {
		errors.push("Missing items for append operation".to_string());
		return;
	};
	let mut seen = std::collections::HashSet::new();
	let mut has_duplicate = false;
	for content in items {
		if seen.contains(content) || find_todo_task(phases, content).is_some() {
			errors.push(format!("Task \"{content}\" already exists"));
			has_duplicate = true;
		}
		seen.insert(content.clone());
	}
	if has_duplicate {
		return;
	}
	let phase_index = match find_todo_phase(phases, phase_name) {
		Some(index) => index,
		None => {
			phases.push(TodoPhase { name: phase_name.to_string(), tasks: Vec::new() });
			phases.len() - 1
		},
	};
	for content in items {
		phases[phase_index].tasks.push(TodoItem {
			content: content.clone(),
			status: TodoStatus::Pending,
			blocker: None,
		});
	}
}

fn remove_todo_tasks(phases: &mut Vec<TodoPhase>, params: &TodoParams, errors: &mut Vec<String>) {
	if let Some(task) = todo_non_empty(&params.task) {
		match resolve_todo_task(phases, Some(task), errors) {
			Some((phase, index)) => {
				phases[phase].tasks.remove(index);
			},
			None => {},
		}
		return;
	}
	if let Some(phase_name) = todo_non_empty(&params.phase) {
		if let Some(index) = resolve_todo_phase(phases, Some(phase_name), errors) {
			phases[index].tasks.clear();
		}
		return;
	}
	for phase in phases {
		phase.tasks.clear();
	}
}

fn normalize_todo_blocker(reason: &Option<String>) -> Option<String> {
	let reason = reason.as_deref()?;
	let collapsed = reason.split_whitespace().collect::<Vec<_>>().join(" ");
	if collapsed.is_empty() {
		None
	} else {
		Some(collapsed)
	}
}

fn apply_todo_entry(phases: &mut Vec<TodoPhase>, params: &TodoParams, errors: &mut Vec<String>) {
	match params.op {
		Some(TodoOp::Init) => {
			*phases = init_todo_phases(params, errors);
		},
		Some(TodoOp::Start) => {
			let Some((phase, task)) = resolve_todo_task(phases, todo_non_empty(&params.task), errors)
			else {
				return;
			};
			for (phase_index, value) in phases.iter_mut().enumerate() {
				for (task_index, item) in value.tasks.iter_mut().enumerate() {
					if item.status == TodoStatus::InProgress
						&& (phase_index != phase || task_index != task)
					{
						item.status = TodoStatus::Pending;
					}
				}
			}
			phases[phase].tasks[task].status = TodoStatus::InProgress;
			phases[phase].tasks[task].blocker = None;
		},
		Some(TodoOp::Done) => {
			for (phase, task) in todo_task_targets(phases, params, errors) {
				phases[phase].tasks[task].status = TodoStatus::Completed;
				phases[phase].tasks[task].blocker = None;
			}
		},
		Some(TodoOp::Drop) => {
			for (phase, task) in todo_task_targets(phases, params, errors) {
				phases[phase].tasks[task].status = TodoStatus::Abandoned;
				phases[phase].tasks[task].blocker = None;
			}
		},
		Some(TodoOp::Block) => {
			if todo_non_empty(&params.task).is_none() && todo_non_empty(&params.phase).is_none() {
				errors.push("block requires a task or phase target".to_string());
				return;
			}
			let reason = normalize_todo_blocker(&params.reason);
			for (phase, task) in todo_task_targets(phases, params, errors) {
				let item = &mut phases[phase].tasks[task];
				if !matches!(
					item.status,
					TodoStatus::Pending | TodoStatus::InProgress | TodoStatus::Blocked
				) {
					continue;
				}
				item.status = TodoStatus::Blocked;
				item.blocker = reason.clone();
			}
		},
		Some(TodoOp::Unblock) => {
			if todo_non_empty(&params.task).is_none() && todo_non_empty(&params.phase).is_none() {
				errors.push("unblock requires a task or phase target".to_string());
				return;
			}
			for (phase, task) in todo_task_targets(phases, params, errors) {
				let item = &mut phases[phase].tasks[task];
				if item.status == TodoStatus::Blocked {
					item.status = TodoStatus::Pending;
					item.blocker = None;
				}
			}
		},
		Some(TodoOp::Rm) => remove_todo_tasks(phases, params, errors),
		Some(TodoOp::Append) => append_todo_items(phases, params, errors),
		Some(TodoOp::View) | None => {},
	}
}

fn normalize_todo_in_progress(phases: &mut [TodoPhase]) {
	let ordered: Vec<(usize, usize)> = phases
		.iter()
		.enumerate()
		.flat_map(|(phase, value)| (0..value.tasks.len()).map(move |task| (phase, task)))
		.collect();
	if ordered.is_empty() {
		return;
	}
	let in_progress: Vec<(usize, usize)> = ordered
		.iter()
		.copied()
		.filter(|(phase, task)| phases[*phase].tasks[*task].status == TodoStatus::InProgress)
		.collect();
	if in_progress.len() > 1 {
		for (phase, task) in in_progress.iter().skip(1) {
			phases[*phase].tasks[*task].status = TodoStatus::Pending;
		}
	}
	if !in_progress.is_empty() {
		return;
	}
	if let Some((phase, task)) = ordered
		.into_iter()
		.find(|(phase, task)| phases[*phase].tasks[*task].status == TodoStatus::Pending)
	{
		phases[phase].tasks[task].status = TodoStatus::InProgress;
	}
}

fn todo_completion_transitions(
	previous: &[TodoPhase],
	updated: &[TodoPhase],
) -> Vec<TodoCompletionTransition> {
	let previous_statuses: HashMap<(&str, &str), TodoStatus> = previous
		.iter()
		.flat_map(|phase| {
			phase
				.tasks
				.iter()
				.map(move |task| ((phase.name.as_str(), task.content.as_str()), task.status))
		})
		.collect();
	let mut transitions = Vec::new();
	for phase in updated {
		for task in &phase.tasks {
			if task.status != TodoStatus::Completed {
				continue;
			}
			match previous_statuses.get(&(phase.name.as_str(), task.content.as_str())) {
				Some(status) if *status != TodoStatus::Completed => {
					transitions.push(TodoCompletionTransition {
						phase: phase.name.clone(),
						content: task.content.clone(),
					})
				},
				_ => {},
			}
		}
	}
	transitions
}

fn format_todo_summary(phases: &[TodoPhase], errors: &[String], read_only: bool) -> String {
	let task_count: usize = phases.iter().map(|phase| phase.tasks.len()).sum();
	if task_count == 0 {
		if !errors.is_empty() {
			return format!("Errors: {}", errors.join("; "));
		}
		return if read_only {
			"Todo list is empty.".to_string()
		} else {
			"Todo list cleared.".to_string()
		};
	}
	let remaining: Vec<(&str, &TodoItem)> = phases
		.iter()
		.flat_map(|phase| {
			phase
				.tasks
				.iter()
				.filter(|task| matches!(task.status, TodoStatus::Pending | TodoStatus::InProgress))
				.map(move |task| (phase.name.as_str(), task))
		})
		.collect();
	let mut lines = Vec::new();
	if !errors.is_empty() {
		lines.push(format!("Errors: {}", errors.join("; ")));
	}
	if remaining.is_empty() {
		lines.push("Remaining items: none.".to_string());
	} else {
		lines.push(format!("Remaining items ({}):", remaining.len()));
		for (phase, task) in &remaining {
			lines.push(format!(
				"  - {} [{}] ({})",
				task.content,
				todo_status_label(task.status),
				phase
			));
		}
	}
	let closed_all = phases
		.iter()
		.flat_map(|phase| &phase.tasks)
		.filter(|task| matches!(task.status, TodoStatus::Completed | TodoStatus::Abandoned))
		.count();
	let blocked_all = phases
		.iter()
		.flat_map(|phase| &phase.tasks)
		.filter(|task| task.status == TodoStatus::Blocked)
		.count();
	let current_index = phases
		.iter()
		.position(|phase| {
			phase
				.tasks
				.iter()
				.any(|task| matches!(task.status, TodoStatus::Pending | TodoStatus::InProgress))
		})
		.unwrap_or_else(|| phases.len() - 1);
	let current = &phases[current_index];
	let current_done = current
		.tasks
		.iter()
		.filter(|task| matches!(task.status, TodoStatus::Completed | TodoStatus::Abandoned))
		.count();
	let worked_ahead = phases.iter().enumerate().any(|(index, phase)| {
		index > current_index
			&& phase
				.tasks
				.iter()
				.any(|task| matches!(task.status, TodoStatus::Completed | TodoStatus::Abandoned))
	});
	let blocked_suffix = if blocked_all > 0 {
		format!(", {blocked_all} blocked")
	} else {
		String::new()
	};
	lines.push(format!(
		"Overall: {closed_all}/{task_count} done, {} open{blocked_suffix}.",
		remaining.len()
	));
	lines.push(format!(
		"Active phase {}/{} \"{}\" ({}/{}){}",
		current_index + 1,
		phases.len(),
		current.name,
		current_done,
		current.tasks.len(),
		if worked_ahead {
			" — earliest phase with open tasks; the in-progress pointer auto-advances to the earliest open task on each completion, so it can sit behind out-of-order work (nothing was un-completed)."
		} else {
			"."
		}
	));
	for phase in phases {
		lines.push(format!("  {}:", phase.name));
		for task in &phase.tasks {
			let checkbox = if task.status == TodoStatus::Completed {
				"[X]"
			} else {
				"[ ]"
			};
			let tag = match task.status {
				TodoStatus::InProgress => " (in progress)".to_string(),
				TodoStatus::Abandoned => " (dropped)".to_string(),
				TodoStatus::Blocked => match &task.blocker {
					Some(blocker) => format!(" (blocked: {blocker})"),
					None => " (blocked)".to_string(),
				},
				TodoStatus::Pending | TodoStatus::Completed => String::new(),
			};
			lines.push(format!("    - {checkbox} {}{tag}", task.content));
		}
	}
	lines.join("\n")
}

fn todo_status_label(status: TodoStatus) -> &'static str {
	match status {
		TodoStatus::Pending => "pending",
		TodoStatus::InProgress => "in_progress",
		TodoStatus::Completed => "completed",
		TodoStatus::Abandoned => "abandoned",
		TodoStatus::Blocked => "blocked",
	}
}

/// Infer a missing `op` from an unambiguous payload shape.
fn infer_todo_op(raw: &Value, has_existing_phases: bool) -> Option<TodoOp> {
	let list_non_empty = raw
		.get("list")
		.and_then(Value::as_array)
		.is_some_and(|list| !list.is_empty());
	if list_non_empty {
		return Some(TodoOp::Init);
	}
	let items_non_empty = raw
		.get("items")
		.and_then(Value::as_array)
		.is_some_and(|items| !items.is_empty());
	if items_non_empty {
		let phase_non_empty = raw
			.get("phase")
			.and_then(Value::as_str)
			.is_some_and(|phase| !phase.is_empty());
		if phase_non_empty {
			return Some(TodoOp::Append);
		}
		if !has_existing_phases {
			return Some(TodoOp::Init);
		}
	}
	None
}

fn validate_todo_list(params: &TodoParams) -> Result<(), String> {
	if let Some(list) = &params.list
		&& list.iter().any(|entry| entry.items.is_empty())
	{
		return Err(
			"Invalid todo arguments: each phase in `list` needs at least one task".to_string(),
		);
	}
	Ok(())
}

fn resolve_todo_params(raw: &Value, has_existing_phases: bool) -> Result<TodoParams, String> {
	match serde_json::from_value::<TodoParams>(raw.clone()) {
		Ok(mut params) => {
			if params.op.is_none() {
				if raw.get("op").is_some() {
					return Err("Invalid todo arguments: \"op\" must be a valid operation".to_string());
				}
				match infer_todo_op(raw, has_existing_phases) {
					Some(op) => params.op = Some(op),
					None => {
						return Err("Invalid todo arguments: missing \"op\" parameter".to_string());
					},
				}
			}
			validate_todo_list(&params)?;
			Ok(params)
		},
		Err(err) => {
			if raw.is_object() && raw.get("op").is_none() {
				if let Some(op) = infer_todo_op(raw, has_existing_phases) {
					let mut repaired = raw.clone();
					repaired["op"] = json!(op.as_str());
					if let Ok(params) = serde_json::from_value::<TodoParams>(repaired) {
						validate_todo_list(&params)?;
						return Ok(params);
					}
				}
			}
			Err(format!("Invalid todo arguments: {err}"))
		},
	}
}

fn apply_todo_params(previous: &[TodoPhase], params: &TodoParams) -> (Vec<TodoPhase>, Vec<String>) {
	let mut phases = previous.to_vec();
	let mut errors = Vec::new();
	apply_todo_entry(&mut phases, params, &mut errors);
	normalize_todo_in_progress(&mut phases);
	(phases, errors)
}

fn edit_context(text: &str, old: &str) -> (Option<String>, Option<String>) {
	let Some(start) = text.find(old) else {
		return (None, None);
	};
	let end = start + old.len();
	let mut lines: Vec<&str> = text.split('\n').collect();
	if text.ends_with('\n') {
		lines.pop();
	}
	let start_line = text[..start].bytes().filter(|byte| *byte == b'\n').count();
	let before_start = start_line.saturating_sub(3);
	let before = lines.get(before_start..start_line).unwrap_or(&[]);
	let mut after_line = text[..end].bytes().filter(|byte| *byte == b'\n').count();
	if !old.ends_with('\n') {
		after_line += 1;
	}
	let mut after_end = after_line.saturating_add(3).min(lines.len());
	let mut extra = 0;
	while extra < 4 && after_end < lines.len() && is_closing_only_line(lines[after_end]) {
		after_end += 1;
		extra += 1;
	}
	let after = if after_line < lines.len() {
		&lines[after_line..after_end]
	} else {
		&[]
	};
	let context_before = (!before.is_empty()).then(|| before.join("\n"));
	let context_after = (!after.is_empty()).then(|| after.join("\n"));
	(context_before, context_after)
}

fn is_closing_only_line(line: &str) -> bool {
	let trimmed = line.trim();
	!trimmed.is_empty()
		&& trimmed
			.chars()
			.all(|character| matches!(character, '}' | ']' | ')' | ';' | ','))
}

// Borrowed/adapted from crates/aragent/src/rpc/session.rs:4008-4013 (legacy aragent, kept in place).
fn clean_title(name: &str) -> String {
	let cleaned = name.trim().replace(['\r', '\n'], " ");
	let truncated: String = cleaned.chars().take(200).collect();
	truncated.trim().to_string()
}
fn validate_prompt(input: &TurnPromptInput, max_text_bytes: usize) -> Result<()> {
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

fn validate_tool_arguments(name: &str, args: &Value, config: &EngineConfig) -> Result<()> {
	ensure_known_tool(name)?;
	if !args.is_object() {
		return Err(ApiError::invalid_request("tool arguments must be an object"));
	}
	match name {
		"read" => {
			ensure_only_keys(args, &["path", "offset", "limit"])?;
			let _ = required_nonempty_str(args, "path")?;
			let _ = optional_usize(args, "offset")?;
			let _ = optional_usize(args, "limit")?;
		},
		"write" => {
			ensure_only_keys(args, &["path", "content"])?;
			let _ = required_nonempty_str(args, "path")?;
			let content = required_str(args, "content")?;
			if content.len() > config.max_text_bytes {
				return Err(ApiError::invalid_request("file content exceeds maximum size"));
			}
		},
		"edit" => {
			ensure_only_keys(args, &["path", "old", "new"])?;
			let _ = required_nonempty_str(args, "path")?;
			let old = required_present_str(args, "old")?;
			let new = required_str(args, "new")?;
			if old.len() > config.max_text_bytes || new.len() > config.max_text_bytes {
				return Err(ApiError::invalid_request("edit text exceeds maximum size"));
			}
		},
		"bash" => {
			ensure_only_keys(args, &["command", "timeout", "cwd", "pty", "async"])?;
			let _ = required_nonempty_str(args, "command")?;
			let _ = optional_usize(args, "timeout")?;
			if let Some(cwd) = optional_str(args, "cwd")?
				&& cwd.trim().is_empty()
			{
				return Err(ApiError::invalid_request("bash cwd must not be empty"));
			}
			ensure_bash_pty_async_supported(args)?;
		},
		// Argument shapes follow the legacy schemas (see tool_definitions in
		// ports.rs); malformed shapes fail as InvalidRequest before policy,
		// deeper semantic errors (unknown task/phase, bad regex) surface from
		// execution like the legacy tool results.
		"glob" => {
			ensure_only_keys(args, &["pattern", "path", "hidden", "gitignore", "limit"])?;
			let _ = required_nonempty_str(args, "pattern")?;
			let _ = optional_str(args, "path")?;
			let _ = optional_bool(args, "hidden")?;
			let _ = optional_bool(args, "gitignore")?;
			let _ = optional_usize(args, "limit")?;
		},
		"grep" => {
			ensure_only_keys(
				args,
				&["pattern", "path", "case", "multiline", "context", "limit", "skip", "gitignore"],
			)?;
			let _ = required_present_str(args, "pattern")?;
			let _ = optional_str(args, "path")?;
			let _ = optional_bool(args, "case")?;
			let _ = optional_bool(args, "multiline")?;
			let _ = optional_bool(args, "gitignore")?;
			let _ = optional_usize(args, "context")?;
			let _ = optional_usize(args, "skip")?;
			let _ = optional_usize(args, "limit")?;
		},
		"ast_grep" => {
			ensure_only_keys(args, &["pat", "path", "skip"])?;
			let _ = required_nonempty_str(args, "pat")?;
			let _ = optional_str(args, "path")?;
			let _ = optional_usize(args, "skip")?;
		},
		"todo" => {
			ensure_only_keys(args, &["op", "list", "task", "phase", "items", "reason"])?;
			if let Some(op) = args.get("op").filter(|value| !value.is_null()) {
				let op = op
					.as_str()
					.ok_or_else(|| ApiError::invalid_request("\"op\" must be a valid operation"))?;
				if !matches!(
					op,
					"init" | "start" | "done" | "rm" | "drop" | "block" | "unblock" | "append" | "view"
				) {
					return Err(ApiError::invalid_request("\"op\" must be a valid operation"));
				}
			}
			let _ = optional_str(args, "task")?;
			let _ = optional_str(args, "phase")?;
			let _ = optional_str(args, "reason")?;
			if let Some(items) = args.get("items").filter(|value| !value.is_null()) {
				let items = items
					.as_array()
					.ok_or_else(|| ApiError::invalid_request("\"items\" must be an array of strings"))?;
				// OMP todo.ts:83-86: a stray empty `items` on an op that
				// ignores it (e.g. `view`) must not hard-reject.
				if items.is_empty()
					&& args.get("op").and_then(Value::as_str) != Some("view")
				{
					return Err(ApiError::invalid_request("\"items\" must contain at least one item"));
				}
				if items.iter().any(|item| !item.is_string()) {
					return Err(ApiError::invalid_request("\"items\" must be an array of strings"));
				}
			}
			if let Some(list) = args.get("list").filter(|value| !value.is_null()) {
				let list = list
					.as_array()
					.ok_or_else(|| ApiError::invalid_request("\"list\" must be an array of phases"))?;
				for entry in list {
					ensure_only_keys(entry, &["phase", "items"])?;
					// An empty phase name is allowed; the per-entry
					// items rules below still apply.
					let _ = required_str(entry, "phase")?;
					let entry_items = entry
						.get("items")
						.and_then(Value::as_array)
						.ok_or_else(|| {
							ApiError::invalid_request("\"items\" must be an array of strings")
						})?;
					if entry_items.is_empty() {
						return Err(ApiError::invalid_request(
							"\"items\" must contain at least one item",
						));
					}
					if entry_items.iter().any(|item| !item.is_string()) {
						return Err(ApiError::invalid_request("\"items\" must be an array of strings"));
					}
				}
			}
		},
		"think" => {
			ensure_only_keys(args, &["thoughts"])?;
			let _ = required_str(args, "thoughts")?;
		},
		"web_search" => {
			ensure_only_keys(args, &["query", "recency", "limit", "max_tokens", "num_search_results", "temperature"])?;
			let query = required_nonempty_str(args, "query")?;
			if query.len() > config.max_text_bytes {
				return Err(ApiError::invalid_request("search query exceeds maximum size"));
			}
			if let Some(recency) = optional_str(args, "recency")? {
				if !matches!(recency, "day" | "week" | "month" | "year") {
					return Err(ApiError::invalid_request(
						"recency must be one of day, week, month, year",
					));
				}
			}
			let _ = optional_usize(args, "limit")?;
			let _ = optional_usize(args, "max_tokens")?;
			let _ = optional_usize(args, "num_search_results")?;
			// `temperature` is accepted for schema parity and ignored.
			let _ = optional_f64(args, "temperature")?;
		},
		"ask" => {
			ensure_only_keys(args, &["questions"])?;
			// Full shape/reserved-label validation lives in
			// parse_ask_questions, shared with execution so the two
			// cannot drift.
			let _ = parse_ask_questions(args)?;
		},
		"ast_edit" => {
			ensure_only_keys(args, &["ops", "paths"])?;
			let _ = parse_ast_edit_ops(args)?;
			let _ = parse_ast_edit_paths(args)?;
		},
		"eval" => {
			ensure_only_keys(args, &["language", "code", "title", "timeout", "reset"])?;
			let language = required_nonempty_str(args, "language")?;
			if language != "py" {
				return Err(ApiError::invalid_request(format!(
					"unknown eval language `{language}` (expected py; js/rb/jl are not wired in this host)"
				)));
			}
			let code = required_str(args, "code")?;
			if code.len() > config.max_text_bytes {
				return Err(ApiError::invalid_request("eval code exceeds maximum size"));
			}
			let _ = optional_str(args, "title")?;
			let _ = optional_usize(args, "timeout")?;
			let _ = optional_bool(args, "reset")?;
		},
		_ => return Err(ApiError::invalid_request(format!("unknown tool: {name}"))),
	}
	Ok(())
}

fn ensure_only_keys(args: &Value, allowed: &[&str]) -> Result<()> {
	if let Some(object) = args.as_object() {
		for key in object.keys() {
			if !allowed.contains(&key.as_str()) {
				return Err(ApiError::invalid_request(format!("unknown argument: {key}")));
			}
		}
	}
	Ok(())
}

/// Parse + normalize `ask` arguments (OMP TS ask.ts schema narrowing;
/// legacy parse_questions/normalize_questions,
/// crates/pi-agent/src/tools/ask.rs:176-222): at least one question and
/// at least one option each, with no upper caps; reserved runtime labels
/// and duplicate option labels are rejected, blank ids/questions/labels
/// are rejected. Duplicate question ids are allowed (the UI keys answers
/// positionally).
fn parse_ask_questions(args: &Value) -> Result<Vec<AskQuestion>> {
	let raw = args
		.get("questions")
		.and_then(Value::as_array)
		.ok_or_else(|| ApiError::invalid_request("missing questions array"))?;
	if raw.is_empty() {
		return Err(ApiError::invalid_request("questions must contain at least one entry"));
	}
	let mut questions = Vec::with_capacity(raw.len());
	for (index, entry) in raw.iter().enumerate() {
		ensure_only_keys(entry, &["id", "question", "header", "options", "multi", "recommended"])?;
		let id = required_nonempty_str(entry, "id")?.trim().to_string();
		let question = required_nonempty_str(entry, "question")?.to_string();
		let header = optional_str(entry, "header")?
			.map(str::trim)
			.filter(|text| !text.is_empty())
			.map(str::to_string);
		let raw_options = entry
			.get("options")
			.and_then(Value::as_array)
			.ok_or_else(|| ApiError::invalid_request(format!("questions[{index}].options must be an array")))?;
		if raw_options.is_empty() {
			return Err(ApiError::invalid_request(format!(
				"questions[{index}].options must contain at least one entry"
			)));
		}
		let mut seen_labels: Vec<String> = Vec::new();
		let mut options = Vec::with_capacity(raw_options.len());
		for option in raw_options {
			ensure_only_keys(option, &["label", "description", "preview"])?;
			let label = required_nonempty_str(option, "label")?.trim().to_string();
			if RESERVED_ASK_LABELS.contains(&label.as_str()) {
				return Err(ApiError::invalid_request(format!(
					"question \"{id}\": option label \"{label}\" is reserved by the runtime"
				)));
			}
			if seen_labels.contains(&label) {
				return Err(ApiError::invalid_request(format!(
					"question \"{id}\": duplicate option label \"{label}\""
				)));
			}
			seen_labels.push(label.clone());
			let description = optional_str(option, "description")?
				.map(str::trim)
				.filter(|text| !text.is_empty())
				.map(str::to_string);
			let preview = optional_str(option, "preview")?
				.filter(|text| !text.trim().is_empty())
				.map(str::to_string);
			options.push(AskOption { label, description, preview });
		}
		let multi = optional_bool(entry, "multi")?.unwrap_or(false);
		let recommended = match entry.get("recommended") {
			None | Some(Value::Null) => None,
			Some(value) => Some(
				value
					.as_f64()
					.filter(|n| n.is_finite() && n.fract() == 0.0)
					.map(|n| n as i64)
					.ok_or_else(|| ApiError::invalid_request("recommended must be an integer index"))?,
			),
		};
		questions.push(AskQuestion { id, question, header, options, multi, recommended });
	}
	Ok(questions)
}

/// Format ask answers for the model (legacy format_question_result /
/// format_single_question_response, crates/pi-agent/src/tools/ask.rs:252-326
/// narrowed: no note, no timed_out suffix).
fn format_ask_answers(questions: &[AskQuestion], answers: &[AskAnswer]) -> String {
	fn one(question: &AskQuestion, answer: &AskAnswer) -> String {
		if let Some(custom) = answer.custom_input.as_deref().filter(|text| !text.trim().is_empty()) {
			return format!("{}: \"{}\"", question.id, custom.trim());
		}
		if answer.selected_options.is_empty() {
			return if question.multi {
				format!("{}: []", question.id)
			} else {
				format!("{}: (cancelled)", question.id)
			};
		}
		if question.multi {
			format!("{}: [{}]", question.id, answer.selected_options.join(", "))
		} else {
			format!("{}: {}", question.id, answer.selected_options[0])
		}
	}
	if questions.len() == 1 {
		let question = &questions[0];
		let answer = &answers[0];
		let mut parts: Vec<String> = Vec::new();
		if !answer.selected_options.is_empty() {
			parts.push(format!("User selected: {}", answer.selected_options.join(", ")));
		}
		if let Some(custom) = answer.custom_input.as_deref().filter(|text| !text.trim().is_empty()) {
			parts.push(format!("User provided custom input: {}", custom.trim()));
		}
		if parts.is_empty() {
			one(question, answer)
		} else {
			parts.join("\n")
		}
	} else {
		format!(
			"User answers:\n{}",
			questions
				.iter()
				.zip(answers)
				.map(|(q, a)| one(q, a))
				.collect::<Vec<_>>()
				.join("\n")
		)
	}
}

/// Parse ast_edit ops (legacy parse_ops,
/// crates/pi-agent/src/tools/ast_edit.rs:434-476): 1..=16 entries,
/// non-empty unique patterns.
fn parse_ast_edit_ops(args: &Value) -> Result<Vec<(String, String)>> {
	let entries = args
		.get("ops")
		.and_then(Value::as_array)
		.ok_or_else(|| ApiError::invalid_request("missing 'ops' parameter"))?;
	if entries.is_empty() || entries.len() > MAX_AST_EDIT_OPS {
		return Err(ApiError::invalid_request(format!(
			"`ops` must include 1..={MAX_AST_EDIT_OPS} op entries"
		)));
	}
	let mut seen: Vec<String> = Vec::new();
	let mut ops = Vec::with_capacity(entries.len());
	for (index, entry) in entries.iter().enumerate() {
		ensure_only_keys(entry, &["pat", "out"])?;
		let pat = required_nonempty_str(entry, "pat")?.to_string();
		let out = entry
			.get("out")
			.and_then(Value::as_str)
			.ok_or_else(|| ApiError::invalid_request(format!("`ops[{index}].out` must be a string")))?
			.to_string();
		if seen.contains(&pat) {
			return Err(ApiError::invalid_request(format!("Duplicate rewrite pattern: {pat}")));
		}
		seen.push(pat.clone());
		ops.push((pat, out));
	}
	Ok(ops)
}

/// Parse ast_edit paths (legacy parse_paths,
/// crates/pi-agent/src/tools/ast_edit.rs:478-501): 1..=64 non-blank strings.
fn parse_ast_edit_paths(args: &Value) -> Result<Vec<String>> {
	let entries = args
		.get("paths")
		.and_then(Value::as_array)
		.ok_or_else(|| ApiError::invalid_request("missing 'paths' parameter"))?;
	if entries.is_empty() || entries.len() > MAX_AST_EDIT_PATHS {
		return Err(ApiError::invalid_request(format!(
			"`paths` must include 1..={MAX_AST_EDIT_PATHS} entries"
		)));
	}
	let mut paths = Vec::with_capacity(entries.len());
	for (index, entry) in entries.iter().enumerate() {
		let path = entry
			.as_str()
			.ok_or_else(|| ApiError::invalid_request(format!("`paths[{index}]` must be a string")))?;
		if path.trim().is_empty() {
			return Err(ApiError::invalid_request(format!("`paths[{index}]` must be a non-empty path")));
		}
		paths.push(path.to_string());
	}
	Ok(paths)
}

/// One line of the shared line-diff core: context carries both file
/// coordinates, delete its new-file position (`new_line` = the new-file
/// line the deletion occupies, for `firstChangedLine`), insert its
/// new-file line. Text borrows the input lines (`str::lines` drops a
/// trailing `\r`, so CRLF files diff/render as LF — adapter caveat).
enum DiffOp<'a> {
	Context { old_line: usize, new_line: usize, text: &'a str },
	Delete { old_line: usize, new_line: usize, text: &'a str },
	Insert { new_line: usize, text: &'a str },
}

impl DiffOp<'_> {
	fn is_change(&self) -> bool {
		!matches!(self, DiffOp::Context { .. })
	}

	fn new_line_pos(&self) -> usize {
		match self {
			DiffOp::Context { new_line, .. } | DiffOp::Delete { new_line, .. } | DiffOp::Insert { new_line, .. } => *new_line,
		}
	}
}

/// Shared LCS diff core (extracted from `diff_lines`): LCS when the line
/// product is small, index-zip fallback otherwise (also for an empty side).
fn diff_ops<'a>(before: &'a str, after: &'a str) -> Vec<DiffOp<'a>> {
	let old: Vec<&'a str> = before.lines().collect();
	let after_lines: Vec<&'a str> = after.lines().collect();
	let mut ops: Vec<DiffOp<'a>> = Vec::new();
	let product = old.len().saturating_mul(after_lines.len());
	if product <= 1_000_000 && !old.is_empty() && !after_lines.is_empty() {
		// LCS lengths table (old.len()+1) x (after.len()+1).
		let cols = after_lines.len() + 1;
		let mut table = vec![0u32; (old.len() + 1) * cols];
		for i in (0..old.len()).rev() {
			for j in (0..after_lines.len()).rev() {
				table[i * cols + j] = if old[i] == after_lines[j] {
					table[(i + 1) * cols + (j + 1)] + 1
				} else {
					table[(i + 1) * cols + j].max(table[i * cols + (j + 1)])
				};
			}
		}
		let (mut i, mut j) = (0usize, 0usize);
		while i < old.len() && j < after_lines.len() {
			if old[i] == after_lines[j] {
				ops.push(DiffOp::Context { old_line: i + 1, new_line: j + 1, text: old[i] });
				i += 1;
				j += 1;
			} else if table[(i + 1) * cols + j] >= table[i * cols + (j + 1)] {
				ops.push(DiffOp::Delete { old_line: i + 1, new_line: j + 1, text: old[i] });
				i += 1;
			} else {
				ops.push(DiffOp::Insert { new_line: j + 1, text: after_lines[j] });
				j += 1;
			}
		}
		while i < old.len() {
			ops.push(DiffOp::Delete { old_line: i + 1, new_line: j + 1, text: old[i] });
			i += 1;
		}
		while j < after_lines.len() {
			ops.push(DiffOp::Insert { new_line: j + 1, text: after_lines[j] });
			j += 1;
		}
	} else {
		let max_lines = old.len().max(after_lines.len());
		for index in 0..max_lines {
			match (old.get(index), after_lines.get(index)) {
				(Some(old_line), Some(new_line)) if old_line == new_line => {
					ops.push(DiffOp::Context {
						old_line: index + 1,
						new_line: index + 1,
						text: old_line,
					});
				},
				(old_line, new_line) => {
					if let Some(line) = old_line {
						ops.push(DiffOp::Delete { old_line: index + 1, new_line: index + 1, text: line });
					}
					if let Some(line) = new_line {
						ops.push(DiffOp::Insert { new_line: index + 1, text: line });
					}
				},
			}
		}
	}
	ops
}

/// Plain line diff for ast_edit previews: `-LINE:text` / `+LINE:text`
/// (legacy render_file_changes without hashline tags,
/// crates/pi-agent/src/tools/ast_edit.rs:843-859). LCS when the line
/// product is small, index-zip fallback otherwise; output capped.
fn diff_lines_from_ops(ops: &[DiffOp<'_>]) -> Vec<String> {
	const MAX_DIFF_LINES: usize = 120;
	const MAX_DIFF_LINE_CHARS: usize = 200;
	fn cap(text: &str) -> String {
		text.chars().take(MAX_DIFF_LINE_CHARS).collect()
	}
	// Trailing newline-only differences (same lines) render nothing: they
	// produce only context ops.
	let mut out: Vec<String> = Vec::new();
	for op in ops {
		match op {
			DiffOp::Delete { old_line, text, .. } => out.push(format!("-{}:{}", old_line, cap(text))),
			DiffOp::Insert { new_line, text } => out.push(format!("+{}:{}", new_line, cap(text))),
			DiffOp::Context { .. } => {},
		}
	}
	if out.len() > MAX_DIFF_LINES {
		let total = out.len();
		out.truncate(MAX_DIFF_LINES);
		out.push(format!("… [diff truncated: showing {MAX_DIFF_LINES} of {total} changed lines]"));
	}
	out
}

/// `details` payload for a file-mutating tool: `{path, diff}` plus
/// `firstChangedLine` when any line changed (mirrors the edit arm).
fn details_with_diff(path: &str, before: &str, after: &str) -> Value {
	let (diff, first_changed_line) = numbered_diff(before, after);
	let mut details = json!({"path": path});
	details["diff"] = json!(diff);
	if let Some(first_changed_line) = first_changed_line {
		details["firstChangedLine"] = json!(first_changed_line);
	}
	details
}

/// Numbered diff string shaped after OMP TS
/// `~/omp-work/packages/coding-agent/src/edit/diff.ts:54-56`
/// (`formatNumberedDiffLine`: `-<line>|<text>` / `+<line>|<text>` /
/// ` <line>|<text>`) and `:235,244-343` (`generateDiffString` with
/// `contextLines = 2`): changes plus 2 context lines on each side,
/// context rows numbered in old-file coordinates, `firstChangedLine` in
/// new-file coordinates (OMP's addMatchingBracketContextRows block rows
/// are dropped). Returns an empty diff and no first line when the inputs
/// have identical lines.
fn numbered_diff(before: &str, after: &str) -> (String, Option<usize>) {
	numbered_diff_from_ops(&diff_ops(before, after))
}

fn numbered_diff_from_ops(ops: &[DiffOp<'_>]) -> (String, Option<usize>) {
	const CONTEXT_LINES: usize = 2;
	let change_indices: Vec<usize> =
		ops.iter().enumerate().filter(|(_, op)| op.is_change()).map(|(index, _)| index).collect();
	let Some(&first_index) = change_indices.first() else {
		return (String::new(), None);
	};
	let first_changed_line = ops[first_index].new_line_pos();
	let mut out: Vec<String> = Vec::new();
	for (index, op) in ops.iter().enumerate() {
		match op {
			DiffOp::Context { old_line, text, .. } => {
				let next_change = change_indices.partition_point(|&change| change < index);
				let near_prev = next_change > 0 && index - change_indices[next_change - 1] <= CONTEXT_LINES;
				let near_next =
					next_change < change_indices.len() && change_indices[next_change] - index <= CONTEXT_LINES;
				if near_prev || near_next {
					out.push(format!(" {old_line}|{text}"));
				}
			},
			DiffOp::Delete { old_line, text, .. } => out.push(format!("-{old_line}|{text}")),
			DiffOp::Insert { new_line, text } => out.push(format!("+{new_line}|{text}")),
		}
	}
	// Bound the journal/UI payload: the index-zip fallback in diff_ops
	// can label a whole shifted tail as changed on large files, and a
	// minified single-line file would otherwise emit the full line.
	const MAX_DIFF_LINES: usize = 400;
	const MAX_DIFF_LINE_CHARS: usize = 500;
	let truncated = out.len() > MAX_DIFF_LINES;
	out.truncate(MAX_DIFF_LINES);
	for line in &mut out {
		if line.chars().count() > MAX_DIFF_LINE_CHARS {
			*line = line.chars().take(MAX_DIFF_LINE_CHARS).collect::<String>() + "…";
		}
	}
	if truncated {
		out.push("… diff truncated".to_string());
	}
	(out.join("\n"), Some(first_changed_line))
}

/// Split a `;`-separated path list (OMP TS `toPathList` semantics: trim
/// segments, drop empties; absent/blank = workspace root sentinel `None`).
fn split_path_list(raw: Option<&str>) -> Vec<Option<String>> {
	let parts: Vec<Option<String>> = raw
		.map(|value| {
			value
				.split(';')
				.map(str::trim)
				.filter(|part| !part.is_empty())
				.map(|part| Some(part.to_string()))
				.collect()
		})
		.unwrap_or_default();
	if parts.is_empty() {
		vec![None]
	} else {
		parts
	}
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
	args
		.get(key)
		.and_then(Value::as_str)
		.ok_or_else(|| ApiError::invalid_request(format!("missing string argument: {key}")))
}

fn required_nonempty_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
	let value = required_str(args, key)?;
	if value.trim().is_empty() {
		return Err(ApiError::invalid_request(format!("argument must not be empty: {key}")));
	}
	Ok(value)
}

/// Lenient required string: whitespace-only values pass (a single space
/// is a legitimate edit `old`/grep `pattern`); only a truly empty string
/// is rejected.
fn required_present_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
	let value = required_str(args, key)?;
	if value.is_empty() {
		return Err(ApiError::invalid_request(format!("argument must not be empty: {key}")));
	}
	Ok(value)
}

fn optional_usize(args: &Value, key: &str) -> Result<Option<usize>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => {
			if let Some(number) = value.as_u64() {
				usize::try_from(number)
					.map(Some)
					.map_err(|_| ApiError::invalid_request(format!("{key} is out of range")))
			} else if let Some(number) =
				value.as_f64().filter(|n| n.is_finite() && *n >= 0.0)
			{
				// Providers sometimes emit integral floats (10.0); OMP floors.
				let floored = number.floor();
				if floored > usize::MAX as f64 {
					Err(ApiError::invalid_request(format!("{key} is out of range")))
				} else {
					Ok(Some(floored as usize))
				}
			} else {
				Err(ApiError::invalid_request(format!(
					"{key} must be a non-negative integer"
				)))
			}
		},
	}
}

fn optional_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => value
			.as_str()
			.map(Some)
			.ok_or_else(|| ApiError::invalid_request(format!("{key} must be a string"))),
	}
}

fn optional_bool(args: &Value, key: &str) -> Result<Option<bool>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => value
			.as_bool()
			.map(Some)
			.ok_or_else(|| ApiError::invalid_request(format!("{key} must be a boolean"))),
	}
}

fn optional_f64(args: &Value, key: &str) -> Result<Option<f64>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => value
			.as_f64()
			.filter(|number| number.is_finite())
			.map(Some)
			.ok_or_else(|| ApiError::invalid_request(format!("{key} must be a number"))),
	}
}

/// Single-quote a value for POSIX shell embedding.
fn shell_single_quote(value: &str) -> String {
	format!("'{}'", value.replace('\'', "'\\''"))
}

/// Reject `bash` `pty`/`async` true values explicitly (OMP bash.ts:319-342
/// schema includes them, but this host has no PTY/background mode — a
/// documented remaining gap, never a silent ignore). False/absent keeps
/// the default synchronous non-PTY behavior.
fn ensure_bash_pty_async_supported(args: &Value) -> Result<()> {
	if optional_bool(args, "pty")? == Some(true) {
		return Err(ApiError::invalid_request("bash pty mode is not supported by this host"));
	}
	if optional_bool(args, "async")? == Some(true) {
		return Err(ApiError::invalid_request("bash async mode is not supported by this host"));
	}
	Ok(())
}

/// Wrap `command` in a subshell that `cd`s first (OMP bash.ts `cwd`):
/// `(cd -- <quoted> && <command>\n)`. The newline before the closing
/// paren keeps heredoc terminator lines and trailing `#` comments from
/// absorbing it. The subshell keeps the persistent
/// shell's cwd unchanged after the call. Resolution: an absolute `cwd`
/// is used as-is; a relative one resolves against the workspace root
/// when the host workspace exposes it, otherwise against the shell's
/// current directory.
fn bash_command_with_cwd(
	command: &str,
	cwd: &str,
	workspace_root: Option<&std::path::Path>,
) -> String {
	let resolved = if std::path::Path::new(cwd).is_absolute() {
		cwd.to_string()
	} else if let Some(root) = workspace_root {
		root.join(cwd).to_string_lossy().into_owned()
	} else {
		cwd.to_string()
	};
	format!("(cd -- {} && {command}\n)", shell_single_quote(&resolved))
}

/// Eval timeout (OMP eval.ts:97): absent = default, 0 = no deadline
/// (`Duration::ZERO`, which the shell port maps to effectively-unbounded),
/// otherwise clamped to `MAX_EVAL_TIMEOUT_SECS`.
fn eval_timeout_duration(args: &Value) -> Result<Duration> {
	match optional_usize(args, "timeout")? {
		None => Ok(Duration::from_secs(u64::try_from(DEFAULT_EVAL_TIMEOUT_SECS).unwrap_or(30))),
		Some(0) => Ok(Duration::ZERO),
		Some(seconds) => {
			Ok(Duration::from_secs(u64::try_from(seconds.min(MAX_EVAL_TIMEOUT_SECS)).unwrap_or(3600)))
		},
	}
}

/// Bracketed timeout line appended to bash/eval output (OMP bash.ts:
/// `[Command timed out after {secs} seconds]` when a finite timeout was
/// requested, plain `[Command timed out]` otherwise).
fn command_timeout_notice(timeout: Option<Duration>) -> String {
	match timeout {
		Some(duration) if !duration.is_zero() => {
			format!("[Command timed out after {} seconds]", duration.as_secs())
		},
		_ => "[Command timed out]".to_string(),
	}
}

fn truncate_text(text: &str, max: usize) -> (String, bool) {
	if text.len() <= max {
		return (text.to_string(), false);
	}
	let mut end = max;
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	let mut output = String::with_capacity(end + 16);
	output.push_str(&text[..end]);
	output.push_str("\n… [truncated]");
	(output, true)
}

/// Head truncation for read-side tools (OMP parity: line-boundary cut with
/// counts, `DEFAULT_MAX_BYTES` 50 KiB / `DEFAULT_MAX_LINES` 3000 head room).
/// Bash keeps [`truncate_text`] — the shell host adapter already tail-caps
/// raw output before this second-stage bound.
fn truncate_head(text: &str, max: usize) -> (String, bool) {
	const HEAD_MAX_BYTES: usize = 50 * 1024;
	const HEAD_MAX_LINES: usize = 3000;
	let budget = max.min(HEAD_MAX_BYTES);
	let total_lines = text.lines().count();
	if text.len() <= budget && total_lines <= HEAD_MAX_LINES {
		return (text.to_string(), false);
	}
	let total_bytes = text.len();
	let mut out = String::new();
	let mut shown_lines = 0usize;
	let mut wrote_any = false;
	for line in text.lines() {
		if shown_lines >= HEAD_MAX_LINES {
			break;
		}
		let extra = line.len() + usize::from(wrote_any);
		if out.len() + extra > budget {
			break;
		}
		if wrote_any {
			out.push('\n');
		}
		out.push_str(line);
		wrote_any = true;
		shown_lines += 1;
	}
	if !wrote_any {
		// Single over-budget line: show its char-boundary prefix.
		let first = text.lines().next().unwrap_or("");
		let mut cut = budget;
		while cut > 0 && !first.is_char_boundary(cut) {
			cut -= 1;
		}
		out.push_str(&first[..cut.min(first.len())]);
		shown_lines = 1;
	}
	out.push_str(&format!(
		"\n… [truncated: showing {shown_lines} of {total_lines} lines ({total_bytes} bytes); use offset/limit or a narrower path]"
	));
	(out, true)
}

#[cfg(test)]
mod truncate_head_tests {
	use super::truncate_head;

	#[test]
	fn head_truncation_is_line_bounded_with_counts() {
		let (text, truncated) = truncate_head("a\nb", 100);
		assert_eq!(text, "a\nb");
		assert!(!truncated);

		let many = (0..100).map(|i| format!("line{i}")).collect::<Vec<_>>().join("\n");
		let (text, truncated) = truncate_head(&many, 50);
		assert!(truncated);
		assert!(text.starts_with("line0\n"), "head kept: {text:.60}");
		assert!(text.contains("showing 8 of 100 lines"), "counts: {text:.120}");

		let long_line = "x".repeat(100);
		let (text, truncated) = truncate_head(&long_line, 10);
		assert!(truncated);
		assert!(text.starts_with("xxxxxxxxxx"), "prefix kept: {text:.40}");
		assert!(text.contains("showing 1 of 1 lines"), "counts: {text:.120}");

		let tall = vec!["a"; 3001].join("\n");
		let (text, truncated) = truncate_head(&tall, usize::MAX);
		assert!(truncated);
		assert!(text.contains("showing 3000 of 3001 lines"), "line cap: {text:.120}");
		let blank_head = "\n\nabc";
		let (text, truncated) = truncate_head(blank_head, 2);
		assert!(truncated);
		assert!(text.starts_with("\n\n"), "blank lines preserved: {text:.40}");
	}
}

fn combine_output(output: &crate::ports::ShellOutput) -> String {
	let mut combined = String::new();
	if !output.stdout.is_empty() {
		combined.push_str(&output.stdout);
	}
	if !output.stderr.is_empty() {
		if !combined.is_empty() && !combined.ends_with('\n') {
			combined.push('\n');
		}
		combined.push_str(&output.stderr);
	}
	combined
}

/// Read-only tools eligible for the concurrent path, verified against the
/// engine ports: `read` only calls `Workspace::read_text`, and
/// `glob`/`grep`/`ast_grep` only call `FileSearch` methods
/// (`list_files` / `grep_text` / `ast_grep_text`), which take a
/// `CancelSignal` and never write. Everything else (`write` incl.
/// xd://resolve|reject, `edit`, `bash`, `todo`, `think`, `web_search`,
/// `ask`, `ast_edit`, `eval`) stays on the strictly sequential path in
/// `run_turn` (ask is exclusive by design).
fn is_read_only_tool(name: &str) -> bool {
	matches!(name, "read" | "glob" | "grep" | "ast_grep")
}

fn summarize_tool(name: &str, args: &Value) -> String {
	summarize_tool_capped(name, args, 160)
}

/// Approval prompt body (OMP `formatApprovalPrompt`/`truncateForPrompt`):
/// same one-line tool summary, with room for long commands and payloads.
fn approval_prompt_text(name: &str, args: &Value) -> String {
	summarize_tool_capped(name, args, 2000)
}

fn summarize_tool_capped(name: &str, args: &Value, cap: usize) -> String {
	let raw = match name {
		"read" => format!("read {}", args.get("path").and_then(Value::as_str).unwrap_or("?")),
		"write" => format!("write {}", args.get("path").and_then(Value::as_str).unwrap_or("?")),
		"edit" => format!("edit {}", args.get("path").and_then(Value::as_str).unwrap_or("?")),
		"bash" => format!("bash {}", args.get("command").and_then(Value::as_str).unwrap_or("?")),
		"glob" => format!("glob {}", args.get("pattern").and_then(Value::as_str).unwrap_or("?")),
		"grep" => format!("grep {}", args.get("pattern").and_then(Value::as_str).unwrap_or("?")),
		"ast_grep" => format!("ast_grep {}", args.get("pat").and_then(Value::as_str).unwrap_or("?")),
		"todo" => format!("todo {}", args.get("op").and_then(Value::as_str).unwrap_or("view")),
		"think" => "think".to_string(),
		"web_search" => {
			format!("web_search {}", args.get("query").and_then(Value::as_str).unwrap_or("?"))
		},
		"ask" => {
			let count = args
				.get("questions")
				.and_then(Value::as_array)
				.map_or(0, Vec::len);
			let first = args
				.get("questions")
				.and_then(Value::as_array)
				.and_then(|items| items.first())
				.and_then(|item| item.get("question"))
				.and_then(Value::as_str)
				.unwrap_or("?");
			format!("ask [{count} question(s)] {first}")
		},
		"ast_edit" => {
			let ops = args.get("ops").and_then(Value::as_array).map_or(0, Vec::len);
			let paths = args.get("paths").and_then(Value::as_array).map_or(0, Vec::len);
			format!("ast_edit [{ops} op(s) x {paths} path(s)]")
		},
		"eval" => format!("eval {}", args.get("language").and_then(Value::as_str).unwrap_or("?")),
		_ => name.to_string(),
	};
	let (text, _) = truncate_text(&raw, cap);
	text
}

/// Application service: owns session lifecycle and dispatches protocol commands.
pub struct AppHost {
	store: Arc<dyn SessionLog>,
	model: Arc<dyn ModelGateway>,
	workspace: Arc<dyn Workspace>,
	shell: Arc<dyn Shell>,
	file_search: Arc<dyn FileSearch>,
	policy: Arc<dyn Policy>,
	approval: Arc<dyn ApprovalPort>,
	ask: Arc<dyn AskPort>,
	web_search: Arc<dyn WebSearchPort>,
	sink: Arc<dyn EventSink>,
	config: EngineConfig,
	active: tokio::sync::Mutex<Option<ActiveSession>>,
	prompt_gate: tokio::sync::Mutex<()>,
	lifecycle_gate: tokio::sync::Mutex<()>,
	model_windows: Arc<std::sync::RwLock<HashMap<String, u64>>>,
}

impl AppHost {
	#[allow(clippy::too_many_arguments, reason = "explicit port injection for tests and hosts")]
	pub fn new(
		store: Arc<dyn SessionLog>,
		model: Arc<dyn ModelGateway>,
		workspace: Arc<dyn Workspace>,
		shell: Arc<dyn Shell>,
		file_search: Arc<dyn FileSearch>,
		policy: Arc<dyn Policy>,
		approval: Arc<dyn ApprovalPort>,
		sink: Arc<dyn EventSink>,
		config: EngineConfig,
	) -> Arc<Self> {
		Self::new_with_extra(
			store,
			model,
			workspace,
			shell,
			file_search,
			policy,
			approval,
			Arc::new(UnavailableAskPort),
			Arc::new(UnavailableWebSearchPort),
			sink,
			config,
		)
	}

	/// `new` plus the slice-2 interactive/search ports. Hosts with no ask
	/// surface or no search gateway keep the unavailable defaults from
	/// `new` (ask reports cancelled, web_search reports unavailable).
	#[allow(clippy::too_many_arguments, reason = "explicit port injection for tests and hosts")]
	pub fn new_with_extra(
		store: Arc<dyn SessionLog>,
		model: Arc<dyn ModelGateway>,
		workspace: Arc<dyn Workspace>,
		shell: Arc<dyn Shell>,
		file_search: Arc<dyn FileSearch>,
		policy: Arc<dyn Policy>,
		approval: Arc<dyn ApprovalPort>,
		ask: Arc<dyn AskPort>,
		web_search: Arc<dyn WebSearchPort>,
		sink: Arc<dyn EventSink>,
		config: EngineConfig,
	) -> Arc<Self> {
		Arc::new(Self {
			store,
			model,
			workspace,
			shell,
			file_search,
			policy,
			approval,
			ask,
			web_search,
			sink,
			config,
			active: tokio::sync::Mutex::new(None),
			prompt_gate: tokio::sync::Mutex::new(()),
			lifecycle_gate: tokio::sync::Mutex::new(()),
			model_windows: Arc::new(std::sync::RwLock::new(HashMap::new())),
		})
	}

	pub async fn execute(&self, method: &str, params: Value) -> Result<Value> {
		match method {
			"session.list" => {
				let sessions = self.store.list().await?;
				Ok(json!({"sessions": sessions}))
			},
			"session.create" => {
				let params: SessionCreateParams = parse_params(params)?;
				let workspace = params
					.workspace
					.unwrap_or_else(|| self.config.default_workspace.clone());
				if workspace != self.config.default_workspace {
					return Err(ApiError::invalid_request("unsupported workspace"));
				}
				let _lifecycle = self.lifecycle_gate.lock().await;
				self.close_active().await;
				let session_id = unique_id("s");
				self.store.create(&session_id, &workspace).await?;
				let snapshot = self.open_session(&session_id).await?;
				Ok(json!({"session": snapshot}))
			},
			"session.open" => {
				let params: SessionOpenParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				self.close_active().await;
				let snapshot = self.open_session(&params.session_id).await?;
				Ok(json!({"session": snapshot}))
			},
			"session.delete" => {
				let params: SessionDeleteParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				let was_active = self.close_active_if(&params.session_id).await;
				match self.store.delete(&params.session_id).await {
					Ok(()) => Ok(json!({"deleted": true})),
					Err(error) => {
						if was_active && error.code == ErrorCode::Conflict {
							let _ = self.open_session(&params.session_id).await;
						}
						Err(error)
					},
				}
			},
			"session.rename" => {
				let params: SessionRenameParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				// Adapted from legacy set_session_name (crates/aragent/src/rpc/session.rs:1910-1922, kept in place): an empty cleaned title is rejected.
				let title = clean_title(&params.title);
				if title.is_empty() {
					return Err(ApiError::invalid_request("title must not be empty"));
				}
				let title = self.rename_session(&params.session_id, title).await?;
				Ok(json!({"session_id": params.session_id, "title": title}))
			},
			"session.fork" => {
				let params: SessionForkParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				// Snapshot-copy the source journal first (it may be the active session, even mid-turn): fork never mutates the source, and a failed copy leaves the live session untouched (legacy fork flushes, copies, then switches: crates/aragent/src/rpc/session.rs:1828-1830,1900).
				let new_session_id = unique_id("s");
				self
					.store
					.fork(&params.session_id, &new_session_id, params.at_seq)
					.await?;
				self.close_active().await;
				let snapshot = self.open_session(&new_session_id).await?;
				Ok(json!({"session": snapshot}))
			},
			"session.rewind" => {
				let params: SessionRewindParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let text = self.rewind_session(&params.session_id, params.seq).await?;
				Ok(json!({"session_id": params.session_id, "seq": params.seq, "text": text}))
			},
			"turn.prompt" => {
				let params: TurnPromptParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let (turn_id, user_seq) = self.prompt(params).await?;
				Ok(match user_seq {
					Some(seq) => json!({"turn_id": turn_id, "seq": seq}),
					None => json!({"turn_id": turn_id}),
				})
			},
			"turn.cancel" => {
				let params: TurnCancelParams = parse_params(params)?;
				self.cancel_active(params.session_id.as_deref()).await?;
				Ok(json!({}))
			},
			"queue.list" => {
				let params: QueueListParams = parse_params(params)?;
				let queue = self.queue_list(params.session_id.as_deref()).await?;
				Ok(json!({"queue": queue
					.iter()
					.map(|entry| {
						let mut view = json!({
							"prompt_id": entry.prompt_id,
							"text": entry.text,
							"turn_id": entry.turn_id,
						});
						if !entry.attachments.is_empty() {
							view["attachments"] = serde_json::to_value(&entry.attachments)
								.unwrap_or(Value::Null);
						}
						view
					})
					.collect::<Vec<_>>()}))
			},
			"queue.drop" => {
				let params: QueueDropParams = parse_params(params)?;
				let dropped = self
					.queue_drop(params.session_id.as_deref(), &params.prompt_id)
					.await?;
				Ok(json!({"prompt_id": params.prompt_id, "dropped": dropped}))
			},
			"approval.respond" => {
				let params: ApprovalRespondParams = parse_params(params)?;
				self.approval.respond(&params.request_id, params.allow)?;
				Ok(json!({}))
			},
			"ask.respond" => {
				let params: AskRespondParams = parse_params(params)?;
				self.ask.respond(&params.request_id, params.answers, params.cancelled)?;
				Ok(json!({}))
			},
			"models.list" => {
				let models = self.model.list_models().await?;
				if let Ok(mut cache) = self.model_windows.write() {
					for model in &models {
						if let Some(window) = model.context_window.filter(|w| *w > 0) {
							cache.insert(model.id.clone(), window);
						}
					}
				}
				Ok(json!({"models": models}))
			},
			other => Err(invalid_method(other)),
		}
	}

	pub async fn shutdown(&self) {
		let _lifecycle = self.lifecycle_gate.lock().await;
		self.close_active().await;
	}

	async fn prompt(&self, params: TurnPromptParams) -> Result<(String, Option<u64>)> {
		let _gate = self.prompt_gate.lock().await;
		let tx = {
			let guard = self.active.lock().await;
			let Some(active) = guard.as_ref() else {
				return Err(ApiError::new(ErrorCode::NotFound, "no active session"));
			};
			if active.session_id != params.session_id {
				return Err(ApiError::conflict("session is not active"));
			}
			active.tx.clone()
		};
		let (reply_tx, reply_rx) = oneshot::channel();
		if tx
			.send(ActorCommand::Prompt {
				input: TurnPromptInput {
					prompt_id: params.prompt_id,
					text: params.text,
					model: params.model,
					attachments: params.attachments,
				},
				reply: reply_tx,
			})
			.await
			.is_err()
		{
			return Err(ApiError::conflict("session actor is not running"));
		}
		match reply_rx.await {
			Ok(result) => result,
			Err(_) => Err(ApiError::internal("session actor dropped reply")),
		}
	}

	async fn rename_session(&self, session_id: &str, title: String) -> Result<String> {
		let _lifecycle = self.lifecycle_gate.lock().await;
		let tx = {
			let guard = self.active.lock().await;
			guard
				.as_ref()
				.filter(|active| active.session_id == session_id)
				.map(|active| active.tx.clone())
		};
		if let Some(tx) = tx {
			// The actor owns the writer of the active session; a mid-turn rename is queued by the actor and answered immediately (applied after the turn).
			let (reply_tx, reply_rx) = oneshot::channel();
			if tx
				.send(ActorCommand::Rename { title: title.clone(), reply: reply_tx })
				.await
				.is_err()
			{
				return Err(ApiError::conflict("session actor is not running"));
			}
			match reply_rx.await {
				Ok(result) => result?,
				Err(_) => return Err(ApiError::internal("session actor dropped reply")),
			}
		} else {
			let mut opened = self.store.open_writer(session_id).await?;
			let event = opened
				.writer
				.append(EventKind::SessionRenamed { title: title.clone() })
				.await?;
			if let Some(live) = project_journal_event(session_id, &event, None) {
				self.sink.emit(live);
			}
		}
		Ok(title)
	}

	/// `session.rewind` routing: the active session's actor owns the writer
	/// (and cancels any running turn first); an inactive session rewinds
	/// through the store directly. Returns the rewound user text.
	async fn rewind_session(&self, session_id: &str, seq: u64) -> Result<String> {
		let _lifecycle = self.lifecycle_gate.lock().await;
		let tx = {
			let guard = self.active.lock().await;
			guard
				.as_ref()
				.filter(|active| active.session_id == session_id)
				.map(|active| active.tx.clone())
		};
		if let Some(tx) = tx {
			let (reply_tx, reply_rx) = oneshot::channel();
			if tx.send(ActorCommand::Rewind { seq, reply: reply_tx }).await.is_err() {
				return Err(ApiError::conflict("session actor is not running"));
			}
			match reply_rx.await {
				Ok(result) => result,
				Err(_) => Err(ApiError::internal("session actor dropped reply")),
			}
		} else {
			Ok(self.store.rewind(session_id, seq).await?.text)
		}
	}

	async fn cancel_active(&self, session_id: Option<&str>) -> Result<()> {
		let guard = self.active.lock().await;
		let Some(active) = guard.as_ref() else {
			return Ok(());
		};
		if let Some(requested) = session_id
			&& requested != active.session_id
		{
			return Err(ApiError::conflict("session is not active"));
		}
		if let Some(cancel) = active
			.cancel_slot
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.as_ref()
		{
			let _ = cancel.send(true);
		}
		Ok(())
	}

	/// Active-session tx for queue ops: `None` session means the active
	/// session (like cancel); a mismatched id conflicts, no active
	/// session yields `None` (list reads empty, drop reads not-dropped).
	async fn queue_tx(
		&self,
		session_id: Option<&str>,
	) -> Result<Option<mpsc::Sender<ActorCommand>>> {
		let guard = self.active.lock().await;
		let Some(active) = guard.as_ref() else {
			return Ok(None);
		};
		if let Some(requested) = session_id
			&& requested != active.session_id
		{
			return Err(ApiError::conflict("session is not active"));
		}
		Ok(Some(active.tx.clone()))
	}

	async fn queue_list(&self, session_id: Option<&str>) -> Result<Vec<QueuedPromptView>> {
		let Some(tx) = self.queue_tx(session_id).await? else {
			return Ok(Vec::new());
		};
		let (reply_tx, reply_rx) = oneshot::channel();
		if tx.send(ActorCommand::QueueList { reply: reply_tx }).await.is_err() {
			return Ok(Vec::new());
		}
		Ok(reply_rx.await.unwrap_or_default())
	}

	async fn queue_drop(&self, session_id: Option<&str>, prompt_id: &str) -> Result<bool> {
		let Some(tx) = self.queue_tx(session_id).await? else {
			return Ok(false);
		};
		let (reply_tx, reply_rx) = oneshot::channel();
		if tx
			.send(ActorCommand::QueueDrop { prompt_id: prompt_id.to_string(), reply: reply_tx })
			.await
			.is_err()
		{
			return Ok(false);
		}
		Ok(reply_rx.await.unwrap_or(false))
	}

	async fn close_active(&self) {
		let active = self.active.lock().await.take();
		if let Some(active) = active {
			close_active_session(active).await;
		}
	}

	async fn close_active_if(&self, session_id: &str) -> bool {
		let active = {
			let mut guard = self.active.lock().await;
			if guard
				.as_ref()
				.is_some_and(|active| active.session_id == session_id)
			{
				guard.take()
			} else {
				None
			}
		};
		if let Some(active) = active {
			close_active_session(active).await;
			true
		} else {
			false
		}
	}

	async fn open_session(&self, session_id: &str) -> Result<SessionSnapshot> {
		let opened = self.store.open_writer(session_id).await?;
		let OpenedSession { header, events, writer, corrupt } = opened;
		let folded = history_snapshot_from_events(&events);
		let crate::ports::HistorySnapshot { messages: history, history_seqs, prompt_records } =
			folded;
		let interrupted_calls = interrupted_tool_calls(&events);
		let interrupted_turns = interrupted_turns(&events);
		// A fork prefix cut at `forked_from_seq` leaves its last turn/tool
		// call unfinished by construction, not by interruption. Suppress those
		// markers in forked sessions (initiating event seq <= boundary);
		// genuinely interrupted markers in non-forked sessions are unchanged.
		let (interrupted_calls, interrupted_turns) = match header.forked_from_seq {
			Some(boundary) => {
				let mut turn_seq: HashMap<&str, u64> = HashMap::new();
				let mut call_seq: HashMap<&str, u64> = HashMap::new();
				for event in &events {
					match &event.kind {
						EventKind::UserMessage { turn_id, .. } => {
							turn_seq.entry(turn_id.as_str()).or_insert(event.seq);
						},
						EventKind::AssistantMessage { data, .. } => {
							for call in &data.tool_calls {
								call_seq.entry(call.id.as_str()).or_insert(event.seq);
							}
						},
						_ => {},
					}
				}
				(
					interrupted_calls
						.into_iter()
						.filter(|id| call_seq.get(id.as_str()).is_none_or(|seq| *seq > boundary))
						.collect(),
					interrupted_turns
						.into_iter()
						.filter(|id| turn_seq.get(id.as_str()).is_none_or(|seq| *seq > boundary))
						.collect(),
				)
			},
			None => (interrupted_calls, interrupted_turns),
		};
		let mut context = match events.iter().rev().find_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } if !data.synthetic => data
				.usage
				.as_ref()
				.filter(|usage| usage.has_token_counts())
				.map(|usage| (usage.clone(), data.model.clone())),
			_ => None,
		}) {
			Some((usage, model_id)) => {
				let window = model_id
					.as_deref()
					.filter(|id| !id.is_empty())
					.and_then(|id| {
						self
							.model_windows
							.read()
							.ok()
							.and_then(|cache| cache.get(id).copied())
					});
				Some(ContextUsage::from_usage(&usage, window))
			},
			None => None,
		};
		// A compaction newer than the last usage-bearing assistant reply
		// is the current context load: snapshot percent (and the actor's
		// restored trigger input) reflect summary+tail, not the stale
		// pre-compaction usage.
		let last_compaction = events.iter().rev().find_map(|event| match &event.kind {
			EventKind::ContextCompacted { tokens_after, model, .. } => {
				Some((event.seq, *tokens_after, model.clone()))
			},
			_ => None,
		});
		let last_usage_seq = events.iter().rev().find_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } if !data.synthetic
				&& data
					.usage
					.as_ref()
					.is_some_and(|usage| usage.has_token_counts()) =>
			{
				Some(event.seq)
			},
			_ => None,
		});
		if let Some((cseq, tokens_after, cmodel)) = last_compaction {
			if last_usage_seq.is_none_or(|useq| cseq > useq) {
				let window = cmodel
					.as_deref()
					.filter(|id| !id.is_empty())
					.and_then(|id| {
						self
							.model_windows
							.read()
							.ok()
							.and_then(|cache| cache.get(id).copied())
					})
					.or_else(|| context.as_ref().and_then(|ctx| ctx.window));
				let percent = window
					.map(|w| u32::try_from(tokens_after.saturating_mul(100) / w.max(1)).unwrap_or(100));
				context = Some(ContextUsage { used_tokens: tokens_after, window, percent });
			}
		}
		let actor_context = context.clone();
		// Fork-boundary projection: the turn/tool cut at `forked_from_seq`
		// is unfinished by construction, so summaries/timeline get the
		// boundary-aware folds (open boundary turn → interrupted; boundary
		// tool row → finished error row) matching the suppressed
		// interrupted markers above instead of a perpetually-running turn.
		let (turns, timeline) = match header.forked_from_seq {
			Some(boundary) => (
				crate::ports::turn_summaries_forked(&events, boundary),
				crate::ports::project_timeline_forked(&events, boundary),
			),
			None => (
				crate::ports::turn_summaries(&events),
				crate::ports::project_timeline(&events),
			),
		};
		let stats = crate::ports::session_stats(&events);
		let todo_phases: Vec<TodoPhase> = crate::ports::todo_phases_from_events(&events)
			.into_iter()
			.filter_map(|value| serde_json::from_value(value).ok())
			.collect();
		let last_model = events.iter().rev().find_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } => {
				data.model.clone().filter(|model| !model.is_empty())
			},
			_ => None,
		});
		let snapshot = SessionSnapshot {
			header,
			events,
			interrupted_calls,
			interrupted_turns,
			context,
			turns,
			stats: Some(stats),
			timeline,
			last_model,
			corrupt,
		};
		if corrupt {
			// Degraded read-only open: the snapshot folds from the valid
			// journal prefix; no actor is spawned (prompts find no active
			// session), the previous active session is closed.
			self.close_active().await;
			return Ok(snapshot);
		}
		let (tx, rx) = mpsc::channel(16);
		let running = Arc::new(AtomicBool::new(false));
		let cancel_slot: CancelSlot = Arc::new(Mutex::new(None));
		let mut actor = SessionActor::new(
			session_id.to_string(),
			writer,
			history,
			history_seqs,
			prompt_records,
			actor_context,
			todo_phases,
			self.model.clone(),
			self.workspace.clone(),
			snapshot.header.workspace.clone(),
			self.shell.clone(),
			self.file_search.clone(),
			self.policy.clone(),
			self.approval.clone(),
			self.sink.clone(),
			self.config.clone(),
			self.model_windows.clone(),
			running,
			cancel_slot.clone(),
		);
		actor.ask = self.ask.clone();
		actor.web_search = self.web_search.clone();
		let join = tokio::spawn(actor.run(rx));
		let active = ActiveSession { session_id: session_id.to_string(), tx, join, cancel_slot };
		*self.active.lock().await = Some(active);
		Ok(snapshot)
	}
}

fn project_journal_event(
	session_id: &str,
	event: &JournalEvent,
	context: Option<ContextUsage>,
) -> Option<AgentEvent> {
	match &event.kind {
		EventKind::UserMessage { turn_id, data } => Some(AgentEvent::UserMessage {
			session_id: session_id.to_string(),
			seq: event.seq,
			ts: event.ts,
			turn_id: turn_id.clone(),
			text: data.text.clone(),
			prompt_id: data.prompt_id.clone(),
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
		}),
		EventKind::ToolResult { data, .. } => Some(AgentEvent::ToolResult {
			session_id: session_id.to_string(),
			seq: event.seq,
			ts: event.ts,
			call_id: data.call_id.clone(),
			ok: data.ok,
			content: data.content.clone(),
			error: data.error.clone(),
			truncated: data.truncated,
			edit_context_before: data.edit_context_before.clone(),
			edit_context_after: data.edit_context_after.clone(),
			details: data.details.clone(),
		}),
		EventKind::TurnFinished { turn_id, data } => Some(AgentEvent::TurnFinished {
			session_id: session_id.to_string(),
			seq: event.seq,
			ts: event.ts,
			turn_id: turn_id.clone(),
			status: data.status,
			error: data.error.clone(),
			reason: data.reason.clone(),
		}),
		EventKind::SessionRenamed { title } => Some(AgentEvent::SessionRenamed {
			session_id: session_id.to_string(),
			seq: event.seq,
			ts: event.ts,
			title: title.clone(),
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
	}
}

async fn close_active_session(active: ActiveSession) {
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
mod tests {
	use serde_json::json;

	use super::*;

	#[test]
	fn tool_argument_validation_rejects_unknown_and_malformed_args() {
		let config = EngineConfig::default();
		assert!(validate_tool_arguments("read", &json!({"path": "a"}), &config).is_ok());
		assert!(validate_tool_arguments("read", &json!({}), &config).is_err());
		assert!(
			validate_tool_arguments("read", &json!({"path": "a", "unknown": true}), &config).is_err()
		);
		assert!(validate_tool_arguments("read", &json!({"path": "a", "limit": 0}), &config).is_ok());
		assert!(validate_tool_arguments("read", &json!({"path": "a", "limit": 2.0}), &config).is_ok());
		assert!(validate_tool_arguments("write", &json!({"path": "a"}), &config).is_err());
		assert!(validate_tool_arguments("bash", &json!({"command": "printf hi"}), &config).is_ok());
		assert!(validate_tool_arguments("unknown", &json!({}), &config).is_err());
		// Search-slice tools: valid shapes pass, malformed ones are rejected.
		assert!(validate_tool_arguments("glob", &json!({"pattern": "**/*.rs"}), &config).is_ok());
		assert!(validate_tool_arguments("glob", &json!({}), &config).is_err());
		assert!(
			validate_tool_arguments("glob", &json!({"pattern": " ", "limit": 0}), &config).is_err()
		);
		assert!(
			validate_tool_arguments("glob", &json!({"pattern": "x", "hidden": "yes"}), &config)
				.is_err()
		);
		assert!(
			validate_tool_arguments(
				"grep",
				&json!({"pattern": "foo", "case": false, "context": 2, "skip": 1}),
				&config
			)
			.is_ok()
		);
		assert!(
			validate_tool_arguments("grep", &json!({"pattern": "foo", "limit": 0}), &config).is_ok()
		);
		assert!(
			validate_tool_arguments("grep", &json!({"pattern": "foo", "bogus": 1}), &config).is_err()
		);
		assert!(
			validate_tool_arguments("ast_grep", &json!({"pat": "foo($X)", "skip": 1}), &config)
				.is_ok()
		);
		assert!(validate_tool_arguments("ast_grep", &json!({"pat": "  "}), &config).is_err());
		assert!(
			validate_tool_arguments("ast_grep", &json!({"pat": "x", "skip": -1}), &config).is_err()
		);
		assert!(
			validate_tool_arguments(
				"todo",
				&json!({"op": "init", "list": [{"phase": "P", "items": ["a"]}]}),
				&config
			)
			.is_ok()
		);
		assert!(validate_tool_arguments("todo", &json!({"op": "bogus"}), &config).is_err());
		assert!(
			validate_tool_arguments("todo", &json!({"op": "init", "items": [1]}), &config).is_err()
		);
		assert!(
			validate_tool_arguments("todo", &json!({"op": "init", "list": [{"phase": "P"}]}), &config)
				.is_err()
		);
		assert!(validate_tool_arguments("todo", &json!({"op": "view"}), &config).is_ok());
		assert!(validate_tool_arguments("think", &json!({"thoughts": "draft"}), &config).is_ok());
		assert!(validate_tool_arguments("think", &json!({}), &config).is_err());
		assert!(
			validate_tool_arguments("think", &json!({"thoughts": "x", "extra": true}), &config)
				.is_err()
		);
		// Slice-2 validation.
		assert!(validate_tool_arguments("web_search", &json!({"query": "rust"}), &config).is_ok());
		assert!(validate_tool_arguments("web_search", &json!({"query": "  "}), &config).is_err());
		assert!(
			validate_tool_arguments("web_search", &json!({"query": "x", "recency": "hour"}), &config).is_err()
		);
		assert!(
			validate_tool_arguments("web_search", &json!({"query": "x", "bogus": 1}), &config).is_err()
		);
		let ask_args = json!({"questions": [{"id": "q1", "question": "Pick?", "options": [{"label": "A"}, {"label": "B"}]}]});
		assert!(validate_tool_arguments("ask", &ask_args, &config).is_ok());
		assert!(validate_tool_arguments("ask", &json!({"questions": []}), &config).is_err());
		assert!(
			validate_tool_arguments(
				"ask",
				&json!({"questions": [{"id": "q1", "question": "Pick?", "options": [{"label": "Other (type your own)"}]}]}),
				&config
			)
			.is_err()
		);
		assert!(
			validate_tool_arguments(
				"ask",
				&json!({"questions": [{"id": "q1", "question": "Pick?", "options": []}]}),
				&config
			)
			.is_err()
		);
		assert!(
			validate_tool_arguments("ast_edit", &json!({"ops": [{"pat": "a", "out": "b"}], "paths": ["src"]}), &config).is_ok()
		);
		assert!(
			validate_tool_arguments(
				"ast_edit",
				&json!({"ops": [{"pat": "a", "out": "b"}, {"pat": "a", "out": "c"}], "paths": ["src"]}),
				&config
			)
			.is_err()
		);
		assert!(
			validate_tool_arguments("ast_edit", &json!({"ops": [], "paths": ["src"]}), &config)
				.is_err()
		);
		assert!(
			validate_tool_arguments("eval", &json!({"language": "py", "code": "1+1"}), &config)
				.is_ok()
		);
		assert!(
			validate_tool_arguments("eval", &json!({"language": "js", "code": "1+1"}), &config)
				.is_err()
		);
		assert!(validate_tool_arguments("eval", &json!({"code": "1+1"}), &config).is_err());
		assert!(
			validate_tool_arguments(
				"eval",
				&json!({"language": "py", "code": "x", "bogus": 1}),
				&config
			)
			.is_err()
		);
		// Batch A parity: bash cwd accepted, pty/async true explicitly rejected.
		assert!(
			validate_tool_arguments("bash", &json!({"command": "pwd", "cwd": "sub"}), &config).is_ok()
		);
		assert!(
			validate_tool_arguments("bash", &json!({"command": "pwd", "cwd": "  "}), &config).is_err()
		);
		assert!(
			validate_tool_arguments("bash", &json!({"command": "pwd", "pty": false}), &config).is_ok()
		);
		assert!(
			validate_tool_arguments("bash", &json!({"command": "pwd", "pty": true}), &config)
				.expect_err("pty rejected")
				.message
				.contains("pty")
		);
		assert!(
			validate_tool_arguments("bash", &json!({"command": "pwd", "async": true}), &config)
				.expect_err("async rejected")
				.message
				.contains("async")
		);
		// Batch A parity: web_search OMP aliases accepted.
		assert!(
			validate_tool_arguments(
				"web_search",
				&json!({"query": "rust", "max_tokens": 100, "num_search_results": 3}),
				&config
			)
			.is_ok()
		);
		// Batch A parity: stray empty items on todo view tolerated (todo.ts:83-86).
		assert!(validate_tool_arguments("todo", &json!({"op": "view", "items": []}), &config).is_ok());
		assert!(validate_tool_arguments("todo", &json!({"op": "append", "items": []}), &config).is_err());
		assert!(validate_tool_arguments("eval", &json!({"language": "py", "code": "x", "timeout": 0}), &config).is_ok());
	}

	#[test]
	fn edit_context_extracts_three_lines_and_extends_closing_brackets() {
		let text = "zero\none\ntwo\nthree\nOLD\nfive\nsix\nseven\neight";
		let (before, after) = edit_context(text, "OLD");
		assert_eq!(before.as_deref(), Some("one\ntwo\nthree"));
		assert_eq!(after.as_deref(), Some("five\nsix\nseven"));

		let closing =
			"head1\nhead2\nhead3\nOLD\nafter1\nafter2\nafter3\n}\n]\n);\n;\n,\nafter_extra_stop\n}";
		let (before, after) = edit_context(closing, "OLD");
		assert_eq!(before.as_deref(), Some("head1\nhead2\nhead3"));
		assert_eq!(after.as_deref(), Some("after1\nafter2\nafter3\n}\n]\n);\n;"));

		let stopped = "first\nOLD\na\nb\nc\nnot-closing\n}";
		let (before, after) = edit_context(stopped, "OLD");
		assert_eq!(before.as_deref(), Some("first"));
		assert_eq!(after.as_deref(), Some("a\nb\nc"));

		let crlf = "one\r\nOLD\r\ntwo\r\n";
		let (before, after) = edit_context(crlf, "OLD");
		assert_eq!(before.as_deref(), Some("one\r"));
		assert_eq!(after.as_deref(), Some("two\r"));

		let multiline = "a\nold1\nold2\nb\n";
		let (before, after) = edit_context(multiline, "old1\nold2\n");
		assert_eq!(before.as_deref(), Some("a"));
		assert_eq!(after.as_deref(), Some("b"));

		let (before, after) = edit_context("OLD\nlast", "OLD");
		assert!(before.is_none());
		assert_eq!(after.as_deref(), Some("last"));

		let (before, after) = edit_context("first\nOLD", "OLD");
		assert_eq!(before.as_deref(), Some("first"));
		assert!(after.is_none());
	}

	use crate::domain::{MessageRole, ModelInfo, ModelResponse, SessionHeader, SessionSummary};
	use crate::ports::ShellOutput;

	struct MemoryWriter {
		events: Arc<Mutex<Vec<JournalEvent>>>,
		seq: u64,
	}

	#[async_trait::async_trait]
	impl SessionWriter for MemoryWriter {
		async fn append(&mut self, kind: EventKind) -> Result<JournalEvent> {
			self.seq += 1;
			let event = JournalEvent {
				seq: self.seq,
				event_id: unique_id("ev"),
				ts: crate::domain::now_ms(),
				kind,
			};
			self.events.lock().expect("events").push(event.clone());
			Ok(event)
		}

		async fn flush(&mut self) -> Result<()> {
			Ok(())
		}
		async fn truncate_before(&mut self, seq: u64) -> Result<crate::ports::RewoundJournal> {
			let mut events = self.events.lock().expect("events");
			let (keep, text, prompt_id) = crate::ports::rewind_target(&events, seq)?;
			let kept: Vec<JournalEvent> = events[..keep].to_vec();
			events.truncate(keep);
			self.seq = kept.last().map_or(0, |event| event.seq);
			Ok(crate::ports::RewoundJournal { events: kept, text, prompt_id })
		}
	}

	#[derive(Default)]
	struct MemorySessionLog {
		sessions: Arc<Mutex<HashMap<String, (SessionHeader, Arc<Mutex<Vec<JournalEvent>>>)>>>,
	}

	#[async_trait::async_trait]
	impl SessionLog for MemorySessionLog {
		async fn list(&self) -> Result<Vec<SessionSummary>> {
			Ok(self
				.sessions
				.lock()
				.expect("sessions")
				.values()
				.map(|(header, _)| SessionSummary {
					id: header.session_id.clone(),
					created_at: header.created_at,
					workspace: header.workspace.clone(),
					title: None,
					last_activity_at: None,
					file_size_bytes: None,
					message_count: None,
					model: None,
					corrupt: false,
				})
				.collect())
		}

		async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
			let header = SessionHeader::new(session_id, workspace);
			self
				.sessions
				.lock()
				.expect("sessions")
				.insert(session_id.to_string(), (header.clone(), Arc::new(Mutex::new(Vec::new()))));
			Ok(header)
		}

		async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
			let (header, events) = {
				let sessions = self.sessions.lock().expect("sessions");
				let (header, events) = sessions
					.get(session_id)
					.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "session not found"))?;
				(header.clone(), Arc::clone(events))
			};
			let snapshot = events.lock().expect("events").clone();
			let seq = snapshot.len() as u64;
			Ok(OpenedSession {
				header,
				events: snapshot,
				writer: Box::new(MemoryWriter { events, seq }),
				corrupt: false,
			})
		}

		async fn delete(&self, session_id: &str) -> Result<()> {
			self
				.sessions
				.lock()
				.expect("sessions")
				.remove(session_id)
				.map(|_| ())
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "session not found"))
		}

		async fn fork(
			&self,
			source_session_id: &str,
			new_session_id: &str,
			at_seq: Option<u64>,
		) -> Result<SessionHeader> {
			let (header, events) = {
				let sessions = self.sessions.lock().expect("sessions");
				let (header, events) = sessions
					.get(source_session_id)
					.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "session not found"))?;
				(header.clone(), Arc::clone(events))
			};
			let prefix: Vec<JournalEvent> = events
				.lock()
				.expect("events")
				.iter()
				.filter(|event| at_seq.is_none_or(|seq| event.seq <= seq))
				.cloned()
				.collect();
			let last_seq = prefix.last().map_or(0, |event| event.seq);
			let header = SessionHeader::forked(
				new_session_id,
				header.workspace.clone(),
				source_session_id,
				last_seq,
			);
			self
				.sessions
				.lock()
				.expect("sessions")
				.insert(new_session_id.to_string(), (header.clone(), Arc::new(Mutex::new(prefix))));
			Ok(header)
		}
	}

	struct ScriptedModel {
		responses: Mutex<std::collections::VecDeque<ModelResponse>>,
		requests: Arc<Mutex<Vec<ModelRequest>>>,
	}

	#[async_trait::async_trait]
	impl ModelGateway for ScriptedModel {
		async fn stream(
			&self,
			request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			self.requests.lock().expect("requests").push(request);
			Ok(self
				.responses
				.lock()
				.expect("responses")
				.pop_front()
				.unwrap_or(ModelResponse {
					text: String::new(),
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					finish_reason: None,
				}))
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}

	#[derive(Default)]
	struct MemoryWorkspace {
		files: Mutex<HashMap<String, String>>,
		external: Vec<(String, String)>,
		write_failures: Arc<Mutex<std::collections::HashSet<String>>>,
	}

	#[async_trait::async_trait]
	impl Workspace for MemoryWorkspace {
		async fn read_text(
			&self,
			path: &str,
			offset: Option<usize>,
			limit: Option<usize>,
		) -> Result<String> {
			let text = self
				.files
				.lock()
				.expect("files")
				.get(path)
				.cloned()
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
			if offset.is_none() && limit.is_none() {
				return Ok(text);
			}
			Ok(text
				.lines()
				.skip(offset.unwrap_or(0))
				.take(limit.unwrap_or(usize::MAX))
				.collect::<Vec<_>>()
				.join("\n"))
		}

		async fn write_text(&self, path: &str, content: &str) -> Result<()> {
			if self.write_failures.lock().expect("failures").contains(path) {
				return Err(ApiError::internal("injected write failure"));
			}
			self
				.files
				.lock()
				.expect("files")
				.insert(path.to_string(), content.to_string());
			Ok(())
		}

		async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()> {
			let mut text = {
				self
					.files
					.lock()
					.expect("files")
					.get(path)
					.cloned()
					.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?
			};
			if text.matches(old).count() != 1 {
				return Err(ApiError::invalid_request("expected exactly one match"));
			}
			text = text.replacen(old, new, 1);
			self
				.files
				.lock()
				.expect("files")
				.insert(path.to_string(), text);
			Ok(())
		}

		async fn external_context_files(&self) -> Vec<(String, String)> {
			self.external.clone()
		}
	}

	struct MemoryShell;

	#[async_trait::async_trait]
	impl Shell for MemoryShell {
		async fn exec(
			&self,
			_command: &str,
			_timeout: Option<std::time::Duration>,
			_cancel: CancelSignal,
		) -> Result<ShellOutput> {
			Ok(ShellOutput {
				stdout: String::new(),
				stderr: String::new(),
				exit_code: Some(0),
				truncated: false,
				timed_out: false,
			})
		}
	}

	/// Shell double that reports two progress chunks through the
	/// streaming port and returns the same text as final output.
	struct ProgressShell;

	#[async_trait::async_trait]
	impl Shell for ProgressShell {
		async fn exec(
			&self,
			_command: &str,
			_timeout: Option<std::time::Duration>,
			_cancel: CancelSignal,
		) -> Result<ShellOutput> {
			Ok(ShellOutput {
				stdout: "hello".to_string(),
				stderr: String::new(),
				exit_code: Some(0),
				truncated: false,
				timed_out: false,
			})
		}

		async fn exec_with_progress(
			&self,
			_command: &str,
			_timeout: Option<std::time::Duration>,
			_cancel: CancelSignal,
			on_progress: Option<ShellProgressCallback>,
		) -> Result<ShellOutput> {
			if let Some(on_progress) = on_progress {
				on_progress("hel".to_string());
				on_progress("lo".to_string());
			}
			Ok(ShellOutput {
				stdout: "hello".to_string(),
				stderr: String::new(),
				exit_code: Some(0),
				truncated: false,
				timed_out: false,
			})
		}
	}

	/// In-memory [`FileSearch`] double for execute tests: a deliberately tiny
	/// glob/substring matcher over a fixed file map (the real walker, regex
	/// and tree-sitter semantics live in the android adapter).
	#[derive(Default)]
	struct MemoryFileSearch {
		files: Mutex<HashMap<String, String>>,
	}

	fn memory_glob_match(pattern: &str, path: &str) -> bool {
		// Tiny recursive matcher supporting `**`, `*` and `?` for tests.
		if pattern.is_empty() {
			return path.is_empty();
		}
		if let Some(rest) = pattern.strip_prefix("**/") {
			return memory_glob_match(rest, path)
				|| path
					.split_once('/')
					.is_some_and(|(_, tail)| memory_glob_match(pattern, tail));
		}
		if pattern == "**" {
			return true;
		}
		if let Some(rest) = pattern.strip_prefix('*') {
			if rest.is_empty() {
				return !path.contains('/');
			}
			return (0..=path.len()).any(|end| {
				path.is_char_boundary(end)
					&& !path[..end].contains('/')
					&& memory_glob_match(rest, &path[end..])
			});
		}
		let mut chars = pattern.chars();
		match chars.next() {
			Some('?') => {
				!path.is_empty()
					&& path.chars().next().is_some_and(|c| c != '/')
					&& path
						.char_indices()
						.nth(1)
						.is_some_and(|(i, _)| memory_glob_match(chars.as_str(), &path[i..]))
			},
			Some(expected) => {
				path.starts_with(expected)
					&& memory_glob_match(chars.as_str(), &path[expected.len_utf8()..])
			},
			None => path.is_empty(),
		}
	}

	#[async_trait::async_trait]
	impl FileSearch for MemoryFileSearch {
		async fn list_files(
			&self,
			pattern: Option<&str>,
			sub_path: Option<&str>,
			_hidden: bool,
			_gitignore: bool,
			limit: usize,
			_cancel: CancelSignal,
		) -> Result<Vec<String>> {
			let prefix = sub_path.filter(|path| !path.is_empty());
			let mut paths: Vec<String> = self
				.files
				.lock()
				.expect("files")
				.keys()
				.filter(|path| prefix.is_none_or(|base| path.starts_with(base)))
				.cloned()
				.collect();
			paths.sort();
			if let Some(pattern) = pattern {
				paths.retain(|path| {
					let relative = prefix
						.and_then(|base| {
							path
								.strip_prefix(base)
								.and_then(|rest| rest.strip_prefix('/'))
						})
						.unwrap_or(path.as_str());
					memory_glob_match(pattern, relative)
				});
			}
			paths.truncate(limit);
			Ok(paths)
		}

		async fn grep_text(&self, request: &GrepRequest, _cancel: CancelSignal) -> Result<String> {
			let files = self.files.lock().expect("files");
			let mut paths: Vec<&String> = files.keys().collect();
			paths.sort();
			let mut output = String::new();
			let mut emitted = 0usize;
			for path in paths {
				if emitted >= request.limit {
					break;
				}
				if request
					.sub_path
					.as_deref()
					.is_some_and(|base| !path.starts_with(base))
				{
					continue;
				}
				let text = &files[path];
				let lines: Vec<&str> = text.lines().collect();
				for (index, line) in lines.iter().enumerate() {
					let matched = if request.case_sensitive {
						line.contains(request.pattern.as_str())
					} else {
						line
							.to_lowercase()
							.contains(&request.pattern.to_lowercase())
					};
					if !matched {
						continue;
					}
					let start = index.saturating_sub(request.context);
					let end = (index + request.context + 1).min(lines.len());
					for ctx_index in start..end {
						let marker = if ctx_index == index { ':' } else { '-' };
						output.push_str(&format!(
							"{path}:{}{marker} {}\n",
							ctx_index + 1,
							lines[ctx_index].trim()
						));
						emitted += 1;
						if emitted >= request.limit {
							break;
						}
					}
					if emitted >= request.limit {
						break;
					}
				}
			}
			if output.is_empty() {
				Ok("No matches found".to_string())
			} else {
				Ok(output.trim_end_matches('\n').to_string())
			}
		}

		async fn ast_grep_text(
			&self,
			pat: &str,
			sub_path: Option<&str>,
			skip: usize,
			_cancel: CancelSignal,
		) -> Result<String> {
			let files = self.files.lock().expect("files");
			let mut paths: Vec<&String> = files.keys().collect();
			paths.sort();
			let mut hits: Vec<String> = Vec::new();
			for path in paths {
				if sub_path.is_some_and(|base| !path.starts_with(base)) {
					continue;
				}
				for (index, line) in files[path].lines().enumerate() {
					if line.contains(pat) {
						hits.push(format!("{path}:\n*{}|{}", index + 1, line.trim()));
					}
				}
			}
			let visible: Vec<String> = hits.into_iter().skip(skip).take(50).collect();
			if visible.is_empty() {
				Ok("No matches found".to_string())
			} else {
				Ok(visible.join("\n"))
			}
		}

		// Test double only: literal pat->out replacement stands in for the
		// host's tree-sitter rewrite (real semantics live in the android
		// adapter over pi_ast::ops::rewrite_source).
		async fn ast_edit_preview(
			&self,
			ops: &[(String, String)],
			paths: &[String],
			_cancel: CancelSignal,
		) -> Result<crate::ports::AstEditPreview> {
			let files = self.files.lock().expect("files");
			let mut preview = crate::ports::AstEditPreview { files_searched: 0, ..Default::default() };
			for path in files.keys().cloned().collect::<Vec<_>>() {
				if !paths.iter().any(|p| path == *p || path.starts_with(&format!("{p}/"))) {
					continue;
				}
				preview.files_searched += 1;
				let before = files[&path].clone();
				let mut after = before.clone();
				let mut replacements = 0u32;
				for (pat, out) in ops {
					let count = after.matches(pat.as_str()).count() as u32;
					replacements += count;
					after = after.replace(pat.as_str(), out);
				}
				if after != before {
					preview.files.push(crate::ports::AstEditFilePreview {
						path: path.clone(),
						before_hash: stable_text_hash(&before),
						before,
						after,
						replacements,
					});
				}
			}
			preview.files.sort_by(|a, b| a.path.cmp(&b.path));
			Ok(preview)
		}
	}

	struct AllowPolicy;

	impl Policy for AllowPolicy {
		fn evaluate(&self, _tool: &str, _args: &serde_json::Value) -> crate::policy::PolicyAction {
			crate::policy::PolicyAction::Allow
		}
	}

	struct AllowApproval;

	#[async_trait::async_trait]
	impl ApprovalPort for AllowApproval {
		async fn request(&self, _prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
			ApprovalDecision::Allow
		}

		fn respond(&self, _request_id: &str, _allow: bool) -> Result<()> {
			Ok(())
		}

		fn set_foreground(&self, _active: bool) {}
	}

	struct RecordingSink {
		events: Arc<Mutex<Vec<AgentEvent>>>,
	}

	impl EventSink for RecordingSink {
		fn emit(&self, event: AgentEvent) {
			self.events.lock().expect("events").push(event);
		}
	}

	struct RecordingShell {
		commands: Arc<Mutex<Vec<(String, Option<Duration>)>>>,
	}

	#[async_trait::async_trait]
	impl Shell for RecordingShell {
		async fn exec(
			&self,
			command: &str,
			timeout: Option<Duration>,
			_cancel: CancelSignal,
		) -> Result<ShellOutput> {
			self
				.commands
				.lock()
				.expect("commands")
				.push((command.to_string(), timeout));
			Ok(ShellOutput {
				stdout: "ok".to_string(),
				stderr: String::new(),
				exit_code: Some(0),
				truncated: false,
				timed_out: false,
			})
		}
	}

	/// Shell double returning one canned outcome (bash/eval notice tests).
	struct CannedShell {
		stdout: &'static str,
		exit_code: Option<i32>,
		timed_out: bool,
	}

	#[async_trait::async_trait]
	impl Shell for CannedShell {
		async fn exec(&self, _command: &str, _timeout: Option<Duration>, _cancel: CancelSignal) -> Result<ShellOutput> {
			Ok(ShellOutput {
				stdout: self.stdout.to_string(),
				stderr: String::new(),
				exit_code: self.exit_code,
				truncated: false,
				timed_out: self.timed_out,
			})
		}
	}

	struct RecordingWebSearch {
		limits: Arc<Mutex<Vec<usize>>>,
	}

	#[async_trait::async_trait]
	impl WebSearchPort for RecordingWebSearch {
		async fn search(&self, request: &WebSearchRequest, _cancel: CancelSignal) -> Result<String> {
			self.limits.lock().expect("limits").push(request.limit);
			Ok("results".to_string())
		}
	}

	fn batch_a_actor(
		workspace: Arc<MemoryWorkspace>,
		shell: Arc<dyn Shell>,
		file_search: Arc<MemoryFileSearch>,
	) -> SessionActor {
		SessionActor::new(
			"s-batch-a".to_string(),
			Box::new(MemoryWriter { events: Arc::new(Mutex::new(Vec::new())), seq: 0 }),
			Vec::new(),
			Vec::new(),
			HashMap::new(),
			None,
			Vec::new(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(std::collections::VecDeque::new()),
				requests: Arc::new(Mutex::new(Vec::new())),
			}),
			workspace,
			"test".to_string(),
			shell,
			file_search,
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
			Arc::new(std::sync::RwLock::new(HashMap::new())),
			Arc::new(AtomicBool::new(false)),
			Arc::new(Mutex::new(None)),
		)
	}

	#[tokio::test]
	async fn ast_edit_queue_newest_first_reject_empty_and_retain_failed() {
		let initial: HashMap<String, String> =
			[("a.txt".to_string(), "foo".to_string()), ("b.txt".to_string(), "baz".to_string())]
		.into_iter()
		.collect();
		let workspace = Arc::new(MemoryWorkspace {
			files: Mutex::new(initial.clone()),
			external: Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		});
		let file_search = Arc::new(MemoryFileSearch { files: Mutex::new(initial) });
		let mut actor = batch_a_actor(workspace.clone(), Arc::new(MemoryShell), file_search.clone());
		let (_tx, cancel) = watch::channel(false);
		let stage = |pat: &str, out: &str, path: &str| json!({"ops": [{"pat": pat, "out": out}], "paths": [path]});
		actor
			.execute_tool_inner("ast_edit", &stage("foo", "bar", "a.txt"), &cancel, "")
			.await
			.expect("stage a");
		actor
			.execute_tool_inner("ast_edit", &stage("baz", "qux", "b.txt"), &cancel, "")
			.await
			.expect("stage b");
		assert_eq!(actor.ast_pending.len(), 2);
		// Resolve applies the newest (b) first, not the oldest staged (a).
		let resolved = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://resolve", "content": "why"}),
				&cancel,
				"",
			)
			.await
			.expect("resolve");
		assert!(resolved.ok, "resolve ok: {resolved:?}");
		assert_eq!(workspace.files.lock().expect("files")["b.txt"], "qux");
		assert_eq!(
			workspace.files.lock().expect("files")["a.txt"],
			"foo",
			"older preview still staged"
		);
		assert_eq!(actor.ast_pending.len(), 1);
		let rejected = actor
			.execute_tool_inner("write", &json!({"path": "xd://reject", "content": "no"}), &cancel, "")
			.await
			.expect("reject");
		assert!(rejected.ok);
		assert_eq!(actor.ast_pending.len(), 0);
		// Reject with an empty queue succeeds (legacy pending.rs).
		let rejected_empty = actor
			.execute_tool_inner("write", &json!({"path": "xd://reject", "content": ""}), &cancel, "")
			.await
			.expect("reject empty");
		assert!(rejected_empty.ok, "reject-empty succeeds: {rejected_empty:?}");
		assert!(rejected_empty.content.expect("content").contains("Nothing to reject"));
		// A failed file stays pending (only the failed remainder).
		{
			let mut ws_files = workspace.files.lock().expect("files");
			ws_files.insert("a.txt".to_string(), "foo".to_string());
			ws_files.insert("b.txt".to_string(), "foo".to_string());
		}
		{
			let mut fs_files = file_search.files.lock().expect("files");
			fs_files.insert("a.txt".to_string(), "foo".to_string());
			fs_files.insert("b.txt".to_string(), "foo".to_string());
		}
		workspace.write_failures.lock().expect("failures").insert("b.txt".to_string());
		actor
			.execute_tool_inner(
				"ast_edit",
				&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt", "b.txt"]}),
				&cancel,
				"",
			)
			.await
			.expect("stage both");
		let partial = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://resolve", "content": "why"}),
				&cancel,
				"",
			)
			.await
			.expect("partial resolve");
		assert!(!partial.ok, "partial apply fails: {partial:?}");
		assert_eq!(workspace.files.lock().expect("files")["a.txt"], "bar");
		assert_eq!(workspace.files.lock().expect("files")["b.txt"], "foo");
		assert_eq!(actor.ast_pending.len(), 1, "failed preview retained");
		assert_eq!(actor.ast_pending[0].files.len(), 1, "only failed file retained");
		assert_eq!(actor.ast_pending[0].files[0].path, "b.txt");
		workspace.write_failures.lock().expect("failures").clear();
		let retried = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://resolve", "content": "again"}),
				&cancel,
				"",
			)
			.await
			.expect("retry resolve");
		assert!(retried.ok, "retry ok: {retried:?}");
		assert_eq!(workspace.files.lock().expect("files")["b.txt"], "bar");
		assert!(actor.ast_pending.is_empty());
	}

	#[tokio::test]
	async fn bash_cwd_wraps_subshell_and_pty_async_rejected() {
		assert_eq!(
			bash_command_with_cwd("pwd", "sub", Some(std::path::Path::new("/ws"))),
			"(cd -- '/ws/sub' && pwd\n)"
		);
		assert_eq!(
			bash_command_with_cwd("pwd", "/abs/dir", Some(std::path::Path::new("/ws"))),
			"(cd -- '/abs/dir' && pwd\n)"
		);
		let commands = Arc::new(Mutex::new(Vec::new()));
		let shell: Arc<dyn Shell> = Arc::new(RecordingShell { commands: Arc::clone(&commands) });
		let mut actor = batch_a_actor(
			Arc::new(MemoryWorkspace::default()),
			shell,
			Arc::new(MemoryFileSearch::default()),
		);
		let (_tx, cancel) = watch::channel(false);
		actor
			.execute_tool_inner("bash", &json!({"command": "pwd", "cwd": "sub"}), &cancel, "")
			.await
			.expect("bash cwd");
		actor
			.execute_tool_inner("bash", &json!({"command": "pwd", "cwd": "/abs/dir"}), &cancel, "")
			.await
			.expect("bash abs cwd");
		let recorded = commands.lock().expect("commands").clone();
		assert_eq!(recorded[0].0, "(cd -- 'sub' && pwd\n)", "relative cwd (no workspace root) unchanged");
		assert_eq!(recorded[1].0, "(cd -- '/abs/dir' && pwd\n)");
		for key in ["pty", "async"] {
			let err = actor
				.execute_tool_inner("bash", &json!({"command": "pwd", key: true}), &cancel, "")
				.await
				.expect_err("pty/async true rejected");
			assert!(err.message.contains(key), "{key} named: {err:?}");
		}
	}

	#[test]
	fn eval_timeout_zero_disables_deadline() {
		assert_eq!(eval_timeout_duration(&json!({"timeout": 0})).expect("zero"), Duration::ZERO);
		assert_eq!(eval_timeout_duration(&json!({"timeout": 3})).expect("3s"), Duration::from_secs(3));
		assert_eq!(eval_timeout_duration(&json!({})).expect("default"), Duration::from_secs(30));
		assert_eq!(
			eval_timeout_duration(&json!({"timeout": 99999})).expect("clamped"),
			Duration::from_secs(3600)
		);
	}

	#[tokio::test]
	async fn web_search_aliases_map_to_limit() {
		let limits = Arc::new(Mutex::new(Vec::new()));
		let mut actor = batch_a_actor(
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
		);
		actor.web_search = Arc::new(RecordingWebSearch { limits: Arc::clone(&limits) });
		let (_tx, cancel) = watch::channel(false);
		actor
			.execute_tool_inner(
				"web_search",
				&json!({"query": "rust", "num_search_results": 3, "max_tokens": 100, "temperature": 0.5}),
				&cancel,
				"",
			)
			.await
			.expect("alias search");
		actor
			.execute_tool_inner(
				"web_search",
				&json!({"query": "rust", "limit": 5, "num_search_results": 3}),
				&cancel,
				"",
			)
			.await
			.expect("limit wins");
		assert_eq!(*limits.lock().expect("limits"), vec![3, 5]);
	}

	#[test]
	fn todo_view_empty_items_and_session_storage_label() {
		let mut actor = batch_a_actor(
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
		);
		let result = actor.execute_todo(&json!({"op": "view", "items": []}));
		assert!(result.ok, "view with stray items succeeds: {result:?}");
		let details = result.details.expect("details");
		assert_eq!(details["storage"], json!("session"));
		assert_eq!(details["op"], json!("view"));
		actor.execute_todo(&json!({"op": "init", "list": [{"phase": "P", "items": ["task one"]}]}));
		let viewed = actor.execute_todo(&json!({"op": "view", "items": []}));
		assert!(viewed.ok);
		assert_eq!(viewed.details.expect("details")["storage"], json!("session"));
	}

	#[test]
	fn validate_allows_whitespace_only_edit_old_and_grep_pattern() {
		let config = EngineConfig::default();
		assert!(
			validate_tool_arguments("edit", &json!({"path": "a.txt", "old": " ", "new": "x"}), &config)
				.is_ok(),
			"whitespace-only old allowed"
		);
		assert!(
			validate_tool_arguments("edit", &json!({"path": "a.txt", "old": "", "new": "x"}), &config)
				.is_err(),
			"truly empty old rejected"
		);
		assert!(
			validate_tool_arguments("grep", &json!({"pattern": " "}), &config).is_ok(),
			"whitespace-only pattern allowed"
		);
		assert!(
			validate_tool_arguments("grep", &json!({"pattern": ""}), &config).is_err(),
			"truly empty pattern rejected"
		);
	}

	#[test]
	fn ask_parse_allows_uncapped_counts_and_duplicate_ids() {
		let question = |options: usize| {
			json!({
				"id": "dup",
				"question": "which?",
				"options": (0..options).map(|index| json!({"label": format!("opt{index}")})).collect::<Vec<_>>()
			})
		};
		let args = json!({"questions": (0..9).map(|_| question(9)).collect::<Vec<_>>()});
		let parsed = parse_ask_questions(&args).expect("9 questions x 9 options, duplicate ids");
		assert_eq!(parsed.len(), 9);
		assert_eq!(parsed[0].options.len(), 9);
		assert!(parsed.iter().all(|entry| entry.id == "dup"), "duplicate ids kept: {parsed:?}");
		assert!(parse_ask_questions(&json!({"questions": []})).is_err(), "zero questions rejected");
		let no_options = json!({"questions": [{"id": "a", "question": "q?", "options": []}]});
		assert!(parse_ask_questions(&no_options).is_err(), "zero options rejected");
	}

	#[test]
	fn todo_init_allows_empty_phase_name_but_not_empty_items() {
		let config = EngineConfig::default();
		assert!(
			validate_tool_arguments(
				"todo",
				&json!({"op": "init", "list": [{"phase": "", "items": ["task one"]}]}),
				&config
			)
			.is_ok(),
			"empty phase name allowed"
		);
		assert!(
			validate_tool_arguments(
				"todo",
				&json!({"op": "init", "list": [{"phase": "", "items": []}]}),
				&config
			)
			.is_err(),
			"empty items still rejected"
		);
		let mut actor = batch_a_actor(
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
		);
		let result = actor.execute_todo(&json!({"op": "init", "list": [{"phase": "", "items": ["task one"]}]}));
		assert!(result.ok, "init with empty phase executes: {result:?}");
		let details = result.details.expect("details");
		assert_eq!(details["phases"][0]["name"], json!(""), "empty phase name kept: {details}");
	}

	#[tokio::test]
	async fn bash_and_eval_notices_follow_omp_text() {
		let (_tx, cancel) = watch::channel(false);
		let actor_with = |shell: CannedShell| {
			batch_a_actor(
				Arc::new(MemoryWorkspace::default()),
				Arc::new(shell),
				Arc::new(MemoryFileSearch::default()),
			)
		};
		// Bash nonzero exit with output: blank line + OMP notice.
		let mut actor = actor_with(CannedShell { stdout: "oops", exit_code: Some(3), timed_out: false });
		let execution = actor
			.execute_tool_inner("bash", &json!({"command": "false"}), &cancel, "")
			.await
			.expect("bash nonzero");
		assert!(!execution.ok, "nonzero bash fails: {execution:?}");
		assert_eq!(execution.content.expect("content"), "oops\n\nCommand exited with code 3");
		// Bash nonzero exit without output keeps the "(no output)" body.
		let mut actor = actor_with(CannedShell { stdout: "", exit_code: Some(3), timed_out: false });
		let execution = actor
			.execute_tool_inner("bash", &json!({"command": "false"}), &cancel, "")
			.await
			.expect("bash nonzero empty");
		assert_eq!(execution.content.expect("content"), "(no output)\n\nCommand exited with code 3");
		// Bash timeout: bracketed seconds line from the requested timeout.
		let mut actor = actor_with(CannedShell { stdout: "partial", exit_code: None, timed_out: true });
		let execution = actor
			.execute_tool_inner("bash", &json!({"command": "sleep 99", "timeout": 5}), &cancel, "")
			.await
			.expect("bash timeout");
		assert!(!execution.ok, "timed-out bash fails: {execution:?}");
		assert_eq!(execution.content.expect("content"), "partial\n\n[Command timed out after 5 seconds]");
		// Eval nonzero exit without output: the notice stands alone.
		let mut actor = actor_with(CannedShell { stdout: "", exit_code: Some(2), timed_out: false });
		let execution = actor
			.execute_tool_inner("eval", &json!({"language": "py", "code": "raise SystemExit(2)"}), &cancel, "")
			.await
			.expect("eval nonzero");
		assert!(!execution.ok, "nonzero eval fails: {execution:?}");
		assert_eq!(execution.content.expect("content"), "Command exited with code 2");
		// Eval timeout: bracketed line with the eval timeout (default-parsed 7s).
		let mut actor = actor_with(CannedShell { stdout: "partial", exit_code: None, timed_out: true });
		let execution = actor
			.execute_tool_inner(
				"eval",
				&json!({"language": "py", "code": "import time; time.sleep(99)", "timeout": 7}),
				&cancel,
				"",
			)
			.await
			.expect("eval timeout");
		assert_eq!(execution.content.expect("content"), "partial\n\n[Command timed out after 7 seconds]");
	}

	#[tokio::test]
	async fn ast_edit_resolve_rechecks_hash_per_file_and_applies_the_rest() {
		let initial: HashMap<String, String> = [
			("a.txt".to_string(), "foo".to_string()),
			("b.txt".to_string(), "foo".to_string()),
		]
		.into_iter()
		.collect();
		let workspace = Arc::new(MemoryWorkspace {
			files: Mutex::new(initial.clone()),
			external: Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		});
		let file_search = Arc::new(MemoryFileSearch { files: Mutex::new(initial) });
		let mut actor = batch_a_actor(workspace.clone(), Arc::new(MemoryShell), file_search);
		let (_tx, cancel) = watch::channel(false);
		actor
			.execute_tool_inner(
				"ast_edit",
				&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt", "b.txt"]}),
				&cancel,
				"",
			)
			.await
			.expect("stage both");
		// b.txt changes between preview and resolve (TOCTOU): only b is
		// retained as failed; a still applies.
		workspace.files.lock().expect("files").insert("b.txt".to_string(), "changed".to_string());
		let resolved = actor
			.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "why"}), &cancel, "")
			.await
			.expect("resolve");
		assert!(!resolved.ok, "stale file makes apply partial: {resolved:?}");
		assert_eq!(workspace.files.lock().expect("files")["a.txt"], "bar", "fresh file applied");
		assert_eq!(workspace.files.lock().expect("files")["b.txt"], "changed", "stale file untouched");
		assert_eq!(actor.ast_pending.len(), 1, "preview retained");
		assert_eq!(actor.ast_pending[0].files.len(), 1, "only the stale file retained");
		assert_eq!(actor.ast_pending[0].files[0].path, "b.txt");
		let content = resolved.content.expect("content");
		assert!(content.contains("changed since preview"), "stale reason named: {content}");
	}

	async fn wait_for_completed(events: &Arc<Mutex<Vec<AgentEvent>>>, count: usize) {
		for _ in 0..200 {
			let completed = events
				.lock()
				.expect("events")
				.iter()
				.filter(|event| match event {
					AgentEvent::TurnFinished { status, .. } => *status == TurnStatus::Completed,
					_ => false,
				})
				.count();
			if completed >= count {
				return;
			}
			tokio::time::sleep(std::time::Duration::from_millis(5)).await;
		}
		panic!("timed out waiting for {count} completed turns");
	}

	async fn wait_for_terminal(events: &Arc<Mutex<Vec<AgentEvent>>>, count: usize) {
		for _ in 0..200 {
			let terminal = events
				.lock()
				.expect("events")
				.iter()
				.filter(|event| matches!(event, AgentEvent::TurnFinished { .. }))
				.count();
			if terminal >= count {
				return;
			}
			tokio::time::sleep(std::time::Duration::from_millis(5)).await;
		}
		panic!("timed out waiting for {count} terminal turns");
	}

	#[tokio::test]
	async fn empty_stop_retries_then_terminal_failure_and_next_prompt_is_not_blocked() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let empty = || ModelResponse {
			text: String::new(),
			tool_calls: Vec::new(),
			reasoning: String::new(),
			usage: None,
			finish_reason: None,
		};
		let mut responses = std::collections::VecDeque::new();
		// Turn 1: two empty stops are retried, the third response answers.
		responses.push_back(empty());
		responses.push_back(empty());
		responses.push_back(ModelResponse {
			text: "ok".to_string(),
			tool_calls: Vec::new(),
			reasoning: String::new(),
			usage: None,
			finish_reason: None,
		});
		// Turn 2: three empty stops hit the cap; the turn fails
		// terminally (reason `empty_stop`), not a silent completion.
		responses.push_back(empty());
		responses.push_back(empty());
		responses.push_back(empty());
		let store = Arc::new(MemorySessionLog::default());
		let host = AppHost::new(
			store.clone(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		let first_prompt = host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
			)
			.await
			.expect("first prompt");
		assert_eq!(first_prompt["seq"], json!(1));
		wait_for_completed(&sink_events, 1).await;
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p2", "text": "again", "model": "m"}),
			)
			.await
			.expect("second prompt");
		wait_for_terminal(&sink_events, 2).await;
		let recorded = requests.lock().expect("requests");
		assert_eq!(recorded.len(), 6);
		let second_messages = &recorded[3].messages;
		assert!(
			second_messages
				.iter()
				.any(|message| message.role == MessageRole::User
					&& message.text.starts_with("Date (UTC): ")
					&& message.text.ends_with("hello")),
			"first user copy carries unconditional date/cwd prefix: {second_messages:?}"
		);
		assert!(
			second_messages
				.iter()
				.any(|message| message.role == MessageRole::User && message.text == "again")
		);
		assert!(
			second_messages
				.iter()
				.all(|message| !(message.role == MessageRole::Assistant
					&& message.tool_calls.is_empty()
					&& message.text.trim().is_empty()))
		);
		let events = stored_events(&store, &session_id);
		let finished: Vec<&TurnFinishedData> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::TurnFinished { data, .. } => Some(data),
				_ => None,
			})
			.collect();
		assert_eq!(finished.len(), 2, "both turns finished: {events:?}");
		assert_eq!(finished[0].status, TurnStatus::Completed);
		assert_eq!(finished[1].status, TurnStatus::Failed);
		assert_eq!(finished[1].reason.as_deref(), Some("empty_stop"));
		assert!(
			finished[1]
				.error
				.as_ref()
				.is_some_and(|error| error.message.contains("empty")),
			"empty terminal carries error text: {:?}",
			finished[1].error
		);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn retryable_error_after_emitted_delta_is_not_retried() {
		struct EmitThenFail {
			calls: Arc<Mutex<usize>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for EmitThenFail {
			async fn stream(
				&self,
				_request: ModelRequest,
				_cancel: CancelSignal,
				on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				*self.calls.lock().expect("calls") += 1;
				on_delta(ModelDelta::Text("partial".to_string()));
				Err(ApiError::new(ErrorCode::RateLimited, "slow down"))
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let calls = Arc::new(Mutex::new(0usize));
		let store = Arc::new(MemorySessionLog::default());
		let host = AppHost::new(
			store.clone(),
			Arc::new(EmitThenFail { calls: Arc::clone(&calls) }),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
			)
			.await
			.expect("prompt");
		wait_for_terminal(&sink_events, 1).await;
		assert_eq!(*calls.lock().expect("calls"), 1, "emitted delta vetoes replay");
		let events = stored_events(&store, &session_id);
		let finished = events.iter().find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		});
		let finished = finished.expect("turn finished");
		assert_eq!(finished.status, TurnStatus::Failed);
		assert_eq!(finished.error.as_ref().expect("error").code, ErrorCode::RateLimited);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn conflict_error_is_retried() {
		struct ConflictThenOk {
			calls: Arc<Mutex<usize>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for ConflictThenOk {
			async fn stream(
				&self,
				_request: ModelRequest,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let mut calls = self.calls.lock().expect("calls");
				*calls += 1;
				if *calls == 1 {
					return Err(ApiError::conflict("409 from provider"));
				}
				Ok(ModelResponse {
					text: "ok".to_string(),
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					finish_reason: Some("stop".to_string()),
				})
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let calls = Arc::new(Mutex::new(0usize));
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ConflictThenOk { calls: Arc::clone(&calls) }),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
			)
			.await
			.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		assert_eq!(*calls.lock().expect("calls"), 2, "409 retried once then succeeds");
		host.shutdown().await;
	}

	#[tokio::test]
	async fn reasoning_only_stops_are_empty_and_terminal_usage_is_journaled() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let usage =
			|| ModelUsage { input_tokens: Some(10), output_tokens: Some(2), ..ModelUsage::default() };
		let mut responses = std::collections::VecDeque::new();
		for reasoning in ["t1", "t2", "t3"] {
			responses.push_back(ModelResponse {
				text: String::new(),
				tool_calls: Vec::new(),
				reasoning: reasoning.to_string(),
				usage: Some(usage()),
				finish_reason: Some("stop".to_string()),
			});
		}
		let store = Arc::new(MemorySessionLog::default());
		let host = AppHost::new(
			store.clone(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
			)
			.await
			.expect("prompt");
		wait_for_terminal(&sink_events, 1).await;
		assert_eq!(requests.lock().expect("requests").len(), 3, "reasoning-only retried to cap");
		let events = stored_events(&store, &session_id);
		let assistants: Vec<&AssistantMessageData> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::AssistantMessage { data, .. } => Some(data),
				_ => None,
			})
			.collect();
		assert_eq!(assistants.len(), 1, "terminal usage row journaled: {events:?}");
		let usage = assistants[0].usage.as_ref().expect("usage");
		assert_eq!(usage.input_tokens, Some(30), "empty attempts' billed input folded in");
		assert_eq!(usage.output_tokens, Some(6));
		assert_eq!(assistants[0].reasoning, "t3", "last reasoning preserved");
		let finished = events.iter().find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		});
		let finished = finished.expect("turn finished");
		assert_eq!(finished.status, TurnStatus::Failed);
		assert_eq!(finished.reason.as_deref(), Some("empty_stop"));
		host.shutdown().await;
	}

	#[tokio::test]
	async fn steer_skips_remaining_tools_in_batch() {
		struct AskFirstThinkPolicy;
		impl Policy for AskFirstThinkPolicy {
			fn evaluate(&self, tool: &str, args: &Value) -> PolicyAction {
				if tool == "think" && args.get("thoughts").and_then(Value::as_str) == Some("first") {
					PolicyAction::Ask
				} else {
					PolicyAction::Allow
				}
			}
		}
		struct GatedApproval {
			entered: Arc<AtomicBool>,
			release: Arc<tokio::sync::Notify>,
		}
		#[async_trait::async_trait]
		impl ApprovalPort for GatedApproval {
			async fn request(
				&self,
				_prompt: ApprovalPrompt,
				_cancel: CancelSignal,
			) -> ApprovalDecision {
				self.entered.store(true, Ordering::SeqCst);
				self.release.notified().await;
				ApprovalDecision::Allow
			}

			fn respond(&self, _request_id: &str, _allow: bool) -> Result<()> {
				Ok(())
			}

			fn set_foreground(&self, _active: bool) {}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text: String::new(),
			tool_calls: vec![
				ToolCall {
					id: "c1".to_string(),
					name: "think".to_string(),
					arguments: json!({"thoughts": "first"}),
				},
				ToolCall {
					id: "c2".to_string(),
					name: "think".to_string(),
					arguments: json!({"thoughts": "second"}),
				},
			],
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("stop".to_string()),
		});
		responses.push_back(ModelResponse {
			text: "after steer".to_string(),
			tool_calls: Vec::new(),
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("stop".to_string()),
		});
		let entered = Arc::new(AtomicBool::new(false));
		let release = Arc::new(tokio::sync::Notify::new());
		let store = Arc::new(MemorySessionLog::default());
		let host = AppHost::new(
			store.clone(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AskFirstThinkPolicy),
			Arc::new(GatedApproval { entered: Arc::clone(&entered), release: Arc::clone(&release) }),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
			)
			.await
			.expect("prompt");
		for _ in 0..200 {
			if entered.load(Ordering::SeqCst) {
				break;
			}
			tokio::time::sleep(std::time::Duration::from_millis(5)).await;
		}
		assert!(entered.load(Ordering::SeqCst), "approval for first tool reached");
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p2", "text": "steer now", "model": "m"}),
			)
			.await
			.expect("steer accepted");
		release.notify_one();
		wait_for_completed(&sink_events, 1).await;
		let events = stored_events(&store, &session_id);
		let results: Vec<&ToolResultData> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::ToolResult { data, .. } => Some(data),
				_ => None,
			})
			.collect();
		assert_eq!(results.len(), 2, "both calls journaled: {events:?}");
		assert!(results[0].ok, "first tool ran: {results:?}");
		assert!(!results[1].ok, "second tool skipped");
		assert!(
			results[1]
				.content
				.as_deref()
				.is_some_and(|text| text.contains("new user message")),
			"skip content notes the steer: {:?}",
			results[1].content
		);
		assert_eq!(requests.lock().expect("requests").len(), 2, "steer absorbed at loop top");
		host.shutdown().await;
	}

	#[tokio::test]
	async fn cancel_after_bash_completes_keeps_real_result() {
		struct GatedShell {
			entered: Arc<AtomicBool>,
			release: Arc<tokio::sync::Notify>,
		}
		#[async_trait::async_trait]
		impl Shell for GatedShell {
			async fn exec(
				&self,
				_command: &str,
				_timeout: Option<Duration>,
				_cancel: CancelSignal,
			) -> Result<ShellOutput> {
				self.entered.store(true, Ordering::SeqCst);
				self.release.notified().await;
				Ok(ShellOutput {
					stdout: "done-output".to_string(),
					stderr: String::new(),
					exit_code: Some(0),
					truncated: false,
					timed_out: false,
				})
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text: String::new(),
			tool_calls: vec![ToolCall {
				id: "c1".to_string(),
				name: "bash".to_string(),
				arguments: json!({"command": "echo hi"}),
			}],
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("stop".to_string()),
		});
		let entered = Arc::new(AtomicBool::new(false));
		let release = Arc::new(tokio::sync::Notify::new());
		let store = Arc::new(MemorySessionLog::default());
		let host = AppHost::new(
			store.clone(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(GatedShell { entered: Arc::clone(&entered), release: Arc::clone(&release) }),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
			)
			.await
			.expect("prompt");
		for _ in 0..200 {
			if entered.load(Ordering::SeqCst) {
				break;
			}
			tokio::time::sleep(std::time::Duration::from_millis(5)).await;
		}
		assert!(entered.load(Ordering::SeqCst), "bash reached the gated shell");
		host
			.execute("turn.cancel", json!({"session_id": session_id}))
			.await
			.expect("cancel");
		release.notify_one();
		wait_for_terminal(&sink_events, 1).await;
		let events = stored_events(&store, &session_id);
		let result = events.iter().find_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } => Some(data),
			_ => None,
		});
		let result = result.expect("tool result journaled");
		assert!(result.ok, "completed bash keeps its real result: {result:?}");
		assert!(
			result
				.content
				.as_deref()
				.is_some_and(|text| text.contains("done-output")),
			"real output journaled: {:?}",
			result.content
		);
		let finished = events.iter().find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		});
		assert_eq!(finished.expect("finished").status, TurnStatus::Cancelled);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn unavailable_ask_aborts_turn_and_skips_remaining_tools() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text: String::new(),
			tool_calls: vec![
				ToolCall {
					id: "c1".to_string(),
					name: "ask".to_string(),
					arguments: json!({"questions": [{"id": "q1", "question": "Pick?", "options": [{"label": "A"}, {"label": "B"}]}]}),
				},
				ToolCall {
					id: "c2".to_string(),
					name: "think".to_string(),
					arguments: json!({"thoughts": "later"}),
				},
			],
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("stop".to_string()),
		});
		let store = Arc::new(MemorySessionLog::default());
		let host = AppHost::new(
			store.clone(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
			)
			.await
			.expect("prompt");
		wait_for_terminal(&sink_events, 1).await;
		assert_eq!(requests.lock().expect("requests").len(), 1, "ask abort ends the turn");
		let events = stored_events(&store, &session_id);
		let results: Vec<&ToolResultData> = events
				.iter()
			.filter_map(|event| match &event.kind {
				EventKind::ToolResult { data, .. } => Some(data),
				_ => None,
			})
			.collect();
		assert_eq!(results.len(), 2, "both calls journaled: {events:?}");
		assert!(!results[0].ok, "ask cancelled");
		assert!(!results[1].ok, "remaining tool not executed after ask abort");
		assert_eq!(
			results[1].error.as_ref().expect("second error").code,
			ErrorCode::Cancelled,
			"second tool cancelled-filled: {results:?}"
		);
		let finished = events.iter().find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		});
		assert_eq!(finished.expect("finished").status, TurnStatus::Cancelled);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn prompt_during_turn_steers_into_same_turn() {
		struct GatedFirstModel {
			release: Arc<tokio::sync::Notify>,
			calls: Arc<Mutex<usize>>,
			requests: Arc<Mutex<Vec<ModelRequest>>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GatedFirstModel {
			async fn stream(
				&self,
				request: ModelRequest,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let call = {
					let mut calls = self.calls.lock().expect("calls");
					let call = *calls;
					*calls += 1;
					call
				};
				self.requests.lock().expect("requests").push(request);
				if call == 0 {
					self.release.notified().await;
				}
				Ok(ModelResponse {
					text: if call == 0 { "one".to_string() } else { "ok".to_string() },
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					finish_reason: Some("stop".to_string()),
				})
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let release = Arc::new(tokio::sync::Notify::new());
		let store = Arc::new(MemorySessionLog::default());
		let store_dyn: Arc<dyn SessionLog> = store.clone();
		let host = AppHost::new(
			store_dyn,
			Arc::new(GatedFirstModel {
				release: Arc::clone(&release),
				calls: Arc::new(Mutex::new(0)),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		let first = host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
			)
			.await
			.expect("first prompt");
		let running_turn_id =
			first["turn_id"].as_str().expect("first turn_id").to_string();
		// Deterministic gate: wait until model call 0 has been recorded
		// (it then blocks on the release notify, storing the permit).
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
		while requests.lock().expect("requests").is_empty() {
			assert!(std::time::Instant::now() < deadline, "first model call did not start");
			tokio::time::sleep(std::time::Duration::from_millis(10)).await;
		}
		// Second prompt while the first model call is gated: accepted
		// immediately as a steer into the running turn.
		let steer = host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
			)
			.await
			.expect("steer prompt accepted");
		assert_eq!(
			steer["turn_id"].as_str(),
			Some(running_turn_id.as_str()),
			"steer replies with the running turn id: {steer}"
		);
		// Duplicate of the queued steer resolves idempotently.
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("duplicate steer prompt accepted");
		assert_eq!(
			requests.lock().expect("requests").len(),
			1,
			"steer must not start a parallel model call"
		);
		release.notify_one();
		wait_for_completed(&sink_events, 1).await;
		let recorded = requests.lock().expect("requests");
		assert_eq!(recorded.len(), 2, "steer absorbed into exactly one extra model call");
		assert!(
			format!("{:?}", recorded[1].messages).contains("second"),
			"second model call sees steer text: {:?}",
			recorded[1].messages
		);
		assert!(
			format!("{:?}", recorded[1].messages).contains("one"),
			"second model call sees first answer: {:?}",
			recorded[1].messages
		);
		drop(recorded);
		// One turn total: both user messages journaled under the running
		// turn id, exactly one turn.finished. Duplicate after absorption
		// resolves to the same journaled steer (no re-journal).
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("post-absorption duplicate accepted");
		let events = stored_events(&store, &session_id);
		let user_turns: Vec<&str> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::UserMessage { turn_id, data } if data.text == "second" => {
					Some(turn_id.as_str())
				},
				_ => None,
			})
			.collect();
		assert_eq!(user_turns, vec![running_turn_id.as_str()], "steer journaled once, same turn");
		assert_eq!(
			events
				.iter()
				.filter(|event| matches!(event.kind, EventKind::TurnFinished { .. }))
				.count(),
			1,
			"steer must not finish/start a second turn"
		);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn cancel_during_steer_drops_queued_message_and_prompt_id_retryable() {
		struct GateFirstModel {
			release: Arc<tokio::sync::Notify>,
			calls: Arc<Mutex<usize>>,
			requests: Arc<Mutex<Vec<ModelRequest>>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GateFirstModel {
			async fn stream(
				&self,
				request: ModelRequest,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let call = {
					let mut calls = self.calls.lock().expect("calls");
					let call = *calls;
					*calls += 1;
					call
				};
				self.requests.lock().expect("requests").push(request);
				if call == 0 {
					self.release.notified().await;
				}
				Ok(ModelResponse {
					text: if call == 0 { "one".to_string() } else { "ok".to_string() },
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					finish_reason: Some("stop".to_string()),
				})
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let release = Arc::new(tokio::sync::Notify::new());
		let store = Arc::new(MemorySessionLog::default());
		let store_dyn: Arc<dyn SessionLog> = store.clone();
		let host = AppHost::new(
			store_dyn,
			Arc::new(GateFirstModel {
				release: Arc::clone(&release),
				calls: Arc::new(Mutex::new(0)),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id =
			created["session"]["header"]["session_id"].as_str().expect("session id").to_string();
		let first = host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
			)
			.await
			.expect("first prompt");
		let running_turn_id = first["turn_id"].as_str().expect("first turn_id").to_string();
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
		while requests.lock().expect("requests").is_empty() {
			assert!(std::time::Instant::now() < deadline, "first model call did not start");
			tokio::time::sleep(std::time::Duration::from_millis(10)).await;
		}
		// Steer queued, then the user aborts the running turn before the
		// gated model call returns: per OMP abort semantics
		// (clearQueue({forInterrupt})) the queued steer is dropped, not
		// executed as a follow-up, and its prompt_id becomes retryable.
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("steer prompt accepted");
		host.execute("turn.cancel", json!({"session_id": session_id}))
			.await
			.expect("cancel accepted");
		release.notify_one();
		wait_for_terminal(&sink_events, 1).await;
		{
			let recorded = requests.lock().expect("requests");
			assert_eq!(recorded.len(), 1, "cancelled turn only; queued steer dropped");
		}
		// prompt_id p2 is retryable after the abort-drop: resend runs a fresh turn.
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("resend after abort-drop accepted");
		wait_for_terminal(&sink_events, 2).await;
		let recorded = requests.lock().expect("requests");
		assert_eq!(recorded.len(), 2, "cancelled turn plus retried prompt call");
		assert!(
			format!("{:?}", recorded[1].messages).contains("second"),
			"retried call sees steer text: {:?}",
			recorded[1].messages
		);
		drop(recorded);
		let events = stored_events(&store, &session_id);
		let user_turns: Vec<&str> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::UserMessage { turn_id, data } if data.text == "second" => {
					Some(turn_id.as_str())
				},
				_ => None,
			})
			.collect();
		assert_eq!(user_turns.len(), 1, "steer journaled exactly once: {user_turns:?}");
		assert_ne!(
			user_turns[0],
			running_turn_id.as_str(),
			"retried prompt runs as its own turn"
		);
		let statuses: Vec<TurnStatus> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::TurnFinished { data, .. } => Some(data.status),
				_ => None,
			})
			.collect();
		assert_eq!(statuses, vec![TurnStatus::Cancelled, TurnStatus::Completed]);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn queue_list_and_drop_remove_queued_steer_and_keep_fifo() {
		struct GateFirstModel {
			release: Arc<tokio::sync::Notify>,
			calls: Arc<Mutex<usize>>,
			requests: Arc<Mutex<Vec<ModelRequest>>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GateFirstModel {
			async fn stream(
				&self,
				request: ModelRequest,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let call = {
					let mut calls = self.calls.lock().expect("calls");
					let call = *calls;
					*calls += 1;
					call
				};
				self.requests.lock().expect("requests").push(request);
				if call == 0 {
					self.release.notified().await;
				}
				Ok(ModelResponse {
					text: if call == 0 { "one".to_string() } else { "ok".to_string() },
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					finish_reason: Some("stop".to_string()),
				})
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let release = Arc::new(tokio::sync::Notify::new());
		let store = Arc::new(MemorySessionLog::default());
		let store_dyn: Arc<dyn SessionLog> = store.clone();
		let host = AppHost::new(
			store_dyn,
			Arc::new(GateFirstModel {
				release: Arc::clone(&release),
				calls: Arc::new(Mutex::new(0)),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id =
			created["session"]["header"]["session_id"].as_str().expect("session id").to_string();
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
		)
		.await
		.expect("first prompt");
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
		while requests.lock().expect("requests").is_empty() {
			assert!(std::time::Instant::now() < deadline, "first model call did not start");
			tokio::time::sleep(std::time::Duration::from_millis(10)).await;
		}
		for (prompt_id, text) in [("p2", "drop-me"), ("p3", "keep-me")] {
			host.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": prompt_id, "text": text, "model": "m"}),
			)
			.await
			.expect("steer prompt accepted");
		}
		let listed = host
			.execute("queue.list", json!({"session_id": session_id}))
			.await
			.expect("queue.list");
		let ids: Vec<&str> = listed["queue"]
			.as_array()
			.expect("queue array")
			.iter()
			.map(|entry| entry["prompt_id"].as_str().expect("prompt_id"))
			.collect();
		assert_eq!(ids, vec!["p2", "p3"], "queue.list is FIFO: {listed}");
		assert_eq!(listed["queue"][0]["text"], "drop-me");
		assert!(listed["queue"][0]["turn_id"].as_str().is_some_and(|id| !id.is_empty()));

		let dropped = host
			.execute("queue.drop", json!({"session_id": session_id, "prompt_id": "p2"}))
			.await
			.expect("queue.drop");
		assert_eq!(dropped["dropped"], true, "queued steer dropped: {dropped}");
		let dropped_again = host
			.execute("queue.drop", json!({"session_id": session_id, "prompt_id": "p2"}))
			.await
			.expect("queue.drop again");
		assert_eq!(dropped_again["dropped"], false, "second drop is a no-op: {dropped_again}");
		// prompt_id p2 is retryable after the drop (seq-None record gone):
		// it re-queues behind p3.
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "drop-me", "model": "m"}),
		)
		.await
		.expect("resend after drop accepted");
		let listed = host
			.execute("queue.list", json!({"session_id": session_id}))
			.await
			.expect("queue.list");
		let ids: Vec<&str> = listed["queue"]
			.as_array()
			.expect("queue array")
			.iter()
			.map(|entry| entry["prompt_id"].as_str().expect("prompt_id"))
			.collect();
		assert_eq!(ids, vec!["p3", "p2"], "retry queued behind survivors: {listed}");

		release.notify_one();
		wait_for_completed(&sink_events, 1).await;
		// Absorbed prompts are out of the queue: drop is a no-op now.
		let late = host
			.execute("queue.drop", json!({"session_id": session_id, "prompt_id": "p3"}))
			.await
			.expect("queue.drop after absorption");
		assert_eq!(late["dropped"], false, "absorbed steer unaffected: {late}");
		let listed = host
			.execute("queue.list", json!({"session_id": session_id}))
			.await
			.expect("queue.list");
		assert_eq!(listed["queue"].as_array().expect("queue array").len(), 0, "{listed}");
		let events = stored_events(&store, &session_id);
		for prompt_id in ["p2", "p3"] {
			let journaled = events.iter().filter(|event| {
				matches!(
					&event.kind,
					EventKind::UserMessage { data, .. } if data.prompt_id.as_deref() == Some(prompt_id)
				)
			});
			assert_eq!(journaled.count(), 1, "{prompt_id} journaled exactly once");
		}
		host.shutdown().await;
	}

	#[tokio::test]
	async fn rename_during_turn_is_queued_and_applied_after() {
		struct GatedModel {
			release: Arc<tokio::sync::Notify>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GatedModel {
			async fn stream(
				&self,
				_request: ModelRequest,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				self.release.notified().await;
				Ok(ModelResponse {
					text: "ok".to_string(),
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					finish_reason: Some("stop".to_string()),
				})
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let release = Arc::new(tokio::sync::Notify::new());
		let store = Arc::new(MemorySessionLog::default());
		let store_dyn: Arc<dyn SessionLog> = store.clone();
		let host = AppHost::new(
			store_dyn,
			Arc::new(GatedModel { release: Arc::clone(&release) }),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id =
			created["session"]["header"]["session_id"].as_str().expect("session id").to_string();
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
		// Rename twice while the turn is gated: both answered immediately
		// (before release), last wins.
		for title in ["First", "Second"] {
			let reply = host
				.execute("session.rename", json!({"session_id": session_id, "title": title}))
				.await
				.expect("rename queued");
			assert_eq!(reply["title"], title);
		}
		release.notify_one();
		wait_for_completed(&sink_events, 1).await;
		// Loop-top apply runs after TurnFinished; poll the journal.
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
		loop {
			let events = stored_events(&store, &session_id);
			let titles: Vec<&str> = events
				.iter()
				.filter_map(|event| match &event.kind {
					EventKind::SessionRenamed { title } => Some(title.as_str()),
					_ => None,
				})
				.collect();
			if !titles.is_empty() {
				assert_eq!(titles, vec!["Second"]);
				let renamed_seq = events
					.iter()
					.find(|event| matches!(event.kind, EventKind::SessionRenamed { .. }))
					.expect("renamed")
					.seq;
				let finished_seq = events
					.iter()
					.find(|event| matches!(event.kind, EventKind::TurnFinished { .. }))
					.expect("finished")
					.seq;
				assert!(renamed_seq > finished_seq, "rename applied after the turn finished");
				break;
			}
			assert!(std::time::Instant::now() < deadline, "queued rename was not applied");
			tokio::time::sleep(std::time::Duration::from_millis(10)).await;
		}
		host.shutdown().await;
	}

	#[tokio::test]
	async fn rename_acked_mid_turn_is_applied_on_shutdown() {
		struct GatedModel {
			release: Arc<tokio::sync::Notify>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GatedModel {
			async fn stream(
				&self,
				_request: ModelRequest,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				self.release.notified().await;
				Ok(ModelResponse {
					text: "ok".to_string(),
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					finish_reason: Some("stop".to_string()),
				})
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let release = Arc::new(tokio::sync::Notify::new());
		let store = Arc::new(MemorySessionLog::default());
		let store_dyn: Arc<dyn SessionLog> = store.clone();
		let host = AppHost::new(
			store_dyn,
			Arc::new(GatedModel { release: Arc::clone(&release) }),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id =
			created["session"]["header"]["session_id"].as_str().expect("session id").to_string();
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
		// Rename is acked immediately while the turn is gated (stashed);
		// shutdown must journal it before the actor exits, not drop it.
		let reply = host
			.execute(
				"session.rename",
				json!({"session_id": session_id, "title": "Shutdown Title"}),
			)
			.await
			.expect("rename queued");
		assert_eq!(reply["title"], "Shutdown Title");
		host.shutdown().await;
		let events = stored_events(&store, &session_id);
		let titles: Vec<&str> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::SessionRenamed { title } => Some(title.as_str()),
				_ => None,
			})
			.collect();
		assert_eq!(titles, vec!["Shutdown Title"]);
	}

	#[tokio::test]
	async fn transient_stream_error_is_retried_before_journaling() {
		struct FlakyModel {
			calls: Arc<Mutex<usize>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for FlakyModel {
			async fn stream(
				&self,
				_request: ModelRequest,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let call = {
					let mut locked = self.calls.lock().expect("calls");
					*locked += 1;
					*locked
				};
				if call == 1 {
					return Err(ApiError::new(ErrorCode::Network, "down"));
				}
				Ok(ModelResponse {
					text: "ok".to_string(),
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					finish_reason: Some("stop".to_string()),
				})
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}
		}

		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let calls = Arc::new(Mutex::new(0usize));
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(FlakyModel { calls: Arc::clone(&calls) }),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		assert_eq!(*calls.lock().expect("calls"), 2);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn length_truncated_tool_calls_are_skipped_not_executed() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text: String::new(),
			tool_calls: vec![ToolCall {
				id: "c1".to_string(),
				name: "write".to_string(),
				arguments: json!({"path": "a.txt", "content": "x"}),
			}],
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("length".to_string()),
		});
		responses.push_back(ModelResponse {
			text: "ok".to_string(),
			tool_calls: Vec::new(),
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("stop".to_string()),
		});
		let workspace: Arc<dyn Workspace> = Arc::new(MemoryWorkspace::default());
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::clone(&requests),
			}),
			Arc::clone(&workspace),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		let events = sink_events.lock().expect("events");
		assert!(
			events.iter().any(|event| matches!(
				event,
				AgentEvent::ToolResult { ok, error, .. }
					if !*ok && error.as_ref().is_some_and(|e| e.message.contains("skipped"))
			)),
			"skipped tool result journaled: {events:?}"
		);
		drop(events);
		assert!(
			workspace.read_text("a.txt", None, None).await.is_err(),
			"truncated write must not execute"
		);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn bash_progress_emits_tool_update_before_tool_result() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text: String::new(),
			tool_calls: vec![ToolCall {
				id: "c1".to_string(),
				name: "bash".to_string(),
				arguments: json!({"command": "printf hello"}),
			}],
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("tool_calls".to_string()),
		});
		responses.push_back(ModelResponse {
			text: "done".to_string(),
			tool_calls: Vec::new(),
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("stop".to_string()),
		});
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(ProgressShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		let events = sink_events.lock().expect("events");
		let started = events
			.iter()
			.position(
				|event| matches!(event, AgentEvent::ToolStarted { call_id, .. } if call_id == "c1"),
			)
			.expect("tool.started");
		let result = events
			.iter()
			.position(
				|event| matches!(event, AgentEvent::ToolResult { call_id, .. } if call_id == "c1"),
			)
			.expect("tool.result");
		let updates: Vec<(usize, &str)> = events
			.iter()
			.enumerate()
			.filter_map(|(index, event)| match event {
				AgentEvent::ToolUpdate { call_id, text, .. } if call_id == "c1" => {
					Some((index, text.as_str()))
				},
				_ => None,
			})
			.collect();
		assert!(!updates.is_empty(), "tool.update emitted: {events:?}");
		assert_eq!(updates.iter().map(|(_, text)| *text).collect::<String>(), "hello");
		assert!(
			updates.iter().all(|(index, _)| *index > started && *index < result),
			"updates ordered between start and result: {events:?}"
		);
		assert!(
			events.iter().any(|event| matches!(
				event,
				AgentEvent::ToolResult { call_id, ok, content: Some(content), .. }
					if call_id == "c1" && *ok && content.contains("hello")
			)),
			"final result authoritative: {events:?}"
		);
		drop(events);
		host.shutdown().await;
	}

	/// Workspace double whose reads rendezvous: each `read_text` records
	/// the in-flight count and waits at a barrier until `parties` reads
	/// are concurrently inside, so a sequential executor times out and
	/// fails the read instead of hanging the test.
	struct BarrierWorkspace {
		files: Mutex<HashMap<String, String>>,
		barrier: Arc<tokio::sync::Barrier>,
		in_flight: std::sync::atomic::AtomicUsize,
		max_in_flight: std::sync::atomic::AtomicUsize,
	}

	#[async_trait::async_trait]
	impl Workspace for BarrierWorkspace {
		async fn read_text(
			&self,
			path: &str,
			_offset: Option<usize>,
			_limit: Option<usize>,
		) -> Result<String> {
			// Missing files (e.g. context-file probes at turn start)
			// fail fast without rendezvousing; only seeded files wait.
			let Some(text) = self.files.lock().expect("files").get(path).cloned() else {
				return Err(ApiError::new(ErrorCode::NotFound, "file not found"));
			};
			let now_in_flight = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
			self.max_in_flight.fetch_max(now_in_flight, Ordering::SeqCst);
			let rendezvous =
				tokio::time::timeout(Duration::from_secs(2), self.barrier.wait()).await;
			self.in_flight.fetch_sub(1, Ordering::SeqCst);
			if rendezvous.is_err() {
				return Err(ApiError::internal("reads did not overlap"));
			}
			Ok(text)
		}

		async fn write_text(&self, path: &str, content: &str) -> Result<()> {
			self.files.lock().expect("files").insert(path.to_string(), content.to_string());
			Ok(())
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Err(ApiError::internal("edit not used by barrier workspace"))
		}
	}

	#[tokio::test]
	async fn consecutive_read_only_calls_run_concurrently_and_journal_in_call_order() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut files = HashMap::new();
		files.insert("a.txt".to_string(), "A".to_string());
		files.insert("b.txt".to_string(), "B".to_string());
		files.insert("c.txt".to_string(), "C".to_string());
		let barrier_workspace = Arc::new(BarrierWorkspace {
			files: Mutex::new(files),
			barrier: Arc::new(tokio::sync::Barrier::new(3)),
			in_flight: std::sync::atomic::AtomicUsize::new(0),
			max_in_flight: std::sync::atomic::AtomicUsize::new(0),
		});
		let workspace: Arc<dyn Workspace> = barrier_workspace.clone();
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text: String::new(),
			tool_calls: vec![
				ToolCall {
					id: "c1".to_string(),
					name: "read".to_string(),
					arguments: json!({"path": "a.txt"}),
				},
				ToolCall {
					id: "c2".to_string(),
					name: "read".to_string(),
					arguments: json!({"path": "b.txt"}),
				},
				ToolCall {
					id: "c3".to_string(),
					name: "read".to_string(),
					arguments: json!({"path": "c.txt"}),
				},
			],
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("tool_calls".to_string()),
		});
		responses.push_back(ModelResponse {
			text: "ok".to_string(),
			tool_calls: Vec::new(),
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("stop".to_string()),
		});
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::clone(&requests),
			}),
			workspace,
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		assert!(
			barrier_workspace.max_in_flight.load(Ordering::SeqCst) >= 2,
			"consecutive reads overlapped (max in flight {})",
			barrier_workspace.max_in_flight.load(Ordering::SeqCst)
		);
		let events = sink_events.lock().expect("events");
		let started: Vec<String> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
				_ => None,
			})
			.collect();
		let results: Vec<(String, bool, Option<String>)> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::ToolResult { call_id, ok, content, .. } => {
					Some((call_id.clone(), *ok, content.clone()))
				},
				_ => None,
			})
			.collect();
		assert_eq!(started, ["c1", "c2", "c3"]);
		assert_eq!(
			results,
			vec![
				("c1".to_string(), true, Some("A".to_string())),
				("c2".to_string(), true, Some("B".to_string())),
				("c3".to_string(), true, Some("C".to_string())),
			]
		);
		let last_started_at = events
			.iter()
			.rposition(|event| matches!(event, AgentEvent::ToolStarted { .. }))
			.expect("tool started events");
		let first_result_at = events
			.iter()
			.position(|event| matches!(event, AgentEvent::ToolResult { .. }))
			.expect("tool result events");
		assert!(
			last_started_at < first_result_at,
			"all ToolStarted events precede execution results"
		);
		drop(events);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn mixed_batch_keeps_order_and_mutating_tools_stay_sequential() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let workspace: Arc<dyn Workspace> = Arc::new(MemoryWorkspace::default());
		workspace.write_text("a.txt", "old").await.expect("seed file");
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text: String::new(),
			tool_calls: vec![
				ToolCall {
					id: "c1".to_string(),
					name: "read".to_string(),
					arguments: json!({"path": "a.txt"}),
				},
				ToolCall {
					id: "c2".to_string(),
					name: "write".to_string(),
					arguments: json!({"path": "a.txt", "content": "new"}),
				},
				ToolCall {
					id: "c3".to_string(),
					name: "read".to_string(),
					arguments: json!({"path": "a.txt"}),
				},
			],
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("tool_calls".to_string()),
		});
		responses.push_back(ModelResponse {
			text: "ok".to_string(),
			tool_calls: Vec::new(),
			reasoning: String::new(),
			usage: None,
			finish_reason: Some("stop".to_string()),
		});
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::clone(&requests),
			}),
			Arc::clone(&workspace),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		let events = sink_events.lock().expect("events");
		let started: Vec<String> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
				_ => None,
			})
			.collect();
		let results: Vec<(String, bool, Option<String>)> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::ToolResult { call_id, ok, content, .. } => {
					Some((call_id.clone(), *ok, content.clone()))
				},
				_ => None,
			})
			.collect();
		assert_eq!(started, ["c1", "c2", "c3"]);
		// The write in the middle is sequential: the first read sees the
		// old content, the trailing read sees the new content.
		assert_eq!(
			results,
			vec![
				("c1".to_string(), true, Some("old".to_string())),
				("c2".to_string(), true, Some("ok".to_string())),
				("c3".to_string(), true, Some("new".to_string())),
			]
		);
		drop(events);
		host.shutdown().await;
	}

	#[test]
	fn project_journal_event_passes_ts_reasoning_and_usage() {
		use crate::domain::ModelUsage;

		let usage = ModelUsage {
			input_tokens: Some(10),
			output_tokens: Some(5),
			cache_read_tokens: Some(2),
			cache_write_tokens: Some(1),
			reasoning_tokens: None,
			..Default::default()
		};
		let event = JournalEvent {
			seq: 2,
			event_id: "ev-2".to_string(),
			ts: 1234,
			kind: EventKind::AssistantMessage {
				turn_id: "t-1".to_string(),
				data: AssistantMessageData {
					text: "answer".to_string(),
					tool_calls: Vec::new(),
					reasoning: "thinking".to_string(),
					usage: Some(usage.clone()),
					model: Some("m-1".to_string()),
					synthetic: false,
				},
			},
		};
		match project_journal_event("s-1", &event, None) {
			Some(AgentEvent::AssistantMessage {
				session_id,
				seq,
				ts,
				turn_id,
				text,
				reasoning,
				usage: projected_usage,
				model,
				..
			}) => {
				assert_eq!(session_id, "s-1");
				assert_eq!(seq, 2);
				assert_eq!(ts, 1234);
				assert_eq!(turn_id, "t-1");
				assert_eq!(text, "answer");
				assert_eq!(reasoning, "thinking");
				assert_eq!(projected_usage, Some(usage));
				assert_eq!(model.as_deref(), Some("m-1"));
			},
			other => panic!("unexpected projection: {other:?}"),
		}

		let tool_event = JournalEvent {
			seq: 3,
			event_id: "ev-3".to_string(),
			ts: 1235,
			kind: EventKind::ToolResult {
				turn_id: "t-1".to_string(),
				data: ToolResultData {
					call_id: "call-1".to_string(),
					name: None,
					ok: true,
					content: Some("ok".to_string()),
					error: None,
					truncated: false,
					edit_context_before: Some("before".to_string()),
					edit_context_after: Some("after".to_string()),
					details: Some(json!({"phases": [{"name": "P", "tasks": []}]})),
				},
			},
		};
		match project_journal_event("s-1", &tool_event, None) {
			Some(AgentEvent::ToolResult {
				seq,
				ts,
				edit_context_before,
				edit_context_after,
				details,
				..
			}) => {
				assert_eq!(seq, 3);
				assert_eq!(ts, 1235);
				assert_eq!(edit_context_before.as_deref(), Some("before"));
				assert_eq!(edit_context_after.as_deref(), Some("after"));
				assert_eq!(details, Some(json!({"phases": [{"name": "P", "tasks": []}]})));
			},
			other => panic!("unexpected projection: {other:?}"),
		}

		let finished_event = JournalEvent {
			seq: 4,
			event_id: "ev-4".to_string(),
			ts: 1236,
			kind: EventKind::TurnFinished {
				turn_id: "t-1".to_string(),
				data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
			},
		};
		match project_journal_event("s-1", &finished_event, None) {
			Some(AgentEvent::TurnFinished { seq, ts, .. }) => {
				assert_eq!(seq, 4);
				assert_eq!(ts, 1236);
			},
			other => panic!("unexpected projection: {other:?}"),
		}
	}

	fn test_host(
		store: Arc<MemorySessionLog>,
		sink_events: Arc<Mutex<Vec<AgentEvent>>>,
		texts: &[&str],
	) -> Arc<AppHost> {
		let mut responses = std::collections::VecDeque::new();
		for text in texts {
			responses.push_back(ModelResponse {
				text: (*text).to_string(),
				tool_calls: Vec::new(),
				reasoning: String::new(),
				usage: None,
				finish_reason: None,
			});
		}
		AppHost::new(
			store,
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests: Arc::new(Mutex::new(Vec::new())),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: sink_events }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		)
	}

	fn stored_events(store: &MemorySessionLog, session_id: &str) -> Vec<JournalEvent> {
		let sessions = store.sessions.lock().expect("sessions");
		let (_, events) = sessions.get(session_id).expect("stored session");
		events.lock().expect("events").clone()
	}

	async fn create_and_prompt(host: &AppHost, text: &str, model: &str) -> String {
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": text, "model": model}),
			)
			.await
			.expect("prompt");
		session_id
	}

	#[tokio::test]
	async fn per_turn_model_is_stamped_in_journal_and_live_event() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
		let session_id = create_and_prompt(&host, "hello", "m-stamp").await;
		wait_for_completed(&sink_events, 1).await;

		let events = stored_events(&store, &session_id);
		let stamped = events.iter().any(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } => data.model.as_deref() == Some("m-stamp"),
			_ => false,
		});
		assert!(stamped, "assistant journal entry must carry the per-turn model");
		let live = sink_events
			.lock()
			.expect("sink")
			.iter()
			.any(|event| match event {
				AgentEvent::AssistantMessage { model, .. } => model.as_deref() == Some("m-stamp"),
				_ => false,
			});
		assert!(live, "live assistant.message must carry the per-turn model");
		host.shutdown().await;
	}

	#[tokio::test]
	async fn rename_appends_journal_entry_and_rejects_empty_title() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
		let session_id = create_and_prompt(&host, "hello", "m").await;
		wait_for_completed(&sink_events, 1).await;

		let renamed = host
			.execute("session.rename", json!({"session_id": session_id, "title": "  My\nTitle  "}))
			.await
			.expect("rename active");
		assert_eq!(renamed["title"], "My Title");

		let error = host
			.execute("session.rename", json!({"session_id": session_id, "title": "   "}))
			.await
			.expect_err("empty title must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest);

		host
			.execute("session.rename", json!({"session_id": session_id, "title": "Second"}))
			.await
			.expect("rename again");

		let events = stored_events(&store, &session_id);
		let titles: Vec<&str> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::SessionRenamed { title } => Some(title.as_str()),
				_ => None,
			})
			.collect();
		assert_eq!(titles, vec!["My Title", "Second"]);
		assert_eq!(history_snapshot_from_events(&events).messages.len(), 2);
		let live = sink_events
			.lock()
			.expect("sink")
			.iter()
			.any(|event| match event {
				AgentEvent::SessionRenamed { title, .. } => title == "My Title",
				_ => false,
			});
		assert!(live, "live session.renamed must be emitted");

		// Inactive path: after shutdown the rename appends through a fresh writer.
		host.shutdown().await;
		host
			.execute("session.rename", json!({"session_id": session_id, "title": "Third"}))
			.await
			.expect("rename inactive");
		let events = stored_events(&store, &session_id);
		assert!(
			matches!(events.last().map(|event| &event.kind), Some(EventKind::SessionRenamed { title }) if title.as_str() == "Third")
		);
	}

	#[tokio::test]
	async fn fork_via_wire_copies_prefix_or_all_and_activates() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
		let source_id = create_and_prompt(&host, "hello", "m").await;
		wait_for_completed(&sink_events, 1).await;

		let forked = host
			.execute("session.fork", json!({"session_id": source_id, "at_seq": 1}))
			.await
			.expect("fork prefix");
		assert_eq!(
			forked["session"]["header"]["parent_session_id"].as_str(),
			Some(source_id.as_str())
		);
		assert_eq!(forked["session"]["header"]["forked_from_seq"], 1);
		assert_eq!(
			forked["session"]["events"]
				.as_array()
				.expect("events")
				.len(),
			1
		);
		assert_eq!(
			forked["session"]["interrupted_turns"]
				.as_array()
				.expect("interrupted turns")
				.len(),
			0
		);
		assert_eq!(
			forked["session"]["interrupted_calls"]
				.as_array()
				.expect("interrupted calls")
				.len(),
			0
		);

		let forked_all = host
			.execute("session.fork", json!({"session_id": source_id}))
			.await
			.expect("fork all");
		assert_eq!(forked_all["session"]["header"]["forked_from_seq"], 3);
		assert_eq!(
			forked_all["session"]["events"]
				.as_array()
				.expect("events")
				.len(),
			3
		);

		assert_eq!(stored_events(&store, &source_id).len(), 3);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn rewind_via_wire_truncates_to_prefix_restores_text_and_continues() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host =
			test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok-one", "ok-two", "ok-three"]);
		let created = host.execute("session.create", json!({})).await.expect("create");
		let session_id =
			created["session"]["header"]["session_id"].as_str().expect("session id").to_string();
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
		)
		.await
		.expect("first prompt");
		wait_for_completed(&sink_events, 1).await;
		let second = host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
			)
			.await
			.expect("second prompt");
		assert_eq!(second["seq"], 4, "second user message seq: {second}");
		wait_for_completed(&sink_events, 2).await;
		assert_eq!(stored_events(&store, &session_id).len(), 6);

		let rewound = host
			.execute("session.rewind", json!({"session_id": session_id, "seq": 4}))
			.await
			.expect("rewind");
		assert_eq!(rewound["text"], "second");
		assert_eq!(rewound["session_id"], session_id.as_str());
		assert!(
			sink_events.lock().expect("sink").iter().any(|event| matches!(
				event,
				AgentEvent::SessionRewound { target_seq: 4, .. }
			)),
			"session.rewound live event emitted"
		);
		let kept = stored_events(&store, &session_id);
		assert_eq!(kept.len(), 3, "only the first turn survives: {kept:?}");
		assert!(matches!(&kept[0].kind, EventKind::UserMessage { .. }));

		// The rewound prompt_id is retryable (records rebuilt from prefix)
		// and the session continues normally on the truncated history.
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("resend after rewind");
		wait_for_completed(&sink_events, 3).await;
		let after = stored_events(&store, &session_id);
		assert_eq!(after.len(), 6);
		assert_eq!(after[3].seq, 4, "seqs resume from the truncated prefix");
		host.shutdown().await;
	}

	#[tokio::test]
	async fn rewind_to_oldest_user_message_leaves_empty_prefix() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host =
			test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok-one", "ok-two", "ok-three"]);
		let created = host.execute("session.create", json!({})).await.expect("create");
		let session_id =
			created["session"]["header"]["session_id"].as_str().expect("session id").to_string();
		for (index, (prompt_id, text)) in [("p1", "first"), ("p2", "second")].into_iter().enumerate() {
			host.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": prompt_id, "text": text, "model": "m"}),
			)
			.await
			.expect("prompt");
			// Wait for this turn to finish before the next prompt, so the
			// next prompt is its own turn (not a steer into this one).
			wait_for_completed(&sink_events, index + 1).await;
		}

		let rewound = host
			.execute("session.rewind", json!({"session_id": session_id, "seq": 1}))
			.await
			.expect("rewind oldest");
		assert_eq!(rewound["text"], "first");
		assert!(stored_events(&store, &session_id).is_empty(), "clean empty prefix");
		let opened = host
			.execute("session.open", json!({"session_id": session_id}))
			.await
			.expect("reopen after rewind");
		assert_eq!(opened["session"]["events"].as_array().expect("events").len(), 0);
		assert_eq!(opened["session"]["timeline"].as_array().expect("timeline").len(), 0);

		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p3", "text": "again", "model": "m"}),
		)
		.await
		.expect("prompt after root rewind");
		wait_for_completed(&sink_events, 3).await;
		assert_eq!(stored_events(&store, &session_id).len(), 3);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn rewind_rejects_unknown_and_non_user_seq_without_mutating() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
		let session_id = create_and_prompt(&host, "hello", "m").await;
		wait_for_completed(&sink_events, 1).await;
		assert_eq!(stored_events(&store, &session_id).len(), 3);

		for seq in [99u64, 2, 0] {
			let result =
				host.execute("session.rewind", json!({"session_id": session_id, "seq": seq})).await;
			assert!(result.is_err(), "seq {seq} must be rejected: {result:?}");
			assert_eq!(stored_events(&store, &session_id).len(), 3, "seq {seq} left journal intact");
		}
		host.shutdown().await;
	}

	#[tokio::test]
	async fn rewind_running_turn_cancels_first_and_drops_queue() {
		struct GateFirstModel {
			release: Arc<tokio::sync::Notify>,
			calls: Arc<Mutex<usize>>,
			requests: Arc<Mutex<Vec<ModelRequest>>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GateFirstModel {
			async fn stream(
				&self,
				request: ModelRequest,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let call = {
					let mut calls = self.calls.lock().expect("calls");
					let call = *calls;
					*calls += 1;
					call
				};
				self.requests.lock().expect("requests").push(request);
				if call == 0 {
					self.release.notified().await;
				}
				Ok(ModelResponse {
					text: if call == 0 { "one".to_string() } else { "ok".to_string() },
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					finish_reason: Some("stop".to_string()),
				})
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let release = Arc::new(tokio::sync::Notify::new());
		let store = Arc::new(MemorySessionLog::default());
		let store_dyn: Arc<dyn SessionLog> = store.clone();
		let host = AppHost::new(
			store_dyn,
			Arc::new(GateFirstModel {
				release: Arc::clone(&release),
				calls: Arc::new(Mutex::new(0)),
				requests: Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let created = host.execute("session.create", json!({})).await.expect("create session");
		let session_id =
			created["session"]["header"]["session_id"].as_str().expect("session id").to_string();
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
		)
		.await
		.expect("first prompt");
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
		while requests.lock().expect("requests").is_empty() {
			assert!(std::time::Instant::now() < deadline, "first model call did not start");
			tokio::time::sleep(std::time::Duration::from_millis(10)).await;
		}
		// Steer queued behind the running (gated) turn.
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("steer prompt accepted");

		// Rewind the running turn's own user message: the turn is cancelled
		// first (abort-drop), then the journal truncates before seq 1.
		let rewind_host = Arc::clone(&host);
		let rewind_session = session_id.clone();
		let rewind_task = tokio::spawn(async move {
			rewind_host
				.execute("session.rewind", json!({"session_id": rewind_session, "seq": 1}))
				.await
		});
		release.notify_one();
		let rewound = rewind_task.await.expect("rewind task").expect("rewind running turn");
		assert_eq!(rewound["text"], "first");
		assert!(stored_events(&store, &session_id).is_empty(), "running turn dropped from journal");
		let queue = host
			.execute("queue.list", json!({"session_id": session_id}))
			.await
			.expect("queue list");
		assert_eq!(queue["queue"].as_array().expect("queue").len(), 0, "queued steer dropped");

		// Session continues: the dropped steer prompt_id is retryable.
		host.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("resend after rewind");
		// Poll the journal (not completed-turn count): the cancelled turn
		// may or may not have raced to a Completed finish before the
		// cancel landed, and that finish is truncated away either way.
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
		loop {
			if stored_events(&store, &session_id).len() >= 3 {
				break;
			}
			assert!(std::time::Instant::now() < deadline, "resent turn did not journal");
			tokio::time::sleep(std::time::Duration::from_millis(10)).await;
		}
		let events = stored_events(&store, &session_id);
		assert_eq!(events.len(), 3);
		assert!(matches!(
			&events[0].kind,
			EventKind::UserMessage { data, .. } if data.text == "second"
		));
		host.shutdown().await;
	}

	fn test_actor(files: &[(&str, &str)]) -> SessionActor {
		test_actor_with_external(files, Vec::new())
	}

	fn test_actor_with_external(
		files: &[(&str, &str)],
		external: Vec<(String, String)>,
	) -> SessionActor {
		let mut map = HashMap::new();
		for (path, content) in files {
			map.insert((*path).to_string(), (*content).to_string());
		}
		SessionActor::new(
			"s-test".to_string(),
			Box::new(MemoryWriter { events: Arc::new(Mutex::new(Vec::new())), seq: 0 }),
			Vec::new(),
			Vec::new(),
			HashMap::new(),
			None,
			Vec::new(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(std::collections::VecDeque::new()),
				requests: Arc::new(Mutex::new(Vec::new())),
			}),
			Arc::new(MemoryWorkspace {
				files: Mutex::new(HashMap::new()),
				external,
				write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			}),
			"test".to_string(),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch { files: Mutex::new(map) }),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
			Arc::new(std::sync::RwLock::new(HashMap::new())),
			Arc::new(AtomicBool::new(false)),
			Arc::new(Mutex::new(None)),
		)
	}

	#[test]
	fn merge_prompt_records_drains_shared_and_keeps_folded() {
		fn record(text: &str, seq: Option<u64>) -> PromptRecord {
			PromptRecord {
				text: text.to_string(),
				turn_id: "t-1".to_string(),
				seq,
				attachments: Vec::new(),
			}
		}
		let mut actor = test_actor(&[]);
		actor.prompt_records.insert("base".to_string(), record("base ask", Some(1)));
		actor.prompt_records.insert("dropped".to_string(), record("queued ask", None));
		// Turn start: map is taken into the shared slot, not cloned.
		let shared = Arc::new(std::sync::Mutex::new(std::mem::take(&mut actor.prompt_records)));
		assert!(actor.prompt_records.is_empty());
		{
			let mut locked = shared.lock().expect("shared");
			locked.remove("dropped");
			locked.insert("steer".to_string(), record("steer ask", Some(3)));
		}
		// Fold-inserted during the turn (absorbed steer duplicate).
		actor.prompt_records.insert("steer".to_string(), record("steer ask", Some(3)));
		actor.merge_prompt_records(&shared);
		assert!(shared.lock().expect("shared").is_empty(), "drained by move");
		assert_eq!(actor.prompt_records["base"].text, "base ask");
		assert_eq!(actor.prompt_records["steer"].seq, Some(3));
		assert!(!actor.prompt_records.contains_key("dropped"), "mid-turn drop stays retryable");
		assert_eq!(actor.prompt_records.len(), 2);
	}

	#[tokio::test]
	async fn compaction_at_threshold_journals_once_and_keeps_tail() {
		let writer_events = Arc::new(Mutex::new(Vec::new()));
		let big = "x".repeat(4000);
		let history = vec![
			Message::user(big.clone()),
			Message::assistant(big.clone(), Vec::new()),
			Message::user("second ask".to_string()),
			Message::assistant(big.clone(), Vec::new()),
			Message::user("third ask".to_string()),
			Message::assistant("third answer".to_string(), Vec::new()),
		];
		let mut actor = SessionActor::new(
			"s-test".to_string(),
			Box::new(MemoryWriter { events: Arc::clone(&writer_events), seq: 10 }),
			history,
			vec![1, 2, 3, 4, 5, 6],
			HashMap::new(),
			Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) }),
			Vec::new(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(std::collections::VecDeque::from([ModelResponse {
					text: "## Goals\nship the thing".to_string(),
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					finish_reason: None,
				}])),
				requests: Arc::new(Mutex::new(Vec::new())),
			}),
			Arc::new(MemoryWorkspace::default()),
			"test".to_string(),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch { files: Mutex::new(HashMap::new()) }),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
			Arc::new(std::sync::RwLock::new(HashMap::new())),
			Arc::new(AtomicBool::new(false)),
			Arc::new(Mutex::new(None)),
		);
		let (_cancel_tx, cancel_rx) = watch::channel(false);
		actor.maybe_compact_history("m1", &cancel_rx, 400).await;
		let journaled = writer_events.lock().expect("writer");
		assert_eq!(journaled.len(), 1);
		match &journaled[0].kind {
			EventKind::ContextCompacted {
				compacted_until_seq,
				tokens_before,
				tokens_after,
				summary,
				..
			} => {
				assert_eq!(*compacted_until_seq, 2);
				assert_eq!(*tokens_before, 900);
				// tokens_after includes the 400 system-block tokens
				// passed in plus the summary + kept tail estimates.
				assert!(*tokens_after >= 400, "tokens_after={tokens_after}");
				assert!(summary.contains("ship the thing"));
			},
			other => panic!("expected compaction event, got {other:?}"),
		}
		drop(journaled);
		assert_eq!(actor.history.len(), 5);
		assert!(actor.history[0].text.contains("ship the thing"));
		assert_eq!(actor.history[1].text, "second ask");
		assert_eq!(actor.history_seqs.len(), actor.history.len());
		// Second trigger over the same crossing is a no-op (anti-loop:
		// only the framed summary precedes the next user boundary).
		actor.last_context =
			Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) });
		actor.maybe_compact_history("m1", &cancel_rx, 0).await;
		assert_eq!(writer_events.lock().expect("writer").len(), 1);
	}

	#[tokio::test]
	async fn context_blocks_include_rules_agents_append_in_order() {
		let actor = test_actor(&[]);
		actor
			.workspace
			.write_text(".omp/RULES.md", "rules-body-shared")
			.await
			.expect("write rules");
		actor
			.workspace
			.write_text(".omp/AGENTS.md", "shared-para")
			.await
			.expect("write config agents");
		actor
			.workspace
			.write_text("AGENTS.md", "shared-para\n\nplain-more")
			.await
			.expect("write plain agents");
		actor
			.workspace
			.write_text(".omp/APPEND_SYSTEM.md", "append-body")
			.await
			.expect("write append");
		let blocks = SessionActor::build_context_blocks(
			Arc::clone(&actor.workspace),
			&actor.config,
			&actor.workspace_name,
			"m1",
		)
		.await;
		assert_eq!(blocks.len(), 1, "blank base prompt yields workspace block only: {blocks:?}");
		let block = &blocks[0];
		assert!(block.contains("- workspace: test"), "workspace line: {block}");
		assert!(block.contains("- Model: m1"), "model line: {block}");
		let rules_at = block.find("rules-body-shared").expect("rules present");
		let plain_at = block.find("plain-more").expect("plain agents present");
		let append_at = block.find("append-body").expect("append present");
		assert!(rules_at < plain_at && plain_at < append_at, "order: {block}");
		assert!(!block.contains(".omp/AGENTS.md"), "contained earlier agents file deduped: {block}");
	}

	#[tokio::test]
	async fn context_blocks_truncate_oversize_file() {
		let actor = test_actor(&[]);
		let big = "x".repeat(MAX_CONTEXT_FILE_BYTES + 100);
		actor
			.workspace
			.write_text("AGENTS.md", &big)
			.await
			.expect("write big agents");
		let blocks = SessionActor::build_context_blocks(
			Arc::clone(&actor.workspace),
			&actor.config,
			&actor.workspace_name,
			"m",
		)
		.await;
		let block = blocks.last().expect("workspace block");
		assert!(block.contains("[...truncated]"), "oversize file truncated: {block:.80}");
	}

	#[tokio::test]
	async fn context_blocks_include_external_user_and_ancestor_files_in_depth_order() {
		let actor = test_actor_with_external(
			&[],
			vec![
				("/user/RULES.md".to_string(), "user-rules".to_string()),
				("/blank".to_string(), "  ".to_string()),
				("/ancestor/AGENTS.md".to_string(), "shared-para".to_string()),
				("/near/AGENTS.md".to_string(), "near-para".to_string()),
			],
		);
		actor
			.workspace
			.write_text("AGENTS.md", "shared-para\n\nroot-more")
			.await
			.expect("write root agents");
		let blocks = SessionActor::build_context_blocks(
			Arc::clone(&actor.workspace),
			&actor.config,
			&actor.workspace_name,
			"m",
		)
		.await;
		let block = blocks.last().expect("workspace block");
		let user_at = block.find("user-rules").expect("user file present");
		let near_at = block.find("near-para").expect("near ancestor present");
		let root_at = block.find("root-more").expect("root file present");
		assert!(user_at < near_at && near_at < root_at, "depth order user→ancestor→root: {block}");
		assert!(
			!block.contains("/ancestor/AGENTS.md"),
			"ancestor restated by closer root file deduped: {block}"
		);
		assert!(!block.contains("/blank"), "blank external renders as absent: {block}");
	}

	#[tokio::test]
	async fn context_blocks_caps_keep_most_authoritative_tail() {
		let external: Vec<(String, String)> = (0..10)
			.map(|index| (format!("/ext-{index}.md"), format!("ext-body-{index}")))
			.collect();
		let actor = test_actor_with_external(&[], external);
		actor
			.workspace
			.write_text("AGENTS.md", "root-body")
			.await
			.expect("write root agents");
		let blocks = SessionActor::build_context_blocks(
			Arc::clone(&actor.workspace),
			&actor.config,
			&actor.workspace_name,
			"m",
		)
		.await;
		let block = blocks.last().expect("workspace block");
		assert_eq!(block.matches("<file path=").count(), MAX_CONTEXT_FILES, "file cap: {block}");
		assert!(block.contains("ext-body-9"), "nearest external kept: {block}");
		assert!(block.contains("root-body"), "root file kept over externals: {block}");
		assert!(!block.contains("ext-body-0"), "least authoritative dropped: {block}");
	}

	#[test]
	fn date_cwd_prefix_touches_first_user_copy_only() {
		let mut history = vec![Message::system("s"), Message::user("hello"), Message::user("again")];
		prepend_date_cwd(&mut history, "ws");
		assert!(history[1].text.starts_with("Date (UTC): "), "prefix: {}", history[1].text);
		assert!(
			history[1].text.contains("\nWorkspace: ws\n\n"),
			"workspace line: {}",
			history[1].text
		);
		assert!(history[1].text.ends_with("hello"));
		assert_eq!(history[2].text, "again");
		assert_eq!(history[0].text, "s");
	}

	#[tokio::test]
	async fn execute_glob_grep_ast_grep_and_think_via_memory_file_search() {
		let mut actor = test_actor(&[
			("src/main.rs", "fn main() { foo(1); }\nsecond line\n"),
			("src/lib.rs", "pub fn helper() { foo(2); }\n"),
			("notes.txt", "foo in text\n"),
		]);
		let (_tx, cancel) = watch::channel(false);

		let glob = actor
			.execute_tool("glob", &json!({"pattern": "**/*.rs"}), &cancel)
			.await
			.expect("glob executes");
		assert!(glob.ok);
		let glob_text = glob.content.expect("glob content");
		assert!(glob_text.contains("src/main.rs"), "glob lists rs files: {glob_text}");
		assert!(glob_text.contains("src/lib.rs"), "glob lists rs files: {glob_text}");
		assert!(!glob_text.contains("notes.txt"), "glob pattern filters txt: {glob_text}");

		let empty_glob = actor
			.execute_tool("glob", &json!({"pattern": "**/*.py"}), &cancel)
			.await
			.expect("glob executes");
		assert_eq!(empty_glob.content.as_deref(), Some("No files found matching pattern"));

		let grep = actor
			.execute_tool("grep", &json!({"pattern": "foo", "context": 1}), &cancel)
			.await
			.expect("grep executes");
		assert!(grep.ok);
		let grep_text = grep.content.expect("grep content");
		assert!(
			grep_text.contains("src/main.rs:1: fn main() { foo(1); }"),
			"grep formats matches: {grep_text}"
		);
		assert!(
			grep_text.contains("src/main.rs:2- second line"),
			"grep formats context: {grep_text}"
		);

		let ast = actor
			.execute_tool("ast_grep", &json!({"pat": "foo"}), &cancel)
			.await
			.expect("ast_grep executes");
		assert!(ast.ok);
		let ast_text = ast.content.expect("ast_grep content");
		assert!(ast_text.contains("*1|fn main() { foo(1); }"), "ast_grep lines: {ast_text}");

		let think = actor
			.execute_tool("think", &json!({"thoughts": "draft"}), &cancel)
			.await
			.expect("think executes");
		assert!(think.ok);
		assert_eq!(think.content.as_deref(), Some("------"));
	}

	#[tokio::test]
	async fn execute_todo_phases_init_start_done_block_and_view() {
		let mut actor = test_actor(&[]);
		let (_tx, cancel) = watch::channel(false);

		let init = actor
			.execute_tool(
				"todo",
				&json!({"op": "init", "list": [
					{"phase": "Foundation", "items": ["Scaffold", "Wire"]},
					{"phase": "Verification", "items": ["Run tests"]}
				]}),
				&cancel,
			)
			.await
			.expect("todo init");
		assert!(init.ok, "init must succeed: {:?}", init.error);
		let init_json: Value =
			serde_json::from_str(&init.content.expect("todo content")).expect("todo JSON");
		assert_eq!(init.details.clone(), Some(init_json.clone()));
		assert_eq!(init_json["phases"][0]["name"], "Foundation");
		assert_eq!(init_json["phases"][0]["tasks"][0]["status"], "in_progress");
		assert_eq!(init_json["phases"][0]["tasks"][1]["status"], "pending");
		assert!(
			init_json["summary"]
				.as_str()
				.expect("summary")
				.contains("Active phase 1/2 \"Foundation\" (0/2)")
		);

		let done = actor
			.execute_tool("todo", &json!({"op": "done", "task": "Scaffold"}), &cancel)
			.await
			.expect("todo done");
		assert!(done.ok);
		let done_json: Value =
			serde_json::from_str(&done.content.expect("todo content")).expect("todo JSON");
		assert_eq!(done_json["phases"][0]["tasks"][0]["status"], "completed");
		assert_eq!(done_json["phases"][0]["tasks"][1]["status"], "in_progress");
		assert_eq!(
			done_json["completedTasks"],
			json!([{"phase": "Foundation", "content": "Scaffold"}])
		);

		let blocked = actor
			.execute_tool(
				"todo",
				&json!({"op": "block", "task": "Wire", "reason": "waiting on CI"}),
				&cancel,
			)
			.await
			.expect("todo block");
		assert!(blocked.ok);
		let blocked_json: Value =
			serde_json::from_str(&blocked.content.expect("todo content")).expect("todo JSON");
		assert_eq!(blocked_json["phases"][0]["tasks"][1]["status"], "blocked");
		assert_eq!(blocked_json["phases"][0]["tasks"][1]["blocker"], "waiting on CI");

		let view = actor
			.execute_tool("todo", &json!({"op": "view"}), &cancel)
			.await
			.expect("todo view");
		assert!(view.ok);
		let view_json: Value =
			serde_json::from_str(&view.content.expect("todo content")).expect("todo JSON");
		assert_eq!(view_json["phases"][0]["tasks"][1]["status"], "blocked");

		// A failing batch is discarded wholesale: Wire stays blocked.
		let failed = actor
			.execute_tool("todo", &json!({"op": "start", "task": "missing"}), &cancel)
			.await
			.expect("todo failure is a tool result");
		assert!(!failed.ok);
		let failed_json: Value =
			serde_json::from_str(&failed.content.expect("todo content")).expect("todo JSON");
		assert_eq!(failed_json["phases"][0]["tasks"][1]["status"], "blocked");
		assert_eq!(
			failed.details.expect("failed todo details")["phases"][0]["tasks"][1]["status"],
			"blocked"
		);
	}

	struct ScriptedAsk {
		answers: Vec<AskAnswer>,
		seen: Arc<Mutex<Option<Vec<AskQuestion>>>>,
	}

	#[async_trait::async_trait]
	impl AskPort for ScriptedAsk {
		async fn ask(&self, prompt: AskPrompt, _cancel: CancelSignal) -> AskOutcome {
			*self.seen.lock().expect("seen") = Some(prompt.questions.clone());
			AskOutcome::Answered(self.answers.clone())
		}

		fn respond(
			&self,
			_request_id: &str,
			_answers: Vec<AskAnswer>,
			_cancelled: bool,
		) -> Result<()> {
			Ok(())
		}

		fn set_foreground(&self, _active: bool) {}
	}

	struct ScriptedWebSearch;

	#[async_trait::async_trait]
	impl WebSearchPort for ScriptedWebSearch {
		async fn search(&self, request: &WebSearchRequest, _cancel: CancelSignal) -> Result<String> {
			Ok(format!("[1] Result for {}\n    https://example.com\n    snippet", request.query))
		}
	}

	#[tokio::test]
	async fn execute_slice2_tools_web_search_ask_ast_edit_eval() {
		let seen = Arc::new(Mutex::new(None));
		let mut actor = test_actor(&[("src/main.rs", "fn main() { foo(1); }\n")]);
		actor.ask = Arc::new(ScriptedAsk {
			answers: vec![AskAnswer {
				id: "q1".to_string(),
				selected_options: vec!["Rust".to_string()],
				custom_input: None,
			}],
			seen: Arc::clone(&seen),
		});
		actor.web_search = Arc::new(ScriptedWebSearch);
		let (_tx, cancel) = watch::channel(false);

		let search = actor
			.execute_tool("web_search", &json!({"query": "rust cli"}), &cancel)
			.await
			.expect("web_search executes");
		assert!(search.ok, "search must succeed: {:?}", search.error);
		assert!(search.content.expect("search content").contains("https://example.com"));

		let asked = actor
			.execute_tool(
				"ask",
				&json!({"questions": [{"id": "q1", "question": "Language?", "options": [{"label": "Rust"}, {"label": "Go"}]}]}),
				&cancel,
			)
			.await
			.expect("ask executes");
		assert!(asked.ok);
		assert_eq!(asked.content.as_deref(), Some("User selected: Rust"));
		assert_eq!(
			seen.lock().expect("seen").as_ref().expect("ask saw questions")[0].id,
			"q1"
		);

		// eval via MemoryShell ("hello", exit 0) after writing the cell file.
		let eval = actor
			.execute_tool("eval", &json!({"language": "py", "code": "print(1)"}), &cancel)
			.await
			.expect("eval executes");
		assert!(eval.ok, "eval must succeed: {:?}", eval.error);
		assert_eq!(eval.details.expect("eval details")["language"], json!("py"));

		// ast_edit: preview stages, does not write; resolve applies after
		// the byte gate; the workspace copy is seeded to the same bytes.
		actor
			.workspace
			.write_text("src/main.rs", "fn main() { foo(1); }\n")
			.await
			.expect("seed workspace file");
		let preview = actor
			.execute_tool(
				"ast_edit",
				&json!({"ops": [{"pat": "foo(1)", "out": "bar(1)"}], "paths": ["src/main.rs"]}),
				&cancel,
			)
			.await
			.expect("ast_edit executes");
		assert!(preview.ok, "preview must succeed: {:?}", preview.error);
		let preview_text = preview.content.expect("preview content");
		assert!(preview_text.contains("NOT modified yet"), "preview notice: {preview_text}");
		assert!(preview_text.contains("-1:"), "preview diff: {preview_text}");
		assert_eq!(
			actor.workspace.read_text("src/main.rs", None, None).await.expect("read back"),
			"fn main() { foo(1); }\n",
			"preview must not write"
		);
		let applied = actor
			.execute_tool("write", &json!({"path": "xd://resolve", "content": "looks good"}), &cancel)
			.await
			.expect("resolve executes");
		assert!(applied.ok, "resolve must succeed: {:?}", applied.error);
		assert_eq!(
			actor.workspace.read_text("src/main.rs", None, None).await.expect("read back"),
			"fn main() { bar(1); }\n"
		);

		// Second preview discarded via xd://reject leaves the file alone.
		// (The fake FileSearch map still holds the pre-edit bytes, so the
		// second preview re-stages foo(1); xd://reject never checks hashes.)
		let preview2 = actor
			.execute_tool(
				"ast_edit",
				&json!({"ops": [{"pat": "foo(1)", "out": "baz(1)"}], "paths": ["src/main.rs"]}),
				&cancel,
			)
			.await
			.expect("second preview executes");
		assert!(preview2.ok, "second preview: {:?}", preview2.error);
		let rejected = actor
			.execute_tool("write", &json!({"path": "xd://reject", "content": "not now"}), &cancel)
			.await
			.expect("reject executes");
		assert!(rejected.ok);
		assert_eq!(
			actor.workspace.read_text("src/main.rs", None, None).await.expect("read back"),
			"fn main() { bar(1); }\n"
		);
	}

	#[tokio::test]
	async fn ast_edit_resolve_rejects_stale_preview_without_writing() {
		let mut actor = test_actor(&[("src/main.rs", "foo(1)\n")]);
		let (_tx, cancel) = watch::channel(false);
		actor
			.workspace
			.write_text("src/main.rs", "foo(1)\n")
			.await
			.expect("seed");
		let preview = actor
			.execute_tool(
				"ast_edit",
				&json!({"ops": [{"pat": "foo(1)", "out": "bar(1)"}], "paths": ["src/main.rs"]}),
				&cancel,
			)
			.await
			.expect("preview");
		assert!(preview.ok);
		// File changes between preview and resolve: nothing is written and
		// the staged preview stays (so it can still be discarded).
		actor
			.workspace
			.write_text("src/main.rs", "changed()\n")
			.await
			.expect("mutate");
		let resolved = actor
			.execute_tool("write", &json!({"path": "xd://resolve", "content": "go"}), &cancel)
			.await
			.expect("resolve");
		assert!(!resolved.ok, "stale resolve must fail");
		assert_eq!(
			actor.workspace.read_text("src/main.rs", None, None).await.expect("read back"),
			"changed()\n"
		);
		let rejected = actor
			.execute_tool("write", &json!({"path": "xd://reject", "content": "stale"}), &cancel)
			.await
			.expect("reject");
		assert!(rejected.ok);
	}

	#[test]
	fn numbered_diff_limits_context_and_reports_first_changed_line() {
		let (diff, first) = numbered_diff("a\nb\nc\nd\ne\nf\ng\n", "a\nb\nC\nd\ne\nf\ng\n");
		assert_eq!(diff, " 1|a\n 2|b\n-3|c\n+3|C\n 4|d\n 5|e");
		assert_eq!(first, Some(3));
		// Deletion-only: firstChangedLine is the new-file position.
		let (diff, first) = numbered_diff("a\nb\nc\n", "a\nc\n");
		assert_eq!(diff, " 1|a\n-2|b\n 3|c");
		assert_eq!(first, Some(2));
		assert_eq!(numbered_diff("a\n", "a\n"), (String::new(), None));
	}

	#[tokio::test]
	async fn execute_edit_attaches_numbered_diff_details() {
		let mut actor = test_actor(&[]);
		let (_tx, cancel) = watch::channel(false);
		actor
			.workspace
			.write_text("src/a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n")
			.await
			.expect("seed");
		let edited = actor
			.execute_tool(
				"edit",
				&json!({"path": "src/a.txt", "old": "three", "new": "THREE"}),
				&cancel,
			)
			.await
			.expect("edit executes");
		assert!(edited.ok, "edit must succeed: {:?}", edited.error);
		assert!(edited.edit_context_before.is_some(), "edit_context back-compat kept");
		let details = edited.details.expect("edit details");
		assert_eq!(details["path"], json!("src/a.txt"));
		assert_eq!(details["diff"], json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five"));
		assert_eq!(details["firstChangedLine"], json!(3));
	}

	#[tokio::test]
	async fn execute_write_overwrite_attaches_numbered_diff_details() {
		let mut actor = test_actor(&[]);
		let (_tx, cancel) = watch::channel(false);
		actor
			.workspace
			.write_text("src/a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n")
			.await
			.expect("seed");
		let written = actor
			.execute_tool(
				"write",
				&json!({"path": "src/a.txt", "content": "one\ntwo\nTHREE\nfour\nfive\nsix\n"}),
				&cancel,
			)
			.await
			.expect("write executes");
		assert!(written.ok, "write must succeed: {:?}", written.error);
		let details = written.details.expect("overwrite details");
		assert_eq!(details["path"], json!("src/a.txt"));
		assert_eq!(
			details["diff"],
			json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five")
		);
		assert_eq!(details["firstChangedLine"], json!(3));
	}

	#[tokio::test]
	async fn execute_write_create_has_no_diff_details() {
		let mut actor = test_actor(&[]);
		let (_tx, cancel) = watch::channel(false);
		let written = actor
			.execute_tool(
				"write",
				&json!({"path": "src/new.txt", "content": "hello\n"}),
				&cancel,
			)
			.await
			.expect("write executes");
		assert!(written.ok, "write must succeed: {:?}", written.error);
		assert!(
			written.details.is_none(),
			"create keeps the plain ok result (no pre content to diff): {:?}",
			written.details
		);
		assert_eq!(
			actor.workspace.read_text("src/new.txt", None, None).await.expect("read back"),
			"hello\n"
		);
	}

	/// Workspace double that fails the second read of each path, so the
	/// edit arm's post-edit re-read errors while its pre-read succeeds.
	struct FailSecondReadWorkspace {
		inner: MemoryWorkspace,
		reads: Mutex<HashMap<String, usize>>,
	}

	#[async_trait::async_trait]
	impl Workspace for FailSecondReadWorkspace {
		async fn read_text(
			&self,
			path: &str,
			offset: Option<usize>,
			limit: Option<usize>,
		) -> Result<String> {
			let count = {
				let mut reads = self.reads.lock().expect("reads");
				let count = reads.entry(path.to_string()).or_insert(0);
				*count += 1;
				*count
			};
			if count == 2 {
				return Err(ApiError::internal("injected post-edit read failure"));
			}
			self.inner.read_text(path, offset, limit).await
		}

		async fn write_text(&self, path: &str, content: &str) -> Result<()> {
			self.inner.write_text(path, content).await
		}

		async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()> {
			self.inner.edit_text(path, old, new).await
		}
	}

	#[tokio::test]
	async fn execute_edit_attaches_diff_when_post_read_fails() {
		let mut actor = test_actor(&[]);
		let (_tx, cancel) = watch::channel(false);
		let mut files = HashMap::new();
		files.insert(
			"src/a.txt".to_string(),
			"one\ntwo\nthree\nfour\nfive\nsix\n".to_string(),
		);
		actor.workspace = Arc::new(FailSecondReadWorkspace {
			inner: MemoryWorkspace {
				files: Mutex::new(files),
				external: Vec::new(),
				write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			},
			reads: Mutex::new(HashMap::new()),
		});
		let edited = actor
			.execute_tool(
				"edit",
				&json!({"path": "src/a.txt", "old": "three", "new": "THREE"}),
				&cancel,
			)
			.await
			.expect("edit executes");
		assert!(edited.ok, "edit must succeed: {:?}", edited.error);
		let details = edited.details.expect("edit details despite failed re-read");
		assert_eq!(
			details["diff"],
			json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five")
		);
		assert_eq!(details["firstChangedLine"], json!(3));
	}

	#[tokio::test]
	async fn execute_edit_failure_has_no_diff_details() {
		let mut actor = test_actor(&[]);
		let (_tx, cancel) = watch::channel(false);
		actor.workspace.write_text("src/a.txt", "one\n").await.expect("seed");
		// Not-found `old`: the tool errors before any details are built, so
		// no ToolExecution (and no details.diff) is produced; the live
		// execute_call path converts this to a failed result with details None.
		let missing_old = actor
			.execute_tool("edit", &json!({"path": "src/a.txt", "old": "absent", "new": "x"}), &cancel)
			.await;
		assert!(missing_old.is_err(), "not-found old must fail without diff details");
		let missing_file = actor
			.execute_tool("edit", &json!({"path": "src/nope.txt", "old": "one", "new": "x"}), &cancel)
			.await;
		assert!(missing_file.is_err(), "missing file must fail without diff details");
	}

	#[tokio::test]
	async fn ast_edit_stage_and_resolve_attach_numbered_diff_details() {
		let mut actor = test_actor(&[("src/main.rs", "fn main() { foo(1); }\nsecond\n")]);
		let (_tx, cancel) = watch::channel(false);
		actor
			.workspace
			.write_text("src/main.rs", "fn main() { foo(1); }\nsecond\n")
			.await
			.expect("seed");
		let preview = actor
			.execute_tool(
				"ast_edit",
				&json!({"ops": [{"pat": "foo(1)", "out": "bar(1)"}], "paths": ["src/main.rs"]}),
				&cancel,
			)
			.await
			.expect("ast_edit executes");
		assert!(preview.ok, "preview must succeed: {:?}", preview.error);
		let expected = "src/main.rs\n-1|fn main() { foo(1); }\n+1|fn main() { bar(1); }\n 2|second";
		let preview_details = preview.details.expect("preview details");
		assert_eq!(preview_details["diff"], json!(expected));
		assert_eq!(preview_details["totalReplacements"], json!(1));
		assert_eq!(preview_details["filesTouched"], json!(1));
		let applied = actor
			.execute_tool("write", &json!({"path": "xd://resolve", "content": "looks good"}), &cancel)
			.await
			.expect("resolve executes");
		assert!(applied.ok, "resolve must succeed: {:?}", applied.error);
		let applied_details = applied.details.expect("resolve details");
		assert_eq!(applied_details["diff"], json!(expected));
		assert_eq!(applied_details["applied"], json!(["src/main.rs"]));
	}

	#[test]
	fn tool_result_data_without_details_still_deserializes() {
		let legacy: crate::domain::ToolResultData =
			serde_json::from_str(r#"{"call_id":"c1","ok":true,"content":"x","truncated":false}"#)
				.expect("legacy tool result");
		assert_eq!(legacy.details, None);
	}
}
