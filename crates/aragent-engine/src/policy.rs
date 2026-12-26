use std::{collections::HashMap, sync::RwLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ports::Policy;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PolicyAction {
	#[default]
	Allow,
	Ask,
	Deny,
}

/// Tools with a policy entry: the matrix `default` applies to these,
/// and only these, unless an explicit `overrides` entry names the
/// tool. Unknown names without an override deny (fail closed), the
/// behavior the old per-tool matrix pinned — the engine registry
/// gate rejects unknown tools before policy on the live path, but
/// direct `evaluate` callers (tests, host wrappers) must never see
/// an unknown tool silently allowed by a permissive default.
const KNOWN_TOOLS: [&str; 14] = [
	"read",
	"write",
	"edit",
	"apply_patch",
	"bash",
	"glob",
	"grep",
	"ast_grep",
	"todo",
	"think",
	"web_search",
	"ask",
	"ast_edit",
	"eval",
];

/// Approval matrix: one `default` action for every known tool, plus
/// per-tool `overrides` that win over it. Serialized as
/// `{"default": ..., "overrides": {...}}`; a missing field falls
/// back to the YOLO default (allow, no overrides).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PolicyConfig {
	pub default: PolicyAction,
	pub overrides: HashMap<String, PolicyAction>,
}

impl Default for PolicyConfig {
	fn default() -> Self {
		// YOLO by default (user decision 2026-12-22): every known tool
		// is allowed without an approval prompt. Hard denies stay
		// outside this matrix (BashAwarePolicy Forbidden verdicts,
		// malformed args, unknown tools); an explicit override or a
		// non-Allow default can still re-enable Ask/Deny per tool.
		Self { default: PolicyAction::Allow, overrides: HashMap::new() }
	}
}

impl PolicyConfig {
	/// Effective action for `tool` under this snapshot: an explicit
	/// override wins, known tools fall back to `default`, and
	/// unknown tools without an override deny.
	#[must_use]
	pub fn action_for(&self, tool: &str) -> PolicyAction {
		if let Some(action) = self.overrides.get(tool) {
			return *action;
		}
		if KNOWN_TOOLS.contains(&tool) {
			self.default
		} else {
			PolicyAction::Deny
		}
	}
}

/// Live policy handle: the config sits behind an `RwLock` so hosts
/// can retune the matrix at runtime (`set_override` /
/// `remove_override` / `replace_config`) while `evaluate` snapshots
/// the effective action under a brief read lock.
#[derive(Debug)]
pub struct ToolPolicy {
	config: RwLock<PolicyConfig>,
}

impl Clone for ToolPolicy {
	fn clone(&self) -> Self {
		Self::new(self.config())
	}
}

impl ToolPolicy {
	#[must_use]
	pub fn new(config: PolicyConfig) -> Self {
		Self { config: RwLock::new(config) }
	}

	/// Owned snapshot of the current config; mutating the returned
	/// value does not affect the live policy.
	#[must_use]
	pub fn config(&self) -> PolicyConfig {
		self.config
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	/// Pin one tool's action, overriding `default` until removed.
	pub fn set_override(&self, tool: impl Into<String>, action: PolicyAction) {
		self.config
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.overrides
			.insert(tool.into(), action);
	}

	/// Drop one tool's override, returning it to the `default`
	/// action (or the unknown-tool deny when no default applies).
	pub fn remove_override(&self, tool: &str) -> Option<PolicyAction> {
		self.config
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.overrides
			.remove(tool)
	}

	/// Replace the whole matrix atomically.
	pub fn replace_config(&self, config: PolicyConfig) {
		*self.config.write().unwrap_or_else(std::sync::PoisonError::into_inner) = config;
	}
}

impl Policy for ToolPolicy {
	fn evaluate(&self, tool: &str, _args: &Value) -> PolicyAction {
		// Snapshot under the read lock; the guard is dropped at the
		// end of this statement-expression scope (never held across
		// an await — `evaluate` is synchronous).
		let config = self.config.read().unwrap_or_else(std::sync::PoisonError::into_inner);
		config.action_for(tool)
	}
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	fn config_with(tool: &str, action: PolicyAction) -> PolicyConfig {
		let mut config = PolicyConfig::default();
		config.overrides.insert(tool.to_string(), action);
		config
	}

	#[test]
	fn default_allows_known_tools_and_denies_unknown() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		for tool in KNOWN_TOOLS {
			assert_eq!(policy.evaluate(tool, &json!({})), PolicyAction::Allow, "{tool}");
		}
		assert_eq!(policy.evaluate("unknown", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.evaluate("", &json!({})), PolicyAction::Deny);
	}

	#[test]
	fn override_wins_over_default_in_both_directions() {
		let allow_default = ToolPolicy::new(config_with("bash", PolicyAction::Ask));
		assert_eq!(allow_default.evaluate("bash", &json!({})), PolicyAction::Ask);
		assert_eq!(allow_default.evaluate("read", &json!({})), PolicyAction::Allow);

		let deny_default = ToolPolicy::new(PolicyConfig {
			default: PolicyAction::Deny,
			overrides: HashMap::from([("read".to_string(), PolicyAction::Allow)]),
		});
		assert_eq!(deny_default.evaluate("read", &json!({})), PolicyAction::Allow);
		assert_eq!(deny_default.evaluate("bash", &json!({})), PolicyAction::Deny);
		// Unknown tools deny even under an Allow default, but an
		// explicit override for the name is honored.
		assert_eq!(
			ToolPolicy::new(PolicyConfig::default()).evaluate("custom", &json!({})),
			PolicyAction::Deny
		);
		assert_eq!(
			ToolPolicy::new(config_with("custom", PolicyAction::Allow))
				.evaluate("custom", &json!({})),
			PolicyAction::Allow
		);
	}

	#[test]
	fn setters_retune_live_policy_and_config_snapshots_are_owned() {
		let policy = ToolPolicy::new(PolicyConfig::default());
		policy.set_override("write", PolicyAction::Deny);
		assert_eq!(policy.evaluate("write", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.config().overrides["write"], PolicyAction::Deny);

		assert_eq!(policy.remove_override("write"), Some(PolicyAction::Deny));
		assert_eq!(policy.remove_override("write"), None);
		assert_eq!(policy.evaluate("write", &json!({})), PolicyAction::Allow);

		// The snapshot is owned: mutating it must not leak back.
		let mut snapshot = policy.config();
		snapshot.overrides.insert("read".to_string(), PolicyAction::Deny);
		assert_eq!(policy.evaluate("read", &json!({})), PolicyAction::Allow);

		policy.replace_config(PolicyConfig {
			default: PolicyAction::Deny,
			overrides: HashMap::new(),
		});
		assert_eq!(policy.evaluate("read", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.config().default, PolicyAction::Deny);
	}

	#[test]
	fn config_serializes_as_default_plus_overrides_and_parses_defaults() {
		let config = config_with("bash", PolicyAction::Ask);
		let value = serde_json::to_value(&config).expect("serialize");
		assert_eq!(value["default"], "allow");
		assert_eq!(value["overrides"]["bash"], "ask");

		let parsed: PolicyConfig =
			serde_json::from_str(r#"{"default":"deny","overrides":{"read":"allow"}}"#)
				.expect("parse");
		assert_eq!(parsed.default, PolicyAction::Deny);
		assert_eq!(parsed.overrides["read"], PolicyAction::Allow);

		let empty: PolicyConfig = serde_json::from_str("{}").expect("empty object parses");
		assert_eq!(empty, PolicyConfig::default());
	}
}
