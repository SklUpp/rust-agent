use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_i64, optional_usize, required_nonempty_str, truncate_head},
	domain::{ApiError, Result},
	ports::{Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled, validate_read_range},
};

/// `read` tool: UTF-8 text read inside the workspace (legacy
/// `crates/pi-agent/src/tools/mod.rs` read arm; schema unchanged).
///
/// D3 temporary baseline (active contour only): strictly 1-based.
/// `offset: 1` is the first line, `offset: 0` is an error, a negative
/// offset without `limit` reads the tail (last `|offset|` lines), and
/// a negative offset with `limit` is an error. An inline selector on
/// the path is an accepted alias with this exact grammar (suffix
/// after the LAST `:`):
///
/// - `path:N` — line `N` only (`offset=N`, `limit=1`)
/// - `path:N-M` — lines `N..=M` (`limit=M-N+1`, requires `M>=N`)
/// - `path:N-` — lines `N..` EOF (`offset=N`, no limit)
/// - `path:-N` — tail: last `N` lines (`offset=-N`, no limit)
///
/// All numbers are 1-based; `0` anywhere in a selector is an error.
/// A selector combined with explicit `offset`/`limit` arguments is an
/// error (never silently widened). A `:` only starts a selector when
/// the suffix matches the grammar exactly, so colon-containing paths
/// like `a:b.txt` or `dir/a:1x` are read literally; a file literally
/// named `x:10-20` therefore cannot be addressed by this spelling.
/// Frozen `crates/pi-agent` keeps its own grammar, untouched.
pub struct ReadTool;

struct ReadArgs {
	path: String,
	offset: Option<i64>,
	limit: Option<usize>,
}

fn selector_number(digits: &str) -> Result<usize> {
	digits
		.parse::<usize>()
		.map_err(|_| ApiError::invalid_request("read path selector number is out of range"))
}

fn selector_line(digits: &str) -> Result<usize> {
	let line = selector_number(digits)?;
	if line == 0 {
		return Err(ApiError::invalid_request(
			"read path selector is 1-based: 0 is invalid, use :1 for the first line",
		));
	}
	Ok(line)
}

/// Split an inline `path:<range>` selector, if the suffix after the
/// last `:` matches the selector grammar exactly (see [`ReadTool`]).
/// Non-matching suffixes return `None` (the whole string is the path);
/// matching-but-invalid suffixes (`:0`, `:5-3`, overflow) are errors.
fn split_read_selector(raw: &str) -> Result<Option<ReadArgs>> {
	let Some(colon) = raw.rfind(':') else {
		return Ok(None);
	};
	let (base, suffix) = (&raw[..colon], &raw[colon + 1..]);
	if base.is_empty() || suffix.is_empty() {
		return Ok(None);
	}
	let all_digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
	let parsed = if let Some(tail) = suffix.strip_prefix('-') {
		if !all_digits(tail) {
			return Ok(None);
		}
		let count = selector_line(tail)?;
		let clamped = i64::try_from(count).unwrap_or(i64::MAX);
		ReadArgs { path: base.to_owned(), offset: Some(-clamped), limit: None }
	} else if suffix
		.bytes()
		.next()
		.is_some_and(|byte| byte.is_ascii_digit())
	{
		match suffix.split_once('-') {
			None => {
				if !all_digits(suffix) {
					return Ok(None);
				}
				ReadArgs {
					path: base.to_owned(),
					offset: Some(i64::try_from(selector_line(suffix)?).unwrap_or(i64::MAX)),
					limit: Some(1),
				}
			},
			Some((start, "")) => {
				if !all_digits(start) {
					return Ok(None);
				}
				ReadArgs {
					path: base.to_owned(),
					offset: Some(i64::try_from(selector_line(start)?).unwrap_or(i64::MAX)),
					limit: None,
				}
			},
			Some((start, end)) => {
				if !all_digits(start) || !all_digits(end) {
					return Ok(None);
				}
				let start = selector_line(start)?;
				let end = selector_line(end)?;
				if end < start {
					return Err(ApiError::invalid_request(
						"read path selector range end is before its start (1-based, e.g. :10-20)",
					));
				}
				ReadArgs {
					path: base.to_owned(),
					offset: Some(i64::try_from(start).unwrap_or(i64::MAX)),
					limit: Some(end - start + 1),
				}
			},
		}
	} else {
		return Ok(None);
	};
	Ok(Some(parsed))
}

fn parse_read_args(args: &Value) -> Result<ReadArgs> {
	ensure_only_keys(args, &["path", "offset", "limit"])?;
	let raw = required_nonempty_str(args, "path")?;
	let offset = optional_i64(args, "offset")?;
	let limit = optional_usize(args, "limit")?;
	if let Some(selected) = split_read_selector(raw)? {
		if offset.is_some() || limit.is_some() {
			return Err(ApiError::invalid_request(
				"inline line selector in path cannot be combined with offset/limit arguments",
			));
		}
		return Ok(selected);
	}
	validate_read_range(offset, limit)?;
	Ok(ReadArgs { path: raw.to_owned(), offset, limit })
}

impl Tool for ReadTool {
	fn name(&self) -> &str {
		"read"
	}

	fn description(&self) -> &str {
		"Read a UTF-8 text file inside the workspace."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"path": {
					"type": "string",
					"description": "Workspace-relative path, optionally with an inline 1-based line selector: path:N, path:N-M, path:N-, or path:-N (tail)."
				},
				"offset": {
					"type": "integer",
					"description": "1-based first line to read (1 = first line, 0 is invalid). Negative without limit reads the last |offset| lines (tail)."
				},
				"limit": {"type": "integer", "minimum": 1}
			},
			"required": ["path"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn summarize(&self, args: &Value) -> String {
		format!("read {}", args.get("path").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		let _ = parse_read_args(args)?;
		Ok(())
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			if is_cancelled(&ctx.cancel) {
				return Err(ApiError::cancelled());
			}
			let parsed = parse_read_args(&args)?;
			let text = ctx
				.workspace
				.read_text(&parsed.path, parsed.offset, parsed.limit)
				.await?;
			let (content, truncated) = truncate_head(&text, ctx.max_output_bytes);
			Ok(ToolExecution::success(content, truncated))
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn valid(args: Value) -> bool {
		ReadTool.validate(&args, 0).is_ok()
	}

	fn invalid(args: Value) -> String {
		ReadTool
			.validate(&args, 0)
			.expect_err("must be rejected")
			.message
	}

	#[test]
	fn offset_zero_and_non_integer_are_errors() {
		assert!(invalid(json!({"path": "a.txt", "offset": 0})).contains("1-based"));
		assert!(invalid(json!({"path": "a.txt", "offset": 1.5})).contains("integer"));
		assert!(invalid(json!({"path": "a.txt", "offset": "3"})).contains("integer"));
		assert!(valid(json!({"path": "a.txt", "offset": 1})));
		assert!(valid(json!({"path": "a.txt", "offset": 10.0})), "integral float");
	}

	#[test]
	fn negative_offset_is_tail_without_limit_only() {
		assert!(valid(json!({"path": "a.txt", "offset": -5})));
		assert!(invalid(json!({"path": "a.txt", "offset": -5, "limit": 2})).contains("limit"));
		assert!(invalid(json!({"path": "a.txt", "offset": 1, "limit": 0})).contains("at least 1"));
	}

	#[test]
	fn inline_selectors_parse_and_conflict_with_explicit_args() {
		for (path, offset, limit) in [
			("a.txt:10", Some(10), Some(1)),
			("a.txt:10-20", Some(10), Some(11)),
			("a.txt:10-", Some(10), None),
			("a.txt:-3", Some(-3), None),
		] {
			let parsed = split_read_selector(path)
				.expect("selector")
				.expect("matched");
			assert_eq!(parsed.path, "a.txt", "{path}");
			assert_eq!(parsed.offset, offset, "{path}");
			assert_eq!(parsed.limit, limit, "{path}");
			assert!(valid(json!({"path": path})), "{path}");
		}
		assert!(invalid(json!({"path": "a.txt:10-20", "offset": 5})).contains("selector"));
		assert!(invalid(json!({"path": "a.txt:10-20", "limit": 5})).contains("selector"));
		assert!(invalid(json!({"path": "a.txt:0-5"})).contains("1-based"));
		assert!(invalid(json!({"path": "a.txt:5-3"})).contains("before its start"));
		assert!(invalid(json!({"path": "a.txt:-0"})).contains("1-based"));
	}

	#[test]
	fn colon_containing_paths_are_not_selectors() {
		for path in ["a:b.txt", "dir/a:1x", "dir/a:", "C:/x.txt"] {
			assert!(split_read_selector(path).expect("parse").is_none(), "{path}");
			assert!(valid(json!({"path": path})), "{path}");
		}
	}
}
