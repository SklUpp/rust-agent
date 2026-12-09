//! `arag` binary entry point: resolve files, then hand turns to the runner.

mod tui;

use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aragent::{
	Error, Result, acp,
	agent::{self, AgentRunner, ExtraTool, RunRequest},
	agents,
	approve::{ApprovalMode, Approvals},
	args::{
		Cli, Command, ExportFormat, ImportFormat, is_read_only_startup,
		normalize_continue_session_args, parse_cli, refused_verb_message,
	},
	autolearn::{self, LocalLearnTool, ManageSkillTool, MemoryBackend},
	catalog::Catalog,
	check::{self, CleanseDiagnostic, CleanseDiagnosticReport, CleanseSeverity},
	commit, completions,
	config::Config,
	config_cmd, daemon_broker,
	deadline::{self, Deadline},
	dirs, doctor, file_mentions,
	foreign_session::{self, ForeignSessionSource, ForeignSessionStore},
	goal::{self, GoalMode, GoalModeState, GoalPersist, GoalRuntime, RestorePlan, TokenCounters},
	goal_tool::{GOAL_TOOL_NAME, GoalTool},
	local_cmd, local_memory, local_models,
	memory_protocol::MemoryUrlHandler,
	output::{self, OutputMode, Reporter, session_id},
	plan_yolo, prewalk, process_cli, profile,
	prompts::{self, Prompts},
	repl,
	rpc::{
		RpcMode,
		session::{RpcLaunch, SteerFn, SteeringMessage},
	},
	runtime::{self, PiAgentRunner},
	security_cmd,
	session::{
		self, ContentPart, MessageContent, MessageEntry, SessionMessage, SessionOptions,
		SessionStore, TurnBuilder, TurnRecord,
	},
	session_checkpoint::CheckpointHost,
	session_store::{SessionBundle, SqliteStore},
	skill_protocol::SkillUrlHandler,
	skills::{self, LoadOptions, SkillSnapshot},
	tool_commands, worktree_cmd,
};
use clap::Parser;

#[derive(Debug)]
struct CliError {
	message: String,
	code: u8,
}

impl CliError {
	fn fail(msg: impl Into<String>) -> Self {
		Self { message: msg.into(), code: aragent::EXIT_FAILURE }
	}

	fn usage(msg: impl Into<String>) -> Self {
		Self { message: msg.into(), code: aragent::EXIT_USAGE }
	}

	/// Non-zero exit whose explanation was already printed on stdout.
	fn silent(code: u8) -> Self {
		Self { message: String::new(), code }
	}
}

/// Prewalk and plan-yolo both own the one-way model switch. Reject an
/// effective pair from flags or settings before any session/provider starts.
fn reject_dual_startup_arms(
	prewalk_armed: bool,
	plan_yolo_armed: bool,
) -> std::result::Result<(), CliError> {
	if prewalk_armed && plan_yolo_armed {
		return Err(CliError::usage(
			"--plan-yolo cannot be combined with an effective prewalk arm \
			 (--prewalk, --prewalk-into, or prewalk.enabled); choose one startup switch",
		));
	}
	Ok(())
}

fn base_dir(cli: &Cli) -> Result<PathBuf> {
	match &cli.cwd {
		Some(cwd) => Ok(dirs::absolute(&std::env::current_dir()?, cwd)),
		None => Ok(std::env::current_dir()?),
	}
}

/// `arag security` dispatch, split out of `run()` so a test can drive
/// clap-parsed argv through the real handler with an isolated state root.
fn run_security_command(
	cli: &Cli,
	state_root: Option<&Path>,
	out: &mut impl Write,
) -> std::result::Result<(), CliError> {
	let base = base_dir(cli)?;
	let Some(Command::Security { action, target, repo, scan_id, json }) = &cli.command else {
		return Err(CliError::usage("security dispatch requires a `security` command"));
	};
	let request = security_cmd::Request {
		action: action.clone(),
		target: target.clone(),
		repo: repo.clone(),
		scan_id: scan_id.clone(),
		json: *json,
	};
	security_cmd::run_with_state_root(&request, &base, state_root, out)
		.map_err(|err| CliError::fail(err.to_string()))
}

/// `arag trust` dispatch: an explicit relative `PATH` is relative to the
/// effective `--cwd`, not to the process working directory.
fn run_trust_cli(
	action: Option<&str>,
	path: Option<&Path>,
	json: bool,
	cwd: &Path,
	agent_dir: &Path,
	out: &mut dyn Write,
) -> std::result::Result<(), CliError> {
	let target = path.map(|path| dirs::absolute(cwd, path));
	aragent::trust::run_trust_command(action, target.as_deref(), json, cwd, agent_dir, out)
		.map_err(|err| CliError::fail(err.to_string()))
}

/// Best-effort credential registration for commands that render or inspect
/// stored content before the normal run path loads config/auth. Missing or
/// malformed config/auth must never fail export or inspect.
fn register_startup_credentials(config: Option<&Config>, cli_api_key: Option<&str>) {
	let agent_db = dirs::agent_dir().join("agent.db");
	register_startup_credentials_at(config, cli_api_key, &agent_db);
}

fn register_startup_credentials_at(
	config: Option<&Config>,
	cli_api_key: Option<&str>,
	agent_db: &Path,
) {
	if let Some(key) = cli_api_key.filter(|key| !key.is_empty()) {
		aragent::auth::known_secrets::register(key);
	}
	if let Some(config) = config {
		for provider in config.providers.keys() {
			let _ = config.resolve_api_key(provider);
		}
		if let Some(key) = config
			.memory_embeddings_api_key
			.as_deref()
			.filter(|key| !key.is_empty())
		{
			aragent::auth::known_secrets::register(key);
		}
	}
	// Register every declared environment key first. This must not depend on
	// `agent.db` opening successfully: `peek_api_key` stops at the selected
	// stored credential and an unreadable database must not hide env secrets.
	for entry in aragent::auth::registry::PROVIDERS {
		if let Some(vars) = aragent::auth::AuthBackend::env_var_names(entry.id) {
			for var in vars {
				if let Ok(value) = std::env::var(var) {
					let value = value.trim();
					if !value.is_empty() {
						aragent::auth::known_secrets::register(value);
					}
				}
			}
		}
	}
	for var in ["SEARXNG_TOKEN", "SEARXNG_BASIC_PASSWORD"] {
		if let Ok(value) = std::env::var(var) {
			let value = value.trim();
			if !value.is_empty() {
				aragent::auth::known_secrets::register(value);
			}
		}
	}
	// `peek_api_key` also reads declared environment variables. Use an
	// in-memory store when no database exists so provider keys are still
	// registered without creating an unrelated `agent.db`.
	let auth = if agent_db.is_file() {
		aragent::auth::AuthBackend::open_at(agent_db)
	} else {
		aragent::auth::AuthBackend::in_memory()
	};
	if let Ok(auth) = auth {
		for entry in aragent::auth::registry::PROVIDERS {
			let _ = auth.peek_api_key(entry.id);
			// Keep the selected env key registered even if it is the first of
			// several declared variables.
			if let Some(env_key) = auth.env_api_key(entry.id) {
				aragent::auth::known_secrets::register(&env_key);
			}
		}
	}
}

fn register_startup_credentials_for(cli: &Cli, base: &Path) {
	let config = Config::load_run(&cli.config, Some(base)).ok();
	register_startup_credentials(config.as_ref(), None);
}

/// Map a handler's explicit exit code to the CLI result: zero succeeds, any
/// other code is silent because the handler already rendered its output.
fn local_exit(code: u8) -> std::result::Result<(), CliError> {
	if code == aragent::EXIT_SUCCESS {
		Ok(())
	} else {
		Err(CliError::silent(code))
	}
}

impl From<Error> for CliError {
	fn from(err: Error) -> Self {
		let msg = err.to_string();
		if msg.contains("legacy v1 session log: read-only")
			|| msg.contains("cannot append to legacy v1 session log")
		{
			Self::usage(msg)
		} else {
			Self::fail(msg)
		}
	}
}

/// Releases a loop waiting on a turn-end ack when the consumer returns early,
/// errors, or drops the stream.
struct TurnAckGuard(Arc<pi_agent::TurnAck>);

impl Drop for TurnAckGuard {
	fn drop(&mut self) {
		self.0.cancel();
	}
}

impl From<std::io::Error> for CliError {
	fn from(err: std::io::Error) -> Self {
		Self::fail(err.to_string())
	}
}

fn main() -> std::process::ExitCode {
	// Crash diagnostics before anything else can panic. `panic_scope_active`
	// distinguishes shell/builtin recovered panics (persisted quietly) from
	// fatal crashes (persisted + printed + chained).
	aragent::crash_handler::install_with_probe(Some(pi_agent::panic_scope_active));
	// reqwest is compiled with `rustls-no-provider`; pin ring as the process
	// provider before any HTTP client is built.
	pi_agent::ensure_crypto_provider();
	let exit = match run() {
		Ok(()) => std::process::ExitCode::from(aragent::EXIT_SUCCESS),
		Err(error) => {
			if !error.message.is_empty() {
				eprintln!("{}", error.message);
			}
			std::process::ExitCode::from(error.code)
		},
	};
	// Bounded drain: the final queued `termux-wake-unlock` must reach the
	// helper before the process exits. No-op when no wake lock was taken.
	aragent::wake_lock::shutdown();
	exit
}

fn run() -> std::result::Result<(), CliError> {
	// Bootstrap before clap (as `runCli` does before `parseArgs`): profile flags
	// are cracked out of raw argv with the shared value-consumption contract so
	// `--system-prompt --profile` stays literal and invalid OMP_PROFILE errors
	// even for `--help`.
	let bootstrap = profile::extract_cli_flags(std::env::args_os().collect())?;
	// A known upstream verb this binary does not run must fail here, before the
	// profile, config, session, provider, or JS runtime starts. Without this
	// guard clap accepts `arag acp` as the positional prompt "acp" and the agent
	// runtime treats a command as text, which looks like a successful launch.
	if let Some(message) = refused_verb_message(&bootstrap.argv) {
		return Err(CliError::usage(message));
	}
	let profile = profile::resolve_cli(bootstrap.profile.as_deref())?;
	// Copy-only legacy `~/.omp` -> `~/.aragent` migration. Runs before the
	// profile environment is applied and never mutates the legacy tree. Skipped
	// for read-only startup (`--help`, `--version`, `doctor`) so a help dump or
	// read-only report cannot create the new config root, and for hidden workers,
	// which run inside an already-resolved profile scope.
	if !is_read_only_startup(&bootstrap.argv)
		&& !daemon_broker::is_worker_invocation()
		&& !pi_agent::lsp::mux::worker::is_worker_invocation()
	{
		aragent::migration::migrate_if_needed();
	}
	profile::activate(profile.as_deref());
	// Hidden worker dispatch before clap/config/session boot: the broker worker
	// is a separate process carrying its own scope in the environment, not a
	// user CLI invocation.
	if daemon_broker::is_worker_invocation() {
		daemon_broker::run_worker().map_err(CliError::fail)?;
		return Ok(());
	}
	// The shared LSP mux is the same kind of hidden worker: broker-spawned with
	// its endpoint and project scope in the environment. Dispatch before clap,
	// config, and session boot so a worker never looks like a user command.
	if pi_agent::lsp::mux::worker::is_worker_invocation() {
		let args: Vec<std::ffi::OsString> = std::env::args_os().skip(2).collect();
		pi_agent::lsp::mux::worker::run_mux_worker_blocking(&args).map_err(CliError::fail)?;
		return Ok(());
	}
	// OMP-style layered `.env` loading: `agent_dir/.env` then the project
	// `.env`. Applied before clap/config/runtime boot and while this is still
	// the only thread, so later env reads see the same values. Values are never
	// logged; only the loaded names would be, and even that is dropped here.
	// SAFETY: no worker or runtime thread exists yet on this path.
	let dotenv_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
	let _ = unsafe { aragent::env_loader::load_dotenv_layers(&dotenv_cwd, &dirs::agent_dir()) };
	// Share this profile's exact runtime scope with `pi-agent` broker clients.
	daemon_broker::share_runtime_root(&dirs::agent_dir());
	let mut cli = parse_cli(bootstrap.argv.clone());
	// `--continue <uuid>` names a session (TS parity), not prompt text.
	normalize_continue_session_args(&mut cli, &bootstrap.argv);
	// TS `main.ts` sets `PI_NO_PTY=1` for the process; tool children inherit it
	// through `AgentContext.env`, so their bash never selects an interactive
	// user-shell PTY. The Rust foreground bash tool has no PTY path, making the
	// environment the portable half of the contract.
	if cli.no_pty {
		// SAFETY: startup is single-threaded here; the runner and every worker
		// thread are created later.
		unsafe { std::env::set_var("PI_NO_PTY", "1") };
	}
	if let Some(alias_name) = &bootstrap.alias {
		let result = profile::install_alias(alias_name, profile.as_deref())?;
		print!(
			"Created {} for profile {} in {}\nRestart your shell or run: {}\nThen use: {} update, {} --version, or {}\n",
			result.alias_name,
			result.profile,
			result.config_path.display(),
			result.reloaded_with,
			result.alias_name,
			result.alias_name,
			result.alias_name,
		);
		return Ok(());
	}
	// TS `--export` startup fast-path: export the named session log and exit
	// before config, auth, provider, or live session startup. The first
	// positional operand is the output path (`parsedArgs.messages[0]` in TS). A
	// parsed subcommand owns its own surface (`arag export ...`), so it wins;
	// `parse_cli` has already dispatched any registered verb found behind the
	// flag (`arag --export log.jsonl launch`), leaving the log's own `.html`
	// sibling as the output.
	if let (Some(session), None) = (cli.export.as_deref(), &cli.command) {
		maybe_auto_chdir(&cli);
		let base = match &cli.cwd {
			Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
			None => std::env::current_dir()?,
		};
		register_startup_credentials_for(&cli, &base);
		let output = cli.prompt.first().map(PathBuf::from);
		let path = run_export_command(
			Some(session),
			output.as_deref(),
			ExportFormat::Html,
			&base,
			cli.session_dir.as_deref(),
		)?;
		if let Some(path) = path {
			println!("Exported to: {}", path.display());
		}
		return Ok(());
	}
	// `agents`, `models`, read/grep, `check`, and completion commands run before
	// the agent runtime, config, and sessions are loaded: unpacking definitions,
	// listing the catalog, running project checkers, or generating a script must
	// never boot a session, read config, or touch the network.
	match &cli.command {
		Some(Command::Agents { action, dir, user, project, force, json }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			let Some(action) = action.as_deref() else {
				agents::print_help()?;
				return Ok(());
			};
			if action != "unpack" {
				return Err(CliError::usage(format!(
					"Unknown agents action '{action}'. Expected: unpack"
				)));
			}
			let summary = agents::unpack(
				&base,
				&agents::UnpackOptions {
					force: *force,
					dir: dir.clone(),
					user: *user,
					project: *project,
				},
			)?;
			agents::print_unpack(&summary, *json)?;
			return Ok(());
		},
		Some(Command::Models { action, pattern, json, extension, no_extensions, config }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			// Root `--config` (before the subcommand) plus command-level overlays,
			// later files winning, like the run path.
			let request = local_models::Request {
				action: action.clone(),
				pattern: pattern.clone(),
				json: *json,
				extensions: extension.clone(),
				no_extensions: *no_extensions,
				config: cli.config.iter().chain(config).cloned().collect(),
			};
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			// `refresh` is the live path: query each configured endpoint instead
			// of reporting the file-backed catalog. Endpoint errors are surfaced
			// per provider, never hidden behind the static listing.
			if request.action.as_deref() == Some("refresh") && request.extensions.is_empty() {
				let config = Config::load_run(&request.config, Some(&base))
					.map_err(|err| CliError::fail(err.to_string()))?;
				let runtime = tokio::runtime::Builder::new_current_thread()
					.enable_all()
					.build()
					.map_err(|err| CliError::fail(format!("cannot start refresh runtime: {err}")))?;
				let filter = request
					.pattern
					.as_deref()
					.filter(|value| !value.trim().is_empty());
				let mut report = serde_json::Map::new();
				for (provider, provider_config) in &config.providers {
					if let Some(filter) = filter
						&& !provider.contains(filter)
					{
						continue;
					}
					match runtime
						.block_on(local_models::fetch_models_for_endpoint(provider, provider_config))
					{
						Ok(models) => {
							let mut ids: Vec<String> = models.into_keys().collect();
							ids.sort();
							report.insert(
								provider.clone(),
								serde_json::Value::Array(
									ids.iter().cloned().map(serde_json::Value::String).collect(),
								),
							);
							if !request.json {
								writeln!(out, "{provider}: {} model(s)", ids.len())
									.map_err(|err| CliError::fail(err.to_string()))?;
								for id in ids {
									writeln!(out, "  {id}")
										.map_err(|err| CliError::fail(err.to_string()))?;
								}
							}
						},
						Err(error) => {
							if request.json {
								report
									.insert(provider.clone(), serde_json::Value::String(error.to_string()));
							} else {
								writeln!(out, "{provider}: {error}")
									.map_err(|err| CliError::fail(err.to_string()))?;
							}
						},
					}
				}
				if request.json {
					let document = serde_json::Value::Object(report);
					writeln!(out, "{}", serde_json::to_string_pretty(&document).unwrap_or_default())
						.map_err(|err| CliError::fail(err.to_string()))?;
				}
				out.flush().map_err(|err| CliError::fail(err.to_string()))?;
				return Ok(());
			}
			local_models::run(&request, &base, &mut out)
				.map_err(|err| CliError::fail(err.to_string()))?;
			return Ok(());
		},
		Some(Command::Read { path }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			let path = path.as_deref().unwrap_or("");
			// `memory://` needs the same handler and backend gate the session
			// router uses; ordinary file reads stay config-free.
			let (memory_agent_dir, memory_backend) = if path.starts_with("memory://") {
				let config = Config::load_run(&cli.config, Some(&base))?;
				(Some(dirs::agent_dir()), config.memory_backend())
			} else {
				(None, MemoryBackend::Off)
			};
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			tool_commands::run_read_with_memory(
				path,
				&base,
				memory_agent_dir.as_deref(),
				memory_backend,
				&mut out,
			)
			.map_err(CliError::fail)?;
			return Ok(());
		},
		Some(Command::Memory { action, args }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			let config = Config::load_run(&cli.config, Some(&base))?;
			let mut argv = Vec::with_capacity(args.len() + 1);
			if let Some(action) = action {
				argv.push(action.clone());
			}
			argv.extend(args.iter().cloned());
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			let embedding = config.embedding_provider();
			aragent::memory_cmd::execute_with_session_and_embeddings(
				&argv,
				&dirs::agent_dir(),
				&base,
				None,
				embedding.as_deref(),
				config.memory_backend(),
				&mut out,
			)
			.map_err(CliError::fail)?;
			return Ok(());
		},
		Some(Command::Grep { pattern, path, glob, limit, context, files, count, no_gitignore }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			let mode = tool_commands::cli_mode(*count, *files);
			let request = tool_commands::GrepRequest {
				pattern: pattern.clone().unwrap_or_default(),
				path: path.clone().unwrap_or_else(|| ".".to_string()),
				glob: glob.clone(),
				limit: *limit,
				context: *context,
				mode,
				gitignore: !*no_gitignore,
			};
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			tool_commands::run_grep(&request, &base, &mut out).map_err(CliError::fail)?;
			return Ok(());
		},
		Some(Command::Config { action, key, value, json }) => {
			let action = match action.as_deref() {
				None => config_cmd::Action::List,
				Some(raw) => config_cmd::Action::parse(raw)
					.ok_or_else(|| CliError::fail(config_cmd::unknown_action(raw).to_string()))?,
			};
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			let request = config_cmd::Request {
				action,
				key: key.clone(),
				value: if value.is_empty() {
					None
				} else {
					Some(value.join(" "))
				},
				json: *json,
				cwd: base,
				overlays: cli.config.clone(),
			};
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			config_cmd::run(&request, &mut out).map_err(|err| CliError::fail(err.to_string()))?;
			out.flush().map_err(|err| CliError::fail(err.to_string()))?;
			return Ok(());
		},
		Some(Command::Trust { action, path, json }) => {
			let cwd = base_dir(&cli)?;
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			run_trust_cli(
				action.as_deref(),
				path.as_deref(),
				*json,
				&cwd,
				&dirs::agent_dir(),
				&mut out,
			)?;
			out.flush().map_err(|err| CliError::fail(err.to_string()))?;
			return Ok(());
		},
		Some(Command::Worktree { action, all, dry_run, json }) => {
			let cwd = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			// `worktree.base` is the raw effective setting value (same layers as
			// `config get`); `resolve_base` owns getWorktreesDir semantics:
			// `OMP_WORKTREE_DIR` first, then `~` expansion + absolute
			// normalisation, then the XDG data-root default.
			let configured = match config_cmd::effective_setting(&cwd, &cli.config, "worktree.base")? {
				Some(serde_json::Value::String(path)) => Some(PathBuf::from(path)),
				_ => None,
			};
			let base = worktree_cmd::resolve_base(configured.as_deref()).map_err(CliError::usage)?;
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			match action.as_deref().unwrap_or("list") {
				"list" => {
					worktree_cmd::list_worktrees(&base, *json, &mut out)
						.map_err(|err| CliError::fail(err.to_string()))?;
				},
				"clear" => {
					let options =
						worktree_cmd::ClearOptions { all: *all, dry_run: *dry_run, json: *json };
					let report = worktree_cmd::clear_worktrees(&base, &options, &mut out)
						.map_err(|err| CliError::fail(err.to_string()))?;
					out.flush().map_err(|err| CliError::fail(err.to_string()))?;
					if report.exit_failure() {
						return Err(CliError::silent(aragent::EXIT_FAILURE));
					}
					return Ok(());
				},
				other => {
					return Err(CliError::usage(format!(
						"Unknown worktree action '{other}'. Expected: list | clear"
					)));
				},
			}
			out.flush().map_err(|err| CliError::fail(err.to_string()))?;
			return Ok(());
		},
		Some(Command::Ps {
			action,
			name,
			all,
			json,
			plain,
			dir,
			global,
			follow,
			head,
			lines,
			grep,
			timeout,
		}) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			let request = process_cli::PsRequest {
				action: action.clone().unwrap_or_else(|| "list".to_string()),
				name: name.clone(),
				all: *all,
				json: *json,
				plain: *plain,
				dir: dir.as_ref().map(|dir| dirs::absolute(&base, dir)),
				global: global.clone(),
				follow: *follow,
				head: *head,
				lines: *lines,
				grep: grep.clone(),
				timeout: *timeout,
			};
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			return process_cli::run(&request, &mut out).map_err(CliError::fail);
		},
		Some(Command::Search { query, recency, limit }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			let config = Config::load_run(&cli.config, Some(base.as_path()))
				.map_err(|err| CliError::fail(err.to_string()))?;
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			run_search_command(
				&query.join(" "),
				recency.as_deref(),
				*limit,
				&config,
				&base,
				&mut out,
			)?;
			return Ok(());
		},
		Some(Command::Export { session, output, format }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			register_startup_credentials_for(&cli, &base);
			let path = run_export_command(
				session.as_deref(),
				output.as_deref(),
				*format,
				&base,
				cli.session_dir.as_deref(),
			)?;
			if let Some(path) = path {
				println!("Exported to: {}", path.display());
			}
			return Ok(());
		},
		Some(Command::Import { path, from, session_dir, cwd, detach_parent, json }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			let target_dir = match session_dir {
				Some(dir) => dirs::absolute(&base, dir),
				None => session::compute_default_session_dir(&base, None),
			};
			let record_cwd = match cwd {
				Some(dir) => dirs::absolute(&base, dir),
				None => base.clone(),
			};
			let report = run_import_command(path, *from, &target_dir, &record_cwd, *detach_parent)?;
			if *json {
				println!(
					"{}",
					serde_json::to_string_pretty(&report)
						.map_err(|err| CliError::fail(err.to_string()))?
				);
			} else {
				let path = report
					.get("path")
					.and_then(|v| v.as_str())
					.unwrap_or_default();
				let id = report
					.get("session_id")
					.and_then(|v| v.as_str())
					.unwrap_or_default();
				println!("Imported {id} to {path}");
			}
			return Ok(());
		},
		Some(Command::Inspect { session, db, context, json }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			register_startup_credentials_for(&cli, &base);
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			run_inspect_command(
				session.as_deref(),
				*db,
				*context,
				*json,
				&base,
				cli.session_dir.as_deref(),
				&mut out,
			)?;
			return Ok(());
		},
		Some(Command::Stats { session }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			register_startup_credentials_for(&cli, &base);
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			run_stats_command(session.as_deref(), &base, cli.session_dir.as_deref(), &mut out)?;
			return Ok(());
		},
		Some(Command::Render { session, output }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			register_startup_credentials_for(&cli, &base);
			run_render_command(
				session.as_deref(),
				output.as_deref(),
				&base,
				cli.session_dir.as_deref(),
			)?;
			return Ok(());
		},
		Some(Command::Cleanse { session, confirm }) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			register_startup_credentials_for(&cli, &base);
			run_cleanse_command(session.as_deref(), *confirm, &base, cli.session_dir.as_deref())?;
			return Ok(());
		},
		Some(Command::Check { path, tests, checker, json }) => {
			let base = base_dir(&cli)?;
			let project = path
				.as_deref()
				.map_or_else(|| base.clone(), |path| dirs::absolute(&base, path));
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			let found = run_check_command(&project, *tests, checker, *json, &mut out)?;
			return local_exit(if found {
				aragent::EXIT_FAILURE
			} else {
				aragent::EXIT_SUCCESS
			});
		},
		Some(Command::Commit {
			message,
			files,
			all,
			dry_run,
			push,
			no_changelog,
			legacy,
			context,
			model,
		}) => {
			let base = match &cli.cwd {
				Some(cwd) => dirs::absolute(&std::env::current_dir()?, cwd),
				None => std::env::current_dir()?,
			};
			let options = commit::CommitOptions {
				message: message.clone(),
				files: files.clone(),
				all: *all,
				dry_run: *dry_run,
				push: *push,
				no_changelog: *no_changelog,
				legacy: *legacy,
				context: context.clone(),
				model: model.clone(),
			};
			commit::run_commit(&options, &base).map_err(CliError::fail)?;
			return Ok(());
		},
		Some(Command::Ttsr {
			action,
			snippet,
			file,
			rule,
			source,
			tool,
			path,
			verbose,
			json,
			no_gitignore,
			max_bytes,
		}) => {
			let base = base_dir(&cli)?;
			let opts = local_cmd::TtsrOptions {
				action: action.clone(),
				snippet: snippet.clone(),
				file: file.clone(),
				rule: rule.clone(),
				source: source.clone(),
				tool: tool.clone(),
				path: path.clone(),
				verbose: *verbose,
				json: *json,
				no_gitignore: *no_gitignore,
				max_bytes: *max_bytes,
			};
			let stdout = io::stdout();
			let stderr = io::stderr();
			let mut out = io::BufWriter::new(stdout.lock());
			let mut err = io::BufWriter::new(stderr.lock());
			let code = local_cmd::run_ttsr(&opts, &base, &mut out, &mut err)?;
			out.flush()?;
			err.flush()?;
			return local_exit(code);
		},
		Some(Command::Gallery { tool, state, width, expanded, plain }) => {
			let opts = local_cmd::GalleryOptions {
				tool: tool.clone(),
				states: state.clone(),
				width: *width,
				expanded: *expanded,
				plain: *plain,
			};
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			let code = local_cmd::run_gallery(&opts, &mut out)?;
			out.flush()?;
			return local_exit(code);
		},
		Some(Command::Grievances { action: _, limit, tool, json }) => {
			let opts = local_cmd::GrievancesOptions { limit: *limit, tool: tool.clone(), json: *json };
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			let code = local_cmd::run_grievances(&opts, &mut out)?;
			out.flush()?;
			return local_exit(code);
		},
		Some(Command::Gc {
			apply,
			json,
			agent_dir,
			blobs,
			archive,
			wal,
			cold_archive_after_days,
			retain_newest_global,
			retain_newest_per_cwd,
		}) => {
			let base = base_dir(&cli)?;
			let opts = local_cmd::GcOptions {
				apply: *apply,
				json: *json,
				agent_dir: agent_dir.clone(),
				blobs: *blobs,
				archive: *archive,
				wal: *wal,
				cold_archive_after_days: *cold_archive_after_days,
				retain_newest_global: *retain_newest_global,
				retain_newest_per_cwd: *retain_newest_per_cwd,
			};
			let stdout = io::stdout();
			let stderr = io::stderr();
			let mut out = io::BufWriter::new(stdout.lock());
			let mut err = io::BufWriter::new(stderr.lock());
			let code = local_cmd::run_gc(&opts, &base, &mut out, &mut err)?;
			out.flush()?;
			err.flush()?;
			return local_exit(code);
		},
		Some(Command::Doctor {
			fix,
			json,
			session_dir,
			prune_artifacts,
			redact_legacy,
			backup,
			yes,
			reset_probes,
		}) => {
			let base = base_dir(&cli)?;
			let sessions = session_dir
				.as_ref()
				.or(cli.session_dir.as_ref())
				.map(|dir| dirs::absolute(&base, dir));
			if let Some(dir) = &sessions
				&& dir.exists()
				&& !dir.is_dir()
			{
				return Err(CliError::usage(format!(
					"arag doctor --session-dir {} is not a directory",
					dir.display()
				)));
			}
			let opts = doctor::DoctorOptions {
				fix: *fix,
				json: *json,
				session_dir: sessions,
				prune_artifacts: *prune_artifacts,
				redact_legacy: *redact_legacy,
				backup: backup.as_ref().map(|path| dirs::absolute(&base, path)),
				yes: *yes,
				reset_probes: *reset_probes,
				overlays: cli.config.clone(),
			};
			doctor::validate_options(&opts).map_err(CliError::usage)?;
			register_startup_credentials_for(&cli, &base);
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			let code = doctor::run_doctor(&opts, &base, &mut out)
				.map_err(|error| CliError::usage(error.to_string()))?;
			out.flush()
				.map_err(|error| CliError::usage(error.to_string()))?;
			return local_exit(code);
		},
		Some(Command::InternalProbe { syscall }) => {
			return local_exit(doctor::run_internal_probe(syscall));
		},
		Some(Command::Setup { component, check, json }) => {
			let base = base_dir(&cli)?;
			let opts =
				local_cmd::SetupOptions { component: component.clone(), check: *check, json: *json };
			let stdout = io::stdout();
			let stderr = io::stderr();
			let mut out = io::BufWriter::new(stdout.lock());
			let mut err = io::BufWriter::new(stderr.lock());
			let code = local_cmd::run_setup(&opts, &base, &mut out, &mut err)?;
			out.flush()?;
			err.flush()?;
			return local_exit(code);
		},
		Some(Command::Security { .. }) => {
			let stdout = io::stdout();
			let mut out = io::BufWriter::new(stdout.lock());
			run_security_command(&cli, None, &mut out)?;
			out.flush().map_err(|err| CliError::fail(err.to_string()))?;
			return Ok(());
		},
		Some(Command::Completions { shell }) => {
			return completions::run(shell.as_deref()).map_err(|message| CliError::fail(message));
		},
		Some(Command::Complete { args }) => {
			completions::complete(args);
			return Ok(());
		},
		_ => {},
	}
	// One shared runner instance: it is the installed `AgentRunner` and the
	// concrete type behind the live steering channel (`RpcLaunch.steer`), so a
	// turn and a steering hook never drive two runtimes.
	let native_runner = Arc::new(PiAgentRunner::new()?);
	// The installed `AgentRunner` holds an `Arc` in a static, so the runner's
	// own `Drop` never runs when this process exits; this guard runs the
	// explicit teardown (supervisor, eval bridge, LSP clients, debug adapters)
	// on every return path below, including the `?` errors. RPC returns only
	// after its input is drained, so the guard never cuts a live turn short.
	let runner_shutdown = runtime::RunnerShutdownGuard::new(Arc::clone(&native_runner));
	if agent::install(Box::new(Arc::clone(&native_runner))).is_err() {
		return Err(CliError::fail("agent runtime already registered"));
	}
	let Some(runner) = agent::runner() else {
		return Err(CliError::fail(agent::MISSING_RUNTIME));
	};

	// TS `applyStartupCwd`: an explicit `--cwd` owns the launch directory;
	// otherwise a launch from `$HOME` moves to a temp dir unless `--allow-home`.
	maybe_auto_chdir(&cli);
	// Project discovery (and relative overlays) use the effective run directory:
	// an explicit `--cwd` first, else the base config `cwd`, else the process cwd.
	let mut config = Config::load_run(&cli.config, cli.cwd.as_deref())?;
	// Dedicated flags are the runtime override layer: they win over every file.
	config.apply_runtime(&cli);
	// Local diagnostics start once the settings layer is final and stop (drain
	// and join) on every return path below. Disabled means no open, no writes
	// and no removal of an existing database.
	let _diagnostics_guard = aragent::diagnostics::install(&config);
	// Rebinding moves the guard later on the stack so it drops (tears down the
	// runner and any child lifecycle) before the diagnostics writer is drained
	// and joined.
	let _runner_shutdown = runner_shutdown;
	let cwd = resolve_cwd(cli.cwd.clone(), config.cwd.clone())?;
	config.normalize_workspace_roots(&cwd);
	let processed_cli_files = if !cli.file_args.is_empty() {
		process_cli_file_args(&cli.file_args, &cwd)?
	} else {
		ProcessedCliFiles::default()
	};
	if cli.resume.as_deref() == Some("")
		&& (!io::stdin().is_terminal() || !io::stdout().is_terminal())
	{
		return Err(CliError::usage(
			"Non-interactive environment cannot display session picker. Specify a session ID or file path with --resume <id>.",
		));
	}

	// Foreign and session flags validation
	if cli.from_claude && cli.from_codex {
		return Err(CliError::usage("--from-claude and --from-codex cannot be used together"));
	}
	let foreign_source = if cli.from_claude {
		Some(foreign_session::ForeignSessionSource::Claude)
	} else if cli.from_codex {
		Some(foreign_session::ForeignSessionSource::Codex)
	} else {
		None
	};
	if let Some(src) = foreign_source {
		let src_name = src.to_string().to_ascii_lowercase();
		if cli.no_session {
			return Err(CliError::usage(format!("--from-{src_name} requires session persistence")));
		}
		if cli.continue_session || cli.resume.is_some() || cli.fork.is_some() {
			return Err(CliError::usage(format!(
				"--from-{src_name} cannot be combined with --continue, --resume, or --fork"
			)));
		}
		if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
			return Err(CliError::usage(format!(
				"Non-interactive environment cannot display session picker. --from-{src_name} requires an interactive session picker."
			)));
		}
	}
	if cli.fork.is_some() && cli.no_session {
		return Err(CliError::usage("--fork requires session persistence"));
	}

	let prompt_inputs = (config.system_prompt.clone(), config.append_system_prompt.clone());
	// No config personality preset exists in this build; `PERSONALITY.md` is
	// still loaded as a context file by the resolver.
	let system_import_root = config.system_prompt_from_project.then_some(cwd.as_path());
	let append_import_root = config
		.append_system_prompt_from_project
		.then_some(cwd.as_path());
	let mut loaded_prompts = prompts::resolve_with_personality_bounded_split(
		prompt_inputs.0.as_deref(),
		prompt_inputs.1.as_deref(),
		&cwd,
		None,
		system_import_root,
		append_import_root,
	)?;
	// TS `system-prompt.ts` discovers project context files for every additional
	// workspace root beyond `cwd`; root order follows `--add-dir`, duplicates by
	// path collapse onto the first copy.
	for root in &config.add_dirs {
		for file in prompts::resolve(None, None, root)?.files {
			if !loaded_prompts
				.files
				.iter()
				.any(|existing| existing.path == file.path)
			{
				loaded_prompts.files.push(file);
			}
		}
	}
	// TS `--no-rules` passes `options.rules = []`, disabling rules discovery;
	// this build's rule surface is the `RULES.md` context file.
	if config.no_rules {
		loaded_prompts
			.files
			.retain(|file| file.path.file_name().and_then(|name| name.to_str()) != Some("RULES.md"));
	}
	let skill_options = LoadOptions::from_config(&config, &cwd, cli.no_skills, &cli.skills);
	let skill_snapshot = SkillSnapshot::new();
	let loaded_skills = skills::load_with(&skill_options)?;
	for warning in &loaded_skills.warnings {
		eprintln!("warning: {}", warning.message);
	}
	skill_snapshot.set(loaded_skills.entries);
	// One router per top-level session: the `skill://` handler resolves against
	// this session's snapshot only, never a process-global skill registry.
	// D20: workspace-controlled `ssh.json` is a transport-redirect surface.
	// The handler re-evaluates the trust verdict on every request cwd, so
	// revocation and delegated child cwds take effect immediately.
	let internal_urls =
		Arc::new(pi_agent::tools::internal_urls::InternalUrlRouter::with_ssh_trust_policy(Arc::new(
			aragent::trust::workspace_is_trusted,
		)));
	let _ = internal_urls
		.register(Arc::new(SkillUrlHandler::new(skill_snapshot.clone())))
		.map_err(Error::new)?;
	let memory_agent_dir = skill_options
		.agent_dir
		.clone()
		.unwrap_or_else(dirs::agent_dir);
	let catalog = Arc::new(Catalog::load(&cwd)?);
	let mut approvals = Approvals::new(
		config
			.approval_mode
			.unwrap_or_else(ApprovalMode::host_default),
		config
			.allow
			.iter()
			.chain(config.tools_allow.iter())
			.cloned(),
	)
	.with_tool_policies(config.tools_deny.iter().cloned(), config.tools_prompt.iter().cloned())
	.with_bash_policy(config.bash_policy())
	.with_router_state_dir(config.router_state_dir.clone())
	.with_path_cwd(Some(cwd.clone()));
	let default_model = config.default_model.clone();
	// TS findInitialModel: an explicit `--model` wins, then the first model in
	// the `--models` scope for a fresh session. A resumed session keeps its own
	// model, so the scope does not override it here. An explicitly supplied
	// scope that matches nothing is a hard error instead of a fallback to the
	// configured default (a CLI `--models` scope never silently widens).
	let restoring_session = cli.continue_session
		|| cli.resume.is_some()
		|| cli.fork.is_some()
		|| foreign_source.is_some();
	let (requested_model, scoped_thinking) = match &cli.model {
		Some(model) => (Some(model.clone()), None),
		None if !restoring_session => match &config.model_scope {
			// An all-empty `--models ""` has no patterns to resolve, so it
			// imposes no scope (TS `resolveModelScope` skips empty entries).
			Some(patterns) if !patterns.is_empty() => match first_scoped_model(patterns, &catalog) {
				Some((model, thinking)) => (Some(model), thinking),
				None => {
					return Err(CliError::usage(format!(
						"no models match --models {}",
						patterns.join(",")
					)));
				},
			},
			_ => (None, None),
		},
		None => (None, None),
	};
	let requested_provider = cli.provider.clone();
	// The CLI no longer carries a raw `--api-key`; credentials come from
	// config, the auth store, or the environment.
	let requested_api_key: Option<String> = None;
	let thinking = cli
		.thinking
		.as_deref()
		.and_then(|raw| {
			let parsed = runtime::parse_cli_thinking(raw);
			if parsed.is_none() {
				eprintln!("{}", runtime::cli_thinking_warning(raw));
			}
			parsed
		})
		.or_else(|| {
			scoped_thinking
				.as_deref()
				.and_then(runtime::parse_cli_thinking)
		});
	let session_dir = cli
		.session_dir
		.as_ref()
		.map(|dir| dirs::absolute(&cwd, dir));
	approvals = approvals
		.with_agent_db(Some(dirs::agent_dir().join("agent.db")))
		.with_sessions_root(Some(
			session_dir
				.clone()
				.unwrap_or_else(SessionOptions::default_sessions_root),
		))
		.with_home(std::env::var_os("HOME").map(PathBuf::from));

	// TS `main.ts:1234-1264`: prewalk conflicts fail startup; an optional target
	// that cannot be resolved or has no configured auth only warns and leaves
	// prewalk unarmed. Config enablement never applies to a restored session.
	// The policy travels into every session owner (CLI, RPC, ACP).
	let prewalk_policy = prewalk::resolve_policy(
		&cli,
		&config,
		&catalog,
		restoring_session,
		requested_api_key.as_deref(),
	)
	.map_err(CliError::fail)?;
	for warning in &prewalk_policy.warnings {
		eprintln!("{warning}");
	}
	// Plan-yolo is explicit and fails hard: an unresolved target, missing
	// credential, or unapprovable tool mode must not silently run without it.
	let plan_yolo_arm =
		plan_yolo::resolve_arm(&cli, &config, &catalog, requested_api_key.as_deref())
			.map_err(CliError::fail)?;
	reject_dual_startup_arms(prewalk_policy.arm.is_some(), plan_yolo_arm.is_some())?;

	// Pre-resolve session target
	let mut chosen_file: Option<PathBuf> = None;

	if let Some(src) = foreign_source {
		let store = foreign_session::create_foreign_session_store(src, None);
		let sessions = store
			.list()
			.map_err(|e| CliError::fail(format!("Failed to list {} sessions: {e}", src.name())))?;
		if sessions.is_empty() {
			eprintln!("No {} sessions found", src.name());
			return Ok(());
		}
		if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
			eprintln!("No {} session selected", src.name());
			return Ok(());
		}
		eprintln!("Import {} Session", src.name());
		for (i, info) in sessions.iter().enumerate() {
			let label = info
				.title
				.as_deref()
				.or(info.first_message.as_deref())
				.unwrap_or(&info.id);
			eprintln!("{}. {} ({})", i + 1, label, info.created_iso());
		}
		eprint!("Select session (1-{}): ", sessions.len());
		io::stderr().flush()?;
		let mut line = String::new();
		io::stdin().read_line(&mut line)?;
		let idx: usize = line
			.trim()
			.parse()
			.map_err(|_| CliError::fail(format!("No {} session selected", src.name())))?;
		if idx < 1 || idx > sessions.len() {
			eprintln!("No {} session selected", src.name());
			return Ok(());
		}
		let selected_info = &sessions[idx - 1];
		let loaded = store
			.load(selected_info)
			.map_err(|e| CliError::fail(format!("Failed to import {} session: {e}", src.name())))?;

		let target_cwd = if loaded.cwd.as_os_str().is_empty() || !loaded.cwd.exists() {
			cwd.clone()
		} else {
			loaded.cwd.clone()
		};
		let mut imported_store = SessionStore::open(&SessionOptions {
			enabled: true,
			cwd: target_cwd,
			model: requested_model.clone().or_else(|| default_model.clone()),
			provider: requested_provider.clone(),
			dir: session_dir.clone(),
			id: None,
			continue_latest: false,
			parent_session: None,
			no_title: false,
		});
		let prov = loaded.provenance_entry(selected_info);
		let prov_entry: session::SessionEntry = serde_json::from_value(prov)
			.map_err(|e| CliError::fail(format!("cannot parse provenance entry: {e}")))?;
		imported_store
			.append_entry(prov_entry)
			.map_err(|e| CliError::fail(format!("cannot append provenance entry: {e}")))?;
		for entry_val in &loaded.entries {
			let entry: session::SessionEntry = serde_json::from_value(entry_val.clone())
				.map_err(|e| CliError::fail(format!("cannot parse imported entry: {e}")))?;
			imported_store
				.append_entry(entry)
				.map_err(|e| CliError::fail(format!("cannot append imported entry: {e}")))?;
		}
		chosen_file = imported_store.file().map(Path::to_path_buf);
	} else if let Some(fork_arg) = &cli.fork {
		let source_path = if fork_arg.contains('/')
			|| fork_arg.contains('\\')
			|| fork_arg.ends_with(".jsonl")
		{
			dirs::absolute(&cwd, Path::new(fork_arg))
		} else {
			match session::resolve_resumable_session(fork_arg, &cwd, session_dir.as_deref(), true) {
				Ok(Some(path)) => path,
				_ => {
					return Err(CliError::usage(format!(
						"Session \"{fork_arg}\" not found.\nRun `arag --resume` without an argument to pick from recent sessions, or `arag` to start a new one."
					)));
				},
			}
		};
		let new_file = session::fork_session(&source_path, Some(&cwd), session_dir.as_deref())
			.map_err(CliError::usage)?;
		// The fork's new file has no runner scope yet; reset the real source
		// scope, and let the new scope seed from its first transcript.
		native_runner.advisor_reset_boundary(None, Some(&source_path), &[]);
		chosen_file = Some(new_file);
	} else if let Some(resume_arg) = &cli.resume {
		if resume_arg.trim().is_empty() {
			if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
				return Err(CliError::usage(
					"Non-interactive environment cannot display session picker. Specify a session ID or file path with --resume <id>.",
				));
			}
			let target_dir = session_dir
				.clone()
				.unwrap_or_else(|| session::compute_default_session_dir(&cwd, None));
			let mut sessions = list_sessions_for_picker(&target_dir);
			if sessions.is_empty() {
				let global_root = SessionOptions::default_sessions_root();
				if global_root != target_dir && global_root.is_dir() {
					sessions = list_sessions_for_picker(&global_root);
				}
			}
			if sessions.is_empty() {
				eprintln!("No sessions found");
				return Ok(());
			}
			for (i, (path, title, id, _)) in sessions.iter().enumerate() {
				let name = title.as_deref().unwrap_or(id);
				eprintln!("{}. {} ({})", i + 1, name, path.display());
			}
			eprint!("Select session (1-{}): ", sessions.len());
			io::stderr().flush()?;
			let mut line = String::new();
			io::stdin().read_line(&mut line)?;
			let idx: usize = line
				.trim()
				.parse()
				.map_err(|_| CliError::fail("No session selected"))?;
			if idx < 1 || idx > sessions.len() {
				eprintln!("No session selected");
				return Ok(());
			}
			chosen_file = Some(sessions[idx - 1].0.clone());
		} else if resume_arg.contains('/')
			|| resume_arg.contains('\\')
			|| resume_arg.ends_with(".jsonl")
		{
			let path = dirs::absolute(&cwd, Path::new(resume_arg));
			if !path.exists() {
				return Err(CliError::usage(format!(
					"Session \"{resume_arg}\" not found.\nRun `arag --resume` without an argument to pick from recent sessions, or `arag` to start a new one."
				)));
			}
			chosen_file = Some(path);
		} else {
			match session::resolve_resumable_session(resume_arg, &cwd, session_dir.as_deref(), true) {
				Ok(Some(path)) => {
					chosen_file = Some(path);
				},
				_ => {
					return Err(CliError::usage(format!(
						"Session \"{resume_arg}\" not found.\nRun `arag --resume` without an argument to pick from recent sessions, or `arag` to start a new one."
					)));
				},
			}
		}
	}

	// The `memory://` handler must exist before the `Session` literal owns its
	// session slot; the store id is written into the slot after the store opens.
	let memory_backend = config.memory_backend();
	let memory_embedding = config.embedding_provider();
	let memory_handler = MemoryUrlHandler::new(memory_agent_dir, memory_backend)
		.with_embedding_provider(memory_embedding);
	let memory_session_slot = memory_handler.session_slot();
	let (advisor_cards_tx, advisor_cards_rx) = std::sync::mpsc::channel();
	let mut session = Session {
		runner,
		config,
		cwd: cwd.clone(),
		prompts: loaded_prompts,
		skill_snapshot,
		skill_options,
		internal_urls,
		memory_session_slot,
		catalog,
		approvals,
		model: None,
		provider: None,
		api_key: None,
		root_base_url: None,
		thinking,
		provider_session_id: None,
		prompt_cache_key: None,
		prompt_cache_key_source: None,
		max_time: cli.max_time,
		deadline: Deadline::new(cli.max_time),
		session_started: std::time::Instant::now(),
		steering_mode: pi_agent::SteeringMode::All,
		max_turns: runtime::DEFAULT_MAX_TURNS,
		tools_enabled: !cli.no_tools,
		prompt_inputs,
		store: SessionStore::default(),
		// Resolved once below, after the session store is opened.
		service_tier_by_family: std::collections::BTreeMap::new(),
		service_tier_explicit: cli.service_tier.is_some(),
		service_tier_recorded: false,
		history: Vec::new(),
		checkpoint_host: CheckpointHost::new(),
		interrupted_fragment: None,
		retry_prompt: None,
		retry_parts: Vec::new(),
		last_turn_interrupted: false,
		last_turn_durable_unknown: false,
		interruption_warning: None,
		turn_tool_calls: 0,
		turn_started_in_goal: false,
		in_memory_messages: None,
		session_dir: session_dir.clone(),
		goal: Arc::new(GoalRuntime::new()),
		prewalk: prewalk::PrewalkState::new(prewalk_policy.arm.clone()),
		plan_yolo: None,
		plan_yolo_tools: None,
		advisor_cards_tx: Arc::new(std::sync::Mutex::new(advisor_cards_tx)),
		advisor_cards_rx,
		turn_cancel: Arc::new(std::sync::Mutex::new(TurnCancelState::default())),
		subagent_observer: None,
	};
	if let Some(model) = requested_model.or(default_model) {
		session.select_model(model);
	}
	if let Some(provider) = requested_provider {
		session.api_key = session.config.resolve_api_key(&provider);
		session.provider = Some(provider);
	}
	session.refresh_root_endpoint();

	let mut explicitly_existing = chosen_file.is_some();
	// TS `main.ts` truthiness: any non-empty `PI_NO_TITLE` disables titles,
	// including `0`. Resolved here (CLI boundary) so the library never reads
	// process-wide env and tests stay race-free.
	let no_title =
		cli.no_title || std::env::var_os("PI_NO_TITLE").is_some_and(|value| !value.is_empty());
	let mut open_opts = if let Some(target) = &chosen_file {
		let dir = target.parent().map(PathBuf::from);
		let id = target
			.file_stem()
			.and_then(|s| s.to_str())
			.map(str::to_string);
		SessionOptions {
			enabled: !cli.no_session,
			cwd: cwd.clone(),
			model: session.model.clone(),
			provider: session.provider.clone(),
			dir,
			id,
			continue_latest: false,
			parent_session: None,
			no_title,
		}
	} else {
		if let Some(req_id) = &cli.session_id {
			let check_dir = session_dir
				.clone()
				.unwrap_or_else(|| session::compute_default_session_dir(&cwd, None));
			let direct_file = check_dir.join(format!("{req_id}.jsonl"));
			if direct_file.is_file() {
				explicitly_existing = true;
			}
		}
		SessionOptions {
			enabled: !cli.no_session,
			cwd: cwd.clone(),
			model: session.model.clone(),
			provider: session.provider.clone(),
			dir: session_dir,
			id: cli.session_id.clone(),
			continue_latest: cli.continue_session,
			parent_session: None,
			no_title,
		}
	};

	// `arag acp`: JSON-RPC 2.0 ACP over stdio. One `AcpRuntime` owns the
	// transport writer; sessions are opened by the client through
	// `session/new|load|resume|fork`, never from a positional prompt.
	if let Some(Command::Acp { .. }) = &cli.command {
		let auth = acp::AcpAuth::open(dirs::agent_dir().join("agent.db"))
			.map_err(|err| CliError::fail(format!("cannot open agent.db for ACP: {err}")))?;
		let runner: Arc<dyn AgentRunner> = native_runner.clone();
		// ACP opens sessions later, so resolve the fresh-session settings arm
		// independently of this process's restored-session state.
		let fresh_prewalk = prewalk::resolve_policy(
			&cli,
			&session.config,
			&session.catalog,
			false,
			session.api_key.as_deref(),
		)
		.map_err(CliError::fail)?;
		reject_dual_startup_arms(fresh_prewalk.arm.is_some(), plan_yolo_arm.is_some())?;
		let mut recipe = acp::AcpRecipe::new(
			runner,
			session.config.clone(),
			session.prompts.clone(),
			Arc::clone(&session.catalog),
			auth.resolver(),
		);
		// Default `AlwaysAsk` lets `AcpPermissionBroker` gate `bash/edit/delete/move`
		// via `session/request_permission` unless `--approval-mode yolo` is set.
		recipe.approval_mode = session
			.config
			.approval_mode
			.unwrap_or_else(ApprovalMode::host_default);
		recipe.allow = session.config.allow.clone();
		recipe.model = session.model.clone();
		recipe.provider = session.provider.clone();
		recipe.api_key = session.api_key.clone();
		recipe.thinking = session.thinking;
		recipe.model_explicit = cli.model.is_some();
		recipe.prewalk = prewalk_policy.arm.clone();
		recipe.prewalk_fresh = fresh_prewalk.arm;
		recipe.prewalk_explicit = cli.prewalk || cli.prewalk_into.is_some();
		recipe.plan_yolo = plan_yolo_arm.clone();
		recipe.validate_startup_arms().map_err(CliError::fail)?;
		recipe.max_time = session.max_time;
		recipe.max_turns = session.max_turns;
		recipe.tools_enabled = session.tools_enabled;
		recipe.sessions_root = session
			.session_dir
			.clone()
			.unwrap_or_else(SessionOptions::default_sessions_root);
		recipe.plan_enabled = session.config.plan.enabled();
		return acp::run(recipe, io::stdin().lock(), io::stdout(), Duration::from_secs(2))
			.map(|_| ())
			.map_err(|err| CliError::fail(err.to_string()));
	}

	// `--mode rpc`: the process speaks NDJSON command/event frames on stdout.
	// `RpcMode` owns that single writer and its `ready` frame, so this path
	// never builds a `Reporter`, never reads the terminal (approval and `ask`
	// go over `extension_ui_*` frames) and never drains piped stdin as prompt
	// text: a positional prompt is not required and is not consumed here.
	if cli.mode == OutputMode::Rpc {
		let steer_runner = Arc::clone(&native_runner);
		let steer: Option<SteerFn> = Some(Arc::new(move |message: &SteeringMessage| {
			// Exact user parts travel with the steering message; an image is
			// never dropped or flattened to text.
			let mut parts = Vec::with_capacity(message.images.len() + 1);
			if !message.text.is_empty() {
				parts.push(pi_agent::ContentPart::text(message.text.clone()));
			}
			for image in &message.images {
				match pi_agent::ContentPart::image(image.data.clone(), image.mime_type.clone()) {
					Ok(part) => parts.push(part),
					Err(error) => {
						eprintln!("warning: cannot steer with image: {error}");
						return false;
					},
				}
			}
			steer_runner.steer(parts)
		}));
		// Preflight the log the RPC session will own: a resume whose log cannot
		// be persisted must fail here (nothing has been written to stdout yet)
		// instead of running in memory, and an inherited cache key has to come
		// from the header this process resumes. `RpcSession::open` opens the
		// store again from the same options; ponytail: double read at startup,
		// pass the store once `RpcLaunch` accepts a pre-opened one.
		let mut rpc_store = SessionStore::open(&open_opts);
		for warning in rpc_store.take_warnings() {
			eprintln!("warning: {warning}");
		}
		if let Some(occupied) = rpc_store.occupied() {
			return Err(CliError::usage(format!("cannot open the session store: {occupied}")));
		}
		if rpc_store.legacy_read_only() {
			return Err(CliError::usage(
				"legacy JSONL sessions are read-only; import the session into the SQLite store first",
			));
		}
		// Reuse the session the preflight opened instead of creating a second
		// empty row: the id is the durable identity both stores share.
		if open_opts.id.is_none() && rpc_store.enabled() {
			open_opts.id = Some(rpc_store.id().to_string());
			open_opts.continue_latest = false;
		}
		if !cli.no_session && !rpc_store.enabled() {
			return Err(CliError::usage(
				"cannot open the session store: persistence was requested but the SQLite \
				 authority is unavailable (use --no-session for an explicit ephemeral run)",
			));
		}
		let rpc_cache_key = cli
			.prompt_cache_key
			.clone()
			.filter(|key| !key.is_empty())
			.or_else(|| {
				let shape_changed = cli.model.is_some()
					|| session.thinking.is_some()
					|| session.config.system_prompt.is_some()
					|| session.config.append_system_prompt.is_some()
					|| cli.tools.is_some()
					|| cli.no_tools;
				if shape_changed {
					return None;
				}
				rpc_store
					.header()
					.and_then(|header| header.provider_prompt_cache_key.clone())
			});
		// Typed local so the `Arc<PiAgentRunner>` unsizes once here; method
		// receiver keeps `T = PiAgentRunner` concrete before the coercion.
		let rpc_runner: Arc<dyn AgentRunner> = native_runner.clone();
		let launch = RpcLaunch {
			runner: rpc_runner,
			config: session.config.clone(),
			cwd: session.cwd.clone(),
			prompts: session.prompts.clone(),
			skill_snapshot: session.skill_snapshot.clone(),
			skill_options: session.skill_options.clone(),
			catalog: Arc::clone(&session.catalog),
			// One store for the whole process; the auth bridge opens it before the
			// session exists and fails startup when it cannot.
			agent_db: dirs::agent_dir().join("agent.db"),
			approval_mode: session
				.config
				.approval_mode
				.unwrap_or_else(ApprovalMode::host_default),
			allow: session.config.allow.clone(),
			model: session.model.clone(),
			provider: session.provider.clone(),
			api_key: session.api_key.clone(),
			thinking: session.thinking,
			restore_model: cli.model.is_none() && (restoring_session || explicitly_existing),
			prewalk: prewalk_policy.arm.clone(),
			plan_yolo: plan_yolo_arm.clone(),
			max_time: session.max_time,
			max_turns: session.max_turns,
			tools_enabled: session.tools_enabled,
			// Same rule as the `--print` path below; resolved above.
			prompt_cache_key_inherited: cli
				.prompt_cache_key
				.as_deref()
				.filter(|key| !key.is_empty())
				.is_none()
				&& rpc_cache_key.is_some(),
			prompt_cache_key: rpc_cache_key,
			service_tier_explicit: cli.service_tier.is_some(),
			provider_session_id: cli.provider_session_id.clone().filter(|id| !id.is_empty()),
			store_options: open_opts,
			// Transfer the preflight writer so RpcSession does not reacquire.
			preopened_store: Some(rpc_store),
			steer,
		};
		return RpcMode::run(launch, io::stdin().lock(), io::stdout()).map_err(CliError::from);
	}

	let mut store = SessionStore::open(&open_opts);
	for warning in store.take_warnings() {
		eprintln!("warning: {warning}");
	}
	if let Some(occupied) = store.occupied() {
		return Err(CliError::usage(format!("cannot open the session store: {occupied}")));
	}
	if store.legacy_read_only() {
		return Err(CliError::usage(
			"legacy JSONL sessions are read-only; import the session into the SQLite store first",
		));
	}
	if !cli.no_session && !store.enabled() {
		return Err(CliError::usage(
			"cannot open the session store: persistence was requested but the SQLite authority \
			 is unavailable (use --no-session for an explicit ephemeral run)",
		));
	}
	// Hooks carry the real persisted/resumed id, not the provisional process id.
	let hooks = session
		.config
		.hook_engine(store.id().to_string(), &session.cwd);
	session.approvals.set_hooks(hooks);
	// TS `main.ts:buildSessionOptions`: an explicit `--prompt-cache-key` always
	// wins; otherwise a resumed/forked header key is inherited only when the
	// provider route and prompt/tool shape are unchanged.
	let explicit_cache_key = cli.prompt_cache_key.clone().filter(|key| !key.is_empty());
	let cache_shape_changed = cli.model.is_some()
		|| session.thinking.is_some()
		|| session.config.system_prompt.is_some()
		|| session.config.append_system_prompt.is_some()
		|| cli.tools.is_some()
		|| cli.no_tools;
	if let Some(key) = explicit_cache_key {
		session.prompt_cache_key = Some(key);
		session.prompt_cache_key_source = Some(PromptCacheKeySource::Explicit);
	} else if !cache_shape_changed {
		if let Some(key) = store
			.header()
			.and_then(|header| header.provider_prompt_cache_key.clone())
		{
			session.prompt_cache_key = Some(key);
			session.prompt_cache_key_source = Some(PromptCacheKeySource::Inherited);
		}
	}
	session.provider_session_id = cli.provider_session_id.clone().filter(|id| !id.is_empty());
	session.history = if store.has_branch_context() {
		store.branch_history().map_err(CliError::fail)?
	} else {
		store.history().to_vec()
	};
	session.checkpoint_host.rehydrate(&store);
	// Surface an interrupted stream draft: never journaled, never tool calls,
	// and never sent as model context. The draft stays in the store (peek, not
	// take) so a crash before the next completed turn keeps it; that turn's
	// persist clears it atomically.
	session.interrupted_fragment = store
		.recovered_partial_text()
		.map_err(|err| CliError::fail(err.to_string()))?;
	if let Some(fragment) = session.interrupted_fragment.as_deref() {
		let preview: String = fragment.chars().take(240).collect();
		let ellipsis = if fragment.chars().count() > 240 {
			"…"
		} else {
			""
		};
		eprintln!(
			"note: recovered an interrupted assistant fragment (not journaled; display only, not sent to the model): {preview}{ellipsis}"
		);
	}
	session.store = store;
	// A reopened session with unresolved executions must warn the next model
	// turn before it does anything. The store open already surfaced the named
	// warning; this seeds the trusted one-shot context copy.
	let startup_intents = session.store.unresolved_intents();
	match &startup_intents {
		Ok(intents) if !intents.is_empty() => {
			session.interruption_warning = Some(session::interruption_warning(intents, false, false));
		},
		Ok(_) => {},
		Err(error) => {
			eprintln!("warning: cannot read unresolved tool executions: {error}");
			// Fail closed for the next model turn too: the TUI already shows
			// `interruption_warning` at startup, and `/retry` refuses while the
			// store read keeps failing.
			session.interruption_warning = Some(format!(
				"WARNING: Startup could not verify unresolved tool executions from the session \
				 store ({error}). Previous tool effects may already have happened; nothing was \
				 replayed automatically. Verify repository and external state before repeating \
				 side effects."
			));
		},
	}
	// A reopened crash has no in-memory flag. Recognize an interrupted last turn
	// (aborted stop, missing interrupted tool result, or an empty pre-assistant
	// turn with durable evidence) so `/retry` works after restart. A later
	// cleanly-completed turn with older intents stays non-retryable.
	let unresolved = startup_intents
		.as_ref()
		.is_ok_and(|intents| !intents.is_empty());
	let recovered_fragment = session
		.store
		.recovered_partial_text()
		.ok()
		.flatten()
		.is_some();
	let reopened_interrupted = session
		.history
		.last()
		.is_some_and(|turn| session::turn_was_interrupted(turn, unresolved, recovered_fragment));
	if reopened_interrupted {
		session.last_turn_interrupted = true;
	}
	// `memory://` is mounted after the store opens so the handler can bind this
	// conversation's id; session-scoped rows stay invisible to other sessions.
	let memory_session_id = session
		.store
		.enabled()
		.then(|| session.store.id().to_owned());
	if let Ok(mut slot) = session.memory_session_slot.write() {
		*slot = memory_session_id;
	}
	let _ = session
		.internal_urls
		.register(Arc::new(memory_handler))
		.map_err(Error::new)?;
	// One authoritative live selection, resolved once at launch with the TS
	// precedence (explicit flag, then the recorded entry including a reset,
	let base_service_tiers = if session.store.has_service_tier_entry() {
		session.store.service_tier_by_family()
	} else {
		session.config.configured_service_tiers()
	};
	// `--service-tier` is the TS OpenAI-only override (`cli/args.ts:48` ->
	// `sdk.ts:3408`): it layers onto the recorded/configured map and never
	// touches the anthropic or google families.
	let live_service_tiers = aragent::service_tier::overlay_openai(
		if session.service_tier_explicit {
			session.config.service_tier.as_deref()
		} else {
			None
		},
		&base_service_tiers,
	);
	session.service_tier_by_family = live_service_tiers.clone();
	session.service_tier_recorded = true;
	if session.service_tier_explicit {
		// TS `setServiceTierFamily`: an explicit launch flag is recorded, so a
		// later resume restores the re-armed selection.
		if session.store.enabled()
			&& let Err(err) = session
				.store
				.append_service_tier_change(&live_service_tiers)
		{
			eprintln!("warning: cannot record service tier change: {err}");
		}
	}
	// TS `sdk.ts:1505-1545`: an explicit `--model` wins; otherwise a restored
	// session's recorded model/role decides the route, with the configured
	// default as fallback.
	if cli.model.is_none() && (restoring_session || explicitly_existing) {
		if let Some(restored) = session.restore_persisted_model(cli.thinking.is_none()) {
			eprintln!("Restored session model: {restored}");
		}
	}
	// Restore the persisted goal mode from the active branch before any turn:
	// a malformed/disabled record is cleared, an active replay is paused.
	session.reconcile_goal_mode();
	if let Some(arm) = plan_yolo_arm {
		let gate = Arc::new(std::sync::Mutex::new(acp::plan::PlanGate::new(true)));
		session.plan_yolo = Some(Arc::new(plan_yolo::PlanYoloShared::new(gate, arm)));
	}

	let mode = cli.mode;
	let reporter_id = if session.store.enabled() {
		session.store.id().to_string()
	} else {
		session_id()
	};
	let mut reporter = Reporter::new(mode, io::stdout(), io::stderr());
	reporter.session_header(&reporter_id, &session.cwd)?;

	if matches!(cli.command.as_ref(), Some(Command::Repl)) {
		let result = run_repl(&mut session, mode, &mut reporter, Vec::new()).map_err(CliError::from);
		// Post-shutdown child accounting reaches the log before it closes.
		session.finish(&native_runner);
		return result;
	}

	// `read_piped_stdin()` returns `None` for *empty* piped input too; the
	// interactive decision must use the terminal property, not content, so
	// `printf '' | arag "query"` stays a one-shot run.
	let stdin_is_piped = !io::stdin().is_terminal();
	let piped_stdin = read_piped_stdin()?;

	// `args.rs::is_interactive`: a bare prompt stays interactive (`arag "query"`
	// opens the TUI/REPL with that turn queued), while `-p`, piped stdin, and
	// non-text modes stay one-shot. `arag repl` was already handled above.
	let interactive = cli.is_interactive(stdin_is_piped);
	if interactive {
		// Interactive front-ends release queued steering one message at a time.
		session.steering_mode = pi_agent::SteeringMode::OneAtATime;
		let mut remaining_prompts = cli.prompt.clone();
		let initial_prompt = if !remaining_prompts.is_empty() {
			remaining_prompts.remove(0)
		} else {
			String::new()
		};
		let mut context_prefix = String::new();
		if let Some(stdin) = piped_stdin.as_deref() {
			context_prefix.push_str(stdin);
			context_prefix.push('\n');
		}
		if !processed_cli_files.text.is_empty() {
			context_prefix.push_str(&processed_cli_files.text);
		}
		let combined = if context_prefix.is_empty() {
			initial_prompt
		} else {
			format!("{context_prefix}{initial_prompt}")
		};
		let mut initial_prompts = Vec::new();
		// Image-only launches still queue a first turn; never fall through to
		// an empty idle prompt when `--file image.png` was the only input.
		if !combined.trim().is_empty() || !processed_cli_files.images.is_empty() {
			initial_prompts.push((combined, processed_cli_files.images.clone()));
		}
		initial_prompts.extend(
			remaining_prompts
				.into_iter()
				.map(|prompt| (prompt, Vec::new())),
		);
		// Default interactive entry: a full-screen TUI when the terminal can
		// host one. `arag repl`, piped stdin, `--print` and non-text modes keep
		// their line/NDJSON behavior unchanged.
		let result = if interactive_tui_available(mode) {
			tui::run(&mut session, &native_runner, initial_prompts).map_err(CliError::from)
		} else {
			run_repl(&mut session, mode, &mut reporter, initial_prompts).map_err(CliError::from)
		};
		// Post-shutdown child accounting reaches the log before it closes.
		session.finish(&native_runner);
		return result;
	}

	// TS `packages/coding-agent/src/main.ts:1551` applies `--print-thoughts`
	// only when `!isInteractive`: the REPL renders no reasoning through it, and
	// it flushes `finish()` per turn, so the gate belongs here, after the REPL
	// branches and not at reporter construction.
	let mut reporter = reporter.with_print_thoughts(cli.print_thoughts);

	let mut remaining_prompts = cli.prompt.clone();
	let initial_prompt = if !remaining_prompts.is_empty() {
		remaining_prompts.remove(0)
	} else {
		String::new()
	};

	let mut context_prefix = String::new();
	if let Some(stdin) = piped_stdin {
		context_prefix.push_str(&stdin);
		context_prefix.push('\n');
	}
	if !processed_cli_files.text.is_empty() {
		context_prefix.push_str(&processed_cli_files.text);
	}

	let has_initial_content = !context_prefix.is_empty()
		|| !initial_prompt.trim().is_empty()
		|| !processed_cli_files.images.is_empty();

	if !has_initial_content && remaining_prompts.is_empty() {
		// TS print mode with zero messages writes nothing and exits 0.
		return reporter.finish().map_err(CliError::from);
	}

	let mut prompts_to_run = Vec::new();
	if has_initial_content {
		prompts_to_run.push((
			if context_prefix.is_empty() {
				None
			} else {
				Some(context_prefix)
			},
			initial_prompt,
			processed_cli_files.images,
		));
	}
	for prompt in remaining_prompts {
		prompts_to_run.push((None, prompt, Vec::new()));
	}

	for (ctx, prompt, parts) in prompts_to_run {
		let prompt = match session.expand_skill_command(&prompt) {
			Ok(prompt) => prompt,
			Err(error) => {
				eprintln!("warning: {error}");
				prompt
			},
		};
		if let Err(error) = session.turn(ctx, prompt, parts, mode, &mut reporter) {
			// A failed turn still settles the roster, but bounded short: never
			// wait ten minutes on a session that already failed.
			let _ = session.advisor_headless_drain(&mut reporter, Duration::from_secs(30));
			reporter.finish().ok();
			session.finish(&native_runner);
			return Err(CliError::from(error));
		}
		// Opt-in headless continuation (`goal.continuationModes`); the default
		// `["interactive"]` leaves this a no-op.
		if let Err(error) = session.drive_goal_continuation(mode, &mut reporter) {
			let _ = session.advisor_headless_drain(&mut reporter, Duration::from_secs(30));
			reporter.finish().ok();
			session.finish(&native_runner);
			return Err(CliError::from(error));
		}
		session.drive_autolearn_capture(mode);
	}
	// Every primary prompt has settled: preserve late advice, wait bounded for
	// the roster, persist/render it, then stop advisor work (TS
	// `prepareForHeadlessAdvisorDrain` -> `waitForAdvisorCatchup(10min)`).
	session.advisor_headless_drain(&mut reporter, Duration::from_secs(600))?;
	// Last chance for a child that settled after the final turn boundary.
	session.finish(&native_runner);
	reporter.finish().map_err(CliError::from)
}

fn list_sessions_for_picker(dir: &Path) -> Vec<(PathBuf, Option<String>, String, String)> {
	let mut result = Vec::new();
	for summary in aragent::durable_session::list_session_summaries(dir).unwrap_or_default() {
		let modified = std::time::UNIX_EPOCH
			+ std::time::Duration::from_millis(summary.modified_ms.max(0) as u64);
		result.push((
			aragent::durable_session::session_path(dir, &summary.id),
			summary.title,
			summary.id,
			output::iso8601(modified),
		));
	}
	let Ok(entries) = std::fs::read_dir(dir) else {
		result.sort_by(|a, b| b.3.cmp(&a.3));
		return result;
	};
	for entry in entries.flatten() {
		let path = entry.path();
		if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
			continue;
		}
		let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
			continue;
		};
		let id = stem
			.rfind('_')
			.map_or(stem, |pos| &stem[pos + 1..])
			.to_string();
		if result.iter().any(|(_, _, existing, _)| existing == &id) {
			continue;
		}
		let mtime = entry
			.metadata()
			.and_then(|m| m.modified())
			.unwrap_or(std::time::SystemTime::UNIX_EPOCH);
		let iso = output::iso8601(mtime);

		let title = std::fs::read_to_string(&path).ok().and_then(|c| {
			c.lines()
				.next()
				.and_then(session::parse_title_slot)
				.map(|s| s.title)
		});
		result.push((path, title, id, iso));
	}
	result.sort_by(|a, b| b.3.cmp(&a.3));
	result
}

/// The full-screen TUI needs a real terminal on stdin *and* stdout, and a text
/// output mode. Everything else (pipes, `--print`, JSON/RPC, `TERM=dumb`,
/// `arag repl`) keeps its existing behavior.
fn interactive_tui_available(mode: OutputMode) -> bool {
	mode == OutputMode::Text
		&& io::stdin().is_terminal()
		&& io::stdout().is_terminal()
		&& std::env::var_os("TERM")
			.is_some_and(|term| !term.is_empty() && term.to_string_lossy() != "dumb")
}

/// Run one user-visible turn: the turn, its opt-in goal continuation, the
/// auto-learn capture, and a per-turn reporter flush. Shared by typed prompts
/// and `/retry` so a retried turn cannot skip a post-turn stage.
fn run_repl_turn<W: Write, E: Write>(
	session: &mut Session<'_>,
	mode: OutputMode,
	reporter: &mut Reporter<W, E>,
	prompt: String,
	parts: Vec<ContentPart>,
) -> Result<()> {
	if let Err(error) = session.turn(None, prompt, parts, mode, reporter) {
		reporter.finish().ok();
		return Err(error);
	}
	// Opt-in headless continuation (`goal.continuationModes`).
	if let Err(error) = session.drive_goal_continuation(mode, reporter) {
		reporter.finish().ok();
		return Err(error);
	}
	session.drive_autolearn_capture(mode);
	// Text mode buffers the final assistant message until `finish`: flush it
	// per turn so REPL output is visible immediately instead of only at exit.
	reporter.finish()?;
	Ok(())
}

/// Explicit `[y/N]` gate for a retry over unknown tool outcomes. Only `y`/`yes`
/// (any case) confirms; EOF, Enter, or anything else cancels.
fn repl_confirm_retry() -> Result<bool> {
	eprint!("retry the interrupted turn anyway? [y/N] ");
	io::stderr().flush()?;
	let mut answer = String::new();
	if io::stdin().read_line(&mut answer)? == 0 {
		return Ok(false);
	}
	Ok(matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

fn run_repl<W: Write, E: Write>(
	session: &mut Session<'_>,
	mode: OutputMode,
	reporter: &mut Reporter<W, E>,
	initial_prompts: Vec<(String, Vec<ContentPart>)>,
) -> Result<()> {
	// The turn needs stdin for approvals and `ask`; the REPL locks only while
	// reading its own prompt line.
	if io::stdin().is_terminal() && io::stderr().is_terminal() {
		session
			.approvals
			.set_ask(Some(aragent::ask::terminal_channel(session.config.ask.timeout())));
	} else {
		session.approvals.set_ask(None);
	}
	// A positional prompt on an interactive launch is queued as the first turn
	// (same expansion and error surface as a typed line).
	for (text, parts) in initial_prompts {
		let text = match session.expand_skill_command(&text) {
			Ok(text) => text,
			Err(error) => {
				eprintln!("warning: {error}");
				text
			},
		};
		if let Err(error) = run_repl_turn(session, mode, reporter, text, parts) {
			eprintln!("{error}");
			if let Some(warning) = session.interruption_warning.as_deref() {
				eprintln!("warning: {warning}");
			}
		}
	}
	let mut line = String::new();
	loop {
		eprint!("> ");
		io::stderr().flush()?;
		line.clear();
		{
			let stdin = io::stdin();
			let mut input = stdin.lock();
			if input.read_line(&mut line)? == 0 {
				break;
			}
		}
		let Some(command) = repl::parse(&line) else {
			continue;
		};
		match command {
			repl::ReplCommand::Exit => break,
			repl::ReplCommand::Model(Some(id)) => {
				session.select_model(id.clone());
				session.persist_default_model();
				eprintln!("model: {id}");
			},
			repl::ReplCommand::Model(None) => {
				eprintln!("model: {}", session.model.as_deref().unwrap_or("(default)"));
				match session.discover_models() {
					Ok(models) if models.is_empty() => {
						eprintln!("endpoint returned no models");
					},
					Ok(models) => {
						eprintln!("endpoint models ({}):", models.len());
						for id in models {
							eprintln!("  {id}");
						}
					},
					Err(error) => eprintln!("model discovery failed: {error}"),
				}
			},
			repl::ReplCommand::Cwd(Some(path)) => {
				session.change_cwd(PathBuf::from(path))?;
				eprintln!("cwd: {}", session.cwd.display());
			},
			repl::ReplCommand::Cwd(None) => eprintln!("cwd: {}", session.cwd.display()),
			repl::ReplCommand::Memory(argv) => {
				let agent_dir = session
					.skill_options
					.agent_dir
					.clone()
					.unwrap_or_else(dirs::agent_dir);
				let session_id = session
					.store
					.enabled()
					.then(|| session.store.id().to_owned());
				let embedding = session.config.embedding_provider();
				let mut err = io::stderr();
				if let Err(error) = aragent::memory_cmd::execute_with_session_and_embeddings(
					&argv,
					&agent_dir,
					&session.cwd,
					session_id.as_deref(),
					embedding.as_deref(),
					session.config.memory_backend(),
					&mut err,
				) {
					eprintln!("{error}");
				}
			},
			repl::ReplCommand::Prompt(text) => {
				let text = match session.expand_skill_command(&text) {
					Ok(text) => text,
					Err(error) => {
						eprintln!("warning: {error}");
						text
					},
				};
				if let Err(error) = run_repl_turn(session, mode, reporter, text, Vec::new()) {
					eprintln!("{error}");
					if let Some(warning) = session.interruption_warning.as_deref() {
						eprintln!("warning: {warning}");
					}
				}
			},
			repl::ReplCommand::Clear => match session.clear_context() {
				Ok(id) => eprintln!("context cleared (reset boundary {id}); history stays on disk"),
				Err(error) => eprintln!("warning: {error}"),
			},
			repl::ReplCommand::Compact(focus) => match session.compact_context(focus) {
				Ok(message) => eprintln!("{message}"),
				Err(error) => eprintln!("warning: {error}"),
			},
			repl::ReplCommand::Tree => eprintln!("{}", session.session_tree()),
			repl::ReplCommand::Branch(id) => match session.branch_to_entry(id.as_deref()) {
				Ok(message) => eprintln!("{message}"),
				Err(error) => eprintln!("warning: {error}"),
			},
			repl::ReplCommand::Fork(name) => match session.fork_current(name) {
				Ok(message) => eprintln!("{message}"),
				Err(error) => eprintln!("warning: {error}"),
			},
			repl::ReplCommand::Resume(id) => match session.resume_session(id.as_deref()) {
				Ok(message) => {
					eprintln!("{message}");
					if let Some(fragment) = session.interrupted_fragment.as_deref() {
						let preview: String = fragment.chars().take(240).collect();
						let ellipsis = if fragment.chars().count() > 240 {
							"…"
						} else {
							""
						};
						eprintln!(
							"note: recovered an interrupted assistant fragment (not journaled; display only, not sent to the model): {preview}{ellipsis}"
						);
					}
					if let Some(warning) = session.interruption_warning.as_deref() {
						eprintln!("warning: {warning}");
					}
				},
				Err(error) => eprintln!("warning: {error}"),
			},
			repl::ReplCommand::Retry => {
				let plan = match session.retry_decision(false) {
					RetryDecision::Run(plan) => Some(plan),
					RetryDecision::Confirm(warning) => {
						eprintln!("warning: {warning}");
						if repl_confirm_retry()? {
							match session.retry_decision(true) {
								RetryDecision::Run(plan) => Some(plan),
								RetryDecision::Confirm(_) | RetryDecision::Refused(_) => {
									eprintln!("warning: retry refused after confirmation");
									None
								},
							}
						} else {
							eprintln!("retry cancelled");
							None
						}
					},
					RetryDecision::Refused(message) => {
						eprintln!("warning: {message}");
						None
					},
				};
				if let Some(plan) = plan
					&& let Err(error) = run_repl_turn(session, mode, reporter, plan.prompt, plan.parts)
				{
					eprintln!("{error}");
					if let Some(warning) = session.interruption_warning.as_deref() {
						eprintln!("warning: {warning}");
					}
				}
			},
		}
	}
	reporter.finish()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptCacheKeySource {
	Explicit,
	Inherited,
}

/// TS `#clearInheritedProviderPromptCacheKey`: a model switch clears only the
/// inherited header key, never an explicit `--prompt-cache-key`.
fn invalidate_inherited_cache_key(
	key: &mut Option<String>,
	source: &mut Option<PromptCacheKeySource>,
) {
	if *source == Some(PromptCacheKeySource::Inherited) {
		*key = None;
		*source = None;
	}
}

/// Drain queued goal writes into the session log, in order.
///
/// The goal tool runs inside the agent loop, which must never open a second
/// writer on the same log, so transitions are queued and applied here by the
/// one owner. Headless has no live `goal_updated` subscriber: the typed events
/// are consumed so the queue cannot grow across turns.
///
/// After a successful `background-usage` append the matching keys move from
/// the in-flight set into the turn-scoped durable seed; other in-flight keys
/// stay until they append or the next turn seed.
fn apply_goal_intents(store: &mut SessionStore, goal_runtime: &GoalRuntime) {
	let _ = goal_runtime.take_events();
	let mut retired = Vec::new();
	for intent in goal_runtime.take_pending() {
		let result = match intent {
			GoalPersist::ModeChange { mode, data } => store.append_mode_change(mode, data),
			GoalPersist::Completed(data) => store.append_goal_completed(data),
			GoalPersist::BackgroundUsage { id, result_key, usage } => {
				if store.enabled() {
					let mut data = serde_json::json!({ "id": id, "usage": usage });
					let retire_key = result_key
						.as_deref()
						.filter(|key| !key.is_empty())
						.map(str::to_string)
						.or_else(|| (!id.is_empty()).then_some(id.clone()));
					if let Some(result_key) = result_key {
						data["resultKey"] = serde_json::Value::String(result_key);
					}
					match store.append_custom(goal::BACKGROUND_USAGE_CUSTOM_TYPE, Some(data)) {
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
		goal_runtime.retire_durable_background_keys(retired);
	}
}

/// Persist one advisor card as a `custom_message` (so resume replays it) and
/// render it on the active output surface. Exactly one call per card: the
/// runner's sink never also writes an event-wire card.
fn persist_advisor_card<W: Write, E: Write>(
	store: &mut SessionStore,
	reporter: &mut Reporter<W, E>,
	content: &str,
	details: &serde_json::Value,
) -> Result<()> {
	if store.enabled()
		&& let Err(err) = store.append_custom_message(
			aragent::advisor_runtime::CARD_CUSTOM_TYPE,
			content,
			true,
			details.clone(),
		) {
		eprintln!("warning: {err}");
	}
	reporter.advisor_card(content, details)
}

/// One resolved manual retry: the exact prompt/parts of the interrupted turn.
/// The trusted warning is already installed on the session, so the next
/// request carries it exactly once.
pub(crate) struct RetryPlan {
	pub prompt: String,
	pub parts: Vec<ContentPart>,
}

/// Outcome of resolving `/retry`/`Alt+R`. `Confirm` means unknown outcomes
/// exist and the front-end must ask (TUI dialog, REPL `[y/N]`) before running.
pub(crate) enum RetryDecision {
	Run(RetryPlan),
	Confirm(String),
	Refused(String),
}

/// True when a surfaced error carries `AgentError::DurableUnknownOutcome`,
/// whether it came from the drive loop or the post-failure stream drain.
fn is_durable_unknown_outcome(error: &Error) -> bool {
	error
		.downcast_source::<pi_agent::AgentError>()
		.is_some_and(pi_agent::AgentError::is_durable_unknown_outcome)
}

struct Session<'a> {
	runner: &'a dyn AgentRunner,
	config: Config,
	cwd: PathBuf,
	prompts: Prompts,
	/// One snapshot per top-level session; tools and `skill://` share it.
	skill_snapshot: SkillSnapshot,
	skill_options: LoadOptions,
	/// Session internal URL router with `skill://` already mounted.
	internal_urls: Arc<pi_agent::tools::internal_urls::InternalUrlRouter>,
	/// Live slot for the `memory://` handler's bound session id, so a session
	/// switch rebinds memory without replacing the protocol handler.
	memory_session_slot: Arc<std::sync::RwLock<Option<String>>>,
	catalog: Arc<Catalog>,
	approvals: Approvals,
	model: Option<String>,
	provider: Option<String>,
	api_key: Option<String>,
	/// Effective endpoint the current root credential belongs to, resolved
	/// exactly like request planning. Mid-session switches reuse the root key
	/// only for the same provider **and** this endpoint.
	root_base_url: Option<String>,
	/// Validated `--thinking` selector; wins over a model `:level` suffix.
	thinking: Option<runtime::CliThinking>,
	/// Provider-side sticky session id from `--provider-session-id`.
	provider_session_id: Option<String>,
	/// Explicit prompt-cache identity: flag value, else resumed/forked header.
	prompt_cache_key: Option<String>,
	/// Where `prompt_cache_key` came from: inherited keys die on a model switch,
	/// explicit `--prompt-cache-key` values survive (TS `providerPromptCacheKeySource`).
	prompt_cache_key_source: Option<PromptCacheKeySource>,
	max_time: Option<Duration>,
	deadline: Option<Deadline>,
	/// Wall-clock start of the whole session: `--max-time` is one budget across
	/// every turn, including idle time between them.
	session_started: std::time::Instant,
	/// How queued steering/follow-up messages are released. Interactive
	/// front-ends release one at a time; headless keeps `All`.
	steering_mode: pi_agent::SteeringMode,
	max_turns: usize,
	tools_enabled: bool,
	/// Raw `--system-prompt` / `--append-system-prompt` inputs, kept so a REPL
	/// `/cwd` re-resolves the project files for the new directory.
	prompt_inputs: (Option<String>, Option<String>),
	store: SessionStore,
	/// TS `ServiceTierByFamily`: restored live selection, kept in memory even
	/// when `--no-session` disables persistence so a downgrade sticks across
	/// prompts in this process.
	service_tier_by_family: std::collections::BTreeMap<String, String>,
	/// `--service-tier` was supplied at launch: it rearms the selection ahead
	/// of any recorded entry, per TS precedence.
	service_tier_explicit: bool,
	/// A downgrade or rearm changed the in-memory selection (kept under
	/// `--no-session`, where there is no journal to restore from).
	service_tier_recorded: bool,
	history: Vec<TurnRecord>,
	checkpoint_host: CheckpointHost,
	/// Interrupted stream text recovered from the branch-scoped durable draft.
	/// Never appended to `history`, never converted into tool calls, and never
	/// sent as model context: it is surfaced to the user for inspection only.
	/// Cleared when the next journaled terminal persists.
	interrupted_fragment: Option<String>,
	/// Raw prompt (and parts) of the last user turn, captured before the turn
	/// starts so a manual retry repeats exactly that input.
	retry_prompt: Option<String>,
	retry_parts: Vec<ContentPart>,
	/// Last turn ended interrupted/failed; `/retry` and `Alt+R` may repeat it.
	last_turn_interrupted: bool,
	/// The last failure carried `AgentError::DurableUnknownOutcome`: a write
	/// may have committed unseen, so a retry needs explicit confirmation.
	last_turn_durable_unknown: bool,
	/// Trusted one-shot warning for the next request (interruption + unknown
	/// tool effects). Seeded at reopen when unresolved intents exist, refreshed
	/// on an interrupted turn, cleared after a clean turn.
	interruption_warning: Option<String>,
	/// Tool results in the just-finished turn (TS `tool_execution_end` count),
	turn_tool_calls: usize,
	/// Goal mode when the just-finished turn started; capture skips the turn
	/// even if a goal tool completed it.
	turn_started_in_goal: bool,
	/// Live branch conversation for `--no-session` runs (no leading system
	/// message). Rewinds rewrite it; each later request replays it verbatim.
	in_memory_messages: Option<Vec<pi_agent::Message>>,
	session_dir: Option<PathBuf>,
	/// Session goal/budget controller (Goal Mode accounting and `+Nk` window).
	goal: Arc<GoalRuntime>,
	/// One-way prewalk state machine; disarmed after a switch or no-op target.
	prewalk: prewalk::PrewalkState,
	/// Explicit plan-yolo gate/pending; armed before the first prompt.
	plan_yolo: Option<Arc<plan_yolo::PlanYoloShared>>,
	/// Planning tool selection to restore after approval or a failed arm.
	plan_yolo_tools: Option<plan_yolo::PlanYoloToolSelection>,
	/// Advisor card sink (session-scoped): the runner calls it once per card and
	/// the host persists/forwards from the receiver, so a card emitted after a
	/// turn settles (or during the headless drain) is never lost.
	advisor_cards_tx: Arc<std::sync::Mutex<std::sync::mpsc::Sender<(String, serde_json::Value)>>>,
	advisor_cards_rx: std::sync::mpsc::Receiver<(String, serde_json::Value)>,
	/// The token of the turn currently running, published for an interactive
	/// front-end. `turn_inner` owns the only writer; a TUI clones the handle and
	/// cancels without touching the loop or the event stream.
	turn_cancel: Arc<std::sync::Mutex<TurnCancelState>>,
	/// Optional child-agent observer for this session (TUI worker panel).
	subagent_observer: Option<agent::ObserverHandle>,
}

/// Published turn cancellation: the running token plus a pending bit that
/// records a cancel arriving before the token exists (TUI Ctrl-C racing the
/// turn start). The next published turn consumes it.
#[derive(Default)]
struct TurnCancelState {
	token: Option<pi_agent::CancellationToken>,
	pending: bool,
}

impl TurnCancelState {
	/// Publish the running turn. A pending cancel is applied immediately so a
	/// request that arrived before publication is never lost.
	fn publish(&mut self, token: pi_agent::CancellationToken) {
		if self.pending {
			token.cancel();
			self.pending = false;
		}
		self.token = Some(token);
	}

	/// Cancel the running turn, or remember the request until one starts.
	fn request(&mut self) {
		match self.token.as_ref() {
			Some(token) => token.cancel(),
			None => self.pending = true,
		}
	}

	fn clear(&mut self) {
		self.token = None;
		self.pending = false;
	}
}

/// Clears the published turn token on every exit path of `turn_inner`.
struct TurnCancelLease(Arc<std::sync::Mutex<TurnCancelState>>);

impl Drop for TurnCancelLease {
	fn drop(&mut self) {
		if let Ok(mut slot) = self.0.lock() {
			slot.clear();
		}
	}
}

/// Scope selector matching a run request, derived from the live store rather
/// than from `self`: rewind/fork handlers need the current journal identity.
fn advisor_scope_for(store: &SessionStore) -> (Option<String>, Option<PathBuf>) {
	(store.enabled().then(|| store.id().to_string()), store.file().map(Path::to_path_buf))
}

/// Model ids from a discovery listing (`BTreeMap` iteration is already sorted).
fn sorted_model_ids(
	models: std::collections::BTreeMap<String, aragent::catalog::ModelInfo>,
) -> Vec<String> {
	models.into_keys().collect()
}

impl Session<'_> {
	/// TS `sdk.ts:1505-1545`: with no explicit `--model`, a restored session
	/// selects the first recorded model on its branch that exists in the
	/// catalog and has usable auth. The ephemeral prewalk `fallback` role falls
	/// back to the configured default, so the fast model does not survive
	/// resume. Returns the selected `provider/model[:level]` string.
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
			let candidate_endpoint =
				runtime::effective_endpoint(&self.catalog, &self.config, provider, id).ok();
			let same_route = self.provider.as_deref() == Some(provider)
				&& candidate_endpoint.is_some()
				&& candidate_endpoint.as_deref() == self.root_base_url.as_deref()
				&& self
					.api_key
					.as_deref()
					.is_some_and(|key| !key.trim().is_empty());
			if !same_route
				&& !runtime::provider_has_configured_auth(&self.catalog, &self.config, provider, None)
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
			if restore_thinking && let Some(level) = runtime::thinking_suffix(rest) {
				self.thinking = Some(level);
			}
			// Restoration reconstructs the session's own route; it is not an
			// explicit model switch. The header cache key was inherited for this
			// session before this call and must survive unchanged.

			self.root_base_url =
				runtime::effective_endpoint(&self.catalog, &self.config, provider, id).ok();
			return Some(candidate);
		}
		None
	}

	fn refresh_root_endpoint(&mut self) {
		self.root_base_url = self
			.provider
			.as_deref()
			.zip(self.model.as_deref())
			.and_then(|(provider, model)| {
				runtime::effective_endpoint(&self.catalog, &self.config, provider, model).ok()
			});
	}

	fn select_model(&mut self, id: String) {
		let provider = self.catalog.provider_of(&id).map(str::to_string);
		let changed = self.model.as_deref() != Some(id.as_str()) || self.provider != provider;
		if changed {
			invalidate_inherited_cache_key(
				&mut self.prompt_cache_key,
				&mut self.prompt_cache_key_source,
			);
		}
		self.provider = provider;
		self.api_key = self
			.provider
			.as_deref()
			.and_then(|provider| self.config.resolve_api_key(provider));
		self.model = Some(id);
		self.root_base_url = self
			.provider
			.as_deref()
			.zip(self.model.as_deref())
			.and_then(|(provider, model)| {
				runtime::effective_endpoint(&self.catalog, &self.config, provider, model).ok()
			});
	}

	fn change_cwd(&mut self, path: PathBuf) -> Result<()> {
		let candidate = dirs::absolute(&self.cwd, &path);
		self.cwd = std::fs::canonicalize(&candidate).map_err(|err| {
			Error::with_source(format!("cwd {} is not accessible", candidate.display()), err)
		})?;
		let system_import_root = self
			.config
			.system_prompt_from_project
			.then_some(self.cwd.as_path());
		let append_import_root = self
			.config
			.append_system_prompt_from_project
			.then_some(self.cwd.as_path());
		self.prompts = prompts::resolve_with_personality_bounded_split(
			self.prompt_inputs.0.as_deref(),
			self.prompt_inputs.1.as_deref(),
			&self.cwd,
			None,
			system_import_root,
			append_import_root,
		)?;
		self.skill_options.cwd = self.cwd.clone();
		let reloaded = skills::load_with(&self.skill_options)?;
		for warning in &reloaded.warnings {
			eprintln!("warning: {}", warning.message);
		}
		self.skill_snapshot.set(reloaded.entries);
		Ok(())
	}

	/// Rebuild the branch view after a `/clear`, `/branch`, or `/compact`: the
	/// durable store stays authoritative, the in-memory mirror is dropped.
	fn refresh_branch_view(&mut self) -> Result<(), String> {
		self.history = if self.store.has_branch_context() {
			self.store.branch_history()?
		} else {
			self.store.history().to_vec()
		};
		self.checkpoint_host.rehydrate(&self.store);
		self.in_memory_messages = None;
		Ok(())
	}

	/// `/clear`: append a durable reset boundary. The model context restarts
	/// empty while every earlier message/branch stays on disk for `/history`.
	fn clear_context(&mut self) -> Result<String, String> {
		if !self.store.enabled() {
			// Ephemeral run: no durable boundary to append, but the live model
			// context and in-memory mirror still reset.
			self.history.clear();
			self.in_memory_messages = None;
			self.checkpoint_host = CheckpointHost::new();
			return Ok("context cleared (ephemeral session)".to_string());
		}
		let id = self.store.reset_context()?;
		self.refresh_branch_view()?;
		Ok(id)
	}

	/// `/compact [focus]`: run one local compaction pass over the provider-ready
	/// branch context. A soft cut is persisted as a compaction projection so it
	/// survives restart; rewrite-only passes persist their rewrite map.
	fn compact_context(&mut self, focus: Option<String>) -> Result<String, String> {
		if !self.store.enabled() {
			// Ephemeral run: compact the live wire mirror directly. Session
			// history stays untouched for `/history`.
			let messages = self.in_memory_messages.clone().unwrap_or_default();
			if messages.is_empty() {
				return Ok("nothing to compact: the session has no messages".to_string());
			}
			let budget = self.model_context_window();
			let options = pi_agent::compaction::CompactionOptions::manual(focus.clone());
			let (compacted, outcome) = pi_agent::compaction::Compactor::compact_outcome_with_options(
				&messages, budget, &options,
			);
			let kept_from = outcome.report.as_ref().map_or(0, |report| report.kept_from);
			let focus_note = focus
				.as_deref()
				.filter(|focus| !focus.trim().is_empty())
				.map(|focus| format!("; focus: {focus}"))
				.unwrap_or_default();
			if outcome.report.is_none() && outcome.rewritten_indices.is_empty() {
				return Ok(format!("nothing to compact: context fits in the {budget}-token window"));
			}
			let notice = format!(
				"compacted {} earlier message(s) into the active context{focus_note}",
				kept_from
			);
			self.in_memory_messages = Some(compacted);
			return Ok(notice);
		}
		let entries: Vec<MessageEntry> = self.store.branch_messages().into_iter().cloned().collect();
		if entries.is_empty() {
			return Ok("nothing to compact: the session has no messages".to_string());
		}
		let replayable = session::replayable_message_entries(&entries);
		let messages =
			runtime::history_messages_from_entries(&entries).map_err(|error| error.to_string())?;
		let budget = self.model_context_window();
		let options = pi_agent::compaction::CompactionOptions::manual(focus.clone());
		let (compacted, outcome) =
			pi_agent::compaction::Compactor::compact_outcome_with_options(&messages, budget, &options);
		let kept_from = outcome.report.as_ref().map_or(0, |report| report.kept_from);
		if outcome.report.is_none() && outcome.rewritten_indices.is_empty() {
			return Ok(format!("nothing to compact: context fits in the {budget}-token window"));
		}
		let leading_system = compacted
			.iter()
			.take_while(|message| message.role == pi_agent::state::Role::System)
			.count();
		let compacted_suffix = &compacted[leading_system..];
		let original_suffix = &messages[kept_from.min(messages.len())..];
		let kept: Vec<String> = replayable
			.get(kept_from..)
			.unwrap_or_default()
			.iter()
			.map(|entry| entry.id.clone())
			.collect();
		let mut rewrites = std::collections::BTreeMap::new();
		for (index, (before, after)) in original_suffix
			.iter()
			.zip(compacted_suffix.iter())
			.enumerate()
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
		let synthetic: Vec<serde_json::Value> = compacted[..leading_system]
			.iter()
			.filter_map(|message| serde_json::to_value(message).ok())
			.collect();
		let focus_note = focus
			.as_deref()
			.filter(|focus| !focus.trim().is_empty())
			.map(|focus| format!("; focus: {focus}"))
			.unwrap_or_default();
		let notice =
			format!("compacted {} earlier message(s) into the active context{focus_note}", kept_from);
		if self.store.enabled() {
			let entry = session::SessionEntry {
				kind: "custom_message".to_string(),
				id: format!("entry-{}", output::session_id()),
				parent_id: self.store.leaf_id().map(str::to_string),
				timestamp: output::iso8601(std::time::SystemTime::now()),
				extra: serde_json::json!({
					"customType": "compaction",
					"content": notice,
					"display": false,
					"attribution": "agent",
					"details": {
						"tokensBefore": messages.iter().map(|m| pi_agent::Tokenizer::count_message(m)).sum::<usize>(),
						"messagesRemoved": kept_from,
						"method": "manual",
					},
				}),
			};
			let projection = aragent::durable_session::StoredProjection {
				kept,
				synthetic,
				anchor: None,
				rewrites,
				preserve_branch: false,
			};
			self
				.store
				.compact_session(entry, projection)
				.map_err(|error| format!("cannot persist compaction: {error}"))?;
			self.refresh_branch_view()?;
		} else {
			// No journal: the compacted wire list becomes the live branch.
			self.in_memory_messages = Some(compacted);
		}
		Ok(notice)
	}

	/// `/tree`: render every session entry with the active branch marked.
	fn session_tree(&self) -> String {
		let active: std::collections::HashSet<&str> = self
			.store
			.branch_entries()
			.iter()
			.map(|entry| entry.id.as_str())
			.collect();
		let leaf = self.store.leaf_id();
		let mut lines = Vec::new();
		lines.push(format!(
			"session {} · {} entry(ies) · active leaf {}",
			self.store.id(),
			self.store.entries().len(),
			leaf.unwrap_or("(none)")
		));
		for entry in self.store.entries() {
			let marker = if active.contains(entry.id.as_str()) {
				"●"
			} else {
				"○"
			};
			let leaf_marker = if leaf == Some(entry.id.as_str()) {
				" (leaf)"
			} else {
				""
			};
			let label = entry
				.extra
				.get("customType")
				.and_then(serde_json::Value::as_str)
				.unwrap_or("");
			lines.push(format!(
				"{marker} [{}] {}{leaf_marker}{}",
				entry.kind,
				entry.id,
				if label.is_empty() {
					String::new()
				} else {
					format!(" ({label})")
				}
			));
		}
		lines.join("\n")
	}

	/// `/branch [id]`: move the active leaf to an existing entry. Without an id,
	/// report the current leaf and how to choose one from `/tree`.
	fn branch_to_entry(&mut self, id: Option<&str>) -> Result<String, String> {
		let Some(id) = id.filter(|id| !id.trim().is_empty()) else {
			return Ok(match self.store.leaf_id() {
				Some(leaf) => format!("active branch leaf: {leaf} (use /tree to list entries)"),
				None => "active branch has no leaf yet (use /tree to list entries)".to_string(),
			});
		};
		let leaf = self.store.branch_to(id.trim())?;
		self.refresh_branch_view()?;
		Ok(format!("active branch leaf: {leaf}"))
	}

	/// `/fork [name]`: copy this session into a new durable session. `name` is
	/// applied as the fork title when the new store can be opened.
	fn fork_current(&mut self, name: Option<String>) -> Result<String, String> {
		let source =
			self.store.file().map(Path::to_path_buf).ok_or_else(|| {
				"fork requires a persisted session (this run is ephemeral)".to_string()
			})?;
		let new_path = session::fork_session(&source, Some(&self.cwd), self.session_dir.as_deref())?;
		if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
			let dir = new_path.parent().map(Path::to_path_buf);
			let id = new_path
				.file_stem()
				.and_then(|stem| stem.to_str())
				.map(str::to_string);
			if let (Some(dir), Some(id)) = (dir, id) {
				let options = SessionOptions {
					enabled: true,
					cwd: self.cwd.clone(),
					model: self.model.clone(),
					provider: self.provider.clone(),
					dir: Some(dir),
					id: Some(id),
					continue_latest: false,
					parent_session: None,
					no_title: false,
				};
				let mut forked = SessionStore::open(&options);
				let _ = forked.set_title(name.trim(), Some("user"));
			}
		}
		Ok(format!("forked session: {}", new_path.display()))
	}

	/// `/resume [id]`: switch this live session to another persisted session.
	/// Without an id, list recent sessions so the user can pick one.
	fn resume_session(&mut self, id: Option<&str>) -> Result<String, String> {
		let dir = self
			.session_dir
			.clone()
			.unwrap_or_else(|| session::compute_default_session_dir(&self.cwd, None));
		let Some(id) = id.filter(|id| !id.trim().is_empty()) else {
			let sessions = list_sessions_for_picker(&dir);
			if sessions.is_empty() {
				return Ok(format!("no sessions found in {}", dir.display()));
			}
			let mut lines = vec![format!("recent sessions in {}:", dir.display())];
			for (path, title, id, _) in sessions.iter().take(20) {
				lines.push(format!(
					"{}  {}  {}",
					id,
					title.as_deref().unwrap_or("(untitled)"),
					path.display()
				));
			}
			lines.push("use /resume <id> to switch".to_string());
			return Ok(lines.join("\n"));
		};
		let path = if id.contains('/') || id.contains('\\') || id.ends_with(".jsonl") {
			dirs::absolute(&self.cwd, Path::new(id))
		} else {
			session::resolve_resumable_session(id, &self.cwd, self.session_dir.as_deref(), true)?
				.ok_or_else(|| format!("Session \"{id}\" not found"))?
		};
		let dir = path.parent().map(PathBuf::from);
		let id = path
			.file_stem()
			.and_then(|stem| stem.to_str())
			.map(str::to_string);
		let options = SessionOptions {
			enabled: true,
			cwd: self.cwd.clone(),
			model: self.model.clone(),
			provider: self.provider.clone(),
			dir,
			id,
			continue_latest: false,
			parent_session: None,
			no_title: false,
		};
		let mut store = SessionStore::open(&options);
		for warning in store.take_warnings() {
			eprintln!("warning: {warning}");
		}
		if let Some(occupied) = store.occupied() {
			return Err(format!("cannot open the session store: {occupied}"));
		}
		if store.legacy_read_only() {
			return Err(
				"legacy JSONL sessions are read-only; import the session into the SQLite store first"
					.to_string(),
			);
		}
		// Read and validate everything from the new store before mutating any
		// session field: a failed read must leave the previous session intact.
		let new_history = if store.has_branch_context() {
			store.branch_history()?
		} else {
			store.history().to_vec()
		};
		let new_fragment = store
			.recovered_partial_text()
			.map_err(|error| format!("cannot read recovered stream draft: {error}"))?;
		let new_intents = store
			.unresolved_intents()
			.map_err(|error| format!("cannot read unresolved tool executions: {error}"))?;
		let new_prompt_cache_key = store
			.header()
			.and_then(|header| header.provider_prompt_cache_key.clone());
		let new_base_service_tiers = if store.has_service_tier_entry() {
			store.service_tier_by_family()
		} else {
			self.config.configured_service_tiers()
		};
		let new_service_tiers = aragent::service_tier::overlay_openai(
			if self.service_tier_explicit {
				self.config.service_tier.as_deref()
			} else {
				None
			},
			&new_base_service_tiers,
		);
		let new_memory_session_id = store.enabled().then(|| store.id().to_owned());
		let mut new_checkpoint_host = CheckpointHost::new();
		new_checkpoint_host.rehydrate(&store);
		// Touch the todo projection now so its read failures surface before
		// the switch (the method itself is infallible).
		let _ = store.branch_todo_phases();

		// All reads succeeded: switch the store and reset every session-scoped
		// field so no interrupted draft, retry pair, goal, cache identity, or
		// memory scope from the previous session leaks into this one.
		self.store = store;
		self.history = new_history;
		self.checkpoint_host = new_checkpoint_host;
		self.in_memory_messages = None;
		self.interrupted_fragment = new_fragment;
		let unresolved = !new_intents.is_empty();
		let recovered = self.interrupted_fragment.is_some();
		self.interruption_warning =
			unresolved.then(|| session::interruption_warning(&new_intents, false, false));
		self.last_turn_interrupted = self
			.history
			.last()
			.is_some_and(|turn| session::turn_was_interrupted(turn, unresolved, recovered));
		self.last_turn_durable_unknown = false;
		self.retry_prompt = None;
		self.retry_parts.clear();
		self.provider_session_id = None;
		self.prompt_cache_key = new_prompt_cache_key;
		self.prompt_cache_key_source = self
			.prompt_cache_key
			.as_ref()
			.map(|_| PromptCacheKeySource::Inherited);
		self.service_tier_by_family = new_service_tiers;
		self.service_tier_recorded = true;
		self.goal.set_restored_state(None);
		self.goal.clear_accounting();
		// Discard queued writes/events from the old session before replaying the
		// new session's goal mode.
		let _ = self.goal.take_events();
		let _ = self.goal.take_pending();
		let _ = self.goal.take_exiting();
		self.reconcile_goal_mode();
		self.plan_yolo = None;
		self.plan_yolo_tools = None;
		self.prewalk = prewalk::PrewalkState::new(None);
		self.turn_tool_calls = 0;
		self.turn_started_in_goal = false;
		if let Ok(mut slot) = self.memory_session_slot.write() {
			*slot = new_memory_session_id;
		}
		if let Some(restored) = self.restore_persisted_model(true) {
			eprintln!("Restored session model: {restored}");
		}
		Ok(format!("resumed session: {}", self.store.id()))
	}

	/// The current model's context window, or the runtime default.
	fn model_context_window(&self) -> usize {
		self
			.provider
			.as_deref()
			.zip(self.model.as_deref())
			.and_then(|(provider, model)| self.catalog.context_window(provider, model))
			.unwrap_or(runtime::DEFAULT_CONTEXT_LIMIT)
	}

	/// Live `GET <base_url>/models` for the current provider.
	///
	/// Served from the shared TTL cache when fresh, so the interactive `/model`
	/// listing does not re-hit the endpoint on every turn. Errors are surfaced
	/// verbatim; there is no silent catalog fallback. Async callers should
	/// prefer [`Self::discover_models_async`], which never blocks a runtime
	/// worker.
	fn discover_models(&self) -> Result<Vec<String>, String> {
		let (provider, config) = self.discovery_target()?;
		let cache = local_models::shared_cache();
		let key = local_models::cache_key(&provider, &config);
		if let Some(models) = cache.get(&key) {
			return Ok(sorted_model_ids(models));
		}
		let future = local_models::discover_models_cached(&provider, &config, cache, false);
		let models = match tokio::runtime::Handle::try_current() {
			// Reuse the ambient runtime without nesting `block_on`: a
			// multi-thread runtime yields the worker while the fetch runs.
			Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
				tokio::task::block_in_place(|| handle.block_on(future))
			},
			Ok(_) => {
				return Err(
					"model discovery cannot block a current-thread runtime; use the async discovery path"
						.to_string(),
				);
			},
			Err(_) => {
				let runtime = tokio::runtime::Builder::new_current_thread()
					.enable_all()
					.build()
					.map_err(|error| format!("cannot start model discovery runtime: {error}"))?;
				runtime.block_on(future)
			},
		}
		.map_err(|error| error.to_string())?;
		Ok(sorted_model_ids(models))
	}

	/// Non-blocking discovery for async callers (RPC/JNI turn tasks). Wired by
	/// the async hosts; the sync REPL/TUI path uses [`Self::discover_models`].
	#[allow(dead_code, reason = "async hosts adopt this before the sync callers move")]
	async fn discover_models_async(&self) -> Result<Vec<String>, String> {
		let (provider, config) = self.discovery_target()?;
		let models = local_models::discover_models_cached(
			&provider,
			&config,
			local_models::shared_cache(),
			false,
		)
		.await
		.map_err(|error| error.to_string())?;
		Ok(sorted_model_ids(models))
	}

	/// Provider name plus connection block for model discovery.
	fn discovery_target(&self) -> Result<(String, aragent::config::ProviderConfig), String> {
		let provider = self
			.provider
			.clone()
			.or_else(|| {
				self
					.model
					.as_deref()
					.and_then(|model| self.catalog.provider_of(model).map(str::to_string))
			})
			.ok_or_else(|| "no active provider: pass /model <id> first".to_string())?;
		let config = self
			.config
			.providers
			.get(&provider)
			.cloned()
			.ok_or_else(|| format!("provider `{provider}` is not configured"))?;
		Ok((provider, config))
	}

	/// Persist a selected model as `defaultModel: <provider>/<model>`.
	fn persist_default_model(&self) {
		if let (Some(provider), Some(model)) = (self.provider.as_deref(), self.model.as_deref())
			&& let Err(error) = Config::save_default_model(&self.cwd, provider, model)
		{
			eprintln!("warning: cannot persist default model: {error}");
		}
	}

	/// Whether the current tool selection includes `name` (no restriction = all).
	fn tool_selected(&self, name: &str) -> bool {
		match &self.config.tools {
			None => true,
			Some(allowed) => allowed.iter().any(|tool| tool == name),
		}
	}

	/// Headless registration rule for the hidden goal tool: eager when
	/// `goal.enabled` does not exclude it, and always for a live or paused goal
	/// so a restored goal stays manageable (TS issue #9444).
	fn goal_tool_mounted(&self) -> bool {
		self.tools_enabled
			&& self.config.goal.enabled()
			&& (self.goal.has_goal() || self.tool_selected(GOAL_TOOL_NAME))
	}

	fn goal_extra_tools(&self) -> Vec<ExtraTool> {
		if !self.goal_tool_mounted() {
			return Vec::new();
		}
		let tool: Arc<dyn pi_agent::tool::Tool> = Arc::new(GoalTool::new(Arc::clone(&self.goal)));
		vec![ExtraTool::from(tool)]
	}

	fn agent_dir(&self) -> PathBuf {
		self
			.skill_options
			.agent_dir
			.clone()
			.unwrap_or_else(dirs::agent_dir)
	}

	/// Whether this run mounts each auto-learn tool, mirroring TS `isToolAllowed`
	/// plus the top-level registry gate: `manage_skill` follows
	/// `autolearn.enabled`, `learn` additionally needs a backend. Only the local
	/// backend exists in this port, so Mnemopi/Hindsight mount nothing.
	fn autolearn_tool_presence(&self) -> (bool, bool) {
		if !self.tools_enabled || !self.config.autolearn.enabled() {
			return (false, false);
		}
		let manage = self.tool_selected(autolearn::MANAGE_SKILL_TOOL_NAME);
		let learn = matches!(self.config.memory_backend(), MemoryBackend::Local)
			&& self.tool_selected(autolearn::LEARN_TOOL_NAME);
		(manage, learn)
	}

	fn autolearn_extra_tools(&self) -> Vec<ExtraTool> {
		let (manage, learn) = self.autolearn_tool_presence();
		let mut tools = Vec::new();
		if manage
			&& let Some(tool) = ManageSkillTool::create_if(
				true,
				self.skill_options.clone(),
				self.skill_snapshot.clone(),
			) {
			let tool: Arc<dyn pi_agent::tool::Tool> = Arc::new(tool);
			tools.push(ExtraTool::from(tool));
		}
		if learn
			&& let Some(tool) = LocalLearnTool::create_if_with_embeddings(
				true,
				MemoryBackend::Local,
				self.skill_options.clone(),
				self.skill_snapshot.clone(),
				self.config.embedding_provider(),
			) {
			let tool: Arc<dyn pi_agent::tool::Tool> = Arc::new(tool);
			tools.push(ExtraTool::from(tool));
		}
		tools
	}

	/// TS `appendPrompt` suffixes for a top-level run: the configured append,
	/// memory guidance, then the auto-learn guidance driven by mounted tools.
	fn runtime_append_prompt(&self) -> Option<String> {
		let memory = matches!(self.config.memory_backend(), MemoryBackend::Local)
			.then(|| {
				local_memory::build_memory_instructions(
					&self.agent_dir(),
					&self.cwd,
					self.config.summary_injection_token_limit(),
				)
			})
			.flatten();
		let (manage, learn) = self.autolearn_tool_presence();
		let autolearn = autolearn::build_auto_learn_instructions(manage, learn);
		let mut parts: Vec<String> = self.prompts.append.iter().cloned().collect();
		parts.extend(memory);
		parts.extend(autolearn);
		(!parts.is_empty()).then(|| parts.join("\n\n"))
	}

	/// Session usage at turn start: the goal accounting baseline and budget seed.
	fn goal_seed(&self) -> TokenCounters {
		let usage = self.store.session_usage();
		TokenCounters {
			input: usage.input,
			output: usage.output,
			cache_read: usage.cache_read,
			cache_write: usage.cache_write,
		}
	}

	/// Hidden per-turn goal context (TS `goal-mode-context`): the active prompt
	/// plus live persisted todos when the `todo` tool is available.
	fn goal_mode_context(&self, todo_phases: &[pi_agent::tools::todo::TodoPhase]) -> Option<String> {
		let active = self.goal.build_active_prompt()?;
		let todo = goal::build_goal_todo_context(todo_phases, self.tool_selected("todo"));
		Some(goal::render_goal_mode_context(&active, todo.as_deref()))
	}

	/// Apply queued goal session writes through this session's single writer, in
	/// order. A tool transition is queued inside the agent loop and drained here
	/// so no second writer ever touches the log.
	fn apply_goal_pending(&mut self) {
		apply_goal_intents(&mut self.store, &self.goal);
	}

	/// Final durable drain before this session's log closes.
	///
	/// Stops every runner-owned supervisor first, so a background child that
	/// outlived the last turn has already settled its real usage into the
	/// accounting ledger, then writes that queue into the session log.
	fn finish(&mut self, runner: &runtime::PiAgentRunner) {
		runner.shutdown();
		self.apply_goal_pending();
	}

	/// Persist and render every advisor card queued since the last boundary.
	fn drain_advisor_cards<W: Write, E: Write>(
		&mut self,
		reporter: &mut Reporter<W, E>,
	) -> Result<()> {
		while let Ok((content, details)) = self.advisor_cards_rx.try_recv() {
			persist_advisor_card(&mut self.store, reporter, &content, &details)?;
		}
		Ok(())
	}

	/// Headless settle (TS `prepareForHeadlessAdvisorDrain`): from here every card
	/// is preserved, the primary waits once for the roster, and every late card
	/// is persisted/rendered before advisor work stops. `timeout` is 10min on
	/// the success path and 30s when a turn already failed.
	fn advisor_headless_drain<W: Write, E: Write>(
		&mut self,
		reporter: &mut Reporter<W, E>,
		timeout: Duration,
	) -> Result<()> {
		let (id, file) = advisor_scope_for(&self.store);
		self
			.runner
			.advisor_prepare_headless_drain(id.as_deref(), file.as_deref());
		self
			.runner
			.advisor_wait_catchup(id.as_deref(), file.as_deref(), timeout);
		self.drain_advisor_cards(reporter)?;
		self.runner.advisor_dispose(id.as_deref(), file.as_deref());
		Ok(())
	}

	/// Complete-exit (TS `#exitGoalMode(reason: "completed")`): the goal tool
	/// already set `exiting`; after this turn drains, clear the mode and write the
	/// terminal metric exactly once.
	fn finish_goal_turn(&mut self) {
		self.apply_goal_pending();
		let Some(completed) = self.goal.take_exiting() else {
			return;
		};
		if let Err(err) = self.store.append_mode_change(goal::MODE_NONE, None) {
			eprintln!("warning: {err}");
		}
		if let Err(err) = self
			.store
			.append_goal_completed(goal::encode_completed_data(&completed))
		{
			eprintln!("warning: {err}");
		}
		self.apply_goal_pending();
	}

	/// TS `#reconcileModeFromSession` for the headless paths.
	fn reconcile_goal_mode(&mut self) {
		let goal_enabled = self.config.goal.enabled();
		match goal::plan_restore(&self.store, goal_enabled) {
			// No goal on the active branch: drop any restored live goal so a
			// resumed log without one cannot inherit a previous goal. The
			// headless session is single-store, so this only guards reloads.
			RestorePlan::Idle => {
				self.goal.set_restored_state(None);
				self.goal.clear_accounting();
			},
			RestorePlan::ClearGoalMode => {
				self.goal.set_restored_state(None);
				self.goal.clear_accounting();
				if let Err(err) = self.store.append_mode_change(goal::MODE_NONE, None) {
					eprintln!("warning: {err}");
				}
			},
			RestorePlan::Restore { enabled, goal } => {
				self.goal.set_restored_state(Some(GoalModeState {
					enabled,
					mode: GoalMode::Active,
					goal,
				}));
				// Replayed without an explicit preserve: an active goal pauses.
				let _ = self.goal.on_thread_resumed(false);
				self.apply_goal_pending();
			},
		}
	}

	/// Handle a front-end can hold to cancel the running turn without owning
	/// the `Session` (the turn runs on another thread in the interactive TUI).
	fn cancel_slot(&self) -> Arc<std::sync::Mutex<TurnCancelState>> {
		Arc::clone(&self.turn_cancel)
	}

	/// Install the child-agent observer used by the interactive worker panel.
	fn set_subagent_observer(&mut self, observer: Option<agent::ObserverHandle>) {
		self.subagent_observer = observer;
	}

	/// Between-turn headless continuation, gated by `goal.continuationModes`
	/// (`"interactive"` by default, so nothing loops unless the user opted in).
	fn drive_goal_continuation<W: Write, E: Write>(
		&mut self,
		mode: OutputMode,
		reporter: &mut Reporter<W, E>,
	) -> Result<()> {
		if !self.config.goal.enabled()
			|| !goal::headless_continuation_allowed(&self.config.goal.continuation_modes())
		{
			return Ok(());
		}
		loop {
			let Some(prompt) = self.goal.build_continuation_prompt() else {
				break;
			};
			self.turn_inner(
				None,
				prompt,
				Vec::new(),
				Some(goal::GOAL_CONTINUATION_CUSTOM_TYPE),
				mode,
				reporter,
			)?;
		}
		Ok(())
	}

	/// `/skill:<name>` expansion for the CLI prompt entry points. Unknown names
	/// and disabled skill commands leave the text untouched.
	fn expand_skill_command(&self, text: &str) -> Result<String> {
		if !self.skill_options.enable_skill_commands {
			return Ok(text.to_string());
		}
		Ok(skills::expand_skill_invocation(&self.skill_snapshot, text)?
			.unwrap_or_else(|| text.to_string()))
	}

	/// TS `AutoLearnController` auto-continue arm: run one isolated capture pass
	/// after a substantive turn. The capture reuses this conversation prefix and
	/// model but mounts only `manage_skill`/`learn`, drops goal/plan context and
	/// never writes to this session's journal.
	fn drive_autolearn_capture(&mut self, mode: OutputMode) {
		let (manage, learn) = self.autolearn_tool_presence();
		let goal_now = self.goal.has_goal();
		let plan_active = self
			.plan_yolo
			.as_ref()
			.is_some_and(|shared| shared.is_armed());
		if !autolearn::should_capture_turn(
			&self.config,
			self.turn_tool_calls,
			false,
			plan_active,
			self.turn_started_in_goal,
			goal_now,
			manage || learn,
		) {
			return;
		}
		let result = (|| -> Result<()> {
			let mut request =
				self.request(autolearn::auto_learn_nudge().to_string(), Vec::new(), mode)?;
			request.session_persisted = false;
			request.session_file = None;
			request.session_id = None;
			request.child_session_root = None;
			request.checkpoint_controller = None;
			request.turn_ack = None;
			request.goal = None;
			request.goal_context = None;
			request.plan_context = None;
			// The recovered fragment stays a display-only draft; a capture must
			// not consume or clear it.
			// The interruption warning belongs to the next real user turn too;
			// a capture must not consume or repeat it.
			request.interruption_warning = None;
			request.todo_phases = Vec::new();
			request.extra_mcp_servers = Vec::new();
			request.config.tools = Some(Vec::new());
			request.extra_tools = self.autolearn_extra_tools();
			// Plan hooks stay off: plan mode is gated out above and a capture
			// must never stage or approve plan writes.
			request.plan_mode = agent::PlanModeHooks::default();
			// No advisor card may reach the primary session's sink from a
			// capture; the runtime gate also refuses an advisor manager.
			request.advisor_card_sink = None;
			// Capability ceiling: no MCP, no extension/eval bridge for capture.
			request.tool_ceiling =
				Some(agent::ToolCeiling { exclude_mcp: true, exclude_extension_tools: true });
			let stream = self.runner.run(&request)?;
			for event in stream {
				event?;
			}
			Ok(())
		})();
		if let Err(error) = result {
			eprintln!("warning: auto-learn capture failed: {error}");
		}
	}

	fn plan_artifacts(&self) -> Option<PathBuf> {
		self
			.store
			.file()
			.filter(|_| self.store.enabled())
			.and_then(session::artifacts_directory_for)
	}

	fn arm_plan_yolo(&mut self) -> Result<()> {
		let Some(shared) = self.plan_yolo.as_ref().cloned() else {
			return Ok(());
		};
		let Some(arming) = shared.arm() else {
			return Ok(());
		};
		let Some(_artifacts) = self.plan_artifacts() else {
			shared.rollback_arm(arming);
			return Err(Error::new("plan-yolo requires a persisted session for plan artifacts"));
		};
		let tools = match plan_yolo::plan_tools(self.tools_enabled, self.config.tools.as_deref()) {
			Ok(tools) => tools,
			Err(error) => {
				shared.rollback_arm(arming);
				return Err(Error::new(error));
			},
		};
		self.config.tools = tools.selected().map(|selected| selected.to_vec());
		self.plan_yolo_tools = Some(tools);
		Ok(())
	}

	fn plan_runtime(&self) -> (agent::PlanModeHooks, Option<String>) {
		let Some(shared) = self.plan_yolo.as_ref().filter(|shared| shared.is_armed()) else {
			return (agent::PlanModeHooks::default(), None);
		};
		let hooks = plan_yolo::plan_hooks(shared, self.plan_artifacts());
		let gate = shared.gate();
		let gate = gate.lock().unwrap_or_else(|poison| poison.into_inner());
		let context = gate.prompt_prefix(
			self.tools_enabled && self.tool_selected("ask"),
			self.tools_enabled && self.tool_selected("scout"),
			self.tools_enabled && self.tool_selected("task"),
		);
		(hooks, context)
	}

	/// Unresolved executions for this session, as plain error text so the retry
	/// gate can fail closed instead of assuming a clean state.
	fn unresolved_tool_intents(
		&self,
	) -> std::result::Result<Vec<aragent::session_store::UnresolvedIntent>, String> {
		self
			.store
			.unresolved_intents()
			.map_err(|error| error.to_string())
	}

	/// Trusted warning for the current interruption state. A failed read never
	/// downgrades to "clean": the text says the runtime could not verify.
	fn current_interruption_warning(&self, retry: bool) -> String {
		match self.unresolved_tool_intents() {
			Ok(intents) => {
				session::interruption_warning(&intents, self.last_turn_durable_unknown, retry)
			},
			Err(error) => {
				let mut text =
					String::from("The previous turn was interrupted or failed before it completed.");
				text.push_str(&format!(
					" The runtime could not read unresolved tool executions ({error}); treat their \
					 effect state as unconfirmed."
				));
				if self.last_turn_durable_unknown {
					text.push_str(
						" A durable session write also ended with an unknown outcome; its commit \
						 state is unconfirmed.",
					);
				}
				text.push_str(" Nothing was retried automatically.");
				if retry {
					text.push_str(
						" This retry repeats only the interrupted prompt, by explicit user \
						 command; it does not authorize replaying tool calls.",
					);
				}
				text
			},
		}
	}

	/// Resolve a manual retry. `confirm = false` never crosses an unknown
	/// outcome: it returns [`RetryDecision::Confirm`] and the front-end must
	/// ask. A storage read failure refuses instead of assuming no effect ran.
	fn retry_decision(&mut self, confirm: bool) -> RetryDecision {
		let intents = match self.unresolved_tool_intents() {
			Ok(intents) => intents,
			Err(error) => {
				return RetryDecision::Refused(format!(
					"cannot verify unknown tool outcomes ({error}); retry refused"
				));
			},
		};
		let durable_unknown = self.last_turn_durable_unknown;
		let gate = !intents.is_empty() || durable_unknown;
		let last_turn = self.history.last();
		// Reopened crashes carry no in-memory flag: recognize an aborted stop,
		// a missing interrupted tool result, or a pre-assistant empty turn with
		// durable evidence. Older intents behind a clean later turn do not
		// qualify.
		let recovered_fragment = self.store.recovered_partial_text().ok().flatten().is_some();
		let interrupted = self.last_turn_interrupted
			|| last_turn.is_some_and(|turn| {
				session::turn_was_interrupted(turn, !intents.is_empty(), recovered_fragment)
			});
		let prompt = self
			.retry_prompt
			.clone()
			.filter(|prompt| !prompt.trim().is_empty())
			.or_else(|| {
				last_turn
					.map(|turn| turn.prompt.clone())
					.filter(|prompt| !prompt.trim().is_empty())
			});
		let Some(prompt) = prompt.filter(|_| interrupted) else {
			let mut message = String::from("no interrupted turn to retry");
			if gate {
				message.push_str("; ");
				message.push_str(&session::interruption_warning(&intents, durable_unknown, false));
			}
			return RetryDecision::Refused(message);
		};
		if gate && !confirm {
			return RetryDecision::Confirm(session::interruption_warning(
				&intents,
				durable_unknown,
				true,
			));
		}
		let parts = if self.retry_prompt.is_some() {
			self.retry_parts.clone()
		} else {
			last_turn.map(|turn| turn.parts.clone()).unwrap_or_default()
		};
		let warning = session::interruption_warning(&intents, durable_unknown, true);
		self.interruption_warning = Some(warning);
		RetryDecision::Run(RetryPlan { prompt, parts })
	}

	fn request(
		&mut self,
		prompt: String,
		parts: Vec<ContentPart>,
		output_mode: OutputMode,
	) -> Result<RunRequest> {
		self.arm_plan_yolo()?;
		// `--max-time` is one session-wide budget: every turn sees what is left,
		// never a fresh copy of the original duration.
		let remaining_max_time = self
			.max_time
			.map(|budget| budget.saturating_sub(self.session_started.elapsed()));
		let (plan_mode, plan_context) = self.plan_runtime();
		let model = match (self.model.as_deref(), self.thinking) {
			(Some(model), Some(level)) => Some(runtime::apply_thinking(model, level)),
			(model, _) => model.map(str::to_string),
		};
		let history_messages = if !self.store.enabled() {
			// No journal: replay the exact branch conversation the loop last
			// accepted, so an in-memory rewind survives the next prompt.
			Some(self.in_memory_messages.clone().unwrap_or_default())
		} else if self.store.is_v1() {
			None
		} else {
			if let Some(warning) = self.store.branch_chain_warning() {
				eprintln!("warning: {warning}");
			}
			// Fail closed: a damaged journal must surface before the provider
			// call instead of silently replaying a degraded conversation.
			Some(CheckpointHost::context_messages(&self.store).map_err(Error::new)?)
		};
		let checkpoint_controller = self
			.config
			.checkpoint
			.enabled()
			.then(|| Arc::clone(self.checkpoint_host.controller()));
		// Journaled branches rehydrate from the log (it owns `user_todo_edit`
		// ordering); `--no-session` derives from the in-memory branch the runner
		// replayed, so a rewind/fork follows `self.history` with no reset hook.
		let session_persisted = self.store.enabled() && !self.store.is_v1();
		let todo_phases = if session_persisted {
			self.store.branch_todo_phases()
		} else {
			runtime::latest_todo_phases_from_turns(&self.history)
		};
		let goal_context = self.goal_mode_context(&todo_phases);
		// The launch resolved the live selection once; later prompts read that
		// single owner, so a downgrade or reset is never re-armed by the flag.
		let service_tier_by_family = self.service_tier_by_family.clone();
		let session_file = session_persisted
			.then(|| self.store.file().map(std::path::Path::to_path_buf))
			.flatten();
		// Session URLs resolve from this scope only: `local://` and `artifact://`
		// both address the session's own artifacts directory, exactly as the RPC
		// session scope does. An unpersisted run keeps the empty scope rather
		// than inventing a directory.
		let local_root = session_file
			.as_deref()
			.and_then(crate::session::artifacts_directory_for);
		// Same persisted-session gate as `RpcSession::child_session_root`: child
		// transcripts live beside the root's artifact store so `hub jobs` and
		// the task tool can inspect them. In-memory and v1 runs keep `None`
		// rather than inventing a path.
		let child_session_root = local_root.as_ref().map(|dir| dir.join("subagents"));
		let url_scope = pi_agent::tools::internal_urls::UrlScope {
			session_file: session_file.clone(),
			local_roots: local_root
				.map(|dir| std::collections::BTreeMap::from([("local".to_string(), dir)]))
				.unwrap_or_default(),
		};
		// One card per advisor note batch reaches this sink exactly once; the
		// host persists and renders it from the receiver at event boundaries and
		// after the headless drain, so late advice is never dropped.
		let advisor_cards = Arc::clone(&self.advisor_cards_tx);
		let advisor_card_sink: aragent::advisor_runtime::CardSink =
			Arc::new(move |content: &str, details: &serde_json::Value| {
				if let Ok(tx) = advisor_cards.lock() {
					let _ = tx.send((content.to_string(), details.clone()));
				}
			});
		Ok(RunRequest {
			prompt,
			parts,
			cwd: self.cwd.clone(),
			output_mode,
			model,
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
			session_file,
			session_id: session_persisted.then(|| self.store.id().to_string()),
			config: self.config.clone(),
			catalog: Arc::clone(&self.catalog),
			approvals: self.approvals.clone(),
			max_time: remaining_max_time,
			steering_mode: self.steering_mode,
			turn_started: std::time::Instant::now(),
			max_turns: self.max_turns,
			tools_enabled: self.tools_enabled,
			cancellation_token: None,
			extra_tools: {
				let mut tools = self.goal_extra_tools();
				tools.extend(self.autolearn_extra_tools());
				tools
			},
			acp_bridge: None,
			extra_mcp_servers: Vec::new(),
			internal_urls: Some(Arc::clone(&self.internal_urls)),
			url_scope: Some(Arc::new(url_scope)),
			subagent_observer: self.subagent_observer.clone(),
			child_session_root,
			goal: Some(Arc::clone(&self.goal)),
			goal_context,
			credential_resolver: None,
			plan_mode,
			tool_ceiling: None,
			skill_autoload: agent::AutoloadHandle(Some(Arc::new(
				skills::SnapshotAutoloadResolver::new(self.skill_snapshot.clone()),
			))),
			continuation: false,
			plan_context,
			// The recovered fragment is a display-only draft: it is surfaced to
			// the user but never sent as model context, so a cancelled response
			// cannot be mistaken for a completed turn.
			interrupted_context: None,
			interruption_warning: self.interruption_warning.clone(),
			advisor_card_sink: Some(agent::AdvisorCardHandle(advisor_card_sink)),
			service_tier_by_family,
			security_host: None,
			security_worker: false,
			parent_workspace_lease: None,
		})
	}

	fn turn<W: Write, E: Write>(
		&mut self,
		context_prefix: Option<String>,
		raw_prompt: String,
		initial_parts: Vec<ContentPart>,
		mode: OutputMode,
		reporter: &mut Reporter<W, E>,
	) -> Result<()> {
		self.turn_inner(context_prefix, raw_prompt, initial_parts, None, mode, reporter)
	}

	/// One turn. `hidden_custom_type` marks an agent-initiated hidden prompt
	/// (goal continuation): it is journaled as a `custom_message` instead of a
	/// user message and never resets the `+Nk` budget window.
	fn turn_inner<W: Write, E: Write>(
		&mut self,
		context_prefix: Option<String>,
		raw_prompt: String,
		initial_parts: Vec<ContentPart>,
		hidden_custom_type: Option<&str>,
		mode: OutputMode,
		reporter: &mut Reporter<W, E>,
	) -> Result<()> {
		if self.store.is_v1() {
			return Err(Error::new(
				"cannot append to legacy v1 session log: read-only; use import_legacy_v1",
			));
		}
		// Hold the caller's exact input privately until the runner accepts the
		// request. A validation/journal/request failure before that point must
		// not pair a never-started prompt with the previous turn's interrupted
		// state.
		let retry_capture = hidden_custom_type
			.is_none()
			.then(|| (raw_prompt.clone(), initial_parts.clone()));
		if hidden_custom_type.is_none()
			&& let Some(shared) = self.plan_yolo.as_ref()
		{
			// A new user decision supersedes any approval left by an aborted
			// turn; the gate still requires a fresh proposal.
			shared.cancel_pending();
		}
		// Publish cancellation before any journal fsync/request build: a TUI
		// Ctrl-C right after Enter must not race the token into existence. A
		// pending request is applied at publication.
		let cancel_token = pi_agent::CancellationToken::new();
		let cancel_slot = Arc::clone(&self.turn_cancel);
		if let Ok(mut slot) = cancel_slot.lock() {
			slot.publish(cancel_token.clone());
		}
		let _cancel_lease = TurnCancelLease(cancel_slot);
		reporter.begin_turn()?;

		let now_start = std::time::SystemTime::now();
		let now_iso = output::iso8601(now_start);
		let now_ms = now_start
			.duration_since(std::time::UNIX_EPOCH)
			.unwrap_or_default()
			.as_millis() as u64;

		let mentions = file_mentions::extract_file_mentions(&raw_prompt);
		let mention_msg = if !mentions.is_empty() {
			file_mentions::process_file_mentions(&mentions, &self.cwd)
		} else {
			None
		};

		let mut full_prompt = String::new();
		if let Some(ctx) = context_prefix {
			full_prompt.push_str(&ctx);
		}

		let mut parts = initial_parts;

		if let Some(msg) = &mention_msg {
			let text_block = msg.format_text_prompt_block();
			let image_block = msg.format_image_prompt_block();
			if !text_block.is_empty() {
				full_prompt.push_str(&text_block);
				full_prompt.push('\n');
			}
			if !image_block.is_empty() {
				full_prompt.push_str(&image_block);
				full_prompt.push('\n');
			}
			for file in msg.image_files() {
				if let Some(img) = &file.image {
					parts.push(ContentPart::image(&img.data_base64, &img.mime_type));
				}
			}
		}

		if !raw_prompt.is_empty() {
			full_prompt.push_str(&raw_prompt);
		}

		let has_images = parts.iter().any(ContentPart::is_image);
		if has_images {
			if let Some(requested) = self.model.as_deref() {
				let (provider, model_id) = match self.provider.as_deref() {
					Some(p) => {
						let prefix = format!("{p}/");
						let raw = requested.strip_prefix(&prefix).unwrap_or(requested);
						let (id, _) = runtime::split_effort(raw);
						(p.to_string(), id.to_string())
					},
					None => match requested.split_once('/') {
						Some((p, id)) if !p.is_empty() && !id.is_empty() => {
							let (id, _) = runtime::split_effort(id);
							(p.to_string(), id.to_string())
						},
						_ => {
							let (id, _) = runtime::split_effort(requested);
							let p = self
								.catalog
								.provider_of(id)
								.map(str::to_string)
								.unwrap_or_default();
							(p, id.to_string())
						},
					},
				};
				let supports_images = self
					.catalog
					.supports_images(&provider, &model_id)
					.unwrap_or(true);
				if !supports_images {
					return Err(Error::new(format!(
						"model '{provider}/{model_id}' does not support image input"
					)));
				}
			}
		}

		// TS `#createMagicKeywordNotices`: a user prompt opens the `+Nk` budget
		// window and the goal accounting baseline before any request. A hidden
		// synthetic turn keeps the window the user set.
		let seed = self.goal_seed();
		self
			.goal
			.begin_turn(hidden_custom_type.is_none().then_some(full_prompt.as_str()), seed);
		self
			.goal
			.seed_background_dedup(session::durable_background_keys(&self.store));

		let (turn_parts, user_content) = if has_images {
			let mut assembled = Vec::new();
			if !full_prompt.is_empty() {
				assembled.push(ContentPart::text(&full_prompt));
			}
			for p in parts {
				if p.is_image() {
					assembled.push(p);
				}
			}
			(assembled.clone(), MessageContent::Parts(assembled))
		} else {
			(Vec::new(), MessageContent::Text(full_prompt.clone()))
		};

		let mut user_id = format!("msg-{}", output::session_id());
		let parent_id = self.store.leaf_id().map(str::to_string);

		let user_entry = MessageEntry::new(
			user_id.clone(),
			parent_id,
			&now_iso,
			SessionMessage::user(user_content, now_ms),
		);
		// Build the provider request before the journal gains this turn's user
		// entry: the typed rebuild must describe the conversation *before* the
		// prompt the loop is about to append, or every journaled turn replays it
		// twice. The entry still lands before the provider call for resume.
		let mut request = self.request(full_prompt.clone(), turn_parts.clone(), mode)?;
		if hidden_custom_type.is_some() {
			// Hidden goal continuations are not caller turns: the loop must not
			// journal the synthetic prompt as user input.
			request.continuation = true;
		}
		if self.store.enabled() {
			if let Some(custom_type) = hidden_custom_type {
				// Hidden continuation: never replayed as a user prompt, but it is
				// part of the branch context a resumed session rebuilds.
				// The continuation entries chain to the persisted `custom_message`
				// entry, never to the unpersisted `msg-...` id above.
				match self.store.append_custom_message(
					custom_type,
					&full_prompt,
					false,
					serde_json::Value::Null,
				) {
					Ok(id) => user_id = id,
					Err(err) => eprintln!("warning: {err}"),
				}
			} else if self.store.durable_boundary().is_none() {
				// The loop boundary writes the user message before its first
				// provider request; appending here would duplicate the row.
				if let Err(err) = user_entry.validate() {
					eprintln!("warning: {err}");
				} else if let Err(err) = self.store.append_message(&user_entry) {
					eprintln!("warning: {err}");
				}
			}
		}

		let in_memory_before = self.in_memory_messages.as_ref().map_or(0, Vec::len);

		let mut current_parent_id = Some(user_id);
		let mut tool_name_by_id: std::collections::HashMap<String, String> =
			std::collections::HashMap::new();
		let mut turn_tool_calls = 0usize;
		let turn_started_in_goal = self.goal.has_goal();

		if !self.store.enabled() {
			let user_message = runtime::user_message_from_parts(&full_prompt, &turn_parts)?;
			self
				.in_memory_messages
				.get_or_insert_with(Vec::new)
				.push(user_message);
		}
		request.cancellation_token = Some(cancel_token.clone());
		let turn_ack = pi_agent::TurnAck::new();
		request.turn_ack = Some(Arc::clone(&turn_ack));
		let _turn_ack_guard = TurnAckGuard(Arc::clone(&turn_ack));
		let started = std::time::Instant::now();
		// The runtime timer and this CLI's stream deadline share one start and
		// one session-wide remaining budget, recomputed at the actual boundary.
		request.turn_started = started;
		request.max_time = self
			.max_time
			.map(|budget| budget.saturating_sub(self.session_started.elapsed()));
		self.deadline = Deadline::new(request.max_time);
		let mut builder = if !turn_parts.is_empty() {
			TurnBuilder::new_with_parts(full_prompt, turn_parts)
		} else {
			TurnBuilder::new(full_prompt)
		};
		let mut stream = match self.runner.run(&request) {
			Ok(stream) => stream,
			Err(err) => {
				if let Some(messages) = self.in_memory_messages.as_mut() {
					messages.truncate(in_memory_before);
				}
				return Err(err);
			},
		};
		// The turn is now executing: pair this prompt with a possible abort.
		if let Some((prompt, parts)) = retry_capture {
			self.retry_prompt = Some(prompt);
			self.retry_parts = parts;
		}
		let mut reporter_failed = false;

		let session_config = &self.config;
		// Prewalk state is taken out of the session for the duration of the run
		// (the turn-end handler owns it), then restored below.
		let mut prewalk_state = std::mem::take(&mut self.prewalk);
		let mut prewalk_switch: Option<prewalk::AppliedSwitch> = None;
		let prewalk_catalog = Arc::clone(&self.catalog);
		let prewalk_api_key = self.api_key.clone();
		let prewalk_root_base_url = self.root_base_url.clone();
		let prewalk_model = self.model.clone();
		let prewalk_provider = self.provider.clone();
		let prewalk_thinking = self.thinking;
		let prewalk_cache_key = self.prompt_cache_key.clone();
		let prewalk_cache_inherited =
			self.prompt_cache_key_source == Some(PromptCacheKeySource::Inherited);
		let prewalk_todo_available =
			prewalk::todo_available(self.tools_enabled, self.config.tools.as_deref());
		// The downgrade effects touch `self`; the event closure only records it.
		let mut priority_downgraded = false;
		let plan_yolo_shared = self.plan_yolo.clone();
		let plan_yolo_tools_restore = self.plan_yolo_tools.clone();
		let plan_yolo_artifacts = self.plan_artifacts();
		let mut plan_yolo_switch: Option<(
			runtime::ModelSwitch,
			Option<Option<runtime::CliThinking>>,
			Option<String>,
		)> = None;
		let mut handle_event = |event: &agent::Event,
		                        store: &mut SessionStore,
		                        host: &CheckpointHost,
		                        ack: &Arc<pi_agent::TurnAck>,
		                        in_memory: &mut Option<Vec<pi_agent::Message>>,
		                        rewind_history: &mut Option<Vec<TurnRecord>>,
		                        parent: &mut Option<String>,
		                        tools: &mut std::collections::HashMap<String, String>,
		                        model_fallback: Option<&str>,
		                        provider_fallback: Option<&str>,
		                        prewalk_state: &mut prewalk::PrewalkState,
		                        prewalk_switch: &mut Option<prewalk::AppliedSwitch>,
		                        priority_downgraded: &mut bool|
		 -> Result<()> {
			match event {
				agent::Event::ToolStart { id, tool, .. } => {
					tools.insert(id.clone(), tool.clone());
				},
				agent::Event::UserSteer { parts } => {
					// `--no-session` keeps its own mirror; durable sessions already
					// persisted the message through the loop's turn boundary.
					if !store.enabled()
						&& let Some(messages) = in_memory.as_mut()
					{
						messages.push(pi_agent::Message::user_with_parts(parts.clone()));
					}
				},
				agent::Event::TurnEnd { message, tool_results, stop_reason, api, provider, model } => {
					let now_evt = std::time::SystemTime::now();
					let evt_iso = output::iso8601(now_evt);
					let evt_ms = now_evt
						.duration_since(std::time::UNIX_EPOCH)
						.unwrap_or_default()
						.as_millis() as u64;

					let mut parts = Vec::new();
					// Keep the streamed block order end to end: the persisted
					// content array is the same order the deltas indexed, and
					// signatures/redactions survive so a resume replays them.
					let mut has_tool_part = false;
					for part in &message.parts {
						// Assistant content never persisted images before; keep
						// that shape.
						let Some(part) = ContentPart::from_agent_part(part) else {
							continue;
						};
						has_tool_part |= part.kind == "toolCall";
						parts.push(part);
					}
					if parts.is_empty() && !message.content.is_empty() {
						parts.push(ContentPart::text(message.content.clone()));
					}
					// Only legacy/completion messages lack ToolCall parts; append
					// their execution projection at the end, never alongside
					// ordered blocks.
					if !has_tool_part {
						for tc in &message.tool_calls {
							parts.push(ContentPart::tool_call(
								tc.id.clone(),
								tc.name.clone(),
								tc.arguments.clone(),
							));
						}
					}
					let content = if parts.is_empty() {
						MessageContent::Text(String::new())
					} else {
						MessageContent::Parts(parts)
					};

					// The assembled message knows the route that actually served
					// it; the event/config values only cover adapters that omit it.
					let asst_api = message
						.api
						.clone()
						.or_else(|| api.clone())
						.or_else(|| {
							provider
								.as_deref()
								.or(provider_fallback)
								.and_then(|p| session_config.providers.get(p).and_then(|c| c.api.clone()))
						})
						.unwrap_or_default();
					let asst_provider = message
						.provider
						.clone()
						.or_else(|| provider.clone())
						.or_else(|| provider_fallback.map(str::to_string))
						.unwrap_or_default();
					let asst_model = message
						.model
						.clone()
						.or_else(|| model.clone())
						.or_else(|| model_fallback.map(str::to_string))
						.unwrap_or_default();

					let asst_id = format!("msg-{}", output::session_id());
					// The message's own terminal reason is authoritative; the
					// event string only covers adapters that do not report one.
					let canon_stop = message
						.stop_reason
						.map(pi_agent::StopReason::as_str)
						.unwrap_or_else(|| session::canonical_stop_reason(&stop_reason));
					let mut asst_msg = SessionMessage::assistant(
						content,
						asst_api,
						asst_provider,
						asst_model,
						session::reported_usage(message),
						canon_stop,
						evt_ms,
					);
					asst_msg.error_message = message
						.error_message
						.clone()
						.or_else(|| (canon_stop == "aborted").then(|| "Interrupted by user".to_string()));
					asst_msg.attribution = message.attribution.map(|value| value.as_str().to_string());
					asst_msg.disabled_features = message.disabled_features.clone();
					if message
						.disabled_features
						.as_deref()
						.is_some_and(|features| features.iter().any(|feature| feature == "priority"))
					{
						*priority_downgraded = true;
					}
					let asst_entry =
						MessageEntry::new(asst_id.clone(), parent.take(), &evt_iso, asst_msg);

					let mut turn_entries = vec![asst_entry];
					let mut prev_id = asst_id;

					for tr in tool_results {
						let res_id = format!("msg-{}", output::session_id());
						let tool_name = tools.get(&tr.tool_call_id).cloned().unwrap_or_default();
						let mut tool_msg = SessionMessage::tool_result(
							tr.tool_call_id.clone(),
							tool_name,
							MessageContent::Text(tr.content.clone()),
							tr.is_error,
							evt_ms,
						);
						if let Some(details) = &tr.details {
							tool_msg
								.extra
								.insert("details".to_string(), details.clone());
						}
						let tool_entry =
							MessageEntry::new(res_id.clone(), Some(prev_id.clone()), &evt_iso, tool_msg);
						turn_entries.push(tool_entry);
						prev_id = res_id;
					}

					let mut valid_turn_entries = Vec::new();
					for entry in turn_entries {
						if let Err(err) = entry.validate() {
							eprintln!("warning: {err}");
						} else {
							valid_turn_entries.push(entry);
						}
					}
					if !valid_turn_entries.is_empty() {
						if store.durable_boundary().is_some() {
							// Assistant and tool rows were written by the loop
							// boundary before the next effect/request. Rebuild the
							// view instead of writing a second journal copy.
							if let Err(err) = store.reload_from_durable() {
								eprintln!("warning: cannot reload durable session: {err}");
							}
						} else if let Err(err) = store.append_messages(&valid_turn_entries) {
							eprintln!("warning: {err}");
						}
					}
					// The journal leaf (a downgrade metadata entry included) is the
					// ancestry for the next assistant turn, so a tool continuation
					// cannot orphan the recorded reset; the non-persistent path keeps
					// the in-memory id chain.
					*parent = if store.enabled() {
						store.leaf_id().map(str::to_string).or(Some(prev_id))
					} else {
						Some(prev_id)
					};

					if !store.enabled()
						&& let Some(messages) = in_memory.as_mut()
					{
						messages.push(message.clone());
						for tr in tool_results {
							let name = tools
								.get(&tr.tool_call_id)
								.map(String::as_str)
								.unwrap_or("tool");
							messages.push(pi_agent::Message::tool_with_status(
								&tr.tool_call_id,
								name,
								&tr.content,
								tr.is_error,
							));
						}
					}

					// The loop waits for this reply before deciding to continue.
					let pending = ack.take();
					let turn_start = pending
						.as_ref()
						.map_or(0, |(request, _)| request.turn_start);
					let mut decision = pi_agent::TurnAckDecision::default();
					if store.enabled() {
						let persisted_tools = crate::session::select_current_turn_persisted_tools(
							store.messages(),
							tool_results,
						);
						let captured = host.note_persisted_tool_results(store, &persisted_tools);
						if let Err(err) = host.persist_active_reminder(store) {
							eprintln!("warning: {err}");
						}
						if captured {
							decision.warning = host.active_notice().map(str::to_string);
						}
						match host.apply_pending_rewind(store) {
							Ok(Some(applied)) => {
								// Same-batch checkpoint+rewind: the checkpoint is no
								// longer active, so its notice must not contradict the
								// retained report.
								decision.warning = None;
								let rebuilt = {
									// Debug-only fault injection: a production rebuild
									// cannot fail this way, because the typed request gate
									// rejects an unreplayable journal before the turn.
									#[cfg(debug_assertions)]
									if std::env::var_os("OMP_TEST_FAIL_REWIND_REBUILD").is_some() {
										Err("injected rewind rebuild failure".to_string())
									} else {
										CheckpointHost::context_messages(store)
									}
									#[cfg(not(debug_assertions))]
									CheckpointHost::context_messages(store)
								};
								match rebuilt {
									Ok(messages) => {
										if let Some(runner) = agent::runner() {
											let (id, file) = advisor_scope_for(store);
											runner.advisor_reset_boundary(
												id.as_deref(),
												file.as_deref(),
												&messages,
											);
										}
										decision.rewrite = Some(pi_agent::TurnRewrite::Replace(messages));
									},
									// The journal already moved to the rewound branch.
									// Cancel the provider loop *before* releasing the parked
									// ack, or it can observe the default decision and start
									// the next request; then fail the turn.
									Err(err) => {
										cancel_token.cancel();
										if let Some((_, reply)) = pending {
											let _ = reply.send(pi_agent::TurnAckDecision::default());
										}
										return Err(Error::new(format!(
											"cannot rebuild branch context after rewind: {err}"
										)));
									},
								}
								*rewind_history = Some(applied.history);
								*parent = store.leaf_id().map(str::to_string);
							},
							Ok(None) => {},
							Err(err) => eprintln!("warning: cannot apply rewind: {err}"),
						}
					} else {
						let captured =
							host.note_unpersisted_tool_results(tool_results, tools, turn_start);
						if let Some(rewind) = host.apply_pending_rewind_in_memory() {
							decision.rewrite = match in_memory.as_mut() {
								Some(messages) => {
									// The mirror is the uncompacted branch; replay it
									// wholesale so the current run does not depend on
									// the checkpoint result surviving compaction.
									aragent::session_checkpoint::apply_in_memory_rewind(messages, &rewind);
									if let Some(runner) = agent::runner() {
										let (id, file) = advisor_scope_for(store);
										runner.advisor_reset_boundary(
											id.as_deref(),
											file.as_deref(),
											messages,
										);
									}
									Some(pi_agent::TurnRewrite::Replace(messages.clone()))
								},
								None => {
									if let Some(runner) = agent::runner() {
										let (id, file) = advisor_scope_for(store);
										runner.advisor_reset_boundary(id.as_deref(), file.as_deref(), &[]);
									}
									Some(pi_agent::TurnRewrite::InMemory(rewind))
								},
							};
						} else if captured {
							decision.warning = host.active_notice().map(str::to_string);
						}
					}
					if host.needs_rewind_before_yield() && message.tool_calls.is_empty() {
						if let Some(warning) = host.controller().yield_warning() {
							decision.continue_turn = true;
							decision.warning = Some(warning.to_string());
						}
					}
					if !store.enabled()
						&& let Some(warning) = decision.warning.as_deref().filter(|w| !w.is_empty())
						&& let Some(messages) = in_memory.as_mut()
					{
						messages.push(pi_agent::Message::system(warning));
					}

					// Prewalk: advance the one-way switch at this settled boundary.
					// A terminal provider turn (error/aborted) never starts another
					// request, so it must not swap the provider or inject guidance.
					let terminal = matches!(
						message.stop_reason,
						Some(pi_agent::StopReason::Error | pi_agent::StopReason::Aborted)
					);
					if !terminal && let Some(arm) = prewalk_state.target().cloned() {
						let noop = prewalk::would_be_noop(
							&prewalk_catalog,
							&arm.target,
							arm.thinking,
							prewalk_provider.as_deref(),
							prewalk_model.as_deref(),
							prewalk_thinking,
						);
						// TS `isPrewalkImplementationAction` keys on the
						// tool/typed tier only; a failed edit/write still counts.
						let action_tool = tool_results.iter().find_map(|result| {
							let name = tools.get(&result.tool_call_id).map(String::as_str)?;
							prewalk::is_implementation_action(name, result.details.as_ref())
								.then_some(name)
						});
						let todo_succeeded = tool_results.iter().any(|result| {
							!result.is_error
								&& tools.get(&result.tool_call_id).map(String::as_str) == Some("todo")
						});
						let boundary = prewalk::TurnBoundary {
							has_tool_results: !tool_results.is_empty(),
							todo_succeeded,
							action: action_tool,
							todo_available: prewalk_todo_available,
							noop,
						};
						let action = prewalk_state.advance(&boundary);
						for notice in &action.notices {
							eprintln!("{notice}");
						}
						if action.scrub_plan {
							decision.scrub_custom_type = Some(prewalk::PREWALK_PLAN_TYPE.to_string());
						}
						let mut guidance = action.guidance;
						if let Some(target) = action.switch {
							// A root credential follows a switch only to the same
							// provider **and** the same effective endpoint. Target
							// models may override `baseUrl`, so a provider id match
							// alone would leak the root secret to another origin.
							let target_endpoint = runtime::effective_endpoint(
								&prewalk_catalog,
								session_config,
								&target.provider,
								&target.model,
							)
							.ok();
							let reuses_root = prewalk_provider.as_deref()
								== Some(target.provider.as_str())
								&& target_endpoint.is_some()
								&& target_endpoint.as_deref() == prewalk_root_base_url.as_deref();
							let api_key = if reuses_root {
								prewalk_api_key.clone()
							} else {
								session_config.resolve_api_key(&target.provider)
							};
							let target_auth = reuses_root
								|| api_key.as_deref().is_some_and(|key| !key.trim().is_empty())
								|| runtime::provider_has_configured_auth(
									&prewalk_catalog,
									session_config,
									&target.provider,
									None,
								);
							if !target_auth {
								// The root key was not copied across origins and no
								// independent target credential exists: disarm
								// loudly instead of calling the endpoint unauthenticated.
								eprintln!(
									"warning: prewalk switch skipped — no independent credential for {}/{}",
									target.provider, target.model
								);
								guidance.clear();
							} else {
								// Explicit suffix wins; otherwise apply the target's
								// declared default clamped through the same resolver.
								let switch_thinking = action.switch_thinking.map(Some).or_else(|| {
									match runtime::model_default_thinking(
										&prewalk_catalog,
										&target.provider,
										&target.model,
									) {
										runtime::DefaultThinking::Unspecified => None,
										runtime::DefaultThinking::Resolved(level) => Some(level),
									}
								});
								let mut switch_target = target.clone();
								if switch_target.effort.is_none()
									&& let Some(Some(runtime::CliThinking::Effort(effort))) = switch_thinking
								{
									switch_target.effort = Some(effort.to_string());
								}
								let cache_key = if prewalk_cache_inherited {
									None
								} else {
									prewalk_cache_key.clone()
								};
								match runtime::build_switch_provider_with_cwd(
									&prewalk_catalog,
									session_config,
									&switch_target,
									api_key.clone(),
									// Provider session belongs to the previous route.
									None,
									cache_key,
									&store.service_tier_by_family(),
									Some(&self.cwd),
								) {
									Ok(provider) => {
										// Ephemeral role: resume/fork fall back to the
										// configured default instead of the fast model.
										if store.enabled() {
											match store.append_model_change(
												&format!("{}/{}", target.provider, target.model),
												"fallback",
											) {
												Ok(id) => *parent = Some(id),
												Err(err) => eprintln!(
													"warning: cannot record prewalk model change: {err}"
												),
											}
										}
										for (custom_type, content) in &action.journal {
											if store.enabled() {
												match store.append_custom_message(
													custom_type,
													content,
													false,
													serde_json::Value::Null,
												) {
													Ok(id) => *parent = Some(id),
													Err(err) => eprintln!("warning: {err}"),
												}
											} else if let Some(messages) = in_memory.as_mut() {
												messages
													.push(pi_agent::Message::guidance(*custom_type, *content));
											}
										}
										decision.provider = Some(provider);
										decision.context_limit = Some(
											prewalk_catalog
												.context_window(&target.provider, &target.model)
												.unwrap_or(runtime::DEFAULT_CONTEXT_LIMIT),
										);
										*prewalk_switch = Some(prewalk::AppliedSwitch {
											target: switch_target,
											thinking: switch_thinking,
											api_key,
										});
										decision.continue_turn |= action.continue_turn;
										decision.guidance = guidance;
									},
									Err(err) => {
										// Startup already resolved this target; a setup
										// failure here must not silently claim a switch.
										eprintln!("warning: prewalk switch failed — {err}");
										guidance.clear();
									},
								}
							}
						} else {
							for (custom_type, content) in &action.journal {
								if store.enabled() {
									match store.append_custom_message(
										custom_type,
										content,
										false,
										serde_json::Value::Null,
									) {
										Ok(id) => *parent = Some(id),
										Err(err) => eprintln!("warning: {err}"),
									}
								} else if let Some(messages) = in_memory.as_mut() {
									messages.push(pi_agent::Message::guidance(*custom_type, *content));
								}
							}
							decision.continue_turn |= action.continue_turn;
							decision.guidance = guidance;
						}
					}

					if terminal {
						if let Some(shared) = plan_yolo_shared.as_ref() {
							shared.cancel_pending();
						}
					} else if let Some(shared) = plan_yolo_shared.clone()
						&& shared.has_pending()
					{
						let committed =
							shared.commit_pending(plan_yolo_artifacts.as_deref(), |pending| {
								let target = pending.target().clone();
								let switch_thinking = pending.thinking().map(Some).or_else(|| {
									match runtime::model_default_thinking(
										&prewalk_catalog,
										&target.provider,
										&target.model,
									) {
										runtime::DefaultThinking::Unspecified => None,
										runtime::DefaultThinking::Resolved(level) => Some(level),
									}
								});
								let mut switch_target = target.clone();
								if switch_target.effort.is_none()
									&& let Some(Some(runtime::CliThinking::Effort(effort))) = switch_thinking
								{
									switch_target.effort = Some(effort.to_string());
								}
								let target_endpoint = runtime::effective_endpoint(
									&prewalk_catalog,
									session_config,
									&target.provider,
									&target.model,
								)
								.ok();
								let reuses_root = prewalk_provider.as_deref()
									== Some(target.provider.as_str())
									&& target_endpoint.is_some()
									&& target_endpoint.as_deref() == prewalk_root_base_url.as_deref();
								let api_key = if reuses_root {
									prewalk_api_key.clone()
								} else {
									session_config.resolve_api_key(&target.provider)
								};
								let stored_auth = reuses_root
									|| api_key.as_deref().is_some_and(|key| !key.trim().is_empty())
									|| runtime::provider_has_configured_auth(
										&prewalk_catalog,
										session_config,
										&target.provider,
										None,
									);
								if !stored_auth {
									return Err(format!(
										"no independent credential for {}/{}",
										target.provider, target.model
									));
								}
								let cache_key = if prewalk_cache_inherited {
									None
								} else {
									prewalk_cache_key.clone()
								};
								let provider = runtime::build_switch_provider_with_cwd(
									&prewalk_catalog,
									session_config,
									&switch_target,
									api_key.clone(),
									None,
									cache_key,
									&store.service_tier_by_family(),
									Some(&self.cwd),
								)?;
								Ok((provider, switch_target, switch_thinking, api_key))
							});
						match committed {
							Ok((commit, (provider, target, switch_thinking, api_key))) => {
								if store.enabled() {
									match store.append_model_change(
										&format!("{}/{}", target.provider, target.model),
										"fallback",
									) {
										Ok(id) => *parent = Some(id),
										Err(err) => {
											eprintln!("warning: cannot record plan-yolo model change: {err}")
										},
									}
								}
								decision.provider = Some(provider);
								decision.context_limit = Some(
									prewalk_catalog
										.context_window(&target.provider, &target.model)
										.unwrap_or(runtime::DEFAULT_CONTEXT_LIMIT),
								);
								decision.guidance.push(pi_agent::Message::guidance(
									plan_yolo::PLAN_YOLO_HANDOFF_TYPE,
									commit.handoff,
								));
								decision.continue_turn = true;
								decision.tool_selection = plan_yolo_tools_restore
									.as_ref()
									.map(|tools| pi_agent::TurnToolSelection::Hide(tools.hidden_by_plan()));
								eprintln!("{}", commit.notice);
								plan_yolo_switch = Some((target, switch_thinking, api_key));
							},
							Err(err) => {
								let message = format!("plan-yolo switch failed — {err}");
								if store.enabled()
									&& let Err(append) = store.append_plan_yolo_switch_failure(&message)
								{
									eprintln!("warning: cannot record plan-yolo switch failure: {append}");
								}
								return Err(Error::new(message));
							},
						}
					}

					if let Some((_, reply)) = pending {
						let _ = reply.send(decision);
					}
				},
				_ => {},
			}
			Ok(())
		};

		let model_opt = self.model.clone();
		let provider_opt = self.provider.clone();
		let mut rewind_history: Option<Vec<TurnRecord>> = None;
		let drive_result = deadline::drive(
			&mut stream,
			self.deadline,
			|| started.elapsed(),
			|event| {
				builder.observe(event);
				if matches!(event, agent::Event::ToolEnd { .. }) {
					turn_tool_calls += 1;
				}
				handle_event(
					event,
					&mut self.store,
					&self.checkpoint_host,
					&turn_ack,
					&mut self.in_memory_messages,
					&mut rewind_history,
					&mut current_parent_id,
					&mut tool_name_by_id,
					model_opt.as_deref(),
					provider_opt.as_deref(),
					&mut prewalk_state,
					&mut prewalk_switch,
					&mut priority_downgraded,
				)?;
				// A goal tool transition queued during this event lands before the
				// turn-end entries, like TS `appendModeChange` during execution.
				apply_goal_intents(&mut self.store, &self.goal);
				if let Err(err) = reporter.event(event) {
					reporter_failed = true;
					return Err(err);
				}
				// Advice cards reach the host through the session-scoped sink;
				// persist/render them at this boundary so they cannot be lost
				// between turns or after the stream drops.
				while let Ok((content, details)) = self.advisor_cards_rx.try_recv() {
					if let Err(err) = persist_advisor_card(&mut self.store, reporter, &content, &details)
					{
						reporter_failed = true;
						return Err(err);
					}
				}
				Ok(())
			},
		);

		let mut drain_durable_unknown = false;
		if drive_result.is_err() {
			cancel_token.cancel();
			if let Some(shared) = self.plan_yolo.as_ref() {
				shared.cancel_pending();
			}
			for event in stream {
				match event {
					Ok(event) => {
						builder.observe(&event);
						let _ = handle_event(
							&event,
							&mut self.store,
							&self.checkpoint_host,
							&turn_ack,
							&mut self.in_memory_messages,
							&mut rewind_history,
							&mut current_parent_id,
							&mut tool_name_by_id,
							model_opt.as_deref(),
							provider_opt.as_deref(),
							&mut prewalk_state,
							&mut prewalk_switch,
							&mut priority_downgraded,
						);
						if !reporter_failed {
							let _ = reporter.event(&event);
						}
						while let Ok((content, details)) = self.advisor_cards_rx.try_recv() {
							if persist_advisor_card(&mut self.store, reporter, &content, &details).is_err()
							{
								reporter_failed = true;
							}
						}
					},
					// The error that ended the turn may surface here instead of
					// `drive_result`; preserve a durable unknown outcome so the
					// retry gate stays closed.
					Err(drain_err) => {
						drain_durable_unknown =
							drain_durable_unknown || is_durable_unknown_outcome(&drain_err);
					},
				}
			}
			// A failed turn can still journal accepted steering (the loop writes
			// it before surfacing the interrupt) without a `TurnEnd` boundary.
			// Rebuild the host view here so the next prompt is built from the
			// durable branch instead of this turn's stale mirror.
			if self.store.durable_boundary().is_some()
				&& let Err(err) = self.store.reload_from_durable()
			{
				eprintln!("warning: cannot reload durable session: {err}");
			}
		}
		drop(handle_event);
		self.turn_tool_calls = turn_tool_calls;
		self.turn_started_in_goal = turn_started_in_goal;
		if priority_downgraded
			&& self
				.service_tier_by_family
				.get("anthropic")
				.map(String::as_str)
				== Some("priority")
		{
			// One authoritative update after the turn: the journal entry appended
			// here becomes the branch leaf, so the next assistant (tool
			// continuation or resume) stays downgraded.
			self.service_tier_by_family.remove("anthropic");
			self.service_tier_recorded = true;
			if self.store.enabled()
				&& let Err(err) = self
					.store
					.append_service_tier_change(&self.service_tier_by_family)
			{
				eprintln!("warning: cannot record service tier change: {err}");
			}
			eprintln!(
				"warning: Priority/fast mode rejected for this model; retried without it. Fast mode is now off."
			);
		}
		self.prewalk = prewalk_state;
		// A switch applied mid-turn reaches later prompts through the session
		// fields; the journal already carries the ephemeral `fallback` role.
		if let Some(applied) = prewalk_switch.take() {
			self.provider = Some(applied.target.provider);
			self.model = Some(applied.target.model);
			if let Some(level) = applied.thinking {
				self.thinking = level;
			}
			self.api_key = applied.api_key;
			self.root_base_url = self
				.provider
				.as_deref()
				.zip(self.model.as_deref())
				.and_then(|(provider, model)| {
					runtime::effective_endpoint(&self.catalog, &self.config, provider, model).ok()
				});
			// The sticky provider session and an inherited cache key belonged to
			// the previous route (TS `setModelWithProviderSessionReset`).
			self.provider_session_id = None;
			invalidate_inherited_cache_key(
				&mut self.prompt_cache_key,
				&mut self.prompt_cache_key_source,
			);
		}
		if let Some((target, thinking, api_key)) = plan_yolo_switch.take() {
			self.provider = Some(target.provider);
			self.model = Some(target.model);
			self.api_key = api_key;
			if let Some(level) = thinking {
				self.thinking = level;
			}
			self.provider_session_id = None;
			invalidate_inherited_cache_key(
				&mut self.prompt_cache_key,
				&mut self.prompt_cache_key_source,
			);
			self.root_base_url = self
				.provider
				.as_deref()
				.zip(self.model.as_deref())
				.and_then(|(provider, model)| {
					runtime::effective_endpoint(&self.catalog, &self.config, provider, model).ok()
				});
			self.config.tools = plan_yolo_tools_restore.and_then(|tools| tools.restore());
			self.plan_yolo_tools = None;
		}
		// Drain the final goal writes (agent-end flush, interrupt pause) and, if
		// the goal tool completed this goal, write `none` + the terminal metric.
		self.finish_goal_turn();

		let mut record = builder.finish();
		if let Err(err) = drive_result {
			// Every failed surfacing is a manual-retry target. The typed
			// `AgentError` is preserved by the runner, so a durable write whose
			// commit state is unknown can force the confirmation gate.
			record.stop_reason = "aborted".to_string();
			self.last_turn_interrupted = true;
			// Sticky across failures: a later plain timeout on a retry must not
			// erase an earlier durable unknown-outcome. Only a clean completion
			// clears it.
			self.last_turn_durable_unknown |=
				drain_durable_unknown || is_durable_unknown_outcome(&err);
			self.checkpoint_host.abandon_in_memory_rewind();
			if let Some(messages) = self.in_memory_messages.as_mut() {
				messages.truncate(in_memory_before);
			}
			if let Some(history) = rewind_history.take() {
				self.history = history;
			}
			self.history.push(record);
			// Refresh the display-only fragment: an aborted stream may have left
			// a fresh one. Storage failures propagate: hiding them would desync
			// the banner from the store.
			self.interrupted_fragment = self
				.store
				.recovered_partial_text()
				.map_err(|error| Error::with_source("cannot read recovered stream draft", error))?;
			let warning = self.current_interruption_warning(false);
			self.interruption_warning = Some(warning);
			return Err(err);
		}
		let rewound = self.checkpoint_host.finish_in_memory_rewind();
		if let Some(history) = rewind_history.take() {
			self.history = history;
		} else if !rewound {
			self.history.push(record);
		}
		// The completed turn persisted; its append cleared the draft. Refresh
		// so a stale banner never outlives finalization.
		self.interrupted_fragment = self
			.store
			.recovered_partial_text()
			.map_err(|error| Error::with_source("cannot read recovered stream draft", error))?;
		// The trusted interruption warning rode exactly this turn; a clean
		// completion ends it. Earlier unresolved intents still gate the next
		// `/retry` from the store itself.
		self.interruption_warning = None;
		self.last_turn_interrupted = false;
		self.last_turn_durable_unknown = false;
		Ok(())
	}
}

/// TS `maybeAutoChdir`: a launch from `$HOME` moves to the first existing
/// candidate (`$HOME/tmp`, `/tmp`, `/var/tmp`, else the OS temp dir). An
/// explicit `--cwd` or `--allow-home` opts out. This changes the process cwd
/// only; it grants no permission and does not confine any path.
fn maybe_auto_chdir(cli: &Cli) {
	if cli.allow_home || cli.cwd.is_some() {
		return;
	}
	let Some(home) = dirs::home_dir() else {
		return;
	};
	let Ok(cwd) = std::env::current_dir() else {
		return;
	};
	let comparable =
		|path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
	if comparable(&cwd) != comparable(&home) {
		return;
	}
	for candidate in [home.join("tmp"), PathBuf::from("/tmp"), PathBuf::from("/var/tmp")] {
		if candidate.is_dir() && std::env::set_current_dir(&candidate).is_ok() {
			return;
		}
	}
	let fallback = std::env::temp_dir();
	if comparable(&fallback) != comparable(&cwd) && fallback.is_dir() {
		let _ = std::env::set_current_dir(fallback);
	}
}

/// Thinking levels accepted as a `--models` suffix (TS `parseThinkingSuffix`
/// plus the `auto` sentinel coerced by the scope resolver).
const MODEL_THINKING_SUFFIXES: [&str; 8] =
	["off", "minimal", "low", "medium", "high", "xhigh", "max", "auto"];

fn split_model_thinking_suffix(pattern: &str) -> (&str, Option<&str>) {
	match pattern.rsplit_once(':') {
		Some((base, level)) if MODEL_THINKING_SUFFIXES.contains(&level) => (base, Some(level)),
		_ => (pattern, None),
	}
}

/// First concrete model matched by an explicit `--models` scope, in pattern
/// order and then catalog order (TS `resolveModelScope`). Glob patterns match
/// `provider/id` or the bare id case-insensitively; non-glob patterns match
/// exactly, then by case-insensitive substring (TS fuzzy selector). The
/// returned thinking level is the `:level` suffix carried by the winning
/// pattern (TS scoped-model thinking, `main.ts` initialThinking).
fn first_scoped_model(patterns: &[String], catalog: &Catalog) -> Option<(String, Option<String>)> {
	for pattern in patterns {
		let raw = pattern.trim();
		if raw.is_empty() {
			continue;
		}
		let (stripped, suffix) = split_model_thinking_suffix(raw);
		let suffix = suffix.map(str::to_string);
		if raw.contains('*') || raw.contains('?') || raw.contains('[') {
			let Ok(glob) = globset::GlobBuilder::new(stripped)
				.case_insensitive(true)
				.literal_separator(true)
				.build()
			else {
				continue;
			};
			let matcher = glob.compile_matcher();
			if let Some(model) =
				find_in_catalog(catalog, |full, id| matcher.is_match(full) || matcher.is_match(id))
			{
				return Some((model, suffix));
			}
			continue;
		}
		// A literal id ending in `:level` keeps priority over suffix parsing.
		if let Some(model) = find_in_catalog(catalog, |full, id| {
			full.eq_ignore_ascii_case(raw) || id.eq_ignore_ascii_case(raw)
		}) {
			return Some((model, None));
		}
		if stripped == raw {
			let needle = raw.to_lowercase();
			if let Some(model) = find_in_catalog(catalog, |_, id| id.to_lowercase().contains(&needle))
			{
				return Some((model, None));
			}
			continue;
		}
		if let Some(model) = find_in_catalog(catalog, |full, id| {
			full.eq_ignore_ascii_case(stripped) || id.eq_ignore_ascii_case(stripped)
		}) {
			return Some((model, suffix));
		}
		let needle = stripped.to_lowercase();
		if let Some(model) = find_in_catalog(catalog, |_, id| id.to_lowercase().contains(&needle)) {
			return Some((model, suffix));
		}
	}
	None
}

fn find_in_catalog(
	catalog: &Catalog,
	mut matches: impl FnMut(&str, &str) -> bool,
) -> Option<String> {
	for (provider, models) in &catalog.providers {
		for id in models.keys() {
			let full = format!("{provider}/{id}");
			if matches(&full, id) {
				return Some(full);
			}
		}
	}
	None
}

fn resolve_cwd(cli_cwd: Option<PathBuf>, config_cwd: Option<PathBuf>) -> Result<PathBuf> {
	let base = std::env::current_dir()?;
	let Some(path) = cli_cwd.or(config_cwd) else {
		return Ok(base);
	};
	let path = dirs::absolute(&base, &path);
	std::fs::canonicalize(&path)
		.map_err(|err| Error::with_source(format!("cwd {} is not accessible", path.display()), err))
}

#[cfg(unix)]
fn open_file_safe(path: &Path) -> std::io::Result<std::fs::File> {
	use std::os::unix::fs::OpenOptionsExt;
	#[cfg(all(
		unix,
		not(any(
			target_os = "macos",
			target_os = "ios",
			target_os = "freebsd",
			target_os = "netbsd",
			target_os = "openbsd",
			target_os = "dragonfly"
		))
	))]
	const O_NONBLOCK: i32 = 0o4000;
	#[cfg(any(
		target_os = "macos",
		target_os = "ios",
		target_os = "freebsd",
		target_os = "netbsd",
		target_os = "openbsd",
		target_os = "dragonfly"
	))]
	const O_NONBLOCK: i32 = 0x0004;

	let mut options = std::fs::OpenOptions::new();
	options.read(true);
	options.custom_flags(O_NONBLOCK);
	options.open(path)
}

#[cfg(not(unix))]
fn open_file_safe(path: &Path) -> std::io::Result<std::fs::File> {
	std::fs::File::open(path)
}

// Mirrors TS `readPipedInput` (packages/coding-agent/src/main.ts:199-217): the read is
// unbounded — a timer that stops early would silently drop input — but the wait must be
// audible, so say what we are blocked on once per silent interval.
const STDIN_WAIT_NOTICE_MS: std::os::raw::c_int = 1_000;
const STDIN_WAIT_NOTICE_REPEAT_MS: i32 = 10_000;

#[cfg(unix)]
fn poll_stdin(timeout_ms: std::os::raw::c_int) -> std::io::Result<bool> {
	#[repr(C)]
	struct PollFd {
		fd: std::os::raw::c_int,
		events: std::os::raw::c_short,
		revents: std::os::raw::c_short,
	}
	// `read` can proceed on any of these: a hangup means the writer closed (read yields 0/EOF),
	// an error surfaces through `read` itself. Treating only POLLIN as ready would spin forever
	// on an EOF'd pipe, where Linux reports POLLHUP and no POLLIN.
	const READY: std::os::raw::c_short = 0x0001 | 0x0008 | 0x0010 | 0x0020; // POLLIN|POLLERR|POLLHUP|POLLNVAL
	const EINTR: i32 = 4;
	unsafe extern "C" {
		fn poll(
			fds: *mut PollFd,
			nfds: usize,
			timeout_ms: std::os::raw::c_int,
		) -> std::os::raw::c_int;
	}
	let mut pfd = PollFd { fd: 0, events: 0x0001, revents: 0 };
	loop {
		let ret = unsafe { poll(&mut pfd, 1, timeout_ms) };
		if ret == 0 {
			return Ok(false);
		}
		if ret > 0 {
			return Ok((pfd.revents & READY) != 0);
		}
		// Interrupted by a signal: retry. Anything else must surface, not masquerade as a timeout.
		let err = std::io::Error::last_os_error();
		if err.raw_os_error() != Some(EINTR) {
			return Err(err);
		}
		pfd.revents = 0;
	}
}

/// Reads stdin to EOF, printing the wait notice while a pipe stays silent.
#[cfg(unix)]
fn read_stdin_to_eof() -> std::io::Result<Vec<u8>> {
	let mut bytes = Vec::new();
	let mut buf = [0u8; 8192];
	let mut silent_ms: i32 = 0;
	loop {
		if !poll_stdin(STDIN_WAIT_NOTICE_MS)? {
			silent_ms = silent_ms.saturating_add(STDIN_WAIT_NOTICE_MS);
			if silent_ms == STDIN_WAIT_NOTICE_MS || silent_ms % STDIN_WAIT_NOTICE_REPEAT_MS == 0 {
				eprintln!("Reading prompt from piped stdin (waiting for EOF; ctrl+c to abort)…");
			}
			continue;
		}
		silent_ms = 0;
		match io::stdin().read(&mut buf) {
			Ok(0) => break,
			Ok(n) => bytes.extend_from_slice(&buf[..n]),
			Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
			Err(err) => return Err(err),
		}
	}
	Ok(bytes)
}

#[cfg(not(unix))]
fn read_stdin_to_eof() -> std::io::Result<Vec<u8>> {
	let mut bytes = Vec::new();
	io::stdin().read_to_end(&mut bytes)?;
	Ok(bytes)
}

fn read_piped_stdin() -> std::io::Result<Option<String>> {
	if io::stdin().is_terminal() {
		return Ok(None);
	}
	let bytes = read_stdin_to_eof()?;
	let text = String::from_utf8(bytes)
		.map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
	if text.trim().is_empty() {
		Ok(None)
	} else {
		Ok(Some(text))
	}
}

#[derive(Debug, Default, Clone)]
struct ProcessedCliFiles {
	text: String,
	images: Vec<ContentPart>,
}

fn process_cli_file_args(
	file_args: &[String],
	cwd: &Path,
) -> std::result::Result<ProcessedCliFiles, CliError> {
	let mut text = String::new();
	let mut images = Vec::new();
	for file_arg in file_args {
		let resolved = file_mentions::resolve_path(file_arg, cwd);
		let abs_path = dirs::absolute(cwd, &resolved);

		if abs_path.is_dir() {
			let listing = file_mentions::build_directory_listing(&abs_path).map_err(|err| {
				CliError::fail(format!("Error: Could not read directory {}: {err}", abs_path.display()))
			})?;
			text.push_str(&format!(
				"<file name=\"{}\">\n{}\n</file>\n",
				file_mentions::escape_xml_attr(&abs_path.display().to_string()),
				listing.output
			));
			continue;
		}

		let mut file = match open_file_safe(&abs_path) {
			Ok(f) => f,
			Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
				return Err(CliError::fail(format!("Error: File not found: {}", abs_path.display())));
			},
			Err(err) => {
				return Err(CliError::fail(format!(
					"Error: Could not read file {}: {err}",
					abs_path.display()
				)));
			},
		};

		let opened_meta = match file.metadata() {
			Ok(m) => m,
			Err(err) => {
				return Err(CliError::fail(format!(
					"Error: Could not read file {}: {err}",
					abs_path.display()
				)));
			},
		};

		if !opened_meta.is_file() {
			return Err(CliError::fail(format!(
				"Error: Could not read file {}: not a regular file",
				abs_path.display()
			)));
		}

		if opened_meta.len() == 0 {
			continue;
		}

		let mut header = [0u8; 512];
		let mut n = 0;
		while n < header.len() {
			match file.read(&mut header[n..]) {
				Ok(0) => break,
				Ok(bytes_read) => n += bytes_read,
				Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
				Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
				Err(err) => {
					return Err(CliError::fail(format!(
						"Error: Could not read file {}: {err}",
						abs_path.display()
					)));
				},
			}
		}

		let detected_image_mime = file_mentions::detect_image_mime(&header[..n]);
		let initial_buf = header[..n].to_vec();

		if let Some(mime) = detected_image_mime {
			let max_bytes = file_mentions::MAX_AUTO_READ_IMAGE_BYTES;
			let bytes = match file_mentions::read_bounded(&mut file, initial_buf, max_bytes) {
				Ok(b) => b,
				Err(file_mentions::BoundedReadError::TooLarge { actual_read }) => {
					let disk_size = file.metadata().map(|m| m.len()).unwrap_or(0);
					let reported_size = if disk_size > max_bytes {
						disk_size
					} else {
						actual_read
					};
					eprintln!(
						"Warning: Skipping file contents (too large: {}): {}",
						file_mentions::format_bytes(reported_size),
						abs_path.display()
					);
					text.push_str(&format!(
						"<file name=\"{}\">(skipped: too large, {})</file>\n",
						file_mentions::escape_xml_attr(&abs_path.display().to_string()),
						file_mentions::format_bytes(reported_size)
					));
					continue;
				},
				Err(file_mentions::BoundedReadError::Io(err)) => {
					return Err(CliError::fail(format!(
						"Error: Could not read file {}: {err:?}",
						abs_path.display()
					)));
				},
			};

			let b64 = file_mentions::base64_encode(&bytes);
			text.push_str(&format!(
				"<file name=\"{}\"></file>\n",
				file_mentions::escape_xml_attr(&abs_path.display().to_string())
			));
			images.push(ContentPart::image(b64, mime));
		} else {
			let max_bytes = file_mentions::MAX_AUTO_READ_TEXT_BYTES;
			let bytes = match file_mentions::read_bounded(&mut file, initial_buf, max_bytes) {
				Ok(b) => b,
				Err(file_mentions::BoundedReadError::TooLarge { actual_read }) => {
					let disk_size = file.metadata().map(|m| m.len()).unwrap_or(0);
					let reported_size = if disk_size > max_bytes {
						disk_size
					} else {
						actual_read
					};
					eprintln!(
						"Warning: Skipping file contents (too large: {}): {}",
						file_mentions::format_bytes(reported_size),
						abs_path.display()
					);
					text.push_str(&format!(
						"<file name=\"{}\">(skipped: too large, {})</file>\n",
						file_mentions::escape_xml_attr(&abs_path.display().to_string()),
						file_mentions::format_bytes(reported_size)
					));
					continue;
				},
				Err(file_mentions::BoundedReadError::Io(err)) => {
					return Err(CliError::fail(format!(
						"Error: Could not read file {}: {err:?}",
						abs_path.display()
					)));
				},
			};

			let content = String::from_utf8_lossy(&bytes);
			text.push_str(&format!(
				"<file name=\"{}\">\n{content}\n</file>\n",
				file_mentions::escape_xml_attr(&abs_path.display().to_string())
			));
		}
	}
	Ok(ProcessedCliFiles { text, images })
}

/// Headless `arag search`/`arag q`: invoke `WebSearchTool` with host searxng config.
fn run_search_command(
	query: &str,
	recency: Option<&str>,
	limit: Option<u32>,
	config: &Config,
	cwd: &Path,
	out: &mut dyn Write,
) -> std::result::Result<(), CliError> {
	let query = query.trim();
	if query.is_empty() {
		return Err(CliError::fail("Error: Query is required"));
	}
	use pi_agent::Tool as _;
	use serde_json::json;
	let env: std::collections::HashMap<String, String> =
		pi_agent::state::utf8_env_vars().into_iter().collect();
	let tool = pi_agent::tools::WebSearchTool::new(config.searxng.clone().with_env_overrides(&env));
	let mut args = json!({ "query": query });
	if let Some(recency) = recency {
		args["recency"] = json!(recency);
	}
	if let Some(limit) = limit {
		args["limit"] = json!(limit);
	}
	let runtime = tokio::runtime::Builder::new_current_thread()
		.enable_all()
		.build()
		.map_err(|err| CliError::fail(format!("Failed to start runtime: {err}")))?;
	let ctx = pi_agent::AgentContext::new(cwd.to_path_buf());
	let result = runtime
		.block_on(tool.execute(&args, &ctx))
		.map_err(|err| CliError::fail(format!("Error: {err}")))?;
	if result.is_error {
		return Err(CliError::fail(format!("Error: {}", result.content)));
	}
	out.write_all(result.content.as_bytes())
		.map_err(|err| CliError::fail(err.to_string()))?;
	if !result.content.is_empty() && !result.content.ends_with('\n') {
		out.write_all(b"\n")
			.map_err(|err| CliError::fail(err.to_string()))?;
	}
	out.flush().map_err(|err| CliError::fail(err.to_string()))?;
	Ok(())
}

/// Headless `arag export`: render HTML/Markdown or serialize a JSON bundle.
fn run_export_command(
	session: Option<&str>,
	output: Option<&Path>,
	format: ExportFormat,
	cwd: &Path,
	session_dir: Option<&Path>,
) -> std::result::Result<Option<PathBuf>, CliError> {
	let Some(session) = session.map(str::trim).filter(|s| !s.is_empty()) else {
		return Err(CliError::usage(
			"Usage: arag export <session.jsonl|id> [--format html|json|md] [--output <path|->]\n\
			 Exports a session without starting a live session.",
		));
	};
	let session_path =
		if session.contains('/') || session.contains('\\') || session.ends_with(".jsonl") {
			let path = dirs::absolute(cwd, Path::new(session));
			if !path.is_file() {
				// A durable session's path is an identity, not a JSONL file. Accept
				// it when the SQLite row exists in the same directory.
				let durable = path
					.extension()
					.and_then(|extension| (extension == "jsonl").then_some(()))
					.and_then(|()| path.parent())
					.zip(
						path
							.file_stem()
							.and_then(|stem| stem.to_str())
							.map(str::to_string),
					)
					.is_some_and(|(parent, id)| {
						aragent::durable_session::session_exists(
							&aragent::durable_session::database_path(parent),
							&id,
						)
						.unwrap_or(false)
					});
				if !durable {
					return Err(CliError::fail(format!("File not found: {session}")));
				}
			}
			path
		} else {
			match session::resolve_resumable_session(session, cwd, session_dir, true) {
				Ok(Some(path)) => path,
				_ => {
					return Err(CliError::fail(format!(
						"Session \"{session}\" not found.\nPass a session JSONL path or id."
					)));
				},
			}
		};
	let dir = session_path.parent().map(PathBuf::from);
	let id = session_path
		.file_stem()
		.and_then(|s| s.to_str())
		.map(str::to_string);
	if format == ExportFormat::Json {
		let (Some(dir), Some(id)) = (dir.as_deref(), id.as_deref()) else {
			return Err(CliError::fail(format!(
				"cannot derive a durable session id from {}",
				session_path.display()
			)));
		};
		let db_path = aragent::durable_session::database_path(dir);
		if !aragent::durable_session::session_exists(&db_path, id).unwrap_or(false) {
			return Err(CliError::fail(format!(
				"Session \"{session}\" is not in {}.\n\
				 JSON export requires a durable SQLite session; use --format html|md for JSONL logs.",
				db_path.display()
			)));
		}
		let store = SqliteStore::open_read_only(db_path.as_path())
			.map_err(|err| CliError::fail(format!("cannot open {}: {err}", db_path.display())))?;
		let bundle: SessionBundle = store
			.export_session_bundle(id)
			.map_err(|err| CliError::fail(format!("cannot export session {id}: {err}")))?;
		let json = serde_json::to_string_pretty(&bundle)
			.map_err(|err| CliError::fail(format!("cannot serialize session bundle: {err}")))?;
		return write_export_output(output, &session_path, "json", &json, cwd);
	}
	let store = SessionStore::open_snapshot(&SessionOptions {
		enabled: true,
		cwd: cwd.to_path_buf(),
		model: None,
		provider: None,
		dir: dir.clone(),
		id,
		continue_latest: false,
		parent_session: None,
		no_title: true,
	});
	if !store.enabled() {
		let reason = store
			.corrupt_reason()
			.or_else(|| store.occupied())
			.unwrap_or("persistence disabled");
		return Err(CliError::fail(format!(
			"cannot open session log {}: {reason}",
			session_path.display()
		)));
	}
	let content = match format {
		ExportFormat::Html => render_session_html(&store),
		ExportFormat::Md => render_session_markdown(&store),
		ExportFormat::Json => unreachable!("handled above"),
	};
	write_export_output(output, &session_path, format.extension(), &content, cwd)
}

/// Write exported text to a file, or to stdout when the path is `-`.
fn write_export_output(
	output: Option<&Path>,
	session_path: &Path,
	extension: &str,
	content: &str,
	cwd: &Path,
) -> std::result::Result<Option<PathBuf>, CliError> {
	if output.is_some_and(|path| path == Path::new("-")) {
		let mut stdout = io::stdout();
		stdout
			.write_all(content.as_bytes())
			.and_then(|()| stdout.flush())
			.map_err(|err| CliError::fail(format!("cannot write stdout: {err}")))?;
		return Ok(None);
	}
	let out_path = match output {
		Some(path) => {
			if path.is_absolute() {
				path.to_path_buf()
			} else {
				dirs::absolute(cwd, path)
			}
		},
		None => session_path.with_extension(extension),
	};
	if let Some(parent) = out_path.parent() {
		if !parent.as_os_str().is_empty() {
			std::fs::create_dir_all(parent)
				.map_err(|err| CliError::fail(format!("cannot create {}: {err}", parent.display())))?;
		}
	}
	std::fs::write(&out_path, content)
		.map_err(|err| CliError::fail(format!("cannot write {}: {err}", out_path.display())))?;
	Ok(Some(out_path))
}

/// Non-interactive `arag import`: bundle, JSONL, Claude, or Codex.
fn run_import_command(
	path: &Path,
	from: ImportFormat,
	target_dir: &Path,
	record_cwd: &Path,
	detach_parent: bool,
) -> std::result::Result<serde_json::Value, CliError> {
	let source_path = if path.is_absolute() {
		path.to_path_buf()
	} else {
		dirs::absolute(record_cwd, path)
	};
	let format = match from {
		ImportFormat::Auto => sniff_import_format(&source_path)?,
		other => other,
	};
	match format {
		ImportFormat::Bundle => {
			let content = std::fs::read_to_string(&source_path).map_err(|err| {
				CliError::fail(format!("cannot read {}: {err}", source_path.display()))
			})?;
			let bundle: SessionBundle = serde_json::from_str(&content).map_err(|err| {
				CliError::fail(format!("invalid session bundle {}: {err}", source_path.display()))
			})?;
			aragent::session_store::create_private_dir(target_dir).map_err(|err| {
				CliError::fail(format!("cannot create {}: {err}", target_dir.display()))
			})?;
			let db_path = aragent::durable_session::database_path(target_dir);
			let store = SqliteStore::open(db_path.as_path())
				.map_err(|err| CliError::fail(format!("cannot open {}: {err}", db_path.display())))?;
			let report = store
				.import_session_bundle(&bundle, detach_parent)
				.map_err(|err| CliError::fail(format!("cannot import session bundle: {err}")))?;
			let session_id = report.session_id.clone();
			let path = aragent::durable_session::session_path(target_dir, &session_id);
			Ok(serde_json::json!({
				"format": "bundle",
				"session_id": session_id,
				"path": path.display().to_string(),
				"detached": report.detached,
				"detached_parent_session_id": report.detached_parent_session_id,
				"branches": report.branches,
				"messages": report.messages,
				"executions": report.executions,
				"deliveries": report.deliveries,
				"worker_completions": report.worker_completions,
				"artifacts": report.artifacts,
				"fork_provenance": report.fork_provenance,
				"task_admissions": report.task_admissions,
				"stream_drafts": report.stream_drafts,
			}))
		},
		ImportFormat::V1 => {
			let imported = session::import_legacy_v1(&source_path, target_dir, Some(record_cwd))
				.map_err(CliError::fail)?;
			Ok(import_path_report("v1", &imported))
		},
		ImportFormat::V3 => {
			let imported =
				session::import_v3_session(&source_path, target_dir).map_err(CliError::fail)?;
			Ok(import_path_report("v3", &imported))
		},
		ImportFormat::Claude | ImportFormat::Codex => {
			run_foreign_import(format, path, target_dir, record_cwd)
		},
		ImportFormat::Auto => unreachable!("auto is resolved above"),
	}
}

fn import_path_report(format: &str, imported: &Path) -> serde_json::Value {
	let session_id = imported
		.file_stem()
		.and_then(|stem| stem.to_str())
		.unwrap_or_default();
	serde_json::json!({
		"format": format,
		"session_id": session_id,
		"path": imported.display().to_string(),
		"detached": false,
	})
}

/// Sniff a bundle or JSONL header; never treats arbitrary JSON as a session.
fn sniff_import_format(path: &Path) -> std::result::Result<ImportFormat, CliError> {
	let content = std::fs::read_to_string(path)
		.map_err(|err| CliError::fail(format!("cannot read {}: {err}", path.display())))?;
	if let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) {
		if value.get("format").and_then(|v| v.as_str()) == Some("aragent.session.v1") {
			return Ok(ImportFormat::Bundle);
		}
	}
	let header = content
		.lines()
		.take(2)
		.filter(|line| !line.trim().is_empty())
		.filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
		.find(|value| {
			matches!(value.get("type").and_then(|v| v.as_str()), Some("header" | "session"))
		})
		.ok_or_else(|| {
			CliError::fail(format!(
				"cannot sniff import format for {}: expected aragent.session.v1, v3, or v1 header",
				path.display()
			))
		})?;
	let kind = header
		.get("type")
		.and_then(|v| v.as_str())
		.unwrap_or_default();
	let version = header.get("version").and_then(|v| v.as_u64());
	match (kind, version) {
		("header", Some(1)) => Ok(ImportFormat::V1),
		("session", Some(3)) => Ok(ImportFormat::V3),
		_ => Err(CliError::fail(format!(
			"cannot sniff import format for {}: expected aragent.session.v1, v3, or v1 header",
			path.display()
		))),
	}
}

fn run_foreign_import(
	format: ImportFormat,
	path: &Path,
	target_dir: &Path,
	record_cwd: &Path,
) -> std::result::Result<serde_json::Value, CliError> {
	let source = match format {
		ImportFormat::Claude => ForeignSessionSource::Claude,
		ImportFormat::Codex => ForeignSessionSource::Codex,
		_ => unreachable!("only foreign formats reach here"),
	};
	let store = foreign_session::create_foreign_session_store(source, None);
	let wanted = path.to_string_lossy();
	let infos = store
		.list()
		.map_err(|err| CliError::fail(format!("failed to list {} sessions: {err}", source.name())))?;
	let info = infos
		.iter()
		.find(|info| {
			info.id == wanted.as_ref()
				|| info.path.as_path() == path
				|| info.path.file_name().and_then(|name| name.to_str()) == Some(wanted.as_ref())
		})
		.or_else(|| infos.iter().find(|info| info.id == wanted.as_ref()))
		.ok_or_else(|| {
			CliError::fail(format!("{} session \"{}\" not found", source.name(), path.display()))
		})?;
	let loaded = store.load(info).map_err(|err| {
		CliError::fail(format!("failed to import {} session: {err}", source.name()))
	})?;
	let target_cwd = if loaded.cwd.as_os_str().is_empty() || !loaded.cwd.exists() {
		record_cwd.to_path_buf()
	} else {
		loaded.cwd.clone()
	};
	aragent::session_store::create_private_dir(target_dir)
		.map_err(|err| CliError::fail(format!("cannot create {}: {err}", target_dir.display())))?;
	let mut imported = SessionStore::open(&SessionOptions {
		enabled: true,
		cwd: target_cwd,
		model: None,
		provider: None,
		dir: Some(target_dir.to_path_buf()),
		id: None,
		continue_latest: false,
		parent_session: None,
		no_title: false,
	});
	if !imported.enabled() {
		let reason = imported
			.corrupt_reason()
			.or_else(|| imported.occupied())
			.unwrap_or("persistence disabled");
		return Err(CliError::fail(format!(
			"cannot create target session in {}: {reason}",
			target_dir.display()
		)));
	}
	let provenance: session::SessionEntry = serde_json::from_value(loaded.provenance_entry(info))
		.map_err(|err| CliError::fail(format!("cannot parse provenance entry: {err}")))?;
	imported
		.append_entry(provenance)
		.map_err(|err| CliError::fail(format!("cannot append provenance entry: {err}")))?;
	for entry_val in &loaded.entries {
		let entry: session::SessionEntry = serde_json::from_value(entry_val.clone())
			.map_err(|err| CliError::fail(format!("cannot parse imported entry: {err}")))?;
		imported
			.append_entry(entry)
			.map_err(|err| CliError::fail(format!("cannot append imported entry: {err}")))?;
	}
	let id = imported.id().to_string();
	let imported_path = imported.file().map(Path::to_path_buf);
	Ok(serde_json::json!({
		"format": if format == ImportFormat::Claude { "claude" } else { "codex" },
		"session_id": id,
		"path": imported_path.map(|p| p.display().to_string()).unwrap_or_default(),
		"detached": false,
		"messages": loaded.messages().len(),
	}))
}

/// Resolve a session argument to `(database_path, session_id)`.
fn resolve_durable_inspect(
	session: Option<&str>,
	cwd: &Path,
	session_dir: Option<&Path>,
) -> std::result::Result<(PathBuf, String), CliError> {
	let dir = session_dir
		.map(|dir| dirs::absolute(cwd, dir))
		.unwrap_or_else(|| session::compute_default_session_dir(cwd, None));
	let db_path = aragent::durable_session::database_path(&dir);
	match session.map(str::trim).filter(|s| !s.is_empty()) {
		Some(arg) => {
			let candidate = dirs::absolute(cwd, Path::new(arg));
			let path_id = candidate
				.file_stem()
				.and_then(|stem| stem.to_str())
				.map(str::to_string);
			if let Some(id) = path_id.clone() {
				let parent_db = candidate
					.parent()
					.map(aragent::durable_session::database_path)
					.unwrap_or_else(|| db_path.clone());
				if aragent::durable_session::session_exists(&parent_db, &id).unwrap_or(false) {
					return Ok((parent_db, id));
				}
			}
			if aragent::durable_session::session_exists(&db_path, arg).unwrap_or(false) {
				return Ok((db_path, arg.to_string()));
			}
			if let Ok(Some(path)) = session::resolve_resumable_session(arg, cwd, session_dir, true) {
				if let (Some(parent), Some(id)) =
					(path.parent(), path.file_stem().and_then(|stem| stem.to_str()))
				{
					let parent_db = aragent::durable_session::database_path(parent);
					if aragent::durable_session::session_exists(&parent_db, id).unwrap_or(false) {
						return Ok((parent_db, id.to_string()));
					}
				}
			}
			Err(CliError::fail(format!("session \"{arg}\" not found in a durable session database")))
		},
		None => {
			let latest = aragent::durable_session::list_session_summaries(&dir)
				.map_err(|err| CliError::fail(format!("cannot read {}: {err}", dir.display())))?
				.into_iter()
				.next()
				.ok_or_else(|| CliError::fail(format!("no sessions in {}", dir.display())))?;
			Ok((db_path, latest.id))
		},
	}
}

fn run_inspect_command(
	session: Option<&str>,
	db: bool,
	context: bool,
	json: bool,
	cwd: &Path,
	session_dir: Option<&Path>,
	out: &mut impl Write,
) -> std::result::Result<(), CliError> {
	let dir = session_dir
		.map(|dir| dirs::absolute(cwd, dir))
		.unwrap_or_else(|| session::compute_default_session_dir(cwd, None));
	let db_path = aragent::durable_session::database_path(&dir);
	if db {
		if !db_path.is_file() {
			return Err(CliError::fail(format!("session database not found: {}", db_path.display())));
		}
		let store = SqliteStore::open_read_only(db_path.as_path())
			.map_err(|err| CliError::fail(format!("cannot open {}: {err}", db_path.display())))?;
		let report = store
			.inspect_database()
			.map_err(|err| CliError::fail(format!("cannot inspect database: {err}")))?;
		if json {
			writeln!(
				out,
				"{}",
				serde_json::to_string_pretty(&report).map_err(|err| CliError::fail(err.to_string()))?
			)
			.map_err(|err| CliError::fail(err.to_string()))?;
			return Ok(());
		}
		writeln!(out, "Database: {}", db_path.display())
			.map_err(|err| CliError::fail(err.to_string()))?;
		writeln!(out, "Schema:   v{}", report.schema_version)
			.map_err(|err| CliError::fail(err.to_string()))?;
		writeln!(out, "Sessions: {}", report.sessions.len())
			.map_err(|err| CliError::fail(err.to_string()))?;
		for (table, count) in &report.table_counts {
			writeln!(out, "  {table:<20} {count}").map_err(|err| CliError::fail(err.to_string()))?;
		}
		return Ok(());
	}
	let (db_path, id) = resolve_durable_inspect(session, cwd, session_dir)?;
	let store = SqliteStore::open_read_only(db_path.as_path())
		.map_err(|err| CliError::fail(format!("cannot open {}: {err}", db_path.display())))?;
	let report = store
		.inspect_session(&id)
		.map_err(|err| CliError::fail(format!("cannot inspect session {id}: {err}")))?;
	if json {
		writeln!(
			out,
			"{}",
			serde_json::to_string_pretty(&report).map_err(|err| CliError::fail(err.to_string()))?
		)
		.map_err(|err| CliError::fail(err.to_string()))?;
		return Ok(());
	}
	writeln!(out, "Session: {}", report.id).map_err(|err| CliError::fail(err.to_string()))?;
	if let Some(title) = &report.title {
		writeln!(out, "Title:   {title}").map_err(|err| CliError::fail(err.to_string()))?;
	}
	if let Some(cwd) = &report.cwd {
		writeln!(out, "Cwd:     {cwd}").map_err(|err| CliError::fail(err.to_string()))?;
	}
	writeln!(
		out,
		"Branches: {}  Messages: {}  Active branch: {}",
		report.branches, report.messages, report.active_branch_messages
	)
	.map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(
		out,
		"Executions: {} (unresolved {})  Deliveries: {} (pending {})",
		report.executions, report.unresolved_executions, report.deliveries, report.pending_deliveries
	)
	.map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(
		out,
		"Artifacts: {} (missing on disk {})  Drafts: {}",
		report.artifacts, report.missing_artifacts_on_disk, report.stream_drafts
	)
	.map_err(|err| CliError::fail(err.to_string()))?;
	if context {
		let estimate = &report.context_estimate;
		writeln!(
			out,
			"Context estimate: {} tokens (system {}, user {}, assistant {}, tools {}, thinking {})",
			estimate.total,
			estimate.system_prompt,
			estimate.user,
			estimate.assistant,
			estimate.tool_calls_and_results,
			estimate.thinking
		)
		.map_err(|err| CliError::fail(err.to_string()))?;
	}
	if let Some(usage) = &report.provider_usage {
		writeln!(
			out,
			"Provider usage: input {} output {} cache read {} cache write {} total {}",
			usage.input, usage.output, usage.cache_read, usage.cache_write, usage.total_tokens
		)
		.map_err(|err| CliError::fail(err.to_string()))?;
	}
	Ok(())
}

fn html_escape_text(text: &str) -> String {
	text
		.replace('&', "&amp;")
		.replace('<', "&lt;")
		.replace('>', "&gt;")
		.replace('"', "&quot;")
}

/// Minimal HTML transcript mirroring `rpc/session.rs` `render_html`, over `SessionStore`.
fn render_session_html(store: &SessionStore) -> String {
	let entries: Vec<&MessageEntry> = if store.has_branch_context() {
		store.branch_messages()
	} else {
		store.messages().iter().collect()
	};
	let mut body = String::new();
	for entry in entries {
		let role = aragent::auth::error::redact_free_text(&entry.message.role);
		let role = html_escape_text(&role);
		let text = aragent::auth::error::redact_free_text(&entry.message.content.text());
		body.push_str(&format!(
			"<article class=\"{role}\"><h2>{role}</h2><pre>{}</pre></article>\n",
			html_escape_text(&text)
		));
	}
	let title = store
		.header()
		.and_then(|header| header.title.as_deref())
		.unwrap_or("Aragent session");
	let title = html_escape_text(&aragent::auth::error::redact_free_text(title));
	format!(
		"<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>{title}</title>\
		 <style>body{{font-family:system-ui,sans-serif;max-width:52rem;margin:2rem auto;padding:0 1rem;}}\
		 article{{border-top:1px solid #ddd;padding:1rem 0}}pre{{white-space:pre-wrap}}\
		 .user h2{{color:#0b6}}.assistant h2{{color:#06c}}</style></head><body>\
		 <h1>{title}</h1>\n{body}</body></html>\n"
	)
}

/// Minimal Markdown transcript over `SessionStore`.
fn render_session_markdown(store: &SessionStore) -> String {
	let entries: Vec<&MessageEntry> = if store.has_branch_context() {
		store.branch_messages()
	} else {
		store.messages().iter().collect()
	};
	let title = store
		.header()
		.and_then(|header| header.title.as_deref())
		.unwrap_or("Aragent session");
	let title = aragent::auth::error::redact_free_text(title);
	let mut out = format!("# {title}\n\n");
	for entry in entries {
		let role = aragent::auth::error::redact_free_text(&entry.message.role);
		let text = aragent::auth::error::redact_free_text(&entry.message.content.text());
		out.push_str(&format!("## {role}\n\n{text}\n\n"));
	}
	out
}

/// Resolve a session path/id (or most recent) into an open `SessionStore`.
fn open_headless_session(
	session: Option<&str>,
	cwd: &Path,
	session_dir: Option<&Path>,
	required: bool,
) -> std::result::Result<(PathBuf, SessionStore), CliError> {
	let session_path = match session.map(str::trim).filter(|s| !s.is_empty()) {
		Some(session) => {
			if session.contains('/') || session.contains('\\') || session.ends_with(".jsonl") {
				let path = dirs::absolute(cwd, Path::new(session));
				if !path.is_file() {
					return Err(CliError::fail(format!("File not found: {session}")));
				}
				path
			} else {
				match session::resolve_resumable_session(session, cwd, session_dir, true) {
					Ok(Some(path)) => path,
					_ => {
						return Err(CliError::fail(format!(
							"Session \"{session}\" not found.\nPass a session JSONL path or id."
						)));
					},
				}
			}
		},
		None => {
			if required {
				return Err(CliError::usage("session argument is required (path or id)"));
			}
			match session::continue_recent(cwd, session_dir) {
				Ok(Some(path)) => path,
				Ok(None) => {
					return Err(CliError::fail("No sessions found.\nPass a session JSONL path or id."));
				},
				Err(err) => return Err(CliError::fail(err)),
			}
		},
	};
	let dir = session_path.parent().map(PathBuf::from);
	let id = session_path
		.file_stem()
		.and_then(|s| s.to_str())
		.map(str::to_string);
	let store = SessionStore::open_snapshot(&SessionOptions {
		enabled: true,
		cwd: cwd.to_path_buf(),
		model: None,
		provider: None,
		dir,
		id,
		continue_latest: false,
		parent_session: None,
		no_title: true,
	});
	if !store.enabled() {
		let reason = store
			.corrupt_reason()
			.or_else(|| store.occupied())
			.unwrap_or("persistence disabled");
		return Err(CliError::fail(format!(
			"cannot open session log {}: {reason}",
			session_path.display()
		)));
	}
	Ok((session_path, store))
}

/// Headless `arag stats`: print token / tool / duration table for one session.
fn run_stats_command(
	session: Option<&str>,
	cwd: &Path,
	session_dir: Option<&Path>,
	out: &mut impl Write,
) -> std::result::Result<(), CliError> {
	let (session_path, store) = open_headless_session(session, cwd, session_dir, false)?;
	let messages = store.messages();
	let usage = store.session_usage();
	let mut reasoning = 0u64;
	let mut cost = 0.0f64;
	let mut tool_calls = 0usize;
	let mut user_messages = 0usize;
	let mut assistant_messages = 0usize;
	let mut tool_results = 0usize;
	let mut first_ts: Option<&str> = None;
	let mut last_ts: Option<&str> = None;
	for entry in messages {
		if first_ts.is_none() && !entry.timestamp.is_empty() {
			first_ts = Some(entry.timestamp.as_str());
		}
		if !entry.timestamp.is_empty() {
			last_ts = Some(entry.timestamp.as_str());
		}
		match entry.message.role.as_str() {
			"user" => user_messages += 1,
			"assistant" => {
				assistant_messages += 1;
				if let Some(u) = &entry.message.usage {
					reasoning = reasoning.saturating_add(u.reasoning_tokens.unwrap_or(0));
					if let Some(c) = &u.cost {
						cost += c.total;
					}
				}
				for part in entry.message.content.parts() {
					if part.kind == "toolCall" {
						tool_calls += 1;
					}
				}
			},
			"toolResult" => tool_results += 1,
			_ => {},
		}
	}
	let duration = match (first_ts, last_ts) {
		(Some(a), Some(b)) => format_iso_span(a, b),
		_ => "unknown".to_string(),
	};
	let session_id = store.id();
	writeln!(out, "Session:  {session_id}").map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "File:     {}", session_path.display())
		.map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "Duration: {duration}").map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out).map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "Messages").map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  user         {user_messages}")
		.map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  assistant    {assistant_messages}")
		.map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  tool calls   {tool_calls}").map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  tool results {tool_results}").map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  total        {}", messages.len())
		.map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out).map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "Tokens").map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  input        {}", usage.input)
		.map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  output       {}", usage.output)
		.map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  reasoning    {reasoning}").map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  cache read   {}", usage.cache_read)
		.map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  cache write  {}", usage.cache_write)
		.map_err(|err| CliError::fail(err.to_string()))?;
	writeln!(out, "  total        {}", usage.total_tokens)
		.map_err(|err| CliError::fail(err.to_string()))?;
	if cost > 0.0 {
		writeln!(out, "  cost         ${cost:.4}").map_err(|err| CliError::fail(err.to_string()))?;
	}
	out.flush().map_err(|err| CliError::fail(err.to_string()))?;
	Ok(())
}

fn format_iso_span(start: &str, end: &str) -> String {
	fn rough_secs(iso: &str) -> Option<i64> {
		let (date, time) = iso.split_once('T')?;
		let mut d = date.split('-');
		let y: i64 = d.next()?.parse().ok()?;
		let mo: i64 = d.next()?.parse().ok()?;
		let da: i64 = d.next()?.parse().ok()?;
		let time = time.trim_end_matches('Z');
		let (hms, frac) = time.split_once('.').map_or((time, 0i64), |(h, f)| {
			(h, f.chars().take(3).collect::<String>().parse().unwrap_or(0))
		});
		let mut t = hms.split(':');
		let h: i64 = t.next()?.parse().ok()?;
		let mi: i64 = t.next()?.parse().ok()?;
		let s: i64 = t.next()?.parse().ok()?;
		// Approximate days since epoch (enough for duration deltas).
		let days = y * 365 + (y / 4) + mo * 30 + da;
		Some(days * 86_400 + h * 3600 + mi * 60 + s + frac / 1000)
	}
	match (rough_secs(start), rough_secs(end)) {
		(Some(a), Some(b)) if b >= a => {
			let secs = (b - a) as u64;
			let h = secs / 3600;
			let m = (secs % 3600) / 60;
			let s = secs % 60;
			if h > 0 {
				format!("{h}h {m}m {s}s")
			} else if m > 0 {
				format!("{m}m {s}s")
			} else {
				format!("{s}s")
			}
		},
		_ => "unknown".to_string(),
	}
}

/// Headless `arag render`: plain-text transcript (stdout or `--output`).
fn run_render_command(
	session: Option<&str>,
	output: Option<&Path>,
	cwd: &Path,
	session_dir: Option<&Path>,
) -> std::result::Result<(), CliError> {
	let Some(session) = session.map(str::trim).filter(|s| !s.is_empty()) else {
		return Err(CliError::usage(
			"Usage: arag render <session.jsonl|id> [--output <path>]\n\
			 Renders a session log to plain text without starting a live session.",
		));
	};
	let (_path, store) = open_headless_session(Some(session), cwd, session_dir, true)?;
	let text = render_session_text(&store);
	match output {
		Some(path) => {
			let out_path = if path.is_absolute() {
				path.to_path_buf()
			} else {
				dirs::absolute(cwd, path)
			};
			if let Some(parent) = out_path.parent() {
				if !parent.as_os_str().is_empty() {
					std::fs::create_dir_all(parent).map_err(|err| {
						CliError::fail(format!("cannot create {}: {err}", parent.display()))
					})?;
				}
			}
			std::fs::write(&out_path, text)
				.map_err(|err| CliError::fail(format!("cannot write {}: {err}", out_path.display())))?;
			println!("Rendered to: {}", out_path.display());
		},
		None => {
			print!("{text}");
			if !text.ends_with('\n') {
				println!();
			}
		},
	}
	Ok(())
}

fn render_session_text(store: &SessionStore) -> String {
	let entries: Vec<&MessageEntry> = if store.has_branch_context() {
		store.branch_messages()
	} else {
		store.messages().iter().collect()
	};
	let title = store
		.header()
		.and_then(|header| header.title.as_deref())
		.unwrap_or("Aragent session");
	let mut out = String::new();
	out.push_str("# ");
	out.push_str(title);
	out.push_str("\n\n");
	for entry in entries {
		let role = entry.message.role.as_str();
		let text = entry.message.content.text();
		out.push_str("## ");
		out.push_str(role);
		out.push('\n');
		if !text.is_empty() {
			out.push_str(&text);
			if !text.ends_with('\n') {
				out.push('\n');
			}
		}
		out.push('\n');
	}
	out
}

/// Headless `arag cleanse`: redact secrets in the JSONL and rewrite in place.
fn run_cleanse_command(
	session: Option<&str>,
	confirm: bool,
	cwd: &Path,
	session_dir: Option<&Path>,
) -> std::result::Result<(), CliError> {
	if !confirm {
		return Err(CliError::usage(
			"Usage: arag cleanse <session.jsonl|id> --confirm\n\
			 Refusing to rewrite without --confirm.",
		));
	}
	let Some(session) = session.map(str::trim).filter(|s| !s.is_empty()) else {
		return Err(CliError::usage(
			"Usage: arag cleanse <session.jsonl|id> --confirm\n\
			 Removes API keys and tokens from a session log.",
		));
	};
	let (session_path, _store) = open_headless_session(Some(session), cwd, session_dir, true)?;
	let raw = std::fs::read_to_string(&session_path)
		.map_err(|err| CliError::fail(format!("cannot read {}: {err}", session_path.display())))?;
	let mut changed = 0usize;
	let mut out = String::with_capacity(raw.len());
	for line in raw.lines() {
		if line.is_empty() {
			out.push('\n');
			continue;
		}
		let redacted = aragent::auth::error::redact(line);
		if redacted != line {
			changed += 1;
		}
		out.push_str(&redacted);
		out.push('\n');
	}
	std::fs::write(&session_path, out)
		.map_err(|err| CliError::fail(format!("cannot write {}: {err}", session_path.display())))?;
	println!(
		"Cleansed {} ({} line{} rewritten)",
		session_path.display(),
		changed,
		if changed == 1 { "" } else { "s" }
	);
	Ok(())
}

/// Headless `arag check`: discover and run project checkers without repairing.
///
/// Returns whether any diagnostics were found.
fn run_check_command(
	project: &Path,
	include_tests: bool,
	checker_ids: &[String],
	json: bool,
	out: &mut dyn Write,
) -> std::result::Result<bool, CliError> {
	if !project.is_dir() {
		return Err(CliError::usage(format!("check path is not a directory: {}", project.display())));
	}
	let runtime = tokio::runtime::Builder::new_current_thread()
		.enable_all()
		.build()
		.map_err(|err| CliError::fail(format!("Failed to start runtime: {err}")))?;
	let mut suite = runtime.block_on(check::discover_cleanse_diagnostic_suite(
		project,
		check::CleanseDiagnosticSuiteOptions { include_tests },
	));
	if !checker_ids.is_empty() {
		let selected: Vec<&str> = checker_ids.iter().map(String::as_str).collect();
		suite.select(&selected).map_err(CliError::usage)?;
	}
	let report = runtime.block_on(suite.run());
	if json {
		serde_json::to_writer_pretty(&mut *out, &report)
			.map_err(|err| CliError::fail(format!("cannot write check report: {err}")))?;
		writeln!(out).map_err(|err| CliError::fail(err.to_string()))?;
	} else {
		write_check_report_text(&report, &mut *out).map_err(|err| CliError::fail(err.to_string()))?;
	}
	out.flush().map_err(|err| CliError::fail(err.to_string()))?;
	Ok(!report.diagnostics.is_empty())
}

fn write_check_report_text(
	report: &CleanseDiagnosticReport,
	out: &mut dyn Write,
) -> std::io::Result<()> {
	for skipped in &report.skipped {
		let label = &skipped.label;
		let reason = &skipped.reason;
		writeln!(out, "- {label}: skipped ({reason})")?;
	}
	if report.checks.is_empty() && report.diagnostics.is_empty() {
		writeln!(out, "No supported checker with an available executable was found.")?;
		return Ok(());
	}
	for diagnostic in &report.diagnostics {
		let location = check_diagnostic_location(diagnostic);
		let severity = check_severity_label(diagnostic.severity);
		let checker = &diagnostic.checker;
		let message = &diagnostic.message;
		write!(out, "{location}: {severity} [{checker}] {message}")?;
		if let Some(code) = &diagnostic.code {
			write!(out, " [{code}]")?;
		}
		writeln!(out)?;
	}
	let count = report.diagnostics.len();
	if count == 0 {
		let checks = report.checks.len();
		let noun = if checks == 1 { "checker" } else { "checkers" };
		writeln!(out, "Clean: {checks} {noun} passed.")?;
	} else {
		let noun = if count == 1 {
			"diagnostic"
		} else {
			"diagnostics"
		};
		writeln!(out, "Unresolved: {count} {noun}.")?;
	}
	Ok(())
}

fn check_diagnostic_location(diagnostic: &CleanseDiagnostic) -> String {
	let file = diagnostic.file.as_deref().unwrap_or("<project>");
	match (diagnostic.line, diagnostic.column) {
		(Some(line), Some(column)) => format!("{file}:{line}:{column}"),
		(Some(line), None) => format!("{file}:{line}"),
		(None, _) => file.to_owned(),
	}
}

const fn check_severity_label(severity: CleanseSeverity) -> &'static str {
	match severity {
		CleanseSeverity::Error => "error",
		CleanseSeverity::Warning => "warning",
		CleanseSeverity::Info => "info",
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The drain may be the only place a durability error surfaces; its flag is
	/// sticky through the abort path and must not be erased by a later plain
	/// timeout.
	#[test]
	fn drain_durable_unknown_is_detected_and_sticky() {
		let durable = Error::with_source_quiet(
			"interrupted",
			pi_agent::AgentError::DurableUnknownOutcome("writer stopped".to_string()),
		);
		assert!(is_durable_unknown_outcome(&durable));
		let mut drained = false;
		drained = drained || is_durable_unknown_outcome(&durable);
		drained = drained || is_durable_unknown_outcome(&Error::new("turn timed out"));
		assert!(drained);
		assert!(!is_durable_unknown_outcome(&Error::new("turn timed out")));
	}

	#[test]
	fn model_switch_clears_inherited_cache_key_but_keeps_explicit() {
		let mut key = Some("header-cache".to_string());
		let mut source = Some(PromptCacheKeySource::Inherited);
		invalidate_inherited_cache_key(&mut key, &mut source);
		assert_eq!(key, None);
		assert_eq!(source, None);

		let mut key = Some("explicit-cache".to_string());
		let mut source = Some(PromptCacheKeySource::Explicit);
		invalidate_inherited_cache_key(&mut key, &mut source);
		assert_eq!(key.as_deref(), Some("explicit-cache"));
		assert_eq!(source, Some(PromptCacheKeySource::Explicit));
	}

	/// `run()` forwards `Command::Trust` straight to `run_trust_command`; this
	/// drives that handler through grant -> status -> list -> revoke against a
	/// throwaway agent dir so the wiring and its JSON contract stay honest.
	#[test]
	fn trust_command_grant_status_list_and_revoke() {
		let root = std::env::temp_dir().join(format!("aragent-trust-cli-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&root);
		let workspace = root.join("repo");
		let agent_dir = root.join("agent");
		std::fs::create_dir_all(&workspace).expect("workspace dir");

		let mut out = Vec::new();
		aragent::trust::run_trust_command(
			Some("grant"),
			Some(&workspace),
			true,
			&workspace,
			&agent_dir,
			&mut out,
		)
		.expect("grant");
		let granted: serde_json::Value = serde_json::from_slice(&out).expect("grant json");
		assert_eq!(granted["configFiles"], 0);

		let mut out = Vec::new();
		aragent::trust::run_trust_command(None, None, true, &workspace, &agent_dir, &mut out)
			.expect("status");
		let status: serde_json::Value = serde_json::from_slice(&out).expect("status json");
		assert_eq!(status["status"], "trusted");
		assert_eq!(status["trusted"], true);

		let mut out = Vec::new();
		aragent::trust::run_trust_command(Some("list"), None, true, &workspace, &agent_dir, &mut out)
			.expect("list");
		let list: serde_json::Value = serde_json::from_slice(&out).expect("list json");
		assert_eq!(
			list["workspaces"]
				.as_array()
				.expect("workspaces array")
				.len(),
			1
		);

		let mut out = Vec::new();
		aragent::trust::run_trust_command(
			Some("revoke"),
			Some(&workspace),
			true,
			&workspace,
			&agent_dir,
			&mut out,
		)
		.expect("revoke");
		let revoked: serde_json::Value = serde_json::from_slice(&out).expect("revoke json");
		assert_eq!(revoked["revoked"], true);

		let _ = std::fs::remove_dir_all(&root);
	}

	/// `arag --cwd <work> trust grant repo` must trust `<work>/repo`, not
	/// `<process cwd>/repo`: a relative `PATH` resolves against the effective
	/// `--cwd` handed to the dispatch helper.
	#[test]
	fn trust_relative_path_resolves_against_explicit_cwd() {
		let root = std::env::temp_dir().join(format!("aragent-trust-cwd-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&root);
		let work = root.join("work");
		let repo = work.join("repo");
		let agent_dir = root.join("agent");
		std::fs::create_dir_all(&repo).expect("repo dir");

		let mut out = Vec::new();
		run_trust_cli(Some("grant"), Some(Path::new("repo")), true, &work, &agent_dir, &mut out)
			.expect("grant");
		let granted: serde_json::Value = serde_json::from_slice(&out).expect("grant json");
		let expected = std::fs::canonicalize(&repo)
			.expect("canonical repo")
			.to_string_lossy()
			.into_owned();
		assert_eq!(granted["path"], expected);

		let mut out = Vec::new();
		run_trust_cli(None, None, true, &repo, &agent_dir, &mut out).expect("status");
		let status: serde_json::Value = serde_json::from_slice(&out).expect("status json");
		assert_eq!(status["status"], "trusted");

		let _ = std::fs::remove_dir_all(&root);
	}

	#[test]
	fn cli_export_import_inspect_json_round_trip() {
		use aragent::session_store::{NewMessage, NewSession};

		let dir = std::env::temp_dir().join(format!(
			"aragent-cli-session-{}-{}",
			std::process::id(),
			line!()
		));
		let _ = std::fs::remove_dir_all(&dir);
		aragent::session_store::create_private_dir(&dir).expect("create cli temp dir");
		let id = "cli-session-1";
		let secret = "sk-cli-session-secret-2b4e6f8a";
		aragent::auth::known_secrets::register(secret);
		let mut store = SqliteStore::open(dir.join("sessions.db")).expect("open cli source database");
		store
			.create_session(NewSession {
				id: id.to_string(),
				parent_session_id: None,
				payload: serde_json::json!({
					"kind": "session",
					"title": format!("CLI {secret}"),
					"cwd": "/tmp/cli",
				}),
				initial_branch_id: "cli-branch".to_string(),
				initial_branch_payload: serde_json::json!({"kind": "branch"}),
			})
			.expect("create cli session");
		store
			.append_message(NewMessage {
				id: "cli-message-1".to_string(),
				session_id: id.to_string(),
				branch_id: "cli-branch".to_string(),
				parent_message_id: None,
				payload: serde_json::json!({
					"type": "message",
					"id": "cli-message-1",
					"parentId": null,
					"timestamp": "2026-01-01T00:00:00Z",
					"message": {
						"role": format!("user-{secret}"),
						"content": [{"type": "text", "text": format!("body {secret}")}],
					},
				}),
			})
			.expect("append cli message");

		let export_path = dir.join("bundle.json");
		let pseudo_path = dir.join(format!("{id}.jsonl"));
		let session_arg = pseudo_path.to_string_lossy().into_owned();
		let written = run_export_command(
			Some(&session_arg),
			Some(&export_path),
			ExportFormat::Json,
			&dir,
			Some(&dir),
		)
		.expect("cli json export")
		.expect("cli json export writes a file");
		assert_eq!(written, export_path);
		let document = std::fs::read_to_string(&export_path).expect("read cli bundle");
		assert!(document.contains(aragent::session_store::SESSION_BUNDLE_FORMAT));
		assert!(!document.contains(secret), "CLI JSON export leaked a secret");

		let target = dir.join("target");
		let imported = run_import_command(&export_path, ImportFormat::Bundle, &target, &dir, false)
			.expect("cli bundle import");
		assert_eq!(imported["session_id"], id);

		let mut inspect = Vec::new();
		run_inspect_command(Some(id), false, true, true, &target, Some(&target), &mut inspect)
			.expect("cli session inspect");
		let report: serde_json::Value =
			serde_json::from_slice(&inspect).expect("parse cli inspect json");
		assert_eq!(report["id"].as_str(), Some(id));
		assert_eq!(report["messages"].as_u64(), Some(1));
		assert_eq!(report["context_estimate"]["total"].as_u64().is_some(), true);
		assert!(!String::from_utf8_lossy(&inspect).contains(secret), "CLI inspect leaked a secret");

		let mut database = Vec::new();
		run_inspect_command(None, true, false, true, &target, Some(&target), &mut database)
			.expect("cli database inspect");
		let report: serde_json::Value =
			serde_json::from_slice(&database).expect("parse cli database json");
		assert_eq!(report["schema_version"].as_i64(), Some(aragent::session_store::SCHEMA_VERSION));
		assert_eq!(report["sessions"].as_array().map(Vec::len), Some(1));
		let _ = std::fs::remove_dir_all(&dir);
	}
	#[test]
	fn cli_export_redacts_config_credentials_in_markdown_and_html() {
		use aragent::session_store::{NewMessage, NewSession};

		let dir = std::env::temp_dir().join(format!(
			"aragent-cli-redact-{}-{}",
			std::process::id(),
			line!()
		));
		let _ = std::fs::remove_dir_all(&dir);
		aragent::session_store::create_private_dir(&dir).expect("create redact temp dir");
		let secret = "sk-config-markdown-secret-71c9d3";
		let config_path = dir.join("config.yml");
		std::fs::write(&config_path, format!("providers:\n  testprovider:\n    apiKey: {secret}\n"))
			.expect("write config");
		let config = Config::load_run(&[config_path], Some(&dir)).expect("load test config");
		register_startup_credentials(Some(&config), None);

		let id = "cli-md-session";
		let mut store =
			SqliteStore::open(dir.join("sessions.db")).expect("open redact source database");
		store
			.create_session(NewSession {
				id: id.to_string(),
				parent_session_id: None,
				payload: serde_json::json!({
					"type": "session",
					"version": 3,
					"id": id,
					"timestamp": "2026-01-01T00:00:00Z",
					"cwd": "/tmp/cli-md",
					"title": format!("title {secret}"),
				}),
				initial_branch_id: "cli-md-branch".to_string(),
				initial_branch_payload: serde_json::json!({"kind": "branch"}),
			})
			.expect("create redact session");
		store
			.append_message(NewMessage {
				id: "cli-md-message".to_string(),
				session_id: id.to_string(),
				branch_id: "cli-md-branch".to_string(),
				parent_message_id: None,
				payload: serde_json::json!({
					"type": "message",
					"id": "cli-md-message",
					"parentId": null,
					"timestamp": "2026-01-01T00:00:00Z",
					"message": {
						"role": format!("user-{secret}"),
						"content": [{"type": "text", "text": format!("body {secret}")}],
					},
				}),
			})
			.expect("append redact message");

		let pseudo_path = dir.join(format!("{id}.jsonl"));
		let session_arg = pseudo_path.to_string_lossy().into_owned();
		for format in [ExportFormat::Md, ExportFormat::Html] {
			let out_path = dir.join(format!("out.{}", format.extension()));
			run_export_command(Some(&session_arg), Some(&out_path), format, &dir, Some(&dir))
				.expect("redacted export")
				.expect("redacted export writes a file");
			let document = std::fs::read_to_string(&out_path).expect("read redacted export");
			assert!(!document.contains(secret), "{format:?} export leaked a configured credential");
			assert!(document.contains("[REDACTED]"), "{format:?} export was not redacted");
		}

		let mut inspect = Vec::new();
		run_inspect_command(Some(id), false, true, true, &dir, Some(&dir), &mut inspect)
			.expect("redacted inspect");
		assert!(!String::from_utf8_lossy(&inspect).contains(secret));
		let _ = std::fs::remove_dir_all(&dir);
	}
	#[test]
	fn startup_credentials_register_env_key_without_agent_db() {
		let dir = std::env::temp_dir().join(format!(
			"aragent-cli-env-cred-{}-{}",
			std::process::id(),
			line!()
		));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).expect("create env temp dir");
		let agent_db = dir.join("agent.db");
		assert!(!agent_db.exists(), "test requires an absent agent.db");
		let secret = "kagi-env-secret-4d8f2a";
		// SAFETY: unique declared env key; no other test reads KAGI_API_KEY.
		unsafe { std::env::set_var("KAGI_API_KEY", secret) };
		register_startup_credentials_at(None, None, &agent_db);
		// SAFETY: as above.
		unsafe { std::env::remove_var("KAGI_API_KEY") };
		let redacted = aragent::auth::error::redact_free_text(&format!("token={secret}"));
		assert!(!redacted.contains(secret), "env credential was not registered");
		assert!(redacted.contains("[REDACTED]"));
		assert!(!agent_db.exists(), "credential registration must not create agent.db");
		let _ = std::fs::remove_dir_all(&dir);
	}
	#[test]
	fn startup_credentials_register_env_key_with_stored_login() {
		use aragent::auth::store::{Credential, CredentialStore};

		let dir = std::env::temp_dir().join(format!(
			"aragent-cli-env-stored-{}-{}",
			std::process::id(),
			line!()
		));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).expect("create env-stored temp dir");
		let agent_db = dir.join("agent.db");
		let stored_secret = "perplexity-stored-secret-5c7a1e";
		let env_secret = "perplexity-env-secret-8b2d4f";
		let store = CredentialStore::open(&agent_db).expect("open credential store");
		store
			.upsert(
				"perplexity",
				&Credential::ApiKey { key: stored_secret.to_string(), source_login: true },
			)
			.expect("store login credential");
		// SAFETY: unique declared env key; no other test reads PERPLEXITY_API_KEY.
		unsafe { std::env::set_var("PERPLEXITY_API_KEY", env_secret) };
		register_startup_credentials_at(None, None, &agent_db);
		// SAFETY: as above.
		unsafe { std::env::remove_var("PERPLEXITY_API_KEY") };
		for secret in [stored_secret, env_secret] {
			let redacted = aragent::auth::error::redact_free_text(&format!("value={secret}"));
			assert!(!redacted.contains(secret), "credential {secret} was not registered");
			assert!(redacted.contains("[REDACTED]"));
		}
		let _ = std::fs::remove_dir_all(&dir);
	}
	#[test]
	fn startup_credentials_register_every_anthropic_env_var() {
		let dir = std::env::temp_dir().join(format!(
			"aragent-cli-anthropic-env-{}-{}",
			std::process::id(),
			line!()
		));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).expect("create anthropic temp dir");
		let agent_db = dir.join("agent.db");
		let oauth_secret = "anthropic-oauth-secret-3f7a9c";
		let api_secret = "anthropic-api-secret-6d1b2e";
		// SAFETY: unique test-only values for declared Anthropic env vars.
		unsafe {
			std::env::set_var("ANTHROPIC_OAUTH_TOKEN", oauth_secret);
			std::env::set_var("ANTHROPIC_API_KEY", api_secret);
		}
		register_startup_credentials_at(None, None, &agent_db);
		// SAFETY: as above.
		unsafe {
			std::env::remove_var("ANTHROPIC_OAUTH_TOKEN");
			std::env::remove_var("ANTHROPIC_API_KEY");
		}
		for secret in [oauth_secret, api_secret] {
			let redacted = aragent::auth::error::redact_free_text(&format!("value={secret}"));
			assert!(!redacted.contains(secret), "env var {secret} was not registered");
			assert!(redacted.contains("[REDACTED]"));
		}
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn startup_credentials_register_env_key_with_corrupt_agent_db() {
		let dir = std::env::temp_dir().join(format!(
			"aragent-cli-corrupt-db-{}-{}",
			std::process::id(),
			line!()
		));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).expect("create corrupt temp dir");
		let agent_db = dir.join("agent.db");
		std::fs::write(&agent_db, b"not a sqlite database").expect("write corrupt agent.db");
		let secret = "llama-cpp-env-secret-9a4c2f";
		// SAFETY: unique declared env key; no other test reads LLAMA_CPP_API_KEY.
		unsafe { std::env::set_var("LLAMA_CPP_API_KEY", secret) };
		register_startup_credentials_at(None, None, &agent_db);
		// SAFETY: as above.
		unsafe { std::env::remove_var("LLAMA_CPP_API_KEY") };
		let redacted = aragent::auth::error::redact_free_text(&format!("value={secret}"));
		assert!(!redacted.contains(secret), "env credential hidden by corrupt agent.db");
		assert!(redacted.contains("[REDACTED]"));
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn startup_credentials_register_searxng_env_secrets() {
		let dir = std::env::temp_dir().join(format!(
			"aragent-cli-searxng-env-{}-{}",
			std::process::id(),
			line!()
		));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).expect("create searxng temp dir");
		let agent_db = dir.join("agent.db");
		let token = "searxng-env-token-7f3a1b";
		let basic_pw = "searxng-env-pass-9e2c4d";
		// SAFETY: unique test-only values for SearXNG env vars.
		unsafe {
			std::env::set_var("SEARXNG_TOKEN", token);
			std::env::set_var("SEARXNG_BASIC_PASSWORD", basic_pw);
		}
		register_startup_credentials_at(None, None, &agent_db);
		// SAFETY: as above.
		unsafe {
			std::env::remove_var("SEARXNG_TOKEN");
			std::env::remove_var("SEARXNG_BASIC_PASSWORD");
		}
		for secret in [token, basic_pw] {
			let redacted = aragent::auth::error::redact_free_text(&format!("value={secret}"));
			assert!(!redacted.contains(secret), "searxng env secret was not registered");
			assert!(redacted.contains("[REDACTED]"));
		}
		let _ = std::fs::remove_dir_all(&dir);
	}

	/// `arag security` end to end from parsed argv: both importers, `list`,
	/// `show` (JSON and text), and the failure exits share one isolated store.
	#[test]
	fn security_cli_imports_lists_shows_and_rejects_bad_input() {
		const SARIF: &str = r#"{
			"version": "2.1.0",
			"runs": [{
				"tool": {"driver": {"name": "demo"}},
				"results": [{
					"ruleId": "rust.unsafe",
					"message": {"text": "unsafe block"},
					"locations": [{"physicalLocation": {
						"artifactLocation": {"uri": "src/a.rs"},
						"region": {"startLine": 3}
					}}]
				}]
			}]
		}"#;
		const CODEX_MANIFEST: &str = r#"{
			"documentType": "codex-security.scan-manifest",
			"schemaVersion": "1.0",
			"scan": {
				"id": "codex-scan-1",
				"startedAt": "2026-01-01T00:00:00Z",
				"completedAt": "2026-01-01T00:00:01Z"
			}
		}"#;
		const CODEX_FINDINGS: &str = r#"{
			"documentType": "codex-security.findings",
			"schemaVersion": "1.0",
			"scanId": "codex-scan-1",
			"findings": [{
				"findingId": "F1",
				"ruleId": "rust.unsafe",
				"title": "Unsafe block",
				"summary": "writes through a raw pointer",
				"severity": {"level": "high"},
				"locations": [{"path": "src/a.rs", "startLine": 2}]
			}]
		}"#;

		let root = std::env::temp_dir().join(format!(
			"aragent-security-cli-{}-{}",
			std::process::id(),
			line!()
		));
		let _ = std::fs::remove_dir_all(&root);
		let repo = root.join("repo");
		let state = root.join("state");
		std::fs::create_dir_all(repo.join("src")).expect("repo");
		let sarif_path = repo.join("results.sarif");
		std::fs::write(&sarif_path, SARIF).expect("sarif");
		let bundle = root.join("codex-bundle");
		std::fs::create_dir_all(&bundle).expect("bundle");
		std::fs::write(bundle.join("manifest.json"), CODEX_MANIFEST).expect("manifest");
		std::fs::write(bundle.join("findings.json"), CODEX_FINDINGS).expect("findings");

		let repo_text = repo.to_str().expect("utf8 repo");
		let sarif_text = sarif_path.to_str().expect("utf8 sarif");
		let bundle_text = bundle.to_str().expect("utf8 bundle");
		// Parses the same argv clap sees in `run()`, then calls the same
		// dispatch helper; only the state root is injected.
		let security = |args: &[&str], out: &mut Vec<u8>| {
			let mut argv = vec!["arag", "--cwd", repo_text];
			argv.extend_from_slice(args);
			let cli = parse_cli(argv.iter().map(std::ffi::OsString::from).collect());
			run_security_command(&cli, Some(&state), out)
		};

		let mut out = Vec::new();
		security(
			&["security", "import-sarif", sarif_text, "--scan-id", "secscan_cli01", "--json"],
			&mut out,
		)
		.expect("import-sarif");
		let imported: serde_json::Value = serde_json::from_slice(&out).expect("import json");
		assert_eq!(imported["id"], "secscan_cli01");
		assert_eq!(
			imported["findingIds"]
				.as_array()
				.expect("finding ids")
				.len(),
			1
		);

		let mut out = Vec::new();
		security(
			&["security", "import-codex", bundle_text, "--scan-id", "secscan_cli02", "--json"],
			&mut out,
		)
		.expect("import-codex");
		let imported: serde_json::Value = serde_json::from_slice(&out).expect("codex json");
		assert_eq!(imported["id"], "secscan_cli02");
		assert_eq!(
			imported["findingIds"]
				.as_array()
				.expect("finding ids")
				.len(),
			1
		);

		let mut out = Vec::new();
		security(&["security", "list", "--json"], &mut out).expect("list");
		let listed: serde_json::Value = serde_json::from_slice(&out).expect("list json");
		let ids: Vec<&str> = listed
			.as_array()
			.expect("summaries")
			.iter()
			.filter_map(|summary| summary["id"].as_str())
			.collect();
		assert!(ids.contains(&"secscan_cli01"), "{listed}");
		assert!(ids.contains(&"secscan_cli02"), "{listed}");

		let mut out = Vec::new();
		security(&["security", "show", "secscan_cli01", "--json"], &mut out).expect("show");
		let shown: serde_json::Value = serde_json::from_slice(&out).expect("show json");
		assert_eq!(shown["scan"]["id"], "secscan_cli01");
		assert_eq!(shown["findings"][0]["ruleId"], "rust.unsafe");

		let mut out = Vec::new();
		security(&["security", "show", "secscan_cli02"], &mut out).expect("show text");
		let text = String::from_utf8(out).expect("utf8");
		assert!(text.contains("secscan_cli02 [completed]"), "{text}");
		assert!(text.contains("[src/a.rs:2]"), "{text}");

		let error = security(&["security", "show", "secscan_missing"], &mut Vec::new())
			.expect_err("unknown scan");
		assert_eq!(error.code, aragent::EXIT_FAILURE);
		assert!(error.message.contains("Unknown security scan"), "{}", error.message);

		let error =
			security(&["security", "list", "extra"], &mut Vec::new()).expect_err("list operand");
		assert_eq!(error.code, aragent::EXIT_FAILURE);
		assert!(error.message.contains("takes no operand"), "{}", error.message);

		let missing = root.join("missing.sarif");
		let error =
			security(&["security", "import-sarif", missing.to_str().expect("utf8")], &mut Vec::new())
				.expect_err("missing sarif");
		assert_eq!(error.code, aragent::EXIT_FAILURE);

		let missing_bundle = root.join("missing-bundle");
		let error = security(
			&["security", "import-codex", missing_bundle.to_str().expect("utf8")],
			&mut Vec::new(),
		)
		.expect_err("missing codex bundle");
		assert_eq!(error.code, aragent::EXIT_FAILURE);
		assert!(error.message.contains("Codex Security"), "{}", error.message);

		let _ = std::fs::remove_dir_all(&root);
	}
}
