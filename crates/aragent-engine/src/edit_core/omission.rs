//! Warn-only detector for omission placeholders (`// ... rest of
//! file ...`, bare `...`, and similar) in proposed new content.
//! Clean-room implementation; only code extensions participate so
//! prose and data files never warn.

use std::path::Path;

/// Extensions where omission placeholders are suspicious. Anything
/// else (markdown, JSON, plain text, no extension) never warns.
const CODE_EXTENSIONS: &[&str] = &[
	"rs", "kt", "java", "c", "h", "hpp", "hh", "cc", "cpp", "cs", "py", "ts", "tsx", "js", "jsx",
	"mjs", "cjs", "mts", "cts", "go", "rb", "php", "swift", "scala", "dart", "sh", "bash", "zsh",
	"sql", "css", "vue", "svelte",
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
	// Find the first comment marker outside any quoted string. The
	// marker may trail real code (`x(); // ... rest`); `;` only counts
	// as an opener at line start, never after code.
	let markers: &[&str] = if trimmed.starts_with(';') {
		COMMENT_MARKERS
	} else {
		&["//", "/*", "#", "--"]
	};
	// char_indices keeps every slice index on a char boundary even
	// with multi-byte text outside quotes. Single quotes toggle only
	// when a balanced closing quote exists later on the line, so
	// lifetimes (`&'a str`, no closing quote) never stick the scanner
	// inside a phantom string, while `'"'` literals still hide their
	// inner double quote correctly.
	let mut in_double = false;
	let mut in_single = false;
	let mut escaped = false;
	let mut marker_at: Option<usize> = None;
	for (index, ch) in trimmed.char_indices() {
		if escaped {
			escaped = false;
			continue;
		}
		if ch == '\\' && (in_single || in_double) {
			escaped = true;
			continue;
		}
		match ch {
			'"' if !in_single => in_double = !in_double,
			'\'' if !in_double && !in_single => {
				// A literal whose first character is not alphanumeric
				// or '_' (`'"'`, `'//...'`) opens whenever a closing
				// quote exists. An alphanumeric start (`'a` lifetime
				// or `'hello'` string) opens only when the closing
				// quote precedes any double quote, so a lifetime
				// followed by an apostrophe inside a later string
				// cannot pair with it into a phantom literal.
				let rest = &trimmed[index + 1..];
				let close = rest.find('\'');
				let opens = match (close, rest.chars().next()) {
					(Some(_), Some(ch)) if !ch.is_alphanumeric() && ch != '_' => true,
					(Some(close), Some(_)) => {
						// A real closing quote is followed by a
						// non-identifier char; an apostrophe inside a
						// word (`don't`) cannot close a literal.
						let after_close = rest[close + 1..].chars().next();
						rest.find('"').is_none_or(|open| close < open)
							&& after_close.is_none_or(|ch| !ch.is_alphanumeric() && ch != '_')
					},
					_ => false,
				};
				if opens {
					in_single = true;
				}
			},
			'\'' if in_single => in_single = false,
			_ if !in_single && !in_double => {
				if markers
					.iter()
					.any(|marker| trimmed[index..].starts_with(marker))
				{
					marker_at = Some(index);
					break;
				}
			},
			_ => {},
		}
	}
	let Some(marker_at) = marker_at else {
		return false;
	};
	let tail = &trimmed[marker_at..];
	if !tail.contains("...") {
		return false;
	}
	let lower = tail.to_ascii_lowercase();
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
	fn quote_aware_marker_scan() {
		// Marker inside a string literal is not a comment.
		assert!(find("a.rs", "x(); \"// ... rest of file ...\"\n").is_empty());
		// Real trailing comment after a string literal still warns.
		let findings = find("a.rs", "let s = \"x\"; // ... rest of file ...\n");
		assert_eq!(findings.len(), 1, "{findings:?}");
		// `;` after code is a statement terminator, not a comment opener.
		assert!(find("a.rs", "let x = 1; ... rest of file ...\n").is_empty());
		// Multi-byte chars outside quotes must not panic the scan.
		assert!(find("src/a.rs", "fn café() {}\n").is_empty());
		let findings = find("src/a.rs", "fn café() {} // ... rest of file ...\n");
		assert_eq!(findings.len(), 1, "{findings:?}");
		// Lifetimes must not hide a real trailing comment.
		let findings = find("src/a.rs", "fn f(x: &'a str) {} // ... rest of file ...\n");
		assert_eq!(findings.len(), 1, "{findings:?}");
		// A double quote inside a char literal must not hide it either.
		let findings = find("src/a.rs", "let q = '\"'; // ... rest of file ...\n");
		assert_eq!(findings.len(), 1, "{findings:?}");
		// Lifetime + apostrophe inside a later string must not pair.
		let findings =
			find("src/a.rs", "fn f(x: &'a str) { let s = \"it's\"; } // ... rest of file ...\n");
		assert_eq!(findings.len(), 1, "{findings:?}");
		// Apostrophe inside a trailing comment's word must not pair
		// with the lifetime quote either.
		let findings = find("src/a.rs", "fn f(x: &'a str) {} // don't ... rest of file ...\n");
		assert_eq!(findings.len(), 1, "{findings:?}");
	}

	#[test]
	fn detects_trailing_comment_after_code_and_new_extensions() {
		let content = "fn a() {}\n\tlet x = 1; // ... rest of file ...\n";
		let findings = find("src/a.swift", content);
		assert_eq!(findings.len(), 1, "{findings:?}");
		assert_eq!(findings[0].0, 2);
		assert_eq!(find("src/a.vue", "// ... unchanged ...\n").len(), 1);
	}

	#[test]
	fn is_deterministic() {
		let content = "// ... rest of file ...\n...\n";
		assert_eq!(find("a.rs", content), find("a.rs", content));
	}
}
