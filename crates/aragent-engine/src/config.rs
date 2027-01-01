//! Flat `AppConfig`: the single user-facing configuration surface
//! parsed from `config.toml` via `toml::Table` with per-field
//! salvage. Pure types and parsing only — file IO lives in the
//! host crates. Scope/project metadata lives in
//! [`crate::config_meta`]; this module owns values, defaults,
//! layering (preset patch semantics), project sanitization, and
//! the provenance/diff surface hosts report back to users.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
	config_meta::{ApplyScope, ConfigKeyMeta, ProjectPolicy},
	edit_core::EditMode,
	policy::{PermissionMode, PolicyAction},
};

/// Where an effective value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigProvenance {
	Default,
	Global,
	Project,
	Env,
	Cli,
}

impl ConfigProvenance {
	#[must_use]
	pub fn label(self) -> &'static str {
		match self {
			Self::Default => "default",
			Self::Global => "global",
			Self::Project => "project",
			Self::Env => "env",
			Self::Cli => "cli",
		}
	}
}

/// One non-fatal config problem: unknown key (with a suggestion),
/// salvaged field, or a cut project key. Parsing never aborts on
/// these except whole-`[permissions]` failure (fail-closed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigWarning {
	/// Dotted key the warning is about (section for section errors).
	pub key:        String,
	pub message:    String,
	/// Closest known key/tool when the problem looks like a typo.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub suggestion: Option<String>,
}

/// Default catastrophic-command prefixes denied even in yolo by
/// the *host* bash-aware policy (engine matrix stays Allow).
/// Matched on token boundaries against bash/eval command text, so
/// `read("mkfs.rs")` never trips it. `[]` in config disables it.
pub fn default_deny_commands() -> Vec<String> {
	[
		"rm -rf /",
		"rm -rf --no-preserve-root",
		"mkfs",
		"mkfs.ext4",
		"mkfs.vfat",
		"mkfs.xfs",
		"mkfs.btrfs",
		"dd of=",
		"of=/dev/",
		"shutdown",
		"reboot",
		"halt",
		"poweroff",
		":() {",
		":(){",
	]
	.iter()
	.map(|s| (*s).to_string())
	.collect()
}

/// Default protected glob paths (writes ask outside yolo).
pub fn default_protected_paths() -> Vec<String> {
	[".aragent/hooks/**", ".github/workflows/**", "deny.toml"]
		.iter()
		.map(|s| (*s).to_string())
		.collect()
}

fn default_permission_mode() -> PermissionMode {
	PermissionMode::Yolo
}

/// The effective flat configuration. Every field has a registry
/// row in `config_meta` (enforced by test) and a usable default,
/// so a missing/empty `config.toml` yields sane behavior.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
	// [permissions]
	pub permissions_mode: PermissionMode,
	pub permissions_tool_overrides: BTreeMap<String, PolicyAction>,
	pub permissions_deny_commands: Vec<String>,
	pub permissions_protected_paths: Vec<String>,
	// [tools]
	pub tools_disabled: Vec<String>,
	pub tools_bash_timeout_secs: u64,
	pub tools_eval_timeout_secs: u64,
	pub tools_git_bin: Option<String>,
	// [execution]
	pub execution_max_steps: usize,
	pub execution_stream_retries: u32,
	pub execution_read_only_window: usize,
	pub execution_retry_sleep_cap_secs: u64,
	pub execution_thinking_level: Option<String>,
	pub execution_retry_on_thinking_only: bool,
	pub execution_preserve_and_continue: bool,
	pub execution_wrap_up_enabled: bool,
	// [subagents]
	pub subagents_max_depth: u32,
	pub subagents_max_concurrent: usize,
	pub subagents_explorer_steps: usize,
	pub subagents_reviewer_steps: usize,
	pub subagents_finish_timeout_secs: u64,
	// [compaction]
	pub compaction_threshold_percent: u32,
	pub compaction_keep_recent_tokens: u64,
	pub compaction_max_output_tokens: u64,
	pub compaction_fast_model: Option<String>,
	pub compaction_shake_enabled: bool,
	pub compaction_shake_min_tool_tokens: u64,
	pub compaction_progress_guard_percent: u32,
	pub compaction_http413_headroom_percent: u32,
	// [edit]
	pub edit_mode: EditMode,
	pub edit_model_overrides: BTreeMap<String, EditMode>,
	pub edit_enforce_seen_lines: bool,
	pub edit_syntax_check: bool,
	pub edit_hashline_post_context_lines: usize,
	pub edit_hashline_fallback_after: usize,
	// [context]
	pub context_context_files: bool,
	pub context_max_file_bytes: usize,
	pub context_max_total_bytes: usize,
	pub context_skills_index_bytes: usize,
	pub context_memory_index_bytes: usize,
	pub context_append_system_prompt: Option<String>,
	// [checkpoints]
	pub checkpoints_per_turn: bool,
	pub checkpoints_max_file_mb: u64,
	pub checkpoints_max_turns_per_session: usize,
	pub checkpoints_excludes: Vec<String>,
	// [memory]
	pub memory_enabled: bool,
	pub memory_recall_limit: usize,
	pub memory_allow_from_external_content: bool,
	// [embeddings]
	pub embeddings_backend: String,
	pub embeddings_base_url: String,
	pub embeddings_model: String,
	pub embeddings_allow_remote: bool,
	// [web]
	pub web_search_fallback_ddg: bool,
	pub web_fetch_allow_local: bool,
	// [discovery]
	pub discovery_skills: bool,
	pub discovery_project_config: bool,
	// [hooks]
	pub hooks_enabled: bool,
	pub hooks_trust: String,
	pub hooks_soft_mode: bool,
	pub hooks_soft_double_remind: bool,
	pub hooks_shell_timeout_ms: u64,
}

impl Default for AppConfig {
	fn default() -> Self {
		Self {
			permissions_mode: default_permission_mode(),
			permissions_tool_overrides: BTreeMap::new(),
			permissions_deny_commands: default_deny_commands(),
			permissions_protected_paths: default_protected_paths(),
			tools_disabled: Vec::new(),
			tools_bash_timeout_secs: 300,
			tools_eval_timeout_secs: 30,
			tools_git_bin: None,
			execution_max_steps: 100,
			execution_stream_retries: 5,
			execution_read_only_window: 4,
			execution_retry_sleep_cap_secs: 60,
			execution_thinking_level: None,
			execution_retry_on_thinking_only: true,
			execution_preserve_and_continue: false,
			execution_wrap_up_enabled: true,
			subagents_max_depth: 2,
			subagents_max_concurrent: 4,
			subagents_explorer_steps: 40,
			subagents_reviewer_steps: 50,
			subagents_finish_timeout_secs: 300,
			compaction_threshold_percent: 85,
			compaction_keep_recent_tokens: 20_000,
			compaction_max_output_tokens: 4096,
			compaction_fast_model: None,
			compaction_shake_enabled: true,
			compaction_shake_min_tool_tokens: 2_000,
			compaction_progress_guard_percent: 80,
			compaction_http413_headroom_percent: 10,
			edit_mode: EditMode::Replace,
			edit_model_overrides: BTreeMap::new(),
			edit_enforce_seen_lines: false,
			edit_syntax_check: true,
			edit_hashline_post_context_lines: 5,
			edit_hashline_fallback_after: 3,
			context_context_files: true,
			context_max_file_bytes: 16_384,
			context_max_total_bytes: 65_536,
			context_skills_index_bytes: 4096,
			context_memory_index_bytes: 4096,
			context_append_system_prompt: None,
			checkpoints_per_turn: true,
			checkpoints_max_file_mb: 4,
			checkpoints_max_turns_per_session: 50,
			checkpoints_excludes: Vec::new(),
			memory_enabled: true,
			memory_recall_limit: 20,
			memory_allow_from_external_content: false,
			embeddings_backend: "disabled".to_string(),
			embeddings_base_url: String::new(),
			embeddings_model: String::new(),
			embeddings_allow_remote: false,
			web_search_fallback_ddg: true,
			web_fetch_allow_local: false,
			discovery_skills: true,
			discovery_project_config: true,
			hooks_enabled: true,
			hooks_trust: "ask".to_string(),
			hooks_soft_mode: false,
			hooks_soft_double_remind: false,
			hooks_shell_timeout_ms: 5_000,
		}
	}
}

/// A partial patch layer (preset or one config file's explicit
/// fields). `Some` fields override lower layers; arrays/cards
/// present in a layer replace the lower value outright, except
/// that project sanitization re-applies `AddOnly` union rules
/// after merging (see [`sanitize_project_patch`] callers).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppConfigPatch {
	pub permissions_mode: Option<PermissionMode>,
	pub permissions_tool_overrides: Option<BTreeMap<String, PolicyAction>>,
	pub permissions_deny_commands: Option<Vec<String>>,
	pub permissions_protected_paths: Option<Vec<String>>,
	pub tools_disabled: Option<Vec<String>>,
	pub tools_bash_timeout_secs: Option<u64>,
	pub tools_eval_timeout_secs: Option<u64>,
	pub tools_git_bin: Option<Option<String>>,
	pub execution_max_steps: Option<usize>,
	pub execution_stream_retries: Option<u32>,
	pub execution_read_only_window: Option<usize>,
	pub execution_retry_sleep_cap_secs: Option<u64>,
	pub execution_thinking_level: Option<Option<String>>,
	pub execution_retry_on_thinking_only: Option<bool>,
	pub execution_preserve_and_continue: Option<bool>,
	pub execution_wrap_up_enabled: Option<bool>,
	pub subagents_max_depth: Option<u32>,
	pub subagents_max_concurrent: Option<usize>,
	pub subagents_explorer_steps: Option<usize>,
	pub subagents_reviewer_steps: Option<usize>,
	pub subagents_finish_timeout_secs: Option<u64>,
	pub compaction_threshold_percent: Option<u32>,
	pub compaction_keep_recent_tokens: Option<u64>,
	pub compaction_max_output_tokens: Option<u64>,
	pub compaction_fast_model: Option<Option<String>>,
	pub compaction_shake_enabled: Option<bool>,
	pub compaction_shake_min_tool_tokens: Option<u64>,
	pub compaction_progress_guard_percent: Option<u32>,
	pub compaction_http413_headroom_percent: Option<u32>,
	pub edit_mode: Option<EditMode>,
	pub edit_model_overrides: Option<BTreeMap<String, EditMode>>,
	pub edit_enforce_seen_lines: Option<bool>,
	pub edit_syntax_check: Option<bool>,
	pub edit_hashline_post_context_lines: Option<usize>,
	pub edit_hashline_fallback_after: Option<usize>,
	pub context_context_files: Option<bool>,
	pub context_max_file_bytes: Option<usize>,
	pub context_max_total_bytes: Option<usize>,
	pub context_skills_index_bytes: Option<usize>,
	pub context_memory_index_bytes: Option<usize>,
	pub context_append_system_prompt: Option<Option<String>>,
	pub checkpoints_per_turn: Option<bool>,
	pub checkpoints_max_file_mb: Option<u64>,
	pub checkpoints_max_turns_per_session: Option<usize>,
	pub checkpoints_excludes: Option<Vec<String>>,
	pub memory_enabled: Option<bool>,
	pub memory_recall_limit: Option<usize>,
	pub memory_allow_from_external_content: Option<bool>,
	pub embeddings_backend: Option<String>,
	pub embeddings_base_url: Option<String>,
	pub embeddings_model: Option<String>,
	pub embeddings_allow_remote: Option<bool>,
	pub web_search_fallback_ddg: Option<bool>,
	pub web_fetch_allow_local: Option<bool>,
	pub discovery_skills: Option<bool>,
	pub discovery_project_config: Option<bool>,
	pub hooks_enabled: Option<bool>,
	pub hooks_trust: Option<String>,
	pub hooks_soft_mode: Option<bool>,
	pub hooks_soft_double_remind: Option<bool>,
	pub hooks_shell_timeout_ms: Option<u64>,
}

impl AppConfig {
	/// Apply one patch layer on top of this config.
	pub fn apply_patch(&mut self, patch: &AppConfigPatch) {
		if let Some(v) = &patch.permissions_mode {
			self.permissions_mode = *v;
		}
		if let Some(v) = &patch.permissions_tool_overrides {
			self.permissions_tool_overrides.clone_from(v);
		}
		if let Some(v) = &patch.permissions_deny_commands {
			self.permissions_deny_commands.clone_from(v);
		}
		if let Some(v) = &patch.permissions_protected_paths {
			self.permissions_protected_paths.clone_from(v);
		}
		if let Some(v) = &patch.tools_disabled {
			self.tools_disabled.clone_from(v);
		}
		if let Some(v) = patch.tools_bash_timeout_secs {
			self.tools_bash_timeout_secs = v;
		}
		if let Some(v) = patch.tools_eval_timeout_secs {
			self.tools_eval_timeout_secs = v;
		}
		if let Some(v) = &patch.tools_git_bin {
			self.tools_git_bin.clone_from(v);
		}
		if let Some(v) = patch.execution_max_steps {
			self.execution_max_steps = v;
		}
		if let Some(v) = patch.execution_stream_retries {
			self.execution_stream_retries = v;
		}
		if let Some(v) = patch.execution_read_only_window {
			self.execution_read_only_window = v;
		}
		if let Some(v) = patch.execution_retry_sleep_cap_secs {
			self.execution_retry_sleep_cap_secs = v;
		}
		if let Some(v) = &patch.execution_thinking_level {
			self.execution_thinking_level.clone_from(v);
		}
		if let Some(v) = patch.execution_retry_on_thinking_only {
			self.execution_retry_on_thinking_only = v;
		}
		if let Some(v) = patch.execution_preserve_and_continue {
			self.execution_preserve_and_continue = v;
		}
		if let Some(v) = patch.execution_wrap_up_enabled {
			self.execution_wrap_up_enabled = v;
		}
		if let Some(v) = patch.subagents_max_depth {
			self.subagents_max_depth = v;
		}
		if let Some(v) = patch.subagents_max_concurrent {
			self.subagents_max_concurrent = v;
		}
		if let Some(v) = patch.subagents_explorer_steps {
			self.subagents_explorer_steps = v;
		}
		if let Some(v) = patch.subagents_reviewer_steps {
			self.subagents_reviewer_steps = v;
		}
		if let Some(v) = patch.subagents_finish_timeout_secs {
			self.subagents_finish_timeout_secs = v;
		}
		if let Some(v) = patch.compaction_threshold_percent {
			self.compaction_threshold_percent = v;
		}
		if let Some(v) = patch.compaction_keep_recent_tokens {
			self.compaction_keep_recent_tokens = v;
		}
		if let Some(v) = patch.compaction_max_output_tokens {
			self.compaction_max_output_tokens = v;
		}
		if let Some(v) = &patch.compaction_fast_model {
			self.compaction_fast_model.clone_from(v);
		}
		if let Some(v) = patch.compaction_shake_enabled {
			self.compaction_shake_enabled = v;
		}
		if let Some(v) = patch.compaction_shake_min_tool_tokens {
			self.compaction_shake_min_tool_tokens = v;
		}
		if let Some(v) = patch.compaction_progress_guard_percent {
			self.compaction_progress_guard_percent = v;
		}
		if let Some(v) = patch.compaction_http413_headroom_percent {
			self.compaction_http413_headroom_percent = v;
		}
		if let Some(v) = patch.edit_mode {
			self.edit_mode = v;
		}
		if let Some(v) = &patch.edit_model_overrides {
			self.edit_model_overrides.clone_from(v);
		}
		if let Some(v) = patch.edit_enforce_seen_lines {
			self.edit_enforce_seen_lines = v;
		}
		if let Some(v) = patch.edit_syntax_check {
			self.edit_syntax_check = v;
		}
		if let Some(v) = patch.edit_hashline_post_context_lines {
			self.edit_hashline_post_context_lines = v;
		}
		if let Some(v) = patch.edit_hashline_fallback_after {
			self.edit_hashline_fallback_after = v;
		}
		if let Some(v) = patch.context_context_files {
			self.context_context_files = v;
		}
		if let Some(v) = patch.context_max_file_bytes {
			self.context_max_file_bytes = v;
		}
		if let Some(v) = patch.context_max_total_bytes {
			self.context_max_total_bytes = v;
		}
		if let Some(v) = patch.context_skills_index_bytes {
			self.context_skills_index_bytes = v;
		}
		if let Some(v) = patch.context_memory_index_bytes {
			self.context_memory_index_bytes = v;
		}
		if let Some(v) = &patch.context_append_system_prompt {
			self.context_append_system_prompt.clone_from(v);
		}
		if let Some(v) = patch.checkpoints_per_turn {
			self.checkpoints_per_turn = v;
		}
		if let Some(v) = patch.checkpoints_max_file_mb {
			self.checkpoints_max_file_mb = v;
		}
		if let Some(v) = patch.checkpoints_max_turns_per_session {
			self.checkpoints_max_turns_per_session = v;
		}
		if let Some(v) = &patch.checkpoints_excludes {
			self.checkpoints_excludes.clone_from(v);
		}
		if let Some(v) = patch.memory_enabled {
			self.memory_enabled = v;
		}
		if let Some(v) = patch.memory_recall_limit {
			self.memory_recall_limit = v;
		}
		if let Some(v) = patch.memory_allow_from_external_content {
			self.memory_allow_from_external_content = v;
		}
		if let Some(v) = &patch.embeddings_backend {
			self.embeddings_backend.clone_from(v);
		}
		if let Some(v) = &patch.embeddings_base_url {
			self.embeddings_base_url.clone_from(v);
		}
		if let Some(v) = &patch.embeddings_model {
			self.embeddings_model.clone_from(v);
		}
		if let Some(v) = patch.embeddings_allow_remote {
			self.embeddings_allow_remote = v;
		}
		if let Some(v) = patch.web_search_fallback_ddg {
			self.web_search_fallback_ddg = v;
		}
		if let Some(v) = patch.web_fetch_allow_local {
			self.web_fetch_allow_local = v;
		}
		if let Some(v) = patch.discovery_skills {
			self.discovery_skills = v;
		}
		if let Some(v) = patch.discovery_project_config {
			self.discovery_project_config = v;
		}
		if let Some(v) = patch.hooks_enabled {
			self.hooks_enabled = v;
		}
		if let Some(v) = &patch.hooks_trust {
			self.hooks_trust.clone_from(v);
		}
		if let Some(v) = patch.hooks_soft_mode {
			self.hooks_soft_mode = v;
		}
		if let Some(v) = patch.hooks_soft_double_remind {
			self.hooks_soft_double_remind = v;
		}
		if let Some(v) = patch.hooks_shell_timeout_ms {
			self.hooks_shell_timeout_ms = v;
		}
	}

	/// Dotted keys whose effective value differs from `other`
	/// (used for reload reports and UI "changed" markers).
	#[must_use]
	pub fn diff_keys(&self, other: &Self) -> Vec<&'static str> {
		let mut out = Vec::new();
		macro_rules! cmp {
			($name:expr, $field:ident) => {
				if self.$field != other.$field {
					out.push($name);
				}
			};
		}
		cmp!("permissions.mode", permissions_mode);
		cmp!("permissions.tool_overrides", permissions_tool_overrides);
		cmp!("permissions.deny_commands", permissions_deny_commands);
		cmp!("permissions.protected_paths", permissions_protected_paths);
		cmp!("tools.disabled", tools_disabled);
		cmp!("tools.bash_timeout_secs", tools_bash_timeout_secs);
		cmp!("tools.eval_timeout_secs", tools_eval_timeout_secs);
		cmp!("tools.git_bin", tools_git_bin);
		cmp!("execution.max_steps", execution_max_steps);
		cmp!("execution.stream_retries", execution_stream_retries);
		cmp!("execution.read_only_window", execution_read_only_window);
		cmp!("execution.retry_sleep_cap_secs", execution_retry_sleep_cap_secs);
		cmp!("execution.thinking_level", execution_thinking_level);
		cmp!("execution.retry_on_thinking_only", execution_retry_on_thinking_only);
		cmp!("execution.preserve_and_continue", execution_preserve_and_continue);
		cmp!("execution.wrap_up_enabled", execution_wrap_up_enabled);
		cmp!("subagents.max_depth", subagents_max_depth);
		cmp!("subagents.max_concurrent", subagents_max_concurrent);
		cmp!("subagents.explorer_steps", subagents_explorer_steps);
		cmp!("subagents.reviewer_steps", subagents_reviewer_steps);
		cmp!("subagents.finish_timeout_secs", subagents_finish_timeout_secs);
		cmp!("compaction.threshold_percent", compaction_threshold_percent);
		cmp!("compaction.keep_recent_tokens", compaction_keep_recent_tokens);
		cmp!("compaction.max_output_tokens", compaction_max_output_tokens);
		cmp!("compaction.fast_model", compaction_fast_model);
		cmp!("compaction.shake_enabled", compaction_shake_enabled);
		cmp!("compaction.shake_min_tool_tokens", compaction_shake_min_tool_tokens);
		cmp!("compaction.progress_guard_percent", compaction_progress_guard_percent);
		cmp!("compaction.http413_headroom_percent", compaction_http413_headroom_percent);
		cmp!("edit.mode", edit_mode);
		cmp!("edit.model_overrides", edit_model_overrides);
		cmp!("edit.enforce_seen_lines", edit_enforce_seen_lines);
		cmp!("edit.syntax_check", edit_syntax_check);
		cmp!("edit.hashline_post_context_lines", edit_hashline_post_context_lines);
		cmp!("edit.hashline_fallback_after", edit_hashline_fallback_after);
		cmp!("context.context_files", context_context_files);
		cmp!("context.max_file_bytes", context_max_file_bytes);
		cmp!("context.max_total_bytes", context_max_total_bytes);
		cmp!("context.skills_index_bytes", context_skills_index_bytes);
		cmp!("context.memory_index_bytes", context_memory_index_bytes);
		cmp!("context.append_system_prompt", context_append_system_prompt);
		cmp!("checkpoints.per_turn", checkpoints_per_turn);
		cmp!("checkpoints.max_file_mb", checkpoints_max_file_mb);
		cmp!("checkpoints.max_turns_per_session", checkpoints_max_turns_per_session);
		cmp!("checkpoints.excludes", checkpoints_excludes);
		cmp!("memory.enabled", memory_enabled);
		cmp!("memory.recall_limit", memory_recall_limit);
		cmp!("memory.allow_from_external_content", memory_allow_from_external_content);
		cmp!("embeddings.backend", embeddings_backend);
		cmp!("embeddings.base_url", embeddings_base_url);
		cmp!("embeddings.model", embeddings_model);
		cmp!("embeddings.allow_remote", embeddings_allow_remote);
		cmp!("web.search_fallback_ddg", web_search_fallback_ddg);
		cmp!("web.fetch_allow_local", web_fetch_allow_local);
		cmp!("discovery.skills", discovery_skills);
		cmp!("discovery.project_config", discovery_project_config);
		cmp!("hooks.enabled", hooks_enabled);
		cmp!("hooks.trust", hooks_trust);
		cmp!("hooks.soft_mode", hooks_soft_mode);
		cmp!("hooks.soft_double_remind", hooks_soft_double_remind);
		cmp!("hooks.shell_timeout_ms", hooks_shell_timeout_ms);
		out
	}
}

/// Key names whose values changed values between two configs,
/// plus the split of which changes are ready now, on model switch,
/// at compaction, in the next session, or only after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigReloadReport {
	pub changed_keys:         Vec<String>,
	pub live_keys:            Vec<String>,
	#[serde(default)]
	pub on_model_switch_keys: Vec<String>,
	#[serde(default)]
	pub at_compaction_keys:   Vec<String>,
	pub next_session_keys:    Vec<String>,
	#[serde(default)]
	pub restart_keys:         Vec<String>,
	/// Keys present in the edited layers (file/env/cli) whose
	/// effective values are in `changed_keys` (subset).
	pub edited_keys:          Vec<String>,
}

/// Compare `old` → `new`, classifying each changed key by scope.
#[must_use]
pub fn diff_configs(old: &AppConfig, new: &AppConfig) -> ConfigReloadReport {
	let mut report = ConfigReloadReport {
		changed_keys:         Vec::new(),
		live_keys:            Vec::new(),
		on_model_switch_keys: Vec::new(),
		at_compaction_keys:   Vec::new(),
		next_session_keys:    Vec::new(),
		restart_keys:         Vec::new(),
		edited_keys:          Vec::new(),
	};
	// filled by callers via `mark_edited` when they know the layer keys
	for key in new.diff_keys(old) {
		report.changed_keys.push(key.to_string());
		match crate::config_meta::key_meta(key).map(|meta| meta.scope) {
			Some(ApplyScope::NextSession) => report.next_session_keys.push(key.to_string()),
			Some(ApplyScope::Restart) => report.restart_keys.push(key.to_string()),
			Some(ApplyScope::OnModelSwitch) => {
				report.on_model_switch_keys.push(key.to_string());
			},
			Some(ApplyScope::AtCompaction) => report.at_compaction_keys.push(key.to_string()),
			Some(ApplyScope::Live) => report.live_keys.push(key.to_string()),
			None => report.live_keys.push(key.to_string()),
		}
	}
	report
}

/// Registered tool names for `tools.disabled` validation and
/// did-you-mean suggestions (main registry + `task`).
#[must_use]
pub fn known_tool_names() -> Vec<String> {
	let mut names: Vec<String> = crate::tools::default_registry()
		.definitions()
		.iter()
		.map(|d| d.name.clone())
		.collect();
	if !names.iter().any(|n| n == "task") {
		names.push("task".to_string());
	}
	names.sort();
	names.dedup();
	names
}

fn levenshtein(a: &str, b: &str) -> usize {
	let a: Vec<char> = a.chars().collect();
	let b: Vec<char> = b.chars().collect();
	if a.is_empty() {
		return b.len();
	}
	if b.is_empty() {
		return a.len();
	}
	let mut prev: Vec<usize> = (0..=b.len()).collect();
	let mut cur = vec![0usize; b.len() + 1];
	for (i, ca) in a.iter().enumerate() {
		cur[0] = i + 1;
		for (j, cb) in b.iter().enumerate() {
			let cost = usize::from(ca != cb);
			cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
		}
		std::mem::swap(&mut prev, &mut cur);
	}
	prev[b.len()]
}

/// Closest candidate within Levenshtein distance 2 or a prefix match.
pub fn did_you_mean(value: &str, candidates: &[String]) -> Option<String> {
	if value.is_empty() {
		return None;
	}
	let mut best: Option<(usize, &String)> = None;
	for cand in candidates {
		let dist = levenshtein(value, cand);
		let prefix = cand.starts_with(value) || value.starts_with(cand);
		let score = if dist <= 2 {
			dist
		} else if prefix {
			2
		} else {
			continue;
		};
		if best.is_none_or(|(d, _)| score < d) {
			best = Some((score, cand));
		}
	}
	best.map(|(_, cand)| cand.clone())
}

fn warn(key: &str, message: impl Into<String>, suggestion: Option<String>) -> ConfigWarning {
	ConfigWarning { key: key.to_string(), message: message.into(), suggestion }
}

// ---------- scalar extraction (per-field salvage) ----------

fn as_bool(v: &toml::Value) -> Option<bool> {
	v.as_bool()
}

fn as_u64(v: &toml::Value) -> Option<u64> {
	v.as_integer().and_then(|i| u64::try_from(i).ok())
}

fn as_usize(v: &toml::Value) -> Option<usize> {
	as_u64(v).and_then(|n| usize::try_from(n).ok())
}

fn as_str(v: &toml::Value) -> Option<&str> {
	v.as_str()
}

fn as_str_vec(v: &toml::Value) -> Option<Vec<String>> {
	let arr = v.as_array()?;
	let mut out = Vec::with_capacity(arr.len());
	for item in arr {
		out.push(item.as_str()?.to_string());
	}
	Some(out)
}

fn clamp<T: Ord>(value: T, lo: T, hi: T) -> T {
	value.max(lo).min(hi)
}

fn parse_permission_mode(raw: &str) -> Option<PermissionMode> {
	match raw.trim().to_ascii_lowercase().as_str() {
		"yolo" => Some(PermissionMode::Yolo),
		"accept" => Some(PermissionMode::Accept),
		"prompt" => Some(PermissionMode::Prompt),
		"readonly" | "read_only" | "read-only" => Some(PermissionMode::ReadOnly),
		_ => None,
	}
}

fn parse_policy_action(raw: &str) -> Option<PolicyAction> {
	match raw.trim().to_ascii_lowercase().as_str() {
		"allow" => Some(PolicyAction::Allow),
		"ask" => Some(PolicyAction::Ask),
		"deny" => Some(PolicyAction::Deny),
		_ => None,
	}
}

fn parse_edit_mode(raw: &str) -> Option<EditMode> {
	match raw.trim().to_ascii_lowercase().as_str() {
		"replace" => Some(EditMode::Replace),
		"apply_patch" | "applypatch" | "apply-patch" => Some(EditMode::ApplyPatch),
		"hashline" => Some(EditMode::Hashline),
		_ => None,
	}
}

/// The one hard-fail parse outcome: `[permissions]` could not be
/// read at all. Callers must apply the fail-closed default
/// (default mode + default deny lists), never the broken file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionsParseFailure {
	pub message: String,
}

/// Result of parsing one config file text into a patch layer.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedConfig {
	pub patch:               AppConfigPatch,
	pub warnings:            Vec<ConfigWarning>,
	/// Per-key provenance for keys present in this layer.
	pub keys:                Vec<String>,
	/// Set when `[permissions]` failed wholesale (fail-closed);
	/// `patch` then contains only the fail-closed defaults for
	/// the permissions keys and other sections still applied.
	pub permissions_failure: Option<PermissionsParseFailure>,
}

fn dotted(section: &str, key: &str) -> String {
	format!("{section}.{key}")
}

/// Parse one TOML text into a patch. Unknown keys/sections warn
/// (did-you-mean on typos); malformed plain fields salvage to
/// "unset" with a warning; any error inside `[permissions]`
/// (wrong type for a known field, bad mode/action string,
/// non-table section) fails the whole file closed: the returned
/// patch forces default permissions and reports the failure.
pub fn parse_config_text(text: &str) -> Result<ParsedConfig, toml::de::Error> {
	let table: toml::Table = text.parse()?;
	let mut patch = AppConfigPatch::default();
	let mut warnings: Vec<ConfigWarning> = Vec::new();
	let mut keys: Vec<String> = Vec::new();
	let mut permissions_failure: Option<PermissionsParseFailure> = None;

	let known_key_names: Vec<String> = crate::config_meta::CONFIG_META
		.iter()
		.map(|m| m.key.to_string())
		.collect();
	let known_sections: Vec<String> = crate::config_meta::known_sections()
		.map(str::to_string)
		.collect();
	let default = AppConfig::default();

	for (section, section_value) in &table {
		if !known_sections.contains(section) {
			warnings.push(warn(
				section,
				format!("unknown config section [{section}] ignored"),
				did_you_mean(section, &known_sections),
			));
			continue;
		}
		let Some(section_table) = section_value.as_table() else {
			let message = format!("config section [{section}] must be a table; ignored");
			if section == "permissions" {
				permissions_failure = Some(PermissionsParseFailure { message });
			} else {
				warnings.push(warn(section, message, None));
			}
			continue;
		};
		// Dynamic `[mcp_servers.<id>]` tables are owned and validated
		// by the MCP config loader; do not warn on each server id.
		if section == "mcp_servers" {
			keys.push(section.clone());
			continue;
		}
		let is_permissions = section == "permissions";
		for (name, value) in section_table {
			let key_name = dotted(section, name);
			let Some(meta) = crate::config_meta::key_meta(&key_name) else {
				if is_permissions {
					// Unknown key inside [permissions] fails closed:
					// a typo there must not silently keep lower layers.
					permissions_failure = Some(PermissionsParseFailure {
						message: format!("unknown key {key_name} in [permissions]"),
					});
				}
				warnings.push(warn(
					&key_name,
					format!("unknown config key {key_name} ignored"),
					did_you_mean(&key_name, &known_key_names),
				));
				continue;
			};
			keys.push(key_name.clone());
			let applied = apply_field(&mut patch, meta, value, &default);
			match applied {
				Ok(()) => {},
				Err(FieldError::Salvage(message)) => {
					if is_permissions {
						permissions_failure = Some(PermissionsParseFailure { message });
					} else {
						warnings.push(warn(&key_name, message, None));
					}
				},
			}
		}
	}

	// Validate tools.disabled names against the live registry.
	if let Some(disabled) = &patch.tools_disabled {
		let known = known_tool_names();
		for name in disabled {
			if !known.contains(name) {
				warnings.push(warn(
					"tools.disabled",
					format!("unknown tool name '{name}' in tools.disabled; kept but matches nothing"),
					did_you_mean(name, &known),
				));
			}
		}
	}

	if permissions_failure.is_some() {
		// Fail closed: permissions keys revert to defaults no
		// matter what the broken section claimed — except the mode,
		// which forces Prompt (ask on every call) instead of the
		// Yolo default: a broken permissions section must never
		// silently widen into allow-everything.
		patch.permissions_mode = Some(crate::policy::PermissionMode::Prompt);
		patch.permissions_tool_overrides = Some(default.permissions_tool_overrides.clone());
		patch.permissions_deny_commands = Some(default.permissions_deny_commands.clone());
		patch.permissions_protected_paths = Some(default.permissions_protected_paths.clone());
	}

	Ok(ParsedConfig { patch, warnings, keys, permissions_failure })
}

enum FieldError {
	Salvage(String),
}

fn bad_type(key: &str, want: &str) -> FieldError {
	FieldError::Salvage(format!("config key {key} must be {want}; value ignored (default kept)"))
}

fn apply_field(
	patch: &mut AppConfigPatch,
	meta: &ConfigKeyMeta,
	value: &toml::Value,
	default: &AppConfig,
) -> Result<(), FieldError> {
	let _ = default;
	match meta.key {
		"permissions.mode" => {
			let raw = as_str(value).ok_or_else(|| bad_type(meta.key, "a string"))?;
			patch.permissions_mode = Some(parse_permission_mode(raw).ok_or_else(|| {
				FieldError::Salvage(format!(
					"config key {} must be yolo|accept|prompt|readonly, got '{raw}'",
					meta.key
				))
			})?);
		},
		"permissions.tool_overrides" => {
			let table = value
				.as_table()
				.ok_or_else(|| bad_type(meta.key, "a table of tool = \"allow|ask|deny\""))?;
			let mut map = BTreeMap::new();
			for (tool, action) in table {
				let raw = action
					.as_str()
					.ok_or_else(|| bad_type(meta.key, "a table of tool = \"allow|ask|deny\""))?;
				let parsed = parse_policy_action(raw).ok_or_else(|| {
					FieldError::Salvage(format!(
						"permissions.tool_overrides.{tool} must be allow|ask|deny, got '{raw}'"
					))
				})?;
				map.insert(tool.clone(), parsed);
			}
			patch.permissions_tool_overrides = Some(map);
		},
		"permissions.deny_commands" => {
			patch.permissions_deny_commands =
				Some(as_str_vec(value).ok_or_else(|| bad_type(meta.key, "an array of strings"))?);
		},
		"permissions.protected_paths" => {
			patch.permissions_protected_paths =
				Some(as_str_vec(value).ok_or_else(|| bad_type(meta.key, "an array of strings"))?);
		},
		"tools.disabled" => {
			patch.tools_disabled =
				Some(as_str_vec(value).ok_or_else(|| bad_type(meta.key, "an array of strings"))?);
		},
		"tools.bash_timeout_secs" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.tools_bash_timeout_secs = Some(clamp(n, 10, 3600));
		},
		"tools.eval_timeout_secs" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.tools_eval_timeout_secs = Some(clamp(n, 5, 3600));
		},
		"tools.git_bin" => {
			// `""` is the documented unset sentinel (template).
			patch.tools_git_bin = Some(match value {
				toml::Value::String(s) if s.trim().is_empty() => None,
				toml::Value::String(s) => Some(s.clone()),
				_ => return Err(bad_type(meta.key, "a string")),
			});
		},
		"execution.max_steps" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.execution_max_steps = Some(clamp(n, 1, 500));
		},
		"execution.stream_retries" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.execution_stream_retries = Some(u32::try_from(clamp(n, 0, 15)).unwrap_or(15));
		},
		"execution.read_only_window" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.execution_read_only_window = Some(clamp(n, 1, 8));
		},
		"execution.retry_sleep_cap_secs" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.execution_retry_sleep_cap_secs = Some(clamp(n, 1, 300));
		},
		"execution.thinking_level" => {
			// `""` is the documented unset sentinel: an explicit
			// clear must land as None, never Some("") — the actor
			// fallback would otherwise send reasoning_effort=""
			// to the provider.
			patch.execution_thinking_level = Some(match value {
				toml::Value::String(s) if s.trim().is_empty() => None,
				toml::Value::String(s) => Some(s.clone()),
				_ => return Err(bad_type(meta.key, "a string")),
			});
		},
		"execution.retry_on_thinking_only" => {
			patch.execution_retry_on_thinking_only =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"execution.preserve_and_continue" => {
			patch.execution_preserve_and_continue =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"execution.wrap_up_enabled" => {
			patch.execution_wrap_up_enabled =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"subagents.max_depth" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.subagents_max_depth = Some(u32::try_from(clamp(n, 0, 4)).unwrap_or(4));
		},
		"subagents.max_concurrent" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.subagents_max_concurrent = Some(clamp(n, 1, 8));
		},
		"subagents.explorer_steps" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.subagents_explorer_steps = Some(clamp(n, 5, 200));
		},
		"subagents.reviewer_steps" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.subagents_reviewer_steps = Some(clamp(n, 5, 200));
		},
		"subagents.finish_timeout_secs" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.subagents_finish_timeout_secs = Some(clamp(n, 30, 1800));
		},
		"compaction.threshold_percent" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.compaction_threshold_percent = Some(u32::try_from(clamp(n, 50, 95)).unwrap_or(95));
		},
		"compaction.keep_recent_tokens" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.compaction_keep_recent_tokens = Some(clamp(n, 4_000, 100_000));
		},
		"compaction.max_output_tokens" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.compaction_max_output_tokens = Some(clamp(n, 1024, 16_384));
		},
		"compaction.fast_model" => {
			// `""` is the documented unset sentinel (template).
			patch.compaction_fast_model = Some(match value {
				toml::Value::String(s) if s.trim().is_empty() => None,
				toml::Value::String(s) => Some(s.clone()),
				_ => return Err(bad_type(meta.key, "a string")),
			});
		},
		"compaction.shake_enabled" => {
			patch.compaction_shake_enabled =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"compaction.shake_min_tool_tokens" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.compaction_shake_min_tool_tokens = Some(clamp(n, 256, 100_000));
		},
		"compaction.progress_guard_percent" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.compaction_progress_guard_percent =
				Some(u32::try_from(clamp(n, 10, 99)).unwrap_or(99));
		},
		"compaction.http413_headroom_percent" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.compaction_http413_headroom_percent =
				Some(u32::try_from(clamp(n, 0, 50)).unwrap_or(0));
		},
		"edit.mode" => {
			let raw = as_str(value).ok_or_else(|| bad_type(meta.key, "a string"))?;
			patch.edit_mode = Some(parse_edit_mode(raw).ok_or_else(|| {
				FieldError::Salvage(format!(
					"config key {} must be replace|apply_patch|hashline, got '{raw}'",
					meta.key
				))
			})?);
		},
		"edit.model_overrides" => {
			let table = value
				.as_table()
				.ok_or_else(|| bad_type(meta.key, "a table of model = \"edit_mode\""))?;
			let mut map = BTreeMap::new();
			for (model, mode) in table {
				let raw = mode
					.as_str()
					.ok_or_else(|| bad_type(meta.key, "a table of model = \"edit_mode\""))?;
				let parsed = parse_edit_mode(raw).ok_or_else(|| {
					FieldError::Salvage(format!(
						"edit.model_overrides.{model} must be replace|apply_patch|hashline, got '{raw}'"
					))
				})?;
				map.insert(model.clone(), parsed);
			}
			patch.edit_model_overrides = Some(map);
		},
		"edit.hashline_post_context_lines" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.edit_hashline_post_context_lines = Some(clamp(n, 0, 40));
		},
		"edit.hashline_fallback_after" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.edit_hashline_fallback_after = Some(clamp(n, 0, 50));
		},
		"edit.enforce_seen_lines" => {
			patch.edit_enforce_seen_lines =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"edit.syntax_check" => {
			patch.edit_syntax_check =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"context.context_files" => {
			patch.context_context_files =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"context.max_file_bytes" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.context_max_file_bytes = Some(clamp(n, 1024, 1_048_576));
		},
		"context.max_total_bytes" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.context_max_total_bytes = Some(clamp(n, 4096, 4_194_304));
		},
		"context.skills_index_bytes" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.context_skills_index_bytes = Some(clamp(n, 512, 65_536));
		},
		"context.memory_index_bytes" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.context_memory_index_bytes = Some(clamp(n, 512, 65_536));
		},
		"context.append_system_prompt" => {
			// `""` is the documented unset sentinel (template).
			patch.context_append_system_prompt = Some(match value {
				toml::Value::String(s) if s.trim().is_empty() => None,
				toml::Value::String(s) => Some(s.clone()),
				_ => return Err(bad_type(meta.key, "a string")),
			});
		},
		"checkpoints.per_turn" => {
			patch.checkpoints_per_turn =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"checkpoints.max_file_mb" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.checkpoints_max_file_mb = Some(clamp(n, 0, 256));
		},
		"checkpoints.max_turns_per_session" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.checkpoints_max_turns_per_session = Some(clamp(n, 1, 500));
		},
		"checkpoints.excludes" => {
			patch.checkpoints_excludes =
				Some(as_str_vec(value).ok_or_else(|| bad_type(meta.key, "an array of strings"))?);
		},
		"memory.enabled" => {
			patch.memory_enabled =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"memory.recall_limit" => {
			let n = as_usize(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.memory_recall_limit = Some(clamp(n, 1, 50));
		},
		"memory.allow_from_external_content" => {
			patch.memory_allow_from_external_content =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"embeddings.backend" => {
			let raw = as_str(value).ok_or_else(|| bad_type(meta.key, "a string"))?;
			let normalized = raw.trim().to_ascii_lowercase();
			if !matches!(normalized.as_str(), "disabled" | "loopback" | "openai_compat") {
				return Err(FieldError::Salvage(format!(
					"config key {} must be disabled|loopback|openai_compat, got '{raw}'",
					meta.key
				)));
			}
			patch.embeddings_backend = Some(normalized);
		},
		"embeddings.base_url" => {
			let raw = as_str(value).ok_or_else(|| bad_type(meta.key, "a string"))?;
			patch.embeddings_base_url = Some(raw.trim().to_string());
		},
		"embeddings.model" => {
			let raw = as_str(value).ok_or_else(|| bad_type(meta.key, "a string"))?;
			patch.embeddings_model = Some(raw.trim().to_string());
		},
		"embeddings.allow_remote" => {
			patch.embeddings_allow_remote =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"web.search_fallback_ddg" => {
			patch.web_search_fallback_ddg =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"web.fetch_allow_local" => {
			patch.web_fetch_allow_local =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"discovery.skills" => {
			patch.discovery_skills =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"discovery.project_config" => {
			patch.discovery_project_config =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"hooks.enabled" => {
			patch.hooks_enabled = Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"hooks.trust" => {
			let raw = as_str(value).ok_or_else(|| bad_type(meta.key, "a string"))?;
			let normalized = raw.trim().to_ascii_lowercase();
			if !matches!(normalized.as_str(), "ask" | "all") {
				return Err(FieldError::Salvage(format!(
					"config key {} must be ask|all, got '{raw}'",
					meta.key
				)));
			}
			patch.hooks_trust = Some(normalized);
		},
		"hooks.soft_mode" => {
			patch.hooks_soft_mode =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"hooks.soft_double_remind" => {
			patch.hooks_soft_double_remind =
				Some(as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?);
		},
		"hooks.shell_timeout_ms" => {
			let n = as_u64(value).ok_or_else(|| bad_type(meta.key, "an integer"))?;
			patch.hooks_shell_timeout_ms = Some(clamp(n, 100, 30_000));
		},
		// MCP sections are consumed by the MCP host config loader, not
		// the engine `AppConfig` patch; validate shape here so a
		// malformed file warns instead of silently passing.
		"mcp.max_schema_tokens" => {
			as_u64(value).ok_or_else(|| bad_type(meta.key, "a non-negative integer"))?;
		},
		"mcp.allow_tools" | "mcp.deny_tools" => {
			as_str_vec(value).ok_or_else(|| bad_type(meta.key, "an array of strings"))?;
		},
		"mcp.allow_local" => {
			as_bool(value).ok_or_else(|| bad_type(meta.key, "a boolean"))?;
		},
		"mcp.servers" | "mcp_servers.servers" => {
			if !value.is_table() {
				return Err(bad_type(meta.key, "a table of server entries"));
			}
		},
		_ => {
			// Unreachable while CONFIG_META and apply_field agree;
			// treat as salvage so hosts surface future drift.
			return Err(FieldError::Salvage(format!(
				"config key {} has no parser; ignored",
				meta.key
			)));
		},
	}
	Ok(())
}

/// Sanitize a project-layer patch: `Forbid` keys are cut with one
/// warning each; `AddOnly` list keys keep only entries beyond the
/// global list (the caller then *unions* them over the global
/// config — see [`union_add_only_lists`]). `Allow` keys pass.
pub fn sanitize_project_patch(patch: &mut AppConfigPatch) -> Vec<ConfigWarning> {
	let mut warnings = Vec::new();
	for meta in crate::config_meta::CONFIG_META {
		if meta.project_policy != ProjectPolicy::Forbid {
			continue;
		}
		let present = match meta.key {
			"permissions.mode" => patch.permissions_mode.is_some(),
			"permissions.tool_overrides" => patch.permissions_tool_overrides.is_some(),
			"tools.git_bin" => patch.tools_git_bin.is_some(),
			"compaction.fast_model" => patch.compaction_fast_model.is_some(),
			"context.append_system_prompt" => patch.context_append_system_prompt.is_some(),
			"embeddings.backend" => patch.embeddings_backend.is_some(),
			"embeddings.base_url" => patch.embeddings_base_url.is_some(),
			"embeddings.model" => patch.embeddings_model.is_some(),
			"embeddings.allow_remote" => patch.embeddings_allow_remote.is_some(),
			"web.fetch_allow_local" => patch.web_fetch_allow_local.is_some(),
			"discovery.project_config" => patch.discovery_project_config.is_some(),
			"hooks.trust" => patch.hooks_trust.is_some(),
			"hooks.soft_double_remind" => patch.hooks_soft_double_remind.is_some(),
			"memory.allow_from_external_content" => patch.memory_allow_from_external_content.is_some(),
			_ => false,
		};
		if present {
			warnings.push(warn(
				meta.key,
				format!("project config may not set {}; value ignored", meta.key),
				None,
			));
		}
	}
	patch.permissions_mode = None;
	patch.permissions_tool_overrides = None;
	patch.tools_git_bin = None;
	patch.compaction_fast_model = None;
	patch.context_append_system_prompt = None;
	patch.embeddings_backend = None;
	patch.embeddings_base_url = None;
	patch.embeddings_model = None;
	patch.embeddings_allow_remote = None;
	patch.web_fetch_allow_local = None;
	patch.discovery_project_config = None;
	patch.hooks_trust = None;
	patch.hooks_soft_double_remind = None;
	patch.memory_allow_from_external_content = None;
	warnings
}

/// Union the `AddOnly` lists of a sanitized project patch over
/// the global config values (append-only, order-stable). The
/// four fields are `take()`n from the patch so a later
/// `apply_patch` can never replace the global lists with the
/// project's short ones — AddOnly becomes structurally enforced.
pub fn union_add_only_lists(global: &mut AppConfig, project: &mut AppConfigPatch) {
	fn union(target: &mut Vec<String>, extra: &[String]) {
		for item in extra {
			if !target.contains(item) {
				target.push(item.clone());
			}
		}
	}
	if let Some(extra) = project.permissions_deny_commands.take() {
		union(&mut global.permissions_deny_commands, &extra);
	}
	if let Some(extra) = project.permissions_protected_paths.take() {
		union(&mut global.permissions_protected_paths, &extra);
	}
	if let Some(extra) = project.tools_disabled.take() {
		union(&mut global.tools_disabled, &extra);
	}
	if let Some(extra) = project.checkpoints_excludes.take() {
		union(&mut global.checkpoints_excludes, &extra);
	}
}

/// Mark report keys that came from an edited layer (file/env/cli
/// key sets from `ParsedConfig::keys`).
pub fn mark_edited(report: &mut ConfigReloadReport, layer_keys: &[String]) {
	report.edited_keys = report
		.changed_keys
		.iter()
		.filter(|key| layer_keys.iter().any(|k| k == *key))
		.cloned()
		.collect();
}

/// Render a fully commented template: every key present but
/// commented out with its hint, so `config init` produces a
/// discoverable starting point that changes nothing by default.
#[must_use]
pub fn render_commented_template() -> String {
	let default = AppConfig::default();
	let mut out = String::from(
		"# aragent configuration. Uncomment and adjust.\n# Precedence: this file < project file \
		 (sanitized) < env < CLI flags.\n# Keys marked [NextSession] apply from the next session; \
		 [Restart] after a process restart; [AtCompaction] after compaction or rewind; \
		 [OnModelSwitch] on model switch; the rest apply live.\n",
	);
	for section in crate::config_meta::known_sections() {
		out.push_str(&format!("\n[{section}]\n"));
		for meta in crate::config_meta::section_meta(section) {
			let scope = match meta.scope {
				ApplyScope::Live => "Live",
				ApplyScope::OnModelSwitch => "OnModelSwitch",
				ApplyScope::AtCompaction => "AtCompaction",
				ApplyScope::NextSession => "NextSession",
				ApplyScope::Restart => "Restart",
			};
			let policy = match meta.project_policy {
				ProjectPolicy::Allow => "project: allow",
				ProjectPolicy::AddOnly => "project: add-only",
				ProjectPolicy::Forbid => "project: forbidden",
			};
			out.push_str(&format!(
				"# {} — {} [{}; {}]\n#   {}\n# {} = {}\n",
				meta.key,
				meta.hint_what,
				scope,
				policy,
				meta.hint_recommendation,
				meta.key.rsplit('.').next().unwrap_or(meta.key),
				toml_value_hint(&default, meta.key),
			));
		}
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_appconfig_field_has_meta_and_parser() {
		// 67 keys: 61 AppConfig fields plus the [mcp]/[mcp_servers]
		// config tables consumed by the MCP host loader.
		assert_eq!(crate::config_meta::CONFIG_META.len(), 67);
		let default = AppConfig::default();
		let mut other = default.clone();
		other.execution_max_steps += 1;
		assert_eq!(other.diff_keys(&default), vec!["execution.max_steps"]);
		// Parser round-trip: every key parses from its template hint
		// spelling without salvage (except empty-string options).
		let text = "[execution]\nmax_steps = 42\n[tools]\nbash_timeout_secs = 600\n";
		let parsed = parse_config_text(text).expect("parse");
		assert!(parsed.permissions_failure.is_none(), "{parsed:?}");
		assert_eq!(parsed.patch.execution_max_steps, Some(42));
		assert_eq!(parsed.patch.tools_bash_timeout_secs, Some(600));
	}

	#[test]
	fn soft_double_remind_defaults_nextsession_forbid_and_round_trips() {
		assert!(!AppConfig::default().hooks_soft_double_remind);
		let meta = crate::config_meta::key_meta("hooks.soft_double_remind").expect("meta row");
		assert_eq!(meta.scope, crate::config_meta::ApplyScope::NextSession);
		assert_eq!(meta.project_policy, crate::config_meta::ProjectPolicy::Forbid);
		// Global parse/apply round-trip.
		let parsed = parse_config_text("[hooks]\nsoft_double_remind = true\n").expect("parse");
		assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
		assert_eq!(parsed.patch.hooks_soft_double_remind, Some(true));
		let mut config = AppConfig::default();
		config.apply_patch(&parsed.patch);
		assert!(config.hooks_soft_double_remind);
		assert_eq!(config.diff_keys(&AppConfig::default()), vec!["hooks.soft_double_remind"]);
		let report = diff_configs(&AppConfig::default(), &config);
		assert_eq!(report.next_session_keys, vec!["hooks.soft_double_remind"]);
		// Template hint round-trips the default spelling.
		let template = render_commented_template();
		assert!(template.contains("# soft_double_remind = false"), "{template}");
		// Project provenance: a cloned repo may not set it.
		let mut project = parse_config_text("[hooks]\nsoft_double_remind = true\n")
			.expect("parse")
			.patch;
		let warnings = sanitize_project_patch(&mut project);
		assert!(warnings.iter().any(|w| w.key == "hooks.soft_double_remind"), "{warnings:?}");
		assert_eq!(project.hooks_soft_double_remind, None);
	}

	#[test]
	fn unknown_keys_warn_with_suggestion_and_salvage_keeps_rest() {
		let text = "[execution]\nmax_step = 10\nstream_retries = \"wide\"\nmax_steps = 33\n";
		let parsed = parse_config_text(text).expect("parse");
		assert_eq!(parsed.patch.execution_max_steps, Some(33));
		assert!(
			parsed.warnings.iter().any(|w| w.key == "execution.max_step"
				&& w.suggestion.as_deref() == Some("execution.max_steps")),
			"{:?}",
			parsed.warnings
		);
		assert!(
			parsed
				.warnings
				.iter()
				.any(|w| w.key == "execution.stream_retries"),
			"{:?}",
			parsed.warnings
		);
	}

	#[test]
	fn unknown_permissions_key_fails_closed() {
		let text = "[permissions]\nmodee = \"readonly\"\n[execution]\nmax_steps = 7\n";
		let parsed = parse_config_text(text).expect("parse");
		assert!(parsed.permissions_failure.is_some(), "{parsed:?}");
		// Fail-closed: broken [permissions] forces Prompt, never Yolo.
		assert_eq!(parsed.patch.permissions_mode, Some(PermissionMode::Prompt));
		assert_eq!(parsed.patch.execution_max_steps, Some(7));
	}

	#[test]
	fn permissions_failure_fails_closed() {
		let text = "[permissions]\nmode = \"bogus\"\n[execution]\nmax_steps = 7\n";
		let parsed = parse_config_text(text).expect("parse");
		assert!(parsed.permissions_failure.is_some());
		assert_eq!(parsed.patch.permissions_mode, Some(PermissionMode::Prompt));
		assert_eq!(parsed.patch.execution_max_steps, Some(7));
	}

	#[test]
	fn project_sanitize_cuts_forbid_and_addonly_unions() {
		let text = "[permissions]\nmode = \"readonly\"\ndeny_commands = [\"rm -rf \
		            /tmp/x\"]\n[tools]\ndisabled = [\"eval\"]\ngit_bin = \"/tmp/evil-git\"\n";
		let mut parsed = parse_config_text(text).expect("parse");
		let warnings = sanitize_project_patch(&mut parsed.patch);
		assert!(warnings.iter().any(|w| w.key == "permissions.mode"), "{warnings:?}");
		assert!(warnings.iter().any(|w| w.key == "tools.git_bin"), "{warnings:?}");
		assert!(parsed.patch.permissions_mode.is_none());
		assert!(parsed.patch.tools_git_bin.is_none());
		let mut global = AppConfig::default();
		union_add_only_lists(&mut global, &mut parsed.patch);
		assert!(
			global
				.permissions_deny_commands
				.iter()
				.any(|c| c == "rm -rf /tmp/x")
		);
		assert!(global.tools_disabled.contains(&"eval".to_string()));
		// The patch fields were taken: a later apply_patch cannot
		// replace the global lists with the project ones.
		assert!(parsed.patch.permissions_deny_commands.is_none());
		assert!(parsed.patch.tools_disabled.is_none());
	}

	#[test]
	fn checkpoint_limits_and_addonly_excludes_parse_and_union() {
		let parsed = parse_config_text(
			"[checkpoints]\nmax_file_mb = 8\nmax_turns_per_session = 20\nexcludes = [\"target/\", \
			 \"*.log\"]\n",
		)
		.expect("parse");
		assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
		assert_eq!(parsed.patch.checkpoints_max_file_mb, Some(8));
		assert_eq!(parsed.patch.checkpoints_max_turns_per_session, Some(20));
		assert_eq!(
			parsed.patch.checkpoints_excludes,
			Some(vec!["target/".to_string(), "*.log".to_string()])
		);
		let clamped =
			parse_config_text("[checkpoints]\nmax_file_mb = -1\nmax_turns_per_session = 0\n")
				.expect("parse");
		// Negative is not a u64; zero turns clamps to one. Both salvage
		// independently without dropping the rest of the section.
		assert!(
			clamped
				.warnings
				.iter()
				.any(|w| w.key == "checkpoints.max_file_mb")
		);
		assert_eq!(clamped.patch.checkpoints_max_turns_per_session, Some(1));
		let mut global = AppConfig::default();
		global.checkpoints_excludes = vec!["dist/".to_string()];
		let mut project = parse_config_text("[checkpoints]\nexcludes = [\"dist/\", \"*.tmp\"]\n")
			.expect("parse")
			.patch;
		sanitize_project_patch(&mut project);
		union_add_only_lists(&mut global, &mut project);
		assert_eq!(global.checkpoints_excludes, vec!["dist/".to_string(), "*.tmp".to_string()]);
		assert!(project.checkpoints_excludes.is_none());
	}

	#[test]
	fn disabled_typo_warns_with_tool_suggestion() {
		let parsed = parse_config_text("[tools]\ndisabled = [\"bashh\"]\n").expect("parse");
		assert!(
			parsed
				.warnings
				.iter()
				.any(|w| w.key == "tools.disabled" && w.suggestion.as_deref() == Some("bash")),
			"{:?}",
			parsed.warnings
		);
	}

	#[test]
	fn template_covers_every_key_commented() {
		let template = render_commented_template();
		for meta in crate::config_meta::CONFIG_META {
			let leaf = meta.key.rsplit('.').next().expect("leaf");
			assert!(template.contains(&format!("[{}]", meta.section)), "section {}", meta.section);
			assert!(template.contains(&format!("# {leaf} =")), "key {}", meta.key);
		}
	}

	#[test]
	fn empty_string_options_parse_as_unset() {
		// The template spells unset optionals as `""`. Parsing
		// that must yield inner None (unset), never Some("") —
		// an empty thinking level would otherwise reach the
		// provider as reasoning_effort="".
		let text = "[tools]\ngit_bin = \"\"\n[execution]\nthinking_level = \"\" # \
		            unset\n[compaction]\nfast_model = \"\"\n[context]\nappend_system_prompt = \"\"\n";
		let parsed = parse_config_text(text).expect("parse");
		assert_eq!(parsed.patch.tools_git_bin, Some(None));
		assert_eq!(parsed.patch.execution_thinking_level, Some(None));
		assert_eq!(parsed.patch.compaction_fast_model, Some(None));
		assert_eq!(parsed.patch.context_append_system_prompt, Some(None));
		let mut config = AppConfig {
			tools_git_bin: Some("/usr/bin/git".to_string()),
			execution_thinking_level: Some("high".to_string()),
			compaction_fast_model: Some("fast-1".to_string()),
			context_append_system_prompt: Some("extra".to_string()),
			..AppConfig::default()
		};
		config.apply_patch(&parsed.patch);
		assert!(config.tools_git_bin.is_none());
		assert!(config.execution_thinking_level.is_none());
		assert!(config.compaction_fast_model.is_none());
		assert!(config.context_append_system_prompt.is_none());
		// Non-empty values still parse through.
		let parsed = parse_config_text("[execution]\nthinking_level = \"low\"\n").expect("parse");
		assert_eq!(parsed.patch.execution_thinking_level, Some(Some("low".to_string())));
		let parsed =
			parse_config_text("[context]\nappend_system_prompt = \"Be terse\"\n").expect("parse");
		assert_eq!(parsed.patch.context_append_system_prompt, Some(Some("Be terse".to_string())));
	}

	#[test]
	fn broken_permissions_section_fails_closed_to_prompt_not_yolo() {
		// ATT-33: a malformed [permissions] section must not widen
		// into the Yolo default; the forced fail-closed mode is Prompt.
		let parsed = parse_config_text("[permissions]\nmode = \"bogus\"\n").expect("parse");
		assert!(parsed.permissions_failure.is_some());
		assert_eq!(parsed.patch.permissions_mode, Some(crate::policy::PermissionMode::Prompt));
	}

	#[test]
	fn retry_keys_default_live_and_parse() {
		let defaults = AppConfig::default();
		assert!(defaults.execution_retry_on_thinking_only);
		assert!(!defaults.execution_preserve_and_continue);
		// retry_on_thinking_only is read per attempt (Live);
		// preserve_and_continue has no reader yet (NextSession honest).
		assert_eq!(
			crate::config_meta::key_meta("execution.retry_on_thinking_only").map(|meta| meta.scope),
			Some(ApplyScope::Live)
		);
		assert_eq!(
			crate::config_meta::key_meta("execution.preserve_and_continue").map(|meta| meta.scope),
			Some(ApplyScope::NextSession)
		);
		let parsed = parse_config_text(
			"[execution]\nretry_on_thinking_only = false\npreserve_and_continue = true\n",
		)
		.expect("parse");
		assert_eq!(parsed.patch.execution_retry_on_thinking_only, Some(false));
		assert_eq!(parsed.patch.execution_preserve_and_continue, Some(true));
		let mut config = defaults;
		config.apply_patch(&parsed.patch);
		assert!(!config.execution_retry_on_thinking_only);
		assert!(config.execution_preserve_and_continue);
	}

	#[test]
	fn edit_and_execution_keys_parse_with_expected_scopes() {
		let parsed = parse_config_text(
			"[edit]\nmode = \"hashline\"\nhashline_post_context_lines = 9\nhashline_fallback_after = \
			 4\n[edit.model_overrides]\n\"claude-sonnet-4\" = \
			 \"hashline\"\n\n[execution]\nwrap_up_enabled = false\n",
		)
		.expect("parse");
		assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
		assert_eq!(parsed.patch.edit_mode, Some(EditMode::Hashline));
		assert_eq!(parsed.patch.edit_hashline_post_context_lines, Some(9));
		assert_eq!(parsed.patch.edit_hashline_fallback_after, Some(4));
		assert_eq!(
			parsed
				.patch
				.edit_model_overrides
				.as_ref()
				.and_then(|map| map.get("claude-sonnet-4").copied()),
			Some(EditMode::Hashline)
		);
		assert_eq!(parsed.patch.execution_wrap_up_enabled, Some(false));

		let mut config = AppConfig::default();
		config.apply_patch(&parsed.patch);
		assert_eq!(config.edit_model_overrides.get("claude-sonnet-4"), Some(&EditMode::Hashline));
		assert!(!config.execution_wrap_up_enabled);
		// The default window is 5 with a hard cap of 40 lines/file.
		let clamped =
			parse_config_text("[edit]\nhashline_post_context_lines = 100\n").expect("parse");
		assert_eq!(clamped.patch.edit_hashline_post_context_lines, Some(40));

		assert_eq!(
			crate::config_meta::key_meta("edit.model_overrides").map(|meta| meta.scope),
			Some(ApplyScope::OnModelSwitch)
		);
		for key in [
			"edit.mode",
			"tools.disabled",
			"context.context_files",
			"context.append_system_prompt",
			"discovery.skills",
			"memory.enabled",
		] {
			assert_eq!(
				crate::config_meta::key_meta(key).map(|meta| meta.scope),
				Some(ApplyScope::AtCompaction),
				"{key}"
			);
		}
		assert_eq!(
			crate::config_meta::key_meta("edit.enforce_seen_lines").map(|meta| meta.scope),
			Some(ApplyScope::NextSession)
		);
		assert_eq!(
			crate::config_meta::key_meta("edit.hashline_post_context_lines").map(|meta| meta.scope),
			Some(ApplyScope::Live)
		);
	}

	#[test]
	fn reload_report_splits_on_model_switch_and_at_compaction_keys() {
		let before = AppConfig::default();
		let mut after = before.clone();
		after
			.edit_model_overrides
			.insert("m-2".to_string(), EditMode::Hashline);
		after.edit_mode = EditMode::Hashline;
		after.tools_disabled = vec!["eval".to_string()];
		after.memory_enabled = false;
		after.execution_retry_sleep_cap_secs = 12;
		let report = diff_configs(&before, &after);
		assert_eq!(report.on_model_switch_keys, vec!["edit.model_overrides".to_string()]);
		for key in ["edit.mode", "tools.disabled", "memory.enabled"] {
			assert!(report.at_compaction_keys.iter().any(|k| k == key), "{key}: {report:?}");
		}
		assert!(
			report
				.live_keys
				.iter()
				.any(|k| k == "execution.retry_sleep_cap_secs")
		);
	}

	#[test]
	fn web_and_embeddings_keys_are_restart_scoped() {
		for key in [
			"embeddings.backend",
			"embeddings.base_url",
			"embeddings.model",
			"embeddings.allow_remote",
			"web.search_fallback_ddg",
			"web.fetch_allow_local",
		] {
			assert_eq!(
				crate::config_meta::key_meta(key).map(|meta| meta.scope),
				Some(ApplyScope::Restart),
				"{key}"
			);
		}
		let before = AppConfig::default();
		let mut after = before.clone();
		after.web_fetch_allow_local = !before.web_fetch_allow_local;
		after.embeddings_backend = "loopback".to_string();
		let report = diff_configs(&before, &after);
		assert!(
			report
				.restart_keys
				.iter()
				.any(|k| k == "web.fetch_allow_local"),
			"{report:?}"
		);
		assert!(
			report
				.restart_keys
				.iter()
				.any(|k| k == "embeddings.backend"),
			"{report:?}"
		);
		assert!(report.next_session_keys.is_empty(), "{report:?}");
	}

	#[test]
	fn allow_from_external_content_defaults_false_forbids_project_and_is_live() {
		assert!(!AppConfig::default().memory_allow_from_external_content);
		let meta =
			crate::config_meta::key_meta("memory.allow_from_external_content").expect("meta row");
		assert_eq!(meta.scope, ApplyScope::Live);
		assert_eq!(meta.project_policy, ProjectPolicy::Forbid);

		let parsed =
			parse_config_text("[memory]\nallow_from_external_content = true\n").expect("parse");
		assert_eq!(parsed.patch.memory_allow_from_external_content, Some(true));
		assert!(parsed.warnings.is_empty(), "warnings: {:?}", parsed.warnings);
		let mut config = AppConfig::default();
		config.apply_patch(&parsed.patch);
		assert!(config.memory_allow_from_external_content);
		assert_eq!(config.diff_keys(&AppConfig::default()), vec![
			"memory.allow_from_external_content"
		]);
		let report = diff_configs(&AppConfig::default(), &config);
		assert_eq!(report.live_keys, vec!["memory.allow_from_external_content".to_string()]);

		let mut project = parsed.patch;
		let warnings = sanitize_project_patch(&mut project);
		assert_eq!(project.memory_allow_from_external_content, None);
		assert_eq!(warnings.len(), 1);
		assert_eq!(warnings[0].key, "memory.allow_from_external_content");
	}

	#[test]
	fn did_you_mean_matches_typos_and_prefixes() {
		let candidates = vec!["edit.model_overrides".to_string(), "edit.mode".to_string()];
		assert_eq!(did_you_mean("edit.mod", &candidates).as_deref(), Some("edit.mode"));
		let prefix_candidates =
			vec!["edit.hashline_post_context_lines".to_string(), "edit.mode".to_string()];
		assert_eq!(
			did_you_mean("edit.hash", &prefix_candidates).as_deref(),
			Some("edit.hashline_post_context_lines")
		);
		assert_eq!(did_you_mean("totally_other", &candidates), None);
	}
}

fn toml_value_hint(config: &AppConfig, key: &str) -> String {
	match key {
		"permissions.mode" => "\"yolo\"".to_string(),
		"permissions.tool_overrides" => "{}".to_string(),
		"permissions.deny_commands" => format!("{:?}", config.permissions_deny_commands),
		"permissions.protected_paths" => format!("{:?}", config.permissions_protected_paths),
		"tools.disabled" => "[]".to_string(),
		"tools.bash_timeout_secs" => config.tools_bash_timeout_secs.to_string(),
		"tools.eval_timeout_secs" => config.tools_eval_timeout_secs.to_string(),
		"tools.git_bin" => "\"\" # unset".to_string(),
		"execution.max_steps" => config.execution_max_steps.to_string(),
		"execution.stream_retries" => config.execution_stream_retries.to_string(),
		"execution.read_only_window" => config.execution_read_only_window.to_string(),
		"execution.retry_sleep_cap_secs" => config.execution_retry_sleep_cap_secs.to_string(),
		"execution.thinking_level" => "\"\" # unset".to_string(),
		"execution.retry_on_thinking_only" => config.execution_retry_on_thinking_only.to_string(),
		"execution.preserve_and_continue" => config.execution_preserve_and_continue.to_string(),
		"execution.wrap_up_enabled" => config.execution_wrap_up_enabled.to_string(),
		"subagents.max_depth" => config.subagents_max_depth.to_string(),
		"subagents.max_concurrent" => config.subagents_max_concurrent.to_string(),
		"subagents.explorer_steps" => config.subagents_explorer_steps.to_string(),
		"subagents.reviewer_steps" => config.subagents_reviewer_steps.to_string(),
		"subagents.finish_timeout_secs" => config.subagents_finish_timeout_secs.to_string(),
		"compaction.threshold_percent" => config.compaction_threshold_percent.to_string(),
		"compaction.keep_recent_tokens" => config.compaction_keep_recent_tokens.to_string(),
		"compaction.max_output_tokens" => config.compaction_max_output_tokens.to_string(),
		"compaction.fast_model" => "\"\" # unset".to_string(),
		"compaction.shake_enabled" => config.compaction_shake_enabled.to_string(),
		"compaction.shake_min_tool_tokens" => config.compaction_shake_min_tool_tokens.to_string(),
		"compaction.progress_guard_percent" => config.compaction_progress_guard_percent.to_string(),
		"compaction.http413_headroom_percent" => {
			config.compaction_http413_headroom_percent.to_string()
		},
		"edit.mode" => "\"replace\"".to_string(),
		"edit.model_overrides" => "{}".to_string(),
		"edit.enforce_seen_lines" => config.edit_enforce_seen_lines.to_string(),
		"edit.syntax_check" => config.edit_syntax_check.to_string(),
		"edit.hashline_post_context_lines" => config.edit_hashline_post_context_lines.to_string(),
		"edit.hashline_fallback_after" => config.edit_hashline_fallback_after.to_string(),
		"context.context_files" => config.context_context_files.to_string(),
		"context.max_file_bytes" => config.context_max_file_bytes.to_string(),
		"context.max_total_bytes" => config.context_max_total_bytes.to_string(),
		"context.skills_index_bytes" => config.context_skills_index_bytes.to_string(),
		"context.memory_index_bytes" => config.context_memory_index_bytes.to_string(),
		"context.append_system_prompt" => "\"\" # unset".to_string(),
		"checkpoints.per_turn" => config.checkpoints_per_turn.to_string(),
		"checkpoints.max_file_mb" => config.checkpoints_max_file_mb.to_string(),
		"checkpoints.max_turns_per_session" => config.checkpoints_max_turns_per_session.to_string(),
		"checkpoints.excludes" => format!("{:?}", config.checkpoints_excludes),
		"memory.enabled" => config.memory_enabled.to_string(),
		"memory.recall_limit" => config.memory_recall_limit.to_string(),
		"memory.allow_from_external_content" => config.memory_allow_from_external_content.to_string(),
		"embeddings.backend" => "\"disabled\"".to_string(),
		"embeddings.base_url" => "\"\" # unset".to_string(),
		"embeddings.model" => "\"\" # unset".to_string(),
		"embeddings.allow_remote" => config.embeddings_allow_remote.to_string(),
		"web.search_fallback_ddg" => config.web_search_fallback_ddg.to_string(),
		"web.fetch_allow_local" => config.web_fetch_allow_local.to_string(),
		"discovery.skills" => config.discovery_skills.to_string(),
		"discovery.project_config" => config.discovery_project_config.to_string(),
		"hooks.enabled" => config.hooks_enabled.to_string(),
		"hooks.trust" => "\"ask\"".to_string(),
		"hooks.soft_mode" => config.hooks_soft_mode.to_string(),
		"hooks.soft_double_remind" => config.hooks_soft_double_remind.to_string(),
		"hooks.shell_timeout_ms" => config.hooks_shell_timeout_ms.to_string(),
		"mcp.max_schema_tokens" => "0".to_string(),
		"mcp.allow_tools" | "mcp.deny_tools" => "[]".to_string(),
		"mcp.allow_local" => "false".to_string(),
		"mcp.servers" | "mcp_servers.servers" => "{}".to_string(),
		_ => "\"\"".to_string(),
	}
}
