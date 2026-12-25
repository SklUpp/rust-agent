//! `AskPort` adapter: the interactive question queue behind the `ask`
//! tool, modeled on `approval.rs` (foreground fail-closed, emit while
//! holding the pending lock, background transition cancels pending).
//! Exclusive by construction: at most one pending question set, matching
//! OMP TS `concurrency="exclusive"` for the ask tool
//! (~/omp-work/packages/coding-agent/src/tools/ask.ts) and the engine's
//! single-actor sequential execution.

use std::{
	collections::HashMap,
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, Ordering},
	},
};

use aragent_engine::{
	AgentEvent, ApiError, AskAnswer, AskOutcome, AskPort, AskPrompt, CancelSignal, ErrorCode,
	EventSink, Result, now_ms, unique_id, wait_cancelled,
};
use async_trait::async_trait;
use tokio::sync::oneshot;

const MAX_PENDING_ASKS: usize = 1;

struct AskInner {
	pending: Mutex<HashMap<String, oneshot::Sender<AskOutcome>>>,
	foreground: AtomicBool,
}

pub struct AskQueue {
	inner: AskInner,
	sink: Arc<dyn EventSink>,
}

impl AskQueue {
	#[must_use]
	pub fn new(sink: Arc<dyn EventSink>) -> Arc<Self> {
		Arc::new(Self {
			inner: AskInner {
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
impl AskPort for AskQueue {
	async fn ask(&self, prompt: AskPrompt, cancel: CancelSignal) -> AskOutcome {
		let request_id = unique_id("ask");
		let (sender, mut receiver) = oneshot::channel();
		{
			let mut pending = self
				.inner
				.pending
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			if !self.inner.foreground.load(Ordering::SeqCst) || pending.len() >= MAX_PENDING_ASKS {
				return AskOutcome::Cancelled;
			}
			pending.insert(request_id.clone(), sender);
			// Emit while holding the pending lock so `set_foreground(false)`
			// or `respond` cannot remove/cancel this entry before its prompt
			// is emitted (same invariant as approval.rs).
			self.sink.emit(AgentEvent::AskRequested {
				request_id: request_id.clone(),
				session_id: prompt.session_id,
				call_id: prompt.call_id,
				questions: prompt.questions,
				ts: Some(now_ms()),
			});
		}
		let mut cancel = cancel;
		let outcome = tokio::select! {
			result = &mut receiver => result.unwrap_or(AskOutcome::Cancelled),
			_ = wait_cancelled(&mut cancel) => AskOutcome::Cancelled,
		};
		self.remove_pending(&request_id);
		outcome
	}

	fn respond(&self, request_id: &str, answers: Vec<AskAnswer>, cancelled: bool) -> Result<()> {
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
				let _ = sender.send(AskOutcome::Cancelled);
			}
			return Err(ApiError::new(ErrorCode::Denied, "ask is unavailable in background"));
		}
		let Some(sender) = sender else {
			return Err(ApiError::new(ErrorCode::NotFound, "ask request not found"));
		};
		let _ = sender.send(if cancelled {
			AskOutcome::Cancelled
		} else {
			AskOutcome::Answered(answers)
		});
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
			let _ = sender.send(AskOutcome::Cancelled);
		}
	}
}

#[cfg(test)]
mod tests {
	use std::time::Duration;

	use super::*;
	use aragent_engine::{AskOption, AskQuestion};

	struct RecordingSink {
		events: Mutex<Vec<AgentEvent>>,
	}

	impl EventSink for RecordingSink {
		fn emit(&self, event: AgentEvent) {
			self.events.lock().expect("events").push(event);
		}
	}

	fn prompt() -> AskPrompt {
		AskPrompt {
			session_id: "s-1".to_string(),
			call_id: "c-1".to_string(),
			questions: vec![AskQuestion {
				id: "q1".to_string(),
				question: "Pick one".to_string(),
				header: None,
				options: vec![
					AskOption { label: "A".to_string(), description: None, preview: None },
					AskOption { label: "B".to_string(), description: None, preview: None },
				],
				multi: false,
				recommended: None,
			}],
		}
	}

	fn cancel_pair() -> (tokio::sync::watch::Sender<bool>, CancelSignal) {
		tokio::sync::watch::channel(false)
	}

	#[tokio::test]
	async fn background_is_cancelled_without_emitting() {
		let sink = Arc::new(RecordingSink { events: Mutex::new(Vec::new()) });
		let queue = AskQueue::new(sink.clone());
		let (_tx, cancel) = cancel_pair();
		let outcome = queue.ask(prompt(), cancel).await;
		assert_eq!(outcome, AskOutcome::Cancelled);
		assert!(sink.events.lock().expect("events").is_empty());
	}

	#[tokio::test]
	async fn foreground_emits_and_respond_answers() {
		let sink = Arc::new(RecordingSink { events: Mutex::new(Vec::new()) });
		let queue = AskQueue::new(sink.clone());
		queue.set_foreground(true);
		let (_tx, cancel) = cancel_pair();
		let ask_queue = queue.clone();
		let task = tokio::spawn(async move { ask_queue.ask(prompt(), cancel).await });
		// Let the task register + emit.
		for _ in 0..100 {
			if !sink.events.lock().expect("events").is_empty() {
				break;
			}
			tokio::time::sleep(Duration::from_millis(1)).await;
		}
		let request_id = match &sink.events.lock().expect("events")[0] {
			AgentEvent::AskRequested { request_id, questions, .. } => {
				assert_eq!(questions.len(), 1);
				assert_eq!(questions[0].options.len(), 2);
				request_id.clone()
			},
			other => panic!("expected ask.requested, got {other:?}"),
		};
		queue
			.respond(
				&request_id,
				vec![AskAnswer {
					id: "q1".to_string(),
					selected_options: vec!["A".to_string()],
					custom_input: None,
				}],
				false,
			)
			.expect("respond");
		let outcome = task.await.expect("ask task");
		assert_eq!(
			outcome,
			AskOutcome::Answered(vec![AskAnswer {
				id: "q1".to_string(),
				selected_options: vec!["A".to_string()],
				custom_input: None,
			}])
		);
	}
}
