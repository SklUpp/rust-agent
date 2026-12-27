//! Decoded file text: a decoded line model that preserves the BOM
//! and each line's own ending (LF or CRLF, mixed endings included),
//! instead of normalizing the whole file to one dominant ending.
//!
//! Invariants: `lines` holds line contents without endings;
//! `eols[i]` is the ending of `lines[i]`, where `None` means "no
//! terminator" (only the final line of a file that does not end
//! with a newline, or an appended unterminated draft line).
//! Re-encoding reproduces the decoded bytes exactly, including a
//! single leading BOM. NUL bytes are rejected at decode time: the
//! edit paths only handle text files.

use crate::domain::{ApiError, Result};

/// Line ending of one decoded line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineEol {
	Lf,
	Crlf,
}

impl LineEol {
	#[must_use]
	pub(crate) const fn as_str(self) -> &'static str {
		match self {
			Self::Lf => "\n",
			Self::Crlf => "\r\n",
		}
	}
}

/// File text decoded into lines with per-line endings preserved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecodedText {
	bom:   bool,
	lines: Vec<String>,
	eols:  Vec<Option<LineEol>>,
}

impl DecodedText {
	/// Decode `text`, rejecting NUL. One leading BOM is recorded
	/// separately from the first line's content.
	pub(crate) fn decode(text: &str) -> Result<Self> {
		if text.contains('\0') {
			return Err(ApiError::invalid_request(
				"text contains a NUL byte; only text files can be edited",
			));
		}
		let (bom, body) = match text.strip_prefix('\u{feff}') {
			Some(rest) => (true, rest),
			None => (false, text),
		};
		let mut lines: Vec<String> = Vec::new();
		let mut eols: Vec<Option<LineEol>> = Vec::new();
		let mut rest = body;
		while let Some(newline) = rest.find('\n') {
			let segment = &rest[..newline];
			let (content, eol) = match segment.strip_suffix('\r') {
				Some(without_cr) => (without_cr, LineEol::Crlf),
				None => (segment, LineEol::Lf),
			};
			lines.push(content.to_string());
			eols.push(Some(eol));
			rest = &rest[newline + 1..];
		}
		if !rest.is_empty() {
			lines.push(rest.to_string());
			eols.push(None);
		}
		Ok(Self { bom, lines, eols })
	}

	/// Re-encode with the BOM and every line's own ending restored.
	#[must_use]
	pub(crate) fn encode(&self) -> String {
		let mut out = String::new();
		if self.bom {
			out.push('\u{feff}');
		}
		for (line, eol) in self.lines.iter().zip(self.eols.iter()) {
			out.push_str(line);
			if let Some(eol) = eol {
				out.push_str(eol.as_str());
			}
		}
		out
	}

	/// LF-normalized view (BOM dropped, every ending `\n`) for
	/// diffing and byte-offset arithmetic in LF space.
	#[must_use]
	pub(crate) fn to_lf_string(&self) -> String {
		let mut out = String::new();
		for (line, eol) in self.lines.iter().zip(self.eols.iter()) {
			out.push_str(line);
			if eol.is_some() {
				out.push('\n');
			}
		}
		out
	}

	/// 4-hex content tag (decision D1, the single tag algorithm):
	/// FNV-1a 32 over the normalized text — BOM stripped (by
	/// construction), trailing `[ \t\r]` trimmed per line, lines
	/// joined with `\n`, and a terminal newline is not a line —
	/// low 16 bits, uppercase (`[path#TAG]`). Stable across
	/// EOL-style, BOM, and trailing-whitespace-only changes.
	#[must_use]
	pub(crate) fn content_tag(&self) -> String {
		let mut normalized = String::new();
		for (index, line) in self.lines.iter().enumerate() {
			if index > 0 {
				normalized.push('\n');
			}
			normalized.push_str(line.trim_end_matches([' ', '\t', '\r']));
		}
		format!("{:04X}", fnv1a32(normalized.as_bytes()) & 0xffff)
	}

	#[must_use]
	pub(crate) fn lines(&self) -> &[String] {
		&self.lines
	}

	/// Set the ending of line `index` (splice fixups in `replace`).
	pub(crate) fn set_eol(&mut self, index: usize, eol: Option<LineEol>) {
		if let Some(slot) = self.eols.get_mut(index) {
			*slot = eol;
		}
	}

	/// Replace the slice `start..start + delete_count` with
	/// `new_lines`, assigning endings to the inserted lines:
	/// inserted line *i* inherits the ending of deleted line *i*
	/// when it has one; otherwise an interior inserted line takes
	/// the last deleted ending, then the preceding line's, then
	/// the following line's, then LF. A final inserted line at
	/// EOF keeps the deleted tail's termination (or, for a pure
	/// append, the previous last line's), so an unterminated file
	/// stays unterminated unless the caller splices explicitly
	/// terminated content.
	pub(crate) fn splice_lines(
		&mut self,
		start: usize,
		delete_count: usize,
		new_lines: Vec<String>,
	) {
		let start = start.min(self.lines.len());
		let delete_count = delete_count.min(self.lines.len() - start);
		let end = start + delete_count;
		let deleted_eols: Vec<Option<LineEol>> = self.eols[start..end].to_vec();
		let before_eol = if start > 0 {
			self.eols[start - 1]
		} else {
			None
		};
		let has_after = end < self.lines.len();
		let after_eol = if has_after { self.eols[end] } else { None };
		let fallback = deleted_eols
			.iter()
			.flatten()
			.last()
			.copied()
			.or(before_eol)
			.or(after_eol)
			.unwrap_or(LineEol::Lf);
		let inserted_count = new_lines.len();
		let mut new_eols: Vec<Option<LineEol>> = Vec::with_capacity(inserted_count);
		for index in 0..inserted_count {
			let deleted_same = deleted_eols.get(index).copied().flatten();
			let is_last = index + 1 == inserted_count;
			let eol = if !is_last {
				Some(deleted_same.unwrap_or(fallback))
			} else if has_after {
				Some(deleted_same.or(after_eol).unwrap_or(fallback))
			} else if delete_count > 0 {
				deleted_eols.last().copied().flatten()
			} else {
				before_eol
			};
			new_eols.push(eol);
		}
		let tail_lines: Vec<String> = self.lines.drain(start..end).collect();
		drop(tail_lines);
		self.lines.splice(start..start, new_lines);
		self.eols.splice(start..start, new_eols);
	}
}

/// FNV-1a 32-bit (offset basis `0x811C9DC5`, prime `0x0100_0193`).
#[must_use]
pub(crate) fn fnv1a32(bytes: &[u8]) -> u32 {
	let mut hash: u32 = 0x811c_9dc5;
	for byte in bytes {
		hash ^= u32::from(*byte);
		hash = hash.wrapping_mul(0x0100_0193);
	}
	hash
}

/// Split an edit payload (`old`/`new` text) into LF-normalized
/// lines. Returns the lines plus whether the payload ended with a
/// newline; the empty trailing segment after a final newline is
/// dropped (it is the terminator, not a line).
#[must_use]
pub(crate) fn payload_lines(payload_lf: &str) -> (Vec<String>, bool) {
	if payload_lf.is_empty() {
		return (Vec::new(), false);
	}
	let ends_with_newline = payload_lf.ends_with('\n');
	let mut lines: Vec<String> = payload_lf.split('\n').map(str::to_string).collect();
	if ends_with_newline {
		lines.pop();
	}
	(lines, ends_with_newline)
}

/// LF-normalize a payload: CRLF becomes LF (lone CR stays content).
#[must_use]
pub(crate) fn to_lf(payload: &str) -> String {
	payload.replace("\r\n", "\n")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn decode_encode_round_trips_mixed_endings_and_bom() {
		for text in [
			"",
			"a",
			"a\n",
			"a\nb\n",
			"a\r\nb\nc\r\n",
			"\u{feff}a\r\nb\n",
			"\n",
			"\r\n",
			"a\n\n",
			"a\nb",
			"\u{feff}",
		] {
			let decoded = DecodedText::decode(text).expect("decodes");
			assert_eq!(decoded.encode(), text, "round-trip {text:?}");
		}
		let decoded = DecodedText::decode("\u{feff}a\r\nb\nc").expect("decodes");
		assert!(decoded.bom);
		assert_eq!(decoded.lines(), ["a", "b", "c"]);
		assert_eq!(decoded.eols, [Some(LineEol::Crlf), Some(LineEol::Lf), None]);
		assert_eq!(decoded.to_lf_string(), "a\nb\nc");
	}

	#[test]
	fn nul_is_rejected() {
		let error = DecodedText::decode("a\0b").expect_err("NUL rejected");
		assert!(error.message.contains("NUL"), "{}", error.message);
	}

	#[test]
	fn content_tag_vectors_and_stability() {
		// Pinned vectors for the single D1 algorithm: FNV-1a 32
		// over normalized lines (BOM stripped, trailing [ \t\r]
		// trimmed per line, joined with \n; a terminal newline
		// is not a line), low 16 bits, uppercase.
		assert_eq!(DecodedText::decode("").expect("d").content_tag(), "9DC5");
		assert_eq!(DecodedText::decode("hello").expect("d").content_tag(), "2CAB");
		assert_eq!(DecodedText::decode("hello\n").expect("d").content_tag(), "2CAB");
		assert_eq!(DecodedText::decode("a\n").expect("d").content_tag(), "292C");
		assert_eq!(
			DecodedText::decode("one\ntwo\nthree\n")
				.expect("d")
				.content_tag(),
			"0035"
		);
		assert_eq!(DecodedText::decode("one\ntwo\n").expect("d").content_tag(), "2487");
		// CRLF vs LF and BOM do not affect the tag.
		assert_eq!(DecodedText::decode("hello\r\n").expect("d").content_tag(), "2CAB");
		assert_eq!(
			DecodedText::decode("\u{feff}hello\n")
				.expect("d")
				.content_tag(),
			"2CAB"
		);
		// Trailing-whitespace-only change does not affect the tag.
		assert_eq!(DecodedText::decode("a  \n").expect("d").content_tag(), "292C");
		assert_eq!(DecodedText::decode("a\t \r\n").expect("d").content_tag(), "292C");
		// A real change does.
		assert_ne!(
			DecodedText::decode("hello\n").expect("d").content_tag(),
			DecodedText::decode("hallo\n").expect("d").content_tag()
		);
	}

	#[test]
	fn splice_preserves_survivor_endings_and_termination() {
		// Replace a middle CRLF line: survivors keep their endings.
		let mut text = DecodedText::decode("a\nb\r\nc\n").expect("d");
		text.splice_lines(1, 1, vec!["B".to_string()]);
		assert_eq!(text.encode(), "a\nB\r\nc\n");
		// Replace the unterminated tail: stays unterminated.
		let mut text = DecodedText::decode("a\nb").expect("d");
		text.splice_lines(1, 1, vec!["B".to_string(), "C".to_string()]);
		assert_eq!(text.encode(), "a\nB\nC");
		// Pure insertion into a CRLF file takes CRLF.
		let mut text = DecodedText::decode("a\r\n").expect("d");
		text.splice_lines(0, 0, vec!["inserted".to_string()]);
		assert_eq!(text.encode(), "inserted\r\na\r\n");
		// Pure append after a terminated last line terminates too.
		let mut text = DecodedText::decode("a\n").expect("d");
		text.splice_lines(1, 0, vec!["b".to_string()]);
		assert_eq!(text.encode(), "a\nb\n");
		// Deleting every line empties the text (BOM kept).
		let mut text = DecodedText::decode("\u{feff}a\n").expect("d");
		text.splice_lines(0, 1, vec![]);
		assert_eq!(text.encode(), "\u{feff}");
	}

	#[test]
	fn payload_lines_split() {
		assert_eq!(payload_lines(""), (vec![], false));
		assert_eq!(payload_lines("a"), (vec!["a".to_string()], false));
		assert_eq!(payload_lines("a\n"), (vec!["a".to_string()], true));
		assert_eq!(payload_lines("a\nb"), (vec!["a".to_string(), "b".to_string()], false));
		assert_eq!(payload_lines("\n"), (vec!["".to_string()], true));
		assert_eq!(to_lf("a\r\nb\n"), "a\nb\n");
	}
}
