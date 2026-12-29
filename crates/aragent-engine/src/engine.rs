use std::{
	collections::{HashMap, HashSet},
	future::Future,
	pin::Pin,
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

pub use crate::compaction::{COMPACTION_KEEP_RECENT_TOKENS, COMPACTION_THRESHOLD_PERCENT};
pub(crate) use crate::tool_scheduler::ToolProgressBuffer;
use crate::{
	args::*,
	context_build::*,
	diff::*,
	domain::{
		AgentEvent, ApiError, AskAnswer, AskOption, AskQuestion, AssistantMessageData, ContextUsage,
		ErrorCode, EventKind, HistoryEntry, JournalEvent, Message, MessageRole, ModelDelta,
		ModelRequest, ModelUsage, Result, SessionSnapshot, ToolCall, ToolResultData,
		TurnFinishedData, TurnStatus, UserMessageData, now_ms, unique_id, validate_session_id,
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
		SkillUrlHandler, SnapshotStore, ToolConcurrency, ToolExecution, ToolLimits,
		UnavailableArtifactStore, UnavailableAskPort, UnavailableGitPort, UnavailableMemoryPort,
		UnavailableWebFetchPort, UnavailableWebSearchPort, ValidatedCall, WebFetchPort,
		WebSearchPort, WebSearchRequest, Workspace, WorkspaceBundle, WorkspaceResolver,
		apply_history_event, ensure_known_tool, evict_oldest_prompt_records,
		history_snapshot_from_events, is_cancelled, sanitize_history_entries, stable_text_hash,
		todo_phases_from_events,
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
	tools::{StagingStore, parse_ask_questions, prepare_call, shared_registry},
	turn_loop::{AssistantOutcome, AttemptOutcome, BatchOutcome, TurnState},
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
	/// run (Wave 2 A11): hosts pick by footprint tier (2 on low-RAM
	/// devices, 4 on high-RAM). Clamped to 1..=8 at use.
	pub max_concurrent_read_only_tools: usize,
}

impl Default for EngineConfig {
	fn default() -> Self {
		Self {
			max_steps: 50,
			stream_retries: 2,
			max_output_bytes: 262_144,
			max_text_bytes: 1_048_576,
			default_workspace: "default".to_string(),
			system_prompt: "You are a coding agent. Use the provided tools to inspect and modify \
			                files inside the workspace; never invent tool results."
				.to_string(),
			append_system_prompt: None,
			context_files: true,
			compaction_threshold_percent: COMPACTION_THRESHOLD_PERCENT,
			compaction_keep_recent_tokens: COMPACTION_KEEP_RECENT_TOKENS,
			edit_mode: EditMode::Replace,
			enforce_seen_lines: false,
			snapshot_cap_bytes: DEFAULT_SNAPSHOT_CAP_BYTES,
			max_concurrent_read_only_tools: MAX_CONCURRENT_READ_ONLY_TOOLS,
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

const SHUTDOWN_TURN_GRACE: Duration = Duration::from_secs(1);

/// Upper bound for one `session.status` actor probe (channel send +
/// reply await). The actor answers `Status` promptly from both its
/// idle loop and its mid-turn select, so this fires only on a wedged
/// actor; bounding it keeps the RPC — and the Android Binder call
/// carrying it — finite. The timeout shape (matched, not active) is
/// inconclusive for callers, never an idle confirmation.
const SESSION_STATUS_TIMEOUT: Duration = Duration::from_secs(2);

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

fn signal_cancel(cancel_slot: &CancelSlot) {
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
	running: bool,
	turn_id: Option<String>,
}

/// One bounded `session.status` probe against a matched actor:
/// `Some(view)` only when the actor answered within `timeout`.
/// Send failure, a dropped reply, and timeout all collapse to
/// `None`, which the caller maps to matched-but-not-active — never
/// a falsely active/idle answer.
async fn status_view_with_timeout(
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

/// One active session actor. It is the only owner of the writable journal
/// writer, so switching or deleting a session deterministically releases the
/// sidecar lock.
pub(crate) struct SessionActor {
	pub(crate) session_id: String,
	writer: Box<dyn SessionWriter>,
	/// Stored history entries: message plus journal seq and linear
	/// `parent_seq` chain in one row (maintained by the single
	/// `apply_history_event` fold); compaction cuts and the journaled
	/// `compacted_until_seq` read `seq` off these entries.
	pub(crate) history: Vec<HistoryEntry>,
	/// Whether `history` already equals its sanitized form (see
	/// `ports::sanitize_history`): set at open/rewind (the snapshot fold
	/// is sanitized once in `new`/`apply_rewind`), cleared transiently
	/// by live appends that leave the history unpaired or duplicate a
	/// call id, and restored when the pending tool batch completes
	/// cleanly or by an in-place sanitize at the next request build.
	/// Clean histories skip the per-step full sanitize in `run_turn`.
	pub(crate) history_clean: bool,
	/// Shared mirror of `history` messages (order/content only, no
	/// seqs) handed to model requests as an `Arc` snapshot, so a
	/// normal step clones a refcount, never the messages. Synced
	/// lazily by `sync_history_messages` from
	/// `history_messages_stale_from`: the first index whose mirror
	/// entry may differ from `history` (prefix before it is exact);
	/// equal to `history.len()` when fully synced.
	pub(crate) history_messages: Arc<Vec<Message>>,
	pub(crate) history_messages_stale_from: usize,
	/// Calls of the latest assistant append whose tool results have not
	/// all been journaled yet. While nonzero the history tail is
	/// unpaired (results append one by one in `run_turn`); reaching
	/// zero via `ToolResult` appends may restore `history_clean`.
	pending_tool_calls: usize,
	/// Whether draining `pending_tool_calls` to zero restores
	/// `history_clean`: false when the batch started from a dirty
	/// history, a batch was already pending, a call id repeats one
	/// already in the history (or within the batch), or a user message
	/// landed mid-batch (breaking result contiguity).
	pending_batch_clean: bool,
	/// Every tool-call id present in `history` (sanitized forms after
	/// a sanitize pass, originals for live appends): O(1) duplicate
	/// detection on assistant appends. Entries drained by a
	/// compaction fold stay (a later reuse then just re-dirties the
	/// history and takes the sanitize path, never a wrong skip).
	seen_call_ids: HashSet<String>,
	/// Context load of the latest assistant reply (or of the latest
	/// compaction's summary+tail estimate), rebuilt on open. The
	/// compaction trigger reads its percent.
	pub(crate) last_context: Option<ContextUsage>,
	/// Single-flight guard: set for the whole summarize+journal span so
	/// a re-entrant trigger (stop boundary then loop top) cannot run a
	/// second compaction over the same crossing. The actor is
	/// sequential (`&mut self`), so this is belt-and-braces.
	pub(crate) compaction_in_flight: Arc<std::sync::atomic::AtomicBool>,
	/// Summarizer-error cooldown deadline: while `Some` and in the
	/// future, compaction triggers return without hitting the model.
	/// Set by compaction.rs on summarizer error/empty reply, cleared
	/// on success and on rewind (the discarded tail must not suppress
	/// compaction of the rewound history). Actor-owned (not keyed by
	/// session id) so concurrent actors never share a cooldown.
	pub(crate) compaction_cooldown_until: Option<Instant>,
	prompt_records: HashMap<String, PromptRecord>,
	pub(crate) model: Arc<dyn ModelGateway>,
	pub(crate) workspace: Arc<dyn Workspace>,
	pub(crate) workspace_name: String,
	pub(crate) shell: Arc<dyn Shell>,
	pub(crate) file_search: Arc<dyn FileSearch>,
	pub(crate) policy: Arc<dyn Policy>,
	pub(crate) approval: Arc<dyn ApprovalPort>,
	pub(crate) registry: Arc<crate::ports::ToolRegistry>,
	pub(crate) ask: Arc<dyn AskPort>,
	pub(crate) web_search: Arc<dyn WebSearchPort>,
	pub(crate) web_fetch: Arc<dyn WebFetchPort>,
	pub(crate) memory: Arc<dyn MemoryPort>,
	skills: Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>,
	/// Session-scoped spilled-output store (defaults to
	/// [`UnavailableArtifactStore`]; `session.open` replaces it).
	pub(crate) artifact_store: Arc<dyn ArtifactStore>,
	/// Internal URL router (defaults to empty; `session.open` replaces it).
	pub(crate) internal_urls: Arc<InternalUrlRouter>,
	pub(crate) eval_kernel: Option<Arc<dyn EvalKernelPort>>,
	/// Per-session hashline snapshot store (read-side provenance; byte
	/// cap from `EngineConfig::snapshot_cap_bytes`; cleared on rewind).
	pub(crate) snapshots: Arc<SnapshotStore>,
	/// Workspace-rooted git seam (defaults to [`UnavailableGitPort`];
	/// `session.open` replaces it with the bundle's port).
	pub(crate) git: Arc<dyn GitPort>,
	/// Staged ast_edit preview batches awaiting write xd://resolve|reject
	/// (session-scoped like the legacy PendingStore; newest applies first —
	/// legacy `crates/pi-agent/src/tools/pending.rs:267,291-295`). Owned
	/// behind the store's own mutex (D7 cap 4 + generation); re-initialized
	/// here per actor and cleared on rewind.
	pub(crate) staging_store: Arc<StagingStore>,
	/// Per-session hashline clipboard registers (named `CUT … @name`
	/// captures persist across calls; cleared on rewind with
	/// `staging_store`).
	pub(crate) hashline_registers: Arc<Mutex<std::collections::BTreeMap<String, Vec<String>>>>,
	pub(crate) sink: Arc<dyn EventSink>,
	pub(crate) config: EngineConfig,
	/// In-memory todo phases (crates/pi-agent/src/tools/todo.rs state machine,
	/// adapted): restored from durable todo tool results on open
	/// (`ports::todo_phases_from_events`), then kept in memory.
	pub(crate) todo_phases: Arc<Mutex<Vec<TodoPhase>>>,
	model_windows: Arc<std::sync::RwLock<HashMap<String, u64>>>,
	/// Rewind-target journal tracking (see [`RewindTracker`]): shared
	/// so the mid-turn loop can validate before cancelling while the
	/// turn future borrows `self`.
	rewind_tracker: Arc<Mutex<RewindTracker>>,
	pub(crate) cancel_slot: CancelSlot,
	pending_followups: Arc<std::sync::Mutex<std::collections::VecDeque<QueuedPrompt>>>,
	/// Rename requested mid-turn (last wins); answered immediately,
	/// journaled at the loop top after the turn finishes.
	pending_rename: Arc<std::sync::Mutex<Option<String>>>,
	/// Layered extension points snapshotted from `AppHost::set_hooks`
	/// when the actor is opened (same lifetime rule as `eval_kernel`).
	pub(crate) hooks: Arc<HookPipeline>,
}

impl SessionActor {
	fn new(
		session_id: String,
		writer: Box<dyn SessionWriter>,
		history: Vec<HistoryEntry>,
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
		cancel_slot: CancelSlot,
	) -> Self {
		// Sanitize-once at open: the journal fold (snapshot /
		// `apply_history_event`) stays journal-true, and the actor's
		// stored entries become the sanitized rows here, so later
		// steps only re-sanitize after a dirtying append.
		let history = sanitize_history_entries(&history);
		let seen_call_ids = Self::collect_call_ids(&history);
		let snapshots = Arc::new(SnapshotStore::with_capacity(config.snapshot_cap_bytes));
		let rewind_tracker = Arc::new(Mutex::new(RewindTracker {
			user_seqs:        history
				.iter()
				.filter(|entry| entry.message.role == MessageRole::User)
				.map(|entry| entry.seq)
				.collect(),
			last_journal_seq: history.iter().map(|entry| entry.seq).max().unwrap_or(0),
		}));
		Self {
			session_id,
			writer,
			history,
			history_clean: true,
			history_messages: Arc::new(Vec::new()),
			history_messages_stale_from: 0,
			pending_tool_calls: 0,
			pending_batch_clean: false,
			seen_call_ids,
			prompt_records,
			last_context,
			compaction_in_flight: Arc::new(std::sync::atomic::AtomicBool::new(false)),
			compaction_cooldown_until: None,
			model,
			workspace,
			workspace_name,
			shell,
			file_search,
			todo_phases: Arc::new(Mutex::new(todo_phases)),
			model_windows,
			policy,
			approval,
			registry: Arc::new(crate::tools::default_registry()),
			ask: Arc::new(UnavailableAskPort),
			web_search: Arc::new(UnavailableWebSearchPort),
			web_fetch: Arc::new(UnavailableWebFetchPort),
			memory: Arc::new(UnavailableMemoryPort),
			skills: Arc::new(std::sync::RwLock::new(crate::skills::SkillSnapshot::default())),
			artifact_store: Arc::new(UnavailableArtifactStore),
			internal_urls: Arc::new(InternalUrlRouter::new()),
			eval_kernel: None,
			snapshots,
			git: Arc::new(UnavailableGitPort),
			staging_store: Arc::new(StagingStore::new()),
			hashline_registers: Arc::new(Mutex::new(std::collections::BTreeMap::new())),
			sink,
			config,
			rewind_tracker,
			cancel_slot,
			pending_followups: Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new())),
			pending_rename: Arc::new(std::sync::Mutex::new(None)),
			hooks: Arc::new(HookPipeline::default()),
		}
	}

	fn collect_call_ids(history: &[HistoryEntry]) -> HashSet<String> {
		history
			.iter()
			.flat_map(|entry| entry.message.tool_calls.iter().map(|call| call.id.clone()))
			.collect()
	}

	/// Sanitize the stored entries in place and reset the
	/// clean-tracking state: used at the request build when live
	/// appends dirtied the history, and after a rewind fold.
	pub(crate) fn sanitize_in_place(&mut self) {
		self.history = sanitize_history_entries(&self.history);
		self.history_messages_stale_from = 0;
		self.history_clean = true;
		self.pending_tool_calls = 0;
		self.pending_batch_clean = false;
		self.seen_call_ids = Self::collect_call_ids(&self.history);
	}

	fn invalidate_history_messages(&mut self, from: usize) {
		self.history_messages_stale_from = self.history_messages_stale_from.min(from);
	}

	/// Brings the shared message mirror up to date with `history`,
	/// cloning only entries at or after the stale index (the new
	/// appends since the last build; everything after a sanitize,
	/// rewind, or compaction fold, which reset the index to 0).
	/// `Arc::make_mut` copies the vec only while an earlier request
	/// still shares the snapshot, keeping in-flight requests frozen.
	pub(crate) fn sync_history_messages(&mut self) {
		let from = self.history_messages_stale_from.min(self.history.len());
		if from == self.history.len() && self.history_messages.len() == self.history.len() {
			self.history_messages_stale_from = self.history.len();
			return;
		}
		let fresh: Vec<Message> = self.history[from..]
			.iter()
			.map(|entry| entry.message.clone())
			.collect();
		let messages = Arc::make_mut(&mut self.history_messages);
		messages.truncate(from);
		messages.extend(fresh);
		self.history_messages_stale_from = self.history.len();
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
				ActorCommand::Status { reply } => {
					let _ = reply.send(SessionStatusView { running: false, turn_id: None });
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
					// Adapted from legacy title_change append
					// (crates/aragent/src/rpc/session.rs:4015-4038, kept in place): the durable
					// entry replays in order, so the latest rename wins in listings.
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
				ActorCommand::Prompt { mut input, reply } => {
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
					if let Err(error) = validate_prompt(&mut input, self.config.max_text_bytes) {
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
						let prompt_id = input.prompt_id.clone();
						let text = input.text.clone();
						let attachments = input.attachments.clone();
						if !try_enqueue_followup(&self.pending_followups, QueuedPrompt {
							input,
							turn_id: queued_turn_id.clone(),
						}) {
							let _ = reply.send(Err(followup_queue_full_error()));
							continue;
						}
						self.prompt_records.insert(prompt_id, PromptRecord {
							text,
							turn_id: queued_turn_id.clone(),
							attachments,
							seq: None,
						});
						let _ = reply.send(Ok((queued_turn_id, None)));
						continue;
					}
					let turn_id = unique_id("t");
					let append = self
						.append_event(EventKind::UserMessage {
							turn_id: turn_id.clone(),
							data:    UserMessageData {
								text:        input.text.clone(),
								prompt_id:   Some(input.prompt_id.clone()),
								attachments: input.attachments.clone(),
							},
						})
						.await;
					let user_seq = match append {
						Ok(event) => event.seq,
						Err(error) => {
							let _ = reply.send(Err(error));
							continue;
						},
					};
					// prompt_records was updated by the fold inside
					// append_event -> apply_history (ports::apply_history_event).
					let (cancel_tx, cancel_rx) = watch::channel(false);
					*self.lock_cancel_slot() = Some(cancel_tx);
					let _ = reply.send(Ok((turn_id.clone(), Some(user_seq))));
					self.emit(AgentEvent::TurnStarted {
						session_id: self.session_id.clone(),
						turn_id:    turn_id.clone(),
					});
					let (outcome, shared_records, was_cancelled) = self
						.run_turn_interactive(&input, &turn_id, user_seq, cancel_rx, &mut rx)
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
						},
						TurnInterrupt::Rewind { seq, reply } => {
							*self.lock_cancel_slot() = None;
							let result = self.apply_rewind(seq).await;
							let _ = reply.send(result);
						},
						TurnInterrupt::Shutdown => {
							*self.lock_cancel_slot() = None;
							self.apply_pending_rename().await;
							break;
						},
					}
				},
			}
		}
	}

	fn pop_followup(&self) -> Option<QueuedPrompt> {
		self
			.pending_followups
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.pop_front()
	}

	/// User abort (OMP `clearQueue({forInterrupt})`,
	/// agent-session.ts:6834-6848): queued prompts are dropped, not executed as
	/// follow-ups, and their prompt_ids become retryable. Clients reconcile
	/// from `queue.list` after the cancelled finish (prompt_ids absent from the
	/// list were dropped) and restore those texts to the draft.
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
		*self
			.pending_rename
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = None;
		let folded = history_snapshot_from_events(&rewound.events);
		self.history = folded.entries;
		self.history_messages_stale_from = 0;
		self.prompt_records = folded.prompt_records;
		*self
			.todo_phases
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = todo_phases_from_events(&rewound.events)
			.into_iter()
			.filter_map(|value| serde_json::from_value(value).ok())
			.collect();
		// Drop pre-rewind context/pending state: the discarded tail
		// must not feed the next compaction cut. Surviving entries
		// keep their folded `parent_seq` chain (the fold stops at the
		// rewind target, so every parent points at a kept seq).
		self
			.rewind_tracker
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.rebuild(&rewound.events);
		// Re-sanitize the folded prefix once and reset clean-tracking
		// (pending batch of the discarded tail must not leak).
		self.sanitize_in_place();
		self.last_context = None;
		self
			.compaction_in_flight
			.store(false, std::sync::atomic::Ordering::SeqCst);
		self.hooks.reset_session(&self.session_id);
		self.compaction_cooldown_until = None;
		self.staging_store.clear();
		self
			.hashline_registers
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clear();
		self.snapshots.clear();
		Self::restore_rewind_checkpoint(&*self.git, &self.session_id, seq).await;
		self.emit(AgentEvent::SessionRewound {
			session_id: self.session_id.clone(),
			target_seq: seq,
			text:       rewound.text.clone(),
		});
		Ok(rewound.text)
	}

	/// Per-turn checkpoint hook: capture the worktree as it stands
	/// BEFORE `user_seq`'s turn runs, under
	/// `CheckpointRef::new(session_id, user_seq)`. Pinned seq
	/// convention: a checkpoint is keyed by the target turn's
	/// user-message journal seq and holds the state before that turn;
	/// `apply_rewind(user_seq)` restores the same ref. Best-effort:
	/// non-repo workspaces, reftable repos, hosts without git, or a
	/// backend failure leave the turn running without a checkpoint
	/// (absence must never fail the turn).
	async fn create_turn_checkpoint(git: &dyn GitPort, session_id: &str, user_seq: u64) {
		let checkpoint = CheckpointRef::new(session_id.to_owned(), user_seq);
		let _ = git.create_checkpoint(&checkpoint).await;
	}

	/// Best-effort rewind checkpoint hook: restore the workspace to the
	/// checkpoint recorded for the rewound turn. The journal truncation
	/// already committed, so a restore failure is logged (engine
	/// `tracing::warn!` idiom) and never turns rewind into an error.
	async fn restore_rewind_checkpoint(git: &dyn GitPort, session_id: &str, seq: u64) {
		let checkpoint = CheckpointRef::new(session_id.to_owned(), seq);
		if let Err(error) = git.restore_checkpoint(&checkpoint).await {
			tracing::warn!(
				ev = "rewind.checkpoint_restore_failed",
				sid = %session_id,
				seq = seq,
				error = %error,
			);
		}
	}

	async fn run_queued(
		&mut self,
		queued: &QueuedPrompt,
		rx: &mut mpsc::Receiver<ActorCommand>,
	) -> TurnInterrupt {
		let input = &queued.input;
		let turn_id = queued.turn_id.clone();
		let append = self
			.append_event(EventKind::UserMessage {
				turn_id: turn_id.clone(),
				data:    UserMessageData {
					text:        input.text.clone(),
					prompt_id:   Some(input.prompt_id.clone()),
					attachments: input.attachments.clone(),
				},
			})
			.await;
		let user_seq = match append {
			Ok(event) => event.seq,
			Err(error) => {
				// Mirror the idle prompt path: nothing was started, the
				// queued prompt is dropped with the journal error. The
				// client already holds Ok(turn_id) for this prompt, so
				// surface the failure as a failed turn finish (the journal
				// write itself just failed, hence the log line too).
				if self
					.prompt_records
					.get(&input.prompt_id)
					.is_some_and(|record| record.seq.is_none())
				{
					self.prompt_records.remove(&input.prompt_id);
				}
				tracing::error!(
					ev = "queued.user_message_journal_failed",
					turn_id = %turn_id,
					error = %error,
				);
				let _ = self
					.finish_turn(&turn_id, TurnStatus::Failed, Some(error), None)
					.await;
				return TurnInterrupt::Finished(Ok(()));
			},
		};
		let (cancel_tx, cancel_rx) = watch::channel(false);
		*self.lock_cancel_slot() = Some(cancel_tx);
		self.emit(AgentEvent::TurnStarted {
			session_id: self.session_id.clone(),
			turn_id:    turn_id.clone(),
		});
		let (outcome, shared_records, was_cancelled) = self
			.run_turn_interactive(input, &turn_id, user_seq, cancel_rx, rx)
			.await;
		*self.lock_cancel_slot() = None;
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
		user_seq: u64,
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
		let rewind_tracker = Arc::clone(&self.rewind_tracker);
		let records_for_turn = Arc::clone(&records);
		// Snapshot taken the moment the turn future completes (below):
		// a `turn.cancel` landing after the turn already finished must
		// not drop the queue (idle/finished turns are a no-op), while a
		// cancel of a genuinely running turn keeps today's drop.
		let cancel_snapshot = cancel.clone();
		let turn = self.run_turn(input, turn_id, user_seq, cancel, &records_for_turn);
		tokio::pin!(turn);
		loop {
			tokio::select! {
				result = &mut turn => {
					let was_cancelled = *cancel_snapshot.borrow();
					return (TurnInterrupt::Finished(result), records, was_cancelled);
				},
				command = rx.recv() => {
					match command {
						Some(ActorCommand::Prompt { mut input, reply }) => {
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
							if let Err(error) = validate_prompt(&mut input, max_text_bytes) {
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
							let prompt_id = input.prompt_id.clone();
							let text = input.text.clone();
							let attachments = input.attachments.clone();
							if !try_enqueue_followup(
								&followups,
								QueuedPrompt { input, turn_id: queued_turn_id },
							) {
								let _ = reply.send(Err(followup_queue_full_error()));
								continue;
							}
							records
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner)
								.insert(
									prompt_id,
									PromptRecord {
										text,
										turn_id: turn_id.to_string(),
										attachments,
										seq: None,
									},
								);
							let _ = reply.send(Ok((turn_id.to_string(), None)));
						},
						Some(ActorCommand::QueueList { reply }) => {
							let _ = reply.send(snapshot_queue(&followups));
						},
						Some(ActorCommand::Status { reply }) => {
							let _ = reply.send(SessionStatusView {
								running: true,
								turn_id: Some(turn_id.to_string()),
							});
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
							// Validate first: an invalid seq must not
							// abort the running turn. A valid seq cancels
							// the turn (abort-drop: the caller drops
							// queued prompts when applying the rewind),
							// winds it down within the shutdown grace,
							// then hands the truncation to the caller —
							// the turn future still borrows `self` here.
							let validation = {
								let tracker = rewind_tracker
									.lock()
									.unwrap_or_else(std::sync::PoisonError::into_inner);
								tracker.validate(seq)
							};
							if let Err(error) = validation {
								let _ = reply.send(Err(error));
								continue;
							}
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
		self
			.pending_rename
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.take()
	}

	fn stash_pending_rename(&self, title: String) {
		*self
			.pending_rename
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
			if self
				.append_event(EventKind::SessionRenamed { title: title.clone() })
				.await
				.is_err()
			{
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
		let mut locked = shared
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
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

	pub(crate) fn emit(&self, event: AgentEvent) {
		self.sink.emit(event);
	}

	/// Builds the `Shell` progress callback for one running call: each
	/// chunk appends to the shared buffer and, once the coalescing
	/// window has passed, emits one delta `tool.update`. The returned
	/// buffer is flushed by [`Self::flush_tool_progress`] after exec.
	pub(crate) fn tool_progress_callback(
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
	pub(crate) fn flush_tool_progress(
		&self,
		buffer: &Arc<Mutex<ToolProgressBuffer>>,
		call_id: &str,
	) {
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
		if let Ok(cache) = self.model_windows.read()
			&& let Some(window) = cache.get(model_id).copied()
		{
			return Some(window);
		}
		// Warmup path: a turn may stream (and the gateway may fetch
		// its model list for image capability) before any
		// `models.list` RPC populated the shared cache. Merge what
		// the gateway has learned so far, then re-check.
		let known = self.model.known_model_windows();
		if !known.contains_key(model_id) {
			return None;
		}
		if let Ok(mut cache) = self.model_windows.write() {
			for (id, window) in known {
				if window > 0 {
					cache.entry(id).or_insert(window);
				}
			}
		}
		self.model_windows.read().ok()?.get(model_id).copied()
	}

	fn context_for(&self, data: &AssistantMessageData) -> Option<ContextUsage> {
		// Synthetic rows carry folded multi-attempt usage, never a
		// single prompt: they must not drive context percent or the
		// compaction trigger.
		if data.synthetic {
			return None;
		}
		let usage = data
			.usage
			.as_ref()
			.filter(|usage| usage.has_token_counts())?;
		self.context_for_usage(usage, data.model.as_deref())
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

	pub(crate) async fn append_event(&mut self, kind: EventKind) -> Result<JournalEvent> {
		self.append_event_with_context(kind, None).await
	}

	/// `context_usage` is the responding attempt's own (pre-fold) usage
	/// for a regular assistant row whose journaled usage may also carry
	/// folded pending attempts: context percent describes that one
	/// request, exactly like OMP's last-assistant-message usage.
	pub(crate) async fn append_event_with_context(
		&mut self,
		kind: EventKind,
		context_usage: Option<ModelUsage>,
	) -> Result<JournalEvent> {
		let event = self.writer.append(kind).await?;
		self.apply_history(&event);
		let context = match &event.kind {
			EventKind::AssistantMessage { data, .. } => match &context_usage {
				Some(usage) if !data.synthetic => self.context_for_usage(usage, data.model.as_deref()),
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
		self
			.rewind_tracker
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.record(event);
		// Live incremental fold: delegates to the single ports.rs match
		// shared with bulk replay, so history/prompt_records cannot drift.
		let len_before = self.history.len();
		apply_history_event(&mut self.history, &mut self.prompt_records, event);
		// Mirror invalidation for the fold above: push kinds append
		// exactly one entry (prefix stays exact from `len_before`),
		// compaction rewrites the head (full resync), no-op kinds
		// leave both untouched, and any unexpected length change
		// falls back to a full resync.
		match &event.kind {
			EventKind::ContextCompacted { .. } => self.history_messages_stale_from = 0,
			EventKind::UserMessage { .. }
			| EventKind::TtsrInjection { .. }
			| EventKind::ToolResult { .. }
				if self.history.len() == len_before + 1 =>
			{
				self.invalidate_history_messages(len_before)
			},
			EventKind::AssistantMessage { data, .. }
				if !data.synthetic && self.history.len() == len_before + 1 =>
			{
				self.invalidate_history_messages(len_before)
			},
			_ => {
				if self.history.len() != len_before {
					self.history_messages_stale_from = 0;
				}
			},
		}
		// Clean-tracking for the sanitize-once request build. Every
		// live append funnels through here (`append_event_with_context`
		// is the sole journal writer); the kinds and their effect:
		// - UserMessage (idle prompt, queued follow-up, absorbed steer): a user row
		//   needs no pairing, so a clean history stays clean; mid-batch it breaks
		//   result contiguity, so a pending batch can then no longer complete cleanly.
		// - AssistantMessage, non-synthetic, no calls: stays clean unless blank
		//   (sanitize drops blank assistants).
		// - AssistantMessage with calls: transiently unpaired, so dirty until its
		//   results drain `pending_tool_calls`; cleanliness is restored only for a
		//   batch that started clean with no pending batch and no repeated call id
		//   (`seen_call_ids` covers history and within-batch repeats).
		// - ToolResult: drains the pending batch; with none pending it is an orphan
		//   sanitize would drop, so dirty. A batch left pending by an error/cancel `?`
		//   path never drains, so the next request build sanitizes.
		// - ContextCompacted: drains a prefix and heads the tail with a user summary
		//   row; a clean, batch-free history stays clean, a pending batch is
		//   invalidated by the cut.
		// - synthetic AssistantMessage / TurnFinished / SessionRenamed: the fold pushes
		//   nothing, tracking unchanged.
		match &event.kind {
			EventKind::UserMessage { .. } | EventKind::TtsrInjection { .. } => {
				if self.pending_tool_calls > 0 {
					self.pending_batch_clean = false;
				}
			},
			EventKind::AssistantMessage { data, .. } if !data.synthetic => {
				if data.tool_calls.is_empty() {
					if data.text.trim().is_empty() && data.reasoning.trim().is_empty() {
						self.history_clean = false;
					}
				} else {
					let mut batch_clean = self.history_clean && self.pending_tool_calls == 0;
					for call in &data.tool_calls {
						if !self.seen_call_ids.insert(call.id.clone()) {
							batch_clean = false;
						}
					}
					self.pending_batch_clean = batch_clean;
					self.pending_tool_calls = data.tool_calls.len();
					self.history_clean = false;
				}
			},
			EventKind::ToolResult { .. } => {
				if self.pending_tool_calls == 0 {
					self.history_clean = false;
					self.pending_batch_clean = false;
				} else {
					self.pending_tool_calls -= 1;
					if self.pending_tool_calls == 0 && self.pending_batch_clean {
						self.history_clean = true;
					}
				}
			},
			EventKind::ContextCompacted { .. } => {
				if self.pending_tool_calls > 0 {
					self.pending_tool_calls = 0;
					self.pending_batch_clean = false;
					self.history_clean = false;
				}
			},
			_ => {},
		}
	}

	fn emit_journal_event(&self, event: &JournalEvent, context: Option<ContextUsage>) {
		if let Some(live) = project_journal_event(&self.session_id, event, context) {
			self.emit(live);
		}
	}

	pub(crate) async fn finish_turn(
		&mut self,
		turn_id: &str,
		status: TurnStatus,
		error: Option<ApiError>,
		reason: Option<String>,
	) -> Result<()> {
		self.hooks.on_turn_end(&TurnEndEvent {
			session_id: &self.session_id,
			turn_id,
			status,
			error: error.as_ref(),
			reason: reason.as_deref(),
		});
		let stop_reason = reason.as_deref().unwrap_or(match status {
			TurnStatus::Completed => "completed",
			TurnStatus::Cancelled => "cancelled",
			TurnStatus::Failed => "failed",
		});
		tracing::info!(
			ev = "turn.stop",
			sid = %self.session_id,
			turn_id = %turn_id,
			status = ?status,
			stop_reason = %stop_reason,
			has_error = error.is_some(),
		);
		self
			.append_event(EventKind::TurnFinished {
				turn_id: turn_id.to_string(),
				data:    TurnFinishedData { status, error, reason },
			})
			.await
			.map(|_| ())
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
	pub(crate) async fn absorb_steers(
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
					data:    UserMessageData {
						text:        steer.input.text.clone(),
						prompt_id:   Some(steer.input.prompt_id.clone()),
						attachments: steer.input.attachments.clone(),
					},
				})
				.await;
			match append {
				Ok(event) => {
					let mut shared = shared_records
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner);
					shared.insert(steer.input.prompt_id.clone(), PromptRecord {
						text:        steer.input.text.clone(),
						turn_id:     turn_id.to_string(),
						attachments: steer.input.attachments.clone(),
						seq:         Some(event.seq),
					});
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
	pub(crate) fn has_pending_steer(&self) -> bool {
		!self
			.pending_followups
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.is_empty()
	}

	/// Usage a gateway attached to a failed attempt's error details as
	/// typed `{"usage": {...}}` JSON (router stream errors): billed
	/// tokens the provider already reported before the failure.
	pub(crate) fn usage_from_error_details(error: &ApiError) -> Option<ModelUsage> {
		let usage: ModelUsage =
			serde_json::from_value(error.details.as_ref()?.get("usage")?.clone()).ok()?;
		(usage.has_token_counts() || usage.cost.is_some() || usage.premium_requests.is_some())
			.then_some(usage)
	}

	/// Journals billed usage (and any reasoning) accumulated from
	/// empty attempts as a synthetic assistant row before a terminal
	/// failure, so journal folds count tokens the provider billed even
	/// though no actionable reply was produced. No-op when nothing was
	/// billed and no reasoning is carried.
	pub(crate) async fn journal_pending_attempt_usage(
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
				data:    AssistantMessageData {
					text:       String::new(),
					tool_calls: Vec::new(),
					reasoning:  reasoning.to_string(),
					usage:      usage.clone(),
					model:      Some(model.to_string()),
					synthetic:  true,
				},
			})
			.await
			.map(|_| ())
	}

	async fn run_turn(
		&mut self,
		input: &TurnPromptInput,
		turn_id: &str,
		user_seq: u64,
		cancel: CancelSignal,
		shared_records: &Arc<std::sync::Mutex<HashMap<String, PromptRecord>>>,
	) -> Result<()> {
		let mut state = TurnState::new(self.config.max_steps.max(1));
		tracing::info!(
			ev = "turn.start",
			sid = %self.session_id,
			turn_id = %turn_id,
			model = %input.model,
			max_steps = self.config.max_steps.max(1),
		);
		Self::create_turn_checkpoint(&*self.git, &self.session_id, user_seq).await;
		self.hooks.on_turn_start(&TurnStartEvent {
			session_id: &self.session_id,
			turn_id,
			model: &input.model,
		});
		// The initial context blocks are built from `input.model`: the
		// per-step `before_model_call` hook below can revise the model
		// for the request and its journaling, never retroactively for
		// these blocks.
		let skills_index = self
			.skills
			.read()
			.map_or_else(|_| String::new(), |snapshot| snapshot.render_index());
		// Reviewer F3: bounded memory index (empty when no store/fails).
		let memory_root = self.workspace.root().map(std::path::Path::to_path_buf);
		let memory_index = self
			.memory
			.index(memory_root.as_deref(), cancel.clone())
			.await
			.unwrap_or_default();
		let context_blocks = Self::build_context_blocks(
			Arc::clone(&self.workspace),
			&self.config,
			&self.workspace_name,
			&input.model,
			&cancel,
			&skills_index,
			&memory_index,
		)
		.await;
		let system_tokens: u64 = context_blocks
			.iter()
			.map(|block| u64::try_from(block.len() / 4).unwrap_or(u64::MAX))
			.sum();
		// Model of the most recent step after the `before_model_call`
		// hook (`input.model` until the first hook runs): journaling,
		// pending-usage folds, and compaction accounting all stamp
		// this, so a hook-revised model is what the journal records.
		let mut effective_model = input.model.clone();
		loop {
			if let Some(result) = self
				.turn_step_boundary(
					&mut state,
					&effective_model,
					turn_id,
					&cancel,
					shared_records,
					system_tokens,
				)
				.await?
			{
				return result;
			}
			// Sanitize-once gate (see `build_model_request`): re-sanitize
			// in place only after a dirtying append, before this step's
			// request syncs its shared history snapshot.
			if !self.history_clean {
				self.sanitize_in_place();
			}
			let mut request = self.build_model_request(
				&input.model,
				&context_blocks,
				input.thinking_level.as_deref(),
				input.max_output_tokens,
			);
			self.hooks.before_model_call(&mut BeforeModelCall {
				session_id: &self.session_id,
				turn_id,
				request: &mut request,
			});
			effective_model = request.model.clone();
			let outcome = Self::consume_attempt(
				Arc::clone(&self.model),
				Arc::clone(&self.sink),
				Arc::clone(&self.hooks),
				&self.session_id,
				self.config.stream_retries,
				turn_id,
				&cancel,
				&request,
				&mut state,
			)
			.await;
			// Release the shared snapshot before journalling mutates
			// the mirror, so the next sync stays copy-free (`make_mut`
			// clones only while a snapshot is still shared).
			drop(request);
			let receipt = match outcome {
				AttemptOutcome::Response(receipt) => receipt,
				AttemptOutcome::Cancelled => {
					return self
						.finish_cancelled(turn_id, &effective_model, &state)
						.await;
				},
				AttemptOutcome::Terminal { error } => {
					return self
						.finish_failed_pending(turn_id, &effective_model, &state, Some(error), None)
						.await;
				},
				AttemptOutcome::Ttsr { matches } => {
					if is_cancelled(&cancel) {
						return self
							.finish_cancelled(turn_id, &effective_model, &state)
							.await;
					}
					let rules: Vec<String> = matches.iter().map(|m| m.rule.clone()).collect();
					let injection = matches
						.iter()
						.map(|m| m.injection.as_str())
						.filter(|text| !text.is_empty())
						.collect::<Vec<_>>()
						.join("\n");
					tracing::warn!(
						ev = "ttsr.inject",
						sid = %self.session_id,
						turn_id = %turn_id,
						rules = ?rules,
					);
					self
						.append_event(EventKind::TtsrInjection {
							turn_id: turn_id.to_string(),
							rules,
							injection,
						})
						.await?;
					self.hooks.reset_buffer();
					state.refund_step();
					continue;
				},
			};
			match self
				.journal_assistant_response(
					receipt,
					&mut state,
					&effective_model,
					turn_id,
					&cancel,
					shared_records,
					system_tokens,
				)
				.await?
			{
				AssistantOutcome::Continue => continue,
				AssistantOutcome::Finished(result) => return result,
				AssistantOutcome::Tools { tool_calls, truncated } => {
					match self
						.run_tool_batch(
							turn_id,
							&effective_model,
							&cancel,
							&tool_calls,
							truncated,
							&state,
						)
						.await?
					{
						BatchOutcome::Continue => continue,
						BatchOutcome::Finished(result) => return result,
					}
				},
			}
		}
	}

	pub(crate) async fn append_tool_result(
		&mut self,
		turn_id: &str,
		call: &ToolCall,
		execution: &ToolExecution,
	) -> Result<()> {
		let mut execution = execution.clone();
		self.hooks.after_tool_call(&mut AfterToolCall {
			session_id: &self.session_id,
			turn_id,
			call_id: &call.id,
			tool: &call.name,
			arguments: &call.arguments,
			execution: &mut execution,
		});
		self.hooks.on_tool_result(&ToolResultEvent {
			session_id: &self.session_id,
			turn_id,
			call_id: &call.id,
			tool: &call.name,
			arguments: &call.arguments,
			execution: &execution,
		});
		tracing::info!(
			ev = "tool.result",
			turn_id = %turn_id,
			cid = %call.id,
			tool = %call.name,
			ok = execution.ok,
			duration_ms = execution.duration_ms.unwrap_or(0),
			truncated = execution.truncated,
		);
		self
			.append_event(EventKind::ToolResult {
				turn_id: turn_id.to_string(),
				data:    ToolResultData {
					call_id:             call.id.clone(),
					name:                Some(call.name.clone()),
					ok:                  execution.ok,
					content:             execution.content.clone(),
					error:               execution.error.clone(),
					truncated:           execution.truncated,
					edit_context_before: execution.edit_context_before.clone(),
					edit_context_after:  execution.edit_context_after.clone(),
					details:             execution.details.clone(),
					duration_ms:         execution.duration_ms,
				},
			})
			.await
			.map(|_| ())
	}
}

/// Wall-clock milliseconds elapsed since `started_at`, saturating at
/// `u64::MAX` (mirrors the `ModelUsage` duration idiom in `turn_loop`).
pub(crate) fn elapsed_ms(started_at: Instant) -> u64 {
	u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
}

// Borrowed/adapted from crates/aragent/src/rpc/session.rs:4008-4013 (legacy
// aragent, kept in place).
fn clean_title(name: &str) -> String {
	let cleaned = name.trim().replace(['\r', '\n'], " ");
	let truncated: String = cleaned.chars().take(200).collect();
	truncated.trim().to_string()
}
fn validate_prompt(input: &mut TurnPromptInput, max_text_bytes: usize) -> Result<()> {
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
pub(crate) fn is_shared_tool(name: &str) -> bool {
	matches!(
		shared_registry()
			.by_name(name)
			.map(|tool| tool.concurrency()),
		Some(ToolConcurrency::Shared)
	)
}

/// Depth-0 preparation preserving the historical error ordering:
/// unknown tool, then non-object arguments, then the tool's own
/// validation inside `prepare_call`. There is no internal `ast_edit`
/// `{op}` form to reject specially anymore — `op` fails `ast_edit`'s
/// closed-schema validation like any other unknown key, at every
/// depth; staged batches resolve via `write xd://resolve|reject`.
pub(crate) fn prepare_depth0_call(
	name: &str,
	args: &Value,
	config: &EngineConfig,
) -> Result<ValidatedCall> {
	ensure_known_tool(name)?;
	if !args.is_object() {
		return Err(ApiError::invalid_request("tool arguments must be an object"));
	}
	prepare_call(name, args, config.tool_limits())
}

/// Test-only shorthand for depth-0 argument validation (the
/// production paths prepare through `prepare_depth0_call` directly).
/// Stays in `engine`: its only callers are this module's tests, so it
/// does not move to `tool_scheduler`.
#[cfg(test)]
fn validate_tool_arguments(name: &str, args: &Value, config: &EngineConfig) -> Result<()> {
	prepare_depth0_call(name, args, config).map(|_| ())
}

/// Application service: owns session lifecycle and dispatches protocol
/// commands.
pub struct AppHost {
	store:              Arc<dyn SessionLog>,
	model:              Arc<dyn ModelGateway>,
	workspace:          Arc<dyn Workspace>,
	shell:              Arc<dyn Shell>,
	file_search:        Arc<dyn FileSearch>,
	policy:             Arc<dyn Policy>,
	approval:           Arc<dyn ApprovalPort>,
	ask:                Arc<dyn AskPort>,
	web_search:         Arc<dyn WebSearchPort>,
	web_fetch:          Arc<dyn WebFetchPort>,
	memory:             Mutex<Option<Arc<dyn MemoryPort>>>,
	skills:             Mutex<Option<Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>>>,
	artifact_store:     Mutex<Option<Arc<dyn ArtifactStore>>>,
	internal_urls:      Mutex<Option<Arc<InternalUrlRouter>>>,
	eval_kernel:        Mutex<Option<Arc<dyn EvalKernelPort>>>,
	git:                Mutex<Option<Arc<dyn GitPort>>>,
	workspace_resolver: Mutex<Option<Arc<dyn WorkspaceResolver>>>,
	sink:               Arc<dyn EventSink>,
	config:             EngineConfig,
	active:             tokio::sync::Mutex<Option<ActiveSession>>,
	prompt_gate:        tokio::sync::Mutex<()>,
	lifecycle_gate:     tokio::sync::Mutex<()>,
	model_windows:      Arc<std::sync::RwLock<HashMap<String, u64>>>,
	hooks:              Mutex<Arc<HookPipeline>>,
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
			Arc::new(UnavailableWebFetchPort),
			sink,
			config,
		)
	}

	/// `new` plus the slice-2 interactive/search/fetch ports. Hosts with no
	/// ask surface or no search/fetch adapter keep the unavailable defaults
	/// from `new` (ask reports cancelled, web_search/web_fetch unavailable).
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
		web_fetch: Arc<dyn WebFetchPort>,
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
			web_fetch,
			eval_kernel: Mutex::new(None),
			memory: Mutex::new(None),
			skills: Mutex::new(None),
			git: Mutex::new(None),
			artifact_store: Mutex::new(None),
			internal_urls: Mutex::new(None),
			workspace_resolver: Mutex::new(None),
			sink,
			config,
			active: tokio::sync::Mutex::new(None),
			prompt_gate: tokio::sync::Mutex::new(()),
			lifecycle_gate: tokio::sync::Mutex::new(()),
			model_windows: Arc::new(std::sync::RwLock::new(HashMap::new())),
			hooks: Mutex::new(Arc::new(HookPipeline::default())),
		})
	}

	/// Install (or replace) the layered hook pipeline. Actors opened
	/// afterwards snapshot the pipeline at `session.create`/`session.open`
	/// (same lifetime rule as `set_eval_kernel`); existing actors keep
	/// the pipeline they were opened with.
	pub fn set_hooks(&self, hooks: Arc<HookPipeline>) {
		*self
			.hooks
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = hooks;
	}

	fn hooks_snapshot(&self) -> Arc<HookPipeline> {
		self
			.hooks
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
	}

	/// Install (or clear) the host eval-kernel port used by the `eval`
	/// tool. Hosts call this once after construction; actors opened
	/// afterwards snapshot the port into their tool contexts.
	pub fn set_eval_kernel(&self, port: Option<Arc<dyn EvalKernelPort>>) {
		*self
			.eval_kernel
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = port;
	}

	fn eval_kernel_port(&self) -> Option<Arc<dyn EvalKernelPort>> {
		self
			.eval_kernel
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
	}

	/// Install (or clear) the fallback git port used when a session is
	/// opened without a workspace resolver/bundle. Hosts call this once
	/// after construction (the bridge seeds it from the initial
	/// `WorkspaceBundle`); actors opened afterwards snapshot the port.
	pub fn set_git(&self, port: Option<Arc<dyn GitPort>>) {
		*self.git.lock().unwrap_or_else(|poison| poison.into_inner()) = port;
	}

	fn git_port(&self) -> Arc<dyn GitPort> {
		let configured = self
			.git
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone();
		configured.unwrap_or_else(|| Arc::new(UnavailableGitPort))
	}

	pub fn set_memory(&self, port: Arc<dyn MemoryPort>) {
		*self
			.memory
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = Some(port);
	}

	fn memory_port(&self) -> Arc<dyn MemoryPort> {
		self
			.memory
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
			.unwrap_or_else(|| Arc::new(UnavailableMemoryPort))
	}

	/// Install the session-skill snapshot handle (host-discovered; actors
	/// opened afterwards share the handle so a host refresh is visible on
	/// the next turn).
	pub fn set_skills(&self, skills: Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>) {
		*self
			.skills
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = Some(skills);
	}

	fn skills_snapshot(&self) -> Arc<std::sync::RwLock<crate::skills::SkillSnapshot>> {
		self
			.skills
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
			.unwrap_or_else(|| {
				Arc::new(std::sync::RwLock::new(crate::skills::SkillSnapshot::default()))
			})
	}

	/// Install (or clear) the fallback artifact store used when a session is
	/// opened without a workspace resolver/bundle. Actors opened afterwards
	/// snapshot the port.
	pub fn set_artifact_store(&self, port: Option<Arc<dyn ArtifactStore>>) {
		*self
			.artifact_store
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = port;
	}

	fn artifact_store_port(&self) -> Arc<dyn ArtifactStore> {
		self
			.artifact_store
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
			.unwrap_or_else(|| Arc::new(UnavailableArtifactStore))
	}

	/// Install (or clear) the fallback internal URL router used when a session
	/// is opened without a workspace resolver/bundle.
	pub fn set_internal_urls(&self, router: Option<Arc<InternalUrlRouter>>) {
		*self
			.internal_urls
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = router;
	}

	fn internal_urls_port(&self) -> Arc<InternalUrlRouter> {
		self
			.internal_urls
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
			.unwrap_or_else(|| Arc::new(InternalUrlRouter::new()))
	}

	/// Install (or clear) the host workspace resolver. When present it
	/// supersedes the singleton ports (including `set_eval_kernel`):
	/// `session.create`/`session.open` build actors from resolved
	/// bundles, and delete/shutdown dispose through the resolver
	/// instead of the singleton eval kernel.
	pub fn set_workspace_resolver(&self, resolver: Option<Arc<dyn WorkspaceResolver>>) {
		*self
			.workspace_resolver
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = resolver;
	}

	fn workspace_resolver(&self) -> Option<Arc<dyn WorkspaceResolver>> {
		self
			.workspace_resolver
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
	}

	pub async fn execute(&self, method: &str, params: Value) -> Result<Value> {
		match method {
			"session.list" => {
				let sessions = self.store.list().await?;
				result_value(SessionListResult { sessions })
			},
			"session.create" => {
				let params: SessionCreateParams = parse_params(params)?;
				// Resolve before the lifecycle gate/close: a rejected
				// workspace must leave the active session untouched.
				// The header stores the bundle's canonical
				// `workspace_id`, never the requested string.
				let bundle = match self.workspace_resolver() {
					Some(resolver) => {
						let requested = params.workspace.as_deref().unwrap_or("");
						Some(resolver.resolve(requested).await?)
					},
					None => {
						let workspace = params
							.workspace
							.unwrap_or_else(|| self.config.default_workspace.clone());
						if workspace != self.config.default_workspace {
							return Err(ApiError::invalid_request("unsupported workspace"));
						}
						None
					},
				};
				let stored_workspace = match &bundle {
					Some(bundle) => bundle.workspace_id.clone(),
					None => self.config.default_workspace.clone(),
				};
				let _lifecycle = self.lifecycle_gate.lock().await;
				self.close_active().await;
				let session_id = unique_id("s");
				self.store.create(&session_id, &stored_workspace).await?;
				let snapshot = self.open_session_with_bundle(&session_id, bundle).await?;
				result_value(SessionResult { session: snapshot })
			},
			"session.open" => {
				let params: SessionOpenParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				self.close_active().await;
				let snapshot = self.open_session(&params.session_id).await?;
				result_value(SessionResult { session: snapshot })
			},
			"session.delete" => {
				let params: SessionDeleteParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				let was_active = self.close_active_if(&params.session_id).await;
				match self.store.delete(&params.session_id).await {
					Ok(()) => {
						// Dispose only on success: a failed delete that
						// restores the active actor must keep its kernel
						// (and the resolver cache entry) alive.
						if let Some(resolver) = self.workspace_resolver() {
							resolver.dispose_session(&params.session_id).await;
						} else if let Some(port) = self.eval_kernel_port() {
							port.dispose_session(&params.session_id).await;
						}
						result_value(SessionDeleteResult { deleted: true })
					},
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
				// Adapted from legacy set_session_name
				// (crates/aragent/src/rpc/session.rs:1910-1922, kept in place): an empty
				// cleaned title is rejected.
				let title = clean_title(&params.title);
				if title.is_empty() {
					return Err(ApiError::invalid_request("title must not be empty"));
				}
				let title = self.rename_session(&params.session_id, title).await?;
				result_value(SessionRenameResult { session_id: params.session_id, title })
			},
			"session.fork" => {
				let params: SessionForkParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				// Stop the source actor before copying its journal: the
				// actor owns the writer, so copying over a live (possibly
				// mid-turn) actor races its appends (legacy fork flushes,
				// copies, then switches:
				// crates/aragent/src/rpc/session.rs:1828-1830,1900). A
				// failed copy reopens the source (mirrors session.delete).
				let was_active = self.close_active_if(&params.session_id).await;
				let new_session_id = unique_id("s");
				if let Err(error) = self
					.store
					.fork(&params.session_id, &new_session_id, params.at_seq)
					.await
				{
					if was_active {
						let _ = self.open_session(&params.session_id).await;
					}
					return Err(error);
				}
				self.close_active().await;
				let snapshot = self.open_session(&new_session_id).await?;
				result_value(SessionResult { session: snapshot })
			},
			"session.rewind" => {
				let params: SessionRewindParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let text = self.rewind_session(&params.session_id, params.seq).await?;
				result_value(SessionRewindResult {
					session_id: params.session_id,
					seq: params.seq,
					text,
				})
			},
			"session.status" => {
				let params: SessionStatusParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				// Read-only probe: never closes/opens the actor and never
				// takes lifecycle_gate (which would block behind, e.g., a
				// fork closing this session). The result distinguishes
				// an idle *matched* actor from no-active/mismatch and
				// from a matched actor that failed to answer:
				// - `matched`: the requested id is the active session.
				// - `active`: that matched actor answered this probe.
				// Only `active && matched && !running` confirms an idle
				// matched actor; every other shape (no active session,
				// id mismatch, dead channel, wedged actor past
				// `SESSION_STATUS_TIMEOUT`) reads `running: false` but
				// must be treated as inconclusive by callers. The probe
				// itself is timeout-bounded so this RPC always returns.
				let tx = {
					let guard = self.active.lock().await;
					guard
						.as_ref()
						.filter(|active| active.session_id == params.session_id)
						.map(|active| active.tx.clone())
				};
				let Some(tx) = tx else {
					return result_value(SessionStatusResult {
						running: false,
						turn_id: None,
						active:  false,
						matched: false,
					});
				};
				match status_view_with_timeout(&tx, SESSION_STATUS_TIMEOUT).await {
					Some(status) => result_value(SessionStatusResult {
						running: status.running,
						turn_id: Some(status.turn_id),
						active:  true,
						matched: true,
					}),
					None => result_value(SessionStatusResult {
						running: false,
						turn_id: None,
						active:  false,
						matched: true,
					}),
				}
			},
			"turn.prompt" => {
				let params: TurnPromptParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let (turn_id, user_seq) = self.prompt(params).await?;
				result_value(TurnPromptResult { turn_id, seq: user_seq })
			},
			"turn.cancel" => {
				let params: TurnCancelParams = parse_params(params)?;
				self.cancel_active(params.session_id.as_deref()).await?;
				result_value(EmptyResult {})
			},
			"queue.list" => {
				let params: QueueListParams = parse_params(params)?;
				let queue = self.queue_list(params.session_id.as_deref()).await?;
				result_value(QueueListResult {
					queue: queue
						.into_iter()
						.map(|entry| QueueEntryResult {
							prompt_id:   entry.prompt_id,
							text:        entry.text,
							turn_id:     entry.turn_id,
							attachments: entry.attachments,
						})
						.collect(),
				})
			},
			"queue.drop" => {
				let params: QueueDropParams = parse_params(params)?;
				let dropped = self
					.queue_drop(params.session_id.as_deref(), &params.prompt_id)
					.await?;
				result_value(QueueDropResult { prompt_id: params.prompt_id, dropped })
			},
			"approval.respond" => {
				let params: ApprovalRespondParams = parse_params(params)?;
				self.approval.respond(&params.request_id, params.allow)?;
				result_value(EmptyResult {})
			},
			"ask.respond" => {
				let params: AskRespondParams = parse_params(params)?;
				self
					.ask
					.respond(&params.request_id, params.answers, params.cancelled)?;
				result_value(EmptyResult {})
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
				result_value(ModelsListResult { models })
			},
			other => Err(invalid_method(other)),
		}
	}

	pub async fn shutdown(&self) {
		let _lifecycle = self.lifecycle_gate.lock().await;
		self.close_active().await;
		// Retained eval kernels belong to sessions other than the
		// active one too; dispose them all or the processes outlive
		// the host.
		if let Some(resolver) = self.workspace_resolver() {
			resolver.dispose_all().await;
		} else if let Some(port) = self.eval_kernel_port() {
			port.dispose_all().await;
		}
	}

	/// Merge context windows the gateway learned from its own models
	/// fetches (e.g. during `stream`) into the shared cache. Used at
	/// session open so the restored context percent/compaction input
	/// is correct even when no `models.list` RPC ran yet.
	fn sync_model_windows_from_gateway(&self) {
		let known = self.model.known_model_windows();
		if known.is_empty() {
			return;
		}
		if let Ok(mut cache) = self.model_windows.write() {
			for (id, window) in known {
				if window > 0 {
					cache.entry(id).or_insert(window);
				}
			}
		}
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
					prompt_id:         params.prompt_id,
					text:              params.text,
					model:             params.model,
					attachments:       params.attachments,
					thinking_level:    params.thinking_level,
					max_output_tokens: params.max_output_tokens,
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
			// The actor owns the writer of the active session; a mid-turn rename is queued
			// by the actor and answered immediately (applied after the turn).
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
			if tx
				.send(ActorCommand::Rewind { seq, reply: reply_tx })
				.await
				.is_err()
			{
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
		if tx
			.send(ActorCommand::QueueList { reply: reply_tx })
			.await
			.is_err()
		{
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
		self.open_session_with_bundle(session_id, None).await
	}

	/// Open with an optional pre-resolved bundle (`session.create`
	/// resolves before the lifecycle gate so the canonical id can be
	/// stored). Without one, the bundle resolves from the stored header
	/// after the corrupt branch below — so a corrupt read-only open
	/// never touches the resolver, and a resolution failure there
	/// leaves no actor (the caller already closed the previous active
	/// session (close-then-fail is accepted). With no resolver, the
	/// singleton ports (plus `set_eval_kernel`/`set_git`) are used
	/// unchanged.
	async fn open_session_with_bundle(
		&self,
		session_id: &str,
		preset: Option<WorkspaceBundle>,
	) -> Result<SessionSnapshot> {
		let opened = self.store.open_writer(session_id).await?;
		let OpenedSession { header, events, writer, corrupt } = opened;
		// Single forward pass over the journal: history, interrupted
		// markers (suppressed at/below the fork boundary, where the cut
		// turn/call was unfinished by construction), turn summaries,
		// timeline, stats, todo phases, last model/usage/compaction,
		// and the replay watermark (pre-projection: the timeline
		// undercounts merged/synthetic rows).
		let crate::ports::OpenSessionFold {
			history: folded_history,
			interrupted_calls,
			interrupted_turns,
			turns,
			timeline,
			stats,
			todo_phases: todo_values,
			last_model,
			journal_watermark: (last_seq, last_event_ts),
			last_usage,
			last_compaction,
		} = crate::ports::fold_open_session(&events, header.forked_from_seq);
		let crate::ports::HistorySnapshot { entries: history, prompt_records } = folded_history;
		let last_usage_seq = last_usage.as_ref().map(|(_, _, seq)| *seq);
		self.sync_model_windows_from_gateway();
		let mut context = match last_usage {
			Some((usage, model_id, _seq)) => {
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
		let todo_phases: Vec<TodoPhase> = todo_values
			.into_iter()
			.filter_map(|value| serde_json::from_value(value).ok())
			.collect();
		let mut snapshot = SessionSnapshot {
			header,
			interrupted_calls,
			interrupted_turns,
			context,
			turns,
			stats: Some(stats),
			timeline,
			last_model,
			last_seq,
			last_event_ts,
			corrupt,
		};
		// UI-facing parcel budget: `session.open`/`session.fork` (and
		// create) replies carry this snapshot in one Binder reply, so
		// bound it here — the single construction site all three share.
		// The actor history below folds from journal events, untouched.
		snapshot.elide_to_parcel_budget();
		if corrupt {
			// Degraded read-only open: the snapshot folds from the valid
			// journal prefix; no actor is spawned (prompts find no active
			// session), the previous active session is closed.
			self.close_active().await;
			return Ok(snapshot);
		}
		let bundle = match preset {
			Some(bundle) => Some(bundle),
			None => match self.workspace_resolver() {
				Some(resolver) => Some(resolver.resolve_open(&snapshot.header.workspace).await?),
				None => None,
			},
		};
		let (
			workspace,
			workspace_name,
			shell,
			file_search,
			eval_kernel,
			git,
			artifact_store,
			internal_urls,
		) = match bundle {
			Some(bundle) => (
				bundle.workspace,
				bundle.workspace_id,
				bundle.shell,
				bundle.file_search,
				bundle.eval_kernel,
				bundle.git,
				bundle.artifact_store,
				bundle.internal_urls,
			),
			None => (
				self.workspace.clone(),
				snapshot.header.workspace.clone(),
				self.shell.clone(),
				self.file_search.clone(),
				self.eval_kernel_port(),
				self.git_port(),
				self.artifact_store_port(),
				self.internal_urls_port(),
			),
		};
		let (tx, rx) = mpsc::channel(16);
		let cancel_slot: CancelSlot = Arc::new(Mutex::new(None));
		let mut actor = SessionActor::new(
			session_id.to_string(),
			writer,
			history,
			prompt_records,
			actor_context,
			todo_phases,
			self.model.clone(),
			workspace,
			workspace_name,
			shell,
			file_search,
			self.policy.clone(),
			self.approval.clone(),
			self.sink.clone(),
			self.config.clone(),
			self.model_windows.clone(),
			cancel_slot.clone(),
		);
		actor.ask = self.ask.clone();
		actor.web_search = self.web_search.clone();
		actor.web_fetch = self.web_fetch.clone();
		actor.memory = self.memory_port();
		actor.skills = self.skills_snapshot();
		actor.artifact_store = artifact_store;
		// Reviewer F2: mount the built-in skill handler so `skill://`
		// reads resolve through the same snapshot handle the actor sees.
		let _ = internal_urls
			.mount_builtin(Arc::new(SkillUrlHandler::new(Arc::clone(&actor.skills)))
				as Arc<dyn InternalUrlHandler>);
		// Review F3: the no-resolver fallback also needs the artifact
		// handler mounted onto the (possibly fresh empty) router —
		// read gates on handler presence before touching the store, so
		// set_artifact_store alone would leave spill refs unreadable.
		// A host-provided bundle router already carries its handler.
		if internal_urls.get_handler(ARTIFACT_SCHEME).is_none() {
			let _ = internal_urls
				.mount_builtin(Arc::new(ArtifactUrlHandler::new(Arc::clone(&actor.artifact_store)))
					as Arc<dyn InternalUrlHandler>);
		}
		actor.internal_urls = internal_urls;
		actor.eval_kernel = eval_kernel;
		actor.git = git;
		actor.hooks = self.hooks_snapshot();
		actor
			.rewind_tracker
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.rebuild(&events);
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
		}),
		EventKind::TurnFinished { turn_id, data } => Some(AgentEvent::TurnFinished {
			session_id: session_id.to_string(),
			seq:        event.seq,
			ts:         event.ts,
			turn_id:    turn_id.clone(),
			status:     data.status,
			error:      data.error.clone(),
			reason:     data.reason.clone(),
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
mod tests;
