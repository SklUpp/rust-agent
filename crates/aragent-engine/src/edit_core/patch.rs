//! The V4A patch envelope (`*** Begin Patch` … `*** End Patch`
//! with Add / Delete / Update / optional Move sections), moved
//! from the former `tools/apply_patch.rs` implementation.
//!
//! Parsing is unchanged and strict. Application differs from the
//! legacy sequential writes in two ways: hunks are applied onto
//! [`DecodedText`] (per-line endings and the BOM are preserved
//! exactly instead of being forced to one dominant ending), and
//! sections are prepared against a [`VirtualWorkspace`] so a
//! failure in any section leaves every file untouched.

use super::{
	PrepareError, PreparedFile,
	text::DecodedText,
	r#virtual::{Probe, VirtualWorkspace},
};
use crate::{
	domain::{ApiError, Result},
	ports::CancelSignal,
};

/// Cap on file sections in one patch.
pub(crate) const MAX_PATCH_FILES: usize = 100;

const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const END_OF_FILE: &str = "*** End of File";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HunkLine {
	Context(String),
	Remove(String),
	Add(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hunk {
	pub lines:       Vec<HunkLine>,
	pub end_of_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PatchOp {
	Add { path: String, lines: Vec<String> },
	Delete { path: String },
	Update { path: String, move_to: Option<String>, hunks: Vec<Hunk> },
}

impl PatchOp {
	#[must_use]
	pub(crate) fn path(&self) -> &str {
		match self {
			Self::Add { path, .. } | Self::Delete { path } | Self::Update { path, .. } => path,
		}
	}

	/// Destination path: the move target for a moved update, else
	/// the section path.
	#[must_use]
	pub(crate) fn dest(&self) -> &str {
		match self {
			Self::Update { path, move_to: Some(dest), .. } => dest,
			other => other.path(),
		}
	}

	#[must_use]
	pub(crate) fn kind(&self) -> &'static str {
		match self {
			Self::Add { .. } => "add",
			Self::Delete { .. } => "delete",
			Self::Update { move_to: Some(_), .. } => "move",
			Self::Update { .. } => "update",
		}
	}
}

fn invalid(message: impl Into<String>) -> ApiError {
	ApiError::invalid_request(message)
}

/// Bounded one-line snippet for error messages.
fn snippet(text: &str) -> String {
	text.chars().take(80).collect()
}

fn header_path(line: &str, prefix: &str) -> Result<String> {
	let path = line[prefix.len()..].trim();
	if path.is_empty() {
		return Err(invalid(format!("missing path after {prefix}")));
	}
	Ok(path.to_string())
}

fn is_hunk_header(line: &str) -> bool {
	line == "@@" || line.starts_with("@@ ") || line.starts_with("@@\t")
}

/// Parse the envelope. Strict: envelope markers, recognized
/// section headers only, `+`-prefixed Add bodies, and hunk lines
/// prefixed ` ` / `-` / `+` (a bare empty hunk line is an empty
/// context line). `*** End of File` may terminate a hunk and
/// asserts that hunk ends at EOF; a `*** Move to:` is only
/// accepted directly after its `*** Update File:` header.
pub(crate) fn parse_patch(patch: &str) -> Result<Vec<PatchOp>> {
	if patch.contains('\0') {
		return Err(invalid("patch contains a NUL byte; only text patches can be applied"));
	}
	let all_lines: Vec<&str> = patch.lines().collect();
	let start = all_lines.iter().position(|line| !line.trim().is_empty());
	let end = all_lines.iter().rposition(|line| !line.trim().is_empty());
	let (Some(first), Some(last)) = (start, end) else {
		return Err(invalid("patch is empty"));
	};
	if all_lines[first] != BEGIN {
		return Err(invalid(format!(
			"patch must start with {BEGIN:?}, got: {}",
			snippet(all_lines[first])
		)));
	}
	if all_lines[last] != END {
		return Err(invalid(format!(
			"patch must end with {END:?}, got: {}",
			snippet(all_lines[last])
		)));
	}
	let lines = &all_lines[first + 1..last];
	let mut sections: Vec<PatchOp> = Vec::new();
	let mut index = 0usize;
	while index < lines.len() {
		let line = lines[index];
		if line.trim().is_empty() {
			index += 1;
			continue;
		}
		if line.starts_with("*** Add File:") {
			let path = header_path(line, "*** Add File:")?;
			index += 1;
			let mut body: Vec<String> = Vec::new();
			while index < lines.len() && !lines[index].starts_with("*** ") {
				let body_line = lines[index];
				let Some(content) = body_line.strip_prefix('+') else {
					return Err(invalid(format!(
						"add file {path}: line must start with '+': {}",
						snippet(body_line)
					)));
				};
				body.push(content.to_string());
				index += 1;
			}
			sections.push(PatchOp::Add { path, lines: body });
		} else if line.starts_with("*** Delete File:") {
			let path = header_path(line, "*** Delete File:")?;
			index += 1;
			if index < lines.len()
				&& !lines[index].starts_with("*** ")
				&& !lines[index].trim().is_empty()
			{
				return Err(invalid(format!(
					"delete file {path}: unexpected content line: {}",
					snippet(lines[index])
				)));
			}
			sections.push(PatchOp::Delete { path });
		} else if line.starts_with("*** Update File:") {
			let path = header_path(line, "*** Update File:")?;
			index += 1;
			let mut move_to: Option<String> = None;
			if index < lines.len() && lines[index].starts_with("*** Move to:") {
				move_to = Some(header_path(lines[index], "*** Move to:")?);
				index += 1;
			}
			let mut hunks: Vec<Hunk> = Vec::new();
			while index < lines.len() && is_hunk_header(lines[index]) {
				index += 1;
				let mut hunk_lines: Vec<HunkLine> = Vec::new();
				let mut end_of_file = false;
				while index < lines.len() {
					let hunk_line = lines[index];
					if hunk_line == END_OF_FILE {
						end_of_file = true;
						index += 1;
						break;
					}
					if hunk_line.starts_with("*** ") || is_hunk_header(hunk_line) {
						break;
					}
					let parsed = match hunk_line.chars().next() {
						Some(' ') => HunkLine::Context(hunk_line[1..].to_string()),
						Some('-') => HunkLine::Remove(hunk_line[1..].to_string()),
						Some('+') => HunkLine::Add(hunk_line[1..].to_string()),
						None => HunkLine::Context(String::new()),
						Some(other) => {
							return Err(invalid(format!(
								"update file {path}: hunk line must start with ' ', '-' or '+', got \
								 '{other}': {}",
								snippet(hunk_line)
							)));
						},
					};
					hunk_lines.push(parsed);
					index += 1;
				}
				if hunk_lines.is_empty() && !end_of_file {
					return Err(invalid(format!("update file {path}: empty hunk")));
				}
				hunks.push(Hunk { lines: hunk_lines, end_of_file });
			}
			if hunks.is_empty() && move_to.is_none() {
				return Err(invalid(format!("update file {path}: no hunks")));
			}
			sections.push(PatchOp::Update { path, move_to, hunks });
		} else if line.starts_with("*** ") {
			return Err(invalid(format!("unrecognized patch header: {}", snippet(line))));
		} else {
			return Err(invalid(format!(
				"expected a *** Add/Delete/Update File: header, got: {}",
				snippet(line)
			)));
		}
		if sections.len() > MAX_PATCH_FILES {
			return Err(invalid(format!("patch has more than {MAX_PATCH_FILES} file sections")));
		}
	}
	if sections.is_empty() {
		return Err(invalid("patch contains no file sections"));
	}
	Ok(sections)
}

/// First index at/after `cursor` where `needle` matches `lines`
/// contiguously. An empty needle (pure-insertion hunk) matches at
/// the cursor. A cursor past the last legal start never matches
/// (later hunks must not match before the previous hunk's end).
fn find_sequence(lines: &[String], needle: &[&str], cursor: usize) -> Option<usize> {
	if needle.is_empty() {
		return (cursor <= lines.len()).then_some(cursor);
	}
	if needle.len() > lines.len() {
		return None;
	}
	let max_start = lines.len() - needle.len();
	if cursor > max_start {
		return None;
	}
	(cursor..=max_start).find(|&at| {
		lines[at..at + needle.len()]
			.iter()
			.map(String::as_str)
			.eq(needle.iter().copied())
	})
}

/// Apply exact hunks (no fuzzy matching): each hunk's
/// context/remove sequence must match contiguously at/after the
/// previous hunk's end. Untouched lines keep their endings and
/// the BOM; inserted lines inherit endings per
/// [`DecodedText::splice_lines`], so mixed endings stay mixed.
pub(crate) fn apply_hunks(text: &DecodedText, hunks: &[Hunk], path: &str) -> Result<DecodedText> {
	let mut result = text.clone();
	let mut cursor = 0usize;
	for (hunk_index, hunk) in hunks.iter().enumerate() {
		let old_sequence: Vec<&str> = hunk
			.lines
			.iter()
			.filter_map(|line| match line {
				HunkLine::Context(text) | HunkLine::Remove(text) => Some(text.as_str()),
				HunkLine::Add(_) => None,
			})
			.collect();
		let new_sequence: Vec<String> = hunk
			.lines
			.iter()
			.filter_map(|line| match line {
				HunkLine::Context(text) => Some(text.clone()),
				HunkLine::Add(text) => Some(text.clone()),
				HunkLine::Remove(_) => None,
			})
			.collect();
		let lines_snapshot: Vec<String> = result.lines().to_vec();
		let Some(start) = find_sequence(&lines_snapshot, &old_sequence, cursor) else {
			let expected = old_sequence.first().copied().unwrap_or_default();
			return Err(ApiError::conflict(format!(
				"{path}: hunk {} does not match (expected near: {})",
				hunk_index + 1,
				snippet(expected)
			)));
		};
		if hunk.end_of_file && start + old_sequence.len() != lines_snapshot.len() {
			return Err(ApiError::conflict(format!(
				"{path}: hunk {} is marked {END_OF_FILE} but does not end at end of file",
				hunk_index + 1
			)));
		}
		let new_len = new_sequence.len();
		result.splice_lines(start, old_sequence.len(), new_sequence);
		cursor = start + new_len;
	}
	Ok(result)
}

/// Prepare every section against the virtual workspace in order.
/// On failure the workspace holds staged changes only; the caller
/// drops it without committing, so no file is touched.
pub(crate) async fn prepare_patch(
	vw: &mut VirtualWorkspace<'_>,
	ops: &[PatchOp],
	cancel: &CancelSignal,
) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
	let mut prepared: Vec<PreparedFile> = Vec::with_capacity(ops.len());
	for (index, op) in ops.iter().enumerate() {
		if crate::ports::is_cancelled(cancel) {
			return Err(PrepareError { index, error: ApiError::cancelled() });
		}
		let staged = prepare_op(vw, op).await;
		match staged {
			Ok(entry) => prepared.push(entry),
			Err(error) => return Err(PrepareError { index, error }),
		}
	}
	Ok(prepared)
}

async fn prepare_op(vw: &mut VirtualWorkspace<'_>, op: &PatchOp) -> Result<PreparedFile> {
	match op {
		PatchOp::Add { path, lines } => {
			let mut content = String::new();
			for line in lines {
				content.push_str(line);
				content.push('\n');
			}
			let decoded = DecodedText::decode(&content).map_err(|error| {
				ApiError::new(error.code, format!("add file {path}: {}", error.message))
			})?;
			let before = vw.after_text(path);
			vw.create(path, decoded).await?;
			Ok(PreparedFile {
				path: path.clone(),
				source_path: path.clone(),
				kind: "add",
				before,
				after: vw.after_text(path),
				new_tag: None,
			})
		},
		PatchOp::Delete { path } => {
			// Deleting needs no whole content: a too-large file
			// stages from its unloaded state and diffs against
			// empty `before` (and cannot be rolled back).
			let _ = vw.probe(path).await?;
			let before = vw.after_text(path);
			vw.delete(path).await?;
			Ok(PreparedFile {
				path: path.clone(),
				source_path: path.clone(),
				kind: "delete",
				before,
				after: String::new(),
				new_tag: None,
			})
		},
		PatchOp::Update { path, move_to, hunks } => {
			let before_decoded = match vw.probe(path).await? {
				// Refuse before any commit: a truncated read is
				// not the whole file, and rewriting it (in place
				// or at a move destination) would destroy the
				// unread tail.
				Probe::TooLarge { limit } => {
					return Err(invalid(format!(
						"{path}: file is too large to patch ({limit}-byte read cap); refusing to \
						 rewrite a truncated read"
					)));
				},
				Probe::Absent => {
					return Err(ApiError::new(
						crate::domain::ErrorCode::NotFound,
						format!("{path}: file not found"),
					));
				},
				Probe::Present => vw.load(path).await?.clone(),
			};
			let before = before_decoded.encode();
			let after_decoded = apply_hunks(&before_decoded, hunks, path)?;
			let dest = match move_to {
				Some(dest) if dest != path => {
					if vw.exists(dest).await? {
						return Err(ApiError::conflict(format!(
							"move destination already exists: {dest}"
						)));
					}
					vw.create(dest, after_decoded.clone()).await?;
					vw.set_working(path, None)?;
					dest.clone()
				},
				_ => {
					vw.set_working(path, Some(after_decoded.clone()))?;
					path.clone()
				},
			};
			Ok(PreparedFile {
				path: dest,
				source_path: path.clone(),
				kind: op.kind(),
				before,
				after: after_decoded.encode(),
				new_tag: None,
			})
		},
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use super::{
		super::r#virtual::{VirtualWorkspace, test_support::MemoryWorkspace},
		*,
	};

	fn decoded(text: &str) -> DecodedText {
		DecodedText::decode(text).expect("decode")
	}

	#[test]
	fn end_of_file_hunk_assertion_and_sequential_hunks() {
		let text = decoded("a\nb\nc\n");
		let hunks = vec![
			Hunk {
				lines:       vec![
					HunkLine::Context("a".to_string()),
					HunkLine::Remove("b".to_string()),
					HunkLine::Add("B".to_string()),
				],
				end_of_file: false,
			},
			Hunk {
				lines:       vec![HunkLine::Remove("c".to_string()), HunkLine::Add("C".to_string())],
				end_of_file: true,
			},
		];
		assert_eq!(
			apply_hunks(&text, &hunks, "f.txt")
				.expect("applies")
				.encode(),
			"a\nB\nC\n"
		);
		let bad = vec![Hunk {
			lines:       vec![HunkLine::Remove("b".to_string()), HunkLine::Add("B".to_string())],
			end_of_file: true,
		}];
		let error = apply_hunks(&text, &bad, "f.txt").expect_err("eof assertion");
		assert!(error.message.contains(END_OF_FILE), "{}", error.message);
	}

	#[test]
	fn cursor_never_matches_before_cursor() {
		let lines: Vec<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
		assert_eq!(find_sequence(&lines, &["b"], 2), None);
		assert_eq!(find_sequence(&lines, &["b"], 1), Some(1));
		assert_eq!(find_sequence(&lines, &["a"], 1), None);
		assert_eq!(find_sequence(&lines, &[], 3), None);
		assert_eq!(find_sequence(&lines, &[], 2), Some(2));
		let hunks = vec![
			Hunk {
				lines:       vec![HunkLine::Remove("a".to_string()), HunkLine::Add("A".to_string())],
				end_of_file: false,
			},
			Hunk {
				lines:       vec![
					HunkLine::Remove("a".to_string()),
					HunkLine::Add("again".to_string()),
				],
				end_of_file: false,
			},
		];
		let error = apply_hunks(&decoded("a\nb\n"), &hunks, "f.txt").expect_err("no backward match");
		assert!(error.message.contains("does not match"), "{}", error.message);
	}

	#[test]
	fn crlf_bom_and_mixed_endings_preserved_per_line() {
		let replace_two = vec![Hunk {
			lines:       vec![
				HunkLine::Context("one".to_string()),
				HunkLine::Remove("two".to_string()),
				HunkLine::Add("TWO".to_string()),
			],
			end_of_file: false,
		}];
		let crlf_out =
			apply_hunks(&decoded("one\r\ntwo\r\n"), &replace_two, "f.txt").expect("applies");
		assert_eq!(crlf_out.encode(), "one\r\nTWO\r\n");
		let bom_out =
			apply_hunks(&decoded("\u{feff}one\r\ntwo\r\n"), &replace_two, "f.txt").expect("applies");
		assert_eq!(bom_out.encode(), "\u{feff}one\r\nTWO\r\n");
		// Mixed endings stay mixed: the LF line keeps LF.
		let mixed =
			apply_hunks(&decoded("one\r\ntwo\nthree\r\n"), &replace_two, "f.txt").expect("applies");
		assert_eq!(mixed.encode(), "one\r\nTWO\nthree\r\n");
		// Pure-insertion hunk into a CRLF+BOM file takes CRLF.
		let insert = vec![Hunk {
			lines:       vec![HunkLine::Add("inserted".to_string())],
			end_of_file: false,
		}];
		let inserted = apply_hunks(&decoded("\u{feff}a\r\n"), &insert, "f.txt").expect("applies");
		assert_eq!(inserted.encode(), "\u{feff}inserted\r\na\r\n");
	}

	#[tokio::test]
	async fn prepare_failure_leaves_every_file_untouched() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("keep.txt", "original\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let cancel = rx.clone();
		let mut vw = VirtualWorkspace::new(&*workspace, rx);
		let ops = parse_patch(concat!(
			"*** Begin Patch\n",
			"*** Add File: first.txt\n",
			"+first\n",
			"*** Update File: keep.txt\n",
			"@@\n",
			" not-present\n",
			"*** Delete File: keep.txt\n",
			"*** End Patch",
		))
		.expect("parses");
		let error = prepare_patch(&mut vw, &ops, &cancel)
			.await
			.expect_err("hunk mismatch");
		assert_eq!(error.index, 1);
		// Prepare-all: the staged creation was never committed.
		assert_eq!(workspace.file_text("first.txt"), None);
		assert_eq!(workspace.file_text("keep.txt").as_deref(), Some("original\n"));
	}

	#[test]
	fn nul_in_patch_is_rejected() {
		let error = parse_patch("*** Begin Patch\n*** Add File: a.txt\n+x\0y\n*** End Patch")
			.expect_err("NUL rejected");
		assert!(error.message.contains("NUL"), "{}", error.message);
	}
}
