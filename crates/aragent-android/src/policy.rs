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

	/// Vet one `eval` cell (py only — the only language this host
	/// wires). Deny tier (never overridden, YOLO included): `rm -rf`
	/// of a root-ish target outside literals, and `rmtree`/`os.remove`/
	/// `os.unlink`/`Path.unlink` of a root-ish literal. Prompt tier:
	/// subprocess spawning (`os.system`, `subprocess.*`, …) and
	/// dynamic `eval`/`exec`/`compile`/`__import__`/deletion
	/// arguments — raised to `Ask` unless the matrix already denies
	/// (the eval matrix default is `Allow`, so deferring to it would
	/// make this tier toothless). Everything else follows the matrix.
	fn evaluate_eval(&self, args: &Value) -> PolicyAction {
		let Some(code) = args.get("code").and_then(Value::as_str) else {
			return PolicyAction::Deny;
		};
		if code.trim().is_empty() {
			return PolicyAction::Deny;
		}
		if let Some(language) = args.get("language") {
			if language.as_str() != Some("py") {
				return PolicyAction::Deny;
			}
		}
		let inner = self.inner.evaluate("eval", args);
		let stripped = strip_string_literals(code);
		let squashed: String = stripped.chars().filter(|ch| !ch.is_whitespace()).collect();
		let deny = ["rm-rf/", "rm-rf/*", "rm-rf~", "rm-rf$HOME", "rm-fr/", "rm-fr/*"]
			.iter()
			.any(|pattern| squashed.contains(pattern))
			|| rootish_literal_arg(code, &["rmtree(", "os.remove(", "os.unlink(", ".unlink("]);
		if deny {
			return PolicyAction::Deny;
		}
		let prompt = squashed.contains("os.system(")
			|| squashed.contains("os.popen(")
			|| squashed.contains("os.exec")
			|| squashed.contains("os.spawn")
			|| squashed.contains("subprocess.")
			|| squashed.contains("pty.spawn(")
			|| ["eval(", "exec(", "compile(", "__import__("]
				.iter()
				.any(|name| dynamic_call_arg(&squashed, name))
			|| ["rmtree(", "os.remove(", "os.unlink(", ".unlink("]
				.iter()
				.any(|name| dynamic_call_arg(&squashed, name));
		if prompt {
			return if inner == PolicyAction::Deny {
				PolicyAction::Deny
			} else {
				PolicyAction::Ask
			};
		}
		inner
	}
}

impl Policy for BashAwarePolicy {
	fn evaluate(&self, tool: &str, args: &Value) -> PolicyAction {
		// `eval` cells are vetted like `bash` (android-side impl, engine
		// matrix tier unchanged): destructive patterns hard-deny,
		// subprocess/dynamic-exec patterns prompt, malformed args
		// fail closed.
		if tool == "eval" {
			return self.evaluate_eval(args);
		}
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

/// Root-ish literal targets for destructive deletions: removing any of
/// these guts the filesystem/home/workspace parent rather than a
/// project-local path.
fn is_rootish_literal(value: &str) -> bool {
	matches!(
		value,
		"/" | "/*" | "~" | "~/" | "$HOME" | "${HOME}" | "/data" | "/sdcard" | "." | ".." | "../"
	) || value.starts_with("~/")
}

/// Replace every string literal (quotes included) with `""` and blank
/// comments, so pattern scans see code shape only. Heuristic limits:
/// f-string `{...}` expressions are stripped with their literal,
/// adjacent-literal concatenation (`"rm" "tree"`) and
/// `getattr(os, "system")`-style indirection are not reconstructed —
/// the dynamic-`eval`/`exec` prompt tier is the backstop for those.
fn strip_string_literals(code: &str) -> String {
	let chars: Vec<char> = code.chars().collect();
	let mut out = String::with_capacity(code.len());
	let mut index = 0;
	while index < chars.len() {
		let ch = chars[index];
		if ch == '#' {
			while index < chars.len() && chars[index] != '\n' {
				out.push(' ');
				index += 1;
			}
			continue;
		}
		if ch == '"' || ch == '\'' {
			out.push_str("\"\"");
			let triple = index + 2 < chars.len() && chars[index + 1] == ch && chars[index + 2] == ch;
			index += if triple { 3 } else { 1 };
			while index < chars.len() {
				if chars[index] == '\\' {
					index += 2;
					continue;
				}
				if triple {
					if chars[index] == ch
						&& index + 2 < chars.len()
						&& chars[index + 1] == ch
						&& chars[index + 2] == ch
					{
						index += 3;
						break;
					}
				} else if chars[index] == ch {
					index += 1;
					break;
				} else if chars[index] == '\n' {
					break;
				}
				index += 1;
			}
			continue;
		}
		out.push(ch);
		index += 1;
	}
	out
}

/// True when any `name(` call takes a root-ish string-literal first
/// argument in the original code.
fn rootish_literal_arg(code: &str, names: &[&str]) -> bool {
	for name in names {
		let mut rest = code;
		while let Some(at) = rest.find(name) {
			let arg = rest[at + name.len()..].trim_start();
			if let Some(quote) = arg.chars().next().filter(|c| *c == '"' || *c == '\'') {
				let body = &arg[quote.len_utf8()..];
				if let Some(end) = body.find(quote)
					&& is_rootish_literal(&body[..end])
				{
					return true;
				}
			}
			rest = &rest[at + name.len()..];
		}
	}
	false
}

/// True when a `name(` call in whitespace-squashed, literal-stripped
/// code takes a non-literal (dynamic) first argument: after stripping,
/// a literal argument starts with `""`, anything else is a name/expr.
fn dynamic_call_arg(squashed: &str, name: &str) -> bool {
	let mut rest = squashed;
	while let Some(at) = rest.find(name) {
		let arg = &rest[at + name.len()..];
		if !arg.starts_with('"') {
			return true;
		}
		rest = &rest[at + name.len()..];
	}
	false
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

	fn eval_policy(eval: PolicyAction) -> BashAwarePolicy {
		let mut config = PolicyConfig::default();
		config.eval = eval;
		policy(config)
	}

	#[test]
	fn benign_eval_follows_matrix_even_with_destructive_words_in_literals() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("print(1)"), PolicyAction::Allow);
		// Destructive text inside a string literal is data, not code.
		assert_eq!(eval("print(\"rm -rf /\")"), PolicyAction::Allow);
		assert_eq!(eval("note = 'os.system(ls)'"), PolicyAction::Allow);
		assert_eq!(eval("eval(\"1 + 1\")"), PolicyAction::Allow);
		// A matrix Ask still applies to benign code.
		let policy = eval_policy(PolicyAction::Ask);
		assert_eq!(
			policy.evaluate("eval", &json!({ "language": "py", "code": "print(1)" })),
			PolicyAction::Ask
		);
	}

	#[test]
	fn eval_subprocess_and_dynamic_exec_prompt_even_under_yolo() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("import os; os.system(cmd)"), PolicyAction::Ask);
		assert_eq!(eval("import subprocess; subprocess.run(cmd)"), PolicyAction::Ask);
		assert_eq!(eval("eval(user_input)"), PolicyAction::Ask);
		assert_eq!(eval("exec(user_input)"), PolicyAction::Ask);
		assert_eq!(eval("shutil.rmtree(target)"), PolicyAction::Ask);
		// Matrix Deny is not softened to Ask by the prompt tier.
		let policy = eval_policy(PolicyAction::Deny);
		assert_eq!(
			policy.evaluate("eval", &json!({ "language": "py", "code": "import os; os.system(cmd)" })),
			PolicyAction::Deny
		);
	}

	#[test]
	fn eval_rootish_deletion_denied_even_under_yolo() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("import shutil; shutil.rmtree(\"/\")"), PolicyAction::Deny);
		assert_eq!(eval("import shutil; shutil.rmtree('~')"), PolicyAction::Deny);
		assert_eq!(eval("import os; os.remove(\"/\")"), PolicyAction::Deny);
		// Project-local literal deletion is not in the deny tier.
		assert_eq!(eval("import shutil; shutil.rmtree(\"build\")"), PolicyAction::Allow);
	}

	#[test]
	fn malformed_eval_args_fail_closed() {
		let policy = eval_policy(PolicyAction::Allow);
		assert_eq!(policy.evaluate("eval", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.evaluate("eval", &json!({ "code": "" })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("eval", &json!({ "code": "   " })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("eval", &json!({ "code": 42 })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("eval", &json!(null)), PolicyAction::Deny);
		assert_eq!(
			policy.evaluate("eval", &json!({ "language": "js", "code": "print(1)" })),
			PolicyAction::Deny
		);
	}
}
