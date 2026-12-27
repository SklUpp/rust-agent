//! Content-derived snapshot tags and text-shape normalization.
//!
//! Mirrors `packages/hashline/src/format.ts` and `normalize.ts`: tags are
//! `xxh32(normalizeTrailingWhitespace(text), 0) & 0xffff` formatted as four
//! uppercase hex digits.
//!
//! Portions derived from oh-my-pi hashline (MIT).

/// Number of hex characters in a content-derived tag.
pub const HASH_LENGTH: usize = 4;

fn trim_hash_line(line: &str) -> &str {
	line.trim_end_matches([' ', '\t', '\r'])
}

/// Trim trailing `[ \t\r]` from every line so CRLF files and display-trimmed
/// lines hash identically to their LF/no-trailing-space form.
pub fn normalize_hash_text(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	for (index, line) in text.split('\n').enumerate() {
		if index > 0 {
			out.push('\n');
		}
		out.push_str(trim_hash_line(line));
	}
	out
}

/// Canonical content tag over `(line content, terminated)` pairs: each line
/// has trailing `[ \t\r]` trimmed, a terminated line contributes `\n`, and
/// `xxh32(normalized, 0) & 0xffff` is formatted as four uppercase hex digits.
/// Shared by [`compute_file_hash`] (raw/disk text) and
/// `DecodedText::content_tag` so both paths mint identical tags.
pub fn compute_lines_hash<'a>(lines: impl IntoIterator<Item = (&'a str, bool)>) -> String {
	use std::hash::Hasher as _;
	let mut hasher = xxhash_rust::xxh32::Xxh32::new(0);
	for (line, terminated) in lines {
		hasher.write(trim_hash_line(line).as_bytes());
		if terminated {
			hasher.write(b"\n");
		}
	}
	let value = hasher.digest() & 0xffff;
	format!("{value:04X}")
}

/// 4-hex content tag carried by a hashline section header.
pub fn compute_file_hash(text: &str) -> String {
	compute_lines_hash(
		text
			.split_inclusive('\n')
			.map(|segment| match segment.strip_suffix('\n') {
				Some(line) => (line, true),
				None => (segment, false),
			}),
	)
}

/// First line-ending style in `content`; LF when neither style is present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
	Lf,
	Crlf,
}

pub fn detect_line_ending(content: &str) -> LineEnding {
	let crlf = content.find("\r\n");
	let lf = content.find('\n');
	match (crlf, lf) {
		(Some(crlf), Some(lf)) if crlf < lf => LineEnding::Crlf,
		_ => LineEnding::Lf,
	}
}

/// Normalize every line ending to LF.
pub fn normalize_to_lf(text: &str) -> String {
	if !text.contains('\r') {
		return text.to_string();
	}
	let mut out = String::with_capacity(text.len());
	let mut chars = text.chars().peekable();
	while let Some(ch) = chars.next() {
		if ch == '\r' {
			if chars.peek() == Some(&'\n') {
				chars.next();
			}
			out.push('\n');
		} else {
			out.push(ch);
		}
	}
	out
}

/// Re-encode LF text with the requested line ending.
pub fn restore_line_endings(text: &str, ending: LineEnding) -> String {
	match ending {
		LineEnding::Lf => text.to_string(),
		LineEnding::Crlf => text.replace('\n', "\r\n"),
	}
}

/// Split a leading UTF-8 BOM from `content`.
pub fn strip_bom(content: &str) -> (&str, &str) {
	match content.strip_prefix('\u{feff}') {
		Some(rest) => ("\u{feff}", rest),
		None => ("", content),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn hash_is_stable_across_line_endings_and_trailing_space() {
		assert_eq!(compute_file_hash("a \nb\t\n"), "9A46");
		assert_eq!(compute_file_hash("a\r\nb\r\n"), "9A46");
		assert_eq!(compute_file_hash("a\nb\n"), "9A46");
		assert_eq!(compute_file_hash(""), "5D05");
	}

	#[test]
	fn line_endings_round_trip() {
		assert_eq!(detect_line_ending("a\r\nb\n"), LineEnding::Crlf);
		assert_eq!(detect_line_ending("a\nb\r\n"), LineEnding::Lf);
		assert_eq!(normalize_to_lf("a\r\nb\rc\n"), "a\nb\nc\n");
		assert_eq!(restore_line_endings("a\nb\n", LineEnding::Crlf), "a\r\nb\r\n");
	}

	#[test]
	fn tags_match_upstream_xxh32_fixtures() {
		assert_eq!(compute_file_hash(""), "5D05");
		assert_eq!(compute_file_hash("a"), "7456");
		assert_eq!(compute_file_hash("a\n"), "9585");
		assert_eq!(compute_file_hash("a\nb\n"), "9A46");
		assert_eq!(compute_file_hash("a \nb\t\n"), "9A46");
		assert_eq!(compute_file_hash("a\r\nb\r\n"), "9A46");
		assert_eq!(compute_file_hash("\u{feff}a\nb\n"), "AC6B");
		assert_eq!(compute_file_hash("  \n\n"), "AF96");
		assert_eq!(strip_bom("\u{feff}a"), ("\u{feff}", "a"));
	}

	#[test]
	fn normalize_to_lf_covers_crlf_cr_lf_empty_and_trailing_newline() {
		assert_eq!(normalize_to_lf(""), "");
		assert_eq!(normalize_to_lf("a\r\nb\r\n"), "a\nb\n");
		assert_eq!(normalize_to_lf("a\rb\r"), "a\nb\n");
		assert_eq!(normalize_to_lf("a\nb\n"), "a\nb\n");
		assert_eq!(normalize_to_lf("a\r\nb\rc\nd"), "a\nb\nc\nd");
		assert_eq!(normalize_to_lf("a\nb"), "a\nb");
		assert_eq!(normalize_to_lf("\n"), "\n");
		assert_eq!(normalize_to_lf("\r\n"), "\n");
		assert_eq!(normalize_to_lf("\r"), "\n");
	}
}
