use std::{
	collections::VecDeque,
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex,
		atomic::{AtomicU64, Ordering},
	},
};

use aragent_engine::{
	AgentEvent, ApiError, AppHost, ApprovalPort, AskPort, AstGrepOutput, CancelSignal, EngineConfig,
	ErrorCode, EventSink, FileSearch, GlobOutput, GrepOutput, GrepRequest,
	MAX_STAGED_ATTACHMENT_BYTES, MemoryPort, ModelGateway, Policy, Result, SessionLog, Shell,
	SubagentSemaphorePolicy, UnavailableShell, WebFetchPort, WebSearchPort, Workspace,
	encode_base64, now_ms,
	protocol::{encode_error, encode_event, encode_response, parse_command, parse_id_only},
};
use async_trait::async_trait;
use serde_json::value::RawValue;

use crate::{
	approval::ApprovalQueue,
	ask::AskQueue,
	embeddings::embedding_port_from_config,
	git::AndroidGitPort,
	memory_store::SqliteMemoryPort,
	policy::BashAwarePolicy,
	router::{RouterConfig, RouterModelGateway},
	skills::scan_skills,
	store::JsonlSessionStore,
	web_fetch::GatewayWebFetch,
	web_search::GatewayWebSearch,
	workspace_manager::WorkspaceManager,
};

/// Total number of events buffered between engine producers and the
/// [`Bridge::events`] drain. The queue is bounded by this total (see
/// [`EventQueue`]) so a client that stops draining cannot grow
/// process RAM without limit.
pub const EVENT_CHANNEL_CAP: usize = 1024;

/// Slots of [`EVENT_CHANNEL_CAP`] reserved for interactive control
/// events ([`AgentEvent::ApprovalRequested`] /
/// [`AgentEvent::AskRequested`] / [`AgentEvent::TurnFinished`]):
/// non-control events are admitted only below
/// `EVENT_CHANNEL_CAP - CONTROL_EVENT_RESERVE`, while control events
/// may use the full total. A >960-event backlog of ordinary events
/// therefore cannot starve a pending approval/ask prompt or the
/// `turn.finished` that clears the UI's running state.
pub const CONTROL_EVENT_RESERVE: usize = 64;

/// Admission watermark for non-control events.
const NORMAL_EVENT_LIMIT: usize = EVENT_CHANNEL_CAP - CONTROL_EVENT_RESERVE;

/// Byte budget for the whole buffered queue:
/// 4 MiB of encoded events worst-case in `:server` RAM regardless of
/// payload sizes (previously a paused drain could hold ~960 × 256 KiB
/// of ordinary tool payloads). Control/durable events share the same
/// budget plus a reserve allowance: they bypass
/// the ordinary watermark but not the byte accounting, so a paused
/// client cannot retain ~1024 × 256 KiB of durable payloads either.
pub const EVENT_QUEUE_BYTE_BUDGET: usize = 4 * 1024 * 1024;

/// Extra bytes control/durable events may occupy past
/// [`EVENT_QUEUE_BYTE_BUDGET`]: the reserve that keeps
/// `tool.result`/`assistant.message`/`turn.finished` flowing during a
/// delta flood without reopening the unbounded-RAM hole.
pub const CONTROL_BYTE_RESERVE: usize = 4 * 1024 * 1024;

/// Interactive control + durable events that must not be crowded out
/// by a backlog of ordinary (delta/tool-progress) events. Durable
/// kinds mirror the Kotlin watermark set in `durableSeqOrNull`
/// (a dropped `ToolResult`/`AssistantMessage` left the UI card
/// stuck `running` until turn end; with reserve admission the only
/// remaining drop path is the total count cap).
fn is_control_event(event: &AgentEvent) -> bool {
	matches!(
		event,
		AgentEvent::ApprovalRequested { .. }
			| AgentEvent::AskRequested { .. }
			| AgentEvent::TurnFinished { .. }
			| AgentEvent::ToolResult { .. }
			| AgentEvent::AssistantMessage { .. }
			| AgentEvent::UserMessage { .. }
			| AgentEvent::ContextCompacted { .. }
	)
}

/// Outcome of one non-blocking [`EventQueue::try_push`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Admission {
	Admitted,
	/// At the caller's watermark (full for control, reserve-guarded
	/// for ordinary events): the sink counts a drop + overflow marker.
	Full,
	/// Queue closed by shutdown: drop silently, like a disconnected
	/// receiver did before.
	Closed,
}

struct EventQueueState {
	queue:             VecDeque<Box<RawValue>>,
	queued_bytes:      usize,
	closed:            bool,
	high_water_logged: bool,
}

/// Single FIFO behind both the sink and the drain. One queue (not a
/// side priority channel) keeps emission order exact: a control
/// event admitted into the reserve still lands *behind* every event
/// emitted before it (e.g. `assistant.delta`s ahead of their
/// `turn.finished`), it is only guaranteed space, not immediacy.
/// Push/pop hold the mutex for O(1) work only — producers never wait
/// on a full queue, so the 2-thread runtime cannot deadlock on a
/// paused Kotlin drain.
struct EventQueue {
	state: Mutex<EventQueueState>,
}

impl EventQueue {
	fn new() -> Self {
		Self {
			state: Mutex::new(EventQueueState {
				queue:             VecDeque::new(),
				queued_bytes:      0,
				closed:            false,
				high_water_logged: false,
			}),
		}
	}

	fn try_push(&self, encoded: String, control: bool) -> Admission {
		let (admission, near_full_len) = {
			let mut state = self
				.state
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			if state.closed {
				return Admission::Closed;
			}
			let limit = if control {
				EVENT_CHANNEL_CAP
			} else {
				NORMAL_EVENT_LIMIT
			};
			if state.queue.len() >= limit {
				return Admission::Full;
			}
			// Single-event parcel cap: an event whose parcel cost
			// exceeds the binder-safe
			// cap must never enter the queue — the drain would return
			// it alone and unsplit, and the Kotlin side would lose it
			// to TransactionTooLarge after the pop. Admission::Full
			// turns it into an overflow drop + resync instead, which
			// the snapshot path (384 KiB elision budget) can serve.
			let cost = event_plain_cost(&encoded);
			if cost > MAX_EVENT_PARCEL_BYTES {
				return Admission::Full;
			}
			// Byte budget: ordinary events stop at the budget;
			// control/durable events get
			// the same budget plus the reserve allowance, so a flood
			// of large ToolResults cannot retain unbounded RAM while
			// a delta flood still cannot starve them.
			let byte_limit = if control {
				EVENT_QUEUE_BYTE_BUDGET.saturating_add(CONTROL_BYTE_RESERVE)
			} else {
				EVENT_QUEUE_BYTE_BUDGET
			};
			if state.queued_bytes.saturating_add(cost) > byte_limit {
				return Admission::Full;
			}
			// Retained as RawValue so the envelope embeds it verbatim;
			// invalid JSON is refused like an oversized event.
			let raw = match RawValue::from_string(encoded) {
				Ok(raw) => raw,
				Err(_) => return Admission::Full,
			};
			state.queued_bytes = state.queued_bytes.saturating_add(cost);
			state.queue.push_back(raw);
			let len = state.queue.len();
			let near_full = if !state.high_water_logged
				&& len.saturating_mul(4) >= EVENT_CHANNEL_CAP.saturating_mul(3)
			{
				state.high_water_logged = true;
				Some(len)
			} else {
				None
			};
			(Admission::Admitted, near_full)
		};
		if let Some(len) = near_full_len {
			tracing::warn!(ev = "bridge.channel_near_full", len = len, cap = EVENT_CHANNEL_CAP,);
		}
		admission
	}

	fn pop_front(&self) -> Option<Box<RawValue>> {
		let mut state = self
			.state
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		let popped = state.queue.pop_front();
		if let Some(event) = &popped {
			state.queued_bytes = state
				.queued_bytes
				.saturating_sub(event_plain_cost(event.get()));
		}
		if popped.is_some()
			&& state.high_water_logged
			&& state.queue.len().saturating_mul(2) < EVENT_CHANNEL_CAP
		{
			state.high_water_logged = false;
		}
		popped
	}

	#[cfg(test)]
	fn len(&self) -> usize {
		self
			.state
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.queue
			.len()
	}

	/// Shutdown: discard queued events and refuse later pushes.
	fn close(&self) {
		let mut state = self
			.state
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		state.closed = true;
		state.queue.clear();
		state.queued_bytes = 0;
	}
}

const OVERFLOW_DURABLE_SHIFT: u32 = 32;
const OVERFLOW_COUNT_MASK: u64 = 0xffff_ffff;

/// Packs (durable, total) drop counts into one atomic word so drain
/// and producer observe a consistent pair (two separate counters
/// could lose or misattribute a durable drop in either swap order).
/// High half = durable subset, low = total;
/// counts saturate per half (32-bit overflow of a drop counter is
/// unreachable in practice).
fn overflow_add(word: &AtomicU64, durable: bool) {
	let mut cur = word.load(Ordering::SeqCst);
	loop {
		let total = cur & OVERFLOW_COUNT_MASK;
		let dur = cur >> OVERFLOW_DURABLE_SHIFT;
		let next_total = (total + 1).min(OVERFLOW_COUNT_MASK);
		let next_dur = if durable {
			(dur + 1).min(OVERFLOW_COUNT_MASK)
		} else {
			dur
		};
		let next = (next_dur << OVERFLOW_DURABLE_SHIFT) | next_total;
		match word.compare_exchange(cur, next, Ordering::SeqCst, Ordering::SeqCst) {
			Ok(_) => break,
			Err(actual) => cur = actual,
		}
	}
}

/// Swaps the packed overflow word to zero; returns `(dropped,
/// durable_dropped)` with `durable <= dropped` by construction.
fn overflow_take(word: &AtomicU64) -> (u64, u64) {
	let packed = word.swap(0, Ordering::SeqCst);
	(packed & OVERFLOW_COUNT_MASK, packed >> OVERFLOW_DURABLE_SHIFT)
}

/// Current total drop count without taking (first-drop log gate).
fn overflow_total(word: &AtomicU64) -> u64 {
	word.load(Ordering::SeqCst) & OVERFLOW_COUNT_MASK
}

struct ChannelSink {
	queue:    Arc<EventQueue>,
	/// Packed (durable, total) overflow drop counts — see
	/// [`overflow_add`]. A durable-bearing take makes the drain
	/// deliver the marker at the head of the next batch so the
	/// client resyncs immediately instead of replaying a backlog.
	overflow: Arc<AtomicU64>,
}

impl EventSink for ChannelSink {
	fn emit(&self, event: AgentEvent) {
		// Non-blocking by design: producers run on the 2-thread Tokio
		// runtime, so a blocking send on a full queue would starve
		// both workers (and, from the approval/ask gate, stall
		// `set_foreground`) whenever the Kotlin client pauses
		// draining. Overflow drops the event and counts it; the
		// drain synthesizes one `bridge.overflow` marker carrying the
		// count, so loss is always observable, never silent. The
		// consumer must treat the marker as resync (reload the
		// authoritative session snapshot), like a malformed durable
		// payload. Durable events replay from that snapshot.
		//
		// Control events (approval/ask requests, turn.finished) are
		// admitted into the reserve past the ordinary watermark, so
		// a >960-event backlog cannot drop them. Residual risk,
		// fail-closed: control events beyond the *total* cap (64
		// control events already queued while the client is paused)
		// still drop and count toward the marker; a dropped
		// approval/ask leaves its gate entry pending until
		// respond/background/cancel, and the marker-triggered resync
		// is the recovery path. A closed queue (shutdown) drops
		// immediately without counting.
		let control = is_control_event(&event);
		match self.queue.try_push(encode_event(&event), control) {
			Admission::Admitted | Admission::Closed => {},
			Admission::Full => {
				// Packed single-word increment: drain take and
				// producer add observe one consistent
				// (durable, total) pair in every interleaving.
				overflow_add(&self.overflow, control);
				if overflow_total(&self.overflow) == 1 {
					tracing::warn!(ev = "bridge.overflow", cap = EVENT_CHANNEL_CAP, dropped = 1,);
				}
			},
		}
	}
}

/// Empty drain payload in the current wire format; also the JNI
/// panic/no-bridge fallback. Lives here (not in the Android-only JNI
/// module) so its shape is pinned by host-runnable tests.
pub(crate) const EMPTY_EVENT_BATCH_JSON: &str = r#"{"events":[],"hasMore":false}"#;

pub(crate) fn error_json(message: &str) -> String {
	serde_json::json!({"ok": false, "error": message}).to_string()
}

pub(crate) fn protocol_error_json(id: &str, message: &str) -> String {
	serde_json::json!({
		"v": 1,
		"id": id,
		"ok": false,
		"error": {"code": "Internal", "message": message},
	})
	.to_string()
}

pub(crate) fn ok_json() -> String {
	serde_json::json!({"ok": true}).to_string()
}

/// JNI reply panic guard (pure, host-tested): a panicking `run`
/// yields `panic_response` instead of unwinding across JNI.
pub(crate) fn panic_guarded_text(panic_response: String, run: impl FnOnce() -> String) -> String {
	std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or(panic_response)
}

/// Wire shape of the overflow marker queued by the drain: the generated
/// ephemeral [`AgentEvent::BridgeOverflow`] variant encoded through
/// `encode_event` (no `seq`/`session_id`, so watermark/replay paths
/// ignore it as non-durable).
fn overflow_marker(dropped: u64, durable_dropped: u64) -> String {
	encode_event(&AgentEvent::BridgeOverflow { dropped, ts: now_ms(), durable_dropped })
}

/// Maximum estimated Binder parcel bytes of one [`Bridge::events`] batch.
/// Events embed in the envelope as raw JSON (no second escape
/// pass), so the batch cap is accounted in plain UTF-16 bytes of the raw
/// texts (`batch_event_cost`), not raw event `String::len`. Sized well
/// under the ~1 MiB shared per-process Binder buffer, which concurrent
/// `request()` calls also use.
pub const MAX_EVENT_BATCH_PARCEL_BYTES: usize = 512 * 1024;

/// Max plain UTF-16 bytes of one `request()` response: oversized
/// replies become a structured TooLarge error, not a Binder loss.
pub(crate) const REQUEST_RESPONSE_CAP_BYTES: usize = 512 * 1024;

/// At/under the cap: unchanged. Over: structured TooLarge.
fn cap_request_response(id: &str, encoded: String) -> String {
	if plain_utf16_cost(&encoded) <= REQUEST_RESPONSE_CAP_BYTES {
		return encoded;
	}
	serde_json::json!({
		"v": 1,
		"id": id,
		"ok": false,
		"error": {"code": "TooLarge", "message": "response exceeds 512 KiB binder cap"},
	})
	.to_string()
}

/// Maximum parcel cost of ONE queued event:
/// events above this are refused at admission (counted as overflow
/// drops, recovered via snapshot resync) instead of being returned
/// alone by the drain and lost to TransactionTooLarge. 384 KiB
/// matches the snapshot elision budget
/// (`SNAPSHOT_PARCEL_BUDGET_BYTES`), so any event the live tail
/// refuses is guaranteed representable in the resync snapshot.
pub const MAX_EVENT_PARCEL_BYTES: usize = 384 * 1024;

/// Plain UTF-16 cost of a raw event: envelope embeds verbatim, so no
/// second escape pass exists to double-count.
fn plain_utf16_cost(text: &str) -> usize {
	text.encode_utf16().count().saturating_mul(2)
}

/// Plain UTF-16 cost of one raw event plus the two bytes of separating
/// comma overhead: the single accounting path shared by queue admission
/// (`try_push`), pop refunds (`pop_front`) and drain batches
/// (`batch_event_cost`).
fn event_plain_cost(text: &str) -> usize {
	plain_utf16_cost(text).saturating_add(2)
}

fn batch_event_cost(event: &RawValue) -> usize {
	event_plain_cost(event.get())
}

/// Per-batch envelope skeleton headroom under plain accounting.
const ENVELOPE_RESERVE_BYTES: usize = 64;

/// Wrap an internally serialized event as raw JSON (input is
/// `encode_event` output here, hence valid by construction).
fn raw_event(encoded: String) -> Box<RawValue> {
	RawValue::from_string(encoded).expect("internally serialized event is valid JSON")
}

/// Drain-batch wire envelope: raw event objects, no re-escape.
pub(crate) fn event_batch_envelope_json(events: &[Box<RawValue>], has_more: bool) -> String {
	serde_json::json!({ "events": events, "hasMore": has_more }).to_string()
}

/// One capped drain of the event channel.
pub struct EventBatch {
	pub events:   Vec<Box<RawValue>>,
	/// True when more events remain queued after this batch; the caller
	/// should drain again immediately instead of sleeping.
	pub has_more: bool,
}

/// Shared event queue plus a one-event lookahead, so the batch cap can stop
/// *before* an event that would overflow it without dropping it.
struct EventDrain {
	queue:            Arc<EventQueue>,
	pending:          Option<Box<RawValue>>,
	cap_parcel_bytes: usize,
	/// Packed (durable, total) overflow drops counted by the sink
	/// (`ChannelSink::overflow`); one take per burst.
	overflow:         Arc<AtomicU64>,
	/// Overflow marker held behind every queued real event as
	/// `(dropped, durable_dropped)` counts; drained only once the queue
	/// is empty (see `next_event`).
	overflow_pending: Option<(u64, u64)>,
}

impl EventDrain {
	/// Test helper: stage packed overflow counts (durable, total).
	#[cfg(test)]
	fn overflow_store(&mut self, dropped: u64, durable_dropped: u64) {
		self
			.overflow
			.store((durable_dropped << 32) | dropped, Ordering::SeqCst);
	}

	fn next_event(&mut self) -> Option<Box<RawValue>> {
		// Priority: held lookahead, then queued events, then
		// the overflow marker — a marker therefore lands after every
		// event enqueued before its drops were counted.
		if let Some(event) = self.pending.take() {
			return Some(event);
		}
		match self.queue.pop_front() {
			Some(event) => Some(event),
			None => self
				.overflow_pending
				.take()
				.map(|(dropped, durable_dropped)| raw_event(overflow_marker(dropped, durable_dropped))),
		}
	}

	fn has_pending(&mut self) -> bool {
		if self.pending.is_some() || self.overflow_pending.is_some() {
			return true;
		}
		match self.queue.pop_front() {
			Some(event) => {
				self.pending = Some(event);
				true
			},
			None => false,
		}
	}

	/// Pop events in order until the next one would push the summed parcel
	/// cost past `cap_parcel_bytes`. A single event larger than the cap is
	/// returned alone (never split mid-JSON) — a defensive fallback:
	/// admission refuses events over [`MAX_EVENT_PARCEL_BYTES`], so via
	/// `try_push` every queued event fits the production batch cap alone.
	fn drain_batch(&mut self) -> EventBatch {
		let mut events = Vec::new();
		// Plain UTF-16 batch accounting + envelope reserve.
		let mut parcel_bytes = ENVELOPE_RESERVE_BYTES;
		// Overflow marker: swap the drop counters exactly once per
		// drain (drops landing after the swap form the next marker).
		// A durable-bearing marker (durable_dropped > 0) goes at the
		// HEAD of this batch: the client resyncs its snapshot on
		// sight and discards the stale backlog behind it, so waiting
		// for the backlog to drain would only delay recovery. The
		// take still runs while an ordinary marker is parked in
		// `overflow_pending`: its counters merge into the new marker
		// so durable drops are never stranded behind the parked one.
		// An ordinary marker keeps the original TAIL placement: it is
		// held until after the queued backlog loop and appended only
		// when it fits without a lookahead, else parked in
		// `overflow_pending` behind every queued real event.
		let mut head_marker: Option<Box<RawValue>> = None;
		let mut tail_marker: Option<(Box<RawValue>, u64)> = None;
		let had_pending = self.overflow_pending.is_some();
		// One packed take: durable subset and total are read
		// atomically, so no interleaving can lose or
		// misattribute a durable drop.
		let (new_dropped, new_durable_dropped) = overflow_take(&self.overflow);
		if new_dropped > 0 {
			let (dropped, durable_dropped) = match self.overflow_pending.take() {
				Some((pending_dropped, pending_durable)) => (
					pending_dropped.saturating_add(new_dropped),
					pending_durable.saturating_add(new_durable_dropped),
				),
				None => (new_dropped, new_durable_dropped),
			};
			if durable_dropped > 0 {
				tracing::warn!(
					ev = "bridge.overflow_drain",
					dropped = dropped,
					durable_dropped = durable_dropped,
				);
				head_marker = Some(raw_event(overflow_marker(dropped, durable_dropped)));
			} else if had_pending {
				tracing::warn!(ev = "bridge.overflow_drain", dropped = dropped);
				self.overflow_pending = Some((dropped, 0));
			} else {
				tracing::warn!(ev = "bridge.overflow_drain", dropped = dropped);
				tail_marker = Some((raw_event(overflow_marker(dropped, 0)), dropped));
			}
		}
		if let Some(marker) = head_marker {
			parcel_bytes = parcel_bytes.saturating_add(batch_event_cost(&marker));
			events.push(marker);
		}
		while let Some(event) = self.next_event() {
			let cost = batch_event_cost(&event);
			if !events.is_empty() && parcel_bytes.saturating_add(cost) > self.cap_parcel_bytes {
				self.pending = Some(event);
				break;
			}
			parcel_bytes = parcel_bytes.saturating_add(cost);
			events.push(event);
			if parcel_bytes >= self.cap_parcel_bytes {
				break;
			}
		}
		if let Some((marker, dropped)) = tail_marker {
			let cost = batch_event_cost(&marker);
			if self.pending.is_none()
				&& (events.is_empty() || parcel_bytes.saturating_add(cost) <= self.cap_parcel_bytes)
			{
				parcel_bytes = parcel_bytes.saturating_add(cost);
				events.push(marker);
			} else {
				self.overflow_pending = Some((dropped, 0));
			}
		}
		let has_more = self.has_pending();
		EventBatch { events, has_more }
	}
}

#[cfg(test)]
mod host_budget_tests {
	use super::{
		HOST_MAX_BLOCKING_THREADS, HOST_MAX_CACHED_WORKSPACES, HOST_SNAPSHOT_CAP_BYTES,
		HOST_WORKER_THREADS,
	};

	#[test]
	fn fixed_host_budgets() {
		assert_eq!(HOST_SNAPSHOT_CAP_BYTES, 16 * 1024 * 1024);
		assert_eq!(HOST_MAX_CACHED_WORKSPACES, 4);
		assert_eq!(HOST_WORKER_THREADS, 4);
		assert_eq!(HOST_MAX_BLOCKING_THREADS, 32);
	}
}

#[cfg(test)]
mod wire_helper_tests {
	use super::{
		EMPTY_EVENT_BATCH_JSON, error_json, materialize_staged_attachments, ok_json,
		protocol_error_json,
	};

	fn staging_dir(label: &str) -> std::path::PathBuf {
		let dir = std::env::temp_dir().join(format!(
			"omp-staged-{label}-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.map(|d| d.as_nanos())
				.unwrap_or(0)
		));
		std::fs::create_dir_all(&dir).expect("staging dir");
		dir
	}

	#[test]
	fn materialize_fills_base64_and_reports_files() {
		let dir = staging_dir("ok");
		std::fs::write(dir.join("att-1.png"), b"hello").expect("staged bytes");
		let mut params = serde_json::json!({
			"attachments": [
				{"kind": "image", "mime": "image/png", "staged_path": "att-1.png"},
				{"kind": "file", "mime": "text/plain", "data_base64": "aGk="}
			]
		});
		let done = materialize_staged_attachments(&dir, &mut params).expect("materialize");
		assert_eq!(done, vec!["att-1.png".to_string()]);
		assert_eq!(params["attachments"][0]["data_base64"], "aGVsbG8=");
		assert_eq!(params["attachments"][1]["data_base64"], "aGk=", "inline untouched");
		let _ = std::fs::remove_dir_all(&dir);
	}

	#[test]
	fn materialize_rejects_escape_and_missing() {
		let dir = staging_dir("bad");
		let outside = dir.parent().expect("parent").join("omp-staged-outside.bin");
		std::fs::write(&outside, b"x").expect("outside file");
		let mut escape = serde_json::json!({
			"attachments": [{"kind": "image", "mime": "image/png", "staged_path": "../omp-staged-outside.bin"}]
		});
		assert!(materialize_staged_attachments(&dir, &mut escape).is_err(), "escape rejected");
		let mut missing = serde_json::json!({
			"attachments": [{"kind": "image", "mime": "image/png", "staged_path": "nope.png"}]
		});
		assert!(materialize_staged_attachments(&dir, &mut missing).is_err(), "missing rejected");
		let _ = std::fs::remove_file(&outside);
		let _ = std::fs::remove_dir_all(&dir);
	}

	// Characterization (fresh review): these pure helpers back the
	// whole JNI response surface; pin exact shapes so Kotlin parsers
	// cannot drift. Host-runnable (no JNI env).
	#[test]
	fn ok_json_shape() {
		assert_eq!(ok_json(), r#"{"ok":true}"#);
	}

	#[test]
	fn respond_text_returns_panic_response_on_panic() {
		// The JNI panic guard returns the fallback
		// response instead of unwinding, and passes values through.
		use super::panic_guarded_text;

		assert_eq!(panic_guarded_text("fallback".to_string(), || "value".to_string()), "value");
		assert_eq!(panic_guarded_text("fallback".to_string(), || panic!("boom")), "fallback");
	}

	#[test]
	fn request_returns_structured_too_large_for_oversized_reply() {
		// At the cap the reply passes through untouched;
		// one UTF-16 unit over it becomes a structured TooLarge error
		// (never a truncated JSON body, never a Binder-level loss).
		use super::{REQUEST_RESPONSE_CAP_BYTES, cap_request_response};

		let at_cap = "x".repeat(REQUEST_RESPONSE_CAP_BYTES / 2);
		assert_eq!(cap_request_response("r1", at_cap.clone()), at_cap);

		let over_cap = "x".repeat(REQUEST_RESPONSE_CAP_BYTES / 2 + 1);
		let capped = cap_request_response("r1", over_cap);
		let parsed: serde_json::Value =
			serde_json::from_str(&capped).expect("TooLarge reply is valid JSON");
		assert_eq!(parsed["id"], serde_json::json!("r1"));
		assert_eq!(parsed["ok"], serde_json::json!(false));
		assert_eq!(parsed["error"]["code"], serde_json::json!("TooLarge"));

		// Small replies are untouched.
		let small = r#"{"v":1,"id":"r2","ok":true,"result":{}}"#;
		assert_eq!(cap_request_response("r2", small.to_string()), small);
	}

	#[test]
	fn error_json_shape_and_escaping() {
		assert_eq!(error_json("boom"), r#"{"ok":false,"error":"boom"}"#);
		assert_eq!(error_json("a\"b\nc"), r#"{"ok":false,"error":"a\"b\nc"}"#);
	}

	#[test]
	fn protocol_error_json_shape() {
		assert_eq!(
			protocol_error_json("req-1", "nope"),
			r#"{"v":1,"id":"req-1","ok":false,"error":{"code":"Internal","message":"nope"}}"#
		);
	}

	#[test]
	fn empty_batch_fallback_matches_drain_wire_format() {
		let parsed: serde_json::Value =
			serde_json::from_str(EMPTY_EVENT_BATCH_JSON).expect("valid json");
		assert_eq!(parsed["events"], serde_json::json!([]));
		assert_eq!(parsed["hasMore"], false);
	}
}

#[cfg(test)]
mod event_batch_tests {
	use std::sync::{
		Arc,
		atomic::{AtomicU64, Ordering},
		mpsc,
	};

	use super::{
		Admission, CONTROL_EVENT_RESERVE, ENVELOPE_RESERVE_BYTES, EVENT_CHANNEL_CAP, EventBatch,
		EventDrain, EventQueue, MAX_EVENT_BATCH_PARCEL_BYTES, MAX_EVENT_PARCEL_BYTES,
		NORMAL_EVENT_LIMIT, batch_event_cost, event_batch_envelope_json, event_plain_cost, raw_event,
	};

	fn drain_with(payloads: Vec<String>, cap: usize) -> EventDrain {
		let queue = Arc::new(EventQueue::new());
		for payload in payloads {
			assert_eq!(
				queue.try_push(payload, false),
				Admission::Admitted,
				"fixture payload within cap"
			);
		}
		EventDrain {
			queue,
			pending: None,
			cap_parcel_bytes: cap,
			overflow: Arc::new(AtomicU64::new(0)),
			overflow_pending: None,
		}
	}

	fn contents(batch: &EventBatch) -> Vec<&str> {
		batch.events.iter().map(|event| event.get()).collect()
	}

	#[test]
	fn drain_envelope_events_are_raw_objects() {
		// Events embed verbatim; one parse recovers the values.
		let event = r#"{"type":"assistant.delta","data":"a\"b\\c\nd"}"#;
		let mut drain = drain_with(vec![event.to_string()], MAX_EVENT_BATCH_PARCEL_BYTES);
		let batch = drain.drain_batch();
		let envelope = event_batch_envelope_json(&batch.events, batch.has_more);
		assert!(envelope.contains(event), "event must embed verbatim: {envelope}");
		let parsed: serde_json::Value =
			serde_json::from_str(&envelope).expect("envelope is valid JSON");
		assert_eq!(parsed["events"][0]["data"], serde_json::json!("a\"b\\c\nd"));
		assert_eq!(parsed["hasMore"], serde_json::json!(false));
	}

	#[test]
	fn envelope_empty_batch_matches_wire_format() {
		let envelope = event_batch_envelope_json(&[], false);
		let parsed: serde_json::Value =
			serde_json::from_str(&envelope).expect("envelope is valid JSON");
		assert_eq!(parsed, serde_json::json!({"events": [], "hasMore": false}));
	}

	#[test]
	fn plain_utf16_batch_accounting_admits_quote_heavy_events() {
		// Plain accounting fits quote-heavy events the old
		// escape-aware accounting would split.
		let quote_heavy = format!("{{\"d\":\"{}\"}}", "\\\"".repeat(40));
		let raw = raw_event(quote_heavy.clone());
		let per_event = batch_event_cost(&raw);
		let cap = ENVELOPE_RESERVE_BYTES + 2 * per_event;
		let mut drain = drain_with(vec![quote_heavy.clone(), quote_heavy], cap);
		let batch = drain.drain_batch();
		assert_eq!(batch.events.len(), 2, "both events must fit one plain-cost batch");
		assert!(!batch.has_more);
	}

	#[test]
	fn oversized_event_refused_at_admission_without_accounting() {
		// A >384 KiB parcel must never enter the
		// queue (the drain would return it alone and Binder would
		// drop it after the pop). Refusal = Admission::Full (overflow
		// drop + resync) and must not touch queued_bytes accounting.
		let queue = EventQueue::new();
		let huge = "z".repeat(MAX_EVENT_PARCEL_BYTES);
		assert_eq!(queue.try_push(huge, true), Admission::Full);
		let state = queue
			.state
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		assert_eq!(state.queued_bytes, 0);
		assert!(state.queue.is_empty());
	}

	#[test]
	fn splits_past_cap_preserving_order_and_content() {
		// Payloads are JSON numbers (valid RawValue); plain batch cost is
		// 22 B each, so cap = 64 reserve + 2 events fits exactly two.
		let payloads = vec![
			"1111111111".to_string(),
			"2222222222".to_string(),
			"3333333333".to_string(),
			"4444444444".to_string(),
		];
		let mut drain = drain_with(payloads, ENVELOPE_RESERVE_BYTES + 44);

		let first = drain.drain_batch();
		assert_eq!(contents(&first), vec!["1111111111", "2222222222"]);
		assert!(first.has_more);

		let second = drain.drain_batch();
		assert_eq!(contents(&second), vec!["3333333333", "4444444444"]);
		assert!(!second.has_more);
	}

	#[test]
	fn exact_cap_fit_is_single_batch_without_more() {
		// Plain costs: 10-digit number = 22 B, 15-digit = 32 B; cap is
		// the exact reserve + both costs.
		let mut drain = drain_with(
			vec!["1111111111".to_string(), "222222222222222".to_string()],
			ENVELOPE_RESERVE_BYTES + 54,
		);

		let batch = drain.drain_batch();

		assert_eq!(batch.events.len(), 2);
		assert!(!batch.has_more);
	}

	#[test]
	fn oversized_single_event_returned_alone_unsplit() {
		// Parcel cost ~200_004 B: admitted under the 384 KiB single-event
		// cap (review fix: the old 512 KiB+1 fixture is now REFUSED at
		// admission) but over this drain's custom batch cap, exercising
		// the defensive returned-alone branch.
		let big = "1".repeat(100_000);
		let mut drain = drain_with(vec![big.clone(), "12345".to_string()], 128 * 1024);

		let first = drain.drain_batch();
		assert_eq!(first.events.len(), 1);
		assert_eq!(first.events[0].get(), big.as_str());
		assert!(first.has_more);

		let second = drain.drain_batch();
		assert_eq!(contents(&second), vec!["12345"]);
		assert!(!second.has_more);
	}

	#[test]
	fn empty_queue_is_empty_batch_without_more() {
		let mut drain = drain_with(Vec::new(), MAX_EVENT_BATCH_PARCEL_BYTES);

		let batch = drain.drain_batch();

		assert!(batch.events.is_empty());
		assert!(!batch.has_more);
	}

	#[test]
	fn admission_uses_plain_utf16_cost_for_single_accounting() {
		let queue = EventQueue::new();
		// Valid JSON string whose old escape-aware cost exceeded the
		// single-event parcel cap while its plain UTF-16 cost fits.
		let encoded = format!("\"{}\"", "\\\"".repeat(90_000));
		let expected = event_plain_cost(&encoded);
		assert!(expected <= MAX_EVENT_PARCEL_BYTES, "fixture fits plain cap: {expected}");
		assert!(
			aragent_engine::json_string_utf16_units(&encoded)
				.saturating_mul(2)
				.saturating_add(4)
				> MAX_EVENT_PARCEL_BYTES,
			"fixture would have been refused by escape-aware accounting"
		);
		assert_eq!(queue.try_push(encoded, false), Admission::Admitted);
		{
			let state = queue
				.state
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			assert_eq!(state.queued_bytes, expected, "admission accounts plain cost");
		}
		let popped = queue.pop_front().expect("popped");
		assert_eq!(batch_event_cost(&popped), expected, "drain accounts the same cost");
		let state = queue
			.state
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		assert_eq!(state.queued_bytes, 0, "pop refunds the same cost");
	}

	fn approval_event() -> aragent_engine::AgentEvent {
		aragent_engine::AgentEvent::ApprovalRequested {
			request_id:      "r1".to_string(),
			session_id:      "s".to_string(),
			call_id:         "c1".to_string(),
			tool:            "bash".to_string(),
			summary:         "run".to_string(),
			arguments:       Default::default(),
			always_patterns: Vec::new(),
			origin:          None,
			tier:            aragent_engine::ApprovalTier::Routine,
			ts:              None,
		}
	}

	fn ask_event() -> aragent_engine::AgentEvent {
		aragent_engine::AgentEvent::AskRequested {
			request_id: "r2".to_string(),
			session_id: "s".to_string(),
			call_id:    "c2".to_string(),
			questions:  Vec::new(),
			ts:         None,
		}
	}

	fn turn_finished_event() -> aragent_engine::AgentEvent {
		aragent_engine::AgentEvent::TurnFinished {
			session_id: "s".to_string(),
			seq:        9,
			ts:         123,
			turn_id:    "t1".to_string(),
			status:     aragent_engine::TurnStatus::Completed,
			error:      None,
			reason:     None,
			summary:    None,
		}
	}

	fn fill_normal_watermark(queue: &EventQueue) {
		for _ in 0..NORMAL_EVENT_LIMIT {
			assert_eq!(queue.try_push("\"filler\"".to_string(), false), Admission::Admitted);
		}
	}

	#[test]
	fn emit_past_normal_watermark_drops_and_counts_without_blocking() {
		use std::time::Duration;

		use aragent_engine::EventSink as _;

		let queue = Arc::new(EventQueue::new());
		fill_normal_watermark(&queue);
		let dropped = Arc::new(AtomicU64::new(0));
		let sink = super::ChannelSink { queue: Arc::clone(&queue), overflow: dropped.clone() };
		let (done_tx, done_rx) = mpsc::channel();
		let emitter = std::thread::spawn(move || {
			for _ in 0..6 {
				sink.emit(aragent_engine::AgentEvent::TurnStarted {
					session_id: "s".to_string(),
					turn_id:    "t".to_string(),
				});
			}
			let _ = done_tx.send(());
		});
		done_rx
			.recv_timeout(Duration::from_secs(2))
			.expect("emit must not block on a full queue");
		emitter.join().expect("emitter thread");
		assert_eq!(super::overflow_total(&dropped), 6, "6 ordinary emits past the watermark");
		assert_eq!(queue.len(), NORMAL_EVENT_LIMIT, "reserve slots stay free for control");
	}

	#[test]
	fn full_queue_admits_control_events_into_reserve_in_emission_order() {
		use aragent_engine::EventSink as _;

		let queue = Arc::new(EventQueue::new());
		fill_normal_watermark(&queue);
		let dropped = Arc::new(AtomicU64::new(0));
		let sink = super::ChannelSink { queue: Arc::clone(&queue), overflow: dropped.clone() };
		sink.emit(approval_event());
		sink.emit(ask_event());
		sink.emit(turn_finished_event());
		assert_eq!(super::overflow_total(&dropped), 0, "control events admitted into reserve");
		assert_eq!(queue.len(), NORMAL_EVENT_LIMIT + 3);
		// Ordinary events still count drops while the reserve is in use.
		sink.emit(aragent_engine::AgentEvent::TurnStarted {
			session_id: "s".to_string(),
			turn_id:    "t".to_string(),
		});
		assert_eq!(super::overflow_total(&dropped), 1);

		let queued: Vec<String> = std::iter::from_fn(|| queue.pop_front())
			.map(|event| event.get().to_string())
			.collect();
		assert_eq!(queued.len(), NORMAL_EVENT_LIMIT + 3);
		assert!(
			queued[NORMAL_EVENT_LIMIT].contains(r#""approval.requested""#),
			"{}",
			queued[NORMAL_EVENT_LIMIT]
		);
		assert!(
			queued[NORMAL_EVENT_LIMIT + 1].contains(r#""ask.requested""#),
			"{}",
			queued[NORMAL_EVENT_LIMIT + 1]
		);
		assert!(
			queued[NORMAL_EVENT_LIMIT + 2].contains(r#""turn.finished""#),
			"{}",
			queued[NORMAL_EVENT_LIMIT + 2]
		);
	}

	#[test]
	fn control_events_do_not_jump_ahead_of_earlier_events() {
		use aragent_engine::EventSink as _;

		let queue = Arc::new(EventQueue::new());
		let dropped = Arc::new(AtomicU64::new(0));
		let sink = super::ChannelSink { queue: Arc::clone(&queue), overflow: dropped.clone() };
		sink.emit(aragent_engine::AgentEvent::TurnStarted {
			session_id: "s".to_string(),
			turn_id:    "t1".to_string(),
		});
		sink.emit(turn_finished_event());
		sink.emit(aragent_engine::AgentEvent::TurnStarted {
			session_id: "s".to_string(),
			turn_id:    "t2".to_string(),
		});
		let first = queue.pop_front().expect("turn.started queued");
		let finished = queue.pop_front().expect("turn.finished queued");
		let after = queue.pop_front().expect("second turn.started queued");
		assert!(first.get().contains(r#""turn.started""#), "{first}");
		assert!(finished.get().contains(r#""turn.finished""#), "{finished}");
		assert!(after.get().contains(r#""turn.started""#), "{after}");
	}

	#[test]
	fn control_beyond_total_cap_drops_and_counts_then_recovers_on_drain() {
		use aragent_engine::EventSink as _;

		let queue = Arc::new(EventQueue::new());
		fill_normal_watermark(&queue);
		let dropped = Arc::new(AtomicU64::new(0));
		let sink = super::ChannelSink { queue: Arc::clone(&queue), overflow: dropped.clone() };
		for _ in 0..CONTROL_EVENT_RESERVE {
			sink.emit(approval_event());
		}
		assert_eq!(queue.len(), EVENT_CHANNEL_CAP);
		assert_eq!(super::overflow_total(&dropped), 0, "reserve admits control up to total cap");
		sink.emit(approval_event());
		assert_eq!(super::overflow_total(&dropped), 1, "control past the total cap drops+counts");
		assert!(queue.pop_front().is_some(), "drain one event frees a slot");
		sink.emit(aragent_engine::AgentEvent::TurnStarted {
			session_id: "s".to_string(),
			turn_id:    "t".to_string(),
		});
		assert_eq!(super::overflow_total(&dropped), 2, "ordinary emit still reserve-guarded");
		sink.emit(turn_finished_event());
		assert_eq!(super::overflow_total(&dropped), 2, "control readmitted after drain");
		assert_eq!(queue.len(), EVENT_CHANNEL_CAP);
	}

	#[test]
	fn closed_queue_drops_silently_without_counting() {
		use aragent_engine::EventSink as _;

		let queue = Arc::new(EventQueue::new());
		let dropped = Arc::new(AtomicU64::new(0));
		let sink = super::ChannelSink { queue: Arc::clone(&queue), overflow: dropped.clone() };
		queue.close();
		sink.emit(aragent_engine::AgentEvent::TurnStarted {
			session_id: "s".to_string(),
			turn_id:    "t".to_string(),
		});
		sink.emit(approval_event());
		assert_eq!(super::overflow_total(&dropped), 0, "shutdown drops are not overflow drops");
		assert!(queue.pop_front().is_none());
		assert_eq!(queue.try_push("x".to_string(), true), Admission::Closed);
	}

	#[test]
	fn drain_emits_overflow_marker_once() {
		use std::sync::atomic::Ordering;

		let mut drain = drain_with(vec!["12345".to_string()], MAX_EVENT_BATCH_PARCEL_BYTES);
		drain.overflow_store(3, 0);
		let batch = drain.drain_batch();
		assert_eq!(batch.events.len(), 2);
		// Ordinary drop markers keep TAIL placement: the queued backlog
		// leads the batch and the marker follows it.
		assert_eq!(batch.events[0].get(), "12345");
		assert!(
			batch.events[1]
				.get()
				.contains(r#""type":"bridge.overflow""#),
			"{}",
			batch.events[1].get()
		);
		assert!(batch.events[1].get().contains(r#""dropped":3"#), "{}", batch.events[1].get());
		assert!(!batch.has_more);
		let again = drain.drain_batch();
		assert!(again.events.is_empty() && !again.has_more, "marker must not repeat");
	}

	#[test]
	fn drain_delivers_overflow_marker_after_queued_events() {
		use std::sync::atomic::Ordering;

		let payloads = vec![
			"1111111111".to_string(),
			"2222222222".to_string(),
			"3333333333".to_string(),
			"4444444444".to_string(),
		];
		let mut drain = drain_with(payloads, ENVELOPE_RESERVE_BYTES + 44);
		drain.overflow_store(2, 0);

		// Ordinary marker stays behind the queued events: the first batches
		// deliver the backlog, then the marker is appended once it fits (or
		// parked when the next event is held as lookahead).
		let first = drain.drain_batch();
		assert_eq!(first.events.len(), 2, "two queued events lead");
		assert!(
			!first
				.events
				.iter()
				.any(|event| event.get().contains("bridge.overflow"))
		);
		assert!(first.has_more);
		let second = drain.drain_batch();
		assert_eq!(second.events.len(), 2);
		assert!(
			!second
				.events
				.iter()
				.any(|event| event.get().contains("bridge.overflow")),
			"backlog drains before the ordinary marker"
		);
		assert!(second.has_more);
		let third = drain.drain_batch();
		assert_eq!(third.events.len(), 1, "marker alone once the backlog is drained");
		assert!(
			third.events[0]
				.get()
				.contains(r#""type":"bridge.overflow""#)
		);
		assert!(third.events[0].get().contains(r#""dropped":2"#));
		assert!(!third.has_more);
	}

	#[test]
	fn drain_merges_parked_counter_into_raised_durable_marker() {
		let mut drain = drain_with(vec!["1111111111".to_string()], MAX_EVENT_BATCH_PARCEL_BYTES);
		drain.overflow_pending = Some((3, 0));
		drain.overflow_store(2, 1);
		let batch = drain.drain_batch();
		assert_eq!(batch.events.len(), 2);
		let head = batch.events[0].get();
		assert!(head.contains(r#""type":"bridge.overflow""#), "{head}");
		assert!(head.contains(r#""dropped":5"#), "parked drops merged: {head}");
		assert!(head.contains(r#""durable_dropped":1"#), "{head}");
		assert_eq!(batch.events[1].get(), "1111111111");
		assert!(!batch.has_more, "parked marker is consumed by the merged durable marker");
		let again = drain.drain_batch();
		assert!(again.events.is_empty() && !again.has_more, "marker must not repeat");
	}

	#[test]
	fn drain_merges_new_ordinary_drops_into_parked_marker() {
		let mut drain = drain_with(vec!["1111111111".to_string()], MAX_EVENT_BATCH_PARCEL_BYTES);
		drain.overflow_pending = Some((3, 0));
		drain.overflow_store(2, 0);
		let batch = drain.drain_batch();
		assert_eq!(batch.events.len(), 2);
		assert_eq!(batch.events[0].get(), "1111111111");
		let marker = batch.events[1].get();
		assert!(marker.contains(r#""type":"bridge.overflow""#), "{marker}");
		assert!(marker.contains(r#""dropped":5"#), "parked marker stays behind events: {marker}");
		assert!(
			!marker.contains("durable_dropped"),
			"zero durable_dropped is omitted from the marker: {marker}"
		);
		assert!(!batch.has_more);
	}

	#[test]
	fn drain_delivers_durable_overflow_marker_at_batch_head() {
		use std::sync::atomic::Ordering;

		let payloads =
			vec!["1111111111".to_string(), "2222222222".to_string(), "3333333333".to_string()];
		let mut drain = drain_with(payloads, ENVELOPE_RESERVE_BYTES + 44);
		drain.overflow_store(3, 1);

		let first = drain.drain_batch();
		// The durable marker leads the batch so the client resyncs
		// immediately; the backlog follows in the same batch.
		assert!(
			first.events[0]
				.get()
				.contains(r#""type":"bridge.overflow""#),
			"{}",
			first.events[0].get()
		);
		assert!(first.events[0].get().contains(r#""dropped":3"#), "{}", first.events[0].get());
		assert!(
			first.events[0].get().contains(r#""durable_dropped":1"#),
			"{}",
			first.events[0].get()
		);
		// The marker's plain cost alone exceeds this cap, so it travels
		// alone (single-event rule); the backlog follows.
		assert_eq!(first.events.len(), 1, "oversized marker returned alone");
		assert!(first.has_more);
		let second = drain.drain_batch();
		assert_eq!(second.events.len(), 2);
		assert!(second.has_more);
		let third = drain.drain_batch();
		assert_eq!(third.events.len(), 1);
		assert!(!third.has_more);
	}

	#[test]
	fn bounded_event_queue_holds_cap_then_accepts_after_drain() {
		assert_eq!(EVENT_CHANNEL_CAP, 1024);
		assert_eq!(CONTROL_EVENT_RESERVE, 64);
		let queue = EventQueue::new();
		for index in 0..EVENT_CHANNEL_CAP {
			assert_eq!(
				queue.try_push(index.to_string(), true),
				Admission::Admitted,
				"control pushes within total cap"
			);
		}
		assert_eq!(
			queue.try_push("overflow".to_string(), true),
			Admission::Full,
			"queue must be full at cap"
		);
		assert!(queue.pop_front().is_some(), "drain one event");
		assert_eq!(
			queue.try_push("\"after drain\"".to_string(), true),
			Admission::Admitted,
			"space freed by drain"
		);
	}
}

/// Fixed host budgets (no runtime RAM detection): snapshot cap,
/// cached workspaces, and explicit Tokio thread budgets instead of
/// Tokio defaults (worker = core count, blocking = 512). The
/// engine runs at most JoinSet-wide tool concurrency (4 by the
/// read-only window; the turn loop itself is sequential per
/// session), so 4/32 cover every await point on any device class.
const HOST_SNAPSHOT_CAP_BYTES: usize = 16 * 1024 * 1024;
const HOST_MAX_CACHED_WORKSPACES: usize = 4;
const HOST_WORKER_THREADS: usize = 4;
const HOST_MAX_BLOCKING_THREADS: usize = 32;

/// Testable host boundary with no Android dependencies.
pub struct Bridge {
	runtime:       tokio::runtime::Runtime,
	host:          Arc<AppHost>,
	approval:      Arc<ApprovalQueue>,
	ask:           Arc<AskQueue>,
	events:        Mutex<EventDrain>,
	staging_dir:   PathBuf,
	config_paths:  crate::config_store::ConfigPaths,
	config_root:   PathBuf,
	workspace_dir: String,
}

/// Resolves `staged_path` attachments in a `turn.prompt` params value:
/// reads each contained staging file (canonical path must stay under
/// the canonical staging root, size-capped) and fills `data_base64`.
/// Returns the staged file names materialized, for deletion after the
/// prompt is accepted (the journal then persists the inline bytes).
fn materialize_staged_attachments(
	staging_dir: &Path,
	params: &mut serde_json::Value,
) -> std::result::Result<Vec<String>, String> {
	let Some(attachments) = params
		.get_mut("attachments")
		.and_then(|value| value.as_array_mut())
	else {
		return Ok(Vec::new());
	};
	if attachments
		.iter()
		.all(|att| att.get("staged_path").is_none())
	{
		return Ok(Vec::new());
	}
	let root = std::fs::canonicalize(staging_dir)
		.map_err(|_| "attachment staging directory unavailable".to_string())?;
	let mut done = Vec::new();
	for att in attachments.iter_mut() {
		let Some(staged) = att
			.get("staged_path")
			.and_then(|value| value.as_str())
			.map(str::to_owned)
		else {
			continue;
		};
		let already = att
			.get("data_base64")
			.and_then(|value| value.as_str())
			.is_some_and(|data| !data.is_empty());
		if already {
			continue;
		}
		let candidate = staging_dir.join(&staged);
		let canonical = std::fs::canonicalize(&candidate)
			.map_err(|_| format!("staged attachment not found: {staged}"))?;
		if !canonical.starts_with(&root) || !canonical.is_file() {
			return Err(format!("staged attachment escapes staging directory: {staged}"));
		}
		let meta = std::fs::metadata(&canonical)
			.map_err(|_| format!("staged attachment unreadable: {staged}"))?;
		if meta.len() > MAX_STAGED_ATTACHMENT_BYTES as u64 {
			return Err(format!(
				"staged attachment exceeds {MAX_STAGED_ATTACHMENT_BYTES}-byte limit: {staged}"
			));
		}
		let bytes = std::fs::read(&canonical)
			.map_err(|_| format!("staged attachment unreadable: {staged}"))?;
		att["data_base64"] = serde_json::Value::String(encode_base64(&bytes));
		done.push(staged);
	}
	Ok(done)
}

/// Constructor-time placeholders until [`WorkspaceManager`] is installed
/// as the host resolver: every session opens from a resolved bundle, so
/// these never serve a request. They keep `Bridge::new` from pinning an
/// initial workspace bundle in `AppHost`'s fallback fields.
struct PlaceholderWorkspace;

fn placeholder_port() -> ApiError {
	ApiError::new(ErrorCode::Unavailable, "workspace ports are not configured in this host")
}

#[async_trait]
impl Workspace for PlaceholderWorkspace {
	async fn read_text(
		&self,
		_path: &str,
		_offset: Option<i64>,
		_limit: Option<usize>,
	) -> Result<String> {
		Err(placeholder_port())
	}

	async fn write_text(&self, _path: &str, _content: &str) -> Result<()> {
		Err(placeholder_port())
	}

	async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
		Err(placeholder_port())
	}
}

struct PlaceholderFileSearch;

#[async_trait]
impl FileSearch for PlaceholderFileSearch {
	async fn list_files(
		&self,
		_pattern: Option<&str>,
		_sub_path: Option<&str>,
		_hidden: bool,
		_gitignore: bool,
		_limit: usize,
		_cancel: CancelSignal,
	) -> Result<GlobOutput> {
		Err(placeholder_port())
	}

	async fn grep_text(&self, _request: &GrepRequest, _cancel: CancelSignal) -> Result<GrepOutput> {
		Err(placeholder_port())
	}

	async fn ast_grep_text(
		&self,
		_pat: &str,
		_sub_path: Option<&str>,
		_skip: usize,
		_limit: usize,
		_cancel: CancelSignal,
	) -> Result<AstGrepOutput> {
		Err(placeholder_port())
	}
}

impl Bridge {
	pub fn new(
		sessions_dir: String,
		workspace_dir: String,
		router_url: String,
		router_api_key: String,
		files_dir: PathBuf,
	) -> Result<Self> {
		let mut config = EngineConfig::default();
		config.snapshot_cap_bytes = HOST_SNAPSHOT_CAP_BYTES;
		config.max_concurrent_read_only_tools = 4;
		config.subagents.semaphore_policy = SubagentSemaphorePolicy::Queue;
		let queue = Arc::new(EventQueue::new());
		let dropped = Arc::new(AtomicU64::new(0));
		let overflow = dropped.clone();
		let sink: Arc<dyn EventSink> =
			Arc::new(ChannelSink { queue: Arc::clone(&queue), overflow: dropped.clone() });
		// Attachment staging dir: sibling of the sessions dir under the
		// host config root the Kotlin runtime owns. Swept at startup —
		// staged files only ever reference in-flight prompts of the
		// previous process.
		let staging_dir = PathBuf::from(&sessions_dir)
			.parent()
			.map(|parent| parent.join("staging"))
			.unwrap_or_else(|| PathBuf::from(&sessions_dir).join("staging"));
		let _ = std::fs::create_dir_all(&staging_dir);
		if let Ok(entries) = std::fs::read_dir(&staging_dir) {
			for entry in entries.flatten() {
				let _ = std::fs::remove_file(entry.path());
			}
		}
		let search_store = Arc::new(JsonlSessionStore::new(PathBuf::from(&sessions_dir))?);
		let store: Arc<dyn SessionLog> = search_store.clone();
		// User-level context files resolve from the host support dir: the
		// sessions dir's parent (Kotlin passes `configDir/sessions`, see
		// AgentConnection.kt:195-196), never a hardcoded home path.
		let user_context_dir = PathBuf::from(&sessions_dir).parent().map(Path::to_path_buf);
		// Effective AppConfig: global file under the host config dir
		// plus the strict project file at the seeded workspace root.
		// Seed `EngineConfig.app_config` with it so the actor overlay
		// guard (engine) never replaces host-tuned fields with
		// untouched defaults: effective == base snapshot here.
		let config_root: PathBuf = user_context_dir
			.clone()
			.unwrap_or_else(|| PathBuf::from(&sessions_dir));
		// Android `Context.cacheDir` is the app-private `cache` sibling
		// of `filesDir` (JNI derives filesDir from the sessions-dir
		// path); hook payloads stage there, never in the agent-writable
		// workspace and never in a world-shared temp dir.
		let cache_dir = files_dir
			.parent()
			.filter(|dir| !dir.as_os_str().is_empty())
			.map(|dir| dir.join("cache"))
			.unwrap_or_else(|| files_dir.join("cache"));
		let config_paths = crate::config_store::ConfigPaths::new(&config_root);
		let effective = crate::config_store::load_effective(
			&config_paths,
			Some(Path::new(&workspace_dir)),
			false,
			None,
		)
		.unwrap_or_else(|error| {
			tracing::warn!(error = %error, "config load failed, using defaults");
			crate::config_store::EffectiveConfig {
				config:   aragent_engine::AppConfig::default(),
				layers:   Vec::new(),
				warnings: Vec::new(),
			}
		});
		let app_config = effective.config.clone();
		let shadow_limits = crate::git::shadow_limits_from_config(&app_config);
		let max_turns_per_session = app_config.checkpoints_max_turns_per_session;
		config.apply_app_config(&app_config);
		config.app_config.clone_from(&app_config);
		config
			.live_config
			.write()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone_from(&app_config);
		// The manager is seeded with only the canonical initial
		// workspace from JNI; it is the strict allowlist for every
		// later `session.create`/`session.open` resolution. Do not
		// build an initial bundle here: it would pin a `PiShellAdapter`
		// (and its shell session) in the host fallback fields for the
		// process lifetime and occupy an LRU slot before the first
		// resolve. Every opened session takes its ports from a resolved
		// bundle; the placeholders only satisfy the AppHost constructor.
		let manager = Arc::new(
			WorkspaceManager::new(
				PathBuf::from(&workspace_dir),
				PathBuf::from(&sessions_dir),
				user_context_dir.clone(),
				config.max_output_bytes,
				HOST_MAX_CACHED_WORKSPACES,
			)?
			.with_git_bin(app_config.tools_git_bin.clone().map(PathBuf::from))
			.with_shadow_dir(files_dir.clone())
			.with_shadow_limits(shadow_limits.clone())
			.with_max_turns_per_session(max_turns_per_session)
			.with_cache_dir(cache_dir),
		);
		let workspace: Arc<dyn Workspace> = Arc::new(PlaceholderWorkspace);
		let shell: Arc<dyn Shell> = Arc::new(UnavailableShell);
		let file_search: Arc<dyn FileSearch> = Arc::new(PlaceholderFileSearch);
		// The web/embeddings ports below are built once from the boot
		// config and never rebuilt by `reload_config`
		// (`ApplyScope::Restart`): changing `web.*`/`embeddings.*`
		// takes effect only after a process restart, not from the
		// next session.
		// Web search rides the same loopback gateway as the model router
		// (POST /v1/search, Bearer key) — one configured endpoint, no new
		// credentials. Built from clones before the router consumes them.
		let web_search: Arc<dyn WebSearchPort> = Arc::new(
			GatewayWebSearch::new(router_url.clone(), router_api_key.clone())?
				.with_ddg_fallback(app_config.web_search_fallback_ddg),
		);
		let router_port = crate::web_fetch::router_port_from_url(&router_url);
		// URL fetch has no gateway/credential dependency: it builds its TLS
		// client per hop inside the adapter with SSRF validation.
		let web_fetch: Arc<dyn WebFetchPort> = Arc::new({
			let mut fetcher =
				GatewayWebFetch::new().with_allow_local(app_config.web_fetch_allow_local);
			// The local Go router port must stay unreachable from
			// web_fetch even with web.fetch_allow_local = true.
			if let Some(port) = router_port {
				fetcher = fetcher.with_blocked_loopback_port(port);
			}
			fetcher
		});
		// Memory DB lives in the host-owned agent/config dir (never a guest
		// mount or tool argument); the skills snapshot scans the two
		// contracted roots (workspace ancestors + config dir).
		// One embedding port instance for the whole host: memory recall,
		// hybrid session search, and (via `set_embeddings`) web_fetch
		// reranking all share it. Built once from the boot config.
		let embeddings = embedding_port_from_config(&app_config);
		search_store.set_embeddings(Arc::clone(&embeddings));
		let memory: Arc<dyn MemoryPort> = Arc::new(SqliteMemoryPort::with_embeddings(
			user_context_dir
				.clone()
				.unwrap_or_else(|| PathBuf::from(&sessions_dir)),
			Arc::clone(&embeddings),
		));
		let skills = Arc::new(std::sync::RwLock::new(scan_skills(
			Path::new(&workspace_dir),
			user_context_dir.as_deref(),
		)));
		let router: Arc<dyn ModelGateway> =
			Arc::new(RouterModelGateway::new(RouterConfig::new(router_url, router_api_key)?)?);
		let policy: Arc<dyn Policy> = Arc::new(BashAwarePolicy::from_app_config(&app_config));
		let approval = ApprovalQueue::new(sink.clone());
		let approval_port: Arc<dyn ApprovalPort> = approval.clone();
		let ask = AskQueue::new(sink.clone());
		let ask_port: Arc<dyn AskPort> = ask.clone();
		let host = AppHost::new_with_extra(
			store,
			router,
			workspace,
			shell,
			file_search,
			policy,
			approval_port,
			ask_port,
			web_search,
			web_fetch,
			sink.clone(),
			config,
		);
		// Lazy git fallback for inactive-rewind peek misses: rooted at
		// the seeded workspace without pinning a bundle or shell.
		let fallback_git_root =
			std::fs::canonicalize(&workspace_dir).unwrap_or_else(|_| PathBuf::from(&workspace_dir));
		let hooks_loader: Arc<dyn aragent_engine::ProjectHooksLoader> =
			Arc::new(crate::hooks::LocalProjectHooksLoader::new(&config_root));
		host.set_hooks_loader(hooks_loader);
		host.set_git(Some(Arc::new(
			AndroidGitPort::new_with_git_bin(
				fallback_git_root,
				app_config.tools_git_bin.clone().map(PathBuf::from),
			)
			.with_shadow_dir(files_dir)
			.with_shadow_limits(shadow_limits)
			.with_max_turns_per_session(max_turns_per_session),
		)));
		host.set_session_search(Some(search_store));
		host.set_memory(memory);
		host.set_embeddings(embeddings);
		host.set_skills(skills);
		host.set_workspace_resolver(Some(manager));
		// The workspace manager allows only the seeded workspace (the
		// host has a single workspace root), so the host-global port can
		// safely bind the optional project `.mcp.json`; `mcp.refresh`
		// re-reads it without a restart.
		match crate::mcp_adapter::AndroidMcpPort::load(
			&config_paths.global,
			&config_root,
			Some(Path::new(&workspace_dir)),
		) {
			Ok(port) => {
				let port = if let Some(port_number) = router_port {
					port.block_port(port_number)
				} else {
					port
				};
				host.set_mcp(Some(Arc::new(port) as Arc<dyn aragent_engine::McpPort>));
			},
			Err(error) => {
				tracing::warn!(error = %error, "mcp host load failed; MCP disabled");
				host.set_mcp(None);
			},
		}
		let runtime = tokio::runtime::Builder::new_multi_thread()
			.worker_threads(HOST_WORKER_THREADS)
			.max_blocking_threads(HOST_MAX_BLOCKING_THREADS)
			.enable_all()
			.thread_name("aragent-engine")
			.build()
			.map_err(|error| ApiError::internal(format!("runtime initialization failed: {error}")))?;
		Ok(Self {
			runtime,
			host,
			approval,
			ask,
			events: Mutex::new(EventDrain {
				queue,
				pending: None,
				cap_parcel_bytes: MAX_EVENT_BATCH_PARCEL_BYTES,
				overflow: overflow.clone(),
				overflow_pending: None,
			}),
			staging_dir,
			config_paths,
			config_root,
			workspace_dir,
		})
	}

	/// Host-owned config RPCs: `config.get` (effective + provenance
	/// + warnings + meta hints), `config.patch` (sparse field
	/// update → reload report), `config.set_raw` (editor text,
	/// parsed before any file write).
	fn handle_config_rpc(
		&self,
		method: &str,
		params: serde_json::Value,
	) -> aragent_engine::Result<serde_json::Value> {
		use aragent_engine::{ApiError, ErrorCode};
		let effective_now = || {
			crate::config_store::load_effective(
				&self.config_paths,
				Some(Path::new(&self.workspace_dir)),
				false,
				None,
			)
			.map_err(|error| ApiError::invalid_request(error))
		};
		match method {
			"config.get" => {
				let effective = effective_now()?;
				let meta: Vec<serde_json::Value> = aragent_engine::config_meta::CONFIG_META
					.iter()
					.map(|meta| {
						serde_json::json!({
							"key": meta.key,
							"section": meta.section,
							"scope": format!("{:?}", meta.scope),
							"project_policy": format!("{:?}", meta.project_policy),
							"what": meta.hint_what,
							"recommendation": meta.hint_recommendation,
						})
					})
					.collect();
				let provenance: Vec<serde_json::Value> = effective
					.layers
					.iter()
					.map(|layer| {
						serde_json::json!({
							"source": layer.provenance.label(),
							"keys": layer.keys,
						})
					})
					.collect();
				Ok(serde_json::json!({
					"config": crate::config_store::effective_to_json(&effective.config),
					"provenance": provenance,
					"warnings": effective.warnings,
					"meta": meta,
				}))
			},
			"config.patch" => {
				let text = params
					.get("toml")
					.and_then(serde_json::Value::as_str)
					.ok_or_else(|| ApiError::invalid_request("config.patch requires {toml}"))?;
				let parsed = aragent_engine::parse_config_text(text)
					.map_err(|error| ApiError::invalid_request(error.to_string()))?;
				if let Some(failure) = &parsed.permissions_failure {
					return Err(ApiError::invalid_request(format!(
						"config.patch rejected (fail-closed): {}",
						failure.message
					)));
				}
				let current = self.host.app_config();
				let report =
					crate::config_store::patch_global_file(&self.config_paths, &parsed.patch, &current)
						.map_err(ApiError::invalid_request)?;
				let effective = effective_now()?;
				self.host.reload_config(effective.config.clone());
				Ok(serde_json::json!({
					"report": report,
					"warnings": parsed.warnings,
					"config": crate::config_store::effective_to_json(&effective.config),
				}))
			},
			"config.set_raw" => {
				let text = params
					.get("text")
					.and_then(serde_json::Value::as_str)
					.ok_or_else(|| ApiError::invalid_request("config.set_raw requires {text}"))?;
				crate::config_store::set_raw_global(&self.config_paths, text)
					.map_err(ApiError::invalid_request)?;
				// Re-read with the host's real workspace context (same
				// as construction/config.get): a global-only load here
				// would drop the project layer and its AddOnly unions
				// from the reloaded config.
				let effective = effective_now()?;
				self.host.reload_config(effective.config.clone());
				Ok(serde_json::json!({
					"config": crate::config_store::effective_to_json(&effective.config),
					"warnings": effective.warnings,
					"permissions_failure": serde_json::Value::Null,
				}))
			},
			_ => Err(ApiError::invalid_request(format!("unknown config method {method}"))),
		}
	}

	/// Executes one protocol command frame and returns one response frame.
	pub fn request(&self, raw: &str) -> String {
		let (id, method, mut params) = match parse_command(raw) {
			Ok(command) => (command.id, command.method, command.params),
			Err((id, error)) => {
				let id = if id.is_empty() {
					parse_id_only(raw)
				} else {
					id
				};
				return encode_error(&id, error);
			},
		};
		// Config RPCs are host-owned (file store + reload), handled
		// before the engine dispatch.
		if matches!(method.as_str(), "config.get" | "config.patch" | "config.set_raw") {
			let result = self.handle_config_rpc(&method, params);
			return cap_request_response(&id, encode_response(&id, result));
		}
		// Staged attachments materialize host-side before the engine
		// validates/journals (their bytes never cross a Binder parcel);
		// staging files are deleted once the prompt is accepted.
		let mut staged_files: Vec<String> = Vec::new();
		if method == "turn.prompt" {
			match materialize_staged_attachments(&self.staging_dir, &mut params) {
				Ok(files) => staged_files = files,
				Err(message) => {
					return encode_error(&id, ApiError::invalid_request(message));
				},
			}
		}
		let result = self.runtime.block_on(self.host.execute(&method, params));
		if result.is_ok() {
			for name in &staged_files {
				let _ = std::fs::remove_file(self.staging_dir.join(name));
			}
		}
		// Oversized replies become structured TooLarge errors.
		cap_request_response(&id, encode_response(&id, result))
	}

	/// Returns the next capped batch of queued events (see
	/// [`MAX_EVENT_BATCH_PARCEL_BYTES`]) in emission order. `has_more` is true
	/// whenever the channel still holds events after this batch.
	///
	/// If producers dropped events on a full channel since the last
	/// drain, one ephemeral `bridge.overflow` marker (carrying the
	/// dropped count and the durable subset count, no `seq`) is
	/// delivered: at the head of the batch when the burst dropped
	/// durable/control events (immediate resync), otherwise at
	/// the end of the drain that empties the queue. The consumer must
	/// treat it as resync: reload the authoritative session snapshot
	/// instead of trusting the live tail.
	///
	/// Residual risk: none from oversized singles — admission refuses
	/// events over [`MAX_EVENT_PARCEL_BYTES`] (384 KiB parcel cost),
	/// counted as overflow drops recovered by snapshot resync, so
	/// every queued event fits the 512 KiB batch cap alone and no
	/// drain batch can trip `TransactionTooLarge` from a single event.
	/// The drain's returned-alone branch is unreachable in production
	/// via `try_push` and retained only as a defensive fallback.
	#[must_use]
	pub fn events(&self) -> EventBatch {
		let mut drain = self
			.events
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		drain.drain_batch()
	}

	pub fn set_foreground(&self, active: bool) {
		self.approval.set_foreground(active);
		self.ask.set_foreground(active);
	}

	pub fn shutdown(&self) {
		// Close the shared queue first so queued events are discarded
		// and later emits drop silently. Producers never block
		// (`try_push` in `ChannelSink`), so shutdown cannot hang on a
		// full queue even if the client stopped draining. Events
		// after this point are moot.
		{
			let drain = self
				.events
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			drain.queue.close();
		}
		self.runtime.block_on(self.host.shutdown());
	}
}
