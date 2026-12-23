use std::collections::HashMap;

use serde_json::Value;

use crate::domain::{EventKind, JournalEvent, Message};

/// Idempotency record for one user prompt, keyed by `prompt_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptRecord {
	pub text: String,
	pub turn_id: String,
	pub seq: Option<u64>,
	pub attachments: Vec<crate::domain::Attachment>,
}

/// Retention bound for journaled prompt idempotency records. Beyond this,
/// the oldest (lowest journal seq) records are evicted FIFO; a retry of an
/// evicted `prompt_id` re-executes instead of deduplicating. Queued
/// (seq-`None`, not yet journaled) records are never counted or evicted.
pub const MAX_PROMPT_RECORDS: usize = 512;

/// Evicts oldest journaled records until at most [`MAX_PROMPT_RECORDS`]
/// remain. Insertion order for journaled records is journal-seq order, so
/// the minimum seq is the FIFO head.
pub fn evict_oldest_prompt_records(records: &mut HashMap<String, PromptRecord>) {
	loop {
		if records.values().filter(|record| record.seq.is_some()).count() <= MAX_PROMPT_RECORDS {
			break;
		}
		let oldest = records
			.iter()
			.filter_map(|(prompt_id, record)| record.seq.map(|seq| (seq, prompt_id)))
			.min_by_key(|(seq, _)| *seq)
			.map(|(_, prompt_id)| prompt_id.clone());
		match oldest {
			Some(prompt_id) => {
				records.remove(&prompt_id);
			},
			None => break,
		}
	}
}

/// Pure journal-to-actor-state projection: history plus the prompt
/// idempotency records rebuilt from the same events, in journal order.
#[derive(Debug, Clone, Default)]
pub struct HistorySnapshot {
	pub messages: Vec<Message>,
	/// Journal seq parallel to `messages` (the synthetic compaction
	/// summary carries its `session.compacted` event's seq); the actor
	/// keeps the same vector so cut points survive reopen.
	pub history_seqs: Vec<u64>,
	pub prompt_records: HashMap<String, PromptRecord>,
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
			.saturating_add(json_len(&call.arguments));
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

/// Exact length of the `serde_json` serialization of `value`, computed
/// by walking instead of serializing: strings are quoted with the same
/// escape widths serde_json emits (`\"`/`\\`/short control escapes = 2,
/// other control chars = 6 for `\u00xx`, everything else raw UTF-8),
/// containers add brackets and separators, and numbers are measured
/// through their `Display` impl with a counting writer (no alloc).
fn json_len(value: &Value) -> usize {
	match value {
		Value::Null => 4,
		Value::Bool(true) => 4,
		Value::Bool(false) => 5,
		Value::Number(number) => {
			struct CountingWriter(usize);
			impl std::fmt::Write for CountingWriter {
				fn write_str(&mut self, s: &str) -> std::fmt::Result {
					self.0 = self.0.saturating_add(s.len());
					Ok(())
				}
			}
			let mut counter = CountingWriter(0);
			let _ = std::fmt::Write::write_fmt(&mut counter, format_args!("{number}"));
			counter.0
		},
		Value::String(s) => json_string_len(s),
		Value::Array(items) => {
			let mut len = 2usize;
			for (index, item) in items.iter().enumerate() {
				if index > 0 {
					len = len.saturating_add(1);
				}
				len = len.saturating_add(json_len(item));
			}
			len
		},
		Value::Object(map) => {
			// serde_json preserves insertion order (preserve_order) or
			// sorts keys (BTreeMap); either way the total length is the
			// same sum of key/value lengths plus separators.
			let mut len = 2usize;
			for (index, (key, item)) in map.iter().enumerate() {
				if index > 0 {
					len = len.saturating_add(1);
				}
				len = len
					.saturating_add(json_string_len(key))
					.saturating_add(1)
					.saturating_add(json_len(item));
			}
			len
		},
	}
}

/// Length of `value` as a quoted serde_json string (see [`json_len`]).
fn json_string_len(value: &str) -> usize {
	let mut len = 2usize;
	for ch in value.chars() {
		len = len.saturating_add(match ch {
			'"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
			c if (c as u32) < 0x20 => 6,
			c => c.len_utf8(),
		});
	}
	len
}

/// The single `EventKind` match behind every journal-to-history projection:
/// bulk replay (`history_snapshot_from_events`) and the live actor both go
/// through here, so a new durable kind lands in exactly one Rust branch
/// (the match is exhaustive — the compiler rejects a missing arm). A repeat
/// `prompt_id` overwrites the earlier record (last wins); the live actor
/// pre-checks duplicates before journaling, so this only matters on replay.
pub fn apply_history_event(
	messages: &mut Vec<Message>,
	history_seqs: &mut Vec<u64>,
	prompt_records: &mut HashMap<String, PromptRecord>,
	event: &JournalEvent,
) {
	match &event.kind {
		EventKind::UserMessage { turn_id, data } => {
			messages.push(Message::user_with_attachments(data.text.clone(), data.attachments.clone()));
			history_seqs.push(event.seq);
			if let Some(prompt_id) = &data.prompt_id {
				prompt_records.insert(
					prompt_id.clone(),
					PromptRecord {
						text: data.text.clone(),
						turn_id: turn_id.clone(),
						attachments: data.attachments.clone(),
						seq: Some(event.seq),
					},
				);
				evict_oldest_prompt_records(prompt_records);
			}
		},
		EventKind::AssistantMessage { data, .. } => {
			// Synthetic rows are accounting-only (billed usage from a
			// failed empty turn): never replayed as conversation, while
			// `turn_summaries` / `session_stats` still fold their usage.
			if !data.synthetic {
				messages.push(Message::assistant_with_reasoning(
					data.text.clone(),
					data.tool_calls.clone(),
					data.reasoning.clone(),
				));
				history_seqs.push(event.seq);
			}
		},
		EventKind::ToolResult { data, .. } => {
			let text = tool_result_text(data);
			messages.push(Message::tool(data.call_id.clone(), text));
			history_seqs.push(event.seq);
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
			let keep_from = history_seqs
				.iter()
				.rposition(|seq| *seq <= *compacted_until_seq)
				.map_or(0, |index| index + 1);
			messages.drain(..keep_from);
			history_seqs.drain(..keep_from);
			if summary.trim().is_empty() {
				messages.insert(0, Message::user(COMPACTION_SUMMARY_UNAVAILABLE));
			} else {
				messages.insert(0, compaction_summary_message(summary));
			}
			history_seqs.insert(0, event.seq);
		},
		EventKind::TurnFinished { .. } => {},
		// Non-message journal kinds are folded out of history (cf. omp2 fold ignoring unknown kinds, ~/tmp/omp2-blyzer/crates/session/src/fold.rs:23-36).
		EventKind::SessionRenamed { .. } => {},
	}
}

/// Folds durable journal events into a [`HistorySnapshot`] in journal order.
#[must_use]
pub fn history_snapshot_from_events(events: &[JournalEvent]) -> HistorySnapshot {
	let mut snapshot = HistorySnapshot::default();
	for event in events {
		apply_history_event(
			&mut snapshot.messages,
			&mut snapshot.history_seqs,
			&mut snapshot.prompt_records,
			event,
		);
	}
	snapshot
}

/// Builds the portable message history from durable journal events.
#[must_use]
pub fn history_from_events(events: &[JournalEvent]) -> Vec<Message> {
	history_snapshot_from_events(events).messages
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
			let is_todo = data.name.as_deref() == Some("todo")
				|| (data.name.is_none()
					&& data.details.as_ref().is_some_and(|details| {
						details.get("phases").is_some() && details.get("op").is_some()
					}));
			if is_todo {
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

