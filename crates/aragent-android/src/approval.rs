use std::{
	collections::HashMap,
	sync::{
		Arc, Mutex,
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

struct ApprovalInner {
	pending: Mutex<HashMap<String, oneshot::Sender<bool>>>,
	foreground: AtomicBool,
}

pub struct ApprovalQueue {
	inner: ApprovalInner,
	sink: Arc<dyn EventSink>,
}

impl ApprovalQueue {
	#[must_use]
	pub fn new(sink: Arc<dyn EventSink>) -> Arc<Self> {
		Arc::new(Self {
			inner: ApprovalInner {
				pending: Mutex::new(HashMap::new()),
				foreground: AtomicBool::new(false),
			},
			sink,
		})
	}

	fn remove_pending(&self, request_id: &str) {
		let _ = self
			.inner
			.pending
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.remove(request_id);
	}
}

#[async_trait]
impl ApprovalPort for ApprovalQueue {
	async fn request(&self, prompt: ApprovalPrompt, cancel: CancelSignal) -> ApprovalDecision {
		let request_id = unique_id("appr");
		let (sender, mut receiver) = oneshot::channel();
		{
			let mut pending = self
				.inner
				.pending
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			if !self.inner.foreground.load(Ordering::SeqCst) || pending.len() >= MAX_PENDING_APPROVALS
			{
				return ApprovalDecision::Deny;
			}
			pending.insert(request_id.clone(), sender);
			// Emit while holding the pending lock so `set_foreground(false)` or
			// `respond` cannot remove/deny this entry before its prompt is emitted.
			// EventSink implementations are synchronous and non-blocking (channel send).
			self.sink.emit(AgentEvent::ApprovalRequested {
				request_id: request_id.clone(),
				session_id: prompt.session_id,
				call_id: prompt.call_id,
				tool: prompt.tool,
				summary: prompt.summary,
				arguments: prompt.arguments,
				ts: Some(now_ms()),
			});
		}
		let mut cancel = cancel;
		let decision = tokio::select! {
			result = &mut receiver => match result {
				Ok(true) => ApprovalDecision::Allow,
				Ok(false) | Err(_) => ApprovalDecision::Deny,
			},
			_ = wait_cancelled(&mut cancel) => ApprovalDecision::Cancelled,
		};
		self.remove_pending(&request_id);
		decision
	}

	fn respond(&self, request_id: &str, allow: bool) -> Result<()> {
		let (sender, foreground) = {
			let mut pending = self
				.inner
				.pending
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			let foreground = self.inner.foreground.load(Ordering::SeqCst);
			(pending.remove(request_id), foreground)
		};
		if !foreground {
			if let Some(sender) = sender {
				let _ = sender.send(false);
			}
			return Err(ApiError::new(ErrorCode::Denied, "approval is unavailable in background"));
		}
		let Some(sender) = sender else {
			return Err(ApiError::new(ErrorCode::NotFound, "approval request not found"));
		};
		let _ = sender.send(allow);
		Ok(())
	}

	fn set_foreground(&self, active: bool) {
		let drained = {
			let mut pending = self
				.inner
				.pending
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			self.inner.foreground.store(active, Ordering::SeqCst);
			if active {
				HashMap::new()
			} else {
				std::mem::take(&mut *pending)
			}
		};
		for (_id, sender) in drained {
			let _ = sender.send(false);
		}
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
		let pending_id = {
			let pending = queue.inner.pending.lock().expect("pending");
			pending.keys().next().cloned().expect("pending request")
		};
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
		queue
			.inner
			.pending
			.lock()
			.expect("pending")
			.insert("pending-id".to_string(), tx);
		let error = queue
			.respond("pending-id", true)
			.expect_err("background denied");
		assert_eq!(error.code, ErrorCode::Denied);
		assert!(!rx.await.expect("decision"));
		assert!(queue.inner.pending.lock().expect("pending").is_empty());
	}
}
