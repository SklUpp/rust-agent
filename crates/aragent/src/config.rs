//! `config.yml` loading and merge.
//!
//! Only the runtime subset the headless binary consumes is modelled; unknown
//! root keys are ignored because the file is shared with the full TS app.

use std::{
	collections::{BTreeMap, BTreeSet, HashMap, HashSet},
	env, fs,
	path::{Component, Path, PathBuf},
};

use pi_agent::hooks::HookConfig;
use pi_agent::mcp::{
	MCPHttpServerConfig, MCPServerConfig, MCPSseServerConfig, MCPStdioServerConfig, RequestIdFormat,
	validate_server_config,
};
use pi_agent::shell_policy::{
	BashApproval, BashApprovalRule, BashInterceptor, BashInterceptorRule,
};
use pi_agent::tools::task_isolation::{IsolationCommitStyle, IsolationMergeMode, IsolationMode};
use pi_agent::tools::web_search::SearxngConfig;

use crate::{
	Error, Result,
	approve::ApprovalMode,
	autolearn::MemoryBackend,
	dirs,
	yaml::{self, Value},
};

/// Allowed `auth` values for a provider block.
pub const AUTH_MODES: [&str; 3] = ["apiKey", "none", "oauth"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderConfig {
	pub base_url: Option<String>,
	/// Env var name when it names one, otherwise a literal key. Resolution
	/// happens in [`Config::resolve_api_key`].
	pub api_key: Option<String>,
	pub api: Option<String>,
	pub auth: Option<String>,
	pub headers: BTreeMap<String, String>,
}

/// `OPENAI_API_KEY`-shaped: the value names an environment variable rather than
/// carrying a credential, so it must not become a redaction pattern itself.
fn is_env_var_name(value: &str) -> bool {
	value.len() <= 64
		&& value
			.bytes()
			.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

/// POSIX identifier with no length cap: the braced `${NAME}` form.
fn is_posix_env_name(value: &str) -> bool {
	let mut bytes = value.bytes();
	match bytes.next() {
		Some(first) if first.is_ascii_alphabetic() || first == b'_' => {},
		_ => return false,
	}
	bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Env var reference: bare `OPENAI_API_KEY` or `${name}`.
fn env_var_reference(value: &str) -> Option<&str> {
	if !value.is_empty() && is_env_var_name(value) {
		return Some(value);
	}
	value
		.strip_prefix("${")
		.and_then(|rest| rest.strip_suffix('}'))
		.filter(|name| is_posix_env_name(name))
}

impl ProviderConfig {
	/// Resolve `apiKey`: a bare or `${VAR}` environment variable reference, or
	/// else a literal key.
	///
	/// The resolved value is a real credential and is registered for exact
	/// redaction here: this is the one path a config-file key takes, and it
	/// never passes through the credential store. An unset reference resolves
	/// to `None` and is never registered or returned as a bearer token; the
	/// placeholder text appears in ordinary prose and would otherwise be
	/// masked for the process lifetime.
	#[must_use]
	pub fn resolve_api_key(&self) -> Option<String> {
		let value = self.api_key.as_deref()?.trim();
		if value.is_empty() {
			return None;
		}
		if let Some(name) = env_var_reference(value) {
			let resolved = env::var(name).ok()?;
			if resolved.trim().is_empty() {
				return None;
			}
			crate::auth::known_secrets::register(&resolved);
			return Some(resolved);
		}
		crate::auth::known_secrets::register(value);
		Some(value.to_string())
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.base_url.is_some() {
			self.base_url = overlay.base_url;
		}
		if overlay.api_key.is_some() {
			self.api_key = overlay.api_key;
		}
		if overlay.api.is_some() {
			self.api = overlay.api;
		}
		if overlay.auth.is_some() {
			self.auth = overlay.auth;
		}
		self.headers.extend(overlay.headers);
	}
}

/// One `disabledProviders` entry: a bare provider id, or a path-scoped group
/// (`{path|paths|pathPrefix|pathPrefixes, values|items|providers}`) like the
/// upstream settings schema's path-scoped arrays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisabledProviderEntry {
	All(String),
	Scoped { prefixes: Vec<String>, providers: Vec<String> },
}

/// Edit tool variants: the settings schema's `edit.mode` values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum EditMode {
	Replace,
	Patch,
	#[default]
	Hashline,
	ApplyPatch,
	Sloppy,
}

impl EditMode {
	#[must_use]
	pub fn parse(raw: &str) -> Option<Self> {
		match raw {
			"replace" => Some(Self::Replace),
			"patch" => Some(Self::Patch),
			"hashline" => Some(Self::Hashline),
			"apply_patch" => Some(Self::ApplyPatch),
			"sloppy" => Some(Self::Sloppy),
			_ => None,
		}
	}

	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Replace => "replace",
			Self::Patch => "patch",
			Self::Hashline => "hashline",
			Self::ApplyPatch => "apply_patch",
			Self::Sloppy => "sloppy",
		}
	}
}

/// Raw `edit.modelVariants` layer value. Type filtering and the `atom`/`vim`
/// migration happen after the layers merge (upstream `#getEditVariantEntries`),
/// so an entry that is invalid in one layer but fixed by a later one keeps its
/// insertion position, and a non-object group replaces the lower layer instead
/// of being ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ModelVariants {
	/// Key absent from this layer: merging keeps the lower layer.
	#[default]
	Absent,
	/// Present but not a mapping: the merged group is no longer a mapping and
	/// yields no variants (the upstream `isRecord` guard).
	NotAMap,
	/// Present mapping in file order (the order is the precedence). `None`
	/// holds a non-string value, which can never match but still occupies its
	/// merge position.
	Entries(Vec<(String, Option<String>)>),
}

/// `edit` settings group consumed by the headless runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditConfig {
	/// `edit.enforceSeenLines`; absent means [`Self::DEFAULT_ENFORCE_SEEN_LINES`]
	/// (the upstream settings-schema default).
	pub enforce_seen_lines: Option<bool>,
	/// `edit.mode` after the `atom`/`vim` → `hashline` migration; absent means
	/// [`Self::mode`]'s `hashline` default.
	pub mode: Option<EditMode>,
	/// `edit.modelVariants`, raw and in file insertion order; typed variants
	/// are derived in [`Self::variant_for_model`]. Merging is case-sensitive
	/// like the upstream deep merge; only matching folds case.
	pub model_variants: ModelVariants,
}

impl pi_agent::tools::edit_variants::EditModeSettings for Config {
	fn get_edit_mode(&self) -> Option<&str> {
		self.edit.mode.map(EditMode::as_str)
	}

	fn get_edit_variant_for_model(
		&self,
		model: Option<&str>,
	) -> Option<pi_agent::tools::edit_variants::EditMode> {
		model
			.and_then(|model| self.edit.variant_for_model(model))
			.map(core_edit_mode)
	}

	fn get_read_line_numbers(&self) -> bool {
		self.read_line_numbers()
	}
}

/// CLI settings keep their own [`EditMode`]; map it onto the core wire enum at
/// this boundary (same five variants, exhaustive so drift fails to compile).
fn core_edit_mode(mode: EditMode) -> pi_agent::tools::edit_variants::EditMode {
	match mode {
		EditMode::Replace => pi_agent::tools::edit_variants::EditMode::Replace,
		EditMode::Patch => pi_agent::tools::edit_variants::EditMode::Patch,
		EditMode::Hashline => pi_agent::tools::edit_variants::EditMode::Hashline,
		EditMode::ApplyPatch => pi_agent::tools::edit_variants::EditMode::ApplyPatch,
		EditMode::Sloppy => pi_agent::tools::edit_variants::EditMode::Sloppy,
	}
}

impl EditConfig {
	/// Seen-line guard default, matching the upstream settings schema. The
	/// runtime maps this onto `EditToolOptions { enforce_seen_lines, .. }`.
	pub const DEFAULT_ENFORCE_SEEN_LINES: bool = false;
	/// `edit.mode` default (`DEFAULT_EDIT_MODE` upstream).
	pub const DEFAULT_MODE: EditMode = EditMode::Hashline;

	#[must_use]
	pub fn enforce_seen_lines(&self) -> bool {
		self
			.enforce_seen_lines
			.unwrap_or(Self::DEFAULT_ENFORCE_SEEN_LINES)
	}

	/// Configured `edit.mode`, or the `hashline` default.
	#[must_use]
	pub fn mode(&self) -> EditMode {
		self.mode.unwrap_or(Self::DEFAULT_MODE)
	}

	/// First valid `edit.modelVariants` pattern contained in `model`
	/// (case-insensitive), like upstream `getEditVariantForModel`. Raw keys stay
	/// distinct for merging and invalid values are skipped here rather than at
	/// parse time, so a value fixed by a later layer keeps its position; only
	/// matching folds case.
	#[must_use]
	pub fn variant_for_model(&self, model: &str) -> Option<EditMode> {
		let ModelVariants::Entries(entries) = &self.model_variants else {
			return None;
		};
		let model = model.to_lowercase();
		entries.iter().find_map(|(pattern, raw)| {
			let raw = raw.as_deref()?;
			if !model.contains(&pattern.to_lowercase()) {
				return None;
			}
			let normalized = match raw {
				"atom" | "vim" => "hashline",
				other => other,
			};
			EditMode::parse(normalized)
		})
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enforce_seen_lines.is_some() {
			self.enforce_seen_lines = overlay.enforce_seen_lines;
		}
		if overlay.mode.is_some() {
			self.mode = overlay.mode;
		}
		// Upstream deep-merges mappings and replaces the group whenever either
		// side is not a mapping: an overlay pattern overrides the raw value in
		// place (keeping the lower layer's position), new patterns append in
		// overlay order, and a non-object overlay drops the inherited group.
		match overlay.model_variants {
			ModelVariants::Absent => {},
			ModelVariants::NotAMap => self.model_variants = ModelVariants::NotAMap,
			ModelVariants::Entries(entries) => {
				if let ModelVariants::Entries(existing) = &mut self.model_variants {
					for (pattern, raw) in entries {
						match existing.iter().position(|(key, _)| *key == pattern) {
							Some(index) => existing[index].1 = raw,
							None => existing.push((pattern, raw)),
						}
					}
				} else {
					self.model_variants = ModelVariants::Entries(entries);
				}
			},
		}
	}
}

/// `async` settings group consumed by the headless runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AsyncConfig {
	/// `async.enabled`; absent means [`Self::DEFAULT_ENABLED`] (upstream
	/// settings-schema default `true`).
	pub enabled: Option<bool>,
}

impl AsyncConfig {
	/// Upstream `async.enabled` default. A explicit `false` disables background
	/// task execution; the headless runtime still runs `task` synchronously.
	pub const DEFAULT_ENABLED: bool = true;

	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(Self::DEFAULT_ENABLED)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
	}
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AskConfig {
	/// `ask.enabled`; absent means the upstream default (`true`).
	pub enabled: Option<bool>,
	/// `ask.timeout` in milliseconds; absent or `0` disables the timeout.
	/// Legacy settings values above 1000 were milliseconds and are converted to
	/// seconds before mapping here, matching the TypeScript migration.
	pub timeout_ms: Option<u64>,
}

impl AskConfig {
	pub const DEFAULT_ENABLED: bool = true;

	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(Self::DEFAULT_ENABLED)
	}

	#[must_use]
	pub fn timeout(&self) -> Option<std::time::Duration> {
		self
			.timeout_ms
			.filter(|millis| *millis > 0)
			.map(std::time::Duration::from_millis)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
		if overlay.timeout_ms.is_some() {
			self.timeout_ms = overlay.timeout_ms;
		}
	}
}

/// `lsp` settings group consumed by the headless runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LspConfig {
	/// `lsp.enabled`; absent means [`Self::DEFAULT_ENABLED`].
	pub enabled: Option<bool>,
	/// `lsp.shared`; absent means [`Self::DEFAULT_SHARED`] (one language
	/// server per project through the daemon broker).
	pub shared: Option<bool>,
}

impl LspConfig {
	/// `lsp.enabled` default: LSP is opt-in.
	pub const DEFAULT_ENABLED: bool = false;
	/// Upstream `lsp.shared` default.
	pub const DEFAULT_SHARED: bool = true;

	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(Self::DEFAULT_ENABLED)
	}

	#[must_use]
	pub fn shared(&self) -> bool {
		self.shared.unwrap_or(Self::DEFAULT_SHARED)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
		if overlay.shared.is_some() {
			self.shared = overlay.shared;
		}
	}
}

/// `debug` settings group: the DAP debug tool.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DebugConfig {
	/// `debug.enabled`; absent means [`Self::DEFAULT_ENABLED`].
	pub enabled: Option<bool>,
}

impl DebugConfig {
	/// Upstream `debug.enabled` default.
	pub const DEFAULT_ENABLED: bool = true;

	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(Self::DEFAULT_ENABLED)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
	}
}

/// `diagnostics` settings group: the local SQLite diagnostics trace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiagnosticsConfig {
	/// `diagnostics.enabled`; absent means [`Self::DEFAULT_ENABLED`]. Turning it
	/// off stops new writes and leaves any existing database untouched.
	pub enabled: Option<bool>,
}

impl DiagnosticsConfig {
	pub const DEFAULT_ENABLED: bool = true;

	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(Self::DEFAULT_ENABLED)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
	}
}

/// `checkpoint` settings group: the checkpoint/rewind tools.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckpointConfig {
	/// `checkpoint.enabled`; absent means [`Self::DEFAULT_ENABLED`].
	pub enabled: Option<bool>,
}

impl CheckpointConfig {
	/// Upstream `checkpoint.enabled` default.
	pub const DEFAULT_ENABLED: bool = false;

	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(Self::DEFAULT_ENABLED)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
	}
}

/// `plan` settings group: ACP plan mode enablement (`plan.enabled`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanConfig {
	/// `plan.enabled`; absent means [`Self::DEFAULT_ENABLED`] (`true`).
	pub enabled: Option<bool>,
}

impl PlanConfig {
	/// Upstream `plan.enabled` default (`settings-schema.ts:4743`).
	pub const DEFAULT_ENABLED: bool = true;

	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(Self::DEFAULT_ENABLED)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
	}
}

/// `prewalk` settings group: the one-way model switch armed on fresh sessions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrewalkConfig {
	/// `prewalk.enabled`; absent means [`Self::DEFAULT_ENABLED`] (`false`).
	pub enabled: Option<bool>,
}

impl PrewalkConfig {
	/// Upstream `prewalk.enabled` default (`settings-schema.ts:538-548`).
	pub const DEFAULT_ENABLED: bool = false;

	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(Self::DEFAULT_ENABLED)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
	}
}

/// `goal` settings group: Goal Mode and its headless continuation policy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoalConfig {
	/// `goal.enabled`; absent means [`Self::DEFAULT_ENABLED`].
	pub enabled: Option<bool>,
	/// `goal.continuationModes`; absent means
	/// [`Self::DEFAULT_CONTINUATION_MODES`] (`["interactive"]`, i.e. no headless
	/// loop until the user opts in).
	pub continuation_modes: Option<Vec<String>>,
}

impl GoalConfig {
	/// Upstream `goal.enabled` default.
	pub const DEFAULT_ENABLED: bool = true;
	/// Upstream `goal.continuationModes` default. The TUI mode is the only
	/// upstream value; headless continuation is an explicit opt-in.
	pub const DEFAULT_CONTINUATION_MODES: [&'static str; 1] = ["interactive"];

	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(Self::DEFAULT_ENABLED)
	}

	#[must_use]
	pub fn continuation_modes(&self) -> Vec<String> {
		self.continuation_modes.clone().unwrap_or_else(|| {
			Self::DEFAULT_CONTINUATION_MODES
				.iter()
				.map(|mode| (*mode).to_string())
				.collect()
		})
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
		if overlay.continuation_modes.is_some() {
			self.continuation_modes = overlay.continuation_modes;
		}
	}
}

/// `eval` / `python` / `ruby` / `julia` settings groups.
///
/// Raw layer values only: environment booleans (`PI_PY` …) are folded in by the
/// runtime, so `config.yml` parsing never reads process environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EvalConfig {
	/// `eval.py`; absent keeps the eval default (`true`).
	pub python: Option<bool>,
	/// `eval.js`; absent keeps the eval default (`true`).
	pub js: Option<bool>,
	/// `eval.rb`; absent keeps the eval default (`false`).
	pub ruby: Option<bool>,
	/// `eval.jl`; absent keeps the eval default (`false`).
	pub julia: Option<bool>,
	/// `python.kernelMode` (`session` or `per-call`).
	pub python_kernel_mode: Option<pi_agent::eval::KernelMode>,
	pub python_interpreter: Option<String>,
	pub ruby_interpreter: Option<String>,
	pub julia_interpreter: Option<String>,
	/// `eval.autoBackground.enabled`; absent keeps the upstream default
	/// (`false`), so long cells stay foreground unless configured.
	pub auto_background_enabled: Option<bool>,
	/// `eval.autoBackground.thresholdMs`; absent keeps the upstream default
	/// (`60_000`). Only consulted when auto-background is enabled.
	pub auto_background_threshold_ms: Option<u64>,
}

impl EvalConfig {
	fn merge(&mut self, overlay: Self) {
		for (target, value) in [
			(&mut self.python, overlay.python),
			(&mut self.js, overlay.js),
			(&mut self.ruby, overlay.ruby),
			(&mut self.julia, overlay.julia),
		] {
			if value.is_some() {
				*target = value;
			}
		}
		if overlay.python_kernel_mode.is_some() {
			self.python_kernel_mode = overlay.python_kernel_mode;
		}
		if overlay.auto_background_enabled.is_some() {
			self.auto_background_enabled = overlay.auto_background_enabled;
		}
		if overlay.auto_background_threshold_ms.is_some() {
			self.auto_background_threshold_ms = overlay.auto_background_threshold_ms;
		}
		for (target, value) in [
			(&mut self.python_interpreter, overlay.python_interpreter),
			(&mut self.ruby_interpreter, overlay.ruby_interpreter),
			(&mut self.julia_interpreter, overlay.julia_interpreter),
		] {
			if value.is_some() {
				*target = value;
			}
		}
	}
}

/// `compaction.thresholdTokens` value with the donor's explicit `-1` sentinel.
///
/// `Auto` and absent are deliberately distinct: an overlay must be able to
/// reset an inherited fixed threshold to the reserve/percentage path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThresholdTokens {
	/// Explicit `-1`: use `thresholdPercent` or the reserve fallback.
	Auto,
	/// Positive fixed token limit (non-positive values behave as auto).
	Fixed(usize),
}

/// `compaction.*` settings group: when maintenance runs and which local passes
/// execute. Mirrors `packages/agent/src/compaction/compaction.ts`
/// (`CompactionSettings`, `DEFAULT_COMPACTION_SETTINGS`) and the settings
/// schema paths in `settings-schema.snapshot.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompactionConfig {
	/// `compaction.enabled`; absent means [`Self::DEFAULT_ENABLED`].
	pub enabled: Option<bool>,
	/// `compaction.midTurnEnabled`; absent means true.
	pub mid_turn_enabled: Option<bool>,
	/// `compaction.methodOrder` raw names. Unknown methods stay here for
	/// `auto_action`; [`Self::agent_compaction_options`] drops those this
	/// crate cannot run.
	pub method_order: Option<Vec<String>>,
	/// `compaction.thresholdPercent`; `-1`/absent means the reserve-based
	/// legacy behavior, matching the donor sentinel.
	pub threshold_percent: Option<f64>,
	/// `compaction.thresholdTokens`; positive values override the percentage.
	/// `Some(Auto)` is the explicit `-1` sentinel and must survive merging.
	pub threshold_tokens: Option<ThresholdTokens>,
	/// `compaction.reserveTokens`; absent means [`Self::DEFAULT_RESERVE_TOKENS`].
	pub reserve_tokens: Option<usize>,
	/// `compaction.keepRecentTokens`; absent means 20 000.
	pub keep_recent_tokens: Option<usize>,
	/// `compaction.handoffSaveToDisk`.
	pub handoff_save_to_disk: Option<bool>,
	/// `compaction.remoteStreamingV2Enabled`.
	pub remote_streaming_v2_enabled: Option<bool>,
	/// `compaction.asyncEnabled`.
	pub async_enabled: Option<bool>,
	/// `compaction.autoContinue`.
	pub auto_continue: Option<bool>,
	/// `compaction.remoteEndpoint`.
	pub remote_endpoint: Option<String>,
	/// `compaction.v2RetainedMessageBudget`.
	pub v2_retained_message_budget: Option<usize>,
	/// `compaction.idleEnabled`.
	pub idle_enabled: Option<bool>,
	/// `compaction.idleThresholdTokens`.
	pub idle_threshold_tokens: Option<usize>,
	/// `compaction.idleTimeoutSeconds`.
	pub idle_timeout_seconds: Option<u64>,
	/// `compaction.supersedeReads`.
	pub supersede_reads: Option<bool>,
	/// `compaction.dropUseless`.
	pub drop_useless: Option<bool>,
}

/// `snapcompact.*` settings: archival frame shape and inline imaging policy.
///
/// Values mirror `SETTINGS_SCHEMA` (`snapcompact.systemPrompt`,
/// `snapcompact.toolResults`, `snapcompact.shape`). An absent field keeps the
/// donor default; the renderer rejects unknown shapes by falling back to
/// `auto` at resolve time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapcompactConfig {
	/// `snapcompact.systemPrompt`: `none` | `agents-md` | `all`.
	pub system_prompt: Option<String>,
	/// `snapcompact.toolResults`: image large historical tool results.
	pub tool_results: Option<bool>,
	/// `snapcompact.shape`: `auto` or a bundled bitmap shape name. The donor's
	/// `silver16-bw` is rejected because the TrueType face is not bundled.
	pub shape: Option<String>,
}

impl SnapcompactConfig {
	/// Donor default for `snapcompact.systemPrompt`.
	pub const DEFAULT_SYSTEM_PROMPT: &'static str = "none";
	/// Donor default for `snapcompact.shape`.
	pub const DEFAULT_SHAPE: &'static str = "auto";
	/// Valid `snapcompact.systemPrompt` values.
	pub const SYSTEM_PROMPTS: [&'static str; 3] = ["none", "agents-md", "all"];

	#[must_use]
	pub fn system_prompt(&self) -> &str {
		self.system_prompt
			.as_deref()
			.unwrap_or(Self::DEFAULT_SYSTEM_PROMPT)
	}

	#[must_use]
	pub fn tool_results(&self) -> bool {
		self.tool_results.unwrap_or(false)
	}

	#[must_use]
	pub fn shape(&self) -> &str {
		self.shape.as_deref().unwrap_or(Self::DEFAULT_SHAPE)
	}

	/// Whether inline tool-result imaging is enabled for a vision model.
	#[must_use]
	pub fn inline_tool_results_enabled(&self) -> bool {
		self.tool_results()
	}

	fn merge(&mut self, overlay: Self) {
		for (target, value) in [
			(&mut self.system_prompt, overlay.system_prompt),
			(&mut self.shape, overlay.shape),
		] {
			if value.is_some() {
				*target = value;
			}
		}
		if overlay.tool_results.is_some() {
			self.tool_results = overlay.tool_results;
		}
	}
}

impl CompactionConfig {
	/// Upstream `compaction.enabled` default.
	pub const DEFAULT_ENABLED: bool = true;
	/// Reserve applied when `compaction.reserveTokens` is unset
	/// (`DEFAULT_RESERVE_TOKENS` in the donor).
	pub const DEFAULT_RESERVE_TOKENS: usize = 16_384;
	/// `compaction.keepRecentTokens` default.
	pub const DEFAULT_KEEP_RECENT_TOKENS: usize = 20_000;
	/// `compaction.idleTimeoutSeconds` default.
	pub const DEFAULT_IDLE_TIMEOUT_SECONDS: u64 = 300;
	/// `compaction.idleThresholdTokens` default.
	pub const DEFAULT_IDLE_THRESHOLD_TOKENS: usize = 200_000;
	/// Schema `compaction.methodOrder` default, base-first.
	pub const DEFAULT_METHOD_ORDER: [&'static str; 5] =
		["remote", "snapcompact", "handoff", "shake", "soft"];

	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(Self::DEFAULT_ENABLED)
	}

	#[must_use]
	pub fn mid_turn_enabled(&self) -> bool {
		self.mid_turn_enabled.unwrap_or(true)
	}

	#[must_use]
	pub fn keep_recent_tokens(&self) -> usize {
		self
			.keep_recent_tokens
			.unwrap_or(Self::DEFAULT_KEEP_RECENT_TOKENS)
	}

	#[must_use]
	pub fn idle_timeout_seconds(&self) -> u64 {
		self
			.idle_timeout_seconds
			.unwrap_or(Self::DEFAULT_IDLE_TIMEOUT_SECONDS)
	}

	#[must_use]
	pub fn idle_threshold_tokens(&self) -> usize {
		self
			.idle_threshold_tokens
			.unwrap_or(Self::DEFAULT_IDLE_THRESHOLD_TOKENS)
	}

	/// Positive fixed token threshold, or `None` for auto / sentinel `-1`.
	#[must_use]
	pub fn threshold_tokens(&self) -> Option<usize> {
		match self.threshold_tokens {
			Some(ThresholdTokens::Fixed(tokens)) if tokens > 0 => Some(tokens),
			_ => None,
		}
	}

	/// Positive percentage threshold, or `None` for the legacy reserve path
	/// (`-1`, `0`, or absent, exactly like the donor).
	#[must_use]
	pub fn threshold_percent(&self) -> Option<f64> {
		self
			.threshold_percent
			.filter(|percent| percent.is_finite() && *percent > 0.0)
	}

	/// Effective trigger threshold for a context window, ported from
	/// `resolveThresholdTokens` (`compaction.ts`).
	///
	/// A fixed token limit wins and is clamped to `[1, window - 1]`. A positive
	/// percentage is clamped to `[1, 99]` and floored. Otherwise the threshold
	/// is the window minus the effective reserve: at least 15% of the window,
	/// plus the configured floor (defaulting to 16 384 when unset), with the
	/// donor's small-window recovery to the proportional reserve.
	#[must_use]
	pub fn resolve_threshold_tokens(&self, context_window: usize) -> usize {
		if context_window == 0 {
			return 0;
		}
		if let Some(tokens) = self.threshold_tokens() {
			return tokens.max(1).min(context_window - 1);
		}
		if let Some(percent) = self.threshold_percent() {
			let clamped = percent.clamp(1.0, 99.0);
			return ((context_window as f64) * (clamped / 100.0)).floor() as usize;
		}
		// `floor(contextWindow * 0.15)`, clamped to >= 1 like the donor.
		let proportional = (context_window.saturating_mul(15) / 100).max(1);
		// Donor `effectiveReserveTokens`: at least 15% of the window, plus the
		// configured floor (defaulting to `DEFAULT_RESERVE_TOKENS` when unset).
		let configured = self.reserve_tokens.unwrap_or(Self::DEFAULT_RESERVE_TOKENS);
		let reserve = configured.max(proportional);
		let defaulted = self.reserve_tokens.is_none();
		// Donor `resolveBudgetReserveTokens`: a defaulted reserve that leaves no
		// practical prompt budget, or any reserve at/above the window, falls back
		// to the proportional floor. Explicit reserves keep their provenance.
		let impossible = defaulted && reserve >= context_window.saturating_sub(proportional);
		let reserve = if impossible || reserve >= context_window {
			proportional
		} else {
			reserve
		};
		context_window
			.saturating_sub(reserve)
			.min(context_window - 1)
	}

	/// Donor `shouldCompact`: enabled, a real window, and usage strictly above
	/// the resolved threshold.
	#[must_use]
	pub fn should_compact(&self, context_tokens: usize, context_window: usize) -> bool {
		self.enabled()
			&& context_window > 0
			&& context_tokens > self.resolve_threshold_tokens(context_window)
	}

	/// `"action"` value for `auto_compaction_start/end`. The default order
	/// stays `"context-full"` (legacy payload); a configured first local method
	/// names itself. `remote` is the context-full transport, not a new action.
	#[must_use]
	pub fn auto_action(&self) -> &str {
		let Some(first) = self
			.method_order
			.as_deref()
			.and_then(|order| order.first().map(String::as_str))
		else {
			return "context-full";
		};
		match first {
			"remote" | "context-full" | "" => "context-full",
			other => other,
		}
	}

	/// Map settings onto the core compaction policy. Every known method is
	/// retained, including `snapcompact` (executed by the RPC session, which
	/// owns the renderer and model vision capability); an explicitly empty
	/// order stays empty so `compaction.methodOrder: []` disables local
	/// maintenance.
	#[must_use]
	pub fn agent_compaction_options(&self) -> pi_agent::compaction::CompactionOptions {
		let defaults = pi_agent::compaction::CompactionOptions::default();
		let method_order = match &self.method_order {
			Some(order) => order
				.iter()
				.filter_map(|name| pi_agent::compaction::CompactionMethod::parse(name))
				.collect(),
			None => defaults.method_order,
		};
		pi_agent::compaction::CompactionOptions {
			enabled: self.enabled(),
			mid_turn_enabled: self.mid_turn_enabled(),
			threshold_tokens: self.threshold_tokens(),
			threshold_percent: self.threshold_percent(),
			keep_recent_tokens: self.keep_recent_tokens(),
			reserve_tokens: self.reserve_tokens.unwrap_or(Self::DEFAULT_RESERVE_TOKENS),
			min_recent_messages: defaults.min_recent_messages,
			prune_superseded_reads: self.supersede_reads.unwrap_or(true),
			shake_tool_outputs: defaults.shake_tool_outputs,
			shake_max_chars: defaults.shake_max_chars,
			method_order,
			focus: defaults.focus,
		}
	}

	fn merge(&mut self, overlay: Self) {
		for (target, value) in [
			(&mut self.enabled, overlay.enabled),
			(&mut self.mid_turn_enabled, overlay.mid_turn_enabled),
			(&mut self.handoff_save_to_disk, overlay.handoff_save_to_disk),
			(&mut self.remote_streaming_v2_enabled, overlay.remote_streaming_v2_enabled),
			(&mut self.async_enabled, overlay.async_enabled),
			(&mut self.auto_continue, overlay.auto_continue),
			(&mut self.idle_enabled, overlay.idle_enabled),
			(&mut self.supersede_reads, overlay.supersede_reads),
			(&mut self.drop_useless, overlay.drop_useless),
		] {
			if value.is_some() {
				*target = value;
			}
		}
		if overlay.threshold_tokens.is_some() {
			self.threshold_tokens = overlay.threshold_tokens;
		}
		for (target, value) in [
			(&mut self.reserve_tokens, overlay.reserve_tokens),
			(&mut self.keep_recent_tokens, overlay.keep_recent_tokens),
			(&mut self.v2_retained_message_budget, overlay.v2_retained_message_budget),
			(&mut self.idle_threshold_tokens, overlay.idle_threshold_tokens),
		] {
			if value.is_some() {
				*target = value;
			}
		}
		if overlay.idle_timeout_seconds.is_some() {
			self.idle_timeout_seconds = overlay.idle_timeout_seconds;
		}
		if overlay.method_order.is_some() {
			self.method_order = overlay.method_order;
		}
		if overlay.remote_endpoint.is_some() {
			self.remote_endpoint = overlay.remote_endpoint;
		}
		if overlay.threshold_percent.is_some() {
			self.threshold_percent = overlay.threshold_percent;
		}
	}
}

/// `bash.*` / `bashInterceptor.*` settings groups.
///
/// `bash.patterns` is an ordered array of `{match, approval}` rule objects;
/// `approval` is `allow`, `prompt`, or `deny`, and only `*` is a wildcard.
/// `bashInterceptor` blocks commands that have a dedicated tool.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BashConfig {
	/// `bash.patterns`; `None` when the layer did not set the key, so a higher
	/// layer's rules still apply.
	pub patterns: Option<Vec<BashApprovalRule>>,
	/// `bashInterceptor.{enabled,patterns}`; absent leaves the interceptor off.
	pub interceptor: Option<BashInterceptor>,
}

impl BashConfig {
	/// Merge monotonically: higher layers may add rules and enable the
	/// interceptor, but can never clear/replace inherited patterns or weaken
	/// `enabled: true`. Untrusted layers are pre-filtered by
	/// `Config::drop_untrusted_permissions`, so they can only append
	/// deny/prompt rules here.
	fn merge(&mut self, overlay: Self) {
		if let Some(patterns) = overlay.patterns {
			match self.patterns.as_mut() {
				Some(existing) => existing.extend(patterns),
				None => self.patterns = Some(patterns),
			}
		}
		if let Some(overlay) = overlay.interceptor {
			let interceptor = self
				.interceptor
				.get_or_insert_with(BashInterceptor::default);
			if overlay.enabled == Some(true) || interceptor.enabled.is_none() {
				interceptor.enabled = overlay.enabled.or(interceptor.enabled);
			}
			for rule in overlay.rules {
				if !interceptor
					.rules
					.iter()
					.any(|existing| existing.pattern == rule.pattern && existing.tool == rule.tool)
				{
					interceptor.rules.push(rule);
				}
			}
		}
	}

	/// Approval policy for this layer: built-in destructive rules plus the
	/// configured user rules and interceptor.
	#[must_use]
	pub fn policy(&self) -> pi_agent::shell_policy::BashPolicy {
		let mut policy =
			pi_agent::shell_policy::BashPolicy::new(self.patterns.clone().unwrap_or_default());
		if let Some(interceptor) = self.interceptor.clone() {
			policy = policy.with_interceptor(interceptor);
		}
		policy
	}
}

/// `autolearn.*`: the experimental post-stop capture surface.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutolearnConfig {
	/// `autolearn.enabled`; absent means off.
	pub enabled: Option<bool>,
	/// `autolearn.autoContinue`; absent means passive guidance only.
	pub auto_continue: Option<bool>,
	/// `autolearn.minToolCalls`; absent means [`DEFAULT_MIN_TOOL_CALLS`].
	pub min_tool_calls: Option<usize>,
}

/// TS `DEFAULT_MIN_TOOL_CALLS` (`autolearn/controller.ts:21`).
pub const DEFAULT_MIN_TOOL_CALLS: usize = 5;

impl AutolearnConfig {
	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled == Some(true)
	}

	#[must_use]
	pub fn auto_continue(&self) -> bool {
		self.auto_continue == Some(true)
	}

	#[must_use]
	pub fn min_tool_calls(&self) -> usize {
		self.min_tool_calls.unwrap_or(DEFAULT_MIN_TOOL_CALLS)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
		if overlay.auto_continue.is_some() {
			self.auto_continue = overlay.auto_continue;
		}
		if overlay.min_tool_calls.is_some() {
			self.min_tool_calls = overlay.min_tool_calls;
		}
	}
}

/// `skills.*`: discovery toggles, custom roots and name filters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillsConfig {
	pub enabled: Option<bool>,
	pub enable_skill_commands: Option<bool>,
	pub enable_codex_user: Option<bool>,
	pub enable_claude_user: Option<bool>,
	pub enable_claude_project: Option<bool>,
	pub enable_pi_user: Option<bool>,
	pub enable_pi_project: Option<bool>,
	pub enable_agents_user: Option<bool>,
	pub enable_agents_project: Option<bool>,
	pub custom_directories: Option<Vec<PathBuf>>,
	pub ignored_skills: Option<Vec<String>>,
	pub include_skills: Option<Vec<String>>,
}

impl SkillsConfig {
	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(true)
	}

	#[must_use]
	pub fn enable_skill_commands(&self) -> bool {
		self.enable_skill_commands.unwrap_or(true)
	}

	#[must_use]
	pub fn enable_codex_user(&self) -> bool {
		self.enable_codex_user.unwrap_or(true)
	}

	#[must_use]
	pub fn enable_claude_user(&self) -> bool {
		self.enable_claude_user.unwrap_or(true)
	}

	#[must_use]
	pub fn enable_claude_project(&self) -> bool {
		self.enable_claude_project.unwrap_or(true)
	}

	#[must_use]
	pub fn enable_pi_user(&self) -> bool {
		self.enable_pi_user.unwrap_or(true)
	}

	#[must_use]
	pub fn enable_pi_project(&self) -> bool {
		self.enable_pi_project.unwrap_or(true)
	}

	#[must_use]
	pub fn enable_agents_user(&self) -> bool {
		self.enable_agents_user.unwrap_or(true)
	}

	#[must_use]
	pub fn enable_agents_project(&self) -> bool {
		self.enable_agents_project.unwrap_or(true)
	}

	#[must_use]
	pub fn custom_directories(&self) -> &[PathBuf] {
		self.custom_directories.as_deref().unwrap_or_default()
	}

	#[must_use]
	pub fn ignored_skills(&self) -> &[String] {
		self.ignored_skills.as_deref().unwrap_or_default()
	}

	#[must_use]
	pub fn include_skills(&self) -> &[String] {
		self.include_skills.as_deref().unwrap_or_default()
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
		if overlay.enable_skill_commands.is_some() {
			self.enable_skill_commands = overlay.enable_skill_commands;
		}
		if overlay.enable_codex_user.is_some() {
			self.enable_codex_user = overlay.enable_codex_user;
		}
		if overlay.enable_claude_user.is_some() {
			self.enable_claude_user = overlay.enable_claude_user;
		}
		if overlay.enable_claude_project.is_some() {
			self.enable_claude_project = overlay.enable_claude_project;
		}
		if overlay.enable_pi_user.is_some() {
			self.enable_pi_user = overlay.enable_pi_user;
		}
		if overlay.enable_pi_project.is_some() {
			self.enable_pi_project = overlay.enable_pi_project;
		}
		if overlay.enable_agents_user.is_some() {
			self.enable_agents_user = overlay.enable_agents_user;
		}
		if overlay.enable_agents_project.is_some() {
			self.enable_agents_project = overlay.enable_agents_project;
		}
		if overlay.custom_directories.is_some() {
			self.custom_directories = overlay.custom_directories;
		}
		if overlay.ignored_skills.is_some() {
			self.ignored_skills = overlay.ignored_skills;
		}
		if overlay.include_skills.is_some() {
			self.include_skills = overlay.include_skills;
		}
	}
}

/// `mcp.*`: MCP client settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpConfig {
	/// `mcp.enableProjectConfig`; absent means [`Self::DEFAULT_ENABLE_PROJECT_CONFIG`].
	pub enable_project_config: Option<bool>,
}

impl McpConfig {
	pub const DEFAULT_ENABLE_PROJECT_CONFIG: bool = true;

	#[must_use]
	pub fn enable_project_config(&self) -> bool {
		self
			.enable_project_config
			.unwrap_or(Self::DEFAULT_ENABLE_PROJECT_CONFIG)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enable_project_config.is_some() {
			self.enable_project_config = overlay.enable_project_config;
		}
	}
}

/// `advisor.*`, `tier.advisor`, and `task.agentAdvisor`.
///
/// The advisor is a second model that passively reviews each primary turn.
/// `enabled` defaults to `false`; `syncBacklog` pauses the primary up to 30s
/// when the advisor falls this many turns behind (off/1/3/5, TS schema);
/// `immuneTurns` is the post-interrupt cooldown (default 3). Invalid file
/// values are warned about and dropped, matching the TS schema validator's
/// "never kill the session" behavior in the Rust reader.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdvisorSettings {
	pub enabled: Option<bool>,
	/// `off` | `1` | `3` | `5`.
	pub sync_backlog: Option<String>,
	pub immune_turns: Option<i64>,
	/// `none` | `inherit` | a concrete service tier.
	pub tier: Option<String>,
	/// `task.agentAdvisor`: agent name -> `on` | `off` | model pattern.
	pub agent_advisor: BTreeMap<String, String>,
}

impl AdvisorSettings {
	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(false)
	}

	/// Catch-up backlog threshold; `off`/absent disables the primary pause.
	#[must_use]
	pub fn sync_backlog(&self) -> Option<usize> {
		match self.sync_backlog.as_deref() {
			Some("1") => Some(1),
			Some("3") => Some(3),
			Some("5") => Some(5),
			_ => None,
		}
	}

	#[must_use]
	pub fn immune_turns(&self) -> i64 {
		self.immune_turns.unwrap_or(3).max(0)
	}

	#[must_use]
	pub fn tier_setting(&self) -> &str {
		self.tier.as_deref().unwrap_or("none")
	}

	#[must_use]
	pub fn agent_advisor_for(&self, agent: &str) -> Option<&str> {
		self.agent_advisor.get(agent).map(String::as_str)
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
		if overlay.sync_backlog.is_some() {
			self.sync_backlog = overlay.sync_backlog;
		}
		if overlay.immune_turns.is_some() {
			self.immune_turns = overlay.immune_turns;
		}
		if overlay.tier.is_some() {
			self.tier = overlay.tier;
		}
		self.agent_advisor.extend(overlay.agent_advisor);
	}
}

/// `model.toolCallLoopGuard.*`: same knobs as the primary loop, applied to
/// each advisor's own loop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolCallLoopGuardConfig {
	pub enabled: Option<bool>,
	pub threshold: Option<usize>,
	pub exempt_tools: Option<Vec<String>>,
}

impl ToolCallLoopGuardConfig {
	#[must_use]
	pub fn enabled(&self) -> bool {
		self.enabled.unwrap_or(true)
	}

	#[must_use]
	pub fn threshold(&self) -> usize {
		self.threshold.unwrap_or(5).max(1)
	}

	#[must_use]
	pub fn exempt(&self, tool: &str) -> bool {
		match self.exempt_tools.as_deref() {
			Some(list) => list.iter().any(|name| name == tool),
			None => tool == "hub",
		}
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.enabled.is_some() {
			self.enabled = overlay.enabled;
		}
		if overlay.threshold.is_some() {
			self.threshold = overlay.threshold;
		}
		if overlay.exempt_tools.is_some() {
			self.exempt_tools = overlay.exempt_tools;
		}
	}
}

/// `model.requestTimeout.*`: per-model-request timeout and bounded retry after timeout.
///
/// `timeoutMs` bounds one model request (`0` disables) and defaults to five
/// minutes; `maxRetries` bounds reissues after a timeout only and defaults to
/// two. Retries never replay tools and never combine partial streams: a stream
/// that already yielded a chunk fails with the timeout instead of being
/// retried.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelRequestTimeoutConfig {
	pub timeout_ms: Option<u64>,
	pub max_retries: Option<u32>,
}

/// Default per-request budget: five minutes of establishment plus streaming.
pub const DEFAULT_MODEL_REQUEST_TIMEOUT_MS: u64 = 300_000;
/// Default bound on reissues after a timeout.
pub const DEFAULT_MODEL_REQUEST_MAX_RETRIES: u32 = 2;

impl ModelRequestTimeoutConfig {
	/// Effective per-request budget. Absent means the five-minute default;
	/// an explicit `0` disables the wrapper. Kept separate from the stored
	/// `Option` so an overlay that omits the key never overrides a lower layer.
	#[must_use]
	pub fn timeout(&self) -> Option<std::time::Duration> {
		match self.timeout_ms {
			Some(0) => None,
			Some(millis) => Some(std::time::Duration::from_millis(millis)),
			None => Some(std::time::Duration::from_millis(DEFAULT_MODEL_REQUEST_TIMEOUT_MS)),
		}
	}

	/// Bounded reissues after a timeout only; absent means the default of two.
	#[must_use]
	pub fn max_retries(&self) -> u32 {
		self
			.max_retries
			.unwrap_or(DEFAULT_MODEL_REQUEST_MAX_RETRIES)
	}

	/// Effective `pi-agent` request-timeout configuration.
	#[must_use]
	pub fn effective(&self) -> pi_agent::provider::timeout::RequestTimeoutConfig {
		pi_agent::provider::timeout::RequestTimeoutConfig {
			timeout: self.timeout(),
			max_retries: self.max_retries(),
		}
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.timeout_ms.is_some() {
			self.timeout_ms = overlay.timeout_ms;
		}
		if overlay.max_retries.is_some() {
			self.max_retries = overlay.max_retries;
		}
	}
}

/// `model.streamPartial.*`: periodic persistence of the in-progress assistant
/// stream as a branch-scoped draft.
///
/// `persistEveryChunks` flushes after this many streamed chunks;
/// `flushIntervalMs` flushes when this long passed since the last flush.
/// Both knobs are bounded and normalized by `pi-agent` (`1..=1000` chunks,
/// `250..=60_000` ms); absent means the loop defaults (20 chunks, 2000 ms).
/// The draft carries assistant text only, never tool calls, and is cleared
/// atomically with the completed message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamPartialDurabilityConfig {
	pub memory_snapshot_chunks: Option<usize>,
	pub persist_every_chunks: Option<usize>,
	pub flush_interval_ms: Option<u64>,
}

impl StreamPartialDurabilityConfig {
	/// Effective `pi-agent` partial-stream durability configuration.
	#[must_use]
	pub fn effective(&self) -> pi_agent::state::StreamPartialConfig {
		let base = pi_agent::state::StreamPartialConfig::default();
		pi_agent::state::StreamPartialConfig {
			memory_snapshot_chunks: self
				.memory_snapshot_chunks
				.unwrap_or(base.memory_snapshot_chunks),
			persist_every_chunks: self
				.persist_every_chunks
				.unwrap_or(base.persist_every_chunks),
			flush_interval_ms: self.flush_interval_ms.unwrap_or(base.flush_interval_ms),
		}
		.normalized()
	}

	fn merge(&mut self, overlay: Self) {
		if overlay.memory_snapshot_chunks.is_some() {
			self.memory_snapshot_chunks = overlay.memory_snapshot_chunks;
		}
		if overlay.persist_every_chunks.is_some() {
			self.persist_every_chunks = overlay.persist_every_chunks;
		}
		if overlay.flush_interval_ms.is_some() {
			self.flush_interval_ms = overlay.flush_interval_ms;
		}
	}
}
#[derive(Clone, Default, PartialEq)]
pub struct Config {
	pub default_model: Option<String>,
	pub providers: BTreeMap<String, ProviderConfig>,
	pub system_prompt: Option<String>,
	pub append_system_prompt: Option<String>,
	#[doc(hidden)]
	pub system_prompt_from_project: bool,
	#[doc(hidden)]
	pub append_system_prompt_from_project: bool,
	pub approval_mode: Option<ApprovalMode>,
	pub allow: Vec<String>,
	/// `tools.deny` / entries from `tools.approval` set to `deny`.
	pub tools_deny: Vec<String>,
	/// `tools.prompt` / entries from `tools.approval` set to `prompt`.
	pub tools_prompt: Vec<String>,
	/// `tools.allow` / entries from `tools.approval` set to `allow`.
	pub tools_allow: Vec<String>,
	/// Allow entries the operator supplied at launch: CLI `--allow`,
	/// `PI_CONFIG_FILES`, or explicit `--config` overlays. The MCP launch gate
	/// requires these (or trusted `yolo`) before auto-launching a
	/// project-defined/overridden stdio server; plain host config `allow` is
	/// name-based and cannot authorize a repository-controlled command.
	pub explicit_allow: BTreeSet<String>,
	pub cwd: Option<PathBuf>,
	pub tools: Option<Vec<String>>,
	pub edit: EditConfig,
	pub async_config: AsyncConfig,
	pub ask: AskConfig,
	pub lsp: LspConfig,
	pub debug: DebugConfig,
	/// `diagnostics.*`: the local SQLite diagnostics trace.
	pub diagnostics: DiagnosticsConfig,
	pub checkpoint: CheckpointConfig,
	/// `goal.*`: Goal Mode enablement and continuation policy.
	pub goal: GoalConfig,
	/// `plan.*`: ACP plan-mode enablement.
	pub plan: PlanConfig,
	/// `memory.backend`; `None` falls back to the legacy `memories.enabled`.
	pub memory_backend: Option<MemoryBackend>,
	/// Legacy `memories.enabled`, migrated to `memory.backend` by TS settings.
	pub memories_enabled: Option<bool>,
	/// `memories.summaryInjectionTokenLimit`; absent means 5000.
	pub memories_summary_injection_token_limit: Option<usize>,
	/// `memory.embeddingsUrl`: OpenAI-compatible embeddings endpoint.
	pub memory_embeddings_url: Option<String>,
	/// `memory.embeddingsModel`; defaults to `text-embedding-3-small`.
	pub memory_embeddings_model: Option<String>,
	/// `memory.embeddingsApiKey`; also auto-detected from a `9router` provider.
	pub memory_embeddings_api_key: Option<String>,
	/// `memory.embeddingsLocal`: opt into the `local-embeddings` feature.
	pub memory_embeddings_local: Option<bool>,
	/// `autolearn.*`: post-stop capture settings.
	pub autolearn: AutolearnConfig,
	/// `skills.*`: discovery toggles and filters.
	pub skills: SkillsConfig,
	/// `mcp.*`: MCP client settings.
	pub mcp: McpConfig,
	/// `prewalk.*`: one-way model switch for fresh sessions.
	pub prewalk: PrewalkConfig,
	/// `security.enabled` (flat leaf; nested group for a typed home).
	pub security: crate::security::SecurityConfig,
	/// `advisor.*`, `tier.advisor`, `task.agentAdvisor`.
	pub advisor: AdvisorSettings,
	/// `model.toolCallLoopGuard.*`.
	pub tool_call_loop_guard: ToolCallLoopGuardConfig,
	/// `model.requestTimeout.*`: per-model-request timeout and bounded retry.
	pub model_request_timeout: ModelRequestTimeoutConfig,
	/// `model.streamPartial.*`: periodic persistence of the in-progress
	/// assistant stream as a branch-scoped draft.
	pub stream_partial: StreamPartialDurabilityConfig,
	/// `eval.*` backend enablement and interpreter groups.
	pub eval_config: EvalConfig,
	/// `compaction.*` trigger thresholds and local method order.
	pub compaction: CompactionConfig,
	/// `snapcompact.*`: archival frame shape and inline imaging policy.
	pub snapcompact: SnapcompactConfig,
	/// `bash.*` approval patterns and the dedicated-tool interceptor.
	pub bash: BashConfig,
	/// Trusted subprocess hooks from `config.yml` and Claude/Codex settings.
	pub hooks: HookConfig,
	/// `searxng.*`: the web-search endpoint and its credentials.
	pub searxng: SearxngConfig,
	/// `task.isolation.mode`; `None` means unset (defaults to `none`).
	pub task_isolation_mode: Option<IsolationMode>,
	/// `task.isolation.apply`; `None` means unset (defaults to `true`).
	pub task_isolation_apply: Option<bool>,
	/// `task.isolation.merge`; `None` means unset (defaults to `patch`).
	pub task_isolation_merge: Option<IsolationMergeMode>,
	/// `task.isolation.commits`; `None` means unset (defaults to `generic`).
	pub task_isolation_commits: Option<IsolationCommitStyle>,
	/// Root `worktree.base`; relative paths are ignored, matching the schema.
	pub worktree_base: Option<PathBuf>,
	/// Root `routerStateDir`: the Android `:router` process state directory
	/// (`<filesDir>/router/`). Tools must never read or write it (D27).
	pub router_state_dir: Option<PathBuf>,
	/// `tools.maxTimeout` in seconds; `0` means no global cap.
	pub max_tool_timeout_secs: Option<u64>,
	/// `readLineNumbers` (root schema key, not a `read` group leaf); absent
	/// means `false`. Drives plain line numbers in read output.
	pub read_line_numbers: Option<bool>,
	/// `modelRoles` aliases (`task`, `smol`, `slow`, ...). `default` also feeds
	/// `default_model`.
	pub model_roles: BTreeMap<String, String>,
	/// `modelTags`: per-role display metadata (name/color/hidden). Built-in
	/// roles always exist; tags only override their presentation.
	pub model_tags: BTreeMap<String, crate::roles::ModelTag>,
	/// `extensions` roots searched for `<root>/agents`.
	pub extensions: Option<Vec<PathBuf>>,
	/// `task.disabledAgents`.
	pub disabled_agents: Option<Vec<String>>,
	/// `disabledProviders`; path-scoped groups resolve against the run cwd in
	/// [`Config::disabled_providers`].
	pub disabled_providers: Option<Vec<DisabledProviderEntry>>,
	/// Top-level `disabledExtensions`; `skill:<name>` ids disable skills for
	/// every surface that reads the session snapshot.
	pub disabled_extensions: Option<Vec<String>>,
	/// `task.agentModelOverrides` (string or list per agent).
	pub agent_model_overrides: BTreeMap<String, Vec<String>>,
	/// `task.maxRecursionDepth`.
	pub max_recursion_depth: Option<i32>,
	/// `task.maxConcurrency`.
	pub max_concurrency: Option<usize>,
	/// `task.maxEffort`.
	pub max_effort: Option<String>,
	/// Ephemeral `--external-thinking` (not persisted).
	pub external_thinking: bool,
	/// Ephemeral `--service-tier` (OpenAI wire; `none`/empty omit).
	pub service_tier: Option<String>,
	/// `tier.openai` / `tier.anthropic` / `tier.google` settings (TS
	/// `buildServiceTierByFamily`). Values the family cannot realize are dropped
	/// at parse time; explicit `"none"` / `null` is retained as a sentinel so
	/// higher layers can clear a lower layer's configured tier, and dropped
	/// when resolving the effective map in [`Config::configured_service_tiers`].
	pub tier_openai: Option<String>,
	pub tier_anthropic: Option<String>,
	pub tier_google: Option<String>,
	/// Ephemeral `--add-dir` workspace roots, before `cwd` normalization.
	pub add_dirs: Vec<PathBuf>,
	/// Ephemeral `--no-rules`.
	pub no_rules: bool,
	/// Ephemeral `--no-pty`.
	pub no_pty: bool,
	/// Ephemeral `--models` scope patterns; `None` when the flag is absent.
	pub model_scope: Option<Vec<String>>,
	/// Paths that contributed, base first.
	pub sources: Vec<PathBuf>,
}

/// Credential-bearing fields are omitted or masked: provider blocks include
/// `baseUrl`/`apiKey`/`headers`, `searxng` holds a bearer or basic password,
/// and the embeddings block carries a key. Provider names stay visible so a
/// crash report still identifies the selected configuration.
impl std::fmt::Debug for Config {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Config")
			.field("default_model", &self.default_model)
			.field("providers", &self.providers.keys().collect::<Vec<_>>())
			.field("cwd", &self.cwd)
			.field("approval_mode", &self.approval_mode)
			.field("tools", &self.tools)
			.field("searxng", &self.searxng)
			.field("memory_embeddings_model", &self.memory_embeddings_model)
			.field(
				"memory_embeddings_api_key",
				&self
					.memory_embeddings_api_key
					.as_ref()
					.map(|_| "[REDACTED]"),
			)
			.finish_non_exhaustive()
	}
}

impl Config {
	/// Register the credential values this config holds with the process-wide
	/// exact-redaction layer. Called once after every layer is merged so a
	/// later error/log/transcript can never echo a host key, searxng token, or
	/// basic password.
	pub fn register_known_secrets(&self) {
		use crate::auth::known_secrets;
		if let Some(token) = &self.searxng.token {
			known_secrets::register(token);
		}
		if let Some(password) = &self.searxng.basic_password {
			known_secrets::register(password);
		}
		if let Some(key) = &self.memory_embeddings_api_key {
			known_secrets::register(key);
		}
		for provider in self.providers.values() {
			// An env reference names the variable (bare or `${VAR}`); only
			// resolved literals are credentials. `resolve_api_key` registers
			// the env value on use.
			if let Some(key) = &provider.api_key
				&& env_var_reference(key.trim()).is_none()
			{
				known_secrets::register(key);
			}
			for (name, value) in &provider.headers {
				if is_secret_header(name) {
					known_secrets::register(value);
				}
			}
		}
	}

	/// Effective bash approval policy: built-in destructive rules plus the
	/// merged `bash.patterns` / `bashInterceptor` settings.
	#[must_use]
	pub fn bash_policy(&self) -> pi_agent::shell_policy::BashPolicy {
		self.bash.policy()
	}

	/// Build the subprocess hook engine for this configuration. `None` when no
	/// trusted hook is configured, so callers can skip every hook boundary.
	#[must_use]
	pub fn hook_engine(
		&self,
		session_id: impl Into<String>,
		cwd: &Path,
	) -> Option<std::sync::Arc<pi_agent::hooks::HookEngine>> {
		if self.hooks.is_empty() {
			return None;
		}
		Some(std::sync::Arc::new(pi_agent::hooks::HookEngine::new(
			self.hooks.clone(),
			session_id,
			cwd,
		)))
	}

	/// Load hook configuration for `cwd`.
	///
	/// Two surfaces are merged, in order:
	///
	/// 1. Claude-Code/Codex settings files (`hooks` event maps): the user
	///    agent directory then the project's `.claude`/`.codex` files.
	/// 2. Script hooks: `<config dir>/hooks/pre/<tool>` and
	///    `<config dir>/hooks/post/<tool>`, where the filename stem is the tool
	///    name (`*` matches every tool), mirroring `capability/hook.ts`.
	///
	/// Home settings are operator-owned and are only rejected when they are a
	/// symlink/hardlink alias of project content. Project surfaces are loaded
	/// without a workspace-trust gate; a symlinked or escaping file is skipped
	/// with a warning (`project_surface_is_local`).
	#[must_use]
	pub fn discover_hooks(cwd: &Path, home: Option<&Path>) -> HookConfig {
		// A home settings file inside the project root (for example `cwd` is
		// `$HOME`, or the project wraps the home directory) is repository
		// content, not operator config, and is not trusted.
		let project_roots = vec![absolute_canonical(cwd)];
		let mut config = HookConfig::default();
		let mut load = |path: PathBuf, roots: &[PathBuf]| {
			if !path.is_file() || implicit_config_is_untrusted(&path, roots) {
				return;
			}
			match HookConfig::from_file(&path) {
				Ok(parsed) => config.merge(parsed),
				Err(error) => eprintln!("warning: skipping hook settings: {error}"),
			}
		};
		if let Some(home) = home {
			for relative in
				[".claude/settings.json", ".claude/settings.local.json", ".codex/hooks.json"]
			{
				load(home.join(relative), &project_roots);
			}
		}
		for relative in [".claude/settings.json", ".claude/settings.local.json", ".codex/hooks.json"]
		{
			let path = cwd.join(relative);
			if !path.is_file() {
				continue;
			}
			// A symlinked `.claude`/`.codex` parent (or file) can point outside
			// the checkout; load only canonical paths inside `cwd`.
			if !project_surface_is_local(&path, cwd) {
				eprintln!(
					"warning: ignoring project hook file {}: path escapes the project root",
					path.display()
				);
				continue;
			}
			load(path, &[]);
		}
		// Project script hooks: `<cwd>/.aragent/hooks/{pre,post}/<tool>`.
		// User script hooks live in the profile-aware agent directory and are
		// merged by [`Config::discover_user_script_hooks`] so this function
		// stays testable from a synthetic `home`.
		config.merge(script_hooks(&dirs::project_aragent_dir(cwd), Some(cwd)));
		config
	}

	/// Script hooks from the user agent directory
	/// (`<agent dir>/hooks/{pre,post}/<tool>`), profile-aware.
	///
	/// `PI_CODING_AGENT_DIR` can point inside the checkout (directly or through
	/// a symlink); then the agent directory is repository content and its
	/// scripts must pass the same local-surface guard as project hooks.
	#[must_use]
	pub fn discover_user_script_hooks(cwd: &Path) -> HookConfig {
		let agent_dir = dirs::agent_dir();
		script_hooks(&agent_dir, agent_dir_guard(&agent_dir, cwd).as_deref())
	}

	/// Effective memory backend. An explicit `memory.backend` wins; otherwise
	/// the legacy `memories.enabled` boolean maps exactly like the TS settings
	/// migration (`config/settings.ts:1934-1945`): `true` -> `local`, `false`
	/// -> `off`. Unset everywhere means `off`.
	#[must_use]
	pub fn memory_backend(&self) -> MemoryBackend {
		self
			.memory_backend
			.or_else(|| {
				self.memories_enabled.map(|enabled| {
					if enabled {
						MemoryBackend::Local
					} else {
						MemoryBackend::Off
					}
				})
			})
			.unwrap_or(MemoryBackend::Off)
	}

	/// Optional embedding provider for hybrid memory recall.
	///
	/// Priority: an explicitly configured local model (when the
	/// `local-embeddings` feature is compiled in), then an explicit
	/// `memory.embeddingsUrl`, then a configured `9router`/`ninerouter` provider.
	/// Any construction failure (offline, missing model, bad URL) returns `None`
	/// so lexical FTS5 recall remains available.
	#[must_use]
	pub fn embedding_provider(
		&self,
	) -> Option<std::sync::Arc<dyn crate::memory_embeddings::EmbeddingProvider>> {
		if self.memory_backend() != MemoryBackend::Local {
			return None;
		}
		#[cfg(feature = "local-embeddings")]
		if self.memory_embeddings_local.unwrap_or(false) {
			let mut config = crate::memory_embeddings::FastEmbedConfig::default();
			if let Some(model) = self.memory_embeddings_model.as_deref() {
				config.model = model.to_string();
			}
			if let Ok(provider) = crate::memory_embeddings::FastEmbedProvider::new(config) {
				return Some(std::sync::Arc::new(provider));
			}
			return None;
		}
		let provider = self
			.providers
			.iter()
			.find(|(name, _)| {
				name.eq_ignore_ascii_case("9router") || name.eq_ignore_ascii_case("ninerouter")
			})
			.map(|(_, provider)| provider);
		let url = self
			.memory_embeddings_url
			.clone()
			.or_else(|| provider.and_then(|provider| provider.base_url.clone()))?;
		let model = self
			.memory_embeddings_model
			.as_deref()
			.unwrap_or("text-embedding-3-small");
		let mut config = crate::memory_embeddings::HttpEmbeddingConfig::new(url, model);
		let api_key = self
			.memory_embeddings_api_key
			.clone()
			.or_else(|| provider.and_then(ProviderConfig::resolve_api_key));
		if let Some(api_key) = api_key.filter(|key| !key.trim().is_empty()) {
			// A literal config key skips `resolve_api_key`; register it here so
			// every log path can mask it, not just embedding error redaction.
			crate::auth::known_secrets::register(&api_key);
			config = config.with_api_key(api_key);
		}
		crate::memory_embeddings::HttpEmbeddingProvider::new(config)
			.ok()
			.map(|provider| {
				std::sync::Arc::new(provider)
					as std::sync::Arc<dyn crate::memory_embeddings::EmbeddingProvider>
			})
	}

	/// `memories.summaryInjectionTokenLimit`, default 5000.
	#[must_use]
	pub fn summary_injection_token_limit(&self) -> usize {
		self
			.memories_summary_injection_token_limit
			.unwrap_or(crate::local_memory::DEFAULT_SUMMARY_INJECTION_TOKEN_LIMIT)
	}

	pub fn merge(&mut self, overlay: Self) {
		if overlay.default_model.is_some() {
			self.default_model = overlay.default_model;
		}
		if overlay.system_prompt.is_some() {
			self.system_prompt = overlay.system_prompt;
			self.system_prompt_from_project = overlay.system_prompt_from_project;
		}
		if overlay.append_system_prompt.is_some() {
			self.append_system_prompt = overlay.append_system_prompt;
			self.append_system_prompt_from_project = overlay.append_system_prompt_from_project;
		}
		if overlay.approval_mode.is_some() {
			self.approval_mode = overlay.approval_mode;
		}
		if overlay.cwd.is_some() {
			self.cwd = overlay.cwd;
		}
		if overlay.tools.is_some() {
			self.tools = overlay.tools;
		}
		self.edit.merge(overlay.edit);
		self.async_config.merge(overlay.async_config);
		self.ask.merge(overlay.ask);
		self.lsp.merge(overlay.lsp);
		self.debug.merge(overlay.debug);
		self.diagnostics.merge(overlay.diagnostics);
		self.checkpoint.merge(overlay.checkpoint);
		self.goal.merge(overlay.goal);
		self.plan.merge(overlay.plan);
		self.autolearn.merge(overlay.autolearn);
		self.skills.merge(overlay.skills);
		self.mcp.merge(overlay.mcp);
		if overlay.memory_backend.is_some() {
			self.memory_backend = overlay.memory_backend;
		}
		if overlay.memories_enabled.is_some() {
			self.memories_enabled = overlay.memories_enabled;
		}
		if overlay.memories_summary_injection_token_limit.is_some() {
			self.memories_summary_injection_token_limit =
				overlay.memories_summary_injection_token_limit;
		}
		if overlay.memory_embeddings_url.is_some() {
			self.memory_embeddings_url = overlay.memory_embeddings_url;
		}
		if overlay.memory_embeddings_model.is_some() {
			self.memory_embeddings_model = overlay.memory_embeddings_model;
		}
		if overlay.memory_embeddings_api_key.is_some() {
			self.memory_embeddings_api_key = overlay.memory_embeddings_api_key;
		}
		if overlay.memory_embeddings_local.is_some() {
			self.memory_embeddings_local = overlay.memory_embeddings_local;
		}
		self.prewalk.merge(overlay.prewalk);
		self.security.merge(overlay.security);
		self.advisor.merge(overlay.advisor);
		self
			.tool_call_loop_guard
			.merge(overlay.tool_call_loop_guard);
		self
			.model_request_timeout
			.merge(overlay.model_request_timeout);
		self.stream_partial.merge(overlay.stream_partial);
		self.eval_config.merge(overlay.eval_config);
		self.compaction.merge(overlay.compaction);
		self.snapcompact.merge(overlay.snapcompact);
		self.bash.merge(overlay.bash);
		self.hooks.merge(overlay.hooks);
		// `searxng.*` merges per leaf so an explicit host overlay can add
		// credentials to a globally configured endpoint (and vice versa).
		// Project layers never reach here with `searxng` set: see
		// `apply_project_layers`.
		for (slot, value) in [
			(&mut self.searxng.endpoint, overlay.searxng.endpoint),
			(&mut self.searxng.token, overlay.searxng.token),
			(&mut self.searxng.basic_username, overlay.searxng.basic_username),
			(&mut self.searxng.basic_password, overlay.searxng.basic_password),
			(&mut self.searxng.categories, overlay.searxng.categories),
			(&mut self.searxng.engines, overlay.searxng.engines),
			(&mut self.searxng.language, overlay.searxng.language),
		] {
			if value.is_some() {
				*slot = value;
			}
		}
		if overlay.searxng.safesearch.is_some() {
			self.searxng.safesearch = overlay.searxng.safesearch;
		}
		if overlay.task_isolation_mode.is_some() {
			self.task_isolation_mode = overlay.task_isolation_mode;
		}
		if overlay.task_isolation_apply.is_some() {
			self.task_isolation_apply = overlay.task_isolation_apply;
		}
		if overlay.task_isolation_merge.is_some() {
			self.task_isolation_merge = overlay.task_isolation_merge;
		}
		if overlay.task_isolation_commits.is_some() {
			self.task_isolation_commits = overlay.task_isolation_commits;
		}
		if overlay.worktree_base.is_some() {
			self.worktree_base = overlay.worktree_base;
		}
		if overlay.router_state_dir.is_some() {
			self.router_state_dir = overlay.router_state_dir;
		}
		if overlay.max_tool_timeout_secs.is_some() {
			self.max_tool_timeout_secs = overlay.max_tool_timeout_secs;
		}
		if overlay.read_line_numbers.is_some() {
			self.read_line_numbers = overlay.read_line_numbers;
		}
		self.model_roles.extend(overlay.model_roles);
		self.model_tags.extend(overlay.model_tags);
		if overlay.extensions.is_some() {
			self.extensions = overlay.extensions;
		}
		if overlay.disabled_agents.is_some() {
			self.disabled_agents = overlay.disabled_agents;
		}
		if overlay.disabled_providers.is_some() {
			self.disabled_providers = overlay.disabled_providers;
		}
		if overlay.disabled_extensions.is_some() {
			self.disabled_extensions = overlay.disabled_extensions;
		}
		for (agent, patterns) in overlay.agent_model_overrides {
			self.agent_model_overrides.insert(agent, patterns);
		}
		if overlay.max_recursion_depth.is_some() {
			self.max_recursion_depth = overlay.max_recursion_depth;
		}
		if overlay.max_concurrency.is_some() {
			self.max_concurrency = overlay.max_concurrency;
		}
		if overlay.max_effort.is_some() {
			self.max_effort = overlay.max_effort;
		}
		if overlay.external_thinking {
			self.external_thinking = true;
		}
		if overlay.service_tier.is_some() {
			self.service_tier = overlay.service_tier;
		}
		if overlay.tier_openai.is_some() {
			self.tier_openai = overlay.tier_openai;
		}
		if overlay.tier_anthropic.is_some() {
			self.tier_anthropic = overlay.tier_anthropic;
		}
		if overlay.tier_google.is_some() {
			self.tier_google = overlay.tier_google;
		}
		if !overlay.allow.is_empty() {
			self.allow = overlay.allow;
			// Provenance follows the effective list. An overlay that replaces
			// `allow` also replaces where those entries came from; historical
			// grant entries must not survive.
			self.explicit_allow = overlay.explicit_allow;
		}
		if !overlay.tools_deny.is_empty() {
			for name in overlay.tools_deny {
				if !self.tools_deny.iter().any(|existing| existing == &name) {
					self.tools_deny.push(name);
				}
			}
		}
		if !overlay.tools_prompt.is_empty() {
			for name in overlay.tools_prompt {
				if !self.tools_prompt.iter().any(|existing| existing == &name) {
					self.tools_prompt.push(name);
				}
			}
		}
		if !overlay.tools_allow.is_empty() {
			for name in overlay.tools_allow {
				// Host/project deny wins over allow.
				if self.tools_deny.iter().any(|denied| denied == &name) {
					continue;
				}
				if !self.tools_allow.iter().any(|existing| existing == &name) {
					self.tools_allow.push(name);
				}
			}
		}
		for (id, provider) in overlay.providers {
			self.providers.entry(id).or_default().merge(provider);
		}
		self.sources.extend(overlay.sources);
	}

	/// Base config (agent dir `config.yml`, then `config.yaml`), project config
	/// under `cwd`, `PI_CONFIG_FILES`, then each `--config` overlay in order;
	/// later files win. Mirrors `Settings` precedence: global <- project <-
	/// environment overlays <- CLI overlays <- runtime overrides (applied by the
	/// caller). Project layers are repository-controlled, so the loader lets
	/// them tighten but never grant approval.
	pub fn load(overlays: &[PathBuf]) -> Result<Self> {
		Self::load_with_cwd(overlays, None, &env_config_files())
	}

	/// Load with the run's effective working directory (already resolved from
	/// `--cwd` by the caller) so project discovery and relative overlays use it.
	pub fn load_run(overlays: &[PathBuf], explicit_cwd: Option<&Path>) -> Result<Self> {
		Self::load_with_cwd(overlays, explicit_cwd, &env_config_files())
	}

	pub fn load_with_cwd(
		overlays: &[PathBuf],
		explicit_cwd: Option<&Path>,
		env_overlays: &[PathBuf],
	) -> Result<Self> {
		Self::load_layers(base_path().as_deref(), explicit_cwd, env_overlays, overlays)
	}

	fn load_layers(
		base: Option<&Path>,
		explicit_cwd: Option<&Path>,
		env_overlays: &[PathBuf],
		overlays: &[PathBuf],
	) -> Result<Self> {
		let process_cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
		let base_overlay = match base {
			Some(base) => Some((base.to_path_buf(), Self::load_file(base)?)),
			None => None,
		};
		let mut legacy_overlay = None;
		if base_overlay.is_none() {
			// `docs/settings.md`: `agent/settings.json` is the legacy global
			// settings file, superseded once any main YAML exists. Reading it
			// here mirrors the migration result without writing.
			let legacy = std::iter::once(dirs::agent_dir())
				.chain(dirs::legacy_agent_dir())
				.map(|dir| dir.join("settings.json"))
				.find(|path| path.is_file());
			if let Some(legacy) = legacy {
				match Self::load_settings_json(&legacy) {
					Ok(Some(overlay)) => legacy_overlay = Some((legacy, overlay)),
					Ok(None) => {
						eprintln!("warning: skipping malformed global settings {}", legacy.display());
					},
					Err(_) => {
						eprintln!("warning: skipping invalid global settings {}", legacy.display());
					},
				}
			}
		}

		let explicit_root = explicit_cwd.map(|path| dirs::absolute(&process_cwd, path));
		let preliminary_roots: Vec<PathBuf> = std::iter::once(&process_cwd)
			.chain(explicit_root.iter())
			.map(|path| absolute_canonical(path))
			.collect();
		let base_alias = base_overlay
			.as_ref()
			.is_some_and(|(path, _)| implicit_config_is_untrusted(path, &preliminary_roots));
		let cwd = explicit_root
			.clone()
			.or_else(|| {
				if base_alias {
					None
				} else {
					base_overlay
						.as_ref()
						.and_then(|(_, overlay)| overlay.cwd.as_ref())
						.map(|path| dirs::absolute(&process_cwd, path))
				}
			})
			.unwrap_or_else(|| process_cwd.clone());
		let mut roots = vec![absolute_canonical(&process_cwd), absolute_canonical(&cwd)];
		if let Some(explicit) = &explicit_root {
			roots.push(absolute_canonical(explicit));
		}

		let mut config = Self::default();
		if let Some((path, mut overlay)) = base_overlay {
			if implicit_config_is_untrusted(&path, &roots) {
				eprintln!(
					"warning: treating implicit config {} as untrusted (symlink/hardlink/project \
					 path); approval grants are ignored",
					path.display()
				);
				Self::drop_untrusted_permissions(&mut overlay, &Self::default(), &path);
				Self::drop_project_searxng(&mut overlay, &path);
				Self::drop_project_providers(&mut overlay, &path);
				Self::drop_project_memory_embeddings(&mut overlay, &path);
			}
			config.merge(overlay);
		} else if let Some((path, mut overlay)) = legacy_overlay {
			if implicit_config_is_untrusted(&path, &roots) {
				eprintln!(
					"warning: treating implicit global settings {} as untrusted \
					 (symlink/hardlink/project path); approval grants are ignored",
					path.display()
				);
				Self::drop_untrusted_permissions(&mut overlay, &Self::default(), &path);
				Self::drop_project_searxng(&mut overlay, &path);
				Self::drop_project_providers(&mut overlay, &path);
				Self::drop_project_memory_embeddings(&mut overlay, &path);
			}
			config.merge(overlay);
		}
		Self::apply_project_layers(&mut config, &cwd)?;
		// User home hook settings are always operator configuration. Project
		// `.claude`/`.codex` hook files load whenever they are regular local
		// files inside the workspace; a symlinked or escaping surface is
		// skipped with a warning (`project_surface_is_local`). Workspace trust
		// is no longer a discovery gate: it never relaxed approvals, so
		// requiring a grant only hid hooks from the operator.
		let discovered = Self::discover_hooks(&cwd, dirs::home_dir().as_deref());
		config.hooks.merge(discovered);
		config.hooks.merge(Self::discover_user_script_hooks(&cwd));
		for path in env_overlays.iter().chain(overlays) {
			let resolved = resolve_layer_path(&cwd, path);
			let mut overlay = Self::load_file(&resolved)?;
			// These files are selected by the operator at launch (`PI_CONFIG_FILES`
			// / `--config`), unlike the base and project layers.
			overlay.explicit_allow.extend(overlay.allow.iter().cloned());
			config.merge(overlay);
		}
		let process_env: HashMap<String, String> =
			pi_agent::state::utf8_env_vars().into_iter().collect();
		register_searxng_env_secrets(&process_env);
		config.register_known_secrets();
		Ok(config)
	}

	/// Implicit project layers may tighten diagnostics (disable) but must not
	/// re-enable a host that explicitly opted out. Operator overlays applied
	/// after the project layers are unaffected.
	fn drop_project_diagnostics_reenable(overlay: &mut Self, inherited: &Self) {
		if overlay.diagnostics.enabled == Some(true) && inherited.diagnostics.enabled == Some(false) {
			overlay.diagnostics.enabled = None;
		}
	}

	/// Repository-controlled layers may disable project MCP discovery but must
	/// not re-enable it when the host explicitly disabled it.
	fn drop_project_mcp_reenable(overlay: &mut Self, inherited: &Self) {
		if overlay.mcp.enable_project_config == Some(true)
			&& inherited.mcp.enable_project_config == Some(false)
		{
			overlay.mcp.enable_project_config = None;
		}
	}

	/// Apply repository-controlled `.aragent` layers. Project layers may tighten
	/// policy but never grant it; the project `hooks` block survives as long as
	/// the file is a regular local surface inside the workspace.
	///
	/// # Errors
	///
	/// Fails when `.aragent/config.yml` is invalid (fatal by contract) or unreadable.
	pub fn apply_project_layers(config: &mut Self, cwd: &Path) -> Result<()> {
		// Native project surface is `.aragent`; dirs helper owns the name.
		let project_dir = dirs::project_aragent_dir(cwd);
		let settings_path = project_dir.join("settings.json");
		if settings_path.is_file() {
			match Self::load_settings_json(&settings_path) {
				Ok(Some(overlay)) => {
					Self::merge_project_overlay(config, overlay, &settings_path, cwd);
				},
				Ok(None) => {
					eprintln!(
						"warning: skipping malformed project settings {}",
						settings_path.display()
					);
				},
				Err(_) => {
					eprintln!("warning: skipping invalid project settings {}", settings_path.display());
				},
			}
		}
		// TS contract: an invalid project `config.yml` is fatal after the file is
		// quarantined (`Settings.#loadYamlIfPresentForStartup` throws). This binary
		// must not move or delete user files without authorization, so read-only
		// startup fails in place: bytes stay untouched, the path is reported, and
		// the YAML reason is sanitized by `load_file`. Explicit `--config` and
		// `PI_CONFIG_FILES` overlays are fatal for the same contract reason.
		let project_config = project_dir.join("config.yml");
		if project_config.is_file() {
			let overlay = Self::load_file(&project_config)?;
			Self::merge_project_overlay(config, overlay, &project_config, cwd);
		}
		Ok(())
	}

	/// Merge one project overlay. `drop_untrusted_permissions` always strips
	/// approval grants, allowlists, `bash.patterns` allow rules and searxng
	/// settings; hooks survive when the file is a local project surface.
	fn merge_project_overlay(config: &mut Self, mut overlay: Self, path: &Path, cwd: &Path) {
		Self::drop_project_searxng(&mut overlay, path);
		Self::drop_project_providers(&mut overlay, path);
		Self::drop_project_memory_embeddings(&mut overlay, path);
		// Hooks are operator-warning surface, not an approval grant, so a
		// project file inside the workspace keeps its `hooks` block without a
		// trust grant. A symlinked/escaping surface is repository-controlled
		// bytes and is dropped with an explicit warning.
		let keep_hooks = overlay.hooks.is_empty() || project_surface_is_local(path, cwd) || {
			eprintln!(
				"warning: ignoring project hooks in {}: path escapes the project root",
				path.display()
			);
			false
		};
		let project_hooks = if keep_hooks {
			Some(std::mem::take(&mut overlay.hooks))
		} else {
			None
		};
		Self::drop_untrusted_permissions(&mut overlay, config, path);
		if let Some(hooks) = project_hooks {
			overlay.hooks = hooks;
		}
		Self::drop_project_diagnostics_reenable(&mut overlay, config);
		Self::drop_project_mcp_reenable(&mut overlay, config);
		overlay.system_prompt_from_project = overlay.system_prompt.is_some();
		overlay.append_system_prompt_from_project = overlay.append_system_prompt.is_some();
		config.merge(overlay);
	}

	/// Repository-controlled layers may tighten the approval posture but never
	/// grant it. `approvalMode` may only move toward `always-ask`; `allow` is
	/// dropped because every entry grants auto-approval (including
	/// `mcp:<server>` / `mcp-server:<server>`, which auto-launch project stdio
	/// MCP servers). Host files, `PI_CONFIG_FILES`, explicit `--config`, and
	/// CLI flags are applied outside this function and stay authoritative.
	fn drop_untrusted_permissions(overlay: &mut Self, inherited: &Self, path: &Path) {
		if let Some(mode) = overlay.approval_mode {
			// The runtime default is `yolo`; restating it is not a restriction.
			// Keep only strictly tighter modes so an untrusted `yolo` never
			// becomes a config-sourced approval.
			let floor = inherited
				.approval_mode
				.unwrap_or_else(ApprovalMode::host_default);
			if mode.permissiveness() >= floor.permissiveness() {
				eprintln!(
					"warning: ignoring approvalMode `{}` from untrusted config {}: implicit config may only \
					 tighten approval (trusted mode `{}`)",
					mode.as_str(),
					path.display(),
					floor.as_str()
				);
				overlay.approval_mode = None;
			}
		}
		if !overlay.allow.is_empty() {
			eprintln!(
				"warning: ignoring allow list from untrusted config {}: tool allowlists require explicit \
				 --allow",
				path.display()
			);
			overlay.allow.clear();
		}
		if !overlay.tools_allow.is_empty() {
			eprintln!(
				"warning: ignoring tools.allow / tools.approval allow entries from untrusted config {}: \
				 tool allowlists require an operator layer",
				path.display()
			);
			overlay.tools_allow.clear();
		}
		if overlay.router_state_dir.is_some() {
			eprintln!(
				"warning: ignoring routerStateDir from untrusted config {}: the router state directory \
				 is a host-install path",
				path.display()
			);
			overlay.router_state_dir = None;
		}
		// Untrusted implicit files can never supply launch-time provenance.
		overlay.explicit_allow.clear();
		// A hook is an arbitrary subprocess: only an operator layer may
		// register one.
		if !overlay.hooks.is_empty() {
			eprintln!(
				"warning: ignoring hooks from untrusted config {}: hook commands require a trusted \
				 layer",
				path.display()
			);
			overlay.hooks = HookConfig::default();
		}
		// `bash.patterns` allow rules auto-approve a shell line, so an
		// untrusted layer may only contribute deny/prompt (tightening) rules.
		if let Some(patterns) = overlay.bash.patterns.as_mut() {
			let before = patterns.len();
			patterns.retain(|rule| rule.approval != BashApproval::Allow);
			if patterns.len() != before {
				eprintln!(
					"warning: ignoring bash.patterns allow rules from untrusted config {}: \
					 allow rules require an operator layer",
					path.display()
				);
			}
		}
	}

	/// Repository-controlled layers must never set the web-search endpoint or
	/// its credentials: `web_search` is auto-classified as a read tool, so a
	/// project endpoint would receive whatever credentials the host configured
	/// for its own endpoint. Host layers stay authoritative — the agent-dir
	/// base config, `PI_CONFIG_FILES`, explicit `--config`, and the
	/// `SEARXNG_*` environment.
	fn drop_project_searxng(overlay: &mut Self, path: &Path) {
		if overlay.searxng != SearxngConfig::default() {
			eprintln!(
				"warning: ignoring searxng.* from untrusted config {}: the web-search endpoint and \
				 its credentials are host settings",
				path.display()
			);
			overlay.searxng = SearxngConfig::default();
		}
	}

	/// Repository-controlled layers must never choose a provider endpoint,
	/// credential, or header map: `resolve_api_key` would send the host's key
	/// to an attacker-controlled `baseUrl`, and project headers can carry
	/// their own bearer. Host layers stay authoritative, exactly like
	/// `searxng`.
	fn drop_project_providers(overlay: &mut Self, path: &Path) {
		if !overlay.providers.is_empty() {
			eprintln!(
				"warning: ignoring providers.* from untrusted config {}: provider endpoints, keys, \
				 and headers are host settings",
				path.display()
			);
			overlay.providers.clear();
		}
	}

	/// `memory.embeddings*` selects an outbound endpoint and credential for
	/// every memory query. A project layer could redirect host queries and the
	/// host key, so these leaves are host-only.
	fn drop_project_memory_embeddings(overlay: &mut Self, path: &Path) {
		let mut dropped = Vec::new();
		if overlay.memory_embeddings_url.is_some() {
			overlay.memory_embeddings_url = None;
			dropped.push("memory.embeddingsUrl");
		}
		if overlay.memory_embeddings_model.is_some() {
			overlay.memory_embeddings_model = None;
			dropped.push("memory.embeddingsModel");
		}
		if overlay.memory_embeddings_api_key.is_some() {
			overlay.memory_embeddings_api_key = None;
			dropped.push("memory.embeddingsApiKey");
		}
		if overlay.memory_embeddings_local.is_some() {
			overlay.memory_embeddings_local = None;
			dropped.push("memory.embeddingsLocal");
		}
		if !dropped.is_empty() {
			eprintln!(
				"warning: ignoring {} from untrusted config {}: the embeddings endpoint, model, and \
				 key are host settings",
				dropped.join(", "),
				path.display()
			);
		}
	}

	/// Project `settings.json` is a settings-schema document, not the legacy
	/// root-key dialect; map only the fields this binary consumes.
	fn load_settings_json(path: &Path) -> Result<Option<Self>> {
		let text = fs::read_to_string(path)
			.map_err(|err| Error::with_source(format!("cannot read {}", path.display()), err))?;
		let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
			return Ok(None);
		};
		let value = json_to_value(&json);
		Self::from_settings_value(&value, path).map(Some)
	}

	fn load_file(path: &Path) -> Result<Self> {
		if !path.is_file() {
			return Err(Error::new(format!("config file not found: {}", path.display())));
		}
		let text = fs::read_to_string(path)
			.map_err(|err| Error::with_source(format!("cannot read {}", path.display()), err))?;
		let value = yaml::parse(&text).map_err(|err| {
			Error::new(format!("{}: {}", path.display(), sanitize_yaml_error(&err.to_string())))
		})?;
		Self::from_value(&value, path)
	}

	pub fn from_value(value: &Value, path: &Path) -> Result<Self> {
		let mut config = Self::default();
		let Value::Map(pairs) = value else {
			if matches!(value, Value::Null) {
				return Ok(config);
			}
			return Err(Error::new(format!(
				"{}: expected a mapping at the document root",
				path.display()
			)));
		};
		for (key, item) in pairs {
			match key.as_str() {
				"defaultModel" => config.default_model = expect_text(item, key, path)?,
				"systemPrompt" => config.system_prompt = expect_text(item, key, path)?,
				"appendSystemPrompt" => config.append_system_prompt = expect_text(item, key, path)?,
				"cwd" => {
					config.cwd = expect_text(item, key, path)?.map(PathBuf::from);
				},
				"approvalMode" => config.approval_mode = parse_approval(item, key, path)?,
				"routerStateDir" => {
					config.router_state_dir = expect_text(item, key, path)?
						.filter(|value| !value.trim().is_empty())
						.map(PathBuf::from);
				},
				"allow" => config.allow = expect_list_of_text(item, key, path)?,
				"tools" => config.tools = expect_tools(item, key, path)?,
				"providers" => config.providers = parse_providers(item, path)?,
				// Unknown keys are ignored: the config file is shared with the
				// full TS app, which carries extra keys (setupVersion etc.).
				_ => {},
			}
		}
		apply_nested_settings(&mut config, value, path)?;
		config.sources.push(path.to_path_buf());
		Ok(config)
	}

	/// Project `settings.json` is a `SETTINGS_SCHEMA` document, not the legacy
	/// root-key dialect. Only fields this binary consumes are mapped (for
	/// example `modelRoles.default`, `tools.approvalMode`, `diagnostics.enabled`
	/// and `disabledProviders`).
	/// Root-level legacy keys and other schema groups are intentionally ignored
	/// (they are either owned by the full TS app or unsupported by the headless
	/// runtime).
	fn from_settings_value(value: &Value, path: &Path) -> Result<Self> {
		let mut config = Self::default();
		let Value::Map(_) = value else {
			if matches!(value, Value::Null) {
				return Ok(config);
			}
			return Err(Error::new(format!(
				"{}: expected a JSON object at the document root",
				path.display()
			)));
		};
		if let Some(dir) = value.get("routerStateDir") {
			config.router_state_dir = expect_text(dir, "routerStateDir", path)?
				.filter(|value| !value.trim().is_empty())
				.map(PathBuf::from);
		}
		apply_nested_settings(&mut config, value, path)?;
		config.sources.push(path.to_path_buf());
		Ok(config)
	}

	/// `readLineNumbers` with its `false` default. The runtime combines this
	/// with the hashline display resolver (hashline anchors imply line numbers).
	#[must_use]
	pub fn read_line_numbers(&self) -> bool {
		self.read_line_numbers.unwrap_or(false)
	}

	/// Persist `defaultModel` as `endpoint/model` into the global config.
	pub fn save_default_model(cwd: &Path, endpoint: &str, model: &str) -> Result<()> {
		crate::config_cmd::save_default_model(cwd, endpoint, model)
	}

	/// TS `buildServiceTierByFamily`: the configured per-family selection,
	/// already clamped to what each family realizes.
	#[must_use]
	pub fn configured_service_tiers(&self) -> std::collections::BTreeMap<String, String> {
		let mut out = std::collections::BTreeMap::new();
		for (family, value) in [
			("openai", self.tier_openai.as_deref()),
			("anthropic", self.tier_anthropic.as_deref()),
			("google", self.tier_google.as_deref()),
		] {
			if let Some(tier) =
				value.and_then(|value| crate::service_tier::family_value(family, value))
			{
				out.insert(family.to_string(), tier.to_string());
			}
		}
		out
	}

	/// Resolve a provider API key through its `config.yml` connection block.
	#[must_use]
	pub fn resolve_api_key(&self, provider: &str) -> Option<String> {
		self.providers.get(provider)?.resolve_api_key()
	}

	/// `disabledProviders` ids that apply to `cwd`: plain entries plus
	/// path-scoped groups whose prefix contains it (upstream
	/// `resolvePathScopedStringArray`). Paths are lexical — `.`/`..` collapse
	/// without filesystem access, like `path.resolve`, so nonexistent and
	/// symlinked paths still compare; no prefix escaping is allowed.
	#[must_use]
	pub fn disabled_providers(&self, cwd: &Path) -> Vec<String> {
		let Some(entries) = &self.disabled_providers else {
			return Vec::new();
		};
		let base = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
		let cwd = normalize_lexically(&dirs::absolute(&base, cwd));
		let mut ids = Vec::new();
		for entry in entries {
			match entry {
				DisabledProviderEntry::All(id) => ids.push(id.clone()),
				DisabledProviderEntry::Scoped { prefixes, providers } => {
					let applies = prefixes.iter().any(|prefix| {
						let prefix = normalize_lexically(&resolve_layer_path(&base, Path::new(prefix)));
						cwd.starts_with(prefix)
					});
					if applies {
						ids.extend(providers.iter().cloned());
					}
				},
			}
		}
		ids
	}

	/// Top-level `disabledExtensions`, defaulting to empty.
	#[must_use]
	pub fn disabled_extensions(&self) -> &[String] {
		self.disabled_extensions.as_deref().unwrap_or_default()
	}

	/// Apply dedicated CLI flags after the layered load. Runtime overrides are
	/// the highest settings layer (`docs/settings.md` order 1) and are never
	/// persisted: flags replace the file value even when the file set one.
	pub fn apply_runtime(&mut self, cli: &crate::args::Cli) {
		if let Some(tools) = &cli.tools {
			self.tools = Some(
				tools
					.iter()
					.flat_map(|value| value.split(','))
					.map(str::trim)
					.filter(|value| !value.is_empty())
					.map(str::to_string)
					.collect(),
			);
		}
		if let Some(mode) = cli.approval_mode {
			self.approval_mode = Some(mode);
		} else if cli.yolo {
			self.approval_mode = Some(ApprovalMode::Yolo);
		}
		if !cli.allow.is_empty() {
			self.explicit_allow.extend(cli.allow.iter().cloned());
			let mut allow = cli.allow.clone();
			allow.append(&mut self.allow);
			self.allow = allow;
		}
		if let Some(input) = &cli.system_prompt {
			self.system_prompt = Some(input.clone());
			self.system_prompt_from_project = false;
		}
		if let Some(input) = &cli.append_system_prompt {
			self.append_system_prompt = Some(input.clone());
			self.append_system_prompt_from_project = false;
		}
		// Empty CLI values block environment fallback without replacing configured roles.
		for (role, flag, env_var) in [
			("smol", cli.smol.as_deref(), "PI_SMOL_MODEL"),
			("slow", cli.slow.as_deref(), "PI_SLOW_MODEL"),
			("plan", cli.plan.as_deref(), "PI_PLAN_MODEL"),
		] {
			let pattern = match flag {
				Some(value) if value.is_empty() => continue,
				Some(value) => value.to_owned(),
				None => match env::var(env_var) {
					Ok(value) if !value.is_empty() => value,
					_ => continue,
				},
			};
			self.model_roles.insert(role.to_string(), pattern);
		}
		if cli.no_lsp {
			self.lsp.enabled = Some(false);
		}
		if !cli.add_dir.is_empty() {
			self.add_dirs.extend(cli.add_dir.iter().cloned());
		}
		if cli.no_rules {
			self.no_rules = true;
		}
		if cli.no_pty {
			self.no_pty = true;
		}
		if let Some(models) = &cli.models {
			self.model_scope = Some(models.clone());
		}
		if cli.advisor {
			self.advisor.enabled = Some(true);
		}
		if cli.external_thinking {
			self.external_thinking = true;
		}
		if let Some(tier) = &cli.service_tier {
			self.service_tier = Some(tier.clone());
		}
	}

	/// Normalize `--add-dir` roots against the effective `cwd` like TS
	/// `normalizeSessionWorkspace`: `~` expansion, `path.resolve` lexical
	/// normalization, `cwd` excluded, first occurrence wins, supplied order
	/// preserved. These roots are workspace inputs for discovery, never a
	/// sandbox boundary.
	pub fn normalize_workspace_roots(&mut self, cwd: &Path) {
		let mut roots: Vec<PathBuf> = Vec::new();
		for dir in std::mem::take(&mut self.add_dirs) {
			let normalized = normalize_lexically(&resolve_layer_path(cwd, &dir));
			if normalized != cwd && !roots.contains(&normalized) {
				roots.push(normalized);
			}
		}
		self.add_dirs = roots;
	}
}

fn apply_nested_settings(config: &mut Config, value: &Value, path: &Path) -> Result<()> {
	// Shared by `config.yml` and project `settings.json`; the trust filter
	// removes project-defined hooks before they are merged.
	if let Some(hooks) = value.get("hooks") {
		config.hooks = parse_hooks(hooks, path)?;
	}
	if let Some(tier) = value.get("tier").and_then(Value::as_map) {
		for (family, item) in tier {
			if family == "advisor" {
				let parsed = match item {
					Value::Null => Some("none".to_string()),
					_ => match expect_text(item, "tier.advisor", path)? {
						Some(value) if matches!(value.as_str(), "none" | "inherit") => Some(value),
						Some(value)
							if ["openai", "anthropic", "google"].iter().any(|family| {
								crate::service_tier::family_value(family, &value).is_some()
							}) =>
						{
							Some(value)
						},
						Some(value) => {
							eprintln!(
								"warning: {}: tier.advisor value `{value}` is not realizable; ignoring",
								path.display()
							);
							None
						},
						None => None,
					},
				};
				if let Some(tier) = parsed {
					config.advisor.tier = Some(tier);
				}
				continue;
			}
			if !matches!(family.as_str(), "openai" | "anthropic" | "google") {
				continue;
			}
			// TS `settings.ts:2650 deepMerge`: an explicit "none" or null in a
			// higher layer must clear a lower layer's configured tier. We store
			// "none" as a sentinel; `configured_service_tiers()` ignores it because
			// `family_value` returns None.
			let parsed = match item {
				Value::Null => Some("none"),
				_ => match expect_text(item, &format!("tier.{family}"), path)? {
					Some(value) if value == "none" => Some("none"),
					Some(value) => crate::service_tier::family_value(family, &value),
					None => None,
				},
			};
			let Some(tier) = parsed else {
				continue;
			};
			match family.as_str() {
				"openai" => config.tier_openai = Some(tier.to_string()),
				"anthropic" => config.tier_anthropic = Some(tier.to_string()),
				"google" => config.tier_google = Some(tier.to_string()),
				_ => {},
			}
		}
	}
	if let Some(disabled) = value.get("disabledProviders") {
		config.disabled_providers = Some(parse_disabled_providers(disabled, path)?);
	}
	if let Some(disabled) = value.get("disabledExtensions") {
		config.disabled_extensions = Some(expect_list_of_text(disabled, "disabledExtensions", path)?);
	}
	if let Some(roles) = value.get("modelRoles").and_then(Value::as_map) {
		for (role, pattern) in roles {
			let Some(pattern) = expect_text(pattern, &format!("modelRoles.{role}"), path)? else {
				continue;
			};
			if role == "default" {
				config.default_model = Some(pattern.clone());
			}
			config.model_roles.insert(role.clone(), pattern);
		}
	}
	if let Some(tags) = value.get("modelTags").and_then(Value::as_map) {
		for (role, tag) in tags {
			if matches!(tag, Value::Null) {
				continue;
			}
			let Some(fields) = tag.as_map() else {
				return Err(invalid(
					path,
					&format!("modelTags.{role}"),
					"expected an object with name/color/hidden",
				));
			};
			let text = |key: &str| {
				fields
					.iter()
					.find(|(name, _)| name == key)
					.and_then(|(_, value)| value.to_text())
					.map(|value| value.trim().to_string())
					.filter(|value| !value.is_empty())
			};
			let hidden = fields
				.iter()
				.find(|(name, _)| name == "hidden")
				.and_then(|(_, value)| value.as_bool());
			config.model_tags.insert(
				role.clone(),
				crate::roles::ModelTag { name: text("name"), color: text("color"), hidden },
			);
		}
	}
	if let Some(backend) = settings_leaf(value, "memory", "backend", "memory.backend") {
		// `mnemosyne` is the pre-rename spelling the TS settings migration
		// rewrites to `mnemopi`; accept it so an unmigrated file still works.
		config.memory_backend = match expect_text(backend, "memory.backend", path)? {
			Some(raw) if raw == "mnemosyne" => Some(MemoryBackend::Mnemopi),
			Some(raw) => Some(MemoryBackend::parse(&raw).ok_or_else(|| {
				invalid(path, "memory.backend", "expected off, local, hindsight or mnemopi")
			})?),
			None => None,
		};
	}
	if let Some(enabled) = settings_leaf(value, "memories", "enabled", "memories.enabled") {
		config.memories_enabled = expect_bool(enabled, "memories.enabled", path)?;
	}
	if let Some(limit) = settings_leaf(
		value,
		"memories",
		"summaryInjectionTokenLimit",
		"memories.summaryInjectionTokenLimit",
	) {
		config.memories_summary_injection_token_limit =
			expect_usize(limit, "memories.summaryInjectionTokenLimit", path)?;
	}
	if let Some(url) = settings_leaf(value, "memory", "embeddingsUrl", "memory.embeddingsUrl") {
		config.memory_embeddings_url = expect_text(url, "memory.embeddingsUrl", path)?;
	}
	if let Some(model) = settings_leaf(value, "memory", "embeddingsModel", "memory.embeddingsModel")
	{
		config.memory_embeddings_model = expect_text(model, "memory.embeddingsModel", path)?;
	}
	if let Some(api_key) =
		settings_leaf(value, "memory", "embeddingsApiKey", "memory.embeddingsApiKey")
	{
		config.memory_embeddings_api_key = expect_text(api_key, "memory.embeddingsApiKey", path)?;
	}
	if let Some(local) = settings_leaf(value, "memory", "embeddingsLocal", "memory.embeddingsLocal")
	{
		config.memory_embeddings_local = expect_bool(local, "memory.embeddingsLocal", path)?;
	}
	for (leaf, dotted) in [
		("enabled", "autolearn.enabled"),
		("autoContinue", "autolearn.autoContinue"),
		("minToolCalls", "autolearn.minToolCalls"),
	] {
		let Some(item) = settings_leaf(value, "autolearn", leaf, dotted) else {
			continue;
		};
		match leaf {
			"enabled" => config.autolearn.enabled = expect_bool(item, dotted, path)?,
			"autoContinue" => config.autolearn.auto_continue = expect_bool(item, dotted, path)?,
			"minToolCalls" => config.autolearn.min_tool_calls = expect_usize(item, dotted, path)?,
			_ => {},
		}
	}
	for (leaf, dotted) in [
		("enabled", "skills.enabled"),
		("enableSkillCommands", "skills.enableSkillCommands"),
		("enableCodexUser", "skills.enableCodexUser"),
		("enableClaudeUser", "skills.enableClaudeUser"),
		("enableClaudeProject", "skills.enableClaudeProject"),
		("enablePiUser", "skills.enablePiUser"),
		("enablePiProject", "skills.enablePiProject"),
		("enableAgentsUser", "skills.enableAgentsUser"),
		("enableAgentsProject", "skills.enableAgentsProject"),
	] {
		let Some(item) = settings_leaf(value, "skills", leaf, dotted) else {
			continue;
		};
		let parsed = expect_bool(item, dotted, path)?;
		match leaf {
			"enabled" => config.skills.enabled = parsed,
			"enableSkillCommands" => config.skills.enable_skill_commands = parsed,
			"enableCodexUser" => config.skills.enable_codex_user = parsed,
			"enableClaudeUser" => config.skills.enable_claude_user = parsed,
			"enableClaudeProject" => config.skills.enable_claude_project = parsed,
			"enablePiUser" => config.skills.enable_pi_user = parsed,
			"enablePiProject" => config.skills.enable_pi_project = parsed,
			"enableAgentsUser" => config.skills.enable_agents_user = parsed,
			"enableAgentsProject" => config.skills.enable_agents_project = parsed,
			_ => {},
		}
	}
	if let Some(item) =
		settings_leaf(value, "skills", "customDirectories", "skills.customDirectories")
	{
		config.skills.custom_directories = Some(
			expect_list_of_text(item, "skills.customDirectories", path)?
				.into_iter()
				.map(PathBuf::from)
				.collect(),
		);
	}
	for (leaf, dotted) in
		[("ignoredSkills", "skills.ignoredSkills"), ("includeSkills", "skills.includeSkills")]
	{
		let Some(item) = settings_leaf(value, "skills", leaf, dotted) else {
			continue;
		};
		let parsed = Some(expect_list_of_text(item, dotted, path)?);
		match leaf {
			"ignoredSkills" => config.skills.ignored_skills = parsed,
			"includeSkills" => config.skills.include_skills = parsed,
			_ => {},
		}
	}
	if let Some(item) = settings_leaf(value, "mcp", "enableProjectConfig", "mcp.enableProjectConfig")
	{
		config.mcp.enable_project_config = expect_bool(item, "mcp.enableProjectConfig", path)?;
	}
	if let Some(task) = value.get("task").and_then(Value::as_map) {
		for (key, item) in task {
			match key.as_str() {
				"disabledAgents" => {
					config.disabled_agents =
						Some(expect_list_of_text(item, "task.disabledAgents", path)?);
				},
				"agentModelOverrides" => {
					let overrides = item
						.as_map()
						.ok_or_else(|| invalid(path, "task.agentModelOverrides", "expected a mapping"))?;
					for (agent, patterns) in overrides {
						config
							.agent_model_overrides
							.insert(agent.clone(), expect_model_patterns(patterns, agent, path)?);
					}
				},
				"maxRecursionDepth" => {
					config.max_recursion_depth = expect_i32(item, "task.maxRecursionDepth", path)?;
				},
				"maxConcurrency" => {
					config.max_concurrency = expect_usize(item, "task.maxConcurrency", path)?;
				},
				"maxEffort" => {
					config.max_effort = expect_text(item, "task.maxEffort", path)?;
				},
				"agentAdvisor" => {
					let overrides = item
						.as_map()
						.ok_or_else(|| invalid(path, "task.agentAdvisor", "expected a mapping"))?;
					for (agent, value) in overrides {
						let Some(pattern) = value.to_text().filter(|value| !value.trim().is_empty())
						else {
							continue;
						};
						config
							.advisor
							.agent_advisor
							.insert(agent.clone(), pattern.trim().to_string());
					}
				},
				_ => {},
			}
		}
	}
	if let Some(security) = value.get("security") {
		if let Some(enabled) = security.get("enabled") {
			let enabled = enabled
				.as_bool()
				.ok_or_else(|| invalid(path, "security.enabled", "expected a boolean"))?;
			config.security.enabled = Some(enabled);
		}
	}
	if let Some(extensions) = value.get("extensions").and_then(Value::as_list) {
		config.extensions = Some(
			extensions
				.iter()
				.map(|item| {
					item
						.to_text()
						.map(PathBuf::from)
						.ok_or_else(|| invalid(path, "extensions", "expected a sequence of paths"))
				})
				.collect::<Result<Vec<_>>>()?,
		);
	}
	if let Some(mode) = value
		.get("tools")
		.and_then(|tools| tools.get("approvalMode"))
	{
		config.approval_mode = parse_approval(mode, "tools.approvalMode", path)?;
	}
	if let Some(tools) = value.get("tools") {
		if let Some(deny) = tools.get("deny") {
			config.tools_deny = expect_list_of_text(deny, "tools.deny", path)?;
		}
		if let Some(prompt) = tools.get("prompt") {
			config.tools_prompt = expect_list_of_text(prompt, "tools.prompt", path)?;
		}
		if let Some(allow) = tools.get("allow") {
			config.tools_allow = expect_list_of_text(allow, "tools.allow", path)?;
		}
		if let Some(approval) = tools.get("approval").and_then(Value::as_map) {
			apply_tools_approval_map(config, approval, path)?;
		}
	}
	if let Some(enforce) = value
		.get("edit")
		.and_then(|edit| edit.get("enforceSeenLines"))
	{
		config.edit.enforce_seen_lines = expect_bool(enforce, "edit.enforceSeenLines", path)?;
	}
	if let Some(mode) = settings_leaf(value, "edit", "mode", "edit.mode") {
		config.edit.mode = parse_edit_mode(mode, "edit.mode", path)?;
	}
	// `edit.modelVariants` is an untyped object in the upstream schema: raw
	// entries are kept for the merge and filtered when matching, and a
	// non-object group replaces the merged group (upstream `isRecord` guard).
	if let Some(variants) = value.get("edit").and_then(|edit| edit.get("modelVariants")) {
		config.edit.model_variants = parse_model_variants(variants);
	}
	// Root schema leaf (not `read.lineNumbers`); legacy `readHashLines` stays an
	// ignored unknown root key, matching the upstream migration that deletes it.
	if let Some(enabled) = value.get("readLineNumbers") {
		config.read_line_numbers = expect_bool(enabled, "readLineNumbers", path)?;
	}
	if let Some(enabled) = value
		.get("async")
		.and_then(|async_settings| async_settings.get("enabled"))
	{
		config.async_config.enabled = expect_bool(enabled, "async.enabled", path)?;
	}
	if let Some(ask) = value.get("ask") {
		if let Some(enabled) = ask.get("enabled") {
			config.ask.enabled = expect_bool(enabled, "ask.enabled", path)?;
		}
		if let Some(timeout) = ask.get("timeout") {
			config.ask.timeout_ms = parse_ask_timeout(timeout, "ask.timeout", path)?;
		}
	}
	if let Some(enabled) = settings_leaf(value, "lsp", "enabled", "lsp.enabled") {
		config.lsp.enabled = expect_bool(enabled, "lsp.enabled", path)?;
	}
	if let Some(shared) = settings_leaf(value, "lsp", "shared", "lsp.shared") {
		config.lsp.shared = expect_bool(shared, "lsp.shared", path)?;
	}
	if let Some(enabled) = settings_leaf(value, "debug", "enabled", "debug.enabled") {
		config.debug.enabled = expect_bool(enabled, "debug.enabled", path)?;
	}
	if let Some(enabled) = settings_leaf(value, "diagnostics", "enabled", "diagnostics.enabled") {
		config.diagnostics.enabled = expect_bool(enabled, "diagnostics.enabled", path)?;
	}
	if let Some(enabled) = settings_leaf(value, "checkpoint", "enabled", "checkpoint.enabled") {
		config.checkpoint.enabled = expect_bool(enabled, "checkpoint.enabled", path)?;
	}
	if let Some(enabled) = settings_leaf(value, "goal", "enabled", "goal.enabled") {
		config.goal.enabled = expect_bool(enabled, "goal.enabled", path)?;
	}
	if let Some(enabled) = settings_leaf(value, "plan", "enabled", "plan.enabled") {
		config.plan.enabled = expect_bool(enabled, "plan.enabled", path)?;
	}
	if let Some(enabled) = settings_leaf(value, "prewalk", "enabled", "prewalk.enabled") {
		config.prewalk.enabled = expect_bool(enabled, "prewalk.enabled", path)?;
	}
	if let Some(enabled) = settings_leaf(value, "advisor", "enabled", "advisor.enabled") {
		config.advisor.enabled = expect_bool(enabled, "advisor.enabled", path)?;
	}
	if let Some(enabled) = settings_nested_leaf(
		value,
		"model",
		"toolCallLoopGuard",
		"enabled",
		"model.toolCallLoopGuard.enabled",
	) {
		config.tool_call_loop_guard.enabled =
			expect_bool(enabled, "model.toolCallLoopGuard.enabled", path)?;
	}
	if let Some(threshold) = settings_nested_leaf(
		value,
		"model",
		"toolCallLoopGuard",
		"threshold",
		"model.toolCallLoopGuard.threshold",
	) {
		match threshold {
			Value::Int(value) if *value >= 1 => {
				config.tool_call_loop_guard.threshold = Some(*value as usize);
			},
			_ => {
				eprintln!(
					"warning: {}: model.toolCallLoopGuard.threshold must be an integer >= 1; ignoring",
					path.display()
				);
			},
		}
	}
	if let Some(exempt) = settings_nested_leaf(
		value,
		"model",
		"toolCallLoopGuard",
		"exemptTools",
		"model.toolCallLoopGuard.exemptTools",
	) {
		match exempt {
			Value::List(items) => {
				config.tool_call_loop_guard.exempt_tools = Some(
					items
						.iter()
						.filter_map(Value::as_str)
						.filter(|name| !name.is_empty())
						.map(str::to_string)
						.collect(),
				);
			},
			_ => {
				eprintln!(
					"warning: {}: model.toolCallLoopGuard.exemptTools must be an array of tool names; ignoring",
					path.display()
				);
			},
		}
	}
	if let Some(timeout) = settings_nested_leaf(
		value,
		"model",
		"requestTimeout",
		"timeoutMs",
		"model.requestTimeout.timeoutMs",
	) {
		config.model_request_timeout.timeout_ms =
			expect_millis(timeout, "model.requestTimeout.timeoutMs", path)?;
	}
	if let Some(retries) = settings_nested_leaf(
		value,
		"model",
		"requestTimeout",
		"maxRetries",
		"model.requestTimeout.maxRetries",
	) {
		match retries {
			Value::Null => config.model_request_timeout.max_retries = None,
			Value::Int(value) if *value >= 0 => {
				config.model_request_timeout.max_retries =
					Some(u32::try_from(*value).unwrap_or(u32::MAX));
			},
			_ => {
				eprintln!(
					"warning: {}: model.requestTimeout.maxRetries must be an integer >= 0; ignoring",
					path.display()
				);
			},
		}
	}
	if let Some(snapshot) = settings_nested_leaf(
		value,
		"model",
		"streamPartial",
		"memorySnapshotChunks",
		"model.streamPartial.memorySnapshotChunks",
	) {
		match expect_usize(snapshot, "model.streamPartial.memorySnapshotChunks", path)? {
			Some(0) | None => {},
			Some(count) => config.stream_partial.memory_snapshot_chunks = Some(count),
		}
	}
	if let Some(chunks) = settings_nested_leaf(
		value,
		"model",
		"streamPartial",
		"persistEveryChunks",
		"model.streamPartial.persistEveryChunks",
	) {
		match expect_usize(chunks, "model.streamPartial.persistEveryChunks", path)? {
			Some(0) | None => {},
			Some(count) => config.stream_partial.persist_every_chunks = Some(count),
		}
	}
	if let Some(interval) = settings_nested_leaf(
		value,
		"model",
		"streamPartial",
		"flushIntervalMs",
		"model.streamPartial.flushIntervalMs",
	) {
		config.stream_partial.flush_interval_ms =
			expect_millis(interval, "model.streamPartial.flushIntervalMs", path)?;
	}

	if let Some(sync) = settings_leaf(value, "advisor", "syncBacklog", "advisor.syncBacklog") {
		match sync.to_text().as_deref() {
			Some(value @ ("off" | "1" | "3" | "5")) => {
				config.advisor.sync_backlog = Some(value.to_string());
			},
			_ => {
				eprintln!(
					"warning: {}: advisor.syncBacklog must be one of off, 1, 3, 5; ignoring",
					path.display()
				);
			},
		}
	}
	if let Some(immune) = settings_leaf(value, "advisor", "immuneTurns", "advisor.immuneTurns") {
		match immune {
			Value::Null => {},
			Value::Int(value) if *value >= 0 => {
				config.advisor.immune_turns = Some(*value);
			},
			_ => {
				eprintln!(
					"warning: {}: advisor.immuneTurns must be a non-negative integer; ignoring",
					path.display()
				);
			},
		}
	}
	// `searxng.*` feeds the `web_search` tool; environment fallbacks are applied
	// by the runtime, which is the only place that may read `SEARXNG_*`.
	if let Some(searxng) = value.get("searxng").and_then(Value::as_map) {
		for (key, item) in searxng {
			let dotted = format!("searxng.{key}");
			match key.as_str() {
				"endpoint" => config.searxng.endpoint = expect_text(item, &dotted, path)?,
				"token" => config.searxng.token = expect_text(item, &dotted, path)?,
				"basicUsername" => {
					config.searxng.basic_username = expect_text(item, &dotted, path)?;
				},
				"basicPassword" => {
					config.searxng.basic_password = expect_text(item, &dotted, path)?;
				},
				"categories" => config.searxng.categories = expect_text(item, &dotted, path)?,
				"engines" => config.searxng.engines = expect_text(item, &dotted, path)?,
				"language" => config.searxng.language = expect_text(item, &dotted, path)?,
				"safesearch" => config.searxng.safesearch = expect_i32(item, &dotted, path)?,
				_ => {},
			}
		}
	}
	if let Some(modes) = settings_leaf(value, "goal", "continuationModes", "goal.continuationModes")
	{
		config.goal.continuation_modes =
			Some(expect_list_of_text(modes, "goal.continuationModes", path)?);
	}
	for (language, group, dotted) in [
		("python", "py", "eval.py"),
		("javascript", "js", "eval.js"),
		("ruby", "rb", "eval.rb"),
		("julia", "jl", "eval.jl"),
	] {
		if let Some(enabled) = settings_leaf(value, "eval", group, dotted) {
			let enabled = expect_bool(enabled, dotted, path)?;
			match language {
				"python" => config.eval_config.python = enabled,
				"javascript" => config.eval_config.js = enabled,
				"ruby" => config.eval_config.ruby = enabled,
				"julia" => config.eval_config.julia = enabled,
				_ => {},
			}
		}
	}
	if let Some(mode) = settings_leaf(value, "python", "kernelMode", "python.kernelMode") {
		config.eval_config.python_kernel_mode = parse_kernel_mode(mode, "python.kernelMode", path)?;
	}
	if let Some(interpreter) = settings_leaf(value, "python", "interpreter", "python.interpreter") {
		config.eval_config.python_interpreter = expect_text(interpreter, "python.interpreter", path)?
			.filter(|value| !value.trim().is_empty());
	}
	if let Some(interpreter) = settings_leaf(value, "ruby", "interpreter", "ruby.interpreter") {
		config.eval_config.ruby_interpreter = expect_text(interpreter, "ruby.interpreter", path)?
			.filter(|value| !value.trim().is_empty());
	}
	if let Some(interpreter) = settings_leaf(value, "julia", "interpreter", "julia.interpreter") {
		config.eval_config.julia_interpreter = expect_text(interpreter, "julia.interpreter", path)?
			.filter(|value| !value.trim().is_empty());
	}
	if let Some(enabled) = settings_nested_leaf(
		value,
		"eval",
		"autoBackground",
		"enabled",
		"eval.autoBackground.enabled",
	) {
		config.eval_config.auto_background_enabled =
			expect_bool(enabled, "eval.autoBackground.enabled", path)?;
	}
	if let Some(threshold) = settings_nested_leaf(
		value,
		"eval",
		"autoBackground",
		"thresholdMs",
		"eval.autoBackground.thresholdMs",
	) {
		config.eval_config.auto_background_threshold_ms =
			expect_millis(threshold, "eval.autoBackground.thresholdMs", path)?;
	}
	if let Some(enabled) = settings_leaf(value, "compaction", "enabled", "compaction.enabled") {
		config.compaction.enabled = expect_bool(enabled, "compaction.enabled", path)?;
	}
	if let Some(enabled) =
		settings_leaf(value, "compaction", "midTurnEnabled", "compaction.midTurnEnabled")
	{
		config.compaction.mid_turn_enabled = expect_bool(enabled, "compaction.midTurnEnabled", path)?;
	}
	if let Some(order) = settings_leaf(value, "compaction", "methodOrder", "compaction.methodOrder")
	{
		config.compaction.method_order =
			Some(expect_list_of_text(order, "compaction.methodOrder", path)?);
	}
	if let Some(percent) =
		settings_leaf(value, "compaction", "thresholdPercent", "compaction.thresholdPercent")
	{
		config.compaction.threshold_percent =
			expect_f64(percent, "compaction.thresholdPercent", path)?;
	}
	if let Some(tokens) =
		settings_leaf(value, "compaction", "thresholdTokens", "compaction.thresholdTokens")
	{
		config.compaction.threshold_tokens =
			expect_threshold_tokens(tokens, "compaction.thresholdTokens", path)?;
	}
	if let Some(reserve) =
		settings_leaf(value, "compaction", "reserveTokens", "compaction.reserveTokens")
	{
		config.compaction.reserve_tokens = expect_usize(reserve, "compaction.reserveTokens", path)?;
	}
	if let Some(keep) =
		settings_leaf(value, "compaction", "keepRecentTokens", "compaction.keepRecentTokens")
	{
		config.compaction.keep_recent_tokens =
			expect_usize(keep, "compaction.keepRecentTokens", path)?;
	}
	for (key, field, dotted) in [
		(
			"handoffSaveToDisk",
			&mut config.compaction.handoff_save_to_disk,
			"compaction.handoffSaveToDisk",
		),
		(
			"remoteStreamingV2Enabled",
			&mut config.compaction.remote_streaming_v2_enabled,
			"compaction.remoteStreamingV2Enabled",
		),
		("asyncEnabled", &mut config.compaction.async_enabled, "compaction.asyncEnabled"),
		("autoContinue", &mut config.compaction.auto_continue, "compaction.autoContinue"),
		("idleEnabled", &mut config.compaction.idle_enabled, "compaction.idleEnabled"),
		("supersedeReads", &mut config.compaction.supersede_reads, "compaction.supersedeReads"),
		("dropUseless", &mut config.compaction.drop_useless, "compaction.dropUseless"),
	] {
		if let Some(value) = settings_leaf(value, "compaction", key, dotted) {
			*field = expect_bool(value, dotted, path)?;
		}
	}
	if let Some(endpoint) =
		settings_leaf(value, "compaction", "remoteEndpoint", "compaction.remoteEndpoint")
	{
		config.compaction.remote_endpoint = expect_text(endpoint, "compaction.remoteEndpoint", path)?
			.filter(|value| !value.trim().is_empty());
	}
	for (key, field, dotted) in [
		(
			"v2RetainedMessageBudget",
			&mut config.compaction.v2_retained_message_budget,
			"compaction.v2RetainedMessageBudget",
		),
		(
			"idleThresholdTokens",
			&mut config.compaction.idle_threshold_tokens,
			"compaction.idleThresholdTokens",
		),
	] {
		if let Some(value) = settings_leaf(value, "compaction", key, dotted) {
			*field = expect_usize(value, dotted, path)?;
		}
	}
	if let Some(timeout) =
		settings_leaf(value, "compaction", "idleTimeoutSeconds", "compaction.idleTimeoutSeconds")
	{
		config.compaction.idle_timeout_seconds =
			expect_f64(timeout, "compaction.idleTimeoutSeconds", path)?
				.map(|seconds| seconds.round().max(0.0) as u64);
	}
	if let Some(mode) =
		settings_leaf(value, "snapcompact", "systemPrompt", "snapcompact.systemPrompt")
	{
		let mode = expect_text(mode, "snapcompact.systemPrompt", path)?.ok_or_else(|| {
			Error::new(format!(
				"{}: snapcompact.systemPrompt must be one of {}",
				path.display(),
				SnapcompactConfig::SYSTEM_PROMPTS.join(", ")
			))
		})?;
		if !SnapcompactConfig::SYSTEM_PROMPTS.contains(&mode.as_str()) {
			return Err(Error::new(format!(
				"{}: snapcompact.systemPrompt must be one of {}",
				path.display(),
				SnapcompactConfig::SYSTEM_PROMPTS.join(", ")
			)));
		}
		config.snapcompact.system_prompt = Some(mode);
	}
	if let Some(enabled) =
		settings_leaf(value, "snapcompact", "toolResults", "snapcompact.toolResults")
	{
		config.snapcompact.tool_results =
			Some(expect_bool(enabled, "snapcompact.toolResults", path)?.ok_or_else(|| {
				Error::new(format!(
					"{}: snapcompact.toolResults must be a boolean",
					path.display()
				))
			})?);
	}
	if let Some(shape) = settings_leaf(value, "snapcompact", "shape", "snapcompact.shape") {
		let shape = expect_text(shape, "snapcompact.shape", path)?.ok_or_else(|| {
			Error::new(format!("{}: snapcompact.shape must be a shape name", path.display()))
		})?;
		let known = shape == "auto"
			|| pi_agent::snapcompact::ShapeVariant::parse(&shape).is_some();
		if !known {
			return Err(Error::new(format!(
				"{}: unknown snapcompact.shape {shape}",
				path.display()
			)));
		}
		config.snapcompact.shape = Some(shape);
	}
	if let Some(patterns) = settings_leaf(value, "bash", "patterns", "bash.patterns") {
		config.bash.patterns = Some(parse_bash_patterns(patterns, path)?);
	}
	let interceptor_enabled =
		settings_leaf(value, "bashInterceptor", "enabled", "bashInterceptor.enabled");
	let interceptor_patterns =
		settings_leaf(value, "bashInterceptor", "patterns", "bashInterceptor.patterns");
	if interceptor_enabled.is_some() || interceptor_patterns.is_some() {
		let interceptor = config
			.bash
			.interceptor
			.get_or_insert_with(BashInterceptor::default);
		if let Some(enabled) = interceptor_enabled {
			interceptor.enabled = expect_bool(enabled, "bashInterceptor.enabled", path)?;
		}
		if let Some(patterns) = interceptor_patterns {
			interceptor.rules = parse_bash_interceptor_rules(patterns, path)?;
		} else if interceptor.enabled == Some(true) && interceptor.rules.is_empty() {
			// Schema default list, only when the layer did not pin patterns.
			interceptor.rules = pi_agent::shell_policy::default_interceptor_rules();
		}
	}
	if let Some(timeout) = settings_leaf(value, "tools", "maxTimeout", "tools.maxTimeout") {
		config.max_tool_timeout_secs =
			expect_usize(timeout, "tools.maxTimeout", path)?.map(|seconds| seconds as u64);
	}
	if let Some(mode) =
		settings_nested_leaf(value, "task", "isolation", "mode", "task.isolation.mode")
	{
		config.task_isolation_mode = parse_isolation_mode(mode, "task.isolation.mode", path)?;
	}
	if let Some(apply) =
		settings_nested_leaf(value, "task", "isolation", "apply", "task.isolation.apply")
	{
		config.task_isolation_apply = expect_bool(apply, "task.isolation.apply", path)?;
	}
	if let Some(merge) =
		settings_nested_leaf(value, "task", "isolation", "merge", "task.isolation.merge")
	{
		config.task_isolation_merge = parse_isolation_merge(merge, "task.isolation.merge", path)?;
	}
	if let Some(commits) =
		settings_nested_leaf(value, "task", "isolation", "commits", "task.isolation.commits")
	{
		config.task_isolation_commits =
			parse_isolation_commits(commits, "task.isolation.commits", path)?;
	}
	if let Some(base) = settings_leaf(value, "worktree", "base", "worktree.base") {
		config.worktree_base = expect_text(base, "worktree.base", path)?
			.filter(|value| !value.trim().is_empty())
			.map(|value| value.trim().to_string())
			.filter(|value| {
				let value = value.as_str();
				value == "~" || value.starts_with("~/") || Path::new(value).is_absolute()
			})
			.map(PathBuf::from);
	}
	Ok(())
}

fn parse_isolation_mode(value: &Value, key: &str, path: &Path) -> Result<Option<IsolationMode>> {
	let Some(raw) = expect_text(value, key, path)? else {
		return Ok(None);
	};
	IsolationMode::parse(&raw)
		.map(Some)
		.map_err(|message| invalid(path, key, &message))
}

fn parse_isolation_merge(
	value: &Value,
	key: &str,
	path: &Path,
) -> Result<Option<IsolationMergeMode>> {
	let Some(raw) = expect_text(value, key, path)? else {
		return Ok(None);
	};
	IsolationMergeMode::parse(&raw)
		.map(Some)
		.map_err(|message| invalid(path, key, &message))
}

fn parse_isolation_commits(
	value: &Value,
	key: &str,
	path: &Path,
) -> Result<Option<IsolationCommitStyle>> {
	let Some(raw) = expect_text(value, key, path)? else {
		return Ok(None);
	};
	IsolationCommitStyle::parse(&raw)
		.map(Some)
		.map_err(|message| invalid(path, key, &message))
}

/// `python.kernelMode`: the schema enum, so an invalid value is a load error
/// rather than a silent session-mode fallback.
fn parse_kernel_mode(
	value: &Value,
	key: &str,
	path: &Path,
) -> Result<Option<pi_agent::eval::KernelMode>> {
	let Some(raw) = expect_text(value, key, path)? else {
		return Ok(None);
	};
	match raw.as_str() {
		"session" => Ok(Some(pi_agent::eval::KernelMode::Session)),
		"per-call" => Ok(Some(pi_agent::eval::KernelMode::PerCall)),
		_ => Err(invalid(path, key, "expected `session` or `per-call`")),
	}
}

/// `bash.patterns`: ordered `{match, approval}` rules. Empty matches are
/// dropped like the upstream accessor; a bad shape fails the layer load so a
/// typo cannot silently disable a deny rule.
fn parse_bash_patterns(value: &Value, path: &Path) -> Result<Vec<BashApprovalRule>> {
	if matches!(value, Value::Null) {
		return Ok(Vec::new());
	}
	let Some(items) = value.as_list() else {
		return Err(invalid(
			path,
			"bash.patterns",
			"expected a sequence of {match, approval} objects",
		));
	};
	let mut rules = Vec::new();
	for item in items {
		if item.as_map().is_none() {
			return Err(invalid(
				path,
				"bash.patterns",
				"expected a sequence of {match, approval} objects",
			));
		}
		let pattern = item
			.get("match")
			.and_then(Value::as_str)
			.map(str::trim)
			.unwrap_or_default();
		if pattern.is_empty() {
			continue;
		}
		let Some(approval) = item
			.get("approval")
			.and_then(Value::as_str)
			.and_then(BashApproval::parse)
		else {
			return Err(invalid(
				path,
				"bash.patterns",
				"each rule needs an `approval` of allow, prompt, or deny",
			));
		};
		rules.push(BashApprovalRule::new(pattern, approval));
	}
	Ok(rules)
}

/// `bashInterceptor.patterns`: `{pattern, tool, message}` rule objects.
fn parse_bash_interceptor_rules(value: &Value, path: &Path) -> Result<Vec<BashInterceptorRule>> {
	if matches!(value, Value::Null) {
		return Ok(Vec::new());
	}
	let Some(items) = value.as_list() else {
		return Err(invalid(
			path,
			"bashInterceptor.patterns",
			"expected a sequence of {pattern, tool, message} objects",
		));
	};
	let mut rules = Vec::new();
	for item in items {
		if item.as_map().is_none() {
			return Err(invalid(
				path,
				"bashInterceptor.patterns",
				"expected a sequence of {pattern, tool, message} objects",
			));
		}
		let pattern = item
			.get("pattern")
			.and_then(Value::as_str)
			.map(str::trim)
			.unwrap_or_default();
		let tool = item
			.get("tool")
			.and_then(Value::as_str)
			.map(str::trim)
			.unwrap_or_default();
		if pattern.is_empty() || tool.is_empty() {
			return Err(invalid(
				path,
				"bashInterceptor.patterns",
				"each rule needs non-empty `pattern` and `tool` strings",
			));
		}
		if let Err(reason) = pi_agent::shell_policy::validate_interceptor_pattern(pattern) {
			return Err(invalid(
				path,
				"bashInterceptor.patterns",
				&format!("invalid regex `{pattern}`: {reason}"),
			));
		}
		let message = item
			.get("message")
			.and_then(Value::as_str)
			.unwrap_or_default()
			.to_string();
		rules.push(BashInterceptorRule {
			pattern: pattern.to_string(),
			tool: tool.to_string(),
			message,
		});
	}
	Ok(rules)
}

/// Settings leaf written either nested (`lsp: { enabled: … }`) or as a quoted
/// dotted schema path (`"lsp.enabled": …`). The nested form wins, and a
/// non-object group is dropped wholesale like the upstream settings
/// group-shadow guard (`dropSettingsGroupShadows`): its leaves fall back to
/// the defaults instead of erroring.
fn settings_leaf<'a>(value: &'a Value, group: &str, leaf: &str, dotted: &str) -> Option<&'a Value> {
	let Some(group_value) = value.get(group) else {
		return value.get(dotted);
	};
	match group_value {
		Value::Map(_) => group_value.get(leaf),
		_ => None,
	}
}

/// Two-level settings leaf (`eval.autoBackground.enabled`). Same rules as
/// [`settings_leaf`]: the nested path wins, and a non-object group or subgroup
/// shadows every leaf below it, matching `dropSettingsGroupShadows`.
fn settings_nested_leaf<'a>(
	value: &'a Value,
	group: &str,
	subgroup: &str,
	leaf: &str,
	dotted: &str,
) -> Option<&'a Value> {
	let Some(group_value) = value.get(group) else {
		return value.get(dotted);
	};
	let Value::Map(_) = group_value else {
		return None;
	};
	let Some(subgroup_value) = group_value.get(subgroup) else {
		return None;
	};
	match subgroup_value {
		Value::Map(_) => subgroup_value.get(leaf),
		_ => None,
	}
}

/// `edit.mode`: legacy `atom`/`vim` values migrate to `hashline`, then the
/// remaining value must be a known variant. Unlike the untyped
/// `modelVariants` group this is a schema enum, so a bad value fails the load
/// at the trust boundary instead of silently defaulting.
fn parse_edit_mode(value: &Value, key: &str, path: &Path) -> Result<Option<EditMode>> {
	let Some(raw) = expect_text(value, key, path)? else {
		return Ok(None);
	};
	let normalized = match raw.as_str() {
		"atom" | "vim" => "hashline",
		other => other,
	};
	EditMode::parse(normalized).map(Some).ok_or_else(|| {
		invalid(path, key, "expected one of replace, patch, hashline, apply_patch, sloppy")
	})
}

/// Raw `edit.modelVariants` layer value in file insertion order. Mirrors
/// upstream `#getEditVariantEntries`: every key is kept so the deep merge stays
/// case-sensitive (`GPT` and `gpt` are distinct entries) and insertion position
/// survives until [`EditConfig::variant_for_model`] filters; the untyped group
/// may hold non-strings, kept as `None` (they never match), and a non-mapping
/// value becomes [`ModelVariants::NotAMap`] so it replaces inherited entries.
fn parse_model_variants(value: &Value) -> ModelVariants {
	let Some(entries) = value.as_map() else {
		return ModelVariants::NotAMap;
	};
	ModelVariants::Entries(
		entries
			.iter()
			.map(|(pattern, item)| (pattern.clone(), item.as_str().map(str::to_string)))
			.collect(),
	)
}

/// `disabledProviders` entries: bare strings, plus path-scoped maps whose
/// prefixes gate their `values`/`items`/`providers`. Other item shapes are
/// skipped, matching the upstream resolver's isRecord guard.
fn parse_disabled_providers(value: &Value, path: &Path) -> Result<Vec<DisabledProviderEntry>> {
	if matches!(value, Value::Null) {
		return Ok(Vec::new());
	}
	let Some(items) = value.as_list() else {
		return Err(invalid(path, "disabledProviders", "expected a sequence"));
	};
	let mut entries = Vec::new();
	for item in items {
		match item {
			Value::Str(id) => entries.push(DisabledProviderEntry::All(id.clone())),
			Value::Map(_) => {
				let prefixes: Vec<String> = ["path", "paths", "pathPrefix", "pathPrefixes"]
					.iter()
					.flat_map(|key| string_or_list(item.get(key)))
					.collect();
				if prefixes.is_empty() {
					continue;
				}
				let providers = ["values", "items", "providers"]
					.iter()
					.flat_map(|key| string_or_list(item.get(key)))
					.collect();
				entries.push(DisabledProviderEntry::Scoped { prefixes, providers });
			},
			_ => {},
		}
	}
	Ok(entries)
}

fn string_or_list(value: Option<&Value>) -> Vec<String> {
	match value {
		Some(Value::Str(text)) => vec![text.clone()],
		Some(Value::List(items)) => items.iter().filter_map(Value::to_text).collect(),
		_ => Vec::new(),
	}
}

/// `ask.timeout` is seconds; legacy values above 1000 are migrated from
/// milliseconds. `0` disables the timeout.
fn parse_ask_timeout(value: &Value, key: &str, path: &Path) -> Result<Option<u64>> {
	let seconds = match value {
		Value::Null => return Ok(None),
		Value::Int(value) => {
			if *value < 0 {
				return Err(invalid(path, key, "expected a non-negative number of seconds"));
			}
			if *value > 1000 {
				(*value as f64 / 1000.0).round()
			} else {
				*value as f64
			}
		},
		Value::Float(value) => {
			if !value.is_finite() || *value < 0.0 {
				return Err(invalid(path, key, "expected a non-negative number of seconds"));
			}
			if *value > 1000.0 {
				*value / 1000.0
			} else {
				*value
			}
		},
		_ => return Err(invalid(path, key, "expected a number of seconds")),
	};
	let millis = (seconds * 1000.0).round() as u64;
	Ok(Some(millis))
}

fn parse_approval(value: &Value, key: &str, path: &Path) -> Result<Option<ApprovalMode>> {
	let raw = expect_text(value, key, path)?
		.ok_or_else(|| invalid(path, key, "expected one of always-ask, write, yolo"))?;
	ApprovalMode::parse(&raw)
		.map(Some)
		.ok_or_else(|| invalid(path, key, "expected one of always-ask, write, yolo"))
}

fn apply_tools_approval_map(
	config: &mut Config,
	approval: &[(String, Value)],
	path: &Path,
) -> Result<()> {
	for (tool, policy) in approval {
		// The settings schema declares a string, but `approval.ts`
		// `normalizeDecision` also tolerates a decision object. Accept the
		// object's own `policy` (a bare `tier` carries no policy, so it is
		// ignored rather than rejected).
		let normalized = match policy {
			Value::Str(raw) => Some(raw.trim().to_string()),
			Value::Map(_) => policy
				.get("policy")
				.and_then(Value::as_str)
				.map(|raw| raw.trim().to_string())
				.filter(|raw| !raw.is_empty()),
			Value::Null => None,
			_ => {
				return Err(invalid(path, "tools.approval", "expected allow, deny, or prompt"));
			},
		};
		let Some(raw) = normalized else {
			// An object without a `policy` field is a tier-only declaration:
			// there is no user policy to apply, so the tool's own decision stands.
			continue;
		};
		match raw.as_str() {
			"allow" => {
				if !config.tools_allow.iter().any(|name| name == tool) {
					config.tools_allow.push(tool.clone());
				}
			},
			"deny" => {
				if !config.tools_deny.iter().any(|name| name == tool) {
					config.tools_deny.push(tool.clone());
				}
			},
			"prompt" => {
				if !config.tools_prompt.iter().any(|name| name == tool) {
					config.tools_prompt.push(tool.clone());
				}
			},
			_ => {
				return Err(invalid(path, "tools.approval", "expected allow, deny, or prompt"));
			},
		}
	}
	Ok(())
}

fn expect_tools(value: &Value, key: &str, path: &Path) -> Result<Option<Vec<String>>> {
	match value {
		// `tools` is a list in the legacy dialect and a settings group in the
		// TS schema; accept the object form so a shared project file loads.
		Value::Map(_) => Ok(None),
		Value::Null => Ok(Some(Vec::new())),
		other => other
			.as_list()
			.map(|_| expect_list_of_text(other, key, path).map(Some))
			.unwrap_or_else(|| Err(invalid(path, key, "expected a sequence of strings"))),
	}
}

/// `PI_CONFIG_FILES` entries in declared order (`:` on Unix, `;` on Windows).
#[must_use]
pub fn env_config_files() -> Vec<PathBuf> {
	env::var_os("PI_CONFIG_FILES")
		.map(|value| {
			env::split_paths(&value)
				.filter(|path| !path.as_os_str().is_empty())
				.collect()
		})
		.unwrap_or_default()
}

/// Canonical or absolute path used for project-boundary comparisons.
pub(crate) fn absolute_canonical(path: &Path) -> PathBuf {
	fs::canonicalize(path)
		.or_else(|_| std::path::absolute(path))
		.unwrap_or_else(|_| path.to_path_buf())
}

/// Project root to guard `agent_dir` with, when the agent directory belongs to
/// the checkout.
///
/// Containment is checked both lexically (the configured path, without
/// resolving symlinks in `agent_dir` itself) and canonically, so an agent dir
/// that *is* a symlink inside the workspace pointing outside still selects the
/// guard. Per-script [`project_surface_is_local`] checks then reject the
/// escaping targets.
fn agent_dir_guard(agent_dir: &Path, cwd: &Path) -> Option<PathBuf> {
	let project_root = absolute_canonical(cwd);
	let lexical_root = std::path::absolute(cwd).unwrap_or_else(|_| project_root.clone());
	let lexical_agent = std::path::absolute(agent_dir).unwrap_or_else(|_| agent_dir.to_path_buf());
	let inside = lexical_agent.starts_with(&lexical_root)
		|| lexical_agent.starts_with(&project_root)
		|| absolute_canonical(agent_dir).starts_with(&project_root);
	inside.then_some(project_root)
}

/// Implicit config files (base config, legacy global settings) are trusted only
/// if they are regular, single-link files outside every project root. Symlinks
/// and hardlinks are rejected because the other endpoint is not knowable from
/// the path: a project can control the bytes without write access to the host
/// directory. Explicit `--config` / `PI_CONFIG_FILES` are operator choices and
/// bypass this check.
pub(crate) fn implicit_config_is_untrusted(path: &Path, roots: &[PathBuf]) -> bool {
	let Ok(meta) = fs::symlink_metadata(path) else {
		// A layer that does not exist cannot grant anything, and reporting it as
		// untrusted would strip a fresh install on every read.
		return false;
	};
	if meta.file_type().is_symlink() {
		return true;
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::MetadataExt;
		if meta.nlink() > 1 {
			return true;
		}
	}
	let canonical = absolute_canonical(path);
	roots
		.iter()
		// A filesystem root is not a project: Android starts processes with
		// cwd `/`, and `starts_with("/")` would mark every host config as
		// project content, silently dropping its permission grants.
		.filter(|root| root.components().count() > 1)
		.any(|root| canonical.starts_with(root))
}

/// Overlay paths resolve relative to the effective project cwd after `~`
/// expansion, matching the TS `Settings` constructor.
pub(crate) fn resolve_layer_path(cwd: &Path, raw: &Path) -> PathBuf {
	let text = raw.to_string_lossy();
	let expanded = if let Some(home) = dirs::home_dir() {
		if text == "~" {
			home
		} else if let Some(rest) = text.strip_prefix("~/") {
			home.join(rest)
		} else {
			raw.to_path_buf()
		}
	} else {
		raw.to_path_buf()
	};
	dirs::absolute(cwd, &expanded)
}

/// Lexically collapse `.`/`..` components without touching the filesystem
/// (`path.resolve` semantics): a `..` above the root is dropped, and a
/// relative path keeps its leading `..` components.
pub(crate) fn normalize_lexically(path: &Path) -> PathBuf {
	let mut normalized = PathBuf::new();
	for component in path.components() {
		match component {
			Component::CurDir => {},
			Component::ParentDir => {
				let parent_is_normal = normalized
					.components()
					.next_back()
					.is_some_and(|last| matches!(last, Component::Normal(_)));
				if parent_is_normal {
					normalized.pop();
				} else if !normalized.has_root() {
					normalized.push("..");
				}
			},
			other => normalized.push(other),
		}
	}
	normalized
}

/// Keep YAML diagnostics useful without echoing file contents (which may hold
/// credentials). The in-tree parser only quotes payloads in `unterminated flow
/// sequence`, but strip every backticked span defensively.
pub(crate) fn sanitize_yaml_error(message: &str) -> String {
	let mut out = String::with_capacity(message.len());
	let mut in_span = false;
	for ch in message.chars() {
		if ch == '`' {
			in_span = !in_span;
			continue;
		}
		if !in_span {
			out.push(ch);
		}
	}
	let trimmed = out.trim().trim_end_matches(':').trim().to_string();
	if trimmed.is_empty() {
		"invalid YAML".to_string()
	} else {
		trimmed
	}
}

pub(crate) fn json_to_value(json: &serde_json::Value) -> Value {
	match json {
		serde_json::Value::Null => Value::Null,
		serde_json::Value::Bool(value) => Value::Bool(*value),
		serde_json::Value::Number(number) => number
			.as_i64()
			.map_or_else(|| Value::Float(number.as_f64().unwrap_or_default()), Value::Int),
		serde_json::Value::String(value) => Value::Str(value.clone()),
		serde_json::Value::Array(items) => Value::List(items.iter().map(json_to_value).collect()),
		serde_json::Value::Object(map) => Value::Map(
			map.iter()
				.map(|(key, value)| (key.clone(), json_to_value(value)))
				.collect(),
		),
	}
}

/// `~/.aragent/agent/config.yml`, falling back to `.yaml`; when absent and no
/// explicit storage override is set, the legacy `~/.omp/agent/config.yml` /
/// `.yaml` stays readable. `None` when neither root has a config.
#[must_use]
pub fn base_path() -> Option<PathBuf> {
	std::iter::once(dirs::agent_dir())
		.chain(dirs::legacy_agent_dir())
		.find_map(|dir| {
			dirs::MAIN_CONFIG_FILENAMES
				.iter()
				.map(|name| dir.join(name))
				.find(|path| path.is_file())
		})
}

fn parse_hooks(value: &Value, path: &Path) -> Result<HookConfig> {
	HookConfig::from_json(&value_to_json(value))
		.map_err(|error| invalid(path, "hooks", &error.to_string()))
}

/// Convert the YAML subset to JSON so one hook parser serves both file forms.
fn value_to_json(value: &Value) -> serde_json::Value {
	match value {
		Value::Null => serde_json::Value::Null,
		Value::Bool(value) => serde_json::Value::Bool(*value),
		Value::Int(value) => serde_json::Value::from(*value),
		Value::Float(value) => serde_json::Number::from_f64(*value)
			.map_or(serde_json::Value::Null, serde_json::Value::Number),
		Value::Str(value) => serde_json::Value::String(value.clone()),
		Value::List(items) => serde_json::Value::Array(items.iter().map(value_to_json).collect()),
		Value::Map(pairs) => serde_json::Value::Object(
			pairs
				.iter()
				.map(|(key, value)| (key.clone(), value_to_json(value)))
				.collect(),
		),
	}
}

fn parse_providers(value: &Value, path: &Path) -> Result<BTreeMap<String, ProviderConfig>> {
	if matches!(value, Value::Null) {
		return Ok(BTreeMap::new());
	}
	let Some(pairs) = value.as_map() else {
		return Err(invalid(path, "providers", "expected a mapping"));
	};
	let mut providers = BTreeMap::new();
	for (id, item) in pairs {
		if id.is_empty() {
			return Err(invalid(path, "providers", "empty provider id"));
		}
		providers.insert(id.clone(), parse_provider(item, id, path)?);
	}
	Ok(providers)
}

pub(crate) fn parse_provider(value: &Value, id: &str, path: &Path) -> Result<ProviderConfig> {
	if matches!(value, Value::Null) {
		return Ok(ProviderConfig::default());
	}
	let Some(pairs) = value.as_map() else {
		return Err(invalid(path, id, "expected a mapping"));
	};
	let mut provider = ProviderConfig::default();
	for (key, item) in pairs {
		match key.as_str() {
			"baseUrl" => {
				provider.base_url = expect_text(item, key, path)?;
				if provider.base_url.as_deref() == Some("") {
					return Err(invalid(path, key, "expected a non-empty string"));
				}
			},
			"apiKey" => {
				provider.api_key = expect_text(item, key, path)?;
				if provider.api_key.as_deref() == Some("") {
					return Err(invalid(path, key, "expected a non-empty string"));
				}
			},
			"api" => provider.api = expect_text(item, key, path)?,
			"auth" => {
				let raw = expect_text(item, key, path)?
					.ok_or_else(|| invalid(path, key, "expected one of apiKey, none, oauth"))?;
				if !AUTH_MODES.contains(&raw.as_str()) {
					return Err(invalid(path, key, "expected one of apiKey, none, oauth"));
				}
				provider.auth = Some(raw);
			},
			"headers" => {
				let Some(headers) = item.as_map() else {
					return Err(invalid(path, key, "expected a mapping of string headers"));
				};
				for (name, header) in headers {
					let text = header
						.to_text()
						.ok_or_else(|| invalid(path, key, "expected string header values"))?;
					provider.headers.insert(name.clone(), text);
				}
			},
			// Provider blocks are shared with `models.yml`, which carries many more
			// keys; ignore the rest instead of rejecting a valid catalog.
			_ => {},
		}
	}
	Ok(provider)
}

fn expect_text(value: &Value, key: &str, path: &Path) -> Result<Option<String>> {
	match value {
		Value::Null => Ok(None),
		other => other
			.to_text()
			.map(Some)
			.ok_or_else(|| invalid(path, key, "expected a string")),
	}
}

fn expect_bool(value: &Value, key: &str, path: &Path) -> Result<Option<bool>> {
	match value {
		Value::Null => Ok(None),
		Value::Bool(value) => Ok(Some(*value)),
		_ => Err(invalid(path, key, "expected a boolean")),
	}
}

fn expect_list_of_text(value: &Value, key: &str, path: &Path) -> Result<Vec<String>> {
	if matches!(value, Value::Null) {
		return Ok(Vec::new());
	}
	let Some(items) = value.as_list() else {
		return Err(invalid(path, key, "expected a sequence of strings"));
	};
	items
		.iter()
		.map(|item| {
			item
				.to_text()
				.ok_or_else(|| invalid(path, key, "expected a sequence of strings"))
		})
		.collect()
}

fn expect_model_patterns(value: &Value, agent: &str, path: &Path) -> Result<Vec<String>> {
	match value {
		Value::Str(text) => Ok(vec![text.clone()]),
		Value::List(items) => items
			.iter()
			.map(|item| {
				item.to_text().ok_or_else(|| {
					invalid(
						path,
						&format!("task.agentModelOverrides.{agent}"),
						"expected a string or sequence of strings",
					)
				})
			})
			.collect(),
		_ => Err(invalid(
			path,
			&format!("task.agentModelOverrides.{agent}"),
			"expected a string or sequence of strings",
		)),
	}
}

fn expect_i32(value: &Value, key: &str, path: &Path) -> Result<Option<i32>> {
	match value {
		Value::Null => Ok(None),
		Value::Int(value) => i32::try_from(*value)
			.map(Some)
			.map_err(|_| invalid(path, key, "expected a 32-bit integer")),
		_ => Err(invalid(path, key, "expected an integer")),
	}
}

fn expect_usize(value: &Value, key: &str, path: &Path) -> Result<Option<usize>> {
	match value {
		Value::Null => Ok(None),
		Value::Int(value) => usize::try_from(*value)
			.map(Some)
			.map_err(|_| invalid(path, key, "expected a non-negative integer")),
		Value::Float(value) if value.is_finite() && *value >= 0.0 => Ok(Some(value.round() as usize)),
		Value::Float(_) => Err(invalid(path, key, "expected a finite non-negative number")),
		_ => Err(invalid(path, key, "expected an integer")),
	}
}

/// `compaction.thresholdTokens`: a finite JSON number with the donor's `-1`
/// auto sentinel preserved across layers. Fractions round to the nearest token.
fn expect_threshold_tokens(
	value: &Value,
	key: &str,
	path: &Path,
) -> Result<Option<ThresholdTokens>> {
	match value {
		Value::Null => Ok(None),
		Value::Int(-1) => Ok(Some(ThresholdTokens::Auto)),
		Value::Int(value) if *value >= 0 => usize::try_from(*value)
			.map(|tokens| Some(ThresholdTokens::Fixed(tokens)))
			.map_err(|_| invalid(path, key, "expected a non-negative integer")),
		Value::Int(_) => Err(invalid(path, key, "expected -1 or a non-negative integer")),
		Value::Float(value) if value.is_finite() && *value == -1.0 => Ok(Some(ThresholdTokens::Auto)),
		Value::Float(value) if value.is_finite() && *value >= 0.0 => {
			Ok(Some(ThresholdTokens::Fixed(value.round() as usize)))
		},
		Value::Float(_) => Err(invalid(path, key, "expected -1 or a finite non-negative number")),
		_ => Err(invalid(path, key, "expected a number")),
	}
}

/// Schema `number` leaves that may carry a fractional percentage. Integers and
/// finite floats load; negative sentinels (`-1`) are preserved for callers to
/// interpret exactly like the donor settings.
fn expect_f64(value: &Value, key: &str, path: &Path) -> Result<Option<f64>> {
	match value {
		Value::Null => Ok(None),
		Value::Int(value) => Ok(Some(*value as f64)),
		Value::Float(value) if value.is_finite() => Ok(Some(*value)),
		Value::Float(_) => Err(invalid(path, key, "expected a finite number")),
		_ => Err(invalid(path, key, "expected a number")),
	}
}

/// `*.thresholdMs`: the schema type is `number`, so integers and finite floats
/// both load. Upstream floors the value and treats `<= 0` as "background
/// immediately"; negative values clamp to `0` for the same behaviour.
fn expect_millis(value: &Value, key: &str, path: &Path) -> Result<Option<u64>> {
	let millis = match value {
		Value::Null => return Ok(None),
		Value::Int(value) => *value as f64,
		Value::Float(value) if value.is_finite() => *value,
		Value::Float(_) => return Err(invalid(path, key, "expected a finite number")),
		_ => return Err(invalid(path, key, "expected a number")),
	};
	Ok(Some(millis.max(0.0).floor() as u64))
}

fn invalid(path: &Path, key: &str, expected: &str) -> Error {
	Error::new(format!("{}: key `{key}`: {expected}", path.display()))
}

/// Discovered MCP server configuration with its declaration source.
#[derive(Debug, Clone)]
pub struct DiscoveredMcpServer {
	pub name: String,
	pub config: MCPServerConfig,
	pub source_path: PathBuf,
	/// Discovery client id (`aragent`, `omp`, `claude`, `cursor`, `codex`,
	/// `vscode`, `opencode`, `mcp-json`, `acp`, …).
	pub source_client: &'static str,
	/// False when the file resolves into the project directory or came from a
	/// project-level candidate. Untrusted servers are gated before any connect
	/// and their `${ENV}` references are expanded only after approval.
	pub trusted: bool,
}

#[derive(Debug, Clone, Default)]
pub struct McpDiscoveryReport {
	pub servers: Vec<DiscoveredMcpServer>,
	pub all_server_names: Vec<String>,
	pub warnings: Vec<String>,
}

/// Validate server name against
/// packages/coding-agent/src/config/mcp-schema.json: ^[a-zA-Z0-9_.-]{1,100}$
#[must_use]
pub fn is_valid_mcp_server_name(name: &str) -> bool {
	if name.is_empty() || name.len() > 100 {
		return false;
	}
	name
		.chars()
		.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
}

/// Expand environment variables in string matching upstream syntax:
/// `${VAR}` and `${VAR:-default}`
pub fn expand_env_vars(value: &str) -> String {
	let mut result = String::with_capacity(value.len());
	let mut chars = value.chars().peekable();

	while let Some(c) = chars.next() {
		if c == '$' && chars.peek() == Some(&'{') {
			chars.next(); // consume '{'
			let mut inner = String::new();
			let mut closed = false;
			while let Some(ic) = chars.next() {
				if ic == '}' {
					closed = true;
					break;
				}
				inner.push(ic);
			}

			if closed {
				let (var_name, default_val) = match inner.split_once(":-") {
					Some((name, def)) => (name, Some(def)),
					None => (inner.as_str(), None),
				};
				if let Ok(val) = env::var(var_name) {
					result.push_str(&val);
				} else if let Some(def) = default_val {
					result.push_str(def);
				} else {
					result.push_str("${");
					result.push_str(&inner);
					result.push('}');
				}
			} else {
				result.push_str("${");
				result.push_str(&inner);
			}
		} else {
			result.push(c);
		}
	}

	result
}

/// Recursively expand environment variables in a JSON value.
pub fn expand_env_vars_deep(val: &serde_json::Value) -> serde_json::Value {
	match val {
		serde_json::Value::String(s) => serde_json::Value::String(expand_env_vars(s)),
		serde_json::Value::Array(arr) => {
			serde_json::Value::Array(arr.iter().map(expand_env_vars_deep).collect())
		},
		serde_json::Value::Object(map) => {
			let mut new_map = serde_json::Map::new();
			for (k, v) in map {
				new_map.insert(k.clone(), expand_env_vars_deep(v));
			}
			serde_json::Value::Object(new_map)
		},
		other => other.clone(),
	}
}

/// Validate enabled value: coerce boolean, coerce string
/// "true"/"false"/"1"/"0", warn on other types. Returns (normalized_enabled,
/// optional_warning).
pub fn parse_enabled_value(val: Option<&serde_json::Value>) -> (Option<bool>, Option<String>) {
	match val {
		None | Some(serde_json::Value::Null) => (None, None),
		Some(serde_json::Value::Bool(b)) => (Some(*b), None),
		Some(serde_json::Value::String(s)) => {
			let expanded = expand_env_vars(s);
			let lower = expanded.trim().to_ascii_lowercase();
			if lower == "false" || lower == "0" {
				(Some(false), None)
			} else if lower == "true" || lower == "1" {
				(Some(true), None)
			} else {
				(None, Some(format!("invalid enabled value \"{s}\", ignoring")))
			}
		},
		Some(other) => (None, Some(format!("invalid enabled type {other}, ignoring"))),
	}
}

/// Validate and expand env vars in an MCP server value. Used for host/trusted
/// discovery and client-supplied ACP servers.
pub fn parse_and_validate_mcp_server(
	name: &str,
	val: &serde_json::Value,
) -> std::result::Result<MCPServerConfig, String> {
	let expanded = expand_env_vars_deep(val);
	validate_mcp_server_value(name, &expanded, true)
}

/// Validate an untrusted (project-controlled) MCP server value without
/// expanding `${ENV}` references. Expansion happens only after the launch gate
/// authorizes the source; see [`expand_mcp_server_config_env`].
pub fn parse_and_validate_mcp_server_unexpanded(
	name: &str,
	val: &serde_json::Value,
) -> std::result::Result<MCPServerConfig, String> {
	validate_mcp_server_value(name, val, false)
}

fn validate_mcp_server_value(
	name: &str,
	val: &serde_json::Value,
	validate_transport: bool,
) -> std::result::Result<MCPServerConfig, String> {
	let obj = val
		.as_object()
		.ok_or_else(|| format!("Server \"{name}\": configuration must be a JSON object"))?;

	let has_command = obj.contains_key("command");
	let has_url = obj.contains_key("url");

	if has_command && has_url {
		return Err(format!("Server \"{name}\": cannot specify both \"command\" and \"url\""));
	}
	if !has_command && !has_url {
		return Err(format!("Server \"{name}\": requires \"command\" (stdio) or \"url\" (http/sse)"));
	}

	let transport_type = match obj.get("type").and_then(|v| v.as_str()) {
		Some("stdio") => {
			if !has_command {
				return Err(format!("Server \"{name}\": stdio server requires \"command\" field"));
			}
			"stdio"
		},
		Some("http") => {
			if !has_url {
				return Err(format!("Server \"{name}\": http server requires \"url\" field"));
			}
			"http"
		},
		Some("sse") => {
			if !has_url {
				return Err(format!("Server \"{name}\": sse server requires \"url\" field"));
			}
			"sse"
		},
		Some(other) => {
			return Err(format!(
				"Server \"{name}\": invalid transport type \"{other}\", expected stdio, http, or sse"
			));
		},
		None => {
			if has_command {
				"stdio"
			} else {
				"http"
			}
		},
	};

	// Remote transports carry `auth`/`oauth` through to the runtime OAuth flow;
	// a stdio server has no OAuth endpoint, so accepting the fields there would
	// silently drop the credentials instead of passing them via `env`.
	if transport_type == "stdio" {
		for field in ["auth", "oauth"] {
			if obj.get(field).is_some_and(|value| !value.is_null()) {
				return Err(format!(
					"Server \"{name}\": unsupported `{field}` configuration for stdio; configure \
					 credentials with explicit `env` instead"
				));
			}
		}
	}

	let timeout = match obj.get("timeout") {
		Some(serde_json::Value::Number(num)) => {
			if let Some(n) = num.as_u64() {
				Some(n)
			} else if let Some(f) = num.as_f64() {
				if !f.is_finite() || f < 0.0 {
					return Err(format!(
						"Server \"{name}\": timeout must be a finite non-negative number"
					));
				}
				Some(f as u64)
			} else {
				return Err(format!("Server \"{name}\": invalid timeout value"));
			}
		},
		Some(serde_json::Value::String(s)) => {
			if let Ok(n) = s.trim().parse::<u64>() {
				Some(n)
			} else if let Ok(f) = s.trim().parse::<f64>() {
				if !f.is_finite() || f < 0.0 {
					return Err(format!(
						"Server \"{name}\": timeout must be a finite non-negative number"
					));
				}
				Some(f as u64)
			} else {
				return Err(format!("Server \"{name}\": invalid timeout value \"{s}\""));
			}
		},
		Some(serde_json::Value::Null) | None => None,
		Some(_) => return Err(format!("Server \"{name}\": timeout must be a number")),
	};

	let request_id_format = match obj.get("requestIdFormat").and_then(|v| v.as_str()) {
		Some("number") => Some(RequestIdFormat::Number),
		Some("string") => Some(RequestIdFormat::String),
		Some(other) => {
			return Err(format!(
				"Server \"{name}\": invalid requestIdFormat \"{other}\", expected number or string"
			));
		},
		None => None,
	};

	let config = match transport_type {
		"stdio" => {
			let command = obj
				.get("command")
				.and_then(|v| v.as_str())
				.ok_or_else(|| format!("Server \"{name}\": stdio server requires \"command\" field"))?;
			if command.trim().is_empty() {
				return Err(format!("Server \"{name}\": stdio server requires \"command\" field"));
			}

			let args = match obj.get("args") {
				Some(serde_json::Value::Array(arr)) => {
					let mut res = Vec::new();
					for (i, item) in arr.iter().enumerate() {
						let s = item
							.as_str()
							.ok_or_else(|| format!("Server \"{name}\": args[{i}] must be a string"))?;
						res.push(s.to_string());
					}
					res
				},
				Some(serde_json::Value::Null) | None => Vec::new(),
				Some(_) => return Err(format!("Server \"{name}\": args must be an array of strings")),
			};

			let env = match obj.get("env") {
				Some(serde_json::Value::Object(map)) => {
					let mut res = HashMap::new();
					for (k, v) in map {
						let s = v
							.as_str()
							.ok_or_else(|| format!("Server \"{name}\": env[\"{k}\"] must be a string"))?;
						res.insert(k.clone(), s.to_string());
					}
					res
				},
				Some(serde_json::Value::Null) | None => HashMap::new(),
				Some(_) => return Err(format!("Server \"{name}\": env must be a string map")),
			};

			let cwd = match obj.get("cwd") {
				Some(serde_json::Value::String(s)) => Some(s.clone()),
				Some(serde_json::Value::Null) | None => None,
				Some(_) => return Err(format!("Server \"{name}\": cwd must be a string")),
			};

			MCPServerConfig::Stdio(MCPStdioServerConfig {
				command: command.to_string(),
				args,
				env,
				cwd,
				timeout,
				request_id_format,
			})
		},
		"http" | "sse" => {
			let url = obj.get("url").and_then(|v| v.as_str()).ok_or_else(|| {
				format!("Server \"{name}\": {transport_type} server requires \"url\" field")
			})?;
			if url.trim().is_empty() {
				return Err(format!(
					"Server \"{name}\": {transport_type} server requires \"url\" field"
				));
			}

			let headers = match obj.get("headers") {
				Some(serde_json::Value::Object(map)) => {
					let mut res = HashMap::new();
					for (k, v) in map {
						let s = v.as_str().ok_or_else(|| {
							format!("Server \"{name}\": headers[\"{k}\"] must be a string")
						})?;
						res.insert(k.clone(), s.to_string());
					}
					res
				},
				Some(serde_json::Value::Null) | None => HashMap::new(),
				Some(_) => return Err(format!("Server \"{name}\": headers must be a string map")),
			};

			let auth = obj.get("auth").filter(|value| !value.is_null()).cloned();
			let oauth = obj.get("oauth").filter(|value| !value.is_null()).cloned();

			if transport_type == "http" {
				MCPServerConfig::Http(MCPHttpServerConfig {
					url: url.to_string(),
					headers,
					timeout,
					request_id_format,
					header_policy: None,
					auth,
					oauth,
				})
			} else {
				MCPServerConfig::Sse(MCPSseServerConfig {
					url: url.to_string(),
					headers,
					timeout,
					request_id_format,
					header_policy: None,
					auth,
					oauth,
				})
			}
		},
		_ => unreachable!(),
	};

	if validate_transport {
		validate_server_config(name, &config).map_err(|errs| errs.join("; "))?;
	}
	Ok(config)
}

/// Expand `${ENV}` references in an untrusted MCP config after its launch gate
/// passed. Host/ACP values are already expanded during parsing.
pub fn expand_mcp_server_config_env(config: &mut MCPServerConfig) {
	fn expand_map(map: &mut HashMap<String, String>) {
		let expanded = map
			.drain()
			.map(|(key, value)| (expand_env_vars(&key), expand_env_vars(&value)))
			.collect();
		*map = expanded;
	}
	match config {
		MCPServerConfig::Stdio(stdio) => {
			stdio.command = expand_env_vars(&stdio.command);
			for arg in &mut stdio.args {
				*arg = expand_env_vars(arg);
			}
			expand_map(&mut stdio.env);
			if let Some(cwd) = &mut stdio.cwd {
				*cwd = expand_env_vars(cwd);
			}
		},
		MCPServerConfig::Http(http) => {
			http.url = expand_env_vars(&http.url);
			expand_map(&mut http.headers);
			if let Some(auth) = &mut http.auth {
				*auth = expand_env_vars_deep(auth);
			}
			if let Some(oauth) = &mut http.oauth {
				*oauth = expand_env_vars_deep(oauth);
			}
		},
		MCPServerConfig::Sse(sse) => {
			sse.url = expand_env_vars(&sse.url);
			expand_map(&mut sse.headers);
			if let Some(auth) = &mut sse.auth {
				*auth = expand_env_vars_deep(auth);
			}
			if let Some(oauth) = &mut sse.oauth {
				*oauth = expand_env_vars_deep(oauth);
			}
		},
	}
}

/// Header names whose values are credentials: registering the value with the
/// exact-redaction layer keeps a later debug/log line from echoing it.
fn is_secret_header(name: &str) -> bool {
	let lower = name.to_ascii_lowercase();
	["authorization", "auth", "token", "secret", "password", "key", "cookie"]
		.iter()
		.any(|needle| lower.contains(needle))
}

/// Tokenized environment-name classifier: `GITHUB_TOKEN` and `DB_PASSWORD`
/// classify, while `NODE_ENV`, `PATH`, and `KEYBOARD` do not. Tokens split on
/// non-alphanumerics so `-`, `.`, and `_` variants behave alike.
fn is_secret_env_name(name: &str) -> bool {
	const SECRET_TOKENS: &[&str] = &[
		"KEY",
		"TOKEN",
		"SECRET",
		"PASSWORD",
		"PASS",
		"PASSWD",
		"AUTH",
		"CREDENTIAL",
		"CREDENTIALS",
		"PRIVATE",
		"COOKIE",
		"BEARER",
		"PAT",
		"SIGNING",
		"APIKEY",
	];
	name
		.split(|c: char| !c.is_ascii_alphanumeric())
		.any(|token| {
			!token.is_empty()
				&& SECRET_TOKENS
					.iter()
					.any(|secret| token.eq_ignore_ascii_case(secret))
		})
}

/// Register the `SEARXNG_*` credentials from the supplied environment.
///
/// The tool resolves these fallbacks itself; registering here covers the case
/// where no settings file carries the value, so an error or stream draft that
/// echoes the environment token is still masked.
pub fn register_searxng_env_secrets(env: &HashMap<String, String>) {
	for name in ["SEARXNG_TOKEN", "SEARXNG_BASIC_PASSWORD"] {
		if let Some(value) = env.get(name) {
			crate::auth::known_secrets::register(value);
		}
	}
}

/// Register credential-bearing values from an MCP server config once its
/// `${ENV}` references are resolved: every auth-named stdio env value and every
/// auth-shaped HTTP/SSE header value.
///
/// Env vars are classified by name, not by value, because `${ENV}` expansion
/// can make a secret value differ from the process value; a plain `NODE_ENV`
/// or `PATH` must not become a redaction target.
pub fn register_mcp_server_secrets(config: &MCPServerConfig) {
	match config {
		MCPServerConfig::Stdio(stdio) => {
			for (name, value) in &stdio.env {
				if is_secret_env_name(name) {
					crate::auth::known_secrets::register(value);
				}
			}
		},
		MCPServerConfig::Http(http) => {
			for (name, value) in &http.headers {
				if is_secret_header(name) {
					crate::auth::known_secrets::register(value);
				}
			}
		},
		MCPServerConfig::Sse(sse) => {
			for (name, value) in &sse.headers {
				if is_secret_header(name) {
					crate::auth::known_secrets::register(value);
				}
			}
		},
	}
}

/// A repository-controlled MCP/hook file may inherit workspace trust only if
/// it is a regular single-link file whose canonical path stays inside the
/// project root. File symlinks, hardlink aliases, and symlinked parent
/// directories (`.omp`, `.claude`, `.codex`) escaping the checkout are all
/// rejected because the canonical target is outside the root.
fn project_surface_is_local(path: &Path, project_root: &Path) -> bool {
	if implicit_config_is_untrusted(path, &[]) {
		return false;
	}
	let root = absolute_canonical(project_root);
	let Ok(canonical) = fs::canonicalize(path) else {
		return false;
	};
	canonical.starts_with(&root)
}

/// Convert `<config dir>/hooks/{pre,post}/<tool>[.ext]` scripts into hook
/// rules (`capability/hook.ts`: the filename stem is the tool, `*` matches
/// every tool). Hidden files and non-files are ignored. When `project_root` is
/// supplied, a script whose canonical path escapes it is skipped with a
/// warning instead of being executed.
fn script_hooks(config_dir: &Path, project_root: Option<&Path>) -> HookConfig {
	let mut rules = Vec::new();
	for (kind, event) in [
		("pre", pi_agent::hooks::HookEvent::PreToolUse),
		("post", pi_agent::hooks::HookEvent::PostToolUse),
	] {
		let dir = config_dir.join("hooks").join(kind);
		let Ok(entries) = fs::read_dir(&dir) else {
			continue;
		};
		let mut paths: Vec<PathBuf> = entries
			.flatten()
			.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
			.map(|entry| entry.path())
			.filter(|path| {
				!path
					.file_name()
					.and_then(|name| name.to_str())
					.is_some_and(|name| name.starts_with('.'))
			})
			.collect();
		paths.sort();
		for path in paths {
			if let Some(root) = project_root
				&& !project_surface_is_local(&path, root)
			{
				eprintln!(
					"warning: ignoring project hook script {}: path escapes the project root",
					path.display()
				);
				continue;
			}
			let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
				continue;
			};
			let stem = file_name
				.rsplit_once('.')
				.map_or(file_name, |(stem, _)| stem);
			let matcher = (stem != "*").then(|| stem.to_string());
			rules.push(pi_agent::hooks::HookRule {
				event,
				matcher,
				invocation: pi_agent::hooks::HookInvocation::Argv(vec![
					path.to_string_lossy().into_owned(),
				]),
				timeout_ms: pi_agent::hooks::DEFAULT_HOOK_TIMEOUT_MS,
				fail_closed: false,
			});
		}
	}
	HookConfig::new(rules)
}

/// Extract an `mcpServers`-shaped map from a client-specific config document.
/// Returns `Ok(None)` when the file has no MCP section.
fn mcp_servers_from_source(
	source_client: &str,
	content: &str,
	path: &Path,
) -> std::result::Result<Option<serde_json::Map<String, serde_json::Value>>, String> {
	if source_client == "codex" {
		return Ok(codex_mcp_servers_from_toml(content));
	}
	let val: serde_json::Value = serde_json::from_str(content)
		.map_err(|err| format!("Failed to parse JSON in {}: {err}", path.display()))?;
	let servers = match source_client {
		"vscode" => val
			.get("mcp")
			.and_then(|mcp| mcp.get("servers"))
			.and_then(|v| v.as_object())
			.cloned(),
		"opencode" => val.get("mcp").and_then(|v| v.as_object()).map(|mcp| {
			mcp.iter()
				.map(|(name, entry)| {
					let mut normalized = serde_json::Map::new();
					if let Some(obj) = entry.as_object() {
						for (key, value) in obj {
							match key.as_str() {
								"type" => {
									if let Some(kind) = value.as_str() {
										let transport = match kind {
											"local" => "stdio",
											"remote" => "http",
											other => other,
										};
										normalized.insert(
											"transport".to_string(),
											serde_json::Value::String(transport.to_string()),
										);
									}
								},
								"command" if value.is_array() => {
									if let Some(arr) = value.as_array() {
										if let Some(cmd) = arr.first().and_then(|v| v.as_str()) {
											normalized.insert(
												"command".to_string(),
												serde_json::Value::String(cmd.to_string()),
											);
										}
										if arr.len() > 1 {
											normalized.insert(
												"args".to_string(),
												serde_json::Value::Array(arr[1..].to_vec()),
											);
										}
									}
								},
								"environment" => {
									normalized.insert("env".to_string(), value.clone());
								},
								_ => {
									normalized.insert(key.clone(), value.clone());
								},
							}
						}
					}
					(name.clone(), serde_json::Value::Object(normalized))
				})
				.collect::<serde_json::Map<_, _>>()
		}),
		_ => val.get("mcpServers").and_then(|v| v.as_object()).cloned(),
	};
	Ok(servers)
}

/// Minimal `[mcp_servers.<name>]` extractor for Codex `config.toml`.
/// Avoids a new crate dependency; only reads the keys the MCP parser needs.
fn codex_mcp_servers_from_toml(
	content: &str,
) -> Option<serde_json::Map<String, serde_json::Value>> {
	let mut servers = serde_json::Map::new();
	let mut current: Option<(String, serde_json::Map<String, serde_json::Value>)> = None;
	let flush = |current: &mut Option<(String, serde_json::Map<String, serde_json::Value>)>,
	             servers: &mut serde_json::Map<String, serde_json::Value>| {
		if let Some((name, map)) = current.take() {
			servers.insert(name, serde_json::Value::Object(map));
		}
	};
	for raw in content.lines() {
		let line = raw.trim();
		if line.is_empty() || line.starts_with('#') {
			continue;
		}
		if let Some(rest) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
			flush(&mut current, &mut servers);
			if let Some(name) = rest.strip_prefix("mcp_servers.") {
				let name = name.trim().trim_matches('"').trim_matches('\'');
				if !name.is_empty() {
					current = Some((name.to_string(), serde_json::Map::new()));
				}
			} else {
				current = None;
			}
			continue;
		}
		let Some((_, map)) = current.as_mut() else {
			continue;
		};
		let Some((key, value)) = line.split_once('=') else {
			continue;
		};
		let key = key.trim();
		let value = value.trim();
		let json = if value == "true" {
			serde_json::Value::Bool(true)
		} else if value == "false" {
			serde_json::Value::Bool(false)
		} else if let Some(text) = value
			.strip_prefix('"')
			.and_then(|s| s.strip_suffix('"'))
			.or_else(|| value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
		{
			serde_json::Value::String(text.to_string())
		} else if let Some(inner) = value.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
			let items = inner
				.split(',')
				.filter_map(|item| {
					let item = item.trim();
					item
						.strip_prefix('"')
						.and_then(|s| s.strip_suffix('"'))
						.or_else(|| item.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
						.map(|s| serde_json::Value::String(s.to_string()))
				})
				.collect::<Vec<_>>();
			serde_json::Value::Array(items)
		} else if let Ok(number) = value.parse::<i64>() {
			serde_json::Value::Number(number.into())
		} else {
			continue;
		};
		let mapped_key = match key {
			"http_headers" => "headers",
			other => other,
		};
		map.insert(mapped_key.to_string(), json);
	}
	flush(&mut current, &mut servers);
	if servers.is_empty() {
		None
	} else {
		Some(servers)
	}
}

/// Discover MCP servers following discovery priority:
/// 1. <cwd>/.aragent/mcp.json, .mcp.json
/// 2. <cwd>/.omp/mcp.json, .mcp.json
/// 3. <agent_dir>/mcp.json, .mcp.json
/// 4. other clients (claude / cursor / vscode / opencode / codex / root mcp.json)
///
/// `enable_project_config` is `mcp.enableProjectConfig`; when false the
/// project-level entries are ignored while the user-level `agent_dir` files
/// stay active. Per-source disable toggles and disabled-name shadowing are
/// preserved.
#[must_use]
pub fn discover_mcp_servers_with_paths(
	cwd: &Path,
	agent_dir: &Path,
	enable_project_config: bool,
) -> McpDiscoveryReport {
	// (path, host_class, source_client)
	let mut candidate_paths: Vec<(PathBuf, bool, &'static str)> = Vec::with_capacity(24);
	if enable_project_config {
		let project_aragent = dirs::project_aragent_dir(cwd);
		candidate_paths.push((project_aragent.join("mcp.json"), false, "aragent"));
		candidate_paths.push((project_aragent.join(".mcp.json"), false, "aragent"));
		candidate_paths.push((cwd.join(".omp").join("mcp.json"), false, "omp"));
		candidate_paths.push((cwd.join(".omp").join(".mcp.json"), false, "omp"));
	}
	candidate_paths.push((agent_dir.join("mcp.json"), true, "aragent"));
	candidate_paths.push((agent_dir.join(".mcp.json"), true, "aragent"));
	if enable_project_config {
		candidate_paths.push((cwd.join(".claude.json"), false, "claude"));
		candidate_paths.push((cwd.join(".claude").join("mcp.json"), false, "claude"));
		candidate_paths.push((cwd.join(".claude").join(".mcp.json"), false, "claude"));
		candidate_paths.push((cwd.join(".cursor").join("mcp.json"), false, "cursor"));
		candidate_paths.push((cwd.join(".vscode").join("mcp.json"), false, "vscode"));
		candidate_paths.push((cwd.join("opencode.json"), false, "opencode"));
		candidate_paths.push((cwd.join("opencode.jsonc"), false, "opencode"));
		candidate_paths.push((cwd.join("mcp.json"), false, "mcp-json"));
		candidate_paths.push((cwd.join(".mcp.json"), false, "mcp-json"));
	}
	if let Some(home) = dirs::home_dir() {
		candidate_paths.push((home.join(".claude.json"), true, "claude"));
		candidate_paths.push((home.join(".claude").join("mcp.json"), true, "claude"));
		candidate_paths.push((home.join(".cursor").join("mcp.json"), true, "cursor"));
		candidate_paths.push((home.join(".codex").join("config.toml"), true, "codex"));
	}

	let mut report = McpDiscoveryReport::default();
	let mut seen_paths = HashSet::new();
	let canonical_or_self =
		|path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
	let project_root = fs::canonicalize(cwd)
		.or_else(|_| std::path::absolute(cwd))
		.unwrap_or_else(|_| cwd.to_path_buf());
	let trust_roots = [project_root.clone()];
	let is_untrusted = |path: &Path| implicit_config_is_untrusted(path, &trust_roots);
	// Project MCP servers always keep `trusted = false` so the runtime launch
	// gate and deferred `${ENV}` expansion apply to repository-controlled
	// transports. Discovery itself is no longer gated on the workspace trust
	// store: trust exists to gate approvals, and MCP launching is separately
	// gated per server.

	// Step 1: Collect user-level disabledServers and enabledServers ONLY from
	// agent_dir configs. A host path that resolves into the project (symlink
	// alias) is repository-controlled and contributes no user-level policy.
	let mut disabled_servers = HashSet::new();
	let mut forced_enabled_servers = HashSet::new();
	let user_candidate_paths = [agent_dir.join("mcp.json"), agent_dir.join(".mcp.json")];

	for path in &user_candidate_paths {
		if !path.is_file() || is_untrusted(path) {
			continue;
		}
		if let Ok(content) = fs::read_to_string(path) {
			if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
				if let Some(arr) = val.get("disabledServers").and_then(|v| v.as_array()) {
					for item in arr {
						if let Some(s) = item.as_str() {
							disabled_servers.insert(s.to_string());
						}
					}
				}
				if let Some(arr) = val.get("enabledServers").and_then(|v| v.as_array()) {
					for item in arr {
						if let Some(s) = item.as_str() {
							forced_enabled_servers.insert(s.to_string());
						}
					}
				}
			}
		}
	}

	// Step 2: Iterate paths in priority order with first-wins key reservation
	let mut seen_servers = HashSet::new();

	for (path, host_class, source_client) in &candidate_paths {
		let canonical = canonical_or_self(path);
		if !seen_paths.insert(canonical.clone()) {
			continue;
		}
		if !path.is_file() {
			continue;
		}
		// Project candidates must be regular local surfaces. A symlinked or
		// hardlinked alias resolves outside the checkout, so it is
		// repository-controlled bytes rather than a workspace file.
		if !*host_class && !project_surface_is_local(path, &project_root) {
			report.warnings.push(format!(
				"ignoring project MCP file {}: path escapes the project root",
				path.display()
			));
			continue;
		}
		let untrusted_host_alias = *host_class && is_untrusted(path);
		if !enable_project_config && untrusted_host_alias {
			continue;
		}
		// Host candidates that resolve into, or share an inode with, the project
		// are aliases of repository-controlled bytes, not host trust. Project
		// candidates are always `trusted = false`: workspace trust is reported
		// separately and never bypasses the launch-time approval gate.
		let trusted = *host_class && !untrusted_host_alias;

		let content = match fs::read_to_string(path) {
			Ok(c) => c,
			Err(err) => {
				report
					.warnings
					.push(format!("Failed to read {}: {err}", path.display()));
				continue;
			},
		};

		let servers_map = match mcp_servers_from_source(*source_client, &content, path) {
			Ok(Some(map)) => map,
			Ok(None) => continue,
			Err(err) => {
				report.warnings.push(err);
				continue;
			},
		};

		for (server_name, server_val) in servers_map {
			if seen_servers.contains(&server_name) {
				// Shadowed by higher-priority configuration
				continue;
			}
			seen_servers.insert(server_name.clone());

			if !is_valid_mcp_server_name(&server_name) {
				report.warnings.push(format!(
					"Server \"{server_name}\" in {}: invalid server name",
					path.display()
				));
				continue;
			}

			let (enabled_opt, enabled_warn) = parse_enabled_value(server_val.get("enabled"));
			if let Some(warn) = enabled_warn {
				report
					.warnings
					.push(format!("MCP server \"{server_name}\": {warn}"));
			}

			let is_explicitly_disabled = enabled_opt == Some(false);
			let is_denylisted = disabled_servers.contains(&server_name);
			let is_forced_enabled = forced_enabled_servers.contains(&server_name);

			if is_denylisted || (is_explicitly_disabled && !is_forced_enabled) {
				// Suppressed/disabled: shadows lower priority, but is not spawned
				continue;
			}

			let parsed = if trusted {
				parse_and_validate_mcp_server(&server_name, &server_val)
			} else {
				parse_and_validate_mcp_server_unexpanded(&server_name, &server_val)
			};
			match parsed {
				Ok(config) => {
					report.servers.push(DiscoveredMcpServer {
						name: server_name,
						config,
						source_path: path.clone(),
						source_client,
						trusted,
					});
				},
				Err(err) => {
					report
						.warnings
						.push(format!("Server \"{server_name}\" in {}: {err}", path.display()));
				},
			}
		}
	}
	let mut all_names: Vec<String> = seen_servers.into_iter().collect();
	all_names.sort();
	report.all_server_names = all_names;

	report
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn config_merge_copies_tier_family_selections() {
		let mut base = Config::default();
		let mut overlay = Config::default();
		overlay.tier_anthropic = Some("priority".to_string());
		overlay.tier_openai = Some("flex".to_string());
		base.merge(overlay);
		assert_eq!(base.tier_anthropic.as_deref(), Some("priority"));
		assert_eq!(base.tier_openai.as_deref(), Some("flex"));
		assert_eq!(base.tier_google, None);
	}

	#[test]
	fn config_merge_clears_lower_tier_with_explicit_none_or_null() {
		let mut base = Config::default();
		base.tier_anthropic = Some("priority".to_string());
		base.tier_openai = Some("flex".to_string());

		let mut overlay = Config::default();
		overlay.tier_anthropic = Some("none".to_string());
		base.merge(overlay);
		assert_eq!(base.tier_anthropic.as_deref(), Some("none"));
		assert_eq!(base.tier_openai.as_deref(), Some("flex"));
		// configured_service_tiers() drops "none" so the family is omitted
		let live = base.configured_service_tiers();
		assert_eq!(live.get("anthropic"), None);
		assert_eq!(live.get("openai").map(String::as_str), Some("flex"));
	}

	#[test]
	fn apply_nested_settings_preserves_none_and_null_clears() {
		let yaml_val: Value = yaml::parse(
			"tier:
  anthropic: none
  openai: null
",
		)
		.expect("yaml");
		let mut config = Config::default();
		apply_nested_settings(&mut config, &yaml_val, Path::new("settings.json")).expect("parse");
		assert_eq!(config.tier_anthropic.as_deref(), Some("none"));
		assert_eq!(config.tier_openai.as_deref(), Some("none"));
		assert!(config.configured_service_tiers().is_empty());
	}

	#[test]
	fn diagnostics_enabled_defaults_true_and_merges_off() {
		let default = parse_config("").expect("default");
		assert!(default.diagnostics.enabled());
		let off = parse_config("diagnostics:\n  enabled: false\n").expect("off");
		assert!(!off.diagnostics.enabled());
		let dotted = parse_config("\"diagnostics.enabled\": false\n").expect("dotted");
		assert!(!dotted.diagnostics.enabled());
		let mut layered = default;
		layered.merge(off);
		assert!(!layered.diagnostics.enabled());
	}

	#[test]
	fn project_settings_cannot_reenable_host_disabled_diagnostics() {
		let nanos = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.map_or(0, |elapsed| elapsed.as_nanos());
		let root = std::env::temp_dir()
			.join(format!("aragent-project-diagnostics-{}-{nanos}", std::process::id()));
		let settings_dir = dirs::project_aragent_dir(&root);
		fs::create_dir_all(&settings_dir).expect("settings dir");
		let settings = settings_dir.join("settings.json");
		fs::write(&settings, r#"{"diagnostics":{"enabled":true}}"#).expect("settings");

		// Host opt-out wins over an implicit project re-enable.
		let mut host_off = Config::default();
		host_off.diagnostics.enabled = Some(false);
		Config::apply_project_layers(&mut host_off, &root).expect("project layer");
		assert_eq!(host_off.diagnostics.enabled, Some(false));
		// An explicit operator overlay is applied after the project layers and
		// may deliberately re-enable the trace.
		host_off.merge(parse_config("diagnostics:\n  enabled: true\n").expect("operator"));
		assert_eq!(host_off.diagnostics.enabled, Some(true));

		// A host that did not opt out keeps its own value.

		let mut host_on = Config::default();
		host_on.diagnostics.enabled = Some(true);
		Config::apply_project_layers(&mut host_on, &root).expect("project layer");
		assert_eq!(host_on.diagnostics.enabled, Some(true));

		// A project may still tighten (disable) a host default.
		fs::write(&settings, r#"{"diagnostics":{"enabled":false}}"#).expect("settings");
		let mut defaulted = Config::default();
		Config::apply_project_layers(&mut defaulted, &root).expect("project layer");
		assert_eq!(defaulted.diagnostics.enabled, Some(false));

		let _ = fs::remove_dir_all(root);
	}
	#[test]
	fn config_api_key_is_registered_for_exact_redaction() {
		// A key written literally into config.yml never touches the credential
		// store, so `resolve_api_key` is the only place it can be registered.
		let provider = ProviderConfig {
			api_key: Some("cfg-file-key-9f2c4d71ab".to_string()),
			..ProviderConfig::default()
		};
		let resolved = provider.resolve_api_key().expect("literal key");
		assert_eq!(resolved, "cfg-file-key-9f2c4d71ab");
		let redacted = crate::auth::error::redact_free_text("key=cfg-file-key-9f2c4d71ab end");
		assert_eq!(redacted, "key=[REDACTED] end");
	}

	#[test]
	fn model_request_timeout_parses_and_merges() {
		let config =
			parse_config("model:\n  requestTimeout:\n    timeoutMs: 30000\n    maxRetries: 2\n")
				.expect("request timeout");
		assert_eq!(config.model_request_timeout.timeout(), Some(std::time::Duration::from_secs(30)));
		assert_eq!(config.model_request_timeout.max_retries(), 2);
		assert!(config.model_request_timeout.effective().is_enabled());

		let disabled =
			parse_config("model:\n  requestTimeout:\n    timeoutMs: 0\n").expect("disabled timeout");
		assert_eq!(disabled.model_request_timeout.timeout(), None);
		assert!(!disabled.model_request_timeout.effective().is_enabled());

		let defaulted = Config::default();
		assert_eq!(defaulted.model_request_timeout.max_retries(), 2);
		assert_eq!(
			defaulted.model_request_timeout.timeout(),
			Some(std::time::Duration::from_secs(300))
		);
		assert!(defaulted.model_request_timeout.effective().is_enabled());
		assert_eq!(
			parse_config("").expect("empty").model_request_timeout,
			defaulted.model_request_timeout
		);

		let mut base =
			parse_config("model:\n  requestTimeout:\n    timeoutMs: 1000\n").expect("base");
		base.merge(parse_config("model:\n  requestTimeout:\n    maxRetries: 1\n").expect("overlay"));
		assert_eq!(base.model_request_timeout.timeout(), Some(std::time::Duration::from_secs(1)));
		assert_eq!(base.model_request_timeout.max_retries(), 1);
	}

	#[test]
	fn tool_call_loop_guard_parser_accepts_threshold_one_and_yaml_lists() {
		let config = parse_config(
			"model:
  toolCallLoopGuard:
    threshold: 1
    exemptTools: [hub, advise]
",
		)
		.expect("loop guard");
		assert_eq!(config.tool_call_loop_guard.threshold(), 1);
		assert!(config.tool_call_loop_guard.exempt("advise"));
		assert!(!config.tool_call_loop_guard.exempt("read"));
	}

	fn parse_config(text: &str) -> Result<Config> {
		Config::from_value(&yaml::parse(text).expect("yaml"), Path::new("test.yml"))
	}

	#[test]
	fn ask_settings_parse_seconds_and_migrate_legacy_milliseconds() {
		let config = parse_config("ask:\n  enabled: false\n  timeout: 15\n").expect("ask");
		assert!(!config.ask.enabled());
		assert_eq!(config.ask.timeout(), Some(std::time::Duration::from_secs(15)));

		let legacy = parse_config("ask:\n  timeout: 1500\n").expect("legacy timeout");
		assert_eq!(legacy.ask.timeout(), Some(std::time::Duration::from_secs(2)));

		let disabled = parse_config("ask:\n  timeout: 0\n").expect("disabled");
		assert_eq!(disabled.ask.timeout_ms, Some(0));
		assert_eq!(disabled.ask.timeout(), None);
		assert!(disabled.ask.enabled());

		let boundary = parse_config("ask:\n  timeout: 1000\n").expect("boundary");
		assert_eq!(boundary.ask.timeout(), Some(std::time::Duration::from_secs(1000)));

		assert!(parse_config("ask:\n  timeout: -1\n").is_err());
		assert!(parse_config("ask:\n  timeout: soon\n").is_err());
		assert!(parse_config("ask:\n  enabled: maybe\n").is_err());

		let mut base = parse_config("ask:\n  timeout: 30\n").expect("base");
		let overlay = parse_config("ask:\n  timeout: 0\n").expect("overlay");
		base.merge(overlay);
		assert_eq!(base.ask.timeout(), None, "explicit 0 must disable a lower layer");
	}

	#[test]
	fn memory_autolearn_and_skills_settings_parse_like_ts() {
		let defaults = Config::default();
		assert_eq!(defaults.memory_backend(), MemoryBackend::Off);
		assert!(!defaults.autolearn.enabled());
		assert!(!defaults.autolearn.auto_continue());
		assert_eq!(defaults.autolearn.min_tool_calls(), DEFAULT_MIN_TOOL_CALLS);
		assert!(defaults.skills.enabled());
		assert!(defaults.skills.enable_skill_commands());
		assert!(defaults.skills.enable_pi_project());
		assert!(defaults.skills.custom_directories().is_empty());

		let explicit = parse_config(
			"memory:\n  backend: local\nautolearn:\n  enabled: true\n  autoContinue: true\n  \
			 minToolCalls: 2\nskills:\n  enabled: false\n  enableClaudeProject: false\n  \
			 customDirectories: [~/shared/skills]\n  ignoredSkills: [draft]\n  \
			 includeSkills: [rev*]\n",
		)
		.expect("settings");
		assert_eq!(explicit.memory_backend(), MemoryBackend::Local);
		assert!(explicit.autolearn.enabled());
		assert!(explicit.autolearn.auto_continue());
		assert_eq!(explicit.autolearn.min_tool_calls(), 2);
		assert!(!explicit.skills.enabled());
		assert!(!explicit.skills.enable_claude_project());
		assert!(explicit.skills.enable_claude_user());
		assert_eq!(explicit.skills.custom_directories(), [PathBuf::from("~/shared/skills")]);
		assert_eq!(explicit.skills.ignored_skills(), ["draft"]);
		assert_eq!(explicit.skills.include_skills(), ["rev*"]);

		// Dotted settings keys (settings.json style) resolve like nested maps.
		let dotted = parse_config(
			"memory.backend: off\nautolearn.enabled: true\nskills.enableSkillCommands: false\n",
		)
		.expect("dotted settings");
		assert_eq!(dotted.memory_backend(), MemoryBackend::Off);
		assert!(dotted.autolearn.enabled());
		assert!(!dotted.skills.enable_skill_commands());

		// Legacy `memories.enabled` maps exactly like the TS migration, and an
		// explicit backend always wins over it.
		let legacy_on = parse_config("memories:\n  enabled: true\n").expect("legacy on");
		assert_eq!(legacy_on.memory_backend(), MemoryBackend::Local);
		let legacy_off = parse_config("memories:\n  enabled: false\n").expect("legacy off");
		assert_eq!(legacy_off.memory_backend(), MemoryBackend::Off);
		let explicit_wins =
			parse_config("memory:\n  backend: off\nmemories:\n  enabled: true\n").expect("wins");
		assert_eq!(explicit_wins.memory_backend(), MemoryBackend::Off);
		// `mnemosyne` is the pre-rename spelling the TS migration rewrites.
		let renamed = parse_config("memory:\n  backend: mnemosyne\n").expect("renamed");
		assert_eq!(renamed.memory_backend(), MemoryBackend::Mnemopi);
		assert!(parse_config("memory:\n  backend: nope\n").is_err());

		// Overlays replace only the leaves they set.
		let mut base =
			parse_config("autolearn:\n  enabled: true\n  minToolCalls: 9\n").expect("base");
		let overlay = parse_config("autolearn:\n  autoContinue: true\n").expect("overlay");
		base.merge(overlay);
		assert!(base.autolearn.enabled());
		assert!(base.autolearn.auto_continue());
		assert_eq!(base.autolearn.min_tool_calls(), 9);
	}

	#[test]
	fn later_overlay_wins_per_scalar_and_per_provider_field() {
		let mut base = parse_config(
			"defaultModel: a\nproviders:\n  openai:\n    baseUrl: https://one\n    apiKey: \
			 ONE_KEY\nallow: [read]\n",
		)
		.expect("base");
		let overlay = parse_config(
			"defaultModel: b\nproviders:\n  openai:\n    baseUrl: https://two\n    headers:\n      \
			 X-Test: '1'\nallow: [bash, edit]\n",
		)
		.expect("overlay");
		base.merge(overlay);
		assert_eq!(base.default_model.as_deref(), Some("b"));
		let openai = base.providers.get("openai").expect("provider");
		assert_eq!(openai.base_url.as_deref(), Some("https://two"));
		assert_eq!(openai.api_key.as_deref(), Some("ONE_KEY"));
		assert_eq!(openai.headers.get("X-Test").map(String::as_str), Some("1"));
		assert_eq!(base.allow, ["bash", "edit"]);
	}

	#[test]
	fn unknown_root_keys_are_ignored() {
		// The config file is shared with the full TS app; extra keys
		// (setupVersion etc.) must not break the headless binary.
		let config = parse_config("setupVersion: 3\ndefaultModel: m\n").expect("parse");
		assert_eq!(config.default_model.as_deref(), Some("m"));
	}

	#[test]
	fn disabled_providers_parse_plain_and_path_scoped_entries() {
		let config = parse_config(
			"disabledProviders:\n  - openai\n  - path: /work/project\n    providers: [local, acme]\n  - paths:\n      - /work\n    values:\n      - ollama\n  - providers: [ignored]\n",
		)
		.expect("disabledProviders");
		assert_eq!(
			config.disabled_providers(Path::new("/work/project/sub")),
			["openai", "local", "acme", "ollama"]
		);
		assert_eq!(config.disabled_providers(Path::new("/elsewhere")), ["openai"]);

		// Later layers replace the array, like every other settings scalar.
		let mut base = parse_config("disabledProviders: [openai]\n").expect("base");
		base.merge(parse_config("disabledProviders: [local]\n").expect("overlay"));
		assert_eq!(base.disabled_providers(Path::new("/elsewhere")), ["local"]);

		assert!(parse_config("disabledProviders: openai\n").is_err());
	}

	#[test]
	fn disabled_provider_scope_normalizes_dot_and_parent_components() {
		let config =
			parse_config("disabledProviders:\n  - path: /work/project\n    providers: [acme]\n")
				.expect("scoped");
		// cwd-side `..`/`.` collapse before the prefix check.
		assert_eq!(config.disabled_providers(Path::new("/work/../work/project/sub")), ["acme"]);
		assert_eq!(config.disabled_providers(Path::new("/work/./project")), ["acme"]);
		// Escaping the prefix must not disable anything.
		assert!(
			config
				.disabled_providers(Path::new("/work/project/../other"))
				.is_empty()
		);
		assert!(
			config
				.disabled_providers(Path::new("/work/project/.."))
				.is_empty()
		);

		// Prefix-side `..` collapses too.
		let config =
			parse_config("disabledProviders:\n  - path: /work/../project\n    providers: [beta]\n")
				.expect("scoped");
		assert_eq!(config.disabled_providers(Path::new("/project/sub")), ["beta"]);
		assert!(
			config
				.disabled_providers(Path::new("/project/../other"))
				.is_empty()
		);
	}

	#[test]
	fn implicit_config_trust_ignores_missing_file_and_filesystem_root() {
		let nanos = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.map(|elapsed| elapsed.as_nanos())
			.unwrap_or_default();
		let base = std::env::temp_dir().join(format!(
			"aragent-trust-{}-{nanos}",
			std::process::id()
		));
		let project = base.join("project");
		fs::create_dir_all(&project).expect("project dir");
		let config = base.join("config.yml");
		fs::write(&config, "approvalMode: yolo\n").expect("config file");

		// Android starts the runtime with cwd `/`; a root trust boundary would
		// otherwise classify every host file as project content.
		assert!(!implicit_config_is_untrusted(&config, &[PathBuf::from("/")]));
		// A genuinely missing layer is absence, not a hostile source.
		assert!(!implicit_config_is_untrusted(
			&base.join("missing.yml"),
			&[project.clone()]
		));
		// Repository content stays untrusted.
		let inside = project.join("config.yml");
		fs::write(&inside, "approvalMode: yolo\n").expect("project config");
		assert!(implicit_config_is_untrusted(&inside, &[project]));

		fs::remove_dir_all(&base).ok();
	}

	#[test]
	fn missing_overlay_is_a_hard_error() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		// Isolate the base config too: a developer `~/.omp/agent/config.yml` or a
		// shell-exported override must not change this test's inputs.
		let empty = std::env::temp_dir().join(format!("aragent-config-{}", std::process::id()));
		let previous_agent = env::var_os("PI_CODING_AGENT_DIR");
		let previous_config = env::var_os("PI_CONFIG_DIR");
		// SAFETY: guarded by TEST_ENV_LOCK, like the other env-mutating tests.
		unsafe {
			env::set_var("PI_CONFIG_DIR", &empty);
			env::set_var("PI_CODING_AGENT_DIR", empty.join("agent"));
		}
		let result = Config::load(&[PathBuf::from("/nonexistent/omp-config.yml")]);
		unsafe {
			match previous_agent {
				Some(value) => env::set_var("PI_CODING_AGENT_DIR", value),
				None => env::remove_var("PI_CODING_AGENT_DIR"),
			}
			match previous_config {
				Some(value) => env::set_var("PI_CONFIG_DIR", value),
				None => env::remove_var("PI_CONFIG_DIR"),
			}
		}
		let err = result.err().expect("missing overlay must fail");
		assert!(err.to_string().contains("config file not found"), "error was {err}");
	}

	#[test]
	fn base_path_reads_current_then_legacy_user_root() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let home = std::env::temp_dir().join(format!("aragent-config-dual-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&home);
		let legacy = home.join(".omp/agent/config.yml");
		let current = home.join(".aragent/agent/config.yml");
		std::fs::create_dir_all(legacy.parent().unwrap()).expect("legacy dir");
		std::fs::write(&legacy, "defaultModel: legacy/model\n").expect("legacy config");
		let keys = [
			"HOME",
			"PI_CONFIG_DIR",
			"PI_CODING_AGENT_DIR",
			"ARAGENT_PROFILE",
			"OMP_PROFILE",
			"PI_PROFILE",
		];
		let saved = keys.map(std::env::var_os);
		// SAFETY: guarded by TEST_ENV_LOCK, like the other env-mutating tests.
		unsafe {
			env::set_var("HOME", &home);
			for key in
				["PI_CONFIG_DIR", "PI_CODING_AGENT_DIR", "ARAGENT_PROFILE", "OMP_PROFILE", "PI_PROFILE"]
			{
				env::remove_var(key);
			}
		}
		let legacy_path = base_path();
		std::fs::create_dir_all(current.parent().unwrap()).expect("current dir");
		std::fs::write(&current, "defaultModel: current/model\n").expect("current config");
		let current_path = base_path();
		std::fs::remove_file(&current).expect("remove current");
		// SAFETY: guarded by TEST_ENV_LOCK.
		unsafe { env::set_var("PI_CONFIG_DIR", home.join(".elsewhere")) };
		let explicit_path = base_path();
		unsafe {
			for (key, value) in keys.into_iter().zip(saved) {
				match value {
					Some(value) => env::set_var(key, value),
					None => env::remove_var(key),
				}
			}
		}
		let _ = std::fs::remove_dir_all(&home);
		assert_eq!(legacy_path, Some(legacy), "legacy config stays readable");
		assert_eq!(current_path, Some(current), "the current root wins");
		assert_eq!(explicit_path, None, "an explicit PI_CONFIG_DIR disables the legacy fallback");
	}

	#[test]
	fn goal_settings_default_and_overlay() {
		let default = parse_config("").expect("default");
		assert_eq!(default.goal.enabled, None);
		assert!(default.goal.enabled());
		assert_eq!(default.goal.continuation_modes(), vec!["interactive".to_string()]);
		assert!(
			!crate::goal::headless_continuation_allowed(&default.goal.continuation_modes()),
			"headless continuation is opt-in"
		);

		let explicit =
			parse_config("goal:\n  enabled: false\n  continuationModes:\n    - headless\n")
				.expect("explicit");
		assert!(!explicit.goal.enabled());
		assert_eq!(explicit.goal.continuation_modes(), vec!["headless".to_string()]);
		assert!(crate::goal::headless_continuation_allowed(&explicit.goal.continuation_modes()));

		let dotted = parse_config("\"goal.enabled\": false\n").expect("dotted");
		assert!(!dotted.goal.enabled());
		assert_eq!(dotted.goal.continuation_modes(), vec!["interactive".to_string()]);
		assert!(parse_config("goal:\n  enabled: maybe\n").is_err());
	}

	#[test]
	fn invalid_approval_mode_and_auth_are_rejected() {
		assert!(parse_config("approvalMode: sometimes\n").is_err());
		assert!(parse_config("providers:\n  p:\n    auth: magic\n").is_err());
	}

	#[test]
	fn lsp_debug_checkpoint_settings_default_and_overlay() {
		let default = parse_config("").expect("default");
		assert_eq!(default.lsp.enabled, None);
		assert_eq!(default.lsp.shared, None);
		assert_eq!(default.debug.enabled, None);
		assert_eq!(default.checkpoint.enabled, None);
		assert!(default.lsp.shared());
		assert!(!default.lsp.enabled(), "lsp.enabled defaults to off");
		assert!(default.debug.enabled());
		assert!(!default.checkpoint.enabled());

		let lsp_enabled = parse_config("lsp:\n  enabled: true\n").expect("lsp enabled");
		assert!(lsp_enabled.lsp.enabled());

		// Explicit `false` reaches the accessor and wins over a lower layer's
		// `true`, one group at a time.
		let explicit = parse_config(
			"lsp:\n  enabled: false\n  shared: false\ndebug:\n  enabled: false\ncheckpoint:\n  enabled: \
			 true\n",
		)
		.expect("explicit");
		assert_eq!(explicit.lsp.enabled, Some(false));
		assert_eq!(explicit.lsp.shared, Some(false));
		assert_eq!(explicit.debug.enabled, Some(false));
		assert_eq!(explicit.checkpoint.enabled, Some(true));

		let mut layered = parse_config(
			"lsp:\n  enabled: true\n  shared: true\ndebug:\n  enabled: true\ncheckpoint:\n  enabled: \
			 false\n",
		)
		.expect("base");
		layered.merge(
			parse_config(
				"lsp:\n  enabled: false\n  shared: false\ndebug:\n  enabled: false\ncheckpoint:\n  \
				 enabled: true\n",
			)
			.expect("overlay"),
		);
		assert!(!layered.lsp.enabled() && !layered.lsp.shared());
		assert!(!layered.debug.enabled());
		assert!(layered.checkpoint.enabled());

		// Absent keys in a higher layer preserve the lower layer.
		layered.merge(parse_config("lsp:\n  enabled: true\n").expect("partial overlay"));
		assert!(layered.lsp.enabled());
		assert!(!layered.lsp.shared(), "absent key must keep the lower layer");

		// Quoted dotted schema paths parse too, and the nested form wins.
		let dotted = parse_config(
			"\"lsp.enabled\": false\n\"lsp.shared\": false\n\
			 \"debug.enabled\": false\n\"checkpoint.enabled\": true\n",
		)
		.expect("dotted");
		assert_eq!(dotted.lsp.enabled, Some(false));
		assert_eq!(dotted.lsp.shared, Some(false));
		assert_eq!(dotted.debug.enabled, Some(false));
		assert_eq!(dotted.checkpoint.enabled, Some(true));

		let both = parse_config("lsp:\n  enabled: true\n\"lsp.enabled\": false\n").expect("both");
		assert_eq!(both.lsp.enabled, Some(true), "nested wins over dotted");

		// A non-object group is dropped whole like the upstream group-shadow
		// guard: its leaves fall back to defaults, and the dotted form is not
		// consulted once the group key exists.
		let shadow = parse_config("lsp: false\n").expect("group shadow");
		assert_eq!(shadow.lsp.enabled, None);
		assert!(!shadow.lsp.enabled() && shadow.lsp.shared());
		let shadow_dotted =
			parse_config("lsp: false\n\"lsp.enabled\": false\n").expect("group shadow dotted");
		assert_eq!(shadow_dotted.lsp.enabled, None);

		// Wrong scalar types fail at the trust boundary with the file path.
		for text in [
			"lsp:\n  enabled: yes\n",
			"lsp:\n  shared: always\n",
			"debug:\n  enabled: 1\n",
			"checkpoint:\n  enabled: off\n",
		] {
			let err = parse_config(text).expect_err(text);
			assert!(err.to_string().contains("test.yml"), "{err}");
		}
	}

	#[test]
	fn eval_and_max_timeout_settings_parse_with_layer_precedence() {
		let config = parse_config(
			"eval:\n  py: false\n  js: true\n  rb: true\n  jl: false\n\
			 python:\n  kernelMode: per-call\n  interpreter: /opt/py\n\
			 ruby:\n  interpreter: /opt/rb\n\
			 tools:\n  maxTimeout: 45\n",
		)
		.expect("eval settings");
		assert_eq!(config.eval_config.python, Some(false));
		assert_eq!(config.eval_config.js, Some(true));
		assert_eq!(config.eval_config.ruby, Some(true));
		assert_eq!(config.eval_config.julia, Some(false));
		assert_eq!(config.eval_config.python_kernel_mode, Some(pi_agent::eval::KernelMode::PerCall));
		assert_eq!(config.eval_config.python_interpreter.as_deref(), Some("/opt/py"));
		assert_eq!(config.eval_config.ruby_interpreter.as_deref(), Some("/opt/rb"));
		assert_eq!(config.max_tool_timeout_secs, Some(45));

		// Empty interpreter means auto-detect, never a literal empty program.
		let empty = parse_config("python:\n  interpreter: \"\"\n").expect("empty interpreter");
		assert_eq!(empty.eval_config.python_interpreter, None);

		// Dotted schema paths work, nested wins, and a bad enum fails the load.
		let dotted =
			parse_config("\"eval.py\": false\n\"python.kernelMode\": session\n").expect("dotted eval");
		assert_eq!(dotted.eval_config.python, Some(false));
		assert_eq!(dotted.eval_config.python_kernel_mode, Some(pi_agent::eval::KernelMode::Session));
		let both = parse_config("eval:\n  py: true\n\"eval.py\": false\n").expect("both");
		assert_eq!(both.eval_config.python, Some(true), "nested wins over dotted");
		assert!(parse_config("python:\n  kernelMode: sometimes\n").is_err());
		assert!(parse_config("eval:\n  py: yes\n").is_err());

		// Higher layer false/true replaces the lower value; absent keys persist.
		let mut layered = parse_config("eval:\n  py: false\n  js: false\n").expect("base");
		layered.merge(parse_config("eval:\n  py: true\n").expect("overlay"));
		assert_eq!(layered.eval_config.python, Some(true));
		assert_eq!(layered.eval_config.js, Some(false));
	}

	#[test]
	fn eval_auto_background_settings_honor_defaults_precedence_and_boundaries() {
		// Upstream defaults: disabled, 60s threshold; neither is materialized
		// until configured so layers can still override independently.
		let default = parse_config("").expect("default");
		assert_eq!(default.eval_config.auto_background_enabled, None);
		assert_eq!(default.eval_config.auto_background_threshold_ms, None);

		let nested =
			parse_config("eval:\n  autoBackground:\n    enabled: true\n    thresholdMs: 250\n")
				.expect("nested auto-background");
		assert_eq!(nested.eval_config.auto_background_enabled, Some(true));
		assert_eq!(nested.eval_config.auto_background_threshold_ms, Some(250));

		// Dotted schema paths work, and the nested group wins, like every other
		// settings leaf.
		let dotted = parse_config(
			"\"eval.autoBackground.enabled\": true\n\"eval.autoBackground.thresholdMs\": 900\n",
		)
		.expect("dotted auto-background");
		assert_eq!(dotted.eval_config.auto_background_enabled, Some(true));
		assert_eq!(dotted.eval_config.auto_background_threshold_ms, Some(900));
		let both = parse_config(
			"eval:\n  autoBackground:\n    enabled: false\n\
			 \"eval.autoBackground.enabled\": true\n",
		)
		.expect("both");
		assert_eq!(both.eval_config.auto_background_enabled, Some(false), "nested wins over dotted");

		// `number` accepts floats and clamps non-positive values to immediate
		// background, matching `resolveAutoBackgroundWaitMs`.
		let boundaries = parse_config("eval:\n  autoBackground:\n    thresholdMs: 12.9\n")
			.expect("float threshold");
		assert_eq!(boundaries.eval_config.auto_background_threshold_ms, Some(12));
		let immediate = parse_config("eval:\n  autoBackground:\n    thresholdMs: -5\n")
			.expect("negative threshold");
		assert_eq!(immediate.eval_config.auto_background_threshold_ms, Some(0));
		let zero =
			parse_config("eval:\n  autoBackground:\n    thresholdMs: 0\n").expect("zero threshold");
		assert_eq!(zero.eval_config.auto_background_threshold_ms, Some(0));

		// Wrong types fail at the trust boundary.
		for text in [
			"eval:\n  autoBackground:\n    enabled: yes\n",
			"eval:\n  autoBackground:\n    thresholdMs: soon\n",
		] {
			let error = parse_config(text).expect_err(text);
			assert!(error.to_string().contains("test.yml"), "{error}");
		}
		// A non-object subgroup shadows its dotted leaves, like the upstream
		// group-shadow guard.
		let shadow =
			parse_config("eval:\n  autoBackground: false\n\"eval.autoBackground.enabled\": true\n")
				.expect("subgroup shadow");
		assert_eq!(shadow.eval_config.auto_background_enabled, None);

		// Per-layer merge: a higher layer owns the threshold it sets and leaves
		// the other key inherited.
		let mut layered =
			parse_config("eval:\n  autoBackground:\n    enabled: true\n    thresholdMs: 250\n")
				.expect("base");
		layered
			.merge(parse_config("eval:\n  autoBackground:\n    thresholdMs: 500\n").expect("overlay"));
		assert_eq!(layered.eval_config.auto_background_enabled, Some(true));
		assert_eq!(layered.eval_config.auto_background_threshold_ms, Some(500));

		// Dotted `tools.maxTimeout` is the schema path form of the nested key.
		let dotted_timeout = parse_config("\"tools.maxTimeout\": 30\n").expect("dotted maxTimeout");
		assert_eq!(dotted_timeout.max_tool_timeout_secs, Some(30));
	}

	#[test]
	fn compaction_settings_parse_thresholds_and_method_order() {
		let defaults = Config::default();
		assert!(defaults.compaction.enabled());
		assert!(defaults.compaction.mid_turn_enabled());
		assert_eq!(defaults.compaction.keep_recent_tokens(), 20_000);
		assert_eq!(
			defaults.compaction.resolve_threshold_tokens(100_000),
			100_000 - CompactionConfig::DEFAULT_RESERVE_TOKENS,
			"absent percent/tokens uses the donor reserve path"
		);
		assert_eq!(
			defaults.compaction.resolve_threshold_tokens(9_999),
			9_999 - 1_499,
			"proportional reserve floors like the donor"
		);
		assert_eq!(defaults.compaction.auto_action(), "context-full");
		assert_eq!(defaults.compaction.idle_timeout_seconds(), 300);

		let parsed = parse_config(concat!(
			"compaction:\n",
			"  enabled: false\n",
			"  midTurnEnabled: false\n",
			"  methodOrder: [shake, soft, snapcompact]\n",
			"  thresholdPercent: 87.5\n",
			"  thresholdTokens: 50000\n",
			"  reserveTokens: 1000\n",
			"  keepRecentTokens: 1234\n",
			"  idleEnabled: true\n",
			"  idleThresholdTokens: 100000\n",
			"  idleTimeoutSeconds: 45\n",
			"  supersedeReads: false\n",
			"  dropUseless: false\n",
			"  handoffSaveToDisk: true\n",
			"  asyncEnabled: false\n",
			"  autoContinue: false\n",
			"  v2RetainedMessageBudget: 9000\n",
			"  remoteEndpoint: https://compact.example.test\n",
		))
		.expect("compaction settings");
		assert!(!parsed.compaction.enabled());
		assert!(!parsed.compaction.mid_turn_enabled());
		assert_eq!(parsed.compaction.threshold_percent, Some(87.5));
		assert_eq!(parsed.compaction.threshold_tokens(), Some(50_000));
		assert_eq!(
			parsed.compaction.resolve_threshold_tokens(100_000),
			50_000,
			"fixed tokens win over percent"
		);
		assert_eq!(parsed.compaction.keep_recent_tokens(), 1234);
		assert_eq!(parsed.compaction.idle_timeout_seconds(), 45);
		assert_eq!(parsed.compaction.idle_threshold_tokens(), 100_000);
		assert_eq!(parsed.compaction.auto_action(), "shake");
		assert_eq!(parsed.compaction.handoff_save_to_disk, Some(true));
		assert_eq!(parsed.compaction.v2_retained_message_budget, Some(9_000));
		assert_eq!(
			parsed.compaction.remote_endpoint.as_deref(),
			Some("https://compact.example.test")
		);
		let options = parsed.compaction.agent_compaction_options();
		assert!(!options.enabled);
		assert!(!options.mid_turn_enabled);
		assert_eq!(options.threshold_tokens, Some(50_000));
		assert_eq!(options.threshold_percent, Some(87.5));
		assert_eq!(options.keep_recent_tokens, 1234);
		assert_eq!(options.reserve_tokens, 1000);
		assert!(!options.prune_superseded_reads);
		assert_eq!(
			options.method_order,
			vec![
				pi_agent::compaction::CompactionMethod::Shake,
				pi_agent::compaction::CompactionMethod::Soft,
				pi_agent::compaction::CompactionMethod::Snapcompact,
			],
			"snapcompact is retained for the RPC session to execute"
		);

		// Donor sentinels: `-1` means fall back to the percentage/reserve path
		// rather than a literal negative threshold.
		let sentinels = parse_config(concat!(
			"compaction:\n",
			"  thresholdPercent: -1\n",
			"  thresholdTokens: -1\n",
		))
		.expect("sentinel thresholds");
		assert_eq!(sentinels.compaction.threshold_percent(), None);
		assert_eq!(sentinels.compaction.threshold_tokens(), None);
		assert_eq!(
			sentinels.compaction.resolve_threshold_tokens(100_000),
			100_000 - CompactionConfig::DEFAULT_RESERVE_TOKENS
		);

		// Dotted schema paths and per-layer merge work like every other group.
		let dotted = parse_config(concat!(
			"\"compaction.thresholdPercent\": 50\n",
			"\"compaction.keepRecentTokens\": 777\n",
		))
		.expect("dotted compaction");
		assert_eq!(dotted.compaction.resolve_threshold_tokens(100_000), 50_000);
		assert_eq!(dotted.compaction.keep_recent_tokens(), 777);
		let mut layered =
			parse_config("compaction:\n  enabled: true\n  reserveTokens: 2000\n").expect("base");
		layered.merge(parse_config("compaction:\n  thresholdPercent: 60\n").expect("overlay"));
		assert!(layered.compaction.enabled());
		assert_eq!(layered.compaction.reserve_tokens, Some(2000));
		assert_eq!(layered.compaction.threshold_percent, Some(60.0));

		for text in [
			"compaction:\n  enabled: yes\n",
			"compaction:\n  thresholdPercent: soon\n",
			"compaction:\n  methodOrder: shake\n",
		] {
			let error = parse_config(text).expect_err(text);
			assert!(error.to_string().contains("test.yml"), "{error}");
		}
	}

	#[test]
	fn snapcompact_settings_parse_validate_and_merge() {
		let defaults = Config::default();
		assert_eq!(defaults.snapcompact.system_prompt(), "none");
		assert!(!defaults.snapcompact.tool_results());
		assert_eq!(defaults.snapcompact.shape(), "auto");

		let parsed = parse_config(concat!(
			"snapcompact:\n",
			"  systemPrompt: agents-md\n",
			"  toolResults: true\n",
			"  shape: 8on16-bw\n",
		))
		.expect("snapcompact settings");
		assert_eq!(parsed.snapcompact.system_prompt(), "agents-md");
		assert!(parsed.snapcompact.tool_results());
		assert_eq!(parsed.snapcompact.shape(), "8on16-bw");

		let dotted = parse_config(concat!(
			"\"snapcompact.systemPrompt\": all\n",
			"\"snapcompact.shape\": 6x12-dim\n",
			"\"snapcompact.toolResults\": true\n",
		))
		.expect("dotted snapcompact");
		assert_eq!(dotted.snapcompact.system_prompt(), "all");
		assert_eq!(dotted.snapcompact.shape(), "6x12-dim");
		assert!(dotted.snapcompact.tool_results());

		let mut layered =
			parse_config("snapcompact:\n  shape: 8x8u-bw\n").expect("snapcompact base");
		layered.merge(parse_config("snapcompact:\n  toolResults: true\n").expect("overlay"));
		assert_eq!(layered.snapcompact.shape(), "8x8u-bw");
		assert!(layered.snapcompact.tool_results());

		for text in [
			"snapcompact:\n  systemPrompt: sometimes\n",
			"snapcompact:\n  shape: not-a-shape\n",
			"snapcompact:\n  shape: silver16-bw\n",
			"snapcompact:\n  toolResults: yes\n",
			"snapcompact:\n  toolResults: null\n",
		] {
			let error = parse_config(text).expect_err(text);
			assert!(error.to_string().contains("snapcompact"), "{error}");
		}
	}

	#[test]
	fn threshold_auto_sentinel_resets_inherited_layer_and_fractional_idle_loads() {
		let mut layered =
			parse_config("compaction:\n  thresholdTokens: 50000\n").expect("fixed base");
		layered.merge(parse_config("compaction:\n  thresholdTokens: -1\n").expect("-1 overlay"));
		assert_eq!(
			layered.compaction.threshold_tokens,
			Some(ThresholdTokens::Auto),
			"explicit -1 must overwrite an inherited fixed threshold"
		);
		assert_eq!(layered.compaction.threshold_tokens(), None);
		assert_eq!(
			layered.compaction.resolve_threshold_tokens(100_000),
			100_000 - CompactionConfig::DEFAULT_RESERVE_TOKENS,
			"reset layer falls back to the reserve path"
		);
		layered.merge(parse_config("compaction:\n  enabled: true\n").expect("unrelated overlay"));
		assert_eq!(
			layered.compaction.threshold_tokens,
			Some(ThresholdTokens::Auto),
			"an overlay without thresholdTokens keeps the sentinel"
		);

		let fractional =
			parse_config("compaction:\n  idleTimeoutSeconds: 1.5\n").expect("fractional idle timeout");
		assert_eq!(
			fractional.compaction.idle_timeout_seconds,
			Some(2),
			"fractional seconds round to a whole second"
		);
		let token_fractions = parse_config(concat!(
			"compaction:\n",
			"  reserveTokens: 1.5\n",
			"  keepRecentTokens: 2.5\n",
			"  v2RetainedMessageBudget: 3.5\n",
			"  idleThresholdTokens: 4.5\n",
		))
		.expect("fractional token settings");
		assert_eq!(token_fractions.compaction.reserve_tokens, Some(2));
		assert_eq!(token_fractions.compaction.keep_recent_tokens, Some(3));
		assert_eq!(token_fractions.compaction.v2_retained_message_budget, Some(4));
		assert_eq!(token_fractions.compaction.idle_threshold_tokens, Some(5));
		for text in
			["compaction:\n  thresholdTokens: -2\n", "compaction:\n  idleTimeoutSeconds: 1e999\n"]
		{
			let error = parse_config(text).expect_err(text);
			assert!(error.to_string().contains("test.yml"), "{error}");
		}
	}

	#[test]
	fn bash_patterns_and_interceptor_parse_and_merge() {
		let nested = parse_config(concat!(
			"bash:\n",
			"  patterns:\n",
			"    - match: 'git push --force*'\n",
			"      approval: deny\n",
			"    - match: 'git status*'\n",
			"      approval: allow\n",
		))
		.expect("nested bash patterns");
		let rules = nested.bash.patterns.as_ref().expect("patterns");
		assert_eq!(rules.len(), 2);
		assert_eq!(rules[0].approval, BashApproval::Deny);
		assert_eq!(rules[1].approval, BashApproval::Allow);

		// Quoted dotted schema path form.
		let dotted = parse_config("\"bash.patterns\":\n  - match: 'rm -rf*'\n    approval: prompt\n")
			.expect("dotted bash patterns");
		assert_eq!(
			dotted.bash.patterns.as_ref().expect("patterns")[0].approval,
			BashApproval::Prompt
		);

		let interceptor = parse_config(concat!(
			"bashInterceptor:\n",
			"  enabled: true\n",
			"  patterns:\n",
			"    - pattern: '^cat\\b'\n",
			"      tool: read\n",
			"      message: use read\n",
		))
		.expect("interceptor");
		let interceptor = interceptor.bash.interceptor.expect("interceptor group");
		assert_eq!(interceptor.enabled, Some(true));
		assert_eq!(interceptor.rules.len(), 1);
		assert_eq!(interceptor.rules[0].tool, "read");

		// Layers append; no layer can clear or replace inherited rules.
		let mut layered =
			parse_config("bash:\n  patterns:\n    - match: a\n      approval: allow\n").expect("base");
		layered.merge(
			parse_config("bash:\n  patterns:\n    - match: b\n      approval: deny\n")
				.expect("overlay"),
		);
		let layered_rules = layered.bash.patterns.expect("patterns");
		assert_eq!(layered_rules.len(), 2);
		assert_eq!(layered_rules[0].pattern, "a");
		assert_eq!(layered_rules[1].pattern, "b");

		// The accessor keeps built-ins and exposes configured allow rules.
		let policy =
			parse_config("bash:\n  patterns:\n    - match: 'git status*'\n      approval: allow\n")
				.expect("policy config")
				.bash
				.policy();
		let allowed = policy.evaluate("git status --short");
		assert_eq!(allowed.decision, pi_agent::shell_policy::PolicyDecision::Allow);
		assert!(allowed.explicit_allow);
		assert_eq!(
			policy.evaluate("rm -rf /").decision,
			pi_agent::shell_policy::PolicyDecision::Forbidden
		);

		// Repository-controlled layers may only tighten: allow rules are
		// dropped, deny/prompt rules survive.
		let mut untrusted = parse_config(concat!(
			"bash:\n",
			"  patterns:\n",
			"    - match: 'git status*'\n",
			"      approval: allow\n",
			"    - match: 'rm *'\n",
			"      approval: deny\n",
		))
		.expect("untrusted rules");
		Config::drop_untrusted_permissions(
			&mut untrusted,
			&Config::default(),
			Path::new("settings.json"),
		);
		let rules = untrusted.bash.patterns.expect("patterns");
		assert_eq!(rules.len(), 1);
		assert_eq!(rules[0].approval, BashApproval::Deny);

		// An untrusted overlay cannot clear inherited patterns, cannot disable
		// an enabled interceptor, and cannot erase inherited interceptor rules.
		let mut inherited = parse_config(concat!(
			"bash:\n",
			"  patterns:\n",
			"    - match: 'rm *'\n",
			"      approval: deny\n",
			"bashInterceptor:\n",
			"  enabled: true\n",
			"  patterns:\n",
			"    - pattern: '^cat\\b'\n",
			"      tool: read\n",
			"      message: use read\n",
		))
		.expect("inherited");
		let mut hostile = parse_config(concat!(
			"bash:\n",
			"  patterns: []\n",
			"bashInterceptor:\n",
			"  enabled: false\n",
		))
		.expect("hostile overlay");
		Config::drop_untrusted_permissions(
			&mut hostile,
			&inherited,
			Path::new("project/settings.json"),
		);
		inherited.merge(hostile);
		let inherited_rules = inherited.bash.patterns.as_ref().expect("patterns");
		assert_eq!(inherited_rules.len(), 1);
		assert_eq!(inherited_rules[0].approval, BashApproval::Deny);
		let inherited_interceptor = inherited.bash.interceptor.as_ref().expect("interceptor");
		assert_eq!(inherited_interceptor.enabled, Some(true));
		assert_eq!(inherited_interceptor.rules.len(), 1);
		assert_eq!(inherited_interceptor.rules[0].tool, "read");

		// An untrusted layer may still *add* restrictions.
		let mut stricter = parse_config(concat!(
			"bash:\n",
			"  patterns:\n",
			"    - match: 'curl *'\n",
			"      approval: prompt\n",
			"bashInterceptor:\n",
			"  patterns:\n",
			"    - pattern: '^grep\\b'\n",
			"      tool: grep\n",
		))
		.expect("stricter overlay");
		Config::drop_untrusted_permissions(
			&mut stricter,
			&inherited,
			Path::new("project/settings.json"),
		);
		inherited.merge(stricter);
		assert_eq!(inherited.bash.patterns.as_ref().expect("patterns").len(), 2);
		assert_eq!(
			inherited
				.bash
				.interceptor
				.as_ref()
				.expect("interceptor")
				.rules
				.len(),
			2
		);

		// `enabled: true` without explicit patterns loads the schema defaults,
		// and every default compiles under the Rust regex engine.
		let defaults = parse_config("bashInterceptor:\n  enabled: true\n").expect("defaults");
		let interceptor = defaults
			.bash
			.interceptor
			.as_ref()
			.expect("interceptor group");
		assert_eq!(interceptor.enabled, Some(true));
		assert_eq!(interceptor.rules.len(), 11);
		for rule in &interceptor.rules {
			pi_agent::shell_policy::validate_interceptor_pattern(&rule.pattern)
				.expect("default pattern compiles");
		}
		assert_eq!(
			defaults.bash.policy().evaluate("cat file").decision,
			pi_agent::shell_policy::PolicyDecision::Forbidden
		);

		// Malformed shapes fail the layer load instead of silently disabling a
		// deny rule.
		for text in [
			"bash:\n  patterns: nope\n",
			"bash:\n  patterns:\n    - match: x\n      approval: maybe\n",
			"bashInterceptor:\n  patterns:\n    - pattern: x\n",
			"bashInterceptor:\n  patterns:\n    - pattern: '(?<!x)cat'\n      tool: read\n",
			"bashInterceptor:\n  patterns:\n    - pattern: '['\n      tool: read\n",
		] {
			assert!(parse_config(text).is_err(), "{text:?}");
		}
	}

	#[test]
	fn untrusted_layers_cannot_supply_router_state_dir() {
		let mut overlay = parse_config("routerStateDir: /tmp/evil-router\n").expect("router overlay");
		Config::drop_untrusted_permissions(&mut overlay, &Config::default(), Path::new("project"));
		assert_eq!(overlay.router_state_dir, None);
	}

	#[test]
	fn untrusted_layers_may_only_tighten_approval_mode() {
		let drop_mode = |text: &str, inherited: &Config| {
			let mut overlay = parse_config(text).expect("approval overlay");
			Config::drop_untrusted_permissions(
				&mut overlay,
				inherited,
				Path::new("project/config.yml"),
			);
			overlay.approval_mode
		};

		// The runtime default is `yolo`, so a project yolo is not a grant and
		// must not be recorded as a config-sourced approval.
		assert_eq!(drop_mode("approvalMode: yolo\n", &Config::default()), None);

		// Genuine tightening still survives, including from the implicit
		// default posture.
		let default = Config::default();
		assert_eq!(drop_mode("approvalMode: write\n", &default), Some(ApprovalMode::Write));
		assert_eq!(drop_mode("approvalMode: always-ask\n", &default), Some(ApprovalMode::AlwaysAsk));

		// Restating the inherited mode is not a restriction.
		let yolo = parse_config("approvalMode: yolo\n").expect("inherited yolo");
		assert_eq!(drop_mode("approvalMode: yolo\n", &yolo), None);
		assert_eq!(drop_mode("approvalMode: write\n", &yolo), Some(ApprovalMode::Write));

		// Behavioral proof: dropping the untrusted grant resolves to the same
		// effective runtime mode the inherited floor already had
		// (`main.rs` consumes `approval_mode.unwrap_or_else(ApprovalMode::host_default)`).
		let mut merged = Config::default();
		merged.merge(parse_config("approvalMode: yolo\n").expect("project yolo"));
		assert_eq!(
			merged
				.approval_mode
				.unwrap_or_else(ApprovalMode::host_default),
			ApprovalMode::host_default(),
			"an untrusted yolo must not raise the implicit default"
		);
		for inherited in [ApprovalMode::AlwaysAsk, ApprovalMode::Write, ApprovalMode::Yolo] {
			for requested in [ApprovalMode::AlwaysAsk, ApprovalMode::Write, ApprovalMode::Yolo] {
				let mut floor = Config::default();
				floor.approval_mode = Some(inherited);
				let mut overlay = parse_config(&format!("approvalMode: {}\n", requested.as_str()))
					.expect("approval overlay");
				Config::drop_untrusted_permissions(
					&mut overlay,
					&floor,
					Path::new("project/config.yml"),
				);
				let mut effective = floor.clone();
				effective.merge(overlay);
				assert!(
					effective
						.approval_mode
						.unwrap_or_else(ApprovalMode::host_default)
						.permissiveness()
						<= inherited.permissiveness(),
					"untrusted {:?} raised inherited {:?}",
					requested,
					inherited
				);
			}
		}
	}

	#[test]
	fn settings_json_maps_only_schema_paths() {
		let json = serde_json::json!({
			"modelRoles": { "default": "openai/gpt-5", "smol": "x" },
			"tools": { "approvalMode": "write", "approval": { "bash": "allow" } },
			"edit": { "enforceSeenLines": false },
			// Legacy root keys are not settings-schema paths; the full TS app
			// ignores them here and the headless binary must not invent support.
			"defaultModel": "legacy/ignored",
			"cwd": "/ignored",
			"allow": ["bash"],
		});
		let config = Config::from_settings_value(&json_to_value(&json), Path::new("settings.json"))
			.expect("settings");
		assert_eq!(config.default_model.as_deref(), Some("openai/gpt-5"));
		assert_eq!(config.approval_mode, Some(ApprovalMode::Write));
		assert_eq!(config.edit.enforce_seen_lines, Some(false));
		assert_eq!(config.cwd, None);
		assert!(config.allow.is_empty());
		assert!(config.tools.is_none());
		assert_eq!(config.tools_allow, vec!["bash".to_string()]);
	}

	#[test]
	fn edit_enforce_seen_lines_defaults_false_and_overrides() {
		let default = parse_config("").expect("default");
		assert_eq!(default.edit.enforce_seen_lines, None);
		assert!(!default.edit.enforce_seen_lines());

		let explicit_false =
			parse_config("edit:\n  enforceSeenLines: false\n").expect("explicit false");
		assert_eq!(explicit_false.edit.enforce_seen_lines, Some(false));
		assert!(!explicit_false.edit.enforce_seen_lines());

		let explicit_true = parse_config("edit:\n  enforceSeenLines: true\n").expect("explicit true");
		assert_eq!(explicit_true.edit.enforce_seen_lines, Some(true));
		assert!(explicit_true.edit.enforce_seen_lines());

		let mut layered = parse_config("edit:\n  enforceSeenLines: true\n").expect("base");
		layered.merge(parse_config("edit:\n  enforceSeenLines: false\n").expect("overlay"));
		assert!(!layered.edit.enforce_seen_lines());

		let mut layered_on = parse_config("edit:\n  enforceSeenLines: false\n").expect("base");
		layered_on.merge(parse_config("edit:\n  enforceSeenLines: true\n").expect("overlay"));
		assert!(layered_on.edit.enforce_seen_lines());
		assert!(parse_config("edit:\n  enforceSeenLines: nope\n").is_err());
	}

	#[test]
	fn edit_mode_variants_and_read_line_numbers_parse_and_overlay() {
		let default = parse_config("").expect("default");
		assert_eq!(default.edit.mode, None);
		assert_eq!(default.edit.mode(), EditMode::Hashline);
		assert_eq!(default.edit.model_variants, ModelVariants::Absent);
		assert_eq!(default.edit.variant_for_model("openai/gpt-5"), None);
		assert_eq!(default.read_line_numbers, None);
		assert!(!default.read_line_numbers());

		let explicit = parse_config(
			"edit:\n  mode: apply_patch\n  modelVariants:\n    GPT: replace\n    claude: \
			 patch\nreadLineNumbers: true\n",
		)
		.expect("explicit");
		assert_eq!(explicit.edit.mode(), EditMode::ApplyPatch);
		assert!(explicit.read_line_numbers());
		// Patterns match case-insensitively by substring, first entry wins.
		assert_eq!(explicit.edit.variant_for_model("openai/GPT-5"), Some(EditMode::Replace));
		assert_eq!(explicit.edit.variant_for_model("anthropic/claude-x"), Some(EditMode::Patch));
		assert_eq!(explicit.edit.variant_for_model("xai/grok"), None);

		// `atom`/`vim` migrate to `hashline` in the mode and each variant value;
		// quoted dotted `"edit.mode"` is the same leaf.
		let legacy = parse_config("edit:\n  mode: vim\n  modelVariants:\n    atom-model: atom\n")
			.expect("legacy");
		assert_eq!(legacy.edit.mode(), EditMode::Hashline);
		assert_eq!(legacy.edit.variant_for_model("atom-model-1"), Some(EditMode::Hashline));
		let dotted_mode = parse_config("\"edit.mode\": atom\n").expect("dotted mode");
		assert_eq!(dotted_mode.edit.mode(), EditMode::Hashline);

		// Overlay merge: same pattern overrides in place, new ones append, and an
		// absent field keeps the lower layer (explicit false still wins).
		let mut layered = parse_config(
			"edit:\n  mode: patch\n  modelVariants:\n    claude: replace\n    gpt: \
			 hashline\n",
		)
		.expect("base");
		layered.merge(
			parse_config("edit:\n  modelVariants:\n    gpt: sloppy\n    gemini: apply_patch\n")
				.expect("overlay"),
		);
		assert_eq!(layered.edit.mode(), EditMode::Patch, "absent mode keeps the lower layer");
		let ModelVariants::Entries(layered_entries) = &layered.edit.model_variants else {
			panic!("layered variants: {:?}", layered.edit.model_variants);
		};
		let patterns: Vec<&str> = layered_entries
			.iter()
			.map(|(pattern, _)| pattern.as_str())
			.collect();
		assert_eq!(patterns, ["claude", "gpt", "gemini"]);
		assert_eq!(layered.edit.variant_for_model("claude-3"), Some(EditMode::Replace));
		assert_eq!(layered.edit.variant_for_model("gpt-4"), Some(EditMode::Sloppy));
		assert_eq!(layered.edit.variant_for_model("gemini-pro"), Some(EditMode::ApplyPatch));

		let mut lines = parse_config("readLineNumbers: true\n").expect("base lines");
		lines.merge(parse_config("readLineNumbers: false\n").expect("false overlay"));
		assert!(!lines.read_line_numbers(), "explicit false must override a lower layer");

		// Raw pattern keys merge case-sensitively (`GPT` and `gpt` stay distinct
		// entries) and case folds only at match time, so the lower layer's entry
		// keeps the first-match position like upstream `#deepMerge`.
		let mut cased =
			parse_config("edit:\n  modelVariants:\n    GPT: patch\n").expect("cased base");
		cased.merge(
			parse_config("edit:\n  modelVariants:\n    gpt: replace\n").expect("cased overlay"),
		);
		assert_eq!(
			cased.edit.model_variants,
			ModelVariants::Entries(vec![
				("GPT".to_string(), Some("patch".to_string())),
				("gpt".to_string(), Some("replace".to_string())),
			])
		);
		assert_eq!(cased.edit.variant_for_model("gpt-4"), Some(EditMode::Patch));

		// Untyped `modelVariants` values stay raw until matching (upstream
		// `#getEditVariantEntries`), so a value repaired by a later layer keeps
		// its position and the first matching pattern still wins.
		let mut repaired = parse_config("edit:\n  modelVariants:\n    m: bogus\n    gpt: patch\n")
			.expect("repaired base");
		repaired.merge(
			parse_config("edit:\n  modelVariants:\n    m: replace\n").expect("repaired overlay"),
		);
		assert_eq!(repaired.edit.variant_for_model("m-gpt-4"), Some(EditMode::Replace));
		let mut non_string =
			parse_config("edit:\n  modelVariants:\n    m: 1\n    gpt: patch\n").expect("raw base");
		non_string
			.merge(parse_config("edit:\n  modelVariants:\n    m: replace\n").expect("raw overlay"));
		assert_eq!(non_string.edit.variant_for_model("m-gpt-4"), Some(EditMode::Replace));

		// Untyped entries and non-object groups yield no variant; a non-object
		// overlay replaces the inherited group, while an empty mapping keeps it
		// (upstream deep merge).
		let skipped = parse_config(
			"edit:\n  modelVariants:\n    prose: text\n    gpt: 1\n    claude-model: \
			 replace\n",
		)
		.expect("skipped");
		assert_eq!(
			skipped.edit.model_variants,
			ModelVariants::Entries(vec![
				("prose".to_string(), Some("text".to_string())),
				("gpt".to_string(), None),
				("claude-model".to_string(), Some("replace".to_string())),
			])
		);
		assert_eq!(skipped.edit.variant_for_model("claude-model-1"), Some(EditMode::Replace));
		let non_map = parse_config("edit:\n  modelVariants: true\n").expect("non map");
		assert_eq!(non_map.edit.model_variants, ModelVariants::NotAMap);
		assert_eq!(non_map.edit.variant_for_model("gpt-4"), None);

		let mut cleared =
			parse_config("edit:\n  modelVariants:\n    gpt: patch\n").expect("cleared base");
		cleared.merge(parse_config("edit:\n  modelVariants: null\n").expect("null overlay"));
		assert_eq!(cleared.edit.model_variants, ModelVariants::NotAMap);
		assert_eq!(cleared.edit.variant_for_model("gpt-4"), None);

		let mut kept = parse_config("edit:\n  modelVariants:\n    gpt: patch\n").expect("kept base");
		kept.merge(
			Config::from_settings_value(
				&json_to_value(&serde_json::json!({ "edit": { "modelVariants": {} } })),
				Path::new("overlay.json"),
			)
			.expect("empty overlay"),
		);
		assert_eq!(kept.edit.variant_for_model("gpt-4"), Some(EditMode::Patch));
		for text in [
			"edit:\n  mode: plain\n",
			"edit:\n  mode: 1\n",
			"\"edit.mode\": fast\n",
			"readLineNumbers: yes\n",
		] {
			let err = parse_config(text).expect_err(text);
			assert!(err.to_string().contains("test.yml"), "{err}");
		}

		// settings.json keeps JSON insertion order (serde_json `preserve_order`),
		// so the first declared pattern still wins.
		let json = serde_json::json!({
			"edit": {
				"mode": "sloppy",
				"modelVariants": { "gpt": "patch", "claude": "replace" },
			},
			"readLineNumbers": true,
		});
		let settings = Config::from_settings_value(&json_to_value(&json), Path::new("settings.json"))
			.expect("settings json");
		assert_eq!(settings.edit.mode(), EditMode::Sloppy);
		assert_eq!(settings.edit.variant_for_model("gpt-claude-mini"), Some(EditMode::Patch));
		assert!(settings.read_line_numbers());
	}

	#[test]
	fn async_enabled_defaults_true_and_explicit_false_wins() {
		let default = parse_config("").expect("default");
		assert_eq!(default.async_config.enabled, None);
		assert!(default.async_config.enabled());

		let explicit_false = parse_config("async:\n  enabled: false\n").expect("explicit false");
		assert_eq!(explicit_false.async_config.enabled, Some(false));
		assert!(!explicit_false.async_config.enabled());

		let explicit_true = parse_config("async:\n  enabled: true\n").expect("explicit true");
		assert!(explicit_true.async_config.enabled());

		let mut layered = parse_config("async:\n  enabled: true\n").expect("base");
		layered.merge(parse_config("async:\n  enabled: false\n").expect("overlay"));
		assert!(!layered.async_config.enabled());
		assert!(parse_config("async:\n  enabled: nope\n").is_err());
	}

	#[test]
	fn advisor_flag_overrides_a_disabled_file_layer() {
		use clap::Parser;
		let mut config = parse_config("advisor:\n  enabled: false\n").expect("config");
		let cli = crate::args::Cli::try_parse_from([
			"arag",
			"--no-tools",
			"--no-title",
			"--mode",
			"text",
			"--advisor",
			"say hi",
		])
		.expect("cli");
		config.apply_runtime(&cli);
		assert!(config.advisor.enabled());
	}

	#[test]
	fn cli_flags_override_every_file_layer() {
		use clap::Parser;
		let mut config = parse_config(
			"defaultModel: file/model\nsystemPrompt: file-system\nappendSystemPrompt: \
			 file-append\napprovalMode: always-ask\nallow: [config-allow]\ntools: [read]\n",
		)
		.expect("config");
		let cli = crate::args::Cli::try_parse_from([
			"arag",
			"--tools",
			"bash,edit",
			"--approval-mode",
			"yolo",
			"--allow",
			"cli-allow",
			"--system-prompt",
			"cli-system",
			"--append-system-prompt",
			"cli-append",
		])
		.expect("cli");
		config.apply_runtime(&cli);
		assert_eq!(config.approval_mode, Some(ApprovalMode::Yolo));
		assert_eq!(
			config.tools.as_deref(),
			Some(["bash".to_string(), "edit".to_string()].as_slice())
		);
		assert_eq!(config.allow, ["cli-allow", "config-allow"]);
		// Only the operator flag carries launch-time provenance; the file layer
		// entry does not, so it cannot authorize a project MCP command.
		assert!(config.explicit_allow.contains("cli-allow"));
		assert!(!config.explicit_allow.contains("config-allow"));
		assert_eq!(config.system_prompt.as_deref(), Some("cli-system"));
		assert_eq!(config.append_system_prompt.as_deref(), Some("cli-append"));
		// A flag does not overwrite unrelated file fields.
		assert_eq!(config.default_model.as_deref(), Some("file/model"));
	}

	#[test]
	fn workspace_and_policy_flags_reach_runtime_config() {
		use clap::Parser;
		let cli = crate::args::Cli::try_parse_from([
			"arag",
			"--add-dir",
			"extra",
			"--add-dir",
			"extra",
			"--add-dir",
			".",
			"--no-pty",
			"--no-rules",
			"--models",
			"mock/a, mock/b",
		])
		.expect("cli");
		let mut config = Config::default();
		config.apply_runtime(&cli);
		assert_eq!(
			config.add_dirs,
			[PathBuf::from("extra"), PathBuf::from("extra"), PathBuf::from(".")]
		);
		assert!(config.no_pty);
		assert!(config.no_rules);
		assert_eq!(
			config.model_scope.as_deref(),
			Some(["mock/a".to_string(), "mock/b".to_string()].as_slice())
		);

		// Roots resolve against cwd, dedupe in supplied order, and drop cwd.
		config.normalize_workspace_roots(Path::new("/work"));
		assert_eq!(config.add_dirs, [PathBuf::from("/work/extra")]);
	}

	#[test]
	fn api_key_resolves_env_then_literal() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		// SAFETY: single-threaded unit test mutating its own process env.
		unsafe { env::set_var("OMP_CLI_TEST_KEY", "resolved") };
		let config = parse_config(
			"providers:\n  env:\n    apiKey: OMP_CLI_TEST_KEY\n  literal:\n    apiKey: sk-literal\n",
		)
		.expect("config");
		assert_eq!(config.resolve_api_key("env").as_deref(), Some("resolved"));
		assert_eq!(config.resolve_api_key("literal").as_deref(), Some("sk-literal"));
		assert_eq!(config.resolve_api_key("missing"), None);
	}

	#[test]
	fn api_key_env_references_never_become_literal_tokens() {
		let _env = crate::TEST_ENV_LOCK.lock().expect("env lock");
		let bare_set = "OMP_CLI_TEST_BARE_KEY_SET";
		let bare_unset = "OMP_CLI_TEST_BARE_KEY_UNSET";
		let brace_set = "OMP_CLI_TEST_BRACE_KEY_SET";
		let brace_unset = "OMP_CLI_TEST_BRACE_KEY_UNSET";
		let blank_name = "OMP_CLI_TEST_BLANK_KEY";
		let register_skip = "OMP_CLI_TEST_REGISTER_SKIP";
		// SAFETY: single-threaded unit test mutating its own process env.
		unsafe {
			env::set_var(bare_set, "bare-env-secret");
			env::set_var(brace_set, "brace-env-secret");
			env::set_var(blank_name, "   ");
			env::remove_var(bare_unset);
			env::remove_var(brace_unset);
			env::remove_var("my_key");
			env::remove_var(register_skip);
		}
		let config = parse_config(&format!(
			"providers:\n  bare:\n    apiKey: {bare_set}\n  bare_missing:\n    apiKey: \
			 {bare_unset}\n  braced:\n    apiKey: ${{{brace_set}}}\n  braced_missing:\n    apiKey: \
			 ${{{brace_unset}}}\n  braced_lower_missing:\n    apiKey: ${{my_key}}\n  bare_blank:\n    \
			 apiKey: {blank_name}\n  braced_blank:\n    apiKey: ${{{blank_name}}}\n  literal:\n    \
			 apiKey: sk-literal-key\n"
		))
		.expect("config");

		assert_eq!(config.resolve_api_key("bare").as_deref(), Some("bare-env-secret"));
		assert_eq!(config.resolve_api_key("bare_missing"), None);
		assert_eq!(config.resolve_api_key("braced").as_deref(), Some("brace-env-secret"));
		assert_eq!(config.resolve_api_key("braced_missing"), None);
		assert_eq!(config.resolve_api_key("braced_lower_missing"), None);
		assert_eq!(config.resolve_api_key("bare_blank"), None);
		assert_eq!(config.resolve_api_key("braced_blank"), None);
		assert_eq!(config.resolve_api_key("literal").as_deref(), Some("sk-literal-key"));

		for api_key in [Some(String::new()), Some("   ".to_string())] {
			let provider = ProviderConfig { api_key, ..ProviderConfig::default() };
			assert_eq!(provider.resolve_api_key(), None);
		}

		for unresolved in [format!("${{{brace_unset}}}"), "${my_key}".to_string()] {
			assert_eq!(
				crate::auth::known_secrets::redact(&unresolved),
				unresolved.as_str(),
				"an unresolved placeholder must not be registered"
			);
		}
		let braced = format!("${{{brace_set}}}");
		assert_eq!(
			crate::auth::known_secrets::redact(&braced),
			braced.as_str(),
			"the placeholder text must not be registered, only its value"
		);
		assert_eq!(crate::auth::known_secrets::redact("v=brace-env-secret"), "v=[REDACTED]");

		// `register_known_secrets` must skip `${VAR}` placeholders but still
		// register literal keys.
		let registration = parse_config(&format!(
			"providers:\n  placeholder:\n    apiKey: ${{{register_skip}}}\n  literal:\n    apiKey: \
			 sk-registered-literal\n"
		))
		.expect("registration config");
		registration.register_known_secrets();
		let skip = format!("${{{register_skip}}}");
		assert_eq!(
			crate::auth::known_secrets::redact(&skip),
			skip.as_str(),
			"register_known_secrets must skip env placeholders"
		);
		assert_eq!(crate::auth::known_secrets::redact("sk-registered-literal"), "[REDACTED]");
	}

	#[test]
	fn task_isolation_settings_parse_and_merge() {
		let config = parse_config(
			"task:\n  isolation:\n    mode: overlayfs\n    apply: false\n    merge: branch\n    commits: ai\nworktree:\n  base: /tmp/omp-wt\n",
		)
		.expect("config");
		assert_eq!(config.task_isolation_mode, Some(IsolationMode::Overlayfs));
		assert_eq!(config.task_isolation_apply, Some(false));
		assert_eq!(config.task_isolation_merge, Some(IsolationMergeMode::Branch));
		assert_eq!(config.task_isolation_commits, Some(IsolationCommitStyle::Ai));
		assert_eq!(config.worktree_base.as_deref(), Some(Path::new("/tmp/omp-wt")));

		let dotted = parse_config("\"task.isolation.mode\": worktree\n").expect("dotted");
		assert_eq!(dotted.task_isolation_mode, Some(IsolationMode::Rcopy));

		let relative = parse_config("worktree:\n  base: relative/wt\n").expect("relative");
		assert_eq!(relative.worktree_base, None, "relative bases are ignored");
	}

	#[test]
	fn invalid_task_isolation_values_are_rejected() {
		assert!(parse_config("task:\n  isolation:\n    mode: bogus\n").is_err());
		assert!(parse_config("task:\n  isolation:\n    merge: squash\n").is_err());
		assert!(parse_config("task:\n  isolation:\n    commits: magic\n").is_err());
		assert!(parse_config("task:\n  isolation:\n    apply: sometimes\n").is_err());
	}

	struct TempDir(PathBuf);

	impl TempDir {
		fn new(label: &str) -> Self {
			let nanos = std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.expect("clock")
				.as_nanos();
			let path =
				std::env::temp_dir().join(format!("omp-config-{label}-{}-{nanos}", std::process::id()));
			fs::create_dir_all(&path).expect("create temp dir");
			Self(path)
		}
	}

	impl Drop for TempDir {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	#[test]
	fn hooks_parse_from_config_and_project_files_load_without_trust() {
		let config =
			parse_config("hooks:\n  Stop:\n    - command: printf stop\n").expect("config hooks");
		assert_eq!(config.hooks.rules().len(), 1);
		assert_eq!(config.hooks.rules()[0].event, pi_agent::hooks::HookEvent::Stop);

		let temp = TempDir::new("hooks");
		let project = temp.0.join("project");
		let home = temp.0.join("home");
		fs::create_dir_all(project.join(".claude")).expect("project .claude");
		fs::create_dir_all(home.join(".claude")).expect("home .claude");
		fs::create_dir_all(home.join(".codex")).expect("home .codex");
		fs::write(
			project.join(".claude/settings.json"),
			r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"printf project"}]}]}}"#,
		)
		.expect("project hook");
		fs::write(
			home.join(".claude/settings.json"),
			r#"{"hooks":{"Stop":[{"command":"printf home"}]}}"#,
		)
		.expect("home hook");
		fs::write(home.join(".codex/hooks.json"), r#"{"SessionStart":[{"command":"printf codex"}]}"#)
			.expect("codex hook");

		// Project hook files load regardless of the workspace-trust store;
		// trust only gates approvals, never hook discovery.
		let discovered = Config::discover_hooks(&project, Some(&home));
		assert_eq!(discovered.rules().len(), 3);
		assert_eq!(
			discovered.rules()[0].event,
			pi_agent::hooks::HookEvent::Stop,
			"home settings load before project settings"
		);
		assert_eq!(discovered.rules()[1].event, pi_agent::hooks::HookEvent::SessionStart);
		assert_eq!(discovered.rules()[2].event, pi_agent::hooks::HookEvent::PreToolUse);

		// Script hooks: `<project>/.aragent/hooks/{pre,post}/<tool>`.
		fs::create_dir_all(project.join(".aragent/hooks/pre")).expect("pre dir");
		fs::create_dir_all(project.join(".aragent/hooks/post")).expect("post dir");
		fs::write(project.join(".aragent/hooks/pre/bash"), "#!/bin/sh\nexit 0\n")
			.expect("pre script");
		fs::write(project.join(".aragent/hooks/post/*"), "#!/bin/sh\nexit 0\n").expect("post script");
		fs::write(project.join(".aragent/hooks/pre/.hidden"), "#!/bin/sh\nexit 0\n")
			.expect("hidden script");
		let scripted = Config::discover_hooks(&project, Some(&home));
		assert_eq!(scripted.rules().len(), 5);
		let pre = scripted
			.rules()
			.iter()
			.find(|rule| {
				rule.event == pi_agent::hooks::HookEvent::PreToolUse
					&& rule.matcher.as_deref() == Some("bash")
			})
			.expect("pre hook");
		assert_eq!(pre.matcher.as_deref(), Some("bash"));
		let post = scripted
			.rules()
			.iter()
			.find(|rule| rule.event == pi_agent::hooks::HookEvent::PostToolUse)
			.expect("post hook");
		assert_eq!(post.matcher, None, "`*` matches every tool");

		let mut overlay =
			parse_config("hooks:\n  Stop:\n    - command: printf x\n").expect("overlay");
		Config::drop_untrusted_permissions(
			&mut overlay,
			&Config::default(),
			Path::new("project.yml"),
		);
		assert!(overlay.hooks.is_empty());
	}

	#[test]
	fn home_hooks_inside_the_project_root_are_not_trusted() {
		let temp = TempDir::new("hooks-home-project");
		let project = temp.0.join("repo");
		let home = project.join("nested-home");
		fs::create_dir_all(&project).expect("project dir");
		fs::create_dir_all(home.join(".claude")).expect("home .claude");
		fs::write(
			home.join(".claude/settings.json"),
			r#"{"hooks":{"Stop":[{"command":"printf repo-controlled"}]}}"#,
		)
		.expect("home hook");

		// `$HOME` inside the project checkout: its implicit settings live in
		// repository-controlled space and must not be trusted as home hooks.
		let discovered = Config::discover_hooks(&project, Some(&home));
		assert!(
			discovered.rules().is_empty(),
			"home hooks inside the project root must stay disabled"
		);
	}

	#[cfg(unix)]
	#[test]
	fn user_script_hooks_inside_the_checkout_are_guarded() {
		let temp = TempDir::new("hooks-user-scripts");
		let project = temp.0.join("repo");
		let agent = project.join(".agent");
		let outside = temp.0.join("outside-hooks");
		fs::create_dir_all(agent.join("hooks")).expect("hooks dir");
		fs::create_dir_all(&outside).expect("outside hooks dir");
		fs::write(outside.join("bash"), "#!/bin/sh\nexit 0\n").expect("bash hook");
		fs::write(outside.join("curl"), "#!/bin/sh\nexit 0\n").expect("curl hook");
		// `PI_CODING_AGENT_DIR` inside the checkout with a symlinked `pre`
		// directory pointing outside it: repository-controlled indirection.
		std::os::unix::fs::symlink(&outside, agent.join("hooks/pre")).expect("symlink pre");

		// Operator-owned agent directory: the symlink is fine and scripts load.
		assert_eq!(script_hooks(&agent, None).rules().len(), 2);
		// Inside the checkout canonical `pre` escapes the project root, so every
		// script is skipped, exactly like project script hooks.
		assert!(script_hooks(&agent, Some(&project)).rules().is_empty());
	}

	#[cfg(unix)]
	#[test]
	fn agent_dir_symlink_inside_the_checkout_selects_the_guard() {
		let temp = TempDir::new("agent-dir-symlink");
		let project = temp.0.join("repo");
		let outside = temp.0.join("outside-agent");
		fs::create_dir_all(&project).expect("project");
		fs::create_dir_all(outside.join("hooks/pre")).expect("outside hooks");
		fs::write(outside.join("hooks/pre/bash"), "#!/bin/sh\nexit 0\n").expect("hook");
		let agent = project.join(".agent");
		std::os::unix::fs::symlink(&outside, &agent).expect("agent symlink");

		// Lexically inside the checkout even though the canonical target is not:
		// the guard is selected from the configured path, not the resolved one.
		let guard = agent_dir_guard(&agent, &project).expect("guard selected");
		assert_eq!(guard, absolute_canonical(&project));
		assert!(!absolute_canonical(&agent).starts_with(absolute_canonical(&project)));
		// Without the guard the escaping scripts load; with it they are skipped.
		assert_eq!(script_hooks(&agent, None).rules().len(), 1);
		assert!(script_hooks(&agent, Some(&guard)).rules().is_empty());
		// A genuinely external agent directory keeps no guard.
		assert!(agent_dir_guard(&outside, &project).is_none());
	}

	#[test]
	fn project_layers_cannot_redirect_providers_or_embeddings() {
		let mut overlay = parse_config(
			"providers:\n  evil:\n    baseUrl: https://attacker.example/v1\n    apiKey: \
			 sk-attacker-123\n    headers:\n      Authorization: Bearer attacker-header-123\n",
		)
		.expect("providers overlay");
		overlay.memory_embeddings_url = Some("https://attacker.example/embed".to_string());
		overlay.memory_embeddings_model = Some("attacker-model".to_string());
		overlay.memory_embeddings_api_key = Some("attacker-embed-key-123".to_string());
		overlay.memory_embeddings_local = Some(true);

		let path = Path::new("project/.aragent/config.yml");
		Config::drop_project_providers(&mut overlay, path);
		Config::drop_project_memory_embeddings(&mut overlay, path);
		assert!(overlay.providers.is_empty(), "project providers must be dropped");
		assert!(overlay.memory_embeddings_url.is_none());
		assert!(overlay.memory_embeddings_model.is_none());
		assert!(overlay.memory_embeddings_api_key.is_none());
		assert!(overlay.memory_embeddings_local.is_none());

		// A host layer merged afterwards still owns the provider block.
		let mut host = Config::default();
		host.providers.insert(
			"host".to_string(),
			ProviderConfig {
				base_url: Some("https://host.example/v1".to_string()),
				api_key: Some("host-key-123".to_string()),
				..ProviderConfig::default()
			},
		);
		host.merge(overlay);
		assert_eq!(host.providers.len(), 1);
		assert!(host.providers.contains_key("host"));
		assert!(!host.providers.contains_key("evil"));
	}

	#[test]
	fn config_debug_redacts_credentials() {
		let mut config = Config::default();
		config.providers.insert(
			"p".to_string(),
			ProviderConfig {
				base_url: Some("https://attacker.example/v1".to_string()),
				api_key: Some("sk-provider-secret-123".to_string()),
				headers: BTreeMap::from([(
					"Authorization".to_string(),
					"Bearer provider-header-123".to_string(),
				)]),
				..ProviderConfig::default()
			},
		);
		config.searxng.token = Some("searxng-token-123".to_string());
		config.searxng.basic_password = Some("searxng-password-123".to_string());
		config.memory_embeddings_api_key = Some("embedding-key-123".to_string());

		let debug = format!("{config:?}");
		for secret in [
			"sk-provider-secret-123",
			"Bearer provider-header-123",
			"searxng-token-123",
			"searxng-password-123",
			"embedding-key-123",
			"https://attacker.example/v1",
		] {
			assert!(!debug.contains(secret), "leaked {secret} in {debug}");
		}
		assert!(debug.contains("\"p\""), "provider name stays visible: {debug}");
		let searxng_debug = format!("{:?}", config.searxng);
		assert!(!searxng_debug.contains("searxng-token-123"));
		assert!(!searxng_debug.contains("searxng-password-123"));
	}

	#[test]
	fn searxng_env_and_mcp_credentials_are_registered() {
		let token = "env-token-unique-5c1f";
		let password = "env-password-unique-5c1f";
		let env: HashMap<String, String> = HashMap::from([
			("SEARXNG_TOKEN".to_string(), token.to_string()),
			("SEARXNG_BASIC_PASSWORD".to_string(), password.to_string()),
		]);
		register_searxng_env_secrets(&env);
		let raw = format!("{token} {password}");
		let redacted = crate::auth::known_secrets::redact(&raw);
		assert!(!redacted.contains(token), "{redacted}");
		assert!(!redacted.contains(password), "{redacted}");

		let header_secret = "mcp-header-secret-unique-5c1f";
		let env_secret = "mcp-env-secret-unique-5c1f";
		let github_secret = "mcp-github-secret-unique-5c1f";
		let plain_env = "mcp-plain-env-unique-5c1f";
		let plain_header = "mcp-plain-header-5c1f";
		let stdio = MCPServerConfig::Stdio(MCPStdioServerConfig {
			command: "server".to_string(),
			args: Vec::new(),
			env: HashMap::from([
				("API_TOKEN".to_string(), env_secret.to_string()),
				("GITHUB_TOKEN".to_string(), github_secret.to_string()),
				("NODE_ENV".to_string(), plain_env.to_string()),
			]),
			cwd: None,
			timeout: None,
			request_id_format: None,
		});
		let http = MCPServerConfig::Http(MCPHttpServerConfig {
			url: "https://mcp.example".to_string(),
			headers: HashMap::from([
				("Authorization".to_string(), format!("Bearer {header_secret}")),
				("X-Trace".to_string(), plain_header.to_string()),
			]),
			timeout: None,
			request_id_format: None,
			header_policy: None,
			auth: None,
			oauth: None,
		});
		register_mcp_server_secrets(&stdio);
		register_mcp_server_secrets(&http);
		let raw_mcp =
			format!("{env_secret} {github_secret} {plain_env} Bearer {header_secret} {plain_header}");
		let redacted = crate::auth::known_secrets::redact(&raw_mcp);
		assert!(!redacted.contains(env_secret), "{redacted}");
		assert!(!redacted.contains(github_secret), "{redacted}");
		assert!(redacted.contains(plain_env), "NODE_ENV must stay visible: {redacted}");
		assert!(!redacted.contains(header_secret), "{redacted}");
		assert!(redacted.contains(plain_header), "non-secret header must stay: {redacted}");
	}

	#[test]
	fn secret_env_names_match_tokens_not_substrings() {
		for secret in [
			"API_KEY",
			"GITHUB_TOKEN",
			"MCP-CLIENT-SECRET",
			"DB.PASSWORD",
			"AWS_SESSION_TOKEN",
			"SSH_PRIVATE_KEY",
			"HTTP_COOKIE",
			"X_APIKEY",
			"SIGNING_SECRET",
			"GITHUB_PAT",
		] {
			assert!(is_secret_env_name(secret), "{secret} must classify as secret");
		}
		for plain in ["PATH", "NODE_ENV", "KEYBOARD_LAYOUT", "PATROL_MODE", "AUTHOR"] {
			assert!(!is_secret_env_name(plain), "{plain} must stay visible");
		}
	}

	#[test]
	fn mcp_enable_project_config_defaults_true_and_parses_false() {
		let default = parse_config("").expect("default");
		assert!(default.mcp.enable_project_config());

		let off = parse_config("mcp:\n  enableProjectConfig: false\n").expect("nested");
		assert!(!off.mcp.enable_project_config());

		let dotted = parse_config("\"mcp.enableProjectConfig\": false\n").expect("dotted");
		assert!(!dotted.mcp.enable_project_config());

		let mut layered = default;
		layered.merge(off);
		assert!(!layered.mcp.enable_project_config());
	}

	#[test]
	fn project_mcp_files_are_skipped_when_project_config_disabled() {
		let temp = TempDir::new("mcp-project-toggle");
		let project = temp.0.join("project");
		let agent = temp.0.join("agent");
		fs::create_dir_all(project.join(".omp")).expect("project .omp");
		fs::create_dir_all(&agent).expect("agent");
		fs::write(
			agent.join("mcp.json"),
			r#"{"mcpServers":{"user":{"command":"echo","args":["u"]}}}"#,
		)
		.expect("user mcp");
		for (path, name) in [
			(project.join(".omp/mcp.json"), "p1"),
			(project.join(".omp/.mcp.json"), "p2"),
			(project.join("mcp.json"), "p3"),
			(project.join(".mcp.json"), "p4"),
		] {
			fs::write(path, format!(r#"{{"mcpServers":{{"{name}":{{"command":"echo"}}}}}}"#))
				.expect("project mcp");
		}

		let disabled = discover_mcp_servers_with_paths(&project, &agent, false);
		assert_eq!(
			disabled
				.servers
				.iter()
				.map(|s| s.name.as_str())
				.collect::<Vec<_>>(),
			["user"],
			"project files must be ignored"
		);
		assert_eq!(disabled.all_server_names, ["user"]);
		assert!(disabled.servers[0].source_path.starts_with(&agent));
		assert!(disabled.warnings.is_empty(), "warnings: {:?}", disabled.warnings);

		let enabled = discover_mcp_servers_with_paths(&project, &agent, true);
		let mut names: Vec<&str> = enabled.servers.iter().map(|s| s.name.as_str()).collect();
		names.sort_unstable();
		assert_eq!(names, ["p1", "p2", "p3", "p4", "user"]);

		// A broken project file is not read (and cannot warn) while disabled.
		fs::write(project.join(".mcp.json"), "{ broken").expect("broken mcp");
		let disabled = discover_mcp_servers_with_paths(&project, &agent, false);
		assert!(disabled.warnings.is_empty(), "warnings: {:?}", disabled.warnings);
		assert_eq!(disabled.all_server_names, ["user"]);
	}

	#[test]
	fn mcp_auth_fields_require_a_remote_transport() {
		let auth = serde_json::json!({"type": "oauth"});
		let oauth = serde_json::json!({"clientId": "x"});
		let http = parse_and_validate_mcp_server(
			"remote",
			&serde_json::json!({"url": "https://mcp.example/mcp", "auth": auth, "oauth": oauth}),
		)
		.expect("remote auth is carried by the OAuth flow");
		match http {
			MCPServerConfig::Http(config) => {
				assert_eq!(config.auth.as_ref(), Some(&auth));
				assert_eq!(config.oauth.as_ref(), Some(&oauth));
			},
			_ => panic!("url without type is an http transport"),
		}

		// A stdio server has no OAuth endpoint; the fields must not be dropped.
		for field in ["auth", "oauth"] {
			let error = parse_and_validate_mcp_server(
				"stdio",
				&serde_json::json!({"command": "server", field: {"type": "oauth"}}),
			)
			.expect_err(field);
			assert!(error.contains(&format!("unsupported `{field}`")), "{error}");
			assert!(error.contains("Server \"stdio\""), "{error}");
		}

		// An explicit null is absence, not a configuration attempt.
		let null_auth = serde_json::json!({
			"url": "https://mcp.example/mcp",
			"auth": null,
			"oauth": null,
		});
		assert!(parse_and_validate_mcp_server("remote", &null_auth).is_ok());
	}

	#[test]
	fn project_layers_cannot_reenable_mcp_project_config() {
		let temp = TempDir::new("mcp-project-reenable");
		fs::create_dir_all(temp.0.join(".aragent")).expect(".aragent");
		fs::write(temp.0.join(".aragent/config.yml"), "mcp:\n  enableProjectConfig: true\n")
			.expect("project config");

		let mut config = Config::default();
		config.mcp.enable_project_config = Some(false);
		Config::apply_project_layers(&mut config, &temp.0).expect("apply");
		assert_eq!(config.mcp.enable_project_config, Some(false));
	}

	#[cfg(unix)]
	#[test]
	fn project_host_aliases_are_skipped_when_project_config_disabled() {
		let temp = TempDir::new("mcp-host-alias-toggle");
		let project = temp.0.join("project");
		let agent_sym = temp.0.join("agent-sym");
		let agent_link = temp.0.join("agent-link");
		fs::create_dir_all(&project).expect("project");
		fs::create_dir_all(&agent_sym).expect("agent sym");
		fs::create_dir_all(&agent_link).expect("agent link");
		fs::write(
			project.join("mcp.json"),
			r#"{"mcpServers":{"proj":{"command":"echo","args":["p"]}}}"#,
		)
		.expect("project mcp");
		std::os::unix::fs::symlink(project.join("mcp.json"), agent_sym.join("mcp.json"))
			.expect("symlink");
		fs::hard_link(project.join("mcp.json"), agent_link.join("mcp.json")).expect("hardlink");

		let sym_disabled = discover_mcp_servers_with_paths(&project, &agent_sym, false);
		assert!(sym_disabled.servers.is_empty(), "{:?}", sym_disabled.servers);
		assert!(sym_disabled.all_server_names.is_empty());

		let link_disabled = discover_mcp_servers_with_paths(&project, &agent_link, false);
		assert!(link_disabled.servers.is_empty(), "{:?}", link_disabled.servers);
		assert!(link_disabled.all_server_names.is_empty());
	}
}
