use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::history::{HistorySnapshot, apply_history_event};
use crate::domain::{
	EventKind, JournalEvent, ModelUsage, SessionStats, TimelineItem, TurnStatus, TurnSummary,
};

pub(crate) fn add_usage(into: &mut Option<ModelUsage>, usage: &ModelUsage) {
	if usage.input_tokens.is_none()
		&& usage.output_tokens.is_none()
		&& usage.cache_read_tokens.is_none()
		&& usage.cache_write_tokens.is_none()
		&& usage.reasoning_tokens.is_none()
		&& usage.ttft_ms.is_none()
		&& usage.duration_ms.is_none()
		&& usage.generation_ms.is_none()
		&& usage.cost.is_none()
		&& usage.premium_requests.is_none()
	{
		return;
	}
	let slot = into.get_or_insert_with(ModelUsage::default);
	let add = |field: &mut Option<u64>, value: Option<u64>| {
		if let Some(value) = value {
			*field = Some(field.unwrap_or(0).saturating_add(value));
		}
	};
	add(&mut slot.input_tokens, usage.input_tokens);
	// Legacy `.jsonl` journals stored cache writes separately; fold them
	// into input so the two-counter invariant (total prompt = input +
	// cache-read) holds. New folds never set `cache_write_tokens`.
	add(&mut slot.input_tokens, usage.cache_write_tokens);
	add(&mut slot.output_tokens, usage.output_tokens);
	add(&mut slot.cache_read_tokens, usage.cache_read_tokens);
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
	add(&mut slot.generation_ms, usage.generation_ms);
	if let Some(cost) = usage.cost.filter(|cost| cost.is_finite()) {
		slot.cost = Some(slot.cost.unwrap_or(0.0) + cost);
	}
	add(&mut slot.premium_requests, usage.premium_requests);
}

fn insert_seen(seen: &mut HashSet<String>, id: &str) -> bool {
	if seen.contains(id) {
		return false;
	}
	seen.insert(id.to_string());
	true
}

fn turn_index(
	turns: &mut Vec<TurnSummary>,
	index_by_id: &mut HashMap<String, usize>,
	turn_id: &str,
	event: &JournalEvent,
) -> usize {
	match index_by_id.get(turn_id) {
		Some(&index) => index,
		None => {
			index_by_id.insert(turn_id.to_string(), turns.len());
			turns.push(TurnSummary {
				turn_id:     turn_id.to_string(),
				started_at:  event.ts,
				finished_at: None,
				status:      "open".to_string(),
				usage:       None,
				seq_start:   event.seq,
				seq_end:     None,
				tool_calls:  0,
				tool_errors: 0,
				model:       None,
			});
			turns.len() - 1
		},
	}
}

/// Every `session.open` readout from one journal, folded in a single
/// forward pass. Derivations that the former multi-pass folds built from
/// whole-journal sets (`interrupted_turns`, `interrupted_tool_calls`,
/// the `interrupted` turn marking, fork-boundary suppression) are
/// end-state readouts over the accumulated sets/orders below, so their
/// semantics — a result/finish anywhere in the journal suppresses its
/// marker, first-seen order wins — are unchanged.
#[derive(Debug, Clone, Default)]
pub struct OpenSessionFold {
	pub history:           HistorySnapshot,
	pub interrupted_calls: Vec<String>,
	pub interrupted_turns: Vec<String>,
	pub turns:             Vec<TurnSummary>,
	pub timeline:          Vec<TimelineItem>,
	pub stats:             SessionStats,
	/// Raw `phases` arrays from the last successful todo tool result
	/// (see `history::todo_phases_from_events`); the engine deserializes.
	pub todo_phases:       Vec<Value>,
	pub last_model:        Option<String>,
	/// `(max seq, max ts)` over the raw events (see [`journal_watermark`]).
	pub journal_watermark: (Option<u64>, Option<u64>),
	/// Last non-synthetic assistant usage with token counts:
	/// `(usage, model, seq)`.
	pub last_usage:        Option<(ModelUsage, Option<String>, u64)>,
	/// Last compaction: `(seq, tokens_after, model)`.
	pub last_compaction:   Option<(u64, u64, Option<String>)>,
}

/// Tracks the last turn-scoped event at/below the fork boundary: its
/// turn is the cut turn, its `ts` is the boundary instant, and a terminal
/// assistant answer (`!synthetic`, no tool calls) marks that turn as
/// answered rather than interrupted.
fn set_fork_boundary_turn(
	boundary_turn: &mut Option<String>,
	boundary_ts: &mut Option<u64>,
	boundary_terminal: &mut bool,
	turn_id: &str,
	ts: u64,
) {
	if boundary_turn.as_deref() != Some(turn_id) {
		*boundary_turn = Some(turn_id.to_string());
		*boundary_terminal = false;
	}
	*boundary_ts = Some(ts);
}

/// Reopen fold: a persisted journal read after the session (or its
/// process) is no longer live. An unfinished user turn folds to
/// `interrupted` (its missing `turn.finished` is a real interruption).
/// `fork_boundary` is the session header's `forked_from_seq`: at/below
/// it, unfinished turns/calls were cut by construction, so their
/// interrupted markers are suppressed, a boundary turn with a terminal
/// assistant answer folds to `completed` at the boundary instant
/// (genuinely interrupted or mid-turn cuts stay `interrupted`), and
/// their timeline tool row folds to a finished error row (the former
/// `_forked` variants).
#[must_use]
pub fn fold_open_session(events: &[JournalEvent], fork_boundary: Option<u64>) -> OpenSessionFold {
	fold_session(events, fork_boundary, false)
}

/// Live-snapshot fold: the session's active actor still owns the turn,
/// so the last unfinished user turn is in progress, not interrupted —
/// its summary stays `open`, it is omitted from `interrupted_turns` /
/// `interrupted_calls`, and its unresolved tool rows stay running
/// (`finished: false`, no synthetic `finished_at`). Earlier unfinished
/// turns and every rule of [`fold_open_session`] are otherwise
/// identical; a reopen after process death uses [`fold_open_session`]
/// and preserves the `interrupted` marker.
#[must_use]
pub fn fold_live_session(events: &[JournalEvent], fork_boundary: Option<u64>) -> OpenSessionFold {
	fold_session(events, fork_boundary, true)
}

fn fold_session(
	events: &[JournalEvent],
	fork_boundary: Option<u64>,
	live: bool,
) -> OpenSessionFold {
	let mut history = HistorySnapshot::default();
	let mut finished_turns: HashSet<String> = HashSet::new();
	let mut seen_user_turns: HashSet<String> = HashSet::new();
	let mut user_turn_order: Vec<String> = Vec::new();
	let mut user_seq: HashMap<String, u64> = HashMap::new();
	// Tool-call identity is scoped per turn: call ids may repeat
	// across turns, and a result in one turn must never resolve (or
	// hide the interruption of) a same-id call in another turn.
	let mut result_calls: HashSet<(String, String)> = HashSet::new();
	let mut seen_calls: HashSet<(String, String)> = HashSet::new();
	let mut call_order: Vec<(String, String)> = Vec::new();
	let mut call_seq: HashMap<(String, String), u64> = HashMap::new();
	let mut turns: Vec<TurnSummary> = Vec::new();
	let mut index_by_id: HashMap<String, usize> = HashMap::new();
	let mut stats = SessionStats::default();
	let mut seen_turns: HashSet<String> = HashSet::new();
	let mut usage_total: Option<ModelUsage> = None;
	let mut timeline: Vec<TimelineItem> = Vec::new();
	let mut tool_index: HashMap<(String, String), usize> = HashMap::new();
	let mut todo_phases: Vec<Value> = Vec::new();
	let mut last_model: Option<String> = None;
	let mut last_usage: Option<(ModelUsage, Option<String>, u64)> = None;
	let mut last_compaction: Option<(u64, u64, Option<String>)> = None;
	let mut watermark_seq: Option<u64> = None;
	let mut watermark_ts: Option<u64> = None;
	// Fork prefix boundary state: the last turn-scoped event at/below
	// `fork_boundary` is the turn cut by the fork (its latest event ts
	// is that turn's boundary instant). A non-synthetic assistant answer
	// with no tool calls is terminal: the cut turn was answered, its
	// `turn.finished` simply lives past the fork.
	let mut fork_boundary_turn: Option<String> = None;
	let mut fork_boundary_ts: Option<u64> = None;
	let mut fork_boundary_terminal = false;

	for event in events {
		watermark_seq = Some(match watermark_seq {
			Some(seq) => seq.max(event.seq),
			None => event.seq,
		});
		watermark_ts = Some(match watermark_ts {
			Some(ts) => ts.max(event.ts),
			None => event.ts,
		});
		if fork_boundary.is_some_and(|boundary| event.seq <= boundary) {
			match &event.kind {
				EventKind::UserMessage { turn_id, .. }
				| EventKind::ToolResult { turn_id, .. }
				| EventKind::TurnFinished { turn_id, .. }
				| EventKind::TtsrInjection { turn_id, .. } => {
					set_fork_boundary_turn(
						&mut fork_boundary_turn,
						&mut fork_boundary_ts,
						&mut fork_boundary_terminal,
						turn_id,
						event.ts,
					);
				},
				EventKind::AssistantMessage { turn_id, data } => {
					set_fork_boundary_turn(
						&mut fork_boundary_turn,
						&mut fork_boundary_ts,
						&mut fork_boundary_terminal,
						turn_id,
						event.ts,
					);
					fork_boundary_terminal = !data.synthetic && data.tool_calls.is_empty();
				},
				_ => {},
			}
		}
		apply_history_event(&mut history.entries, &mut history.prompt_records, event);
		let entry_step_index = history.entries.last().map_or(0, |entry| entry.step_index);
		match &event.kind {
			EventKind::UserMessage { turn_id, data } => {
				if insert_seen(&mut seen_user_turns, turn_id) {
					user_turn_order.push(turn_id.clone());
				}
				if !user_seq.contains_key(turn_id.as_str()) {
					user_seq.insert(turn_id.clone(), event.seq);
				}
				insert_seen(&mut seen_turns, turn_id);
				stats.user_messages += 1;
				let index = turn_index(&mut turns, &mut index_by_id, turn_id, event);
				turns[index].seq_end = Some(event.seq);
				timeline.push(TimelineItem::Message {
					seq:         event.seq,
					ts:          event.ts,
					turn_id:     turn_id.clone(),
					step_index:  entry_step_index,
					role:        "user".to_string(),
					text:        data.text.clone(),
					thinking:    String::new(),
					tool_calls:  Vec::new(),
					usage:       None,
					model:       None,
					attachments: data.attachments.clone(),
				});
			},
			EventKind::AssistantMessage { turn_id, data } => {
				for call in &data.tool_calls {
					let key = (turn_id.to_string(), call.id.clone());
					call_seq.entry(key.clone()).or_insert(event.seq);
					if seen_calls.insert(key.clone()) {
						call_order.push(key);
					}
				}
				insert_seen(&mut seen_turns, turn_id);
				// Synthetic rows still fold usage below, but they are
				// not assistant messages (and never `last_model`):
				// the timeline hides them entirely.
				if !data.synthetic {
					stats.assistant_messages += 1;
				}
				stats.tool_calls += data.tool_calls.len() as u64;
				if let Some(usage) = &data.usage {
					add_usage(&mut usage_total, usage);
				}
				let index = turn_index(&mut turns, &mut index_by_id, turn_id, event);
				{
					let summary = &mut turns[index];
					summary.seq_end = Some(event.seq);
					if let Some(usage) = &data.usage {
						add_usage(&mut summary.usage, usage);
					}
					if data.model.is_some() {
						summary.model = data.model.clone();
					}
					summary.tool_calls += data.tool_calls.len() as u64;
				}
				// Synthetic rows are accounting-only: skipping them here
				// keeps empty/reasoning-only bubbles out of the reopened
				// timeline (folds read the journal directly and are
				// unaffected); they also project no tool rows/index.
				if !data.synthetic {
					timeline.push(TimelineItem::Message {
						seq:         event.seq,
						ts:          event.ts,
						turn_id:     turn_id.clone(),
						step_index:  entry_step_index,
						role:        "assistant".to_string(),
						text:        data.text.clone(),
						thinking:    data.reasoning.clone(),
						tool_calls:  data.tool_calls.clone(),
						usage:       data.usage.clone(),
						model:       data.model.clone(),
						attachments: Vec::new(),
					});
					for call in &data.tool_calls {
						tool_index.insert((turn_id.to_string(), call.id.clone()), timeline.len());
						timeline.push(TimelineItem::Tool {
							seq:                 event.seq,
							ts:                  event.ts,
							turn_id:             turn_id.clone(),
							step_index:          entry_step_index,
							call_id:             call.id.clone(),
							name:                call.name.clone(),
							arguments:           call.arguments.clone(),
							content:             None,
							error:               None,
							ok:                  true,
							truncated:           false,
							details:             None,
							edit_context_before: None,
							edit_context_after:  None,
							finished:            false,
							finished_at:         None,
							duration_ms:         None,
						});
					}
					if let Some(usage) = &data.usage
						&& usage.has_token_counts()
					{
						last_usage = Some((usage.clone(), data.model.clone(), event.seq));
					}
				}
				if let Some(model) = &data.model
					&& !model.is_empty()
					&& !data.synthetic
				{
					last_model = Some(model.clone());
				}
			},
			EventKind::ToolResult { turn_id, data } => {
				result_calls.insert((turn_id.to_string(), data.call_id.clone()));
				insert_seen(&mut seen_turns, turn_id);
				stats.tool_results += 1;
				if !data.ok {
					stats.tool_errors += 1;
				}
				let index = turn_index(&mut turns, &mut index_by_id, turn_id, event);
				turns[index].seq_end = Some(event.seq);
				if !data.ok {
					turns[index].tool_errors += 1;
				}
				match tool_index
					.get(&(turn_id.to_string(), data.call_id.clone()))
					.copied()
				{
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
							duration_ms,
							finished_at,
							step_index,
							..
						} = &mut timeline[index]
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
							*duration_ms = data.duration_ms;
							if entry_step_index != 0 {
								*step_index = entry_step_index;
							}
						}
					},
					None => {
						tool_index.insert((turn_id.to_string(), data.call_id.clone()), timeline.len());
						timeline.push(TimelineItem::Tool {
							seq:                 event.seq,
							ts:                  event.ts,
							turn_id:             turn_id.clone(),
							step_index:          entry_step_index,
							call_id:             data.call_id.clone(),
							name:                String::new(),
							arguments:           Value::Null,
							content:             data.content.clone(),
							error:               data.error.clone(),
							ok:                  data.ok,
							truncated:           data.truncated,
							details:             data.details.clone(),
							edit_context_before: data.edit_context_before.clone(),
							edit_context_after:  data.edit_context_after.clone(),
							finished:            true,
							finished_at:         Some(event.ts),
							duration_ms:         data.duration_ms,
						});
					},
				}
				if data.ok {
					let is_todo = data.name.as_deref() == Some("todo")
						|| (data.name.is_none()
							&& data.details.as_ref().is_some_and(|details| {
								details.get("phases").is_some() && details.get("op").is_some()
							}));
					if is_todo
						&& let Some(array) = data
							.details
							.as_ref()
							.and_then(|details| details.get("phases"))
							.and_then(Value::as_array)
					{
						todo_phases = array.clone();
					}
				}
			},
			EventKind::TurnFinished { turn_id, data } => {
				insert_seen(&mut finished_turns, turn_id);
				insert_seen(&mut seen_turns, turn_id);
				let index = turn_index(&mut turns, &mut index_by_id, turn_id, event);
				{
					let summary = &mut turns[index];
					summary.seq_end = Some(event.seq);
					summary.finished_at = Some(event.ts);
					summary.status = match data.status {
						TurnStatus::Completed => "completed",
						TurnStatus::Cancelled => "cancelled",
						TurnStatus::Failed => "failed",
					}
					.to_string();
				}
				timeline.push(TimelineItem::Notice {
					seq:     event.seq,
					ts:      event.ts,
					turn_id: turn_id.clone(),
					status:  match data.status {
						TurnStatus::Completed => "completed",
						TurnStatus::Cancelled => "cancelled",
						TurnStatus::Failed => "failed",
					}
					.to_string(),
					error:   data.error.clone(),
					reason:  data.reason.clone(),
				});
			},
			EventKind::ContextCompacted {
				summary, tokens_before, tokens_after, model, usage, ..
			} => {
				// Compaction carries no turn_id: its summarization call was
				// made on behalf of the most recent (in-flight) turn, so
				// fold its billed usage there; with no prior turn it counts
				// only in `session_stats`.
				stats.compactions += 1;
				if let Some(usage) = usage {
					add_usage(&mut usage_total, usage);
					if let Some(summary) = turns.last_mut() {
						add_usage(&mut summary.usage, usage);
						if model.is_some() {
							summary.model = model.clone();
						}
					}
				}
				timeline.push(TimelineItem::Compaction {
					seq:           event.seq,
					ts:            event.ts,
					summary:       summary.clone(),
					tokens_before: *tokens_before,
					tokens_after:  *tokens_after,
				});
				last_compaction = Some((event.seq, *tokens_after, model.clone()));
			},
			EventKind::ContextMasked { tokens_after, model, .. } => {
				// Mirror live after_append: the reopened actor takes
				// its context size from last_compaction, so a
				// mask-only compaction must restore tokens_after
				// here or the first post-reopen turn re-triggers
				// compaction straight into a summary call.
				last_compaction = Some((event.seq, *tokens_after, model.clone()));
			},
			EventKind::SessionRenamed { .. } => {},
			EventKind::TtsrInjection { turn_id, injection, .. } => {
				// `apply_history_event` above already materialized the
				// `<system-reminder>` user entry into `history` (the
				// reopened model context); mirror it on the timeline
				// so the reopened view keeps the reminder in place.
				// It is not a real user message: no user-message count.
				if !injection.is_empty() {
					insert_seen(&mut seen_turns, turn_id);
					let index = turn_index(&mut turns, &mut index_by_id, turn_id, event);
					turns[index].seq_end = Some(event.seq);
					timeline.push(TimelineItem::Message {
						seq:         event.seq,
						ts:          event.ts,
						turn_id:     turn_id.clone(),
						step_index:  entry_step_index,
						role:        "user".to_string(),
						text:        format!("<system-reminder>\n{injection}\n</system-reminder>"),
						thinking:    String::new(),
						tool_calls:  Vec::new(),
						usage:       None,
						model:       None,
						attachments: Vec::new(),
					});
				}
			},
		}
	}

	// End-state readouts: `finished`/`results` were pre-built sets in the
	// former passes, so a finish/result anywhere suppresses its marker.
	// A live snapshot (the active actor still owns the turn) keeps the
	// in-progress turn `open`; only a reopen after process death turns
	// its missing `turn.finished` into `interrupted`.
	let live_active_turn: Option<&str> = if live {
		user_turn_order
			.last()
			.filter(|turn_id| !finished_turns.contains(turn_id.as_str()))
			.map(String::as_str)
	} else {
		None
	};
	let is_interrupted_turn =
		|turn_id: &str| !finished_turns.contains(turn_id) && live_active_turn != Some(turn_id);
	let mut interrupted_turns: Vec<String> = user_turn_order
		.iter()
		.filter(|turn_id| is_interrupted_turn(turn_id.as_str()))
		.cloned()
		.collect();
	let mut interrupted_pairs: Vec<(String, String)> = call_order
		.iter()
		.filter(|key| !result_calls.contains(key) && live_active_turn != Some(key.0.as_str()))
		.cloned()
		.collect();
	let mut interrupted_calls: Vec<String> = interrupted_pairs
		.iter()
		.map(|(_, call_id)| call_id.clone())
		.collect();
	for summary in &mut turns {
		if summary.status == "open"
			&& seen_user_turns.contains(summary.turn_id.as_str())
			&& !finished_turns.contains(summary.turn_id.as_str())
			&& live_active_turn != Some(summary.turn_id.as_str())
		{
			summary.status = "interrupted".to_string();
		}
	}
	// Interrupted snapshot rows carry `finished_at` (call-site `ts`)
	// so a reopened session renders them settled (cancelled) without
	// clients re-deriving it; `finished` stays `false` and
	// `duration_ms` stays `None` (no durable result was measured).
	let interrupted: HashSet<(String, String)> = interrupted_pairs.iter().cloned().collect();
	for item in &mut timeline {
		if let TimelineItem::Tool { turn_id, call_id, ts, finished_at, .. } = item
			&& interrupted.contains(&(turn_id.clone(), call_id.clone()))
		{
			*finished_at = Some(*ts);
		}
	}
	if let Some(boundary) = fork_boundary {
		interrupted_pairs.retain(|key| call_seq.get(key).is_none_or(|seq| *seq > boundary));
		interrupted_calls = interrupted_pairs
			.iter()
			.map(|(_, call_id)| call_id.clone())
			.collect();
		interrupted_turns.retain(|id| user_seq.get(id.as_str()).is_none_or(|seq| *seq > boundary));
		// The fork cut its active turn at the boundary. If that turn
		// already has a terminal assistant answer at/below the boundary
		// (its `turn.finished` lives past the fork), it was answered in
		// the parent, not interrupted here: fold it to `completed` at its
		// boundary instant. Other unfinished turns at/below the boundary
		// (and earlier parent-interrupted turns) stay `interrupted`.
		let boundary_ts = fork_boundary_ts.or(watermark_ts);
		let boundary_completed_turn = if fork_boundary_terminal {
			fork_boundary_turn.as_deref()
		} else {
			None
		};
		for summary in &mut turns {
			if summary.status == "open"
				&& user_seq
					.get(summary.turn_id.as_str())
					.is_none_or(|seq| *seq <= boundary)
			{
				summary.status = "interrupted".to_string();
			}
			if boundary_completed_turn.is_some_and(|turn_id| turn_id == summary.turn_id.as_str())
				&& summary.status == "interrupted"
			{
				summary.status = "completed".to_string();
				summary.finished_at = boundary_ts;
			}
		}
		for item in &mut timeline {
			if let TimelineItem::Tool { seq, ts, ok, finished, finished_at, .. } = item
				&& *seq <= boundary
				&& !*finished
			{
				*finished = true;
				*ok = false;
				*finished_at = Some(*ts);
			}
		}
	}
	// The snapshot list carries bare call ids with no turn scope, so
	// an id interrupted in several turns appears once (first-seen).
	let mut seen_interrupted_ids: HashSet<String> = HashSet::new();
	interrupted_calls.retain(|call_id| seen_interrupted_ids.insert(call_id.clone()));

	stats.turns = seen_turns.len() as u64;
	if let Some(total) = usage_total {
		stats.tokens_in = total.input_tokens;
		stats.tokens_out = total.output_tokens;
		stats.cache_read_tokens = total.cache_read_tokens;
		stats.reasoning_tokens = total.reasoning_tokens;
		// Session total sums every disjoint counter the session
		// rows show (OMP session-stats.ts:103): input + output +
		// cache-read. Cache writes are already folded into input.
		// Reasoning stays excluded: it is already inside output.
		let total_tokens = [total.input_tokens, total.output_tokens, total.cache_read_tokens]
			.into_iter()
			.fold(None, |acc: Option<u64>, value| {
				value
					.map(|value| acc.unwrap_or(0).saturating_add(value))
					.or(acc)
			});
		stats.total_tokens = total_tokens;
		stats.cost = total.cost;
		stats.premium_requests = total.premium_requests;
		stats.ttft_ms = total.ttft_ms;
		stats.duration_ms = total.duration_ms;
	}

	OpenSessionFold {
		history,
		interrupted_calls,
		interrupted_turns,
		turns,
		timeline,
		stats,
		todo_phases,
		last_model,
		journal_watermark: (watermark_seq, watermark_ts),
		last_usage,
		last_compaction,
	}
}

/// Finds user-initiated turns that never reached a durable `turn.finished`.
#[must_use]
pub fn interrupted_turns(events: &[JournalEvent]) -> Vec<String> {
	fold_open_session(events, None).interrupted_turns
}

/// Finds assistant tool calls that have no matching durable tool result.
#[must_use]
pub fn interrupted_tool_calls(events: &[JournalEvent]) -> Vec<String> {
	fold_open_session(events, None).interrupted_calls
}

/// Per-turn rollups folded from durable journal events in journal order.
/// A turn with no `turn.finished` is `interrupted` when its user message
/// never finished (see [`interrupted_turns`]), else `open`.
#[must_use]
pub fn turn_summaries(events: &[JournalEvent]) -> Vec<TurnSummary> {
	fold_open_session(events, None).turns
}

/// Whole-session counters folded from durable journal events.
#[must_use]
pub fn session_stats(events: &[JournalEvent]) -> SessionStats {
	fold_open_session(events, None).stats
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
	let mut watermark: (Option<u64>, Option<u64>) = (None, None);
	for event in events {
		watermark.0 = Some(match watermark.0 {
			Some(seq) => seq.max(event.seq),
			None => event.seq,
		});
		watermark.1 = Some(match watermark.1 {
			Some(ts) => ts.max(event.ts),
			None => event.ts,
		});
	}
	watermark
}

/// Timeline projection folded from durable journal events in journal order:
/// messages and turn notices in event order, tool rows at their call site
/// merged in place with the matching result (`finished` marks resolution).
/// Unresolved calls keep `finished: false` for the UI to render as
/// interrupted placeholders. `SessionRenamed` produces no row.
#[must_use]
pub fn project_timeline(events: &[JournalEvent]) -> Vec<TimelineItem> {
	fold_open_session(events, None).timeline
}

/// Fork-boundary turn summaries: a fork prefix cut at `boundary` likely
/// leaves an answered turn open by construction (its `turn.finished`
/// lives past the fork). The snapshot assembly suppresses the
/// `interrupted_turns` marker for that turn, and the summary folds it to
/// `completed` at the boundary instant instead of rendering a completed
/// assistant answer as `interrupted`. Boundary turns without a terminal
/// assistant answer, and earlier unfinished parent turns, stay
/// `interrupted`; finished turns are untouched.
#[must_use]
pub fn turn_summaries_forked(events: &[JournalEvent], boundary: u64) -> Vec<TurnSummary> {
	fold_open_session(events, Some(boundary)).turns
}

/// Fork-boundary timeline: a tool call at/below the fork `boundary` with
/// no durable result was cut by construction, not left running. Its row
/// folds to finished (`finished_at` = call-site ts) with `ok: false` and
/// no content/error — the same error-row rendering a live interrupted
/// tool gets — instead of an unresolved row that spins forever.
/// Resolved rows and post-boundary calls are untouched.
#[must_use]
pub fn project_timeline_forked(events: &[JournalEvent], boundary: u64) -> Vec<TimelineItem> {
	fold_open_session(events, Some(boundary)).timeline
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::{
		AssistantMessageData, MessageRole, ToolCall, ToolResultData, TurnFinishedData, TurnStatus,
		UserMessageData,
	};

	fn usage(input: u64) -> ModelUsage {
		ModelUsage { input_tokens: Some(input), ..ModelUsage::default() }
	}

	fn user(seq: u64, turn_id: &str) -> JournalEvent {
		event(seq, seq * 100, EventKind::UserMessage {
			turn_id: turn_id.to_string(),
			data:    UserMessageData {
				text:        format!("u{seq}"),
				prompt_id:   None,
				attachments: Vec::new(),
			},
		})
	}

	fn assistant(
		seq: u64,
		turn_id: &str,
		model: &str,
		input: u64,
		calls: &[&str],
		synthetic: bool,
	) -> JournalEvent {
		event(seq, seq * 100, EventKind::AssistantMessage {
			turn_id: turn_id.to_string(),
			data:    AssistantMessageData {
				text: format!("a{seq}"),
				tool_calls: calls
					.iter()
					.map(|id| ToolCall {
						id:                (*id).to_string(),
						name:              "probe".to_string(),
						arguments:         Value::Null,
						thought_signature: None,
					})
					.collect(),
				reasoning: String::new(),
				usage: (input > 0).then(|| usage(input)),
				model: (!model.is_empty()).then(|| model.to_string()),
				synthetic,
				step_index: 0,
			},
		})
	}

	fn tool_result(
		seq: u64,
		turn_id: &str,
		call_id: &str,
		name: Option<&str>,
		details: Option<Value>,
	) -> JournalEvent {
		event(seq, seq * 100, EventKind::ToolResult {
			turn_id: turn_id.to_string(),
			data:    ToolResultData {
				call_id: call_id.to_string(),
				name: name.map(str::to_string),
				ok: true,
				content: Some("done".to_string()),
				error: None,
				truncated: false,
				edit_context_before: None,
				edit_context_after: None,
				details,
				duration_ms: None,
				step_index: 0,
			},
		})
	}

	fn finished(seq: u64, turn_id: &str) -> JournalEvent {
		event(seq, seq * 100, EventKind::TurnFinished {
			turn_id: turn_id.to_string(),
			data:    TurnFinishedData {
				status:  TurnStatus::Completed,
				error:   None,
				reason:  None,
				summary: None,
			},
		})
	}

	fn timeline_kinds(fold: &OpenSessionFold) -> Vec<String> {
		fold
			.timeline
			.iter()
			.map(|item| match item {
				TimelineItem::Message { role, .. } => format!("message:{role}"),
				TimelineItem::Tool { call_id, finished, .. } => {
					format!("tool:{call_id}:{finished}")
				},
				TimelineItem::Notice { status, .. } => format!("notice:{status}"),
				TimelineItem::Compaction { summary, .. } => format!("compaction:{summary}"),
			})
			.collect()
	}

	#[test]
	fn open_fold_empty_journal_is_empty() {
		let fold = fold_open_session(&[], None);
		assert!(fold.history.entries.is_empty());
		assert!(fold.history.seqs().is_empty());
		assert!(fold.history.prompt_records.is_empty());
		assert!(fold.interrupted_calls.is_empty());
		assert!(fold.interrupted_turns.is_empty());
		assert!(fold.turns.is_empty());
		assert!(fold.timeline.is_empty());
		assert!(fold.todo_phases.is_empty());
		assert_eq!(fold.stats.turns, 0);
		assert_eq!(fold.stats.user_messages, 0);
		assert_eq!(fold.stats.tokens_in, None);
		assert_eq!(fold.last_model, None);
		assert_eq!(fold.last_usage, None);
		assert_eq!(fold.last_compaction, None);
		assert_eq!(fold.journal_watermark, (None, None));
	}

	#[test]
	fn open_fold_mid_turn_interruption_tool_merge_and_synthetic() {
		let events = vec![
			user(1, "t1"),
			assistant(2, "t1", "m1", 10, &["c1"], false),
			tool_result(3, "t1", "c1", Some("probe"), None),
			assistant(4, "t1", "m1", 20, &[], false),
			finished(5, "t1"),
			user(6, "t2"),
			assistant(7, "t2", "m2", 30, &["c2"], false),
			// Synthetic tail: usage still folds into stats/turn, but it
			// is not counted as an assistant message, never becomes
			// last_model, and projects no history/timeline row.
			assistant(8, "t2", "m-synth", 99, &[], true),
		];
		let fold = fold_open_session(&events, None);
		assert_eq!(fold.history.seqs(), vec![1, 2, 3, 4, 6, 7]);
		assert_eq!(fold.history.entries.len(), 6);
		assert_eq!(fold.history.entries[2].message.role, MessageRole::Tool);
		assert_eq!(fold.history.entries[2].message.text, "done");
		// Parent chain skips the non-message seqs (5 finished, 8
		// synthetic): entry parents point at the previous entry seq.
		assert_eq!(
			fold
				.history
				.entries
				.iter()
				.map(|entry| entry.parent_seq)
				.collect::<Vec<_>>(),
			vec![None, Some(1), Some(2), Some(3), Some(4), Some(6)]
		);
		assert_eq!(fold.interrupted_turns, vec!["t2".to_string()]);
		assert_eq!(fold.interrupted_calls, vec!["c2".to_string()]);
		assert_eq!(fold.turns.len(), 2);
		assert_eq!(fold.turns[0].status, "completed");
		assert_eq!(fold.turns[0].seq_start, 1);
		assert_eq!(fold.turns[0].seq_end, Some(5));
		assert_eq!(fold.turns[0].tool_calls, 1);
		assert_eq!(fold.turns[0].usage.as_ref().and_then(|u| u.input_tokens), Some(30));
		assert_eq!(fold.turns[1].status, "interrupted");
		assert_eq!(fold.turns[1].seq_start, 6);
		assert_eq!(fold.turns[1].seq_end, Some(8));
		assert_eq!(fold.turns[1].model.as_deref(), Some("m-synth"));
		assert_eq!(fold.turns[1].usage.as_ref().and_then(|u| u.input_tokens), Some(129));
		assert_eq!(timeline_kinds(&fold), vec![
			"message:user",
			"message:assistant",
			"tool:c1:true",
			"message:assistant",
			"notice:completed",
			"message:user",
			"message:assistant",
			"tool:c2:false",
		]);
		// Merged tool row keeps its call-site seq/ts.
		assert_eq!(row_seq_ts(&fold.timeline[2]), (2, 200));
		assert_eq!(fold.stats.turns, 2);
		assert_eq!(fold.stats.user_messages, 2);
		assert_eq!(fold.stats.assistant_messages, 3);
		assert_eq!(fold.stats.tool_calls, 2);
		assert_eq!(fold.stats.tool_results, 1);
		assert_eq!(fold.stats.tokens_in, Some(159));
		assert_eq!(fold.stats.total_tokens, Some(159));
		assert_eq!(fold.stats.compactions, 0);
		assert_eq!(fold.last_model.as_deref(), Some("m2"));
		assert_eq!(
			fold
				.last_usage
				.as_ref()
				.map(|(_, model, seq)| (model.as_deref(), *seq)),
			Some((Some("m2"), 7))
		);
		assert_eq!(fold.last_usage.as_ref().and_then(|(u, ..)| u.input_tokens), Some(30));
		assert_eq!(fold.last_compaction, None);
		assert_eq!(fold.journal_watermark, (Some(8), Some(800)));
	}

	#[test]
	fn open_fold_fork_boundary_suppresses_cut_turn_and_call() {
		let events = vec![
			assistant(1, "t0", "m", 0, &["c0"], false),
			user(2, "t1"),
			assistant(3, "t1", "m", 0, &["c1"], false),
			user(4, "t2"),
			assistant(5, "t2", "m", 0, &["c2"], false),
		];
		let fold = fold_open_session(&events, Some(3));
		assert_eq!(fold.interrupted_turns, vec!["t2".to_string()]);
		assert_eq!(fold.interrupted_calls, vec!["c2".to_string()]);
		// t0 has no user event: still `open` without a boundary, folded
		// to `interrupted` by the fork rule (missing user seq).
		assert_eq!(
			fold
				.turns
				.iter()
				.map(|turn| turn.status.as_str())
				.collect::<Vec<_>>(),
			vec!["interrupted", "interrupted", "interrupted"]
		);
		let tools: Vec<(String, bool, bool, Option<u64>)> = fold
			.timeline
			.iter()
			.filter_map(|item| match item {
				TimelineItem::Tool { call_id, finished, ok, finished_at, .. } => {
					Some((call_id.clone(), *finished, *ok, *finished_at))
				},
				_ => None,
			})
			.collect();
		assert_eq!(tools, vec![
			("c0".to_string(), true, false, Some(100)),
			("c1".to_string(), true, false, Some(300)),
			("c2".to_string(), false, true, Some(500)),
		]);
		let plain = fold_open_session(&events, None);
		assert_eq!(plain.turns[0].status, "open");
		assert_eq!(plain.interrupted_turns, vec!["t1".to_string(), "t2".to_string()]);
		assert_eq!(plain.interrupted_calls, vec![
			"c0".to_string(),
			"c1".to_string(),
			"c2".to_string()
		]);
	}

	#[test]
	fn fork_boundary_completed_answer_folds_completed_not_interrupted() {
		// A fork cut at the final assistant answer (its turn.finished
		// lives past the fork) is an answered turn, not an interrupted
		// one: the summary must not render "Прервано" under it.
		let answered = vec![
			user(1, "t1"),
			assistant(2, "t1", "m", 10, &[], false),
			user(3, "t2"),
			assistant(4, "t2", "m", 20, &[], false),
			finished(5, "t2"),
		];
		let fold = fold_open_session(&answered, Some(2));
		assert_eq!(fold.turns[0].turn_id, "t1");
		assert_eq!(fold.turns[0].status, "completed");
		assert_eq!(fold.turns[0].finished_at, Some(200));
		assert_eq!(fold.turns[1].status, "completed");
		assert!(fold.interrupted_turns.is_empty());

		// An unfinished earlier parent turn stays interrupted when the
		// boundary turn itself was answered.
		let mixed = vec![
			user(1, "t1"),
			assistant(2, "t1", "m", 10, &[], false),
			user(3, "t2"),
			assistant(4, "t2", "m", 20, &[], false),
		];
		let fold_mixed = fold_open_session(&mixed, Some(4));
		assert_eq!(fold_mixed.turns[0].status, "interrupted");
		assert_eq!(fold_mixed.turns[0].finished_at, None);
		assert_eq!(fold_mixed.turns[1].status, "completed");
		assert_eq!(fold_mixed.turns[1].finished_at, Some(400));
		// Snapshot interrupted-turn markers are suppressed at/below the
		// fork boundary; t1 stays interrupted only in the summary.
		assert!(fold_mixed.interrupted_turns.is_empty());

		// A mid-turn cut (tool call, no terminal answer) still reads as
		// interrupted: only answered turns shed the marker.
		let tool_cut = vec![user(1, "t1"), assistant(2, "t1", "m", 10, &["c1"], false)];
		let fold_tool = fold_open_session(&tool_cut, Some(2));
		assert_eq!(fold_tool.turns[0].status, "interrupted");
		assert_eq!(fold_tool.turns[0].finished_at, None);
	}

	#[test]
	fn open_fold_compaction_folds_usage_history_and_todo() {
		let events = vec![
			user(1, "t1"),
			assistant(2, "t1", "m1", 10, &["c9"], false),
			tool_result(
				3,
				"t1",
				"c9",
				Some("todo"),
				Some(serde_json::json!({"op": "init", "phases": [{"name": "P", "items": []}]})),
			),
			event(4, 400, EventKind::ContextCompacted {
				summary:             "sum".to_string(),
				compacted_until_seq: 1,
				tokens_before:       50,
				tokens_after:        7,
				model:               Some("m-compact".to_string()),
				usage:               Some(usage(5)),
			}),
		];
		let fold = fold_open_session(&events, None);
		// Summary heads the kept tail; seqs are no longer ascending.
		assert_eq!(fold.history.seqs(), vec![4, 2, 3]);
		assert_eq!(fold.history.entries.len(), 3);
		assert_eq!(fold.history.entries[0].message.role, MessageRole::User);
		assert!(
			fold.history.entries[0]
				.message
				.text
				.contains("<summary>\nsum\n</summary>")
		);
		assert_eq!(fold.history.entries[0].parent_seq, Some(1));
		assert_eq!(fold.turns.len(), 1);
		assert_eq!(fold.turns[0].status, "interrupted");
		assert_eq!(fold.turns[0].seq_end, Some(3), "compaction does not extend the turn");
		assert_eq!(fold.turns[0].usage.as_ref().and_then(|u| u.input_tokens), Some(15));
		assert_eq!(fold.turns[0].model.as_deref(), Some("m-compact"));
		assert_eq!(timeline_kinds(&fold), vec![
			"message:user",
			"message:assistant",
			"tool:c9:true",
			"compaction:sum"
		]);
		assert_eq!(fold.stats.compactions, 1);
		assert_eq!(fold.stats.tokens_in, Some(15));
		assert_eq!(fold.todo_phases, vec![serde_json::json!({"name": "P", "items": []})]);
		assert_eq!(fold.interrupted_calls, Vec::<String>::new());
		assert_eq!(fold.interrupted_turns, vec!["t1".to_string()]);
		// Compaction is newer than the last usage-bearing reply: the
		// engine's context override branch keys off exactly this gap.
		assert_eq!(fold.last_compaction, Some((4, 7, Some("m-compact".to_string()))));
		assert_eq!(fold.last_usage.map(|(_, _, seq)| seq), Some(2));
		assert_eq!(fold.last_model.as_deref(), Some("m1"));
		assert_eq!(fold.journal_watermark, (Some(4), Some(400)));
	}

	#[test]
	fn open_fold_history_matches_incremental_apply_textless_compaction_rewind_fork() {
		use std::collections::HashMap;

		let events = vec![
			user(1, "t1"),
			assistant(2, "t1", "m1", 10, &["c1"], false),
			tool_result(3, "t1", "c1", Some("read"), None),
			// Textless synthetic billed step: folds usage, never replayed.
			assistant(4, "t1", "m1", 6, &[], true),
			event(5, 500, EventKind::ContextCompacted {
				summary:             "sum".to_string(),
				compacted_until_seq: 3,
				tokens_before:       50,
				tokens_after:        7,
				model:               Some("m1".to_string()),
				usage:               Some(usage(5)),
			}),
			assistant(6, "t1", "m1", 10, &[], false),
			finished(7, "t1"),
			user(8, "t2"),
			assistant(9, "t2", "m1", 4, &["c2"], false),
		];
		let apply = |slice: &[JournalEvent]| {
			let mut entries = Vec::new();
			let mut records = HashMap::new();
			for event in slice {
				apply_history_event(&mut entries, &mut records, event);
			}
			(entries, records)
		};
		let shape = |entries: &[crate::domain::HistoryEntry]| {
			entries
				.iter()
				.map(|entry| {
					(entry.seq, entry.parent_seq, entry.message.role, entry.message.text.clone())
				})
				.collect::<Vec<_>>()
		};
		// Full journal, rewind prefix, and prefix through compaction:
		// the open fold's history is exactly incremental apply.
		for slice in [&events[..], &events[..4], &events[..7]] {
			let fold = fold_open_session(slice, None);
			let (entries, records) = apply(slice);
			assert_eq!(shape(&fold.history.entries), shape(&entries));
			assert_eq!(fold.history.prompt_records, records);
		}
		// Fork boundary: history is unchanged; only interrupted markers
		// are suppressed for turns cut at or below the boundary.
		let plain = fold_open_session(&events, None);
		let forked = fold_open_session(&events, Some(7));
		assert_eq!(shape(&forked.history.entries), shape(&plain.history.entries));
		assert_eq!(forked.history.prompt_records, plain.history.prompt_records);
		assert!(plain.interrupted_turns.contains(&"t2".to_string()));
		let forked_t2 = fold_open_session(&events, Some(9));
		assert!(!forked_t2.interrupted_turns.contains(&"t2".to_string()));
	}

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
			event(1, 100, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "hi".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(2, 200, EventKind::AssistantMessage {
				turn_id: "t1".to_string(),
				data:    AssistantMessageData {
					text:       String::new(),
					tool_calls: vec![ToolCall {
						id:                "call-1".to_string(),
						name:              "probe".to_string(),
						arguments:         Value::Null,
						thought_signature: None,
					}],
					reasoning:  String::new(),
					usage:      None,
					model:      Some("m".to_string()),
					synthetic:  false,
					step_index: 0,
				},
			}),
			event(3, 300, EventKind::ToolResult {
				turn_id: "t1".to_string(),
				data:    ToolResultData {
					call_id:             "call-1".to_string(),
					name:                Some("probe".to_string()),
					ok:                  true,
					content:             Some("done".to_string()),
					error:               None,
					truncated:           false,
					edit_context_before: None,
					edit_context_after:  None,
					details:             None,
					duration_ms:         None,
					step_index:          0,
				},
			}),
			event(4, 400, EventKind::AssistantMessage {
				turn_id: "t1".to_string(),
				data:    AssistantMessageData {
					text:       String::new(),
					tool_calls: Vec::new(),
					reasoning:  String::new(),
					usage:      None,
					model:      None,
					synthetic:  true,
					step_index: 0,
				},
			}),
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

	#[test]
	fn timeline_carries_duration_and_interrupted_finished_at() {
		let mut result = tool_result(3, "t1", "c1", Some("probe"), None);
		if let EventKind::ToolResult { data, .. } = &mut result.kind {
			data.duration_ms = Some(123);
		}
		let events = vec![
			user(1, "t1"),
			assistant(2, "t1", "m1", 0, &["c1"], false),
			result,
			assistant(5, "t1", "m1", 0, &["c2"], false),
		];
		let fold = fold_open_session(&events, None);
		let row = |call_id: &str| {
			fold.timeline.iter().find_map(|item| match item {
				TimelineItem::Tool { call_id: id, finished, finished_at, duration_ms, .. }
					if id == call_id =>
				{
					Some((*finished, *finished_at, *duration_ms))
				},
				_ => None,
			})
		};
		// Merged row: call-site ts stays, result instant + duration merge in.
		assert_eq!(row("c1"), Some((true, Some(300), Some(123))));
		// Interrupted row: no durable result, but snapshot carries
		// `finished_at` (= call-site ts) and no measured duration.
		assert_eq!(row("c2"), Some((false, Some(500), None)));
		assert_eq!(fold.interrupted_calls, vec!["c2".to_string()]);
	}

	#[test]
	fn repeated_call_id_across_turns_scopes_results_and_interruption() {
		let events = vec![
			user(1, "t1"),
			assistant(2, "t1", "m1", 0, &["c1"], false),
			tool_result(3, "t1", "c1", Some("probe"), None),
			user(4, "t2"),
			assistant(5, "t2", "m1", 0, &["c1"], false),
		];
		let fold = fold_open_session(&events, None);
		// The turn-1 result must not hide turn 2's same-id call.
		assert_eq!(fold.interrupted_calls, vec!["c1".to_string()]);
		let tools: Vec<(String, bool, Option<u64>)> = fold
			.timeline
			.iter()
			.filter_map(|item| match item {
				TimelineItem::Tool { call_id, finished, finished_at, .. } => {
					Some((call_id.clone(), *finished, *finished_at))
				},
				_ => None,
			})
			.collect();
		assert_eq!(tools, vec![
			("c1".to_string(), true, Some(300)),
			("c1".to_string(), false, Some(500)),
		]);
	}

	#[test]
	fn ttsr_injection_materializes_reminder_in_history_and_timeline() {
		let events = vec![
			user(1, "t1"),
			event(2, 200, EventKind::TtsrInjection {
				turn_id:   "t1".to_string(),
				rules:     vec!["no-badword".to_string()],
				injection: "do not use badword".to_string(),
			}),
			assistant(3, "t1", "m1", 0, &[], false),
			event(4, 400, EventKind::TtsrInjection {
				turn_id:   "t1".to_string(),
				rules:     Vec::new(),
				injection: String::new(),
			}),
		];
		let fold = fold_open_session(&events, None);
		let texts: Vec<&str> = fold
			.history
			.entries
			.iter()
			.map(|entry| entry.message.text.as_str())
			.collect();
		assert_eq!(texts, vec![
			"u1",
			"<system-reminder>\ndo not use badword\n</system-reminder>",
			"a3",
		]);
		assert_eq!(fold.history.entries[1].seq, 2);
		let timeline_texts: Vec<&str> = fold
			.timeline
			.iter()
			.filter_map(|item| match item {
				TimelineItem::Message { text, .. } => Some(text.as_str()),
				_ => None,
			})
			.collect();
		assert_eq!(timeline_texts, vec![
			"u1",
			"<system-reminder>\ndo not use badword\n</system-reminder>",
			"a3",
		]);
		assert_eq!(fold.stats.user_messages, 1, "reminder is not a real user message");
	}

	#[test]
	fn live_snapshot_keeps_active_turn_open_while_reopen_stays_interrupted() {
		// t1 finished cancelled; t2 is the active turn (user prompt +
		// in-flight tool call, no `turn.finished` yet).
		let events = vec![
			user(1, "t1"),
			assistant(2, "t1", "m1", 10, &[], false),
			event(3, 300, EventKind::TurnFinished {
				turn_id: "t1".to_string(),
				data:    TurnFinishedData {
					status:  TurnStatus::Cancelled,
					error:   None,
					reason:  Some("user stop".to_string()),
					summary: None,
				},
			}),
			user(4, "t2"),
			assistant(5, "t2", "m1", 20, &["c-active"], false),
		];

		// Reopen after process death: the unfinished turn is interrupted
		// (summary, markers, and the synthetic finished_at on its call).
		let reopen = fold_open_session(&events, None);
		assert_eq!(reopen.turns[0].status, "cancelled");
		assert_eq!(reopen.turns[1].status, "interrupted");
		assert_eq!(reopen.interrupted_turns, vec!["t2".to_string()]);
		assert_eq!(reopen.interrupted_calls, vec!["c-active".to_string()]);
		let reopen_tool = reopen.timeline.iter().find_map(|item| match item {
			TimelineItem::Tool { call_id, finished, finished_at, .. } if call_id == "c-active" => {
				Some((*finished, *finished_at))
			},
			_ => None,
		});
		assert_eq!(reopen_tool, Some((false, Some(500))));

		// Live snapshot of the active turn: summary stays `open`, no
		// interrupted markers, and the in-flight tool row stays running.
		let live = fold_live_session(&events, None);
		assert_eq!(live.turns[0].status, "cancelled", "settled turn untouched");
		assert_eq!(live.turns[1].status, "open");
		assert!(live.interrupted_turns.is_empty());
		assert!(live.interrupted_calls.is_empty());
		let live_tool = live.timeline.iter().find_map(|item| match item {
			TimelineItem::Tool { call_id, finished, finished_at, .. } if call_id == "c-active" => {
				Some((*finished, *finished_at))
			},
			_ => None,
		});
		assert_eq!(live_tool, Some((false, None)));
	}

	#[test]
	fn legacy_cache_write_folds_into_input_and_never_emits_write_counter() {
		let legacy = ModelUsage {
			input_tokens: Some(10),
			cache_write_tokens: Some(5),
			cache_read_tokens: Some(2),
			..ModelUsage::default()
		};
		let mut folded: Option<ModelUsage> = None;
		add_usage(&mut folded, &legacy);
		let folded = folded.expect("legacy usage folds");
		assert_eq!(folded.input_tokens, Some(15));
		assert_eq!(folded.cache_read_tokens, Some(2));
		assert_eq!(folded.cache_write_tokens, None);

		// A write-only legacy record still folds instead of being dropped.
		let mut write_only: Option<ModelUsage> = None;
		add_usage(&mut write_only, &ModelUsage {
			cache_write_tokens: Some(5),
			..ModelUsage::default()
		});
		let write_only = write_only.expect("write-only usage folds");
		assert_eq!(write_only.input_tokens, Some(5));
		assert_eq!(write_only.cache_write_tokens, None);

		let events = vec![
			user(1, "t1"),
			event(2, 200, EventKind::AssistantMessage {
				turn_id: "t1".to_string(),
				data:    AssistantMessageData {
					text:       "a2".to_string(),
					tool_calls: Vec::new(),
					reasoning:  String::new(),
					usage:      Some(legacy),
					model:      Some("m1".to_string()),
					synthetic:  false,
					step_index: 0,
				},
			}),
		];
		let stats = session_stats(&events);
		assert_eq!(stats.tokens_in, Some(15));
		assert_eq!(stats.cache_read_tokens, Some(2));
		assert_eq!(stats.total_tokens, Some(17));
	}

	#[test]
	fn add_usage_sums_generation_ms_and_ignores_timing_only_zero_fold() {
		let mut folded: Option<ModelUsage> = None;
		add_usage(&mut folded, &ModelUsage { generation_ms: Some(120), ..ModelUsage::default() });
		add_usage(&mut folded, &ModelUsage { generation_ms: Some(80), ..ModelUsage::default() });
		let folded = folded.expect("timing-only usage folds");
		assert_eq!(folded.generation_ms, Some(200));
		assert!(!folded.has_token_counts(), "timing-only usage carries no prompt tokens");

		let mut unchanged: Option<ModelUsage> = None;
		add_usage(&mut unchanged, &ModelUsage::default());
		assert!(unchanged.is_none(), "empty usage leaves the accumulator untouched");
	}
}
