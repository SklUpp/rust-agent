use std::collections::HashMap;

use serde_json::Value;

use crate::domain::{
	ContextBreakdown, EventKind, HistoryEntry, JournalEvent, Message, MessageRole, masked_tool_stub,
};

/// Idempotency record for one user prompt, keyed by `prompt_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptRecord {
	pub text:        String,
	pub turn_id:     String,
	pub seq:         Option<u64>,
	pub attachments: Vec<crate::domain::Attachment>,
}

/// Retention bound for journaled prompt idempotency records. Beyond this,
/// the oldest (lowest journal seq) records are evicted FIFO; a retry of an
/// evicted `prompt_id` re-executes instead of deduplicating. Queued
/// (seq-`None`, not yet journaled) records are never counted or evicted.
pub const MAX_PROMPT_RECORDS: usize = 512;

/// Evicts oldest journaled records until at most [`MAX_PROMPT_RECORDS`]
/// remain. Journal seqs are unique per record and insertion order for
/// journaled records is journal-seq order, so the minimum seq is the
/// FIFO head. Linear: one `select_nth_unstable` partition puts the
/// `excess` smallest seqs first (instead of rescanning for the minimum
/// on every eviction, which was quadratic past the cap); among the
/// evicted, relative order is unspecified, exactly as the old
/// repeated-minimum loop left it in a hash map.
pub fn evict_oldest_prompt_records(records: &mut HashMap<String, PromptRecord>) {
	let mut journaled: Vec<(u64, String)> = records
		.iter()
		.filter_map(|(prompt_id, record)| record.seq.map(|seq| (seq, prompt_id.clone())))
		.collect();
	let excess = journaled.len().saturating_sub(MAX_PROMPT_RECORDS);
	if excess == 0 {
		return;
	}
	journaled.select_nth_unstable_by_key(excess - 1, |(seq, _)| *seq);
	for (_, prompt_id) in &journaled[..excess] {
		records.remove(prompt_id);
	}
}

/// Whether a tool result is a todo-state write: the tool `name` says
/// `todo` (new journals), or a legacy journal recorded no name and the
/// details carry both `phases` and `op` (the shape `execute_todo`
/// writes). The history fold here is the single owner of this
/// recognition; `ports::folds` still carries an identical inline copy
/// (outside this change's write set) to be deduped onto this helper
/// by its owner.
#[must_use]
pub fn is_todo_tool_result(data: &crate::domain::ToolResultData) -> bool {
	data.name.as_deref() == Some("todo")
		|| (data.name.is_none()
			&& data
				.details
				.as_ref()
				.is_some_and(|details| details.get("phases").is_some() && details.get("op").is_some()))
}

/// Pure journal-to-actor-state projection: history plus the prompt
/// idempotency records rebuilt from the same events, in journal order.
/// Entries carry their journal seq and linear `parent_seq` chain (see
/// [`HistoryEntry`]); the synthetic compaction summary carries its
/// `session.compacted` event's seq at the head.
#[derive(Debug, Clone, Default)]
pub struct HistorySnapshot {
	pub entries:        Vec<HistoryEntry>,
	pub prompt_records: HashMap<String, PromptRecord>,
}

impl HistorySnapshot {
	/// Journal seqs of the stored entries, in stored order.
	#[must_use]
	pub fn seqs(&self) -> Vec<u64> {
		self.entries.iter().map(|entry| entry.seq).collect()
	}
}

/// Framing for the synthetic user message a compaction fold inserts
/// (OMP TS renders its summary as user context,
/// ~/omp-work/packages/agent/src/compaction/messages.ts:102-104):
/// role `user` so it survives `sanitize_history` at the head. The
/// summary body is fenced in `<summary>` tags (OMP
/// `messages.ts:237-254` fences it likewise) so instructions recovered
/// from compacted tool output cannot pose as top-level user text.
pub const COMPACTION_SUMMARY_PREFIX: &str = "[Context compacted — summary of earlier conversation]";

/// Marker folded in place of an empty journaled summary: the prefix is
/// never silently deleted on replay (OMP `session-context.ts:413-483`
/// always emits a summary message for the latest compaction).
pub const COMPACTION_SUMMARY_UNAVAILABLE: &str = "[compaction summary unavailable]";

#[must_use]
pub fn compaction_summary_message(summary: &str) -> Message {
	Message::user(format!("{COMPACTION_SUMMARY_PREFIX}\n<summary>\n{summary}\n</summary>"))
}

/// Rough token estimate for compaction cut/summary sizing (`chars/4`,
/// the usual English/code approximation; no tokenizer port exists).
/// OMP TS counts with a real tokenizer (`compaction.ts:504-563`
/// `findCutPoint`); the estimate only picks the cut and the journaled
/// `tokens_after`, never a provider claim. Reasoning counts like text;
/// attachments count ≈1200 tokens per image (OMP image budget
/// order-of-magnitude) and, for other files, the base64 length scaled
/// by 3/4 (= decoded bytes, without materializing the decode) over 4.
/// Tool-call arguments are sized by a recursive walk that reproduces
/// the `serde_json` serialized length exactly (string escapes
/// included), so estimates match the old `arguments.to_string()` cost
/// without allocating or serializing the value.
#[must_use]
pub fn estimate_message_tokens(message: &Message) -> u64 {
	let mut chars = message.text.len().saturating_add(message.reasoning.len());
	for call in &message.tool_calls {
		chars = chars
			.saturating_add(call.name.len())
			.saturating_add(crate::domain::json_serialized_len(&call.arguments));
	}
	let mut tokens = u64::try_from(chars / 4 + 1).unwrap_or(u64::MAX);
	for attachment in &message.attachments {
		if attachment.is_image() {
			tokens = tokens.saturating_add(1200);
		} else {
			let decoded = attachment.data_base64.len().saturating_mul(3) / 4;
			tokens = tokens.saturating_add(u64::try_from(decoded / 4).unwrap_or(u64::MAX));
		}
	}
	tokens
}

/// Rough token estimate for a text block (`chars/4`, matching the
/// compaction sizing constant).
#[must_use]
pub fn estimate_text_tokens(text: &str) -> u64 {
	u64::try_from(text.len() / 4).unwrap_or(u64::MAX)
}

/// Rough token estimate for the ordered system context blocks.
#[must_use]
pub fn estimate_context_blocks_tokens(blocks: &[String]) -> u64 {
	blocks
		.iter()
		.fold(0u64, |total, block| total.saturating_add(estimate_text_tokens(block)))
}

/// Builds the estimated [`ContextBreakdown`] at a `ContextUsage`
/// recompute boundary from the latched system blocks, cached tool-roster
/// tokens and the stored history entries. Classification: `Tool` rows
/// are tool results, a compaction summary prefix is the summary, other
/// system rows join `system`, and remaining user/assistant rows are
/// conversation.
#[must_use]
pub fn estimate_context_breakdown(
	system_tokens: u64,
	tools_tokens: u64,
	entries: &[HistoryEntry],
) -> ContextBreakdown {
	let mut breakdown = ContextBreakdown {
		system: system_tokens,
		tools: tools_tokens,
		estimated: true,
		..ContextBreakdown::default()
	};
	for entry in entries {
		let tokens = estimate_message_tokens(&entry.message);
		let slot = if entry.message.role == MessageRole::Tool {
			&mut breakdown.tool_results
		} else if entry.message.role == MessageRole::System {
			&mut breakdown.system
		} else if entry.message.text.starts_with(COMPACTION_SUMMARY_PREFIX) {
			&mut breakdown.summary
		} else {
			&mut breakdown.conversation
		};
		*slot = slot.saturating_add(tokens);
	}
	breakdown
}

/// Append one folded entry, chaining `parent_seq` to the previous
/// entry's `seq` (linear prev-entry chain; the first entry's parent
/// is `None`). Compaction inserts its summary separately (parent =
/// `compacted_until_seq`), and sanitize-synthesized rows parent to
/// their assistant — every other row keeps the parent this assigns,
/// so a rewind that drops the tail leaves survivors' parents valid.
fn push_entry(entries: &mut Vec<HistoryEntry>, seq: u64, message: Message, step_index: u32) {
	let parent_seq = entries.last().map(|entry| entry.seq);
	entries.push(HistoryEntry::new(seq, parent_seq, message, step_index));
}

/// The single `EventKind` match behind every journal-to-history projection:
/// bulk replay (`history_snapshot_from_events`) and the live actor both go
/// through here, so a new durable kind lands in exactly one Rust branch
/// (the match is exhaustive — the compiler rejects a missing arm). A repeat
/// `prompt_id` overwrites the earlier record (last wins); the live actor
/// pre-checks duplicates before journaling, so this only matters on replay.
pub fn apply_history_event(
	entries: &mut Vec<HistoryEntry>,
	prompt_records: &mut HashMap<String, PromptRecord>,
	event: &JournalEvent,
) {
	match &event.kind {
		EventKind::UserMessage { turn_id, data } => {
			push_entry(
				entries,
				event.seq,
				Message::user_with_attachments(data.text.clone(), data.attachments.clone()),
				0,
			);
			if let Some(prompt_id) = &data.prompt_id {
				prompt_records.insert(prompt_id.clone(), PromptRecord {
					text:        data.text.clone(),
					turn_id:     turn_id.clone(),
					attachments: data.attachments.clone(),
					seq:         Some(event.seq),
				});
				evict_oldest_prompt_records(prompt_records);
			}
		},
		EventKind::AssistantMessage { data, .. } => {
			// Synthetic rows are accounting-only (billed usage from a
			// failed empty turn): never replayed as conversation, while
			// `turn_summaries` / `session_stats` still fold their usage.
			if !data.synthetic {
				push_entry(
					entries,
					event.seq,
					Message::assistant_with_reasoning(
						data.text.clone(),
						data.tool_calls.clone(),
						data.reasoning.clone(),
					),
					data.step_index,
				);
			}
		},
		EventKind::ToolResult { data, .. } => {
			let text = tool_result_text(data);
			push_entry(entries, event.seq, Message::tool(data.call_id.clone(), text), data.step_index);
		},
		// Compaction (OMP TS `buildSessionContext` latest-compaction fold,
		// ~/omp-work/packages/coding-agent/src/session/session-context.ts:413-483,
		// narrowed to a seq cut): drop every message at or before
		// `compacted_until_seq`, then head the kept tail with the framed
		// summary. Prompt idempotency records survive untouched — a
		// dropped prompt_id stays deduplicated. A second compaction
		// drops the first summary too: seqs are NOT ascending after the
		// first fold (the summary carries the newest seq at index 0), so
		// the cut is the last position at or before
		// `compacted_until_seq`, which sweeps the leading summary into
		// the dropped prefix.
		EventKind::ContextCompacted { summary, compacted_until_seq, .. } => {
			// Single-vector cut: the last position at or before
			// `compacted_until_seq` sweeps the dropped prefix (and any
			// previous leading summary, whose newest seq sits at index
			// 0) in one drain. `compacted_until_seq` is journal-written
			// by the live compaction path from the actor's entries, so
			// it is a real seq here. The summary entry parents to it;
			// kept tail entries keep the parents they were folded
			// with (the head kept entry's parent is the last dropped
			// seq), so the chain stays walkable.
			let keep_from = entries
				.iter()
				.rposition(|entry| entry.seq <= *compacted_until_seq)
				.map_or(0, |index| index + 1);
			entries.drain(..keep_from);
			let summary_message = if summary.trim().is_empty() {
				Message::user(COMPACTION_SUMMARY_UNAVAILABLE)
			} else {
				compaction_summary_message(summary)
			};
			entries.insert(
				0,
				HistoryEntry::new(event.seq, Some(*compacted_until_seq), summary_message, 0),
			);
		},
		// Soft context shake: replace each masked heavy tool result with its
		// `artifact://` stub and atomically clear reasoning + provider tool
		// signatures on every completed assistant row at or before this
		// event (including rows between `masked_until_seq` and the event).
		// Pure projection: no I/O, journal untouched; a later rewind past
		// this event simply replays without it and restores the originals.
		EventKind::ContextMasked { masked_results, .. } => {
			for entry in entries.iter_mut() {
				if entry.message.role == MessageRole::Tool
					&& let Some(call_id) = entry.message.tool_call_id.as_deref()
					&& let Some(masked) = masked_results.iter().find(|item| {
						// Seq match is sanitize-proof (live ids may be
						// renamed duplicates); call_id fallback keeps
						// pre-tool_seq journal events working.
						if item.tool_seq != 0 {
							item.tool_seq == entry.seq
						} else {
							item.call_id == call_id
						}
					}) {
					entry.message.text = masked_tool_stub(&masked.artifact_ref, masked.original_bytes);
				}
				if entry.message.role == MessageRole::Assistant && entry.seq <= event.seq {
					entry.message.reasoning.clear();
					for call in &mut entry.message.tool_calls {
						call.thought_signature = None;
					}
				}
			}
		},
		EventKind::TurnFinished { .. } => {},
		EventKind::TtsrInjection { injection, .. } => {
			if !injection.is_empty() {
				push_entry(
					entries,
					event.seq,
					Message::user(format!("<system-reminder>\n{injection}\n</system-reminder>")),
					0,
				);
			}
		},
		// Non-message journal kinds are folded out of history (cf. omp2 fold ignoring unknown kinds,
		// ~/tmp/omp2-blyzer/crates/session/src/fold.rs:23-36).
		EventKind::SessionRenamed { .. } => {},
	}
}

/// Folds durable journal events into a [`HistorySnapshot`] in journal order.
#[must_use]
pub fn history_snapshot_from_events(events: &[JournalEvent]) -> HistorySnapshot {
	let mut snapshot = HistorySnapshot::default();
	for event in events {
		apply_history_event(&mut snapshot.entries, &mut snapshot.prompt_records, event);
	}
	snapshot
}

/// Builds the portable message history from durable journal events.
#[must_use]
pub fn history_from_events(events: &[JournalEvent]) -> Vec<Message> {
	history_snapshot_from_events(events)
		.entries
		.into_iter()
		.map(|entry| entry.message)
		.collect()
}

/// Last successful todo phases from durable tool results, for actor restore
/// on session reopen. New journals carry the tool `name`; older journals are
/// recognized by a details object holding both `phases` and `op` (the todo
/// details shape written by execute_todo).
#[must_use]
pub fn todo_phases_from_events(events: &[JournalEvent]) -> Vec<Value> {
	let mut phases: Vec<Value> = Vec::new();
	for event in events {
		if let EventKind::ToolResult { data, .. } = &event.kind {
			if !data.ok {
				continue;
			}
			if is_todo_tool_result(data) {
				if let Some(array) = data
					.details
					.as_ref()
					.and_then(|details| details.get("phases"))
					.and_then(Value::as_array)
				{
					phases = array.clone();
				}
			}
		}
	}
	phases
}

#[must_use]
pub fn tool_result_text(data: &crate::domain::ToolResultData) -> String {
	if data.ok {
		return data.content.clone().unwrap_or_default();
	}
	match (&data.error, &data.content) {
		(Some(error), Some(content)) if !content.is_empty() => {
			format!("Error ({}): {}\n{}", error.code.as_str(), error.message, content)
		},
		(Some(error), _) => format!("Error ({}): {}", error.code.as_str(), error.message),
		(None, Some(content)) => content.clone(),
		(None, None) => "Tool failed".to_string(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::{
		AssistantMessageData, MASKED_TOOL_STUB_PREFIX, MaskedToolRef, ToolCall, ToolResultData,
		UserMessageData,
	};

	fn event(seq: u64, kind: EventKind) -> JournalEvent {
		JournalEvent { seq, event_id: format!("ev-{seq}"), ts: seq * 100, kind }
	}

	fn assistant(seq: u64, text: &str, reasoning: &str, signature: Option<&str>) -> JournalEvent {
		event(seq, EventKind::AssistantMessage {
			turn_id: format!("t{seq}"),
			data:    AssistantMessageData {
				text:       text.to_string(),
				tool_calls: if signature.is_some() {
					vec![ToolCall {
						id:                if seq == 2 {
							"c1".to_string()
						} else {
							format!("c{seq}")
						},
						name:              "bash".to_string(),
						arguments:         serde_json::json!({"command": "ls"}),
						thought_signature: signature.map(str::to_string),
					}]
				} else {
					Vec::new()
				},
				reasoning:  reasoning.to_string(),
				usage:      None,
				model:      Some("m".to_string()),
				synthetic:  false,
				step_index: 0,
			},
		})
	}

	fn mask_events() -> Vec<JournalEvent> {
		vec![
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "ask".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			assistant(2, "run ls", "old-think", Some("sig-old")),
			event(3, EventKind::ToolResult {
				turn_id: "t1".to_string(),
				data:    ToolResultData {
					call_id:             "c1".to_string(),
					name:                Some("bash".to_string()),
					ok:                  true,
					content:             Some("ORIGINAL-HEAVY-OUTPUT".to_string()),
					error:               None,
					truncated:           false,
					external_content:    false,
					edit_context_before: None,
					edit_context_after:  None,
					details:             None,
					duration_ms:         None,
					step_index:          0,
				},
			}),
			assistant(4, "mid answer", "mid-think", Some("sig-mid")),
			event(5, EventKind::ContextMasked {
				masked_until_seq: 3,
				masked_results:   vec![MaskedToolRef {
					call_id:        "c1".to_string(),
					tool_seq:       3,
					artifact_ref:   "7".to_string(),
					original_bytes: 22,
				}],
				tokens_before:    900,
				tokens_after:     120,
				model:            Some("m".to_string()),
			}),
			assistant(6, "after answer", "after-think", Some("sig-after")),
		]
	}

	#[test]
	fn context_masked_fold_replaces_stub_and_clears_reasoning_signature_scope() {
		let events = mask_events();
		let snapshot = history_snapshot_from_events(&events);
		// Tool result at or before masked_until_seq becomes the normalized stub.
		let tool = snapshot
			.entries
			.iter()
			.find(|entry| entry.message.role == MessageRole::Tool)
			.expect("tool entry");
		assert_eq!(tool.message.text, masked_tool_stub("artifact://7", 22));
		assert!(tool.message.text.starts_with(MASKED_TOOL_STUB_PREFIX));
		// Assistant seq 2 (before masked_until) and seq 4 (between mask boundary
		// and event seq) lose reasoning + signature atomically.
		for seq in [2, 4] {
			let entry = snapshot
				.entries
				.iter()
				.find(|entry| entry.seq == seq)
				.expect("assistant entry");
			assert!(entry.message.reasoning.is_empty(), "seq {seq} reasoning cleared");
			assert!(
				entry
					.message
					.tool_calls
					.iter()
					.all(|call| call.thought_signature.is_none()),
				"seq {seq} signatures cleared"
			);
		}
		// An assistant row after the event keeps its reasoning and signature.
		let after = snapshot
			.entries
			.iter()
			.find(|entry| entry.seq == 6)
			.expect("after entry");
		assert_eq!(after.message.reasoning, "after-think");
		assert_eq!(after.message.tool_calls[0].thought_signature.as_deref(), Some("sig-after"));
	}

	#[test]
	fn context_masked_fold_open_matches_incremental_apply_and_rewind_restores() {
		let events = mask_events();
		let open = history_snapshot_from_events(&events);
		let mut entries = Vec::new();
		let mut records = HashMap::new();
		for event in &events {
			apply_history_event(&mut entries, &mut records, event);
		}
		assert_eq!(
			serde_json::to_value(&open.entries).expect("open json"),
			serde_json::to_value(&entries).expect("live json"),
			"fold_open_session == apply_history_event parity"
		);
		// Rewind past the ContextMasked event (truncate journal before seq 5)
		// replays the unmasked originals: stub and cleared signatures restored.
		let rewound = history_snapshot_from_events(&events[..4]);
		let tool = rewound
			.entries
			.iter()
			.find(|entry| entry.message.role == MessageRole::Tool)
			.expect("tool entry");
		assert_eq!(tool.message.text, "ORIGINAL-HEAVY-OUTPUT");
		let assistant = rewound
			.entries
			.iter()
			.find(|entry| entry.seq == 2)
			.expect("assistant entry");
		assert_eq!(assistant.message.reasoning, "old-think");
		assert_eq!(assistant.message.tool_calls[0].thought_signature.as_deref(), Some("sig-old"));
	}
}
