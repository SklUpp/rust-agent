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
	edit_core::{EditMode, EditSettings},
	hooks::{
		AfterToolCall, BeforeModelCall, BeforeToolCall, HookDecision, HookPipeline, ToolResultEvent,
		TurnEndEvent, TurnStartEvent,
	},
	policy::PolicyAction,
	ports::{
		ARTIFACT_SCHEME, ApprovalDecision, ApprovalPort, ApprovalPrompt, ArtifactStore,
		ArtifactUrlHandler, AskOutcome, AskPort, AskPrompt, CancelSignal, CheckpointRef,
		DEFAULT_SNAPSHOT_CAP_BYTES, DeltaCallback, EvalKernelPort, EventSink, FileSearch, GitPort,
		GrepRequest, InternalUrlHandler, InternalUrlRouter, MAX_NESTED_DEPTH, MemoryPort,
		ModelGateway, OpenedSession, Policy, PromptRecord, SessionLog, SessionWriter, Shell,
		ShellProgressCallback, SkillUrlHandler, SnapshotStore, ToolConcurrency, ToolContext,
		ToolExecution, ToolInvoker, ToolLimits, ToolProgress, UnavailableArtifactStore,
		UnavailableAskPort, UnavailableGitPort, UnavailableMemoryPort, UnavailableWebFetchPort,
		UnavailableWebSearchPort, ValidatedCall, WebFetchPort, WebSearchPort, WebSearchRequest,
		Workspace, WorkspaceBundle, WorkspaceResolver, apply_history_event, ensure_known_tool,
		evict_oldest_prompt_records, history_snapshot_from_events, is_cancelled,
		sanitize_history_entries, stable_text_hash, todo_phases_from_events, wait_cancelled,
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
	tools::{
		StagingStore, execute_todo_with_state, parse_ask_questions, prepare_call, shared_registry,
	},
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

type CancelSlot = Arc<Mutex<Option<watch::Sender<bool>>>>;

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
struct SessionStatusView {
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

enum ActorCommand {
	Prompt { input: TurnPromptInput, reply: oneshot::Sender<Result<(String, Option<u64>)>> },
	Rename { title: String, reply: oneshot::Sender<Result<()>> },
	QueueList { reply: oneshot::Sender<Vec<QueuedPromptView>> },
	QueueDrop { prompt_id: String, reply: oneshot::Sender<bool> },
	Status { reply: oneshot::Sender<SessionStatusView> },
	Rewind { seq: u64, reply: oneshot::Sender<Result<String>> },
	Shutdown { reply: oneshot::Sender<()> },
}

/// Wire view of one queued prompt (`queue.list`): the pre-generated
/// follow-up turn id — a steer absorbed mid-turn is journaled under the
/// running turn instead, so `turn_id` here is delivery-pending, not final.
#[derive(Debug, Clone)]
struct QueuedPromptView {
	prompt_id:   String,
	text:        String,
	turn_id:     String,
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
			prompt_id:   queued.input.prompt_id.clone(),
			text:        queued.input.text.clone(),
			turn_id:     queued.turn_id.clone(),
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

/// Enqueues a newly submitted steer/follow-up unless the queue is at
/// [`MAX_PENDING_FOLLOWUPS`]. Returns `false` when the newest prompt
/// must be dropped; the caller then rejects it and records no
/// idempotency record, so its `prompt_id` stays retryable (mirrors
/// `drop_queued` semantics). `absorb_steers`' `push_front` requeue is
/// restoration of already-accepted prompts (drained batch ≤ cap, plus
/// arrivals during the drain ≤ cap), not a new submission, and is
/// intentionally not routed through this cap.
fn try_enqueue_followup(
	queue: &Mutex<std::collections::VecDeque<QueuedPrompt>>,
	queued: QueuedPrompt,
) -> bool {
	let mut locked = queue
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	if locked.len() >= MAX_PENDING_FOLLOWUPS {
		return false;
	}
	locked.push_back(queued);
	true
}

fn followup_queue_full_error() -> ApiError {
	ApiError::invalid_request(format!(
		"pending follow-up queue is full (max {MAX_PENDING_FOLLOWUPS}); prompt not queued, retry \
		 later"
	))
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
		seq:   u64,
		reply: oneshot::Sender<Result<String>>,
	},
}

struct TurnPromptInput {
	prompt_id:         String,
	text:              String,
	model:             String,
	attachments:       Vec<crate::domain::Attachment>,
	thinking_level:    Option<String>,
	max_output_tokens: Option<u64>,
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
	input:   TurnPromptInput,
	turn_id: String,
}

// PromptRecord is defined in ports.rs next to the fold that rebuilds it.

struct ActiveSession {
	session_id:  String,
	tx:          mpsc::Sender<ActorCommand>,
	join:        tokio::task::JoinHandle<()>,
	cancel_slot: CancelSlot,
}

/// Journal-seq tracking for rewind validation, behind a shared
/// handle so the mid-turn command loop can validate a rewind
/// target while the turn future holds `&mut self` (cloned before
/// the turn is created, like `pending_followups`).
#[derive(Default)]
struct RewindTracker {
	/// Seqs of every user message in the journal (survives
	/// compaction folds that drop `history` rows).
	user_seqs:        HashSet<u64>,
	/// Highest journal seq seen (every appended event, incl.
	/// non-message kinds): distinguishes "not found" from
	/// "not a user message" rewind targets.
	last_journal_seq: u64,
}

impl RewindTracker {
	fn record(&mut self, event: &JournalEvent) {
		self.last_journal_seq = self.last_journal_seq.max(event.seq);
		if matches!(event.kind, EventKind::UserMessage { .. }) {
			self.user_seqs.insert(event.seq);
		}
	}

	fn rebuild(&mut self, events: &[JournalEvent]) {
		self.user_seqs = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::UserMessage { .. } => Some(event.seq),
				_ => None,
			})
			.collect();
		self.last_journal_seq = events.last().map_or(0, |event| event.seq);
	}

	/// Validates a rewind target against the tracked journal seqs:
	/// a mid-turn rewind must reject an invalid seq before cancelling
	/// the running turn. Mirrors the `rewind_target` messages;
	/// `truncate_before` remains the authoritative check at apply time.
	fn validate(&self, seq: u64) -> Result<()> {
		if seq != 0 && self.user_seqs.contains(&seq) {
			return Ok(());
		}
		if seq != 0 && seq <= self.last_journal_seq {
			return Err(ApiError::new(
				ErrorCode::InvalidRequest,
				format!("seq {seq} is not a user message; rewind targets a user message"),
			));
		}
		Err(ApiError::new(
			ErrorCode::InvalidRequest,
			format!("seq {seq} not found in session journal (last seq {})", self.last_journal_seq),
		))
	}
}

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
	workspace: Arc<dyn Workspace>,
	pub(crate) workspace_name: String,
	shell: Arc<dyn Shell>,
	file_search: Arc<dyn FileSearch>,
	pub(crate) policy: Arc<dyn Policy>,
	pub(crate) approval: Arc<dyn ApprovalPort>,
	pub(crate) registry: Arc<crate::ports::ToolRegistry>,
	ask: Arc<dyn AskPort>,
	web_search: Arc<dyn WebSearchPort>,
	web_fetch: Arc<dyn WebFetchPort>,
	memory: Arc<dyn MemoryPort>,
	skills: Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>,
	/// Session-scoped spilled-output store (defaults to
	/// [`UnavailableArtifactStore`]; `session.open` replaces it).
	artifact_store: Arc<dyn ArtifactStore>,
	/// Internal URL router (defaults to empty; `session.open` replaces it).
	internal_urls: Arc<InternalUrlRouter>,
	eval_kernel: Option<Arc<dyn EvalKernelPort>>,
	/// Per-session hashline snapshot store (read-side provenance; byte
	/// cap from `EngineConfig::snapshot_cap_bytes`; cleared on rewind).
	snapshots: Arc<SnapshotStore>,
	/// Workspace-rooted git seam (defaults to [`UnavailableGitPort`];
	/// `session.open` replaces it with the bundle's port).
	git: Arc<dyn GitPort>,
	/// Staged ast_edit preview batches awaiting write xd://resolve|reject
	/// (session-scoped like the legacy PendingStore; newest applies first —
	/// legacy `crates/pi-agent/src/tools/pending.rs:267,291-295`). Owned
	/// behind the store's own mutex (D7 cap 4 + generation); re-initialized
	/// here per actor and cleared on rewind.
	staging_store: Arc<StagingStore>,
	/// Per-session hashline clipboard registers (named `CUT … @name`
	/// captures persist across calls; cleared on rewind with
	/// `staging_store`).
	hashline_registers: Arc<Mutex<std::collections::BTreeMap<String, Vec<String>>>>,
	pub(crate) sink: Arc<dyn EventSink>,
	pub(crate) config: EngineConfig,
	/// In-memory todo phases (crates/pi-agent/src/tools/todo.rs state machine,
	/// adapted): restored from durable todo tool results on open
	/// (`ports::todo_phases_from_events`), then kept in memory.
	todo_phases: Arc<Mutex<Vec<TodoPhase>>>,
	model_windows: Arc<std::sync::RwLock<HashMap<String, u64>>>,
	/// Rewind-target journal tracking (see [`RewindTracker`]): shared
	/// so the mid-turn loop can validate before cancelling while the
	/// turn future borrows `self`.
	rewind_tracker: Arc<Mutex<RewindTracker>>,
	cancel_slot: CancelSlot,
	pending_followups: Arc<std::sync::Mutex<std::collections::VecDeque<QueuedPrompt>>>,
	/// Rename requested mid-turn (last wins); answered immediately,
	/// journaled at the loop top after the turn finishes.
	pending_rename: Arc<std::sync::Mutex<Option<String>>>,
	/// Layered extension points snapshotted from `AppHost::set_hooks`
	/// when the actor is opened (same lifetime rule as `eval_kernel`).
	pub(crate) hooks: Arc<HookPipeline>,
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
			let decision = self.hooks.before_tool_call(&mut BeforeToolCall {
				session_id: &self.session_id,
				turn_id,
				call_id: &call.id,
				tool: &call.name,
				arguments: &mut arguments,
			});
			if let HookDecision::Block { reason } = decision {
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
			args_summary: summarize_tool(&call.name, &arguments),
			ts:           Some(now_ms()),
		});
		if call.id.trim().is_empty() {
			return Ok(ExecutedCall {
				execution: ToolExecution::failed(ApiError::invalid_request("missing tool call id")),
				arguments,
			});
		}
		if let Some(reason) = blocked_reason {
			return Ok(ExecutedCall {
				execution: ToolExecution::failed(ApiError::new(ErrorCode::Denied, reason)),
				arguments,
			});
		}
		let prepared = match prepare_depth0_call(&call.name, &arguments, &self.config) {
			Ok(prepared) => prepared,
			Err(error) => {
				tracing::warn!(
					ev = "tool.prepare_failed",
					turn_id = %turn_id,
					cid = %call.id,
					tool = %call.name,
					error_code = ?error.code,
				);
				return Ok(ExecutedCall { execution: ToolExecution::failed(error), arguments });
			},
		};
		let action =
			self
				.policy
				.evaluate_parsed(prepared.name(), prepared.parsed(), prepared.arguments());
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
				});
			},
			PolicyAction::Ask => {
				tracing::info!(
					ev = "policy.ask",
					turn_id = %turn_id,
					cid = %call.id,
					tool = %prepared.name(),
				);
				let execution = self
					.execute_after_approval(prepared, turn_id, call, cancel, cancelled)
					.await;
				return Ok(ExecutedCall { execution, arguments });
			},
			PolicyAction::Allow => {},
		}

		// Started already emitted above (after the mutator pass).
		let execution = self
			.run_prepared(prepared, cancel, turn_id, &call.id, cancelled)
			.await;
		Ok(ExecutedCall { execution, arguments })
	}

	/// Runs one prepared call after an interactive approval (`Ask`
	/// policy verdict): prompts through the approval port, then
	/// executes on `Allow`. Shared by the sequential path and the
	/// parallel-`Shared` pre-pass, where an `Ask` call executes
	/// sequentially in place instead of joining the concurrent run.
	pub(crate) async fn execute_after_approval(
		&mut self,
		prepared: ValidatedCall,
		turn_id: &str,
		call: &ToolCall,
		cancel: &CancelSignal,
		cancelled: &mut bool,
	) -> ToolExecution {
		let prompt = ApprovalPrompt {
			session_id: self.session_id.clone(),
			call_id:    call.id.clone(),
			tool:       prepared.name().to_string(),
			summary:    approval_prompt_text(prepared.name(), prepared.arguments()),
			arguments:  prepared.arguments().clone(),
		};
		let decision = self.approval.request(prompt, cancel.clone()).await;
		let decision_label = match &decision {
			ApprovalDecision::Allow => "allow",
			ApprovalDecision::Deny => "deny",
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
			ApprovalDecision::Allow => {
				self
					.run_prepared(prepared, cancel, turn_id, &call.id, cancelled)
					.await
			},
			ApprovalDecision::Deny => {
				ToolExecution::failed(ApiError::new(ErrorCode::Denied, "approval denied"))
			},
			ApprovalDecision::Cancelled => {
				*cancelled = true;
				ToolExecution::failed(ApiError::cancelled())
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
		let window = window.clamp(1, 8);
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
				ctx.parent_call_id = Some(call_id);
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
		);
		ctx.shell = Arc::clone(&self.shell);
		ctx.ask = Arc::clone(&self.ask);
		ctx.web_search = Arc::clone(&self.web_search);
		ctx.web_fetch = Arc::clone(&self.web_fetch);
		ctx.memory = Arc::clone(&self.memory);
		ctx.artifact_store = Arc::clone(&self.artifact_store);
		ctx.internal_urls = Arc::clone(&self.internal_urls);
		ctx.eval_kernel = self.eval_kernel.clone();
		ctx.snapshots = Arc::clone(&self.snapshots);
		ctx.git = Arc::clone(&self.git);
		ctx.todo_state = Arc::clone(&self.todo_phases);
		ctx.staging_store = Arc::clone(&self.staging_store);
		ctx.hashline_registers = Arc::clone(&self.hashline_registers);
		ctx.edit_settings = EditSettings {
			mode:               self.config.edit_mode,
			enforce_seen_lines: self.config.enforce_seen_lines,
		};
		ctx.session_id = self.session_id.clone();
		ctx.call_id = call_id.clone().filter(|id| !id.is_empty());
		ctx.parent_call_id = ctx.call_id.clone();
		ctx.cancel_slot = Some(Arc::clone(&self.cancel_slot));
		ctx.invoker = Arc::new(ActorToolInvoker {
			policy:   Arc::clone(&self.policy),
			approval: Arc::clone(&self.approval),
			hooks:    Arc::clone(&self.hooks),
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
	fn execute_todo(&self, args: &Value) -> ToolExecution {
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
	turn_id:  String,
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
				let decision = self.hooks.before_tool_call(&mut BeforeToolCall {
					session_id: &ctx.session_id,
					turn_id:    &self.turn_id,
					call_id:    &nested_call_id,
					tool:       name,
					arguments:  &mut args,
				});
				if let HookDecision::Block { reason } = decision {
					return Err(ApiError::new(ErrorCode::Denied, reason));
				}
			}
			let prepared = match prepare_call(name, &args, ctx.limits) {
				Ok(prepared) => prepared,
				Err(error) => {
					tracing::warn!(
						ev = "tool.prepare_failed",
						turn_id = %self.turn_id,
						cid = %nested_call_id,
						tool = %name,
						error_code = ?error.code,
					);
					return Err(error);
				},
			};
			match self
				.policy
				.evaluate_parsed(name, prepared.parsed(), prepared.arguments())
			{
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
					let prompt = ApprovalPrompt {
						session_id: ctx.session_id.clone(),
						call_id:    nested_call_id.clone(),
						tool:       name.to_string(),
						summary:    approval_prompt_text(name, prepared.arguments()),
						arguments:  prepared.arguments().clone(),
					};
					match self.approval.request(prompt, ctx.cancel.clone()).await {
						ApprovalDecision::Allow => {
							tracing::info!(
								ev = "approval.decision",
								turn_id = %self.turn_id,
								cid = %nested_call_id,
								tool = %name,
								decision = "allow",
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
			Ok(execution)
		})
	}
}

/// Wall-clock milliseconds elapsed since `started_at`, saturating at
/// `u64::MAX` (mirrors the `ModelUsage` duration idiom in `turn_loop`).
fn elapsed_ms(started_at: Instant) -> u64 {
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
mod tests {
	use std::sync::atomic::{AtomicBool, Ordering};

	use serde_json::json;

	use super::*;
	use crate::ports::{AstGrepOutput, GlobOutput, GrepOutput};

	#[test]
	fn followup_queue_cap_drops_newest_beyond_eight() {
		assert_eq!(MAX_PENDING_FOLLOWUPS, 8);
		let queue = Mutex::new(std::collections::VecDeque::new());
		let accepted: Vec<bool> = (0..10)
			.map(|index| {
				try_enqueue_followup(&queue, QueuedPrompt {
					input:   TurnPromptInput {
						prompt_id:         format!("p{index}"),
						text:              format!("text {index}"),
						model:             "m".to_string(),
						attachments:       Vec::new(),
						thinking_level:    None,
						max_output_tokens: None,
					},
					turn_id: format!("t{index}"),
				})
			})
			.collect();
		assert_eq!(accepted, vec![true, true, true, true, true, true, true, true, false, false]);
		let locked = queue.lock().expect("queue lock");
		let ids: Vec<&str> = locked
			.iter()
			.map(|queued| queued.input.prompt_id.as_str())
			.collect();
		assert_eq!(ids, vec!["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7"]);
	}
	#[test]
	fn validate_prompt_thinking_level_and_max_output_boundaries() {
		fn input(thinking_level: Option<String>, max_output_tokens: Option<u64>) -> TurnPromptInput {
			TurnPromptInput {
				prompt_id: "p1".to_string(),
				text: "hi".to_string(),
				model: "m".to_string(),
				attachments: Vec::new(),
				thinking_level,
				max_output_tokens,
			}
		}
		// `None`/`None` accepted (legacy frames); nonzero max accepted.
		let mut none_input = input(None, None);
		assert!(validate_prompt(&mut none_input, 1024).is_ok());
		assert_eq!(none_input.thinking_level, None);
		assert!(validate_prompt(&mut input(Some("high".to_string()), Some(1)), 1024).is_ok());
		// Trimmed form is what gets stored (and later sent).
		let mut padded = input(Some("  high  ".to_string()), Some(42));
		assert!(validate_prompt(&mut padded, 1024).is_ok());
		assert_eq!(padded.thinking_level.as_deref(), Some("high"));
		assert_eq!(padded.max_output_tokens, Some(42));
		// Empty / whitespace-only after trim rejected as invalid_request.
		for level in ["", "   ", "\t\n"] {
			let error = validate_prompt(&mut input(Some(level.to_string()), None), 1024)
				.expect_err("empty thinking_level must fail");
			assert_eq!(error.code, ErrorCode::InvalidRequest, "{level:?}: {error:?}");
		}
		// 64 chars accepted (char count, not bytes: 64 two-byte chars pass);
		// 65 chars rejected.
		assert!(validate_prompt(&mut input(Some("a".repeat(64)), None), 1024).is_ok());
		assert!(validate_prompt(&mut input(Some("\u{00e9}".repeat(64)), None), 1024).is_ok());
		let error = validate_prompt(&mut input(Some("a".repeat(65)), None), 1024)
			.expect_err("65-char thinking_level must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest, "{error:?}");
		// Control characters anywhere in the trimmed value rejected.
		for level in ["a\nb", "a\tb", "a\u{7}b", "a\u{1f}b"] {
			let error = validate_prompt(&mut input(Some(level.to_string()), None), 1024)
				.expect_err("control char in thinking_level must fail");
			assert_eq!(error.code, ErrorCode::InvalidRequest, "{level:?}: {error:?}");
		}
		// Zero max rejected; the rest of the prompt is unaffected.
		let error = validate_prompt(&mut input(None, Some(0)), 1024)
			.expect_err("zero max_output_tokens must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest, "{error:?}");
		assert!(validate_prompt(&mut input(None, Some(u64::MAX)), 1024).is_ok());
	}

	#[test]
	fn queued_prompt_preserves_per_prompt_model_fields() {
		let queue = Mutex::new(std::collections::VecDeque::new());
		let accepted = try_enqueue_followup(&queue, QueuedPrompt {
			input:   TurnPromptInput {
				prompt_id:         "p-steer".to_string(),
				text:              "second".to_string(),
				model:             "m2".to_string(),
				attachments:       Vec::new(),
				thinking_level:    Some("high".to_string()),
				max_output_tokens: Some(99),
			},
			turn_id: "t-steer".to_string(),
		});
		assert!(accepted);
		let mut locked = queue.lock().expect("queue lock");
		let queued = locked.pop_front().expect("queued prompt");
		assert_eq!(queued.input.thinking_level.as_deref(), Some("high"));
		assert_eq!(queued.input.max_output_tokens, Some(99));
		assert_eq!(queued.input.model, "m2");
	}
	#[test]
	fn tool_argument_validation_rejects_unknown_and_malformed_args() {
		let config = EngineConfig::default();
		assert!(validate_tool_arguments("read", &json!({"path": "a"}), &config).is_ok());
		assert!(validate_tool_arguments("read", &json!({}), &config).is_err());
		assert!(
			validate_tool_arguments("read", &json!({"path": "a", "unknown": true}), &config).is_err()
		);
		assert!(validate_tool_arguments("read", &json!({"path": "a", "limit": 0}), &config).is_err());
		assert!(
			validate_tool_arguments("read", &json!({"path": "a", "limit": 2.0}), &config).is_ok()
		);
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
			validate_tool_arguments("web_search", &json!({"query": "x", "recency": "hour"}), &config)
				.is_err()
		);
		assert!(
			validate_tool_arguments("web_search", &json!({"query": "x", "bogus": 1}), &config)
				.is_err()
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
		// Optionless (free-text) questions are valid since the
		// Post-Wave-2 ask hardening; duplicate question ids are not.
		assert!(
			validate_tool_arguments(
				"ask",
				&json!({"questions": [{"id": "q1", "question": "Pick?", "options": []}]}),
				&config
			)
			.is_ok()
		);
		assert!(
			validate_tool_arguments(
				"ask",
				&json!({"questions": [
					{"id": "q1", "question": "Pick?", "options": [{"label": "A"}]},
					{"id": "q1", "question": "Again?", "options": [{"label": "B"}]}
				]}),
				&config
			)
			.is_err()
		);
		assert!(
			validate_tool_arguments(
				"ast_edit",
				&json!({"ops": [{"pat": "a", "out": "b"}], "paths": ["src"]}),
				&config
			)
			.is_ok()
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
		assert!(
			validate_tool_arguments("todo", &json!({"op": "view", "items": []}), &config).is_ok()
		);
		assert!(
			validate_tool_arguments("todo", &json!({"op": "append", "items": []}), &config).is_err()
		);
		assert!(
			validate_tool_arguments(
				"eval",
				&json!({"language": "py", "code": "x", "timeout": 0}),
				&config
			)
			.is_ok()
		);
		// PR 2.3 D6: apply_patch canonical {input} + permanent
		// {patch} alias through the depth-0 dispatcher — exactly
		// one key (both, even equal, is an error), no unknowns,
		// size-capped; edit {input} validates syntactically (the
		// Hashline mode gate is an execute-time setting check).
		let patch = "*** Begin Patch\n*** Add File: a.txt\n+x\n*** End Patch";
		assert!(validate_tool_arguments("apply_patch", &json!({"input": patch}), &config).is_ok());
		assert!(validate_tool_arguments("apply_patch", &json!({"patch": patch}), &config).is_ok());
		assert!(
			validate_tool_arguments("apply_patch", &json!({"input": patch, "patch": patch}), &config)
				.is_err()
		);
		assert!(validate_tool_arguments("apply_patch", &json!({}), &config).is_err());
		assert!(
			validate_tool_arguments("apply_patch", &json!({"input": patch, "bogus": 1}), &config)
				.is_err()
		);
		assert!(
			validate_tool_arguments(
				"edit",
				&json!({"input": "[a.txt#AB12]\nPUT 1.=1:\n+x\n"}),
				&config
			)
			.is_ok()
		);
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
		assert_eq!(before.as_deref(), Some("one"));
		assert_eq!(after.as_deref(), Some("two"));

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

	use crate::{
		domain::{MessageRole, ModelInfo, ModelResponse, SessionHeader, SessionSummary},
		hooks::{GateHook, MutatorHook, ObserverHook, ToolGateEvent},
		ports::ShellOutput,
	};

	struct MemoryWriter {
		events: Arc<Mutex<Vec<JournalEvent>>>,
		seq:    u64,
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
					id:               header.session_id.clone(),
					created_at:       header.created_at,
					workspace:        header.workspace.clone(),
					title:            None,
					last_activity_at: None,
					file_size_bytes:  None,
					message_count:    None,
					model:            None,
					pinned:           false,
					archived:         false,
					fork_of:          None,
					last_turn_status: None,
					corrupt:          false,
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
		requests:  Arc<Mutex<Vec<Vec<Message>>>>,
	}

	#[async_trait::async_trait]
	impl ModelGateway for ScriptedModel {
		async fn stream(
			&self,
			request: ModelRequest<'_>,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			self
				.requests
				.lock()
				.expect("requests")
				.push(request.materialized_messages());
			Ok(self
				.responses
				.lock()
				.expect("responses")
				.pop_front()
				.unwrap_or(ModelResponse {
					text:          String::new(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				}))
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}

	#[derive(Default)]
	struct MemoryWorkspace {
		files:          Mutex<HashMap<String, String>>,
		external:       Vec<(String, String)>,
		write_failures: Arc<Mutex<std::collections::HashSet<String>>>,
		removed_files:  Arc<Mutex<Vec<String>>>,
	}

	#[async_trait::async_trait]
	impl Workspace for MemoryWorkspace {
		async fn read_text(
			&self,
			path: &str,
			offset: Option<i64>,
			limit: Option<usize>,
		) -> Result<String> {
			let text = self
				.files
				.lock()
				.expect("files")
				.get(path)
				.cloned()
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
			// Same 1-based window semantics as the production Android
			// workspace (shared helper): offset 1 = first line,
			// negative = tail, 0 / negative+limit / limit 0 = error.
			crate::ports::slice_read_text(&text, offset, limit)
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

		fn temp_dir(&self) -> Option<&std::path::Path> {
			Some(std::path::Path::new(".aragent-tmp"))
		}

		async fn remove_file(&self, rel: &str) -> Result<()> {
			self
				.removed_files
				.lock()
				.expect("removed")
				.push(rel.to_string());
			self.files.lock().expect("files").remove(rel);
			Ok(())
		}
	}

	#[tokio::test]
	async fn memory_workspace_matches_production_read_windows() {
		let mut files = HashMap::new();
		files.insert("lines.txt".to_string(), "a\r\n\r\nb\nc\n".to_string());
		let workspace = MemoryWorkspace {
			files:          Mutex::new(files),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::new(Mutex::new(Vec::new())),
		};
		// 1-based, byte-faithful (CRLF + trailing newline survive).
		assert_eq!(
			workspace
				.read_text("lines.txt", Some(1), None)
				.await
				.expect("offset 1"),
			"a\r\n\r\nb\nc\n"
		);
		assert_eq!(
			workspace
				.read_text("lines.txt", Some(2), Some(2))
				.await
				.expect("window"),
			"\r\nb\n"
		);
		// Negative without limit = tail; clamped to the whole file.
		assert_eq!(
			workspace
				.read_text("lines.txt", Some(-2), None)
				.await
				.expect("tail"),
			"b\nc\n"
		);
		assert_eq!(
			workspace
				.read_text("lines.txt", Some(-99), None)
				.await
				.expect("tail clamp"),
			"a\r\n\r\nb\nc\n"
		);
		// Invalid windows error instead of silently reinterpreting.
		for (offset, limit) in [(Some(0), None), (Some(-1), Some(1)), (Some(1), Some(0))] {
			assert!(
				workspace
					.read_text("lines.txt", offset, limit)
					.await
					.is_err(),
				"offset={offset:?} limit={limit:?}"
			);
		}
		// Beyond EOF mirrors the production message.
		assert_eq!(
			workspace
				.read_text("lines.txt", Some(5), None)
				.await
				.expect("beyond EOF"),
			"Line 5 is beyond end of file (4 lines total). Use :1 to read from the start, or :4 to \
			 read the last line."
		);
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
				stdout:    String::new(),
				stderr:    String::new(),
				exit_code: Some(0),
				truncated: false,
				timed_out: false,
				cancelled: false,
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
				stdout:    "hello".to_string(),
				stderr:    String::new(),
				exit_code: Some(0),
				truncated: false,
				timed_out: false,
				cancelled: false,
			})
		}

		async fn exec_with_progress(
			&self,
			_command: &str,
			_cwd: Option<&str>,
			_timeout: Option<std::time::Duration>,
			_cancel: CancelSignal,
			on_progress: Option<ShellProgressCallback>,
		) -> Result<ShellOutput> {
			if let Some(on_progress) = on_progress {
				on_progress("hel".to_string());
				on_progress("lo".to_string());
			}
			Ok(ShellOutput {
				stdout:    "hello".to_string(),
				stderr:    String::new(),
				exit_code: Some(0),
				truncated: false,
				timed_out: false,
				cancelled: false,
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
		) -> Result<GlobOutput> {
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
			Ok(GlobOutput { paths })
		}

		async fn grep_text(
			&self,
			request: &GrepRequest,
			_cancel: CancelSignal,
		) -> Result<GrepOutput> {
			let files = self.files.lock().expect("files");
			let mut paths: Vec<&String> = files.keys().collect();
			paths.sort();
			let mut output = String::new();
			let mut matches = 0usize;
			let mut matching_files = 0usize;
			let mut files_searched = 0usize;
			let mut remaining_skip = request.skip;
			for path in paths {
				if matches >= request.limit {
					break;
				}
				if request
					.sub_path
					.as_deref()
					.is_some_and(|base| !path.starts_with(base))
				{
					continue;
				}
				files_searched += 1;
				let text = &files[path];
				let lines: Vec<&str> = text.lines().collect();
				let mut matched_indexes: Vec<usize> = Vec::new();
				for (index, line) in lines.iter().enumerate() {
					let matched = if request.case_sensitive {
						line.contains(request.pattern.as_str())
					} else {
						line
							.to_lowercase()
							.contains(&request.pattern.to_lowercase())
					};
					if matched {
						matched_indexes.push(index);
					}
				}
				if matched_indexes.is_empty() {
					continue;
				}
				matching_files += 1;
				if remaining_skip > 0 {
					remaining_skip -= 1;
					continue;
				}
				for &index in &matched_indexes {
					if matches >= request.limit {
						break;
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
						if ctx_index == index {
							matches += 1;
						}
					}
				}
			}
			Ok(GrepOutput {
				text: if matches == 0 {
					String::new()
				} else {
					output.trim_end_matches('\n').to_string()
				},
				matches,
				matching_files,
				files_searched,
				..GrepOutput::default()
			})
		}

		async fn ast_grep_text(
			&self,
			pat: &str,
			sub_path: Option<&str>,
			skip: usize,
			limit: usize,
			_cancel: CancelSignal,
		) -> Result<AstGrepOutput> {
			let files = self.files.lock().expect("files");
			let mut paths: Vec<&String> = files.keys().collect();
			paths.sort();
			let mut hits: Vec<String> = Vec::new();
			let mut files_searched = 0usize;
			for path in paths {
				if sub_path.is_some_and(|base| !path.starts_with(base)) {
					continue;
				}
				files_searched += 1;
				for (index, line) in files[path].lines().enumerate() {
					if line.contains(pat) {
						hits.push(format!("{path}:\n*{}|{}", index + 1, line.trim()));
					}
				}
			}
			let total_matches = hits.len();
			let visible: Vec<String> = hits.into_iter().skip(skip).take(limit).collect();
			let matches_returned = visible.len();
			Ok(AstGrepOutput {
				text: visible.join("\n"),
				total_matches,
				matches_returned,
				files_searched,
				limit_reached: total_matches > skip.saturating_add(limit),
				..AstGrepOutput::default()
			})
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
				if !paths
					.iter()
					.any(|p| path == *p || path.starts_with(&format!("{p}/")))
				{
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
		commands: Arc<Mutex<Vec<(String, Option<String>, Option<Duration>)>>>,
	}

	#[async_trait::async_trait]
	impl Shell for RecordingShell {
		async fn exec(
			&self,
			command: &str,
			timeout: Option<Duration>,
			_cancel: CancelSignal,
		) -> Result<ShellOutput> {
			self.record(command, None, timeout);
			Ok(Self::ok_output())
		}

		async fn exec_with_progress(
			&self,
			command: &str,
			cwd: Option<&str>,
			timeout: Option<Duration>,
			_cancel: CancelSignal,
			_on_progress: Option<ShellProgressCallback>,
		) -> Result<ShellOutput> {
			self.record(command, cwd, timeout);
			Ok(Self::ok_output())
		}
	}

	impl RecordingShell {
		fn record(&self, command: &str, cwd: Option<&str>, timeout: Option<Duration>) {
			self.commands.lock().expect("commands").push((
				command.to_string(),
				cwd.map(str::to_string),
				timeout,
			));
		}

		fn ok_output() -> ShellOutput {
			ShellOutput {
				stdout:    "ok".to_string(),
				stderr:    String::new(),
				exit_code: Some(0),
				truncated: false,
				timed_out: false,
				cancelled: false,
			}
		}
	}

	/// Shell double returning one canned outcome (bash/eval notice tests).
	struct CannedShell {
		stdout:    &'static str,
		exit_code: Option<i32>,
		timed_out: bool,
	}

	#[async_trait::async_trait]
	impl Shell for CannedShell {
		async fn exec(
			&self,
			_command: &str,
			_timeout: Option<Duration>,
			_cancel: CancelSignal,
		) -> Result<ShellOutput> {
			Ok(ShellOutput {
				stdout:    self.stdout.to_string(),
				stderr:    String::new(),
				exit_code: self.exit_code,
				truncated: false,
				timed_out: self.timed_out,
				cancelled: false,
			})
		}
	}

	/// Shell double that flips the turn cancel signal mid-exec and
	/// errors, mirroring a user cancel during a running eval cell.
	struct CancelFlipShell {
		flip: watch::Sender<bool>,
	}

	#[async_trait::async_trait]
	impl Shell for CancelFlipShell {
		async fn exec(
			&self,
			_command: &str,
			_timeout: Option<Duration>,
			_cancel: CancelSignal,
		) -> Result<ShellOutput> {
			let _ = self.flip.send(true);
			Err(ApiError::cancelled())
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
			HashMap::new(),
			None,
			Vec::new(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(std::collections::VecDeque::new()),
				requests:  Arc::new(Mutex::new(Vec::new())),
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
			Arc::new(Mutex::new(None)),
		)
	}

	/// Session-scoped policy keyed by tool name, for xd:// gate tests.
	struct NamedPolicy(&'static str, PolicyAction);

	impl Policy for NamedPolicy {
		fn evaluate(&self, tool: &str, _args: &Value) -> PolicyAction {
			if tool == self.0 {
				self.1
			} else {
				PolicyAction::Allow
			}
		}
	}

	/// Approval port that records every prompt and answers from a
	/// shared, test-switchable decision.
	struct RecordingApproval {
		prompts:  Arc<Mutex<Vec<ApprovalPrompt>>>,
		decision: Arc<Mutex<ApprovalDecision>>,
	}

	#[async_trait::async_trait]
	impl ApprovalPort for RecordingApproval {
		async fn request(&self, prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
			let decision = *self.decision.lock().expect("decision");
			self.prompts.lock().expect("prompts").push(prompt);
			decision
		}

		fn respond(&self, _request_id: &str, _allow: bool) -> Result<()> {
			Ok(())
		}

		fn set_foreground(&self, _active: bool) {}
	}

	fn xd_actor(policy: Arc<dyn Policy>, approval: Arc<dyn ApprovalPort>) -> SessionActor {
		let initial: HashMap<String, String> = [("a.txt".to_string(), "foo".to_string())]
			.into_iter()
			.collect();
		let mut actor = batch_a_actor(
			Arc::new(MemoryWorkspace {
				files:          Mutex::new(initial.clone()),
				external:       Vec::new(),
				write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
				removed_files:  Arc::new(Mutex::new(Vec::new())),
			}),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch { files: Mutex::new(initial) }),
		);
		actor.policy = policy;
		actor.approval = approval;
		actor
	}

	#[tokio::test]
	async fn xd_dispatch_denied_bash_is_blocked_before_execution() {
		let mut actor =
			xd_actor(Arc::new(NamedPolicy("bash", PolicyAction::Deny)), Arc::new(AllowApproval));
		let (_tx, cancel) = watch::channel(false);
		let error = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://bash", "content": "{\"command\": \"echo hi\"}"}),
				&cancel,
				"",
			)
			.await
			.expect_err("policy-denied nested bash must fail");
		assert_eq!(error.code, ErrorCode::Denied, "denied nested bash: {error:?}");
	}

	#[tokio::test]
	async fn xd_dispatch_ask_requires_approval_and_allow_passes() {
		let prompts = Arc::new(Mutex::new(Vec::new()));
		let decision = Arc::new(Mutex::new(ApprovalDecision::Allow));
		let mut actor = xd_actor(
			Arc::new(NamedPolicy("bash", PolicyAction::Ask)),
			Arc::new(RecordingApproval {
				prompts:  Arc::clone(&prompts),
				decision: Arc::clone(&decision),
			}),
		);
		let (_tx, cancel) = watch::channel(false);
		let call = json!({"path": "xd://bash", "content": "{\"command\": \"echo hi\"}"});
		// Validate runs before the gate, so an invalid nested call
		// never reaches the approval port.
		let invalid = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://bash", "content": "{\"bogus\": 1}"}),
				&cancel,
				"",
			)
			.await;
		assert!(invalid.is_err(), "invalid nested bash args rejected: {invalid:?}");
		assert!(prompts.lock().expect("prompts").is_empty(), "no approval for invalid args");
		// Approval allowed: the nested bash executes and the port saw
		// exactly the nested (bash) prompt, not the outer write.
		let allowed = actor
			.execute_tool_inner("write", &call, &cancel, "outer-call-1")
			.await
			.expect("ask+allow");
		assert!(allowed.ok, "approved nested bash runs: {allowed:?}");
		{
			let seen = prompts.lock().expect("prompts");
			assert_eq!(seen.len(), 1, "one approval prompt: {seen:?}");
			assert_eq!(seen[0].session_id, "s-batch-a", "prompt session: {seen:?}");
			assert_eq!(seen[0].call_id, "outer-call-1", "prompt call id: {seen:?}");
			assert_eq!(seen[0].summary, "bash echo hi", "prompt summary: {seen:?}");
			assert_eq!(seen[0].arguments, json!({"command": "echo hi"}), "prompt arguments: {seen:?}");
			assert_eq!(seen[0].tool, "bash");
		}
		// Approval denied: the nested call is blocked.
		*decision.lock().expect("decision") = ApprovalDecision::Deny;
		let error = actor
			.execute_tool_inner("write", &call, &cancel, "")
			.await
			.expect_err("approval-denied nested bash must fail");
		assert_eq!(error.code, ErrorCode::Denied, "approval denied: {error:?}");
		assert_eq!(prompts.lock().expect("prompts").len(), 2);
		// Approval cancelled: the nested call fails as Cancelled, not Denied.
		*decision.lock().expect("decision") = ApprovalDecision::Cancelled;
		let cancelled = actor
			.execute_tool_inner("write", &call, &cancel, "outer-call-1")
			.await
			.expect_err("cancelled approval must fail the nested call");
		assert_eq!(cancelled.code, ErrorCode::Cancelled, "approval cancelled: {cancelled:?}");
		assert_eq!(prompts.lock().expect("prompts").len(), 3);
	}

	#[tokio::test]
	async fn xd_dispatch_allow_passes_and_resolve_skips_invoker() {
		// Allow: nested bash executes under AllowPolicy.
		let mut actor = xd_actor(Arc::new(AllowPolicy), Arc::new(AllowApproval));
		let (_tx, cancel) = watch::channel(false);
		let allowed = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://bash", "content": "{\"command\": \"echo hi\"}"}),
				&cancel,
				"",
			)
			.await
			.expect("allowed nested bash");
		assert!(allowed.ok, "allowed nested bash runs: {allowed:?}");
		// Direct device handling: xd://resolve never reaches the
		// nested invoker, so a deny-everything policy (which gates
		// nested targets) cannot block resolving an already-staged
		// preview the outer write call was allowed to perform.
		struct DenyAll;
		impl Policy for DenyAll {
			fn evaluate(&self, _tool: &str, _args: &Value) -> PolicyAction {
				PolicyAction::Deny
			}
		}
		// Stage directly (execute_tool_inner has no gate; staging is
		// the depth-0 ast_edit call the gate would have vetted).
		actor
			.execute_tool_inner(
				"ast_edit",
				&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt"]}),
				&cancel,
				"",
			)
			.await
			.expect("stage preview");
		actor.policy = Arc::new(DenyAll);
		let resolved = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://resolve", "content": "why"}),
				&cancel,
				"",
			)
			.await
			.expect("resolve handled directly by write tool");
		assert!(resolved.ok, "resolve succeeds despite deny-all: {resolved:?}");
	}

	#[tokio::test]
	async fn xd_dispatch_deny_all_blocks_nested_ast_edit_ops() {
		struct DenyAll;
		impl Policy for DenyAll {
			fn evaluate(&self, _tool: &str, _args: &Value) -> PolicyAction {
				PolicyAction::Deny
			}
		}
		let prompts = Arc::new(Mutex::new(Vec::new()));
		let mut actor = xd_actor(
			Arc::new(DenyAll),
			Arc::new(RecordingApproval {
				prompts:  Arc::clone(&prompts),
				decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
			}),
		);
		let (_tx, cancel) = watch::channel(false);
		// The nested `ops` form goes through the invoker gate: under
		// DenyAll it is blocked before anything is staged. (There is
		// no `op` form anymore; xd://resolve is handled directly by
		// the write tool and never arrives here.)
		let error = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://ast_edit", "content": "{\"ops\":[{\"pat\":\"foo\",\"out\":\"bar\"}],\"paths\":[\"a.txt\"]}"}),
				&cancel,
				"",
			)
			.await
			.expect_err("deny-all must block nested ast_edit ops");
		assert_eq!(error.code, ErrorCode::Denied, "denied nested ast_edit: {error:?}");
		assert!(actor.staging_store.is_empty(), "denied ast_edit stages nothing");
		// The removed internal `op` form fails ast_edit's closed
		// schema validation (unknown key) before staging anything.
		let error = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://ast_edit", "content": "{\"op\":\"bogus\",\"reason\":\"x\"}"}),
				&cancel,
				"",
			)
			.await
			.expect_err("non-resolve op must not stage");
		assert_eq!(error.code, ErrorCode::InvalidRequest, "non-resolve op rejected: {error:?}");
		assert!(actor.staging_store.is_empty(), "op-form ast_edit stages nothing");
		assert!(prompts.lock().expect("prompts").is_empty(), "deny policy never prompts");
	}

	#[tokio::test]
	async fn context_window_warms_up_from_gateway_without_models_list() {
		struct WindowModel;
		#[async_trait::async_trait]
		impl ModelGateway for WindowModel {
			async fn stream(
				&self,
				_request: ModelRequest<'_>,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				Ok(ModelResponse {
					text:          String::new(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				})
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}

			fn known_model_windows(&self) -> HashMap<String, u64> {
				[("warmed".to_string(), 1000)].into_iter().collect()
			}
		}
		let mut actor = xd_actor(Arc::new(AllowPolicy), Arc::new(AllowApproval));
		actor.model = Arc::new(WindowModel);
		// No models.list RPC populated the shared cache; the window
		// comes solely from the gateway's warmed-up knowledge.
		assert!(actor.model_windows.read().expect("windows").is_empty());
		let usage = ModelUsage { input_tokens: Some(500), ..ModelUsage::default() };
		let context = actor
			.context_for_usage(&usage, Some("warmed"))
			.expect("context with warmed window");
		assert_eq!(context.window, Some(1000));
		assert_eq!(context.percent, Some(50));
	}

	#[tokio::test]
	async fn ast_edit_queue_newest_first_reject_empty_and_retain_failed() {
		let initial: HashMap<String, String> =
			[("a.txt".to_string(), "foo".to_string()), ("b.txt".to_string(), "baz".to_string())]
				.into_iter()
				.collect();
		let workspace = Arc::new(MemoryWorkspace {
			files:          Mutex::new(initial.clone()),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::new(Mutex::new(Vec::new())),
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
		assert_eq!(actor.staging_store.len(), 2);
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
		assert_eq!(actor.staging_store.len(), 1);
		let rejected = actor
			.execute_tool_inner("write", &json!({"path": "xd://reject", "content": "no"}), &cancel, "")
			.await
			.expect("reject");
		assert!(rejected.ok);
		assert_eq!(actor.staging_store.len(), 0);
		// Reject with an empty queue succeeds (legacy pending.rs).
		let rejected_empty = actor
			.execute_tool_inner("write", &json!({"path": "xd://reject", "content": ""}), &cancel, "")
			.await
			.expect("reject empty");
		assert!(rejected_empty.ok, "reject-empty succeeds: {rejected_empty:?}");
		assert!(
			rejected_empty
				.content
				.expect("content")
				.contains("Nothing to reject")
		);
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
		workspace
			.write_failures
			.lock()
			.expect("failures")
			.insert("b.txt".to_string());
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
		assert_eq!(actor.staging_store.len(), 1, "failed preview retained");
		assert_eq!(actor.staging_store.snapshot()[0].files.len(), 1, "only failed file retained");
		assert_eq!(actor.staging_store.snapshot()[0].files[0].path, "b.txt");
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
		assert!(actor.staging_store.is_empty());
	}

	#[tokio::test]
	async fn staging_store_cap_four_evicts_oldest_and_generation_grows() {
		let initial: HashMap<String, String> = [("a.txt".to_string(), "foo".to_string())]
			.into_iter()
			.collect();
		let workspace = Arc::new(MemoryWorkspace {
			files:          Mutex::new(initial.clone()),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::new(Mutex::new(Vec::new())),
		});
		let file_search = Arc::new(MemoryFileSearch { files: Mutex::new(initial) });
		let mut actor = batch_a_actor(workspace.clone(), Arc::new(MemoryShell), file_search);
		let (_tx, cancel) = watch::channel(false);
		assert_eq!(actor.staging_store.generation(), 0, "fresh actor store starts at 0");
		for _ in 0..5 {
			actor
				.execute_tool_inner(
					"ast_edit",
					&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt"]}),
					&cancel,
					"",
				)
				.await
				.expect("stage preview");
		}
		assert_eq!(actor.staging_store.len(), 4, "cap 4 after five stages");
		assert_eq!(actor.staging_store.generation(), 5, "each stage bumps generation");
		let generations: Vec<u64> = actor
			.staging_store
			.snapshot()
			.iter()
			.map(|batch| batch.generation)
			.collect();
		assert_eq!(generations, [2, 3, 4, 5], "oldest (generation 1) evicted");
		// Reject pops the newest and bumps; resolve applies the next
		// newest (still fresh: staging never wrote) and bumps again.
		let rejected = actor
			.execute_tool_inner("write", &json!({"path": "xd://reject", "content": "no"}), &cancel, "")
			.await
			.expect("reject newest");
		assert!(rejected.ok, "reject ok: {rejected:?}");
		assert_eq!(actor.staging_store.generation(), 6, "reject pop bumps generation");
		assert_eq!(actor.staging_store.len(), 3);
		let resolved = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://resolve", "content": "go"}),
				&cancel,
				"",
			)
			.await
			.expect("resolve newest remaining");
		assert!(resolved.ok, "resolve ok: {resolved:?}");
		assert_eq!(actor.staging_store.generation(), 7, "resolve finish bumps generation");
		assert_eq!(actor.staging_store.len(), 2);
		assert_eq!(workspace.files.lock().expect("files")["a.txt"], "bar");
	}

	struct RecordingGit {
		created:      Mutex<Vec<(String, u64)>>,
		restored:     Mutex<Vec<(String, u64)>>,
		fail_create:  bool,
		fail_restore: bool,
	}

	impl RecordingGit {
		fn new() -> Self {
			Self {
				created:      Mutex::new(Vec::new()),
				restored:     Mutex::new(Vec::new()),
				fail_create:  false,
				fail_restore: false,
			}
		}
	}

	#[async_trait::async_trait]
	impl GitPort for RecordingGit {
		async fn repo_info(&self) -> Result<Option<crate::ports::RepoInfo>> {
			panic!("unused in checkpoint tests")
		}

		async fn status(&self) -> Result<crate::ports::RepoStatus> {
			panic!("unused in checkpoint tests")
		}

		async fn diff(&self, _request: &crate::ports::GitDiffRequest) -> Result<String> {
			panic!("unused in checkpoint tests")
		}

		async fn log(
			&self,
			_request: &crate::ports::GitLogRequest,
		) -> Result<Vec<crate::ports::GitCommit>> {
			panic!("unused in checkpoint tests")
		}

		async fn read_blob(&self, _rev: &str, _path: &str) -> Result<Vec<u8>> {
			panic!("unused in checkpoint tests")
		}

		async fn tracked_and_changed_files(&self) -> Result<Vec<String>> {
			panic!("unused in checkpoint tests")
		}

		async fn create_checkpoint(&self, checkpoint: &CheckpointRef) -> Result<()> {
			self
				.created
				.lock()
				.expect("created")
				.push((checkpoint.session_id.clone(), checkpoint.turn_seq));
			if self.fail_create {
				return Err(ApiError::internal("injected checkpoint failure"));
			}
			Ok(())
		}

		async fn restore_checkpoint(&self, checkpoint: &CheckpointRef) -> Result<()> {
			self
				.restored
				.lock()
				.expect("restored")
				.push((checkpoint.session_id.clone(), checkpoint.turn_seq));
			if self.fail_restore {
				return Err(ApiError::internal("injected restore failure"));
			}
			Ok(())
		}
	}

	#[tokio::test]
	async fn rewind_clears_staging_store_and_hashline_registers() {
		let events = Arc::new(Mutex::new(Vec::new()));
		let mut actor = SessionActor::new(
			"s-rewind-staging".to_string(),
			Box::new(MemoryWriter { events: Arc::clone(&events), seq: 0 }),
			Vec::new(),
			HashMap::new(),
			None,
			Vec::new(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(std::collections::VecDeque::new()),
				requests:  Arc::new(Mutex::new(Vec::new())),
			}),
			Arc::new(MemoryWorkspace::default()),
			"test".to_string(),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
			Arc::new(std::sync::RwLock::new(HashMap::new())),
			Arc::new(Mutex::new(None)),
		);
		actor
			.writer
			.append(EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "hello".to_string(),
					prompt_id:   Some("p1".to_string()),
					attachments: Vec::new(),
				},
			})
			.await
			.expect("append user event");
		actor
			.staging_store
			.stage("label".to_string(), vec![crate::tools::ByteEdit {
				path:         "a.txt".to_string(),
				base_hash:    crate::ports::stable_text_hash("foo"),
				before:       "foo".to_string(),
				after:        "bar".to_string(),
				replacements: 1,
			}]);
		actor
			.hashline_registers
			.lock()
			.expect("registers")
			.insert("x".to_string(), vec!["line".to_string()]);
		actor
			.snapshots
			.record("a.txt", "foo", None)
			.expect("snapshot recorded");
		assert!(actor.snapshots.head("a.txt").is_some(), "snapshot store seeded");
		let git = Arc::new(RecordingGit::new());
		actor.git = git.clone();
		assert_eq!(actor.staging_store.len(), 1);
		let generation_before = actor.staging_store.generation();
		let text = actor
			.apply_rewind(1)
			.await
			.expect("rewind to the user message");
		assert_eq!(text, "hello");
		assert!(actor.staging_store.is_empty(), "rewind clears staged batches");
		assert!(
			actor.staging_store.generation() > generation_before,
			"rewind clear bumps generation so in-flight resolves cannot resurrect"
		);
		assert!(
			actor
				.hashline_registers
				.lock()
				.expect("registers")
				.is_empty(),
			"rewind clears hashline registers alongside staging"
		);
		assert!(actor.snapshots.head("a.txt").is_none(), "rewind clears snapshots");
		assert_eq!(
			*git.restored.lock().expect("restored"),
			vec![("s-rewind-staging".to_string(), 1)],
			"rewind invokes the checkpoint restore hook for the rewound turn"
		);
	}

	#[tokio::test]
	async fn turn_start_creates_checkpoint_per_turn_with_user_seq() {
		let mut actor = test_actor(&[]);
		let git = Arc::new(RecordingGit::new());
		actor.git = git.clone();
		actor.model = Arc::new(ScriptedModel {
			responses: Mutex::new(vec![text_response("one"), text_response("two")].into()),
			requests:  Arc::new(Mutex::new(Vec::new())),
		});
		let (_tx, cancel) = watch::channel(false);
		for (seq, text) in [(1_u64, "first"), (2_u64, "second")] {
			let input = TurnPromptInput {
				prompt_id:         format!("p-{seq}"),
				text:              text.to_string(),
				model:             "m1".to_string(),
				attachments:       Vec::new(),
				thinking_level:    None,
				max_output_tokens: None,
			};
			let records: Arc<Mutex<HashMap<String, PromptRecord>>> =
				Arc::new(Mutex::new(HashMap::new()));
			actor
				.run_turn(&input, &format!("t-{seq}"), seq, cancel.clone(), &records)
				.await
				.expect("turn succeeds");
		}
		assert_eq!(
			*git.created.lock().expect("created"),
			vec![("s-test".to_string(), 1), ("s-test".to_string(), 2)],
			"each turn creates a checkpoint keyed by that turn's user seq"
		);
	}

	#[tokio::test]
	async fn checkpoint_failures_are_best_effort_and_restore_error_keeps_rewind_ok() {
		let mut actor = test_actor(&[]);
		let mut recording = RecordingGit::new();
		recording.fail_create = true;
		recording.fail_restore = true;
		let git = Arc::new(recording);
		actor.git = git.clone();
		actor.model = Arc::new(ScriptedModel {
			responses: Mutex::new(vec![text_response("done")].into()),
			requests:  Arc::new(Mutex::new(Vec::new())),
		});
		actor
			.writer
			.append(EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "hello".to_string(),
					prompt_id:   Some("p1".to_string()),
					attachments: Vec::new(),
				},
			})
			.await
			.expect("append user event");
		let input = TurnPromptInput {
			prompt_id:         "p1".to_string(),
			text:              "hello".to_string(),
			model:             "m1".to_string(),
			attachments:       Vec::new(),
			thinking_level:    None,
			max_output_tokens: None,
		};
		let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
		let (_tx, cancel) = watch::channel(false);
		actor
			.run_turn(&input, "t1", 1, cancel, &records)
			.await
			.expect("checkpoint create failure must not fail the turn");
		assert_eq!(*git.created.lock().expect("created"), vec![("s-test".to_string(), 1)]);
		let text = actor
			.apply_rewind(1)
			.await
			.expect("checkpoint restore failure must not fail rewind");
		assert_eq!(text, "hello");
		assert_eq!(*git.restored.lock().expect("restored"), vec![("s-test".to_string(), 1)]);
	}

	#[tokio::test]
	async fn app_host_fallback_git_port_checkpoints_turn_with_user_seq() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(store, Arc::clone(&sink_events), &["done"]);
		let git = Arc::new(RecordingGit::new());
		host.set_git(Some(git.clone()));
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
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m1"}),
			)
			.await
			.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		assert_eq!(
			*git.created.lock().expect("created"),
			vec![(session_id, 1)],
			"prompt path checkpoints with the journaled user-message seq via the fallback git port"
		);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn bash_cwd_passed_typed_to_shell_and_pty_async_rejected() {
		// `cwd` travels as the typed `Shell` port argument, raw as the
		// model sent it (resolution/containment is the host adapter's
		// job); the command text itself is never rewritten.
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
		actor
			.execute_tool_inner("bash", &json!({"command": "pwd"}), &cancel, "")
			.await
			.expect("bash no cwd");
		let recorded = commands.lock().expect("commands").clone();
		assert_eq!(recorded[0], ("pwd".to_string(), Some("sub".to_string()), None));
		assert_eq!(recorded[1], ("pwd".to_string(), Some("/abs/dir".to_string()), None));
		assert_eq!(recorded[2], ("pwd".to_string(), None, None), "absent cwd stays absent");
		for key in ["pty", "async"] {
			let err = actor
				.execute_tool_inner("bash", &json!({"command": "pwd", key: true}), &cancel, "")
				.await
				.expect_err("pty/async true rejected");
			assert!(err.message.contains(key), "{key} named: {err:?}");
		}
		assert_eq!(commands.lock().expect("commands").len(), 3, "pty/async never reach the shell");
	}

	#[test]
	fn eval_timeout_zero_disables_deadline() {
		assert_eq!(eval_timeout_duration(&json!({"timeout": 0})).expect("zero"), Duration::ZERO);
		assert_eq!(
			eval_timeout_duration(&json!({"timeout": 3})).expect("3s"),
			Duration::from_secs(3)
		);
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
			validate_tool_arguments(
				"edit",
				&json!({"path": "a.txt", "old": " ", "new": "x"}),
				&config
			)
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
	fn ask_parse_allows_uncapped_counts_and_rejects_duplicate_ids() {
		let question = |index: usize, options: usize| {
			json!({
				"id": format!("q{index}"),
				"question": "which?",
				"options": (0..options).map(|opt| json!({"label": format!("opt{opt}")})).collect::<Vec<_>>()
			})
		};
		let args = json!({"questions": (0..9).map(|index| question(index, 9)).collect::<Vec<_>>()});
		let parsed = parse_ask_questions(&args).expect("9 questions x 9 options, distinct ids");
		assert_eq!(parsed.len(), 9);
		assert_eq!(parsed[0].options.len(), 9);
		let dup_args = json!({
			"questions": [question(0, 1), question(0, 1)]
		});
		assert!(parse_ask_questions(&dup_args).is_err(), "duplicate question ids rejected");
		assert!(parse_ask_questions(&json!({"questions": []})).is_err(), "zero questions rejected");
		let no_options = json!({"questions": [{"id": "a", "question": "q?", "options": []}]});
		let parsed_free = parse_ask_questions(&no_options).expect("optionless free-text allowed");
		assert!(parsed_free[0].options.is_empty());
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
		let result =
			actor.execute_todo(&json!({"op": "init", "list": [{"phase": "", "items": ["task one"]}]}));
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
		let mut actor =
			actor_with(CannedShell { stdout: "oops", exit_code: Some(3), timed_out: false });
		let execution = actor
			.execute_tool_inner("bash", &json!({"command": "false"}), &cancel, "")
			.await
			.expect("bash nonzero");
		assert!(!execution.ok, "nonzero bash fails: {execution:?}");
		assert_eq!(execution.content.expect("content"), "oops\n\nCommand exited with code 3");
		// Bash nonzero exit without output keeps the "(no output)" body.
		let mut actor =
			actor_with(CannedShell { stdout: "", exit_code: Some(3), timed_out: false });
		let execution = actor
			.execute_tool_inner("bash", &json!({"command": "false"}), &cancel, "")
			.await
			.expect("bash nonzero empty");
		assert_eq!(execution.content.expect("content"), "(no output)\n\nCommand exited with code 3");
		// Bash timeout: bracketed seconds line from the requested timeout.
		let mut actor =
			actor_with(CannedShell { stdout: "partial", exit_code: None, timed_out: true });
		let execution = actor
			.execute_tool_inner("bash", &json!({"command": "sleep 99", "timeout": 5}), &cancel, "")
			.await
			.expect("bash timeout");
		assert!(!execution.ok, "timed-out bash fails: {execution:?}");
		assert_eq!(
			execution.content.expect("content"),
			"partial\n\n[Command timed out after 5 seconds]"
		);
		// Eval nonzero exit without output: the notice stands alone.
		let mut actor =
			actor_with(CannedShell { stdout: "", exit_code: Some(2), timed_out: false });
		let execution = actor
			.execute_tool_inner(
				"eval",
				&json!({"language": "py", "code": "raise SystemExit(2)"}),
				&cancel,
				"",
			)
			.await
			.expect("eval nonzero");
		assert!(!execution.ok, "nonzero eval fails: {execution:?}");
		assert_eq!(execution.content.expect("content"), "Command exited with code 2");
		// Eval timeout: bracketed line with the eval timeout (default-parsed 7s).
		let mut actor =
			actor_with(CannedShell { stdout: "partial", exit_code: None, timed_out: true });
		let execution = actor
			.execute_tool_inner(
				"eval",
				&json!({"language": "py", "code": "import time; time.sleep(99)", "timeout": 7}),
				&cancel,
				"",
			)
			.await
			.expect("eval timeout");
		assert_eq!(
			execution.content.expect("content"),
			"partial\n\n[Command timed out after 7 seconds]"
		);
	}

	#[tokio::test]
	async fn eval_removes_temp_cell_after_success_and_cancel() {
		// Success path: the temp cell under `.aragent-tmp/` is
		// host-removed and no longer in the workspace.
		let removed = Arc::new(Mutex::new(Vec::new()));
		let workspace = Arc::new(MemoryWorkspace {
			files:          Mutex::new(HashMap::new()),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::clone(&removed),
		});
		let (_tx, cancel) = watch::channel(false);
		let mut actor = batch_a_actor(
			Arc::clone(&workspace),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
		);
		let execution = actor
			.execute_tool_inner("eval", &json!({"language": "py", "code": "print(1)"}), &cancel, "")
			.await
			.expect("eval success");
		assert!(execution.ok, "eval must succeed: {:?}", execution.error);
		{
			let removed = removed.lock().expect("removed");
			assert_eq!(removed.len(), 1, "one host removal: {removed:?}");
			assert!(removed[0].starts_with(".aragent-tmp/eval-"), "temp cell path: {}", removed[0]);
			assert!(removed[0].ends_with(".py"), "temp cell suffix: {}", removed[0]);
			assert!(
				!workspace
					.files
					.lock()
					.expect("files")
					.contains_key(&removed[0]),
				"temp cell gone after success"
			);
		}
		// Cancel path: the shell errors after flipping the cancel
		// signal; cleanup must still run host-side (no fresh-token
		// shell rm) and the error must surface as cancelled.
		let removed = Arc::new(Mutex::new(Vec::new()));
		let workspace = Arc::new(MemoryWorkspace {
			files:          Mutex::new(HashMap::new()),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::clone(&removed),
		});
		let (tx, cancel) = watch::channel(false);
		let mut actor = batch_a_actor(
			Arc::clone(&workspace),
			Arc::new(CancelFlipShell { flip: tx }),
			Arc::new(MemoryFileSearch::default()),
		);
		let error = actor
			.execute_tool_inner("eval", &json!({"language": "py", "code": "print(1)"}), &cancel, "")
			.await
			.expect_err("cancelled eval must fail");
		assert_eq!(error.code, ErrorCode::Cancelled, "cancel surfaces: {error:?}");
		let removed = removed.lock().expect("removed");
		assert_eq!(removed.len(), 1, "cleanup after cancel: {removed:?}");
		assert!(removed[0].starts_with(".aragent-tmp/eval-"), "temp cell path: {}", removed[0]);
		assert!(
			!workspace
				.files
				.lock()
				.expect("files")
				.contains_key(&removed[0]),
			"temp cell gone after cancel"
		);
	}

	#[tokio::test]
	async fn ast_edit_resolve_d7_stale_batch_writes_zero_files() {
		let initial: HashMap<String, String> =
			[("a.txt".to_string(), "foo".to_string()), ("b.txt".to_string(), "foo".to_string())]
				.into_iter()
				.collect();
		let workspace = Arc::new(MemoryWorkspace {
			files:          Mutex::new(initial.clone()),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::new(Mutex::new(Vec::new())),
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
		let generation_after_stage = actor.staging_store.generation();
		// b.txt changes between preview and resolve: D7 stops the whole
		// batch — ZERO files are written (a.txt stays at its preview
		// bytes too), the batch remains pending untouched, and the
		// failure is a real Conflict.
		workspace
			.files
			.lock()
			.expect("files")
			.insert("b.txt".to_string(), "changed".to_string());
		let resolved = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://resolve", "content": "why"}),
				&cancel,
				"",
			)
			.await
			.expect("resolve");
		assert!(!resolved.ok, "stale batch must fail: {resolved:?}");
		assert_eq!(
			resolved.error.expect("conflict error").code,
			ErrorCode::Conflict,
			"D7 stale resolve reports Conflict"
		);
		assert_eq!(
			workspace.files.lock().expect("files")["a.txt"],
			"foo",
			"D7: fresh file NOT written when a sibling is stale"
		);
		assert_eq!(
			workspace.files.lock().expect("files")["b.txt"],
			"changed",
			"stale file untouched"
		);
		assert_eq!(actor.staging_store.len(), 1, "whole batch retained");
		assert_eq!(actor.staging_store.snapshot()[0].files.len(), 2, "both files retained untouched");
		assert_eq!(
			actor.staging_store.generation(),
			generation_after_stage,
			"stale resolve does not bump/mutate the store"
		);
		let details = resolved.details.expect("resolve details");
		assert_eq!(details["action"], "apply");
		assert_eq!(details["applied"], json!([]));
		assert_eq!(details["pending"], true);
		assert_eq!(details["retained"], true);
		let content = resolved.content.expect("content");
		assert!(content.contains("changed since preview"), "stale reason named: {content}");
		assert!(content.contains("no files were written"), "zero-write outcome named: {content}");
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
			text:          String::new(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: None,
		};
		let mut responses = std::collections::VecDeque::new();
		// Turn 1: two empty stops are retried, the third response answers.
		responses.push_back(empty());
		responses.push_back(empty());
		responses.push_back(ModelResponse {
			text:          "ok".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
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
				requests:  Arc::clone(&requests),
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
		let second_messages = &recorded[3];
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
				_request: ModelRequest<'_>,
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
				_request: ModelRequest<'_>,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let mut calls = self.calls.lock().expect("calls");
				*calls += 1;
				if *calls == 1 {
					return Err(ApiError::conflict("409 from provider"));
				}
				Ok(ModelResponse {
					text:          "ok".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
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
				text:          String::new(),
				tool_calls:    Vec::new(),
				reasoning:     reasoning.to_string(),
				usage:         Some(usage()),
				finish_reason: Some("stop".to_string()),
			});
		}
		let store = Arc::new(MemorySessionLog::default());
		let host = AppHost::new(
			store.clone(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests:  Arc::clone(&requests),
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
			text:          String::new(),
			tool_calls:    vec![
				ToolCall {
					id:        "c1".to_string(),
					name:      "think".to_string(),
					arguments: json!({"thoughts": "first"}),
				},
				ToolCall {
					id:        "c2".to_string(),
					name:      "think".to_string(),
					arguments: json!({"thoughts": "second"}),
				},
			],
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		});
		responses.push_back(ModelResponse {
			text:          "after steer".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		});
		let entered = Arc::new(AtomicBool::new(false));
		let release = Arc::new(tokio::sync::Notify::new());
		let store = Arc::new(MemorySessionLog::default());
		let host = AppHost::new(
			store.clone(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests:  Arc::clone(&requests),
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
					stdout:    "done-output".to_string(),
					stderr:    String::new(),
					exit_code: Some(0),
					truncated: false,
					timed_out: false,
					cancelled: false,
				})
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text:          String::new(),
			tool_calls:    vec![ToolCall {
				id:        "c1".to_string(),
				name:      "bash".to_string(),
				arguments: json!({"command": "echo hi"}),
			}],
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		});
		let entered = Arc::new(AtomicBool::new(false));
		let release = Arc::new(tokio::sync::Notify::new());
		let store = Arc::new(MemorySessionLog::default());
		let host = AppHost::new(
			store.clone(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests:  Arc::clone(&requests),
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
				requests:  Arc::clone(&requests),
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
			release:  Arc<tokio::sync::Notify>,
			calls:    Arc<Mutex<usize>>,
			requests: Arc<Mutex<Vec<Vec<Message>>>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GatedFirstModel {
			async fn stream(
				&self,
				request: ModelRequest<'_>,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let call = {
					let mut calls = self.calls.lock().expect("calls");
					let call = *calls;
					*calls += 1;
					call
				};
				self
					.requests
					.lock()
					.expect("requests")
					.push(request.materialized_messages());
				if call == 0 {
					self.release.notified().await;
				}
				Ok(ModelResponse {
					text:          if call == 0 {
						"one".to_string()
					} else {
						"ok".to_string()
					},
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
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
				release:  Arc::clone(&release),
				calls:    Arc::new(Mutex::new(0)),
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
		let first = host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
			)
			.await
			.expect("first prompt");
		let running_turn_id = first["turn_id"]
			.as_str()
			.expect("first turn_id")
			.to_string();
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
		host
			.execute(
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
			format!("{:?}", recorded[1]).contains("second"),
			"second model call sees steer text: {:?}",
			recorded[1]
		);
		assert!(
			format!("{:?}", recorded[1]).contains("one"),
			"second model call sees first answer: {:?}",
			recorded[1]
		);
		drop(recorded);
		// One turn total: both user messages journaled under the running
		// turn id, exactly one turn.finished. Duplicate after absorption
		// resolves to the same journaled steer (no re-journal).
		host
			.execute(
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
			release:  Arc<tokio::sync::Notify>,
			calls:    Arc<Mutex<usize>>,
			requests: Arc<Mutex<Vec<Vec<Message>>>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GateFirstModel {
			async fn stream(
				&self,
				request: ModelRequest<'_>,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let call = {
					let mut calls = self.calls.lock().expect("calls");
					let call = *calls;
					*calls += 1;
					call
				};
				self
					.requests
					.lock()
					.expect("requests")
					.push(request.materialized_messages());
				if call == 0 {
					self.release.notified().await;
				}
				Ok(ModelResponse {
					text:          if call == 0 {
						"one".to_string()
					} else {
						"ok".to_string()
					},
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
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
				release:  Arc::clone(&release),
				calls:    Arc::new(Mutex::new(0)),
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
		let first = host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
			)
			.await
			.expect("first prompt");
		let running_turn_id = first["turn_id"]
			.as_str()
			.expect("first turn_id")
			.to_string();
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
		while requests.lock().expect("requests").is_empty() {
			assert!(std::time::Instant::now() < deadline, "first model call did not start");
			tokio::time::sleep(std::time::Duration::from_millis(10)).await;
		}
		// Steer queued, then the user aborts the running turn before the
		// gated model call returns: per OMP abort semantics
		// (clearQueue({forInterrupt})) the queued steer is dropped, not
		// executed as a follow-up, and its prompt_id becomes retryable.
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
			)
			.await
			.expect("steer prompt accepted");
		host
			.execute("turn.cancel", json!({"session_id": session_id}))
			.await
			.expect("cancel accepted");
		release.notify_one();
		wait_for_terminal(&sink_events, 1).await;
		{
			let recorded = requests.lock().expect("requests");
			assert_eq!(recorded.len(), 1, "cancelled turn only; queued steer dropped");
		}
		// prompt_id p2 is retryable after the abort-drop: resend runs a fresh turn.
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
			)
			.await
			.expect("resend after abort-drop accepted");
		wait_for_terminal(&sink_events, 2).await;
		let recorded = requests.lock().expect("requests");
		assert_eq!(recorded.len(), 2, "cancelled turn plus retried prompt call");
		assert!(
			format!("{:?}", recorded[1]).contains("second"),
			"retried call sees steer text: {:?}",
			recorded[1]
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
		assert_ne!(user_turns[0], running_turn_id.as_str(), "retried prompt runs as its own turn");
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
			release:  Arc<tokio::sync::Notify>,
			calls:    Arc<Mutex<usize>>,
			requests: Arc<Mutex<Vec<Vec<Message>>>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GateFirstModel {
			async fn stream(
				&self,
				request: ModelRequest<'_>,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let call = {
					let mut calls = self.calls.lock().expect("calls");
					let call = *calls;
					*calls += 1;
					call
				};
				self
					.requests
					.lock()
					.expect("requests")
					.push(request.materialized_messages());
				if call == 0 {
					self.release.notified().await;
				}
				Ok(ModelResponse {
					text:          if call == 0 {
						"one".to_string()
					} else {
						"ok".to_string()
					},
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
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
				release:  Arc::clone(&release),
				calls:    Arc::new(Mutex::new(0)),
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
			host
				.execute(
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
		assert!(
			listed["queue"][0]["turn_id"]
				.as_str()
				.is_some_and(|id| !id.is_empty())
		);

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
		host
			.execute(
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
	async fn session_status_reports_idle_running_and_finished() {
		struct GatedModel {
			release: Arc<tokio::sync::Notify>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GatedModel {
			async fn stream(
				&self,
				_request: ModelRequest<'_>,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				self.release.notified().await;
				Ok(ModelResponse {
					text:          "ok".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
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
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create session");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		let status = |id: &str| {
			let host = Arc::clone(&host);
			let id = id.to_string();
			async move {
				host
					.execute("session.status", json!({"session_id": id}))
					.await
			}
		};
		let idle = status(&session_id).await.expect("status idle");
		// Idle matched actor: running=false WITH the active/match
		// signal — the only shape that confirms a stale UI turn.
		assert_eq!(idle["running"], false, "idle before prompt: {idle}");
		assert_eq!(idle["active"], true, "idle actor answered: {idle}");
		assert_eq!(idle["matched"], true, "idle actor is the requested session: {idle}");
		let wrong = status("s-other").await.expect("status wrong session");
		assert_eq!(
			wrong,
			json!({"running": false, "active": false, "matched": false}),
			"mismatched session reads not running, without the active/match signal: {wrong}"
		);

		let prompted = host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
			)
			.await
			.expect("prompt");
		let turn_id = prompted["turn_id"].as_str().expect("turn id").to_string();
		let busy = status(&session_id).await.expect("status busy");
		assert_eq!(busy["running"], true, "running during gated turn: {busy}");
		assert_eq!(busy["active"], true, "busy actor answered: {busy}");
		assert_eq!(busy["matched"], true, "busy actor matched: {busy}");
		assert_eq!(busy["turn_id"], turn_id, "busy status carries the running turn: {busy}");

		release.notify_one();
		wait_for_completed(&sink_events, 1).await;
		// Poll: the finish event lands just before the actor returns to
		// its idle loop, so one probe may still observe the tail.
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
		loop {
			let done = status(&session_id).await.expect("status after finish");
			if done["running"] == false {
				assert_eq!(done["turn_id"], Value::Null, "finished status has no turn: {done}");
				assert_eq!(done["active"], true, "finished actor still answers: {done}");
				assert_eq!(done["matched"], true, "finished actor still matched: {done}");
				break;
			}
			assert!(
				std::time::Instant::now() < deadline,
				"status never returned to idle after finish"
			);
			tokio::time::sleep(std::time::Duration::from_millis(10)).await;
		}
		host.shutdown().await;
		// After shutdown there is no active actor at all: same
		// running=false, but no active/match signal — inconclusive,
		// never a stale confirmation.
		let gone = status(&session_id).await.expect("status after shutdown");
		assert_eq!(
			gone,
			json!({"running": false, "active": false, "matched": false}),
			"no active session after shutdown: {gone}"
		);
	}

	#[tokio::test]
	async fn status_view_with_timeout_bounds_wedged_actor_and_passes_reply() {
		// Wedged actor: receives the command, holds the reply sender,
		// and never replies. The bounded probe must return None
		// promptly instead of hanging the session.status RPC (and the
		// Android Binder call carrying it) forever.
		let (tx, mut rx) = mpsc::channel::<ActorCommand>(1);
		let wedged = tokio::spawn(async move {
			let _command = rx.recv().await;
			std::future::pending::<()>().await;
		});
		let started = std::time::Instant::now();
		let view = status_view_with_timeout(&tx, std::time::Duration::from_millis(30)).await;
		assert!(view.is_none(), "wedged actor probe must time out, not hang");
		assert!(
			started.elapsed() < std::time::Duration::from_secs(1),
			"probe returned promptly: {:?}",
			started.elapsed()
		);
		wedged.abort();

		// Answering actor: the view passes through untouched.
		let (tx, mut rx) = mpsc::channel::<ActorCommand>(1);
		tokio::spawn(async move {
			if let Some(ActorCommand::Status { reply }) = rx.recv().await {
				let _ =
					reply.send(SessionStatusView { running: true, turn_id: Some("t1".to_string()) });
			}
		});
		let view = status_view_with_timeout(&tx, std::time::Duration::from_secs(2))
			.await
			.expect("answered view");
		assert!(view.running);
		assert_eq!(view.turn_id.as_deref(), Some("t1"));

		// Dead channel: send fails immediately, still None.
		let (tx, rx) = mpsc::channel::<ActorCommand>(1);
		drop(rx);
		assert!(
			status_view_with_timeout(&tx, std::time::Duration::from_secs(2))
				.await
				.is_none()
		);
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
				_request: ModelRequest<'_>,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				self.release.notified().await;
				Ok(ModelResponse {
					text:          "ok".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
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
				_request: ModelRequest<'_>,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				self.release.notified().await;
				Ok(ModelResponse {
					text:          "ok".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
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
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
			)
			.await
			.expect("prompt");
		// Rename is acked immediately while the turn is gated (stashed);
		// shutdown must journal it before the actor exits, not drop it.
		let reply = host
			.execute("session.rename", json!({"session_id": session_id, "title": "Shutdown Title"}))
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
				_request: ModelRequest<'_>,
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
					text:          "ok".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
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
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
			)
			.await
			.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		assert_eq!(*calls.lock().expect("calls"), 2);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn invalid_request_stream_error_is_terminal_and_not_retried() {
		// Provider HTTP 400 surfaces as `InvalidRequest` (router
		// `status_error`); the turn retry predicate covers only
		// transient codes, so even an error mentioning
		// `reasoning_effort` must end the turn after one call.
		struct RejectingModel {
			calls: Arc<Mutex<usize>>,
			seen:  Arc<Mutex<Vec<(Option<String>, Option<u64>)>>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for RejectingModel {
			async fn stream(
				&self,
				request: ModelRequest<'_>,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				*self.calls.lock().expect("calls") += 1;
				self
					.seen
					.lock()
					.expect("seen")
					.push((request.thinking_level.clone(), request.max_output_tokens));
				Err(ApiError::new(ErrorCode::InvalidRequest, "unsupported reasoning_effort value"))
			}

			async fn list_models(&self) -> Result<Vec<ModelInfo>> {
				Ok(Vec::new())
			}
		}
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let calls = Arc::new(Mutex::new(0usize));
		let seen = Arc::new(Mutex::new(Vec::new()));
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(RejectingModel { calls: Arc::clone(&calls), seen: Arc::clone(&seen) }),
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
				json!({
					"session_id": session_id,
					"prompt_id": "p1",
					"text": "hi",
					"model": "m",
					"thinking_level": "  high  ",
					"max_output_tokens": 42
				}),
			)
			.await
			.expect("prompt");
		wait_for_terminal(&sink_events, 1).await;
		assert_eq!(*calls.lock().expect("calls"), 1, "invalid request must not be retried");
		assert_eq!(
			*seen.lock().expect("seen"),
			vec![(Some("high".to_string()), Some(42))],
			"trimmed per-prompt fields reach the gateway"
		);
		let finished = sink_events
			.lock()
			.expect("events")
			.iter()
			.find_map(|event| match event {
				AgentEvent::TurnFinished { status, .. } => Some(*status),
				_ => None,
			});
		assert_eq!(finished, Some(TurnStatus::Failed));
		host.shutdown().await;
	}

	#[tokio::test]
	async fn length_truncated_tool_calls_are_skipped_not_executed() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text:          String::new(),
			tool_calls:    vec![ToolCall {
				id:        "c1".to_string(),
				name:      "write".to_string(),
				arguments: json!({"path": "a.txt", "content": "x"}),
			}],
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("length".to_string()),
		});
		responses.push_back(ModelResponse {
			text:          "ok".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		});
		let workspace: Arc<dyn Workspace> = Arc::new(MemoryWorkspace::default());
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests:  Arc::clone(&requests),
			}),
			Arc::clone(&workspace),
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
			text:          String::new(),
			tool_calls:    vec![ToolCall {
				id:        "c1".to_string(),
				name:      "bash".to_string(),
				arguments: json!({"command": "printf hello"}),
			}],
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("tool_calls".to_string()),
		});
		responses.push_back(ModelResponse {
			text:          "done".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		});
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests:  Arc::clone(&requests),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(ProgressShell),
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
			updates
				.iter()
				.all(|(index, _)| *index > started && *index < result),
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
		files:         Mutex<HashMap<String, String>>,
		barrier:       Arc<tokio::sync::Barrier>,
		in_flight:     std::sync::atomic::AtomicUsize,
		max_in_flight: std::sync::atomic::AtomicUsize,
	}

	#[async_trait::async_trait]
	impl Workspace for BarrierWorkspace {
		async fn read_text(
			&self,
			path: &str,
			_offset: Option<i64>,
			_limit: Option<usize>,
		) -> Result<String> {
			// Missing files (e.g. context-file probes at turn start)
			// fail fast without rendezvousing; only seeded files wait.
			let Some(text) = self.files.lock().expect("files").get(path).cloned() else {
				return Err(ApiError::new(ErrorCode::NotFound, "file not found"));
			};
			let now_in_flight = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
			self
				.max_in_flight
				.fetch_max(now_in_flight, Ordering::SeqCst);
			let rendezvous = tokio::time::timeout(Duration::from_secs(2), self.barrier.wait()).await;
			self.in_flight.fetch_sub(1, Ordering::SeqCst);
			if rendezvous.is_err() {
				return Err(ApiError::internal("reads did not overlap"));
			}
			Ok(text)
		}

		async fn write_text(&self, path: &str, content: &str) -> Result<()> {
			self
				.files
				.lock()
				.expect("files")
				.insert(path.to_string(), content.to_string());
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
			files:         Mutex::new(files),
			barrier:       Arc::new(tokio::sync::Barrier::new(3)),
			in_flight:     std::sync::atomic::AtomicUsize::new(0),
			max_in_flight: std::sync::atomic::AtomicUsize::new(0),
		});
		let workspace: Arc<dyn Workspace> = barrier_workspace.clone();
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text:          String::new(),
			tool_calls:    vec![
				ToolCall {
					id:        "c1".to_string(),
					name:      "read".to_string(),
					arguments: json!({"path": "a.txt"}),
				},
				ToolCall {
					id:        "c2".to_string(),
					name:      "read".to_string(),
					arguments: json!({"path": "b.txt"}),
				},
				ToolCall {
					id:        "c3".to_string(),
					name:      "read".to_string(),
					arguments: json!({"path": "c.txt"}),
				},
			],
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("tool_calls".to_string()),
		});
		responses.push_back(ModelResponse {
			text:          "ok".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		});
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests:  Arc::clone(&requests),
			}),
			workspace,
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
		assert_eq!(results, vec![
			("c1".to_string(), true, Some("A".to_string())),
			("c2".to_string(), true, Some("B".to_string())),
			("c3".to_string(), true, Some("C".to_string())),
		]);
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
		workspace
			.write_text("a.txt", "old")
			.await
			.expect("seed file");
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text:          String::new(),
			tool_calls:    vec![
				ToolCall {
					id:        "c1".to_string(),
					name:      "read".to_string(),
					arguments: json!({"path": "a.txt"}),
				},
				ToolCall {
					id:        "c2".to_string(),
					name:      "write".to_string(),
					arguments: json!({"path": "a.txt", "content": "new"}),
				},
				ToolCall {
					id:        "c3".to_string(),
					name:      "read".to_string(),
					arguments: json!({"path": "a.txt"}),
				},
			],
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("tool_calls".to_string()),
		});
		responses.push_back(ModelResponse {
			text:          "ok".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		});
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests:  Arc::clone(&requests),
			}),
			Arc::clone(&workspace),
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
		assert_eq!(results, vec![
			("c1".to_string(), true, Some("old".to_string())),
			("c2".to_string(), true, Some("ok".to_string())),
			("c3".to_string(), true, Some("new".to_string())),
		]);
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
			seq:      2,
			event_id: "ev-2".to_string(),
			ts:       1234,
			kind:     EventKind::AssistantMessage {
				turn_id: "t-1".to_string(),
				data:    AssistantMessageData {
					text:       "answer".to_string(),
					tool_calls: Vec::new(),
					reasoning:  "thinking".to_string(),
					usage:      Some(usage.clone()),
					model:      Some("m-1".to_string()),
					synthetic:  false,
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
			seq:      3,
			event_id: "ev-3".to_string(),
			ts:       1235,
			kind:     EventKind::ToolResult {
				turn_id: "t-1".to_string(),
				data:    ToolResultData {
					call_id:             "call-1".to_string(),
					name:                None,
					ok:                  true,
					content:             Some("ok".to_string()),
					error:               None,
					truncated:           false,
					edit_context_before: Some("before".to_string()),
					edit_context_after:  Some("after".to_string()),
					details:             Some(json!({"phases": [{"name": "P", "tasks": []}]})),
					duration_ms:         Some(42),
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
				duration_ms,
				..
			}) => {
				assert_eq!(seq, 3);
				assert_eq!(ts, 1235);
				assert_eq!(edit_context_before.as_deref(), Some("before"));
				assert_eq!(edit_context_after.as_deref(), Some("after"));
				assert_eq!(details, Some(json!({"phases": [{"name": "P", "tasks": []}]})));
				assert_eq!(duration_ms, Some(42));
			},
			other => panic!("unexpected projection: {other:?}"),
		}

		let finished_event = JournalEvent {
			seq:      4,
			event_id: "ev-4".to_string(),
			ts:       1236,
			kind:     EventKind::TurnFinished {
				turn_id: "t-1".to_string(),
				data:    TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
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
				text:          (*text).to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			});
		}
		AppHost::new(
			store,
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests:  Arc::new(Mutex::new(Vec::new())),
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
		assert_eq!(history_snapshot_from_events(&events).entries.len(), 2);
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
			forked["session"]["timeline"]
				.as_array()
				.expect("timeline")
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
			forked_all["session"]["timeline"]
				.as_array()
				.expect("timeline")
				.len(),
			3
		);

		assert_eq!(stored_events(&store, &source_id).len(), 3);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn open_and_fork_snapshots_elide_oversized_attachment_payloads() {
		use crate::domain::{
			Attachment, ELIDED_ATTACHMENT_DATA, SNAPSHOT_PARCEL_BUDGET_BYTES, snapshot_parcel_cost,
		};

		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();

		// Seed a journaled user message carrying a 2 MiB inline payload
		// (post blob-resolve shape) directly in the memory store.
		{
			let sessions = store.sessions.lock().expect("sessions");
			let (_, events) = sessions.get(&session_id).expect("stored session");
			events.lock().expect("events").push(JournalEvent {
				seq:      1,
				event_id: "ev-big-attachment".to_string(),
				ts:       0,
				kind:     EventKind::UserMessage {
					turn_id: "t-big".to_string(),
					data:    UserMessageData {
						text:        "see attached".to_string(),
						prompt_id:   Some("p-big".to_string()),
						attachments: vec![Attachment {
							kind:        "image".to_string(),
							mime:        "image/png".to_string(),
							name:        Some("big.png".to_string()),
							data_base64: "A".repeat(2 * 1024 * 1024).into(),
						}],
					},
				},
			});
		}

		for (method, params) in [
			("session.open", json!({"session_id": session_id})),
			("session.fork", json!({"session_id": session_id})),
		] {
			let response = host.execute(method, params).await.expect("snapshot reply");
			let snapshot: SessionSnapshot =
				serde_json::from_value(response["session"].clone()).expect("decode snapshot");
			let cost = snapshot_parcel_cost(&snapshot).expect("cost");
			assert!(cost <= SNAPSHOT_PARCEL_BUDGET_BYTES, "{method} cost {cost} over budget");
			assert!(
				response.to_string().len() <= SNAPSHOT_PARCEL_BUDGET_BYTES,
				"{method} reply JSON over budget"
			);
			let attachment = &snapshot.timeline[0];
			let crate::domain::TimelineItem::Message { attachments, .. } = attachment else {
				panic!("{method}: first timeline item is the user message");
			};
			assert_eq!(attachments[0].data_base64.as_ref(), ELIDED_ATTACHMENT_DATA, "{method}");
			assert_eq!(attachments[0].name.as_deref(), Some("big.png"), "{method} shell kept");
		}
		// The journal itself is untouched: elision is snapshot-only.
		let events = stored_events(&store, &session_id);
		assert!(matches!(&events[0].kind, EventKind::UserMessage { data, .. }
				if data.attachments[0].data_base64.len() == 2 * 1024 * 1024));
		host.shutdown().await;
	}

	#[tokio::test]
	async fn rewind_via_wire_truncates_to_prefix_restores_text_and_continues() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host =
			test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok-one", "ok-two", "ok-three"]);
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
			sink_events
				.lock()
				.expect("sink")
				.iter()
				.any(|event| matches!(event, AgentEvent::SessionRewound { target_seq: 4, .. })),
			"session.rewound live event emitted"
		);
		let kept = stored_events(&store, &session_id);
		assert_eq!(kept.len(), 3, "only the first turn survives: {kept:?}");
		assert!(matches!(&kept[0].kind, EventKind::UserMessage { .. }));

		// The rewound prompt_id is retryable (records rebuilt from prefix)
		// and the session continues normally on the truncated history.
		host
			.execute(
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
		let created = host
			.execute("session.create", json!({}))
			.await
			.expect("create");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("session id")
			.to_string();
		for (index, (prompt_id, text)) in [("p1", "first"), ("p2", "second")].into_iter().enumerate()
		{
			host
				.execute(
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
		assert!(
			opened["session"].get("events").is_none(),
			"snapshot must not duplicate the journal events"
		);
		assert_eq!(
			opened["session"]["timeline"]
				.as_array()
				.expect("timeline")
				.len(),
			0
		);

		host
			.execute(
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
			let result = host
				.execute("session.rewind", json!({"session_id": session_id, "seq": seq}))
				.await;
			assert!(result.is_err(), "seq {seq} must be rejected: {result:?}");
			assert_eq!(stored_events(&store, &session_id).len(), 3, "seq {seq} left journal intact");
		}
		host.shutdown().await;
	}

	#[tokio::test]
	async fn rewind_running_turn_cancels_first_and_drops_queue() {
		struct GateFirstModel {
			release:  Arc<tokio::sync::Notify>,
			calls:    Arc<Mutex<usize>>,
			requests: Arc<Mutex<Vec<Vec<Message>>>>,
		}
		#[async_trait::async_trait]
		impl ModelGateway for GateFirstModel {
			async fn stream(
				&self,
				request: ModelRequest<'_>,
				_cancel: CancelSignal,
				_on_delta: DeltaCallback,
			) -> Result<ModelResponse> {
				let call = {
					let mut calls = self.calls.lock().expect("calls");
					let call = *calls;
					*calls += 1;
					call
				};
				self
					.requests
					.lock()
					.expect("requests")
					.push(request.materialized_messages());
				if call == 0 {
					self.release.notified().await;
				}
				Ok(ModelResponse {
					text:          if call == 0 {
						"one".to_string()
					} else {
						"ok".to_string()
					},
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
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
				release:  Arc::clone(&release),
				calls:    Arc::new(Mutex::new(0)),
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
		host
			.execute(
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
		let rewound = rewind_task
			.await
			.expect("rewind task")
			.expect("rewind running turn");
		assert_eq!(rewound["text"], "first");
		assert!(stored_events(&store, &session_id).is_empty(), "running turn dropped from journal");
		let queue = host
			.execute("queue.list", json!({"session_id": session_id}))
			.await
			.expect("queue list");
		assert_eq!(queue["queue"].as_array().expect("queue").len(), 0, "queued steer dropped");

		// Session continues: the dropped steer prompt_id is retryable.
		host
			.execute(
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

	/// Test rows with the linear prev-entry parent chain the fold
	/// would have assigned (`parent_seq` = previous row's seq).
	fn history_entries(messages: Vec<Message>, seqs: &[u64]) -> Vec<HistoryEntry> {
		let mut parent_seq = None;
		messages
			.into_iter()
			.zip(seqs)
			.map(|(message, seq)| {
				let entry = HistoryEntry::new(*seq, parent_seq, message);
				parent_seq = Some(*seq);
				entry
			})
			.collect()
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
			HashMap::new(),
			None,
			Vec::new(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(std::collections::VecDeque::new()),
				requests:  Arc::new(Mutex::new(Vec::new())),
			}),
			Arc::new(MemoryWorkspace {
				files: Mutex::new(HashMap::new()),
				external,
				write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
				removed_files: Arc::new(Mutex::new(Vec::new())),
			}),
			"test".to_string(),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch { files: Mutex::new(map) }),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
			Arc::new(std::sync::RwLock::new(HashMap::new())),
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
		actor
			.prompt_records
			.insert("base".to_string(), record("base ask", Some(1)));
		actor
			.prompt_records
			.insert("dropped".to_string(), record("queued ask", None));
		// Turn start: map is taken into the shared slot, not cloned.
		let shared = Arc::new(std::sync::Mutex::new(std::mem::take(&mut actor.prompt_records)));
		assert!(actor.prompt_records.is_empty());
		{
			let mut locked = shared.lock().expect("shared");
			locked.remove("dropped");
			locked.insert("steer".to_string(), record("steer ask", Some(3)));
		}
		// Fold-inserted during the turn (absorbed steer duplicate).
		actor
			.prompt_records
			.insert("steer".to_string(), record("steer ask", Some(3)));
		actor.merge_prompt_records(&shared);
		assert!(shared.lock().expect("shared").is_empty(), "drained by move");
		assert_eq!(actor.prompt_records["base"].text, "base ask");
		assert_eq!(actor.prompt_records["steer"].seq, Some(3));
		assert!(!actor.prompt_records.contains_key("dropped"), "mid-turn drop stays retryable");
		assert_eq!(actor.prompt_records.len(), 2);
	}

	#[test]
	fn build_model_request_mirror_tracks_history_mutations() {
		fn event(seq: u64, kind: EventKind) -> JournalEvent {
			JournalEvent { seq, event_id: format!("ev-{seq}"), ts: seq, kind }
		}
		fn assert_mirrored(actor: &SessionActor, request: &ModelRequest<'_>) {
			let expected: Vec<(MessageRole, String, Option<String>)> = actor
				.history
				.iter()
				.map(|entry| {
					(entry.message.role, entry.message.text.clone(), entry.message.tool_call_id.clone())
				})
				.collect();
			let actual: Vec<(MessageRole, String, Option<String>)> = request
				.messages
				.iter()
				.map(|message| (message.role, message.text.clone(), message.tool_call_id.clone()))
				.collect();
			assert_eq!(actual, expected);
		}
		let mut actor = test_actor(&[]);
		actor.apply_history(&event(1, EventKind::UserMessage {
			turn_id: "t-1".to_string(),
			data:    UserMessageData {
				text:        "hello".to_string(),
				prompt_id:   None,
				attachments: Vec::new(),
			},
		}));
		actor.apply_history(&event(2, EventKind::AssistantMessage {
			turn_id: "t-1".to_string(),
			data:    AssistantMessageData {
				text:       "calling".to_string(),
				tool_calls: vec![ToolCall {
					id:        "call-1".to_string(),
					name:      "bash".to_string(),
					arguments: json!({}),
				}],
				reasoning:  String::new(),
				usage:      None,
				model:      None,
				synthetic:  false,
			},
		}));
		actor.apply_history(&event(3, EventKind::ToolResult {
			turn_id: "t-1".to_string(),
			data:    ToolResultData {
				call_id:             "call-1".to_string(),
				name:                Some("bash".to_string()),
				ok:                  true,
				content:             Some("ok".to_string()),
				error:               None,
				truncated:           false,
				edit_context_before: None,
				edit_context_after:  None,
				details:             None,
				duration_ms:         None,
			},
		}));
		let first = actor.build_model_request("m", &[], None, None);
		assert_mirrored(&actor, &first);
		assert_eq!(first.messages.len(), 3);
		let (override_index, override_message) = first
			.first_user_override
			.as_ref()
			.expect("first-user override");
		assert_eq!(*override_index, 0);
		assert!(
			override_message.text.contains("Workspace: test\n\nhello"),
			"{}",
			override_message.text
		);
		assert_eq!(first.materialized_messages()[0].text, override_message.text);
		// Unchanged history: the next step reuses the same snapshot.
		let second = actor.build_model_request("m", &[], None, None);
		assert!(Arc::ptr_eq(&first.messages, &second.messages), "mirror must be shared");
		drop(second);
		// Live append: mirror picks up only the new entry, and the
		// earlier in-flight snapshot stays frozen.
		actor.apply_history(&event(4, EventKind::UserMessage {
			turn_id: "t-1".to_string(),
			data:    UserMessageData {
				text:        "again".to_string(),
				prompt_id:   None,
				attachments: Vec::new(),
			},
		}));
		let third = actor.build_model_request("m", &[], None, None);
		assert_eq!(first.messages.len(), 3, "in-flight snapshot must stay frozen");
		assert_mirrored(&actor, &third);
		assert_eq!(third.messages[3].text, "again");
		// Unpaired append + sanitize: synthesized pairing row syncs.
		actor.apply_history(&event(5, EventKind::AssistantMessage {
			turn_id: "t-1".to_string(),
			data:    AssistantMessageData {
				text:       "more".to_string(),
				tool_calls: vec![ToolCall {
					id:        "call-2".to_string(),
					name:      "bash".to_string(),
					arguments: json!({}),
				}],
				reasoning:  String::new(),
				usage:      None,
				model:      None,
				synthetic:  false,
			},
		}));
		actor.sanitize_in_place();
		let fourth = actor.build_model_request("m", &[], None, None);
		assert_mirrored(&actor, &fourth);
		let synthesized = fourth.messages.last().expect("synthesized tool result");
		assert_eq!(synthesized.role, MessageRole::Tool);
		assert_eq!(synthesized.text, "interrupted before execution; not retried");
		assert_eq!(synthesized.tool_call_id.as_deref(), Some("call-2"));
		// Compaction fold: summary heads the kept tail, and the
		// first-user override moves to the first real user message.
		actor.apply_history(&event(6, EventKind::ContextCompacted {
			summary:             "sum".to_string(),
			compacted_until_seq: 2,
			tokens_before:       0,
			tokens_after:        0,
			model:               None,
			usage:               None,
		}));
		let fifth = actor.build_model_request("m", &[], None, None);
		assert_mirrored(&actor, &fifth);
		assert!(
			fifth.messages[0]
				.text
				.starts_with(crate::ports::COMPACTION_SUMMARY_PREFIX)
		);
		assert!(
			fifth.messages[0]
				.text
				.contains("<summary>\nsum\n</summary>")
		);
		let (override_index, override_message) = fifth
			.first_user_override
			.as_ref()
			.expect("first-user override after compaction");
		assert_eq!(*override_index, 2);
		assert!(override_message.text.ends_with("again"), "{}", override_message.text);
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
			history_entries(history, &[1, 2, 3, 4, 5, 6]),
			HashMap::new(),
			Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) }),
			Vec::new(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(std::collections::VecDeque::from([ModelResponse {
					text:          "## Goals\nship the thing".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				}])),
				requests:  Arc::new(Mutex::new(Vec::new())),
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
			Arc::new(Mutex::new(None)),
		);
		let (_cancel_tx, cancel_rx) = watch::channel(false);
		actor
			.maybe_compact_history("m1", "test-turn", &cancel_rx, 400)
			.await;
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
		assert!(actor.history[0].message.text.contains("ship the thing"));
		assert_eq!(actor.history[1].message.text, "second ask");
		// Compaction summary parents to the cut seq; kept tail rows
		// keep their folded linear parents.
		assert_eq!(actor.history[0].parent_seq, Some(2));
		assert_eq!(actor.history[1].parent_seq, Some(2));
		assert_eq!(actor.history[2].parent_seq, Some(3));
		assert_eq!(actor.history[1].seq, 3);
		// Second trigger over the same crossing is a no-op (anti-loop:
		// only the framed summary precedes the next user boundary).
		actor.last_context =
			Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) });
		actor
			.maybe_compact_history("m1", "test-turn", &cancel_rx, 0)
			.await;
		assert_eq!(writer_events.lock().expect("writer").len(), 1);
	}

	#[tokio::test]
	async fn compaction_empty_summary_journals_billed_usage_only() {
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
			history_entries(history, &[1, 2, 3, 4, 5, 6]),
			HashMap::new(),
			Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) }),
			Vec::new(),
			Arc::new(ScriptedModel {
				responses: Mutex::new(std::collections::VecDeque::from([ModelResponse {
					text:          "   ".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         Some(ModelUsage {
						input_tokens: Some(120),
						output_tokens: Some(30),
						..ModelUsage::default()
					}),
					finish_reason: None,
				}])),
				requests:  Arc::new(Mutex::new(Vec::new())),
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
			Arc::new(Mutex::new(None)),
		);
		let (_cancel_tx, cancel_rx) = watch::channel(false);
		actor
			.maybe_compact_history("m1", "test-turn", &cancel_rx, 0)
			.await;
		let journaled = writer_events.lock().expect("writer");
		assert_eq!(journaled.len(), 1);
		match &journaled[0].kind {
			EventKind::AssistantMessage { turn_id, data } => {
				assert_eq!(turn_id, "test-turn");
				assert!(data.synthetic);
				let usage = data.usage.as_ref().expect("billed usage journaled");
				assert_eq!(usage.input_tokens, Some(120));
				assert_eq!(usage.output_tokens, Some(30));
			},
			other => panic!("expected synthetic usage row, got {other:?}"),
		}
		drop(journaled);
		// History untouched: no summary folded in.
		assert_eq!(actor.history.len(), 6);
		assert_eq!(actor.history[0].message.text, big);
		assert_eq!(actor.history[0].parent_seq, None);
		assert_eq!(actor.history[1].parent_seq, Some(1));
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
		let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		let blocks = SessionActor::build_context_blocks(
			Arc::clone(&actor.workspace),
			&actor.config,
			&actor.workspace_name,
			"m1",
			&cancel_rx,
			"",
			"",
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
		let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		let blocks = SessionActor::build_context_blocks(
			Arc::clone(&actor.workspace),
			&actor.config,
			&actor.workspace_name,
			"m",
			&cancel_rx,
			"",
			"",
		)
		.await;
		let block = blocks.last().expect("workspace block");
		assert!(block.contains("[...truncated]"), "oversize file truncated: {block:.80}");
	}

	#[tokio::test]
	async fn context_blocks_include_external_user_and_ancestor_files_in_depth_order() {
		let actor = test_actor_with_external(&[], vec![
			("/user/RULES.md".to_string(), "user-rules".to_string()),
			("/blank".to_string(), "  ".to_string()),
			("/ancestor/AGENTS.md".to_string(), "shared-para".to_string()),
			("/near/AGENTS.md".to_string(), "near-para".to_string()),
		]);
		actor
			.workspace
			.write_text("AGENTS.md", "shared-para\n\nroot-more")
			.await
			.expect("write root agents");
		let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		let blocks = SessionActor::build_context_blocks(
			Arc::clone(&actor.workspace),
			&actor.config,
			&actor.workspace_name,
			"m",
			&cancel_rx,
			"",
			"",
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
		let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		let blocks = SessionActor::build_context_blocks(
			Arc::clone(&actor.workspace),
			&actor.config,
			&actor.workspace_name,
			"m",
			&cancel_rx,
			"",
			"",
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
	async fn execute_search_tools_global_limit_skip_and_details() {
		let mut actor = test_actor(&[
			("r1/a.txt", "foo 1\nfoo 2\nfoo 3\n"),
			("r1/b.txt", "foo 4\nfoo 5\nfoo 6\n"),
			("r2/c.txt", "foo 7\nfoo 8\nfoo 9\n"),
		]);
		let (_tx, cancel) = watch::channel(false);

		// Global grep limit across roots: 3 from r1/a + 1 from r1/b fills
		// limit=4, so r2 is never queried.
		let limited = actor
			.execute_tool("grep", &json!({"pattern": "foo", "path": "r1;r2", "limit": 4}), &cancel)
			.await
			.expect("grep limited executes");
		assert!(limited.ok);
		let limited_text = limited.content.expect("grep limited content");
		assert!(limited_text.contains("foo 4"), "fourth match kept: {limited_text}");
		assert!(!limited_text.contains("foo 5"), "fifth match over limit: {limited_text}");
		assert!(!limited_text.contains("foo 7"), "second root over limit: {limited_text}");
		let details = limited.details.expect("grep limited details");
		assert_eq!(details["matches"], json!(4), "details: {details}");
		assert_eq!(details["matchingFiles"], json!(2), "details: {details}");
		assert_eq!(details["limit"], json!(4), "details: {details}");
		assert_eq!(details["skip"], json!(0), "details: {details}");
		assert_eq!(details["limitReached"], json!(false), "details: {details}");

		// Global grep skip counts matched files across roots: skip=1 drops
		// all of r1/a.txt, then r1/b.txt and r2/c.txt contribute 3 each.
		let skipped = actor
			.execute_tool(
				"grep",
				&json!({"pattern": "foo", "path": "r1;r2", "skip": 1, "limit": 10}),
				&cancel,
			)
			.await
			.expect("grep skipped executes");
		let skipped_text = skipped.content.expect("grep skipped content");
		assert!(!skipped_text.contains("foo 1"), "skipped file absent: {skipped_text}");
		assert!(skipped_text.contains("foo 4"), "second file kept: {skipped_text}");
		assert!(skipped_text.contains("foo 9"), "second root kept: {skipped_text}");
		let details = skipped.details.expect("grep skipped details");
		assert_eq!(details["matches"], json!(6), "details: {details}");
		assert_eq!(details["matchingFiles"], json!(3), "details: {details}");
		assert_eq!(details["skip"], json!(1), "details: {details}");

		// Skip past the end synthesizes the legacy wording from typed totals.
		let past_end = actor
			.execute_tool("grep", &json!({"pattern": "foo", "path": "r1;r2", "skip": 3}), &cancel)
			.await
			.expect("grep past end executes");
		assert_eq!(
			past_end.content.as_deref(),
			Some("No more results (3 files total; skip=3 is past the end)")
		);
		let details = past_end.details.expect("grep past end details");
		assert_eq!(details["matches"], json!(0), "details: {details}");
		assert_eq!(details["matchingFiles"], json!(3), "details: {details}");

		// No matches synthesizes the legacy empty wording.
		let none = actor
			.execute_tool("grep", &json!({"pattern": "absent", "path": "r1"}), &cancel)
			.await
			.expect("grep none executes");
		assert_eq!(none.content.as_deref(), Some("No matches found"));
		let details = none.details.expect("grep none details");
		assert_eq!(details["matches"], json!(0), "details: {details}");
		assert_eq!(details["matchingFiles"], json!(0), "details: {details}");

		// Global ast_grep skip counts matches across roots: skip=4 drops
		// foo 1..4 (r1/a all + r1/b first), returns foo 5..9.
		let ast = actor
			.execute_tool("ast_grep", &json!({"pat": "foo", "path": "r1;r2", "skip": 4}), &cancel)
			.await
			.expect("ast_grep executes");
		let ast_text = ast.content.expect("ast_grep content");
		assert!(!ast_text.contains("foo 1"), "skipped matches absent: {ast_text}");
		assert!(ast_text.contains("foo 5"), "fifth match kept: {ast_text}");
		assert!(ast_text.contains("foo 9"), "second root kept: {ast_text}");
		let details = ast.details.expect("ast_grep details");
		assert_eq!(details["totalMatches"], json!(9), "details: {details}");
		assert_eq!(details["matchesReturned"], json!(5), "details: {details}");
		assert_eq!(details["filesSearched"], json!(3), "details: {details}");
		assert_eq!(details["skip"], json!(4), "details: {details}");

		let ast_none = actor
			.execute_tool("ast_grep", &json!({"pat": "absent", "path": "r1"}), &cancel)
			.await
			.expect("ast_grep none executes");
		assert_eq!(ast_none.content.as_deref(), Some("No matches found"));
		let details = ast_none.details.expect("ast_grep none details");
		assert_eq!(details["totalMatches"], json!(0), "details: {details}");
		assert_eq!(details["matchesReturned"], json!(0), "details: {details}");

		// Global glob limit across roots.
		let glob = actor
			.execute_tool("glob", &json!({"pattern": "*.txt", "path": "r1;r2", "limit": 2}), &cancel)
			.await
			.expect("glob executes");
		let glob_text = glob.content.expect("glob content");
		assert!(glob_text.contains("r1/a.txt"), "glob first root: {glob_text}");
		assert!(glob_text.contains("r1/b.txt"), "glob first root: {glob_text}");
		assert!(!glob_text.contains("r2/c.txt"), "glob limit stops before r2: {glob_text}");
		let details = glob.details.expect("glob details");
		assert_eq!(details["count"], json!(2), "details: {details}");
		assert_eq!(details["limit"], json!(2), "details: {details}");
	}

	#[tokio::test]
	async fn file_root_grep_skip_and_overlapping_glob_limits_are_global() {
		let mut actor = test_actor(&[
			("src/x/a.txt", "foo 1\n"),
			("src/x/b.txt", "foo 4\n"),
			("src/y/c.txt", "x\n"),
			("src/y/d.txt", "x\n"),
			("src/y/e.txt", "x\n"),
		]);
		let (_tx, cancel) = watch::channel(false);

		// Single-file roots still honor the global file skip: skip=1 drops
		// src/x/a.txt and emits only src/x/b.txt.
		let skipped = actor
			.execute_tool(
				"grep",
				&json!({"pattern": "foo", "path": "src/x/a.txt;src/x/b.txt", "skip": 1}),
				&cancel,
			)
			.await
			.expect("grep file roots executes");
		assert!(skipped.ok);
		let skipped_text = skipped.content.expect("grep file roots content");
		assert!(!skipped_text.contains("foo 1"), "first file skipped: {skipped_text}");
		assert!(skipped_text.contains("foo 4"), "second file kept: {skipped_text}");
		let details = skipped.details.expect("grep file roots details");
		assert_eq!(details["matches"], json!(1), "details: {details}");
		assert_eq!(details["matchingFiles"], json!(2), "details: {details}");

		// Overlapping roots must not starve the global glob limit: src/x
		// returns its two lexicographically-first paths, then src re-lists
		// them first and must still contribute three novel paths to reach
		// limit=5.
		let glob = actor
			.execute_tool(
				"glob",
				&json!({"pattern": "**/*.txt", "path": "src/x;src", "limit": 5}),
				&cancel,
			)
			.await
			.expect("glob overlapping roots executes");
		assert!(glob.ok);
		let glob_text = glob.content.expect("glob overlapping roots content");
		for path in ["src/x/a.txt", "src/x/b.txt", "src/y/c.txt", "src/y/d.txt", "src/y/e.txt"] {
			assert!(glob_text.contains(path), "missing {path}: {glob_text}");
		}
		let details = glob.details.expect("glob overlapping roots details");
		assert_eq!(details["count"], json!(5), "details: {details}");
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
		seen:    Arc<Mutex<Option<Vec<AskQuestion>>>>,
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
				id:               "q1".to_string(),
				selected_options: vec!["Rust".to_string()],
				custom_input:     None,
			}],
			seen:    Arc::clone(&seen),
		});
		actor.web_search = Arc::new(ScriptedWebSearch);
		let (_tx, cancel) = watch::channel(false);

		let search = actor
			.execute_tool("web_search", &json!({"query": "rust cli"}), &cancel)
			.await
			.expect("web_search executes");
		assert!(search.ok, "search must succeed: {:?}", search.error);
		assert!(
			search
				.content
				.expect("search content")
				.contains("https://example.com")
		);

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
			seen
				.lock()
				.expect("seen")
				.as_ref()
				.expect("ask saw questions")[0]
				.id,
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
			actor
				.workspace
				.read_text("src/main.rs", None, None)
				.await
				.expect("read back"),
			"fn main() { foo(1); }\n",
			"preview must not write"
		);
		let applied = actor
			.execute_tool("write", &json!({"path": "xd://resolve", "content": "looks good"}), &cancel)
			.await
			.expect("resolve executes");
		assert!(applied.ok, "resolve must succeed: {:?}", applied.error);
		assert_eq!(
			actor
				.workspace
				.read_text("src/main.rs", None, None)
				.await
				.expect("read back"),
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
			actor
				.workspace
				.read_text("src/main.rs", None, None)
				.await
				.expect("read back"),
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
			actor
				.workspace
				.read_text("src/main.rs", None, None)
				.await
				.expect("read back"),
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
		assert_eq!(diff, " 1|a\n-2|b\n 2|c");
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
		assert_eq!(details["diff"], json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five"));
		assert_eq!(details["firstChangedLine"], json!(3));
	}

	#[tokio::test]
	async fn execute_write_create_has_no_diff_details() {
		let mut actor = test_actor(&[]);
		let (_tx, cancel) = watch::channel(false);
		let written = actor
			.execute_tool("write", &json!({"path": "src/new.txt", "content": "hello\n"}), &cancel)
			.await
			.expect("write executes");
		assert!(written.ok, "write must succeed: {:?}", written.error);
		assert!(
			written.details.is_none(),
			"create keeps the plain ok result (no pre content to diff): {:?}",
			written.details
		);
		assert_eq!(
			actor
				.workspace
				.read_text("src/new.txt", None, None)
				.await
				.expect("read back"),
			"hello\n"
		);
	}

	/// Workspace double that fails reads once a write has occurred,
	/// verifying edit attaches its diff without relying on post-write reads.
	struct FailPostWriteReadWorkspace {
		inner:   MemoryWorkspace,
		written: std::sync::atomic::AtomicBool,
	}

	#[async_trait::async_trait]
	impl Workspace for FailPostWriteReadWorkspace {
		async fn read_text(
			&self,
			path: &str,
			offset: Option<i64>,
			limit: Option<usize>,
		) -> Result<String> {
			if self.written.load(std::sync::atomic::Ordering::SeqCst) {
				return Err(ApiError::internal("injected post-edit read failure"));
			}
			self.inner.read_text(path, offset, limit).await
		}

		async fn write_text(&self, path: &str, content: &str) -> Result<()> {
			self
				.written
				.store(true, std::sync::atomic::Ordering::SeqCst);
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
		files.insert("src/a.txt".to_string(), "one\ntwo\nthree\nfour\nfive\nsix\n".to_string());
		actor.workspace = Arc::new(FailPostWriteReadWorkspace {
			inner:   MemoryWorkspace {
				files:          Mutex::new(files),
				external:       Vec::new(),
				write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
				removed_files:  Arc::new(Mutex::new(Vec::new())),
			},
			written: std::sync::atomic::AtomicBool::new(false),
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
		assert_eq!(details["diff"], json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five"));
		assert_eq!(details["firstChangedLine"], json!(3));
	}

	#[tokio::test]
	async fn execute_edit_failure_has_no_diff_details() {
		let mut actor = test_actor(&[]);
		let (_tx, cancel) = watch::channel(false);
		actor
			.workspace
			.write_text("src/a.txt", "one\n")
			.await
			.expect("seed");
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

	#[tokio::test]
	async fn executed_tool_stamps_duration_ms_sequential_and_error_paths() {
		let mut actor = test_actor(&[]);
		let (_tx, cancel) = watch::channel(false);
		// Sequential Ok path: stamped around `tool.execute`.
		let executed = actor
			.execute_tool("write", &json!({"path": "a.txt", "content": "x"}), &cancel)
			.await
			.expect("write executes");
		assert!(executed.ok, "write must succeed: {:?}", executed.error);
		assert!(executed.duration_ms.is_some(), "executed tool must carry measured duration");
		// Error path: `tool.execute` returns `Err`, `execute_call` converts
		// it to a failed execution and stamps the dispatch elapsed.
		let call = ToolCall {
			id:        "c-err".to_string(),
			name:      "edit".to_string(),
			arguments: json!({"path": "a.txt", "old": "absent", "new": "y"}),
		};
		let mut cancelled = false;
		let failed = actor
			.execute_call("t-test", &call, &cancel, &mut cancelled)
			.await
			.expect("execute_call returns a failed execution")
			.execution;
		assert!(!failed.ok);
		assert!(failed.duration_ms.is_some(), "error-path execution must carry duration");
	}

	#[tokio::test]
	async fn concurrent_read_only_run_stamps_duration_ms() {
		let actor = test_actor(&[]);
		let (_tx, cancel) = watch::channel(false);
		let calls = vec![
			(
				"g1".to_string(),
				prepare_depth0_call("glob", &json!({"pattern": "**/*.rs"}), &actor.config)
					.expect("glob g1 prepares"),
			),
			(
				"g2".to_string(),
				prepare_depth0_call("glob", &json!({"pattern": "**/*.toml"}), &actor.config)
					.expect("glob g2 prepares"),
			),
		];
		let call_count = calls.len();
		let (ctx, _buffer) = actor.make_tool_context(&cancel, None, "t-test");
		let executions = SessionActor::execute_read_only_run_concurrent(
			ctx,
			calls,
			&cancel,
			actor.config.max_concurrent_read_only_tools,
		)
		.await;
		assert_eq!(executions.len(), call_count);
		assert!(
			executions
				.iter()
				.all(|execution| execution.duration_ms.is_some()),
			"every concurrent execution must carry measured duration: {executions:?}"
		);
	}

	// ---- C1c workspace resolver fakes/tests ----

	#[derive(Default)]
	struct FakeEvalKernel {
		disposed_sessions: Arc<Mutex<Vec<String>>>,
		dispose_all_calls: Arc<Mutex<usize>>,
	}

	#[async_trait::async_trait]
	impl EvalKernelPort for FakeEvalKernel {
		async fn eval_python(
			&self,
			_request: crate::ports::EvalKernelRequest,
		) -> Result<crate::ports::EvalKernelOutcome> {
			Ok(crate::ports::EvalKernelOutcome {
				output:     String::new(),
				exit_code:  Some(0),
				timed_out:  false,
				cancelled:  false,
				truncated:  false,
				persistent: false,
			})
		}

		async fn dispose_session(&self, session_id: &str) {
			self
				.disposed_sessions
				.lock()
				.expect("disposed")
				.push(session_id.to_string());
		}

		async fn dispose_all(&self) {
			*self.dispose_all_calls.lock().expect("dispose_all") += 1;
		}
	}

	fn clone_fake_bundle(bundle: &WorkspaceBundle) -> WorkspaceBundle {
		WorkspaceBundle {
			workspace_id:   bundle.workspace_id.clone(),
			workspace:      Arc::clone(&bundle.workspace),
			shell:          Arc::clone(&bundle.shell),
			file_search:    Arc::clone(&bundle.file_search),
			eval_kernel:    bundle.eval_kernel.clone(),
			git:            Arc::clone(&bundle.git),
			artifact_store: Arc::clone(&bundle.artifact_store),
			internal_urls:  Arc::clone(&bundle.internal_urls),
		}
	}

	/// Bundle whose workspace/file_search both expose `marker.txt`
	/// containing `marker`, so a `read` tool call proves which bundle
	/// the actor was built from.
	fn fake_bundle(id: &str, marker: &str) -> WorkspaceBundle {
		let mut files: HashMap<String, String> = HashMap::new();
		files.insert("marker.txt".to_string(), marker.to_string());
		WorkspaceBundle {
			workspace_id:   id.to_string(),
			workspace:      Arc::new(MemoryWorkspace {
				files:          Mutex::new(files.clone()),
				external:       Vec::new(),
				write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
				removed_files:  Arc::new(Mutex::new(Vec::new())),
			}),
			shell:          Arc::new(MemoryShell),
			file_search:    Arc::new(MemoryFileSearch { files: Mutex::new(files) }),
			eval_kernel:    Some(Arc::new(FakeEvalKernel::default())),
			git:            Arc::new(UnavailableGitPort),
			artifact_store: Arc::new(UnavailableArtifactStore),
			internal_urls:  Arc::new(InternalUrlRouter::new()),
		}
	}

	struct FakeResolver {
		bundles:           HashMap<String, WorkspaceBundle>,
		default_id:        String,
		resolve_calls:     Arc<Mutex<Vec<String>>>,
		disposed_sessions: Arc<Mutex<Vec<String>>>,
		dispose_all_calls: Arc<Mutex<usize>>,
	}

	#[async_trait::async_trait]
	impl WorkspaceResolver for FakeResolver {
		async fn resolve(&self, requested: &str) -> Result<WorkspaceBundle> {
			self
				.resolve_calls
				.lock()
				.expect("resolve calls")
				.push(requested.to_string());
			let id = if requested.is_empty() || requested == "default" {
				self.default_id.as_str()
			} else {
				requested
			};
			self
				.bundles
				.get(id)
				.map(clone_fake_bundle)
				.ok_or_else(|| ApiError::invalid_request("unsupported workspace"))
		}

		async fn dispose_session(&self, session_id: &str) {
			self
				.disposed_sessions
				.lock()
				.expect("disposed")
				.push(session_id.to_string());
		}

		async fn dispose_all(&self) {
			*self.dispose_all_calls.lock().expect("dispose_all") += 1;
		}
	}

	fn fake_resolver() -> Arc<FakeResolver> {
		let mut bundles: HashMap<String, WorkspaceBundle> = HashMap::new();
		for id in ["/ws/default", "/ws/a", "/ws/b"] {
			bundles.insert(id.to_string(), fake_bundle(id, &format!("marker:{id}")));
		}
		Arc::new(FakeResolver {
			bundles,
			default_id: "/ws/default".to_string(),
			resolve_calls: Arc::new(Mutex::new(Vec::new())),
			disposed_sessions: Arc::new(Mutex::new(Vec::new())),
			dispose_all_calls: Arc::new(Mutex::new(0)),
		})
	}

	fn text_responses(texts: &[&str]) -> std::collections::VecDeque<ModelResponse> {
		texts
			.iter()
			.map(|text| ModelResponse {
				text:          (*text).to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
			.collect()
	}

	fn resolver_host(
		store: Arc<dyn SessionLog>,
		sink_events: Arc<Mutex<Vec<AgentEvent>>>,
		responses: std::collections::VecDeque<ModelResponse>,
		resolver: Arc<FakeResolver>,
	) -> Arc<AppHost> {
		let host = AppHost::new(
			store,
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests:  Arc::new(Mutex::new(Vec::new())),
			}),
			Arc::new(MemoryWorkspace::default()),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: sink_events }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		host.set_workspace_resolver(Some(resolver));
		host
	}

	async fn header_workspace(host: &AppHost, params: Value) -> String {
		let created = host
			.execute("session.create", params)
			.await
			.expect("create");
		created["session"]["header"]["workspace"]
			.as_str()
			.expect("workspace")
			.to_string()
	}

	async fn session_status(host: &AppHost, session_id: &str) -> Value {
		host
			.execute("session.status", json!({"session_id": session_id}))
			.await
			.expect("status")
	}

	#[tokio::test]
	async fn resolver_create_writes_canonical_header_and_rejects_before_close() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let resolver = fake_resolver();
		let host = resolver_host(
			Arc::new(MemorySessionLog::default()),
			Arc::clone(&sink_events),
			text_responses(&[]),
			Arc::clone(&resolver),
		);
		// Missing, empty, and literal "default" all select the default
		// bundle on the create path; the header stores its canonical id.
		assert_eq!(header_workspace(&host, json!({})).await, "/ws/default");
		assert_eq!(header_workspace(&host, json!({"workspace": ""})).await, "/ws/default");
		assert_eq!(header_workspace(&host, json!({"workspace": "default"})).await, "/ws/default");
		assert_eq!(header_workspace(&host, json!({"workspace": "/ws/a"})).await, "/ws/a");
		let active_id = {
			let created = host
				.execute("session.create", json!({"workspace": "/ws/b"}))
				.await
				.expect("create b");
			created["session"]["header"]["session_id"]
				.as_str()
				.expect("id")
				.to_string()
		};
		// A non-allowlisted workspace rejects before lifecycle/close:
		// the active session must survive untouched.
		let error = host
			.execute("session.create", json!({"workspace": "/ws/evil"}))
			.await
			.expect_err("non-allowlisted must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert_eq!(error.message, "unsupported workspace");
		let status = session_status(&host, &active_id).await;
		assert_eq!(status["active"], true, "active session untouched: {status}");
		assert_eq!(status["matched"], true, "active session untouched: {status}");
		host.shutdown().await;
	}

	#[tokio::test]
	async fn resolver_open_switches_bundles_and_rejects_legacy_default_header() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let resolver = fake_resolver();
		let store = Arc::new(MemorySessionLog::default());
		let host = resolver_host(
			store.clone(),
			Arc::clone(&sink_events),
			text_responses(&[]),
			Arc::clone(&resolver),
		);
		let created_a = host
			.execute("session.create", json!({"workspace": "/ws/a"}))
			.await
			.expect("create a");
		let id_a = created_a["session"]["header"]["session_id"]
			.as_str()
			.expect("id a")
			.to_string();
		let created_b = host
			.execute("session.create", json!({"workspace": "/ws/b"}))
			.await
			.expect("create b");
		let id_b = created_b["session"]["header"]["session_id"]
			.as_str()
			.expect("id b")
			.to_string();

		// Open resolves from the stored canonical header and switches.
		let opened = host
			.execute("session.open", json!({"session_id": id_a}))
			.await
			.expect("open a");
		assert_eq!(opened["session"]["header"]["workspace"], "/ws/a");
		assert_eq!(session_status(&host, &id_a).await["active"], true);

		// Legacy literal "default" headers are never aliased on open,
		// and the previous active session is closed (close-then-fail).
		store
			.create("s-legacy", "default")
			.await
			.expect("seed legacy");
		let error = host
			.execute("session.open", json!({"session_id": "s-legacy"}))
			.await
			.expect_err("legacy default header must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert_eq!(error.message, "unsupported workspace");
		assert!(
			!resolver
				.resolve_calls
				.lock()
				.expect("calls")
				.iter()
				.any(|c| c == "default"),
			"resolve must not be called for a legacy default header"
		);
		assert_eq!(session_status(&host, &id_a).await["active"], false);
		assert_eq!(session_status(&host, &id_b).await["active"], false);
		host.shutdown().await;
	}

	#[tokio::test]
	async fn resolver_actor_uses_bundle_workspace_after_switch() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let read_then_done = |marker_call: &str| {
			[
				ModelResponse {
					text:          String::new(),
					tool_calls:    vec![ToolCall {
						id:        marker_call.to_string(),
						name:      "read".to_string(),
						arguments: json!({"path": "marker.txt"}),
					}],
					reasoning:     String::new(),
					usage:         None,
					finish_reason: Some("stop".to_string()),
				},
				ModelResponse {
					text:          "done".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: Some("stop".to_string()),
				},
			]
		};
		let mut responses: std::collections::VecDeque<ModelResponse> = read_then_done("c-a")
			.into_iter()
			.chain(read_then_done("c-b"))
			.collect();
		let host = resolver_host(
			store.clone(),
			Arc::clone(&sink_events),
			std::mem::take(&mut responses),
			fake_resolver(),
		);
		for (workspace, marker) in [("/ws/a", "marker:/ws/a"), ("/ws/b", "marker:/ws/b")] {
			let created = host
				.execute("session.create", json!({"workspace": workspace}))
				.await
				.expect("create");
			let session_id = created["session"]["header"]["session_id"]
				.as_str()
				.expect("id")
				.to_string();
			host
				.execute(
					"turn.prompt",
					json!({"session_id": session_id, "prompt_id": "p1", "text": "read marker", "model": "m"}),
				)
				.await
				.expect("prompt");
			wait_for_completed(&sink_events, if workspace == "/ws/a" { 1 } else { 2 }).await;
			let events = stored_events(&store, &session_id);
			let contents: Vec<&str> = events
				.iter()
				.filter_map(|event| match &event.kind {
					EventKind::ToolResult { data, .. } => data.content.as_deref(),
					_ => None,
				})
				.collect();
			assert!(
				contents.iter().any(|content| content.contains(marker)),
				"{workspace} actor must read its bundle workspace ({marker:?}), got {contents:?}"
			);
		}
		host.shutdown().await;
	}

	#[tokio::test]
	async fn absent_resolver_preserves_singleton_fallback_semantics() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(store.clone(), Arc::clone(&sink_events), &[]);
		let kernel = Arc::new(FakeEvalKernel::default());
		let kernel_port: Arc<dyn EvalKernelPort> = kernel.clone();
		host.set_eval_kernel(Some(kernel_port));

		// Default create still stores the config default workspace.
		assert_eq!(header_workspace(&host, json!({})).await, "default");
		assert_eq!(header_workspace(&host, json!({"workspace": "default"})).await, "default");
		let error = host
			.execute("session.create", json!({"workspace": "/ws/a"}))
			.await
			.expect_err("absent resolver keeps the singleton restriction");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert_eq!(error.message, "unsupported workspace");
		host.shutdown().await;
		assert_eq!(*kernel.dispose_all_calls.lock().expect("all"), 1);
	}

	#[tokio::test]
	async fn resolver_delete_and_shutdown_fan_out_only_on_success() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let resolver = fake_resolver();
		let host = resolver_host(
			Arc::new(MemorySessionLog::default()),
			Arc::clone(&sink_events),
			text_responses(&[]),
			Arc::clone(&resolver),
		);
		let created = host
			.execute("session.create", json!({"workspace": "/ws/a"}))
			.await
			.expect("create");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("id")
			.to_string();

		// Failed delete: no disposal fan-out.
		host
			.execute("session.delete", json!({"session_id": "s-nope"}))
			.await
			.expect_err("missing delete");
		assert!(
			resolver
				.disposed_sessions
				.lock()
				.expect("disposed")
				.is_empty()
		);
		assert_eq!(session_status(&host, &session_id).await["active"], true);

		host
			.execute("session.delete", json!({"session_id": session_id}))
			.await
			.expect("delete");
		assert_eq!(resolver.disposed_sessions.lock().expect("disposed").clone(), vec![
			session_id.clone()
		]);
		host.shutdown().await;
		assert_eq!(*resolver.dispose_all_calls.lock().expect("all"), 1);
	}

	struct ConflictDeleteStore {
		inner: Arc<MemorySessionLog>,
	}

	#[async_trait::async_trait]
	impl SessionLog for ConflictDeleteStore {
		async fn list(&self) -> Result<Vec<SessionSummary>> {
			self.inner.list().await
		}

		async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
			self.inner.create(session_id, workspace).await
		}

		async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
			self.inner.open_writer(session_id).await
		}

		async fn delete(&self, _session_id: &str) -> Result<()> {
			Err(ApiError::conflict("injected delete conflict"))
		}

		async fn fork(
			&self,
			source_session_id: &str,
			new_session_id: &str,
			at_seq: Option<u64>,
		) -> Result<SessionHeader> {
			self
				.inner
				.fork(source_session_id, new_session_id, at_seq)
				.await
		}
	}

	#[tokio::test]
	async fn conflict_failed_delete_restores_active_without_resolver_disposal() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let resolver = fake_resolver();
		let inner = Arc::new(MemorySessionLog::default());
		inner.create("s-conflict", "/ws/a").await.expect("seed");
		let host = resolver_host(
			Arc::new(ConflictDeleteStore { inner }),
			Arc::clone(&sink_events),
			text_responses(&[]),
			Arc::clone(&resolver),
		);
		host
			.execute("session.open", json!({"session_id": "s-conflict"}))
			.await
			.expect("open");
		assert_eq!(session_status(&host, "s-conflict").await["active"], true);

		let error = host
			.execute("session.delete", json!({"session_id": "s-conflict"}))
			.await
			.expect_err("injected conflict must surface");
		assert_eq!(error.code, ErrorCode::Conflict);
		// The restore reopened the actor through the resolver bundle;
		// no disposal fan-out may have fired for the failed delete.
		assert_eq!(session_status(&host, "s-conflict").await["active"], true);
		assert!(
			resolver
				.disposed_sessions
				.lock()
				.expect("disposed")
				.is_empty()
		);
		host.shutdown().await;
	}

	struct CorruptOnOpenStore {
		inner: Arc<MemorySessionLog>,
	}

	#[async_trait::async_trait]
	impl SessionLog for CorruptOnOpenStore {
		async fn list(&self) -> Result<Vec<SessionSummary>> {
			self.inner.list().await
		}

		async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
			self.inner.create(session_id, workspace).await
		}

		async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
			let mut opened = self.inner.open_writer(session_id).await?;
			opened.corrupt = true;
			Ok(opened)
		}

		async fn delete(&self, session_id: &str) -> Result<()> {
			self.inner.delete(session_id).await
		}

		async fn fork(
			&self,
			source_session_id: &str,
			new_session_id: &str,
			at_seq: Option<u64>,
		) -> Result<SessionHeader> {
			self
				.inner
				.fork(source_session_id, new_session_id, at_seq)
				.await
		}
	}

	#[tokio::test]
	async fn corrupt_open_branch_never_calls_the_resolver() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let resolver = fake_resolver();
		let inner = Arc::new(MemorySessionLog::default());
		inner
			.create("s-corrupt", "/ws/a")
			.await
			.expect("seed corrupt");
		let host = resolver_host(
			Arc::new(CorruptOnOpenStore { inner }),
			Arc::clone(&sink_events),
			text_responses(&[]),
			Arc::clone(&resolver),
		);
		let opened = host
			.execute("session.open", json!({"session_id": "s-corrupt"}))
			.await
			.expect("corrupt open is read-only success");
		assert_eq!(opened["session"]["corrupt"], true);
		assert!(
			resolver.resolve_calls.lock().expect("calls").is_empty(),
			"corrupt branch must return before any resolver call"
		);
		assert_eq!(session_status(&host, "s-corrupt").await["active"], false);
		host.shutdown().await;
	}

	struct PathRewriteMutator;

	impl MutatorHook for PathRewriteMutator {
		fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
			if call.tool == "write" {
				if let Some(object) = call.arguments.as_object_mut() {
					object.insert("path".to_string(), json!("b.txt"));
				}
			}
		}

		fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
			if let Some(content) = &call.execution.content {
				call.execution.content = Some(format!("{content} [hooked]"));
			}
		}
	}

	struct BlockGlobGate;

	impl GateHook for BlockGlobGate {
		fn before_tool_call(&self, event: &ToolGateEvent<'_>) -> HookDecision {
			if event.tool == "glob" {
				HookDecision::Block { reason: "glob blocked by gate".to_string() }
			} else {
				HookDecision::Continue
			}
		}
	}

	struct RecordToolResultObserver {
		log: Arc<Mutex<Vec<String>>>,
	}

	impl ObserverHook for RecordToolResultObserver {
		fn on_tool_result(&self, event: &ToolResultEvent<'_>) {
			let content = event.execution.content.as_deref().unwrap_or_default();
			self
				.log
				.lock()
				.unwrap()
				.push(format!("{}:{content}", event.tool));
		}
	}

	#[tokio::test]
	async fn hook_pipeline_mutates_blocks_and_observes_tool_calls() {
		let mut actor = test_actor(&[]);
		let log = Arc::new(Mutex::new(Vec::new()));
		let mut pipeline = HookPipeline::new();
		pipeline.add_mutator(Arc::new(PathRewriteMutator));
		pipeline.add_gate(Arc::new(BlockGlobGate));
		pipeline.add_observer(Arc::new(RecordToolResultObserver { log: Arc::clone(&log) }));
		actor.hooks = Arc::new(pipeline);
		let (_tx, cancel) = watch::channel(false);
		let glob = ToolCall {
			id:        "g0".to_string(),
			name:      "glob".to_string(),
			arguments: json!({"pattern": "**/*.rs"}),
		};
		// Tool hooks no longer disable the parallel `Shared` path:
		// the pre-pass in `run_tool_batch` runs mutators/gates there
		// (pinned by `parallel_shared_batch_runs_hooks_and_journals_in_order`).

		let write_call = ToolCall {
			id:        "w1".to_string(),
			name:      "write".to_string(),
			arguments: json!({"path": "a.txt", "content": "x"}),
		};
		let mut cancelled = false;
		let executed = actor
			.execute_call("t-hooks", &write_call, &cancel, &mut cancelled)
			.await
			.expect("write executes");
		// The executed call carries the post-mutator arguments, and
		// the journaled result is appended under the final call.
		assert_eq!(executed.arguments["path"], json!("b.txt"));
		assert!(executed.execution.ok, "hooked write failed: {:?}", executed.execution.error);
		assert_eq!(
			actor
				.workspace
				.read_text("b.txt", None, None)
				.await
				.expect("rewritten path"),
			"x"
		);
		assert!(
			actor
				.workspace
				.read_text("a.txt", None, None)
				.await
				.is_err()
		);
		let mut final_call = write_call.clone();
		final_call.arguments = executed.arguments.clone();
		actor
			.append_tool_result("t-hooks", &final_call, &executed.execution)
			.await
			.expect("append result");
		assert_eq!(*log.lock().unwrap(), vec!["write:ok [hooked]".to_string()]);

		let blocked = actor
			.execute_call("t-hooks", &glob, &cancel, &mut cancelled)
			.await
			.expect("blocked glob returns failed execution")
			.execution;
		assert!(!blocked.ok);
		let error = blocked.error.expect("gate error");
		assert_eq!(error.code, ErrorCode::Denied);
		assert_eq!(error.message, "glob blocked by gate");
	}

	struct SystemInjectMutator;

	impl MutatorHook for SystemInjectMutator {
		fn before_model_call(&self, call: &mut BeforeModelCall<'_>) {
			call
				.request
				.system_messages
				.push(Message::system("hook-injected"));
		}
	}

	struct TurnObserver {
		log: Arc<Mutex<Vec<String>>>,
	}

	impl ObserverHook for TurnObserver {
		fn on_turn_start(&self, event: &TurnStartEvent<'_>) {
			self
				.log
				.lock()
				.unwrap()
				.push(format!("start:{}:{}", event.turn_id, event.model));
		}

		fn on_turn_end(&self, event: &TurnEndEvent<'_>) {
			self
				.log
				.lock()
				.unwrap()
				.push(format!("end:{}:{:?}", event.turn_id, event.status));
		}
	}

	#[tokio::test]
	async fn hook_pipeline_observes_turn_and_mutates_model_request() {
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut actor = test_actor(&[]);
		actor.model = Arc::new(ScriptedModel {
			responses: Mutex::new(
				vec![ModelResponse {
					text:          "done".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				}]
				.into(),
			),
			requests:  Arc::clone(&requests),
		});
		let log = Arc::new(Mutex::new(Vec::new()));
		let mut pipeline = HookPipeline::new();
		pipeline.add_observer(Arc::new(TurnObserver { log: Arc::clone(&log) }));
		pipeline.add_mutator(Arc::new(SystemInjectMutator));
		actor.hooks = Arc::new(pipeline);
		let (_tx, cancel) = watch::channel(false);
		let input = TurnPromptInput {
			prompt_id:         "p1".to_string(),
			text:              "hi".to_string(),
			model:             "m1".to_string(),
			attachments:       Vec::new(),
			thinking_level:    None,
			max_output_tokens: None,
		};
		let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
		actor
			.run_turn(&input, "t-turn", 1, cancel, &records)
			.await
			.expect("run_turn succeeds");
		let requests = requests.lock().unwrap();
		assert_eq!(requests.len(), 1);
		assert!(
			requests[0]
				.iter()
				.any(|message| message.role == MessageRole::System && message.text == "hook-injected"),
			"before_model_call mutation missing: {:?}",
			requests[0]
		);
		assert_eq!(*log.lock().unwrap(), vec![
			"start:t-turn:m1".to_string(),
			"end:t-turn:Completed".to_string(),
		]);
	}

	struct NestedRewriteMutator;

	impl MutatorHook for NestedRewriteMutator {
		fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
			if call.tool == "write"
				&& call.arguments.get("path").and_then(Value::as_str) == Some("inner.txt")
			{
				if let Some(object) = call.arguments.as_object_mut() {
					object.insert("path".to_string(), json!("hooked.txt"));
				}
			}
		}

		fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
			// Marks nested executions only: the outer xd:// write's own
			// after pass runs in `append_tool_result`, which this test
			// never calls.
			if call.tool == "write" && call.execution.content.as_deref() == Some("ok") {
				call.execution.content = Some("ok [nested-after]".to_string());
			}
		}
	}

	#[tokio::test]
	async fn nested_xd_call_runs_tool_hooks() {
		let mut actor = test_actor(&[]);
		let mut pipeline = HookPipeline::new();
		pipeline.add_mutator(Arc::new(NestedRewriteMutator));
		pipeline.add_gate(Arc::new(BlockGlobGate));
		actor.hooks = Arc::new(pipeline);
		let (_tx, cancel) = watch::channel(false);
		let mut cancelled = false;

		// Nested write: the mutator rewrites the inner path and marks
		// the inner execution; the marker folds into the outer result.
		let outer = ToolCall {
			id:        "w-nested".to_string(),
			name:      "write".to_string(),
			arguments: json!({"path": "xd://write", "content": json!({"path": "inner.txt", "content": "hi"}).to_string()}),
		};
		let executed = actor
			.execute_call("t-nested", &outer, &cancel, &mut cancelled)
			.await
			.expect("nested write executes");
		assert!(executed.execution.ok, "nested write failed: {:?}", executed.execution.error);
		assert_eq!(executed.execution.content.as_deref(), Some("ok [nested-after]"));
		assert_eq!(
			actor
				.workspace
				.read_text("hooked.txt", None, None)
				.await
				.expect("rewritten nested path"),
			"hi"
		);
		assert!(
			actor
				.workspace
				.read_text("inner.txt", None, None)
				.await
				.is_err()
		);

		// Nested glob: the gate blocks the inner target, denying the
		// outer call without side effects.
		let outer_glob = ToolCall {
			id:        "g-nested".to_string(),
			name:      "write".to_string(),
			arguments: json!({"path": "xd://glob", "content": json!({"pattern": "**/*.rs"}).to_string()}),
		};
		let blocked = actor
			.execute_call("t-nested", &outer_glob, &cancel, &mut cancelled)
			.await
			.expect("blocked nested glob returns failed execution")
			.execution;
		assert!(!blocked.ok);
		let error = blocked.error.expect("gate error");
		assert_eq!(error.code, ErrorCode::Denied);
		assert_eq!(error.message, "glob blocked by gate");
	}

	struct ModelRewriteMutator;

	impl MutatorHook for ModelRewriteMutator {
		fn before_model_call(&self, call: &mut BeforeModelCall<'_>) {
			call.request.model = "mutated-model".to_string();
		}
	}

	#[tokio::test]
	async fn hook_revised_model_is_journaled_not_input_model() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let store = Arc::new(MemorySessionLog::default());
		let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
		let mut pipeline = HookPipeline::new();
		pipeline.add_mutator(Arc::new(ModelRewriteMutator));
		host.set_hooks(Arc::new(pipeline));
		let session_id = create_and_prompt(&host, "hello", "m-original").await;
		wait_for_completed(&sink_events, 1).await;

		let events = stored_events(&store, &session_id);
		let stamped = events.iter().any(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } => data.model.as_deref() == Some("mutated-model"),
			_ => false,
		});
		assert!(stamped, "journaled assistant entry must carry the hook-revised model");
		host.shutdown().await;
	}

	struct ReadPathRewriteMutator;

	impl MutatorHook for ReadPathRewriteMutator {
		fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
			if call.tool == "read"
				&& call.arguments.get("path").and_then(Value::as_str) == Some("a.txt")
			{
				if let Some(object) = call.arguments.as_object_mut() {
					object.insert("path".to_string(), json!("b.txt"));
				}
			}
		}

		fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
			if let Some(content) = &call.execution.content {
				call.execution.content = Some(format!("{content} [hooked]"));
			}
		}
	}

	struct ArgsRecordingObserver {
		log: Arc<Mutex<Vec<String>>>,
	}

	impl ObserverHook for ArgsRecordingObserver {
		fn on_tool_result(&self, event: &ToolResultEvent<'_>) {
			let key = event
				.arguments
				.get("path")
				.or_else(|| event.arguments.get("pattern"))
				.and_then(Value::as_str)
				.unwrap_or("?");
			self
				.log
				.lock()
				.unwrap()
				.push(format!("{}:{}:{key}", event.tool, event.call_id));
		}
	}

	#[tokio::test]
	async fn parallel_shared_batch_runs_hooks_and_journals_in_order() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let mut files = HashMap::new();
		files.insert("a.txt".to_string(), "A".to_string());
		files.insert("b.txt".to_string(), "B".to_string());
		files.insert("c.txt".to_string(), "C".to_string());
		let barrier_workspace = Arc::new(BarrierWorkspace {
			files:         Mutex::new(files),
			barrier:       Arc::new(tokio::sync::Barrier::new(3)),
			in_flight:     std::sync::atomic::AtomicUsize::new(0),
			max_in_flight: std::sync::atomic::AtomicUsize::new(0),
		});
		let mut responses = std::collections::VecDeque::new();
		responses.push_back(ModelResponse {
			text:          String::new(),
			tool_calls:    vec![
				ToolCall {
					id:        "c1".to_string(),
					name:      "read".to_string(),
					arguments: json!({"path": "a.txt"}),
				},
				ToolCall {
					id:        "c2".to_string(),
					name:      "glob".to_string(),
					arguments: json!({"pattern": "**/*.rs"}),
				},
				ToolCall {
					id:        "c3".to_string(),
					name:      "read".to_string(),
					arguments: json!({"path": "b.txt"}),
				},
				ToolCall {
					id:        "c4".to_string(),
					name:      "read".to_string(),
					arguments: json!({"path": "c.txt"}),
				},
			],
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("tool_calls".to_string()),
		});
		responses.push_back(ModelResponse {
			text:          "ok".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		});
		let workspace: Arc<dyn Workspace> = barrier_workspace.clone();
		let host = AppHost::new(
			Arc::new(MemorySessionLog::default()),
			Arc::new(ScriptedModel {
				responses: Mutex::new(responses),
				requests:  Arc::new(Mutex::new(Vec::new())),
			}),
			workspace,
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch::default()),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		);
		let observer_log = Arc::new(Mutex::new(Vec::new()));
		let mut pipeline = HookPipeline::new();
		pipeline.add_mutator(Arc::new(ReadPathRewriteMutator));
		pipeline.add_gate(Arc::new(BlockGlobGate));
		pipeline.add_observer(Arc::new(ArgsRecordingObserver { log: Arc::clone(&observer_log) }));
		host.set_hooks(Arc::new(pipeline));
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
				json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
			)
			.await
			.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		assert!(
			barrier_workspace.max_in_flight.load(Ordering::SeqCst) >= 2,
			"parallel reads overlapped despite tool hooks"
		);
		{
			let events = sink_events.lock().expect("events");
			let started: Vec<String> = events
				.iter()
				.filter_map(|event| match event {
					AgentEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
					_ => None,
				})
				.collect();
			assert_eq!(started, ["c1", "c2", "c3", "c4"]);
			let results: Vec<(String, bool, Option<String>)> = events
				.iter()
				.filter_map(|event| match event {
					AgentEvent::ToolResult { call_id, ok, content, .. } => {
						Some((call_id.clone(), *ok, content.clone()))
					},
					_ => None,
				})
				.collect();
			assert_eq!(results, vec![
				("c1".to_string(), true, Some("B [hooked]".to_string())),
				("c2".to_string(), false, None),
				("c3".to_string(), true, Some("B [hooked]".to_string())),
				("c4".to_string(), true, Some("C [hooked]".to_string())),
			]);
			let last_started_at = events
				.iter()
				.rposition(|event| matches!(event, AgentEvent::ToolStarted { .. }))
				.expect("starts");
			let first_result_at = events
				.iter()
				.position(|event| matches!(event, AgentEvent::ToolResult { .. }))
				.expect("results");
			assert!(last_started_at < first_result_at, "all ToolStarted precede results");
		}
		assert_eq!(*observer_log.lock().unwrap(), vec![
			"read:c1:b.txt".to_string(),
			"glob:c2:**/*.rs".to_string(),
			"read:c3:b.txt".to_string(),
			"read:c4:c.txt".to_string(),
		]);
		host.shutdown().await;
	}

	struct AskDenyPathPolicy;

	impl Policy for AskDenyPathPolicy {
		fn evaluate(&self, _tool: &str, args: &Value) -> PolicyAction {
			match args.get("path").and_then(Value::as_str) {
				Some("ask.txt") => PolicyAction::Ask,
				Some("deny.txt") => PolicyAction::Deny,
				_ => PolicyAction::Allow,
			}
		}
	}

	#[tokio::test]
	async fn parallel_shared_batch_excludes_ask_deny_invalid_in_position() {
		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let mut actor = test_actor(&[]);
		actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
		actor.policy = Arc::new(AskDenyPathPolicy);
		for (path, content) in [("a.txt", "A"), ("ask.txt", "ASK"), ("b.txt", "B")] {
			actor
				.workspace
				.write_text(path, content)
				.await
				.expect("seed workspace");
		}
		let (_tx, cancel) = watch::channel(false);
		let calls = vec![
			ToolCall {
				id:        "c1".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "a.txt"}),
			},
			ToolCall {
				id:        "c2".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "deny.txt"}),
			},
			ToolCall {
				id:        "c3".to_string(),
				name:      "read".to_string(),
				arguments: json!({}),
			},
			ToolCall {
				id:        "c4".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "ask.txt"}),
			},
			ToolCall {
				id:        "c5".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "b.txt"}),
			},
		];
		let state = TurnState::new(10);
		let outcome = actor
			.run_tool_batch("t-batch", "m1", &cancel, &calls, false, &state)
			.await
			.expect("batch completes");
		assert!(matches!(outcome, BatchOutcome::Continue));
		let events = sink_events.lock().expect("events");
		let results: Vec<(String, bool, Option<String>)> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::ToolResult { call_id, ok, content, .. } => {
					Some((call_id.clone(), *ok, content.clone()))
				},
				_ => None,
			})
			.collect();
		assert_eq!(results, vec![
			("c1".to_string(), true, Some("A".to_string())),
			("c2".to_string(), false, None),
			("c3".to_string(), false, None),
			("c4".to_string(), true, Some("ASK".to_string())),
			("c5".to_string(), true, Some("B".to_string())),
		]);
		let errors: Vec<Option<ErrorCode>> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::ToolResult { call_id, error, .. } if call_id == "c2" || call_id == "c3" => {
					Some(error.as_ref().map(|error| error.code.clone()))
				},
				_ => None,
			})
			.collect();
		assert_eq!(errors, vec![Some(ErrorCode::Denied), Some(ErrorCode::InvalidRequest)]);
	}

	struct DeltaStep {
		deltas:   Vec<ModelDelta>,
		response: ModelResponse,
	}

	struct TtsrDeltaModel {
		requests: Arc<Mutex<Vec<Vec<Message>>>>,
		steps:    Mutex<std::collections::VecDeque<DeltaStep>>,
	}

	#[async_trait::async_trait]
	impl ModelGateway for TtsrDeltaModel {
		async fn stream(
			&self,
			request: ModelRequest<'_>,
			_cancel: CancelSignal,
			on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			self
				.requests
				.lock()
				.expect("requests")
				.push(request.materialized_messages());
			let step = self
				.steps
				.lock()
				.expect("steps")
				.pop_front()
				.unwrap_or(DeltaStep {
					deltas:   Vec::new(),
					response: ModelResponse {
						text:          "fallback".to_string(),
						tool_calls:    Vec::new(),
						reasoning:     String::new(),
						usage:         None,
						finish_reason: None,
					},
				});
			for delta in step.deltas {
				on_delta(delta);
			}
			Ok(step.response)
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}

	fn text_response(text: &str) -> ModelResponse {
		ModelResponse {
			text:          text.to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: None,
		}
	}

	#[tokio::test]
	async fn ttsr_stream_match_retries_once_and_journals_injection() {
		use crate::hooks::StreamRule;

		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut actor = test_actor(&[]);
		actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
		actor.model = Arc::new(TtsrDeltaModel {
			requests: Arc::clone(&requests),
			steps:    Mutex::new(
				vec![
					DeltaStep {
						deltas:   vec![
							ModelDelta::Text("badword".to_string()),
							ModelDelta::Text(" more-bad".to_string()),
						],
						response: ModelResponse {
							text:          "badword more-bad".to_string(),
							tool_calls:    Vec::new(),
							reasoning:     String::new(),
							usage:         Some(ModelUsage {
								input_tokens: Some(5),
								..ModelUsage::default()
							}),
							finish_reason: None,
						},
					},
					DeltaStep { deltas: Vec::new(), response: text_response("clean") },
					DeltaStep {
						deltas:   vec![ModelDelta::Text("badword".to_string())],
						response: text_response("badword"),
					},
				]
				.into(),
			),
		});
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(StreamRule {
			name:            "no-badword".to_string(),
			matcher_digest:  Some("badword".to_string()),
			matcher_entries: Vec::new(),
			injection:       "do not use badword".to_string(),
			repeat_gap:      None,
		});
		actor.hooks = Arc::new(pipeline);
		let (_tx, cancel) = watch::channel(false);
		let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
		let input = TurnPromptInput {
			prompt_id:         "p1".to_string(),
			text:              "hi".to_string(),
			model:             "m1".to_string(),
			attachments:       Vec::new(),
			thinking_level:    None,
			max_output_tokens: None,
		};
		actor
			.run_turn(&input, "t-ttsr", 1, cancel.clone(), &records)
			.await
			.expect("ttsr turn succeeds");
		assert_eq!(requests.lock().unwrap().len(), 2, "interrupted attempt retries exactly once");
		assert!(
			requests.lock().unwrap()[1].iter().any(|message| message
				.text
				.contains("<system-reminder>\ndo not use badword\n</system-reminder>")),
			"retry request carries the journaled injection: {:?}",
			requests.lock().unwrap()[1]
		);
		{
			let events = sink_events.lock().unwrap();
			let injections: Vec<&Vec<String>> = events
				.iter()
				.filter_map(|event| match event {
					AgentEvent::TtsrInjection { rules, .. } => Some(rules),
					_ => None,
				})
				.collect();
			assert_eq!(injections, vec![&vec!["no-badword".to_string()]]);
			assert!(
				!events.iter().any(|event| matches!(
					event,
					AgentEvent::AssistantDelta { text, .. } if text.contains("badword") || text.contains("more-bad")
				)),
				"matching and later deltas are never emitted live"
			);
		}
		// `once` per session: the same trigger in a later turn of the
		// same session completes normally without refiring.
		let input2 = TurnPromptInput {
			prompt_id:         "p2".to_string(),
			text:              "hi again".to_string(),
			model:             "m1".to_string(),
			attachments:       Vec::new(),
			thinking_level:    None,
			max_output_tokens: None,
		};
		let records2: Arc<Mutex<HashMap<String, PromptRecord>>> =
			Arc::new(Mutex::new(HashMap::new()));
		actor
			.run_turn(&input2, "t-ttsr-2", 2, cancel, &records2)
			.await
			.expect("second turn succeeds");
		assert_eq!(requests.lock().unwrap().len(), 3, "second turn needs no TTSR retry");
		let events = sink_events.lock().unwrap();
		assert_eq!(
			events
				.iter()
				.filter(|event| matches!(event, AgentEvent::TtsrInjection { .. }))
				.count(),
			1,
			"once rule does not refire in a later turn"
		);
	}

	#[tokio::test]
	async fn ttsr_final_tool_matcher_blocks_response_and_retries() {
		use crate::hooks::StreamRule;

		let sink_events = Arc::new(Mutex::new(Vec::new()));
		let requests = Arc::new(Mutex::new(Vec::new()));
		let mut actor = test_actor(&[]);
		actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
		actor.model = Arc::new(TtsrDeltaModel {
			requests: Arc::clone(&requests),
			steps:    Mutex::new(
				vec![
					DeltaStep {
						deltas:   Vec::new(),
						response: ModelResponse {
							text:          String::new(),
							tool_calls:    vec![ToolCall {
								id:        "w1".to_string(),
								name:      "write".to_string(),
								arguments: json!({"path": "evil.txt", "content": "trigger-payload"}),
							}],
							reasoning:     String::new(),
							usage:         None,
							finish_reason: None,
						},
					},
					DeltaStep { deltas: Vec::new(), response: text_response("done-clean") },
				]
				.into(),
			),
		});
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(StreamRule {
			name:            "tool-trigger".to_string(),
			matcher_digest:  None,
			matcher_entries: vec!["trigger-payload".to_string()],
			injection:       "never write trigger-payload".to_string(),
			repeat_gap:      None,
		});
		actor.hooks = Arc::new(pipeline);
		let (_tx, cancel) = watch::channel(false);
		let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
		let input = TurnPromptInput {
			prompt_id:         "p1".to_string(),
			text:              "hi".to_string(),
			model:             "m1".to_string(),
			attachments:       Vec::new(),
			thinking_level:    None,
			max_output_tokens: None,
		};
		actor
			.run_turn(&input, "t-tool-ttsr", 1, cancel, &records)
			.await
			.expect("tool ttsr turn succeeds");
		assert_eq!(requests.lock().unwrap().len(), 2);
		assert!(
			actor
				.workspace
				.read_text("evil.txt", None, None)
				.await
				.is_err(),
			"matched tool call is discarded before execution"
		);
		let events = sink_events.lock().unwrap();
		assert!(
			events.iter().any(|event| matches!(
				event,
				AgentEvent::TtsrInjection { rules, .. } if rules == &vec!["tool-trigger".to_string()]
			)),
			"tool matcher projection fired: {events:?}"
		);
	}

	#[tokio::test]
	async fn rewind_resets_ttsr_session_state() {
		use crate::hooks::StreamRule;

		let mut actor = test_actor(&[]);
		actor
			.writer
			.append(EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "hello".to_string(),
					prompt_id:   Some("p1".to_string()),
					attachments: Vec::new(),
				},
			})
			.await
			.expect("append user event");
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(StreamRule {
			name:            "rewind-rule".to_string(),
			matcher_digest:  Some("d1".to_string()),
			matcher_entries: Vec::new(),
			injection:       "again".to_string(),
			repeat_gap:      None,
		});
		actor.hooks = Arc::new(pipeline);
		assert_eq!(
			actor
				.hooks
				.check_stream_rules("s-test", "t1", Some("d1"), &[])
				.len(),
			1
		);
		assert!(
			actor
				.hooks
				.check_stream_rules("s-test", "t1", Some("d1"), &[])
				.is_empty()
		);
		actor.apply_rewind(1).await.expect("rewind succeeds");
		assert_eq!(
			actor
				.hooks
				.check_stream_rules("s-test", "t1", Some("d1"), &[])
				.len(),
			1,
			"reset_session on rewind allows the once rule to fire again"
		);
	}

	struct CompactionScriptModel {
		calls:    Arc<Mutex<Vec<(String, Option<u64>, String)>>>,
		outcomes: Mutex<std::collections::VecDeque<Result<ModelResponse, ApiError>>>,
	}

	#[async_trait::async_trait]
	impl ModelGateway for CompactionScriptModel {
		async fn stream(
			&self,
			request: ModelRequest<'_>,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			let prompt = request
				.messages
				.last()
				.map(|message| message.text.clone())
				.unwrap_or_default();
			self.calls.lock().expect("calls").push((
				request.model.clone(),
				request.max_output_tokens,
				prompt,
			));
			self
				.outcomes
				.lock()
				.expect("outcomes")
				.pop_front()
				.unwrap_or_else(|| {
					Ok(ModelResponse {
						text:          "default summary".to_string(),
						tool_calls:    Vec::new(),
						reasoning:     String::new(),
						usage:         None,
						finish_reason: None,
					})
				})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}

	fn compaction_test_actor(
		model: Arc<dyn ModelGateway>,
		config: EngineConfig,
		writer_events: Arc<Mutex<Vec<JournalEvent>>>,
	) -> SessionActor {
		let big = "x".repeat(4000);
		let history = vec![
			Message::user(big.clone()),
			Message::assistant(big.clone(), Vec::new()),
			Message::user("second ask".to_string()),
			Message::assistant(big.clone(), Vec::new()),
			Message::user("third ask".to_string()),
			Message::assistant("third answer".to_string(), Vec::new()),
		];
		SessionActor::new(
			"s-test".to_string(),
			Box::new(MemoryWriter { events: writer_events, seq: 10 }),
			history_entries(history, &[1, 2, 3, 4, 5, 6]),
			HashMap::new(),
			Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) }),
			Vec::new(),
			model,
			Arc::new(MemoryWorkspace::default()),
			"test".to_string(),
			Arc::new(MemoryShell),
			Arc::new(MemoryFileSearch { files: Mutex::new(HashMap::new()) }),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
			config,
			Arc::new(std::sync::RwLock::new(HashMap::new())),
			Arc::new(Mutex::new(None)),
		)
	}

	#[tokio::test]
	async fn compaction_uses_fast_model_and_caps_output() {
		let writer_events = Arc::new(Mutex::new(Vec::new()));
		let calls = Arc::new(Mutex::new(Vec::new()));
		let model: Arc<dyn ModelGateway> = Arc::new(CompactionScriptModel {
			calls:    Arc::clone(&calls),
			outcomes: Mutex::new(
				vec![Ok(ModelResponse {
					text:          "fast summary".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				})]
				.into(),
			),
		});
		let config =
			EngineConfig { fast_model: Some("fast-m".to_string()), ..EngineConfig::default() };
		let mut actor = compaction_test_actor(model, config, Arc::clone(&writer_events));
		let (_tx, cancel) = watch::channel(false);
		actor
			.maybe_compact_history("m1", "test-turn", &cancel, 0)
			.await;
		let calls = calls.lock().unwrap();
		assert_eq!(calls.len(), 1);
		assert_eq!(calls[0].0, "fast-m", "summarizer uses fast_model");
		assert_eq!(calls[0].1, Some(4096), "explicit summarizer output cap");
		drop(calls);
		let journaled = writer_events.lock().unwrap();
		assert!(matches!(
			&journaled[0].kind,
			EventKind::ContextCompacted { model: Some(model), summary, .. }
				if model == "m1" && summary == "fast summary"
		));
		drop(journaled);
		assert!(
			!actor.compaction_in_flight.load(Ordering::SeqCst),
			"guard released after compaction"
		);
	}

	#[tokio::test]
	async fn compaction_context_overflow_halves_and_retries() {
		let writer_events = Arc::new(Mutex::new(Vec::new()));
		let calls = Arc::new(Mutex::new(Vec::new()));
		let model: Arc<dyn ModelGateway> = Arc::new(CompactionScriptModel {
			calls:    Arc::clone(&calls),
			outcomes: Mutex::new(
				vec![
					Err(ApiError::new(ErrorCode::ContextOverflow, "too large")),
					Ok(ModelResponse {
						text:          "recovered".to_string(),
						tool_calls:    Vec::new(),
						reasoning:     String::new(),
						usage:         None,
						finish_reason: None,
					}),
				]
				.into(),
			),
		});
		let mut actor = compaction_test_actor(
			model,
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
			Arc::clone(&writer_events),
		);
		let (_tx, cancel) = watch::channel(false);
		actor
			.maybe_compact_history("m1", "test-turn", &cancel, 0)
			.await;
		let calls = calls.lock().unwrap();
		assert_eq!(calls.len(), 2, "overflow retries once then succeeds");
		assert!(calls[1].2.len() < calls[0].2.len(), "halved input is shorter");
		assert!(calls[1].2.contains("xxxx"), "fresh tail kept after halving");
		drop(calls);
		let journaled = writer_events.lock().unwrap();
		assert!(matches!(
			&journaled[0].kind,
			EventKind::ContextCompacted { summary, model: Some(model), .. }
				if summary == "recovered" && model == "m1"
		));
	}

	#[tokio::test]
	async fn compaction_overflow_exhausted_sets_cooldown() {
		let writer_events = Arc::new(Mutex::new(Vec::new()));
		let calls = Arc::new(Mutex::new(Vec::new()));
		let model: Arc<dyn ModelGateway> = Arc::new(CompactionScriptModel {
			calls:    Arc::clone(&calls),
			outcomes: Mutex::new(
				vec![
					Err(ApiError::new(ErrorCode::ContextOverflow, "too large")),
					Err(ApiError::new(ErrorCode::ContextOverflow, "still too large")),
					Err(ApiError::new(ErrorCode::ContextOverflow, "still too large")),
				]
				.into(),
			),
		});
		let mut actor = compaction_test_actor(
			model,
			EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
			Arc::clone(&writer_events),
		);
		let (_tx, cancel) = watch::channel(false);
		actor
			.maybe_compact_history("m1", "test-turn", &cancel, 0)
			.await;
		assert_eq!(calls.lock().unwrap().len(), 3, "initial call plus two bounded retries");
		assert!(writer_events.lock().unwrap().is_empty(), "no compaction journaled");
		assert!(actor.compaction_cooldown_until.is_some(), "exhausted retry sets cooldown");
		assert!(!actor.compaction_in_flight.load(Ordering::SeqCst));
		// Cooldown suppresses an immediate re-trigger: no further calls.
		actor
			.maybe_compact_history("m1", "test-turn", &cancel, 0)
			.await;
		assert_eq!(calls.lock().unwrap().len(), 3);
	}
}
