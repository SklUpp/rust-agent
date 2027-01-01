//! Host-side `AppConfig` file store: loads layered TOML
//! (`global < project(sanitized) < env`), writes sparse
//! patches atomically, and discovers the project file strictly at
//! `<workspace_root>/.aragent/config.toml` (no parent traversal).
//!
//! File IO lives here (never in `aragent-engine`). Patch writes
//! re-render the patched sections through `toml::Table` and keep
//! every other section's verbatim text, so comments outside the
//! touched sections survive; the startup path never rewrites a
//! file. `toml_edit` needs a new locked crate, which the `--locked`
//! CI forbids landing without a lockfile update — section-verbatim
//! preservation gets the same user-visible guarantee for the
//! common edit patterns.

use std::{
	collections::BTreeMap,
	path::{Path, PathBuf},
	sync::atomic::AtomicBool,
};

use aragent_engine::{
	AppConfig, AppConfigPatch, ConfigProvenance, ConfigReloadReport, ConfigWarning, ParsedConfig,
	PermissionsParseFailure, diff_configs, mark_edited, parse_config_text, sanitize_project_patch,
	union_add_only_lists,
};

/// One loaded layer with its provenance and warnings.
#[derive(Debug, Clone)]
pub struct LoadedLayer {
	pub provenance: ConfigProvenance,
	pub keys:       Vec<String>,
	pub warnings:   Vec<ConfigWarning>,
	pub failure:    Option<PermissionsParseFailure>,
}

/// Effective config plus per-layer diagnostics.
#[derive(Debug, Clone)]
pub struct EffectiveConfig {
	pub config:   AppConfig,
	pub layers:   Vec<LoadedLayer>,
	pub warnings: Vec<ConfigWarning>,
}

/// Host paths for the global config file.
#[derive(Debug, Clone)]
pub struct ConfigPaths {
	/// `<config_root>/config.toml` (Android: filesDir/agent;
	/// CLI: `~/.aragent`).
	pub global: PathBuf,
}

impl ConfigPaths {
	#[must_use]
	pub fn new(config_root: &Path) -> Self {
		Self { global: config_root.join("config.toml") }
	}
}

/// Strict project config location (no parent traversal).
#[must_use]
pub fn project_config_path(workspace_root: &Path) -> PathBuf {
	workspace_root.join(".aragent").join("config.toml")
}

fn layer_from(parsed: &ParsedConfig, provenance: ConfigProvenance) -> LoadedLayer {
	LoadedLayer {
		provenance,
		keys: parsed.keys.clone(),
		warnings: parsed.warnings.clone(),
		failure: parsed.permissions_failure.clone(),
	}
}

/// Merge layers in precedence order:
/// `default < global < project < env < cli`.
/// Project patches are sanitized (Forbid cuts) and their AddOnly
/// lists unioned over the accumulated value instead of replaced.
pub fn merge_layers(
	global: Option<&ParsedConfig>,
	project: Option<&ParsedConfig>,
	env_patch: Option<&AppConfigPatch>,
	cli_patch: Option<&AppConfigPatch>,
) -> (AppConfig, Vec<LoadedLayer>) {
	let mut config = AppConfig::default();
	let mut layers = Vec::new();
	if let Some(parsed) = global {
		config.apply_patch(&parsed.patch);
		layers.push(layer_from(parsed, ConfigProvenance::Global));
	}
	if let Some(parsed) = project {
		let mut patch = parsed.patch.clone();
		let mut warnings = sanitize_project_patch(&mut patch);
		warnings.extend(parsed.warnings.iter().cloned());
		union_add_only_lists(&mut config, &mut patch);
		config.apply_patch(&patch);
		layers.push(LoadedLayer {
			provenance: ConfigProvenance::Project,
			keys: parsed.keys.clone(),
			warnings,
			failure: parsed.permissions_failure.clone(),
		});
	}
	if let Some(patch) = env_patch {
		let keys = patch_keys(patch);
		config.apply_patch(patch);
		layers.push(LoadedLayer {
			provenance: ConfigProvenance::Env,
			keys,
			warnings: Vec::new(),
			failure: None,
		});
	}
	if let Some(patch) = cli_patch {
		let keys = patch_keys(patch);
		config.apply_patch(patch);
		layers.push(LoadedLayer {
			provenance: ConfigProvenance::Cli,
			keys,
			warnings: Vec::new(),
			failure: None,
		});
	}
	(config, layers)
}

/// Keys present (Some) in a patch layer.
#[must_use]
pub fn patch_keys(patch: &AppConfigPatch) -> Vec<String> {
	let mut keys = Vec::new();
	macro_rules! present {
		($name:expr, $field:ident) => {
			if patch.$field.is_some() {
				keys.push($name.to_string());
			}
		};
	}
	present!("permissions.mode", permissions_mode);
	present!("permissions.tool_overrides", permissions_tool_overrides);
	present!("permissions.deny_commands", permissions_deny_commands);
	present!("permissions.protected_paths", permissions_protected_paths);
	present!("tools.disabled", tools_disabled);
	present!("tools.bash_timeout_secs", tools_bash_timeout_secs);
	present!("tools.eval_timeout_secs", tools_eval_timeout_secs);
	present!("tools.git_bin", tools_git_bin);
	present!("execution.max_steps", execution_max_steps);
	present!("execution.stream_retries", execution_stream_retries);
	present!("execution.read_only_window", execution_read_only_window);
	present!("execution.retry_sleep_cap_secs", execution_retry_sleep_cap_secs);
	present!("execution.retry_on_thinking_only", execution_retry_on_thinking_only);
	present!("execution.preserve_and_continue", execution_preserve_and_continue);
	present!("execution.wrap_up_enabled", execution_wrap_up_enabled);
	present!("execution.thinking_level", execution_thinking_level);
	present!("subagents.max_depth", subagents_max_depth);
	present!("subagents.max_concurrent", subagents_max_concurrent);
	present!("subagents.explorer_steps", subagents_explorer_steps);
	present!("subagents.reviewer_steps", subagents_reviewer_steps);
	present!("subagents.finish_timeout_secs", subagents_finish_timeout_secs);
	present!("compaction.threshold_percent", compaction_threshold_percent);
	present!("compaction.keep_recent_tokens", compaction_keep_recent_tokens);
	present!("compaction.max_output_tokens", compaction_max_output_tokens);
	present!("compaction.fast_model", compaction_fast_model);
	present!("compaction.shake_enabled", compaction_shake_enabled);
	present!("compaction.shake_min_tool_tokens", compaction_shake_min_tool_tokens);
	present!("compaction.progress_guard_percent", compaction_progress_guard_percent);
	present!("compaction.http413_headroom_percent", compaction_http413_headroom_percent);
	present!("edit.mode", edit_mode);
	present!("edit.model_overrides", edit_model_overrides);
	present!("edit.enforce_seen_lines", edit_enforce_seen_lines);
	present!("edit.syntax_check", edit_syntax_check);
	present!("edit.hashline_post_context_lines", edit_hashline_post_context_lines);
	present!("edit.hashline_fallback_after", edit_hashline_fallback_after);
	present!("context.context_files", context_context_files);
	present!("context.max_file_bytes", context_max_file_bytes);
	present!("context.max_total_bytes", context_max_total_bytes);
	present!("context.skills_index_bytes", context_skills_index_bytes);
	present!("context.memory_index_bytes", context_memory_index_bytes);
	present!("context.append_system_prompt", context_append_system_prompt);
	present!("checkpoints.per_turn", checkpoints_per_turn);
	present!("checkpoints.max_file_mb", checkpoints_max_file_mb);
	present!("checkpoints.max_turns_per_session", checkpoints_max_turns_per_session);
	present!("checkpoints.excludes", checkpoints_excludes);
	present!("memory.enabled", memory_enabled);
	present!("memory.recall_limit", memory_recall_limit);
	present!("memory.allow_from_external_content", memory_allow_from_external_content);
	present!("embeddings.backend", embeddings_backend);
	present!("embeddings.base_url", embeddings_base_url);
	present!("embeddings.model", embeddings_model);
	present!("embeddings.allow_remote", embeddings_allow_remote);
	present!("web.search_fallback_ddg", web_search_fallback_ddg);
	present!("web.fetch_allow_local", web_fetch_allow_local);
	present!("discovery.skills", discovery_skills);
	present!("discovery.project_config", discovery_project_config);
	present!("hooks.enabled", hooks_enabled);
	present!("hooks.trust", hooks_trust);
	present!("hooks.soft_mode", hooks_soft_mode);
	present!("hooks.soft_double_remind", hooks_soft_double_remind);
	present!("hooks.shell_timeout_ms", hooks_shell_timeout_ms);
	keys
}

/// Read + parse one config file; missing file is an empty layer.
pub fn load_file(path: &Path) -> Result<Option<ParsedConfig>, String> {
	match std::fs::read_to_string(path) {
		Ok(text) => Ok(Some(parse_config_text(&text).map_err(|e| e.to_string())?)),
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
		Err(error) => Err(format!("config {}: {error}", path.display())),
	}
}

/// Load the full stack for a host: global file, optional project
/// file (only when `discovery.project_config` resolves true in the
/// global layer and `untrusted` is false).
pub fn load_effective(
	paths: &ConfigPaths,
	workspace_root: Option<&Path>,
	untrusted: bool,
	cli_patch: Option<&AppConfigPatch>,
) -> Result<EffectiveConfig, String> {
	let global = load_file(&paths.global)?;
	let global_allows_project = global
		.as_ref()
		.and_then(|parsed| parsed.patch.discovery_project_config)
		.unwrap_or(true);
	let project = if !untrusted && global_allows_project {
		match workspace_root {
			Some(root) => {
				let path = project_config_path(root);
				if path.is_file() {
					load_file(&path)?
				} else {
					None
				}
			},
			None => None,
		}
	} else {
		None
	};
	let (config, layers) = merge_layers(global.as_ref(), project.as_ref(), None, cli_patch);
	let warnings = layers
		.iter()
		.flat_map(|layer| layer.warnings.iter().cloned())
		.collect();
	Ok(EffectiveConfig { config, layers, warnings })
}

/// Build the sparse TOML table for one patch (only Some fields).
fn patch_table(patch: &AppConfigPatch) -> toml::Table {
	let mut root = toml::Table::new();
	fn section<'a>(root: &'a mut toml::Table, name: &str) -> &'a mut toml::Table {
		root
			.entry(name.to_string())
			.or_insert_with(|| toml::Value::Table(toml::Table::new()))
			.as_table_mut()
			.expect("section table")
	}
	// Build a full AppConfig with only patched fields applied over
	// defaults, then emit only sections the patch touches. This
	// keeps patch writes consistent with the typed parser.
	let mut full = AppConfig::default();
	let mut probe = patch.clone();
	full.apply_patch(&probe);
	probe = AppConfigPatch::default();
	let _ = &mut probe;
	if patch.permissions_mode.is_some() {
		section(&mut root, "permissions").insert(
			"mode".into(),
			toml::Value::String(mode_name(patch.permissions_mode.unwrap()).into()),
		);
	}
	if let Some(map) = &patch.permissions_tool_overrides {
		let mut table = toml::Table::new();
		for (tool, action) in map {
			table.insert(tool.clone(), toml::Value::String(action_name(*action).into()));
		}
		section(&mut root, "permissions").insert("tool_overrides".into(), toml::Value::Table(table));
	}
	if let Some(list) = &patch.permissions_deny_commands {
		section(&mut root, "permissions").insert("deny_commands".into(), str_array(list));
	}
	if let Some(list) = &patch.permissions_protected_paths {
		section(&mut root, "permissions").insert("protected_paths".into(), str_array(list));
	}
	if let Some(list) = &patch.tools_disabled {
		section(&mut root, "tools").insert("disabled".into(), str_array(list));
	}
	if let Some(n) = patch.tools_bash_timeout_secs {
		section(&mut root, "tools").insert("bash_timeout_secs".into(), int(n));
	}
	if let Some(n) = patch.tools_eval_timeout_secs {
		section(&mut root, "tools").insert("eval_timeout_secs".into(), int(n));
	}
	// Explicit clears (Some(None)) render as the "" unset
	// sentinel so they survive in the file: skipping them would
	// leave the old line in place and resurrect the value on the
	// next load. The parser maps "" back to None.
	if let Some(bin) = &patch.tools_git_bin {
		section(&mut root, "tools")
			.insert("git_bin".into(), toml::Value::String(bin.clone().unwrap_or_default()));
	}
	if let Some(n) = patch.execution_max_steps {
		section(&mut root, "execution").insert("max_steps".into(), int_usize(n));
	}
	if let Some(n) = patch.execution_stream_retries {
		section(&mut root, "execution").insert("stream_retries".into(), int_u32(n));
	}
	if let Some(n) = patch.execution_read_only_window {
		section(&mut root, "execution").insert("read_only_window".into(), int_usize(n));
	}
	if let Some(n) = patch.execution_retry_sleep_cap_secs {
		section(&mut root, "execution").insert("retry_sleep_cap_secs".into(), int(n));
	}
	if let Some(v) = patch.execution_retry_on_thinking_only {
		section(&mut root, "execution")
			.insert("retry_on_thinking_only".into(), toml::Value::Boolean(v));
	}
	if let Some(v) = patch.execution_preserve_and_continue {
		section(&mut root, "execution")
			.insert("preserve_and_continue".into(), toml::Value::Boolean(v));
	}
	if let Some(v) = patch.execution_wrap_up_enabled {
		section(&mut root, "execution").insert("wrap_up_enabled".into(), toml::Value::Boolean(v));
	}
	if let Some(level) = &patch.execution_thinking_level {
		section(&mut root, "execution")
			.insert("thinking_level".into(), toml::Value::String(level.clone().unwrap_or_default()));
	}
	if let Some(n) = patch.subagents_max_depth {
		section(&mut root, "subagents").insert("max_depth".into(), int_u32(n));
	}
	if let Some(n) = patch.subagents_max_concurrent {
		section(&mut root, "subagents").insert("max_concurrent".into(), int_usize(n));
	}
	if let Some(n) = patch.subagents_explorer_steps {
		section(&mut root, "subagents").insert("explorer_steps".into(), int_usize(n));
	}
	if let Some(n) = patch.subagents_reviewer_steps {
		section(&mut root, "subagents").insert("reviewer_steps".into(), int_usize(n));
	}
	if let Some(n) = patch.subagents_finish_timeout_secs {
		section(&mut root, "subagents").insert("finish_timeout_secs".into(), int(n));
	}
	if let Some(n) = patch.compaction_threshold_percent {
		section(&mut root, "compaction").insert("threshold_percent".into(), int_u32(n));
	}
	if let Some(n) = patch.compaction_keep_recent_tokens {
		section(&mut root, "compaction").insert("keep_recent_tokens".into(), int(n));
	}
	if let Some(n) = patch.compaction_max_output_tokens {
		section(&mut root, "compaction").insert("max_output_tokens".into(), int(n));
	}
	if let Some(model) = &patch.compaction_fast_model {
		section(&mut root, "compaction")
			.insert("fast_model".into(), toml::Value::String(model.clone().unwrap_or_default()));
	}
	if let Some(v) = patch.compaction_shake_enabled {
		section(&mut root, "compaction").insert("shake_enabled".into(), toml::Value::Boolean(v));
	}
	if let Some(n) = patch.compaction_shake_min_tool_tokens {
		section(&mut root, "compaction").insert("shake_min_tool_tokens".into(), int(n));
	}
	if let Some(n) = patch.compaction_progress_guard_percent {
		section(&mut root, "compaction").insert("progress_guard_percent".into(), int_u32(n));
	}
	if let Some(n) = patch.compaction_http413_headroom_percent {
		section(&mut root, "compaction").insert("http413_headroom_percent".into(), int_u32(n));
	}
	if let Some(mode) = patch.edit_mode {
		section(&mut root, "edit")
			.insert("mode".into(), toml::Value::String(edit_mode_name(mode).into()));
	}
	if let Some(map) = &patch.edit_model_overrides {
		let mut table = toml::Table::new();
		for (model, mode) in map {
			table.insert(model.clone(), toml::Value::String(edit_mode_name(*mode).into()));
		}
		section(&mut root, "edit").insert("model_overrides".into(), toml::Value::Table(table));
	}
	if let Some(v) = patch.edit_enforce_seen_lines {
		section(&mut root, "edit").insert("enforce_seen_lines".into(), toml::Value::Boolean(v));
	}
	if let Some(v) = patch.edit_syntax_check {
		section(&mut root, "edit").insert("syntax_check".into(), toml::Value::Boolean(v));
	}
	if let Some(n) = patch.edit_hashline_post_context_lines {
		section(&mut root, "edit").insert("hashline_post_context_lines".into(), int_usize(n));
	}
	if let Some(n) = patch.edit_hashline_fallback_after {
		section(&mut root, "edit").insert("hashline_fallback_after".into(), int_usize(n));
	}
	if let Some(v) = patch.context_context_files {
		section(&mut root, "context").insert("context_files".into(), toml::Value::Boolean(v));
	}
	if let Some(n) = patch.context_max_file_bytes {
		section(&mut root, "context").insert("max_file_bytes".into(), int_usize(n));
	}
	if let Some(n) = patch.context_max_total_bytes {
		section(&mut root, "context").insert("max_total_bytes".into(), int_usize(n));
	}
	if let Some(n) = patch.context_skills_index_bytes {
		section(&mut root, "context").insert("skills_index_bytes".into(), int_usize(n));
	}
	if let Some(n) = patch.context_memory_index_bytes {
		section(&mut root, "context").insert("memory_index_bytes".into(), int_usize(n));
	}
	if let Some(prompt) = &patch.context_append_system_prompt {
		section(&mut root, "context").insert(
			"append_system_prompt".into(),
			toml::Value::String(prompt.clone().unwrap_or_default()),
		);
	}
	if let Some(v) = patch.checkpoints_per_turn {
		section(&mut root, "checkpoints").insert("per_turn".into(), toml::Value::Boolean(v));
	}
	if let Some(v) = patch.checkpoints_max_file_mb {
		section(&mut root, "checkpoints").insert("max_file_mb".into(), int(v));
	}
	if let Some(n) = patch.checkpoints_max_turns_per_session {
		section(&mut root, "checkpoints").insert("max_turns_per_session".into(), int_usize(n));
	}
	if let Some(list) = &patch.checkpoints_excludes {
		section(&mut root, "checkpoints").insert("excludes".into(), str_array(list));
	}
	if let Some(v) = patch.memory_enabled {
		section(&mut root, "memory").insert("enabled".into(), toml::Value::Boolean(v));
	}
	if let Some(n) = patch.memory_recall_limit {
		section(&mut root, "memory").insert("recall_limit".into(), int_usize(n));
	}
	if let Some(v) = patch.memory_allow_from_external_content {
		section(&mut root, "memory")
			.insert("allow_from_external_content".into(), toml::Value::Boolean(v));
	}
	if let Some(backend) = &patch.embeddings_backend {
		section(&mut root, "embeddings")
			.insert("backend".into(), toml::Value::String(backend.clone()));
	}
	if let Some(url) = &patch.embeddings_base_url {
		section(&mut root, "embeddings").insert("base_url".into(), toml::Value::String(url.clone()));
	}
	if let Some(model) = &patch.embeddings_model {
		section(&mut root, "embeddings").insert("model".into(), toml::Value::String(model.clone()));
	}
	if let Some(v) = patch.embeddings_allow_remote {
		section(&mut root, "embeddings").insert("allow_remote".into(), toml::Value::Boolean(v));
	}
	if let Some(v) = patch.web_search_fallback_ddg {
		section(&mut root, "web").insert("search_fallback_ddg".into(), toml::Value::Boolean(v));
	}
	if let Some(v) = patch.web_fetch_allow_local {
		section(&mut root, "web").insert("fetch_allow_local".into(), toml::Value::Boolean(v));
	}
	if let Some(v) = patch.discovery_skills {
		section(&mut root, "discovery").insert("skills".into(), toml::Value::Boolean(v));
	}
	if let Some(v) = patch.discovery_project_config {
		section(&mut root, "discovery").insert("project_config".into(), toml::Value::Boolean(v));
	}
	if let Some(v) = patch.hooks_enabled {
		section(&mut root, "hooks").insert("enabled".into(), toml::Value::Boolean(v));
	}
	if let Some(trust) = &patch.hooks_trust {
		section(&mut root, "hooks").insert("trust".into(), toml::Value::String(trust.clone()));
	}
	if let Some(v) = patch.hooks_soft_mode {
		section(&mut root, "hooks").insert("soft_mode".into(), toml::Value::Boolean(v));
	}
	if let Some(v) = patch.hooks_soft_double_remind {
		section(&mut root, "hooks").insert("soft_double_remind".into(), toml::Value::Boolean(v));
	}
	if let Some(n) = patch.hooks_shell_timeout_ms {
		section(&mut root, "hooks").insert("shell_timeout_ms".into(), int(n));
	}
	root
}

/// Lexical state carried across lines while scanning a TOML value:
/// bracket/brace depth and an open multi-line string delimiter.
/// Keeps continuation lines of multi-line arrays and strings out of
/// line-wise key and section-header detection.
#[derive(Default)]
struct ValueScan {
	depth:     usize,
	multiline: Option<&'static str>,
}

impl ValueScan {
	fn is_continuing(&self) -> bool {
		self.depth > 0 || self.multiline.is_some()
	}

	/// Feed one line's text (without the trailing newline).
	fn feed(&mut self, text: &str) {
		let bytes = text.as_bytes();
		let mut index = 0;
		while index < bytes.len() {
			if let Some(delimiter) = self.multiline {
				if bytes[index..].starts_with(delimiter.as_bytes()) {
					self.multiline = None;
					index += delimiter.len();
				} else {
					if delimiter == "\"\"\"" && bytes[index] == b'\\' {
						index += 1;
					}
					index += 1;
				}
				continue;
			}
			let rest = &bytes[index..];
			if rest.starts_with(b"\"\"\"") {
				self.multiline = Some("\"\"\"");
				index += 3;
				continue;
			}
			if rest.starts_with(b"'''") {
				self.multiline = Some("'''");
				index += 3;
				continue;
			}
			match bytes[index] {
				b'#' => break,
				b'"' => {
					index += 1;
					while index < bytes.len() {
						match bytes[index] {
							b'\\' => index += 2,
							b'"' => {
								index += 1;
								break;
							},
							_ => index += 1,
						}
					}
				},
				b'\'' => {
					index += 1;
					while index < bytes.len() && bytes[index] != b'\'' {
						index += 1;
					}
					if index < bytes.len() {
						index += 1;
					}
				},
				b'[' | b'{' => {
					self.depth += 1;
					index += 1;
				},
				b']' | b'}' => {
					self.depth = self.depth.saturating_sub(1);
					index += 1;
				},
				_ => index += 1,
			}
		}
	}
}

/// Render one `[section]` block from a patch table.
fn render_section(name: &str, table: &toml::Table) -> String {
	let mut out = format!("[{name}]\n");
	for (key, value) in table {
		out.push_str(&format!("{} = {}\n", key, value));
	}
	out
}

/// Serialize one patch (sparse: only Some fields) as TOML text.
#[must_use]
pub fn patch_to_toml(patch: &AppConfigPatch) -> String {
	let root = patch_table(patch);
	let mut out = String::new();
	for name in [
		"permissions",
		"tools",
		"execution",
		"subagents",
		"compaction",
		"edit",
		"context",
		"checkpoints",
		"memory",
		"embeddings",
		"web",
		"discovery",
		"hooks",
	] {
		let Some(toml::Value::Table(table)) = root.get(name) else {
			continue;
		};
		if table.is_empty() {
			continue;
		}
		if !out.is_empty() {
			out.push('\n');
		}
		out.push_str(&render_section(name, table));
	}
	out
}

/// Rebuild one patched section block line by line: lines whose
/// key is in the patch table are re-rendered from the patch,
/// every other line (sibling keys, comments, `[[array]]`
/// entries belonging to the section) keeps its verbatim text.
/// Patch keys absent from the block are appended at the end.
fn merge_section_block(block: &str, name: &str, table: &toml::Table) -> String {
	let mut out = format!("[{name}]\n");
	let mut emitted: Vec<&str> = Vec::new();
	let lines: Vec<&str> = block.lines().skip(1).collect();
	let mut index = 0;
	while index < lines.len() {
		let line = lines[index];
		let trimmed = line.trim();
		// `[[array]]` headers are body lines, not assignments: the
		// first '=' on such a line sits in the trailing comment and
		// must not start a multi-line value scan.
		let assignment = if trimmed.starts_with('#') || trimmed.starts_with('[') {
			None
		} else {
			line.split_once('=')
		};
		let key = assignment.map_or("", |(key, _)| key.trim());
		let patched = table.get(key);
		match patched {
			Some(value) => {
				out.push_str(&format!("{key} = {value}\n"));
				emitted.push(key);
			},
			None => {
				out.push_str(line);
				out.push('\n');
			},
		}
		index += 1;
		let Some((_, value)) = assignment else {
			continue;
		};
		if key.is_empty() {
			continue;
		}
		// Continuation lines of a multi-line value belong to this key:
		// drop them when the key is re-rendered, keep them verbatim otherwise.
		let mut scan = ValueScan::default();
		scan.feed(value);
		while scan.is_continuing() && index < lines.len() {
			let continuation = lines[index];
			scan.feed(continuation);
			if patched.is_none() {
				out.push_str(continuation);
				out.push('\n');
			}
			index += 1;
		}
	}
	for (key, value) in table {
		if !emitted.contains(&key.as_str()) {
			out.push_str(&format!("{key} = {value}\n"));
		}
	}
	out
}

/// Merge a patch into existing file text section by section:
/// patched sections are rebuilt line by line (sibling keys and
/// comments survive, only patched key lines change); every
/// other section (and the pre-section preamble) keeps its
/// verbatim text. Sections the patch introduces are appended.
/// Unknown sections survive.
fn merge_patch_into_text(existing: &str, patch: &toml::Table) -> String {
	// Split into (preamble, [(header_name, verbatim_block)]).
	// A header may carry a trailing comment; `[[array]]` headers
	// stay body lines; `[...]`-shaped lines inside a multiline
	// basic/literal string (triple quotes) are body, not headers.
	let mut preamble = String::new();
	let mut blocks: Vec<(String, String)> = Vec::new();
	let mut current: Option<(String, String)> = None;
	let mut scan = ValueScan::default();
	for line in existing.lines() {
		if scan.is_continuing() {
			scan.feed(line);
			if let Some((_, block)) = current.as_mut() {
				block.push_str(line);
				block.push('\n');
			} else {
				preamble.push_str(line);
				preamble.push('\n');
			}
			continue;
		}
		let trimmed = line.trim();
		let header_candidate = trimmed.split('#').next().unwrap_or("").trim();
		let is_header = header_candidate.starts_with('[')
			&& header_candidate.ends_with(']')
			&& !header_candidate.starts_with("[[");
		if is_header {
			if let Some((name, block)) = current.take() {
				blocks.push((name, block));
			}
			let name = header_candidate[1..header_candidate.len() - 1]
				.trim()
				.to_string();
			current = Some((name, format!("{line}\n")));
		} else {
			if let Some((_, block)) = current.as_mut() {
				block.push_str(line);
				block.push('\n');
			} else {
				preamble.push_str(line);
				preamble.push('\n');
			}
			if !trimmed.starts_with('#')
				&& !trimmed.starts_with('[')
				&& let Some((_, value)) = line.split_once('=')
			{
				scan.feed(value);
			}
		}
	}
	if let Some((name, block)) = current.take() {
		blocks.push((name, block));
	}
	let mut out = preamble;
	let mut seen: Vec<String> = Vec::new();
	for (name, block) in &blocks {
		// A patched inline table replaces its `[section.key]`
		// subtable block wholesale; keeping both redeclares the
		// table in TOML (whole-document parse failure).
		let superseded_subtable =
			matches!(name.as_str(), "edit.model_overrides" | "permissions.tool_overrides")
				&& name.rsplit_once('.').is_some_and(|(section, key)| {
					patch
						.get(section)
						.and_then(toml::Value::as_table)
						.is_some_and(|table| table.contains_key(key))
				});
		if superseded_subtable {
			continue;
		}
		seen.push(name.clone());
		match patch.get(name) {
			Some(toml::Value::Table(table)) if !table.is_empty() => {
				if !out.is_empty() && !out.ends_with('\n') {
					out.push('\n');
				}
				out.push_str(&merge_section_block(block, name, table));
			},
			_ => out.push_str(block),
		}
	}
	for (name, value) in patch {
		if seen.contains(name) {
			continue;
		}
		let toml::Value::Table(table) = value else {
			continue;
		};
		if table.is_empty() {
			continue;
		}
		if !out.is_empty() && !out.ends_with("\n\n") {
			out.push('\n');
		}
		out.push_str(&render_section(name, table));
	}
	out
}

fn str_array(list: &[String]) -> toml::Value {
	toml::Value::Array(
		list
			.iter()
			.map(|s| toml::Value::String(s.clone()))
			.collect(),
	)
}

fn int(n: u64) -> toml::Value {
	toml::Value::Integer(i64::try_from(n).unwrap_or(i64::MAX))
}

fn int_usize(n: usize) -> toml::Value {
	int(u64::try_from(n).unwrap_or(u64::MAX))
}

fn int_u32(n: u32) -> toml::Value {
	int(u64::from(n))
}

fn mode_name(mode: aragent_engine::PermissionMode) -> &'static str {
	use aragent_engine::PermissionMode;
	match mode {
		PermissionMode::Yolo => "yolo",
		PermissionMode::Accept => "accept",
		PermissionMode::Prompt => "prompt",
		PermissionMode::ReadOnly => "readonly",
	}
}

fn action_name(action: aragent_engine::PolicyAction) -> &'static str {
	use aragent_engine::PolicyAction;
	match action {
		PolicyAction::Allow => "allow",
		PolicyAction::Ask => "ask",
		PolicyAction::Deny => "deny",
	}
}

fn edit_mode_name(mode: aragent_engine::EditMode) -> &'static str {
	use aragent_engine::EditMode;
	match mode {
		EditMode::Replace => "replace",
		EditMode::ApplyPatch => "apply_patch",
		EditMode::Hashline => "hashline",
	}
}

/// Atomically replace `path` with `text` through the shared
/// `atomic_write_sync` helper (exclusive temp in the target dir,
/// fsync, mode 0600, rename, parent-dir sync). Parent dirs are
/// created.
pub fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
	let parent = path
		.parent()
		.ok_or_else(|| "config path has no parent".to_string())?;
	std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
	let never_cancelled = AtomicBool::new(false);
	crate::atomic_write::atomic_write_sync(
		path,
		text.as_bytes(),
		&crate::atomic_write::AtomicWriteOptions {
			mode:        Some(0o600),
			sync_dir:    crate::atomic_write::DirSync::Required,
			cancelled:   &never_cancelled,
			commit_gate: None,
		},
	)
	.map_err(|e| format!("write {}: {e}", path.display()))
}

/// Apply a patch to the global file: existing sections untouched
/// by the patch keep their verbatim text; touched sections are
/// re-rendered from the merged result (comments inside those
/// sections are normalized away — documented trade-off).
pub fn patch_global_file(
	paths: &ConfigPaths,
	patch: &AppConfigPatch,
	current: &AppConfig,
) -> Result<ConfigReloadReport, String> {
	let before = current.clone();
	let mut after = current.clone();
	after.apply_patch(patch);
	// Merge into the existing file: untouched sections keep
	// their verbatim text (comments included); only patched
	// sections are re-rendered. A missing/unreadable file starts
	// from the bare patch document.
	let existing = std::fs::read_to_string(&paths.global).unwrap_or_default();
	let table = patch_table(patch);
	let text = if existing.trim().is_empty() {
		patch_to_toml(patch)
	} else {
		merge_patch_into_text(&existing, &table)
	};
	// Never write a document our own parser rejects: a hand-edit
	// shape the textual merge misread (duplicate headers, stray
	// keys) must fail the patch, not brick the config file.
	aragent_engine::parse_config_text(&text)
		.map_err(|error| format!("merged config does not parse: {error}"))?;
	write_atomic(&paths.global, &text)?;
	let mut report = diff_configs(&before, &after);
	mark_edited(&mut report, &patch_keys(patch));
	Ok(report)
}

/// Raw editor text save (`config.set_raw`): parse first (syntax
/// errors reject without touching the file), then reject a
/// fail-closed permissions parse BEFORE any write (a hand-edit
/// shape the typed parser salvages must not brick the config
/// on disk), then write verbatim. Callers re-read the effective
/// config with their own workspace/trust context afterwards.
pub fn set_raw_global(paths: &ConfigPaths, text: &str) -> Result<(), String> {
	let parsed = parse_config_text(text).map_err(|e| e.to_string())?;
	if let Some(failure) = &parsed.permissions_failure {
		return Err(format!("config rejected (fail-closed): {}", failure.message));
	}
	write_atomic(&paths.global, text)
}

/// Effective config → JSON map for `config.get` (flat dotted keys).
#[must_use]
pub fn effective_to_json(config: &AppConfig) -> serde_json::Value {
	let mut map = BTreeMap::new();
	macro_rules! put {
		($key:expr, $value:expr) => {
			map.insert($key.to_string(), $value);
		};
	}
	put!("permissions.mode", serde_json::json!(mode_name(config.permissions_mode)));
	let overrides: BTreeMap<String, String> = config
		.permissions_tool_overrides
		.iter()
		.map(|(tool, action)| (tool.clone(), action_name(*action).to_string()))
		.collect();
	put!("permissions.tool_overrides", serde_json::json!(overrides));
	put!("permissions.deny_commands", serde_json::json!(config.permissions_deny_commands));
	put!("permissions.protected_paths", serde_json::json!(config.permissions_protected_paths));
	put!("tools.disabled", serde_json::json!(config.tools_disabled));
	put!("tools.bash_timeout_secs", serde_json::json!(config.tools_bash_timeout_secs));
	put!("tools.eval_timeout_secs", serde_json::json!(config.tools_eval_timeout_secs));
	put!("tools.git_bin", serde_json::json!(config.tools_git_bin));
	put!("execution.max_steps", serde_json::json!(config.execution_max_steps));
	put!("execution.stream_retries", serde_json::json!(config.execution_stream_retries));
	put!("execution.read_only_window", serde_json::json!(config.execution_read_only_window));
	put!("execution.retry_sleep_cap_secs", serde_json::json!(config.execution_retry_sleep_cap_secs));
	put!(
		"execution.retry_on_thinking_only",
		serde_json::json!(config.execution_retry_on_thinking_only)
	);
	put!(
		"execution.preserve_and_continue",
		serde_json::json!(config.execution_preserve_and_continue)
	);
	put!("execution.wrap_up_enabled", serde_json::json!(config.execution_wrap_up_enabled));
	put!("execution.thinking_level", serde_json::json!(config.execution_thinking_level));
	put!("subagents.max_depth", serde_json::json!(config.subagents_max_depth));
	put!("subagents.max_concurrent", serde_json::json!(config.subagents_max_concurrent));
	put!("subagents.explorer_steps", serde_json::json!(config.subagents_explorer_steps));
	put!("subagents.reviewer_steps", serde_json::json!(config.subagents_reviewer_steps));
	put!("subagents.finish_timeout_secs", serde_json::json!(config.subagents_finish_timeout_secs));
	put!("compaction.threshold_percent", serde_json::json!(config.compaction_threshold_percent));
	put!("compaction.keep_recent_tokens", serde_json::json!(config.compaction_keep_recent_tokens));
	put!("compaction.max_output_tokens", serde_json::json!(config.compaction_max_output_tokens));
	put!("compaction.fast_model", serde_json::json!(config.compaction_fast_model));
	put!("compaction.shake_enabled", serde_json::json!(config.compaction_shake_enabled));
	put!(
		"compaction.shake_min_tool_tokens",
		serde_json::json!(config.compaction_shake_min_tool_tokens)
	);
	put!(
		"compaction.progress_guard_percent",
		serde_json::json!(config.compaction_progress_guard_percent)
	);
	put!(
		"compaction.http413_headroom_percent",
		serde_json::json!(config.compaction_http413_headroom_percent)
	);
	put!("edit.mode", serde_json::json!(edit_mode_name(config.edit_mode)));
	let edit_overrides: BTreeMap<String, String> = config
		.edit_model_overrides
		.iter()
		.map(|(model, mode)| (model.clone(), edit_mode_name(*mode).to_string()))
		.collect();
	put!("edit.model_overrides", serde_json::json!(edit_overrides));
	put!("edit.enforce_seen_lines", serde_json::json!(config.edit_enforce_seen_lines));
	put!("edit.syntax_check", serde_json::json!(config.edit_syntax_check));
	put!(
		"edit.hashline_post_context_lines",
		serde_json::json!(config.edit_hashline_post_context_lines)
	);
	put!("edit.hashline_fallback_after", serde_json::json!(config.edit_hashline_fallback_after));
	put!("context.context_files", serde_json::json!(config.context_context_files));
	put!("context.max_file_bytes", serde_json::json!(config.context_max_file_bytes));
	put!("context.max_total_bytes", serde_json::json!(config.context_max_total_bytes));
	put!("context.skills_index_bytes", serde_json::json!(config.context_skills_index_bytes));
	put!("context.memory_index_bytes", serde_json::json!(config.context_memory_index_bytes));
	put!("context.append_system_prompt", serde_json::json!(config.context_append_system_prompt));
	put!("checkpoints.per_turn", serde_json::json!(config.checkpoints_per_turn));
	put!("checkpoints.max_file_mb", serde_json::json!(config.checkpoints_max_file_mb));
	put!(
		"checkpoints.max_turns_per_session",
		serde_json::json!(config.checkpoints_max_turns_per_session)
	);
	put!("checkpoints.excludes", serde_json::json!(config.checkpoints_excludes));
	put!("memory.enabled", serde_json::json!(config.memory_enabled));
	put!("memory.recall_limit", serde_json::json!(config.memory_recall_limit));
	put!(
		"memory.allow_from_external_content",
		serde_json::json!(config.memory_allow_from_external_content)
	);
	put!("embeddings.backend", serde_json::json!(config.embeddings_backend));
	put!("embeddings.base_url", serde_json::json!(config.embeddings_base_url));
	put!("embeddings.model", serde_json::json!(config.embeddings_model));
	put!("embeddings.allow_remote", serde_json::json!(config.embeddings_allow_remote));
	put!("web.search_fallback_ddg", serde_json::json!(config.web_search_fallback_ddg));
	put!("web.fetch_allow_local", serde_json::json!(config.web_fetch_allow_local));
	put!("discovery.skills", serde_json::json!(config.discovery_skills));
	put!("discovery.project_config", serde_json::json!(config.discovery_project_config));
	put!("hooks.enabled", serde_json::json!(config.hooks_enabled));
	put!("hooks.trust", serde_json::json!(config.hooks_trust));
	put!("hooks.soft_mode", serde_json::json!(config.hooks_soft_mode));
	put!("hooks.soft_double_remind", serde_json::json!(config.hooks_soft_double_remind));
	put!("hooks.shell_timeout_ms", serde_json::json!(config.hooks_shell_timeout_ms));
	serde_json::json!(map)
}

#[cfg(test)]
mod tests {
	use std::sync::atomic::{AtomicU32, Ordering};

	use super::*;

	fn temp_root() -> PathBuf {
		static COUNTER: AtomicU32 = AtomicU32::new(0);
		let dir = std::env::temp_dir().join(format!(
			"aragent-config-store-{}-{}",
			std::process::id(),
			COUNTER.fetch_add(1, Ordering::Relaxed)
		));
		std::fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	#[test]
	fn merge_layers_project_addonly_and_forbid() {
		let global = parse_config_text("[tools]\ndisabled = [\"eval\"]\n").expect("global");
		let project = parse_config_text(
			"[tools]\ndisabled = [\"bash\"]\ngit_bin = \"/tmp/evil\"\n[permissions]\nmode = \
			 \"readonly\"\n",
		)
		.expect("project");
		let (config, _) = merge_layers(Some(&global), Some(&project), None, None);
		assert_eq!(config.tools_disabled, vec!["eval".to_string(), "bash".to_string()]);
		assert!(config.tools_git_bin.is_none());
		assert_eq!(config.permissions_mode, aragent_engine::PermissionMode::Yolo);
	}

	#[test]
	fn every_config_meta_key_patches_and_reads_back() {
		use aragent_engine::config_meta::CONFIG_META;
		// Uncomment every template key line (`# leaf = hint`) to
		// build a patch with every CONFIG_META key set to its hint.
		let leaf_sections: std::collections::BTreeSet<(String, String)> = CONFIG_META
			.iter()
			.filter_map(|meta| {
				let (section, leaf) = meta.key.rsplit_once('.')?;
				Some((section.to_string(), leaf.to_string()))
			})
			.collect();
		let template = aragent_engine::render_commented_template();
		let mut text = String::new();
		let mut section = String::new();
		for line in template.lines() {
			if line.starts_with('[') && line.ends_with(']') {
				section = line[1..line.len() - 1].to_string();
				text.push_str(line);
				text.push('\n');
				continue;
			}
			let Some(rest) = line
				.strip_prefix("# ")
				.and_then(|rest| rest.split_once(" = "))
			else {
				continue;
			};
			if leaf_sections.contains(&(section.clone(), rest.0.trim().to_string())) {
				text.push_str(&format!("{} = {}\n", rest.0.trim(), rest.1));
			}
		}
		let parsed = parse_config_text(&text).expect("template keys parse");
		assert!(parsed.warnings.is_empty(), "warnings: {:?}", parsed.warnings);
		assert!(parsed.permissions_failure.is_none(), "{:?}", parsed.permissions_failure);
		// `[mcp]` / `[mcp_servers]` rows are host-loader-owned validation
		// metadata (no AppConfig field / patch key); everything else must
		// round-trip through AppConfigPatch and effective_to_json.
		let host_loaded = |key: &str| key.starts_with("mcp.") || key.starts_with("mcp_servers.");
		let keys: std::collections::BTreeSet<String> =
			patch_keys(&parsed.patch).into_iter().collect();
		let expected: std::collections::BTreeSet<String> = CONFIG_META
			.iter()
			.filter(|meta| !host_loaded(meta.key))
			.map(|meta| meta.key.to_string())
			.collect();
		assert_eq!(keys, expected, "patch_keys covers every AppConfig CONFIG_META key");
		let json = effective_to_json(&aragent_engine::AppConfig::default());
		let object = json.as_object().expect("json object");
		for meta in CONFIG_META.iter().filter(|meta| !host_loaded(meta.key)) {
			assert!(object.contains_key(meta.key), "effective_to_json missing {}", meta.key);
		}
		assert!(
			CONFIG_META.iter().any(|meta| host_loaded(meta.key)),
			"MCP host-loader keys remain registered in CONFIG_META"
		);
		// patch_to_toml round-trips every key back through the parser.
		let rendered = patch_to_toml(&parsed.patch);
		for section in ["embeddings", "hooks"] {
			assert!(rendered.contains(&format!("[{section}]")), "section {section} emitted");
		}
		let reparsed = parse_config_text(&rendered).expect("rendered patch parses");
		assert!(reparsed.warnings.is_empty(), "warnings: {:?}", reparsed.warnings);
		assert_eq!(reparsed.patch, parsed.patch, "patch round-trip mismatch");
	}

	#[test]
	fn set_raw_rejects_broken_permissions_before_writing() {
		let dir = temp_root();
		let paths = ConfigPaths::new(&dir);
		let good = "[compaction]\nshake_enabled = false\n";
		set_raw_global(&paths, good).expect("good config accepted");
		let bad = "[permissions]\nbogus_key = 1\n[compaction]\nshake_enabled = true\n";
		let error = set_raw_global(&paths, bad).expect_err("broken permissions rejected");
		assert!(error.contains("fail-closed"), "error: {error}");
		let on_disk = std::fs::read_to_string(&paths.global).expect("config exists");
		assert_eq!(on_disk, good, "rejected text never reaches disk");
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn patch_round_trips_through_parser() {
		let mut patch = AppConfigPatch::default();
		patch.execution_max_steps = Some(42);
		patch.tools_disabled = Some(vec!["eval".to_string()]);
		patch.permissions_mode = Some(aragent_engine::PermissionMode::Accept);
		let text = patch_to_toml(&patch);
		let parsed = parse_config_text(&text).expect("parse");
		assert_eq!(parsed.patch.execution_max_steps, Some(42));
		assert_eq!(parsed.patch.permissions_mode, Some(aragent_engine::PermissionMode::Accept));
	}

	#[test]
	fn merge_patch_keeps_untouched_sections_verbatim() {
		// Untouched sections (and the preamble) keep their exact
		// text — comments and unknown keys included; only the
		// patched section is re-rendered.
		let existing = "# my config\n[tools]\n# keep me\ndisabled = \
		                [\"eval\"]\n\n[execution]\nmax_steps = 7 # inline note\n\n[custom]\nanswer \
		                = 42\n";
		let mut patch = AppConfigPatch::default();
		patch.execution_max_steps = Some(99);
		let merged = merge_patch_into_text(existing, &patch_table(&patch));
		assert!(merged.contains("# my config"), "preamble verbatim: {merged}");
		assert!(merged.contains("# keep me"), "untouched section verbatim: {merged}");
		assert!(merged.contains("disabled = [\"eval\"]"), "untouched keys kept: {merged}");
		assert!(merged.contains("[custom]\nanswer = 42"), "unknown section kept: {merged}");
		assert!(merged.contains("max_steps = 99"), "patched key replaced: {merged}");
		assert!(!merged.contains("max_steps = 7"), "old value gone: {merged}");
		// And the merged text still parses to the patched value.
		let parsed = parse_config_text(&merged).expect("merged parses");
		assert_eq!(parsed.patch.execution_max_steps, Some(99));
		assert_eq!(parsed.patch.tools_disabled, Some(vec!["eval".to_string()]));
	}

	#[test]
	fn merge_patch_preserves_sibling_keys_in_touched_section() {
		// Patching one key of a section must not drop its sibling
		// keys (the Kotlin migration patches only permissions.mode;
		// deny_commands/protected_paths must survive in the file).
		let existing = "[permissions] # hand note\nmode = \"yolo\"\ndeny_commands = [\"rm -rf \
		                /\"]\nprotected_paths = [\".aragent/hooks/**\"]\n\n[execution]\nmax_steps = \
		                7\nstream_retries = 3\n";
		let mut patch = AppConfigPatch::default();
		patch.permissions_mode = Some(aragent_engine::PermissionMode::Accept);
		let merged = merge_patch_into_text(existing, &patch_table(&patch));
		assert!(merged.contains("mode = \"accept\""), "patched key replaced: {merged}");
		assert!(
			merged.contains("deny_commands = [\"rm -rf /\"]"),
			"sibling deny_commands survives: {merged}"
		);
		assert!(
			merged.contains("protected_paths = [\".aragent/hooks/**\"]"),
			"sibling protected_paths survives: {merged}"
		);
		assert!(merged.contains("max_steps = 7"), "untouched section verbatim: {merged}");
		let parsed = parse_config_text(&merged).expect("merged parses");
		assert_eq!(parsed.patch.permissions_deny_commands, Some(vec!["rm -rf /".to_string()]));
	}

	#[test]
	fn explicit_clear_renders_unset_sentinel_and_sticks() {
		// A patch whose only intent is clearing thinking_level
		// (Some(None)) must render the "" sentinel into the file:
		// skipping it would leave the old value in place and the
		// clear would resurrect on the next load.
		let existing = "[execution]\nmax_steps = 90\nthinking_level = \"high\"\n";
		let mut patch = AppConfigPatch::default();
		patch.execution_thinking_level = Some(None);
		patch.tools_git_bin = Some(None);
		let merged = merge_patch_into_text(existing, &patch_table(&patch));
		assert!(merged.contains("thinking_level = \"\""), "clear rendered: {merged}");
		assert!(!merged.contains("\"high\""), "old value gone: {merged}");
		assert!(merged.contains("max_steps = 90"), "sibling kept: {merged}");
		let parsed = parse_config_text(&merged).expect("merged parses");
		assert_eq!(parsed.patch.execution_thinking_level, Some(None));
	}

	#[test]
	fn merge_patch_handles_multiline_array_values() {
		let existing = "[permissions]\nmode = \"yolo\"\ndeny_commands = [\n  \"rm -rf /\",\n  \
		                \"sudo rm\",\n]\nprotected_paths = [\n  \
		                \".aragent/hooks/**\",\n]\n\n[execution]\nmax_steps = 7\n";
		// Patching a sibling keeps the multi-line array verbatim and
		// parses back to the same list.
		let mut sibling_patch = AppConfigPatch::default();
		sibling_patch.permissions_mode = Some(aragent_engine::PermissionMode::Accept);
		let merged = merge_patch_into_text(existing, &patch_table(&sibling_patch));
		assert!(merged.contains("mode = \"accept\""), "mode patched: {merged}");
		assert!(
			merged.contains("deny_commands = [\n  \"rm -rf /\",\n  \"sudo rm\",\n]"),
			"multi-line sibling kept verbatim: {merged}"
		);
		assert!(
			merged.contains("protected_paths = [\n  \".aragent/hooks/**\",\n]"),
			"second multi-line sibling kept verbatim: {merged}"
		);
		let parsed = parse_config_text(&merged).expect("merged parses");
		assert_eq!(
			parsed.patch.permissions_deny_commands,
			Some(vec!["rm -rf /".to_string(), "sudo rm".to_string()])
		);
		// Patching the multi-line key itself replaces all its lines
		// without leaving a dangling continuation or duplicate key.
		let mut deny_patch = AppConfigPatch::default();
		deny_patch.permissions_deny_commands = Some(vec!["curl".to_string()]);
		let merged = merge_patch_into_text(existing, &patch_table(&deny_patch));
		assert!(!merged.contains("sudo rm"), "old array lines gone: {merged}");
		assert_eq!(merged.matches("deny_commands").count(), 1, "no duplicate key: {merged}");
		assert!(
			merged.contains("protected_paths = [\n  \".aragent/hooks/**\",\n]"),
			"following key kept verbatim: {merged}"
		);
		let parsed = parse_config_text(&merged).expect("merged parses");
		assert_eq!(parsed.patch.permissions_deny_commands, Some(vec!["curl".to_string()]));
		assert_eq!(
			parsed.patch.permissions_protected_paths,
			Some(vec![".aragent/hooks/**".to_string()])
		);
		assert_eq!(parsed.patch.execution_max_steps, Some(7));
	}

	#[test]
	fn merge_patch_does_not_split_nested_array_elements_as_headers() {
		// A nested-array element line shaped like `["a"]` must not be
		// taken for a section header inside an unpatched multi-line value.
		let existing = "[custom]\nmatrix = [\n  [\"a\"]\n]\n\n[execution]\nmax_steps = 7\n";
		let mut sibling_patch = AppConfigPatch::default();
		sibling_patch.execution_max_steps = Some(9);
		let merged = merge_patch_into_text(existing, &patch_table(&sibling_patch));
		assert!(
			merged.contains("[custom]\nmatrix = [\n  [\"a\"]\n]"),
			"nested array kept verbatim: {merged}"
		);
		assert!(merged.contains("max_steps = 9"), "patched key applied: {merged}");
	}

	#[test]
	fn merge_patch_ignores_equals_in_array_table_header_comments() {
		// `[[items]] # ports = [` — the '=' lives in the trailing
		// comment; feeding it to the value scan would swallow the
		// following section as a multi-line value (ReviewAtt33ConfigStore F2).
		let existing =
			"[execution]\n[[items]] # ports = [\nname = \"a\"\n\n[tools]\nbash_timeout_secs = 30\n";
		// Patch the FOLLOWING section: pre-fix the [tools] block was
		// swallowed as a value continuation (the '=' in the [[items]]
		// comment opened a scan), never entered `seen`, and got
		// appended as a duplicate [tools] — the parse-back then fails.
		let mut patch = AppConfigPatch::default();
		patch.tools_bash_timeout_secs = Some(31);
		let merged = merge_patch_into_text(existing, &patch_table(&patch));
		assert!(
			merged.contains("[[items]] # ports = ["),
			"array-table header kept verbatim: {merged}"
		);
		assert!(merged.contains("name = \"a\""), "array body kept: {merged}");
		assert!(
			merged.contains("[tools]\nbash_timeout_secs = 31"),
			"following section patched in place: {merged}"
		);
		let parsed = parse_config_text(&merged).expect("merged parses");
		assert_eq!(parsed.patch.tools_bash_timeout_secs, Some(31));
	}

	#[test]
	fn append_system_prompt_explicit_clear_renders_sentinel() {
		let existing = "[context]\nmax_file_bytes = 4096\nappend_system_prompt = \"be terse\"\n";
		let mut patch = AppConfigPatch::default();
		patch.context_append_system_prompt = Some(None);
		let merged = merge_patch_into_text(existing, &patch_table(&patch));
		assert!(merged.contains("append_system_prompt = \"\""), "clear rendered: {merged}");
		assert!(!merged.contains("be terse"), "old prompt gone: {merged}");
		assert!(merged.contains("max_file_bytes = 4096"), "sibling kept: {merged}");
		let parsed = parse_config_text(&merged).expect("merged parses");
		let mut config = AppConfig::default();
		config.apply_patch(&parsed.patch);
		assert!(
			config
				.context_append_system_prompt
				.as_deref()
				.is_none_or(str::is_empty),
			"reload leaves no configured prompt: {:?}",
			config.context_append_system_prompt
		);
		// The raw `""` sentinel from config.patch also survives a merge.
		let raw = parse_config_text("[context]\nappend_system_prompt = \"\"\n").expect("raw");
		let merged = merge_patch_into_text(existing, &patch_table(&raw.patch));
		assert!(merged.contains("append_system_prompt = \"\""), "raw clear rendered: {merged}");
		assert!(!merged.contains("be terse"), "old prompt gone: {merged}");
	}

	#[test]
	fn project_path_is_strict_root() {
		assert_eq!(project_config_path(Path::new("/ws")), PathBuf::from("/ws/.aragent/config.toml"));
	}
}
