//! Hashline editing: the OMP-compatible anchored-section grammar
//! (`[PATH#TAG]` + `PUT`/`CUT`/`REM`/`MV`) behind the engine's edit
//! facade. The pure modules are ported from the oh-my-pi hashline
//! implementation (MIT); the adapter at the bottom of this file maps
//! them onto the engine's
//! [`VirtualWorkspace`](super::r#virtual::VirtualWorkspace) staging seam and
//! `CancelSignal`, keeping the `parse_hashline` / `prepare_hashline_sections`
//! surface the tools already use.
//!
//! Block-anchor resolution and the syntax probe run through `pi-ast`
//! with core grammars (languages without a compiled grammar degrade
//! via the donor unresolved paths; see `block` and `syntax`).
//! Seen-line enforcement is wired through the session snapshot
//! store (`ToolContext`/`EditEngine`, PR 2.5 WP-1b): reads mint
//! provenance, edits fail closed (`ErrorCode::Unavailable`) for
//! unrecorded lines when `enforce_seen_lines` is on (opt-in,
//! `false` by default). Named clipboard registers persist
//! per session (`ToolContext` map, cleared on rewind); the
//! anonymous register is batch-local. Written text preserves the
//! file's BOM and detected dominant line ending (donor behavior); a
//! mixed-ending file is normalized to that dominant ending.
//!
//! Portions derived from oh-my-pi hashline (MIT).

pub(crate) mod apply;
pub(crate) mod block;
pub(crate) mod budget;
pub(crate) mod clipboard;
pub(crate) mod hash;
pub(crate) mod mismatch;
pub(crate) mod parser;
pub(crate) mod recovery;
pub(crate) mod snapshot;
pub(crate) mod syntax;

use std::collections::{BTreeMap, BTreeSet};

pub(crate) use parser::strip_one_leading_prefix;
pub(crate) use snapshot::{Snapshot, SnapshotStore};

use super::{PrepareError, PreparedFile, text::DecodedText, r#virtual::VirtualWorkspace};
use crate::{
	domain::{ApiError, ErrorCode, Result},
	ports::CancelSignal,
};

fn invalid(message: impl Into<String>) -> ApiError {
	ApiError::invalid_request(message)
}

const HEADTAIL_DRIFT_WARNING: &str =
	"Applied the `PUT <1:`/`PUT >$:` edit despite a stale snapshot tag (file changed since your \
	 read) — head/tail position is content-independent. Re-read if the drift was unexpected.";

/// Default post-edit/stale-tag context window width
/// (`edit.hashline_post_context_lines`).
pub(crate) const DEFAULT_CONTEXT_LINES: u32 = 5;

/// One parsed hashline section: donor `PatchSection` + parsed body,
/// kept together so preparation runs the ported pipeline unchanged.
#[derive(Debug, Clone)]
pub(crate) struct HashlineSection {
	pub(crate) path:    String,
	pub(crate) tag:     Option<String>,
	pub(crate) section: parser::PatchSection,
	pub(crate) parsed:  parser::ParsedPatch,
}

/// Parse a whole hashline payload into sections. Prefix shaping is
/// the donor parser's single pass over bare body rows
/// (`strip_uniform_prefixes`); this adapter deliberately does NOT
/// strip a second time — explicit `+TEXT` rows stay literal
/// (`+3:keep` inserts `3:keep`), and a bare `2:42:hello` keeps its
/// numeric-keyed remainder after the parser's one strip. A payload
/// BOM is stripped only at the start of the whole input (section
/// splitting), never from authored body rows.
pub(crate) fn parse_hashline(input: &str) -> Result<Vec<HashlineSection>> {
	if input.contains('\0') {
		return Err(invalid("hashline input contains a NUL byte; only text can be edited"));
	}
	let sections = parser::split_patch_sections(input, None).map_err(invalid)?;
	if sections.is_empty() {
		return Err(invalid("hashline input contains no [PATH#TAG] sections"));
	}
	let mut out = Vec::with_capacity(sections.len());
	for section in sections {
		let parsed = parser::parse_section_body(&section.diff).map_err(invalid)?;
		out.push(HashlineSection {
			path: section.path.clone(),
			tag: section.file_hash.clone(),
			section,
			parsed,
		});
	}
	Ok(out)
}

/// Parse a `[PATH#TAG]` header line (already trimmed). Returns
/// `(path, uppercase_tag)` when the tag is exactly 4 hex digits.
#[must_use]
pub(crate) fn parse_section_header(line: &str) -> Option<(String, String)> {
	let inner = line.strip_prefix('[')?.strip_suffix(']')?;
	let (path, tag) = inner.split_once('#')?;
	if path.is_empty() || path.contains('[') || path.contains(']') {
		return None;
	}
	if tag.len() != 4 || !tag.bytes().all(|byte| byte.is_ascii_hexdigit()) {
		return None;
	}
	Some((path.to_string(), tag.to_ascii_uppercase()))
}

/// Whether `line` is a `[PATH#TAG]` display header.
#[must_use]
pub(crate) fn is_display_header(line: &str) -> bool {
	parser::is_display_header(line.trim())
}

/// Strip `[PATH#TAG]` display headers and uniform read line-number
/// prefixes a model copied into a write body. Returns
/// `(content, stripped?)`; non-uniform content is returned untouched
/// with `false`. Donor `stripWriteContentWithPotentialLooseHeader`
/// semantics: strict uniform pass first, then a first-line-header
/// retry.
#[must_use]
pub(crate) fn strip_write_display_prefixes(content: &str) -> (String, bool) {
	let lines: Vec<&str> = content.split('\n').collect();
	if let Some(cleaned) = strip_uniform_display_prefixes(&lines) {
		return (cleaned, true);
	}
	let Some(header_index) = lines.iter().position(|line| !line.trim().is_empty()) else {
		return (content.to_string(), false);
	};
	if !is_display_header(lines[header_index]) {
		return (content.to_string(), false);
	}
	let without_header: Vec<&str> = lines
		.iter()
		.enumerate()
		.filter(|(index, _)| *index != header_index)
		.map(|(_, line)| *line)
		.collect();
	match strip_uniform_display_prefixes(&without_header) {
		Some(cleaned) => (cleaned, true),
		None => (content.to_string(), false),
	}
}

/// Engine-facing name for [`strip_write_display_prefixes`] used by
/// the write tool; one implementation, no second copy.
#[must_use]
pub(crate) fn strip_hashline_prefixes(content: &str) -> (String, bool) {
	strip_write_display_prefixes(content)
}

/// Whether each numbered row's number is one more than the row above it.
/// `read` and `grep` count up by one and mark every skip with a blank,
/// metadata or header row, so a jump elsewhere means the numbers are
/// content (addresses in a hex dump, timestamps in a log) or a partial
/// view, not a copied display prefix (donor `prefixes.rs`).
fn numbers_count_up_by_one(lines: &[&str]) -> bool {
	let mut previous: Option<u64> = None;
	for line in lines {
		if line.is_empty() || parser::is_read_metadata_line(line) || is_display_header(line) {
			previous = None;
			continue;
		}
		let Some(number) = parser::leading_prefix_number(line) else {
			return false;
		};
		if previous.is_some_and(|previous| previous.checked_add(1) != Some(number)) {
			return false;
		}
		previous = Some(number);
	}
	true
}

fn strip_uniform_display_prefixes(lines: &[&str]) -> Option<String> {
	let mut non_empty = 0usize;
	let mut headers = 0usize;
	let mut prefixed = 0usize;
	for line in lines {
		if line.is_empty() || parser::is_read_metadata_line(line) {
			continue;
		}
		if is_display_header(line) {
			non_empty += 1;
			headers += 1;
			continue;
		}
		non_empty += 1;
		if strip_one_leading_prefix(line).is_some() {
			prefixed += 1;
		}
	}
	let content_lines = non_empty - headers;
	if content_lines == 0 || prefixed != content_lines || !numbers_count_up_by_one(lines) {
		return None;
	}
	Some(
		lines
			.iter()
			.filter(|line| !is_display_header(line) && !parser::is_read_metadata_line(line))
			.map(|line| {
				if line.is_empty() {
					String::new()
				} else {
					let mut stripped = *line;
					while let Some(rest) = strip_one_leading_prefix(stripped) {
						stripped = rest;
					}
					stripped.to_string()
				}
			})
			.collect::<Vec<_>>()
			.join("\n"),
	)
}

/// Inline cap on unseen anchor lines echoed back by the seen guard.
pub(crate) const SEEN_LINE_REVEAL_CAP: usize = 40;
/// Most rows an unseen-lines reply prints with their context; past it the
/// reply shows the unseen lines alone (donor `patcher.rs`).
pub(crate) const SEEN_LINE_REVEAL_ROW_CAP: usize = 2 * SEEN_LINE_REVEAL_CAP;
/// Per-revealed-line column cap for the seen guard.
pub(crate) const SEEN_LINE_REVEAL_MAX_COLUMNS: usize = 512;

/// A wide unseen anchor cannot be safely promoted by a column-capped reveal.
fn wide_unseen_lines_message(path: &str, unseen_lines: &[u32]) -> String {
	let ranges = format_line_ranges(unseen_lines);
	let selector = ranges.replace(", ", ",");
	format!(
		"This edit anchors to lines {ranges} of {path} that were not fully displayed. Read \
		 `{path}:{selector}:raw` for their full content, then re-issue the edit."
	)
}

/// No retained read records whether these over-cap anchor lines were shown
/// whole (process restart or store eviction), so their display may have been
/// cut.
fn unverified_wide_lines_message(path: &str, wide_lines: &[u32]) -> String {
	let ranges = format_line_ranges(wide_lines);
	let selector = ranges.replace(", ", ",");
	format!(
		"This edit anchors to lines {ranges} of {path}, which exceed the display column cap, and no \
		 retained read shows them in full. Read `{path}:{selector}:raw` for their full content, \
		 then re-issue the edit."
	)
}

/// Line numbers around `anchors` (±2), for in-range anchors only — donor
/// `anchored_context_lines` with `MISMATCH_CONTEXT = 2`.
fn anchored_context_lines(anchors: &[u32], line_count: usize) -> BTreeSet<u32> {
	let mut display = BTreeSet::new();
	for &line in anchors {
		if line < 1 || line as usize > line_count {
			continue;
		}
		let lo = line.saturating_sub(2).max(1);
		let hi = (line + 2).min(line_count as u32);
		display.extend(lo..=hi);
	}
	display
}

fn format_line_ranges(lines: &[u32]) -> String {
	let mut ranges: Vec<String> = Vec::new();
	let mut index = 0;
	while index < lines.len() {
		let start = lines[index];
		let mut end = start;
		while index + 1 < lines.len() && lines[index + 1] == end + 1 {
			index += 1;
			end = lines[index];
		}
		ranges.push(if start == end {
			start.to_string()
		} else {
			format!("{start}-{end}")
		});
		index += 1;
	}
	ranges.join(", ")
}

/// Reject an anchored edit that references a line the read which
/// minted the tag never displayed. Pure against the snapshot store.
/// Donor `assert_seen_lines` semantics:
///
/// - No retained snapshot (restart, store eviction): only over-cap anchors
///   reject — a longer line may have been cut in whatever display showed it,
///   and replacing it from a cut view drops its tail. The donor measures those
///   in bytes against the session display cap; this engine has no display-cap
///   parameter, so the 512 reveal cap doubles as it.
/// - With a snapshot, a wide unseen line hard-rejects for a `:raw` re-read
///   instead of a clipped reveal. Otherwise the reply reveals the unseen lines
///   with ±2 context (unseen lines alone past [`SEEN_LINE_REVEAL_ROW_CAP`]
///   rows) and, when nothing was truncated, records the displayed rows as seen
///   so a straight retry succeeds.
pub(crate) fn assert_seen_lines(
	store: &SnapshotStore,
	canonical: &str,
	path: &str,
	tag: &str,
	edits: &[parser::Edit],
	normalized: &str,
) -> std::result::Result<(), String> {
	let anchors = parser::collect_anchor_lines(edits);
	let Some(snapshot) = store.by_content(canonical, normalized) else {
		let source_lines: Vec<&str> = normalized.split('\n').collect();
		let wide: Vec<u32> = anchors
			.into_iter()
			.filter(|&line| {
				usize::try_from(line)
					.ok()
					.and_then(|n| n.checked_sub(1))
					.and_then(|index| source_lines.get(index))
					.is_some_and(|text| text.chars().count() > SEEN_LINE_REVEAL_MAX_COLUMNS)
			})
			.collect();
		return if wide.is_empty() {
			Ok(())
		} else {
			Err(unverified_wide_lines_message(path, &wide))
		};
	};
	let Some(seen) = snapshot.seen_lines.as_ref().filter(|seen| !seen.is_empty()) else {
		return Ok(());
	};
	let unseen: Vec<u32> = anchors
		.into_iter()
		.filter(|line| !seen.contains(*line))
		.collect();
	if unseen.is_empty() {
		return Ok(());
	}
	let source_lines: Vec<&str> = snapshot.text.split('\n').collect();
	let source_at = |line: u32| {
		usize::try_from(line)
			.ok()
			.and_then(|n| n.checked_sub(1))
			.and_then(|index| source_lines.get(index).copied())
	};
	if unseen.iter().any(|&line| {
		source_at(line).is_some_and(|text| text.chars().count() > SEEN_LINE_REVEAL_MAX_COLUMNS)
	}) {
		return Err(wide_unseen_lines_message(path, &unseen));
	}
	let truncated =
		unseen.len() > SEEN_LINE_REVEAL_CAP || unseen.iter().any(|&line| source_at(line).is_none());
	let displayed: Vec<u32> = if truncated {
		unseen
			.iter()
			.take(SEEN_LINE_REVEAL_CAP)
			.copied()
			.filter(|&line| source_at(line).is_some())
			.collect()
	} else {
		let line_count = source_lines
			.len()
			.saturating_sub(usize::from(snapshot.text.ends_with('\n')));
		let mut displayed = anchored_context_lines(&unseen, line_count);
		displayed.retain(|&line| {
			source_at(line).is_some_and(|text| text.chars().count() <= SEEN_LINE_REVEAL_MAX_COLUMNS)
		});
		displayed.extend(&unseen);
		let mut displayed: Vec<u32> = displayed.into_iter().collect();
		if displayed.len() > SEEN_LINE_REVEAL_ROW_CAP {
			displayed.retain(|line| unseen.binary_search(line).is_ok());
		}
		displayed
	};
	let revealed: Vec<(u32, String)> = displayed
		.iter()
		.filter_map(|&line| source_at(line).map(|text| (line, text.to_string())))
		.collect();
	if !truncated {
		store.record_seen_lines(canonical, tag, &displayed);
	}
	let header = format!(
		"This edit anchors to lines {} of {} that [{}#{tag}] never displayed (it showed a partial \
		 range, a search hit, or a folded summary).",
		format_line_ranges(&unseen),
		path,
		path
	);
	if revealed.is_empty() {
		return Err(format!(
			"{header} Re-read them in full first with a ranged read like `{}:{}` — it skips \
			 summarization and mints a fresh tag — then re-issue the edit.",
			path,
			format_line_ranges(&unseen).replace(", ", ",")
		));
	}
	let preview = revealed
		.iter()
		.map(|(line, text)| format!("  {line}:{text}"))
		.collect::<Vec<_>>()
		.join("\n");
	if truncated {
		return Err(format!(
			"{header} Preview of the actual file content at the first {} unseen \
			 line(s):\n{preview}\nThe range exceeds the inline preview cap — re-read the remainder \
			 with `{}:{}` before re-issuing the edit.",
			revealed.len(),
			path,
			format_line_ranges(&unseen).replace(", ", ",")
		));
	}
	Err(format!(
		"{header} Actual file content at those lines:\n{preview}\nVerify the content matches what \
		 you intend to touch, then re-issue the edit with the same `[path#tag]` header — a straight \
		 retry now succeeds without a re-read. If the content does NOT match, fix your line numbers."
	))
}

fn missing_tag_message(path: &str) -> String {
	format!(
		"Missing hashline snapshot tag for {path}; use `[{path}#tag]` from your latest read/search \
		 output. To create a new file, use the write tool."
	)
}

/// Prepare parsed sections against the virtual workspace in order.
/// Each section's tag is verified against the currently staged text;
/// a stale tag is strict-rejected unless a snapshot store is threaded
/// (recovery remap / head-tail drift — see module docs).
/// `enforce_seen_lines` fails closed with an explicit unavailable
/// error until the store is threaded through `EditEngine`.
pub(crate) async fn prepare_hashline_sections(
	vw: &mut VirtualWorkspace<'_>,
	sections: &[HashlineSection],
	enforce_seen_lines: bool,
	cancel: &CancelSignal,
	store: Option<&SnapshotStore>,
) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
	prepare_sections_inner(
		vw,
		sections,
		enforce_seen_lines,
		DEFAULT_CONTEXT_LINES,
		cancel,
		store,
		None,
		None,
	)
	.await
}

/// Like [`prepare_hashline_sections`], with the session clipboard
/// register map: named registers are loaded from it into the batch
/// fork, and on successful prepare the fork's named registers are
/// handed back in `pending_named` — the caller applies them to the
/// session map only after the workspace commit lands (donor timing:
/// registers commit after landing, never on a failed prepare). The
/// anonymous register stays batch-local.
pub(crate) async fn prepare_hashline_sections_with_registers(
	vw: &mut VirtualWorkspace<'_>,
	sections: &[HashlineSection],
	enforce_seen_lines: bool,
	cancel: &CancelSignal,
	store: Option<&SnapshotStore>,
	session_registers: &super::HashlineRegisters,
	pending_named: &mut Option<BTreeMap<String, Vec<String>>>,
) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
	prepare_sections_inner(
		vw,
		sections,
		enforce_seen_lines,
		DEFAULT_CONTEXT_LINES,
		cancel,
		store,
		Some(session_registers),
		Some(pending_named),
	)
	.await
}

/// [`prepare_hashline_sections_with_registers`] with an explicit
/// context window width for stale-tag rejection messages (clamped at
/// use to 40 lines/file).
#[allow(clippy::too_many_arguments, reason = "workspace, store, register and context seam")]
pub(crate) async fn prepare_hashline_sections_with_registers_and_context(
	vw: &mut VirtualWorkspace<'_>,
	sections: &[HashlineSection],
	enforce_seen_lines: bool,
	context_lines: u32,
	cancel: &CancelSignal,
	store: Option<&SnapshotStore>,
	session_registers: &super::HashlineRegisters,
	pending_named: &mut Option<BTreeMap<String, Vec<String>>>,
) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
	prepare_sections_inner(
		vw,
		sections,
		enforce_seen_lines,
		context_lines,
		cancel,
		store,
		Some(session_registers),
		Some(pending_named),
	)
	.await
}

async fn prepare_sections_inner(
	vw: &mut VirtualWorkspace<'_>,
	sections: &[HashlineSection],
	enforce_seen_lines: bool,
	context_lines: u32,
	cancel: &CancelSignal,
	store: Option<&SnapshotStore>,
	session_registers: Option<&super::HashlineRegisters>,
	pending_named: Option<&mut Option<BTreeMap<String, Vec<String>>>>,
) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
	if enforce_seen_lines && store.is_none() {
		return Err(PrepareError {
			index: 0,
			error: ApiError::new(
				ErrorCode::Unavailable,
				"hashline enforce_seen_lines is not available until the snapshot store lands (PR \
				 2.5); refusing to edit without seen-line provenance",
			),
		});
	}
	let initial_named = session_registers
		.map(|registers| {
			registers
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.clone()
		})
		.unwrap_or_default();
	let mut batch = clipboard::start_batch(initial_named);
	let mut budget = budget::Budget::default();
	budget
		.charge_bytes(clipboard::batch_bytes(&batch))
		.map_err(|message| PrepareError { index: 0, error: invalid(message) })?;
	let mut prepared: Vec<PreparedFile> = Vec::with_capacity(sections.len());
	for (index, section) in sections.iter().enumerate() {
		match prepare_section(
			vw,
			section,
			enforce_seen_lines,
			context_lines,
			cancel,
			store,
			&mut batch,
			&mut budget,
		)
		.await
		{
			Ok(entry) => prepared.push(entry),
			Err(error) => return Err(PrepareError { index, error }),
		}
	}
	if let (Some(registers), Some(pending_out)) = (session_registers, pending_named) {
		// Validate the session bound against a scratch copy now; the
		// real commit lands in `EditEngine::commit` after the
		// workspace commit succeeds.
		let mut scratch = registers
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone();
		clipboard::commit_batch(&batch, &mut scratch).map_err(|message| PrepareError {
			index: sections.len().saturating_sub(1),
			error: invalid(message),
		})?;
		*pending_out = Some(batch.named.clone());
	}
	Ok(prepared)
}

/// Parse then prepare a whole hashline payload.
pub(crate) async fn prepare_hashline(
	vw: &mut VirtualWorkspace<'_>,
	input: &str,
	enforce_seen_lines: bool,
	cancel: &CancelSignal,
	store: Option<&SnapshotStore>,
) -> std::result::Result<Vec<PreparedFile>, PrepareError> {
	let sections = parse_hashline(input).map_err(|error| PrepareError { index: 0, error })?;
	prepare_hashline_sections(vw, sections.as_slice(), enforce_seen_lines, cancel, store).await
}

fn stale_tag_error(
	path: &str,
	tag: &str,
	live_tag: &str,
	recognized: bool,
	context_lines: u32,
	edits: &[parser::Edit],
	normalized: &str,
) -> ApiError {
	let anchor_lines = parser::collect_anchor_lines(edits);
	let line_vec: Vec<String> = normalized.split('\n').map(str::to_string).collect();
	let line_refs: Vec<&str> = line_vec.iter().map(String::as_str).collect();
	let donor = mismatch::mismatch_message_with(
		path,
		tag,
		live_tag,
		recognized,
		&anchor_lines,
		&line_refs,
		context_lines,
	);
	ApiError::conflict(format!(
		"{path}: stale hashline tag: expected {tag}, actual {live_tag}; re-read the file and retry \
		 with the current [{path}#{live_tag}] header.\n\n{donor}"
	))
}

#[allow(clippy::too_many_arguments, reason = "workspace, store, clipboard and context seam")]
async fn prepare_section(
	vw: &mut VirtualWorkspace<'_>,
	section: &HashlineSection,
	enforce_seen_lines: bool,
	context_lines: u32,
	cancel: &CancelSignal,
	store: Option<&SnapshotStore>,
	batch: &mut clipboard::Clipboard,
	budget: &mut budget::Budget,
) -> Result<PreparedFile> {
	use parser::FileOp;
	let path = section.path.as_str();
	if section.section.interleaved && clipboard::has_clipboard_edit(&section.parsed.edits) {
		return Err(invalid(
			"`CUT`/register-`PUT` ops cannot be used in a file whose sections are interleaved with \
			 another file's: same-path sections merge into the first occurrence, which would reorder \
			 the register sequence. Keep each file's ops under ONE `[path#TAG]` header.",
		));
	}
	let tag = section
		.tag
		.clone()
		.ok_or_else(|| invalid(missing_tag_message(path)))?;
	let before_decoded = vw.load(path).await?.clone();
	let before_raw = before_decoded.encode();
	let (bom, _) = hash::strip_bom(&before_raw);
	let bom = bom.to_string();
	let line_ending = hash::detect_line_ending(&before_raw);
	let normalized = before_decoded.to_lf_string();
	let live_tag = hash::compute_file_hash(&normalized);
	let live_matches = live_tag == tag;
	let key = snapshot::snapshot_key(vw.root(), path);

	// Warnings (parse, block resolution, landing repair, recovery)
	// surface on the PreparedFile and in tool details.
	let mut warnings = section.parsed.warnings.clone();
	let stored_snapshot = store.and_then(|snapshot_store| snapshot_store.by_hash(&key, &tag));
	let recognized = stored_snapshot.is_some();
	if live_matches
		&& let Some(store) = store
		&& stored_snapshot.is_some()
		&& store.raw_status(&key, &tag, before_raw.as_bytes()) == snapshot::RawVersionStatus::Differs
	{
		return Err(ApiError::conflict(format!(
			"{path}: raw file bytes differ from the snapshot tagged [{path}#{tag}] despite a \
			 matching content tag; re-read the file and retry with the same header (a re-read \
			 refreshes the recorded raw bytes)."
		)));
	}
	let has_block = section
		.parsed
		.edits
		.iter()
		.any(|edit| matches!(edit, parser::Edit::Block { .. }));
	// Block anchors must resolve against the text they were authored on:
	// live when tags match, otherwise the stored snapshot text that recovery
	// will remap onto live content.
	let resolved = if has_block {
		let base = if live_matches {
			normalized.as_str()
		} else if let Some(snapshot) = &stored_snapshot {
			snapshot.text.as_str()
		} else {
			return Err(stale_tag_error(
				path,
				&tag,
				&live_tag,
				recognized,
				context_lines,
				&section.parsed.edits,
				&normalized,
			));
		};
		block::resolve_block_edits(section.parsed.edits.clone(), base, path, &mut warnings)
			.map_err(invalid)?
	} else {
		section.parsed.edits.clone()
	};
	clipboard::validate_sequence(&resolved, batch, budget).map_err(invalid)?;
	budget.charge_edits(resolved.len()).map_err(invalid)?;
	budget
		.charge_bytes(normalized.len() + before_raw.len())
		.map_err(invalid)?;

	let anchor_scoped = parser::has_anchor_scoped_edit(&resolved);
	let file_op = &section.parsed.file_op;

	let after_normalized: String = if !live_matches {
		if matches!(file_op, Some(FileOp::Rem)) || resolved.is_empty() {
			return Err(stale_tag_error(
				path,
				&tag,
				&live_tag,
				recognized,
				context_lines,
				&section.parsed.edits,
				&normalized,
			));
		} else if !anchor_scoped {
			// Head/tail inserts are position-stable, so a stale tag is
			// non-fatal (OMP TS 18.1.5 donor behavior); anchored edits still
			// require recovery or reject below.
			warnings.push(HEADTAIL_DRIFT_WARNING.to_string());
			apply_checked(&normalized, &resolved, batch, cancel, path, budget, &mut warnings)?
		} else if let Some(store) = store {
			match recovery::try_recover(
				store,
				&key,
				&tag,
				&normalized,
				&resolved,
				batch,
				cancel,
				budget,
			) {
				Ok(Some(recovered)) => {
					warnings.extend(recovered.warnings);
					recovered.text
				},
				Ok(None) => {
					return Err(stale_tag_error(
						path,
						&tag,
						&live_tag,
						recognized,
						context_lines,
						&section.parsed.edits,
						&normalized,
					));
				},
				Err(message) if message == apply::APPLY_CANCELLED => {
					return Err(ApiError::cancelled());
				},
				Err(message) => return Err(invalid(message)),
			}
		} else {
			return Err(stale_tag_error(
				path,
				&tag,
				&live_tag,
				recognized,
				context_lines,
				&section.parsed.edits,
				&normalized,
			));
		}
	} else if matches!(file_op, Some(FileOp::Rem)) {
		vw.set_working(path, None)?;
		return Ok(PreparedFile {
			path: path.to_string(),
			source_path: path.to_string(),
			kind: "delete",
			before: before_raw,
			after: String::new(),
			new_tag: None,
			warnings,
		});
	} else {
		if enforce_seen_lines {
			if let Some(store) = store {
				assert_seen_lines(store, &key, path, &tag, &section.parsed.edits, &normalized)
					.map_err(invalid)?;
			}
		}
		apply_checked(&normalized, &resolved, batch, cancel, path, budget, &mut warnings)?
	};

	if file_op.is_none() && after_normalized == normalized {
		return Err(invalid(format!(
			"{path}: hashline section is a no-op; refusing to report success without changes"
		)));
	}

	let restored = hash::restore_line_endings(&after_normalized, line_ending);
	let encoded = if bom.is_empty() {
		restored
	} else {
		format!("{bom}{restored}")
	};
	let after_decoded = DecodedText::decode(&encoded)
		.map_err(|error| ApiError::new(error.code, format!("{path}: {}", error.message)))?;
	let new_tag = hash::compute_file_hash(&after_normalized);

	match file_op {
		Some(FileOp::Move(dest)) => {
			if dest != path && vw.exists(dest).await? {
				return Err(ApiError::conflict(format!("move destination already exists: {dest}")));
			}
			if dest != path {
				vw.create(dest, after_decoded.clone()).await?;
				vw.set_working(path, None)?;
			} else {
				vw.set_working(path, Some(after_decoded.clone()))?;
			}
			Ok(PreparedFile {
				path: dest.clone(),
				source_path: path.to_string(),
				kind: "move",
				before: before_raw,
				after: encoded,
				new_tag: Some(new_tag),
				warnings,
			})
		},
		_ => {
			vw.set_working(path, Some(after_decoded))?;
			Ok(PreparedFile {
				path: path.to_string(),
				source_path: path.to_string(),
				kind: "hashline",
				before: before_raw,
				after: encoded,
				new_tag: Some(new_tag),
				warnings,
			})
		},
	}
}

fn apply_checked(
	normalized: &str,
	resolved: &[parser::Edit],
	batch: &mut clipboard::Clipboard,
	cancel: &CancelSignal,
	path: &str,
	budget: &mut budget::Budget,
	warnings: &mut Vec<String>,
) -> Result<String> {
	match apply::apply_edits_checked(normalized, resolved, batch, Some(cancel), Some(path), budget) {
		Ok(result) => {
			warnings.extend(result.warnings);
			Ok(result.text)
		},
		Err(message) if message == apply::APPLY_CANCELLED => Err(ApiError::cancelled()),
		Err(message) => Err(invalid(message)),
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use super::{
		super::r#virtual::{VirtualWorkspace, test_support::MemoryWorkspace},
		*,
	};

	fn tag_of(text: &str) -> String {
		hash::compute_file_hash(text)
	}

	async fn prepare_payload(
		files: &[(&str, &str)],
		payload: &str,
	) -> (Arc<MemoryWorkspace>, std::result::Result<Vec<PreparedFile>, PrepareError>) {
		let workspace = Arc::new(MemoryWorkspace::new(files));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let result = prepare_hashline(&mut vw, payload, false, &rx, None).await;
		(workspace, result)
	}

	#[tokio::test]
	async fn put_replace_cut_and_gap_inserts_apply() {
		let text = "one\ntwo\nthree\nfour\n";
		let tag = tag_of(text);
		for (ops, expected) in [
			("PUT 2.=3:\n+TWO\n+THREE\n", "one\nTWO\nTHREE\nfour\n"),
			("PUT <2:\n+inserted\n", "one\ninserted\ntwo\nthree\nfour\n"),
			("PUT >2:\n+inserted\n", "one\ntwo\ninserted\nthree\nfour\n"),
			("PUT >$:\n+inserted\n", "one\ntwo\nthree\nfour\ninserted\n"),
			("PUT 1.=1:\n+ONE\nCUT 3.=3\nPUT >4:\n+five\n", "ONE\ntwo\nfour\nfive\n"),
		] {
			let payload = format!("[f.txt#{tag}]\n{ops}");
			let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
			let prepared = result.expect("applies");
			assert_eq!(prepared[0].after, expected, "ops {ops:?}");
		}
		// CUT without register capture drops the lines.
		let payload = format!("[f.txt#{tag}]\nCUT 2.=3\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("cut applies")[0].after, "one\nfour\n");
	}

	#[tokio::test]
	async fn clipboard_cut_and_named_paste_moves_lines() {
		let text = "one\ntwo\nthree\nfour\n";
		let payload = format!("[f.txt#{}]\nCUT 2.=2 @tmp\nPUT >4 @tmp\n", tag_of(text));
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("clipboard applies")[0].after, "one\nthree\nfour\ntwo\n");
	}

	#[tokio::test]
	async fn rem_and_mv_sections_stage_delete_and_move() {
		let text = "one\ntwo\n";
		let tag = tag_of(text);
		let payload = format!("[f.txt#{tag}]\nREM\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		let prepared = result.expect("rem applies");
		assert_eq!(prepared[0].kind, "delete");
		assert_eq!(prepared[0].after, "");

		let payload = format!("[f.txt#{tag}]\nPUT 2.=2:\n+2\nMV g.txt\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		let prepared = result.expect("mv applies");
		assert_eq!(prepared[0].kind, "move");
		assert_eq!(prepared[0].path, "g.txt");
		assert_eq!(prepared[0].after, "one\n2\n");
	}

	#[tokio::test]
	async fn stale_tag_is_strict_reject_with_expected_actual_and_hint() {
		let payload = "[f.txt#0000]\nPUT 1.=1:\n+ONE\n";
		let (workspace, result) = prepare_payload(&[("f.txt", "one\ntwo\n")], payload).await;
		let error = result.expect_err("stale tag");
		assert_eq!(error.error.code, ErrorCode::Conflict);
		assert!(error.error.message.contains("expected 0000"), "{}", error.error.message);
		assert!(
			error
				.error
				.message
				.contains(&format!("actual {}", tag_of("one\ntwo\n"))),
			"{}",
			error.error.message
		);
		assert!(error.error.message.contains("re-read"), "{}", error.error.message);
		assert_eq!(workspace.file_text("f.txt").as_deref(), Some("one\ntwo\n"));
	}

	#[tokio::test]
	async fn enforce_seen_lines_fails_closed_without_store() {
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", "one\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let payload = format!("[f.txt#{}]\nPUT 1.=1:\n+ONE\n", tag_of("one\n"));
		let error = prepare_hashline(&mut vw, &payload, true, &rx, None)
			.await
			.expect_err("unavailable");
		assert_eq!(error.error.code, ErrorCode::Unavailable);
		assert!(error.error.message.contains("enforce_seen_lines"), "{}", error.error.message);
		assert_eq!(workspace.file_text("f.txt").as_deref(), Some("one\n"));
	}

	#[tokio::test]
	async fn multi_section_prepare_failure_leaves_all_files_untouched() {
		let payload =
			format!("[a.txt#{}]\nPUT 1.=1:\n+A\n[b.txt#0000]\nPUT 1.=1:\n+B\n", tag_of("a\n"));
		let (workspace, result) =
			prepare_payload(&[("a.txt", "a\n"), ("b.txt", "b\n")], &payload).await;
		let error = result.expect_err("second stale");
		assert_eq!(error.index, 1);
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("a\n"));
		assert_eq!(workspace.file_text("b.txt").as_deref(), Some("b\n"));
	}

	#[tokio::test]
	async fn payload_bom_header_consumed_and_row_bom_stays_literal() {
		let text = "one\ntwo\nthree\n";
		let tag = tag_of(text);
		// Leading BOM on the payload header is consumed; a BOM authored on
		// a body row stays part of that row's literal content.
		let payload = format!("\u{feff}[f.txt#{tag}]\nPUT 2.=2:\n+\u{feff}TWO\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("row bom stays literal")[0].after, "one\n\u{feff}TWO\nthree\n");
		// Explicit `+TEXT` rows are literal: no second prefix pass (the
		// parser's single bare-row pass is the only stripping).
		let payload = format!("[f.txt#{tag}]\nPUT 1.=2:\n+1|ONE\n+2|TWO\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("explicit rows literal")[0].after, "1|ONE\n2|TWO\nthree\n");
	}

	#[tokio::test]
	async fn block_ops_resolve_through_the_syntax_tree() {
		let text = "fn outer() {\n    one();\n}\ntail();\n";
		let tag = tag_of(text);
		// Replace the whole block anchored on its first line.
		let payload = format!("[x.rs#{tag}]\nPUT 1*:\n+fn outer() {{\n+    two();\n+}}\n");
		let (_ws, result) = prepare_payload(&[("x.rs", text)], &payload).await;
		assert_eq!(result.expect("block replace")[0].after, "fn outer() {\n    two();\n}\ntail();\n");
		// Insert after the whole block.
		let payload = format!("[x.rs#{tag}]\nPUT >1*:\n+inserted();\n");
		let (_ws, result) = prepare_payload(&[("x.rs", text)], &payload).await;
		assert_eq!(
			result.expect("insert after block")[0].after,
			"fn outer() {\n    one();\n}\ninserted();\ntail();\n"
		);
		// Cutting a block deletes through its closing line.
		let payload = format!("[x.rs#{tag}]\nCUT 1*\n");
		let (_ws, result) = prepare_payload(&[("x.rs", text)], &payload).await;
		assert_eq!(result.expect("block cut")[0].after, "tail();\n");
	}

	#[tokio::test]
	async fn stale_block_resolves_against_snapshot_then_remaps_to_live() {
		let snapshot_text = "fn outer() {\n    one();\n}\ntail();\n";
		let current = "zero\nfn outer() {\n    one();\n}\ntail();\n";
		let store = SnapshotStore::new();
		let tag = store.record("x.rs", snapshot_text, None).expect("records");
		let workspace = Arc::new(MemoryWorkspace::new(&[("x.rs", current)]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let payload = format!("[x.rs#{tag}]\nPUT 1*:\n+fn outer() {{\n+    two();\n+}}\n");
		let prepared = prepare_hashline(&mut vw, &payload, false, &rx, Some(&store))
			.await
			.expect("block resolves on snapshot and remaps");
		assert_eq!(prepared[0].after, "zero\nfn outer() {\n    two();\n}\ntail();\n");
		let workspace = Arc::new(MemoryWorkspace::new(&[("x.rs", current)]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let payload = format!("[x.rs#{tag}]\nPUT >1*:\n+inserted();\n");
		let prepared = prepare_hashline(&mut vw, &payload, false, &rx, Some(&store))
			.await
			.expect("block after-insert keeps block_start through remap");
		assert_eq!(prepared[0].after, "zero\nfn outer() {\n    one();\n}\ninserted();\ntail();\n");
	}

	#[test]
	fn seen_guard_reveals_unseen_then_records_them_seen() {
		let text = "one\ntwo\nthree\n";
		let store = SnapshotStore::new();
		let tag = store.record("f.txt", text, Some(&[1])).expect("records");
		let sections = parse_hashline(&format!("[f.txt#{tag}]\nPUT 2.=2:\n+TWO\n")).expect("parses");
		let error =
			assert_seen_lines(&store, "f.txt", "f.txt", &tag, &sections[0].parsed.edits, text)
				.expect_err("line 2 unseen");
		assert!(error.contains("two"), "{error}");
		// The reveal carries ±2 context rows around the unseen line.
		assert!(error.contains("one"), "context above revealed: {error}");
		assert!(error.contains("three"), "context below revealed: {error}");
		// The reveal recorded line 2 (plus its ±2 context rows) as seen,
		// merged with the initially seen line 1 into one interval.
		let seen = store.head("f.txt").expect("head").seen_lines.expect("seen");
		assert_eq!(seen.ranges(), &[(1, 3)]);
		assert_seen_lines(&store, "f.txt", "f.txt", &tag, &sections[0].parsed.edits, text)
			.expect("retry after reveal passes");
		// Context rows were recorded too: line 3 anchored nothing in the
		// first edit, but the reveal displayed it whole.
		let context_sections =
			parse_hashline(&format!("[f.txt#{tag}]\nPUT 3.=3:\n+THREE\n")).expect("parses");
		assert_seen_lines(&store, "f.txt", "f.txt", &tag, &context_sections[0].parsed.edits, text)
			.expect("context row recorded seen");
	}

	#[test]
	fn seen_guard_rejects_wide_unseen_lines_for_raw_reread() {
		let wide = "x".repeat(600);
		let text = format!("one\n{wide}\n");
		let store = SnapshotStore::new();
		let tag = store.record("f.txt", &text, Some(&[1])).expect("records");
		let sections = parse_hashline(&format!("[f.txt#{tag}]\nPUT 2.=2:\n+TWO\n")).expect("parses");
		let error =
			assert_seen_lines(&store, "f.txt", "f.txt", &tag, &sections[0].parsed.edits, &text)
				.expect_err("wide unseen line");
		assert!(error.contains("were not fully displayed"), "{error}");
		assert!(error.contains("f.txt:2:raw"), "{error}");
		assert!(!error.contains(&"x".repeat(100)), "no clipped reveal of the wide line");
		// The hard reject records nothing: the retry rejects the same way.
		let retry =
			assert_seen_lines(&store, "f.txt", "f.txt", &tag, &sections[0].parsed.edits, &text)
				.expect_err("retry still wide");
		assert!(retry.contains("were not fully displayed"), "{retry}");
	}

	#[test]
	fn seen_guard_without_snapshot_rejects_only_wide_anchors() {
		let wide = "x".repeat(600);
		let text = format!("one\n{wide}\n");
		let store = SnapshotStore::new();
		let sections = parse_hashline("[f.txt#AB12]\nPUT 2.=2:\n+TWO\n").expect("parses");
		let error =
			assert_seen_lines(&store, "f.txt", "f.txt", "AB12", &sections[0].parsed.edits, &text)
				.expect_err("wide anchor without retained read");
		assert!(error.contains("exceed the display column cap"), "{error}");
		assert!(error.contains("no retained read shows them in full"), "{error}");
		assert!(error.contains("f.txt:2:raw"), "{error}");
		// Narrow anchors pass snapshotless: nothing may have been cut.
		let sections = parse_hashline("[f.txt#AB12]\nPUT 1.=1:\n+ONE\n").expect("parses");
		assert_seen_lines(&store, "f.txt", "f.txt", "AB12", &sections[0].parsed.edits, "one\ntwo\n")
			.expect("narrow snapshotless anchors pass");
		// Column cap counts characters, not UTF-8 bytes: 300 two-byte
		// characters are 600 bytes but only 300 columns.
		let multibyte = "é".repeat(300);
		let text = format!("one\n{multibyte}\n");
		let sections = parse_hashline("[f.txt#AB12]\nPUT 2.=2:\n+TWO\n").expect("parses");
		assert_seen_lines(&store, "f.txt", "f.txt", "AB12", &sections[0].parsed.edits, &text)
			.expect("multibyte line within column cap passes snapshotless");
	}

	#[tokio::test]
	async fn recovery_remaps_stale_anchors_through_unchanged_lines() {
		let snapshot_text = "one\ntwo\nthree\n";
		let current = "zero\none\ntwo\nthree\n";
		let store = SnapshotStore::new();
		let tag = store.record("f.txt", snapshot_text, None).expect("records");
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", current)]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let payload = format!("[f.txt#{tag}]\nPUT 2.=2:\n+TWO\n");
		let prepared = prepare_hashline(&mut vw, &payload, false, &rx, Some(&store))
			.await
			.expect("recovery applies");
		assert_eq!(prepared[0].after, "zero\none\nTWO\nthree\n");
	}

	#[tokio::test]
	async fn stale_head_tail_applies_with_drift_warning_when_tag_was_issued() {
		let snapshot_text = "one\ntwo\n";
		let current = "zero\none\ntwo\n";
		let store = SnapshotStore::new();
		let tag = store.record("f.txt", snapshot_text, None).expect("records");
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", current)]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let payload = format!("[f.txt#{tag}]\nPUT >$:\n+tail\n");
		let prepared = prepare_hashline(&mut vw, &payload, false, &rx, Some(&store))
			.await
			.expect("head/tail drift applies");
		assert_eq!(prepared[0].after, "zero\none\ntwo\ntail\n");
		assert!(
			prepared[0]
				.warnings
				.iter()
				.any(|warning| warning.contains("stale snapshot tag")),
			"{:?}",
			prepared[0].warnings
		);
	}

	#[tokio::test]
	async fn stale_head_tail_without_matching_snapshot_applies_with_warning() {
		let store = SnapshotStore::new();
		let _ = store.record("f.txt", "one\ntwo\n", None).expect("records");
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", "one\ntwo\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let payload = "[f.txt#0000]\nPUT >$:\n+tail\n";
		let prepared = prepare_hashline(&mut vw, payload, false, &rx, Some(&store))
			.await
			.expect("head/tail drift applies without snapshot");
		assert_eq!(prepared[0].after, "one\ntwo\ntail\n");
		assert!(
			prepared[0]
				.warnings
				.iter()
				.any(|warning| warning.contains("stale snapshot tag")),
			"{:?}",
			prepared[0].warnings
		);
	}

	#[test]
	fn stale_recovery_propagates_cancellation() {
		let snapshot_text = "one\ntwo\nthree\n";
		let current = "zero\none\ntwo\nthree\n";
		let store = SnapshotStore::new();
		let tag = store.record("f.txt", snapshot_text, None).expect("records");
		let sections = parse_hashline(&format!("[f.txt#{tag}]\nPUT 2.=2:\n+TWO\n")).expect("parses");
		let mut clipboard = clipboard::Clipboard::default();
		let mut budget = budget::Budget::default();
		let (_tx, rx) = tokio::sync::watch::channel(true);
		let error = recovery::try_recover(
			&store,
			"f.txt",
			&tag,
			current,
			&sections[0].parsed.edits,
			&mut clipboard,
			&rx,
			&mut budget,
		)
		.expect_err("cancelled recovery");
		assert_eq!(error, apply::APPLY_CANCELLED);
	}

	#[tokio::test]
	async fn bom_and_crlf_are_preserved_on_write() {
		let text = "\u{feff}one\r\ntwo\r\n";
		let payload = format!("[f.txt#{}]\nPUT 1.=1:\n+ONE\n", tag_of("one\ntwo\n"));
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		let prepared = result.expect("crlf edit applies");
		assert_eq!(prepared[0].after, "\u{feff}ONE\r\ntwo\r\n");
		assert_eq!(prepared[0].new_tag.as_deref(), Some(tag_of("ONE\ntwo\n").as_str()));
	}

	#[test]
	fn strip_hashline_prefixes_uniform_header_and_nonuniform() {
		let (out, stripped) = strip_write_display_prefixes("1|foo\n2|bar\n");
		assert!(stripped);
		assert_eq!(out, "foo\nbar\n");
		let (out, stripped) = strip_hashline_prefixes("[a.txt#AB12]\n1|foo\n2|bar\n");
		assert!(stripped);
		assert_eq!(out, "foo\nbar\n");
		let (out, stripped) = strip_hashline_prefixes(">> 1|foo\n+2: bar\n");
		assert!(stripped);
		assert_eq!(out, "foo\n bar\n");
		let content = "1: not a prefix\nplain line\n";
		let (out, stripped) = strip_hashline_prefixes(content);
		assert!(!stripped);
		assert_eq!(out, content);
		let (out, stripped) = strip_hashline_prefixes("hello\nworld\n");
		assert!(!stripped);
		assert_eq!(out, "hello\nworld\n");
		let (out, stripped) = strip_hashline_prefixes("");
		assert!(!stripped);
		assert_eq!(out, "");
		let (out, stripped) = strip_hashline_prefixes("[a.txt#AB12]\nplain\n");
		assert!(!stripped);
		assert_eq!(out, "[a.txt#AB12]\nplain\n");
		// Blank lines inside uniform content are preserved and do not
		// break uniformity.
		let (out, stripped) = strip_hashline_prefixes("1|foo\n\n2|bar\n");
		assert!(stripped);
		assert_eq!(out, "foo\n\nbar\n");
		// Read metadata rows are ignored for uniformity and dropped.
		let (out, stripped) =
			strip_hashline_prefixes("1|foo\n[Showing lines 1-2 of 3. Use :3 to continue]\n2|bar\n");
		assert!(stripped);
		assert_eq!(out, "foo\nbar\n");
		let (out, stripped) = strip_hashline_prefixes("1:foo\n12: …\n2:bar\n");
		assert!(stripped);
		assert_eq!(out, "foo\nbar\n");
		// Numbers that do not count up by one are content (hex-dump
		// addresses), not a copied display prefix: leave them untouched.
		for content in ["1|foo\n3|bar\n", "4096|foo\n8192|bar\n", "2|foo\n1|bar\n"] {
			let (out, stripped) = strip_hashline_prefixes(content);
			assert!(!stripped, "jump must not strip: {content:?}");
			assert_eq!(out, content);
		}
		// A run may start at any number; only the +1 step matters.
		let (out, stripped) = strip_hashline_prefixes("7|foo\n8|bar\n9|baz\n");
		assert!(stripped);
		assert_eq!(out, "foo\nbar\nbaz\n");
	}

	// ── Ported upstream contract vectors (pure parse/apply) ─────────────
	const SAMPLE: &str = "line1\nline2\nline3\nline4\nline5\n";

	fn apply_diff(
		text: &str,
		diff: &str,
		path: &str,
	) -> std::result::Result<apply::ApplyResult, String> {
		let parsed = parser::parse_section_body(diff)?;
		let mut warnings = parsed.warnings.clone();
		let resolved = block::resolve_block_edits(parsed.edits, text, path, &mut warnings)?;
		let mut batch = clipboard::Clipboard::default();
		let mut budget = budget::Budget::default();
		let mut result =
			apply::apply_edits_checked(text, &resolved, &mut batch, None, Some(path), &mut budget)?;
		warnings.extend(result.warnings);
		result.warnings = warnings;
		Ok(result)
	}

	fn apply_text(text: &str, diff: &str, path: &str) -> String {
		apply_diff(text, diff, path).expect("apply").text
	}

	#[test]
	fn range_and_gap_inserts_match_upstream_text() {
		assert_eq!(apply_text(SAMPLE, "PUT 2.=3:\n+X\n+Y\n", "x.rs"), "line1\nX\nY\nline4\nline5\n");
		assert_eq!(
			apply_text(SAMPLE, "PUT <3:\n+X\n", "x.rs"),
			"line1\nline2\nX\nline3\nline4\nline5\n"
		);
		assert_eq!(
			apply_text(SAMPLE, "PUT >3:\n+X\n", "x.rs"),
			"line1\nline2\nline3\nX\nline4\nline5\n"
		);
		assert_eq!(
			apply_text(SAMPLE, "PUT <1:\n+H\n", "x.rs"),
			"H\nline1\nline2\nline3\nline4\nline5\n"
		);
		assert_eq!(
			apply_text(SAMPLE, "PUT >$:\n+T\n", "x.rs"),
			"line1\nline2\nline3\nline4\nline5\nT\n"
		);
		assert_eq!(apply_text("", "PUT <1:\n+H\n", "x.rs"), "H");
		assert_eq!(apply_text("", "PUT >$:\n+T\n", "x.rs"), "T");
		assert_eq!(apply_text("a\nb", "PUT 2.=2:\n+X\n", "x.rs"), "a\nX");
		assert_eq!(apply_text("a\nb", "PUT >$:\n+X\n", "x.rs"), "a\nb\nX");
		assert_eq!(apply_text("a\nb\n", "PUT >$:\n+X\n", "x.rs"), "a\nb\nX\n");
		assert_eq!(apply_text("a\nb\n", "PUT <1:\n+X\n", "x.rs"), "X\na\nb\n");
	}

	#[test]
	fn first_changed_line_tracks_the_earliest_hunk() {
		let result =
			apply_diff(SAMPLE, "PUT 4.=4:\n+D\nPUT <2:\n+B\nPUT >5:\n+E\n", "x.rs").expect("apply");
		assert_eq!(result.text, "line1\nB\nline2\nline3\nD\nline5\nE\n");
		assert_eq!(result.first_changed_line, Some(2));
		assert!(result.warnings.is_empty(), "warnings: {:?}", result.warnings);
	}

	#[test]
	fn cut_and_register_pastes_follow_authored_order() {
		let mut batch = clipboard::Clipboard::default();
		let parsed = parser::parse_section_body("CUT 2.=3 @r\nPUT >$ @r\n").expect("parse");
		let result = apply::apply_edits(SAMPLE, &parsed.edits, &mut batch).expect("apply");
		assert_eq!(result.text, "line1\nline4\nline5\nline2\nline3\n");
		assert_eq!(batch.named["r"], vec!["line2".to_string(), "line3".to_string()]);

		let mut batch = clipboard::Clipboard::default();
		let parsed = parser::parse_section_body("CUT 2.=2\nPUT >5\n").expect("parse");
		let result = apply::apply_edits(SAMPLE, &parsed.edits, &mut batch).expect("apply");
		assert_eq!(result.text, "line1\nline3\nline4\nline5\nline2\n");
	}

	#[test]
	fn span_paste_replaces_the_target_range() {
		let mut batch = clipboard::Clipboard::default();
		let parsed = parser::parse_section_body("CUT 2.=2 @r\nPUT 4.=5 @r\n").expect("parse");
		let result = apply::apply_edits(SAMPLE, &parsed.edits, &mut batch).expect("apply");
		assert_eq!(result.text, "line1\nline3\nline2\n");
	}

	#[test]
	fn overlapping_hunks_are_rejected() {
		let err = apply_diff(SAMPLE, "PUT 2.=3:\n+X\nCUT 3.=4\n", "x.rs").expect_err("overlap");
		assert!(err.contains("already targeted"), "got: {err}");
	}

	#[test]
	fn empty_body_and_warnings_match_upstream() {
		let result = apply_diff(SAMPLE, "PUT 2.=3:\n", "x.rs").expect("apply");
		assert_eq!(result.text, "line1\nline4\nline5\n");
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("Interpreted an empty `PUT` body as deletion"))
		);

		let result = apply_diff(SAMPLE, "CUT 2.=2:\n", "x.rs").expect("apply");
		assert_eq!(result.text, "line1\nline3\nline4\nline5\n");
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("Ignored a trailing `:`"))
		);

		let result = apply_diff(SAMPLE, "PUT 2.=2:\n+X\n\n+Y\n", "x.rs").expect("apply");
		assert_eq!(result.text, "line1\nX\n\nY\nline3\nline4\nline5\n");
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("Auto-prefixed bare body row(s)"))
		);
	}

	#[test]
	fn literal_plus_and_bodyless_errors_are_explicit() {
		assert_eq!(
			apply_text(SAMPLE, "PUT 2.=2:\n+++weird\n", "x.rs"),
			"line1\n++weird\nline3\nline4\nline5\n"
		);

		let err = apply_diff(SAMPLE, "PUT 2.=3\n+X\n", "x.rs").expect_err("colonless body");
		assert!(err.contains("clipboard-backed"), "got: {err}");

		let err = apply_diff(SAMPLE, "PUT 2.=3\n", "x.rs").expect_err("colonless span");
		assert!(err.contains("span targets need a named register"), "got: {err}");

		let err = apply_diff(SAMPLE, "PUT >3\n", "x.rs").expect_err("empty anonymous paste");
		assert!(err.contains("Nothing to paste"), "got: {err}");

		let err = apply_diff(SAMPLE, "PUT 9.=9:\n+X\n", "x.rs").expect_err("out of range");
		assert!(err.contains("does not exist"), "got: {err}");
	}

	#[test]
	fn minus_rows_follow_the_upstream_policy() {
		let result = apply_diff(SAMPLE, "PUT 2.=3:\n- a\n- b\n", "x.md").expect("bullets");
		assert_eq!(result.text, "line1\n- a\n- b\nline4\nline5\n");
		assert!(!result.warnings.is_empty(), "bare `-` rows must surface the auto-prefix warning");

		let result =
			apply_diff(SAMPLE, "PUT 2.=3:\n-old1\n-old2\n+new1\n", "x.rs").expect("diff rows");
		assert_eq!(result.text, "line1\nnew1\nline4\nline5\n");
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("Ignored unified-diff `-old` row(s)"))
		);

		let err = apply_diff(SAMPLE, "PUT 2.=3:\n-old1\n", "x.rs").expect_err("minus-only");
		assert!(err.contains("`-` rows are not valid"), "got: {err}");
	}

	#[test]
	fn block_ops_resolve_and_single_line_blocks_are_rejected() {
		let file = "fn outer() {\n    one();\n}\ntail();\n";
		assert_eq!(
			apply_text(file, "PUT 1*:\n+fn outer() {\n+    two();\n+}\n", "x.rs"),
			"fn outer() {\n    two();\n}\ntail();\n"
		);
		assert_eq!(apply_text(file, "CUT 1*\n", "x.rs"), "tail();\n");
		// A block anchored mid-file resolves from its own first line.
		assert_eq!(
			apply_text(file, "PUT >1*:\n+inserted();\n", "x.rs"),
			"fn outer() {\n    one();\n}\ninserted();\ntail();\n"
		);
		// A one-line "block" is rejected rather than treated as a line edit.
		let err = apply_diff(file, "CUT 4*\n", "x.rs").expect_err("single-line block");
		assert!(err.contains("single-line block"), "got: {err}");
		// Unavailable grammar (compiled-out language): replace fails closed
		// with the donor unresolved diagnostic instead of panicking.
		let err =
			apply_diff(file, "PUT 1*:\n+x\n", "fixture.zzzqqq").expect_err("unavailable grammar");
		assert!(err.contains("did not resolve a syntactic block"), "got: {err}");
	}

	#[test]
	fn snapshot_store_dedups_versions_and_resolves_tags() {
		let store = SnapshotStore::new();
		let first = store.record("f.txt", "one\n", Some(&[1])).expect("record");
		assert_eq!(first, hash::compute_file_hash("one\n"));
		assert_eq!(store.record("f.txt", "one\n", Some(&[2])).expect("record"), first);
		let head = store.head("f.txt").expect("head");
		assert_eq!(head.seen_lines, Some(snapshot::LineIntervalSet::from_lines(&[1, 2])));
		assert_eq!(store.by_hash("f.txt", &first).expect("by hash").text, "one\n");
		assert_eq!(store.by_content("f.txt", "one\n").expect("by content").text, "one\n");

		for index in 0..6 {
			store
				.record("f.txt", &format!("version {index}\n"), None)
				.expect("record");
		}
		assert_eq!(store.head("f.txt").expect("head").text, "version 5\n");
		assert!(store.by_hash("f.txt", &first).is_none(), "oldest version evicted");

		store.relocate("f.txt", "moved.txt");
		assert!(store.head("f.txt").is_none());
		assert!(store.head("moved.txt").is_some());
		store.invalidate("moved.txt");
		assert!(store.head("moved.txt").is_none());
	}

	#[test]
	fn snapshot_store_refuses_files_above_the_cap() {
		let store = SnapshotStore::new();
		assert!(
			store
				.record("big.txt", &"a".repeat(snapshot::SNAPSHOT_MAX_BYTES + 1), None)
				.is_none()
		);
		assert!(store.head("big.txt").is_none());
	}

	#[tokio::test]
	async fn missing_tag_and_noop_are_reported_without_writes() {
		let text = "one\n";
		let (_ws, result) = prepare_payload(&[("f.txt", text)], "[f.txt]\nPUT 1.=1:\n+ONE\n").await;
		let error = result.expect_err("missing tag");
		assert_eq!(error.error.code, ErrorCode::InvalidRequest);
		assert!(
			error
				.error
				.message
				.contains("Missing hashline snapshot tag"),
			"{}",
			error.error.message
		);

		let payload = format!("[f.txt#{}]\nPUT 1.=1:\n+one\n", tag_of(text));
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		let error = result.expect_err("noop");
		assert!(error.error.message.contains("no-op"), "{}", error.error.message);
	}

	#[tokio::test]
	async fn elided_metadata_and_prefixed_bare_rows_are_tolerated() {
		let text = "one\ntwo\nthree\n";
		let tag = tag_of(text);
		// Copied read-output elision rows carry no ops and are ignored.
		let payload = format!("[f.txt#{tag}]\n...\nPUT 2.=2:\n+TWO\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("elided rows tolerated")[0].after, "one\nTWO\nthree\n");
		// Bare rows copied from read output shed their line-number prefixes.
		let payload = format!("[f.txt#{tag}]\nPUT 1.=2:\n1|ONE\n2|TWO\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("prefixed bare rows apply")[0].after, "ONE\nTWO\nthree\n");
	}

	#[tokio::test]
	async fn commit_applies_prepared_and_rolls_back_on_write_failure() {
		let payload = format!(
			"[a.txt#{}]\nPUT 1.=1:\n+A\n[b.txt#{}]\nPUT 1.=1:\n+B\n",
			tag_of("a\n"),
			tag_of("b\n")
		);
		// Success: prepare stages only; commit lands both files.
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "a\n"), ("b.txt", "b\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		prepare_hashline(&mut vw, &payload, false, &rx, None)
			.await
			.expect("prepare");
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("a\n"), "prepare must not write");
		let report = vw.commit().await.expect("commit");
		assert_eq!(report.applied.len(), 2);
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("A\n"));
		assert_eq!(workspace.file_text("b.txt").as_deref(), Some("B\n"));

		// Second write fails: the first file rolls back, nothing lands.
		let workspace = Arc::new(MemoryWorkspace::new(&[("a.txt", "a\n"), ("b.txt", "b\n")]));
		workspace.set_fail_write_at(Some(2));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		prepare_hashline(&mut vw, &payload, false, &rx, None)
			.await
			.expect("prepare");
		let failure = vw.commit().await.expect_err("second write fails");
		assert_eq!(failure.report.rolled_back, ["a.txt"]);
		assert_eq!(workspace.file_text("a.txt").as_deref(), Some("a\n"));
		assert_eq!(workspace.file_text("b.txt").as_deref(), Some("b\n"));
	}

	#[tokio::test]
	async fn put_after_zero_is_rejected_but_head_insert_works() {
		let text = "one\ntwo\n";
		let tag = tag_of(text);
		// `PUT >0:` is not OMP grammar (line numbers scan 1-9 first); the
		// head form is `PUT <1:`.
		let payload = format!("[f.txt#{tag}]\nPUT >0:\n+inserted\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		let error = result.expect_err("PUT >0 rejected");
		assert_eq!(error.error.code, ErrorCode::InvalidRequest);
		let payload = format!("[f.txt#{tag}]\nPUT <1:\n+inserted\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("head insert")[0].after, "inserted\none\ntwo\n");
	}

	#[test]
	fn outward_landing_slides_past_closers_and_respects_targets() {
		let file = "function f() {\n    if (x) {\n        a();\n    }\n    b();\n}\n";
		// Shallower body slides past the if-block closer.
		let result = apply_diff(file, "PUT >3:\n+    c();\n", "x.ts").expect("apply");
		assert_eq!(
			result.text,
			"function f() {\n    if (x) {\n        a();\n    }\n    c();\n    b();\n}\n"
		);
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("moved past 1 closing line to after line 4")),
			"{:?}",
			result.warnings
		);
		// Same-depth body stays literal, no warning.
		let result = apply_diff(file, "PUT >3:\n+        c();\n", "x.ts").expect("apply");
		assert_eq!(result.text.split('\n').nth(3), Some("        c();"));
		assert!(result.warnings.is_empty(), "{:?}", result.warnings);
		// Tabs file with spaces body: incomparable indentation, no shift.
		let tabs = "function f() {\n\tif (x) {\n\t\ta();\n\t}\n\tb();\n}\n";
		let result = apply_diff(tabs, "PUT >3:\n+    c();\n", "x.ts").expect("apply");
		assert_eq!(result.text.split('\n').nth(3), Some("    c();"));
		assert!(result.warnings.is_empty(), "{:?}", result.warnings);
		// Another hunk owning the closer blocks the slide.
		let result = apply_diff_no_path(file, "PUT >3:\n+    c();\nCUT 4\n").expect("apply");
		assert_eq!(
			result.text,
			"function f() {\n    if (x) {\n        a();\n    c();\n    b();\n}\n"
		);
		assert!(result.warnings.is_empty(), "{:?}", result.warnings);
		// Blank lines between anchor and closer are looked past.
		let gapped = "function f() {\n    if (x) {\n        a();\n\n    }\n    b();\n}\n";
		let result = apply_diff(gapped, "PUT >3:\n+    c();\n", "x.ts").expect("apply");
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("to after line 5")),
			"{:?}",
			result.warnings
		);
	}

	#[test]
	fn inward_landing_pulls_deeper_block_bodies_inside() {
		// Block-lowered insert whose body out-indents the closer lands inside.
		let file = "function f() {\n    afterEach(() => {\n        destroy();\n    });\n}\n";
		let result = apply_diff(file, "PUT >2*:\n+        setup();\n", "x.ts").expect("apply");
		assert_eq!(
			result.text,
			"function f() {\n    afterEach(() => {\n        destroy();\n        setup();\n    \
			 });\n}\n"
		);
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("placed inside the block, after line 3")),
			"{:?}",
			result.warnings
		);
		// Sibling-depth body stays after the block (literal contract).
		let result = apply_diff(file, "PUT >2*:\n+    cleanup();\n", "x.ts").expect("apply");
		assert_eq!(
			result.text,
			"function f() {\n    afterEach(() => {\n        destroy();\n    });\n    cleanup();\n}\n"
		);
		assert!(result.warnings.is_empty(), "{:?}", result.warnings);
	}

	#[test]
	fn opener_anchored_insert_escapes_past_the_block_when_body_claims_outside() {
		let file = "class A {\n   method() {\n      return 1;\n   }\n}\n";
		let result = apply_diff(file, "PUT >2:\n+function helper() {\n+   return 2;\n+}\n", "x.ts")
			.expect("apply");
		assert_eq!(
			result.text,
			"class A {\n   method() {\n      return 1;\n   }\n}\nfunction helper() {\n   return \
			 2;\n}\n"
		);
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("line 2 opens a block")),
			"{:?}",
			result.warnings
		);
		// A bare shallower statement is not a relocatable construct: literal.
		let result = apply_diff(file, "PUT >2:\n+let x = 1;\n", "x.ts").expect("apply");
		assert_eq!(result.text.split('\n').nth(2), Some("let x = 1;"));
		assert!(result.warnings.is_empty(), "{:?}", result.warnings);
	}

	#[test]
	fn replacement_indentation_is_restored_from_unchanged_rows() {
		let file = "fn outer() {\n    let a = 1;\n    let b = 2;\n}\n";
		let result =
			apply_diff(file, "PUT 2.=3:\n+let a = 1;\n+let b = 2;\n", "x.rs").expect("apply");
		assert_eq!(result.text, file);
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("Auto-indented a replacement body")),
			"{:?}",
			result.warnings
		);
		// Rows that actually change are not shifted.
		let result =
			apply_diff(file, "PUT 2.=3:\n+let a = 9;\n+let b = 2;\n", "x.rs").expect("apply");
		assert_eq!(result.text, "fn outer() {\nlet a = 9;\nlet b = 2;\n}\n");
		assert!(
			!result.warnings.iter().any(|w| w.contains("Auto-indented")),
			"{:?}",
			result.warnings
		);
	}

	#[test]
	fn syntax_probe_reports_clean_and_broken_code() {
		assert!(syntax::parses_cleanly("x.rs", "fn f() {}\n"));
		assert!(!syntax::parses_cleanly("x.rs", "fn f( {\n"));
		assert!(!syntax::parses_cleanly("fixture.zzzqqq", "fn f() {}\n"));
	}

	#[tokio::test]
	async fn named_registers_persist_across_calls_and_survive_failed_commits_unchanged() {
		use super::super::{EditEngine, EditSettings};
		let registers = std::sync::Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new()));
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", "one\ntwo\nthree\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		// First call captures into @tmp; registers land in the session
		// map only after the workspace commit succeeds.
		let mut engine = EditEngine::new(&*workspace, rx.clone(), EditSettings::default());
		engine.set_hashline_registers(registers.clone());
		let sections =
			parse_hashline(&format!("[f.txt#{}]\nCUT 2.=2 @tmp\n", tag_of("one\ntwo\nthree\n")))
				.expect("parse");
		engine.prepare_hashline(&sections).await.expect("capture");
		engine.commit().await.expect("commit capture");
		assert_eq!(workspace.file_text("f.txt").as_deref(), Some("one\nthree\n"));
		assert_eq!(registers.lock().unwrap().get("tmp").cloned(), Some(vec!["two".to_string()]));
		// Second call recaptures different content, but its workspace
		// commit fails: the session registers must stay unchanged.
		let workspace2 = Arc::new(MemoryWorkspace::new(&[("f.txt", "one\nthree\n")]));
		workspace2.set_fail_write_at(Some(1));
		let mut engine = EditEngine::new(&*workspace2, rx.clone(), EditSettings::default());
		engine.set_hashline_registers(registers.clone());
		let sections =
			parse_hashline(&format!("[f.txt#{}]\nCUT 2.=2 @tmp\n", tag_of("one\nthree\n")))
				.expect("parse");
		engine.prepare_hashline(&sections).await.expect("recapture");
		assert!(engine.commit().await.is_err(), "first write fails");
		assert_eq!(workspace2.file_text("f.txt").as_deref(), Some("one\nthree\n"));
		assert_eq!(
			registers.lock().unwrap().get("tmp").cloned(),
			Some(vec!["two".to_string()]),
			"failed workspace commit must not mutate session registers"
		);
		// Third call pastes the original @tmp content, proving the
		// failed recapture was discarded.
		let mut engine = EditEngine::new(&*workspace2, rx.clone(), EditSettings::default());
		engine.set_hashline_registers(registers.clone());
		let sections = parse_hashline(&format!("[f.txt#{}]\nPUT >2 @tmp\n", tag_of("one\nthree\n")))
			.expect("parse");
		engine.prepare_hashline(&sections).await.expect("paste");
		engine.commit().await.expect("commit paste");
		assert_eq!(workspace2.file_text("f.txt").as_deref(), Some("one\nthree\ntwo\n"));
	}

	fn apply_diff_no_path(
		text: &str,
		diff: &str,
	) -> std::result::Result<apply::ApplyResult, String> {
		let parsed = parser::parse_section_body(diff)?;
		let mut warnings = parsed.warnings.clone();
		let resolved = block::resolve_block_edits(parsed.edits, text, "fixture.txt", &mut warnings)?;
		let mut batch = clipboard::Clipboard::default();
		let mut result = apply::apply_edits(text, &resolved, &mut batch)?;
		warnings.extend(result.warnings);
		result.warnings = warnings;
		Ok(result)
	}

	fn boundary_repair_warnings(result: &apply::ApplyResult) -> Vec<&String> {
		result
			.warnings
			.iter()
			.filter(|w| w.contains("Auto-repaired"))
			.collect()
	}

	#[test]
	fn textual_echo_drops_duplicated_closer_and_both_edges() {
		// Single structural closer restated below the range.
		let file = "it('a', () => {\n\tsetup();\n\trun();\n});\nafter();\n";
		let result =
			apply_diff(file, "PUT 2.=3:\n+\tsetup2();\n+\trun2();\n+});\n", "x.ts").expect("apply");
		assert_eq!(result.text, "it('a', () => {\n\tsetup2();\n\trun2();\n});\nafter();\n");
		assert_eq!(boundary_repair_warnings(&result).len(), 1);
		// Leading + trailing echoes dropped together.
		let file = "func _cmd_travel_homeworld():\n\tvar destination = \
		            get_homeworld()\n\ttravel_to(destination)\n\tprint_status()\n";
		let result = apply_diff_no_path(
			file,
			"PUT 2.=3:\n+func _cmd_travel_homeworld():\n+\tvar destination = \
			 find_homeworld()\n+\ttravel_to(destination)\n+\tprint_status()\n",
		)
		.expect("apply");
		assert_eq!(
			result.text,
			"func _cmd_travel_homeworld():\n\tvar destination = \
			 find_homeworld()\n\ttravel_to(destination)\n\tprint_status()\n"
		);
		assert_eq!(boundary_repair_warnings(&result).len(), 1);
		// One-sided leading keeper echo in a multi-line rewrite.
		let result =
			apply_diff_no_path("setup();\na();\nb();\nc();\n", "PUT 3.=4:\n+a();\n+B();\n+C();\n")
				.expect("apply");
		assert_eq!(result.text, "setup();\na();\nB();\nC();\n");
		assert_eq!(boundary_repair_warnings(&result).len(), 1);
	}

	#[test]
	fn underfilled_boundary_echoes_are_rejected() {
		let err = apply_diff_no_path("a();\nb();\nc();\nkeep();\n", "PUT 2.=3:\n+B();\n+keep();\n")
			.expect_err("trailing underfilled");
		assert!(err.contains("ends by restating"), "got: {err}");
		let err = apply_diff_no_path("setup();\na();\nb();\nc();\n", "PUT 3.=4:\n+a();\n+B();\n")
			.expect_err("leading underfilled");
		assert!(err.contains("opens by restating"), "got: {err}");
	}

	#[test]
	fn annotation_echoes_drop_or_reject_by_evidence() {
		// Trailing attribute echo on a single-line range (parses either way;
		// only annotation-row evidence separates them).
		let file = "/// Unified-diff hunks with jsdiff\n/// Old doc.\n#[napi]\npub fn \
		            structured_patch_hunks() {}\n";
		let result = apply_diff(
			file,
			"PUT 2.=2:\n+/// semantics. `context` defaults to 4 like jsdiff.\n+#[napi]\n",
			"x.rs",
		)
		.expect("apply");
		assert_eq!(
			result.text,
			"/// Unified-diff hunks with jsdiff\n/// semantics. `context` defaults to 4 like \
			 jsdiff.\n#[napi]\npub fn structured_patch_hunks() {}\n"
		);
		assert_eq!(boundary_repair_warnings(&result).len(), 1);
		// Body that is nothing but the echo: reject rather than guess.
		let err =
			apply_diff("/// Old doc.\n#[napi]\npub fn f() {}\n", "PUT 1.=1:\n+#[napi]\n", "x.rs")
				.expect_err("underfilled annotation echo");
		assert!(err.contains("ends by restating"), "got: {err}");
		// Statement echoes on single-line ranges stay literal.
		let result =
			apply_diff_no_path("foo();\nold();\nbar();\n", "PUT 2.=2:\n+fresh();\n+bar();\n")
				.expect("apply");
		assert_eq!(result.text, "foo();\nfresh();\nbar();\nbar();\n");
		assert!(result.warnings.is_empty(), "{:?}", result.warnings);
	}

	#[test]
	fn syntax_essential_edges_are_retained_only_with_evidence() {
		// Deleted closer spared when the payload omits it and claims interior depth.
		let file = "const handlers = {\n\ta() {\n\t\treturn 1;\n\t},\n};\n";
		let result =
			apply_diff(file, "PUT 5.=5:\n+\tb() {\n+\t\treturn 2;\n+\t},\n", "x.ts").expect("apply");
		assert_eq!(
			result.text,
			"const handlers = {\n\ta() {\n\t\treturn 1;\n\t},\n\tb() {\n\t\treturn 2;\n\t},\n};\n"
		);
		assert_eq!(boundary_repair_warnings(&result).len(), 1);
		// Swallowed opening comment fence retained before the payload.
		let file = "class C {\n\t/**\n\t * Old summary.\n\t */\n\tmethod() {}\n}\n";
		let result =
			apply_diff(file, "PUT 2.=4:\n+\t * New summary.\n+\t */\n", "x.ts").expect("apply");
		assert_eq!(result.text, "class C {\n\t/**\n\t * New summary.\n\t */\n\tmethod() {}\n}\n");
		assert_eq!(boundary_repair_warnings(&result).len(), 1);
		// Payload at the closer's own depth claims no interior position:
		// sparing is ambiguous and rejected.
		let file = "        if (!global) {\n            handle.setDone();\n            return;\n        }\n        handle.setIdent(currentIdent());\n";
		let err =
			apply_diff(file, "PUT 4.=4:\n+        after();\n", "x.ts").expect_err("ambiguous spare");
		assert!(err.contains("selected boundary row is required"), "got: {err}");
		// Same shape with an interior-depth payload spares the closer.
		let file = "if (!global) {\n    setDone();\n    return;\n}\nafter();\n";
		let result = apply_diff(file, "PUT 4.=4:\n+    setIdent();\n", "x.ts").expect("apply");
		assert_eq!(
			result.text,
			"if (!global) {\n    setDone();\n    return;\n    setIdent();\n}\nafter();\n"
		);
		assert_eq!(boundary_repair_warnings(&result).len(), 1);
	}

	#[test]
	fn parsing_authored_results_are_never_second_guessed() {
		// Payload restating the range's final closer: authored result parses,
		// so no spare/drop repair fires and no warning is produced.
		let file = "class Foo {\n\tok();\n\t}\n}\n";
		let result =
			apply_diff(file, "PUT 1.=4:\n+class Foo {\n+\tok();\n+}\n", "x.ts").expect("apply");
		assert_eq!(result.text, "class Foo {\n\tok();\n}\n");
		assert!(result.warnings.is_empty(), "{:?}", result.warnings);
	}

	#[test]
	fn broke_parse_advisory_fires_only_when_the_edit_caused_the_break() {
		let file = "impl A {\n   fn write_all(&self) -> Result<()> {\n      let paths: Vec<_> = self\n         .entries\n         .iter()\n         .filter(|entry| !entry.is_directory())\n         .map(|entry| entry.path.clone())\n         .collect();\n      Ok(())\n   }\n\n   fn resolve_path(&self, path: Str) -> Result<Str> {\n      if matches!(self.format, Format::Tar | Format::TarGz) {\n         return tar::resolve_alias_path(&self.entries, path);\n      }\n      Ok(path)\n   }\n}\n";
		let misplaced =
			"PUT 7.=7:\n+\t\t\treturn tar::resolve_alias_path(&self.entries, path, self.limits);\n";
		let result = apply_diff(file, misplaced, "x.rs").expect("apply");
		assert!(
			result
				.text
				.contains("return tar::resolve_alias_path(&self.entries, path, self.limits);")
		);
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("introduced a syntax error near line 7")),
			"{:?}",
			result.warnings
		);
		// The same statement on its intended line: silent.
		let result = apply_diff(
			file,
			"PUT 14.=14:\n+         return tar::resolve_alias_path(&self.entries, path, \
			 self.limits);\n",
			"x.rs",
		)
		.expect("apply");
		assert!(result.warnings.is_empty(), "{:?}", result.warnings);
		// Baseline already broken: no advisory.
		let result = apply_diff_no_path(
			"impl A {\n   fn half(\n   let x = 1;\n",
			"PUT 3.=3:\n+   let x = 2;\n",
		)
		.expect("apply");
		assert!(result.warnings.is_empty(), "{:?}", result.warnings);
	}

	#[test]
	fn without_a_path_broken_results_stay_as_authored() {
		// No syntax probe evidence: the missing-closer repair cannot be
		// proven, so the authored (broken) result stands without advisory.
		let file = "const handlers = {\n\ta() {\n\t\treturn 1;\n\t},\n};\n";
		let result =
			apply_diff_no_path(file, "PUT 5.=5:\n+\tb() {\n+\t\treturn 2;\n+\t},\n").expect("apply");
		assert_eq!(
			result.text,
			"const handlers = {\n\ta() {\n\t\treturn 1;\n\t},\n\tb() {\n\t\treturn 2;\n\t},\n"
		);
		assert!(boundary_repair_warnings(&result).is_empty(), "{:?}", result.warnings);
	}

	#[tokio::test]
	async fn explicit_and_numeric_keyed_rows_survive_single_pass_stripping() {
		let text = "one\ntwo\nthree\n";
		let tag = tag_of(text);
		// `+3:keep` is a literal explicit row: inserts `3:keep` verbatim.
		let payload = format!("[f.txt#{tag}]\nPUT 1.=1:\n+3:keep\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("explicit numeric row")[0].after, "3:keep\ntwo\nthree\n");
		// Bare `2:42:hello`: the parser strips exactly one prefix, leaving
		// the numeric-keyed remainder intact (no second adapter pass).
		let payload = format!("[f.txt#{tag}]\nPUT 1.=1:\n2:42:hello\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("bare numeric-keyed row")[0].after, "42:hello\ntwo\nthree\n");
		// Bare numeric-keyed literal bodies are preserved whole.
		let payload = format!("[f.txt#{tag}]\nPUT 1.=2:\n1:42\n2:43\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("numeric literal body")[0].after, "1:42\n2:43\nthree\n");
	}

	#[tokio::test]
	async fn bracket_elision_banners_are_body_not_section_headers() {
		let text = "one\ntwo\nthree\n";
		let tag = tag_of(text);
		// Banner between the header and the ops.
		let payload = format!(
			"[f.txt#{tag}]\n[…2ln elided; re-read needed ranges with f.txt:2-3]\nPUT 1.=1:\n+ONE\n"
		);
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		assert_eq!(result.expect("banner tolerated")[0].after, "ONE\ntwo\nthree\n");
		// Banner between two file sections must not start a bogus section.
		let payload = format!(
			"[a.txt#{}]\nPUT 1.=1:\n+A\n[…1ln elided; re-read needed ranges with \
			 a.txt:1-1]\n[b.txt#{}]\nPUT 1.=1:\n+B\n",
			tag_of("a\n"),
			tag_of("b\n")
		);
		let (_ws, result) = prepare_payload(&[("a.txt", "a\n"), ("b.txt", "b\n")], &payload).await;
		let prepared = result.expect("two sections apply");
		assert_eq!(prepared.len(), 2);
		assert_eq!(prepared[0].after, "A\n");
		assert_eq!(prepared[1].after, "B\n");
	}

	#[tokio::test]
	async fn indented_header_and_hunk_rows_are_literal_content() {
		let text = "one\ntwo\n";
		let tag = tag_of(text);
		// Only a column-0 `[PATH#TAG]` starts a section and a bare `@@`
		// row is contamination; indented copies inside a hunk body are
		// literal file content (donor `input.rs`/`parser.rs` parity).
		let payload =
			format!("[f.txt#{tag}]\nPUT 1.=1:\n+  [b.txt#AB12]\n+  @@ -1,2 +1,2 @@\n  [c.txt#CD34]\n");
		let (_ws, result) = prepare_payload(&[("f.txt", text)], &payload).await;
		let prepared = result.expect("indented rows apply as content");
		assert_eq!(prepared.len(), 1, "indented header must not split a section");
		assert_eq!(prepared[0].after, "  [b.txt#AB12]\n  @@ -1,2 +1,2 @@\n  [c.txt#CD34]\ntwo\n");
	}

	#[test]
	fn nul_in_payload_is_rejected_at_parse() {
		let error = parse_hashline("[f.txt#AB12]\nPUT 1.=1:\n+bad\0row\n").expect_err("NUL rejected");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(error.message.contains("NUL"), "{}", error.message);
	}

	#[test]
	fn seen_guard_reveal_cap_truncates_at_40_and_records_nothing() {
		let text: Vec<String> = (1..=45).map(|n| format!("line{n}")).collect();
		let text = format!("{}\n", text.join("\n"));
		let store = SnapshotStore::new();
		let tag = store.record("f.txt", &text, Some(&[1])).expect("records");
		// Anchor lines 2..=42: 41 unseen lines, one over the reveal cap.
		let sections =
			parse_hashline(&format!("[f.txt#{tag}]\nPUT 2.=42:\n+REPLACED\n")).expect("parses");
		let edits = &sections[0].parsed.edits;
		let error = assert_seen_lines(&store, "f.txt", "f.txt", &tag, edits, &text)
			.expect_err("41 unseen lines truncate");
		assert!(error.contains("exceeds the inline preview cap"), "{error}");
		assert!(error.contains("line41"), "preview stops at the 40th unseen line: {error}");
		assert!(!error.contains("line42"), "41st unseen line must not be revealed: {error}");
		// Truncation records nothing: the retry fails the same way.
		let retry = assert_seen_lines(&store, "f.txt", "f.txt", &tag, edits, &text)
			.expect_err("retry still truncated");
		assert!(retry.contains("exceeds the inline preview cap"), "{retry}");
	}

	#[test]
	fn seen_guard_row_cap_drops_context_past_eighty_rows() {
		let text: Vec<String> = (1..=102).map(|n| format!("line{n}")).collect();
		let text = format!("{}\n", text.join("\n"));
		let store = SnapshotStore::new();
		let tag = store.record("f.txt", &text, Some(&[1])).expect("records");
		// Twenty unseen anchors five lines apart: with ±2 context the
		// reveal would print 100 rows, over the 80-row cap, so only the
		// unseen rows themselves are shown (and recorded).
		let mut ops = String::new();
		for line in (5..=100).step_by(5) {
			ops.push_str(&format!("PUT {line}.={line}:\n+X{line}\n"));
		}
		let sections = parse_hashline(&format!("[f.txt#{tag}]\n{ops}")).expect("parses");
		let error =
			assert_seen_lines(&store, "f.txt", "f.txt", &tag, &sections[0].parsed.edits, &text)
				.expect_err("twenty unseen lines reveal");
		assert!(error.contains("  5:line5"), "unseen row shown: {error}");
		assert!(!error.contains("  3:line3"), "context row dropped past row cap: {error}");
		assert!(!error.contains("  7:line7"), "context row dropped past row cap: {error}");
		// Only unseen rows were recorded: a context-only anchor still rejects.
		let probe = parse_hashline(&format!("[f.txt#{tag}]\nPUT 3.=3:\n+THREE\n")).expect("parses");
		assert_seen_lines(&store, "f.txt", "f.txt", &tag, &probe[0].parsed.edits, &text)
			.expect_err("context line 3 was not recorded past the row cap");
	}

	#[test]
	fn identical_range_hunks_coalesce_unless_clipboard_dependent() {
		// Identical ranges, no clipboard involvement: the earlier hunk is
		// dropped with the coalesced warning and the later payload wins.
		let result =
			apply_diff("one\ntwo\nthree\n", "PUT 2.=2:\n+SECOND\nPUT 2.=2:\n+LAST\n", "x.txt")
				.expect("coalesced apply");
		assert_eq!(result.text, "one\nLAST\nthree\n");
		assert!(
			result
				.warnings
				.iter()
				.any(|w| w.contains("same exact range; kept only the last")),
			"{:?}",
			result.warnings
		);
		// Same shape but the earlier hunk is a clipboard CUT: coalescing
		// would drop the capture, so the overlap is rejected instead.
		let err = apply_diff("one\ntwo\nthree\n", "CUT 2.=2 @r\nPUT 2.=2:\n+X\n", "x.txt")
			.expect_err("clipboard-dependent overlap");
		assert!(err.contains("already targeted"), "got: {err}");
	}

	#[test]
	fn recovery_rejects_duplicate_and_changed_context() {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let record = |store: &SnapshotStore, text: &str| store.record("f.txt", text, None).unwrap();
		let try_with = |store: &SnapshotStore, tag: &str, current: &str, diff: &str| {
			let parsed = parser::parse_section_body(diff).expect("parse");
			let mut batch = clipboard::Clipboard::default();
			let mut budget = budget::Budget::default();
			recovery::try_recover(
				store,
				"f.txt",
				tag,
				current,
				&parsed.edits,
				&mut batch,
				&rx,
				&mut budget,
			)
		};
		// Duplicated anchor line in the current text: ambiguous, no remap.
		let store = SnapshotStore::new();
		let tag = record(&store, "a\nx\nb\n");
		assert!(
			try_with(&store, &tag, "a\nx\nx\nb\n", "PUT 2.=2:\n+X\n")
				.expect("not cancelled")
				.is_none()
		);
		// Changed neighbor context: remap validation fails.
		let store = SnapshotStore::new();
		let tag = record(&store, "a\nx\nb\n");
		assert!(
			try_with(&store, &tag, "a\nx\nCHANGED\n", "PUT 2.=2:\n+X\n")
				.expect("not cancelled")
				.is_none()
		);
		// Unknown tag: nothing to recover from.
		let store = SnapshotStore::new();
		let _ = record(&store, "a\nx\nb\n");
		assert!(
			try_with(&store, "0000", "a\nx\nb\n", "PUT 2.=2:\n+X\n")
				.expect("not cancelled")
				.is_none()
		);
	}

	#[tokio::test]
	async fn same_tag_raw_drift_rejects_before_editing() {
		let raw_at_read = "one\n";
		let raw_on_disk = "one \n";
		let store = SnapshotStore::new();
		let tag = store
			.record_with_raw("f.txt", raw_at_read.as_bytes(), raw_at_read, None)
			.expect("records");
		assert_eq!(tag, tag_of(raw_on_disk), "trailing whitespace keeps the content tag");
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", raw_on_disk)]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let payload = format!("[f.txt#{tag}]\nPUT 1.=1:\n+ONE\n");
		let error = prepare_hashline(&mut vw, &payload, false, &rx, Some(&store))
			.await
			.expect_err("raw drift rejects despite matching tag");
		assert_eq!(error.error.code, ErrorCode::Conflict);
		assert!(error.error.message.contains("raw file bytes differ"), "{}", error.error.message);
		assert_eq!(workspace.file_text("f.txt").as_deref(), Some(raw_on_disk));
	}

	#[tokio::test]
	async fn matching_raw_bytes_allow_same_tag_edit() {
		let raw = "one\r\n";
		let store = SnapshotStore::new();
		let tag = store
			.record_with_raw("f.txt", raw.as_bytes(), "one\n", None)
			.expect("records");
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", raw)]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let payload = format!("[f.txt#{tag}]\nPUT 1.=1:\n+ONE\n");
		let prepared = prepare_hashline(&mut vw, &payload, false, &rx, Some(&store))
			.await
			.expect("matching raw bytes apply");
		assert_eq!(prepared[0].after, "ONE\r\n");
	}

	#[tokio::test]
	async fn unrecoverable_stale_tag_with_store_still_conflicts() {
		let store = SnapshotStore::new();
		let tag = store.record("f.txt", "a\nx\nb\n", None).expect("records");
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", "a\nx\nx\nb\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let payload = format!("[f.txt#{tag}]\nPUT 2.=2:\n+X\n");
		let error = prepare_hashline(&mut vw, &payload, false, &rx, Some(&store))
			.await
			.expect_err("duplicate anchor cannot recover");
		assert_eq!(error.error.code, ErrorCode::Conflict);
		assert!(error.error.message.contains("expected"), "{}", error.error.message);
		assert_eq!(workspace.file_text("f.txt").as_deref(), Some("a\nx\nx\nb\n"));
	}

	#[tokio::test]
	async fn stale_tag_recognition_uses_store_membership() {
		// Tag minted this session (in the store) but file moved on and
		// context changed so recovery refuses: the diagnostic must use
		// the recognized branch (bound-to-current wording), not the
		// not-from-this-session branch.
		let store = SnapshotStore::new();
		let tag = store.record("f.txt", "a\nx\nb\n", None).expect("records");
		let workspace = Arc::new(MemoryWorkspace::new(&[("f.txt", "a\nx\nCHANGED\n")]));
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut vw = VirtualWorkspace::new(&*workspace, rx.clone());
		let payload = format!("[f.txt#{tag}]\nPUT 2.=2:\n+X\n");
		let error = prepare_hashline(&mut vw, &payload, false, &rx, Some(&store))
			.await
			.expect_err("context changed");
		assert_eq!(error.error.code, ErrorCode::Conflict);
		assert!(
			error.error.message.contains("bound to"),
			"recognized branch expected: {}",
			error.error.message
		);
		assert!(
			!error.error.message.contains("not from this session")
				&& !error.error.message.contains("not current file content"),
			"unrecognized branch leaked: {}",
			error.error.message
		);
	}

	/// Compact upstream parity harness (see `fixtures/parity.json` for the
	/// adaptation/skip rationale). Each case mints the section tag from
	/// `before`, runs the full prepare pipeline, and compares the landed
	/// text (LF-normalized) or the expected error/warning substring.
	#[tokio::test]
	async fn upstream_parity_fixtures_pass() {
		let raw = include_str!("fixtures/parity.json");
		let doc: serde_json::Value = serde_json::from_str(raw).expect("parity fixture JSON parses");
		let cases = doc["cases"].as_array().expect("cases array");
		let mut ran = 0usize;
		for case in cases {
			let name = case["name"].as_str().expect("case name");
			let path = case["path"].as_str().unwrap_or("x.txt");
			let before = case["before"].as_str().expect("before");
			let input = case["input"].as_str().expect("input");
			let before_lf = hash::normalize_to_lf(before.strip_prefix('\u{feff}').unwrap_or(before));
			let tag = hash::compute_file_hash(&before_lf);
			let payload = format!("[{path}#{tag}]\n{input}");
			let (_ws, result) = prepare_payload(&[(path, before)], &payload).await;
			if let Some(expected_error) = case["expect_error_contains"].as_str() {
				let error = result.expect_err(name);
				assert!(
					error.error.message.contains(expected_error),
					"{name}: error {:?} should contain {expected_error:?}",
					error.error.message
				);
				ran += 1;
				continue;
			}
			let prepared = result
				.unwrap_or_else(|error| panic!("{name}: prepare failed: {}", error.error.message));
			assert_eq!(prepared.len(), 1, "{name}: expected exactly one prepared file");
			let expect_text = case["expect_text"].as_str().expect("expect_text");
			assert_eq!(
				hash::normalize_to_lf(&prepared[0].after),
				hash::normalize_to_lf(expect_text),
				"{name}: landed text mismatch"
			);
			if let Some(kind) = case["expect_kind"].as_str() {
				assert_eq!(prepared[0].kind, kind, "{name}: kind");
			}
			if let Some(expected_path) = case["expect_path"].as_str() {
				assert_eq!(prepared[0].path, expected_path, "{name}: path");
			}
			if let Some(warning) = case["expect_warning_contains"].as_str() {
				let joined = prepared[0].warnings.join("\n");
				assert!(
					joined.contains(warning),
					"{name}: warnings {joined:?} should contain {warning:?}"
				);
			}
			ran += 1;
		}
		assert!(ran >= 30, "parity harness ran only {ran} cases");
	}
}
