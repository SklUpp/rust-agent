use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		ensure_only_keys, optional_i64, optional_usize, required_nonempty_str,
		split_path_list_escaped, truncate_head,
	},
	details::{ReadDetails, to_value},
	domain::{ApiError, Result},
	edit_core::{
		EditMode,
		hashline::snapshot::{format_header, snapshot_key},
		text::DecodedText,
	},
	internal_url::{
		ARTIFACT_SCHEME, InternalUrl, InternalUrlContext, InternalUrlRouter, Sel,
		merged_selector_ranges, scheme_of, split_internal_selector, unknown_protocol_error,
	},
	ports::{
		BoundedFile, CancelSignal, LineRange, MAX_INLINE_ARTIFACT_BYTES, ReadRangesResult, Tool,
		ToolConcurrency, ToolContext, ToolExecution, Workspace, is_cancelled, parse_line_ranges,
		read_window, slice_read_ranges, slice_read_text, validate_read_range,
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
/// - `path:R1,R2,...` — a comma-separated range list, sorted and merged; more
///   than one surviving range renders `{line}|{text}` numbered blocks via
///   `Workspace::read_ranges`, with past-EOF ranges reported as `[Range ... is
///   beyond end of file ...]` notices (OMP TS `read.ts:976`), never silently
///   dropped. A list merging to one range keeps the exact D3 window semantics.
/// - `path:outline` — declaration-signature outline (`[lines start-end]
///   signature` per declaration, body elided) built from pi-ast summary
///   segments; unsupported languages or parse failures fall back to the plain
///   text read, head-truncated like every other read.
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
/// named `x:10-20` stays addressable because `execute` probes the
/// full literal target via `Workspace::probe_literal_path` before
/// selector/list splitting (literal wins). All numbers are 1-based; `0`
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
pub enum TargetKind {
	Window { offset: Option<i64>, limit: Option<usize> },
	Ranges(Vec<LineRange>),
	Outline,
	Internal { href: String, url: InternalUrl, sel: Sel },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTarget {
	/// The part as passed (trimmed, escapes resolved), for notes.
	pub(crate) raw:  String,
	/// Workspace-relative path with any selector stripped.
	pub(crate) path: String,
	pub(crate) kind: TargetKind,
}

impl ParsedTarget {
	/// Display spec for `details.displayReadTargets`: the path as
	/// passed, plus `:range[,range...]` when a selector/window
	/// narrows the read (omitted for a whole-file read).
	fn display_spec(&self) -> String {
		let display_internal = |href: &str, sel: &Sel| match sel {
			Sel::None => href.to_string(),
			Sel::Raw => format!("{href}:raw"),
			Sel::Outline => format!("{href}:outline"),
			Sel::Lines { ranges, raw } => {
				let joined = ranges
					.iter()
					.map(LineRange::selector)
					.collect::<Vec<_>>()
					.join(",");
				if *raw {
					format!("{href}:raw:{joined}")
				} else {
					format!("{href}:{joined}")
				}
			},
		};
		match &self.kind {
			TargetKind::Internal { href, sel, .. } => display_internal(href, sel),
			TargetKind::Ranges(ranges) => {
				let joined = ranges
					.iter()
					.map(LineRange::selector)
					.collect::<Vec<_>>()
					.join(",");
				format!("{}:{joined}", self.path)
			},
			TargetKind::Outline => format!("{}:outline", self.path),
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

fn internal_target(raw: &str, router: Option<&InternalUrlRouter>) -> Result<Option<ParsedTarget>> {
	let Some(_scheme) = scheme_of(raw) else {
		return Ok(None);
	};
	let (base, sel) = match router {
		Some(router) => router.split_selector(raw)?,
		None => split_internal_selector(raw)?,
	};
	let url = InternalUrl::parse(&base)
		.ok_or_else(|| ApiError::invalid_request(format!("Invalid internal URL: {base}")))?;
	let sel = sel.unwrap_or(Sel::None);
	Ok(Some(ParsedTarget {
		raw:  raw.to_owned(),
		path: base.clone(),
		kind: TargetKind::Internal { href: base, url, sel },
	}))
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
struct ReadArgs {
	path:   String,
	offset: Option<i64>,
	limit:  Option<usize>,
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
		raw:  raw.to_owned(),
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
/// as more than one range becomes [`TargetKind::Ranges`]; the literal
/// suffix `outline` becomes [`TargetKind::Outline`].
fn split_read_target(raw: &str) -> Result<Option<ParsedTarget>> {
	let Some(colon) = raw.rfind(':') else {
		return Ok(None);
	};
	let (base, suffix) = (&raw[..colon], &raw[colon + 1..]);
	if base.is_empty() || suffix.is_empty() {
		return Ok(None);
	}
	if suffix.eq_ignore_ascii_case("outline") {
		return Ok(Some(ParsedTarget {
			raw:  raw.to_owned(),
			path: base.to_owned(),
			kind: TargetKind::Outline,
		}));
	}
	if let Some(tail) = suffix.strip_prefix('-') {
		if !tail.is_empty() && tail.bytes().all(|byte| byte.is_ascii_digit()) {
			let count = selector_line(tail)?;
			let clamped = i64::try_from(count).unwrap_or(i64::MAX);
			return Ok(Some(ParsedTarget {
				raw:  raw.to_owned(),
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
		raw:  raw.to_owned(),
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
			"read path selector contains multiple ranges, which a single offset/limit window cannot \
			 represent",
		)),
		TargetKind::Outline => Err(ApiError::invalid_request(
			"outline selectors are not single-range offset/limit windows",
		)),
		TargetKind::Internal { .. } => Err(ApiError::invalid_request(
			"internal URL targets are not single-range offset/limit windows",
		)),
	}
}

/// Structural-summary mode (`summarize: true`): whole workspace files
/// only — no offset/limit args, no inline selectors, no internal URLs.
fn read_summarize_flag(args: &Value, targets: &[ParsedTarget]) -> Result<bool> {
	let summarize = crate::args::optional_bool(args, "summarize")?.unwrap_or(false);
	if !summarize {
		return Ok(false);
	}
	if crate::args::optional_i64(args, "offset")?.is_some()
		|| crate::args::optional_usize(args, "limit")?.is_some()
	{
		return Err(ApiError::invalid_request(
			"summarize cannot be combined with offset/limit; read ranges instead",
		));
	}
	if targets
		.iter()
		.any(|target| !matches!(&target.kind, TargetKind::Window { offset: None, limit: None }))
	{
		return Err(ApiError::invalid_request(
			"summarize applies to whole workspace files only (no selectors or internal URLs)",
		));
	}
	Ok(true)
}

/// Structural summary via tree-sitter (pi-ast): kept segments verbatim,
/// elided spans replaced by a one-line marker. Unsupported language or
/// parse failure falls back to the unchanged source text.
fn summarize_source(code: &str, path: &str) -> String {
	let options = pi_ast::summary::SummaryOptions {
		code:               code.to_string(),
		lang:               None,
		path:               Some(path.to_string()),
		min_body_lines:     None,
		min_comment_lines:  None,
		unfold_until_lines: None,
		unfold_limit_lines: None,
	};
	match pi_ast::summary::summarize_code(options) {
		Ok(result) if result.parsed => {
			let mut out = String::new();
			for segment in &result.segments {
				match (segment.kind.as_str(), &segment.text) {
					("kept", Some(text)) => out.push_str(text),
					_ => {
						if !out.is_empty() && !out.ends_with('\n') {
							out.push('\n');
						}
						out.push_str(&format!(
							"... [elided lines {}-{}]\n",
							segment.start_line, segment.end_line
						));
					},
				};
			}
			out
		},
		_ => code.to_string(),
	}
}

/// Declaration-signature outline (`:outline`): one-pass pi-ast tree
/// outline with declaration ranges (`[lines start-end] signature`),
/// falling back to the text line scan when the language is unsupported,
/// parsing fails, or no declarations are found.
fn outline_source(code: &str, path: &str) -> String {
	pi_ast::outline_code(code, path).unwrap_or_else(|| outline_source_linescan(code, path))
}

/// Text fallback outline used when the pi-ast outline is unavailable
/// (unsupported language, unparsed source, or no declaration nodes):
/// declaration matcher and signature joining, with block ranges from
/// `block_range_at` and a brace-balance fallback.
fn outline_source_linescan(code: &str, path: &str) -> String {
	let lines: Vec<&str> = code.lines().collect();
	let mut entries: Vec<String> = Vec::new();
	let mut offset = 0usize;
	while offset < lines.len() {
		let number = offset + 1;
		let trimmed = lines[offset].trim();
		if trimmed.is_empty() || !is_outline_declaration(trimmed) {
			offset += 1;
			continue;
		}
		let mut signature = trimmed.to_owned();
		let mut next = offset + 1;
		while outline_signature_continues(&signature) && next < lines.len() {
			let continuation = lines[next].trim();
			if continuation.is_empty() || is_outline_declaration(continuation) {
				break;
			}
			signature.push(' ');
			signature.push_str(continuation);
			next += 1;
		}
		let mut end = outline_declaration_end(code, path, number);
		if end == number {
			end = brace_balance_end(&lines, offset);
		}
		entries.push(format!("[lines {number}-{end}] {signature}"));
		offset = next.max(offset + 1);
	}
	if entries.is_empty() {
		return code.to_string();
	}
	let mut out = entries.join("\n");
	out.push('\n');
	out
}

fn brace_balance_end(lines: &[&str], start: usize) -> usize {
	let mut depth = 0i32;
	let mut saw_open = false;
	for (i, line) in lines.iter().enumerate().skip(start) {
		for ch in line.chars() {
			match ch {
				'{' => {
					depth += 1;
					saw_open = true;
				},
				'}' => depth -= 1,
				_ => {},
			}
		}
		if depth <= 0 && (saw_open || i == start) {
			return i + 1;
		}
	}
	lines.len()
}

fn outline_declaration_end(code: &str, path: &str, line: usize) -> usize {
	let options = pi_ast::block::BlockRangeOptions {
		code: code.to_string(),
		lang: None,
		path: Some(path.to_string()),
		line: line as u32,
	};
	if let Ok(Some(range)) = pi_ast::block::block_range_at(options)
		&& range.start_line as usize <= line
	{
		return (range.end_line as usize).max(line);
	}
	line
}

fn outline_signature_continues(signature: &str) -> bool {
	let trimmed = signature.trim_end();
	trimmed.ends_with('(') || trimmed.ends_with(',') || trimmed.ends_with("->")
}

fn is_outline_declaration(trimmed: &str) -> bool {
	let mut rest = trimmed;
	loop {
		let Some((token, tail)) = rest.split_once(char::is_whitespace) else {
			break;
		};
		let modifier =
			matches!(
				token,
				"pub"
					| "export" | "async"
					| "unsafe" | "const"
					| "static" | "default"
					| "override"
					| "final" | "abstract"
					| "private"
					| "protected"
					| "internal"
					| "open" | "sealed"
					| "suspend"
					| "inline" | "extern"
					| "declare"
					| "virtual"
					| "public" | "data"
					| "value" | "companion"
			) || token.starts_with("pub(")
				|| token.starts_with('"');
		if !modifier {
			break;
		}
		rest = tail.trim_start();
	}
	if rest.starts_with("macro_rules!") {
		return true;
	}
	const DECLARATION_KEYWORDS: [&str; 18] = [
		"fn",
		"struct",
		"enum",
		"trait",
		"impl",
		"type",
		"mod",
		"class",
		"interface",
		"def",
		"function",
		"object",
		"record",
		"namespace",
		"protocol",
		"fun",
		"func",
		"union",
	];
	DECLARATION_KEYWORDS.iter().any(|keyword| {
		rest.strip_prefix(keyword).is_some_and(|tail| {
			if *keyword == "func" {
				// Genuine Go/Swift declarations are `func Name(…)` or
				// `func (recv) Name(…)`; a bare `func()` call is not.
				return tail.starts_with(char::is_whitespace);
			}
			tail.is_empty() || tail.starts_with(|c: char| !(c.is_alphanumeric() || c == '_'))
		})
	})
}

struct ReadRequestInput {
	raw:    String,
	offset: Option<i64>,
	limit:  Option<usize>,
}

fn read_request_input(args: &Value) -> Result<ReadRequestInput> {
	ensure_only_keys(args, &["path", "offset", "limit", "summarize"])?;
	let raw = required_nonempty_str(args, "path")?;
	let offset = optional_i64(args, "offset")?;
	let limit = optional_usize(args, "limit")?;
	Ok(ReadRequestInput { raw: raw.to_owned(), offset, limit })
}

fn literal_window(raw: &str, offset: Option<i64>, limit: Option<usize>) -> Result<ParsedTarget> {
	validate_read_range(offset, limit)?;
	Ok(ParsedTarget {
		raw:  raw.to_owned(),
		path: raw.to_owned(),
		kind: TargetKind::Window { offset, limit },
	})
}

/// Parse one single-target spelling. `literal` short-circuits selector
/// and internal-URL parsing (the workspace probe confirmed an existing
/// file under that exact name); explicit offset/limit still window it.
fn parse_read_request_single(
	single: &str,
	offset: Option<i64>,
	limit: Option<usize>,
	literal: bool,
	router: Option<&InternalUrlRouter>,
) -> Result<ParsedTarget> {
	parse_read_request_single_mode(single, offset, limit, literal, false, router)
}

/// `lenient` downgrades combo rejections (selector/internal + offset or
/// limit) to accepting the selector shape: used only by the sync
/// prepare/validate stage, which cannot probe literal filenames yet.
/// The probed parse in execute/execute_parsed stays strict and remains
/// the authoritative rejection point.
fn parse_read_request_single_mode(
	single: &str,
	offset: Option<i64>,
	limit: Option<usize>,
	literal: bool,
	lenient: bool,
	router: Option<&InternalUrlRouter>,
) -> Result<ParsedTarget> {
	if literal {
		return literal_window(single, offset, limit);
	}
	if let Some(selected) = internal_target(single, router)? {
		if (offset.is_some() || limit.is_some()) && !lenient {
			let selector = !matches!(&selected.kind, TargetKind::Internal { sel: Sel::None, .. });
			if selector {
				return Err(ApiError::invalid_request(
					"inline line selector in internal URL cannot be combined with offset/limit \
					 arguments",
				));
			}
			return Err(ApiError::invalid_request(
				"offset/limit arguments cannot be combined with an internal URL read target",
			));
		}
		return Ok(selected);
	}
	if let Some(selected) = split_read_target(single)? {
		if (offset.is_some() || limit.is_some()) && !lenient {
			return Err(ApiError::invalid_request(
				"inline line selector in path cannot be combined with offset/limit arguments",
			));
		}
		return Ok(selected);
	}
	literal_window(single, offset, limit)
}

fn parse_read_request(args: &Value) -> Result<Vec<ParsedTarget>> {
	let request = read_request_input(args)?;
	let parts = split_path_list_escaped(&request.raw);
	if parts.len() > 1 {
		if request.offset.is_some() || request.limit.is_some() {
			return Err(ApiError::invalid_request(
				"offset/limit arguments cannot be combined with a semicolon-delimited read path list",
			));
		}
		let mut targets = Vec::with_capacity(parts.len());
		for part in &parts {
			if part.is_empty() {
				return Err(ApiError::invalid_request("read path list contains an empty entry"));
			}
			targets.push(parse_read_request_single(part, None, None, false, None)?);
		}
		return Ok(targets);
	}
	Ok(vec![parse_read_request_single(&parts[0], request.offset, request.limit, false, None)?])
}

/// Sync approximation for validate/prepare only: probe-independent
/// failures (out-of-contract range args, summarize/offset-or-limit
/// combos, internal-URL combos) always reject here; probe-dependent
/// combos the probed parse might accept as literal filenames (`x:10-20`
/// with offset, `a;b` as one file) stay lenient. Targets feed policy
/// subjects; the probed parse in execute/execute_parsed re-derives them
/// exactly.
fn parse_read_request_unprobed(args: &Value) -> Result<Vec<ParsedTarget>> {
	let request = read_request_input(args)?;
	let summarize = summarize_arg(args)?;
	let has_window = request.offset.is_some() || request.limit.is_some();
	if has_window {
		validate_read_range(request.offset, request.limit)?;
		if summarize {
			return Err(ApiError::invalid_request(
				"summarize cannot be combined with offset/limit; read ranges instead",
			));
		}
	}
	let parts = split_path_list_escaped(&request.raw);
	// Per-part scheme check: a scheme in a non-first list position (or
	// behind leading space, trimmed by the splitter) must reject too.
	if (has_window || summarize) && parts.iter().any(|part| scheme_of(part.trim()).is_some()) {
		return Err(ApiError::invalid_request(
			"internal URL read targets cannot be combined with offset/limit or summarize",
		));
	}
	if parts.len() > 1 {
		let mut targets = Vec::with_capacity(parts.len());
		for part in &parts {
			if part.is_empty() {
				continue;
			}
			targets.push(parse_read_request_single_mode(part, None, None, false, true, None)?);
		}
		return Ok(targets);
	}
	Ok(vec![parse_read_request_single_mode(
		&parts[0],
		request.offset,
		request.limit,
		false,
		true,
		None,
	)?])
}

/// Type-checks the raw `summarize` argument without target-dependent
/// combo rejection (that needs probed targets; see
/// [`read_summarize_flag`]).
fn summarize_arg(args: &Value) -> Result<bool> {
	Ok(crate::args::optional_bool(args, "summarize")?.unwrap_or(false))
}

/// Async pre-pass used by `execute`/`execute_parsed`: probe the FULL
/// literal target string before any selector or `;` list splitting.
/// A confirmed literal file wins (`no split`); otherwise the exact sync
/// split/selector path runs unchanged (per-part probes also keep files
/// named `x:10-20` readable inside `;` batches).
async fn parse_read_request_probed(
	args: &Value,
	workspace: &dyn Workspace,
	router: &InternalUrlRouter,
	cancel: &CancelSignal,
) -> Result<Vec<ParsedTarget>> {
	let request = read_request_input(args)?;
	if workspace.probe_literal_path(&request.raw, cancel).await? {
		return Ok(vec![literal_window(&request.raw, request.offset, request.limit)?]);
	}
	let parts = split_path_list_escaped(&request.raw);
	if parts.len() > 1 {
		if request.offset.is_some() || request.limit.is_some() {
			return Err(ApiError::invalid_request(
				"offset/limit arguments cannot be combined with a semicolon-delimited read path list",
			));
		}
		let mut targets = Vec::with_capacity(parts.len());
		for part in &parts {
			if part.is_empty() {
				return Err(ApiError::invalid_request("read path list contains an empty entry"));
			}
			let literal = workspace.probe_literal_path(part, cancel).await?;
			targets.push(parse_read_request_single(part, None, None, literal, Some(router))?);
		}
		return Ok(targets);
	}
	let single = &parts[0];
	let literal = workspace.probe_literal_path(single, cancel).await?;
	Ok(vec![parse_read_request_single(
		single,
		request.offset,
		request.limit,
		literal,
		Some(router),
	)?])
}

/// Binder-budget cap for warning lists in `details` (owner plan):
/// at most 8 entries ride the wire; the remainder is reported as a
/// count so a pathological multi-file run cannot blow the 512 KiB
/// event batch.
pub(crate) const MAX_DETAILS_WARNINGS: usize = 8;

pub(crate) fn cap_warning_list(list: &[String]) -> (Vec<String>, usize) {
	let kept = list
		.iter()
		.take(MAX_DETAILS_WARNINGS)
		.cloned()
		.collect::<Vec<_>>();
	let dropped = list.len().saturating_sub(kept.len());
	(kept, dropped)
}

fn read_details(display_targets: &[String], notes: &[String], warnings: &[String]) -> Value {
	let cap = |list: &[String]| {
		if list.is_empty() {
			(None, None)
		} else {
			let (kept, dropped) = cap_warning_list(list);
			(Some(kept), (dropped > 0).then_some(dropped))
		}
	};
	let (notes_wire, notes_truncated) = cap(notes);
	let (warnings_wire, warnings_truncated) = cap(warnings);
	to_value(&ReadDetails {
		display_read_targets: Some(display_targets.to_vec()),
		notes: notes_wire,
		notes_truncated,
		warnings: warnings_wire,
		warnings_truncated,
	})
}

struct PendingSnapshot {
	key:        String,
	raw:        String,
	normalized: String,
}

struct OneRead {
	content:          String,
	display:          String,
	note:             Option<String>,
	/// True when any part of the result came from an external scheme
	/// (`http(s)://`); the tool result then taints the session.
	external_content: bool,
	/// Parallel to `content.lines()`: source line number for each
	/// displayed whole source line, `None` for header/notice rows.
	line_map:         Vec<Option<u32>>,
	snapshot:         Option<PendingSnapshot>,
}

struct MultiPiece {
	content:  String,
	line_map: Vec<Option<u32>>,
	snapshot: Option<PendingSnapshot>,
}

fn render_window(
	raw: &str,
	offset: Option<i64>,
	limit: Option<usize>,
) -> Result<(String, Vec<Option<u32>>)> {
	let text = slice_read_text(raw, offset, limit)?;
	if offset.is_none() && limit.is_none() {
		let line_count = u32::try_from(raw.lines().count()).unwrap_or(u32::MAX);
		return Ok((text, (1..=line_count).map(Some).collect()));
	}
	let total = raw.split_inclusive('\n').count();
	let (skip, take) = read_window(total, offset, limit)?;
	if skip >= total {
		let line_count = text.lines().count();
		return Ok((text, vec![None; line_count]));
	}
	let displayed = text.lines().count().min(take);
	let line_map = (0..displayed)
		.map(|index| u32::try_from(skip + 1 + index).ok())
		.collect();
	Ok((text, line_map))
}

fn render_ranges(result: &ReadRangesResult) -> (String, Option<String>, Vec<Option<u32>>) {
	let mut lines: Vec<String> = Vec::new();
	let mut line_map: Vec<Option<u32>> = Vec::new();
	let mut notices: Vec<String> = Vec::new();
	for slice in &result.slices {
		let range = slice.range;
		// A capped count is only the scanned prefix: a range past it
		// is not known to be past EOF, so never claim a total here.
		if !result.total_lines_capped && range.start > result.total_lines {
			notices.push(format!(
				"[Range {range} is beyond end of file ({} lines total); skipped]",
				result.total_lines
			));
			continue;
		}
		if slice.content.is_empty() {
			continue;
		}
		for (index, segment) in slice.content.split_inclusive('\n').enumerate() {
			let line = segment.strip_suffix('\n').unwrap_or(segment);
			let line = line.strip_suffix('\r').unwrap_or(line);
			let number = range.start + index;
			lines.push(format!("{number}|{line}"));
			line_map.push(u32::try_from(number).ok());
		}
	}
	for notice in &notices {
		lines.push(notice.clone());
		line_map.push(None);
	}
	let note = if notices.is_empty() {
		None
	} else {
		Some(notices.join("\n"))
	};
	(lines.join("\n"), note, line_map)
}

/// Number of whole lines from the start of `full` that survived
/// `truncate_head`. A partial single-line fallback matches no full line.
fn emitted_whole_lines(full: &str, truncated_out: &str, truncated: bool) -> usize {
	if !truncated {
		return full.lines().count();
	}
	let Some((head, _footer)) = truncated_out.rsplit_once('\n') else {
		return 0;
	};
	full
		.lines()
		.zip(head.lines())
		.take_while(|(expected, emitted)| expected == emitted)
		.count()
}

fn record_read_snapshot(ctx: &ToolContext<'_>, snapshot: &PendingSnapshot, seen: &[u32]) {
	// `0` is the donor NO_FULL_LINE sentinel: provenance present but no
	// source line fully displayed. Recording `Some(&[])` would collapse
	// to `None`, which the seen guard treats as unrestricted.
	let sentinel = [0u32];
	let seen = if seen.is_empty() && !snapshot.normalized.is_empty() {
		&sentinel
	} else {
		seen
	};
	ctx.snapshots.record_with_raw(
		&snapshot.key,
		snapshot.raw.as_bytes(),
		&snapshot.normalized,
		Some(seen),
	);
}

async fn read_internal(
	ctx: &ToolContext<'_>,
	target: &ParsedTarget,
	href: &str,
	url: &InternalUrl,
	sel: &Sel,
) -> Result<OneRead> {
	if is_cancelled(&ctx.cancel) {
		return Err(ApiError::cancelled());
	}
	let (ranges, raw) = merged_selector_ranges(sel)?;
	let external_content = matches!(url.scheme.as_str(), "http" | "https");
	let result = if url.scheme == ARTIFACT_SCHEME && !url.host.is_empty() {
		if ctx.internal_urls.get_handler(ARTIFACT_SCHEME).is_none() {
			return Err(ApiError::invalid_request(unknown_protocol_error(
				ARTIFACT_SCHEME,
				&ctx.internal_urls.schemes(),
			)));
		}
		ctx.artifact_store
			.read_ranges(&ctx.session_id, &url.host, &ranges, raw, ctx.cancel.clone())
			.await?
	} else {
		let context = InternalUrlContext::new(ctx.session_id.clone()).with_raw(raw);
		let resource = ctx
			.internal_urls
			.resolve(href, &context, ctx.cancel.clone())
			.await?;
		let content = if external_content {
			crate::text_safety::strip_external_invisible_owned(resource.content)
		} else {
			resource.content
		};
		if raw && content.len() as u64 > MAX_INLINE_ARTIFACT_BYTES {
			return Err(ApiError::invalid_request(format!(
				"Unbounded raw read blocked for {href} ({} bytes). Use a bounded range selector such \
				 as {href}:raw:1-3000 or {href}:1-3000.",
				content.len()
			)));
		}
		slice_read_ranges(&content, &ranges)?
	};
	let (content, note) = if raw {
		(result.content(), None)
	} else if matches!(sel, Sel::Outline) {
		let outline_path = if url.path.is_empty() {
			href
		} else {
			url.path.as_str()
		};
		(outline_source(&result.content(), outline_path), None)
	} else if matches!(sel, Sel::Lines { .. }) && result.slices.len() > 1 {
		let (content, note, _) = render_ranges(&result);
		(content, note)
	} else {
		let content = match result.slices.first() {
			None => String::new(),
			Some(slice)
				if matches!(sel, Sel::Lines { .. })
					&& slice.content.is_empty()
					&& slice.range.start > result.total_lines =>
			{
				if result.total_lines_capped {
					format!(
						"Line {} is beyond the scanned prefix ({} lines scanned). The file exceeds the \
						 read cap, so its total line count is unknown.",
						slice.range.start, result.total_lines
					)
				} else if result.total_lines == 0 {
					format!(
						"Line {} is beyond end of file (0 lines total). The artifact is empty.",
						slice.range.start
					)
				} else {
					format!(
						"Line {} is beyond end of file ({} lines total). Use :1 to read from the start, \
						 or :{} to read the last line.",
						slice.range.start, result.total_lines, result.total_lines
					)
				}
			},
			Some(slice) => slice.content.clone(),
		};
		(content, None)
	};
	Ok(OneRead {
		content,
		display: target.display_spec(),
		note,
		external_content,
		line_map: Vec::new(),
		snapshot: None,
	})
}

async fn read_one(
	ctx: &ToolContext<'_>,
	target: &ParsedTarget,
	summarize: bool,
) -> Result<OneRead> {
	if let TargetKind::Internal { href, url, sel } = &target.kind {
		return read_internal(ctx, target, href, url, sel).await;
	}
	if ctx.edit_settings.mode == EditMode::Hashline
		&& let Ok(BoundedFile::Whole(raw)) = ctx
			.workspace
			.read_whole_cancelled(&target.path, ctx.cancel.clone())
			.await
		&& let Ok(decoded) = DecodedText::decode(&raw)
	{
		let normalized = decoded.to_lf_string();
		let tag = decoded.content_tag();
		if summarize || matches!(target.kind, TargetKind::Outline) {
			// Whole-file structural summary/outline: no line map / snapshot
			// — summarized lines do not correspond to source lines, so a
			// later edit must re-read for a fresh tag.
			let body = if matches!(target.kind, TargetKind::Outline) {
				outline_source(&normalized, &target.path)
			} else {
				summarize_source(&normalized, &target.path)
			};
			let header = format_header(&target.path, &tag);
			return Ok(OneRead {
				content:          format!("{header}\n{body}"),
				display:          target.display_spec(),
				note:             None,
				external_content: false,
				line_map:         Vec::new(),
				snapshot:         None,
			});
		}
		let (body, note, mut line_map) = match &target.kind {
			TargetKind::Window { offset, limit } => {
				let (text, line_map) = render_window(&raw, *offset, *limit)?;
				(text, None, line_map)
			},
			TargetKind::Ranges(ranges) => {
				let result = slice_read_ranges(&raw, ranges)?;
				render_ranges(&result)
			},
			TargetKind::Outline => unreachable!("outline handled above"),
			TargetKind::Internal { .. } => unreachable!("internal targets return above"),
		};
		let header = format_header(&target.path, &tag);
		let content = format!("{header}\n{body}");
		line_map.insert(0, None);
		return Ok(OneRead {
			content,
			display: target.display_spec(),
			note,
			external_content: false,
			line_map,
			snapshot: Some(PendingSnapshot {
				key: snapshot_key(ctx.workspace.root(), &target.path),
				raw,
				normalized,
			}),
		});
	}
	match &target.kind {
		TargetKind::Window { offset, limit } => {
			let text = ctx
				.workspace
				.read_text_cancelled(&target.path, *offset, *limit, ctx.cancel.clone())
				.await?;
			let text = if summarize {
				summarize_source(&text, &target.path)
			} else {
				text
			};
			Ok(OneRead {
				content:          text,
				display:          target.display_spec(),
				note:             None,
				external_content: false,
				line_map:         Vec::new(),
				snapshot:         None,
			})
		},
		TargetKind::Ranges(ranges) => {
			let result = ctx
				.workspace
				.read_ranges_cancelled(&target.path, ranges, ctx.cancel.clone())
				.await?;
			let (content, note, line_map) = render_ranges(&result);
			Ok(OneRead {
				content,
				display: target.display_spec(),
				note,
				external_content: false,
				line_map,
				snapshot: None,
			})
		},
		TargetKind::Outline => {
			let text = ctx
				.workspace
				.read_text_cancelled(&target.path, None, None, ctx.cancel.clone())
				.await?;
			Ok(OneRead {
				content:          outline_source(&text, &target.path),
				display:          target.display_spec(),
				note:             None,
				external_content: false,
				line_map:         Vec::new(),
				snapshot:         None,
			})
		},
		TargetKind::Internal { .. } => unreachable!("internal targets return above"),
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
					"description": "path/URL (artifact://<id>); selectors :N, N-M, N-, N+K, N..M, -N (tail), :raw, :raw:N-M, :outline, comma list; semicolon-separated paths"
				},
				"offset": {
					"type": "integer",
					"description": "1-based start; negative = tail"
				},
				"limit": {"type": "integer", "minimum": 1},
				"summarize": {
					"type": "boolean",
					"description": "tree-sitter summary; whole workspace files only"
				}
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
		// Unprobed stage: probe-independent checks only (range args,
		// summarize/internal-URL combos). Combo rejections that depend
		// on whether the literal path exists (selector-shaped filenames,
		// `;` in names) fire in the probed execute parse.
		parse_read_request_unprobed(args)?;
		Ok(())
	}

	fn prepare(&self, args: &Value, _max_text_bytes: usize) -> Result<crate::ports::ParsedArgs> {
		let targets = parse_read_request_unprobed(args)?;
		let summarize = summarize_arg(args)?;
		Ok(crate::ports::ParsedArgs::Read { targets, summarize })
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let targets = parse_read_request_probed(
				&args,
				ctx.workspace.as_ref(),
				ctx.internal_urls.as_ref(),
				&ctx.cancel,
			)
			.await?;
			let summarize = read_summarize_flag(&args, &targets)?;
			self.execute_targets(ctx, targets, summarize).await
		})
	}

	fn execute_parsed<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		parsed: crate::ports::ParsedArgs,
		raw_args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let crate::ports::ParsedArgs::Read { targets: _, summarize: _ } = parsed else {
				return Err(ApiError::internal("mismatched parsed arguments for read"));
			};
			// Probed parse is authoritative (parity with `execute`):
			// prepared targets/summarize came from the unprobed sync
			// stage and must not reject or steer literal filenames.
			let targets = parse_read_request_probed(
				&raw_args,
				ctx.workspace.as_ref(),
				ctx.internal_urls.as_ref(),
				&ctx.cancel,
			)
			.await?;
			let summarize = read_summarize_flag(&raw_args, &targets)?;
			self.execute_targets(ctx, targets, summarize).await
		})
	}
}

impl ReadTool {
	async fn execute_targets(
		&self,
		ctx: &ToolContext<'_>,
		targets: Vec<ParsedTarget>,
		summarize: bool,
	) -> Result<ToolExecution> {
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		if targets.len() == 1 {
			let one = read_one(ctx, &targets[0], summarize).await?;
			let (head, truncated) = truncate_head(&one.content, ctx.limits.max_output_bytes);
			// Head-only emission preserves the snapshot line mapping;
			// the full original still spills to an artifact (never for
			// artifact:// reads, so spill cannot recurse).
			let content = if truncated
				&& crate::internal_url::scheme_of(&targets[0].raw).as_deref()
					!= Some(crate::internal_url::ARTIFACT_SCHEME)
			{
				match ctx
					.artifact_store
					.put(
						&ctx.session_id,
						one.content.as_bytes(),
						&crate::ports::ArtifactMeta::text(),
						ctx.cancel.clone(),
					)
					.await
				{
					Ok(artifact_ref) => {
						format!("{head}\n[full output: artifact://{}:raw]", artifact_ref.id)
					},
					Err(_) => head,
				}
			} else {
				head
			};
			let emitted = emitted_whole_lines(&one.content, &content, truncated);
			if let Some(snapshot) = one.snapshot.as_ref() {
				let seen: Vec<u32> = one
					.line_map
					.iter()
					.take(emitted)
					.filter_map(|line| *line)
					.collect();
				record_read_snapshot(ctx, snapshot, &seen);
			}
			let notes: Vec<String> = one.note.into_iter().collect();
			let details = read_details(std::slice::from_ref(&one.display), &notes, &[]);
			return Ok(ToolExecution::success(content, truncated)
				.with_external_content(one.external_content)
				.with_details(Some(details)));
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
		let mut warnings: Vec<String> = Vec::new();
		let mut pieces = vec![MultiPiece { content: notice, line_map: vec![None], snapshot: None }];
		let mut displays: Vec<String> = Vec::with_capacity(targets.len());
		let mut first_error: Option<ApiError> = None;
		for target in &targets {
			if is_cancelled(&ctx.cancel) {
				return Err(ApiError::cancelled());
			}
			match read_one(ctx, target, summarize).await {
				Ok(one) => {
					if let Some(note) = &one.note {
						notes.push(note.clone());
					}
					let display = one.display;
					let mut line_map = one.line_map;
					line_map.insert(0, None);
					let content = if one.content.is_empty() {
						format!("── {display} ──")
					} else {
						format!("── {display} ──\n{}", one.content)
					};
					pieces.push(MultiPiece { content, line_map, snapshot: one.snapshot });
					displays.push(display);
				},
				Err(error) => {
					let message = format!("Could not read {}: {}", target.raw, error.message);
					warnings.push(message.clone());
					let display = target.display_spec();
					pieces.push(MultiPiece {
						content:  format!("── {display} ──\n[{message}]"),
						line_map: vec![None, None],
						snapshot: None,
					});
					displays.push(display);
					if first_error.is_none() {
						first_error = Some(error);
					}
				},
			}
		}
		let contents: Vec<&str> = pieces.iter().map(|piece| piece.content.as_str()).collect();
		let full = contents.join("\n\n");
		let (head, truncated) = truncate_head(&full, ctx.limits.max_output_bytes);
		let content = if truncated
			&& !targets.iter().any(|target| {
				crate::internal_url::scheme_of(&target.raw).as_deref()
					== Some(crate::internal_url::ARTIFACT_SCHEME)
			}) {
			match ctx
				.artifact_store
				.put(
					&ctx.session_id,
					full.as_bytes(),
					&crate::ports::ArtifactMeta::text(),
					ctx.cancel.clone(),
				)
				.await
			{
				Ok(artifact_ref) => {
					format!("{head}\n[full output: artifact://{}:raw]", artifact_ref.id)
				},
				Err(_) => head,
			}
		} else {
			head
		};
		let total_emitted = emitted_whole_lines(&full, &content, truncated);
		let mut cursor = 0usize;
		for (index, piece) in pieces.iter().enumerate() {
			if let Some(snapshot) = piece.snapshot.as_ref() {
				let start_line = full[..cursor].bytes().filter(|byte| *byte == b'\n').count();
				let within = total_emitted
					.saturating_sub(start_line)
					.min(piece.line_map.len());
				let seen: Vec<u32> = piece.line_map[..within]
					.iter()
					.filter_map(|line| *line)
					.collect();
				record_read_snapshot(ctx, snapshot, &seen);
			}
			cursor += piece.content.len();
			if index + 1 < pieces.len() {
				cursor += 2;
			}
		}
		let external_content = targets.iter().any(|target| {
			matches!(&target.kind,
				TargetKind::Internal { url, .. }
					if matches!(url.scheme.as_str(), "http" | "https"))
		});
		let details = read_details(&displays, &notes, &warnings);
		let mut execution = ToolExecution::success(content, truncated)
			.with_external_content(external_content)
			.with_details(Some(details));
		if let Some(error) = first_error {
			execution.ok = false;
			execution.error = Some(error);
		}
		Ok(execution)
	}
}

#[cfg(test)]
mod tests {
	use std::{collections::HashMap, sync::Arc};

	use async_trait::async_trait;

	use super::*;
	use crate::{
		domain::ErrorCode,
		edit_core::{EditMode, EditSettings, hashline::hash::compute_file_hash},
		ports::{
			ArtifactMeta, ArtifactRef, ArtifactStore, AstGrepOutput, BoundedFile, FileSearch,
			GlobOutput, GrepOutput, GrepRequest, InternalUrlRouter, ResolvedArtifact, ToolLimits,
			WHOLE_FILE_READ_LIMIT, Workspace, slice_read_text,
		},
	};

	fn valid(args: Value) -> bool {
		ReadTool.validate(&args, 0).is_ok()
	}

	#[tokio::test]
	async fn summarize_flag_validation_rules() {
		assert!(valid(json!({"path": "src/main.rs", "summarize": true})));
		assert!(
			invalid(json!({"path": "src/main.rs", "summarize": true, "limit": 5}))
				.contains("summarize cannot be combined")
		);
		assert!(
			invalid(json!({"path": "src/main.rs", "summarize": true, "offset": 1}))
				.contains("summarize cannot be combined")
		);
		assert!(invalid(json!({"path": "artifact://0", "summarize": true})).contains("internal URL"));
		assert!(invalid(json!({"path": "a.txt;artifact://0", "offset": 1})).contains("internal URL"));
		assert!(invalid(json!({"path": " artifact://0", "offset": 1})).contains("internal URL"));
		assert!(invalid(json!({"path": "artifact://0", "offset": 1})).contains("internal URL"));
		assert!(invalid(json!({"path": "artifact://0", "limit": 5})).contains("internal URL"));
		assert!(valid(json!({"path": "src/main.rs", "summarize": false})));

		// Selector-shaped paths stay lenient until the literal probe:
		// with no file literally named `src/main.rs:10-20`, execute
		// rejects summarize.
		let ctx = test_ctx(&[("src/main.rs", "fn main() {}\n")]);
		let error = ReadTool
			.execute(&ctx, json!({"path": "src/main.rs:10-20", "summarize": true}))
			.await
			.expect_err("summarize with selector must fail");
		assert!(error.message.contains("whole workspace files only"), "{}", error.message);
	}

	#[test]
	fn summarize_source_elides_large_bodies_and_falls_back() {
		let mut code = String::from("fn big() {\n");
		for index in 0..40 {
			code.push_str(&format!("    let x{index} = compute({index});\n"));
		}
		code.push_str("    x39\n}\n");
		let summarized = summarize_source(&code, "src/big.rs");
		assert!(summarized.contains("fn big()"), "signature kept: {summarized}");
		assert!(
			summarized.contains("[elided lines") || !summarized.contains("let x20"),
			"body elided: {summarized}"
		);
		// Unsupported language: unchanged text, never an error.
		let plain = "just some prose\nwith lines\n";
		assert_eq!(summarize_source(plain, "notes.txt"), plain);
	}

	fn invalid(args: Value) -> String {
		ReadTool
			.validate(&args, 0)
			.expect_err("must be rejected")
			.message
	}

	fn hashline_ctx(mut ctx: ToolContext<'static>) -> ToolContext<'static> {
		ctx.edit_settings = EditSettings {
			mode: EditMode::Hashline,
			enforce_seen_lines: false,
			syntax_check: true,
			..EditSettings::default()
		};
		ctx
	}

	fn assert_snapshot_header(line: &str, path: &str) -> String {
		let inner = line
			.strip_prefix('[')
			.and_then(|line| line.strip_suffix(']'))
			.expect("bracketed snapshot header");
		let (header_path, tag) = inner.split_once('#').expect("hash separator");
		assert_eq!(header_path, path);
		assert_eq!(tag.len(), 4, "4-hex tag: {tag}");
		assert!(
			tag.bytes()
				.all(|byte| matches!(byte, b'0'..=b'9' | b'A'..=b'F')),
			"uppercase hex tag: {tag}"
		);
		tag.to_string()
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
		) -> Result<GlobOutput> {
			Ok(GlobOutput::default())
		}

		async fn grep_text(
			&self,
			_request: &GrepRequest,
			_cancel: crate::ports::CancelSignal,
		) -> Result<GrepOutput> {
			Ok(GrepOutput::default())
		}

		async fn ast_grep_text(
			&self,
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<AstGrepOutput> {
			Ok(AstGrepOutput::default())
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

	#[tokio::test]
	async fn inline_selectors_parse_and_conflict_with_explicit_args() {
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
		// Static range checks fire even when a selector spelling is
		// present; the probed parse cannot rescue invalid ranges.
		assert!(invalid(json!({"path": "a.txt:10-20", "offset": 0})).contains("1-based"));
		assert!(invalid(json!({"path": "a.txt:10-20", "limit": 0})).contains("at least 1"));
		assert!(invalid(json!({"path": "a.txt:0-5"})).contains("1-based"));
		assert!(invalid(json!({"path": "a.txt:5-3"})).contains("before its start"));
		assert!(invalid(json!({"path": "a.txt:-0"})).contains("1-based"));
		// Selector+offset/limit reject only when no literal file
		// `a.txt:10-20` exists to rescue the spelling.
		let ctx = test_ctx(&[("a.txt", "one\ntwo\n")]);
		let offset = ReadTool
			.execute(&ctx, json!({"path": "a.txt:10-20", "offset": 5}))
			.await
			.expect_err("selector with offset must fail");
		assert!(offset.message.contains("selector"), "{}", offset.message);
		let limit = ReadTool
			.execute(&ctx, json!({"path": "a.txt:10-20", "limit": 5}))
			.await
			.expect_err("selector with limit must fail");
		assert!(limit.message.contains("selector"), "{}", limit.message);
	}

	#[test]
	fn colon_containing_paths_are_not_selectors() {
		for path in ["a:b.txt", "dir/a:1x", "dir/a:", "C:/x.txt", "a.txt:10+", "a.txt:10+L"] {
			assert!(split_read_selector(path).expect("parse").is_none(), "{path}");
			assert!(valid(json!({"path": path})), "{path}");
		}
	}

	#[tokio::test]
	async fn extended_selector_forms_parse_to_windows() {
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
		assert!(invalid(json!({"path": "a.txt:10+5", "offset": 0})).contains("1-based"));
		assert!(invalid(json!({"path": "a.txt:10+5", "limit": 0})).contains("at least 1"));
		assert!(invalid(json!({"path": "a.txt:10+0"})).contains("at least 1"));
		assert!(invalid(json!({"path": "a.txt:5-3,7"})).contains("before its start"));
		assert!(invalid(json!({"path": "a.txt:0,5"})).contains("1-based"));
		let ctx = test_ctx(&[("a.txt", "one\ntwo\n")]);
		let error = ReadTool
			.execute(&ctx, json!({"path": "a.txt:1-2,9", "offset": 1}))
			.await
			.expect_err("range list with offset must fail");
		assert!(error.message.contains("selector"), "{}", error.message);
	}

	#[test]
	fn multi_range_selector_sorts_merges_and_displays() {
		let target = split_read_target("a.txt:5-6,1-2,2-3")
			.expect("parse")
			.expect("selector");
		assert_eq!(target.path, "a.txt");
		assert_eq!(
			target.kind,
			TargetKind::Ranges(vec![LineRange { start: 1, end: Some(3) }, LineRange {
				start: 5,
				end:   Some(6),
			},])
		);
		assert_eq!(target.display_spec(), "a.txt:1-3,5-6");
		// A list merging to one range keeps D3 window semantics.
		let single = split_read_selector("a.txt:1-2,2-3")
			.expect("parse")
			.expect("selector");
		assert_eq!(single.offset, Some(1));
		assert_eq!(single.limit, Some(3));
	}

	#[tokio::test]
	async fn semicolon_splitter_is_brace_and_escape_aware() {
		assert_eq!(split_path_list_escaped("a.txt;b.txt"), vec!["a.txt", "b.txt"]);
		assert_eq!(split_path_list_escaped("a{b;c};d"), vec!["a{b;c}", "d"]);
		assert_eq!(split_path_list_escaped(r"a\;b;c"), vec!["a;b", "c"]);
		assert_eq!(split_path_list_escaped("a.txt; b.txt "), vec!["a.txt", "b.txt"]);
		assert_eq!(split_path_list_escaped("only.txt"), vec!["only.txt"]);
		// A single escaped path resolves through the splitter result.
		let semi = parse_read_request(&json!({"path": r"a\;b.txt"})).expect("parse");
		assert_eq!(semi.len(), 1);
		assert_eq!(semi[0].path, "a;b.txt");
		let back = parse_read_request(&json!({"path": r"a\\b.txt"})).expect("parse");
		assert_eq!(back.len(), 1);
		assert_eq!(back[0].path, r"a\b.txt");
		// Static range checks fire even for a `;` list spelling.
		assert!(invalid(json!({"path": "a.txt;b.txt", "offset": 0})).contains("1-based"));
		assert!(invalid(json!({"path": "a.txt;b.txt", "limit": 0})).contains("at least 1"));
		assert!(valid(json!({"path": "a.txt;b.txt:1-2"})));

		// List-shape rejections wait for the literal probe (a file
		// literally named `a.txt;b.txt` would win).
		let ctx = test_ctx(&[("a.txt", "alpha\n"), ("b.txt", "beta\n")]);
		let empty = ReadTool
			.execute(&ctx, json!({"path": "a.txt;;b.txt"}))
			.await
			.expect_err("empty list entry must fail");
		assert!(empty.message.contains("empty"), "{}", empty.message);
		let offset = ReadTool
			.execute(&ctx, json!({"path": "a.txt;b.txt", "offset": 1}))
			.await
			.expect_err("list with offset must fail");
		assert!(offset.message.contains("offset"), "{}", offset.message);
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

	#[test]
	fn render_ranges_never_reports_capped_prefix_as_total() {
		// Oversized-file streaming read of `:1-10`: only 10 lines were
		// scanned, so total_lines=10 is a capped prefix count, not the
		// file's line total. Rendering must not claim "10 lines total"
		// or treat a range past the prefix as past EOF.
		let capped = ReadRangesResult {
			total_lines:        10,
			total_lines_capped: true,
			slices:             vec![
				crate::ports::ReadRangeSlice {
					range:   LineRange { start: 1, end: Some(10) },
					content: "line\n".repeat(10),
				},
				crate::ports::ReadRangeSlice {
					range:   LineRange { start: 99, end: Some(100) },
					content: String::new(),
				},
			],
		};
		let (content, note, line_map) = render_ranges(&capped);
		assert!(content.contains("1|line"), "{content}");
		assert!(content.contains("10|line"), "{content}");
		assert!(!content.contains("lines total"), "{content}");
		assert_eq!(note, None);
		assert_eq!(line_map.len(), 10);
		// Same shape with an exact count keeps the past-EOF notice.
		let exact = ReadRangesResult { total_lines_capped: false, ..capped };
		let (_, note, _) = render_ranges(&exact);
		assert!(
			note.expect("past-EOF notice").contains("(10 lines total)"),
			"exact count must still report its total"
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
			details["warnings"]
				.as_array()
				.expect("warnings")
				.iter()
				.any(|note| note
					.as_str()
					.expect("note")
					.contains("Could not read missing.txt"))
		);
		assert!(
			!details["notes"]
				.as_array()
				.expect("notes")
				.iter()
				.any(|note| note.as_str().expect("note").contains("Could not read")),
			"interpreted-paths notice stays informational, out of warnings: {details}"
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

	#[tokio::test]
	async fn replace_mode_reads_emit_no_header_or_snapshot() {
		let ctx = test_ctx(&[("a.txt", "one\ntwo\n")]);
		let result = ReadTool
			.execute(&ctx, json!({"path": "a.txt"}))
			.await
			.expect("read");
		assert_eq!(result.content.as_deref(), Some("one\ntwo\n"));
		assert!(ctx.snapshots.head("a.txt").is_none());
	}

	#[tokio::test]
	async fn hashline_read_emits_snapshot_header_with_known_tag() {
		let ctx = hashline_ctx(test_ctx(&[("a.txt", "a\nb\n")]));
		let result = ReadTool
			.execute(&ctx, json!({"path": "a.txt"}))
			.await
			.expect("read");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert_eq!(content, "[a.txt#9A46]\na\nb\n");
		let tag = assert_snapshot_header(content.lines().next().expect("header"), "a.txt");
		assert_eq!(tag, "9A46");
		let snapshot = ctx.snapshots.head("a.txt").expect("snapshot");
		assert_eq!(snapshot.hash, "9A46");
		assert_eq!(snapshot.text, "a\nb\n");
		assert_eq!(snapshot.raw_bytes(), Some(b"a\nb\n".as_slice()));
		assert_eq!(snapshot.seen_lines.expect("seen lines").ranges(), &[(1, 2)]);
	}

	#[tokio::test]
	async fn hashline_read_preserves_exact_raw_bytes_for_bom_crlf() {
		let raw = "\u{feff}a\r\nb\r\n";
		let ctx = hashline_ctx(test_ctx(&[("f.txt", raw)]));
		let result = ReadTool
			.execute(&ctx, json!({"path": "f.txt"}))
			.await
			.expect("read");
		let content = result.content.expect("content");
		assert_eq!(content, format!("[f.txt#9A46]\n{raw}"));
		let snapshot = ctx.snapshots.head("f.txt").expect("snapshot");
		assert_eq!(snapshot.text, "a\nb\n");
		assert_eq!(snapshot.raw_bytes(), Some(raw.as_bytes()));
		assert_eq!(snapshot.seen_lines.expect("seen lines").ranges(), &[(1, 2)]);
	}

	#[tokio::test]
	async fn hashline_range_and_multi_target_reads_record_displayed_lines() {
		let ctx = hashline_ctx(test_ctx(&[
			("a.txt", "one\ntwo\nthree\n"),
			("b.txt", "alpha\nbeta\ngamma\n"),
		]));
		let ranged = ReadTool
			.execute(&ctx, json!({"path": "a.txt:2-3"}))
			.await
			.expect("range read");
		let content = ranged.content.expect("content");
		let tag = assert_snapshot_header(content.lines().next().expect("header"), "a.txt");
		assert_eq!(tag, compute_file_hash("one\ntwo\nthree\n"));
		assert_eq!(content, format!("[a.txt#{tag}]\ntwo\nthree\n"));
		assert_eq!(
			ctx.snapshots
				.head("a.txt")
				.expect("a snapshot")
				.seen_lines
				.expect("seen")
				.ranges(),
			&[(2, 3)]
		);

		let multi = ReadTool
			.execute(&ctx, json!({"path": "a.txt;b.txt:2"}))
			.await
			.expect("multi-target read");
		let content = multi.content.expect("content");
		let headers: Vec<&str> = content
			.lines()
			.filter(|line| line.starts_with('['))
			.collect();
		assert_eq!(headers.len(), 2, "one header per target: {content}");
		assert_snapshot_header(headers[0], "a.txt");
		assert_snapshot_header(headers[1], "b.txt");
		assert_eq!(
			ctx.snapshots
				.head("a.txt")
				.expect("a snapshot")
				.seen_lines
				.expect("seen")
				.ranges(),
			&[(1, 3)]
		);
		assert_eq!(
			ctx.snapshots
				.head("b.txt")
				.expect("b snapshot")
				.seen_lines
				.expect("seen")
				.ranges(),
			&[(2, 2)]
		);
	}

	#[tokio::test]
	async fn hashline_truncated_read_marks_only_emitted_lines_seen() {
		let mut ctx = hashline_ctx(test_ctx(&[("a.txt", "one\ntwo\nthree\nfour\nfive\n")]));
		let tag = compute_file_hash("one\ntwo\nthree\nfour\nfive\n");
		let header = format!("[a.txt#{tag}]");
		ctx.limits.max_output_bytes = header.len() + (1 + "one".len()) + (1 + "two".len());
		let result = ReadTool
			.execute(&ctx, json!({"path": "a.txt"}))
			.await
			.expect("truncated read");
		assert!(result.truncated, "output must carry the truncation footer");
		let content = result.content.expect("content");
		assert!(content.starts_with(&header), "{content}");
		assert!(content.contains("… [truncated"), "{content}");
		assert!(!content.contains("three"), "line 3 was not emitted: {content}");
		let seen = ctx
			.snapshots
			.head("a.txt")
			.expect("snapshot")
			.seen_lines
			.expect("seen");
		assert_eq!(seen.ranges(), &[(1, 2)], "only emitted lines are seen");
	}

	#[tokio::test]
	async fn hashline_multi_target_truncation_never_marks_unemitted_lines_seen() {
		let mut ctx = hashline_ctx(test_ctx(&[("a.txt", "one\ntwo\n"), ("b.txt", "alpha\nbeta\n")]));
		let a_tag = compute_file_hash("one\ntwo\n");
		let b_tag = compute_file_hash("alpha\nbeta\n");
		let notice = "Note: interpreted as 2 paths: a.txt, b.txt";
		let a_piece = format!("── a.txt ──\n[a.txt#{a_tag}]\none\ntwo\n");
		let b_piece = format!("── b.txt ──\n[b.txt#{b_tag}]\nalpha\nbeta\n");
		let full = format!("{notice}\n\n{a_piece}\n\n{b_piece}");
		let keep = format!("{notice}\n\n{a_piece}\n\n── b.txt ──\n[b.txt#{b_tag}]");
		assert!(full.starts_with(&keep), "fixture prefix");
		ctx.limits.max_output_bytes = keep.len();
		let result = ReadTool
			.execute(&ctx, json!({"path": "a.txt;b.txt"}))
			.await
			.expect("truncated multi read");
		assert!(result.truncated, "truncated");
		assert_eq!(
			ctx.snapshots
				.head("a.txt")
				.expect("a snapshot")
				.seen_lines
				.expect("seen")
				.ranges(),
			&[(1, 2)]
		);
		let b_snapshot = ctx.snapshots.head("b.txt").expect("b snapshot");
		assert_eq!(b_snapshot.raw_bytes(), Some(b"alpha\nbeta\n".as_slice()));
		assert_eq!(
			b_snapshot.seen_lines.expect("seen").ranges(),
			&[(0, 0)],
			"only b's header was emitted: NO_FULL_LINE sentinel, no source line seen"
		);
	}

	enum WholeMode {
		TooLarge,
		NotUtf8,
	}

	struct FallbackWorkspace {
		raw:  String,
		mode: WholeMode,
	}

	#[async_trait]
	impl Workspace for FallbackWorkspace {
		async fn read_text(
			&self,
			_path: &str,
			offset: Option<i64>,
			limit: Option<usize>,
		) -> Result<String> {
			slice_read_text(&self.raw, offset, limit)
		}

		async fn write_text(&self, _path: &str, _content: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}

		async fn read_whole(&self, _path: &str) -> Result<BoundedFile> {
			match self.mode {
				WholeMode::TooLarge => Ok(BoundedFile::TooLarge { limit: WHOLE_FILE_READ_LIMIT }),
				WholeMode::NotUtf8 => Err(ApiError::invalid_request("file is not valid UTF-8")),
			}
		}
	}

	fn fallback_ctx(raw: &str, mode: WholeMode) -> ToolContext<'static> {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		std::mem::forget(_tx);
		let mut ctx = ToolContext::new(
			Arc::new(FallbackWorkspace { raw: raw.to_string(), mode }),
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_048_576),
		);
		ctx.edit_settings = EditSettings {
			mode: EditMode::Hashline,
			enforce_seen_lines: false,
			syntax_check: true,
			..EditSettings::default()
		};
		ctx
	}

	#[tokio::test]
	async fn hashline_read_falls_back_without_header_on_too_large_or_non_utf8() {
		for mode in [WholeMode::TooLarge, WholeMode::NotUtf8] {
			let ctx = fallback_ctx("alpha\nbeta\n", mode);
			let result = ReadTool
				.execute(&ctx, json!({"path": "a.txt"}))
				.await
				.expect("fallback read");
			assert_eq!(result.content.as_deref(), Some("alpha\nbeta\n"));
			assert!(ctx.snapshots.head("a.txt").is_none(), "no snapshot on fallback");
		}
	}

	struct MemoryArtifacts {
		inner: std::sync::Mutex<MemoryArtifactsState>,
	}

	struct MemoryArtifactsState {
		next:  u64,
		items: HashMap<(String, String), (Vec<u8>, String)>,
	}

	impl MemoryArtifacts {
		fn new() -> Self {
			Self {
				inner: std::sync::Mutex::new(MemoryArtifactsState { next: 0, items: HashMap::new() }),
			}
		}
	}

	#[async_trait]
	impl ArtifactStore for MemoryArtifacts {
		async fn put(
			&self,
			session_id: &str,
			bytes: &[u8],
			meta: &ArtifactMeta,
			_cancel: crate::ports::CancelSignal,
		) -> Result<ArtifactRef> {
			let mut state = self.inner.lock().expect("artifacts state");
			let id = state.next.to_string();
			state.next += 1;
			state.items.insert(
				(session_id.to_string(), id.clone()),
				(bytes.to_vec(), meta.content_type.clone()),
			);
			Ok(ArtifactRef { id, size: bytes.len() as u64, content_type: meta.content_type.clone() })
		}

		async fn resolve(&self, session_id: &str, id: &str) -> Result<ResolvedArtifact> {
			let state = self.inner.lock().expect("artifacts state");
			let (bytes, content_type) = state
				.items
				.get(&(session_id.to_string(), id.to_string()))
				.cloned()
				.ok_or_else(|| {
					ApiError::new(ErrorCode::NotFound, format!("Artifact {id} not found"))
				})?;
			Ok(ResolvedArtifact {
				id: id.to_string(),
				size: bytes.len() as u64,
				content_type,
				immutable: true,
			})
		}

		async fn read_ranges(
			&self,
			session_id: &str,
			id: &str,
			ranges: &[LineRange],
			raw: bool,
			_cancel: crate::ports::CancelSignal,
		) -> Result<ReadRangesResult> {
			let state = self.inner.lock().expect("artifacts state");
			let (bytes, _) = state
				.items
				.get(&(session_id.to_string(), id.to_string()))
				.cloned()
				.ok_or_else(|| {
					ApiError::new(ErrorCode::NotFound, format!("Artifact {id} not found"))
				})?;
			if raw
				&& ranges.len() == 1
				&& ranges[0].start == 1
				&& ranges[0].end.is_none()
				&& bytes.len() as u64 > crate::ports::MAX_INLINE_ARTIFACT_BYTES
			{
				return Err(ApiError::invalid_request(format!(
					"Unbounded raw read blocked for artifact://{id}"
				)));
			}
			let text = std::str::from_utf8(&bytes)
				.map_err(|_| ApiError::invalid_request("artifact is not valid UTF-8"))?;
			slice_read_ranges(text, ranges)
		}

		async fn list(&self, session_id: &str) -> Result<Vec<String>> {
			let state = self.inner.lock().expect("artifacts state");
			let mut ids: Vec<String> = state
				.items
				.keys()
				.filter(|(sid, _)| sid == session_id)
				.map(|(_, id)| id.clone())
				.collect();
			ids.sort();
			Ok(ids)
		}
	}

	fn artifact_ctx() -> (Arc<MemoryArtifacts>, ToolContext<'static>) {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		std::mem::forget(_tx);
		let store = Arc::new(MemoryArtifacts::new());
		let artifact_store: Arc<dyn ArtifactStore> = store.clone();
		let router = Arc::new(InternalUrlRouter::with_artifact(artifact_store.clone()));
		let mut ctx = ToolContext::new(
			Arc::new(MemoryWorkspace { files: HashMap::new() }),
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_048_576),
		);
		ctx.session_id = "s1".to_string();
		ctx.artifact_store = artifact_store;
		ctx.internal_urls = router;
		(store, ctx)
	}

	#[tokio::test]
	async fn http_read_marks_external_content_sanitizes_and_forwards_raw() {
		struct RecordingFetch {
			raw:  std::sync::Mutex<Vec<bool>>,
			text: String,
		}

		#[async_trait]
		impl crate::ports::WebFetchPort for RecordingFetch {
			async fn fetch(
				&self,
				request: &crate::ports::WebFetchRequest,
				_cancel: crate::ports::CancelSignal,
			) -> Result<crate::ports::WebFetchResponse> {
				self.raw.lock().expect("raw").push(request.raw);
				Ok(crate::ports::WebFetchResponse { text: self.text.clone(), ..Default::default() })
			}
		}

		let fetch = Arc::new(RecordingFetch {
			raw:  std::sync::Mutex::new(Vec::new()),
			text: "a\u{200B}b\n".to_string(),
		});
		let router = Arc::new(InternalUrlRouter::new());
		for scheme in ["http", "https"] {
			router
				.mount_builtin(Arc::new(crate::internal_url::HttpUrlHandler::new(
					if scheme == "http" { "http" } else { "https" },
					fetch.clone(),
				)) as Arc<dyn crate::internal_url::InternalUrlHandler>)
				.expect("mount");
		}
		let (_store, mut ctx) = artifact_ctx();
		ctx.internal_urls = router;

		let raw = ReadTool
			.execute(&ctx, json!({"path": "http://example.com/page:raw"}))
			.await
			.expect("raw http read");
		assert!(raw.external_content, "http read must taint external content");
		assert_eq!(raw.content.as_deref(), Some("ab\n"));
		assert_eq!(*fetch.raw.lock().expect("raw"), vec![true]);

		let lines = ReadTool
			.execute(&ctx, json!({"path": "http://example.com/page:1"}))
			.await
			.expect("lines http read");
		assert!(lines.external_content);
		assert_eq!(lines.content.as_deref(), Some("ab\n"));
		assert_eq!(*fetch.raw.lock().expect("raw"), vec![true, false]);
	}

	#[test]
	fn internal_url_selectors_peel_before_file_selectors() {
		let parsed = parse_read_request(&json!({"path": "artifact://0:1-3000"})).expect("parse");
		assert_eq!(parsed.len(), 1);
		assert_eq!(parsed[0].display_spec(), "artifact://0:1-3000");
		match &parsed[0].kind {
			TargetKind::Internal { href, url, sel } => {
				assert_eq!(href, "artifact://0");
				assert_eq!(url.scheme, "artifact");
				assert_eq!(url.host, "0");
				assert_eq!(sel, &Sel::Lines {
					ranges: vec![LineRange { start: 1, end: Some(3000) }],
					raw:    false,
				});
			},
			other => panic!("expected internal target, got {other:?}"),
		}
		for (path, expected) in [
			("artifact://0:raw:1-3000", "artifact://0:raw:1-3000"),
			("artifact://0:1-3000:raw", "artifact://0:raw:1-3000"),
			("artifact://0:raw", "artifact://0:raw"),
		] {
			let parsed = parse_read_request(&json!({"path": path})).expect("parse");
			assert_eq!(parsed[0].display_spec(), expected, "{path}");
			assert!(matches!(
				&parsed[0].kind,
				TargetKind::Internal { sel: Sel::Raw, .. }
					| TargetKind::Internal { sel: Sel::Lines { raw: true, .. }, .. }
			));
		}
		let whole = parse_read_request(&json!({"path": "artifact://0"})).expect("whole");
		assert_eq!(whole[0].display_spec(), "artifact://0");
		assert!(matches!(&whole[0].kind, TargetKind::Internal { sel: Sel::None, .. }));

		for path in ["a:b.txt", "dir/a:1x", "a.txt:10-20"] {
			let parsed = parse_read_request(&json!({"path": path})).expect("file path");
			assert!(
				!matches!(&parsed[0].kind, TargetKind::Internal { .. }),
				"file path must not become internal: {path}"
			);
		}
		let error = parse_read_request(&json!({"path": "artifact://0:1-2", "offset": 1}))
			.expect_err("conflict");
		assert!(error.message.contains("offset/limit"), "{}", error.message);
	}

	#[tokio::test]
	async fn unknown_internal_scheme_is_protocol_error_without_paths() {
		let (_store, ctx) = artifact_ctx();
		let error = ReadTool
			.execute(&ctx, json!({"path": "nope://0:1-2"}))
			.await
			.expect_err("unknown scheme");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(error.message.starts_with("Unknown protocol: nope://"), "{}", error.message);
		assert!(error.message.contains("Supported: artifact://"), "{}", error.message);
	}

	#[tokio::test]
	async fn artifact_put_resolve_and_read_roundtrip() {
		let (store, ctx) = artifact_ctx();
		let put = store
			.put("s1", b"one\ntwo\nthree\nfour\n", &ArtifactMeta::text(), ctx.cancel.clone())
			.await
			.expect("put");
		assert_eq!(put.id, "0");
		let resolved = ctx
			.artifact_store
			.resolve("s1", "0")
			.await
			.expect("resolve");
		assert_eq!(resolved.size, put.size);
		assert!(resolved.immutable);

		let read = ReadTool
			.execute(&ctx, json!({"path": "artifact://0:2-3"}))
			.await
			.expect("ranged read");
		assert!(read.ok, "{:?}", read.error);
		assert_eq!(read.content.as_deref(), Some("two\nthree\n"));
		assert_eq!(read.details.expect("details")["displayReadTargets"], json!(["artifact://0:2-3"]));

		let raw = ReadTool
			.execute(&ctx, json!({"path": "artifact://0:raw:2-3"}))
			.await
			.expect("raw read");
		assert_eq!(raw.content.as_deref(), Some("two\nthree\n"));

		let multi = ReadTool
			.execute(&ctx, json!({"path": "artifact://0:1-2,4"}))
			.await
			.expect("multi-range read");
		let content = multi.content.expect("content");
		assert!(content.contains("1|one"), "{content}");
		assert!(content.contains("4|four"), "{content}");

		let missing = ReadTool
			.execute(&ctx, json!({"path": "artifact://9"}))
			.await
			.expect_err("missing artifact");
		assert_eq!(missing.code, ErrorCode::NotFound);
		assert!(missing.message.contains("Artifact 9 not found"), "{}", missing.message);
	}

	#[tokio::test]
	async fn empty_host_artifact_read_returns_listing() {
		let (store, ctx) = artifact_ctx();
		let empty = ReadTool
			.execute(&ctx, json!({"path": "artifact://"}))
			.await
			.expect("empty listing");
		assert!(empty.ok, "{:?}", empty.error);
		assert_eq!(empty.content.as_deref(), Some("No entries.\n"));

		store
			.put("s1", b"one\ntwo\n", &ArtifactMeta::text(), ctx.cancel.clone())
			.await
			.expect("put");
		let listed = ReadTool
			.execute(&ctx, json!({"path": "artifact://"}))
			.await
			.expect("listing");
		assert!(listed.ok, "{:?}", listed.error);
		assert_eq!(listed.content.as_deref(), Some("artifact://0\n"));
		assert_eq!(listed.details.expect("details")["displayReadTargets"], json!(["artifact://"]));
	}

	fn outline_fixture() -> &'static str {
		"fn alpha() -> u32 {\n    let one = 1;\n    let two = 2;\n    let three = 3;\n    one + two \
		 + three\n}\n\nfn beta(a: u32) -> u32 {\n    let x = a + 1;\n    let y = a + 2;\n    let z = \
		 a + 3;\n    x + y + z\n}\n"
	}

	#[tokio::test]
	async fn outline_selector_renders_signatures_and_ranges() {
		let ctx = test_ctx(&[("fixture.rs", outline_fixture()), ("plain.txt", "just prose\n")]);
		let execution = ReadTool
			.execute(&ctx, json!({"path": "fixture.rs:outline"}))
			.await
			.expect("outline");
		assert!(execution.ok, "{:?}", execution.error);
		let content = execution.content.expect("content");
		assert!(content.contains("fn alpha() -> u32"), "{content}");
		assert!(content.contains("fn beta(a: u32) -> u32"), "{content}");
		assert!(content.contains("[lines 1-"), "range header: {content}");
		assert!(content.contains("[lines 8-"), "second range header: {content}");
		assert!(!content.contains("let one"), "body elided: {content}");
		assert_eq!(
			execution.details.expect("details")["displayReadTargets"],
			json!(["fixture.rs:outline"])
		);

		let batch = ReadTool
			.execute(&ctx, json!({"path": "fixture.rs:outline;plain.txt:1"}))
			.await
			.expect("outline batch");
		assert!(batch.ok, "{:?}", batch.error);
		let content = batch.content.expect("content");
		assert!(content.contains("fn alpha()"), "{content}");
		assert!(content.contains("just prose"), "{content}");

		let fallback = ReadTool
			.execute(&ctx, json!({"path": "plain.txt:outline"}))
			.await
			.expect("outline fallback");
		assert_eq!(fallback.content.as_deref(), Some("just prose\n"));
	}

	#[tokio::test]
	async fn outline_selector_rejects_offset_limit_and_summarize_combos() {
		assert!(valid(json!({"path": "fixture.rs:outline"})));
		let ctx = test_ctx(&[("fixture.rs", outline_fixture())]);
		let offset = ReadTool
			.execute(&ctx, json!({"path": "fixture.rs:outline", "offset": 1}))
			.await
			.expect_err("outline with offset must fail");
		assert!(offset.message.contains("selector"), "{}", offset.message);
		let limit = ReadTool
			.execute(&ctx, json!({"path": "fixture.rs:outline", "limit": 5}))
			.await
			.expect_err("outline with limit must fail");
		assert!(limit.message.contains("selector"), "{}", limit.message);
		let summarize = ReadTool
			.execute(&ctx, json!({"path": "fixture.rs:outline", "summarize": true}))
			.await
			.expect_err("outline with summarize must fail");
		assert!(summarize.message.contains("whole workspace files only"), "{}", summarize.message);
	}

	#[tokio::test]
	async fn outline_short_declaration_keeps_its_own_range() {
		// The short fn shares a kept segment with the next big fn's
		// signature; its range must not inherit the next fn's elided body.
		let source = "fn short() -> u32 { 1 }\n\nfn long(a: u32) -> u32 {\n    let w = a + 1;\n    \
		              let x = a + 2;\n    let y = a + 3;\n    let z = a + 4;\n    w + x + y + z\n}\n";
		let ctx = test_ctx(&[("short.rs", source)]);
		let execution = ReadTool
			.execute(&ctx, json!({"path": "short.rs:outline"}))
			.await
			.expect("outline");
		assert!(execution.ok, "{:?}", execution.error);
		let content = execution.content.expect("content");
		assert!(content.contains("[lines 1-1] fn short() -> u32 { 1 }"), "{content}");
		assert!(content.contains("[lines 3-9] fn long(a: u32) -> u32"), "{content}");
	}

	#[test]
	fn outline_declaration_matches_go_and_kotlin_forms() {
		for line in [
			"func main() {}",
			"func (r *Recv) method() {}",
			"data class Point(val x: Int)",
			"enum class Color { RED }",
			"sealed class Shape",
			"value class Id(val raw: Int)",
			"companion object { val origin = 0 }",
		] {
			assert!(is_outline_declaration(line), "expected declaration: {line}");
		}
		assert!(!is_outline_declaration("value = 1"));
		assert!(!is_outline_declaration("companion = 2"));
	}

	#[tokio::test]
	async fn outline_kotlin_declarations_and_indented_methods() {
		// Two-line class bodies escape elision (the elision trims the
		// opening and closing lines), so the indented method and
		// companion object stay in the kept scan: line-based matchers
		// list both, and each gets its own block range.
		let source = "data class Point(val x: Int) {\n    fun norm(): Int = x + y }\n\nclass Holder \
		              {\n    companion object { val origin = Point(0, 0) } }\n";
		let ctx = test_ctx(&[("shape.kt", source)]);
		let execution = ReadTool
			.execute(&ctx, json!({"path": "shape.kt:outline"}))
			.await
			.expect("outline");
		assert!(execution.ok, "{:?}", execution.error);
		let content = execution.content.expect("content");
		assert!(content.contains("[lines 1-2] data class Point(val x: Int) {"), "{content}");
		assert!(content.contains("[lines 2-2] fun norm(): Int = x + y }"), "{content}");
		assert!(content.contains("[lines 4-5] class Holder {"), "{content}");
		assert!(
			content.contains("[lines 5-5] companion object { val origin = Point(0, 0) } }"),
			"{content}"
		);
	}

	#[tokio::test]
	async fn outline_decorated_kotlin_declarations_skip_annotations() {
		let source = "@Composable\nfun Greeting(name: String) {\n    \
		              Text(name)\n}\n\n@Override\nfun describe(): String { return name }\n";
		let ctx = test_ctx(&[("screen.kt", source)]);
		let execution = ReadTool
			.execute(&ctx, json!({"path": "screen.kt:outline"}))
			.await
			.expect("outline");
		assert!(execution.ok, "{:?}", execution.error);
		let content = execution.content.expect("content");
		assert!(content.contains("[lines 2-4] fun Greeting(name: String) {"), "{content}");
		assert!(content.contains("[lines 7-7] fun describe(): String { return name }"), "{content}");
		assert!(!content.contains("@Composable"), "{content}");
		assert!(!content.contains("@Override"), "{content}");
	}

	#[test]
	fn outline_linescan_fallback_ranges_for_unsupported_path() {
		let source = "fun alpha() {\n    return 1 }\nclass Beta {\n    fun gamma() { return 2 } }\n";
		let content = outline_source_linescan(source, "notes.txt");
		assert!(content.contains("[lines 1-2] fun alpha() {"), "{content}");
		assert!(content.contains("[lines 3-4] class Beta {"), "{content}");
		assert!(content.contains("[lines 4-4] fun gamma() { return 2 } }"), "{content}");
	}

	#[tokio::test]
	async fn outline_go_func_declarations() {
		let source = "func short() int {\n    return 1\n}\n\nfunc long(a int) int {\n    x := a + \
		              1\n    y := a + 2\n    z := x + y\n    w := z + 1\n    return w\n}\n";
		let ctx = test_ctx(&[("main.go", source)]);
		let execution = ReadTool
			.execute(&ctx, json!({"path": "main.go:outline"}))
			.await
			.expect("outline");
		assert!(execution.ok, "{:?}", execution.error);
		let content = execution.content.expect("content");
		assert!(content.contains("[lines 1-3] func short() int {"), "{content}");
		assert!(content.contains("[lines 5-11] func long(a int) int {"), "{content}");
	}

	#[tokio::test]
	async fn outline_python_nested_def_keeps_own_range() {
		let source = "def outer():\n    x = 1\n    y = 2\n    def inner(): return x\n\ndef \
		              long_fn(a, b):\n    x = a + 1\n    y = b + 2\n    z = x + y\n    return z\n";
		let ctx = test_ctx(&[("nested.py", source)]);
		let execution = ReadTool
			.execute(&ctx, json!({"path": "nested.py:outline"}))
			.await
			.expect("outline");
		assert!(execution.ok, "{:?}", execution.error);
		let content = execution.content.expect("content");
		assert!(content.contains("[lines 1-4] def outer():"), "{content}");
		assert!(content.contains("[lines 4-4] def inner(): return x"), "{content}");
		assert!(content.contains("[lines 6-10] def long_fn(a, b):"), "{content}");
	}

	#[tokio::test]
	async fn outline_ignores_commented_declarations_and_joins_multiline_signature() {
		let source =
			"// fn fake() {}\nfn real(\n    a: u32,\n    b: u32,\n) -> u32 {\n    a + b\n}\n";
		let ctx = test_ctx(&[("real.rs", source)]);
		let execution = ReadTool
			.execute(&ctx, json!({"path": "real.rs:outline"}))
			.await
			.expect("outline");
		assert!(execution.ok, "{:?}", execution.error);
		let content = execution.content.expect("content");
		assert!(content.contains("[lines 2-7] fn real( a: u32, b: u32, ) -> u32 {"), "{content}");
		assert!(!content.contains("fake"), "commented declaration omitted: {content}");
	}

	struct ProbeWorkspace {
		files:   HashMap<String, String>,
		literal: Vec<String>,
	}

	#[async_trait]
	impl Workspace for ProbeWorkspace {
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

		async fn probe_literal_path(
			&self,
			path: &str,
			_cancel: &crate::ports::CancelSignal,
		) -> Result<bool> {
			Ok(self.literal.iter().any(|entry| entry == path))
		}
	}

	#[tokio::test]
	async fn literal_probe_keeps_colon_file_readable() {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		std::mem::forget(_tx);
		let ctx = ToolContext::new(
			Arc::new(ProbeWorkspace {
				files:   HashMap::from([("x:10-20".to_owned(), "payload\n".to_owned())]),
				literal: vec!["x:10-20".to_owned()],
			}),
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_048_576),
		);
		let execution = ReadTool
			.execute(&ctx, json!({"path": "x:10-20"}))
			.await
			.expect("literal read");
		assert!(execution.ok, "{:?}", execution.error);
		assert_eq!(execution.content.as_deref(), Some("payload\n"));
		assert_eq!(execution.details.expect("details")["displayReadTargets"], json!(["x:10-20"]));

		let prepared = ReadTool
			.prepare(&json!({"path": "x:10-20"}), 0)
			.expect("prepare");
		let scheduled = ReadTool
			.execute_parsed(&ctx, prepared, json!({"path": "x:10-20"}))
			.await
			.expect("prepared literal read");
		assert_eq!(scheduled.content.as_deref(), Some("payload\n"));

		// Unprobed prepare must not reject the selector+offset combo:
		// only the probed parse knows `x:10-20` is a literal filename.
		let prepared = ReadTool
			.prepare(&json!({"path": "x:10-20", "offset": 5}), 0)
			.expect("prepare accepts combo pending probe");
		let scheduled = ReadTool
			.execute_parsed(&ctx, prepared, json!({"path": "x:10-20", "offset": 5}))
			.await
			.expect("prepared literal read with offset");
		assert!(scheduled.ok, "{:?}", scheduled.error);

		// Unprobed prepare is lenient for summarize+selector too; the
		// probed re-parse sees the literal whole file and rescues it.
		let prepared = ReadTool
			.prepare(&json!({"path": "x:10-20", "summarize": true}), 0)
			.expect("prepare accepts summarize combo pending probe");
		let scheduled = ReadTool
			.execute_parsed(&ctx, prepared, json!({"path": "x:10-20", "summarize": true}))
			.await
			.expect("prepared literal summarize");
		assert!(scheduled.ok, "{:?}", scheduled.error);
		assert_eq!(scheduled.content.as_deref(), Some("payload\n"));
	}
}
