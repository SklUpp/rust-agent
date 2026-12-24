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
		let toks = normalize_paren_callees(tokenize(code));
		let (deny, prompt) = scan_eval_tokens(&toks);
		if deny {
			return PolicyAction::Deny;
		}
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

/// Small Python tokenizer for the eval vet. Strings become single
/// `Str` tokens (value = decoded contents, approximately) and comments
/// are dropped, so pattern scans never see string/comment interiors.
/// Line continuations (backslash-newline outside strings) are removed.
/// Known limits: f-string `{...}` expressions are treated as literal
/// text, adjacent-literal concatenation (`"rm" "tree"`) and
/// `getattr(os, "system")`-style indirection are not reconstructed —
/// the dynamic-`eval`/`exec` prompt tier is the backstop for those.
#[derive(Debug, Clone, PartialEq)]
enum Tok {
	Ident(String),
	Str(String),
	Punct(char),
}

fn scan_string(chars: &[char], start: usize, raw: bool) -> (String, usize) {
	let quote = chars[start];
	let triple = start + 2 < chars.len() && chars[start + 1] == quote && chars[start + 2] == quote;
	let mut i = start + if triple { 3 } else { 1 };
	let mut value = String::new();
	while i < chars.len() {
		let ch = chars[i];
		if !raw && ch == '\\' {
			if i + 1 >= chars.len() {
				value.push('\\');
				i += 1;
				break;
			}
			let esc = chars[i + 1];
			if esc == '\n' {
				i += 2;
				continue;
			}
			if esc == '\r' {
				i += if i + 2 < chars.len() && chars[i + 2] == '\n' {
					3
				} else {
					2
				};
				continue;
			}
			match esc {
				'x' | 'u' | 'U' => {
					let n = match esc {
						'x' => 2,
						'u' => 4,
						_ => 8,
					};
					let mut val: u32 = 0;
					let mut ok = true;
					let mut j = 0;
					while j < n {
						match chars.get(i + 2 + j).and_then(|c| c.to_digit(16)) {
							Some(d) => {
								val = val * 16 + d;
								j += 1;
							},
							None => {
								ok = false;
								break;
							},
						}
					}
					if ok {
						if let Some(c) = char::from_u32(val) {
							value.push(c);
						}
						i += 2 + n;
					} else {
						value.push(esc);
						i += 2;
					}
				},
				'n' => {
					value.push('\n');
					i += 2;
				},
				't' => {
					value.push('\t');
					i += 2;
				},
				'r' => {
					value.push('\r');
					i += 2;
				},
				'0'..='7' => {
					let mut val: u32 = 0;
					let mut j = 0;
					while j < 3 {
						match chars.get(i + 1 + j).and_then(|c| c.to_digit(8)) {
							Some(d) => {
								val = val * 8 + d;
								j += 1;
							},
							None => break,
						}
					}
					if let Some(c) = char::from_u32(val) {
						value.push(c);
					}
					i += 1 + j;
				},
				_ => {
					value.push(esc);
					i += 2;
				},
			}
			continue;
		}
		if raw && ch == '\\' && i + 1 < chars.len() && chars[i + 1] == quote {
			value.push('\\');
			value.push(quote);
			i += 2;
			continue;
		}
		if triple {
			if ch == quote && i + 2 < chars.len() && chars[i + 1] == quote && chars[i + 2] == quote {
				return (value, i + 3);
			}
		} else {
			if ch == quote {
				return (value, i + 1);
			}
			if ch == '\n' {
				break;
			}
		}
		value.push(ch);
		i += 1;
	}
	(value, i)
}

fn tokenize(code: &str) -> Vec<Tok> {
	let chars: Vec<char> = code.chars().collect();
	let mut toks = Vec::new();
	let mut i = 0;
	while i < chars.len() {
		let ch = chars[i];
		if ch.is_whitespace() {
			i += 1;
			continue;
		}
		if ch == '#' {
			while i < chars.len() && chars[i] != '\n' {
				i += 1;
			}
			continue;
		}
		if ch == '\\' {
			if i + 1 < chars.len() && chars[i + 1] == '\n' {
				i += 2;
				continue;
			}
			if i + 2 < chars.len() && chars[i + 1] == '\r' && chars[i + 2] == '\n' {
				i += 3;
				continue;
			}
			toks.push(Tok::Punct('\\'));
			i += 1;
			continue;
		}
		if ch.is_alphabetic() || ch == '_' {
			let start = i;
			while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
				i += 1;
			}
			let word: String = chars[start..i].iter().collect();
			let is_prefix = !word.is_empty()
				&& word.len() <= 2
				&& word
					.bytes()
					.all(|b| matches!(b.to_ascii_lowercase(), b'r' | b'b' | b'f' | b'u'));
			if is_prefix && i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
				let raw = word.bytes().any(|b| b.eq_ignore_ascii_case(&b'r'));
				let (value, next) = scan_string(&chars, i, raw);
				toks.push(Tok::Str(value));
				i = next;
				continue;
			}
			toks.push(Tok::Ident(word));
			continue;
		}
		if ch == '"' || ch == '\'' {
			let (value, next) = scan_string(&chars, i, false);
			toks.push(Tok::Str(value));
			i = next;
			continue;
		}
		if ch.is_ascii_digit() {
			let start = i;
			while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.')
			{
				i += 1;
			}
			toks.push(Tok::Ident(chars[start..i].iter().collect()));
			continue;
		}
		toks.push(Tok::Punct(ch));
		i += 1;
	}
	toks
}

/// Collapse `(dotted.chain)(` (any number of wrapping parens) to the
/// chain, so parenthesized callees like `(os.system)("id")` and
/// `((os.popen))("id")` scan like plain calls.
fn normalize_paren_callees(mut toks: Vec<Tok>) -> Vec<Tok> {
	loop {
		let mut collapsed: Option<(usize, usize, Vec<Tok>)> = None;
		let mut i = 0;
		while i < toks.len() {
			if toks[i] != Tok::Punct('(') {
				i += 1;
				continue;
			}
			let mut j = i;
			while j < toks.len() && toks[j] == Tok::Punct('(') {
				j += 1;
			}
			let chain_start = j;
			let mut k = j;
			let mut ok = false;
			if k < toks.len() {
				if let Tok::Ident(_) = toks[k] {
					ok = true;
					k += 1;
					while k + 1 < toks.len() && toks[k] == Tok::Punct('.') {
						if let Tok::Ident(_) = toks[k + 1] {
							k += 2;
						} else {
							ok = false;
							break;
						}
					}
				}
			}
			if !ok {
				i += 1;
				continue;
			}
			let chain_end = k;
			let mut l = k;
			while l < toks.len() && toks[l] == Tok::Punct(')') {
				l += 1;
			}
			let opening = j - i;
			let closing = l - chain_end;
			if closing >= opening && l < toks.len() && toks[l] == Tok::Punct('(') {
				collapsed = Some((i, l, toks[chain_start..chain_end].to_vec()));
				break;
			}
			i += 1;
		}
		let Some((start, end, chain)) = collapsed else {
			break;
		};
		for _ in toks.splice(start..end, chain) {}
	}
	toks
}

fn tok_ident<'a>(toks: &'a [Tok], idx: usize) -> Option<&'a str> {
	match toks.get(idx) {
		Some(Tok::Ident(s)) => Some(s),
		_ => None,
	}
}

fn tok_punct(toks: &[Tok], idx: usize, ch: char) -> bool {
	matches!(toks.get(idx), Some(Tok::Punct(c)) if *c == ch)
}

/// Value of the first argument of the call whose `(` is at `lparen`
/// when that argument (up to the top-level `,` or closing `)`) is
/// exactly one string token, optionally wrapped in parens. `None`
/// means the argument is dynamic (empty, a name/expression such as
/// `"1" + x` or `"" + "/"`, or several tokens).
fn single_str_first_arg(toks: &[Tok], lparen: usize) -> Option<String> {
	let start = lparen + 1;
	let mut depth = 0usize;
	let mut end = start;
	while end < toks.len() {
		match &toks[end] {
			Tok::Punct('(' | '[' | '{') => depth += 1,
			Tok::Punct(')' | ']' | '}') => {
				if depth == 0 {
					break;
				}
				depth -= 1;
			},
			Tok::Punct(',') if depth == 0 => break,
			_ => {},
		}
		end += 1;
	}
	let mut slice = &toks[start..end];
	while slice.len() >= 2
		&& slice[0] == Tok::Punct('(')
		&& slice[slice.len() - 1] == Tok::Punct(')')
	{
		let mut d = 0usize;
		let mut wraps = true;
		for (pos, tok) in slice.iter().enumerate() {
			match tok {
				Tok::Punct('(') => d += 1,
				Tok::Punct(')') => {
					d -= 1;
					if d == 0 && pos + 1 != slice.len() {
						wraps = false;
						break;
					}
				},
				_ => {},
			}
		}
		if !wraps || d != 0 {
			break;
		}
		slice = &slice[1..slice.len() - 1];
	}
	match slice {
		[Tok::Str(s)] => Some(s.clone()),
		_ => None,
	}
}

/// `rm -rf <rootish>` outside string literals/comments, adapted to
/// tokens: `rm`, `-` plus a flag ident containing `r` and `f` (in
/// either order/combination), then a rootish target.
fn shell_rm_rf_rootish(toks: &[Tok]) -> bool {
	for i in 0..toks.len() {
		if tok_ident(toks, i) != Some("rm") {
			continue;
		}
		let mut has_r = false;
		let mut has_f = false;
		let mut flags = has_r && has_f;
		let mut j = i + 1;
		while j < toks.len() && j <= i + 10 {
			if tok_punct(toks, j, '-') {
				if let Some(f) = tok_ident(toks, j + 1) {
					if f.contains('r') {
						has_r = true;
					}
					if f.contains('f') {
						has_f = true;
					}
					flags = has_r && has_f;
					j += 2;
					continue;
				}
				j += 1;
				continue;
			}
			if !flags {
				break;
			}
			match &toks[j] {
				Tok::Str(s) if is_rootish_literal(s) => return true,
				Tok::Punct('/') => return true,
				Tok::Punct('~') => return true,
				Tok::Punct('$') if tok_ident(toks, j + 1) == Some("HOME") => return true,
				_ => break,
			}
		}
	}
	false
}

/// Scan the token stream once: (deny, prompt). Deny = root-ish
/// literal deletion (`rmtree`/`os.remove`/`os.unlink`/`.unlink` with a
/// single root-ish string arg, complete first arg only) or shell
/// `rm -rf` of a root-ish target. Prompt = subprocess spawning chains
/// and dynamic-argument `eval`/`exec`/`compile`/`__import__`/deletion
/// calls. A deletion with a single non-rootish literal is neither.
fn scan_eval_tokens(toks: &[Tok]) -> (bool, bool) {
	let mut deny = shell_rm_rf_rootish(toks);
	let mut prompt = false;
	for i in 0..toks.len() {
		// Dotted dangerous chains.
		if tok_ident(toks, i) == Some("os") && tok_punct(toks, i + 1, '.') {
			if let Some(attr) = tok_ident(toks, i + 2) {
				if (attr == "system" || attr == "popen") && tok_punct(toks, i + 3, '(') {
					prompt = true;
				} else if attr.starts_with("exec")
					|| attr.starts_with("spawn")
					|| attr.starts_with("posix_spawn")
				{
					prompt = true;
				}
			}
		}
		if tok_ident(toks, i) == Some("subprocess")
			&& tok_punct(toks, i + 1, '.')
			&& tok_ident(toks, i + 2).is_some()
		{
			prompt = true;
		}
		if tok_ident(toks, i) == Some("pty")
			&& tok_punct(toks, i + 1, '.')
			&& tok_ident(toks, i + 2) == Some("spawn")
			&& tok_punct(toks, i + 3, '(')
		{
			prompt = true;
		}
		// Calls: `(` at i with a callee ident just before it.
		if !tok_punct(toks, i, '(') || i == 0 {
			continue;
		}
		let Some(callee) = tok_ident(toks, i - 1) else {
			continue;
		};
		let dotted = i >= 2 && tok_punct(toks, i - 2, '.');
		let is_deletion = match callee {
			"rmtree" => true,
			"remove" => dotted && i >= 3 && tok_ident(toks, i - 3) == Some("os"),
			"unlink" => dotted,
			_ => false,
		};
		if is_deletion {
			match single_str_first_arg(toks, i) {
				Some(v) if is_rootish_literal(&v) => deny = true,
				Some(_) => {},
				None => prompt = true,
			}
		}
		if !dotted && matches!(callee, "eval" | "exec" | "compile" | "__import__") {
			if single_str_first_arg(toks, i).is_none() {
				prompt = true;
			}
		}
	}
	(deny, prompt)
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
	fn eval_tokenizer_triple_quote_and_continuation_bypasses() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// Triple-quoted root-ish literals are single string tokens.
		assert_eq!(eval(r##"import shutil; shutil.rmtree("""/""")"##), PolicyAction::Deny);
		assert_eq!(eval("import shutil; shutil.rmtree('''/''')"), PolicyAction::Deny);
		// Backslash-newline continuation outside strings is removed.
		assert_eq!(eval("import os; os.\\\nsystem(cmd)"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_dynamic_arg_completeness() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// First arg is static only when it is exactly one string token.
		assert_eq!(eval("eval(\"1\" + x)"), PolicyAction::Ask);
		assert_eq!(eval("eval(\"1+1\")"), PolicyAction::Allow);
		// Concatenated root-ish parts are dynamic: prompt, not deny.
		assert_eq!(eval("shutil.rmtree(\"\" + \"/\")"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_parenthesized_callees() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("(os.system)(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("((os.popen))(\"id\")"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_never_scans_string_or_comment_interiors() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("print(\"shutil.rmtree('/')\")"), PolicyAction::Allow);
		assert_eq!(eval("# shutil.rmtree(\"/\")\nprint(1)"), PolicyAction::Allow);
		assert_eq!(eval("# os.system(\"id\")\nprint(1)"), PolicyAction::Allow);
	}

	#[test]
	fn eval_posix_spawn_prompts() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("os.posix_spawn('/bin/true', [], {})"), PolicyAction::Ask);
		assert_eq!(eval("os.posix_spawnp('true', [], {})"), PolicyAction::Ask);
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
