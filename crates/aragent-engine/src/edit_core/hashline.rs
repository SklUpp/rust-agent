//! Hashline v1 (edit-modes-design §6, decision D1 = OMP-compatible xxh32):
//! anchored sections `[PATH#TAG]` carrying `PUT` / `CUT` / `REM`
//! / `MV` ops in original-file coordinates.
//!
//! Grammar (strict; line numbers are 1-based originals):
//!
//! ```text
//! [PATH#TAG]
//! PUT N.=M:        replace lines N..=M with the `+TEXT` body rows
//! PUT <N:          insert the body rows before line N (N = len+1 appends)
//! PUT >N:          insert the body rows after line N (N = 0 prepends)
//! PUT >$:          insert the body rows at end of file
//! CUT N.=M         delete lines N..=M (no colon, no body)
//! REM              delete the whole file; must be the section's only op
//! MV DEST          move the (possibly line-edited) file to DEST
//! +TEXT            body row of the preceding PUT (content after `+`)
//! ```
//!
//! Deferred beyond v1 and rejected here: block anchors
//! (`N*` / `>N*`), `@name` clipboard registers, recovery remap,
//! and boundary repair. The tag must match the live staged text
//! exactly (strict reject with expected/actual, no remap).
//! Ranges must be disjoint, inserts must not land strictly
//! inside a replaced/cut range, and a section whose result is
//! identical to its input (and is not a move) is a no-op error.

use super::{PrepareError, PreparedFile, text::DecodedText, r#virtual::VirtualWorkspace};
use crate::domain::{ApiError, ErrorCode, Result};

fn invalid(message: impl Into<String>) -> ApiError {
	ApiError::invalid_request(message)
}

/// One parsed hashline section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HashlineSection {
	pub path: String,
	pub tag:  String,
	pub ops:  Vec<HashlineOp>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HashlineOp {
	Replace { start: usize, end: usize, body: Vec<String> },
	Cut { start: usize, end: usize },
	InsertBefore { line: usize, body: Vec<String> },
	InsertAfter { line: usize, body: Vec<String> },
	InsertEof { body: Vec<String> },
	Rem,
	Move(String),
}

/// Parse a `[PATH#TAG]` header line (already trimmed). Returns
/// `(path, uppercase_tag)` when the tag is exactly 4 hex digits.
#[must_use]
pub(crate) fn parse_section_header(line: &str) -> Option<(String, String)> {
	let inner = line.strip_prefix('[')?.strip_suffix(']')?;
	// Same shape as the read/UI snapshot header regex
	// `^\[([^#\]]+)#([^\]]+)\]\s*$`: the path itself carries no
	// `#` or `]`, and the tag is the 4-hex group after the
	// first `#`.
	let (path, tag) = inner.split_once('#')?;
	if path.is_empty() || path.contains('[') || path.contains(']') {
		return None;
	}
	if tag.len() != 4 || !tag.bytes().all(|byte| byte.is_ascii_hexdigit()) {
		return None;
	}
	Some((path.to_string(), tag.to_ascii_uppercase()))
}

/// Whether `line` is a `[PATH#TAG]` display header.
#[must_use]
pub(crate) fn is_display_header(line: &str) -> bool {
	parse_section_header(line.trim()).is_some()
}

fn parse_range(text: &str, line: &str) -> Result<(usize, usize)> {
	let (start_text, end_text) = text
		.split_once(".=")
		.ok_or_else(|| invalid(format!("expected N.=M range, got: {line}")))?;
	let start: usize = start_text
		.trim()
		.parse()
		.map_err(|_| invalid(format!("invalid range start in: {line}")))?;
	let end: usize = end_text
		.trim()
		.parse()
		.map_err(|_| invalid(format!("invalid range end in: {line}")))?;
	if start == 0 || end < start {
		return Err(invalid(format!("invalid range {start}.={end} in: {line}")));
	}
	Ok((start, end))
}

fn header_line_number(text: &str) -> Result<usize> {
	text
		.trim()
		.parse::<usize>()
		.map_err(|_| invalid(format!("invalid line number: {text}")))
}

/// Parse a whole hashline payload into sections (syntax only;
/// range/tag validation happens at prepare time against the
/// live file).
pub(crate) fn parse_hashline(input: &str) -> Result<Vec<HashlineSection>> {
	if input.contains('\0') {
		return Err(invalid("hashline input contains a NUL byte; only text can be edited"));
	}
	let lines: Vec<&str> = input.lines().collect();
	let mut sections: Vec<HashlineSection> = Vec::new();
	let mut index = 0usize;
	while index < lines.len() {
		let line = lines[index].trim();
		if line.is_empty() {
			index += 1;
			continue;
		}
		let Some((path, tag)) = parse_section_header(line) else {
			return Err(invalid(format!(
				"expected a [PATH#TAG] section header, got: {}",
				line.chars().take(80).collect::<String>()
			)));
		};
		index += 1;
		let mut ops: Vec<HashlineOp> = Vec::new();
		while index < lines.len() {
			let raw = lines[index];
			let trimmed = raw.trim();
			if trimmed.is_empty() {
				index += 1;
				continue;
			}
			if parse_section_header(trimmed).is_some() {
				break;
			}
			// PUT with a `+TEXT` body.
			if let Some(rest) = trimmed.strip_prefix("PUT ") {
				let rest = rest.trim();
				if rest.contains('@') || rest.contains('*') {
					return Err(invalid(format!(
						"unsupported PUT form (registers/block anchors are not in hashline v1): \
						 {trimmed}"
					)));
				}
				let Some(locator) = rest.strip_suffix(':') else {
					return Err(invalid(format!(
						"PUT with body rows requires a trailing ':' (hashline v1): {trimmed}"
					)));
				};
				index += 1;
				let mut body: Vec<String> = Vec::new();
				while index < lines.len() && lines[index].starts_with('+') {
					body.push(lines[index][1..].to_string());
					index += 1;
				}
				if body.is_empty() {
					return Err(invalid(format!("PUT {locator}: needs at least one +TEXT body row")));
				}
				if locator
					.chars()
					.next()
					.is_some_and(|character| character.is_ascii_digit())
				{
					let (start, end) = parse_range(locator, trimmed)?;
					ops.push(HashlineOp::Replace { start, end, body });
				} else if let Some(line_text) = locator.strip_prefix('<') {
					let line = header_line_number(line_text)?;
					if line == 0 {
						return Err(invalid(format!(
							"PUT <0: has no line 0 to insert before: {trimmed}"
						)));
					}
					ops.push(HashlineOp::InsertBefore { line, body });
				} else if locator == ">$" {
					ops.push(HashlineOp::InsertEof { body });
				} else if let Some(line_text) = locator.strip_prefix('>') {
					let line = header_line_number(line_text)?;
					ops.push(HashlineOp::InsertAfter { line, body });
				} else {
					return Err(invalid(format!("unrecognized PUT locator: {trimmed}")));
				}
				continue;
			}
			if let Some(rest) = trimmed.strip_prefix("CUT ") {
				let rest = rest.trim();
				if rest.contains('@') || rest.contains('*') {
					return Err(invalid(format!(
						"unsupported CUT form (registers/block anchors are not in hashline v1): \
						 {trimmed}"
					)));
				}
				if rest.ends_with(':') {
					return Err(invalid(format!("CUT takes no trailing ':': {trimmed}")));
				}
				let (start, end) = parse_range(rest, trimmed)?;
				ops.push(HashlineOp::Cut { start, end });
				index += 1;
				continue;
			}
			if trimmed == "REM" {
				ops.push(HashlineOp::Rem);
				index += 1;
				continue;
			}
			if let Some(dest) = trimmed.strip_prefix("MV ") {
				let dest = dest.trim();
				if dest.is_empty() {
					return Err(invalid("MV requires a destination path"));
				}
				ops.push(HashlineOp::Move(dest.to_string()));
				index += 1;
				continue;
			}
			if raw.starts_with('+') {
				return Err(invalid(format!(
					"body row without a PUT header (hashline v1 bodies must follow a PUT op): {}",
					trimmed.chars().take(80).collect::<String>()
				)));
			}
			return Err(invalid(format!(
				"unrecognized hashline line: {}",
				trimmed.chars().take(80).collect::<String>()
			)));
		}
		validate_section_ops(&path, &ops)?;
		sections.push(HashlineSection { path, tag, ops });
	}
	if sections.is_empty() {
		return Err(invalid("hashline input contains no [PATH#TAG] sections"));
	}
	Ok(sections)
}

fn validate_section_ops(path: &str, ops: &[HashlineOp]) -> Result<()> {
	let rem_count = ops
		.iter()
		.filter(|op| matches!(op, HashlineOp::Rem))
		.count();
	let move_count = ops
		.iter()
		.filter(|op| matches!(op, HashlineOp::Move(_)))
		.count();
	if rem_count > 0 && ops.len() > 1 {
		return Err(invalid(format!(
			"{path}: REM deletes the whole file and cannot be combined with other ops"
		)));
	}
	if move_count > 1 {
		return Err(invalid(format!("{path}: only one MV op is allowed per section")));
	}
	if ops.is_empty() {
		return Err(invalid(format!("{path}: empty section (no ops)")));
	}
	Ok(())
}

/// Apply one section's ops to `before` in original coordinates.
/// Range, overlap, and no-op validation live here (they need the
/// live line count).
fn apply_section_ops(
	before: &DecodedText,
	section: &HashlineSection,
) -> Result<(DecodedText, Option<String>)> {
	let path = &section.path;
	if section.ops.iter().any(|op| matches!(op, HashlineOp::Rem)) {
		return Ok((DecodedText::decode("").expect("empty decodes"), None));
	}
	let line_count = before.lines().len();
	let move_dest = section.ops.iter().find_map(|op| match op {
		HashlineOp::Move(dest) => Some(dest.clone()),
		_ => None,
	});
	// Collect splices: (start_index, application_priority, payload_order,
	// delete_count, body) Application runs in descending start order; at equal
	// starts, range ops run before inserts at the same gap so the insert
	// lands before the replacement block, and later payload
	// inserts at one gap run first so payload order is preserved.
	struct Splice {
		start:    usize,
		priority: u8,
		order:    usize,
		delete:   usize,
		body:     Vec<String>,
	}
	let mut ranges: Vec<(usize, usize)> = Vec::new();
	let mut splices: Vec<Splice> = Vec::new();
	for (order, op) in section.ops.iter().enumerate() {
		match op {
			HashlineOp::Rem | HashlineOp::Move(_) => {},
			HashlineOp::Replace { start, end, body } => {
				if *end > line_count {
					return Err(invalid(format!(
						"{path}: PUT {start}.={end}: range out of bounds (file has {line_count} lines)"
					)));
				}
				ranges.push((*start, *end));
				splices.push(Splice {
					start: start - 1,
					priority: 0,
					order,
					delete: end - start + 1,
					body: body.clone(),
				});
			},
			HashlineOp::Cut { start, end } => {
				if *end > line_count {
					return Err(invalid(format!(
						"{path}: CUT {start}.={end}: range out of bounds (file has {line_count} lines)"
					)));
				}
				ranges.push((*start, *end));
				splices.push(Splice {
					start: start - 1,
					priority: 0,
					order,
					delete: end - start + 1,
					body: Vec::new(),
				});
			},
			HashlineOp::InsertBefore { line, body } => {
				if *line > line_count + 1 {
					return Err(invalid(format!(
						"{path}: PUT <{line}: insert-before line out of bounds (file has {line_count} \
						 lines)"
					)));
				}
				splices.push(Splice {
					start: line - 1,
					priority: 1,
					order,
					delete: 0,
					body: body.clone(),
				});
			},
			HashlineOp::InsertAfter { line, body } => {
				if *line > line_count {
					return Err(invalid(format!(
						"{path}: PUT >{line}: insert-after line out of bounds (file has {line_count} \
						 lines)"
					)));
				}
				splices.push(Splice {
					start: *line,
					priority: 1,
					order,
					delete: 0,
					body: body.clone(),
				});
			},
			HashlineOp::InsertEof { body } => {
				splices.push(Splice {
					start: line_count,
					priority: 1,
					order,
					delete: 0,
					body: body.clone(),
				});
			},
		}
	}
	// Ranges must be disjoint and inserts must not land strictly
	// inside a range (gap g is inside range s..=e when s <= g < e).
	let mut sorted_ranges = ranges.clone();
	sorted_ranges.sort_unstable();
	for window in sorted_ranges.windows(2) {
		if window[1].0 <= window[0].1 {
			return Err(invalid(format!(
				"{path}: overlapping PUT/CUT ranges {}..={} and {}..={}",
				window[0].0, window[0].1, window[1].0, window[1].1
			)));
		}
	}
	for splice in &splices {
		if splice.delete == 0 {
			let gap = splice.start;
			for &(range_start, range_end) in &ranges {
				if gap >= range_start && gap < range_end {
					return Err(invalid(format!(
						"{path}: insert at gap {gap} lands inside range {range_start}.={range_end}"
					)));
				}
			}
		}
	}
	splices.sort_by(|left, right| {
		right
			.start
			.cmp(&left.start)
			.then_with(|| left.priority.cmp(&right.priority))
			.then_with(|| right.order.cmp(&left.order))
	});
	let mut result = before.clone();
	for splice in &splices {
		result.splice_lines(splice.start, splice.delete, splice.body.clone());
	}
	if move_dest.is_none() && result.encode() == before.encode() {
		return Err(invalid(format!(
			"{path}: hashline section is a no-op; refusing to report success without changes"
		)));
	}
	Ok((result, move_dest))
}

/// Prepare parsed sections against the virtual workspace in
/// order. Each section's tag is verified against the currently
/// staged text (strict reject on mismatch). `enforce_seen_lines`
/// fails closed with an explicit unavailable error until the
/// PR 2.5 snapshot store lands.
pub(crate) async fn prepare_hashline_sections(
	vw: &mut VirtualWorkspace<'_>,
	sections: &[HashlineSection],
	enforce_seen_lines: bool,
) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
	if enforce_seen_lines {
		return Err(PrepareError {
			index: 0,
			error: ApiError::new(
				ErrorCode::Unavailable,
				"hashline enforce_seen_lines is not available until the snapshot store lands (PR \
				 2.5); refusing to edit without seen-line provenance",
			),
		});
	}
	let mut prepared: Vec<PreparedFile> = Vec::with_capacity(sections.len());
	for (index, section) in sections.iter().enumerate() {
		let staged = prepare_section(vw, section).await;
		match staged {
			Ok(entry) => prepared.push(entry),
			Err(error) => return Err(PrepareError { index, error }),
		}
	}
	Ok(prepared)
}

/// Parse then prepare a whole hashline payload.
pub(crate) async fn prepare_hashline(
	vw: &mut VirtualWorkspace<'_>,
	input: &str,
	enforce_seen_lines: bool,
) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
	let sections = parse_hashline(input).map_err(|error| PrepareError { index: 0, error })?;
	prepare_hashline_sections(vw, &sections, enforce_seen_lines).await
}

async fn prepare_section(
	vw: &mut VirtualWorkspace<'_>,
	section: &HashlineSection,
) -> Result<PreparedFile> {
	let path = &section.path;
	let before_decoded = vw.load(path).await?.clone();
	let actual_tag = before_decoded.content_tag();
	if actual_tag != section.tag {
		return Err(ApiError::conflict(format!(
			"{path}: stale hashline tag: expected {}, actual {}; re-read the file and retry with the \
			 current [{}#{}] header",
			section.tag, actual_tag, path, actual_tag
		)));
	}
	let before = before_decoded.encode();
	let (result, move_dest) = apply_section_ops(&before_decoded, section)?;
	let is_rem = section.ops.iter().any(|op| matches!(op, HashlineOp::Rem));
	if is_rem {
		vw.set_working(path, None)?;
		return Ok(PreparedFile {
			path: path.clone(),
			source_path: path.clone(),
			kind: "delete",
			before,
			after: String::new(),
			new_tag: None,
		});
	}
	let new_tag = result.content_tag();
	match move_dest {
		Some(dest) => {
			if dest != *path && vw.exists(&dest).await? {
				return Err(ApiError::conflict(format!("move destination already exists: {dest}")));
			}
			if dest != *path {
				vw.create(&dest, result.clone()).await?;
				vw.set_working(path, None)?;
			} else {
				vw.set_working(path, Some(result.clone()))?;
			}
			Ok(PreparedFile {
				path: dest,
				source_path: path.clone(),
				kind: "move",
				before,
				after: result.encode(),
				new_tag: Some(new_tag),
			})
		},
		None => {
			vw.set_working(path, Some(result.clone()))?;
			Ok(PreparedFile {
				path: path.clone(),
				source_path: path.clone(),
				kind: "hashline",
				before,
				after: result.encode(),
				new_tag: Some(new_tag),
			})
		},
	}
}

/// Strip one leading read-display prefix from `line`:
/// optional `>>>`/`>>`, optional `+`/`*`/`-`, digits, then
/// `:` or `|`. Mirrors the legacy hashline donor parser.
#[must_use]
pub(crate) fn strip_one_leading_prefix(line: &str) -> Option<&str> {
	let bytes = line.as_bytes();
	let end = bytes.len();
	let skip_ws = |from: usize| {
		let mut index = from;
		while index < end && matches!(bytes[index], b' ' | b'\t') {
			index += 1;
		}
		index
	};
	let mut index = skip_ws(0);
	if line
		.get(index..)
		.is_some_and(|rest| rest.starts_with(">>>"))
	{
		index += 3;
	} else if line.get(index..).is_some_and(|rest| rest.starts_with(">>")) {
		index += 2;
	}
	index = skip_ws(index);
	if index < end && matches!(bytes[index], b'+' | b'*' | b'-') {
		index = skip_ws(index + 1);
	}
	let digits_start = index;
	while index < end && bytes[index].is_ascii_digit() {
		index += 1;
	}
	if index == digits_start {
		return None;
	}
	if index < end && matches!(bytes[index], b':' | b'|') {
		Some(&line[index + 1..])
	} else {
		None
	}
}

fn strip_all_leading_prefixes(mut line: &str) -> &str {
	while let Some(stripped) = strip_one_leading_prefix(line) {
		line = stripped;
	}
	line
}

/// Strict uniform pass: every non-empty, non-header line must
/// carry a display prefix, or the whole attempt fails.
fn strip_uniform_display_prefixes(lines: &[&str]) -> Option<String> {
	let mut non_empty = 0usize;
	let mut headers = 0usize;
	let mut prefixed = 0usize;
	for line in lines {
		if line.is_empty() {
			continue;
		}
		if is_display_header(line.trim()) {
			non_empty += 1;
			headers += 1;
			continue;
		}
		non_empty += 1;
		if strip_one_leading_prefix(line).is_some() {
			prefixed += 1;
		}
	}
	let content_lines = non_empty - headers;
	if content_lines == 0 || prefixed != content_lines {
		return None;
	}
	Some(
		lines
			.iter()
			.filter(|line| !is_display_header(line.trim()))
			.map(|line| {
				if line.is_empty() {
					String::new()
				} else {
					strip_all_leading_prefixes(line).to_string()
				}
			})
			.collect::<Vec<_>>()
			.join("\n"),
	)
}

/// Strip `[PATH#TAG]` display headers and uniform read
/// line-number prefixes a model copied into a write body.
/// Returns `(content, stripped?)`; non-uniform content is
/// returned untouched with `false`.
#[must_use]
pub(crate) fn strip_hashline_prefixes(content: &str) -> (String, bool) {
	let lines: Vec<&str> = content.split('\n').collect();
	if let Some(cleaned) = strip_uniform_display_prefixes(&lines) {
		return (cleaned, true);
	}
	let Some(header_index) = lines.iter().position(|line| !line.trim().is_empty()) else {
		return (content.to_string(), false);
	};
	if !is_display_header(lines[header_index].trim()) {
		return (content.to_string(), false);
	}
	let without_header: Vec<&str> = lines
		.iter()
		.enumerate()
		.filter(|(index, _)| *index != header_index)
		.map(|(_, line)| *line)
		.collect();
	match strip_uniform_display_prefixes(&without_header) {
		Some(cleaned) => (cleaned, true),
		None => (content.to_string(), false),
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use super::{
		super::r#virtual::{VirtualWorkspace, test_support::MemoryWorkspace},
		*,
	};

	fn tag_of(text: &str) -> String {
		DecodedText::decode(text).expect("decode").content_tag()
	}

	fn applied(text: &str, payload_ops: &str) -> String {
		let before = DecodedText::decode(text).expect("decode");
		let section = HashlineSection {
			path: "f.txt".to_string(),
			tag:  before.content_tag(),
			ops:  parse_hashline(&format!("[f.txt#{}]\n{payload_ops}", before.content_tag()))
				.expect("parses")[0]
				.ops
				.clone(),
		};
		apply_section_ops(&before, &section)
			.expect("applies")
			.0
			.encode()
	}

	#[test]
	fn put_replace_cut_and_gap_inserts_in_original_coordinates() {
		let text = "one\ntwo\nthree\nfour\n";
		assert_eq!(applied(text, "PUT 2.=3:\n+TWO\n+THREE\n"), "one\nTWO\nTHREE\nfour\n");
		assert_eq!(applied(text, "CUT 2.=3"), "one\nfour\n");
		assert_eq!(applied(text, "PUT <2:\n+inserted\n"), "one\ninserted\ntwo\nthree\nfour\n");
		assert_eq!(applied(text, "PUT >2:\n+inserted\n"), "one\ntwo\ninserted\nthree\nfour\n");
		assert_eq!(applied(text, "PUT >$:\n+inserted\n"), "one\ntwo\nthree\nfour\ninserted\n");
		assert_eq!(applied(text, "PUT >0:\n+inserted\n"), "inserted\none\ntwo\nthree\nfour\n");
		// Combined ops still address original lines.
		assert_eq!(
			applied(text, "PUT 1.=1:\n+ONE\nCUT 3.=3\nPUT >4:\n+five\n"),
			"ONE\ntwo\nfour\nfive\n"
		);
	}

	#[test]
	fn rem_and_mv_sections() {
		let text = "one\ntwo\n";
		assert_eq!(applied(text, "REM"), "");
		let (moved, dest) = {
			let before = DecodedText::decode(text).expect("d");
			let section =
				parse_hashline(&format!("[f.txt#{}]\nPUT 2.=2:\n+2\nMV g.txt", tag_of(text)))
					.expect("parses")
					.into_iter()
					.next()
					.expect("section");
			apply_section_ops(&before, &section).expect("applies")
		};
		assert_eq!(moved.encode(), "one\n2\n");
		assert_eq!(dest.as_deref(), Some("g.txt"));
	}

	#[test]
	fn validation_rejects_rem_plus_ops_noop_overlap_and_oob() {
		let text = "one\ntwo\nthree\n";
		for ops in [
			"REM\nCUT 1.=1",
			"PUT 1.=1:\n+one",                // identical replacement: no-op
			"PUT 1.=2:\n+x\nCUT 2.=2",        // overlapping ranges
			"PUT 1.=2:\n+x\nPUT >1:\n+inner", // insert inside range
			"PUT 9.=9:\n+x",                  // out of bounds
			"CUT 2.=1",                       // reversed range (parse-level)
		] {
			let before = DecodedText::decode(text).expect("d");
			let parsed = parse_hashline(&format!("[f.txt#{}]\n{ops}", tag_of(text)));
			let outcome =
				parsed.and_then(|sections| apply_section_ops(&before, &sections[0]).map(|_| ()));
			assert!(outcome.is_err(), "ops {ops:?} must fail");
		}
	}

	#[test]
	fn parse_rejects_registers_block_anchors_and_bare_bodies() {
		let tag = tag_of("x\n");
		for payload in [
			format!("[f.txt#{tag}]\nPUT 1*=2:\n+x"),
			format!("[f.txt#{tag}]\nPUT >1 @name"),
			format!("[f.txt#{tag}]\n+bare body"),
			format!("[f.txt]\nPUT 1.=1:\n+x"),
			format!("[f.txt#{tag}]\nPUT 1.=1\n+x"),
			format!("[f.txt#{tag}]\nCUT 1.=1:"),
		] {
			assert!(parse_hashline(&payload).is_err(), "payload {payload:?} must fail");
		}
	}

	#[tokio::test]
	async fn stale_tag_is_strict_reject_with_expected_actual_and_hint() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", "one\ntwo\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		let payload = "[f.txt#0000]\nPUT 1.=1:\n+ONE\n";
		let error = prepare_hashline(&mut vw, payload, false)
			.await
			.expect_err("stale tag");
		assert_eq!(error.error.code, ErrorCode::Conflict);
		assert!(error.error.message.contains("expected 0000"), "{}", error.error.message);
		assert!(
			error
				.error
				.message
				.contains(&format!("actual {}", tag_of("one\ntwo\n"))),
			"{}",
			error.error.message
		);
		assert!(error.error.message.contains("re-read"), "{}", error.error.message);
		assert_eq!(workspace.file_text("f.txt").as_deref(), Some("one\ntwo\n"));
	}

	#[tokio::test]
	async fn enforce_seen_lines_fails_closed_with_unavailable_error() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", "one\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		let payload = format!("[f.txt#{}]\nPUT 1.=1:\n+ONE\n", tag_of("one\n"));
		let error = prepare_hashline(&mut vw, &payload, true)
			.await
			.expect_err("unavailable");
		assert_eq!(error.error.code, ErrorCode::Unavailable);
		assert!(error.error.message.contains("enforce_seen_lines"), "{}", error.error.message);
		assert_eq!(workspace.file_text("f.txt").as_deref(), Some("one\n"));
	}

	#[tokio::test]
	async fn multi_section_prepare_failure_leaves_all_files_untouched() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "a\n"), ("b.txt", "b\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		let payload =
			format!("[a.txt#{}]\nPUT 1.=1:\n+A\n[b.txt#0000]\nPUT 1.=1:\n+B\n", tag_of("a\n"));
		let error = prepare_hashline(&mut vw, &payload, false)
			.await
			.expect_err("second stale");
		assert_eq!(error.index, 1);
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("a\n"));
		assert_eq!(workspace.file_text("b.txt").as_deref(), Some("b\n"));
	}

	#[test]
	fn strip_hashline_prefixes_uniform_header_and_nonuniform() {
		// Uniform prefixes strip.
		let (out, stripped) = strip_hashline_prefixes("1|foo\n2|bar\n");
		assert!(stripped);
		assert_eq!(out, "foo\nbar\n");
		// Header + uniform body strips both.
		let (out, stripped) = strip_hashline_prefixes("[a.txt#AB12]\n1|foo\n2|bar\n");
		assert!(stripped);
		assert_eq!(out, "foo\nbar\n");
		// Other display prefix shapes strip too; text after the
		// delimiter is kept verbatim (legacy behavior).
		let (out, stripped) = strip_hashline_prefixes(">> 1|foo\n+2: bar\n");
		assert!(stripped);
		assert_eq!(out, "foo\n bar\n");
		// Non-uniform: one prefixed line among plain lines is
		// literal content and stays untouched.
		let content = "1: not a prefix\nplain line\n";
		let (out, stripped) = strip_hashline_prefixes(content);
		assert!(!stripped);
		assert_eq!(out, content);
		// Plain content and empty content are untouched.
		let (out, stripped) = strip_hashline_prefixes("hello\nworld\n");
		assert!(!stripped);
		assert_eq!(out, "hello\nworld\n");
		let (out, stripped) = strip_hashline_prefixes("");
		assert!(!stripped);
		assert_eq!(out, "");
		// A lone header without prefixed body is untouched.
		let (out, stripped) = strip_hashline_prefixes("[a.txt#AB12]\nplain\n");
		assert!(!stripped);
		assert_eq!(out, "[a.txt#AB12]\nplain\n");
	}
}
