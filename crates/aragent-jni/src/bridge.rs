//! Host-testable bridge between the Kotlin runtime and [`RpcHost`].
//!
//! No JNI types cross this module, so the whole lifecycle (init, command
//! dispatch, snapshots, foreground state, shutdown) runs in a normal Rust test
//! on Linux. [`crate::jni`] only converts strings/objects and wraps calls in
//! `catch_unwind`.

use std::{
	collections::{BTreeMap, HashSet, VecDeque},
	panic::{AssertUnwindSafe, catch_unwind},
	path::{Path, PathBuf},
	sync::{
		Arc, Condvar, Mutex,
		atomic::{AtomicBool, Ordering},
	},
	thread,
	time::Duration,
};

use aragent::{
	Error,
	agent::AgentRunner,
	approve::ApprovalMode,
	auth::{error::redact, known_secrets},
	catalog::Catalog,
	config::{Config, ProviderConfig},
	prompts,
	rpc::{
		RpcHost,
		input::Inbound,
		session::{FrameSink, RpcLaunch, SteerFn, SteeringMessage},
		types::parse_control_frame,
	},
	runtime::{self, PiAgentRunner},
	session::SessionOptions,
	skills::{self, LoadOptions, SkillSnapshot},
};
use pi_agent::ContentPart;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::logcat;
/// Stable controlling-client id; one bridge is one client (D56).
pub const CLIENT_ID: &str = "jni";
const DEFAULT_PROVIDER: &str = "router";

/// `initRuntime` config, camelCase so Kotlin passes it unchanged.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeConfig {
	workspace_dir: PathBuf,
	#[serde(default)]
	config_dir:    Option<PathBuf>,
	#[serde(default)]
	agent_db:      Option<PathBuf>,
	#[serde(default)]
	sessions_dir:  Option<PathBuf>,
	/// Rotating file log destination; defaults to the sibling `logs` directory
	/// of `configDir` so Kotlin needs no extra contract field.
	#[serde(default)]
	log_dir:       Option<PathBuf>,
	#[serde(default)]
	router_state_dir: Option<PathBuf>,
	#[serde(default)]
	router_base_url: Option<String>,
	api_key:          Option<String>,
	#[serde(default)]
	management_secret: Option<String>,
	#[serde(default)]
	model:    Option<String>,
	#[serde(default)]
	provider: Option<String>,
	#[serde(default)]
	thinking: Option<String>,
	#[serde(default)]
	approval_mode: Option<String>,
	#[serde(default)]
	max_turns:    Option<usize>,
	#[serde(default)]
	max_time_ms:  Option<u64>,
	#[serde(default)]
	no_session:   Option<bool>,
	#[serde(default)]
	session_id:   Option<String>,
}

/// In-process command bridge used by JNI and host tests.
pub struct Bridge {
	host:       Mutex<Option<RpcHost>>,
	/// Latest foreground state, applied when a host starts after the signal.
	foreground: AtomicBool,
}

impl Bridge {
	#[must_use]
	pub const fn new() -> Self {
		Self { host: Mutex::new(None), foreground: AtomicBool::new(true) }
	}

	/// Start a runtime and attach `sink` for every outgoing frame. Returns the
	/// JSON envelope `{"ok":true}` or `{"ok":false,"error":...}`.
	pub fn init_runtime(&self, config_json: &str, sink: Arc<dyn FrameSink>) -> String {
		logcat::install_panic_hook();
		match self.try_init(config_json, sink) {
			Ok(()) => ok_json(),
			Err(error) => {
				logcat::error("AragentJni", &format!("init_runtime failed: {error}"));
				error_json(error.to_string())
			},
		}
	}

	fn try_init(&self, config_json: &str, sink: Arc<dyn FrameSink>) -> aragent::Result<()> {
		let mut slot = self.host.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		if slot.is_some() {
			return Err(Error::new("already initialized (D56)"));
		}
		let config: RuntimeConfig = serde_json::from_str(config_json)
			.map_err(|error| Error::new(format!("invalid runtime config: {error}")))?;
		config.init_logging();
		logcat::info(
			"AragentJni",
			&format!(
				"init_runtime workspace={} provider={} model={} approval={} routerUrl={} noSession={}",
				config.workspace_dir.display(),
				config.provider.as_deref().unwrap_or("<auto>"),
				config.model.as_deref().unwrap_or("<default>"),
				config.approval_mode.as_deref().unwrap_or("<host_default>"),
				config.router_base_url.as_deref().unwrap_or("<none>"),
				config.no_session.unwrap_or(false),
			),
		);
		let host = config.build_host(sink)?;
		host.set_foreground_active(self.foreground.load(Ordering::SeqCst));
		*slot = Some(host);
		logcat::info("AragentJni", "init_runtime succeeded");
		Ok(())
	}

	/// Dispatch one inbound frame. Control replies (`extension_ui_response`,
	/// `host_tool_result`, `host_tool_update`) route through the control path;
	/// everything else is a command. The response (and every event) goes to the
	/// sink supplied at init; the envelope only reports acceptance.
	pub fn send_command(&self, raw: &str) -> String {
		let value: Value = match serde_json::from_str(raw) {
			Ok(value) => value,
			Err(error) => {
				logcat::warn("AragentJni", &format!("invalid command JSON: {error}"));
				return error_json(format!("invalid command JSON: {error}"));
			},
		};
		let cmd_type = value
			.get("type")
			.and_then(Value::as_str)
			.unwrap_or("<unknown>")
			.to_string();
		let cmd_id = value.get("id").and_then(Value::as_str).unwrap_or("-").to_string();
		let is_control = matches!(
			cmd_type.as_str(),
			"extension_ui_response" | "host_tool_result" | "host_tool_update"
		);
		let mut slot = self.host.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let Some(host) = slot.as_mut() else {
			logcat::warn(
				"AragentJni",
				&format!("send_command({cmd_type}) while runtime not initialized"),
			);
			return error_json("runtime not initialized");
		};
		logcat::debug("AragentRpc", &format!("-> {cmd_type} id={cmd_id} control={is_control}"));
		let result = if is_control {
			match parse_control_frame(&value) {
				Some(control) => host.handle_inbound(CLIENT_ID, Inbound::Control(control)),
				None => {
					logcat::warn("AragentJni", &format!("invalid control frame: {cmd_type}"));
					return error_json("invalid control frame");
				},
			}
		} else {
			host.send_command(CLIENT_ID, value)
		};
		match result {
			Ok(()) => ok_json(),
			Err(error) => {
				logcat::error("AragentRpc", &format!("-> {cmd_type} id={cmd_id} failed: {error}"));
				error_json(error.to_string())
			},
		}
	}

	/// Rebind snapshot: the `get_state` payload (state JSON, or an error
	/// envelope when no runtime exists).
	pub fn get_state(&self) -> String {
		let slot = self.host.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let Some(host) = slot.as_ref() else {
			return error_json("runtime not initialized");
		};
		host
			.state_json(CLIENT_ID)
			.map_or_else(|error| error_json(error.to_string()), |value| value.to_string())
	}

	/// Rebind snapshot: the `get_messages` payload.
	pub fn get_messages(&self) -> String {
		let slot = self.host.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let Some(host) = slot.as_ref() else {
			return error_json("runtime not initialized");
		};
		host
			.messages_json(CLIENT_ID)
			.map_or_else(|error| error_json(error.to_string()), |value| value.to_string())
	}

	/// Shared approval/ask bridge for the live host, if any.
	#[must_use]
	pub fn extension_ui(&self) -> Option<Arc<aragent::rpc::input::ExtensionUiBridge>> {
		let slot = self.host.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		slot.as_ref().map(RpcHost::extension_ui)
	}

	/// Android foreground state (`3b`): `false` denies pending and incoming
	/// approval/ask dialogs immediately.
	pub fn set_foreground_active(&self, active: bool) {
		self.foreground.store(active, Ordering::SeqCst);
		logcat::info("AragentJni", &format!("set_foreground_active({active})"));
		// Keep the lock only long enough to read the host pointer; the flag
		// itself lives behind an atomic in the UI bridge.
		let slot = self.host.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		if let Some(host) = slot.as_ref() {
			host.set_foreground_active(active);
		}
	}

	/// Abort the live turn and fail dialogs closed.
	pub fn cancel_turn(&self) -> String {
		logcat::info("AragentJni", "cancel_turn requested");
		let mut slot = self.host.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let Some(host) = slot.as_mut() else {
			logcat::warn("AragentJni", "cancel_turn while runtime not initialized");
			return error_json("runtime not initialized");
		};
		host.cancel_turn(CLIENT_ID).map_or_else(
			|error| {
				logcat::error("AragentJni", &format!("cancel_turn failed: {error}"));
				error_json(error.to_string())
			},
			|()| ok_json(),
		)
	}

	/// List durable SQLite sessions (and any remaining legacy `.jsonl` logs) in `sessions_dir`.
	pub fn list_sessions(&self, sessions_dir: &str) -> String {
		let dir = Path::new(sessions_dir);
		if !dir.exists() {
			return json!({ "ok": true, "sessions": [] }).to_string();
		}
		let db_path = aragent::durable_session::database_path(dir);
		let db_size = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
		let summaries = match aragent::durable_session::list_session_summaries(dir) {
			Ok(list) => list,
			Err(error) => return error_json(format!("cannot list sessions: {error}")),
		};
		let mut seen_ids = HashSet::new();
		let mut items: Vec<Value> = Vec::with_capacity(summaries.len());
		for summary in summaries {
			seen_ids.insert(summary.id.clone());
			let path = aragent::durable_session::session_path(dir, &summary.id);
			items.push(json!({
				"id": summary.id,
				"title": summary.title,
				"cwd": summary.cwd,
				"modifiedMs": summary.modified_ms,
				"messageCount": summary.message_count,
				"status": summary.status,
				"path": path.display().to_string(),
				"sizeBytes": db_size,
			}));
		}
		if let Ok(entries) = std::fs::read_dir(dir) {
			for entry in entries.flatten() {
				let path = entry.path();
				if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") || !path.is_file() {
					continue;
				}
				let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
					continue;
				};
				if seen_ids.contains(stem) {
					continue;
				}
				let meta = std::fs::metadata(&path).ok();
				let modified_ms = meta
					.as_ref()
					.and_then(|m| m.modified().ok())
					.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
					.map_or(0_i64, |d| d.as_millis() as i64);
				let size_bytes = meta.map_or(0, |m| m.len());
				items.push(json!({
					"id": stem,
					"title": Value::Null,
					"cwd": "",
					"modifiedMs": modified_ms,
					"messageCount": 0,
					"status": "legacy",
					"path": path.display().to_string(),
					"sizeBytes": size_bytes,
				}));
			}
		}
		items.sort_by(|left, right| {
			let l = left.get("modifiedMs").and_then(Value::as_i64).unwrap_or(0);
			let r = right.get("modifiedMs").and_then(Value::as_i64).unwrap_or(0);
			r.cmp(&l)
		});
		json!({ "ok": true, "sessions": items }).to_string()
	}

	/// Delete a session from `sessions.db` (plus artifacts) and any matching legacy `.jsonl` file.
	pub fn delete_session(&self, sessions_dir: &str, session_id: &str) -> String {
		let trimmed = session_id.trim();
		if !valid_session_id(trimmed) {
			return error_json("invalid session id");
		}
		let dir = Path::new(sessions_dir);
		let mut deleted_any = false;
		if aragent::durable_session::database_path(dir).exists() {
			match aragent::durable_session::delete_session_cascade(dir, trimmed) {
				Ok(ids) if !ids.is_empty() => deleted_any = true,
				Ok(_) | Err(aragent::session_store::StoreError::NotFound(_)) => {},
				Err(error) => return error_json(format!("cannot delete session: {error}")),
			}
		}
		let legacy_file = aragent::durable_session::session_path(dir, trimmed);
		if legacy_file.is_file() {
			if let Err(error) = std::fs::remove_file(&legacy_file) {
				return error_json(format!("cannot delete session file: {error}"));
			}
			deleted_any = true;
		}
		if deleted_any {
			ok_json()
		} else {
			error_json(format!("session {trimmed} not found"))
		}
	}

	/// Settings catalog plus the effective layered values.
	///
	/// Credential entries are redacted here: the entry carries `credential` and
	/// `redacted` but never the value, so a secret cannot cross the bridge.
	pub fn get_settings_catalog(&self, workspace_dir: &str, config_dir: &str) -> String {
		match aragent::config_cmd::catalog(Path::new(workspace_dir), Path::new(config_dir)) {
			Ok(settings) => with_ok(json!({ "settings": settings })),
			Err(error) => error_json(format!("cannot read settings: {error}")),
		}
	}

	/// Write one setting to the global `config.yml` of `config_dir`, or delete
	/// it when `value_json` is `null`.
	pub fn set_setting(
		&self,
		workspace_dir: &str,
		config_dir: &str,
		key: &str,
		value_json: &str,
	) -> String {
		let value: Value = match serde_json::from_str(value_json) {
			Ok(value) => value,
			Err(error) => return error_json(format!("invalid setting value JSON: {error}")),
		};
		let value = (!value.is_null()).then_some(value);
		match aragent::config_cmd::set_setting(
			Path::new(workspace_dir),
			Path::new(config_dir),
			key,
			value,
		) {
			Ok(()) => ok_json(),
			Err(error) => error_json(format!("cannot set {key}: {error}")),
		}
	}

	/// Blob garbage collection over the agent directory that owns `sessions_dir`.
	pub fn run_blob_gc(&self, sessions_dir: &str, apply: bool) -> String {
		match aragent::local_cmd::run_blob_gc(Path::new(sessions_dir), apply) {
			Ok(report) => with_ok(report),
			Err(error) => error_json(format!("blob gc failed: {error}")),
		}
	}

	/// Re-root one durable session at `target_cwd`.
	///
	/// The durable store keeps its database location, so the move updates the
	/// session header (and the terminal breadcrumb) in place; moving between
	/// session directories stays refused by [`aragent::session::move_session_to`].
	pub fn move_session(&self, sessions_dir: &str, session_id: &str, target_cwd: &str) -> String {
		let trimmed = session_id.trim();
		if !valid_session_id(trimmed) {
			return error_json("invalid session id");
		}
		let dir = Path::new(sessions_dir);
		let db_path = aragent::durable_session::database_path(dir);
		match aragent::durable_session::session_exists(&db_path, trimmed) {
			Ok(true) => {},
			Ok(false) => return error_json(format!("session {trimmed} not found")),
			Err(error) => {
				return error_json(format!("cannot inspect {}: {error}", db_path.display()));
			},
		}
		let cwd = match std::fs::canonicalize(target_cwd) {
			Ok(cwd) => cwd,
			Err(error) => return error_json(format!("targetCwd is not accessible: {error}")),
		};
		let session_file = aragent::durable_session::session_path(dir, trimmed);
		match aragent::session::move_session_to(&session_file, &cwd, Some(dir), None) {
			Ok(path) => with_ok(json!({
				"sessionPath": path.display().to_string(),
				"cwd": cwd.display().to_string(),
			})),
			Err(error) => error_json(format!("cannot move session: {error}")),
		}
	}

	/// Export one durable session (bundle, transcript, artifacts and referenced
	/// blobs) as a zip archive at `output_path`.
	pub fn export_session_zip(
		&self,
		sessions_dir: &str,
		session_id: &str,
		output_path: &str,
	) -> String {
		let trimmed = session_id.trim();
		if !valid_session_id(trimmed) {
			return error_json("invalid session id");
		}
		if output_path.trim().is_empty() {
			return error_json("outputPath must not be empty");
		}
		match aragent::session_export::export_session_zip(
			Path::new(sessions_dir),
			trimmed,
			Path::new(output_path),
		) {
			Ok(bytes) => with_ok(json!({
				"outputPath": output_path,
				"bytes": bytes,
			})),
			Err(error) => error_json(format!("cannot export session: {error}")),
		}
	}

	/// Sticky shutdown. Safe to call twice; a later init starts a new host.
	pub fn shutdown_runtime(&self) {
		logcat::info("AragentJni", "shutdown_runtime requested");
		let host = self
			.host
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.take();
		if let Some(mut host) = host {
			host.finish();
			logcat::info("AragentJni", "shutdown_runtime finished");
		}
	}
}

impl Default for Bridge {
	fn default() -> Self {
		Self::new()
	}
}

impl RuntimeConfig {
	fn resolved_config_dir(&self) -> PathBuf {
		self.config_dir.clone().unwrap_or_else(aragent::dirs::agent_dir)
	}

	/// `<logDir>` when Kotlin supplies it, otherwise the sibling `logs`
	/// directory of the resolved config dir (`<configDir>/../logs`).
	fn resolved_log_dir(&self) -> Option<PathBuf> {
		self.log_dir
			.clone()
			.or_else(|| self.resolved_config_dir().parent().map(|parent| parent.join("logs")))
	}

	/// Start file logging and stderr capture before the host emits diagnostics.
	fn init_logging(&self) {
		if let Some(dir) = self.resolved_log_dir() {
			match logcat::init_log_file(&dir) {
				Ok(()) => logcat::info(
					"AragentJni",
					&format!("log file {}/aragent.log", dir.display()),
				),
				Err(error) => logcat::warn(
					"AragentJni",
					&format!("cannot open log file {}/aragent.log: {error}", dir.display()),
				),
			}
		}
		logcat::install_stderr_redirect();
	}

	fn register_secrets(&self) {
		for secret in [&self.api_key, &self.management_secret].into_iter().flatten() {
			known_secrets::register(secret);
		}
	}

	fn build_host(&self, sink: std::sync::Arc<dyn FrameSink>) -> aragent::Result<RpcHost> {
		self.register_secrets();
		let cwd = std::fs::canonicalize(&self.workspace_dir).map_err(|error| {
			Error::new(format!("workspaceDir is not accessible: {error}"))
		})?;
		if !cwd.is_dir() {
			return Err(Error::new("workspaceDir is not a directory"));
		}
		// Unix socket sun_path is 104 bytes on Android; the broker shortens the
		// runtime directory, and a path that still overflows must fail here
		// rather than when the first bash tool starts.
		let runtime_dir = pi_agent::process_broker::protocol::physical_runtime_dir(&cwd)
			.map_err(Error::new)?;
		let socket = pi_agent::process_broker::protocol::endpoint(&runtime_dir).map_err(Error::new)?;
		let socket_len = socket.as_os_str().as_encoded_bytes().len();
		if socket_len > pi_agent::process_broker::protocol::MAX_SOCKET_PATH_BYTES {
			return Err(Error::new(format!(
				"broker socket path is {socket_len} bytes (max {})",
				pi_agent::process_broker::protocol::MAX_SOCKET_PATH_BYTES
			)));
		}

		let config_dir = self.resolved_config_dir();
		std::fs::create_dir_all(&config_dir).map_err(|error| {
			Error::new(format!("cannot create configDir: {error}"))
		})?;
		let agent_db = self.agent_db.clone().unwrap_or_else(|| config_dir.join("agent.db"));
		let sessions_dir = self
			.sessions_dir
			.clone()
			.unwrap_or_else(|| config_dir.join("sessions"));

		let mut config = Config::load_run(&[], Some(&cwd))?;
		let approval_mode = match self.approval_mode.as_deref() {
			None => config.approval_mode.unwrap_or_else(ApprovalMode::host_default),
			Some("yolo" | "Yolo") => ApprovalMode::Yolo,
			Some("write" | "Write") => ApprovalMode::Write,
			Some("ask" | "always-ask" | "always_ask" | "AlwaysAsk") => ApprovalMode::AlwaysAsk,
			Some(other) => {
				return Err(Error::new(format!(
					"unsupported approvalMode: {other}"
				)));
			},
		};
		// Interactive Ask/Prompt/ask-tool gates still fail closed with
		// DeniedUnattended when MainActivity moves to the background.
		config.approval_mode = Some(approval_mode);
		if self.router_state_dir.is_some() {
			config.router_state_dir = self.router_state_dir.clone();
		}

		let (provider, model) = match (&self.router_base_url, &self.api_key) {
			(Some(base_url), Some(api_key)) => {
				config.model_request_timeout.max_retries = Some(0);
				let (provider, model) = self.model_selector();
				config.providers.insert(
					provider.clone(),
					ProviderConfig {
						base_url: Some(base_url.clone()),
						api_key: Some(api_key.clone()),
						api: None,
						auth: Some("apiKey".to_string()),
						headers: BTreeMap::new(),
					},
				);
				if let Some(model) = model.as_deref() {
					config.default_model = Some(format!("{provider}/{model}"));
				}
				(Some(provider), model)
			},
			(None, None) => (self.provider.clone(), self.model.clone()),
			_ => {
				return Err(Error::new(
					"routerBaseUrl and apiKey must be provided together",
				));
			},
		};

		let prompts = prompts::resolve_with_personality(
			config.system_prompt.as_deref(),
			config.append_system_prompt.as_deref(),
			&cwd,
			None,
		)?;
		let skill_snapshot = SkillSnapshot::new();
		let skill_options = LoadOptions::from_config(&config, &cwd, false, &[]);
		let loaded = skills::load_with(&skill_options)?;
		for warning in &loaded.warnings {
			logcat::warn("AragentJni", &format!("skill warning: {warning:?}"));
		}
		skill_snapshot.set(loaded.entries);
		let catalog = Arc::new(Catalog::load_optional(&cwd)?);

		let native_runner = Arc::new(PiAgentRunner::new()?);
		let steer_runner = Arc::clone(&native_runner);
		let steer: Option<SteerFn> = Some(Arc::new(move |message: &SteeringMessage| {
			let mut parts = Vec::with_capacity(message.images.len() + 1);
			if !message.text.is_empty() {
				parts.push(ContentPart::text(message.text.clone()));
			}
			for image in &message.images {
				match ContentPart::image(image.data.clone(), image.mime_type.clone()) {
					Ok(part) => parts.push(part),
					Err(error) => {
						logcat::warn("AragentJni", &format!("cannot steer with image: {error}"));
						return false;
					},
				}
			}
			steer_runner.steer(parts)
		}));
		let runner: Arc<dyn AgentRunner> = native_runner;

		let max_time = self
			.max_time_ms
			.filter(|millis| *millis > 0)
			.map(Duration::from_millis);
		let max_turns = self
			.max_turns
			.filter(|turns| *turns > 0)
			.unwrap_or(runtime::DEFAULT_MAX_TURNS);
		let resume_session_id = self
			.session_id
			.as_deref()
			.map(str::trim)
			.filter(|id| !id.is_empty())
			.filter(|id| {
				let db_path = aragent::durable_session::database_path(&sessions_dir);
				aragent::durable_session::session_exists(&db_path, id).unwrap_or(false)
			})
			.map(str::to_string);
		let thinking = match self.thinking.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
			Some(raw) => Some(
				runtime::parse_cli_thinking(raw)
					.ok_or_else(|| aragent::Error::new(format!("unsupported thinking level: {raw}")))?,
			),
			None => None,
		};
		let restore_model = resume_session_id.is_some() && model.is_none();
		let store_options = SessionOptions {
			enabled: !self.no_session.unwrap_or(false),
			cwd: cwd.clone(),
			model: model.clone(),
			provider: provider.clone(),
			dir: Some(sessions_dir),
			id: resume_session_id,
			continue_latest: false,
			parent_session: None,
			no_title: false,
		};
		let launch = RpcLaunch {
			runner,
			config,
			cwd,
			prompts,
			skill_snapshot,
			skill_options,
			catalog,
			agent_db,
			approval_mode,
			allow: Vec::new(),
			model,
			provider,
			api_key: self.api_key.clone(),
			thinking,
			restore_model,
			prewalk: None,
			plan_yolo: None,
			max_time,
			max_turns,
			tools_enabled: true,
			prompt_cache_key: None,
			prompt_cache_key_inherited: false,
			service_tier_explicit: false,
			provider_session_id: None,
			store_options,
			preopened_store: None,
			steer,
		};
		RpcHost::start(launch, sink, CLIENT_ID)
	}

	/// Split `model` into `(provider, bare-model)`. Accepts either
	/// `provider/model` or a bare id with an optional `provider` field.
	fn model_selector(&self) -> (String, Option<String>) {
		if let Some(provider) = self.provider.as_deref().filter(|p| !p.is_empty()) {
			let model = self.model.as_deref().map(|m| {
				m.strip_prefix(provider)
					.and_then(|rest| rest.strip_prefix('/'))
					.unwrap_or(m)
					.to_string()
			});
			return (provider.to_string(), model);
		}
		if let Some(model) = &self.model
			&& let Some((provider, bare)) = model.split_once('/')
		{
			return (provider.to_string(), Some(bare.to_string()));
		}
		(DEFAULT_PROVIDER.to_string(), self.model.clone())
	}
}

/// Success envelope.
#[must_use]
pub fn ok_json() -> String {
	json!({ "ok": true }).to_string()
}

/// Success envelope carrying a JSON object payload (`ok` is merged into it).
#[must_use]
fn with_ok(value: Value) -> String {
	match value {
		Value::Object(mut map) => {
			map.insert("ok".to_string(), Value::Bool(true));
			Value::Object(map).to_string()
		},
		other => json!({ "ok": true, "data": other }).to_string(),
	}
}

/// Session ids that may name a row or a path: no separators, no traversal, no
/// NUL. Shared by every bridge entry that takes a session id.
fn valid_session_id(id: &str) -> bool {
	!id.is_empty()
		&& id != "."
		&& id != ".."
		&& !id.contains('/')
		&& !id.contains('\\')
		&& !id.contains('\0')
}

/// Error envelope with credential redaction applied to the message.
#[must_use]
pub fn error_json(message: impl std::fmt::Display) -> String {
	json!({ "ok": false, "error": redact(&message.to_string()) }).to_string()
}

/// Redacted panic text for the JNI boundary.
#[must_use]
pub fn panic_json(payload: &(dyn std::any::Any + Send)) -> String {
	let message = payload
		.downcast_ref::<&str>()
		.map(|text| (*text).to_string())
		.or_else(|| payload.downcast_ref::<String>().cloned())
		.unwrap_or_else(|| "native panic".to_string());
	error_json(message)
}

/// Run `f`, converting a panic into an error envelope. Used by every JNI entry.
#[must_use]
pub fn catch_envelope(f: impl FnOnce() -> String) -> String {
	catch_unwind(AssertUnwindSafe(f))
		.unwrap_or_else(|payload| panic_json(payload.as_ref()))
}

/// Ordered `FrameSink` delivery off the caller thread.
///
/// Transports use this so a host write never runs a consumer callback inline:
/// a callback may call back into [`Bridge`] (for example `getState` or
/// `shutdownRuntime`), including while a JNI entry still holds the bridge lock.
///
/// Frames live in one FIFO queue, so `message_start` -> `message_update`* ->
/// `message_end` -> `agent_end` is preserved exactly. Only
/// `message_update` / `tool_execution_update` deltas are droppable: at
/// [`Self::UPDATE_CAPACITY`] the oldest update is removed, never a critical
/// frame and never by reordering. Normal shutdown drains the queue; a shutdown
/// from inside `on_frame` runs on the worker and stops the tail immediately.
pub struct QueuedFrameSink {
	shared: Arc<QueueShared>,
	worker: Mutex<Option<thread::JoinHandle<()>>>,
}

struct QueueShared {
	state:   Mutex<QueueState>,
	wake:    Condvar,
	/// Set when drop happens on the delivery worker; the queued tail is abandoned.
	stopped: AtomicBool,
}

struct QueueState {
	frames:       VecDeque<QueueEntry>,
	update_count: usize,
	/// One log per overflow burst; cleared once updates fall below the cap.
	dropped:      bool,
	/// No more sends; the worker drains the remaining frames and exits.
	closed:       bool,
}

struct QueueEntry {
	json:      String,
	is_update: bool,
}

impl QueuedFrameSink {
	/// Cap for droppable update frames only.
	pub const UPDATE_CAPACITY: usize = 4096;

	/// Start a worker that delivers queued frames in FIFO order.
	pub fn new(mut deliver: impl FnMut(String) + Send + 'static) -> Self {
		let shared = Arc::new(QueueShared {
			state: Mutex::new(QueueState {
				frames: VecDeque::new(),
				update_count: 0,
				dropped: false,
				closed: false,
			}),
			wake: Condvar::new(),
			stopped: AtomicBool::new(false),
		});
		let worker_shared = Arc::clone(&shared);
		let worker = thread::Builder::new()
			.name("aragent-frame-sink".to_string())
			.spawn(move || run_frame_worker(&worker_shared, &mut deliver))
			.expect("spawn aragent frame sink worker");
		Self { shared, worker: Mutex::new(Some(worker)) }
	}

	fn is_update(frame: &serde_json::Value) -> bool {
		matches!(
			frame.get("type").and_then(serde_json::Value::as_str),
			Some("message_update" | "tool_execution_update")
		)
	}
}

fn run_frame_worker(shared: &QueueShared, deliver: &mut impl FnMut(String)) {
	loop {
		let entry = {
			let mut state = shared
				.state
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			loop {
				if shared.stopped.load(Ordering::Acquire) {
					return;
				}
				if let Some(entry) = state.frames.pop_front() {
					if entry.is_update {
						state.update_count -= 1;
						if state.update_count < QueuedFrameSink::UPDATE_CAPACITY {
							state.dropped = false;
						}
					}
					break entry;
				}
				if state.closed {
					return;
				}
				state = shared
					.wake
					.wait(state)
					.unwrap_or_else(std::sync::PoisonError::into_inner);
			}
		};
		// Shutdown from inside `on_frame` must stop the queued tail immediately.
		if shared.stopped.load(Ordering::Acquire) {
			return;
		}
		deliver(entry.json);
	}
}

impl aragent::rpc::session::FrameSink for QueuedFrameSink {
	fn send(&self, frame: serde_json::Value) {
		let is_update = Self::is_update(&frame);
		if !is_update {
			log_outbound_frame(&frame);
		}
		let entry = QueueEntry { json: frame.to_string(), is_update };
		let log_drop = {
			let mut state = self
				.shared
				.state
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			let mut log_drop = false;
			if entry.is_update && state.update_count >= Self::UPDATE_CAPACITY {
				if let Some(index) = state.frames.iter().position(|queued| queued.is_update) {
					state.frames.remove(index);
					state.update_count -= 1;
					if !state.dropped {
						state.dropped = true;
						log_drop = true;
					}
				}
			}
			if entry.is_update {
				state.update_count += 1;
			}
			state.frames.push_back(entry);
			log_drop
		};
		if log_drop {
			logcat::warn(
				"AragentRpc",
				&format!(
					"update queue full ({} frames), dropping oldest deltas",
					Self::UPDATE_CAPACITY
				),
			);
		}
		self.shared.wake.notify_one();
	}
}

fn log_outbound_frame(frame: &Value) {
	let frame_type = frame.get("type").and_then(Value::as_str).unwrap_or("<unknown>");
	match frame_type {
		"response" => {
			let cmd = frame.get("command").and_then(Value::as_str).unwrap_or("-");
			let ok = frame.get("success").and_then(Value::as_bool).unwrap_or(true);
			if ok {
				logcat::debug("AragentRpc", &format!("<- response command={cmd} ok=true"));
			} else {
				let err = frame.get("error").and_then(Value::as_str).unwrap_or("unknown");
				logcat::error("AragentRpc", &format!("<- response command={cmd} ok=false error={err}"));
			}
		},
		"error" => {
			let err = frame
				.get("error")
				.or_else(|| frame.get("message"))
				.and_then(Value::as_str)
				.unwrap_or("unknown");
			logcat::error("AragentRpc", &format!("<- error {err}"));
		},
		"tool_execution_start" | "tool_execution_end" => {
			let tool = frame.get("toolName").and_then(Value::as_str).unwrap_or("-");
			let is_err = frame.get("isError").and_then(Value::as_bool).unwrap_or(false);
			if is_err {
				logcat::warn("AragentRpc", &format!("<- {frame_type} tool={tool} isError=true"));
			} else {
				logcat::info("AragentRpc", &format!("<- {frame_type} tool={tool}"));
			}
		},
		"extension_ui_request" => {
			let method = frame.get("method").and_then(Value::as_str).unwrap_or("-");
			let id = frame.get("id").and_then(Value::as_str).unwrap_or("-");
			logcat::info("AragentRpc", &format!("<- extension_ui_request method={method} id={id}"));
		},
		_ => {
			logcat::info("AragentRpc", &format!("<- {frame_type}"));
		},
	}
}

impl Drop for QueuedFrameSink {
	fn drop(&mut self) {
		{
			let mut state = self
				.shared
				.state
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			state.closed = true;
		}
		self.shared.wake.notify_all();
		if let Some(worker) = self
			.worker
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.take()
		{
			// A callback may shut the runtime down from inside delivery, making
			// this drop run on the worker thread. Make the worker exit at its next
			// check and detach: joining itself would panic. Otherwise keep the
			// worker alive until it drains the queued tail.
			if worker.thread().id() == thread::current().id() {
				self.shared.stopped.store(true, Ordering::SeqCst);
			} else {
				let _ = worker.join();
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use std::path::PathBuf;

	use serde_json::json;

	use super::RuntimeConfig;

	fn config(extra: serde_json::Value) -> RuntimeConfig {
		let mut value = json!({
			"workspaceDir": "/tmp/workspace",
			"configDir": "/data/user/0/dev.aragent/files/aragent",
		});
		if let (Some(base), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
			base.extend(extra.clone());
		}
		serde_json::from_value(value).expect("runtime config")
	}

	#[test]
	fn log_dir_defaults_beside_config_dir() {
		assert_eq!(
			config(json!({})).resolved_log_dir(),
			Some(PathBuf::from("/data/user/0/dev.aragent/files/logs"))
		);
	}

	#[test]
	fn explicit_log_dir_wins() {
		assert_eq!(
			config(json!({ "logDir": "/data/user/0/dev.aragent/files/custom-logs" }))
				.resolved_log_dir(),
			Some(PathBuf::from("/data/user/0/dev.aragent/files/custom-logs"))
		);
	}
}
