//! Before/after syntax-error delta for edited files: warn only when
//! an edit introduces new ERROR/MISSING tree-sitter nodes. Both
//! sides are already decoded in memory by the prepare phase, so
//! this costs no extra I/O. Unrecognized languages and grammars not
//! compiled into this build stay silent (same `is_available` guard
//! as the hashline probe).

use std::{collections::BTreeMap, path::Path};

/// 1-based start lines of every ERROR/MISSING node in one parse, or
/// `None` when the language is unknown/unavailable or parsing failed.
fn error_lines(path: &Path, text: &str) -> Option<Vec<usize>> {
	let lang = pi_ast::SupportLang::from_path(path)?;
	if !lang.is_available() {
		return None;
	}
	let tree = pi_ast::parse_cache::parse_cached(text, lang).ok()??;
	let mut lines = Vec::new();
	let mut stack = vec![tree.root_node()];
	while let Some(node) = stack.pop() {
		if node.is_error() || node.is_missing() {
			lines.push(node.start_position().row + 1);
		}
		let mut cursor = node.walk();
		stack.extend(node.children(&mut cursor));
	}
	Some(lines)
}

/// First changed line in the new file (same coordinate as
/// `numbered_diff`'s `firstChangedLine`), without building the diff.
fn first_changed_line(before: &str, after: &str) -> Option<usize> {
	let mut before_lines = before.lines();
	let mut after_lines = after.lines();
	let mut prefix = 0usize;
	loop {
		match (before_lines.next(), after_lines.next()) {
			(Some(left), Some(right)) if left == right => prefix += 1,
			(None, None) => return None,
			_ => return Some(prefix + 1),
		}
	}
}

/// Multiset difference `after - before` on error lines, then the
/// remaining line nearest `first_changed_line` (earlier line on ties).
fn first_new_error_line(
	before: &[usize],
	after: &[usize],
	first_changed: Option<usize>,
) -> Option<usize> {
	let mut remaining: BTreeMap<usize, usize> = BTreeMap::new();
	for &line in after {
		*remaining.entry(line).or_insert(0) += 1;
	}
	for &line in before {
		match remaining.get(&line).copied() {
			None | Some(0) => {},
			Some(1) => {
				remaining.remove(&line);
			},
			Some(count) => {
				remaining.insert(line, count - 1);
			},
		}
	}
	match first_changed {
		Some(target) => remaining
			.keys()
			.copied()
			.min_by_key(|line| (line.abs_diff(target), *line)),
		None => remaining.keys().next().copied(),
	}
}

/// Warning lines when `after` has strictly more syntax-error nodes
/// than `before`; empty otherwise (including "cannot tell"). The
/// cited line is the first *new* error line (multiset `after - before`
/// nearest the first changed line), never a pre-existing error line.
pub(crate) fn syntax_delta(path: &str, before: &str, after: &str) -> Vec<String> {
	let path_buf = Path::new(path);
	let Some(before_lines) = error_lines(path_buf, before) else {
		return Vec::new();
	};
	let Some(after_lines) = error_lines(path_buf, after) else {
		return Vec::new();
	};
	if after_lines.len() <= before_lines.len() {
		return Vec::new();
	}
	let changed = first_changed_line(before, after);
	let line = first_new_error_line(&before_lines, &after_lines, changed).unwrap_or(1);
	vec![format!(
		"{path}:{line}: syntax delta +{} ERROR/MISSING node(s) (before={}, after={})",
		after_lines.len() - before_lines.len(),
		before_lines.len(),
		after_lines.len()
	)]
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn delta_warns_only_on_new_syntax_errors() {
		let clean = "fn main() {}\n";
		let broken = "fn main( {}\n";
		let warnings = syntax_delta("main.rs", clean, broken);
		assert_eq!(warnings.len(), 1, "clean -> broken warns once: {warnings:?}");
		assert!(warnings[0].starts_with("main.rs:1:"), "{}", warnings[0]);
		assert!(warnings[0].contains("syntax delta"), "{}", warnings[0]);
		assert!(syntax_delta("main.rs", broken, clean).is_empty(), "fixing syntax never warns");
		assert!(
			syntax_delta("main.rs", broken, broken).is_empty(),
			"pre-existing errors unchanged never warn"
		);
	}

	#[test]
	fn delta_reports_first_new_error_line_not_pre_existing_error() {
		let before = "fn main() {\n    let x = ;\n}\n\nfn ok() {}\n";
		let after = "fn main() {\n    let x = ;\n}\n\nfn ok() {}\n\nfn extra() {\n    let y = ;\n}\n";
		let warnings = syntax_delta("main.rs", before, after);
		assert_eq!(warnings.len(), 1, "{warnings:?}");
		assert!(
			warnings[0].starts_with("main.rs:8:"),
			"new error line wins over pre-existing line 2: {}",
			warnings[0]
		);
	}

	#[test]
	fn new_error_line_uses_multiset_diff_nearest_changed_line() {
		assert_eq!(first_new_error_line(&[1], &[1, 5], Some(4)), Some(5));
		assert_eq!(first_new_error_line(&[1, 1], &[1, 1, 7, 9], Some(6)), Some(7));
		assert_eq!(first_new_error_line(&[1], &[1, 9], None), Some(9));
		assert_eq!(first_new_error_line(&[2], &[2], Some(2)), None);
		// Candidates 3 and 8 around changed line 7: 8 is nearest.
		assert_eq!(first_new_error_line(&[], &[3, 8], Some(7)), Some(8));
		// Equal distance around changed line 5: earlier line wins.
		assert_eq!(first_new_error_line(&[], &[3, 7], Some(5)), Some(3));
	}

	#[test]
	fn delta_is_silent_for_unknown_languages() {
		assert!(syntax_delta("main.zzzunknown", "fn main() {}\n", "fn main( {}\n").is_empty());
	}
}
