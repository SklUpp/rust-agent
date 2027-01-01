use super::{builders::*, harness::*, *};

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
	// terminally (reason `empty_stop/no_content`), not a silent completion.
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
	assert_eq!(finished[1].reason.as_deref(), Some("empty_stop/no_content"));
	assert!(
		finished[1]
			.error
			.as_ref()
			.is_some_and(|error| error.message.contains("no-content")),
		"empty terminal carries classified kind: {:?}",
		finished[1].error
	);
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
				id:                "c1".to_string(),
				name:              "bash".to_string(),
				arguments:         json!({"command": "echo hi"}),
				thought_signature: None,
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

#[test]
fn roster_latch_caches_tools_tokens_and_breakdown_reuses_it() {
	let mut actor = test_actor(&[]);
	let first = actor.build_model_request("m1", &[], None, None);
	let expected_tools = crate::domain::estimate_tools_tokens(&first.tools[..]);
	assert!(expected_tools > 0, "non-empty roster has a token estimate");
	let latch = actor.roster_latch.as_ref().expect("roster latched");
	assert_eq!(latch.tools_tokens, expected_tools);
	let latch_tools = Arc::as_ptr(&latch.tools);
	let tools_tokens = latch.tools_tokens;
	let second = actor.build_model_request("m1", &[], None, None);
	let latch_after = actor.roster_latch.as_ref().expect("roster latched");
	assert!(Arc::ptr_eq(&first.tools, &second.tools));
	assert_eq!(Arc::as_ptr(&latch_after.tools), latch_tools);
	assert_eq!(latch_after.tools_tokens, tools_tokens, "cached until roster changes");

	actor.history = vec![
		HistoryEntry::new(1, None, Message::user("hello"), 0),
		HistoryEntry::new(2, Some(1), Message::assistant("world", Vec::new()), 0),
		HistoryEntry::new(3, Some(2), Message::tool("c1", "result"), 0),
		HistoryEntry::new(4, Some(3), crate::ports::compaction_summary_message("earlier"), 0),
	];
	let usage = ModelUsage { input_tokens: Some(10), ..ModelUsage::default() };
	let context = actor
		.context_for_usage(&usage, Some("m1"))
		.expect("context usage");
	let breakdown = context.breakdown.expect("breakdown attached");
	assert!(breakdown.estimated);
	assert_eq!(breakdown.tools, tools_tokens);
	assert!(breakdown.conversation > 0);
	assert!(breakdown.tool_results > 0);
	assert!(breakdown.summary > 0);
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
	assert_eq!(
		usage.output_tokens, None,
		"untimed empty-attempt output tokens are stripped from the pending fold"
	);
	assert_eq!(assistants[0].reasoning, "t3", "last reasoning preserved");
	let finished = events.iter().find_map(|event| match &event.kind {
		EventKind::TurnFinished { data, .. } => Some(data),
		_ => None,
	});
	let finished = finished.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed);
	assert_eq!(finished.reason.as_deref(), Some("empty_stop/thinking_only"));
	assert!(
		finished
			.error
			.as_ref()
			.is_some_and(|error| error.message.contains("thinking-only")),
		"reasoning-only terminal carries classified kind: {:?}",
		finished.error
	);
	host.shutdown().await;
}

fn empty_response_fixture(text: &str, reasoning: &str) -> ModelResponse {
	ModelResponse {
		text:          text.to_string(),
		tool_calls:    Vec::new(),
		reasoning:     reasoning.to_string(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	}
}

async fn assert_empty_kind(script: Vec<ScriptStep>, kind: &str, tag: &str) {
	let model = Arc::new(ScriptedModel::with_script(script));
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	wait_for_terminal(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed);
	let expected_reason = format!("empty_stop/{tag}");
	assert_eq!(finished.reason.as_deref(), Some(expected_reason.as_str()));
	let error = finished.error.as_ref().expect("empty error");
	assert!(
		error.message.contains(expected_reason.as_str()),
		"error detail carries reason tag: {}",
		error.message
	);
	assert!(
		error.message.contains(kind),
		"error detail carries kind form {kind}: {}",
		error.message
	);
	let details = error.details.as_ref().expect("error details");
	assert_eq!(details["kind"], kind);
	assert_eq!(details["empty_completion"], tag);
	host.shutdown().await;
}

#[tokio::test]
async fn empty_completion_no_content_is_classified() {
	let step =
		|| ScriptStep::Deltas { deltas: Vec::new(), response: empty_response_fixture("", "") };
	assert_empty_kind(vec![step(), step(), step()], "no-content", "no_content").await;
}

#[tokio::test]
async fn empty_completion_whitespace_only_is_classified() {
	let step =
		|| ScriptStep::Deltas { deltas: Vec::new(), response: empty_response_fixture(" \n\t", "") };
	assert_empty_kind(vec![step(), step(), step()], "whitespace-only", "whitespace_only").await;
}

#[tokio::test]
async fn empty_completion_thinking_only_is_classified() {
	let step = || ScriptStep::Deltas {
		deltas:   Vec::new(),
		response: empty_response_fixture("", "thinking but no answer"),
	};
	assert_empty_kind(vec![step(), step(), step()], "thinking-only", "thinking_only").await;
}

#[tokio::test]
async fn empty_completion_empty_blocks_is_classified() {
	let step = || ScriptStep::Deltas {
		deltas:   vec![ModelDelta::Text(String::new())],
		response: empty_response_fixture("", ""),
	};
	assert_empty_kind(vec![step(), step(), step()], "empty-blocks", "empty_blocks").await;
}

fn exact_cycle_runaway() -> String {
	let unit: String = ('a'..='z').chain('A'..='S').collect();
	assert_eq!(unit.len(), 45);
	unit.repeat(4)
}

#[tokio::test]
async fn exact_cycle_recovery_retries_at_most_twice_per_turn() {
	let runaway = exact_cycle_runaway();
	let step = || ScriptStep::Deltas {
		deltas:   vec![ModelDelta::Text(runaway.clone())],
		response: text_response(&runaway),
	};
	let model = Arc::new(ScriptedModel::with_script(vec![step(), step(), step(), step()]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	wait_for_terminal(&sink_events, 1).await;
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 3, "cap 2 accepts the third cycle without another request");
	assert!(
		recorded[0]
			.messages
			.iter()
			.all(|message| !message.text.contains("exact_cycle_detected")),
		"first request carries no retry guidance"
	);
	for (index, attempt) in [(1usize, "#1/2"), (2usize, "#2/2")] {
		assert!(
			recorded[index].messages.iter().any(|message| {
				message.role == MessageRole::User
					&& message.text.contains("exact_cycle_detected")
					&& message.text.contains(attempt)
			}),
			"request {index} carries bounded guidance for {attempt}: {:?}",
			recorded[index].messages
		);
	}
	drop(recorded);
	let events = stored_events(&store, &session_id);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Completed);
	host.shutdown().await;
}

#[tokio::test]
async fn exact_cycle_recovery_never_intercepts_user_cancel() {
	let runaway = exact_cycle_runaway();
	let model = Arc::new(ScriptedModel::with_script(vec![ScriptStep::DeltasThenStall {
		deltas: vec![ModelDelta::Text(runaway)],
	}]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	for _ in 0..600 {
		if !recorded.lock().expect("recorded").is_empty() {
			break;
		}
		tokio::time::sleep(std::time::Duration::from_millis(5)).await;
	}
	assert!(!recorded.lock().expect("recorded").is_empty(), "first request reached stream");
	// The cycle delta aborts the child stream immediately, so
	// abort-driven injection retries may legitimately be recorded
	// before the cancel RPC; the invariant is quiescence after it.
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	let recorded_at_cancel = recorded.lock().expect("recorded").len();
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(
		recorded.lock().expect("recorded").len(),
		recorded_at_cancel,
		"no new request may be recorded after the cancel RPC completes"
	);
	let events = stored_events(&store, &session_id);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	// Cancelled when the RPC wins the race against the abort retry,
	// Failed (capped exact cycle) when the retries finish first.
	assert!(
		matches!(finished.status, TurnStatus::Cancelled | TurnStatus::Failed),
		"unexpected terminal status: {:?}",
		finished.status
	);
	host.shutdown().await;
}

fn retry_wait_events(events: &Arc<Mutex<Vec<AgentEvent>>>) -> Vec<(u32, u64, String)> {
	events
		.lock()
		.expect("events")
		.iter()
		.filter_map(|event| match event {
			AgentEvent::RetryWait { attempt, delay_ms, reason, .. } => {
				Some((*attempt, *delay_ms, reason.clone()))
			},
			_ => None,
		})
		.collect()
}

#[tokio::test]
async fn thinking_only_cutoffs_retry_at_most_once_then_fail_terminal() {
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::FailAfter {
			deltas: vec![ModelDelta::Reasoning("t1".to_string())],
			error:  ApiError::new(ErrorCode::RateLimited, "slow down"),
		},
		ScriptStep::FailAfter {
			deltas: vec![ModelDelta::Reasoning("t2".to_string())],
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
		2,
		"second consecutive thinking-only cutoff is terminal, not retried"
	);
	let waits = retry_wait_events(&sink_events);
	assert_eq!(waits.len(), 1, "one retry wait event: {waits:?}");
	assert_eq!(waits[0].0, 1);
	assert!(waits[0].1 >= 500, "backoff delay measured in ms: {}", waits[0].1);
	assert_eq!(waits[0].2, "RateLimited");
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
async fn retried_attempt_discards_uncommitted_reasoning() {
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::FailAfter {
			deltas: vec![ModelDelta::Reasoning("stale".to_string())],
			error:  ApiError::new(ErrorCode::Timeout, "stream cut off"),
		},
		ScriptStep::FailBefore(ApiError::new(ErrorCode::AuthRejected, "denied")),
	]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(recorded.lock().expect("recorded").len(), 2, "thinking-only timeout retried once");
	let events = stored_events(&store, &session_id);
	let assistant_reasoning: Vec<&str> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } => Some(data.reasoning.as_str()),
			_ => None,
		})
		.collect();
	assert!(
		assistant_reasoning
			.iter()
			.all(|reasoning| !reasoning.contains("stale")),
		"failed attempt reasoning must not be journaled after retry: {assistant_reasoning:?}"
	);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed);
	assert_eq!(finished.error.as_ref().expect("error").code, ErrorCode::AuthRejected);
	host.shutdown().await;
}

#[tokio::test]
async fn retry_after_above_live_sleep_cap_fails_fast_without_waiting() {
	let mut error = ApiError::new(ErrorCode::RateLimited, "slow down");
	error.retry_after_ms = Some(30_000);
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::FailBefore(error),
		ScriptStep::Deltas { deltas: Vec::new(), response: scripted_response("late", None) },
	]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	// Lower the live cap after session create: consume_attempt must read
	// the per-attempt live config, not a session latched value.
	let mut live = host.app_config();
	live.execution_retry_sleep_cap_secs = 5;
	host.reload_config(live);
	scripted_prompt(&host, &session_id).await;
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(
		recorded.lock().expect("recorded").len(),
		1,
		"Retry-After above cap fails fast instead of sleeping/retrying"
	);
	assert!(retry_wait_events(&sink_events).is_empty(), "no retry wait surfaced");
	let events = stored_events(&store, &session_id);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed);
	let error = finished.error.as_ref().expect("error");
	assert_eq!(error.code, ErrorCode::RateLimited);
	assert_eq!(error.retry_after_ms, Some(30_000));
	host.shutdown().await;
}

#[tokio::test]
async fn at_compaction_keys_defer_until_boundary_and_model_overrides_apply_on_switch() {
	use crate::{config::AppConfig, edit_core::EditMode};
	let mut actor = test_actor(&[]);
	let live = Arc::clone(&actor.config.live_config);
	let mut pending = AppConfig::default();
	pending.edit_mode = EditMode::Hashline;
	pending
		.edit_model_overrides
		.insert("m-override".to_string(), EditMode::ApplyPatch);
	pending.tools_disabled = vec!["bash".to_string()];
	pending.discovery_skills = false;
	pending.context_append_system_prompt = Some("pending".to_string());
	pending.memory_enabled = false;
	pending.edit_enforce_seen_lines = true;
	pending.compaction_threshold_percent = 50;
	*live.write().expect("live") = pending;

	// Before the boundary, AtCompaction/NextSession keys stay latched.
	assert_eq!(actor.latched.edit_mode, EditMode::Replace);
	assert!(actor.latched.tools_disabled.is_empty());
	assert!(actor.latched.discovery_skills);
	assert!(actor.latched.context_append_system_prompt.is_none());
	assert!(actor.latched.memory_enabled);
	assert!(!actor.latched.enforce_seen_lines);

	// OnModelSwitch: roster recomputes immediately for the new model's override.
	let _ = actor.build_model_request("m-override", &[], None, None);
	let latch = actor.roster_latch.as_ref().expect("roster latched");
	assert_eq!(latch.model, "m-override");
	assert_eq!(latch.edit_mode, EditMode::ApplyPatch);
	// Model switch resets the hashline failure streak.
	actor.hashline_failures.store(4, Ordering::SeqCst);
	actor.note_active_model("m-other");
	assert_eq!(actor.hashline_failures.load(Ordering::SeqCst), 0);

	// Compaction boundary applies AtCompaction keys, never NextSession ones.
	actor
		.append_event(EventKind::ContextCompacted {
			summary:             "summary".to_string(),
			compacted_until_seq: 0,
			tokens_before:       10,
			tokens_after:        5,
			model:               Some("m".to_string()),
			usage:               None,
		})
		.await
		.expect("append compacted");
	assert_eq!(actor.latched.edit_mode, EditMode::Hashline);
	assert_eq!(actor.latched.tools_disabled, vec!["bash".to_string()]);
	assert!(!actor.latched.discovery_skills);
	assert_eq!(actor.latched.context_append_system_prompt.as_deref(), Some("pending"));
	assert!(!actor.latched.memory_enabled);
	assert!(!actor.latched.enforce_seen_lines, "NextSession key stays latched");
	assert_eq!(
		actor.latched.compaction_threshold_percent,
		AppConfig::default().compaction_threshold_percent,
		"NextSession structural cap stays latched"
	);
}

#[tokio::test]
async fn steer_absorption_resets_empty_stop_streak() {
	use crate::queue::{QueuedPrompt, TurnPromptInput};
	let mut actor = test_actor(&[]);
	let mut state = TurnState::new(4);
	state.empty_stops = 3;
	let queued = QueuedPrompt {
		input:   TurnPromptInput {
			prompt_id:         "steer-1".to_string(),
			text:              "pivot".to_string(),
			model:             "m".to_string(),
			attachments:       Vec::new(),
			thinking_level:    None,
			max_output_tokens: None,
		},
		turn_id: "t-followup".to_string(),
	};
	assert!(crate::queue::try_enqueue_followup(&actor.pending_followups, queued));
	let shared = Arc::new(Mutex::new(HashMap::new()));
	let (_tx, cancel) = tokio::sync::watch::channel(false);
	let absorbed = actor
		.absorb_steers("t-1", &shared, &cancel, &mut state)
		.await
		.expect("absorb steer");
	assert!(absorbed);
	assert_eq!(state.empty_stops, 0, "steer starts a fresh empty-stop budget");
}

#[tokio::test]
async fn parent_max_steps_grants_one_tools_disabled_wrap_up_step() {
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::Deltas {
			deltas:   Vec::new(),
			response: ModelResponse {
				text:          String::new(),
				tool_calls:    vec![ToolCall {
					id:                "c1".to_string(),
					name:              "read".to_string(),
					arguments:         json!({"path": "missing.txt"}),
					thought_signature: None,
				}],
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("tool_calls".to_string()),
			},
		},
		ScriptStep::Deltas {
			deltas:   Vec::new(),
			response: scripted_response("final summary", None),
		},
	]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		Arc::clone(&store) as Arc<dyn crate::ports::SessionLog>,
		model,
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		{
			let mut config = EngineConfig::default();
			config.system_prompt = String::new();
			config.app_config.execution_max_steps = 1;
			config.max_steps = 1;
			config
		},
	);
	let session_id = host
		.execute("session.create", json!({}))
		.await
		.expect("create")["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "go", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_terminal(&sink_events, 1).await;
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 2, "one wrap-up request after max_steps");
	assert!(recorded[1].tool_names.is_empty(), "wrap-up disables tools");
	assert!(
		recorded[1]
			.messages
			.last()
			.is_some_and(|message| message.role == MessageRole::User
				&& message.text.contains("Step limit reached")),
		"ephemeral wrap-up tail missing: {:?}",
		recorded[1].messages.last()
	);
	let events = stored_events(&store, &session_id);
	assert!(
		events.iter().any(|event| matches!(
			&event.kind,
			EventKind::TurnFinished { data, .. } if data.status == TurnStatus::Completed
		)),
		"wrap-up salvages the turn: {events:?}"
	);
	assert!(
		events.iter().all(|event| !serde_json::to_string(event)
			.expect("serialize")
			.contains("Step limit reached")),
		"wrap-up notice is never journaled"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn cancel_during_retry_wait_cancels_turn_without_next_attempt() {
	let mut error = ApiError::new(ErrorCode::RateLimited, "slow down");
	error.retry_after_ms = Some(10_000);
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::FailBefore(error),
		ScriptStep::Deltas { deltas: Vec::new(), response: scripted_response("late", None) },
	]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	for _ in 0..600 {
		if !retry_wait_events(&sink_events).is_empty() {
			break;
		}
		tokio::time::sleep(std::time::Duration::from_millis(5)).await;
	}
	let waits = retry_wait_events(&sink_events);
	assert_eq!(waits.len(), 1, "retry wait surfaced before cancel: {waits:?}");
	assert_eq!(waits[0].1, 10_000, "Retry-After delay surfaced to UI");
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(
		recorded.lock().expect("recorded").len(),
		1,
		"cancel during wait aborts before another provider request"
	);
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
async fn retry_on_thinking_only_false_fails_fast_on_first_cutoff() {
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::FailAfter {
			deltas: vec![ModelDelta::Reasoning("t1".to_string())],
			error:  ApiError::new(ErrorCode::RateLimited, "slow down"),
		},
		ScriptStep::Deltas { deltas: Vec::new(), response: scripted_response("late", None) },
	]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	let mut live = host.app_config();
	live.execution_retry_on_thinking_only = false;
	host.reload_config(live);
	scripted_prompt(&host, &session_id).await;
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(
		recorded.lock().expect("recorded").len(),
		1,
		"disabled thinking-only retry fails on the first cutoff"
	);
	assert!(retry_wait_events(&sink_events).is_empty(), "no retry wait surfaced");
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
async fn multi_delta_exact_cycle_abort_with_emitted_output_is_protocol_failure() {
	struct MultiDeltaCycleAbort {
		calls:  Arc<Mutex<usize>>,
		deltas: Vec<String>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for MultiDeltaCycleAbort {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			*self.calls.lock().expect("calls") += 1;
			for delta in &self.deltas {
				on_delta(ModelDelta::Text(delta.clone()));
			}
			Err(ApiError::new(ErrorCode::Cancelled, "child stream aborted"))
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let unit: String = ('a'..='z').chain('A'..='S').collect();
	assert_eq!(unit.len(), 45);
	let calls = Arc::new(Mutex::new(0usize));
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		Arc::new(MultiDeltaCycleAbort {
			calls:  Arc::clone(&calls),
			deltas: vec![unit.clone(), unit.clone(), unit.clone(), unit],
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
	assert_eq!(*calls.lock().expect("calls"), 1, "no retry after emitted exact cycle");
	let events = stored_events(&store, &session_id);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed, "never turns into a user cancel");
	let error = finished.error.as_ref().expect("protocol error");
	assert_eq!(error.code, ErrorCode::Protocol);
	assert!(error.message.contains("exact cycle"), "{}", error.message);
	host.shutdown().await;
}

struct SharedMcpTestTool {
	calls: Arc<Mutex<usize>>,
}

impl crate::ports::Tool for SharedMcpTestTool {
	fn name(&self) -> &str {
		"mcp__fs__read"
	}

	fn description(&self) -> &str {
		"counting MCP proxy"
	}

	fn schema(&self) -> Value {
		json!({"type": "object", "properties": {}})
	}

	fn concurrency(&self) -> crate::ports::ToolConcurrency {
		crate::ports::ToolConcurrency::Shared
	}

	fn validate(&self, _args: &Value, _max_text_bytes: usize) -> Result<()> {
		Ok(())
	}

	fn execute<'a>(
		&'a self,
		_ctx: &'a crate::ports::ToolContext<'a>,
		_args: Value,
	) -> std::pin::Pin<
		Box<dyn std::future::Future<Output = Result<crate::ports::ToolExecution>> + Send + 'a>,
	> {
		let calls = Arc::clone(&self.calls);
		Box::pin(async move {
			*calls.lock().expect("calls") += 1;
			Ok(crate::ports::ToolExecution::success("ran".to_string(), false))
		})
	}
}

#[tokio::test]
async fn shared_parallel_mcp_batch_requires_prompt_mode() {
	let calls = Arc::new(Mutex::new(0usize));
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = xd_actor(Arc::new(AllowPolicy), Arc::new(AllowApproval));
	actor.registry = Arc::new(
		(*actor.registry)
			.clone()
			.with_tool(Arc::new(SharedMcpTestTool { calls: Arc::clone(&calls) })),
	);
	actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
	let (_tx, cancel) = watch::channel(false);
	let tool_calls = vec![
		ToolCall {
			id:                "c1".to_string(),
			name:              "mcp__fs__read".to_string(),
			arguments:         json!({}),
			thought_signature: None,
		},
		ToolCall {
			id:                "c2".to_string(),
			name:              "mcp__fs__read".to_string(),
			arguments:         json!({}),
			thought_signature: None,
		},
	];
	let mut state = TurnState::new(10);
	let outcome = actor
		.run_tool_batch("t-mcp", "m", &cancel, &tool_calls, false, &mut state)
		.await
		.expect("batch completes");
	assert!(matches!(outcome, BatchOutcome::Continue));
	assert_eq!(*calls.lock().expect("calls"), 0, "non-Prompt MCP batch never executes");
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
	assert_eq!(results.len(), 2, "both slots journaled: {results:?}");
	assert!(results.iter().all(|(_, ok, _)| !ok), "both denied: {results:?}");
	let errors: Vec<String> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolResult { error: Some(error), .. } => Some(error.message.clone()),
			_ => None,
		})
		.collect();
	assert!(
		errors.iter().all(|message| message.contains("prompt mode")),
		"denial names the prompt-mode floor: {errors:?}"
	);
}

#[tokio::test]
async fn untimed_empty_attempt_output_tokens_do_not_inflate_folded_rate() {
	let responses = std::collections::VecDeque::from([
		ModelResponse {
			text:          String::new(),
			tool_calls:    Vec::new(),
			reasoning:     "thinking".to_string(),
			usage:         Some(ModelUsage {
				input_tokens: Some(10),
				output_tokens: Some(200),
				..ModelUsage::default()
			}),
			finish_reason: Some("stop".to_string()),
		},
		ModelResponse {
			text:          "ok".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         Some(ModelUsage {
				input_tokens: Some(20),
				output_tokens: Some(5),
				generation_ms: Some(40),
				..ModelUsage::default()
			}),
			finish_reason: Some("stop".to_string()),
		},
	]);
	let store = Arc::new(MemorySessionLog::default());
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let host = AppHost::new(
		store.clone(),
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
	let events = stored_events(&store, &session_id);
	let assistant = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } if !data.synthetic => Some(data),
			_ => None,
		})
		.expect("assistant row");
	let usage = assistant.usage.as_ref().expect("usage");
	assert_eq!(usage.input_tokens, Some(30), "billed input still folds");
	assert_eq!(usage.output_tokens, Some(5), "untimed 200-token empty attempt stripped");
	assert_eq!(usage.generation_ms, Some(40), "successful timed attempt preserved");
	let rate = usage.output_tokens.expect("output") as f64 * 1000.0
		/ usage.generation_ms.expect("generation") as f64;
	assert_eq!(rate, 125.0, "rate uses only timed output tokens");
	host.shutdown().await;
}

#[tokio::test]
async fn timed_pending_attempt_output_tokens_still_fold() {
	let responses = std::collections::VecDeque::from([
		ModelResponse {
			text:          String::new(),
			tool_calls:    Vec::new(),
			reasoning:     "thinking".to_string(),
			usage:         Some(ModelUsage {
				input_tokens: Some(10),
				output_tokens: Some(3),
				generation_ms: Some(10),
				..ModelUsage::default()
			}),
			finish_reason: Some("stop".to_string()),
		},
		ModelResponse {
			text:          "ok".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         Some(ModelUsage {
				input_tokens: Some(20),
				output_tokens: Some(5),
				generation_ms: Some(40),
				..ModelUsage::default()
			}),
			finish_reason: Some("stop".to_string()),
		},
	]);
	let store = Arc::new(MemorySessionLog::default());
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let host = AppHost::new(
		store.clone(),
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
	let events = stored_events(&store, &session_id);
	let assistant = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } if !data.synthetic => Some(data),
			_ => None,
		})
		.expect("assistant row");
	let usage = assistant.usage.as_ref().expect("usage");
	assert_eq!(usage.output_tokens, Some(8), "timed pending output folds");
	assert_eq!(usage.generation_ms, Some(50), "timed pending generation folds");
	host.shutdown().await;
}

#[tokio::test]
async fn mixed_timed_and_untimed_pending_output_tokens_exclude_only_untimed() {
	let responses = std::collections::VecDeque::from([
		ModelResponse {
			text:          String::new(),
			tool_calls:    Vec::new(),
			reasoning:     "t1".to_string(),
			usage:         Some(ModelUsage {
				input_tokens: Some(10),
				output_tokens: Some(3),
				generation_ms: Some(10),
				..ModelUsage::default()
			}),
			finish_reason: Some("stop".to_string()),
		},
		ModelResponse {
			text:          String::new(),
			tool_calls:    Vec::new(),
			reasoning:     "t2".to_string(),
			usage:         Some(ModelUsage {
				input_tokens: Some(10),
				output_tokens: Some(200),
				..ModelUsage::default()
			}),
			finish_reason: Some("stop".to_string()),
		},
		ModelResponse {
			text:          "ok".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         Some(ModelUsage {
				input_tokens: Some(20),
				output_tokens: Some(5),
				generation_ms: Some(40),
				..ModelUsage::default()
			}),
			finish_reason: Some("stop".to_string()),
		},
	]);
	let store = Arc::new(MemorySessionLog::default());
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let host = AppHost::new(
		store.clone(),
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
	let events = stored_events(&store, &session_id);
	let assistant = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } if !data.synthetic => Some(data),
			_ => None,
		})
		.expect("assistant row");
	let usage = assistant.usage.as_ref().expect("usage");
	assert_eq!(usage.input_tokens, Some(40), "timed and untimed input both fold");
	assert_eq!(
		usage.output_tokens,
		Some(8),
		"untimed 200 excluded; timed 3 + successful 5 preserved"
	);
	assert_eq!(usage.generation_ms, Some(50), "timed generation preserved and summed");
	host.shutdown().await;
}

struct PromptAllowPolicy;

impl Policy for PromptAllowPolicy {
	fn evaluate(&self, _tool: &str, _args: &Value) -> PolicyAction {
		PolicyAction::Allow
	}

	fn mode(&self) -> crate::policy::PermissionMode {
		crate::policy::PermissionMode::Prompt
	}
}

struct CountingApproval {
	prompts: Arc<Mutex<usize>>,
}

#[async_trait::async_trait]
impl ApprovalPort for CountingApproval {
	async fn request(&self, _prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
		*self.prompts.lock().expect("prompts") += 1;
		ApprovalDecision::Allow
	}

	fn respond(&self, _request_id: &str, _decision: ApprovalDecision) -> Result<()> {
		Ok(())
	}

	fn set_foreground(&self, _active: bool) {}
}

#[tokio::test]
async fn shared_parallel_mcp_explicit_allow_override_routes_to_approval() {
	let calls = Arc::new(Mutex::new(0usize));
	let prompts = Arc::new(Mutex::new(0usize));
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = xd_actor(
		Arc::new(PromptAllowPolicy),
		Arc::new(CountingApproval { prompts: Arc::clone(&prompts) }),
	);
	actor.registry = Arc::new(
		(*actor.registry)
			.clone()
			.with_tool(Arc::new(SharedMcpTestTool { calls: Arc::clone(&calls) })),
	);
	actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
	let (_tx, cancel) = watch::channel(false);
	let tool_calls = vec![
		ToolCall {
			id:                "c1".to_string(),
			name:              "mcp__fs__read".to_string(),
			arguments:         json!({}),
			thought_signature: None,
		},
		ToolCall {
			id:                "c2".to_string(),
			name:              "mcp__fs__read".to_string(),
			arguments:         json!({}),
			thought_signature: None,
		},
	];
	let mut state = TurnState::new(10);
	let outcome = actor
		.run_tool_batch("t-mcp-approval", "m", &cancel, &tool_calls, false, &mut state)
		.await
		.expect("batch completes");
	assert!(matches!(outcome, BatchOutcome::Continue));
	assert_eq!(
		*prompts.lock().expect("prompts"),
		2,
		"explicit Allow override for mcp__ must route through approval"
	);
	assert_eq!(*calls.lock().expect("calls"), 0, "no direct Launch execution");
}
