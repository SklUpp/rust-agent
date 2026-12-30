use std::sync::atomic::Ordering;

use serde_json::json;

use super::{builders::*, harness::*, *};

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

		fn respond(&self, _request_id: &str, _decision: ApprovalDecision) -> Result<()> {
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
				id:                "c1".to_string(),
				name:              "think".to_string(),
				arguments:         json!({"thoughts": "first"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c2".to_string(),
				name:              "think".to_string(),
				arguments:         json!({"thoughts": "second"}),
				thought_signature: None,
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
		results[1].content.is_none(),
		"skip leaves content empty so tool_result_text does not duplicate: {:?}",
		results[1].content
	);
	assert!(
		results[1]
			.error
			.as_ref()
			.is_some_and(|error| error.message.contains("new user message")),
		"skip error notes the steer: {:?}",
		results[1].error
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
			id:                "c1".to_string(),
			name:              "bash".to_string(),
			arguments:         json!({"command": "echo hi"}),
			thought_signature: None,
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
				id:                "c1".to_string(),
				name:              "ask".to_string(),
				arguments:         json!({"questions": [{"id": "q1", "question": "Pick?", "options": [{"label": "A"}, {"label": "B"}]}]}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c2".to_string(),
				name:              "think".to_string(),
				arguments:         json!({"thoughts": "later"}),
				thought_signature: None,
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
async fn session_status_includes_sorted_pending_gates_and_double_respond_is_not_found() {
	use crate::{
		domain::{ApprovalTier, AskOption, AskPrompt, AskQuestion},
		ports::{PendingApproval, PendingAsk, UnavailableWebFetchPort, UnavailableWebSearchPort},
	};

	struct PendingApprovals {
		pending: Mutex<Vec<PendingApproval>>,
	}

	#[async_trait::async_trait]
	impl ApprovalPort for PendingApprovals {
		async fn request(&self, _prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
			ApprovalDecision::Deny
		}

		fn respond(&self, request_id: &str, _decision: ApprovalDecision) -> Result<()> {
			let mut pending = self.pending.lock().expect("pending approvals");
			let before = pending.len();
			pending.retain(|entry| entry.request_id != request_id);
			if pending.len() == before {
				return Err(ApiError::new(ErrorCode::NotFound, "approval request not found"));
			}
			Ok(())
		}

		fn set_foreground(&self, _active: bool) {}

		fn pending_approvals(&self) -> Vec<PendingApproval> {
			self.pending.lock().expect("pending approvals").clone()
		}
	}

	struct PendingAsks {
		pending: Mutex<Option<PendingAsk>>,
	}

	#[async_trait::async_trait]
	impl AskPort for PendingAsks {
		async fn ask(&self, _prompt: AskPrompt, _cancel: CancelSignal) -> AskOutcome {
			AskOutcome::Cancelled
		}

		fn respond(
			&self,
			request_id: &str,
			_answers: Vec<AskAnswer>,
			_cancelled: bool,
		) -> Result<()> {
			let mut pending = self.pending.lock().expect("pending ask");
			if pending
				.as_ref()
				.is_some_and(|entry| entry.request_id == request_id)
			{
				pending.take();
				Ok(())
			} else {
				Err(ApiError::new(ErrorCode::NotFound, "ask request not found"))
			}
		}

		fn set_foreground(&self, _active: bool) {}

		fn pending_ask(&self) -> Option<PendingAsk> {
			self.pending.lock().expect("pending ask").clone()
		}
	}

	let approval = Arc::new(PendingApprovals { pending: Mutex::new(Vec::new()) });
	let ask = Arc::new(PendingAsks { pending: Mutex::new(None) });
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new_with_extra(
		store,
		Arc::new(ScriptedModel {
			responses: Mutex::new(std::collections::VecDeque::new()),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		approval.clone(),
		ask.clone(),
		Arc::new(UnavailableWebSearchPort),
		Arc::new(UnavailableWebFetchPort),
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

	let approval_prompt = |call_id: &str, tool: &str, session: &str| ApprovalPrompt {
		session_id:      session.to_string(),
		call_id:         call_id.to_string(),
		tool:            tool.to_string(),
		summary:         format!("run {tool}"),
		arguments:       json!({"path": "a"}),
		always_patterns: Vec::new(),
		origin:          None,
		tier:            ApprovalTier::Routine,
	};
	approval.pending.lock().expect("pending approvals").extend([
		PendingApproval {
			request_id: "appr-b".to_string(),
			prompt:     approval_prompt("call-b", "write", &session_id),
		},
		PendingApproval {
			request_id: "appr-a".to_string(),
			prompt:     approval_prompt("call-a", "read", &session_id),
		},
		PendingApproval {
			request_id: "appr-other".to_string(),
			prompt:     approval_prompt("call-other", "bash", "s-other"),
		},
	]);
	*ask.pending.lock().expect("pending ask") = Some(PendingAsk {
		request_id: "ask-m".to_string(),
		prompt:     AskPrompt {
			session_id: session_id.clone(),
			call_id:    "call-m".to_string(),
			questions:  vec![AskQuestion {
				id:          "q1".to_string(),
				question:    "Pick one".to_string(),
				header:      None,
				hint:        None,
				options:     vec![AskOption {
					label:       "A".to_string(),
					description: None,
					preview:     None,
				}],
				multi:       false,
				recommended: None,
			}],
		},
	});

	let status = host
		.execute("session.status", json!({"session_id": session_id}))
		.await
		.expect("status with pending gates");
	let gates = status["pending_gates"]
		.as_array()
		.expect("pending_gates array");
	let ids: Vec<&str> = gates
		.iter()
		.map(|gate| gate["request_id"].as_str().expect("request_id"))
		.collect();
	assert_eq!(ids, vec!["appr-a", "appr-b", "ask-m"], "sorted and filtered: {status}");
	assert_eq!(gates[0]["kind"], "approval");
	assert_eq!(gates[0]["approval"]["call_id"], "call-a");
	assert_eq!(gates[0]["approval"]["tool"], "read");
	assert!(gates[0].get("ask").is_none());
	assert_eq!(gates[2]["kind"], "ask");
	assert_eq!(gates[2]["ask"]["questions"][0]["id"], "q1");
	assert!(gates[2].get("approval").is_none());

	host
		.execute("approval.respond", json!({"request_id": "appr-a", "allow": true}))
		.await
		.expect("first approval respond");
	let error = host
		.execute("approval.respond", json!({"request_id": "appr-a", "allow": false}))
		.await
		.expect_err("second approval respond must be NotFound");
	assert_eq!(error.code, ErrorCode::NotFound);

	host
		.execute("ask.respond", json!({"request_id": "ask-m", "cancelled": true}))
		.await
		.expect("first ask respond");
	let error = host
		.execute("ask.respond", json!({"request_id": "ask-m", "cancelled": true}))
		.await
		.expect_err("second ask respond must be NotFound");
	assert_eq!(error.code, ErrorCode::NotFound);

	let status = host
		.execute("session.status", json!({"session_id": session_id}))
		.await
		.expect("status after responses");
	let ids: Vec<&str> = status["pending_gates"]
		.as_array()
		.expect("pending_gates array")
		.iter()
		.map(|gate| gate["request_id"].as_str().expect("request_id"))
		.collect();
	assert_eq!(ids, vec!["appr-b"], "responded gates disappear: {status}");

	host
		.execute("approval.respond", json!({"request_id": "appr-b", "allow": true}))
		.await
		.expect("last gate respond");
	let status = host
		.execute("session.status", json!({"session_id": session_id}))
		.await
		.expect("status without pending gates");
	assert!(status.get("pending_gates").is_none(), "empty gates omitted: {status}");
	host.shutdown().await;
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
			id:                "c1".to_string(),
			name:              "write".to_string(),
			arguments:         json!({"path": "a.txt", "content": "x"}),
			thought_signature: None,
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
			id:                "c1".to_string(),
			name:              "bash".to_string(),
			arguments:         json!({"command": "printf hello"}),
			thought_signature: None,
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
