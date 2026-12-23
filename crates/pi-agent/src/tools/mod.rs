pub mod agent_output;
pub mod auto_generated_guard;
pub mod ask;
pub mod ast_edit;
pub mod atomic_publish;
pub mod ast_grep;
pub mod checkpoint;
pub mod conflict;
pub mod edit_variants;
pub mod hashline;
pub(crate) mod history_files;
pub mod github_tool;
pub mod history_format;
pub mod hub;
pub mod inspect_image;
pub mod hub_park;
pub mod internal_urls;
pub mod internal_urls_agent;
pub mod internal_urls_artifact;
pub mod internal_urls_github;
pub mod internal_urls_mcp_prompt;
pub mod memory_tools;
pub mod naming;
pub mod pending;
pub mod process;
pub mod read;
mod read_archive;
mod read_doc;
mod read_sqlite;
mod repo_map;
pub mod registry;
pub mod scheduler;
pub mod search_query;
pub mod ssh;
pub mod staged_ops;
pub mod task;
pub mod task_catalog;
pub mod task_isolation;
pub mod think;
pub mod todo;
pub mod yield_tool;
pub mod web_search;

pub use ask::AskTool;
pub use ast_edit::{AstEditTool, PreviewDisplay};
pub use ast_grep::AstGrepTool;
pub use checkpoint::{
	CheckpointController, CheckpointState, CheckpointTool, CompletedRewindState, RewindTool,
};
pub use conflict::{ConflictHistory, ConflictScope, ParsedConflictUri, parse_conflict_uri};
pub use github_tool::GithubTool;
pub use hub::HubTool;
pub use memory_tools::{
	MemoryEditOp, MemoryEditTool, MemoryHit, MemoryItem, MemoryToolBackend, RecallTool,
	ReflectTool, RetainTool,
};
pub use internal_urls::{
	InternalResource, InternalUrl, InternalUrlRouter, ProtocolHandler, ResolveContext, UrlScope,
	WriteContext,
};
pub use pending::{PendingAction, PendingStore, REJECT_DEVICE_PATH, RESOLVE_DEVICE_PATH};
pub use read::{ReadSnapshotSink, ReadTool};
pub use inspect_image::{
	InspectImageTool, VisionImage, VisionModelCaller, VisionResponse,
};
pub use task::TaskTool;
pub use think::ThinkTool;
pub use todo::TodoTool;
pub use yield_tool::YieldTool;
pub use web_search::{GatewaySearchConfig, SearxngConfig, WebSearchTool};
pub use staged_ops::{FileOpsAction, OpKind, PreparedOp};

use std::{
	collections::{BTreeMap, BinaryHeap, HashMap},
	io::Write,
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex,
		atomic::{AtomicU64, AtomicUsize, Ordering},
	},
};

use async_trait::async_trait;
use regex::RegexBuilder;
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::state::{
	AcpClientBridge, AcpClientError, AgentContext, PlanWriteOp, PlanWriteTarget, ProposeHandler,
	ToolResult,
};
use crate::tool::{Tool, ToolError, tool_result};
use crate::tools::conflict::{ConflictEntry, ConflictId};
use crate::tools::process::{ProcessBackend, ProcessError, ProcessSpec, RestartPolicy};
use crate::workspace_writer::{FileVersion, WorkspaceWriter};

/// Captured stdout+stderr budget for one bash call.
const MAX_BASH_OUTPUT_BYTES: usize = 64 * 1024;
/// In-memory ceiling for the full transcript handed to an artifact sink.
/// Larger output is not buffered; the caller keeps only the bounded tail.
const MAX_BASH_ARTIFACT_BYTES: usize = 8 * 1024 * 1024;
/// Bash `timeout` bounds in seconds, matching the TypeScript tool.
const DEFAULT_BASH_TIMEOUT_SECS: f64 = 300.0;
const MIN_BASH_TIMEOUT_SECS: f64 = 1.0;
const MAX_BASH_TIMEOUT_SECS: f64 = 3600.0;
/// Soft size note for conflict:// payloads only (ordinary write has no byte cap).
const MAX_CONFLICT_WRITE_BYTES: usize = 4 * 1024 * 1024;
/// Bytes accepted by one `edit` call: the whole file is read and rewritten.
pub(crate) const MAX_EDIT_BYTES: usize = 4 * 1024 * 1024;
/// Default and maximum entries returned by `glob`.
const DEFAULT_GLOB_LIMIT: usize = 200;
const MAX_GLOB_LIMIT: usize = 200;
const MAX_GLOB_ENTRIES: usize = MAX_GLOB_LIMIT;
/// Files scanned and bytes read per file by `grep`.
const MAX_GREP_FILES: usize = 2000;
const MAX_GREP_FILE_BYTES: usize = 4 * 1024 * 1024;
/// Matches and characters returned by `grep`.
const MAX_GREP_MATCHES: usize = 100;
const MAX_GREP_OUTPUT_BYTES: usize = 32 * 1024;
/// Characters of a single matched line kept in `grep` output.
const MAX_GREP_LINE_CHARS: usize = 200;

/// Rolling string buffer that keeps the TAIL of long output past `cap`.
struct BoundedText {
	text: String,
	dropped: usize,
	cap: usize,
}

impl BoundedText {
	fn new(cap: usize) -> Self {
		Self { text: String::with_capacity(cap.min(8 * 1024)), dropped: 0, cap }
	}

	fn push(&mut self, chunk: &str) {
		if chunk.is_empty() {
			return;
		}
		self.text.push_str(chunk);
		if self.text.len() <= self.cap {
			return;
		}
		let overflow = self.text.len() - self.cap;
		let cut = ceil_char_boundary(&self.text, overflow);
		self.dropped = self.dropped.saturating_add(cut);
		self.text.drain(..cut);
	}

	fn finish(self) -> String {
		self.finish_with_artifact(None)
	}

	fn finish_with_artifact(self, artifact: Option<&str>) -> String {
		if self.dropped == 0 {
			return self.text;
		}
		let mut out = format!(
			"[output truncated: {} earlier bytes dropped; showing tail]\n{}",
			self.dropped, self.text
		);
		if let Some(id) = artifact {
			out.push_str(&format!("\n[raw output: artifact://{id}]"));
		}
		out
	}
}

fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
	if index >= text.len() {
		return text.len();
	}
	while index < text.len() && !text.is_char_boundary(index) {
		index += 1;
	}
	index
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
	if index >= text.len() {
		return text.len();
	}
	while index > 0 && !text.is_char_boundary(index) {
		index -= 1;
	}
	index
}

/// Optional host sink that persists the full bash transcript when the inline
/// tail window truncates. Returns an artifact id for `artifact://ID`.
#[async_trait]
pub trait BashArtifactSink: Send + Sync {
	async fn save_bash_output(&self, full: &str) -> Option<String>;
}

/// Optional PTY hooks for Wave2 interactive UI. Resize is stubbed until the
/// terminal bridge owns a live session.
#[derive(Clone, Default)]
pub struct BashPtyHooks {
	/// Called when cols/rows change; unused until interactive PTY lands.
	pub on_resize: Option<Arc<dyn Fn(u16, u16) + Send + Sync>>,
}

/// Read at most `cap` bytes from a regular file.
pub(crate) async fn read_capped(path: &Path, cap: usize) -> std::io::Result<(Vec<u8>, u64)> {
	let file = tokio::fs::File::open(path).await?;
	let mut bytes = Vec::new();
	file.take(cap as u64).read_to_end(&mut bytes).await?;
	let size = tokio::fs::metadata(path).await?.len();
	Ok((bytes, size))
}

/// Characters that terminate a bare `cd` path token (mirrors OMP
/// `CD_TARGET_TERMINATORS`).
fn is_cd_target_terminator(ch: char) -> bool {
	matches!(ch, ' ' | '\t' | ';' | '&' | '|' | '<' | '>' | '(' | ')' | '\n' | '\r')
}

fn extract_leading_cd_target(command: &str) -> Option<(String, String)> {
	let after_cd = command.strip_prefix("cd")?;
	if !after_cd.starts_with([' ', '\t']) {
		return None;
	}
	let mut i = 2 + after_cd
		.chars()
		.take_while(|c| *c == ' ' || *c == '\t')
		.count();
	let mut path = String::new();
	let mut in_single = false;
	let mut in_double = false;
	while i < command.len() {
		let ch = command[i..].chars().next()?;
		let ch_len = ch.len_utf8();
		if in_single {
			if ch == '\'' {
				in_single = false;
				i += ch_len;
				continue;
			}
			path.push(ch);
			i += ch_len;
			continue;
		}
		if in_double {
			if ch == '\\' && i + 1 < command.len() {
				let next = command[i + 1..].chars().next()?;
				if next == '\n' || next == '\r' {
					return None;
				}
				if matches!(next, '"' | '\\' | '$' | '`') {
					path.push(next);
					i += 1 + next.len_utf8();
					continue;
				}
			}
			if ch == '"' {
				in_double = false;
				i += ch_len;
				continue;
			}
			path.push(ch);
			i += ch_len;
			continue;
		}
		if ch == '\'' {
			in_single = true;
			i += ch_len;
			continue;
		}
		if ch == '"' {
			in_double = true;
			i += ch_len;
			continue;
		}
		if ch == '\\' && i + 1 < command.len() {
			let next = command[i + 1..].chars().next()?;
			if next == '\n' || next == '\r' {
				return None;
			}
			path.push(next);
			i += 1 + next.len_utf8();
			continue;
		}
		if is_cd_target_terminator(ch) {
			break;
		}
		path.push(ch);
		i += ch_len;
	}
	if in_single || in_double || path.is_empty() {
		return None;
	}
	if path.contains(['$', '`', '(']) {
		return None;
	}
	while i < command.len() && matches!(command.as_bytes()[i], b' ' | b'\t') {
		i += 1;
	}
	if i + 1 >= command.len() || &command[i..i + 2] != "&&" {
		return None;
	}
	i += 2;
	while i < command.len() && matches!(command.as_bytes()[i], b' ' | b'\t') {
		i += 1;
	}
	// A later `||`/`;`/pipe/background operator can observe the exit status of
	// `cd` itself (`cd missing && run || fallback`), so hoisting `cd` out of
	// the script would skip the fallback branch. Let the shell run it whole.
	if has_top_level_control_flow(&command[i..]) {
		return None;
	}
	Some((path, command[i..].to_string()))
}

/// True when a top-level `||`, `;`, pipe, background `&`, or unquoted newline
/// appears in `script` outside quotes and parentheses.
fn has_top_level_control_flow(script: &str) -> bool {
	let mut chars = script.chars().peekable();
	let mut parens = 0usize;
	while let Some(ch) = chars.next() {
		match ch {
			'\'' => {
				for c in chars.by_ref() {
					if c == '\'' {
						break;
					}
				}
			},
			'"' => {
				while let Some(c) = chars.next() {
					if c == '\\' {
						chars.next();
					} else if c == '"' {
						break;
					}
				}
			},
			'\\' => {
				chars.next();
			},
			'(' => parens += 1,
			')' => parens = parens.saturating_sub(1),
			';' | '|' if parens == 0 => return true,
			'\n' | '\r' if parens == 0 => return true,
			'&' if parens == 0 => {
				if chars.peek() == Some(&'&') {
					chars.next();
				} else {
					return true;
				}
			},
			_ => {},
		}
	}
	false
}

/// Append the skipped-file count to a grep result, when there is one.
fn skip_note(base: &str, skipped: usize) -> String {
	if skipped == 0 {
		base.to_string()
	} else {
		format!("{base} ({skipped} file(s) skipped: unreadable)")
	}
}

/// Portable shell variable name: `[A-Za-z_][A-Za-z0-9_]*`.
fn is_valid_env_name(name: &str) -> bool {
	let mut chars = name.chars();
	match chars.next() {
		Some(first) if first.is_ascii_alphabetic() || first == '_' => {},
		_ => return false,
	}
	chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Resolve the per-call `cwd`: empty means the agent cwd, `~` means `$HOME`,
/// absolute paths are taken as given, and relative paths are joined to the
/// agent cwd.
fn resolve_bash_cwd(raw: Option<&str>, ctx: &AgentContext) -> Result<PathBuf, String> {
	resolve_bash_cwd_from(raw, &ctx.cwd, ctx)
}

/// Resolve a cwd relative to `base` instead of the agent project root.
fn resolve_bash_cwd_from(
	raw: Option<&str>,
	base: &Path,
	ctx: &AgentContext,
) -> Result<PathBuf, String> {
	let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
		return Ok(base.to_path_buf());
	};
	if raw == "~" || raw.starts_with("~/") {
		let Some(home) = ctx.env.get("HOME").map(PathBuf::from) else {
			return Err("Cannot resolve '~': HOME is not set".to_string());
		};
		return Ok(if raw == "~" { home } else { home.join(&raw[2..]) });
	}
	let path = PathBuf::from(raw);
	Ok(if path.is_absolute() { path } else { base.join(path) })
}

/// Report a `cwd` that cannot be entered, before any command runs.
async fn invalid_bash_cwd(path: &Path) -> Option<ToolResult> {
	match tokio::fs::metadata(path).await {
		Ok(meta) if meta.is_dir() => None,
		Ok(_) => {
			Some(tool_result(format!("Working directory is not a directory: {}", path.display()), true))
		},
		Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
			Some(tool_result(format!("Working directory does not exist: {}", path.display()), true))
		},
		Err(err) => Some(tool_result(
			format!("Cannot access working directory {}: {err}", path.display()),
			true,
		)),
	}
}

/// Overlay a per-call `env` object onto the agent environment.
fn bash_env(
	raw: Option<&Value>,
	base: &HashMap<String, String>,
) -> Result<HashMap<String, String>, ToolError> {
	let Some(value) = raw.filter(|value| !value.is_null()) else {
		let mut env = base.clone();
		env.remove("NO_COLOR");
		env.remove("CI");
		return Ok(env);
	};
	let Some(object) = value.as_object() else {
		return Err(ToolError::InvalidArguments("'env' must be an object of string values".to_string()));
	};
	let mut env = base.clone();
	for (name, value) in object {
		if !is_valid_env_name(name) {
			return Err(ToolError::InvalidArguments(format!("Invalid bash env name: {name}")));
		}
		let Some(text) = value.as_str() else {
			return Err(ToolError::InvalidArguments(format!("'env' value for {name} must be a string")));
		};
		env.insert(name.clone(), text.to_string());
	}
	// OMP bash-executor strips these so host CI coloring never leaks into tool runs.
	env.remove("NO_COLOR");
	env.remove("CI");
	Ok(env)
}

/// Resolve the per-call `timeout` in seconds: default 300, `0` disables the
/// deadline, and nonzero values clamp to `1..=3600` seconds.
fn bash_timeout_ms(
	raw: Option<&Value>,
	max_timeout_secs: Option<f64>,
) -> Result<Option<u32>, ToolError> {
	let upper = max_timeout_secs
		.filter(|v| v.is_finite() && *v > 0.0)
		.map(|v| v.min(MAX_BASH_TIMEOUT_SECS))
		.unwrap_or(MAX_BASH_TIMEOUT_SECS);
	let Some(value) = raw.filter(|value| !value.is_null()) else {
		let default = DEFAULT_BASH_TIMEOUT_SECS.min(upper);
		return Ok(Some((default * 1000.0) as u32));
	};
	let Some(seconds) = value.as_f64() else {
		return Err(ToolError::InvalidArguments("'timeout' must be a number of seconds".to_string()));
	};
	if !seconds.is_finite() {
		return Err(ToolError::InvalidArguments("'timeout' must be a finite number".to_string()));
	}
	if seconds == 0.0 {
		if let Some(max) = max_timeout_secs.filter(|v| v.is_finite() && *v > 0.0) {
			return Ok(Some((max.min(MAX_BASH_TIMEOUT_SECS) * 1000.0).round() as u32));
		}
		return Ok(None);
	}
	let lower = MIN_BASH_TIMEOUT_SECS.min(upper);
	let clamped = seconds.clamp(lower, upper);
	Ok(Some((clamped * 1000.0).round() as u32))
}

/// Reject arguments whose TypeScript semantics live in a separate subsystem.
/// `timeout_ms` is the removed legacy spelling and is rejected in both run
/// modes; a *foreground* PTY needs the interactive terminal bridge this
/// headless tool does not own (supervised PTYs run via `hub start` or `bash
/// async` with `pty:true`). Background PTYs are validated by
/// `execute_background` before the supervisor starts the process.
fn reject_unsupported_bash_args(args: &Value, _run_async: bool) -> Result<(), ToolError> {
	if args.get("timeout_ms").is_some() {
		return Err(ToolError::InvalidArguments(
			"'timeout_ms' was removed; pass 'timeout' in seconds".to_string(),
		));
	}
	Ok(())
}

fn foreground_pty_requested(args: &Value) -> Result<bool, ToolError> {
	match args.get("pty") {
		None | Some(Value::Null) => Ok(false),
		Some(value) => value
			.as_bool()
			.ok_or_else(|| ToolError::InvalidArguments("'pty' must be a boolean".to_string())),
	}
}

/// Where a foreground command executes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BashEngine {
	/// The agent's persistent [`pi_shell::Shell`] from [`AgentContext::shell`].
	Persistent,
	/// Stateless compatibility path for embedders and contract tests. Never
	/// selected implicitly by a product registry.
	LegacyOneShot,
}


/// POSIX single-quote `value` so it can be inserted into shell text without
/// word splitting, globbing, command substitution, or metacharacter injection.
fn shell_quote_path(value: &str) -> String {
	format!("'{}'", value.replace('\'', "'\\''"))
}

/// Shell quoting context at a point inside bash command text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShellQuoteState {
	/// Unquoted: word splitting, globbing, and expansions are active.
	Outside,
	/// Inside `'...'`: everything is literal and `'` cannot appear.
	Single,
	/// Inside `"..."`: `$()`, backticks, `\`, and `"` remain active.
	Double,
}

/// Quote state after scanning `text` from the start of a command.
fn shell_quote_state_at(text: &str) -> ShellQuoteState {
	let mut state = ShellQuoteState::Outside;
	let mut escaped = false;
	for ch in text.chars() {
		if escaped {
			escaped = false;
			continue;
		}
		match state {
			ShellQuoteState::Outside => match ch {
				'\\' => escaped = true,
				'\'' => state = ShellQuoteState::Single,
				'"' => state = ShellQuoteState::Double,
				_ => {},
			},
			ShellQuoteState::Single => {
				if ch == '\'' {
					state = ShellQuoteState::Outside;
				}
			},
			ShellQuoteState::Double => match ch {
				'\\' => escaped = true,
				'"' => state = ShellQuoteState::Outside,
				_ => {},
			},
		}
	}
	state
}

/// Insert `path` so the expansion keeps its surrounding shell quote context.
///
/// `Single` stays inside the existing quotes and escapes apostrophes;
/// `Double` closes the double quote, inserts a single-quoted path, and reopens
/// it, so `$()`, backticks, `\`, and literal `'` in the path stay inert.
fn shell_insert_for_context(state: ShellQuoteState, path: &str) -> String {
	match state {
		ShellQuoteState::Outside => shell_quote_path(path),
		ShellQuoteState::Single => path.replace('\'', "'\\''"),
		ShellQuoteState::Double => format!("\"{}\"", shell_quote_path(path)),
	}
}

async fn expand_bash_path_url(
	raw: &str,
	router: &InternalUrlRouter,
	scope: &UrlScope,
	ctx: &AgentContext,
) -> Result<String, ToolError> {
	if !raw.contains("://") {
		return Ok(raw.to_string());
	}
	if !router.can_handle(raw) {
		return Ok(raw.to_string());
	}
	let resolve_ctx = scope.resolve_context(&ctx.cwd, &ctx.cancellation_token);
	match router.resolve(raw, &resolve_ctx).await {
		Ok(resource) => {
			if let Some(path) = resource.source_path {
				Ok(path.to_string_lossy().into_owned())
			} else {
				Ok(raw.to_string())
			}
		},
		Err(_) => Ok(raw.to_string()),
	}
}

async fn expand_bash_internal_urls(
	command: &str,
	router: &InternalUrlRouter,
	scope: &UrlScope,
	ctx: &AgentContext,
) -> Result<String, ToolError> {
	let mut out = command.to_string();
	let candidates: Vec<String> = command
		.split_whitespace()
		.filter(|token| token.contains("://"))
		.map(|token| {
			token
				.trim_matches(|c| matches!(c, '"' | '\'' | ';' | ',' | ')' | '('))
				.to_string()
		})
		.collect();
	for token in candidates {
		let Some(pos) = out.find(&token) else { continue };
		let Ok(expanded) = expand_bash_path_url(&token, router, scope, ctx).await else {
			continue;
		};
		if expanded != token {
			let state = shell_quote_state_at(&out[..pos]);
			let insert = shell_insert_for_context(state, &expanded);
			out.replace_range(pos..pos + token.len(), &insert);
		}
	}
	Ok(out)
}

/// Builtin bash execution tool.
///
/// Foreground execution uses the agent's persistent shell handle mounted on
/// [`AgentContext::shell`], so `cd`, exported variables, functions, and live
/// background jobs survive between calls. `BashTool::legacy_one_shot` is the
/// explicit opt-in for stateless execution. When a process backend is wired in
/// (`with_processes`), `async:true` starts a real supervised OS process through
/// the same [`ProcessBackend`] that serves `hub` process ops, so `hub ps`,
/// `logs`, `wait`, `send`, and `stop` operate on the exact job id returned here.
pub struct BashTool {
	processes: Option<Arc<dyn ProcessBackend>>,
	owner: Option<String>,
	/// ACP client reverse bridge; `None` keeps every command local.
	acp: Option<Arc<dyn AcpClientBridge>>,
	engine: BashEngine,
	/// Optional full-output artifact sink used when the inline tail truncates.
	artifact_sink: Option<Arc<dyn BashArtifactSink>>,
	/// `tools.maxTimeout` ceiling in seconds (`None` = tool default only).
	max_timeout_secs: Option<f64>,
	/// Wave2 interactive PTY hooks (resize); unused until a terminal UI mounts.
	pty_hooks: BashPtyHooks,
	/// Optional internal-URL router for expanding `local://`/`artifact://` in cwd/env/command.
	internal_urls: Option<(Arc<InternalUrlRouter>, UrlScope)>,
}

impl BashTool {
	#[must_use]
	pub fn new() -> Self {
		Self {
			processes: None,
			owner: None,
			acp: None,
			engine: BashEngine::Persistent,
			artifact_sink: None,
			max_timeout_secs: None,
			pty_hooks: BashPtyHooks::default(),
			internal_urls: None,
		}
	}

	/// Explicit stateless mode: each foreground call gets a fresh shell and a
	/// missing [`AgentContext::shell`] is not an error.
	#[must_use]
	pub fn legacy_one_shot() -> Self {
		Self {
			processes: None,
			owner: None,
			acp: None,
			engine: BashEngine::LegacyOneShot,
			artifact_sink: None,
			max_timeout_secs: None,
			pty_hooks: BashPtyHooks::default(),
			internal_urls: None,
		}
	}

	#[must_use]
	pub fn with_processes(processes: Arc<dyn ProcessBackend>, owner: Option<String>) -> Self {
		Self {
			processes: Some(processes),
			owner,
			acp: None,
			engine: BashEngine::Persistent,
			artifact_sink: None,
			max_timeout_secs: None,
			pty_hooks: BashPtyHooks::default(),
			internal_urls: None,
		}
	}

	/// Persist full bash transcripts when the inline tail window truncates.
	#[must_use]
	pub fn with_artifact_sink(mut self, sink: Option<Arc<dyn BashArtifactSink>>) -> Self {
		self.artifact_sink = sink;
		self
	}

	/// Cap per-call timeouts with `tools.maxTimeout` (seconds).
	#[must_use]
	pub fn with_max_timeout(mut self, max_timeout_secs: Option<f64>) -> Self {
		self.max_timeout_secs = max_timeout_secs;
		self
	}

	/// Wave2 interactive PTY resize hooks.
	#[must_use]
	pub fn with_pty_hooks(mut self, hooks: BashPtyHooks) -> Self {
		self.pty_hooks = hooks;
		self
	}

	/// Expand supported internal URLs in `command`/`cwd`/`env` when mounted.
	#[must_use]
	pub fn with_internal_urls(
		mut self,
		router: Option<(Arc<InternalUrlRouter>, UrlScope)>,
	) -> Self {
		self.internal_urls = router;
		self
	}

	/// Mount an ACP client bridge. Only the explicit `legacy_one_shot` engine
	/// delegates foreground commands to `terminal/*`; the persistent engine
	/// stays local and reports that the remote terminal was not used.
	/// Asynchronous jobs keep the native process supervisor because ACP has no
	/// job handle.
	#[must_use]
	pub fn with_acp_bridge(mut self, bridge: Option<Arc<dyn AcpClientBridge>>) -> Self {
		self.acp = bridge;
		self
	}

	/// Background path: `$SHELL -c <command>` under the shared manager.
	async fn execute_background(
		&self,
		command: &str,
		args: &Value,
		ctx: &AgentContext,
	) -> Result<ToolResult, ToolError> {
		let Some(processes) = self.processes.as_ref() else {
			return Err(ToolError::InvalidArguments(
				"Background bash ('async') requires the session process supervisor; use hub start for a supervised process".to_string(),
			));
		};
		if !processes.async_enabled() {
			return Err(ToolError::InvalidArguments(
				"Background bash ('async') is disabled by config async.enabled".to_string(),
			));
		}
		let timeout_ms = bash_timeout_ms(args.get("timeout"), self.max_timeout_secs)?;
		let cwd_arg = match args.get("cwd") {
			None | Some(Value::Null) => None,
			Some(Value::String(cwd)) => Some(cwd.as_str()),
			Some(_) => return Err(ToolError::InvalidArguments("'cwd' must be a string".to_string())),
		};
		// A background job is a new process, not a command in the persistent
		// shell, so it must inherit the session's effective cwd and exported
		// environment rather than the host process environment.
		let snapshot = match &ctx.shell {
			Some(shell) => shell.snapshot_state().await,
			None => None,
		};
		let cwd = match cwd_arg {
			Some(raw) => match resolve_bash_cwd(Some(raw), ctx) {
				Ok(cwd) => cwd,
				Err(message) => return Ok(tool_result(message, true)),
			},
			None => snapshot
				.as_ref()
				.map_or_else(|| ctx.cwd.clone(), |state| PathBuf::from(&state.cwd)),
		};
		if let Some(error) = invalid_bash_cwd(&cwd).await {
			return Ok(error);
		}
		let base_env = snapshot.map_or_else(|| ctx.env.clone(), |state| state.env);
		let env = bash_env(args.get("env"), &base_env)?;
		let pty = match args.get("pty") {
			None | Some(Value::Null) => false,
			Some(value) => value
				.as_bool()
				.ok_or_else(|| ToolError::InvalidArguments("'pty' must be a boolean".to_string()))?,
		};
		let shell = env
			.get("SHELL")
			.map(String::as_str)
			.filter(|shell| !shell.trim().is_empty())
			.unwrap_or("sh")
			.to_string();
		let path_owned = env
			.get("PATH")
			.cloned()
			.or_else(|| std::env::var("PATH").ok());
		if !crate::program_available(
			&shell,
			Some(&cwd),
			path_owned.as_deref().map(std::ffi::OsStr::new),
		) {
			return Err(ToolError::Unavailable(format!(
				"background bash unavailable: shell `{shell}` was not found or is not executable in \
				 the session PATH; install a POSIX shell or set SHELL to its absolute path"
			)));
		}
		let name = processes.next_background_name();
		let spec = ProcessSpec {
			name: name.clone(),
			application: shell,
			args: vec!["-c".to_string(), command.to_string()],
			env,
			cwd: cwd.to_string_lossy().into_owned(),
			pty,
			ready: None,
			restart: RestartPolicy::No,
			persist: false,
			detached: false,
		};
		let outcome = processes
			.clone()
			.start(spec, self.owner.clone())
			.await
			.map_err(process_tool_error)?;
		if let Some(timeout_ms) = timeout_ms {
			processes
				.clone()
				.arm_timeout(name.clone(), self.owner.clone(), u64::from(timeout_ms));
		}
		let content = format!(
			"Backgrounded as job {name}.\nFollow with hub logs name=\"{name}\" (follow:true), stop with hub stop name=\"{name}\", or wait for exit with hub wait name=\"{name}\"."
		);
		let details = serde_json::json!({
			"async": {
				"state": outcome.snapshot.state.as_str(),
				"jobId": name,
				"type": "bash",
			},
			"daemon": outcome.snapshot,
		});
		Ok(ToolResult {
			tool_call_id: String::new(),
			content,
			is_error: false,
			terminate: false,
			details: Some(details),
		})
	}

	/// Foreground path through ACP `terminal/*`. `Ok(None)` means the client
	/// did not advertise the capability and the caller may run natively.
	///
	/// Once `terminal/create` returns an id the command may be running on the
	/// client: every later failure (including cancellation) kills and releases
	/// the terminal and is reported. It is never retried locally, because a
	/// native rerun could execute the command twice.
	async fn execute_terminal(
		&self,
		bridge: &Arc<dyn AcpClientBridge>,
		command: &str,
		args: &Value,
		ctx: &AgentContext,
	) -> Result<Option<ToolResult>, ToolError> {
		let env = bash_env(args.get("env"), &ctx.env)?;
		let cwd_arg = match args.get("cwd") {
			None | Some(Value::Null) => None,
			Some(Value::String(cwd)) => Some(cwd.as_str()),
			Some(_) => return Err(ToolError::InvalidArguments("'cwd' must be a string".to_string())),
		};
		let cwd = match resolve_bash_cwd(cwd_arg, ctx) {
			Ok(cwd) => cwd,
			Err(message) => return Ok(Some(tool_result(message, true))),
		};
		if let Some(error) = invalid_bash_cwd(&cwd).await {
			return Ok(Some(error));
		}
		let shell = env
			.get("SHELL")
			.map(String::as_str)
			.filter(|shell| !shell.trim().is_empty())
			.unwrap_or("sh")
			.to_string();
		let env_pairs: Vec<(String, String)> = env.into_iter().collect();
		let cwd_text = cwd.to_string_lossy().to_string();
		let terminal = match bridge
			.terminal_create(
				&shell,
				vec!["-c".to_string(), command.to_string()],
				env_pairs,
				Some(&cwd_text),
				Some(MAX_BASH_OUTPUT_BYTES as u64),
				&ctx.cancellation_token,
			)
			.await
		{
			Ok(id) => id,
			Err(AcpClientError::Unsupported) => return Ok(None),
			Err(AcpClientError::Cancelled) => {
				return Ok(Some(tool_result("bash cancelled", true)));
			},
			Err(error) => {
				return Ok(Some(tool_result(format!("Error running bash command: {error}"), true)));
			},
		};
		let wait = bridge
			.terminal_wait_for_exit(&terminal, &ctx.cancellation_token)
			.await;
		if wait.is_err() || ctx.cancellation_token.is_cancelled() {
			// Cleanup must reach the wire even when the turn token is already
			// cancelled: a cancelled reverse call never writes its frame.
			let cleanup = CancellationToken::new();
			let _ = bridge.terminal_kill(&terminal, &cleanup).await;
			let _ = bridge.terminal_release(&terminal, &cleanup).await;
			return match wait {
				Ok(_) => Ok(Some(tool_result("bash cancelled", true))),
				Err(AcpClientError::Unsupported) => Ok(Some(tool_result(
					"ACP client did not advertise terminal/wait_for_exit",
					true,
				))),
				Err(AcpClientError::Cancelled) => Ok(Some(tool_result("bash cancelled", true))),
				Err(error) => {
					Ok(Some(tool_result(format!("Error running bash command: {error}"), true)))
				},
			};
		}
		let output = bridge.terminal_output(&terminal, &ctx.cancellation_token).await;
		let cleanup = CancellationToken::new();
		let _ = bridge.terminal_release(&terminal, &cleanup).await;
		let captured = match output {
			Ok(value) => value.get("output").and_then(Value::as_str).unwrap_or("").to_string(),
			Err(AcpClientError::Unsupported) => String::new(),
			Err(AcpClientError::Cancelled) => return Ok(Some(tool_result("bash cancelled", true))),
			Err(error) => {
				return Ok(Some(tool_result(format!("Error reading bash output: {error}"), true)));
			},
		};
		let exit = wait.unwrap_or(Value::Null);
		let exit_code = exit.get("exitCode").and_then(Value::as_i64);
		let signal = exit.get("signal").and_then(Value::as_str);
		let status = format!(
			"exit code: {} | cancelled: false | timed out: false",
			exit_code.map_or_else(|| signal.unwrap_or("unknown").to_string(), |code| code.to_string())
		);
		let content = if captured.is_empty() { status } else { format!("{captured}\n[{status}]") };
		// A missing exit code with no signal means the client reported no
		// status; treat that as failure rather than success.
		let is_error = exit_code != Some(0) || (exit_code.is_none() && signal.is_none());
		Ok(Some(tool_result(content, is_error)))
	}
}

impl Default for BashTool {
	fn default() -> Self {
		Self::new()
	}
}

fn process_tool_error(error: ProcessError) -> ToolError {
	match error {
		ProcessError::Invalid(message) => ToolError::InvalidArguments(message),
		ProcessError::Failed(message) if exec_unavailable_message(&message) => {
			ToolError::Unavailable(message)
		},
		ProcessError::Failed(message) => ToolError::ExecutionFailed(message),
		error @ ProcessError::UnknownOutcome(_) => ToolError::ExecutionFailed(error.to_string()),
	}
}

/// Spawn failures that mean the host cannot execute the program (missing,
/// non-executable under Android W^X, or a bad interpreter) rather than the
/// program running and failing.
fn exec_unavailable_message(message: &str) -> bool {
	message.contains("Permission denied")
		|| message.contains("Exec format error")
		|| message.contains("os error 13")
		|| message.contains("os error 8")
}

#[async_trait]
impl Tool for BashTool {
	fn name(&self) -> &str {
		"bash"
	}

	fn description(&self) -> &str {
		"Execute a shell command within the working directory"
	}

	fn schema(&self) -> Value {
		serde_json::json!({
			"type": "object",
			"properties": {
				"command": {
					"type": "string",
					"description": "Shell command to run"
				},
				"env": {
					"type": "object",
					"additionalProperties": { "type": "string" },
					"description": "Extra environment variables for this call"
				},
				"cwd": {
					"type": "string",
					"description": "Working directory: absolute, ~, or relative to the agent cwd"
				},
				"timeout": {
					"type": "number",
					"description": "Timeout in seconds; 0 disables the command deadline; nonzero values are clamped to 1-3600"
				},
				"async": {
					"type": "boolean",
					"description": "Run in the background under the session process supervisor; returns a job name for hub ps/logs/wait/stop"
				},
				"pty": {
					"type": "boolean",
					"description": "Allocate a PTY; foreground soft-falls back without PTY when no interactive UI is wired"
				}
			},
			"required": ["command"]
		})
	}

	fn is_exclusive(&self) -> bool {
		true
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		let command = args
			.get("command")
			.and_then(Value::as_str)
			.ok_or_else(|| ToolError::InvalidArguments("missing 'command' parameter".to_string()))?;

		let run_async = match args.get("async") {
			None | Some(Value::Null) => false,
			Some(value) => value
				.as_bool()
				.ok_or_else(|| ToolError::InvalidArguments("'async' must be a boolean".to_string()))?,
		};
		reject_unsupported_bash_args(args, run_async)?;
		let want_pty = foreground_pty_requested(args)?;
		let mut pty_soft_notice = None;
		if !run_async && want_pty {
			let _ = &self.pty_hooks;
			pty_soft_notice = Some(
				"Foreground pty:true requested without an interactive terminal UI; running without a PTY.",
			);
		}
		if run_async {
			return self.execute_background(command, args, ctx).await;
		}

		// An ACP terminal is an optional UI surface, not authority over local
		// execution state. Persistent foreground commands stay local so `cd`,
		// exports, functions, and jobs remain available; only the explicit
		// stateless engine delegates to the client's terminal.
		let mut acp_terminal_bypassed = false;
		if let Some(bridge) = &self.acp
			&& bridge.supports_terminal()
		{
			if self.engine == BashEngine::LegacyOneShot {
				if let Some(result) = self.execute_terminal(bridge, command, args, ctx).await? {
					return Ok(result);
				}
			} else {
				acp_terminal_bypassed = true;
			}
		}

		let timeout_ms = bash_timeout_ms(args.get("timeout"), self.max_timeout_secs)?;
		let cwd_arg = match args.get("cwd") {
			None | Some(Value::Null) => None,
			Some(Value::String(cwd)) => Some(cwd.as_str()),
			Some(_) => return Err(ToolError::InvalidArguments("'cwd' must be a string".to_string())),
		};
		let mut command = command.to_string();
		if let Some((router, scope)) = &self.internal_urls {
			command = expand_bash_internal_urls(&command, router, scope, ctx).await?;
		}
		let mut explicit_cwd = match cwd_arg {
			Some(raw) => {
				let raw = if let Some((router, scope)) = &self.internal_urls {
					expand_bash_path_url(raw, router, scope, ctx)
						.await
						.unwrap_or_else(|_| raw.to_string())
				} else {
					raw.to_string()
				};
				match resolve_bash_cwd(Some(&raw), ctx) {
					Ok(cwd) => Some(cwd),
					Err(message) => return Ok(tool_result(message, true)),
				}
			},
			None => None,
		};
		if explicit_cwd.is_none()
			&& let Some((cd_target, rest)) = extract_leading_cd_target(&command)
		{
			// `<target>` is relative to the shell the command lands in, not the
			// agent's project root: the persistent session may have `cd`-ed.
			let base = match self.engine {
				BashEngine::Persistent => match ctx.shell.as_ref() {
					Some(shell) => match shell.snapshot_state().await {
						Some(state) if !state.cwd.is_empty() => PathBuf::from(state.cwd),
						_ => ctx.cwd.clone(),
					},
					None => ctx.cwd.clone(),
				},
				BashEngine::LegacyOneShot => ctx.cwd.clone(),
			};
			match resolve_bash_cwd_from(Some(&cd_target), &base, ctx) {
				Ok(cwd) => {
					explicit_cwd = Some(cwd);
					command = rest;
				},
				Err(message) => return Ok(tool_result(message, true)),
			}
		}

		// Persistent mode: the session already owns the initial environment, so
		// never re-apply `ctx.env` here (that would undo exports). Its cwd is set
		// once to the project on the first run; later calls only reset it when
		// the caller supplies an explicit `cwd`.
		let (cwd, env, shell) = match self.engine {
			BashEngine::Persistent => {
				let Some(shell) = ctx.shell.as_ref() else {
					return Ok(tool_result(
						"Foreground bash requires a persistent shell on the agent context. Use AgentLoop (which mounts one) or BashTool::legacy_one_shot for an explicitly stateless command.",
						true,
					));
				};
				let materialized = shell.snapshot_state().await.is_some();
				let cwd = explicit_cwd.or_else(|| (!materialized).then(|| ctx.cwd.clone()));
				let overlay = bash_env(args.get("env"), &HashMap::new())?;
				(cwd, (!overlay.is_empty()).then_some(overlay), Some(shell))
			},
			BashEngine::LegacyOneShot => (
				Some(explicit_cwd.unwrap_or_else(|| ctx.cwd.clone())),
				Some(bash_env(args.get("env"), &ctx.env)?),
				None,
			),
		};
		if let Some(cwd) = &cwd
			&& let Some(error) = invalid_bash_cwd(cwd).await
		{
			return Ok(error);
		}

		// Bridge the run's cancellation into the shell's own abort flag. A
		// `None` deadline (timeout 0) still honours that cancellation.
		let mut cancel_token = pi_shell::cancel::CancelToken::new(timeout_ms);
		let abort_token = cancel_token.emplace_abort_token();
		let hub_cancel = ctx.cancellation_token.clone();
		let watcher = tokio::spawn(async move {
			hub_cancel.cancelled().await;
			abort_token.abort(pi_shell::cancel::AbortReason::Signal);
		});

		// Bounded sink: the drain task consumes every chunk (the bounded channel
		// backpressures the child instead of buffering unboundedly) and keeps
		// only `MAX_BASH_OUTPUT_BYTES` in memory. The full transcript is retained
		// solely for an artifact sink and only up to `MAX_BASH_ARTIFACT_BYTES`.
		let wants_artifact = self.artifact_sink.is_some();
		let (tx, rx) = flume::bounded::<String>(64);
		let drain = tokio::spawn(async move {
			let mut sink = BoundedText::new(MAX_BASH_OUTPUT_BYTES);
			let mut full = String::new();
			let mut full_complete = true;
			while let Ok(chunk) = rx.recv_async().await {
				if wants_artifact {
					if full.len() >= MAX_BASH_ARTIFACT_BYTES {
						full_complete = false;
					} else {
						let remaining = MAX_BASH_ARTIFACT_BYTES - full.len();
						if chunk.len() <= remaining {
							full.push_str(&chunk);
						} else {
							full.push_str(&chunk[..floor_char_boundary(&chunk, remaining)]);
							full_complete = false;
						}
					}
				}
				sink.push(&chunk);
			}
			(full, full_complete, sink)
		});

		let outcome = match shell {
			Some(shell) => {
				let options = pi_shell::ShellRunOptions {
					command: command.clone(),
					cwd: cwd.as_ref().map(|cwd| cwd.to_string_lossy().into_owned()),
					env,
					timeout_ms,
				};
				shell.try_run(options, Some(tx), cancel_token).await
			},
			None => {
				let options = pi_shell::ShellExecuteOptions {
					command: command.clone(),
					cwd: cwd.map(|cwd| cwd.to_string_lossy().into_owned()),
					env,
					session_env: None,
					timeout_ms,
					snapshot_path: None,
					minimizer: None,
				};
				pi_shell::execute_shell(options, Some(tx), cancel_token).await
			},
		};
		watcher.abort();
		let (full_output, full_complete, bounded) = match drain.await {
			Ok(pair) => pair,
			Err(err) => {
				return Ok(tool_result(format!("bash output collector failed: {err}"), true));
			},
		};
		// A transcript over the in-memory cap is deliberately not persisted:
		// a truncated artifact would silently lie about the full output.
		let artifact_id = if bounded.dropped > 0 && full_complete {
			if let Some(sink) = &self.artifact_sink {
				sink.save_bash_output(&full_output).await
			} else {
				None
			}
		} else {
			None
		};
		let mut captured = bounded.finish_with_artifact(artifact_id.as_deref());
		if let Some(notice) = pty_soft_notice {
			captured = if captured.is_empty() {
				notice.to_string()
			} else {
				format!("{notice}\n{captured}")
			};
		}

		let result = match outcome {
			Ok(result) => result,
			Err(err) => {
				return Ok(tool_result(format!("Error running bash command: {err}\n{captured}"), true));
			},
		};

		let status = format!(
			"exit code: {} | cancelled: {} | timed out: {} | session reset: {}",
			result.exit_code.unwrap_or(-1),
			result.cancelled,
			result.timed_out,
			result.session_reset
		);
		let mut content = if captured.is_empty() {
			status
		} else {
			format!("{captured}\n[{status}]")
		};
		if result.session_reset {
			content.push_str(
				"\n[persistent shell session was reset; cwd, exported variables, functions, and job tracking were discarded. Already-running background processes are not killed.]",
			);
		}
		if acp_terminal_bypassed {
			content.push_str(
				"\n[ACP terminal capability advertised; foreground command ran in the local persistent shell and the remote terminal was not used]",
			);
		}
		// A missing exit code means the child was killed, never success.
		let is_error = result.exit_code != Some(0) || result.cancelled || result.timed_out;
		Ok(tool_result(content, is_error))
	}
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Guard that removes a temporary file on drop unless disarmed.
pub(crate) struct TempFileGuard {
	path: Option<PathBuf>,
}

impl TempFileGuard {
	pub(crate) fn new(path: PathBuf) -> Self {
		Self { path: Some(path) }
	}

	pub(crate) fn disarm(&mut self) {
		self.path = None;
	}
}

impl Drop for TempFileGuard {
	fn drop(&mut self) {
		if let Some(path) = self.path.take() {
			let _ = std::fs::remove_file(path);
		}
	}
}

#[derive(Default)]
pub(crate) struct CommitState {
	pub(crate) cancelled: bool,
	pub(crate) committed: bool,
}

/// Drops the write token on future cancellation/drop so detached workers cannot rename.
struct AbortGuard {
	token: Option<CancellationToken>,
	state: Option<Arc<Mutex<CommitState>>>,
}

impl AbortGuard {
	fn new(token: CancellationToken, state: Arc<Mutex<CommitState>>) -> Self {
		Self {
			token: Some(token),
			state: Some(state),
		}
	}

	fn disarm(&mut self) {
		self.token = None;
		self.state = None;
	}
}

impl Drop for AbortGuard {
	fn drop(&mut self) {
		if let Some(token) = self.token.take() {
			token.cancel();
		}
		if let Some(state) = self.state.take() {
			let mut lock = state.lock().unwrap_or_else(|p| p.into_inner());
			if lock.committed {
				return;
			}
			lock.cancelled = true;
		}
	}
}
#[cfg(test)]
static WRITE_COMMIT_GATE: Mutex<
	BTreeMap<PathBuf, (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
> = Mutex::new(BTreeMap::new());

#[cfg(test)]
pub(crate) fn arm_write_commit_gate(
	path: &Path,
) -> (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>) {
	let entered = Arc::new(tokio::sync::Notify::new());
	let release = Arc::new(tokio::sync::Notify::new());
	let canonical = crate::workspace_writer::canonical_identity(path);
	let mut gate = WRITE_COMMIT_GATE
		.lock()
		.unwrap_or_else(|poison| poison.into_inner());
	gate.insert(canonical, (Arc::clone(&entered), Arc::clone(&release)));
	(entered, release)
}

#[cfg(test)]
pub(crate) async fn run_write_commit_gate(path: &Path) {
	let canonical = crate::workspace_writer::canonical_identity(path);
	let gate = WRITE_COMMIT_GATE
		.lock()
		.unwrap_or_else(|poison| poison.into_inner())
		.remove(&canonical);
	if let Some((entered, release)) = gate {
		entered.notify_one();
		release.notified().await;
	}
}

/// True when the session approver marks `path` as protected host state.
/// Walkers use this to prune, and file tools use it after path resolution so
/// symlinks/tilde/selectors cannot reach protected state.
pub(crate) fn approver_protects_path(ctx: &AgentContext, path: &Path) -> bool {
	ctx.approver
		.as_ref()
		.is_some_and(|approver| approver.is_path_protected(path))
}

pub(crate) fn protected_path_error(path: &Path) -> ToolError {
	ToolError::Rejected(format!(
		"path `{}` is protected agent/router state (D27 denylist)",
		path.display()
	))
}

pub(crate) async fn resolve_symlink_target(mut path: PathBuf) -> std::io::Result<PathBuf> {
	for _ in 0..32 {
		match tokio::fs::symlink_metadata(&path).await {
			Ok(meta) if meta.file_type().is_symlink() => {
				let link = tokio::fs::read_link(&path).await?;
				path = if link.is_relative() {
					match path.parent() {
						Some(p) => p.join(link),
						None => link,
					}
				} else {
					link
				};
			},
			_ => return Ok(path),
		}
	}
	Err(std::io::Error::new(
		std::io::ErrorKind::Other,
		"too many levels of symbolic links",
	))
}

pub(crate) fn create_exclusive_temp(
	target: &Path,
	existing_permissions: &Option<std::fs::Permissions>,
) -> std::io::Result<(PathBuf, std::fs::File)> {
	let dir = target
		.parent()
		.filter(|p| !p.as_os_str().is_empty())
		.unwrap_or_else(|| Path::new("."));
	let base = target
		.file_name()
		.and_then(|n| n.to_str())
		.unwrap_or("file");

	#[cfg(unix)]
	let mode = match existing_permissions {
		Some(perms) => {
			use std::os::unix::fs::PermissionsExt;
			perms.mode() & 0o777
		},
		None => 0o600,
	};

	for _ in 0..64 {
		let nanos = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.map_or(0, |d| d.as_nanos() as u64);
		let tag = nanos
			.wrapping_mul(0x517c_c1b7_2722_0a95)
			.wrapping_add(TEMP_COUNTER.fetch_add(1, Ordering::Relaxed))
			.wrapping_add((std::process::id() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
		let path = dir.join(format!(".{base}.tmp-{tag:016x}"));

		let mut options = std::fs::OpenOptions::new();
		options.write(true).create_new(true);

		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(mode);
		}

		match options.open(&path) {
			Ok(file) => return Ok((path, file)),
			Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
			Err(err) => return Err(err),
		}
	}

	Err(std::io::Error::new(
		std::io::ErrorKind::AlreadyExists,
		"could not create temporary file after retries",
	))
}

fn mode_permissions(mode: Option<u32>) -> Option<std::fs::Permissions> {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		mode.map(std::fs::Permissions::from_mode)
	}
	#[cfg(not(unix))]
	{
		let _ = mode;
		None
	}
}

fn write_atomic_sync(
	real_target: &Path,
	bytes: &[u8],
	token: &CancellationToken,
	commit_state: &Arc<Mutex<CommitState>>,
	permissions: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
	if token.is_cancelled() {
		return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
	}

	let (temp_path, mut temp_file) = create_exclusive_temp(real_target, &permissions)?;
	let mut guard = TempFileGuard::new(temp_path.clone());

	for chunk in bytes.chunks(64 * 1024) {
		if token.is_cancelled() {
			return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
		}
		temp_file.write_all(chunk)?;
	}
	temp_file.flush()?;

	if token.is_cancelled() {
		return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
	}

	if let Some(perms) = permissions {
		std::fs::set_permissions(&temp_path, perms)?;
	}

	{
		let mut lock = commit_state.lock().unwrap_or_else(|p| p.into_inner());
		if lock.cancelled || token.is_cancelled() {
			return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
		}

		std::fs::rename(&temp_path, real_target)?;
		guard.disarm();
		lock.committed = true;
	}
	Ok(())
}

pub(crate) async fn write_atomic(
	target: &Path,
	bytes: &[u8],
	token: &CancellationToken,
) -> std::io::Result<()> {
	write_atomic_with_mode(target, bytes, token, None).await
}

/// Atomic write with an explicit file mode applied to the unpublished temp file
/// before rename, so a mode-restricted result is never briefly world-readable.
/// `None` keeps the destination's existing mode, or the platform default.
pub(crate) async fn write_atomic_with_mode(
	target: &Path,
	bytes: &[u8],
	token: &CancellationToken,
	mode: Option<u32>,
) -> std::io::Result<()> {
	if token.is_cancelled() {
		return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
	}

	let real_target = resolve_symlink_target(target.to_path_buf()).await?;

	if let Ok(meta) = tokio::fs::metadata(&real_target).await {
		if meta.is_dir() {
			return Err(std::io::Error::new(
				std::io::ErrorKind::IsADirectory,
				format!("{} is a directory", real_target.display()),
			));
		}
	}

	if let Some(parent) = real_target.parent() {
		tokio::fs::create_dir_all(parent).await?;
	}

	let effective_permissions = match mode_permissions(mode) {
		Some(permissions) => Some(permissions),
		None => tokio::fs::metadata(&real_target).await.ok().map(|m| m.permissions()),
	};

	let write_token = token.child_token();
	let commit_state = Arc::new(Mutex::new(CommitState::default()));
	let mut abort_guard = AbortGuard::new(write_token.clone(), commit_state.clone());
	let bytes_vec = bytes.to_vec();
	let target_clone = real_target.clone();

	tokio::task::spawn_blocking(move || {
		write_atomic_sync(
			&target_clone,
			&bytes_vec,
			&write_token,
			&commit_state,
			effective_permissions,
		)
	})
	.await
	.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))??;

	abort_guard.disarm();
	Ok(())
}

/// If `content` starts with `#!`, add execute bits (`mode | 0o111`).
/// Errors are ignored — chmod failure must not fail a successful write.
#[cfg(unix)]
async fn maybe_mark_executable_for_shebang(path: &Path, content: &str) -> bool {
	if !content.starts_with("#!") {
		return false;
	}
	use std::os::unix::fs::{MetadataExt, PermissionsExt};
	let meta = match tokio::fs::metadata(path).await {
		Ok(meta) => meta,
		Err(_) => return false,
	};
	let current = meta.mode() & 0o7777;
	let new_mode = current | 0o111;
	if new_mode == current {
		return false;
	}
	let perms = std::fs::Permissions::from_mode(new_mode);
	tokio::fs::set_permissions(path, perms).await.is_ok()
}

#[cfg(not(unix))]
async fn maybe_mark_executable_for_shebang(_path: &Path, _content: &str) -> bool {
	false
}


/// Failure from [`write_conflict_atomic`].
#[derive(Debug)]
pub(crate) enum ConflictWriteError {
	/// The splice closure rejected the current bytes (stale/changed block).
	Splice(String),
	/// The destination identity or bytes changed after validation.
	Rejected(String),
	Io(std::io::Error),
	Cancelled,
}

impl From<std::io::Error> for ConflictWriteError {
	fn from(error: std::io::Error) -> Self {
		Self::Io(error)
	}
}

/// Serializes in-process conflict commits. Ordinary `write`/`edit` do not take
/// this lock; it coordinates the conflict writers that share this helper.
static CONFLICT_WRITE_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
type ConflictWriteHook = Box<dyn FnOnce() + Send>;

#[cfg(test)]
static CONFLICT_WRITE_HOOK: Mutex<BTreeMap<PathBuf, ConflictWriteHook>> =
	Mutex::new(BTreeMap::new());

/// Run a filesystem mutation after the splice has been computed but before the
/// final identity/content revalidation. Tests use this to deterministically
/// simulate a pathname swap or concurrent in-place edit.
#[cfg(test)]
fn arm_conflict_write_hook(path: &Path, hook: impl FnOnce() + Send + 'static) {
	let _ = CONFLICT_WRITE_HOOK
		.lock()
		.unwrap_or_else(|poison| poison.into_inner())
		.insert(path.to_path_buf(), Box::new(hook));
}

#[cfg(test)]
fn run_conflict_write_hook(path: &Path) {
	let hook = CONFLICT_WRITE_HOOK
		.lock()
		.unwrap_or_else(|poison| poison.into_inner())
		.remove(path);
	if let Some(hook) = hook {
		hook();
	}
}

/// Read, splice, and commit one conflict target without re-resolving the
/// authored pathname at commit time. The caller performs path-based Plan and
/// capability checks before entering; this helper binds those validated bytes to
/// the physical file it commits.
///
/// The parent directory is pinned by descriptor, the leaf is opened
/// `O_NOFOLLOW`, and its `(st_dev, st_ino)` identity is captured before the
/// splice runs. Immediately before `renameat`, the helper re-reads through the
/// same descriptor and compares the bytes it validated, then re-stats the leaf
/// with `AT_SYMLINK_NOFOLLOW` and rejects an identity change. A pathname swapped
/// to a symlink or another inode therefore cannot redirect committed bytes.
///
/// Limit: POSIX `renameat` has no compare-and-swap on the destination inode. A
/// same-UID process that replaces the leaf between the final `fstatat`/read and
/// the `renameat` can still be overwritten. Conflict writers sharing this
/// process are serialized, but this is not an isolation boundary against
/// arbitrary external processes.
pub(crate) async fn write_conflict_atomic<T, F>(
	target: &Path,
	token: &CancellationToken,
	splice: F,
) -> Result<T, ConflictWriteError>
where
	T: Send + 'static,
	F: FnOnce(&[u8]) -> Result<(Vec<u8>, T), String> + Send + 'static,
{
	if token.is_cancelled() {
		return Err(ConflictWriteError::Cancelled);
	}
	// Resolve an authored leaf symlink once, before any bytes are validated.
	// The commit below is bound to this resolved path; re-resolving after the
	// splice is what allowed a swapped link to redirect committed bytes.
	let target = resolve_symlink_target(target.to_path_buf())
		.await
		.map_err(ConflictWriteError::Io)?;
	let token = token.clone();
	tokio::task::spawn_blocking(move || write_conflict_sync(&target, &token, splice))
		.await
		.map_err(|error| {
			ConflictWriteError::Io(std::io::Error::new(std::io::ErrorKind::Other, error))
		})?
}

#[cfg(unix)]
fn write_conflict_sync<T, F>(
	target: &Path,
	token: &CancellationToken,
	splice: F,
) -> Result<T, ConflictWriteError>
where
	F: FnOnce(&[u8]) -> Result<(Vec<u8>, T), String>,
{
	use std::{
		ffi::CString,
		fs::File,
		io::{Read, Seek, SeekFrom, Write},
		os::{
			fd::{AsRawFd, FromRawFd, OwnedFd},
			unix::ffi::OsStrExt,
		},
	};

	fn interrupted() -> ConflictWriteError {
		ConflictWriteError::Cancelled
	}
	fn cstring(part: &[u8], what: &str) -> Result<CString, ConflictWriteError> {
		CString::new(part).map_err(|_| {
			ConflictWriteError::Rejected(format!("{what} contains a NUL byte"))
		})
	}
	fn last_error(context: &str) -> ConflictWriteError {
		let raw = std::io::Error::last_os_error();
		ConflictWriteError::Io(std::io::Error::new(
			raw.kind(),
			format!("{context}: {raw}"),
		))
	}

	let _serial = CONFLICT_WRITE_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
	if token.is_cancelled() {
		return Err(interrupted());
	}

	let parent = target
		.parent()
		.filter(|path| !path.as_os_str().is_empty())
		.unwrap_or_else(|| Path::new("."));
	let Some(name) = target.file_name() else {
		return Err(ConflictWriteError::Rejected(format!(
			"{} has no file name to commit",
			target.display()
		)));
	};
	let parent_c = cstring(parent.as_os_str().as_bytes(), "conflict target parent")?;
	let name_c = cstring(name.as_bytes(), "conflict target name")?;

	// Pin the directory: later pathname changes cannot redirect the commit.
	// SAFETY: `parent_c` is NUL-terminated and the descriptor is owned here.
	let parent_fd = unsafe {
		libc::open(
			parent_c.as_ptr(),
			libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
		)
	};
	if parent_fd < 0 {
		return Err(last_error(&format!("opening {}", parent.display())));
	}
	// SAFETY: fresh descriptor, ownership moves into the guard.
	let parent_fd = unsafe { OwnedFd::from_raw_fd(parent_fd) };

	let mut before: libc::stat = unsafe { std::mem::zeroed() };
	// SAFETY: `parent_fd` and `name_c` are valid; `AT_SYMLINK_NOFOLLOW` keeps
	// the leaf check on the directory entry itself.
	if unsafe {
		libc::fstatat(
			parent_fd.as_raw_fd(),
			name_c.as_ptr(),
			&mut before,
			libc::AT_SYMLINK_NOFOLLOW,
		)
	} != 0
	{
		return Err(last_error(&format!("stat {}", target.display())));
	}
	match before.st_mode & libc::S_IFMT {
		libc::S_IFLNK => {
			return Err(ConflictWriteError::Rejected(format!(
				"{} is a symlink; conflict writes never follow a replaced leaf",
				target.display()
			)));
		},
		libc::S_IFDIR => {
			return Err(ConflictWriteError::Rejected(format!(
				"{} is a directory",
				target.display()
			)));
		},
		libc::S_IFREG => {},
		_ => {
			return Err(ConflictWriteError::Rejected(format!(
				"{} is not a regular file",
				target.display()
			)));
		},
	}
	let original_id = (before.st_dev, before.st_ino);
	let mode = before.st_mode & 0o777;

	// SAFETY: `parent_fd` is open and `name_c` is NUL-terminated. `O_NOFOLLOW`
	// rejects a leaf swapped for a symlink between the stat above and this open.
	let leaf_fd = unsafe {
		libc::openat(
			parent_fd.as_raw_fd(),
			name_c.as_ptr(),
			libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
		)
	};
	if leaf_fd < 0 {
		return Err(last_error(&format!("opening {}", target.display())));
	}
	// SAFETY: fresh descriptor, ownership moves into the `File`.
	let mut leaf = File::from(unsafe { OwnedFd::from_raw_fd(leaf_fd) });

	let mut opened: libc::stat = unsafe { std::mem::zeroed() };
	// SAFETY: `leaf` owns a live descriptor.
	if unsafe { libc::fstat(leaf.as_raw_fd(), &mut opened) } != 0 {
		return Err(last_error(&format!("stat {}", target.display())));
	}
	if (opened.st_dev, opened.st_ino) != original_id {
		return Err(ConflictWriteError::Rejected(format!(
			"{} changed identity while it was being opened; refusing to write",
			target.display()
		)));
	}

	let mut original = Vec::new();
	leaf.seek(SeekFrom::Start(0))?;
	leaf.read_to_end(&mut original)?;

	let (bytes, value) = splice(&original).map_err(ConflictWriteError::Splice)?;
	if token.is_cancelled() {
		return Err(interrupted());
	}

	let temp = format!(
		".omp-conflict-{}-{}",
		std::process::id(),
		TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
	);
	let temp_c = cstring(temp.as_bytes(), "conflict temp name")?;
	// SAFETY: `parent_fd` and `temp_c` are valid; the descriptor is owned below.
	let temp_fd = unsafe {
		libc::openat(
			parent_fd.as_raw_fd(),
			temp_c.as_ptr(),
			libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW,
			0o600,
		)
	};
	if temp_fd < 0 {
		return Err(last_error(&format!("creating a temporary file next to {}", target.display())));
	}
	// SAFETY: fresh descriptor, ownership moves into the `File`.
	let mut temp_file = File::from(unsafe { OwnedFd::from_raw_fd(temp_fd) });
	let cleanup = || {
		// SAFETY: `parent_fd` stays open for the rest of this call.
		unsafe {
			libc::unlinkat(parent_fd.as_raw_fd(), temp_c.as_ptr(), 0);
		}
	};

	let committed = (|| -> Result<(), ConflictWriteError> {
		for chunk in bytes.chunks(64 * 1024) {
			if token.is_cancelled() {
				return Err(interrupted());
			}
			temp_file.write_all(chunk)?;
		}
		temp_file.flush()?;
		// SAFETY: `temp_file` owns a live descriptor and `mode` came from the
		// file this commit is bound to.
		if unsafe { libc::fchmod(temp_file.as_raw_fd(), mode) } != 0 {
			return Err(last_error("setting the conflict write mode"));
		}

		#[cfg(test)]
		run_conflict_write_hook(target);

		if token.is_cancelled() {
			return Err(interrupted());
		}
		// Re-read the exact descriptor the splice validated.
		leaf.seek(SeekFrom::Start(0))?;
		let mut current = Vec::new();
		leaf.read_to_end(&mut current)?;
		if current != original {
			return Err(ConflictWriteError::Rejected(format!(
				"{} changed while the conflict was being resolved; refusing to overwrite concurrent edits",
				target.display()
			)));
		}

		let mut after: libc::stat = unsafe { std::mem::zeroed() };
		// SAFETY: `parent_fd` and `name_c` are valid.
		if unsafe {
			libc::fstatat(
				parent_fd.as_raw_fd(),
				name_c.as_ptr(),
				&mut after,
				libc::AT_SYMLINK_NOFOLLOW,
			)
		} != 0
		{
			return Err(last_error(&format!("re-stat {}", target.display())));
		}
		if after.st_mode & libc::S_IFMT != libc::S_IFREG
			|| (after.st_dev, after.st_ino) != original_id
		{
			return Err(ConflictWriteError::Rejected(format!(
				"{} changed on disk while the conflict was being resolved; refusing to replace it",
				target.display()
			)));
		}

		// SAFETY: both names are NUL-terminated and relative to the pinned
		// directory. `renameat` replaces the leaf entry without following it.
		if unsafe {
			libc::renameat(
				parent_fd.as_raw_fd(),
				temp_c.as_ptr(),
				parent_fd.as_raw_fd(),
				name_c.as_ptr(),
			)
		} != 0
		{
			return Err(last_error(&format!("committing {}", target.display())));
		}
		Ok(())
	})();

	match committed {
		Ok(()) => Ok(value),
		Err(error) => {
			cleanup();
			Err(error)
		},
	}
}

#[cfg(not(unix))]
fn write_conflict_sync<T, F>(
	target: &Path,
	_token: &CancellationToken,
	_splice: F,
) -> Result<T, ConflictWriteError>
where
	F: FnOnce(&[u8]) -> Result<(Vec<u8>, T), String>,
{
	Err(ConflictWriteError::Rejected(format!(
		"conflict writes to {} need descriptor-relative atomic commit; unsupported on this platform",
		target.display()
	)))
}

/// Reject `.`/`..`/empty components of a sandbox-relative path. `openat` and
/// `O_NOFOLLOW` do not block `..`, so every contained helper validates first.
pub(crate) fn validate_artifact_relative(relative: &str) -> Result<(), String> {
	if relative.is_empty() {
		return Err("local:// needs a file name".to_string());
	}
	for part in relative.split('/') {
		if part.is_empty() || part == "." || part == ".." {
			return Err(format!("local://{relative} escapes the artifact root"));
		}
	}
	Ok(())
}

/// Failure mode of [`read_local_artifact`]. Callers that must distinguish a
/// deliberately rejected truncated read from a missing/invalid artifact use
/// the variant instead of matching display text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactReadError {
	Truncated(String),
	Invalid(String),
}

impl ArtifactReadError {
	#[must_use]
	pub fn is_truncated(&self) -> bool {
		matches!(self, Self::Truncated(_))
	}
}

impl std::fmt::Display for ArtifactReadError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Truncated(message) | Self::Invalid(message) => f.write_str(message),
		}
	}
}

impl std::error::Error for ArtifactReadError {}

impl From<ArtifactReadError> for String {
	fn from(error: ArtifactReadError) -> Self {
		error.to_string()
	}
}

/// Contained UTF-8 read of one artifact, for hosts that resolve a `local:`
/// URL outside the read tool.
///
/// The caller always receives the full text: `read_contained` caps at
/// [`hashline::snapshot::SNAPSHOT_MAX_BYTES`] plus one sentinel byte, so a
/// truncated or ambiguous read is rejected before UTF-8 decoding. Approval
/// consumers must never compare a capped prefix as if it were the artifact.
pub fn read_local_artifact(
	root: &Path,
	relative: &str,
) -> Result<String, ArtifactReadError> {
	validate_artifact_relative(relative).map_err(ArtifactReadError::Invalid)?;
	let (bytes, size) =
		internal_urls::read_contained(root, relative).map_err(ArtifactReadError::Invalid)?;
	let limit = hashline::snapshot::SNAPSHOT_MAX_BYTES as u64;
	let read = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
	if size > read || size > limit || read > limit {
		return Err(ArtifactReadError::Truncated(format!(
			"local://{relative} is {size} bytes and exceeds the {limit} byte full-text artifact limit; refusing to return a truncated read"
		)));
	}
	String::from_utf8(bytes).map_err(|_| {
		ArtifactReadError::Invalid(format!("local://{relative} is not UTF-8 text"))
	})
}

/// Validated relative path of a `local://<path>` target. Traversal, empty
/// components and other schemes yield `None`.
#[must_use]
pub fn local_artifact_relative(path: &str) -> Option<String> {
	let url = internal_urls::InternalUrl::parse(path)?;
	if url.scheme != internal_urls::LOCAL_SCHEME {
		return None;
	}
	let relative = format!("{}{}", url.host, url.path);
	let relative = relative.trim_start_matches('/');
	if relative.is_empty() {
		return None;
	}
	if relative.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
		return None;
	}
	Some(relative.to_string())
}

/// Write `bytes` to `relative` below `root` through descriptors only.
///
/// Every existing component is opened with `O_NOFOLLOW`, missing directories
/// are created with `mkdirat`, and the leaf is published by `renameat` from an
/// unpublished temp file in the same directory, so no component or leaf symlink
/// is ever followed. Cancellation is re-checked under the same commit-state lock
/// `write_atomic` uses, immediately before the rename.
///
/// This does not confine a directory that another same-UID process relocates
/// after it is opened: the walk pins inodes, it is not an isolation boundary.
pub async fn write_artifact(
	root: &Path,
	relative: &str,
	bytes: &[u8],
	token: &CancellationToken,
) -> std::io::Result<()> {
	if token.is_cancelled() {
		return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled"));
	}
	let write_token = token.child_token();
	let commit_state = Arc::new(Mutex::new(CommitState::default()));
	let mut abort_guard = AbortGuard::new(write_token.clone(), commit_state.clone());
	let root = root.to_path_buf();
	let relative = relative.to_string();
	let bytes = bytes.to_vec();
	tokio::task::spawn_blocking(move || {
		write_artifact_sync(&root, &relative, &bytes, &write_token, &commit_state)
	})
	.await
	.map_err(|error| std::io::Error::new(std::io::ErrorKind::Other, error))??;
	abort_guard.disarm();
	Ok(())
}

#[cfg(unix)]
fn write_artifact_sync(
	root: &Path,
	relative: &str,
	bytes: &[u8],
	token: &CancellationToken,
	commit_state: &Arc<Mutex<CommitState>>,
) -> std::io::Result<()> {
	use std::{
		ffi::CString,
		io::Write,
		os::{
			fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
			unix::ffi::OsStrExt,
		},
	};

	fn interrupted() -> std::io::Error {
		std::io::Error::new(std::io::ErrorKind::Interrupted, "cancelled")
	}
	fn last_error() -> std::io::Error {
		std::io::Error::last_os_error()
	}
	fn cstring(part: &str) -> std::io::Result<CString> {
		CString::new(part).map_err(|_| {
			std::io::Error::new(
				std::io::ErrorKind::InvalidInput,
				format!("local artifact component contains a NUL: {part:?}"),
			)
		})
	}

	if token.is_cancelled() {
		return Err(interrupted());
	}
	validate_artifact_relative(relative).map_err(|message| {
		std::io::Error::new(std::io::ErrorKind::InvalidInput, message)
	})?;
	let root_c = CString::new(root.as_os_str().as_bytes()).map_err(|_| {
		std::io::Error::new(
			std::io::ErrorKind::InvalidInput,
			"local artifact root contains a NUL",
		)
	})?;
	// SAFETY: `root_c` is NUL-terminated; the returned descriptor is owned here.
	let root_fd = unsafe {
		libc::open(
			root_c.as_ptr(),
			libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
		)
	};
	if root_fd < 0 {
		return Err(std::io::Error::new(
			std::io::ErrorKind::NotFound,
			format!("local artifact root {}: {}", root.display(), last_error()),
		));
	}
	// SAFETY: `root_fd` is a fresh descriptor this call owns.
	let mut dir = unsafe { OwnedFd::from_raw_fd(root_fd) };

	let mut parts: Vec<&str> = relative.split('/').filter(|part| !part.is_empty()).collect();
	let Some(name) = parts.pop() else {
		return Err(std::io::Error::new(
			std::io::ErrorKind::InvalidInput,
			format!("local://{relative} needs a file name"),
		));
	};
	for part in parts {
		if token.is_cancelled() {
			return Err(interrupted());
		}
		let c_part = cstring(part)?;
		// SAFETY: `dir` is open and `c_part` is NUL-terminated.
		let mut fd = unsafe {
			libc::openat(
				dir.as_raw_fd(),
				c_part.as_ptr(),
				libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
			)
		};
		if fd < 0 {
			let missing = last_error();
			if missing.raw_os_error() != Some(libc::ENOENT) {
				return Err(missing);
			}
			// A raced symlink makes `mkdirat` fail with EEXIST and the reopen
			// below reject it; the component is never followed.
			if unsafe { libc::mkdirat(dir.as_raw_fd(), c_part.as_ptr(), 0o755) } != 0 {
				let mkdir = last_error();
				if mkdir.raw_os_error() != Some(libc::EEXIST) {
					return Err(mkdir);
				}
			}
			fd = unsafe {
				libc::openat(
					dir.as_raw_fd(),
					c_part.as_ptr(),
					libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
				)
			};
			if fd < 0 {
				return Err(last_error());
			}
		}
		// SAFETY: fresh descriptor, ownership moves into the guard.
		dir = unsafe { OwnedFd::from_raw_fd(fd) };
	}

	let c_name = cstring(name)?;
	let mut stat: libc::stat = unsafe { std::mem::zeroed() };
	// SAFETY: `dir` and `c_name` are valid for this call.
	let stat_rc = unsafe {
		libc::fstatat(dir.as_raw_fd(), c_name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW)
	};
	let mode: libc::mode_t = if stat_rc == 0 {
		let kind = stat.st_mode & libc::S_IFMT;
		if kind == libc::S_IFLNK {
			return Err(std::io::Error::new(
				std::io::ErrorKind::PermissionDenied,
				format!("local://{relative} is a symlink"),
			));
		}
		if kind == libc::S_IFDIR {
			return Err(std::io::Error::new(
				std::io::ErrorKind::IsADirectory,
				format!("local://{relative} is a directory"),
			));
		}
		stat.st_mode & 0o777
	} else {
		let err = last_error();
		if err.raw_os_error() != Some(libc::ENOENT) {
			return Err(err);
		}
		0o644
	};

	let temp = format!(
		".omp-tmp-{}-{}",
		std::process::id(),
		TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
	);
	let c_temp = cstring(&temp)?;
	// SAFETY: `dir` and `c_temp` are valid; the descriptor is owned below.
	let temp_fd = unsafe {
		libc::openat(
			dir.as_raw_fd(),
			c_temp.as_ptr(),
			libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW,
			0o600,
		)
	};
	if temp_fd < 0 {
		return Err(last_error());
	}
	// SAFETY: fresh descriptor, ownership moves into the `File`.
	let mut temp_file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(temp_fd) });
	let dir_fd: RawFd = dir.as_raw_fd();
	let cleanup = || {
		// SAFETY: the parent descriptor stays open for this call.
		unsafe { libc::unlinkat(dir_fd, c_temp.as_ptr(), 0) };
	};

	let written = (|| -> std::io::Result<()> {
		for chunk in bytes.chunks(64 * 1024) {
			if token.is_cancelled() {
				return Err(interrupted());
			}
			temp_file.write_all(chunk)?;
		}
		temp_file.flush()?;
		if unsafe { libc::fchmod(temp_file.as_raw_fd(), mode) } != 0 {
			return Err(last_error());
		}
		Ok(())
	})();
	if let Err(error) = written {
		cleanup();
		return Err(error);
	}

	{
		let mut lock = commit_state.lock().unwrap_or_else(|poison| poison.into_inner());
		if lock.cancelled || token.is_cancelled() {
			cleanup();
			return Err(interrupted());
		}
		// SAFETY: both names are NUL-terminated and live in `dir`; `renameat`
		// replaces the leaf name without following it.
		if unsafe { libc::renameat(dir_fd, c_temp.as_ptr(), dir_fd, c_name.as_ptr()) } != 0 {
			let error = last_error();
			cleanup();
			return Err(error);
		}
		lock.committed = true;
	}
	Ok(())
}

#[cfg(not(unix))]
fn write_artifact_sync(
	_root: &Path,
	_relative: &str,
	_bytes: &[u8],
	_token: &CancellationToken,
	_commit_state: &Arc<Mutex<CommitState>>,
) -> std::io::Result<()> {
	Err(std::io::Error::new(
		std::io::ErrorKind::Unsupported,
		"local:// writes need descriptor-relative traversal; unsupported on this platform",
	))
}

/// Builtin file writing tool.
///
/// A write to `xd://resolve` or `xd://reject` is not a filesystem write: it
/// settles the newest staged action from the session's [`pending::PendingStore`]
/// before any path is resolved. The store is injected by the owner of the
/// agent session (the runner for roots, a fresh one per child), never created
/// per registry — registries are rebuilt every prompt.
pub struct WriteTool {
	pending: Option<Arc<pending::PendingStore>>,
	/// Internal URL router consulted before path resolution; absent in
	/// embedders with no protocol handlers.
	router:  Option<Arc<InternalUrlRouter>>,
	/// Per-session scope handed to handlers; never mutated after construction.
	scope:   Arc<UrlScope>,
	/// ACP client reverse bridge; `None` keeps every write local.
	acp:     Option<Arc<dyn AcpClientBridge>>,
	/// Plan-approval handler for `xd://propose`; mounted only in plan mode.
	/// The write guard itself rides on `AgentContext.plan`, never here.
	propose: Option<Arc<dyn ProposeHandler>>,
	/// Session snapshot store, shared with `read`/`edit`. Conflict resolution
	/// invalidates the target so stale hashline tags cannot address pre-write
	/// content. `None` in embedders that mount no hashline store.
	snapshots: Option<Arc<hashline::SnapshotStore>>,
}

impl Default for WriteTool {
	fn default() -> Self {
		Self {
			pending:   Some(Arc::new(pending::PendingStore::new())),
			router:    None,
			scope:     Arc::new(UrlScope::default()),
			acp:       None,
			propose:   None,
			snapshots: None,
		}
	}
}

impl WriteTool {
	pub fn new() -> Self {
		Self::default()
	}

	/// Mount the session's staging queue on this tool.
	pub fn with_pending(pending: Arc<pending::PendingStore>) -> Self {
		Self { pending: Some(pending), ..Self::default() }
	}

	pub fn pending(&self) -> Option<Arc<pending::PendingStore>> {
		self.pending.clone()
	}
	/// Mount the session snapshot store so conflict resolution can drop tags
	/// minted from the pre-splice content.
	#[must_use]
	pub fn with_snapshots(mut self, snapshots: Option<Arc<hashline::SnapshotStore>>) -> Self {
		self.snapshots = snapshots;
		self
	}

	/// Mount an ACP client bridge. Live writes then go through
	/// `fs/write_text_file` when the client advertised it. A failed remote
	/// write is never repeated locally: the client may already have written.
	#[must_use]
	pub fn with_acp_bridge(mut self, bridge: Option<Arc<dyn AcpClientBridge>>) -> Self {
		self.acp = bridge;
		self
	}

	/// Mount the session's internal URL router with its per-session scope.
	#[must_use]
	pub fn with_internal_urls(
		mut self,
		router: Arc<InternalUrlRouter>,
		scope: Arc<UrlScope>,
	) -> Self {
		self.router = Some(router);
		self.scope = scope;
		self
	}

	/// Mount the `xd://propose` handler. `None` outside plan mode, which keeps
	/// the device failing with the upstream wording.
	#[must_use]
	pub fn with_propose(mut self, propose: Option<Arc<dyn ProposeHandler>>) -> Self {
		self.propose = propose;
		self
	}

	/// Dispatch an `xd://resolve|reject` write. Never touches the filesystem.
	async fn dispatch_pending(
		&self,
		path: &str,
		target: pending::XdTarget<'_>,
		content: &str,
		ctx: &AgentContext,
	) -> Result<ToolResult, ToolError> {
		let device = match target {
			pending::XdTarget::Device(device) => device,
			pending::XdTarget::Invalid => {
				return Err(ToolError::InvalidArguments(format!(
					"Invalid xd:// URL: '{path}'. Use xd://resolve or xd://reject."
				)));
			},
		};
		if pending::resolution_device_usage(device).is_none() {
			return Err(ToolError::InvalidArguments(format!(
				"Unknown xd:// device '{device}'. Mounted devices: xd://resolve, xd://reject."
			)));
		}
		// An interrupt outside `apply` must not consume the staged action.
		if ctx.cancellation_token.is_cancelled() {
			return Ok(tool_result(format!("Write to {path} cancelled"), true));
		}
		let Some(store) = &self.pending else {
			return Err(ToolError::ExecutionFailed("xd:// is not mounted in this session.".to_string()));
		};
		// Deferred mutation boundary: a staged action is never applied while the
		// live guard says plan mode is active. `reject` stays available.
		if device == pending::RESOLVE_DEVICE
			&& let Some(guard) = ctx.plan.as_ref()
		{
			let (declared, source_tool) = store
				.peek()
				.map(|action| (action.targets(), action.source_tool().to_string()))
				.unwrap_or_default();
			let owned: Vec<String> = declared;
			let wildcard = [PlanWriteTarget::new("", PlanWriteOp::DeferredApply)];
			let targets: Vec<PlanWriteTarget<'_>> = if owned.is_empty() {
				wildcard.to_vec()
			} else {
				owned
					.iter()
					.map(|path| PlanWriteTarget::new(path, PlanWriteOp::DeferredApply))
					.collect()
			};
			let check_name = if source_tool.is_empty() { "write" } else { &source_tool };
			if let Some(message) = guard.write_error(check_name, &targets) {
				return Err(ToolError::Rejected(message));
			}
		}
		let reason = content.trim();
		let mut result = if device == pending::RESOLVE_DEVICE {
			store.resolve(ctx, reason).await?
		} else {
			store.reject(ctx, reason).await?
		};
		let mut inner = result.details.take();
		let tier = inner
			.as_mut()
			.and_then(|details| details.as_object_mut())
			.and_then(|details| details.remove("tier"));
		let mut xdev = serde_json::json!({
			"tool": device,
			"mode": "execute",
			"args": { "reason": reason },
			"inner": inner,
		});
		if let Some(tier) = tier {
			xdev["tier"] = tier;
		}
		result.details = Some(serde_json::json!({ "xdev": xdev }));
		Ok(result)
	}

	/// Dispatch `write({ path: "conflict://<N>" | "conflict://*" })`.
	async fn dispatch_conflict(
		&self,
		uri: ParsedConflictUri,
		content: &str,
		ctx: &AgentContext,
	) -> Result<ToolResult, ToolError> {
		let id_text = conflict_id_text(uri.id);
		if let Some(scope) = uri.scope {
			let scope = scope.as_str();
			return Err(ToolError::Rejected(format!(
				"Conflict URI scope '/{scope}' is read-only — read `conflict://{id_text}/{scope}` to inspect that side. To write, drop the scope (`conflict://{id_text}`) and put the chosen content (or shorthand like `@{scope}`) in `content`."
			)));
		}
		if content.len() > MAX_CONFLICT_WRITE_BYTES {
			return Err(ToolError::InvalidArguments(format!(
				"content is {} bytes, the conflict write limit is {MAX_CONFLICT_WRITE_BYTES}",
				content.len()
			)));
		}
		let mut result = match uri.id {
			ConflictId::Wildcard => self.resolve_all_conflicts(content, ctx).await?,
			ConflictId::Id(id) => self.resolve_single_conflict(id, content, ctx).await?,
		};
		if let Some(prefix) = uri.recovered_prefix {
			result.content.push_str(&format!(
				"\nNote: stripped erroneous '{prefix}:' prefix from path; conflict URIs are global (use `conflict://{id_text}`, not `<file>:conflict://{id_text}`)."
			));
		}
		Ok(result)
	}

	/// Plan mode is enforced against the physical file a conflict belongs to,
	/// never the `conflict://` address itself.
	fn check_conflict_plan(&self, targets: &[PathBuf], ctx: &AgentContext) -> Result<(), ToolError> {
		let Some(guard) = ctx.plan.as_ref() else {
			return Ok(());
		};
		let owned: Vec<String> = targets
			.iter()
			.map(|path| path.to_string_lossy().into_owned())
			.collect();
		let plan_targets: Vec<PlanWriteTarget<'_>> = owned
			.iter()
			.map(|path| PlanWriteTarget::new(path, PlanWriteOp::Update))
			.collect();
		match guard.write_error("write", &plan_targets) {
			Some(message) => Err(ToolError::Rejected(message)),
			None => Ok(()),
		}
	}

	/// Drop the resolved id, stale duplicate registrations of the same region,
	/// and any hashline tag minted from the pre-splice content.
	fn invalidate_conflict(&self, entry: &ConflictEntry, new_content: &str, ctx: &AgentContext) {
		ctx.conflicts.invalidate(entry.id);
		for other in ctx.conflicts.entries() {
			if other.absolute_path == entry.absolute_path
				&& conflict::conflict_regions_equal(&other.block, &entry.block)
				&& !conflict::conflict_region_present(new_content, &other.block)
			{
				ctx.conflicts.invalidate(other.id);
			}
		}
		if let Some(snapshots) = &self.snapshots {
			snapshots.invalidate(&hashline::canonical_key(&entry.absolute_path));
		}
	}

	/// Strip hashline display echoes from conflict write content. Hash-line
	/// mode is evidenced by a `[PATH#TAG]` header or by a snapshot recorded for
	/// one of the targets (sloppy-mode reads record none), so `3: @ours` is not
	/// mistaken for a bulk directive in a sloppy session.
	fn prepare_conflict_content(
		&self,
		entries: &[ConflictEntry],
		content: &str,
	) -> (String, bool, bool) {
		let hash_lines = self.conflict_hash_lines(entries, content);
		let (clean, stripped) = if hash_lines {
			hashline::strip_write_display_prefixes(content)
		} else {
			(content.to_string(), false)
		};
		(clean, stripped, hash_lines)
	}

	fn conflict_hash_lines(&self, entries: &[ConflictEntry], content: &str) -> bool {
		hashline::has_write_display_header(content)
			|| self.snapshots.as_ref().is_some_and(|store| {
				entries.iter().any(|entry| {
					store
						.head(&hashline::canonical_key(&entry.absolute_path))
						.is_some()
				})
			})
	}

	/// Record the post-write full content with no seen-line provenance and
	/// return its `[displayPath#TAG]` header. A write displays no numbered
	/// lines, so the tag carries no displayed-line set; in the native store
	/// `None` disables the seen-line guard for this version.
	fn record_conflict_snapshot(
		&self,
		absolute_path: &Path,
		new_content: &str,
		ctx: &AgentContext,
	) -> Option<String> {
		let store = self.snapshots.as_ref()?;
		let normalized = hashline::hash::normalize_to_lf(new_content);
		// The written bytes are the raw version: a normalized-only record would
		// mint a tag that no strict raw check could ever authorize.
		let tag = store.record_with_raw(
			&hashline::canonical_key(absolute_path),
			new_content.as_bytes(),
			&normalized,
			Some(&[]),
		)?;
		Some(hashline::format_header(
			&hashline::display_path(absolute_path, &ctx.cwd),
			&tag,
		))
	}

	async fn resolve_single_conflict(
		&self,
		id: u64,
		content: &str,
		ctx: &AgentContext,
	) -> Result<ToolResult, ToolError> {
		let entry = ctx.conflicts.get(id).ok_or_else(|| {
			ToolError::Rejected(format!(
				"Conflict #{id} not found. Conflict ids are registered when `read` surfaces a marker block; re-read the file to get a current id."
			))
		})?;
		let (clean_content, stripped, hash_lines) =
			self.prepare_conflict_content(std::slice::from_ref(&entry), content);
		let expanded =
			conflict::expand_content_tokens(&clean_content, &entry).map_err(ToolError::Rejected)?;
		if !entry.writable {
			return Err(ToolError::Rejected(format!(
				"Conflict #{} was registered from a read-only resource ('{}'); that source does not grant write authority. Read it through a writable path to resolve it.",
				entry.id, entry.display_path
			)));
		}
		self.check_conflict_plan(std::slice::from_ref(&entry.absolute_path), ctx)?;
		if ctx.cancellation_token.is_cancelled() {
			return Ok(tool_result(format!("Write to conflict #{} cancelled", entry.id), true));
		}
		if let Some(pending_store) = &self.pending {
			let current_bytes = tokio::fs::read(&entry.absolute_path)
				.await
				.map_err(|e| ToolError::ExecutionFailed(format!("read {}: {e}", entry.display_path)))?;
			let current_meta = tokio::fs::symlink_metadata(&entry.absolute_path).await.ok();
			let source_dev_ino = current_meta.as_ref().map(|m| crate::tools::staged_ops::dev_ino(m));
			let source_mode = current_meta.as_ref().map(|m| crate::tools::staged_ops::file_mode(m));
			let original_text = String::from_utf8_lossy(&current_bytes).into_owned();
			let splice = conflict::splice_conflict(&original_text, &entry, &expanded)
				.map_err(|e| ToolError::Rejected(e.to_string()))?;
			let new_bytes = splice.text.into_bytes();
			let op = crate::tools::staged_ops::PreparedOp::new_update(
				entry.absolute_path.clone(),
				entry.display_path.clone(),
				current_bytes,
				source_dev_ino,
				new_bytes,
				source_mode,
			);
			let action = crate::tools::staged_ops::FileOpsAction::new(
				"write",
				format!("resolve conflict in {}", entry.display_path),
				vec![op],
				self.snapshots.clone().unwrap_or_else(|| Arc::new(hashline::SnapshotStore::new())),
			).with_conflict_ids(vec![entry.id]);
			let action_id = pending_store.register(Arc::new(action));
			let range = if entry.block.start_line == entry.block.end_line {
				format!("line {}", entry.block.start_line)
			} else {
				format!("lines {}\u{2013}{}", entry.block.start_line, entry.block.end_line)
			};
			let message = format!(
				"Staged resolution for conflict #{} at {range} in {}. Workspace NOT modified yet.\nWrite to xd://resolve to apply or xd://reject to discard.",
				entry.id, entry.display_path
			);
			let mut res = tool_result(message, false);
			res.details = Some(serde_json::json!({
				"staged": true,
				"actionId": action_id,
				"conflictId": entry.id,
				"resolvedPath": entry.absolute_path.display().to_string(),
			}));
			return Ok(res);
		}
		let splice_entry = entry.clone();
		let splice = match write_conflict_atomic(
			&entry.absolute_path,
			&ctx.cancellation_token,
			move |current| {
				let original_text = String::from_utf8_lossy(current).into_owned();
				let splice =
					conflict::splice_conflict(&original_text, &splice_entry, &expanded)?;
				Ok((splice.text.as_bytes().to_vec(), splice))
			},
		)
		.await
		{
			Ok(splice) => splice,
			Err(ConflictWriteError::Cancelled) => {
				return Ok(tool_result(
					format!("Write to conflict #{} cancelled", entry.id),
					true,
				));
			},
			Err(ConflictWriteError::Splice(message)) => {
				return Err(ToolError::Rejected(message));
			},
			Err(ConflictWriteError::Rejected(message)) => {
				return Ok(tool_result(
					format!("Failed to write {}: {message}", entry.display_path),
					true,
				));
			},
			Err(ConflictWriteError::Io(err)) => {
				if err.kind() == std::io::ErrorKind::NotFound {
					return Err(ToolError::Rejected(format!(
						"Conflict #{} target '{}' no longer exists.",
						entry.id, entry.display_path
					)));
				}
				return Ok(tool_result(
					format!("Failed to write {}: {err}", entry.display_path),
					true,
				));
			},
		};
		self.invalidate_conflict(&entry, &splice.text, ctx);
		let snapshot_header = if hash_lines {
			self.record_conflict_snapshot(&entry.absolute_path, &splice.text, ctx)
		} else {
			None
		};

		let range = if entry.block.start_line == entry.block.end_line {
			format!("line {}", entry.block.start_line)
		} else {
			format!(
				"lines {}\u{2013}{}",
				entry.block.start_line, entry.block.end_line
			)
		};
		let mut text = format!(
			"Resolved conflict #{} at {range} in {}.",
			entry.id, entry.display_path
		);
		if stripped {
			text.push_str(
				"\nNote: auto-stripped hashline display prefixes from content before writing.",
			);
		}
		let echo_trimmed = splice.trimmed_leading + splice.trimmed_trailing;
		if echo_trimmed > 0 {
			text.push_str(&format!(
				"\nNote: dropped {echo_trimmed} content line(s) that duplicated the code adjacent to the conflict region — writes replace only the marker block; surrounding lines stay in place."
			));
		}
		if let Some(header) = &snapshot_header {
			text = format!("{header}\n{text}");
		}
		Ok(read::result_with_details(
			text,
			serde_json::json!({ "resolvedPath": entry.absolute_path.display().to_string() }),
			false,
		))
	}

	/// Bulk-resolve registered blocks, grouped per file and spliced bottom-up.
	///
	/// Each file is all-or-nothing: one failed splice leaves that file untouched
	/// while other files still commit. `content` tokens expand per entry, so
	/// `@ours` keeps each block's own side.
	async fn resolve_all_conflicts(
		&self,
		content: &str,
		ctx: &AgentContext,
	) -> Result<ToolResult, ToolError> {
		let all_entries = ctx.conflicts.entries();
		if all_entries.is_empty() {
			return Err(ToolError::Rejected(
				"`conflict://*` has nothing to resolve — no conflicts are currently registered. Re-read the file(s) with conflicts first."
					.to_string(),
			));
		}
		let (clean_content, stripped, hash_lines) = self.prepare_conflict_content(&all_entries, content);
		// Directive ids resemble displayed line prefixes; prefer the authored directives.
		let directives = match conflict::parse_bulk_directives(content) {
			Ok(Some(directives)) => Ok(Some(directives)),
			Ok(None) => conflict::parse_bulk_directives(&clean_content),
			Err(raw_error) => match conflict::parse_bulk_directives(&clean_content) {
				Ok(Some(directives)) => Ok(Some(directives)),
				_ => Err(raw_error),
			},
		}
		.map_err(ToolError::Rejected)?;
		let content = clean_content;
		if let Some(directives) = &directives {
			let unknown: Vec<String> = directives
				.keys()
				.filter(|id| !all_entries.iter().any(|entry| entry.id == **id))
				.map(|id| format!("#{id}"))
				.collect();
			if !unknown.is_empty() {
				let known: Vec<String> = all_entries.iter().map(|entry| format!("#{}", entry.id)).collect();
				return Err(ToolError::Rejected(format!(
					"Bulk directive references unknown conflict id(s) {}. Currently registered: {}.",
					unknown.join(", "),
					known.join(", ")
				)));
			}
		}
		let selected: Vec<ConflictEntry> = match &directives {
			Some(directives) => all_entries
				.iter()
				.filter(|entry| directives.contains_key(&entry.id))
				.cloned()
				.collect(),
			None => all_entries.clone(),
		};
		let selected_total = selected.len();
		if let Some(entry) = selected.iter().find(|entry| !entry.writable) {
			return Err(ToolError::Rejected(format!(
				"Conflict #{} was registered from a read-only resource ('{}'); that source does not grant write authority. Read it through a writable path to resolve it.",
				entry.id, entry.display_path
			)));
		}
		let targets: Vec<PathBuf> = selected.iter().map(|entry| entry.absolute_path.clone()).collect();
		self.check_conflict_plan(&targets, ctx)?;
		if ctx.cancellation_token.is_cancelled() {
			return Ok(tool_result("Write to conflict://* cancelled", true));
		}

		let mut by_file: BTreeMap<PathBuf, Vec<ConflictEntry>> = BTreeMap::new();
		for entry in selected {
			by_file.entry(entry.absolute_path.clone()).or_default().push(entry);
		}

		let mut succeeded: Vec<(String, usize)> = Vec::new();
		let mut failed: Vec<(String, usize, String)> = Vec::new();
		let mut snapshot_headers: Vec<String> = Vec::new();
		let mut total_resolved = 0usize;
		let mut total_echo_trimmed = 0usize;

		if let Some(pending_store) = &self.pending {
			let mut ops = Vec::new();
			let mut staged_conflict_ids = Vec::new();
			for (absolute_path, mut entries) in by_file {
				let sample = entries[0].display_path.clone();
				entries.sort_by_key(|entry| std::cmp::Reverse(entry.block.start_line));
				let current_bytes = match tokio::fs::read(&absolute_path).await {
					Ok(b) => b,
					Err(e) => {
						failed.push((sample, entries.len(), format!("read: {e}")));
						continue;
					}
				};
				let current_meta = tokio::fs::symlink_metadata(&absolute_path).await.ok();
				let source_dev_ino = current_meta.as_ref().map(|m| crate::tools::staged_ops::dev_ino(m));
				let source_mode = current_meta.as_ref().map(|m| crate::tools::staged_ops::file_mode(m));
				let mut text = String::from_utf8_lossy(&current_bytes).into_owned();
				let mut file_failed = None;
				for entry in &entries {
					let replacement = match &directives {
						Some(d) => d.get(&entry.id).map(String::as_str).unwrap_or(""),
						None => content.as_str(),
					};
					match conflict::expand_content_tokens(replacement, entry)
						.and_then(|expanded| conflict::splice_conflict(&text, entry, &expanded))
					{
						Ok(splice) => {
							text = splice.text;
						}
						Err(err) => {
							file_failed = Some(err);
							break;
						}
					}
				}
				if let Some(err) = file_failed {
					failed.push((sample, entries.len(), err));
				} else {
					for entry in &entries {
						staged_conflict_ids.push(entry.id);
					}
					ops.push(crate::tools::staged_ops::PreparedOp::new_update(
						absolute_path,
						sample,
						current_bytes,
						source_dev_ino,
						text.into_bytes(),
						source_mode,
					));
				}
			}
			if ops.is_empty() {
				let err_msg = if !failed.is_empty() {
					let reasons: Vec<String> = failed.iter().map(|(p, count, err)| format!("{p} ({count} conflict(s)): {err}")).collect();
					format!("No conflicts could be prepared for staging:\n{}", reasons.join("\n"))
				} else {
					"No conflicts could be prepared for staging".to_string()
				};
				return Err(ToolError::ExecutionFailed(err_msg));
			}
			let ops_count = ops.len();
			let action = crate::tools::staged_ops::FileOpsAction::new(
				"write",
				format!("resolve conflicts in {ops_count} file(s)"),
				ops,
				self.snapshots.clone().unwrap_or_else(|| Arc::new(hashline::SnapshotStore::new())),
			).with_conflict_ids(staged_conflict_ids);
			let action_id = pending_store.register(Arc::new(action));
			let mut message = format!(
				"Staged resolution for {ops_count} conflict file(s). Workspace NOT modified yet.\nWrite to xd://resolve to apply or xd://reject to discard."
			);
			if !failed.is_empty() {
				message.push_str(&format!("\n\n{} file(s) could not be staged:", failed.len()));
				for (path, count, err) in &failed {
					message.push_str(&format!("\n- {path} ({count} conflict(s)): {err}"));
				}
			}
			let mut res = tool_result(message, false);
			let mut details_map = serde_json::Map::new();
			details_map.insert("staged".to_string(), serde_json::json!(true));
			details_map.insert("actionId".to_string(), serde_json::json!(action_id));
			if !failed.is_empty() {
				details_map.insert("failedFiles".to_string(), serde_json::json!(failed));
			}
			res.details = Some(serde_json::Value::Object(details_map));
			return Ok(res);
		}
		for (absolute_path, mut entries) in by_file {
			let sample = entries[0].display_path.clone();
			let entry_count = entries.len();
			entries.sort_by_key(|entry| std::cmp::Reverse(entry.block.start_line));
			let splice_entries = entries;
			let splice_directives = directives.clone();
			let content_for_splice = content.to_string();
			let outcome = write_conflict_atomic(
				&absolute_path,
				&ctx.cancellation_token,
				move |current| {
					let mut text = String::from_utf8_lossy(current).into_owned();
					let mut resolved: Vec<ConflictEntry> = Vec::new();
					let mut stale: Vec<u64> = Vec::new();
					let mut echo_trimmed = 0usize;
					for entry in &splice_entries {
						let replacement = match &splice_directives {
							Some(directives) => {
								directives.get(&entry.id).map(String::as_str).unwrap_or("")
							},
							None => content_for_splice.as_str(),
						};
						match conflict::expand_content_tokens(replacement, entry)
							.and_then(|expanded| conflict::splice_conflict(&text, entry, &expanded))
						{
							Ok(splice) => {
								text = splice.text;
								echo_trimmed +=
									splice.trimmed_leading + splice.trimmed_trailing;
								resolved.push(entry.clone());
							},
							Err(message) => {
								// A miss for a region an earlier entry already
								// spliced in this pass is a stale duplicate.
								if resolved.iter().any(|done| {
									conflict::conflict_regions_equal(&done.block, &entry.block)
								}) {
									stale.push(entry.id);
									continue;
								}
								return Err(message);
							},
						}
					}
					Ok((text.as_bytes().to_vec(), (text, resolved, stale, echo_trimmed)))
				},
			)
			.await;
			match outcome {
				Ok((text, resolved, stale, echo_trimmed)) => {
					total_echo_trimmed += echo_trimmed;
					for entry in &resolved {
						self.invalidate_conflict(entry, &text, ctx);
					}
					for id in stale {
						ctx.conflicts.invalidate(id);
					}
					if hash_lines
						&& let Some(header) =
							self.record_conflict_snapshot(&absolute_path, &text, ctx)
					{
						snapshot_headers.push(header);
					}
					total_resolved += resolved.len();
					succeeded.push((sample, resolved.len()));
				},
				Err(ConflictWriteError::Cancelled) => {
					failed.push((sample, entry_count, "write cancelled".to_string()));
				},
				Err(ConflictWriteError::Splice(message))
				| Err(ConflictWriteError::Rejected(message)) => {
					failed.push((sample, entry_count, message));
				},
				Err(ConflictWriteError::Io(err)) => {
					let message = if err.kind() == std::io::ErrorKind::NotFound {
						"file no longer exists".to_string()
					} else {
						err.to_string()
					};
					failed.push((sample, entry_count, message));
				},
			}
		}

		let conflict_word = |count: usize| if count == 1 { "conflict" } else { "conflicts" };
		let file_word = |count: usize| if count == 1 { "file" } else { "files" };
		let mut lines: Vec<String> = Vec::new();
		if !succeeded.is_empty() {
			lines.push(format!(
				"Resolved {total_resolved} {} across {} {}:",
				conflict_word(total_resolved),
				succeeded.len(),
				file_word(succeeded.len())
			));
			for (display_path, count) in &succeeded {
				lines.push(format!("  {display_path}: {count} {}", conflict_word(*count)));
			}
		}
		if let Some(directives) = &directives {
			if selected_total < all_entries.len() {
				let remaining: Vec<String> = all_entries
					.iter()
					.filter(|entry| !directives.contains_key(&entry.id))
					.map(|entry| format!("#{}", entry.id))
					.collect();
				lines.push(format!(
					"Directive mode: {} unlisted {} still registered ({}).",
					remaining.len(),
					conflict_word(remaining.len()),
					remaining.join(", ")
				));
			}
		}
		if total_echo_trimmed > 0 {
			lines.push(format!(
				"Note: dropped {total_echo_trimmed} content line(s) that duplicated code adjacent to conflict regions — writes replace only the marker block; surrounding lines stay in place."
			));
		}
		if !failed.is_empty() {
			lines.push(format!(
				"Failed to resolve {} {} — registered entries left intact for retry:",
				failed.len(),
				file_word(failed.len())
			));
			for (display_path, count, error) in &failed {
				lines.push(format!(
					"  {display_path}: {count} {} ({error})",
					conflict_word(*count)
				));
			}
		}
		if !snapshot_headers.is_empty() {
			lines.push("Snapshots:".to_string());
			for header in &snapshot_headers {
				lines.push(format!("  {header}"));
			}
		}
		if stripped && directives.is_none() {
			lines.push(
				"Note: auto-stripped hashline display prefixes from content before writing."
					.to_string(),
			);
		}
		let text = lines.join("\n");
		if succeeded.is_empty() {
			return Err(ToolError::Rejected(text));
		}
		Ok(tool_result(text, !failed.is_empty()))
	}
}

fn conflict_id_text(id: ConflictId) -> String {
	match id {
		ConflictId::Id(id) => id.to_string(),
		ConflictId::Wildcard => "*".to_string(),
	}
}

#[async_trait]
impl Tool for WriteTool {
	fn name(&self) -> &str {
		"write"
	}

	fn description(&self) -> &str {
		"Write content to a file immediately. Special targets: `xd://resolve`/`xd://reject` apply or discard staged ast_edit/conflict ops; `conflict://` resolves merge markers."
	}

	fn schema(&self) -> Value {
		serde_json::json!({
			"type": "object",
			"properties": {
				"path": {
					"type": "string",
					"description": "Path to file to write"
				},
				"content": {
					"type": "string",
					"description": "Content to write to file"
				}
			},
			"required": ["path", "content"]
		})
	}

	fn is_exclusive(&self) -> bool {
		true
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		let path = args
			.get("path")
			.and_then(Value::as_str)
			.ok_or_else(|| ToolError::InvalidArguments("missing 'path' parameter".to_string()))?;
		let content = args
			.get("content")
			.and_then(Value::as_str)
			.ok_or_else(|| ToolError::InvalidArguments("missing 'content' parameter".to_string()))?;
		if pending::is_propose_device_path(path) {
			// Plan approval is a device dispatch, never a filesystem write.
			let Some(handler) = &self.propose else {
				return Err(ToolError::Rejected(format!(
					"No plan is awaiting approval — {0} only accepts a plan title while plan mode is active.",
					pending::PROPOSE_DEVICE_PATH
				)));
			};
			return handler.propose(content, ctx).await;
		}
		if let Some(target) = pending::parse_xd_target(path) {
			return self.dispatch_pending(path, target, content, ctx).await;
		}
		// Conflict URIs address a session-registered marker block, not a
		// filesystem path: resolve the recorded physical target before the plan
		// guard and the internal-URL router see anything.
		match parse_conflict_uri(path) {
			Ok(Some(uri)) => return self.dispatch_conflict(uri, content, ctx).await,
			Ok(None) => {},
			Err(message) => return Err(ToolError::Rejected(message)),
		}
		// Plan mode keeps the working tree read-only; the host classifies the
		// resolved target (local:// artifacts stay writable).
		let targets = [PlanWriteTarget::new(path, PlanWriteOp::Update)];
		if let Some(message) = ctx
			.plan
			.as_ref()
			.and_then(|guard| guard.write_error("write", &targets))
		{
			return Err(ToolError::Rejected(message));
		}


		// Plan mode allows the `local://` artifact sandbox. That scheme's handler
		// is read-only, so an active guard's sandbox root owns the bytes; the sink
		// walks descriptors and never follows a component or leaf symlink.
		if let Some(root) = ctx.plan.as_ref().and_then(|guard| guard.artifact_root())
			&& let Some(relative) = local_artifact_relative(path)
		{
			return match write_artifact(&root, &relative, content.as_bytes(), &ctx.cancellation_token)
				.await
			{
				Ok(()) => Ok(tool_result(
					format!("Successfully wrote {} bytes to {path}", content.len()),
					false,
				)),
				Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
					Ok(tool_result(format!("Write to {path} cancelled"), true))
				},
				Err(err) => Ok(tool_result(format!("Failed to write {path}: {err}"), true)),
			};
		}

		// Internal URLs never become files: a mounted handler owns the write,
		// and a scheme with no handler is an explicit protocol error.
		if let Some(scheme) = internal_urls::scheme_of(path) {
			let Some(router) = &self.router else {
				return Ok(tool_result(
					internal_urls::unknown_protocol_error(&scheme, &[]),
					true,
				));
			};
			return match router
				.write(
					path,
					content,
					&self.scope.write_context(&ctx.cwd, &ctx.cancellation_token),
				)
				.await
			{
				Ok(()) => Ok(tool_result(
					format!("Successfully wrote {} bytes to {path}", content.len()),
					false,
				)),
				Err(message) => Ok(tool_result(message, true)),
			};
		}

		let target = ctx.cwd.join(path);
		if approver_protects_path(ctx, &target) {
			return Err(protected_path_error(&target));
		}
		// ACP `fs/write_text_file` owns the write when the client advertised
		// it. Only `Unsupported` falls through to the local filesystem: after
		// a remote attempt (including a remote error or a cancellation) the
		// client may already hold the bytes, and a native retry would write
		// twice.
		if let Some(bridge) = &self.acp
			&& bridge.supports_fs_write()
		{
			if ctx.cancellation_token.is_cancelled() {
				return Ok(tool_result(format!("Write to {} cancelled", target.display()), true));
			}
			match bridge
				.write_text_file(&target.display().to_string(), content, &ctx.cancellation_token)
				.await
			{
				Ok(()) => {
					let made_executable =
						maybe_mark_executable_for_shebang(&target, content).await;
					let mut message = format!(
						"Successfully wrote {} bytes to {}",
						content.len(),
						target.display()
					);
					if made_executable {
						message.push_str(
							"\nMarked executable because content starts with a shebang.",
						);
					}
					return Ok(tool_result(message, false));
				},
				Err(AcpClientError::Unsupported) => {},
				Err(AcpClientError::Cancelled) => {
					return Ok(tool_result(format!("Write to {} cancelled", target.display()), true));
				},
				Err(error) => {
					return Ok(tool_result(
						format!("Failed to write {}: {error}", target.display()),
						true,
					));
				},
			}
		}
		if ctx.cancellation_token.is_cancelled() {
			return Ok(tool_result(format!("Write to {} cancelled", target.display()), true));
		}
		let real_target = match resolve_symlink_target(target.clone()).await {
			Ok(resolved) => resolved,
			Err(err) => {
				return Ok(tool_result(
					format!("Failed to resolve symlink {}: {err}", target.display()),
					true,
				));
			}
		};

		let mode = match tokio::fs::symlink_metadata(&real_target).await {
			Ok(meta) if meta.is_dir() => {
				return Ok(tool_result(
					format!("Failed to write {}: {} is a directory", path, real_target.display()),
					true,
				));
			},
			Ok(meta) => {
				if !meta.file_type().is_file() && !meta.file_type().is_symlink() {
					return Ok(tool_result(
						format!(
							"Failed to write {}: {} is not a regular file",
							path,
							real_target.display()
						),
						true,
					));
				}
				auto_generated_guard::assert_editable_file(
					&real_target,
					Some(path),
					auto_generated_guard::GuardSettings::default(),
				)?;
				#[cfg(unix)]
				{
					use std::os::unix::fs::MetadataExt;
					Some(meta.mode() & 0o7777)
				}
				#[cfg(not(unix))]
				{
					None
				}
			},
			Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
			Err(err) => {
				return Ok(tool_result(format!("stat {}: {err}", real_target.display()), true));
			},
		};

		match write_atomic_with_mode(
			&real_target,
			content.as_bytes(),
			&ctx.cancellation_token,
			mode,
		)
		.await
		{
			Ok(()) => {
				let made_executable =
					maybe_mark_executable_for_shebang(&real_target, content).await;
				if let Some(store) = &self.snapshots {
					store.invalidate(&hashline::canonical_key(&real_target));
				}
				let mut message =
					format!("Successfully wrote {} bytes to {path}", content.len());
				if made_executable {
					message.push_str(
						"\nMarked executable because content starts with a shebang.",
					);
				}
				let mut result = tool_result(message, false);
				result.details = Some(serde_json::json!({
					"path": path,
					"bytes": content.len(),
					"madeExecutable": made_executable,
				}));
				Ok(result)
			},
			Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
				Ok(tool_result(format!("Write to {path} cancelled"), true))
			},
			Err(err) => Ok(tool_result(format!("Failed to write {path}: {err}"), true)),
		}
	}
}

/// Builtin hashline `edit` tool: one line-anchored patch over one or more
/// `[PATH#TAG]` sections.
///
/// `store` MUST be the same `Arc<SnapshotStore>` handed to the session's read
/// sink: tags and seen-line provenance are per agent, never process-global.
/// Named `CUT` registers persist for this tool instance only.
pub struct EditTool {
	store: Arc<hashline::SnapshotStore>,
	registers: Mutex<BTreeMap<String, Vec<String>>>,
	noop_guard: hashline::edit::NoopGuard,
	options: Mutex<hashline::edit::EditToolOptions>,
	/// Active wire contract. Mutable because a root turn keeps one instance
	/// (CUT registers, no-op guard, store identity) across REPL turns while the
	/// selector may follow the active model; upstream resolves lazily too.
	mode: Mutex<edit_variants::EditMode>,
	pending: Option<Arc<pending::PendingStore>>,
	/// Internal URL router consulted before path resolution; absent in
	/// embedders with no protocol handlers.
	internal_urls: Option<Arc<internal_urls::InternalUrlRouter>>,
	/// Per-session scope handed to handlers; never mutated after construction.
	url_scope: Option<internal_urls::UrlScope>,
}

impl EditTool {
	pub fn new(store: Arc<hashline::SnapshotStore>) -> Self {
		Self::with_options(store, hashline::edit::EditToolOptions::default())
	}

	/// Construct with explicit knobs (e.g. `enforce_seen_lines = false`).
	pub fn with_options(store: Arc<hashline::SnapshotStore>, options: hashline::edit::EditToolOptions) -> Self {
		Self::with_mode(store, options, edit_variants::DEFAULT_EDIT_MODE)
	}

	/// Construct with a pinned mode (env-pinned or resolved per session).
	pub fn with_mode(
		store: Arc<hashline::SnapshotStore>,
		options: hashline::edit::EditToolOptions,
		mode: edit_variants::EditMode,
	) -> Self {
		Self {
			store,
			registers: Mutex::new(BTreeMap::new()),
			noop_guard: Mutex::new(BTreeMap::new()),
			options: Mutex::new(options),
			mode: Mutex::new(mode),
			pending: Some(Arc::new(pending::PendingStore::new())),
			internal_urls: None,
			url_scope: None,
		}
	}

	/// Mount the session's internal URL router.
	#[must_use]
	pub fn with_internal_urls(mut self, router: Arc<internal_urls::InternalUrlRouter>) -> Self {
		self.internal_urls = Some(router);
		self
	}

	/// Mount the per-session URL scope handed to protocol handlers.
	#[must_use]
	pub fn with_url_scope(mut self, scope: internal_urls::UrlScope) -> Self {
		self.url_scope = Some(scope);
		self
	}

	pub fn with_pending(mut self, pending: Arc<pending::PendingStore>) -> Self {
		self.pending = Some(pending);
		self
	}

	pub fn pending(&self) -> Option<Arc<pending::PendingStore>> {
		self.pending.clone()
	}

	/// Replace the behavioural knobs for later calls without dropping the
	/// registers or the no-op guard this instance carries.
	pub fn set_options(&self, options: hashline::edit::EditToolOptions) {
		*self.options.lock().unwrap_or_else(|poison| poison.into_inner()) = options;
	}

	pub fn mode(&self) -> edit_variants::EditMode {
		*self.mode.lock().unwrap_or_else(|poison| poison.into_inner())
	}

	/// Refresh the wire contract for a later turn without dropping state.
	pub fn set_mode(&self, mode: edit_variants::EditMode) {
		*self.mode.lock().unwrap_or_else(|poison| poison.into_inner()) = mode;
	}
}

#[async_trait]
impl Tool for EditTool {
	fn name(&self) -> &str {
		"edit"
	}

	fn wire_name(&self) -> Option<&str> {
		match self.mode() {
			edit_variants::EditMode::ApplyPatch => Some("apply_patch"),
			_ => None,
		}
	}

	fn description(&self) -> &str {
		edit_variants::contract(self.mode()).map_or(
			"Apply hashline sections to existing files (anchored with 4-hex tags). Changes land immediately.",
			|contract| contract.description,
		)
	}

	fn schema(&self) -> Value {
		edit_variants::contract(self.mode())
			.map(|contract| contract.schema())
			.unwrap_or_else(|| {
				serde_json::json!({
					"type": "object",
					"properties": {
						"input": {
							"type": "string",
							"description": "One or more hashline sections: `[PATH#TAG]` headers followed by PUT/CUT/REM/MV ops. TAG is the 4-hex content-hash tag printed by the latest read/search/edit of that file. Line numbers index that tagged snapshot."
						}
					},
					"required": ["input"]
				})
			})
	}

	fn is_exclusive(&self) -> bool {
		true
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		let guard = ctx.plan.clone();
		let artifact_root = guard.as_ref().and_then(|guard| guard.artifact_root());
		let mode = self.mode();
		let options = *self.options.lock().unwrap_or_else(|poison| poison.into_inner());

		if mode == edit_variants::EditMode::Hashline {
			let input = args.get("input").and_then(Value::as_str).unwrap_or_default();
			let mut sections = match hashline::parser::split_patch_sections(
				input,
				Some(ctx.cwd.as_path()),
			) {
				Ok(sections) => sections,
				Err(message) => {
					// An unparsable payload while plan mode is active is an
					// unclassifiable mutation: fail closed through the host.
					if let Some(guard) = &guard
						&& artifact_root.is_some()
						&& let Some(blocked) = guard.write_error("edit", &[])
					{
						return Err(ToolError::Rejected(blocked));
					}
					return Ok(tool_result(format!("Failed to edit: {message}"), true));
				},
			};
			for section in &mut sections {
				let file_op = hashline::parser::parse_section_body(&section.diff)
					.ok()
					.and_then(|parsed| parsed.file_op);
				if file_op.is_none() {
					if let Ok(real) = resolve_symlink_target(section.file_path.clone()).await {
						section.file_path = real;
					}
				}
			}
			if let Some(guard) = &guard {
				let mut ops: Vec<(String, PlanWriteOp, Option<String>)> = Vec::new();
				for section in &sections {
					let file_op = hashline::parser::parse_section_body(&section.diff)
						.ok()
						.and_then(|parsed| parsed.file_op);
					ops.push(match file_op {
						Some(hashline::parser::FileOp::Rem) => {
							(section.path.clone(), PlanWriteOp::Delete, None)
						},
						Some(hashline::parser::FileOp::Move(dest)) => {
							(section.path.clone(), PlanWriteOp::Rename, Some(dest))
						},
						None => (section.path.clone(), PlanWriteOp::Update, None),
					});
				}
				let targets: Vec<PlanWriteTarget<'_>> = ops
					.iter()
					.map(|(path, op, rename_to)| PlanWriteTarget {
						path:      path.as_str(),
						op:        *op,
						rename_to: rename_to.as_deref(),
					})
					.collect();
				if let Some(message) = guard.write_error("edit", &targets) {
					return Err(ToolError::Rejected(message));
				}
			}
			// Artifact sections keep their authored URL in the tag lookup but
			// execute against the sandbox path the same walk would produce.
			if let Some(root) = artifact_root.as_deref() {
				for section in &mut sections {
					if let Some(relative) = local_artifact_relative(&section.path) {
						section.file_path = root.join(relative);
					}
				}
			}
			return hashline::edit::execute_sections_with_router(
				&self.store,
				&self.registers,
				&self.noop_guard,
				&options,
				sections,
				artifact_root.as_deref(),
				input,
				ctx,
				self.pending.as_deref(),
				self.internal_urls.as_deref(),
				self.url_scope.as_ref(),
			)
			.await;
		}

		if let Some(guard) = &guard {
			// Non-hashline variants cannot route artifacts through the fd sink,
			// so an authored local target is refused rather than written by a
			// path helper. Operations and rename destinations are preserved.
			let authored = edit_variant_targets(mode, args);
			let touches_local = authored.iter().any(|(path, _, rename_to)| {
				local_artifact_relative(path).is_some()
					|| rename_to
						.as_deref()
						.is_some_and(|dest| local_artifact_relative(dest).is_some())
			});
			if artifact_root.is_some()
				&& touches_local
				&& let Some(blocked) = guard.write_error("edit", &[])
			{
				return Err(ToolError::Rejected(blocked));
			}
			let targets: Vec<PlanWriteTarget<'_>> = authored
				.iter()
				.map(|(path, op, rename_to)| PlanWriteTarget {
					path:      path.as_str(),
					op:        *op,
					rename_to: rename_to.as_deref(),
				})
				.collect();
			if let Some(message) = guard.write_error("edit", &targets) {
				return Err(ToolError::Rejected(message));
			}
		}
		edit_variants::execute_with_router(
			mode,
			args,
			ctx,
			self.pending.as_deref(),
			Arc::clone(&self.store),
			self.internal_urls.as_deref(),
			self.url_scope.as_ref(),
		)
		.await
	}
}

/// Parsed targets of a non-hashline edit variant, used only for plan-mode
/// classification (the variant itself resolves them). Operations and rename
/// destinations are preserved so a delete/move cannot hide behind `Update`.
fn edit_variant_targets(
	mode: edit_variants::EditMode,
	args: &Value,
) -> Vec<(String, PlanWriteOp, Option<String>)> {
	let mut targets = Vec::new();
	if mode == edit_variants::EditMode::ApplyPatch {
		if let Some(input) = args.get("input").and_then(Value::as_str)
			&& let Ok(hunks) = edit_variants::apply_patch::parse_apply_patch(input)
		{
			for hunk in hunks {
				let op = match hunk.op {
					edit_variants::patch::Operation::Create => PlanWriteOp::Create,
					edit_variants::patch::Operation::Delete => PlanWriteOp::Delete,
					edit_variants::patch::Operation::Update => match &hunk.rename {
						Some(_) => PlanWriteOp::Rename,
						None => PlanWriteOp::Update,
					},
				};
				targets.push((hunk.path, op, hunk.rename));
			}
			return targets;
		}
	}
	let top_level = args.get("path").and_then(Value::as_str);
	if let Some(edits) = args.get("edits").and_then(Value::as_array) {
		// `patch`: every entry applies to the top-level `path`; an entry carries
		// only `op`/`rename`/`diff`.
		for edit in edits {
			let path = top_level.unwrap_or_default();
			let rename_to = edit
				.get("rename")
				.and_then(Value::as_str)
				.map(str::to_string);
			let op = match edit.get("op").and_then(Value::as_str) {
				Some("delete") => PlanWriteOp::Delete,
				Some("create") => PlanWriteOp::Create,
				_ if rename_to.is_some() => PlanWriteOp::Rename,
				_ => PlanWriteOp::Update,
			};
			targets.push((path.to_string(), op, rename_to));
		}
		return targets;
	}
	if let Some(path) = top_level {
		targets.push((path.to_string(), PlanWriteOp::Update, None));
	}
	if mode == edit_variants::EditMode::Sloppy
		&& let Some(input) = args.get("input").and_then(Value::as_str)
	{
		// Reuse the variant's own section extractor; no second parser.
		for section in edit_variants::sloppy::split_sections(input) {
			targets.push((section.path, PlanWriteOp::Update, None));
		}
	}
	targets
}

/// Raw local paths a tool call may read or write, for approval denylists.
///
/// Covers the documented `path`/`file`/`paths`/`files` shapes (including
/// bracket-encoded JSON arrays used by `grep`/`glob`/`ast_grep`), every
/// edit-family variant (hashline sections, `apply_patch` headers, rename
/// destinations, sloppy sections), and `grep`'s `;`-separated target lists.
/// Internal URLs are intentionally returned as-is; the approval layer ignores
/// them because they do not name a local file.
#[must_use]
pub fn approval_path_arguments(tool: &str, args: &Value) -> Vec<String> {
	let mut out = Vec::new();
	for key in ["path", "file", "paths", "files"] {
		let Some(value) = args.get(key) else {
			continue;
		};
		match value {
			Value::String(raw) => push_approval_path(&mut out, tool, raw),
			Value::Array(values) => {
				for raw in values.iter().filter_map(Value::as_str) {
					push_approval_path(&mut out, tool, raw);
				}
			},
			_ => {},
		}
	}
	match tool {
		"apply_patch" => {
			for (path, _, rename_to) in
				edit_variant_targets(edit_variants::EditMode::ApplyPatch, args)
			{
				push_approval_target(&mut out, &path, rename_to.as_deref());
			}
		},
		"edit" => {
			for mode in [edit_variants::EditMode::ApplyPatch, edit_variants::EditMode::Sloppy] {
				for (path, _, rename_to) in edit_variant_targets(mode, args) {
					push_approval_target(&mut out, &path, rename_to.as_deref());
				}
			}
			if let Some(input) = args.get("input").and_then(Value::as_str) {
				if let Ok(sections) = hashline::parser::split_patch_sections(input, None) {
					out.extend(sections.into_iter().map(|section| section.path));
				}
				out.extend(
					edit_variants::sloppy::split_sections(input)
						.into_iter()
						.map(|section| section.path),
				);
			}
		},
		_ => {},
	}
	// Recursive/listing tools search the session cwd when no path is given;
	// the approval layer must see that root so an ancestor of protected state
	// cannot be walked implicitly.
	if out.is_empty() && is_recursive_path_tool(tool) {
		out.push(".".to_string());
	}
	out
}

/// Tools whose `path` is a directory/glob root and which recurse or list
/// beneath it. A missing path means the session cwd.
#[must_use]
pub fn is_recursive_path_tool(tool: &str) -> bool {
	matches!(tool, "grep" | "glob" | "ast_grep" | "find" | "ls")
}

fn push_approval_path(out: &mut Vec<String>, tool: &str, raw: &str) {
	let trimmed = raw.trim();
	if trimmed.is_empty() {
		return;
	}
	if trimmed.starts_with('[') && trimmed.ends_with(']')
		&& let Ok(parsed) = serde_json::from_str::<Vec<String>>(trimmed)
	{
		out.extend(parsed);
		return;
	}
	if matches!(tool, "grep" | "glob" | "ast_grep") {
		out.extend(split_top_level_delimited(trimmed));
	} else {
		out.push(trimmed.to_string());
	}
}

fn push_approval_target(out: &mut Vec<String>, path: &str, rename_to: Option<&str>) {
	if !path.trim().is_empty() {
		out.push(path.to_string());
	}
	if let Some(dest) = rename_to.filter(|dest| !dest.trim().is_empty()) {
		out.push(dest.to_string());
	}
}

fn normalize_path_like_input(input: &str) -> String {
	let trimmed = input.trim();
	let stripped = if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() > 1 {
		&trimmed[1..trimmed.len() - 1]
	} else {
		trimmed
	};
	stripped.trim().replace('\\', "/")
}

fn split_top_level_delimited(entry: &str) -> Vec<String> {
	let mut parts = Vec::new();
	let mut brace_depth = 0;
	let mut start = 0;
	let chars: Vec<char> = entry.chars().collect();
	let mut i = 0;
	while i < chars.len() {
		let ch = chars[i];
		if ch == '\\' && i + 1 < chars.len() {
			i += 2;
			continue;
		}
		if ch == '{' {
			brace_depth += 1;
		} else if ch == '}' {
			if brace_depth > 0 {
				brace_depth -= 1;
			}
		} else if brace_depth == 0 && ch == ';' {
			let part: String = chars[start..i].iter().collect();
			let trimmed = normalize_path_like_input(&part);
			if !trimmed.is_empty() {
				parts.push(trimmed);
			}
			start = i + 1;
		}
		i += 1;
	}
	let last: String = chars[start..].iter().collect();
	let trimmed = normalize_path_like_input(&last);
	if !trimmed.is_empty() {
		parts.push(trimmed);
	}
	if parts.is_empty() {
		vec![entry.to_string()]
	} else {
		parts
	}
}

fn has_glob_path_chars(s: &str) -> bool {
	s.contains('*') || s.contains('?') || s.contains('[') || s.contains('{')
}

fn fix_unclosed_braces(mut pattern: String) -> String {
	let mut depth = 0;
	for ch in pattern.chars() {
		if ch == '{' {
			depth += 1;
		} else if ch == '}' && depth > 0 {
			depth -= 1;
		}
	}
	for _ in 0..depth {
		pattern.push('}');
	}
	pattern
}

fn walk_depth_bound(pattern: &str) -> usize {
	if pattern.contains("**") || pattern.contains('{') {
		return usize::MAX;
	}
	pattern
		.split('/')
		.filter(|seg| !seg.is_empty())
		.count()
		.max(1)
}

struct ParsedFindPattern {
	base_path: String,
	glob_pattern: String,
	has_glob: bool,
}

fn parse_find_pattern(pattern: &str) -> ParsedFindPattern {
	let normalized = pattern.replace('\\', "/");
	let segments: Vec<&str> = normalized.split('/').collect();
	let mut first_glob_index = None;
	for (i, segment) in segments.iter().enumerate() {
		if has_glob_path_chars(segment) {
			first_glob_index = Some(i);
			break;
		}
	}

	match first_glob_index {
		None => ParsedFindPattern {
			base_path: normalized,
			glob_pattern: "**/*".to_string(),
			has_glob: false,
		},
		Some(0) => {
			let needs_recursive = !normalized.starts_with("**/");
			let glob_pattern = if needs_recursive {
				format!("**/{normalized}")
			} else {
				normalized
			};
			ParsedFindPattern {
				base_path: ".".to_string(),
				glob_pattern,
				has_glob: true,
			}
		},
		Some(idx) => {
			let raw_base = segments[..idx].join("/");
			let base_path = if raw_base.is_empty() {
				if normalized.starts_with('/') {
					"/".to_string()
				} else {
					".".to_string()
				}
			} else {
				raw_base
			};
			let glob_pattern = segments[idx..].join("/");
			ParsedFindPattern {
				base_path,
				glob_pattern,
				has_glob: true,
			}
		},
	}
}

fn resolve_to_cwd(base_path: &str, cwd: &Path) -> PathBuf {
	if base_path.is_empty() || base_path == "." {
		cwd.to_path_buf()
	} else {
		let p = Path::new(base_path);
		if p.is_absolute() {
			p.to_path_buf()
		} else {
			cwd.join(p)
		}
	}
}
/// Canonical path when it exists, otherwise a lexical cleanup.
fn normalize_path(path: &Path) -> PathBuf {
	path.canonicalize().unwrap_or_else(|_| crate::state::lexical_normalize(path))
}

fn is_root_path(path: &Path) -> bool {
	if path == Path::new("/") {
		return true;
	}
	let norm = normalize_path(path);
	norm == Path::new("/") || (norm.parent().is_none() && norm.is_absolute())
}


fn format_path_relative_to_cwd(path: &Path, cwd: &Path, is_dir: bool) -> String {
	let mut rel = match path.strip_prefix(cwd) {
		Ok(p) => p.to_string_lossy().replace('\\', "/"),
		Err(_) => path.to_string_lossy().replace('\\', "/"),
	};
	if rel.is_empty() {
		rel = ".".to_string();
	}
	if is_dir && !rel.ends_with('/') {
		rel.push('/');
	}
	rel
}

fn extract_raw_paths(args: &Value) -> Vec<String> {

	if let Some(arr) = args.get("path").and_then(Value::as_array) {
		let list: Vec<String> = arr
			.iter()
			.filter_map(Value::as_str)
			.map(|s| s.to_string())
			.collect();
		if !list.is_empty() {
			return list;
		}
	}

	if let Some(path_str) = args.get("path").and_then(Value::as_str) {
		let trimmed = path_str.trim();
		if trimmed.starts_with('[') && trimmed.ends_with(']') {
			if let Ok(parsed) = serde_json::from_str::<Vec<String>>(trimmed) {
				if !parsed.is_empty() {
					return parsed;
				}
			}
		}
		return vec![path_str.to_string()];
	}


	vec![".".to_string()]
}

/// One glob match ranked for the bounded newest-first result heap.
struct RankedGlobEntry {
	path: String,
	mtime: Option<f64>,
}

impl PartialEq for RankedGlobEntry {
	fn eq(&self, other: &Self) -> bool {
		self.cmp(other) == std::cmp::Ordering::Equal
	}
}

impl Eq for RankedGlobEntry {}

impl PartialOrd for RankedGlobEntry {
	fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
		Some(self.cmp(other))
	}
}

impl Ord for RankedGlobEntry {
	fn cmp(&self, other: &Self) -> std::cmp::Ordering {
		// The heap root is the entry evicted first: oldest mtime, then the
		// lexicographically greatest path so ties stay `path` ascending.
		match (self.mtime, other.mtime) {
			(Some(left), Some(right)) => right.total_cmp(&left).then_with(|| self.path.cmp(&other.path)),
			(None, Some(_)) => std::cmp::Ordering::Greater,
			(Some(_), None) => std::cmp::Ordering::Less,
			(None, None) => self.path.cmp(&other.path),
		}
	}
}

/// Keep only the newest `limit` entries regardless of traversal order.
fn push_bounded_glob(
	heap: &mut BinaryHeap<RankedGlobEntry>,
	entry: RankedGlobEntry,
	limit: usize,
) {
	if limit == 0 {
		return;
	}
	if heap.len() < limit {
		heap.push(entry);
	} else if heap.peek().is_some_and(|worst| entry < *worst) {
		heap.pop();
		heap.push(entry);
	}
}

/// Builtin glob matching tool powered by pi-walker.
pub struct GlobTool;

#[async_trait]
impl Tool for GlobTool {
	fn name(&self) -> &str {
		"glob"
	}

	fn description(&self) -> &str {
		"Find files matching a glob pattern"
	}

	fn schema(&self) -> Value {
		serde_json::json!({
			"type": "object",
			"properties": {
				"path": { "type": "string", "description": "glob, file, or directory to search" },
				"hidden": { "type": "boolean", "description": "include hidden files" },
				"gitignore": { "type": "boolean", "description": "respect gitignore" },
				"limit": { "type": "number", "description": "max results" },
				"timeout": { "type": "number", "description": "timeout in seconds; return partial results on expiry" }
			}
		})
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		if ctx.cancellation_token.is_cancelled() {
			return Ok(tool_result("Glob scan cancelled", true));
		}

		if let Some(limit_val) = args.get("limit") {
			if limit_val.is_null() {
				// null defaults to DEFAULT_GLOB_LIMIT
			} else {
				let is_valid_positive = if let Some(v) = limit_val.as_i64() {
					v > 0
				} else if let Some(v) = limit_val.as_f64() {
					v > 0.0 && v.is_finite()
				} else {
					false
				};
				if !is_valid_positive {
					return Ok(tool_result("Limit must be a positive number", true));
				}
			}
		}

		let limit = args
			.get("limit")
			.and_then(Value::as_u64)
			.unwrap_or(DEFAULT_GLOB_LIMIT as u64)
			.clamp(1, MAX_GLOB_LIMIT as u64) as usize;

		let timeout_secs = args
			.get("timeout")
			.and_then(Value::as_f64)
			.filter(|v| v.is_finite() && *v > 0.0);
		let deadline = timeout_secs.map(|secs| {
			std::time::Instant::now() + std::time::Duration::from_secs_f64(secs.min(3600.0))
		});
		let mut timed_out = false;

		let legacy_pattern = args
			.get("pattern")
			.and_then(Value::as_str)
			.filter(|s| !s.is_empty());

		let parsed_targets: Vec<(String, ParsedFindPattern, PathBuf)> = if let Some(pat) = legacy_pattern {
			let search_base = args.get("path").and_then(Value::as_str).unwrap_or(".");
			let base = if search_base.is_empty() { "." } else { search_base };
			let search_path = resolve_to_cwd(base, &ctx.cwd);
			let parsed = ParsedFindPattern {
				base_path: base.to_string(),
				glob_pattern: pat.to_string(),
				has_glob: true,
			};
			vec![(base.to_string(), parsed, search_path)]
		} else {
			let raw_paths = extract_raw_paths(args);
			let mut target_inputs: Vec<(String, bool)> = Vec::new();
			for raw in raw_paths {
				let norm = normalize_path_like_input(&raw);
				if norm.is_empty() {
					target_inputs.push((String::new(), false));
					continue;
				}
				let literal_path = resolve_to_cwd(&norm, &ctx.cwd);
				if literal_path.exists() {
					target_inputs.push((norm, true));
				} else {
					for item in split_top_level_delimited(&norm) {
						let item_exists = resolve_to_cwd(&item, &ctx.cwd).exists();
						target_inputs.push((item, item_exists));
					}
				}
			}

			if target_inputs.is_empty() || target_inputs.iter().any(|(p, _)| p.is_empty()) {
				return Ok(tool_result("`path` must contain non-empty globs or paths", true));
			}

			if target_inputs.iter().any(|(p, _)| p.chars().all(|c| c == '/')) {
				return Ok(tool_result("Searching from root directory '/' is not allowed", true));
			}

			target_inputs
				.into_iter()
				.map(|(pat, is_literal)| {
					if is_literal {
						let search_path = resolve_to_cwd(&pat, &ctx.cwd);
						let parsed = ParsedFindPattern {
							base_path: pat.clone(),
							glob_pattern: "**/*".to_string(),
							has_glob: false,
						};
						(pat, parsed, search_path)
					} else {
						let parsed = parse_find_pattern(&pat);
						let search_path = resolve_to_cwd(&parsed.base_path, &ctx.cwd);
						(pat, parsed, search_path)
					}
				})
				.collect()
		};

		for (_, _, search_path) in &parsed_targets {
			if is_root_path(search_path) {
				return Ok(tool_result("Searching from root directory '/' is not allowed", true));
			}
		}

		let is_single = parsed_targets.len() == 1;
		let mut valid_targets = Vec::new();
		let mut missing_paths = Vec::new();

		if is_single {
			let (pat, parsed, search_path) = parsed_targets.into_iter().next().unwrap();
			if !search_path.exists() {
				return Ok(tool_result(format!("Path not found: {pat}"), true));
			}
			valid_targets.push((pat, parsed, search_path));
		} else {
			for (pat, parsed, search_path) in parsed_targets {
				if search_path.exists() {
					valid_targets.push((pat, parsed, search_path));
				} else {
					missing_paths.push(pat);
				}
			}
			if valid_targets.is_empty() {
				return Ok(tool_result(format!("Path not found: {}", missing_paths.join(", ")), true));
			}
		}

		let include_hidden = args.get("hidden").and_then(Value::as_bool).unwrap_or(true);
		let use_gitignore = args.get("gitignore").and_then(Value::as_bool).unwrap_or(true);

		let mut all_collected: BinaryHeap<RankedGlobEntry> = BinaryHeap::new();
		let mut seen_paths: std::collections::HashSet<String> = std::collections::HashSet::new();
		// Accepted matches counted across targets; the blocking walk bumps this
		// so the async heartbeat can report progress while it is still running.
		let walked_matches = Arc::new(AtomicUsize::new(0));

		for (pat, parsed, search_path) in valid_targets {
			if ctx.cancellation_token.is_cancelled() {
				return Ok(tool_result("Glob scan cancelled", true));
			}
			if approver_protects_path(ctx, &search_path) {
				return Err(protected_path_error(&search_path));
			}

			if search_path.is_file() {
				if !parsed.has_glob {
					let rel = format_path_relative_to_cwd(&search_path, &ctx.cwd, false);
					let mtime = search_path
						.metadata()
						.ok()
						.and_then(|m| m.modified().ok())
						.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
						.map(|d| d.as_secs_f64() * 1000.0);
					if seen_paths.insert(rel.clone()) {
						push_bounded_glob(
							&mut all_collected,
							RankedGlobEntry { path: rel, mtime },
							limit,
						);
					}
					continue;
				} else if is_single {
					return Ok(tool_result(format!("Path is not a directory: {}", search_path.display()), true));
				} else {
					continue;
				}
			}

			if !search_path.is_dir() {
				if is_single {
					return Ok(tool_result(format!("Path is not a directory: {}", search_path.display()), true));
				} else {
					continue;
				}
			}

			let fixed_pattern = fix_unclosed_braces(parsed.glob_pattern.clone());
			let walk_glob = match pi_walker::CompiledWalkGlob::new([&fixed_pattern]) {
				Ok(compiled) => compiled,
				Err(err) => {
					return Ok(tool_result(format!("Invalid glob pattern '{pat}': {err}"), true));
				},
			};

			let mentions_node_modules = parsed.glob_pattern.contains("node_modules");
			let depth_bound = walk_depth_bound(&parsed.glob_pattern);
			let request = pi_walker::WalkRequest::new(&search_path)
				.hidden(include_hidden)
				.gitignore(use_gitignore)
				.skip_git(true)
				.skip_node_modules(!mentions_node_modules)
				.follow_links(pi_walker::FollowLinks::Never)
				.detail(pi_walker::WalkDetail::Full)
				.order(pi_walker::WalkOrder::Path)
				.emit_root(false)
				.depth(1, depth_bound)
				.directory_errors(pi_walker::DirectoryErrorMode::SkipSkippable)
				.empty_recheck(pi_walker::EmptyRecheck::Configured)
				.filter(
					pi_walker::WalkFilter::all()
						.glob(walk_glob)
						.node_modules_unless_mentioned(mentions_node_modules),
				);

			let cwd = ctx.cwd.clone();
			let cancel = ctx.cancellation_token.clone();
			let counter = Arc::clone(&walked_matches);
			let mut taken_collected = std::mem::take(&mut all_collected);
			let mut taken_seen = std::mem::take(&mut seen_paths);
			let approver = ctx.approver.clone();
			let mut walk_handle = tokio::task::spawn_blocking(move || {
				let outcome = request.for_each_entry_with_heartbeat(
					|| {
						if cancel.is_cancelled() {
							Err("Glob scan cancelled".to_string())
						} else if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
							Err("Glob scan timed out".to_string())
						} else {
							Ok(())
						}
					},
					|entry| {
						let is_dir = entry.file_type == pi_walker::FileType::Dir;
						if approver.as_ref().is_some_and(|approver| {
							approver.is_path_protected(&entry.absolute_path)
						}) {
							return Ok(if is_dir {
								pi_walker::WalkDecision::SkipDescend
							} else {
								pi_walker::WalkDecision::Skip
							});
						}
						let rel_path =
							format_path_relative_to_cwd(&*entry.absolute_path, &cwd, is_dir);
						if taken_seen.insert(rel_path.clone()) {
							push_bounded_glob(
								&mut taken_collected,
								RankedGlobEntry { path: rel_path, mtime: entry.mtime },
								limit,
							);
							counter.fetch_add(1, Ordering::Relaxed);
						}
						Ok::<pi_walker::WalkDecision, String>(pi_walker::WalkDecision::Include)
					},
					|_err| Ok::<pi_walker::WalkDecision, String>(pi_walker::WalkDecision::Include),
				);
				(outcome, taken_collected, taken_seen)
			});

			// Drive the heartbeat while the blocking walk runs so progress is
			// visible during long scans, not only after the walk returns.
			let mut progress_tick = tokio::time::interval_at(
				tokio::time::Instant::now() + std::time::Duration::from_millis(200),
				std::time::Duration::from_millis(200),
			);
			let (outcome, returned_collected, returned_seen) = loop {
				tokio::select! {
					joined = &mut walk_handle => break match joined {
						Ok(completed) => completed,
						Err(err) => {
							return Ok(tool_result(format!("Glob scan error: {err}"), true));
						},
					},
					_ = progress_tick.tick() => {
						ctx.report_progress(
							"",
							"glob",
							args,
							serde_json::json!({
								"collected": walked_matches.load(Ordering::Relaxed),
							}),
						)
						.await;
					},
				}
			};
			all_collected = returned_collected;
			seen_paths = returned_seen;
			match outcome {
				Ok(_) => {},
				Err(err) => {
					if deadline.is_some_and(|d| std::time::Instant::now() >= d)
						|| err.to_string().contains("timed out")
					{
						timed_out = true;
						break;
					}
					if ctx.cancellation_token.is_cancelled()
						|| matches!(&err, pi_walker::WalkError::Interrupted(_))
					{
						return Ok(tool_result("Glob scan cancelled", true));
					}
					return Ok(tool_result(format!("Glob scan error: {err}"), true));
				},
			}
		}

		// `RankedGlobEntry` orders newest-first (path ascending on ties), so the
		// heap's ascending order is already the final ranking, and entries were
		// deduplicated before entering the bounded heap.
		let final_paths: Vec<String> = all_collected
			.into_sorted_vec()
			.into_iter()
			.take(limit)
			.map(|entry| entry.path)
			.collect();

		let missing_note = if !missing_paths.is_empty() {
			Some(format!("Skipped missing paths: {}", missing_paths.join(", ")))
		} else {
			None
		};

		if final_paths.is_empty() {
			let mut msg = if timed_out {
				"Glob timed out; no matches collected yet".to_string()
			} else {
				"No files found matching pattern".to_string()
			};
			if let Some(note) = missing_note {
				msg.push('\n');
				msg.push_str(&note);
			}
			return Ok(tool_result(msg, false));
		}

		let base_output = final_paths.join("\n");
		let mut output = if let Some(note) = missing_note {
			format!("{base_output}\n\n{note}")
		} else {
			base_output
		};
		if timed_out {
			if output.is_empty() {
				output = "Glob timed out; no matches collected yet".to_string();
			} else {
				output.push_str("\n\n[glob timeout: returning partial results]");
			}
		}
		Ok(tool_result(output, false))
	}
}

/// Builtin grep text search tool.
pub struct GrepTool;

#[async_trait]
impl Tool for GrepTool {
	fn name(&self) -> &str {
		"grep"
	}

	fn description(&self) -> &str {
		"Search for a regex pattern across regular files"
	}

	fn schema(&self) -> Value {
		serde_json::json!({
			"type": "object",
			"properties": {
				"pattern": { "type": "string", "description": "Regex pattern to search for" },
				"path": { "type": "string", "description": "glob, file, or directory to search" },
				"case": { "type": "boolean", "description": "case-sensitive search" },
				"gitignore": { "type": "boolean", "description": "respect gitignore" },
				"skip": { "type": "number", "description": "matched files to skip before collecting results" },
				"context": { "type": "number", "description": "lines of context before/after each match (-C)" },
				"multiline": { "type": "boolean", "description": "allow patterns to match across lines" },
				"hashline": { "type": "boolean", "description": "prefix each match with a content hashline tag" },
				"limit": { "type": "number", "description": "max matches to return" },
				"timeout": { "type": "number", "description": "timeout in seconds; return partial results on expiry" }
			},
			"required": ["pattern"]
		})
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		if ctx.cancellation_token.is_cancelled() {
			return Ok(tool_result("Grep search cancelled", true));
		}

		let pattern = args
			.get("pattern")
			.and_then(Value::as_str)
			.ok_or_else(|| ToolError::InvalidArguments("missing 'pattern' parameter".to_string()))?;
		if pattern.trim().is_empty() {
			return Ok(tool_result("Pattern must not be empty", true));
		}

		let case_sensitive = args.get("case").and_then(Value::as_bool).unwrap_or(true);
		let ignore_case = !case_sensitive;
		let multiline = args.get("multiline").and_then(Value::as_bool).unwrap_or(false);
		let hashline = args.get("hashline").and_then(Value::as_bool).unwrap_or(false);
		let context_lines = args.get("context").and_then(Value::as_u64).unwrap_or(0).min(20) as usize;
		let match_limit = args
			.get("limit")
			.and_then(Value::as_u64)
			.map(|n| n.clamp(1, MAX_GREP_MATCHES as u64) as usize)
			.unwrap_or(MAX_GREP_MATCHES);
		let timeout_secs = args.get("timeout").and_then(Value::as_f64).filter(|v| v.is_finite() && *v > 0.0);
		let deadline = timeout_secs.map(|secs| {
			std::time::Instant::now() + std::time::Duration::from_secs_f64(secs.min(3600.0))
		});

		let regex = match RegexBuilder::new(pattern)
			.case_insensitive(ignore_case)
			.multi_line(true)
			.dot_matches_new_line(multiline)
			.build()
		{
			Ok(regex) => regex,
			Err(err) => {
				return Ok(tool_result(format!("Invalid regex pattern '{pattern}': {err}"), true));
			},
		};

let skip = if let Some(skip_val) = args.get("skip") {
			if skip_val.is_null() {
				0
			} else if let Some(n) = skip_val.as_i64() {
				if n < 0 {
					return Ok(tool_result("Skip must be a non-negative number", true));
				}
				n as usize
			} else if let Some(f) = skip_val.as_f64() {
				if f < 0.0 || !f.is_finite() {
					return Ok(tool_result("Skip must be a non-negative number", true));
				}
				f as usize
			} else {
				return Ok(tool_result("Skip must be a non-negative number", true));
			}
		} else {
			0
		};

		let use_gitignore = args.get("gitignore").and_then(Value::as_bool).unwrap_or(true);

		let raw_paths = extract_raw_paths(args);
		let mut target_inputs: Vec<(String, bool)> = Vec::new();
		for raw in raw_paths {
			let norm = normalize_path_like_input(&raw);
			if norm.is_empty() {
				target_inputs.push((String::new(), false));
				continue;
			}
			let literal_path = resolve_to_cwd(&norm, &ctx.cwd);
			if literal_path.exists() {
				target_inputs.push((norm, true));
			} else {
				for item in split_top_level_delimited(&norm) {
					let item_exists = resolve_to_cwd(&item, &ctx.cwd).exists();
					target_inputs.push((item, item_exists));
				}
			}
		}

		if target_inputs.is_empty() || target_inputs.iter().any(|(p, _)| p.is_empty()) {
			return Ok(tool_result("`path` must contain non-empty globs or paths", true));
		}

		if target_inputs.iter().any(|(p, _)| !p.is_empty() && p.chars().all(|c| c == '/')) {
			return Ok(tool_result("Searching from root directory '/' is not allowed", true));
		}

		let is_single = target_inputs.len() == 1;
		let parsed_targets: Vec<(String, ParsedFindPattern, PathBuf)> = target_inputs
			.into_iter()
			.map(|(pat, is_literal)| {
				if is_literal {
					let search_path = resolve_to_cwd(&pat, &ctx.cwd);
					let parsed = ParsedFindPattern {
						base_path: pat.clone(),
						glob_pattern: "**/*".to_string(),
						has_glob: false,
					};
					(pat, parsed, search_path)
				} else {
					let parsed = parse_find_pattern(&pat);
					let search_path = resolve_to_cwd(&parsed.base_path, &ctx.cwd);
					(pat, parsed, search_path)
				}
			})
			.collect();

		for (_, _, search_path) in &parsed_targets {
			if is_root_path(search_path) {
				return Ok(tool_result("Searching from root directory '/' is not allowed", true));
			}
		}

		let mut valid_targets = Vec::new();
		let mut missing_paths = Vec::new();

		if is_single {
			let (pat, parsed, search_path) = parsed_targets.into_iter().next().unwrap();
			if !search_path.exists() {
				return Ok(tool_result(format!("Path not found: {pat}"), true));
			}
			valid_targets.push((pat, parsed, search_path));
		} else {
			for (pat, parsed, search_path) in parsed_targets {
				if search_path.exists() {
					valid_targets.push((pat, parsed, search_path));
				} else {
					missing_paths.push(pat);
				}
			}
			if valid_targets.is_empty() {
				return Ok(tool_result(format!("Path not found: {}", missing_paths.join(", ")), true));
			}
		}

		let is_single_file =
			valid_targets.len() == 1 && !valid_targets[0].1.has_glob && valid_targets[0].2.is_file();
		let can_paginate = !is_single_file;

		let mut limit_reached = false;
		let mut candidates: Vec<PathBuf> = Vec::new();
		let mut seen_candidates = std::collections::HashSet::new();

		for (pat, parsed, search_path) in &valid_targets {
			if ctx.cancellation_token.is_cancelled() {
				return Ok(tool_result("Grep search cancelled", true));
			}
			if approver_protects_path(ctx, search_path) {
				return Err(protected_path_error(search_path));
			}
			if search_path.is_file() {
				if !parsed.has_glob {
					let abs = search_path.clone();
					let norm = normalize_path(&abs);
					if !seen_candidates.contains(&norm) {
						if candidates.len() < MAX_GREP_FILES {
							seen_candidates.insert(norm);
							candidates.push(abs);
						} else {
							limit_reached = true;
							break;
						}
					}
				} else if is_single {
					return Ok(tool_result(format!("Path is not a directory: {}", search_path.display()), true));
				}
			} else if search_path.is_dir() {
				let heartbeat = || {
					if ctx.cancellation_token.is_cancelled() {
						Err("Grep search cancelled".to_string())
					} else {
						Ok(())
					}
				};

				let mut filter = pi_walker::WalkFilter::files_only();
				if parsed.has_glob {
					let fixed_pattern = fix_unclosed_braces(parsed.glob_pattern.clone());
					let walk_glob = match pi_walker::CompiledWalkGlob::new([&fixed_pattern]) {
						Ok(compiled) => compiled,
						Err(err) => {
							return Ok(tool_result(format!("Invalid glob pattern '{pat}': {err}"), true));
						},
					};
					let mentions_node_modules = parsed.glob_pattern.contains("node_modules");
					filter = filter
						.glob(walk_glob)
						.node_modules_unless_mentioned(mentions_node_modules);
				}

				let approver = ctx.approver.clone();
				let request = pi_walker::WalkRequest::new(search_path.clone())
					.hidden(true)
					.gitignore(use_gitignore)
					.skip_git(true)
					.follow_links(pi_walker::FollowLinks::Never)
					.order(pi_walker::WalkOrder::Path)
					.filter(filter);

				let mut has_unseen = false;
				let walk_res = request.for_each_entry_with_heartbeat(
					heartbeat,
					|meta| {
						let protected = approver
							.as_ref()
							.is_some_and(|approver| approver.is_path_protected(&meta.absolute_path));
						if protected {
							return Ok(if meta.file_type == pi_walker::FileType::Dir {
								pi_walker::WalkDecision::SkipDescend
							} else {
								pi_walker::WalkDecision::Skip
							});
						}
						if meta.file_type == pi_walker::FileType::File
						{
							let abs = meta.absolute_path.into_owned();
							let norm = normalize_path(&abs);
							if !seen_candidates.contains(&norm) {
								if candidates.len() < MAX_GREP_FILES {
									seen_candidates.insert(norm);
									candidates.push(abs);
								} else {
									has_unseen = true;
									return Ok(pi_walker::WalkDecision::Stop);
								}
							}
						}
						Ok(pi_walker::WalkDecision::Include)
					},
					|_| Ok(pi_walker::WalkDecision::Include),
				);

				match walk_res {
					Ok(_) => {
						if has_unseen {
							limit_reached = true;
							break;
						}
					},
					Err(err) => {
						if ctx.cancellation_token.is_cancelled()
							|| matches!(&err, pi_walker::WalkError::Interrupted(_))
						{
							return Ok(tool_result("Grep search cancelled", true));
						}
						return Ok(tool_result(format!("Walk error: {err}"), true));
					},
				}
			}
		}

		candidates.sort();

		let mut sink = BoundedText::new(MAX_GREP_OUTPUT_BYTES);
		let mut matches = 0usize;
		let mut skipped = 0usize;
		let mut oversized_prefix = 0usize;
		let mut total_matching_files = 0usize;
		let mut timed_out = false;

		for path in candidates {
			if ctx.cancellation_token.is_cancelled() {
				return Ok(tool_result("Grep search cancelled", true));
			}
			if approver_protects_path(ctx, &path) {
				skipped += 1;
				continue;
			}
			if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
				timed_out = true;
				break;
			}
			if matches >= match_limit {
				break;
			}
			let Ok((bytes, size)) = read_capped(&path, MAX_GREP_FILE_BYTES).await else {
				skipped += 1;
				continue;
			};
			if size > MAX_GREP_FILE_BYTES as u64 {
				oversized_prefix += 1;
			}
			let file_text = String::from_utf8_lossy(&bytes);
			let normalized = normalize_path(&path);
			let display = format_path_relative_to_cwd(&normalized, &ctx.cwd, false);
			let tag = if hashline {
				Some(hashline::hash::compute_file_hash(&file_text))
			} else {
				None
			};
			let is_skipping_file = can_paginate && total_matching_files < skip;
			let mut file_matched = false;
			let mut file_matches = Vec::new();
			let lines: Vec<&str> = file_text.lines().collect();

			if multiline {
				for mat in regex.find_iter(&file_text) {
					file_matched = true;
					if is_skipping_file { break; }
					let line_no = file_text[..mat.start()].bytes().filter(|b| *b == b'\n').count() + 1;
					let mut snippet = mat.as_str().replace('\n', "\\n");
					if snippet.chars().count() > MAX_GREP_LINE_CHARS {
						snippet = snippet[..floor_char_boundary(&snippet, MAX_GREP_LINE_CHARS)].to_string();
					}
					let prefix = tag.as_ref().map(|t| format!("[{display}#{t}] ")).unwrap_or_default();
					file_matches.push(format!("{prefix}{display}:{line_no}: {snippet}\n"));
					if matches + file_matches.len() >= match_limit { break; }
				}
			} else {
				for (number, line) in lines.iter().enumerate() {
					if ctx.cancellation_token.is_cancelled() {
						return Ok(tool_result("Grep search cancelled", true));
					}
					if !regex.is_match(line) { continue; }
					file_matched = true;
					if is_skipping_file { break; }
					let start = number.saturating_sub(context_lines);
					let end = (number + context_lines + 1).min(lines.len());
					for ctx_idx in start..end {
						let mut line_str = lines[ctx_idx].trim();
						if line_str.chars().count() > MAX_GREP_LINE_CHARS {
							line_str = &line_str[..floor_char_boundary(line_str, MAX_GREP_LINE_CHARS)];
						}
						let marker = if ctx_idx == number { ':' } else { '-' };
						let prefix = tag.as_ref().map(|t| format!("[{display}#{t}] ")).unwrap_or_default();
						file_matches.push(format!("{prefix}{display}:{}{marker} {line_str}\n", ctx_idx + 1));
					}
					if matches + file_matches.len() >= match_limit { break; }
				}
			}

			if file_matched {
				total_matching_files += 1;
				if !is_skipping_file {
					for m in file_matches {
						if matches >= match_limit { break; }
						sink.push(&m);
						matches += 1;
					}
					if matches >= match_limit { break; }
				}
			}
		}

		let missing_note = if !missing_paths.is_empty() {
			Some(format!("Skipped missing paths: {}", missing_paths.join(", ")))
		} else {
			None
		};

		let skip_past_end =
			can_paginate && skip > 0 && total_matching_files > 0 && skip >= total_matching_files;

		if matches == 0 {
			let base_msg = if limit_reached {
				format!(
					"Search limit reached ({MAX_GREP_FILES} files scanned); scan truncated, more matching files may exist beyond this window"
				)
			} else if skip_past_end {
				format!("No more results ({total_matching_files} files total; skip={skip} is past the end)")
			} else {
				"No matches found".to_string()
			};
			let mut msg = skip_note(&base_msg, skipped);
			if oversized_prefix > 0 {
				msg.push('\n');
				msg.push_str(&format!(
					"[searched first 4 MiB of oversized file; {oversized_prefix} file(s)]"
				));
			}
			if timed_out {
				msg.push('\n');
				msg.push_str("[grep timeout: returning partial results]");
			}
			if let Some(note) = missing_note {
				msg.push('\n');
				msg.push_str(&note);
			}
			return Ok(tool_result(msg, false));
		}

		if skipped > 0 {
			sink.push(&format!("[{skipped} file(s) skipped: unreadable]\n"));
		}
		if oversized_prefix > 0 {
			sink.push(&format!(
				"[searched first 4 MiB of oversized file; {oversized_prefix} file(s)]\n"
			));
		}
		if limit_reached {
			sink.push(&format!("[Search limit reached: {MAX_GREP_FILES} files scanned; scan truncated]\n"));
		}
		if timed_out {
			sink.push("[grep timeout: returning partial results]\n");
		}
		if let Some(note) = missing_note {
			sink.push(&format!("\n{note}"));
		}

		Ok(tool_result(sink.finish(), false))
	}
}

/// The hashline sink seam: one concrete store satisfies the read-side trait.
impl ReadSnapshotSink for hashline::NativeSnapshotSink {
	fn record_file(&self, absolute_path: &Path, full_text: &str, raw: Arc<[u8]>) -> Option<String> {
		hashline::NativeSnapshotSink::record_file(self, absolute_path, full_text, raw)
	}

	fn record_seen_lines(&self, absolute_path: &Path, tag: &str, lines: &[u32]) {
		hashline::NativeSnapshotSink::record_seen_lines(self, absolute_path, tag, lines);
	}

	fn header(&self, absolute_path: &Path, tag: &str, cwd: &Path) -> String {
		hashline::NativeSnapshotSink::header(self, absolute_path, tag, cwd)
	}
}

/// Tools registered by default.
pub fn builtin_tools() -> Vec<Arc<dyn Tool>> {
	// One snapshot store per registry; `read` mint tags here and `edit`
	// validates against them.
	let snapshots = Arc::new(hashline::SnapshotStore::new());
	let sink = Arc::new(hashline::NativeSnapshotSink::new(snapshots.clone()));
	let pending = Arc::new(pending::PendingStore::new());
	// Config-free default: hashline, `edit` mounted, no plain line numbers.
	let display = edit_variants::default_session_tools(true).display;
	vec![
		Arc::new(BashTool::new()),
		Arc::new(ReadTool::with_snapshot_sink(sink.clone()).with_display_inputs(display)),
		Arc::new(
			WriteTool::with_pending(Arc::clone(&pending))
				.with_snapshots(Some(Arc::clone(&snapshots))),
		),
		Arc::new(EditTool::new(Arc::clone(&snapshots)).with_pending(Arc::clone(&pending))),
		Arc::new(GlobTool),
		Arc::new(GrepTool),
		Arc::new(AstGrepTool::with_snapshot_sink(sink).with_display_inputs(display)),
		Arc::new(AstEditTool::with_display_inputs(
			snapshots,
			pending,
			display,
		)),
		Arc::new(TodoTool::new()),
	]
}

#[cfg(test)]
mod internal_url_write_tests {
	use std::sync::{
		Arc,
		atomic::{AtomicUsize, Ordering},
	};

	use serde_json::json;

	use super::*;
	use crate::state::AgentContext;

	struct CountingHandler {
		writable: bool,
		writes:   AtomicUsize,
	}

	#[async_trait::async_trait]
	impl internal_urls::ProtocolHandler for CountingHandler {
		fn scheme(&self) -> &str {
			"notes"
		}

		fn writable(&self) -> bool {
			self.writable
		}

		async fn resolve(
			&self,
			_url: &internal_urls::InternalUrl,
			_context: &internal_urls::ResolveContext,
		) -> Result<internal_urls::InternalResource, String> {
			Err("read is served by the read tool in this test".to_string())
		}

		async fn write(
			&self,
			_url: &internal_urls::InternalUrl,
			_content: &str,
			_context: &internal_urls::WriteContext,
		) -> Result<(), String> {
			self.writes.fetch_add(1, Ordering::SeqCst);
			Ok(())
		}
	}

	fn temp_cwd(label: &str) -> std::path::PathBuf {
		let path = std::env::temp_dir().join(format!(
			"omp-write-uri-{label}-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&path).expect("temp cwd");
		path
	}

	#[tokio::test]
	async fn unknown_scheme_write_is_not_a_file() {
		let cwd = temp_cwd("unknown");
		let tool = WriteTool::new();
		let result = tool
			.execute(
				&json!({ "path": "notes://a", "content": "x" }),
				&AgentContext::new(cwd.clone()),
			)
			.await
			.expect("write executes");
		assert!(result.is_error);
		assert_eq!(result.content, "Unknown protocol: notes://\nSupported: none");
		assert!(!cwd.join("notes:").exists(), "no directory may be created");
	}

	#[tokio::test]
	async fn read_only_scheme_rejects_without_reaching_the_handler() {
		let cwd = temp_cwd("readonly");
		let router = Arc::new(InternalUrlRouter::new());
		let read_only = Arc::new(CountingHandler {
			writable: false,
			writes:   AtomicUsize::new(0),
		});
		router.register(read_only.clone()).expect("register");
		let tool = WriteTool::new()
			.with_internal_urls(Arc::clone(&router), Arc::new(UrlScope::default()));
		let result = tool
			.execute(
				&json!({ "path": "notes://a", "content": "x" }),
				&AgentContext::new(cwd.clone()),
			)
			.await
			.expect("write executes");
		assert!(result.is_error);
		assert_eq!(
			result.content,
			"notes:// URLs are read-only for write; use the protocol-specific tool for mutations."
		);
		assert_eq!(read_only.writes.load(Ordering::SeqCst), 0);

		let writable = Arc::new(CountingHandler {
			writable: true,
			writes:   AtomicUsize::new(0),
		});
		router.register(writable.clone()).expect("register");
		let result = tool
			.execute(
				&json!({ "path": "notes://a", "content": "x" }),
				&AgentContext::new(cwd.clone()),
			)
			.await
			.expect("write executes");
		assert!(!result.is_error, "{}", result.content);
		assert_eq!(result.content, "Successfully wrote 1 bytes to notes://a");
		assert_eq!(writable.writes.load(Ordering::SeqCst), 1);
	}
}

#[cfg(test)]
mod plan_mode_tool_tests {
	use std::sync::{Arc, Mutex};

	use serde_json::json;

	use super::*;
	use crate::state::{AgentContext, PlanModeGuard, PlanWriteOp, PlanWriteTarget, ProposeHandler};

	const READ_ONLY: &str =
		"Plan mode: the working tree is read-only. Write your plan to a local://<slug>-plan.md file instead.";

	/// Mirrors the host classification: only `local:` artifacts pass.
	struct SandboxGuard {
		root: PathBuf,
	}

	impl PlanModeGuard for SandboxGuard {
		fn write_error(&self, _tool_name: &str, targets: &[PlanWriteTarget<'_>]) -> Option<String> {
			if targets.is_empty() {
				return Some(READ_ONLY.to_string());
			}
			for target in targets {
				match target.op {
					PlanWriteOp::Delete => {
						return Some("Plan mode: deleting files is not allowed.".to_string());
					},
					PlanWriteOp::Rename => {
						return Some("Plan mode: renaming files is not allowed.".to_string());
					},
					PlanWriteOp::DeferredApply => return Some(READ_ONLY.to_string()),
					PlanWriteOp::Create | PlanWriteOp::Update => {
						if local_artifact_relative(target.path).is_none() {
							return Some(READ_ONLY.to_string());
						}
					},
				}
			}
			None
		}

		fn artifact_root(&self) -> Option<PathBuf> {
			Some(self.root.clone())
		}
	}

	fn guard(root: &Path) -> Arc<dyn PlanModeGuard> {
		Arc::new(SandboxGuard { root: root.to_path_buf() })
	}

	#[derive(Default)]
	struct EchoPropose {
		seen: Mutex<Vec<String>>,
	}

	#[async_trait]
	impl ProposeHandler for EchoPropose {
		async fn propose(
			&self,
			body: &str,
			_ctx: &AgentContext,
		) -> Result<ToolResult, ToolError> {
			self
				.seen
				.lock()
				.unwrap_or_else(|poison| poison.into_inner())
				.push(body.to_string());
			Ok(tool_result("proposed", false))
		}
	}

	#[derive(Default)]
	struct DeclaredAction {
		targets: Vec<String>,
	}

	#[async_trait]
	impl PendingAction for DeclaredAction {
		fn label(&self) -> &str {
			"declared rewrite"
		}

		fn source_tool(&self) -> &str {
			"ast_edit"
		}

		fn targets(&self) -> Vec<String> {
			self.targets.clone()
		}

		async fn apply(&self, _ctx: &AgentContext, _reason: &str) -> Result<ToolResult, ToolError> {
			Ok(tool_result("applied", false))
		}
	}

	fn temp_cwd(label: &str) -> PathBuf {
		let nanos = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.expect("clock")
			.as_nanos();
		let path = std::env::temp_dir().join(format!("omp-plan-{label}-{nanos}"));
		std::fs::create_dir_all(&path).expect("mkdir");
		path
	}

	#[tokio::test]
	async fn write_blocks_working_tree_but_allows_plan_targets() {
		let cwd = temp_cwd("write");
		let artifacts = cwd.join("artifacts");
		std::fs::create_dir_all(&artifacts).expect("artifact root");
		let ctx = AgentContext::new(cwd.clone()).with_plan(Some(guard(&artifacts)));
		let tool = WriteTool::with_pending(Arc::new(PendingStore::new()));

		let blocked = tool
			.execute(&json!({ "path": "src/main.rs", "content": "x" }), &ctx)
			.await
			.expect_err("working tree blocked");
		assert_eq!(blocked.to_string(), READ_ONLY);
		assert!(!cwd.join("src/main.rs").exists());

		let local = tool
			.execute(&json!({ "path": "local://demo-plan.md", "content": "# Plan\n" }), &ctx)
			.await
			.expect("local write");
		assert!(!local.is_error, "{}", local.content);
		assert_eq!(
			std::fs::read_to_string(artifacts.join("demo-plan.md")).expect("plan file"),
			"# Plan\n"
		);
	}

	#[tokio::test]
	async fn artifact_write_never_follows_symlinks() {
		let cwd = temp_cwd("symlink");
		let artifacts = cwd.join("artifacts");
		let outside = cwd.join("outside");
		std::fs::create_dir_all(&artifacts).expect("mkdir");
		std::fs::create_dir_all(&outside).expect("mkdir");
		let outside_file = outside.join("target.md");
		std::fs::write(&outside_file, "untouched").expect("seed");
		std::os::unix::fs::symlink(&outside_file, artifacts.join("leaf.md")).expect("leaf link");
		std::os::unix::fs::symlink(&outside, artifacts.join("dir")).expect("dir link");

		let leaf = write_artifact(&artifacts, "leaf.md", b"pwn", &CancellationToken::new())
			.await
			.expect_err("leaf symlink rejected");
		assert!(leaf.to_string().contains("symlink"), "{leaf}");
		assert_eq!(std::fs::read_to_string(&outside_file).expect("outside"), "untouched");

		let nested = write_artifact(&artifacts, "dir/new/sub/plan.md", b"pwn", &CancellationToken::new())
			.await
			.expect_err("intermediate symlink rejected");
		assert!(!nested.to_string().is_empty());
		assert!(!outside.join("new").exists(), "no directory created outside the root");

		// Contained reader and writer both reject `..` before touching disk.
		assert!(read_local_artifact(&artifacts, "../outside/target.md").is_err());
		assert!(write_artifact(&artifacts, "../outside/new.md", b"pwn", &CancellationToken::new())
			.await
			.is_err());
		assert!(read_local_artifact(&artifacts, "leaf.md").is_err(), "leaf symlink read rejected");
		assert!(!outside.join("new.md").exists());
	}

	#[test]
	fn local_artifact_reader_rejects_capped_and_truncated_files() {
		let cwd = temp_cwd("artifact-truncate");
		let artifacts = cwd.join("artifacts");
		std::fs::create_dir_all(&artifacts).expect("artifact root");
		std::fs::write(artifacts.join("ok.md"), "ok").expect("small artifact");
		assert_eq!(
			read_local_artifact(&artifacts, "ok.md").expect("full read"),
			"ok"
		);

		let limit = hashline::snapshot::SNAPSHOT_MAX_BYTES as u64;
		// Exactly the cap+sentinel: the length is ambiguous between a full file
		// and a capped read, so approval must reject it.
		let capped = artifacts.join("capped.md");
		std::fs::File::create(&capped)
			.expect("capped")
			.set_len(limit + 1)
			.expect("capped size");
		let error = read_local_artifact(&artifacts, "capped.md").expect_err("cap sentinel");
		assert!(error.is_truncated(), "{error}");
		assert!(error.to_string().contains("refusing to return a truncated read"), "{error}");

		// Original metadata size beyond the bytes returned (and beyond the cap):
		// this is the actual truncated-prefix case.
		let truncated = artifacts.join("truncated.md");
		std::fs::File::create(&truncated)
			.expect("truncated")
			.set_len(limit + 2)
			.expect("truncated size");
		let error = read_local_artifact(&artifacts, "truncated.md").expect_err("truncated");
		assert!(error.is_truncated(), "{error}");
		let _ = std::fs::remove_dir_all(cwd);
	}

	#[tokio::test]
	async fn edit_blocks_working_tree_and_classifies_parsed_targets() {
		let cwd = temp_cwd("edit");
		let artifacts = cwd.join("artifacts");
		let store = Arc::new(hashline::SnapshotStore::new());
		let edit = EditTool::new(Arc::clone(&store));

		// No guard: the working-tree call proceeds to tag validation.
		let unguarded = AgentContext::new(cwd.clone());
		assert!(edit
			.execute(&json!({ "input": "[a.txt#ABCD]\nPUT 1: x" }), &unguarded)
			.await
			.is_ok());

		let ctx = AgentContext::new(cwd.clone()).with_plan(Some(guard(&artifacts)));
		let blocked = edit
			.execute(&json!({ "input": "[a.txt#ABCD]\nPUT 1: x" }), &ctx)
			.await
			.expect_err("working tree blocked");
		assert_eq!(blocked.to_string(), READ_ONLY);

		// Spoof: an unused local `path` cannot authorize a working-tree section.
		let spoof = edit
			.execute(
				&json!({ "path": "local://safe.md", "input": "[src/file.rs#ABCD]\nPUT 1: x" }),
				&ctx,
			)
			.await
			.expect_err("spoofed path ignored");
		assert_eq!(spoof.to_string(), READ_ONLY);

		// Rename/delete sections are rejected even for artifacts.
		let rename = edit
			.execute(&json!({ "input": "[local://demo-plan.md#ABCD]\nMV other.md" }), &ctx)
			.await
			.expect_err("rename rejected");
		assert!(rename.to_string().contains("renaming files"));
	}

	#[tokio::test]
	async fn local_hashline_edit_updates_the_artifact() {
		let cwd = temp_cwd("local-edit");
		let artifacts = cwd.join("artifacts");
		std::fs::create_dir_all(&artifacts).expect("artifact root");
		let store = Arc::new(hashline::SnapshotStore::new());
		write_artifact(&artifacts, "demo-plan.md", b"# Plan\nstep one\n", &CancellationToken::new())
			.await
			.expect("seed artifact");
		let path = artifacts.join("demo-plan.md");
		let key = hashline::snapshot::canonical_key(&path);
		let tag = store.record(&key, "# Plan\nstep one\n", None).expect("tag");

		let ctx = AgentContext::new(cwd).with_plan(Some(guard(&artifacts)));
		let edit = EditTool::new(Arc::clone(&store));
		let result = edit
			.execute(
				&json!({ "input": format!("[local://demo-plan.md#{tag}]\nPUT 2.=2:\n+step two") }),
				&ctx,
			)
			.await
			.expect("local edit");
		assert!(!result.is_error, "{}", result.content);
		assert!(std::fs::read_to_string(&path)
			.expect("artifact")
			.contains("step two"));
	}

	#[tokio::test]
	async fn apply_patch_spoof_is_rejected() {
		let cwd = temp_cwd("apply");
		let artifacts = cwd.join("artifacts");
		let ctx = AgentContext::new(cwd).with_plan(Some(guard(&artifacts)));
		let edit = EditTool::with_mode(
			Arc::new(hashline::SnapshotStore::new()),
			hashline::edit::EditToolOptions::default(),
			edit_variants::EditMode::ApplyPatch,
		);
		let blocked = edit
			.execute(
				&json!({
					"path": "local://safe.md",
					"input": "*** Begin Patch\n*** Add File: src/new.rs\n+x\n*** End Patch"
				}),
				&ctx,
			)
			.await
			.expect_err("spoofed envelope rejected");
		assert_eq!(blocked.to_string(), READ_ONLY);
	}

	#[tokio::test]
	async fn patch_delete_and_rename_keep_their_operations() {
		let cwd = temp_cwd("patch");
		let artifacts = cwd.join("artifacts");
		let ctx = AgentContext::new(cwd).with_plan(Some(guard(&artifacts)));
		let edit = EditTool::with_mode(
			Arc::new(hashline::SnapshotStore::new()),
			hashline::edit::EditToolOptions::default(),
			edit_variants::EditMode::Patch,
		);
		let delete = edit
			.execute(
				&json!({ "path": "src/a.rs", "edits": [{ "op": "delete" }] }),
				&ctx,
			)
			.await
			.expect_err("delete rejected");
		assert!(delete.to_string().contains("deleting files"));
		let rename = edit
			.execute(
				&json!({
					"path": "src/a.rs",
					"edits": [{ "op": "update", "rename": "src/b.rs" }]
				}),
				&ctx,
			)
			.await
			.expect_err("rename rejected");
		assert!(rename.to_string().contains("renaming files"));
	}

	#[tokio::test]
	async fn absolute_artifact_paths_are_rejected() {
		let cwd = temp_cwd("absolute");
		let artifacts = cwd.join("artifacts");
		let ctx = AgentContext::new(cwd.clone()).with_plan(Some(guard(&artifacts)));
		let write = WriteTool::with_pending(Arc::new(PendingStore::new()));
		let escape = artifacts.join("../outside.txt").display().to_string();
		let blocked = write
			.execute(&json!({ "path": escape, "content": "pwn" }), &ctx)
			.await
			.expect_err("absolute escape rejected");
		assert_eq!(blocked.to_string(), READ_ONLY);
		assert!(!cwd.join("outside.txt").exists());
		let inside = artifacts.join("plan.md").display().to_string();
		assert!(write
			.execute(&json!({ "path": inside, "content": "pwn" }), &ctx)
			.await
			.is_err(), "authored absolutes are never trusted");
	}

	#[tokio::test]
	async fn ast_edit_spoof_and_deferred_apply_are_rejected() {
		let cwd = temp_cwd("ast");
		let artifacts = cwd.join("artifacts");
		let ctx = AgentContext::new(cwd).with_plan(Some(guard(&artifacts)));
		let tool = AstEditTool::new(
			Arc::new(hashline::SnapshotStore::new()),
			Arc::new(PendingStore::new()),
		);
		let blocked = tool
			.execute(
				&json!({ "path": "local://safe.md", "ops": [{ "pat": "a", "out": "b" }], "paths": ["x.ts"] }),
				&ctx,
			)
			.await
			.expect_err("spoofed paths rejected");
		assert_eq!(blocked.to_string(), READ_ONLY);

		let pending = Arc::new(PendingStore::new());
		pending.register(Arc::new(DeclaredAction {
			targets: vec!["src/file.rs".to_string()],
		}));
		let write = WriteTool::with_pending(Arc::clone(&pending));
		let deferred = write
			.execute(&json!({ "path": "xd://resolve", "content": "apply" }), &ctx)
			.await
			.expect_err("deferred apply refused");
		assert_eq!(deferred.to_string(), READ_ONLY);
		assert!(pending.peek_head().is_some(), "entry survives a refused resolve");
		let rejected = write
			.execute(&json!({ "path": "xd://reject", "content": "discard" }), &ctx)
			.await
			.expect("reject stays available");
		assert!(!rejected.is_error);
		assert!(pending.peek_head().is_none());
	}

	#[tokio::test]
	async fn propose_dispatches_to_the_handler_or_fails_closed() {
		let cwd = temp_cwd("propose");
		let ctx = AgentContext::new(cwd.clone());

		let bare = WriteTool::with_pending(Arc::new(PendingStore::new()));
		let error = bare
			.execute(&json!({ "path": "xd://propose", "content": "my-plan" }), &ctx)
			.await
			.expect_err("no handler mounted");
		assert!(error.to_string().contains("No plan is awaiting approval"), "{error}");

		let handler = Arc::new(EchoPropose::default());
		let tool = WriteTool::with_pending(Arc::new(PendingStore::new()))
			.with_propose(Some(handler.clone()));
		let result = tool
			.execute(
				&json!({ "path": "xd://propose", "content": "my-plan" }),
				&ctx,
			)
			.await
			.expect("handler dispatch");
		assert_eq!(result.content, "proposed");
		assert_eq!(
			handler
				.seen
				.lock()
				.unwrap_or_else(|poison| poison.into_inner())
				.as_slice(),
			["my-plan".to_string()]
		);
		assert!(std::fs::read_dir(&cwd).expect("read dir").next().is_none());
	}

	const CONFLICTED: &str =
		"top\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature\nbottom\n";

	fn register_conflicts(ctx: &AgentContext, path: &Path) -> Vec<u64> {
		let text = std::fs::read_to_string(path).expect("seed");
		let display = path
			.file_name()
			.and_then(|name| name.to_str())
			.unwrap_or("f.txt")
			.to_string();
		let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
		crate::tools::conflict::scan_conflict_lines(&lines, 1)
			.into_iter()
			.map(|block| ctx.conflicts.register(path, display.clone(), block, true).id)
			.collect()
	}

	#[tokio::test]
	async fn conflict_write_resolves_by_content_after_line_shift() {
		let cwd = temp_cwd("conflict-shift");
		let file = cwd.join("f.txt");
		std::fs::write(&file, CONFLICTED).expect("seed");
		let ctx = AgentContext::new(cwd.clone());
		assert_eq!(register_conflicts(&ctx, &file), vec![1]);

		// Out-of-band prepend: recorded line numbers are stale, content is not.
		std::fs::write(&file, format!("header\n{CONFLICTED}")).expect("shift");
		let pending = Arc::new(PendingStore::new());
		let tool = WriteTool::with_pending(Arc::clone(&pending));
		let result = tool
			.execute(&json!({ "path": "conflict://1", "content": "@ours" }), &ctx)
			.await
			.expect("resolve");
		assert!(!result.is_error, "{}", result.content);
		assert!(result.content.contains("Staged resolution for conflict #1"), "{}", result.content);
		let resolved = pending.resolve(&ctx, "apply").await.expect("apply");
		assert!(!resolved.is_error, "{}", resolved.content);
		assert_eq!(
			std::fs::read_to_string(&file).expect("file"),
			"header\ntop\nours\nbottom\n"
		);
		assert!(ctx.conflicts.get(1).is_none(), "resolved id is dropped");
	}

	#[tokio::test]
	async fn conflict_write_refuses_altered_block() {
		let cwd = temp_cwd("conflict-stale");
		let file = cwd.join("f.txt");
		std::fs::write(&file, CONFLICTED).expect("seed");
		let ctx = AgentContext::new(cwd.clone());
		register_conflicts(&ctx, &file);
		let altered = "top\n<<<<<<< HEAD\nCHANGED\n=======\ntheirs\n>>>>>>> feature\nbottom\n";
		std::fs::write(&file, altered).expect("alter");

		let tool = WriteTool::with_pending(Arc::new(PendingStore::new()));
		let error = tool
			.execute(&json!({ "path": "conflict://1", "content": "@ours" }), &ctx)
			.await
			.expect_err("stale block refused");
		assert!(error.to_string().contains("no longer present"), "{error}");
		assert_eq!(std::fs::read_to_string(&file).expect("untouched"), altered);
		assert!(ctx.conflicts.get(1).is_some(), "id survives a refused write");
	}

	#[tokio::test]
	async fn bulk_resolution_is_all_or_nothing_per_file() {
		let cwd = temp_cwd("conflict-bulk");
		let good = cwd.join("good.txt");
		let bad = cwd.join("bad.txt");
		std::fs::write(&good, CONFLICTED).expect("good");
		let two_blocks = "top\n<<<<<<< HEAD\nours1\n=======\ntheirs1\n>>>>>>> feature\nmid\n<<<<<<< HEAD\nours2\n=======\ntheirs2\n>>>>>>> feature\n";
		std::fs::write(&bad, two_blocks).expect("bad");
		let ctx = AgentContext::new(cwd.clone());
		let good_ids = register_conflicts(&ctx, &good);
		let bad_ids = register_conflicts(&ctx, &bad);
		assert_eq!(bad_ids.len(), 2);

		// Corrupt one block in `bad`: that file must stay fully untouched.
		let corrupted = "top\n<<<<<<< HEAD\nCHANGED\n=======\ntheirs1\n>>>>>>> feature\nmid\n<<<<<<< HEAD\nours2\n=======\ntheirs2\n>>>>>>> feature\n";
		std::fs::write(&bad, corrupted).expect("corrupt");

		let pending = Arc::new(PendingStore::new());
		let tool = WriteTool::with_pending(Arc::clone(&pending));
		let result = tool
			.execute(&json!({ "path": "conflict://*", "content": "@ours" }), &ctx)
			.await
			.expect("bulk");
		assert!(!result.is_error, "staging good file succeeds while reporting bad file");
		assert!(result.content.contains("bad.txt (2 conflict(s))"), "{}", result.content);
		assert!(result.content.contains("could not be staged"), "{}", result.content);
		let resolved = pending.resolve(&ctx, "apply").await.expect("apply");
		assert!(!resolved.is_error, "{}", resolved.content);
		assert_eq!(
			std::fs::read_to_string(&good).expect("good"),
			"top\nours\nbottom\n"
		);
		assert_eq!(std::fs::read_to_string(&bad).expect("bad"), corrupted);
		assert!(ctx.conflicts.get(good_ids[0]).is_none());
		assert!(ctx.conflicts.get(bad_ids[0]).is_some());
		assert!(ctx.conflicts.get(bad_ids[1]).is_some());
	}

	#[tokio::test]
	async fn bulk_directives_pick_a_side_per_id() {
		let cwd = temp_cwd("conflict-directives");
		let file = cwd.join("f.txt");
		let two_blocks = "top\n<<<<<<< HEAD\nours1\n=======\ntheirs1\n>>>>>>> feature\nmid\n<<<<<<< HEAD\nours2\n=======\ntheirs2\n>>>>>>> feature\n";
		std::fs::write(&file, two_blocks).expect("seed");
		let ctx = AgentContext::new(cwd.clone());
		let ids = register_conflicts(&ctx, &file);
		assert_eq!(ids.len(), 2);
		let unlisted_file = cwd.join("unlisted.txt");
		std::fs::write(&unlisted_file, CONFLICTED).expect("seed unlisted");
		let unlisted = register_conflicts(&ctx, &unlisted_file)[0];

		let store = Arc::new(hashline::SnapshotStore::new());
		store
			.record(&hashline::canonical_key(&file), two_blocks, None)
			.expect("seed snapshot");
		let pending = Arc::new(PendingStore::new());
		let tool = WriteTool::with_pending(Arc::clone(&pending))
			.with_snapshots(Some(Arc::clone(&store)));
		let result = tool
			.execute(
				&json!({ "path": "conflict://*", "content": format!("{}: @ours\n{}: @theirs", ids[0], ids[1]) }),
				&ctx,
			)
			.await
			.expect("directives");
		assert!(!result.is_error, "{}", result.content);
		let resolved = pending.resolve(&ctx, "apply").await.expect("apply");
		assert!(!resolved.is_error, "{}", resolved.content);
		assert_eq!(
			std::fs::read_to_string(&file).expect("file"),
			"top\nours1\nmid\ntheirs2\n"
		);
		assert!(ctx.conflicts.get(unlisted).is_some());
		assert_eq!(std::fs::read_to_string(&unlisted_file).expect("unlisted file"), CONFLICTED);
		let head = store
			.head(&hashline::canonical_key(&file))
			.expect("bulk snapshot");
		assert_eq!(head.text, "top\nours1\nmid\ntheirs2\n");
		assert!(
			head.seen_lines.is_none(),
			"bulk write records no seen provenance"
		);
		assert!(
			resolved
				.content
				.lines()
				.any(|line| line.trim().ends_with(&format!("#{}]", head.hash))),
			"{}",
			resolved.content
		);
	}

	#[tokio::test]
	async fn conflict_ids_are_session_scoped_and_clones_share() {
		let cwd = temp_cwd("conflict-session");
		let file = cwd.join("f.txt");
		std::fs::write(&file, CONFLICTED).expect("seed");
		let ctx = AgentContext::new(cwd.clone());
		register_conflicts(&ctx, &file);

		let clone = ctx.clone();
		assert!(clone.conflicts.get(1).is_some());
		let other = AgentContext::new(cwd.clone());
		assert!(other.conflicts.get(1).is_none());

		let tool = WriteTool::with_pending(Arc::new(PendingStore::new()));
		let error = tool
			.execute(&json!({ "path": "conflict://1", "content": "@ours" }), &other)
			.await
			.expect_err("other session has no ids");
		assert!(error.to_string().contains("Conflict #1 not found"), "{error}");
		assert!(ctx.conflicts.get(1).is_some(), "original session unaffected");
	}

	struct RecordingGuard {
		seen:  Arc<Mutex<Vec<String>>>,
		allow: bool,
	}

	impl PlanModeGuard for RecordingGuard {
		fn write_error(&self, _tool_name: &str, targets: &[PlanWriteTarget<'_>]) -> Option<String> {
			let mut seen = self.seen.lock().unwrap_or_else(|poison| poison.into_inner());
			seen.extend(targets.iter().map(|target| target.path.to_string()));
			if self.allow { None } else { Some(READ_ONLY.to_string()) }
		}
	}

	#[tokio::test]
	async fn conflict_write_plan_guard_sees_the_physical_target() {
		let cwd = temp_cwd("conflict-plan");
		let file = cwd.join("f.txt");
		std::fs::write(&file, CONFLICTED).expect("seed");
		let seen = Arc::new(Mutex::new(Vec::new()));
		let ctx = AgentContext::new(cwd.clone())
			.with_plan(Some(Arc::new(RecordingGuard {
				seen:  Arc::clone(&seen),
				allow: false,
			})));
		register_conflicts(&ctx, &file);

		let tool = WriteTool::with_pending(Arc::new(PendingStore::new()));
		let error = tool
			.execute(&json!({ "path": "conflict://1", "content": "@ours" }), &ctx)
			.await
			.expect_err("plan mode blocks the working tree");
		assert_eq!(error.to_string(), READ_ONLY);
		let paths = seen.lock().unwrap_or_else(|poison| poison.into_inner()).clone();
		assert!(paths.iter().any(|path| path.ends_with("f.txt")), "{paths:?}");
		assert!(paths.iter().all(|path| !path.starts_with("conflict://")), "{paths:?}");
		assert_eq!(std::fs::read_to_string(&file).expect("untouched"), CONFLICTED);
		assert!(ctx.conflicts.get(1).is_some());
	}

	#[tokio::test]
	async fn conflict_write_replaces_the_hashline_snapshot() {
		let cwd = temp_cwd("conflict-snapshot");
		let file = cwd.join("f.txt");
		std::fs::write(&file, CONFLICTED).expect("seed");
		let ctx = AgentContext::new(cwd.clone());
		register_conflicts(&ctx, &file);
		let store = Arc::new(hashline::SnapshotStore::new());
		let key = hashline::snapshot::canonical_key(&file);
		let stale_tag = store.record(&key, CONFLICTED, None).expect("snapshot");
		assert!(store.head(&key).is_some());

		let pending = Arc::new(PendingStore::new());
		let tool = WriteTool::with_pending(Arc::clone(&pending))
			.with_snapshots(Some(Arc::clone(&store)));
		let result = tool
			.execute(&json!({ "path": "conflict://1", "content": "@ours" }), &ctx)
			.await
			.expect("resolve");
		assert!(!result.is_error, "{}", result.content);
		let resolved = pending.resolve(&ctx, "apply").await.expect("apply");
		assert!(!resolved.is_error, "{}", resolved.content);
		let head = store.head(&key).expect("post-write snapshot");
		assert_eq!(head.text, "top\nours\nbottom\n");
		assert!(store.by_hash(&key, &stale_tag).is_none(), "pre-splice tag is gone");
		assert!(
			resolved
				.content
				.lines()
				.any(|line| line.trim().ends_with(&format!("#{}]", head.hash))),
			"{}",
			resolved.content
		);
	}

	#[tokio::test]
	async fn conflict_scope_is_read_only_on_write() {
		let cwd = temp_cwd("conflict-scope");
		let ctx = AgentContext::new(cwd);
		let tool = WriteTool::with_pending(Arc::new(PendingStore::new()));
		let error = tool
			.execute(&json!({ "path": "conflict://1/ours", "content": "@ours" }), &ctx)
			.await
			.expect_err("scope rejected");
		assert!(error.to_string().contains("read-only"), "{error}");
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn conflict_write_refuses_leaf_swapped_before_commit() {
		let cwd = temp_cwd("conflict-swap");
		let target = cwd.join("target.txt");
		let victim = cwd.join("victim.txt");
		std::fs::write(&target, CONFLICTED).expect("seed");
		std::fs::write(&victim, "victim original\n").expect("victim");
		let ctx = AgentContext::new(cwd.clone());
		register_conflicts(&ctx, &target);
		let pending = Arc::new(PendingStore::new());
		let tool = WriteTool::with_pending(Arc::clone(&pending));
		let staged = tool
			.execute(&json!({ "path": "conflict://1", "content": "@ours" }), &ctx)
			.await
			.expect("write executes");
		assert!(!staged.is_error, "{}", staged.content);

		// Swap leaf for symlink before apply
		std::fs::rename(&target, target.with_extension("bak")).expect("move");
		std::os::unix::fs::symlink(&victim, &target).expect("symlink");

		let result = pending.resolve(&ctx, "apply").await.expect("apply executes");
		assert!(result.is_error, "{}", result.content);
		assert!(
			result.content.contains("changed") || result.content.contains("stale") || result.content.contains("refusing"),
			"{}",
			result.content
		);
		assert_eq!(
			std::fs::read_to_string(&victim).expect("victim"),
			"victim original\n",
			"a swapped symlink must not redirect committed bytes"
		);
		assert!(
			std::fs::symlink_metadata(&target)
				.expect("target")
				.file_type()
				.is_symlink()
		);
		assert!(ctx.conflicts.get(1).is_some(), "id survives a refused write");
		let leftovers = std::fs::read_dir(&cwd)
			.expect("dir")
			.filter_map(Result::ok)
			.any(|entry| {
				let name = entry.file_name().to_string_lossy().into_owned();
				name.starts_with(".omp-conflict-") || name.contains(".tmp-")
			});
		assert!(!leftovers, "failed commit must clean up its temp file");
	}

	#[tokio::test]
	async fn conflict_write_refuses_leaf_identity_swap() {
		let cwd = temp_cwd("conflict-identity");
		let file = cwd.join("f.txt");
		let replacement = cwd.join("replacement.txt");
		std::fs::write(&file, CONFLICTED).expect("seed");
		const SWAPPED: &str = "swapped by another writer\n";
		std::fs::write(&replacement, SWAPPED).expect("replacement");
		let ctx = AgentContext::new(cwd.clone());
		register_conflicts(&ctx, &file);

		let pending = Arc::new(PendingStore::new());
		let tool = WriteTool::with_pending(Arc::clone(&pending));
		let staged = tool
			.execute(&json!({ "path": "conflict://1", "content": "@ours" }), &ctx)
			.await
			.expect("write executes");
		assert!(!staged.is_error, "{}", staged.content);

		// Identity swapped before apply
		std::fs::rename(&replacement, &file).expect("identity swap");

		let result = pending.resolve(&ctx, "apply").await.expect("apply executes");
		assert!(result.is_error, "{}", result.content);
		assert!(
			result.content.contains("changed") || result.content.contains("stale"),
			"{}",
			result.content
		);
		assert_eq!(
			std::fs::read_to_string(&file).expect("file"),
			SWAPPED,
			"a different inode at the pathname must survive"
		);
		assert!(ctx.conflicts.get(1).is_some(), "id survives a refused write");
	}

	#[tokio::test]
	async fn conflict_write_refuses_concurrent_inplace_edit() {
		let cwd = temp_cwd("conflict-concurrent");
		let file = cwd.join("f.txt");
		std::fs::write(&file, CONFLICTED).expect("seed");
		let ctx = AgentContext::new(cwd.clone());
		register_conflicts(&ctx, &file);

		let concurrent = CONFLICTED.replace("top", "edited by another writer");
		let store = Arc::new(hashline::SnapshotStore::new());
		let key = hashline::canonical_key(&file);
		store.record(&key, CONFLICTED, None).expect("seed snapshot");
		let pending = Arc::new(PendingStore::new());
		let tool = WriteTool::with_pending(Arc::clone(&pending))
			.with_snapshots(Some(Arc::clone(&store)));
		let staged = tool
			.execute(&json!({ "path": "conflict://1", "content": "@ours" }), &ctx)
			.await
			.expect("write executes");
		assert!(!staged.is_error, "{}", staged.content);

		// Concurrent edit before apply
		std::fs::write(&file, &concurrent).expect("concurrent edit");

		let result = pending.resolve(&ctx, "apply").await.expect("apply executes");
		assert!(result.is_error, "{}", result.content);
		assert!(
			result.content.contains("changed") || result.content.contains("stale"),
			"{}",
			result.content
		);
		assert_eq!(
			std::fs::read_to_string(&file).expect("file"),
			concurrent,
			"concurrent edits must survive"
		);
		assert!(ctx.conflicts.get(1).is_some(), "id survives a refused write");
		assert_eq!(
			store.head(&key).expect("snapshot").text,
			CONFLICTED,
			"a rejected write must not record the new snapshot"
		);
	}

	#[tokio::test]
	async fn read_only_local_conflict_is_not_a_write_capability() {
		let cwd = temp_cwd("conflict-readonly-local");
		let artifacts = cwd.join("artifacts");
		std::fs::create_dir_all(&artifacts).expect("artifacts");
		let file = artifacts.join("note.txt");
		std::fs::write(&file, CONFLICTED).expect("seed");
		let writable_file = cwd.join("writable.txt");
		std::fs::write(&writable_file, CONFLICTED).expect("seed writable");

		let ctx = AgentContext::new(cwd);
		let mut scope = UrlScope::default();
		scope.local_roots.insert("local".to_string(), artifacts);
		let read = ReadTool::new()
			.with_internal_urls(Arc::new(InternalUrlRouter::new()), Arc::new(scope));
		let read_result = read
			.execute(&json!({ "path": "local://note.txt" }), &ctx)
			.await
			.expect("read local");
		assert!(!read_result.is_error, "{}", read_result.content);

		let entry = ctx.conflicts.get(1).expect("registered conflict");
		assert!(!entry.writable, "local:// handler is read-only");
		assert_eq!(entry.absolute_path, file);

		let writable_read = ReadTool::new()
			.execute(
				&json!({ "path": writable_file.display().to_string() }),
				&ctx,
			)
			.await
			.expect("read writable");
		assert!(!writable_read.is_error, "{}", writable_read.content);
		assert_eq!(ctx.conflicts.len(), 2);
		assert!(
			ctx.conflicts
				.entries()
				.iter()
				.any(|entry| entry.writable && entry.absolute_path == writable_file)
		);

		let tool = WriteTool::with_pending(Arc::new(PendingStore::new()));
		let error = tool
			.execute(&json!({ "path": "conflict://1", "content": "@ours" }), &ctx)
			.await
			.expect_err("derived write rejected");
		assert!(error.to_string().contains("read-only"), "{error}");
		assert_eq!(
			std::fs::read_to_string(&file).expect("untouched"),
			CONFLICTED
		);

		let error = tool
			.execute(&json!({ "path": "conflict://*", "content": "@ours" }), &ctx)
			.await
			.expect_err("bulk derived write rejected");
		assert!(error.to_string().contains("read-only"), "{error}");
		assert_eq!(
			std::fs::read_to_string(&file).expect("untouched"),
			CONFLICTED
		);
		assert_eq!(
			std::fs::read_to_string(&writable_file).expect("writable untouched"),
			CONFLICTED,
			"a read-only selection must abort the whole bulk before mutation"
		);
	}

	#[tokio::test]
	async fn hashline_read_echo_resolves_conflict_and_returns_current_tag() {
		let cwd = temp_cwd("conflict-hashline-echo");
		let file = cwd.join("f.txt");
		std::fs::write(&file, CONFLICTED).expect("seed");
		let ctx = AgentContext::new(cwd);
		let store = Arc::new(hashline::SnapshotStore::new());
		let sink = Arc::new(hashline::NativeSnapshotSink::new(Arc::clone(&store)));
		let read = ReadTool::with_snapshot_sink(sink).with_display_inputs(
			super::read::FileDisplayInputs::new(
				super::edit_variants::EditMode::Hashline,
				true,
				false,
			),
		);
		let read_result = read
			.execute(&json!({ "path": file.display().to_string() }), &ctx)
			.await
			.expect("read");
		assert!(!read_result.is_error, "{}", read_result.content);

		// Copy the hashline display echo (header + `N:` prefixes) back as the
		// replacement, exactly as a model may do after inspecting a side.
		let side = read
			.execute(&json!({ "path": "conflict://1/ours" }), &ctx)
			.await
			.expect("side");
		assert!(!side.is_error, "{}", side.content);
		assert!(
			side.content.lines().next().is_some_and(|line| line.starts_with("[f.txt#")),
			"{}",
			side.content
		);
		assert!(side.content.contains("3:ours"), "{}", side.content);

		let pending = Arc::new(PendingStore::new());
		let tool = WriteTool::with_pending(Arc::clone(&pending))
			.with_snapshots(Some(Arc::clone(&store)));
		let result = tool
			.execute(
				&json!({ "path": "conflict://1", "content": side.content }),
				&ctx,
			)
			.await
			.expect("resolve");
		assert!(!result.is_error, "{}", result.content);
		let resolved = pending.resolve(&ctx, "apply").await.expect("apply");
		assert!(!resolved.is_error, "{}", resolved.content);
		assert_eq!(
			std::fs::read_to_string(&file).expect("file"),
			"top\nours\nbottom\n",
			"display header and line prefixes must not land in the file"
		);
		let header = resolved
			.content
			.lines()
			.find(|line| line.starts_with("[f.txt#"))
			.expect("tag header in resolved content");
		let head = store
			.head(&hashline::canonical_key(&file))
			.expect("post-write snapshot");
		assert_eq!(head.text, "top\nours\nbottom\n");
		assert!(
			head.seen_lines.is_none(),
			"a write displays no lines, so it records no seen provenance"
		);
		assert!(
			header.ends_with(&format!("#{}]", head.hash)),
			"{header} does not carry {}",
			head.hash
		);
	}
}

#[cfg(all(test, unix))]
mod workspace_write_commit_tests {
	use super::*;

	static GATE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

	fn unique_dir(label: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!(
			"omp-write-commit-{label}-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.map(|elapsed| elapsed.as_nanos())
				.unwrap_or(0)
		));
		std::fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	/// Stage one read-backed update in a fresh queue, mirroring what `edit`
	/// queues before `xd://resolve` commits it.
	fn staged_update(dir: &Path, name: &str) -> (PathBuf, Arc<pending::PendingStore>) {
		let target = dir.join(name);
		std::fs::write(&target, "original\n").expect("seed");
		let raw = std::fs::read(&target).expect("read seed");
		let metadata = std::fs::symlink_metadata(&target).expect("stat seed");
		let operation = crate::tools::staged_ops::PreparedOp::new_update(
			target.clone(),
			name.to_string(),
			raw,
			Some(crate::tools::staged_ops::dev_ino(&metadata)),
			b"replacement\n".to_vec(),
			Some(crate::tools::staged_ops::file_mode(&metadata)),
		);
		let action = crate::tools::staged_ops::FileOpsAction::new(
			"edit",
			format!("update {name}"),
			vec![operation],
			Arc::new(hashline::SnapshotStore::new()),
		);
		let pending = Arc::new(pending::PendingStore::new());
		pending.register(Arc::new(action));
		(target, pending)
	}

	fn no_staged_files(dir: &Path) -> bool {
		std::fs::read_dir(dir)
			.expect("read dir")
			.filter_map(Result::ok)
			.all(|entry| !entry.file_name().to_string_lossy().contains(".tmp-"))
	}

	/// Park until the staged apply reaches the async commit gate. Fail fast with
	/// the real outcome if the apply terminates early, and never hang the test.
	async fn wait_for_commit_gate(
		entered: &tokio::sync::Notify,
		task: &mut tokio::task::JoinHandle<Result<ToolResult, ToolError>>,
	) {
		tokio::select! {
			_ = entered.notified() => {},
			result = &mut *task => {
				panic!("staged apply finished before the commit gate: {result:?}")
			},
			_ = tokio::time::sleep(std::time::Duration::from_secs(10)) => {
				panic!("staged apply never reached the commit gate")
			},
		}
	}

	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn cancelled_staged_update_never_renames_after_commit_gate() {
		let _serial = GATE_LOCK.lock().await;
		let dir = unique_dir("cancel");
		let (target, pending) = staged_update(&dir, "cancel.txt");
		let token = CancellationToken::new();
		let ctx = AgentContext::with_cancellation(dir.clone(), token.clone());
		let (entered, release) = arm_write_commit_gate(&target);

		assert_eq!(pending.len(), 1, "the update is staged, not applied");
		assert_eq!(
			std::fs::read_to_string(&target).expect("read target"),
			"original\n",
			"staging must never modify target"
		);

		let apply_pending = Arc::clone(&pending);
		let apply_ctx = ctx.clone();
		let mut task = tokio::spawn(async move {
			apply_pending.resolve(&apply_ctx, "apply").await
		});

		wait_for_commit_gate(&entered, &mut task).await;

		token.cancel();
		release.notify_one();

		match task.await.expect("join") {
			Ok(res) => assert!(res.is_error, "apply must fail when cancelled"),
			Err(err) => assert!(matches!(err, ToolError::Aborted(_))),
		}
		assert_eq!(
			pending.len(),
			1,
			"a cancelled apply must requeue the staged action"
		);
		assert_eq!(
			std::fs::read_to_string(&target).expect("read target"),
			"original\n",
			"a cancelled commit must never rename"
		);
		assert!(no_staged_files(&dir), "staged temp must be removed");
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn dropped_staged_update_never_renames_after_commit_gate() {
		let _serial = GATE_LOCK.lock().await;
		let dir = unique_dir("drop");
		let (target, pending) = staged_update(&dir, "drop.txt");
		let ctx = AgentContext::new(dir.clone());
		let (entered, _release) = arm_write_commit_gate(&target);

		assert_eq!(pending.len(), 1, "the update is staged, not applied");
		assert_eq!(
			std::fs::read_to_string(&target).expect("read target"),
			"original\n",
			"staging must never modify target"
		);

		let apply_pending = Arc::clone(&pending);
		let apply_ctx = ctx.clone();
		let mut task = tokio::spawn(async move {
			apply_pending.resolve(&apply_ctx, "apply").await
		});

		wait_for_commit_gate(&entered, &mut task).await;

		// Dropping the future while cooperatively parked at the async commit gate
		// aborts the in-flight apply without renaming.
		task.abort();
		assert!(task.await.expect_err("aborted").is_cancelled());

		assert_eq!(pending.len(), 1, "a dropped apply must requeue the staged action");

		for _ in 0..200 {
			if no_staged_files(&dir) {
				break;
			}
			tokio::time::sleep(std::time::Duration::from_millis(5)).await;
		}
		assert_eq!(
			std::fs::read_to_string(&target).expect("read target"),
			"original\n",
			"a dropped commit must never rename"
		);
		assert!(no_staged_files(&dir), "staged temp must be removed");
		let _ = std::fs::remove_dir_all(&dir);
	}
}

#[cfg(test)]
mod bash_helper_tests {
	use serde_json::json;

	use super::*;

	#[test]
	fn newline_is_top_level_control_flow() {
		assert_eq!(
			extract_leading_cd_target("cd missing && echo skipped\necho fallback"),
			None,
			"a newline after `cd missing && ...` must not be hoisted past the failure"
		);
		assert_eq!(
			extract_leading_cd_target("cd missing && echo skipped\r\necho fallback"),
			None
		);
	}

	#[test]
	fn subsecond_max_timeout_clamps_without_panicking() {
		let ms = bash_timeout_ms(Some(&json!(0.5)), Some(0.5)).expect("timeout parses");
		assert_eq!(ms, Some(500));
	}

	struct PathHandler;

	#[async_trait]
	impl internal_urls::ProtocolHandler for PathHandler {
		fn scheme(&self) -> &str {
			"testpath"
		}

		async fn resolve(
			&self,
			_url: &internal_urls::InternalUrl,
			_context: &internal_urls::ResolveContext,
		) -> Result<internal_urls::InternalResource, String> {
			let mut resource =
				internal_urls::InternalResource::text("testpath://x", String::new());
			resource.source_path = Some(PathBuf::from("/tmp/a b;$(echo pwn)'q.txt"));
			Ok(resource)
		}
	}

	#[tokio::test]
	async fn expanded_path_respects_surrounding_shell_quote_context() {
		let router = InternalUrlRouter::new();
		router.register(Arc::new(PathHandler)).expect("register");
		let ctx = AgentContext::new(std::env::temp_dir());
		let scope = UrlScope::default();
		let quoted = "'/tmp/a b;$(echo pwn)'\\''q.txt'";
		let cases = [
			// Unquoted: wrap the expansion in its own single quotes.
			("cat testpath://x", format!("cat {quoted}")),
			// Already inside '...': only apostrophes need the `'\''` escape.
			("cat 'testpath://x'", format!("cat {quoted}")),
			// Inside "...": close, single-quote, reopen so `$()`/quotes stay inert.
			("cat \"testpath://x\"", format!("cat \"\"{quoted}\"\"")),
		];
		for (input, expected) in cases {
			let command = expand_bash_internal_urls(input, &router, &scope, &ctx)
				.await
				.expect("expand");
			assert_eq!(command, expected, "input: {input}");
		}
	}
}

#[cfg(test)]
mod glob_ranking_tests {
	use super::*;

	fn entry(path: &str, mtime: f64) -> RankedGlobEntry {
		RankedGlobEntry { path: path.to_string(), mtime: Some(mtime) }
	}

	#[test]
	fn bounded_glob_keeps_newest_entries_regardless_of_traversal_order() {
		let mut heap = BinaryHeap::new();
		// Oldest arrives first, then the newest, then one in between: a
		// traversal-order cutoff would have dropped the newest.
		for candidate in [entry("old", 1.0), entry("new", 3.0), entry("mid", 2.0)] {
			push_bounded_glob(&mut heap, candidate, 2);
		}
		let ranked: Vec<String> =
			heap.into_sorted_vec().into_iter().map(|e| e.path).collect();
		assert_eq!(ranked, ["new", "mid"]);
	}

	#[test]
	fn bounded_glob_breaks_mtime_ties_by_path_ascending() {
		let mut heap = BinaryHeap::new();
		for candidate in [entry("b", 1.0), entry("a", 1.0), entry("c", 1.0)] {
			push_bounded_glob(&mut heap, candidate, 2);
		}
		let ranked: Vec<String> =
			heap.into_sorted_vec().into_iter().map(|e| e.path).collect();
		assert_eq!(ranked, ["a", "b"]);
	}
}
