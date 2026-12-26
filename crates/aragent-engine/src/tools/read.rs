use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_i64, optional_usize, required_nonempty_str, truncate_head},
	domain::{ApiError, Result},
	ports::{
		LineRange, Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled,
		parse_line_ranges, validate_read_range,
	},
};

/// `read` tool: UTF-8 text read inside the workspace (legacy
/// `crates/pi-agent/src/tools/mod.rs` read arm; schema unchanged).
///
/// D3 baseline (active contour only): strictly 1-based.
/// `offset: 1` is the first line, `offset: 0` is an error, a negative
/// offset without `limit` reads the tail (last `|offset|` lines), and
/// a negative offset with `limit` is an error. An inline selector on
/// the path is an accepted alias (suffix after the LAST `:`):
///
/// - `path:N` — line `N` only (`offset=N`, `limit=1`)
/// - `path:N-M` — lines `N..=M` (`limit=M-N+1`, requires `M>=N`)
/// - `path:N-` — lines `N..` EOF (`offset=N`, no limit)
/// - `path:-N` — tail: last `N` lines (`offset=-N`, no limit)
/// - `path:N+K` — `K` lines from `N` (`limit=K`, requires `K>=1`)
/// - `path:N..M` / `path:N..` — `..` aliases `-`
/// - `path:L...` — an optional `L` prefix on either number
/// - `path:R1,R2,...` — a comma-separated range list, sorted and
///   merged; more than one surviving range renders `{line}|{text}`
///   numbered blocks via `Workspace::read_ranges`, with past-EOF
///   ranges reported as `[Range ... is beyond end of file ...]`
///   notices (OMP TS `read.ts:976`), never silently dropped. A list
///   merging to one range keeps the exact D3 window semantics.
///
/// A semicolon-delimited path list (`a.txt;b.txt:1-2;c.txt`) reads
/// each part in order through the same single-target helper: the
/// content is prefixed with `Note: interpreted as N paths: ...`,
/// a failed part renders `[Could not read {part}: {msg}]` in place
/// (successful parts still return), and the execution is `ok` only
/// when no part failed, carrying the first failure as its error
/// (OMP TS `read.ts:724-770`). The splitter is brace/escape-aware
/// at the top level (`\;`, `\{`, `\}`, `\\` are literals; `;` inside
/// `{...}` does not split). Deferred: OMP's comma/whitespace list
/// heuristics, brace expansion, and out-of-workspace absolute paths
/// (paths stay strict workspace-relative via `Workspace`, which
/// rejects absolutes). A `:` only starts a selector when the suffix
/// matches the grammar exactly, so colon-containing paths like
/// `a:b.txt` or `dir/a:1x` are read literally; a file literally
/// named `x:10-20` therefore cannot be addressed by this spelling
/// (the OMP literal-file `lstat` probe is deferred — no `Workspace`
/// existence probe exists yet). All numbers are 1-based; `0`
/// anywhere in a selector is an error. A selector or a path list
/// combined with explicit `offset`/`limit` arguments is an error
/// (never silently widened). Every execution carries
/// `details.displayReadTargets`: one display spec per file
/// (`path`, or `path:range[,range...]` with the path as passed),
/// plus `details.notes` when a list note, per-part errors, or
/// past-EOF notices exist. Frozen `crates/pi-agent` keeps its own
/// grammar, untouched.
pub struct ReadTool;

#[derive(Debug, Clone, PartialEq)]
enum TargetKind {
	Window { offset: Option<i64>, limit: Option<usize> },
	Ranges(Vec<LineRange>),
}

#[derive(Debug, Clone, PartialEq)]
struct ParsedTarget {
	/// The part as passed (trimmed, escapes resolved), for notes.
	raw: String,
	/// Workspace-relative path with any selector stripped.
	path: String,
	kind: TargetKind,
}

impl ParsedTarget {
	/// Display spec for `details.displayReadTargets`: the path as
	/// passed, plus `:range[,range...]` when a selector/window
	/// narrows the read (omitted for a whole-file read).
	fn display_spec(&self) -> String {
		match &self.kind {
			TargetKind::Ranges(ranges) => {
				let joined = ranges
					.iter()
					.map(LineRange::selector)
					.collect::<Vec<_>>()
					.join(",");
				format!("{}:{joined}", self.path)
			},
			TargetKind::Window { offset, limit } => match offset {
				Some(value) if *value < 0 => format!("{}:-{}", self.path, value.unsigned_abs()),
				Some(value) => {
					let start = usize::try_from(*value).unwrap_or(usize::MAX);
					match limit {
						None if start == 1 => self.path.clone(),
						None => format!("{}:{start}-", self.path),
						Some(count) if *count <= 1 => format!("{}:{start}", self.path),
						Some(count) => {
							format!("{}:{start}-{}", self.path, start.saturating_add(count - 1))
						},
					}
				},
				None => match limit {
					None => self.path.clone(),
					Some(count) if *count <= 1 => format!("{}:1", self.path),
					Some(count) => format!("{}:1-{count}", self.path),
				},
			},
		}
	}
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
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

fn range_to_window(path: &str, raw: &str, range: &LineRange) -> ParsedTarget {
	let offset = i64::try_from(range.start).unwrap_or(i64::MAX);
	let limit = range.end.map(|end| end - range.start + 1);
	ParsedTarget {
		raw: raw.to_owned(),
		path: path.to_owned(),
		kind: TargetKind::Window { offset: Some(offset), limit },
	}
}

/// Split an inline `path:<selector>` target, if the suffix after the
/// last `:` matches the selector grammar exactly (see [`ReadTool`]).
/// Non-matching suffixes return `None` (the whole string is the
/// path); matching-but-invalid suffixes (`:0`, `:5-3`, overflow)
/// are errors. A tail suffix (`:-N`) keeps its D3 window form; a
/// single merged range becomes a window; a comma list surviving
/// as more than one range becomes [`TargetKind::Ranges`].
fn split_read_target(raw: &str) -> Result<Option<ParsedTarget>> {
	let Some(colon) = raw.rfind(':') else {
		return Ok(None);
	};
	let (base, suffix) = (&raw[..colon], &raw[colon + 1..]);
	if base.is_empty() || suffix.is_empty() {
		return Ok(None);
	}
	if let Some(tail) = suffix.strip_prefix('-') {
		if !tail.is_empty() && tail.bytes().all(|byte| byte.is_ascii_digit()) {
			let count = selector_line(tail)?;
			let clamped = i64::try_from(count).unwrap_or(i64::MAX);
			return Ok(Some(ParsedTarget {
				raw: raw.to_owned(),
				path: base.to_owned(),
				kind: TargetKind::Window { offset: Some(-clamped), limit: None },
			}));
		}
	}
	let Some(ranges) = parse_line_ranges(suffix)? else {
		return Ok(None);
	};
	if ranges.len() == 1 {
		return Ok(Some(range_to_window(base, raw, &ranges[0])));
	}
	Ok(Some(ParsedTarget {
		raw: raw.to_owned(),
		path: base.to_owned(),
		kind: TargetKind::Ranges(ranges),
	}))
}

/// Legacy single-range view of [`split_read_target`], kept for the
/// D3 tests: a multi-range selector is an error here, never a
/// silently narrowed first range.
#[cfg(test)]
fn split_read_selector(raw: &str) -> Result<Option<ReadArgs>> {
	let Some(target) = split_read_target(raw)? else {
		return Ok(None);
	};
	match target.kind {
		TargetKind::Window { offset, limit } => {
			Ok(Some(ReadArgs { path: target.path, offset, limit }))
		},
		TargetKind::Ranges(_) => Err(ApiError::invalid_request(
			"read path selector contains multiple ranges, which a single offset/limit window cannot represent",
		)),
	}
}

/// Split a semicolon-delimited path list at the top level only:
/// `\;`/`\{`/`\}`/`\\` are literal characters (the backslash is
/// resolved away) and `;` inside `{...}` does not split. Parts are
/// whitespace-trimmed. No brace expansion and no comma/whitespace
/// heuristic (deferred OMP behaviors).
fn split_path_list(raw: &str) -> Vec<String> {
	let mut parts: Vec<String> = Vec::new();
	let mut current = String::new();
	let mut depth = 0usize;
	let mut chars = raw.chars().peekable();
	while let Some(ch) = chars.next() {
		if ch == '\\' {
			match chars.peek() {
				Some(next) if matches!(next, ';' | '{' | '}' | '\\') => {
					current.push(chars.next().expect("peeked char"));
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

fn literal_target(raw: &str) -> ParsedTarget {
	ParsedTarget {
		raw: raw.to_owned(),
		path: raw.to_owned(),
		kind: TargetKind::Window { offset: None, limit: None },
	}
}

fn parse_read_request(args: &Value) -> Result<Vec<ParsedTarget>> {
	ensure_only_keys(args, &["path", "offset", "limit"])?;
	let raw = required_nonempty_str(args, "path")?;
	let offset = optional_i64(args, "offset")?;
	let limit = optional_usize(args, "limit")?;
	let parts = split_path_list(raw);
	if parts.len() > 1 {
		if offset.is_some() || limit.is_some() {
			return Err(ApiError::invalid_request(
				"offset/limit arguments cannot be combined with a semicolon-delimited read path list",
			));
		}
		let mut targets = Vec::with_capacity(parts.len());
		for part in &parts {
			if part.is_empty() {
				return Err(ApiError::invalid_request("read path list contains an empty entry"));
			}
			targets.push(split_read_target(part)?.unwrap_or_else(|| literal_target(part)));
		}
		return Ok(targets);
	}
	let single = &parts[0];
	if let Some(selected) = split_read_target(single)? {
		if offset.is_some() || limit.is_some() {
			return Err(ApiError::invalid_request(
				"inline line selector in path cannot be combined with offset/limit arguments",
			));
		}
		return Ok(vec![selected]);
	}
	validate_read_range(offset, limit)?;
	Ok(vec![ParsedTarget {
		raw: single.clone(),
		path: single.clone(),
		kind: TargetKind::Window { offset, limit },
	}])
}

fn read_details(display_targets: &[String], notes: &[String]) -> Value {
	let mut details = json!({ "displayReadTargets": display_targets });
	if !notes.is_empty() {
		details["notes"] = json!(notes);
	}
	details
}

struct OneRead {
	content: String,
	display: String,
	note: Option<String>,
}

async fn read_one(ctx: &ToolContext<'_>, target: &ParsedTarget) -> Result<OneRead> {
	match &target.kind {
		TargetKind::Window { offset, limit } => {
			let text = ctx
				.workspace
				.read_text_cancelled(&target.path, *offset, *limit, ctx.cancel.clone())
				.await?;
			Ok(OneRead { content: text, display: target.display_spec(), note: None })
		},
		TargetKind::Ranges(ranges) => {
			let result = ctx
				.workspace
				.read_ranges_cancelled(&target.path, ranges, ctx.cancel.clone())
				.await?;
			let mut blocks: Vec<String> = Vec::new();
			let mut notices: Vec<String> = Vec::new();
			for slice in &result.slices {
				let range = slice.range;
				if range.start > result.total_lines {
					notices.push(format!(
						"[Range {range} is beyond end of file ({} lines total); skipped]",
						result.total_lines
					));
					continue;
				}
				if slice.content.is_empty() {
					continue;
				}
				let mut lines: Vec<String> = Vec::new();
				for (index, segment) in slice.content.split_inclusive('\n').enumerate() {
					let line = segment.strip_suffix('\n').unwrap_or(segment);
					let line = line.strip_suffix('\r').unwrap_or(line);
					lines.push(format!("{}|{line}", range.start + index));
				}
				if !lines.is_empty() {
					blocks.push(lines.join("\n"));
				}
			}
			let mut content = blocks.join("\n");
			for notice in &notices {
				if !content.is_empty() {
					content.push('\n');
				}
				content.push_str(notice);
			}
			let note = if notices.is_empty() {
				None
			} else {
				Some(notices.join("\n"))
			};
			Ok(OneRead { content, display: target.display_spec(), note })
		},
	}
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
					"description": "Workspace-relative path, optionally with an inline 1-based line selector: path:N, path:N-M, path:N-, path:N+K, path:N..M, path:-N (tail), or a comma-separated list of ranges; multiple paths may be semicolon-delimited."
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
		let _ = parse_read_request(args)?;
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
			let targets = parse_read_request(&args)?;
			if targets.len() == 1 {
				let one = read_one(ctx, &targets[0]).await?;
				let (content, truncated) = truncate_head(&one.content, ctx.limits.max_output_bytes);
				let notes: Vec<String> = one.note.into_iter().collect();
				let details = read_details(std::slice::from_ref(&one.display), &notes);
				return Ok(ToolExecution::success(content, truncated).with_details(Some(details)));
			}
			let notice = format!(
				"Note: interpreted as {} paths: {}",
				targets.len(),
				targets
					.iter()
					.map(|target| target.raw.as_str())
					.collect::<Vec<_>>()
					.join(", ")
			);
			let mut notes = vec![notice.clone()];
			let mut contents = vec![notice];
			let mut displays: Vec<String> = Vec::with_capacity(targets.len());
			let mut first_error: Option<ApiError> = None;
			for target in &targets {
				if is_cancelled(&ctx.cancel) {
					return Err(ApiError::cancelled());
				}
				match read_one(ctx, target).await {
					Ok(one) => {
						if let Some(note) = &one.note {
							notes.push(note.clone());
						}
						contents.push(one.content);
						displays.push(one.display);
					},
					Err(error) => {
						let message = format!("Could not read {}: {}", target.raw, error.message);
						notes.push(message.clone());
						contents.push(format!("[{message}]"));
						displays.push(target.display_spec());
						if first_error.is_none() {
							first_error = Some(error);
						}
					},
				}
			}
			let (content, truncated) =
				truncate_head(&contents.join("\n\n"), ctx.limits.max_output_bytes);
			let details = read_details(&displays, &notes);
			let mut execution = ToolExecution::success(content, truncated).with_details(Some(details));
			if let Some(error) = first_error {
				execution.ok = false;
				execution.error = Some(error);
			}
			Ok(execution)
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::ErrorCode;
	use crate::ports::{FileSearch, GrepRequest, ToolLimits, Workspace, slice_read_text};
	use async_trait::async_trait;
	use std::collections::HashMap;
	use std::sync::Arc;

	fn valid(args: Value) -> bool {
		ReadTool.validate(&args, 0).is_ok()
	}

	fn invalid(args: Value) -> String {
		ReadTool
			.validate(&args, 0)
			.expect_err("must be rejected")
			.message
	}

	struct MemoryWorkspace {
		files: HashMap<String, String>,
	}

	#[async_trait]
	impl Workspace for MemoryWorkspace {
		async fn read_text(
			&self,
			path: &str,
			offset: Option<i64>,
			limit: Option<usize>,
		) -> Result<String> {
			let text = self
				.files
				.get(path)
				.cloned()
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
			slice_read_text(&text, offset, limit)
		}

		async fn write_text(&self, _path: &str, _content: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}
	}

	struct FakeFileSearch;

	#[async_trait]
	impl FileSearch for FakeFileSearch {
		async fn list_files(
			&self,
			_pattern: Option<&str>,
			_sub_path: Option<&str>,
			_hidden: bool,
			_gitignore: bool,
			_limit: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<Vec<String>> {
			Ok(Vec::new())
		}

		async fn grep_text(
			&self,
			_request: &GrepRequest,
			_cancel: crate::ports::CancelSignal,
		) -> Result<String> {
			Ok(String::new())
		}

		async fn ast_grep_text(
			&self,
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<String> {
			Ok(String::new())
		}
	}

	fn test_ctx(files: &[(&str, &str)]) -> ToolContext<'static> {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		// Keep the sender alive for the context lifetime by leaking it
		// in tests: dropping it would look like cancellation-drop only
		// if polled, and ToolContext stores just the receiver.
		std::mem::forget(_tx);
		ToolContext::new(
			Arc::new(MemoryWorkspace {
				files: files
					.iter()
					.map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
					.collect(),
			}),
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_048_576),
		)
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
		for path in ["a:b.txt", "dir/a:1x", "dir/a:", "C:/x.txt", "a.txt:10+", "a.txt:10+L"] {
			assert!(split_read_selector(path).expect("parse").is_none(), "{path}");
			assert!(valid(json!({"path": path})), "{path}");
		}
	}

	#[test]
	fn extended_selector_forms_parse_to_windows() {
		for (path, offset, limit) in [
			("a.txt:10+5", Some(10), Some(5)),
			("a.txt:10..20", Some(10), Some(11)),
			("a.txt:10..", Some(10), None),
			("a.txt:L10-L20", Some(10), Some(11)),
			("a.txt:l10+2", Some(10), Some(2)),
			("a.txt:10-L12", Some(10), Some(3)),
		] {
			let parsed = split_read_selector(path)
				.expect("selector")
				.expect("matched");
			assert_eq!(parsed.path, "a.txt", "{path}");
			assert_eq!(parsed.offset, offset, "{path}");
			assert_eq!(parsed.limit, limit, "{path}");
		}
		assert!(invalid(json!({"path": "a.txt:10+0"})).contains("at least 1"));
		assert!(invalid(json!({"path": "a.txt:5-3,7"})).contains("before its start"));
		assert!(invalid(json!({"path": "a.txt:0,5"})).contains("1-based"));
		assert!(invalid(json!({"path": "a.txt:1-2,9", "offset": 1})).contains("selector"));
	}

	#[test]
	fn multi_range_selector_sorts_merges_and_displays() {
		let target = split_read_target("a.txt:5-6,1-2,2-3")
			.expect("parse")
			.expect("selector");
		assert_eq!(target.path, "a.txt");
		assert_eq!(
			target.kind,
			TargetKind::Ranges(vec![
				LineRange { start: 1, end: Some(3) },
				LineRange { start: 5, end: Some(6) },
			])
		);
		assert_eq!(target.display_spec(), "a.txt:1-3,5-6");
		// A list merging to one range keeps D3 window semantics.
		let single = split_read_selector("a.txt:1-2,2-3")
			.expect("parse")
			.expect("selector");
		assert_eq!(single.offset, Some(1));
		assert_eq!(single.limit, Some(3));
	}

	#[test]
	fn semicolon_splitter_is_brace_and_escape_aware() {
		assert_eq!(split_path_list("a.txt;b.txt"), vec!["a.txt", "b.txt"]);
		assert_eq!(split_path_list("a{b;c};d"), vec!["a{b;c}", "d"]);
		assert_eq!(split_path_list(r"a\;b;c"), vec!["a;b", "c"]);
		assert_eq!(split_path_list("a.txt; b.txt "), vec!["a.txt", "b.txt"]);
		assert_eq!(split_path_list("only.txt"), vec!["only.txt"]);
		// A single escaped path resolves through the splitter result.
		let semi = parse_read_request(&json!({"path": r"a\;b.txt"})).expect("parse");
		assert_eq!(semi.len(), 1);
		assert_eq!(semi[0].path, "a;b.txt");
		let back = parse_read_request(&json!({"path": r"a\\b.txt"})).expect("parse");
		assert_eq!(back.len(), 1);
		assert_eq!(back[0].path, r"a\b.txt");
		assert!(invalid(json!({"path": "a.txt;;b.txt"})).contains("empty"));
		assert!(invalid(json!({"path": "a.txt;b.txt", "offset": 1})).contains("offset"));
		assert!(valid(json!({"path": "a.txt;b.txt:1-2"})));
	}

	#[tokio::test]
	async fn comma_list_execution_numbers_lines_and_notices_past_eof() {
		let ctx = test_ctx(&[("a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n")]);
		let execution = ReadTool
			.execute(&ctx, json!({"path": "a.txt:5-6,1-2,99-100"}))
			.await
			.expect("execution");
		assert!(execution.ok);
		let content = execution.content.expect("content");
		assert!(content.contains("1|one"), "{content}");
		assert!(content.contains("2|two"), "{content}");
		assert!(content.contains("5|five"), "{content}");
		assert!(content.contains("6|six"), "{content}");
		assert!(
			content.contains("[Range 99-100 is beyond end of file (6 lines total); skipped]"),
			"{content}"
		);
		let details = execution.details.expect("details");
		assert_eq!(details["displayReadTargets"], json!(["a.txt:1-2,5-6,99-100"]));
		assert!(
			details["notes"][0]
				.as_str()
				.expect("note")
				.contains("beyond end of file")
		);
	}

	#[tokio::test]
	async fn semicolon_list_isolates_failures_and_reports_first_error() {
		let ctx = test_ctx(&[("a.txt", "alpha\n"), ("b.txt", "beta\n")]);
		let execution = ReadTool
			.execute(&ctx, json!({"path": "a.txt;missing.txt;b.txt"}))
			.await
			.expect("execution");
		assert!(!execution.ok, "overall ok requires no failures");
		assert_eq!(execution.error.expect("error").message, "file not found");
		let content = execution.content.expect("content");
		assert!(content.starts_with("Note: interpreted as 3 paths:"), "{content}");
		assert!(content.contains("alpha"), "{content}");
		assert!(content.contains("[Could not read missing.txt: file not found]"), "{content}");
		assert!(content.contains("beta"), "{content}");
		let details = execution.details.expect("details");
		assert_eq!(details["displayReadTargets"], json!(["a.txt", "missing.txt", "b.txt"]));
		assert!(
			details["notes"]
				.as_array()
				.expect("notes")
				.iter()
				.any(|note| note
					.as_str()
					.expect("note")
					.contains("Could not read missing.txt"))
		);
	}

	#[tokio::test]
	async fn escaped_single_paths_read_the_unescaped_file() {
		let ctx = test_ctx(&[("a;b.txt", "semi\n"), (r"a\b.txt", "back\n")]);
		let semi = ReadTool
			.execute(&ctx, json!({"path": r"a\;b.txt"}))
			.await
			.expect("escaped semicolon");
		assert!(semi.ok);
		assert_eq!(semi.content.as_deref(), Some("semi\n"));
		assert_eq!(semi.details.expect("details")["displayReadTargets"], json!(["a;b.txt"]));
		let back = ReadTool
			.execute(&ctx, json!({"path": r"a\\b.txt"}))
			.await
			.expect("escaped backslash");
		assert!(back.ok);
		assert_eq!(back.content.as_deref(), Some("back\n"));
		assert_eq!(back.details.expect("details")["displayReadTargets"], json!([r"a\b.txt"]));
	}

	#[tokio::test]
	async fn single_reads_keep_raw_output_and_always_carry_display_targets() {
		let ctx = test_ctx(&[("a.txt", "one\ntwo\nthree\n")]);
		let whole = ReadTool
			.execute(&ctx, json!({"path": "a.txt"}))
			.await
			.expect("whole");
		assert!(whole.ok);
		assert_eq!(whole.content.as_deref(), Some("one\ntwo\nthree\n"));
		assert_eq!(whole.details.expect("details")["displayReadTargets"], json!(["a.txt"]));
		let windowed = ReadTool
			.execute(&ctx, json!({"path": "a.txt:10+1"}))
			.await
			.expect("windowed past EOF uses window path");
		assert!(windowed.ok);
		assert!(
			windowed
				.content
				.expect("content")
				.contains("beyond end of file"),
			"single-range past EOF keeps the D3 message"
		);
		assert_eq!(windowed.details.expect("details")["displayReadTargets"], json!(["a.txt:10"]));
		let tail = ReadTool
			.execute(&ctx, json!({"path": "a.txt", "offset": -2}))
			.await
			.expect("tail");
		assert_eq!(tail.content.as_deref(), Some("two\nthree\n"));
		assert_eq!(tail.details.expect("details")["displayReadTargets"], json!(["a.txt:-2"]));
	}

	#[tokio::test]
	async fn single_read_failure_propagates_as_error() {
		let ctx = test_ctx(&[]);
		let error = ReadTool
			.execute(&ctx, json!({"path": "missing.txt"}))
			.await
			.expect_err("single failure stays an Err");
		assert_eq!(error.message, "file not found");
	}
}
