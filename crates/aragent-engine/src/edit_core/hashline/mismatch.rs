//! Stale-tag rejection with current context, mirroring upstream `mismatch.ts`.
//!
//! Portions derived from oh-my-pi hashline (MIT).

use super::hash::HASH_LENGTH;

/// Lines of surrounding context on each side of an anchored line.
pub const MISMATCH_CONTEXT: u32 = 2;
/// Hard cap on context rows displayed per file (config window is capped).
pub const MAX_CONTEXT_LINES: usize = 40;

fn numbered(line: u32, text: &str) -> String {
	format!("{line}:{text}")
}

/// Numbered `LINE:TEXT` rows around `anchor_lines` (±[`MISMATCH_CONTEXT`]),
/// `*`-marking anchors, `...` between non-adjacent runs.
pub fn format_anchored_context(anchor_lines: &[u32], file_lines: &[&str]) -> Vec<String> {
	format_anchored_context_with(anchor_lines, file_lines, MISMATCH_CONTEXT)
}

/// [`format_anchored_context`] with an explicit window width, clamped to
/// [`MAX_CONTEXT_LINES`] total rows per file (`...` marks any truncation).
pub fn format_anchored_context_with(
	anchor_lines: &[u32],
	file_lines: &[&str],
	context: u32,
) -> Vec<String> {
	let count = file_lines.len() as u32;
	// Split the row budget across valid anchors so every anchor line
	// itself stays visible even at maximum configured width.
	let valid_anchors = anchor_lines
		.iter()
		.filter(|line| **line >= 1 && **line <= count)
		.count();
	let valid = valid_anchors.max(1);
	let per_anchor = ((MAX_CONTEXT_LINES + 1).saturating_sub(valid) / valid).saturating_sub(1) / 2;
	let context = context
		.min(MAX_CONTEXT_LINES as u32)
		.min(per_anchor.max(1) as u32);
	let mut display = std::collections::BTreeSet::new();
	for line in anchor_lines {
		if *line < 1 || *line > count {
			continue;
		}
		let lo = (*line).saturating_sub(context).max(1);
		let hi = (*line + context).min(count);
		for line_num in lo..=hi {
			display.insert(line_num);
		}
	}
	let anchors: std::collections::BTreeSet<u32> = anchor_lines.iter().copied().collect();
	let mut rows = Vec::new();
	let mut previous: Option<u32> = None;
	for line_num in display {
		if rows.len() >= MAX_CONTEXT_LINES {
			rows.push("...".to_string());
			break;
		}
		if previous.is_some_and(|previous| line_num > previous + 1) {
			rows.push("...".to_string());
		}
		previous = Some(line_num);
		let marker = if anchors.contains(&line_num) {
			"*"
		} else {
			" "
		};
		let text = file_lines
			.get((line_num - 1) as usize)
			.copied()
			.unwrap_or("");
		rows.push(format!("{marker}{}", numbered(line_num, text)));
	}
	rows
}

/// Full rejection message: header lines plus anchored context rows.
pub fn mismatch_message(
	path: &str,
	expected: &str,
	actual: &str,
	hash_recognized: bool,
	anchor_lines: &[u32],
	file_lines: &[&str],
) -> String {
	mismatch_message_with(
		path,
		expected,
		actual,
		hash_recognized,
		anchor_lines,
		file_lines,
		MISMATCH_CONTEXT,
	)
}

/// [`mismatch_message`] with an explicit context window width.
pub fn mismatch_message_with(
	path: &str,
	expected: &str,
	actual: &str,
	hash_recognized: bool,
	anchor_lines: &[u32],
	file_lines: &[&str],
	context: u32,
) -> String {
	let header: Vec<String> = if hash_recognized {
		vec![
			format!("Edit rejected for {path}: file changed between read and edit."),
			format!(
				"Section is bound to #{expected}, but the current file hashes to #{actual}. If a \
				 prior edit in this session modified this file, copy the `[path#newhash]` header from \
				 that edit's response; otherwise re-read the file with `read` to refresh the tag \
				 before retrying."
			),
		]
	} else {
		vec![
			format!("Edit rejected for {path}: hash #{expected} is not from this session."),
			format!(
				"The current file hashes to #{actual}. Re-read the file with `read` to copy a current \
				 `[path#tag]` header — never invent the tag and never reuse one from a prior session."
			),
		]
	};
	let context = format_anchored_context_with(anchor_lines, file_lines, context);
	let mut message = header.join("\n");
	if !context.is_empty() {
		message.push_str("\n\n");
		message.push_str(&context.join("\n"));
	}
	message
}

/// Four hex characters, for callers formatting tag examples in diagnostics.
pub const TAG_LENGTH: usize = HASH_LENGTH;

#[cfg(test)]
mod tests {
	use super::{format_anchored_context, mismatch_message};

	fn lines(n: usize) -> Vec<String> {
		(1..=n).map(|i| format!("l{i}")).collect()
	}

	#[test]
	fn context_marks_anchors_and_bridges_gaps() {
		// ±2 window per anchor,
		// `*` on anchors, `...` bridging non-adjacent runs.
		let file = lines(10);
		let refs: Vec<&str> = file.iter().map(String::as_str).collect();
		let rows = format_anchored_context(&[1, 9], &refs);
		assert_eq!(rows, vec![
			"*1:l1", " 2:l2", " 3:l3", "...", " 7:l7", " 8:l8", "*9:l9", " 10:l10"
		]);
	}

	#[test]
	fn context_clips_out_of_range_anchors() {
		let file = lines(3);
		let refs: Vec<&str> = file.iter().map(String::as_str).collect();
		assert!(format_anchored_context(&[0, 99], &refs).is_empty());
		// Window clips at file edges instead of wrapping.
		let rows = format_anchored_context(&[3], &refs);
		assert_eq!(rows, vec![" 1:l1", " 2:l2", "*3:l3"]);
	}

	#[test]
	fn message_headers_distinguish_recognized_and_foreign_hashes() {
		let file = lines(3);
		let refs: Vec<&str> = file.iter().map(String::as_str).collect();
		let recognized = mismatch_message("a.txt", "aaaa", "bbbb", true, &[2], &refs);
		assert!(recognized.contains("file changed between read and edit"), "{recognized}");
		assert!(recognized.contains("*2:l2"), "{recognized}");
		let foreign = mismatch_message("a.txt", "aaaa", "bbbb", false, &[2], &refs);
		assert!(foreign.contains("is not from this session"), "{foreign}");
	}
}
