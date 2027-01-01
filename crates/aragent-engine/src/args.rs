use std::time::Duration;

use serde_json::Value;

use crate::{
	domain::{ApiError, Result},
	engine::{DEFAULT_EVAL_TIMEOUT_SECS, MAX_EVAL_TIMEOUT_SECS},
};

/// Split a semicolon-delimited path list at the top level only:
/// `\;`/`\{`/`\}`/`\\` are literal characters (the backslash is
/// resolved away) and `;` inside `{...}` does not split. Parts are
/// whitespace-trimmed and empties are preserved (callers decide
/// whether an empty entry is an error or is dropped).
pub(crate) fn split_path_list_escaped(raw: &str) -> Vec<String> {
	let mut parts: Vec<String> = Vec::new();
	let mut current = String::new();
	let mut depth = 0usize;
	let mut chars = raw.chars().peekable();
	while let Some(ch) = chars.next() {
		if ch == '\\' {
			match chars.peek() {
				Some(next) if matches!(next, ';' | '{' | '}' | '\\') => {
					if let Some(next) = chars.next() {
						current.push(next);
					}
				},
				_ => current.push(ch),
			}
			continue;
		}
		match ch {
			'{' => {
				depth += 1;
				current.push(ch);
			},
			'}' => {
				depth = depth.saturating_sub(1);
				current.push(ch);
			},
			';' if depth == 0 => parts.push(std::mem::take(&mut current)),
			_ => current.push(ch),
		}
	}
	parts.push(current);
	parts
		.into_iter()
		.map(|part| part.trim().to_owned())
		.collect()
}

/// Split a `;`-separated search path list (OMP TS `toPathList`
/// semantics: trim segments, drop empties; absent/blank = workspace
/// root sentinel `None`). Brace/escape-aware via
/// [`split_path_list_escaped`].
pub(crate) fn split_path_list(raw: Option<&str>) -> Vec<Option<String>> {
	let parts: Vec<Option<String>> = raw
		.map(|value| {
			split_path_list_escaped(value)
				.into_iter()
				.filter(|part| !part.is_empty())
				.map(Some)
				.collect()
		})
		.unwrap_or_default();
	if parts.is_empty() { vec![None] } else { parts }
}

#[cfg(test)]
mod split_path_list_tests {
	use super::{split_path_list, split_path_list_escaped};

	#[test]
	fn escaped_core_is_brace_and_escape_aware() {
		assert_eq!(split_path_list_escaped("a.txt;b.txt"), vec!["a.txt", "b.txt"]);
		assert_eq!(split_path_list_escaped("a{b;c};d"), vec!["a{b;c}", "d"]);
		assert_eq!(split_path_list_escaped(r"a\;b;c"), vec!["a;b", "c"]);
		assert_eq!(split_path_list_escaped(r"a\{b\}c;d"), vec!["a{b}c", "d"]);
		assert_eq!(split_path_list_escaped(r"a\\b;c"), vec![r"a\b", "c"]);
		assert_eq!(split_path_list_escaped("a.txt; b.txt "), vec!["a.txt", "b.txt"]);
		assert_eq!(split_path_list_escaped("only.txt"), vec!["only.txt"]);
		// Empties are preserved for callers that treat them as errors.
		assert_eq!(split_path_list_escaped("a;;b"), vec!["a", "", "b"]);
	}

	#[test]
	fn search_wrapper_drops_empties_and_defaults_to_root() {
		assert_eq!(split_path_list(None), vec![None]);
		assert_eq!(split_path_list(Some("")), vec![None]);
		assert_eq!(split_path_list(Some("  ")), vec![None]);
		assert_eq!(split_path_list(Some(";;")), vec![None]);
		assert_eq!(split_path_list(Some("a;;b")), vec![Some("a".to_string()), Some("b".to_string())]);
		assert_eq!(split_path_list(Some(r"a\;b;c")), vec![
			Some("a;b".to_string()),
			Some("c".to_string())
		]);
		assert_eq!(split_path_list(Some("a{b;c};d")), vec![
			Some("a{b;c}".to_string()),
			Some("d".to_string())
		]);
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

/// Resolve the `apply_patch` envelope text (decision D6):
/// `input` is canonical, `patch` is a permanent alias. Exactly
/// one of the two keys must be present — both (even when equal)
/// or neither is an error — and no other keys are accepted.
pub(crate) fn resolve_patch_input(args: &Value) -> Result<&str> {
	ensure_only_keys(args, &["input", "patch"])?;
	match (args.get("input"), args.get("patch")) {
		(Some(_), Some(_)) => {
			Err(ApiError::invalid_request("provide either input or patch, not both"))
		},
		(None, None) => {
			Err(ApiError::invalid_request("provide either input or patch with the patch envelope"))
		},
		(Some(value), None) => value
			.as_str()
			.ok_or_else(|| ApiError::invalid_request("missing string argument: input")),
		(None, Some(value)) => value
			.as_str()
			.ok_or_else(|| ApiError::invalid_request("missing string argument: patch")),
	}
}

pub(crate) fn optional_usize(args: &Value, key: &str) -> Result<Option<usize>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => {
			if let Some(number) = value.as_u64() {
				usize::try_from(number)
					.map(Some)
					.map_err(|_| ApiError::invalid_request(format!("{key} is out of range")))
			} else if let Some(number) = value.as_f64().filter(|n| n.is_finite() && *n >= 0.0) {
				// Providers sometimes emit integral floats (10.0); OMP floors.
				let floored = number.floor();
				if floored > usize::MAX as f64 {
					Err(ApiError::invalid_request(format!("{key} is out of range")))
				} else {
					Ok(Some(floored as usize))
				}
			} else {
				Err(ApiError::invalid_request(format!("{key} must be a non-negative integer")))
			}
		},
	}
}

/// Signed integer argument (read `offset`): unlike [`optional_usize`]
/// this preserves negatives (tail reads) and rejects non-integral
/// numbers instead of flooring them, so `1.5` is an error, never `1`.
pub(crate) fn optional_i64(args: &Value, key: &str) -> Result<Option<i64>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) if value.is_i64() || value.is_u64() => value
			.as_i64()
			.map(Some)
			.ok_or_else(|| ApiError::invalid_request(format!("{key} is out of range"))),
		Some(value) => match value.as_f64().filter(|number| number.is_finite()) {
			Some(number) if number.fract() == 0.0 => i64::try_from(number as i128)
				.map(Some)
				.map_err(|_| ApiError::invalid_request(format!("{key} is out of range"))),
			Some(_) => Err(ApiError::invalid_request(format!("{key} must be an integer"))),
			None => Err(ApiError::invalid_request(format!("{key} must be an integer"))),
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

/// Eval timeout (OMP eval.ts:97): absent = default, 0 = no deadline
/// (`Duration::ZERO`, which the shell port maps to effectively-unbounded),
/// otherwise clamped to `MAX_EVAL_TIMEOUT_SECS`.
/// Eval timeout in seconds for explicit-timeout calls (absent
/// timeouts resolve to the configured default at execute time,
/// where `ToolLimits` is available; explicit 0 stays unbounded).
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

/// Largest char boundary `<= max` (shared truncation floor).
pub fn floor_char_boundary(text: &str, max: usize) -> usize {
	let mut end = max.min(text.len());
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	end
}

pub(crate) fn truncate_text(text: &str, max: usize) -> (String, bool) {
	if text.len() <= max {
		return (text.to_string(), false);
	}
	let end = floor_char_boundary(text, max);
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
		let cut = floor_char_boundary(first, budget);
		out.push_str(&first[..cut]);
		shown_lines = 1;
	}
	out.push_str(&format!(
		"\n… [truncated: showing {shown_lines} of {total_lines} lines ({total_bytes} bytes); use \
		 offset/limit or a narrower path]"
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

		let many = (0..100)
			.map(|i| format!("line{i}"))
			.collect::<Vec<_>>()
			.join("\n");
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
mod shell_cwd_tests {
	use super::shell_single_quote;

	#[test]
	fn single_quote_escapes_literal_quotes() {
		// Kept for the eval path, which still embeds paths in shell
		// command text; `bash` cwd no longer travels through a
		// quoted string (typed `Shell::exec_with_progress` cwd).
		assert_eq!(shell_single_quote("/ws/sub"), "'/ws/sub'");
		assert_eq!(shell_single_quote("a'b"), "'a'\\''b'");
	}
}

#[cfg(test)]
mod ensure_only_keys_tests {
	use serde_json::{Value, json};

	use super::ensure_only_keys;

	#[test]
	fn non_object_arguments_are_rejected() {
		for args in [json!([]), json!("x"), json!(1), Value::Null] {
			let error =
				ensure_only_keys(&args, &["path"]).expect_err("non-object arguments must fail");
			assert!(error.message.contains("must be an object"), "{}", error.message);
		}
	}

	#[test]
	fn object_keys_are_still_checked() {
		assert!(ensure_only_keys(&json!({"path": "a"}), &["path"]).is_ok());
		let error =
			ensure_only_keys(&json!({"bogus": 1}), &["path"]).expect_err("unknown key must fail");
		assert!(error.message.contains("bogus"), "{}", error.message);
	}

	#[test]
	fn unknown_key_suggests_nearest_accepted_key_but_still_fails() {
		let error = ensure_only_keys(&json!({"pathh": "a"}), &["path", "old", "new"])
			.expect_err("typo key must still fail");
		assert!(error.message.contains("unknown argument: pathh"), "{}", error.message);
		assert!(error.message.contains("(did you mean `path`?)"), "{}", error.message);
		let prefix = ensure_only_keys(&json!({"pat": "a"}), &["path", "old"])
			.expect_err("prefix key must still fail");
		assert!(prefix.message.contains("(did you mean `path`?)"), "{}", prefix.message);
	}

	#[test]
	fn suggest_tool_names_matches_trailing_segment() {
		let candidates: Vec<String> = ["read", "grep", "apply_patch"]
			.iter()
			.map(|name| (*name).to_string())
			.collect();
		assert_eq!(super::suggest_tool_names("mcp__read", &candidates), vec!["read".to_string()]);
		assert_eq!(super::suggest_tool_names("server_grep", &candidates), vec!["grep".to_string()]);
		assert!(super::suggest_tool_names("read", &candidates).is_empty());
		assert!(super::suggest_tool_names("totally_unknown", &candidates).is_empty());
		let error = super::unknown_tool_error("mcp__read", &candidates);
		assert!(
			error.message.starts_with("unknown tool: mcp__read") && error.message.contains("read"),
			"{}",
			error.message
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

/// Reject any argument key outside `allowed`, naming the first
/// offender, the accepted keys, and a nearest-key hint when it looks
/// like a typo (strict `Err` is preserved; nothing is dropped).
pub(crate) fn ensure_only_keys(args: &Value, allowed: &[&str]) -> Result<()> {
	if !args.is_object() {
		return Err(ApiError::invalid_request(format!(
			"arguments must be an object (accepted: {})",
			allowed.join(", ")
		)));
	}
	if let Some(object) = args.as_object() {
		for key in object.keys() {
			if !allowed.contains(&key.as_str()) {
				let candidates: Vec<String> = allowed.iter().map(|name| (*name).to_string()).collect();
				let hint = crate::config::did_you_mean(key, &candidates)
					.map(|nearest| format!(" (did you mean `{nearest}`?)"))
					.unwrap_or_default();
				return Err(ApiError::invalid_request(format!(
					"unknown argument: {key} (accepted: {}){hint}",
					allowed.join(", ")
				)));
			}
		}
	}
	Ok(())
}

/// Shortest suggestable trailing segment; below this the match is noise.
const MIN_TOOL_NAME_SUGGESTION_SEGMENT: usize = 3;
/// Cap on names listed for an ambiguous miss.
const MAX_TOOL_NAME_SUGGESTIONS: usize = 3;

/// Tool names sharing a trailing `_`-delimited segment with `name`
/// (trailing-segment suggestion ported from oh-my-pi, MIT; see
/// `THIRD-PARTY-NOTICES.txt`). Advisory only — never selects a tool.
pub(crate) fn suggest_tool_names(name: &str, candidates: &[String]) -> Vec<String> {
	if candidates.is_empty() {
		return Vec::new();
	}
	let mut segments: Vec<&str> = Vec::new();
	for boundary in ["__", "_"] {
		if let Some(index) = name.rfind(boundary) {
			let segment = &name[index + boundary.len()..];
			if segment.len() >= MIN_TOOL_NAME_SUGGESTION_SEGMENT && !segments.contains(&segment) {
				segments.push(segment);
			}
		}
	}
	if segments.is_empty() {
		return Vec::new();
	}
	segments.sort_by_key(|segment| std::cmp::Reverse(segment.len()));
	let mut matches: Vec<String> = Vec::new();
	for segment in segments {
		for candidate in candidates {
			if candidate == name || matches.contains(candidate) {
				continue;
			}
			if candidate == segment || candidate.ends_with(&format!("_{segment}")) {
				matches.push(candidate.clone());
				if matches.len() >= MAX_TOOL_NAME_SUGGESTIONS {
					return matches;
				}
			}
		}
	}
	matches
}

/// `unknown tool: {name}` plus an advisory trailing-segment suggestion
/// when the registry holds a plausible intended target.
pub(crate) fn unknown_tool_error(name: &str, candidates: &[String]) -> ApiError {
	let suggestions = suggest_tool_names(name, candidates);
	let message = match suggestions.len() {
		0 => format!("unknown tool: {name}"),
		1 => format!("unknown tool: {name} — did you mean {}?", suggestions[0]),
		_ => format!(
			"unknown tool: {name} — closest available: {}",
			suggestions
				.iter()
				.take(MAX_TOOL_NAME_SUGGESTIONS)
				.cloned()
				.collect::<Vec<_>>()
				.join(", ")
		),
	};
	ApiError::invalid_request(message)
}

pub(crate) fn summarize_tool(name: &str, args: &Value) -> String {
	summarize_tool_with(crate::tools::shared_registry(), name, args)
}

/// [`summarize_tool`] against an explicit registry (per-actor tool
/// sets); the shared-registry form above stays for tests/callers
/// without an actor registry.
pub(crate) fn summarize_tool_with(
	registry: &crate::ports::ToolRegistry,
	name: &str,
	args: &Value,
) -> String {
	summarize_tool_capped_with(registry, name, args, 160)
}

/// Approval prompt body (OMP `formatApprovalPrompt`/`truncateForPrompt`):
/// same one-line tool summary, with room for long commands and payloads.
pub(crate) fn approval_prompt_text(name: &str, args: &Value) -> String {
	approval_prompt_text_with(crate::tools::shared_registry(), name, args)
}

/// [`approval_prompt_text`] against an explicit registry.
pub(crate) fn approval_prompt_text_with(
	registry: &crate::ports::ToolRegistry,
	name: &str,
	args: &Value,
) -> String {
	summarize_tool_capped_with(registry, name, args, 2000)
}

/// Delegate to the named tool's own `Tool::summarize`; unknown names
/// fall back to the bare name (the former match's `_` arm). The cap
/// truncation is unchanged from the former name-switch implementation.
/// MCP tools (`mcp__*`) are exempt from the cap only at approval
/// scale (`cap >= 2000`, the approval prompt path): their
/// `summarize` carries the full JSON arguments and approvals/policy
/// must see every argument verbatim (ATT-45 8.2) — the prompt
/// reaches the user untruncated so no argument can hide behind an
/// ellipsis. Live `ToolStarted` summaries use the 160-byte cap and
/// stay bounded one-liners.
fn summarize_tool_capped_with(
	registry: &crate::ports::ToolRegistry,
	name: &str,
	args: &Value,
	cap: usize,
) -> String {
	let raw = registry
		.by_name(name)
		.map_or_else(|| name.to_string(), |tool| tool.summarize(args));
	if name.starts_with("mcp__") && cap >= 2000 {
		if registry.by_name(name).is_none() {
			return match serde_json::to_string(args) {
				Ok(serialized) => format!("{name} {serialized}"),
				Err(_) => raw,
			};
		}
		return raw;
	}
	let (text, _) = truncate_text(&raw, cap);
	text
}

#[cfg(test)]
mod floor_char_boundary_tests {
	use super::floor_char_boundary;

	#[test]
	fn floors_to_char_boundary_inside_multibyte_sequences() {
		// "aé" = 'a' (1 B) + 'é' (2 B): budget 2 lands mid-é.
		assert_eq!(floor_char_boundary("aé", 2), 1);
		assert_eq!(floor_char_boundary("aé", 3), 3);
		// 4-byte emoji after ASCII.
		assert_eq!(floor_char_boundary("x😀y", 4), 1);
		assert_eq!(floor_char_boundary("x😀y", 5), 5);
	}

	#[test]
	fn zero_and_overflow_budgets_are_total() {
		assert_eq!(floor_char_boundary("héllo", 0), 0);
		assert_eq!(floor_char_boundary("héllo", usize::MAX), 6);
		assert_eq!(floor_char_boundary("", 10), 0);
	}
}
