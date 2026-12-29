use serde_json::Value;
use similar::{Algorithm, DiffTag, capture_diff_slices};

use crate::details::{FileDiffDetails, to_value};

/// One line of the shared line-diff core: context carries both file
/// coordinates, delete its new-file position (`new_line` = the new-file
/// line the deletion occupies, for `firstChangedLine`), insert its
/// new-file line. Text borrows the input lines (`str::lines` drops a
/// trailing `\r`, so CRLF files diff/render as LF — adapter caveat).
pub(crate) enum DiffOp<'a> {
	Context { old_line: usize, new_line: usize, text: &'a str },
	Delete { old_line: usize, new_line: usize, text: &'a str },
	Insert { new_line: usize, text: &'a str },
}

impl DiffOp<'_> {
	fn is_change(&self) -> bool {
		!matches!(self, DiffOp::Context { .. })
	}

	fn new_line_pos(&self) -> usize {
		match self {
			DiffOp::Context { new_line, .. }
			| DiffOp::Delete { new_line, .. }
			| DiffOp::Insert { new_line, .. } => *new_line,
		}
	}
}

/// Shared diff core: trims the common line prefix/suffix first, then
/// runs `similar`'s bounded Myers algorithm on the differing middle.
/// Trimming keeps the search proportional to the changed region —
/// a small edit in a huge file stays cheap — and the re-attached
/// prefix/suffix are context rows carrying their original line
/// numbers on both sides.
///
/// Fallback-free bounded Myers (not Patience): `similar` 3.2's `Myers`
/// is Git-style bounded/non-minimal on hard inputs, trading a shortest
/// edit script for bounded work; inputs below the 256-edit heuristic
/// threshold match the old LCS core's minimal script, and repeated
/// lines (braces, blanks) stay deterministic where Patience's
/// unique-line anchors can produce larger hunks.
/// Work is bounded instead of the old O(n*m) LCS table, which removes
/// the >1M-product index-zip fallback that misaligned shifted tails.
/// A `Replace` op maps to all deletes then all inserts, matching the
/// old LCS delete-on-tie preference; consecutive deletes share one
/// `new_line` (the new-file position they occupy), as the LCS path
/// did — the zip fallback varied it, but no formatter reads a
/// delete's `new_line` except `firstChangedLine` on the first op.
/// `RawMyers` would guarantee the shortest script but can stall on
/// pathological large rewrites; not used here.
pub(crate) fn diff_ops<'a>(before: &'a str, after: &'a str) -> Vec<DiffOp<'a>> {
	let old: Vec<&'a str> = before.lines().collect();
	let after_lines: Vec<&'a str> = after.lines().collect();
	let min_len = old.len().min(after_lines.len());
	let mut prefix = 0usize;
	while prefix < min_len && old[prefix] == after_lines[prefix] {
		prefix += 1;
	}
	let mut suffix = 0usize;
	while suffix < min_len - prefix
		&& old[old.len() - 1 - suffix] == after_lines[after_lines.len() - 1 - suffix]
	{
		suffix += 1;
	}
	let old_mid = &old[prefix..old.len() - suffix];
	let after_mid = &after_lines[prefix..after_lines.len() - suffix];
	let mut ops: Vec<DiffOp<'a>> = Vec::with_capacity(old.len().max(after_lines.len()));
	for index in 0..prefix {
		ops.push(DiffOp::Context { old_line: index + 1, new_line: index + 1, text: old[index] });
	}
	let similar_ops = capture_diff_slices(Algorithm::Myers, old_mid, after_mid);
	for op in &similar_ops {
		let old_range = op.old_range();
		let new_range = op.new_range();
		match op.tag() {
			DiffTag::Equal => {
				for offset in 0..old_range.end - old_range.start {
					let old_offset = old_range.start + offset;
					ops.push(DiffOp::Context {
						old_line: prefix + old_offset + 1,
						new_line: prefix + new_range.start + offset + 1,
						text:     old_mid[old_offset],
					});
				}
			},
			// Delete and Replace share the delete loop; a pure Delete
			// has an empty new_range, so the insert loop is a no-op.
			DiffTag::Delete | DiffTag::Replace => {
				for old_offset in old_range {
					ops.push(DiffOp::Delete {
						old_line: prefix + old_offset + 1,
						new_line: prefix + new_range.start + 1,
						text:     old_mid[old_offset],
					});
				}
				for new_offset in new_range {
					ops.push(DiffOp::Insert {
						new_line: prefix + new_offset + 1,
						text:     after_mid[new_offset],
					});
				}
			},
			DiffTag::Insert => {
				for new_offset in new_range {
					ops.push(DiffOp::Insert {
						new_line: prefix + new_offset + 1,
						text:     after_mid[new_offset],
					});
				}
			},
		}
	}
	for offset in 0..suffix {
		let old_index = old.len() - suffix + offset;
		let new_index = after_lines.len() - suffix + offset;
		ops.push(DiffOp::Context {
			old_line: old_index + 1,
			new_line: new_index + 1,
			text:     old[old_index],
		});
	}
	ops
}

/// Plain line diff for ast_edit previews: `-LINE:text` / `+LINE:text`
/// (legacy render_file_changes without hashline tags,
/// crates/pi-agent/src/tools/ast_edit.rs:843-859). Context ops render
/// nothing; separated change runs get an `…` separator; the line cap
/// counts changed lines only and output is capped.
pub(crate) fn diff_lines_from_ops(ops: &[DiffOp<'_>]) -> Vec<String> {
	const MAX_DIFF_LINES: usize = 120;
	const MAX_DIFF_LINE_CHARS: usize = 200;
	fn cap(text: &str) -> String {
		text.chars().take(MAX_DIFF_LINE_CHARS).collect()
	}
	// Trailing newline-only differences (same lines) render nothing: they
	// produce only context ops.
	let total_changes = ops
		.iter()
		.filter(|op| matches!(op, DiffOp::Delete { .. } | DiffOp::Insert { .. }))
		.count();
	let mut out: Vec<String> = Vec::new();
	let mut pushed_changes: usize = 0;
	let mut context_since_change = false;
	for op in ops {
		match op {
			DiffOp::Context { .. } => {
				if pushed_changes > 0 {
					context_since_change = true;
				}
			},
			DiffOp::Delete { old_line, text, .. } => {
				if pushed_changes == MAX_DIFF_LINES {
					break;
				}
				if context_since_change {
					out.push("…".to_string());
					context_since_change = false;
				}
				pushed_changes += 1;
				out.push(format!("-{}:{}", old_line, cap(text)));
			},
			DiffOp::Insert { new_line, text } => {
				if pushed_changes == MAX_DIFF_LINES {
					break;
				}
				if context_since_change {
					out.push("…".to_string());
					context_since_change = false;
				}
				pushed_changes += 1;
				out.push(format!("+{}:{}", new_line, cap(text)));
			},
		}
	}
	if total_changes > MAX_DIFF_LINES {
		out.push(format!(
			"… [diff truncated: showing {MAX_DIFF_LINES} of {total_changes} changed lines]"
		));
	}
	out
}

/// `details` payload for a file-mutating tool: `{path, diff}` plus
/// `firstChangedLine` when any line changed (mirrors the edit arm).
pub(crate) fn details_with_diff(path: &str, before: &str, after: &str) -> Value {
	details_with_diff_warnings(path, before, after, None, None)
}

pub(crate) fn details_with_diff_warnings(
	path: &str,
	before: &str,
	after: &str,
	warnings: Option<Vec<String>>,
	warnings_truncated: Option<usize>,
) -> Value {
	let (diff, first_changed_line) = numbered_diff(before, after);
	to_value(&FileDiffDetails {
		path: Some(path.to_string()),
		diff: Some(diff),
		first_changed_line,
		warnings,
		warnings_truncated,
	})
}

/// Numbered diff string shaped after OMP TS
/// `~/omp-work/packages/coding-agent/src/edit/diff.ts:54-56`
/// (`formatNumberedDiffLine`: `-<line>|<text>` / `+<line>|<text>` /
/// ` <line>|<text>`) and `:235,244-343` (`generateDiffString` with
/// `contextLines = 2`): changes plus 2 context lines on each side,
/// context and inserted rows numbered in new-file coordinates and
/// deleted rows in old-file coordinates, so context following an
/// insertion or deletion continues the new-file numbering with no
/// number repeated, `…` separating non-adjacent hunks, and
/// `firstChangedLine` in new-file coordinates
/// (OMP's addMatchingBracketContextRows block rows are dropped).
/// Returns an empty diff and no first line when the inputs have
/// identical lines.
pub(crate) fn numbered_diff(before: &str, after: &str) -> (String, Option<usize>) {
	numbered_diff_from_ops(&diff_ops(before, after))
}

pub(crate) fn numbered_diff_from_ops(ops: &[DiffOp<'_>]) -> (String, Option<usize>) {
	const CONTEXT_LINES: usize = 2;
	let change_indices: Vec<usize> = ops
		.iter()
		.enumerate()
		.filter(|(_, op)| op.is_change())
		.map(|(index, _)| index)
		.collect();
	let Some(&first_index) = change_indices.first() else {
		return (String::new(), None);
	};
	let first_changed_line = ops[first_index].new_line_pos();
	let mut out: Vec<String> = Vec::new();
	let mut last_selected: Option<usize> = None;
	for (index, op) in ops.iter().enumerate() {
		let selected = match op {
			DiffOp::Context { .. } => {
				let next_change = change_indices.partition_point(|&change| change < index);
				let near_prev =
					next_change > 0 && index - change_indices[next_change - 1] <= CONTEXT_LINES;
				let near_next = next_change < change_indices.len()
					&& change_indices[next_change] - index <= CONTEXT_LINES;
				near_prev || near_next
			},
			DiffOp::Delete { .. } | DiffOp::Insert { .. } => true,
		};
		if !selected {
			continue;
		}
		if last_selected.is_some_and(|previous| index > previous + 1) {
			out.push("…".to_string());
		}
		match op {
			DiffOp::Context { new_line, text, .. } => out.push(format!(" {new_line}|{text}")),
			DiffOp::Delete { old_line, text, .. } => out.push(format!("-{old_line}|{text}")),
			DiffOp::Insert { new_line, text } => out.push(format!("+{new_line}|{text}")),
		}
		last_selected = Some(index);
	}
	// Bound the journal/UI payload: a whole-file replace, or a
	// minified single-line file, would otherwise emit the full line.
	const MAX_DIFF_LINES: usize = 400;
	const MAX_DIFF_LINE_CHARS: usize = 500;
	let truncated = out.len() > MAX_DIFF_LINES;
	out.truncate(MAX_DIFF_LINES);
	if truncated && out.last().is_some_and(|line| line == "…") {
		out.pop();
	}
	for line in &mut out {
		if line.chars().count() > MAX_DIFF_LINE_CHARS {
			*line = line.chars().take(MAX_DIFF_LINE_CHARS).collect::<String>() + "…";
		}
	}
	if truncated {
		out.push("… diff truncated".to_string());
	}
	(out.join("\n"), Some(first_changed_line))
}

pub(crate) fn edit_context(text: &str, old: &str) -> (Option<String>, Option<String>) {
	// The workspace host matches in LF-normalized space, so a CRLF
	// file with an LF `old` (or vice versa) must find its context
	// here too, not silently return `(None, None)`.
	let lf_text;
	let text = if text.contains("\r\n") {
		lf_text = text.replace("\r\n", "\n");
		&lf_text
	} else {
		text
	};
	let lf_old;
	let old = if old.contains("\r\n") {
		lf_old = old.replace("\r\n", "\n");
		&lf_old
	} else {
		old
	};
	let Some(start) = text.find(old) else {
		return (None, None);
	};
	let end = start + old.len();
	let mut lines: Vec<&str> = text.split('\n').collect();
	if text.ends_with('\n') {
		lines.pop();
	}
	let start_line = text[..start].bytes().filter(|byte| *byte == b'\n').count();
	let before_start = start_line.saturating_sub(3);
	let before = lines.get(before_start..start_line).unwrap_or(&[]);
	let mut after_line = text[..end].bytes().filter(|byte| *byte == b'\n').count();
	if !old.ends_with('\n') {
		after_line += 1;
	}
	let mut after_end = after_line.saturating_add(3).min(lines.len());
	let mut extra = 0;
	while extra < 4 && after_end < lines.len() && is_closing_only_line(lines[after_end]) {
		after_end += 1;
		extra += 1;
	}
	let after = if after_line < lines.len() {
		&lines[after_line..after_end]
	} else {
		&[]
	};
	let context_before = (!before.is_empty()).then(|| before.join("\n"));
	let context_after = (!after.is_empty()).then(|| after.join("\n"));
	(context_before, context_after)
}

fn is_closing_only_line(line: &str) -> bool {
	let trimmed = line.trim();
	!trimmed.is_empty()
		&& trimmed
			.chars()
			.all(|character| matches!(character, '}' | ']' | ')' | ';' | ','))
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	#[test]
	fn numbered_diff_single_change_keeps_line_numbers() {
		let (diff, first) = numbered_diff("a\nb\nc\nd\ne\nf\ng\n", "a\nb\nC\nd\ne\nf\ng\n");
		assert_eq!(diff, " 1|a\n 2|b\n-3|c\n+3|C\n 4|d\n 5|e");
		assert_eq!(first, Some(3));
		// Deletion-only: firstChangedLine is the new-file position.
		let (diff, first) = numbered_diff("a\nb\nc\n", "a\nc\n");
		assert_eq!(diff, " 1|a\n-2|b\n 2|c");
		assert_eq!(first, Some(2));
		assert_eq!(numbered_diff("a\n", "a\n"), (String::new(), None));
		// Empty sides stay pure insert/delete runs.
		assert_eq!(numbered_diff("", "a\nb\n"), ("+1|a\n+2|b".to_string(), Some(1)));
		assert_eq!(numbered_diff("a\nb\n", ""), ("-1|a\n-2|b".to_string(), Some(1)));
	}

	#[test]
	fn edit_context_finds_lf_old_in_crlf_text() {
		let (before, after) =
			edit_context("l1\r\nl2\r\nl3\r\nTARGET\r\nl5\r\nl6\r\nl7\r\nl8\r\n", "TARGET");
		assert_eq!(before.as_deref(), Some("l1\nl2\nl3"));
		assert_eq!(after.as_deref(), Some("l5\nl6\nl7"));
		// CRLF `old` against LF text normalizes the other way.
		let (before, _) = edit_context("l1\nl2\nl3\nTARGET\n", "l3\r\nTARGET");
		assert_eq!(before.as_deref(), Some("l1\nl2"));
	}

	#[test]
	fn large_file_single_insertion_stays_aligned_after_trim() {
		// 1500 x 1501 lines: trimming the common prefix/suffix first
		// keeps the tail aligned as context around the insertion.
		let before_lines: Vec<String> = (0..1500).map(|index| format!("line{index}")).collect();
		let mut after_lines = before_lines.clone();
		after_lines.insert(750, "inserted".to_string());
		let (diff, first) = numbered_diff(&before_lines.join("\n"), &after_lines.join("\n"));
		assert_eq!(first, Some(751));
		assert_eq!(diff, " 749|line748\n 750|line749\n+751|inserted\n 752|line750\n 753|line751");
	}

	#[test]
	fn numbered_diff_context_uses_new_file_coordinates() {
		// Insertion before context: the context row after `+6|X` is
		// numbered 7 in new-file coordinates, not a duplicate 6.
		let before = "a\nb\nc\nd\ne\nf\ng\nh\n";
		let (diff, first) = numbered_diff(before, "a\nb\nc\nd\ne\nX\nf\ng\nh\n");
		assert_eq!(diff, " 4|d\n 5|e\n+6|X\n 7|f\n 8|g");
		assert_eq!(first, Some(6));
		let numbers: Vec<usize> = diff
			.lines()
			.map(|row| {
				row[1..]
					.split('|')
					.next()
					.expect("number")
					.parse()
					.expect("number")
			})
			.collect();
		assert!(
			numbers.windows(2).all(|pair| pair[0] != pair[1]),
			"duplicate consecutive number in {diff}"
		);
		// Deletion: following context progresses in new-file
		// coordinates (f is 5, g is 6), not old-file coordinates.
		let (diff, first) = numbered_diff(before, "a\nb\nc\nd\nf\ng\nh\n");
		assert_eq!(diff, " 3|c\n 4|d\n-5|e\n 5|f\n 6|g");
		assert_eq!(first, Some(5));
	}

	fn op_shapes(ops: &[DiffOp<'_>]) -> Vec<String> {
		ops.iter()
			.map(|op| match op {
				DiffOp::Context { old_line, new_line, text } => {
					format!("={old_line}>{new_line}:{text}")
				},
				DiffOp::Delete { old_line, new_line, text } => format!("-{old_line}>{new_line}:{text}"),
				DiffOp::Insert { new_line, text } => format!("+{new_line}:{text}"),
			})
			.collect()
	}

	#[test]
	fn golden_identical_and_empty() {
		assert!(diff_ops("", "").is_empty());
		assert_eq!(numbered_diff("", ""), (String::new(), None));
		assert_eq!(op_shapes(&diff_ops("a\nb\n", "a\nb\n")), ["=1>1:a", "=2>2:b"]);
		assert_eq!(numbered_diff("a\nb\n", "a\nb\n"), (String::new(), None));
		assert!(diff_lines_from_ops(&diff_ops("a\nb\n", "a\nb\n")).is_empty());
		// Empty sides: pure insert/delete runs. Consecutive deletes share
		// new_line=1 (the LCS-path semantics); formatters never read it.
		assert_eq!(op_shapes(&diff_ops("", "a\nb\n")), ["+1:a", "+2:b"]);
		assert_eq!(op_shapes(&diff_ops("a\nb\n", "")), ["-1>1:a", "-2>1:b"]);
	}

	#[test]
	fn golden_insert_delete_replace() {
		assert_eq!(op_shapes(&diff_ops("a\nb\nc\n", "a\nB\nc\n")), [
			"=1>1:a", "-2>2:b", "+2:B", "=3>3:c"
		]);
		assert_eq!(
			numbered_diff("a\nb\nc\n", "a\nB\nc\n"),
			(" 1|a\n-2|b\n+2|B\n 3|c".to_string(), Some(2))
		);
		assert_eq!(op_shapes(&diff_ops("a\nc\n", "a\nb\nc\n")), ["=1>1:a", "+2:b", "=2>3:c"]);
		assert_eq!(op_shapes(&diff_ops("a\nb\nc\n", "a\nc\n")), ["=1>1:a", "-2>2:b", "=3>2:c"]);
		assert_eq!(diff_lines_from_ops(&diff_ops("a\nb\nc\n", "a\nB\nc\n")), [
			"-2:b".to_string(),
			"+2:B".to_string()
		]);
		// Unequal-replace middle (1 old line → 2 new lines): Replace maps
		// to deletes then both inserts, then the re-attached suffix.
		assert_eq!(op_shapes(&diff_ops("a\nb\nc\n", "a\nB\nC\nc\n")), [
			"=1>1:a", "-2>2:b", "+2:B", "+3:C", "=3>4:c"
		]);
		assert_eq!(
			numbered_diff("a\nb\nc\n", "a\nB\nC\nc\n"),
			(" 1|a\n-2|b\n+2|B\n+3|C\n 4|c".to_string(), Some(2))
		);
	}

	#[test]
	fn golden_repeated_lines_inside_middle() {
		// Repeated `a` lines survive prefix/suffix trimming and are
		// matched inside the Myers middle between two replacements.
		assert_eq!(op_shapes(&diff_ops("H\nx\na\na\ny\nT\n", "H\np\na\na\nq\nT\n")), [
			"=1>1:H", "-2>2:x", "+2:p", "=3>3:a", "=4>4:a", "-5>5:y", "+5:q", "=6>6:T"
		]);
		assert_eq!(
			numbered_diff("H\nx\na\na\ny\nT\n", "H\np\na\na\nq\nT\n"),
			(" 1|H\n-2|x\n+2|p\n 3|a\n 4|a\n-5|y\n+5|q\n 6|T".to_string(), Some(2))
		);
	}

	#[test]
	fn golden_multiple_hunks_context_window() {
		let before = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";
		let after = "l1\nX2\nl3\nl4\nl5\nl6\nl7\nl8\nX9\nl10\n";
		let (diff, first) = numbered_diff(before, after);
		assert_eq!(first, Some(2));
		// 2 context lines around each hunk; l5-l6 fall between hunks and
		// collapse to a single `…` separator row.
		assert_eq!(diff, " 1|l1\n-2|l2\n+2|X2\n 3|l3\n 4|l4\n…\n 7|l7\n 8|l8\n-9|l9\n+9|X9\n 10|l10");
	}

	#[test]
	fn golden_repeated_lines_trim_tie_break() {
		// Duplicate lines at EOF: the common prefix absorbs the matches,
		// so the surplus copy is the last line on both sides.
		assert_eq!(op_shapes(&diff_ops("}\n}\n", "}\n}\n}\n")), ["=1>1:}", "=2>2:}", "+3:}"]);
		assert_eq!(numbered_diff("}\n}\n", "}\n}\n}\n"), (" 1|}\n 2|}\n+3|}".to_string(), Some(3)));
		assert_eq!(op_shapes(&diff_ops("}\n}\n}\n", "}\n}\n")), ["=1>1:}", "=2>2:}", "-3>3:}"]);
		assert_eq!(numbered_diff("}\n}\n}\n", "}\n}\n"), (" 1|}\n 2|}\n-3|}".to_string(), Some(3)));
		// Repeated 'a' around a unique deleted line stays aligned.
		assert_eq!(op_shapes(&diff_ops("a\nx\na\nb\n", "a\na\nb\n")), [
			"=1>1:a", "-2>2:x", "=3>2:a", "=4>3:b"
		]);
		assert_eq!(
			numbered_diff("a\nx\na\nb\n", "a\na\nb\n"),
			(" 1|a\n-2|x\n 2|a\n 3|b".to_string(), Some(2))
		);
	}

	#[test]
	fn golden_crlf_and_trailing_newline() {
		// `str::lines` drops a trailing `\r` and a final newline, so
		// CRLF-vs-LF and trailing-newline-only inputs diff as identical.
		assert_eq!(numbered_diff("a\r\nb\r\n", "a\nb\n"), (String::new(), None));
		assert_eq!(numbered_diff("a\nb\n", "a\nb"), (String::new(), None));
		// A blank line is a real line on either side.
		assert_eq!(op_shapes(&diff_ops("a\n\n", "a\n")), ["=1>1:a", "-2>2:"]);
		assert_eq!(numbered_diff("a\n\n", "a\n"), (" 1|a\n-2|".to_string(), Some(2)));
		assert_eq!(op_shapes(&diff_ops("a\nb\n", "a\nb\n\n")), ["=1>1:a", "=2>2:b", "+3:"]);
		assert_eq!(numbered_diff("a\nb\n", "a\nb\n\n"), (" 1|a\n 2|b\n+3|".to_string(), Some(3)));
	}

	#[test]
	fn golden_large_product_shift_uses_similar_not_zip() {
		// 1100 x 1100 distinct lines (product > the old 1M-cell LCS cap):
		// delete-first + append-last. The old index-zip fallback marked
		// every row changed; Myers finds the 2-edit alignment.
		let before: Vec<String> = (0..1100).map(|index| format!("line{index}")).collect();
		let mut after = before[1..].to_vec();
		after.push("inserted-tail".to_string());
		let before_text = before.join("\n");
		let after_text = after.join("\n");
		let ops = diff_ops(&before_text, &after_text);
		assert_eq!(diff_lines_from_ops(&ops), [
			"-1:line0".to_string(),
			"…".to_string(),
			"+1100:inserted-tail".to_string()
		]);
		let (diff, first) = numbered_diff_from_ops(&ops);
		assert_eq!(first, Some(1));
		assert_eq!(
			diff,
			"-1|line0\n 1|line1\n 2|line2\n…\n 1098|line1098\n 1099|line1099\n+1100|inserted-tail"
		);
	}

	#[test]
	fn golden_diff_lines_caps() {
		let before: Vec<String> = (0..130).map(|index| format!("line{index}")).collect();
		let out = diff_lines_from_ops(&diff_ops(&before.join("\n"), ""));
		assert_eq!(out.len(), 121);
		assert_eq!(out[0], "-1:line0");
		assert_eq!(out[119], "-120:line119");
		assert_eq!(out[120], "… [diff truncated: showing 120 of 130 changed lines]");
		// Per-line text cap applies to the line text, not the prefix.
		assert_eq!(diff_lines_from_ops(&diff_ops("", &"x".repeat(250))), [format!(
			"+1:{}",
			"x".repeat(200)
		)]);
	}

	#[test]
	fn golden_diff_lines_cap_ignores_separators() {
		let mut ops: Vec<DiffOp<'_>> = Vec::new();
		for index in 0..61 {
			ops.push(DiffOp::Delete { old_line: index + 1, new_line: index + 1, text: "old" });
			ops.push(DiffOp::Insert { new_line: index + 1, text: "new" });
			if index < 60 {
				ops.push(DiffOp::Context { old_line: index + 2, new_line: index + 2, text: "ctx" });
			}
		}
		let out = diff_lines_from_ops(&ops);
		assert_eq!(
			out.iter()
				.filter(|line| line.starts_with('-') || line.starts_with('+'))
				.count(),
			120
		);
		assert_eq!(out.iter().filter(|line| line.as_str() == "…").count(), 59);
		assert_eq!(
			out.last().map(String::as_str),
			Some("… [diff truncated: showing 120 of 122 changed lines]")
		);
		assert!(out[out.len() - 2].starts_with('+'));
	}

	#[test]
	fn golden_numbered_caps() {
		let before: Vec<String> = (0..500).map(|index| format!("line{index}")).collect();
		let (diff, first) = numbered_diff(&before.join("\n"), "");
		let lines: Vec<&str> = diff.split('\n').collect();
		assert_eq!(first, Some(1));
		assert_eq!(lines.len(), 401);
		assert_eq!(lines[0], "-1|line0");
		assert_eq!(lines[399], "-400|line399");
		assert_eq!(lines[400], "… diff truncated");
		// Per-line cap: 500 chars of rendered line plus the ellipsis.
		let (diff, _) = numbered_diff(&"x".repeat(600), &"y".repeat(600));
		let lines: Vec<&str> = diff.split('\n').collect();
		assert_eq!(lines.len(), 2);
		assert_eq!(lines[0].chars().count(), 501);
		assert!(lines[0].starts_with("-1|xxx"));
		assert!(lines[0].ends_with('…'));
		assert!(lines[1].starts_with("+1|yyy"));
		assert!(lines[1].ends_with('…'));
	}

	#[test]
	fn golden_details_with_diff() {
		let details = details_with_diff("f.rs", "a\n", "b\n");
		assert_eq!(details["path"], json!("f.rs"));
		assert_eq!(details["diff"], json!("-1|a\n+1|b"));
		assert_eq!(details["firstChangedLine"], json!(1));
		let details = details_with_diff("f.rs", "a\n", "a\n");
		assert_eq!(details["diff"], json!(""));
		assert!(details.get("firstChangedLine").is_none());
	}
}
