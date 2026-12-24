use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::domain::{
	EventKind, JournalEvent, ModelUsage, SessionStats, TimelineItem, TurnStatus, TurnSummary,
};

/// Finds user-initiated turns that never reached a durable `turn.finished`.
#[must_use]
pub fn interrupted_turns(events: &[JournalEvent]) -> Vec<String> {
	let mut finished = std::collections::HashSet::new();
	for event in events {
		if let EventKind::TurnFinished { turn_id, .. } = &event.kind {
			finished.insert(turn_id.clone());
		}
	}
	let mut interrupted = Vec::new();
	let mut seen = std::collections::HashSet::new();
	for event in events {
		if let EventKind::UserMessage { turn_id, .. } = &event.kind
			&& !finished.contains(turn_id)
			&& seen.insert(turn_id.clone())
		{
			interrupted.push(turn_id.clone());
		}
	}
	interrupted
}

/// Finds assistant tool calls that have no matching durable tool result.
#[must_use]
pub fn interrupted_tool_calls(events: &[JournalEvent]) -> Vec<String> {
	let mut results = std::collections::HashSet::new();
	for event in events {
		if let EventKind::ToolResult { data, .. } = &event.kind {
			results.insert(data.call_id.clone());
		}
	}
	let mut interrupted = Vec::new();
	for event in events {
		if let EventKind::AssistantMessage { data, .. } = &event.kind {
			for call in &data.tool_calls {
				if !results.contains(&call.id) && !interrupted.contains(&call.id) {
					interrupted.push(call.id.clone());
				}
			}
		}
	}
	interrupted
}

pub(crate) fn add_usage(into: &mut Option<ModelUsage>, usage: &ModelUsage) {
	if usage.input_tokens.is_none()
		&& usage.output_tokens.is_none()
		&& usage.cache_read_tokens.is_none()
		&& usage.cache_write_tokens.is_none()
		&& usage.reasoning_tokens.is_none()
		&& usage.ttft_ms.is_none()
		&& usage.duration_ms.is_none()
		&& usage.cost.is_none()
		&& usage.premium_requests.is_none()
	{
		return;
	}
	let slot = into.get_or_insert_with(ModelUsage::default);
	let mut add = |field: &mut Option<u64>, value: Option<u64>| {
		if let Some(value) = value {
			*field = Some(field.unwrap_or(0).saturating_add(value));
		}
	};
	add(&mut slot.input_tokens, usage.input_tokens);
	add(&mut slot.output_tokens, usage.output_tokens);
	add(&mut slot.cache_read_tokens, usage.cache_read_tokens);
	add(&mut slot.cache_write_tokens, usage.cache_write_tokens);
	add(&mut slot.reasoning_tokens, usage.reasoning_tokens);
	// TTFT is a latency, not a counter: a turn/session rollup keeps the
	// first measured request's value (time to the turn's first token).
	if slot.ttft_ms.is_none() {
		slot.ttft_ms = usage.ttft_ms;
	}
	// Durations sum per-request stream time so footer throughput divides
	// by model time (OMP TS usage-row.ts:64-69), never by the whole
	// multi-step turn wall-clock (which includes tool execution).
	add(&mut slot.duration_ms, usage.duration_ms);
	if let Some(cost) = usage.cost.filter(|cost| cost.is_finite()) {
		slot.cost = Some(slot.cost.unwrap_or(0.0) + cost);
	}
	add(&mut slot.premium_requests, usage.premium_requests);
}

/// Per-turn rollups folded from durable journal events in journal order.
/// A turn with no `turn.finished` is `interrupted` when its user message
/// never finished (see [`interrupted_turns`]), else `open`.
#[must_use]
pub fn turn_summaries(events: &[JournalEvent]) -> Vec<TurnSummary> {
	let interrupted: std::collections::HashSet<String> = interrupted_turns(events)
		.into_iter()
		.collect();
	let mut turns: Vec<TurnSummary> = Vec::new();
	let mut index_by_id: HashMap<String, usize> = HashMap::new();
	for event in events {
		if let EventKind::ContextCompacted { usage, model, .. } = &event.kind {
			// Compaction carries no turn_id: its summarization call was
			// made on behalf of the most recent (in-flight) turn, so
			// fold its billed usage there; with no prior turn it counts
			// only in `session_stats`.
			if let Some(usage) = usage
				&& let Some(summary) = turns.last_mut()
			{
				add_usage(&mut summary.usage, usage);
				if model.is_some() {
					summary.model = model.clone();
				}
			}
			continue;
		}
		let turn_id = match &event.kind {
			EventKind::UserMessage { turn_id, .. }
			| EventKind::AssistantMessage { turn_id, .. }
			| EventKind::ToolResult { turn_id, .. }
			| EventKind::TurnFinished { turn_id, .. } => turn_id,
			EventKind::SessionRenamed { .. } => continue,
			EventKind::ContextCompacted { .. } => continue,
		};
		let index = match index_by_id.get(turn_id) {
			Some(&index) => index,
			None => {
				index_by_id.insert(turn_id.clone(), turns.len());
				turns.push(TurnSummary {
					turn_id: turn_id.clone(),
					started_at: event.ts,
					finished_at: None,
					status: "open".to_string(),
					usage: None,
					seq_start: event.seq,
					seq_end: None,
					tool_calls: 0,
					tool_errors: 0,
					model: None,
				});
				turns.len() - 1
			},
		};
		let summary = &mut turns[index];
		summary.seq_end = Some(event.seq);
		match &event.kind {
			EventKind::AssistantMessage { data, .. } => {
				if let Some(usage) = &data.usage {
					add_usage(&mut summary.usage, usage);
				}
				if data.model.is_some() {
					summary.model = data.model.clone();
				}
				summary.tool_calls += data.tool_calls.len() as u64;
			},
			EventKind::ToolResult { data, .. } => {
				if !data.ok {
					summary.tool_errors += 1;
				}
			},
			EventKind::TurnFinished { data, .. } => {
				summary.finished_at = Some(event.ts);
				summary.status = match data.status {
					TurnStatus::Completed => "completed",
					TurnStatus::Cancelled => "cancelled",
					TurnStatus::Failed => "failed",
				}
				.to_string();
			},
			_ => {},
		}
	}
	for summary in &mut turns {
		if summary.status == "open" && interrupted.contains(summary.turn_id.as_str()) {
			summary.status = "interrupted".to_string();
		}
	}
	turns
}

/// Whole-session counters folded from durable journal events.
#[must_use]
pub fn session_stats(events: &[JournalEvent]) -> SessionStats {
	let mut stats = SessionStats::default();
	let mut seen_turns = std::collections::HashSet::new();
	let mut usage_total: Option<ModelUsage> = None;
	for event in events {
		match &event.kind {
			EventKind::UserMessage { turn_id, .. } => {
				seen_turns.insert(turn_id.clone());
				stats.user_messages += 1;
			},
			EventKind::AssistantMessage { turn_id, data, .. } => {
				seen_turns.insert(turn_id.clone());
				stats.assistant_messages += 1;
				stats.tool_calls += data.tool_calls.len() as u64;
				if let Some(usage) = &data.usage {
					add_usage(&mut usage_total, usage);
				}
			},
			EventKind::ToolResult { turn_id, data, .. } => {
				seen_turns.insert(turn_id.clone());
				stats.tool_results += 1;
				if !data.ok {
					stats.tool_errors += 1;
				}
			},
			EventKind::TurnFinished { turn_id, .. } => {
				seen_turns.insert(turn_id.clone());
			},
			EventKind::ContextCompacted { usage, .. } => {
				stats.compactions += 1;
				if let Some(usage) = usage {
					add_usage(&mut usage_total, usage);
				}
			},
			EventKind::SessionRenamed { .. } => {},
		}
	}
	stats.turns = seen_turns.len() as u64;
	if let Some(total) = usage_total {
		stats.tokens_in = total.input_tokens;
		stats.tokens_out = total.output_tokens;
		stats.cache_read_tokens = total.cache_read_tokens;
		stats.cache_write_tokens = total.cache_write_tokens;
		stats.reasoning_tokens = total.reasoning_tokens;
		// Session total sums every disjoint counter the session
		// rows show (OMP session-stats.ts:103): input + output +
		// cache-read + cache-write. Reasoning stays excluded: it
		// is already inside output.
		let total_tokens = [
			total.input_tokens,
			total.output_tokens,
			total.cache_read_tokens,
			total.cache_write_tokens,
		]
		.into_iter()
		.fold(None, |acc: Option<u64>, value| {
			value.map(|value| acc.unwrap_or(0).saturating_add(value)).or(acc)
		});
		stats.total_tokens = total_tokens;
		stats.cost = total.cost;
		stats.premium_requests = total.premium_requests;
		stats.ttft_ms = total.ttft_ms;
		stats.duration_ms = total.duration_ms;
	}
	stats
}

/// Replay watermark over the raw journal events, computed
/// pre-projection: `(max seq, max ts)`, each `None` for an empty
/// journal. Timeline rows cannot substitute: a merged tool row keeps
/// its call-site `seq`/`ts` (the result's instant rides only in
/// `finished_at`, its seq nowhere), unfinished/synthetic rows project
/// nothing, and a trailing durable event with no row of its own would
/// leave a timeline-derived watermark short — replay would then
/// accept (double-apply) events already folded into the snapshot.
/// Clients seed their dedup cursor from these scalars instead.
#[must_use]
pub fn journal_watermark(events: &[JournalEvent]) -> (Option<u64>, Option<u64>) {
	(events.iter().map(|event| event.seq).max(), events.iter().map(|event| event.ts).max())
}

/// Timeline projection folded from durable journal events in journal order:
/// messages and turn notices in event order, tool rows at their call site
/// merged in place with the matching result (`finished` marks resolution).
/// Unresolved calls keep `finished: false` for the UI to render as
/// interrupted placeholders. `SessionRenamed` produces no row.
#[must_use]
pub fn project_timeline(events: &[JournalEvent]) -> Vec<TimelineItem> {
	let mut items: Vec<TimelineItem> = Vec::new();
	let mut tool_index: HashMap<String, usize> = HashMap::new();
	for event in events {
		match &event.kind {
			EventKind::UserMessage { turn_id, data } => {
				items.push(TimelineItem::Message {
					seq: event.seq,
					ts: event.ts,
					turn_id: turn_id.clone(),
					role: "user".to_string(),
					text: data.text.clone(),
					thinking: String::new(),
					tool_calls: Vec::new(),
					usage: None,
					model: None,
					attachments: data.attachments.clone(),
				});
			},
			// Synthetic rows are accounting-only: skipping them here
			// keeps empty/reasoning-only bubbles out of the reopened
			// timeline (folds read the journal directly and are
			// unaffected).
			EventKind::AssistantMessage { data, .. } if data.synthetic => {},
			EventKind::AssistantMessage { turn_id, data } => {
				items.push(TimelineItem::Message {
					seq: event.seq,
					ts: event.ts,
					turn_id: turn_id.clone(),
					role: "assistant".to_string(),
					text: data.text.clone(),
					thinking: data.reasoning.clone(),
					tool_calls: data.tool_calls.clone(),
					usage: data.usage.clone(),
					model: data.model.clone(),
					attachments: Vec::new(),
				});
				for call in &data.tool_calls {
					tool_index.insert(call.id.clone(), items.len());
					items.push(TimelineItem::Tool {
						seq: event.seq,
						ts: event.ts,
						turn_id: turn_id.clone(),
						call_id: call.id.clone(),
						name: call.name.clone(),
						arguments: call.arguments.clone(),
						content: None,
						error: None,
						ok: true,
						truncated: false,
						details: None,
						edit_context_before: None,
						edit_context_after: None,
						finished: false,
						finished_at: None,
					});
				}
			},
			EventKind::ToolResult { turn_id, data } => match tool_index.get(&data.call_id).copied() {
				Some(index) => {
					if let TimelineItem::Tool {
						content,
						error,
						ok,
						truncated,
						details,
						edit_context_before,
						edit_context_after,
						finished,
						finished_at,
						..
					} = &mut items[index]
					{
						*content = data.content.clone();
						*error = data.error.clone();
						*ok = data.ok;
						*truncated = data.truncated;
						*details = data.details.clone();
						*edit_context_before = data.edit_context_before.clone();
						*edit_context_after = data.edit_context_after.clone();
						*finished = true;
						*finished_at = Some(event.ts);
					}
				},
				None => {
					tool_index.insert(data.call_id.clone(), items.len());
					items.push(TimelineItem::Tool {
						seq: event.seq,
						ts: event.ts,
						turn_id: turn_id.clone(),
						call_id: data.call_id.clone(),
						name: String::new(),
						arguments: Value::Null,
						content: data.content.clone(),
						error: data.error.clone(),
						ok: data.ok,
						truncated: data.truncated,
						details: data.details.clone(),
						edit_context_before: data.edit_context_before.clone(),
						edit_context_after: data.edit_context_after.clone(),
						finished: true,
						finished_at: Some(event.ts),
					});
				},
			},
			EventKind::TurnFinished { turn_id, data } => {
				items.push(TimelineItem::Notice {
					seq: event.seq,
					ts: event.ts,
					turn_id: turn_id.clone(),
					status: match data.status {
						TurnStatus::Completed => "completed",
						TurnStatus::Cancelled => "cancelled",
						TurnStatus::Failed => "failed",
					}
					.to_string(),
					error: data.error.clone(),
					reason: data.reason.clone(),
				});
			},
			EventKind::ContextCompacted { summary, tokens_before, tokens_after, .. } => {
				items.push(TimelineItem::Compaction {
					seq: event.seq,
					ts: event.ts,
					summary: summary.clone(),
					tokens_before: *tokens_before,
					tokens_after: *tokens_after,
				});
			},
			EventKind::SessionRenamed { .. } => {},
		}
	}
	items
}

/// Fork-boundary turn summaries: a fork prefix cut at `boundary` leaves
/// its last turn open by construction, not by interruption. The snapshot
/// assembly suppresses the `interrupted_turns` marker for that turn, so
/// the summary must not keep rendering it as a perpetually-running open
/// turn either: an open turn whose initiating user seq is at/below the
/// boundary folds to `interrupted` (finished turns are untouched, and
/// genuinely interrupted post-boundary turns already fold that way).
#[must_use]
pub fn turn_summaries_forked(events: &[JournalEvent], boundary: u64) -> Vec<TurnSummary> {
	let mut user_seq: HashMap<&str, u64> = HashMap::new();
	for event in events {
		if let EventKind::UserMessage { turn_id, .. } = &event.kind {
			user_seq.entry(turn_id.as_str()).or_insert(event.seq);
		}
	}
	let mut turns = turn_summaries(events);
	for summary in &mut turns {
		if summary.status == "open"
			&& user_seq.get(summary.turn_id.as_str()).is_none_or(|seq| *seq <= boundary)
		{
			summary.status = "interrupted".to_string();
		}
	}
	turns
}

/// Fork-boundary timeline: a tool call at/below the fork `boundary` with
/// no durable result was cut by construction, not left running. Its row
/// folds to finished (`finished_at` = call-site ts) with `ok: false` and
/// no content/error — the same error-row rendering a live interrupted
/// tool gets — instead of an unresolved row that spins forever.
/// Resolved rows and post-boundary calls are untouched.
#[must_use]
pub fn project_timeline_forked(events: &[JournalEvent], boundary: u64) -> Vec<TimelineItem> {
	let mut items = project_timeline(events);
	for item in &mut items {
		if let TimelineItem::Tool { seq, ts, ok, finished, finished_at, .. } = item {
			if *seq <= boundary && !*finished {
				*finished = true;
				*ok = false;
				*finished_at = Some(*ts);
			}
		}
	}
	items
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::{AssistantMessageData, ToolCall, ToolResultData, UserMessageData};

	fn event(seq: u64, ts: u64, kind: EventKind) -> JournalEvent {
		JournalEvent { seq, event_id: format!("ev-{seq}"), ts, kind }
	}

	fn row_seq_ts(item: &TimelineItem) -> (u64, u64) {
		match item {
			TimelineItem::Message { seq, ts, .. }
			| TimelineItem::Tool { seq, ts, .. }
			| TimelineItem::Notice { seq, ts, .. }
			| TimelineItem::Compaction { seq, ts, .. } => (*seq, *ts),
		}
	}

	#[test]
	fn watermark_covers_merged_tool_result_and_synthetic_tail() {
		let events = vec![
			event(
				1,
				100,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "hi".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(
				2,
				200,
				EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data: AssistantMessageData {
						text: String::new(),
						tool_calls: vec![ToolCall {
							id: "call-1".to_string(),
							name: "probe".to_string(),
							arguments: Value::Null,
						}],
						reasoning: String::new(),
						usage: None,
						model: Some("m".to_string()),
						synthetic: false,
					},
				},
			),
			event(
				3,
				300,
				EventKind::ToolResult {
					turn_id: "t1".to_string(),
					data: ToolResultData {
						call_id: "call-1".to_string(),
						name: Some("probe".to_string()),
						ok: true,
						content: Some("done".to_string()),
						error: None,
						truncated: false,
						edit_context_before: None,
						edit_context_after: None,
						details: None,
					},
				},
			),
			event(
				4,
				400,
				EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data: AssistantMessageData {
						text: String::new(),
						tool_calls: Vec::new(),
						reasoning: String::new(),
						usage: None,
						model: None,
						synthetic: true,
					},
				},
			),
		];
		// The timeline alone undercounts: the merged tool row keeps
		// call-site seq/ts (2/200, result only in `finished_at`) and
		// the synthetic tail projects no row.
		let timeline = project_timeline(&events);
		let timeline_max_seq = timeline.iter().map(|item| row_seq_ts(item).0).max();
		let timeline_last_ts = timeline.iter().last().map(|item| row_seq_ts(item).1);
		assert_eq!(timeline_max_seq, Some(2), "timeline undercounts seq");
		assert_eq!(timeline_last_ts, Some(200), "timeline undercounts ts");
		assert_eq!(journal_watermark(&events), (Some(4), Some(400)));
		assert_eq!(journal_watermark(&[]), (None, None));
	}
}
