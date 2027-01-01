//! Minimal self-hosting CLI over `AppHost` and the portable host adapters
//! (`PLAN.md` E.1).

use std::{
	collections::HashSet,
	io::{BufRead, IsTerminal, Read, Write},
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, Ordering},
	},
};

use aragent_android::{
	embeddings::embedding_port_from_config,
	memory_store::SqliteMemoryPort,
	policy::BashAwarePolicy,
	router::{RouterConfig, RouterModelGateway},
	skills::scan_skills,
	store::JsonlSessionStore,
	web_fetch::GatewayWebFetch,
	web_search::GatewayWebSearch,
	workspace_manager::WorkspaceManager,
};
use aragent_engine::{
	AgentEvent, ApiError, AppHost, ApprovalDecision, ApprovalPort, ApprovalPrompt, AskAnswer,
	AskOutcome, AskPort, AskPrompt, AskQuestion, CancelSignal, EngineConfig, ErrorCode, EventSink,
	FileSearch, MemoryPort, ModelGateway, ModelUsage, PermissionMode, Policy, PolicyConfig,
	SessionLog, Shell, ToolPolicy, TurnStatus, UnavailableWebSearchPort, WebFetchPort,
	WebSearchPort, Workspace, unique_id, wait_cancelled,
};
use async_trait::async_trait;
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use tokio::sync::oneshot;

/// Fixed host workspace-cache budget, matching the Android bridge
/// (`HOST_MAX_CACHED_WORKSPACES`).
const MAX_CACHED_WORKSPACES: usize = 4;

/// CLI subcommands.
#[derive(Debug, Clone, Copy, Subcommand)]
enum Command {
	/// Initialize or inspect layered configuration.
	Config {
		#[command(subcommand)]
		action: ConfigAction,
	},
}

/// `config` subcommands.
#[derive(Debug, Clone, Copy, Subcommand)]
enum ConfigAction {
	/// Write a commented default `config.toml`.
	Init,
	/// Print the effective config with per-layer provenance.
	Show,
}

/// Minimal self-hosting agent CLI.
#[derive(Debug, Parser)]
#[command(name = "aragent-cli", version, about)]
struct Args {
	/// Workspace directory the session is rooted at.
	#[arg(long, global = true)]
	workspace:                Option<PathBuf>,
	/// Model id sent with `turn.prompt` (required to run a turn).
	#[arg(long)]
	model:                    Option<String>,
	/// Maximum engine steps per turn (overrides `execution.max_steps`).
	#[arg(long, global = true)]
	max_steps:                Option<usize>,
	/// Maximum subagent spawn nesting depth.
	#[arg(long, global = true)]
	max_spawn_depth:          Option<u32>,
	/// Common soft step budget for every subagent role.
	#[arg(long, global = true)]
	subagent_soft_steps:      Option<usize>,
	/// Explorer soft step budget override (nested over the common value).
	#[arg(long, global = true)]
	explorer_soft_steps:      Option<usize>,
	/// Reviewer soft step budget override (nested over the common value).
	#[arg(long, global = true)]
	reviewer_soft_steps:      Option<usize>,
	/// Hard step cap multiplier over the resolved soft cap (>= 1.0).
	#[arg(long, global = true)]
	subagent_hard_multiplier: Option<f32>,
	/// Permission mode: yolo, accept, prompt or readonly (overrides
	/// `permissions.mode`).
	#[arg(long, global = true)]
	permission_mode:          Option<String>,
	/// Bare http(s) origin of the router / direct API.
	#[arg(long, default_value = "http://127.0.0.1:8299")]
	api_url:                  String,
	/// Router API key (falls back to `ARAGENT_API_KEY`).
	#[arg(long)]
	api_key:                  Option<String>,
	/// Cheaper/faster model used for compaction summarization.
	#[arg(long, global = true)]
	fast_model:               Option<String>,
	/// Reasoning effort level passed with the prompt (e.g. low, medium, high).
	#[arg(long, global = true)]
	thinking:                 Option<String>,
	/// Existing session id to resume; with no value, list sessions
	/// for the workspace and exit.
	#[arg(long, num_args = 0..=1, default_missing_value = "")]
	resume:                   Option<String>,
	/// Open the most recent session for the workspace instead of
	/// creating a new one.
	#[arg(long = "continue", conflicts_with = "resume")]
	continue_session:         bool,
	/// Ignore `<workspace>/.aragent/config.toml` entirely.
	#[arg(long, global = true)]
	untrusted:                bool,
	/// Disable memory (no memory port, no passive index).
	#[arg(long = "no-memory", global = true)]
	no_memory:                bool,
	/// Disable web search/fetch ports.
	#[arg(long = "no-web", global = true)]
	no_web:                   bool,
	/// Explicit config file path (overrides the default global file).
	#[arg(long, global = true)]
	config:                   Option<PathBuf>,
	/// `config show` already prints per-layer provenance; this
	/// flag is accepted as an explicit no-op alias so scripts
	/// written against the documented spelling keep working.
	#[arg(long, global = true)]
	provenance:               bool,
	/// Output format: text (human) or json (JSONL events on stdout).
	#[arg(long, default_value = "text")]
	format:                   String,
	/// Compact the opened/resumed session (single-flight) and exit
	/// without prompting.
	#[arg(long)]
	compact:                  bool,
	#[command(subcommand)]
	command:                  Option<Command>,
	/// Prompt text; omitted or `-` reads the prompt from stdin.
	prompt:                   Option<String>,
}

#[tokio::main(flavor = "multi_thread")]
async fn main() {
	let code = match run().await {
		Ok(TurnStatus::Completed) => 0,
		Ok(_) => 1,
		Err(error) => {
			eprintln!("error: {error}");
			1
		},
	};
	// Exit directly: a cancelled approval may still hold a blocking
	// stdin read that runtime teardown would wait for.
	std::process::exit(code);
}

async fn config_command(
	config_root: &Path,
	args: &Args,
	action: ConfigAction,
) -> Result<TurnStatus, Box<dyn std::error::Error + Send + Sync>> {
	let path = args
		.config
		.clone()
		.unwrap_or_else(|| config_root.join("config.toml"));
	match action {
		ConfigAction::Init => {
			if path.exists() {
				return Err(format!("config already exists at {}", path.display()).into());
			}
			aragent_android::config_store::write_atomic(
				&path,
				&aragent_engine::render_commented_template(),
			)
			.map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })?;
			println!("wrote {}", path.display());
			Ok(TurnStatus::Completed)
		},
		ConfigAction::Show => {
			let paths = aragent_android::config_store::ConfigPaths { global: path.clone() };
			let cli_patch = cli_flags_patch(args)?;
			let effective = aragent_android::config_store::load_effective(
				&paths,
				args.workspace.as_deref(),
				args.untrusted,
				cli_patch.as_ref(),
			)?;
			for layer in &effective.layers {
				println!("[{}] {}", layer.provenance.label(), layer.keys.join(", "));
			}
			for warning in &effective.warnings {
				eprintln!("warning: {}: {}", warning.key, warning.message);
			}
			println!(
				"{}",
				serde_json::to_string_pretty(&aragent_android::config_store::effective_to_json(
					&effective.config
				))?
			);
			Ok(TurnStatus::Completed)
		},
	}
}

fn cli_flags_patch(args: &Args) -> Result<Option<aragent_engine::AppConfigPatch>, String> {
	let mut patch = aragent_engine::AppConfigPatch::default();
	let mut any = false;
	if let Some(steps) = args.max_steps {
		patch.execution_max_steps = Some(steps);
		any = true;
	}
	if let Some(mode) = args.permission_mode.as_deref() {
		let parsed: PermissionMode = serde_json::from_value(Value::String(mode.to_string()))
			.map_err(|_| format!("unknown permission mode: {mode}"))?;
		patch.permissions_mode = Some(parsed);
		any = true;
	}
	if args.no_memory {
		patch.memory_enabled = Some(false);
		any = true;
	}
	if args.no_web {
		patch.web_search_fallback_ddg = Some(false);
		any = true;
	}
	if let Some(depth) = args.max_spawn_depth {
		patch.subagents_max_depth = Some(depth);
		any = true;
	}
	if let Some(steps) = args.subagent_soft_steps {
		patch.subagents_explorer_steps = Some(steps);
		patch.subagents_reviewer_steps = Some(steps);
		any = true;
	}
	if let Some(steps) = args.explorer_soft_steps {
		patch.subagents_explorer_steps = Some(steps);
		any = true;
	}
	if let Some(steps) = args.reviewer_steps_or_none() {
		patch.subagents_reviewer_steps = Some(steps);
		any = true;
	}
	if let Some(model) = args
		.fast_model
		.clone()
		.filter(|model| !model.trim().is_empty())
	{
		patch.compaction_fast_model = Some(Some(model));
		any = true;
	}
	if let Some(level) = args
		.thinking
		.clone()
		.filter(|level| !level.trim().is_empty())
	{
		patch.execution_thinking_level = Some(Some(level));
		any = true;
	}
	Ok(any.then_some(patch))
}

impl Args {
	fn reviewer_steps_or_none(&self) -> Option<usize> {
		self.reviewer_soft_steps
	}
}

async fn run() -> Result<TurnStatus, Box<dyn std::error::Error + Send + Sync>> {
	let args = Args::parse();
	if !matches!(args.format.as_str(), "text" | "json") {
		return Err("--format must be text or json".into());
	}
	let config_root = if let Some(home) = std::env::var_os("HOME") {
		PathBuf::from(home).join(".aragent")
	} else if let Some(workspace) = &args.workspace {
		workspace.join(".aragent")
	} else {
		return Err("HOME is not set and --workspace was not provided".into());
	};
	let sessions_dir = config_root.join("sessions");
	if let Some(Command::Config { action }) = args.command {
		return config_command(&config_root, &args, action).await;
	}
	if args.resume.as_deref() == Some("") {
		return list_sessions(&sessions_dir, args.format == "json").await;
	}
	let prompt = initial_prompt(args.compact, args.prompt.as_deref()).await?;
	let api_key = resolve_api_key(args.api_key.as_deref());
	let workspace_arg = args
		.workspace
		.as_ref()
		.ok_or("--workspace is required to run a session")?;
	let workspace = std::fs::canonicalize(workspace_arg)
		.map_err(|error| format!("workspace {}: {error}", workspace_arg.display()))?;
	let api_url = args.api_url.trim().trim_end_matches('/');
	let loopback = is_loopback_url(api_url);
	if !loopback && api_key.trim().is_empty() {
		return Err("--api-key or ARAGENT_API_KEY is required for a remote API URL".into());
	}
	let router_url = if loopback {
		api_url.strip_suffix("/v1").unwrap_or(api_url)
	} else {
		api_url
	};
	let router_config = if loopback {
		RouterConfig::with_loopback_optional_key(router_url, api_key.clone())?
	} else {
		RouterConfig::with_remote_api_url(router_url, api_key.clone())?
	};
	let config_paths = aragent_android::config_store::ConfigPaths {
		global: args
			.config
			.clone()
			.unwrap_or_else(|| config_root.join("config.toml")),
	};
	let cli_patch = cli_flags_patch(&args)?;
	let effective = aragent_android::config_store::load_effective(
		&config_paths,
		Some(&workspace),
		args.untrusted,
		cli_patch.as_ref(),
	)
	.unwrap_or_else(|error| {
		eprintln!("warning: config load failed, using defaults: {error}");
		let mut config = aragent_engine::AppConfig::default();
		if let Some(patch) = &cli_patch {
			config.apply_patch(patch);
		}
		aragent_android::config_store::EffectiveConfig {
			config,
			layers: Vec::new(),
			warnings: Vec::new(),
		}
	});
	for warning in &effective.warnings {
		eprintln!("warning: {}: {}", warning.key, warning.message);
	}
	let app_config = effective.config.clone();
	let mut config = EngineConfig::default();
	config.apply_app_config(&app_config);
	config.app_config.clone_from(&app_config);
	if let Some(multiplier) = args.subagent_hard_multiplier {
		config.subagents.hard_step_multiplier = multiplier;
	}
	let search_store = Arc::new(JsonlSessionStore::new(sessions_dir.clone())?);
	let store: Arc<dyn SessionLog> = search_store.clone();
	let memory: Arc<dyn MemoryPort> = Arc::new(SqliteMemoryPort::with_embeddings(
		config_root.clone(),
		embedding_port_from_config(&app_config),
	));
	let skills = Arc::new(std::sync::RwLock::new(scan_skills_for(
		&workspace,
		config_root.as_path(),
		args.untrusted,
		app_config.discovery_skills,
	)));
	let hooks_loader: Arc<dyn aragent_engine::ProjectHooksLoader> =
		Arc::new(aragent_android::hooks::LocalProjectHooksLoader::new(&config_root));
	let manager = Arc::new(
		WorkspaceManager::new(
			workspace.clone(),
			sessions_dir,
			Some(config_root.clone()),
			config.max_output_bytes,
			MAX_CACHED_WORKSPACES,
		)?
		.with_git_bin(app_config.tools_git_bin.clone().map(PathBuf::from))
		.with_checkpoints_config(config_root.clone(), &app_config)
		.with_cache_dir(config_root.join("cache")),
	);
	let initial = manager.initial_bundle()?;
	let workspace_port: Arc<dyn Workspace> = initial.workspace.clone();
	let shell: Arc<dyn Shell> = initial.shell.clone();
	let file_search: Arc<dyn FileSearch> = initial.file_search.clone();
	let web_search: Arc<dyn WebSearchPort> = if args.no_web {
		Arc::new(UnavailableWebSearchPort)
	} else if loopback {
		Arc::new(
			GatewayWebSearch::new(args.api_url.clone(), api_key.clone())?
				.with_ddg_fallback(app_config.web_search_fallback_ddg),
		)
	} else {
		Arc::new(UnavailableWebSearchPort)
	};
	let router_port = aragent_android::web_fetch::router_port_from_url(&args.api_url);
	let web_fetch: Arc<dyn WebFetchPort> = if args.no_web {
		Arc::new(aragent_engine::UnavailableWebFetchPort)
	} else {
		let mut fetcher = GatewayWebFetch::new().with_allow_local(app_config.web_fetch_allow_local);
		// Same guard as the Android bridge: the local router port stays
		// unreachable from web_fetch even with web.fetch_allow_local.
		if let Some(port) = router_port {
			fetcher = fetcher.with_blocked_loopback_port(port);
		}
		Arc::new(fetcher)
	};
	let router: Arc<dyn ModelGateway> = Arc::new(RouterModelGateway::new(router_config)?);
	let policy: Arc<dyn Policy> = Arc::new(BashAwarePolicy::from_app_config(&app_config));
	let (turn_done_tx, turn_done_rx) = oneshot::channel();
	let sink = StdoutSink::new(turn_done_tx, args.format == "json");
	let approval: Arc<dyn ApprovalPort> = Arc::new(StdinApproval);
	let ask: Arc<dyn AskPort> = Arc::new(StdinAskPort);
	let host = AppHost::new_with_extra(
		store,
		router,
		workspace_port,
		shell,
		file_search,
		policy,
		approval,
		ask,
		web_search,
		web_fetch,
		sink,
		config,
	);
	host.reload_config(app_config);
	host.set_git(Some(initial.git.clone()));
	host.set_session_search(Some(search_store.clone()));
	match aragent_android::mcp_adapter::AndroidMcpPort::load(
		&config_paths.global,
		&config_root,
		Some(&workspace),
	) {
		Ok(port) => {
			let port = match router_port {
				Some(port_number) => port.block_port(port_number),
				None => port,
			};
			host.set_mcp(Some(Arc::new(port) as Arc<dyn aragent_engine::McpPort>));
		},
		Err(error) => eprintln!("warning: mcp host load failed; MCP disabled: {error}"),
	}
	if !args.no_memory {
		host.set_memory(memory);
	}
	host.set_skills(skills);
	host.set_hooks_loader(hooks_loader);
	host.set_workspace_resolver(Some(manager));
	let resume_id = if args.continue_session {
		Some(latest_session_for_workspace(&search_store, &workspace).await?)
	} else {
		args.resume.clone()
	};
	let outcome = drive(&host, &workspace, &args, resume_id.as_deref(), &prompt, turn_done_rx).await;
	host.shutdown().await;
	outcome
}

async fn drive(
	host: &Arc<AppHost>,
	workspace: &Path,
	args: &Args,
	resume_id: Option<&str>,
	prompt: &str,
	turn_done: oneshot::Receiver<TurnStatus>,
) -> Result<TurnStatus, Box<dyn std::error::Error + Send + Sync>> {
	let session = match resume_id {
		Some(session_id) => {
			host
				.execute("session.open", json!({ "session_id": session_id }))
				.await?
		},
		None => {
			host
				.execute(
					"session.create",
					json!({ "workspace": workspace.to_string_lossy().into_owned() }),
				)
				.await?
		},
	};
	let session_id = session
		.pointer("/session/header/session_id")
		.and_then(Value::as_str)
		.ok_or("session.create/session.open response is missing session.header.session_id")?
		.to_owned();
	eprintln!("[session] {session_id}");
	// Visible project-hooks warning (untrusted/broken hooks.json or
	// shell hook warnings), surfaced on stderr like config warnings.
	if let Ok(status) = host
		.execute("session.status", json!({ "session_id": session_id }))
		.await
		&& let Some(warnings) = status.get("hook_warnings").and_then(Value::as_array)
	{
		for warning in warnings {
			let code = warning
				.get("code")
				.and_then(Value::as_str)
				.unwrap_or("hooks");
			let message = warning.get("message").and_then(Value::as_str).unwrap_or("");
			eprintln!("warning: {code}: {message}");
		}
	}
	if args.compact {
		let result = host
			.execute(
				"session.compact",
				json!({ "session_id": session_id, "model": args.model.as_deref() }),
			)
			.await?;
		eprintln!("[compact] {result}");
		return Ok(TurnStatus::Completed);
	}
	let cancel_host = Arc::clone(host);
	let cancel_session = session_id.clone();
	let cancel_task = tokio::spawn(async move {
		let mut interrupts = 0u32;
		while tokio::signal::ctrl_c().await.is_ok() {
			interrupts += 1;
			if interrupts > 1 {
				eprintln!("[cancel] second interrupt, exiting");
				std::process::exit(130);
			}
			eprintln!("[cancel] forwarding turn.cancel");
			let _ = cancel_host
				.execute("turn.cancel", json!({ "session_id": cancel_session }))
				.await;
		}
	});
	let Some(model) = args.model.as_deref() else {
		cancel_task.abort();
		return Err("--model is required to run a turn".into());
	};
	let prompted = host
		.execute(
			"turn.prompt",
			json!({
				"session_id": session_id,
				"prompt_id": unique_id("p"),
				"text": prompt,
				"model": model,
				"thinking_level": args.thinking,
			}),
		)
		.await;
	let result = match prompted {
		Ok(_) => turn_done.await.ok(),
		Err(error) => {
			cancel_task.abort();
			return Err(error.into());
		},
	};
	cancel_task.abort();
	result.ok_or_else(|| "turn ended without a turn.finished event".into())
}

struct StdoutSink {
	turn_done:  Mutex<Option<oneshot::Sender<TurnStatus>>>,
	streamed:   AtomicBool,
	delta_seen: Mutex<HashSet<String>>,
	line_open:  AtomicBool,
	json:       bool,
}

impl StdoutSink {
	fn new(turn_done: oneshot::Sender<TurnStatus>, json: bool) -> Arc<Self> {
		Arc::new(Self {
			turn_done: Mutex::new(Some(turn_done)),
			streamed: AtomicBool::new(false),
			delta_seen: Mutex::new(HashSet::new()),
			line_open: AtomicBool::new(false),
			json,
		})
	}

	fn write_stdout(&self, text: &str) {
		if text.is_empty() {
			return;
		}
		let mut stdout = std::io::stdout().lock();
		let _ = stdout.write_all(text.as_bytes());
		let _ = stdout.flush();
		self
			.line_open
			.store(!text.ends_with('\n'), Ordering::Relaxed);
	}

	fn finish_line(&self) {
		if self.line_open.swap(false, Ordering::Relaxed) {
			let mut stdout = std::io::stdout().lock();
			let _ = stdout.write_all(b"\n");
			let _ = stdout.flush();
		}
	}
}

fn format_usage(usage: &ModelUsage) -> Option<String> {
	if !usage.has_token_counts() {
		return None;
	}
	let input = usage.input_tokens.unwrap_or(0);
	let output = usage.output_tokens.unwrap_or(0);
	let cache_read = usage.cache_read_tokens.unwrap_or(0);
	let prompt = input.saturating_add(cache_read);
	let hit_percent = if prompt > 0 {
		cache_read.saturating_mul(100) / prompt
	} else {
		0
	};
	Some(format!("in={input} out={output} cache_read={cache_read} hit={hit_percent}%"))
}

impl EventSink for StdoutSink {
	fn emit(&self, event: AgentEvent) {
		if self.json {
			// Pure JSONL on stdout via the shared protocol encoder;
			// all human logging stays on stderr.
			let line = aragent_engine::protocol::encode_event(&event);
			let mut stdout = std::io::stdout().lock();
			let _ = stdout.write_all(line.as_bytes());
			let _ = stdout.write_all(b"\n");
			let _ = stdout.flush();
			drop(stdout);
			if let AgentEvent::TurnFinished { status, .. } = event {
				let sender = self
					.turn_done
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.take();
				if let Some(sender) = sender {
					let _ = sender.send(status);
				}
			}
			return;
		}
		match event {
			AgentEvent::AssistantDelta { turn_id, text, .. } => {
				self
					.delta_seen
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.insert(turn_id.to_string());
				self.streamed.store(true, Ordering::Relaxed);
				self.write_stdout(&text);
			},
			AgentEvent::AssistantMessage { turn_id, text, .. } => {
				let streamed = self
					.delta_seen
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.remove(&turn_id);
				if !streamed && !text.is_empty() {
					self.write_stdout(&text);
					self.finish_line();
				}
			},
			AgentEvent::ToolStarted { name, args_summary, .. } => {
				eprintln!(
					"[tool] {name} {}",
					aragent_engine::secrets::redact_secrets(args_summary.trim())
				);
			},
			AgentEvent::ToolResult { call_id, ok, error, .. } => {
				let status = if ok { "ok" } else { "error" };
				let detail = error.map_or_else(String::new, |error| format!(": {}", error.message));
				eprintln!("[tool] {call_id} {status}{detail}");
			},
			AgentEvent::ToolUpdate { call_id, text, .. } => {
				eprintln!("[tool] {call_id} {}", aragent_engine::secrets::redact_secrets(&text));
			},
			AgentEvent::TurnFinished { status, error, reason, summary, .. } => {
				if self.streamed.swap(false, Ordering::Relaxed) {
					self.finish_line();
				}
				let label = format!("{status:?}").to_lowercase();
				let detail = error
					.as_ref()
					.map(|error| error.message.as_str())
					.or(reason.as_deref())
					.map_or_else(String::new, |detail| format!(": {detail}"));
				let stats = summary
					.as_ref()
					.and_then(|summary| summary.usage.as_ref())
					.and_then(format_usage)
					.map_or_else(String::new, |stats| format!(" {stats}"));
				eprintln!("[turn] {label}{detail}{stats}");
				let sender = self
					.turn_done
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.take();
				if let Some(sender) = sender {
					let _ = sender.send(status);
				}
			},
			_ => {},
		}
	}
}

struct StdinApproval;

#[async_trait]
impl ApprovalPort for StdinApproval {
	async fn request(&self, prompt: ApprovalPrompt, mut cancel: CancelSignal) -> ApprovalDecision {
		if !std::io::stdin().is_terminal() {
			eprintln!(
				"[approval] {} {}: denied automatically because stdin is not a terminal",
				prompt.tool, prompt.call_id
			);
			return ApprovalDecision::Deny;
		}
		eprintln!(
			"\n[approval] {} {}: {}{}",
			prompt.tool,
			prompt.call_id,
			aragent_engine::secrets::redact_secrets(&prompt.summary),
			if prompt.tier == aragent_engine::ApprovalTier::ActionRequired {
				" [action required]"
			} else {
				""
			}
		);
		if let Some(origin) = &prompt.origin {
			eprintln!("[approval] origin: subagent {origin}");
		}
		for line in approval_preview(&prompt) {
			eprintln!("{line}");
		}
		if !prompt.always_patterns.is_empty() {
			eprintln!("[approval] always scopes: {}", prompt.always_patterns.join(", "));
		}
		eprintln!("Allow? {}", approval_choices_line(!prompt.always_patterns.is_empty()));
		let patterns = prompt.always_patterns.clone();
		let mut read = tokio::task::spawn_blocking(move || read_decision(patterns));
		tokio::select! {
			result = &mut read => match result {
				Ok(decision) => decision,
				_ => ApprovalDecision::Deny,
			},
			_ = wait_cancelled(&mut cancel) => ApprovalDecision::Cancelled,
		}
	}

	fn respond(&self, _request_id: &str, _decision: ApprovalDecision) -> aragent_engine::Result<()> {
		Err(ApiError::new(ErrorCode::NotFound, "approval request not found"))
	}

	fn set_foreground(&self, _active: bool) {}
}

fn is_loopback_url(url: &str) -> bool {
	let Some((_, rest)) = url.split_once("://") else {
		return false;
	};
	let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
	let host_port = authority
		.rsplit_once('@')
		.map_or(authority, |(_, host_port)| host_port);
	let host = host_port.strip_prefix('[').map_or_else(
		|| host_port.split(':').next().unwrap_or_default(),
		|rest| rest.split_once(']').map_or(rest, |(host, _)| host),
	);
	host.eq_ignore_ascii_case("localhost")
		|| host
			.parse::<std::net::IpAddr>()
			.is_ok_and(|ip| ip.is_loopback())
}

fn approval_choices_line(allow_always: bool) -> &'static str {
	if allow_always {
		"[y] allow, [a] allow always, [r <reason>] deny with feedback, [N] deny"
	} else {
		"[y] allow, [r <reason>] deny with feedback, [N] deny"
	}
}

fn read_decision(always_patterns: Vec<String>) -> ApprovalDecision {
	let mut line = String::new();
	if std::io::stdin().read_line(&mut line).is_err() {
		return ApprovalDecision::Deny;
	}
	decision_from_line(&line, always_patterns)
}

fn decision_from_line(line: &str, always_patterns: Vec<String>) -> ApprovalDecision {
	let trimmed = line.trim();
	match trimmed.to_ascii_lowercase().as_str() {
		"y" | "yes" => ApprovalDecision::Allow,
		"a" | "always" if !always_patterns.is_empty() => {
			ApprovalDecision::AllowAlways { patterns: always_patterns }
		},
		"a" | "always" => ApprovalDecision::Deny,
		"" | "n" | "no" => ApprovalDecision::Deny,
		_ => {
			// Case-insensitive `r `/`r:` prefix; slice the reason from
			// the original line (the 2-byte prefix is ASCII either way).
			let lower = trimmed.to_ascii_lowercase();
			let reason = lower
				.strip_prefix("r ")
				.or_else(|| lower.strip_prefix("r:"))
				.map(|_| trimmed[2..].trim());
			match reason {
				Some(reason) if !reason.is_empty() => {
					ApprovalDecision::DenyWithFeedback { reason: reason.to_string() }
				},
				_ => ApprovalDecision::Deny,
			}
		},
	}
}

async fn initial_prompt(
	compact: bool,
	prompt: Option<&str>,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
	if compact {
		return Ok(String::new());
	}
	read_prompt(prompt).await
}

async fn read_prompt(
	prompt: Option<&str>,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
	if let Some(text) = prompt
		&& text != "-"
	{
		return Ok(text.to_string());
	}
	if prompt.is_none() && std::io::stdin().is_terminal() {
		return Err("prompt argument is required when stdin is a terminal".into());
	}
	let text = tokio::task::spawn_blocking(|| {
		let mut text = String::new();
		std::io::stdin().read_to_string(&mut text)?;
		Ok::<String, std::io::Error>(text)
	})
	.await??;
	if text.trim().is_empty() {
		return Err("prompt from stdin is empty".into());
	}
	Ok(text)
}

fn resolve_api_key(explicit: Option<&str>) -> String {
	explicit
		.map(str::to_string)
		.or_else(|| std::env::var("ARAGENT_API_KEY").ok())
		.unwrap_or_default()
}

fn approval_preview(prompt: &ApprovalPrompt) -> Vec<String> {
	const MAX_PREVIEW_CHARS: usize = 16_384;
	let args = &prompt.arguments;
	let mut lines: Vec<String> = Vec::new();
	let mut budget = MAX_PREVIEW_CHARS;
	fn push_text(lines: &mut Vec<String>, text: &str, prefix: &str, budget: &mut usize) {
		// Redact the source text before the char budget caps it, so a
		// credential cut at the boundary cannot leak a partial token;
		// multi-line shapes (PEM) stay whole within one source text.
		for raw in aragent_engine::secrets::redact_secrets(text).lines() {
			if lines.len() >= 120 || *budget == 0 {
				return;
			}
			let taken: String = raw.chars().take(*budget).collect();
			*budget -= taken.chars().count();
			lines.push(format!("{prefix}{taken}"));
		}
	}
	if let Some(path) = args.get("path").and_then(Value::as_str) {
		lines.push(format!("--- {path}"));
	}
	if let Some(input) = args.get("input").and_then(Value::as_str) {
		push_text(&mut lines, input, "", &mut budget);
	} else if let Some(patch) = args.get("patch").and_then(Value::as_str) {
		push_text(&mut lines, patch, "", &mut budget);
	} else if let Some(edits) = args.get("edits").and_then(Value::as_array) {
		for edit in edits {
			if lines.len() >= 120 {
				break;
			}
			for key in ["old", "old_string", "oldText"] {
				if let Some(old) = edit.get(key).and_then(Value::as_str) {
					push_text(&mut lines, old, "-", &mut budget);
					break;
				}
			}
			for key in ["new", "new_string", "newText"] {
				if let Some(new) = edit.get(key).and_then(Value::as_str) {
					push_text(&mut lines, new, "+", &mut budget);
					break;
				}
			}
		}
	} else if let (Some(old), Some(new)) =
		(args.get("old").and_then(Value::as_str), args.get("new").and_then(Value::as_str))
	{
		push_text(&mut lines, old, "-", &mut budget);
		push_text(&mut lines, new, "+", &mut budget);
	} else if let Some(content) = args.get("content").and_then(Value::as_str) {
		push_text(&mut lines, content, "+", &mut budget);
	}
	if lines.is_empty() {
		// Redact before truncating so a cut token shape cannot leak
		// a partial credential.
		let rendered = serde_json::to_string(args).unwrap_or_default();
		lines.push(
			aragent_engine::secrets::redact_secrets(&rendered)
				.chars()
				.take(480)
				.collect(),
		);
	}
	// Redact once over the joined text so multi-line secrets (PEM
	// blocks) collapse whole; then re-cap by lines.
	let joined = lines.join("\n");
	aragent_engine::secrets::redact_secrets(&joined)
		.lines()
		.take(120)
		.map(str::to_string)
		.collect()
}

struct StdinAskPort;

#[async_trait]
impl AskPort for StdinAskPort {
	async fn ask(&self, prompt: AskPrompt, mut cancel: CancelSignal) -> AskOutcome {
		if !std::io::stdin().is_terminal() {
			return AskOutcome::Cancelled;
		}
		let questions = prompt.questions;
		let mut read = tokio::task::spawn_blocking(move || collect_answers(&questions));
		tokio::select! {
			result = &mut read => match result {
				Ok(Some(answers)) => AskOutcome::Answered(answers),
				_ => AskOutcome::Cancelled,
			},
			_ = wait_cancelled(&mut cancel) => AskOutcome::Cancelled,
		}
	}

	fn respond(
		&self,
		_request_id: &str,
		_answers: Vec<AskAnswer>,
		_cancelled: bool,
	) -> aragent_engine::Result<()> {
		Err(ApiError::new(ErrorCode::NotFound, "ask request not found"))
	}

	fn set_foreground(&self, _active: bool) {}
}

/// Parse a comma-separated multi-select answer into 1-based option indices.
/// Any non-numeric or out-of-range token rejects the whole line so the
/// caller can re-ask the current question.
fn parse_multi_choices(trimmed: &str, option_count: usize) -> Option<Vec<usize>> {
	let mut choices = Vec::new();
	for part in trimmed.split(',') {
		let Ok(choice) = part.trim().parse::<usize>() else {
			return None;
		};
		if !(1..=option_count).contains(&choice) {
			return None;
		}
		choices.push(choice);
	}
	Some(choices)
}

fn collect_answers(questions: &[AskQuestion]) -> Option<Vec<AskAnswer>> {
	let stdin = std::io::stdin();
	if !stdin.is_terminal() {
		return None;
	}
	let mut answers = Vec::new();
	for question in questions {
		let answer = loop {
			eprintln!("\n[ask] {}", question.question);
			if let Some(hint) = &question.hint {
				eprintln!("  {hint}");
			}
			for (index, option) in question.options.iter().enumerate() {
				match &option.description {
					Some(description) => {
						eprintln!("  {}. {} — {description}", index + 1, option.label);
					},
					None => eprintln!("  {}. {}", index + 1, option.label),
				}
			}
			let mut line = String::new();
			match stdin.read_line(&mut line) {
				Ok(0) | Err(_) => return None,
				Ok(_) => {},
			}
			let trimmed = line.trim();
			if trimmed.is_empty() {
				return None;
			}
			let mut selected = Vec::new();
			let mut custom = None;
			if question.multi {
				let Some(choices) = parse_multi_choices(trimmed, question.options.len()) else {
					eprintln!("  invalid selection; enter option numbers separated by commas");
					continue;
				};
				for choice in choices {
					selected.push(question.options[choice - 1].label.clone());
				}
			} else {
				match trimmed.parse::<usize>() {
					Ok(choice) if (1..=question.options.len()).contains(&choice) => {
						selected.push(question.options[choice - 1].label.clone());
					},
					_ => custom = Some(trimmed.to_string()),
				}
			}
			break AskAnswer {
				id:               question.id.clone(),
				selected_options: selected,
				custom_input:     custom,
			};
		};
		answers.push(answer);
	}
	Some(answers)
}

fn scan_skills_for(
	workspace: &Path,
	config_root: &Path,
	untrusted: bool,
	discovery_skills: bool,
) -> aragent_engine::SkillSnapshot {
	if untrusted || !discovery_skills {
		aragent_engine::SkillSnapshot::default()
	} else {
		scan_skills(workspace, Some(config_root))
	}
}

async fn list_sessions(
	sessions_dir: &Path,
	json: bool,
) -> Result<TurnStatus, Box<dyn std::error::Error + Send + Sync>> {
	let store = JsonlSessionStore::new(sessions_dir.to_path_buf())?;
	let mut summaries = store.list().await?;
	summaries.sort_by(|left, right| session_recency(right).cmp(&session_recency(left)));
	// Persisted subagent children are drill-in targets, not mainline
	// sessions; never list or continue into them from the CLI.
	summaries.retain(|summary| !summary.id.starts_with("s-sub-"));
	if json {
		for summary in &summaries {
			println!(
				"{}",
				json!({
					"session_id": summary.id,
					"date": format_epoch_ms(summary.last_activity_at.unwrap_or(summary.created_at)),
					"workspace": summary.workspace,
					"first_prompt": aragent_engine::secrets::redact_secrets(&first_user_text(sessions_dir, &summary.id)),
				})
			);
		}
		return Ok(TurnStatus::Completed);
	}
	println!("SESSION  DATE  WORKSPACE  FIRST PROMPT");
	for summary in &summaries {
		println!(
			"{}  {}  {}  {}",
			summary.id,
			format_epoch_ms(summary.last_activity_at.unwrap_or(summary.created_at)),
			summary.workspace,
			aragent_engine::secrets::redact_secrets(&first_user_text(sessions_dir, &summary.id))
		);
	}
	Ok(TurnStatus::Completed)
}

fn session_recency(summary: &aragent_engine::SessionSummary) -> (u64, u64, &str) {
	(summary.last_activity_at.unwrap_or(summary.created_at), summary.created_at, summary.id.as_str())
}

async fn latest_session_for_workspace(
	store: &JsonlSessionStore,
	workspace: &Path,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
	let workspace_text = workspace.to_string_lossy().into_owned();
	let latest = store
		.list()
		.await?
		.into_iter()
		.filter(|summary| summary.workspace == workspace_text && !summary.id.starts_with("s-sub-"))
		.max_by(|left, right| session_recency(left).cmp(&session_recency(right)));
	latest
		.map(|summary| summary.id)
		.ok_or_else(|| format!("no session to continue for workspace {}", workspace.display()).into())
}

/// Per-line byte cap for session JSONL reads in `first_user_text`,
/// matching the journal reader's `MAX_EVENT_LINE_BYTES`: a line over
/// the cap is discarded to its newline instead of being buffered whole.
const FIRST_USER_LINE_CAP_BYTES: usize = 32 * 1024 * 1024;

/// Reads one line without ever storing more than `cap` bytes:
/// `None` = EOF with nothing read, `Some(None)` = line exceeded the
/// cap (tail discarded up to the newline), `Some(Some(line))` = the line.
fn next_capped_line<R: BufRead>(reader: &mut R, cap: usize) -> Option<Option<String>> {
	let mut out: Vec<u8> = Vec::new();
	let mut too_long = false;
	loop {
		let (take, found_newline) = {
			let buf = reader.fill_buf().ok()?;
			if buf.is_empty() {
				return if out.is_empty() && !too_long {
					None
				} else if too_long {
					Some(None)
				} else {
					if out.last() == Some(&b'\r') {
						out.pop();
					}
					Some(Some(String::from_utf8_lossy(&out).into_owned()))
				};
			}
			match buf.iter().position(|byte| *byte == b'\n') {
				Some(pos) => {
					if !too_long && out.len() + pos + 1 <= cap {
						out.extend_from_slice(&buf[..pos]);
					} else {
						too_long = true;
					}
					(pos + 1, true)
				},
				None => {
					if !too_long && out.len() + buf.len() <= cap {
						out.extend_from_slice(buf);
					} else {
						too_long = true;
					}
					(buf.len(), false)
				},
			}
		};
		reader.consume(take);
		if found_newline {
			return if too_long {
				Some(None)
			} else {
				if out.last() == Some(&b'\r') {
					out.pop();
				}
				Some(Some(String::from_utf8_lossy(&out).into_owned()))
			};
		}
	}
}

fn first_user_text(sessions_dir: &Path, session_id: &str) -> String {
	let path = sessions_dir.join(format!("{session_id}.jsonl"));
	let Ok(file) = std::fs::File::open(&path) else {
		return String::from("-");
	};
	let mut reader = std::io::BufReader::new(file);
	for _ in 0..256 {
		let Some(line) = next_capped_line(&mut reader, FIRST_USER_LINE_CAP_BYTES) else {
			break;
		};
		let Some(line) = line else {
			continue;
		};
		let Ok(value) = serde_json::from_str::<Value>(&line) else {
			continue;
		};
		if value.get("type").and_then(Value::as_str) != Some("user.message") {
			continue;
		}
		let text = value
			.pointer("/data/text")
			.and_then(Value::as_str)
			.unwrap_or("");
		let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
		// Redact before truncating: a fragment straddling the cap
		// must not leak a below-minimum partial secret shape.
		let redacted = aragent_engine::secrets::redact_secrets(&collapsed);
		let truncated: String = redacted.chars().take(60).collect();
		return if redacted.chars().count() > 60 {
			format!("{truncated}…")
		} else {
			truncated
		};
	}
	String::from("-")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn multi_select_parse_rejects_bad_tokens_for_reask() {
		assert_eq!(parse_multi_choices("1, 3", 3), Some(vec![1, 3]));
		assert_eq!(parse_multi_choices("2", 3), Some(vec![2]));
		for bad in ["abc", "1,x", "0", "4", "", "1,,2"] {
			assert_eq!(parse_multi_choices(bad, 3), None, "accepted {bad:?}");
		}
	}

	#[test]
	fn approval_choices_hide_allow_always_without_patterns() {
		let hidden = approval_choices_line(false);
		assert!(!hidden.contains("[a]"), "{hidden}");
		assert!(!hidden.contains("allow always"), "{hidden}");
		assert!(hidden.contains("[y] allow"), "{hidden}");
		let shown = approval_choices_line(true);
		assert!(shown.contains("[a] allow always"), "{shown}");
	}

	#[test]
	fn allow_always_input_fails_closed_without_patterns() {
		assert_eq!(decision_from_line("a\n", Vec::new()), ApprovalDecision::Deny);
		assert_eq!(decision_from_line(" ALWAYS ", Vec::new()), ApprovalDecision::Deny);
		assert_eq!(
			decision_from_line("a", vec!["write:src/a.rs".to_string()]),
			ApprovalDecision::AllowAlways { patterns: vec!["write:src/a.rs".to_string()] }
		);
	}

	#[tokio::test]
	async fn compact_never_reads_the_prompt() {
		let prompt = initial_prompt(true, Some("-")).await.ok();
		assert_eq!(prompt.as_deref(), Some(""));
	}

	#[test]
	fn capped_line_discards_over_cap_tail_and_resumes() {
		let mut reader = std::io::Cursor::new(b"0123456789abcdef\nshort\r\nlast".to_vec());
		// 16-byte line over the 8-byte cap: discarded, not buffered whole.
		assert_eq!(next_capped_line(&mut reader, 8), Some(None));
		assert_eq!(next_capped_line(&mut reader, 8), Some(Some("short".to_string())));
		assert_eq!(next_capped_line(&mut reader, 8), Some(Some("last".to_string())));
		assert_eq!(next_capped_line(&mut reader, 8), None);
	}

	#[test]
	fn first_user_text_caps_preview_at_60_chars() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-cli-first-user-{}", aragent_engine::unique_id("t")));
		std::fs::create_dir_all(&dir).expect("dir");
		let line = serde_json::json!({
			"type": "user.message",
			"data": {"text": "word ".repeat(30)},
		})
		.to_string();
		std::fs::write(dir.join("s1.jsonl"), format!("{line}\n")).expect("write");
		let preview = first_user_text(&dir, "s1");
		assert!(preview.ends_with('…'), "{preview}");
		assert_eq!(preview.chars().count(), 61);
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn approval_preview_redacts_pem_block_across_lines() {
		let prompt = ApprovalPrompt {
			session_id:      "s1".to_string(),
			call_id:         "c1".to_string(),
			tool:            "write".to_string(),
			summary:         "write".to_string(),
			arguments:       json!({"path": "key.pem", "content": format!("-----BEGIN PRIVATE {}KEY-----\nMIISECRETBODY123\n-----END PRIVATE {}KEY-----\n", "", "")}),
			always_patterns: Vec::new(),
			origin:          None,
			tier:            aragent_engine::ApprovalTier::Routine,
		};
		let preview = approval_preview(&prompt).join("\n");
		assert!(!preview.contains("MIISECRETBODY123"), "pem body leaked: {preview}");
		assert!(preview.contains("<redacted>"), "pem not redacted: {preview}");
	}

	#[test]
	fn approval_preview_handles_top_level_old_new() {
		let prompt = ApprovalPrompt {
			session_id:      "s1".to_string(),
			call_id:         "c1".to_string(),
			tool:            "edit".to_string(),
			summary:         "edit".to_string(),
			arguments:       json!({"path": "a.rs", "old": "let x = 1;", "new": "let x = 2;"}),
			always_patterns: Vec::new(),
			origin:          None,
			tier:            aragent_engine::ApprovalTier::Routine,
		};
		let preview = approval_preview(&prompt);
		assert!(preview.iter().any(|line| line == "-let x = 1;"), "{preview:?}");
		assert!(preview.iter().any(|line| line == "+let x = 2;"), "{preview:?}");
	}

	#[test]
	fn config_subcommands_are_real_and_accept_config_flag() {
		let show = Args::try_parse_from([
			"aragent-cli",
			"config",
			"show",
			"--config",
			"/tmp/custom.toml",
			"--workspace",
			"/tmp/ws",
			"--untrusted",
		])
		.expect("config show parses");
		assert!(matches!(show.command, Some(Command::Config { action: ConfigAction::Show })));
		assert_eq!(show.config.as_deref(), Some(Path::new("/tmp/custom.toml")));
		assert_eq!(show.workspace.as_deref(), Some(Path::new("/tmp/ws")));
		assert!(show.untrusted);
		assert!(show.thinking.is_none());

		let init =
			Args::try_parse_from(["aragent-cli", "config", "init", "--config", "/tmp/new.toml"])
				.expect("config init parses");
		assert!(matches!(init.command, Some(Command::Config { action: ConfigAction::Init })));
		assert_eq!(init.config.as_deref(), Some(Path::new("/tmp/new.toml")));
		assert!(init.workspace.is_none());

		let run = Args::try_parse_from([
			"aragent-cli",
			"--workspace",
			"/tmp/ws",
			"--model",
			"m",
			"Reply with exactly: OK",
		])
		.expect("prompt invocation parses");
		assert!(run.command.is_none());
		assert_eq!(run.prompt.as_deref(), Some("Reply with exactly: OK"));
		assert!(run.max_steps.is_none());
		assert!(run.permission_mode.is_none());
	}

	#[test]
	fn cli_flags_patch_is_absent_without_flags_and_maps_overrides() {
		let absent = Args::try_parse_from(["aragent-cli"]).expect("parse");
		assert!(cli_flags_patch(&absent).expect("patch").is_none());

		let args =
			Args::try_parse_from(["aragent-cli", "--max-steps", "7", "--permission-mode", "readonly"])
				.expect("parse");
		let patch = cli_flags_patch(&args).expect("patch").expect("some");
		assert_eq!(patch.execution_max_steps, Some(7));
		assert_eq!(patch.permissions_mode, Some(PermissionMode::ReadOnly));

		let bad = Args::try_parse_from(["aragent-cli", "--permission-mode", "bogus"]).expect("parse");
		assert!(cli_flags_patch(&bad).is_err());
	}

	#[test]
	fn config_file_values_win_when_flags_are_absent() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-cli-config-{}", aragent_engine::unique_id("t")));
		std::fs::create_dir_all(&dir).expect("dir");
		let paths = aragent_android::config_store::ConfigPaths::new(&dir);
		std::fs::write(
			&paths.global,
			"[execution]\nmax_steps = 42\n[permissions]\nmode = \"readonly\"\n",
		)
		.expect("write");

		let absent = Args::try_parse_from(["aragent-cli"]).expect("parse");
		let absent_patch = cli_flags_patch(&absent).expect("patch");
		let effective =
			aragent_android::config_store::load_effective(&paths, None, true, absent_patch.as_ref())
				.expect("load");
		assert_eq!(effective.config.execution_max_steps, 42);
		assert_eq!(effective.config.permissions_mode, PermissionMode::ReadOnly);

		let args =
			Args::try_parse_from(["aragent-cli", "--max-steps", "7", "--permission-mode", "accept"])
				.expect("parse");
		let patch = cli_flags_patch(&args).expect("patch");
		let effective =
			aragent_android::config_store::load_effective(&paths, None, true, patch.as_ref())
				.expect("load");
		assert_eq!(effective.config.execution_max_steps, 7);
		assert_eq!(effective.config.permissions_mode, PermissionMode::Accept);

		let _ = std::fs::remove_file(&paths.global);
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn untrusted_and_disabled_discovery_skip_skill_scan() {
		let dir = std::env::temp_dir()
			.join(format!("aragent-cli-skills-{}", aragent_engine::unique_id("t")));
		let workspace = dir.join("workspace");
		let config = dir.join("config");
		let skill_dir = workspace.join(".omp").join("skills").join("demo");
		std::fs::create_dir_all(&skill_dir).expect("skill dir");
		std::fs::create_dir_all(&config).expect("config dir");
		std::fs::write(
			skill_dir.join("SKILL.md"),
			"---\nname: demo\ndescription: Demo\n---\nDemo body.\n",
		)
		.expect("skill");

		assert!(
			scan_skills_for(&workspace, &config, true, true).is_empty(),
			"untrusted must skip scanning"
		);
		assert!(
			scan_skills_for(&workspace, &config, false, false).is_empty(),
			"discovery.skills=false must skip scanning"
		);
		assert!(
			!scan_skills_for(&workspace, &config, false, true).is_empty(),
			"trusted discovery finds the skill"
		);
		let _ = std::fs::remove_dir_all(&dir);
	}
}

fn format_epoch_ms(epoch_ms: u64) -> String {
	let days = i64::try_from(epoch_ms / 86_400_000).unwrap_or_default();
	let seconds_of_day = (epoch_ms / 1000) % 86_400;
	let (hour, minute) = (seconds_of_day / 3600, seconds_of_day % 3600 / 60);
	let shifted = days + 719_468;
	let era = if shifted >= 0 {
		shifted
	} else {
		shifted - 146_096
	} / 146_097;
	let day_of_era = shifted - era * 146_097;
	let year_of_era =
		(day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
	let year_base = year_of_era + era * 400;
	let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
	let month_prime = (5 * day_of_year + 2) / 153;
	let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
	let month = month_prime + if month_prime < 10 { 3 } else { -9 };
	let year = if month <= 2 { year_base + 1 } else { year_base };
	format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}
