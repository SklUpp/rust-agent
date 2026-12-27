//! The replace matcher ladder: `Exact` → `TrailingSpace` →
//! `UniformIndentShift`.
//!
//! At each rung ALL matches are collected. More than one match is
//! an ambiguity error and never falls through to the next rung
//! (a later rung matching uniquely does not rescue an earlier
//! rung's ambiguity); zero matches at every rung is a not-found
//! error. Rungs 2 and 3 match whole lines only — partial-line
//! matches are the exact rung's job — and consume the matched
//! lines including their endings, subject to the payload
//! trailing-newline merge rules in [`apply_candidate`].
//!
//! - `Exact`: substring occurrences of the LF-normalized `old` in the
//!   LF-normalized file text (overlaps counted).
//! - `TrailingSpace`: whole-line sequences equal after trimming trailing
//!   spaces/tabs from both sides, line by line. The replacement is spliced
//!   verbatim.
//! - `UniformIndentShift`: whole-line sequences whose content after the leading
//!   `[ \t]*` prefix is identical line by line, where the file indent of every
//!   non-blank line differs from the old indent by one common delta `D`: either
//!   every file indent is the old indent plus `D` appended (`Insert(D)`), or
//!   every old indent is the file indent plus `D` appended (`Remove(D)`). Blank
//!   old lines match whitespace-only file lines and do not participate in `D`.
//!   The replacement is re-indented by `D`: for `Insert`, `D` is prepended to
//!   every non-blank replacement line; for `Remove`, `D` is stripped from the
//!   replacement line's indent (after the reference file indent when present,
//!   else at the line start) when it is there to strip, and the line is left
//!   unchanged otherwise.

use super::text::{DecodedText, payload_lines, to_lf};
use crate::{
	domain::{ApiError, ErrorCode, Result},
	ports::{CancelSignal, is_cancelled},
};

/// Which ladder rung produced (or rejected) a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatchRung {
	Exact,
	TrailingSpace,
	UniformIndentShift,
}

impl MatchRung {
	#[must_use]
	pub(crate) const fn label(self) -> &'static str {
		match self {
			Self::Exact => "exact",
			Self::TrailingSpace => "trailing-space",
			Self::UniformIndentShift => "uniform-indent",
		}
	}
}

/// One ladder match, expressed as a line splice in LF space.
#[derive(Debug, Clone)]
struct Candidate {
	start_line:         usize,
	end_line_exclusive: usize,
	prefix:             String,
	suffix:             String,
	ends_at_boundary:   bool,
	replacement_lf:     String,
	rung:               MatchRung,
}

/// Failure of one batch entry: its 0-based index plus the error.
#[derive(Debug)]
pub(crate) struct ReplaceBatchError {
	pub index: usize,
	pub error: ApiError,
}

fn ambiguous(rung: MatchRung, line_numbers: &[usize]) -> ApiError {
	let shown: Vec<String> = line_numbers.iter().take(5).map(usize::to_string).collect();
	ApiError::conflict(format!(
		"multiple occurrences of old text ({} matches at lines {}; {} rung); provide more context \
		 so the match is unique",
		line_numbers.len(),
		shown.join(", "),
		rung.label()
	))
}

fn line_number_at(lf: &str, byte: usize) -> usize {
	lf[..byte].bytes().filter(|byte| *byte == b'\n').count() + 1
}

/// Splice one candidate into a clone of `text`.
///
/// `ends_at_boundary` means the matched segment consumed the
/// newline after its last line. When the replacement also ends
/// with a newline, its trailing empty segment merges into the
/// following line (no blank line is invented); when it does not,
/// the last replaced line merges with the following line (or
/// becomes the unterminated tail at EOF). When the match did not
/// consume the newline, a replacement ending with a newline
/// leaves that newline in the output, producing the extra empty
/// line the LF substring semantics dictate.
fn apply_candidate(text: &DecodedText, candidate: &Candidate) -> DecodedText {
	let mut result = text.clone();
	let new_ends_with_newline = candidate.replacement_lf.ends_with('\n');
	let mut inserted: Vec<String> = candidate
		.replacement_lf
		.split('\n')
		.map(str::to_string)
		.collect();
	if candidate.ends_at_boundary && new_ends_with_newline {
		inserted.pop();
	}
	let mut delete_end = candidate.end_line_exclusive;
	let mut merged_with_survivor = false;
	if candidate.ends_at_boundary && !new_ends_with_newline && delete_end < result.lines().len() {
		let survivor = result.lines()[delete_end].clone();
		if let Some(last) = inserted.last_mut() {
			last.push_str(&survivor);
		} else {
			inserted.push(survivor);
		}
		delete_end += 1;
		merged_with_survivor = true;
	}
	if !candidate.prefix.is_empty() {
		if let Some(first) = inserted.first_mut() {
			*first = format!("{}{first}", candidate.prefix);
		}
	}
	if !candidate.ends_at_boundary && !candidate.suffix.is_empty() {
		if let Some(last) = inserted.last_mut() {
			last.push_str(&candidate.suffix);
		}
	}
	let start_line = candidate.start_line;
	result.splice_lines(start_line, delete_end - start_line, inserted);
	if candidate.ends_at_boundary && !new_ends_with_newline && !merged_with_survivor {
		let last_index = result.lines().len().saturating_sub(1);
		result.set_eol(last_index, None);
	}
	result
}

fn exact_starts(lf: &str, old_lf: &str) -> Vec<usize> {
	let mut starts: Vec<usize> = Vec::new();
	let mut byte = 0;
	while byte < lf.len() {
		if lf[byte..].starts_with(old_lf) {
			starts.push(byte);
		}
		byte += lf[byte..].chars().next().map_or(1, char::len_utf8);
	}
	starts
}

fn exact_candidate(
	lf: &str,
	lines: &[String],
	old_lf: &str,
	new_lf: &str,
	start: usize,
) -> Candidate {
	let end = start + old_lf.len();
	let start_line = lf[..start].bytes().filter(|byte| *byte == b'\n').count();
	let start_line_byte = lf[..start].rfind('\n').map_or(0, |index| index + 1);
	let prefix = lines.get(start_line).map_or_else(String::new, |line| {
		line[..(start - start_line_byte).min(line.len())].to_string()
	});
	let ends_at_boundary = old_lf.ends_with('\n');
	let (end_line_exclusive, suffix) = if ends_at_boundary {
		(lf[..end].bytes().filter(|byte| *byte == b'\n').count(), String::new())
	} else {
		let end_line = lf[..end].bytes().filter(|byte| *byte == b'\n').count();
		let end_line_byte = lf[..end].rfind('\n').map_or(0, |index| index + 1);
		let suffix = lines.get(end_line).map_or_else(String::new, |line| {
			line[(end - end_line_byte).min(line.len())..].to_string()
		});
		(end_line + 1, suffix)
	};
	Candidate {
		start_line,
		end_line_exclusive,
		prefix,
		suffix,
		ends_at_boundary,
		replacement_lf: new_lf.to_string(),
		rung: MatchRung::Exact,
	}
}

fn trim_trailing_ws(line: &str) -> &str {
	line.trim_end_matches([' ', '\t'])
}

fn trailing_space_candidates(lines: &[String], old_lf: &str, new_lf: &str) -> Vec<Candidate> {
	let (old_lines, old_ends_with_newline) = payload_lines(old_lf);
	if old_lines.is_empty() || old_lines.len() > lines.len() {
		return Vec::new();
	}
	let mut candidates = Vec::new();
	for start in 0..=(lines.len() - old_lines.len()) {
		let matches = lines[start..start + old_lines.len()]
			.iter()
			.zip(old_lines.iter())
			.all(|(file_line, old_line)| trim_trailing_ws(file_line) == trim_trailing_ws(old_line));
		if matches {
			candidates.push(Candidate {
				start_line:         start,
				end_line_exclusive: start + old_lines.len(),
				prefix:             String::new(),
				suffix:             String::new(),
				ends_at_boundary:   old_ends_with_newline,
				replacement_lf:     new_lf.to_string(),
				rung:               MatchRung::TrailingSpace,
			});
		}
	}
	candidates
}

fn leading_ws(line: &str) -> &str {
	let rest = line.trim_start_matches([' ', '\t']);
	&line[..line.len() - rest.len()]
}

fn is_blank(line: &str) -> bool {
	line
		.chars()
		.all(|character| character == ' ' || character == '\t')
}

#[derive(Debug, Clone)]
enum IndentShift {
	Insert(String),
	Remove { delta: String, file_indent: String },
}

fn uniform_shift_at(lines: &[String], old_lines: &[String], start: usize) -> Option<IndentShift> {
	let mut shift: Option<IndentShift> = None;
	for (offset, old_line) in old_lines.iter().enumerate() {
		let file_line = &lines[start + offset];
		if is_blank(old_line) {
			if !is_blank(file_line) {
				return None;
			}
			continue;
		}
		if is_blank(file_line) {
			return None;
		}
		let old_indent = leading_ws(old_line);
		let file_indent = leading_ws(file_line);
		if &old_line[old_indent.len()..] != &file_line[file_indent.len()..] {
			return None;
		}
		match &shift {
			None => {
				if file_indent.len() > old_indent.len() && file_indent.starts_with(old_indent) {
					shift = Some(IndentShift::Insert(file_indent[old_indent.len()..].to_string()));
				} else if old_indent.len() > file_indent.len() && old_indent.starts_with(file_indent) {
					shift = Some(IndentShift::Remove {
						delta:       old_indent[file_indent.len()..].to_string(),
						file_indent: file_indent.to_string(),
					});
				} else {
					return None;
				}
			},
			Some(IndentShift::Insert(delta)) => {
				if file_indent != format!("{old_indent}{delta}") {
					return None;
				}
			},
			Some(IndentShift::Remove { delta, .. }) => {
				if old_indent != format!("{file_indent}{delta}") {
					return None;
				}
			},
		}
	}
	shift
}

fn apply_indent_shift(shift: &IndentShift, new_lf: &str) -> String {
	let (new_lines, new_ends_with_newline) = payload_lines(new_lf);
	let transformed: Vec<String> = new_lines
		.iter()
		.map(|line| {
			if is_blank(line) {
				return line.clone();
			}
			match shift {
				IndentShift::Insert(delta) => format!("{delta}{line}"),
				IndentShift::Remove { delta, file_indent } => {
					let indent = leading_ws(line);
					let rest = &line[indent.len()..];
					let new_indent = if indent.starts_with(file_indent.as_str())
						&& indent[file_indent.len()..].starts_with(delta.as_str())
					{
						format!("{}{}", file_indent, &indent[file_indent.len() + delta.len()..])
					} else if let Some(stripped) = indent.strip_prefix(delta.as_str()) {
						stripped.to_string()
					} else {
						indent.to_string()
					};
					format!("{new_indent}{rest}")
				},
			}
		})
		.collect();
	let mut out = transformed.join("\n");
	if new_ends_with_newline && !transformed.is_empty() {
		out.push('\n');
	}
	out
}

fn uniform_indent_candidates(lines: &[String], old_lf: &str, new_lf: &str) -> Vec<Candidate> {
	let (old_lines, old_ends_with_newline) = payload_lines(old_lf);
	if old_lines.is_empty() || old_lines.len() > lines.len() {
		return Vec::new();
	}
	let mut candidates = Vec::new();
	for start in 0..=(lines.len() - old_lines.len()) {
		if let Some(shift) = uniform_shift_at(lines, &old_lines, start) {
			candidates.push(Candidate {
				start_line:         start,
				end_line_exclusive: start + old_lines.len(),
				prefix:             String::new(),
				suffix:             String::new(),
				ends_at_boundary:   old_ends_with_newline,
				replacement_lf:     apply_indent_shift(&shift, new_lf),
				rung:               MatchRung::UniformIndentShift,
			});
		}
	}
	candidates
}

/// Apply one `old` → `new` replacement through the ladder.
pub(crate) fn apply_replace_once(text: &DecodedText, old: &str, new: &str) -> Result<DecodedText> {
	if old.is_empty() {
		return Err(ApiError::invalid_request("old text must not be empty"));
	}
	if old.contains('\0') || new.contains('\0') {
		return Err(ApiError::invalid_request(
			"edit text contains a NUL byte; only text files can be edited",
		));
	}
	let old_lf = to_lf(old);
	let new_lf = to_lf(new);
	let lf = text.to_lf_string();
	let lines: Vec<String> = text.lines().to_vec();

	let starts = exact_starts(&lf, &old_lf);
	if starts.len() > 1 {
		let line_numbers: Vec<usize> = starts
			.iter()
			.map(|&start| line_number_at(&lf, start))
			.collect();
		return Err(ambiguous(MatchRung::Exact, &line_numbers));
	}
	if let Some(&start) = starts.first() {
		let candidate = exact_candidate(&lf, &lines, &old_lf, &new_lf, start);
		return Ok(apply_candidate(text, &candidate));
	}

	for rung_candidates in [
		trailing_space_candidates(&lines, &old_lf, &new_lf),
		uniform_indent_candidates(&lines, &old_lf, &new_lf),
	] {
		if rung_candidates.len() > 1 {
			let line_numbers: Vec<usize> = rung_candidates
				.iter()
				.map(|candidate| candidate.start_line + 1)
				.collect();
			return Err(ambiguous(rung_candidates[0].rung, &line_numbers));
		}
		if let Some(candidate) = rung_candidates.first() {
			return Ok(apply_candidate(text, candidate));
		}
	}

	Err(ApiError::new(
		ErrorCode::NotFound,
		"old text not found: no match in file (tried exact, trailing-space, uniform-indent)",
	))
}

/// Apply a whole replace batch in memory: each entry sees the
/// prior post-state, stopping at the first failure (which reports
/// its index). Nothing is written by this function.
pub(crate) fn apply_replace_batch(
	before: &DecodedText,
	entries: &[(String, String)],
	cancel: &CancelSignal,
) -> std::result::Result<DecodedText, ReplaceBatchError> {
	let mut current = before.clone();
	for (index, (old, new)) in entries.iter().enumerate() {
		if is_cancelled(cancel) {
			return Err(ReplaceBatchError { index, error: ApiError::cancelled() });
		}
		current = apply_replace_once(&current, old, new)
			.map_err(|error| ReplaceBatchError { index, error })?;
	}
	Ok(current)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn edited(text: &str, old: &str, new: &str) -> String {
		let decoded = DecodedText::decode(text).expect("decode");
		apply_replace_once(&decoded, old, new)
			.expect("applies")
			.encode()
	}

	#[test]
	fn exact_matches_mid_line_and_multiline() {
		assert_eq!(edited("hello world\n", "hello", "bye"), "bye world\n");
		assert_eq!(edited("a\nb\nc\n", "b\nc", "B\nC"), "a\nB\nC\n");
		// LF `old` against a CRLF file matches in LF space.
		assert_eq!(edited("a\r\nb\r\n", "a\nb", "x"), "x\r\n");
	}

	#[test]
	fn trailing_space_rung_matches_trimmed_lines() {
		// `old` carries a trailing space the file lacks: no exact
		// match, the trimmed whole line matches.
		assert_eq!(edited("x\ny\n", "x ", "z"), "z\ny\n");
		// And the reverse: file carries trailing spaces.
		assert_eq!(edited("x  \ny\n", "x   ", "z"), "z\ny\n");
	}

	#[test]
	fn uniform_indent_shift_insert_reindents_replacement() {
		let file = "\t\tfoo\n\t\tbar\n";
		let old = "\tfoo\n\tbar";
		let new = "\tbaz\n\tqux";
		assert_eq!(edited(file, old, new), "\t\tbaz\n\t\tqux\n");
	}

	#[test]
	fn uniform_indent_shift_remove_strips_delta() {
		let file = "  foo\n  bar\n";
		let old = "    foo\n    bar";
		let new = "    baz\n    qux";
		assert_eq!(edited(file, old, new), "  baz\n  qux\n");
	}

	#[test]
	fn ambiguity_at_an_early_rung_never_falls_through() {
		// Exact rung: `x` occurs 3 times (`xx` twice + `x` once),
		// even though the trailing-space rung would match the
		// single whole line `x` uniquely. Must error, not rescue.
		let decoded = DecodedText::decode("xx\nx\n").expect("d");
		let error = apply_replace_once(&decoded, "x", "y").expect_err("ambiguous");
		assert_eq!(error.code, ErrorCode::Conflict);
		assert!(error.message.contains("exact rung"), "{}", error.message);
		// Trailing-space ambiguity: both lines trim to `x`.
		let error = apply_replace_once(&decoded, "x   ", "y").expect_err("ambiguous");
		// (`xx` does not trim to `x`, so this is the zero-match path
		// on this fixture; use a dedicated one below.)
		assert!(error.message.contains("not found"), "{}", error.message);
		let decoded = DecodedText::decode("x \nx  \n").expect("d");
		let error = apply_replace_once(&decoded, "x   ", "y").expect_err("ambiguous");
		assert!(error.message.contains("trailing-space rung"), "{}", error.message);
	}

	#[test]
	fn zero_matches_everywhere_is_not_found() {
		let decoded = DecodedText::decode("a\n").expect("d");
		let error = apply_replace_once(&decoded, "missing", "y").expect_err("not found");
		assert_eq!(error.code, ErrorCode::NotFound);
		assert!(error.message.contains("not found"), "{}", error.message);
	}

	#[test]
	fn mixed_endings_and_bom_survive_a_replace() {
		assert_eq!(edited("a\r\nb\nc\r\n", "b", "B"), "a\r\nB\nc\r\n");
		assert_eq!(edited("\u{feff}a\r\nb\n", "a", "A"), "\u{feff}A\r\nb\n");
	}

	#[test]
	fn trailing_newline_merge_rules() {
		// Both payloads end with newline: line swap, terminator kept.
		assert_eq!(edited("a\nb\nc\n", "b\n", "B\n"), "a\nB\nc\n");
		// Old consumed the newline, new does not: merge with next line.
		assert_eq!(edited("a\nb\nc\n", "b\n", "B"), "a\nBc\n");
		// New adds a newline the old did not consume: blank line remains.
		assert_eq!(edited("a\nb\nc\n", "b", "B\n"), "a\nB\n\nc\n");
	}

	#[test]
	fn nul_and_empty_old_rejected() {
		let decoded = DecodedText::decode("a\n").expect("d");
		assert!(apply_replace_once(&decoded, "", "y").is_err());
		assert!(apply_replace_once(&decoded, "a\0", "y").is_err());
		assert!(apply_replace_once(&decoded, "a", "y\0").is_err());
	}

	#[test]
	fn batch_is_sequential_and_reports_failed_index() {
		let before = DecodedText::decode("a\n").expect("d");
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let entries = vec![("a".to_string(), "b".to_string()), ("b".to_string(), "c".to_string())];
		let after = apply_replace_batch(&before, &entries, &rx).expect("batch");
		assert_eq!(after.encode(), "c\n");
		let entries =
			vec![("a".to_string(), "b".to_string()), ("missing".to_string(), "x".to_string())];
		let error = apply_replace_batch(&before, &entries, &rx).expect_err("fails");
		assert_eq!(error.index, 1);
		assert_eq!(error.error.code, ErrorCode::NotFound);
	}
}
