use std::collections::HashMap;

use crate::domain::{HistoryEntry, Message, MessageRole};

/// Ensures every assistant tool_call has exactly one paired tool result
/// before a new model request, and neutralizes journals the live path
/// cannot produce but replay can carry (OMP TS
/// `transform-messages.ts:855-875,986,1000-1063` drops orphan results
/// and dedups ids/items likewise):
/// - a `Tool` message is kept only inside the contiguous window right
///   after its assistant, matched to the first still-unmatched call
///   with that id; orphan and duplicate results are dropped;
/// - missing results are synthesized (`interrupted before execution`);
/// - tool-call ids repeat across a whole history (providers reuse
///   slots), so the n-th occurrence of an id is rewritten `id#n` on
///   both the call and its paired result, bumping `n` past any id
///   present literally in the history or already generated;
/// - a blank assistant with no calls is dropped unless it carries
///   reasoning (reasoning-only replies replay, cf.
///   `transform-messages.ts:972-976`).
#[must_use]
pub fn sanitize_history(history: &[Message]) -> Vec<Message> {
	sanitize_history_indexed(history)
		.into_iter()
		.map(|(message, _, _synthetic)| message)
		.collect()
}

/// [`sanitize_history`] over stored [`HistoryEntry`] rows: kept rows
/// retain their `seq`/`parent_seq` with the (possibly id-rewritten)
/// message, dropped rows lose theirs, and a synthesized
/// missing-result row is an entry whose `seq` and `parent_seq` are
/// both its assistant's seq (duplicate seqs are harmless for the
/// compaction fold, which only cuts at user boundaries past the
/// assistant). This is the sole sanitize path the actor uses; the
/// former parallel-seq variant is gone, so entry/message desync is
/// impossible by construction.
#[must_use]
pub fn sanitize_history_entries(entries: &[HistoryEntry]) -> Vec<HistoryEntry> {
	let messages: Vec<Message> = entries.iter().map(|entry| entry.message.clone()).collect();
	sanitize_history_indexed(&messages)
		.into_iter()
		.map(|(message, source, synthetic)| {
			let source_entry = &entries[source];
			if synthetic {
				HistoryEntry::new(
					source_entry.seq,
					Some(source_entry.seq),
					message,
				)
			} else {
				HistoryEntry::new(source_entry.seq, source_entry.parent_seq, message)
			}
		})
		.collect()
}

/// Core walk returning `(message, source_index, synthetic)` per kept
/// row; `synthetic` marks rows the walk itself created (missing
/// tool results), whose source index is their assistant's.
fn sanitize_history_indexed(history: &[Message]) -> Vec<(Message, usize, bool)> {
	let mut out: Vec<(Message, usize, bool)> = Vec::new();
	let mut call_counts: HashMap<String, usize> = HashMap::new();
	let original_ids: std::collections::HashSet<String> = history
		.iter()
		.flat_map(|message| message.tool_calls.iter().map(|call| call.id.clone()))
		.collect();
	let mut generated_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
	let mut index = 0;
	while index < history.len() {
		let message = &history[index];
		if message.role == MessageRole::Assistant && !message.tool_calls.is_empty() {
			// (original id, replay id) per call, in call order.
			let mut pending: Vec<(String, String)> = Vec::with_capacity(message.tool_calls.len());
			for call in &message.tool_calls {
				let count = {
					let entry = call_counts.entry(call.id.clone()).or_insert(0);
					*entry += 1;
					*entry
				};
				let replay_id = if count == 1 {
					call.id.clone()
				} else {
					let mut suffix = count;
					let mut candidate = format!("{}#{suffix}", call.id);
					while original_ids.contains(&candidate) || generated_ids.contains(&candidate) {
						suffix += 1;
						candidate = format!("{}#{suffix}", call.id);
					}
					candidate
				};
				generated_ids.insert(replay_id.clone());
				pending.push((call.id.clone(), replay_id));
			}
			let mut assistant = message.clone();
			for (call, (_, replay_id)) in assistant.tool_calls.iter_mut().zip(&pending) {
				call.id = replay_id.clone();
			}
			out.push((assistant, index, false));
			let mut cursor = index + 1;
			while cursor < history.len() && history[cursor].role == MessageRole::Tool {
				let tool = &history[cursor];
				if let Some(call_id) = &tool.tool_call_id {
					if let Some(position) = pending.iter().position(|(original, _)| original == call_id)
					{
						let (_, replay_id) = pending.remove(position);
						let mut kept = tool.clone();
						kept.tool_call_id = Some(replay_id);
						out.push((kept, cursor, false));
					}
					// No unmatched call with this id: orphan or
					// duplicate result — dropped, never replayed.
				}
				cursor += 1;
			}
			for (_, replay_id) in pending {
					out.push((
						Message::tool(
							replay_id,
							"interrupted before execution; not retried".to_string(),
						),
						index,
						true,
					));
				}
			index = cursor;
		} else if message.role == MessageRole::Tool {
			// Outside any assistant's contiguous tool window: orphan.
			index += 1;
		} else if message.role == MessageRole::Assistant
			&& message.tool_calls.is_empty()
			&& message.text.trim().is_empty()
			&& message.reasoning.trim().is_empty()
		{
			index += 1;
		} else {
			out.push((message.clone(), index, false));
			index += 1;
		}
	}
	out
}
