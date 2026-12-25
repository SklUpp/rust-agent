//! `ApprovalPort` adapter: foreground fail-closed approval queue.
//!
//! The pending-request mechanics live in [`PendingGate`], shared with
//! `ask.rs`; this file keeps only the approval-specific mapping.

use std::{
	collections::HashMap,
	sync::{
		Arc, Mutex, MutexGuard,
		atomic::{AtomicBool, Ordering},
	},
};

use aragent_engine::{
	AgentEvent, ApiError, ApprovalDecision, ApprovalPort, ApprovalPrompt, CancelSignal, ErrorCode,
	EventSink, Result, now_ms, unique_id, wait_cancelled,
};
use async_trait::async_trait;
use tokio::sync::oneshot;

const MAX_PENDING_APPROVALS: usize = 4;

/// How a registered gate wait finished: answered by `respond` (or the
/// background drain), closed without an answer (sender dropped), or
/// cancelled by the caller's signal.
pub(crate) enum GateWait<T> {
	Answered(T),
	Closed,
	Cancelled,
}

/// Shared pending-request gate behind `ApprovalQueue` and `AskQueue`:
/// at most `max_pending` entries, fail-closed while backgrounded, prompt
/// emitted via the sink, background transition answers every entry with
/// the caller's background value.
///
/// Emit ordering: registration inserts the entry under the lock, drops
/// the lock, re-checks (still pending and foreground) under the lock,
/// and only then emits — never while holding `pending`. If `respond`
/// or the background drain removed the entry in between, the prompt is
/// suppressed and the already-delivered answer stands, so a prompt can
/// never resurrect a completed request. Residual window: state can
/// still change between the re-check and the emit call itself;
/// `emit` is non-blocking (`ChannelSink::try_send`), so the window is
/// a few instructions, and a prompt racing that instant stays a stale
/// queued prompt — the same class as a prompt already sitting in the
/// drain queue when backgrounding denies it. `respond` stays
/// authoritative for such stale prompts (NotFound/Denied).
pub(crate) struct PendingGate<T> {
	pending: Mutex<HashMap<String, oneshot::Sender<T>>>,
	foreground: AtomicBool,
	max_pending: usize,
	sink: Arc<dyn EventSink>,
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

	fn lock_pending(&self) -> MutexGuard<'_, HashMap<String, oneshot::Sender<T>>> {
		self.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	/// Registers a pending entry and emits its prompt outside the lock.
	/// Returns `None` (fail-closed, no emit) when backgrounded or full.
	pub(crate) fn register(
		&self,
		id_prefix: &str,
		make_event: impl FnOnce(String) -> AgentEvent,
	) -> Option<(String, oneshot::Receiver<T>)> {
		let request_id = unique_id(id_prefix);
		let (sender, receiver) = oneshot::channel();
		{
			let mut pending = self.lock_pending();
			if !self.foreground.load(Ordering::SeqCst) || pending.len() >= self.max_pending {
				return None;
			}
			pending.insert(request_id.clone(), sender);
		}
		let still_pending = {
			let pending = self.lock_pending();
			self.foreground.load(Ordering::SeqCst) && pending.contains_key(&request_id)
		};
		if !still_pending {
			self.remove_pending(&request_id);
			return Some((request_id, receiver));
		}
		self.sink.emit(make_event(request_id.clone()));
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

	/// Answers a pending entry. In background the entry (if any) is
	/// answered with `background_value` and the call fails Denied;
	/// a missing entry fails NotFound.
	pub(crate) fn respond(
		&self,
		request_id: &str,
		foreground_value: impl FnOnce() -> T,
		background_value: T,
		background_message: &'static str,
		not_found_message: &'static str,
	) -> Result<()> {
		let (sender, foreground) = {
			let mut pending = self.lock_pending();
			let foreground = self.foreground.load(Ordering::SeqCst);
			(pending.remove(request_id), foreground)
		};
		if !foreground {
			if let Some(sender) = sender {
				let _ = sender.send(background_value);
			}
			return Err(ApiError::new(ErrorCode::Denied, background_message));
		}
		let Some(sender) = sender else {
			return Err(ApiError::new(ErrorCode::NotFound, not_found_message));
		};
		let _ = sender.send(foreground_value());
		Ok(())
	}

	pub(crate) fn set_foreground(&self, active: bool, mut background_value: impl FnMut() -> T) {
		let drained = {
			let mut pending = self.lock_pending();
			self.foreground.store(active, Ordering::SeqCst);
			if active {
				HashMap::new()
			} else {
				std::mem::take(&mut *pending)
			}
		};
		for (_id, sender) in drained {
			let _ = sender.send(background_value());
		}
	}

	fn remove_pending(&self, request_id: &str) {
		let _ = self.lock_pending().remove(request_id);
	}

	#[cfg(test)]
	pub(crate) fn pending_ids(&self) -> Vec<String> {
		self.lock_pending().keys().cloned().collect()
	}

	#[cfg(test)]
	pub(crate) fn insert_test_sender(&self, request_id: String, sender: oneshot::Sender<T>) {
		self.lock_pending().insert(request_id, sender);
	}
}

pub struct ApprovalQueue {
	gate: Arc<PendingGate<bool>>,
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
		let Some((request_id, receiver)) = self.gate.register("appr", |request_id| {
			AgentEvent::ApprovalRequested {
				request_id,
				session_id: prompt.session_id,
				call_id: prompt.call_id,
				tool: prompt.tool,
				summary: prompt.summary,
				arguments: prompt.arguments,
				ts: Some(now_ms()),
			}
		}) else {
			return ApprovalDecision::Deny;
		};
		match self.gate.wait(&request_id, receiver, cancel).await {
			GateWait::Answered(true) => ApprovalDecision::Allow,
			GateWait::Answered(false) | GateWait::Closed => ApprovalDecision::Deny,
			GateWait::Cancelled => ApprovalDecision::Cancelled,
		}
	}

	fn respond(&self, request_id: &str, allow: bool) -> Result<()> {
		self.gate.respond(
			request_id,
			|| allow,
			false,
			"approval is unavailable in background",
			"approval request not found",
		)
	}

	fn set_foreground(&self, active: bool) {
		self.gate.set_foreground(active, || false);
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
			session_id: "s".to_string(),
			call_id: "c".to_string(),
			tool: "write".to_string(),
			summary: "write a".to_string(),
			arguments: serde_json::json!({"path": "a"}),
		}
	}

	#[tokio::test]
	async fn background_is_fail_closed_and_foreground_can_allow() {
		let queue = ApprovalQueue::new(Arc::new(NoopSink));
		queue.set_foreground(false);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		assert_eq!(queue.request(prompt(), rx).await, ApprovalDecision::Deny);

		queue.set_foreground(true);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let queue_clone = queue.clone();
		let handle = tokio::spawn(async move { queue_clone.request(prompt(), rx).await });
		tokio::time::sleep(Duration::from_millis(20)).await;
		let pending_id =
			queue.gate.pending_ids().into_iter().next().expect("pending request");
		queue.respond(&pending_id, true).expect("respond");
		assert_eq!(handle.await.expect("join"), ApprovalDecision::Allow);
	}

	#[tokio::test]
	async fn background_transition_denies_pending() {
		let queue = ApprovalQueue::new(Arc::new(NoopSink));
		queue.set_foreground(true);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let queue_clone = queue.clone();
		let handle = tokio::spawn(async move { queue_clone.request(prompt(), rx).await });
		tokio::time::sleep(Duration::from_millis(20)).await;
		queue.set_foreground(false);
		assert_eq!(handle.await.expect("join"), ApprovalDecision::Deny);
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
	async fn background_denial_emits_no_prompt_event() {
		let sink = Arc::new(RecordingSink::default());
		let queue = ApprovalQueue::new(sink.clone());
		queue.set_foreground(false);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		assert_eq!(queue.request(prompt(), rx).await, ApprovalDecision::Deny);
		assert!(sink.events.lock().expect("events").is_empty());
	}

	#[tokio::test]
	async fn respond_in_background_cannot_allow() {
		let queue = ApprovalQueue::new(Arc::new(NoopSink));
		queue.set_foreground(false);
		let (tx, rx) = tokio::sync::oneshot::channel();
		queue.gate.insert_test_sender("pending-id".to_string(), tx);
		let error = queue
			.respond("pending-id", true)
			.expect_err("background denied");
		assert_eq!(error.code, ErrorCode::Denied);
		assert!(!rx.await.expect("decision"));
		assert!(queue.gate.pending_ids().is_empty());
	}

	/// Sink whose `emit` blocks until released, simulating a producer
	/// stalled inside `emit` (the pre-fix deadlock shape). The 5s
	/// condvar timeout is only a safety valve so a broken gate fails
	/// the test instead of hanging CI forever.
	struct BlockingSink {
		state: Mutex<BlockingState>,
		released: std::sync::Condvar,
	}

	#[derive(Default)]
	struct BlockingState {
		entered: bool,
		released: bool,
		request_ids: Vec<String>,
	}

	impl BlockingSink {
		fn new() -> Arc<Self> {
			Arc::new(Self {
				state: Mutex::new(BlockingState::default()),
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
				let (guard, timeout) =
					self.released.wait_timeout(state, Duration::from_secs(5)).expect("condvar");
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
			let _ = done_tx.send(responder.respond(&request_id, true).is_ok());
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
	async fn background_transition_completes_while_emit_is_blocked() {
		let sink = BlockingSink::new();
		let queue = ApprovalQueue::new(sink.clone());
		queue.set_foreground(true);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let queue_clone = queue.clone();
		let handle = tokio::spawn(async move { queue_clone.request(prompt(), rx).await });
		let _ = sink.wait_entered();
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
		assert_eq!(handle.await.expect("join"), ApprovalDecision::Deny);
	}
}
