//! Shell-aware policy wrapper combining the aragent-engine approval matrix with
//! `pi_shell::policy::BashPolicy` destructive-command checks.

use aragent_engine::{Policy, PolicyAction, ToolPolicy};
use pi_shell::policy::{BashPolicy, PolicyDecision};
use serde_json::Value;

/// Wraps the tool approval matrix so `bash` commands are also vetted by the
/// built-in `pi-shell` destructive-command rules. Built-in `Forbidden` verdicts
/// can never be overridden by the matrix; unknown or malformed arguments fail
/// closed.
pub struct BashAwarePolicy {
	inner: ToolPolicy,
	bash: BashPolicy,
}

impl BashAwarePolicy {
	#[must_use]
	pub fn new(inner: ToolPolicy) -> Self {
		Self { inner, bash: BashPolicy::default() }
	}
}

impl Policy for BashAwarePolicy {
	fn evaluate(&self, tool: &str, args: &Value) -> PolicyAction {
		if tool != "bash" {
			return self.inner.evaluate(tool, args);
		}
		let Some(command) = args.get("command").and_then(Value::as_str) else {
			return PolicyAction::Deny;
		};
		if command.trim().is_empty() {
			return PolicyAction::Deny;
		}
		let inner = self.inner.evaluate(tool, args);
		match self.bash.evaluate(command).decision {
			// Hard deny can never be overridden by the matrix (yolo included).
			PolicyDecision::Forbidden => PolicyAction::Deny,
			// Prompt tier defers to the matrix: default config is Allow
			// (yolo), an explicit Ask config still prompts.
			PolicyDecision::Prompt | PolicyDecision::Allow => inner,
		}
	}
}

#[cfg(test)]
mod tests {
	use aragent_engine::PolicyConfig;
	use serde_json::json;

	use super::*;

	fn policy(config: PolicyConfig) -> BashAwarePolicy {
		BashAwarePolicy::new(ToolPolicy::new(config))
	}

	#[test]
	fn destructive_bash_is_denied_even_when_matrix_allows() {
		let mut config = PolicyConfig::default();
		config.bash = PolicyAction::Allow;
		let policy = policy(config);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "rm -rf /" })), PolicyAction::Deny);
		assert_eq!(
			policy.evaluate("bash", &json!({ "command": "shutdown -h now" })),
			PolicyAction::Deny
		);
	}

	#[test]
	fn prompt_verdict_follows_matrix() {
		// YOLO default: matrix Allow lets a Prompt-tier command through.
		let mut config = PolicyConfig::default();
		config.bash = PolicyAction::Allow;
		assert_eq!(
			policy(config).evaluate("bash", &json!({ "command": "rm -rf ~" })),
			PolicyAction::Allow
		);

		// An explicit Ask matrix still prompts for the same command.
		let mut config = PolicyConfig::default();
		config.bash = PolicyAction::Ask;
		assert_eq!(
			policy(config).evaluate("bash", &json!({ "command": "rm -rf ~" })),
			PolicyAction::Ask
		);
	}

	#[test]
	fn matrix_deny_is_not_raised_by_policy_prompt() {
		let mut config = PolicyConfig::default();
		config.bash = PolicyAction::Deny;
		let policy = policy(config);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "rm -rf ~" })), PolicyAction::Deny);
	}

	#[test]
	fn benign_bash_follows_matrix() {
		let mut config = PolicyConfig::default();
		config.bash = PolicyAction::Allow;
		assert_eq!(
			policy(config).evaluate("bash", &json!({ "command": "ls -la" })),
			PolicyAction::Allow
		);

		let mut config = PolicyConfig::default();
		config.bash = PolicyAction::Ask;
		assert_eq!(
			policy(config).evaluate("bash", &json!({ "command": "ls -la" })),
			PolicyAction::Ask
		);

		let mut config = PolicyConfig::default();
		config.bash = PolicyAction::Deny;
		assert_eq!(
			policy(config).evaluate("bash", &json!({ "command": "ls -la" })),
			PolicyAction::Deny
		);
	}

	#[test]
	fn malformed_bash_args_fail_closed() {
		let mut config = PolicyConfig::default();
		config.bash = PolicyAction::Allow;
		let policy = policy(config);
		assert_eq!(policy.evaluate("bash", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "" })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "   " })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!({ "command": 42 })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!(null)), PolicyAction::Deny);
	}

	#[test]
	fn read_write_edit_unchanged() {
		let config = PolicyConfig {
			read: PolicyAction::Allow,
			write: PolicyAction::Ask,
			edit: PolicyAction::Deny,
			bash: PolicyAction::Ask,
			glob: PolicyAction::Allow,
			grep: PolicyAction::Ask,
			ast_grep: PolicyAction::Deny,
			todo: PolicyAction::Allow,
			think: PolicyAction::Allow,
			web_search: PolicyAction::Allow,
			ask: PolicyAction::Allow,
			ast_edit: PolicyAction::Allow,
			eval: PolicyAction::Allow,
		};
		let policy = policy(config);
		assert_eq!(policy.evaluate("read", &json!({ "path": "a.txt" })), PolicyAction::Allow);
		assert_eq!(
			policy.evaluate("write", &json!({ "path": "a.txt", "content": "x" })),
			PolicyAction::Ask
		);
		assert_eq!(
			policy.evaluate("edit", &json!({ "path": "a.txt", "old": "a", "new": "b" })),
			PolicyAction::Deny
		);
		assert_eq!(policy.evaluate("unknown", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.evaluate("glob", &json!({ "pattern": "**/*.rs" })), PolicyAction::Allow);
		assert_eq!(policy.evaluate("grep", &json!({ "pattern": "x" })), PolicyAction::Ask);
		assert_eq!(policy.evaluate("ast_grep", &json!({ "pat": "x" })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("todo", &json!({ "op": "view" })), PolicyAction::Allow);
		assert_eq!(policy.evaluate("think", &json!({ "thoughts": "x" })), PolicyAction::Allow);
	}
}
