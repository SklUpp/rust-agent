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
	FileSearch, MemoryPort, ModelGateway, ModelUsage, Policy, PolicyConfig, SessionLog, Shell,
	SubagentSemaphorePolicy, ToolPolicy, TurnStatus, UnavailableWebSearchPort, WebFetchPort,
	WebSearchPort, Workspace, unique_id, wait_cancelled,
};
use async_trait::async_trait;
use clap::Parser;
use serde_json::{Value, json};
use tokio::sync::oneshot;

/// Minimal self-hosting agent CLI.
#[derive(Debug, Parser)]
#[command(name = "aragent-cli", version, about)]
struct Args {
	/// Workspace directory the session is rooted at.
	#[arg(long)]
	workspace:                PathBuf,
	/// Model id sent with `turn.prompt` (required to run a turn).
	#[arg(long)]
	model:                    Option<String>,
	/// Maximum engine steps per turn.
	#[arg(long, default_value_t = 100)]
	max_steps:                usize,
	/// Maximum subagent spawn nesting depth.
	#[arg(long)]
	max_spawn_depth:          Option<u32>,
	/// Common soft step budget for every subagent role.
	#[arg(long)]
	subagent_soft_steps:      Option<usize>,
	/// Explorer soft step budget override (nested over the common value).
	#[arg(long)]
	explorer_soft_steps:      Option<usize>,
	/// Reviewer soft step budget override (nested over the common value).
	#[arg(long)]
	reviewer_soft_steps:      Option<usize>,
	/// Hard step cap multiplier over the resolved soft cap (>= 1.0).
	#[arg(long)]
	subagent_hard_multiplier: Option<f32>,
	/// Permission mode: yolo, accept, prompt or readonly.
	#[arg(long, default_value = "yolo")]
	permission_mode:          String,
	/// Bare http(s) origin of the router / direct API.
	#[arg(long, default_value = "http://127.0.0.1:8299")]
	api_url:                  String,
	/// Router API key (falls back to `ARAGENT_API_KEY`).
	#[arg(long)]
	api_key:                  Option<String>,
	/// Cheaper/faster model used for compaction summarization.
	#[arg(long)]
	fast_model:               Option<String>,
	/// Reasoning effort level passed with the prompt (e.g. low, medium, high).
	#[arg(long)]
	thinking:                 Option<String>,
	/// Existing session id to resume; with no value, list sessions
	/// for the workspace and exit.
	#[arg(long, num_args = 0..=1, default_missing_value = "")]
	resume:                   Option<String>,
	/// Open the most recent session for the workspace instead of
	/// creating a new one.
	#[arg(long = "continue", conflicts_with = "resume")]
	continue_session:         bool,
	/// Output format: text (human) or json (JSONL events on stdout).
	#[arg(long, default_value = "text")]
	format:                   String,
	/// Compact the opened/resumed session (single-flight) and exit
	/// without prompting.
	#[arg(long)]
	compact:                  bool,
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

async fn run() -> Result<TurnStatus, Box<dyn std::error::Error>> {
	let args = Args::parse();
	if !matches!(args.format.as_str(), "text" | "json") {
		return Err("--format must be text or json".into());
	}
	let config_root = std::env::var_os("HOME")
		.map_or_else(|| args.workspace.clone(), PathBuf::from)
		.join(".aragent");
	let sessions_dir = config_root.join("sessions");
	if args.resume.as_deref() == Some("") {
		return list_sessions(&sessions_dir).await;
	}
	let prompt = read_prompt(args.prompt.as_deref()).await?;
	let api_key = resolve_api_key(args.api_key.as_deref());
	let workspace = std::fs::canonicalize(&args.workspace)
		.map_err(|error| format!("workspace {}: {error}", args.workspace.display()))?;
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
	let mut config = EngineConfig::default();
	config.max_steps = args.max_steps;
	config.fast_model = args
		.fast_model
		.clone()
		.filter(|model| !model.trim().is_empty());
	config.subagents.semaphore_policy = SubagentSemaphorePolicy::Queue;
	if let Some(depth) = args.max_spawn_depth {
		config.subagents.max_spawn_depth = depth;
	}
	if let Some(steps) = args.subagent_soft_steps {
		config.subagents.soft_steps = steps;
	}
	if let Some(steps) = args.explorer_soft_steps {
		config.subagents.roles.explorer.soft_steps = Some(steps);
	}
	if let Some(steps) = args.reviewer_soft_steps {
		config.subagents.roles.reviewer.soft_steps = Some(steps);
	}
	if let Some(multiplier) = args.subagent_hard_multiplier {
		config.subagents.hard_step_multiplier = multiplier;
	}
	let search_store = Arc::new(JsonlSessionStore::new(sessions_dir.clone())?);
	let store: Arc<dyn SessionLog> = search_store.clone();
	let memory: Arc<dyn MemoryPort> = Arc::new(SqliteMemoryPort::new(config_root.clone()));
	let skills =
		Arc::new(std::sync::RwLock::new(scan_skills(&workspace, Some(config_root.as_path()))));
	let manager = Arc::new(WorkspaceManager::new(
		workspace.clone(),
		sessions_dir,
		Some(config_root),
		config.max_output_bytes,
		2,
	)?);
	let initial = manager.initial_bundle()?;
	let workspace_port: Arc<dyn Workspace> = initial.workspace.clone();
	let shell: Arc<dyn Shell> = initial.shell.clone();
	let file_search: Arc<dyn FileSearch> = initial.file_search.clone();
	let web_search: Arc<dyn WebSearchPort> = if loopback {
		Arc::new(GatewayWebSearch::new(args.api_url.clone(), api_key.clone())?)
	} else {
		Arc::new(UnavailableWebSearchPort)
	};
	let web_fetch: Arc<dyn WebFetchPort> = Arc::new(GatewayWebFetch::new());
	let router: Arc<dyn ModelGateway> = Arc::new(RouterModelGateway::new(router_config)?);
	let policy: Arc<dyn Policy> =
		Arc::new(BashAwarePolicy::new(ToolPolicy::new(PolicyConfig::default())));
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
	host.set_git(Some(initial.git.clone()));
	host.set_session_search(Some(search_store.clone()));
	host.set_memory(memory);
	host.set_skills(skills);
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
) -> Result<TurnStatus, Box<dyn std::error::Error>> {
	host
		.execute("policy.set", json!({ "mode": args.permission_mode }))
		.await?;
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
				eprintln!("[tool] {name} {}", args_summary.trim());
			},
			AgentEvent::ToolResult { call_id, ok, error, .. } => {
				let status = if ok { "ok" } else { "error" };
				let detail = error.map_or_else(String::new, |error| format!(": {}", error.message));
				eprintln!("[tool] {call_id} {status}{detail}");
			},
			AgentEvent::ToolUpdate { call_id, text, .. } => {
				eprintln!("[tool] {call_id} {text}");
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
		eprintln!("\n[approval] {} {}: {}", prompt.tool, prompt.call_id, prompt.summary);
		for line in approval_preview(&prompt) {
			eprintln!("{line}");
		}
		eprintln!("Allow? [y/N]");
		let mut read = tokio::task::spawn_blocking(read_decision);
		tokio::select! {
			result = &mut read => match result {
				Ok(true) => ApprovalDecision::Allow,
				_ => ApprovalDecision::Deny,
			},
			_ = wait_cancelled(&mut cancel) => ApprovalDecision::Cancelled,
		}
	}

	fn respond(&self, _request_id: &str, _allow: bool) -> aragent_engine::Result<()> {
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

fn read_decision() -> bool {
	let mut line = String::new();
	std::io::stdin()
		.read_line(&mut line)
		.is_ok_and(|_| matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

async fn read_prompt(prompt: Option<&str>) -> Result<String, Box<dyn std::error::Error>> {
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
	let args = &prompt.arguments;
	let mut lines: Vec<String> = Vec::new();
	fn push_text(lines: &mut Vec<String>, text: &str, prefix: &str) {
		for raw in text.lines() {
			if lines.len() >= 120 {
				return;
			}
			lines.push(format!("{prefix}{raw}"));
		}
	}
	if let Some(path) = args.get("path").and_then(Value::as_str) {
		lines.push(format!("--- {path}"));
	}
	if let Some(input) = args.get("input").and_then(Value::as_str) {
		push_text(&mut lines, input, "");
	} else if let Some(patch) = args.get("patch").and_then(Value::as_str) {
		push_text(&mut lines, patch, "");
	} else if let Some(edits) = args.get("edits").and_then(Value::as_array) {
		for edit in edits {
			if lines.len() >= 120 {
				break;
			}
			for key in ["old", "old_string", "oldText"] {
				if let Some(old) = edit.get(key).and_then(Value::as_str) {
					push_text(&mut lines, old, "-");
					break;
				}
			}
			for key in ["new", "new_string", "newText"] {
				if let Some(new) = edit.get(key).and_then(Value::as_str) {
					push_text(&mut lines, new, "+");
					break;
				}
			}
		}
	} else if let Some(content) = args.get("content").and_then(Value::as_str) {
		push_text(&mut lines, content, "+");
	}
	if lines.is_empty() {
		let rendered = serde_json::to_string(args).unwrap_or_default();
		lines.push(rendered.chars().take(480).collect());
	}
	lines
		.into_iter()
		.map(|line| aragent_engine::secrets::redact_secrets(&line))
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

fn collect_answers(questions: &[AskQuestion]) -> Option<Vec<AskAnswer>> {
	let stdin = std::io::stdin();
	let mut answers = Vec::new();
	for question in questions {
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
		if stdin.read_line(&mut line).is_err() {
			return None;
		}
		let trimmed = line.trim();
		if trimmed.is_empty() {
			return None;
		}
		let mut selected = Vec::new();
		let mut custom = None;
		if question.multi {
			for part in trimmed.split(',') {
				match part.trim().parse::<usize>() {
					Ok(choice) if (1..=question.options.len()).contains(&choice) => {
						selected.push(question.options[choice - 1].label.clone());
					},
					_ => return None,
				}
			}
		} else {
			match trimmed.parse::<usize>() {
				Ok(choice) if (1..=question.options.len()).contains(&choice) => {
					selected.push(question.options[choice - 1].label.clone());
				},
				_ => custom = Some(trimmed.to_string()),
			}
		}
		answers.push(AskAnswer {
			id:               question.id.clone(),
			selected_options: selected,
			custom_input:     custom,
		});
	}
	Some(answers)
}

async fn list_sessions(sessions_dir: &Path) -> Result<TurnStatus, Box<dyn std::error::Error>> {
	let store = JsonlSessionStore::new(sessions_dir.to_path_buf())?;
	let mut summaries = store.list().await?;
	summaries.sort_by(|left, right| {
		right
			.created_at
			.cmp(&left.created_at)
			.then_with(|| right.id.cmp(&left.id))
	});
	println!("SESSION  DATE  WORKSPACE  FIRST PROMPT");
	for summary in &summaries {
		println!(
			"{}  {}  {}  {}",
			summary.id,
			format_epoch_ms(summary.created_at),
			summary.workspace,
			first_user_text(sessions_dir, &summary.id)
		);
	}
	Ok(TurnStatus::Completed)
}

async fn latest_session_for_workspace(
	store: &JsonlSessionStore,
	workspace: &Path,
) -> Result<String, Box<dyn std::error::Error>> {
	let workspace_text = workspace.to_string_lossy().into_owned();
	let latest = store
		.list()
		.await?
		.into_iter()
		.filter(|summary| summary.workspace == workspace_text)
		.max_by(|left, right| {
			left
				.created_at
				.cmp(&right.created_at)
				.then_with(|| left.id.cmp(&right.id))
		});
	latest
		.map(|summary| summary.id)
		.ok_or_else(|| format!("no session to continue for workspace {}", workspace.display()).into())
}

fn first_user_text(sessions_dir: &Path, session_id: &str) -> String {
	let path = sessions_dir.join(format!("{session_id}.jsonl"));
	let Ok(file) = std::fs::File::open(&path) else {
		return String::from("-");
	};
	let reader = std::io::BufReader::new(file);
	for line in reader.lines().take(256) {
		let Ok(line) = line else {
			break;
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
		let truncated: String = collapsed.chars().take(60).collect();
		return if collapsed.chars().count() > 60 {
			format!("{truncated}…")
		} else {
			truncated
		};
	}
	String::from("-")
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
