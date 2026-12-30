//! `AskPort` adapter: the interactive question queue behind the `ask`
//! tool. Pending mechanics (`PendingGate`, prompt emitted outside the
//! pending lock, background transitions keep pending queued per Q3)
//! are shared with `approval.rs`. Exclusive by construction: at most
//! one pending question set, matching OMP TS `concurrency="exclusive"`
//! for the ask tool (~/omp-work/packages/coding-agent/src/tools/ask.ts)
//! and the engine's single-actor sequential execution.

use std::sync::Arc;

use aragent_engine::{
	AgentEvent, AskAnswer, AskOutcome, AskPort, AskPrompt, CancelSignal, EventSink, PendingAsk,
	Result, now_ms,
};
use async_trait::async_trait;

use crate::approval::{GateWait, PendingGate};

const MAX_PENDING_ASKS: usize = 1;

pub struct AskQueue {
	gate: Arc<PendingGate<AskOutcome>>,
}

impl AskQueue {
	#[must_use]
	pub fn new(sink: Arc<dyn EventSink>) -> Arc<Self> {
		Arc::new(Self { gate: PendingGate::new(sink, MAX_PENDING_ASKS) })
	}
}

#[async_trait]
impl AskPort for AskQueue {
	async fn ask(&self, prompt: AskPrompt, cancel: CancelSignal) -> AskOutcome {
		let Some((request_id, receiver)) =
			self
				.gate
				.register("ask", |request_id| AgentEvent::AskRequested {
					request_id,
					session_id: prompt.session_id,
					call_id: prompt.call_id,
					questions: prompt.questions,
					ts: Some(now_ms()),
				})
		else {
			return AskOutcome::Cancelled;
		};
		match self.gate.wait(&request_id, receiver, cancel).await {
			GateWait::Answered(outcome) => outcome,
			GateWait::Closed | GateWait::Cancelled => AskOutcome::Cancelled,
		}
	}

	fn respond(&self, request_id: &str, answers: Vec<AskAnswer>, cancelled: bool) -> Result<()> {
		self.gate.respond(
			request_id,
			move || {
				if cancelled {
					AskOutcome::Cancelled
				} else {
					AskOutcome::Answered(answers)
				}
			},
			"ask request not found",
		)
	}

	fn set_foreground(&self, active: bool) {
		self.gate.set_foreground(active);
	}

	fn pending_ask(&self) -> Option<PendingAsk> {
		self
			.gate
			.pending_prompts()
			.into_iter()
			.find_map(|event| match event {
				AgentEvent::AskRequested { request_id, session_id, call_id, questions, .. } => {
					Some(PendingAsk { request_id, prompt: AskPrompt { session_id, call_id, questions } })
				},
				_ => None,
			})
	}
}

#[cfg(test)]
mod tests {
	use std::{sync::Mutex, time::Duration};

	use aragent_engine::{AskOption, AskQuestion};

	use super::*;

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
			call_id:    "c-1".to_string(),
			questions:  vec![AskQuestion {
				id:          "q1".to_string(),
				question:    "Pick one".to_string(),
				header:      None,
				hint:        None,
				options:     vec![
					AskOption { label: "A".to_string(), description: None, preview: None },
					AskOption { label: "B".to_string(), description: None, preview: None },
				],
				multi:       false,
				recommended: None,
			}],
		}
	}

	fn cancel_pair() -> (tokio::sync::watch::Sender<bool>, CancelSignal) {
		tokio::sync::watch::channel(false)
	}

	#[tokio::test]
	async fn background_ask_queues_without_emitting_then_answers_on_foreground() {
		let sink = Arc::new(RecordingSink { events: Mutex::new(Vec::new()) });
		let queue = AskQueue::new(sink.clone());
		let (_tx, cancel) = cancel_pair();
		let ask_queue = queue.clone();
		let task = tokio::spawn(async move { ask_queue.ask(prompt(), cancel).await });
		for _ in 0..100 {
			if !queue.gate.pending_ids().is_empty() {
				break;
			}
			tokio::time::sleep(Duration::from_millis(1)).await;
		}
		// Q3: queued, no prompt, no automatic cancellation.
		assert_eq!(queue.gate.pending_ids().len(), 1);
		assert!(sink.events.lock().expect("events").is_empty());
		queue.set_foreground(true);
		for _ in 0..100 {
			if !sink.events.lock().expect("events").is_empty() {
				break;
			}
			tokio::time::sleep(Duration::from_millis(1)).await;
		}
		let request_id = match &sink.events.lock().expect("events")[0] {
			AgentEvent::AskRequested { request_id, .. } => request_id.clone(),
			other => panic!("expected ask.requested, got {other:?}"),
		};
		queue
			.respond(
				&request_id,
				vec![AskAnswer {
					id:               "q1".to_string(),
					selected_options: vec!["B".to_string()],
					custom_input:     None,
				}],
				false,
			)
			.expect("respond");
		assert_eq!(
			task.await.expect("ask task"),
			AskOutcome::Answered(vec![AskAnswer {
				id:               "q1".to_string(),
				selected_options: vec!["B".to_string()],
				custom_input:     None,
			}])
		);
	}

	#[tokio::test]
	async fn pending_ask_snapshot_and_second_respond_is_not_found() {
		let queue = AskQueue::new(Arc::new(RecordingSink { events: Mutex::new(Vec::new()) }));
		let (_tx, cancel) = cancel_pair();
		let ask_queue = queue.clone();
		let task = tokio::spawn(async move { ask_queue.ask(prompt(), cancel).await });
		for _ in 0..100 {
			if queue.pending_ask().is_some() {
				break;
			}
			tokio::time::sleep(Duration::from_millis(1)).await;
		}
		let pending = queue
			.pending_ask()
			.expect("queued ask is visible to snapshots");
		assert_eq!(pending.prompt.session_id, "s-1");
		assert_eq!(pending.prompt.call_id, "c-1");
		assert_eq!(pending.prompt.questions.len(), 1);
		let request_id = pending.request_id;
		assert!(!request_id.is_empty());

		queue
			.respond(&request_id, Vec::new(), true)
			.expect("first respond answers");
		assert!(queue.pending_ask().is_none());
		let error = queue
			.respond(&request_id, Vec::new(), false)
			.expect_err("second respond must not double-answer");
		assert_eq!(error.code, aragent_engine::ErrorCode::NotFound);
		assert_eq!(task.await.expect("ask task"), AskOutcome::Cancelled);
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
					id:               "q1".to_string(),
					selected_options: vec!["A".to_string()],
					custom_input:     None,
				}],
				false,
			)
			.expect("respond");
		let outcome = task.await.expect("ask task");
		assert_eq!(
			outcome,
			AskOutcome::Answered(vec![AskAnswer {
				id:               "q1".to_string(),
				selected_options: vec!["A".to_string()],
				custom_input:     None,
			}])
		);
	}

	/// Sink whose `emit` blocks until released (see approval.rs tests
	/// for the deadlock shape this guards against).
	struct BlockingSink {
		state:    Mutex<BlockingState>,
		released: std::sync::Condvar,
	}

	#[derive(Default)]
	struct BlockingState {
		entered:  bool,
		released: bool,
	}

	impl BlockingSink {
		fn new() -> Arc<Self> {
			Arc::new(Self {
				state:    Mutex::new(BlockingState::default()),
				released: std::sync::Condvar::new(),
			})
		}

		fn wait_entered(&self) {
			for _ in 0..2000 {
				if self.state.lock().expect("sink state").entered {
					return;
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
		fn emit(&self, _event: AgentEvent) {
			let mut state = self.state.lock().expect("sink state");
			state.entered = true;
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
	async fn background_transition_keeps_pending_while_emit_is_blocked() {
		let sink = BlockingSink::new();
		let queue = AskQueue::new(sink.clone());
		queue.set_foreground(true);
		let (_tx, cancel) = cancel_pair();
		let ask_queue = queue.clone();
		let task = tokio::spawn(async move { ask_queue.ask(prompt(), cancel).await });
		sink.wait_entered();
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
		// Q3: the blocked-emit ask survived backgrounding.
		let request_id = queue
			.gate
			.pending_ids()
			.into_iter()
			.next()
			.expect("pending ask");
		queue
			.respond(
				&request_id,
				vec![AskAnswer {
					id:               "q1".to_string(),
					selected_options: vec!["A".to_string()],
					custom_input:     None,
				}],
				false,
			)
			.expect("respond after background");
		assert_eq!(
			task.await.expect("ask task"),
			AskOutcome::Answered(vec![AskAnswer {
				id:               "q1".to_string(),
				selected_options: vec!["A".to_string()],
				custom_input:     None,
			}])
		);
	}
}
