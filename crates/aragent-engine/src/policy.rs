use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ports::Policy;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PolicyAction {
	Allow,
	Ask,
	Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfig {
	pub read: PolicyAction,
	pub write: PolicyAction,
	pub edit: PolicyAction,
	pub bash: PolicyAction,
	pub glob: PolicyAction,
	pub grep: PolicyAction,
	pub ast_grep: PolicyAction,
	pub todo: PolicyAction,
	pub think: PolicyAction,
	pub web_search: PolicyAction,
	pub ask: PolicyAction,
	pub ast_edit: PolicyAction,
	pub eval: PolicyAction,
}

impl Default for PolicyConfig {
	fn default() -> Self {
		// YOLO by default (user decision 2026-12-22): every tool is allowed
		// without an approval prompt. Hard denies stay outside this matrix
		// (BashAwarePolicy Forbidden verdicts, malformed args); an explicit
		// PolicyConfig can still re-enable Ask/Deny per tool.
		Self {
			read:     PolicyAction::Allow,
			write:    PolicyAction::Allow,
			edit:     PolicyAction::Allow,
			bash:     PolicyAction::Allow,
			glob:     PolicyAction::Allow,
			grep:     PolicyAction::Allow,
			ast_grep: PolicyAction::Allow,
			todo:     PolicyAction::Allow,
			think:    PolicyAction::Allow,
			web_search: PolicyAction::Allow,
			ask:        PolicyAction::Allow,
			ast_edit:   PolicyAction::Allow,
			eval:       PolicyAction::Allow,
		}
	}
}

#[derive(Debug, Clone)]
pub struct ToolPolicy {
	config: PolicyConfig,
}

impl ToolPolicy {
	#[must_use]
	pub const fn new(config: PolicyConfig) -> Self {
		Self { config }
	}

	#[must_use]
	pub const fn config(&self) -> &PolicyConfig {
		&self.config
	}
}

impl Policy for ToolPolicy {
	fn evaluate(&self, tool: &str, _args: &Value) -> PolicyAction {
		match tool {
			"read" => self.config.read,
			"write" => self.config.write,
			"edit" => self.config.edit,
			"bash" => self.config.bash,
			"glob" => self.config.glob,
			"grep" => self.config.grep,
			"ast_grep" => self.config.ast_grep,
			"todo" => self.config.todo,
			"think" => self.config.think,
			"web_search" => self.config.web_search,
			"ask" => self.config.ask,
			"ast_edit" => self.config.ast_edit,
			"eval" => self.config.eval,
			_ => PolicyAction::Deny,
		}
	}
}
