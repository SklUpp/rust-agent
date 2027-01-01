//! Shell-aware policy wrapper combining the aragent-engine approval
//! matrix with honest-YOLO rails.
//!
//! Semantics (owner table, ATT-27/2.1):
//! - **Yolo**: only `permissions.deny_commands` (token-boundary match on
//!   bash/eval command text) and `tool_overrides`/matrix can deny. Every
//!   hardcoded Ask/Deny floor (pi-shell Forbidden, git rails, protected-write)
//!   returns Allow. `deny_commands = []` is absolute freedom.
//! - **Accept/Prompt**: the same hardcoded floors stay, but Deny floors
//!   downgrade to Ask (the user decides); the only hard Deny sources are
//!   `ReadOnly` mode and explicit user `deny_commands` / `tool_overrides`.
//! - **ReadOnly**: matrix denies mutating tools; deny_commands still applies on
//!   top.
//!
//! Eval is judged by the matrix plus the same token-boundary
//! `deny_commands` scan as bash (no string/comment awareness).

use aragent_engine::{
	AppConfig, CallSubject, ParsedArgs, PermissionMode, Policy, PolicyAction, ToolPolicy,
	deny_command_matches, is_configured_protected_path,
};
use pi_shell::policy::{BashPolicy, PolicyDecision};
use serde_json::Value;

/// Wraps the tool approval matrix with shell command inspection.
/// `mode`/`deny_commands` mirror the live `AppConfig` permissions
/// section; hosts refresh them via [`Self::apply_app_config`] on
/// config reload (and `set_permission_mode` keeps them in sync).
pub struct BashAwarePolicy {
	inner:         ToolPolicy,
	bash:          BashPolicy,
	mode:          std::sync::RwLock<PermissionMode>,
	deny_commands: std::sync::RwLock<Vec<String>>,
	protected:     std::sync::RwLock<Vec<String>>,
}

impl std::fmt::Debug for BashAwarePolicy {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("BashAwarePolicy")
			.field("inner", &self.inner)
			.field("mode", &self.mode())
			.finish_non_exhaustive()
	}
}

impl BashAwarePolicy {
	#[must_use]
	pub fn new(inner: ToolPolicy) -> Self {
		Self {
			inner,
			bash: BashPolicy::default(),
			mode: std::sync::RwLock::new(PermissionMode::Yolo),
			deny_commands: std::sync::RwLock::new(aragent_engine::default_deny_commands()),
			protected: std::sync::RwLock::new(aragent_engine::default_protected_paths()),
		}
	}

	/// Policy seeded from an `AppConfig`: inner matrix and shell
	/// rails both read the permissions section.
	#[must_use]
	pub fn from_app_config(app: &AppConfig) -> Self {
		let policy = Self::new(ToolPolicy::from_app_config(app));
		policy.apply_app_config(app);
		policy
	}

	/// Refresh mode/deny/protected from an effective config
	/// (host reload path). The inner policy must already carry
	/// the same permissions via `ToolPolicy::apply_permissions`.
	pub fn apply_app_config(&self, app: &AppConfig) {
		*self
			.mode
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = app.permissions_mode;
		*self
			.deny_commands
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = app.permissions_deny_commands.clone();
		*self
			.protected
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = app.permissions_protected_paths.clone();
		self.inner.apply_permissions(app);
	}

	fn mode(&self) -> PermissionMode {
		*self
			.mode
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn deny_list(&self) -> Vec<String> {
		self
			.deny_commands
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	fn protected_list(&self) -> Vec<String> {
		self
			.protected
			.read()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
	}

	fn command_denied(&self, command: &str) -> bool {
		deny_command_matches(command, &self.deny_list())
	}

	/// Downgrade a hardcoded Deny floor to Ask outside Yolo and
	/// ReadOnly-matrix denies (ReadOnly never reaches here with a
	/// Deny floor because the matrix already denies).
	fn floor(&self, action: PolicyAction, inner: PolicyAction) -> PolicyAction {
		match self.mode() {
			PermissionMode::Yolo => inner,
			_ => inner.restrictive(if action == PolicyAction::Deny {
				PolicyAction::Ask
			} else {
				action
			}),
		}
	}

	fn evaluate_eval(&self, args: &Value) -> PolicyAction {
		let Some(code) = args.get("code").and_then(Value::as_str) else {
			return PolicyAction::Deny;
		};
		if code.trim().is_empty() {
			return PolicyAction::Deny;
		}
		if let Some(language) = args.get("language")
			&& language.as_str() != Some("py")
		{
			return PolicyAction::Deny;
		}
		let inner = self.inner.evaluate("eval", args);
		if self.command_denied(code) {
			return PolicyAction::Deny;
		}
		inner
	}

	fn evaluate_bash_command(&self, command: &str, inner: PolicyAction) -> PolicyAction {
		if command.trim().is_empty() {
			return PolicyAction::Deny;
		}
		// deny_commands is the only hard deny in every mode.
		if self.command_denied(command) {
			return PolicyAction::Deny;
		}
		if self.mode() == PermissionMode::Yolo {
			return inner;
		}
		// Accept/Prompt rails: git hard rules and pi-shell tiers
		// floor at Ask (Deny floors downgrade to Ask via `floor`).
		if let Some(action) = bash_git_action(command) {
			if self.bash.evaluate(command).decision == PolicyDecision::Forbidden {
				return self.floor(PolicyAction::Deny, inner);
			}
			return self.floor(action, inner);
		}
		match self.bash.evaluate(command).decision {
			PolicyDecision::Forbidden => self.floor(PolicyAction::Deny, inner),
			PolicyDecision::Prompt => inner.restrictive(PolicyAction::Ask),
			PolicyDecision::Allow => {
				if bash_protected_write(command, &self.protected_list()) {
					inner.restrictive(PolicyAction::Ask)
				} else {
					inner
				}
			},
		}
	}

	/// Typed `git` tool rail: `reset --hard` and force-push to
	/// `main`/`HEAD` Deny-floor; force-push elsewhere Ask-floor.
	/// Yolo drops both (returned `inner`); other modes Ask.
	fn git_guard_action(&self, args: &Value) -> Option<PolicyAction> {
		fn collect(value: &Value, tokens: &mut Vec<String>) {
			match value {
				Value::String(text) => tokens.extend(text.split_whitespace().map(str::to_string)),
				Value::Array(items) => items.iter().for_each(|item| collect(item, tokens)),
				Value::Object(map) => map.values().for_each(|item| collect(item, tokens)),
				_ => {},
			}
		}
		let op = ["op", "operation", "command"]
			.iter()
			.find_map(|key| args.get(*key).and_then(Value::as_str));
		let mut tokens = Vec::new();
		if let Some(op) = op {
			tokens.extend(op.split_whitespace().skip(1).map(str::to_string));
		}
		if let Some(raw_args) = args.get("args") {
			collect(raw_args, &mut tokens);
		} else if let Some(map) = args.as_object() {
			for (key, value) in map {
				if !matches!(key.as_str(), "op" | "operation" | "command") {
					collect(value, &mut tokens);
				}
			}
		}
		let Some(op) = op else {
			let has = |token: &str| tokens.iter().any(|candidate| candidate == token);
			if has("reset") && has("--hard") {
				return Some(PolicyAction::Deny);
			}
			if let Some(pos) = tokens.iter().position(|token| token == "push")
				&& let Some(action) = forced_push_action(&tokens[pos + 1..])
			{
				return Some(action);
			}
			return None;
		};
		match op.split_whitespace().next().unwrap_or("") {
			"reset" if tokens.iter().any(|token| token == "--hard") => Some(PolicyAction::Deny),
			"push" => forced_push_action(&tokens),
			_ => None,
		}
	}

	fn apply_git_guard(&self, args: &Value, inner: PolicyAction) -> PolicyAction {
		match self.git_guard_action(args) {
			Some(action) => self.floor(action, inner),
			None => inner,
		}
	}
}

impl Policy for BashAwarePolicy {
	fn mode(&self) -> PermissionMode {
		BashAwarePolicy::mode(self)
	}

	fn set_permission_mode(&self, mode: PermissionMode) -> Result<(), String> {
		*self
			.mode
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = mode;
		self.inner.apply_mode(mode);
		Ok(())
	}

	fn record_allow_always(&self, patterns: &[String]) {
		self.inner.record_allow_always(patterns);
	}

	fn allow_always_matches(&self, subjects: &[CallSubject]) -> bool {
		self.inner.allow_always_matches(subjects)
	}

	fn clear_allow_always(&self) {
		self.inner.clear_allow_always();
	}

	fn protected_floor(&self, subjects: &[CallSubject]) -> bool {
		self.inner.protected_floor(subjects)
	}

	fn apply_permissions(&self, app: &AppConfig) {
		self.apply_app_config(app);
	}

	fn denial_hint(&self, tool: &str, args: &Value) -> Option<&'static str> {
		if tool == "eval" {
			let Some(code) = args.get("code").and_then(Value::as_str) else {
				return Some("eval requires a code string");
			};
			if code.trim().is_empty() {
				return Some("eval requires non-empty code");
			}
			if let Some(language) = args.get("language")
				&& language.as_str() != Some("py")
			{
				return Some("eval only supports language \"py\"");
			}
			if self.command_denied(code) {
				return Some("code matches permissions.deny_commands");
			}
		}
		if tool == "bash" {
			let Some(command) = args.get("command").and_then(Value::as_str) else {
				return Some("bash requires a command string");
			};
			if command.trim().is_empty() {
				return Some("bash requires a non-empty command");
			}
			if self.command_denied(command) {
				return Some("command matches permissions.deny_commands");
			}
		}
		self.inner.denial_hint(tool, args)
	}

	fn evaluate(&self, tool: &str, args: &Value) -> PolicyAction {
		if tool == "eval" {
			return self.evaluate_eval(args);
		}
		if tool == "git" {
			let inner = self.inner.evaluate(tool, args);
			return self.apply_git_guard(args, inner);
		}
		if tool != "bash" {
			return self.inner.evaluate(tool, args);
		}
		let Some(command) = args.get("command").and_then(Value::as_str) else {
			return PolicyAction::Deny;
		};
		let inner = self.inner.evaluate(tool, args);
		self.evaluate_bash_command(command, inner)
	}

	fn evaluate_subjects_parsed_known(
		&self,
		subjects: &[CallSubject],
		parsed: &ParsedArgs,
		raw_args: &Value,
		known: bool,
	) -> PolicyAction {
		let mut acc = if self.protected_floor(subjects) {
			PolicyAction::Ask
		} else {
			PolicyAction::Allow
		};
		let mut seen: Vec<&str> = Vec::new();
		for (index, subject) in subjects.iter().enumerate() {
			if seen.contains(&subject.tool.as_str()) {
				continue;
			}
			seen.push(subject.tool.as_str());
			let action = if subject.tool == "git" {
				let inner = self.inner.evaluate_subjects_parsed_known(
					&subjects[index..=index],
					parsed,
					raw_args,
					known,
				);
				self.apply_git_guard(raw_args, inner)
			} else if matches!(subject.tool.as_str(), "bash" | "eval") {
				self.evaluate_parsed(&subject.tool, parsed, raw_args)
			} else {
				self.inner.evaluate_subjects_parsed_known(
					&subjects[index..=index],
					parsed,
					raw_args,
					known,
				)
			};
			acc = acc.restrictive(action);
			if acc == PolicyAction::Deny {
				break;
			}
		}
		acc
	}

	fn evaluate_parsed(&self, tool: &str, parsed: &ParsedArgs, raw_args: &Value) -> PolicyAction {
		match (tool, parsed) {
			("eval", ParsedArgs::Eval { code, .. }) => {
				let inner = self.inner.evaluate("eval", raw_args);
				if code.trim().is_empty() {
					return PolicyAction::Deny;
				}
				if self.command_denied(code) {
					return PolicyAction::Deny;
				}
				inner
			},
			("bash", ParsedArgs::Bash { command, .. }) => {
				let inner = self.inner.evaluate("bash", raw_args);
				self.evaluate_bash_command(command, inner)
			},
			_ => self.evaluate(tool, raw_args),
		}
	}
}

/// True when a ref name is `main`, `HEAD`, or `refs/heads/main`.
fn is_main_ref(name: &str) -> bool {
	matches!(name, "main" | "HEAD" | "refs/heads/main")
}

/// True when the refspec destination (after the last `:`) is
/// `main`/`HEAD`/`refs/heads/main`, covering `main`, `HEAD:main`,
/// `src:main`, `+src:main`.
fn refspec_targets_main(spec: &str) -> bool {
	let spec = spec.trim_start_matches('+');
	spec.rsplit(':').next().is_some_and(is_main_ref)
}

/// True when a `--force-with-lease=<spec>` ref (before `:`) targets
/// `main`/`HEAD`/`refs/heads/main`.
fn lease_spec_targets_main(spec: &str) -> bool {
	spec
		.trim_start_matches('+')
		.split(':')
		.next()
		.is_some_and(is_main_ref)
}

/// Action for a forced `git push` given the tokens after `push`:
/// `Some(Deny)` when forcing `main`/`HEAD`/`refs/heads/main`,
/// `Some(Ask)` for any other forced push, `None` when not forced.
fn forced_push_action(tokens: &[String]) -> Option<PolicyAction> {
	let mut force = false;
	let mut push_all = false;
	let mut nonflags: Vec<&str> = Vec::new();
	for token in tokens {
		let token = token.as_str();
		if token == "--all" || token == "--mirror" {
			push_all = true;
		} else if token == "--force" || token == "--force-with-lease" {
			force = true;
		} else if let Some(spec) = token.strip_prefix("--force-with-lease=") {
			force = true;
			if lease_spec_targets_main(spec) {
				return Some(PolicyAction::Deny);
			}
		} else if token.starts_with('-') && !token.starts_with("--") && token[1..].contains('f') {
			force = true;
		} else if !token.starts_with('-') {
			if token.starts_with('+') {
				force = true;
			}
			nonflags.push(token);
		}
	}
	if !force {
		return None;
	}
	if push_all {
		return Some(PolicyAction::Deny);
	}
	let refspecs: &[&str] = if nonflags.len() == 1 {
		&nonflags
	} else {
		nonflags.get(1..).unwrap_or(&[])
	};
	Some(if refspecs.iter().any(|spec| refspec_targets_main(spec)) {
		PolicyAction::Deny
	} else {
		PolicyAction::Ask
	})
}

/// Subcommand token after `git` and its index, skipping git-global
/// options that take a value (`-C`, `-c`, `--git-dir`, `--work-tree`,
/// `--namespace`) as well as their argument.
fn git_subcommand(segment: &[String], mut index: usize) -> Option<(&str, usize)> {
	while index < segment.len() {
		let token = segment[index].as_str();
		if matches!(token, "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace") {
			index += 2;
		} else if token.starts_with('-') {
			index += 1;
		} else {
			return Some((token, index));
		}
	}
	None
}

/// Bash git rail: `git reset --hard` / force-push segments.
/// Outside Yolo these floor at Ask (Deny downgrades via
/// [`BashAwarePolicy::floor`]).
fn bash_git_action(command: &str) -> Option<PolicyAction> {
	use pi_shell::policy::inspect;
	let inspection = inspect(command)?;
	let mut action = None;
	for segment in inspection.segments() {
		let argv = segment.argv();
		for start in 0..argv.len() {
			if argv[start].rsplit('/').next() != Some("git") {
				continue;
			}
			let Some((subcommand, at)) = git_subcommand(argv, start + 1) else {
				continue;
			};
			let found = match subcommand {
				"reset" => argv[at + 1..]
					.iter()
					.any(|token| token == "--hard")
					.then_some(PolicyAction::Deny),
				"push" => forced_push_action(&argv[at + 1..]),
				_ => None,
			};
			if let Some(found) = found {
				if found == PolicyAction::Deny {
					return Some(PolicyAction::Deny);
				}
				action = Some(PolicyAction::Ask);
			}
		}
	}
	action
}

/// Write-shaped shell use of a configured protected path: redirect
/// targets and copy/move-style commands (plus `dd of=`, `sed -i`).
/// Reads (`cat .github/workflows/ci.yml`) stay unprotected.
fn bash_protected_write(command: &str, globs: &[String]) -> bool {
	use pi_shell::policy::inspect;
	fn protected(token: &str, globs: &[String]) -> bool {
		is_configured_protected_path(token, globs)
	}
	let Some(inspection) = inspect(command) else {
		return false;
	};
	if inspection
		.redirects()
		.iter()
		.any(|target| protected(target, globs))
	{
		return true;
	}
	for segment in inspection.segments() {
		let mut writey = false;
		let mut saw_sed = false;
		for token in segment.argv() {
			if matches!(
				token.as_str(),
				"cp" | "mv" | "rm" | "unlink" | "install" | "tee" | "rsync" | "ln" | "dd" | "truncate"
			) {
				writey = true;
			}
			if token == "sed" {
				saw_sed = true;
			}
			if saw_sed && token.starts_with("-i") {
				writey = true;
			}
			if let Some(target) = token.strip_prefix("of=")
				&& protected(target, globs)
			{
				return true;
			}
			if writey && protected(token, globs) {
				return true;
			}
		}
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

	fn config_with(tool: &str, action: PolicyAction) -> PolicyConfig {
		let mut config = PolicyConfig::default();
		config.overrides.insert(tool.to_string(), action);
		config
	}

	fn app_with(mode: PermissionMode) -> AppConfig {
		AppConfig { permissions_mode: mode, ..AppConfig::default() }
	}

	#[test]
	fn yolo_denies_only_via_deny_commands_and_matrix() {
		// Honest YOLO: the pi-shell Forbidden tier no longer denies;
		// the configured deny list does (token boundaries).
		let yolo_policy = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Yolo));
		assert_eq!(
			yolo_policy.evaluate("bash", &json!({ "command": "rm -rf ~" })),
			PolicyAction::Allow
		);
		assert_eq!(
			yolo_policy.evaluate("bash", &json!({ "command": "shutdown -h now" })),
			PolicyAction::Deny
		);
		assert_eq!(
			yolo_policy.evaluate("bash", &json!({ "command": "mkfs.ext4 /dev/sda" })),
			PolicyAction::Deny
		);
		assert_eq!(
			yolo_policy.evaluate("bash", &json!({ "command": "git push --force origin main" })),
			PolicyAction::Allow
		);
		assert_eq!(
			yolo_policy.evaluate("bash", &json!({ "command": "printf x > .github/workflows/ci.yml" })),
			PolicyAction::Allow
		);
		// Matrix overrides still bind tools.
		let denied = policy(config_with("bash", PolicyAction::Deny));
		assert_eq!(denied.evaluate("bash", &json!({ "command": "ls" })), PolicyAction::Deny);
	}

	#[test]
	fn yolo_deny_commands_empty_is_absolute_freedom() {
		let mut app = app_with(PermissionMode::Yolo);
		app.permissions_deny_commands.clear();
		let policy = BashAwarePolicy::from_app_config(&app);
		assert_eq!(
			policy.evaluate("bash", &json!({ "command": "shutdown -h now" })),
			PolicyAction::Allow
		);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "rm -rf /" })), PolicyAction::Allow);
		assert_eq!(
			policy.evaluate("eval", &json!({ "language": "py", "code": "import os; os.remove('/')" })),
			PolicyAction::Allow
		);
	}

	#[test]
	fn yolo_deny_commands_token_boundaries() {
		let policy = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Yolo));
		// Substrings inside longer tokens never trip the guard.
		assert_eq!(
			policy.evaluate("bash", &json!({ "command": "echo mkfs.rs" })),
			PolicyAction::Allow
		);
		assert_eq!(
			policy.evaluate("bash", &json!({ "command": "ls shutdown.log" })),
			PolicyAction::Allow
		);
		assert_eq!(
			policy.evaluate("eval", &json!({ "language": "py", "code": "print('mkfs.rs')" })),
			PolicyAction::Allow
		);
		// Whole-token command names deny in bash and eval alike.
		assert_eq!(
			policy.evaluate("bash", &json!({ "command": "mkfs /dev/sda" })),
			PolicyAction::Deny
		);
		assert_eq!(
			policy.evaluate(
				"eval",
				&json!({ "language": "py", "code": "__import__('os').system('shutdown -h now')" })
			),
			PolicyAction::Deny
		);
		// Edge spellings of the same catastrophic commands must
		// not slip the token matcher: variant flags, glob root,
		// path-qualified binaries, and wrapper prefixes.
		for command in [
			"mkfs.ext4 /dev/sda",
			"/sbin/mkfs.btrfs /dev/sda",
			"rm -rf /",
			"rm -fr /",
			"rm -f -r /",
			"rm -rf /*",
			"rm -rf /tmp/..",
			"sudo rm -rf /",
			"dd if=/dev/zero of=/dev/sda",
		] {
			assert_eq!(
				policy.evaluate("bash", &json!({ "command": command })),
				PolicyAction::Deny,
				"{command}"
			);
		}
		// …while ordinary paths and lookalikes stay allowed.
		for command in ["rm -rf /home/user/build", "rm -rf ./target", "echo rm -rf /notes"] {
			assert_eq!(
				policy.evaluate("bash", &json!({ "command": command })),
				PolicyAction::Allow,
				"{command}"
			);
		}
	}

	#[test]
	fn accept_prompt_rails_ask_instead_of_deny() {
		let policy = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Accept));
		// `rm -rf /` is a default deny_commands pattern, so it
		// hard-Denies in every mode; other Forbidden-tier commands
		// Ask (user decides).
		assert_eq!(policy.evaluate("bash", &json!({ "command": "rm -rf /" })), PolicyAction::Deny);
		assert_eq!(
			policy.evaluate("bash", &json!({ "command": "rm -rf /home/user" })),
			PolicyAction::Ask
		);
		assert_eq!(
			policy.evaluate("bash", &json!({ "command": "git push --force origin main" })),
			PolicyAction::Ask
		);
		assert_eq!(
			policy.evaluate("bash", &json!({ "command": "git reset --hard" })),
			PolicyAction::Ask
		);
		assert_eq!(
			policy.evaluate("bash", &json!({ "command": "printf x > .github/workflows/ci.yml" })),
			PolicyAction::Ask
		);
		// deny_commands still hard-denies in Accept.
		assert_eq!(
			policy.evaluate("bash", &json!({ "command": "shutdown -h now" })),
			PolicyAction::Deny
		);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "ls -la" })), PolicyAction::Ask);
	}

	#[test]
	fn readonly_matrix_denies_mutations() {
		let policy = BashAwarePolicy::from_app_config(&app_with(PermissionMode::ReadOnly));
		assert_eq!(policy.evaluate("bash", &json!({ "command": "ls" })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("read", &json!({ "path": "a.txt" })), PolicyAction::Allow);
		assert_eq!(
			policy.evaluate("write", &json!({ "path": "a.txt", "content": "x" })),
			PolicyAction::Deny
		);
	}

	#[test]
	fn malformed_args_fail_closed() {
		let policy = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Yolo));
		assert_eq!(policy.evaluate("bash", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "" })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "   " })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!({ "command": 42 })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("eval", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.evaluate("eval", &json!({ "code": "" })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("eval", &json!({ "code": 42 })), PolicyAction::Deny);
		assert_eq!(
			policy.evaluate("eval", &json!({ "language": "js", "code": "print(1)" })),
			PolicyAction::Deny
		);
	}

	#[test]
	fn eval_follows_matrix_and_deny_commands() {
		let policy = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Yolo));
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("print(1)"), PolicyAction::Allow);
		assert_eq!(eval("import os; os.system('id')"), PolicyAction::Allow);
		// Destructive-looking code is judged by deny_commands
		// tokens only (no string/comment awareness).
		assert_eq!(eval("import shutil; shutil.rmtree(\"/\")"), PolicyAction::Allow);
		assert_eq!(eval("__import__('os').system('shutdown -h now')"), PolicyAction::Deny);
		let ask = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Prompt));
		assert_eq!(
			ask.evaluate("eval", &json!({ "language": "py", "code": "print(1)" })),
			PolicyAction::Ask
		);
	}

	#[test]
	fn denial_hint_reports_shell_and_matrix_denies() {
		let yolo = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Yolo));
		assert_eq!(
			yolo.denial_hint("bash", &json!({ "command": "rm -rf /" })),
			Some("command matches permissions.deny_commands")
		);
		assert_eq!(yolo.denial_hint("bash", &json!({})), Some("bash requires a command string"));
		assert_eq!(
			yolo.denial_hint("eval", &json!({ "language": "js", "code": "print(1)" })),
			Some("eval only supports language \"py\"")
		);
		let denied = policy(config_with("write", PolicyAction::Deny));
		assert_eq!(
			denied.denial_hint("write", &json!({ "path": "a" })),
			Some("tool is denied by permissions.tool_overrides")
		);
		assert_eq!(denied.denial_hint("read", &json!({ "path": "a" })), None);
	}

	#[test]
	fn git_tool_guard_modes() {
		let yolo = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Yolo));
		assert_eq!(
			yolo.evaluate("git", &json!({ "op": "reset", "args": ["--hard"] })),
			PolicyAction::Allow
		);
		let accept = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Accept));
		assert_eq!(
			accept.evaluate("git", &json!({ "op": "reset", "args": ["--hard"] })),
			PolicyAction::Ask
		);
		assert_eq!(
			accept.evaluate("git", &json!({ "op": "push", "args": ["--force", "origin", "feature"] })),
			PolicyAction::Ask
		);
	}

	#[test]
	fn subjects_path_protected_floor_modes() {
		let write_args = json!({"path": ".aragent/hooks/pre.json"});
		let write_subjects = aragent_engine::call_subjects("write", &write_args);
		let parsed = ParsedArgs::Write {
			path:        ".aragent/hooks/pre.json".to_string(),
			content:     "{}".to_string(),
			device_name: None,
		};
		let yolo = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Yolo));
		assert_eq!(
			yolo.evaluate_subjects_parsed(&write_subjects, &parsed, &write_args),
			PolicyAction::Allow
		);
		let accept = BashAwarePolicy::from_app_config(&app_with(PermissionMode::Accept));
		assert_eq!(
			accept.evaluate_subjects_parsed(&write_subjects, &parsed, &write_args),
			PolicyAction::Ask
		);
	}

	#[test]
	fn benign_bash_follows_matrix() {
		let allow = policy(config_with("bash", PolicyAction::Allow));
		assert_eq!(allow.evaluate("bash", &json!({ "command": "ls -la" })), PolicyAction::Allow);
		let ask = policy(config_with("bash", PolicyAction::Ask));
		assert_eq!(ask.evaluate("bash", &json!({ "command": "ls -la" })), PolicyAction::Ask);
		let denied = policy(config_with("bash", PolicyAction::Deny));
		assert_eq!(denied.evaluate("bash", &json!({ "command": "ls -la" })), PolicyAction::Deny);
	}

	#[test]
	fn read_write_edit_follow_matrix() {
		let mut config = PolicyConfig::default();
		config
			.overrides
			.insert("write".to_string(), PolicyAction::Ask);
		config
			.overrides
			.insert("edit".to_string(), PolicyAction::Deny);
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
	}
}
