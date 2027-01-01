//! Pure application of parsed hashline edits to file text.
//!
//! Line numbers index the original snapshot. Materialization is
//! verbatim, but the pipeline around it is not: replacement-indentation
//! repair, after-insert landing shifts, boundary-echo normalization and
//! syntax-probe-verified boundary-variant repair may rewrite or reject
//! an authored patch (each rewrite warns).
//!
//! Divergence pin: this repair behavior follows frozen OMP TS 18.1.5
//! `apply.ts` (`repairAfterInsertLandings`,
//! `normalizeTextualBoundaryEchoes`, `repairBoundaryVariants`), which
//! *rewrites* a mis-landed or mis-boundaried patch. The later Rust donor
//! (`crates/edit/.../apply.rs`) instead applies body rows verbatim and
//! only *rejects* such patches with a suggested fix (`landing_rejection`,
//! `BoundaryFix`) — it never rewrites one. Do not "fix" one behavior
//! toward the other without a deliberate parity decision; tests here pin
//! the TS repair semantics.
//!
//! Portions derived from oh-my-pi hashline (MIT).

use std::collections::{BTreeMap, BTreeSet};

use super::{
	budget::Budget,
	clipboard::{self, Clipboard},
	parser::{Cursor, Edit},
};
use crate::ports::{CancelSignal, is_cancelled};

/// Result of applying edits to one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyResult {
	pub text:               String,
	pub first_changed_line: Option<u32>,
	pub warnings:           Vec<String>,
}

/// Apply `edits` to `text`. `clipboard` carries registers across sections of
/// one batch.
pub fn apply_edits(
	text: &str,
	edits: &[Edit],
	clipboard: &mut Clipboard,
) -> Result<ApplyResult, String> {
	let mut budget = Budget::default();
	apply_edits_checked(text, edits, clipboard, None, None, &mut budget)
}

/// Sentinel error string: the caller's cancellation token fired mid-apply.
pub const APPLY_CANCELLED: &str = "edit cancelled";

/// Like [`apply_edits`], with periodic cancellation checkpoints in the splice
/// loops so a large but legal batch cannot run to completion after a cancel.
pub fn apply_edits_checked(
	text: &str,
	edits: &[Edit],
	clipboard: &mut Clipboard,
	token: Option<&CancelSignal>,
	path: Option<&str>,
	budget: &mut Budget,
) -> Result<ApplyResult, String> {
	if token.is_some_and(is_cancelled) {
		return Err(APPLY_CANCELLED.to_string());
	}
	if edits.is_empty() {
		return Ok(ApplyResult {
			text:               text.to_string(),
			first_changed_line: None,
			warnings:           Vec::new(),
		});
	}
	// Pay for the line vector before splitting, and for cloned payloads before
	// the splice builds them. Each split line costs a `String` header too.
	let line_slots = text
		.as_bytes()
		.iter()
		.filter(|byte| **byte == b'\n')
		.count()
		+ 1;
	budget.charge_bytes(text.len() + line_slots * std::mem::size_of::<String>())?;
	let original: Vec<String> = text.split('\n').map(str::to_string).collect();
	let mut warnings = Vec::new();
	let concrete = clipboard::resolve(edits, &original, clipboard, &mut warnings, budget)?;
	budget.charge_bytes(super::parser::payload_bytes(&concrete))?;
	for edit in &concrete {
		if matches!(edit, Edit::Block { .. }) {
			return Err(
				"internal error: block edit reached the applier; resolve block anchors against file \
				 text first."
					.to_string(),
			);
		}
	}
	let mut applied = drop_trailing_phantom_deletes(concrete, &original);
	validate_line_bounds(&applied, &original)?;
	if repair_replacement_indentation(&mut applied, &original) {
		warnings.push(
			"Auto-indented a replacement body to match unchanged structural rows in its source range."
				.to_string(),
		);
	}
	repair_after_insert_landings(&mut applied, &original, path, token, &mut warnings)?;
	let (normalized, echo_warnings, ambiguities) =
		normalize_textual_boundary_echoes(&applied, &original, path);
	warnings.extend(echo_warnings);
	let authored = materialize(&original, &normalized, token)?;
	let baseline_parses = parses_cleanly_opt(path, text);
	let authored_parses = parses_cleanly_opt(path, &authored.0);
	if authored_parses {
		if let Some(ambiguity) = ambiguities.first() {
			return Err(ambiguous_boundary_echo_message(ambiguity));
		}
		return Ok(ApplyResult { text: authored.0, first_changed_line: authored.1, warnings });
	}
	if let Some((repaired_edits, repaired_warnings)) =
		repair_boundary_variants(&normalized, &original, path, baseline_parses, token)?
	{
		let repaired = materialize(&original, &repaired_edits, token)?;
		if parses_cleanly_opt(path, &repaired.0) {
			warnings.extend(repaired_warnings);
			return Ok(ApplyResult { text: repaired.0, first_changed_line: repaired.1, warnings });
		}
	}
	if let Some(ambiguity) = ambiguities.first() {
		return Err(ambiguous_boundary_echo_message(ambiguity));
	}
	if baseline_parses {
		warnings.push(edit_broke_parse_warning(authored.1));
	}
	Ok(ApplyResult { text: authored.0, first_changed_line: authored.1, warnings })
}

fn trailing_phantom_line(file_lines: &[String]) -> usize {
	// A newline-terminated file splits into a trailing "" sentinel. It is
	// addressable for inserts (append past the last line) but is not content,
	// so a delete there only strips the final newline: ignore it.
	if file_lines.len() > 1 && file_lines[file_lines.len() - 1].is_empty() {
		file_lines.len()
	} else {
		0
	}
}

fn drop_trailing_phantom_deletes(edits: Vec<Edit>, file_lines: &[String]) -> Vec<Edit> {
	let phantom = trailing_phantom_line(file_lines);
	if phantom == 0 {
		return edits;
	}
	edits
		.into_iter()
		.filter(|edit| !matches!(edit, Edit::Delete { line, .. } if *line as usize == phantom))
		.collect()
}

fn validate_line_bounds(edits: &[Edit], file_lines: &[String]) -> Result<(), String> {
	let count = file_lines.len();
	for edit in edits {
		let anchor = match edit {
			Edit::Delete { line, .. } => Some(*line),
			Edit::Insert { cursor, .. } => match cursor {
				Cursor::Before(line) | Cursor::After(line) => Some(*line),
				Cursor::Bof | Cursor::Eof => None,
			},
			_ => None,
		};
		if let Some(line) = anchor {
			if line < 1 || line as usize > count {
				return Err(format!("Line {line} does not exist (file has {count} lines)"));
			}
		}
	}
	Ok(())
}

fn insert_at_start(file_lines: &mut Vec<String>, lines: Vec<String>) {
	if lines.is_empty() {
		return;
	}
	if file_lines.len() == 1 && file_lines[0].is_empty() {
		*file_lines = lines;
		return;
	}
	file_lines.splice(0..0, lines);
}

fn insert_at_end(file_lines: &mut Vec<String>, lines: Vec<String>) -> Option<u32> {
	if lines.is_empty() {
		return None;
	}
	if file_lines.len() == 1 && file_lines[0].is_empty() {
		*file_lines = lines;
		return Some(1);
	}
	let has_trailing_newline = file_lines.last().is_some_and(String::is_empty);
	let insert_index = if has_trailing_newline {
		file_lines.len() - 1
	} else {
		file_lines.len()
	};
	file_lines.splice(insert_index..insert_index, lines);
	Some((insert_index + 1) as u32)
}

fn track_first_changed(line: u32, first_changed: &mut Option<u32>) {
	if first_changed.is_none_or(|current| line < current) {
		*first_changed = Some(line);
	}
}

fn materialize(
	original: &[String],
	edits: &[Edit],
	token: Option<&CancelSignal>,
) -> Result<(String, Option<u32>), String> {
	let mut file_lines = original.to_vec();
	let mut first_changed: Option<u32> = None;

	let mut bof_lines = Vec::new();
	let mut eof_lines = Vec::new();
	let mut buckets: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
	for (index, edit) in edits.iter().enumerate() {
		match edit {
			Edit::Insert { cursor: Cursor::Bof, text, .. } => bof_lines.push(text.clone()),
			Edit::Insert { cursor: Cursor::Eof, text, .. } => eof_lines.push(text.clone()),
			_ => {
				let anchor = match edit {
					Edit::Delete { line, .. } => Some(*line),
					Edit::Insert { cursor: Cursor::Before(line) | Cursor::After(line), .. } => {
						Some(*line)
					},
					_ => None,
				};
				if let Some(line) = anchor {
					buckets.entry(line).or_default().push(index);
				}
			},
		}
	}

	let keys: Vec<u32> = buckets.keys().copied().rev().collect();
	for (index, line) in keys.into_iter().enumerate() {
		if index % 1024 == 0 && token.is_some_and(is_cancelled) {
			return Err(APPLY_CANCELLED.to_string());
		}
		let Some(bucket) = buckets.get(&line) else {
			continue;
		};
		let index = (line - 1) as usize;
		let current = file_lines.get(index).cloned().unwrap_or_default();
		let mut before = Vec::new();
		let mut replacement = Vec::new();
		let mut after = Vec::new();
		let mut delete_line = false;
		for edit_index in bucket {
			match &edits[*edit_index] {
				Edit::Insert { cursor: Cursor::Before(_), text, replacement: true, .. } => {
					replacement.push(text.clone());
				},
				Edit::Insert { cursor: Cursor::Before(_), text, .. } => before.push(text.clone()),
				Edit::Insert { cursor: Cursor::After(_), text, .. } => after.push(text.clone()),
				Edit::Delete { .. } => delete_line = true,
				_ => {},
			}
		}
		if before.is_empty() && replacement.is_empty() && after.is_empty() && !delete_line {
			continue;
		}
		let mut spliced = Vec::with_capacity(before.len() + replacement.len() + after.len() + 1);
		spliced.append(&mut before);
		spliced.append(&mut replacement);
		if !delete_line {
			spliced.push(current);
		}
		spliced.append(&mut after);
		file_lines.splice(index..index + 1, spliced);
		track_first_changed(line, &mut first_changed);
	}

	if !bof_lines.is_empty() {
		insert_at_start(&mut file_lines, bof_lines);
		track_first_changed(1, &mut first_changed);
	}
	if let Some(line) = insert_at_end(&mut file_lines, eof_lines) {
		track_first_changed(line, &mut first_changed);
	}

	Ok((file_lines.join("\n"), first_changed))
}

// ── After-insert landing correction (port of TS `apply.ts` repair) ────────
//
// The body rows of an `insert after N:` hunk carry an implicit depth claim:
// their leading indentation says how deep the author expects the new lines
// to sit. Outward, a shallower body anchored inside a construct slides past
// the structural closer lines that follow; inward, a block-lowered insert
// (`PUT >N*:`) whose body out-indents the block's closer slides back inside
// the block; and a plain insert anchored on a block opener with a
// self-contained shallower construct body escapes past the whole block when
// the syntax probe verifies the result. Every shift warns. Shifts cross
// only pure closing-delimiter lines, fire only on comparable indentation,
// and are abandoned when another hunk targets a crossed line.
// Divergence: TS 18.1.5 (and this port) *shifts* the landing and warns;
// the Rust donor's `landing_rejection` applies the patch as written when
// it parses there, or rejects it suggesting the shifted form — it never
// moves the hunk.

fn has_non_whitespace(text: &str) -> bool {
	!text.trim().is_empty()
}

fn leading_indent(line: &str) -> &str {
	let end = line
		.find(|ch| ch != ' ' && ch != '\t')
		.unwrap_or(line.len());
	&line[..end]
}

fn is_indent_deeper(deeper: &str, shallower: &str) -> bool {
	deeper.len() > shallower.len() && deeper.starts_with(shallower)
}

/// TS `STRUCTURAL_CLOSER_RE`: optional whitespace, one or more closing
/// delimiters, one optional `;`/`,`, optional whitespace, nothing else.
fn is_structural_closer_line(line: &str) -> bool {
	let trimmed = line.trim();
	let core = trimmed.strip_suffix([';', ',']).unwrap_or(trimmed);
	!core.is_empty() && core.chars().all(|ch| matches!(ch, ')' | ']' | '}'))
}

fn indent_columns(line: &str) -> usize {
	const TAB_WIDTH: usize = 4;
	let mut column = 0usize;
	for ch in line.chars() {
		match ch {
			' ' => column += 1,
			'\t' => column += TAB_WIDTH - (column % TAB_WIDTH),
			_ => break,
		}
	}
	column
}

fn body_target_indent(rows: &[String]) -> Option<String> {
	let non_blank: Vec<&String> = rows.iter().filter(|row| has_non_whitespace(row)).collect();
	if non_blank.is_empty() {
		return None;
	}
	if non_blank.iter().all(|row| is_structural_closer_line(row)) {
		return None;
	}
	let mut target = leading_indent(non_blank[0]).to_string();
	for row in &non_blank[1..] {
		let indent = leading_indent(row);
		if indent.starts_with(target.as_str()) {
			continue;
		}
		if target.starts_with(indent) {
			target = indent.to_string();
		} else {
			return None;
		}
	}
	Some(target)
}

struct AfterInsertGroup {
	anchor:      u32,
	line_num:    u32,
	members:     Vec<usize>,
	block_start: Option<u32>,
}

fn resolve_shifted_landing(
	group: &AfterInsertGroup,
	target: &str,
	file_lines: &[String],
	targeted: &BTreeSet<u32>,
) -> Option<(u32, usize)> {
	let anchor_text = file_lines.get((group.anchor - 1) as usize)?;
	if !has_non_whitespace(anchor_text) {
		return None;
	}
	if !is_indent_deeper(leading_indent(anchor_text), target) {
		return None;
	}
	let mut landing = group.anchor;
	let mut crossed = 0usize;
	let mut line = group.anchor + 1;
	while (line as usize) <= file_lines.len() {
		let text = &file_lines[(line - 1) as usize];
		if !has_non_whitespace(text) {
			line += 1;
			continue;
		}
		if !is_structural_closer_line(text) {
			break;
		}
		let indent = leading_indent(text);
		if !indent.starts_with(target) {
			break;
		}
		if targeted.contains(&line) {
			return None;
		}
		landing = line;
		crossed += 1;
		if indent.len() == target.len() {
			break;
		}
		line += 1;
	}
	if landing == group.anchor {
		None
	} else {
		Some((landing, crossed))
	}
}

fn resolve_inward_landing(
	group: &AfterInsertGroup,
	target: &str,
	block_start: u32,
	file_lines: &[String],
	targeted: &BTreeSet<u32>,
) -> Option<u32> {
	let anchor_text = file_lines.get((group.anchor - 1) as usize)?;
	if !has_non_whitespace(anchor_text) {
		return None;
	}
	if !is_structural_closer_line(anchor_text) {
		return None;
	}
	if !is_indent_deeper(target, leading_indent(anchor_text)) {
		return None;
	}
	let mut landing = group.anchor;
	let mut line = group.anchor;
	while line > block_start {
		let text = &file_lines[(line - 1) as usize];
		if !has_non_whitespace(text) {
			landing = line - 1;
			line -= 1;
			continue;
		}
		if !is_structural_closer_line(text) {
			break;
		}
		if !is_indent_deeper(target, leading_indent(text)) {
			break;
		}
		if line != group.anchor && targeted.contains(&line) {
			return None;
		}
		landing = line - 1;
		line -= 1;
	}
	if landing == group.anchor {
		None
	} else {
		Some(landing)
	}
}

fn node_chain(code: &str, path: &str, line: u32) -> Vec<pi_ast::block::NodeSpan> {
	let Some(lang) = pi_ast::SupportLang::from_path(std::path::Path::new(path)) else {
		return Vec::new();
	};
	if !lang.is_available() {
		return Vec::new();
	}
	pi_ast::block::node_chain_at(pi_ast::block::BlockRangeOptions {
		code: code.to_string(),
		lang: None,
		path: Some(path.to_string()),
		line,
	})
	.ok()
	.flatten()
	.unwrap_or_default()
}

fn body_is_relocatable_construct(rows: &[String], path: &str) -> bool {
	let mut last = rows.len();
	while last > 0 && !has_non_whitespace(&rows[last - 1]) {
		last -= 1;
	}
	if last == 0 {
		return false;
	}
	let code = rows.join("\n");
	let mut line = 1u32;
	while (line as usize) <= last {
		if !has_non_whitespace(&rows[(line - 1) as usize]) {
			line += 1;
			continue;
		}
		let spans = node_chain(&code, path, line);
		let mut end = 0u32;
		for span in &spans {
			if span.start_line == line && span.end_line > end {
				end = span.end_line;
			}
		}
		if end == 0 {
			return false;
		}
		if end as usize >= last {
			return end > line;
		}
		line = end + 1;
	}
	false
}

fn retarget_group(edits: &mut [Edit], group: &AfterInsertGroup, line: u32) {
	for index in &group.members {
		if let Edit::Insert { cursor, .. } = &mut edits[*index] {
			*cursor = Cursor::After(line);
		}
	}
}

fn repair_after_insert_landings(
	edits: &mut Vec<Edit>,
	file_lines: &[String],
	path: Option<&str>,
	token: Option<&CancelSignal>,
	warnings: &mut Vec<String>,
) -> Result<(), String> {
	let mut groups: Vec<AfterInsertGroup> = Vec::new();
	for (index, edit) in edits.iter().enumerate() {
		let Edit::Insert {
			cursor: Cursor::After(anchor),
			replacement: false,
			block_start,
			line_num,
			..
		} = edit
		else {
			continue;
		};
		if let Some(group) = groups
			.iter_mut()
			.find(|g| g.anchor == *anchor && g.line_num == *line_num)
		{
			group.members.push(index);
		} else {
			groups.push(AfterInsertGroup {
				anchor:      *anchor,
				line_num:    *line_num,
				members:     vec![index],
				block_start: *block_start,
			});
		}
	}
	if groups.is_empty() {
		return Ok(());
	}
	let mut targeted: BTreeSet<u32> = BTreeSet::new();
	for edit in edits.iter() {
		match edit {
			Edit::Delete { line, .. } => {
				targeted.insert(*line);
			},
			Edit::Insert { cursor: Cursor::Before(line) | Cursor::After(line), .. } => {
				targeted.insert(*line);
			},
			_ => {},
		}
	}
	let mut file_code: Option<String> = None;
	for group in &groups {
		let rows: Vec<String> = group
			.members
			.iter()
			.filter_map(|index| match &edits[*index] {
				Edit::Insert { text, .. } => Some(text.clone()),
				_ => None,
			})
			.collect();
		let Some(target) = body_target_indent(&rows) else {
			continue;
		};
		if let Some((landing, crossed)) =
			resolve_shifted_landing(group, &target, file_lines, &targeted)
		{
			retarget_group(edits, group, landing);
			let noun = if crossed == 1 { "line" } else { "lines" };
			warnings.push(format!(
				"PUT >{}: body indented shallower than the anchor, so the landing moved past \
				 {crossed} closing {noun} to after line {landing}. For the deeper position inside the \
				 block, re-issue with the body indented to match.",
				group.anchor
			));
			continue;
		}
		match group.block_start {
			Some(block_start) => {
				if let Some(landing) =
					resolve_inward_landing(group, &target, block_start, file_lines, &targeted)
				{
					retarget_group(edits, group, landing);
					warnings.push(format!(
						"PUT >{block_start}*: body indented deeper than closing line {}, so it was \
						 placed inside the block, after line {landing}. `PUT >N*` lands AFTER the block \
						 at sibling depth — if inside was intended, use plain `PUT >{}:`.",
						group.anchor, group.anchor
					));
				}
			},
			None => {
				let Some(path) = path else { continue };
				let anchor_text = file_lines
					.get((group.anchor - 1) as usize)
					.map(String::as_str)
					.unwrap_or("");
				let target_cols = indent_columns(&target);
				if target_cols >= indent_columns(anchor_text) {
					continue;
				}
				let chain = node_chain(
					file_code.get_or_insert_with(|| file_lines.join("\n")),
					path,
					group.anchor,
				);
				if !chain
					.iter()
					.any(|node| node.start_line == group.anchor && node.end_line > group.anchor)
				{
					continue;
				}
				if !body_is_relocatable_construct(&rows, path) {
					continue;
				}
				let mut candidates: Vec<u32> = Vec::new();
				for node in &chain {
					if node.end_line > group.anchor
						&& indent_columns(
							file_lines
								.get((node.start_line - 1) as usize)
								.map(String::as_str)
								.unwrap_or(""),
						) <= target_cols
						&& !candidates.contains(&node.end_line)
					{
						candidates.push(node.end_line);
					}
				}
				candidates.sort_unstable();
				for landing in candidates {
					if targeted
						.iter()
						.any(|line| *line > group.anchor && *line <= landing)
					{
						break;
					}
					let mut trial = edits.clone();
					retarget_group(&mut trial, group, landing);
					let trial_text = match materialize(file_lines, &trial, token) {
						Ok((text, _)) => text,
						Err(message) if message == APPLY_CANCELLED => return Err(message),
						Err(_) => continue,
					};
					if super::syntax::parses_cleanly(path, &trial_text) {
						retarget_group(edits, group, landing);
						warnings.push(format!(
							"PUT >{}: line {} opens a block, and the body's indentation claims a \
							 position outside it, so the body was landed after line {landing} (verified \
							 by the syntax probe). To insert after a whole construct, anchor on its \
							 closing line or use `PUT >N*:`",
							group.anchor, group.anchor
						));
						break;
					}
				}
			},
		}
	}
	Ok(())
}

// ── Replacement indentation repair (port of TS `repairReplacementIndentation`)
// ──
//
// Restore a uniformly omitted base indent only when the payload would escape
// a surviving `{` opener immediately above the replacement. Matching
// unchanged rows then prove the uniform shift; ordinary indentation-only
// edits stay exact.

struct ReplacementGroup {
	insert_indices: Vec<usize>,
	delete_indices: Vec<usize>,
	payload:        Vec<String>,
	start_line:     u32,
	end_line:       u32,
}

fn find_replacement_group(edits: &[Edit], start: usize) -> Option<ReplacementGroup> {
	let Edit::Insert { cursor: Cursor::Before(anchor_line), replacement: true, line_num, .. } =
		&edits[start]
	else {
		return None;
	};
	let anchor_line = *anchor_line;
	let line_num = *line_num;
	let mut insert_indices = Vec::new();
	let mut payload = Vec::new();
	let mut index = start;
	while index < edits.len() {
		let Edit::Insert {
			cursor: Cursor::Before(anchor),
			replacement: true,
			line_num: ln,
			text,
			..
		} = &edits[index]
		else {
			break;
		};
		if *anchor != anchor_line || *ln != line_num {
			break;
		}
		insert_indices.push(index);
		payload.push(text.clone());
		index += 1;
	}
	let mut delete_indices = Vec::new();
	let mut expected_line = anchor_line;
	while index < edits.len() {
		let Edit::Delete { line, line_num: ln } = &edits[index] else {
			break;
		};
		if *ln != line_num || *line != expected_line {
			break;
		}
		delete_indices.push(index);
		expected_line += 1;
		index += 1;
	}
	if delete_indices.is_empty() {
		return None;
	}
	Some(ReplacementGroup {
		insert_indices,
		delete_indices,
		payload,
		start_line: anchor_line,
		end_line: expected_line - 1,
	})
}

fn repair_replacement_indentation(edits: &mut Vec<Edit>, file_lines: &[String]) -> bool {
	let mut repaired = false;
	let mut start = 0usize;
	while start < edits.len() {
		let Some(group) = find_replacement_group(edits, start) else {
			start += 1;
			continue;
		};
		let Some(last_delete) = group.delete_indices.last().copied() else {
			continue;
		};
		start = last_delete + 1;
		if group.payload.len() != group.delete_indices.len() {
			continue;
		}
		let line_at = |line: u32| -> &str {
			if line == 0 {
				""
			} else {
				file_lines
					.get((line - 1) as usize)
					.map(String::as_str)
					.unwrap_or("")
			}
		};
		let preceding = if group.start_line >= 2 {
			line_at(group.start_line - 1)
		} else {
			""
		};
		let source_first = line_at(group.start_line);
		let payload_first = group.payload.first().map(String::as_str).unwrap_or("");
		if !preceding.trim_end().ends_with('{')
			|| !is_indent_deeper(leading_indent(source_first), leading_indent(preceding))
			|| is_indent_deeper(leading_indent(payload_first), leading_indent(preceding))
		{
			continue;
		}
		let mut shift: Option<String> = None;
		let mut matches = 0usize;
		let mut consistent = true;
		for offset in 0..group.payload.len() {
			let source = line_at(group.start_line + offset as u32);
			let payload = &group.payload[offset];
			if source.trim().is_empty() || source.trim_start() != payload.trim_start() {
				continue;
			}
			let source_indent = leading_indent(source);
			let payload_indent = leading_indent(payload);
			if !source_indent.ends_with(payload_indent) {
				consistent = false;
				break;
			}
			let candidate = source_indent[..source_indent.len() - payload_indent.len()].to_string();
			match &shift {
				None => shift = Some(candidate),
				Some(existing) if *existing != candidate => {
					consistent = false;
					break;
				},
				_ => {},
			}
			matches += 1;
		}
		let Some(shift) = shift else { continue };
		if !consistent || shift.is_empty() || matches < 2 || matches * 2 <= group.payload.len() {
			continue;
		}
		for index in &group.insert_indices {
			if let Edit::Insert { text, .. } = &mut edits[*index] {
				if !text.trim().is_empty() {
					*text = format!("{shift}{text}");
				}
			}
		}
		repaired = true;
	}
	repaired
}

// Boundary echo normalization plus syntax-essential variants, ported from
// TS 18.1.5 `apply.ts` (`normalizeTextualBoundaryEchoes`): exact-text
// echoes drop when the remaining payload covers the range; under-filled
// echoes are ambiguities. Keep-plans retain a selected edge row only with
// syntax/structure/indentation evidence, and every candidate is verified
// by the syntax probe.
// Divergence: the Rust donor never drops body rows — its echo checks
// (`ambiguous_boundary_echo_message` and kin) apply a patch as written or
// reject it; only the TS behavior above rewrites the payload.

fn parses_cleanly_opt(path: Option<&str>, text: &str) -> bool {
	path.is_some_and(|path| super::syntax::parses_cleanly(path, text))
}

fn enclosing_boundaries(lines: &[String], path: &str, start: u32, end: u32) -> Vec<u32> {
	let Some(lang) = pi_ast::SupportLang::from_path(std::path::Path::new(path)) else {
		return Vec::new();
	};
	if !lang.is_available() {
		return Vec::new();
	}
	pi_ast::block::enclosing_block_boundaries(pi_ast::block::EnclosingBoundaryOptions {
		code:   lines.join("\n"),
		lang:   None,
		path:   Some(path.to_string()),
		ranges: vec![pi_ast::block::LineRange { start_line: start, end_line: end }],
	})
	.ok()
	.flatten()
	.unwrap_or_default()
}

fn count_duplicate_leading_boundary_lines(
	group: &ReplacementGroup,
	file_lines: &[String],
) -> usize {
	let max = group
		.payload
		.len()
		.min(group.start_line.saturating_sub(1) as usize);
	for count in (1..=max).rev() {
		let source_start = group.start_line as usize - 1 - count;
		let candidate = &group.payload[..count];
		if candidate
			.iter()
			.zip(&file_lines[source_start..source_start + count])
			.all(|(a, b)| a == b)
			&& candidate.iter().any(|line| has_non_whitespace(line))
		{
			return count;
		}
	}
	0
}

fn count_duplicate_trailing_boundary_lines(
	group: &ReplacementGroup,
	file_lines: &[String],
) -> usize {
	let max = group
		.payload
		.len()
		.min(file_lines.len().saturating_sub(group.end_line as usize));
	for count in (1..=max).rev() {
		let payload = &group.payload[group.payload.len() - count..];
		let source = &file_lines[group.end_line as usize..group.end_line as usize + count];
		if payload.iter().zip(source).all(|(a, b)| a == b)
			&& payload.iter().any(|line| has_non_whitespace(line))
		{
			return count;
		}
	}
	0
}

fn is_annotation_echo_run(
	file_lines: &[String],
	path: Option<&str>,
	first: u32,
	last: u32,
) -> bool {
	let Some(path) = path else { return false };
	let code = file_lines.join("\n");
	(first..=last).all(|line| {
		node_chain(&code, path, line).iter().any(|node| {
			node.start_line == line
				&& node.end_line == line
				&& matches!(
					node.kind.as_str(),
					"attribute_item"
						| "inner_attribute_item"
						| "decorator"
						| "annotation"
						| "marker_annotation"
						| "attribute_list"
				)
		})
	})
}

#[derive(Debug, Clone, Copy)]
struct BoundaryAmbiguity {
	start:   u32,
	end:     u32,
	leading: bool,
	count:   u32,
}

fn textual_boundary_echo_warning(start: u32, leading: usize, trailing: usize) -> String {
	let mut parts = Vec::new();
	if leading > 0 {
		parts.push(format!("{leading} leading"));
	}
	if trailing > 0 {
		parts.push(format!("{trailing} trailing"));
	}
	format!(
		"Auto-repaired a replacement boundary echo at line {start}: dropped {} body line(s) already \
		 present outside the range. Issue the body as final content for the selected range only.",
		parts.join(" and ")
	)
}

fn ambiguous_boundary_echo_message(ambiguity: &BoundaryAmbiguity) -> String {
	let where_text = if ambiguity.leading {
		format!("opens by restating the {} line(s) just above the range", ambiguity.count)
	} else {
		format!("ends by restating the {} line(s) just below the range", ambiguity.count)
	};
	format!(
		"`PUT {}.{}:` rejected: the body {where_text}, but is too short to be the full final \
		 content of the selected range. Re-issue with the range covering exactly the lines that \
		 change and the body as their complete final content.",
		ambiguity.start, ambiguity.end
	)
}

fn ambiguous_boundary_placement_message(start: u32, end: u32) -> String {
	format!(
		"`PUT {start}.{end}:` rejected: a selected boundary row is required for the file to parse, \
		 but the body indentation does not establish whether it belongs before or after that row. \
		 Re-read the region and re-issue with a range that excludes every unchanged boundary row."
	)
}

fn boundary_variant_repair_warning(start: u32, kept: usize, dropped: usize) -> String {
	let mut action = Vec::new();
	if kept > 0 {
		action.push(format!(
			"retained {kept} syntax-essential source boundary row(s) selected by the range"
		));
	}
	if dropped > 0 {
		action.push(format!("dropped {dropped} body row(s) duplicated just outside the range"));
	}
	format!(
		"Auto-repaired replacement boundaries at line {start}: {}. The result was verified by the \
		 syntax probe — re-issue with the range covering exactly the changed lines and the body as \
		 their complete final content.",
		action.join(" and ")
	)
}

fn edit_broke_parse_warning(first_changed_line: Option<u32>) -> String {
	let at = first_changed_line.map_or_else(String::new, |line| format!(" near line {line}"));
	format!(
		"This edit introduced a syntax error{at}: the file parsed before the patch and no longer \
		 does. It was applied exactly as written, so a line number or range endpoint is likely \
		 wrong — re-read the touched region and re-issue a correcting edit."
	)
}

fn normalize_textual_boundary_echoes(
	edits: &[Edit],
	file_lines: &[String],
	path: Option<&str>,
) -> (Vec<Edit>, Vec<String>, Vec<BoundaryAmbiguity>) {
	let mut out = Vec::new();
	let mut warnings = Vec::new();
	let mut ambiguities = Vec::new();
	let mut i = 0usize;
	while i < edits.len() {
		let Some(group) = find_replacement_group(edits, i) else {
			out.push(edits[i].clone());
			i += 1;
			continue;
		};
		let leading = count_duplicate_leading_boundary_lines(&group, file_lines);
		let trailing = count_duplicate_trailing_boundary_lines(&group, file_lines);
		let range_len = group.delete_indices.len();
		let (mut drop_l, mut drop_t) = (0usize, 0usize);
		if leading > 0 && trailing > 0 {
			if group.payload.len().saturating_sub(leading + trailing) == range_len {
				drop_l = leading;
				drop_t = trailing;
			}
		} else if leading > 0
			&& (range_len > 1
				|| is_annotation_echo_run(
					file_lines,
					path,
					group.start_line - leading as u32,
					group.start_line - 1,
				)) {
			if group.payload.len().saturating_sub(leading) >= range_len {
				drop_l = leading;
			} else {
				ambiguities.push(BoundaryAmbiguity {
					start:   group.start_line,
					end:     group.end_line,
					leading: true,
					count:   leading as u32,
				});
			}
		} else if trailing > 0
			&& (range_len > 1
				|| is_annotation_echo_run(
					file_lines,
					path,
					group.end_line + 1,
					group.end_line + trailing as u32,
				)) {
			if group.payload.len().saturating_sub(trailing) >= range_len {
				drop_t = trailing;
			} else {
				ambiguities.push(BoundaryAmbiguity {
					start:   group.start_line,
					end:     group.end_line,
					leading: false,
					count:   trailing as u32,
				});
			}
		}
		if drop_l > 0 || drop_t > 0 {
			let inserts: Vec<Edit> = group
				.insert_indices
				.iter()
				.map(|&idx| edits[idx].clone())
				.collect();
			out.extend(inserts[drop_l..inserts.len() - drop_t].iter().cloned());
			out.extend(group.delete_indices.iter().map(|&idx| edits[idx].clone()));
			warnings.push(textual_boundary_echo_warning(group.start_line, drop_l, drop_t));
		} else {
			out.extend(
				group
					.insert_indices
					.iter()
					.chain(&group.delete_indices)
					.map(|&idx| edits[idx].clone()),
			);
		}
		i = group.delete_indices.last().copied().unwrap_or(i) + 1;
	}
	(out, warnings, ambiguities)
}

fn nearest_content_line(lines: &[String], start: i64, step: i64) -> Option<&str> {
	let mut index = start;
	while index >= 0 && (index as usize) < lines.len() {
		let line = &lines[index as usize];
		if has_non_whitespace(line) {
			return Some(line);
		}
		index += step;
	}
	None
}

fn payload_edge(payload: &[String], leading: bool) -> Option<&str> {
	if leading {
		payload
			.iter()
			.find(|line| has_non_whitespace(line))
			.map(String::as_str)
	} else {
		payload
			.iter()
			.rev()
			.find(|line| has_non_whitespace(line))
			.map(String::as_str)
	}
}

fn source_line_deleted(edits: &[Edit], line: u32) -> bool {
	edits
		.iter()
		.any(|edit| matches!(edit, Edit::Delete { line: deleted, .. } if *deleted == line))
}

fn effective_trailing_boundary(
	group: &ReplacementGroup,
	edits: &[Edit],
	file_lines: &[String],
) -> u32 {
	let mut line = group.end_line;
	let mut survivor = group.end_line + 1;
	while line > group.start_line
		&& survivor as usize <= file_lines.len()
		&& !source_line_deleted(edits, survivor)
		&& file_lines[(line - 1) as usize] == file_lines[(survivor - 1) as usize]
	{
		line -= 1;
		survivor += 1;
	}
	line
}

fn is_syntax_essential_row(lines: &[String], path: &str, line: u32, baseline_parses: bool) -> bool {
	if !baseline_parses {
		return true;
	}
	let without = lines[..(line - 1) as usize]
		.iter()
		.chain(&lines[line as usize..])
		.cloned()
		.collect::<Vec<_>>()
		.join("\n");
	!super::syntax::parses_cleanly(path, &without)
}

#[derive(Clone)]
struct GroupVariant {
	edits:   Vec<Edit>,
	kept:    usize,
	dropped: usize,
}

fn replacement_inserts(group: &ReplacementGroup, edits: &[Edit]) -> Vec<Edit> {
	group
		.insert_indices
		.iter()
		.map(|&idx| edits[idx].clone())
		.collect()
}

fn replacement_deletes(group: &ReplacementGroup, edits: &[Edit]) -> Vec<Edit> {
	group
		.delete_indices
		.iter()
		.map(|&idx| edits[idx].clone())
		.collect()
}

fn build_group_variants(
	group: &ReplacementGroup,
	edits: &[Edit],
	file_lines: &[String],
	path: &str,
	baseline_parses: bool,
) -> (Vec<GroupVariant>, bool) {
	let inserts = replacement_inserts(group, edits);
	let deletes = replacement_deletes(group, edits);
	let trailing_line = effective_trailing_boundary(group, edits, file_lines);
	let first_essential =
		is_syntax_essential_row(file_lines, path, group.start_line, baseline_parses);
	let last_essential = if trailing_line == group.start_line {
		first_essential
	} else {
		is_syntax_essential_row(file_lines, path, trailing_line, baseline_parses)
	};
	let inner_start = group.start_line + 1;
	let leading_structure = baseline_parses
		&& inner_start <= trailing_line
		&& enclosing_boundaries(file_lines, path, inner_start, trailing_line)
			.contains(&group.start_line);
	let drop_j = count_duplicate_leading_boundary_lines(group, file_lines);
	let drop_k = count_duplicate_trailing_boundary_lines(group, file_lines);
	let leading_drops: Vec<usize> = if drop_j > 0 { vec![0, drop_j] } else { vec![0] };
	let trailing_drops: Vec<usize> = if drop_k > 0 { vec![0, drop_k] } else { vec![0] };
	let mut variants = Vec::new();
	let mut ambiguous = false;
	for drop_l in leading_drops {
		for drop_t in trailing_drops.iter().copied() {
			let dropped = drop_l + drop_t;
			if dropped >= inserts.len() {
				continue;
			}
			let payload = &group.payload[drop_l..group.payload.len() - drop_t];
			let (Some(lead), Some(trail)) =
				(payload_edge(payload, true), payload_edge(payload, false))
			else {
				continue;
			};
			let first = file_lines
				.get((group.start_line - 1) as usize)
				.map_or("", String::as_str);
			let last = file_lines
				.get((trailing_line - 1) as usize)
				.map_or("", String::as_str);
			let mut plans: Vec<(Option<u32>, Option<u32>, usize)> = vec![(None, None, 0)];
			if group.start_line == trailing_line {
				let previous = nearest_content_line(file_lines, group.start_line as i64 - 2, -1);
				let fits = previous.is_none_or(|line| indent_columns(line) == indent_columns(trail));
				if first_essential && fits && indent_columns(trail) > indent_columns(first) {
					plans.push((None, Some(group.start_line), 1));
				} else if baseline_parses
					&& first_essential
					&& indent_columns(trail) == indent_columns(first)
				{
					ambiguous = true;
				}
			} else {
				let next = nearest_content_line(file_lines, group.start_line as i64, 1);
				let previous = nearest_content_line(file_lines, trailing_line as i64 - 2, -1);
				let before_first = nearest_content_line(file_lines, group.start_line as i64 - 2, -1);
				let selected_boundary =
					enclosing_boundaries(file_lines, path, group.start_line + 1, group.end_line)
						.contains(&group.start_line);
				let structural_edge = is_structural_closer_line(first.trim())
					&& indent_columns(first) == indent_columns(lead)
					&& indent_columns(first)
						== indent_columns(
							file_lines
								.get((group.end_line - 1) as usize)
								.map_or("", String::as_str),
						);
				let underfilled = trailing_line < group.end_line
					&& payload.len() < (group.end_line - group.start_line + 1) as usize;
				let keeps_leading = first_essential
					&& (leading_structure || selected_boundary || structural_edge || underfilled)
					&& next.is_none_or(|line| {
						if structural_edge {
							indent_columns(lead) >= indent_columns(first)
						} else {
							indent_columns(line) == indent_columns(lead)
						}
					});
				let keeps_trailing = (last_essential || underfilled)
					&& !keeps_leading
					&& indent_columns(trail) > indent_columns(last)
					&& previous.is_none_or(|line| indent_columns(line) == indent_columns(trail));
				if keeps_leading {
					plans.push((Some(group.start_line), None, 1));
				}
				if keeps_trailing {
					plans.push((None, Some(trailing_line), 1));
				}
				if baseline_parses
					&& first_essential
					&& before_first.is_some_and(|line| indent_columns(first) < indent_columns(line))
					&& indent_columns(lead) > indent_columns(first)
				{
					ambiguous = true;
				}
			}
			for (before, after, kept) in plans {
				if kept == 0 && dropped == 0 {
					continue;
				}
				if kept > 0
					&& group.delete_indices.len() > 1
					&& payload.len() > group.delete_indices.len()
				{
					continue;
				}
				let mut retained_inserts = inserts[drop_l..inserts.len() - drop_t].to_vec();
				if let Some(line) = before {
					let cursor = if line as usize >= file_lines.len() {
						Cursor::Eof
					} else {
						Cursor::Before(line + 1)
					};
					for edit in &mut retained_inserts {
						if let Edit::Insert { cursor: target, .. } = edit {
							*target = cursor;
						}
					}
				}
				let mut result = retained_inserts;
				result.extend(
					deletes
						.iter()
						.filter(|edit| !matches!(edit, Edit::Delete { line, .. } if Some(*line) == before || Some(*line) == after))
						.cloned(),
				);
				variants.push(GroupVariant { edits: result, kept, dropped });
			}
		}
	}
	variants.sort_by_key(|variant| (variant.kept, variant.dropped));
	(variants, ambiguous)
}

fn splice_boundary_combo(
	edits: &[Edit],
	groups: &[(ReplacementGroup, Vec<GroupVariant>)],
	choices: &[Option<usize>],
) -> Vec<Edit> {
	use std::collections::BTreeMap;
	let chosen: BTreeMap<usize, &GroupVariant> = groups
		.iter()
		.zip(choices)
		.filter_map(|((group, variants), choice)| {
			choice.map(|index| (group.insert_indices[0], &variants[index]))
		})
		.collect();
	let mut out = Vec::new();
	let mut i = 0usize;
	while i < edits.len() {
		let Some(group) = find_replacement_group(edits, i) else {
			out.push(edits[i].clone());
			i += 1;
			continue;
		};
		if let Some(variant) = chosen.get(&group.insert_indices[0]) {
			out.extend(variant.edits.iter().cloned());
		} else {
			out.extend(
				group
					.insert_indices
					.iter()
					.chain(&group.delete_indices)
					.map(|&idx| edits[idx].clone()),
			);
		}
		i = group.delete_indices.last().copied().unwrap_or(i) + 1;
	}
	out
}

#[derive(Clone)]
struct BoundaryCombo {
	choices: Vec<Option<usize>>,
	touched: usize,
	kept:    usize,
	dropped: usize,
}

/// TS 18.1.5 `repairBoundaryVariants`: search retain/drop boundary
/// variants across the whole patch and apply the cheapest one the syntax
/// probe verifies. Divergence: the Rust donor surfaces parse-restoring
/// changes only as `BoundaryFix` suggestions on a rejection
/// (`boundary_fix_message`) and applies nothing — see the module header pin.
fn repair_boundary_variants(
	edits: &[Edit],
	file_lines: &[String],
	path: Option<&str>,
	baseline_parses: bool,
	token: Option<&CancelSignal>,
) -> Result<Option<(Vec<Edit>, Vec<String>)>, String> {
	if token.is_some_and(is_cancelled) {
		return Err(APPLY_CANCELLED.to_string());
	}
	let Some(path) = path else { return Ok(None) };
	let mut groups: Vec<(ReplacementGroup, Vec<GroupVariant>)> = Vec::new();
	let mut ambiguous_group: Option<(u32, u32)> = None;
	let mut i = 0usize;
	while i < edits.len() {
		if token.is_some_and(is_cancelled) {
			return Err(APPLY_CANCELLED.to_string());
		}
		if let Some(group) = find_replacement_group(edits, i) {
			let (variants, is_ambiguous) =
				build_group_variants(&group, edits, file_lines, path, baseline_parses);
			if is_ambiguous && ambiguous_group.is_none() {
				ambiguous_group = Some((group.start_line, group.end_line));
			}
			let last = group.delete_indices.last().copied().unwrap_or(i);
			if !variants.is_empty() {
				groups.push((group, variants));
			}
			i = last + 1;
		} else {
			i += 1;
		}
	}
	if groups.is_empty() {
		if let Some((start, end)) = ambiguous_group {
			return Err(ambiguous_boundary_placement_message(start, end));
		}
		return Ok(None);
	}
	const MAX_BOUNDARY_COMBOS: usize = 512;
	let mut combos = vec![BoundaryCombo { choices: Vec::new(), touched: 0, kept: 0, dropped: 0 }];
	for (_, variants) in &groups {
		let mut next = Vec::new();
		for combo in &combos {
			let mut none = combo.clone();
			none.choices.push(None);
			next.push(none);
			for (index, variant) in variants.iter().enumerate() {
				let mut one = combo.clone();
				one.choices.push(Some(index));
				one.touched += 1;
				one.kept += variant.kept;
				one.dropped += variant.dropped;
				next.push(one);
			}
		}
		next.sort_by_key(|combo| (combo.touched, combo.kept, combo.dropped));
		next.truncate(MAX_BOUNDARY_COMBOS);
		combos = next;
	}
	let authored_text = materialize(file_lines, edits, token)?.0;
	combos.retain(|combo| combo.touched > 0);
	combos.sort_by_key(|combo| (combo.touched, combo.kept, combo.dropped));
	let mut best: Option<(BoundaryCombo, String)> = None;
	for combo in combos {
		if token.is_some_and(is_cancelled) {
			return Err(APPLY_CANCELLED.to_string());
		}
		if best.as_ref().is_some_and(|(value, _)| {
			(combo.touched, combo.kept, combo.dropped) > (value.touched, value.kept, value.dropped)
		}) {
			break;
		}
		let candidate = splice_boundary_combo(edits, &groups, &combo.choices);
		let text = materialize(file_lines, &candidate, token)?.0;
		if text == authored_text || !super::syntax::parses_cleanly(path, &text) {
			continue;
		}
		if let Some((_, best_text)) = &best {
			if *best_text != text {
				if let Some((start, end)) = ambiguous_group {
					return Err(ambiguous_boundary_placement_message(start, end));
				}
				return Ok(None);
			}
		} else {
			best = Some((combo, text));
		}
	}
	let Some((combo, _)) = best else {
		if let Some((start, end)) = ambiguous_group {
			return Err(ambiguous_boundary_placement_message(start, end));
		}
		return Ok(None);
	};
	let warnings = groups
		.iter()
		.zip(&combo.choices)
		.filter_map(|((group, variants), choice)| {
			choice.map(|index| {
				let variant = &variants[index];
				boundary_variant_repair_warning(group.start_line, variant.kept, variant.dropped)
			})
		})
		.collect();
	Ok(Some((splice_boundary_combo(edits, &groups, &combo.choices), warnings)))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn repair_boundary_variants_honors_cancelled_token() {
		let (_tx, rx) = tokio::sync::watch::channel(true);
		let edits = Vec::new();
		let lines = vec!["fn main() {}".to_string()];
		let error = repair_boundary_variants(&edits, &lines, Some("a.rs"), true, Some(&rx))
			.expect_err("cancelled repair must abort");
		assert_eq!(error, APPLY_CANCELLED);
	}
}
