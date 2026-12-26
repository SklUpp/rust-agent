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
	/// of a root-ish target outside literals, rejected shell magics
	/// (`!cmd`, `%%bash`, `%pip`, `%run`, `%load`, `%%writefile`) at
	/// statement start or assignment RHS, and `rmtree`/`os.remove`/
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

	fn denial_hint(&self, tool: &str, args: &Value) -> Option<&'static str> {
		if tool == "eval" {
			args.get("code").and_then(Value::as_str).and_then(eval_magic_hint)
		} else {
			None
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
/// Known limits: calls inside f-string `{...}` replacement fields
/// are not scanned, adjacent-literal concatenation (`"rm" "tree"`)
/// and `getattr(os, "system")`-style indirection are not
/// reconstructed — the dynamic-`eval`/`exec` prompt tier is the
/// backstop for those. Structurally, field-aware scanning (nested
/// strings including nested format strings, comments, and newlines
/// inside fields) keeps trailing code from being swallowed, and a
/// format string containing a real field is unresolved (dynamic),
/// never a static literal.
#[derive(Debug, Clone, PartialEq)]
enum Tok {
	Ident(String),
	Str(String),
	/// String with an unresolved `\N{...}` escape: its value is not
	/// trusted as a static literal (never rootish, always dynamic).
	StrUnresolved(String),
	Punct(char),
	/// Logical-line break at bracket depth 0 (consecutive breaks
	/// collapsed). Newlines inside brackets are skipped by the
	/// tokenizer, so a `Newline` never appears inside a bracketed
	/// expression. It breaks dotted-chain adjacency and resets the
	/// parenthesized-callee guard to statement start.
	Newline,
}

fn named_escape(name: &str) -> Option<char> {
	/// Case-insensitive prefix strip on the original-case name, so
	/// `\N{latin small letter s}` reaches the small-letter branch
	/// with its lowercase char intact.
	fn strip_prefix_ci<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
		let head = name.get(..prefix.len())?;
		head
			.eq_ignore_ascii_case(prefix)
			.then(|| &name[prefix.len()..])
	}
	for (candidate, ch) in [
		("SOLIDUS", '/'),
		("REVERSE SOLIDUS", '\\'),
		("SPACE", ' '),
		("FULL STOP", '.'),
		("LOW LINE", '_'),
		("HYPHEN-MINUS", '-'),
	] {
		if name.eq_ignore_ascii_case(candidate) {
			return Some(ch);
		}
	}
	if let Some(rest) = strip_prefix_ci(name, "LATIN CAPITAL LETTER ") {
		let mut cs = rest.chars();
		if let (Some(c), None) = (cs.next(), cs.next()) {
			if c.is_ascii_alphabetic() {
				return Some(c.to_ascii_uppercase());
			}
		}
		return None;
	}
	if let Some(rest) = strip_prefix_ci(name, "LATIN SMALL LETTER ") {
		let mut cs = rest.chars();
		if let (Some(c), None) = (cs.next(), cs.next()) {
			if c.is_ascii_alphabetic() {
				return Some(c.to_ascii_lowercase());
			}
		}
		return None;
	}
	if let Some(rest) = strip_prefix_ci(name, "DIGIT ") {
		return [
			("ZERO", '0'),
			("ONE", '1'),
			("TWO", '2'),
			("THREE", '3'),
			("FOUR", '4'),
			("FIVE", '5'),
			("SIX", '6'),
			("SEVEN", '7'),
			("EIGHT", '8'),
			("NINE", '9'),
		]
		.iter()
		.find(|(word, _)| rest.eq_ignore_ascii_case(word))
		.map(|(_, ch)| *ch);
	}
	None
}

fn is_expression_ending(tok: &Tok) -> bool {
	// Number literals tokenize as `Ident`, so they are covered here.
	// Hard keywords other than the `True`/`False`/`None` constants are
	// not callable expressions, so a `(` after one is grouping.
	// `match` is a soft keyword: at statement start it introduces a
	// match statement, so a following `(` is the subject grouping,
	// not a call on a user function named `match`. Treating `match`
	// as not expression-ending may false-prompt `match(x)` calls on
	// a user function named `match` — conservative and accepted.
	// `case` and `type` are also soft keywords but are not added:
	// `case` patterns and `type` alias names cannot be calls, so a
	// `(` there is not a callable subject an attacker can execute.
	match tok {
		Tok::Ident(s) => {
			!matches!(
				s.as_str(),
				"and"
					| "as" | "assert"
					| "async" | "await"
					| "break" | "class"
					| "continue"
					| "def" | "del"
					| "elif" | "else"
					| "except" | "finally"
					| "for" | "from"
					| "global" | "if"
					| "import" | "in"
					| "is" | "lambda"
					| "match" | "nonlocal"
					| "not" | "or"
					| "pass" | "raise"
					| "return" | "try"
					| "while" | "with"
					| "yield"
			)
		},
		Tok::Str(_) | Tok::StrUnresolved(_) | Tok::Punct(')' | ']') => true,
		// A logical-line break is statement start, never an
		// expression ending: a `(` after it is grouping.
		Tok::Newline => false,
		_ => false,
	}
}

/// String prefix (`f`, `rf`, `b`, ...) immediately before the quote
/// at `quote_idx`, if any: 1-2 chars from `[fFtTrRbB]` whose
/// preceding char is not ident-continue (`[A-Za-z0-9_]`), so the
/// prefix is not part of a longer identifier/number. Returns
/// `(raw, format)` flags for the prefix.
fn nested_string_prefix(chars: &[char], quote_idx: usize) -> Option<(bool, bool)> {
	fn flags(chars: &[char], start: usize, len: usize) -> (bool, bool) {
		let prefix: String = chars[start..start + len].iter().collect();
		let raw = prefix.bytes().any(|b| b.eq_ignore_ascii_case(&b'r'));
		let format = prefix
			.bytes()
			.any(|b| matches!(b.to_ascii_lowercase(), b'f' | b't'));
		(raw, format)
	}
	let is_prefix = |c: char| matches!(c, 'f' | 'F' | 't' | 'T' | 'r' | 'R' | 'b' | 'B');
	let is_ident_continue = |c: char| c.is_ascii_alphanumeric() || c == '_';
	if quote_idx >= 2
		&& is_prefix(chars[quote_idx - 2])
		&& is_prefix(chars[quote_idx - 1])
		&& (quote_idx < 3 || !is_ident_continue(chars[quote_idx - 3]))
	{
		return Some(flags(chars, quote_idx - 2, 2));
	}
	if quote_idx >= 1
		&& is_prefix(chars[quote_idx - 1])
		&& (quote_idx < 2 || !is_ident_continue(chars[quote_idx - 2]))
	{
		return Some(flags(chars, quote_idx - 1, 1));
	}
	None
}

fn scan_string(
	chars: &[char],
	start: usize,
	raw: bool,
	format_string: bool,
) -> (String, usize, bool) {
	let quote = chars[start];
	let triple = start + 2 < chars.len() && chars[start + 1] == quote && chars[start + 2] == quote;
	let mut i = start + if triple { 3 } else { 1 };
	let mut value = String::new();
	let mut resolved = true;
	// Replacement-field state stack for `f`/`t` strings (PEP 701):
	// `{` pushes a field, the matching `}` pops it, `{{`/`}}` at
	// literal depth are escaped braces. A real field makes the
	// whole string dynamic (`resolved = false`): its value depends
	// on the expression, so it must never read as a static literal.
	// Escaped braces do not. Only a non-empty stack affects the
	// depth==0 newline rule; field interiors stay literal text in
	// `value` by design. Each field tracks whether its format-spec
	// (`:`) has started and its bracket/brace depth, so a `:` inside
	// brackets, a nested string, or a dict literal does not start
	// the spec, and quotes inside the spec (literal text) are not
	// misread as nested strings. Fields nested in a spec
	// (`{x:{width}}`) get a fresh expr state.
	struct FieldState {
		in_spec: bool,
		bracket_depth: usize,
		inner_braces: usize,
	}
	let mut field_stack: Vec<FieldState> = Vec::new();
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
			// N10: `\{`/`\}` in a non-raw format string must not
			// swallow the brace as an escape payload — that would
			// desync the field depth and a newline inside the field
			// would break out of the string. Emit the backslash and
			// advance one char so brace handling sees the brace next
			// iteration. Even runs (`\\{`) already pair-consume.
			if format_string && (esc == '{' || esc == '}') {
				value.push('\\');
				i += 1;
				continue;
			}
			if esc == 'N' {
				if i + 2 < chars.len() && chars[i + 2] == '{' {
					let mut j = i + 3;
					while j < chars.len() && chars[j] != '}' {
						j += 1;
					}
					if j < chars.len() {
						let name: String = chars[i + 3..j].iter().collect();
						match named_escape(&name) {
							Some(c) => value.push(c),
							None => {
								resolved = false;
								value.push_str(&name);
							},
						}
						i = j + 1;
						continue;
					}
				}
				resolved = false;
				value.push(esc);
				i += 2;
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
		if raw && ch == '\\' && i + 1 < chars.len() && (chars[i + 1] == '\\' || chars[i + 1] == quote)
		{
			value.push('\\');
			value.push(chars[i + 1]);
			i += 2;
			continue;
		}
		if format_string {
			let top_in_spec = field_stack.last().map_or(false, |f| f.in_spec);
			if !top_in_spec && !field_stack.is_empty() && ch == '#' {
				// Comment inside a replacement-field expression
				// (PEP 701): skip to end-of-line without consuming
				// the newline, so the newline logic below runs
				// (multiline allowed inside a field). Quotes,
				// braces, and colons in the comment are never
				// processed. Applies at any nesting level via the
				// top-of-stack check; in spec mode `#` is literal.
				while i < chars.len() && chars[i] != '\n' && chars[i] != '\r' {
					value.push(chars[i]);
					i += 1;
				}
				continue;
			}
			if !top_in_spec && !field_stack.is_empty() && (ch == '"' || ch == '\'') {
				// Nested format string (prefix `f`/`t` immediately
				// before this quote) inside a replacement field
				// expr: recurse instead of scanning opaquely to
				// the next same quote, which would desync on its
				// own fields/quotes (PEP 701 same-quote nesting).
				// The prefix chars were already emitted as literal
				// field text above; recursion starts at the quote
				// and returns the index just past its close.
				if let Some((nested_raw, true)) = nested_string_prefix(chars, i) {
					let (nested_value, next, nested_resolved) = scan_string(chars, i, nested_raw, true);
					value.push(ch);
					value.push_str(&nested_value);
					value.push(ch);
					if !nested_resolved {
						resolved = false;
					}
					i = next;
					continue;
				}
				// Nested plain string inside a replacement field
				// expr: scan it opaquely to its closing quote
				// (triple-quoted nested strings allowed, no
				// newline break), so quotes and braces inside it
				// never affect the field state. Not in spec mode:
				// there quotes are literal text (N11).
				let nested_quote = ch;
				let nested_triple =
					i + 2 < chars.len() && chars[i + 1] == nested_quote && chars[i + 2] == nested_quote;
				value.push(ch);
				i += 1;
				if nested_triple {
					value.push(ch);
					value.push(ch);
					i += 2;
				}
				while i < chars.len() {
					let nc = chars[i];
					if nc == '\\' && i + 1 < chars.len() {
						value.push(nc);
						value.push(chars[i + 1]);
						i += 2;
						continue;
					}
					if nested_triple {
						if nc == nested_quote
							&& i + 2 < chars.len()
							&& chars[i + 1] == nested_quote
							&& chars[i + 2] == nested_quote
						{
							value.push(nc);
							value.push(nc);
							value.push(nc);
							i += 3;
							break;
						}
					} else if nc == nested_quote {
						value.push(nc);
						i += 1;
						break;
					}
					value.push(nc);
					i += 1;
				}
				continue;
			}
			if top_in_spec && (ch == '"' || ch == '\'') {
				// N11: a quote in a format spec is literal text, never
				// a nested string (nor the outer closing quote).
				value.push(ch);
				i += 1;
				continue;
			}
			if ch == '{' {
				if field_stack.is_empty() {
					// `{{` at literal depth is an escaped brace, not a field.
					if i + 1 < chars.len() && chars[i + 1] == '{' {
						value.push('{');
						value.push('{');
						i += 2;
						continue;
					}
					// A real replacement field makes the whole
					// string dynamic, never a static literal.
					resolved = false;
					field_stack.push(FieldState { in_spec: false, bracket_depth: 0, inner_braces: 0 });
				} else if top_in_spec {
					// Nested replacement field in a spec: fresh expr state.
					resolved = false;
					field_stack.push(FieldState { in_spec: false, bracket_depth: 0, inner_braces: 0 });
				} else if let Some(top) = field_stack.last_mut() {
					// Dict/set brace inside the expr, not a field.
					top.inner_braces += 1;
				}
				value.push(ch);
				i += 1;
				continue;
			}
			if ch == '}' {
				if field_stack.is_empty() {
					if i + 1 < chars.len() && chars[i + 1] == '}' {
						value.push('}');
						value.push('}');
						i += 2;
						continue;
					}
				} else if field_stack.last().map_or(0, |f| f.inner_braces) > 0 {
					if let Some(top) = field_stack.last_mut() {
						top.inner_braces -= 1;
					}
				} else {
					field_stack.pop();
				}
				value.push(ch);
				i += 1;
				continue;
			}
			if let Some(top) = field_stack.last_mut() {
				if !top.in_spec {
					match ch {
						'(' | '[' => top.bracket_depth += 1,
						')' | ']' => top.bracket_depth = top.bracket_depth.saturating_sub(1),
						':' if top.bracket_depth == 0 && top.inner_braces == 0 => top.in_spec = true,
						_ => {},
					}
				}
			}
		}
		if triple {
			if ch == quote && i + 2 < chars.len() && chars[i + 1] == quote && chars[i + 2] == quote {
				return (value, i + 3, resolved);
			}
		} else {
			if ch == quote {
				return (value, i + 1, resolved);
			}
			// PEP 701: a newline inside a replacement field does not
			// terminate a single-line format string; at literal
			// depth it is the usual unterminated-string recovery.
			if ch == '\n' && !(format_string && !field_stack.is_empty()) {
				break;
			}
		}
		value.push(ch);
		i += 1;
	}
	(value, i, resolved)
}

fn tokenize(code: &str) -> Vec<Tok> {
	let chars: Vec<char> = code.chars().collect();
	let mut toks = Vec::new();
	// Bracket depth: newlines emit `Tok::Newline` only at depth 0;
	// inside brackets they are skipped (the logical line continues).
	// Strings and comments are opaque and never affect depth.
	let mut depth = 0usize;
	let mut i = 0;
	while i < chars.len() {
		let ch = chars[i];
		if ch == '\n' || ch == '\r' {
			i += if ch == '\r' && i + 1 < chars.len() && chars[i + 1] == '\n' {
				2
			} else {
				1
			};
			if depth == 0 && !matches!(toks.last(), Some(Tok::Newline)) {
				toks.push(Tok::Newline);
			}
			continue;
		}
		if ch.is_whitespace() {
			i += 1;
			continue;
		}
		if ch == '#' {
			while i < chars.len() && chars[i] != '\n' && chars[i] != '\r' {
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
			if i + 1 < chars.len() && chars[i + 1] == '\r' {
				i += 2;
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
					.all(|b| matches!(b.to_ascii_lowercase(), b'r' | b'b' | b'f' | b't' | b'u'));
			if is_prefix && i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
				let raw = word.bytes().any(|b| b.eq_ignore_ascii_case(&b'r'));
				let format_string = word
					.bytes()
					.any(|b| matches!(b.to_ascii_lowercase(), b'f' | b't'));
				let (value, next, resolved) = scan_string(&chars, i, raw, format_string);
				toks.push(if resolved {
					Tok::Str(value)
				} else {
					Tok::StrUnresolved(value)
				});
				i = next;
				continue;
			}
			toks.push(Tok::Ident(word));
			continue;
		}
		if ch == '"' || ch == '\'' {
			let (value, next, resolved) = scan_string(&chars, i, false, false);
			toks.push(if resolved {
				Tok::Str(value)
			} else {
				Tok::StrUnresolved(value)
			});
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
		match ch {
			'(' | '[' | '{' => depth += 1,
			')' | ']' | '}' => depth = depth.saturating_sub(1),
			_ => {},
		}
		i += 1;
	}
	toks
}

/// Collapse grouping parens around a pure dotted chain/ident when the
/// next token is `.` or `(` (any number of wrapping parens), so
/// parenthesized callees like `(os.system)("id")`, `((os.popen))("id")`,
/// `(os).system("id")` and `((os.system)("id"))` scan like plain calls.
/// A `(` directly after an expression-ending token is a call paren,
/// never a grouping wrapper, so `os.system((cmd))(0)` keeps its call.
/// The guard does not reach across a `Tok::Newline`: at statement
/// start (after a newline or at the start) `(` is grouping, so
/// `import os\n(os.system)("id")` still normalizes.
fn normalize_paren_callees(mut toks: Vec<Tok>) -> Vec<Tok> {
	loop {
		let mut collapsed: Option<(usize, usize, Vec<Tok>)> = None;
		let mut i = 0;
		while i < toks.len() {
			if toks[i] != Tok::Punct('(') {
				i += 1;
				continue;
			}
			if i > 0 && toks[i - 1] != Tok::Newline && is_expression_ending(&toks[i - 1]) {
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
			if closing >= opening
				&& l < toks.len()
				&& (toks[l] == Tok::Punct('(') || toks[l] == Tok::Punct('.'))
			{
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

/// Index of the next non-`Newline` token at or after `idx`.
fn next_non_newline(toks: &[Tok], mut idx: usize) -> Option<usize> {
	while idx < toks.len() {
		if toks[idx] != Tok::Newline {
			return Some(idx);
		}
		idx += 1;
	}
	None
}

/// Index of the previous non-`Newline` token strictly before `idx`.
fn prev_non_newline(toks: &[Tok], idx: usize) -> Option<usize> {
	let mut i = idx;
	while i > 0 {
		i -= 1;
		if toks[i] != Tok::Newline {
			return Some(i);
		}
	}
	None
}

/// Value of the first argument of the call whose `(` is at `lparen`
/// when that argument (up to the top-level `,` or closing `)`) is
/// exactly one string token, optionally wrapped in parens. `None`
/// means the argument is dynamic (empty, a name/expression such as
/// `"1" + x` or `"" + "/"`, or several tokens).
/// An unresolved `\N{...}` string token is not a `Str`, so it yields
/// `None` (dynamic), never a static/rootish literal.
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
	// `Newline` tokens are whitespace here: a bracketed first arg
	// never contains one (the tokenizer skips them at depth > 0),
	// but tolerate them so an unbalanced scan cannot hide a literal.
	let filtered: Vec<Tok> = toks[start..end]
		.iter()
		.filter(|t| **t != Tok::Newline)
		.cloned()
		.collect();
	let mut slice: &[Tok] = &filtered;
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
			// `Newline` is whitespace for this scan (no chain here).
			if toks[j] == Tok::Newline {
				j += 1;
				continue;
			}
			if tok_punct(toks, j, '-') {
				if let Some(k) = next_non_newline(toks, j + 1) {
					if let Some(f) = tok_ident(toks, k) {
						if f.contains('r') {
							has_r = true;
						}
						if f.contains('f') {
							has_f = true;
						}
						flags = has_r && has_f;
						j = k + 1;
						continue;
					}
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
				Tok::Punct('$')
					if next_non_newline(toks, j + 1).and_then(|k| tok_ident(toks, k))
						== Some("HOME") =>
				{
					return true;
				},
				_ => break,
			}
		}
	}
	false
}
/// Denied eval magics (Option A: full Deny, no approval tiers):
/// name -> form. `%name` is line form, `%%name` is cell form; a name
/// denied in one form (e.g. `%%bash`) is not denied in the other.
/// `!cmd` shell escapes are handled separately in
/// `rejected_eval_magic` (they carry no magic name).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EvalMagicForm {
	Line,
	Cell,
}

const DENIED_EVAL_MAGICS: &[(&str, EvalMagicForm)] = &[
	("pip", EvalMagicForm::Line),
	("run", EvalMagicForm::Line),
	("load", EvalMagicForm::Line),
	("bash", EvalMagicForm::Cell),
	("writefile", EvalMagicForm::Cell),
];

/// `!cmd` shell escapes and the shell/process/file magics in
/// `DENIED_EVAL_MAGICS` are translated by the eval runner, not visible
/// as Python calls, so token patterns for subprocess spawning cannot
/// see them. Deny them at the positions the runner transforms:
/// logical-line start (or after `;`) and assignment RHS
/// (`x = !cmd`, `x = %pip ...`). Valid Python cannot start a
/// statement with `!`/`%` or follow `=` with them (`!=` and modulo
/// with an identifier operand are excluded by the prev-token checks),
/// string interiors tokenize as `Str`, so this does not fire on benign
/// code. The runner rejects the same magics at dispatch as the
/// authoritative backstop (e.g. inside brackets, where this
/// logical-line view cannot see a physical-line magic).
fn rejected_eval_magic(toks: &[Tok], i: usize) -> bool {
	let at_statement_start =
		i == 0 || matches!(toks.get(i - 1), Some(Tok::Newline) | Some(Tok::Punct(';')));
	let after_assignment = i >= 1 && tok_punct(toks, i - 1, '=');
	if tok_punct(toks, i, '!') {
		return (at_statement_start || after_assignment) && !tok_punct(toks, i + 1, '=');
	}
	if !tok_punct(toks, i, '%') || !(at_statement_start || after_assignment) {
		return false;
	}
	let form = if tok_punct(toks, i + 1, '%') {
		EvalMagicForm::Cell
	} else {
		EvalMagicForm::Line
	};
	let name_idx = if form == EvalMagicForm::Cell {
		i + 2
	} else {
		i + 1
	};
	let Some(name) = tok_ident(toks, name_idx) else {
		return false;
	};
	DENIED_EVAL_MAGICS
		.iter()
		.any(|&(denied_name, denied_form)| denied_name == name && denied_form == form)
}

/// Model-facing hint paired with the rejected-eval-magic Deny tier.
/// `Policy::evaluate` returns a bare `PolicyAction`, so this mapping
/// is the Android-side source the engine deny message should carry;
/// `Decision` semantics are unchanged (still `Deny`).
pub const EVAL_MAGIC_BASH_HINT: &str = "shell/file magics (!cmd, %pip, %run, %load, %%bash, %%writefile) are disabled in eval; use the bash tool for shell commands instead";

/// `Some(EVAL_MAGIC_BASH_HINT)` iff `code` contains a rejected eval
/// magic at a transform position (same token scan as `evaluate_eval`,
/// so string/comment interiors and modulo never match). Other deny
/// tiers (root-ish deletion, `rm -rf`) return `None` — the bash hint
/// is only correct guidance for the magic tier.
#[must_use]
pub fn eval_magic_hint(code: &str) -> Option<&'static str> {
	let toks = normalize_paren_callees(tokenize(code));
	for i in 0..toks.len() {
		if rejected_eval_magic(&toks, i) {
			return Some(EVAL_MAGIC_BASH_HINT);
		}
	}
	None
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
		if rejected_eval_magic(toks, i) {
			deny = true;
		}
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
		// The callee lookup skips `Tok::Newline` as whitespace, but
		// the dotted-chain matchers above and the `dotted`/receiver
		// checks below use immediate offsets, so a `Newline` breaks
		// chain adjacency (valid Python chains cannot span logical
		// lines at depth 0 anyway).
		if !tok_punct(toks, i, '(') || i == 0 {
			continue;
		}
		let Some(callee_idx) = prev_non_newline(toks, i) else {
			continue;
		};
		let Some(callee) = tok_ident(toks, callee_idx) else {
			continue;
		};
		let dotted = callee_idx >= 1 && tok_punct(toks, callee_idx - 1, '.');
		// Receiver chain is exactly `[builtins]`/`[__builtins__]`:
		// the ident before the `.`, with no `.` before it.
		let builtins_receiver = dotted
			&& callee_idx >= 2
			&& matches!(tok_ident(toks, callee_idx - 2), Some("builtins" | "__builtins__"))
			&& !(callee_idx >= 3 && tok_punct(toks, callee_idx - 3, '.'));
		let is_deletion = match callee {
			"rmtree" => true,
			"remove" => dotted && callee_idx >= 2 && tok_ident(toks, callee_idx - 2) == Some("os"),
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
		// `__import__` prompts however dotted; `eval`/`exec`/
		// `compile` prompt bare or via an exact `builtins`/
		// `__builtins__` receiver (`re.compile`/`obj.eval` do not).
		if callee == "__import__"
			|| (matches!(callee, "eval" | "exec" | "compile") && (!dotted || builtins_receiver))
		{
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

	fn config_with(tool: &str, action: PolicyAction) -> PolicyConfig {
		let mut config = PolicyConfig::default();
		config.overrides.insert(tool.to_string(), action);
		config
	}

	#[test]
	fn destructive_bash_is_denied_even_when_matrix_allows() {
		let config = config_with("bash", PolicyAction::Allow);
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
		let config = config_with("bash", PolicyAction::Allow);
		assert_eq!(
			policy(config).evaluate("bash", &json!({ "command": "rm -rf ~" })),
			PolicyAction::Allow
		);

		// An explicit Ask matrix still prompts for the same command.
		let config = config_with("bash", PolicyAction::Ask);
		assert_eq!(
			policy(config).evaluate("bash", &json!({ "command": "rm -rf ~" })),
			PolicyAction::Ask
		);
	}

	#[test]
	fn matrix_deny_is_not_raised_by_policy_prompt() {
		let config = config_with("bash", PolicyAction::Deny);
		let policy = policy(config);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "rm -rf ~" })), PolicyAction::Deny);
	}

	#[test]
	fn benign_bash_follows_matrix() {
		let config = config_with("bash", PolicyAction::Allow);
		assert_eq!(
			policy(config).evaluate("bash", &json!({ "command": "ls -la" })),
			PolicyAction::Allow
		);

		let config = config_with("bash", PolicyAction::Ask);
		assert_eq!(
			policy(config).evaluate("bash", &json!({ "command": "ls -la" })),
			PolicyAction::Ask
		);

		let config = config_with("bash", PolicyAction::Deny);
		assert_eq!(
			policy(config).evaluate("bash", &json!({ "command": "ls -la" })),
			PolicyAction::Deny
		);
	}

	#[test]
	fn malformed_bash_args_fail_closed() {
		let config = config_with("bash", PolicyAction::Allow);
		let policy = policy(config);
		assert_eq!(policy.evaluate("bash", &json!({})), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "" })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!({ "command": "   " })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!({ "command": 42 })), PolicyAction::Deny);
		assert_eq!(policy.evaluate("bash", &json!(null)), PolicyAction::Deny);
	}

	#[test]
	fn read_write_edit_unchanged() {
		let mut config = PolicyConfig::default();
		config.overrides.insert("write".to_string(), PolicyAction::Ask);
		config.overrides.insert("edit".to_string(), PolicyAction::Deny);
		config.overrides.insert("bash".to_string(), PolicyAction::Ask);
		config.overrides.insert("grep".to_string(), PolicyAction::Ask);
		config.overrides.insert("ast_grep".to_string(), PolicyAction::Deny);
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
		let config = config_with("eval", eval);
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
	fn eval_shell_magics_denied_even_under_yolo() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		for code in [
			"!ls -la",
			"x = !ls",
			"%pip install requests",
			"x = %pip install requests",
			"%run script.py",
			"%load script.py",
			"%%bash\nid",
			"%%writefile out.txt\nhello",
			"print(1)\n!ls",
		] {
			assert_eq!(eval(code), PolicyAction::Deny, "{code}");
		}
		// Harmless in-process magics, modulo expressions, and magic-like
		// text inside literals are not denied.
		for code in ["%time x + 1", "%who", "print('!ls')", "x = a % pip", "s = '%pip install x'"] {
			assert_eq!(eval(code), PolicyAction::Allow, "{code}");
		}
	}

	#[test]
	fn eval_shell_magics_parity_multiline_strings_and_comments() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// Magic-shaped lines inside multiline strings (statement-start
		// and assignment forms) and comments are interiors, not magics:
		// the runner token gate must leave them byte-identical too.
		for code in [
			"s = \"\"\"\n%pip install x\n\"\"\"",
			"s = '''\n!ls -la\n'''",
			"s = \"\"\"\nx = !ls\n\"\"\"",
			"s = r\"\"\"\n%%bash\nid\n\"\"\"",
			"# %pip install x\nprint(1)",
			"# !ls\nprint(1)",
			"x = (a\n% pip)",
			"print(1); x = a % pip",
		] {
			assert_eq!(eval(code), PolicyAction::Allow, "{code}");
		}
		// Genuine magics still deny after a multiline string/comment
		// closes, and after `;` at statement start.
		for code in [
			"s = \"\"\"\ntext\n\"\"\"\n%pip install x",
			"# note\n!ls",
			"print(1); %pip install x",
			"s = \"x\"\n%%writefile out.txt\nhello",
		] {
			assert_eq!(eval(code), PolicyAction::Deny, "{code}");
		}
	}

	#[test]
	fn eval_magic_hint_only_for_rejected_magics() {
		for code in
			["!ls", "x = !ls", "%pip install x", "x = %run s.py", "%%bash\nid", "%%writefile o\nx"]
		{
			assert_eq!(eval_magic_hint(code), Some(EVAL_MAGIC_BASH_HINT), "{code}");
		}
		// Harmless magics, interiors, modulo, and other deny/prompt
		// tiers get no bash hint (Decision semantics unchanged).
		for code in [
			"%time x + 1",
			"x = a % pip",
			"s = \"\"\"\n%pip install x\n\"\"\"",
			"# !ls\nprint(1)",
			"import shutil; shutil.rmtree(\"/\")",
			"import os; os.system(cmd)",
			"print(1)",
		] {
			assert_eq!(eval_magic_hint(code), None, "{code}");
		}
		assert!(EVAL_MAGIC_BASH_HINT.contains("bash tool"));
	}

	#[test]
	fn denied_eval_magic_table_pins_names_forms_deny_and_hint() {
		// The table is the single source of the deny rules; keep it in
		// lockstep with `_DENIED_MAGICS` in runner.py.
		const EXPECTED: &[(&str, EvalMagicForm)] = &[
			("pip", EvalMagicForm::Line),
			("run", EvalMagicForm::Line),
			("load", EvalMagicForm::Line),
			("bash", EvalMagicForm::Cell),
			("writefile", EvalMagicForm::Cell),
		];
		assert_eq!(DENIED_EVAL_MAGICS, EXPECTED);
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		for &(name, form) in DENIED_EVAL_MAGICS {
			let codes: Vec<String> = match form {
				EvalMagicForm::Line => vec![
					format!("%{name} arg"),
					format!("x = %{name} arg"),
					format!("print(1); %{name} arg"),
				],
				EvalMagicForm::Cell => vec![format!("%%{name} arg\nbody")],
			};
			for code in &codes {
				assert_eq!(eval(code), PolicyAction::Deny, "{code}");
				assert_eq!(eval_magic_hint(code), Some(EVAL_MAGIC_BASH_HINT), "{code}");
			}
			// The other form of the same name is not denied by the table.
			let other_form = match form {
				EvalMagicForm::Line => format!("%%{name} arg\nbody"),
				EvalMagicForm::Cell => format!("%{name} arg"),
			};
			assert_eq!(eval(&other_form), PolicyAction::Allow, "{other_form}");
			assert_eq!(eval_magic_hint(&other_form), None, "{other_form}");
		}
		for code in ["!ls", "x = !ls"] {
			assert_eq!(eval(code), PolicyAction::Deny, "{code}");
			assert_eq!(eval_magic_hint(code), Some(EVAL_MAGIC_BASH_HINT), "{code}");
		}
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
	fn eval_tokenizer_raw_string_backslash_parity() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// `\\` in a raw string is two content chars, not an escaped quote.
		assert_eq!(eval(r##"r"\\"; os.system("id")"##), PolicyAction::Ask);
		assert_eq!(eval(r##"r"\\"; shutil.rmtree("/")"##), PolicyAction::Deny);
		assert_eq!(eval(r##"r"""\\"""; os.system("id")"##), PolicyAction::Ask);
		// A lone backslash before the quote still escapes it.
		assert_eq!(eval(r##"r"\""; os.system("id")"##), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_call_paren_is_not_grouping() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("os.system((cmd))(0)"), PolicyAction::Ask);
		assert_eq!(eval("eval((x))(y)"), PolicyAction::Ask);
		assert_eq!(eval("shutil.rmtree((path))()"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_parenthesized_chain_links() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("(os).system(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("((os)).system(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("((os.system)(\"id\"))"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_lone_cr_continuation() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("import os; os.\\\rsystem(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("import os; os.\\\r\nsystem(\"id\")"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_named_escapes() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("import shutil; shutil.rmtree(\"\\N{SOLIDUS}\")"), PolicyAction::Deny);
		assert_eq!(eval("import shutil; shutil.rmtree(\"\\N{FULL STOP}\")"), PolicyAction::Deny);
		assert_eq!(eval("import shutil; shutil.rmtree(\"\\N{UNKNOWN}\")"), PolicyAction::Ask);
		assert_eq!(eval("eval(\"\\N{UNKNOWN}\")"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_dotted_import_is_dynamic() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("builtins.__import__(name)"), PolicyAction::Ask);
		assert_eq!(eval("mod.__import__(name)"), PolicyAction::Ask);
		assert_eq!(eval("builtins.__import__(\"os\")"), PolicyAction::Allow);
		assert_eq!(eval("re.compile(\"x\")"), PolicyAction::Allow);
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
	fn eval_tokenizer_newline_resets_paren_callee_guard() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// Statement-start `(` after a logical-line break is grouping,
		// not a call paren on the previous statement's last token.
		assert_eq!(eval("import os\n(os.system)(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("import shutil\n(shutil.rmtree)(\"/\")"), PolicyAction::Deny);
		assert_eq!(eval("print(\"x\")\n(os).system(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("x=1\n(eval)(x)"), PolicyAction::Ask);
		assert_eq!(eval("import os\n\n(os.system)(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("import os\r\n(os.system)(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("import os\r(os.system)(\"id\")"), PolicyAction::Ask);
		// Newlines inside brackets are skipped: the call still scans.
		assert_eq!(eval("os.system(\n\"id\")"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_builtins_receiver_dynamic_exec() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		assert_eq!(eval("builtins.eval(x)"), PolicyAction::Ask);
		assert_eq!(eval("builtins.exec(x)"), PolicyAction::Ask);
		assert_eq!(eval("__builtins__.compile(x, \"\", \"eval\")"), PolicyAction::Ask);
		assert_eq!(eval("builtins.eval(\"1 + 1\")"), PolicyAction::Allow);
		// Non-`builtins` receivers are not the dynamic-exec builtins.
		assert_eq!(eval("re.compile(\"x\")"), PolicyAction::Allow);
		assert_eq!(eval("re.compile(pat)"), PolicyAction::Allow);
		assert_eq!(eval("obj.eval(x)"), PolicyAction::Allow);
		assert_eq!(eval("a.builtins.eval(x)"), PolicyAction::Allow);
	}

	#[test]
	fn named_escape_small_letter_resolves_lowercase() {
		assert_eq!(named_escape("latin small letter s"), Some('s'));
		assert_eq!(named_escape("LATIN SMALL LETTER S"), Some('s'));
		assert_eq!(named_escape("LATIN CAPITAL LETTER S"), Some('S'));
		assert_eq!(named_escape("latin capital letter s"), Some('S'));
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// Resolved to the static literal "s": allow, not dynamic Ask.
		assert_eq!(eval("eval(\"\\N{latin small letter s}\")"), PolicyAction::Allow);
		assert_eq!(
			eval("import shutil; shutil.rmtree(\"\\N{latin small letter s}\")"),
			PolicyAction::Allow
		);
	}

	#[test]
	fn eval_tokenizer_match_subject_grouping() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// `match` is a soft keyword: a `(` after it is the subject
		// grouping, so parenthesized callees normalize like at
		// statement start.
		assert_eq!(eval("match (os.system)(\"id\"):"), PolicyAction::Ask);
		assert_eq!(eval("match (shutil.rmtree)(\"/\"):"), PolicyAction::Deny);
		assert_eq!(eval("match (os).system(\"id\"):"), PolicyAction::Ask);
		assert_eq!(eval("match (eval)(x):"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_multiline_format_field_does_not_swallow_trailing_code() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// PEP 701: newlines inside a replacement field do not end a
		// single-line f-string, so trailing code still scans.
		assert_eq!(eval("x = f\"{(\n1+1\n)}\"; os.system(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("x = f\"{(\n1+1\n)}\"; shutil.rmtree(\"/\")"), PolicyAction::Deny);
		assert_eq!(eval("x = f\"{1 +\n2}\""), PolicyAction::Allow);
		// A nested string in the field is opaque: its `}` is not the
		// field close.
		assert_eq!(eval("x = f\"{('}' +\n'!')}\"; os.system(\"id\")"), PolicyAction::Ask);
		// `t` strings are recognized prefixes, treated like `f`.
		assert_eq!(eval("t\"{x}\"; os.system(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("x = t\"{(\n1+1\n)}\"; os.system(\"id\")"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_escaped_brace_in_format_field_does_not_swallow_trailing_code() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// N10: `\{` must not swallow the brace as an escape payload;
		// the field still opens, so newlines inside it do not break
		// out of the string and trailing code still scans.
		assert_eq!(
			eval(
				r#"x = f"\{(
1+1
)}"; os.system("id")"#
			),
			PolicyAction::Ask
		);
		assert_eq!(
			eval(
				r#"x = f"\{(
1+1
)}"; shutil.rmtree("/")"#
			),
			PolicyAction::Deny
		);
		assert_eq!(
			eval(
				r#"x = f"\{(
1+1
)\}"; os.system("id")"#
			),
			PolicyAction::Ask
		);
	}

	#[test]
	fn eval_tokenizer_format_spec_quote_does_not_swallow_trailing_code() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// N11: a quote inside a format spec is literal text, not a
		// nested string, so it cannot consume the rest of the line.
		assert_eq!(eval("x = f\"{1:'>5}\"; os.system(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval(r#"x = f"""{1:'>5}"""; shutil.rmtree("/")"#), PolicyAction::Deny);
		// A nested field inside the spec gets a fresh expr state.
		assert_eq!(eval("x = f\"{x:{width}}\"; os.system(\"id\")"), PolicyAction::Ask);
		// Symmetric quotes: double quote in the spec of a single-quoted string.
		assert_eq!(eval("x = f'{1:\">5\"}'; os.system(\"id\")"), PolicyAction::Ask);
		// Regression: a nested string in the expr part stays opaque.
		assert_eq!(eval("x = f\"{'}'}\"; os.system(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("x = f\"{1:>5}\""), PolicyAction::Allow);
	}

	#[test]
	fn eval_tokenizer_format_string_with_field_is_dynamic() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// N14: a field-free f-string stays a static literal, so a
		// root-ish target still denies; escaped braces are not a field.
		assert_eq!(eval("import shutil; shutil.rmtree(f\"/\")"), PolicyAction::Deny);
		assert_eq!(eval("eval(f\"{{x}}\")"), PolicyAction::Allow);
		// A real replacement field makes the argument dynamic: prompt.
		assert_eq!(eval("shutil.rmtree(f\"{'/'}\")"), PolicyAction::Ask);
		assert_eq!(eval("shutil.rmtree(f\"{path}\")"), PolicyAction::Ask);
		assert_eq!(eval("eval(f\"{code}\")"), PolicyAction::Ask);
		assert_eq!(eval("print(f\"{x}\")"), PolicyAction::Allow);
	}

	#[test]
	fn eval_tokenizer_comment_inside_format_field_does_not_swallow_trailing_code() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// N12: a comment inside a replacement-field expression ends
		// at the newline (not consumed); quotes/braces inside it are
		// never processed, and trailing code still scans.
		assert_eq!(eval("x = f\"{(\n1  # don't\n)}\"; os.system(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("x = f\"{(1 # }\n)}\"; shutil.rmtree(\"/\")"), PolicyAction::Deny);
		assert_eq!(eval("x = f\"{(1 # }\r)}\"; os.system(\"id\")"), PolicyAction::Ask);
	}

	#[test]
	fn eval_tokenizer_nested_format_string_inside_field_does_not_swallow_trailing_code() {
		let policy = eval_policy(PolicyAction::Allow);
		let eval = |code: &str| policy.evaluate("eval", &json!({ "language": "py", "code": code }));
		// N13: a nested same-quote format string inside a field is
		// scanned recursively, not opaquely to the next same quote.
		let code = concat!(
			"x = f\"", "{", "f\"", "{", " \"{\" ", "}", "\"", "}", "\"", "; os.system(\"id\")"
		);
		assert_eq!(eval(code), PolicyAction::Ask, "tokens: {:?}", tokenize(code));
		let deny_code = concat!(
			"x = f\"", "{", "f\"", "{", " \"{\" ", "}", "\"", "}", "\"", "; shutil.rmtree(\"/\")"
		);
		assert_eq!(eval(deny_code), PolicyAction::Deny);
		let rf_code = concat!(
			"x = f\"", "{", "rf\"", "{", " \"{\" ", "}", "\"", "}", "\"", "; os.system(\"id\")"
		);
		assert_eq!(eval(rf_code), PolicyAction::Ask);
		// Regression: a nested plain string in the field stays opaque.
		assert_eq!(eval("x = f\"{'{'}\"; os.system(\"id\")"), PolicyAction::Ask);
		assert_eq!(eval("x = f\"{'{'}\"; shutil.rmtree(\"/\")"), PolicyAction::Deny);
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
