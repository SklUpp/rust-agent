//! Long-lived RPC session: model/config state, transcript, and turn pump.
//!
//! The session mirrors `AgentSession` as far as the native backend allows and
//! owns everything the RPC transport needs between commands. It is deliberately
//! independent of the wire transport (frames go through [`FrameSink`]) and of
//! process-wide state, so another transport (ACP) can drive the same session.
//!
//! Native gaps are never papered over. A feature whose backend is missing
//! returns a precise error naming the seam (see `[RpcError]`); nothing reports
//! success for work that did not happen, and no token usage is invented.

use std::{
	collections::VecDeque,
	path::{Path, PathBuf},
	sync::{Arc, Mutex, MutexGuard},
	time::{Duration, Instant, SystemTime},
};

use pi_agent::{
	CancellationToken, TurnAck,
	state::{ContentPart as AgentContentPart, Message},
	supervisor::SubagentObserver,
	tools::{
		internal_urls::{InternalUrlRouter, UrlScope},
		task_catalog::EFFORT_SELECTORS,
		todo::TodoPhase,
	},
};
use serde_json::{Value, json};

use crate::{
	service_tier::{family as service_tier_family, realizes_priority},
	Error, Result,
	agent::{AgentRunner, Event as AgentEvent, RunRequest},
	approve::{ApprovalMode, Approvals},
	catalog::Catalog,
	config::{CompactionConfig, Config},
	output::{self, OutputMode},
	prompts::Prompts,
	runtime,
	session::{
		self, ContentPart, MessageContent, MessageEntry, SessionEntry, SessionMessage, SessionOptions,
		SessionStore, TurnBuilder, TurnRecord,
	},
	session_checkpoint::CheckpointHost,
	skills::{LoadOptions, SkillSnapshot},
};

use super::{
	host_tools::HostToolBridge,
	host_uris::HostUriBridge,
	types::{
		InterruptMode, QueueMode, RpcImage, RpcResponse, RpcSessionState,
		SubagentSubscriptionLevel,
	},
};

/// A precise prerequisite error: the native backend for this operation is absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prerequisite {
	pub code: &'static str,
	pub message: String,
}

impl Prerequisite {
	pub(super) fn new(code: &'static str, message: impl Into<String>) -> Self {
		Self { code, message: message.into() }
	}
}

impl std::fmt::Display for Prerequisite {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}: {}", self.code, self.message)
	}
}
/// Frame destination. Implemented by the JSONL writer and by other transports.
pub trait FrameSink: Send + Sync {
	fn send(&self, frame: Value);

	/// Send a response error that could not be produced synchronously.
	fn send_response(&self, response: RpcResponse) {
		self.send(response.into_value());
	}
}

/// One steering message carrying the exact user parts the client sent.
///
/// The native steering channel injects a message into the live conversation, so
/// images travel with it instead of being rejected. The wiring is
/// `RpcLaunch.steer` -> `PiAgentRunner::steer(Vec<pi_agent::ContentPart>)` ->
/// `SignalDispatcher` -> `SteeringEvent::InjectMessage { parts, .. }`; the
/// parts are rebuilt by the CLI entry point, which is the only place that may
/// know both types.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteeringMessage {
	pub text:   String,
	pub images: Vec<RpcImage>,
}

/// Steer hook supplied by the runner owner once `PiAgentRunner::steer` exists.
pub type SteerFn = Arc<dyn Fn(&SteeringMessage) -> bool + Send + Sync>;

/// Everything one RPC process needs that the CLI entry point has already resolved.
///
/// The approval surface is a *recipe*, not a built [`Approvals`]: [`RpcMode`]
/// constructs the [`ExtensionUiBridge`] first and installs it as both the
/// approval input and the `ask` channel before the session opens, so a headless
/// host answers permission prompts over `extension_ui_request` and never reads
/// the process terminal.
///
/// [`RpcMode`]: super::mode::RpcMode
/// [`ExtensionUiBridge`]: super::input::ExtensionUiBridge
pub struct RpcLaunch {
	pub runner:   Arc<dyn AgentRunner>,
	pub config:   Config,
	pub cwd:      PathBuf,
	pub prompts:  Prompts,
	/// One snapshot for this top-level session; tools and `skill://` share it.
	pub skill_snapshot: SkillSnapshot,
	pub skill_options:  LoadOptions,
	pub catalog:  Arc<Catalog>,
	/// Resolved credential-store path (`<agent dir>/agent.db`), resolved once by
	/// the CLI so no hidden default can pick a different store here.
	pub agent_db: PathBuf,
	pub approval_mode: ApprovalMode,
	pub allow:    Vec<String>,
	pub model:    Option<String>,
	pub provider: Option<String>,
	pub api_key:  Option<String>,
	pub thinking: Option<runtime::CliThinking>,
	/// No explicit `--model` and an existing session: restore the recorded
	/// branch model/role (TS `sdk.ts:1505-1545`).
	pub restore_model: bool,
	/// Armed prewalk target for this session; `None` leaves it disabled.
	pub prewalk: Option<crate::prewalk::PrewalkArm>,
	/// Explicit plan-yolo target; armed before the first prompt.
	pub plan_yolo: Option<crate::plan_yolo::PlanYoloArm>,
	pub max_time: Option<Duration>,
	pub max_turns: usize,
	pub tools_enabled: bool,
	pub prompt_cache_key: Option<String>,
	pub prompt_cache_key_inherited: bool,
	/// `--service-tier` was supplied at launch: it rearms the selection ahead
	/// of any recorded entry (TS precedence).
	pub service_tier_explicit: bool,
	pub provider_session_id: Option<String>,
	pub store_options: SessionOptions,
	/// Preopened writer store transferred from CLI preflight. When set,
	/// [`RpcSession::open`] reuses it instead of acquiring a second lease.
	pub preopened_store: Option<SessionStore>,
	/// Present when the host installed a live steering channel.
	pub steer: Option<SteerFn>,
}

/// Cancellation and steering surface for the turn currently running.
#[derive(Default)]
pub struct ActiveTurn {
	inner: Mutex<ActiveState>,
}

#[derive(Default)]
struct ActiveState {
	/// Run that currently owns this surface. A worker from an older run must not
	/// clear the steering hook of the run that replaced it.
	generation:  u64,
	cancel:      Option<CancellationToken>,
	steer:       Option<SteerFn>,
	bash:        std::collections::BTreeMap<u64, CancellationToken>,
	next_bash_id: u64,
}

impl ActiveTurn {
	#[must_use]
	pub fn steer_hook(&self) -> Option<SteerFn> {
		self.lock().steer.clone()
	}

	/// Inject a steering message (text and images) into the live turn.
	pub fn steer(&self, message: &SteeringMessage) -> std::result::Result<(), Prerequisite> {
		let guard = self.lock();
		if guard.cancel.is_none() {
			return Err(Prerequisite::new(
				"not_streaming",
				"cannot steer: no turn is streaming",
			));
		}
		let Some(hook) = guard.steer.as_ref() else {
			return Err(Prerequisite::new(
				"steer_unavailable",
				"steering is unavailable: this host installed no steering channel for the session",
			));
		};
		if hook(message) {
			Ok(())
		} else {
			Err(Prerequisite::new(
				"steer_unavailable",
				"steering is unavailable: the live turn closed its steering channel",
			))
		}
	}

	pub fn register_bash(&self) -> (u64, CancellationToken) {
		let token = CancellationToken::new();
		let mut guard = self.lock();
		guard.next_bash_id += 1;
		let id = guard.next_bash_id;
		guard.bash.insert(id, token.clone());
		(id, token)
	}

	pub fn clear_bash(&self, id: u64) {
		self.lock().bash.remove(&id);
	}

	/// Cancel every live bash run; a second concurrent run must not make the
	/// first uncancellable.
	#[must_use]
	pub fn abort_bash(&self) -> bool {
		let guard = self.lock();
		let mut cancelled = false;
		for token in guard.bash.values() {
			token.cancel();
			cancelled = true;
		}
		cancelled
	}

	fn lock(&self) -> MutexGuard<'_, ActiveState> {
		self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	pub(super) fn begin(
		&self,
		generation: u64,
		token: CancellationToken,
		steer: Option<SteerFn>,
	) {
		let mut guard = self.lock();
		guard.generation = generation;
		guard.cancel = Some(token);
		guard.steer = steer;
	}

	/// Release the surface only for the run that owns it; a superseded worker's
	/// `end` is a no-op so it cannot wipe the new run's steering hook.
	#[must_use]
	pub(super) fn end_if(&self, generation: u64) -> bool {
		let mut guard = self.lock();
		if guard.generation != generation {
			return false;
		}
		guard.cancel = None;
		guard.steer = None;
		true
	}
}

/// One user message entering a turn.
#[derive(Debug, Clone)]
pub struct TurnInput {
	pub text:         String,
	pub images:       Vec<RpcImage>,
	/// Detached plan continuation: no caller message, no goal window.
	pub continuation: bool,
}

/// Which logical queue a pending turn was accepted on. The pending list keeps
/// arrival order; the kind lets `get_queue`/`remove_queued` address the two
/// queues the client sees separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueKind {
	Steering,
	FollowUp,
}

impl QueueKind {
	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Steering => "steering",
			Self::FollowUp => "followUp",
		}
	}
}

/// One queued turn plus the queue it was accepted on.
#[derive(Debug, Clone)]
pub struct QueuedTurn {
	pub input: TurnInput,
	pub kind:  QueueKind,
}

/// Long-lived session state owned by the RPC transport.
pub struct RpcSession {
	pub(crate) runner:   Arc<dyn AgentRunner>,
	/// Credential store shared with the RPC auth bridge; every request this
	/// session builds resolves keys through it.
	pub(crate) resolver: Arc<dyn crate::rpc::auth::CredentialResolver>,
	pub(crate) config:   Config,
	pub(crate) cwd:      PathBuf,
	/// Process credential database, used by the inspector's OAuth status.
	pub(crate) agent_db: PathBuf,
	pub(crate) prompts:  Prompts,
	/// One snapshot per top-level session; discovery settings feed refreshes.
	pub(crate) skill_snapshot: SkillSnapshot,
	pub(crate) skill_options:  LoadOptions,
	pub(crate) catalog:  Arc<Catalog>,
	pub(crate) approvals: Approvals,
	pub(crate) store:    SessionStore,
	pub(crate) store_options: SessionOptions,
	pub(crate) history:  Vec<TurnRecord>,
	/// Recovered interrupted stream text, display-only. Surfaced to host frames
	/// for visibility only; never delivered to the model, journaled, or replayed.
	pub(crate) interrupted_fragment: Option<String>,
	/// Exact provider-ready context override (after compaction or rewind).
	pub(crate) history_messages: Option<Vec<Message>>,
	pub(crate) messages: Vec<Value>,
	/// Wire mirror replacement queued by a turn-end rewind cut. Applied after
	/// the settled turn's own `turn_end` frame, so that frame still describes
	/// the turn that actually ran, and before `agent_end`, so the abandoned
	/// tail never reaches the host.
	pub(crate) pending_wire: Option<Vec<Value>>,
	pub(crate) model:    Option<String>,
	pub(crate) provider: Option<String>,
	pub(crate) api_key:  Option<String>,
	/// Effective endpoint the active root credential belongs to.
	pub(crate) root_base_url: Option<String>,
	pub(crate) thinking: Option<runtime::CliThinking>,
	pub(crate) thinking_level: Option<String>,
	pub(crate) prompt_cache_key: Option<String>,
	pub(crate) prompt_cache_key_inherited: bool,
	/// One-way prewalk state machine for this session.
	pub(crate) prewalk: crate::prewalk::PrewalkState,
	pub(crate) provider_session_id: Option<String>,
	pub(crate) max_time: Option<Duration>,
	/// Wall-clock start of the whole session; `max_time` budgets the whole RPC
	/// session instead of resetting per turn.
	pub(crate) session_started: Instant,
	pub(crate) max_turns: usize,
	pub(crate) tools_enabled: bool,
	pub(crate) checkpoint_host: CheckpointHost,
	/// `--no-session` mirror of the live branch (no leading system message).
	pub(crate) in_memory_messages: Option<Vec<Message>>,
	pub(crate) is_streaming: bool,
	pub(crate) is_compacting: bool,
	pub(crate) auto_compaction: bool,
	pub(crate) auto_retry: bool,
	pub(crate) retry_abort: Option<CancellationToken>,
	pub(crate) steering_mode: QueueMode,
	pub(crate) follow_up_mode: QueueMode,
	pub(crate) interrupt_mode: InterruptMode,
	pub(crate) queued: VecDeque<QueuedTurn>,
	pub(crate) todo_phases: Vec<TodoPhase>,
	pub(crate) session_name: Option<String>,
	/// Per-provider-family priority selection (TS `ServiceTierByFamily`).
	/// Authoritative effective selection (TS `ServiceTierByFamily`, string
	/// values). Fast mode is a derived view, never a second map.
	pub(crate) service_tiers: std::collections::BTreeMap<String, String>,
	pub(crate) last_assistant_text: Option<String>,
	pub(crate) tokens_per_second: Option<f64>,
	pub(crate) steer: Option<SteerFn>,
	pub(crate) host_tools: Arc<HostToolBridge>,
	pub(crate) host_uris: Arc<HostUriBridge>,
	pub(crate) subagent_level: SubagentSubscriptionLevel,
	/// One router for every turn: the host URI bridge mounts its validated
	/// schemes here, and the runner hands the same handle to root and child
	/// `read`/`write` tools.
	pub(crate) internal_urls: Arc<InternalUrlRouter>,
	/// Live `memory://` session-id slot, updated on `new_session`/`switch_session`
	/// so record reads and writes follow the persisted conversation.
	pub(crate) memory_session: Option<Arc<std::sync::RwLock<Option<String>>>>,
	/// Observer fed to `RunRequest.subagent_observer` so the runner subscribes
	/// the registry to whichever supervisor it builds.
	pub(crate) observer: Arc<dyn SubagentObserver>,
	/// Session goal/budget controller (Goal Mode accounting + `+Nk` window).
	pub(crate) goal:     Arc<crate::goal::GoalRuntime>,
	/// ACP client reverse bridge installed by the ACP transport; copied into
	/// every `RunRequest` so native tools can call the client. `None` for RPC.
	pub(crate) acp_bridge: Option<crate::agent::AcpBridgeHandle>,
	/// ACP client-supplied MCP servers for this session (validated by the
	/// adapter); merged with file discovery by the runner's existing gate.
	pub(crate) mcp_servers: Vec<crate::config::DiscoveredMcpServer>,
	/// Host plan-mode wiring installed by the ACP transport: the write guard,
	/// the `xd://propose` handler and the plan reminder policy.
	pub(crate) plan_mode: crate::agent::PlanModeHooks,
	/// Live plan-mode probe handed to the hidden `goal` tool, which refuses
	/// `create`/`resume` while plan mode holds the exclusive mode slot.
	pub(crate) plan_mode_probe: Option<crate::goal_tool::PlanModeProbe>,
	/// Plan-yolo gate/pending shared with the host; `None` when the flag is off.
	pub(crate) plan_yolo: Option<Arc<crate::plan_yolo::PlanYoloShared>>,
	/// Planning tool selection to restore after approval or a failed arm.
	pub(crate) plan_yolo_tools: Option<crate::plan_yolo::PlanYoloToolSelection>,
	/// Failed approved switch surfaced to the turn owner instead of silently
	/// ending the run.
	pub(crate) plan_yolo_commit_error: Option<String>,
	/// Advisor cards queued by the active turn's sink; the transport drains
	/// them, persists one `custom_message`, and emits the wire frames.
	pub(crate) advisor_cards_tx: std::sync::mpsc::Sender<(String, serde_json::Value)>,
	pub(crate) advisor_cards_rx: std::sync::mpsc::Receiver<(String, serde_json::Value)>,
	/// Wakes the RPC card pump so an idle session publishes a settled card
	/// immediately instead of waiting for the next turn boundary.
	pub(crate) advisor_wake: Option<std::sync::mpsc::Sender<()>>,
}

impl RpcSession {
	/// Open the session described by the launch inputs.
	pub fn open(
		launch: RpcLaunch,
		mut approvals: Approvals,
		host_tools: Arc<HostToolBridge>,
		host_uris: Arc<HostUriBridge>,
		internal_urls: Arc<InternalUrlRouter>,
		observer: Arc<dyn SubagentObserver>,
		resolver: Arc<dyn crate::rpc::auth::CredentialResolver>,
	) -> Result<Self> {
		if launch.prewalk.is_some() && launch.plan_yolo.is_some() {
			return Err(Error::new(
				"--plan-yolo cannot be combined with an effective prewalk arm; choose one startup switch",
			));
		}
		let RpcLaunch {
			runner,
			config,
			cwd,
			prompts,
			skill_snapshot,
			skill_options,
			catalog,
			agent_db,
			approval_mode: _,
			allow: _,
			model,
			provider,
			api_key,
			thinking,
			restore_model,
			prewalk,
			plan_yolo,
			max_time,
			max_turns,
			tools_enabled,
			prompt_cache_key,
			prompt_cache_key_inherited,
			provider_session_id,
			store_options,
			preopened_store,
			steer,
			service_tier_explicit,
		} = launch;

		// Mount `skill://` on this session's router before any turn can read it;
		// the handler resolves only against this session's snapshot.
		if let Err(error) = internal_urls.register(Arc::new(
			crate::skill_protocol::SkillUrlHandler::new(skill_snapshot.clone()),
		)) {
			return Err(Error::new(error));
		}
		let memory_agent_dir = skill_options
			.agent_dir
			.clone()
			.unwrap_or_else(crate::dirs::agent_dir);

		let mut store = match preopened_store {
			Some(store) => store,
			None => SessionStore::open(&store_options),
		};
		for warning in store.take_warnings() {
			eprintln!("warning: {warning}");
		}
		if store.legacy_read_only() {
			return Err(Error::new(
				"cannot run RPC on a legacy JSONL session: read-only; import it into the SQLite store first",
			));
		}
		// Bind `memory://` to the persisted session id so session-scoped rows are
		// visible only to this conversation. The store must open first; a
		// disabled store has no id to scope.
		let memory_session_id = store.enabled().then(|| store.id().to_owned());
		let memory_handler = crate::memory_protocol::MemoryUrlHandler::new(
			memory_agent_dir,
			config.memory_backend(),
		)
		.with_session_id(memory_session_id)
		.with_embedding_provider(config.embedding_provider());
		let memory_session = Some(memory_handler.session_slot());
		if let Err(error) = internal_urls.register(Arc::new(memory_handler)) {
			return Err(Error::new(error));
		}
		// Requested persistence must never silently become ephemeral.
		if store_options.enabled && !store.enabled() {
			let reason = store
				.occupied()
				.or_else(|| store.corrupt_reason())
				.unwrap_or("session store unavailable");
			return Err(Error::new(format!(
				"cannot open session store: {reason}"
			)));
		}
		// Explicit user `tools.deny`/`tools.prompt`/`tools.allow` apply to the
		// whole session, including an alternate ACP approver (deny/prompt run
		// before it, allow resolves to Auto before it). `mcp:<server>:<tool>`
		// entries stay raw here; they are matched against the exact discovered
		// `(server_name, tool_name)` origin by the runtime, never against a
		// speculatively sanitized registered name. Deny wins over allow.
		approvals.deny.extend(config.tools_deny.iter().cloned());
		approvals.prompt.extend(config.tools_prompt.iter().cloned());
		approvals.allow.extend(config.tools_allow.iter().cloned());
		// The engine must report the persisted/resumed store id, not the
		// provisional id a transport chose before the store opened.
		approvals.set_hooks(config.hook_engine(store.id().to_string(), &cwd));
		let base_service_tiers = if store.has_service_tier_entry() {
			store.service_tier_by_family()
		} else {
			config.configured_service_tiers()
		};
		// `--service-tier` is the OpenAI-only override; other families survive.
		let live_service_tiers = crate::service_tier::overlay_openai(
			if service_tier_explicit {
				config.service_tier.as_deref()
			} else {
				None
			},
			&base_service_tiers,
		);
		if service_tier_explicit
			&& store.enabled()
			&& let Err(err) = store.append_service_tier_change(&live_service_tiers)
		{
			eprintln!("warning: cannot record service tier change: {err}");
		}
		// Every persisted session owns a `local://` artifact directory. Tools
		// may be configured without eval, so its creation cannot depend on the
		// eval mount; plan writes fail without this root.
		if store.enabled()
			&& let Some(artifacts) = store.file().and_then(session::artifacts_directory_for)
			&& let Err(err) = std::fs::create_dir_all(&artifacts)
		{
			return Err(Error::new(format!(
				"cannot create session artifacts directory {}: {err}",
				artifacts.display()
			)));
		}
		let thinking_level = thinking.and_then(|level| match level {
			runtime::CliThinking::Off => Some("off".to_string()),
			runtime::CliThinking::Auto => None,
			runtime::CliThinking::Effort(effort) => Some(effort.to_string()),
		});
		let history = if store.has_branch_context() {
			store.branch_history().map_err(Error::new)?
		} else {
			store.history().to_vec()
		};
		let messages = if store.enabled() {
			branch_wire_messages(&store)
		} else {
			Vec::new()
		};
		let session_name = store
			.title_slot()
			.map(|slot| slot.title.clone())
			.or_else(|| store.header().and_then(|header| header.title.clone()));
		let last_assistant_text = history
			.last()
			.map(|turn| turn.assistant.clone())
			.filter(|text| !text.is_empty());
		let mut checkpoint_host = CheckpointHost::new();
		checkpoint_host.rehydrate(&store);
		let todo_phases = store.branch_todo_phases();
		let (advisor_cards_tx, advisor_cards_rx) = std::sync::mpsc::channel();
		let auto_compaction = config.compaction.enabled();
		let mut session = Self {
			runner,
			resolver,
			config,
			cwd,
			agent_db,
			prompts,
			skill_snapshot,
			skill_options,
			catalog,
			approvals,
			store,
			store_options,
			history,
			interrupted_fragment: None,
			history_messages: None,
			messages,
			pending_wire: None,
			model,
			provider,
			api_key,
			root_base_url: None,
			thinking,
			thinking_level,
			prompt_cache_key,
			prompt_cache_key_inherited,
			prewalk: crate::prewalk::PrewalkState::new(prewalk),
			provider_session_id,
			max_time,
			session_started: Instant::now(),
			max_turns,
			tools_enabled,
			checkpoint_host,
			in_memory_messages: None,
			is_streaming: false,
			is_compacting: false,
			auto_compaction,
			auto_retry: false,
			retry_abort: None,
			steering_mode: QueueMode::All,
			follow_up_mode: QueueMode::OneAtATime,
			interrupt_mode: InterruptMode::Immediate,
			queued: VecDeque::new(),
			todo_phases,
			session_name,
			service_tiers: live_service_tiers,
			last_assistant_text,
			tokens_per_second: None,
			steer,
			host_tools,
			host_uris,
			subagent_level: SubagentSubscriptionLevel::Off,
			internal_urls,
			memory_session,
			observer,
			goal: Arc::new(crate::goal::GoalRuntime::new()),
			acp_bridge: None,
			mcp_servers: Vec::new(),
			plan_mode: crate::agent::PlanModeHooks::default(),
			plan_mode_probe: None,
			plan_yolo: None,
			plan_yolo_tools: None,
			plan_yolo_commit_error: None,
			advisor_cards_tx,
			advisor_cards_rx,
			advisor_wake: None,
		};
		if let Some(arm) = plan_yolo {
			// Explicit `--plan-yolo` is the grant: TS `armPlanYoloIfNeeded`
			// publishes `enabled: true` independently of `plan.enabled`.
			let gate =
				Arc::new(std::sync::Mutex::new(crate::acp::plan::PlanGate::new(true)));
			session.set_plan_yolo(Arc::new(crate::plan_yolo::PlanYoloShared::new(
				gate, arm,
			)));
		}
		session.refresh_root_endpoint();
		if restore_model
			&& let Some(restored) = session.restore_persisted_model(thinking.is_none())
		{
			eprintln!("Restored session model: {restored}");
		}
		session.refresh_root_endpoint();
		session.reconcile_goal_mode();
		// Same one-shot recovery as the CLI path: peek (don't consume) so a
		// crash before the next terminal message keeps the fragment.
		session.interrupted_fragment = session
			.store
			.recovered_partial_text()
			.map_err(|error| Error::with_source("cannot read recovered stream draft", error))?;
		Ok(session)
	}

	/// Shared by RPC and ACP: the branch's recorded model/role picks the route
	/// when the host supplied no explicit model. Authorization is required, as
	/// upstream `hasModelAuth` gates each restore candidate.
	fn restore_persisted_model(&mut self, restore_thinking: bool) -> Option<String> {
		let candidates = self
			.store
			.restorable_models(self.config.default_model.as_deref());
		for candidate in candidates {
			let Some((provider, rest)) = candidate.split_once('/') else {
				continue;
			};
			if provider.is_empty() {
				continue;
			}
			let (id, _) = runtime::split_effort(rest);
			if id.is_empty()
				|| !self
					.catalog
					.providers
					.get(provider)
					.is_some_and(|models| models.contains_key(id))
			{
				continue;
			}
			let candidate_endpoint = runtime::effective_endpoint(
				&self.catalog,
				&self.config,
				provider,
				id,
			)
			.ok();
			let same_route = self.provider.as_deref() == Some(provider)
				&& candidate_endpoint.is_some()
				&& candidate_endpoint.as_deref() == self.root_base_url.as_deref()
				&& self.api_key.as_deref().is_some_and(|key| !key.trim().is_empty());
			let stored_auth = self
				.resolver
				.peek_api_key(provider)
				.ok()
				.flatten()
				.is_some_and(|key| !key.trim().is_empty());
			if !same_route
				&& !stored_auth
				&& !runtime::provider_has_configured_auth(
					&self.catalog,
					&self.config,
					provider,
					None,
				)
			{
				continue;
			}
			let api_key = if same_route {
				self.api_key.clone()
			} else {
				self.config.resolve_api_key(provider)
			};
			self.provider = Some(provider.to_string());
			self.model = Some(id.to_string());
			self.api_key = api_key;
			if restore_thinking
				&& let Some(level) = runtime::thinking_suffix(rest)
			{
				self.thinking = Some(level);
				self.thinking_level = match level {
					runtime::CliThinking::Off => Some("off".to_string()),
					runtime::CliThinking::Auto => None,
					runtime::CliThinking::Effort(effort) => Some(effort.to_string()),
				};
			}
			self.refresh_root_endpoint();
			return Some(candidate);
		}
		None
	}

	/// Recompute the effective endpoint of the active route. Called whenever
	/// provider/model changes; the prewalk switch guard compares it with the
	/// target endpoint before reusing the root credential.
	fn refresh_root_endpoint(&mut self) {
		self.root_base_url = self
			.provider
			.as_deref()
			.zip(self.model.as_deref())
			.and_then(|(provider, model)| {
				runtime::effective_endpoint(&self.catalog, &self.config, provider, model).ok()
			});
	}

	// ---------------------------------------------------------------- state --

	/// Model selector currently in effect (`provider/model[:effort]` form).
	#[must_use]
	pub fn model_selector(&self) -> Option<String> {
		let model = self.model.as_deref()?;
		match self.thinking {
			Some(level) => Some(runtime::apply_thinking(model, level)),
			None => Some(model.to_string()),
		}
	}

	/// Wire `Model` object for the active model, built from catalog data only.
	#[must_use]
	pub fn model_object(&self) -> Option<Value> {
		let raw = self.model.as_deref()?;
		let (base, _) = runtime::split_effort(raw);
		let provider = self
			.provider
			.clone()
			.or_else(|| self.catalog.provider_of(base).map(str::to_string))?;
		let info = self.catalog.providers.get(&provider).and_then(|models| models.get(base));
		let connection = self.catalog.connections.get(&provider);
		let provider_cfg = self.config.providers.get(&provider);
		let api = connection
			.and_then(|c| c.api.clone())
			.or_else(|| provider_cfg.and_then(|p| p.api.clone()))
			.unwrap_or_else(|| {
				if provider_cfg.and_then(|p| p.base_url.as_deref()).is_some() {
					"openai-completions".to_string()
				} else {
					String::new()
				}
			});
		let base_url = connection
			.and_then(|c| c.base_url.clone())
			.or_else(|| provider_cfg.and_then(|p| p.base_url.clone()))
			.unwrap_or_default();
		let mut model = json!({
			"id": base,
			"name": info.and_then(|i| i.name.clone()).unwrap_or_else(|| base.to_string()),
			"api": api,
			"provider": provider,
			"baseUrl": base_url,
			"reasoning": info.is_some_and(|i| i.reasoning),
			"input": info
				.and_then(|i| i.input.clone())
				.unwrap_or_else(|| vec!["text".to_string()]),
			"cost": info
				.and_then(|i| i.cost.clone())
				.unwrap_or_else(|| json!({})),
			"contextWindow": info.and_then(|i| i.context_window).unwrap_or(runtime::DEFAULT_CONTEXT_LIMIT),
			"maxTokens": info.and_then(|i| i.max_tokens).unwrap_or(0),
		});
		if let Some(efforts) = info.and_then(|i| i.efforts.clone()) {
			model["thinking"] = json!({ "efforts": efforts });
		}
		Some(model)
	}

	/// All catalog models in wire form, sorted by provider then id.
	#[must_use]
	pub fn available_models(&self) -> Vec<Value> {
		let mut models = Vec::new();
		for (provider, entries) in &self.catalog.providers {
			for id in entries.keys() {
				let connection = self.catalog.connections.get(provider);
				let info = entries.get(id).expect("entry exists");
				let mut model = json!({
					"id": id,
					"name": info.name.clone().unwrap_or_else(|| id.clone()),
					"api": connection.and_then(|c| c.api.clone()).unwrap_or_default(),
					"provider": provider,
					"baseUrl": connection.and_then(|c| c.base_url.clone()).unwrap_or_default(),
					"reasoning": info.reasoning,
					"input": info.input.clone().unwrap_or_else(|| vec!["text".to_string()]),
					"cost": info.cost.clone().unwrap_or_else(|| json!({})),
					"contextWindow": info.context_window.unwrap_or(runtime::DEFAULT_CONTEXT_LIMIT),
					"maxTokens": info.max_tokens.unwrap_or(0),
				});
				if let Some(efforts) = &info.efforts {
					model["thinking"] = json!({ "efforts": efforts });
				}
				models.push(model);
			}
		}
		for (provider, provider_cfg) in &self.config.providers {
			let Some(base_url) = provider_cfg.base_url.as_deref() else {
				continue;
			};
			if !is_loopback_router_provider(provider, base_url) {
				continue;
			}
			let api_key = self
				.config
				.resolve_api_key(provider)
				.or_else(|| provider_cfg.api_key.clone());
			for id in fetch_loopback_provider_models(base_url, api_key.as_deref()) {
				let already_present = self
					.catalog
					.providers
					.get(provider)
					.is_some_and(|entries| entries.contains_key(&id));
				if already_present {
					continue;
				}
				models.push(json!({
					"id": id,
					"name": id,
					"api": provider_cfg.api.clone().unwrap_or_else(|| "openai-completions".to_string()),
					"provider": provider,
					"baseUrl": base_url,
					"reasoning": false,
					"input": ["text"],
					"cost": {},
					"contextWindow": runtime::DEFAULT_CONTEXT_LIMIT,
					"maxTokens": 0,
				}));
			}
		}
		models
	}

	/// Efforts the active model advertises, or `None` when it has no thinking
	/// surface at all.
	#[must_use]
	pub fn available_efforts(&self) -> Option<Vec<String>> {
		let raw = self.model.as_deref()?;
		let (base, _) = runtime::split_effort(raw);
		let provider = self
			.provider
			.clone()
			.or_else(|| self.catalog.provider_of(base).map(str::to_string))?;
		self.catalog
			.providers
			.get(&provider)
			.and_then(|models| models.get(base))
			.and_then(|info| info.efforts.clone())
	}

	/// `get_state` payload.
	pub fn state(&self, system_prompt: Option<Vec<String>>) -> RpcSessionState {
		let (queued_steering, queued_follow_up) = self.queue_snapshot();
		RpcSessionState {
			model: self.model_object(),
			thinking_level: self.thinking_level.clone(),
			is_streaming: self.is_streaming,
			is_compacting: self.is_compacting,
			steering_mode: self.steering_mode.as_str(),
			follow_up_mode: self.follow_up_mode.as_str(),
			interrupt_mode: self.interrupt_mode.as_str(),
			session_file: self.store_file_string(),
			session_id: self.session_id(),
			session_name: self.session_name.clone(),
			auto_compaction_enabled: self.auto_compaction,
			queued_message_count: self.queued.len(),
			queued_steering,
			queued_follow_up,
			todo_phases: serde_json::to_value(&self.todo_phases).unwrap_or_else(|_| json!([])),
			fast_mode_enabled: self.fast_mode_enabled(),
			tokens_per_second: self.tokens_per_second,
			fast_mode_active: self.fast_mode_active(),
			message_count: self.messages.len(),
			system_prompt,
			dump_tools: self.dump_tools(),
			context_usage: self.context_usage(),
		}
	}

	/// `dumpTools`: registry schemas in the shape clients display.
	///
	/// The native registry exposes OpenAI `tools` entries, so each one is
	/// unwrapped to `{name, description, parameters}`. `examples` is absent
	/// because native tools carry none.
	fn dump_tools(&self) -> Option<Vec<Value>> {
		if !self.tools_enabled {
			return Some(Vec::new());
		}
		let registry = runtime::build_registry(&[]).ok()?;
		Some(
			registry
				.schemas()
				.into_iter()
				.filter_map(|schema| {
					let function = schema.get("function")?;
					Some(json!({
						"name": function.get("name")?.clone(),
						"description": function.get("description")?.clone(),
						"parameters": function.get("parameters")?.clone(),
					}))
				})
				.collect(),
		)
	}

	/// Context occupancy of the newest provider request on the active branch.
	///
	/// Reads the persisted prompt-side counters (`input + cacheRead +
	/// cacheWrite`, `totalTokens` fallback) through
	/// [`SessionStore::latest_context_tokens`]; it never sums events, so a turn
	/// with several provider requests cannot double-count. `None` means no
	/// request on the branch reported usage.
	#[must_use]
	pub fn context_usage(&self) -> Option<Value> {
		let provider_tokens =
			self.store.latest_context_tokens().or_else(|| self.in_memory_context_tokens());
		// Floor by the local stored estimate: provider usage anchors the newest
		// *request*, which under-reports the stored history after a model switch,
		// a tool burst, or an on-wire payload shrink. The donor uses the same
		// `max(provider, storedEstimate)` floor for the compaction decision.
		let tokens = match provider_tokens {
			Some(tokens) => tokens.max(self.stored_context_tokens()),
			None => self.stored_context_tokens(),
		};
		if tokens == 0 {
			return None;
		}
		let limit = self.context_limit()?;
		Some(json!({
			"tokens": tokens,
			"contextWindow": limit,
			"percent": if limit == 0 {
				0.0
			} else {
				(tokens as f64 / limit as f64) * 100.0
			},
		}))
	}

	/// Local estimate of the stored conversation plus non-message overhead,
	/// independent of provider-reported usage (donor
	/// `estimateStoredContextTokens`).
	fn stored_context_tokens(&self) -> u64 {
		self.non_message_context_tokens() + self.context_message_tokens()
	}

	/// Token overhead outside the conversation: system prompt, tool schemas,
	/// context files/personality/append prompt, and skills.
	fn non_message_context_tokens(&self) -> u64 {
		let (system_prompt, system_tools, system_context, skills) =
			self.non_message_context_breakdown();
		system_prompt + system_tools + system_context + skills
	}

	/// Per-category non-message overhead, shared by the usage floor and the
	/// context breakdown so the two can never disagree.
	fn non_message_context_breakdown(&self) -> (u64, u64, u64, u64) {
		let count = |text: &str| pi_agent::Tokenizer::count_text(text) as u64;
		let system_prompt = self.prompts.system.as_deref().map_or(0, |text| count(text));
		let tools = self
			.dump_tools()
			.map(|tools| serde_json::to_string(&tools).unwrap_or_default())
			.unwrap_or_default();
		let mut context = String::new();
		for file in &self.prompts.files {
			context.push_str(&file.content);
			context.push('\n');
		}
		// Personality is already rendered inside the default system prompt
		// (`# Personality`); counting it again would double the category.
		if let Some(append) = self.runtime_append_prompt() {
			context.push_str(&append);
		}
		let mut skills_text = String::new();
		for skill in self.skill_snapshot.prompt_skills() {
			skills_text.push_str(&skill.name);
			skills_text.push_str(": ");
			skills_text.push_str(&skill.description);
			skills_text.push('\n');
		}
		(system_prompt, count(&tools), count(&context), count(&skills_text))
	}

	/// Occupancy of the newest reported request in the in-memory mirror.
	///
	/// Same formula as [`SessionStore::latest_context_tokens`] (`contextTokens`,
	/// then the prompt counters, then `totalTokens`), minus the provider-side
	/// orchestration subtraction that only TS-written logs carry. `None` when no
	/// mirrored assistant message reported usage.
	fn in_memory_context_tokens(&self) -> Option<u64> {
		self
			.in_memory_messages
			.as_ref()?
			.iter()
			.rev()
			.filter(|message| message.role == pi_agent::Role::Assistant)
			.find_map(|message| message.usage.as_ref())
			.map(|usage| {
				let usage = session::Usage::from(*usage);
				if let Some(context) = usage.context_tokens {
					return context;
				}
				let prompt = usage.input + usage.cache_read + usage.cache_write;
				if prompt > 0 {
					return prompt;
				}
				let total = usage.total_tokens;
				if total > 0 {
					total
				} else {
					usage.input + usage.output + usage.cache_read + usage.cache_write
				}
			})
	}

	fn context_limit(&self) -> Option<usize> {
		let raw = self.model.as_deref()?;
		let (base, _) = runtime::split_effort(raw);
		let provider = self
			.provider
			.clone()
			.or_else(|| self.catalog.provider_of(base).map(str::to_string))?;
		// Custom/router models are discoverable without a declared window (their
		// provider block carries no catalog row). The runtime already budgets
		// them with [`runtime::DEFAULT_CONTEXT_LIMIT`], so report that same
		// window instead of 0.
		Some(self.catalog.context_window(&provider, base).unwrap_or(runtime::DEFAULT_CONTEXT_LIMIT))
	}

	#[must_use]
	pub fn session_id(&self) -> String {
		if self.store.enabled() {
			self.store.id().to_string()
		} else {
			self.store_options
				.id
				.clone()
				.unwrap_or_else(|| "in-memory".to_string())
		}
	}

	#[must_use]
	pub fn store_file_string(&self) -> Option<String> {
		self.store.file().map(|path| path.display().to_string())
	}

	/// The same `(session_id, session_file)` pair a `RunRequest` carries for this
	/// store: persisted, non-v1 logs only. Used to close exactly the scope the
	/// runs used, never the ACP client id.
	pub(crate) fn session_scope_identity(&self) -> (Option<String>, Option<PathBuf>) {
		let persisted = self.store.enabled() && !self.store.is_v1();
		if !persisted {
			return (None, None);
		}
		(
			Some(self.store.id().to_string()),
			self.store.file().map(Path::to_path_buf),
		)
	}

	/// `get_session_stats` payload. Token totals come from the store's
	/// cumulative usage index (one contribution per persisted assistant entry);
	/// reasoning/cost/premium figures are read from the same persisted usage
	/// objects without touching the token totals.
	#[must_use]
	pub fn stats(&self) -> Value {
		let usage = self.store.session_usage();
		let mut reasoning = 0u64;
		let mut cost = 0.0f64;
		let mut premium_requests = 0u64;
		for entry in self.store.messages() {
			if entry.message.role != "assistant" {
				continue;
			}
			let Some(usage) = &entry.message.usage else {
				continue;
			};
			reasoning = reasoning.saturating_add(usage.reasoning_tokens.unwrap_or(0));
			if let Some(entry_cost) = &usage.cost {
				cost += entry_cost.total;
			}
			premium_requests = premium_requests.saturating_add(
				usage
					.extra
					.get("premiumRequests")
					.and_then(Value::as_u64)
					.unwrap_or(0),
			);
		}
		let mut stats = json!({
			"sessionId": self.session_id(),
			"userMessages": self
				.messages
				.iter()
				.filter(|message| message.get("role").and_then(Value::as_str) == Some("user"))
				.count(),
			"assistantMessages": self
				.messages
				.iter()
				.filter(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
				.count(),
			"toolCalls": self
				.messages
				.iter()
				.filter_map(|message| message.get("content").and_then(Value::as_array))
				.flatten()
				.filter(|part| part.get("type").and_then(Value::as_str) == Some("toolCall"))
				.count(),
			"toolResults": self
				.messages
				.iter()
				.filter(|message| message.get("role").and_then(Value::as_str) == Some("toolResult"))
				.count(),
			"totalMessages": self.messages.len(),
			"tokens": {
				"input": usage.input,
				"output": usage.output,
				"reasoning": reasoning,
				"cacheRead": usage.cache_read,
				"cacheWrite": usage.cache_write,
				"total": usage.total_tokens,
			},
			"premiumRequests": premium_requests,
			"cost": cost,
		});
		if let Some(file) = self.store_file_string() {
			stats["sessionFile"] = json!(file);
		}
		if let Some(context) = self.context_usage() {
			stats["contextUsage"] = context;
		}
		stats
	}

	// ------------------------------------------------------------ fast mode --

	/// Provider family whose service-tier knob governs the active model, or
	/// `None` when the model exposes no serving-priority control.
	///
	/// Port of TS `serviceTierFamily` (`packages/ai/src/types.ts`): OpenRouter
	/// ids are classified by namespace, `anthropic-messages` models belong to
	/// the Anthropic family on any provider, and custom OpenAI-compatible relays
	/// serving OpenAI ids are OpenAI family unless the provider owns a separate
	/// control (Fireworks) or rejects the field (GitHub Copilot).
	fn service_tier_family(&self) -> Option<&'static str> {
		let (provider, api, id) = self.active_model_parts()?;
		service_tier_family(&provider, api.as_deref(), &id)
	}

	/// TS `ServiceTierByFamily` view of the RPC owner's boolean selection:
	/// `true` becomes `"priority"`, absent families stay absent.
	pub(crate) fn service_tier_by_family(&self) -> std::collections::BTreeMap<String, String> {
		self.service_tiers.clone()
	}

	/// Whether the user selected priority for the active model's family
	/// (TS `isFastModeEnabled`).
	#[must_use]
	pub fn fast_mode_enabled(&self) -> bool {
		self
			.service_tier_family()
			.is_some_and(|family| {
				self.service_tiers.get(family).map(String::as_str) == Some("priority")
			})
	}

	/// Whether priority will actually be realized on the wire for the active
	/// model (TS `isFastModeActive`). Until the runner forwards
	/// `RunRequest.service_tier_by_family`, the selection is stored but not realized, so
	/// this stays `false` instead of claiming a wire effect that did not happen.
	#[must_use]
	pub fn fast_mode_active(&self) -> bool {
		let Some((provider, api, id)) = self.active_model_parts() else {
			return false;
		};
		self.fast_mode_enabled() && realizes_priority(&provider, api.as_deref(), &id)
	}

	/// Apply `set_fast_mode`; returns whether the model has a service-tier knob
	/// (TS `setFastMode` return value).
	pub fn set_fast_mode(&mut self, enabled: bool) -> bool {
		let Some(family) = self.service_tier_family() else {
			return false;
		};
		if enabled {
			self.service_tiers
				.insert(family.to_string(), "priority".to_string());
		} else {
			self.service_tiers.remove(family);
		}
		// TS `setServiceTierFamily` journals the whole effective map, so an
		// explicit toggle survives resume and fork.
		if self.store.enabled()
			&& let Err(err) = self.store.append_service_tier_change(&self.service_tiers)
		{
			eprintln!("warning: cannot record service tier change: {err}");
		}
		true
	}

	/// Provider, wire api and bare model id of the active selection.
	fn active_model_parts(&self) -> Option<(String, Option<String>, String)> {
		let raw = self.model.as_deref()?;
		let (base, _) = runtime::split_effort(raw);
		let provider = self
			.provider
			.clone()
			.or_else(|| self.catalog.provider_of(base).map(str::to_string))?;
		let api = self
			.catalog
			.connections
			.get(&provider)
			.and_then(|connection| connection.api.clone())
			.or_else(|| {
				self.config
					.providers
					.get(&provider)
					.and_then(|connection| connection.api.clone())
			});
		Some((provider, api, base.to_string()))
	}

	// ------------------------------------------------------------------ acp --

	/// Install the ACP client reverse bridge this session's turns hand to the
	/// native tools. The ACP driver calls this once per session; RPC leaves it
	/// `None`.
	pub fn set_acp_bridge(
		&mut self,
		bridge: Option<std::sync::Arc<dyn pi_agent::AcpClientBridge>>,
	) {
		self.acp_bridge = bridge.map(crate::agent::AcpBridgeHandle);
	}

	/// Replace the ACP-supplied MCP servers this session merges into each run.
	pub fn set_mcp_servers(&mut self, servers: Vec<crate::config::DiscoveredMcpServer>) {
		self.mcp_servers = servers;
	}

	/// Install the host plan-mode wiring (write guard, `xd://propose` handler,
	/// reminder policy) copied into every later `RunRequest`.
	pub fn set_plan_mode(&mut self, hooks: crate::agent::PlanModeHooks) {
		self.plan_mode = hooks;
	}

	/// Install the plan-yolo gate shared with the host and derive its hooks.
	pub fn set_plan_yolo(
		&mut self,
		shared: Arc<crate::plan_yolo::PlanYoloShared>,
	) {
		// The hooks are published by `arm_plan_yolo` only after the gate and
		// tool selection are provably usable, so a failed arm leaves the
		// ordinary/default hooks in place.
		self.plan_yolo = Some(shared);
	}

	fn plan_artifacts(&self) -> Option<PathBuf> {
		self.store
			.file()
			.filter(|_| self.store.enabled())
			.and_then(crate::session::artifacts_directory_for)
	}

	/// Install the live plan-mode probe the hidden `goal` tool consults.
	pub fn set_plan_mode_probe(&mut self, probe: Option<crate::goal_tool::PlanModeProbe>) {
		self.plan_mode_probe = probe;
	}

	/// Take a failed approved plan-yolo switch so the turn owner can fail the
	/// run instead of reporting success after implementing nothing.
	#[must_use]
	pub fn take_plan_yolo_commit_error(&mut self) -> Option<String> {
		self.plan_yolo_commit_error.take()
	}

	/// Drain advisor cards queued since the last boundary. Each card is written
	/// once as a `custom_message` (resume replays it); the caller emits the
	/// returned `(content, details)` pairs as frames, never a second card.
	pub fn take_advisor_cards(&mut self) -> Vec<(String, serde_json::Value)> {
		let mut cards = Vec::new();
		while let Ok(card) = self.advisor_cards_rx.try_recv() {
			cards.push(card);
		}
		if self.store.enabled() {
			for (content, details) in &cards {
				if let Err(err) = self.store.append_custom_message(
					crate::advisor_runtime::CARD_CUSTOM_TYPE,
					content,
					true,
					details.clone(),
				) {
					eprintln!("warning: {err}");
				}
			}
		}
		cards
	}

	/// Install the wake sender used by the RPC card pump before any turn.
	pub fn set_advisor_wake(&mut self, wake: std::sync::mpsc::Sender<()>) {
		self.advisor_wake = Some(wake);
	}

	/// Scope tuple the runner keys advisor state by.
	pub(crate) fn advisor_scope(&self) -> (Option<String>, Option<PathBuf>) {
		(
			self.store.enabled().then(|| self.store.id().to_string()),
			self.store.file().map(Path::to_path_buf),
		)
	}

	/// Conversation boundary: re-prime advisor state for the new transcript.
	pub fn reset_advisor_boundary(&self) {
		let (id, file) = self.advisor_scope();
		self
			.runner
			.advisor_reset_boundary(id.as_deref(), file.as_deref(), &[]);
	}

	/// Rendered advisor status for the live scope, if a manager exists.
	#[must_use]
	pub fn advisor_status(&self) -> Option<String> {
		let (id, file) = self.advisor_scope();
		self
			.runner
			.advisor_status(id.as_deref(), file.as_deref())
	}

	/// Journal the failed cutover so a resumed session sees the turn was not a
	/// successful implementation; the live error frame is not durable.
	pub fn record_plan_yolo_commit_failure(&mut self, error: &str) -> Option<String> {
		if !self.store.enabled() {
			return None;
		}
		match self.store.append_plan_yolo_switch_failure(error) {
			Ok(id) => Some(id),
			Err(err) => {
				eprintln!("warning: cannot record plan-yolo switch failure: {err}");
				None
			},
		}
	}

	/// Persist the shared exclusive `mode_change` slot (`"plan"`, `"none"`, or
	/// the goal modes). Plan and Goal cannot hold it at once.
	pub fn append_mode_change(&mut self, mode: &str, data: Option<Value>) -> Result<()> {
		self.store.append_mode_change(mode, data).map(|_| ()).map_err(Error::new)
	}

	/// Last `mode_change` on the active branch, cloned for callers that must
	/// not borrow the store.
	#[must_use]
	pub fn latest_mode_change(&self) -> Option<(String, Option<Value>)> {
		self
			.store
			.latest_mode_change()
			.map(|(mode, data)| (mode.to_string(), data.cloned()))
	}

	// --------------------------------------------------------------- models --

	/// Set the active model by provider id and model id.
	pub fn set_model(&mut self, provider: &str, model_id: &str) -> Result<()> {
		let catalog_has = self
			.catalog
			.providers
			.get(provider)
			.is_some_and(|models| models.contains_key(model_id));
		if !catalog_has {
			let has_custom_endpoint = self
				.config
				.providers
				.get(provider)
				.and_then(|p| p.base_url.as_deref())
				.is_some();
			if !has_custom_endpoint {
				if self.catalog.providers.contains_key(provider) {
					return Err(Error::new(format!(
						"Unknown model for provider {provider}: {model_id}"
					)));
				}
				return Err(Error::new(format!("Unknown provider: {provider}")));
			}
			if model_id.trim().is_empty() || model_id.chars().any(char::is_control) {
				return Err(Error::new(format!(
					"Invalid model id for provider {provider}: {model_id}"
				)));
			}
		}
		// one-shot CLI path.
		let provider_changed = self.provider.as_deref() != Some(provider)
			|| self.model.as_deref() != Some(model_id);
		if provider_changed {
			self.prompt_cache_key = None;
		}
		self.model = Some(model_id.to_string());
		self.provider = Some(provider.to_string());
		self.api_key = self.config.resolve_api_key(provider);
		self.refresh_root_endpoint();
		self.thinking_level = match self.thinking {
			Some(runtime::CliThinking::Effort(effort)) => Some(effort.to_string()),
			Some(runtime::CliThinking::Off) => Some("off".to_string()),
			Some(runtime::CliThinking::Auto) | None => None,
		};
		if self.available_efforts().is_none() {
			self.thinking = None;
			self.thinking_level = None;
		}
		Ok(())
	}

	/// Next model in catalog order (`cycle_model`).
	pub fn cycle_model(&mut self) -> Option<Value> {
		let models = self.available_models();
		if models.is_empty() {
			return None;
		}
		let current_id = self.model.clone();
		let current_provider = self.provider.clone();
		let position = models.iter().position(|model| {
			model.get("id").and_then(Value::as_str) == current_id.as_deref()
				&& model.get("provider").and_then(Value::as_str) == current_provider.as_deref()
		});
		let next = models
			.get(position.map_or(0, |index| (index + 1) % models.len()))
			.cloned()?;
		let provider = next.get("provider").and_then(Value::as_str)?.to_string();
		let id = next.get("id").and_then(Value::as_str)?.to_string();
		self.set_model(&provider, &id).ok()?;
		Some(json!({ "model": next, "thinkingLevel": self.thinking_level, "isScoped": false }))
	}

	/// Set an explicit thinking level. The level must be a valid selector and,
	/// when the model advertises efforts, one of them.
	pub fn set_thinking_level(&mut self, level: &str) -> Result<()> {
		let Some(parsed) = runtime::parse_cli_thinking(level) else {
			return Err(Error::new(format!(
				"Unknown thinking level: {level} (valid: {}, auto)",
				EFFORT_SELECTORS.join(", ")
			)));
		};
		if let runtime::CliThinking::Effort(effort) = parsed {
			if let Some(efforts) = self.available_efforts() {
				if !efforts.iter().any(|candidate| candidate == effort) {
					return Err(Error::new(format!(
						"Model does not support thinking level \"{effort}\" (valid: {})",
						efforts.join(", ")
					)));
				}
			}
		}
		// TS `setThinkingLevel` clears the inherited prompt-cache identity only
		// when the effective selection actually changes: entering auto from a
		// fixed level, or a different resolved level. Re-applying the same level
		// (and rejected input, which returns above) keeps the inherited key.
		let was_auto = self.thinking == Some(runtime::CliThinking::Auto);
		// TS stores and compares the *resolved* level (`model-controls.ts:541-552`).
		// A restored raw suffix such as `max` may resolve to `high`, and a
		// non-reasoning target resolves every raw effort to `None`; comparing the
		// raw identifier would report a false change and drop the inherited key.
		let previous_effective = match self.thinking {
			Some(runtime::CliThinking::Off) => Some("off".to_string()),
			Some(thinking @ runtime::CliThinking::Effort(_)) => {
				self.model.as_deref().and_then(|model| {
					let provider = self
						.provider
						.as_deref()
						.or_else(|| self.catalog.provider_of(model))
						.unwrap_or_default();
					runtime::resolve_thinking_effort(
						&self.catalog,
						provider,
						model,
						Some(thinking),
					)
				})
			},
			_ => None,
		};
		let changed = match parsed {
			runtime::CliThinking::Auto => !was_auto,
			runtime::CliThinking::Off => {
				was_auto || previous_effective.as_deref() != Some("off")
			},
			runtime::CliThinking::Effort(_) => {
				let provider = self
					.provider
					.as_deref()
					.or_else(|| self.model.as_deref().and_then(|id| self.catalog.provider_of(id)))
					.unwrap_or_default();
				let effective = self.model.as_deref().and_then(|model| {
					runtime::resolve_thinking_effort(
						&self.catalog,
						provider,
						model,
						Some(parsed),
					)
				});
				was_auto || effective.as_deref() != previous_effective.as_deref()
			},
		};
		self.thinking = Some(parsed);
		self.thinking_level = match parsed {
			runtime::CliThinking::Off => Some("off".to_string()),
			runtime::CliThinking::Auto => None,
			runtime::CliThinking::Effort(effort) => Some(effort.to_string()),
		};
		if changed && self.prompt_cache_key_inherited {
			self.prompt_cache_key = None;
			self.prompt_cache_key_inherited = false;
		}
		Ok(())
	}

	/// Cycle `off` -> advertised efforts -> `off`. `Value::Null` means the
	/// model advertises no levels (upstream answers `null`, not an error).
	pub fn cycle_thinking_level(&mut self) -> Result<Value> {
		let efforts = self.available_efforts().unwrap_or_default();
		if efforts.is_empty() {
			return Ok(Value::Null);
		}
		let mut levels = vec!["off".to_string()];
		levels.extend(efforts);
		let current = self.thinking_level.clone().unwrap_or_else(|| "off".to_string());
		let next = levels
			.iter()
			.position(|level| *level == current)
			.map_or(0, |index| (index + 1) % levels.len());
		let level = levels[next].clone();
		self.set_thinking_level(&level)?;
		Ok(json!({ "level": self.thinking_level }))
	}

	// ------------------------------------------------------------- sessions --

	/// Keep `memory://` scoped to the current persisted session after a swap.
	fn rebind_memory(&self) {
		let Some(slot) = &self.memory_session else {
			return;
		};
		let session_id = self.store.enabled().then(|| self.store.id().to_owned());
		if let Ok(mut current) = slot.write() {
			*current = session_id;
		}
	}

	/// Rebind hook state to the current session id after a store swap so
	/// `SessionStart` runs once for the new log.
	fn rebind_hooks(&mut self) {
		let hooks = self
			.config
			.hook_engine(self.store.id().to_string(), &self.cwd);
		self.approvals.set_hooks(hooks);
	}

	/// Start a fresh session log, keeping the prompt inputs and route.
	pub fn new_session(&mut self, parent_session: Option<&str>) -> Result<()> {
		let old_scope = self.session_scope_identity();
		let mut options = self.store_options.clone();
		options.id = None;
		options.continue_latest = false;
		options.parent_session = parent_session.map(str::to_string);
		options.dir = self
			.store
			.file()
			.and_then(|path| path.parent().map(Path::to_path_buf))
			.or(options.dir);
		let mut store = SessionStore::open(&options);
		for warning in store.take_warnings() {
			eprintln!("warning: {warning}");
		}
		if options.enabled && !store.enabled() {
			let reason = store
				.occupied()
				.or_else(|| store.corrupt_reason())
				.unwrap_or("session store unavailable");
			return Err(Error::new(format!("cannot create session: {reason}")));
		}
		if store.is_v1() {
			return Err(Error::new("cannot start a new session from a legacy v1 log"));
		}
		// `parent_session` is persisted in `SessionHeader` at creation, so the
		// lineage survives a reload of the new log.
		// Read the recovered draft before committing the swap: a storage
		// failure then leaves the previous session (and a failed `handoff`)
		// untouched instead of half-switched.
		let interrupted_fragment = store
			.recovered_partial_text()
			.map_err(|error| Error::with_source("cannot read recovered stream draft", error))?;
		self.store = store;
		// A fresh session must not inherit the closed session's elapsed
		// `--max-time` budget.
		self.session_started = Instant::now();
		self.rebind_hooks();
		self.rebind_memory();
		self.restore_service_tiers();
		self.history.clear();
		self.history_messages = None;
		self.messages.clear();
		self.pending_wire = None;
		self.in_memory_messages = None;
		self.todo_phases.clear();
		self.session_name = None;
		self.last_assistant_text = None;
		self.checkpoint_host = CheckpointHost::new();
		self.checkpoint_host.rehydrate(&self.store);
		self.reset_advisor_boundary();
		self.restore_service_tiers();
		// Session or branch changed: the fragment was re-read for the new scope
		// before the swap (peek keeps it crash-safe), so it cannot leak across
		// sessions or branches.
		self.interrupted_fragment = interrupted_fragment;
		let target = self.session_scope_identity();
		self.runner
			.reopen_session(target.0.as_deref(), target.1.as_deref());
		let old_identified = old_scope.0.is_some() || old_scope.1.is_some();
		if old_identified && target != old_scope {
			if let Some(ticket) = self
				.runner
				.close_session(old_scope.0.as_deref(), old_scope.1.as_deref())
			{
				self.runner.release_session_scope(
					old_scope.0.as_deref(),
					old_scope.1.as_deref(),
					ticket,
				);
			}
		}
		Ok(())
	}

	/// Switch to an existing session log.
	pub fn switch_session(&mut self, path: &Path) -> Result<()> {
		let old_scope = self.session_scope_identity();
		let dir = path.parent().map(Path::to_path_buf);
		let id = path
			.file_stem()
			.and_then(|stem| stem.to_str())
			.map(str::to_string);
		let durable_exists = match (&dir, &id) {
			(Some(dir), Some(id)) => crate::durable_session::session_exists(
				&crate::durable_session::database_path(dir),
				id,
			)
			.unwrap_or(false),
			_ => false,
		};
		if !durable_exists && !path.is_file() {
			// The client may send `<id>.jsonl` while the legacy log is stored as
			// `<timestamp>_<id>.jsonl`; resolve it so the caller gets the import
			// hint instead of a false "not found".
			let legacy = dir
				.as_deref()
				.zip(id.as_deref())
				.and_then(|(dir, id)| crate::session::legacy_session_file(dir, id));
			return Err(Error::new(match legacy {
				Some(legacy) => format!(
					"cannot switch to {}: it is a legacy JSONL session (read-only); import it into the SQLite store first",
					legacy.display()
				),
				None => format!("Session not found: {}", path.display()),
			}));
		}
		let mut options = self.store_options.clone();
		options.dir = dir.clone();
		options.id = id.clone();
		options.continue_latest = false;
		// Same canonical DB + session id: reuse live store (no second writer lease).
		// Compare against the live store path — store_options.dir may be None
		// (no --session-dir) or stale after new_session.
		if self.store.enabled()
			&& !self.store.legacy_read_only()
			&& id.as_deref() == Some(self.store.id())
			&& dir.as_ref().is_some_and(|target_dir| {
				self.store.file().and_then(|file| file.parent().map(Path::to_path_buf)).is_some_and(
					|live_dir| {
						let live = crate::durable_session::database_path(&live_dir);
						let want = crate::durable_session::database_path(target_dir);
						live == want
							|| std::fs::canonicalize(&live).ok() == std::fs::canonicalize(&want).ok()
					},
				)
			})
		{
			return Ok(());
		}
		let mut store = SessionStore::open(&options);
		for warning in store.take_warnings() {
			eprintln!("warning: {warning}");
		}
		if store.legacy_read_only() {
			return Err(Error::new(
				"cannot switch to a legacy JSONL session: read-only; import it into the SQLite store first",
			));
		}
		// Switching targets an existing log, so persistence was requested: a
		// store that failed to open must not silently run in memory where its
		// entries would be lost on exit.
		if !store.enabled() {
			let reason = store
				.occupied()
				.or_else(|| store.corrupt_reason())
				.unwrap_or("the session log cannot be persisted");
			return Err(Error::new(format!(
				"cannot switch to {}: {reason}",
				path.display()
			)));
		}
		// Read the recovered draft before touching `self`: a storage failure
		// leaves the current session untouched instead of half-switched.
		let interrupted_fragment = store
			.recovered_partial_text()
			.map_err(|error| Error::with_source("cannot read recovered stream draft", error))?;
		self.history = if store.has_branch_context() {
			store.branch_history().map_err(Error::new)?
		} else {
			store.history().to_vec()
		};
		self.messages = branch_wire_messages(&store);
		self.pending_wire = None;
		self.session_name = store
			.title_slot()
			.map(|slot| slot.title.clone())
			.or_else(|| store.header().and_then(|header| header.title.clone()));
		self.todo_phases = store.branch_todo_phases();
		self.history_messages = None;
		self.in_memory_messages = None;
		self.last_assistant_text = self
			.history
			.last()
			.map(|turn| turn.assistant.clone())
			.filter(|text| !text.is_empty());
		self.store = store;
		self.rebind_hooks();
		self.rebind_memory();
		self.restore_service_tiers();
		self.checkpoint_host = CheckpointHost::new();
		self.checkpoint_host.rehydrate(&self.store);
		self.reset_advisor_boundary();
		self.restore_service_tiers();
		// Session or branch changed: the fragment was re-read for the new scope
		// before any mutation (peek keeps it crash-safe).
		self.interrupted_fragment = interrupted_fragment;
		let target = self.session_scope_identity();
		self.runner
			.reopen_session(target.0.as_deref(), target.1.as_deref());
		let old_identified = old_scope.0.is_some() || old_scope.1.is_some();
		if old_identified && target != old_scope {
			if let Some(ticket) = self
				.runner
				.close_session(old_scope.0.as_deref(), old_scope.1.as_deref())
			{
				self.runner.release_session_scope(
					old_scope.0.as_deref(),
					old_scope.1.as_deref(),
					ticket,
				);
			}
		}
		Ok(())
	}

	/// `fork`: clone a persisted session into a new durable log and switch the
	/// live view to it.
	///
	/// Without `source` the live session is forked, so its queued writes are
	/// settled first. A provided path may point at a durable session (whose
	/// identity file need not exist) or at a legacy JSONL log, which the fork
	/// migrates into a durable one. `entry_id` forks only the branch path ending
	/// at that session-tree node; `name` titles the fork, otherwise the source
	/// title is inherited.
	pub fn fork(
		&mut self,
		source: Option<&Path>,
		entry_id: Option<&str>,
		name: Option<&str>,
	) -> Result<Value> {
		// A fork always materializes a durable log; with `--no-session` there is
		// nowhere to put it, so reject before touching the filesystem.
		if !self.store_options.enabled {
			return Err(Error::new(
				"cannot fork a session while session persistence is disabled",
			));
		}
		// Settle this session's queued writes before any read-only snapshot of
		// the same database opens; a fork of another path pays nothing for it.
		self.store.flush().map_err(Error::new)?;
		let source_path = match source {
			Some(path) => {
				let path = crate::dirs::absolute(&self.cwd, path);
				let stem = path.file_stem().and_then(|stem| stem.to_str());
				let durable = match (path.parent(), stem) {
					(Some(dir), Some(id)) => crate::durable_session::session_exists(
						&crate::durable_session::database_path(dir),
						id,
					)
					.unwrap_or(false),
					_ => false,
				};
				let path = if !durable && !path.is_file() {
					let legacy = path
						.parent()
						.zip(stem)
						.and_then(|(dir, id)| crate::session::legacy_session_file(dir, id));
					match legacy {
						Some(legacy) => legacy,
						None => {
							return Err(Error::new(format!(
								"Session not found: {}",
								path.display()
							)))
						},
					}
				} else {
					path
				};
				path
			},
			None => {
				self.store.file().map(Path::to_path_buf).ok_or_else(|| {
					Error::new("cannot fork this run: it has no persisted session log")
				})?
			},
		};
		// Keep the fork beside the live log when there is one, so the switched
		// session stays in the directory this run already writes to.
		let target_dir = self
			.store
			.file()
			.and_then(|file| file.parent().map(Path::to_path_buf))
			.or_else(|| self.store_options.dir.clone());
		let forked = session::fork_session_at(
			&source_path,
			entry_id,
			Some(&self.cwd),
			target_dir.as_deref(),
		)
		.map_err(Error::new)?;
		// Name the fork before switching: the entry is replay-authoritative (a
		// copied source `title_change` would otherwise win on reopen), and a
		// failure here leaves the live session completely untouched.
		if let Some(title) = name.map(clean_title).filter(|title| !title.is_empty()) {
			let mut options = self.store_options.clone();
			options.dir = forked.parent().map(Path::to_path_buf);
			options.id = forked.file_stem().and_then(|stem| stem.to_str()).map(str::to_string);
			options.continue_latest = false;
			options.parent_session = None;
			let mut store = session::SessionStore::open(&options);
			if !store.enabled() {
				return Err(Error::new(format!(
					"cannot name the forked session {}: the session log cannot be persisted",
					forked.display()
				)));
			}
			record_title_change(&mut store, &title, "user", None).map_err(Error::new)?;
		}
		self.switch_session(&forked)?;
		Ok(json!({
			"sessionPath": self.store_file_string(),
			"sessionId": self.session_id(),
			"name": self.session_name.clone(),
		}))
	}

	/// Rename the session: append the `title_change` entry to the durable
	/// authority so list views and resumes see the same name.
	pub fn set_session_name(&mut self, name: &str) -> Result<()> {
		let title = clean_title(name);
		if title.is_empty() {
			return Err(Error::new("Session name cannot be empty"));
		}
		let previous = self.session_name.clone();
		if self.store.enabled() {
			record_title_change(&mut self.store, &title, "user", previous.as_deref())
				.map_err(Error::new)?;
		}
		self.session_name = Some(title);
		Ok(())
	}

	/// Messages of the current branch, in wire form.
	#[must_use]
	pub fn wire_messages(&self) -> &[Value] {
		&self.messages
	}

	/// `get_branch_messages`: user messages with their entry ids.
	#[must_use]
	pub fn branch_messages(&self) -> Vec<Value> {
		let entries: Vec<&MessageEntry> = if self.store.has_branch_context() {
			self.store.branch_messages()
		} else {
			self.store.messages().iter().collect()
		};
		entries
			.iter()
			.filter(|entry| entry.message.role == "user")
			.map(|entry| {
				json!({
					"entryId": entry.id,
					"text": entry.message.content.text(),
				})
			})
			.collect()
	}

	/// Branch/entry tree across every branch of the active session.
	///
	/// Durable sessions expose the journal so abandoned branches stay visible;
	/// no-session runs degrade to the in-memory conversation (linear, synthetic
	/// ids). The active path is derived from the store leaf, never from journal
	/// order, so a resumed session highlights the same leaf the next turn uses.
	#[must_use]
	pub fn session_tree(&self) -> Value {
		if self.store.enabled() {
			session_tree_from_store(&self.store)
		} else {
			session_tree_from_memory(self.in_memory_messages.as_deref().unwrap_or_default())
		}
	}

	/// Read-only inspector snapshot: configured MCP servers (with credential
	/// status), loaded skills, assembled context files and visible memory rows.
	#[must_use]
	pub fn inspector(&self) -> Value {
		let agent_dir = self
			.skill_options
			.agent_dir
			.clone()
			.unwrap_or_else(crate::dirs::agent_dir);
		let report = crate::config::discover_mcp_servers_with_paths(
			&self.cwd,
			&agent_dir,
			self.config.mcp.enable_project_config(),
		);
		let mut servers = report.servers;
		for extra in &self.mcp_servers {
			if !servers.iter().any(|server| server.name == extra.name) {
				servers.push(extra.clone());
			}
		}
		let credentials = self
			.agent_db
			.is_file()
			.then(|| crate::auth::store::CredentialStore::open(&self.agent_db).ok())
			.flatten();
		let mcp_servers: Vec<Value> = servers
			.iter()
			.map(|server| {
				let settings = crate::auth::mcp_oauth::settings_from_config(&server.config, None);
				let url = crate::auth::mcp_oauth::server_url(&server.config);
				let authenticated = match (&settings, url, &credentials) {
					(Some(settings), Some(url), Some(store)) => {
						let id = settings.credential_id(url);
						store.get(&id).ok().flatten().is_some_and(|stored| {
							match &stored.credential {
								crate::auth::store::Credential::OAuth(oauth) => {
									!oauth.access.trim().is_empty()
										|| !oauth.refresh.trim().is_empty()
								},
								_ => false,
							}
						})
					},
					_ => false,
				};
				let oauth = settings.is_some();
				let status = if !oauth {
					"configured"
				} else if authenticated {
					"authenticated"
				} else {
					"auth_required"
				};
				let target = mcp_target(&server.config);
				json!({
					"name": server.name,
					"transport": mcp_transport(&server.config),
					"target": target.clone(),
					"url": target,
					"authType": mcp_auth_type(&server.config),
					"oauth": oauth,
					"oauthConfigured": oauth,
					"authenticated": authenticated,
					"oauthAuthenticated": authenticated,
					"status": status,
					// No key when idle: Android's fallback treats `connected:false`
					// as "not authenticated", which would undo `oauth:true`.
					"toolCount": 0,
					"error": Value::Null,
					"source": server.source_path.display().to_string(),
				})
			})
			.collect();
		let skills: Vec<Value> = self
			.skill_snapshot
			.entries()
			.iter()
			.map(|entry| {
				json!({
					"name": entry.skill.name,
					"description": entry.skill.description,
					"source": entry.source,
					"path": entry.skill.path.display().to_string(),
				})
			})
			.collect();
		let project_root = std::fs::canonicalize(&self.cwd).unwrap_or_else(|_| self.cwd.clone());
		let context_files: Vec<Value> = self
			.prompts
			.files
			.iter()
			.map(|file| {
				let path = std::fs::canonicalize(&file.path).unwrap_or_else(|_| file.path.clone());
				let scope = if path.starts_with(&project_root) { "project" } else { "user" };
				let bytes = file.content.len();
				json!({
					"path": file.path.display().to_string(),
					"source": file.path.file_name().and_then(std::ffi::OsStr::to_str).unwrap_or(""),
					"scope": scope,
					"kind": scope,
					"bytes": bytes,
					"tokens": bytes.div_ceil(4),
					"present": true,
				})
			})
			.collect();
		let session_id = self
			.memory_session
			.as_ref()
			.and_then(|slot| slot.read().ok().and_then(|slot| slot.clone()));
		let memory = crate::memory_store::list_visible_with_session(
			&agent_dir,
			&self.cwd,
			session_id.as_deref(),
		)
		.unwrap_or_default();
		let memory_entries: Vec<Value> = memory
			.iter()
			.map(|record| {
				let summary = preview_text(&record.body);
				json!({
					"id": record.id,
					"scope": crate::memory_protocol::scope_label(record),
					"kind": record.origin.as_str(),
					"summary": summary.clone(),
					"text": summary,
					"updatedAt": record.updated_at,
					"createdAt": record.created_at,
				})
			})
			.collect();
		json!({
			"mcpServers": mcp_servers,
			"skills": skills,
			"contextFiles": context_files,
			"memoryEntries": memory_entries,
		})
	}

	/// `branch` selection result. The store owns the leaf mutation: a durable
	/// metadata marker moves the active branch to `entry_id` without editing or
	/// deleting entries, so the selection survives a reload.
	pub fn branch(&mut self, entry_id: &str) -> std::result::Result<Value, Prerequisite> {
		if !self.store.has_entry(entry_id) {
			return Err(Prerequisite::new(
				"unknown_entry",
				format!("Unknown session entry: {entry_id}"),
			));
		}
		let text = self
			.store
			.messages()
			.iter()
			.find(|entry| entry.id == entry_id)
			.map(|entry| entry.message.content.text())
			.unwrap_or_default();
		// The cached request-context override belongs to the branch being left;
		// drop it before the durable move so a failed rebuild can never serve it
		// against the new branch (the next request rebuilds from the store).
		self.history_messages = None;
		self.pending_wire = None;
		self.store.branch_to(entry_id).map_err(|error| {
			Prerequisite::new("branch_unavailable", format!("cannot branch to {entry_id}: {error}"))
		})?;
		// Checkpoint state is branch-scoped: an open checkpoint or completed
		// rewind from the path just abandoned must not leak into the new branch.
		self.checkpoint_host = CheckpointHost::new();
		self.checkpoint_host.rehydrate(&self.store);
		self.reset_advisor_boundary();
		self.restore_service_tiers();
		// The branch changed under the same log: rebuild the context the next
		// request and the frame surface read from.
		self.history = if self.store.has_branch_context() {
			self.store.branch_history().map_err(|error| {
				Prerequisite::new("branch_unavailable", error)
			})?
		} else {
			self.store.history().to_vec()
		};
		self.history_messages = None;
		self.todo_phases = self.store.branch_todo_phases();
		self.last_assistant_text = self
			.history
			.last()
			.map(|turn| turn.assistant.clone())
			.filter(|text| !text.is_empty());
		self.messages = self
			.store
			.branch_messages()
			.into_iter()
			.filter_map(|entry| serde_json::to_value(&entry.message).ok())
			.collect();
		self.pending_wire = None;
		// Branch changed under the same log: the draft is branch-scoped, so
		// re-read it (peek keeps it crash-safe) instead of showing the old
		// branch's fragment. Storage failures fail the switch closed.
		self.interrupted_fragment = self.store.recovered_partial_text().map_err(|error| {
			Prerequisite::new("branch_unavailable", format!("cannot read recovered draft: {error}"))
		})?;
		Ok(json!({ "text": text, "cancelled": false }))
	}

	// ---------------------------------------------------------------- todos --

	/// TS `loadSession`/`branch`: the effective selection follows the active
	/// session/branch, so switching cannot leak the previous tiers.
	fn restore_service_tiers(&mut self) {
		self.service_tiers = if self.store.has_service_tier_entry() {
			self.store.service_tier_by_family()
		} else {
			// The legacy single `serviceTier` is the OpenAI-only override.
			crate::service_tier::overlay_openai(
				self.config.service_tier.as_deref(),
				&self.config.configured_service_tiers(),
			)
		};
	}

	pub fn set_todos(&mut self, phases: Vec<TodoPhase>) {
		self.todo_phases = phases;
	}

	// --------------------------------------------------------------- prompt --

	/// Latest assistant text for `get_last_assistant_text`.
	#[must_use]
	pub fn last_assistant_text(&self) -> Option<&str> {
		self.last_assistant_text.as_deref()
	}

	/// Append a turn accepted through `follow_up`.
	pub fn queue_follow_up(&mut self, input: TurnInput) -> usize {
		self.queued.push_back(QueuedTurn { input, kind: QueueKind::FollowUp });
		self.queued.len()
	}

	/// Append a turn accepted through `steer` while the run was live.
	pub fn queue_steering(&mut self, input: TurnInput) -> usize {
		self.queued.push_back(QueuedTurn { input, kind: QueueKind::Steering });
		self.queued.len()
	}

	/// Contents of both queues in arrival order, without removing anything.
	#[must_use]
	pub fn queue_snapshot(&self) -> (Vec<String>, Vec<String>) {
		let mut steering = Vec::new();
		let mut follow_up = Vec::new();
		for queued in &self.queued {
			match queued.kind {
				QueueKind::Steering => steering.push(queued.input.text.clone()),
				QueueKind::FollowUp => follow_up.push(queued.input.text.clone()),
			}
		}
		(steering, follow_up)
	}

	/// Remove one pending turn by queue-local index, returning its text.
	pub fn remove_queued(&mut self, kind: QueueKind, index: usize) -> Option<String> {
		let position = self
			.queued
			.iter()
			.enumerate()
			.filter(|(_, queued)| queued.kind == kind)
			.nth(index)
			.map(|(position, _)| position)?;
		self.queued.remove(position).map(|queued| queued.input.text)
	}

	/// Take the next queued messages according to a queue mode.
	pub fn take_queued(&mut self, mode: QueueMode) -> Vec<TurnInput> {
		match mode {
			QueueMode::All => self.queued.drain(..).map(|queued| queued.input).collect(),
			QueueMode::OneAtATime => {
				self.queued.pop_front().map(|queued| queued.input).into_iter().collect()
			},
		}
	}

	/// Convert request images to agent parts, rejecting malformed data and
	/// models that cannot take image input.
	fn image_parts(&self, images: &[RpcImage]) -> Result<Vec<ContentPart>> {
		let mut parts: Vec<ContentPart> = Vec::new();
		for image in images {
			match AgentContentPart::image(&image.data, &image.mime_type) {
				Ok(AgentContentPart::Image { data, mime_type, .. }) => {
					parts.push(ContentPart::image(&data, &mime_type));
				},
				Ok(_) => {
					return Err(Error::new("image content is required for prompt images"));
				},
				Err(err) => return Err(Error::new(format!("invalid image: {err}"))),
			}
		}
		if parts.is_empty() {
			return Ok(parts);
		}
		let Some(raw) = self.model.as_deref() else {
			return Err(Error::new("cannot send images without a selected model"));
		};
		let (base, _) = runtime::split_effort(raw);
		let provider = self
			.provider
			.clone()
			.or_else(|| self.catalog.provider_of(base).map(str::to_string))
			.unwrap_or_default();
		if self.catalog.supports_images(&provider, base) == Some(false) {
			return Err(Error::new(format!(
				"model '{provider}/{base}' does not support image input"
			)));
		}
		Ok(parts)
	}

	/// Validate steering images before they reach the live turn, so the host
	/// gets a protocol error instead of a silently dropped message.
	pub fn validate_steering_images(
		&self,
		images: &[RpcImage],
	) -> std::result::Result<(), Prerequisite> {
		self.image_parts(images).map(|_| ()).map_err(|err| {
			Prerequisite::new("invalid_steering_image", format!("cannot steer: {err}"))
		})
	}

	/// Refuse a prompt whose host tools cannot mount, before the user entry is
	/// journaled: a reserved or duplicated name fails the turn with the log
	/// untouched, instead of leaving an unanswered prompt behind.
	fn check_host_tool_names(&self) -> Result<()> {
		if !self.tools_enabled {
			return Ok(());
		}
		let reserved = runtime::reserved_tool_names();
		let mut seen = std::collections::HashSet::new();
		for tool in self.host_tools.adapters() {
			let name = tool.name().to_string();
			if reserved.iter().any(|known| known == &name) || !seen.insert(name.clone()) {
				return Err(Error::new(format!("Duplicate tool name: {name}")));
			}
		}
		Ok(())
	}

	/// Session usage at turn start: the goal accounting baseline and budget seed.
	fn goal_seed(&self) -> crate::goal::TokenCounters {
		let usage = self.store.session_usage();
		crate::goal::TokenCounters {
			input:       usage.input,
			output:      usage.output,
			cache_read:  usage.cache_read,
			cache_write: usage.cache_write,
		}
	}

	fn tool_selected(&self, name: &str) -> bool {
		self.tools_enabled
			&& self
				.config
				.tools
				.as_ref()
				.is_none_or(|allowed| allowed.iter().any(|tool| tool == name))
	}

	/// Headless registration rule: eager under `goal.enabled` unless the
	/// selection excludes it, and always while a goal exists (#9444).
	fn goal_tool_mounted(&self) -> bool {
		self.config.goal.enabled()
			&& self.tools_enabled
			&& (self.goal.has_goal() || self.tool_selected(crate::goal_tool::GOAL_TOOL_NAME))
	}

	fn agent_dir(&self) -> PathBuf {
		self.skill_options.agent_dir.clone().unwrap_or_else(crate::dirs::agent_dir)
	}

	/// TS `isToolAllowed` for the two auto-learn tools plus this port's
	/// top-level-only registry gate: `manage_skill` follows `autolearn.enabled`,
	/// `learn` additionally needs the local backend (no other backend is wired).
	pub(crate) fn autolearn_tool_presence(&self) -> (bool, bool) {
		if !self.tools_enabled || !self.config.autolearn.enabled() {
			return (false, false);
		}
		let manage = self.tool_selected(crate::autolearn::MANAGE_SKILL_TOOL_NAME);
		let learn = matches!(
			self.config.memory_backend(),
			crate::autolearn::MemoryBackend::Local
		) && self.tool_selected(crate::autolearn::LEARN_TOOL_NAME);
		(manage, learn)
	}

	fn autolearn_extra_tools(&self) -> Vec<crate::agent::ExtraTool> {
		let (manage, learn) = self.autolearn_tool_presence();
		let mut tools = Vec::new();
		if manage && let Some(tool) = crate::autolearn::ManageSkillTool::create_if(
			true,
			self.skill_options.clone(),
			self.skill_snapshot.clone(),
		) {
			let tool: Arc<dyn pi_agent::tool::Tool> = Arc::new(tool);
			tools.push(crate::agent::ExtraTool::from(tool));
		}
		if learn && let Some(tool) = crate::autolearn::LocalLearnTool::create_if_with_embeddings(
			true,
			crate::autolearn::MemoryBackend::Local,
			self.skill_options.clone(),
			self.skill_snapshot.clone(),
			self.config.embedding_provider(),
		) {
			let tool: Arc<dyn pi_agent::tool::Tool> = Arc::new(tool);
			tools.push(crate::agent::ExtraTool::from(tool));
		}
		tools
	}

	/// TS `appendPrompt` suffixes: configured append, memory guidance, then the
	/// auto-learn guidance for the tools actually mounted this session.
	fn runtime_append_prompt(&self) -> Option<String> {
		let memory = matches!(
			self.config.memory_backend(),
			crate::autolearn::MemoryBackend::Local
		)
		.then(|| {
			crate::local_memory::build_memory_instructions(
				&self.agent_dir(),
				&self.cwd,
				self.config.summary_injection_token_limit(),
			)
		})
		.flatten();
		let (manage, learn) = self.autolearn_tool_presence();
		let autolearn = crate::autolearn::build_auto_learn_instructions(manage, learn);
		let mut parts: Vec<String> = self.prompts.append.iter().cloned().collect();
		parts.extend(memory);
		parts.extend(autolearn);
		(!parts.is_empty()).then(|| parts.join("\n\n"))
	}

	/// `/skill:<name>` expansion for the RPC and ACP prompt entry points.
	pub(crate) fn expand_skill_command(&self, text: &str) -> Result<String> {
		if !self.skill_options.enable_skill_commands {
			return Ok(text.to_string());
		}
		Ok(crate::skills::expand_skill_invocation(&self.skill_snapshot, text)?
			.unwrap_or_else(|| text.to_string()))
	}

	/// Isolated auto-learn capture turn: the conversation context and model are
	/// reused, but nothing is journaled, no goal/plan context rides along, and
	/// only the capture tools are mounted (`config.tools = []` removes every
	/// builtin while the extra tools still mount).
	pub(crate) fn autolearn_capture_request(&self) -> Result<RunRequest> {
		let mut request =
			self.request(crate::autolearn::auto_learn_nudge().to_string(), Vec::new(), false)?;
		request.session_persisted = false;
		request.session_file = None;
		request.session_id = None;
		request.child_session_root = None;
		request.checkpoint_controller = None;
		request.turn_ack = None;
		request.cancellation_token = None;
		request.goal = None;
		request.goal_context = None;
		request.plan_context = None;
		// A capture run must never see another turn's recovered fragment:
		// it is unrelated context, not a completed response to continue.
		request.interrupted_context = None;
		// A background capture must not consume the next user turn's one-shot
		// interruption warning either.
		request.interruption_warning = None;
		request.plan_mode = crate::agent::PlanModeHooks::default();
		// No advisor card may reach the primary session's sink from a capture;
		// the runtime gate also refuses an advisor manager.
		request.advisor_card_sink = None;
		request.tool_ceiling = Some(crate::agent::ToolCeiling {
			exclude_mcp:             true,
			exclude_extension_tools: true,
		});
		request.todo_phases = Vec::new();
		request.continuation = false;
		request.acp_bridge = None;
		request.extra_mcp_servers = Vec::new();
		request.config.tools = Some(Vec::new());
		request.extra_tools = self.autolearn_extra_tools();
		Ok(request)
	}

	/// Hidden per-turn goal context (TS `goal-mode-context`).
	fn goal_mode_context(&self) -> Option<String> {
		let active = self.goal.build_active_prompt()?;
		let todo = crate::goal::build_goal_todo_context(
			&self.todo_phases,
			self.tool_selected("todo"),
		);
		Some(crate::goal::render_goal_mode_context(&active, todo.as_deref()))
	}

	/// Drain queued goal writes through this session's single writer and return
	/// the live `goal_updated` frames in order.
	///
	/// Successful `background-usage` appends move those keys into the
	/// turn-scoped durable seed; other in-flight keys stay until they append.
	pub fn goal_frames(&mut self) -> Vec<Value> {
		let mut retired = Vec::new();
		for intent in self.goal.take_pending() {
			let result = match intent {
				crate::goal::GoalPersist::ModeChange { mode, data } => {
					self.store.append_mode_change(mode, data)
				},
				crate::goal::GoalPersist::Completed(data) => {
					self.store.append_goal_completed(data)
				},
				crate::goal::GoalPersist::BackgroundUsage { id, result_key, usage } => {
					if self.store.enabled() {
						let mut data = json!({ "id": id, "usage": usage });
						let retire_key = result_key
							.as_deref()
							.filter(|key| !key.is_empty())
							.map(str::to_string)
							.or_else(|| (!id.is_empty()).then_some(id.clone()));
						if let Some(result_key) = result_key {
							data["resultKey"] = json!(result_key);
						}
						match self.store.append_custom(
							crate::goal::BACKGROUND_USAGE_CUSTOM_TYPE,
							Some(data),
						) {
							Ok(entry_id) => {
								if let Some(key) = retire_key {
									retired.push(key);
								}
								Ok(entry_id)
							},
							Err(err) => Err(err),
						}
					} else {
						Ok(String::new())
					}
				},
			};
			if let Err(err) = result {
				eprintln!("warning: {err}");
			}
		}
		if !retired.is_empty() {
			self.goal.retire_durable_background_keys(retired);
		}
		self
			.goal
			.take_events()
			.iter()
			.map(crate::goal::goal_updated_frame)
			.collect()
	}

	/// Complete-exit once the turn drained: clear the mode and write `none` plus
	/// the terminal metric exactly once.
	pub fn finish_goal_turn(&mut self) -> Vec<Value> {
		let mut frames = self.goal_frames();
		if let Some(goal) = self.goal.take_exiting() {
			if let Err(err) = self.store.append_mode_change(crate::goal::MODE_NONE, None) {
				eprintln!("warning: {err}");
			}
			if let Err(err) =
				self.store.append_goal_completed(crate::goal::encode_completed_data(&goal))
			{
				eprintln!("warning: {err}");
			}
			frames.extend(self.goal_frames());
		}
		frames
	}

	/// TS `#reconcileModeFromSession` over the active branch.
	pub fn reconcile_goal_mode(&mut self) -> Vec<Value> {
		match crate::goal::plan_restore(&self.store, self.config.goal.enabled()) {
			// No goal on the active branch: a previous session's live goal must
			// not leak into a new/switched/branched log (#9444).
			crate::goal::RestorePlan::Idle => {
				self.goal.set_restored_state(None);
				self.goal.clear_accounting();
			},
			crate::goal::RestorePlan::ClearGoalMode => {
				self.goal.set_restored_state(None);
				self.goal.clear_accounting();
				if let Err(err) = self.store.append_mode_change(crate::goal::MODE_NONE, None) {
					eprintln!("warning: {err}");
				}
			},
			crate::goal::RestorePlan::Restore { enabled, goal } => {
				self.goal.set_restored_state(Some(crate::goal::GoalModeState {
					enabled,
					mode: crate::goal::GoalMode::Active,
					goal,
				}));
				// Replayed without an explicit preserve: an active goal pauses.
				let _ = self.goal.on_thread_resumed(false);
			},
		}
		self.goal_frames()
	}

	/// Publish plan mode and the planning tool selection before the first
	/// prompt. The guard is rolled back if the tool-set or artifact root is
	/// unusable, so the session never advertises an unapprovable plan.
	fn arm_plan_yolo(&mut self) -> Result<()> {
		let Some(shared) = self.plan_yolo.as_ref().cloned() else {
			return Ok(());
		};
		let Some(arming) = shared.arm() else {
			return Ok(());
		};
		let previous_plan_mode = self.plan_mode.clone();
		let Some(artifacts) = self.plan_artifacts() else {
			shared.rollback_arm(arming);
			shared.abandon();
			self.plan_mode = previous_plan_mode.clone();
			return Err(Error::new(
				"plan-yolo requires a persisted session for plan artifacts",
			));
		};
		let tools = match crate::plan_yolo::plan_tools(
			self.tools_enabled,
			self.config.tools.as_deref(),
		) {
			Ok(tools) => tools,
			Err(error) => {
				shared.rollback_arm(arming);
				shared.abandon();
				self.plan_mode = previous_plan_mode;
				return Err(Error::new(error));
			},
		};
		self.config.tools = tools.selected().map(|selected| selected.to_vec());
		self.plan_yolo_tools = Some(tools);
		self.plan_mode = crate::plan_yolo::plan_hooks(&shared, Some(artifacts));
		Ok(())
	}

	fn plan_context(&self) -> Option<String> {
		let shared = self.plan_yolo.as_ref()?;
		// Only the armed plan-yolo turn owns the typed request context. After
		// the cutover the ACP driver injects the ordinary plan prefix itself;
		// returning it here too would duplicate the plan block.
		if !shared.is_armed() {
			return None;
		}
		let gate = shared.gate();
		let gate = gate.lock().unwrap_or_else(|poison| poison.into_inner());
		gate.prompt_prefix(
			self.tools_enabled && self.tool_selected("ask"),
			self.tools_enabled && self.tool_selected("scout"),
			self.tools_enabled && self.tool_selected("task"),
		)
	}

	/// Build the provider request for a prompt, recording the user entry.
	pub fn prepare_turn(
		&mut self,
		input: &TurnInput,
	) -> Result<(RunRequest, PreparedTurn)> {
		if self.is_streaming {
			return Err(Error::new("a turn is already streaming"));
		}
		self.plan_yolo_commit_error = None;
		if !input.continuation
			&& let Some(shared) = self.plan_yolo.as_ref()
		{
			// A new user decision supersedes an approval left behind by an
			// aborted turn; a fresh proposal is still required.
			shared.cancel_pending();
		}
		// A cut queued by the previous run must land before this prompt joins
		// the mirror, or the abandoned tail would sit before the new turn.
		self.flush_pending_wire();
		if self.store.is_v1() {
			return Err(Error::new(
				"cannot append to legacy v1 session log: read-only; use import_legacy_v1",
			));
		}
		self.arm_plan_yolo()?;

		if input.continuation {
			// Detached plan continuation: no user entry, no goal budget window and
			// no new persisted message. `input.text` is the reminder text; the
			// provider history gets it appended exactly once.
			let mut request = self.request(String::new(), Vec::new(), true)?;
			let reminder = input.text.as_str();
			if !reminder.trim().is_empty() {
				let mut messages = match request.history_messages.take() {
					Some(messages) => messages,
					None => crate::runtime::history_messages(&request.history)
						.map_err(|err| Error::new(err.to_string()))?,
				};
				// Identity is the exact persisted bytes (trailing newline and all);
				// trimming here would both miss the stored reminder and risk
				// collapsing distinct messages.
				let already = messages.iter().any(|message| {
					message.role == pi_agent::Role::Developer && message.content == reminder
				});
				if !already {
					messages.push(pi_agent::Message::developer(reminder.to_string()));
				}
				request.history_messages = Some(messages);
			}
			let token = CancellationToken::new();
			request.cancellation_token = Some(token.clone());
			let turn_ack = TurnAck::new();
			request.turn_ack = Some(Arc::clone(&turn_ack));
			let started = self.session_started;
			request.turn_started = started;
			let prepared = PreparedTurn {
				token,
				turn_ack,
				builder: TurnBuilder::new(String::new()),
				parent_id: self.store.leaf_id().map(str::to_string),
				in_memory_before: self.in_memory_messages.as_ref().map_or(0, Vec::len),
				started,
				model_fallback: self.model.clone(),
				provider_fallback: self.provider.clone(),
				tool_names: std::collections::HashMap::new(),
				tool_images: std::collections::HashMap::new(),
				wire_user_message: None,
				aborted: false,
			};
			self.is_streaming = true;
			return Ok((request, prepared));
		}
		let parts = self.image_parts(&input.images)?;
		self.check_host_tool_names()?;
		let started = SystemTime::now();
		let iso = output::iso8601(started);
		let started_ms = started
			.duration_since(SystemTime::UNIX_EPOCH)
			.unwrap_or_default()
			.as_millis() as u64;

		let (turn_parts, user_content) = if parts.is_empty() {
			(Vec::new(), MessageContent::Text(input.text.clone()))
		} else {
			let mut assembled = Vec::new();
			if !input.text.is_empty() {
				assembled.push(ContentPart::text(&input.text));
			}
			assembled.extend(parts.iter().cloned());
			(parts.clone(), MessageContent::Parts(assembled))
		};

		let user_id = format!("msg-{}", output::session_id());
		let parent_id = self.store.leaf_id().map(str::to_string);
		let message = SessionMessage::user(user_content, started_ms);
		let entry = MessageEntry::new(user_id.clone(), parent_id, &iso, message);

		let in_memory_before = self.in_memory_messages.as_ref().map_or(0, Vec::len);
		// TS `#createMagicKeywordNotices`: the user prompt opens the `+Nk` budget
		// window and the accounting baseline before the request is built.
		let seed = self.goal_seed();
		self.goal.begin_turn(Some(&input.text), seed);
		self.goal.seed_background_dedup(crate::session::durable_background_keys(&self.store));
		// Build the request BEFORE the user entry is appended: with a durable
		// `branch_summary` the context is rebuilt from the store, so an entry
		// written first would come back as history and the runner would append
		// the same prompt (text and images) a second time.
		let mut request = self.request(input.text.clone(), turn_parts, input.continuation)?;
		if self.store.enabled() && self.store.durable_boundary().is_none() {
			if let Err(err) = entry.validate() {
				eprintln!("warning: {err}");
			} else if let Err(err) = self.store.append_message(&entry) {
				eprintln!("warning: {err}");
			}
		}
		if let Ok(value) = serde_json::to_value(&entry.message) {
			self.messages.push(value);
		}
		if !self.store.enabled() {
			let user_message = runtime::user_message_from_parts(&input.text, &request.parts)
				.map_err(|err| Error::new(err.to_string()))?;
			self.in_memory_messages.get_or_insert_with(Vec::new).push(user_message);
		}
		// A fresh token isolates this turn; run-wide abort state belongs to the
		// RPC command loop that owns the queue.
		let token = CancellationToken::new();
		request.cancellation_token = Some(token.clone());
		let turn_ack = TurnAck::new();
		request.turn_ack = Some(Arc::clone(&turn_ack));

		let started = self.session_started;
		request.turn_started = started;
		let prepared = PreparedTurn {
			token,
			turn_ack,
			builder: if request.parts.is_empty() {
				TurnBuilder::new(input.text.clone())
			} else {
				TurnBuilder::new_with_parts(input.text.clone(), request.parts.clone())
			},
			parent_id: Some(user_id),
			in_memory_before,
			started,
			model_fallback: self.model.clone(),
			provider_fallback: self.provider.clone(),
			tool_names: std::collections::HashMap::new(),
			tool_images: std::collections::HashMap::new(),
			wire_user_message: self.messages.last().cloned(),
			aborted: false,
		};
		self.tokens_per_second = None;
		self.is_streaming = true;
		Ok((request, prepared))
	}

	pub(crate) fn request(
		&self,
		prompt: String,
		parts: Vec<ContentPart>,
		continuation: bool,
	) -> Result<RunRequest> {
		let history_messages = if !self.store.enabled() {
			Some(self.in_memory_messages.clone().unwrap_or_default())
		} else if let Some(messages) = &self.history_messages {
			Some(messages.clone())
		} else if self.store.is_v1() {
			None
		} else {
			// Always use the entry replay projection so terminal error/aborted
			// turns are excluded exactly as they are from the durable seed.
			if let Some(warning) = self.store.branch_chain_warning() {
				eprintln!("warning: {warning}");
			}
			match CheckpointHost::context_messages(&self.store) {
				Ok(messages) => Some(messages),
				Err(err) => {
					eprintln!("warning: cannot rebuild branch context: {err}");
					None
				},
			}
		};
		let checkpoint_controller = self
			.config
			.checkpoint
			.enabled()
			.then(|| Arc::clone(self.checkpoint_host.controller()));
		let session_persisted = self.store.enabled() && !self.store.is_v1();
		let todo_phases = if session_persisted {
			self.store.branch_todo_phases()
		} else {
			runtime::latest_todo_phases_from_turns(&self.history)
		};
		let mut extra_tools: Vec<crate::agent::ExtraTool> = Vec::new();
		if self.goal_tool_mounted() {
			let tool: Arc<dyn pi_agent::tool::Tool> = Arc::new(
				crate::goal_tool::GoalTool::new(Arc::clone(&self.goal))
					.with_plan_mode(self.plan_mode_probe.clone()),
			);
			extra_tools.push(crate::agent::ExtraTool::from(tool));
		}
		extra_tools.extend(self.autolearn_extra_tools());
		// The live host tool set, mounted by the runner after every
		// builtin/ask/checkpoint/eval tool; empty when the host registered none.
		for tool in self.host_tools.adapters() {
			extra_tools.push(crate::agent::ExtraTool::from(tool));
		}
		let goal_context = self.goal_mode_context();
		// Advisor cards cross the transport as one sink call per card; the turn
		// loop drains them, persists one `custom_message`, then emits frames.
		let advisor_cards = Arc::new(std::sync::Mutex::new(self.advisor_cards_tx.clone()));
		let advisor_wake = self.advisor_wake.clone();
		let advisor_card_sink: crate::advisor_runtime::CardSink =
			Arc::new(move |content: &str, details: &serde_json::Value| {
				if let Ok(tx) = advisor_cards.lock() {
					let _ = tx.send((content.to_string(), details.clone()));
				}
				if let Some(wake) = &advisor_wake {
					let _ = wake.send(());
				}
			});
		Ok(RunRequest {
			prompt,
			parts,
			cwd: self.cwd.clone(),
			output_mode: OutputMode::Json,
			model: self.model_selector(),
			provider: self.provider.clone(),
			api_key: self.api_key.clone(),
			provider_session_id: self.provider_session_id.clone(),
			prompt_cache_key: self.prompt_cache_key.clone(),
			system_prompt: self.prompts.system.clone(),
			append_system_prompt: self.runtime_append_prompt(),
			context_files: self.prompts.files.clone(),
			skills: self.skill_snapshot.prompt_skills(),
			history: self.history.clone(),
			history_messages,
			checkpoint_controller,
			turn_ack: None,
			durable: self.store.durable_boundary(),
			todo_phases,
			session_persisted,
			session_file: session_persisted
				.then(|| self.store.file().map(Path::to_path_buf))
				.flatten(),
			session_id: session_persisted.then(|| self.store.id().to_string()),
			config: self.config.clone(),
			catalog: Arc::clone(&self.catalog),
			approvals: self.approvals.clone(),
			max_time: self.max_time,
			turn_started: self.session_started,
			max_turns: self.max_turns,
			steering_mode: match self.steering_mode {
				QueueMode::All => pi_agent::SteeringMode::All,
				QueueMode::OneAtATime => pi_agent::SteeringMode::OneAtATime,
			},
			tools_enabled: self.tools_enabled,
			cancellation_token: None,
			// Goal tool first, then the live host tool set; both mount after every
			// builtin/ask/checkpoint/eval tool and a duplicate name is a hard error.
			extra_tools,
			acp_bridge: self.acp_bridge.clone(),
			extra_mcp_servers: self.mcp_servers.clone(),
			internal_urls: Some(Arc::clone(&self.internal_urls)),
			url_scope: Some(self.url_scope()),
			subagent_observer: Some(crate::agent::ObserverHandle(Arc::clone(&self.observer))),
			credential_resolver: Some(crate::agent::ResolverHandle(Arc::clone(&self.resolver))),
			child_session_root: self.child_session_root(),
			goal: Some(Arc::clone(&self.goal)),
			goal_context,
			plan_mode: self.plan_mode.clone(),
			tool_ceiling: None,
			skill_autoload: crate::agent::AutoloadHandle(Some(Arc::new(
				crate::skills::SnapshotAutoloadResolver::new(self.skill_snapshot.clone()),
			))),
			continuation,
			plan_context: self.plan_context(),
			// The recovered draft is display-only (host frames): partial
			// interrupted assistant text is NOT fed back into model context.
			interrupted_context: None,
			interruption_warning: None,
			advisor_card_sink: Some(crate::agent::AdvisorCardHandle(advisor_card_sink)),
			service_tier_by_family: self.service_tiers.clone(),
			security_host: None,
			security_worker: false,
			parent_workspace_lease: None,
		})
	}

	/// Persist one host-injected developer message (TS plan reminder) exactly
	/// once, before its continuation is scheduled.
	pub fn append_developer_message(&mut self, text: &str) -> Result<(), Error> {
		let started = SystemTime::now();
		let iso = output::iso8601(started);
		let started_ms =
			started.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
		let mut message = SessionMessage::user(MessageContent::Text(text.to_string()), started_ms);
		message.role = "developer".to_string();
		let id = format!("msg-{}", output::session_id());
		let parent_id = self.store.leaf_id().map(str::to_string);
		let entry = MessageEntry::new(id, parent_id, &iso, message);
		if self.store.enabled() {
			entry.validate().map_err(Error::new)?;
			self
				.store
				.append_message(&entry)
				.map_err(|err| Error::new(err.to_string()))?;
		}
		if let Ok(value) = serde_json::to_value(&entry.message) {
			self.messages.push(value);
		}
		if !self.store.enabled() {
			self
				.in_memory_messages
				.get_or_insert_with(Vec::new)
				.push(pi_agent::Message::developer(text));
		}
		Ok(())
	}

	/// Record one completed `!cmd` run into the conversation.
	///
	/// The entry keeps role `bashExecution` (upstream's stored shape) with the
	/// command, output and status in both the model-facing text and structured
	/// fields; `runtime::history_messages_from_entries` restores it as a user
	/// message. `!!cmd`/legacy runs never reach this method, so exclusion is
	/// decided before any write.
	pub fn record_bash_execution(
		&mut self,
		command: &str,
		output: &str,
		exit_code: Option<i32>,
		cancelled: bool,
		truncated: bool,
	) -> Result<()> {
		let started = SystemTime::now();
		let started_ms = started
			.duration_since(SystemTime::UNIX_EPOCH)
			.unwrap_or_default()
			.as_millis() as u64;
		let text = bash_execution_text(command, output, exit_code, cancelled, truncated);
		let mut message = SessionMessage::user(MessageContent::Text(text.clone()), started_ms);
		message.role = "bashExecution".to_string();
		message.attribution = Some("user".to_string());
		message.extra.insert("command".to_string(), json!(command));
		message.extra.insert("output".to_string(), json!(output));
		if let Some(code) = exit_code {
			message.extra.insert("exitCode".to_string(), json!(code));
		}
		message
			.extra
			.insert("cancelled".to_string(), json!(cancelled));
		message
			.extra
			.insert("truncated".to_string(), json!(truncated));
		message
			.extra
			.insert("excludeFromContext".to_string(), json!(false));
		let entry = MessageEntry::new(
			format!("msg-{}", output::session_id()),
			self.store.leaf_id().map(str::to_string),
			output::iso8601(started),
			message,
		);
		if self.store.enabled() {
			entry.validate().map_err(Error::new)?;
			// A non-branch-preserving compaction projection selects `kept` rows,
			// so a row appended after the snapshot is invisible to context replay
			// until the projection is reconciled. Without this reload the next
			// seed (which does backfill the row) diverges from the host context.
			let reconcile_projection = self
				.store
				.projection()
				.is_some_and(|projection| !projection.preserve_branch);
			self
				.store
				.append_message(&entry)
				.map_err(|error| Error::new(error.to_string()))?;
			// The row bypassed `persist_messages`; force a branch re-seed so the
			// next turn never duplicates it or reports a divergence.
			self.store.invalidate_durable_tracking();
			if reconcile_projection {
				self.store.reload_from_durable().map_err(Error::new)?;
			}
			// The next request must rebuild from the branch that now carries the
			// run, not a pre-run provider-ready override.
			self.history_messages = None;
		}
		if let Ok(value) = serde_json::to_value(&entry.message) {
			self.messages.push(value);
		}
		if !self.store.enabled() {
			self
				.in_memory_messages
				.get_or_insert_with(Vec::new)
				.push(pi_agent::Message::user(text));
		}
		Ok(())
	}

	/// Immutable URL scope for this session's turns: the session file plus its
	/// session-scoped artifacts directory as the `local://` root.
	fn url_scope(&self) -> Arc<UrlScope> {
		let session_file = self
			.store
			.file()
			.filter(|_| self.store.enabled())
			.map(Path::to_path_buf);
		let local_root = session_file
			.as_deref()
			.and_then(session::artifacts_directory_for);
		Arc::new(UrlScope {
			session_file,
			local_roots: local_root
				.map(|dir| std::collections::BTreeMap::from([("local".to_string(), dir)]))
				.unwrap_or_default(),
		})
	}

	/// Session `local://` root (the artifacts directory), when the log is
	/// persisted. Read by hosts that need the artifact path before a turn takes
	/// the session lock.
	#[must_use]
	pub fn local_root(&self) -> Option<PathBuf> {
		self.url_scope().local_roots.get("local").cloned()
	}

	/// Directory child transcripts live in. Only a persisted session has a
	/// stable one; in-memory sessions keep `get_subagent_messages` unavailable
	/// instead of inventing a temp path.
	fn child_session_root(&self) -> Option<PathBuf> {
		self
			.store
			.file()
			.filter(|_| self.store.enabled())
			.and_then(session::artifacts_directory_for)
			.map(|dir| dir.join("subagents"))
	}

	/// Apply a rewind cut queued at turn end, once that turn's `turn_end` frame
	/// has gone out.
	fn flush_pending_wire(&mut self) {
		if let Some(messages) = self.pending_wire.take() {
			self.messages = messages;
		}
	}

/// Persist and account for one finished turn. Fails closed: a storage read
/// failure surfaces as `Err` instead of silently desyncing the recovered
/// fragment banner from the store.
pub fn finish_turn(&mut self, prepared: &mut PreparedTurn, outcome: &TurnOutcome) -> Result<()> {
		self.is_streaming = false;
		if outcome.error.is_some()
			|| outcome.aborted
			|| self.plan_yolo_commit_error.is_some()
		{
			if let Some(shared) = self.plan_yolo.as_ref() {
				shared.cancel_pending();
			}
		}
		let mut record = std::mem::take(&mut prepared.builder).finish();
		if outcome.error.is_some() {
			let canon = session::canonical_stop_reason(&record.stop_reason);
			if record.stop_reason.is_empty() || canon == "toolUse" {
				record.stop_reason = "aborted".to_string();
			}
			self.checkpoint_host.abandon_in_memory_rewind();
			if !self.store.enabled() {
				// The pending report was rolled back with the turn; a queued cut
				// mirror must not outlive it.
				self.pending_wire = None;
			}
			if let Some(messages) = self.in_memory_messages.as_mut() {
				messages.truncate(prepared.in_memory_before);
			}
		}
		if !record.assistant.is_empty() {
			self.last_assistant_text = Some(record.assistant.clone());
		}
		if outcome.error.is_some() {
			self.tokens_per_second = None;
		}
		let _ = prepared.started.elapsed();
		// A deferred rewind cut landed after its own `turn_end` frame; the
		// mirror must follow the retained branch before `agent_end`.
		self.flush_pending_wire();
		let rewound = self.checkpoint_host.finish_in_memory_rewind();
		if self.store.enabled() {
			// The live path already journaled the prompt (prepare_turn) and every
			// assistant/tool tail entry (persist_turn_end, record_user_steer), so
			// appending the turn record here would write the whole turn twice.
			// Rebuild the view from the log instead.
			self.history_messages = None;
			// Completed persist cleared the store draft; an aborted stream may
			// have left a fresh one. Storage failures propagate: hiding them
			// would desync the banner from the store.
			self.interrupted_fragment = self
				.store
				.recovered_partial_text()
				.map_err(|error| Error::with_source("cannot read recovered stream draft", error))?;
			self.refresh_history_from_store();
		} else if rewound {
			// Same as headless: the rewind turn is abandoned, so its record must
			// not become the session's last turn (todo fallback). The flushed
			// wire mirror already follows the cut, so its last answer is the
			// post-rewind one — or the retained checkpoint answer when the run
			// ended on the rewound turn itself. `history` never received this
			// run's record, so it cannot answer that.
			if let Some(text) = wire_last_assistant_text(&self.messages) {
				self.last_assistant_text = Some(text);
			}
		} else {
			self.history.push(record);
		}
		Ok(())
	}

	/// Persist a steering message the loop accepted, at its real position, and
	/// mirror it on the wire.
	///
	/// Called from the event pump after acceptance, never at queue time: a
	/// message that was queued but not injected must not appear in the log.
	fn record_user_steer(&mut self, prepared: &mut PreparedTurn, parts: &[AgentContentPart]) {
		let mut text = Vec::new();
		let mut images: Vec<ContentPart> = Vec::new();
		for part in parts {
			match part {
				AgentContentPart::Text { text: value } => text.push(value.clone()),
				AgentContentPart::Image { data, mime_type, .. } => {
					images.push(ContentPart::image(data, mime_type));
				},
				// A user message never carries provider reasoning or tool calls.
				AgentContentPart::Thinking { .. }
				| AgentContentPart::RedactedThinking { .. }
				| AgentContentPart::ToolCall { .. } => {},
			}
		}
		let joined = text.join("\n");
		let content = if images.is_empty() {
			MessageContent::Text(joined.clone())
		} else {
			let mut assembled = Vec::new();
			if !joined.is_empty() {
				assembled.push(ContentPart::text(&joined));
			}
			assembled.extend(images.iter().cloned());
			MessageContent::Parts(assembled)
		};
		let now = SystemTime::now();
		let timestamp_ms = now
			.duration_since(SystemTime::UNIX_EPOCH)
			.unwrap_or_default()
			.as_millis() as u64;
		// Parent is the current physical leaf, so the injected user lands at the
		// position the loop accepted it instead of being replayed at the tail of
		// the turn record.
		let entry = MessageEntry::new(
			format!("msg-{}", output::session_id()),
			self.store.leaf_id().map(str::to_string),
			output::iso8601(now),
			SessionMessage::user(content, timestamp_ms),
		);
		let message = runtime::user_message_from_parts(&joined, &images).ok();
		if self.store.enabled() && self.store.durable_boundary().is_none() {
			if let Err(err) = entry.validate() {
				eprintln!("warning: {err}");
			} else if let Err(err) = self.store.append_message(&entry) {
				eprintln!("warning: {err}");
			} else {
				// The accepted entry becomes the parent for everything this turn
				// appends next (assistant text, tool results), so the active branch
				// includes the steering message instead of orphaning it.
				prepared.parent_id = Some(entry.id.clone());
				// The next request rebuilds its context from the store, so follow
				// it now: otherwise the injected message would be missing from
				// the very next prompt even though the log holds it.
				if let (Some(messages), Some(message)) =
					(self.history_messages.as_mut(), message.as_ref())
				{
					messages.push(message.clone());
				}
				self.refresh_history_from_store();
			}
		} else if let Some(message) = message {
			self.in_memory_messages.get_or_insert_with(Vec::new).push(message);
		}
		if let Ok(value) = serde_json::to_value(&entry.message) {
			self.messages.push(value);
		}
	}

	/// Re-derive the turn view from the log after an entry landed outside a
	/// turn record (steering); the active branch decides which entries count.
	fn refresh_history_from_store(&mut self) {
		if self.store.durable_boundary().is_some()
			&& let Err(err) = self.store.reload_from_durable()
		{
			eprintln!("warning: cannot reload durable session: {err}");
		}
		let rebuilt = if self.store.has_branch_context() {
			self.store.branch_history()
		} else {
			Ok(self.store.history().to_vec())
		};
		match rebuilt {
			Ok(history) => self.history = history,
			Err(err) => eprintln!("warning: cannot rebuild session history: {err}"),
		}
		// Auto-title writes the slot after the first prompt; the cached name
		// from `open` would otherwise leave turn-end `session_info_update` stale.
		self.session_name = self
			.store
			.title_slot()
			.map(|slot| slot.title.clone())
			.or_else(|| self.store.header().and_then(|header| header.title.clone()));
	}

	/// Apply one streamed turn event to session state. Returns `true` when the
	/// caller should keep streaming.
	pub fn observe_event(&mut self, prepared: &mut PreparedTurn, event: &AgentEvent) {
		match event {
			AgentEvent::ToolStart { id, tool, .. } => {
				prepared.tool_names.insert(id.clone(), tool.clone());
			},
			AgentEvent::ToolEnd { id, images, .. } => {
				if !images.is_empty() {
					let converted: Vec<ContentPart> = images
						.iter()
						.filter_map(|part| match part {
							AgentContentPart::Image { data, mime_type, .. } => {
								Some(ContentPart::image(data, mime_type))
							},
							AgentContentPart::Text { .. }
							| AgentContentPart::Thinking { .. }
							| AgentContentPart::RedactedThinking { .. }
							| AgentContentPart::ToolCall { .. } => None,
						})
						.collect();
					prepared.tool_images.insert(id.clone(), converted);
				}
			},
			AgentEvent::UserSteer { parts } => self.record_user_steer(prepared, parts),
			AgentEvent::TurnEnd { message, tool_results, stop_reason, api, provider, model } => {
				self.persist_turn_end(
					prepared,
					message,
					tool_results,
					stop_reason,
					api.as_deref(),
					provider.as_deref(),
					model.as_deref(),
				);
			},
			AgentEvent::AgentEnd { .. } => {
				// The no-session mirror is maintained per turn in
				// `persist_turn_end` (headless parity). `AgentEnd.messages` is
				// only this run's delta and still holds turns the loop rewound
				// away, so replacing the mirror from it would resurrect the
				// abandoned context for the next prompt.
				self.flush_pending_wire();
			},
			_ => {},
		}
	}

	#[allow(clippy::too_many_arguments)]
	fn persist_turn_end(
		&mut self,
		prepared: &mut PreparedTurn,
		message: &Message,
		tool_results: &[pi_agent::ToolResult],
		stop_reason: &str,
		api: Option<&str>,
		provider: Option<&str>,
		model: Option<&str>,
	) {
		let now = SystemTime::now();
		let iso = output::iso8601(now);
		let now_ms = now
			.duration_since(SystemTime::UNIX_EPOCH)
			.unwrap_or_default()
			.as_millis() as u64;

		let mut parts = Vec::new();
		// Streamed block order, not a regrouped one: the persisted content array
		// is what the host saw in `contentIndex` order, tool calls included.
		let mut has_tool_part = false;
		for part in &message.parts {
			// Assistant content never persisted images before; keep that shape.
			if matches!(part, pi_agent::ContentPart::Image { .. }) {
				continue;
			}
			if let Some(part) = ContentPart::from_agent_part(part) {
				has_tool_part |= part.kind == "toolCall";
				parts.push(part);
			}
		}
		if parts.is_empty() && !message.content.is_empty() {
			parts.push(ContentPart::text(message.content.clone()));
		}
		// Only legacy/completion messages lack ToolCall parts; append their
		// execution projection at the end, never alongside ordered blocks.
		if !has_tool_part {
			for call in &message.tool_calls {
				parts.push(ContentPart::tool_call(
					call.id.clone(),
					call.name.clone(),
					call.arguments.clone(),
				));
			}
		}
		let content = if parts.is_empty() {
			MessageContent::Text(String::new())
		} else {
			MessageContent::Parts(parts)
		};

		// The assembled message knows the route that actually served it; the
		// event/config values are only a fallback for adapters that omit it.
		let asst_api = message.api.clone().or_else(|| {
			api.map(str::to_string).or_else(|| {
				provider
					.or(prepared.provider_fallback.as_deref())
					.and_then(|p| self.config.providers.get(p).and_then(|c| c.api.clone()))
			})
		})
		.unwrap_or_default();
		let asst_provider = message
			.provider
			.clone()
			.or_else(|| provider.map(str::to_string))
			.or_else(|| prepared.provider_fallback.clone())
			.unwrap_or_default();
		let asst_model = message
			.model
			.clone()
			.or_else(|| model.map(str::to_string))
			.or_else(|| prepared.model_fallback.clone())
			.unwrap_or_default();

		// The message's own terminal reason is authoritative; the event string
		// only covers adapters that do not report one.
		let canon_stop = message
			.stop_reason
			.map(pi_agent::StopReason::as_str)
			.unwrap_or_else(|| session::canonical_stop_reason(stop_reason));
		// One persisted usage per assistant message: `TurnEnd` repeats the same
		// message snapshot as `MessageEnd`, so the usage is read here only and
		// never added on the event stream.
		let mut asst_msg = SessionMessage::assistant(
			content,
			asst_api,
			asst_provider,
			asst_model,
			session::reported_usage(message),
			canon_stop,
			now_ms,
		);
		asst_msg.error_message = message.error_message.clone().or_else(|| {
			(canon_stop == "aborted").then(|| "Interrupted by user".to_string())
		});
		asst_msg.attribution = message.attribution.map(|value| value.as_str().to_string());
		asst_msg.disabled_features = message.disabled_features.clone();
		let mut priority_notice: Option<String> = None;
		let mut priority_downgraded = false;
		if message
			.disabled_features
			.as_deref()
			.is_some_and(|features| features.iter().any(|feature| feature == "priority"))
			&& self.service_tiers.get("anthropic").map(String::as_str) == Some("priority")
		{
			// TS `agent-session.ts:2880-2889`: the server rejected priority, so
			// the family selection drops, the journal records the new state and
			// the user is told once.
			self.service_tiers.remove("anthropic");
			priority_downgraded = true;
			priority_notice = Some(
				"Priority/fast mode rejected for this model; retried without it. Fast mode is now off."
					.to_string(),
			);
		}
		let asst_id = format!("msg-{}", output::session_id());
		let asst_entry = MessageEntry::new(
			asst_id.clone(),
			prepared.parent_id.take(),
			&iso,
			asst_msg,
		);
		let mut entries = vec![asst_entry];
		let mut previous = asst_id;

		for result in tool_results {
			let id = format!("msg-{}", output::session_id());
			let name = prepared
				.tool_names
				.get(&result.tool_call_id)
				.cloned()
				.unwrap_or_default();
			let images = prepared
				.tool_images
				.get(&result.tool_call_id)
				.cloned()
				.unwrap_or_default();
			let tool_content = if images.is_empty() {
				MessageContent::Text(result.content.clone())
			} else {
				// Same parts the provider request carries (validated once in
				// pi-agent from `details.images`), so the journal replays them.
				let mut assembled = Vec::new();
				if !result.content.is_empty() {
					assembled.push(ContentPart::text(&result.content));
				}
				assembled.extend(images);
				MessageContent::Parts(assembled)
			};
			let mut tool_msg = SessionMessage::tool_result(
				result.tool_call_id.clone(),
				name,
				tool_content,
				result.is_error,
				now_ms,
			);
			if let Some(details) = &result.details {
				tool_msg.extra.insert("details".to_string(), details.clone());
			}
			entries.push(MessageEntry::new(id.clone(), Some(previous.clone()), &iso, tool_msg));
			previous = id;
		}

		let mut valid = Vec::new();
		for entry in entries {
			match entry.validate() {
				Ok(()) => valid.push(entry),
				Err(err) => eprintln!("warning: {err}"),
			}
		}
		let pending = prepared.turn_ack.take();
		let turn_start = pending.as_ref().map_or(0, |(request, _)| request.turn_start);
		// The loop blocks on this reply: a rewrite decided after persistence must
		// travel in it, never be dropped in favour of a default ack.
		let mut decision = pi_agent::TurnAckDecision::default();
		let mut rewound = false;
		let mut rewind_cut: Option<pi_agent::InMemoryRewind> = None;
		if self.store.enabled() {
			let durable_live = self.store.durable_boundary().is_some();
			let captured = if durable_live {
				// The loop boundary already wrote the assistant turn before the
				// tool effects and each tool result with its outcome. Reload the
				// durable view instead of appending a second journal row.
				if let Err(err) = self.store.reload_from_durable() {
					eprintln!("warning: cannot reload durable session: {err}");
				}
				if priority_downgraded
					&& let Err(err) =
						self.store.append_service_tier_change(&self.service_tiers)
				{
					eprintln!("warning: cannot record service tier change: {err}");
				}
				let persisted = crate::session::select_current_turn_persisted_tools(
					self.store.messages(),
					tool_results,
				);
				let captured =
					self.checkpoint_host.note_persisted_tool_results(&self.store, &persisted);
				if let Err(err) = self.checkpoint_host.persist_active_reminder(&mut self.store) {
					eprintln!("warning: {err}");
				}
				captured
			} else if valid.is_empty() {
				false
			} else {
				if let Err(err) = self.store.append_messages(&valid) {
					eprintln!("warning: {err}");
				}
				// The downgrade entry must be the branch leaf: append it after
				// the persisted turn, never as a sibling of the assistant.
				if priority_downgraded
					&& let Err(err) =
						self.store.append_service_tier_change(&self.service_tiers)
				{
					eprintln!("warning: cannot record service tier change: {err}");
				}
				let captured =
					self.checkpoint_host.note_persisted_tool_results(&self.store, &valid);
				if let Err(err) = self.checkpoint_host.persist_active_reminder(&mut self.store) {
					eprintln!("warning: {err}");
				}
				captured
			};
			if captured {
				decision.warning = self.checkpoint_host.active_notice().map(str::to_string);
			}
			// Same turn-end cut as the headless loop: the persisted branch moves,
			// abandoned entries stay on disk, and the next provider request gets
			// the rebuilt conversation instead of the exploratory tail.
			match self.checkpoint_host.apply_pending_rewind(&mut self.store) {
				Ok(Some(applied)) => {
					// The checkpoint is no longer active; its notice would
					// contradict the retained report.
					decision.warning = None;
					match CheckpointHost::context_messages(&self.store) {
						Ok(messages) => {
							decision.rewrite = Some(pi_agent::TurnRewrite::Replace(messages));
						},
						Err(err) => {
							eprintln!("warning: {err}; falling back to branch history");
							if let Ok(messages) = runtime::history_messages(&applied.history) {
								decision.rewrite =
									Some(pi_agent::TurnRewrite::Replace(messages));
							}
						},
					}
					self.history = applied.history;
					self.history_messages = None;
					self.todo_phases = self.store.branch_todo_phases();
					self.last_assistant_text = self
						.history
						.last()
						.map(|turn| turn.assistant.clone())
						.filter(|text| !text.is_empty());
					rewound = true;
					// The conversation was rewritten: re-prime advisor state so
					// the abandoned tail is not reviewed and a quota latch from the
					// abandoned branch cannot leak into the new one.
					self.reset_advisor_boundary();
				},
				Ok(None) => {},
				Err(err) => eprintln!("warning: cannot apply rewind: {err}"),
			}
		} else {
			let captured = self
				.checkpoint_host
				.note_unpersisted_tool_results(tool_results, &prepared.tool_names, turn_start);
			// Headless parity: the mirror receives this turn's assistant and
			// tool results before the cut decision, so the cut anchors on the
			// checkpoint result and the next run's request keeps it. Replacing
			// the mirror from `AgentEnd` instead would re-introduce the
			// abandoned turns the loop just cut.
			if let Some(messages) = self.in_memory_messages.as_mut() {
				messages.push(message.clone());
				for result in tool_results {
					let name = prepared
						.tool_names
						.get(&result.tool_call_id)
						.map(String::as_str)
						.unwrap_or("tool");
					messages.push(Message::tool_with_status(
						&result.tool_call_id,
						name,
						&result.content,
						result.is_error,
					));
				}
			}
			if let Some(rewind) = self.checkpoint_host.apply_pending_rewind_in_memory() {
				// Headless parity: the mirror is the uncompacted branch and now
				// includes this turn's checkpoint result, so cut it and replay it
				// wholesale. `Replace` ignores the live anchor, which mid-run
				// compaction may already have pruned.
				decision.rewrite = match self.in_memory_messages.as_mut() {
					Some(messages) => {
						crate::session_checkpoint::apply_in_memory_rewind(messages, &rewind);
						Some(pi_agent::TurnRewrite::Replace(messages.clone()))
					},
					None => Some(pi_agent::TurnRewrite::InMemory(rewind.clone())),
				};
				rewind_cut = Some(rewind);
			} else if captured {
				decision.warning = self.checkpoint_host.active_notice().map(str::to_string);
			}
		}
		// Pre-yield guard parity: an open checkpoint whose turn produced no tool
		// calls must continue with the rewind warning instead of ending.
		if self.checkpoint_host.needs_rewind_before_yield() && message.tool_calls.is_empty() {
			if let Some(warning) = self.checkpoint_host.yield_warning() {
				decision.continue_turn = true;
				decision.warning = Some(warning.to_string());
			}
		}
		if !self.store.enabled()
			&& let Some(warning) = decision.warning.as_deref().filter(|w| !w.is_empty())
			&& let Some(messages) = self.in_memory_messages.as_mut()
		{
			messages.push(Message::system(warning));
		}

		if let Some(notice) = priority_notice.take() {
			// Live host notice on the protocol transport; never model guidance.
			self.host_tools.send_notice("warning", &notice);
		}
		// Prewalk: advance the one-way switch at this settled boundary. A
		// terminal provider turn never starts another request, so it neither
		// swaps the provider nor injects guidance.
		let terminal = matches!(
			message.stop_reason,
			Some(pi_agent::StopReason::Error | pi_agent::StopReason::Aborted)
		);
		if terminal
			&& let Some(shared) = self.plan_yolo.as_ref()
		{
			shared.cancel_pending();
		}
		if !terminal
			&& let Some(arm) = self.prewalk.target().cloned()
		{
			let noop = crate::prewalk::would_be_noop(
				&self.catalog,
				&arm.target,
				arm.thinking,
				self.provider.as_deref(),
				self.model.as_deref(),
				self.thinking,
			);
			let action_tool = tool_results.iter().find_map(|result| {
				let name = prepared
					.tool_names
					.get(&result.tool_call_id)
					.map(String::as_str)?;
				crate::prewalk::is_implementation_action(name, result.details.as_ref())
					.then_some(name)
			});
			let todo_succeeded = tool_results.iter().any(|result| {
				!result.is_error
					&& prepared
						.tool_names
						.get(&result.tool_call_id)
						.map(String::as_str)
						== Some("todo")
			});
			let todo_available = crate::prewalk::todo_available(
				self.tools_enabled,
				self.config.tools.as_deref(),
			);
			let boundary = crate::prewalk::TurnBoundary {
				has_tool_results: !tool_results.is_empty(),
				todo_succeeded,
				action: action_tool,
				todo_available,
				noop,
			};
			let action = self.prewalk.advance(&boundary);
			for notice in &action.notices {
				eprintln!("{notice}");
			}
			if action.scrub_plan {
				decision.scrub_custom_type =
					Some(crate::prewalk::PREWALK_PLAN_TYPE.to_string());
			}
			let mut guidance = action.guidance;
			if let Some(target) = action.switch {
				// Root credential reuse requires the same provider **and** the
				// same effective endpoint; a per-model `baseUrl` override makes a
				// provider id match insufficient.
				let target_endpoint = runtime::effective_endpoint(
					&self.catalog,
					&self.config,
					&target.provider,
					&target.model,
				)
				.ok();
				let reuses_root = self.provider.as_deref() == Some(target.provider.as_str())
					&& target_endpoint.is_some()
					&& target_endpoint.as_deref() == self.root_base_url.as_deref();
				let api_key = if reuses_root {
					self.api_key.clone()
				} else {
					self.config.resolve_api_key(&target.provider).or_else(|| {
						self.resolver
							.peek_api_key(&target.provider)
							.ok()
							.flatten()
							.filter(|key| !key.trim().is_empty())
					})
				};
				let stored_auth = reuses_root
					|| api_key.as_deref().is_some_and(|key| !key.trim().is_empty())
					|| runtime::provider_has_configured_auth(
						&self.catalog,
						&self.config,
						&target.provider,
						None,
					);
				if !stored_auth {
					// Never copy the root secret to another origin; disarm loudly
					// when no independent target credential exists.
					eprintln!(
						"warning: prewalk switch skipped — no independent credential for {}/{}",
						target.provider, target.model
					);
					guidance.clear();
				} else {
				let switch_thinking = action.switch_thinking.map(Some).or_else(|| {
					match runtime::model_default_thinking(
						&self.catalog,
						&target.provider,
						&target.model,
					) {
						runtime::DefaultThinking::Unspecified => None,
						runtime::DefaultThinking::Resolved(level) => Some(level),
					}
				});
				let mut switch_target = target.clone();
				if switch_target.effort.is_none()
					&& let Some(Some(runtime::CliThinking::Effort(effort))) =
						switch_thinking
				{
					switch_target.effort = Some(effort.to_string());
				}
				let cache_key = if self.prompt_cache_key_inherited {
					None
				} else {
					self.prompt_cache_key.clone()
				};
				match runtime::build_switch_provider_with_cwd(
					&self.catalog,
					&self.config,
					&switch_target,
					api_key.clone(),
					// Provider session belongs to the previous route.
					None,
					cache_key,
					&self.store.service_tier_by_family(),
					Some(self.cwd.as_path()),
				) {
					Ok(provider) => {
						// Ephemeral role: resume/fork fall back to the configured
						// default instead of the fast model.
						if self.store.enabled()
							&& let Err(err) = self.store.append_model_change(
								&format!("{}/{}", target.provider, target.model),
								"fallback",
							)
						{
							eprintln!("warning: cannot record prewalk model change: {err}");
						}
						for (custom_type, content) in &action.journal {
							if self.store.enabled() {
								if let Err(err) = self.store.append_custom_message(
									custom_type,
									content,
									false,
									serde_json::Value::Null,
								) {
									eprintln!("warning: {err}");
								}
							} else if let Some(messages) = self.in_memory_messages.as_mut() {
								messages.push(Message::guidance(*custom_type, *content));
							}
						}
						decision.provider = Some(provider);
						decision.context_limit = Some(
							self.catalog
								.context_window(&target.provider, &target.model)
								.unwrap_or(runtime::DEFAULT_CONTEXT_LIMIT),
						);
						decision.continue_turn |= action.continue_turn;
						decision.guidance = guidance;
						// Later prompts use the new route; the journal already
						// carries the ephemeral role and inherited state is cut.
						self.provider = Some(target.provider);
						self.model = Some(target.model);
						self.api_key = api_key;
						if let Some(level) = switch_thinking {
							self.thinking = level;
							self.thinking_level = match level {
								Some(runtime::CliThinking::Off) => Some("off".to_string()),
								Some(runtime::CliThinking::Effort(effort)) => {
									Some(effort.to_string())
								},
								Some(runtime::CliThinking::Auto) | None => None,
							};
						}
						self.provider_session_id = None;
						if self.prompt_cache_key_inherited {
							self.prompt_cache_key = None;
							self.prompt_cache_key_inherited = false;
						}
						self.refresh_root_endpoint();
					},
					Err(err) => {
						// Startup resolved this target; a setup failure here must
						// not silently claim a switch.
						eprintln!("warning: prewalk switch failed — {err}");
						guidance.clear();
					},
				}
				}
			} else {
				for (custom_type, content) in &action.journal {
					if self.store.enabled() {
						if let Err(err) = self.store.append_custom_message(
							custom_type,
							content,
							false,
							serde_json::Value::Null,
						) {
							eprintln!("warning: {err}");
						}
					} else if let Some(messages) = self.in_memory_messages.as_mut() {
						messages.push(Message::guidance(*custom_type, *content));
					}
				}
				decision.continue_turn |= action.continue_turn;
				decision.guidance = guidance;
			}
		}
		if !terminal
			&& let Some(shared) = self.plan_yolo.as_ref().cloned()
			&& shared.has_pending()
		{
			let artifacts = self.plan_artifacts();
			let catalog = Arc::clone(&self.catalog);
			let config = self.config.clone();
			let cwd = self.cwd.clone();
			let root_provider = self.provider.clone();
			let root_base_url = self.root_base_url.clone();
			let root_api_key = self.api_key.clone();
			let root_cache_key = self.prompt_cache_key.clone();
			let inherited = self.prompt_cache_key_inherited;
			let resolver = Arc::clone(&self.resolver);
			let service_tiers = self.store.service_tier_by_family();
			let committed = shared.commit_pending(artifacts.as_deref(), |pending| {
				let target = pending.target().clone();
				let switch_thinking = pending.thinking().map(Some).or_else(|| {
					match runtime::model_default_thinking(
						&catalog,
						&target.provider,
						&target.model,
					) {
						runtime::DefaultThinking::Unspecified => None,
						runtime::DefaultThinking::Resolved(level) => Some(level),
					}
				});
				let mut switch_target = target.clone();
				if switch_target.effort.is_none()
					&& let Some(Some(runtime::CliThinking::Effort(effort))) =
						switch_thinking
				{
					switch_target.effort = Some(effort.to_string());
				}
				let target_endpoint = runtime::effective_endpoint(
					&catalog,
					&config,
					&target.provider,
					&target.model,
				)
				.ok();
				let reuses_root = root_provider.as_deref()
					== Some(target.provider.as_str())
					&& target_endpoint.is_some()
					&& target_endpoint.as_deref() == root_base_url.as_deref();
				let api_key = if reuses_root {
					root_api_key.clone()
				} else {
					config.resolve_api_key(&target.provider).or_else(|| {
						resolver
							.peek_api_key(&target.provider)
							.ok()
							.flatten()
							.filter(|key| !key.trim().is_empty())
					})
				};
				let stored_auth = reuses_root
					|| api_key.as_deref().is_some_and(|key| !key.trim().is_empty())
					|| runtime::provider_has_configured_auth(
						&catalog,
						&config,
						&target.provider,
						None,
					);
				if !stored_auth {
					return Err(format!(
						"no independent credential for {}/{}",
						target.provider, target.model
					));
				}
				let cache_key = if inherited { None } else { root_cache_key.clone() };
				let provider = runtime::build_switch_provider_with_cwd(
					&catalog,
					&config,
					&switch_target,
					api_key.clone(),
					None,
					cache_key,
					&service_tiers,
					Some(cwd.as_path()),
				)?;
				Ok((provider, switch_target, switch_thinking, api_key))
			});
			match committed {
				Ok((commit, (provider, target, switch_thinking, api_key))) => {
					if self.store.enabled() {
						match self.store.append_model_change(
							&format!("{}/{}", target.provider, target.model),
							"fallback",
						) {
							Ok(id) => previous = id,
							Err(err) => eprintln!(
								"warning: cannot record plan-yolo model change: {err}"
							),
						}
					}
					decision.provider = Some(provider);
					decision.context_limit = Some(
						self.catalog
							.context_window(&target.provider, &target.model)
							.unwrap_or(runtime::DEFAULT_CONTEXT_LIMIT),
					);
					decision.guidance.push(pi_agent::Message::guidance(
						crate::plan_yolo::PLAN_YOLO_HANDOFF_TYPE,
						commit.handoff,
					));
					decision.continue_turn = true;
					decision.tool_selection =
						self.plan_yolo_tools.as_ref().map(|tools| {
							pi_agent::TurnToolSelection::Hide(tools.hidden_by_plan())
						});
					eprintln!("{}", commit.notice);
					self.provider = Some(target.provider);
					self.model = Some(target.model);
					self.api_key = api_key;
					if let Some(level) = switch_thinking {
						self.thinking = level;
						self.thinking_level = match level {
							Some(runtime::CliThinking::Off) => Some("off".to_string()),
							Some(runtime::CliThinking::Effort(effort)) => {
								Some(effort.to_string())
							},
							Some(runtime::CliThinking::Auto) | None => None,
						};
					}
					self.provider_session_id = None;
					if self.prompt_cache_key_inherited {
						self.prompt_cache_key = None;
						self.prompt_cache_key_inherited = false;
					}
					self.refresh_root_endpoint();
					self.config.tools = self
						.plan_yolo_tools
						.take()
						.and_then(|tools| tools.restore());
					self.plan_mode = crate::agent::PlanModeHooks::default();
					let gate = shared.gate();
					let mut gate = gate.lock().unwrap_or_else(|poison| poison.into_inner());
					let persisted = gate.persisted_mode_change();
					gate.queue_mode_persist(persisted.0, persisted.1);
					gate.queue_config_refresh();
				},
				Err(err) => {
					// A failed cutover ends this turn with the live error; a
					// warning would set `continue_turn` and re-run the same
					// failing commit up to the turn budget.
					let message = format!("plan-yolo switch failed — {err}");
					eprintln!("warning: {message}");
					decision.continue_turn = false;
					self.plan_yolo_commit_error = Some(message);
				},
			}
		}
		// A cut queued by an earlier turn must not mix with this turn's tail.
		self.flush_pending_wire();
		for entry in &valid {
			if let Ok(value) = serde_json::to_value(&entry.message) {
				self.messages.push(value);
			}
		}
		if rewound {
			// The cut moved the leaf past the rewound turn's own entries; the
			// mirror and the next parent must follow the retained branch. The
			// swap waits until after `turn_end`, which must report the turn that
			// actually settled rather than the retained checkpoint batch.
			self.pending_wire = Some(branch_wire_messages(&self.store));
			prepared.parent_id = self.store.leaf_id().map(str::to_string);
		} else {
			if let Some(rewind) = rewind_cut {
				// Mirror the loop's cut once the frame is out; the loop remains
				// authoritative for the conversation it carries.
				let mut mirror = self.messages.clone();
				apply_in_memory_rewind_wire(&mut mirror, &rewind);
				self.pending_wire = Some(mirror);
			}
			prepared.parent_id = Some(previous);
		}

		if let Some((_, reply)) = pending {
			let _ = reply.send(decision);
		}
	}
}

fn clean_title(name: &str) -> String {
	let cleaned = name.trim().replace(['\r', '\n'], " ");
	let mut chars = cleaned.chars();
	let truncated: String = chars.by_ref().take(200).collect();
	truncated.trim().to_string()
}

/// Append a `title_change` entry: unlike the header slot, entries replay in
/// order on reopen, so the latest one wins even after a fork copied an older
/// rename from the source session.
fn record_title_change(
	store: &mut session::SessionStore,
	title: &str,
	source: &str,
	previous: Option<&str>,
) -> Result<(), String> {
	let mut extra = serde_json::Map::new();
	extra.insert("title".to_string(), json!(title));
	extra.insert("source".to_string(), json!(source));
	if let Some(previous) = previous {
		extra.insert("previousTitle".to_string(), json!(previous));
	}
	let entry = session::SessionEntry {
		kind: "title_change".to_string(),
		id: format!("entry-{}", output::session_id()),
		parent_id: store.leaf_id().map(str::to_string),
		timestamp: output::iso8601(SystemTime::now()),
		extra: Value::Object(extra),
	};
	store.append_entry(entry)
}

/// Live turn bookkeeping owned by the pump.
pub struct PreparedTurn {
	pub token:      CancellationToken,
	pub turn_ack:   Arc<TurnAck>,
	pub builder:    TurnBuilder,
	pub parent_id:  Option<String>,
	pub in_memory_before: usize,
	pub started:    Instant,
	pub model_fallback: Option<String>,
	pub provider_fallback: Option<String>,
	pub tool_names: std::collections::HashMap<String, String>,
	/// Validated result images per tool call, as the provider request carries
	/// them; persisted as tool-result parts and replayed on resume.
	pub tool_images: std::collections::HashMap<String, Vec<ContentPart>>,
	pub wire_user_message: Option<Value>,
	pub aborted:    bool,
}

impl PreparedTurn {
	/// Discard everything a failed attempt streamed so the retry starts a clean
	/// assistant turn. The user entry (`parent_id`, `wire_user_message`) and the
	/// in-memory boundary stay, so the retry cannot duplicate the prompt.
	pub fn reset_for_retry(&mut self, input: &TurnInput, parts: &[ContentPart]) {
		self.builder = if parts.is_empty() {
			TurnBuilder::new(input.text.clone())
		} else {
			TurnBuilder::new_with_parts(input.text.clone(), parts.to_vec())
		};
		self.tool_names.clear();
		// `started` stays the session start: `max_time` budgets the whole
		// session, so a retry must not reset the deadline.
		self.aborted = false;
	}
}

/// Result of one pumped turn.
#[derive(Debug, Clone, Default)]
pub struct TurnOutcome {
	pub error:   Option<String>,
	pub aborted: bool,
}

/// Which turn the caller wants executed.
pub enum TurnAdvance {
	/// Begin the queued message now.
	Run(TurnInput),
	/// Nothing queued.
	Idle,
}

/// Action named by `auto_compaction_start`/`auto_compaction_end` when the
/// model-backed `compact` summary runs instead of a configured local method.
pub(crate) const AUTO_SUMMARY_ACTION: &str = "context-full";

/// One auto-compaction boundary: the action that actually ran plus its payload
/// (`summary` for the model path, per-method counters for a local pass).
#[derive(Debug)]
pub(crate) struct AutoCompaction {
	pub action: &'static str,
	pub result: Result<Value>,
}

/// Action an auto-compaction boundary may name for these settings.
///
/// An unset `compaction.methodOrder` keeps the legacy model-summary action. An
/// explicit order names its first method this build can run locally
/// (`snapcompact`/`shake`/`soft`); summarizer-class entries (`handoff`,
/// `remote`) resolve to the summary, which is what they would need anyway.
/// `snapcompact` names itself even though the frame renderer lives in this RPC
/// session rather than the core compactor.
#[must_use]
pub(crate) fn auto_compaction_action_for(compaction: &CompactionConfig) -> &'static str {
	if compaction.method_order.is_none() {
		return AUTO_SUMMARY_ACTION;
	}
	match compaction.agent_compaction_options().method_order.first() {
		Some(pi_agent::compaction::CompactionMethod::Shake) => "shake",
		Some(pi_agent::compaction::CompactionMethod::Soft) => "soft",
		Some(pi_agent::compaction::CompactionMethod::Snapcompact) => "snapcompact",
		_ => AUTO_SUMMARY_ACTION,
	}
}

/// A rendered, bounded history archive plus the accounting the session
/// persists and reports.
struct SnapcompactArchive {
	/// User turn carrying the caption and every kept PNG frame.
	anchor:           Message,
	/// `preserveData.snapcompact` payload (frames, source text, geometry).
	preserve:         Value,
	frames:           usize,
	text_tokens:      usize,
	image_tokens:     usize,
	caption_tokens:   usize,
	archived_chars:   usize,
	truncated_chars:  usize,
	bytes:            usize,
	/// Index in the input where the retained recent suffix starts.
	start:            usize,
	leading_system:   usize,
}

fn png_base64(bytes: &[u8]) -> String {
	use base64::Engine as _;
	base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// One step of an exact `compaction.methodOrder` walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LocalStep {
	Snapcompact,
	Core(&'static str),
	/// A summarizer-class entry stops the local walk; the caller runs the
	/// model summary instead of skipping ahead to a later local method.
	Summary,
}

/// Methods to attempt when `action` fired, in configured order and starting at
/// that action. Unknown names are ignored by the config mapping; a summarizer
/// entry truncates the walk so `["snapcompact", "handoff", "soft"]` never
/// reaches `soft`.
fn local_method_sequence(
	options: &pi_agent::compaction::CompactionOptions,
	action: &str,
) -> Vec<LocalStep> {
	use pi_agent::compaction::CompactionMethod;
	let mut started = false;
	let mut steps = Vec::new();
	for method in &options.method_order {
		if !started {
			if method.as_str() != action {
				continue;
			}
			started = true;
		}
		match method {
			CompactionMethod::Snapcompact => steps.push(LocalStep::Snapcompact),
			CompactionMethod::Shake => steps.push(LocalStep::Core("shake")),
			CompactionMethod::Soft => steps.push(LocalStep::Core("soft")),
			CompactionMethod::Handoff | CompactionMethod::Remote => {
				steps.push(LocalStep::Summary);
				break;
			},
		}
	}
	steps
}

/// A frame carried from an earlier archive or freshly rendered this pass.
#[derive(Debug, Clone)]
struct ArchiveFrame {
	data:       String,
	mime_type:  String,
	cols:       usize,
	rows:       usize,
	chars:      usize,
	detail:     Option<String>,
}

impl ArchiveFrame {
	fn raw_len(&self) -> usize {
		self.data.len() * 3 / 4
	}
}

fn is_snapcompact_anchor(message: &Message) -> bool {
	message.custom_type.as_deref() == Some("compaction") && message.has_image()
}

/// Prior frames embedded in an already-snapcompacted prefix. Captions are
/// skipped by the serializer so their boilerplate never becomes archive text.
fn prior_archive_frames(archived: &[Message], prior: Option<&Value>) -> Vec<ArchiveFrame> {
	let metadata = prior
		.and_then(|prior| prior.get("frames"))
		.and_then(Value::as_array);
	let mut frames = Vec::new();
	for message in archived.iter().filter(|message| is_snapcompact_anchor(message)) {
		for part in &message.parts {
			let pi_agent::state::ContentPart::Image { data, mime_type, detail } = part else {
				continue;
			};
			let index = frames.len();
			let meta = metadata.and_then(|entries| entries.get(index));
			let number = |key: &str| {
				meta.and_then(|entry| entry.get(key))
					.and_then(Value::as_u64)
					.unwrap_or(0) as usize
			};
			frames.push(ArchiveFrame {
				data: data.clone(),
				mime_type: mime_type.clone(),
				cols: number("cols"),
				rows: number("rows"),
				chars: number("chars"),
				detail: meta
					.and_then(|entry| entry.get("detail"))
					.and_then(Value::as_str)
					.map(str::to_string)
					.or_else(|| detail.clone()),
			});
		}
	}
	frames
}

fn prior_archive_text(prior: Option<&Value>) -> Option<String> {
	prior
		.and_then(|prior| prior.get("text"))
		.and_then(Value::as_str)
		.map(str::to_string)
}

fn snapcompact_frame_cap(max_frames: usize) -> usize {
	max_frames
		.min(pi_agent::snapcompact::max_frames_for_data_budget(
			pi_agent::snapcompact::FRAME_DATA_BYTES_BUDGET,
		))
		.max(1)
}

struct SnapcompactPlan {
	frames:         usize,
	new_frames:     usize,
	caption_tokens: usize,
	image_tokens:   usize,
}

/// Clamp frame count and price the net bill. Both the renderer and `/context`
/// call this so they cannot disagree about whether imaging saves tokens.
fn snapcompact_plan(
	text: &str,
	text_tokens: usize,
	prior_frames: usize,
	shape: &pi_agent::snapcompact::Shape,
	max_frames: usize,
) -> Option<SnapcompactPlan> {
	let cap = snapcompact_frame_cap(max_frames);
	let has_text = !text.trim().is_empty();
	let prior_kept = if has_text {
		prior_frames.min(cap.saturating_sub(1))
	} else {
		prior_frames.min(cap)
	};
	let new_frames = if has_text {
		pi_agent::snapcompact::frames(text, shape).min(cap - prior_kept)
	} else {
		0
	};
	let frames = (prior_kept + new_frames).min(cap);
	if frames == 0 {
		return None;
	}
	let caption = pi_agent::snapcompact::archive_caption(shape, frames, 0);
	let caption_tokens = pi_agent::Tokenizer::count_text(&caption);
	let image_tokens = pi_agent::snapcompact::estimate_image_tokens(frames, shape);
	if image_tokens.saturating_add(caption_tokens) >= text_tokens {
		return None;
	}
	Some(SnapcompactPlan { frames, new_frames, caption_tokens, image_tokens })
}

/// Entries a new projection keeps after archiving `start` messages of the
/// active projected context. Synthetic messages have no entry id; only the
/// prior `kept` rows after that prefix survive.
fn snapcompact_kept_ids(
	projection: Option<&crate::durable_session::StoredProjection>,
	start: usize,
) -> Option<Vec<String>> {
	let projection = projection.filter(|projection| !projection.preserve_branch)?;
	let synthetic = projection.synthetic.len();
	Some(if start <= synthetic {
		projection.kept.clone()
	} else {
		projection.kept.iter().skip(start - synthetic).cloned().collect()
	})
}

fn trim_archive_frames(frames: &mut Vec<ArchiveFrame>, cap: usize) {
	if frames.len() <= cap {
		return;
	}
	if cap == 1 {
		let newest = frames.pop();
		frames.clear();
		frames.extend(newest);
		return;
	}
	let head = frames.first().cloned();
	let tail = frames[frames.len() - (cap - 1)..].to_vec();
	frames.clear();
	if let Some(head) = head {
		frames.push(head);
	}
	frames.extend(tail);
}

fn trim_archive_bytes(frames: &mut Vec<ArchiveFrame>, max_bytes: usize) {
	let mut bytes = frames.iter().map(ArchiveFrame::raw_len).sum::<usize>();
	while frames.len() > 1 && bytes > max_bytes {
		// Drop the oldest middle; the newest frame is never removed and the
		// chronological head stays pinned unless only two frames remain.
		let drop_at = if frames.len() > 2 { 1 } else { 0 };
		bytes = bytes.saturating_sub(frames[drop_at].raw_len());
		frames.remove(drop_at);
	}
}

/// Render the archiveable prefix of `messages` into frames.
///
/// Returns `None` when the model cannot read images, nothing old is worth
/// archiving, rendering fails, or the image bill does not beat the text bill —
/// every case is a clean fall-through to the next configured method.
fn build_snapcompact_archive(
	messages: &[Message],
	options: &pi_agent::compaction::CompactionOptions,
	shape: &pi_agent::snapcompact::Shape,
	vision: Option<bool>,
	max_frames: usize,
) -> Option<SnapcompactArchive> {
	build_snapcompact_archive_with_prior(messages, options, shape, vision, max_frames, None)
}

fn build_snapcompact_archive_with_prior(
	messages: &[Message],
	options: &pi_agent::compaction::CompactionOptions,
	shape: &pi_agent::snapcompact::Shape,
	vision: Option<bool>,
	max_frames: usize,
	prior: Option<&Value>,
) -> Option<SnapcompactArchive> {
	// Fail closed: only an explicit image capability earns a visual archive.
	if vision != Some(true) {
		return None;
	}
	let leading_system = messages
		.iter()
		.take_while(|message| message.role == pi_agent::state::Role::System)
		.count();
	let start = pi_agent::compaction::preserve_recent_start(messages, options);
	if start <= leading_system {
		return None;
	}
	let archived = &messages[leading_system..start];
	if archived.is_empty() {
		return None;
	}
	let serialize_options = pi_agent::snapcompact::SerializeOptions {
		// Frames replay as text into every later request; reasoning rendered
		// back to Claude trips its reasoning-extraction classifier (#6093).
		include_thinking: false,
		..Default::default()
	};
	let serializable: Vec<Message> = archived
		.iter()
		.filter(|message| !is_snapcompact_anchor(message))
		.cloned()
		.collect();
	let serialized = pi_agent::snapcompact::serialize_messages(&serializable, &serialize_options);
	let mut prior_frames = prior_archive_frames(archived, prior);
	let prior_text = prior_archive_text(prior);
	let render_text = if prior_frames.is_empty() {
		match prior_text.as_deref() {
			Some(text) if !text.trim().is_empty() && !serialized.trim().is_empty() => {
				format!("{text}\n{serialized}")
			},
			Some(text) if !text.trim().is_empty() => text.to_string(),
			_ => serialized.clone(),
		}
	} else {
		serialized.clone()
	};
	let text_tokens = archived
		.iter()
		.map(pi_agent::Tokenizer::count_message)
		.sum::<usize>();
	let plan = snapcompact_plan(
		&render_text,
		text_tokens,
		prior_frames.len(),
		shape,
		max_frames,
	)?;
	let raw_budget = pi_agent::snapcompact::FRAME_DATA_BYTES_BUDGET * 3 / 4;
	if plan.new_frames > 0 {
		let rendered = pi_agent::snapcompact::render_pages_limited(
			&render_text,
			shape,
			plan.new_frames,
			raw_budget,
		)
		.ok()?;
		for frame in rendered {
			prior_frames.push(ArchiveFrame {
				data: png_base64(&frame.png),
				mime_type: "image/png".to_string(),
				cols: frame.cols,
				rows: frame.rows,
				chars: frame.chars,
				detail: shape.image_detail.map(str::to_string),
			});
		}
	}
	let mut frames = prior_frames;
	trim_archive_frames(&mut frames, snapcompact_frame_cap(max_frames));
	trim_archive_bytes(&mut frames, raw_budget);
	if frames.is_empty() {
		return None;
	}
	let source_text = match prior_text {
		Some(prior) if !prior.trim().is_empty() && !serialized.trim().is_empty() => {
			format!("{prior}\n{serialized}")
		},
		Some(prior) if !prior.trim().is_empty() => prior,
		_ => serialized,
	};
	let total_chars = source_text.chars().count();
	let kept_chars = frames.iter().map(|frame| frame.chars).sum::<usize>();
	let truncated_chars = total_chars.saturating_sub(kept_chars);
	let caption = pi_agent::snapcompact::archive_caption(shape, frames.len(), truncated_chars);
	let caption_tokens = pi_agent::Tokenizer::count_text(&caption);
	let image_tokens = pi_agent::snapcompact::estimate_image_tokens(frames.len(), shape);
	if image_tokens.saturating_add(caption_tokens) >= text_tokens {
		return None;
	}
	let mut archive_frames = Vec::with_capacity(frames.len());
	let mut parts = Vec::with_capacity(frames.len() + 1);
	parts.push(AgentContentPart::Text { text: caption });
	for frame in &frames {
		archive_frames.push(json!({
			"data": &frame.data,
			"mimeType": &frame.mime_type,
			"cols": frame.cols,
			"rows": frame.rows,
			"chars": frame.chars,
			"font": shape.font.as_str(),
			"variant": shape.variant.as_str(),
			"lineRepeat": shape.line_repeat,
			"columns": shape.columns,
			"stopwordDim": shape.stopword_dim,
			"detail": &frame.detail,
		}));
		parts.push(AgentContentPart::Image {
			data: frame.data.clone(),
			mime_type: frame.mime_type.clone(),
			detail: frame.detail.clone(),
		});
	}
	let mut anchor = Message::user_with_parts(parts);
	anchor.custom_type = Some("compaction".to_string());
	let bytes = frames.iter().map(ArchiveFrame::raw_len).sum::<usize>();
	let preserve = json!({
		"frames": archive_frames,
		"totalChars": total_chars,
		"truncatedChars": truncated_chars,
		"text": source_text,
		"shape": {
			"font": shape.font.as_str(),
			"variant": shape.variant.as_str(),
			"cellWidth": shape.cell_width,
			"cellHeight": shape.cell_height,
			"lineRepeat": shape.line_repeat,
			"columns": shape.columns,
			"stopwordDim": shape.stopword_dim,
			"frameSize": shape.frame_size,
			"imageDetail": shape.image_detail,
		},
	});
	Some(SnapcompactArchive {
		anchor,
		preserve,
		frames: frames.len(),
		text_tokens,
		image_tokens,
		caption_tokens,
		archived_chars: kept_chars,
		truncated_chars,
		bytes,
		start,
		leading_system,
	})
}

fn is_compaction_entry(entry: &SessionEntry) -> bool {
	entry.kind == "custom_message"
		&& entry.extra.get("customType").and_then(Value::as_str) == Some("compaction")
}

/// Snapcompact preserve payload carried by one compaction entry.
fn snapcompact_preserve_from_entry(entry: &SessionEntry) -> Option<Value> {
	if !is_compaction_entry(entry) {
		return None;
	}
	entry
		.extra
		.get("preserveData")?
		.get("snapcompact")
		.cloned()
}

/// Most recent snapcompact preserve payload on the active branch, if any.
///
/// The newest compaction owns the branch: a `soft`/`shake`/`summary`
/// compaction without a snapcompact payload shadows every older archive, so a
/// stale archive can never be resurrected past it.
fn latest_snapcompact_preserve(store: &SessionStore) -> Option<Value> {
	latest_snapcompact_preserve_in(store.branch_entries().iter().rev().copied())
}

fn latest_snapcompact_preserve_in<'a>(
	entries: impl Iterator<Item = &'a SessionEntry>,
) -> Option<Value> {
	for entry in entries {
		if is_compaction_entry(entry) {
			return snapcompact_preserve_from_entry(entry);
		}
	}
	None
}

/// `/context` estimate for snapcompact, without rendering PNGs. Mirrors the
/// archive builder's split, serializer, shape, and caps so the two cannot
/// disagree about whether imaging would save tokens.
fn snapcompact_estimate(
	messages: &[Message],
	options: &pi_agent::compaction::CompactionOptions,
	shape: &pi_agent::snapcompact::Shape,
	vision: Option<bool>,
	configured: bool,
	max_frames: usize,
) -> Value {
	snapcompact_estimate_with_prior(messages, options, shape, vision, configured, max_frames, None)
}

fn snapcompact_estimate_with_prior(
	messages: &[Message],
	options: &pi_agent::compaction::CompactionOptions,
	shape: &pi_agent::snapcompact::Shape,
	vision: Option<bool>,
	configured: bool,
	max_frames: usize,
	prior: Option<&Value>,
) -> Value {
	let leading_system = messages
		.iter()
		.take_while(|message| message.role == pi_agent::state::Role::System)
		.count();
	let start = pi_agent::compaction::preserve_recent_start(messages, options);
	let archived = &messages[leading_system..start.max(leading_system)];
	let serialize_options = pi_agent::snapcompact::SerializeOptions {
		include_thinking: false,
		..Default::default()
	};
	let serializable: Vec<Message> = archived
		.iter()
		.filter(|message| !is_snapcompact_anchor(message))
		.cloned()
		.collect();
	let serialized = pi_agent::snapcompact::serialize_messages(&serializable, &serialize_options);
	let prior_frames = prior_archive_frames(archived, prior);
	let prior_text = prior_archive_text(prior);
	let render_text = if prior_frames.is_empty() {
		match prior_text.as_deref() {
			Some(text) if !text.trim().is_empty() && !serialized.trim().is_empty() => {
				format!("{text}\n{serialized}")
			},
			Some(text) if !text.trim().is_empty() => text.to_string(),
			_ => serialized.clone(),
		}
	} else {
		serialized.clone()
	};
	let text_tokens = archived
		.iter()
		.map(pi_agent::Tokenizer::count_message)
		.sum::<usize>();
	let plan = snapcompact_plan(
		&render_text,
		text_tokens,
		prior_frames.len(),
		shape,
		max_frames,
	);
	let frames = plan.as_ref().map_or(0, |plan| plan.frames);
	let image_tokens = plan.as_ref().map_or(0, |plan| plan.image_tokens);
	let caption_tokens = plan.as_ref().map_or(0, |plan| plan.caption_tokens);
	let vision_capable = vision == Some(true);
	let saved_tokens = if configured && vision_capable {
		text_tokens.saturating_sub(image_tokens.saturating_add(caption_tokens))
	} else {
		0
	};
	let has_history = !serialized.trim().is_empty()
		|| !prior_frames.is_empty()
		|| prior_text.as_deref().is_some_and(|text| !text.trim().is_empty());
	let reason = if !configured {
		"disabled"
	} else if !vision_capable {
		"non-vision"
	} else if !has_history {
		"no-history"
	} else if saved_tokens == 0 {
		"no-savings"
	} else {
		"applied"
	};
	json!({
		"configured": configured,
		"visionCapable": vision_capable,
		"frames": frames,
		"textTokens": text_tokens,
		"imageTokens": image_tokens,
		"captionTokens": caption_tokens,
		"savedTokens": saved_tokens,
		"archivedChars": render_text.chars().count(),
		"reason": reason,
	})
}

/// Fraction of the window a mid-turn summary request must fit behind, so the
/// recovery call cannot overflow the way the failed turn did.
const SUMMARY_TARGET_PERCENT: usize = 70;

/// Bounded progressive-summarization passes before giving up: multi-window
/// histories need several fold rounds, so the bound is generous but finite.
const MAX_PROGRESSIVE_PASSES: usize = 32;

/// Conservative token cost of an image part in a summary request (the runtime
/// tokenizer ignores parts entirely, so images must be priced explicitly).
const IMAGE_TOKEN_COST: usize = 85;

/// Marker kept between the head and tail of text shortened for a summary.
const TRUNCATION_MARKER: &str = "\n... [truncated for compaction summary] ...\n";

/// Stand-in for an image stripped from a summary request.
const IMAGE_OMISSION: &str = "[image omitted for compaction]";

/// Prefix that marks a progressively summarized older context.
const EARLIER_CONTEXT_PREFIX: &str = "[Earlier context summary]\n";

/// Instructions for folding the oldest turns of an overflowed history.
const FOLD_OLDER_TURNS_PROMPT: &str = "Summarize the earlier part of this conversation so it can \
	replace those turns. Keep every decision, fact, identifier, file path, command and open task; \
	drop pleasantries and repeated output. Do not invent anything that is not in the transcript.";

/// What `Tokenizer::count_message` charges for one tool call, used both to
/// isolate the `tool_calls` projection and to price mirrored parts.
fn tool_call_cost(call: &pi_agent::state::ToolCall) -> usize {
	6 + pi_agent::Tokenizer::count_text(&call.id)
		+ pi_agent::Tokenizer::count_text(&call.name)
		+ pi_agent::Tokenizer::count_text(&call.arguments.to_string())
}

/// Tokens a summary request spends on one message, including content parts the
/// runtime tokenizer never sees (text parts, images, thinking blocks).
fn message_cost(message: &Message) -> usize {
	let mut part_text = 0;
	let mut part_tool_calls = 0;
	let mut extra_parts = 0;
	for part in &message.parts {
		match part {
			pi_agent::state::ContentPart::Text { text } => {
				part_text += pi_agent::Tokenizer::count_text(text);
			},
			pi_agent::state::ContentPart::Thinking { thinking, .. } => {
				extra_parts += pi_agent::Tokenizer::count_text(thinking);
			},
			pi_agent::state::ContentPart::RedactedThinking { data } => {
				extra_parts += pi_agent::Tokenizer::count_text(data);
			},
			pi_agent::state::ContentPart::Image { .. } => extra_parts += IMAGE_TOKEN_COST,
			// Anthropic serializes these parts instead of `Message::tool_calls`.
			pi_agent::state::ContentPart::ToolCall { id, name, arguments } => {
				part_tool_calls += 6
					+ pi_agent::Tokenizer::count_text(id)
					+ pi_agent::Tokenizer::count_text(name)
					+ pi_agent::Tokenizer::count_text(&arguments.to_string());
			},
		}
	}
	let projection: usize = message.tool_calls.iter().map(tool_call_cost).sum();
	let content_text = pi_agent::Tokenizer::count_text(&message.content);
	// `count_message` bills both `content` and the `tool_calls` projection, and
	// the constructors mirror the same text/calls into `parts`: charge each
	// side once through `max`, never their sum.
	pi_agent::Tokenizer::count_message(message)
		.saturating_sub(projection)
		.saturating_sub(content_text)
		.saturating_add(projection.max(part_tool_calls))
		.saturating_add(content_text.max(part_text))
		.saturating_add(extra_parts)
}

fn history_cost(messages: &[Message]) -> usize {
	messages.iter().map(message_cost).sum()
}

/// Absolute end of the leading system block, which is always kept verbatim.
fn system_prefix_len(messages: &[Message]) -> usize {
	messages
		.iter()
		.take_while(|message| message.role == pi_agent::state::Role::System)
		.count()
}

/// Atomic conversation units: an assistant message keeps every immediately
/// following tool result, so a tool call is never separated from its results.
/// Every other message is a unit of its own.
fn conversation_units(messages: &[Message]) -> Vec<std::ops::Range<usize>> {
	let mut units = Vec::new();
	let mut start = 0;
	while start < messages.len() {
		let mut end = start + 1;
		if messages[start].role == pi_agent::state::Role::Assistant {
			while end < messages.len() && messages[end].role == pi_agent::state::Role::Tool {
				end += 1;
			}
		}
		units.push(start..end);
		start = end;
	}
	units
}

/// Keep both ends of `text` within `keep` characters.
fn truncate_chars(text: &str, keep: usize) -> String {
	if text.chars().count() <= keep {
		return text.to_string();
	}
	let marker_len = TRUNCATION_MARKER.chars().count();
	let budget = keep.saturating_sub(marker_len);
	let chars: Vec<char> = text.chars().collect();
	let head: String = chars[..budget / 2].iter().collect();
	let tail: String = chars[chars.len() - (budget - budget / 2)..].iter().collect();
	format!("{head}{TRUNCATION_MARKER}{tail}")
}

/// Strip what a summary request must never carry — images and non-replayable
/// reasoning — without shortening any text. Shared by the upfront strip and
/// [`fit_message`].
fn strip_summary_parts(mut message: Message) -> Message {
	message.parts = message
		.parts
		.into_iter()
		.filter_map(|part| match part {
			pi_agent::state::ContentPart::Image { .. } => Some(
				pi_agent::state::ContentPart::Text { text: IMAGE_OMISSION.to_string() },
			),
			pi_agent::state::ContentPart::Thinking { .. }
			| pi_agent::state::ContentPart::RedactedThinking { .. } => None,
			other => Some(other),
		})
		.collect();
	message
}

/// Fit one message well under `cap` tokens.
///
/// Images and non-replayable reasoning are stripped unconditionally: the
/// runtime tokenizer ignores parts, so an image-only message would otherwise
/// look free and reach the provider unchanged. Oversized text and tool-call
/// arguments then keep their head and tail. Role, tool-call ids and names
/// survive, so a tool result can never end up orphaned from its call.
fn fit_message(message: Message, cap: usize) -> Message {
	let mut message = strip_summary_parts(message);
	if message_cost(&message) <= cap {
		return message;
	}
	let mut keep = message.content.chars().count().max(256);
	for part in &message.parts {
		if let pi_agent::state::ContentPart::Text { text } = part {
			keep = keep.max(text.chars().count());
		}
		if let pi_agent::state::ContentPart::ToolCall { arguments, .. } = part {
			keep = keep.max(arguments.to_string().chars().count());
		}
	}
	for call in &message.tool_calls {
		keep = keep.max(call.arguments.to_string().chars().count());
	}
	loop {
		message.content = truncate_chars(&message.content, keep);
		message.parts = message
			.parts
			.into_iter()
			.map(|part| match part {
				pi_agent::state::ContentPart::Text { text } => pi_agent::state::ContentPart::Text {
					text: truncate_chars(&text, keep),
				},
				pi_agent::state::ContentPart::ToolCall { id, name, mut arguments } => {
					fit_arguments(&mut arguments, keep);
					pi_agent::state::ContentPart::ToolCall { id, name, arguments }
				},
				other => other,
			})
			.collect();
		for call in &mut message.tool_calls {
			fit_arguments(&mut call.arguments, keep);
		}
		if message_cost(&message) <= cap || keep <= 64 {
			return message;
		}
		keep /= 2;
	}
}

/// Keep a tool call's name and a valid JSON payload, shortening oversized
/// arguments (a giant `write` body) to a head+tail string.
fn fit_arguments(arguments: &mut Value, keep: usize) {
	let rendered = arguments.to_string();
	if rendered.chars().count() <= keep {
		return;
	}
	*arguments = json!({ "truncated": truncate_chars(&rendered, keep) });
}

/// Force a whole request history under `ceiling` by shrinking every message
/// evenly. Used when a single atomic unit (an assistant turn plus all of its
/// tool results) is larger than the ceiling on its own: nothing is dropped, and
/// no tool call is separated from its results.
fn fit_history_to_ceiling(messages: Vec<Message>, ceiling: usize) -> Vec<Message> {
	if ceiling == 0 || history_cost(&messages) <= ceiling {
		return messages;
	}
	let per_message = (ceiling / messages.len().max(1)).max(64);
	messages
		.into_iter()
		.map(|message| fit_message(message, per_message))
		.collect()
}

/// Replace `messages[..end]` with a single `[Earlier context summary]` user
/// message, keeping the leading system block and everything after `end`.
fn fold_older_turns(messages: &[Message], end: usize, summary: &str) -> Vec<Message> {
	let system_len = system_prefix_len(messages).min(end);
	let mut folded = Vec::with_capacity(messages.len() - (end - system_len) + 1);
	folded.extend(messages[..system_len].iter().cloned());
	folded.push(Message::user(format!(
		"{EARLIER_CONTEXT_PREFIX}{}",
		summary.trim()
	)));
	folded.extend(messages[end..].iter().cloned());
	folded
}

impl RpcSession {
	/// Pop the next queued turn according to the follow-up mode.
	///
	/// `all` batches every queued message into one native turn (the runner takes
	/// a single prompt + parts, so texts are joined and images concatenated);
	/// `one-at-a-time` returns exactly one message.
	pub fn next_queued(&mut self) -> TurnAdvance {
		let mode = self.follow_up_mode;
		let batch = self.take_queued(mode);
		if batch.is_empty() {
			return TurnAdvance::Idle;
		}
		if batch.len() == 1 {
			return TurnAdvance::Run(batch.into_iter().next().expect("one message"));
		}
		let mut text = String::new();
		let mut images = Vec::new();
		for input in batch {
			if !text.is_empty() {
				text.push_str("\n\n");
			}
			text.push_str(&input.text);
			images.extend(input.images);
		}
		TurnAdvance::Run(TurnInput { text, images, continuation: false })
	}

	/// Whether messages are waiting for the current turn to finish.
	#[must_use]
	pub fn has_queued(&self) -> bool {
		!self.queued.is_empty()
	}

	/// Put a message at the head of the queue (`abort_and_prompt`).
	pub fn queue_front(&mut self, input: TurnInput) {
		self.queued.push_front(QueuedTurn { input, kind: QueueKind::FollowUp });
	}

	/// The assistant message and tool results just persisted for a finished
	/// turn. Sliced by role so a missing tool result never mislabels the frame.
	#[must_use]
	pub fn last_turn_wire(&self, tool_count: usize) -> (Option<Value>, Vec<Value>) {
		let mut index = self.messages.len();
		let mut results = Vec::new();
		for _ in 0..tool_count {
			let Some(candidate) = index.checked_sub(1).and_then(|i| self.messages.get(i)) else {
				break;
			};
			if candidate.get("role").and_then(Value::as_str) != Some("toolResult") {
				break;
			}
			results.insert(0, candidate.clone());
			index -= 1;
		}
		let message = index
			.checked_sub(1)
			.and_then(|i| self.messages.get(i))
			.filter(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
			.cloned();
		(message, results)
	}

	/// Run one isolated summarizer request (no tools, one turn, not persisted)
	/// and return the streamed assistant text.
	fn summarize(&mut self, prompt: String) -> Result<String> {
		self.summarize_with(prompt, None, None)
	}

	/// [`Self::summarize`] with an optional cancellation token (so an `abort`
	/// reaches the provider request) and an explicit history override used by
	/// progressive summarization of an overflowed session.
	fn summarize_with(
		&mut self,
		prompt: String,
		cancellation: Option<CancellationToken>,
		history: Option<Vec<Message>>,
	) -> Result<String> {
		let mut request = self.request(prompt, Vec::new(), false)?;
		request.tools_enabled = false;
		request.max_turns = 1;
		request.session_persisted = false;
		request.session_file = None;
		request.session_id = None;
		request.turn_ack = None;
		// A summary request is journaled by the caller (`compact_session` /
		// `handoff`), never by the run itself: appending the summarizer prompt and
		// answer would leave the durable branch ahead of the live view whenever the
		// surrounding transition fails.
		request.durable = None;
		request.cancellation_token = cancellation;
		request.history = Vec::new();
		if let Some(history) = history {
			request.history_messages = Some(history);
		}
		let runner = Arc::clone(&self.runner);
		let events = runner.run(&request)?;
		let mut text = String::new();
		for event in events {
			if let AgentEvent::MessageUpdate { delta } = event? {
				text.push_str(&delta);
			}
		}
		let text = text.trim().to_string();
		if text.is_empty() {
			return Err(Error::new("the summarizer returned no text"));
		}
		Ok(text)
	}

	/// `btw`: one ephemeral side question over the current session context.
	///
	/// Same single-turn, tool-free provider call the summarizer uses, except the
	/// model keeps the live conversation as context. Nothing is journaled or
	/// mirrored on the wire: no user entry, no assistant entry, no frame.
	pub fn btw(&mut self, question: String) -> Result<Value> {
		if self.is_streaming {
			return Err(Error::new(
				"Cannot ask a side question while a response is streaming",
			));
		}
		if self.is_compacting {
			return Err(Error::new(
				"Cannot ask a side question while compaction is in progress",
			));
		}
		let question = question.trim().to_string();
		if question.is_empty() {
			return Err(Error::new("btw requires a question"));
		}
		let mut request = self.request(question, Vec::new(), false)?;
		request.tools_enabled = false;
		request.max_turns = 1;
		request.session_persisted = false;
		request.session_file = None;
		request.session_id = None;
		request.turn_ack = None;
		// Side questions are never journaled: the run must not append its prompt
		// or answer to the durable branch.
		request.durable = None;
		request.cancellation_token = None;
		request.history = Vec::new();
		let runner = Arc::clone(&self.runner);
		let events = runner.run(&request)?;
		let mut answer = String::new();
		let mut usage = None;
		for event in events {
			match event? {
				AgentEvent::MessageUpdate { delta } => answer.push_str(&delta),
				AgentEvent::MessageEnd { message, .. } => usage = message.usage,
				_ => {},
			}
		}
		let answer = answer.trim().to_string();
		if answer.is_empty() {
			return Err(Error::new("the side question returned no text"));
		}
		Ok(json!({
			"answer": answer,
			"usage": usage.map(|usage| serde_json::to_value(usage).unwrap_or(Value::Null)),
		}))
	}

	/// `get_context_breakdown`: the token budget of the next request, split into
	/// the parts this session contributes.
	///
	/// Counts come from the session tokenizer (the same one compaction uses), so
	/// the categories add up to `totalTokens`; `freeTokens` is what remains
	/// before the auto-compaction threshold, and `autoCompactBuffer` is the slice
	/// of the window the threshold and reserve keep clear.
	#[must_use]
	pub fn context_breakdown(&self) -> Value {
		let window = self.context_limit().unwrap_or(0) as u64;
		let (system_prompt, system_tools, system_context, skills) =
			self.non_message_context_breakdown();
		let messages = self.context_message_tokens();
		let total = system_prompt + system_tools + system_context + skills + messages;
		let threshold = if window == 0 {
			0
		} else {
			self.config
				.compaction
				.resolve_threshold_tokens(window as usize) as u64
		};
		let percent = |tokens: u64, of: u64| {
			if of == 0 {
				0.0
			} else {
				(tokens as f64 / of as f64) * 100.0
			}
		};
		let snapcompact = {
			let configured = self.config.compaction.enabled()
				&& self
					.config
					.compaction
					.method_order
					.as_ref()
					.is_some_and(|order| order.iter().any(|method| method.as_str() == "snapcompact"));
			let options = self.config.compaction.agent_compaction_options();
			let (vision, shape, max_frames) = match self.active_model_route() {
				Some((base, provider, api)) => (
					self.catalog.supports_images(&provider, &base),
					pi_agent::snapcompact::resolve_shape(
						api.as_deref(),
						Some(base.as_str()),
						Some(self.config.snapcompact.shape()),
					),
					pi_agent::snapcompact::provider_frame_budget(Some(provider.as_str())),
				),
				None => (
					None,
					pi_agent::snapcompact::resolve_shape(
						None,
						None,
						Some(self.config.snapcompact.shape()),
					),
					pi_agent::snapcompact::MAX_FRAMES_DEFAULT,
				),
			};
			let prior = latest_snapcompact_preserve(&self.store);
			snapcompact_estimate_with_prior(
				&self.context_messages(),
				&options,
				&shape,
				vision,
				configured,
				max_frames,
				prior.as_ref(),
			)
		};
		json!({
			"totalTokens": total,
			"contextWindow": window,
			"percent": percent(total, window),
			"autoCompactBuffer": window.saturating_sub(threshold),
			"freeTokens": threshold.saturating_sub(total),
			"snapcompact": snapcompact,
			"categories": [
				{
					"key": "systemPrompt",
					"label": "System prompt",
					"tokens": system_prompt,
					"percent": percent(system_prompt, total),
				},
				{
					"key": "systemTools",
					"label": "Tools",
					"tokens": system_tools,
					"percent": percent(system_tools, total),
				},
				{
					"key": "systemContext",
					"label": "Context files",
					"tokens": system_context,
					"percent": percent(system_context, total),
				},
				{
					"key": "skills",
					"label": "Skills",
					"tokens": skills,
					"percent": percent(skills, total),
				},
				{
					"key": "messages",
					"label": "Messages",
					"tokens": messages,
					"percent": percent(messages, total),
				},
			],
		})
	}

	/// The provider-ready history the next request would carry.
	fn context_messages(&self) -> Vec<Message> {
		if !self.store.enabled() {
			self.in_memory_messages.clone().unwrap_or_default()
		} else if let Some(messages) = &self.history_messages {
			messages.clone()
		} else {
			CheckpointHost::context_messages(&self.store).unwrap_or_default()
		}
	}

	/// Tokens of that history under the session tokenizer.
	fn context_message_tokens(&self) -> u64 {
		pi_agent::Tokenizer::count_messages(&self.context_messages()) as u64
	}

	/// Reduce an overflowed history until the summary request fits `ceiling`.
	///
	/// Nothing is discarded and nothing is silently truncated: the oldest whole
	/// turns are folded into `[Earlier context summary]` messages by real
	/// provider calls, window after window, until the history fits. Every
	/// window that fits the ceiling reaches the summarizer byte-for-byte; only
	/// a single unit that is itself larger than the ceiling is fitted down so it
	/// can be summarized instead of lost. Tool calls always travel with their
	/// results. If the history cannot be shrunk, this fails loudly instead of
	/// dropping or cutting unsummarized messages.
	fn shrink_history_for_summary(
		&mut self,
		ceiling: usize,
		cancellation: Option<CancellationToken>,
	) -> Result<Vec<Message>> {
		if ceiling == 0 {
			return Ok(self.context_messages());
		}
		// Upfront only strip payloads a summary must never carry; text that fits
		// a window is left completely intact.
		let mut messages: Vec<Message> = self
			.context_messages()
			.into_iter()
			.map(strip_summary_parts)
			.collect();
		let mut passes = 0;
		while history_cost(&messages) > ceiling {
			if passes >= MAX_PROGRESSIVE_PASSES {
				return Err(Error::new(format!(
					"automatic compaction could not reduce the history to the summary ceiling \
					 ({ceiling} tokens) after {passes} summary passes"
				)));
			}
			let system_len = system_prefix_len(&messages);
			let units: Vec<std::ops::Range<usize>> =
				conversation_units(&messages[system_len..])
					.into_iter()
					.map(|unit| unit.start + system_len..unit.end + system_len)
					.collect();
			if units.is_empty() {
				return Err(Error::new(format!(
					"automatic compaction could not reduce the system context to the summary \
					 ceiling ({ceiling} tokens)"
				)));
			}
			// Oldest contiguous prefix of whole units that fits the ceiling.
			let system_tokens = history_cost(&messages[..system_len]);
			let unit_tokens: Vec<usize> = units
				.iter()
				.map(|unit| history_cost(&messages[unit.clone()]))
				.collect();
			let mut folded = 1;
			let mut end = units[0].end;
			let mut prefix_tokens = system_tokens + unit_tokens[0];
			while folded < units.len() {
				if prefix_tokens + unit_tokens[folded] > ceiling {
					break;
				}
				prefix_tokens += unit_tokens[folded];
				end = units[folded].end;
				folded += 1;
			}
			// A unit that cannot fit the ceiling on its own is fitted only so it
			// gets summarized; every other window goes through untouched.
			let oversized_first = prefix_tokens > ceiling;
			let fold_end = if oversized_first { units[0].end } else { end };
			let prefix = if oversized_first {
				fit_history_to_ceiling(messages[..fold_end].to_vec(), ceiling)
			} else {
				messages[..fold_end].to_vec()
			};
			let before = history_cost(&messages);
			let mut summary = self.summarize_with(
				FOLD_OLDER_TURNS_PROMPT.to_string(),
				cancellation.clone(),
				Some(prefix),
			)?;
			let mut next = fold_older_turns(&messages, fold_end, &summary);
			let mut after = history_cost(&next);
			let mut spent = 1;
			if after >= before {
				// A cheap single-unit fold can fail to shrink the history; retry
				// with two whole units fitted to the ceiling before failing.
				if units.len() < 2 {
					return Err(Error::new(format!(
						"automatic compaction could not shrink the history ({before} -> \
						 {after} tokens) to the summary ceiling ({ceiling} tokens)"
					)));
				}
				let fallback_end = units[1].end;
				let fallback =
					fit_history_to_ceiling(messages[..fallback_end].to_vec(), ceiling);
				summary = self.summarize_with(
					FOLD_OLDER_TURNS_PROMPT.to_string(),
					cancellation.clone(),
					Some(fallback),
				)?;
				next = fold_older_turns(&messages, fallback_end, &summary);
				after = history_cost(&next);
				spent = 2;
				if after >= before {
					return Err(Error::new(format!(
						"automatic compaction could not shrink the history ({before} -> \
						 {after} tokens) to the summary ceiling ({ceiling} tokens)"
					)));
				}
			}
			messages = next;
			passes += spent;
		}
		Ok(messages)
	}

	/// Configured action for an auto-compaction boundary (see
	/// [`auto_compaction_action_for`]).
	#[must_use]
	pub(crate) fn auto_compaction_action(&self) -> &'static str {
		auto_compaction_action_for(&self.config.compaction)
	}

	/// Whether a failed turn may auto-compact: the session switch is on and the
	/// settings enable compaction.
	#[must_use]
	pub(crate) fn auto_compaction_armed(&self) -> bool {
		self.auto_compaction && self.config.compaction.enabled()
	}

	/// Parent for entries appended after a mid-turn compaction: the compaction
	/// entry that now heads the active branch.
	#[must_use]
	pub(crate) fn branch_parent_id(&self) -> Option<String> {
		self.store.leaf_id().map(str::to_string)
	}

	/// One auto-compaction boundary.
	///
	/// After a turn (`mid_turn == false`) a configured local method runs first:
	/// `snapcompact` archives the old prefix as PNG frames when the model reads
	/// images, while `shake`/`soft` rewrite the provider-ready branch in place;
	/// either persists a compaction projection only when it actually shrinks the
	/// context. A local pass with nothing to shrink — and every summarizer-class
	/// order — falls back to the model summary [`Self::compact`] runs, and the
	/// returned `action` names whichever path committed.
	///
	/// Between provider attempts (`mid_turn == true`, a context-overflow retry)
	/// the summary is always the path: it is the only method that deterministically
	/// shrinks a request the provider already rejected as too large.
	pub(crate) fn auto_compact(
		&mut self,
		mid_turn: bool,
		cancellation: Option<CancellationToken>,
	) -> AutoCompaction {
		let action = self.auto_compaction_action();
		if !mid_turn && action != AUTO_SUMMARY_ACTION {
			match self.compact_local(action) {
				Ok(Some(value)) => {
					// Snapcompact may decline and a later local method commit;
					// name the method that actually shrank the context.
					let committed = match value.get("method").and_then(Value::as_str) {
						Some("snapcompact") => "snapcompact",
						Some("shake") => "shake",
						Some("soft") => "soft",
						_ => action,
					};
					return AutoCompaction { action: committed, result: Ok(value) };
				},
				Ok(None) => {},
				Err(error) => {
					// Local maintenance is best effort: the summary still runs and
					// reports the action that committed.
					eprintln!("warning: local auto-compaction failed: {error}");
				},
			}
		}
		let result = if mid_turn {
			self.compact_between_attempts(None, cancellation)
		} else {
			self.compact(None)
		};
		AutoCompaction { action: AUTO_SUMMARY_ACTION, result }
	}

	/// One configured local compaction pass (`shake`/`soft`).
	///
	/// `Ok(None)` means the configured methods had nothing to shrink, so the
	/// caller falls back to the model summary. A change is persisted exactly
	/// like the `/compact` CLI path: one compaction entry plus a projection
	/// whose kept/rewritten/anchor fields describe the new branch.
	fn compact_local(&mut self, action: &'static str) -> Result<Option<Value>> {
		if self.is_compacting {
			return Err(Error::new("Compaction already in progress"));
		}
		self.is_compacting = true;
		let result = self.compact_local_sequence(action);
		self.is_compacting = false;
		result
	}

	/// Walk the configured order exactly once from `action`: each method gets a
	/// turn, and a summarizer-class entry ends the local walk (`Ok(None)`) so the
	/// caller runs the model summary instead of resurrecting a later local pass.
	fn compact_local_sequence(&mut self, action: &'static str) -> Result<Option<Value>> {
		let Some(window) = self.context_limit() else {
			return Ok(None);
		};
		let mut options = self.config.compaction.agent_compaction_options();
		if !options.enabled {
			return Ok(None);
		}
		// Compact down to the threshold `should_compact` triggered on: the full
		// window is already above the trigger, so it could never shrink a
		// boundary pass that fired below it.
		options.threshold_tokens = Some(self.config.compaction.resolve_threshold_tokens(window));
		options.threshold_percent = None;
		for step in local_method_sequence(&options, action) {
			let committed = match step {
				LocalStep::Snapcompact => self.compact_snapcompact_pass(&options)?,
				LocalStep::Core(name) => {
					let mut one = options.clone();
					one.method_order =
						vec![pi_agent::compaction::CompactionMethod::parse(name)
							.expect("local step names a known method")];
					self.compact_core_pass(name, one, window)?
				},
				LocalStep::Summary => return Ok(None),
			};
			if committed.is_some() {
				return Ok(committed);
			}
		}
		Ok(None)
	}

	fn compact_core_pass(
		&mut self,
		action: &'static str,
		options: pi_agent::compaction::CompactionOptions,
		window: usize,
	) -> Result<Option<Value>> {
		if !self.store.enabled() {
			// Ephemeral run: compact the in-memory model context directly. The
			// host-visible wire transcript is display state and stays intact —
			// there is no journal to re-derive it from.
			let messages = self.in_memory_messages.clone().unwrap_or_default();
			if messages.is_empty() {
				return Ok(None);
			}
			let (compacted, outcome) =
				pi_agent::compaction::Compactor::compact_outcome_with_options(
					&messages, window, &options,
				);
			if outcome.report.is_none() && outcome.rewritten_indices.is_empty() {
				return Ok(None);
			}
			let messages_removed = outcome.report.as_ref().map_or(0, |report| report.kept_from);
			let tokens_before = messages
				.iter()
				.map(pi_agent::Tokenizer::count_message)
				.sum::<usize>();
			self.in_memory_messages = Some(compacted);
			self.history_messages = None;
			return Ok(Some(json!({
				"method": action,
				"messagesRemoved": messages_removed,
				"rewrittenToolResults": outcome.rewritten_indices.len(),
				"tokensBefore": tokens_before,
			})));
		}

		let entries: Vec<MessageEntry> =
			self.store.branch_messages().into_iter().cloned().collect();
		if entries.is_empty() {
			return Ok(None);
		}
		let replayable = session::replayable_message_entries(&entries);
		let messages = runtime::history_messages_from_entries(&entries)
			.map_err(|error| Error::new(error.to_string()))?;
		let (compacted, outcome) =
			pi_agent::compaction::Compactor::compact_outcome_with_options(
				&messages, window, &options,
			);
		let kept_from = outcome.report.as_ref().map_or(0, |report| report.kept_from);
		if outcome.report.is_none() && outcome.rewritten_indices.is_empty() {
			return Ok(None);
		}
		let leading_system = compacted
			.iter()
			.take_while(|message| message.role == pi_agent::state::Role::System)
			.count();
		// The prune notice is a user turn, so `leading_system` no longer covers
		// the synthetic prefix. Start the retained suffix at `kept_at` (after the
		// notice) so rewrites line up with the original kept tail; an
		// under-budget prune has no report and starts at the first message.
		let suffix_at = outcome.report.as_ref().map_or(leading_system, |report| report.kept_at);
		let compacted_suffix = &compacted[suffix_at.min(compacted.len())..];
		let original_suffix = &messages[kept_from.min(messages.len())..];
		let kept: Vec<String> = replayable
			.get(kept_from..)
			.unwrap_or_default()
			.iter()
			.map(|entry| entry.id.clone())
			.collect();
		let mut rewrites = std::collections::BTreeMap::new();
		for (index, (before, after)) in
			original_suffix.iter().zip(compacted_suffix.iter()).enumerate()
		{
			if before.content == after.content && before.parts.len() == after.parts.len() {
				continue;
			}
			if let Some(entry) = replayable.get(kept_from + index)
				&& !entry.id.is_empty()
			{
				rewrites.insert(entry.id.clone(), after.content.clone());
			}
		}
		let rewritten = rewrites.len();
		// Runtime-only prefix: the user notice (leading system messages are
		// re-injected by the next run and must not be duplicated here).
		let synthetic: Vec<Value> = compacted[..suffix_at.min(compacted.len())]
			.iter()
			.filter(|message| message.role != pi_agent::state::Role::System)
			.filter_map(|message| serde_json::to_value(message).ok())
			.collect();
		let tokens_before = messages
			.iter()
			.map(pi_agent::Tokenizer::count_message)
			.sum::<usize>();
		let entry = SessionEntry {
			kind: "custom_message".to_string(),
			id: format!("entry-{}", output::session_id()),
			parent_id: self.store.leaf_id().map(str::to_string),
			timestamp: output::iso8601(SystemTime::now()),
			extra: json!({
				"customType": "compaction",
				"content": format!("{kept_from} earlier message(s) compacted ({action}) to fit the context limit"),
				"display": false,
				"attribution": "agent",
				"details": {
					"method": action,
					"tokensBefore": tokens_before,
					"messagesRemoved": kept_from,
					"rewrittenToolResults": rewritten,
				},
			}),
		};
		let projection = crate::durable_session::StoredProjection {
			kept,
			synthetic,
			anchor: None,
			rewrites,
			preserve_branch: false,
		};
		let first_kept = self
			.store
			.compact_session(entry, projection)
			.map_err(|error| Error::new(format!("cannot persist compaction: {error}")))?;
		// The journal now heads a compacted branch: drop the cached request
		// history and re-derive the turn view plus the wire mirror from the log.
		self.history_messages = None;
		self.refresh_history_from_store();
		self.messages = branch_wire_messages(&self.store);
		self.pending_wire = None;
		self.checkpoint_host = CheckpointHost::new();
		self.checkpoint_host.rehydrate(&self.store);
		Ok(Some(json!({
			"method": action,
			"firstKeptEntryId": first_kept,
			"messagesRemoved": kept_from,
			"rewrittenToolResults": rewritten,
			"tokensBefore": tokens_before,
		})))
	}

	/// Current model route in wire terms: `(base id, provider, api)`. `api`
	/// is omitted when the connection declares an empty dialect.
	fn active_model_route(&self) -> Option<(String, String, Option<String>)> {
		let object = self.model_object()?;
		let base = object.get("id")?.as_str()?.to_string();
		let provider = object.get("provider")?.as_str()?.to_string();
		let api = object
			.get("api")
			.and_then(Value::as_str)
			.filter(|api| !api.is_empty())
			.map(str::to_string);
		Some((base, provider, api))
	}

	/// Snapcompact local pass.
	///
	/// Vision-capable models archive the old prefix as bounded PNG frames in a
	/// user anchor while recent messages stay text. Non-vision models, empty
	/// histories, rendering failures, and archives whose image bill does not
	/// beat the text bill fall through to the next configured local method
	/// (`shake`/`soft`); when none commits, the caller runs the summary.
	fn compact_snapcompact_pass(
		&mut self,
		options: &pi_agent::compaction::CompactionOptions,
	) -> Result<Option<Value>> {
		let Some((base, provider, api)) = self.active_model_route() else {
			return Ok(None);
		};
		let vision = self.catalog.supports_images(&provider, &base);
		let shape = pi_agent::snapcompact::resolve_shape(
			api.as_deref(),
			Some(base.as_str()),
			Some(self.config.snapcompact.shape()),
		);
		let max_frames = pi_agent::snapcompact::provider_frame_budget(Some(provider.as_str()));

		if !self.store.enabled() {
			let messages = self.in_memory_messages.clone().unwrap_or_default();
			let Some(archive) =
				build_snapcompact_archive(&messages, options, &shape, vision, max_frames)
			else {
				return Ok(None);
			};
			let tokens_before = messages
				.iter()
				.map(pi_agent::Tokenizer::count_message)
				.sum::<usize>();
			let mut rebuilt = messages[..archive.leading_system].to_vec();
			rebuilt.push(archive.anchor);
			rebuilt.extend_from_slice(&messages[archive.start..]);
			self.in_memory_messages = Some(rebuilt);
			self.history_messages = None;
			return Ok(Some(json!({
				"method": "snapcompact",
				"frames": archive.frames,
				"archivedChars": archive.archived_chars,
				"truncatedChars": archive.truncated_chars,
				"bytes": archive.bytes,
				"savedTokens": archive
					.text_tokens
					.saturating_sub(archive.image_tokens.saturating_add(archive.caption_tokens)),
				"messagesRemoved": archive.start.saturating_sub(archive.leading_system),
				"tokensBefore": tokens_before,
			})));
		}

		// Re-compact the conversation the next request would actually send: a
		// prior snapcompact projection already hides the pre-anchor rows. Using
		// raw branch rows here would resurrect that compacted history and make
		// `/context` disagree with what compaction just archived.
		let projection = self.store.projection().cloned();
		let messages = self.context_messages();
		if messages.is_empty() {
			return Ok(None);
		}
		let prior = latest_snapcompact_preserve(&self.store);
		let Some(archive) = build_snapcompact_archive_with_prior(
			&messages,
			options,
			&shape,
			vision,
			max_frames,
			prior.as_ref(),
		) else {
			return Ok(None);
		};
		let kept = snapcompact_kept_ids(projection.as_ref(), archive.start)
			.unwrap_or_else(|| {
				let entries: Vec<MessageEntry> =
					self.store.branch_messages().into_iter().cloned().collect();
				let replayable = session::replayable_message_entries(&entries);
				replayable
					.get(archive.start.min(replayable.len())..)
					.unwrap_or_default()
					.iter()
					.map(|entry| entry.id.clone())
					.collect()
			});
		let messages_removed = archive.start.saturating_sub(archive.leading_system);
		let tokens_before = messages
			.iter()
			.map(pi_agent::Tokenizer::count_message)
			.sum::<usize>();
		let entry = SessionEntry {
			kind: "custom_message".to_string(),
			id: format!("entry-{}", output::session_id()),
			parent_id: self.store.leaf_id().map(str::to_string),
			timestamp: output::iso8601(SystemTime::now()),
			extra: json!({
				"customType": "compaction",
				"content": format!(
					"{messages_removed} earlier message(s) archived to {} image frame(s) (snapcompact)",
					archive.frames
				),
				"display": false,
				"attribution": "agent",
				"details": {
					"method": "snapcompact",
					"tokensBefore": tokens_before,
					"messagesRemoved": messages_removed,
					"frames": archive.frames,
					"archivedChars": archive.archived_chars,
					"truncatedChars": archive.truncated_chars,
					"imageTokens": archive.image_tokens,
				},
				"preserveData": { "snapcompact": archive.preserve },
			}),
		};
		let synthetic = vec![
			serde_json::to_value(&archive.anchor)
				.map_err(|error| Error::new(format!("cannot encode snapcompact anchor: {error}")))?,
		];
		let projection = crate::durable_session::StoredProjection {
			kept,
			synthetic,
			anchor: None,
			rewrites: std::collections::BTreeMap::new(),
			preserve_branch: false,
		};
		let first_kept = self
			.store
			.compact_session(entry, projection)
			.map_err(|error| Error::new(format!("cannot persist compaction: {error}")))?;
		self.history_messages = None;
		self.refresh_history_from_store();
		self.messages = branch_wire_messages(&self.store);
		self.pending_wire = None;
		self.checkpoint_host = CheckpointHost::new();
		self.checkpoint_host.rehydrate(&self.store);
		Ok(Some(json!({
			"method": "snapcompact",
			"firstKeptEntryId": first_kept,
			"frames": archive.frames,
			"archivedChars": archive.archived_chars,
			"truncatedChars": archive.truncated_chars,
			"bytes": archive.bytes,
			"savedTokens": archive
				.text_tokens
				.saturating_sub(archive.image_tokens.saturating_add(archive.caption_tokens)),
			"messagesRemoved": messages_removed,
			"tokensBefore": tokens_before,
		})))
	}

	/// `compact`: replace the live context with a model-written summary.
	pub fn compact(&mut self, custom: Option<String>) -> Result<Value> {
		self.compact_summary(custom, false, None)
	}

	/// [`Self::compact`] between provider attempts of the live turn: the failed
	/// stream is over, but `is_streaming` stays set until `finish_turn`, so the
	/// interactive guard must not reject the overflow recovery.
	///
	/// `cancellation` is the live turn's token, so an `abort` reaches the summary
	/// provider request instead of waiting for the provider timeout.
	pub(crate) fn compact_between_attempts(
		&mut self,
		custom: Option<String>,
		cancellation: Option<CancellationToken>,
	) -> Result<Value> {
		self.compact_summary(custom, true, cancellation)
	}

	/// Build the summary request, folding an overflowed history down to a size
	/// that request can carry before spending the call.
	fn compact_summary_inner(
		&mut self,
		custom: Option<&str>,
		mid_turn: bool,
		cancellation: Option<CancellationToken>,
	) -> Result<String> {
		// A recovery summary must fit the window it is recovering from: cap its
		// own request well below the limit so it cannot fail the same way.
		let ceiling = mid_turn
			.then(|| {
				self.context_limit()
					.map(|window| window.saturating_mul(SUMMARY_TARGET_PERCENT) / 100)
			})
			.flatten();
		let history = match ceiling {
			Some(ceiling) => Some(self.shrink_history_for_summary(ceiling, cancellation.clone())?),
			None => None,
		};
		self.summarize_with(compaction_prompt(custom), cancellation, history)
	}

	fn compact_summary(
		&mut self,
		custom: Option<String>,
		mid_turn: bool,
		cancellation: Option<CancellationToken>,
	) -> Result<Value> {
		if self.is_streaming && !mid_turn {
			return Err(Error::new("Cannot compact while a response is streaming"));
		}
		if self.is_compacting {
			return Err(Error::new("Compaction already in progress"));
		}
		self.is_compacting = true;
		let result = self.compact_summary_inner(custom.as_deref(), mid_turn, cancellation);
		self.is_compacting = false;
		let summary = result?;
		// Upstream `prepareCompaction`: prompt-side occupancy of the newest
		// reported request; 0 only when the branch never reported usage.
		let tokens_before = self
			.store
			.latest_context_tokens()
			.or_else(|| self.in_memory_context_tokens())
			.unwrap_or(0);
		let messages_removed = self.messages.len();
		let mut summary_message = runtime::user_message_from_parts(&summary, &[])
			.map_err(|err| Error::new(err.to_string()))?;
		summary_message.custom_type = Some("compaction".to_string());

		let mut first_kept = String::new();
		if self.store.enabled() {
			let entry = SessionEntry {
				kind: "custom_message".to_string(),
				id: format!("entry-{}", output::session_id()),
				parent_id: self.store.leaf_id().map(str::to_string),
				timestamp: output::iso8601(SystemTime::now()),
				extra: json!({
					"customType": "compaction",
					"content": summary,
					"display": false,
					"attribution": "agent",
					"details": {
						"method": "summary",
						"summary": summary.clone(),
						"tokensBefore": tokens_before,
						"messagesRemoved": messages_removed,
					},
				}),
			};
			let synthetic_val = serde_json::to_value(&summary_message)
				.map_err(|err| Error::new(err.to_string()))?;
			let projection = crate::durable_session::StoredProjection {
				kept: Vec::new(),
				synthetic: vec![synthetic_val],
				anchor: None,
				rewrites: Default::default(),
				preserve_branch: false,
			};
			first_kept = self
				.store
				.compact_session(entry, projection)
				.map_err(|err| Error::new(format!("cannot persist compaction: {err}")))?;
		}

		if self.store.enabled() {
			self.history_messages = Some(vec![summary_message.clone()]);
		} else {
			// No-session mode sends `in_memory_messages`, not `history_messages`;
			// the compacted summary must replace the pre-compaction history or
			// the next turn still sends it.
			self.history_messages = None;
			self.in_memory_messages = Some(vec![summary_message.clone()]);
		}
		self.messages = vec![json!({
			"role": "user",
			"content": [{ "type": "text", "text": summary }],
			"timestamp": now_ms(),
		})];
		self.pending_wire = None;
		self.last_assistant_text = None;

		Ok(json!({
			"summary": summary,
			"firstKeptEntryId": first_kept,
			"tokensBefore": tokens_before,
		}))
	}

	/// `handoff`: summarize, then continue in a fresh session that starts from
	/// the summary. Returns the new session path when one was persisted.
	pub fn handoff(&mut self, custom: Option<String>) -> Result<Option<String>> {
		if self.is_streaming {
			return Err(Error::new("Cannot hand off while a response is in progress"));
		}
		if self.is_compacting {
			return Err(Error::new("Compaction already in progress"));
		}
		self.is_compacting = true;
		let result = self.summarize(handoff_prompt(custom.as_deref()));
		self.is_compacting = false;
		let summary = result?;
		self.new_session(None)?;
		let summary_message = runtime::user_message_from_parts(&summary, &[])
			.map_err(|err| Error::new(err.to_string()))?;
		if self.store.enabled() {
			self.history_messages = Some(vec![summary_message]);
		} else {
			// No-session mode sends `in_memory_messages`, not `history_messages`;
			// the compacted summary must replace the pre-compaction history or
			// the next turn still sends it.
			self.history_messages = None;
			self.in_memory_messages = Some(vec![summary_message]);
		}
		self.messages = vec![json!({
			"role": "user",
			"content": [{ "type": "text", "text": summary }],
			"timestamp": now_ms(),
		})];
		self.pending_wire = None;
		self.last_assistant_text = None;
		Ok(self.store.file().map(|path| path.display().to_string()))
	}

	/// `export_html`: write a standalone HTML transcript.
	pub fn export_html(&self, output_path: Option<&str>) -> Result<String> {
		if !self.store.enabled() {
			if let Some(reason) = self.store.corrupt_reason() {
				return Err(Error::new(format!("cannot export corrupt session: {reason}")));
			}
		}
		let path = match output_path {
			Some(path) => PathBuf::from(path),
			None => match self.store.file() {
				Some(file) => file.with_extension("html"),
				None => self.cwd.join(format!("arag-session-{}.html", self.session_id())),
			},
		};
		let html = render_html(self);
		if let Some(parent) = path.parent() {
			if !parent.as_os_str().is_empty() {
				std::fs::create_dir_all(parent).map_err(|err| {
					Error::new(format!("cannot create {}: {err}", parent.display()))
				})?;
			}
		}
		std::fs::write(&path, html)
			.map_err(|err| Error::new(format!("cannot write {}: {err}", path.display())))?;
		Ok(path.display().to_string())
	}
}

fn now_ms() -> u64 {
	SystemTime::now()
		.duration_since(SystemTime::UNIX_EPOCH)
		.unwrap_or_default()
		.as_millis() as u64
}

/// Latest non-empty assistant text on a wire mirror. The mirror follows the
/// retained branch after a cut, so a rewound run's abandoned answer never wins.
fn wire_last_assistant_text(messages: &[Value]) -> Option<String> {
	messages
		.iter()
		.rev()
		.filter(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
		.find_map(wire_assistant_text)
}

/// Assistant text of one serialized message: a plain string, or the `text`
/// parts joined the way `pi_agent` joins them when it rebuilds `content`.
fn wire_assistant_text(message: &Value) -> Option<String> {
	let text = match message.get("content")? {
		Value::String(text) => text.clone(),
		Value::Array(parts) => parts
			.iter()
			.filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
			.filter_map(|part| part.get("text").and_then(Value::as_str))
			.collect::<Vec<_>>()
			.join("\n"),
		_ => return None,
	};
	(!text.is_empty()).then_some(text)
}

/// Wire counterpart of the no-session retained-branch cut: truncate the
/// serialized mirror after the checkpoint batch's tool results, matching the
/// persisted branch's view. The summary/report stay loop-only context, exactly
/// like the persisted branch's custom entries, which [`branch_wire_messages`]
/// also omits. A mirror without the anchor is left intact rather than wiped by
/// the zero fallback.
fn apply_in_memory_rewind_wire(messages: &mut Vec<Value>, rewind: &pi_agent::InMemoryRewind) {
	let Some(id) = rewind.checkpoint_tool_call_id.as_deref() else {
		return;
	};
	let Some(assistant) = messages.iter().position(|message| {
		message.get("role").and_then(Value::as_str) == Some("assistant")
			&& message.get("content").and_then(Value::as_array).is_some_and(|parts| {
				parts.iter().any(|part| {
					part.get("type").and_then(Value::as_str) == Some("toolCall")
						&& part.get("id").and_then(Value::as_str) == Some(id)
				})
			})
	}) else {
		// The loop still cuts; a mirror without the anchor must not be wiped by
		// the zero fallback.
		return;
	};
	let call_ids: std::collections::HashSet<&str> = messages[assistant]
		.get("content")
		.and_then(Value::as_array)
		.into_iter()
		.flatten()
		.filter(|part| part.get("type").and_then(Value::as_str) == Some("toolCall"))
		.filter_map(|part| part.get("id").and_then(Value::as_str))
		.collect();
	let mut end = assistant + 1;
	while let Some(message) = messages.get(end) {
		let is_result = message.get("role").and_then(Value::as_str) == Some("toolResult");
		let in_batch = message
			.get("toolCallId")
			.and_then(Value::as_str)
			.is_some_and(|id| call_ids.contains(id));
		if !is_result || !in_batch {
			break;
		}
		end += 1;
	}
	messages.truncate(end);
}

/// Wire mirror of the messages on the store's active branch.
///
/// `messages()` returns every entry on the file; when the log carries a
/// `branch_summary` the visible conversation is only the selected path, so the
/// mirror has to follow the same entries `history()` was rebuilt from.
fn branch_wire_messages(store: &SessionStore) -> Vec<Value> {
	if !store.has_branch_context() {
		return store
			.messages()
			.iter()
			.filter_map(|entry| serde_json::to_value(&entry.message).ok())
			.collect();
	}
	store
		.branch_messages()
		.into_iter()
		.filter_map(|entry| serde_json::to_value(&entry.message).ok())
		.collect()
}

/// Provider-facing text for one recorded bash execution
/// (`bashExecutionToText`). Shared verbatim between the stored message and the
/// model-boundary replay so the two can never disagree.
fn bash_execution_text(
	command: &str,
	output: &str,
	exit_code: Option<i32>,
	cancelled: bool,
	truncated: bool,
) -> String {
	let mut text = format!("Ran `{command}`\n");
	if output.is_empty() {
		text.push_str("(no output)");
	} else {
		text.push_str("```\n");
		text.push_str(output);
		text.push_str("\n```");
	}
	if cancelled {
		text.push_str("\n\n(command cancelled)");
	} else if let Some(code) = exit_code.filter(|code| *code != 0) {
		text.push_str(&format!("\n\nCommand exited with code {code}"));
	}
	if truncated {
		text.push_str("\n\n(output truncated)");
	}
	text
}

/// Flat branch/entry tree for `get_session_tree` over the durable journal.
fn session_tree_from_store(store: &SessionStore) -> Value {
	use std::collections::{HashMap, HashSet};

	let entries = store.entries();
	let messages: HashMap<&str, &MessageEntry> = store
		.messages()
		.iter()
		.map(|message| (message.id.as_str(), message))
		.collect();
	let leaf = store.leaf_id().map(str::to_string);

	let mut parent_of: HashMap<&str, &str> = HashMap::new();
	let mut child_counts: HashMap<&str, usize> = HashMap::new();
	for entry in entries {
		let Some(parent) = entry
			.parent_id
			.as_deref()
			.filter(|parent| !parent.is_empty())
		else {
			continue;
		};
		parent_of.insert(entry.id.as_str(), parent);
		*child_counts.entry(parent).or_default() += 1;
	}

	// Active path from the store leaf, never journal order: abandoned tails
	// stay visible as off-branch nodes.
	let mut active_path: HashSet<&str> = HashSet::new();
	let mut cursor = leaf.as_deref();
	while let Some(id) = cursor {
		if !active_path.insert(id) {
			break;
		}
		cursor = parent_of.get(id).copied();
	}

	// `label` entries are the only source of user labels; a later entry for the
	// same target replaces it and a null label clears it (upstream index rule).
	let mut labels: HashMap<&str, &str> = HashMap::new();
	for entry in entries.iter().filter(|entry| entry.kind == "label") {
		let Some(target) = entry.extra.get("targetId").and_then(Value::as_str) else {
			continue;
		};
		match entry
			.extra
			.get("label")
			.and_then(Value::as_str)
			.filter(|label| !label.is_empty())
		{
			Some(label) => {
				labels.insert(target, label);
			},
			None => {
				labels.remove(target);
			},
		}
	}

	let mut branch_cache: HashMap<String, String> = HashMap::new();
	let nodes: Vec<Value> = entries
		.iter()
		.map(|entry| {
			let (role, mut preview) = match messages.get(entry.id.as_str()) {
				Some(message) => (Some(message.message.role.clone()), message.message.content.text()),
				None => (None, String::new()),
			};
			if preview.trim().is_empty() {
				preview = entry_preview(entry);
			}
			let is_active_leaf = leaf.as_deref() == Some(entry.id.as_str());
			json!({
				"id": entry.id,
				"parentId": entry.parent_id,
				"kind": entry.kind,
				"role": role,
				"branch": branch_key(
					entry.id.as_str(),
					&parent_of,
					&child_counts,
					&mut branch_cache,
				),
				"label": labels.get(entry.id.as_str()).copied().unwrap_or(""),
				"preview": preview_text(&preview),
				"timestamp": crate::foreign_session::parse_iso_timestamp_ms(&entry.timestamp),
				"active": is_active_leaf,
				"isActiveLeaf": is_active_leaf,
				"isOnActiveBranch": active_path.contains(entry.id.as_str()),
				"childCount": child_counts.get(entry.id.as_str()).copied().unwrap_or(0),
			})
		})
		.collect();
	json!({ "activeLeafId": leaf, "entries": nodes })
}

/// No-session fallback: the in-memory conversation is linear, so every row is
/// on the active branch and the last row is the leaf.
fn session_tree_from_memory(messages: &[Message]) -> Value {
	let last = messages.len().checked_sub(1);
	let nodes: Vec<Value> = messages
		.iter()
		.enumerate()
		.map(|(index, message)| {
			let role = match message.role {
				pi_agent::state::Role::System => "system",
				pi_agent::state::Role::User => "user",
				pi_agent::state::Role::Assistant => "assistant",
				pi_agent::state::Role::Tool => "toolResult",
				pi_agent::state::Role::Developer => "developer",
			};
			let text = if message.content.trim().is_empty() {
				message
					.parts
					.iter()
					.filter_map(|part| match part {
						AgentContentPart::Text { text } => Some(text.as_str()),
						_ => None,
					})
					.collect::<Vec<_>>()
					.join("\n")
			} else {
				message.content.clone()
			};
			let is_active_leaf = last == Some(index);
			json!({
				"id": format!("memory-{index}"),
				"parentId": index.checked_sub(1).map(|parent| format!("memory-{parent}")),
				"kind": "message",
				"role": role,
				"branch": "memory",
				"label": "",
				"preview": preview_text(&text),
				"timestamp": Value::Null,
				"active": is_active_leaf,
				"isActiveLeaf": is_active_leaf,
				"isOnActiveBranch": true,
				"childCount": usize::from(index < messages.len().saturating_sub(1)),
			})
		})
		.collect();
	json!({
		"activeLeafId": last.map(|index| format!("memory-{index}")),
		"entries": nodes,
	})
}

/// Stable branch grouping: the nearest ancestor (self included) that starts a
/// lane — a root, or the first child of a fork. Linear continuations inherit
/// their lane head instead of inventing a new branch per message.
fn branch_key(
	id: &str,
	parent_of: &std::collections::HashMap<&str, &str>,
	child_counts: &std::collections::HashMap<&str, usize>,
	cache: &mut std::collections::HashMap<String, String>,
) -> String {
	let mut path = Vec::new();
	let mut seen = std::collections::HashSet::new();
	let mut cursor = id;
	let key = loop {
		if let Some(cached) = cache.get(cursor) {
			break cached.clone();
		}
		if !seen.insert(cursor) {
			break cursor.to_string();
		}
		path.push(cursor.to_string());
		let Some(parent) = parent_of.get(cursor).copied() else {
			break cursor.to_string();
		};
		if child_counts.get(parent).copied().unwrap_or(0) != 1 {
			break cursor.to_string();
		}
		cursor = parent;
	};
	for node in path {
		cache.insert(node, key.clone());
	}
	key
}

/// Preview text for a non-message journal entry, from its real field only.
fn entry_preview(entry: &SessionEntry) -> String {
	let extra = &entry.extra;
	let value = match entry.kind.as_str() {
		"branch_summary" => extra.get("summary"),
		"custom_message" => extra.get("content"),
		"compaction" => extra.get("summary").or_else(|| extra.get("shortSummary")),
		"custom" => extra.get("customType"),
		"model_change" => extra.get("model"),
		"thinking_level_change" => extra.get("thinkingLevel"),
		"title_change" => extra.get("title"),
		"mode_change" => extra.get("mode"),
		"label" => extra.get("label").or_else(|| extra.get("targetId")),
		_ => None,
	};
	value.map(preview_json_text).unwrap_or_default()
}

fn preview_json_text(value: &Value) -> String {
	if let Some(text) = value.as_str() {
		return text.to_string();
	}
	if let Some(parts) = value.as_array() {
		return parts
			.iter()
			.filter_map(|part| part.get("text").and_then(Value::as_str))
			.collect::<Vec<_>>()
			.join("\n");
	}
	if value.is_null() {
		String::new()
	} else {
		value.to_string()
	}
}

fn mcp_transport(config: &pi_agent::mcp::MCPServerConfig) -> &'static str {
	match config {
		pi_agent::mcp::MCPServerConfig::Stdio(_) => "stdio",
		pi_agent::mcp::MCPServerConfig::Http(_) => "http",
		pi_agent::mcp::MCPServerConfig::Sse(_) => "sse",
	}
}

fn mcp_target(config: &pi_agent::mcp::MCPServerConfig) -> String {
	match config {
		pi_agent::mcp::MCPServerConfig::Stdio(stdio) => {
			if stdio.args.is_empty() {
				stdio.command.clone()
			} else {
				format!("{} {}", stdio.command, stdio.args.join(" "))
			}
		},
		pi_agent::mcp::MCPServerConfig::Http(http) => http.url.clone(),
		pi_agent::mcp::MCPServerConfig::Sse(sse) => sse.url.clone(),
	}
}

fn mcp_auth_type(config: &pi_agent::mcp::MCPServerConfig) -> &'static str {
	fn from_parts(
		auth: Option<&Value>,
		oauth: Option<&Value>,
		headers: &std::collections::HashMap<String, String>,
	) -> &'static str {
		if oauth.is_some() {
			return "oauth";
		}
		match auth.and_then(|auth| auth.get("type")).and_then(Value::as_str) {
			Some(kind) if kind.eq_ignore_ascii_case("oauth") => "oauth",
			Some(kind) if kind.eq_ignore_ascii_case("bearer") => "bearer",
			Some(kind) if kind.eq_ignore_ascii_case("apikey") => "apiKey",
			Some(_) => "other",
			None if headers.keys().any(|name| name.eq_ignore_ascii_case("authorization")) => {
				"bearer"
			},
			None => "none",
		}
	}
	match config {
		pi_agent::mcp::MCPServerConfig::Stdio(_) => "none",
		pi_agent::mcp::MCPServerConfig::Http(http) => {
			from_parts(http.auth.as_ref(), http.oauth.as_ref(), &http.headers)
		},
		pi_agent::mcp::MCPServerConfig::Sse(sse) => {
			from_parts(sse.auth.as_ref(), sse.oauth.as_ref(), &sse.headers)
		},
	}
}

fn preview_text(text: &str) -> String {
	let text = text.trim();
	let mut chars = text.chars();
	let preview: String = chars.by_ref().take(200).collect();
	if chars.next().is_some() {
		format!("{preview}…")
	} else {
		preview
	}
}

fn compaction_prompt(custom: Option<&str>) -> String {
	let mut prompt = String::from(
		"Provide a thorough summary of the conversation above for continuing work in a fresh \
		 context. Focus on goals, decisions, files changed, and remaining tasks. Use plain \
		 prose, no preamble.",
	);
	if let Some(custom) = custom.map(str::trim).filter(|custom| !custom.is_empty()) {
		prompt.push_str("\n\nAdditional focus: ");
		prompt.push_str(custom);
	}
	prompt
}

fn handoff_prompt(custom: Option<&str>) -> String {
	let mut prompt = String::from(
		"Write a handoff document for a fresh session. Cover the current goal, what has been \
		 done, what is left, key constraints and open questions. Use plain prose, no preamble.",
	);
	if let Some(custom) = custom.map(str::trim).filter(|custom| !custom.is_empty()) {
		prompt.push_str("\n\nAdditional focus: ");
		prompt.push_str(custom);
	}
	prompt
}

fn html_escape(text: &str) -> String {
	text.replace('&', "&amp;")
		.replace('<', "&lt;")
		.replace('>', "&gt;")
		.replace('"', "&quot;")
}

fn render_html(session: &RpcSession) -> String {
	let mut body = String::new();
	for message in session.wire_messages() {
		let role = message.get("role").and_then(Value::as_str).unwrap_or("unknown");
		let mut text = String::new();
		match message.get("content") {
			Some(Value::String(value)) => text.push_str(value),
			Some(Value::Array(parts)) => {
				for part in parts {
					if let Some(chunk) = part.get("text").and_then(Value::as_str) {
						text.push_str(chunk);
					}
					if let Some(call) = part.get("input") {
						text.push_str(&format!("\n[tool call] {call}"));
					}
				}
			},
			_ => {},
		}
		body.push_str(&format!(
			"<article class=\"{role}\"><h2>{role}</h2><pre>{}</pre></article>\n",
			html_escape(&text)
		));
	}
	let title = html_escape(session.session_name.as_deref().unwrap_or("Aragent session"));
	format!(
		"<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>{title}</title>\
		 <style>body{{font-family:system-ui,sans-serif;max-width:52rem;margin:2rem auto;padding:0 1rem;}}\
		 article{{border-top:1px solid #ddd;padding:1rem 0}}pre{{white-space:pre-wrap}}\
		 .user h2{{color:#0b6}}.assistant h2{{color:#06c}}</style></head><body>\
		 <h1>{title}</h1>\n{body}</body></html>\n"
	)
}

fn is_loopback_router_provider(_provider: &str, base_url: &str) -> bool {
	let Ok(url) = reqwest::Url::parse(base_url) else {
		return false;
	};
	matches!(url.scheme(), "http" | "https")
		&& matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "::1" | "[::1]"))
}

fn fetch_loopback_provider_models(base_url: &str, api_key: Option<&str>) -> Vec<String> {
	let endpoint = format!("{}/models", base_url.trim_end_matches('/'));
	let api_key = api_key.map(str::to_string);
	let handle = std::thread::spawn(move || -> Vec<String> {
		let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
			return Vec::new();
		};
		rt.block_on(async move {
			let Ok(client) = pi_agent::http_client_builder()
				.no_proxy()
				.timeout(Duration::from_millis(1500))
				.build()
			else {
				return Vec::new();
			};
			let mut req = client.get(&endpoint);
			if let Some(key) = api_key.as_deref().filter(|k| !k.is_empty()) {
				req = req.bearer_auth(key);
			}
			let Ok(resp) = req.send().await else {
				return Vec::new();
			};
			if !resp.status().is_success() {
				return Vec::new();
			}
			let Ok(body) = resp.json::<Value>().await else {
				return Vec::new();
			};
			let mut ids: Vec<String> = body
				.get("data")
				.and_then(Value::as_array)
				.into_iter()
				.flatten()
				.filter_map(|item| item.get("id").and_then(Value::as_str))
				.map(str::trim)
				.filter(|id| !id.is_empty())
				.map(str::to_string)
				.collect();
			ids.sort();
			ids.dedup();
			ids
		})
	});
	handle.join().unwrap_or_default()
}

#[cfg(test)]
mod tests {
	use super::*;
	struct NoopRunner;

	impl AgentRunner for NoopRunner {
		fn run(&self, _request: &RunRequest) -> Result<crate::agent::EventStream> {
			Err(Error::new("test runner never streams"))
		}
	}

	struct NoopObserver;

	impl SubagentObserver for NoopObserver {
		fn observe(&self, _event: &pi_agent::supervisor::SubagentEvent) {}
	}

	struct NoopResolver;

	impl crate::rpc::auth::CredentialResolver for NoopResolver {
		fn api_key(
			&self,
			_provider: &str,
			_session_id: Option<&str>,
			_cancel: &crate::auth::http::Cancel,
		) -> std::result::Result<Option<String>, crate::auth::error::AuthError> {
			Ok(None)
		}

		fn peek_api_key(
			&self,
			_provider: &str,
		) -> std::result::Result<Option<String>, crate::auth::error::AuthError> {
			Ok(None)
		}
	}

	struct NullSink;

	impl FrameSink for NullSink {
		fn send(&self, _frame: Value) {}
	}

	/// `--no-session` session: every turn lives in the in-memory mirror only.
	fn no_session() -> RpcSession {
		let mut config = Config::default();
		config.checkpoint.enabled = Some(true);
		no_session_with_config(config)
	}

	fn no_session_with_config(config: Config) -> RpcSession {
		let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
		let cwd = std::env::temp_dir();
		RpcSession::open(
			RpcLaunch {
				runner: Arc::new(NoopRunner),
				config,
				cwd: cwd.clone(),
				prompts: Prompts::default(),
				skill_snapshot: SkillSnapshot::new(),
				skill_options: LoadOptions::new(cwd.clone()),
				catalog: Arc::new(Catalog::default()),
				agent_db: cwd.join("agent.db"),
				approval_mode: ApprovalMode::Yolo,
				allow: Vec::new(),
				model: Some("local/mock-model".to_string()),
				provider: Some("local".to_string()),
				api_key: Some("sk-test".to_string()),
				thinking: None,
				restore_model: false,
				prewalk: None,
				plan_yolo: None,
				max_time: None,
				max_turns: 8,
				tools_enabled: true,
				prompt_cache_key: None,
				prompt_cache_key_inherited: false,
				service_tier_explicit: false,
				provider_session_id: None,
				store_options: SessionOptions {
					enabled: false,
					cwd: cwd.clone(),
					model: None,
					provider: None,
					dir: None,
					id: None,
					continue_latest: false,
					parent_session: None,
					no_title: true,
				},
			preopened_store: None,
				steer: None,
			},
			Approvals::new(ApprovalMode::Yolo, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("no-session RPC session")
	}

	fn start_turn(session: &mut RpcSession, text: &str) -> PreparedTurn {
		let input = TurnInput { text: text.to_string(), images: Vec::new(), continuation: false };
		let (_, prepared) = session.prepare_turn(&input).expect("prepare turn");
		prepared
	}

	#[test]
	fn mcp_origin_policy_matches_only_exact_discovered_origin() {
		// A raw origin must never be speculatively mapped: `mcp:a-b:c` is not
		// the origin `(a, b_c)` even though both sanitize to `mcp__a_b_c`.
		let mut approvals = Approvals::new(ApprovalMode::AlwaysAsk, ["mcp:a-b:c".to_string()]);
		approvals.apply_mcp_tool_origin("a", "b_c", "mcp__a_b_c");
		assert!(!approvals.allow.contains("mcp__a_b_c"));
		assert_eq!(
			approvals.decide_tier("mcp__a_b_c", crate::approve::ToolTier::Exec),
			crate::approve::Decision::Ask,
		);

		// Exact discovered origin authorizes only its own registered name.
		approvals.allow.insert("mcp:a:b_c".to_string());
		approvals.apply_mcp_tool_origin("a", "b_c", "mcp__a_b_c");
		assert!(approvals.allow.contains("mcp__a_b_c"));
		assert_eq!(
			approvals.decide_tier("mcp__a_b_c", crate::approve::ToolTier::Exec),
			crate::approve::Decision::Auto,
		);
	}

	#[test]
	fn mcp_origin_keeps_colons_in_tool_names_for_deny_and_prompt() {
		let mut approvals = Approvals::new(ApprovalMode::Yolo, Vec::new());
		approvals.deny.insert("mcp:server:foo:bar".to_string());
		approvals.prompt.insert("mcp:server:baz:qux".to_string());
		approvals.allow.insert("mcp:server:allow:me".to_string());

		approvals.apply_mcp_tool_origin("server", "foo:bar", "mcp__server_foo_bar");
		approvals.apply_mcp_tool_origin("server", "baz:qux", "mcp__server_baz_qux");
		approvals.apply_mcp_tool_origin("server", "allow:me", "mcp__server_allow_me");

		assert!(approvals.deny.contains("mcp__server_foo_bar"));
		assert!(approvals.prompt.contains("mcp__server_baz_qux"));
		assert!(approvals.allow.contains("mcp__server_allow_me"));
		assert_eq!(
			approvals.decide_tier("mcp__server_foo_bar", crate::approve::ToolTier::Exec),
			crate::approve::Decision::Ask,
		);
	}

	#[test]
	fn session_keeps_raw_mcp_policy_origins_untranslated() {
		let mut config = Config::default();
		config.checkpoint.enabled = Some(true);
		config.tools_allow.push("mcp:a-b:c".to_string());
		config.tools_deny.push("mcp:server:foo:bar".to_string());
		let session = no_session_with_config(config);
		assert!(session.approvals.allow.contains("mcp:a-b:c"));
		assert!(session.approvals.deny.contains("mcp:server:foo:bar"));
		assert!(!session.approvals.allow.contains("mcp__a_b_c"));
		assert!(!session.approvals.deny.contains("mcp__server_foo_bar"));
	}

	#[test]
	fn new_session_resets_the_max_time_clock() {
		let mut session = no_session();
		session.session_started = Instant::now() - Duration::from_secs(3600);
		session.new_session(None).expect("start a fresh session");
		assert!(session.session_started.elapsed() < Duration::from_secs(60));
	}

	/// RPC `fork` clones the persisted branch into a new session and switches
	/// the live view to it; the source session keeps its own history.
	#[tokio::test]
	async fn fork_rpc_clones_history_into_new_session() {
		use pi_agent::DurableBoundary as _;

		let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
		let cwd = std::env::temp_dir();
		let dir = cwd.join(format!(
			"omp-rpc-fork-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("session dir");
		let mut config = Config::default();
		config.checkpoint.enabled = Some(true);
		let mut session = RpcSession::open(
			RpcLaunch {
				runner: Arc::new(NoopRunner),
				config,
				cwd: cwd.clone(),
				prompts: Prompts::default(),
				skill_snapshot: SkillSnapshot::new(),
				skill_options: LoadOptions::new(cwd.clone()),
				catalog: Arc::new(Catalog::default()),
				agent_db: cwd.join("agent.db"),
				approval_mode: ApprovalMode::Yolo,
				allow: Vec::new(),
				model: Some("local/mock-model".to_string()),
				provider: Some("local".to_string()),
				api_key: Some("sk-test".to_string()),
				thinking: None,
				restore_model: false,
				prewalk: None,
				plan_yolo: None,
				max_time: None,
				max_turns: 8,
				tools_enabled: true,
				prompt_cache_key: None,
				prompt_cache_key_inherited: false,
				service_tier_explicit: false,
				provider_session_id: None,
				store_options: SessionOptions {
					enabled: true,
					cwd: cwd.clone(),
					model: None,
					provider: None,
					dir: Some(dir.clone()),
					id: Some("rpc-fork-source".to_string()),
					continue_latest: false,
					parent_session: None,
					no_title: true,
				},
				preopened_store: None,
				steer: None,
			},
			Approvals::new(ApprovalMode::Yolo, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("open session");
		let source_id = session.store.id().to_string();
		assert_eq!(source_id, "rpc-fork-source");

		let mut prepared = start_turn(&mut session, "fork me");
		session
			.store
			.durable_boundary()
			.expect("durable boundary")
			.persist_messages(&[
				pi_agent::Message::user("fork me"),
				pi_agent::Message::assistant("cloned answer"),
			])
			.await
			.expect("persist history");
		session
			.finish_turn(&mut prepared, &TurnOutcome::default())
			.expect("finish turn");

		let forked = session.fork(None, None, Some("Forked title")).expect("fork");
		let new_path = forked["sessionPath"].as_str().expect("forked path").to_string();
		let new_id = forked["sessionId"].as_str().expect("forked id").to_string();
		assert_ne!(new_id, source_id);
		assert_eq!(Path::new(&new_path).parent(), Some(dir.as_path()));
		assert_eq!(
			Path::new(&new_path).file_stem().and_then(|stem| stem.to_str()),
			Some(new_id.as_str())
		);
		assert_eq!(forked["name"], "Forked title");
		assert_eq!(session.session_name.as_deref(), Some("Forked title"));
		assert_eq!(
			session.store.header().and_then(|header| header.title.as_deref()),
			Some("Forked title")
		);
		assert_eq!(session.store.id(), new_id.as_str());
		assert_eq!(
			session.store.header().and_then(|header| header.parent_session.clone()),
			Some(source_id.clone())
		);
		let cloned: Vec<&MessageEntry> = session.store.branch_messages();
		assert_eq!(cloned.len(), 2);
		assert_eq!(cloned[0].message.content.text(), "fork me");
		assert_eq!(cloned[1].message.content.text(), "cloned answer");
		let target_id = cloned[0].id.clone();
		// Make `target_id` upstream of a child branch: branch back to it, then
		// append a sibling turn. The targeted fork must copy only target's path.
		session
			.branch(&target_id)
			.expect("branch back to the fork target");
		let sibling = MessageEntry::new(
			format!("sibling-{}", std::process::id()),
			Some(target_id.clone()),
			crate::output::iso8601(std::time::SystemTime::now()),
			SessionMessage::user(MessageContent::Text("sibling turn".to_string()), 1),
		);
		session
			.store
			.append_message(&sibling)
			.expect("append sibling branch");

		// `entryId` forks only the path ending at that session-tree node.
		let targeted = session
			.fork(None, Some(&target_id), Some("Targeted title"))
			.expect("targeted fork upstream of a child branch");
		assert_eq!(targeted["name"], "Targeted title");
		let targeted_branch: Vec<&MessageEntry> = session.store.branch_messages();
		assert_eq!(targeted_branch.len(), 1);
		assert_eq!(targeted_branch[0].message.content.text(), "fork me");
		assert_eq!(
			session.store.messages().len(),
			1,
			"rows after the target (assistant and sibling) must not be copied"
		);
		// Naming the fork appends a `title_change` entry (TS `setSessionName`
		// appends the same entry type) parented to the copied message, so the
		// active leaf is that metadata row while the message chain ends at the
		// targeted node.
		assert_eq!(
			session.store.leaf_id(),
			session.store.branch_entries().last().map(|entry| entry.id.as_str())
		);
		let tree = session.session_tree();
		assert_eq!(tree["activeLeafId"].as_str(), session.store.leaf_id());
		let nodes = tree["entries"].as_array().expect("tree entries");
		let leaf = nodes
			.iter()
			.find(|entry| entry["isActiveLeaf"].as_bool() == Some(true))
			.expect("active leaf node");
		assert_eq!(leaf["kind"].as_str(), Some("title_change"));
		assert_eq!(
			leaf["parentId"].as_str(),
			targeted_branch.last().map(|entry| entry.id.as_str())
		);
		let messages: Vec<&Value> =
			nodes.iter().filter(|entry| entry["role"].is_string()).collect();
		assert_eq!(messages.len(), 1, "the fork carries only the targeted message");
		assert_eq!(messages[0]["preview"].as_str(), Some("fork me"));
		assert_eq!(messages[0]["isOnActiveBranch"].as_bool(), Some(true));

		// The fork is a copy: the source session still holds its own history.
		let source = crate::session::SessionStore::open_snapshot(&SessionOptions {
			enabled: true,
			cwd: cwd.clone(),
			model: None,
			provider: None,
			dir: Some(dir.clone()),
			id: Some(source_id),
			continue_latest: false,
			parent_session: None,
			no_title: true,
		});
		assert_eq!(source.messages().len(), 2);

		let _ = std::fs::remove_dir_all(&dir);
	}

	/// A fork's `name` must survive reopening even when the source had been
	/// renamed earlier: the copied `title_change` entry must not win over the
	/// fork's own title on replay.
	#[tokio::test]
	async fn fork_rpc_preserves_custom_name_across_reopen_after_source_rename() {
		use pi_agent::DurableBoundary as _;

		let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
		let cwd = std::env::temp_dir();
		let dir = cwd.join(format!(
			"omp-rpc-fork-name-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("session dir");
		let mut config = Config::default();
		config.checkpoint.enabled = Some(true);
		let mut session = RpcSession::open(
			RpcLaunch {
				runner: Arc::new(NoopRunner),
				config,
				cwd: cwd.clone(),
				prompts: Prompts::default(),
				skill_snapshot: SkillSnapshot::new(),
				skill_options: LoadOptions::new(cwd.clone()),
				catalog: Arc::new(Catalog::default()),
				agent_db: cwd.join("agent.db"),
				approval_mode: ApprovalMode::Yolo,
				allow: Vec::new(),
				model: Some("local/mock-model".to_string()),
				provider: Some("local".to_string()),
				api_key: Some("sk-test".to_string()),
				thinking: None,
				restore_model: false,
				prewalk: None,
				plan_yolo: None,
				max_time: None,
				max_turns: 8,
				tools_enabled: true,
				prompt_cache_key: None,
				prompt_cache_key_inherited: false,
				service_tier_explicit: false,
				provider_session_id: None,
				store_options: SessionOptions {
					enabled: true,
					cwd: cwd.clone(),
					model: None,
					provider: None,
					dir: Some(dir.clone()),
					id: Some("rpc-fork-rename-source".to_string()),
					continue_latest: false,
					parent_session: None,
					no_title: true,
				},
				preopened_store: None,
				steer: None,
			},
			Approvals::new(ApprovalMode::Yolo, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("open session");

		let mut prepared = start_turn(&mut session, "rename me");
		session
			.store
			.durable_boundary()
			.expect("durable boundary")
			.persist_messages(&[
				pi_agent::Message::user("rename me"),
				pi_agent::Message::assistant("renamed answer"),
			])
			.await
			.expect("persist history");
		session
			.finish_turn(&mut prepared, &TurnOutcome::default())
			.expect("finish turn");
		session.set_session_name("Source renamed").expect("rename source");

		let forked = session.fork(None, None, Some("Fork title")).expect("fork");
		let new_id = forked["sessionId"].as_str().expect("forked id").to_string();
		assert_eq!(forked["name"], "Fork title");
		assert_eq!(session.session_name.as_deref(), Some("Fork title"));
		drop(session);

		let reopened = crate::session::SessionStore::open(&SessionOptions {
			enabled: true,
			cwd: cwd.clone(),
			model: None,
			provider: None,
			dir: Some(dir.clone()),
			id: Some(new_id),
			continue_latest: false,
			parent_session: None,
			no_title: true,
		});
		assert_eq!(
			reopened.title_slot().map(|slot| slot.title.as_str()),
			Some("Fork title")
		);
		assert_eq!(
			reopened.header().and_then(|header| header.title.as_deref()),
			Some("Fork title")
		);

		let _ = std::fs::remove_dir_all(&dir);
	}

	/// `fork` must not materialize a log when the run has persistence disabled,
	/// even when the caller supplies an explicit source path.
	#[test]
	fn fork_rpc_rejects_when_persistence_disabled() {
		let dir = std::env::temp_dir().join(format!(
			"omp-rpc-fork-disabled-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("session dir");
		let existing = dir.join("legacy.jsonl");
		std::fs::write(&existing, "{}\n").expect("write source");

		let mut session = no_session();
		let error = match session.fork(Some(&existing), None, Some("blocked")) {
			Ok(_) => panic!("fork must fail without persistence"),
			Err(error) => error.to_string(),
		};
		assert!(error.contains("persistence is disabled"), "{error}");
		let implicit = session.fork(None, None, None);
		assert!(implicit.is_err());
		// The explicit source must not have produced a forked log beside it.
		assert_eq!(std::fs::read_dir(&dir).expect("session dir").count(), 1);

		let _ = std::fs::remove_dir_all(&dir);
	}

	/// A failed turn can journal accepted steering (the loop writes it before
	/// surfacing the interrupt) without a `TurnEnd`. The RPC error path must
	/// reload the durable view, or the next prompt is built from a stale mirror
	/// and diverges from the branch.
	#[tokio::test]
	async fn error_turn_reload_exposes_journaled_steering_to_the_next_request() {
		use pi_agent::DurableBoundary as _;

		let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
		let cwd = std::env::temp_dir();
		let dir = cwd.join(format!(
			"omp-rpc-reload-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("session dir");
		let mut config = Config::default();
		config.checkpoint.enabled = Some(true);
		let mut session = RpcSession::open(
			RpcLaunch {
				runner:           Arc::new(NoopRunner),
				config,
				cwd:              cwd.clone(),
				prompts:          Prompts::default(),
				skill_snapshot:   SkillSnapshot::new(),
				skill_options:    LoadOptions::new(cwd.clone()),
				catalog:          Arc::new(Catalog::default()),
				agent_db:         cwd.join("agent.db"),
				approval_mode:    ApprovalMode::Yolo,
				allow:            Vec::new(),
				model:            Some("local/mock-model".to_string()),
				provider:         Some("local".to_string()),
				api_key:          Some("sk-test".to_string()),
				thinking:         None,
				restore_model:    false,
				prewalk:          None,
				plan_yolo:        None,
				max_time:         None,
				max_turns:        8,
				tools_enabled:    true,
				prompt_cache_key: None,
				prompt_cache_key_inherited: false,
				service_tier_explicit: false,
				provider_session_id: None,
				store_options:    SessionOptions {
					enabled: true,
					cwd: cwd.clone(),
					model: None,
					provider: None,
					dir: Some(dir.clone()),
					id: Some("rpc-reload".to_string()),
					continue_latest: false,
					parent_session: None,
					no_title: true,
				},
			preopened_store: None,
				steer: None,
			},
			Approvals::new(ApprovalMode::Yolo, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("durable RPC session");

		let mut prepared = start_turn(&mut session, "first");
		// What the loop boundary journals before the failed turn surfaces.
		session
			.store
			.durable_boundary()
			.expect("live durable boundary")
			.persist_messages(&[
				pi_agent::Message::user("first"),
				pi_agent::Message::user("steer note"),
			])
			.await
			.expect("journal the accepted steering");
		session.finish_turn(
			&mut prepared,
			&TurnOutcome { error: Some("provider failed".to_string()), aborted: false },
		)
		.expect("finish turn records the failed run");

		let request = session
			.request("second".to_string(), Vec::new(), false)
			.expect("next request");
		let history = request.history_messages.expect("durable context");
		assert!(
			history.iter().any(|message| {
				message.role == pi_agent::Role::User && message.content.contains("steer note")
			}),
			"the error path must reload journaled steering before the next request"
		);
		assert_eq!(
			history
				.iter()
				.filter(|message| {
					message.role == pi_agent::Role::User && message.content == "first"
				})
				.count(),
			1,
			"the prompt is replayed exactly once"
		);
		std::fs::remove_dir_all(dir).ok();
	}

	fn tool_start(id: &str, tool: &str) -> AgentEvent {
		AgentEvent::ToolStart { id: id.to_string(), tool: tool.to_string(), args: json!({}) }
	}

	/// Route metadata is present so the assistant/tool entries pass validation
	/// and reach the wire mirror, exactly like a provider-reported turn.
	fn turn_end(
		message: pi_agent::Message,
		tool_results: Vec<pi_agent::ToolResult>,
		stop_reason: &str,
	) -> AgentEvent {
		AgentEvent::TurnEnd {
			message,
			tool_results,
			stop_reason: stop_reason.to_string(),
			api: Some("chat".to_string()),
			provider: Some("local".to_string()),
			model: Some("mock-model".to_string()),
		}
	}

	fn tool_result(id: &str, content: &str, details: Value) -> pi_agent::ToolResult {
		pi_agent::ToolResult {
			tool_call_id: id.to_string(),
			content: content.to_string(),
			is_error: false,
			terminate: false,
			details: Some(details),
		}
	}

	fn checkpoint_turn(call_id: &str) -> AgentEvent {
		turn_end(
			pi_agent::Message::assistant_with_tools(
				"CHECKPOINT-ACK",
				vec![pi_agent::ToolCall {
					id: call_id.to_string(),
					name: "checkpoint".to_string(),
					arguments: json!({ "goal": "map it" }),
				}],
			),
			vec![tool_result(
				call_id,
				"checkpoint saved",
				json!({ "goal": "map it", "startedAt": "2026-01-01T00:00:00.000Z" }),
			)],
			"toolUse",
		)
	}

	fn rewind_turn(call_id: &str) -> AgentEvent {
		turn_end(
			pi_agent::Message::assistant_with_tools(
				"REWIND-ACK",
				vec![pi_agent::ToolCall {
					id: call_id.to_string(),
					name: "rewind".to_string(),
					arguments: json!({ "report": "FINDINGS" }),
				}],
			),
			vec![tool_result(call_id, "FINDINGS", json!({ "report": "FINDINGS" }))],
			"toolUse",
		)
	}

	/// checkpoint → exploratory turn → rewind → post-rewind answer, then the
	/// successful turn commit the loop's ack expects.
	fn run_rewind_cycle(
		session: &mut RpcSession,
		checkpoint_id: &str,
		rewind_id: &str,
		final_text: &str,
	) {
		let mut prepared = start_turn(session, "investigate");
		for event in [
			tool_start(checkpoint_id, "checkpoint"),
			checkpoint_turn(checkpoint_id),
			turn_end(pi_agent::Message::assistant("EXPLORATORY-SECRET"), Vec::new(), "stop"),
			tool_start(rewind_id, "rewind"),
			rewind_turn(rewind_id),
			turn_end(pi_agent::Message::assistant(final_text), Vec::new(), "stop"),
		] {
			session.observe_event(&mut prepared, &event);
		}
		session.finish_turn(&mut prepared, &TurnOutcome::default()).expect("finish turn");
	}

	/// Regression: the rewound branch must not answer from `history` (empty for
	/// a no-session session); the settled wire mirror holds the retained branch.
	#[test]
	fn no_session_rewind_reports_the_post_rewind_answer_across_runs() {
		let mut session = no_session();
		run_rewind_cycle(&mut session, "call-1", "call-2", "FINAL-ONE");
		assert_eq!(
			session.last_assistant_text(),
			Some("FINAL-ONE"),
			"the answer streamed after the cut must survive the abandoned rewind turn"
		);
		run_rewind_cycle(&mut session, "call-3", "call-4", "FINAL-TWO");
		assert_eq!(
			session.last_assistant_text(),
			Some("FINAL-TWO"),
			"a later run reports its own post-rewind answer, never a stale one"
		);
	}

	/// A run that ends on the rewound turn has no answer after the cut: the last
	/// retained assistant is the checkpoint batch's own message.
	#[test]
	fn no_session_rewind_ending_on_the_cut_turn_reports_the_retained_answer() {
		let mut session = no_session();
		let mut prepared = start_turn(&mut session, "investigate");
		for event in [
			tool_start("call-1", "checkpoint"),
			checkpoint_turn("call-1"),
			tool_start("call-2", "rewind"),
			rewind_turn("call-2"),
		] {
			session.observe_event(&mut prepared, &event);
		}
		session.finish_turn(&mut prepared, &TurnOutcome::default()).expect("finish turn");
		assert_eq!(
			session.last_assistant_text(),
			Some("CHECKPOINT-ACK"),
			"the cut abandoned the rewind turn, so the retained answer stands"
		);
	}

	struct CompactTestRunner {
		summary: String,
	}

	impl AgentRunner for CompactTestRunner {
		fn run(&self, _request: &RunRequest) -> Result<crate::agent::EventStream> {
			let events: Vec<Result<AgentEvent>> = vec![
				Ok(AgentEvent::MessageUpdate {
					delta: self.summary.clone(),
				}),
				Ok(AgentEvent::turn_end(
					pi_agent::Message::assistant(&self.summary),
					Vec::new(),
					"stop",
				)),
			];
			Ok(Box::new(events.into_iter()))
		}
	}

	/// Regression: RPC compact must persist a durable projection so that after
	/// restart, replay does not resurrect pre-compaction history along with the summary,
	/// while the archive preserves all historical entries untouched.
	#[tokio::test]
	async fn rpc_compact_turn_restart_turn_preserves_context_and_archive() {
		use pi_agent::DurableBoundary as _;

		let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
		let cwd = std::env::temp_dir();
		let dir = cwd.join(format!(
			"omp-rpc-compact-test-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("session dir");
		let mut config = Config::default();
		config.checkpoint.enabled = Some(true);

		let make_launch = |session_dir: std::path::PathBuf| RpcLaunch {
			runner: Arc::new(CompactTestRunner {
				summary: "Compacted summary of turn 1".to_string(),
			}),
			config: config.clone(),
			cwd: cwd.clone(),
			prompts: Prompts::default(),
			skill_snapshot: SkillSnapshot::new(),
			skill_options: LoadOptions::new(cwd.clone()),
			catalog: Arc::new(Catalog::default()),
			agent_db: cwd.join("agent.db"),
			approval_mode: ApprovalMode::Yolo,
			allow: Vec::new(),
			model: Some("local/mock-model".to_string()),
			provider: Some("local".to_string()),
			api_key: Some("sk-test".to_string()),
			thinking: None,
			restore_model: false,
			prewalk: None,
			plan_yolo: None,
			max_time: None,
			max_turns: 8,
			tools_enabled: true,
			prompt_cache_key: None,
			prompt_cache_key_inherited: false,
			service_tier_explicit: false,
			provider_session_id: None,
			store_options: SessionOptions {
				enabled: true,
				cwd: cwd.clone(),
				model: None,
				provider: None,
				dir: Some(session_dir),
				id: Some("rpc-compact-session".to_string()),
				continue_latest: false,
				parent_session: None,
				no_title: true,
			},
			preopened_store: None,
			steer: None,
		};

		let mut session = RpcSession::open(
			make_launch(dir.clone()),
			Approvals::new(ApprovalMode::Yolo, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("open session");

		// 1. Turn 1: initial dialogue before compaction
		let mut prepared1 = start_turn(&mut session, "turn 1 user question");
		session
			.store
			.durable_boundary()
			.expect("durable boundary")
			.persist_messages(&[
				pi_agent::Message::user("turn 1 user question"),
				pi_agent::Message::assistant("turn 1 assistant answer"),
			])
			.await
			.expect("persist turn 1");
		session.finish_turn(&mut prepared1, &TurnOutcome::default()).expect("finish turn");

		assert_eq!(session.store.messages().len(), 2);

		// 2. RPC compact: summarize prior turns into durable projection
		let compact_result = session.compact(None).expect("compact");
		assert_eq!(
			compact_result["summary"].as_str(),
			Some("Compacted summary of turn 1")
		);

		let proj_after_compact = session.store.projection().expect("projection exists");
		assert_eq!(proj_after_compact.kept.len(), 0);
		assert_eq!(proj_after_compact.synthetic.len(), 1);

		// 3. Turn 2 (next turn after compact, before restart)
		let mut prepared2 = start_turn(&mut session, "turn 2 user question");
		let h2 = {
			let req2 = session
				.request("turn 2 user question".to_string(), Vec::new(), false)
				.expect("turn 2 request");
			req2.history_messages.expect("turn 2 history")
		};
		// History contains only the summary, not pre-compaction turn 1
		assert_eq!(h2.len(), 1);
		assert_eq!(h2[0].content, "Compacted summary of turn 1");

		let mut turn2_full = h2.clone();
		turn2_full.push(pi_agent::Message::user("turn 2 user question"));
		turn2_full.push(pi_agent::Message::assistant("turn 2 assistant answer"));
		session
			.store
			.durable_boundary()
			.expect("durable boundary")
			.persist_messages(&turn2_full)
			.await
			.expect("persist turn 2");
		session.finish_turn(&mut prepared2, &TurnOutcome::default()).expect("finish turn");

		// 4. Restart session
		drop(session);

		let mut restarted = RpcSession::open(
			make_launch(dir.clone()),
			Approvals::new(ApprovalMode::Yolo, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("reopen session after restart");

		// Projection survived restart
		let proj_reopened = restarted.store.projection().expect("reopened projection");
		assert_eq!(proj_reopened.synthetic.len(), 1);
		assert_eq!(proj_reopened.kept.len(), 2);

		// Archive preservation: all historical entries remain in SQLite archive
		let archive = restarted.store.messages();
		assert!(
			archive.iter().any(|m| m.message.content.text() == "turn 1 user question"),
			"archive must preserve turn 1 user question"
		);
		assert!(
			archive.iter().any(|m| m.message.content.text() == "turn 1 assistant answer"),
			"archive must preserve turn 1 assistant answer"
		);
		assert!(
			archive.iter().any(|m| m.message.content.text() == "turn 2 user question"),
			"archive must preserve turn 2 user question"
		);

		// 5. Turn 3 (next turn after restart)
		let mut prepared3 = start_turn(&mut restarted, "turn 3 user question");
		let req3 = restarted
			.request("turn 3 user question".to_string(), Vec::new(), false)
			.expect("turn 3 request");
		let h3 = req3.history_messages.expect("turn 3 replayed context");

		// Context verification: must NOT contain turn 1 pre-compaction messages
		assert!(
			!h3.iter().any(|m| m.content.contains("turn 1 user question")),
			"replayed context must not resurrect pre-compaction turn 1 user question"
		);
		assert!(
			!h3.iter().any(|m| m.content.contains("turn 1 assistant answer")),
			"replayed context must not resurrect pre-compaction turn 1 assistant answer"
		);
		// Context verification: must contain summary and turn 2
		assert!(
			h3.iter().any(|m| m.content == "Compacted summary of turn 1"),
			"replayed context must contain compaction summary"
		);
		assert!(
			h3.iter().any(|m| m.content == "turn 2 user question"),
			"replayed context must contain turn 2 user question"
		);
		assert!(
			h3.iter().any(|m| m.content == "turn 2 assistant answer"),
			"replayed context must contain turn 2 assistant answer"
		);

		// Persist Turn 3 after restart: durable alignment must succeed without divergence
		let mut turn3_full = h3.clone();
		turn3_full.push(pi_agent::Message::user("turn 3 user question"));
		turn3_full.push(pi_agent::Message::assistant("turn 3 assistant answer"));
		restarted
			.store
			.durable_boundary()
			.expect("durable boundary")
			.persist_messages(&turn3_full)
			.await
			.expect("persist turn 3 on restarted session");
		restarted.finish_turn(&mut prepared3, &TurnOutcome::default()).expect("finish turn");

		std::fs::remove_dir_all(dir).ok();
	}

	/// Regression: When crash occurs after messages are appended but before
	/// durable projection's `kept` is updated, reconcile anchors on the compaction
	/// custom message and backfills the missing kept messages from the branch suffix.
	#[tokio::test]
	async fn synthetic_only_projection_crash_before_kept_backfills_from_compaction_anchor() {
		use pi_agent::DurableBoundary as _;

		let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
		let cwd = std::env::temp_dir();
		let dir = cwd.join(format!(
			"omp-rpc-compact-reconcile-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("session dir");
		let mut config = Config::default();
		config.checkpoint.enabled = Some(true);

		let make_launch = |session_dir: std::path::PathBuf| RpcLaunch {
			runner: Arc::new(CompactTestRunner {
				summary: "Compacted summary".to_string(),
			}),
			config: config.clone(),
			cwd: cwd.clone(),
			prompts: Prompts::default(),
			skill_snapshot: SkillSnapshot::new(),
			skill_options: LoadOptions::new(cwd.clone()),
			catalog: Arc::new(Catalog::default()),
			agent_db: cwd.join("agent.db"),
			approval_mode: ApprovalMode::Yolo,
			allow: Vec::new(),
			model: Some("local/mock-model".to_string()),
			provider: Some("local".to_string()),
			api_key: Some("sk-test".to_string()),
			thinking: None,
			restore_model: false,
			prewalk: None,
			plan_yolo: None,
			max_time: None,
			max_turns: 8,
			tools_enabled: true,
			prompt_cache_key: None,
			prompt_cache_key_inherited: false,
			service_tier_explicit: false,
			provider_session_id: None,
			store_options: SessionOptions {
				enabled: true,
				cwd: cwd.clone(),
				model: None,
				provider: None,
				dir: Some(session_dir),
				id: Some("rpc-reconcile-session".to_string()),
				continue_latest: false,
				parent_session: None,
				no_title: true,
			},
			preopened_store: None,
			steer: None,
		};

		let mut session = RpcSession::open(
			make_launch(dir.clone()),
			Approvals::new(ApprovalMode::Yolo, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("open session");

		// Turn 1
		let mut prepared1 = start_turn(&mut session, "turn 1");
		session
			.store
			.durable_boundary()
			.expect("durable boundary")
			.persist_messages(&[
				pi_agent::Message::user("turn 1"),
				pi_agent::Message::assistant("turn 1 reply"),
			])
			.await
			.expect("persist turn 1");
		session.finish_turn(&mut prepared1, &TurnOutcome::default()).expect("finish turn");

		// Compact: creates projection with kept: [], synthetic: [summary], anchor: Some(first_kept)
		let compact_res = session.compact(None).expect("compact");
		let first_kept = compact_res["firstKeptEntryId"].as_str().unwrap().to_string();

		// Turn 2: persist to branch
		let mut prepared2 = start_turn(&mut session, "turn 2");
		let h2 = {
			let req2 = session
				.request("turn 2".to_string(), Vec::new(), false)
				.expect("turn 2 request");
			req2.history_messages.expect("turn 2 history")
		};
		let mut turn2_full = h2.clone();
		turn2_full.push(pi_agent::Message::user("turn 2"));
		turn2_full.push(pi_agent::Message::assistant("turn 2 reply"));
		session
			.store
			.durable_boundary()
			.expect("durable boundary")
			.persist_messages(&turn2_full)
			.await
			.expect("persist turn 2");
		session.finish_turn(&mut prepared2, &TurnOutcome::default()).expect("finish turn");

		// Simulate crash: close session, then directly update SQLite payload
		// to kept = [] on disk, modeling a crash before kept was committed.
		drop(session);

		let db_path = crate::durable_session::database_path(&dir);
		{
			let conn = rusqlite::Connection::open(&db_path).expect("open sqlite db");
			let mut payload: Value = conn
				.query_row(
					"SELECT payload_json FROM sessions WHERE id = ?1",
					rusqlite::params!["rpc-reconcile-session"],
					|row| {
						let s: String = row.get(0)?;
						Ok(serde_json::from_str(&s).unwrap())
					},
				)
				.expect("query session payload");
			payload["durableProjection"]["kept"] = json!([]);
			conn.execute(
				"UPDATE sessions SET payload_json = ?1 WHERE id = ?2",
				rusqlite::params![payload.to_string(), "rpc-reconcile-session"],
			)
			.expect("reset kept to empty");
		}

		// Reopen session: reconcile must anchor on `first_kept` and backfill turn 2
		let mut restarted = RpcSession::open(
			make_launch(dir.clone()),
			Approvals::new(ApprovalMode::Yolo, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("reopen session after crash");

		let proj = restarted.store.projection().expect("reopened projection");
		assert_eq!(
			proj.kept.len(),
			2,
			"reconcile must have backfilled the 2 messages of turn 2 into kept"
		);

		let req3 = restarted
			.request("turn 3".to_string(), Vec::new(), false)
			.expect("turn 3 request");
		let h3 = req3.history_messages.expect("turn 3 history");
		assert_eq!(h3.len(), 3);
		assert_eq!(h3[0].content, "Compacted summary");
		assert_eq!(h3[1].content, "turn 2");
		assert_eq!(h3[2].content, "turn 2 reply");

		std::fs::remove_dir_all(dir).ok();
	}

	/// Regression: If durable projection persistence fails during compact,
	/// compact must return Err and not publish live state as compacted.
	#[tokio::test]
	async fn compact_rejects_on_durable_projection_failure_without_publishing_live_state() {
		let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
		let cwd = std::env::temp_dir();
		let dir = cwd.join(format!(
			"omp-rpc-compact-err-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("session dir");
		let mut config = Config::default();
		config.checkpoint.enabled = Some(true);

		let launch = RpcLaunch {
			runner: Arc::new(CompactTestRunner {
				summary: "Compacted summary".to_string(),
			}),
			config: config.clone(),
			cwd: cwd.clone(),
			prompts: Prompts::default(),
			skill_snapshot: SkillSnapshot::new(),
			skill_options: LoadOptions::new(cwd.clone()),
			catalog: Arc::new(Catalog::default()),
			agent_db: cwd.join("agent.db"),
			approval_mode: ApprovalMode::Yolo,
			allow: Vec::new(),
			model: Some("local/mock-model".to_string()),
			provider: Some("local".to_string()),
			api_key: Some("sk-test".to_string()),
			thinking: None,
			restore_model: false,
			prewalk: None,
			plan_yolo: None,
			max_time: None,
			max_turns: 8,
			tools_enabled: true,
			prompt_cache_key: None,
			prompt_cache_key_inherited: false,
			service_tier_explicit: false,
			provider_session_id: None,
			store_options: SessionOptions {
				enabled: true,
				cwd: cwd.clone(),
				model: None,
				provider: None,
				dir: Some(dir.clone()),
				id: Some("rpc-err-session".to_string()),
				continue_latest: false,
				parent_session: None,
				no_title: true,
			},
			preopened_store: None,
			steer: None,
		};

		let mut session = RpcSession::open(
			launch,
			Approvals::new(ApprovalMode::Yolo, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("open session");

		// Simulate session being marked corrupt so append/set_projection fails
		session.store.set_corrupt_for_test("forced database failure for testing");

		let compact_err = session.compact(None);
		assert!(compact_err.is_err(), "compact must fail when store cannot persist");

		// Live state must NOT be published as compacted
		assert!(session.history_messages.is_none());
		assert!(session.messages.is_empty());

		std::fs::remove_dir_all(dir).ok();
	}

	/// Regression: Compaction in a session without a durable store (e.g. in-memory or disabled)
	/// succeeds in-memory and publishes summary without attempting or requiring SQLite persistence.
	#[tokio::test]
	async fn compact_in_memory_session_publishes_summary_without_durable_store() {
		let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
		let cwd = std::env::temp_dir();
		let mut config = Config::default();
		config.checkpoint.enabled = Some(false);

		let launch = RpcLaunch {
			runner: Arc::new(CompactTestRunner {
				summary: "In-memory summary".to_string(),
			}),
			config: config.clone(),
			cwd: cwd.clone(),
			prompts: Prompts::default(),
			skill_snapshot: SkillSnapshot::new(),
			skill_options: LoadOptions::new(cwd.clone()),
			catalog: Arc::new(Catalog::default()),
			agent_db: cwd.join("agent.db"),
			approval_mode: ApprovalMode::Yolo,
			allow: Vec::new(),
			model: Some("local/mock-model".to_string()),
			provider: Some("local".to_string()),
			api_key: Some("sk-test".to_string()),
			thinking: None,
			restore_model: false,
			prewalk: None,
			plan_yolo: None,
			max_time: None,
			max_turns: 8,
			tools_enabled: true,
			prompt_cache_key: None,
			prompt_cache_key_inherited: false,
			service_tier_explicit: false,
			provider_session_id: None,
			store_options: SessionOptions {
				enabled: false,
				cwd: cwd.clone(),
				model: None,
				provider: None,
				dir: None,
				id: None,
				continue_latest: false,
				parent_session: None,
				no_title: true,
			},
			preopened_store: None,
			steer: None,
		};

		let mut session = RpcSession::open(
			launch,
			Approvals::new(ApprovalMode::Yolo, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("open in-memory session");

		let compact_res = session.compact(None).expect("in-memory compact");
		assert_eq!(compact_res["summary"].as_str(), Some("In-memory summary"));
		assert_eq!(
			session.in_memory_messages.as_ref().map(|m| m.len()),
			Some(1)
		);
		assert_eq!(
			session.in_memory_messages.as_ref().unwrap()[0].content,
			"In-memory summary"
		);
	}

	#[tokio::test]
	async fn loopback_router_provider_discovers_models_and_allows_set_model() {
		use std::io::{Read, Write};
		use std::net::TcpListener;

		let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
		let addr = listener.local_addr().expect("local_addr");
		let server = std::thread::spawn(move || {
			if let Ok((mut stream, _)) = listener.accept() {
				let mut buf = [0u8; 1024];
				let _ = stream.read(&mut buf);
				let body = r#"{"data":[{"id":"claude-sonnet-4"},{"id":"deepseek-v4.1-flash"}]}"#;
				let resp = format!(
					"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
					body.len(),
					body
				);
				let _ = stream.write_all(resp.as_bytes());
			}
		});

		let cwd = std::env::temp_dir().join(format!("aragent-router-models-{}", std::process::id()));
		std::fs::create_dir_all(&cwd).expect("mkdir");
		let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
		let mut config = Config::default();
		config.providers.insert(
			"router".to_string(),
			crate::config::ProviderConfig {
				base_url: Some(format!("http://{addr}/v1")),
				api_key: Some("test-router-key".to_string()),
				api: None,
				auth: Some("apiKey".to_string()),
				headers: std::collections::BTreeMap::new(),
			},
		);
		let launch = RpcLaunch {
			runner: Arc::new(NoopRunner),
			config,
			cwd: cwd.clone(),
			prompts: Prompts::default(),
			skill_snapshot: SkillSnapshot::new(),
			skill_options: LoadOptions::new(cwd.clone()),
			catalog: Arc::new(Catalog::default()),
			agent_db: cwd.join("agent.db"),
			approval_mode: ApprovalMode::AlwaysAsk,
			allow: Vec::new(),
			model: None,
			provider: None,
			api_key: None,
			thinking: None,
			restore_model: false,
			prewalk: None,
			plan_yolo: None,
			max_time: None,
			max_turns: 4,
			tools_enabled: false,
			prompt_cache_key: None,
			prompt_cache_key_inherited: false,
			service_tier_explicit: false,
			provider_session_id: None,
			store_options: SessionOptions {
				enabled: false,
				cwd: cwd.clone(),
				model: None,
				provider: None,
				dir: None,
				id: None,
				continue_latest: false,
				parent_session: None,
				no_title: true,
			},
			preopened_store: None,
			steer: None,
		};

		let mut session = RpcSession::open(
			launch,
			Approvals::new(ApprovalMode::AlwaysAsk, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("open session");

		let models = session.available_models();
		let ids: Vec<_> = models
			.iter()
			.filter_map(|m| m.get("id").and_then(Value::as_str))
			.collect();
		assert_eq!(ids, vec!["claude-sonnet-4", "deepseek-v4.1-flash"]);

		session.set_model("router", "deepseek-v4.1-flash").expect("set dynamic router model");
		let obj = session.model_object().expect("model_object");
		assert_eq!(obj["id"].as_str(), Some("deepseek-v4.1-flash"));
		assert_eq!(obj["provider"].as_str(), Some("router"));
		assert_eq!(obj["api"].as_str(), Some("openai-completions"));

		let _ = server.join();
		let _ = std::fs::remove_dir_all(&cwd);
	}

	#[test]
	fn conversation_units_keep_tool_results_with_their_call() {
		let messages = [
			Message::system("system prompt"),
			Message::user("question"),
			Message::assistant("calling"),
			Message::tool("call-1", "result one"),
			Message::tool("call-1", "result two"),
			Message::user("next"),
		];
		let system_len = system_prefix_len(&messages);
		assert_eq!(system_len, 1);
		assert_eq!(
			conversation_units(&messages[system_len..]),
			vec![0..1, 1..4, 4..5]
		);
	}

	#[test]
	fn oversized_message_is_truncated_and_images_are_dropped() {
		let mut message = Message::user("lorem ipsum dolor sit amet 1234567890 ".repeat(2_000));
		message.parts.push(pi_agent::state::ContentPart::Image {
			data: "aGVsbG8=".to_string(),
			mime_type: "image/png".to_string(),
			detail: None,
		});
		assert!(pi_agent::Tokenizer::count_message(&message) > 400);

		let fitted = fit_message(message, 400);
		assert!(
			pi_agent::Tokenizer::count_message(&fitted) <= 400,
			"{} tokens",
			pi_agent::Tokenizer::count_message(&fitted)
		);
		assert!(fitted.content.contains(TRUNCATION_MARKER.trim()));
		assert!(fitted.parts.iter().any(|part| matches!(
			part,
			pi_agent::state::ContentPart::Text { text } if text.as_str() == IMAGE_OMISSION
		)));
	}

	#[test]
	fn image_only_message_is_stripped_even_when_the_tokenizer_counts_nothing() {
		let mut message = Message::user("");
		message.parts.push(pi_agent::state::ContentPart::Image {
			data: "aGVsbG8=".to_string(),
			mime_type: "image/png".to_string(),
			detail: None,
		});
		// Tokenizer accounts for image parts; fit_message still strips images under the budget.
		assert!(pi_agent::Tokenizer::count_message(&message) > 0);

		let fitted = fit_message(message, 400);
		assert!(!fitted
			.parts
			.iter()
			.any(|part| matches!(part, pi_agent::state::ContentPart::Image { .. })));
		assert!(fitted.parts.iter().any(|part| matches!(
			part,
			pi_agent::state::ContentPart::Text { text } if text.as_str() == IMAGE_OMISSION
		)));
	}

	#[test]
	fn giant_tool_call_arguments_are_bounded_in_a_summary_request() {
		let mut message = Message::assistant("calling write");
		message.tool_calls.push(pi_agent::state::ToolCall {
			id: "call-1".to_string(),
			name: "write".to_string(),
			arguments: serde_json::json!({
				"path": "big.txt",
				"content": "x".repeat(200_000),
			}),
		});
		assert!(message_cost(&message) > 400);

		let fitted = fit_message(message, 400);
		assert!(
			message_cost(&fitted) <= 400,
			"{} tokens",
			message_cost(&fitted)
		);
		let call = &fitted.tool_calls[0];
		assert_eq!(call.name, "write");
		assert!(call.arguments.is_object(), "arguments stay valid JSON");
		assert!(call
			.arguments
			.to_string()
			.contains(TRUNCATION_MARKER.trim()));
	}

	#[test]
	fn window_that_fits_the_ceiling_is_summarized_without_truncation() {
		let seen: Arc<std::sync::Mutex<Vec<Vec<Message>>>> =
			Arc::new(std::sync::Mutex::new(Vec::new()));
		let mut session = test_session(Arc::new(RecordingSummaryRunner {
			seen: Arc::clone(&seen),
		}));

		// One message costs ~70% of the ceiling: it must reach the summarizer
		// byte-for-byte instead of being pre-truncated.
		let mut big = String::new();
		while pi_agent::Tokenizer::count_text(&big) < 280 {
			big.push_str("alpha beta gamma delta epsilon zeta eta theta ");
		}
		let mut messages = vec![
			Message::system("system prompt"),
			Message::user(big.clone()),
			Message::assistant("acknowledged"),
		];
		for index in 0..15 {
			messages.push(Message::user(format!("follow up {index}")));
			messages.push(Message::assistant(format!("reply {index}")));
		}
		session.in_memory_messages = Some(messages);

		let shrunk = session
			.shrink_history_for_summary(400, None)
			.expect("fits the ceiling");
		let folded = seen.lock().expect("seen lock");
		assert!(
			folded
				.first()
				.is_some_and(|request| request.iter().any(|message| message.content == big)),
			"the wide message reached the summarizer untruncated"
		);
		assert!(
			!folded
				.iter()
				.flatten()
				.any(|message| message.content.contains(TRUNCATION_MARKER.trim())),
			"a window that fits the ceiling must never be fitted"
		);
		assert!(history_cost(&shrunk) <= 400);
		assert!(!shrunk
			.iter()
			.any(|message| message.content.contains(TRUNCATION_MARKER.trim())));
	}

	#[test]
	fn oversized_tool_call_part_is_priced_and_truncated() {
		let mut message = Message::assistant("calling write");
		message.parts.push(pi_agent::state::ContentPart::ToolCall {
			id: "call-1".to_string(),
			name: "write".to_string(),
			arguments: serde_json::json!({
				"path": "big.txt",
				"content": "x".repeat(200_000),
			}),
		});
		// Tokenizer prices ToolCall parts alongside message_cost.
		assert!(pi_agent::Tokenizer::count_message(&message) > 400);
		assert!(message_cost(&message) > 400);

		let fitted = fit_message(message, 400);
		assert!(message_cost(&fitted) <= 400);
		let mut found = false;
		for part in &fitted.parts {
			if let pi_agent::state::ContentPart::ToolCall { name, arguments, .. } = part {
				found = true;
				assert_eq!(name, "write");
				assert!(arguments.is_object(), "arguments stay valid JSON");
				assert!(arguments
					.to_string()
					.contains(TRUNCATION_MARKER.trim()));
			}
		}
		assert!(found, "the tool call part survives as a marker");
	}

	#[test]
	fn mirrored_tool_calls_are_counted_once_and_stay_untruncated() {
		let arguments = serde_json::json!({
			"path": "big.txt",
			"content": "alpha beta gamma delta epsilon zeta eta theta ".repeat(30),
		});
		let mut message = Message::assistant("calling write");
		message
			.parts
			.push(pi_agent::state::ContentPart::ToolCall {
				id: "call-1".to_string(),
				name: "write".to_string(),
				arguments: arguments.clone(),
			});
		message.tool_calls.push(pi_agent::state::ToolCall {
			id: "call-1".to_string(),
			name: "write".to_string(),
			arguments: arguments.clone(),
		});

		let once = pi_agent::Tokenizer::count_message(&message);
		let cost = message_cost(&message);
		// The part mirrors the projection; charging both would land near 500 and
		// trigger truncation at the 400-token ceiling below.
		assert!(cost >= once, "{cost} vs {once}");
		assert!(
			cost <= once + 16,
			"mirrored tool calls double counted: {cost} vs {once}"
		);
		assert!(cost <= 400, "{cost}");

		let fitted = fit_message(message, 400);
		assert!(!fitted.tool_calls.is_empty());
		assert!(!fitted.tool_calls[0]
			.arguments
			.to_string()
			.contains(TRUNCATION_MARKER.trim()));
		for part in &fitted.parts {
			if let pi_agent::state::ContentPart::ToolCall { arguments, .. } = part {
				assert!(!arguments
					.to_string()
					.contains(TRUNCATION_MARKER.trim()));
			}
		}
	}

	#[test]
	fn mirrored_text_is_counted_once_and_stays_untruncated() {
		let body = "alpha beta gamma delta epsilon zeta eta theta ".repeat(30);
		let mut message = Message::user(body.clone());
		message
			.parts
			.push(pi_agent::state::ContentPart::Text { text: body.clone() });

		let once = pi_agent::Tokenizer::count_message(&message);
		let cost = message_cost(&message);
		// `content` and its mirrored text part are one payload: charging both
		// would land near 500 and truncate at the 400-token cap below.
		assert!(cost >= once, "{cost} vs {once}");
		assert!(
			cost <= once + 16,
			"mirrored text double counted: {cost} vs {once}"
		);
		assert!(cost <= 400, "{cost}");

		let fitted = fit_message(message, 400);
		assert_eq!(fitted.content, body);
		let mut found = false;
		for part in &fitted.parts {
			if let pi_agent::state::ContentPart::Text { text } = part {
				found = true;
				assert_eq!(text, &body);
				assert!(!text.contains(TRUNCATION_MARKER.trim()));
			}
		}
		assert!(found, "the mirrored text part survives untruncated");
	}

	#[test]
	fn multi_window_progressive_summarization_never_truncates_the_tail() {
		let seen: Arc<std::sync::Mutex<Vec<Vec<Message>>>> =
			Arc::new(std::sync::Mutex::new(Vec::new()));
		let mut session = test_session(Arc::new(RecordingSummaryRunner {
			seen: Arc::clone(&seen),
		}));

		let mut messages = vec![Message::system("system prompt")];
		for index in 0..40 {
			messages.push(Message::user(format!(
				"question {index}: {}",
				"the quick brown fox jumps over the lazy dog ".repeat(2)
			)));
			messages.push(Message::assistant(format!(
				"answer {index}: {}",
				"lorem ipsum dolor sit amet consectetur adipiscing elit ".repeat(2)
			)));
		}
		session.in_memory_messages = Some(messages);

		let shrunk = session
			.shrink_history_for_summary(200, None)
			.expect("multi-window summary");
		let passes = seen.lock().expect("seen lock").len();
		assert!(passes > 4, "expected multiple fold windows, got {passes}");
		assert!(
			history_cost(&shrunk) <= 200,
			"{} tokens",
			history_cost(&shrunk)
		);
		// Folds only ever summarize; they never shorten the surviving tail.
		assert!(!shrunk
			.iter()
			.filter(|message| !message.content.starts_with(EARLIER_CONTEXT_PREFIX))
			.any(|message| message.content.contains(TRUNCATION_MARKER.trim())));
		// The oldest turns were summarized, not dropped.
		let folded = seen.lock().expect("seen lock");
		assert!(folded
			.first()
			.is_some_and(|request| request
				.iter()
				.any(|message| message.content.starts_with("question 0:"))));
	}

	#[test]
	fn folding_keeps_older_facts_as_a_summary_instead_of_dropping_them() {
		let messages = [
			Message::system("system prompt"),
			Message::user("old question"),
			Message::assistant("old answer"),
			Message::user("new question"),
			Message::assistant("new answer"),
		];
		let system_len = system_prefix_len(&messages);
		let units = conversation_units(&messages[system_len..]);
		// The two oldest units fold; the newest turn is replayed untouched.
		let end = system_len + units[1].end;
		let folded = fold_older_turns(&messages, end, "old question -> old answer");

		assert_eq!(folded.len(), 4);
		assert_eq!(folded[0].role, pi_agent::state::Role::System);
		assert_eq!(folded[0].content, "system prompt");
		// The older turns survive as summarized facts, never as a silent drop.
		assert_eq!(folded[1].role, pi_agent::state::Role::User);
		assert_eq!(
			folded[1].content,
			format!("{EARLIER_CONTEXT_PREFIX}old question -> old answer")
		);
		assert_eq!(folded[2].content, "new question");
		assert_eq!(folded[3].content, "new answer");
	}

	fn test_session(runner: Arc<dyn AgentRunner>) -> RpcSession {
		let cwd = std::env::temp_dir().join(format!(
			"aragent-rpc-test-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap_or_default()
				.as_nanos()
		));
		std::fs::create_dir_all(&cwd).expect("mkdir");
		let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
		RpcSession::open(
			RpcLaunch {
				runner,
				config: Config::default(),
				cwd: cwd.clone(),
				prompts: Prompts::default(),
				skill_snapshot: SkillSnapshot::new(),
				skill_options: LoadOptions::new(cwd.clone()),
				catalog: Arc::new(Catalog::default()),
				agent_db: cwd.join("agent.db"),
				approval_mode: ApprovalMode::AlwaysAsk,
				allow: Vec::new(),
				model: None,
				provider: None,
				api_key: None,
				thinking: None,
				restore_model: false,
				prewalk: None,
				plan_yolo: None,
				max_time: None,
				max_turns: 4,
				tools_enabled: false,
				prompt_cache_key: None,
				prompt_cache_key_inherited: false,
				service_tier_explicit: false,
				provider_session_id: None,
				store_options: SessionOptions {
					enabled: false,
					cwd: cwd.clone(),
					model: None,
					provider: None,
					dir: None,
					id: None,
					continue_latest: false,
					parent_session: None,
					no_title: true,
				},
				preopened_store: None,
				steer: None,
			},
			Approvals::new(ApprovalMode::AlwaysAsk, Vec::new()),
			Arc::new(HostToolBridge::new(Arc::clone(&sink))),
			Arc::new(HostUriBridge::new(Arc::clone(&sink))),
			Arc::new(InternalUrlRouter::new()),
			Arc::new(NoopObserver),
			Arc::new(NoopResolver),
		)
		.expect("open session")
	}

	struct RecordingSummaryRunner {
		seen: Arc<std::sync::Mutex<Vec<Vec<Message>>>>,
	}

	impl AgentRunner for RecordingSummaryRunner {
		fn run(&self, request: &RunRequest) -> Result<crate::agent::EventStream> {
			self.seen
				.lock()
				.expect("seen lock")
				.push(request.history_messages.clone().unwrap_or_default());
			let summary = "OLDER TURNS SUMMARY".to_string();
			let events: Vec<Result<AgentEvent>> = vec![
				Ok(AgentEvent::MessageUpdate {
					delta: summary.clone(),
				}),
				Ok(AgentEvent::turn_end(
					pi_agent::Message::assistant(&summary),
					Vec::new(),
					"stop",
				)),
			];
			Ok(Box::new(events.into_iter()))
		}
	}

	#[test]
	fn progressive_summarization_folds_older_turns_and_fits_the_ceiling() {
		let seen: Arc<std::sync::Mutex<Vec<Vec<Message>>>> =
			Arc::new(std::sync::Mutex::new(Vec::new()));
		let mut session = test_session(Arc::new(RecordingSummaryRunner {
			seen: Arc::clone(&seen),
		}));

		let mut messages = vec![Message::system("system prompt")];
		for index in 0..60 {
			messages.push(Message::user(format!("question {index}")));
			messages.push(Message::assistant(format!("answer {index}")));
		}
		session.in_memory_messages = Some(messages);

		let shrunk = session
			.shrink_history_for_summary(400, None)
			.expect("progressive summary");

		assert_eq!(shrunk[0].role, pi_agent::state::Role::System);
		assert_eq!(
			shrunk[1].content,
			format!("{EARLIER_CONTEXT_PREFIX}OLDER TURNS SUMMARY")
		);
		assert!(shrunk
			.last()
			.is_some_and(|message| message.content == "answer 59"));
		assert!(
			history_cost(&shrunk) <= 400,
			"{} tokens",
			history_cost(&shrunk)
		);

		let folded = seen.lock().expect("seen lock");
		let first = folded.first().expect("fold request");
		assert!(
			first.iter().any(|message| message.content == "question 0"),
			"the fold request must carry the older turns it summarizes"
		);
		assert!(first
			.iter()
			.any(|message| message.content == "answer 5"));
	}

	fn snapcompact_shape() -> pi_agent::snapcompact::Shape {
		let mut shape = pi_agent::snapcompact::Shape::from_variant(
			pi_agent::snapcompact::ShapeVariant::V8x13Bw,
			pi_agent::snapcompact::BillingFamily::Anthropic,
		);
		// Small frame + low per-frame bill keep the unit test quick while still
		// exercising the renderer and the savings gate.
		shape.frame_size = 320;
		shape.frame_token_estimate = 20;
		shape
	}

	fn snapcompact_history() -> Vec<Message> {
		let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa ".repeat(20);
		vec![
			Message::system("system prompt"),
			Message::user(format!("oldest question {long}")),
			Message::assistant(format!("older answer {long}")),
			Message::user(format!("older question {long}")),
			Message::user("recent question"),
		]
	}

	fn snapcompact_options() -> pi_agent::compaction::CompactionOptions {
		pi_agent::compaction::CompactionOptions {
			keep_recent_tokens: 1,
			min_recent_messages: 1,
			..Default::default()
		}
	}

	#[test]
	fn snapcompact_builds_vision_archive_with_png_frames() {
		use base64::Engine as _;

		let messages = snapcompact_history();
		let options = snapcompact_options();
		let shape = snapcompact_shape();
		let archive = build_snapcompact_archive(&messages, &options, &shape, Some(true), 8)
			.expect("vision archive");
		assert!(archive.frames > 0);
		assert!(archive.text_tokens > archive.image_tokens);
		assert_eq!(archive.leading_system, 1);
		assert_eq!(archive.start, messages.len() - 1, "recent turn stays text");
		assert_eq!(archive.anchor.role, pi_agent::state::Role::User);
		assert!(archive.anchor.has_image());
		assert!(archive.preserve["frames"].is_array());

		let encoded = archive
			.anchor
			.parts
			.iter()
			.find_map(|part| match part {
				pi_agent::state::ContentPart::Image { data, .. } => Some(data),
				_ => None,
			})
			.expect("frame image");
		let png = base64::engine::general_purpose::STANDARD
			.decode(encoded)
			.expect("base64 png");
		assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
	}

	#[test]
	fn snapcompact_declines_non_vision_models() {
		let messages = snapcompact_history();
		let options = snapcompact_options();
		let shape = snapcompact_shape();
		assert!(
			build_snapcompact_archive(&messages, &options, &shape, Some(false), 8).is_none(),
			"a text-only model must fall through, not receive images"
		);
		let estimate = snapcompact_estimate(
			&messages,
			&options,
			&shape,
			Some(false),
			true,
			8,
		);
		assert_eq!(estimate["visionCapable"], json!(false));
		assert_eq!(estimate["savedTokens"], json!(0));
		assert_eq!(estimate["reason"], "non-vision");
	}

	#[test]
	fn snapcompact_savings_estimate_matches_the_archive_gate() {
		let messages = snapcompact_history();
		let options = snapcompact_options();
		let shape = snapcompact_shape();

		let enabled = snapcompact_estimate(
			&messages,
			&options,
			&shape,
			Some(true),
			true,
			8,
		);
		assert_eq!(enabled["reason"], "applied");
		assert!(enabled["frames"].as_u64().unwrap_or(0) > 0);
		assert!(
			enabled["savedTokens"].as_u64().unwrap_or(0) > 0,
			"long history must pay for its frames"
		);
		assert!(enabled["textTokens"].as_u64().unwrap_or(0) > 0);

		let disabled = snapcompact_estimate(
			&messages,
			&options,
			&shape,
			Some(true),
			false,
			8,
		);
		assert_eq!(disabled["reason"], "disabled");
		assert_eq!(disabled["savedTokens"], json!(0));

		let no_history = snapcompact_estimate(
			&messages[4..],
			&options,
			&shape,
			Some(true),
			true,
			8,
		);
		assert_eq!(no_history["reason"], "no-history");
	}

	#[test]
	fn replay_kept_ids_never_resurrect_archived_rows() {
		let projection = crate::durable_session::StoredProjection {
			kept: vec!["a".to_string(), "b".to_string(), "c".to_string()],
			synthetic: vec![json!({ "role": "user", "content": "anchor" })],
			..Default::default()
		};
		assert_eq!(
			snapcompact_kept_ids(Some(&projection), 1),
			Some(vec!["a".to_string(), "b".to_string(), "c".to_string()])
		);
		assert_eq!(
			snapcompact_kept_ids(Some(&projection), 2),
			Some(vec!["b".to_string(), "c".to_string()])
		);
		let preserve = crate::durable_session::StoredProjection {
			preserve_branch: true,
			..projection
		};
		assert_eq!(snapcompact_kept_ids(Some(&preserve), 2), None);
	}

	#[test]
	fn preserve_payload_survives_the_compaction_entry() {
		let entry = SessionEntry {
			kind: "custom_message".to_string(),
			id: "entry-compaction".to_string(),
			parent_id: None,
			timestamp: "2026-12-09T00:00:00Z".to_string(),
			extra: json!({
				"customType": "compaction",
				"preserveData": { "snapcompact": { "text": "older history", "frames": [] } },
			}),
		};
		let preserve = snapcompact_preserve_from_entry(&entry).expect("preserve payload");
		assert_eq!(preserve["text"], "older history");
	}

	#[test]
	fn newest_compaction_shadows_older_snapcompact_archive() {
		let older = SessionEntry {
			kind: "custom_message".to_string(),
			id: "older".to_string(),
			parent_id: None,
			timestamp: "2026-12-09T00:00:00Z".to_string(),
			extra: json!({
				"customType": "compaction",
				"preserveData": { "snapcompact": { "text": "older history", "frames": [] } },
			}),
		};
		let newer_summary = SessionEntry {
			kind: "custom_message".to_string(),
			id: "newer".to_string(),
			parent_id: None,
			timestamp: "2026-12-09T00:01:00Z".to_string(),
			extra: json!({ "customType": "compaction", "details": { "method": "summary" } }),
		};
		let plain = SessionEntry {
			kind: "message".to_string(),
			id: "plain".to_string(),
			parent_id: None,
			timestamp: "2026-12-09T00:02:00Z".to_string(),
			extra: json!({ "role": "user", "content": "later turn" }),
		};
		assert!(latest_snapcompact_preserve_in([&older, &newer_summary].into_iter().rev()).is_none());
		assert!(
			latest_snapcompact_preserve_in([&older, &plain].into_iter().rev()).is_some(),
			"non-compaction entries must not shadow the archive"
		);
	}

	#[test]
	fn projection_roundtrip_preserves_snapcompact_anchor_frames() {
		let messages = snapcompact_history();
		let options = snapcompact_options();
		let shape = snapcompact_shape();
		let archive = build_snapcompact_archive(&messages, &options, &shape, Some(true), 8)
			.expect("archive");
		let projection = crate::durable_session::StoredProjection {
			synthetic: vec![serde_json::to_value(&archive.anchor).expect("anchor json")],
			..Default::default()
		};
		let encoded = serde_json::to_string(&projection).expect("projection json");
		let decoded: crate::durable_session::StoredProjection =
			serde_json::from_str(&encoded).expect("projection roundtrip");
		let restored: Message =
			serde_json::from_value(decoded.synthetic[0].clone()).expect("anchor replay");
		assert!(restored.has_image());
		let images = restored
			.parts
			.iter()
			.filter(|part| matches!(part, pi_agent::state::ContentPart::Image { .. }))
			.count();
		assert_eq!(images, archive.frames);
	}

	#[test]
	fn recompaction_carries_prior_anchor_frames() {
		let messages = snapcompact_history();
		let options = snapcompact_options();
		let shape = snapcompact_shape();
		let first = build_snapcompact_archive(&messages, &options, &shape, Some(true), 8)
			.expect("first archive");
		assert!(first.frames > 1);
		let mut again = messages[..first.leading_system].to_vec();
		again.push(first.anchor.clone());
		again.push(Message::user("recent question"));
		let second = build_snapcompact_archive(&again, &options, &shape, Some(true), 8)
			.expect("recompacted archive");
		assert_eq!(
			second.frames, first.frames,
			"the anchor frames survive a second in-memory pass"
		);
		let image = |message: &Message| {
			message
				.parts
				.iter()
				.find_map(|part| match part {
					pi_agent::state::ContentPart::Image { data, .. } => Some(data.clone()),
					_ => None,
				})
				.expect("frame image")
		};
		assert_eq!(image(&second.anchor), image(&first.anchor));
	}

	#[test]
	fn text_tokens_count_full_archived_messages_not_the_capped_serialization() {
		let messages = vec![
			Message::system("system"),
			Message::user("old question"),
			Message::tool("call-1", "x".repeat(12_000)),
			Message::user("recent question"),
		];
		let options = snapcompact_options();
		let shape = snapcompact_shape();
		let archive = build_snapcompact_archive(&messages, &options, &shape, Some(true), 8)
			.expect("archive");
		let serialized = pi_agent::snapcompact::serialize_messages(
			&messages[archive.leading_system..archive.start],
			&pi_agent::snapcompact::SerializeOptions::default(),
		);
		assert!(
			archive.text_tokens > pi_agent::Tokenizer::count_text(&serialized),
			"the gate must price the archived messages, not the truncated transcript"
		);
	}

	#[test]
	fn openai_shape_requests_original_image_detail() {
		let messages = snapcompact_history();
		let options = snapcompact_options();
		let mut shape = pi_agent::snapcompact::Shape::from_variant(
			pi_agent::snapcompact::ShapeVariant::V8x13Bw,
			pi_agent::snapcompact::BillingFamily::OpenAi,
		);
		shape.frame_size = 320;
		shape.frame_token_estimate = 20;
		let archive = build_snapcompact_archive(&messages, &options, &shape, Some(true), 8)
			.expect("archive");
		let detail = archive
			.anchor
			.parts
			.iter()
			.find_map(|part| match part {
				pi_agent::state::ContentPart::Image { detail, .. } => Some(detail.clone()),
				_ => None,
			})
			.expect("frame image");
		assert_eq!(detail.as_deref(), Some("original"));
	}

	#[test]
	fn method_order_runs_in_exact_sequence() {
		use pi_agent::compaction::CompactionMethod;

		let mut options = snapcompact_options();
		options.method_order =
			vec![CompactionMethod::Shake, CompactionMethod::Snapcompact];
		assert_eq!(
			local_method_sequence(&options, "shake"),
			vec![LocalStep::Core("shake"), LocalStep::Snapcompact],
			"a no-op shake must fall through to the next configured method"
		);

		options.method_order = vec![
			CompactionMethod::Snapcompact,
			CompactionMethod::Handoff,
			CompactionMethod::Soft,
		];
		assert_eq!(
			local_method_sequence(&options, "snapcompact"),
			vec![LocalStep::Snapcompact, LocalStep::Summary],
			"handoff stops the local walk; soft must not run after it"
		);

		options.method_order =
			vec![CompactionMethod::Snapcompact, CompactionMethod::Soft];
		assert_eq!(
			local_method_sequence(&options, "snapcompact"),
			vec![LocalStep::Snapcompact, LocalStep::Core("soft")]
		);
	}

	#[test]
	fn session_tree_and_inspector_reflect_loaded_state() {
		let mut session = no_session();
		let cwd = session.cwd.clone();
		session.skill_options.agent_dir = Some(cwd.join("agent-dir"));
		session.in_memory_messages =
			Some(vec![Message::user("hello"), Message::assistant("hi")]);

		let tree = session.session_tree();
		assert_eq!(tree["activeLeafId"].as_str(), Some("memory-1"));
		let entries = tree["entries"].as_array().expect("tree entries");
		assert_eq!(entries.len(), 2);
		assert_eq!(entries[0]["role"].as_str(), Some("user"));
		assert_eq!(entries[0]["kind"].as_str(), Some("message"));
		assert_eq!(entries[0]["parentId"], Value::Null);
		assert_eq!(entries[1]["role"].as_str(), Some("assistant"));
		assert_eq!(entries[1]["childCount"].as_u64(), Some(0));
		assert_eq!(entries[1]["isActiveLeaf"].as_bool(), Some(true));
		assert_eq!(entries[0]["isOnActiveBranch"].as_bool(), Some(true));

		let skill_path = cwd.join("skills/demo/SKILL.md");
		session.skill_snapshot.set(vec![crate::skills::SkillEntry {
			skill: crate::skills::Skill {
				name: "demo".to_string(),
				description: "Demo skill".to_string(),
				path: skill_path.clone(),
				body: String::new(),
			},
			source: "native:project".to_string(),
			hide: false,
			contain_root: None,
			root: cwd.join("skills"),
		}]);
		session.prompts.files = vec![crate::prompts::ContextFile {
			path: cwd.join("AGENTS.md"),
			content: "rules".to_string(),
		}];

		let inspector = session.inspector();
		assert!(inspector["mcpServers"].is_array());
		let skills = inspector["skills"].as_array().expect("skills");
		assert_eq!(skills.len(), 1);
		assert_eq!(skills[0]["name"].as_str(), Some("demo"));
		assert_eq!(skills[0]["source"].as_str(), Some("native:project"));
		assert_eq!(skills[0]["path"].as_str(), Some(skill_path.to_str().unwrap()));
		let files = inspector["contextFiles"].as_array().expect("context files");
		assert_eq!(files.len(), 1);
		assert_eq!(files[0]["source"].as_str(), Some("AGENTS.md"));
		assert!(files[0]["scope"].is_string());
		assert_eq!(files[0]["bytes"].as_u64(), Some(5));
		assert_eq!(files[0]["tokens"].as_u64(), Some(2));
		assert_eq!(files[0]["kind"].as_str(), files[0]["scope"].as_str());
		assert_eq!(files[0]["present"].as_bool(), Some(true));
		assert!(inspector["memoryEntries"].is_array());
	}

	#[test]
	fn bash_recording_adds_one_user_context_message() {
		let mut session = no_session();
		session
			.record_bash_execution("printf hi", "hi", Some(0), false, false)
			.expect("record bash");
		let messages = session.in_memory_messages.as_ref().expect("memory mirror");
		let last = messages.last().expect("recorded message");
		assert_eq!(last.role, pi_agent::state::Role::User);
		assert!(last.content.contains("Ran `printf hi`"), "{}", last.content);
		assert!(last.content.contains("hi"), "{}", last.content);
	}

	#[test]
	fn bash_execution_context_respects_the_exclude_flag() {
		fn entry(exclude_from_context: bool) -> MessageEntry {
			let mut message = SessionMessage::user(
				MessageContent::Text("Ran `ls`\n```\nout\n```".to_string()),
				1,
			);
			message.role = "bashExecution".to_string();
			message.extra.insert(
				"excludeFromContext".to_string(),
				json!(exclude_from_context),
			);
			MessageEntry::new(
				"bash-1".to_string(),
				None,
				"2026-01-01T00:00:00Z".to_string(),
				message,
			)
		}

		let included =
			crate::runtime::history_messages_from_entries(&[entry(false)]).expect("included");
		assert_eq!(included.len(), 1);
		assert_eq!(included[0].role, pi_agent::state::Role::User);
		assert!(included[0].content.contains("Ran `ls`"));

		let excluded =
			crate::runtime::history_messages_from_entries(&[entry(true)]).expect("excluded");
		assert!(excluded.is_empty(), "excluded bash must not reach the model");
	}

	#[tokio::test]
	async fn bash_execution_survives_durable_turn_and_reopen() {
		use pi_agent::DurableBoundary as _;

		let cwd = std::env::temp_dir();
		let nanos = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.unwrap_or_default()
			.as_nanos();
		let dir = cwd.join(format!("omp-rpc-bash-durable-{}-{nanos}", std::process::id()));
		std::fs::create_dir_all(&dir).expect("session dir");
		let make_launch = |session_dir: std::path::PathBuf| {
			let mut config = Config::default();
			config.checkpoint.enabled = Some(true);
			RpcLaunch {
				runner: Arc::new(NoopRunner),
				config,
				cwd: cwd.clone(),
				prompts: Prompts::default(),
				skill_snapshot: SkillSnapshot::new(),
				skill_options: LoadOptions::new(cwd.clone()),
				catalog: Arc::new(Catalog::default()),
				agent_db: cwd.join("agent.db"),
				approval_mode: ApprovalMode::Yolo,
				allow: Vec::new(),
				model: Some("local/mock-model".to_string()),
				provider: Some("local".to_string()),
				api_key: Some("sk-test".to_string()),
				thinking: None,
				restore_model: false,
				prewalk: None,
				plan_yolo: None,
				max_time: None,
				max_turns: 8,
				tools_enabled: true,
				prompt_cache_key: None,
				prompt_cache_key_inherited: false,
				service_tier_explicit: false,
				provider_session_id: None,
				store_options: SessionOptions {
					enabled: true,
					cwd: cwd.clone(),
					model: None,
					provider: None,
					dir: Some(session_dir),
					id: Some("rpc-bash-durable".to_string()),
					continue_latest: false,
					parent_session: None,
					no_title: true,
				},
				preopened_store: None,
				steer: None,
			}
		};
		let open = || {
			let sink: Arc<dyn FrameSink> = Arc::new(NullSink);
			RpcSession::open(
				make_launch(dir.clone()),
				Approvals::new(ApprovalMode::Yolo, Vec::new()),
				Arc::new(HostToolBridge::new(Arc::clone(&sink))),
				Arc::new(HostUriBridge::new(Arc::clone(&sink))),
				Arc::new(InternalUrlRouter::new()),
				Arc::new(NoopObserver),
				Arc::new(NoopResolver),
			)
			.expect("open durable session")
		};
		let mut session = open();
		let mut prepared = start_turn(&mut session, "turn one");
		session
			.store
			.durable_boundary()
			.expect("durable boundary")
			.persist_messages(&[
				pi_agent::Message::user("turn one"),
				pi_agent::Message::assistant("answer one"),
			])
			.await
			.expect("persist turn one");
		session
			.finish_turn(&mut prepared, &TurnOutcome::default())
			.expect("finish turn one");

		// A non-branch-preserving compaction keeps only `kept` rows in the host
		// context. The bash row appended after it must be reconciled into that
		// projection or the next resume seed (which backfills it) diverges.
		session.store.reload_from_durable().expect("reload after turn one");
		let kept: Vec<String> = session
			.store
			.messages()
			.iter()
			.map(|entry| entry.id.clone())
			.collect();
		assert_eq!(kept.len(), 2);
		let compaction = SessionEntry {
			kind:      "custom".to_string(),
			id:        format!("compact-{}", output::session_id()),
			parent_id: None,
			timestamp: output::iso8601(SystemTime::now()),
			extra:     json!({
				"customType": "compaction",
				"content": "compacted turn one",
				"display": false,
			}),
		};
		session
			.store
			.compact_session(
				compaction,
				crate::durable_session::StoredProjection {
					kept,
					synthetic: Vec::new(),
					anchor: None,
					rewrites: Default::default(),
					preserve_branch: false,
				},
			)
			.expect("persist compaction projection");

		session
			.record_bash_execution("echo hi", "hi", Some(0), false, false)
			.expect("record bash");
		let replayed =
			CheckpointHost::context_messages(&session.store).expect("context after bash");
		assert!(
			replayed.iter().any(|message| message.content.contains("Ran `echo hi`")),
			"bash row must be in the reconciled compaction projection"
		);

		let mut prepared2 = start_turn(&mut session, "turn two");
		let mut turn_two = session
			.request("turn two".to_string(), Vec::new(), false)
			.expect("turn two request")
			.history_messages
			.expect("turn two history");
		assert!(
			turn_two.iter().any(|message| message.content.contains("Ran `echo hi`")),
			"recorded bash must be part of the next turn's history"
		);
		turn_two.push(pi_agent::Message::user("turn two"));
		turn_two.push(pi_agent::Message::assistant("answer two"));
		session
			.store
			.durable_boundary()
			.expect("durable boundary")
			.persist_messages(&turn_two)
			.await
			.expect("persist after bash must not diverge");
		session
			.finish_turn(&mut prepared2, &TurnOutcome::default())
			.expect("finish turn two");
		assert_eq!(session.store.messages().len(), 5);

		drop(session);
		let reopened = open();
		let branch: Vec<&MessageEntry> = reopened.store.branch_messages();
		assert_eq!(branch.len(), 5);
		assert_eq!(
			branch
				.iter()
				.filter(|entry| entry.message.role == "bashExecution")
				.count(),
			1,
			"bash row must not be duplicated"
		);
		let _ = std::fs::remove_dir_all(&dir);
	}
}

