//! The replace matcher ladder: `Exact` → `TrailingSpace` →
//! `UniformIndentShift` → `Fuzzy`.
//!
//! At each rung ALL matches are collected. More than one match is
//! an ambiguity error and never falls through to the next rung
//! (a later rung matching uniquely does not rescue an earlier
//! rung's ambiguity), except that the fuzzy rung accepts a
//! decisively dominant best window (donor rule, see below);
//! zero matches at every rung is a not-found error. Rungs 2–4
//! match whole lines only — partial-line matches are the exact
//! rung's job — and consume the matched lines including their
//! endings, subject to the payload trailing-newline merge
//! rules in [`apply_candidate`]. A no-op edit (`old` equals
//! `new` after LF normalization) is rejected before matching.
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
//! - `Fuzzy`: whole-line windows whose normalized lines (with a
//!   relative-indent-depth prefix) average `similarity` ≥ 0.95 (donor
//!   `edit_variants/replace.rs`, MIT), accepted only when unique or decisively
//!   dominant (best ≥ 0.97 and ≥ 0.08 above the runner-up). A no-depth retry
//!   applies when the best score lands in [0.8, 0.95). The replacement is
//!   re-indented via upstream `adjust_indentation` (19.8.14): uniform delta
//!   between `old` and the matched window, with tab↔space ratio conversion when
//!   the profiles prove one.

use super::text::{
	DecodedText, adjust_indentation, js_trim, normalize_for_fuzzy, payload_lines, similarity, to_lf,
};
use crate::{
	domain::{ApiError, ErrorCode, Result},
	floor_char_boundary,
	ports::{CancelSignal, is_cancelled},
};

/// Which ladder rung produced (or rejected) a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatchRung {
	Exact,
	TrailingSpace,
	UniformIndentShift,
	Fuzzy,
}

impl MatchRung {
	#[must_use]
	pub(crate) const fn label(self) -> &'static str {
		match self {
			Self::Exact => "exact",
			Self::TrailingSpace => "trailing-space",
			Self::UniformIndentShift => "uniform-indent",
			Self::Fuzzy => "fuzzy",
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

/// Hard byte cap for the ambiguous-match error, including snippets.
const AMBIGUOUS_MESSAGE_MAX_BYTES: usize = 1024;
/// Matches whose surrounding context is shown before eliding the rest.
const AMBIGUOUS_SHOWN_MATCHES: usize = 2;
/// Suffix appended when an ambiguous-match message is capped.
const AMBIGUOUS_TRUNCATION_MARKER: &str = "\n… [truncated]";

/// Truncate `message` to at most `max_bytes` on a char boundary.
fn bounded_message(mut message: String, max_bytes: usize) -> String {
	if message.len() <= max_bytes {
		return message;
	}
	let budget = max_bytes.saturating_sub(AMBIGUOUS_TRUNCATION_MARKER.len());
	let end = floor_char_boundary(&message, budget);
	message.truncate(end);
	message.push_str(AMBIGUOUS_TRUNCATION_MARKER);
	message
}

fn ambiguous(rung: MatchRung, line_numbers: &[usize], lines: &[String]) -> ApiError {
	let total = line_numbers.len();
	let shown = total.min(AMBIGUOUS_SHOWN_MATCHES);
	let mut message = format!(
		"multiple occurrences of old text ({total} matches; {} rung); provide more context so the \
		 match is unique",
		rung.label()
	);
	for (index, &line) in line_numbers.iter().take(shown).enumerate() {
		message.push_str(&format!("\n\nMatch {} around line {line}:", index + 1));
		let first_line = line.saturating_sub(1).max(1);
		let last_line = (line + 1).min(lines.len());
		for number in first_line..=last_line {
			if let Some(text) = lines.get(number - 1) {
				message.push_str(&format!("\n{number}|{text}"));
			}
		}
	}
	if total > shown {
		let remaining = total - shown;
		let noun = if remaining == 1 { "match" } else { "matches" };
		message.push_str(&format!("\n\n… and {remaining} more {noun}"));
	}
	ApiError::conflict(bounded_message(message, AMBIGUOUS_MESSAGE_MAX_BYTES))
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
	let mut offset = 0;
	while offset < lf.len() {
		let Some(found) = lf[offset..].find(old_lf) else {
			break;
		};
		let at = offset + found;
		starts.push(at);
		// Advance one character from the match start so overlapping
		// occurrences are still reported.
		offset = at + lf[at..].chars().next().map_or(1, char::len_utf8);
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
					let new_indent = if indent.starts_with(file_indent.as_str()) {
						let tail = &indent[file_indent.len()..];
						if tail.starts_with(delta.as_str()) {
							format!("{}{}", file_indent, &tail[delta.len()..])
						} else {
							indent.to_string()
						}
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

/// Donor fuzzy thresholds (`edit_variants/replace.rs`, MIT).
const FUZZY_THRESHOLD: f64 = 0.95;
const FUZZY_FALLBACK_THRESHOLD: f64 = 0.8;
const FUZZY_DOMINANT_MIN: f64 = 0.97;
const FUZZY_DOMINANT_DELTA: f64 = 0.08;
/// Below this normalized best score the miss carries no center: the
/// best window is too dissimilar to be a useful error fragment anchor.
const FUZZY_MISS_CENTER_MIN: f64 = 0.4;

enum FuzzyOutcome {
	/// No match; carries the best-scoring window start (0-based)
	/// when one exists, to center the not-found fragment there.
	Miss(Option<usize>),
	Ambiguous(Vec<usize>),
	Hit(Candidate),
}

fn indent_len(line: &str) -> usize {
	leading_ws(line).len()
}

/// Relative indent depth per line. Ported from donor
/// `compute_relative_indent_depths` (MIT).
fn relative_indent_depths(lines: &[String]) -> Vec<usize> {
	let indents: Vec<usize> = lines.iter().map(|line| indent_len(line)).collect();
	let non_empty: Vec<usize> = lines
		.iter()
		.enumerate()
		.filter(|(_, line)| !js_trim(line).is_empty())
		.map(|(index, _)| indents[index])
		.collect();
	let min_indent = non_empty.iter().copied().min().unwrap_or(0);
	let steps: Vec<usize> = non_empty
		.iter()
		.filter(|value| **value > min_indent)
		.map(|value| value - min_indent)
		.collect();
	let unit = steps.iter().copied().min().unwrap_or(1);
	lines
		.iter()
		.enumerate()
		.map(|(index, line)| {
			if js_trim(line).is_empty() || unit == 0 {
				return 0;
			}
			((indents[index] - min_indent) as f64 / unit as f64).round() as usize
		})
		.collect()
}

/// Normalized window lines. Ported from donor
/// `normalize_lines` (MIT).
fn fuzzy_normalize_window(lines: &[String], include_depth: bool) -> Vec<String> {
	let depths = include_depth.then(|| relative_indent_depths(lines));
	lines
		.iter()
		.enumerate()
		.map(|(index, line)| {
			let prefix = depths
				.as_ref()
				.map_or_else(String::new, |values| values[index].to_string());
			let trimmed = js_trim(line);
			if trimmed.is_empty() {
				return format!("{prefix}|");
			}
			format!("{prefix}|{}", normalize_for_fuzzy(trimmed))
		})
		.collect()
}

fn fuzzy_window_scores(
	lines: &[String],
	old_lines: &[String],
	include_depth: bool,
) -> Vec<(usize, f64)> {
	let target_normalized = fuzzy_normalize_window(old_lines, include_depth);
	let mut scores: Vec<(usize, f64)> = Vec::new();
	for start in 0..=(lines.len() - old_lines.len()) {
		let window_normalized =
			fuzzy_normalize_window(&lines[start..start + old_lines.len()], include_depth);
		let score: f64 = target_normalized
			.iter()
			.zip(window_normalized.iter())
			.map(|(a, b)| similarity(a, b))
			.sum::<f64>()
			/ old_lines.len() as f64;
		scores.push((start, score));
	}
	scores
}

fn fuzzy_best(scores: &[(usize, f64)]) -> (Option<usize>, f64, f64, Vec<usize>) {
	let mut best: Option<usize> = None;
	let mut best_score = -1.0f64;
	let mut second_best = -1.0f64;
	let mut above: Vec<usize> = Vec::new();
	for &(start, score) in scores {
		if score >= FUZZY_THRESHOLD {
			above.push(start);
		}
		if score > best_score {
			second_best = best_score;
			best_score = score;
			best = Some(start);
		} else if score > second_best {
			second_best = score;
		}
	}
	(best, best_score, second_best.max(0.0), above)
}

/// Re-indent the replacement from the authored `old_lines` to
/// the matched window via upstream `adjust_indentation`
/// (19.8.14, MIT, in `super::text`): uniform delta plus
/// tab↔space ratio conversion.
fn fuzzy_adjust(old_lines: &[String], actual_window: &[String], new_lf: &str) -> String {
	adjust_indentation(&old_lines.join("\n"), &actual_window.join("\n"), new_lf)
}

/// The fuzzy rung (last): donor `find_best_fuzzy`/`fuzzy_core`
/// logic (MIT) over whole-line windows, spliced through the
/// caller's `DecodedText` candidate machinery so mixed EOL and
/// BOM survive. Ambiguity never falls through (no rung follows).
fn fuzzy_candidate(lines: &[String], old_lf: &str, new_lf: &str) -> FuzzyOutcome {
	let (old_lines, old_ends_with_newline) = payload_lines(old_lf);
	if old_lines.is_empty() || old_lines.len() > lines.len() {
		return FuzzyOutcome::Miss(None);
	}
	let mut scores = fuzzy_window_scores(lines, &old_lines, true);
	let (best, best_score, second_best, above) = fuzzy_best(&scores);
	let (best, best_score, second_best, above) =
		if best_score < FUZZY_THRESHOLD && best_score >= FUZZY_FALLBACK_THRESHOLD {
			let no_depth = fuzzy_window_scores(lines, &old_lines, false);
			let candidate = fuzzy_best(&no_depth);
			if candidate.1 > best_score {
				scores = no_depth;
				candidate
			} else {
				(best, best_score, second_best, above)
			}
		} else {
			(best, best_score, second_best, above)
		};
	drop(scores);
	let Some(start) = best else {
		return FuzzyOutcome::Miss(None);
	};
	if above.len() == 1
		|| (above.len() > 1
			&& best_score >= FUZZY_DOMINANT_MIN
			&& best_score - second_best >= FUZZY_DOMINANT_DELTA)
	{
		let window = &lines[start..start + old_lines.len()];
		return FuzzyOutcome::Hit(Candidate {
			start_line:         start,
			end_line_exclusive: start + old_lines.len(),
			prefix:             String::new(),
			suffix:             String::new(),
			ends_at_boundary:   old_ends_with_newline,
			replacement_lf:     fuzzy_adjust(&old_lines, window, new_lf),
			rung:               MatchRung::Fuzzy,
		});
	}
	if above.len() > 1 {
		return FuzzyOutcome::Ambiguous(above.iter().map(|start| start + 1).collect());
	}
	if best_score >= FUZZY_MISS_CENTER_MIN {
		return FuzzyOutcome::Miss(Some(start));
	}
	FuzzyOutcome::Miss(None)
}

/// Apply one candidate, refusing a no-op result on every rung:
/// a trailing/uniform/fuzzy match whose replacement reproduces
/// the input must error, never report success.
fn applied_or_noop(text: &DecodedText, candidate: &Candidate) -> Result<DecodedText> {
	let next = apply_candidate(text, candidate);
	if next == *text {
		return Err(ApiError::invalid_request("edit does not change the file"));
	}
	Ok(next)
}

/// Bounded actual-file excerpt included in a zero-match replace error so the
/// caller sees the real text instead of only the attempted `old`.
const NOT_FOUND_FRAGMENT_MAX_LINES: usize = 20;
const NOT_FOUND_FRAGMENT_MAX_CHARS: usize = 1024;

fn not_found_fragment(lines: &[String], center: Option<usize>) -> Option<String> {
	// Window around the best fuzzy window (`center`), else the head.
	let start = center.map_or(0, |index| index.saturating_sub(NOT_FOUND_FRAGMENT_MAX_LINES / 2));
	let window: Vec<&String> = lines
		.iter()
		.skip(start)
		.take(NOT_FOUND_FRAGMENT_MAX_LINES)
		.collect();
	let mut fragment = String::new();
	let mut used = 0usize;
	for (offset, line) in window.iter().enumerate() {
		let row = format!("{}|{}", start + offset + 1, line);
		let separator = usize::from(!fragment.is_empty());
		let row_chars = row.chars().count();
		if used + separator + row_chars > NOT_FOUND_FRAGMENT_MAX_CHARS {
			let remaining = NOT_FOUND_FRAGMENT_MAX_CHARS.saturating_sub(used + separator);
			if separator == 1 {
				fragment.push('\n');
			}
			fragment.extend(row.chars().take(remaining));
			fragment.push_str("\n… [fragment truncated]");
			return Some(fragment);
		}
		if separator == 1 {
			fragment.push('\n');
		}
		fragment.push_str(&row);
		used += separator + row_chars;
	}
	if start > 0 || lines.len() > start + NOT_FOUND_FRAGMENT_MAX_LINES {
		fragment.push_str("\n… [fragment truncated]");
	}
	(!fragment.is_empty()).then_some(fragment)
}

/// Minimum trimmed byte length for `new` to count as a non-trivial
/// replacement in the already-applied hint.
const ALREADY_APPLIED_MIN_TRIMMED_BYTES: usize = 12;

/// Hint for a zero-match replace whose replacement text already appears in
/// the file: only for non-trivial, multi-line or length-≥12 payloads, never
/// for identical `old`/`new` (a no-op is rejected before matching anyway).
fn already_applied_hint(lf: &str, old: &str, new: &str, new_lf: &str) -> Option<String> {
	let trimmed = new.trim();
	let non_trivial = trimmed.len() >= ALREADY_APPLIED_MIN_TRIMMED_BYTES || trimmed.contains('\n');
	if !non_trivial || new == old {
		return None;
	}
	let byte = lf.find(new_lf)?;
	let line = line_number_at(lf, byte);
	Some(format!(
		"Note: replacement text already appears around line {line} — verify whether this edit was \
		 already applied"
	))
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
	if old_lf == new_lf {
		return Err(ApiError::invalid_request("edit does not change the file"));
	}
	let lf = text.to_lf_string();
	let lines: Vec<String> = text.lines().to_vec();

	let starts = exact_starts(&lf, &old_lf);
	if starts.len() > 1 {
		let line_numbers: Vec<usize> = starts
			.iter()
			.map(|&start| line_number_at(&lf, start))
			.collect();
		return Err(ambiguous(MatchRung::Exact, &line_numbers, &lines));
	}
	if let Some(&start) = starts.first() {
		let candidate = exact_candidate(&lf, &lines, &old_lf, &new_lf, start);
		return applied_or_noop(text, &candidate);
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
			return Err(ambiguous(rung_candidates[0].rung, &line_numbers, &lines));
		}
		if let Some(candidate) = rung_candidates.first() {
			return applied_or_noop(text, candidate);
		}
	}

	let best_window = match fuzzy_candidate(&lines, &old_lf, &new_lf) {
		FuzzyOutcome::Hit(candidate) => return applied_or_noop(text, &candidate),
		FuzzyOutcome::Ambiguous(line_numbers) => {
			return Err(ambiguous(MatchRung::Fuzzy, &line_numbers, &lines));
		},
		FuzzyOutcome::Miss(best) => best,
	};

	let mut message = String::from(
		"old text not found: no match in file (tried exact, trailing-space, uniform-indent, fuzzy)",
	);
	if let Some(hint) = already_applied_hint(&lf, old, new, &new_lf) {
		message.push_str("\n\n");
		message.push_str(&hint);
	}
	if let Some(fragment) = not_found_fragment(&lines, best_window) {
		message.push_str("\n\nActual file fragment:\n");
		message.push_str(&fragment);
	}
	Err(ApiError::new(ErrorCode::NotFound, message))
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
		let decoded = DecodedText::decode("x \nx  \n").expect("d");
		let error = apply_replace_once(&decoded, "x   ", "y").expect_err("ambiguous");
		assert!(error.message.contains("trailing-space rung"), "{}", error.message);
	}

	#[test]
	fn ambiguous_error_shows_first_two_matches_with_context_and_total() {
		let file = "line1\nneedle\nafter2\nline4\nneedle\nafter5\nline7\nneedle\nline9\n";
		let decoded = DecodedText::decode(file).expect("d");
		let error = apply_replace_once(&decoded, "needle", "pin").expect_err("ambiguous");
		assert_eq!(error.code, ErrorCode::Conflict);
		assert!(error.message.contains("3 matches"), "{}", error.message);
		assert!(error.message.contains("exact rung"), "{}", error.message);
		assert!(error.message.contains("Match 1 around line 2:"), "{}", error.message);
		assert!(error.message.contains("1|line1"), "{}", error.message);
		assert!(error.message.contains("2|needle"), "{}", error.message);
		assert!(error.message.contains("3|after2"), "{}", error.message);
		assert!(error.message.contains("Match 2 around line 5:"), "{}", error.message);
		assert!(error.message.contains("4|line4"), "{}", error.message);
		assert!(error.message.contains("5|needle"), "{}", error.message);
		assert!(error.message.contains("6|after5"), "{}", error.message);
		assert!(!error.message.contains("Match 3"), "{}", error.message);
		assert!(!error.message.contains("7|line7"), "{}", error.message);
		assert!(error.message.contains("… and 1 more match"), "{}", error.message);
	}

	#[test]
	fn ambiguous_error_caps_many_matches_to_two_and_total() {
		let body: String = (1..=5).map(|index| format!("hit-{index}\n")).collect();
		let decoded = DecodedText::decode(&body).expect("d");
		let error = apply_replace_once(&decoded, "hit-", "pin-").expect_err("ambiguous");
		assert!(error.message.contains("5 matches"), "{}", error.message);
		assert!(error.message.contains("Match 1 around line 1:"), "{}", error.message);
		assert!(error.message.contains("Match 2 around line 2:"), "{}", error.message);
		assert!(!error.message.contains("Match 3"), "{}", error.message);
		assert!(error.message.contains("… and 3 more matches"), "{}", error.message);
		assert!(error.message.len() <= 1024, "{}", error.message.len());
	}

	#[test]
	fn ambiguous_error_caps_long_utf8_on_char_boundary() {
		let long = "é".repeat(2000);
		let body = format!("{long}\n{long}\n{long}\n");
		let decoded = DecodedText::decode(&body).expect("d");
		let error = apply_replace_once(&decoded, &long, "x").expect_err("ambiguous");
		assert_eq!(error.code, ErrorCode::Conflict);
		assert!(error.message.len() <= 1024, "{}", error.message.len());
		assert!(error.message.is_char_boundary(error.message.len()));
		assert!(error.message.contains("3 matches"), "{}", error.message);
		assert!(error.message.contains("truncated"), "{}", error.message);
	}

	#[test]
	fn zero_matches_everywhere_is_not_found() {
		let decoded = DecodedText::decode("a\n").expect("d");
		let error = apply_replace_once(&decoded, "missing", "y").expect_err("not found");
		assert_eq!(error.code, ErrorCode::NotFound);
		assert!(error.message.contains("not found"), "{}", error.message);
		assert!(error.message.contains("Actual file fragment"), "{}", error.message);
		assert!(error.message.contains("1|a"), "{}", error.message);
		assert!(!error.message.contains("already appears"), "{}", error.message);
	}

	#[test]
	fn not_found_reports_already_applied_for_non_trivial_replacement() {
		let decoded = DecodedText::decode("alpha\nconst ready = true;\nomega\n").expect("decode");
		let error = apply_replace_once(&decoded, "definitely missing content", "const ready = true;")
			.expect_err("not found");
		assert_eq!(error.code, ErrorCode::NotFound);
		assert!(
			error.message.contains(
				"Note: replacement text already appears around line 2 — verify whether this edit was \
				 already applied"
			),
			"{}",
			error.message
		);
		assert!(error.message.contains("Actual file fragment"), "{}", error.message);
	}

	#[test]
	fn short_replacement_does_not_trigger_already_applied_hint() {
		let decoded = DecodedText::decode("0\ntrue\n").expect("decode");
		for new in ["0", "true"] {
			let error =
				apply_replace_once(&decoded, "definitely missing content", new).expect_err("not found");
			assert_eq!(error.code, ErrorCode::NotFound);
			assert!(!error.message.contains("already appears"), "{new}: {}", error.message);
		}
	}

	#[test]
	fn multiline_replacement_triggers_already_applied_hint() {
		let decoded = DecodedText::decode("a\nb\nc\n").expect("decode");
		let error = apply_replace_once(&decoded, "zz zz zz", "a\nb").expect_err("not found");
		assert_eq!(error.code, ErrorCode::NotFound);
		assert!(
			error
				.message
				.contains("replacement text already appears around line 1"),
			"{}",
			error.message
		);
	}

	#[test]
	fn genuine_not_found_has_no_already_applied_hint() {
		let decoded = DecodedText::decode("alpha\nbeta\n").expect("decode");
		let error =
			apply_replace_once(&decoded, "missing content here", "replacement text not present")
				.expect_err("not found");
		assert_eq!(error.code, ErrorCode::NotFound);
		assert!(!error.message.contains("already appears"), "{}", error.message);
		assert!(error.message.contains("Actual file fragment"), "{}", error.message);
	}

	#[test]
	fn zero_match_error_includes_bounded_file_fragment() {
		let body: String = (1..=100).map(|index| format!("line-{index}\n")).collect();
		let decoded = DecodedText::decode(&body).expect("d");
		let error = apply_replace_once(&decoded, "missing", "y").expect_err("not found");
		assert!(error.message.contains("1|line-1"), "{}", error.message);
		assert!(error.message.contains("20|line-20"), "{}", error.message);
		assert!(!error.message.contains("21|line-21"), "{}", error.message);
		assert!(error.message.contains("fragment truncated"), "{}", error.message);
		let long = "x".repeat(5000);
		let decoded = DecodedText::decode(&format!("{long}\n")).expect("d");
		let error = apply_replace_once(&decoded, "missing", "y").expect_err("not found");
		assert!(error.message.chars().count() < 2000, "{}", error.message.chars().count());
		assert!(error.message.contains("fragment truncated"), "{}", error.message);
	}

	#[test]
	fn not_found_fragment_centers_on_best_fuzzy_window() {
		let lines: Vec<String> = (1..=100).map(|index| format!("line-{index}")).collect();
		let fragment = not_found_fragment(&lines, Some(79)).expect("fragment");
		assert!(fragment.contains("80|line-80"), "{fragment}");
		assert!(fragment.contains("89|line-89"), "{fragment}");
		assert!(fragment.starts_with("70|line-70"), "{fragment}");
		assert!(!fragment.contains("69|line-69"), "{fragment}");
		assert!(!fragment.contains("90|line-90"), "{fragment}");
		assert!(fragment.contains("fragment truncated"), "{fragment}");
		let head = not_found_fragment(&lines, None).expect("fragment");
		assert!(head.contains("1|line-1"), "{head}");
		assert!(!head.contains("21|line-21"), "{head}");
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

	#[test]
	fn noop_old_equals_new_rejected() {
		// PR 2.3 review P2: identical and CRLF-equivalent payloads
		// are rejected after LF normalization, before matching.
		let decoded = DecodedText::decode("a\nb\n").expect("d");
		for (old, new) in [("a", "a"), ("a\r\nb", "a\nb"), ("a\nb\n", "a\r\nb\r\n")] {
			let error = apply_replace_once(&decoded, old, new).expect_err("noop");
			assert!(
				error.message.contains("edit does not change the file"),
				"{old:?} -> {new:?}: {}",
				error.message
			);
		}
	}

	#[test]
	fn remove_indent_rung_leaves_new_indent_unchanged() {
		// PR 2.3 review P2 regression: the replacement indent
		// equals the file indent, so no delta strips from it.
		assert_eq!(edited("  foo\n", "    foo", "  bar"), "  bar\n");
	}

	#[test]
	fn fuzzy_rung_matches_unique_near_line() {
		// One-char typo in `old`; no exact/trailing/uniform rung
		// matches, the fuzzy rung (last) uniquely does.
		assert_eq!(
			edited(
				"const total = price * quantity;\n",
				"const total = price * quentity;",
				"const total = price * count;"
			),
			"const total = price * count;\n"
		);
	}

	#[test]
	fn fuzzy_miss_center_requires_threshold_score() {
		let lines = vec!["alpha beta gamma".to_string(), "delta epsilon".to_string()];
		let far = fuzzy_candidate(&lines, "zzzzzzzzzzzzzzzz", "new");
		assert!(
			matches!(far, FuzzyOutcome::Miss(None)),
			"dissimilar old must not carry a fragment center"
		);
		let near = fuzzy_candidate(&lines, "alpha beta gammz", "alpha beta gammz");
		assert!(
			matches!(near, FuzzyOutcome::Miss(Some(0))),
			"near miss above threshold keeps its center"
		);
	}

	#[test]
	fn fuzzy_rung_refuses_ambiguous_near_lines() {
		let decoded =
			DecodedText::decode("const total = price * quantity;\nconst total = price * quantity;\n")
				.expect("d");
		let error = apply_replace_once(
			&decoded,
			"const total = price * quentity;",
			"const total = price * count;",
		)
		.expect_err("ambiguous fuzzy");
		assert_eq!(error.code, ErrorCode::Conflict);
		assert!(error.message.contains("fuzzy rung"), "{}", error.message);
	}

	#[test]
	fn fuzzy_rung_preserves_crlf_and_bom() {
		// Donor vector `replace_preserves_crlf_and_bom`, adapted to
		// the fuzzy rung: BOM and per-line CRLF survive the splice.
		assert_eq!(
			edited(
				"\u{feff}const total = price * quantity;\r\nother\r\n",
				"const total = price * quentity;",
				"const total = price * count;"
			),
			"\u{feff}const total = price * count;\r\nother\r\n"
		);
	}

	#[test]
	fn fuzzy_rung_converts_tab_indentation() {
		// Upstream `adjust_indentation` tab→space conversion
		// through the fuzzy rung: authored tabs, file spaces.
		assert_eq!(
			edited(
				"    const total = price * quantity;\n",
				"\tconst total = price * quentity;",
				"\tconst total = price * count;"
			),
			"    const total = price * count;\n"
		);
	}

	#[test]
	fn noop_result_on_any_rung_is_rejected() {
		// Review regression: the fuzzy rung matches the near line
		// but the replacement reproduces the file — must error.
		let decoded = DecodedText::decode("let total_count = 42;").expect("d");
		let error = apply_replace_once(&decoded, "let total_count = 4Z;", "let total_count = 42;")
			.expect_err("fuzzy noop result rejected");
		assert!(error.message.contains("edit does not change the file"), "{}", error.message);
		// Uniform-indent rung: replacement re-indents to the
		// file's own line.
		let decoded = DecodedText::decode("  foo\n").expect("d");
		let error = apply_replace_once(&decoded, "    foo", "  foo").expect_err("uniform noop");
		assert!(error.message.contains("edit does not change the file"), "{}", error.message);
	}

	#[test]
	fn exact_starts_finds_overlapping_and_multibyte_matches() {
		assert_eq!(exact_starts("aaaa", "aa"), vec![0, 1, 2]);
		assert_eq!(exact_starts("éé", "é"), vec![0, 2]);
		assert_eq!(exact_starts("ab", "x"), Vec::<usize>::new());
	}
}
