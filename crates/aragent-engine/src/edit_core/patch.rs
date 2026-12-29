//! The V4A patch envelope (`*** Begin Patch` … `*** End Patch`
//! with Add / Delete / Update / optional Move sections), moved
//! from the former `tools/apply_patch.rs` implementation.
//!
//! Parsing admits upstream 19.8.14 leniencies (MIT): the whole
//! envelope may be wrapped in a `<<EOF` heredoc, envelope/
//! section markers may be whitespace-padded, an update body may
//! open with a leading unified-diff file header (dropped), and
//! hunks may omit `@@` entirely (implicit first hunk). Hunk
//! headers stay whitespace-sensitive where they share a
//! namespace with context lines. Application seeks hunks with
//! the upstream complete-line passes (exact, trim-end, trim,
//! unicode) in file order on [`DecodedText`] (per-line endings
//! and the BOM preserved exactly), prepared against a
//! [`VirtualWorkspace`] so a failure in any section leaves
//! every file untouched.

use std::collections::{BTreeMap, HashMap};

use super::{
	PrepareError, PreparedFile,
	text::{DecodedText, js_trim, js_trim_end, js_trim_start, normalize_unicode},
	r#virtual::{Probe, VirtualWorkspace},
};
use crate::{
	domain::{ApiError, Result},
	ports::CancelSignal,
};

/// Cap on file sections in one patch.
pub(crate) const MAX_PATCH_FILES: usize = 100;

const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const END_OF_FILE: &str = "*** End of File";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HunkLine {
	Context(String),
	Remove(String),
	Add(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hunk {
	pub lines:          Vec<HunkLine>,
	pub end_of_file:    bool,
	pub change_context: Option<String>,
	pub old_start_line: Option<usize>,
	pub new_start_line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PatchOp {
	Add { path: String, lines: Vec<String> },
	Delete { path: String },
	Update { path: String, move_to: Option<String>, hunks: Vec<Hunk> },
}

impl PatchOp {
	#[must_use]
	pub(crate) fn path(&self) -> &str {
		match self {
			Self::Add { path, .. } | Self::Delete { path } | Self::Update { path, .. } => path,
		}
	}

	/// Destination path: the move target for a moved update, else
	/// the section path.
	#[must_use]
	pub(crate) fn dest(&self) -> &str {
		match self {
			Self::Update { path, move_to: Some(dest), .. } => dest,
			other => other.path(),
		}
	}

	#[must_use]
	pub(crate) fn kind(&self) -> &'static str {
		match self {
			Self::Add { .. } => "add",
			Self::Delete { .. } => "delete",
			Self::Update { move_to: Some(_), .. } => "move",
			Self::Update { .. } => "update",
		}
	}
}

fn invalid(message: impl Into<String>) -> ApiError {
	ApiError::invalid_request(message)
}

/// Bounded one-line snippet for error messages.
fn snippet(text: &str) -> String {
	text.chars().take(80).collect()
}

fn header_path(line: &str, prefix: &str) -> Result<String> {
	let path = strip_path_noise(line[prefix.len()..].trim());
	if path.is_empty() {
		return Err(invalid(format!("missing path after {prefix}")));
	}
	Ok(path)
}

/// Strip a file/move header accidentally nested in a path
/// (upstream `strip_apply_patch_path_noise`, 19.8.14, MIT).
fn strip_nested_header(value: &str, verbs: &[&str], noun: &str) -> Option<String> {
	let rest = value.trim_start().strip_prefix("***")?.trim_start();
	let mut matched: Option<&str> = None;
	for verb in verbs {
		if let Some(after) = rest.strip_prefix(verb)
			&& after.starts_with(|ch: char| ch.is_whitespace())
		{
			matched = Some(after.trim_start());
			break;
		}
	}
	let rest = matched?
		.strip_prefix(noun)?
		.trim_start()
		.strip_prefix(':')?
		.trim_start();
	Some(rest.to_string())
}

fn strip_path_noise(value: &str) -> String {
	let value = strip_nested_header(value, &["Add", "Update", "Delete"], "File")
		.unwrap_or_else(|| value.to_string());
	strip_nested_header(&value, &["Move"], "to").unwrap_or(value)
}

const DIFF_METADATA_PREFIXES: [&str; 15] = [
	"*** Update File:",
	"*** Add File:",
	"*** Delete File:",
	"diff --git ",
	"index ",
	"--- ",
	"+++ ",
	"new file mode ",
	"deleted file mode ",
	"rename from ",
	"rename to ",
	"similarity index ",
	"dissimilarity index ",
	"old mode ",
	"new mode ",
];

fn is_hunk_header(line: &str) -> bool {
	line.starts_with("@@")
}

fn digits_prefix(s: &str) -> Option<(&str, &str)> {
	let len = s.bytes().take_while(|byte| byte.is_ascii_digit()).count();
	(len > 0).then(|| s.split_at(len))
}

fn range_part(s: &str) -> Option<(&str, &str)> {
	let (start, rest) = digits_prefix(s)?;
	match rest.strip_prefix(',') {
		Some(count) => Some((start, digits_prefix(count)?.1)),
		None => Some((start, rest)),
	}
}

/// Parses `@@ -old[,count] +new[,count] @@ [context]`.
fn parse_unified_header(line: &str) -> Option<(usize, usize, Option<String>)> {
	let rest = line.strip_prefix("@@")?.trim_start().strip_prefix('-')?;
	let (old_start, rest) = range_part(rest)?;
	let (new_start, rest) = range_part(rest.trim_start().strip_prefix('+')?)?;
	let context = rest.trim_start().strip_prefix("@@")?.trim();
	Some((
		old_start.parse().ok()?,
		new_start.parse().ok()?,
		(!context.is_empty()).then(|| context.to_string()),
	))
}

/// Parses a starting line from `line 12` / `lines 12-15`, optionally
/// closed by `@@`.
fn parse_line_hint(value: &str) -> Option<usize> {
	let rest = value.strip_prefix("line")?;
	let rest = rest.strip_prefix('s').unwrap_or(rest);
	let rest = rest.strip_prefix(|ch: char| ch.is_whitespace())?;
	let (digits, rest) = digits_prefix(rest.trim_start())?;
	let tail = rest.trim_start();
	let rest = if let Some(end) = tail.strip_prefix('-') {
		digits_prefix(end.trim_start())?.1
	} else {
		rest
	};
	(rest.is_empty() || rest.trim_start() == "@@").then(|| digits.parse().unwrap_or(0))
}

fn is_top_of_file_hint(value: &str) -> bool {
	["top", "start", "beginning"].iter().any(|word| {
		let Some(rest) = value.strip_prefix(word) else {
			return false;
		};
		let Some(rest) = rest.strip_prefix(|ch: char| ch.is_whitespace()) else {
			return false;
		};
		let Some(rest) = rest.trim_start().strip_prefix("of") else {
			return false;
		};
		rest
			.strip_prefix(|ch: char| ch.is_whitespace())
			.is_some_and(|tail| tail.trim_start().eq_ignore_ascii_case("file"))
	})
}

#[derive(Debug, Default)]
struct ParsedHeader {
	contexts:       Vec<String>,
	old_start_line: Option<usize>,
	new_start_line: Option<usize>,
}

/// Parse one `@@` header line (upstream 19.8.14 dialects).
fn parse_hunk_header(line: &str) -> Result<ParsedHeader> {
	let t = line.trim_end();
	let empty_marker = t == "@@" || t.strip_prefix("@@").is_some_and(|rest| rest.trim() == "@@");
	if empty_marker {
		return Ok(ParsedHeader::default());
	}
	if let Some((old_start, new_start, context)) = parse_unified_header(t) {
		if old_start < 1 || new_start < 1 {
			return Err(invalid("Line numbers in @@ header must be >= 1"));
		}
		return Ok(ParsedHeader {
			contexts:       context.into_iter().collect(),
			old_start_line: Some(old_start),
			new_start_line: Some(new_start),
		});
	}
	if let Some(value) = t.strip_prefix("@@ ") {
		let trimmed = value.trim();
		let normalized = trimmed.strip_prefix("@@").map_or(trimmed, str::trim_start);
		if let Some(hint) = parse_line_hint(normalized) {
			if hint < 1 {
				return Err(invalid("Line hint must be >= 1"));
			}
			return Ok(ParsedHeader {
				old_start_line: Some(hint),
				new_start_line: Some(hint),
				..ParsedHeader::default()
			});
		}
		if is_top_of_file_hint(normalized) {
			return Ok(ParsedHeader {
				old_start_line: Some(1),
				new_start_line: Some(1),
				..ParsedHeader::default()
			});
		}
		return Ok(ParsedHeader {
			contexts: (!trimmed.is_empty())
				.then(|| trimmed.to_string())
				.into_iter()
				.collect(),
			..ParsedHeader::default()
		});
	}
	let context = t[2..].trim();
	Ok(ParsedHeader {
		contexts: (!context.is_empty())
			.then(|| context.to_string())
			.into_iter()
			.collect(),
		..ParsedHeader::default()
	})
}

fn is_signed_row(line: &str) -> bool {
	matches!(line.as_bytes().first(), Some(b'+' | b'-'))
}

fn is_diff_content_line(line: &str) -> bool {
	match line.as_bytes().first() {
		Some(b' ') => true,
		Some(b'+') => !line.starts_with("+++ "),
		Some(b'-') => !line.starts_with("--- "),
		_ => false,
	}
}

fn is_same_file(name: &str, path: &str) -> bool {
	let path = path.replace('\\', "/");
	let (long, short) = if name.len() > path.len() {
		(name, path.as_str())
	} else {
		(path.as_str(), name)
	};
	!short.is_empty()
		&& long
			.strip_suffix(short)
			.is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
}

/// Range of a leading unified-diff file header to drop, if any
/// (upstream `leading_file_header`, 19.8.14).
fn leading_file_header(lines: &[&str], path: &str) -> Option<std::ops::Range<usize>> {
	let start = lines.iter().position(|line| {
		let trimmed = line.trim();
		is_signed_row(line)
			|| !(trimmed.is_empty()
				|| DIFF_METADATA_PREFIXES
					.iter()
					.any(|prefix| trimmed.starts_with(prefix)))
	})?;
	let mut end = start;
	let mut names_path = true;
	for (marker, side) in [("--- ", "a/"), ("+++ ", "b/")] {
		if let Some(name) = lines.get(end).and_then(|line| line.strip_prefix(marker)) {
			names_path &= name
				.strip_prefix(side)
				.is_some_and(|name| is_same_file(name.trim_end(), path));
			end += 1;
		}
	}
	let next = lines.get(end)?;
	(end > start
		&& (parse_unified_header(next.trim_end()).is_some()
			|| (names_path && next.starts_with("@@"))))
	.then_some(start..end)
}

/// Parse the envelope. Recognized section headers only,
/// `+`-prefixed Add bodies, and hunk lines prefixed ` ` / `-` /
/// `+` (a bare empty hunk line is an empty context line).
/// `*** End of File` may terminate a hunk and asserts that hunk
/// ends at EOF; a `*** Move to:` is only accepted directly
/// after its `*** Update File:` header. Envelope/section
/// markers may be whitespace-padded, and the envelope may be
/// wrapped in a `<<EOF` heredoc (donor leniencies).
pub(crate) fn parse_patch(patch: &str) -> Result<Vec<PatchOp>> {
	if patch.contains('\0') {
		return Err(invalid("patch contains a NUL byte; only text patches can be applied"));
	}
	let mut all_lines: Vec<&str> = patch.lines().collect();
	// Lenient heredoc strip (donor): <<EOF / <<'EOF' / <<"EOF"
	// … EOF wrapping the whole envelope.
	if let (Some(first), Some(last)) = (
		all_lines.iter().position(|line| !line.trim().is_empty()),
		all_lines.iter().rposition(|line| !line.trim().is_empty()),
	) && last > first
		&& matches!(all_lines[first].trim(), "<<EOF" | "<<'EOF'" | "<<\"EOF\"")
		&& all_lines[last].trim() == "EOF"
	{
		all_lines = all_lines[first + 1..last].to_vec();
	}
	let start = all_lines.iter().position(|line| !line.trim().is_empty());
	let end = all_lines.iter().rposition(|line| !line.trim().is_empty());
	let (Some(first), Some(last)) = (start, end) else {
		return Err(invalid("patch is empty"));
	};
	if all_lines[first].trim() != BEGIN {
		return Err(invalid(format!(
			"patch must start with {BEGIN:?}, got: {}",
			snippet(all_lines[first])
		)));
	}
	if all_lines[last].trim() != END {
		return Err(invalid(format!(
			"patch must end with {END:?}, got: {}",
			snippet(all_lines[last])
		)));
	}
	let lines = &all_lines[first + 1..last];
	let mut sections: Vec<PatchOp> = Vec::new();
	let mut index = 0usize;
	while index < lines.len() {
		let line = lines[index];
		let trimmed = line.trim();
		if trimmed.is_empty() {
			index += 1;
			continue;
		}
		if trimmed.starts_with("*** Add File:") {
			let path = header_path(trimmed, "*** Add File:")?;
			index += 1;
			let mut body: Vec<String> = Vec::new();
			while index < lines.len() && !lines[index].trim_start().starts_with("*** ") {
				let body_line = lines[index];
				let Some(content) = body_line.strip_prefix('+') else {
					return Err(invalid(format!(
						"add file {path}: line must start with '+': {}",
						snippet(body_line)
					)));
				};
				body.push(content.to_string());
				index += 1;
			}
			sections.push(PatchOp::Add { path, lines: body });
		} else if trimmed.starts_with("*** Delete File:") {
			let path = header_path(trimmed, "*** Delete File:")?;
			index += 1;
			if index < lines.len()
				&& !lines[index].trim_start().starts_with("*** ")
				&& !lines[index].trim().is_empty()
			{
				return Err(invalid(format!(
					"delete file {path}: unexpected content line: {}",
					snippet(lines[index])
				)));
			}
			sections.push(PatchOp::Delete { path });
		} else if trimmed.starts_with("*** Update File:") {
			let path = header_path(trimmed, "*** Update File:")?;
			index += 1;
			let mut move_to: Option<String> = None;
			if index < lines.len() && lines[index].trim().starts_with("*** Move to:") {
				move_to = Some(header_path(lines[index].trim(), "*** Move to:")?);
				index += 1;
			}
			// Collect the raw body until the next column-zero
			// section header (upstream rule: an indented
			// header-shaped row inside a body is content).
			let body_start = index;
			while index < lines.len()
				&& !lines[index].starts_with("*** Add File:")
				&& !lines[index].starts_with("*** Delete File:")
				&& !lines[index].starts_with("*** Update File:")
			{
				index += 1;
			}
			let hunks = parse_update_body(&lines[body_start..index], &path)?;
			if hunks.is_empty() && move_to.is_none() {
				return Err(invalid(format!("update file {path}: no hunks")));
			}
			sections.push(PatchOp::Update { path, move_to, hunks });
		} else if trimmed.starts_with("*** ") {
			return Err(invalid(format!("unrecognized patch header: {}", snippet(line))));
		} else {
			return Err(invalid(format!(
				"expected a *** Add/Delete/Update File: header, got: {}",
				snippet(line)
			)));
		}
		if sections.len() > MAX_PATCH_FILES {
			return Err(invalid(format!("patch has more than {MAX_PATCH_FILES} file sections")));
		}
	}
	if sections.is_empty() {
		return Err(invalid("patch contains no file sections"));
	}
	Ok(sections)
}

/// Parse one update body (upstream `parse_hunks`, ApplyPatch
/// dialect): drop a leading unified file header, skip blank and
/// metadata rows between hunks, then parse hunks — an implicit
/// header-less first hunk, `@@` range/context/hint headers, and
/// nested bare/context headers folded into one hunk.
fn parse_update_body(body: &[&str], path: &str) -> Result<Vec<Hunk>> {
	let mut owned: Vec<&str> = body.to_vec();
	if let Some(range) = leading_file_header(&owned, path) {
		owned.drain(range);
	}
	let mut hunks: Vec<Hunk> = Vec::new();
	let mut index = 0usize;
	while index < owned.len() {
		let line = owned[index];
		let trimmed = line.trim();
		if trimmed.is_empty() {
			index += 1;
			continue;
		}
		if !is_diff_content_line(line)
			&& DIFF_METADATA_PREFIXES
				.iter()
				.any(|prefix| trimmed.starts_with(prefix))
		{
			index += 1;
			continue;
		}
		if line.starts_with("@@") && owned[index + 1..].iter().all(|next| next.trim().is_empty()) {
			break;
		}
		let (hunk, consumed) = parse_one_hunk(&owned[index..], path)?;
		hunks.push(hunk);
		index += consumed;
	}
	Ok(hunks)
}

/// Parse one hunk from `lines` (first line is body content or an
/// `@@` header). Returns the hunk and rows consumed. Divergence
/// from upstream: unprefixed junk rows are rejected here instead
/// of becoming context lines.
fn parse_one_hunk(lines: &[&str], path: &str) -> Result<(Hunk, usize)> {
	let mut header = ParsedHeader::default();
	let mut start = 0usize;
	if lines.first().is_some_and(|line| line.starts_with("@@")) {
		header = parse_hunk_header(lines[0])?;
		start = 1;
		// Fold nested bare/context headers into this hunk.
		while start < lines.len() {
			let line = lines[start];
			if !line.starts_with("@@") {
				break;
			}
			let t = line.trim_end();
			if parse_unified_header(t).is_some() {
				break;
			}
			if let Some(rest) = t.strip_prefix("@@ ") {
				if !rest.trim().is_empty() {
					header.contexts.push(rest.trim().to_string());
				}
				start += 1;
			} else if t == "@@" || t.strip_prefix("@@").is_some_and(|rest| rest.trim() == "@@") {
				start += 1;
			} else {
				break;
			}
		}
	}
	if start >= lines.len() {
		return Err(invalid(format!("update file {path}: empty hunk")));
	}
	let mut hunk_lines: Vec<HunkLine> = Vec::new();
	let mut end_of_file = false;
	let mut parsed = 0usize;
	let mut index = start;
	let mut consumed = lines.len();
	while index < lines.len() {
		let line = lines[index];
		index += 1;
		if line.is_empty()
			&& parsed > 0
			&& lines
				.get(index)
				.is_some_and(|next| next.trim_start().starts_with("@@"))
		{
			consumed = index - 1;
			break;
		}
		if !is_diff_content_line(line)
			&& line.trim_end() == END_OF_FILE
			&& line.starts_with(END_OF_FILE)
		{
			if parsed == 0 {
				return Err(invalid(format!("update file {path}: empty hunk")));
			}
			end_of_file = true;
			parsed += 1;
			consumed = index;
			break;
		}
		if matches!(line.trim(), "..." | "\u{2026}") {
			parsed += 1;
			continue;
		}
		if line.starts_with("@@") {
			if parsed == 0 {
				return Err(invalid(format!("update file {path}: empty hunk")));
			}
			consumed = index - 1;
			break;
		}
		let parsed_line = match line.chars().next() {
			Some(' ') => HunkLine::Context(line[1..].to_string()),
			Some('-') => HunkLine::Remove(line[1..].to_string()),
			Some('+') => HunkLine::Add(line[1..].to_string()),
			None => HunkLine::Context(String::new()),
			Some(other) => {
				return Err(invalid(format!(
					"update file {path}: hunk line must start with ' ', '-' or '+', got '{other}': {}",
					snippet(line)
				)));
			},
		};
		hunk_lines.push(parsed_line);
		parsed += 1;
	}
	if parsed == 0 {
		return Err(invalid(format!("update file {path}: empty hunk")));
	}
	Ok((
		Hunk {
			lines: hunk_lines,
			end_of_file,
			change_context: (!header.contexts.is_empty()).then(|| header.contexts.join("\n")),
			old_start_line: header.old_start_line,
			new_start_line: header.new_start_line,
		},
		consumed,
	))
}

/// First complete-line match for `pattern` at/after `start` via
/// the upstream apply-patch normalization passes (19.8.14,
/// MIT): exact, trim-end, trim, unicode. The first match wins
/// at the preferred position (end of file for EOF hunks), then
/// from `start`. Partial-line/substring matches never count,
/// and fuzzy similarity never decides placement (upstream
/// `seek_apply_patch_sequence`).
fn seek_apply_patch_sequence(
	lines: &[String],
	pattern: &[String],
	start: usize,
	eof: bool,
) -> Option<usize> {
	if pattern.is_empty() || pattern.len() > lines.len() {
		return None;
	}
	let end = lines.len() - pattern.len();
	if start > end {
		return None;
	}
	let comparisons: [fn(&str, &str) -> bool; 4] = [
		|a, b| a == b,
		|a, b| js_trim_end(a) == js_trim_end(b),
		|a, b| js_trim(a) == js_trim(b),
		|a, b| normalize_unicode(a) == normalize_unicode(b),
	];
	let preferred = if eof { end } else { start };
	for from in [preferred, start] {
		for compare in comparisons {
			if let Some(found) = (from..=end).find(|&index| {
				pattern
					.iter()
					.enumerate()
					.all(|(offset, line)| compare(&lines[index + offset], line))
			}) {
				return Some(found);
			}
		}
		if preferred == start {
			break;
		}
	}
	None
}

fn leading_ws(line: &str) -> &str {
	let end = line
		.find(|ch| ch != ' ' && ch != '\t')
		.unwrap_or(line.len());
	&line[..end]
}

fn indent_len(line: &str) -> usize {
	leading_ws(line).len()
}

fn is_blank_line(line: &str) -> bool {
	js_trim(line).is_empty()
}

fn equal_trimmed(left: &[String], right: &[String]) -> bool {
	left.len() == right.len()
		&& left
			.iter()
			.zip(right.iter())
			.all(|(a, b)| js_trim(a) == js_trim(b))
}

fn indent_char_of(lines: &[String]) -> char {
	lines
		.iter()
		.filter_map(|line| leading_ws(line).chars().next())
		.next()
		.unwrap_or(' ')
}

fn apply_indent_delta(lines: &[String], delta: i32, indent: char) -> Vec<String> {
	lines
		.iter()
		.map(|line| {
			if delta == 0 || is_blank_line(line) {
				return line.clone();
			}
			if delta > 0 {
				format!("{}{line}", indent.to_string().repeat(delta as usize))
			} else {
				let current = leading_ws(line);
				let remove = current
					.chars()
					.take((-delta) as usize)
					.map(char::len_utf8)
					.sum::<usize>();
				format!("{}{}", &current[remove..], &line[current.len()..])
			}
		})
		.collect()
}

/// Replace pure-tab leading indentation with `spaces_per_tab`
/// spaces per tab, per line (upstream
/// `convert_leading_tabs_to_spaces`, adapted to owned lines).
fn convert_tabs_to_spaces(lines: &[String], spaces_per_tab: usize) -> Vec<String> {
	if spaces_per_tab == 0 {
		return lines.to_vec();
	}
	lines
		.iter()
		.map(|line| {
			if is_blank_line(line) {
				return line.clone();
			}
			let ws = leading_ws(line);
			if !ws.contains('\t') {
				return line.clone();
			}
			let spaces = ws.chars().filter(|ch| *ch == ' ').count()
				+ ws.chars().filter(|ch| *ch == '\t').count() * spaces_per_tab;
			format!("{}{}", " ".repeat(spaces), js_trim_start(line))
		})
		.collect()
}

/// Replace a leading run of `spaces_per_tab` spaces with one tab
/// per run, per line (upstream `convert_leading_spaces_to_tabs`).
fn convert_spaces_to_tabs(lines: &[String], spaces_per_tab: usize) -> Vec<String> {
	if spaces_per_tab == 0 {
		return lines.to_vec();
	}
	lines
		.iter()
		.map(|line| {
			if is_blank_line(line) {
				return line.clone();
			}
			let ws = leading_ws(line);
			let (tabs, remainder) =
				(indent_len(line) / spaces_per_tab, indent_len(line) % spaces_per_tab);
			format!("{}{}{}", "\t".repeat(tabs), " ".repeat(remainder), &line[ws.len()..])
		})
		.collect()
}

/// Upstream `adjust_lines_indentation` (19.8.14, MIT), adapted:
/// realign replacement lines to the matched window — echoed
/// context lines take the actual file lines, a uniform indent
/// delta (or per-line local delta) shifts added lines, and
/// tab↔space ratio conversions normalize mixed indentation.
/// Exact matches pass through verbatim.
fn adjust_lines_indentation(
	pattern: &[String],
	actual: &[String],
	new_lines: &[String],
) -> Vec<String> {
	if pattern == actual || new_lines.is_empty() || equal_trimmed(pattern, new_lines) {
		return new_lines.to_vec();
	}
	let tab_only = |lines: &[String]| {
		lines
			.iter()
			.filter(|line| !is_blank_line(line))
			.all(|line| {
				let ws = leading_ws(line);
				ws.is_empty() || (ws.contains('\t') && !ws.contains(' '))
			})
	};
	let space_only = |lines: &[String]| {
		lines
			.iter()
			.filter(|line| !is_blank_line(line))
			.all(|line| !leading_ws(line).contains('\t'))
	};
	if tab_only(pattern) && space_only(actual) && actual.iter().any(|line| indent_len(line) > 0) {
		let mut ratios: Vec<usize> = pattern
			.iter()
			.zip(actual.iter())
			.filter_map(|(pattern_line, actual_line)| {
				let tabs = leading_ws(pattern_line)
					.chars()
					.filter(|ch| *ch == '\t')
					.count();
				let spaces = indent_len(actual_line);
				(tabs > 0 && spaces > 0).then(|| spaces / tabs)
			})
			.collect();
		ratios.sort();
		ratios.dedup();
		if ratios.len() == 1 {
			let converted = convert_tabs_to_spaces(pattern, ratios[0]);
			return adjust_lines_indentation(&converted, actual, new_lines);
		}
	}
	if space_only(pattern) && tab_only(actual) && actual.iter().any(|line| indent_len(line) > 0) {
		let mut samples: BTreeMap<(usize, usize), usize> = BTreeMap::new();
		for (pattern_line, actual_line) in pattern.iter().zip(actual.iter()) {
			let spaces = indent_len(pattern_line);
			let tabs = leading_ws(actual_line)
				.chars()
				.filter(|ch| *ch == '\t')
				.count();
			if spaces > 0 && tabs > 0 {
				*samples.entry((spaces, tabs)).or_default() += 1;
			}
		}
		if let Some((&(spaces, tabs), &count)) = samples.iter().max_by_key(|(_, count)| **count)
			&& count > 0
			&& tabs > 0
			&& spaces % tabs == 0
		{
			let spaces_per_tab = spaces / tabs;
			let converted_new = convert_spaces_to_tabs(new_lines, spaces_per_tab);
			let converted_actual = convert_tabs_to_spaces(actual, spaces_per_tab);
			return adjust_lines_indentation(pattern, &converted_actual, &converted_new);
		}
	}
	let mut delta: Option<i32> = None;
	for (pattern_line, actual_line) in pattern.iter().zip(actual.iter()) {
		if is_blank_line(pattern_line) || is_blank_line(actual_line) {
			continue;
		}
		let line_delta = indent_len(actual_line) as i32 - indent_len(pattern_line) as i32;
		match delta {
			None => delta = Some(line_delta),
			Some(previous) if previous != line_delta => return new_lines.to_vec(),
			Some(_) => {},
		}
	}
	let Some(delta) = delta.filter(|value| *value != 0) else {
		return new_lines.to_vec();
	};
	let pattern_trimmed: std::collections::HashSet<&str> =
		pattern.iter().map(|line| js_trim(line)).collect();
	let mut by_content: HashMap<&str, &String> = HashMap::new();
	for actual_line in actual {
		if pattern_trimmed.contains(js_trim(actual_line)) {
			by_content
				.entry(js_trim(actual_line))
				.or_insert(actual_line);
		}
	}
	let pattern_indents: Vec<usize> = pattern.iter().map(|line| indent_len(line)).collect();
	let local_delta: Option<Vec<(bool, i32)>> = (pattern.len() == new_lines.len()).then(|| {
		pattern
			.iter()
			.zip(new_lines.iter())
			.enumerate()
			.map(|(index, (pattern_line, new_line))| {
				(
					indent_len(new_line) == pattern_indents[index],
					indent_len(&actual[index]) as i32 - indent_len(pattern_line) as i32,
				)
			})
			.collect()
	});
	let indent = indent_char_of(actual);
	new_lines
		.iter()
		.enumerate()
		.map(|(index, line)| {
			if let Some(actual_line) = by_content.get(js_trim(line)) {
				return (*actual_line).clone();
			}
			if let Some(local) = &local_delta
				&& let Some(&(matches, line_delta)) = local.get(index)
				&& matches
				&& line_delta != 0
			{
				return apply_indent_delta(std::slice::from_ref(line), line_delta, indent)[0].clone();
			}
			apply_indent_delta(std::slice::from_ref(line), delta, indent)[0].clone()
		})
		.collect()
}

/// Apply hunks in file order (upstream
/// `compute_apply_patch_replacements`, 19.8.14, MIT): line hints
/// advance the cursor, `@@` context anchors seek sequentially,
/// then the complete-line passes place the hunk; an empty-match
/// hunk inserts at the cursor when anchored/hinted and appends
/// at EOF otherwise. Untouched lines keep their endings and
/// the BOM; inserted lines inherit endings per
/// [`DecodedText::splice_lines`]. Replacement lines are
/// realigned by [`adjust_lines_indentation`]. Divergence: the
/// upstream closest-match diagnostic is not ported (placement
/// errors use this module's shorter does-not-match message).
pub(crate) fn apply_hunks(text: &DecodedText, hunks: &[Hunk], path: &str) -> Result<DecodedText> {
	let mut result = text.clone();
	let mut cursor = 0usize;
	for (hunk_index, hunk) in hunks.iter().enumerate() {
		let lines_snapshot: Vec<String> = result.lines().to_vec();
		if let Some(hint) = hunk.old_start_line.or(hunk.new_start_line) {
			if hint < 1 || hint > lines_snapshot.len() + 1 {
				return Err(ApiError::conflict(format!(
					"{path}: hunk {} line hint {hint} is out of range",
					hunk_index + 1
				)));
			}
			cursor = cursor.max(hint - 1);
		}
		if let Some(context) = &hunk.change_context {
			for anchor in context.split('\n') {
				let pattern = [anchor.to_string()];
				let Some(found) = seek_apply_patch_sequence(&lines_snapshot, &pattern, cursor, false)
				else {
					return Err(ApiError::conflict(format!(
						"Failed to find context '{anchor}' in {path}"
					)));
				};
				cursor = found + 1;
			}
		}
		let mut old_sequence: Vec<String> = Vec::new();
		let mut new_pattern: Vec<String> = Vec::new();
		let mut context_pairs: Vec<(usize, usize)> = Vec::new();
		for line in &hunk.lines {
			match line {
				HunkLine::Context(text) => {
					context_pairs.push((old_sequence.len(), new_pattern.len()));
					old_sequence.push(text.clone());
					new_pattern.push(text.clone());
				},
				HunkLine::Remove(text) => old_sequence.push(text.clone()),
				HunkLine::Add(text) => new_pattern.push(text.clone()),
			}
		}
		let (pattern_len, new_len, found) = if old_sequence.is_empty() {
			let found = if hunk.change_context.is_some()
				|| hunk.old_start_line.or(hunk.new_start_line).is_some()
			{
				cursor
			} else {
				lines_snapshot.len()
			};
			(0, new_pattern.len(), found)
		} else {
			let mut pattern_len = old_sequence.len();
			let mut new_len = new_pattern.len();
			let found = match seek_apply_patch_sequence(
				&lines_snapshot,
				&old_sequence,
				cursor,
				hunk.end_of_file,
			) {
				Some(found) => Some(found),
				// A trailing empty pattern line stands for the
				// final newline of the region; file lines carry
				// their terminators separately, so retry without
				// it (upstream codex `compute_replacements`).
				None if old_sequence.last().is_some_and(String::is_empty) => {
					pattern_len -= 1;
					if new_pattern.last().is_some_and(String::is_empty) {
						new_len -= 1;
					}
					seek_apply_patch_sequence(
						&lines_snapshot,
						&old_sequence[..pattern_len],
						cursor,
						hunk.end_of_file,
					)
				},
				None => None,
			};
			let found = found.ok_or_else(|| {
				ApiError::conflict(format!(
					"{path}: hunk {} does not match (expected near: {})",
					hunk_index + 1,
					snippet(old_sequence.first().map_or("", String::as_str))
				))
			})?;
			(pattern_len, new_len, found)
		};
		let actual = &lines_snapshot[found..found + pattern_len];
		let aligned =
			adjust_lines_indentation(&old_sequence[..pattern_len], actual, &new_pattern[..new_len]);
		// Identity split (upstream codex `compute_replacements`):
		// keep context lines untouched, rewriting only the -/+
		// segments between them so their bytes and endings
		// survive verbatim.
		let mut segments: Vec<(usize, usize, usize, usize)> = Vec::new();
		let mut old_start = 0usize;
		let mut new_start = 0usize;
		for &(old_context, new_context) in &context_pairs {
			if old_context >= pattern_len || new_context >= new_len {
				break;
			}
			if old_start != old_context || new_start != new_context {
				segments.push((old_start, old_context - old_start, new_start, new_context - new_start));
			}
			old_start = old_context + 1;
			new_start = new_context + 1;
		}
		if old_start != pattern_len || new_start != new_len {
			segments.push((old_start, pattern_len - old_start, new_start, new_len - new_start));
		}
		for &(old_start, old_len, new_start, new_len) in segments.iter().rev() {
			let replacement = aligned[new_start..new_start + new_len].to_vec();
			result.splice_lines(found + old_start, old_len, replacement);
		}
		cursor = found + new_len;
	}
	Ok(result)
}

/// Prepare every section against the virtual workspace in order.
/// On failure the workspace holds staged changes only; the caller
/// drops it without committing, so no file is touched.
pub(crate) async fn prepare_patch(
	vw: &mut VirtualWorkspace<'_>,
	ops: &[PatchOp],
	cancel: &CancelSignal,
) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
	let mut prepared: Vec<PreparedFile> = Vec::with_capacity(ops.len());
	for (index, op) in ops.iter().enumerate() {
		if crate::ports::is_cancelled(cancel) {
			return Err(PrepareError { index, error: ApiError::cancelled() });
		}
		let staged = prepare_op(vw, op).await;
		match staged {
			Ok(entry) => prepared.push(entry),
			Err(error) => return Err(PrepareError { index, error }),
		}
	}
	Ok(prepared)
}

async fn prepare_op(vw: &mut VirtualWorkspace<'_>, op: &PatchOp) -> Result<PreparedFile> {
	match op {
		PatchOp::Add { path, lines } => {
			let mut content = String::new();
			for line in lines {
				content.push_str(line);
				content.push('\n');
			}
			let decoded = DecodedText::decode(&content).map_err(|error| {
				ApiError::new(error.code, format!("add file {path}: {}", error.message))
			})?;
			let before = vw.after_text(path);
			vw.create(path, decoded).await?;
			let after = vw.after_text(path);
			let warnings = crate::syntax_check::syntax_delta(path, &before, &after);
			Ok(PreparedFile {
				path: path.clone(),
				source_path: path.clone(),
				kind: "add",
				before,
				after,
				new_tag: None,
				warnings,
			})
		},
		PatchOp::Delete { path } => {
			// Deleting needs no whole content: a too-large file
			// stages from its unloaded state and diffs against
			// empty `before` (and cannot be rolled back).
			let _ = vw.probe(path).await?;
			let before = vw.after_text(path);
			vw.delete(path).await?;
			Ok(PreparedFile {
				path: path.clone(),
				source_path: path.clone(),
				kind: "delete",
				before,
				after: String::new(),
				new_tag: None,
				warnings: Vec::new(),
			})
		},
		PatchOp::Update { path, move_to, hunks } => {
			let before_decoded = match vw.probe(path).await? {
				// Refuse before any commit: a truncated read is
				// not the whole file, and rewriting it (in place
				// or at a move destination) would destroy the
				// unread tail.
				Probe::TooLarge { limit } => {
					return Err(invalid(format!(
						"{path}: file is too large to patch ({limit}-byte read cap); refusing to \
						 rewrite a truncated read"
					)));
				},
				Probe::Absent => {
					return Err(ApiError::new(
						crate::domain::ErrorCode::NotFound,
						format!("{path}: file not found"),
					));
				},
				Probe::Present => vw.load(path).await?.clone(),
			};
			let before = before_decoded.encode();
			let after_decoded = apply_hunks(&before_decoded, hunks, path)?;
			let dest = match move_to {
				Some(dest) if dest != path => {
					if vw.exists(dest).await? {
						return Err(ApiError::conflict(format!(
							"move destination already exists: {dest}"
						)));
					}
					vw.create(dest, after_decoded.clone()).await?;
					vw.set_working(path, None)?;
					dest.clone()
				},
				_ => {
					vw.set_working(path, Some(after_decoded.clone()))?;
					path.clone()
				},
			};
			let after = after_decoded.encode();
			let warnings = crate::syntax_check::syntax_delta(&dest, &before, &after);
			Ok(PreparedFile {
				path: dest,
				source_path: path.clone(),
				kind: op.kind(),
				before,
				after,
				new_tag: None,
				warnings,
			})
		},
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use super::{
		super::r#virtual::{VirtualWorkspace, test_support::MemoryWorkspace},
		*,
	};

	fn decoded(text: &str) -> DecodedText {
		DecodedText::decode(text).expect("decode")
	}

	fn hunk(lines: Vec<HunkLine>, end_of_file: bool, change_context: Option<&str>) -> Hunk {
		Hunk {
			lines,
			end_of_file,
			change_context: change_context.map(str::to_string),
			old_start_line: None,
			new_start_line: None,
		}
	}

	#[test]
	fn eof_hunk_prefers_end_of_file_and_sequential_hunks_apply() {
		// Upstream 19.8.14: the EOF marker is a placement
		// preference (seek from the end first), not an
		// assertion — replacing the former strict assertion.
		let text = decoded("a\nb\nc\n");
		let hunks = vec![
			hunk(
				vec![
					HunkLine::Context("a".to_string()),
					HunkLine::Remove("b".to_string()),
					HunkLine::Add("B".to_string()),
				],
				false,
				None,
			),
			hunk(vec![HunkLine::Remove("c".to_string()), HunkLine::Add("C".to_string())], true, None),
		];
		assert_eq!(
			apply_hunks(&text, &hunks, "f.txt")
				.expect("applies")
				.encode(),
			"a\nB\nC\n"
		);
		let prefer_end = vec![hunk(
			vec![HunkLine::Remove("b".to_string()), HunkLine::Add("B".to_string())],
			true,
			None,
		)];
		assert_eq!(
			apply_hunks(&decoded("b\nb\n"), &prefer_end, "f.txt")
				.expect("applies")
				.encode(),
			"b\nB\n"
		);
	}

	#[test]
	fn seek_never_matches_before_cursor() {
		let lines: Vec<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
		let owned = |values: &[&str]| values.iter().map(|s| s.to_string()).collect::<Vec<_>>();
		assert_eq!(seek_apply_patch_sequence(&lines, &owned(&["b"]), 2, false), None);
		assert_eq!(seek_apply_patch_sequence(&lines, &owned(&["b"]), 1, false), Some(1));
		assert_eq!(seek_apply_patch_sequence(&lines, &owned(&["a"]), 1, false), None);
		assert_eq!(seek_apply_patch_sequence(&lines, &owned(&[]), 0, false), None);
		let hunks = vec![
			hunk(vec![HunkLine::Remove("a".to_string()), HunkLine::Add("A".to_string())], false, None),
			hunk(
				vec![HunkLine::Remove("a".to_string()), HunkLine::Add("again".to_string())],
				false,
				None,
			),
		];
		let error = apply_hunks(&decoded("a\nb\n"), &hunks, "f.txt").expect_err("no backward match");
		assert!(error.message.contains("does not match"), "{}", error.message);
	}

	#[test]
	fn crlf_bom_and_mixed_endings_preserved_per_line() {
		let replace_two = vec![hunk(
			vec![
				HunkLine::Context("one".to_string()),
				HunkLine::Remove("two".to_string()),
				HunkLine::Add("TWO".to_string()),
			],
			false,
			None,
		)];
		let crlf_out =
			apply_hunks(&decoded("one\r\ntwo\r\n"), &replace_two, "f.txt").expect("applies");
		assert_eq!(crlf_out.encode(), "one\r\nTWO\r\n");
		let bom_out =
			apply_hunks(&decoded("\u{feff}one\r\ntwo\r\n"), &replace_two, "f.txt").expect("applies");
		assert_eq!(bom_out.encode(), "\u{feff}one\r\nTWO\r\n");
		// Mixed endings stay mixed: the LF line keeps LF.
		let mixed =
			apply_hunks(&decoded("one\r\ntwo\nthree\r\n"), &replace_two, "f.txt").expect("applies");
		assert_eq!(mixed.encode(), "one\r\nTWO\nthree\r\n");
		// Upstream empty-match vectors: a pure insertion
		// appends at EOF (no terminator invented for a new
		// first line; an unterminated tail is terminated).
		let insert = vec![hunk(vec![HunkLine::Add("inserted".to_string())], false, None)];
		let inserted = apply_hunks(&decoded("\u{feff}a\r\n"), &insert, "f.txt").expect("applies");
		assert_eq!(inserted.encode(), "\u{feff}a\r\ninserted\r\n");
		let first = apply_hunks(&decoded(""), &insert, "f.txt").expect("applies");
		// `insert` adds "inserted"; rename expectation via a
		// dedicated first-line hunk below.
		assert_eq!(first.encode(), "inserted");
		let tail = vec![hunk(vec![HunkLine::Add("tail".to_string())], false, None)];
		assert_eq!(
			apply_hunks(&decoded("head"), &tail, "f.txt")
				.expect("applies")
				.encode(),
			"head\ntail"
		);
	}

	#[tokio::test]
	async fn prepare_failure_leaves_every_file_untouched() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("keep.txt", "original\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let cancel = rx.clone();
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		let ops = parse_patch(concat!(
			"*** Begin Patch\n",
			"*** Add File: first.txt\n",
			"+first\n",
			"*** Update File: keep.txt\n",
			"@@\n",
			" not-present\n",
			"*** Delete File: keep.txt\n",
			"*** End Patch",
		))
		.expect("parses");
		let error = prepare_patch(&mut vw, &ops, &cancel)
			.await
			.expect_err("hunk mismatch");
		assert_eq!(error.index, 1);
		// Prepare-all: the staged creation was never committed.
		assert_eq!(workspace.file_text("first.txt"), None);
		assert_eq!(workspace.file_text("keep.txt").as_deref(), Some("original\n"));
	}

	#[test]
	fn nul_in_patch_is_rejected() {
		let error = parse_patch("*** Begin Patch\n*** Add File: a.txt\n+x\0y\n*** End Patch")
			.expect_err("NUL rejected");
		assert!(error.message.contains("NUL"), "{}", error.message);
	}

	#[test]
	fn heredoc_wrapper_and_padded_markers_parse() {
		// Donor `apply_patch.rs` leniencies: heredoc strip and
		// whitespace-padded envelope/section markers.
		let ops =
			parse_patch("<<'EOF'\n  *** Begin Patch\n *** Add File: x.txt\n+y\n*** End Patch\nEOF")
				.expect("parses");
		assert_eq!(ops.len(), 1);
		match &ops[0] {
			PatchOp::Add { path, lines } => {
				assert_eq!(path, "x.txt");
				assert_eq!(lines.iter().map(String::as_str).collect::<Vec<_>>(), ["y"]);
			},
			other => panic!("expected Add, got {other:?}"),
		}
		// Bare heredoc opener form also strips.
		let ops = parse_patch("<<EOF\n*** Begin Patch\n*** Delete File: x.txt\n*** End Patch\nEOF")
			.expect("parses");
		assert_eq!(ops.len(), 1);
	}

	#[test]
	fn parser_captures_hunk_anchor() {
		let ops = parse_patch(
			"*** Begin Patch\n*** Update File: a.py\n@@ def greet():\n-x\n+y\n*** End Patch",
		)
		.expect("parses");
		match &ops[0] {
			PatchOp::Update { hunks, .. } => {
				assert_eq!(hunks[0].change_context.as_deref(), Some("def greet():"));
			},
			other => panic!("expected Update, got {other:?}"),
		}
		let ops = parse_patch("*** Begin Patch\n*** Update File: a.py\n@@\n-x\n+y\n*** End Patch")
			.expect("parses");
		match &ops[0] {
			PatchOp::Update { hunks, .. } => assert_eq!(hunks[0].change_context, None),
			other => panic!("expected Update, got {other:?}"),
		}
	}

	#[test]
	fn materially_unmatched_hunks_are_rejected() {
		// Upstream 19.8.14 (apply_patch_exact vectors): only
		// complete-line normalization passes place a hunk;
		// typos and partial lines never fuzzy-match.
		for (file, pattern) in [
			("const total = price * quantity;\r\n", "const total = price * quentity;"),
			("69 named states\n", "named states"),
			(
				"void configure(int first, int second, int last);\n",
				"void configure(int first, int last);",
			),
		] {
			let hunks = vec![hunk(
				vec![HunkLine::Remove(pattern.to_string()), HunkLine::Add("replaced".to_string())],
				false,
				None,
			)];
			let error =
				apply_hunks(&decoded(file), &hunks, "f.txt").expect_err("materially unmatched");
			assert!(error.message.contains("does not match"), "{}", error.message);
		}
	}

	#[test]
	fn identical_lines_place_sequentially_first_match() {
		// Upstream vector: two identical lines, two hunks —
		// first match at/after the cursor wins each time.
		let hunks = vec![
			hunk(
				vec![HunkLine::Remove("old".to_string()), HunkLine::Add("first".to_string())],
				false,
				None,
			),
			hunk(
				vec![HunkLine::Remove("old".to_string()), HunkLine::Add("second".to_string())],
				false,
				None,
			),
		];
		assert_eq!(
			apply_hunks(&decoded("old\nold\n"), &hunks, "f.txt")
				.expect("applies")
				.encode(),
			"first\nsecond\n"
		);
	}

	#[test]
	fn anchor_seeks_from_named_context_line() {
		// Without the anchor the first `x = 1;` would match; the
		// donor change-context seeks from `fn b() {` instead.
		let hunks = vec![hunk(
			vec![HunkLine::Remove("x = 1;".to_string()), HunkLine::Add("x = 2;".to_string())],
			false,
			Some("fn b() {"),
		)];
		let out = apply_hunks(&decoded("fn a() {\nx = 1;\nfn b() {\nx = 1;\n"), &hunks, "f.txt")
			.expect("anchored applies");
		assert_eq!(out.encode(), "fn a() {\nx = 1;\nfn b() {\nx = 2;\n");
	}

	#[tokio::test]
	async fn move_destination_refusal_and_delete_only_named() {
		// Donor vectors `apply_patch_create_and_move_refuse_`
		// `existing_destinations` (move half; the Add half is
		// covered in the apply_patch tool tests) and
		// `apply_patch_delete_removes_only_named_file`, adapted
		// to prepare/commit staging: a prepare failure commits
		// nothing.
		let workspace = Arc::new(MemoryWorkspace::new(&[
			("source.txt", "source\n"),
			("exists.txt", "existing\n"),
			("keep.txt", "stay\n"),
		]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let cancel = rx.clone();
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let ops = parse_patch(
			"*** Begin Patch\n*** Update File: source.txt\n*** Move to: \
			 exists.txt\n@@\n-source\n+moved\n*** End Patch",
		)
		.expect("parses");
		let error = prepare_patch(&mut vw, &ops, &cancel)
			.await
			.expect_err("move destination refusal");
		assert!(
			error.error.message.contains("destination already exists"),
			"{}",
			error.error.message
		);
		assert_eq!(workspace.file_text("source.txt").as_deref(), Some("source\n"));
		assert_eq!(workspace.file_text("exists.txt").as_deref(), Some("existing\n"));
		drop(vw);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		let ops = parse_patch("*** Begin Patch\n*** Delete File: source.txt\n*** End Patch")
			.expect("parses");
		let _prepared = prepare_patch(&mut vw, &ops, &cancel)
			.await
			.expect("delete prepares");
		vw.commit().await.expect("delete commits");
		assert_eq!(workspace.file_text("source.txt"), None);
		assert_eq!(workspace.file_text("exists.txt").as_deref(), Some("existing\n"));
		assert_eq!(workspace.file_text("keep.txt").as_deref(), Some("stay\n"));
	}

	#[test]
	fn unknown_section_header_is_rejected() {
		// Regression: an unrecognized `***` header must error,
		// never spin without advancing.
		let error = parse_patch("*** Begin Patch\n*** Frobnicate File: a.txt\n*** End Patch")
			.expect_err("unknown header rejected");
		assert!(error.message.contains("unrecognized patch header"), "{}", error.message);
	}

	#[test]
	fn marker_prefixed_context_lines_parse_literally() {
		// Inside a hunk body, `***` detection is whitespace-
		// sensitive: a context line whose content starts with
		// `*** ` (encoded `" *** ..."`) is literal content.
		for (line, content) in
			[(" *** not a header", "*** not a header"), (" *** End of File", "*** End of File")]
		{
			let patch = format!(
				"*** Begin Patch\n*** Update File: f.txt\n@@\n{line}\n-old\n+new\n*** End Patch"
			);
			let ops = parse_patch(&patch).expect("parses");
			match &ops[0] {
				PatchOp::Update { hunks, .. } => {
					assert_eq!(hunks[0].lines[0], HunkLine::Context(content.to_string()));
					assert!(!hunks[0].end_of_file);
				},
				other => panic!("expected Update, got {other:?}"),
			}
			let text = decoded(&format!("{content}\nold\n"));
			match &ops[0] {
				PatchOp::Update { hunks, .. } => {
					let out = apply_hunks(&text, hunks, "f.txt").expect("applies");
					assert_eq!(out.encode(), format!("{content}\nnew\n"));
				},
				_ => unreachable!(),
			}
		}
	}

	#[test]
	fn fuzzy_hunk_applies_uniform_indent_delta_to_added_lines() {
		// Review regression: the pattern is unindented, the file
		// line is indented; the added line must take the delta.
		let hunks = vec![hunk(
			vec![HunkLine::Remove("return 1".to_string()), HunkLine::Add("return 2".to_string())],
			false,
			None,
		)];
		let out =
			apply_hunks(&decoded("def f():\n    return 1\n"), &hunks, "f.txt").expect("applies");
		assert_eq!(out.encode(), "def f():\n    return 2\n");
	}

	#[test]
	fn context_lines_keep_original_bytes_and_endings() {
		// Identity split: context lines stay verbatim (indent,
		// trailing whitespace, EOL) even when the hunk matched
		// through a trim rank and the replaced line changed.
		let text = decoded("  alpha \r\n  beta\n  gamma\t\r\n");
		let hunks = vec![hunk(
			vec![
				HunkLine::Context("  alpha".to_string()),
				HunkLine::Remove("  beta".to_string()),
				HunkLine::Add("  beta2".to_string()),
				HunkLine::Context("  gamma".to_string()),
			],
			false,
			None,
		)];
		let out = apply_hunks(&text, &hunks, "f.txt").expect("applies");
		assert_eq!(out.encode(), "  alpha \r\n  beta2\n  gamma\t\r\n");
	}

	#[test]
	fn context_line_ending_survives_insertion_before_it() {
		let text = decoded("a\r\nb\nc\r\n");
		let hunks = vec![hunk(
			vec![
				HunkLine::Context("a".to_string()),
				HunkLine::Add("z".to_string()),
				HunkLine::Context("b".to_string()),
				HunkLine::Context("c".to_string()),
			],
			false,
			None,
		)];
		let out = apply_hunks(&text, &hunks, "f.txt").expect("applies");
		assert_eq!(out.encode(), "a\r\nz\nb\nc\r\n");
	}

	#[test]
	fn trailing_empty_pattern_line_retries_at_eof() {
		let ops = parse_patch(concat!(
			"*** Begin Patch\n",
			"*** Update File: f.txt\n",
			"@@\n",
			" keep\n",
			"-old\n",
			"+new\n",
			" \n",
			"*** End Patch",
		))
		.expect("parses");
		let PatchOp::Update { hunks, .. } = &ops[0] else {
			panic!("expected Update");
		};
		let out = apply_hunks(&decoded("keep\nold\n"), hunks, "f.txt").expect("retries at EOF");
		assert_eq!(out.encode(), "keep\nnew\n");
		let trailing_removed = vec![hunk(
			vec![
				HunkLine::Remove("old".to_string()),
				HunkLine::Remove(String::new()),
				HunkLine::Add("new".to_string()),
			],
			false,
			None,
		)];
		let out = apply_hunks(&decoded("old\n"), &trailing_removed, "f.txt")
			.expect("retries without trailing empty remove");
		assert_eq!(out.encode(), "new\n");
	}

	#[test]
	fn unified_range_and_line_hints_parse() {
		let ops = parse_patch(
			"*** Begin Patch\n*** Update File: a.txt\n@@ -2,1 +2,1 @@ my ctx\n-old\n+new\n*** End \
			 Patch",
		)
		.expect("parses");
		match &ops[0] {
			PatchOp::Update { hunks, .. } => {
				assert_eq!(hunks[0].old_start_line, Some(2));
				assert_eq!(hunks[0].new_start_line, Some(2));
				assert_eq!(hunks[0].change_context.as_deref(), Some("my ctx"));
				let out = apply_hunks(&decoded("x\nmy ctx\nold\n"), hunks, "a.txt").expect("applies");
				assert_eq!(out.encode(), "x\nmy ctx\nnew\n");
			},
			other => panic!("expected Update, got {other:?}"),
		}
		for (header, hint) in [("@@ line 2", 2), ("@@ lines 2-3 @@", 2), ("@@ top of file", 1)] {
			let ops = parse_patch(&format!(
				"*** Begin Patch\n*** Update File: a.txt\n{header}\n-old\n+new\n*** End Patch"
			))
			.expect("parses");
			match &ops[0] {
				PatchOp::Update { hunks, .. } => {
					assert_eq!(hunks[0].old_start_line, Some(hint), "{header}");
				},
				other => panic!("expected Update, got {other:?}"),
			}
		}
	}

	#[test]
	fn headerless_body_leading_header_and_diff_like_content() {
		// Upstream apply_patch_exact vectors (subset).
		fn apply_body(body: &str, file: &str) -> String {
			let ops = parse_patch(&format!(
				"*** Begin Patch\n*** Update File: fixture.txt\n{body}\n*** End Patch"
			))
			.expect("parses");
			match &ops[0] {
				PatchOp::Update { hunks, .. } => apply_hunks(&decoded(file), hunks, "fixture.txt")
					.expect("applies")
					.encode(),
				other => panic!("expected Update, got {other:?}"),
			}
		}
		for body in [
			"--- a/fixture.txt\n+++ b/fixture.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO",
			"diff --git a/fixture.txt b/fixture.txt\nindex 1234567..89abcde\n--- a/fixture.txt\n+++ \
			 b/fixture.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO",
			"--- a/fixture.txt\n@@\n one\n-two\n+TWO",
			" one\n-two\n+TWO",
		] {
			assert_eq!(apply_body(body, "one\ntwo\n"), "one\nTWO\n", "{body:?}");
		}
		assert_eq!(
			apply_body(
				"@@\n SELECT 1;\n--- old comment\n+-- new comment\n SELECT 2;",
				"SELECT 1;\n-- old comment\nSELECT 2;\n"
			),
			"SELECT 1;\n-- new comment\nSELECT 2;\n"
		);
	}

	#[test]
	fn complete_line_normalization_passes_place() {
		// Trailing-whitespace (trim-end) and unicode passes.
		let hunks = vec![hunk(
			vec![HunkLine::Remove("old".to_string()), HunkLine::Add("new".to_string())],
			false,
			None,
		)];
		assert_eq!(
			apply_hunks(&decoded("old  \n"), &hunks, "f.txt")
				.expect("applies")
				.encode(),
			"new\n"
		);
		let hunks = vec![hunk(
			vec![
				HunkLine::Remove("hello - world".to_string()),
				HunkLine::Add("hello - there".to_string()),
			],
			false,
			None,
		)];
		assert_eq!(
			apply_hunks(&decoded("hello \u{2013} world\n"), &hunks, "f.txt")
				.expect("applies")
				.encode(),
			"hello - there\n"
		);
	}

	#[test]
	fn nested_context_headers_fold_into_one_hunk() {
		let ops = parse_patch(
			"*** Begin Patch\n*** Update File: a.txt\n@@\n@@ def f():\n-old\n+new\n*** End Patch",
		)
		.expect("parses");
		match &ops[0] {
			PatchOp::Update { hunks, .. } => {
				assert_eq!(hunks.len(), 1);
				assert_eq!(hunks[0].change_context.as_deref(), Some("def f():"));
				let out = apply_hunks(&decoded("def f():\nold\n"), hunks, "a.txt").expect("applies");
				assert_eq!(out.encode(), "def f():\nnew\n");
			},
			other => panic!("expected Update, got {other:?}"),
		}
	}

	#[test]
	fn nested_header_in_path_is_stripped() {
		let ops = parse_patch(
			"*** Begin Patch\n*** Add File: *** Update File: nested.txt\n+body\n*** End Patch",
		)
		.expect("parses");
		match &ops[0] {
			PatchOp::Add { path, .. } => assert_eq!(path, "nested.txt"),
			other => panic!("expected Add, got {other:?}"),
		}
	}
}
