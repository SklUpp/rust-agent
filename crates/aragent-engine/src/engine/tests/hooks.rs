use super::*;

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
		id:                "g0".to_string(),
		name:              "glob".to_string(),
		arguments:         json!({"pattern": "**/*.rs"}),
		thought_signature: None,
	};
	// Tool hooks no longer disable the parallel `Shared` path:
	// the pre-pass in `run_tool_batch` runs mutators/gates there
	// (pinned by `parallel_shared_batch_runs_hooks_and_journals_in_order`).

	let write_call = ToolCall {
		id:                "w1".to_string(),
		name:              "write".to_string(),
		arguments:         json!({"path": "a.txt", "content": "x"}),
		thought_signature: None,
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
		id:                "w-nested".to_string(),
		name:              "write".to_string(),
		arguments:         json!({"path": "xd://write", "content": json!({"path": "inner.txt", "content": "hi"}).to_string()}),
		thought_signature: None,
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
		id:                "g-nested".to_string(),
		name:              "write".to_string(),
		arguments:         json!({"path": "xd://glob", "content": json!({"pattern": "**/*.rs"}).to_string()}),
		thought_signature: None,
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
				id:                "c1".to_string(),
				name:              "read".to_string(),
				arguments:         json!({"path": "a.txt"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c2".to_string(),
				name:              "glob".to_string(),
				arguments:         json!({"pattern": "**/*.rs"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c3".to_string(),
				name:              "read".to_string(),
				arguments:         json!({"path": "b.txt"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c4".to_string(),
				name:              "read".to_string(),
				arguments:         json!({"path": "c.txt"}),
				thought_signature: None,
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
			id:                "c1".to_string(),
			name:              "read".to_string(),
			arguments:         json!({"path": "a.txt"}),
			thought_signature: None,
		},
		ToolCall {
			id:                "c2".to_string(),
			name:              "read".to_string(),
			arguments:         json!({"path": "deny.txt"}),
			thought_signature: None,
		},
		ToolCall {
			id:                "c3".to_string(),
			name:              "read".to_string(),
			arguments:         json!({}),
			thought_signature: None,
		},
		ToolCall {
			id:                "c4".to_string(),
			name:              "read".to_string(),
			arguments:         json!({"path": "ask.txt"}),
			thought_signature: None,
		},
		ToolCall {
			id:                "c5".to_string(),
			name:              "read".to_string(),
			arguments:         json!({"path": "b.txt"}),
			thought_signature: None,
		},
	];
	let mut state = TurnState::new(10);
	let outcome = actor
		.run_tool_batch("t-batch", "m1", &cancel, &calls, false, &mut state)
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
