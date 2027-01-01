//! Session actor: the single writer-owning actor for one open session.
use std::{
	collections::{HashMap, HashSet},
	sync::{Arc, Mutex},
	time::Instant,
};

use tokio::sync::{mpsc, watch};

use crate::{
	context_build::LatchedBands,
	domain::{
		AgentEvent, ApiError, AssistantMessageData, ContextBreakdown, ContextUsage, ErrorCode,
		EventKind, HistoryEntry, JournalEvent, MaskedToolRef, Message, MessageRole, ModelUsage,
		Result, RewindMode, ToolCall, ToolResultData, TurnFinishedData, TurnStatus, TurnSummary,
		UserMessageData, now_ms, unique_id,
	},
	engine::{
		CancelSlot, EngineConfig, LatchedConfig, SHUTDOWN_TURN_GRACE, SessionStatusView,
		TOOL_UPDATE_CAP, TOOL_UPDATE_MIN_INTERVAL, project_journal_event, signal_cancel,
		validate_prompt,
	},
	hooks::{
		AfterToolCall, BeforeModelCall, HookPipeline, ToolResultEvent, TurnEndEvent, TurnStartEvent,
	},
	ports::{
		ApprovalPort, ArtifactStore, AskPort, CancelSignal, CheckpointRef, EmbeddingPort,
		EvalKernelPort, EventSink, FileSearch, GitPort, InternalUrlRouter, MemoryPort, ModelGateway,
		Policy, PromptRecord, SessionSearchPort, SessionWriter, Shell, ShellProgressCallback,
		SnapshotStore, ToolExecution, UnavailableArtifactStore, UnavailableAskPort,
		UnavailableEmbeddingPort, UnavailableGitPort, UnavailableMemoryPort,
		UnavailableSessionSearchPort, UnavailableWebFetchPort, UnavailableWebSearchPort,
		WebFetchPort, WebSearchPort, Workspace, add_usage, apply_history_event,
		estimate_context_blocks_tokens, estimate_context_breakdown, evict_oldest_prompt_records,
		history_snapshot_from_events, is_cancelled, sanitize_history_entries,
		todo_phases_from_events,
	},
	queue::{
		ActorCommand, QueuedPrompt, RewindTracker, TurnInterrupt, TurnPromptInput, drop_queued,
		drop_seq_none_record, followup_queue_full_error, snapshot_queue, try_enqueue_followup,
	},
	todo::TodoPhase,
	tool_scheduler::ToolProgressBuffer,
	tools::StagingStore,
	turn_loop::{AssistantOutcome, AttemptOutcome, BatchOutcome, TurnState},
};

/// Per-turn rollup accumulated from live journal appends so
/// `TurnFinishedData.summary` matches what `ports::turn_summaries` would
/// fold from the same journal prefix.
#[derive(Debug, Clone)]
pub(crate) struct TurnAccumulator {
	turn_id:     String,
	started_at:  u64,
	seq_start:   u64,
	usage:       Option<ModelUsage>,
	tool_calls:  u64,
	tool_errors: u64,
	model:       Option<String>,
}

impl TurnAccumulator {
	pub(crate) fn new(turn_id: String, seq_start: u64, started_at: u64) -> Self {
		Self {
			turn_id,
			started_at,
			seq_start,
			usage: None,
			tool_calls: 0,
			tool_errors: 0,
			model: None,
		}
	}

	pub(crate) fn record_event(&mut self, event: &JournalEvent) {
		match &event.kind {
			EventKind::AssistantMessage { turn_id, data }
				if turn_id.as_str() == self.turn_id.as_str() =>
			{
				if !data.synthetic
					&& let Some(usage) = &data.usage
				{
					add_usage(&mut self.usage, usage);
				}
				if data.model.is_some() {
					self.model = data.model.clone();
				}
				self.tool_calls = self
					.tool_calls
					.saturating_add(u64::try_from(data.tool_calls.len()).unwrap_or(u64::MAX));
			},
			EventKind::ToolResult { turn_id, data } if turn_id.as_str() == self.turn_id.as_str() => {
				if !data.ok {
					self.tool_errors = self.tool_errors.saturating_add(1);
				}
			},
			EventKind::ContextCompacted { usage: Some(usage), .. } => {
				// Folds attribute compaction usage to the latest turn; live,
				// this accumulator is that turn. The summarizer's model is
				// NOT the turn model (folds never overwrite it either).
				add_usage(&mut self.usage, usage);
			},
			_ => {},
		}
	}

	/// Stamps the rollup with the closing `TurnFinished` event's position:
	/// folds count that event as part of the turn, so `seq_end` and
	/// `finished_at` come from the same journal stamp.
	pub(crate) fn into_summary(
		self,
		status: TurnStatus,
		seq_end: u64,
		finished_at: u64,
	) -> TurnSummary {
		TurnSummary {
			turn_id:     self.turn_id,
			started_at:  self.started_at,
			finished_at: Some(finished_at),
			status:      match status {
				TurnStatus::Completed => "completed",
				TurnStatus::Cancelled => "cancelled",
				TurnStatus::Failed => "failed",
			}
			.to_string(),
			usage:       self.usage,
			seq_start:   self.seq_start,
			seq_end:     Some(seq_end),
			tool_calls:  self.tool_calls,
			tool_errors: self.tool_errors,
			model:       self.model,
		}
	}
}

/// One active session actor. It is the only owner of the writable journal
/// writer, so switching or deleting a session deterministically releases the
/// sidecar lock.
pub(crate) struct SessionActor {
	pub(crate) session_id: String,
	/// Journal header timestamp (`SessionHeader.created_at`): seeds the
	/// first-user date reminder so the rendered context stays stable
	/// across `00:00 UTC` for the session's lifetime.
	pub(crate) session_created_at: u64,
	pub(crate) writer: Box<dyn SessionWriter>,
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
	/// Last real turn id run by this actor (manual compaction folds
	/// billed usage under it instead of minting a phantom turn).
	pub(crate) last_turn_id: Option<String>,
	/// Summarizer-error cooldown deadline: while `Some` and in the
	/// future, compaction triggers return without hitting the model.
	/// Set by compaction.rs on summarizer error/empty reply, cleared
	/// on success and on rewind (the discarded tail must not suppress
	/// compaction of the rewound history). Actor-owned (not keyed by
	/// session id) so concurrent actors never share a cooldown.
	pub(crate) compaction_cooldown_until: Option<Instant>,
	pub(crate) prompt_records: HashMap<String, PromptRecord>,
	pub(crate) model: Arc<dyn ModelGateway>,
	pub(crate) workspace: Arc<dyn Workspace>,
	pub(crate) workspace_name: String,
	pub(crate) shell: Arc<dyn Shell>,
	pub(crate) file_search: Arc<dyn FileSearch>,
	pub(crate) policy: Arc<dyn Policy>,
	pub(crate) approval: Arc<dyn ApprovalPort>,
	pub(crate) registry: Arc<crate::ports::ToolRegistry>,
	/// Latched tool roster for the current model (rebuilt only on
	/// model change); see `build_model_request`.
	pub(crate) roster_latch: Option<crate::domain::RosterLatch>,
	pub(crate) ask: Arc<dyn AskPort>,
	pub(crate) web_search: Arc<dyn WebSearchPort>,
	pub(crate) web_fetch: Arc<dyn WebFetchPort>,
	pub(crate) memory: Arc<dyn MemoryPort>,
	/// Host embedding seam snapshotted at open (defaults to
	/// [`UnavailableEmbeddingPort`]; `session.open` replaces it) for
	/// `web_fetch` Stage-2 reranking.
	pub(crate) embeddings: Arc<dyn EmbeddingPort>,
	pub(crate) skills: Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>,
	/// Session-scoped spilled-output store (defaults to
	/// [`UnavailableArtifactStore`]; `session.open` replaces it).
	pub(crate) artifact_store: Arc<dyn ArtifactStore>,
	/// Mask-spilled pinned artifacts `(tool_seq, artifact_id)`: pins
	/// release when a rewind discards their stub or a summary
	/// compaction folds it away; a later mask never releases them
	/// (earlier stubs stay live in history).
	pub(crate) masked_artifacts: Vec<(u64, String)>,
	/// Subagent-child hard step cap baked at spawn; root sessions
	/// leave this `None` and follow the live config both ways.
	pub(crate) hard_step_cap: Option<usize>,
	/// Internal URL router (defaults to empty; `session.open` replaces it).
	pub(crate) internal_urls: Arc<InternalUrlRouter>,
	pub(crate) eval_kernel: Option<Arc<dyn EvalKernelPort>>,
	/// Per-session hashline snapshot store (read-side provenance; byte
	/// cap from `EngineConfig::snapshot_cap_bytes`; cleared on rewind).
	pub(crate) snapshots: Arc<SnapshotStore>,
	/// Workspace-rooted git seam (defaults to [`UnavailableGitPort`];
	/// `session.open` replaces it with the bundle's port).
	pub(crate) git: Arc<dyn GitPort>,
	/// Cross-session journal search/export seam (defaults to
	/// [`UnavailableSessionSearchPort`]; `session.open` replaces it
	/// with the host's port).
	pub(crate) session_search: Arc<dyn SessionSearchPort>,
	/// Host MCP seam snapshotted at open (defaults to
	/// [`UnavailableMcpPort`]); dynamic `mcp__*` tools dispatch
	/// through it per call via [`ToolContext::mcp`].
	pub(crate) mcp: Arc<dyn crate::ports::McpPort>,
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
	/// Consecutive hashline failure counter shared with tool contexts;
	/// reset on success, model switch, and file-restoring rewind.
	pub(crate) hashline_failures: Arc<std::sync::atomic::AtomicUsize>,
	/// Thinking level of the current turn/step (threaded into tool
	/// contexts so Reviewer children inherit it at the same model).
	pub(crate) turn_thinking_level: Option<String>,
	pub(crate) sink: Arc<dyn EventSink>,
	pub(crate) config: EngineConfig,
	/// Class-K snapshot latched at open (next-session keys only).
	pub(crate) latched: LatchedConfig,
	/// Latched context bands (Frozen/Stable immutable for the session,
	/// Dynamic refreshed only at compaction/rewind, Volatile per turn).
	pub(crate) latched_bands: Option<Arc<LatchedBands>>,
	/// In-memory todo phases (crates/pi-agent/src/tools/todo.rs state machine,
	/// adapted): restored from durable todo tool results on open
	/// (`ports::todo_phases_from_events`), then kept in memory.
	pub(crate) todo_phases: Arc<Mutex<Vec<TodoPhase>>>,
	pub(crate) model_windows: Arc<std::sync::RwLock<HashMap<String, u64>>>,
	/// Rewind-target journal tracking (see [`RewindTracker`]): shared
	/// so the mid-turn loop can validate before cancelling while the
	/// turn future borrows `self`.
	pub(crate) rewind_tracker: Arc<Mutex<RewindTracker>>,
	pub(crate) cancel_slot: CancelSlot,
	pub(crate) pending_followups: Arc<std::sync::Mutex<std::collections::VecDeque<QueuedPrompt>>>,
	/// Rename requested mid-turn (last wins); answered immediately,
	/// journaled at the loop top after the turn finishes.
	pending_rename: Arc<std::sync::Mutex<Option<String>>>,
	/// Registry swap requested mid-turn (last wins); applied at the
	/// loop top after the turn drains (MCP roster refresh).
	pending_registry: Arc<std::sync::Mutex<Option<Arc<crate::ports::ToolRegistry>>>>,
	/// Layered extension points snapshotted from `AppHost::set_hooks`
	/// when the actor is opened (same lifetime rule as `eval_kernel`).
	pub(crate) hooks: Arc<HookPipeline>,
	/// Live rollup of the current turn, emitted in `TurnFinished`.
	turn_accounting: Option<TurnAccumulator>,
	/// 1-based ordinal of the LLM request most recently issued for the
	/// current turn; stamped on tool events of that request's batch.
	pub(crate) current_step_index: u32,
	/// Model id of the turn owning the current tool batch, stamped into
	/// every `ToolContext` built while it runs (empty before the first
	/// batch).
	pub(crate) turn_model: String,
	/// Monotonic workspace-mutation counter (0 at open): bumped on every
	/// successfully committed `FsWrite`/`VcsWrite` tool result, on
	/// applied compaction, and on rewind. Repeat-call detection compares
	/// it with a lazy `GitPort::write_tree` OID to gate on an unchanged
	/// tree.
	pub(crate) mutation_epoch: u32,
	/// Set when a committed `Exec` tool result may have changed the
	/// worktree without bumping [`Self::mutation_epoch`]; cleared once a
	/// lazy tree snapshot is handed to the cross-turn guard.
	pub(crate) exec_since_tree: bool,
	/// Cross-turn repetition detector (donor `CrossTurnLoopGuard`):
	/// trips when equivalent tool cycles repeat across consecutive
	/// committed steps without textual progress or mutation.
	pub(crate) cross_turn_guard: crate::repetition::CrossTurnLoopGuard,
	/// Set when the cross-turn guard trips; surfaced once as a
	/// system warning on the next request, then cleared.
	pub(crate) cross_turn_warning_pending: bool,
	/// External-content taint (ATT-45 7.3): true once any
	/// `web_fetch` / `web_search` / MCP result is journaled in this
	/// session. Sticky across compaction (the summary may carry the
	/// content); recomputed from the journal prefix on reopen
	/// (`seed_external_content_taint`) and on journal-truncating
	/// rewind, so discarding the fetching tail untaints. Gates
	/// `retain` / `memory_edit` update via `ToolContext` snapshots.
	pub(crate) external_content_tainted: bool,
}

impl SessionActor {
	pub(crate) fn new(
		session_id: String,
		session_created_at: u64,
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
		registry: Arc<crate::ports::ToolRegistry>,
	) -> Self {
		// Sanitize-once at open: the journal fold (snapshot /
		// `apply_history_event`) stays journal-true, and the actor's
		// stored entries become the sanitized rows here, so later
		// steps only re-sanitize after a dirtying append.
		let history = sanitize_history_entries(&history);
		let seen_call_ids = Self::collect_call_ids(&history);
		// Folded history has no per-result success flag, so taint cannot
		// be decided here without false-tainting failed external calls;
		// reopen paths seed the exact journal verdict right after
		// construction (see `seed_external_content_taint`).
		let external_content_tainted = false;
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
			session_created_at,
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
			last_turn_id: None,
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
			registry,
			roster_latch: None,
			ask: Arc::new(UnavailableAskPort),
			web_search: Arc::new(UnavailableWebSearchPort),
			web_fetch: Arc::new(UnavailableWebFetchPort),
			memory: Arc::new(UnavailableMemoryPort),
			embeddings: Arc::new(UnavailableEmbeddingPort),
			skills: Arc::new(std::sync::RwLock::new(crate::skills::SkillSnapshot::default())),
			artifact_store: Arc::new(UnavailableArtifactStore),
			masked_artifacts: Vec::new(),
			hard_step_cap: None,
			internal_urls: Arc::new(InternalUrlRouter::new()),
			eval_kernel: None,
			snapshots,
			git: Arc::new(UnavailableGitPort),
			session_search: Arc::new(UnavailableSessionSearchPort),
			mcp: Arc::new(crate::ports::UnavailableMcpPort),
			staging_store: Arc::new(StagingStore::new()),
			hashline_registers: Arc::new(Mutex::new(std::collections::BTreeMap::new())),
			hashline_failures: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
			turn_thinking_level: None,
			sink,
			latched: LatchedConfig::from_app_config(&config.app_config),
			config,
			latched_bands: None,
			rewind_tracker,
			cancel_slot,
			pending_followups: Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new())),
			pending_rename: Arc::new(std::sync::Mutex::new(None)),
			pending_registry: Arc::new(std::sync::Mutex::new(None)),
			hooks: Arc::new(HookPipeline::default()),
			turn_accounting: None,
			current_step_index: 0,
			turn_model: String::new(),
			mutation_epoch: 0,
			exec_since_tree: false,
			cross_turn_guard: crate::repetition::CrossTurnLoopGuard::new(
				crate::repetition::CrossTurnLimits::default(),
			),
			cross_turn_warning_pending: false,
			external_content_tainted,
		}
	}

	/// Recomputes session taint exactly from a journal prefix
	/// (ATT-45 7.3): reopen seeds from the full journal so content
	/// compacted out of history still taints; assign (not OR) so a
	/// journal whose only external results are failures or that was
	/// truncated by rewind does not false-taint.
	pub(crate) fn seed_external_content_taint(&mut self, events: &[JournalEvent]) {
		self.external_content_tainted = crate::text_safety::events_contain_external_content(events);
	}

	/// Current workspace-mutation epoch (see
	/// [`Self::mutation_epoch`]).
	pub(crate) fn mutation_epoch(&self) -> u32 {
		self.mutation_epoch
	}

	/// Effective edit mode for `model` consistent with the current roster
	/// latch: an existing latch for the same model keeps its resolved
	/// override (OnModelSwitch — map edits wait for a model switch unless
	/// the latched base mode changed at an AtCompaction boundary).
	pub(crate) fn effective_edit_mode(&self, model: &str) -> crate::edit_core::EditMode {
		if let Some(latch) = &self.roster_latch
			&& latch.model == model
			&& latch.base_edit_mode == self.latched.edit_mode
		{
			return latch.edit_mode;
		}
		self.edit_mode_for(model)
	}

	/// Effective edit mode for `model`: a per-model `edit.model_overrides`
	/// entry (resolved live on model switch) wins over the latched base.
	pub(crate) fn edit_mode_for(&self, model: &str) -> crate::edit_core::EditMode {
		let base = self.latched.edit_mode;
		if model.is_empty() {
			return base;
		}
		self
			.config
			.live_config
			.read()
			.ok()
			.and_then(|live| live.edit_model_overrides.get(model).copied())
			.unwrap_or(base)
	}

	/// Records the active turn/tool-batch model and resets the hashline
	/// failure streak on a model switch.
	pub(crate) fn note_active_model(&mut self, model: &str) {
		if self.turn_model != model {
			self.turn_model = model.to_string();
			self
				.hashline_failures
				.store(0, std::sync::atomic::Ordering::SeqCst);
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

	/// Clears provider reasoning and tool `thought_signature` from all
	/// historical turns (`seq < current_user_seq`) in memory after a
	/// provider HTTP 400 signature rejection. The current turn and the
	/// journal are never mutated; invalidates the shared message mirror.
	pub(crate) fn clear_historical_reasoning_and_signatures(
		&mut self,
		current_user_seq: u64,
	) -> usize {
		let mut cleared = 0usize;
		for entry in &mut self.history {
			if entry.seq >= current_user_seq {
				continue;
			}
			let mut touched = !entry.message.reasoning.is_empty();
			if touched {
				entry.message.reasoning.clear();
			}
			for call in &mut entry.message.tool_calls {
				if call.thought_signature.take().is_some() {
					touched = true;
				}
			}
			if touched {
				cleared += 1;
			}
		}
		if cleared > 0 {
			self.history_messages_stale_from = 0;
			// Fully-blanked reasoning-only rows must be dropped by
			// the next sanitize, exactly as on reopen (new()).
			self.history_clean = false;
		}
		cleared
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

	pub(crate) async fn run(mut self, mut rx: mpsc::Receiver<ActorCommand>) {
		// Subagents inherit the parent's work registry subset without
		// `web_fetch`; never let `read("http(s)://...")` reach the host
		// fetch port through a shared router in that case. Derive a
		// restricted router (cloning remaining handler `Arc`s) instead of
		// mutating the parent's shared instance.
		if (self.hard_step_cap.is_some() || crate::app_host::is_subagent_session_id(&self.session_id))
			&& self.registry.by_name("web_fetch").is_none()
		{
			self.internal_urls = self.internal_urls.without_schemes(&["http", "https"]);
		}
		loop {
			self.apply_pending_registry();
			self.apply_pending_rename().await;
			while let Some(queued) = self.pop_followup() {
				if matches!(self.run_queued(&queued, &mut rx).await, TurnInterrupt::Shutdown) {
					self.apply_pending_registry();
					self.apply_pending_rename().await;
					return;
				}
			}
			let Some(command) = rx.recv().await else {
				self.apply_pending_registry();
				self.apply_pending_rename().await;
				break;
			};
			match command {
				ActorCommand::Shutdown { reply } => {
					self.apply_pending_registry();
					self.apply_pending_rename().await;
					let _ = reply.send(());
					break;
				},
				ActorCommand::SetToolRegistry { registry, reply } => {
					self.swap_tool_registry(registry);
					let _ = reply.send(());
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
				ActorCommand::Rewind { seq, mode, reply } => {
					let result = self.apply_rewind(seq, mode).await;
					let _ = reply.send(result);
				},
				ActorCommand::Compact { model, reply } => {
					let result = self.manual_compact(model.as_deref()).await;
					let _ = reply.send(result);
				},
				ActorCommand::SetHooksEnabled { enabled, reply } => {
					self.hooks.set_enabled(enabled);
					let _ = reply.send(self.hooks.is_enabled());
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
						TurnInterrupt::Rewind { seq, mode, reply } => {
							*self.lock_cancel_slot() = None;
							let result = self.apply_rewind(seq, mode).await;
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

	/// Apply `session.rewind` at the user message `seq` per `mode`.
	///
	/// Journal modes truncate before `seq` (exclusive) and rebuild actor
	/// state from the kept prefix. The writer validates the target before
	/// dropping any byte, so a rejection leaves history, queue, and
	/// journal untouched. On success, not-yet-journaled work does not
	/// survive (abort-drop semantics, cf. `drop_pending_followups`
	/// above): queued prompts are dropped and the pending mid-turn rename
	/// is cleared. Emits `session.rewound` so clients reload the snapshot
	/// and restore the returned text to the composer draft.
	///
	/// `files_only` validates `seq` against the tracked journal, leaves
	/// the journal and chat state untouched, restores files from the
	/// checkpoint, clears file caches, and bumps `mutation_epoch`
	/// (workspace files mutated through `GitPort`). `chat_only` skips
	/// every filesystem restore and cache reset.
	pub(crate) async fn apply_rewind(&mut self, seq: u64, mode: RewindMode) -> Result<String> {
		let rewound_text = if mode.truncates_journal() {
			let rewound = self.writer.truncate_before(seq).await?;
			self.drop_pending_followups();
			*self
				.pending_rename
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner) = None;
			let folded = history_snapshot_from_events(&rewound.events);
			self.history = folded.entries;
			// Rewind recomputes taint from the kept journal prefix:
			// discarding the tail that fetched external content
			// untaints the session (files_only never reaches here).
			self.seed_external_content_taint(&rewound.events);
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
			// Release pins of stubs discarded with the tail; stubs
			// at or after the rewind target are unreachable now.
			self.unpin_masked_artifacts(|tracked| tracked < seq).await;
			self.sanitize_in_place();
			self.last_context = None;
			self.last_turn_id = None;
			self.turn_accounting = None;
			self.current_step_index = 0;
			self.cross_turn_warning_pending = false;
			self
				.compaction_in_flight
				.store(false, std::sync::atomic::Ordering::SeqCst);
			self.hooks.reset_session(&self.session_id);
			self.compaction_cooldown_until = None;
			Some(rewound.text)
		} else {
			self
				.rewind_tracker
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.validate(seq)?;
			// Files-only rewind restores file contents without
			// truncating the journal; hook single-shot state must
			// still re-arm for the restored content (mirrors the
			// journal-truncating branch above).
			self.hooks.reset_session(&self.session_id);
			None
		};
		// Rewind is an AtCompaction boundary: apply pending latched config
		// changes and drop the latched bands so the next turn rebuilds them
		// from the refreshed snapshot.
		let live = self.config.live_app_config();
		self.latched.refresh_at_compaction(&live);
		self.latched_bands = None;
		// Staging is conversational state tied to the journal tail: a
		// staged batch from the discarded tail must not stay resolvable
		// after chat_only truncation any more than after a file restore.
		self.staging_store.clear();
		if mode.restores_files() {
			self
				.hashline_registers
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.clear();
			self.snapshots.clear();
			self
				.hashline_failures
				.store(0, std::sync::atomic::Ordering::SeqCst);
			self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
			self.exec_since_tree = false;
			Self::restore_rewind_checkpoint(&*self.git, &self.session_id, seq).await;
		}
		if let Some(text) = &rewound_text {
			self.emit(AgentEvent::SessionRewound {
				session_id: self.session_id.clone(),
				target_seq: seq,
				text:       text.clone(),
			});
		}
		Ok(rewound_text.unwrap_or_default())
	}

	/// Per-turn checkpoint hook: capture the worktree as it stands
	/// BEFORE `user_seq`'s turn runs, under
	/// `CheckpointRef::new(session_id, user_seq)`. Pinned seq
	/// convention: a checkpoint is keyed by the target turn's
	/// user-message journal seq and holds the state before that turn;
	/// `apply_rewind(user_seq)` restores the same ref. Best-effort:
	/// non-repo workspaces, reftable repos, hosts without a shadow
	/// store, or a backend failure leave the turn running without a
	/// checkpoint (absence must never fail the turn).
	async fn create_turn_checkpoint(git: &dyn GitPort, session_id: &str, user_seq: u64) {
		let checkpoint = CheckpointRef::new(session_id.to_owned(), user_seq);
		if let Err(error) = git.create_checkpoint(&checkpoint).await {
			tracing::warn!(
				ev = "turn.checkpoint_create_failed",
				sid = %session_id,
				seq = user_seq,
				error = %error,
			);
		}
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
			TurnInterrupt::Rewind { seq, mode, reply } => {
				let result = self.apply_rewind(seq, mode).await;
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
		let pending_registry = Arc::clone(&self.pending_registry);
		// Extracted like the other shared state: the turn future
		// holds `&mut self`, so command arms must go through locals.
		let hooks_pipeline = Arc::clone(&self.hooks);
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
						Some(ActorCommand::Compact { reply, .. }) => {
							// Single-flight: a turn is running, so a manual
							// compaction cannot start now (auto-compaction
							// may already hold the flight slot).
							let _ = reply.send(Err(ApiError::new(
								ErrorCode::Unavailable,
								"session.compact rejected: turn in progress",
							)));
						},
						Some(ActorCommand::SetHooksEnabled { enabled, reply }) => {
							hooks_pipeline.set_enabled(enabled);
							let _ = reply.send(hooks_pipeline.is_enabled());
						},
						Some(ActorCommand::SetToolRegistry { registry, reply }) => {
							// The running turn borrows the registry, so
							// the swap parks (last wins) and applies at
							// the loop top when the turn drains.
							*pending_registry
								.lock()
								.unwrap_or_else(std::sync::PoisonError::into_inner) = Some(registry);
							let _ = reply.send(());
						},
						Some(ActorCommand::Rewind { seq, mode, reply }) => {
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
							if mode == RewindMode::FilesOnly {
								// files_only never truncates, so cancelling
								// mid-turn would strand the aborted turn in
								// history/queue while files revert beneath
								// it; reject instead (journal modes erase
								// the turn cleanly via truncation).
								let _ = reply.send(Err(ApiError::new(
									ErrorCode::Unavailable,
									"session.rewind files_only rejected: turn in progress",
								)));
								continue;
							}
							signal_cancel(&cancel_slot);
							let _ = tokio::time::timeout(SHUTDOWN_TURN_GRACE, &mut turn).await;
							return (TurnInterrupt::Rewind { seq, mode, reply }, records, false);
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

	/// Swap the actor registry and clear the latched roster so the
	/// next turn rebuilds definitions from the new tool set (MCP
	/// roster refresh). Mid-turn the registry is borrowed by the
	/// running turn, so swaps park in `pending_registry` (last wins)
	/// and apply at the loop top once the turn drains.
	pub(crate) fn swap_tool_registry(&mut self, registry: Arc<crate::ports::ToolRegistry>) {
		self.registry = registry;
		self.roster_latch = None;
	}

	fn apply_pending_registry(&mut self) {
		let pending = self
			.pending_registry
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.take();
		if let Some(registry) = pending {
			self.swap_tool_registry(registry);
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

	pub(crate) fn merge_prompt_records(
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

	pub(crate) fn context_for_usage(
		&self,
		usage: &ModelUsage,
		model: Option<&str>,
	) -> Option<ContextUsage> {
		if !usage.has_token_counts() {
			return None;
		}
		let window = model
			.filter(|id| !id.is_empty())
			.and_then(|id| self.cached_window(id));
		let mut context = ContextUsage::from_usage(usage, window);
		if let Some(id) = model.filter(|id| !id.is_empty()) {
			context.input_limit = self.model.known_model_input_limits().get(id).copied();
			context.max_output_tokens = self.model.known_model_max_output_tokens().get(id).copied();
		}
		context.breakdown = Some(self.context_breakdown());
		Some(context)
	}

	/// Estimates the current context composition beside authoritative
	/// usage: latched system blocks, the roster latch's cached tool-schema
	/// estimate (never re-serialized here), and history classified by the
	/// shared estimator.
	pub(crate) fn context_breakdown(&self) -> ContextBreakdown {
		let system_tokens = estimate_context_blocks_tokens(&self.latched_context_blocks());
		let tools_tokens = self
			.roster_latch
			.as_ref()
			.map_or(0, |latch| latch.tools_tokens);
		estimate_context_breakdown(system_tokens, tools_tokens, &self.history)
	}

	/// Latch the four system bands exactly as the first turn would, then
	/// estimate the breakdown against them. `None` when latching was
	/// cancelled before any band latched. Lets the open-snapshot producer
	/// report the same system segment as the live actor path instead of
	/// a config-only estimate.
	pub(crate) async fn latched_breakdown(&mut self, model: &str) -> Option<ContextBreakdown> {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		self.turn_context_blocks(model, &rx).await;
		self.latched_bands.as_ref()?;
		let mut breakdown = self.context_breakdown();
		if breakdown.tools == 0 {
			// Roster latch builds only on the first turn; estimate the
			// roster directly so the snapshot tools segment is not zero.
			let edit_mode = self.effective_edit_mode(model);
			breakdown.tools =
				crate::domain::estimate_tools_tokens(&crate::turn_loop::roster_definitions_filtered(
					&self.registry,
					edit_mode,
					&self.latched.tools_disabled,
				));
		}
		Some(breakdown)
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
		self.after_append(event, context_usage).await
	}

	/// Journals an event whose payload depends on the exact journal
	/// position `(seq, ts)` the writer stamps on it.
	async fn append_prepared_event(
		&mut self,
		prepare: Box<dyn FnOnce(u64, u64) -> EventKind + Send>,
	) -> Result<JournalEvent> {
		let event = self.writer.append_prepared(prepare).await?;
		self.after_append(event, None).await
	}

	/// Record mask-spilled artifact ids for later pin release.
	fn track_masked_artifacts(&mut self, results: &[MaskedToolRef]) {
		for result in results {
			if let Some(id) = result.artifact_ref.strip_prefix("artifact://") {
				if !id.is_empty() && id.parse::<u64>().is_ok() {
					self
						.masked_artifacts
						.push((result.tool_seq, id.to_string()));
				}
			}
		}
	}

	/// Seed [`Self::masked_artifacts`] from a folded journal (open),
	/// replaying mask tracks and compaction prunes in journal order so a
	/// later summary compaction drops artifacts it folded away while
	/// keeping pins referenced by the surviving summary text.
	pub(crate) fn seed_masked_artifacts(&mut self, events: &[JournalEvent]) {
		self.seed_masked_artifacts_with_fork(events, None);
	}

	/// Fork-aware replay variant. A real fork journal is the copied prefix
	/// (unchanged seqs `<= forked_from_seq`) followed by the child's own
	/// events (`> forked_from_seq`); both ranges must replay, so the
	/// boundary is only accepted for call-site compatibility. Disk unpins
	/// are never issued during seeding.
	pub(crate) fn seed_masked_artifacts_with_fork(
		&mut self,
		events: &[JournalEvent],
		_forked_from_seq: Option<u64>,
	) {
		for event in events {
			match &event.kind {
				EventKind::ContextMasked { masked_results, .. } => {
					self.track_masked_artifacts(masked_results);
				},
				EventKind::ContextCompacted { compacted_until_seq, summary, .. } => {
					let _ = self.prune_masked_on_compaction(*compacted_until_seq, summary);
				},
				_ => {},
			}
		}
	}

	/// Distinct numeric `artifact://<id>` ids mentioned in `text`.
	fn artifact_ids_in_text(text: &str) -> HashSet<String> {
		let mut ids = HashSet::new();
		let mut rest = text;
		while let Some(position) = rest.find("artifact://") {
			let after = &rest[position + "artifact://".len()..];
			let end = after
				.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
				.unwrap_or(after.len());
			if end > 0 {
				let id = &after[..end];
				if id.parse::<u64>().is_ok() {
					ids.insert(id.to_string());
				}
			}
			rest = &after[end..];
			if rest.is_empty() {
				break;
			}
		}
		ids
	}

	/// Apply one `ContextCompacted` prune to tracked masked artifacts:
	/// entries past `until` stay live; entries folded into the prefix stay
	/// pinned when the newly created summary references their id (keeping
	/// their original tool seq so a later rewind between the tool result
	/// and the summary still retains the pin), otherwise they are returned
	/// for disk unpin.
	fn prune_masked_on_compaction(&mut self, until: u64, summary: &str) -> Vec<String> {
		let referenced = Self::artifact_ids_in_text(summary);
		let mut keep = Vec::new();
		let mut release = Vec::new();
		for (seq, id) in std::mem::take(&mut self.masked_artifacts) {
			if seq > until {
				keep.push((seq, id));
			} else if referenced.contains(&id) {
				keep.push((seq, id));
			} else {
				release.push(id);
			}
		}
		self.masked_artifacts = keep;
		release
	}

	/// Unpin tracked artifacts whose `tool_seq` fails `retain`
	/// (their stubs were discarded by truncation or compaction).
	async fn unpin_masked_artifacts(&mut self, retain: impl Fn(u64) -> bool) {
		let mut keep = Vec::new();
		let mut release = Vec::new();
		for (seq, id) in std::mem::take(&mut self.masked_artifacts) {
			if retain(seq) {
				keep.push((seq, id));
			} else {
				release.push(id);
			}
		}
		self.masked_artifacts = keep;
		for id in release {
			self.artifact_store.unpin(&self.session_id, &id).await;
		}
	}

	async fn after_append(
		&mut self,
		event: JournalEvent,
		context_usage: Option<ModelUsage>,
	) -> Result<JournalEvent> {
		self.apply_history(&event);
		// Track mask-spilled pinned artifacts so rewind/compaction
		// can release pins whose stubs left history.
		match &event.kind {
			EventKind::ContextMasked { masked_results, .. } => {
				self.track_masked_artifacts(masked_results);
			},
			EventKind::ContextCompacted { compacted_until_seq, summary, .. } => {
				let released = self.prune_masked_on_compaction(*compacted_until_seq, summary);
				for id in released {
					self.artifact_store.unpin(&self.session_id, &id).await;
				}
			},
			_ => {},
		}
		// Compaction (summary or mask-only shake) is both a
		// Dynamic-band and an AtCompaction config boundary: apply
		// pending latched config and rebuild the bands.
		let boundary_model = match &event.kind {
			EventKind::ContextCompacted { model, .. } => Some(model.clone()),
			EventKind::ContextMasked { .. } => Some(None),
			_ => None,
		};
		if let Some(model) = boundary_model {
			self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
			self
				.refresh_config_at_compaction_boundary(model.as_deref())
				.await;
		}
		self.record_turn_accounting(&event);
		let context = match &event.kind {
			EventKind::AssistantMessage { data, .. } => match &context_usage {
				Some(usage) if !data.synthetic => self.context_for_usage(usage, data.model.as_deref()),
				_ => self.context_for(data),
			},
			EventKind::ContextCompacted { tokens_after, model, .. }
			| EventKind::ContextMasked { tokens_after, model, .. } => {
				let window = model
					.as_deref()
					.filter(|id| !id.is_empty())
					.and_then(|id| self.cached_window(id))
					.or_else(|| self.last_context.as_ref().and_then(|ctx| ctx.window));
				let percent = window.map(|w| {
					u32::try_from((*tokens_after).saturating_mul(100) / w.max(1)).unwrap_or(100)
				});
				let input_limit = self.last_context.as_ref().and_then(|ctx| ctx.input_limit);
				let max_output_tokens = self
					.last_context
					.as_ref()
					.and_then(|ctx| ctx.max_output_tokens);
				Some(ContextUsage {
					used_tokens: *tokens_after,
					window,
					percent,
					input_limit,
					max_output_tokens,
					breakdown: Some(self.context_breakdown()),
				})
			},
			_ => None,
		};
		if let Some(ctx) = &context {
			self.last_context = Some(ctx.clone());
		}
		self.emit_journal_event(&event, context);
		Ok(event)
	}

	pub(crate) fn apply_history(&mut self, event: &JournalEvent) {
		// ATT-45 7.3: taint is sticky in-session — compaction folds
		// the fetching result out of history but the content may
		// survive in the summary, so only reopen/rewind recompute
		// (from the journal prefix) may clear it.
		if let EventKind::ToolResult { data, .. } = &event.kind
			&& crate::text_safety::tool_result_is_external_content(data)
		{
			self.external_content_tainted = true;
		}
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
			EventKind::ContextCompacted { .. } | EventKind::ContextMasked { .. } => {
				self.history_messages_stale_from = 0;
			},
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
			EventKind::ContextMasked { .. } => {
				// Masking clears reasoning on completed assistants; a row
				// left blank (empty text, no calls) must be sanitized out on
				// the next request build like a reopened fold.
				if self.history.iter().any(|entry| {
					entry.seq <= event.seq
						&& entry.message.role == MessageRole::Assistant
						&& entry.message.tool_calls.is_empty()
						&& entry.message.text.trim().is_empty()
				}) {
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

	/// Folds a freshly journaled event into the live per-turn rollup.
	fn record_turn_accounting(&mut self, event: &JournalEvent) {
		match &event.kind {
			EventKind::UserMessage { turn_id, .. } => {
				let same_turn = self
					.turn_accounting
					.as_ref()
					.is_some_and(|accounting| accounting.turn_id.as_str() == turn_id.as_str());
				if !same_turn {
					self.turn_accounting =
						Some(TurnAccumulator::new(turn_id.clone(), event.seq, event.ts));
				}
				if let Some(accounting) = self.turn_accounting.as_mut() {
					accounting.record_event(event);
				}
			},
			EventKind::AssistantMessage { turn_id, .. }
			| EventKind::ToolResult { turn_id, .. }
			| EventKind::TtsrInjection { turn_id, .. } => {
				let same_turn = self
					.turn_accounting
					.as_ref()
					.is_some_and(|accounting| accounting.turn_id.as_str() == turn_id.as_str());
				if !same_turn {
					self.turn_accounting =
						Some(TurnAccumulator::new(turn_id.clone(), event.seq, event.ts));
				}
				if let Some(accounting) = self.turn_accounting.as_mut() {
					accounting.record_event(event);
				}
			},
			EventKind::ContextCompacted { .. } => {
				if let Some(accounting) = self.turn_accounting.as_mut() {
					accounting.record_event(event);
				}
			},
			_ => {},
		}
	}

	/// Starts live rollup bookkeeping for one turn; the user message may
	/// already have initialized it with its journal seq/ts.
	fn begin_turn_accounting(&mut self, turn_id: &str, user_seq: u64) {
		let same_turn = self
			.turn_accounting
			.as_ref()
			.is_some_and(|accounting| accounting.turn_id.as_str() == turn_id);
		if !same_turn {
			self.turn_accounting = Some(TurnAccumulator::new(turn_id.to_string(), user_seq, now_ms()));
		}
		self.current_step_index = 0;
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
			stop_reason: reason.as_deref(),
		});
		{
			let hooks = Arc::clone(&self.hooks);
			let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
			hooks
				.project_stop(&self.session_id, turn_id, reason.as_deref(), &cancel)
				.await;
		}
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
		let accounting = self
			.turn_accounting
			.take()
			.filter(|accounting| accounting.turn_id.as_str() == turn_id);
		let turn_id = turn_id.to_string();
		self
			.append_prepared_event(Box::new(move |seq: u64, ts: u64| {
				let accounting = match accounting {
					Some(accounting) => accounting,
					None => TurnAccumulator::new(turn_id.clone(), seq, ts),
				};
				EventKind::TurnFinished {
					turn_id,
					data: TurnFinishedData {
						status,
						error,
						reason,
						summary: Some(accounting.into_summary(status, seq, ts)),
					},
				}
			}))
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
		state: &mut TurnState,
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
		if absorbed {
			// A real user steer begins a fresh empty-stop budget (donor
			// `agent-loop.ts:1455-1458,1478-1483`).
			state.empty_stops = 0;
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

	/// Journals composed-tool (subagent) usage as an accounting-only
	/// synthetic assistant row: folds count it in turn/session totals,
	/// while history replay, timeline, context usage, and `last_usage`
	/// skip synthetic rows. The row carries the parent turn model (never
	/// the child's), so turn-summary model attribution stays on the
	/// parent. No-op for an empty usage record.
	pub(crate) async fn append_synthetic_usage(
		&mut self,
		turn_id: &str,
		model: &str,
		usage: &ModelUsage,
	) -> Result<()> {
		let mut probe: Option<ModelUsage> = None;
		add_usage(&mut probe, usage);
		if probe.is_none() {
			return Ok(());
		}
		self
			.append_event(EventKind::AssistantMessage {
				turn_id: turn_id.to_string(),
				data:    AssistantMessageData {
					text:       String::new(),
					tool_calls: Vec::new(),
					reasoning:  String::new(),
					usage:      Some(usage.clone()),
					model:      (!model.is_empty()).then(|| model.to_string()),
					synthetic:  true,
					step_index: self.current_step_index,
				},
			})
			.await
			.map(|_| ())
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
					step_index: self.current_step_index,
				},
			})
			.await
			.map(|_| ())
	}

	/// Returns the latched system blocks for this turn, building and
	/// latching the four bands on first use. Later turns reuse
	/// Frozen/Stable; only Dynamic (compaction/rewind boundary) and the
	/// per-turn Volatile model line move.
	async fn turn_context_blocks(&mut self, model: &str, cancel: &CancelSignal) -> Vec<String> {
		if self.latched_bands.is_none() {
			let skills_index = if !self.latched.discovery_skills {
				String::new()
			} else {
				self.skills.read().map_or_else(
					|_| String::new(),
					|snapshot| {
						snapshot.render_index_with_cap(self.latched.context_skills_index_bytes.max(1))
					},
				)
			};
			// Reviewer F3: bounded memory index (empty when no store/fails).
			let memory_root = self.workspace.root().map(std::path::Path::to_path_buf);
			let memory_index = if self.latched.memory_enabled {
				self
					.memory
					.index(memory_root.as_deref(), cancel.clone())
					.await
					.unwrap_or_default()
			} else {
				String::new()
			};
			if is_cancelled(cancel) {
				// A cancelled turn must not latch bands: leave
				// `latched_bands` empty so the next turn rebuilds the
				// full Frozen/Stable/Dynamic set.
				return Vec::new();
			}
			let caps = crate::context_build::ContextCaps::from_latched(&self.latched);
			let bands = Self::build_bands_with_caps_and_latched(
				Arc::clone(&self.workspace),
				&self.config,
				&self.workspace_name,
				model,
				cancel,
				&skills_index,
				&memory_index,
				&caps,
				&self.latched,
			)
			.await;
			if is_cancelled(cancel) {
				return Vec::new();
			}
			self.latched_bands = Some(Arc::new(LatchedBands::new(bands)));
		} else if let Some(latched) = self.latched_bands.as_mut() {
			let latched = Arc::make_mut(latched);
			if !self.latched.memory_enabled {
				latched.set.dynamic.clear();
				latched.dynamic_hash = crate::context_build::BandHash([0; 32]);
			}
			latched.refresh_volatile(model);
		}
		self.latched_context_blocks()
	}

	pub(crate) fn latched_context_blocks(&self) -> Vec<String> {
		self
			.latched_bands
			.as_ref()
			.map_or_else(Vec::new, |latched| latched.set.clone().into_blocks())
	}

	/// Applies pending `AtCompaction` config and rebuilds the latched
	/// bands at a compaction boundary. A bounded timeout keeps a wedged
	/// port from stalling the append; a skipped rebuild leaves
	/// `latched_bands` empty so the next turn builds them.
	async fn refresh_config_at_compaction_boundary(&mut self, model_hint: Option<&str>) {
		let live = self.config.live_app_config();
		self.latched.refresh_at_compaction(&live);
		let model = model_hint
			.filter(|m| !m.is_empty())
			.map(str::to_string)
			.unwrap_or_else(|| self.turn_model.clone());
		if model.is_empty() {
			// No model to rebuild bands against: defer the full
			// rebuild to the next turn (always rebuilt pre-request)
			// instead of refreshing only the Dynamic band and
			// leaving stale Frozen/Stable bands in place.
			self.latched_bands = None;
			return;
		}
		self.latched_bands = None;
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let _ = tokio::time::timeout(
			std::time::Duration::from_secs(2),
			self.turn_context_blocks(&model, &cancel),
		)
		.await;
	}

	pub(crate) async fn run_turn(
		&mut self,
		input: &TurnPromptInput,
		turn_id: &str,
		user_seq: u64,
		cancel: CancelSignal,
		shared_records: &Arc<std::sync::Mutex<HashMap<String, PromptRecord>>>,
	) -> Result<()> {
		self.note_active_model(&input.model);
		let live = self.config.live_app_config();
		// Effective session budget: the live ceiling. Root sessions
		// follow live reloads in both directions; only a subagent
		// child's spawner-baked hard cap (`hard_step_cap`) clamps
		// raises, so `execution.max_steps` stays genuinely Live.
		let session_cap = match self.hard_step_cap {
			Some(hard) => live.execution_max_steps.min(hard),
			None => live.execution_max_steps,
		}
		.max(1);
		// Keep the latched config's max_steps aligned with the live
		// ceiling for root sessions so `ToolContext::session_max_steps`
		// (which reads `config.max_steps`) cannot clamp raised budgets
		// to the open-time value. Subagent children keep their baked
		// hard cap (`config.max_steps` was clamped at spawn).
		if self.hard_step_cap.is_none() {
			self.config.max_steps = live.execution_max_steps;
		}
		let mut state = TurnState::new(session_cap);
		state.soft_cap = self.config.subagents.soft_cap;
		self.last_turn_id = Some(turn_id.to_string());
		self.begin_turn_accounting(turn_id, user_seq);
		tracing::info!(
			ev = "turn.start",
			sid = %self.session_id,
			turn_id = %turn_id,
			model = %input.model,
			max_steps = session_cap,
		);
		if live.checkpoints_per_turn && !crate::app_host::is_subagent_session_id(&self.session_id) {
			Self::create_turn_checkpoint(&*self.git, &self.session_id, user_seq).await;
		}
		self.hooks.on_turn_start(&TurnStartEvent {
			session_id: &self.session_id,
			turn_id,
			model: &input.model,
		});
		// The initial context bands are built from `input.model`: the
		// per-step `before_model_call` hook below can revise the model
		// for the request and its journaling, never retroactively for
		// these bands.
		let mut context_blocks = self.turn_context_blocks(&input.model, &cancel).await;
		let mut system_tokens = estimate_context_blocks_tokens(&context_blocks);
		// Model of the most recent step after the `before_model_call`
		// hook (`input.model` until the first hook runs): journaling,
		// pending-usage folds, and compaction accounting all stamp
		// this, so a hook-revised model is what the journal records.
		let mut effective_model = input.model.clone();
		// One-shot reactive compaction for a context overflow rejection
		// on a step that committed nothing: compact once and retry the
		// same step; a second overflow fails the turn normally.
		let mut reactive_compaction_tried = false;
		// One-shot HTTP 400 signature recovery: clear historical reasoning +
		// thought signatures once and retry the same step without spending
		// the stream retry budget or mutating the journal.
		let mut signature_recovery_tried = false;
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
			// A compaction at the boundary applies pending AtCompaction
			// config and refreshes the latched bands; if the bounded
			// rebuild timed out, rebuild them here before this request.
			context_blocks = if self.latched_bands.is_none() {
				self.turn_context_blocks(&effective_model, &cancel).await
			} else {
				self.latched_context_blocks()
			};
			system_tokens = estimate_context_blocks_tokens(&context_blocks);
			// Sanitize-once gate (see `build_model_request`): re-sanitize
			// in place only after a dirtying append, before this step's
			// request syncs its shared history snapshot.
			if !self.history_clean {
				self.sanitize_in_place();
			}
			state.resolve_pending_loop_warnings(&self.history);
			let thinking = input
				.thinking_level
				.as_deref()
				.or_else(|| live.execution_thinking_level.as_deref());
			self.turn_thinking_level = thinking.map(str::to_string);
			let mut request = self.build_model_request(
				&effective_model,
				&context_blocks,
				thinking,
				input.max_output_tokens,
			);
			if state.wrap_up_active {
				// Tools-disabled final wrap-up step: tails an ephemeral user
				// notice on a copied request and empties the roster for this
				// request only (journal and latched roster untouched).
				request.tools = Arc::from(Vec::<crate::domain::ToolDefinition>::new());
				request.roster_fingerprint = 0;
				let messages = Arc::make_mut(&mut request.messages);
				messages.push(Message::user(crate::turn_loop::WRAP_UP_NOTICE));
			}
			self.hooks.before_model_call(&mut BeforeModelCall {
				session_id: &self.session_id,
				turn_id,
				request: &mut request,
			});
			self
				.hooks
				.project_prepare_request(&self.session_id, &mut request);
			// A hook may replace the roster; keep the fingerprint
			// honest for the router cache (rare path only).
			if self
				.roster_latch
				.as_ref()
				.is_some_and(|latch| !Arc::ptr_eq(&request.tools, &latch.tools))
			{
				request.roster_fingerprint = crate::domain::roster_fingerprint(&request.tools);
			}
			effective_model = request.model.clone();
			self.note_active_model(&effective_model);
			let outcome = Self::consume_attempt(
				Arc::clone(&self.model),
				Arc::clone(&self.sink),
				Arc::clone(&self.hooks),
				Arc::clone(&self.registry),
				&self.session_id,
				Arc::clone(&self.config.live_config),
				turn_id,
				&cancel,
				&request,
				&mut state,
			)
			.await;
			self.current_step_index = state.step_index;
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
				AttemptOutcome::Terminal { error, emitted } => {
					if error.code == ErrorCode::ContextOverflow && !emitted && !reactive_compaction_tried
					{
						reactive_compaction_tried = true;
						if self
							.force_compact_history(&effective_model, turn_id, &cancel, system_tokens)
							.await
						{
							// The overflow attempt is retried after compaction:
							// its uncommitted reasoning must not leak forward.
							state.pending_reasoning.clear();
							state.refund_step();
							continue;
						}
					}
					if !emitted
						&& !signature_recovery_tried
						&& crate::turn_loop::is_signature_retryable_error(&error)
					{
						signature_recovery_tried = true;
						let cleared = self.clear_historical_reasoning_and_signatures(user_seq);
						tracing::warn!(
							ev = "model.signature_recovery",
							sid = %self.session_id,
							turn_id = %turn_id,
							model = %effective_model,
							cleared_messages = cleared,
						);
						state.pending_reasoning.clear();
						state.refund_step();
						continue;
					}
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
			let step_textual_progress = receipt.textual_progress();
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
				AssistantOutcome::Continue => {
					if !is_cancelled(&cancel) {
						self
							.observe_cross_turn_step(&mut state, step_textual_progress, turn_id, &cancel)
							.await;
					}
					continue;
				},
				AssistantOutcome::Finished(result) => {
					if is_cancelled(&cancel) {
						state.take_step_exchanges();
					} else {
						self
							.observe_cross_turn_step(&mut state, step_textual_progress, turn_id, &cancel)
							.await;
					}
					return result;
				},
				AssistantOutcome::Tools { tool_calls, truncated } => {
					match self
						.run_tool_batch(
							turn_id,
							&effective_model,
							&cancel,
							&tool_calls,
							truncated,
							&mut state,
						)
						.await?
					{
						BatchOutcome::Continue => {
							self
								.observe_cross_turn_step(
									&mut state,
									step_textual_progress,
									turn_id,
									&cancel,
								)
								.await;
							continue;
						},
						BatchOutcome::Finished(result) => {
							state.take_step_exchanges();
							return result;
						},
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
		executed: bool,
		cancel: &CancelSignal,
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
		if executed {
			let hooks = Arc::clone(&self.hooks);
			hooks
				.project_post_tool(
					&self.session_id,
					turn_id,
					&call.id,
					&call.name,
					&call.arguments,
					&mut execution,
					cancel,
				)
				.await;
		} else {
			// Blocked/denied before execution: project PostToolUse
			// must not fire for a tool that never ran, but queued
			// PreToolUse pending hints are drained so they cannot
			// leak into a later call.
			self
				.hooks
				.project_drain_pending_hints(&self.session_id, &call.id);
		}
		tracing::info!(
			ev = "tool.result",
			sid = %self.session_id,
			turn_id = %turn_id,
			cid = %call.id,
			tool = %call.name,
			ok = execution.ok,
			duration_ms = execution.duration_ms.unwrap_or(0),
			truncated = execution.truncated,
		);
		let committed = self
			.append_event(EventKind::ToolResult {
				turn_id: turn_id.to_string(),
				data:    ToolResultData {
					call_id:             call.id.clone(),
					name:                Some(call.name.clone()),
					ok:                  execution.ok,
					content:             execution.content.clone(),
					error:               execution.error.clone(),
					truncated:           execution.truncated,
					// Executor flag (web/MCP tools set it), plus the
					// name-based rule: failed external calls may still
					// carry server error bodies, so taint on any outcome.
					external_content:    execution.external_content
						|| crate::text_safety::is_external_content_tool_name(&call.name),
					edit_context_before: execution.edit_context_before.clone(),
					edit_context_after:  execution.edit_context_after.clone(),
					details:             execution.details.clone(),
					duration_ms:         execution.duration_ms,
					step_index:          self.current_step_index,
				},
			})
			.await
			.map(|_| ());
		// A successfully committed `FsWrite`/`VcsWrite` result may have
		// changed the worktree through a tracked mutation path: advance
		// the epoch so repeat-call gating sees fresh state. `Exec`
		// results are untracked: they flag `exec_since_tree` so the
		// cross-turn guard compares a lazy tree snapshot instead of
		// bumping the epoch.
		if committed.is_ok() && execution.ok {
			let capabilities = crate::policy::call_subjects(&call.name, &call.arguments);
			let writes = capabilities.iter().any(|subject| {
				matches!(
					subject.capability,
					crate::policy::Capability::FsWrite | crate::policy::Capability::VcsWrite
				)
			});
			let execs = capabilities
				.iter()
				.any(|subject| subject.capability == crate::policy::Capability::Exec);
			if writes {
				self.mutation_epoch = self.mutation_epoch.wrapping_add(1);
				self.exec_since_tree = false;
			} else if execs {
				self.exec_since_tree = true;
			}
		}
		committed
	}
}
