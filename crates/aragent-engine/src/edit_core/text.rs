//! Decoded file text: a decoded line model that preserves the BOM
//! and each line's own ending (LF or CRLF, mixed endings included),
//! instead of normalizing the whole file to one dominant ending.
//!
//! Invariants: `lines` holds line contents without endings;
//! `eols[i]` is the ending of `lines[i]`, where `None` means "no
//! terminator" (only the final line of a file that does not end
//! with a newline, or an appended unterminated draft line).
//! Re-encoding reproduces the decoded bytes exactly, including a
//! single leading BOM. NUL bytes are rejected at decode time: the
//! edit paths only handle text files.

use crate::domain::{ApiError, Result};

/// Line ending of one decoded line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineEol {
	Lf,
	Crlf,
}

impl LineEol {
	#[must_use]
	pub(crate) const fn as_str(self) -> &'static str {
		match self {
			Self::Lf => "\n",
			Self::Crlf => "\r\n",
		}
	}
}

/// File text decoded into lines with per-line endings preserved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecodedText {
	bom:   bool,
	lines: Vec<String>,
	eols:  Vec<Option<LineEol>>,
}

impl DecodedText {
	/// Decode `text`, rejecting NUL. One leading BOM is recorded
	/// separately from the first line's content.
	pub(crate) fn decode(text: &str) -> Result<Self> {
		if text.contains('\0') {
			return Err(ApiError::invalid_request(
				"text contains a NUL byte; only text files can be edited",
			));
		}
		let (bom, body) = match text.strip_prefix('\u{feff}') {
			Some(rest) => (true, rest),
			None => (false, text),
		};
		let mut lines: Vec<String> = Vec::new();
		let mut eols: Vec<Option<LineEol>> = Vec::new();
		let mut rest = body;
		while let Some(newline) = rest.find('\n') {
			let segment = &rest[..newline];
			let (content, eol) = match segment.strip_suffix('\r') {
				Some(without_cr) => (without_cr, LineEol::Crlf),
				None => (segment, LineEol::Lf),
			};
			lines.push(content.to_string());
			eols.push(Some(eol));
			rest = &rest[newline + 1..];
		}
		if !rest.is_empty() {
			lines.push(rest.to_string());
			eols.push(None);
		}
		Ok(Self { bom, lines, eols })
	}

	/// Re-encode with the BOM and every line's own ending restored.
	#[must_use]
	pub(crate) fn encode(&self) -> String {
		let mut out = String::new();
		if self.bom {
			out.push('\u{feff}');
		}
		for (line, eol) in self.lines.iter().zip(self.eols.iter()) {
			out.push_str(line);
			if let Some(eol) = eol {
				out.push_str(eol.as_str());
			}
		}
		out
	}

	/// LF-normalized view (BOM dropped, every ending `\n`) for
	/// diffing and byte-offset arithmetic in LF space.
	#[must_use]
	pub(crate) fn to_lf_string(&self) -> String {
		let mut out = String::new();
		for (line, eol) in self.lines.iter().zip(self.eols.iter()) {
			out.push_str(line);
			if eol.is_some() {
				out.push('\n');
			}
		}
		out
	}

	/// 4-hex content tag (decision D1, the single tag algorithm):
	/// OMP-compatible `xxh32(normalize, 0)` over the normalized text —
	/// BOM stripped (by construction), trailing `[ \t\r]` trimmed per
	/// line, LF-joined with the terminal newline preserved when the
	/// file has one — low 16 bits, uppercase (`[path#TAG]`). Stable
	/// across EOL-style, BOM, and trailing-whitespace-only changes;
	/// adding/removing a terminal newline changes the tag exactly as in
	/// OMP `normalizeFileHashText`.
	#[must_use]
	pub(crate) fn content_tag(&self) -> String {
		super::hashline::hash::compute_lines_hash(
			self
				.lines
				.iter()
				.zip(self.eols.iter())
				.map(|(line, eol)| (line.as_str(), eol.is_some())),
		)
	}

	#[must_use]
	pub(crate) fn lines(&self) -> &[String] {
		&self.lines
	}

	/// Set the ending of line `index` (splice fixups in `replace`).
	pub(crate) fn set_eol(&mut self, index: usize, eol: Option<LineEol>) {
		if let Some(slot) = self.eols.get_mut(index) {
			*slot = eol;
		}
	}

	/// Replace the slice `start..start + delete_count` with
	/// `new_lines`, assigning endings to the inserted lines:
	/// inserted line *i* inherits the ending of deleted line *i*
	/// when it has one; otherwise an interior inserted line takes
	/// the last deleted ending, then the preceding line's, then
	/// the following line's, then LF. A final inserted line at
	/// EOF keeps the deleted tail's termination (or, for a pure
	/// append, the previous last line's), so an unterminated file
	/// stays unterminated unless the caller splices explicitly
	/// terminated content.
	pub(crate) fn splice_lines(
		&mut self,
		start: usize,
		delete_count: usize,
		new_lines: Vec<String>,
	) {
		let start = start.min(self.lines.len());
		let delete_count = delete_count.min(self.lines.len() - start);
		let end = start + delete_count;
		let deleted_eols: Vec<Option<LineEol>> = self.eols[start..end].to_vec();
		let before_eol = if start > 0 {
			self.eols[start - 1]
		} else {
			None
		};
		let has_after = end < self.lines.len();
		let after_eol = if has_after { self.eols[end] } else { None };
		let fallback = deleted_eols
			.iter()
			.flatten()
			.last()
			.copied()
			.or(before_eol)
			.or(after_eol)
			.unwrap_or(LineEol::Lf);
		let inserted_count = new_lines.len();
		let mut new_eols: Vec<Option<LineEol>> = Vec::with_capacity(inserted_count);
		for index in 0..inserted_count {
			let deleted_same = deleted_eols.get(index).copied().flatten();
			let is_last = index + 1 == inserted_count;
			let eol = if !is_last {
				Some(deleted_same.unwrap_or(fallback))
			} else if has_after {
				Some(deleted_same.or(after_eol).unwrap_or(fallback))
			} else if delete_count > 0 {
				deleted_eols.last().copied().flatten()
			} else {
				before_eol
			};
			new_eols.push(eol);
		}
		// Pure append to an unterminated final line: terminate
		// that line with LF so the first inserted line does not
		// concatenate onto it. The last inserted line keeps
		// `before_eol` (None), so the file stays unterminated.
		if delete_count == 0
			&& start == self.lines.len()
			&& start > 0
			&& inserted_count > 0
			&& self.eols[start - 1].is_none()
		{
			self.eols[start - 1] = Some(LineEol::Lf);
		}
		let tail_lines: Vec<String> = self.lines.drain(start..end).collect();
		drop(tail_lines);
		self.lines.splice(start..start, new_lines);
		self.eols.splice(start..end, new_eols);
	}
}

/// Split an edit payload (`old`/`new` text) into LF-normalized
/// lines. Returns the lines plus whether the payload ended with a
/// newline; the empty trailing segment after a final newline is
/// dropped (it is the terminator, not a line).
#[must_use]
pub(crate) fn payload_lines(payload_lf: &str) -> (Vec<String>, bool) {
	if payload_lf.is_empty() {
		return (Vec::new(), false);
	}
	let ends_with_newline = payload_lf.ends_with('\n');
	let mut lines: Vec<String> = payload_lf.split('\n').map(str::to_string).collect();
	if ends_with_newline {
		lines.pop();
	}
	(lines, ends_with_newline)
}

/// LF-normalize a payload: CRLF becomes LF (lone CR stays content).
#[must_use]
pub(crate) fn to_lf(payload: &str) -> String {
	payload.replace("\r\n", "\n")
}

/// JavaScript `\s` / `String.prototype.trim` whitespace set.
/// Upstream `crates/edit/src/text.rs` (19.8.14), MIT.
#[must_use]
pub(crate) const fn is_js_whitespace(ch: char) -> bool {
	matches!(
		ch,
		'\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
			..='\u{200a}'
				| '\u{2028}'
				| '\u{2029}'
				| '\u{202f}'
				| '\u{205f}'
				| '\u{3000}'
				| '\u{feff}'
	)
}

/// `String.prototype.trim` equivalent.
#[must_use]
pub(crate) fn js_trim(text: &str) -> &str {
	text.trim_matches(is_js_whitespace)
}

/// `String.prototype.trimStart` equivalent.
#[must_use]
pub(crate) fn js_trim_start(text: &str) -> &str {
	text.trim_start_matches(is_js_whitespace)
}

/// `String.prototype.trimEnd` equivalent.
#[must_use]
pub(crate) fn js_trim_end(text: &str) -> &str {
	text.trim_end_matches(is_js_whitespace)
}

/// Normalize a line for fuzzy comparison: trim, unify
/// quote/dash punctuation, collapse runs of spaces/tabs.
/// Ported from donor `edit_variants/text.rs`
/// (`normalize_for_fuzzy`, MIT).
#[must_use]
pub(crate) fn normalize_for_fuzzy(line: &str) -> String {
	let trimmed = js_trim(line);
	if trimmed.is_empty() {
		return String::new();
	}
	let mut out = String::with_capacity(trimmed.len());
	let mut last_space = false;
	for ch in trimmed.chars() {
		let mapped = match ch {
			'"' | '\u{201e}' | '\u{201f}' | '\u{00ab}' | '\u{00bb}' => '"',
			'\'' | '\u{201a}' | '\u{201b}' | '`' | '\u{00b4}' => '\'',
			'\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
			' ' | '\t' => ' ',
			other => other,
		};
		if mapped == ' ' {
			if last_space {
				continue;
			}
			last_space = true;
		} else {
			last_space = false;
		}
		out.push(mapped);
	}
	out
}

/// Unicode punctuation normalization used by fuzzy seekers.
/// Ported from donor `edit_variants/text.rs`
/// (`normalize_unicode`, MIT).
#[must_use]
pub(crate) fn normalize_unicode(text: &str) -> String {
	let trimmed = js_trim(text);
	if trimmed.is_ascii() {
		return trimmed.to_string();
	}
	let mut out = String::with_capacity(trimmed.len());
	for ch in trimmed.chars() {
		match ch {
			'\u{2010}'..='\u{2015}' | '\u{2212}' => out.push('-'),
			'\u{2018}'..='\u{201b}' => out.push('\''),
			'\u{201c}'..='\u{201f}' => out.push('"'),
			'\u{00a0}' | '\u{2002}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => {
				out.push(' ')
			},
			'\u{2260}' => out.push_str("!="),
			'\u{00bd}' => out.push_str("1/2"),
			'\u{200b}'..='\u{200d}' | '\u{2016}' | '\u{2017}' | '\u{feff}' => {},
			other => out.push(other),
		}
	}
	out
}

/// Levenshtein distance over chars, with common
/// prefix/suffix trimming. Ported from donor
/// `edit_variants/text.rs` (`levenshtein_distance`, MIT).
#[must_use]
pub(crate) fn levenshtein_distance(a: &str, b: &str) -> usize {
	if a == b {
		return 0;
	}
	let a_chars: Vec<char> = a.chars().collect();
	let b_chars: Vec<char> = b.chars().collect();
	let mut start = 0;
	let shared = a_chars.len().min(b_chars.len());
	while start < shared && a_chars[start] == b_chars[start] {
		start += 1;
	}
	let mut a_end = a_chars.len();
	let mut b_end = b_chars.len();
	while a_end > start && b_end > start && a_chars[a_end - 1] == b_chars[b_end - 1] {
		a_end -= 1;
		b_end -= 1;
	}
	let a_slice = &a_chars[start..a_end];
	let b_slice = &b_chars[start..b_end];
	if a_slice.is_empty() {
		return b_slice.len();
	}
	if b_slice.is_empty() {
		return a_slice.len();
	}
	let (rows, cols) = if a_slice.len() >= b_slice.len() {
		(a_slice, b_slice)
	} else {
		(b_slice, a_slice)
	};
	let mut row: Vec<usize> = (0..=cols.len()).collect();
	for (line, a_ch) in rows.iter().enumerate() {
		let mut diagonal = row[0];
		row[0] = line + 1;
		for (column, b_ch) in cols.iter().enumerate() {
			let above = row[column + 1];
			row[column + 1] = if a_ch == b_ch {
				diagonal
			} else {
				(above + 1).min(row[column] + 1).min(diagonal + 1)
			};
			diagonal = above;
		}
	}
	row[cols.len()]
}

/// Similarity in `0.0..=1.0`. Ported from donor
/// `edit_variants/text.rs` (`similarity`, MIT).
#[must_use]
pub(crate) fn similarity(a: &str, b: &str) -> f64 {
	if a.is_empty() && b.is_empty() {
		return 1.0;
	}
	let max_len = a.chars().count().max(b.chars().count());
	if max_len == 0 {
		return 1.0;
	}
	1.0 - levenshtein_distance(a, b) as f64 / max_len as f64
}

/// True when `line` has any non-JS-whitespace content.
#[must_use]
pub(crate) fn is_non_empty_line(line: &str) -> bool {
	!js_trim(line).is_empty()
}

/// Count leading space/tab characters.
#[must_use]
pub(crate) fn count_leading_whitespace(line: &str) -> usize {
	line
		.bytes()
		.take_while(|byte| *byte == b' ' || *byte == b'\t')
		.count()
}

/// Leading space/tab prefix of `line`.
#[must_use]
pub(crate) fn get_leading_whitespace(line: &str) -> &str {
	&line[..count_leading_whitespace(line)]
}

/// First indentation character used in `text` (space when none).
#[must_use]
pub(crate) fn detect_indent_char(text: &str) -> char {
	text
		.split('\n')
		.map(get_leading_whitespace)
		.find(|ws| !ws.is_empty())
		.and_then(|ws| ws.chars().next())
		.unwrap_or(' ')
}

const fn gcd(left: usize, right: usize) -> usize {
	let (mut high, mut low) = (left, right);
	while low != 0 {
		let remainder = high % low;
		high = low;
		low = remainder;
	}
	high
}

/// Indentation statistics of a text block (upstream 19.8.14).
struct IndentProfile<'a> {
	lines:           Vec<&'a str>,
	char:            Option<char>,
	space_only:      bool,
	tab_only:        bool,
	mixed:           bool,
	unit:            usize,
	non_empty_count: usize,
}

fn build_indent_profile(text: &str) -> IndentProfile<'_> {
	let lines: Vec<&str> = text.split('\n').collect();
	let mut indent_counts = Vec::new();
	let mut char: Option<char> = None;
	let mut space_only = true;
	let mut tab_only = true;
	let mut mixed = false;
	let mut non_empty_count = 0;
	let mut unit = 0;
	for line in &lines {
		if !is_non_empty_line(line) {
			continue;
		}
		non_empty_count += 1;
		let indent = get_leading_whitespace(line);
		indent_counts.push(indent.len());
		let has_space = indent.contains(' ');
		let has_tab = indent.contains('\t');
		if has_space {
			tab_only = false;
		}
		if has_tab {
			space_only = false;
		}
		if has_space && has_tab {
			mixed = true;
		}
		if let Some(current) = indent.chars().next() {
			match char {
				None => char = Some(current),
				Some(existing) if existing != current => mixed = true,
				_ => {},
			}
		}
	}
	if space_only && non_empty_count > 0 {
		let mut current = 0;
		for count in indent_counts {
			if count == 0 {
				continue;
			}
			current = if current == 0 {
				count
			} else {
				gcd(current, count)
			};
		}
		unit = current;
	}
	if tab_only && non_empty_count > 0 {
		unit = 1;
	}
	IndentProfile { lines, char, space_only, tab_only, mixed, unit, non_empty_count }
}

/// Replace pure-tab leading indentation with `spaces_per_tab`
/// spaces per tab (upstream 19.8.14, adapted to split lines).
#[must_use]
pub(crate) fn convert_leading_tabs_to_spaces(text: &str, spaces_per_tab: usize) -> String {
	if spaces_per_tab == 0 {
		return text.to_string();
	}
	text
		.split('\n')
		.map(|line| {
			let leading = get_leading_whitespace(line);
			let trimmed = js_trim_start(line);
			if !trimmed.is_empty() && leading.contains('\t') && !leading.contains(' ') {
				format!("{}{trimmed}", " ".repeat(leading.len() * spaces_per_tab))
			} else {
				line.to_string()
			}
		})
		.collect::<Vec<_>>()
		.join("\n")
}

fn is_indentation_only_rewrite(old_text: &str, new_text: &str) -> bool {
	let old_lines: Vec<&str> = old_text.split('\n').collect();
	let new_lines: Vec<&str> = new_text.split('\n').collect();
	old_lines.len() == new_lines.len()
		&& old_lines
			.iter()
			.zip(&new_lines)
			.all(|(a, b)| js_trim(a) == js_trim(b))
}

fn maybe_convert_tab_indentation(
	old: &IndentProfile<'_>,
	actual: &IndentProfile<'_>,
	new: &IndentProfile<'_>,
	new_text: &str,
) -> Option<String> {
	if !actual.space_only || !old.tab_only || !new.tab_only || actual.unit == 0 {
		return None;
	}
	for (old_line, actual_line) in old.lines.iter().zip(&actual.lines) {
		if !is_non_empty_line(old_line) || !is_non_empty_line(actual_line) {
			continue;
		}
		let old_indent = get_leading_whitespace(old_line);
		if old_indent.is_empty() {
			continue;
		}
		let actual_indent = get_leading_whitespace(actual_line);
		if actual_indent.len() != old_indent.len() * actual.unit {
			return None;
		}
	}
	Some(convert_leading_tabs_to_spaces(new_text, actual.unit))
}

fn compute_uniform_indent_delta(
	old: &IndentProfile<'_>,
	actual: &IndentProfile<'_>,
) -> Option<isize> {
	let mut delta: Option<isize> = None;
	for (old_line, actual_line) in old.lines.iter().zip(&actual.lines) {
		if !is_non_empty_line(old_line) || !is_non_empty_line(actual_line) {
			continue;
		}
		let current = count_leading_whitespace(actual_line) as isize
			- count_leading_whitespace(old_line) as isize;
		match delta {
			None => delta = Some(current),
			Some(existing) if existing != current => return None,
			_ => {},
		}
	}
	delta
}

fn apply_indent_delta_text(text: &str, delta: isize, indent_char: char) -> String {
	text
		.split('\n')
		.map(|line| {
			if !is_non_empty_line(line) {
				return line.to_string();
			}
			if delta > 0 {
				format!("{}{line}", indent_char.to_string().repeat(delta as usize))
			} else {
				let to_remove = ((-delta) as usize).min(count_leading_whitespace(line));
				line[to_remove..].to_string()
			}
		})
		.collect::<Vec<_>>()
		.join("\n")
}

/// Re-indent `new_text` by the uniform indentation delta
/// between the authored `old_text` and the `actual_text`
/// matched in the file, converting tab/space indentation when
/// the profiles prove a consistent ratio. Upstream
/// `crates/edit/src/text.rs` `adjust_indentation` (19.8.14),
/// MIT; a fuzzy hit at a different nesting depth lands with
/// the right indentation.
#[must_use]
pub(crate) fn adjust_indentation(old_text: &str, actual_text: &str, new_text: &str) -> String {
	if old_text == actual_text || is_indentation_only_rewrite(old_text, new_text) {
		return new_text.to_string();
	}
	let old = build_indent_profile(old_text);
	let actual = build_indent_profile(actual_text);
	let new = build_indent_profile(new_text);
	if old.non_empty_count == 0 || actual.non_empty_count == 0 || new.non_empty_count == 0 {
		return new_text.to_string();
	}
	if old.mixed || actual.mixed || new.mixed {
		return new_text.to_string();
	}
	if let (Some(o), Some(a)) = (old.char, actual.char)
		&& o != a
	{
		return maybe_convert_tab_indentation(&old, &actual, &new, new_text)
			.unwrap_or_else(|| new_text.to_string());
	}
	let Some(delta) = compute_uniform_indent_delta(&old, &actual) else {
		return new_text.to_string();
	};
	if delta == 0 {
		return new_text.to_string();
	}
	if let (Some(n), Some(a)) = (new.char, actual.char)
		&& n != a
	{
		return new_text.to_string();
	}
	let indent_char = actual
		.char
		.or(old.char)
		.unwrap_or_else(|| detect_indent_char(actual_text));
	apply_indent_delta_text(new_text, delta, indent_char)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn decode_encode_round_trips_mixed_endings_and_bom() {
		for text in [
			"",
			"a",
			"a\n",
			"a\nb\n",
			"a\r\nb\nc\r\n",
			"\u{feff}a\r\nb\n",
			"\n",
			"\r\n",
			"a\n\n",
			"a\nb",
			"\u{feff}",
		] {
			let decoded = DecodedText::decode(text).expect("decodes");
			assert_eq!(decoded.encode(), text, "round-trip {text:?}");
		}
		let decoded = DecodedText::decode("\u{feff}a\r\nb\nc").expect("decodes");
		assert!(decoded.bom);
		assert_eq!(decoded.lines(), ["a", "b", "c"]);
		assert_eq!(decoded.eols, [Some(LineEol::Crlf), Some(LineEol::Lf), None]);
		assert_eq!(decoded.to_lf_string(), "a\nb\nc");
	}

	#[test]
	fn nul_is_rejected() {
		let error = DecodedText::decode("a\0b").expect_err("NUL rejected");
		assert!(error.message.contains("NUL"), "{}", error.message);
	}

	#[test]
	fn content_tag_vectors_and_stability() {
		// Pinned OMP-compatible vectors for the single D1 algorithm:
		// xxh32(normalize, 0) over BOM-stripped lines with trailing
		// [ \t\r] trimmed per line and LF-joined, preserving a terminal
		// newline, low 16 bits uppercase.
		assert_eq!(DecodedText::decode("").expect("d").content_tag(), "5D05");
		assert_eq!(DecodedText::decode("\u{feff}").expect("d").content_tag(), "5D05");
		assert_eq!(DecodedText::decode("a\nb\n").expect("d").content_tag(), "9A46");
		// A terminal newline is normalized text in OMP hashing (legacy
		// pi-agent vector: xxh32("a\nb") low16 = 6540).
		assert_eq!(DecodedText::decode("a\nb").expect("d").content_tag(), "6540");
		// CRLF vs LF, BOM, and trailing whitespace do not affect the tag.
		assert_eq!(
			DecodedText::decode("\u{feff}a\r\nb \t\r\n")
				.expect("d")
				.content_tag(),
			"9A46"
		);
		assert_eq!(DecodedText::decode("a \nb\t\n").expect("d").content_tag(), "9A46");
		// A real change does.
		assert_ne!(
			DecodedText::decode("hello\n").expect("d").content_tag(),
			DecodedText::decode("hallo\n").expect("d").content_tag()
		);
	}

	#[test]
	fn tag_vectors_agree_between_decoded_text_and_snapshot_store() {
		use crate::edit_core::hashline::{SnapshotStore, hash::compute_file_hash};

		for (raw, expected) in [
			("", "5D05"),
			("\u{feff}", "5D05"),
			("a", "7456"),
			("a\n", "9585"),
			("a\nb\n", "9A46"),
			("\u{feff}a\r\nb \t\r\n", "9A46"),
			("a \nb\t\n", "9A46"),
			("a\r\nb\r\n", "9A46"),
			("a\nb", "6540"),
			("  \n\n", "AF96"),
		] {
			let decoded = DecodedText::decode(raw).expect("decodes");
			let normalized = decoded.to_lf_string();
			let store = SnapshotStore::new();
			let stored = store.record("f.txt", &normalized, None).expect("records");
			assert_eq!(decoded.content_tag(), expected, "decoded path for {raw:?}");
			assert_eq!(compute_file_hash(&normalized), expected, "hash path for {raw:?}");
			assert_eq!(stored, expected, "snapshot store path for {raw:?}");
		}
	}

	#[test]
	fn splice_preserves_survivor_endings_and_termination() {
		// Replace a middle CRLF line: survivors keep their endings.
		let mut text = DecodedText::decode("a\nb\r\nc\n").expect("d");
		text.splice_lines(1, 1, vec!["B".to_string()]);
		assert_eq!(text.encode(), "a\nB\r\nc\n");
		// Replace the unterminated tail: stays unterminated.
		let mut text = DecodedText::decode("a\nb").expect("d");
		text.splice_lines(1, 1, vec!["B".to_string(), "C".to_string()]);
		assert_eq!(text.encode(), "a\nB\nC");
		// Pure insertion into a CRLF file takes CRLF.
		let mut text = DecodedText::decode("a\r\n").expect("d");
		text.splice_lines(0, 0, vec!["inserted".to_string()]);
		assert_eq!(text.encode(), "inserted\r\na\r\n");
		// Pure append after a terminated last line terminates too.
		let mut text = DecodedText::decode("a\n").expect("d");
		text.splice_lines(1, 0, vec!["b".to_string()]);
		assert_eq!(text.encode(), "a\nb\n");
		// Deleting every line empties the text (BOM kept).
		let mut text = DecodedText::decode("\u{feff}a\n").expect("d");
		text.splice_lines(0, 1, vec![]);
		assert_eq!(text.encode(), "\u{feff}");
	}

	#[test]
	fn payload_lines_split() {
		assert_eq!(payload_lines(""), (vec![], false));
		assert_eq!(payload_lines("a"), (vec!["a".to_string()], false));
		assert_eq!(payload_lines("a\n"), (vec!["a".to_string()], true));
		assert_eq!(payload_lines("a\nb"), (vec!["a".to_string(), "b".to_string()], false));
		assert_eq!(payload_lines("\n"), (vec!["".to_string()], true));
		assert_eq!(to_lf("a\r\nb\n"), "a\nb\n");
	}

	#[test]
	fn append_to_unterminated_eof_terminates_previous_line() {
		// Regression (PR 2.3 review P1): a pure append after an
		// unterminated final line must terminate that line, not
		// concatenate the first inserted line onto it.
		let mut text = DecodedText::decode("one\ntwo").expect("d");
		text.splice_lines(2, 0, vec!["three".to_string()]);
		assert_eq!(text.encode(), "one\ntwo\nthree");
		let mut text = DecodedText::decode("one\ntwo").expect("d");
		text.splice_lines(2, 0, vec!["three".to_string(), "four".to_string()]);
		assert_eq!(text.encode(), "one\ntwo\nthree\nfour");
		// An empty append leaves the unterminated tail untouched.
		let mut text = DecodedText::decode("one\ntwo").expect("d");
		text.splice_lines(2, 0, vec![]);
		assert_eq!(text.encode(), "one\ntwo");
	}

	#[test]
	fn adjust_indentation_upstream_vectors() {
		// Upstream 19.8.14 `text.rs` tests, ported verbatim.
		assert_eq!(
			adjust_indentation("foo()\nbar()", "    foo()\n    bar()", "baz()\nqux()"),
			"    baz()\n    qux()"
		);
		assert_eq!(adjust_indentation("    foo()", "  foo()", "    bar()"), "  bar()");
		assert_eq!(adjust_indentation("foo()", "foo()", "  bar()"), "  bar()");
		assert_eq!(
			adjust_indentation("\tfoo()", "    foo()", "\tbar()\n\t\tbaz()"),
			"    bar()\n        baz()"
		);
		assert_eq!(
			convert_leading_tabs_to_spaces("\t\u{a0}x\r\n \tx\n\t \n\t\tz\n", 2),
			"  x\r\n \tx\n\t \n    z\n"
		);
		assert_eq!(convert_leading_tabs_to_spaces("", 2), "");
		assert_eq!(convert_leading_tabs_to_spaces("\tx", 0), "\tx");
	}

	#[test]
	fn fuzzy_helpers_ported_vectors() {
		// Upstream 19.8.14 helper vectors: curly double quotes
		// U+201C/U+201D now pass through `normalize_for_fuzzy`
		// (only U+201E/U+201F fold), and JS trim applies.
		assert_eq!(
			normalize_for_fuzzy("  let  x\t= \u{201c}hi\u{201d}  "),
			"let x = \u{201c}hi\u{201d}"
		);
		assert_eq!(normalize_for_fuzzy("`code` \u{2014} x"), "'code' - x");
		assert_eq!(normalize_for_fuzzy("\u{feff}  a  b\u{feff}"), "a b");
		assert_eq!(normalize_for_fuzzy("   "), "");
		assert_eq!(normalize_unicode("a\u{00a0}b\u{2260}c"), "a b!=c");
		assert_eq!(normalize_unicode("x\u{200b}y\u{2016}z\u{2017}"), "xyz");
		assert_eq!(levenshtein_distance("kitten", "sitting"), 3);
		assert_eq!(levenshtein_distance("abc", "abc"), 0);
		assert_eq!(levenshtein_distance("", "ab"), 2);
		assert_eq!(similarity("", ""), 1.0);
		assert_eq!(similarity("abc", "abc"), 1.0);
		assert!((similarity("abc", "abd") - (2.0 / 3.0)).abs() < 1e-9);
	}

	#[test]
	fn splice_replaces_eols_of_deleted_range() {
		// Regression: eols must drop the deleted range too, or
		// orphaned endings shift every survivor after the splice.
		let mut text = DecodedText::decode("a\r\nb\nc\r\n").expect("d");
		text.splice_lines(1, 1, vec!["B".to_string(), "B2".to_string()]);
		assert_eq!(text.encode(), "a\r\nB\nB2\r\nc\r\n");
		assert_eq!(text.lines().len(), text.eols.len());
	}
}
