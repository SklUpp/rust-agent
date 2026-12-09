//! Tool approval matrix (`--approval-mode`, `--allow`).
//!
//! The mode is a max-tier gate (`approval.ts` `APPROVAL_MODE_MAX_TIER`):
//! `always-ask` auto-approves the read tier only, `write` auto-approves read
//! and write tiers and prompts for executables, and `yolo` approves every
//! tier; an explicit `--allow <tool>` always approves that tool. Mirrors
//! `packages/coding-agent` approval semantics.
//!
//! Bash command policy (`crate::config::BashConfig`) runs before this matrix:
//! `Forbidden` is a hard deny that `yolo`, `--allow bash`, and a remote
//! approver cannot override, and `Prompt` forces an ask even when the matrix
//! would auto-approve.

use std::{
	collections::BTreeSet,
	io::{BufRead, Write},
	path::{Path, PathBuf},
	sync::atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use clap::ValueEnum;
use pi_agent::shell_policy::{BashPolicy, PolicyDecision, PolicyVerdict};

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum ApprovalMode {
	/// Auto-approve read-tier tools; ask before write/exec calls.
	#[value(name = "always-ask")]
	AlwaysAsk,
	/// Auto-approve read and write tiers; ask before exec calls.
	/// Matches `APPROVAL_MODE_MAX_TIER.write = "write"` upstream.
	Write,
	/// Auto-approve everything.
	#[default]
	Yolo,
}

impl ApprovalMode {
	#[must_use]
	pub fn parse(raw: &str) -> Option<Self> {
		match raw {
			"always-ask" => Some(Self::AlwaysAsk),
			"write" => Some(Self::Write),
			"yolo" => Some(Self::Yolo),
			_ => None,
		}
	}

	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::AlwaysAsk => "always-ask",
			Self::Write => "write",
			Self::Yolo => "yolo",
		}
	}

	/// Higher means more auto-approval. Project config layers may only lower
	/// or keep this value; see `Config::apply_project_layers`.
	#[must_use]
	pub fn permissiveness(self) -> u8 {
		match self {
			Self::AlwaysAsk => 0,
			Self::Write => 1,
			Self::Yolo => 2,
		}
	}

	/// Launch default when neither the CLI nor config selects a mode (`Yolo`).
	#[must_use]
	pub fn host_default() -> Self {
		Self::default()
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
	/// Run without asking.
	Auto,
	/// Ask the operator on stdin.
	Ask,
}

/// Capability tier of a tool invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ToolTier {
	Read,
	Write,
	Exec,
}

/// Check if arguments target an ssh:// URI.
pub fn has_ssh_target(args: &serde_json::Value) -> bool {
	let is_ssh = |s: &str| s.starts_with("ssh://");
	if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
		if is_ssh(p) {
			return true;
		}
	}
	if let Some(paths) = args.get("paths") {
		if let Some(s) = paths.as_str() {
			if is_ssh(s) {
				return true;
			}
		} else if let Some(arr) = paths.as_array() {
			for item in arr {
				if let Some(s) = item.as_str() {
					if is_ssh(s) {
						return true;
					}
				}
			}
		}
	}
	false
}

/// Classify tool invocation into a capability tier.
pub fn classify_tool(name: &str, args: &serde_json::Value) -> ToolTier {
	match name {
		"todo" | "glob" | "ask" | "ast_grep" | "web_search" | "recall" | "inspect_image" => {
			ToolTier::Read
		},
		"retain" | "reflect" | "memory_edit" => ToolTier::Write,
		"github" => {
			let op = args.get("op").and_then(|v| v.as_str()).unwrap_or_default();
			match op {
				"repo_view"
				| "file_read"
				| "search_issues"
				| "search_prs"
				| "search_code"
				| "search_commits"
				| "search_repos"
				| "run_watch"
				| "issue_view"
				| "issue_list"
				| "pr_view"
				| "pr_list"
				| "pr_diff" => ToolTier::Read,
				_ => ToolTier::Exec,
			}
		},
		"read" => {
			if has_ssh_target(args) {
				ToolTier::Exec
			} else {
				ToolTier::Read
			}
		},
		"grep" => {
			if has_ssh_target(args) {
				ToolTier::Exec
			} else {
				ToolTier::Read
			}
		},
		"write" => {
			let path = args.get("path").and_then(|v| v.as_str());
			if has_ssh_target(args) {
				ToolTier::Exec
			} else if path.is_some_and(pi_agent::tools::pending::is_resolution_device_path) {
				// `xd://resolve|reject` only finalizes an already-approved
				// staged preview: the queued action carries the approval that
				// staged it, so the dispatch itself is read tier (upstream
				// `write.ts` parity). Unknown xd:// targets stay write tier and
				// fail closed in the tool.
				ToolTier::Read
			} else {
				ToolTier::Write
			}
		},
		"edit" | "apply_patch" => {
			if has_ssh_target(args) {
				ToolTier::Exec
			} else {
				ToolTier::Write
			}
		},
		// Previewing an AST rewrite mutates files only after `write
		// xd://resolve`; the staging call itself is a write-tier action, and the
		// dispatch stays Read like `write`.
		"ast_edit" => ToolTier::Write,
		// Security publication mutates the results index / artifacts. The tool
		// only exists in the restricted scan worker, but its approval tier must
		// still be a write when a host inspects it.
		// The root coordinator tool only reads/preflights/starts; the worker
		// owns publication and is the only write surface.
		"security_scan" => ToolTier::Read,
		"security_publish" => ToolTier::Write,
		"bash" => ToolTier::Exec,
		// Upstream classifies LSP per action: rename/reload/raw `request`/format
		// mutate state, so they need explicit approval even though the tool is
		// mostly read-only.
		"lsp" => {
			let action = args
				.get("action")
				.and_then(|v| v.as_str())
				.unwrap_or_default()
				.to_ascii_lowercase();
			if pi_agent::lsp::is_readonly_lsp_action(&action) {
				ToolTier::Read
			} else {
				ToolTier::Write
			}
		},
		// Debug mutate/debuggee actions are exec-tier, matching `debug.ts`.
		"debug" => {
			let action = args.get("action").and_then(|v| v.as_str()).unwrap_or_default();
			if pi_agent::dap::is_readonly_action(action) {
				ToolTier::Read
			} else {
				ToolTier::Exec
			}
		},
		// `get` only reads the goal state; every other op starts, resumes,
		// drops, or completes the goal and stays gated.
		"goal" => match args.get("op").and_then(|v| v.as_str()) {
			Some("get") => ToolTier::Read,
			_ => ToolTier::Exec,
		},
		// Auto-learn mutates durable memory and the managed-skill library.
		// Upstream `learn` is write-tier for a skill payload or the local
		// backend (the only backend wired here); `manage_skill` is always write.
		"learn" | "manage_skill" => ToolTier::Write,
		// MCP tools and unknown tools default to conservative Exec
		_ => ToolTier::Exec,
	}
}

/// Extract detail description for approval prompts.
pub fn extract_tool_detail(name: &str, args: &serde_json::Value) -> Option<String> {
	match name {
		"bash" => args.get("command").and_then(|v| v.as_str()).map(|cmd| {
			let trimmed = cmd.trim();
			if trimmed.chars().count() > 60 {
				let prefix: String = trimmed.chars().take(57).collect();
				format!("{prefix}...")
			} else {
				trimmed.to_string()
			}
		}),
		"write" | "edit" | "read" => {
			args.get("path").and_then(|v| v.as_str()).map(|p| p.trim().to_string())
		},
		// Upstream `formatApprovalDetails`: the action (and file/target) is what
		// the operator needs to judge an `lsp`/`debug` prompt.
		"lsp" => {
			let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("(missing)");
			match args.get("file").and_then(|v| v.as_str()).filter(|file| !file.is_empty()) {
				Some(file) => Some(format!("action: {action}, file: {file}")),
				None => Some(format!("action: {action}")),
			}
		},
		"debug" => {
			let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("(missing)");
			match args
				.get("program")
				.and_then(|v| v.as_str())
				.filter(|program| !program.is_empty())
			{
				Some(program) => Some(format!("action: {action}, program: {program}")),
				None => Some(format!("action: {action}")),
			}
		},
		"goal" => Some(format!(
			"op: {}",
			args.get("op").and_then(|v| v.as_str()).unwrap_or("(missing)")
		)),
		_ => None,
	}
}

pub type ApprovalInput = std::sync::Arc<std::sync::Mutex<Box<dyn BufRead + Send>>>;

#[derive(Clone, Default)]
pub struct Approvals {
	pub mode: ApprovalMode,
	pub allow: BTreeSet<String>,
	/// Explicit user `tools.deny` set; wins even under `Yolo`.
	pub deny: BTreeSet<String>,
	/// Explicit user `tools.prompt` set; forces ask even under `Yolo`.
	pub prompt: BTreeSet<String>,
	/// Interactive `ask` surface; absent in headless runs and child agents.
	pub ask: Option<std::sync::Arc<dyn pi_agent::tools::ask::AskChannel>>,
	/// Injected approval input (tests, embedders). `None` reads the process
	/// terminal, which stays interactive-only.
	input: Option<ApprovalInput>,
	/// Alternate approver for transports that ask a remote peer (ACP
	/// `session/request_permission`). The alternate owns the policy decision;
	/// this matrix is not consulted when it is installed.
	approver: Option<std::sync::Arc<dyn pi_agent::ToolApprover>>,
	/// Bash command policy. Built-in destructive rules are always active;
	/// `bash.patterns` / `bashInterceptor` from config layer on top.
	bash_policy: BashPolicy,
	/// Trusted subprocess hooks; only `PermissionRequest` is consulted here,
	/// after the bash policy has already rejected forbidden commands.
	hooks: Option<std::sync::Arc<pi_agent::hooks::HookEngine>>,
	/// Android `:router` state directory (`<filesDir>/router/`), denied to
	/// tools so the agent process never opens the router's OAuth store (D27).
	router_state_dir: Option<PathBuf>,
	/// Tool-call cwd for resolving relative path arguments in the denylist.
	path_cwd: Option<PathBuf>,
	/// Resolved credential store (`<agent dir>/agent.db`) actually opened by
	/// this launch; the default is used when absent.
	agent_db: Option<PathBuf>,
	/// Resolved session roots (`--session-dir`, ACP `sessions_root`, RPC store
	/// dir); defaults and legacy roots are always protected too.
	sessions_roots: Vec<PathBuf>,
	/// Launch `HOME` used to expand `~`/`~user` arguments. Defaults to the
	/// process environment at check time.
	home: Option<PathBuf>,
	/// Extra protected paths (tests/embedders); canonicalized on use.
	extra_denied_paths: Vec<PathBuf>,
	/// Lazily computed protected set for the walker/file-open predicate so a
	/// scan does not canonicalize the same host paths for every entry.
	protected_cache: std::sync::OnceLock<(Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>)>,
}

impl std::fmt::Debug for Approvals {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Approvals")
			.field("mode", &self.mode)
			.field("allow", &self.allow)
			.field("deny", &self.deny)
			.field("prompt", &self.prompt)
			.field("has_ask", &self.ask.is_some())
			.field("has_input", &self.input.is_some())
			.field("has_approver", &self.approver.is_some())
			.field("bash_policy_rules", &self.bash_policy.rules().len())
			.field("has_hooks", &self.hooks.is_some())
			.field("router_state_dir", &self.router_state_dir)
			.field("denied_paths", &self.extra_denied_paths.len())
			.finish()
	}
}

impl Approvals {
	#[must_use]
	pub fn new(mode: ApprovalMode, allow: impl IntoIterator<Item = String>) -> Self {
		Self {
			mode,
			allow: allow.into_iter().collect(),
			deny: BTreeSet::new(),
			prompt: BTreeSet::new(),
			ask: None,
			input: None,
			approver: None,
			bash_policy: BashPolicy::default(),
			hooks: None,
			router_state_dir: None,
			path_cwd: None,
			agent_db: None,
			sessions_roots: Vec::new(),
			home: None,
			extra_denied_paths: Vec::new(),
			protected_cache: std::sync::OnceLock::new(),
		}
	}

	/// Protect the Android `:router` state directory from tool file access
	/// (D27). The path is canonicalized at check time; `None` uses
	/// `<PI_CONFIG_DIR>/router`.
	#[must_use]
	pub fn with_router_state_dir(mut self, dir: Option<PathBuf>) -> Self {
		self.router_state_dir = dir.filter(|path| !path.as_os_str().is_empty());
		self
	}

	/// Protect the credential store actually opened by this launch.
	#[must_use]
	pub fn with_agent_db(mut self, db: Option<PathBuf>) -> Self {
		self.agent_db = db;
		self
	}

	/// Protect one resolved session root (`--session-dir`, ACP/RPC store dir).
	#[must_use]
	pub fn with_sessions_root(mut self, root: Option<PathBuf>) -> Self {
		if let Some(root) = root.filter(|path| !path.as_os_str().is_empty()) {
			self.sessions_roots.push(root);
		}
		self
	}

	/// Launch/session `HOME` for `~` expansion in denied-path checks.
	#[must_use]
	pub fn with_home(mut self, home: Option<PathBuf>) -> Self {
		self.home = home;
		self
	}

	/// Cwd used to resolve relative tool path arguments for the D27 denylist.
	/// Defaults to the process cwd when unset.
	#[must_use]
	pub fn with_path_cwd(mut self, cwd: Option<PathBuf>) -> Self {
		self.path_cwd = cwd;
		self
	}

	/// Install the bash command policy. [`Approvals::new`] already enables the
	/// built-in destructive rules; hosts layer `Config::bash` rules on top.
	#[must_use]
	pub fn with_bash_policy(mut self, policy: BashPolicy) -> Self {
		self.bash_policy = policy;
		self
	}

	/// Install or clear the trusted subprocess hook engine. `PermissionRequest`
	/// runs only after the bash policy has allowed the command.
	pub fn set_hooks(&mut self, hooks: Option<std::sync::Arc<pi_agent::hooks::HookEngine>>) {
		self.hooks = hooks;
	}

	#[must_use]
	pub fn with_hooks(
		mut self,
		hooks: Option<std::sync::Arc<pi_agent::hooks::HookEngine>>,
	) -> Self {
		self.set_hooks(hooks);
		self
	}

	#[must_use]
	pub fn hooks(&self) -> Option<std::sync::Arc<pi_agent::hooks::HookEngine>> {
		self.hooks.clone()
	}

	/// Install or clear the alternate approver. The matrix still resolves
	/// explicit `Auto` decisions (`yolo`, `--allow`, per-run registered MCP
	/// names); the alternate decides every `Ask` outcome. This keeps a remote
	/// peer (ACP) and a local front-end (TUI) from re-implementing the allow
	/// list while neither can silently read the terminal.
	pub fn set_approver(&mut self, approver: Option<std::sync::Arc<dyn pi_agent::ToolApprover>>) {
		self.approver = approver;
	}

	/// The alternate approver, when a front-end installed one. Hosts that ask
	/// outside the tool-execution path (MCP stdio launch) must route through it;
	/// the front-end owns the terminal, so reading stdin here would race it.
	#[must_use]
	pub(crate) fn alternate_approver(
		&self,
	) -> Option<std::sync::Arc<dyn pi_agent::ToolApprover>> {
		self.approver.clone()
	}

	/// Install or clear an injected approval input. Injected input never consults
	/// the process terminal, so tests and embedders control the answer.
	pub fn set_input(&mut self, input: Option<ApprovalInput>) {
		self.input = input;
	}

	#[must_use]
	pub fn with_input(mut self, input: Option<ApprovalInput>) -> Self {
		self.set_input(input);
		self
	}

	/// Install or clear the interactive `ask` surface.
	pub fn set_ask(&mut self, ask: Option<std::sync::Arc<dyn pi_agent::tools::ask::AskChannel>>) {
		self.ask = ask;
	}

	/// Copy without the interactive surface, for delegated children.
	#[must_use]
	pub fn without_ask(&self) -> Self {
		let mut clone = self.clone();
		clone.ask = None;
		// A child must never inherit the parent's remote approver: that would
		// prompt the ACP client for delegated work. Without it the matrix
		// applies and Ask-tier work fails closed on closed stdin.
		clone.approver = None;
		clone
	}

	/// Child agent: force `Yolo` while keeping user deny/prompt/allow policies.
	#[must_use]
	pub fn child_yolo(&self) -> Self {
		let mut clone = self.without_ask();
		clone.mode = ApprovalMode::Yolo;
		clone
	}

	/// Install explicit user deny/prompt sets from config (`tools.deny` /
	/// `tools.prompt`). `deny` wins even under `Yolo`; `prompt` forces ask.
	#[must_use]
	pub fn with_tool_policies(
		mut self,
		deny: impl IntoIterator<Item = String>,
		prompt: impl IntoIterator<Item = String>,
	) -> Self {
		self.deny = deny.into_iter().collect();
		self.prompt = prompt.into_iter().collect();
		self
	}

	#[must_use]
	pub fn ask_channel(&self) -> Option<std::sync::Arc<dyn pi_agent::tools::ask::AskChannel>> {
		self
			.ask
			.clone()
			.or_else(|| self.approver.as_ref().and_then(|approver| approver.ask_channel()))
	}

	/// Authorize a registered MCP tool name if the exact colon tool allow
	/// `mcp:<server_name>:<tool_name>` was permitted.
	pub fn allow_mcp_tool_origin(&mut self, server_name: &str, tool_name: &str, registered_name: &str) {
		let colon_allow = format!("mcp:{server_name}:{tool_name}");
		if self.allow.contains(&colon_allow) {
			self.allow.insert(registered_name.to_string());
		}
	}

	/// Apply user `tools.deny` / `tools.prompt` / `tools.allow` origin policy
	/// to one **discovered** MCP tool. Matching is on the exact
	/// `(server_name, original_tool_name)` pair (tool names may contain `:`);
	/// only the matched registered name enters the policy sets, so colliding
	/// sanitized names can never cross-authorize.
	pub fn apply_mcp_tool_origin(&mut self, server_name: &str, tool_name: &str, registered_name: &str) {
		let origin = format!("mcp:{server_name}:{tool_name}");
		if self.deny.contains(&origin) {
			self.deny.insert(registered_name.to_string());
		}
		if self.prompt.contains(&origin) {
			self.prompt.insert(registered_name.to_string());
		}
		self.allow_mcp_tool_origin(server_name, tool_name, registered_name);
	}

	/// Resolve approval decision given explicit tool tier.
	///
	/// The mode is a max-tier gate, matching `APPROVAL_MODE_MAX_TIER`
	/// upstream: `always-ask` permits reads and prompts for writes/execs,
	/// `write` permits reads and writes and prompts for execs, and `yolo`
	/// permits every tier.
	///
	/// The `apply_patch` wire name also matches an explicit allow for its
	/// internal tool name `edit`; the raw name is checked first so an explicit
	/// `--allow apply_patch` keeps working.
	#[must_use]
	pub fn decide_tier(&self, tool: &str, tier: ToolTier) -> Decision {
		if self.deny.contains(tool)
			|| (tool == "apply_patch" && self.deny.contains("edit"))
		{
			// Caller surfaces deny; matrix reports Ask only as a sentinel that
			// `approve_with_hint` converts into an error before prompting.
			return Decision::Ask;
		}
		if self.prompt.contains(tool)
			|| (tool == "apply_patch" && self.prompt.contains("edit"))
		{
			return Decision::Ask;
		}
		let allowed =
			self.allow.contains(tool) || (tool == "apply_patch" && self.allow.contains("edit"));
		if allowed {
			return Decision::Auto;
		}
		let max_tier = match self.mode {
			ApprovalMode::AlwaysAsk => ToolTier::Read,
			ApprovalMode::Write => ToolTier::Write,
			ApprovalMode::Yolo => ToolTier::Exec,
		};
		if tier <= max_tier { Decision::Auto } else { Decision::Ask }
	}

	/// Pure matrix: explicit allow, then the mode's max tier.
	#[must_use]
	pub fn decide(&self, tool: &str, read_only: bool) -> Decision {
		let tier = if read_only { ToolTier::Read } else { ToolTier::Write };
		self.decide_tier(tool, tier)
	}

	/// Decide, prompting on `input`/`prompt` when the matrix says ask.
	pub fn confirm(
		&self,
		tool: &str,
		read_only: bool,
		detail: Option<&str>,
		input: &mut impl BufRead,
		prompt: &mut impl Write,
	) -> Result<bool> {
		self.confirm_decision(self.decide(tool, read_only), tool, detail, input, prompt)
	}

	/// Prompt for an already-resolved decision. Unlike [`Self::confirm`] this
	/// never re-consults the matrix, so a policy-forced `Ask` still prompts
	/// under `yolo` or `--allow bash`.
	fn confirm_decision(
		&self,
		decision: Decision,
		tool: &str,
		detail: Option<&str>,
		input: &mut impl BufRead,
		prompt: &mut impl Write,
	) -> Result<bool> {
		if decision == Decision::Auto {
			return Ok(true);
		}
		write!(prompt, "{}", approval_prompt(tool, detail))?;
		prompt.flush()?;
		let mut line = String::new();
		if input.read_line(&mut line)? == 0 {
			return Err(Error::new("approval required but stdin closed"));
		}
		let answer = line.trim().to_ascii_lowercase();
		Ok(matches!(answer.as_str(), "y" | "yes"))
	}

	/// Policy verdict for one tool call. Shell policy applies to `bash` and to
	/// `hub` `start`, whose `application`/`args` launch a child process.
	fn bash_verdict(&self, name: &str, args: &serde_json::Value) -> PolicyVerdict {
		if name == "hub" {
			// `HubTool` resolves the op through `require_non_empty_str`, which
			// trims, so a padded `start` must still reach the shell policy.
			if args
				.get("op")
				.and_then(serde_json::Value::as_str)
				.map(str::trim)
				!= Some("start")
			{
				return PolicyVerdict::allow();
			}
			let Some(command) = hub_start_command(args) else {
				return PolicyVerdict::allow();
			};
			let mut verdict = self.bash_policy.evaluate_for_hub(&command);
			// A `bash.patterns` allow rule approves a `bash` call, never a `hub`
			// `start`: that stays behind the matrix (`--allow hub`, yolo, prompt).
			verdict.explicit_allow = false;
			return verdict;
		}
		if name != "bash" {
			return PolicyVerdict::allow();
		}
		args
			.get("command")
			.and_then(|value| value.as_str())
			.map_or_else(PolicyVerdict::allow, |command| self.bash_policy.evaluate(command))
	}
}

/// Shell line for a `hub` `start` call so the bash policy inspects the same
/// executable and argv the process backend launches. `None` when
/// `application` is missing/blank or `args` is not an array of strings:
/// `HubTool::process_args` rejects those calls before launching anything, so
/// there is no argv to gate.
fn hub_start_command(args: &serde_json::Value) -> Option<String> {
	let application = args
		.get("application")
		.and_then(serde_json::Value::as_str)
		.map(str::trim)
		.filter(|application| !application.is_empty())?;
	let mut line = shell_quote_token(application);
	match args.get("args") {
		None | Some(serde_json::Value::Null) => {}
		Some(serde_json::Value::Array(items)) => {
			for argument in items {
				line.push(' ');
				line.push_str(&shell_quote_token(argument.as_str()?));
			}
		},
		Some(_) => return None,
	}
	Some(line)
}

/// Leave a token bare when a POSIX shell would pass it through unchanged,
/// otherwise single-quote it (`'` becomes `'\''`) so the policy parser reads
/// one argv word and expansions stay inert.
fn shell_quote_token(token: &str) -> String {
	if !token.is_empty()
		&& token
			.chars()
			.all(|character| character.is_ascii_alphanumeric() || "%+,-./:=@_".contains(character))
	{
		return token.to_string();
	}
	let mut quoted = String::with_capacity(token.len() + 2);
	quoted.push('\'');
	for character in token.chars() {
		if character == '\'' {
			quoted.push_str("'\\''");
		} else {
			quoted.push(character);
		}
	}
	quoted.push('\'');
	quoted
}

#[async_trait]
impl pi_agent::ToolApprover for Approvals {
	fn is_path_protected(&self, path: &Path) -> bool {
		let (protected_files, protected_dirs, protected_session_roots) =
			self.walker_protected_state();
		// Canonicalization failure for an existing path is treated as
		// protected: containment cannot be proven.
		canonical_for_denial(path.to_path_buf()).map_or(true, |candidate| {
			path_is_protected(
				&candidate,
				protected_files,
				protected_dirs,
				protected_session_roots,
			)
		})
	}

	fn ask_channel(&self) -> Option<std::sync::Arc<dyn pi_agent::tools::ask::AskChannel>> {
		Approvals::ask_channel(self)
	}

	fn supports_approval_hints(&self) -> bool {
		true
	}

	async fn approve(&self, name: &str, args: &serde_json::Value) -> std::result::Result<(), String> {
		self
			.approve_with_hint(name, args, pi_agent::ApprovalHint::default())
			.await
	}

	async fn approve_with_hint(
		&self,
		name: &str,
		args: &serde_json::Value,
		hint: pi_agent::ApprovalHint,
	) -> std::result::Result<(), String> {
		// Explicit user `tools.deny` wins even under Yolo / `--allow`.
		if self.deny.contains(name)
			|| (name == "apply_patch" && self.deny.contains("edit"))
		{
			return Err(format!("tool `{name}` denied by tools.deny policy"));
		}
		// D27: internal agent/router state is never readable or writable through
		// file tools, even under Yolo or an `--allow` entry. Canonical paths make
		// symlinks and `..` unable to escape the check.
		if let Some(reason) = self.internal_path_denial(name, args) {
			return Err(reason);
		}
		let tier = classify_tool(name, args);
		// Policy runs before the matrix and before an alternate approver:
		// `Forbidden` is a hard deny (yolo/`--allow bash`/ACP cannot override),
		// and `Prompt` forces an ask even when the matrix would auto-approve.
		let verdict = self.bash_verdict(name, args);
		if verdict.decision == PolicyDecision::Forbidden {
			return Err(
				verdict
					.reason
					.unwrap_or_else(|| format!("blocked by bash policy: {name}")),
			);
		}
		// A forced prompt is operator-owned: neither the matrix, `--allow`, a
		// hook, nor yolo may satisfy it. User `tools.prompt` also forces ask.
		let user_prompt = self.prompt.contains(name)
			|| (name == "apply_patch" && self.prompt.contains("edit"));
		let forced_prompt =
			verdict.decision == PolicyDecision::Prompt || hint.force_ask || user_prompt;
		if !forced_prompt && verdict.decision == PolicyDecision::Allow && verdict.explicit_allow {
			return Ok(());
		}
		let decision = if forced_prompt {
			Decision::Ask
		} else {
			self.decide_tier(name, tier)
		};
		// A permission hook may answer a matrix prompt, but only when the prompt
		// was not forced by policy or a `PreToolUse` hook. A denial always wins.
		if decision == Decision::Ask
			&& let Some(hooks) = &self.hooks
			&& let Some(hook) = hooks.permission_request(name, args).await
		{
			match hook {
				pi_agent::hooks::PermissionDecision::Allow if !forced_prompt => return Ok(()),
				pi_agent::hooks::PermissionDecision::Allow => {},
				pi_agent::hooks::PermissionDecision::Deny(reason) => return Err(reason),
				pi_agent::hooks::PermissionDecision::Ask => {},
			}
		}
		if let Some(approver) = self.approver.as_ref() {
			// The matrix still owns the explicit auto decisions: `yolo`, `--allow`
			// and per-run registered MCP names all resolve before a front-end is
			// asked. The alternate decides every *ask* outcome.
			if decision == Decision::Auto {
				return Ok(());
			}
			// A legacy front-end cannot distinguish a forced prompt from an
			// ordinary ask, so it must not be allowed to auto-approve one.
			if forced_prompt && !approver.supports_approval_hints() {
				return Err(format!(
					"approval required for {name}, but active approver does not honor forced prompts"
				));
			}
			return approver
				.approve_with_hint(
					name,
					args,
					pi_agent::ApprovalHint { force_ask: forced_prompt },
				)
				.await;
		}
		match decision {
			Decision::Auto => Ok(()),
			Decision::Ask => {
				let detail = extract_tool_detail(name, args);
				if let Some(input) = self.input.clone() {
					// Injected input: never consults the process terminal and never
					// blocks a runtime worker waiting on a real operator.
					let mut input =
						input.lock().map_err(|_| "approval input poisoned".to_string())?;
					let mut prompt = std::io::stderr().lock();
					return match self.confirm_decision(
						decision,
						name,
						detail.as_deref(),
						&mut *input,
						&mut prompt,
					) {
						Ok(true) => Ok(()),
						Ok(false) => Err(format!("approval denied for {name}")),
						Err(err) => Err(err.to_string()),
					};
				}
				use std::io::IsTerminal;
				// In non-interactive environments (pipes, /dev/null, daemons, background),
				// closed stdin cannot prompt the operator; deny immediately before side effects.
				// MCP tool discovery already registered schemas via read-only tools/list;
				// this gate intercepts the execution before any side-effecting tools/call occurs.
				if !std::io::stdin().is_terminal() {
					return Err("approval required but stdin closed".to_string());
				}
				eprint!("{}", approval_prompt(name, detail.as_deref()));
				let _ = std::io::stderr().flush();
				let cancelled = std::sync::Arc::new(AtomicBool::new(false));
				// Dropping the approval future (turn cancellation) flips this flag;
				// the reader stops polling stdin instead of eating the next prompt.
				let _abort = PromptAbort(std::sync::Arc::clone(&cancelled));
				let answer = tokio::task::spawn_blocking(move || read_prompt_answer(cancelled)).await;
				match answer {
					Ok(Ok(true)) => Ok(()),
					Ok(Ok(false)) => Err(format!("approval denied for {name}")),
					Ok(Err(err)) => Err(err),
					Err(err) => Err(format!("approval prompt failed: {err}")),
				}
			},
		}
	}

}

impl Approvals {
	fn compute_protected_state(&self) -> (Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>) {
		let agent_db = self
			.agent_db
			.clone()
			.filter(|path| !path.as_os_str().is_empty())
			.unwrap_or_else(|| crate::dirs::agent_dir().join("agent.db"));
		let mut protected_files = Vec::new();
		for suffix in ["", "-wal", "-shm", "-journal"] {
			protected_files.push(protected_canonical(with_suffix(&agent_db, suffix)));
		}
		let mut protected_dirs = vec![
			protected_canonical(crate::dirs::base_config_root().join("ssh")),
			protected_canonical(
				self.router_state_dir
					.clone()
					.unwrap_or_else(|| crate::dirs::base_config_root().join("router")),
			),
		];
		if let Some(legacy) = crate::dirs::legacy_config_root() {
			protected_dirs.push(protected_canonical(legacy.join("ssh")));
		}
		for path in &self.extra_denied_paths {
			protected_dirs.push(protected_canonical(path.clone()));
		}
		let mut session_roots = self.sessions_roots.clone();
		session_roots.push(crate::dirs::agent_subdir(
			crate::session::SESSIONS_SUBDIR,
			crate::dirs::AgentDirCategory::Data,
		));
		if let Some(root) = crate::dirs::legacy_agent_subdir(
			crate::session::SESSIONS_SUBDIR,
			crate::dirs::AgentDirCategory::Data,
		) {
			session_roots.push(root);
		}
		let mut protected_session_roots = Vec::with_capacity(session_roots.len());
		for root in &session_roots {
			protected_session_roots.push(protected_canonical(root.clone()));
			for name in SESSION_DB_NAMES {
				protected_files.push(protected_canonical(root.join(name)));
			}
		}
		(protected_files, protected_dirs, protected_session_roots)
	}

	fn walker_protected_state(&self) -> &(Vec<PathBuf>, Vec<PathBuf>, Vec<PathBuf>) {
		self.protected_cache.get_or_init(|| self.compute_protected_state())
	}

	fn internal_path_denial(&self, tool: &str, args: &serde_json::Value) -> Option<String> {
		let raw_paths = pi_agent::tools::approval_path_arguments(tool, args);
		if raw_paths.is_empty() {
			return None;
		}
		let cwd = self
			.path_cwd
			.clone()
			.or_else(|| std::env::current_dir().ok())
			.unwrap_or_else(|| PathBuf::from("."));
		let home = self
			.home
			.clone()
			.or_else(|| std::env::var_os("HOME").map(PathBuf::from));
		let (protected_files, protected_dirs, protected_session_roots) =
			self.compute_protected_state();
		let recursive = pi_agent::tools::is_recursive_path_tool(tool);
		for raw in raw_paths {
			let raw = raw.trim();
			if raw.is_empty() || raw.contains("://") {
				continue;
			}
			let expanded = expand_path_home(raw, home.as_deref());
			let cleaned = strip_path_selector(&expanded).trim();
			if cleaned.is_empty() {
				continue;
			}
			let absolute = if Path::new(cleaned).is_absolute() {
				PathBuf::from(cleaned)
			} else {
				cwd.join(cleaned)
			};
			let denied = if has_glob_meta(cleaned) {
				let pattern = absolute.to_string_lossy().replace('\\', "/");
				glob_overlaps_protected(
					&pattern,
					&cwd,
					&protected_files,
					&protected_dirs,
					&protected_session_roots,
				)
			} else {
				let Some(candidate) = canonical_for_denial(absolute) else {
					// Canonicalization failure must deny: containment cannot be
					// proven for a path whose real target is unknown.
					return Some(protected_state_message(raw));
				};
				path_is_protected(
					&candidate,
					&protected_files,
					&protected_dirs,
					&protected_session_roots,
				)
					|| (recursive
						&& search_root_contains_protected(
							&candidate,
							&protected_files,
							&protected_dirs,
						))
			};
			if denied {
				return Some(protected_state_message(raw));
			}
		}
		None
	}
}

/// File names of the session store and its WAL/journal sidecars.
const SESSION_DB_NAMES: [&str; 4] =
	["sessions.db", "sessions.db-wal", "sessions.db-shm", "sessions.db-journal"];

fn protected_state_message(raw: &str) -> String {
	format!(
		"path `{raw}` is protected agent/router state (D27 denylist); tools may not read or write \
		 agent.db, sessions.db (+wal/shm/journal), SSH state, or the router state directory"
	)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
	let mut value = path.as_os_str().to_os_string();
	value.push(suffix);
	PathBuf::from(value)
}

fn has_glob_meta(value: &str) -> bool {
	value.contains('*') || value.contains('?') || value.contains('[') || value.contains('{')
}

/// `expandTilde` matching `read`: `~` and `~/...` map to the session HOME, and
/// a `~suffix` form joins onto home. Without a home the input is unchanged.
fn expand_path_home(raw: &str, home: Option<&Path>) -> String {
	let Some(home) = home else {
		return raw.to_string();
	};
	let home = home.to_string_lossy();
	if raw == "~" {
		return home.into_owned();
	}
	if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
		return format!("{home}/{rest}");
	}
	if let Some(rest) = raw.strip_prefix('~') {
		return Path::new(&*home).join(rest).to_string_lossy().into_owned();
	}
	raw.to_string()
}

/// Strip trailing `read` selectors (`:1-5`, `:map`, `:1-5:3`) before treating
/// the argument as a filesystem path. A colon that is part of the name is kept.
fn strip_path_selector(raw: &str) -> &str {
	let mut current = raw;
	loop {
		let Some(colon) = current.rfind(':') else {
			return current;
		};
		if colon == 0 {
			return current;
		}
		let selector = &current[colon + 1..];
		let valid = selector.eq_ignore_ascii_case("map")
			|| (!selector.is_empty()
				&& selector
					.chars()
					.all(|ch| ch.is_ascii_digit() || matches!(ch, '-' | ',' | '+' | '.')));
		if !valid {
			return current;
		}
		current = &current[..colon];
	}
}

/// Canonicalize an existing path, or the nearest existing ancestor plus the
/// missing tail, so nonexistent writes and symlinked parents still compare.
/// `None` means containment cannot be proven; callers must deny.
fn canonical_for_denial(path: PathBuf) -> Option<PathBuf> {
	let path = crate::config::normalize_lexically(&path);
	let mut tail = Vec::new();
	let mut cursor = path.as_path();
	loop {
		if let Ok(mut canonical) = std::fs::canonicalize(cursor) {
			for part in tail.iter().rev() {
				canonical.push(part);
			}
			return Some(canonical);
		}
		let parent = cursor.parent()?;
		if let Some(name) = cursor.file_name() {
			tail.push(name.to_os_string());
		}
		cursor = parent;
	}
}

fn protected_canonical(path: PathBuf) -> PathBuf {
	canonical_for_denial(path.clone())
		.unwrap_or_else(|| crate::config::normalize_lexically(&path))
}

fn path_is_protected(
	candidate: &Path,
	protected_files: &[PathBuf],
	protected_dirs: &[PathBuf],
	protected_session_roots: &[PathBuf],
) -> bool {
	protected_files.iter().any(|file| candidate == file)
		|| protected_dirs
			.iter()
			.any(|dir| candidate == dir || candidate.starts_with(dir))
		|| (candidate
			.file_name()
			.and_then(|name| name.to_str())
			.is_some_and(|name| SESSION_DB_NAMES.contains(&name))
			&& protected_session_roots
				.iter()
				.any(|root| candidate.starts_with(root)))
}

/// A recursive/listing root is denied when it is a strict ancestor of any
/// protected file or directory: walking it would enumerate or read that state.
fn search_root_contains_protected(
	root: &Path,
	protected_files: &[PathBuf],
	protected_dirs: &[PathBuf],
) -> bool {
	protected_files
		.iter()
		.any(|file| file != root && file.starts_with(root))
		|| protected_dirs
			.iter()
			.any(|dir| dir != root && dir.starts_with(root))
}

/// True when a glob can match protected state. It must actually match a
/// protected file, a protected directory, a known state name (`id_ed25519`,
/// `known_hosts`, `*.json`, `*.pem`, `*.key`, `*.yaml`, `*.db`), an actual
/// entry inside an existing protected directory, or an ancestor directory
/// below `cwd` (recursive tools walk matches). Benign extension-filtered globs
/// such as `**/*.rs` therefore stay allowed, while `**`, `**/*.json`,
/// `**/*.db`, `**/id_ed25519`, `ssh/*`, and `router/*` are denied. Invalid
/// globs fail closed. Runtime walkers additionally prune protected paths via
/// the approver's `is_path_protected` predicate.
fn glob_overlaps_protected(
	pattern: &str,
	cwd: &Path,
	protected_files: &[PathBuf],
	protected_dirs: &[PathBuf],
	protected_session_roots: &[PathBuf],
) -> bool {
	let Ok(glob) = globset::GlobBuilder::new(pattern)
		.literal_separator(true)
		.build()
	else {
		return true;
	};
	let matcher = glob.compile_matcher();
	if protected_files.iter().any(|file| matcher.is_match(file)) {
		return true;
	}
	if protected_dirs
		.iter()
		.any(|dir| matcher.is_match(dir) || glob_matches_dir_marker(&matcher, dir))
	{
		return true;
	}
	if protected_session_roots
		.iter()
		.any(|root| glob_matches_dir_marker(&matcher, root))
	{
		return true;
	}
	// A matched directory may be walked recursively, so matching an ancestor of
	// protected state is also a hit. Only ancestors below cwd matter: a glob
	// rooted at cwd cannot escape upward without an explicit `..`.
	if protected_ancestor_dirs(cwd, protected_files, protected_dirs)
		.into_iter()
		.any(|dir| matcher.is_match(&dir))
	{
		return true;
	}
	let prefix = glob_literal_prefix(pattern);
	let prefix = if prefix.is_empty() {
		cwd.to_path_buf()
	} else {
		let prefix = PathBuf::from(prefix);
		if prefix.is_absolute() { prefix } else { cwd.join(prefix) }
	};
	let prefix = protected_canonical(prefix);
	// A literal prefix inside protected state is always unsafe.
	if protected_files.iter().any(|file| prefix.starts_with(file))
		|| protected_dirs.iter().any(|dir| prefix.starts_with(dir))
	{
		return true;
	}
	// `..` patterns defeat lexical glob matching; if their resolved prefix
	// reaches protected state, deny.
	pattern.split('/').any(|component| component == "..")
		&& (protected_files.iter().any(|file| file.starts_with(&prefix))
			|| protected_dirs.iter().any(|dir| dir.starts_with(&prefix)))
}

fn glob_matches_dir_marker(matcher: &globset::GlobMatcher, dir: &Path) -> bool {
	const MARKERS: [&str; 16] = [
		"D27_PROTECTED",
		"D27_PROTECTED.json",
		"D27_PROTECTED.db",
		"D27_PROTECTED.yaml",
		"D27_PROTECTED.pem",
		"D27_PROTECTED.key",
		"id_ed25519",
		"id_ecdsa",
		"id_rsa",
		"known_hosts",
		"config.yaml",
		"auth.json",
		"state.json",
		"router.db",
		"credentials.json",
		"sessions.db",
	];
	for name in MARKERS {
		if matcher.is_match(dir.join(name))
			|| matcher.is_match(dir.join("nested").join(name))
			|| matcher.is_match(dir.join("nested").join("nested2").join(name))
		{
			return true;
		}
	}
	// Real state inside an existing protected directory is authoritative: a
	// glob that names any actual entry must not be treated as benign.
	if let Ok(entries) = std::fs::read_dir(dir) {
		for entry in entries.take(256).flatten() {
			let path = dir.join(entry.file_name());
			if matcher.is_match(&path)
				|| matcher.is_match(dir.join("nested").join(entry.file_name()))
			{
				return true;
			}
		}
	}
	false
}

/// Ancestors of protected paths that lie strictly below `cwd`. Matching one of
/// them means a recursive tool could descend into the protected path.
fn protected_ancestor_dirs(
	cwd: &Path,
	protected_files: &[PathBuf],
	protected_dirs: &[PathBuf],
) -> Vec<PathBuf> {
	let mut out = Vec::new();
	for path in protected_files.iter().chain(protected_dirs) {
		if !path.starts_with(cwd) {
			continue;
		}
		let mut cursor = path.parent();
		while let Some(dir) = cursor {
			if dir == cwd || !dir.starts_with(cwd) {
				break;
			}
			out.push(dir.to_path_buf());
			cursor = dir.parent();
		}
	}
	out
}

/// Literal directory prefix before the first glob metacharacter.
fn glob_literal_prefix(pattern: &str) -> &str {
	let Some(index) = pattern.find(|ch| matches!(ch, '*' | '?' | '[' | '{')) else {
		return pattern;
	};
	let head = &pattern[..index];
	head.rfind('/').map_or("", |slash| &head[..=slash])
}

/// Maximum characters of tool detail rendered in a prompt; mirrors
/// `DEFAULT_PROMPT_TRUNCATE_CHARS` in `approval.ts`.
const APPROVAL_PROMPT_TRUNCATE_CHARS: usize = 2000;

/// Truncate detail for the prompt with the upstream elision marker.
fn truncate_for_prompt(value: &str, max_chars: usize) -> String {
	let chars = value.chars().count();
	if chars <= max_chars {
		return value.to_string();
	}
	let kept: String = value.chars().take(max_chars).collect();
	format!("{kept}[…{}ch elided…]", chars - max_chars)
}

/// Approval prompt body, matching `formatApprovalPrompt`: tool name, MCP
/// origin note, the tool's computed detail, then the `[y/N]` reply marker.
fn approval_prompt(tool: &str, detail: Option<&str>) -> String {
	let mut body = String::with_capacity(64 + detail.map_or(0, str::len));
	body.push_str("Allow tool: ");
	body.push_str(tool);
	if tool.starts_with("mcp__") {
		// Upstream adds this only for MCP tools without a custom `approval`
		// declaration (`approval.ts:270`); Rust MCP tools never declare one.
		body.push_str("\nOrigin: MCP server tool");
	}
	if let Some(detail) = detail.map(str::trim).filter(|detail| !detail.is_empty()) {
		body.push('\n');
		body.push_str(&truncate_for_prompt(detail, APPROVAL_PROMPT_TRUNCATE_CHARS));
	}
	body.push_str("\n[y/N] ");
	body
}

/// Flags a dropped approval future so its blocking stdin reader stops polling.
struct PromptAbort(std::sync::Arc<AtomicBool>);

impl Drop for PromptAbort {
	fn drop(&mut self) {
		self.0.store(true, Ordering::SeqCst);
	}
}

/// Read one approval line without blocking cancellation for the whole line.
/// Returns `Err` only when stdin is closed before an answer; an empty line is a
/// denial. The cancellation flag is checked before every read so a cancelled
/// prompt never consumes input intended for the next prompt.
fn read_prompt_answer(cancelled: std::sync::Arc<AtomicBool>) -> std::result::Result<bool, String> {
	let mut buf: Vec<u8> = Vec::new();
	loop {
		if cancelled.load(Ordering::SeqCst) {
			return Ok(false);
		}
		#[cfg(unix)]
		{
			if crate::runtime::poll_stdin_readable(100) {
				if cancelled.load(Ordering::SeqCst) {
					return Ok(false);
				}
				match crate::runtime::read_stdin_byte() {
					Some(b'\n') => break,
					Some(b'\r') => {},
					Some(byte) => buf.push(byte),
					None => return Err("approval required but stdin closed".to_string()),
				}
			}
		}
		#[cfg(not(unix))]
		{
			return Err("approval prompt requires a POSIX terminal".to_string());
		}
	}
	let answer = String::from_utf8_lossy(&buf).trim().to_ascii_lowercase();
	Ok(matches!(answer.as_str(), "y" | "yes"))
}
#[cfg(test)]
mod tests {
	use std::io::Cursor;

	use pi_agent::ToolApprover;

	use super::*;
	fn approvals(mode: ApprovalMode, allow: &[&str]) -> Approvals {
		Approvals::new(mode, allow.iter().map(ToString::to_string))
	}
	#[test]
	fn host_default_is_yolo() {
		assert_eq!(ApprovalMode::host_default(), ApprovalMode::Yolo);
	}

	#[test]
	fn d27_denies_internal_state_paths_canonically() {
		let root = std::env::temp_dir().join(format!("omp-approve-d27-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&root);
		std::fs::create_dir_all(root.join("state").join("ssh")).expect("state dir");
		let key = root.join("state").join("ssh").join("id_ed25519");
		std::fs::write(&key, b"secret").expect("key");
		std::fs::write(root.join("plain.txt"), b"ok").expect("plain");

		let mut policy = approvals(ApprovalMode::Yolo, &[]);
		policy.path_cwd = Some(root.clone());
		policy.extra_denied_paths = vec![root.join("state").join("ssh")];

		assert!(
			policy
				.internal_path_denial("read", &serde_json::json!({"path": "state/ssh/id_ed25519"}))
				.is_some(),
			"relative path inside a denied dir"
		);
		assert!(
			policy
				.internal_path_denial("read", &serde_json::json!({"paths": [key.to_string_lossy()]}))
				.is_some(),
			"absolute path inside a denied dir"
		);
		assert!(
			policy
				.internal_path_denial("read", &serde_json::json!({
					"path": crate::dirs::agent_dir().join("agent.db").to_string_lossy()
				}))
				.is_some(),
			"agent.db is always denied"
		);
		assert!(
			policy
				.internal_path_denial("read", &serde_json::json!({
					"path": crate::dirs::agent_subdir(
						crate::session::SESSIONS_SUBDIR,
						crate::dirs::AgentDirCategory::Data,
					)
					.join("project")
					.join("sessions.db-wal")
					.to_string_lossy()
				}))
				.is_some(),
			"sessions.db sidecar is denied"
		);
		assert!(
			policy
				.internal_path_denial("read", &serde_json::json!({"path": "plain.txt"}))
				.is_none(),
			"ordinary workspace paths stay allowed"
		);
		// `~` and `~user` expand against the launch HOME before canonicalizing.
		policy.home = Some(root.clone());
		assert!(
			policy
				.internal_path_denial(
					"read",
					&serde_json::json!({"path": "~/state/ssh/id_ed25519"})
				)
				.is_some(),
			"tilde path inside a denied dir"
		);
		// `read` selectors are stripped before the filesystem check.
		for selector in [":1-5", ":map", ":1-5:3"] {
			assert!(
				policy
					.internal_path_denial(
						"read",
						&serde_json::json!({
							"path": format!("state/ssh/id_ed25519{selector}")
						})
					)
					.is_some(),
				"selector {selector} must not bypass the denylist"
			);
		}
		// Bracket-encoded JSON arrays are the `grep`/`glob`/`ast_grep` shape.
		assert!(
			policy
				.internal_path_denial(
					"grep",
					&serde_json::json!({
						"path": format!(r#"["{}"]"#, key.display())
					})
				)
				.is_some(),
			"bracket JSON path array"
		);
		// A glob that descends into a protected directory is denied.
		assert!(
			policy
				.internal_path_denial("glob", &serde_json::json!({"path": "state/**"}))
				.is_some(),
			"glob descending into a protected dir"
		);
		assert!(
			policy
				.internal_path_denial("grep", &serde_json::json!({"path": "**/id_ed25519"}))
				.is_some(),
			"root-recursive glob overlapping a protected file"
		);
		assert!(
			policy
				.internal_path_denial("glob", &serde_json::json!({"path": "**/*.json"}))
				.is_some(),
			"root-recursive json glob overlapping router/ssh state"
		);
		// Edit-family targets: `apply_patch` headers and rename destinations.
		assert!(
			policy
				.internal_path_denial(
					"apply_patch",
					&serde_json::json!({
						"input": "*** Begin Patch\n*** Delete File: state/ssh/id_ed25519\n*** End Patch"
					})
				)
				.is_some(),
			"apply_patch delete header"
		);
		assert!(
			policy
				.internal_path_denial(
					"edit",
					&serde_json::json!({
						"path": "plain.txt",
						"edits": [{"rename": "state/ssh/id_ed25519"}]
					})
				)
				.is_some(),
			"edit rename destination"
		);

		// Router state defaults to `<PI_CONFIG_DIR>/router` and honors an
		// explicit host override.
		let default_router = crate::dirs::base_config_root().join("router").join("state.json");
		assert!(
			policy
				.internal_path_denial(
					"read",
					&serde_json::json!({"path": default_router.to_string_lossy().to_string()})
				)
				.is_some(),
			"default routerStateDir is protected even when unset"
		);
		policy.router_state_dir = Some(root.join("router"));
		std::fs::create_dir_all(root.join("router")).expect("router dir");
		std::fs::write(root.join("router").join("oauth.json"), b"{}").expect("router state");
		assert!(
			policy
				.internal_path_denial("read", &serde_json::json!({"path": "router/oauth.json"}))
				.is_some(),
			"routerStateDir contents are denied"
		);
		assert!(policy.is_path_protected(&root.join("state/ssh/id_ed25519")));
		assert!(!policy.is_path_protected(&root.join("visible.rs")));
		// Recursive/listing tools must not walk an ancestor of protected state,
		// including the implicit cwd when `path` is omitted.
		assert!(
			policy
				.internal_path_denial(
					"grep",
					&serde_json::json!({"path": root.to_string_lossy().to_string()})
				)
				.is_some(),
			"grep rooted at an ancestor directory"
		);
		assert!(
			policy.internal_path_denial("grep", &serde_json::json!({})).is_some(),
			"path-less grep inherits cwd, which is an ancestor"
		);
		// An extension-filtered glob cannot match the protected names; it must
		// stay allowed even though cwd is an ancestor.
		assert!(
			policy
				.internal_path_denial("glob", &serde_json::json!({"path": "**/*.rs"}))
				.is_none(),
			"benign **/*.rs glob must not be blanket-denied"
		);

		#[cfg(unix)]
		{
			let link = root.join("key-link");
			std::os::unix::fs::symlink(&key, &link).expect("symlink");
			assert!(
				policy
					.internal_path_denial("read", &serde_json::json!({"file": link.to_string_lossy()}))
					.is_some(),
				"symlink to a protected file"
			);
		}
		let _ = std::fs::remove_dir_all(&root);
	}

	struct RecordingAlternate {
		supported: bool,
		seen:     std::sync::Mutex<Vec<pi_agent::ApprovalHint>>,
	}

	#[async_trait::async_trait]
	impl pi_agent::ToolApprover for RecordingAlternate {
		fn supports_approval_hints(&self) -> bool {
			self.supported
		}

		async fn approve(&self, _name: &str, _args: &serde_json::Value) -> Result<(), String> {
			Ok(())
		}

		async fn approve_with_hint(
			&self,
			_name: &str,
			_args: &serde_json::Value,
			hint: pi_agent::ApprovalHint,
		) -> Result<(), String> {
			self.seen.lock().expect("hint lock").push(hint);
			Ok(())
		}
	}

	#[test]
	fn matrix_auto_approves_read_and_prompts_side_effects() {
		let ask = approvals(ApprovalMode::AlwaysAsk, &[]);
		assert_eq!(ask.decide("read", true), Decision::Auto);
		assert_eq!(ask.decide_tier("bash", ToolTier::Exec), Decision::Ask);

		let auto = approvals(ApprovalMode::AlwaysAsk, &["bash"]);
		assert_eq!(auto.decide_tier("bash", ToolTier::Exec), Decision::Auto);
		assert_eq!(auto.decide("write", false), Decision::Ask);

		let write = approvals(ApprovalMode::Write, &[]);
		assert_eq!(write.decide("read", true), Decision::Auto);
		assert_eq!(write.decide("write", false), Decision::Auto);
		// `decide` cannot express exec: `read_only = false` maps to the write
		// tier, which `write` mode auto-approves. Exec tools must consult
		// `decide_tier` for the real verdict.
		assert_eq!(write.decide("bash", false), Decision::Auto);
		assert_eq!(write.decide_tier("bash", ToolTier::Exec), Decision::Ask);

		let yolo = approvals(ApprovalMode::Yolo, &[]);
		assert_eq!(yolo.decide_tier("bash", ToolTier::Exec), Decision::Auto);
	}

	#[test]
	fn child_approvals_strip_the_ask_channel() {
		let mut approvals = approvals(ApprovalMode::AlwaysAsk, &[]);
		assert!(approvals.ask_channel().is_none());
		approvals.set_ask(Some(crate::ask::terminal_channel(None)));
		assert!(approvals.ask_channel().is_some());
		assert!(approvals.without_ask().ask_channel().is_none());
		assert_eq!(approvals.without_ask().mode, approvals.mode);
	}

	#[test]
	fn confirm_reads_yes_from_stdin() {
		let approvals = approvals(ApprovalMode::AlwaysAsk, &[]);
		let mut input = Cursor::new(b"y\n");
		let mut prompt = Vec::new();
		assert!(
			approvals
				.confirm("bash", false, Some("rm -rf build"), &mut input, &mut prompt)
				.expect("confirm")
		);
		assert!(
			String::from_utf8(prompt)
				.expect("utf8")
				.starts_with("Allow tool: bash")
		);

		let mut input = Cursor::new(b"\n");
		let mut prompt = Vec::new();
		assert!(
			!approvals
				.confirm("bash", false, None, &mut input, &mut prompt)
				.expect("confirm")
		);
	}

	#[test]
	fn approval_matrix_is_a_max_tier_gate() {
		// `APPROVAL_MODE_MAX_TIER`: always-ask=read, write=write, yolo=exec.
		for (mode, read, write, exec) in [
			(ApprovalMode::AlwaysAsk, Decision::Auto, Decision::Ask, Decision::Ask),
			(ApprovalMode::Write, Decision::Auto, Decision::Auto, Decision::Ask),
			(ApprovalMode::Yolo, Decision::Auto, Decision::Auto, Decision::Auto),
		] {
			let matrix = approvals(mode, &[]);
			assert_eq!(matrix.decide_tier("read", ToolTier::Read), read, "{mode:?}");
			assert_eq!(matrix.decide_tier("write", ToolTier::Write), write, "{mode:?}");
			assert_eq!(matrix.decide_tier("bash", ToolTier::Exec), exec, "{mode:?}");
		}
		// `write` mode still honors explicit allow and user prompt/deny.
		let write_mode = approvals(ApprovalMode::Write, &["bash"]);
		assert_eq!(write_mode.decide_tier("bash", ToolTier::Exec), Decision::Auto);
		let prompt = write_mode
			.clone()
			.with_tool_policies(["write".to_string()], ["write".to_string()]);
		assert_eq!(prompt.decide_tier("write", ToolTier::Write), Decision::Ask);
		// A user deny is reported as Ask only so the caller can surface the deny.
		let denied = write_mode.with_tool_policies(["read".to_string()], Vec::<String>::new());
		assert_eq!(denied.decide_tier("read", ToolTier::Read), Decision::Ask);
	}

	#[test]
	fn approval_prompt_matches_upstream_shape() {
		let plain = approval_prompt("bash", Some("cargo test"));
		assert!(plain.starts_with("Allow tool: bash\ncargo test\n"), "{plain}");
		assert!(plain.ends_with("[y/N] "), "{plain}");
		let no_detail = approval_prompt("write", None);
		assert_eq!(no_detail, "Allow tool: write\n[y/N] ");
		let mcp = approval_prompt("mcp__server__tool", Some("op: list"));
		assert!(mcp.contains("Origin: MCP server tool"), "{mcp}");
		let long = "x".repeat(APPROVAL_PROMPT_TRUNCATE_CHARS + 25);
		let truncated = approval_prompt("bash", Some(&long));
		assert!(truncated.contains("[…25ch elided…]"), "{}", truncated.len());
		assert!(!truncated.contains(&long));
	}

	#[test]
	fn allowed_tool_skips_the_prompt() {
		let approvals = approvals(ApprovalMode::AlwaysAsk, &["read"]);
		let mut input = Cursor::new(Vec::new());
		let mut prompt = Vec::new();
		assert!(
			approvals
				.confirm("read", true, None, &mut input, &mut prompt)
				.expect("confirm")
		);
	}

	#[test]
	fn arg_sensitive_classification_and_decide_tier() {
		use serde_json::json;

		// Local vs SSH paths
		assert_eq!(classify_tool("todo", &json!({})), ToolTier::Read);
		assert_eq!(classify_tool("glob", &json!({})), ToolTier::Read);
		assert_eq!(classify_tool("ask", &json!({})), ToolTier::Read);
		assert_eq!(
			classify_tool("read", &json!({"path": "/local/file.txt"})),
			ToolTier::Read
		);
		assert_eq!(
			classify_tool("read", &json!({"path": "ssh://host/file.txt"})),
			ToolTier::Exec
		);
		assert_eq!(
			classify_tool("grep", &json!({"paths": ["local", "ssh://remote"]})),
			ToolTier::Exec
		);
		assert_eq!(
			classify_tool("write", &json!({"path": "file.txt"})),
			ToolTier::Write
		);
		assert_eq!(
			classify_tool("write", &json!({"path": "ssh://box/f.txt"})),
			ToolTier::Exec
		);
		// Staging an AST preview is a write; only the later `write xd://resolve`
		// is read tier.
		assert_eq!(
			classify_tool("ast_edit", &json!({"ops": [], "paths": ["src"]})),
			ToolTier::Write
		);
		assert_eq!(classify_tool("bash", &json!({"command": "ls"})), ToolTier::Exec);
		assert_eq!(classify_tool("mcp__server_tool", &json!({})), ToolTier::Exec);

		// LSP is per action: reads stay auto in the read tier, rename/format/raw
		// request need explicit approval.
		for action in [
			"diagnostics",
			"definition",
			"type_definition",
			"implementation",
			"references",
			"hover",
			"symbols",
			"status",
			"capabilities",
		] {
			assert_eq!(
				classify_tool("lsp", &json!({"action": action})),
				ToolTier::Read,
				"lsp action {action}"
			);
		}
		for action in ["rename", "rename_file", "format", "reload", "request", "code_actions"] {
			assert_eq!(
				classify_tool("lsp", &json!({"action": action})),
				ToolTier::Write,
				"lsp action {action}"
			);
		}
		// Debug mutates the debuggee or session: exec tier except pure reads.
		for action in ["output", "threads", "stack_trace", "scopes", "variables", "sessions"] {
			assert_eq!(
				classify_tool("debug", &json!({"action": action})),
				ToolTier::Read,
				"debug action {action}"
			);
		}
		for action in ["launch", "attach", "continue", "evaluate", "set_breakpoint", "terminate"] {
			assert_eq!(
				classify_tool("debug", &json!({"action": action})),
				ToolTier::Exec,
				"debug action {action}"
			);
		}

		assert_eq!(
			extract_tool_detail("lsp", &json!({"action": "rename", "file": "src/lib.rs"})),
			Some("action: rename, file: src/lib.rs".to_string())
		);
		assert_eq!(
			extract_tool_detail("debug", &json!({"action": "launch", "program": "./app"})),
			Some("action: launch, program: ./app".to_string())
		);

		// Tier decisions
		let write_mode = approvals(ApprovalMode::Write, &[]);
		assert_eq!(write_mode.decide_tier("read", ToolTier::Read), Decision::Auto);
		assert_eq!(write_mode.decide_tier("write", ToolTier::Write), Decision::Auto);
		assert_eq!(write_mode.decide_tier("bash", ToolTier::Exec), Decision::Ask);
		assert_eq!(write_mode.decide_tier("read", ToolTier::Exec), Decision::Ask);

		let allow_bash = approvals(ApprovalMode::AlwaysAsk, &["bash"]);
		assert_eq!(allow_bash.decide_tier("bash", ToolTier::Exec), Decision::Auto);
		assert_eq!(allow_bash.decide_tier("write", ToolTier::Write), Decision::Ask);

		assert_eq!(classify_tool("recall", &json!({})), ToolTier::Read);
		assert_eq!(classify_tool("inspect_image", &json!({})), ToolTier::Read);
		assert_eq!(classify_tool("retain", &json!({})), ToolTier::Write);
		assert_eq!(classify_tool("reflect", &json!({})), ToolTier::Write);
		assert_eq!(classify_tool("memory_edit", &json!({})), ToolTier::Write);
		assert_eq!(
			classify_tool("github", &json!({"op": "search_issues"})),
			ToolTier::Read
		);
		assert_eq!(
			classify_tool("github", &json!({"op": "pr_create"})),
			ToolTier::Exec
		);

		let denied = Approvals::new(ApprovalMode::Yolo, Vec::<String>::new())
			.with_tool_policies(["bash".into()], Vec::<String>::new());
		assert!(denied.deny.contains("bash"));
		assert_eq!(denied.child_yolo().mode, ApprovalMode::Yolo);
		assert!(denied.child_yolo().deny.contains("bash"));
	}

	#[test]
	fn goal_get_is_read_tier_and_lifecycle_ops_stay_gated() {
		use serde_json::json;

		assert_eq!(classify_tool("goal", &json!({"op": "get"})), ToolTier::Read);
		for op in ["create", "resume", "drop", "complete"] {
			assert_ne!(
				classify_tool("goal", &json!({"op": op})),
				ToolTier::Read,
				"goal op {op} must stay gated"
			);
		}
		assert_ne!(classify_tool("goal", &json!({})), ToolTier::Read);
		assert_ne!(classify_tool("goal", &json!({"op": "unknown"})), ToolTier::Read);
		assert_eq!(
			classify_tool("goal", &json!({"op": 123})),
			ToolTier::Exec,
			"a non-string op must stay gated"
		);

		assert_eq!(
			extract_tool_detail("goal", &json!({"op": "create"})),
			Some("op: create".to_string())
		);
		assert_eq!(
			extract_tool_detail("goal", &json!({})),
			Some("op: (missing)".to_string())
		);
	}

	#[test]
	fn test_allow_mcp_tool_origin_matches_exact_colon_syntax() {
		let mut app = approvals(ApprovalMode::AlwaysAsk, &["mcp:my_server:my_tool"]);
		// Server-level allow does NOT auto-authorize all tools
		let mut server_level = approvals(ApprovalMode::AlwaysAsk, &["mcp:my_server"]);
		server_level.allow_mcp_tool_origin("my_server", "my_tool", "mcp__my_server_my_tool");
		assert_eq!(server_level.decide("mcp__my_server_my_tool", false), Decision::Ask);

		// Other tool on same server is NOT authorized
		app.allow_mcp_tool_origin("my_server", "other_tool", "mcp__my_server_other_tool");
		assert_eq!(app.decide("mcp__my_server_other_tool", false), Decision::Ask);

		// Same tool on other server is NOT authorized
		app.allow_mcp_tool_origin("other_server", "my_tool", "mcp__other_server_my_tool");
		assert_eq!(app.decide("mcp__other_server_my_tool", false), Decision::Ask);

		// Exact origin match authorizes execution
		app.allow_mcp_tool_origin("my_server", "my_tool", "mcp__my_server_my_tool");
		assert_eq!(app.decide("mcp__my_server_my_tool", false), Decision::Auto);
	}

	#[tokio::test]
	async fn bash_policy_forbidden_beats_yolo_and_allow_bash() {
		use pi_agent::ToolApprover;
		use serde_json::json;

		for app in [
			approvals(ApprovalMode::Yolo, &["bash"]),
			approvals(ApprovalMode::AlwaysAsk, &["bash"]),
		] {
			let error = app
				.approve("bash", &json!({"command": "rm -rf /"}))
				.await
				.expect_err("hard deny");
			assert!(error.contains("root"), "unexpected reason: {error}");
		}
	}

	#[tokio::test]
	async fn bash_policy_prompt_overrides_allow_bash_and_yolo() {
		use pi_agent::ToolApprover;
		use serde_json::json;

		let closed: Box<dyn std::io::BufRead + Send> =
			Box::new(Cursor::new(Vec::<u8>::new()));
		let input: ApprovalInput =
			std::sync::Arc::new(std::sync::Mutex::new(closed));
		let approvals = approvals(ApprovalMode::Yolo, &["bash"]).with_input(Some(input));
		let error = approvals
			.approve("bash", &json!({"command": "git push --force origin main"}))
			.await
			.expect_err("policy must force a prompt");
		assert!(
			error.contains("stdin closed") || error.contains("denied"),
			"unexpected reason: {error}"
		);
	}

	#[tokio::test]
	async fn bash_allow_rule_auto_approves_only_the_whole_line() {
		use pi_agent::ToolApprover;
		use pi_agent::shell_policy::{BashApproval, BashApprovalRule, BashPolicy};
		use serde_json::json;

		let policy = BashPolicy::new(vec![BashApprovalRule::new(
			"git status*",
			BashApproval::Allow,
		)]);
		let approvals = approvals(ApprovalMode::AlwaysAsk, &[]).with_bash_policy(policy);
		approvals
			.approve("bash", &json!({"command": "git status --short"}))
			.await
			.expect("allow rule matches the whole line");
	}

	#[cfg(unix)]
	fn permission_hook(script: &str) -> std::sync::Arc<pi_agent::hooks::HookEngine> {
		use pi_agent::hooks::{HookConfig, HookEngine, HookEvent, HookInvocation, HookRule};

		std::sync::Arc::new(HookEngine::new(
			HookConfig::new(vec![HookRule {
				event: HookEvent::PermissionRequest,
				matcher: None,
				invocation: HookInvocation::Shell(script.to_string()),
				timeout_ms: 2_000,
				fail_closed: false,
			}]),
			"approval-test",
			std::env::temp_dir(),
		))
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn permission_hook_allow_answers_the_prompt() {
		use pi_agent::ToolApprover;
		use serde_json::json;

		let approvals = approvals(ApprovalMode::AlwaysAsk, &[]).with_hooks(Some(permission_hook(
			r#"printf '%s' '{"hookSpecificOutput":{"permissionDecision":"allow"}}'"#,
		)));
		approvals
			.approve("write", &json!({"path": "file.txt"}))
			.await
			.expect("hook allow answers Ask");
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn permission_hook_deny_blocks_the_call() {
		use pi_agent::ToolApprover;
		use serde_json::json;

		let approvals = approvals(ApprovalMode::AlwaysAsk, &[])
			.with_hooks(Some(permission_hook("printf 'denied by hook' >&2; exit 2")));
		let error = approvals
			.approve("write", &json!({"path": "file.txt"}))
			.await
			.expect_err("hook denies");
		assert_eq!(error, "denied by hook");
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn permission_hook_cannot_bypass_forbidden_bash() {
		use pi_agent::ToolApprover;
		use serde_json::json;

		let approvals = approvals(ApprovalMode::AlwaysAsk, &[]).with_hooks(Some(permission_hook(
			r#"printf '%s' '{"hookSpecificOutput":{"permissionDecision":"allow"}}'"#,
		)));
		let error = approvals
			.approve("bash", &json!({"command": "shutdown -h now"}))
			.await
			.expect_err("forbidden command must be denied before hooks");
		assert!(
			error.contains("power control") || error.contains("forbidden"),
			"unexpected reason: {error}"
		);
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn permission_hook_cannot_bypass_policy_prompt() {
		use pi_agent::ToolApprover;
		use pi_agent::shell_policy::{BashApproval, BashApprovalRule, BashPolicy};
		use serde_json::json;

		let policy = BashPolicy::new(vec![BashApprovalRule::new(
			"git push*",
			BashApproval::Prompt,
		)]);
		let approvals = approvals(ApprovalMode::Yolo, &[])
			.with_bash_policy(policy)
			.with_hooks(Some(permission_hook(
				r#"printf '%s' '{"hookSpecificOutput":{"permissionDecision":"allow"}}'"#,
			)))
			.with_input(Some(std::sync::Arc::new(std::sync::Mutex::new(Box::new(
				Cursor::new(b"n\n".to_vec()),
			)))));
		approvals
			.approve("bash", &json!({"command": "git push origin main"}))
			.await
			.expect_err("policy prompt survives a hook allow");
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn pre_tool_hint_forces_prompt_over_yolo_and_hook_allow() {
		use pi_agent::{ApprovalHint, ToolApprover};
		use serde_json::json;

		let approvals = approvals(ApprovalMode::Yolo, &[])
			.with_hooks(Some(permission_hook(
				r#"printf '%s' '{"hookSpecificOutput":{"permissionDecision":"allow"}}'"#,
			)))
			.with_input(Some(std::sync::Arc::new(std::sync::Mutex::new(Box::new(
				Cursor::new(b"n\n".to_vec()),
			)))));
		approvals
			.approve_with_hint(
				"write",
				&json!({"path": "file.txt"}),
				ApprovalHint { force_ask: true },
			)
			.await
			.expect_err("forced ask survives yolo and hook allow");
	}

	#[tokio::test]
	async fn legacy_alternate_cannot_auto_approve_a_policy_prompt() {
		use pi_agent::ToolApprover;
		use pi_agent::shell_policy::{BashApproval, BashApprovalRule, BashPolicy};
		use serde_json::json;

		let policy = BashPolicy::new(vec![BashApprovalRule::new(
			"git push*",
			BashApproval::Prompt,
		)]);
		let mut app = approvals(ApprovalMode::Yolo, &[]).with_bash_policy(policy);
		app.set_approver(Some(std::sync::Arc::new(RecordingAlternate {
			supported: false,
			seen: std::sync::Mutex::new(Vec::new()),
		})));
		let error = app
			.approve("bash", &json!({"command": "git push origin main"}))
			.await
			.expect_err("legacy approver must not swallow a policy prompt");
		assert!(error.contains("does not honor forced prompts"), "{error}");
	}

	#[tokio::test]
	async fn hub_start_enforces_forbidden_bash_policy() {
		use pi_agent::ToolApprover;
		use serde_json::json;

		let approvals = approvals(ApprovalMode::Yolo, &["hub"]);
		let error = approvals
			.approve(
				"hub",
				&json!({
					"op": "start",
					"name": "power",
					"application": "shutdown",
					"args": ["-h", "now"],
				}),
			)
			.await
			.expect_err("hub start must not bypass a hard deny");
		assert!(error.contains("power control"), "unexpected reason: {error}");
	}

	#[tokio::test]
	async fn hub_start_forced_prompt_and_non_start_ops_stay_unaffected() {
		use pi_agent::ToolApprover;
		use pi_agent::shell_policy::{BashApproval, BashApprovalRule, BashPolicy};
		use serde_json::json;

		let policy = BashPolicy::new(vec![BashApprovalRule::new(
			"git push*",
			BashApproval::Prompt,
		)]);
		let closed: Box<dyn std::io::BufRead + Send> =
			Box::new(Cursor::new(Vec::<u8>::new()));
		let input: ApprovalInput =
			std::sync::Arc::new(std::sync::Mutex::new(closed));
		let start_approvals = approvals(ApprovalMode::Yolo, &["hub"])
			.with_bash_policy(policy)
			.with_input(Some(input));
		let error = start_approvals
			.approve(
				"hub",
				&json!({
					"op": "start",
					"name": "push",
					"application": "git",
					"args": ["push", "origin", "main"],
				}),
			)
			.await
			.expect_err("policy prompt must survive yolo");
		assert!(
			error.contains("stdin closed") || error.contains("denied"),
			"unexpected reason: {error}"
		);

		// A start without `application` never reaches the policy.
		start_approvals
			.approve("hub", &json!({"op": "start", "name": "empty"}))
			.await
			.expect("missing application is allowed");

		// Non-start ops do not build a command line.
		let prompt_everything = BashPolicy::new(vec![BashApprovalRule::new(
			"*",
			BashApproval::Prompt,
		)]);
		let non_start_approvals = approvals(ApprovalMode::Yolo, &["hub"])
			.with_bash_policy(prompt_everything);
		non_start_approvals
			.approve("hub", &json!({"op": "ps"}))
			.await
			.expect("ps is unaffected");
		non_start_approvals
			.approve("hub", &json!({"op": "list"}))
			.await
			.expect("list is unaffected");
	}

	#[tokio::test]
	async fn hub_start_ignores_bash_allow_rules() {
		use pi_agent::ToolApprover;
		use pi_agent::shell_policy::{BashApproval, BashApprovalRule, BashPolicy};
		use serde_json::json;

		let policy = BashPolicy::new(vec![BashApprovalRule::new(
			"git status*",
			BashApproval::Allow,
		)]);
		let closed: Box<dyn std::io::BufRead + Send> =
			Box::new(Cursor::new(Vec::<u8>::new()));
		let input: ApprovalInput =
			std::sync::Arc::new(std::sync::Mutex::new(closed));
		let approvals = approvals(ApprovalMode::AlwaysAsk, &[])
			.with_bash_policy(policy)
			.with_input(Some(input));
		let error = approvals
			.approve(
				"hub",
				&json!({
					"op": "start",
					"name": "status",
					"application": "git",
					"args": ["status"],
				}),
			)
			.await
			.expect_err("a bash allow rule must not auto-approve a hub start");
		assert!(
			error.contains("stdin closed") || error.contains("denied"),
			"unexpected reason: {error}"
		);
	}

	#[tokio::test]
	async fn hub_start_padded_op_still_reaches_bash_policy() {
		use pi_agent::ToolApprover;
		use pi_agent::shell_policy::{BashApproval, BashApprovalRule, BashPolicy};
		use serde_json::json;

		// A padded op must classify as `start`, so a deny rule hard-denies
		// even under yolo instead of returning an early allow.
		let denied = approvals(ApprovalMode::Yolo, &["hub"])
			.with_bash_policy(BashPolicy::new(vec![BashApprovalRule::new(
				"curl*",
				BashApproval::Deny,
			)]));
		let error = denied
			.approve(
				"hub",
				&json!({
					"op": " start ",
					"name": "fetch",
					"application": "curl",
					"args": ["https://example.com"],
				}),
			)
			.await
			.expect_err("a padded start must not bypass a hard deny");
		assert!(error.contains("curl*"), "unexpected reason: {error}");

		// Likewise a prompt rule must force the ask under yolo.
		let closed: Box<dyn std::io::BufRead + Send> =
			Box::new(Cursor::new(Vec::<u8>::new()));
		let input: ApprovalInput =
			std::sync::Arc::new(std::sync::Mutex::new(closed));
		let prompted = approvals(ApprovalMode::Yolo, &["hub"])
			.with_bash_policy(BashPolicy::new(vec![BashApprovalRule::new(
				"git push*",
				BashApproval::Prompt,
			)]))
			.with_input(Some(input));
		let error = prompted
			.approve(
				"hub",
				&json!({
					"op": " start ",
					"name": "push",
					"application": "git",
					"args": ["push", "origin", "main"],
				}),
			)
			.await
			.expect_err("a padded start must not bypass a forced prompt");
		assert!(
			error.contains("stdin closed") || error.contains("denied"),
			"unexpected reason: {error}"
		);
	}

	#[tokio::test]
	async fn hub_start_skips_hub_directed_interceptors_but_keeps_other_checks() {
		use pi_agent::ToolApprover;
		use pi_agent::shell_policy::{BashInterceptor, BashPolicy, default_interceptor_rules};
		use serde_json::json;

		let interceptor = BashInterceptor {
			enabled: Some(true),
			rules:   default_interceptor_rules(),
		};
		let approvals = approvals(ApprovalMode::Yolo, &["hub"])
			.with_bash_policy(BashPolicy::new(Vec::new()).with_interceptor(interceptor));
		for args in [
			json!({"op": "start", "name": "vite", "application": "vite"}),
			json!({
				"op": "start",
				"name": "dev",
				"application": "npm",
				"args": ["run", "dev"],
			}),
		] {
			approvals
				.approve("hub", &args)
				.await
				.expect("hub-redirecting interceptor must not block hub start");
		}

		// Non-hub interceptors still apply.
		let error = approvals
			.approve(
				"hub",
				&json!({"op": "start", "name": "read", "application": "cat", "args": ["file"]}),
			)
			.await
			.expect_err("the read interceptor still applies");
		assert!(error.contains("cat/head/tail"), "unexpected reason: {error}");

		// Built-in hard denies still apply.
		let error = approvals
			.approve(
				"hub",
				&json!({"op": "start", "name": "power", "application": "shutdown"}),
			)
			.await
			.expect_err("hard deny still applies");
		assert!(error.contains("power control"), "unexpected reason: {error}");
	}

	#[tokio::test]
	async fn hint_aware_alternate_receives_force_ask() {
		use pi_agent::ApprovalHint;
		use pi_agent::ToolApprover;
		use serde_json::json;

		let recorder = std::sync::Arc::new(RecordingAlternate {
			supported: true,
			seen: std::sync::Mutex::new(Vec::new()),
		});
		let mut app = approvals(ApprovalMode::Yolo, &[]);
		app.set_approver(Some(recorder.clone()));
		app.approve_with_hint(
			"write",
			&json!({"path": "file.txt"}),
			ApprovalHint { force_ask: true },
		)
		.await
		.expect("hint-aware alternate is asked");
		assert_eq!(
			*recorder.seen.lock().expect("hint lock"),
			[ApprovalHint { force_ask: true }]
		);
	}
}
