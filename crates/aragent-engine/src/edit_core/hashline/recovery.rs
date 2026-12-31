//! Stale-tag recovery by remapping anchors through unchanged lines.
//!
//! Mirrors upstream `recovery.ts`: every anchored line must map to one
//! unchanged, contiguous region of the live file and all anchors must move by a
//! single offset; then the edit is replayed on live content. Anything changed,
//! split or ambiguous fails closed so the caller can surface a mismatch.
//!
//! Portions derived from oh-my-pi hashline (MIT).

use std::collections::{HashMap, HashSet};

use similar::{DiffOp, TextDiff};

use super::{
	apply,
	budget::Budget,
	clipboard::Clipboard,
	parser::{Cursor, Edit, PasteAt},
	snapshot::{LineIntervalSet, SnapshotStore},
};
use crate::ports::CancelSignal;

const RECOVERY_EXTERNAL_WARNING: &str = "Recovered from a stale file hash using a previous read \
                                         snapshot (file changed externally between read and edit).";
const RECOVERY_SESSION_CHAIN_WARNING: &str = "Recovered from a stale file hash using an earlier \
                                              in-session snapshot (a prior edit in this session \
                                              advanced the hash).";
pub const RECOVERY_LINE_REMAP_WARNING: &str = "Recovered by remapping stale line anchors to \
                                               unchanged current lines (file changed since the \
                                               tagged read). Verify the diff matches your intent.";

#[derive(Debug)]
pub struct RecoveryResult {
	pub text:          String,
	pub first_changed: Option<u32>,
	pub warnings:      Vec<String>,
}

fn edit_anchors(edit: &Edit) -> Vec<u32> {
	match edit {
		Edit::Delete { line, .. } => vec![*line],
		Edit::Block { anchor, .. } => vec![*anchor],
		Edit::Cut { range, .. } => (range.start..=range.end).collect(),
		Edit::Paste { at, .. } => match at {
			PasteAt::Span(range) => (range.start..=range.end).collect(),
			PasteAt::Gap(Cursor::Before(line) | Cursor::After(line)) => vec![*line],
			PasteAt::Gap(_) => Vec::new(),
		},
		Edit::Insert { cursor, .. } => match cursor {
			Cursor::Before(line) | Cursor::After(line) => vec![*line],
			_ => Vec::new(),
		},
	}
}

fn collect_anchor_lines(edits: &[Edit]) -> Vec<u32> {
	edits.iter().flat_map(edit_anchors).collect()
}

/// Previous-line → current-line map over lines the diff calls equal.
fn build_line_map(previous: &str, current: &str) -> HashMap<u32, u32> {
	let diff = TextDiff::from_lines(previous, current);
	let mut map = HashMap::new();
	for op in diff.ops() {
		if let DiffOp::Equal { old_index, new_index, len } = op {
			for offset in 0..*len {
				map.insert((*old_index + offset + 1) as u32, (*new_index + offset + 1) as u32);
			}
		}
	}
	map
}

fn duplicated_values(lines: &[&str]) -> HashSet<String> {
	let mut seen = HashSet::new();
	let mut duplicated = HashSet::new();
	for line in lines {
		if !seen.insert(line.to_string()) {
			duplicated.insert(line.to_string());
		}
	}
	duplicated
}

#[derive(Clone, Copy)]
struct AnchorNeighbors {
	before: Option<u32>,
	after:  Option<u32>,
}

fn compute_anchor_neighbors(
	anchor_lines: &LineIntervalSet,
	line_count: u32,
) -> HashMap<u32, AnchorNeighbors> {
	let mut neighbors = HashMap::new();
	for &(start, last) in anchor_lines.ranges() {
		let before = (start > 1 && start - 1 <= line_count).then(|| start - 1);
		let after = last.checked_add(1).filter(|&after| after <= line_count);
		for line in start..=last {
			neighbors.insert(line, AnchorNeighbors { before, after });
		}
	}
	neighbors
}

fn validate_duplicate_context(
	line: u32,
	mapped: u32,
	neighbors: AnchorNeighbors,
	line_map: &HashMap<u32, u32>,
) -> bool {
	let mut checked = false;
	if let Some(before) = neighbors.before {
		checked = true;
		// checked_sub mirrors validate_unique_context: a stale tag
		// whose before-anchor sits further above than `mapped` must
		// reject, not panic in debug or wrap in release.
		let Some(expected) = mapped.checked_sub(line - before) else {
			return false;
		};
		if line_map.get(&before).copied() != Some(expected) {
			return false;
		}
	}
	if let Some(after) = neighbors.after {
		checked = true;
		let Some(expected) = mapped.checked_add(after - line) else {
			return false;
		};
		if line_map.get(&after).copied() != Some(expected) {
			return false;
		}
	}
	checked
}

fn validate_unique_context(
	line: u32,
	mapped: u32,
	neighbors: AnchorNeighbors,
	line_map: &HashMap<u32, u32>,
) -> bool {
	let offset = mapped as i64 - line as i64;
	let mut checked = false;
	if let Some(before) = neighbors.before {
		checked = true;
		let Some(expected) = (before as i64)
			.checked_add(offset)
			.and_then(|v| u32::try_from(v).ok())
		else {
			return false;
		};
		if line_map.get(&before).copied() != Some(expected) {
			return false;
		}
	}
	if let Some(after) = neighbors.after {
		checked = true;
		let Some(expected) = (after as i64)
			.checked_add(offset)
			.and_then(|v| u32::try_from(v).ok())
		else {
			return false;
		};
		if line_map.get(&after).copied() != Some(expected) {
			return false;
		}
	}
	checked
}

fn validate_remapped_context(
	previous: &str,
	current: &str,
	line_map: &HashMap<u32, u32>,
	edits: &[Edit],
) -> bool {
	let previous_lines: Vec<&str> = previous.split('\n').collect();
	let current_lines: Vec<&str> = current.split('\n').collect();
	let anchor_lines = LineIntervalSet::from_lines(&collect_anchor_lines(edits));
	let duplicated_previous = duplicated_values(&previous_lines);
	let duplicated_current = duplicated_values(&current_lines);
	let neighbors = compute_anchor_neighbors(&anchor_lines, previous_lines.len() as u32);

	for (line, anchors) in &neighbors {
		let Some(mapped) = line_map.get(line).copied() else {
			return false;
		};
		let previous_text = previous_lines
			.get((line - 1) as usize)
			.copied()
			.unwrap_or("");
		let current_text = current_lines
			.get((mapped - 1) as usize)
			.copied()
			.unwrap_or("");
		if !duplicated_previous.contains(previous_text) && !duplicated_current.contains(current_text)
		{
			if !validate_unique_context(*line, mapped, *anchors, line_map) {
				return false;
			}
			continue;
		}
		if !validate_duplicate_context(*line, mapped, *anchors, line_map) {
			return false;
		}
	}
	true
}

fn map_line(line_map: &HashMap<u32, u32>, line: u32, offsets: &mut Vec<i64>) -> Option<u32> {
	let mapped = line_map.get(&line).copied()?;
	offsets.push(mapped as i64 - line as i64);
	Some(mapped)
}

fn remap_edits(previous: &str, current: &str, edits: &[Edit]) -> Option<(Vec<Edit>, i64)> {
	let line_map = build_line_map(previous, current);
	if !validate_remapped_context(previous, current, &line_map, edits) {
		return None;
	}
	let mut offsets: Vec<i64> = Vec::new();
	let mut remapped = Vec::with_capacity(edits.len());

	for edit in edits {
		let mapped = match edit {
			Edit::Delete { line, line_num } => {
				let mapped = map_line(&line_map, *line, &mut offsets)?;
				Edit::Delete { line: mapped, line_num: *line_num }
			},
			Edit::Block { anchor, payloads, mode, register, line_num } => {
				let mapped = map_line(&line_map, *anchor, &mut offsets)?;
				Edit::Block {
					anchor:   mapped,
					payloads: payloads.clone(),
					mode:     *mode,
					register: register.clone(),
					line_num: *line_num,
				}
			},
			Edit::Cut { range, register, line_num } => {
				let start = map_line(&line_map, range.start, &mut offsets)?;
				let mut end = start;
				for line in range.start + 1..=range.end {
					end = map_line(&line_map, line, &mut offsets)?;
				}
				Edit::Cut {
					range:    super::parser::Range { start, end },
					register: register.clone(),
					line_num: *line_num,
				}
			},
			Edit::Paste { at, register, line_num, block_start } => {
				let mapped_start = match block_start {
					Some(start) => Some(map_line(&line_map, *start, &mut offsets)?),
					None => None,
				};
				match at {
					PasteAt::Span(range) => {
						let start = map_line(&line_map, range.start, &mut offsets)?;
						let mut end = start;
						for line in range.start + 1..=range.end {
							end = map_line(&line_map, line, &mut offsets)?;
						}
						Edit::Paste {
							at:          PasteAt::Span(super::parser::Range { start, end }),
							register:    register.clone(),
							line_num:    *line_num,
							block_start: mapped_start,
						}
					},
					PasteAt::Gap(cursor) => {
						let cursor = match cursor {
							Cursor::Before(line) => {
								Cursor::Before(map_line(&line_map, *line, &mut offsets)?)
							},
							Cursor::After(line) => {
								Cursor::After(map_line(&line_map, *line, &mut offsets)?)
							},
							other => *other,
						};
						Edit::Paste {
							at:          PasteAt::Gap(cursor),
							register:    register.clone(),
							line_num:    *line_num,
							block_start: mapped_start,
						}
					},
				}
			},
			Edit::Insert { cursor, text, line_num, replacement, block_start } => {
				let mapped_start = match block_start {
					Some(start) => Some(map_line(&line_map, *start, &mut offsets)?),
					None => None,
				};
				let cursor = match cursor {
					Cursor::Before(line) => Cursor::Before(map_line(&line_map, *line, &mut offsets)?),
					Cursor::After(line) => Cursor::After(map_line(&line_map, *line, &mut offsets)?),
					other => *other,
				};
				Edit::Insert {
					cursor,
					text: text.clone(),
					line_num: *line_num,
					replacement: *replacement,
					block_start: mapped_start,
				}
			},
		};
		remapped.push(mapped);
	}

	let first = *offsets.first()?;
	if offsets.iter().any(|offset| *offset != first) {
		return None;
	}
	Some((remapped, first))
}

/// Attempt recovery for a stale tag. `Ok(None)` means no safe path forward;
/// `Err(apply::APPLY_CANCELLED)` means the caller's token fired while
/// replaying the remapped edits.
pub fn try_recover(
	store: &SnapshotStore,
	canonical: &str,
	tag: &str,
	current: &str,
	edits: &[Edit],
	clipboard: &mut Clipboard,
	token: &CancelSignal,
	budget: &mut Budget,
) -> Result<Option<RecoveryResult>, String> {
	let Some(snapshot) = store.by_hash(canonical, tag) else {
		return Ok(None);
	};
	let head_is_snapshot = store
		.head(canonical)
		.is_some_and(|head| head.hash == snapshot.hash && head.text == snapshot.text);
	let recovery_warning = if head_is_snapshot {
		RECOVERY_EXTERNAL_WARNING
	} else {
		RECOVERY_SESSION_CHAIN_WARNING
	};

	let Some((remapped, offset)) = remap_edits(&snapshot.text, current, edits) else {
		return Ok(None);
	};
	let applied = match apply::apply_edits_checked(
		current,
		&remapped,
		clipboard,
		Some(token),
		Some(canonical),
		budget,
	) {
		Ok(applied) => applied,
		Err(message) if message == apply::APPLY_CANCELLED => return Err(message),
		Err(_) => return Ok(None),
	};
	if applied.text == current {
		return Ok(None);
	}
	let mut warnings = Vec::with_capacity(applied.warnings.len() + 1);
	warnings.push(if offset == 0 {
		recovery_warning.to_string()
	} else {
		RECOVERY_LINE_REMAP_WARNING.to_string()
	});
	warnings.extend(applied.warnings);
	Ok(Some(RecoveryResult {
		text: applied.text,
		first_changed: applied.first_changed_line,
		warnings,
	}))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn duplicate_context_underflow_rejects_without_panicking() {
		// Stale tag: anchor line 10 remapped to 5 while its before-neighbour
		// (line 2) sits 8 above it, so expected = 5 - 8 underflows.
		// checked_sub must yield None -> false, not panic or wrap.
		let neighbors = AnchorNeighbors { before: Some(2), after: None };
		let line_map = HashMap::from([(2, 1), (10, 5)]);
		assert!(!validate_duplicate_context(10, 5, neighbors, &line_map));

		// Positive control: an in-range before-neighbour still validates.
		let neighbors = AnchorNeighbors { before: Some(9), after: None };
		let line_map = HashMap::from([(9, 19), (10, 20)]);
		assert!(validate_duplicate_context(10, 20, neighbors, &line_map));
	}
}
