//! `arag` command-line surface.
//!
//! Flag names, aliases and value domains mirror
//! `packages/coding-agent/src/cli/{flag-tables,args}.ts`.

use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};

use crate::approve::ApprovalMode;
use crate::output::OutputMode;

/// Milliseconds in the supported duration units.
const DURATION_UNITS: [(char, f64); 3] = [('s', 1.0), ('m', 60.0), ('h', 3_600.0)];

/// Every option of the launch surface, shared by the two parsing surfaces:
/// `RawCli` (root, with subcommands) and `LaunchCli` (no subcommands).
#[derive(Debug, Args)]
struct LaunchArgs {
	/// Prompt text; repeated positionals run as sequential turns.
	#[arg(value_name = "PROMPT")]
	prompt: Vec<String>,

	/// Operands given after the `--` end-of-options marker.
	#[arg(last = true, allow_hyphen_values = true, hide = true)]
	trailing: Vec<String>,

	/// Non-interactive single-shot output (the default when a prompt is given).
	#[arg(short = 'p', long)]
	print: bool,

	/// Output format.
	#[arg(long, value_enum, default_value = "text")]
	mode: OutputMode,

	/// Text mode only: also print public provider reasoning before the answer.
	#[arg(long = "print-thoughts")]
	print_thoughts: bool,

	/// Working directory for the session.
	#[arg(long, value_name = "DIR")]
	cwd: Option<PathBuf>,

	/// Additional workspace roots beyond the working directory (repeatable).
	#[arg(long = "add-dir", value_name = "DIR")]
	add_dir: Vec<PathBuf>,

	/// Stay in the home directory instead of switching to a temp dir at startup.
	#[arg(long = "allow-home")]
	allow_home: bool,

	/// Isolated profile for auth, sessions, settings, and caches.
	#[arg(long, value_name = "NAME")]
	profile: Option<String>,

	/// Create a shell shortcut for the selected profile and exit.
	#[arg(long, value_name = "NAME")]
	alias: Option<String>,

	/// Export a session log to standalone HTML and exit; the first positional
	/// operand is the output path.
	#[arg(long, value_name = "SESSION")]
	export: Option<String>,

	/// Model id (`provider/model` or bare id).
	#[arg(long)]
	model: Option<String>,

	/// Comma-separated model patterns defining the session's model scope.
	#[arg(long, value_name = "MODELS", overrides_with = "models")]
	models: Option<String>,

	/// Smol/fast model for lightweight tasks (or `PI_SMOL_MODEL`).
	#[arg(long, value_name = "MODEL")]
	smol: Option<String>,

	/// Slow/reasoning model for thorough analysis (or `PI_SLOW_MODEL`).
	#[arg(long, value_name = "MODEL")]
	slow: Option<String>,

	/// Plan model for architectural planning (or `PI_PLAN_MODEL`).
	#[arg(long, value_name = "MODEL")]
	plan: Option<String>,

	/// Arm the one-way prewalk switch (wins over `prewalk.enabled`).
	#[arg(long = "prewalk", conflicts_with_all = ["plan_yolo", "plan_yolo_into"])]
	prewalk: bool,

	/// Disable prewalk even when the settings enable it.
	#[arg(long = "no-prewalk")]
	no_prewalk: bool,

	/// Model or role to switch to at the first edit/write (default `@smol`).
	#[arg(
		long = "prewalk-into",
		value_name = "MODEL",
		conflicts_with_all = ["plan_yolo", "plan_yolo_into"]
	)]
	prewalk_into: Option<String>,

	/// Force read-only plan mode at start, auto-approve the model's plan, then
	/// switch to the execution target and implement it.
	#[arg(long = "plan-yolo")]
	plan_yolo: bool,

	/// Target model or role for plan-yolo execution (default `@smol`).
	#[arg(long = "plan-yolo-into", value_name = "MODEL")]
	plan_yolo_into: Option<String>,

	/// Enable the passive advisor model for this session.
	#[arg(long = "advisor")]
	advisor: bool,

	/// Private think scratchpad; disables supported native provider reasoning.
	#[arg(long = "external-thinking")]
	external_thinking: bool,

	/// OpenAI service tier: none, auto, default, flex, scale, or priority.
	#[arg(long = "service-tier", value_name = "TIER", value_parser = parse_service_tier)]
	service_tier: Option<String>,


	/// Provider id.
	#[arg(long)]
	provider: Option<String>,

	/// Provider API key (literal, not an env var name).
	#[arg(long = "api-key", value_name = "KEY")]
	api_key: Option<String>,

	/// System prompt text, or a path to a file.
	#[arg(long = "system-prompt", value_name = "TEXT|FILE")]
	system_prompt: Option<String>,

	/// Text or file appended to the system prompt.
	#[arg(long = "append-system-prompt", value_name = "TEXT|FILE")]
	append_system_prompt: Option<String>,

	/// Turn deadline: seconds or a duration such as `5s`, `10m`, `1h`.
	#[arg(long = "max-time", value_name = "DURATION", value_parser = parse_max_time)]
	max_time: Option<Duration>,

	/// Disable every tool.
	#[arg(long = "no-tools")]
	no_tools: bool,

	/// Disable LSP tools, formatting, and diagnostics.
	#[arg(long = "no-lsp")]
	no_lsp: bool,

	/// Disable PTY-based interactive bash execution.
	#[arg(long = "no-pty")]
	no_pty: bool,

	/// Only enable these tools (comma-separated or repeatable).
	#[arg(long, value_delimiter = ',', value_name = "TOOLS")]
	tools: Option<Vec<String>>,

	/// When to ask before running a tool.
	#[arg(long = "approval-mode", value_enum, value_name = "MODE")]
	approval_mode: Option<ApprovalMode>,

	/// Auto-approve every tool (same as `--approval-mode yolo`).
	#[arg(long = "yolo", alias = "auto-approve", conflicts_with = "approval_mode")]
	yolo: bool,

	/// Auto-approve a tool by name (repeatable).
	#[arg(long = "allow", value_name = "TOOL")]
	allow: Vec<String>,

	/// Additional config overlay (repeatable, later files win).
	#[arg(long, value_name = "PATH")]
	config: Vec<PathBuf>,

	/// Resume the newest session in the session directory.
	#[arg(short = 'c', long = "continue")]
	continue_session: bool,

	/// Resume a session (by ID prefix, path, or interactive picker if omitted).
	#[arg(
		short = 'r',
		long = "resume",
		alias = "session",
		num_args = 0..=1,
		default_missing_value = "",
		value_name = "SELECTOR"
	)]
	resume: Option<String>,

	/// Fork an existing session into a new session log.
	#[arg(long = "fork", value_name = "SELECTOR")]
	fork: Option<String>,

	/// Import a Claude Code session into Aragent.
	#[arg(long = "from-claude")]
	from_claude: bool,

	/// Import an OpenAI Codex session into Aragent.
	#[arg(long = "from-codex")]
	from_codex: bool,

	/// Provider-specific session ID.
	#[arg(long = "provider-session-id", value_name = "ID")]
	provider_session_id: Option<String>,

	/// Provider prompt cache key.
	#[arg(long = "prompt-cache-key", value_name = "KEY")]
	prompt_cache_key: Option<String>,

	/// Thinking level: off, minimal, low, medium, high, xhigh, max, or auto.
	#[arg(long, value_name = "LEVEL")]
	thinking: Option<String>,

	/// Disable session title generation.
	#[arg(long = "no-title")]
	no_title: bool,

	/// Directory holding session logs (default: ~/.omp/agent/sessions/omp-cli).
	#[arg(long = "session-dir", value_name = "DIR")]
	session_dir: Option<PathBuf>,

	/// Session id to create or resume.
	#[arg(long = "session-id", value_name = "ID")]
	session_id: Option<String>,

	/// Do not read or write session logs.
	#[arg(long = "no-session")]
	no_session: bool,

	/// Discover no skills.
	#[arg(long = "no-skills")]
	no_skills: bool,

	/// Disable rules discovery and loading.
	#[arg(long = "no-rules")]
	no_rules: bool,

	/// Only load skills matching this glob (comma-separated or repeatable).
	#[arg(long, value_delimiter = ',', value_name = "GLOB")]
	skills: Vec<String>,

	/// Internal marker inserted by the profile bootstrap; never user-facing.
	#[arg(long = "arag-profile-boundary", hide = true)]
	profile_boundary: bool,
}

/// Root parsing surface: the launch options plus the optional subcommand.
#[derive(Debug, Parser)]
#[command(
	name = "arag",
	version,
	about = "aragent headless coding agent",
	long_about = None,
	disable_help_subcommand = true
)]
struct RawCli {
	#[command(flatten)]
	launch: LaunchArgs,

	#[command(subcommand)]
	command: Option<Command>,
}

/// The `launch` surface: the same options with no subcommands at all, so every
/// operand is prompt text and nothing can dispatch.
#[derive(Debug, Parser)]
#[command(name = "arag", version)]
struct LaunchCli {
	#[command(flatten)]
	launch: LaunchArgs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cli {
	/// Prompt text; repeated positionals run as sequential turns.
	pub prompt: Vec<String>,

	/// Attached file arguments (`@file`).
	pub file_args: Vec<String>,

	/// Non-interactive single-shot output (the default when a prompt is given).
	pub print: bool,

	/// Output format.
	pub mode: OutputMode,

	/// Text mode only: also print public provider reasoning before the answer.
	pub print_thoughts: bool,

	/// Working directory for the session.
	pub cwd: Option<PathBuf>,

	/// Additional workspace roots beyond the working directory.
	pub add_dir: Vec<PathBuf>,

	/// Stay in the home directory instead of switching to a temp dir at startup.
	pub allow_home: bool,

	/// Isolated profile for auth, sessions, settings, and caches.
	pub profile: Option<String>,

	/// Create a shell shortcut for the selected profile and exit.
	pub alias: Option<String>,

	/// Export a session log to standalone HTML and exit.
	pub export: Option<String>,

	/// Model id (`provider/model` or bare id).
	pub model: Option<String>,

	/// Model patterns defining the session's model scope.
	pub models: Option<Vec<String>>,

	/// Smol/fast model for lightweight tasks (or `PI_SMOL_MODEL`).
	pub smol: Option<String>,

	/// Slow/reasoning model for thorough analysis (or `PI_SLOW_MODEL`).
	pub slow: Option<String>,

	/// Plan model for architectural planning (or `PI_PLAN_MODEL`).
	pub plan: Option<String>,

	/// Arm the one-way prewalk switch (wins over `prewalk.enabled`).
	pub prewalk: bool,

	/// Disable prewalk even when the settings enable it.
	pub no_prewalk: bool,

	/// Model or role to switch to at the first edit/write (default `@smol`).
	pub prewalk_into: Option<String>,

	/// Force read-only plan mode at start, auto-approve the model's plan, then
	/// switch to the execution target and implement it.
	pub plan_yolo: bool,

	/// Target model or role for plan-yolo execution (default `@smol`).
	pub plan_yolo_into: Option<String>,

	/// Enable the passive advisor model for this session (`--advisor`).
	pub advisor: bool,

	/// Private think scratchpad; disables supported native provider reasoning.
	pub external_thinking: bool,

	/// OpenAI service tier (`none` omits the wire field).
	pub service_tier: Option<String>,


	/// Provider id.
	pub provider: Option<String>,

	/// Provider API key (literal, not an env var name).
	pub api_key: Option<String>,

	/// System prompt text, or a path to a file.
	pub system_prompt: Option<String>,

	/// Text or file appended to the system prompt.
	pub append_system_prompt: Option<String>,

	/// Turn deadline: seconds or a duration such as `5s`, `10m`, `1h`.
	pub max_time: Option<Duration>,

	/// Disable every tool.
	pub no_tools: bool,

	/// Disable LSP tools, formatting, and diagnostics.
	pub no_lsp: bool,

	/// Disable PTY-based interactive bash execution.
	pub no_pty: bool,

	/// Only enable these tools (comma-separated or repeatable).
	pub tools: Option<Vec<String>>,

	/// When to ask before running a tool.
	pub approval_mode: Option<ApprovalMode>,

	/// Auto-approve every tool (same as `--approval-mode yolo`).
	pub yolo: bool,

	/// Auto-approve a tool by name (repeatable).
	pub allow: Vec<String>,

	/// Additional config overlay (repeatable, later files win).
	pub config: Vec<PathBuf>,

	/// Resume the newest session in the session directory.
	pub continue_session: bool,

	/// Resume a session (by ID prefix, path, or interactive picker if omitted).
	pub resume: Option<String>,

	/// Fork an existing session into a new session log.
	pub fork: Option<String>,

	/// Import a Claude Code session into Aragent.
	pub from_claude: bool,

	/// Import an OpenAI Codex session into Aragent.
	pub from_codex: bool,

	/// Provider-specific session ID.
	pub provider_session_id: Option<String>,

	/// Provider prompt cache key.
	pub prompt_cache_key: Option<String>,

	/// Thinking level: off, minimal, low, medium, high, xhigh, max, or auto.
	pub thinking: Option<String>,

	/// Disable session title generation.
	pub no_title: bool,

	/// Directory holding session logs (default: ~/.omp/agent/sessions/omp-cli).
	pub session_dir: Option<PathBuf>,

	/// Session id to create or resume.
	pub session_id: Option<String>,

	/// Do not read or write session logs.
	pub no_session: bool,

	/// Discover no skills.
	pub no_skills: bool,

	/// Disable rules discovery and loading.
	pub no_rules: bool,

	/// Only load skills matching this glob (comma-separated or repeatable).
	pub skills: Vec<String>,

	pub command: Option<Command>,
}

/// Parse an `@file` positional token into a file path according to TS CLI parity.
///
/// Strips leading `@` and, if enclosed in matching quotes (`"` or `'`), strips outer quotes.
#[must_use]
pub fn parse_file_arg(token: &str) -> String {
	let raw_path = token.strip_prefix('@').unwrap_or(token);
	if raw_path.len() > 1 && raw_path.starts_with('"') && raw_path.ends_with('"') {
		raw_path[1..raw_path.len() - 1].to_string()
	} else if raw_path.len() > 1 && raw_path.starts_with('\'') && raw_path.ends_with('\'') {
		raw_path[1..raw_path.len() - 1].to_string()
	} else {
		raw_path.to_string()
	}
}

/// Whether `value` is a canonical 8-4-4-4-12 session UUID, matching TS
/// `SESSION_ID_ARG_RE` (ASCII hex, case-insensitive, exact length).
#[must_use]
pub fn is_session_uuid(value: &str) -> bool {
	let bytes = value.as_bytes();
	bytes.len() == 36
		&& bytes.iter().enumerate().all(|(index, byte)| match index {
			8 | 13 | 18 | 23 => *byte == b'-',
			_ => byte.is_ascii_hexdigit(),
		})
}

/// TS `normalizeContinueSessionArgs`: `--continue <session-uuid>` targets that
/// session instead of continuing the latest one with the UUID as prompt text.
/// An explicit `--resume`/`--fork` wins, and a non-UUID prompt is untouched.
///
/// A sole prompt is the candidate; with several prompt messages only the token
/// immediately after the first literal `-c`/`--continue` counts. The candidate
/// must still match a prompt entry exactly (TS `messages.indexOf`), so a padded
/// token is left alone.
pub fn normalize_continue_session_args(cli: &mut Cli, raw_args: &[std::ffi::OsString]) {
	if !cli.continue_session || cli.resume.is_some() || cli.fork.is_some() {
		return;
	}
	let candidate = if cli.prompt.len() == 1 {
		cli.prompt[0].trim().to_string()
	} else {
		let Some(continue_index) = raw_args.iter().position(|arg| {
			arg.to_str()
				.is_some_and(|text| text == "--continue" || text == "-c")
		}) else {
			return;
		};
		let Some(token) = raw_args.get(continue_index + 1).and_then(|arg| arg.to_str()) else {
			return;
		};
		token.trim().to_string()
	};
	if !is_session_uuid(&candidate) {
		return;
	}
	let Some(index) = cli
		.prompt
		.iter()
		.position(|prompt| prompt.as_str() == candidate.as_str())
	else {
		return;
	};
	cli.resume = Some(candidate);
	cli.continue_session = false;
	cli.prompt.remove(index);
}

impl Cli {
	fn from_launch(raw: LaunchArgs, command: Option<Command>) -> Self {
		let _ = raw.profile_boundary;
		let mut prompt = Vec::new();
		let mut file_args = Vec::new();

		for token in raw.prompt {
			if token.starts_with('@') {
				file_args.push(parse_file_arg(&token));
			} else {
				prompt.push(token);
			}
		}

		// Arguments after `--` are literal positional text (POSIX end-of-options).
		// Everything after `--` remains a prompt message, even if starting with `@`.
		prompt.extend(raw.trailing);

		// TS `--models` setter splits on commas and trims; a repeated flag
		// replaces the earlier scope instead of appending to it.
		let models: Option<Vec<String>> = raw.models.as_deref().map(|value| {
			value
				.split(',')
				.map(str::trim)
				.filter(|pattern| !pattern.is_empty())
				.map(str::to_string)
				.collect()
		});

		Self {
			prompt,
			file_args,
			print: raw.print,
			mode: raw.mode,
			print_thoughts: raw.print_thoughts,
			cwd: raw.cwd,
			add_dir: raw.add_dir,
			allow_home: raw.allow_home,
			profile: raw.profile,
			alias: raw.alias,
			export: raw.export,
			model: raw.model,
			models,
			smol: raw.smol,
			slow: raw.slow,
			plan: raw.plan,
			prewalk: raw.prewalk,
			no_prewalk: raw.no_prewalk,
			prewalk_into: raw.prewalk_into,
			plan_yolo: raw.plan_yolo,
			plan_yolo_into: raw.plan_yolo_into,
			advisor: raw.advisor,
			external_thinking: raw.external_thinking,
			service_tier: raw.service_tier,
			provider: raw.provider,
			api_key: raw.api_key,
			system_prompt: raw.system_prompt,
			append_system_prompt: raw.append_system_prompt,
			max_time: raw.max_time,
			no_tools: raw.no_tools,
			no_lsp: raw.no_lsp,
			no_pty: raw.no_pty,
			tools: raw.tools,
			approval_mode: raw.approval_mode,
			yolo: raw.yolo,
			allow: raw.allow,
			config: raw.config,
			continue_session: raw.continue_session,
			resume: raw.resume,
			fork: raw.fork,
			from_claude: raw.from_claude,
			from_codex: raw.from_codex,
			provider_session_id: raw.provider_session_id,
			prompt_cache_key: raw.prompt_cache_key,
			thinking: raw.thinking,
			no_title: raw.no_title,
			session_dir: raw.session_dir,
			session_id: raw.session_id,
			no_session: raw.no_session,
			no_skills: raw.no_skills,
			no_rules: raw.no_rules,
			skills: raw.skills,
			command,
		}
	}
}

impl CommandFactory for Cli {
	fn command() -> clap::Command {
		RawCli::command()
	}

	fn command_for_update() -> clap::Command {
		RawCli::command_for_update()
	}
}

impl FromArgMatches for Cli {
	fn from_arg_matches(matches: &clap::ArgMatches) -> std::result::Result<Self, clap::Error> {
		let raw = RawCli::from_arg_matches(matches)?;
		Ok(Self::from_launch(raw.launch, raw.command))
	}

	fn from_arg_matches_mut(matches: &mut clap::ArgMatches) -> std::result::Result<Self, clap::Error> {
		let raw = RawCli::from_arg_matches_mut(matches)?;
		Ok(Self::from_launch(raw.launch, raw.command))
	}

	fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> std::result::Result<(), clap::Error> {
		let new = Self::from_arg_matches(matches)?;
		*self = new;
		Ok(())
	}

	fn update_from_arg_matches_mut(
		&mut self,
		matches: &mut clap::ArgMatches,
	) -> std::result::Result<(), clap::Error> {
		let new = Self::from_arg_matches_mut(matches)?;
		*self = new;
		Ok(())
	}
}

impl Parser for Cli {}

/// Known upstream verbs (`packages/coding-agent/src/cli-commands.ts`) that this
/// binary refuses before prompt assembly because they are approved exclusions.
/// The reason is user-facing: an excluded verb must not read like a typo.
const EXCLUDED_VERBS: [(&str, &str); 6] = [
	("git", "the full-screen git TUI is outside the approved boundary; run `git` directly"),
	("install", "plugin and extension installation is outside the approved boundary"),
	("join", "the full-screen join TUI and live WebRTC are outside the approved boundary"),
	("plugin", "plugin and extension execution is outside the approved boundary"),
	(
		"shell",
		"the interactive full-screen shell is outside the approved boundary; run `bash` directly",
	),
	("update", "there is no Android release target to update"),
];

/// Known upstream verbs this binary does not implement yet, including the
/// upstream registry alias `img`.
const MISSING_VERBS: [&str; 15] = [
	"auth-broker",
	"auth-gateway",
	"bench",
	"browser-relay",
	"compress",
	"dry-balance",
	"images",
	"img",
	"if-bench",
	"say",
	"share",
	"ssh",
	"usage",
	"tiny-models",
	"token",
];

/// Rust surfaces that are not TypeScript registry verbs. Every other clap
/// subcommand also exists upstream (`packages/coding-agent/src/cli-commands.ts`),
/// where `resolveCliArgv` hoists it ahead of the default `launch` command.
const RUST_ONLY_VERBS: [&str; 4] = ["repl", "export", "check", "security"];

/// Whether the first operand names a verb the TypeScript runner dispatches.
///
/// `resolveCliArgv` (`packages/coding-agent/src/cli-commands.ts`) hoists any
/// registered subcommand found by `leadingSubcommandIndex` — skipping
/// `--export` plus its value, since `--export` is a `STRING_VALUE_FLAGS`
/// member — so a leading `--export` supplies that command's messages instead of
/// turning the verb into an output path. The registered set is this binary's
/// clap subcommands minus the Rust-only ones, plus the refused upstream verbs.
fn dispatch_verb(command: &clap::Command, verb: &str) -> bool {
	if RUST_ONLY_VERBS.contains(&verb) {
		return false;
	}
	verb == "launch"
		|| EXCLUDED_VERBS.iter().any(|(name, _)| *name == verb)
		|| MISSING_VERBS.contains(&verb)
		|| command
			.get_subcommands()
			.any(|sub| sub.get_name() == verb || sub.get_all_aliases().any(|alias| alias == verb))
}

/// Whether a root `--export` request's first operand dispatches as a subcommand
/// rather than naming the output path.
fn export_operand_dispatches(command: &clap::Command, argv: &[std::ffi::OsString]) -> bool {
	verb_slot(command, argv).is_some_and(|verb| dispatch_verb(command, verb))
}

/// Built `RawCli` command so clap's generated `-h`/`-V` flags are present in
/// `get_arguments()`.
fn raw_cli_command() -> clap::Command {
	let mut command = RawCli::command();
	command.build();
	command
}

/// Refusal for a known upstream verb that would otherwise be absorbed as prompt
/// text, or `None` when argv is not such an invocation.
///
/// A missing verb such as `arag compress` would otherwise parse as the prompt
/// "compress": there is no such clap subcommand, so `main` falls through to the
/// agent runtime and starts config, session, provider, and tool setup for text
/// the user meant as a command.
/// Scanning mirrors the TypeScript `leadingSubcommandIndex`: leading launch flags
/// and the values they consume are skipped (the value category comes from the
/// clap definition, so it cannot drift from the real surface, including combined
/// short flags and attached values), the scan stops at `--` and at `-` (POSIX
/// literal operands), and only exact verb matches refuse. Help and version
/// requests stay with clap's own actions, a root `--export` request owns only
/// Rust-only operands (`repl`, `export`) as its session and output path — a
/// registered verb such as `share` still refuses — and arbitrary prompt text —
/// including a first word that merely resembles a verb — passes through
/// untouched.
pub fn refused_verb_message(argv: &[std::ffi::OsString]) -> Option<String> {
	let command = raw_cli_command();
	if requests_help_or_version(&command, argv, 1) {
		return None;
	}
	let verb = verb_slot(&command, argv)?;
	if let Some((_, reason)) = EXCLUDED_VERBS.iter().find(|(name, _)| *name == verb) {
		return Some(format!(
			"`arag {verb}` is excluded from this build: {reason}. Nothing was started. Pass `--` \
			 before it to send the word as prompt text: `arag -- {verb}`."
		));
	}
	if MISSING_VERBS.contains(&verb) {
		return Some(format!(
			"`arag {verb}` is not implemented in this binary yet; nothing was started. Run `arag \
			 --help` for the commands it does provide, or pass `--` before it to send the word as \
			 prompt text: `arag -- {verb}`."
		));
	}
	None
}

/// Whether startup is read-only: a help/version request on the root or on the
/// subcommand surface, the `doctor` verb, or the hidden `__probe` child that
/// doctor forks. Startup side effects (the legacy `~/.omp` copy in particular)
/// must be skipped for all of them, so neither a help dump nor a read-only
/// doctor run writes to the config root. The probe child re-enters `run()` with
/// this same argv shape, so it must be recognized here rather than by the
/// caller.
pub fn is_read_only_startup(argv: &[std::ffi::OsString]) -> bool {
	let command = raw_cli_command();
	if requests_help_or_version(&command, argv, 1) {
		return true;
	}
	let Some(index) = verb_slot_index(&command, argv) else {
		return false;
	};
	match argv[index].to_str() {
		Some("doctor" | "__probe") => true,
		// `arag launch --help`, `arag repl --version`: the request follows the
		// verb, so clap prints help instead of starting the runtime.
		_ => requests_help_or_version(&command, argv, index + 1),
	}
}

/// Whether the leading flag region requests root `--export <SESSION>`.
///
/// Like the verb scan, the flag/value categories come from the clap surface, so
/// a `--export` used as another flag's value is not a request, and the scan
/// stops at the first operand. The attached form (`--export=log.jsonl`) counts.
fn export_requested(command: &clap::Command, argv: &[std::ffi::OsString]) -> bool {
	let mut index = 1;
	while index < argv.len() {
		let Some(text) = argv[index].to_str() else {
			return false;
		};
		if text == "--" || text == "-" || !text.starts_with('-') {
			return false;
		}
		if text == "--export" || text.starts_with("--export=") {
			return true;
		}
		let next = argv.get(index + 1).and_then(|next| next.to_str());
		index += if flag_consumes_value(command, text, next) { 2 } else { 1 };
	}
	false
}

/// Leading `--help`/`-h`/`--version`/`-V` (also inside a leading short-flag
/// cluster such as `-ph`) belong to clap's help and version actions, so a known
/// verb after them is not refused. The scan stops at the first operand: once a
/// verb or prompt leads, a later `--help` is not a help request (`arag acp --help`
/// refuses `acp`, which this build cannot help with).
///
/// Flag values are skipped with the same clap-derived contract as the verb scan:
/// a `--help` used as a value (`--system-prompt --help`, `-rh`) is not a request,
/// so the verb after it still refuses, while a later token can still be one
/// (`-rh --help acp` shows help).
fn requests_help_or_version(
	command: &clap::Command,
	argv: &[std::ffi::OsString],
	mut index: usize,
) -> bool {
	while index < argv.len() {
		let Some(text) = argv[index].to_str() else {
			return false;
		};
		if text == "--" || text == "-" || !text.starts_with('-') {
			return false; // the leading flag region is over
		}
		if text == "--help" || text == "--version" {
			return true;
		}
		// An attached cluster value ends that flag, not the scan: a later token can
		// still be the help request (`-rh --help acp`).
		if !text.starts_with("--") && short_cluster_help(command, text) {
			return true;
		}
		let next = argv.get(index + 1).and_then(|next| next.to_str());
		index += if flag_consumes_value(command, text, next) { 2 } else { 1 };
	}
	false
}

/// Whether one short-flag token (`-ph`, `-rh`) carries a help/version switch.
/// A switch behind a value-taking flag is that flag's value, not a request
/// (`-rh` is `--resume h`).
fn short_cluster_help(command: &clap::Command, flag: &str) -> bool {
	for short in flag.trim_start_matches('-').chars() {
		let Some(arg) = short_flag(command, short) else {
			return false;
		};
		if !matches!(flag_value_kind(arg), FlagValueKind::Valueless) {
			return false;
		}
		if short == 'h' || short == 'V' {
			return true;
		}
	}
	false
}

/// Parse argv, giving a leading exact `launch` command its own surface.
///
/// `launch` is the TypeScript default command: every token after it is launch
/// surface, so its first operand is prompt text and can never dispatch as a
/// subcommand (`arag launch repl` prompts `repl`, `arag launch acp` prompts `acp`
/// instead of refusing it). That surface is [`LaunchCli`]: the same [`LaunchArgs`]
/// options flattened into a command that declares no subcommands at all, so
/// globals before `launch`, flags around the operand, flag values, and literal
/// `--` all keep their exact meaning. A help/version request in the leading flag
/// region, or at the head of the launch remainder, stays on the root surface so
/// clap prints the real help text (`arag launch --help`, `arag --help launch`).
///
/// A root `--export` request whose first operand is not a dispatching verb is
/// the TS startup fast-path: its operands are the session and output path, so
/// it also parses on the subcommand-free surface. When that operand names a
/// registered verb, the verb dispatches exactly as in `resolveCliArgv`
/// (`arag --export log.jsonl launch` runs `launch` with no messages, so the log's
/// own `.html` sibling is the output; `arag --export log.jsonl models` runs
/// `models`).
///
/// Without a leading `launch` or root `--export` this is exactly
/// [`Cli::parse_from`].
pub fn parse_cli(argv: Vec<std::ffi::OsString>) -> Cli {
	let command = raw_cli_command();
	if requests_help_or_version(&command, &argv, 1) {
		return parse_matches(command, argv);
	}
	// Root `--export <session> [output]`: the TS startup fast-path reads the
	// first operand as the output path. Parse it on the subcommand-free launch
	// surface so a Rust-only output name stays an operand (`arag --export
	// log.jsonl repl` writes `./repl`), but let a registered verb dispatch.
	if export_requested(&command, &argv) && !export_operand_dispatches(&command, &argv) {
		return parse_launch(argv);
	}
	let launch = launch_slot(&command, &argv);
	if let Some(index) = launch {
		if requests_help_or_version(&command, &argv, index + 1) {
			let mut root_argv = Vec::with_capacity(argv.len() - 1);
			root_argv.extend_from_slice(&argv[..index]);
			root_argv.extend_from_slice(&argv[index + 1..]);
			return parse_matches(command, root_argv);
		}
		let mut launch_argv = Vec::with_capacity(argv.len() - 1);
		launch_argv.extend_from_slice(&argv[..index]);
		launch_argv.extend_from_slice(&argv[index + 1..]);
		return parse_launch(launch_argv);
	}
	parse_matches(command, argv)
}

/// Exact leading `launch` command slot, or `None`.
fn launch_slot(command: &clap::Command, argv: &[std::ffi::OsString]) -> Option<usize> {
	let index = verb_slot_index(command, argv)?;
	(argv[index].to_str()? == "launch").then_some(index)
}

/// Parse the launch surface: the shared options, no subcommand slot.
fn parse_launch(argv: Vec<std::ffi::OsString>) -> Cli {
	let matches = LaunchCli::command()
		.try_get_matches_from(argv)
		.unwrap_or_else(|error| error.exit());
	let launch = LaunchCli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
	Cli::from_launch(launch.launch, None)
}

fn parse_matches(command: clap::Command, argv: Vec<std::ffi::OsString>) -> Cli {
	let matches = command
		.try_get_matches_from(argv)
		.unwrap_or_else(|error| error.exit());
	Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit())
}

/// Text of the first positional token on the launch surface, if any.
fn verb_slot<'a>(command: &clap::Command, argv: &'a [std::ffi::OsString]) -> Option<&'a str> {
	verb_slot_index(command, argv).and_then(|index| argv[index].to_str())
}

/// Index of the first positional token on the launch surface, skipping flags and
/// the values they consume.
fn verb_slot_index(command: &clap::Command, argv: &[std::ffi::OsString]) -> Option<usize> {
	positional_index(command, argv, 1)
}

/// Index of the first positional token at or after `start`.
fn positional_index(
	command: &clap::Command,
	argv: &[std::ffi::OsString],
	mut index: usize,
) -> Option<usize> {
	while index < argv.len() {
		let text = argv[index].to_str()?;
		if text == "--" || text == "-" {
			return None;
		}
		if !text.starts_with('-') {
			return Some(index);
		}
		let next = argv.get(index + 1).and_then(|next| next.to_str());
		index += if flag_consumes_value(command, text, next) { 2 } else { 1 };
	}
	None
}

/// How a flag on the clap surface treats the token after it.
enum FlagValueKind {
	/// Boolean switch: consumes nothing.
	Valueless,
	/// `num_args(0..=1)` such as `--resume [<selector>]`: consumes a value-like token.
	Optional,
	/// Required value: consumes the next token even when it looks like a flag.
	Always,
}

/// Whether a flag consumes the next token.
///
/// The category comes from the clap definition. Unknown flags are clap's error,
/// but a value-like successor is still protected so it cannot be mistaken for a
/// verb.
fn flag_consumes_value(command: &clap::Command, flag: &str, next: Option<&str>) -> bool {
	let value_like = next.is_some_and(|next| !next.starts_with('-'));
	if flag.contains('=') {
		return false; // inline `--flag=value`
	}
	if let Some(long) = flag.strip_prefix("--") {
		let Some(arg) = long_flag(command, long) else {
			return value_like;
		};
		return match flag_value_kind(arg) {
			FlagValueKind::Valueless => false,
			FlagValueKind::Optional => value_like,
			FlagValueKind::Always => true,
		};
	}
	let Some(body) = flag.strip_prefix('-') else {
		return value_like;
	};
	// Combined short flags: valueless flags continue the cluster; the first
	// value-taking one takes the rest of the cluster as its attached value
	// (`-rc` is `--resume c`), otherwise it takes the next token (`-pr acp`).
	let mut chars = body.chars();
	while let Some(short) = chars.next() {
		let Some(arg) = short_flag(command, short) else {
			return value_like;
		};
		let kind = flag_value_kind(arg);
		if matches!(kind, FlagValueKind::Valueless) {
			continue;
		}
		if !chars.as_str().is_empty() {
			return false;
		}
		return matches!(kind, FlagValueKind::Always) || value_like;
	}
	false
}

/// Flag on the clap surface named `name`, through its long name or any alias.
fn long_flag<'a>(command: &'a clap::Command, name: &str) -> Option<&'a clap::Arg> {
	command.get_arguments().find(|arg| {
		arg.get_long().is_some_and(|long| long == name)
			|| arg.get_all_aliases().into_iter().flatten().any(|alias| alias == name)
	})
}

/// Flag on the clap surface named `short`, through its short name or any alias.
fn short_flag(command: &clap::Command, short: char) -> Option<&clap::Arg> {
	command.get_arguments().find(|arg| {
		arg.get_short().is_some_and(|name| name == short)
			|| arg.get_all_short_aliases().into_iter().flatten().any(|alias| alias == short)
	})
}

fn flag_value_kind(arg: &clap::Arg) -> FlagValueKind {
	match arg.get_action() {
		clap::ArgAction::SetTrue
		| clap::ArgAction::SetFalse
		| clap::ArgAction::Count
		| clap::ArgAction::Help
		| clap::ArgAction::HelpShort
		| clap::ArgAction::HelpLong
		| clap::ArgAction::Version => FlagValueKind::Valueless,
		clap::ArgAction::Set => match arg.get_num_args() {
			Some(range) if range.min_values() == 0 => FlagValueKind::Optional,
			_ => FlagValueKind::Always,
		},
		_ => FlagValueKind::Always,
	}
}

/// Output format for `arag export`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportFormat {
	Html,
	Json,
	Md,
}

impl ExportFormat {
	#[must_use]
	pub fn extension(self) -> &'static str {
		match self {
			Self::Html => "html",
			Self::Json => "json",
			Self::Md => "md",
		}
	}
}

/// Source format for `arag import`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ImportFormat {
	Auto,
	Bundle,
	#[value(name = "v1")]
	V1,
	#[value(name = "v3")]
	V3,
	Claude,
	Codex,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
	/// Serve the Agent Client Protocol over stdio.
	Acp {
		/// Terminal-auth entry point advertised to ACP clients
		/// (`ACP_TERMINAL_AUTH_FLAG`); no TUI in this build.
		#[arg(long = "acp-terminal-auth", hide = true)]
		terminal_auth: bool,
	},

	/// Read prompts from stdin until `/exit`.
	Repl,

	/// Print a shell completion script (bash, zsh, or fish).
	Completions {
		/// Target shell.
		shell: Option<String>,
	},

	/// Emit dynamic completion candidates (hidden helper used by the scripts).
	#[command(hide = true, name = "__complete", disable_help_flag = true)]
	Complete {
		/// Candidate kind (`models` or `sessions`) and an optional prefix.
		#[arg(value_name = "ARGS", allow_hyphen_values = true, hide = true)]
		args: Vec<String>,
	},

	/// Inspect or unpack the bundled agent definitions.
	Agents {
		/// Action to run (`unpack`); omitted prints help without writing.
		#[arg(value_name = "ACTION")]
		action:      Option<String>,
		/// Unpack into `<project>/<DIR>`.
		#[arg(long, value_name = "DIR")]
		dir:         Option<PathBuf>,
		/// Unpack into the user agent directory.
		#[arg(long)]
		user:        bool,
		/// Unpack into `<project>/.omp/agents`.
		#[arg(long)]
		project:     bool,
		/// Overwrite existing files.
		#[arg(short = 'f', long)]
		force:       bool,
		/// Print machine-readable JSON.
		#[arg(long)]
		json:        bool,
	},

	/// List and search available models.
	Models {
		/// `ls` (default) | `list` | `find` | `refresh` | `<provider>`.
		#[arg(value_name = "ACTION")]
		action:        Option<String>,
		/// Search substring, provider name, or `ls` filter.
		#[arg(value_name = "PATTERN")]
		pattern:       Option<String>,
		/// Print machine-readable JSON.
		#[arg(long)]
		json:          bool,
		/// Load an extension file before listing (repeatable).
		#[arg(short = 'e', long = "extension", value_name = "PATH")]
		extension:     Vec<PathBuf>,
		/// Disable extension discovery (headless builds never discover).
		#[arg(long = "no-extensions")]
		no_extensions: bool,
		/// Load an extra config.yml-style overlay for this run (repeatable).
		#[arg(long, value_name = "PATH")]
		config:        Vec<PathBuf>,
	},

	/// Show what the read tool returns for a path or selector.
	Read {
		/// Path, optional selector, URL, or internal URI.
		#[arg(value_name = "PATH")]
		path: Option<String>,
	},

	/// View, create, edit, search, and delete global/project memory records.
	///
	/// Usage: `arag memory <list|search|get|create|update|delete> [--global|--project] [--context TEXT]`.
	Memory {
		/// Action (`list`, `search`, `get`, `create`, `update`, `delete`, `help`).
		#[arg(value_name = "ACTION")]
		action: Option<String>,
		/// Operands and flags for the action.
		#[arg(value_name = "ARG", trailing_var_arg = true, allow_hyphen_values = true)]
		args:   Vec<String>,
	},

	/// Search files with the same engine and output modes as the grep tool.
	Grep {
		/// Regex pattern to search for.
		#[arg(value_name = "PATTERN")]
		pattern:      Option<String>,
		/// Directory or file to search (default: `.`).
		#[arg(value_name = "PATH")]
		path:         Option<String>,
		/// Filter files by glob pattern.
		#[arg(short = 'g', long, value_name = "GLOB")]
		glob:         Option<String>,
		/// Maximum matches to emit (default: 20).
		#[arg(short = 'l', long, default_value_t = 20, value_name = "N")]
		limit:        u32,
		/// Context lines before and after each match (default: 2).
		#[arg(short = 'C', long, default_value_t = 2, value_name = "N")]
		context:      u32,
		/// Output matched file names only.
		#[arg(short = 'f', long)]
		files:        bool,
		/// Output per-file match counts.
		#[arg(short = 'c', long)]
		count:        bool,
		/// Include files excluded by `.gitignore`.
		#[arg(long = "no-gitignore")]
		no_gitignore: bool,
	},

	/// Inspect and edit settings.
	Config {
		/// `list` (default) | `get` | `set` | `reset` | `path` | `init-xdg`.
		#[arg(value_name = "ACTION")]
		action: Option<String>,
		/// Setting path, such as `compaction.enabled` or `defaultThinkingLevel`.
		#[arg(value_name = "KEY")]
		key:    Option<String>,
		/// Value for `set`; multiple words are joined with spaces.
		#[arg(value_name = "VALUE")]
		value:  Vec<String>,
		/// Print machine-readable JSON.
		#[arg(long)]
		json:   bool,
	},

	/// List or safely reclaim agent-managed worktrees under the worktree base.
	#[command(name = "worktree", alias = "wt")]
	Worktree {
		/// `list` (default) | `clear`.
		#[arg(value_name = "ACTION")]
		action:   Option<String>,
		/// Clear every entry, including live checkouts; live isolation owners,
		/// locked worktrees, and submodule checkouts are still refused.
		#[arg(long)]
		all:      bool,
		/// Print the plan without moving anything (`clear`).
		#[arg(short = 'n', long = "dry-run")]
		dry_run:  bool,
		/// Emit machine-readable JSON.
		#[arg(short = 'j', long)]
		json:     bool,
	},

	/// List and control daemon-supervised background processes.
	Ps {
		/// `list` (default), `info`, `logs`, `stop`, `kill`, or `restart`.
		#[arg(
			value_name = "ACTION",
			value_parser = ["list", "info", "logs", "stop", "kill", "restart"]
		)]
		action:  Option<String>,
		/// Process name (required for every action except `list`).
		#[arg(value_name = "NAME")]
		name:    Option<String>,
		/// List every project and global service scope (list).
		#[arg(short = 'a', long)]
		all:     bool,
		/// Emit machine-readable JSON.
		#[arg(short = 'j', long)]
		json:    bool,
		/// Static listing instead of the interactive monitor (list).
		#[arg(long)]
		plain:   bool,
		/// Target another project directory instead of the current one.
		#[arg(long, value_name = "DIR")]
		dir:     Option<PathBuf>,
		/// Target a machine-global service scope (e.g. `browser-relay`).
		#[arg(long, value_name = "SERVICE")]
		global:  Option<String>,
		/// Keep streaming new output (logs).
		#[arg(short = 'f', long)]
		follow:  bool,
		/// Read from the beginning instead of the tail (logs).
		#[arg(long)]
		head:    bool,
		/// Number of log lines, max 1000 (logs).
		#[arg(short = 'n', long, value_name = "N")]
		lines:   Option<usize>,
		/// Regex filter applied to log lines (logs).
		#[arg(long, value_name = "PATTERN")]
		grep:    Option<String>,
		/// Grace period in seconds before hard kill (stop).
		#[arg(long, value_name = "SECONDS")]
		timeout: Option<u64>,
	},

	/// Web search via the configured SearXNG endpoint (same backend as `web_search`).
	///
	/// Usage: `arag search <query>` or `arag q <query>`. Requires `searxng.endpoint`
	/// or `SEARXNG_ENDPOINT`; no direct HTTP outside `WebSearchTool`.
	#[command(alias = "q")]
	Search {
		/// Search query text (joined when multiple words).
		///
		/// Flags may appear before or after the query; use `--` before a
		/// literal query that starts with `-`.
		#[arg(value_name = "QUERY")]
		query:   Vec<String>,
		/// Restrict results by publication window: day, week, month, year.
		#[arg(long, value_name = "WINDOW")]
		recency: Option<String>,
		/// Maximum number of sources to return.
		#[arg(short = 'l', long, value_name = "N")]
		limit:   Option<u32>,
	},

	/// Export a session as HTML, JSON bundle, or Markdown.
	///
	/// Usage: `arag export <session> [--format html|json|md] [--output <path|->]`.
	Export {
		/// Session file path or id (same selectors as `--resume`).
		#[arg(value_name = "SESSION")]
		session: Option<String>,
		/// Output path; `-` writes JSON/Markdown to stdout.
		#[arg(short = 'o', long = "output", value_name = "PATH")]
		output:  Option<PathBuf>,
		/// Output format (default `html`).
		#[arg(long, value_enum, default_value = "html")]
		format:  ExportFormat,
	},

	/// Import a session from a bundle, JSONL log, Claude, or Codex.
	///
	/// Usage: `arag import <PATH> [--from auto|bundle|v1|v3|claude|codex]`.
	Import {
		/// Source path (bundle/JSONL file, or foreign session id).
		#[arg(value_name = "PATH")]
		path:          PathBuf,
		/// Source format; `auto` sniffs bundles and JSONL headers.
		#[arg(long, value_enum, default_value = "auto")]
		from:          ImportFormat,
		/// Target session directory (default: the cwd session dir).
		#[arg(long, value_name = "DIR")]
		session_dir:   Option<PathBuf>,
		/// Working directory recorded on imported sessions.
		#[arg(long, value_name = "PATH")]
		cwd:           Option<PathBuf>,
		/// Import a child session even when its parent is absent locally.
		#[arg(long)]
		detach_parent: bool,
		/// Print a machine-readable JSON report.
		#[arg(long)]
		json:          bool,
	},

	/// Inspect one session or the whole session database.
	///
	/// Usage: `arag inspect [SESSION] [--db] [--context] [--json]`.
	Inspect {
		/// Session id or path (default: most recent session).
		#[arg(value_name = "SESSION")]
		session: Option<String>,
		/// Report on the whole database instead of one session.
		#[arg(long)]
		db:      bool,
		/// Include the active-branch context token estimate.
		#[arg(long)]
		context: bool,
		/// Print a machine-readable JSON report.
		#[arg(long)]
		json:    bool,
	},

	/// Show session statistics (token usage, tool calls, duration) and exit.
	///
	/// Usage: `arag stats [session]`. Reads via `SessionStore` (no live RPC).
	Stats {
		/// Session file path or id (same selectors as `--resume`); omit for
		/// the most recent session under the cwd session dir.
		#[arg(value_name = "SESSION")]
		session: Option<String>,
	},

	/// Render a session to terminal-friendly plain text and exit.
	///
	/// Usage: `arag render <session> [--output <path>]`. Different from `export`
	/// (HTML); this writes plain text.
	Render {
		/// Session file path or id (same selectors as `--resume`).
		#[arg(value_name = "SESSION")]
		session: Option<String>,
		/// Output path (default: stdout).
		#[arg(short = 'o', long = "output", value_name = "PATH")]
		output:  Option<PathBuf>,
	},

	/// Remove sensitive data (API keys, tokens) from a session log and exit.
	///
	/// Usage: `arag cleanse <session> --confirm`. Requires `--confirm`.
	Cleanse {
		/// Session file path or id (same selectors as `--resume`).
		#[arg(value_name = "SESSION")]
		session: Option<String>,
		/// Required safety gate; without it the command refuses to rewrite.
		#[arg(long)]
		confirm: bool,
	},

	/// Detect project diagnostics and exit without repairing them.
	///
	/// Usage: `arag check [PATH] [--tests] [--checker ID]... [--json]`. Exits 0
	/// when no diagnostics are reported and 1 when any are found.
	Check {
		/// Project directory to check (default: the current directory).
		#[arg(value_name = "PATH")]
		path:    Option<PathBuf>,
		/// Include test files and test-target checkers.
		#[arg(long)]
		tests:   bool,
		/// Restrict execution to this checker id (repeatable).
		#[arg(long, value_name = "ID")]
		checker: Vec<String>,
		/// Print the machine-readable report instead of the text summary.
		#[arg(long)]
		json:    bool,
	},

	/// Stage and commit safely: never sweeps unrelated dirty or untracked files.
	///
	/// Usage: `arag commit [--message MSG] [--dry-run] [--push] [--files PATH]...`.
	/// Requires a git repository. An occupied index is committed as-is; otherwise
	/// only tracked modified files are staged, lockfiles are skipped, and
	/// untracked files need `--all` or `--files`.
	Commit {
		/// Commit message. Skips conventional inference when provided.
		#[arg(short = 'm', long = "message", value_name = "MSG")]
		message:      Option<String>,
		/// Explicit paths to stage instead of every tracked change; repeat the
		/// flag for multiple paths. Hyphen-leading paths are accepted.
		#[arg(long = "files", value_name = "PATH", allow_hyphen_values = true)]
		files:        Vec<PathBuf>,
		/// Stage every change, untracked files included.
		#[arg(long)]
		all:          bool,
		/// Print the plan and proposed message without staging or committing.
		#[arg(long = "dry-run")]
		dry_run:      bool,
		/// Push the current branch after committing.
		#[arg(long)]
		push:         bool,
		/// Accepted for CLI parity; this build never writes a changelog.
		#[arg(long = "no-changelog")]
		no_changelog: bool,
		/// Use the deterministic `update N files` summary.
		#[arg(long)]
		legacy:       bool,
		/// Extra context for the inferred commit message.
		#[arg(short = 'c', long = "context", value_name = "TEXT")]
		context:      Option<String>,
		/// Model override. Accepted for CLI parity; inference stays local.
		#[arg(long = "model", value_name = "MODEL")]
		model:        Option<String>,
	},

	/// Inspect and test Time-Traveling Stream Rules (TTSR).
	///
	/// Loads the embedded `builtin-defaults` set, on-disk native/agent providers,
	/// and configured `config.extensions` rule roots. Marketplace-installed
	/// plugin roots remain an explicit unsupported source in this native runtime.
	Ttsr {
		/// Action: `list` (default), `test`, or `scan`.
		#[arg(value_name = "ACTION", value_parser = ["list", "test", "scan"])]
		action:       Option<String>,
		/// Inline snippet (test) or directory (scan).
		#[arg(value_name = "SNIPPET")]
		snippet:      Option<String>,
		/// Snippet file path, or `-` for stdin (test).
		#[arg(short = 'f', long, value_name = "PATH")]
		file:         Option<String>,
		/// Rule markdown file to test in isolation (skips project rule loading).
		#[arg(short = 'r', long, value_name = "PATH")]
		rule:         Option<PathBuf>,
		/// Match source: `text`, `thinking`, or `tool`.
		#[arg(long, value_name = "SOURCE")]
		source:       Option<String>,
		/// Tool name when source is tool (defaults to edit).
		#[arg(long, value_name = "TOOL")]
		tool:         Option<String>,
		/// Candidate file path for scope/glob matching and AST inference.
		#[arg(short = 'p', long, value_name = "PATH")]
		path:         Option<String>,
		/// Show every evaluated rule, not just triggered ones.
		#[arg(short = 'v', long)]
		verbose:      bool,
		/// Output JSON.
		#[arg(long)]
		json:         bool,
		/// Include files excluded by `.gitignore` (scan).
		#[arg(long = "no-gitignore")]
		no_gitignore: bool,
		/// Maximum file size to scan in bytes; 0 disables the limit (scan).
		#[arg(long = "max-bytes", value_name = "N")]
		max_bytes:    Option<u64>,
	},

	/// Inspect or change workspace trust for project hook/MCP surfaces.
	///
	/// Usage: `arag trust [grant|revoke|list|status] [PATH] [--json]`.
	/// A bare `arag trust` reports the status of the current directory.
	Trust {
		/// Action: `status` (default), `grant`, `revoke`, or `list`.
		#[arg(value_name = "ACTION", value_parser = ["grant", "revoke", "list", "status"])]
		action: Option<String>,
		/// Workspace path to grant, revoke, or inspect (default: current dir).
		#[arg(value_name = "PATH")]
		path:   Option<PathBuf>,
		/// Print machine-readable JSON.
		#[arg(long)]
		json:   bool,
	},

	/// Render a headless tool-lifecycle preview to stdout (ANSI/plain).
	///
	/// This is a deterministic preview of the native tool catalog's call/result
	/// states, not a byte-for-byte TypeScript `ToolExecutionComponent` render.
	Gallery {
		/// Render a single tool by name.
		#[arg(short = 't', long, value_name = "TOOL")]
		tool:     Option<String>,
		/// Render only the given lifecycle state(s).
		#[arg(short = 's', long = "state", value_name = "STATE")]
		state:    Vec<String>,
		/// Render width in columns (clamped to 40..=200).
		#[arg(short = 'w', long, value_name = "N")]
		width:    Option<usize>,
		/// Render the expanded variant of each renderer.
		#[arg(short = 'e', long)]
		expanded: bool,
		/// Strip ANSI styling from the output.
		#[arg(long)]
		plain:    bool,
	},

	/// View reported tool issues from automated QA.
	Grievances {
		/// Action: `list` (default). Destructive actions are not in this build.
		#[arg(value_name = "ACTION", value_parser = ["list"])]
		action: Option<String>,
		/// Number of recent issues to show.
		#[arg(short = 'n', long, default_value_t = 20, value_name = "N")]
		limit:  u32,
		/// Filter by tool name.
		#[arg(short = 't', long, value_name = "TOOL")]
		tool:   Option<String>,
		/// Output as JSON.
		#[arg(short = 'j', long)]
		json:   bool,
	},

	/// Import external security results or inspect the project security store.
	///
	/// Usage: `arag security import-sarif <PATH>`, `import-codex <DIR>`,
	/// `list`, or `show <SCAN_ID>`. Imports write the same project store
	/// native scans use; `--repo` selects the repository root (default: the
	/// current directory's git worktree).
	Security {
		/// `import-sarif`, `import-codex`, `list`, or `show`.
		#[arg(
			value_name = "ACTION",
			value_parser = ["import-sarif", "import-codex", "list", "show"]
		)]
		action:  String,
		/// SARIF file, Codex bundle directory, or scan id (`show`).
		#[arg(value_name = "TARGET")]
		target:  Option<PathBuf>,
		/// Repository root (default: the current directory's git worktree).
		#[arg(long, value_name = "DIR")]
		repo:    Option<PathBuf>,
		/// Fixed scan id for imports (default: a fresh `secscan_...`).
		#[arg(long = "scan-id", value_name = "ID")]
		scan_id: Option<String>,
		/// Print machine-readable JSON.
		#[arg(long)]
		json:    bool,
	},

	/// On-disk storage maintenance (dry-run unless `--apply`).
	Gc {
		/// Apply changes (default is dry-run).
		#[arg(long)]
		apply:                 bool,
		/// Output JSON.
		#[arg(long)]
		json:                  bool,
		/// Agent directory to maintain.
		#[arg(long = "agent-dir", value_name = "DIR")]
		agent_dir:             Option<PathBuf>,
		/// Sweep unreferenced blobs.
		#[arg(long)]
		blobs:                 bool,
		/// Archive cold sessions.
		#[arg(long)]
		archive:               bool,
		/// Report history/model database WAL files.
		#[arg(long)]
		wal:                   bool,
		/// Minimum session age before archiving.
		#[arg(long = "cold-archive-after-days", value_name = "N")]
		cold_archive_after_days: Option<u32>,
		/// Always keep this many newest sessions active.
		#[arg(long = "retain-newest-global", value_name = "N")]
		retain_newest_global:  Option<u32>,
		/// Always keep this many newest sessions per cwd active.
		#[arg(long = "retain-newest-per-cwd", value_name = "N")]
		retain_newest_per_cwd: Option<u32>,
	},

	/// Diagnose local runtime state without modifying it.
	///
	/// Opens session and credential databases read-only, checks schema
	/// integrity, unfinished work, redaction, artifacts, config, locks, file
	/// permissions, and provider environment presence. Never prints secret
	/// values. Exit codes: `0` clean, `1` findings present, `2` I/O or
	/// argument validation error.
	///
	/// `--fix` is limited to safe non-destructive repairs. Data modification
	/// requires explicit opt-in: `--prune-artifacts --yes` deletes artifact
	/// files, and `--redact-legacy --backup <PATH> --yes` rewrites stored text
	/// after writing a database backup.
	Doctor {
		/// Apply safe non-destructive repairs (WAL checkpoint, dead gc.lock and
		/// broker lease cleanup, permission fixes). Never deletes advisory lock
		/// files or relinks artifacts by filename.
		#[arg(long)]
		fix:             bool,
		/// Output a structured JSON report instead of the section report.
		#[arg(long)]
		json:            bool,
		/// Session storage root to scan instead of the default agent sessions
		/// directory.
		#[arg(long = "session-dir", value_name = "DIR")]
		session_dir:     Option<PathBuf>,
		/// Delete artifacts eligible for pruning; requires `--yes`.
		#[arg(long = "prune-artifacts")]
		prune_artifacts: bool,
		/// Rewrite stored history that still contains redactable secrets;
		/// requires `--backup` and `--yes`.
		#[arg(long = "redact-legacy")]
		redact_legacy:   bool,
		/// Database backup path written before `--redact-legacy` modifies
		/// anything.
		#[arg(long, value_name = "PATH")]
		backup:          Option<PathBuf>,
		/// Confirm a data-modifying operation (`--prune-artifacts` or
		/// `--redact-legacy`).
		#[arg(long)]
		yes:             bool,
		/// Discard the cached Android runtime capability probe profile.
		#[arg(long = "reset-probes")]
		reset_probes:    bool,
	},

	/// Hidden child entry point for one fork-isolated syscall capability probe.
	///
	/// Never called by users: `arag doctor` spawns it with a short timeout so a
	/// single `SIGSYS` cannot abort the remaining probes. Exit codes are the
	/// `PROBE_*` constants in `aragent::doctor`; informational output is
	/// suppressed.
	#[command(hide = true, name = "__probe", disable_help_flag = true)]
	InternalProbe {
		/// Probe name (`pidfd_open`, `landlock_create_ruleset`,
		/// `seccomp_unotify`, `unshare_user`).
		#[arg(value_name = "SYSCALL", allow_hyphen_values = true)]
		syscall: String,
	},

	/// Run onboarding setup or check optional dependencies.
	///
	/// `setup python` executes the configured/discovered interpreter for the
	/// availability probe. That interpreter runs with the user's permissions and
	/// may execute startup hooks from the project; run it only in trusted
	/// projects. The CLI itself does not install, download, or mutate files.
	/// `setup speech` reports cache presence separately from `ready`; readiness
	/// requires a verified execution backend and is false when none exists.
	Setup {
		/// Component: `python` or `speech`.
		#[arg(value_name = "COMPONENT")]
		component: Option<String>,
		/// Check whether dependencies are installed without installing.
		#[arg(short = 'c', long)]
		check:     bool,
		/// Output status as JSON.
		#[arg(long)]
		json:      bool,
	},
}


/// Parse `--max-time`: positive seconds or `<number>{s,m,h}`.
pub fn parse_max_time(raw: &str) -> std::result::Result<Duration, String> {
	let text = raw.trim();
	let invalid = || {
		format!(
			"Invalid --max-time value: {raw:?}. Expected a positive number of seconds or \
			 duration like \"5s\", \"10m\", \"1h\"."
		)
	};
	let (number, multiplier) = match text.chars().last() {
		Some(unit) => match DURATION_UNITS
			.iter()
			.find(|(candidate, _)| *candidate == unit)
		{
			Some((_, multiplier)) => (&text[..text.len() - unit.len_utf8()], *multiplier),
			None => (text, 1.0),
		},
		None => return Err(invalid()),
	};
	let value: f64 = number.trim().parse().map_err(|_| invalid())?;
	if !value.is_finite() || value <= 0.0 {
		return Err(invalid());
	}
	let seconds = value * multiplier;
	if !seconds.is_finite() || seconds <= 0.0 {
		return Err(invalid());
	}
	Ok(Duration::from_secs_f64(seconds))
}

const SERVICE_TIER_VALUES: &[&str] = &["none", "auto", "default", "flex", "scale", "priority"];

/// Parse `--service-tier`: strict OpenAI setting enum (TS `SERVICE_TIER_OPENAI_VALUES`).
pub fn parse_service_tier(raw: &str) -> std::result::Result<String, String> {
	if SERVICE_TIER_VALUES.contains(&raw) {
		return Ok(raw.to_string());
	}
	Err(format!(
		"Invalid --service-tier value: {raw:?}. Expected one of: {}.",
		SERVICE_TIER_VALUES.join(", ")
	))
}


#[cfg(test)]
mod tests {
	use super::*;

	fn parse(args: &[&str]) -> Cli {
		Cli::try_parse_from(args).expect("parse")
	}

	const UUID: &str = "019EA530-FFFF-7000-8000-000000000000";

	fn raw(args: &[&str]) -> Vec<std::ffi::OsString> {
		args.iter().map(std::ffi::OsString::from).collect()
	}

	#[test]
	fn read_only_startup_covers_help_version_and_doctor() {
		for args in [
			&["arag", "--help"][..],
			&["arag", "-h"],
			&["arag", "--version"],
			&["arag", "-V"],
			&["arag", "doctor"],
			&["arag", "doctor", "--json"],
			&["arag", "--continue", "doctor"],
			&["arag", "__probe", "cpu"],
			&["arag", "launch", "--help"],
			&["arag", "repl", "--help"],
			&["arag", "launch", "--version"],
		] {
			assert!(is_read_only_startup(&raw(args)), "{args:?}");
		}

		for args in [
			&["arag"][..],
			&["arag", "say hi"],
			&["arag", "launch"],
			&["arag", "launch", "doctor"],
			&["arag", "--", "doctor"],
			&["arag", "--model", "doctor"],
			&["arag", "--resume", "doctor"],
			&["arag", "--cwd", "doctor"],
		] {
			assert!(!is_read_only_startup(&raw(args)), "{args:?}");
		}
	}

	#[test]
	fn advisor_flag_reaches_the_parsed_cli() {
		let cli = parse(&["arag", "--advisor", "--mode", "text", "say hi"]);
		assert!(cli.advisor);
		assert_eq!(cli.prompt, ["say hi"]);
	}

	#[test]
	fn advisor_flag_parses_after_mode_text() {
		let cli = parse(&[
			"arag",
			"--no-tools",
			"--no-title",
			"--mode",
			"text",
			"--advisor",
			"say hi",
		]);
		assert_eq!(cli.mode, OutputMode::Text);
		assert!(cli.advisor);
		assert_eq!(cli.prompt, ["say hi"]);
	}

	#[test]
	fn session_uuid_detection_matches_ts_pattern() {
		assert!(is_session_uuid("019ea530-ffff-7000-8000-000000000000"));
		assert!(is_session_uuid("019EA530-FFFF-7000-8000-000000000000"));
		assert!(!is_session_uuid("019ea530-ffff-7000-8000-00000000000"));
		assert!(!is_session_uuid("019ea530-ffff-7000-8000-0000000000000"));
		assert!(!is_session_uuid("019ea530-ffff-7000-8000-00000000000g"));
		assert!(!is_session_uuid("019ea530ffff70008000000000000000"));
		assert!(!is_session_uuid("019ea530-ffff-7000-8000-00000000000-"));
		assert!(!is_session_uuid("summarize the diff"));
	}

	#[test]
	fn continue_with_session_uuid_resumes_that_session() {
		let cli_args = ["arag", "--continue", UUID, "--no-title"];
		let mut cli = parse(&["arag", "--continue", UUID, "--no-title"]);
		assert!(cli.continue_session);
		normalize_continue_session_args(&mut cli, &raw(&cli_args));
		assert!(!cli.continue_session);
		assert_eq!(cli.resume.as_deref(), Some(UUID));
		assert!(cli.prompt.is_empty());
	}

	#[test]
	fn continue_non_uuid_prompt_stays_prompt() {
		let cli_args = ["arag", "--continue", "summarize the diff"];
		let mut cli = parse(&cli_args);
		normalize_continue_session_args(&mut cli, &raw(&cli_args));
		assert!(cli.continue_session);
		assert_eq!(cli.resume, None);
		assert_eq!(cli.prompt, ["summarize the diff"]);
	}

	#[test]
	fn continue_bare_stays_latest() {
		let mut bare = parse(&["arag", "--continue"]);
		normalize_continue_session_args(&mut bare, &raw(&["arag", "--continue"]));
		assert!(bare.continue_session);
		assert!(bare.resume.is_none());
		assert!(bare.prompt.is_empty());
	}

	#[test]
	fn continue_selector_comes_only_from_token_after_first_continue_flag() {
		// Multi-message branch: the token after `-c` is the session; the
		// follow-up prompt stays.
		let follow_args = ["arag", "-c", UUID, "follow up"];
		let mut follow = parse(&follow_args);
		normalize_continue_session_args(&mut follow, &raw(&follow_args));
		assert!(!follow.continue_session);
		assert_eq!(follow.resume.as_deref(), Some(UUID));
		assert_eq!(follow.prompt, ["follow up"]);

		// `-c more <uuid>`: the UUID later in argv is never selected.
		let other_args = ["arag", "-c", "more", UUID];
		let mut other = parse(&other_args);
		normalize_continue_session_args(&mut other, &raw(&other_args));
		assert!(other.continue_session);
		assert_eq!(other.resume, None);
		assert_eq!(other.prompt, ["more", UUID]);

		// `-c --print <uuid> follow`: a flag sits immediately after `-c`.
		let flag_args = ["arag", "-c", "--print", UUID, "follow"];
		let mut flag_after = parse(&flag_args);
		normalize_continue_session_args(&mut flag_after, &raw(&flag_args));
		assert!(flag_after.continue_session);
		assert_eq!(flag_after.resume, None);
		assert_eq!(flag_after.prompt, [UUID, "follow"]);

		// `arag <uuid> -c follow`: scan starts at the first literal `-c`, not at
		// the first UUID-shaped prompt.
		let before_args = ["arag", UUID, "-c", "follow"];
		let mut before = parse(&before_args);
		normalize_continue_session_args(&mut before, &raw(&before_args));
		assert!(before.continue_session);
		assert_eq!(before.resume, None);
		assert_eq!(before.prompt, [UUID, "follow"]);

		// The bootstrap sentinel is not skipped when it follows `-c`.
		let sentinel_args = ["arag", "-c", "--arag-profile-boundary", UUID, "follow"];
		let mut sentinel = parse(&["arag", "-c", UUID, "follow"]);
		normalize_continue_session_args(&mut sentinel, &raw(&sentinel_args));
		assert!(sentinel.continue_session);
		assert_eq!(sentinel.resume, None);
		assert_eq!(sentinel.prompt, [UUID, "follow"]);
	}

	#[test]
	fn continue_padded_selector_token_is_not_rewritten() {
		let padded = format!("  {UUID}  ");
		let sole_args = ["arag", "--continue", padded.as_str()];
		let mut sole = parse(&sole_args);
		normalize_continue_session_args(&mut sole, &raw(&sole_args));
		assert!(sole.continue_session);
		assert_eq!(sole.resume, None);
		assert_eq!(sole.prompt, [padded.as_str()]);

		let follow_args = ["arag", "-c", padded.as_str(), "follow"];
		let mut follow = parse(&follow_args);
		normalize_continue_session_args(&mut follow, &raw(&follow_args));
		assert!(follow.continue_session);
		assert_eq!(follow.resume, None);
		assert_eq!(follow.prompt, [padded.as_str(), "follow"]);
	}

	#[test]
	fn explicit_resume_or_fork_is_never_overridden() {
		let resumed_args = ["arag", "--continue", "--resume", "abc", UUID];
		let mut resumed = parse(&resumed_args);
		normalize_continue_session_args(&mut resumed, &raw(&resumed_args));
		assert!(resumed.continue_session);
		assert_eq!(resumed.resume.as_deref(), Some("abc"));
		assert_eq!(resumed.prompt, [UUID]);

		let forked_args = ["arag", "--continue", "--fork", "abc", UUID];
		let mut forked = parse(&forked_args);
		normalize_continue_session_args(&mut forked, &raw(&forked_args));
		assert!(forked.continue_session);
		assert_eq!(forked.fork.as_deref(), Some("abc"));
		assert_eq!(forked.prompt, [UUID]);
	}

	#[test]
	fn positional_prompt_and_defaults() {
		let cli = parse(&["arag", "fix", "the", "build"]);
		assert_eq!(cli.prompt, ["fix", "the", "build"]);
		assert!(!cli.print);
		assert_eq!(cli.mode, OutputMode::Text);
		assert_eq!(cli.approval_mode, None);
		assert!(cli.command.is_none());
	}

	#[test]
	fn positional_file_args_separated_from_prompt() {
		let cli = parse(&["arag", "@first.rs", "explain this", "@second.rs", "and that"]);
		assert_eq!(cli.file_args, ["first.rs", "second.rs"]);
		assert_eq!(cli.prompt, ["explain this", "and that"]);
	}

	#[test]
	fn positional_file_args_strip_outer_quotes_according_to_ts() {
		let cli = parse(&[
			"arag",
			r#"@"path with spaces/file.txt""#,
			r#"@'another space/path.txt'"#,
			r#"@"quotes'inside.rs""#,
			r#"@'double"inside.rs'"#,
			r#"@"unclosed.rs"#,
			r#"@unclosed""#,
			"@",
			r#"@"""#,
			r#"@''"#,
			r#"@"a""#,
			r#"@""#,
			r#"@'"#,
			"@@double.rs",
		]);
		assert_eq!(
			cli.file_args,
			[
				"path with spaces/file.txt",
				"another space/path.txt",
				"quotes'inside.rs",
				r#"double"inside.rs"#,
				r#""unclosed.rs"#,
				r#"unclosed""#,
				"",
				"",
				"",
				"a",
				r#"""#,
				"'",
				"@double.rs",
			]
		);
		assert!(cli.prompt.is_empty());
	}

	#[test]
	fn posix_separator_keeps_at_prefixed_tokens_as_prompts() {
		let cli = parse(&["arag", "@before.rs", "first", "--", "@after.rs", "second", "--model", "opus"]);
		assert_eq!(cli.file_args, ["before.rs"]);
		assert_eq!(cli.prompt, ["first", "@after.rs", "second", "--model", "opus"]);
		assert!(cli.model.is_none());

		let bare_separator = parse(&["arag", "--", "hello"]);
		assert_eq!(bare_separator.prompt, ["hello"]);
		assert!(bare_separator.file_args.is_empty());
	}

	#[test]
	fn option_values_starting_with_at_are_not_intercepted_as_file_args() {
		let cli = parse(&[
			"arag",
			"--model",
			"@custom-model",
			"--append-system-prompt",
			"@system.md",
			"--allow",
			"@bash",
			"--allow",
			"@read",
			"--resume",
			"@session-id",
			"@actual_file.rs",
			"prompt text",
		]);
		assert_eq!(cli.model.as_deref(), Some("@custom-model"));
		assert_eq!(cli.append_system_prompt.as_deref(), Some("@system.md"));
		assert_eq!(cli.allow, ["@bash", "@read"]);
		assert_eq!(cli.resume.as_deref(), Some("@session-id"));
		assert_eq!(cli.file_args, ["actual_file.rs"]);
		assert_eq!(cli.prompt, ["prompt text"]);
	}

	#[test]
	fn lone_hyphen_remains_prompt_message() {
		let cli = parse(&["arag", "@file.rs", "-"]);
		assert_eq!(cli.file_args, ["file.rs"]);
		assert_eq!(cli.prompt, ["-"]);
	}

	#[test]
	fn flags_follow_typescript_names() {
		let cli = parse(&[
			"arag",
			"-p",
			"--mode",
			"json",
			"--cwd",
			"/work",
			"--model",
			"openai/gpt-5",
			"--provider",
			"openai",
			"--api-key",
			"sk-test",
			"--system-prompt",
			"prompt.md",
			"--append-system-prompt",
			"more",
			"--max-time",
			"10m",
			"--no-tools",
			"--approval-mode",
			"yolo",
			"--allow",
			"read",
			"--allow",
			"bash",
			"--config",
			"a.yml",
			"--config",
			"b.yml",
			"--no-skills",
			"hello",
		]);
		assert!(cli.print);
		assert_eq!(cli.mode, OutputMode::Json);
		assert_eq!(cli.cwd, Some(PathBuf::from("/work")));
		assert_eq!(cli.model.as_deref(), Some("openai/gpt-5"));
		assert_eq!(cli.provider.as_deref(), Some("openai"));
		assert_eq!(cli.api_key.as_deref(), Some("sk-test"));
		assert_eq!(cli.system_prompt.as_deref(), Some("prompt.md"));
		assert_eq!(cli.append_system_prompt.as_deref(), Some("more"));
		assert_eq!(cli.max_time, Some(Duration::from_mins(10)));
		assert!(cli.no_tools);
		assert_eq!(cli.approval_mode, Some(ApprovalMode::Yolo));
		assert_eq!(cli.allow, ["read", "bash"]);
		assert_eq!(cli.config, [PathBuf::from("a.yml"), PathBuf::from("b.yml")]);
		assert!(cli.no_skills);
		assert_eq!(cli.prompt, ["hello"]);
	}

	#[test]
	fn workspace_and_policy_flags_parse() {
		let cli = parse(&[
			"arag",
			"--add-dir",
			"one",
			"--add-dir",
			"/two",
			"--allow-home",
			"--no-pty",
			"--no-rules",
			"--models",
			" a, b ,c",
			"hello",
		]);
		assert_eq!(cli.add_dir, [PathBuf::from("one"), PathBuf::from("/two")]);
		assert!(cli.allow_home);
		assert!(cli.no_pty);
		assert!(cli.no_rules);
		assert_eq!(
			cli.models.as_deref(),
			Some(["a".to_string(), "b".to_string(), "c".to_string()].as_slice())
		);
		assert_eq!(cli.prompt, ["hello"]);

		let bare = parse(&["arag"]);
		assert!(bare.add_dir.is_empty());
		assert!(!bare.allow_home);
		assert!(!bare.no_pty);
		assert!(!bare.no_rules);
		assert!(bare.models.is_none());

		// A repeated `--models` replaces the earlier scope (TS setter).
		let replaced = parse(&["arag", "--models", "first", "--models", "second,third"]);
		assert_eq!(
			replaced.models.as_deref(),
			Some(["second".to_string(), "third".to_string()].as_slice())
		);
	}

	#[test]
	fn profile_and_alias_flags_parse() {
		let cli = parse(&["arag", "--profile", "work", "--alias", "wk", "hello"]);
		assert_eq!(cli.profile.as_deref(), Some("work"));
		assert_eq!(cli.alias.as_deref(), Some("wk"));
		assert_eq!(cli.prompt, ["hello"]);
		assert!(Cli::try_parse_from(["arag", "--profile"]).is_err());
		assert!(Cli::try_parse_from(["arag", "--alias"]).is_err());
	}

	#[test]
	fn bootstrap_boundary_keeps_the_next_token_positional() {
		let cli = parse(&["arag", "--resume", "--arag-profile-boundary", "work"]);
		assert_eq!(cli.resume.as_deref(), Some(""));
		assert_eq!(cli.prompt, ["work"]);
	}

	#[test]
	fn skills_accept_comma_separated_globs() {
		let cli = parse(&["arag", "--skills", "review,test*"]);
		assert_eq!(cli.skills, ["review", "test*"]);
	}

	#[test]
	fn repl_subcommand_and_approval_modes() {
		assert!(matches!(parse(&["arag", "repl"]).command, Some(Command::Repl)));
		for (raw, expected) in [
			("always-ask", ApprovalMode::AlwaysAsk),
			("write", ApprovalMode::Write),
			("yolo", ApprovalMode::Yolo),
		] {
			let cli = parse(&["arag", "--approval-mode", raw]);
			assert_eq!(cli.approval_mode, Some(expected));
		}
		assert!(Cli::try_parse_from(["arag", "--approval-mode", "sometimes"]).is_err());
		assert!(parse(&["arag", "--yolo"]).yolo);
		assert!(parse(&["arag", "--auto-approve"]).yolo);
		assert!(Cli::try_parse_from(["arag", "--yolo", "--approval-mode", "yolo"]).is_err());
	}

	#[test]
	fn completion_subcommands_parse() {
		assert_eq!(
			parse(&["arag", "completions", "bash"]).command,
			Some(Command::Completions { shell: Some("bash".to_string()) })
		);
		assert_eq!(
			parse(&["arag", "completions"]).command,
			Some(Command::Completions { shell: None })
		);
		let Some(Command::Complete { args }) = parse(&["arag", "__complete", "models", "--", "gp"]).command
		else {
			panic!("__complete must parse as the hidden completion helper");
		};
		let args: Vec<&str> =
			args.iter().map(String::as_str).filter(|arg| *arg != "--").collect();
		assert_eq!(args, ["models", "gp"]);
	}

	#[test]
	fn agents_subcommand_parses_unpack_flags() {
		assert_eq!(
			parse(&["arag", "agents"]).command,
			Some(Command::Agents {
				action:  None,
				dir:     None,
				user:    false,
				project: false,
				force:   false,
				json:    false,
			})
		);
		assert_eq!(
			parse(&["arag", "agents", "unpack", "--project", "--force", "--json"]).command,
			Some(Command::Agents {
				action:  Some("unpack".to_string()),
				dir:     None,
				user:    false,
				project: true,
				force:   true,
				json:    true,
			})
		);
		assert_eq!(
			parse(&["arag", "agents", "unpack", "--dir", "tmp/agents"]).command,
			Some(Command::Agents {
				action:  Some("unpack".to_string()),
				dir:     Some(PathBuf::from("tmp/agents")),
				user:    false,
				project: false,
				force:   false,
				json:    false,
			})
		);
	}

	#[test]
	fn read_and_grep_subcommands_parse() {
		assert_eq!(
			parse(&["arag", "read", "src/foo.ts:50-100"]).command,
			Some(Command::Read { path: Some("src/foo.ts:50-100".to_string()) })
		);
		// Missing operands reach the command bodies so they exit 1 with the
		// TS CLI's message instead of clap's exit 2.
		assert_eq!(parse(&["arag", "read"]).command, Some(Command::Read { path: None }));
		assert_eq!(
			parse(&["arag", "memory", "create", "--global", "keep answers terse"]).command,
			Some(Command::Memory {
				action: Some("create".to_string()),
				args:   vec!["--global".to_string(), "keep answers terse".to_string()],
			})
		);
		assert_eq!(
			parse(&["arag", "memory"]).command,
			Some(Command::Memory { action: None, args: Vec::new() })
		);
		assert_eq!(
			parse(&["arag", "grep"]).command,
			Some(Command::Grep {
				pattern:      None,
				path:         None,
				glob:         None,
				limit:        20,
				context:      2,
				files:        false,
				count:        false,
				no_gitignore: false,
			})
		);
		assert_eq!(
			parse(&[
				"arag", "grep", "TODO", "src", "-g", "*.rs", "-l", "5", "-C", "3", "-f", "-c",
				"--no-gitignore",
			])
			.command,
			Some(Command::Grep {
				pattern:      Some("TODO".to_string()),
				path:         Some("src".to_string()),
				glob:         Some("*.rs".to_string()),
				limit:        5,
				context:      3,
				files:        true,
				count:        true,
				no_gitignore: true,
			})
		);
	}

	#[test]
	fn search_and_export_subcommands_parse() {
		assert_eq!(
			parse(&["arag", "search", "rust", "async"]).command,
			Some(Command::Search {
				query:   vec!["rust".to_string(), "async".to_string()],
				recency: None,
				limit:   None,
			})
		);
		assert_eq!(
			parse(&["arag", "q", "--recency", "week", "-l", "5", "latest"]).command,
			Some(Command::Search {
				query:   vec!["latest".to_string()],
				recency: Some("week".to_string()),
				limit:   Some(5),
			})
		);
		assert_eq!(
			parse(&["arag", "export", "session.jsonl", "--output", "out.html"]).command,
			Some(Command::Export {
				session: Some("session.jsonl".to_string()),
				output:  Some(PathBuf::from("out.html")),
				format:  ExportFormat::Html,
			})
		);
		assert_eq!(
			parse(&["arag", "export"]).command,
			Some(Command::Export {
				session: None,
				output:  None,
				format:  ExportFormat::Html,
			})
		);
	}

	#[test]
	fn search_flags_parse_before_and_after_query() {
		// Flags before the query.
		assert_eq!(
			parse(&["arag", "search", "--limit", "3", "rust", "async"]).command,
			Some(Command::Search {
				query:   vec!["rust".to_string(), "async".to_string()],
				recency: None,
				limit:   Some(3),
			})
		);
		// Flags after the query: `--limit` must not be swallowed into `query`.
		assert_eq!(
			parse(&["arag", "search", "rust", "async", "--limit", "3"]).command,
			Some(Command::Search {
				query:   vec!["rust".to_string(), "async".to_string()],
				recency: None,
				limit:   Some(3),
			})
		);
		// Short flag after the query.
		assert_eq!(
			parse(&["arag", "q", "rust", "-l", "2"]).command,
			Some(Command::Search {
				query:   vec!["rust".to_string()],
				recency: None,
				limit:   Some(2),
			})
		);
		// `--` keeps hyphen-leading words literal, including after flags.
		assert_eq!(
			parse(&["arag", "search", "--limit", "4", "--", "-rust", "--not-a-flag"]).command,
			Some(Command::Search {
				query:   vec!["-rust".to_string(), "--not-a-flag".to_string()],
				recency: None,
				limit:   Some(4),
			})
		);
	}

	#[test]
	fn import_and_inspect_subcommands_parse() {
		assert_eq!(
			parse(&[
				"arag", "import", "x.json", "--from", "bundle", "--session-dir", "s",
				"--cwd", "/w", "--detach-parent", "--json",
			])
			.command,
			Some(Command::Import {
				path:          PathBuf::from("x.json"),
				from:          ImportFormat::Bundle,
				session_dir:   Some(PathBuf::from("s")),
				cwd:           Some(PathBuf::from("/w")),
				detach_parent: true,
				json:          true,
			})
		);
		assert_eq!(
			parse(&["arag", "import", "log.jsonl"]).command,
			Some(Command::Import {
				path:          PathBuf::from("log.jsonl"),
				from:          ImportFormat::Auto,
				session_dir:   None,
				cwd:           None,
				detach_parent: false,
				json:          false,
			})
		);
		assert_eq!(
			parse(&["arag", "export", "s", "--format", "json", "-o", "-"]).command,
			Some(Command::Export {
				session: Some("s".to_string()),
				output:  Some(PathBuf::from("-")),
				format:  ExportFormat::Json,
			})
		);
		assert_eq!(
			parse(&["arag", "export", "s", "--format", "md"]).command,
			Some(Command::Export {
				session: Some("s".to_string()),
				output:  None,
				format:  ExportFormat::Md,
			})
		);
		assert_eq!(
			parse(&["arag", "inspect", "--db", "--json"]).command,
			Some(Command::Inspect {
				session: None,
				db:      true,
				context: false,
				json:    true,
			})
		);
		assert_eq!(
			parse(&["arag", "inspect", "abc", "--context"]).command,
			Some(Command::Inspect {
				session: Some("abc".to_string()),
				db:      false,
				context: true,
				json:    false,
			})
		);
	}

	#[test]
	fn stats_render_cleanse_commit_subcommands_parse() {
		assert_eq!(
			parse(&["arag", "stats", "session.jsonl"]).command,
			Some(Command::Stats { session: Some("session.jsonl".to_string()) })
		);
		assert_eq!(parse(&["arag", "stats"]).command, Some(Command::Stats { session: None }));
		assert_eq!(
			parse(&["arag", "render", "session.jsonl", "--output", "out.txt"]).command,
			Some(Command::Render {
				session: Some("session.jsonl".to_string()),
				output:  Some(PathBuf::from("out.txt")),
			})
		);
		assert_eq!(
			parse(&["arag", "cleanse", "session.jsonl", "--confirm"]).command,
			Some(Command::Cleanse {
				session: Some("session.jsonl".to_string()),
				confirm: true,
			})
		);
		assert_eq!(
			parse(&["arag", "cleanse", "session.jsonl"]).command,
			Some(Command::Cleanse {
				session: Some("session.jsonl".to_string()),
				confirm: false,
			})
		);
		assert_eq!(
			parse(&["arag", "commit", "--message", "ship it"]).command,
			Some(Command::Commit {
				message:      Some("ship it".to_string()),
				files:        Vec::new(),
				all:          false,
				dry_run:      false,
				push:         false,
				no_changelog: false,
				legacy:       false,
				context:      None,
				model:        None,
			})
		);
		assert_eq!(
			parse(&["arag", "commit"]).command,
			Some(Command::Commit {
				message:      None,
				files:        Vec::new(),
				all:          false,
				dry_run:      false,
				push:         false,
				no_changelog: false,
				legacy:       false,
				context:      None,
				model:        None,
			})
		);
		assert_eq!(
			parse(&[
				"arag",
				"commit",
				"--dry-run",
				"--push",
				"--legacy",
				"--no-changelog",
				"--context",
				"guard empty input",
				"--model",
				"fast",
				"--files",
				"a.rs",
				"--files",
				"b.rs",
			])
			.command,
			Some(Command::Commit {
				message:      None,
				files:        vec![PathBuf::from("a.rs"), PathBuf::from("b.rs")],
				all:          false,
				dry_run:      true,
				push:         true,
				no_changelog: true,
				legacy:       true,
				context:      Some("guard empty input".to_string()),
				model:        Some("fast".to_string()),
			})
		);
		// `allow_hyphen_values` keeps hyphen-leading paths out of flag parsing.
		assert_eq!(
			parse(&["arag", "commit", "--files", "-name"]).command,
			Some(Command::Commit {
				message:      None,
				files:        vec![PathBuf::from("-name")],
				all:          false,
				dry_run:      false,
				push:         false,
				no_changelog: false,
				legacy:       false,
				context:      None,
				model:        None,
			})
		);
		// A following flag stays a flag: `--files` takes one value per flag.
		assert_eq!(
			parse(&["arag", "commit", "--files", "a.rs", "--dry-run"]).command,
			Some(Command::Commit {
				message:      None,
				files:        vec![PathBuf::from("a.rs")],
				all:          false,
				dry_run:      true,
				push:         false,
				no_changelog: false,
				legacy:       false,
				context:      None,
				model:        None,
			})
		);
		assert_eq!(
			parse(&["arag", "commit", "--files", "-name", "--dry-run"]).command,
			Some(Command::Commit {
				message:      None,
				files:        vec![PathBuf::from("-name")],
				all:          false,
				dry_run:      true,
				push:         false,
				no_changelog: false,
				legacy:       false,
				context:      None,
				model:        None,
			})
		);
	}

	#[test]
	fn check_subcommand_parses() {
		assert_eq!(
			parse(&["arag", "check"]).command,
			Some(Command::Check {
				path:    None,
				tests:   false,
				checker: Vec::new(),
				json:    false,
			})
		);
		assert_eq!(
			parse(&[
				"arag",
				"check",
				"crates/aragent",
				"--tests",
				"--checker",
				"rust",
				"--checker",
				"clippy",
				"--json",
			])
			.command,
			Some(Command::Check {
				path:    Some(PathBuf::from("crates/aragent")),
				tests:   true,
				checker: vec!["rust".to_string(), "clippy".to_string()],
				json:    true,
			})
		);
	}

	#[test]
	fn max_time_accepts_seconds_and_units() {
		assert_eq!(parse_max_time("5"), Ok(Duration::from_secs(5)));
		assert_eq!(parse_max_time("5s"), Ok(Duration::from_secs(5)));
		assert_eq!(parse_max_time("10m"), Ok(Duration::from_mins(10)));
		assert_eq!(parse_max_time("1h"), Ok(Duration::from_hours(1)));
		for invalid in ["0", "-3", "abc", "1d", ""] {
			assert!(parse_max_time(invalid).is_err(), "{invalid} must fail");
		}
	}

	#[test]
	fn plan_external_thinking_and_service_tier_flags_parse() {
		let cli = parse(&[
			"arag",
			"--plan",
			"openai/o3",
			"--external-thinking",
			"--service-tier",
			"flex",
		]);
		assert_eq!(cli.plan.as_deref(), Some("openai/o3"));
		assert!(cli.external_thinking);
		assert_eq!(cli.service_tier.as_deref(), Some("flex"));
		assert!(!parse(&["arag"]).external_thinking);
		assert_eq!(parse(&["arag"]).plan, None);
		assert_eq!(parse(&["arag"]).service_tier, None);
		for tier in ["none", "auto", "default", "flex", "scale", "priority"] {
			assert_eq!(
				parse(&["arag", "--service-tier", tier]).service_tier.as_deref(),
				Some(tier)
			);
		}
		assert!(Cli::try_parse_from(["arag", "--service-tier", "turbo"]).is_err());
		assert!(Cli::try_parse_from(["arag", "--service-tier"]).is_err());
		assert!(parse_service_tier("bogus").is_err());
		assert_eq!(parse_service_tier("priority").as_deref(), Ok("priority"));
	}


	fn refusal(args: &[&str]) -> Option<String> {
		let mut argv = vec![std::ffi::OsString::from("arag")];
		argv.extend(args.iter().map(|arg| std::ffi::OsString::from(*arg)));
		refused_verb_message(&argv)
	}

	#[test]
	fn known_missing_verbs_are_refused_not_absorbed_as_prompts() {
		for verb in ["compress", "browser-relay", "auth-broker", "img", "usage"] {
			let message = refusal(&[verb]).unwrap_or_else(|| panic!("{verb} must be refused"));
			assert!(message.contains(&format!("`arag {verb}`")), "{message}");
			assert!(!message.contains("excluded"), "{verb} is missing, not excluded: {message}");
		}
	}

	#[test]
	fn excluded_verbs_report_the_boundary_reason() {
		for (verb, reason) in EXCLUDED_VERBS {
			let message = refusal(&[verb]).unwrap_or_else(|| panic!("{verb} must be refused"));
			assert!(message.contains(&format!("`arag {verb}` is excluded")), "{message}");
			assert!(message.contains(reason), "{message}");
			assert!(!message.contains("not implemented"), "{message}");
		}
	}

	#[test]
	fn registered_subcommands_are_never_refused() {
		for verb in crate::profile::SUBCOMMANDS {
			assert_eq!(refusal(&[verb]), None, "`arag {verb}` must reach its own dispatch");
			assert_eq!(refusal(&["--print", verb]), None, "`arag --print {verb}` too");
		}
	}

	#[test]
	fn arbitrary_prompts_and_literal_operands_are_never_refused() {
		// Genuine prompts, including one that starts with a verb-like word.
		assert_eq!(refusal(&["fix", "the", "build"]), None);
		assert_eq!(refusal(&["please", "share", "the", "log"]), None);
		assert_eq!(refusal(&["-"]), None);
		assert_eq!(refusal(&["-", "acp"]), None);
		// POSIX end-of-options: everything after `--` is literal prompt text.
		assert_eq!(refusal(&["--", "acp"]), None);
		assert_eq!(refusal(&["--", "plugin", "list"]), None);
		// Released app prompts from real invocations still run.
		assert_eq!(refusal(&["--print", "summarize", "the", "diff"]), None);
	}

	#[test]
	fn leading_flags_do_not_hide_or_capture_a_verb() {
		// Flag values are values, not verbs.
		assert_eq!(refusal(&["--model", "acp"]), None);
		assert_eq!(refusal(&["--system-prompt", "acp", "hello"]), None);
		assert_eq!(refusal(&["--resume", "acp"]), None);
		assert_eq!(refusal(&["--model=acp", "hello"]), None);
		// A leading valueless flag does not turn the following verb into a prompt.
		assert!(refusal(&["--no-tools", "usage"]).is_some());
		assert!(refusal(&["-p", "compress"]).is_some());
		assert!(refusal(&["-c", "usage"]).is_some());
		// Combined short flags: valueless ones keep the verb in the command slot…
		assert!(refusal(&["-pc", "usage"]).is_some());
		assert!(refusal(&["-cp", "usage"]).is_some());
		// …while a value-taking flag at the tail consumes the next token, and the
		// attached form (`-rc` = resume "c") consumes only the cluster tail.
		assert_eq!(refusal(&["-pr", "usage"]), None);
		assert!(refusal(&["-rc", "usage"]).is_some());
		// A recognized subcommand keeps its own dispatch.
		assert_eq!(refusal(&["models", "acp"]), None);
		assert_eq!(refusal(&["read", "acp"]), None);
	}

	#[test]
	fn leading_help_and_version_keep_clap_actions() {
		for args in [
			vec!["--help", "acp"],
			vec!["-h", "acp"],
			vec!["--version", "acp"],
			vec!["-V", "acp"],
			vec!["-ph", "acp"],
			vec!["--model", "m", "--help", "acp"],
		] {
			assert_eq!(refusal(&args), None, "{args:?} stays a leading help/version request");
		}
		// Once an operand leads, a later `--help` does not rescue the verb: this
		// build cannot help with a command it does not have.
		assert!(refusal(&["usage", "--help"]).is_some());
		assert!(refusal(&["--print", "usage", "--help"]).is_some());
		// A help character consumed as a flag value is not a request.
		assert!(refusal(&["-rh", "usage"]).is_some());
		assert!(refusal(&["--system-prompt", "--help", "usage"]).is_some());
		assert!(refusal(&["--resume=--help", "usage"]).is_some());
		// An attached cluster value ends that flag, not the scan: a later `--help`
		// is still the leading help request.
		assert_eq!(refusal(&["-rh", "--help", "usage"]), None);
		assert_eq!(refusal(&["-rc", "--help", "usage"]), None);
		assert!(refusal(&["-rc", "usage"]).is_some());
	}

	#[test]
	fn a_leading_launch_command_parses_its_own_surface() {
		fn parse(args: &[&str]) -> Cli {
			let mut argv = vec![std::ffi::OsString::from("arag")];
			argv.extend(args.iter().map(|arg| std::ffi::OsString::from(*arg)));
			parse_cli(argv)
		}
		let prompt = parse(&["launch", "fix", "the", "build"]);
		assert!(prompt.command.is_none());
		assert_eq!(prompt.prompt, ["fix", "the", "build"]);
		// A subcommand or refused verb as the launch operand is prompt text.
		for operand in ["repl", "read", "models", "acp", "plugin", "git"] {
			let parsed = parse(&["launch", operand]);
			assert!(parsed.command.is_none(), "{operand} must not dispatch");
			assert_eq!(parsed.prompt, [operand]);
		}
		// Globals before the command word and flags around the operand keep parsing.
		let after = parse(&["launch", "hello", "--print"]);
		assert!(after.command.is_none());
		assert!(after.print);
		assert_eq!(after.prompt, ["hello"]);
		let before = parse(&["--print", "launch", "hello"]);
		assert!(before.print);
		assert_eq!(before.prompt, ["hello"]);
		// Flag values stay values, and literal `--` keeps its meaning.
		let value = parse(&["launch", "--model", "repl", "hello"]);
		assert_eq!(value.model.as_deref(), Some("repl"));
		assert_eq!(value.prompt, ["hello"]);
		let literal = parse(&["launch", "--", "repl", "--print"]);
		assert!(!literal.print);
		assert_eq!(literal.prompt, ["repl", "--print"]);
		// Only the leading slot is the command: a later `launch` is a prompt word,
		// and a real subcommand before it still dispatches.
		assert_eq!(parse(&["hello", "launch"]).prompt, ["hello", "launch"]);
		assert!(matches!(
			parse(&["models", "launch"]).command,
			Some(Command::Models { .. })
		));
	}

	#[test]
	fn a_root_export_operand_dispatches_registered_verbs_only() {
		fn parse(args: &[&str]) -> Cli {
			let mut argv = vec![std::ffi::OsString::from("arag")];
			argv.extend(args.iter().map(|arg| std::ffi::OsString::from(*arg)));
			parse_cli(argv)
		}
		// Rust-only operand names stay the output path.
		for name in ["repl", "export"] {
			let cli = parse(&["--export", "log.jsonl", name]);
			assert!(cli.command.is_none(), "{name} must not dispatch");
			assert_eq!(cli.export.as_deref(), Some("log.jsonl"));
			assert_eq!(cli.prompt, [name]);
		}
		// A registered verb dispatches: clap owns it, not the export operand.
		let models = parse(&["--export", "log.jsonl", "models"]);
		assert!(matches!(models.command, Some(Command::Models { .. })));
		let completions = parse(&["--export", "log.jsonl", "completions", "bash"]);
		assert!(matches!(
			&completions.command,
			Some(Command::Completions { shell: Some(shell) }) if shell == "bash"
		));
		// `launch` keeps its surface, so the export has no positional operand.
		let launch = parse(&["--export", "log.jsonl", "launch"]);
		assert!(launch.command.is_none());
		assert_eq!(launch.export.as_deref(), Some("log.jsonl"));
		assert!(launch.prompt.is_empty());
		// Refused verbs refuse even behind a root `--export`, while the verb slot
		// still skips the export value (so the value itself never refuses).
		assert!(refusal(&["--export", "log.jsonl", "share"]).is_some());
		assert!(refusal(&["--export", "log.jsonl", "git"]).is_some());
		assert_eq!(refusal(&["--export", "log.jsonl", "repl"]), None);
		assert_eq!(refusal(&["--export", "share"]), None);
	}

	#[test]
	fn ttsr_subcommand_parses_flags() {
		assert_eq!(
			parse(&["arag", "ttsr"]).command,
			Some(Command::Ttsr {
				action:       None,
				snippet:      None,
				file:         None,
				rule:         None,
				source:       None,
				tool:         None,
				path:         None,
				verbose:      false,
				json:         false,
				no_gitignore: false,
				max_bytes:    None,
			})
		);
		assert_eq!(
			parse(&[
				"arag", "ttsr", "test", "regex", "--file", "-", "--rule", "r.md", "--source", "tool", "--tool",
				"edit", "--path", "a.ts", "-v", "--json",
			])
			.command,
			Some(Command::Ttsr {
				action:       Some("test".to_string()),
				snippet:      Some("regex".to_string()),
				file:         Some("-".to_string()),
				rule:         Some(PathBuf::from("r.md")),
				source:       Some("tool".to_string()),
				tool:         Some("edit".to_string()),
				path:         Some("a.ts".to_string()),
				verbose:      true,
				json:         true,
				no_gitignore: false,
				max_bytes:    None,
			})
		);
		assert_eq!(
			parse(&["arag", "ttsr", "scan", "src", "--no-gitignore", "--max-bytes", "1024"]).command,
			Some(Command::Ttsr {
				action:       Some("scan".to_string()),
				snippet:      Some("src".to_string()),
				file:         None,
				rule:         None,
				source:       None,
				tool:         None,
				path:         None,
				verbose:      false,
				json:         false,
				no_gitignore: true,
				max_bytes:    Some(1024),
			})
		);
		assert!(Cli::try_parse_from(["arag", "ttsr", "bogus"]).is_err());
	}

	#[test]
	fn trust_subcommand_parses_actions_paths_and_json() {
		assert_eq!(
			parse(&["arag", "trust"]).command,
			Some(Command::Trust { action: None, path: None, json: false })
		);
		assert_eq!(
			parse(&["arag", "trust", "grant"]).command,
			Some(Command::Trust { action: Some("grant".to_string()), path: None, json: false })
		);
		assert_eq!(
			parse(&["arag", "trust", "grant", "/tmp/repo"]).command,
			Some(Command::Trust {
				action: Some("grant".to_string()),
				path:   Some(PathBuf::from("/tmp/repo")),
				json:   false,
			})
		);
		assert_eq!(
			parse(&["arag", "trust", "revoke", "/tmp/repo"]).command,
			Some(Command::Trust {
				action: Some("revoke".to_string()),
				path:   Some(PathBuf::from("/tmp/repo")),
				json:   false,
			})
		);
		assert_eq!(
			parse(&["arag", "trust", "list", "--json"]).command,
			Some(Command::Trust { action: Some("list".to_string()), path: None, json: true })
		);
		assert_eq!(
			parse(&["arag", "trust", "status", "--json"]).command,
			Some(Command::Trust { action: Some("status".to_string()), path: None, json: true })
		);
		// `--json` may precede the positional action.
		assert_eq!(
			parse(&["arag", "trust", "--json", "list"]).command,
			Some(Command::Trust { action: Some("list".to_string()), path: None, json: true })
		);
		assert!(Cli::try_parse_from(["arag", "trust", "bogus"]).is_err());
	}

	#[test]
	fn gallery_subcommand_parses_repeatable_states() {
		assert_eq!(
			parse(&["arag", "gallery"]).command,
			Some(Command::Gallery {
				tool:     None,
				state:    Vec::new(),
				width:    None,
				expanded: false,
				plain:    false,
			})
		);
		assert_eq!(
			parse(&["arag", "gallery", "-t", "read", "-s", "done", "--state", "failed", "-w", "80", "-e", "--plain"])
				.command,
			Some(Command::Gallery {
				tool:     Some("read".to_string()),
				state:    vec!["done".to_string(), "failed".to_string()],
				width:    Some(80),
				expanded: true,
				plain:    true,
			})
		);
	}

	#[test]
	fn grievances_subcommand_parses_list_flags() {
		assert_eq!(
			parse(&["arag", "grievances"]).command,
			Some(Command::Grievances {
				action: None,
				limit:  20,
				tool:   None,
				json:   false,
			})
		);
		assert_eq!(
			parse(&["arag", "grievances", "list", "-n", "5", "-t", "bash", "-j"]).command,
			Some(Command::Grievances {
				action: Some("list".to_string()),
				limit:  5,
				tool:   Some("bash".to_string()),
				json:   true,
			})
		);
		// Destructive sub-actions are not exposed in this slice; clap rejects them.
		assert!(Cli::try_parse_from(["arag", "grievances", "clean"]).is_err());
	}

	#[test]
	fn security_subcommand_parses_imports_lists_and_shows() {
		assert_eq!(
			parse(&["arag", "security", "import-sarif", "results.sarif"]).command,
			Some(Command::Security {
				action:  "import-sarif".to_string(),
				target:  Some(PathBuf::from("results.sarif")),
				repo:    None,
				scan_id: None,
				json:    false,
			})
		);
		assert_eq!(
			parse(&[
				"arag",
				"security",
				"import-codex",
				"bundle",
				"--repo",
				"/tmp/repo",
				"--scan-id",
				"secscan_abc",
				"--json",
			])
			.command,
			Some(Command::Security {
				action:  "import-codex".to_string(),
				target:  Some(PathBuf::from("bundle")),
				repo:    Some(PathBuf::from("/tmp/repo")),
				scan_id: Some("secscan_abc".to_string()),
				json:    true,
			})
		);
		assert_eq!(
			parse(&["arag", "security", "list", "--json"]).command,
			Some(Command::Security {
				action:  "list".to_string(),
				target:  None,
				repo:    None,
				scan_id: None,
				json:    true,
			})
		);
		assert_eq!(
			parse(&["arag", "security", "show", "secscan_abc"]).command,
			Some(Command::Security {
				action:  "show".to_string(),
				target:  Some(PathBuf::from("secscan_abc")),
				repo:    None,
				scan_id: None,
				json:    false,
			})
		);
		// The action is a closed set; the operand is positional only and the
		// flags require values. `import-sarif` parses without a target: the
		// handler, not clap, owns the per-action operand rule.
		assert!(Cli::try_parse_from(["arag", "security"]).is_err());
		assert!(Cli::try_parse_from(["arag", "security", "bogus"]).is_err());
		assert!(Cli::try_parse_from(["arag", "security", "import-sarif"]).is_ok());
		assert!(Cli::try_parse_from(["arag", "security", "list", "--repo"]).is_err());
		assert!(Cli::try_parse_from(["arag", "security", "show", "id", "extra"]).is_err());
	}

	#[test]
	fn gc_subcommand_parses_dry_run_flags() {
		assert_eq!(
			parse(&["arag", "gc"]).command,
			Some(Command::Gc {
				apply:                   false,
				json:                    false,
				agent_dir:               None,
				blobs:                   false,
				archive:                 false,
				wal:                     false,
				cold_archive_after_days: None,
				retain_newest_global:    None,
				retain_newest_per_cwd:   None,
			})
		);
		assert_eq!(
			parse(&[
				"arag",
				"gc",
				"--json",
				"--agent-dir",
				"/tmp/agent",
				"--blobs",
				"--cold-archive-after-days",
				"7",
				"--retain-newest-global",
				"3",
				"--retain-newest-per-cwd",
				"1",
			])
			.command,
			Some(Command::Gc {
				apply:                   false,
				json:                    true,
				agent_dir:               Some(PathBuf::from("/tmp/agent")),
				blobs:                   true,
				archive:                 false,
				wal:                     false,
				cold_archive_after_days: Some(7),
				retain_newest_global:    Some(3),
				retain_newest_per_cwd:   Some(1),
			})
		);
		assert_eq!(
			parse(&["arag", "gc", "--apply", "--wal"]).command,
			Some(Command::Gc {
				apply:                   true,
				json:                    false,
				agent_dir:               None,
				blobs:                   false,
				archive:                 false,
				wal:                     true,
				cold_archive_after_days: None,
				retain_newest_global:    None,
				retain_newest_per_cwd:   None,
			})
		);
	}

	#[test]
	fn setup_subcommand_parses_component_probes() {
		assert_eq!(
			parse(&["arag", "setup"]).command,
			Some(Command::Setup {
				component: None,
				check:     false,
				json:      false,
			})
		);
		assert_eq!(
			parse(&["arag", "setup", "python", "--check"]).command,
			Some(Command::Setup {
				component: Some("python".to_string()),
				check:     true,
				json:      false,
			})
		);
		assert_eq!(
			parse(&["arag", "setup", "speech", "--json"]).command,
			Some(Command::Setup {
				component: Some("speech".to_string()),
				check:     false,
				json:      true,
			})
		);
	}
}
