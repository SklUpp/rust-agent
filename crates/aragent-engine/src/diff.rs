use serde_json::{Value, json};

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
			DiffOp::Context { new_line, .. } | DiffOp::Delete { new_line, .. } | DiffOp::Insert { new_line, .. } => *new_line,
		}
	}
}

/// Shared LCS diff core (extracted from `diff_lines`): LCS when the line
/// product is small, index-zip fallback otherwise (also for an empty side).
pub(crate) fn diff_ops<'a>(before: &'a str, after: &'a str) -> Vec<DiffOp<'a>> {
	let old: Vec<&'a str> = before.lines().collect();
	let after_lines: Vec<&'a str> = after.lines().collect();
	let mut ops: Vec<DiffOp<'a>> = Vec::new();
	let product = old.len().saturating_mul(after_lines.len());
	if product <= 1_000_000 && !old.is_empty() && !after_lines.is_empty() {
		// LCS lengths table (old.len()+1) x (after.len()+1).
		let cols = after_lines.len() + 1;
		let mut table = vec![0u32; (old.len() + 1) * cols];
		for i in (0..old.len()).rev() {
			for j in (0..after_lines.len()).rev() {
				table[i * cols + j] = if old[i] == after_lines[j] {
					table[(i + 1) * cols + (j + 1)] + 1
				} else {
					table[(i + 1) * cols + j].max(table[i * cols + (j + 1)])
				};
			}
		}
		let (mut i, mut j) = (0usize, 0usize);
		while i < old.len() && j < after_lines.len() {
			if old[i] == after_lines[j] {
				ops.push(DiffOp::Context { old_line: i + 1, new_line: j + 1, text: old[i] });
				i += 1;
				j += 1;
			} else if table[(i + 1) * cols + j] >= table[i * cols + (j + 1)] {
				ops.push(DiffOp::Delete { old_line: i + 1, new_line: j + 1, text: old[i] });
				i += 1;
			} else {
				ops.push(DiffOp::Insert { new_line: j + 1, text: after_lines[j] });
				j += 1;
			}
		}
		while i < old.len() {
			ops.push(DiffOp::Delete { old_line: i + 1, new_line: j + 1, text: old[i] });
			i += 1;
		}
		while j < after_lines.len() {
			ops.push(DiffOp::Insert { new_line: j + 1, text: after_lines[j] });
			j += 1;
		}
	} else {
		let max_lines = old.len().max(after_lines.len());
		for index in 0..max_lines {
			match (old.get(index), after_lines.get(index)) {
				(Some(old_line), Some(new_line)) if old_line == new_line => {
					ops.push(DiffOp::Context {
						old_line: index + 1,
						new_line: index + 1,
						text: old_line,
					});
				},
				(old_line, new_line) => {
					if let Some(line) = old_line {
						ops.push(DiffOp::Delete { old_line: index + 1, new_line: index + 1, text: line });
					}
					if let Some(line) = new_line {
						ops.push(DiffOp::Insert { new_line: index + 1, text: line });
					}
				},
			}
		}
	}
	ops
}

/// Plain line diff for ast_edit previews: `-LINE:text` / `+LINE:text`
/// (legacy render_file_changes without hashline tags,
/// crates/pi-agent/src/tools/ast_edit.rs:843-859). LCS when the line
/// product is small, index-zip fallback otherwise; output capped.
pub(crate) fn diff_lines_from_ops(ops: &[DiffOp<'_>]) -> Vec<String> {
	const MAX_DIFF_LINES: usize = 120;
	const MAX_DIFF_LINE_CHARS: usize = 200;
	fn cap(text: &str) -> String {
		text.chars().take(MAX_DIFF_LINE_CHARS).collect()
	}
	// Trailing newline-only differences (same lines) render nothing: they
	// produce only context ops.
	let mut out: Vec<String> = Vec::new();
	for op in ops {
		match op {
			DiffOp::Delete { old_line, text, .. } => out.push(format!("-{}:{}", old_line, cap(text))),
			DiffOp::Insert { new_line, text } => out.push(format!("+{}:{}", new_line, cap(text))),
			DiffOp::Context { .. } => {},
		}
	}
	if out.len() > MAX_DIFF_LINES {
		let total = out.len();
		out.truncate(MAX_DIFF_LINES);
		out.push(format!("… [diff truncated: showing {MAX_DIFF_LINES} of {total} changed lines]"));
	}
	out
}

/// `details` payload for a file-mutating tool: `{path, diff}` plus
/// `firstChangedLine` when any line changed (mirrors the edit arm).
pub(crate) fn details_with_diff(path: &str, before: &str, after: &str) -> Value {
	let (diff, first_changed_line) = numbered_diff(before, after);
	let mut details = json!({"path": path});
	details["diff"] = json!(diff);
	if let Some(first_changed_line) = first_changed_line {
		details["firstChangedLine"] = json!(first_changed_line);
	}
	details
}

/// Numbered diff string shaped after OMP TS
/// `~/omp-work/packages/coding-agent/src/edit/diff.ts:54-56`
/// (`formatNumberedDiffLine`: `-<line>|<text>` / `+<line>|<text>` /
/// ` <line>|<text>`) and `:235,244-343` (`generateDiffString` with
/// `contextLines = 2`): changes plus 2 context lines on each side,
/// context rows numbered in old-file coordinates, `firstChangedLine` in
/// new-file coordinates (OMP's addMatchingBracketContextRows block rows
/// are dropped). Returns an empty diff and no first line when the inputs
/// have identical lines.
pub(crate) fn numbered_diff(before: &str, after: &str) -> (String, Option<usize>) {
	numbered_diff_from_ops(&diff_ops(before, after))
}

pub(crate) fn numbered_diff_from_ops(ops: &[DiffOp<'_>]) -> (String, Option<usize>) {
	const CONTEXT_LINES: usize = 2;
	let change_indices: Vec<usize> =
		ops.iter().enumerate().filter(|(_, op)| op.is_change()).map(|(index, _)| index).collect();
	let Some(&first_index) = change_indices.first() else {
		return (String::new(), None);
	};
	let first_changed_line = ops[first_index].new_line_pos();
	let mut out: Vec<String> = Vec::new();
	for (index, op) in ops.iter().enumerate() {
		match op {
			DiffOp::Context { old_line, text, .. } => {
				let next_change = change_indices.partition_point(|&change| change < index);
				let near_prev = next_change > 0 && index - change_indices[next_change - 1] <= CONTEXT_LINES;
				let near_next =
					next_change < change_indices.len() && change_indices[next_change] - index <= CONTEXT_LINES;
				if near_prev || near_next {
					out.push(format!(" {old_line}|{text}"));
				}
			},
			DiffOp::Delete { old_line, text, .. } => out.push(format!("-{old_line}|{text}")),
			DiffOp::Insert { new_line, text } => out.push(format!("+{new_line}|{text}")),
		}
	}
	// Bound the journal/UI payload: the index-zip fallback in diff_ops
	// can label a whole shifted tail as changed on large files, and a
	// minified single-line file would otherwise emit the full line.
	const MAX_DIFF_LINES: usize = 400;
	const MAX_DIFF_LINE_CHARS: usize = 500;
	let truncated = out.len() > MAX_DIFF_LINES;
	out.truncate(MAX_DIFF_LINES);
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
