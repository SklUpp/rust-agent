use std::{
	collections::HashMap,
	sync::{Arc, Mutex, OnceLock},
	time::Duration,
};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::{
	domain::{
		AgentEvent, ApiError, ContextUsage, ErrorCode, EventKind, JournalEvent, ModelUsage,
		PendingGateView, Result, RewindMode, SessionHeader, SessionSnapshot, SessionSummary,
		TurnStatus, estimate_tools_tokens, now_ms, unique_id, validate_session_id,
	},
	engine::{
		CancelSlot, EngineConfig, SESSION_STATUS_TIMEOUT, SessionActor, clean_title,
		close_active_session, project_journal_event, signal_cancel, status_view_with_timeout,
	},
	hooks::{HookPipeline, HookWarning, ProjectHooks, ProjectHooksLoad, ProjectHooksLoader},
	ports::{
		ARTIFACT_SCHEME, ApprovalDecision, ApprovalPort, ArtifactStore, ArtifactUrlHandler, AskPort,
		CheckpointRef, EmbeddingPort, EvalKernelPort, EventSink, FileSearch, GitPort, GitUrlHandler,
		HttpUrlHandler, InternalUrlHandler, InternalUrlRouter, McpPort, MemoryPort, ModelGateway,
		OpenedSession, Policy, RewoundJournal, SessionExportFormat, SessionHit, SessionLog,
		SessionSearchPort, Shell, SkillUrlHandler, ToolProgress, UnavailableArtifactStore,
		UnavailableAskPort, UnavailableEmbeddingPort, UnavailableGitPort, UnavailableMcpPort,
		UnavailableMemoryPort, UnavailableSessionSearchPort, UnavailableWebFetchPort,
		UnavailableWebSearchPort, WebFetchPort, WebSearchPort, Workspace, WorkspaceBundle,
		WorkspaceResolver, estimate_context_breakdown, estimate_text_tokens, wait_cancelled,
	},
	protocol::{
		ApprovalRespondParams, AskRespondParams, EmptyResult, HooksSetEnabledParams,
		HooksTrustParams, McpListParams, McpListResult, McpRefreshParams, McpSetEnabledParams,
		McpTrustParams, ModelsListResult, PolicySetParams, PolicySetResult, QueueDropParams,
		QueueDropResult, QueueEntryResult, QueueListParams, QueueListResult, SessionCompactParams,
		SessionCompactResult, SessionCreateParams, SessionDeleteParams, SessionDeleteResult,
		SessionForkParams, SessionLimits, SessionListResult, SessionOpenParams, SessionRenameParams,
		SessionRenameResult, SessionResult, SessionRewindParams, SessionRewindPreviewParams,
		SessionRewindPreviewResult, SessionRewindResult, SessionStatusParams, SessionStatusResult,
		TurnCancelParams, TurnPromptParams, TurnPromptResult, invalid_method, parse_params,
		result_value, truncate_rewind_preview,
	},
	queue::{ActiveSession, ActorCommand, QueuedPromptView, TurnPromptInput},
	todo::TodoPhase,
	tools::{
		AgentRole, SubagentOutcome, SubagentPorts, SubagentRequest, SubagentSemaphore,
		SubagentSpawner, TaskTool,
	},
};

/// Reserved session-id prefix for ephemeral subagent sessions. Normal
/// sessions use `unique_id("s")` (`s-<uuid>`); child ids are `s-sub-<uuid>`,
/// so `s-sub-` can never collide with a user-visible session id.
const SUBAGENT_SESSION_PREFIX: &str = "s-sub-";
/// Bound for stopping/joining a child actor during supervisor cleanup.
const SUBAGENT_SHUTDOWN_WAIT: Duration = Duration::from_secs(5);

/// Whether `id` names an ephemeral subagent session that must stay hidden
/// from `session.list`, `session_search`, and session RPCs while running.
#[must_use]
pub(crate) fn is_subagent_session_id(id: &str) -> bool {
	id.starts_with(SUBAGENT_SESSION_PREFIX)
}

fn reject_subagent_session_id(id: &str) -> Result<()> {
	if is_subagent_session_id(id) {
		return Err(ApiError::new(ErrorCode::NotFound, "session not found"));
	}
	Ok(())
}

/// Root session id for `session_id` given the persisted summaries:
/// non-subagent ids are roots; subagent ids resolve through
/// `parent_session_id` links.
fn root_session_id_in(sessions: &[SessionSummary], session_id: &str) -> Option<String> {
	let mut current = session_id.to_string();
	let mut hops = 0usize;
	while is_subagent_session_id(&current) {
		if hops >= sessions.len() {
			return None;
		}
		let summary = sessions.iter().find(|summary| summary.id == current)?;
		current = summary.parent_session_id.clone()?;
		hops += 1;
	}
	Some(current)
}

/// Whether opening the resolved root `next_root` clears remembered
/// `AllowAlways` patterns: switching to a different root does;
/// staying within the same root (incl. drill-in/return) does not.
fn root_switch_clears_allow_always(previous_root: Option<&str>, next_root: &str) -> bool {
	previous_root != Some(next_root)
}

/// Application service: owns session lifecycle and dispatches protocol
/// commands.
pub struct AppHost {
	store:                 Arc<dyn SessionLog>,
	model:                 Arc<dyn ModelGateway>,
	workspace:             Arc<dyn Workspace>,
	shell:                 Arc<dyn Shell>,
	file_search:           Arc<dyn FileSearch>,
	policy:                Arc<dyn Policy>,
	approval:              Arc<dyn ApprovalPort>,
	ask:                   Arc<dyn AskPort>,
	web_search:            Arc<dyn WebSearchPort>,
	web_fetch:             Arc<dyn WebFetchPort>,
	memory:                Mutex<Option<Arc<dyn MemoryPort>>>,
	skills:                Mutex<Option<Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>>>,
	artifact_store:        Mutex<Option<Arc<dyn ArtifactStore>>>,
	internal_urls:         Mutex<Option<Arc<InternalUrlRouter>>>,
	eval_kernel:           Mutex<Option<Arc<dyn EvalKernelPort>>>,
	git:                   Mutex<Option<Arc<dyn GitPort>>>,
	session_search:        Mutex<Option<Arc<dyn SessionSearchPort>>>,
	embeddings:            Mutex<Option<Arc<dyn EmbeddingPort>>>,
	mcp:                   Mutex<Option<Arc<dyn McpPort>>>,
	/// Last MCP-enriched registry built by [`Self::refresh_mcp_registry`]
	/// (or `None` before the first build / after `set_mcp` clears it).
	/// Synchronous open paths reuse it so MCP proxies survive reopen
	/// without another `exposed_tools` round-trip.
	mcp_registry:          Mutex<Option<Arc<crate::ports::ToolRegistry>>>,
	registry:              Mutex<Option<Arc<crate::ports::ToolRegistry>>>,
	workspace_resolver:    Mutex<Option<Arc<dyn WorkspaceResolver>>>,
	sink:                  Arc<dyn EventSink>,
	config:                EngineConfig,
	/// Host-wide live config shared with every actor: `reload_config`
	/// writes here; actors re-read `Live` keys per turn/step.
	live_config:           Arc<std::sync::RwLock<crate::config::AppConfig>>,
	active:                tokio::sync::Mutex<Option<ActiveSession>>,
	prompt_gate:           tokio::sync::Mutex<()>,
	lifecycle_gate:        tokio::sync::Mutex<()>,
	model_windows:         Arc<std::sync::RwLock<HashMap<String, u64>>>,
	hooks:                 Arc<Mutex<Arc<HookPipeline>>>,
	/// Swappable gate: `reload_config` replaces the inner semaphore
	/// when `max_concurrent` changes; spawns snapshot the current
	/// inner `Arc` per spawn.
	subagent_semaphore:    Arc<std::sync::RwLock<Arc<SubagentSemaphore>>>,
	subagent_spawner:      OnceLock<Arc<dyn SubagentSpawner>>,
	/// Host project-hooks loader (Workspace read + local_state SHA-256
	/// trust). `None` in tests/hosts without project hooks.
	hooks_loader:          Mutex<Option<Arc<dyn ProjectHooksLoader>>>,
	/// Visible hook warnings per session (surfaced via `session.status`).
	hook_warnings:         Mutex<HashMap<String, Vec<HookWarning>>>,
	/// Snapshot provenance per session for the NextSession pending probe.
	hooks_snapshots:       Mutex<HashMap<String, (Arc<dyn Workspace>, String)>>,
	/// Live per-session hook pipelines (kill-switch fan-out on
	/// config reload + parent lookup for subagent spawns).
	active_hook_pipelines: Arc<Mutex<HashMap<String, Arc<HookPipeline>>>>,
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
		let subagent_semaphore =
			Arc::new(std::sync::RwLock::new(Arc::new(SubagentSemaphore::with_policy(
				config.subagents.max_concurrent,
				config.subagents.semaphore_policy,
			))));
		let live_config = Arc::new(std::sync::RwLock::new(config.app_config.clone()));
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
			session_search: Mutex::new(None),
			embeddings: Mutex::new(None),
			mcp: Mutex::new(None),
			mcp_registry: Mutex::new(None),
			registry: Mutex::new(None),
			artifact_store: Mutex::new(None),
			internal_urls: Mutex::new(None),
			workspace_resolver: Mutex::new(None),
			sink,
			config,
			live_config,
			active: tokio::sync::Mutex::new(None),
			prompt_gate: tokio::sync::Mutex::new(()),
			lifecycle_gate: tokio::sync::Mutex::new(()),
			model_windows: Arc::new(std::sync::RwLock::new(HashMap::new())),
			hooks: Arc::new(Mutex::new(Arc::new(HookPipeline::default()))),
			subagent_semaphore,
			subagent_spawner: OnceLock::new(),
			hooks_loader: Mutex::new(None),
			hook_warnings: Mutex::new(HashMap::new()),
			hooks_snapshots: Mutex::new(HashMap::new()),
			active_hook_pipelines: Arc::new(Mutex::new(HashMap::new())),
		})
	}

	/// Install the host project-hooks loader (Workspace read + local_state
	/// SHA-256 trust). Sessions opened afterwards snapshot its result.
	pub fn set_hooks_loader(&self, loader: Arc<dyn ProjectHooksLoader>) {
		*self
			.hooks_loader
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = Some(loader);
	}

	/// Drop per-session hook bookkeeping (warnings, snapshot
	/// provenance, live pipeline registry entry) on close/delete so
	/// long-lived hosts do not retain workspace Arcs indefinitely.
	fn forget_session_hook_state(&self, session_id: &str) {
		self
			.hook_warnings
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.remove(session_id);
		self
			.hooks_snapshots
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.remove(session_id);
		self
			.active_hook_pipelines
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.remove(session_id);
	}

	fn hook_warnings_for(&self, session_id: &str) -> Vec<HookWarning> {
		self
			.hook_warnings
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.get(session_id)
			.cloned()
			.unwrap_or_default()
	}

	async fn hook_pending_next_session(&self, session_id: &str) -> Option<bool> {
		let loader = self
			.hooks_loader
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()?;
		let (workspace, hash) = self
			.hooks_snapshots
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.get(session_id)
			.cloned()?;
		loader
			.project_hooks_changed(&workspace, &hash)
			.await
			.then_some(true)
	}

	/// Current effective config (host view; actors latch their own
	/// Class-K snapshot at open).
	#[must_use]
	pub fn app_config(&self) -> crate::config::AppConfig {
		self
			.live_config
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	/// Replace the effective config: live keys reach running
	/// actors on their next use; next-session keys latch only for
	/// newly opened actors. When `subagents.max_concurrent`
	/// changes, a fresh semaphore replaces the old one for new
	/// spawns (in-flight children keep their permits on the old
	/// gate, which drains naturally).
	pub fn reload_config(&self, new: crate::config::AppConfig) {
		let old = self.app_config();
		if old.permissions_mode != new.permissions_mode
			|| old.permissions_deny_commands != new.permissions_deny_commands
			|| old.permissions_protected_paths != new.permissions_protected_paths
			|| old.permissions_tool_overrides != new.permissions_tool_overrides
		{
			self.policy.apply_permissions(&new);
		}
		if old.subagents_max_concurrent != new.subagents_max_concurrent {
			*self
				.subagent_semaphore
				.write()
				.unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(SubagentSemaphore::with_policy(
				new.subagents_max_concurrent,
				crate::tools::SubagentSemaphorePolicy::Queue,
			));
		}
		let hooks_enabled = new.hooks_enabled;
		*self
			.live_config
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = new;
		// `hooks.enabled` is Live: push to the snapshot pipeline and
		// every active per-session pipeline immediately.
		self.hooks_snapshot().set_enabled(hooks_enabled);
		for pipeline in self
			.active_hook_pipelines
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.values()
		{
			pipeline.set_enabled(hooks_enabled);
		}
	}

	/// Install (or replace) the layered hook pipeline. Actors opened
	/// afterwards snapshot the pipeline at `session.create`/`session.open`
	/// (same lifetime rule as `set_eval_kernel`); existing actors keep
	/// the pipeline they were opened with.
	pub fn set_hooks(&self, hooks: Arc<HookPipeline>) {
		*self
			.hooks
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = Arc::clone(&hooks);
		// Rebase registered per-session pipelines onto the new base
		// (preserving project composition/enabled/fired state) so
		// subagents spawned afterwards inherit hooks installed
		// after the parent session opened. Actors keep the Arc they
		// were opened with (documented snapshot lifetime above).
		let mut active = self
			.active_hook_pipelines
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		for pipeline in active.values_mut() {
			*pipeline = Arc::new(pipeline.reforked_on(&hooks));
		}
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

	/// Install (or clear) the host session-search port used by the
	/// `session_search` / `session_export` tools. Hosts call this once
	/// after construction; actors opened afterwards snapshot the port.
	pub fn set_session_search(&self, port: Option<Arc<dyn SessionSearchPort>>) {
		*self
			.session_search
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = port;
	}

	/// Installs the host embedding seam used by `web_fetch` Stage-2
	/// reranking. Hosts call this once at startup (the same port instance
	/// memory recall uses); actors opened afterwards snapshot it. Never
	/// installed, the port stays unavailable and ranking stays BM25-only.
	pub fn set_embeddings(&self, port: Arc<dyn EmbeddingPort>) {
		*self
			.embeddings
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = Some(port);
	}

	fn embeddings_port(&self) -> Arc<dyn EmbeddingPort> {
		self
			.embeddings
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
			.unwrap_or_else(|| Arc::new(UnavailableEmbeddingPort))
	}

	/// Install (or clear) the host MCP client seam (ATT-45 8.2/8.3).
	/// Hosts call this once after construction; actors opened
	/// afterwards snapshot the port into their tool contexts and
	/// registries. Installing or clearing invalidates the cached
	/// MCP registry so the next open/`mcp.refresh` rebuilds it.
	pub fn set_mcp(&self, port: Option<Arc<dyn McpPort>>) {
		*self.mcp.lock().unwrap_or_else(|poison| poison.into_inner()) = port;
		*self
			.mcp_registry
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = None;
	}

	fn mcp_port(&self) -> Arc<dyn McpPort> {
		self
			.mcp
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
			.unwrap_or_else(|| Arc::new(UnavailableMcpPort))
	}

	fn mcp_registry_cached(&self) -> Option<Arc<crate::ports::ToolRegistry>> {
		self
			.mcp_registry
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
	}

	fn cache_mcp_registry(&self, registry: Arc<crate::ports::ToolRegistry>) {
		*self
			.mcp_registry
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = Some(registry);
	}

	/// Build (and cache) the tool registry for a new actor: the
	/// synchronous base registry (host override, else default +
	/// `task`) plus dynamic MCP proxies for every currently exposed
	/// tool that also passes the live roster gate (server enabled +
	/// trusted + no rug-pull, tool enabled + not denied, strictly
	/// valid exposed name). A host-configured registry override is
	/// returned as-is (MCP tools are then the host's explicit
	/// responsibility and are never appended implicitly). Port
	/// failures degrade to the base registry (MCP tools absent,
	/// calls fail closed at the scheduler gate) rather than failing
	/// session open; the skip is logged, never silent.
	async fn initial_tool_registry(&self) -> Arc<crate::ports::ToolRegistry> {
		let configured = self
			.registry
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone();
		if let Some(registry) = configured {
			return registry;
		}
		if let Some(cached) = self.mcp_registry_cached() {
			return cached;
		}
		self.refresh_mcp_registry().await.unwrap_or_else(|error| {
			tracing::warn!(
				ev = "mcp.registry_build_failed",
				error_code = ?error.code,
				error = %error,
			);
			self.tool_registry_port()
		})
	}

	/// Rebuild the MCP-enriched registry from the current port
	/// surface, cache it, and push it to the active actor when one
	/// is open (mid-turn swaps park in the actor and apply at the
	/// loop top; see `SessionActor::swap_tool_registry`). This is
	/// the single rebuild path behind `mcp.trust`, `mcp.refresh`,
	/// enabling `mcp.set_enabled`, session open, and explicit host
	/// calls after `set_mcp`. Explicit host calls (`set_mcp`) do
	/// NOT push: the new port takes effect on the next open or
	/// `mcp.*` mutation, matching the snapshot lifetime of every
	/// other port setter.
	pub async fn refresh_mcp_registry(&self) -> Result<Arc<crate::ports::ToolRegistry>> {
		let configured = self
			.registry
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone();
		if let Some(registry) = configured {
			self.cache_mcp_registry(Arc::clone(&registry));
			return Ok(registry);
		}
		let port = self.mcp_port();
		let base = self.tool_registry_port();
		let exposed = match port.exposed_tools().await {
			Ok(tools) => tools,
			Err(error) => {
				tracing::warn!(
					ev = "mcp.registry_build_failed",
					error_code = ?error.code,
					error = %error,
				);
				return Ok(base);
			},
		};
		let servers = match port.list_servers().await {
			Ok(servers) => servers,
			Err(error) => {
				tracing::warn!(
					ev = "mcp.registry_build_failed",
					error_code = ?error.code,
					error = %error,
				);
				return Ok(base);
			},
		};
		let mut by_server: HashMap<&str, &crate::protocol::McpServerView> = HashMap::new();
		for view in &servers {
			by_server.insert(view.id.as_str(), view);
		}
		let mut kept: Vec<crate::ports::McpExposedTool> = Vec::new();
		for tool in exposed {
			if !crate::tools::is_valid_mcp_exposed_name(&tool.exposed_name) {
				tracing::warn!(
					ev = "mcp.tool_skipped",
					reason = "invalid_exposed_name",
					server = %tool.server,
					tool = %tool.name,
				);
				continue;
			}
			let view = match by_server.get(tool.server.as_str()) {
				Some(view) => view,
				None => {
					tracing::warn!(
						ev = "mcp.tool_skipped",
						reason = "unknown_server",
						server = %tool.server,
						tool = %tool.name,
					);
					continue;
				},
			};
			if !view.enabled || !view.trusted || view.rug_pull {
				tracing::warn!(
					ev = "mcp.tool_skipped",
					reason = "server_not_callable",
					server = %tool.server,
					tool = %tool.name,
				);
				continue;
			}
			let allowed = view.tools.iter().any(|listed| {
				listed.enabled && !listed.denied && listed.exposed_name == tool.exposed_name
			});
			if !allowed {
				tracing::warn!(
					ev = "mcp.tool_skipped",
					reason = "tool_not_enabled_or_denied",
					server = %tool.server,
					tool = %tool.name,
				);
				continue;
			}
			kept.push(tool);
		}
		let registry = Arc::new(crate::tools::registry_with_mcp_tools((*base).clone(), kept));
		self.cache_mcp_registry(Arc::clone(&registry));
		Ok(registry)
	}

	/// Push the cached MCP registry to the active actor (best
	/// effort): mid-turn the actor parks the swap until the turn
	/// drains, idle actors swap immediately. No active session is
	/// a no-op — the next open snapshots the cache.
	async fn push_mcp_registry_to_active(&self) {
		let Some(registry) = self.mcp_registry_cached() else {
			return;
		};
		let tx = {
			let guard = self.active.lock().await;
			guard.as_ref().map(|active| active.tx.clone())
		};
		if let Some(tx) = tx {
			let (reply, reply_rx) = oneshot::channel();
			if tx
				.send(ActorCommand::SetToolRegistry { registry, reply })
				.await
				.is_ok()
			{
				let _ = reply_rx.await;
			}
		}
	}

	/// Install (or clear) the per-session tool registry override.
	/// Actors opened afterwards snapshot it; `None` restores the
	/// host default (full shared registry). Like [`Self::set_mcp`],
	/// installing or clearing invalidates the cached MCP registry:
	/// a cache built under an override must never be reused as the
	/// no-override default after the override is cleared.
	pub fn set_tool_registry(&self, registry: Option<Arc<crate::ports::ToolRegistry>>) {
		*self
			.registry
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = registry;
		*self
			.mcp_registry
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = None;
	}

	/// Engine config for a newly opened actor: the host's base
	/// config with the CURRENT effective AppConfig overlaid and
	/// the shared live Arc rewired, so latched (Class-K) values
	/// snapshot the config as of open. The overlay applies as a
	/// unit whenever the effective config differs from the base
	/// snapshot (seeded from the untouched `AppConfig::default()`
	/// when no file was loaded): ANY effective change re-derives
	/// every mapped field from `AppConfig` and discards
	/// programmatic tuning of those fields (e.g. CLI flags layered
	/// after `reload_config`). Hosts that loaded a file seed both
	/// snapshots from the merged result, so the overlay is a no-op
	/// until a real reload.
	fn actor_engine_config(&self) -> EngineConfig {
		let mut config = self.config.clone();
		let app = self.app_config();
		if app != config.app_config {
			config.apply_app_config(&app);
		}
		config.live_config = Arc::clone(&self.live_config);
		config
	}

	fn tool_registry_port(&self) -> Arc<crate::ports::ToolRegistry> {
		let configured = self
			.registry
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone();
		if let Some(registry) = configured {
			return registry;
		}
		// `task` is host-constructed (spawner seam + host-wide semaphore)
		// and deliberately absent from the stateless `default_registry()`.
		// Both are hoisted once onto the host so every actor/session shares
		// the same concurrency gate and spawner.
		let spawner = Arc::clone(self.subagent_spawner.get_or_init(|| {
			Arc::new(AppHostSpawner {
				live_config:           Arc::clone(&self.live_config),
				model:                 Arc::clone(&self.model),
				policy:                Arc::clone(&self.policy),
				approval:              Arc::clone(&self.approval),
				skills:                self.skills_snapshot(),
				hooks:                 Arc::clone(&self.hooks),
				active_hook_pipelines: Arc::clone(&self.active_hook_pipelines),
				config:                self.config.clone(),
				model_windows:         Arc::clone(&self.model_windows),
				eval_kernel:           self.eval_kernel_port(),
				session_log:           Arc::clone(&self.store),
			}) as Arc<dyn SubagentSpawner>
		}));
		let task: Arc<dyn crate::ports::Tool> = Arc::new(TaskTool::new_live(
			0,
			self.app_config().subagents_max_depth,
			spawner,
			Arc::clone(&self.subagent_semaphore),
		));
		Arc::new(crate::tools::default_registry().with_tool(task))
	}

	fn session_search_port(&self) -> Arc<dyn SessionSearchPort> {
		let configured = self
			.session_search
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone();
		let inner: Arc<dyn SessionSearchPort> =
			configured.unwrap_or_else(|| Arc::new(UnavailableSessionSearchPort));
		Arc::new(FilteredSessionSearchPort { inner })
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

	/// Outstanding approval/ask gates for `session_id`, sorted by
	/// request_id for deterministic wire output.
	fn pending_gate_views(&self, session_id: &str) -> Vec<PendingGateView> {
		let mut gates: Vec<PendingGateView> = self
			.approval
			.pending_approvals()
			.into_iter()
			.filter(|pending| pending.prompt.session_id == session_id)
			.map(|pending| PendingGateView {
				request_id: pending.request_id,
				kind:       "approval".to_string(),
				approval:   Some(pending.prompt),
				ask:        None,
			})
			.collect();
		if let Some(pending) = self.ask.pending_ask()
			&& pending.prompt.session_id == session_id
		{
			gates.push(PendingGateView {
				request_id: pending.request_id,
				kind:       "ask".to_string(),
				approval:   None,
				ask:        Some(pending.prompt),
			});
		}
		gates.sort_by(|left, right| left.request_id.cmp(&right.request_id));
		gates
	}

	pub async fn execute(&self, method: &str, params: Value) -> Result<Value> {
		match method {
			"session.list" => {
				let mut sessions = self.store.list().await?;
				// Children always carry the `s-sub-` prefix; forks also
				// stamp `parent_session_id` on the header/summary and
				// must stay visible, so the prefix is the discriminator.
				sessions.retain(|summary| !is_subagent_session_id(&summary.id));
				result_value(SessionListResult { sessions })
			},
			"session.create" => {
				let params: SessionCreateParams = parse_params(params)?;
				// Resolve before the lifecycle gate/close: a rejected
				// workspace must leave the active session untouched.
				// Evicted workspace kernels come back deferred so they
				// are disposed only after the old actor has closed.
				// The header stores the bundle's canonical
				// `workspace_id`, never the requested string.
				let (bundle, evicted_kernels) = match self.workspace_resolver() {
					Some(resolver) => {
						let requested = params.workspace.as_deref().unwrap_or("");
						let (bundle, evicted) = resolver.resolve_create(requested).await?;
						(Some(bundle), evicted)
					},
					None => {
						let workspace = params
							.workspace
							.unwrap_or_else(|| self.config.default_workspace.clone());
						if workspace != self.config.default_workspace {
							return Err(ApiError::invalid_request("unsupported workspace"));
						}
						(None, Vec::new())
					},
				};
				let stored_workspace = match &bundle {
					Some(bundle) => bundle.workspace_id.clone(),
					None => self.config.default_workspace.clone(),
				};
				let _lifecycle = self.lifecycle_gate.lock().await;
				let session_id = unique_id("s");
				self.clear_allow_always_on_root_open(&session_id).await;
				self.close_active().await;
				// The previous active actor is closed: dispose the
				// kernels of workspaces evicted by the resolution above.
				for kernel in &evicted_kernels {
					kernel.dispose_all().await;
				}
				self.store.create(&session_id, &stored_workspace).await?;
				let snapshot = self.open_session_with_bundle(&session_id, bundle).await?;
				result_value(SessionResult { session: snapshot, limits: SessionLimits::current() })
			},
			"session.open" => {
				let params: SessionOpenParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				self
					.clear_allow_always_on_root_open(&params.session_id)
					.await;
				// Close-then-reopen always folds with fold_open_session:
				// close_active cancels a running actor, so a live-turn
				// signal probed before the close is stale by fold time
				// and would label the killed turn `open` forever
				// (ATT-33). fold_live_session remains for hosts that
				// snapshot without closing first.
				self.close_active().await;
				let snapshot = self
					.open_session_with_bundle(&params.session_id, None)
					.await?;
				result_value(SessionResult { session: snapshot, limits: SessionLimits::current() })
			},
			"session.delete" => {
				let params: SessionDeleteParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				let was_active = self.close_active_if(&params.session_id).await;
				match self.store.delete(&params.session_id).await {
					Ok(()) => {
						if !is_subagent_session_id(&params.session_id) {
							self.policy.clear_allow_always();
						}
						self.forget_session_hook_state(&params.session_id);
						// Dispose only on success: a failed delete that
						// restores the active actor must keep its kernel
						// (and the resolver cache entry) alive.
						if let Some(resolver) = self.workspace_resolver() {
							resolver.dispose_session(&params.session_id).await;
						} else {
							if let Some(port) = self.eval_kernel_port() {
								port.dispose_session(&params.session_id).await;
							}
							self
								.artifact_store_port()
								.dispose_session(&params.session_id)
								.await;
							self.git_port().dispose_session(&params.session_id).await;
						}
						// Cascade: persisted subagent children die with
						// their parent (best-effort once the parent
						// itself is gone).
						if let Ok(sessions) = self.store.list().await {
							// Descendant closure over the snapshot,
							// prefix-restricted so forks (which also
							// carry parent_session_id) are user-owned
							// copies and never cascaded.
							let mut frontier: Vec<String> = vec![params.session_id.clone()];
							let mut descendants: Vec<String> = Vec::new();
							loop {
								let mut next: Vec<String> = Vec::new();
								for summary in &sessions {
									if is_subagent_session_id(&summary.id)
										&& !descendants.contains(&summary.id)
										&& summary.parent_session_id.as_deref().is_some_and(|parent| {
											frontier.iter().any(|frontier| frontier == parent)
										}) {
										next.push(summary.id.clone());
									}
								}
								if next.is_empty() {
									break;
								}
								descendants.extend(next.iter().cloned());
								frontier = next;
							}
							for child_id in descendants {
								let _ = self.close_active_if(&child_id).await;
								let _ = self.store.delete(&child_id).await;
								if let Some(resolver) = self.workspace_resolver() {
									resolver.dispose_session(&child_id).await;
								} else {
									self.git_port().dispose_session(&child_id).await;
								}
							}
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
				self.clear_allow_always_on_root_open(&new_session_id).await;
				self.close_active().await;
				let snapshot = self.open_session(&new_session_id).await?;
				result_value(SessionResult { session: snapshot, limits: SessionLimits::current() })
			},
			"session.rewind" => {
				let params: SessionRewindParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let text = self
					.rewind_session(&params.session_id, params.seq, params.mode)
					.await?;
				result_value(SessionRewindResult {
					session_id: params.session_id,
					seq: params.seq,
					text,
				})
			},
			"session.rewind_preview" => {
				let params: SessionRewindPreviewParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let preview = self.rewind_preview(&params.session_id, params.seq).await?;
				result_value(preview)
			},
			"session.compact" => {
				let params: SessionCompactParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let compacted = self
					.compact_session(&params.session_id, params.model.as_deref())
					.await?;
				result_value(SessionCompactResult { session_id: params.session_id, compacted })
			},
			"session.status" => {
				let params: SessionStatusParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let pending_gates = self.pending_gate_views(&params.session_id);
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
				let hook_warnings = self.hook_warnings_for(&params.session_id);
				let hook_pending_next_session =
					self.hook_pending_next_session(&params.session_id).await;
				let Some(tx) = tx else {
					return result_value(SessionStatusResult {
						running: false,
						turn_id: None,
						active: false,
						matched: false,
						pending_gates,
						hook_warnings,
						hook_pending_next_session,
					});
				};
				match status_view_with_timeout(&tx, SESSION_STATUS_TIMEOUT).await {
					Some(status) => result_value(SessionStatusResult {
						running: status.running,
						turn_id: Some(status.turn_id),
						active: true,
						matched: true,
						pending_gates,
						hook_warnings,
						hook_pending_next_session,
					}),
					None => result_value(SessionStatusResult {
						running: false,
						turn_id: None,
						active: false,
						matched: true,
						pending_gates,
						hook_warnings,
						hook_pending_next_session,
					}),
				}
			},
			"hooks.set_enabled" => {
				let params: HooksSetEnabledParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let tx = {
					let guard = self.active.lock().await;
					guard
						.as_ref()
						.filter(|active| active.session_id == params.session_id)
						.map(|active| active.tx.clone())
				};
				if let Some(tx) = tx {
					let (reply, reply_rx) = oneshot::channel();
					tx.send(ActorCommand::SetHooksEnabled { enabled: params.enabled, reply })
						.await
						.map_err(|_| {
							ApiError::new(ErrorCode::Unavailable, "session actor is not running")
						})?;
					let _ = reply_rx.await;
				} else {
					self.hooks_snapshot().set_enabled(params.enabled);
				}
				result_value(EmptyResult {})
			},
			"hooks.trust" => {
				let params: HooksTrustParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let snapshot = {
					let snapshots = self
						.hooks_snapshots
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner);
					snapshots
						.get(&params.session_id)
						.map(|(workspace, hash)| (Arc::clone(workspace), hash.clone()))
				};
				let Some((workspace, session_hash)) = snapshot else {
					return Err(ApiError::new(
						ErrorCode::NotFound,
						"session has no project-hooks snapshot",
					));
				};
				let loader = self
					.hooks_loader
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.clone();
				let Some(loader) = loader else {
					return Err(ApiError::new(
						ErrorCode::Unavailable,
						"project hooks loader is unavailable",
					));
				};
				let app = self.app_config();
				// Pinned to the hash this session displayed (snapshot
				// recorded at open): if the hooks changed on disk since,
				// the user must see the new warning/hash first (reopen).
				if !loader
					.trust_project_hooks(&workspace, &app, &session_hash)
					.await
				{
					return Err(ApiError::new(
						ErrorCode::InvalidRequest,
						"project hooks are missing, broken, or changed since the session snapshot",
					));
				}
				result_value(EmptyResult {})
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
				let decision = if let Some(reason) = params.deny_reason {
					ApprovalDecision::DenyWithFeedback { reason }
				} else if params.allow && !params.always_patterns.is_empty() {
					ApprovalDecision::AllowAlways { patterns: params.always_patterns }
				} else if params.allow {
					ApprovalDecision::Allow
				} else {
					ApprovalDecision::Deny
				};
				self.approval.respond(&params.request_id, decision)?;
				result_value(EmptyResult {})
			},
			"ask.respond" => {
				let params: AskRespondParams = parse_params(params)?;
				self
					.ask
					.respond(&params.request_id, params.answers, params.cancelled)?;
				result_value(EmptyResult {})
			},
			"policy.set" => {
				let params: PolicySetParams = parse_params(params)?;
				let mode: crate::policy::PermissionMode =
					serde_json::from_value(Value::String(params.mode.clone())).map_err(|_| {
						ApiError::invalid_request(format!("unknown permission mode: {}", params.mode))
					})?;
				// Re-seed from the live effective config so the mode
				// switch keeps user `tool_overrides`, deny_commands, and
				// protected_paths instead of wiping the override map.
				let mut effective = self.app_config();
				effective.permissions_mode = mode;
				self
					.policy
					.set_permission_mode(mode)
					.map_err(|error| ApiError::conflict(format!("policy.set rejected: {error}")))?;
				self.policy.apply_permissions(&effective);
				self.policy.clear_allow_always();
				*self
					.live_config
					.write()
					.unwrap_or_else(std::sync::PoisonError::into_inner) = effective;
				result_value(PolicySetResult {
					mode: serde_json::to_string(&mode)
						.map_err(|_| ApiError::internal("policy mode serialize failed"))?
						.trim_matches('"')
						.to_string(),
				})
			},
			"mcp.list" => {
				let _params: McpListParams = parse_params(params)?;
				let servers = self.mcp_port().list_servers().await?;
				result_value(McpListResult { servers })
			},
			"mcp.set_enabled" => {
				let params: McpSetEnabledParams = parse_params(params)?;
				if params.server.trim().is_empty() {
					return Err(ApiError::invalid_request("mcp server must not be empty"));
				}
				self
					.mcp_port()
					.set_enabled(&params.server, params.enabled)
					.await?;
				// Enabling may expose new tools; disabling removes
				// them. Rebuild + push either way so the actor roster
				// never lags the port (mid-turn swaps park).
				self.refresh_mcp_registry().await?;
				self.push_mcp_registry_to_active().await;
				result_value(EmptyResult {})
			},
			"mcp.trust" => {
				let params: McpTrustParams = parse_params(params)?;
				if params.server.trim().is_empty() {
					return Err(ApiError::invalid_request("mcp server must not be empty"));
				}
				if params.expected_hash.trim().is_empty() {
					return Err(ApiError::invalid_request("expected_hash must not be empty"));
				}
				// Exact-hash enforcement lives in the port (blank or
				// mismatched hashes are `InvalidRequest` there too);
				// the engine validates shape before any port call so
				// a blank hash can never reach a mutating host path.
				self
					.mcp_port()
					.trust(&params.server, &params.expected_hash)
					.await?;
				self.refresh_mcp_registry().await?;
				self.push_mcp_registry_to_active().await;
				result_value(EmptyResult {})
			},
			"mcp.refresh" => {
				let params: McpRefreshParams = parse_params(params)?;
				if let Some(server) = params.server.as_deref() {
					if server.trim().is_empty() {
						return Err(ApiError::invalid_request("mcp server must not be empty"));
					}
				}
				self.mcp_port().refresh(params.server.as_deref()).await?;
				self.refresh_mcp_registry().await?;
				self.push_mcp_registry_to_active().await;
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
	/// through the store directly. Returns the rewound user text (empty
	/// for `files_only`, which leaves the journal untouched).
	async fn rewind_session(&self, session_id: &str, seq: u64, mode: RewindMode) -> Result<String> {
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
				.send(ActorCommand::Rewind { seq, mode, reply: reply_tx })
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
			let text = if mode.truncates_journal() {
				self.store.rewind(session_id, seq).await?.text
			} else {
				let opened = self.store.open_writer(session_id).await?;
				crate::ports::rewind_target(&opened.events, seq)?;
				String::new()
			};
			if mode.restores_files() {
				self
					.restore_inactive_rewind_checkpoint(session_id, seq)
					.await;
			}
			Ok(text)
		}
	}

	/// `session.rewind_preview`: bounded diff of files that a file-restoring
	/// rewind at `seq` would modify. Resolves the session workspace git port
	/// directly from the stored header without opening or disturbing the
	/// session (active or inactive).
	async fn rewind_preview(
		&self,
		session_id: &str,
		seq: u64,
	) -> Result<SessionRewindPreviewResult> {
		// Validate against the journal so a stale or rewound-away seq
		// fails with the rewind contract instead of diffing an orphaned
		// checkpoint ref: active sessions validate via the actor's
		// tracker (their writer lock is actor-owned), inactive ones via
		// a fresh writer read.
		let active_tracker = {
			let guard = self.active.lock().await;
			guard
				.as_ref()
				.filter(|active| active.session_id == session_id)
				.map(|active| active.rewind_tracker.clone())
		};
		match active_tracker {
			Some(tracker) => {
				tracker
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.validate(seq)?;
			},
			None => {
				let opened = self.store.open_writer(session_id).await?;
				crate::ports::rewind_target(&opened.events, seq)?;
			},
		}
		let git = self.session_git_port(session_id).await?;
		let checkpoint = CheckpointRef::new(session_id.to_owned(), seq);
		let preview = git.checkpoint_preview(&checkpoint).await?;
		let (diff, truncated_again) = truncate_rewind_preview(&preview.diff);
		Ok(SessionRewindPreviewResult {
			session_id: session_id.to_owned(),
			seq,
			diff,
			truncated: preview.truncated || truncated_again,
			skipped_nested_repos: preview.skipped_nested_repos,
		})
	}

	/// Git port for a stored session's workspace without activation:
	/// resolve via the workspace resolver's non-activating peek, falling
	/// back to the singleton git port.
	async fn session_git_port(&self, session_id: &str) -> Result<Arc<dyn GitPort>> {
		// An active actor's own git port wins: resolver bundles can be
		// evicted while the actor still holds the session workspace.
		{
			let guard = self.active.lock().await;
			if let Some(active) = guard
				.as_ref()
				.filter(|active| active.session_id == session_id)
			{
				return Ok(active.git.clone());
			}
		}
		let summary = self
			.store
			.list()
			.await?
			.into_iter()
			.find(|summary| summary.id == session_id)
			.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "session not found"))?;
		Ok(match self.workspace_resolver() {
			Some(resolver) => resolver
				.peek_bundle(&summary.workspace)
				.await
				.map(|bundle| bundle.git)
				.unwrap_or_else(|| self.git_port()),
			None => self.git_port(),
		})
	}

	/// `session.compact` routing: only the active session's actor can
	/// compact (it owns the writer and history); callers open the
	/// session first. Single-flight rejection comes from the actor.
	pub async fn compact_session(&self, session_id: &str, model: Option<&str>) -> Result<bool> {
		let tx = {
			let guard = self.active.lock().await;
			guard
				.as_ref()
				.filter(|active| active.session_id == session_id)
				.map(|active| active.tx.clone())
		};
		let Some(tx) = tx else {
			return Err(ApiError::invalid_request(
				"session.compact requires the active session; open it first",
			));
		};
		let (reply_tx, reply_rx) = oneshot::channel();
		if tx
			.send(ActorCommand::Compact { model: model.map(str::to_string), reply: reply_tx })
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

	/// Best-effort checkpoint restore for an inactive `session.rewind`:
	/// mirror the actor rewind hook after the journal truncation committed.
	/// The workspace comes from the stored session header; the resolver
	/// bundle is peeked WITHOUT activation (resolve_open could evict the
	/// live session's bundle), falling back to the singleton git port on
	/// a peek miss. Any failure is logged and never turns a successful
	/// rewind into an error.
	async fn restore_inactive_rewind_checkpoint(&self, session_id: &str, seq: u64) {
		let git = match self.session_git_port(session_id).await {
			Ok(git) => git,
			Err(error) => {
				tracing::warn!(
					ev = "rewind.checkpoint_restore_skipped",
					sid = %session_id,
					seq = seq,
					error = %error,
				);
				return;
			},
		};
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

	async fn active_root_session_id(&self) -> Option<String> {
		let active_id = {
			let guard = self.active.lock().await;
			guard.as_ref().map(|active| active.session_id.clone())
		}?;
		if !is_subagent_session_id(&active_id) {
			return Some(active_id);
		}
		let sessions = self.store.list().await.ok()?;
		root_session_id_in(&sessions, &active_id)
	}

	async fn clear_allow_always_on_root_open(&self, next_session_id: &str) {
		let previous_root = self.active_root_session_id().await;
		let next_root = if is_subagent_session_id(next_session_id) {
			// Drill-in resolves through the parent chain like the
			// previous side; an unresolved child fails closed (its raw
			// id never equals a root, so the switch check clears).
			match self
				.store
				.list()
				.await
				.ok()
				.and_then(|sessions| root_session_id_in(&sessions, next_session_id))
			{
				Some(root) => root,
				None => next_session_id.to_string(),
			}
		} else {
			next_session_id.to_string()
		};
		let should_clear = root_switch_clears_allow_always(previous_root.as_deref(), &next_root);
		// Join the previous actor before clearing: an AllowAlways
		// decision still in flight in the old session (answered into
		// the oneshot but not yet recorded) must not record a pattern
		// that survives into the new root. The handlers' subsequent
		// `close_active()` then no-ops.
		self.close_active().await;
		if should_clear {
			self.policy.clear_allow_always();
		}
	}

	async fn close_active(&self) {
		let active = self.active.lock().await.take();
		if let Some(active) = active {
			self.forget_session_hook_state(&active.session_id);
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
			self.forget_session_hook_state(&active.session_id);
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
		let forked_from_seq = header.forked_from_seq;
		// Single forward pass over the journal: history, interrupted
		// markers (suppressed at/below the fork boundary, where the cut
		// turn/call was unfinished by construction), turn summaries,
		// timeline, stats, todo phases, last model/usage/compaction,
		// and the replay watermark (pre-projection: the timeline
		// undercounts merged/synthetic rows).
		let fold = crate::ports::fold_open_session(&events, forked_from_seq);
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
		} = fold;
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
				let mut context = ContextUsage::from_usage(&usage, window);
				if let Some(id) = model_id.as_deref().filter(|id| !id.is_empty()) {
					context.input_limit = self.model.known_model_input_limits().get(id).copied();
					context.max_output_tokens =
						self.model.known_model_max_output_tokens().get(id).copied();
				}
				Some(context)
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
				let input_limit = context.as_ref().and_then(|ctx| ctx.input_limit);
				let max_output_tokens = context.as_ref().and_then(|ctx| ctx.max_output_tokens);
				context = Some(ContextUsage {
					used_tokens: tokens_after,
					window,
					percent,
					input_limit,
					max_output_tokens,
					breakdown: None,
				});
			}
		}
		if let Some(ctx) = context.as_mut() {
			let system_tokens = estimate_text_tokens(&self.config.system_prompt).saturating_add(
				self
					.config
					.append_system_prompt
					.as_deref()
					.map_or(0, estimate_text_tokens),
			);
			let registry = self.tool_registry_port();
			let app = self.app_config();
			let edit_mode = last_model
				.as_deref()
				.filter(|model| !model.is_empty())
				.and_then(|model| app.edit_model_overrides.get(model).copied())
				.unwrap_or(app.edit_mode);
			let definitions = crate::turn_loop::roster_definitions_filtered(
				&registry,
				edit_mode,
				&app.tools_disabled,
			);
			ctx.breakdown = Some(estimate_context_breakdown(
				system_tokens,
				estimate_tools_tokens(&definitions),
				&history,
			));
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
		if corrupt {
			// Degraded read-only open: the snapshot folds from the valid
			// journal prefix; no actor is spawned (prompts find no active
			// session), the previous active session is closed.
			// UI-facing parcel budget also applies on this early return.
			snapshot.elide_to_parcel_budget();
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
		let lease_store = artifact_store.clone();
		let app = self.app_config();
		let loaded = {
			let loader = self
				.hooks_loader
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.clone();
			match loader {
				Some(loader) => loader.load_project_hooks(&workspace, &app).await,
				None => ProjectHooksLoad {
					project:       None,
					warnings:      Vec::new(),
					snapshot_hash: None,
				},
			}
		};
		{
			let mut warnings = self
				.hook_warnings
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			if loaded.warnings.is_empty() {
				warnings.remove(session_id);
			} else {
				warnings.insert(session_id.to_string(), loaded.warnings.clone());
			}
		}
		{
			let mut snapshots = self
				.hooks_snapshots
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			// Always record provenance: an absent file stores the
			// empty-hash sentinel so creating hooks.json later still
			// raises the NextSession pending badge.
			let hash = loaded.snapshot_hash.clone().unwrap_or_default();
			snapshots.insert(session_id.to_string(), (workspace.clone(), hash));
		}
		let base_hooks = self.hooks_snapshot();
		let actor_hooks = if let Some(project_config) = loaded.project {
			let project = Arc::new(ProjectHooks::new(
				project_config,
				shell.clone(),
				workspace.clone(),
				self.approval.clone(),
				app.hooks_soft_mode,
				app.hooks_soft_double_remind,
				app.hooks_shell_timeout_ms,
			));
			Arc::new(base_hooks.compose_with_project(project))
		} else {
			Arc::new(base_hooks.forked_for_session())
		};
		actor_hooks.set_enabled(app.hooks_enabled);
		self
			.active_hook_pipelines
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.insert(session_id.to_string(), Arc::clone(&actor_hooks));
		let session_ports = SessionPorts {
			ask: self.ask.clone(),
			web_search: self.web_search.clone(),
			web_fetch: self.web_fetch.clone(),
			memory: self.memory_port(),
			skills: self.skills_snapshot(),
			artifact_store,
			internal_urls,
			eval_kernel,
			git: git.clone(),
			session_search: self.session_search_port(),
			embeddings: self.embeddings_port(),
			mcp: self.mcp_port(),
			hooks: actor_hooks,
		};
		// MCP-enriched (or host-overridden) registry snapshot for the
		// new actor; falls back to the synchronous base registry on
		// port failure (see `initial_tool_registry`).
		let actor_registry = self.initial_tool_registry().await;
		let mut actor = open_session_actor(
			true,
			SessionActor::new(
				session_id.to_string(),
				snapshot.header.created_at,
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
				self.actor_engine_config(),
				self.model_windows.clone(),
				cancel_slot.clone(),
				actor_registry,
			),
			session_ports,
		);
		actor
			.rewind_tracker
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.rebuild(&events);
		actor.seed_masked_artifacts_with_fork(&events, forked_from_seq);
		// ATT-45 7.3: exact taint recompute from the full journal
		// (overrides the history-scan estimate from `SessionActor::new`).
		actor.seed_external_content_taint(&events);
		// Snapshot breakdown: replace the config-only system estimate
		// with the actor's latched-band estimate so the open snapshot
		// matches the live path (the actor seed context keeps the
		// config-only value; live recomputes overwrite it anyway).
		if let Some(model) = snapshot.last_model.as_deref() {
			if let Some(breakdown) = actor.latched_breakdown(model).await {
				if let Some(ctx) = snapshot.context.as_mut() {
					ctx.breakdown = Some(breakdown);
				}
			}
		}
		// UI-facing parcel budget: apply after the actor breakdown is
		// merged so `elide_to_parcel_budget` cannot drop it.
		snapshot.elide_to_parcel_budget();
		let rewind_tracker = actor.rewind_tracker.clone();
		// Lease before spawn: the actor must own its artifact lease
		// before any concurrent put can run eviction against it.
		lease_store.session_opened(session_id).await;
		let join = tokio::spawn(actor.run(rx));
		let active = ActiveSession {
			session_id: session_id.to_string(),
			tx,
			join,
			cancel_slot,
			git,
			rewind_tracker,
			artifact_store: lease_store.clone(),
		};
		// A replaced previous active (callers normally close first)
		// releases its lease; the new lease was taken before spawn.
		let previous = self.active.lock().await.take();
		*self.active.lock().await = Some(active);
		if let Some(previous) = previous {
			previous
				.artifact_store
				.session_closed(&previous.session_id)
				.await;
		}
		Ok(snapshot)
	}
}

/// Extension ports installed onto a freshly constructed [`SessionActor`].
/// Collected in one place so the normal session-open path and isolated
/// subagent children mount the same built-in URL handlers and port set.
struct SessionPorts {
	ask:            Arc<dyn AskPort>,
	web_search:     Arc<dyn WebSearchPort>,
	web_fetch:      Arc<dyn WebFetchPort>,
	memory:         Arc<dyn MemoryPort>,
	skills:         Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>,
	artifact_store: Arc<dyn ArtifactStore>,
	internal_urls:  Arc<InternalUrlRouter>,
	eval_kernel:    Option<Arc<dyn EvalKernelPort>>,
	git:            Arc<dyn GitPort>,
	session_search: Arc<dyn SessionSearchPort>,
	embeddings:     Arc<dyn EmbeddingPort>,
	mcp:            Arc<dyn McpPort>,
	hooks:          Arc<HookPipeline>,
}

/// Single construction path for every `SessionActor`: installs the
/// [`SessionPorts`] extension ports and mounts the built-in internal-URL
/// handlers over them. Both `AppHost::open_session_with_bundle` and
/// `supervise_subagent` funnel through here.
fn open_session_actor(
	mount_http: bool,
	mut actor: SessionActor,
	ports: SessionPorts,
) -> SessionActor {
	let SessionPorts {
		ask,
		web_search,
		web_fetch,
		memory,
		skills,
		artifact_store,
		internal_urls,
		eval_kernel,
		git,
		session_search,
		embeddings,
		mcp,
		hooks,
	} = ports;
	actor.ask = ask;
	actor.web_search = web_search;
	actor.web_fetch = web_fetch;
	actor.memory = memory;
	actor.skills = skills;
	actor.artifact_store = artifact_store;
	mount_internal_url_handlers(
		mount_http,
		&internal_urls,
		&actor.skills,
		&actor.artifact_store,
		&git,
		&actor.memory,
		&actor.workspace,
		&actor.web_fetch,
	);
	actor.internal_urls = internal_urls;
	actor.eval_kernel = eval_kernel;
	actor.git = git;
	actor.session_search = session_search;
	actor.embeddings = embeddings;
	actor.mcp = mcp;
	actor.hooks = hooks;
	actor
}

/// Mount the built-in internal-URL handlers over one session's ports.
/// Shared by the normal session open path and subagent children so both
/// resolve `skill://`, `artifact://`, `git://`, `memory://`, and
/// `http(s)://` identically. Unconditional skill mount mirrors the parent
/// open path; the rest keep host-provided handlers when already present.
fn mount_internal_url_handlers(
	mount_http: bool,
	internal_urls: &Arc<InternalUrlRouter>,
	skills: &Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>,
	artifact_store: &Arc<dyn ArtifactStore>,
	git: &Arc<dyn GitPort>,
	memory: &Arc<dyn MemoryPort>,
	workspace: &Arc<dyn Workspace>,
	web_fetch: &Arc<dyn WebFetchPort>,
) {
	let _ = internal_urls.mount_builtin(
		Arc::new(SkillUrlHandler::new(Arc::clone(skills))) as Arc<dyn InternalUrlHandler>
	);
	if internal_urls.get_handler(ARTIFACT_SCHEME).is_none() {
		let _ = internal_urls
			.mount_builtin(Arc::new(ArtifactUrlHandler::new(Arc::clone(artifact_store)))
				as Arc<dyn InternalUrlHandler>);
	}
	if internal_urls.get_handler("git").is_none() {
		let _ = internal_urls.mount_builtin(
			Arc::new(GitUrlHandler::new(Arc::clone(git))) as Arc<dyn InternalUrlHandler>
		);
	}
	if internal_urls.get_handler("memory").is_none() {
		let cwd = workspace.root().map(std::path::Path::to_path_buf);
		let _ = internal_urls
			.register(Arc::new(crate::internal_url::MemoryUrlHandler::new(Arc::clone(memory), cwd))
				as Arc<dyn InternalUrlHandler>);
	}
	if mount_http {
		for scheme in ["http", "https"] {
			if internal_urls.get_handler(scheme).is_none() {
				let _ = internal_urls.mount_builtin(Arc::new(HttpUrlHandler::new(
					if scheme == "http" { "http" } else { "https" },
					Arc::clone(web_fetch),
				)) as Arc<dyn InternalUrlHandler>);
			}
		}
	}
}

/// Session-search decorator hiding ephemeral subagent journals from
/// `session_search` results and `session_export` while they run.
pub(crate) struct FilteredSessionSearchPort {
	pub(crate) inner: Arc<dyn SessionSearchPort>,
}

#[async_trait]
impl SessionSearchPort for FilteredSessionSearchPort {
	async fn search(
		&self,
		query: &str,
		limit: usize,
		cancel: crate::ports::CancelSignal,
	) -> Result<Vec<SessionHit>> {
		let fetch_limit = limit.saturating_mul(4).max(limit).min(512);
		let mut hits = self.inner.search(query, fetch_limit, cancel).await?;
		hits.retain(|hit| !is_subagent_session_id(&hit.session_id));
		hits.truncate(limit);
		Ok(hits)
	}

	async fn export(
		&self,
		session_id: &str,
		format: SessionExportFormat,
		cancel: crate::ports::CancelSignal,
	) -> Result<String> {
		reject_subagent_session_id(session_id)?;
		self.inner.export(session_id, format, cancel).await
	}
}

/// Host implementation of the `task` spawner seam: runs one isolated
/// child `SessionActor` turn (persisted parent-linked journal, parent workspace
/// bundle, registry subset, role system prompt, parent cancel cascade)
/// and returns its outcome. Child events are not forwarded to the parent
impl AppHostSpawner {
	fn hooks_snapshot(&self) -> Arc<HookPipeline> {
		self
			.hooks
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone()
	}
}

/// Removes a child session's registry entry on drop — including
/// when the spawn future is cancelled mid-await (cleanup placed
/// after the await would leak the entry and its retained pipeline).
struct ChildHookRegistration {
	registry: Arc<Mutex<HashMap<String, Arc<HookPipeline>>>>,
	child_id: String,
}

impl Drop for ChildHookRegistration {
	fn drop(&mut self) {
		self
			.registry
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.remove(&self.child_id);
	}
}

struct AppHostSpawner {
	live_config:           Arc<std::sync::RwLock<crate::config::AppConfig>>,
	model:                 Arc<dyn ModelGateway>,
	policy:                Arc<dyn Policy>,
	approval:              Arc<dyn ApprovalPort>,
	session_log:           Arc<dyn SessionLog>,
	skills:                Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>,
	/// Shared with `AppHost::hooks` so `set_hooks` after the spawner was
	/// created still applies to subsequent subagent spawns.
	hooks:                 Arc<Mutex<Arc<HookPipeline>>>,
	/// Shared with AppHost: live per-session pipelines for parent
	/// lookup + child registration during subagent spawns.
	active_hook_pipelines: Arc<Mutex<HashMap<String, Arc<HookPipeline>>>>,
	config:                EngineConfig,
	model_windows:         Arc<std::sync::RwLock<HashMap<String, u64>>>,
	eval_kernel:           Option<Arc<dyn EvalKernelPort>>,
}

struct SubagentBridgeState {
	child_id:  String,
	progress:  ToolProgress,
	last_text: String,
	deltas:    String,
	usage:     Option<ModelUsage>,
	finish_tx: Option<oneshot::Sender<SubagentOutcome>>,
}

impl SubagentBridgeState {
	/// Latest assistant text available for a salvage envelope: streamed
	/// deltas of the in-flight reply, else the last completed reply.
	fn partial_text(&self) -> String {
		if !self.deltas.trim().is_empty() {
			self.deltas.clone()
		} else {
			self.last_text.clone()
		}
	}

	fn take_partial_text(&mut self) -> String {
		if !self.deltas.trim().is_empty() {
			std::mem::take(&mut self.deltas)
		} else {
			self.last_text.clone()
		}
	}
}

/// Byte budget for one child tool progress line's summary (~120 bytes on
/// a UTF-8 char boundary).
const SUBAGENT_PROGRESS_SUMMARY_MAX_BYTES: usize = 120;

/// Short display id for child progress lines: the first 8 hex digits of
/// the `s-sub-<uuid>` suffix, so the parent UI never shows the internal
/// `[s-sub-<uuid>]` prefix. Non-subagent ids pass through unchanged.
pub(crate) fn short_subagent_id(child_id: &str) -> &str {
	let suffix = child_id
		.strip_prefix(SUBAGENT_SESSION_PREFIX)
		.unwrap_or(child_id);
	suffix.get(..8).unwrap_or(suffix)
}

/// Formats one child tool progress line: `[{short_id}] {summary}`. The
/// tool's own `args_summary` already starts with its name and is preferred;
/// when it is empty (or unknown tool) fall back to the bare tool name, never
/// concatenating both. Truncation lands on a char boundary near 120 bytes.
pub(crate) fn subagent_progress_line(child_id: &str, name: &str, args_summary: &str) -> String {
	let summary = args_summary.trim();
	let text = if summary.is_empty() {
		name.trim()
	} else {
		summary
	};
	let end = crate::args::floor_char_boundary(text, SUBAGENT_PROGRESS_SUMMARY_MAX_BYTES);
	format!("[{}] {}\n", short_subagent_id(child_id), &text[..end])
}

struct SubagentBridgeSink {
	state: Arc<Mutex<SubagentBridgeState>>,
}

impl EventSink for SubagentBridgeSink {
	fn emit(&self, event: AgentEvent) {
		match event {
			AgentEvent::AssistantDelta { text, .. } => {
				let mut state = self
					.state
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				state.deltas.push_str(&text);
			},
			AgentEvent::AssistantMessage { text, usage, .. } => {
				let mut state = self
					.state
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				if let Some(usage) = &usage {
					crate::ports::add_usage(&mut state.usage, usage);
				}
				state.deltas.clear();
				if !text.trim().is_empty() {
					state.last_text = text;
				}
			},
			AgentEvent::ToolStarted { name, args_summary, .. } => {
				let state = self
					.state
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				let line = subagent_progress_line(&state.child_id, &name, &args_summary);
				state.progress.report(line);
			},
			AgentEvent::TurnFinished { status, error, summary, .. } => {
				let mut state = self
					.state
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				let usage = summary
					.and_then(|summary| summary.usage)
					.or_else(|| state.usage.clone());
				let partial_text = state.take_partial_text();
				let text = if status == TurnStatus::Completed {
					std::mem::take(&mut state.last_text)
				} else {
					String::new()
				};
				let outcome = SubagentOutcome {
					status,
					error,
					text,
					partial_text,
					usage,
					child_session_id: Some(state.child_id.clone()),
					external_content: false,
				};
				if let Some(tx) = state.finish_tx.take() {
					let _ = tx.send(outcome);
				}
			},
			AgentEvent::ContextCompacted { usage: Some(usage), .. } => {
				let mut state = self
					.state
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner);
				crate::ports::add_usage(&mut state.usage, &usage);
			},
			_ => {},
		}
	}
}

/// Total billed usage folded from a child journal for the incomplete
/// spawn path (no `TurnFinished` summary to prefer): every assistant
/// row — including synthetic accounting rows the live projection skips
/// (nested subagent usage, pending-attempt billing) — plus compaction
/// summarizer usage. The child journal holds exactly this one spawn's
/// turn, so the fold needs no turn filtering.
fn journal_usage(events: &[JournalEvent]) -> Option<ModelUsage> {
	let mut usage: Option<ModelUsage> = None;
	for event in events {
		match &event.kind {
			EventKind::AssistantMessage { data, .. } => {
				if let Some(usage_row) = &data.usage {
					crate::ports::add_usage(&mut usage, usage_row);
				}
			},
			EventKind::ContextCompacted { usage: Some(usage_row), .. } => {
				crate::ports::add_usage(&mut usage, usage_row);
			},
			_ => {},
		}
	}
	usage
}

fn incomplete_outcome_from_state(
	state: &Arc<Mutex<SubagentBridgeState>>,
	error: ApiError,
) -> SubagentOutcome {
	let state = state
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	let status = if error.code == ErrorCode::Cancelled {
		TurnStatus::Cancelled
	} else {
		TurnStatus::Failed
	};
	SubagentOutcome {
		status,
		error: Some(error),
		text: String::new(),
		partial_text: state.partial_text(),
		usage: state.usage.clone(),
		child_session_id: Some(state.child_id.clone()),
		external_content: false,
	}
}

#[async_trait]
impl SubagentSpawner for AppHostSpawner {
	async fn spawn(&self, request: SubagentRequest) -> Result<SubagentOutcome> {
		let SubagentRequest {
			parent_session_id,
			parent_model,
			parent_max_steps,
			parent_thinking_level,
			role,
			prompt,
			context,
			spawn_depth,
			allowed_tools,
			child_task,
			cancel: parent_cancel,
			progress,
			mut ports,
			permit,
		} = request;
		// Host fallback only for the optional eval kernel; every parent
		// workspace port arrives from the invoking ToolContext.
		ports.eval_kernel = ports
			.eval_kernel
			.clone()
			.or_else(|| self.eval_kernel.clone());
		let base = match child_task {
			Some(task) => crate::tools::default_registry().with_tool(task),
			None => crate::tools::default_registry(),
		};
		let allowed: Vec<&str> = allowed_tools.iter().map(String::as_str).collect();
		let registry = Arc::new(base.subset(&allowed)?);
		// Explorer rides the configured fast slot; both roles fall back to
		// the parent turn's model before asking the gateway for its
		// default (first listed) model.
		let parent_model = parent_model.trim();
		let fast_model = self
			.live_config
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.compaction_fast_model
			.clone()
			.filter(|id| !id.trim().is_empty())
			.or_else(|| self.config.fast_model.clone());
		let model = match role {
			AgentRole::Explorer => fast_model
				.filter(|id| !id.trim().is_empty())
				.or_else(|| (!parent_model.is_empty()).then(|| parent_model.to_string())),
			_ => (!parent_model.is_empty()).then(|| parent_model.to_string()),
		};
		let model = match model {
			Some(model) => model,
			None => {
				let models = self.model.list_models().await?;
				models
					.into_iter()
					.find(|info| !info.id.trim().is_empty())
					.map(|info| info.id)
					.ok_or_else(|| {
						ApiError::new(ErrorCode::Unavailable, "no model available for subagent")
					})?
			},
		};
		let child_id = unique_id("s-sub");
		let workspace_name = if ports.workspace_name.trim().is_empty() {
			self.config.default_workspace.clone()
		} else {
			ports.workspace_name.clone()
		};
		let effective = self
			.live_config
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone();
		let mut config = self.config.clone();
		if effective != config.app_config {
			config.apply_app_config(&effective);
		}
		config.live_config = Arc::clone(&self.live_config);
		config.system_prompt = role.system_prompt().to_string();
		if let Some((soft_cap, hard_cap)) = config
			.subagents
			.caps(role, parent_max_steps.unwrap_or(effective.execution_max_steps))
		{
			config.max_steps = config.max_steps.min(hard_cap);
			config.subagents.soft_cap = Some(soft_cap);
		}
		tracing::info!(
			ev = "subagent.spawn",
			parent = %parent_session_id,
			child = %child_id,
			role = role.as_str(),
			depth = spawn_depth,
		);
		let prompt_text = match context {
			Some(context) if !context.trim().is_empty() => {
				format!("Context:\n{context}\n\nTask:\n{prompt}")
			},
			_ => prompt,
		};
		// Reviewer inherits the parent's thinking level at the same model
		// (role-profile rule); other roles keep the provider default.
		let inherited_thinking = if role == AgentRole::Reviewer && model.as_str() == parent_model {
			parent_thinking_level.filter(|level| !level.trim().is_empty())
		} else {
			None
		};
		let prompt = TurnPromptInput {
			prompt_id: unique_id("p"),
			text: prompt_text,
			model,
			attachments: Vec::new(),
			thinking_level: inherited_thinking,
			max_output_tokens: None,
		};
		let (finish_tx, finish_rx) = oneshot::channel();
		let bridge_state = Arc::new(Mutex::new(SubagentBridgeState {
			child_id: child_id.clone(),
			progress,
			last_text: String::new(),
			deltas: String::new(),
			usage: None,
			finish_tx: Some(finish_tx),
		}));
		let sink: Arc<dyn EventSink> =
			Arc::new(SubagentBridgeSink { state: Arc::clone(&bridge_state) });
		let cancel_slot: CancelSlot = Arc::new(Mutex::new(None));
		// Inherit the parent actor's composed pipeline (project
		// hooks + kill-switch) when known; subagents must not evade
		// project deny/ask/shell rules by delegation. Fallback is a
		// per-child fork of the base snapshot.
		let hooks = self
			.active_hook_pipelines
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.get(&parent_session_id)
			.cloned()
			.unwrap_or_else(|| Arc::new(self.hooks_snapshot().forked_for_session()));
		let registry_child_id = child_id.clone();
		self
			.active_hook_pipelines
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.insert(child_id.clone(), Arc::clone(&hooks));
		let _registration = ChildHookRegistration {
			registry: Arc::clone(&self.active_hook_pipelines),
			child_id: registry_child_id,
		};
		let supervisor = SubagentSupervisor {
			child_id,
			parent_session_id: parent_session_id.clone(),
			session_log: Arc::clone(&self.session_log),
			workspace_name,
			ports,
			config,
			model_gateway: Arc::clone(&self.model),
			policy: Arc::clone(&self.policy),
			approval: Arc::clone(&self.approval),
			sink,
			bridge_state,
			finish_rx,
			cancel_slot,
			model_windows: Arc::clone(&self.model_windows),
			registry,
			prompt,
			parent_cancel,
			permit,
			skills: Arc::clone(&self.skills),
			hooks,
		};
		let (outcome_tx, outcome_rx) = oneshot::channel::<Result<SubagentOutcome>>();
		tokio::spawn(async move {
			let outcome = supervise_subagent(supervisor).await;
			let _ = outcome_tx.send(outcome);
		});
		let outcome_result = outcome_rx
			.await
			.map_err(|_| ApiError::internal("subagent supervisor dropped outcome"));
		outcome_result?
	}
}

struct SubagentSupervisor {
	child_id:          String,
	parent_session_id: String,
	session_log:       Arc<dyn SessionLog>,
	workspace_name:    String,
	ports:             SubagentPorts,
	config:            EngineConfig,
	model_gateway:     Arc<dyn ModelGateway>,
	policy:            Arc<dyn Policy>,
	approval:          Arc<dyn ApprovalPort>,
	sink:              Arc<dyn EventSink>,
	bridge_state:      Arc<Mutex<SubagentBridgeState>>,
	finish_rx:         oneshot::Receiver<SubagentOutcome>,
	cancel_slot:       CancelSlot,
	model_windows:     Arc<std::sync::RwLock<HashMap<String, u64>>>,
	registry:          Arc<crate::ports::ToolRegistry>,
	prompt:            TurnPromptInput,
	parent_cancel:     crate::ports::CancelSignal,
	permit:            tokio::sync::OwnedSemaphorePermit,
	skills:            Arc<std::sync::RwLock<crate::skills::SkillSnapshot>>,
	hooks:             Arc<HookPipeline>,
}

/// Detached child lifecycle: create the persisted parent-linked child
/// journal, build actor, prompt, bounded finish/cancel/join race,
/// shutdown join, release the semaphore permit. The journal stays in
/// the shared log for drill-in (cascade-deleted with the parent).
/// Dropping the caller's spawn future never skips cleanup; the caller
/// only loses the outcome oneshot receiver.
async fn supervise_subagent(supervisor: SubagentSupervisor) -> Result<SubagentOutcome> {
	let SubagentSupervisor {
		child_id,
		parent_session_id,
		session_log,
		workspace_name,
		ports,
		config,
		model_gateway,
		policy,
		approval,
		sink,
		bridge_state,
		finish_rx,
		cancel_slot,
		model_windows,
		registry,
		prompt,
		parent_cancel,
		permit,
		skills,
		hooks,
	} = supervisor;
	if let Err(error) = session_log
		.create_child(&child_id, &workspace_name, &parent_session_id)
		.await
	{
		drop(permit);
		return Err(error);
	}
	let opened = match session_log.open_writer(&child_id).await {
		Ok(opened) => opened,
		Err(error) => {
			ports.artifact_store.dispose_session(&child_id).await;
			ports.git.dispose_session(&child_id).await;
			if let Some(eval_kernel) = &ports.eval_kernel {
				eval_kernel.dispose_session(&child_id).await;
			}
			let _ = session_log.delete(&child_id).await;
			drop(permit);
			return Err(error);
		},
	};
	let OpenedSession { writer, .. } = opened;
	let session_ports = SessionPorts {
		ask: Arc::clone(&ports.ask),
		web_search: Arc::clone(&ports.web_search),
		web_fetch: Arc::clone(&ports.web_fetch),
		memory: Arc::clone(&ports.memory),
		skills,
		artifact_store: Arc::clone(&ports.artifact_store),
		internal_urls: ports.internal_urls.without_schemes(&["http", "https"]),
		eval_kernel: ports.eval_kernel.clone(),
		git: Arc::clone(&ports.git),
		session_search: Arc::clone(&ports.session_search),
		embeddings: Arc::clone(&ports.embeddings),
		// Subagents are MCP-excluded (roles never name `mcp__*`
		// tools); children keep the default unavailable port so any
		// future accidental naming fails closed at the gate.
		mcp: Arc::new(UnavailableMcpPort),
		hooks,
	};
	let finish_wait = Duration::from_secs(config.app_config.subagents_finish_timeout_secs.max(1));
	let hard_step_cap = config.max_steps;
	let mut child_actor = SessionActor::new(
		child_id.clone(),
		now_ms(),
		writer,
		Vec::new(),
		HashMap::new(),
		None,
		Vec::new(),
		model_gateway,
		Arc::clone(&ports.workspace),
		workspace_name,
		Arc::clone(&ports.shell),
		Arc::clone(&ports.file_search),
		policy,
		approval,
		Arc::clone(&sink),
		config,
		model_windows,
		Arc::clone(&cancel_slot),
		registry,
	);
	child_actor.hard_step_cap = Some(hard_step_cap);
	let actor = open_session_actor(false, child_actor, session_ports);
	ports.artifact_store.session_opened(&child_id).await;
	let (tx, rx) = mpsc::channel(16);
	let mut join = tokio::spawn(actor.run(rx));
	let (reply_tx, reply_rx) = oneshot::channel();
	let prompt_result = match tx
		.send(ActorCommand::Prompt { input: prompt, reply: reply_tx })
		.await
	{
		Ok(()) => match reply_rx.await {
			Ok(result) => result.map(|_| ()),
			Err(_) => Err(ApiError::internal("subagent actor dropped prompt reply")),
		},
		Err(_) => Err(ApiError::internal("subagent actor is not running")),
	};
	let mut finish_rx = finish_rx;
	let (outcome, join_finished) = match prompt_result {
		Ok(()) => {
			wait_for_subagent_turn_within(
				&mut finish_rx,
				&mut join,
				&cancel_slot,
				parent_cancel,
				finish_wait,
			)
			.await
		},
		Err(error) => (Err(error), false),
	};
	if !join_finished {
		signal_cancel(&cancel_slot);
		let (shutdown_tx, shutdown_rx) = oneshot::channel();
		if tx
			.send(ActorCommand::Shutdown { reply: shutdown_tx })
			.await
			.is_ok()
		{
			let _ = tokio::time::timeout(SUBAGENT_SHUTDOWN_WAIT, shutdown_rx).await;
		}
		if tokio::time::timeout(SUBAGENT_SHUTDOWN_WAIT, &mut join)
			.await
			.is_err()
		{
			join.abort();
			let _ = join.await;
		}
	}
	let mut converted = match outcome {
		Ok(outcome) => Ok(outcome),
		Err(error) => {
			let mut outcome = incomplete_outcome_from_state(&bridge_state, error);
			// The child actor is stopped by now (joined/aborted above),
			// so its journal can be reopened read-side to fold the usage
			// the live bridge missed: synthetic rows never reach the
			// sink, and a lost `TurnFinished` means no summary either.
			// Any open failure — and a mid-corrupt journal, whose reopen
			// yields only a valid-prefix fold that would under-report
			// rows the bridge saw live — keeps the bridge usage.
			if let Ok(opened) = session_log.open_writer(&child_id).await {
				if !opened.corrupt {
					if let Some(usage) = journal_usage(&opened.events) {
						outcome.usage = Some(usage);
					}
				}
			}
			Ok(outcome)
		},
	};
	// Propagate child-side external-content taint to the parent's
	// `task` result so a subagent cannot launder fetched/MCP content
	// past the memory gate.
	if let Ok(outcome) = converted.as_mut() {
		if let Ok(opened) = session_log.open_writer(&child_id).await {
			if !opened.corrupt {
				outcome.external_content =
					crate::text_safety::events_contain_external_content(&opened.events);
			}
		}
	}
	// If the parent was deleted while this child ran, the cascade
	// could not take the still-locked child journal; sweep it now
	// that the actor (and its flock) is gone.
	if let Ok(sessions) = session_log.list().await {
		if !sessions
			.iter()
			.any(|summary| summary.id == parent_session_id)
		{
			let _ = session_log.delete(&child_id).await;
		}
	}
	ports.artifact_store.session_closed(&child_id).await;
	ports.artifact_store.dispose_session(&child_id).await;
	ports.git.dispose_session(&child_id).await;
	if let Some(eval_kernel) = &ports.eval_kernel {
		eval_kernel.dispose_session(&child_id).await;
	}
	drop(permit);
	converted
}

/// Bounded race for the child turn outcome: `TurnFinished`, unexpected
/// actor exit (`join`), parent cancel forwarding, and a finite deadline.

async fn wait_for_subagent_turn_within(
	finish_rx: &mut oneshot::Receiver<SubagentOutcome>,
	join: &mut tokio::task::JoinHandle<()>,
	cancel_slot: &CancelSlot,
	mut parent_cancel: crate::ports::CancelSignal,
	wait: Duration,
) -> (Result<SubagentOutcome>, bool) {
	let deadline = tokio::time::Instant::now() + wait;
	let mut cancel_forwarded = false;
	loop {
		tokio::select! {
			finished = &mut *finish_rx => {
				return (match finished {
					Ok(outcome) => Ok(outcome),
					Err(_) => Err(ApiError::internal("subagent turn ended without a result")),
				}, false);
			},
			_ = &mut *join => {
				return (
					Err(ApiError::internal("subagent actor exited without a result")),
					true,
				);
			},
			_ = wait_cancelled(&mut parent_cancel), if !cancel_forwarded => {
				cancel_forwarded = true;
				signal_cancel(cancel_slot);
			},
			_ = tokio::time::sleep_until(deadline) => {
				signal_cancel(cancel_slot);
				return (
					Err(ApiError::new(
						ErrorCode::Timeout,
						"subagent turn timed out waiting for finish",
					)),
					false,
				);
			},
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn summary(id: &str, parent: Option<&str>) -> SessionSummary {
		SessionSummary {
			id:                id.to_string(),
			created_at:        0,
			workspace:         "ws".to_string(),
			title:             None,
			last_activity_at:  None,
			file_size_bytes:   None,
			message_count:     None,
			model:             None,
			pinned:            false,
			archived:          false,
			fork_of:           None,
			parent_session_id: parent.map(str::to_string),
			last_turn_status:  None,
			corrupt:           false,
		}
	}

	#[test]
	fn root_session_resolution_follows_parent_chain() {
		let sessions = vec![
			summary("s-root", None),
			summary("s-sub-a", Some("s-root")),
			summary("s-sub-b", Some("s-sub-a")),
			summary("s-other", None),
		];
		assert_eq!(root_session_id_in(&sessions, "s-root").as_deref(), Some("s-root"));
		assert_eq!(root_session_id_in(&sessions, "s-sub-a").as_deref(), Some("s-root"));
		assert_eq!(root_session_id_in(&sessions, "s-sub-b").as_deref(), Some("s-root"));
		assert_eq!(root_session_id_in(&sessions, "s-missing").as_deref(), Some("s-missing"));
		assert_eq!(root_session_id_in(&sessions, "s-sub-lost"), None);
	}

	#[test]
	fn root_switch_clears_only_between_distinct_roots() {
		assert!(root_switch_clears_allow_always(Some("s-a"), "s-b"));
		assert!(root_switch_clears_allow_always(None, "s-b"));
		assert!(!root_switch_clears_allow_always(Some("s-a"), "s-a"));

		// Drill-in child and return to its owning root keep the cache;
		// switching from a drilled-in child to another root clears it,
		// as does opening a child of a different root (resolved through
		// the parent chain, never unconditionally exempted).
		let sessions = vec![
			summary("s-root", None),
			summary("s-sub-child", Some("s-root")),
			summary("s-other", None),
			summary("s-sub-other", Some("s-other")),
		];
		let previous_root = root_session_id_in(&sessions, "s-sub-child");
		assert!(!root_switch_clears_allow_always(previous_root.as_deref(), "s-root"));
		assert!(root_switch_clears_allow_always(previous_root.as_deref(), "s-other"));
		let other_child_root = root_session_id_in(&sessions, "s-sub-other");
		assert!(root_switch_clears_allow_always(
			previous_root.as_deref(),
			other_child_root.as_deref().unwrap_or("s-sub-other")
		));
	}

	#[test]
	fn bridge_sink_accumulates_compaction_usage_for_incomplete_outcome() {
		let state = Arc::new(Mutex::new(SubagentBridgeState {
			child_id:  "s-sub-test".to_string(),
			progress:  ToolProgress::noop(),
			last_text: String::new(),
			deltas:    String::new(),
			usage:     None,
			finish_tx: None,
		}));
		let sink = SubagentBridgeSink { state: Arc::clone(&state) };
		sink.emit(AgentEvent::ContextCompacted {
			session_id:          "s-sub-test".to_string(),
			seq:                 7,
			ts:                  0,
			summary:             "summary".to_string(),
			compacted_until_seq: 6,
			tokens_before:       100,
			tokens_after:        40,
			model:               None,
			usage:               Some(ModelUsage {
				input_tokens: Some(70),
				output_tokens: Some(30),
				..ModelUsage::default()
			}),
			context:             None,
		});
		let outcome = incomplete_outcome_from_state(&state, ApiError::cancelled());
		let usage = outcome.usage.expect("compaction usage salvaged");
		assert_eq!(usage.input_tokens, Some(70), "{usage:?}");
		assert_eq!(usage.output_tokens, Some(30), "{usage:?}");
	}

	#[test]
	fn journal_usage_folds_synthetic_compaction_and_normal_rows() {
		use crate::domain::AssistantMessageData;

		fn usage(into: &mut Option<ModelUsage>, input: u64, output: u64) {
			crate::ports::add_usage(into, &ModelUsage {
				input_tokens: Some(input),
				output_tokens: Some(output),
				..ModelUsage::default()
			});
		}
		let mut synthetic_usage: Option<ModelUsage> = None;
		usage(&mut synthetic_usage, 11, 33);
		let mut compaction_usage: Option<ModelUsage> = None;
		usage(&mut compaction_usage, 7, 3);
		let mut normal_usage: Option<ModelUsage> = None;
		usage(&mut normal_usage, 5, 2);
		let events = vec![
			JournalEvent {
				seq:      2,
				event_id: "e2".to_string(),
				ts:       0,
				kind:     EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data:    AssistantMessageData {
						text:       String::new(),
						tool_calls: Vec::new(),
						reasoning:  String::new(),
						usage:      synthetic_usage,
						model:      Some("m".to_string()),
						synthetic:  true,
						step_index: 1,
					},
				},
			},
			JournalEvent {
				seq:      3,
				event_id: "e3".to_string(),
				ts:       0,
				kind:     EventKind::ContextCompacted {
					summary:             "summary".to_string(),
					compacted_until_seq: 2,
					tokens_before:       100,
					tokens_after:        40,
					model:               None,
					usage:               compaction_usage,
				},
			},
			JournalEvent {
				seq:      4,
				event_id: "e4".to_string(),
				ts:       0,
				kind:     EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data:    AssistantMessageData {
						text:       "report".to_string(),
						tool_calls: Vec::new(),
						reasoning:  String::new(),
						usage:      normal_usage,
						model:      Some("m".to_string()),
						synthetic:  false,
						step_index: 2,
					},
				},
			},
		];
		let folded = journal_usage(&events).expect("usage folded");
		assert_eq!(folded.input_tokens, Some(23), "{folded:?}");
		assert_eq!(folded.output_tokens, Some(38), "{folded:?}");
	}
}
