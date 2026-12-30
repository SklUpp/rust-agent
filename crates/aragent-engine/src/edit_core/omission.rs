//! Warn-only detector for omission placeholders (`// ... rest of
//! file ...`, bare `...`, and similar) in proposed new content.
//! Clean-room implementation; only code extensions participate so
//! prose and data files never warn.

use std::path::Path;

/// Extensions where omission placeholders are suspicious. Anything
/// else (markdown, JSON, plain text, no extension) never warns.
const CODE_EXTENSIONS: &[&str] = &[
	"rs", "kt", "java", "c", "h", "cc", "cpp", "py", "ts", "tsx", "js", "jsx", "go", "rb", "php",
	"sh", "sql", "css",
];

/// Comment openers that can introduce an omission placeholder line.
const COMMENT_MARKERS: &[&str] = &["//", "#", "/*", "--", ";"];

/// Keywords (case-insensitive) that mark a `...` comment as an
/// omission placeholder rather than an ordinary ellipsis.
const OMISSION_KEYWORDS: &[&str] =
	&["rest", "remaining", "existing", "unchanged", "omitted", "same as", "as before"];

fn is_code_path(path: &str) -> bool {
	Path::new(path)
		.extension()
		.and_then(|extension| extension.to_str())
		.is_some_and(|extension| {
			CODE_EXTENSIONS
				.iter()
				.any(|code| extension.eq_ignore_ascii_case(code))
		})
}

fn is_omission_line(line: &str) -> bool {
	let trimmed = line.trim();
	if trimmed == "..." {
		return true;
	}
	let starts_comment = COMMENT_MARKERS
		.iter()
		.any(|marker| trimmed.starts_with(marker));
	if !starts_comment || !trimmed.contains("...") {
		return false;
	}
	let lower = trimmed.to_ascii_lowercase();
	OMISSION_KEYWORDS
		.iter()
		.any(|keyword| lower.contains(keyword))
}

/// Return `(line_no, excerpt)` for every omission-placeholder line in
/// `content` when `path` names a code file; empty otherwise. Line
/// numbers are 1-based over `content` and the excerpt is the trimmed
/// line.
pub(crate) fn find(path: &str, content: &str) -> Vec<(usize, String)> {
	if !is_code_path(path) {
		return Vec::new();
	}
	content
		.lines()
		.enumerate()
		.filter_map(|(index, line)| {
			is_omission_line(line).then(|| (index + 1, line.trim().to_string()))
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn detects_each_comment_family_and_bare_ellipsis() {
		let content = "\
fn a() {
\t// ... rest of file ...
\t# ... unchanged ...
\t/* ... existing code ... */
\t-- ... remaining rows ...
\t; ... same as before ...
\t// ... OMITTED ...
...
}
";
		let findings = find("src/a.rs", content);
		let lines: Vec<usize> = findings.iter().map(|(line, _)| *line).collect();
		assert_eq!(lines, vec![2, 3, 4, 5, 6, 7, 8], "findings: {findings:?}");
		assert_eq!(findings[0].1, "// ... rest of file ...");
	}

	#[test]
	fn ignores_strings_ordinary_comments_markdown_and_short_code() {
		let string_literal = "fn a() {\n\tlet s = \"// ... rest of file ...\";\n}\n";
		assert!(find("src/a.rs", string_literal).is_empty());
		let ordinary = "fn a() {\n\t// TODO: ... fix later\n}\n";
		assert!(find("src/a.rs", ordinary).is_empty());
		let markdown = "... rest of file ...\n// ... existing code ...\n";
		assert!(find("README.md", markdown).is_empty());
		assert!(find("src/a.rs", "fn f() {}\n").is_empty());
		assert!(find("notes", "... rest of file ...").is_empty());
	}

	#[test]
	fn is_deterministic() {
		let content = "// ... rest of file ...\n...\n";
		assert_eq!(find("a.rs", content), find("a.rs", content));
	}
}
