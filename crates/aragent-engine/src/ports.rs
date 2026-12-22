use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use serde_json::Value;

use crate::domain::{
	ApiError, EventKind, JournalEvent, Message, ModelDelta, ModelInfo, ModelRequest, ModelResponse,
	Result, SessionHeader, SessionSummary,
};

pub type CancelSignal = tokio::sync::watch::Receiver<bool>;
pub type DeltaCallback = Arc<dyn Fn(ModelDelta) + Send + Sync>;

#[must_use]
pub fn is_cancelled(cancel: &CancelSignal) -> bool {
	*cancel.borrow()
}

/// Resolve when the watch sender publishes `true` (or is dropped).
pub async fn wait_cancelled(cancel: &mut CancelSignal) {
	if is_cancelled(cancel) {
		return;
	}
	loop {
		if cancel.changed().await.is_err() || is_cancelled(cancel) {
			return;
		}
	}
}

pub trait EventSink: Send + Sync {
	fn emit(&self, event: crate::domain::AgentEvent);
}

pub struct OpenedSession {
	pub header: SessionHeader,
	pub events: Vec<JournalEvent>,
	pub writer: Box<dyn SessionWriter>,
}

#[async_trait]
pub trait SessionWriter: Send {
	async fn append(&mut self, kind: EventKind) -> Result<JournalEvent>;
	async fn flush(&mut self) -> Result<()>;
}

#[async_trait]
pub trait SessionLog: Send + Sync {
	async fn list(&self) -> Result<Vec<SessionSummary>>;
	async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader>;
	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession>;
	async fn delete(&self, session_id: &str) -> Result<()>;
	async fn fork(
		&self,
		source_session_id: &str,
		new_session_id: &str,
		at_seq: Option<u64>,
	) -> Result<SessionHeader>;
}

#[async_trait]
pub trait Workspace: Send + Sync {
	async fn read_text(
		&self,
		path: &str,
		offset: Option<usize>,
		limit: Option<usize>,
	) -> Result<String>;
	async fn write_text(&self, path: &str, content: &str) -> Result<()>;
	async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()>;
}

#[derive(Debug, Clone)]
pub struct ShellOutput {
	pub stdout: String,
	pub stderr: String,
	pub exit_code: Option<i32>,
	pub truncated: bool,
	pub timed_out: bool,
}

#[async_trait]
pub trait Shell: Send + Sync {
	async fn exec(&self, command: &str, cancel: CancelSignal) -> Result<ShellOutput>;
}

#[async_trait]
pub trait ModelGateway: Send + Sync {
	async fn stream(
		&self,
		request: ModelRequest,
		cancel: CancelSignal,
		on_delta: DeltaCallback,
	) -> Result<ModelResponse>;
	async fn list_models(&self) -> Result<Vec<ModelInfo>>;
}

#[derive(Debug, Clone)]
pub struct ApprovalPrompt {
	pub session_id: String,
	pub call_id: String,
	pub tool: String,
	pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
	Allow,
	Deny,
	Cancelled,
}

#[async_trait]
pub trait ApprovalPort: Send + Sync {
	async fn request(&self, prompt: ApprovalPrompt, cancel: CancelSignal) -> ApprovalDecision;
	fn respond(&self, request_id: &str, allow: bool) -> Result<()>;
	fn set_foreground(&self, active: bool);
}

pub trait Policy: Send + Sync {
	fn evaluate(&self, tool: &str, args: &Value) -> crate::policy::PolicyAction;
}

/// Idempotency record for one user prompt, keyed by `prompt_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptRecord {
	pub text: String,
	pub turn_id: String,
	pub seq: Option<u64>,
}

/// Pure journal-to-actor-state projection: history plus the prompt
/// idempotency records rebuilt from the same events, in journal order.
#[derive(Debug, Clone, Default)]
pub struct HistorySnapshot {
	pub messages: Vec<Message>,
	pub prompt_records: HashMap<String, PromptRecord>,
}

/// The single `EventKind` match behind every journal-to-history projection:
/// bulk replay (`history_snapshot_from_events`) and the live actor both go
/// through here, so a new durable kind lands in exactly one Rust branch
/// (the match is exhaustive — the compiler rejects a missing arm). A repeat
/// `prompt_id` overwrites the earlier record (last wins); the live actor
/// pre-checks duplicates before journaling, so this only matters on replay.
pub fn apply_history_event(
	messages: &mut Vec<Message>,
	prompt_records: &mut HashMap<String, PromptRecord>,
	event: &JournalEvent,
) {
	match &event.kind {
		EventKind::UserMessage { turn_id, data } => {
			messages.push(Message::user(data.text.clone()));
			if let Some(prompt_id) = &data.prompt_id {
				prompt_records.insert(
					prompt_id.clone(),
					PromptRecord {
						text: data.text.clone(),
						turn_id: turn_id.clone(),
						seq: Some(event.seq),
					},
				);
			}
		},
		EventKind::AssistantMessage { data, .. } => {
			messages.push(Message::assistant(data.text.clone(), data.tool_calls.clone()));
		},
		EventKind::ToolResult { data, .. } => {
			let text = tool_result_text(data);
			messages.push(Message::tool(data.call_id.clone(), text));
		},
		EventKind::TurnFinished { .. } => {},
		// Non-message journal kinds are folded out of history (cf. omp2 fold ignoring unknown kinds, ~/tmp/omp2-blyzer/crates/session/src/fold.rs:23-36).
		EventKind::SessionRenamed { .. } => {},
	}
}

/// Folds durable journal events into a [`HistorySnapshot`] in journal order.
#[must_use]
pub fn history_snapshot_from_events(events: &[JournalEvent]) -> HistorySnapshot {
	let mut snapshot = HistorySnapshot::default();
	for event in events {
		apply_history_event(&mut snapshot.messages, &mut snapshot.prompt_records, event);
	}
	snapshot
}

/// Builds the portable message history from durable journal events.
#[must_use]
pub fn history_from_events(events: &[JournalEvent]) -> Vec<Message> {
	history_snapshot_from_events(events).messages
}

#[must_use]
pub fn tool_result_text(data: &crate::domain::ToolResultData) -> String {
	if data.ok {
		return data.content.clone().unwrap_or_default();
	}
	match (&data.error, &data.content) {
		(Some(error), Some(content)) if !content.is_empty() => {
			format!("Error ({}): {}\n{}", error.code.as_str(), error.message, content)
		},
		(Some(error), _) => format!("Error ({}): {}", error.code.as_str(), error.message),
		(None, Some(content)) => content.clone(),
		(None, None) => "Tool failed".to_string(),
	}
}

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

/// Ensures every assistant tool_call has a tool result before a new model request.
#[must_use]
pub fn sanitize_history(history: &[Message]) -> Vec<Message> {
	use crate::domain::MessageRole;

	let mut out = Vec::new();
	let mut index = 0;
	while index < history.len() {
		let message = &history[index];
		if message.role == MessageRole::Assistant && !message.tool_calls.is_empty() {
			out.push(message.clone());
			let mut cursor = index + 1;
			let mut seen = std::collections::HashSet::new();
			while cursor < history.len() && history[cursor].role == MessageRole::Tool {
				let tool = &history[cursor];
				if let Some(call_id) = &tool.tool_call_id {
					seen.insert(call_id.clone());
				}
				out.push(tool.clone());
				cursor += 1;
			}
			for call in &message.tool_calls {
				if !seen.contains(&call.id) {
					out.push(Message::tool(
						call.id.clone(),
						"interrupted before execution; not retried".to_string(),
					));
				}
			}
			index = cursor;
		} else if message.role == MessageRole::Assistant
			&& message.tool_calls.is_empty()
			&& message.text.trim().is_empty()
		{
			index += 1;
		} else {
			out.push(message.clone());
			index += 1;
		}
	}
	out
}

/// Tool definitions advertised to an OpenAI-compatible model.
#[must_use]
pub fn tool_definitions() -> Vec<crate::domain::ToolDefinition> {
	use serde_json::json;

	vec![
		crate::domain::ToolDefinition {
			name: "read".to_string(),
			description: "Read a UTF-8 text file inside the workspace.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"path": {"type": "string"},
					"offset": {"type": "integer", "minimum": 0},
					"limit": {"type": "integer", "minimum": 1}
				},
				"required": ["path"]
			}),
		},
		crate::domain::ToolDefinition {
			name: "write".to_string(),
			description: "Atomically write a UTF-8 text file inside the workspace.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"path": {"type": "string"},
					"content": {"type": "string"}
				},
				"required": ["path", "content"]
			}),
		},
		crate::domain::ToolDefinition {
			name: "edit".to_string(),
			description: "Replace exactly one occurrence of old text in a file.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"path": {"type": "string"},
					"old": {"type": "string"},
					"new": {"type": "string"}
				},
				"required": ["path", "old", "new"]
			}),
		},
		crate::domain::ToolDefinition {
			name: "bash".to_string(),
			description: "Run a shell command in the workspace with output limits.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {"command": {"type": "string"}},
				"required": ["command"]
			}),
		},
	]
}

/// Returns an error rather than guessing when a model requests an unknown tool.
pub fn ensure_known_tool(name: &str) -> Result<()> {
	if matches!(name, "read" | "write" | "edit" | "bash") {
		Ok(())
	} else {
		Err(ApiError::invalid_request(format!("unknown tool: {name}")))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::{EventKind, JournalEvent, TurnFinishedData, TurnStatus, UserMessageData};

	fn event(seq: u64, kind: EventKind) -> JournalEvent {
		JournalEvent { seq, event_id: format!("ev-{seq}"), ts: seq, kind }
	}

	#[test]
	fn detects_unfinished_turns_in_order() {
		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData { text: "a".to_string(), prompt_id: None },
				},
			),
			event(
				2,
				EventKind::TurnFinished {
					turn_id: "t1".to_string(),
					data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
				},
			),
			event(
				3,
				EventKind::UserMessage {
					turn_id: "t2".to_string(),
					data: UserMessageData { text: "b".to_string(), prompt_id: None },
				},
			),
			event(
				4,
				EventKind::UserMessage {
					turn_id: "t3".to_string(),
					data: UserMessageData { text: "c".to_string(), prompt_id: None },
				},
			),
		];
		assert_eq!(interrupted_turns(&events), vec!["t2".to_string(), "t3".to_string()]);
	}

	#[test]
	fn history_ignores_session_renamed() {
		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData { text: "hello".to_string(), prompt_id: None },
				},
			),
			event(2, EventKind::SessionRenamed { title: "Pretty name".to_string() }),
			event(
				3,
				EventKind::TurnFinished {
					turn_id: "t1".to_string(),
					data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
				},
			),
		];
		let history = history_from_events(&events);
		assert_eq!(history.len(), 1);
		assert_eq!(history[0].text, "hello");
	}

	#[test]
	fn fold_matches_incremental_apply_for_every_event_kind() {
		use crate::domain::{AssistantMessageData, MessageRole, ToolCall, ToolResultData};

		let call = ToolCall {
			id: "c1".to_string(),
			name: "read".to_string(),
			arguments: serde_json::json!({}),
		};
		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "hello".to_string(),
						prompt_id: Some("p1".to_string()),
					},
				},
			),
			event(
				2,
				EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data: AssistantMessageData {
						text: "answer".to_string(),
						tool_calls: vec![call],
						reasoning: "thinking".to_string(),
						usage: None,
						model: None,
					},
				},
			),
			event(
				3,
				EventKind::ToolResult {
					turn_id: "t1".to_string(),
					data: ToolResultData {
						call_id: "c1".to_string(),
						ok: true,
						content: Some("file content".to_string()),
						error: None,
						truncated: false,
						edit_context_before: None,
						edit_context_after: None,
					},
				},
			),
			event(
				4,
				EventKind::ToolResult {
					turn_id: "t1".to_string(),
					data: ToolResultData {
						call_id: "c2".to_string(),
						ok: false,
						content: Some("boom".to_string()),
						error: None,
						truncated: false,
						edit_context_before: None,
						edit_context_after: None,
					},
				},
			),
			event(
				5,
				EventKind::TurnFinished {
					turn_id: "t1".to_string(),
					data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
				},
			),
			event(6, EventKind::SessionRenamed { title: "Pretty name".to_string() }),
			// Repeat prompt_id: fold is last-wins on replay.
			event(
				7,
				EventKind::UserMessage {
					turn_id: "t2".to_string(),
					data: UserMessageData {
						text: "hello v2".to_string(),
						prompt_id: Some("p1".to_string()),
					},
				},
			),
		];

		let snapshot = history_snapshot_from_events(&events);
		// TurnFinished and SessionRenamed contribute no messages.
		assert_eq!(snapshot.messages.len(), 5);
		assert_eq!(snapshot.messages[0].role, MessageRole::User);
		assert_eq!(snapshot.messages[0].text, "hello");
		assert_eq!(snapshot.messages[1].role, MessageRole::Assistant);
		assert_eq!(snapshot.messages[1].text, "answer");
		assert_eq!(snapshot.messages[1].tool_calls.len(), 1);
		assert_eq!(snapshot.messages[1].tool_calls[0].id, "c1");
		assert_eq!(snapshot.messages[2].role, MessageRole::Tool);
		assert_eq!(snapshot.messages[2].tool_call_id.as_deref(), Some("c1"));
		assert_eq!(snapshot.messages[2].text, "file content");
		assert_eq!(snapshot.messages[3].role, MessageRole::Tool);
		assert_eq!(snapshot.messages[3].tool_call_id.as_deref(), Some("c2"));
		assert_eq!(snapshot.messages[3].text, "boom");
		assert_eq!(snapshot.messages[4].role, MessageRole::User);
		assert_eq!(snapshot.messages[4].text, "hello v2");
		assert_eq!(snapshot.prompt_records.len(), 1);
		let record = &snapshot.prompt_records["p1"];
		assert_eq!(record.text, "hello v2");
		assert_eq!(record.turn_id, "t2");
		assert_eq!(record.seq, Some(7));

		// Live path: applying one event at a time reaches the same state.
		let mut messages = Vec::new();
		let mut prompt_records = HashMap::new();
		for event in &events {
			apply_history_event(&mut messages, &mut prompt_records, event);
		}
		assert_eq!(prompt_records, snapshot.prompt_records);
		assert_eq!(messages.len(), snapshot.messages.len());
		for (live, replay) in messages.iter().zip(snapshot.messages.iter()) {
			assert_eq!(live.role, replay.role);
			assert_eq!(live.text, replay.text);
			assert_eq!(live.tool_call_id, replay.tool_call_id);
			assert_eq!(live.tool_calls, replay.tool_calls);
		}
	}

	#[test]
	fn sanitize_history_drops_blank_assistant_without_tool_calls() {
		use crate::domain::{MessageRole, ToolCall};

		let call = ToolCall {
			id: "c1".to_string(),
			name: "read".to_string(),
			arguments: serde_json::json!({}),
		};
		let history = vec![
			Message::user("hello".to_string()),
			Message::assistant(String::new(), Vec::new()),
			Message::assistant(String::new(), vec![call]),
			Message::tool("c1".to_string(), "content".to_string()),
			Message::assistant("answer".to_string(), Vec::new()),
		];
		let sanitized = sanitize_history(&history);
		assert_eq!(sanitized.len(), 4);
		assert_eq!(sanitized[0].role, MessageRole::User);
		assert_eq!(sanitized[1].role, MessageRole::Assistant);
		assert_eq!(sanitized[1].tool_calls.len(), 1);
		assert_eq!(sanitized[2].role, MessageRole::Tool);
		assert_eq!(sanitized[3].text, "answer");
		assert!(
			sanitized
				.iter()
				.all(|message| !(message.role == MessageRole::Assistant
					&& message.tool_calls.is_empty()
					&& message.text.trim().is_empty()))
		);
	}
}
