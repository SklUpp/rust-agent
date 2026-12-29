use std::{
	collections::HashMap,
	sync::{Arc, Mutex},
};

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::{
	domain::{
		ApiError, ContextUsage, ErrorCode, EventKind, Result, SessionSnapshot, unique_id,
		validate_session_id,
	},
	engine::{
		CancelSlot, EngineConfig, SESSION_STATUS_TIMEOUT, SessionActor, clean_title,
		close_active_session, project_journal_event, status_view_with_timeout,
	},
	hooks::HookPipeline,
	ports::{
		ARTIFACT_SCHEME, ApprovalPort, ArtifactStore, ArtifactUrlHandler, AskPort, EvalKernelPort,
		EventSink, FileSearch, GitPort, GitUrlHandler, HttpUrlHandler, InternalUrlHandler,
		InternalUrlRouter, MemoryPort, ModelGateway, OpenedSession, Policy, SessionLog,
		SessionSearchPort, Shell, SkillUrlHandler, UnavailableArtifactStore, UnavailableAskPort,
		UnavailableGitPort, UnavailableMemoryPort, UnavailableSessionSearchPort,
		UnavailableWebFetchPort, UnavailableWebSearchPort, WebFetchPort, WebSearchPort, Workspace,
		WorkspaceBundle, WorkspaceResolver,
	},
	protocol::{
		ApprovalRespondParams, AskRespondParams, EmptyResult, ModelsListResult, PolicySetParams,
		PolicySetResult, QueueDropParams, QueueDropResult, QueueEntryResult, QueueListParams,
		QueueListResult, SessionCreateParams, SessionDeleteParams, SessionDeleteResult,
		SessionForkParams, SessionLimits, SessionListResult, SessionOpenParams, SessionRenameParams,
		SessionRenameResult, SessionResult, SessionRewindParams, SessionRewindResult,
		SessionStatusParams, SessionStatusResult, TurnCancelParams, TurnPromptParams,
		TurnPromptResult, invalid_method, parse_params, result_value,
	},
	queue::{ActiveSession, ActorCommand, QueuedPromptView, TurnPromptInput},
	todo::TodoPhase,
};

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
	session_search:     Mutex<Option<Arc<dyn SessionSearchPort>>>,
	registry:           Mutex<Option<Arc<crate::ports::ToolRegistry>>>,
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
			session_search: Mutex::new(None),
			registry: Mutex::new(None),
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

	/// Install (or clear) the host session-search port used by the
	/// `session_search` / `session_export` tools. Hosts call this once
	/// after construction; actors opened afterwards snapshot the port.
	pub fn set_session_search(&self, port: Option<Arc<dyn SessionSearchPort>>) {
		*self
			.session_search
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = port;
	}

	/// Install (or clear) the per-session tool registry override.
	/// Actors opened afterwards snapshot it; `None` restores the
	/// host default (full shared registry).
	pub fn set_tool_registry(&self, registry: Option<Arc<crate::ports::ToolRegistry>>) {
		*self
			.registry
			.lock()
			.unwrap_or_else(|poison| poison.into_inner()) = registry;
	}

	fn tool_registry_port(&self) -> Arc<crate::ports::ToolRegistry> {
		let configured = self
			.registry
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone();
		configured.unwrap_or_else(crate::tools::shared_registry_arc)
	}

	fn session_search_port(&self) -> Arc<dyn SessionSearchPort> {
		let configured = self
			.session_search
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.clone();
		configured.unwrap_or_else(|| Arc::new(UnavailableSessionSearchPort))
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
				result_value(SessionResult { session: snapshot, limits: SessionLimits::current() })
			},
			"session.open" => {
				let params: SessionOpenParams = parse_params(params)?;
				validate_session_id(&params.session_id)?;
				let _lifecycle = self.lifecycle_gate.lock().await;
				self.close_active().await;
				let snapshot = self.open_session(&params.session_id).await?;
				result_value(SessionResult { session: snapshot, limits: SessionLimits::current() })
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
				result_value(SessionResult { session: snapshot, limits: SessionLimits::current() })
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
			"policy.set" => {
				let params: PolicySetParams = parse_params(params)?;
				let mode: crate::policy::PermissionMode =
					serde_json::from_value(Value::String(params.mode.clone())).map_err(|_| {
						ApiError::invalid_request(format!("unknown permission mode: {}", params.mode))
					})?;
				self
					.policy
					.set_permission_mode(mode)
					.map_err(|error| ApiError::conflict(format!("policy.set rejected: {error}")))?;
				result_value(PolicySetResult {
					mode: serde_json::to_string(&mode)
						.map_err(|_| ApiError::internal("policy mode serialize failed"))?
						.trim_matches('"')
						.to_string(),
				})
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
			self.config.clone(),
			self.model_windows.clone(),
			cancel_slot.clone(),
			self.tool_registry_port(),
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
		// Built-in git/http handlers over the actor's ports; a
		// host-provided bundle router may already carry its own.
		if internal_urls.get_handler("git").is_none() {
			let _ = internal_urls.mount_builtin(
				Arc::new(GitUrlHandler::new(Arc::clone(&git))) as Arc<dyn InternalUrlHandler>
			);
		}
		// Built-in memory handler bound to the workspace cwd; `memory` is
		// not reserved so a host-provided handler wins (`get_handler` guard).
		if internal_urls.get_handler("memory").is_none() {
			let cwd = actor.workspace.root().map(std::path::Path::to_path_buf);
			let _ = internal_urls.register(Arc::new(crate::internal_url::MemoryUrlHandler::new(
				self.memory_port(),
				cwd,
			)) as Arc<dyn InternalUrlHandler>);
		}
		for scheme in ["http", "https"] {
			if internal_urls.get_handler(scheme).is_none() {
				let _ = internal_urls.mount_builtin(Arc::new(HttpUrlHandler::new(
					if scheme == "http" { "http" } else { "https" },
					Arc::clone(&actor.web_fetch),
				)) as Arc<dyn InternalUrlHandler>);
			}
		}
		actor.internal_urls = internal_urls;
		actor.eval_kernel = eval_kernel;
		actor.git = git;
		actor.session_search = self.session_search_port();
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
