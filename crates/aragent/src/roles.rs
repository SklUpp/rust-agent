//! Model roles and role metadata (`packages/coding-agent/src/config/model-roles.ts`
//! and the role half of `model-resolver.ts`).
//!
//! This module is the canonical home for the *pure* role rules: alias syntax
//! (`@role`, the legacy `pi/role`, and the bare `*` default), `:thinking`
//! suffixes, configured-role expansion (including cross-role aliases and the
//! default-inheritance rules for `smol`/`slow`/`designer`), the bundled
//! `priority.json` chains, and the role metadata that `modelTags` overrides.
//!
//! Two deliberate properties:
//!
//! * It is catalog-free. Role resolution only produces ordered *patterns*; the
//!   caller intersects them with the live catalog, exactly like the TypeScript
//!   `resolveModelRoleValue` returns patterns that `parseModelPattern` matches.
//! * It is cheap. No allocation happens on the alias-recognition path beyond
//!   the returned pattern list, so it is safe to call on every turn.
//!
//! The runtime's own copy of these rules is being retired in favour of this
//! module; until that lands, both must agree, so the tests here pin the same
//! behaviours the runtime unit tests pin.

use std::collections::{BTreeMap, HashSet};

use crate::config::Config;

/// Canonical prefix for a configured model role selector.
pub const MODEL_ROLE_ALIAS_PREFIX: &str = "@";
/// Legacy prefix accepted for backwards-compatible role selectors.
pub const LEGACY_MODEL_ROLE_ALIAS_PREFIX: &str = "pi/";
/// Shorthand selector for the default model role.
pub const DEFAULT_MODEL_ROLE_ALIAS: &str = "*";

/// Built-in role ids, in the order the model selector shows them.
pub const MODEL_ROLE_IDS: [&str; 10] = [
	"default", "smol", "slow", "vision", "plan", "designer", "commit", "tiny", "task", "advisor",
];

/// Automatic session-title generation tries these roles in order, then the
/// active model (`utils/title-generator.ts#getTitleModel`).
pub const TITLE_ROLE_CHAIN: [&str; 3] = ["tiny", "commit", "smol"];

/// Thinking selectors accepted after `:` in a model pattern.
const THINKING_SELECTORS: [&str; 9] =
	["inherit", "auto", "off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// Roles with no `priority.json` chain of their own reuse another role's list.
/// The advisor stays a distinct strong model (never inherits the primary), and
/// `tiny` reuses the fast chain so an unset tiny role resolves like `smol`.
fn priority_alias(role: &str) -> &str {
	match role {
		"advisor" => "slow",
		"tiny" => "smol",
		other => other,
	}
}

/// Roles that inherit the configured default before falling back to their own
/// priority chain (`shouldInheritDefaultBeforePriority`).
fn should_inherit_default(role: &str) -> bool {
	matches!(role, "smol" | "slow" | "designer")
}

/// Format a model role as its canonical selector.
#[must_use]
pub fn format_role_alias(role: &str) -> String {
	format!("{MODEL_ROLE_ALIAS_PREFIX}{role}")
}

/// Configured metadata for one role (`modelTags` entry).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelTag {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub name:   Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub color:  Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub hidden: Option<bool>,
}

/// Effective role metadata for selector/help rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleInfo {
	/// Short selector tag (`DEFAULT`, `SMOL`, ...); `None` for custom roles.
	pub tag:    Option<String>,
	pub name:   String,
	pub color:  Option<String>,
	pub hidden: bool,
}

/// Built-in role metadata (`MODEL_ROLES`).
fn builtin_role_info(role: &str) -> Option<RoleInfo> {
	let (tag, name, color) = match role {
		"default" => ("DEFAULT", "Default", "success"),
		"smol" => ("SMOL", "Fast", "warning"),
		"slow" => ("SLOW", "Thinking", "accent"),
		"vision" => ("VISION", "Vision", "error"),
		"plan" => ("PLAN", "Architect", "muted"),
		"designer" => ("DESIGNER", "Designer", "muted"),
		"commit" => ("COMMIT", "Commit", "dim"),
		"tiny" => ("TINY", "Tiny", "dim"),
		"task" => ("TASK", "Subtask", "muted"),
		"advisor" => ("ADVISOR", "Advisor", "accent"),
		_ => return None,
	};
	Some(RoleInfo {
		tag: Some(tag.to_string()),
		name: name.to_string(),
		color: Some(color.to_string()),
		hidden: false,
	})
}

/// Known role ids: built-ins first, then custom roles introduced by configured
/// assignments or tags (`getKnownRoleIds`). Hidden built-ins are skipped.
#[must_use]
pub fn known_role_ids(config: &Config) -> Vec<String> {
	let mut roles: Vec<String> = Vec::with_capacity(MODEL_ROLE_IDS.len() + config.model_tags.len());
	for role in MODEL_ROLE_IDS {
		if builtin_role_info(role).is_some_and(|info| !info.hidden) {
			roles.push(role.to_string());
		}
	}
	for role in config.model_roles.keys().chain(config.model_tags.keys()) {
		if !roles.iter().any(|known| known == role) {
			roles.push(role.clone());
		}
	}
	roles
}

/// Role metadata for a built-in or custom role; configured `modelTags` win
/// field-by-field over the built-in defaults (`getRoleInfo`).
#[must_use]
pub fn role_info(role: &str, config: &Config) -> RoleInfo {
	let builtin = builtin_role_info(role);
	if let Some(configured) = config.model_tags.get(role) {
		return RoleInfo {
			tag:    builtin.as_ref().and_then(|info| info.tag.clone()),
			name:   configured
				.name
				.clone()
				.filter(|name| !name.trim().is_empty())
				.or_else(|| builtin.as_ref().map(|info| info.name.clone()))
				.unwrap_or_else(|| role.to_string()),
			color:  configured
				.color
				.clone()
				.filter(|color| !color.trim().is_empty())
				.or_else(|| builtin.as_ref().and_then(|info| info.color.clone())),
			hidden: configured
				.hidden
				.or_else(|| builtin.as_ref().map(|info| info.hidden))
				.unwrap_or(false),
		};
	}
	builtin.unwrap_or_else(|| RoleInfo {
		tag:    None,
		name:   role.to_string(),
		color:  Some("muted".to_string()),
		hidden: false,
	})
}

/// Split a trailing `:thinking` selector, matching `splitThinkingSuffix`: the
/// colon must sit after `min_colon_index`, the suffix must be at least two
/// characters, and it must be a unique prefix of a known selector.
fn split_thinking(model: &str, min_colon_index: isize) -> (&str, Option<&'static str>) {
	let Some(colon) = model.rfind(':') else {
		return (model, None);
	};
	if (colon as isize) <= min_colon_index {
		return (model, None);
	}
	let suffix = &model[colon + 1..];
	if suffix.len() < 2 {
		return (model, None);
	}
	let mut matches = THINKING_SELECTORS
		.iter()
		.filter(|selector| selector.starts_with(suffix))
		.copied();
	let Some(selector) = matches.next() else {
		return (model, None);
	};
	if matches.next().is_some() {
		return (model, None);
	}
	(&model[..colon], Some(selector))
}

fn is_known_role(role: &str, configured: &BTreeMap<String, String>) -> bool {
	MODEL_ROLE_IDS.contains(&role) || configured.contains_key(role)
}

/// Recognize `@role`, legacy `pi/role`, `*`, and a bare configured role,
/// returning the role and an optional `:thinking` suffix.
#[must_use]
pub fn role_alias(
	value: &str,
	configured: &BTreeMap<String, String>,
) -> Option<(String, Option<&'static str>)> {
	let value = value.trim();
	let prefix_len = if value == DEFAULT_MODEL_ROLE_ALIAS || value.starts_with("*:") {
		0
	} else if value.starts_with(MODEL_ROLE_ALIAS_PREFIX) {
		1
	} else if value.starts_with(LEGACY_MODEL_ROLE_ALIAS_PREFIX) {
		3
	} else {
		// Bare configured role (`--model slow`): only an explicitly configured,
		// non-empty key is an alias; everything else stays a literal model id.
		let (base, suffix) = split_thinking(value, -1);
		let configured_role = configured.get(base).is_some_and(|role| !role.trim().is_empty());
		if !configured_role {
			return None;
		}
		return Some((base.to_string(), suffix));
	};
	let (base, suffix) = split_thinking(value, prefix_len as isize);
	let candidate = if base == DEFAULT_MODEL_ROLE_ALIAS {
		"default"
	} else {
		base.get(prefix_len..)?
	};
	if candidate.is_empty() || !is_known_role(candidate, configured) {
		return None;
	}
	Some((candidate.to_string(), suffix))
}

fn split_pattern_list(value: &str) -> Vec<String> {
	value
		.split(',')
		.map(str::trim)
		.filter(|pattern| !pattern.is_empty())
		.map(str::to_string)
		.collect()
}

fn priority_json() -> &'static serde_json::Value {
	static PRIORITY_JSON: std::sync::LazyLock<serde_json::Value> = std::sync::LazyLock::new(|| {
		serde_json::from_str(include_str!(
			"../../../packages/coding-agent/src/priority.json"
		))
		.unwrap_or(serde_json::Value::Null)
	});
	&PRIORITY_JSON
}

/// Built-in priority patterns for a role, following [`priority_alias`].
fn role_priority_defaults(role: &str) -> Vec<String> {
	priority_json()
		.get(priority_alias(role))
		.and_then(serde_json::Value::as_array)
		.map(|patterns| {
			patterns
				.iter()
				.filter_map(|pattern| pattern.as_str().map(str::to_string))
				.collect()
		})
		.unwrap_or_default()
}

fn configured_role(config: &Config, role: &str) -> Option<String> {
	config
		.model_roles
		.get(role)
		.map(|value| value.trim())
		.filter(|value| !value.is_empty())
		.map(str::to_string)
}

fn role_patterns(
	config: &Config,
	role: &str,
	visited: &mut HashSet<String>,
) -> std::result::Result<Vec<String>, String> {
	if !visited.insert(role.to_string()) {
		return Err(format!("model role cycle while resolving '@{role}'"));
	}
	let configured = configured_role(config, role);
	let mut patterns = if let Some(configured) = configured {
		split_pattern_list(&configured)
	} else if role == "advisor"
		&& let Some(slow) = configured_role(config, "slow")
	{
		// The advisor defaults to the slow chain but never inherits the primary.
		split_pattern_list(&slow)
	} else if should_inherit_default(role) {
		match configured_role(config, "default") {
			Some(default) => inherited_default(config, role, &default, visited)?,
			None => role_priority_defaults(role),
		}
	} else {
		role_priority_defaults(role)
	};
	if patterns.is_empty() {
		patterns = role_priority_defaults(role);
	}

	let mut resolved = Vec::new();
	for pattern in patterns {
		if let Some((alias, suffix)) = role_alias(&pattern, &config.model_roles) {
			let mut branch = visited.clone();
			if let Ok(mut nested) = role_patterns(config, &alias, &mut branch) {
				if !nested.is_empty() {
					if let Some(level) = suffix {
						nested = nested
							.into_iter()
							.map(|pattern| format!("{pattern}:{level}"))
							.collect();
					}
					resolved.extend(nested);
					continue;
				}
			}
		}
		resolved.push(pattern);
	}
	Ok(resolved)
}

fn inherited_default(
	config: &Config,
	role: &str,
	default_value: &str,
	visited: &HashSet<String>,
) -> std::result::Result<Vec<String>, String> {
	let mut resolved = Vec::new();
	for pattern in split_pattern_list(default_value) {
		let (base, level) = split_thinking(&pattern, 0);
		if let Some((alias, _)) = role_alias(base, &config.model_roles) {
			if alias == role {
				// `modelRoles.default = "@smol"` must not loop back.
				let defaults = role_priority_defaults(role);
				resolved.extend(defaults.into_iter().map(|default| match level {
					Some(level) => format!("{default}:{level}"),
					None => default,
				}));
				continue;
			}
			if !visited.contains(&alias) {
				let mut branch = visited.clone();
				if let Ok(nested) = role_patterns(config, &alias, &mut branch) {
					if !nested.is_empty() {
						resolved.extend(nested);
						continue;
					}
				}
			}
		}
		resolved.push(pattern);
	}
	Ok(resolved)
}

fn default_patterns(config: &Config, default_model: Option<&str>) -> Vec<String> {
	for candidate in [default_model, config.default_model.as_deref()] {
		let Some(candidate) = candidate.map(str::trim).filter(|value| !value.is_empty()) else {
			continue;
		};
		if let Some((role, suffix)) = role_alias(candidate, &config.model_roles) {
			let mut visited = HashSet::new();
			if let Ok(mut patterns) = role_patterns(config, &role, &mut visited) {
				if !patterns.is_empty() {
					if let Some(level) = suffix {
						patterns = patterns
							.into_iter()
							.map(|pattern| format!("{pattern}:{level}"))
							.collect();
					}
					return patterns;
				}
			}
			continue;
		}
		let patterns = split_pattern_list(candidate);
		if !patterns.is_empty() {
			return patterns;
		}
	}
	Vec::new()
}

/// Expand one raw selector to ordered candidate patterns, mirroring the
/// runtime's `model_patterns`: aliases expand through configured roles and the
/// bundled priority chains; a literal model passes through unchanged.
///
/// # Errors
///
/// Fails on an empty selector, a configured role cycle, or a role with no
/// resolvable model and no default.
pub fn model_patterns(
	config: &Config,
	raw: &str,
	default_model: Option<&str>,
) -> std::result::Result<Vec<String>, String> {
	let raw = raw.trim();
	if raw.is_empty() {
		return Err("empty model pattern".to_string());
	}
	let Some((role, suffix)) = role_alias(raw, &config.model_roles) else {
		return Ok(vec![raw.to_string()]);
	};
	let mut visited = HashSet::new();
	let mut patterns = role_patterns(config, &role, &mut visited)?;
	if patterns.is_empty() {
		patterns = default_patterns(config, default_model);
	} else if let Some(level) = suffix {
		patterns = patterns
			.into_iter()
			.map(|pattern| format!("{pattern}:{level}"))
			.collect();
	}
	if patterns.is_empty() {
		return Err(format!(
			"model role '@{role}' has no resolvable model and no default model is set"
		));
	}
	Ok(patterns)
}

/// Expand a list of selectors to concrete patterns (`resolveConfiguredModelPatterns`).
/// Selectors that expand to nothing are dropped rather than surfaced literally,
/// so an unset alias never becomes a bogus model id.
#[must_use]
pub fn configured_patterns(config: &Config, selectors: &[String]) -> Vec<String> {
	let mut out = Vec::new();
	for selector in selectors {
		if let Ok(resolved) = model_patterns(config, selector, None) {
			out.extend(resolved);
		}
	}
	out
}

/// Role named by a raw selector before expansion (`resolveExplicitModelRole`):
/// `@smol:high` -> `smol`, `*` -> `default`, a literal id -> `None`.
///
/// Spawn paths take this together with the expanded patterns so a child's
/// retry-fallback chain stays keyed to the role the caller actually named.
#[must_use]
pub fn explicit_role(config: &Config, raw: &str) -> Option<String> {
	role_alias(raw, &config.model_roles).map(|(role, _)| role)
}

/// First candidate pattern for one role selector, or `None` when the role
/// resolves to nothing (`resolveRoleModel`).
#[must_use]
pub fn resolve_role_model(config: &Config, raw: &str) -> Option<String> {
	model_patterns(config, raw, None).ok().and_then(|mut patterns| {
		if patterns.is_empty() {
			None
		} else {
			Some(patterns.remove(0))
		}
	})
}

/// Resolve the first role in `roles` that has a configured assignment
/// (`resolveRoleSelection`). Returns `(role, first pattern)`.
#[must_use]
pub fn resolve_role_selection(config: &Config, roles: &[&str]) -> Option<(String, String)> {
	for role in roles {
		let Some(configured) = configured_role(config, role) else {
			continue;
		};
		if let Ok(patterns) = model_patterns(config, &configured, None)
			&& let Some(first) = patterns.into_iter().next()
		{
			return Some(((*role).to_string(), first));
		}
	}
	None
}

/// Patterns for automatic session titles: the first configured role in
/// [`TITLE_ROLE_CHAIN`], otherwise the active model (`getTitleModel`).
#[must_use]
pub fn title_patterns(config: &Config, current_model: Option<&str>) -> Vec<String> {
	if let Some((_, pattern)) = resolve_role_selection(config, &TITLE_ROLE_CHAIN) {
		return vec![pattern];
	}
	current_model
		.map(str::trim)
		.filter(|model| !model.is_empty())
		.map(|model| vec![model.to_string()])
		.unwrap_or_default()
}

/// Patterns for compaction: the configured target when one is present (a role
/// alias expands, a `provider/id` or bare id passes through), otherwise the
/// current model. Mirrors `resolveCompactionConfiguredTarget` on the pattern
/// level: the caller intersects the result with the live catalog.
#[must_use]
pub fn compaction_patterns(
	config: &Config,
	configured_target: Option<&str>,
	current_model: &str,
) -> Vec<String> {
	let Some(target) = configured_target.map(str::trim).filter(|value| !value.is_empty()) else {
		return vec![current_model.to_string()];
	};
	let patterns = configured_patterns(config, &[target.to_string()]);
	if patterns.is_empty() {
		vec![target.to_string()]
	} else {
		patterns
	}
}

/// Patterns for a subagent (`resolveAgentModelPatterns`).
///
/// Precedence: the agent's own model list wins unless it is a session-inherited
/// selector (`default`, `@default`, `*`, `pi/default`), in which case the active
/// model is inherited. `@task` is *not* an inherit selector: it resolves the
/// `task` role, whose unset default is the primary chain.
#[must_use]
pub fn task_patterns(
	config: &Config,
	agent_model: &[String],
	active_model: Option<&str>,
	default_model: Option<&str>,
) -> Vec<String> {
	let mut requested: Vec<String> = agent_model
		.iter()
		.flat_map(|pattern| split_pattern_list(pattern))
		.collect();
	if requested.len() == 1 && is_session_inherited(&requested[0]) {
		requested.clear();
	}
	if requested.is_empty() {
		for candidate in [active_model, default_model, config.default_model.as_deref()] {
			let Some(candidate) = candidate.map(str::trim).filter(|value| !value.is_empty()) else {
				continue;
			};
			if let Ok(patterns) = model_patterns(config, candidate, None)
				&& !patterns.is_empty()
			{
				return patterns;
			}
		}
		return Vec::new();
	}
	configured_patterns(config, &requested)
}

fn is_session_inherited(value: &str) -> bool {
	matches!(
		value.trim(),
		"default" | "@default" | "*" | "pi/default"
	)
}

/// Role id behind a pattern (`@smol:high` -> `smol`), for child metadata.
#[must_use]
pub fn role_of(pattern: &str) -> Option<String> {
	let trimmed = pattern.trim();
	let role = if let Some(role) = trimmed.strip_prefix(MODEL_ROLE_ALIAS_PREFIX) {
		role
	} else if let Some(role) = trimmed.strip_prefix(LEGACY_MODEL_ROLE_ALIAS_PREFIX) {
		role
	} else if trimmed == DEFAULT_MODEL_ROLE_ALIAS || trimmed.starts_with("*:") {
		return Some("default".to_string());
	} else {
		return None;
	};
	Some(role.split(':').next().unwrap_or(role).to_ascii_lowercase())
}

/// System prompt used by automatic title generation (`title-generator.ts`).
pub const TITLE_SYSTEM_PROMPT: &str = "You name coding sessions. Reply with the title only, wrapped in a single <title>...</title> element. Use 3-6 words, no quotes, no trailing punctuation, no markdown.";

/// User prompt for automatic title generation: the first user message, capped
/// so a pasted file cannot dominate the request.
#[must_use]
pub fn title_prompt(first_message: &str) -> String {
	const MAX_PROMPT_CHARS: usize = 4_000;
	let text = first_message.trim();
	let mut prompt = String::with_capacity(text.len().min(MAX_PROMPT_CHARS) + 32);
	prompt.push_str("First user message:\n");
	if text.chars().count() <= MAX_PROMPT_CHARS {
		prompt.push_str(text);
	} else {
		prompt.extend(text.chars().take(MAX_PROMPT_CHARS));
		prompt.push('…');
	}
	prompt
}

/// Extract and sanitize the title from a model reply (`generateSessionTitle`):
/// prefer the `<title>` marker, strip thinking envelopes, collapse whitespace,
/// drop wrapping quotes/punctuation, and cap the visible length.
#[must_use]
pub fn normalize_generated_title(raw: &str) -> Option<String> {
	let mut text = raw.trim().to_string();
	if text.is_empty() {
		return None;
	}
	// Thinking envelopes are never part of the visible title.
	for (open, close) in [("<think", "</think>"), ("<thinking", "</thinking>"), ("<reasoning", "</reasoning>")] {
		while let Some(start) = text.find(open) {
			let Some(end_rel) = text[start..].find(close) else {
				break;
			};
			let end = start + end_rel + close.len();
			text.replace_range(start..end, " ");
		}
	}
	if let Some(start) = text.find("<title>") {
		let after = &text[start + "<title>".len()..];
		if let Some(end) = after.find("</title>") {
			let candidate = after[..end].trim();
			if !candidate.is_empty() {
				text = candidate.to_string();
			}
		}
	}
	let text = text
		.split_whitespace()
		.collect::<Vec<_>>()
		.join(" ");
	let text = text.trim_matches(|ch: char| {
		matches!(ch, '"' | '\'' | '`' | '*' | '#' | '.' | ',' | ':' | ';' | '!' | '?')
			|| ch.is_whitespace()
	});
	if text.is_empty() {
		return None;
	}
	const MAX_TITLE_CHARS: usize = 80;
	let title: String = text.chars().take(MAX_TITLE_CHARS).collect();
	(!title.is_empty()).then_some(title)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn make_config(roles: &[(&str, &str)], default: Option<&str>) -> Config {
		let mut config = Config::default();
		for (role, pattern) in roles {
			config.model_roles.insert((*role).to_string(), (*pattern).to_string());
		}
		config.default_model = default.map(str::to_string);
		config
	}

	#[test]
	fn alias_forms_and_thinking_suffixes() {
		let configured = BTreeMap::new();
		assert_eq!(
			role_alias("@smol", &configured),
			Some(("smol".to_string(), None))
		);
		assert_eq!(
			role_alias("pi/slow:high", &configured),
			Some(("slow".to_string(), Some("high")))
		);
		assert_eq!(
			role_alias("*:auto", &configured),
			Some(("default".to_string(), Some("auto")))
		);
		assert_eq!(role_alias("*", &configured).map(|(role, _)| role), Some("default".to_string()));
		// Unknown alias and literal ids stay literal.
		assert_eq!(role_alias("@nope", &configured), None);
		assert_eq!(role_alias("anthropic/claude:high", &configured), None);
		// A bare role is an alias only when configured.
		let mut configured = BTreeMap::new();
		configured.insert("smol".to_string(), "x/y".to_string());
		assert_eq!(
			role_alias("smol:low", &configured),
			Some(("smol".to_string(), Some("low")))
		);
		assert_eq!(role_alias("slow", &configured), None);
	}

	#[test]
	fn configured_role_expands_and_keeps_suffix() {
		let config = make_config(&[("smol", "vendor/fast"), ("commit", "vendor/commit")], None);
		assert_eq!(
			model_patterns(&config, "@smol", None).unwrap(),
			vec!["vendor/fast".to_string()]
		);
		assert_eq!(
			model_patterns(&config, "@smol:xhigh", None).unwrap(),
			vec!["vendor/fast:xhigh".to_string()]
		);
		assert_eq!(
			model_patterns(&config, "@commit:max", None).unwrap(),
			vec!["vendor/commit:max".to_string()]
		);
	}

	#[test]
	fn default_inheritance_only_for_smol_slow_designer() {
		let config = make_config(&[("default", "vendor/primary")], None);
		assert_eq!(
			model_patterns(&config, "@slow", None).unwrap(),
			vec!["vendor/primary".to_string()]
		);
		// `plan` has no priority chain and does not inherit the default.
		assert!(model_patterns(&config, "@plan", None).is_err());
	}

	#[test]
	fn self_alias_default_does_not_loop() {
		let config = make_config(&[("default", "@smol")], None);
		let patterns = model_patterns(&config, "@smol", None).unwrap();
		assert_eq!(patterns, role_priority_defaults("smol"));
	}

	#[test]
	fn missing_role_without_default_errors() {
		let config = Config::default();
		let error = model_patterns(&config, "@plan", None).unwrap_err();
		assert!(error.contains("no resolvable model"), "{error}");
	}

	#[test]
	fn advisor_defaults_to_slow_chain_but_never_inherits_default() {
		let mut config = make_config(&[("default", "vendor/primary")], None);
		config.model_roles.insert("advisor".to_string(), String::new());
		let patterns = model_patterns(&config, "@advisor", None).unwrap();
		assert_eq!(patterns, role_priority_defaults("slow"));
		let slow_cfg = make_config(&[("slow", "vendor/slow")], None);
		assert_eq!(
			model_patterns(&slow_cfg, "@advisor", None).unwrap(),
			vec!["vendor/slow".to_string()]
		);
	}

	#[test]
	fn title_chain_prefers_tiny_then_commit_then_smol() {
		let config = make_config(&[("commit", "vendor/commit")], None);
		assert_eq!(
			title_patterns(&config, Some("vendor/current")),
			vec!["vendor/commit".to_string()]
		);
		let tiny_cfg = make_config(&[("tiny", "vendor/tiny"), ("commit", "vendor/commit")], None);
		assert_eq!(
			title_patterns(&tiny_cfg, Some("vendor/current")),
			vec!["vendor/tiny".to_string()]
		);
		let config = Config::default();
		assert_eq!(
			title_patterns(&config, Some("vendor/current")),
			vec!["vendor/current".to_string()]
		);
		assert!(title_patterns(&config, None).is_empty());
	}

	#[test]
	fn compaction_prefers_configured_target_then_current() {
		let config = make_config(&[("smol", "vendor/fast")], None);
		assert_eq!(
			compaction_patterns(&config, Some("@smol"), "vendor/current"),
			vec!["vendor/fast".to_string()]
		);
		assert_eq!(
			compaction_patterns(&config, Some("vendor/big"), "vendor/current"),
			vec!["vendor/big".to_string()]
		);
		assert_eq!(
			compaction_patterns(&config, None, "vendor/current"),
			vec!["vendor/current".to_string()]
		);
	}

	#[test]
	fn task_patterns_inherit_only_session_selectors() {
		let config = make_config(&[("task", "vendor/worker"), ("smol", "vendor/fast")], Some("vendor/default"));
		assert_eq!(
			task_patterns(&config, &["@task".to_string()], Some("vendor/active"), None),
			vec!["vendor/worker".to_string()]
		);
		assert_eq!(
			task_patterns(&config, &["*".to_string()], Some("vendor/active"), None),
			vec!["vendor/active".to_string()]
		);
		assert_eq!(
			task_patterns(&config, &["@default".to_string()], None, None),
			vec!["vendor/default".to_string()]
		);
		assert_eq!(
			task_patterns(&config, &["@smol:high".to_string()], None, None),
			vec!["vendor/fast:high".to_string()]
		);
		assert_eq!(
			task_patterns(&config, &[], Some("vendor/active"), None),
			vec!["vendor/active".to_string()]
		);
	}

	#[test]
	fn role_metadata_overrides_builtins() {
		let mut config = Config::default();
		config.model_tags.insert(
			"plan".to_string(),
			ModelTag {
				name:   Some("Planner".to_string()),
				color:  Some("error".to_string()),
				hidden: Some(true),
			},
		);
		let info = role_info("plan", &config);
		assert_eq!(info.name, "Planner");
		assert_eq!(info.color.as_deref(), Some("error"));
		assert_eq!(info.tag.as_deref(), Some("PLAN"));
		assert!(info.hidden);
		// Upstream `getKnownRoleIds` re-adds any role named by `modelTags`,
		// even a hidden built-in, so a tagged role stays selectable.
		assert!(known_role_ids(&config).iter().any(|role| role == "plan"));
		assert_eq!(role_info("custom", &config).name, "custom");
	}

	#[test]
	fn explicit_role_survives_before_expansion() {
		let mut config = make_config(&[("smol", "vendor/fast")], None);
		assert_eq!(explicit_role(&config, "@smol:high").as_deref(), Some("smol"));
		assert_eq!(explicit_role(&config, "*").as_deref(), Some("default"));
		assert_eq!(explicit_role(&config, "pi/advisor").as_deref(), Some("advisor"));
		assert_eq!(explicit_role(&config, "vendor/fast"), None);
		config.model_roles.insert("custom".to_string(), "vendor/custom".to_string());
		assert_eq!(explicit_role(&config, "custom").as_deref(), Some("custom"));
	}

	#[test]
	fn titles_are_extracted_and_capped() {
		assert_eq!(
			normalize_generated_title("<title>Fix login redirect</title>"),
			Some("Fix login redirect".to_string())
		);
		assert_eq!(
			normalize_generated_title("  \"Refactor the parser.\"  "),
			Some("Refactor the parser".to_string())
		);
		assert_eq!(
			normalize_generated_title("<thinking>secret</thinking>Parse JSON errors"),
			Some("Parse JSON errors".to_string())
		);
		assert_eq!(normalize_generated_title("   "), None);
		let long = "word ".repeat(40);
		assert!(normalize_generated_title(&long).unwrap().chars().count() <= 80);
	}

	#[test]
	fn title_prompt_caps_pasted_text() {
		let prompt = title_prompt(&"x".repeat(10_000));
		assert!(prompt.starts_with("First user message:"));
		assert!(prompt.chars().count() < 5_000);
	}
}
