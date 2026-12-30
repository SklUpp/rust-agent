//! `ApprovalPort` adapter: approval queue over the shared
//! [`PendingGate`] (prompts emitted outside the pending lock,
//! background transitions keep entries queued per Q3).
use std::{
	collections::HashMap,
	sync::{
		Arc, Mutex, MutexGuard,
		atomic::{AtomicBool, Ordering},
	},
};

use aragent_engine::{
	AgentEvent, ApiError, ApprovalDecision, ApprovalPort, ApprovalPrompt, CancelSignal, ErrorCode,
	EventSink, PendingApproval, Result, now_ms, unique_id, wait_cancelled,
};
use async_trait::async_trait;
use tokio::sync::oneshot;

const MAX_PENDING_APPROVALS: usize = 4;

/// How a registered gate wait finished: answered by `respond`, closed
/// without an answer (sender dropped, e.g. gate shutdown), or
/// cancelled by the caller's signal (turn cancel / timeout).
pub(crate) enum GateWait<T> {
	Answered(T),
	Closed,
	Cancelled,
}

/// Shared pending-request gate behind `ApprovalQueue` and `AskQueue`:
/// at most `max_pending` entries. Requests registered or already
/// pending while backgrounded (`onStop()`) stay queued with no
/// automatic decision (Q3) — never auto-approved, never
/// auto-denied; they reset only when the caller's wait observes its
/// cancel signal (turn cancel / timeout) or the sender is dropped
/// (shutdown). The prompt event is emitted on registration when
/// foreground, or held in the entry and emitted when foreground
/// returns (`set_foreground(true)`), so the UI can answer then.
/// Explicit `respond` answers a pending entry in either state.
///
/// Emit ordering: registration decides emit-vs-queue under a single
/// lock acquisition, drops the lock, and only then emits — never
/// while holding `pending`, never across an await. If `respond`
/// removed the entry in between, the already-delivered answer
/// stands and the emission is a stale queued prompt — the same
/// class as a prompt already sitting in the drain queue when
/// backgrounding happens. `respond` stays authoritative for such
/// stale prompts (NotFound once answered).
pub(crate) struct PendingEntry<T> {
	sender: oneshot::Sender<T>,
	/// Latest prompt for this pending entry, retained after emission
	/// so a foreground transition can re-emit it (the UI drops
	/// approval/ask state while backgrounded).
	prompt: Option<AgentEvent>,
}

pub(crate) struct PendingGate<T> {
	pending:     Mutex<HashMap<String, PendingEntry<T>>>,
	foreground:  AtomicBool,
	max_pending: usize,
	sink:        Arc<dyn EventSink>,
}

impl<T> PendingGate<T> {
	pub(crate) fn new(sink: Arc<dyn EventSink>, max_pending: usize) -> Arc<Self> {
		Arc::new(Self {
			pending: Mutex::new(HashMap::new()),
			foreground: AtomicBool::new(false),
			max_pending,
			sink,
		})
	}

	fn lock_pending(&self) -> MutexGuard<'_, HashMap<String, PendingEntry<T>>> {
		self
			.pending
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	/// Registers a pending entry under a single lock acquisition and
	/// emits its prompt outside the lock when foreground. While
	/// backgrounded the entry (and its prompt) stays queued until
	/// foreground returns. Returns `None` only when full.
	pub(crate) fn register(
		&self,
		id_prefix: &str,
		make_event: impl FnOnce(String) -> AgentEvent,
	) -> Option<(String, oneshot::Receiver<T>)> {
		let request_id = unique_id(id_prefix);
		let (sender, receiver) = oneshot::channel();
		let event = make_event(request_id.clone());
		let emit_now = {
			let mut pending = self.lock_pending();
			if pending.len() >= self.max_pending {
				return None;
			}
			// Foreground read and insert are atomic w.r.t.
			// `set_foreground`: either the entry lands before a
			// foreground transition re-emits queued prompts, or
			// after (emitted below). The clone stays in the entry
			// so foreground transitions can re-emit it.
			let foreground = self.foreground.load(Ordering::SeqCst);
			pending.insert(request_id.clone(), PendingEntry { sender, prompt: Some(event.clone()) });
			foreground
		};
		if emit_now {
			self.sink.emit(event);
		}
		Some((request_id, receiver))
	}

	/// Awaits the registered entry (or cancellation), then drops it.
	pub(crate) async fn wait(
		&self,
		request_id: &str,
		receiver: oneshot::Receiver<T>,
		cancel: CancelSignal,
	) -> GateWait<T> {
		let mut receiver = receiver;
		let mut cancel = cancel;
		let outcome = tokio::select! {
			result = &mut receiver => match result {
				Ok(value) => GateWait::Answered(value),
				Err(_) => GateWait::Closed,
			},
			_ = wait_cancelled(&mut cancel) => GateWait::Cancelled,
		};
		self.remove_pending(request_id);
		outcome
	}

	/// Answers a pending entry in either foreground state (Q3: an
	/// explicit UI response is authoritative even while the app is
	/// backgrounded); a missing entry fails NotFound.
	pub(crate) fn respond(
		&self,
		request_id: &str,
		value: impl FnOnce() -> T,
		not_found_message: &'static str,
	) -> Result<()> {
		let sender = {
			let mut pending = self.lock_pending();
			pending.remove(request_id).map(|entry| entry.sender)
		};
		let Some(sender) = sender else {
			return Err(ApiError::new(ErrorCode::NotFound, not_found_message));
		};
		let _ = sender.send(value());
		Ok(())
	}

	/// Records foreground state without deciding queued entries
	/// (Q3). On a foreground return transition, retained prompts for
	/// all still-pending entries are cloned under the lock and
	/// emitted outside it so the UI can re-display prompts cleared
	/// while backgrounded.
	pub(crate) fn set_foreground(&self, active: bool) {
		let prompts: Vec<AgentEvent> = {
			let pending = self.lock_pending();
			let was_foreground = self.foreground.swap(active, Ordering::SeqCst);
			if active && !was_foreground {
				pending
					.values()
					.filter_map(|entry| entry.prompt.clone())
					.collect()
			} else {
				Vec::new()
			}
		};
		for prompt in prompts {
			self.sink.emit(prompt);
		}
	}

	fn remove_pending(&self, request_id: &str) {
		let _ = self.lock_pending().remove(request_id);
	}

	/// Retained prompts of every pending entry (entry order is
	/// unspecified; callers that expose them sort by request id).
	pub(crate) fn pending_prompts(&self) -> Vec<AgentEvent> {
		self
			.lock_pending()
			.values()
			.filter_map(|entry| entry.prompt.clone())
			.collect()
	}

	#[cfg(test)]
	pub(crate) fn pending_ids(&self) -> Vec<String> {
		self.lock_pending().keys().cloned().collect()
	}

	#[cfg(test)]
	pub(crate) fn insert_test_sender(&self, request_id: String, sender: oneshot::Sender<T>) {
		self
			.lock_pending()
			.insert(request_id, PendingEntry { sender, prompt: None });
	}
}

pub struct ApprovalQueue {
	gate: Arc<PendingGate<ApprovalDecision>>,
}

impl ApprovalQueue {
	#[must_use]
	pub fn new(sink: Arc<dyn EventSink>) -> Arc<Self> {
		Arc::new(Self { gate: PendingGate::new(sink, MAX_PENDING_APPROVALS) })
	}
}

#[async_trait]
impl ApprovalPort for ApprovalQueue {
	async fn request(&self, prompt: ApprovalPrompt, cancel: CancelSignal) -> ApprovalDecision {
		let Some((request_id, receiver)) =
			self
				.gate
				.register("appr", |request_id| AgentEvent::ApprovalRequested {
					request_id,
					session_id: prompt.session_id,
					call_id: prompt.call_id,
					tool: prompt.tool,
					summary: prompt.summary,
					arguments: prompt.arguments,
					always_patterns: prompt.always_patterns,
					origin: prompt.origin,
					tier: prompt.tier,
					ts: Some(now_ms()),
				})
		else {
			return ApprovalDecision::Deny;
		};
		match self.gate.wait(&request_id, receiver, cancel).await {
			GateWait::Answered(decision) => decision,
			GateWait::Closed => ApprovalDecision::Deny,
			GateWait::Cancelled => ApprovalDecision::Cancelled,
		}
	}

	fn respond(&self, request_id: &str, decision: ApprovalDecision) -> Result<()> {
		self
			.gate
			.respond(request_id, || decision, "approval request not found")
	}

	fn set_foreground(&self, active: bool) {
		self.gate.set_foreground(active);
	}

	fn pending_approvals(&self) -> Vec<PendingApproval> {
		self
			.gate
			.pending_prompts()
			.into_iter()
			.filter_map(|event| match event {
				AgentEvent::ApprovalRequested {
					request_id,
					session_id,
					call_id,
					tool,
					summary,
					arguments,
					always_patterns,
					origin,
					tier,
					..
				} => Some(PendingApproval {
					request_id,
					prompt: ApprovalPrompt {
						session_id,
						call_id,
						tool,
						summary,
						arguments,
						always_patterns,
						origin,
						tier,
					},
				}),
				_ => None,
			})
			.collect()
	}
}

#[cfg(test)]
mod tests {
	use std::time::Duration;

	use super::*;

	struct NoopSink;

	impl EventSink for NoopSink {
		fn emit(&self, _event: AgentEvent) {}
	}

	fn prompt() -> ApprovalPrompt {
		ApprovalPrompt {
			session_id:      "s".to_string(),
			call_id:         "c".to_string(),
			tool:            "write".to_string(),
			summary:         "write a".to_string(),
			arguments:       serde_json::json!({"path": "a"}),
			always_patterns: Vec::new(),
			origin:          None,
			tier:            aragent_engine::ApprovalTier::Routine,
		}
	}

	#[tokio::test]
	async fn background_request_queues_until_foreground_then_can_allow() {
		let sink = Arc::new(RecordingSink::default());
		let queue = ApprovalQueue::new(sink.clone());
		queue.set_foreground(false);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let queue_clone = queue.clone();
		let handle = tokio::spawn(async move { queue_clone.request(prompt(), rx).await });
		tokio::time::sleep(Duration::from_millis(20)).await;
		// Q3: queued with no automatic decision and no prompt yet.
		assert_eq!(queue.gate.pending_ids().len(), 1);
		assert!(sink.events.lock().expect("events").is_empty());
		queue.set_foreground(true);
		tokio::time::sleep(Duration::from_millis(20)).await;
		assert_eq!(sink.events.lock().expect("events").len(), 1);
		let pending_id = queue
			.gate
			.pending_ids()
			.into_iter()
			.next()
			.expect("pending request");
		queue
			.respond(&pending_id, ApprovalDecision::Allow)
			.expect("respond");
		assert_eq!(handle.await.expect("join"), ApprovalDecision::Allow);
	}

	#[tokio::test]
	async fn foreground_return_reemits_still_pending_prompt_once_per_transition() {
		let sink = Arc::new(RecordingSink::default());
		let queue = ApprovalQueue::new(sink.clone());
		queue.set_foreground(true);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let queue_clone = queue.clone();
		let handle = tokio::spawn(async move { queue_clone.request(prompt(), rx).await });
		for _ in 0..100 {
			if !sink.events.lock().expect("events").is_empty() && !queue.gate.pending_ids().is_empty()
			{
				break;
			}
			tokio::time::sleep(Duration::from_millis(1)).await;
		}
		assert_eq!(sink.events.lock().expect("events").len(), 1);
		queue.set_foreground(false);
		queue.set_foreground(true);
		assert_eq!(sink.events.lock().expect("events").len(), 2);
		queue.set_foreground(true);
		assert_eq!(sink.events.lock().expect("events").len(), 2);
		let pending_id = queue
			.gate
			.pending_ids()
			.into_iter()
			.next()
			.expect("pending request");
		queue
			.respond(&pending_id, ApprovalDecision::Allow)
			.expect("respond");
		assert_eq!(handle.await.expect("join"), ApprovalDecision::Allow);
	}

	#[tokio::test]
	async fn background_transition_keeps_pending() {
		let queue = ApprovalQueue::new(Arc::new(NoopSink));
		queue.set_foreground(true);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let queue_clone = queue.clone();
		let handle = tokio::spawn(async move { queue_clone.request(prompt(), rx).await });
		tokio::time::sleep(Duration::from_millis(20)).await;
		queue.set_foreground(false);
		// Q3: pending survives backgrounding; explicit respond answers.
		let pending_id = queue
			.gate
			.pending_ids()
			.into_iter()
			.next()
			.expect("pending request");
		queue
			.respond(&pending_id, ApprovalDecision::Allow)
			.expect("respond in background");
		assert_eq!(handle.await.expect("join"), ApprovalDecision::Allow);
	}

	#[derive(Default)]
	struct RecordingSink {
		events: Mutex<Vec<AgentEvent>>,
	}

	impl EventSink for RecordingSink {
		fn emit(&self, event: AgentEvent) {
			self.events.lock().expect("events").push(event);
		}
	}

	#[tokio::test]
	async fn respond_in_background_answers_queued_entry() {
		let queue = ApprovalQueue::new(Arc::new(NoopSink));
		queue.set_foreground(false);
		let (tx, rx) = tokio::sync::oneshot::channel();
		queue.gate.insert_test_sender("pending-id".to_string(), tx);
		queue
			.respond("pending-id", ApprovalDecision::Allow)
			.expect("background respond");
		assert_eq!(rx.await.expect("decision"), ApprovalDecision::Allow);
		assert!(queue.gate.pending_ids().is_empty());
	}

	#[tokio::test]
	async fn pending_approvals_snapshot_and_second_respond_is_not_found() {
		let queue = ApprovalQueue::new(Arc::new(NoopSink));
		queue.set_foreground(false);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let queue_clone = queue.clone();
		let handle = tokio::spawn(async move { queue_clone.request(prompt(), rx).await });
		for _ in 0..100 {
			if !queue.pending_approvals().is_empty() {
				break;
			}
			tokio::time::sleep(Duration::from_millis(1)).await;
		}
		let pending = queue.pending_approvals();
		assert_eq!(pending.len(), 1, "queued approval is visible to snapshots");
		assert_eq!(pending[0].prompt.session_id, "s");
		assert_eq!(pending[0].prompt.call_id, "c");
		assert_eq!(pending[0].prompt.tool, "write");
		let request_id = pending[0].request_id.clone();
		assert!(!request_id.is_empty());

		queue
			.respond(&request_id, ApprovalDecision::Allow)
			.expect("first respond answers");
		assert!(queue.pending_approvals().is_empty());
		let error = queue
			.respond(&request_id, ApprovalDecision::Deny)
			.expect_err("second respond must not double-answer");
		assert_eq!(error.code, ErrorCode::NotFound);
		assert_eq!(handle.await.expect("join"), ApprovalDecision::Allow);
	}

	/// Sink whose `emit` blocks until released, simulating a producer
	/// stalled inside `emit` (the pre-fix deadlock shape). The 5s
	/// condvar timeout is only a safety valve so a broken gate fails
	/// the test instead of hanging CI forever.
	struct BlockingSink {
		state:    Mutex<BlockingState>,
		released: std::sync::Condvar,
	}

	#[derive(Default)]
	struct BlockingState {
		entered:     bool,
		released:    bool,
		request_ids: Vec<String>,
	}

	impl BlockingSink {
		fn new() -> Arc<Self> {
			Arc::new(Self {
				state:    Mutex::new(BlockingState::default()),
				released: std::sync::Condvar::new(),
			})
		}

		fn wait_entered(&self) -> String {
			for _ in 0..2000 {
				{
					let state = self.state.lock().expect("sink state");
					if state.entered {
						return state.request_ids[0].clone();
					}
				}
				std::thread::sleep(Duration::from_millis(1));
			}
			panic!("emit never entered");
		}

		fn release(&self) {
			self.state.lock().expect("sink state").released = true;
			self.released.notify_all();
		}
	}

	impl EventSink for BlockingSink {
		fn emit(&self, event: AgentEvent) {
			let request_id = match event {
				AgentEvent::ApprovalRequested { request_id, .. } => request_id,
				_ => String::new(),
			};
			let mut state = self.state.lock().expect("sink state");
			state.entered = true;
			if !request_id.is_empty() {
				state.request_ids.push(request_id);
			}
			self.released.notify_all();
			while !state.released {
				let (guard, timeout) = self
					.released
					.wait_timeout(state, Duration::from_secs(5))
					.expect("condvar");
				state = guard;
				if timeout.timed_out() {
					break;
				}
			}
		}
	}

	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn respond_completes_while_emit_is_blocked() {
		let sink = BlockingSink::new();
		let queue = ApprovalQueue::new(sink.clone());
		queue.set_foreground(true);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let queue_clone = queue.clone();
		let handle = tokio::spawn(async move { queue_clone.request(prompt(), rx).await });
		let request_id = sink.wait_entered();
		let (done_tx, done_rx) = std::sync::mpsc::channel();
		let responder = queue.clone();
		std::thread::spawn(move || {
			let _ = done_tx.send(
				responder
					.respond(&request_id, ApprovalDecision::Allow)
					.is_ok(),
			);
		});
		assert_eq!(
			done_rx.recv_timeout(Duration::from_secs(2)),
			Ok(true),
			"respond must not wait for the blocked emit"
		);
		sink.release();
		assert_eq!(handle.await.expect("join"), ApprovalDecision::Allow);
	}

	#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
	async fn background_transition_keeps_pending_while_emit_is_blocked() {
		let sink = BlockingSink::new();
		let queue = ApprovalQueue::new(sink.clone());
		queue.set_foreground(true);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let queue_clone = queue.clone();
		let handle = tokio::spawn(async move { queue_clone.request(prompt(), rx).await });
		let request_id = sink.wait_entered();
		let (done_tx, done_rx) = std::sync::mpsc::channel();
		let backgrounding = queue.clone();
		std::thread::spawn(move || {
			backgrounding.set_foreground(false);
			let _ = done_tx.send(());
		});
		assert_eq!(
			done_rx.recv_timeout(Duration::from_secs(2)),
			Ok(()),
			"set_foreground must not wait for the blocked emit"
		);
		sink.release();
		// Q3: the blocked-emit request survived backgrounding.
		queue
			.respond(&request_id, ApprovalDecision::Allow)
			.expect("respond after background");
		assert_eq!(handle.await.expect("join"), ApprovalDecision::Allow);
	}
}
