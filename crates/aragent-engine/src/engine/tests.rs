use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::*;
use crate::ports::{AstGrepOutput, GlobOutput, GrepOutput, SessionSearchPort as _};

/// 2024-01-15T23:59:59Z: one second before UTC midnight, so the date
/// reminder's rollover immunity is pinned by tests.
const TEST_SESSION_CREATED_AT: u64 = 1_705_363_199_000;

#[test]
fn followup_queue_cap_drops_newest_beyond_eight() {
	assert_eq!(MAX_PENDING_FOLLOWUPS, 8);
	let queue = Mutex::new(std::collections::VecDeque::new());
	let accepted: Vec<bool> = (0..10)
		.map(|index| {
			try_enqueue_followup(&queue, QueuedPrompt {
				input:   TurnPromptInput {
					prompt_id:         format!("p{index}"),
					text:              format!("text {index}"),
					model:             "m".to_string(),
					attachments:       Vec::new(),
					thinking_level:    None,
					max_output_tokens: None,
				},
				turn_id: format!("t{index}"),
			})
		})
		.collect();
	assert_eq!(accepted, vec![true, true, true, true, true, true, true, true, false, false]);
	let locked = queue.lock().expect("queue lock");
	let ids: Vec<&str> = locked
		.iter()
		.map(|queued| queued.input.prompt_id.as_str())
		.collect();
	assert_eq!(ids, vec!["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7"]);
}
#[test]
fn validate_prompt_thinking_level_and_max_output_boundaries() {
	fn input(thinking_level: Option<String>, max_output_tokens: Option<u64>) -> TurnPromptInput {
		TurnPromptInput {
			prompt_id: "p1".to_string(),
			text: "hi".to_string(),
			model: "m".to_string(),
			attachments: Vec::new(),
			thinking_level,
			max_output_tokens,
		}
	}
	// `None`/`None` accepted (legacy frames); nonzero max accepted.
	let mut none_input = input(None, None);
	assert!(validate_prompt(&mut none_input, 1024).is_ok());
	assert_eq!(none_input.thinking_level, None);
	assert!(validate_prompt(&mut input(Some("high".to_string()), Some(1)), 1024).is_ok());
	// Trimmed form is what gets stored (and later sent).
	let mut padded = input(Some("  high  ".to_string()), Some(42));
	assert!(validate_prompt(&mut padded, 1024).is_ok());
	assert_eq!(padded.thinking_level.as_deref(), Some("high"));
	assert_eq!(padded.max_output_tokens, Some(42));
	// Empty / whitespace-only after trim rejected as invalid_request.
	for level in ["", "   ", "\t\n"] {
		let error = validate_prompt(&mut input(Some(level.to_string()), None), 1024)
			.expect_err("empty thinking_level must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest, "{level:?}: {error:?}");
	}
	// 64 chars accepted (char count, not bytes: 64 two-byte chars pass);
	// 65 chars rejected.
	assert!(validate_prompt(&mut input(Some("a".repeat(64)), None), 1024).is_ok());
	assert!(validate_prompt(&mut input(Some("\u{00e9}".repeat(64)), None), 1024).is_ok());
	let error = validate_prompt(&mut input(Some("a".repeat(65)), None), 1024)
		.expect_err("65-char thinking_level must fail");
	assert_eq!(error.code, ErrorCode::InvalidRequest, "{error:?}");
	// Control characters anywhere in the trimmed value rejected.
	for level in ["a\nb", "a\tb", "a\u{7}b", "a\u{1f}b"] {
		let error = validate_prompt(&mut input(Some(level.to_string()), None), 1024)
			.expect_err("control char in thinking_level must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest, "{level:?}: {error:?}");
	}
	// Zero max rejected; the rest of the prompt is unaffected.
	let error = validate_prompt(&mut input(None, Some(0)), 1024)
		.expect_err("zero max_output_tokens must fail");
	assert_eq!(error.code, ErrorCode::InvalidRequest, "{error:?}");
	assert!(validate_prompt(&mut input(None, Some(u64::MAX)), 1024).is_ok());
}

#[test]
fn queued_prompt_preserves_per_prompt_model_fields() {
	let queue = Mutex::new(std::collections::VecDeque::new());
	let accepted = try_enqueue_followup(&queue, QueuedPrompt {
		input:   TurnPromptInput {
			prompt_id:         "p-steer".to_string(),
			text:              "second".to_string(),
			model:             "m2".to_string(),
			attachments:       Vec::new(),
			thinking_level:    Some("high".to_string()),
			max_output_tokens: Some(99),
		},
		turn_id: "t-steer".to_string(),
	});
	assert!(accepted);
	let mut locked = queue.lock().expect("queue lock");
	let queued = locked.pop_front().expect("queued prompt");
	assert_eq!(queued.input.thinking_level.as_deref(), Some("high"));
	assert_eq!(queued.input.max_output_tokens, Some(99));
	assert_eq!(queued.input.model, "m2");
}
#[test]
fn tool_argument_validation_rejects_unknown_and_malformed_args() {
	let config = EngineConfig::default();
	assert!(validate_tool_arguments("read", &json!({"path": "a"}), &config).is_ok());
	assert!(validate_tool_arguments("read", &json!({}), &config).is_err());
	assert!(
		validate_tool_arguments("read", &json!({"path": "a", "unknown": true}), &config).is_err()
	);
	assert!(validate_tool_arguments("read", &json!({"path": "a", "limit": 0}), &config).is_err());
	assert!(validate_tool_arguments("read", &json!({"path": "a", "limit": 2.0}), &config).is_ok());
	assert!(validate_tool_arguments("write", &json!({"path": "a"}), &config).is_err());
	assert!(validate_tool_arguments("bash", &json!({"command": "printf hi"}), &config).is_ok());
	assert!(validate_tool_arguments("unknown", &json!({}), &config).is_err());
	// Search-slice tools: valid shapes pass, malformed ones are rejected.
	assert!(validate_tool_arguments("glob", &json!({"pattern": "**/*.rs"}), &config).is_ok());
	assert!(validate_tool_arguments("glob", &json!({}), &config).is_err());
	assert!(validate_tool_arguments("glob", &json!({"pattern": " ", "limit": 0}), &config).is_err());
	assert!(
		validate_tool_arguments("glob", &json!({"pattern": "x", "hidden": "yes"}), &config).is_err()
	);
	assert!(
		validate_tool_arguments(
			"grep",
			&json!({"pattern": "foo", "case": false, "context": 2, "skip": 1}),
			&config
		)
		.is_ok()
	);
	assert!(
		validate_tool_arguments("grep", &json!({"pattern": "foo", "limit": 0}), &config).is_ok()
	);
	assert!(
		validate_tool_arguments("grep", &json!({"pattern": "foo", "bogus": 1}), &config).is_err()
	);
	assert!(
		validate_tool_arguments("ast_grep", &json!({"pat": "foo($X)", "skip": 1}), &config).is_ok()
	);
	assert!(validate_tool_arguments("ast_grep", &json!({"pat": "  "}), &config).is_err());
	assert!(validate_tool_arguments("ast_grep", &json!({"pat": "x", "skip": -1}), &config).is_err());
	assert!(
		validate_tool_arguments(
			"todo",
			&json!({"op": "init", "list": [{"phase": "P", "items": ["a"]}]}),
			&config
		)
		.is_ok()
	);
	assert!(validate_tool_arguments("todo", &json!({"op": "bogus"}), &config).is_err());
	assert!(validate_tool_arguments("todo", &json!({"op": "init", "items": [1]}), &config).is_err());
	assert!(
		validate_tool_arguments("todo", &json!({"op": "init", "list": [{"phase": "P"}]}), &config)
			.is_err()
	);
	assert!(validate_tool_arguments("todo", &json!({"op": "view"}), &config).is_ok());
	assert!(validate_tool_arguments("think", &json!({"thoughts": "draft"}), &config).is_ok());
	assert!(validate_tool_arguments("think", &json!({}), &config).is_err());
	assert!(
		validate_tool_arguments("think", &json!({"thoughts": "x", "extra": true}), &config).is_err()
	);
	// Slice-2 validation.
	assert!(validate_tool_arguments("web_search", &json!({"query": "rust"}), &config).is_ok());
	assert!(validate_tool_arguments("web_search", &json!({"query": "  "}), &config).is_err());
	assert!(
		validate_tool_arguments("web_search", &json!({"query": "x", "recency": "hour"}), &config)
			.is_err()
	);
	assert!(
		validate_tool_arguments("web_search", &json!({"query": "x", "bogus": 1}), &config).is_err()
	);
	let ask_args = json!({"questions": [{"id": "q1", "question": "Pick?", "options": [{"label": "A"}, {"label": "B"}]}]});
	assert!(validate_tool_arguments("ask", &ask_args, &config).is_ok());
	assert!(validate_tool_arguments("ask", &json!({"questions": []}), &config).is_err());
	assert!(
		validate_tool_arguments(
			"ask",
			&json!({"questions": [{"id": "q1", "question": "Pick?", "options": [{"label": "Other (type your own)"}]}]}),
			&config
		)
		.is_err()
	);
	// Optionless (free-text) questions are valid; duplicate
	// question ids are not.
	assert!(
		validate_tool_arguments(
			"ask",
			&json!({"questions": [{"id": "q1", "question": "Pick?", "options": []}]}),
			&config
		)
		.is_ok()
	);
	assert!(
		validate_tool_arguments(
			"ask",
			&json!({"questions": [
				{"id": "q1", "question": "Pick?", "options": [{"label": "A"}]},
				{"id": "q1", "question": "Again?", "options": [{"label": "B"}]}
			]}),
			&config
		)
		.is_err()
	);
	assert!(
		validate_tool_arguments(
			"ast_edit",
			&json!({"ops": [{"pat": "a", "out": "b"}], "paths": ["src"]}),
			&config
		)
		.is_ok()
	);
	assert!(
		validate_tool_arguments(
			"ast_edit",
			&json!({"ops": [{"pat": "a", "out": "b"}, {"pat": "a", "out": "c"}], "paths": ["src"]}),
			&config
		)
		.is_err()
	);
	assert!(
		validate_tool_arguments("ast_edit", &json!({"ops": [], "paths": ["src"]}), &config).is_err()
	);
	assert!(
		validate_tool_arguments("eval", &json!({"language": "py", "code": "1+1"}), &config).is_ok()
	);
	assert!(
		validate_tool_arguments("eval", &json!({"language": "js", "code": "1+1"}), &config).is_err()
	);
	assert!(validate_tool_arguments("eval", &json!({"code": "1+1"}), &config).is_err());
	assert!(
		validate_tool_arguments("eval", &json!({"language": "py", "code": "x", "bogus": 1}), &config)
			.is_err()
	);
	// Batch A parity: bash cwd accepted, pty/async true explicitly rejected.
	assert!(
		validate_tool_arguments("bash", &json!({"command": "pwd", "cwd": "sub"}), &config).is_ok()
	);
	assert!(
		validate_tool_arguments("bash", &json!({"command": "pwd", "cwd": "  "}), &config).is_err()
	);
	assert!(
		validate_tool_arguments("bash", &json!({"command": "pwd", "pty": false}), &config).is_ok()
	);
	assert!(
		validate_tool_arguments("bash", &json!({"command": "pwd", "pty": true}), &config)
			.expect_err("pty rejected")
			.message
			.contains("pty")
	);
	assert!(
		validate_tool_arguments("bash", &json!({"command": "pwd", "async": true}), &config)
			.expect_err("async rejected")
			.message
			.contains("async")
	);
	// Batch A parity: web_search OMP aliases accepted.
	assert!(
		validate_tool_arguments(
			"web_search",
			&json!({"query": "rust", "max_tokens": 100, "num_search_results": 3}),
			&config
		)
		.is_ok()
	);
	// Batch A parity: stray empty items on todo view tolerated (todo.ts:83-86).
	assert!(validate_tool_arguments("todo", &json!({"op": "view", "items": []}), &config).is_ok());
	assert!(
		validate_tool_arguments("todo", &json!({"op": "append", "items": []}), &config).is_err()
	);
	assert!(
		validate_tool_arguments(
			"eval",
			&json!({"language": "py", "code": "x", "timeout": 0}),
			&config
		)
		.is_ok()
	);
	// PR 2.3 D6: apply_patch canonical {input} + permanent
	// {patch} alias through the depth-0 dispatcher — exactly
	// one key (both, even equal, is an error), no unknowns,
	// size-capped; edit {input} validates syntactically (the
	// Hashline mode gate is an execute-time setting check).
	let patch = "*** Begin Patch\n*** Add File: a.txt\n+x\n*** End Patch";
	assert!(validate_tool_arguments("apply_patch", &json!({"input": patch}), &config).is_ok());
	assert!(validate_tool_arguments("apply_patch", &json!({"patch": patch}), &config).is_ok());
	assert!(
		validate_tool_arguments("apply_patch", &json!({"input": patch, "patch": patch}), &config)
			.is_err()
	);
	assert!(validate_tool_arguments("apply_patch", &json!({}), &config).is_err());
	assert!(
		validate_tool_arguments("apply_patch", &json!({"input": patch, "bogus": 1}), &config)
			.is_err()
	);
	assert!(
		validate_tool_arguments("edit", &json!({"input": "[a.txt#AB12]\nPUT 1.=1:\n+x\n"}), &config)
			.is_ok()
	);
}

#[test]
fn edit_context_extracts_three_lines_and_extends_closing_brackets() {
	let text = "zero\none\ntwo\nthree\nOLD\nfive\nsix\nseven\neight";
	let (before, after) = edit_context(text, "OLD");
	assert_eq!(before.as_deref(), Some("one\ntwo\nthree"));
	assert_eq!(after.as_deref(), Some("five\nsix\nseven"));

	let closing =
		"head1\nhead2\nhead3\nOLD\nafter1\nafter2\nafter3\n}\n]\n);\n;\n,\nafter_extra_stop\n}";
	let (before, after) = edit_context(closing, "OLD");
	assert_eq!(before.as_deref(), Some("head1\nhead2\nhead3"));
	assert_eq!(after.as_deref(), Some("after1\nafter2\nafter3\n}\n]\n);\n;"));

	let stopped = "first\nOLD\na\nb\nc\nnot-closing\n}";
	let (before, after) = edit_context(stopped, "OLD");
	assert_eq!(before.as_deref(), Some("first"));
	assert_eq!(after.as_deref(), Some("a\nb\nc"));

	let crlf = "one\r\nOLD\r\ntwo\r\n";
	let (before, after) = edit_context(crlf, "OLD");
	assert_eq!(before.as_deref(), Some("one"));
	assert_eq!(after.as_deref(), Some("two"));

	let multiline = "a\nold1\nold2\nb\n";
	let (before, after) = edit_context(multiline, "old1\nold2\n");
	assert_eq!(before.as_deref(), Some("a"));
	assert_eq!(after.as_deref(), Some("b"));

	let (before, after) = edit_context("OLD\nlast", "OLD");
	assert!(before.is_none());
	assert_eq!(after.as_deref(), Some("last"));

	let (before, after) = edit_context("first\nOLD", "OLD");
	assert_eq!(before.as_deref(), Some("first"));
	assert!(after.is_none());
}

use crate::{
	domain::{MessageRole, ModelInfo, ModelResponse, SessionHeader, SessionSummary},
	hooks::{GateHook, MutatorHook, ObserverHook, ToolGateEvent},
	ports::ShellOutput,
};

struct MemoryWriter {
	events: Arc<Mutex<Vec<JournalEvent>>>,
	seq:    u64,
}

#[async_trait::async_trait]
impl SessionWriter for MemoryWriter {
	async fn append(&mut self, kind: EventKind) -> Result<JournalEvent> {
		self.seq += 1;
		let event = JournalEvent {
			seq: self.seq,
			event_id: unique_id("ev"),
			ts: crate::domain::now_ms(),
			kind,
		};
		self.events.lock().expect("events").push(event.clone());
		Ok(event)
	}

	async fn flush(&mut self) -> Result<()> {
		Ok(())
	}

	async fn truncate_before(&mut self, seq: u64) -> Result<crate::ports::RewoundJournal> {
		let mut events = self.events.lock().expect("events");
		let (keep, text, prompt_id) = crate::ports::rewind_target(&events, seq)?;
		let kept: Vec<JournalEvent> = events[..keep].to_vec();
		events.truncate(keep);
		self.seq = kept.last().map_or(0, |event| event.seq);
		Ok(crate::ports::RewoundJournal { events: kept, text, prompt_id })
	}
}

#[derive(Default)]
struct MemorySessionLog {
	sessions:          Arc<Mutex<HashMap<String, (SessionHeader, Arc<Mutex<Vec<JournalEvent>>>)>>>,
	created:           Arc<Mutex<Vec<String>>>,
	created_workspace: Arc<Mutex<HashMap<String, String>>>,
	deleted:           Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl SessionLog for MemorySessionLog {
	async fn list(&self) -> Result<Vec<SessionSummary>> {
		Ok(self
			.sessions
			.lock()
			.expect("sessions")
			.values()
			.map(|(header, _)| SessionSummary {
				id:               header.session_id.clone(),
				created_at:       header.created_at,
				workspace:        header.workspace.clone(),
				title:            None,
				last_activity_at: None,
				file_size_bytes:  None,
				message_count:    None,
				model:            None,
				pinned:           false,
				archived:         false,
				fork_of:          None,
				last_turn_status: None,
				corrupt:          false,
			})
			.collect())
	}

	async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
		let header = SessionHeader::new(session_id, workspace);
		self
			.sessions
			.lock()
			.expect("sessions")
			.insert(session_id.to_string(), (header.clone(), Arc::new(Mutex::new(Vec::new()))));
		self
			.created
			.lock()
			.expect("created")
			.push(session_id.to_string());
		self
			.created_workspace
			.lock()
			.expect("created_workspace")
			.insert(session_id.to_string(), workspace.to_string());
		Ok(header)
	}

	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
		let (header, events) = {
			let sessions = self.sessions.lock().expect("sessions");
			let (header, events) = sessions
				.get(session_id)
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "session not found"))?;
			(header.clone(), Arc::clone(events))
		};
		let snapshot = events.lock().expect("events").clone();
		let seq = snapshot.len() as u64;
		Ok(OpenedSession {
			header,
			events: snapshot,
			writer: Box::new(MemoryWriter { events, seq }),
			corrupt: false,
		})
	}

	async fn delete(&self, session_id: &str) -> Result<()> {
		let removed = self.sessions.lock().expect("sessions").remove(session_id);
		if removed.is_some() {
			self
				.deleted
				.lock()
				.expect("deleted")
				.push(session_id.to_string());
		}
		removed
			.map(|_| ())
			.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "session not found"))
	}

	async fn fork(
		&self,
		source_session_id: &str,
		new_session_id: &str,
		at_seq: Option<u64>,
	) -> Result<SessionHeader> {
		let (header, events) = {
			let sessions = self.sessions.lock().expect("sessions");
			let (header, events) = sessions
				.get(source_session_id)
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "session not found"))?;
			(header.clone(), Arc::clone(events))
		};
		let prefix: Vec<JournalEvent> = events
			.lock()
			.expect("events")
			.iter()
			.filter(|event| at_seq.is_none_or(|seq| event.seq <= seq))
			.cloned()
			.collect();
		let last_seq = prefix.last().map_or(0, |event| event.seq);
		let header = SessionHeader::forked(
			new_session_id,
			header.workspace.clone(),
			source_session_id,
			last_seq,
		);
		self
			.sessions
			.lock()
			.expect("sessions")
			.insert(new_session_id.to_string(), (header.clone(), Arc::new(Mutex::new(prefix))));
		Ok(header)
	}
}

/// Owned snapshot of one `ModelRequest` as the gateway saw it, for
/// test assertions on what the turn loop actually sent.
#[derive(Debug, Clone)]
struct RecordedRequest {
	model:             String,
	messages:          Vec<Message>,
	system_messages:   Vec<Message>,
	tool_names:        Vec<String>,
	thinking_level:    Option<String>,
	max_output_tokens: Option<u64>,
}

/// One scripted gateway step for [`ScriptedModel::with_script`]:
/// emit deltas then succeed, fail before/after the first delta, or
/// stall until the stream is cancelled.
enum ScriptStep {
	Deltas { deltas: Vec<ModelDelta>, response: ModelResponse },
	FailBefore(ApiError),
	FailAfter { deltas: Vec<ModelDelta>, error: ApiError },
	Stall,
}

struct ScriptedModel {
	responses: Mutex<std::collections::VecDeque<ModelResponse>>,
	requests:  Arc<Mutex<Vec<Vec<Message>>>>,
	recorded:  Arc<Mutex<Vec<RecordedRequest>>>,
	script:    Mutex<std::collections::VecDeque<ScriptStep>>,
}

impl ScriptedModel {
	fn with_script(steps: Vec<ScriptStep>) -> Self {
		Self {
			responses: Mutex::new(std::collections::VecDeque::new()),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(steps.into()),
		}
	}
}

#[async_trait::async_trait]
impl ModelGateway for ScriptedModel {
	async fn stream(
		&self,
		request: ModelRequest,
		cancel: CancelSignal,
		on_delta: DeltaCallback,
	) -> Result<ModelResponse> {
		let messages = request.materialized_messages();
		self
			.requests
			.lock()
			.expect("requests")
			.push(messages.clone());
		self
			.recorded
			.lock()
			.expect("recorded")
			.push(RecordedRequest {
				model: request.model.clone(),
				messages,
				system_messages: request.system_messages.clone(),
				tool_names: request.tools.iter().map(|tool| tool.name.clone()).collect(),
				thinking_level: request.thinking_level.clone(),
				max_output_tokens: request.max_output_tokens,
			});
		let step = self.script.lock().expect("script").pop_front();
		match step {
			Some(ScriptStep::Deltas { deltas, response }) => {
				for delta in deltas {
					on_delta(delta);
				}
				Ok(response)
			},
			Some(ScriptStep::FailBefore(error)) => Err(error),
			Some(ScriptStep::FailAfter { deltas, error }) => {
				for delta in deltas {
					on_delta(delta);
				}
				Err(error)
			},
			Some(ScriptStep::Stall) => {
				let mut cancel = cancel;
				crate::ports::wait_cancelled(&mut cancel).await;
				Err(ApiError::new(ErrorCode::Cancelled, "scripted stall cancelled"))
			},
			None => Ok(self
				.responses
				.lock()
				.expect("responses")
				.pop_front()
				.unwrap_or(ModelResponse {
					text:          String::new(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				})),
		}
	}

	async fn list_models(&self) -> Result<Vec<ModelInfo>> {
		Ok(Vec::new())
	}
}

#[derive(Default)]
struct MemoryWorkspace {
	files:          Mutex<HashMap<String, String>>,
	external:       Vec<(String, String)>,
	write_failures: Arc<Mutex<std::collections::HashSet<String>>>,
	removed_files:  Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl Workspace for MemoryWorkspace {
	async fn read_text(
		&self,
		path: &str,
		offset: Option<i64>,
		limit: Option<usize>,
	) -> Result<String> {
		let text = self
			.files
			.lock()
			.expect("files")
			.get(path)
			.cloned()
			.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
		// Same 1-based window semantics as the production Android
		// workspace (shared helper): offset 1 = first line,
		// negative = tail, 0 / negative+limit / limit 0 = error.
		crate::ports::slice_read_text(&text, offset, limit)
	}

	async fn write_text(&self, path: &str, content: &str) -> Result<()> {
		if self.write_failures.lock().expect("failures").contains(path) {
			return Err(ApiError::internal("injected write failure"));
		}
		self
			.files
			.lock()
			.expect("files")
			.insert(path.to_string(), content.to_string());
		Ok(())
	}

	async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()> {
		let mut text = {
			self
				.files
				.lock()
				.expect("files")
				.get(path)
				.cloned()
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?
		};
		if text.matches(old).count() != 1 {
			return Err(ApiError::invalid_request("expected exactly one match"));
		}
		text = text.replacen(old, new, 1);
		self
			.files
			.lock()
			.expect("files")
			.insert(path.to_string(), text);
		Ok(())
	}

	async fn external_context_files(&self) -> Vec<(String, String)> {
		self.external.clone()
	}

	fn temp_dir(&self) -> Option<&std::path::Path> {
		Some(std::path::Path::new(".aragent-tmp"))
	}

	async fn remove_file(&self, rel: &str) -> Result<()> {
		self
			.removed_files
			.lock()
			.expect("removed")
			.push(rel.to_string());
		self.files.lock().expect("files").remove(rel);
		Ok(())
	}
}

#[tokio::test]
async fn memory_workspace_matches_production_read_windows() {
	let mut files = HashMap::new();
	files.insert("lines.txt".to_string(), "a\r\n\r\nb\nc\n".to_string());
	let workspace = MemoryWorkspace {
		files:          Mutex::new(files),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::new(Mutex::new(Vec::new())),
	};
	// 1-based, byte-faithful (CRLF + trailing newline survive).
	assert_eq!(
		workspace
			.read_text("lines.txt", Some(1), None)
			.await
			.expect("offset 1"),
		"a\r\n\r\nb\nc\n"
	);
	assert_eq!(
		workspace
			.read_text("lines.txt", Some(2), Some(2))
			.await
			.expect("window"),
		"\r\nb\n"
	);
	// Negative without limit = tail; clamped to the whole file.
	assert_eq!(
		workspace
			.read_text("lines.txt", Some(-2), None)
			.await
			.expect("tail"),
		"b\nc\n"
	);
	assert_eq!(
		workspace
			.read_text("lines.txt", Some(-99), None)
			.await
			.expect("tail clamp"),
		"a\r\n\r\nb\nc\n"
	);
	// Invalid windows error instead of silently reinterpreting.
	for (offset, limit) in [(Some(0), None), (Some(-1), Some(1)), (Some(1), Some(0))] {
		assert!(
			workspace
				.read_text("lines.txt", offset, limit)
				.await
				.is_err(),
			"offset={offset:?} limit={limit:?}"
		);
	}
	// Beyond EOF mirrors the production message.
	assert_eq!(
		workspace
			.read_text("lines.txt", Some(5), None)
			.await
			.expect("beyond EOF"),
		"Line 5 is beyond end of file (4 lines total). Use :1 to read from the start, or :4 to read \
		 the last line."
	);
}

struct MemoryShell;

#[async_trait::async_trait]
impl Shell for MemoryShell {
	async fn exec(
		&self,
		_command: &str,
		_timeout: Option<std::time::Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		Ok(ShellOutput {
			stdout:    String::new(),
			stderr:    String::new(),
			exit_code: Some(0),
			truncated: false,
			timed_out: false,
			cancelled: false,
		})
	}
}

/// Shell double that reports two progress chunks through the
/// streaming port and returns the same text as final output.
struct ProgressShell;

#[async_trait::async_trait]
impl Shell for ProgressShell {
	async fn exec(
		&self,
		_command: &str,
		_timeout: Option<std::time::Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		Ok(ShellOutput {
			stdout:    "hello".to_string(),
			stderr:    String::new(),
			exit_code: Some(0),
			truncated: false,
			timed_out: false,
			cancelled: false,
		})
	}

	async fn exec_with_progress(
		&self,
		_command: &str,
		_cwd: Option<&str>,
		_timeout: Option<std::time::Duration>,
		_cancel: CancelSignal,
		on_progress: Option<ShellProgressCallback>,
	) -> Result<ShellOutput> {
		if let Some(on_progress) = on_progress {
			on_progress("hel".to_string());
			on_progress("lo".to_string());
		}
		Ok(ShellOutput {
			stdout:    "hello".to_string(),
			stderr:    String::new(),
			exit_code: Some(0),
			truncated: false,
			timed_out: false,
			cancelled: false,
		})
	}
}

/// In-memory [`FileSearch`] double for execute tests: a deliberately tiny
/// glob/substring matcher over a fixed file map (the real walker, regex
/// and tree-sitter semantics live in the android adapter).
#[derive(Default)]
struct MemoryFileSearch {
	files: Mutex<HashMap<String, String>>,
}

fn memory_glob_match(pattern: &str, path: &str) -> bool {
	// Tiny recursive matcher supporting `**`, `*` and `?` for tests.
	if pattern.is_empty() {
		return path.is_empty();
	}
	if let Some(rest) = pattern.strip_prefix("**/") {
		return memory_glob_match(rest, path)
			|| path
				.split_once('/')
				.is_some_and(|(_, tail)| memory_glob_match(pattern, tail));
	}
	if pattern == "**" {
		return true;
	}
	if let Some(rest) = pattern.strip_prefix('*') {
		if rest.is_empty() {
			return !path.contains('/');
		}
		return (0..=path.len()).any(|end| {
			path.is_char_boundary(end)
				&& !path[..end].contains('/')
				&& memory_glob_match(rest, &path[end..])
		});
	}
	let mut chars = pattern.chars();
	match chars.next() {
		Some('?') => {
			!path.is_empty()
				&& path.chars().next().is_some_and(|c| c != '/')
				&& path
					.char_indices()
					.nth(1)
					.is_some_and(|(i, _)| memory_glob_match(chars.as_str(), &path[i..]))
		},
		Some(expected) => {
			path.starts_with(expected)
				&& memory_glob_match(chars.as_str(), &path[expected.len_utf8()..])
		},
		None => path.is_empty(),
	}
}

#[async_trait::async_trait]
impl FileSearch for MemoryFileSearch {
	async fn list_files(
		&self,
		pattern: Option<&str>,
		sub_path: Option<&str>,
		_hidden: bool,
		_gitignore: bool,
		limit: usize,
		_cancel: CancelSignal,
	) -> Result<GlobOutput> {
		let prefix = sub_path.filter(|path| !path.is_empty());
		let mut paths: Vec<String> = self
			.files
			.lock()
			.expect("files")
			.keys()
			.filter(|path| prefix.is_none_or(|base| path.starts_with(base)))
			.cloned()
			.collect();
		paths.sort();
		if let Some(pattern) = pattern {
			paths.retain(|path| {
				let relative = prefix
					.and_then(|base| {
						path
							.strip_prefix(base)
							.and_then(|rest| rest.strip_prefix('/'))
					})
					.unwrap_or(path.as_str());
				memory_glob_match(pattern, relative)
			});
		}
		paths.truncate(limit);
		Ok(GlobOutput { paths })
	}

	async fn grep_text(&self, request: &GrepRequest, _cancel: CancelSignal) -> Result<GrepOutput> {
		let files = self.files.lock().expect("files");
		let mut paths: Vec<&String> = files.keys().collect();
		paths.sort();
		let mut output = String::new();
		let mut matches = 0usize;
		let mut matching_files = 0usize;
		let mut files_searched = 0usize;
		let mut remaining_skip = request.skip;
		for path in paths {
			if matches >= request.limit {
				break;
			}
			if request
				.sub_path
				.as_deref()
				.is_some_and(|base| !path.starts_with(base))
			{
				continue;
			}
			files_searched += 1;
			let text = &files[path];
			let lines: Vec<&str> = text.lines().collect();
			let mut matched_indexes: Vec<usize> = Vec::new();
			for (index, line) in lines.iter().enumerate() {
				let matched = if request.case_sensitive {
					line.contains(request.pattern.as_str())
				} else {
					line
						.to_lowercase()
						.contains(&request.pattern.to_lowercase())
				};
				if matched {
					matched_indexes.push(index);
				}
			}
			if matched_indexes.is_empty() {
				continue;
			}
			matching_files += 1;
			if remaining_skip > 0 {
				remaining_skip -= 1;
				continue;
			}
			for &index in &matched_indexes {
				if matches >= request.limit {
					break;
				}
				let start = index.saturating_sub(request.context);
				let end = (index + request.context + 1).min(lines.len());
				for ctx_index in start..end {
					let marker = if ctx_index == index { ':' } else { '-' };
					output.push_str(&format!(
						"{path}:{}{marker} {}\n",
						ctx_index + 1,
						lines[ctx_index].trim()
					));
					if ctx_index == index {
						matches += 1;
					}
				}
			}
		}
		Ok(GrepOutput {
			text: if matches == 0 {
				String::new()
			} else {
				output.trim_end_matches('\n').to_string()
			},
			matches,
			matching_files,
			files_searched,
			..GrepOutput::default()
		})
	}

	async fn ast_grep_text(
		&self,
		pat: &str,
		sub_path: Option<&str>,
		skip: usize,
		limit: usize,
		_cancel: CancelSignal,
	) -> Result<AstGrepOutput> {
		let files = self.files.lock().expect("files");
		let mut paths: Vec<&String> = files.keys().collect();
		paths.sort();
		let mut hits: Vec<String> = Vec::new();
		let mut files_searched = 0usize;
		for path in paths {
			if sub_path.is_some_and(|base| !path.starts_with(base)) {
				continue;
			}
			files_searched += 1;
			for (index, line) in files[path].lines().enumerate() {
				if line.contains(pat) {
					hits.push(format!("{path}:\n*{}|{}", index + 1, line.trim()));
				}
			}
		}
		let total_matches = hits.len();
		let visible: Vec<String> = hits.into_iter().skip(skip).take(limit).collect();
		let matches_returned = visible.len();
		Ok(AstGrepOutput {
			text: visible.join("\n"),
			total_matches,
			matches_returned,
			files_searched,
			limit_reached: total_matches > skip.saturating_add(limit),
			..AstGrepOutput::default()
		})
	}

	// Test double only: literal pat->out replacement stands in for the
	// host's tree-sitter rewrite (real semantics live in the android
	// adapter over pi_ast::ops::rewrite_source).
	async fn ast_edit_preview(
		&self,
		ops: &[(String, String)],
		paths: &[String],
		_cancel: CancelSignal,
	) -> Result<crate::ports::AstEditPreview> {
		let files = self.files.lock().expect("files");
		let mut preview = crate::ports::AstEditPreview { files_searched: 0, ..Default::default() };
		for path in files.keys().cloned().collect::<Vec<_>>() {
			if !paths
				.iter()
				.any(|p| path == *p || path.starts_with(&format!("{p}/")))
			{
				continue;
			}
			preview.files_searched += 1;
			let before = files[&path].clone();
			let mut after = before.clone();
			let mut replacements = 0u32;
			for (pat, out) in ops {
				let count = after.matches(pat.as_str()).count() as u32;
				replacements += count;
				after = after.replace(pat.as_str(), out);
			}
			if after != before {
				preview.files.push(crate::ports::AstEditFilePreview {
					path: path.clone(),
					before_hash: stable_text_hash(&before),
					before,
					after,
					replacements,
				});
			}
		}
		preview.files.sort_by(|a, b| a.path.cmp(&b.path));
		Ok(preview)
	}
}

struct AllowPolicy;

impl Policy for AllowPolicy {
	fn evaluate(&self, _tool: &str, _args: &serde_json::Value) -> crate::policy::PolicyAction {
		crate::policy::PolicyAction::Allow
	}
}

struct AllowApproval;

#[async_trait::async_trait]
impl ApprovalPort for AllowApproval {
	async fn request(&self, _prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
		ApprovalDecision::Allow
	}

	fn respond(&self, _request_id: &str, _allow: bool) -> Result<()> {
		Ok(())
	}

	fn set_foreground(&self, _active: bool) {}
}

struct RecordingSink {
	events: Arc<Mutex<Vec<AgentEvent>>>,
}

impl EventSink for RecordingSink {
	fn emit(&self, event: AgentEvent) {
		self.events.lock().expect("events").push(event);
	}
}

struct RecordingShell {
	commands: Arc<Mutex<Vec<(String, Option<String>, Option<Duration>)>>>,
}

#[async_trait::async_trait]
impl Shell for RecordingShell {
	async fn exec(
		&self,
		command: &str,
		timeout: Option<Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		self.record(command, None, timeout);
		Ok(Self::ok_output())
	}

	async fn exec_with_progress(
		&self,
		command: &str,
		cwd: Option<&str>,
		timeout: Option<Duration>,
		_cancel: CancelSignal,
		_on_progress: Option<ShellProgressCallback>,
	) -> Result<ShellOutput> {
		self.record(command, cwd, timeout);
		Ok(Self::ok_output())
	}
}

impl RecordingShell {
	fn record(&self, command: &str, cwd: Option<&str>, timeout: Option<Duration>) {
		self.commands.lock().expect("commands").push((
			command.to_string(),
			cwd.map(str::to_string),
			timeout,
		));
	}

	fn ok_output() -> ShellOutput {
		ShellOutput {
			stdout:    "ok".to_string(),
			stderr:    String::new(),
			exit_code: Some(0),
			truncated: false,
			timed_out: false,
			cancelled: false,
		}
	}
}

/// Shell double returning one canned outcome (bash/eval notice tests).
struct CannedShell {
	stdout:    &'static str,
	exit_code: Option<i32>,
	timed_out: bool,
}

#[async_trait::async_trait]
impl Shell for CannedShell {
	async fn exec(
		&self,
		_command: &str,
		_timeout: Option<Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		Ok(ShellOutput {
			stdout:    self.stdout.to_string(),
			stderr:    String::new(),
			exit_code: self.exit_code,
			truncated: false,
			timed_out: self.timed_out,
			cancelled: false,
		})
	}
}

/// Shell double that flips the turn cancel signal mid-exec and
/// errors, mirroring a user cancel during a running eval cell.
struct CancelFlipShell {
	flip: watch::Sender<bool>,
}

#[async_trait::async_trait]
impl Shell for CancelFlipShell {
	async fn exec(
		&self,
		_command: &str,
		_timeout: Option<Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		let _ = self.flip.send(true);
		Err(ApiError::cancelled())
	}
}

struct RecordingWebSearch {
	limits: Arc<Mutex<Vec<usize>>>,
}

#[async_trait::async_trait]
impl WebSearchPort for RecordingWebSearch {
	async fn search(&self, request: &WebSearchRequest, _cancel: CancelSignal) -> Result<String> {
		self.limits.lock().expect("limits").push(request.limit);
		Ok("results".to_string())
	}
}

fn batch_a_actor(
	workspace: Arc<MemoryWorkspace>,
	shell: Arc<dyn Shell>,
	file_search: Arc<MemoryFileSearch>,
) -> SessionActor {
	SessionActor::new(
		"s-batch-a".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: Arc::new(Mutex::new(Vec::new())), seq: 0 }),
		Vec::new(),
		HashMap::new(),
		None,
		Vec::new(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(std::collections::VecDeque::new()),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		workspace,
		"test".to_string(),
		shell,
		file_search,
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	)
}

/// Session-scoped policy keyed by tool name, for xd:// gate tests.
struct NamedPolicy(&'static str, PolicyAction);

impl Policy for NamedPolicy {
	fn evaluate(&self, tool: &str, _args: &Value) -> PolicyAction {
		if tool == self.0 {
			self.1
		} else {
			PolicyAction::Allow
		}
	}
}

/// Approval port that records every prompt and answers from a
/// shared, test-switchable decision.
struct RecordingApproval {
	prompts:  Arc<Mutex<Vec<ApprovalPrompt>>>,
	decision: Arc<Mutex<ApprovalDecision>>,
}

#[async_trait::async_trait]
impl ApprovalPort for RecordingApproval {
	async fn request(&self, prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
		let decision = *self.decision.lock().expect("decision");
		self.prompts.lock().expect("prompts").push(prompt);
		decision
	}

	fn respond(&self, _request_id: &str, _allow: bool) -> Result<()> {
		Ok(())
	}

	fn set_foreground(&self, _active: bool) {}
}

fn xd_actor(policy: Arc<dyn Policy>, approval: Arc<dyn ApprovalPort>) -> SessionActor {
	let initial: HashMap<String, String> = [("a.txt".to_string(), "foo".to_string())]
		.into_iter()
		.collect();
	let mut actor = batch_a_actor(
		Arc::new(MemoryWorkspace {
			files:          Mutex::new(initial.clone()),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::new(Mutex::new(Vec::new())),
		}),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch { files: Mutex::new(initial) }),
	);
	actor.policy = policy;
	actor.approval = approval;
	actor
}

#[tokio::test]
async fn xd_dispatch_denied_bash_is_blocked_before_execution() {
	let mut actor =
		xd_actor(Arc::new(NamedPolicy("bash", PolicyAction::Deny)), Arc::new(AllowApproval));
	let (_tx, cancel) = watch::channel(false);
	let error = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://bash", "content": "{\"command\": \"echo hi\"}"}),
			&cancel,
			"",
		)
		.await
		.expect_err("policy-denied nested bash must fail");
	assert_eq!(error.code, ErrorCode::Denied, "denied nested bash: {error:?}");
}

#[tokio::test]
async fn xd_dispatch_ask_requires_approval_and_allow_passes() {
	let prompts = Arc::new(Mutex::new(Vec::new()));
	let decision = Arc::new(Mutex::new(ApprovalDecision::Allow));
	let mut actor = xd_actor(
		Arc::new(NamedPolicy("bash", PolicyAction::Ask)),
		Arc::new(RecordingApproval {
			prompts:  Arc::clone(&prompts),
			decision: Arc::clone(&decision),
		}),
	);
	let (_tx, cancel) = watch::channel(false);
	let call = json!({"path": "xd://bash", "content": "{\"command\": \"echo hi\"}"});
	// Validate runs before the gate, so an invalid nested call
	// never reaches the approval port.
	let invalid = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://bash", "content": "{\"bogus\": 1}"}),
			&cancel,
			"",
		)
		.await;
	assert!(invalid.is_err(), "invalid nested bash args rejected: {invalid:?}");
	assert!(prompts.lock().expect("prompts").is_empty(), "no approval for invalid args");
	// Approval allowed: the nested bash executes and the port saw
	// exactly the nested (bash) prompt, not the outer write.
	let allowed = actor
		.execute_tool_inner("write", &call, &cancel, "outer-call-1")
		.await
		.expect("ask+allow");
	assert!(allowed.ok, "approved nested bash runs: {allowed:?}");
	{
		let seen = prompts.lock().expect("prompts");
		assert_eq!(seen.len(), 1, "one approval prompt: {seen:?}");
		assert_eq!(seen[0].session_id, "s-batch-a", "prompt session: {seen:?}");
		assert_eq!(seen[0].call_id, "outer-call-1", "prompt call id: {seen:?}");
		assert_eq!(seen[0].summary, "bash echo hi", "prompt summary: {seen:?}");
		assert_eq!(seen[0].arguments, json!({"command": "echo hi"}), "prompt arguments: {seen:?}");
		assert_eq!(seen[0].tool, "bash");
	}
	// Approval denied: the nested call is blocked.
	*decision.lock().expect("decision") = ApprovalDecision::Deny;
	let error = actor
		.execute_tool_inner("write", &call, &cancel, "")
		.await
		.expect_err("approval-denied nested bash must fail");
	assert_eq!(error.code, ErrorCode::Denied, "approval denied: {error:?}");
	assert_eq!(prompts.lock().expect("prompts").len(), 2);
	// Approval cancelled: the nested call fails as Cancelled, not Denied.
	*decision.lock().expect("decision") = ApprovalDecision::Cancelled;
	let cancelled = actor
		.execute_tool_inner("write", &call, &cancel, "outer-call-1")
		.await
		.expect_err("cancelled approval must fail the nested call");
	assert_eq!(cancelled.code, ErrorCode::Cancelled, "approval cancelled: {cancelled:?}");
	assert_eq!(prompts.lock().expect("prompts").len(), 3);
}

#[tokio::test]
async fn xd_dispatch_allow_passes_and_resolve_skips_invoker() {
	// Allow: nested bash executes under AllowPolicy.
	let mut actor = xd_actor(Arc::new(AllowPolicy), Arc::new(AllowApproval));
	let (_tx, cancel) = watch::channel(false);
	let allowed = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://bash", "content": "{\"command\": \"echo hi\"}"}),
			&cancel,
			"",
		)
		.await
		.expect("allowed nested bash");
	assert!(allowed.ok, "allowed nested bash runs: {allowed:?}");
	// Direct device handling: xd://resolve never reaches the
	// nested invoker, so a deny-everything policy (which gates
	// nested targets) cannot block resolving an already-staged
	// preview the outer write call was allowed to perform.
	struct DenyAll;
	impl Policy for DenyAll {
		fn evaluate(&self, _tool: &str, _args: &Value) -> PolicyAction {
			PolicyAction::Deny
		}
	}
	// Stage directly (execute_tool_inner has no gate; staging is
	// the depth-0 ast_edit call the gate would have vetted).
	actor
		.execute_tool_inner(
			"ast_edit",
			&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt"]}),
			&cancel,
			"",
		)
		.await
		.expect("stage preview");
	actor.policy = Arc::new(DenyAll);
	let resolved = actor
		.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "why"}), &cancel, "")
		.await
		.expect("resolve handled directly by write tool");
	assert!(resolved.ok, "resolve succeeds despite deny-all: {resolved:?}");
}

#[tokio::test]
async fn xd_dispatch_deny_all_blocks_nested_ast_edit_ops() {
	struct DenyAll;
	impl Policy for DenyAll {
		fn evaluate(&self, _tool: &str, _args: &Value) -> PolicyAction {
			PolicyAction::Deny
		}
	}
	let prompts = Arc::new(Mutex::new(Vec::new()));
	let mut actor = xd_actor(
		Arc::new(DenyAll),
		Arc::new(RecordingApproval {
			prompts:  Arc::clone(&prompts),
			decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
		}),
	);
	let (_tx, cancel) = watch::channel(false);
	// The nested `ops` form goes through the invoker gate: under
	// DenyAll it is blocked before anything is staged. (There is
	// no `op` form anymore; xd://resolve is handled directly by
	// the write tool and never arrives here.)
	let error = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://ast_edit", "content": "{\"ops\":[{\"pat\":\"foo\",\"out\":\"bar\"}],\"paths\":[\"a.txt\"]}"}),
			&cancel,
			"",
		)
		.await
		.expect_err("deny-all must block nested ast_edit ops");
	assert_eq!(error.code, ErrorCode::Denied, "denied nested ast_edit: {error:?}");
	assert!(actor.staging_store.is_empty(), "denied ast_edit stages nothing");
	// The removed internal `op` form fails ast_edit's closed
	// schema validation (unknown key) before staging anything.
	let error = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://ast_edit", "content": "{\"op\":\"bogus\",\"reason\":\"x\"}"}),
			&cancel,
			"",
		)
		.await
		.expect_err("non-resolve op must not stage");
	assert_eq!(error.code, ErrorCode::InvalidRequest, "non-resolve op rejected: {error:?}");
	assert!(actor.staging_store.is_empty(), "op-form ast_edit stages nothing");
	assert!(prompts.lock().expect("prompts").is_empty(), "deny policy never prompts");
}

#[tokio::test]
async fn context_window_warms_up_from_gateway_without_models_list() {
	struct WindowModel;
	#[async_trait::async_trait]
	impl ModelGateway for WindowModel {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			Ok(ModelResponse {
				text:          String::new(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}

		fn known_model_windows(&self) -> HashMap<String, u64> {
			[("warmed".to_string(), 1000)].into_iter().collect()
		}
	}
	let mut actor = xd_actor(Arc::new(AllowPolicy), Arc::new(AllowApproval));
	actor.model = Arc::new(WindowModel);
	// No models.list RPC populated the shared cache; the window
	// comes solely from the gateway's warmed-up knowledge.
	assert!(actor.model_windows.read().expect("windows").is_empty());
	let usage = ModelUsage { input_tokens: Some(500), ..ModelUsage::default() };
	let context = actor
		.context_for_usage(&usage, Some("warmed"))
		.expect("context with warmed window");
	assert_eq!(context.window, Some(1000));
	assert_eq!(context.percent, Some(50));
}

#[tokio::test]
async fn ast_edit_queue_newest_first_reject_empty_and_retain_failed() {
	let initial: HashMap<String, String> =
		[("a.txt".to_string(), "foo".to_string()), ("b.txt".to_string(), "baz".to_string())]
			.into_iter()
			.collect();
	let workspace = Arc::new(MemoryWorkspace {
		files:          Mutex::new(initial.clone()),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::new(Mutex::new(Vec::new())),
	});
	let file_search = Arc::new(MemoryFileSearch { files: Mutex::new(initial) });
	let mut actor = batch_a_actor(workspace.clone(), Arc::new(MemoryShell), file_search.clone());
	let (_tx, cancel) = watch::channel(false);
	let stage = |pat: &str, out: &str, path: &str| json!({"ops": [{"pat": pat, "out": out}], "paths": [path]});
	actor
		.execute_tool_inner("ast_edit", &stage("foo", "bar", "a.txt"), &cancel, "")
		.await
		.expect("stage a");
	actor
		.execute_tool_inner("ast_edit", &stage("baz", "qux", "b.txt"), &cancel, "")
		.await
		.expect("stage b");
	assert_eq!(actor.staging_store.len(), 2);
	// Resolve applies the newest (b) first, not the oldest staged (a).
	let resolved = actor
		.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "why"}), &cancel, "")
		.await
		.expect("resolve");
	assert!(resolved.ok, "resolve ok: {resolved:?}");
	assert_eq!(workspace.files.lock().expect("files")["b.txt"], "qux");
	assert_eq!(workspace.files.lock().expect("files")["a.txt"], "foo", "older preview still staged");
	assert_eq!(actor.staging_store.len(), 1);
	let rejected = actor
		.execute_tool_inner("write", &json!({"path": "xd://reject", "content": "no"}), &cancel, "")
		.await
		.expect("reject");
	assert!(rejected.ok);
	assert_eq!(actor.staging_store.len(), 0);
	// Reject with an empty queue succeeds (legacy pending.rs).
	let rejected_empty = actor
		.execute_tool_inner("write", &json!({"path": "xd://reject", "content": ""}), &cancel, "")
		.await
		.expect("reject empty");
	assert!(rejected_empty.ok, "reject-empty succeeds: {rejected_empty:?}");
	assert!(
		rejected_empty
			.content
			.expect("content")
			.contains("Nothing to reject")
	);
	// A failed file stays pending (only the failed remainder).
	{
		let mut ws_files = workspace.files.lock().expect("files");
		ws_files.insert("a.txt".to_string(), "foo".to_string());
		ws_files.insert("b.txt".to_string(), "foo".to_string());
	}
	{
		let mut fs_files = file_search.files.lock().expect("files");
		fs_files.insert("a.txt".to_string(), "foo".to_string());
		fs_files.insert("b.txt".to_string(), "foo".to_string());
	}
	workspace
		.write_failures
		.lock()
		.expect("failures")
		.insert("b.txt".to_string());
	actor
		.execute_tool_inner(
			"ast_edit",
			&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt", "b.txt"]}),
			&cancel,
			"",
		)
		.await
		.expect("stage both");
	let partial = actor
		.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "why"}), &cancel, "")
		.await
		.expect("partial resolve");
	assert!(!partial.ok, "partial apply fails: {partial:?}");
	assert_eq!(workspace.files.lock().expect("files")["a.txt"], "bar");
	assert_eq!(workspace.files.lock().expect("files")["b.txt"], "foo");
	assert_eq!(actor.staging_store.len(), 1, "failed preview retained");
	assert_eq!(actor.staging_store.snapshot()[0].files.len(), 1, "only failed file retained");
	assert_eq!(actor.staging_store.snapshot()[0].files[0].path, "b.txt");
	workspace.write_failures.lock().expect("failures").clear();
	let retried = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://resolve", "content": "again"}),
			&cancel,
			"",
		)
		.await
		.expect("retry resolve");
	assert!(retried.ok, "retry ok: {retried:?}");
	assert_eq!(workspace.files.lock().expect("files")["b.txt"], "bar");
	assert!(actor.staging_store.is_empty());
}

#[tokio::test]
async fn staging_store_cap_four_evicts_oldest_and_generation_grows() {
	let initial: HashMap<String, String> = [("a.txt".to_string(), "foo".to_string())]
		.into_iter()
		.collect();
	let workspace = Arc::new(MemoryWorkspace {
		files:          Mutex::new(initial.clone()),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::new(Mutex::new(Vec::new())),
	});
	let file_search = Arc::new(MemoryFileSearch { files: Mutex::new(initial) });
	let mut actor = batch_a_actor(workspace.clone(), Arc::new(MemoryShell), file_search);
	let (_tx, cancel) = watch::channel(false);
	assert_eq!(actor.staging_store.generation(), 0, "fresh actor store starts at 0");
	for _ in 0..5 {
		actor
			.execute_tool_inner(
				"ast_edit",
				&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt"]}),
				&cancel,
				"",
			)
			.await
			.expect("stage preview");
	}
	assert_eq!(actor.staging_store.len(), 4, "cap 4 after five stages");
	assert_eq!(actor.staging_store.generation(), 5, "each stage bumps generation");
	let generations: Vec<u64> = actor
		.staging_store
		.snapshot()
		.iter()
		.map(|batch| batch.generation)
		.collect();
	assert_eq!(generations, [2, 3, 4, 5], "oldest (generation 1) evicted");
	// Reject pops the newest and bumps; resolve applies the next
	// newest (still fresh: staging never wrote) and bumps again.
	let rejected = actor
		.execute_tool_inner("write", &json!({"path": "xd://reject", "content": "no"}), &cancel, "")
		.await
		.expect("reject newest");
	assert!(rejected.ok, "reject ok: {rejected:?}");
	assert_eq!(actor.staging_store.generation(), 6, "reject pop bumps generation");
	assert_eq!(actor.staging_store.len(), 3);
	let resolved = actor
		.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "go"}), &cancel, "")
		.await
		.expect("resolve newest remaining");
	assert!(resolved.ok, "resolve ok: {resolved:?}");
	assert_eq!(actor.staging_store.generation(), 7, "resolve finish bumps generation");
	assert_eq!(actor.staging_store.len(), 2);
	assert_eq!(workspace.files.lock().expect("files")["a.txt"], "bar");
}

struct RecordingGit {
	created:      Mutex<Vec<(String, u64)>>,
	restored:     Mutex<Vec<(String, u64)>>,
	fail_create:  bool,
	fail_restore: bool,
}

impl RecordingGit {
	fn new() -> Self {
		Self {
			created:      Mutex::new(Vec::new()),
			restored:     Mutex::new(Vec::new()),
			fail_create:  false,
			fail_restore: false,
		}
	}
}

#[async_trait::async_trait]
impl GitPort for RecordingGit {
	async fn repo_info(&self) -> Result<Option<crate::ports::RepoInfo>> {
		panic!("unused in checkpoint tests")
	}

	async fn status(&self) -> Result<crate::ports::RepoStatus> {
		panic!("unused in checkpoint tests")
	}

	async fn diff(&self, _request: &crate::ports::GitDiffRequest) -> Result<String> {
		panic!("unused in checkpoint tests")
	}

	async fn log(
		&self,
		_request: &crate::ports::GitLogRequest,
	) -> Result<Vec<crate::ports::GitCommit>> {
		panic!("unused in checkpoint tests")
	}

	async fn read_blob(&self, _rev: &str, _path: &str) -> Result<Vec<u8>> {
		panic!("unused in checkpoint tests")
	}

	async fn tracked_and_changed_files(&self) -> Result<Vec<String>> {
		panic!("unused in checkpoint tests")
	}

	async fn create_checkpoint(&self, checkpoint: &CheckpointRef) -> Result<()> {
		self
			.created
			.lock()
			.expect("created")
			.push((checkpoint.session_id.clone(), checkpoint.turn_seq));
		if self.fail_create {
			return Err(ApiError::internal("injected checkpoint failure"));
		}
		Ok(())
	}

	async fn restore_checkpoint(&self, checkpoint: &CheckpointRef) -> Result<()> {
		self
			.restored
			.lock()
			.expect("restored")
			.push((checkpoint.session_id.clone(), checkpoint.turn_seq));
		if self.fail_restore {
			return Err(ApiError::internal("injected restore failure"));
		}
		Ok(())
	}
}

#[tokio::test]
async fn rewind_clears_staging_store_and_hashline_registers() {
	let events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = SessionActor::new(
		"s-rewind-staging".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: Arc::clone(&events), seq: 0 }),
		Vec::new(),
		HashMap::new(),
		None,
		Vec::new(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(std::collections::VecDeque::new()),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		"test".to_string(),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	);
	actor
		.writer
		.append(EventKind::UserMessage {
			turn_id: "t1".to_string(),
			data:    UserMessageData {
				text:        "hello".to_string(),
				prompt_id:   Some("p1".to_string()),
				attachments: Vec::new(),
			},
		})
		.await
		.expect("append user event");
	actor
		.staging_store
		.stage("label".to_string(), vec![crate::tools::ByteEdit {
			path:         "a.txt".to_string(),
			base_hash:    crate::ports::stable_text_hash("foo"),
			before:       "foo".to_string(),
			after:        "bar".to_string(),
			replacements: 1,
		}]);
	actor
		.hashline_registers
		.lock()
		.expect("registers")
		.insert("x".to_string(), vec!["line".to_string()]);
	actor
		.snapshots
		.record("a.txt", "foo", None)
		.expect("snapshot recorded");
	assert!(actor.snapshots.head("a.txt").is_some(), "snapshot store seeded");
	let git = Arc::new(RecordingGit::new());
	actor.git = git.clone();
	assert_eq!(actor.staging_store.len(), 1);
	let generation_before = actor.staging_store.generation();
	let text = actor
		.apply_rewind(1)
		.await
		.expect("rewind to the user message");
	assert_eq!(text, "hello");
	assert!(actor.staging_store.is_empty(), "rewind clears staged batches");
	assert!(
		actor.staging_store.generation() > generation_before,
		"rewind clear bumps generation so in-flight resolves cannot resurrect"
	);
	assert!(
		actor
			.hashline_registers
			.lock()
			.expect("registers")
			.is_empty(),
		"rewind clears hashline registers alongside staging"
	);
	assert!(actor.snapshots.head("a.txt").is_none(), "rewind clears snapshots");
	assert_eq!(
		*git.restored.lock().expect("restored"),
		vec![("s-rewind-staging".to_string(), 1)],
		"rewind invokes the checkpoint restore hook for the rewound turn"
	);
}

#[tokio::test]
async fn turn_start_creates_checkpoint_per_turn_with_user_seq() {
	let mut actor = test_actor(&[]);
	let git = Arc::new(RecordingGit::new());
	actor.git = git.clone();
	actor.model = Arc::new(ScriptedModel {
		responses: Mutex::new(vec![text_response("one"), text_response("two")].into()),
		requests:  Arc::new(Mutex::new(Vec::new())),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
	});
	let (_tx, cancel) = watch::channel(false);
	for (seq, text) in [(1_u64, "first"), (2_u64, "second")] {
		let input = TurnPromptInput {
			prompt_id:         format!("p-{seq}"),
			text:              text.to_string(),
			model:             "m1".to_string(),
			attachments:       Vec::new(),
			thinking_level:    None,
			max_output_tokens: None,
		};
		let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
		actor
			.run_turn(&input, &format!("t-{seq}"), seq, cancel.clone(), &records)
			.await
			.expect("turn succeeds");
	}
	assert_eq!(
		*git.created.lock().expect("created"),
		vec![("s-test".to_string(), 1), ("s-test".to_string(), 2)],
		"each turn creates a checkpoint keyed by that turn's user seq"
	);
}

#[tokio::test]
async fn checkpoint_failures_are_best_effort_and_restore_error_keeps_rewind_ok() {
	let mut actor = test_actor(&[]);
	let mut recording = RecordingGit::new();
	recording.fail_create = true;
	recording.fail_restore = true;
	let git = Arc::new(recording);
	actor.git = git.clone();
	actor.model = Arc::new(ScriptedModel {
		responses: Mutex::new(vec![text_response("done")].into()),
		requests:  Arc::new(Mutex::new(Vec::new())),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
	});
	actor
		.writer
		.append(EventKind::UserMessage {
			turn_id: "t1".to_string(),
			data:    UserMessageData {
				text:        "hello".to_string(),
				prompt_id:   Some("p1".to_string()),
				attachments: Vec::new(),
			},
		})
		.await
		.expect("append user event");
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "hello".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	let (_tx, cancel) = watch::channel(false);
	actor
		.run_turn(&input, "t1", 1, cancel, &records)
		.await
		.expect("checkpoint create failure must not fail the turn");
	assert_eq!(*git.created.lock().expect("created"), vec![("s-test".to_string(), 1)]);
	let text = actor
		.apply_rewind(1)
		.await
		.expect("checkpoint restore failure must not fail rewind");
	assert_eq!(text, "hello");
	assert_eq!(*git.restored.lock().expect("restored"), vec![("s-test".to_string(), 1)]);
}

#[tokio::test]
async fn app_host_fallback_git_port_checkpoints_turn_with_user_seq() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(store, Arc::clone(&sink_events), &["done"]);
	let git = Arc::new(RecordingGit::new());
	host.set_git(Some(git.clone()));
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m1"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(
		*git.created.lock().expect("created"),
		vec![(session_id, 1)],
		"prompt path checkpoints with the journaled user-message seq via the fallback git port"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn bash_cwd_passed_typed_to_shell_and_pty_async_rejected() {
	// `cwd` travels as the typed `Shell` port argument, raw as the
	// model sent it (resolution/containment is the host adapter's
	// job); the command text itself is never rewritten.
	let commands = Arc::new(Mutex::new(Vec::new()));
	let shell: Arc<dyn Shell> = Arc::new(RecordingShell { commands: Arc::clone(&commands) });
	let mut actor = batch_a_actor(
		Arc::new(MemoryWorkspace::default()),
		shell,
		Arc::new(MemoryFileSearch::default()),
	);
	let (_tx, cancel) = watch::channel(false);
	actor
		.execute_tool_inner("bash", &json!({"command": "pwd", "cwd": "sub"}), &cancel, "")
		.await
		.expect("bash cwd");
	actor
		.execute_tool_inner("bash", &json!({"command": "pwd", "cwd": "/abs/dir"}), &cancel, "")
		.await
		.expect("bash abs cwd");
	actor
		.execute_tool_inner("bash", &json!({"command": "pwd"}), &cancel, "")
		.await
		.expect("bash no cwd");
	let recorded = commands.lock().expect("commands").clone();
	assert_eq!(recorded[0], ("pwd".to_string(), Some("sub".to_string()), None));
	assert_eq!(recorded[1], ("pwd".to_string(), Some("/abs/dir".to_string()), None));
	assert_eq!(recorded[2], ("pwd".to_string(), None, None), "absent cwd stays absent");
	for key in ["pty", "async"] {
		let err = actor
			.execute_tool_inner("bash", &json!({"command": "pwd", key: true}), &cancel, "")
			.await
			.expect_err("pty/async true rejected");
		assert!(err.message.contains(key), "{key} named: {err:?}");
	}
	assert_eq!(commands.lock().expect("commands").len(), 3, "pty/async never reach the shell");
}

#[test]
fn eval_timeout_zero_disables_deadline() {
	assert_eq!(eval_timeout_duration(&json!({"timeout": 0})).expect("zero"), Duration::ZERO);
	assert_eq!(eval_timeout_duration(&json!({"timeout": 3})).expect("3s"), Duration::from_secs(3));
	assert_eq!(eval_timeout_duration(&json!({})).expect("default"), Duration::from_secs(30));
	assert_eq!(
		eval_timeout_duration(&json!({"timeout": 99999})).expect("clamped"),
		Duration::from_secs(3600)
	);
}

#[tokio::test]
async fn web_search_aliases_map_to_limit() {
	let limits = Arc::new(Mutex::new(Vec::new()));
	let mut actor = batch_a_actor(
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
	);
	actor.web_search = Arc::new(RecordingWebSearch { limits: Arc::clone(&limits) });
	let (_tx, cancel) = watch::channel(false);
	actor
		.execute_tool_inner(
			"web_search",
			&json!({"query": "rust", "num_search_results": 3, "max_tokens": 100, "temperature": 0.5}),
			&cancel,
			"",
		)
		.await
		.expect("alias search");
	actor
		.execute_tool_inner(
			"web_search",
			&json!({"query": "rust", "limit": 5, "num_search_results": 3}),
			&cancel,
			"",
		)
		.await
		.expect("limit wins");
	assert_eq!(*limits.lock().expect("limits"), vec![3, 5]);
}

#[test]
fn todo_view_empty_items_and_session_storage_label() {
	let mut actor = batch_a_actor(
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
	);
	let result = actor.execute_todo(&json!({"op": "view", "items": []}));
	assert!(result.ok, "view with stray items succeeds: {result:?}");
	let details = result.details.expect("details");
	assert_eq!(details["storage"], json!("session"));
	assert_eq!(details["op"], json!("view"));
	actor.execute_todo(&json!({"op": "init", "list": [{"phase": "P", "items": ["task one"]}]}));
	let viewed = actor.execute_todo(&json!({"op": "view", "items": []}));
	assert!(viewed.ok);
	assert_eq!(viewed.details.expect("details")["storage"], json!("session"));
}

#[test]
fn validate_allows_whitespace_only_edit_old_and_grep_pattern() {
	let config = EngineConfig::default();
	assert!(
		validate_tool_arguments("edit", &json!({"path": "a.txt", "old": " ", "new": "x"}), &config)
			.is_ok(),
		"whitespace-only old allowed"
	);
	assert!(
		validate_tool_arguments("edit", &json!({"path": "a.txt", "old": "", "new": "x"}), &config)
			.is_err(),
		"truly empty old rejected"
	);
	assert!(
		validate_tool_arguments("grep", &json!({"pattern": " "}), &config).is_ok(),
		"whitespace-only pattern allowed"
	);
	assert!(
		validate_tool_arguments("grep", &json!({"pattern": ""}), &config).is_err(),
		"truly empty pattern rejected"
	);
}

#[test]
fn ask_parse_allows_uncapped_counts_and_rejects_duplicate_ids() {
	let question = |index: usize, options: usize| {
		json!({
			"id": format!("q{index}"),
			"question": "which?",
			"options": (0..options).map(|opt| json!({"label": format!("opt{opt}")})).collect::<Vec<_>>()
		})
	};
	let args = json!({"questions": (0..9).map(|index| question(index, 9)).collect::<Vec<_>>()});
	let parsed = parse_ask_questions(&args).expect("9 questions x 9 options, distinct ids");
	assert_eq!(parsed.len(), 9);
	assert_eq!(parsed[0].options.len(), 9);
	let dup_args = json!({
		"questions": [question(0, 1), question(0, 1)]
	});
	assert!(parse_ask_questions(&dup_args).is_err(), "duplicate question ids rejected");
	assert!(parse_ask_questions(&json!({"questions": []})).is_err(), "zero questions rejected");
	let no_options = json!({"questions": [{"id": "a", "question": "q?", "options": []}]});
	let parsed_free = parse_ask_questions(&no_options).expect("optionless free-text allowed");
	assert!(parsed_free[0].options.is_empty());
}

#[test]
fn todo_init_allows_empty_phase_name_but_not_empty_items() {
	let config = EngineConfig::default();
	assert!(
		validate_tool_arguments(
			"todo",
			&json!({"op": "init", "list": [{"phase": "", "items": ["task one"]}]}),
			&config
		)
		.is_ok(),
		"empty phase name allowed"
	);
	assert!(
		validate_tool_arguments(
			"todo",
			&json!({"op": "init", "list": [{"phase": "", "items": []}]}),
			&config
		)
		.is_err(),
		"empty items still rejected"
	);
	let actor = batch_a_actor(
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
	);
	let result =
		actor.execute_todo(&json!({"op": "init", "list": [{"phase": "", "items": ["task one"]}]}));
	assert!(result.ok, "init with empty phase executes: {result:?}");
	let details = result.details.expect("details");
	assert_eq!(details["phases"][0]["name"], json!(""), "empty phase name kept: {details}");
}

#[tokio::test]
async fn bash_and_eval_notices_follow_omp_text() {
	let (_tx, cancel) = watch::channel(false);
	let actor_with = |shell: CannedShell| {
		batch_a_actor(
			Arc::new(MemoryWorkspace::default()),
			Arc::new(shell),
			Arc::new(MemoryFileSearch::default()),
		)
	};
	// Bash nonzero exit with output: blank line + OMP notice.
	let mut actor =
		actor_with(CannedShell { stdout: "oops", exit_code: Some(3), timed_out: false });
	let execution = actor
		.execute_tool_inner("bash", &json!({"command": "false"}), &cancel, "")
		.await
		.expect("bash nonzero");
	assert!(!execution.ok, "nonzero bash fails: {execution:?}");
	assert_eq!(execution.content.expect("content"), "oops\n\nCommand exited with code 3");
	// Bash nonzero exit without output keeps the "(no output)" body.
	let mut actor = actor_with(CannedShell { stdout: "", exit_code: Some(3), timed_out: false });
	let execution = actor
		.execute_tool_inner("bash", &json!({"command": "false"}), &cancel, "")
		.await
		.expect("bash nonzero empty");
	assert_eq!(execution.content.expect("content"), "(no output)\n\nCommand exited with code 3");
	// Bash timeout: bracketed seconds line from the requested timeout.
	let mut actor =
		actor_with(CannedShell { stdout: "partial", exit_code: None, timed_out: true });
	let execution = actor
		.execute_tool_inner("bash", &json!({"command": "sleep 99", "timeout": 5}), &cancel, "")
		.await
		.expect("bash timeout");
	assert!(!execution.ok, "timed-out bash fails: {execution:?}");
	assert_eq!(
		execution.content.expect("content"),
		"partial\n\n[Command timed out after 5 seconds]"
	);
	// Eval nonzero exit without output: the notice stands alone.
	let mut actor = actor_with(CannedShell { stdout: "", exit_code: Some(2), timed_out: false });
	let execution = actor
		.execute_tool_inner(
			"eval",
			&json!({"language": "py", "code": "raise SystemExit(2)"}),
			&cancel,
			"",
		)
		.await
		.expect("eval nonzero");
	assert!(!execution.ok, "nonzero eval fails: {execution:?}");
	assert_eq!(execution.content.expect("content"), "Command exited with code 2");
	// Eval timeout: bracketed line with the eval timeout (default-parsed 7s).
	let mut actor =
		actor_with(CannedShell { stdout: "partial", exit_code: None, timed_out: true });
	let execution = actor
		.execute_tool_inner(
			"eval",
			&json!({"language": "py", "code": "import time; time.sleep(99)", "timeout": 7}),
			&cancel,
			"",
		)
		.await
		.expect("eval timeout");
	assert_eq!(
		execution.content.expect("content"),
		"partial\n\n[Command timed out after 7 seconds]"
	);
}

#[tokio::test]
async fn eval_removes_temp_cell_after_success_and_cancel() {
	// Success path: the temp cell under `.aragent-tmp/` is
	// host-removed and no longer in the workspace.
	let removed = Arc::new(Mutex::new(Vec::new()));
	let workspace = Arc::new(MemoryWorkspace {
		files:          Mutex::new(HashMap::new()),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::clone(&removed),
	});
	let (_tx, cancel) = watch::channel(false);
	let mut actor = batch_a_actor(
		Arc::clone(&workspace),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
	);
	let execution = actor
		.execute_tool_inner("eval", &json!({"language": "py", "code": "print(1)"}), &cancel, "")
		.await
		.expect("eval success");
	assert!(execution.ok, "eval must succeed: {:?}", execution.error);
	{
		let removed = removed.lock().expect("removed");
		assert_eq!(removed.len(), 1, "one host removal: {removed:?}");
		assert!(removed[0].starts_with(".aragent-tmp/eval-"), "temp cell path: {}", removed[0]);
		assert!(removed[0].ends_with(".py"), "temp cell suffix: {}", removed[0]);
		assert!(
			!workspace
				.files
				.lock()
				.expect("files")
				.contains_key(&removed[0]),
			"temp cell gone after success"
		);
	}
	// Cancel path: the shell errors after flipping the cancel
	// signal; cleanup must still run host-side (no fresh-token
	// shell rm) and the error must surface as cancelled.
	let removed = Arc::new(Mutex::new(Vec::new()));
	let workspace = Arc::new(MemoryWorkspace {
		files:          Mutex::new(HashMap::new()),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::clone(&removed),
	});
	let (tx, cancel) = watch::channel(false);
	let mut actor = batch_a_actor(
		Arc::clone(&workspace),
		Arc::new(CancelFlipShell { flip: tx }),
		Arc::new(MemoryFileSearch::default()),
	);
	let error = actor
		.execute_tool_inner("eval", &json!({"language": "py", "code": "print(1)"}), &cancel, "")
		.await
		.expect_err("cancelled eval must fail");
	assert_eq!(error.code, ErrorCode::Cancelled, "cancel surfaces: {error:?}");
	let removed = removed.lock().expect("removed");
	assert_eq!(removed.len(), 1, "cleanup after cancel: {removed:?}");
	assert!(removed[0].starts_with(".aragent-tmp/eval-"), "temp cell path: {}", removed[0]);
	assert!(
		!workspace
			.files
			.lock()
			.expect("files")
			.contains_key(&removed[0]),
		"temp cell gone after cancel"
	);
}

#[tokio::test]
async fn ast_edit_resolve_d7_stale_batch_writes_zero_files() {
	let initial: HashMap<String, String> =
		[("a.txt".to_string(), "foo".to_string()), ("b.txt".to_string(), "foo".to_string())]
			.into_iter()
			.collect();
	let workspace = Arc::new(MemoryWorkspace {
		files:          Mutex::new(initial.clone()),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::new(Mutex::new(Vec::new())),
	});
	let file_search = Arc::new(MemoryFileSearch { files: Mutex::new(initial) });
	let mut actor = batch_a_actor(workspace.clone(), Arc::new(MemoryShell), file_search);
	let (_tx, cancel) = watch::channel(false);
	actor
		.execute_tool_inner(
			"ast_edit",
			&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt", "b.txt"]}),
			&cancel,
			"",
		)
		.await
		.expect("stage both");
	let generation_after_stage = actor.staging_store.generation();
	// b.txt changes between preview and resolve: D7 stops the whole
	// batch — ZERO files are written (a.txt stays at its preview
	// bytes too), the batch remains pending untouched, and the
	// failure is a real Conflict.
	workspace
		.files
		.lock()
		.expect("files")
		.insert("b.txt".to_string(), "changed".to_string());
	let resolved = actor
		.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "why"}), &cancel, "")
		.await
		.expect("resolve");
	assert!(!resolved.ok, "stale batch must fail: {resolved:?}");
	assert_eq!(
		resolved.error.expect("conflict error").code,
		ErrorCode::Conflict,
		"D7 stale resolve reports Conflict"
	);
	assert_eq!(
		workspace.files.lock().expect("files")["a.txt"],
		"foo",
		"D7: fresh file NOT written when a sibling is stale"
	);
	assert_eq!(workspace.files.lock().expect("files")["b.txt"], "changed", "stale file untouched");
	assert_eq!(actor.staging_store.len(), 1, "whole batch retained");
	assert_eq!(actor.staging_store.snapshot()[0].files.len(), 2, "both files retained untouched");
	assert_eq!(
		actor.staging_store.generation(),
		generation_after_stage,
		"stale resolve does not bump/mutate the store"
	);
	let details = resolved.details.expect("resolve details");
	assert_eq!(details["action"], "apply");
	assert_eq!(details["applied"], json!([]));
	assert_eq!(details["pending"], true);
	assert_eq!(details["retained"], true);
	let content = resolved.content.expect("content");
	assert!(content.contains("changed since preview"), "stale reason named: {content}");
	assert!(content.contains("no files were written"), "zero-write outcome named: {content}");
}

async fn wait_for_completed(events: &Arc<Mutex<Vec<AgentEvent>>>, count: usize) {
	for _ in 0..600 {
		let completed = events
			.lock()
			.expect("events")
			.iter()
			.filter(|event| match event {
				AgentEvent::TurnFinished { status, .. } => *status == TurnStatus::Completed,
				_ => false,
			})
			.count();
		if completed >= count {
			return;
		}
		tokio::time::sleep(std::time::Duration::from_millis(5)).await;
	}
	panic!("timed out waiting for {count} completed turns");
}

async fn wait_for_terminal(events: &Arc<Mutex<Vec<AgentEvent>>>, count: usize) {
	for _ in 0..600 {
		let terminal = events
			.lock()
			.expect("events")
			.iter()
			.filter(|event| matches!(event, AgentEvent::TurnFinished { .. }))
			.count();
		if terminal >= count {
			return;
		}
		tokio::time::sleep(std::time::Duration::from_millis(5)).await;
	}
	panic!("timed out waiting for {count} terminal turns");
}

#[tokio::test]
async fn empty_stop_retries_then_terminal_failure_and_next_prompt_is_not_blocked() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let empty = || ModelResponse {
		text:          String::new(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: None,
	};
	let mut responses = std::collections::VecDeque::new();
	// Turn 1: two empty stops are retried, the third response answers.
	responses.push_back(empty());
	responses.push_back(empty());
	responses.push_back(ModelResponse {
		text:          "ok".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: None,
	});
	// Turn 2: three empty stops hit the cap; the turn fails
	// terminally (reason `empty_stop`), not a silent completion.
	responses.push_back(empty());
	responses.push_back(empty());
	responses.push_back(empty());
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	let first_prompt = host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("first prompt");
	assert_eq!(first_prompt["seq"], json!(1));
	wait_for_completed(&sink_events, 1).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "again", "model": "m"}),
		)
		.await
		.expect("second prompt");
	wait_for_terminal(&sink_events, 2).await;
	let recorded = requests.lock().expect("requests");
	assert_eq!(recorded.len(), 6);
	let second_messages = &recorded[3];
	assert!(
		second_messages
			.iter()
			.any(|message| message.role == MessageRole::User
				&& message.text.starts_with("Date (UTC): ")
				&& message.text.ends_with("hello")),
		"first user copy carries unconditional date/cwd prefix: {second_messages:?}"
	);
	assert!(
		second_messages
			.iter()
			.any(|message| message.role == MessageRole::User && message.text == "again")
	);
	assert!(
		second_messages
			.iter()
			.all(|message| !(message.role == MessageRole::Assistant
				&& message.tool_calls.is_empty()
				&& message.text.trim().is_empty()))
	);
	let events = stored_events(&store, &session_id);
	let finished: Vec<&TurnFinishedData> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.collect();
	assert_eq!(finished.len(), 2, "both turns finished: {events:?}");
	assert_eq!(finished[0].status, TurnStatus::Completed);
	assert_eq!(finished[1].status, TurnStatus::Failed);
	assert_eq!(finished[1].reason.as_deref(), Some("empty_stop"));
	assert!(
		finished[1]
			.error
			.as_ref()
			.is_some_and(|error| error.message.contains("empty")),
		"empty terminal carries error text: {:?}",
		finished[1].error
	);
	host.shutdown().await;
}

#[tokio::test]
async fn retryable_error_after_emitted_delta_is_not_retried() {
	struct EmitThenFail {
		calls: Arc<Mutex<usize>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for EmitThenFail {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			*self.calls.lock().expect("calls") += 1;
			on_delta(ModelDelta::Text("partial".to_string()));
			Err(ApiError::new(ErrorCode::RateLimited, "slow down"))
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(0usize));
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		Arc::new(EmitThenFail { calls: Arc::clone(&calls) }),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(*calls.lock().expect("calls"), 1, "emitted delta vetoes replay");
	let events = stored_events(&store, &session_id);
	let finished = events.iter().find_map(|event| match &event.kind {
		EventKind::TurnFinished { data, .. } => Some(data),
		_ => None,
	});
	let finished = finished.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed);
	assert_eq!(finished.error.as_ref().expect("error").code, ErrorCode::RateLimited);
	host.shutdown().await;
}

#[tokio::test]
async fn conflict_error_is_retried() {
	struct ConflictThenOk {
		calls: Arc<Mutex<usize>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for ConflictThenOk {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			let mut calls = self.calls.lock().expect("calls");
			*calls += 1;
			if *calls == 1 {
				return Err(ApiError::conflict("409 from provider"));
			}
			Ok(ModelResponse {
				text:          "ok".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(0usize));
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ConflictThenOk { calls: Arc::clone(&calls) }),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(*calls.lock().expect("calls"), 2, "409 retried once then succeeds");
	host.shutdown().await;
}

fn scripted_response(text: &str, usage: Option<ModelUsage>) -> ModelResponse {
	ModelResponse {
		text: text.to_string(),
		tool_calls: Vec::new(),
		reasoning: String::new(),
		usage,
		finish_reason: Some("stop".to_string()),
	}
}

async fn scripted_session(
	model: Arc<ScriptedModel>,
	sink_events: Arc<Mutex<Vec<AgentEvent>>>,
) -> (Arc<AppHost>, Arc<MemorySessionLog>, String) {
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		model,
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: sink_events }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	(host, store, session_id)
}

async fn scripted_prompt(host: &AppHost, session_id: &str) {
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
}

#[tokio::test]
async fn scripted_delta_failure_after_emission_never_retries() {
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::FailAfter {
			deltas: vec![
				ModelDelta::Text("partial".to_string()),
				ModelDelta::Reasoning("why".to_string()),
			],
			error:  ApiError::new(ErrorCode::RateLimited, "slow down"),
		},
		ScriptStep::Deltas { deltas: Vec::new(), response: scripted_response("late", None) },
	]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(
		recorded.lock().expect("recorded").len(),
		1,
		"emitted delta commits the attempt: no retry"
	);
	assert!(
		sink_events
			.lock()
			.expect("sink")
			.iter()
			.any(|event| matches!(
				event,
				AgentEvent::AssistantDelta { text, .. } if text == "partial"
			)),
		"delta went live before the failure"
	);
	let events = stored_events(&store, &session_id);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed);
	assert_eq!(finished.error.as_ref().expect("error").code, ErrorCode::RateLimited);
	host.shutdown().await;
}

#[tokio::test]
async fn scripted_failure_before_delta_retries_then_succeeds() {
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::FailBefore(ApiError::conflict("409 from provider")),
		ScriptStep::Deltas {
			deltas:   vec![ModelDelta::Text("ok".to_string())],
			response: scripted_response("ok", None),
		},
	]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, _store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	wait_for_completed(&sink_events, 1).await;
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 2, "pre-delta failure retried once then succeeds");
	assert_eq!(recorded[0].model, "m");
	assert!(
		recorded[0]
			.system_messages
			.iter()
			.all(|message| message.role == MessageRole::System),
		"recorded system prefix carries only system messages"
	);
	assert_eq!(recorded[0].thinking_level, None);
	assert_eq!(recorded[0].max_output_tokens, None);
	assert!(recorded[0].tool_names.iter().any(|name| name == "bash"));
	assert!(
		recorded[0]
			.messages
			.iter()
			.any(|message| message.text.ends_with("hello"))
	);
	drop(recorded);
	host.shutdown().await;
}

#[tokio::test]
async fn scripted_stall_ends_only_on_cancel() {
	let model = Arc::new(ScriptedModel::with_script(vec![ScriptStep::Stall]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	for _ in 0..600 {
		if recorded.lock().expect("recorded").len() == 1 {
			break;
		}
		tokio::time::sleep(std::time::Duration::from_millis(5)).await;
	}
	assert_eq!(recorded.lock().expect("recorded").len(), 1, "stall step reached the gateway");
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(recorded.lock().expect("recorded").len(), 1, "cancel ends the stall without retry");
	let events = stored_events(&store, &session_id);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Cancelled);
	host.shutdown().await;
}

#[tokio::test]
async fn tool_turn_step_index_and_summary_are_exact() {
	let usage = |input: u64, output: u64, read: u64| {
		Some(ModelUsage {
			input_tokens: Some(input),
			output_tokens: Some(output),
			cache_read_tokens: Some(read),
			cache_write_tokens: None,
			reasoning_tokens: None,
			..ModelUsage::default()
		})
	};
	let model = Arc::new(ScriptedModel::with_script(vec![]));
	model.responses.lock().expect("responses").extend([
		ModelResponse {
			text:          String::new(),
			tool_calls:    vec![ToolCall {
				id:        "c1".to_string(),
				name:      "bash".to_string(),
				arguments: json!({"command": "echo hi"}),
			}],
			reasoning:     String::new(),
			usage:         usage(10, 3, 2),
			finish_reason: Some("tool_calls".to_string()),
		},
		scripted_response("done", usage(20, 7, 5)),
	]);
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	wait_for_completed(&sink_events, 1).await;

	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 2, "two LLM requests in the turn");
	assert!(
		recorded[1].messages.len() > recorded[0].messages.len(),
		"second request carries the tool result"
	);
	drop(recorded);

	let events = stored_events(&store, &session_id);
	let assistant_steps: Vec<u32> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } => Some(data.step_index),
			_ => None,
		})
		.collect();
	assert_eq!(assistant_steps, vec![1, 2]);
	let tool_steps: Vec<u32> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } => Some(data.step_index),
			_ => None,
		})
		.collect();
	assert_eq!(tool_steps, vec![1]);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	let summary = finished.summary.as_ref().expect("embedded turn summary");
	let summary_usage = summary.usage.as_ref().expect("summary usage");
	assert_eq!(summary_usage.input_tokens, Some(30));
	assert_eq!(summary_usage.output_tokens, Some(10));
	assert_eq!(summary_usage.cache_read_tokens, Some(7));
	assert_eq!(
		summary_usage.input_tokens.expect("input") + summary_usage.cache_read_tokens.expect("read"),
		(10 + 2) + (20 + 5),
		"total prompt invariant: input + cache_read"
	);

	let live = sink_events.lock().expect("sink");
	let live_steps: Vec<u32> = live
		.iter()
		.filter_map(|event| match event {
			AgentEvent::AssistantMessage { step_index, .. } => Some(*step_index),
			_ => None,
		})
		.collect();
	assert_eq!(live_steps, vec![1, 2]);
	assert!(
		live.iter().any(|event| matches!(
			event,
			AgentEvent::ToolStarted { step_index, .. } if *step_index == 1
		)),
		"live tool.started carries step 1: {live:?}"
	);
	assert!(
		live
			.iter()
			.any(|event| matches!(event, AgentEvent::TurnFinished { summary: Some(_), .. })),
		"live turn.finished embeds the summary"
	);
	drop(live);
	host.shutdown().await;
}

#[tokio::test]
async fn roster_latch_reuses_arc_until_model_changes() {
	let mut actor = test_actor(&[]);
	let first = actor.build_model_request("m1", &[], None, None);
	let second = actor.build_model_request("m1", &[], None, None);
	assert!(Arc::ptr_eq(&first.tools, &second.tools), "same model shares the latched roster");
	assert_ne!(first.roster_fingerprint, 0, "non-empty roster is fingerprinted");
	assert_eq!(first.roster_fingerprint, crate::domain::roster_fingerprint(&first.tools));
	let rebuilt = actor.build_model_request("m2", &[], None, None);
	assert!(!Arc::ptr_eq(&first.tools, &rebuilt.tools), "model change rebuilds the roster");
	assert_eq!(
		rebuilt.roster_fingerprint, first.roster_fingerprint,
		"same registry, same fingerprint"
	);
}

#[tokio::test]
async fn reasoning_only_stops_are_empty_and_terminal_usage_is_journaled() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let usage =
		|| ModelUsage { input_tokens: Some(10), output_tokens: Some(2), ..ModelUsage::default() };
	let mut responses = std::collections::VecDeque::new();
	for reasoning in ["t1", "t2", "t3"] {
		responses.push_back(ModelResponse {
			text:          String::new(),
			tool_calls:    Vec::new(),
			reasoning:     reasoning.to_string(),
			usage:         Some(usage()),
			finish_reason: Some("stop".to_string()),
		});
	}
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(requests.lock().expect("requests").len(), 3, "reasoning-only retried to cap");
	let events = stored_events(&store, &session_id);
	let assistants: Vec<&AssistantMessageData> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } => Some(data),
			_ => None,
		})
		.collect();
	assert_eq!(assistants.len(), 1, "terminal usage row journaled: {events:?}");
	let usage = assistants[0].usage.as_ref().expect("usage");
	assert_eq!(usage.input_tokens, Some(30), "empty attempts' billed input folded in");
	assert_eq!(usage.output_tokens, Some(6));
	assert_eq!(assistants[0].reasoning, "t3", "last reasoning preserved");
	let finished = events.iter().find_map(|event| match &event.kind {
		EventKind::TurnFinished { data, .. } => Some(data),
		_ => None,
	});
	let finished = finished.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed);
	assert_eq!(finished.reason.as_deref(), Some("empty_stop"));
	host.shutdown().await;
}

#[tokio::test]
async fn steer_skips_remaining_tools_in_batch() {
	struct AskFirstThinkPolicy;
	impl Policy for AskFirstThinkPolicy {
		fn evaluate(&self, tool: &str, args: &Value) -> PolicyAction {
			if tool == "think" && args.get("thoughts").and_then(Value::as_str) == Some("first") {
				PolicyAction::Ask
			} else {
				PolicyAction::Allow
			}
		}
	}
	struct GatedApproval {
		entered: Arc<AtomicBool>,
		release: Arc<tokio::sync::Notify>,
	}
	#[async_trait::async_trait]
	impl ApprovalPort for GatedApproval {
		async fn request(&self, _prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
			self.entered.store(true, Ordering::SeqCst);
			self.release.notified().await;
			ApprovalDecision::Allow
		}

		fn respond(&self, _request_id: &str, _allow: bool) -> Result<()> {
			Ok(())
		}

		fn set_foreground(&self, _active: bool) {}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:        "c1".to_string(),
				name:      "think".to_string(),
				arguments: json!({"thoughts": "first"}),
			},
			ToolCall {
				id:        "c2".to_string(),
				name:      "think".to_string(),
				arguments: json!({"thoughts": "second"}),
			},
		],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	responses.push_back(ModelResponse {
		text:          "after steer".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	let entered = Arc::new(AtomicBool::new(false));
	let release = Arc::new(tokio::sync::Notify::new());
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AskFirstThinkPolicy),
		Arc::new(GatedApproval { entered: Arc::clone(&entered), release: Arc::clone(&release) }),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	for _ in 0..200 {
		if entered.load(Ordering::SeqCst) {
			break;
		}
		tokio::time::sleep(std::time::Duration::from_millis(5)).await;
	}
	assert!(entered.load(Ordering::SeqCst), "approval for first tool reached");
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "steer now", "model": "m"}),
		)
		.await
		.expect("steer accepted");
	release.notify_one();
	wait_for_completed(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let results: Vec<&ToolResultData> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } => Some(data),
			_ => None,
		})
		.collect();
	assert_eq!(results.len(), 2, "both calls journaled: {events:?}");
	assert!(results[0].ok, "first tool ran: {results:?}");
	assert!(!results[1].ok, "second tool skipped");
	assert!(
		results[1]
			.content
			.as_deref()
			.is_some_and(|text| text.contains("new user message")),
		"skip content notes the steer: {:?}",
		results[1].content
	);
	assert_eq!(requests.lock().expect("requests").len(), 2, "steer absorbed at loop top");
	host.shutdown().await;
}

#[tokio::test]
async fn cancel_after_bash_completes_keeps_real_result() {
	struct GatedShell {
		entered: Arc<AtomicBool>,
		release: Arc<tokio::sync::Notify>,
	}
	#[async_trait::async_trait]
	impl Shell for GatedShell {
		async fn exec(
			&self,
			_command: &str,
			_timeout: Option<Duration>,
			_cancel: CancelSignal,
		) -> Result<ShellOutput> {
			self.entered.store(true, Ordering::SeqCst);
			self.release.notified().await;
			Ok(ShellOutput {
				stdout:    "done-output".to_string(),
				stderr:    String::new(),
				exit_code: Some(0),
				truncated: false,
				timed_out: false,
				cancelled: false,
			})
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![ToolCall {
			id:        "c1".to_string(),
			name:      "bash".to_string(),
			arguments: json!({"command": "echo hi"}),
		}],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	let entered = Arc::new(AtomicBool::new(false));
	let release = Arc::new(tokio::sync::Notify::new());
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(GatedShell { entered: Arc::clone(&entered), release: Arc::clone(&release) }),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	for _ in 0..200 {
		if entered.load(Ordering::SeqCst) {
			break;
		}
		tokio::time::sleep(std::time::Duration::from_millis(5)).await;
	}
	assert!(entered.load(Ordering::SeqCst), "bash reached the gated shell");
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	release.notify_one();
	wait_for_terminal(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let result = events.iter().find_map(|event| match &event.kind {
		EventKind::ToolResult { data, .. } => Some(data),
		_ => None,
	});
	let result = result.expect("tool result journaled");
	assert!(result.ok, "completed bash keeps its real result: {result:?}");
	assert!(
		result
			.content
			.as_deref()
			.is_some_and(|text| text.contains("done-output")),
		"real output journaled: {:?}",
		result.content
	);
	let finished = events.iter().find_map(|event| match &event.kind {
		EventKind::TurnFinished { data, .. } => Some(data),
		_ => None,
	});
	assert_eq!(finished.expect("finished").status, TurnStatus::Cancelled);
	host.shutdown().await;
}

#[tokio::test]
async fn unavailable_ask_aborts_turn_and_skips_remaining_tools() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text: String::new(),
		tool_calls: vec![
			ToolCall {
				id: "c1".to_string(),
				name: "ask".to_string(),
				arguments: json!({"questions": [{"id": "q1", "question": "Pick?", "options": [{"label": "A"}, {"label": "B"}]}]}),
			},
			ToolCall {
				id: "c2".to_string(),
				name: "think".to_string(),
				arguments: json!({"thoughts": "later"}),
			},
		],
		reasoning: String::new(),
		usage: None,
		finish_reason: Some("stop".to_string()),
	});
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(requests.lock().expect("requests").len(), 1, "ask abort ends the turn");
	let events = stored_events(&store, &session_id);
	let results: Vec<&ToolResultData> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } => Some(data),
			_ => None,
		})
		.collect();
	assert_eq!(results.len(), 2, "both calls journaled: {events:?}");
	assert!(!results[0].ok, "ask cancelled");
	assert!(!results[1].ok, "remaining tool not executed after ask abort");
	assert_eq!(
		results[1].error.as_ref().expect("second error").code,
		ErrorCode::Cancelled,
		"second tool cancelled-filled: {results:?}"
	);
	let finished = events.iter().find_map(|event| match &event.kind {
		EventKind::TurnFinished { data, .. } => Some(data),
		_ => None,
	});
	assert_eq!(finished.expect("finished").status, TurnStatus::Cancelled);
	host.shutdown().await;
}

#[tokio::test]
async fn prompt_during_turn_steers_into_same_turn() {
	struct GatedFirstModel {
		release:  Arc<tokio::sync::Notify>,
		calls:    Arc<Mutex<usize>>,
		requests: Arc<Mutex<Vec<Vec<Message>>>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for GatedFirstModel {
		async fn stream(
			&self,
			request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			let call = {
				let mut calls = self.calls.lock().expect("calls");
				let call = *calls;
				*calls += 1;
				call
			};
			self
				.requests
				.lock()
				.expect("requests")
				.push(request.materialized_messages());
			if call == 0 {
				self.release.notified().await;
			}
			Ok(ModelResponse {
				text:          if call == 0 {
					"one".to_string()
				} else {
					"ok".to_string()
				},
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let release = Arc::new(tokio::sync::Notify::new());
	let store = Arc::new(MemorySessionLog::default());
	let store_dyn: Arc<dyn SessionLog> = store.clone();
	let host = AppHost::new(
		store_dyn,
		Arc::new(GatedFirstModel {
			release:  Arc::clone(&release),
			calls:    Arc::new(Mutex::new(0)),
			requests: Arc::clone(&requests),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	let first = host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
		)
		.await
		.expect("first prompt");
	let running_turn_id = first["turn_id"]
		.as_str()
		.expect("first turn_id")
		.to_string();
	// Deterministic gate: wait until model call 0 has been recorded
	// (it then blocks on the release notify, storing the permit).
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	while requests.lock().expect("requests").is_empty() {
		assert!(std::time::Instant::now() < deadline, "first model call did not start");
		tokio::time::sleep(std::time::Duration::from_millis(10)).await;
	}
	// Second prompt while the first model call is gated: accepted
	// immediately as a steer into the running turn.
	let steer = host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("steer prompt accepted");
	assert_eq!(
		steer["turn_id"].as_str(),
		Some(running_turn_id.as_str()),
		"steer replies with the running turn id: {steer}"
	);
	// Duplicate of the queued steer resolves idempotently.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("duplicate steer prompt accepted");
	assert_eq!(
		requests.lock().expect("requests").len(),
		1,
		"steer must not start a parallel model call"
	);
	release.notify_one();
	wait_for_completed(&sink_events, 1).await;
	let recorded = requests.lock().expect("requests");
	assert_eq!(recorded.len(), 2, "steer absorbed into exactly one extra model call");
	assert!(
		format!("{:?}", recorded[1]).contains("second"),
		"second model call sees steer text: {:?}",
		recorded[1]
	);
	assert!(
		format!("{:?}", recorded[1]).contains("one"),
		"second model call sees first answer: {:?}",
		recorded[1]
	);
	drop(recorded);
	// One turn total: both user messages journaled under the running
	// turn id, exactly one turn.finished. Duplicate after absorption
	// resolves to the same journaled steer (no re-journal).
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("post-absorption duplicate accepted");
	let events = stored_events(&store, &session_id);
	let user_turns: Vec<&str> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::UserMessage { turn_id, data } if data.text == "second" => {
				Some(turn_id.as_str())
			},
			_ => None,
		})
		.collect();
	assert_eq!(user_turns, vec![running_turn_id.as_str()], "steer journaled once, same turn");
	assert_eq!(
		events
			.iter()
			.filter(|event| matches!(event.kind, EventKind::TurnFinished { .. }))
			.count(),
		1,
		"steer must not finish/start a second turn"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn cancel_during_steer_drops_queued_message_and_prompt_id_retryable() {
	struct GateFirstModel {
		release:  Arc<tokio::sync::Notify>,
		calls:    Arc<Mutex<usize>>,
		requests: Arc<Mutex<Vec<Vec<Message>>>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for GateFirstModel {
		async fn stream(
			&self,
			request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			let call = {
				let mut calls = self.calls.lock().expect("calls");
				let call = *calls;
				*calls += 1;
				call
			};
			self
				.requests
				.lock()
				.expect("requests")
				.push(request.materialized_messages());
			if call == 0 {
				self.release.notified().await;
			}
			Ok(ModelResponse {
				text:          if call == 0 {
					"one".to_string()
				} else {
					"ok".to_string()
				},
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let release = Arc::new(tokio::sync::Notify::new());
	let store = Arc::new(MemorySessionLog::default());
	let store_dyn: Arc<dyn SessionLog> = store.clone();
	let host = AppHost::new(
		store_dyn,
		Arc::new(GateFirstModel {
			release:  Arc::clone(&release),
			calls:    Arc::new(Mutex::new(0)),
			requests: Arc::clone(&requests),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	let first = host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
		)
		.await
		.expect("first prompt");
	let running_turn_id = first["turn_id"]
		.as_str()
		.expect("first turn_id")
		.to_string();
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	while requests.lock().expect("requests").is_empty() {
		assert!(std::time::Instant::now() < deadline, "first model call did not start");
		tokio::time::sleep(std::time::Duration::from_millis(10)).await;
	}
	// Steer queued, then the user aborts the running turn before the
	// gated model call returns: per OMP abort semantics
	// (clearQueue({forInterrupt})) the queued steer is dropped, not
	// executed as a follow-up, and its prompt_id becomes retryable.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("steer prompt accepted");
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel accepted");
	release.notify_one();
	wait_for_terminal(&sink_events, 1).await;
	{
		let recorded = requests.lock().expect("requests");
		assert_eq!(recorded.len(), 1, "cancelled turn only; queued steer dropped");
	}
	// prompt_id p2 is retryable after the abort-drop: resend runs a fresh turn.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("resend after abort-drop accepted");
	wait_for_terminal(&sink_events, 2).await;
	let recorded = requests.lock().expect("requests");
	assert_eq!(recorded.len(), 2, "cancelled turn plus retried prompt call");
	assert!(
		format!("{:?}", recorded[1]).contains("second"),
		"retried call sees steer text: {:?}",
		recorded[1]
	);
	drop(recorded);
	let events = stored_events(&store, &session_id);
	let user_turns: Vec<&str> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::UserMessage { turn_id, data } if data.text == "second" => {
				Some(turn_id.as_str())
			},
			_ => None,
		})
		.collect();
	assert_eq!(user_turns.len(), 1, "steer journaled exactly once: {user_turns:?}");
	assert_ne!(user_turns[0], running_turn_id.as_str(), "retried prompt runs as its own turn");
	let statuses: Vec<TurnStatus> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data.status),
			_ => None,
		})
		.collect();
	assert_eq!(statuses, vec![TurnStatus::Cancelled, TurnStatus::Completed]);
	host.shutdown().await;
}

#[tokio::test]
async fn queue_list_and_drop_remove_queued_steer_and_keep_fifo() {
	struct GateFirstModel {
		release:  Arc<tokio::sync::Notify>,
		calls:    Arc<Mutex<usize>>,
		requests: Arc<Mutex<Vec<Vec<Message>>>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for GateFirstModel {
		async fn stream(
			&self,
			request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			let call = {
				let mut calls = self.calls.lock().expect("calls");
				let call = *calls;
				*calls += 1;
				call
			};
			self
				.requests
				.lock()
				.expect("requests")
				.push(request.materialized_messages());
			if call == 0 {
				self.release.notified().await;
			}
			Ok(ModelResponse {
				text:          if call == 0 {
					"one".to_string()
				} else {
					"ok".to_string()
				},
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let release = Arc::new(tokio::sync::Notify::new());
	let store = Arc::new(MemorySessionLog::default());
	let store_dyn: Arc<dyn SessionLog> = store.clone();
	let host = AppHost::new(
		store_dyn,
		Arc::new(GateFirstModel {
			release:  Arc::clone(&release),
			calls:    Arc::new(Mutex::new(0)),
			requests: Arc::clone(&requests),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
		)
		.await
		.expect("first prompt");
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	while requests.lock().expect("requests").is_empty() {
		assert!(std::time::Instant::now() < deadline, "first model call did not start");
		tokio::time::sleep(std::time::Duration::from_millis(10)).await;
	}
	for (prompt_id, text) in [("p2", "drop-me"), ("p3", "keep-me")] {
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": prompt_id, "text": text, "model": "m"}),
			)
			.await
			.expect("steer prompt accepted");
	}
	let listed = host
		.execute("queue.list", json!({"session_id": session_id}))
		.await
		.expect("queue.list");
	let ids: Vec<&str> = listed["queue"]
		.as_array()
		.expect("queue array")
		.iter()
		.map(|entry| entry["prompt_id"].as_str().expect("prompt_id"))
		.collect();
	assert_eq!(ids, vec!["p2", "p3"], "queue.list is FIFO: {listed}");
	assert_eq!(listed["queue"][0]["text"], "drop-me");
	assert!(
		listed["queue"][0]["turn_id"]
			.as_str()
			.is_some_and(|id| !id.is_empty())
	);

	let dropped = host
		.execute("queue.drop", json!({"session_id": session_id, "prompt_id": "p2"}))
		.await
		.expect("queue.drop");
	assert_eq!(dropped["dropped"], true, "queued steer dropped: {dropped}");
	let dropped_again = host
		.execute("queue.drop", json!({"session_id": session_id, "prompt_id": "p2"}))
		.await
		.expect("queue.drop again");
	assert_eq!(dropped_again["dropped"], false, "second drop is a no-op: {dropped_again}");
	// prompt_id p2 is retryable after the drop (seq-None record gone):
	// it re-queues behind p3.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "drop-me", "model": "m"}),
		)
		.await
		.expect("resend after drop accepted");
	let listed = host
		.execute("queue.list", json!({"session_id": session_id}))
		.await
		.expect("queue.list");
	let ids: Vec<&str> = listed["queue"]
		.as_array()
		.expect("queue array")
		.iter()
		.map(|entry| entry["prompt_id"].as_str().expect("prompt_id"))
		.collect();
	assert_eq!(ids, vec!["p3", "p2"], "retry queued behind survivors: {listed}");

	release.notify_one();
	wait_for_completed(&sink_events, 1).await;
	// Absorbed prompts are out of the queue: drop is a no-op now.
	let late = host
		.execute("queue.drop", json!({"session_id": session_id, "prompt_id": "p3"}))
		.await
		.expect("queue.drop after absorption");
	assert_eq!(late["dropped"], false, "absorbed steer unaffected: {late}");
	let listed = host
		.execute("queue.list", json!({"session_id": session_id}))
		.await
		.expect("queue.list");
	assert_eq!(listed["queue"].as_array().expect("queue array").len(), 0, "{listed}");
	let events = stored_events(&store, &session_id);
	for prompt_id in ["p2", "p3"] {
		let journaled = events.iter().filter(|event| {
			matches!(
				&event.kind,
				EventKind::UserMessage { data, .. } if data.prompt_id.as_deref() == Some(prompt_id)
			)
		});
		assert_eq!(journaled.count(), 1, "{prompt_id} journaled exactly once");
	}
	host.shutdown().await;
}

#[tokio::test]
async fn session_status_reports_idle_running_and_finished() {
	struct GatedModel {
		release: Arc<tokio::sync::Notify>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for GatedModel {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			self.release.notified().await;
			Ok(ModelResponse {
				text:          "ok".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let release = Arc::new(tokio::sync::Notify::new());
	let store = Arc::new(MemorySessionLog::default());
	let store_dyn: Arc<dyn SessionLog> = store.clone();
	let host = AppHost::new(
		store_dyn,
		Arc::new(GatedModel { release: Arc::clone(&release) }),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	let status = |id: &str| {
		let host = Arc::clone(&host);
		let id = id.to_string();
		async move {
			host
				.execute("session.status", json!({"session_id": id}))
				.await
		}
	};
	let idle = status(&session_id).await.expect("status idle");
	// Idle matched actor: running=false WITH the active/match
	// signal — the only shape that confirms a stale UI turn.
	assert_eq!(idle["running"], false, "idle before prompt: {idle}");
	assert_eq!(idle["active"], true, "idle actor answered: {idle}");
	assert_eq!(idle["matched"], true, "idle actor is the requested session: {idle}");
	let wrong = status("s-other").await.expect("status wrong session");
	assert_eq!(
		wrong,
		json!({"running": false, "active": false, "matched": false}),
		"mismatched session reads not running, without the active/match signal: {wrong}"
	);

	let prompted = host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	let turn_id = prompted["turn_id"].as_str().expect("turn id").to_string();
	let busy = status(&session_id).await.expect("status busy");
	assert_eq!(busy["running"], true, "running during gated turn: {busy}");
	assert_eq!(busy["active"], true, "busy actor answered: {busy}");
	assert_eq!(busy["matched"], true, "busy actor matched: {busy}");
	assert_eq!(busy["turn_id"], turn_id, "busy status carries the running turn: {busy}");

	release.notify_one();
	wait_for_completed(&sink_events, 1).await;
	// Poll: the finish event lands just before the actor returns to
	// its idle loop, so one probe may still observe the tail.
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	loop {
		let done = status(&session_id).await.expect("status after finish");
		if done["running"] == false {
			assert_eq!(done["turn_id"], Value::Null, "finished status has no turn: {done}");
			assert_eq!(done["active"], true, "finished actor still answers: {done}");
			assert_eq!(done["matched"], true, "finished actor still matched: {done}");
			break;
		}
		assert!(std::time::Instant::now() < deadline, "status never returned to idle after finish");
		tokio::time::sleep(std::time::Duration::from_millis(10)).await;
	}
	host.shutdown().await;
	// After shutdown there is no active actor at all: same
	// running=false, but no active/match signal — inconclusive,
	// never a stale confirmation.
	let gone = status(&session_id).await.expect("status after shutdown");
	assert_eq!(
		gone,
		json!({"running": false, "active": false, "matched": false}),
		"no active session after shutdown: {gone}"
	);
}

#[tokio::test]
async fn status_view_with_timeout_bounds_wedged_actor_and_passes_reply() {
	// Wedged actor: receives the command, holds the reply sender,
	// and never replies. The bounded probe must return None
	// promptly instead of hanging the session.status RPC (and the
	// Android Binder call carrying it) forever.
	let (tx, mut rx) = mpsc::channel::<ActorCommand>(1);
	let wedged = tokio::spawn(async move {
		let _command = rx.recv().await;
		std::future::pending::<()>().await;
	});
	let started = std::time::Instant::now();
	let view = status_view_with_timeout(&tx, std::time::Duration::from_millis(30)).await;
	assert!(view.is_none(), "wedged actor probe must time out, not hang");
	assert!(
		started.elapsed() < std::time::Duration::from_secs(1),
		"probe returned promptly: {:?}",
		started.elapsed()
	);
	wedged.abort();

	// Answering actor: the view passes through untouched.
	let (tx, mut rx) = mpsc::channel::<ActorCommand>(1);
	tokio::spawn(async move {
		if let Some(ActorCommand::Status { reply }) = rx.recv().await {
			let _ = reply.send(SessionStatusView { running: true, turn_id: Some("t1".to_string()) });
		}
	});
	let view = status_view_with_timeout(&tx, std::time::Duration::from_secs(2))
		.await
		.expect("answered view");
	assert!(view.running);
	assert_eq!(view.turn_id.as_deref(), Some("t1"));

	// Dead channel: send fails immediately, still None.
	let (tx, rx) = mpsc::channel::<ActorCommand>(1);
	drop(rx);
	assert!(
		status_view_with_timeout(&tx, std::time::Duration::from_secs(2))
			.await
			.is_none()
	);
}

#[tokio::test]
async fn rename_during_turn_is_queued_and_applied_after() {
	struct GatedModel {
		release: Arc<tokio::sync::Notify>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for GatedModel {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			self.release.notified().await;
			Ok(ModelResponse {
				text:          "ok".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let release = Arc::new(tokio::sync::Notify::new());
	let store = Arc::new(MemorySessionLog::default());
	let store_dyn: Arc<dyn SessionLog> = store.clone();
	let host = AppHost::new(
		store_dyn,
		Arc::new(GatedModel { release: Arc::clone(&release) }),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	// Rename twice while the turn is gated: both answered immediately
	// (before release), last wins.
	for title in ["First", "Second"] {
		let reply = host
			.execute("session.rename", json!({"session_id": session_id, "title": title}))
			.await
			.expect("rename queued");
		assert_eq!(reply["title"], title);
	}
	release.notify_one();
	wait_for_completed(&sink_events, 1).await;
	// Loop-top apply runs after TurnFinished; poll the journal.
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	loop {
		let events = stored_events(&store, &session_id);
		let titles: Vec<&str> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::SessionRenamed { title } => Some(title.as_str()),
				_ => None,
			})
			.collect();
		if !titles.is_empty() {
			assert_eq!(titles, vec!["Second"]);
			let renamed_seq = events
				.iter()
				.find(|event| matches!(event.kind, EventKind::SessionRenamed { .. }))
				.expect("renamed")
				.seq;
			let finished_seq = events
				.iter()
				.find(|event| matches!(event.kind, EventKind::TurnFinished { .. }))
				.expect("finished")
				.seq;
			assert!(renamed_seq > finished_seq, "rename applied after the turn finished");
			break;
		}
		assert!(std::time::Instant::now() < deadline, "queued rename was not applied");
		tokio::time::sleep(std::time::Duration::from_millis(10)).await;
	}
	host.shutdown().await;
}

#[tokio::test]
async fn rename_acked_mid_turn_is_applied_on_shutdown() {
	struct GatedModel {
		release: Arc<tokio::sync::Notify>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for GatedModel {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			self.release.notified().await;
			Ok(ModelResponse {
				text:          "ok".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let release = Arc::new(tokio::sync::Notify::new());
	let store = Arc::new(MemorySessionLog::default());
	let store_dyn: Arc<dyn SessionLog> = store.clone();
	let host = AppHost::new(
		store_dyn,
		Arc::new(GatedModel { release: Arc::clone(&release) }),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	// Rename is acked immediately while the turn is gated (stashed);
	// shutdown must journal it before the actor exits, not drop it.
	let reply = host
		.execute("session.rename", json!({"session_id": session_id, "title": "Shutdown Title"}))
		.await
		.expect("rename queued");
	assert_eq!(reply["title"], "Shutdown Title");
	host.shutdown().await;
	let events = stored_events(&store, &session_id);
	let titles: Vec<&str> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::SessionRenamed { title } => Some(title.as_str()),
			_ => None,
		})
		.collect();
	assert_eq!(titles, vec!["Shutdown Title"]);
}

#[tokio::test]
async fn transient_stream_error_is_retried_before_journaling() {
	struct FlakyModel {
		calls: Arc<Mutex<usize>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for FlakyModel {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			let call = {
				let mut locked = self.calls.lock().expect("calls");
				*locked += 1;
				*locked
			};
			if call == 1 {
				return Err(ApiError::new(ErrorCode::Network, "down"));
			}
			Ok(ModelResponse {
				text:          "ok".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}

	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(0usize));
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(FlakyModel { calls: Arc::clone(&calls) }),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(*calls.lock().expect("calls"), 2);
	host.shutdown().await;
}

#[tokio::test]
async fn invalid_request_stream_error_is_terminal_and_not_retried() {
	// Provider HTTP 400 surfaces as `InvalidRequest` (router
	// `status_error`); the turn retry predicate covers only
	// transient codes, so even an error mentioning
	// `reasoning_effort` must end the turn after one call.
	struct RejectingModel {
		calls: Arc<Mutex<usize>>,
		seen:  Arc<Mutex<Vec<(Option<String>, Option<u64>)>>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for RejectingModel {
		async fn stream(
			&self,
			request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			*self.calls.lock().expect("calls") += 1;
			self
				.seen
				.lock()
				.expect("seen")
				.push((request.thinking_level.clone(), request.max_output_tokens));
			Err(ApiError::new(ErrorCode::InvalidRequest, "unsupported reasoning_effort value"))
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(0usize));
	let seen = Arc::new(Mutex::new(Vec::new()));
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(RejectingModel { calls: Arc::clone(&calls), seen: Arc::clone(&seen) }),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({
				"session_id": session_id,
				"prompt_id": "p1",
				"text": "hi",
				"model": "m",
				"thinking_level": "  high  ",
				"max_output_tokens": 42
			}),
		)
		.await
		.expect("prompt");
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(*calls.lock().expect("calls"), 1, "invalid request must not be retried");
	assert_eq!(
		*seen.lock().expect("seen"),
		vec![(Some("high".to_string()), Some(42))],
		"trimmed per-prompt fields reach the gateway"
	);
	let finished = sink_events
		.lock()
		.expect("events")
		.iter()
		.find_map(|event| match event {
			AgentEvent::TurnFinished { status, .. } => Some(*status),
			_ => None,
		});
	assert_eq!(finished, Some(TurnStatus::Failed));
	host.shutdown().await;
}

#[tokio::test]
async fn length_truncated_tool_calls_are_skipped_not_executed() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![ToolCall {
			id:        "c1".to_string(),
			name:      "write".to_string(),
			arguments: json!({"path": "a.txt", "content": "x"}),
		}],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("length".to_string()),
	});
	responses.push_back(ModelResponse {
		text:          "ok".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	let workspace: Arc<dyn Workspace> = Arc::new(MemoryWorkspace::default());
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::clone(&workspace),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	let events = sink_events.lock().expect("events");
	assert!(
		events.iter().any(|event| matches!(
			event,
			AgentEvent::ToolResult { ok, error, .. }
				if !*ok && error.as_ref().is_some_and(|e| e.message.contains("skipped"))
		)),
		"skipped tool result journaled: {events:?}"
	);
	drop(events);
	assert!(
		workspace.read_text("a.txt", None, None).await.is_err(),
		"truncated write must not execute"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn bash_progress_emits_tool_update_before_tool_result() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![ToolCall {
			id:        "c1".to_string(),
			name:      "bash".to_string(),
			arguments: json!({"command": "printf hello"}),
		}],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	});
	responses.push_back(ModelResponse {
		text:          "done".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(ProgressShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	let events = sink_events.lock().expect("events");
	let started = events
		.iter()
		.position(|event| matches!(event, AgentEvent::ToolStarted { call_id, .. } if call_id == "c1"))
		.expect("tool.started");
	let result = events
		.iter()
		.position(|event| matches!(event, AgentEvent::ToolResult { call_id, .. } if call_id == "c1"))
		.expect("tool.result");
	let updates: Vec<(usize, &str)> = events
		.iter()
		.enumerate()
		.filter_map(|(index, event)| match event {
			AgentEvent::ToolUpdate { call_id, text, .. } if call_id == "c1" => {
				Some((index, text.as_str()))
			},
			_ => None,
		})
		.collect();
	assert!(!updates.is_empty(), "tool.update emitted: {events:?}");
	assert_eq!(updates.iter().map(|(_, text)| *text).collect::<String>(), "hello");
	assert!(
		updates
			.iter()
			.all(|(index, _)| *index > started && *index < result),
		"updates ordered between start and result: {events:?}"
	);
	assert!(
		events.iter().any(|event| matches!(
			event,
			AgentEvent::ToolResult { call_id, ok, content: Some(content), .. }
				if call_id == "c1" && *ok && content.contains("hello")
		)),
		"final result authoritative: {events:?}"
	);
	drop(events);
	host.shutdown().await;
}

/// Workspace double whose reads rendezvous: each `read_text` records
/// the in-flight count and waits at a barrier until `parties` reads
/// are concurrently inside, so a sequential executor times out and
/// fails the read instead of hanging the test.
struct BarrierWorkspace {
	files:         Mutex<HashMap<String, String>>,
	barrier:       Arc<tokio::sync::Barrier>,
	in_flight:     std::sync::atomic::AtomicUsize,
	max_in_flight: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl Workspace for BarrierWorkspace {
	async fn read_text(
		&self,
		path: &str,
		_offset: Option<i64>,
		_limit: Option<usize>,
	) -> Result<String> {
		// Missing files (e.g. context-file probes at turn start)
		// fail fast without rendezvousing; only seeded files wait.
		let Some(text) = self.files.lock().expect("files").get(path).cloned() else {
			return Err(ApiError::new(ErrorCode::NotFound, "file not found"));
		};
		let now_in_flight = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
		self
			.max_in_flight
			.fetch_max(now_in_flight, Ordering::SeqCst);
		let rendezvous = tokio::time::timeout(Duration::from_secs(2), self.barrier.wait()).await;
		self.in_flight.fetch_sub(1, Ordering::SeqCst);
		if rendezvous.is_err() {
			return Err(ApiError::internal("reads did not overlap"));
		}
		Ok(text)
	}

	async fn write_text(&self, path: &str, content: &str) -> Result<()> {
		self
			.files
			.lock()
			.expect("files")
			.insert(path.to_string(), content.to_string());
		Ok(())
	}

	async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
		Err(ApiError::internal("edit not used by barrier workspace"))
	}
}

#[tokio::test]
async fn consecutive_read_only_calls_run_concurrently_and_journal_in_call_order() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut files = HashMap::new();
	files.insert("a.txt".to_string(), "A".to_string());
	files.insert("b.txt".to_string(), "B".to_string());
	files.insert("c.txt".to_string(), "C".to_string());
	let barrier_workspace = Arc::new(BarrierWorkspace {
		files:         Mutex::new(files),
		barrier:       Arc::new(tokio::sync::Barrier::new(3)),
		in_flight:     std::sync::atomic::AtomicUsize::new(0),
		max_in_flight: std::sync::atomic::AtomicUsize::new(0),
	});
	let workspace: Arc<dyn Workspace> = barrier_workspace.clone();
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:        "c1".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "a.txt"}),
			},
			ToolCall {
				id:        "c2".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "b.txt"}),
			},
			ToolCall {
				id:        "c3".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "c.txt"}),
			},
		],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	});
	responses.push_back(ModelResponse {
		text:          "ok".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		workspace,
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert!(
		barrier_workspace.max_in_flight.load(Ordering::SeqCst) >= 2,
		"consecutive reads overlapped (max in flight {})",
		barrier_workspace.max_in_flight.load(Ordering::SeqCst)
	);
	let events = sink_events.lock().expect("events");
	let started: Vec<String> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
			_ => None,
		})
		.collect();
	let results: Vec<(String, bool, Option<String>)> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolResult { call_id, ok, content, .. } => {
				Some((call_id.clone(), *ok, content.clone()))
			},
			_ => None,
		})
		.collect();
	assert_eq!(started, ["c1", "c2", "c3"]);
	assert_eq!(results, vec![
		("c1".to_string(), true, Some("A".to_string())),
		("c2".to_string(), true, Some("B".to_string())),
		("c3".to_string(), true, Some("C".to_string())),
	]);
	let last_started_at = events
		.iter()
		.rposition(|event| matches!(event, AgentEvent::ToolStarted { .. }))
		.expect("tool started events");
	let first_result_at = events
		.iter()
		.position(|event| matches!(event, AgentEvent::ToolResult { .. }))
		.expect("tool result events");
	assert!(last_started_at < first_result_at, "all ToolStarted events precede execution results");
	drop(events);
	host.shutdown().await;
}

#[tokio::test]
async fn mixed_batch_keeps_order_and_mutating_tools_stay_sequential() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let workspace: Arc<dyn Workspace> = Arc::new(MemoryWorkspace::default());
	workspace
		.write_text("a.txt", "old")
		.await
		.expect("seed file");
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:        "c1".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "a.txt"}),
			},
			ToolCall {
				id:        "c2".to_string(),
				name:      "write".to_string(),
				arguments: json!({"path": "a.txt", "content": "new"}),
			},
			ToolCall {
				id:        "c3".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "a.txt"}),
			},
		],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	});
	responses.push_back(ModelResponse {
		text:          "ok".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::clone(&workspace),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	let events = sink_events.lock().expect("events");
	let started: Vec<String> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
			_ => None,
		})
		.collect();
	let results: Vec<(String, bool, Option<String>)> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolResult { call_id, ok, content, .. } => {
				Some((call_id.clone(), *ok, content.clone()))
			},
			_ => None,
		})
		.collect();
	assert_eq!(started, ["c1", "c2", "c3"]);
	// The write in the middle is sequential: the first read sees the
	// old content, the trailing read sees the new content.
	assert_eq!(results, vec![
		("c1".to_string(), true, Some("old".to_string())),
		("c2".to_string(), true, Some("ok".to_string())),
		("c3".to_string(), true, Some("new".to_string())),
	]);
	drop(events);
	host.shutdown().await;
}

#[test]
fn project_journal_event_passes_ts_reasoning_and_usage() {
	use crate::domain::ModelUsage;

	let usage = ModelUsage {
		input_tokens: Some(10),
		output_tokens: Some(5),
		cache_read_tokens: Some(2),
		cache_write_tokens: None,
		reasoning_tokens: None,
		..Default::default()
	};
	let event = JournalEvent {
		seq:      2,
		event_id: "ev-2".to_string(),
		ts:       1234,
		kind:     EventKind::AssistantMessage {
			turn_id: "t-1".to_string(),
			data:    AssistantMessageData {
				text:       "answer".to_string(),
				tool_calls: Vec::new(),
				reasoning:  "thinking".to_string(),
				usage:      Some(usage.clone()),
				model:      Some("m-1".to_string()),
				synthetic:  false,
				step_index: 0,
			},
		},
	};
	match project_journal_event("s-1", &event, None) {
		Some(AgentEvent::AssistantMessage {
			session_id,
			seq,
			ts,
			turn_id,
			text,
			reasoning,
			usage: projected_usage,
			model,
			..
		}) => {
			assert_eq!(session_id, "s-1");
			assert_eq!(seq, 2);
			assert_eq!(ts, 1234);
			assert_eq!(turn_id, "t-1");
			assert_eq!(text, "answer");
			assert_eq!(reasoning, "thinking");
			assert_eq!(projected_usage, Some(usage));
			assert_eq!(model.as_deref(), Some("m-1"));
		},
		other => panic!("unexpected projection: {other:?}"),
	}

	let tool_event = JournalEvent {
		seq:      3,
		event_id: "ev-3".to_string(),
		ts:       1235,
		kind:     EventKind::ToolResult {
			turn_id: "t-1".to_string(),
			data:    ToolResultData {
				call_id:             "call-1".to_string(),
				name:                None,
				ok:                  true,
				content:             Some("ok".to_string()),
				error:               None,
				truncated:           false,
				edit_context_before: Some("before".to_string()),
				edit_context_after:  Some("after".to_string()),
				details:             Some(json!({"phases": [{"name": "P", "tasks": []}]})),
				duration_ms:         Some(42),
				step_index:          0,
			},
		},
	};
	match project_journal_event("s-1", &tool_event, None) {
		Some(AgentEvent::ToolResult {
			seq,
			ts,
			edit_context_before,
			edit_context_after,
			details,
			duration_ms,
			..
		}) => {
			assert_eq!(seq, 3);
			assert_eq!(ts, 1235);
			assert_eq!(edit_context_before.as_deref(), Some("before"));
			assert_eq!(edit_context_after.as_deref(), Some("after"));
			assert_eq!(details, Some(json!({"phases": [{"name": "P", "tasks": []}]})));
			assert_eq!(duration_ms, Some(42));
		},
		other => panic!("unexpected projection: {other:?}"),
	}

	let finished_event = JournalEvent {
		seq:      4,
		event_id: "ev-4".to_string(),
		ts:       1236,
		kind:     EventKind::TurnFinished {
			turn_id: "t-1".to_string(),
			data:    TurnFinishedData {
				status:  TurnStatus::Completed,
				error:   None,
				reason:  None,
				summary: None,
			},
		},
	};
	match project_journal_event("s-1", &finished_event, None) {
		Some(AgentEvent::TurnFinished { seq, ts, .. }) => {
			assert_eq!(seq, 4);
			assert_eq!(ts, 1236);
		},
		other => panic!("unexpected projection: {other:?}"),
	}
}

fn test_host(
	store: Arc<MemorySessionLog>,
	sink_events: Arc<Mutex<Vec<AgentEvent>>>,
	texts: &[&str],
) -> Arc<AppHost> {
	let mut responses = std::collections::VecDeque::new();
	for text in texts {
		responses.push_back(ModelResponse {
			text:          (*text).to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: None,
		});
	}
	AppHost::new(
		store,
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: sink_events }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	)
}

fn stored_events(store: &MemorySessionLog, session_id: &str) -> Vec<JournalEvent> {
	let sessions = store.sessions.lock().expect("sessions");
	let (_, events) = sessions.get(session_id).expect("stored session");
	events.lock().expect("events").clone()
}

async fn create_and_prompt(host: &AppHost, text: &str, model: &str) -> String {
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": text, "model": model}),
		)
		.await
		.expect("prompt");
	session_id
}

#[tokio::test]
async fn per_turn_model_is_stamped_in_journal_and_live_event() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let session_id = create_and_prompt(&host, "hello", "m-stamp").await;
	wait_for_completed(&sink_events, 1).await;

	let events = stored_events(&store, &session_id);
	let stamped = events.iter().any(|event| match &event.kind {
		EventKind::AssistantMessage { data, .. } => data.model.as_deref() == Some("m-stamp"),
		_ => false,
	});
	assert!(stamped, "assistant journal entry must carry the per-turn model");
	let live = sink_events
		.lock()
		.expect("sink")
		.iter()
		.any(|event| match event {
			AgentEvent::AssistantMessage { model, .. } => model.as_deref() == Some("m-stamp"),
			_ => false,
		});
	assert!(live, "live assistant.message must carry the per-turn model");
	host.shutdown().await;
}

#[tokio::test]
async fn rename_appends_journal_entry_and_rejects_empty_title() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let session_id = create_and_prompt(&host, "hello", "m").await;
	wait_for_completed(&sink_events, 1).await;

	let renamed = host
		.execute("session.rename", json!({"session_id": session_id, "title": "  My\nTitle  "}))
		.await
		.expect("rename active");
	assert_eq!(renamed["title"], "My Title");

	let error = host
		.execute("session.rename", json!({"session_id": session_id, "title": "   "}))
		.await
		.expect_err("empty title must fail");
	assert_eq!(error.code, ErrorCode::InvalidRequest);

	host
		.execute("session.rename", json!({"session_id": session_id, "title": "Second"}))
		.await
		.expect("rename again");

	let events = stored_events(&store, &session_id);
	let titles: Vec<&str> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::SessionRenamed { title } => Some(title.as_str()),
			_ => None,
		})
		.collect();
	assert_eq!(titles, vec!["My Title", "Second"]);
	assert_eq!(history_snapshot_from_events(&events).entries.len(), 2);
	let live = sink_events
		.lock()
		.expect("sink")
		.iter()
		.any(|event| match event {
			AgentEvent::SessionRenamed { title, .. } => title == "My Title",
			_ => false,
		});
	assert!(live, "live session.renamed must be emitted");

	// Inactive path: after shutdown the rename appends through a fresh writer.
	host.shutdown().await;
	host
		.execute("session.rename", json!({"session_id": session_id, "title": "Third"}))
		.await
		.expect("rename inactive");
	let events = stored_events(&store, &session_id);
	assert!(
		matches!(events.last().map(|event| &event.kind), Some(EventKind::SessionRenamed { title }) if title.as_str() == "Third")
	);
}

#[tokio::test]
async fn fork_via_wire_copies_prefix_or_all_and_activates() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let source_id = create_and_prompt(&host, "hello", "m").await;
	wait_for_completed(&sink_events, 1).await;

	let forked = host
		.execute("session.fork", json!({"session_id": source_id, "at_seq": 1}))
		.await
		.expect("fork prefix");
	assert_eq!(forked["session"]["header"]["parent_session_id"].as_str(), Some(source_id.as_str()));
	assert_eq!(forked["session"]["header"]["forked_from_seq"], 1);
	assert_eq!(
		forked["session"]["timeline"]
			.as_array()
			.expect("timeline")
			.len(),
		1
	);
	assert_eq!(
		forked["session"]["interrupted_turns"]
			.as_array()
			.expect("interrupted turns")
			.len(),
		0
	);
	assert_eq!(
		forked["session"]["interrupted_calls"]
			.as_array()
			.expect("interrupted calls")
			.len(),
		0
	);

	let forked_all = host
		.execute("session.fork", json!({"session_id": source_id}))
		.await
		.expect("fork all");
	assert_eq!(forked_all["session"]["header"]["forked_from_seq"], 3);
	assert_eq!(
		forked_all["session"]["timeline"]
			.as_array()
			.expect("timeline")
			.len(),
		3
	);

	assert_eq!(stored_events(&store, &source_id).len(), 3);
	host.shutdown().await;
}

#[tokio::test]
async fn open_and_fork_snapshots_elide_oversized_attachment_payloads() {
	use crate::domain::{
		Attachment, ELIDED_ATTACHMENT_DATA, SNAPSHOT_PARCEL_BUDGET_BYTES, snapshot_parcel_cost,
	};

	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();

	// Seed a journaled user message carrying a 2 MiB inline payload
	// (post blob-resolve shape) directly in the memory store.
	{
		let sessions = store.sessions.lock().expect("sessions");
		let (_, events) = sessions.get(&session_id).expect("stored session");
		events.lock().expect("events").push(JournalEvent {
			seq:      1,
			event_id: "ev-big-attachment".to_string(),
			ts:       0,
			kind:     EventKind::UserMessage {
				turn_id: "t-big".to_string(),
				data:    UserMessageData {
					text:        "see attached".to_string(),
					prompt_id:   Some("p-big".to_string()),
					attachments: vec![Attachment {
						kind:        "image".to_string(),
						mime:        "image/png".to_string(),
						name:        Some("big.png".to_string()),
						data_base64: "A".repeat(2 * 1024 * 1024).into(),
						staged_path: None,
					}],
				},
			},
		});
	}

	for (method, params) in [
		("session.open", json!({"session_id": session_id})),
		("session.fork", json!({"session_id": session_id})),
	] {
		let response = host.execute(method, params).await.expect("snapshot reply");
		let snapshot: SessionSnapshot =
			serde_json::from_value(response["session"].clone()).expect("decode snapshot");
		let cost = snapshot_parcel_cost(&snapshot).expect("cost");
		assert!(cost <= SNAPSHOT_PARCEL_BUDGET_BYTES, "{method} cost {cost} over budget");
		assert!(
			response.to_string().len() <= SNAPSHOT_PARCEL_BUDGET_BYTES,
			"{method} reply JSON over budget"
		);
		let attachment = &snapshot.timeline[0];
		let crate::domain::TimelineItem::Message { attachments, .. } = attachment else {
			panic!("{method}: first timeline item is the user message");
		};
		assert_eq!(attachments[0].data_base64.as_ref(), ELIDED_ATTACHMENT_DATA, "{method}");
		assert_eq!(attachments[0].name.as_deref(), Some("big.png"), "{method} shell kept");
	}
	// The journal itself is untouched: elision is snapshot-only.
	let events = stored_events(&store, &session_id);
	assert!(matches!(&events[0].kind, EventKind::UserMessage { data, .. }
			if data.attachments[0].data_base64.len() == 2 * 1024 * 1024));
	host.shutdown().await;
}

#[tokio::test]
async fn rewind_via_wire_truncates_to_prefix_restores_text_and_continues() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host =
		test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok-one", "ok-two", "ok-three"]);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
		)
		.await
		.expect("first prompt");
	wait_for_completed(&sink_events, 1).await;
	let second = host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("second prompt");
	assert_eq!(second["seq"], 4, "second user message seq: {second}");
	wait_for_completed(&sink_events, 2).await;
	assert_eq!(stored_events(&store, &session_id).len(), 6);

	let rewound = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 4}))
		.await
		.expect("rewind");
	assert_eq!(rewound["text"], "second");
	assert_eq!(rewound["session_id"], session_id.as_str());
	assert!(
		sink_events
			.lock()
			.expect("sink")
			.iter()
			.any(|event| matches!(event, AgentEvent::SessionRewound { target_seq: 4, .. })),
		"session.rewound live event emitted"
	);
	let kept = stored_events(&store, &session_id);
	assert_eq!(kept.len(), 3, "only the first turn survives: {kept:?}");
	assert!(matches!(&kept[0].kind, EventKind::UserMessage { .. }));

	// The rewound prompt_id is retryable (records rebuilt from prefix)
	// and the session continues normally on the truncated history.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("resend after rewind");
	wait_for_completed(&sink_events, 3).await;
	let after = stored_events(&store, &session_id);
	assert_eq!(after.len(), 6);
	assert_eq!(after[3].seq, 4, "seqs resume from the truncated prefix");
	host.shutdown().await;
}

#[tokio::test]
async fn rewind_to_oldest_user_message_leaves_empty_prefix() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host =
		test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok-one", "ok-two", "ok-three"]);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	for (index, (prompt_id, text)) in [("p1", "first"), ("p2", "second")].into_iter().enumerate() {
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": prompt_id, "text": text, "model": "m"}),
			)
			.await
			.expect("prompt");
		// Wait for this turn to finish before the next prompt, so the
		// next prompt is its own turn (not a steer into this one).
		wait_for_completed(&sink_events, index + 1).await;
	}

	let rewound = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 1}))
		.await
		.expect("rewind oldest");
	assert_eq!(rewound["text"], "first");
	assert!(stored_events(&store, &session_id).is_empty(), "clean empty prefix");
	let opened = host
		.execute("session.open", json!({"session_id": session_id}))
		.await
		.expect("reopen after rewind");
	assert!(
		opened["session"].get("events").is_none(),
		"snapshot must not duplicate the journal events"
	);
	assert_eq!(
		opened["session"]["timeline"]
			.as_array()
			.expect("timeline")
			.len(),
		0
	);

	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p3", "text": "again", "model": "m"}),
		)
		.await
		.expect("prompt after root rewind");
	wait_for_completed(&sink_events, 3).await;
	assert_eq!(stored_events(&store, &session_id).len(), 3);
	host.shutdown().await;
}

#[tokio::test]
async fn rewind_rejects_unknown_and_non_user_seq_without_mutating() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let session_id = create_and_prompt(&host, "hello", "m").await;
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(stored_events(&store, &session_id).len(), 3);

	for seq in [99u64, 2, 0] {
		let result = host
			.execute("session.rewind", json!({"session_id": session_id, "seq": seq}))
			.await;
		assert!(result.is_err(), "seq {seq} must be rejected: {result:?}");
		assert_eq!(stored_events(&store, &session_id).len(), 3, "seq {seq} left journal intact");
	}
	host.shutdown().await;
}

#[tokio::test]
async fn rewind_running_turn_cancels_first_and_drops_queue() {
	struct GateFirstModel {
		release:  Arc<tokio::sync::Notify>,
		calls:    Arc<Mutex<usize>>,
		requests: Arc<Mutex<Vec<Vec<Message>>>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for GateFirstModel {
		async fn stream(
			&self,
			request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			let call = {
				let mut calls = self.calls.lock().expect("calls");
				let call = *calls;
				*calls += 1;
				call
			};
			self
				.requests
				.lock()
				.expect("requests")
				.push(request.materialized_messages());
			if call == 0 {
				self.release.notified().await;
			}
			Ok(ModelResponse {
				text:          if call == 0 {
					"one".to_string()
				} else {
					"ok".to_string()
				},
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let release = Arc::new(tokio::sync::Notify::new());
	let store = Arc::new(MemorySessionLog::default());
	let store_dyn: Arc<dyn SessionLog> = store.clone();
	let host = AppHost::new(
		store_dyn,
		Arc::new(GateFirstModel {
			release:  Arc::clone(&release),
			calls:    Arc::new(Mutex::new(0)),
			requests: Arc::clone(&requests),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
		)
		.await
		.expect("first prompt");
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	while requests.lock().expect("requests").is_empty() {
		assert!(std::time::Instant::now() < deadline, "first model call did not start");
		tokio::time::sleep(std::time::Duration::from_millis(10)).await;
	}
	// Steer queued behind the running (gated) turn.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("steer prompt accepted");

	// Rewind the running turn's own user message: the turn is cancelled
	// first (abort-drop), then the journal truncates before seq 1.
	let rewind_host = Arc::clone(&host);
	let rewind_session = session_id.clone();
	let rewind_task = tokio::spawn(async move {
		rewind_host
			.execute("session.rewind", json!({"session_id": rewind_session, "seq": 1}))
			.await
	});
	release.notify_one();
	let rewound = rewind_task
		.await
		.expect("rewind task")
		.expect("rewind running turn");
	assert_eq!(rewound["text"], "first");
	assert!(stored_events(&store, &session_id).is_empty(), "running turn dropped from journal");
	let queue = host
		.execute("queue.list", json!({"session_id": session_id}))
		.await
		.expect("queue list");
	assert_eq!(queue["queue"].as_array().expect("queue").len(), 0, "queued steer dropped");

	// Session continues: the dropped steer prompt_id is retryable.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("resend after rewind");
	// Poll the journal (not completed-turn count): the cancelled turn
	// may or may not have raced to a Completed finish before the
	// cancel landed, and that finish is truncated away either way.
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	loop {
		if stored_events(&store, &session_id).len() >= 3 {
			break;
		}
		assert!(std::time::Instant::now() < deadline, "resent turn did not journal");
		tokio::time::sleep(std::time::Duration::from_millis(10)).await;
	}
	let events = stored_events(&store, &session_id);
	assert_eq!(events.len(), 3);
	assert!(matches!(
		&events[0].kind,
		EventKind::UserMessage { data, .. } if data.text == "second"
	));
	host.shutdown().await;
}

/// Test rows with the linear prev-entry parent chain the fold
/// would have assigned (`parent_seq` = previous row's seq).
fn history_entries(messages: Vec<Message>, seqs: &[u64]) -> Vec<HistoryEntry> {
	let mut parent_seq = None;
	messages
		.into_iter()
		.zip(seqs)
		.map(|(message, seq)| {
			let entry = HistoryEntry::new(*seq, parent_seq, message, 0);
			parent_seq = Some(*seq);
			entry
		})
		.collect()
}

fn test_actor(files: &[(&str, &str)]) -> SessionActor {
	test_actor_with_external(files, Vec::new())
}

fn test_actor_with_external(
	files: &[(&str, &str)],
	external: Vec<(String, String)>,
) -> SessionActor {
	let mut map = HashMap::new();
	for (path, content) in files {
		map.insert((*path).to_string(), (*content).to_string());
	}
	SessionActor::new(
		"s-test".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: Arc::new(Mutex::new(Vec::new())), seq: 0 }),
		Vec::new(),
		HashMap::new(),
		None,
		Vec::new(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(std::collections::VecDeque::new()),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace {
			files: Mutex::new(HashMap::new()),
			external,
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files: Arc::new(Mutex::new(Vec::new())),
		}),
		"test".to_string(),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch { files: Mutex::new(map) }),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	)
}

#[test]
fn merge_prompt_records_drains_shared_and_keeps_folded() {
	fn record(text: &str, seq: Option<u64>) -> PromptRecord {
		PromptRecord {
			text: text.to_string(),
			turn_id: "t-1".to_string(),
			seq,
			attachments: Vec::new(),
		}
	}
	let mut actor = test_actor(&[]);
	actor
		.prompt_records
		.insert("base".to_string(), record("base ask", Some(1)));
	actor
		.prompt_records
		.insert("dropped".to_string(), record("queued ask", None));
	// Turn start: map is taken into the shared slot, not cloned.
	let shared = Arc::new(std::sync::Mutex::new(std::mem::take(&mut actor.prompt_records)));
	assert!(actor.prompt_records.is_empty());
	{
		let mut locked = shared.lock().expect("shared");
		locked.remove("dropped");
		locked.insert("steer".to_string(), record("steer ask", Some(3)));
	}
	// Fold-inserted during the turn (absorbed steer duplicate).
	actor
		.prompt_records
		.insert("steer".to_string(), record("steer ask", Some(3)));
	actor.merge_prompt_records(&shared);
	assert!(shared.lock().expect("shared").is_empty(), "drained by move");
	assert_eq!(actor.prompt_records["base"].text, "base ask");
	assert_eq!(actor.prompt_records["steer"].seq, Some(3));
	assert!(!actor.prompt_records.contains_key("dropped"), "mid-turn drop stays retryable");
	assert_eq!(actor.prompt_records.len(), 2);
}

#[test]
fn build_model_request_mirror_tracks_history_mutations() {
	fn event(seq: u64, kind: EventKind) -> JournalEvent {
		JournalEvent { seq, event_id: format!("ev-{seq}"), ts: seq, kind }
	}
	fn assert_mirrored(actor: &SessionActor, request: &ModelRequest) {
		let expected: Vec<(MessageRole, String, Option<String>)> = actor
			.history
			.iter()
			.map(|entry| {
				(entry.message.role, entry.message.text.clone(), entry.message.tool_call_id.clone())
			})
			.collect();
		let actual: Vec<(MessageRole, String, Option<String>)> = request
			.messages
			.iter()
			.map(|message| (message.role, message.text.clone(), message.tool_call_id.clone()))
			.collect();
		assert_eq!(actual, expected);
	}
	let mut actor = test_actor(&[]);
	actor.apply_history(&event(1, EventKind::UserMessage {
		turn_id: "t-1".to_string(),
		data:    UserMessageData {
			text:        "hello".to_string(),
			prompt_id:   None,
			attachments: Vec::new(),
		},
	}));
	actor.apply_history(&event(2, EventKind::AssistantMessage {
		turn_id: "t-1".to_string(),
		data:    AssistantMessageData {
			text:       "calling".to_string(),
			tool_calls: vec![ToolCall {
				id:        "call-1".to_string(),
				name:      "bash".to_string(),
				arguments: json!({}),
			}],
			reasoning:  String::new(),
			usage:      None,
			model:      None,
			synthetic:  false,
			step_index: 0,
		},
	}));
	actor.apply_history(&event(3, EventKind::ToolResult {
		turn_id: "t-1".to_string(),
		data:    ToolResultData {
			call_id:             "call-1".to_string(),
			name:                Some("bash".to_string()),
			ok:                  true,
			content:             Some("ok".to_string()),
			error:               None,
			truncated:           false,
			edit_context_before: None,
			edit_context_after:  None,
			details:             None,
			duration_ms:         None,
			step_index:          0,
		},
	}));
	let first = actor.build_model_request("m", &[], None, None);
	assert_mirrored(&actor, &first);
	assert_eq!(first.messages.len(), 3);
	let (override_index, override_message) = first
		.first_user_override
		.as_ref()
		.expect("first-user override");
	assert_eq!(*override_index, 0);
	assert!(override_message.text.contains("Workspace: test\n\nhello"), "{}", override_message.text);
	assert_eq!(first.materialized_messages()[0].text, override_message.text);
	// Unchanged history: the next step reuses the same snapshot.
	let second = actor.build_model_request("m", &[], None, None);
	assert!(Arc::ptr_eq(&first.messages, &second.messages), "mirror must be shared");
	drop(second);
	// Live append: mirror picks up only the new entry, and the
	// earlier in-flight snapshot stays frozen.
	actor.apply_history(&event(4, EventKind::UserMessage {
		turn_id: "t-1".to_string(),
		data:    UserMessageData {
			text:        "again".to_string(),
			prompt_id:   None,
			attachments: Vec::new(),
		},
	}));
	let third = actor.build_model_request("m", &[], None, None);
	assert_eq!(first.messages.len(), 3, "in-flight snapshot must stay frozen");
	assert_mirrored(&actor, &third);
	assert_eq!(third.messages[3].text, "again");
	// Unpaired append + sanitize: synthesized pairing row syncs.
	actor.apply_history(&event(5, EventKind::AssistantMessage {
		turn_id: "t-1".to_string(),
		data:    AssistantMessageData {
			text:       "more".to_string(),
			tool_calls: vec![ToolCall {
				id:        "call-2".to_string(),
				name:      "bash".to_string(),
				arguments: json!({}),
			}],
			reasoning:  String::new(),
			usage:      None,
			model:      None,
			synthetic:  false,
			step_index: 0,
		},
	}));
	actor.sanitize_in_place();
	let fourth = actor.build_model_request("m", &[], None, None);
	assert_mirrored(&actor, &fourth);
	let synthesized = fourth.messages.last().expect("synthesized tool result");
	assert_eq!(synthesized.role, MessageRole::Tool);
	assert_eq!(synthesized.text, "interrupted before execution; not retried");
	assert_eq!(synthesized.tool_call_id.as_deref(), Some("call-2"));
	// Compaction fold: summary heads the kept tail, and the
	// first-user override moves to the first real user message.
	actor.apply_history(&event(6, EventKind::ContextCompacted {
		summary:             "sum".to_string(),
		compacted_until_seq: 2,
		tokens_before:       0,
		tokens_after:        0,
		model:               None,
		usage:               None,
	}));
	let fifth = actor.build_model_request("m", &[], None, None);
	assert_mirrored(&actor, &fifth);
	assert!(
		fifth.messages[0]
			.text
			.starts_with(crate::ports::COMPACTION_SUMMARY_PREFIX)
	);
	assert!(
		fifth.messages[0]
			.text
			.contains("<summary>\nsum\n</summary>")
	);
	let (override_index, override_message) = fifth
		.first_user_override
		.as_ref()
		.expect("first-user override after compaction");
	assert_eq!(*override_index, 2);
	assert!(override_message.text.ends_with("again"), "{}", override_message.text);
}

#[tokio::test]
async fn compaction_at_threshold_journals_once_and_keeps_tail() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let big = "x".repeat(4000);
	let history = vec![
		Message::user(big.clone()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("second ask".to_string()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("third ask".to_string()),
		Message::assistant("third answer".to_string(), Vec::new()),
	];
	let mut actor = SessionActor::new(
		"s-test".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: Arc::clone(&writer_events), seq: 10 }),
		history_entries(history, &[1, 2, 3, 4, 5, 6]),
		HashMap::new(),
		Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) }),
		Vec::new(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(std::collections::VecDeque::from([ModelResponse {
				text:          "## Goals\nship the thing".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			}])),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		"test".to_string(),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch { files: Mutex::new(HashMap::new()) }),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	);
	let (_cancel_tx, cancel_rx) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel_rx, 400)
		.await;
	let journaled = writer_events.lock().expect("writer");
	assert_eq!(journaled.len(), 1);
	match &journaled[0].kind {
		EventKind::ContextCompacted {
			compacted_until_seq,
			tokens_before,
			tokens_after,
			summary,
			..
		} => {
			assert_eq!(*compacted_until_seq, 2);
			assert_eq!(*tokens_before, 900);
			// tokens_after includes the 400 system-block tokens
			// passed in plus the summary + kept tail estimates.
			assert!(*tokens_after >= 400, "tokens_after={tokens_after}");
			assert!(summary.contains("ship the thing"));
		},
		other => panic!("expected compaction event, got {other:?}"),
	}
	drop(journaled);
	assert_eq!(actor.history.len(), 5);
	assert!(actor.history[0].message.text.contains("ship the thing"));
	assert_eq!(actor.history[1].message.text, "second ask");
	// Compaction summary parents to the cut seq; kept tail rows
	// keep their folded linear parents.
	assert_eq!(actor.history[0].parent_seq, Some(2));
	assert_eq!(actor.history[1].parent_seq, Some(2));
	assert_eq!(actor.history[2].parent_seq, Some(3));
	assert_eq!(actor.history[1].seq, 3);
	// Second trigger over the same crossing is a no-op (anti-loop:
	// only the framed summary precedes the next user boundary).
	actor.last_context =
		Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) });
	actor
		.maybe_compact_history("m1", "test-turn", &cancel_rx, 0)
		.await;
	assert_eq!(writer_events.lock().expect("writer").len(), 1);
}

#[tokio::test]
async fn compaction_empty_summary_journals_billed_usage_only() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let big = "x".repeat(4000);
	let history = vec![
		Message::user(big.clone()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("second ask".to_string()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("third ask".to_string()),
		Message::assistant("third answer".to_string(), Vec::new()),
	];
	let mut actor = SessionActor::new(
		"s-test".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: Arc::clone(&writer_events), seq: 10 }),
		history_entries(history, &[1, 2, 3, 4, 5, 6]),
		HashMap::new(),
		Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) }),
		Vec::new(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(std::collections::VecDeque::from([ModelResponse {
				text:          "   ".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         Some(ModelUsage {
					input_tokens: Some(120),
					output_tokens: Some(30),
					..ModelUsage::default()
				}),
				finish_reason: None,
			}])),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		"test".to_string(),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch { files: Mutex::new(HashMap::new()) }),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	);
	let (_cancel_tx, cancel_rx) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel_rx, 0)
		.await;
	let journaled = writer_events.lock().expect("writer");
	assert_eq!(journaled.len(), 1);
	match &journaled[0].kind {
		EventKind::AssistantMessage { turn_id, data } => {
			assert_eq!(turn_id, "test-turn");
			assert!(data.synthetic);
			let usage = data.usage.as_ref().expect("billed usage journaled");
			assert_eq!(usage.input_tokens, Some(120));
			assert_eq!(usage.output_tokens, Some(30));
		},
		other => panic!("expected synthetic usage row, got {other:?}"),
	}
	drop(journaled);
	// History untouched: no summary folded in.
	assert_eq!(actor.history.len(), 6);
	assert_eq!(actor.history[0].message.text, big);
	assert_eq!(actor.history[0].parent_seq, None);
	assert_eq!(actor.history[1].parent_seq, Some(1));
}

#[tokio::test]
async fn context_blocks_include_rules_agents_append_in_order() {
	let actor = test_actor(&[]);
	actor
		.workspace
		.write_text(".omp/RULES.md", "rules-body-shared")
		.await
		.expect("write rules");
	actor
		.workspace
		.write_text(".omp/AGENTS.md", "shared-para")
		.await
		.expect("write config agents");
	actor
		.workspace
		.write_text("AGENTS.md", "shared-para\n\nplain-more")
		.await
		.expect("write plain agents");
	actor
		.workspace
		.write_text(".omp/APPEND_SYSTEM.md", "append-body")
		.await
		.expect("write append");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m1",
		&cancel_rx,
		"",
		"",
	)
	.await;
	assert_eq!(
		blocks.len(),
		2,
		"blank base prompt yields stable workspace + volatile model: {blocks:?}"
	);
	let block = &blocks[0];
	assert!(block.contains("- workspace: test"), "workspace line: {block}");
	assert!(!block.contains("- Model:"), "model line moved to volatile band: {block}");
	assert_eq!(blocks[1], "- Model: m1");
	let rules_at = block.find("rules-body-shared").expect("rules present");
	let plain_at = block.find("plain-more").expect("plain agents present");
	let append_at = block.find("append-body").expect("append present");
	assert!(rules_at < plain_at && plain_at < append_at, "order: {block}");
	assert!(!block.contains(".omp/AGENTS.md"), "contained earlier agents file deduped: {block}");
}

#[tokio::test]
async fn context_blocks_truncate_oversize_file() {
	let actor = test_actor(&[]);
	let big = "x".repeat(MAX_CONTEXT_FILE_BYTES + 100);
	actor
		.workspace
		.write_text("AGENTS.md", &big)
		.await
		.expect("write big agents");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m",
		&cancel_rx,
		"",
		"",
	)
	.await;
	let block = blocks
		.iter()
		.find(|block| block.contains("## Workspace"))
		.expect("workspace block");
	assert!(block.contains("[...truncated]"), "oversize file truncated: {block:.80}");
}

#[tokio::test]
async fn context_blocks_include_external_user_and_ancestor_files_in_depth_order() {
	let actor = test_actor_with_external(&[], vec![
		("/user/RULES.md".to_string(), "user-rules".to_string()),
		("/blank".to_string(), "  ".to_string()),
		("/ancestor/AGENTS.md".to_string(), "shared-para".to_string()),
		("/near/AGENTS.md".to_string(), "near-para".to_string()),
	]);
	actor
		.workspace
		.write_text("AGENTS.md", "shared-para\n\nroot-more")
		.await
		.expect("write root agents");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m",
		&cancel_rx,
		"",
		"",
	)
	.await;
	let block = blocks
		.iter()
		.find(|block| block.contains("## Workspace"))
		.expect("workspace block");
	let user_at = block.find("user-rules").expect("user file present");
	let near_at = block.find("near-para").expect("near ancestor present");
	let root_at = block.find("root-more").expect("root file present");
	assert!(user_at < near_at && near_at < root_at, "depth order user→ancestor→root: {block}");
	assert!(
		!block.contains("/ancestor/AGENTS.md"),
		"ancestor restated by closer root file deduped: {block}"
	);
	assert!(!block.contains("/blank"), "blank external renders as absent: {block}");
}

#[tokio::test]
async fn context_blocks_caps_keep_most_authoritative_tail() {
	let external: Vec<(String, String)> = (0..10)
		.map(|index| (format!("/ext-{index}.md"), format!("ext-body-{index}")))
		.collect();
	let actor = test_actor_with_external(&[], external);
	actor
		.workspace
		.write_text("AGENTS.md", "root-body")
		.await
		.expect("write root agents");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m",
		&cancel_rx,
		"",
		"",
	)
	.await;
	let block = blocks
		.iter()
		.find(|block| block.contains("## Workspace"))
		.expect("workspace block");
	assert_eq!(block.matches("<file path=").count(), MAX_CONTEXT_FILES, "file cap: {block}");
	assert!(block.contains("ext-body-9"), "nearest external kept: {block}");
	assert!(block.contains("root-body"), "root file kept over externals: {block}");
	assert!(!block.contains("ext-body-0"), "least authoritative dropped: {block}");
}

#[test]
fn date_cwd_prefix_touches_first_user_copy_only() {
	let mut history = vec![Message::system("s"), Message::user("hello"), Message::user("again")];
	prepend_date_cwd(&mut history, "ws", TEST_SESSION_CREATED_AT);
	assert!(
		history[1].text.starts_with("Date (UTC): 2024-01-15\n"),
		"exact session date prefix: {}",
		history[1].text
	);
	assert!(history[1].text.contains("\nWorkspace: ws\n\n"), "workspace line: {}", history[1].text);
	assert!(history[1].text.ends_with("hello"));
	assert_eq!(history[2].text, "again");
	assert_eq!(history[0].text, "s");
}

#[tokio::test]
async fn execute_glob_grep_ast_grep_and_think_via_memory_file_search() {
	let mut actor = test_actor(&[
		("src/main.rs", "fn main() { foo(1); }\nsecond line\n"),
		("src/lib.rs", "pub fn helper() { foo(2); }\n"),
		("notes.txt", "foo in text\n"),
	]);
	let (_tx, cancel) = watch::channel(false);

	let glob = actor
		.execute_tool("glob", &json!({"pattern": "**/*.rs"}), &cancel)
		.await
		.expect("glob executes");
	assert!(glob.ok);
	let glob_text = glob.content.expect("glob content");
	assert!(glob_text.contains("src/main.rs"), "glob lists rs files: {glob_text}");
	assert!(glob_text.contains("src/lib.rs"), "glob lists rs files: {glob_text}");
	assert!(!glob_text.contains("notes.txt"), "glob pattern filters txt: {glob_text}");

	let empty_glob = actor
		.execute_tool("glob", &json!({"pattern": "**/*.py"}), &cancel)
		.await
		.expect("glob executes");
	assert_eq!(empty_glob.content.as_deref(), Some("No files found matching pattern"));

	let grep = actor
		.execute_tool("grep", &json!({"pattern": "foo", "context": 1}), &cancel)
		.await
		.expect("grep executes");
	assert!(grep.ok);
	let grep_text = grep.content.expect("grep content");
	assert!(
		grep_text.contains("src/main.rs:1: fn main() { foo(1); }"),
		"grep formats matches: {grep_text}"
	);
	assert!(grep_text.contains("src/main.rs:2- second line"), "grep formats context: {grep_text}");

	let ast = actor
		.execute_tool("ast_grep", &json!({"pat": "foo"}), &cancel)
		.await
		.expect("ast_grep executes");
	assert!(ast.ok);
	let ast_text = ast.content.expect("ast_grep content");
	assert!(ast_text.contains("*1|fn main() { foo(1); }"), "ast_grep lines: {ast_text}");

	let think = actor
		.execute_tool("think", &json!({"thoughts": "draft"}), &cancel)
		.await
		.expect("think executes");
	assert!(think.ok);
	assert_eq!(think.content.as_deref(), Some("------"));
}

#[tokio::test]
async fn execute_search_tools_global_limit_skip_and_details() {
	let mut actor = test_actor(&[
		("r1/a.txt", "foo 1\nfoo 2\nfoo 3\n"),
		("r1/b.txt", "foo 4\nfoo 5\nfoo 6\n"),
		("r2/c.txt", "foo 7\nfoo 8\nfoo 9\n"),
	]);
	let (_tx, cancel) = watch::channel(false);

	// Global grep limit across roots: 3 from r1/a + 1 from r1/b fills
	// limit=4, so r2 is never queried.
	let limited = actor
		.execute_tool("grep", &json!({"pattern": "foo", "path": "r1;r2", "limit": 4}), &cancel)
		.await
		.expect("grep limited executes");
	assert!(limited.ok);
	let limited_text = limited.content.expect("grep limited content");
	assert!(limited_text.contains("foo 4"), "fourth match kept: {limited_text}");
	assert!(!limited_text.contains("foo 5"), "fifth match over limit: {limited_text}");
	assert!(!limited_text.contains("foo 7"), "second root over limit: {limited_text}");
	let details = limited.details.expect("grep limited details");
	assert_eq!(details["matches"], json!(4), "details: {details}");
	assert_eq!(details["matchingFiles"], json!(2), "details: {details}");
	assert_eq!(details["limit"], json!(4), "details: {details}");
	assert_eq!(details["skip"], json!(0), "details: {details}");
	assert_eq!(details["limitReached"], json!(false), "details: {details}");

	// Global grep skip counts matched files across roots: skip=1 drops
	// all of r1/a.txt, then r1/b.txt and r2/c.txt contribute 3 each.
	let skipped = actor
		.execute_tool(
			"grep",
			&json!({"pattern": "foo", "path": "r1;r2", "skip": 1, "limit": 10}),
			&cancel,
		)
		.await
		.expect("grep skipped executes");
	let skipped_text = skipped.content.expect("grep skipped content");
	assert!(!skipped_text.contains("foo 1"), "skipped file absent: {skipped_text}");
	assert!(skipped_text.contains("foo 4"), "second file kept: {skipped_text}");
	assert!(skipped_text.contains("foo 9"), "second root kept: {skipped_text}");
	let details = skipped.details.expect("grep skipped details");
	assert_eq!(details["matches"], json!(6), "details: {details}");
	assert_eq!(details["matchingFiles"], json!(3), "details: {details}");
	assert_eq!(details["skip"], json!(1), "details: {details}");

	// Skip past the end synthesizes the legacy wording from typed totals.
	let past_end = actor
		.execute_tool("grep", &json!({"pattern": "foo", "path": "r1;r2", "skip": 3}), &cancel)
		.await
		.expect("grep past end executes");
	assert_eq!(
		past_end.content.as_deref(),
		Some("No more results (3 files total; skip=3 is past the end)")
	);
	let details = past_end.details.expect("grep past end details");
	assert_eq!(details["matches"], json!(0), "details: {details}");
	assert_eq!(details["matchingFiles"], json!(3), "details: {details}");

	// No matches synthesizes the legacy empty wording.
	let none = actor
		.execute_tool("grep", &json!({"pattern": "absent", "path": "r1"}), &cancel)
		.await
		.expect("grep none executes");
	assert_eq!(none.content.as_deref(), Some("No matches found"));
	let details = none.details.expect("grep none details");
	assert_eq!(details["matches"], json!(0), "details: {details}");
	assert_eq!(details["matchingFiles"], json!(0), "details: {details}");

	// Global ast_grep skip counts matches across roots: skip=4 drops
	// foo 1..4 (r1/a all + r1/b first), returns foo 5..9.
	let ast = actor
		.execute_tool("ast_grep", &json!({"pat": "foo", "path": "r1;r2", "skip": 4}), &cancel)
		.await
		.expect("ast_grep executes");
	let ast_text = ast.content.expect("ast_grep content");
	assert!(!ast_text.contains("foo 1"), "skipped matches absent: {ast_text}");
	assert!(ast_text.contains("foo 5"), "fifth match kept: {ast_text}");
	assert!(ast_text.contains("foo 9"), "second root kept: {ast_text}");
	let details = ast.details.expect("ast_grep details");
	assert_eq!(details["totalMatches"], json!(9), "details: {details}");
	assert_eq!(details["matchesReturned"], json!(5), "details: {details}");
	assert_eq!(details["filesSearched"], json!(3), "details: {details}");
	assert_eq!(details["skip"], json!(4), "details: {details}");

	let ast_none = actor
		.execute_tool("ast_grep", &json!({"pat": "absent", "path": "r1"}), &cancel)
		.await
		.expect("ast_grep none executes");
	assert_eq!(ast_none.content.as_deref(), Some("No matches found"));
	let details = ast_none.details.expect("ast_grep none details");
	assert_eq!(details["totalMatches"], json!(0), "details: {details}");
	assert_eq!(details["matchesReturned"], json!(0), "details: {details}");

	// Global glob limit across roots.
	let glob = actor
		.execute_tool("glob", &json!({"pattern": "*.txt", "path": "r1;r2", "limit": 2}), &cancel)
		.await
		.expect("glob executes");
	let glob_text = glob.content.expect("glob content");
	assert!(glob_text.contains("r1/a.txt"), "glob first root: {glob_text}");
	assert!(glob_text.contains("r1/b.txt"), "glob first root: {glob_text}");
	assert!(!glob_text.contains("r2/c.txt"), "glob limit stops before r2: {glob_text}");
	let details = glob.details.expect("glob details");
	assert_eq!(details["count"], json!(2), "details: {details}");
	assert_eq!(details["limit"], json!(2), "details: {details}");
}

#[tokio::test]
async fn file_root_grep_skip_and_overlapping_glob_limits_are_global() {
	let mut actor = test_actor(&[
		("src/x/a.txt", "foo 1\n"),
		("src/x/b.txt", "foo 4\n"),
		("src/y/c.txt", "x\n"),
		("src/y/d.txt", "x\n"),
		("src/y/e.txt", "x\n"),
	]);
	let (_tx, cancel) = watch::channel(false);

	// Single-file roots still honor the global file skip: skip=1 drops
	// src/x/a.txt and emits only src/x/b.txt.
	let skipped = actor
		.execute_tool(
			"grep",
			&json!({"pattern": "foo", "path": "src/x/a.txt;src/x/b.txt", "skip": 1}),
			&cancel,
		)
		.await
		.expect("grep file roots executes");
	assert!(skipped.ok);
	let skipped_text = skipped.content.expect("grep file roots content");
	assert!(!skipped_text.contains("foo 1"), "first file skipped: {skipped_text}");
	assert!(skipped_text.contains("foo 4"), "second file kept: {skipped_text}");
	let details = skipped.details.expect("grep file roots details");
	assert_eq!(details["matches"], json!(1), "details: {details}");
	assert_eq!(details["matchingFiles"], json!(2), "details: {details}");

	// Overlapping roots must not starve the global glob limit: src/x
	// returns its two lexicographically-first paths, then src re-lists
	// them first and must still contribute three novel paths to reach
	// limit=5.
	let glob = actor
		.execute_tool(
			"glob",
			&json!({"pattern": "**/*.txt", "path": "src/x;src", "limit": 5}),
			&cancel,
		)
		.await
		.expect("glob overlapping roots executes");
	assert!(glob.ok);
	let glob_text = glob.content.expect("glob overlapping roots content");
	for path in ["src/x/a.txt", "src/x/b.txt", "src/y/c.txt", "src/y/d.txt", "src/y/e.txt"] {
		assert!(glob_text.contains(path), "missing {path}: {glob_text}");
	}
	let details = glob.details.expect("glob overlapping roots details");
	assert_eq!(details["count"], json!(5), "details: {details}");
}

#[tokio::test]
async fn execute_todo_phases_init_start_done_block_and_view() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);

	let init = actor
		.execute_tool(
			"todo",
			&json!({"op": "init", "list": [
				{"phase": "Foundation", "items": ["Scaffold", "Wire"]},
				{"phase": "Verification", "items": ["Run tests"]}
			]}),
			&cancel,
		)
		.await
		.expect("todo init");
	assert!(init.ok, "init must succeed: {:?}", init.error);
	let init_json: Value = init.details.clone().expect("todo details");
	assert_eq!(
		init.content.as_deref(),
		init_json["summary"].as_str(),
		"content is the compact summary only, JSON rides in details"
	);
	assert_eq!(init_json["phases"][0]["name"], "Foundation");
	assert_eq!(init_json["phases"][0]["tasks"][0]["status"], "in_progress");
	assert_eq!(init_json["phases"][0]["tasks"][1]["status"], "pending");
	assert!(
		init_json["summary"]
			.as_str()
			.expect("summary")
			.contains("Active phase 1/2 \"Foundation\" (0/2)")
	);

	let done = actor
		.execute_tool("todo", &json!({"op": "done", "task": "Scaffold"}), &cancel)
		.await
		.expect("todo done");
	assert!(done.ok);
	let done_json: Value = done.details.clone().expect("todo details");
	assert_eq!(done_json["phases"][0]["tasks"][0]["status"], "completed");
	assert_eq!(done_json["phases"][0]["tasks"][1]["status"], "in_progress");
	assert_eq!(done_json["completedTasks"], json!([{"phase": "Foundation", "content": "Scaffold"}]));

	let blocked = actor
		.execute_tool(
			"todo",
			&json!({"op": "block", "task": "Wire", "reason": "waiting on CI"}),
			&cancel,
		)
		.await
		.expect("todo block");
	assert!(blocked.ok);
	let blocked_json: Value = blocked.details.clone().expect("todo details");
	assert_eq!(blocked_json["phases"][0]["tasks"][1]["status"], "blocked");
	assert_eq!(blocked_json["phases"][0]["tasks"][1]["blocker"], "waiting on CI");

	let view = actor
		.execute_tool("todo", &json!({"op": "view"}), &cancel)
		.await
		.expect("todo view");
	assert!(view.ok);
	let view_json: Value = view.details.clone().expect("todo details");
	assert_eq!(view_json["phases"][0]["tasks"][1]["status"], "blocked");

	// A failing batch is discarded wholesale: Wire stays blocked.
	let failed = actor
		.execute_tool("todo", &json!({"op": "start", "task": "missing"}), &cancel)
		.await
		.expect("todo failure is a tool result");
	assert!(!failed.ok);
	assert!(
		failed
			.content
			.as_deref()
			.is_some_and(|content| content.contains("Errors:")),
		"failed content carries the summary errors line: {:?}",
		failed.content
	);
	let failed_json: Value = failed.details.clone().expect("todo details");
	assert_eq!(failed_json["phases"][0]["tasks"][1]["status"], "blocked");
	assert_eq!(
		failed.details.expect("failed todo details")["phases"][0]["tasks"][1]["status"],
		"blocked"
	);
}

struct ScriptedAsk {
	answers: Vec<AskAnswer>,
	seen:    Arc<Mutex<Option<Vec<AskQuestion>>>>,
}

#[async_trait::async_trait]
impl AskPort for ScriptedAsk {
	async fn ask(&self, prompt: AskPrompt, _cancel: CancelSignal) -> AskOutcome {
		*self.seen.lock().expect("seen") = Some(prompt.questions.clone());
		AskOutcome::Answered(self.answers.clone())
	}

	fn respond(&self, _request_id: &str, _answers: Vec<AskAnswer>, _cancelled: bool) -> Result<()> {
		Ok(())
	}

	fn set_foreground(&self, _active: bool) {}
}

struct ScriptedWebSearch;

#[async_trait::async_trait]
impl WebSearchPort for ScriptedWebSearch {
	async fn search(&self, request: &WebSearchRequest, _cancel: CancelSignal) -> Result<String> {
		Ok(format!("[1] Result for {}\n    https://example.com\n    snippet", request.query))
	}
}

#[tokio::test]
async fn execute_slice2_tools_web_search_ask_ast_edit_eval() {
	let seen = Arc::new(Mutex::new(None));
	let mut actor = test_actor(&[("src/main.rs", "fn main() { foo(1); }\n")]);
	actor.ask = Arc::new(ScriptedAsk {
		answers: vec![AskAnswer {
			id:               "q1".to_string(),
			selected_options: vec!["Rust".to_string()],
			custom_input:     None,
		}],
		seen:    Arc::clone(&seen),
	});
	actor.web_search = Arc::new(ScriptedWebSearch);
	let (_tx, cancel) = watch::channel(false);

	let search = actor
		.execute_tool("web_search", &json!({"query": "rust cli"}), &cancel)
		.await
		.expect("web_search executes");
	assert!(search.ok, "search must succeed: {:?}", search.error);
	assert!(
		search
			.content
			.expect("search content")
			.contains("https://example.com")
	);

	let asked = actor
		.execute_tool(
			"ask",
			&json!({"questions": [{"id": "q1", "question": "Language?", "options": [{"label": "Rust"}, {"label": "Go"}]}]}),
			&cancel,
		)
		.await
		.expect("ask executes");
	assert!(asked.ok);
	assert_eq!(asked.content.as_deref(), Some("User selected: Rust"));
	assert_eq!(
		seen
			.lock()
			.expect("seen")
			.as_ref()
			.expect("ask saw questions")[0]
			.id,
		"q1"
	);

	// eval via MemoryShell ("hello", exit 0) after writing the cell file.
	let eval = actor
		.execute_tool("eval", &json!({"language": "py", "code": "print(1)"}), &cancel)
		.await
		.expect("eval executes");
	assert!(eval.ok, "eval must succeed: {:?}", eval.error);
	assert_eq!(eval.details.expect("eval details")["language"], json!("py"));

	// ast_edit: preview stages, does not write; resolve applies after
	// the byte gate; the workspace copy is seeded to the same bytes.
	actor
		.workspace
		.write_text("src/main.rs", "fn main() { foo(1); }\n")
		.await
		.expect("seed workspace file");
	let preview = actor
		.execute_tool(
			"ast_edit",
			&json!({"ops": [{"pat": "foo(1)", "out": "bar(1)"}], "paths": ["src/main.rs"]}),
			&cancel,
		)
		.await
		.expect("ast_edit executes");
	assert!(preview.ok, "preview must succeed: {:?}", preview.error);
	let preview_text = preview.content.expect("preview content");
	assert!(preview_text.contains("NOT modified yet"), "preview notice: {preview_text}");
	assert!(preview_text.contains("-1:"), "preview diff: {preview_text}");
	assert_eq!(
		actor
			.workspace
			.read_text("src/main.rs", None, None)
			.await
			.expect("read back"),
		"fn main() { foo(1); }\n",
		"preview must not write"
	);
	let applied = actor
		.execute_tool("write", &json!({"path": "xd://resolve", "content": "looks good"}), &cancel)
		.await
		.expect("resolve executes");
	assert!(applied.ok, "resolve must succeed: {:?}", applied.error);
	assert_eq!(
		actor
			.workspace
			.read_text("src/main.rs", None, None)
			.await
			.expect("read back"),
		"fn main() { bar(1); }\n"
	);

	// Second preview discarded via xd://reject leaves the file alone.
	// (The fake FileSearch map still holds the pre-edit bytes, so the
	// second preview re-stages foo(1); xd://reject never checks hashes.)
	let preview2 = actor
		.execute_tool(
			"ast_edit",
			&json!({"ops": [{"pat": "foo(1)", "out": "baz(1)"}], "paths": ["src/main.rs"]}),
			&cancel,
		)
		.await
		.expect("second preview executes");
	assert!(preview2.ok, "second preview: {:?}", preview2.error);
	let rejected = actor
		.execute_tool("write", &json!({"path": "xd://reject", "content": "not now"}), &cancel)
		.await
		.expect("reject executes");
	assert!(rejected.ok);
	assert_eq!(
		actor
			.workspace
			.read_text("src/main.rs", None, None)
			.await
			.expect("read back"),
		"fn main() { bar(1); }\n"
	);
}

#[tokio::test]
async fn ast_edit_resolve_rejects_stale_preview_without_writing() {
	let mut actor = test_actor(&[("src/main.rs", "foo(1)\n")]);
	let (_tx, cancel) = watch::channel(false);
	actor
		.workspace
		.write_text("src/main.rs", "foo(1)\n")
		.await
		.expect("seed");
	let preview = actor
		.execute_tool(
			"ast_edit",
			&json!({"ops": [{"pat": "foo(1)", "out": "bar(1)"}], "paths": ["src/main.rs"]}),
			&cancel,
		)
		.await
		.expect("preview");
	assert!(preview.ok);
	// File changes between preview and resolve: nothing is written and
	// the staged preview stays (so it can still be discarded).
	actor
		.workspace
		.write_text("src/main.rs", "changed()\n")
		.await
		.expect("mutate");
	let resolved = actor
		.execute_tool("write", &json!({"path": "xd://resolve", "content": "go"}), &cancel)
		.await
		.expect("resolve");
	assert!(!resolved.ok, "stale resolve must fail");
	assert_eq!(
		actor
			.workspace
			.read_text("src/main.rs", None, None)
			.await
			.expect("read back"),
		"changed()\n"
	);
	let rejected = actor
		.execute_tool("write", &json!({"path": "xd://reject", "content": "stale"}), &cancel)
		.await
		.expect("reject");
	assert!(rejected.ok);
}

#[test]
fn numbered_diff_limits_context_and_reports_first_changed_line() {
	let (diff, first) = numbered_diff("a\nb\nc\nd\ne\nf\ng\n", "a\nb\nC\nd\ne\nf\ng\n");
	assert_eq!(diff, " 1|a\n 2|b\n-3|c\n+3|C\n 4|d\n 5|e");
	assert_eq!(first, Some(3));
	// Deletion-only: firstChangedLine is the new-file position.
	let (diff, first) = numbered_diff("a\nb\nc\n", "a\nc\n");
	assert_eq!(diff, " 1|a\n-2|b\n 2|c");
	assert_eq!(first, Some(2));
	assert_eq!(numbered_diff("a\n", "a\n"), (String::new(), None));
}

#[tokio::test]
async fn execute_edit_attaches_numbered_diff_details() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	actor
		.workspace
		.write_text("src/a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n")
		.await
		.expect("seed");
	let edited = actor
		.execute_tool("edit", &json!({"path": "src/a.txt", "old": "three", "new": "THREE"}), &cancel)
		.await
		.expect("edit executes");
	assert!(edited.ok, "edit must succeed: {:?}", edited.error);
	assert!(edited.edit_context_before.is_some(), "edit_context back-compat kept");
	let details = edited.details.expect("edit details");
	assert_eq!(details["path"], json!("src/a.txt"));
	assert_eq!(details["diff"], json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five"));
	assert_eq!(details["firstChangedLine"], json!(3));
}

#[tokio::test]
async fn execute_write_overwrite_attaches_numbered_diff_details() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	actor
		.workspace
		.write_text("src/a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n")
		.await
		.expect("seed");
	let written = actor
		.execute_tool(
			"write",
			&json!({"path": "src/a.txt", "content": "one\ntwo\nTHREE\nfour\nfive\nsix\n"}),
			&cancel,
		)
		.await
		.expect("write executes");
	assert!(written.ok, "write must succeed: {:?}", written.error);
	let details = written.details.expect("overwrite details");
	assert_eq!(details["path"], json!("src/a.txt"));
	assert_eq!(details["diff"], json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five"));
	assert_eq!(details["firstChangedLine"], json!(3));
}

#[tokio::test]
async fn execute_write_create_has_no_diff_details() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	let written = actor
		.execute_tool("write", &json!({"path": "src/new.txt", "content": "hello\n"}), &cancel)
		.await
		.expect("write executes");
	assert!(written.ok, "write must succeed: {:?}", written.error);
	assert!(
		written.details.is_none(),
		"create keeps the plain ok result (no pre content to diff): {:?}",
		written.details
	);
	assert_eq!(
		actor
			.workspace
			.read_text("src/new.txt", None, None)
			.await
			.expect("read back"),
		"hello\n"
	);
}

/// Workspace double that fails reads once a write has occurred,
/// verifying edit attaches its diff without relying on post-write reads.
struct FailPostWriteReadWorkspace {
	inner:   MemoryWorkspace,
	written: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl Workspace for FailPostWriteReadWorkspace {
	async fn read_text(
		&self,
		path: &str,
		offset: Option<i64>,
		limit: Option<usize>,
	) -> Result<String> {
		if self.written.load(std::sync::atomic::Ordering::SeqCst) {
			return Err(ApiError::internal("injected post-edit read failure"));
		}
		self.inner.read_text(path, offset, limit).await
	}

	async fn write_text(&self, path: &str, content: &str) -> Result<()> {
		self
			.written
			.store(true, std::sync::atomic::Ordering::SeqCst);
		self.inner.write_text(path, content).await
	}

	async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()> {
		self.inner.edit_text(path, old, new).await
	}
}

#[tokio::test]
async fn execute_edit_attaches_diff_when_post_read_fails() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	let mut files = HashMap::new();
	files.insert("src/a.txt".to_string(), "one\ntwo\nthree\nfour\nfive\nsix\n".to_string());
	actor.workspace = Arc::new(FailPostWriteReadWorkspace {
		inner:   MemoryWorkspace {
			files:          Mutex::new(files),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::new(Mutex::new(Vec::new())),
		},
		written: std::sync::atomic::AtomicBool::new(false),
	});
	let edited = actor
		.execute_tool("edit", &json!({"path": "src/a.txt", "old": "three", "new": "THREE"}), &cancel)
		.await
		.expect("edit executes");
	assert!(edited.ok, "edit must succeed: {:?}", edited.error);
	let details = edited.details.expect("edit details despite failed re-read");
	assert_eq!(details["diff"], json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five"));
	assert_eq!(details["firstChangedLine"], json!(3));
}

#[tokio::test]
async fn execute_edit_failure_has_no_diff_details() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	actor
		.workspace
		.write_text("src/a.txt", "one\n")
		.await
		.expect("seed");
	// Not-found `old`: the tool errors before any details are built, so
	// no ToolExecution (and no details.diff) is produced; the live
	// execute_call path converts this to a failed result with details None.
	let missing_old = actor
		.execute_tool("edit", &json!({"path": "src/a.txt", "old": "absent", "new": "x"}), &cancel)
		.await;
	assert!(missing_old.is_err(), "not-found old must fail without diff details");
	let missing_file = actor
		.execute_tool("edit", &json!({"path": "src/nope.txt", "old": "one", "new": "x"}), &cancel)
		.await;
	assert!(missing_file.is_err(), "missing file must fail without diff details");
}

#[tokio::test]
async fn ast_edit_stage_and_resolve_attach_numbered_diff_details() {
	let mut actor = test_actor(&[("src/main.rs", "fn main() { foo(1); }\nsecond\n")]);
	let (_tx, cancel) = watch::channel(false);
	actor
		.workspace
		.write_text("src/main.rs", "fn main() { foo(1); }\nsecond\n")
		.await
		.expect("seed");
	let preview = actor
		.execute_tool(
			"ast_edit",
			&json!({"ops": [{"pat": "foo(1)", "out": "bar(1)"}], "paths": ["src/main.rs"]}),
			&cancel,
		)
		.await
		.expect("ast_edit executes");
	assert!(preview.ok, "preview must succeed: {:?}", preview.error);
	let expected = "src/main.rs\n-1|fn main() { foo(1); }\n+1|fn main() { bar(1); }\n 2|second";
	let preview_details = preview.details.expect("preview details");
	assert_eq!(preview_details["diff"], json!(expected));
	assert_eq!(preview_details["totalReplacements"], json!(1));
	assert_eq!(preview_details["filesTouched"], json!(1));
	let applied = actor
		.execute_tool("write", &json!({"path": "xd://resolve", "content": "looks good"}), &cancel)
		.await
		.expect("resolve executes");
	assert!(applied.ok, "resolve must succeed: {:?}", applied.error);
	let applied_details = applied.details.expect("resolve details");
	assert_eq!(applied_details["diff"], json!(expected));
	assert_eq!(applied_details["applied"], json!(["src/main.rs"]));
}

#[test]
fn tool_result_data_without_details_still_deserializes() {
	let legacy: crate::domain::ToolResultData =
		serde_json::from_str(r#"{"call_id":"c1","ok":true,"content":"x","truncated":false}"#)
			.expect("legacy tool result");
	assert_eq!(legacy.details, None);
}

#[tokio::test]
async fn executed_tool_stamps_duration_ms_sequential_and_error_paths() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	// Sequential Ok path: stamped around `tool.execute`.
	let executed = actor
		.execute_tool("write", &json!({"path": "a.txt", "content": "x"}), &cancel)
		.await
		.expect("write executes");
	assert!(executed.ok, "write must succeed: {:?}", executed.error);
	assert!(executed.duration_ms.is_some(), "executed tool must carry measured duration");
	// Error path: `tool.execute` returns `Err`, `execute_call` converts
	// it to a failed execution and stamps the dispatch elapsed.
	let call = ToolCall {
		id:        "c-err".to_string(),
		name:      "edit".to_string(),
		arguments: json!({"path": "a.txt", "old": "absent", "new": "y"}),
	};
	let mut cancelled = false;
	let failed = actor
		.execute_call("t-test", &call, &cancel, &mut cancelled)
		.await
		.expect("execute_call returns a failed execution")
		.execution;
	assert!(!failed.ok);
	assert!(failed.duration_ms.is_some(), "error-path execution must carry duration");
}

#[test]
fn subset_registry_blocks_excluded_tool_at_depth0() {
	let mut actor = test_actor(&[("a.txt", "hi")]);
	actor.registry = Arc::new(
		crate::tools::shared_registry()
			.subset(&["read"])
			.expect("read-only subset"),
	);
	assert!(
		prepare_depth0_call(
			&actor.registry,
			"write",
			&json!({"path": "b.txt", "content": "x"}),
			&actor.config
		)
		.is_err(),
		"excluded tool cannot prepare at depth 0"
	);
	assert!(
		prepare_depth0_call(&actor.registry, "read", &json!({"path": "a.txt"}), &actor.config)
			.is_ok(),
		"included tool still prepares"
	);
}

#[tokio::test]
async fn subset_registry_blocks_excluded_tool_nested() {
	let mut actor = test_actor(&[("a.txt", "hi")]);
	actor.registry = Arc::new(
		crate::tools::shared_registry()
			.subset(&["read"])
			.expect("read-only subset"),
	);
	let (_tx, cancel) = watch::channel(false);
	let error = actor
		.execute_tool_inner("write", &json!({"path": "b.txt", "content": "x"}), &cancel, "")
		.await
		.expect_err("excluded tool must fail nested too");
	assert!(error.message.contains("unknown tool"), "nested exclusion error: {error:?}");
}

#[tokio::test]
async fn concurrent_read_only_run_stamps_duration_ms() {
	let actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	let calls = vec![
		(
			"g1".to_string(),
			prepare_depth0_call(
				&actor.registry,
				"glob",
				&json!({"pattern": "**/*.rs"}),
				&actor.config,
			)
			.expect("glob g1 prepares"),
		),
		(
			"g2".to_string(),
			prepare_depth0_call(
				&actor.registry,
				"glob",
				&json!({"pattern": "**/*.toml"}),
				&actor.config,
			)
			.expect("glob g2 prepares"),
		),
	];
	let call_count = calls.len();
	let (ctx, _buffer) = actor.make_tool_context(&cancel, None, "t-test");
	let executions = SessionActor::execute_read_only_run_concurrent(
		ctx,
		calls,
		&cancel,
		actor.config.max_concurrent_read_only_tools,
	)
	.await;
	assert_eq!(executions.len(), call_count);
	assert!(
		executions
			.iter()
			.all(|execution| execution.duration_ms.is_some()),
		"every concurrent execution must carry measured duration: {executions:?}"
	);
}

// ---- C1c workspace resolver fakes/tests ----

#[derive(Default)]
struct FakeEvalKernel {
	disposed_sessions: Arc<Mutex<Vec<String>>>,
	dispose_all_calls: Arc<Mutex<usize>>,
}

#[async_trait::async_trait]
impl EvalKernelPort for FakeEvalKernel {
	async fn eval_python(
		&self,
		_request: crate::ports::EvalKernelRequest,
	) -> Result<crate::ports::EvalKernelOutcome> {
		Ok(crate::ports::EvalKernelOutcome {
			output:     String::new(),
			exit_code:  Some(0),
			timed_out:  false,
			cancelled:  false,
			truncated:  false,
			persistent: false,
		})
	}

	async fn dispose_session(&self, session_id: &str) {
		self
			.disposed_sessions
			.lock()
			.expect("disposed")
			.push(session_id.to_string());
	}

	async fn dispose_all(&self) {
		*self.dispose_all_calls.lock().expect("dispose_all") += 1;
	}
}

fn clone_fake_bundle(bundle: &WorkspaceBundle) -> WorkspaceBundle {
	WorkspaceBundle {
		workspace_id:   bundle.workspace_id.clone(),
		workspace:      Arc::clone(&bundle.workspace),
		shell:          Arc::clone(&bundle.shell),
		file_search:    Arc::clone(&bundle.file_search),
		eval_kernel:    bundle.eval_kernel.clone(),
		git:            Arc::clone(&bundle.git),
		artifact_store: Arc::clone(&bundle.artifact_store),
		internal_urls:  Arc::clone(&bundle.internal_urls),
	}
}

/// Bundle whose workspace/file_search both expose `marker.txt`
/// containing `marker`, so a `read` tool call proves which bundle
/// the actor was built from.
fn fake_bundle(id: &str, marker: &str) -> WorkspaceBundle {
	let mut files: HashMap<String, String> = HashMap::new();
	files.insert("marker.txt".to_string(), marker.to_string());
	WorkspaceBundle {
		workspace_id:   id.to_string(),
		workspace:      Arc::new(MemoryWorkspace {
			files:          Mutex::new(files.clone()),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::new(Mutex::new(Vec::new())),
		}),
		shell:          Arc::new(MemoryShell),
		file_search:    Arc::new(MemoryFileSearch { files: Mutex::new(files) }),
		eval_kernel:    Some(Arc::new(FakeEvalKernel::default())),
		git:            Arc::new(UnavailableGitPort),
		artifact_store: Arc::new(UnavailableArtifactStore),
		internal_urls:  Arc::new(InternalUrlRouter::new()),
	}
}

struct FakeResolver {
	bundles:           HashMap<String, WorkspaceBundle>,
	default_id:        String,
	resolve_calls:     Arc<Mutex<Vec<String>>>,
	disposed_sessions: Arc<Mutex<Vec<String>>>,
	dispose_all_calls: Arc<Mutex<usize>>,
}

#[async_trait::async_trait]
impl WorkspaceResolver for FakeResolver {
	async fn resolve(&self, requested: &str) -> Result<WorkspaceBundle> {
		self
			.resolve_calls
			.lock()
			.expect("resolve calls")
			.push(requested.to_string());
		let id = if requested.is_empty() || requested == "default" {
			self.default_id.as_str()
		} else {
			requested
		};
		self
			.bundles
			.get(id)
			.map(clone_fake_bundle)
			.ok_or_else(|| ApiError::invalid_request("unsupported workspace"))
	}

	async fn dispose_session(&self, session_id: &str) {
		self
			.disposed_sessions
			.lock()
			.expect("disposed")
			.push(session_id.to_string());
	}

	async fn dispose_all(&self) {
		*self.dispose_all_calls.lock().expect("dispose_all") += 1;
	}
}

fn fake_resolver() -> Arc<FakeResolver> {
	let mut bundles: HashMap<String, WorkspaceBundle> = HashMap::new();
	for id in ["/ws/default", "/ws/a", "/ws/b"] {
		bundles.insert(id.to_string(), fake_bundle(id, &format!("marker:{id}")));
	}
	Arc::new(FakeResolver {
		bundles,
		default_id: "/ws/default".to_string(),
		resolve_calls: Arc::new(Mutex::new(Vec::new())),
		disposed_sessions: Arc::new(Mutex::new(Vec::new())),
		dispose_all_calls: Arc::new(Mutex::new(0)),
	})
}

fn text_responses(texts: &[&str]) -> std::collections::VecDeque<ModelResponse> {
	texts
		.iter()
		.map(|text| ModelResponse {
			text:          (*text).to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		})
		.collect()
}

fn resolver_host(
	store: Arc<dyn SessionLog>,
	sink_events: Arc<Mutex<Vec<AgentEvent>>>,
	responses: std::collections::VecDeque<ModelResponse>,
	resolver: Arc<FakeResolver>,
) -> Arc<AppHost> {
	let host = AppHost::new(
		store,
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: sink_events }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	host.set_workspace_resolver(Some(resolver));
	host
}

async fn header_workspace(host: &AppHost, params: Value) -> String {
	let created = host
		.execute("session.create", params)
		.await
		.expect("create");
	created["session"]["header"]["workspace"]
		.as_str()
		.expect("workspace")
		.to_string()
}

async fn session_status(host: &AppHost, session_id: &str) -> Value {
	host
		.execute("session.status", json!({"session_id": session_id}))
		.await
		.expect("status")
}

#[tokio::test]
async fn resolver_create_writes_canonical_header_and_rejects_before_close() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let resolver = fake_resolver();
	let host = resolver_host(
		Arc::new(MemorySessionLog::default()),
		Arc::clone(&sink_events),
		text_responses(&[]),
		Arc::clone(&resolver),
	);
	// Missing, empty, and literal "default" all select the default
	// bundle on the create path; the header stores its canonical id.
	assert_eq!(header_workspace(&host, json!({})).await, "/ws/default");
	assert_eq!(header_workspace(&host, json!({"workspace": ""})).await, "/ws/default");
	assert_eq!(header_workspace(&host, json!({"workspace": "default"})).await, "/ws/default");
	assert_eq!(header_workspace(&host, json!({"workspace": "/ws/a"})).await, "/ws/a");
	let active_id = {
		let created = host
			.execute("session.create", json!({"workspace": "/ws/b"}))
			.await
			.expect("create b");
		created["session"]["header"]["session_id"]
			.as_str()
			.expect("id")
			.to_string()
	};
	// A non-allowlisted workspace rejects before lifecycle/close:
	// the active session must survive untouched.
	let error = host
		.execute("session.create", json!({"workspace": "/ws/evil"}))
		.await
		.expect_err("non-allowlisted must fail");
	assert_eq!(error.code, ErrorCode::InvalidRequest);
	assert_eq!(error.message, "unsupported workspace");
	let status = session_status(&host, &active_id).await;
	assert_eq!(status["active"], true, "active session untouched: {status}");
	assert_eq!(status["matched"], true, "active session untouched: {status}");
	host.shutdown().await;
}

#[tokio::test]
async fn resolver_open_switches_bundles_and_rejects_legacy_default_header() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let resolver = fake_resolver();
	let store = Arc::new(MemorySessionLog::default());
	let host = resolver_host(
		store.clone(),
		Arc::clone(&sink_events),
		text_responses(&[]),
		Arc::clone(&resolver),
	);
	let created_a = host
		.execute("session.create", json!({"workspace": "/ws/a"}))
		.await
		.expect("create a");
	let id_a = created_a["session"]["header"]["session_id"]
		.as_str()
		.expect("id a")
		.to_string();
	let created_b = host
		.execute("session.create", json!({"workspace": "/ws/b"}))
		.await
		.expect("create b");
	let id_b = created_b["session"]["header"]["session_id"]
		.as_str()
		.expect("id b")
		.to_string();

	// Open resolves from the stored canonical header and switches.
	let opened = host
		.execute("session.open", json!({"session_id": id_a}))
		.await
		.expect("open a");
	assert_eq!(opened["session"]["header"]["workspace"], "/ws/a");
	assert_eq!(session_status(&host, &id_a).await["active"], true);

	// Legacy literal "default" headers are never aliased on open,
	// and the previous active session is closed (close-then-fail).
	store
		.create("s-legacy", "default")
		.await
		.expect("seed legacy");
	let error = host
		.execute("session.open", json!({"session_id": "s-legacy"}))
		.await
		.expect_err("legacy default header must fail");
	assert_eq!(error.code, ErrorCode::InvalidRequest);
	assert_eq!(error.message, "unsupported workspace");
	assert!(
		!resolver
			.resolve_calls
			.lock()
			.expect("calls")
			.iter()
			.any(|c| c == "default"),
		"resolve must not be called for a legacy default header"
	);
	assert_eq!(session_status(&host, &id_a).await["active"], false);
	assert_eq!(session_status(&host, &id_b).await["active"], false);
	host.shutdown().await;
}

#[tokio::test]
async fn resolver_actor_uses_bundle_workspace_after_switch() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let read_then_done = |marker_call: &str| {
		[
			ModelResponse {
				text:          String::new(),
				tool_calls:    vec![ToolCall {
					id:        marker_call.to_string(),
					name:      "read".to_string(),
					arguments: json!({"path": "marker.txt"}),
				}],
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			},
			ModelResponse {
				text:          "done".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			},
		]
	};
	let mut responses: std::collections::VecDeque<ModelResponse> = read_then_done("c-a")
		.into_iter()
		.chain(read_then_done("c-b"))
		.collect();
	let host = resolver_host(
		store.clone(),
		Arc::clone(&sink_events),
		std::mem::take(&mut responses),
		fake_resolver(),
	);
	for (workspace, marker) in [("/ws/a", "marker:/ws/a"), ("/ws/b", "marker:/ws/b")] {
		let created = host
			.execute("session.create", json!({"workspace": workspace}))
			.await
			.expect("create");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("id")
			.to_string();
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "read marker", "model": "m"}),
			)
			.await
			.expect("prompt");
		wait_for_completed(&sink_events, if workspace == "/ws/a" { 1 } else { 2 }).await;
		let events = stored_events(&store, &session_id);
		let contents: Vec<&str> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::ToolResult { data, .. } => data.content.as_deref(),
				_ => None,
			})
			.collect();
		assert!(
			contents.iter().any(|content| content.contains(marker)),
			"{workspace} actor must read its bundle workspace ({marker:?}), got {contents:?}"
		);
	}
	host.shutdown().await;
}

#[tokio::test]
async fn absent_resolver_preserves_singleton_fallback_semantics() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(store.clone(), Arc::clone(&sink_events), &[]);
	let kernel = Arc::new(FakeEvalKernel::default());
	let kernel_port: Arc<dyn EvalKernelPort> = kernel.clone();
	host.set_eval_kernel(Some(kernel_port));

	// Default create still stores the config default workspace.
	assert_eq!(header_workspace(&host, json!({})).await, "default");
	assert_eq!(header_workspace(&host, json!({"workspace": "default"})).await, "default");
	let error = host
		.execute("session.create", json!({"workspace": "/ws/a"}))
		.await
		.expect_err("absent resolver keeps the singleton restriction");
	assert_eq!(error.code, ErrorCode::InvalidRequest);
	assert_eq!(error.message, "unsupported workspace");
	host.shutdown().await;
	assert_eq!(*kernel.dispose_all_calls.lock().expect("all"), 1);
}

#[tokio::test]
async fn resolver_delete_and_shutdown_fan_out_only_on_success() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let resolver = fake_resolver();
	let host = resolver_host(
		Arc::new(MemorySessionLog::default()),
		Arc::clone(&sink_events),
		text_responses(&[]),
		Arc::clone(&resolver),
	);
	let created = host
		.execute("session.create", json!({"workspace": "/ws/a"}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("id")
		.to_string();

	// Failed delete: no disposal fan-out.
	host
		.execute("session.delete", json!({"session_id": "s-nope"}))
		.await
		.expect_err("missing delete");
	assert!(
		resolver
			.disposed_sessions
			.lock()
			.expect("disposed")
			.is_empty()
	);
	assert_eq!(session_status(&host, &session_id).await["active"], true);

	host
		.execute("session.delete", json!({"session_id": session_id}))
		.await
		.expect("delete");
	assert_eq!(resolver.disposed_sessions.lock().expect("disposed").clone(), vec![
		session_id.clone()
	]);
	host.shutdown().await;
	assert_eq!(*resolver.dispose_all_calls.lock().expect("all"), 1);
}

struct ConflictDeleteStore {
	inner: Arc<MemorySessionLog>,
}

#[async_trait::async_trait]
impl SessionLog for ConflictDeleteStore {
	async fn list(&self) -> Result<Vec<SessionSummary>> {
		self.inner.list().await
	}

	async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
		self.inner.create(session_id, workspace).await
	}

	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
		self.inner.open_writer(session_id).await
	}

	async fn delete(&self, _session_id: &str) -> Result<()> {
		Err(ApiError::conflict("injected delete conflict"))
	}

	async fn fork(
		&self,
		source_session_id: &str,
		new_session_id: &str,
		at_seq: Option<u64>,
	) -> Result<SessionHeader> {
		self
			.inner
			.fork(source_session_id, new_session_id, at_seq)
			.await
	}
}

#[tokio::test]
async fn conflict_failed_delete_restores_active_without_resolver_disposal() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let resolver = fake_resolver();
	let inner = Arc::new(MemorySessionLog::default());
	inner.create("s-conflict", "/ws/a").await.expect("seed");
	let host = resolver_host(
		Arc::new(ConflictDeleteStore { inner }),
		Arc::clone(&sink_events),
		text_responses(&[]),
		Arc::clone(&resolver),
	);
	host
		.execute("session.open", json!({"session_id": "s-conflict"}))
		.await
		.expect("open");
	assert_eq!(session_status(&host, "s-conflict").await["active"], true);

	let error = host
		.execute("session.delete", json!({"session_id": "s-conflict"}))
		.await
		.expect_err("injected conflict must surface");
	assert_eq!(error.code, ErrorCode::Conflict);
	// The restore reopened the actor through the resolver bundle;
	// no disposal fan-out may have fired for the failed delete.
	assert_eq!(session_status(&host, "s-conflict").await["active"], true);
	assert!(
		resolver
			.disposed_sessions
			.lock()
			.expect("disposed")
			.is_empty()
	);
	host.shutdown().await;
}

struct CorruptOnOpenStore {
	inner: Arc<MemorySessionLog>,
}

#[async_trait::async_trait]
impl SessionLog for CorruptOnOpenStore {
	async fn list(&self) -> Result<Vec<SessionSummary>> {
		self.inner.list().await
	}

	async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
		self.inner.create(session_id, workspace).await
	}

	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
		let mut opened = self.inner.open_writer(session_id).await?;
		opened.corrupt = true;
		Ok(opened)
	}

	async fn delete(&self, session_id: &str) -> Result<()> {
		self.inner.delete(session_id).await
	}

	async fn fork(
		&self,
		source_session_id: &str,
		new_session_id: &str,
		at_seq: Option<u64>,
	) -> Result<SessionHeader> {
		self
			.inner
			.fork(source_session_id, new_session_id, at_seq)
			.await
	}
}

#[tokio::test]
async fn corrupt_open_branch_never_calls_the_resolver() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let resolver = fake_resolver();
	let inner = Arc::new(MemorySessionLog::default());
	inner
		.create("s-corrupt", "/ws/a")
		.await
		.expect("seed corrupt");
	let host = resolver_host(
		Arc::new(CorruptOnOpenStore { inner }),
		Arc::clone(&sink_events),
		text_responses(&[]),
		Arc::clone(&resolver),
	);
	let opened = host
		.execute("session.open", json!({"session_id": "s-corrupt"}))
		.await
		.expect("corrupt open is read-only success");
	assert_eq!(opened["session"]["corrupt"], true);
	assert!(
		resolver.resolve_calls.lock().expect("calls").is_empty(),
		"corrupt branch must return before any resolver call"
	);
	assert_eq!(session_status(&host, "s-corrupt").await["active"], false);
	host.shutdown().await;
}

struct PathRewriteMutator;

impl MutatorHook for PathRewriteMutator {
	fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
		if call.tool == "write" {
			if let Some(object) = call.arguments.as_object_mut() {
				object.insert("path".to_string(), json!("b.txt"));
			}
		}
	}

	fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
		if let Some(content) = &call.execution.content {
			call.execution.content = Some(format!("{content} [hooked]"));
		}
	}
}

struct BlockGlobGate;

impl GateHook for BlockGlobGate {
	fn before_tool_call(&self, event: &ToolGateEvent<'_>) -> HookDecision {
		if event.tool == "glob" {
			HookDecision::Block { reason: "glob blocked by gate".to_string() }
		} else {
			HookDecision::Continue
		}
	}
}

struct RecordToolResultObserver {
	log: Arc<Mutex<Vec<String>>>,
}

impl ObserverHook for RecordToolResultObserver {
	fn on_tool_result(&self, event: &ToolResultEvent<'_>) {
		let content = event.execution.content.as_deref().unwrap_or_default();
		self
			.log
			.lock()
			.unwrap()
			.push(format!("{}:{content}", event.tool));
	}
}

#[tokio::test]
async fn hook_pipeline_mutates_blocks_and_observes_tool_calls() {
	let mut actor = test_actor(&[]);
	let log = Arc::new(Mutex::new(Vec::new()));
	let mut pipeline = HookPipeline::new();
	pipeline.add_mutator(Arc::new(PathRewriteMutator));
	pipeline.add_gate(Arc::new(BlockGlobGate));
	pipeline.add_observer(Arc::new(RecordToolResultObserver { log: Arc::clone(&log) }));
	actor.hooks = Arc::new(pipeline);
	let (_tx, cancel) = watch::channel(false);
	let glob = ToolCall {
		id:        "g0".to_string(),
		name:      "glob".to_string(),
		arguments: json!({"pattern": "**/*.rs"}),
	};
	// Tool hooks no longer disable the parallel `Shared` path:
	// the pre-pass in `run_tool_batch` runs mutators/gates there
	// (pinned by `parallel_shared_batch_runs_hooks_and_journals_in_order`).

	let write_call = ToolCall {
		id:        "w1".to_string(),
		name:      "write".to_string(),
		arguments: json!({"path": "a.txt", "content": "x"}),
	};
	let mut cancelled = false;
	let executed = actor
		.execute_call("t-hooks", &write_call, &cancel, &mut cancelled)
		.await
		.expect("write executes");
	// The executed call carries the post-mutator arguments, and
	// the journaled result is appended under the final call.
	assert_eq!(executed.arguments["path"], json!("b.txt"));
	assert!(executed.execution.ok, "hooked write failed: {:?}", executed.execution.error);
	assert_eq!(
		actor
			.workspace
			.read_text("b.txt", None, None)
			.await
			.expect("rewritten path"),
		"x"
	);
	assert!(
		actor
			.workspace
			.read_text("a.txt", None, None)
			.await
			.is_err()
	);
	let mut final_call = write_call.clone();
	final_call.arguments = executed.arguments.clone();
	actor
		.append_tool_result("t-hooks", &final_call, &executed.execution)
		.await
		.expect("append result");
	assert_eq!(*log.lock().unwrap(), vec!["write:ok [hooked]".to_string()]);

	let blocked = actor
		.execute_call("t-hooks", &glob, &cancel, &mut cancelled)
		.await
		.expect("blocked glob returns failed execution")
		.execution;
	assert!(!blocked.ok);
	let error = blocked.error.expect("gate error");
	assert_eq!(error.code, ErrorCode::Denied);
	assert_eq!(error.message, "glob blocked by gate");
}

struct SystemInjectMutator;

impl MutatorHook for SystemInjectMutator {
	fn before_model_call(&self, call: &mut BeforeModelCall<'_>) {
		call
			.request
			.system_messages
			.push(Message::system("hook-injected"));
	}
}

struct TurnObserver {
	log: Arc<Mutex<Vec<String>>>,
}

impl ObserverHook for TurnObserver {
	fn on_turn_start(&self, event: &TurnStartEvent<'_>) {
		self
			.log
			.lock()
			.unwrap()
			.push(format!("start:{}:{}", event.turn_id, event.model));
	}

	fn on_turn_end(&self, event: &TurnEndEvent<'_>) {
		self
			.log
			.lock()
			.unwrap()
			.push(format!("end:{}:{:?}", event.turn_id, event.status));
	}
}

#[tokio::test]
async fn hook_pipeline_observes_turn_and_mutates_model_request() {
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut actor = test_actor(&[]);
	actor.model = Arc::new(ScriptedModel {
		responses: Mutex::new(
			vec![ModelResponse {
				text:          "done".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			}]
			.into(),
		),
		requests:  Arc::clone(&requests),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
	});
	let log = Arc::new(Mutex::new(Vec::new()));
	let mut pipeline = HookPipeline::new();
	pipeline.add_observer(Arc::new(TurnObserver { log: Arc::clone(&log) }));
	pipeline.add_mutator(Arc::new(SystemInjectMutator));
	actor.hooks = Arc::new(pipeline);
	let (_tx, cancel) = watch::channel(false);
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "hi".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	actor
		.run_turn(&input, "t-turn", 1, cancel, &records)
		.await
		.expect("run_turn succeeds");
	let requests = requests.lock().unwrap();
	assert_eq!(requests.len(), 1);
	assert!(
		requests[0]
			.iter()
			.any(|message| message.role == MessageRole::System && message.text == "hook-injected"),
		"before_model_call mutation missing: {:?}",
		requests[0]
	);
	assert_eq!(*log.lock().unwrap(), vec![
		"start:t-turn:m1".to_string(),
		"end:t-turn:Completed".to_string(),
	]);
}

struct NestedRewriteMutator;

impl MutatorHook for NestedRewriteMutator {
	fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
		if call.tool == "write"
			&& call.arguments.get("path").and_then(Value::as_str) == Some("inner.txt")
		{
			if let Some(object) = call.arguments.as_object_mut() {
				object.insert("path".to_string(), json!("hooked.txt"));
			}
		}
	}

	fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
		// Marks nested executions only: the outer xd:// write's own
		// after pass runs in `append_tool_result`, which this test
		// never calls.
		if call.tool == "write" && call.execution.content.as_deref() == Some("ok") {
			call.execution.content = Some("ok [nested-after]".to_string());
		}
	}
}

#[tokio::test]
async fn nested_xd_call_runs_tool_hooks() {
	let mut actor = test_actor(&[]);
	let mut pipeline = HookPipeline::new();
	pipeline.add_mutator(Arc::new(NestedRewriteMutator));
	pipeline.add_gate(Arc::new(BlockGlobGate));
	actor.hooks = Arc::new(pipeline);
	let (_tx, cancel) = watch::channel(false);
	let mut cancelled = false;

	// Nested write: the mutator rewrites the inner path and marks
	// the inner execution; the marker folds into the outer result.
	let outer = ToolCall {
		id:        "w-nested".to_string(),
		name:      "write".to_string(),
		arguments: json!({"path": "xd://write", "content": json!({"path": "inner.txt", "content": "hi"}).to_string()}),
	};
	let executed = actor
		.execute_call("t-nested", &outer, &cancel, &mut cancelled)
		.await
		.expect("nested write executes");
	assert!(executed.execution.ok, "nested write failed: {:?}", executed.execution.error);
	assert_eq!(executed.execution.content.as_deref(), Some("ok [nested-after]"));
	assert_eq!(
		actor
			.workspace
			.read_text("hooked.txt", None, None)
			.await
			.expect("rewritten nested path"),
		"hi"
	);
	assert!(
		actor
			.workspace
			.read_text("inner.txt", None, None)
			.await
			.is_err()
	);

	// Nested glob: the gate blocks the inner target, denying the
	// outer call without side effects.
	let outer_glob = ToolCall {
		id:        "g-nested".to_string(),
		name:      "write".to_string(),
		arguments: json!({"path": "xd://glob", "content": json!({"pattern": "**/*.rs"}).to_string()}),
	};
	let blocked = actor
		.execute_call("t-nested", &outer_glob, &cancel, &mut cancelled)
		.await
		.expect("blocked nested glob returns failed execution")
		.execution;
	assert!(!blocked.ok);
	let error = blocked.error.expect("gate error");
	assert_eq!(error.code, ErrorCode::Denied);
	assert_eq!(error.message, "glob blocked by gate");
}

struct ModelRewriteMutator;

impl MutatorHook for ModelRewriteMutator {
	fn before_model_call(&self, call: &mut BeforeModelCall<'_>) {
		call.request.model = "mutated-model".to_string();
	}
}

#[tokio::test]
async fn hook_revised_model_is_journaled_not_input_model() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let mut pipeline = HookPipeline::new();
	pipeline.add_mutator(Arc::new(ModelRewriteMutator));
	host.set_hooks(Arc::new(pipeline));
	let session_id = create_and_prompt(&host, "hello", "m-original").await;
	wait_for_completed(&sink_events, 1).await;

	let events = stored_events(&store, &session_id);
	let stamped = events.iter().any(|event| match &event.kind {
		EventKind::AssistantMessage { data, .. } => data.model.as_deref() == Some("mutated-model"),
		_ => false,
	});
	assert!(stamped, "journaled assistant entry must carry the hook-revised model");
	host.shutdown().await;
}

struct ReadPathRewriteMutator;

impl MutatorHook for ReadPathRewriteMutator {
	fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
		if call.tool == "read" && call.arguments.get("path").and_then(Value::as_str) == Some("a.txt")
		{
			if let Some(object) = call.arguments.as_object_mut() {
				object.insert("path".to_string(), json!("b.txt"));
			}
		}
	}

	fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
		if let Some(content) = &call.execution.content {
			call.execution.content = Some(format!("{content} [hooked]"));
		}
	}
}

struct ArgsRecordingObserver {
	log: Arc<Mutex<Vec<String>>>,
}

impl ObserverHook for ArgsRecordingObserver {
	fn on_tool_result(&self, event: &ToolResultEvent<'_>) {
		let key = event
			.arguments
			.get("path")
			.or_else(|| event.arguments.get("pattern"))
			.and_then(Value::as_str)
			.unwrap_or("?");
		self
			.log
			.lock()
			.unwrap()
			.push(format!("{}:{}:{key}", event.tool, event.call_id));
	}
}

#[tokio::test]
async fn parallel_shared_batch_runs_hooks_and_journals_in_order() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let mut files = HashMap::new();
	files.insert("a.txt".to_string(), "A".to_string());
	files.insert("b.txt".to_string(), "B".to_string());
	files.insert("c.txt".to_string(), "C".to_string());
	let barrier_workspace = Arc::new(BarrierWorkspace {
		files:         Mutex::new(files),
		barrier:       Arc::new(tokio::sync::Barrier::new(3)),
		in_flight:     std::sync::atomic::AtomicUsize::new(0),
		max_in_flight: std::sync::atomic::AtomicUsize::new(0),
	});
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:        "c1".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "a.txt"}),
			},
			ToolCall {
				id:        "c2".to_string(),
				name:      "glob".to_string(),
				arguments: json!({"pattern": "**/*.rs"}),
			},
			ToolCall {
				id:        "c3".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "b.txt"}),
			},
			ToolCall {
				id:        "c4".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "c.txt"}),
			},
		],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	});
	responses.push_back(ModelResponse {
		text:          "ok".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	let workspace: Arc<dyn Workspace> = barrier_workspace.clone();
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		workspace,
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let observer_log = Arc::new(Mutex::new(Vec::new()));
	let mut pipeline = HookPipeline::new();
	pipeline.add_mutator(Arc::new(ReadPathRewriteMutator));
	pipeline.add_gate(Arc::new(BlockGlobGate));
	pipeline.add_observer(Arc::new(ArgsRecordingObserver { log: Arc::clone(&observer_log) }));
	host.set_hooks(Arc::new(pipeline));
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert!(
		barrier_workspace.max_in_flight.load(Ordering::SeqCst) >= 2,
		"parallel reads overlapped despite tool hooks"
	);
	{
		let events = sink_events.lock().expect("events");
		let started: Vec<String> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
				_ => None,
			})
			.collect();
		assert_eq!(started, ["c1", "c2", "c3", "c4"]);
		let results: Vec<(String, bool, Option<String>)> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::ToolResult { call_id, ok, content, .. } => {
					Some((call_id.clone(), *ok, content.clone()))
				},
				_ => None,
			})
			.collect();
		assert_eq!(results, vec![
			("c1".to_string(), true, Some("B [hooked]".to_string())),
			("c2".to_string(), false, None),
			("c3".to_string(), true, Some("B [hooked]".to_string())),
			("c4".to_string(), true, Some("C [hooked]".to_string())),
		]);
		let last_started_at = events
			.iter()
			.rposition(|event| matches!(event, AgentEvent::ToolStarted { .. }))
			.expect("starts");
		let first_result_at = events
			.iter()
			.position(|event| matches!(event, AgentEvent::ToolResult { .. }))
			.expect("results");
		assert!(last_started_at < first_result_at, "all ToolStarted precede results");
	}
	assert_eq!(*observer_log.lock().unwrap(), vec![
		"read:c1:b.txt".to_string(),
		"glob:c2:**/*.rs".to_string(),
		"read:c3:b.txt".to_string(),
		"read:c4:c.txt".to_string(),
	]);
	host.shutdown().await;
}

struct AskDenyPathPolicy;

impl Policy for AskDenyPathPolicy {
	fn evaluate(&self, _tool: &str, args: &Value) -> PolicyAction {
		match args.get("path").and_then(Value::as_str) {
			Some("ask.txt") => PolicyAction::Ask,
			Some("deny.txt") => PolicyAction::Deny,
			_ => PolicyAction::Allow,
		}
	}
}

#[tokio::test]
async fn parallel_shared_batch_excludes_ask_deny_invalid_in_position() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = test_actor(&[]);
	actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
	actor.policy = Arc::new(AskDenyPathPolicy);
	for (path, content) in [("a.txt", "A"), ("ask.txt", "ASK"), ("b.txt", "B")] {
		actor
			.workspace
			.write_text(path, content)
			.await
			.expect("seed workspace");
	}
	let (_tx, cancel) = watch::channel(false);
	let calls = vec![
		ToolCall {
			id:        "c1".to_string(),
			name:      "read".to_string(),
			arguments: json!({"path": "a.txt"}),
		},
		ToolCall {
			id:        "c2".to_string(),
			name:      "read".to_string(),
			arguments: json!({"path": "deny.txt"}),
		},
		ToolCall { id: "c3".to_string(), name: "read".to_string(), arguments: json!({}) },
		ToolCall {
			id:        "c4".to_string(),
			name:      "read".to_string(),
			arguments: json!({"path": "ask.txt"}),
		},
		ToolCall {
			id:        "c5".to_string(),
			name:      "read".to_string(),
			arguments: json!({"path": "b.txt"}),
		},
	];
	let state = TurnState::new(10);
	let outcome = actor
		.run_tool_batch("t-batch", "m1", &cancel, &calls, false, &state)
		.await
		.expect("batch completes");
	assert!(matches!(outcome, BatchOutcome::Continue));
	let events = sink_events.lock().expect("events");
	let results: Vec<(String, bool, Option<String>)> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolResult { call_id, ok, content, .. } => {
				Some((call_id.clone(), *ok, content.clone()))
			},
			_ => None,
		})
		.collect();
	assert_eq!(results, vec![
		("c1".to_string(), true, Some("A".to_string())),
		("c2".to_string(), false, None),
		("c3".to_string(), false, None),
		("c4".to_string(), true, Some("ASK".to_string())),
		("c5".to_string(), true, Some("B".to_string())),
	]);
	let errors: Vec<Option<ErrorCode>> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolResult { call_id, error, .. } if call_id == "c2" || call_id == "c3" => {
				Some(error.as_ref().map(|error| error.code.clone()))
			},
			_ => None,
		})
		.collect();
	assert_eq!(errors, vec![Some(ErrorCode::Denied), Some(ErrorCode::InvalidRequest)]);
}

struct DeltaStep {
	deltas:   Vec<ModelDelta>,
	response: ModelResponse,
}

struct TtsrDeltaModel {
	requests: Arc<Mutex<Vec<Vec<Message>>>>,
	steps:    Mutex<std::collections::VecDeque<DeltaStep>>,
}

#[async_trait::async_trait]
impl ModelGateway for TtsrDeltaModel {
	async fn stream(
		&self,
		request: ModelRequest,
		_cancel: CancelSignal,
		on_delta: DeltaCallback,
	) -> Result<ModelResponse> {
		self
			.requests
			.lock()
			.expect("requests")
			.push(request.materialized_messages());
		let step = self
			.steps
			.lock()
			.expect("steps")
			.pop_front()
			.unwrap_or(DeltaStep {
				deltas:   Vec::new(),
				response: ModelResponse {
					text:          "fallback".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				},
			});
		for delta in step.deltas {
			on_delta(delta);
		}
		Ok(step.response)
	}

	async fn list_models(&self) -> Result<Vec<ModelInfo>> {
		Ok(Vec::new())
	}
}

fn text_response(text: &str) -> ModelResponse {
	ModelResponse {
		text:          text.to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: None,
	}
}

#[tokio::test]
async fn ttsr_stream_match_retries_once_and_journals_injection() {
	use crate::hooks::StreamRule;

	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut actor = test_actor(&[]);
	actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
	actor.model = Arc::new(TtsrDeltaModel {
		requests: Arc::clone(&requests),
		steps:    Mutex::new(
			vec![
				DeltaStep {
					deltas:   vec![
						ModelDelta::Text("badword".to_string()),
						ModelDelta::Text(" more-bad".to_string()),
					],
					response: ModelResponse {
						text:          "badword more-bad".to_string(),
						tool_calls:    Vec::new(),
						reasoning:     String::new(),
						usage:         Some(ModelUsage {
							input_tokens: Some(5),
							..ModelUsage::default()
						}),
						finish_reason: None,
					},
				},
				DeltaStep { deltas: Vec::new(), response: text_response("clean") },
				DeltaStep {
					deltas:   vec![ModelDelta::Text("badword".to_string())],
					response: text_response("badword"),
				},
			]
			.into(),
		),
	});
	let mut pipeline = HookPipeline::new();
	pipeline.add_stream_rule(StreamRule {
		name:            "no-badword".to_string(),
		matcher_digest:  Some("badword".to_string()),
		matcher_entries: Vec::new(),
		injection:       "do not use badword".to_string(),
		repeat_gap:      None,
	});
	actor.hooks = Arc::new(pipeline);
	let (_tx, cancel) = watch::channel(false);
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "hi".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	actor
		.run_turn(&input, "t-ttsr", 1, cancel.clone(), &records)
		.await
		.expect("ttsr turn succeeds");
	assert_eq!(requests.lock().unwrap().len(), 2, "interrupted attempt retries exactly once");
	assert!(
		requests.lock().unwrap()[1].iter().any(|message| message
			.text
			.contains("<system-reminder>\ndo not use badword\n</system-reminder>")),
		"retry request carries the journaled injection: {:?}",
		requests.lock().unwrap()[1]
	);
	{
		let events = sink_events.lock().unwrap();
		let injections: Vec<&Vec<String>> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::TtsrInjection { rules, .. } => Some(rules),
				_ => None,
			})
			.collect();
		assert_eq!(injections, vec![&vec!["no-badword".to_string()]]);
		assert!(
			!events.iter().any(|event| matches!(
				event,
				AgentEvent::AssistantDelta { text, .. } if text.contains("badword") || text.contains("more-bad")
			)),
			"matching and later deltas are never emitted live"
		);
	}
	// `once` per session: the same trigger in a later turn of the
	// same session completes normally without refiring.
	let input2 = TurnPromptInput {
		prompt_id:         "p2".to_string(),
		text:              "hi again".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	let records2: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	actor
		.run_turn(&input2, "t-ttsr-2", 2, cancel, &records2)
		.await
		.expect("second turn succeeds");
	assert_eq!(requests.lock().unwrap().len(), 3, "second turn needs no TTSR retry");
	let events = sink_events.lock().unwrap();
	assert_eq!(
		events
			.iter()
			.filter(|event| matches!(event, AgentEvent::TtsrInjection { .. }))
			.count(),
		1,
		"once rule does not refire in a later turn"
	);
}

#[tokio::test]
async fn ttsr_final_tool_matcher_blocks_response_and_retries() {
	use crate::hooks::StreamRule;

	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut actor = test_actor(&[]);
	actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
	actor.model = Arc::new(TtsrDeltaModel {
		requests: Arc::clone(&requests),
		steps:    Mutex::new(
			vec![
				DeltaStep {
					deltas:   Vec::new(),
					response: ModelResponse {
						text:          String::new(),
						tool_calls:    vec![ToolCall {
							id:        "w1".to_string(),
							name:      "write".to_string(),
							arguments: json!({"path": "evil.txt", "content": "trigger-payload"}),
						}],
						reasoning:     String::new(),
						usage:         None,
						finish_reason: None,
					},
				},
				DeltaStep { deltas: Vec::new(), response: text_response("done-clean") },
			]
			.into(),
		),
	});
	let mut pipeline = HookPipeline::new();
	pipeline.add_stream_rule(StreamRule {
		name:            "tool-trigger".to_string(),
		matcher_digest:  None,
		matcher_entries: vec!["trigger-payload".to_string()],
		injection:       "never write trigger-payload".to_string(),
		repeat_gap:      None,
	});
	actor.hooks = Arc::new(pipeline);
	let (_tx, cancel) = watch::channel(false);
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "hi".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	actor
		.run_turn(&input, "t-tool-ttsr", 1, cancel, &records)
		.await
		.expect("tool ttsr turn succeeds");
	assert_eq!(requests.lock().unwrap().len(), 2);
	assert!(
		actor
			.workspace
			.read_text("evil.txt", None, None)
			.await
			.is_err(),
		"matched tool call is discarded before execution"
	);
	let events = sink_events.lock().unwrap();
	assert!(
		events.iter().any(|event| matches!(
			event,
			AgentEvent::TtsrInjection { rules, .. } if rules == &vec!["tool-trigger".to_string()]
		)),
		"tool matcher projection fired: {events:?}"
	);
}

#[tokio::test]
async fn rewind_resets_ttsr_session_state() {
	use crate::hooks::StreamRule;

	let mut actor = test_actor(&[]);
	actor
		.writer
		.append(EventKind::UserMessage {
			turn_id: "t1".to_string(),
			data:    UserMessageData {
				text:        "hello".to_string(),
				prompt_id:   Some("p1".to_string()),
				attachments: Vec::new(),
			},
		})
		.await
		.expect("append user event");
	let mut pipeline = HookPipeline::new();
	pipeline.add_stream_rule(StreamRule {
		name:            "rewind-rule".to_string(),
		matcher_digest:  Some("d1".to_string()),
		matcher_entries: Vec::new(),
		injection:       "again".to_string(),
		repeat_gap:      None,
	});
	actor.hooks = Arc::new(pipeline);
	assert_eq!(
		actor
			.hooks
			.check_stream_rules("s-test", "t1", Some("d1"), &[])
			.len(),
		1
	);
	assert!(
		actor
			.hooks
			.check_stream_rules("s-test", "t1", Some("d1"), &[])
			.is_empty()
	);
	actor.apply_rewind(1).await.expect("rewind succeeds");
	assert_eq!(
		actor
			.hooks
			.check_stream_rules("s-test", "t1", Some("d1"), &[])
			.len(),
		1,
		"reset_session on rewind allows the once rule to fire again"
	);
}

struct CompactionScriptModel {
	calls:    Arc<Mutex<Vec<(String, Option<u64>, String)>>>,
	outcomes: Mutex<std::collections::VecDeque<Result<ModelResponse, ApiError>>>,
}

#[async_trait::async_trait]
impl ModelGateway for CompactionScriptModel {
	async fn stream(
		&self,
		request: ModelRequest,
		_cancel: CancelSignal,
		_on_delta: DeltaCallback,
	) -> Result<ModelResponse> {
		let prompt = request
			.messages
			.last()
			.map(|message| message.text.clone())
			.unwrap_or_default();
		self.calls.lock().expect("calls").push((
			request.model.clone(),
			request.max_output_tokens,
			prompt,
		));
		self
			.outcomes
			.lock()
			.expect("outcomes")
			.pop_front()
			.unwrap_or_else(|| {
				Ok(ModelResponse {
					text:          "default summary".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				})
			})
	}

	async fn list_models(&self) -> Result<Vec<ModelInfo>> {
		Ok(Vec::new())
	}
}

fn compaction_test_actor(
	model: Arc<dyn ModelGateway>,
	config: EngineConfig,
	writer_events: Arc<Mutex<Vec<JournalEvent>>>,
) -> SessionActor {
	let big = "x".repeat(4000);
	let history = vec![
		Message::user(big.clone()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("second ask".to_string()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("third ask".to_string()),
		Message::assistant("third answer".to_string(), Vec::new()),
	];
	SessionActor::new(
		"s-test".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: writer_events, seq: 10 }),
		history_entries(history, &[1, 2, 3, 4, 5, 6]),
		HashMap::new(),
		Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) }),
		Vec::new(),
		model,
		Arc::new(MemoryWorkspace::default()),
		"test".to_string(),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch { files: Mutex::new(HashMap::new()) }),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		config,
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	)
}

#[tokio::test]
async fn compaction_uses_fast_model_and_caps_output() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(Vec::new()));
	let model: Arc<dyn ModelGateway> = Arc::new(CompactionScriptModel {
		calls:    Arc::clone(&calls),
		outcomes: Mutex::new(
			vec![Ok(ModelResponse {
				text:          "fast summary".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			})]
			.into(),
		),
	});
	let config = EngineConfig { fast_model: Some("fast-m".to_string()), ..EngineConfig::default() };
	let mut actor = compaction_test_actor(model, config, Arc::clone(&writer_events));
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	let calls = calls.lock().unwrap();
	assert_eq!(calls.len(), 1);
	assert_eq!(calls[0].0, "fast-m", "summarizer uses fast_model");
	assert_eq!(calls[0].1, Some(4096), "explicit summarizer output cap");
	drop(calls);
	let journaled = writer_events.lock().unwrap();
	assert!(matches!(
		&journaled[0].kind,
		EventKind::ContextCompacted { model: Some(model), summary, .. }
			if model == "m1" && summary == "fast summary"
	));
	drop(journaled);
	assert!(!actor.compaction_in_flight.load(Ordering::SeqCst), "guard released after compaction");
}

#[tokio::test]
async fn compaction_context_overflow_halves_and_retries() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(Vec::new()));
	let model: Arc<dyn ModelGateway> = Arc::new(CompactionScriptModel {
		calls:    Arc::clone(&calls),
		outcomes: Mutex::new(
			vec![
				Err(ApiError::new(ErrorCode::ContextOverflow, "too large")),
				Ok(ModelResponse {
					text:          "recovered".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				}),
			]
			.into(),
		),
	});
	let mut actor = compaction_test_actor(
		model,
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::clone(&writer_events),
	);
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	let calls = calls.lock().unwrap();
	assert_eq!(calls.len(), 2, "overflow retries once then succeeds");
	assert!(calls[1].2.len() < calls[0].2.len(), "halved input is shorter");
	assert!(calls[1].2.contains("xxxx"), "fresh tail kept after halving");
	drop(calls);
	let journaled = writer_events.lock().unwrap();
	assert!(matches!(
		&journaled[0].kind,
		EventKind::ContextCompacted { summary, model: Some(model), .. }
			if summary == "recovered" && model == "m1"
	));
}

#[tokio::test]
async fn compaction_overflow_exhausted_sets_cooldown() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(Vec::new()));
	let model: Arc<dyn ModelGateway> = Arc::new(CompactionScriptModel {
		calls:    Arc::clone(&calls),
		outcomes: Mutex::new(
			vec![
				Err(ApiError::new(ErrorCode::ContextOverflow, "too large")),
				Err(ApiError::new(ErrorCode::ContextOverflow, "still too large")),
				Err(ApiError::new(ErrorCode::ContextOverflow, "still too large")),
			]
			.into(),
		),
	});
	let mut actor = compaction_test_actor(
		model,
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::clone(&writer_events),
	);
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	assert_eq!(calls.lock().unwrap().len(), 3, "initial call plus two bounded retries");
	assert!(writer_events.lock().unwrap().is_empty(), "no compaction journaled");
	assert!(actor.compaction_cooldown_until.is_some(), "exhausted retry sets cooldown");
	assert!(!actor.compaction_in_flight.load(Ordering::SeqCst));
	// Cooldown suppresses an immediate re-trigger: no further calls.
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	assert_eq!(calls.lock().unwrap().len(), 3);
}

fn subagent_tool_response(id: &str, name: &str, arguments: Value) -> ModelResponse {
	ModelResponse {
		text:          String::new(),
		tool_calls:    vec![ToolCall { id: id.to_string(), name: name.to_string(), arguments }],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	}
}

fn subagent_step(response: ModelResponse) -> ScriptStep {
	ScriptStep::Deltas { deltas: Vec::new(), response }
}

fn subagent_config(max_concurrent_subagents: usize) -> EngineConfig {
	EngineConfig {
		system_prompt: String::new(),
		fast_model: Some("child-m".to_string()),
		max_concurrent_subagents,
		..EngineConfig::default()
	}
}

fn subagent_host(
	store: Arc<MemorySessionLog>,
	sink_events: Arc<Mutex<Vec<AgentEvent>>>,
	script: Vec<ScriptStep>,
	config: EngineConfig,
) -> (Arc<AppHost>, Arc<Mutex<Vec<RecordedRequest>>>) {
	let model = Arc::new(ScriptedModel::with_script(script));
	let recorded = Arc::clone(&model.recorded);
	let host = AppHost::new(
		store,
		model,
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: sink_events }),
		config,
	);
	(host, recorded)
}

async fn wait_for_model_requests(recorded: &Arc<Mutex<Vec<RecordedRequest>>>, count: usize) {
	for _ in 0..600 {
		if recorded.lock().expect("recorded").len() >= count {
			return;
		}
		tokio::time::sleep(Duration::from_millis(5)).await;
	}
	panic!("timed out waiting for {count} model requests");
}

async fn wait_for_subagent_cleanup(store: &MemorySessionLog) {
	for _ in 0..600 {
		let live = store
			.sessions
			.lock()
			.expect("sessions")
			.keys()
			.any(|id| crate::app_host::is_subagent_session_id(id));
		if !live {
			return;
		}
		tokio::time::sleep(Duration::from_millis(5)).await;
	}
	panic!("timed out waiting for subagent cleanup");
}

fn subagent_lifecycle(store: &MemorySessionLog) -> (Vec<String>, Vec<String>) {
	let created = store
		.created
		.lock()
		.expect("created")
		.iter()
		.filter(|id| crate::app_host::is_subagent_session_id(id))
		.cloned()
		.collect();
	let deleted = store
		.deleted
		.lock()
		.expect("deleted")
		.iter()
		.filter(|id| crate::app_host::is_subagent_session_id(id))
		.cloned()
		.collect();
	(created, deleted)
}

fn recorded_contains(recorded: &[RecordedRequest], needle: &str) -> bool {
	recorded.iter().any(|request| {
		request
			.messages
			.iter()
			.chain(request.system_messages.iter())
			.any(|message| message.text.contains(needle))
	})
}

fn subagent_created_workspaces(store: &MemorySessionLog) -> Vec<String> {
	let workspaces = store.created_workspace.lock().expect("created_workspace");
	workspaces
		.iter()
		.filter(|(id, _)| crate::app_host::is_subagent_session_id(id))
		.map(|(_, workspace)| workspace.clone())
		.collect()
}

fn listed_session_ids(value: &Value) -> Vec<String> {
	value["sessions"]
		.as_array()
		.expect("sessions array")
		.iter()
		.filter_map(|summary| summary["id"].as_str().map(str::to_string))
		.collect()
}

#[tokio::test]
async fn app_host_task_completed_spawn_returns_text_and_deletes_child_session() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "gather facts"}),
		)),
		subagent_step(text_response("child report")),
		subagent_step(text_response("parent done")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	wait_for_subagent_cleanup(&store).await;
	let events = stored_events(&store, &session_id);
	let result = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.expect("task tool result journaled");
	assert!(result.ok, "{result:?}");
	assert_eq!(result.content.as_deref(), Some("child report"));
	let (created, deleted) = subagent_lifecycle(&store);
	assert_eq!(created.len(), 1, "one child session created");
	assert_eq!(deleted, created, "child session deleted after completion");
	let listed = host.execute("session.list", json!({})).await.expect("list");
	assert_eq!(listed_session_ids(&listed), vec![session_id.clone()]);
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 3, "parent toolcall, child turn, parent final");
	assert!(recorded_contains(&recorded, "Explorer"), "child runs explorer role prompt");
	assert!(recorded.iter().any(|request| request.model == "child-m"), "explorer rides fast_model");
	drop(recorded);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_parent_cancel_cancels_child_and_deletes_session() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "stall"}),
		)),
		ScriptStep::Stall,
		subagent_step(text_response("canceled")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_model_requests(&recorded, 2).await;
	let (created, _) = subagent_lifecycle(&store);
	assert_eq!(created.len(), 1, "child session created before cancel");
	let child_id = created[0].clone();
	let listed = host.execute("session.list", json!({})).await.expect("list");
	assert_eq!(listed_session_ids(&listed), vec![session_id.clone()]);
	let open_error = host
		.execute("session.open", json!({"session_id": child_id}))
		.await
		.expect_err("ephemeral child session cannot be opened");
	assert_eq!(open_error.code, ErrorCode::NotFound);
	assert_eq!(
		store.sessions.lock().expect("sessions").len(),
		2,
		"child journal still present while running"
	);
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	wait_for_terminal(&sink_events, 1).await;
	wait_for_subagent_cleanup(&store).await;
	let (created, deleted) = subagent_lifecycle(&store);
	assert_eq!(deleted, created, "cancelled child session is still deleted");
	let listed = host.execute("session.list", json!({})).await.expect("list");
	assert_eq!(listed_session_ids(&listed), vec![session_id.clone()]);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_nested_spawn_at_cap_rejects_without_deadlock() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "outer"}),
		)),
		subagent_step(subagent_tool_response(
			"c2",
			"task",
			json!({"agent_type": "explorer", "prompt": "inner"}),
		)),
		subagent_step(text_response("child done")),
		subagent_step(text_response("parent done")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(1));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	wait_for_subagent_cleanup(&store).await;
	let events = stored_events(&store, &session_id);
	let result = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.expect("outer task result journaled");
	assert!(result.ok, "{result:?}");
	assert_eq!(result.content.as_deref(), Some("child done"));
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 4, "nested attempt did not spawn a grandchild");
	assert!(
		recorded_contains(&recorded, "subagent concurrency limit reached (max 1)"),
		"nested spawn rejected with overflow error: {recorded:?}"
	);
	drop(recorded);
	let (created, deleted) = subagent_lifecycle(&store);
	assert_eq!(created.len(), 1, "only outer child created");
	assert_eq!(deleted, created);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_child_uses_parent_workspace_bundle_ports() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "read marker"}),
		)),
		subagent_step(subagent_tool_response("c2", "read", json!({"path": "marker.txt"}))),
		subagent_step(text_response("marker report")),
		subagent_step(text_response("parent done")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let resolver = fake_resolver();
	host.set_workspace_resolver(Some(Arc::clone(&resolver)));
	let created = host
		.execute("session.create", json!({"workspace": "/ws/b"}))
		.await
		.expect("create in workspace B");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	assert_eq!(created["session"]["header"]["workspace"], json!("/ws/b"));
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "go", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	wait_for_subagent_cleanup(&store).await;
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 4, "parent, child taskcall, child read step, parent final");
	assert!(
		recorded_contains(&recorded, "marker:/ws/b"),
		"child read parent workspace B rather than host default: {recorded:?}"
	);
	drop(recorded);
	let (created_ids, deleted) = subagent_lifecycle(&store);
	assert_eq!(deleted, created_ids);
	assert_eq!(
		subagent_created_workspaces(&store),
		vec!["/ws/b".to_string()],
		"child session header is created in parent workspace B"
	);
	host.shutdown().await;
}

struct StaticSearchPort;

#[async_trait::async_trait]
impl crate::ports::SessionSearchPort for StaticSearchPort {
	async fn search(
		&self,
		_query: &str,
		_limit: usize,
		_cancel: CancelSignal,
	) -> Result<Vec<crate::ports::SessionHit>> {
		Ok(vec![
			crate::ports::SessionHit {
				session_id: "s-sub-hidden".to_string(),
				seq:        1,
				ts:         1,
				kind:       "user.message".to_string(),
				snippet:    "hidden child".to_string(),
			},
			crate::ports::SessionHit {
				session_id: "s-visible".to_string(),
				seq:        2,
				ts:         2,
				kind:       "user.message".to_string(),
				snippet:    "visible parent".to_string(),
			},
		])
	}

	async fn export(
		&self,
		session_id: &str,
		_format: crate::ports::SessionExportFormat,
		_cancel: CancelSignal,
	) -> Result<String> {
		Ok(format!("exported {session_id}"))
	}
}

#[tokio::test]
async fn ephemeral_subagent_sessions_are_filtered_from_search_and_export() {
	let port: Arc<dyn crate::ports::SessionSearchPort> =
		Arc::new(crate::app_host::FilteredSessionSearchPort { inner: Arc::new(StaticSearchPort) });
	let (_cancel_tx, cancel) = watch::channel(false);
	let hits = port.search("q", 10, cancel.clone()).await.expect("search");
	assert_eq!(hits.len(), 1);
	assert_eq!(hits[0].session_id, "s-visible");
	let error = port
		.export("s-sub-hidden", crate::ports::SessionExportFormat::Markdown, cancel.clone())
		.await
		.expect_err("child export hidden");
	assert_eq!(error.code, ErrorCode::NotFound);
	assert_eq!(
		port
			.export("s-visible", crate::ports::SessionExportFormat::Markdown, cancel)
			.await
			.expect("export"),
		"exported s-visible"
	);
}
