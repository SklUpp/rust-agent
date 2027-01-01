use std::{
	collections::{HashMap, HashSet},
	sync::Mutex,
};

use tokio::sync::{mpsc, oneshot};

use crate::{
	domain::{ApiError, ErrorCode, EventKind, JournalEvent, Result, RewindMode},
	engine::{CancelSlot, MAX_PENDING_FOLLOWUPS, SessionStatusView},
	ports::PromptRecord,
};

pub(crate) enum ActorCommand {
	Prompt {
		input: TurnPromptInput,
		reply: oneshot::Sender<Result<(String, Option<u64>)>>,
	},
	Rename {
		title: String,
		reply: oneshot::Sender<Result<()>>,
	},
	QueueList {
		reply: oneshot::Sender<Vec<QueuedPromptView>>,
	},
	QueueDrop {
		prompt_id: String,
		reply:     oneshot::Sender<bool>,
	},
	Status {
		reply: oneshot::Sender<SessionStatusView>,
	},
	Rewind {
		seq:   u64,
		mode:  RewindMode,
		reply: oneshot::Sender<Result<String>>,
	},
	Compact {
		model: Option<String>,
		reply: oneshot::Sender<Result<bool>>,
	},
	SetHooksEnabled {
		enabled: bool,
		reply:   oneshot::Sender<bool>,
	},
	/// Swap the actor registry and clear the roster latch (MCP
	/// roster refresh, ATT-45 8.3). Mid-turn arrivals park here and
	/// are applied when the turn drains.
	SetToolRegistry {
		registry: std::sync::Arc<crate::ports::ToolRegistry>,
		reply:    oneshot::Sender<()>,
	},
	Shutdown {
		reply: oneshot::Sender<()>,
	},
}

/// Wire view of one queued prompt (`queue.list`): the pre-generated
/// follow-up turn id — a steer absorbed mid-turn is journaled under the
/// running turn instead, so `turn_id` here is delivery-pending, not final.
#[derive(Debug, Clone)]
pub(crate) struct QueuedPromptView {
	pub(crate) prompt_id:   String,
	pub(crate) text:        String,
	pub(crate) turn_id:     String,
	pub(crate) attachments: Vec<crate::domain::Attachment>,
}

pub(crate) fn snapshot_queue(
	queue: &Mutex<std::collections::VecDeque<QueuedPrompt>>,
) -> Vec<QueuedPromptView> {
	queue
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.iter()
		.map(|queued| QueuedPromptView {
			prompt_id:   queued.input.prompt_id.clone(),
			text:        queued.input.text.clone(),
			turn_id:     queued.turn_id.clone(),
			attachments: queued.input.attachments.clone(),
		})
		.collect()
}

/// Removes the queued prompt with `prompt_id`, if still queued, and drops
/// its seq-None idempotency record (from `shared` when given — the
/// mid-turn steer map — and from `own` when given) so the prompt_id is
/// retryable. FIFO of the others is preserved. Returns whether a queued
/// prompt was removed; journaled/absorbed prompts never match because
/// absorption removes them from the queue (a steer already drained into
/// `absorb_steers`' local batch is likewise missed and journals normally).
pub(crate) fn drop_queued(
	queue: &Mutex<std::collections::VecDeque<QueuedPrompt>>,
	prompt_id: &str,
) -> bool {
	let mut locked = queue
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	let Some(position) = locked.iter().position(|q| q.input.prompt_id == prompt_id) else {
		return false;
	};
	locked.remove(position);
	true
}

/// Enqueues a newly submitted steer/follow-up unless the queue is at
/// [`MAX_PENDING_FOLLOWUPS`]. Returns `false` when the newest prompt
/// must be dropped; the caller then rejects it and records no
/// idempotency record, so its `prompt_id` stays retryable (mirrors
/// `drop_queued` semantics). `absorb_steers`' `push_front` requeue is
/// restoration of already-accepted prompts (drained batch ≤ cap, plus
/// arrivals during the drain ≤ cap), not a new submission, and is
/// intentionally not routed through this cap.
pub(crate) fn try_enqueue_followup(
	queue: &Mutex<std::collections::VecDeque<QueuedPrompt>>,
	queued: QueuedPrompt,
) -> bool {
	let mut locked = queue
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	if locked.len() >= MAX_PENDING_FOLLOWUPS {
		return false;
	}
	locked.push_back(queued);
	true
}

pub(crate) fn followup_queue_full_error() -> ApiError {
	ApiError::invalid_request(format!(
		"pending follow-up queue is full (max {MAX_PENDING_FOLLOWUPS}); prompt not queued, retry \
		 later"
	))
}

pub(crate) fn drop_seq_none_record(
	records: &Mutex<HashMap<String, PromptRecord>>,
	prompt_id: &str,
) {
	let mut locked = records
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	if locked
		.get(prompt_id)
		.is_some_and(|record| record.seq.is_none())
	{
		locked.remove(prompt_id);
	}
}

pub(crate) enum TurnInterrupt {
	Finished(Result<()>),
	Shutdown,
	/// A rewind arrived mid-turn: the turn was cancelled and wound down;
	/// applying the truncation is the caller's job (it owns `&mut self`
	/// after the turn future is dropped).
	Rewind {
		seq:   u64,
		mode:  RewindMode,
		reply: oneshot::Sender<Result<String>>,
	},
}

pub(crate) struct TurnPromptInput {
	pub(crate) prompt_id:         String,
	pub(crate) text:              String,
	pub(crate) model:             String,
	pub(crate) attachments:       Vec<crate::domain::Attachment>,
	pub(crate) thinking_level:    Option<String>,
	pub(crate) max_output_tokens: Option<u64>,
}

/// A prompt accepted while a turn is running (steer) or while an idle
/// follow-up is already pending: journaled only when delivered — steered
/// into the running turn at the next model-call boundary (after the
/// current tool batch; OMP TS `agent-loop.ts:1449-1458,1478-1483` folds
/// steering into the same run, and `agent-session.ts:5758-5770` routes a
/// streaming prompt with `streamingBehavior: "steer"` there), or drained
/// as its own follow-up turn after the current turn if cancel/failure/
/// max-steps ends the turn first. Session-local until journaled: lost on
/// shutdown, kept across cancel. `turn_id` is the pre-generated follow-up
/// turn id, used only on that fallback path; a steer absorbed mid-turn is
/// journaled under the running turn's id instead.
pub(crate) struct QueuedPrompt {
	pub(crate) input:   TurnPromptInput,
	pub(crate) turn_id: String,
}

// PromptRecord is defined in ports.rs next to the fold that rebuilds it.

pub(crate) struct ActiveSession {
	pub(crate) session_id:     String,
	pub(crate) tx:             mpsc::Sender<ActorCommand>,
	pub(crate) join:           tokio::task::JoinHandle<()>,
	pub(crate) cancel_slot:    CancelSlot,
	/// The actor's own git port, so non-activating lookups (rewind
	/// preview) diff against the session workspace even when the
	/// resolver bundle was evicted.
	pub(crate) git:            std::sync::Arc<dyn crate::ports::GitPort>,
	/// Shared rewind tracker handle (the actor's own), so preview
	/// validation for the active session uses the live journal fold.
	pub(crate) rewind_tracker: std::sync::Arc<std::sync::Mutex<RewindTracker>>,
	/// The actor's artifact store: holds the session lease taken at
	/// open, released by `close_active_session`.
	pub(crate) artifact_store: std::sync::Arc<dyn crate::ports::ArtifactStore>,
}

/// Journal-seq tracking for rewind validation, behind a shared
/// handle so the mid-turn command loop can validate a rewind
/// target while the turn future holds `&mut self` (cloned before
/// the turn is created, like `pending_followups`).
#[derive(Default)]
pub(crate) struct RewindTracker {
	/// Seqs of every user message in the journal (survives
	/// compaction folds that drop `history` rows).
	pub(crate) user_seqs:        HashSet<u64>,
	/// Highest journal seq seen (every appended event, incl.
	/// non-message kinds): distinguishes "not found" from
	/// "not a user message" rewind targets.
	pub(crate) last_journal_seq: u64,
}

impl RewindTracker {
	pub(crate) fn record(&mut self, event: &JournalEvent) {
		self.last_journal_seq = self.last_journal_seq.max(event.seq);
		if matches!(event.kind, EventKind::UserMessage { .. }) {
			self.user_seqs.insert(event.seq);
		}
	}

	pub(crate) fn rebuild(&mut self, events: &[JournalEvent]) {
		self.user_seqs = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::UserMessage { .. } => Some(event.seq),
				_ => None,
			})
			.collect();
		self.last_journal_seq = events.last().map_or(0, |event| event.seq);
	}

	/// Validates a rewind target against the tracked journal seqs:
	/// a mid-turn rewind must reject an invalid seq before cancelling
	/// the running turn. Mirrors the `rewind_target` messages;
	/// `truncate_before` remains the authoritative check at apply time.
	pub(crate) fn validate(&self, seq: u64) -> Result<()> {
		if seq != 0 && self.user_seqs.contains(&seq) {
			return Ok(());
		}
		if seq != 0 && seq <= self.last_journal_seq {
			return Err(ApiError::new(
				ErrorCode::InvalidRequest,
				format!("seq {seq} is not a user message; rewind targets a user message"),
			));
		}
		Err(ApiError::new(
			ErrorCode::InvalidRequest,
			format!("seq {seq} not found in session journal (last seq {})", self.last_journal_seq),
		))
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Mutex;

	use super::{QueuedPrompt, TurnPromptInput, drop_queued, snapshot_queue, try_enqueue_followup};

	fn queued(index: usize) -> QueuedPrompt {
		QueuedPrompt {
			input:   TurnPromptInput {
				prompt_id:         format!("p{index}"),
				text:              format!("text {index}"),
				model:             "m".to_string(),
				attachments:       Vec::new(),
				thinking_level:    None,
				max_output_tokens: None,
			},
			turn_id: format!("t{index}"),
		}
	}

	fn queue_of(count: usize) -> Mutex<std::collections::VecDeque<QueuedPrompt>> {
		let queue = Mutex::new(std::collections::VecDeque::new());
		for index in 0..count {
			assert!(try_enqueue_followup(&queue, queued(index)));
		}
		queue
	}

	fn queued_ids(queue: &Mutex<std::collections::VecDeque<QueuedPrompt>>) -> Vec<String> {
		snapshot_queue(queue)
			.iter()
			.map(|view| view.prompt_id.clone())
			.collect()
	}

	#[test]
	fn drop_queued_removes_match_only_and_preserves_fifo() {
		// Characterization of the queue primitives.
		let queue = queue_of(4);
		assert!(drop_queued(&queue, "p1"));
		assert_eq!(queued_ids(&queue), vec!["p0", "p2", "p3"]);
		assert!(!drop_queued(&queue, "p1"), "second drop of the same id must miss");
		assert!(!drop_queued(&queue, "nope"), "unknown id must miss");
		assert_eq!(queued_ids(&queue), vec!["p0", "p2", "p3"], "misses must not mutate");
	}

	#[test]
	fn snapshot_queue_does_not_drain() {
		let queue = queue_of(3);
		let first = snapshot_queue(&queue);
		assert_eq!(first.len(), 3);
		assert_eq!(first[1].text, "text 1");
		assert_eq!(first[1].turn_id, "t1");
		// A second snapshot sees the same queue: snapshot is read-only.
		assert_eq!(snapshot_queue(&queue).len(), 3);
		assert_eq!(queued_ids(&queue), vec!["p0", "p1", "p2"]);
	}
}
