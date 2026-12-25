use std::time::Duration;

use serde_json::Value;

use crate::{
	domain::{ApiError, Result},
	engine::{DEFAULT_EVAL_TIMEOUT_SECS, MAX_EVAL_TIMEOUT_SECS},
};

/// Split a `;`-separated path list (OMP TS `toPathList` semantics: trim
/// segments, drop empties; absent/blank = workspace root sentinel `None`).
pub(crate) fn split_path_list(raw: Option<&str>) -> Vec<Option<String>> {
	let parts: Vec<Option<String>> = raw
		.map(|value| {
			value
				.split(';')
				.map(str::trim)
				.filter(|part| !part.is_empty())
				.map(|part| Some(part.to_string()))
				.collect()
		})
		.unwrap_or_default();
	if parts.is_empty() {
		vec![None]
	} else {
		parts
	}
}

pub(crate) fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
	args
		.get(key)
		.and_then(Value::as_str)
		.ok_or_else(|| ApiError::invalid_request(format!("missing string argument: {key}")))
}

pub(crate) fn required_nonempty_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
	let value = required_str(args, key)?;
	if value.trim().is_empty() {
		return Err(ApiError::invalid_request(format!("argument must not be empty: {key}")));
	}
	Ok(value)
}

/// Lenient required string: whitespace-only values pass (a single space
/// is a legitimate edit `old`/grep `pattern`); only a truly empty string
/// is rejected.
pub(crate) fn required_present_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
	let value = required_str(args, key)?;
	if value.is_empty() {
		return Err(ApiError::invalid_request(format!("argument must not be empty: {key}")));
	}
	Ok(value)
}

pub(crate) fn optional_usize(args: &Value, key: &str) -> Result<Option<usize>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => {
			if let Some(number) = value.as_u64() {
				usize::try_from(number)
					.map(Some)
					.map_err(|_| ApiError::invalid_request(format!("{key} is out of range")))
			} else if let Some(number) =
				value.as_f64().filter(|n| n.is_finite() && *n >= 0.0)
			{
				// Providers sometimes emit integral floats (10.0); OMP floors.
				let floored = number.floor();
				if floored > usize::MAX as f64 {
					Err(ApiError::invalid_request(format!("{key} is out of range")))
				} else {
					Ok(Some(floored as usize))
				}
			} else {
				Err(ApiError::invalid_request(format!(
					"{key} must be a non-negative integer"
				)))
			}
		},
	}
}

pub(crate) fn optional_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => value
			.as_str()
			.map(Some)
			.ok_or_else(|| ApiError::invalid_request(format!("{key} must be a string"))),
	}
}

pub(crate) fn optional_bool(args: &Value, key: &str) -> Result<Option<bool>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => value
			.as_bool()
			.map(Some)
			.ok_or_else(|| ApiError::invalid_request(format!("{key} must be a boolean"))),
	}
}

pub(crate) fn optional_f64(args: &Value, key: &str) -> Result<Option<f64>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => value
			.as_f64()
			.filter(|number| number.is_finite())
			.map(Some)
			.ok_or_else(|| ApiError::invalid_request(format!("{key} must be a number"))),
	}
}

/// Single-quote a value for POSIX shell embedding.
pub(crate) fn shell_single_quote(value: &str) -> String {
	format!("'{}'", value.replace('\'', "'\\''"))
}

/// Reject `bash` `pty`/`async` true values explicitly (OMP bash.ts:319-342
/// schema includes them, but this host has no PTY/background mode — a
/// documented remaining gap, never a silent ignore). False/absent keeps
/// the default synchronous non-PTY behavior.
pub(crate) fn ensure_bash_pty_async_supported(args: &Value) -> Result<()> {
	if optional_bool(args, "pty")? == Some(true) {
		return Err(ApiError::invalid_request("bash pty mode is not supported by this host"));
	}
	if optional_bool(args, "async")? == Some(true) {
		return Err(ApiError::invalid_request("bash async mode is not supported by this host"));
	}
	Ok(())
}

/// Wrap `command` in a subshell that `cd`s first (OMP bash.ts `cwd`):
/// `(cd -- <quoted> && (<command>\n))`. The whole command runs in an
/// inner subshell grouped behind `&&`, so when `cd` fails nothing in
/// the command (no `;`/`||`/newline tail) executes in the old cwd —
/// with the plain `(cd && <command>)` form such tails escaped the
/// `&&`. The inner subshell's exit status is the command's; a failed
/// `cd` propagates its own status. The newline before the closing
/// parens keeps heredoc terminator lines and trailing `#` comments
/// from absorbing them. The outer subshell keeps the persistent
/// shell's cwd unchanged after the call. The `(cd -- '<dir>' && `
/// prefix is unchanged: aragent-android's `parse_wrapped_cwd` gates
/// on exactly that prefix plus the ` && ` after the quoted dir.
/// Resolution: an absolute `cwd` is used as-is; a relative one
/// resolves against the workspace root when the host workspace
/// exposes it, otherwise against the shell's current directory.
/// Containment (rejecting absolute/`..` escapes) stays with the host
/// shell adapter that owns the workspace root (android:
/// `ContainedRoot::resolve_cwd` in `PiShellAdapter`).
pub(crate) fn bash_command_with_cwd(
	command: &str,
	cwd: &str,
	workspace_root: Option<&std::path::Path>,
) -> String {
	let resolved = if std::path::Path::new(cwd).is_absolute() {
		cwd.to_string()
	} else if let Some(root) = workspace_root {
		root.join(cwd).to_string_lossy().into_owned()
	} else {
		cwd.to_string()
	};
	format!("(cd -- {} && ({command}\n))", shell_single_quote(&resolved))
}

/// Eval timeout (OMP eval.ts:97): absent = default, 0 = no deadline
/// (`Duration::ZERO`, which the shell port maps to effectively-unbounded),
/// otherwise clamped to `MAX_EVAL_TIMEOUT_SECS`.
pub(crate) fn eval_timeout_duration(args: &Value) -> Result<Duration> {
	match optional_usize(args, "timeout")? {
		None => Ok(Duration::from_secs(u64::try_from(DEFAULT_EVAL_TIMEOUT_SECS).unwrap_or(30))),
		Some(0) => Ok(Duration::ZERO),
		Some(seconds) => {
			Ok(Duration::from_secs(u64::try_from(seconds.min(MAX_EVAL_TIMEOUT_SECS)).unwrap_or(3600)))
		},
	}
}

/// Bracketed timeout line appended to bash/eval output (OMP bash.ts:
/// `[Command timed out after {secs} seconds]` when a finite timeout was
/// requested, plain `[Command timed out]` otherwise).
pub(crate) fn command_timeout_notice(timeout: Option<Duration>) -> String {
	match timeout {
		Some(duration) if !duration.is_zero() => {
			format!("[Command timed out after {} seconds]", duration.as_secs())
		},
		_ => "[Command timed out]".to_string(),
	}
}

pub(crate) fn truncate_text(text: &str, max: usize) -> (String, bool) {
	if text.len() <= max {
		return (text.to_string(), false);
	}
	let mut end = max;
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	let mut output = String::with_capacity(end + 16);
	output.push_str(&text[..end]);
	output.push_str("\n… [truncated]");
	(output, true)
}

/// Head truncation for read-side tools (OMP parity: line-boundary cut with
/// counts, `DEFAULT_MAX_BYTES` 50 KiB / `DEFAULT_MAX_LINES` 3000 head room).
/// Bash keeps [`truncate_text`] — the shell host adapter already tail-caps
/// raw output before this second-stage bound.
pub(crate) fn truncate_head(text: &str, max: usize) -> (String, bool) {
	const HEAD_MAX_BYTES: usize = 50 * 1024;
	const HEAD_MAX_LINES: usize = 3000;
	let budget = max.min(HEAD_MAX_BYTES);
	let total_bytes = text.len();
	// Single pass over the lines: build the head only until the
	// byte/line caps first refuse a line (the head is contiguous —
	// later lines are only counted for the footer), remembering the
	// first line for the over-budget-single-line fallback. A 4 MiB
	// single line is scanned once, not once to count and once to cut.
	let mut out = String::new();
	let mut shown_lines = 0usize;
	let mut total_lines = 0usize;
	let mut wrote_any = false;
	let mut head_full = false;
	let mut first_line: Option<&str> = None;
	for line in text.lines() {
		total_lines += 1;
		if first_line.is_none() {
			first_line = Some(line);
		}
		if head_full {
			continue;
		}
		if shown_lines >= HEAD_MAX_LINES {
			head_full = true;
			continue;
		}
		let extra = line.len() + usize::from(wrote_any);
		if out.len() + extra > budget {
			head_full = true;
			continue;
		}
		if wrote_any {
			out.push('\n');
		}
		out.push_str(line);
		wrote_any = true;
		shown_lines += 1;
	}
	if total_bytes <= budget && total_lines <= HEAD_MAX_LINES {
		return (text.to_string(), false);
	}
	if !wrote_any {
		// Single over-budget line: show its char-boundary prefix.
		let first = first_line.unwrap_or("");
		let mut cut = budget;
		while cut > 0 && !first.is_char_boundary(cut) {
			cut -= 1;
		}
		out.push_str(&first[..cut.min(first.len())]);
		shown_lines = 1;
	}
	out.push_str(&format!(
		"\n… [truncated: showing {shown_lines} of {total_lines} lines ({total_bytes} bytes); use offset/limit or a narrower path]"
	));
	(out, true)
}

#[cfg(test)]
mod truncate_head_tests {
	use super::truncate_head;

	#[test]
	fn head_truncation_is_line_bounded_with_counts() {
		let (text, truncated) = truncate_head("a\nb", 100);
		assert_eq!(text, "a\nb");
		assert!(!truncated);

		let many = (0..100).map(|i| format!("line{i}")).collect::<Vec<_>>().join("\n");
		let (text, truncated) = truncate_head(&many, 50);
		assert!(truncated);
		assert!(text.starts_with("line0\n"), "head kept: {text:.60}");
		assert!(text.contains("showing 8 of 100 lines"), "counts: {text:.120}");

		let long_line = "x".repeat(100);
		let (text, truncated) = truncate_head(&long_line, 10);
		assert!(truncated);
		assert!(text.starts_with("xxxxxxxxxx"), "prefix kept: {text:.40}");
		assert!(text.contains("showing 1 of 1 lines"), "counts: {text:.120}");

		let tall = vec!["a"; 3001].join("\n");
		let (text, truncated) = truncate_head(&tall, usize::MAX);
		assert!(truncated);
		assert!(text.contains("showing 3000 of 3001 lines"), "line cap: {text:.120}");
		let blank_head = "\n\nabc";
		let (text, truncated) = truncate_head(blank_head, 2);
		assert!(truncated);
		assert!(text.starts_with("\n\n"), "blank lines preserved: {text:.40}");
	}
}

#[cfg(test)]
mod truncate_head_single_pass_tests {
	use super::truncate_head;

	#[test]
	fn under_budget_returns_input_byte_identical_including_crlf() {
		// The unchanged path must return the input clone, not a
		// lines()-rebuilt join (which would normalize CRLF and drop
		// a trailing newline).
		let input = "a\r\nb\r\n";
		let (text, truncated) = truncate_head(input, 100);
		assert_eq!(text, input);
		assert!(!truncated);
	}

	#[test]
	fn huge_single_line_fallback_and_exact_totals() {
		let long_line = "x".repeat(100_000);
		let (text, truncated) = truncate_head(&long_line, 10);
		assert!(truncated);
		assert!(text.starts_with("xxxxxxxxxx"), "prefix kept: {text:.40}");
		assert!(text.contains("showing 1 of 1 lines (100000 bytes)"), "counts: {text:.120}");
	}
}

#[cfg(test)]
mod bash_command_with_cwd_tests {
	use super::bash_command_with_cwd;

	#[test]
	fn cwd_wraps_command_in_inner_subshell_behind_and() {
		// Inner subshell grouped behind `&&`: a failed `cd`
		// short-circuits the whole command (no tail runs in the old
		// cwd), while the `(cd -- '<dir>' && ` prefix android's
		// `parse_wrapped_cwd` gates on is preserved verbatim.
		assert_eq!(
			bash_command_with_cwd("pwd", "sub", Some(std::path::Path::new("/ws"))),
			"(cd -- '/ws/sub' && (pwd\n))"
		);
		assert_eq!(
			bash_command_with_cwd("pwd", "/abs/dir", Some(std::path::Path::new("/ws"))),
			"(cd -- '/abs/dir' && (pwd\n))"
		);
		assert_eq!(
			bash_command_with_cwd("pwd", "sub", None),
			"(cd -- 'sub' && (pwd\n))",
			"relative cwd (no workspace root) unchanged"
		);
	}
}

pub(crate) fn combine_output(output: &crate::ports::ShellOutput) -> String {
	let mut combined = String::new();
	if !output.stdout.is_empty() {
		combined.push_str(&output.stdout);
	}
	if !output.stderr.is_empty() {
		if !combined.is_empty() && !combined.ends_with('\n') {
			combined.push('\n');
		}
		combined.push_str(&output.stderr);
	}
	combined
}

/// Reject any argument key outside `allowed` (first offender named).
pub(crate) fn ensure_only_keys(args: &Value, allowed: &[&str]) -> Result<()> {
	if let Some(object) = args.as_object() {
		for key in object.keys() {
			if !allowed.contains(&key.as_str()) {
				return Err(ApiError::invalid_request(format!("unknown argument: {key}")));
			}
		}
	}
	Ok(())
}

pub(crate) fn summarize_tool(name: &str, args: &Value) -> String {
	summarize_tool_capped(name, args, 160)
}

/// Approval prompt body (OMP `formatApprovalPrompt`/`truncateForPrompt`):
/// same one-line tool summary, with room for long commands and payloads.
pub(crate) fn approval_prompt_text(name: &str, args: &Value) -> String {
	summarize_tool_capped(name, args, 2000)
}

fn summarize_tool_capped(name: &str, args: &Value, cap: usize) -> String {
	let raw = match name {
		"read" => format!("read {}", args.get("path").and_then(Value::as_str).unwrap_or("?")),
		"write" => format!("write {}", args.get("path").and_then(Value::as_str).unwrap_or("?")),
		"edit" => format!("edit {}", args.get("path").and_then(Value::as_str).unwrap_or("?")),
		"bash" => format!("bash {}", args.get("command").and_then(Value::as_str).unwrap_or("?")),
		"glob" => format!("glob {}", args.get("pattern").and_then(Value::as_str).unwrap_or("?")),
		"grep" => format!("grep {}", args.get("pattern").and_then(Value::as_str).unwrap_or("?")),
		"ast_grep" => format!("ast_grep {}", args.get("pat").and_then(Value::as_str).unwrap_or("?")),
		"todo" => format!("todo {}", args.get("op").and_then(Value::as_str).unwrap_or("view")),
		"think" => "think".to_string(),
		"web_search" => {
			format!("web_search {}", args.get("query").and_then(Value::as_str).unwrap_or("?"))
		},
		"ask" => {
			let count = args
				.get("questions")
				.and_then(Value::as_array)
				.map_or(0, Vec::len);
			let first = args
				.get("questions")
				.and_then(Value::as_array)
				.and_then(|items| items.first())
				.and_then(|item| item.get("question"))
				.and_then(Value::as_str)
				.unwrap_or("?");
			format!("ask [{count} question(s)] {first}")
		},
		"ast_edit" => {
			let ops = args.get("ops").and_then(Value::as_array).map_or(0, Vec::len);
			let paths = args.get("paths").and_then(Value::as_array).map_or(0, Vec::len);
			format!("ast_edit [{ops} op(s) x {paths} path(s)]")
		},
		"eval" => format!("eval {}", args.get("language").and_then(Value::as_str).unwrap_or("?")),
		_ => name.to_string(),
	};
	let (text, _) = truncate_text(&raw, cap);
	text
}
