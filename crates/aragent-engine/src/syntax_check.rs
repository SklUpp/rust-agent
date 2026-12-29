//! Before/after syntax-error delta for edited files: warn only when
//! an edit introduces new ERROR/MISSING tree-sitter nodes. Both
//! sides are already decoded in memory by the prepare phase, so
//! this costs no extra I/O. Unrecognized languages and grammars not
//! compiled into this build stay silent (same `is_available` guard
//! as the hashline probe).

use std::path::Path;

/// `(error_count, first_error_line_1based)` for one parse, or `None`
/// when the language is unknown/unavailable or parsing failed.
fn error_stats(path: &Path, text: &str) -> Option<(usize, Option<usize>)> {
	let lang = pi_ast::SupportLang::from_path(path)?;
	if !lang.is_available() {
		return None;
	}
	let tree = pi_ast::parse_cache::parse_cached(text, lang).ok()??;
	let mut count = 0usize;
	let mut first_line: Option<usize> = None;
	let mut stack = vec![tree.root_node()];
	while let Some(node) = stack.pop() {
		if node.is_error() || node.is_missing() {
			count += 1;
			let line = node.start_position().row + 1;
			first_line = Some(first_line.map_or(line, |earliest| earliest.min(line)));
		}
		let mut cursor = node.walk();
		stack.extend(node.children(&mut cursor));
	}
	Some((count, first_line))
}

/// Warning lines when `after` has strictly more syntax-error nodes
/// than `before`; empty otherwise (including "cannot tell").
pub(crate) fn syntax_delta(path: &str, before: &str, after: &str) -> Vec<String> {
	let path_buf = Path::new(path);
	let Some((before_count, _)) = error_stats(path_buf, before) else {
		return Vec::new();
	};
	let Some((after_count, first_line)) = error_stats(path_buf, after) else {
		return Vec::new();
	};
	if after_count <= before_count {
		return Vec::new();
	}
	vec![format!(
		"{path}:{}: syntax delta +{} ERROR/MISSING node(s) (before={before_count}, \
		 after={after_count})",
		first_line.unwrap_or(1),
		after_count - before_count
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
	fn delta_is_silent_for_unknown_languages() {
		assert!(syntax_delta("main.zzzunknown", "fn main() {}\n", "fn main( {}\n").is_empty());
	}
}
