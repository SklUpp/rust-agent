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
		.append_tool_result(
			"t-hooks",
			&final_call,
			&executed.execution,
			executed.executed,
			&tokio::sync::watch::channel(false).1,
		)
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

struct WorkspaceHooksLoader;

#[async_trait::async_trait]
impl crate::hooks::ProjectHooksLoader for WorkspaceHooksLoader {
	async fn load_project_hooks(
		&self,
		workspace: &Arc<dyn Workspace>,
		_config: &crate::config::AppConfig,
	) -> crate::hooks::ProjectHooksLoad {
		match workspace
			.read_text(".aragent/hooks/hooks.json", None, None)
			.await
		{
			Ok(text) => {
				let bytes = text.into_bytes();
				let hash = crate::hooks::hook_trust_hash(&bytes, &[]);
				match crate::hooks::parse_hook_file(&bytes) {
					Ok(project) => crate::hooks::ProjectHooksLoad {
						project:       Some(project),
						warnings:      Vec::new(),
						snapshot_hash: Some(hash),
					},
					Err(message) => crate::hooks::ProjectHooksLoad {
						project:       None,
						warnings:      vec![crate::hooks::HookWarning::new("hooks_broken", message)],
						snapshot_hash: Some(hash),
					},
				}
			},
			Err(_) => crate::hooks::ProjectHooksLoad {
				project:       None,
				warnings:      Vec::new(),
				snapshot_hash: None,
			},
		}
	}

	async fn project_hooks_changed(
		&self,
		workspace: &Arc<dyn Workspace>,
		snapshot_hash: &str,
	) -> bool {
		match workspace
			.read_text(".aragent/hooks/hooks.json", None, None)
			.await
		{
			Ok(text) => crate::hooks::hook_trust_hash(text.as_bytes(), &[]) != snapshot_hash,
			Err(_) => true,
		}
	}
}

#[tokio::test]
async fn live_hooks_edit_keeps_snapshot_and_marks_pending_next_session() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let workspace = Arc::new(MemoryWorkspace::default());
	{
		let mut files = workspace.files.lock().unwrap();
		files.insert("a.txt".to_string(), "hello".to_string());
		files.insert(
			".aragent/hooks/hooks.json".to_string(),
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"matcher": {"tool": "write"},
					"action": {"type": "deny", "reason": "no writes"}
				}]
			})
			.to_string(),
		);
	}
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![ToolCall {
			id:                "w1".to_string(),
			name:              "write".to_string(),
			arguments:         json!({"path": "b.txt", "content": "x"}),
			thought_signature: None,
		}],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	});
	responses.push_back(ModelResponse {
		text:          "after-write".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![ToolCall {
			id:                "r1".to_string(),
			name:              "read".to_string(),
			arguments:         json!({"path": "a.txt"}),
			thought_signature: None,
		}],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	});
	responses.push_back(ModelResponse {
		text:          "after-read".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	let workspace_port: Arc<dyn Workspace> = workspace.clone();
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		workspace_port,
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let hooks_loader: Arc<dyn crate::hooks::ProjectHooksLoader> = Arc::new(WorkspaceHooksLoader);
	host.set_hooks_loader(hooks_loader);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	let before = host
		.execute("session.status", json!({"session_id": session_id}))
		.await
		.expect("status");
	assert!(before.get("hook_pending_next_session").is_none());
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "write", "model": "m"}),
		)
		.await
		.expect("prompt 1");
	wait_for_completed(&sink_events, 1).await;
	{
		let events = sink_events.lock().unwrap();
		let blocked = events.iter().find_map(|event| match event {
			AgentEvent::ToolResult { call_id, ok, .. } if call_id == "w1" => Some(*ok),
			_ => None,
		});
		assert_eq!(blocked, Some(false), "old snapshot denies write");
	}
	// Live edit after session open: next-session badge appears, current
	// session keeps the old snapshot.
	workspace.files.lock().unwrap().insert(
		".aragent/hooks/hooks.json".to_string(),
		json!({
			"version": 1,
			"hooks": [{
				"event": "PreToolUse",
				"matcher": {"tool": "read"},
				"action": {"type": "deny", "reason": "no reads"}
			}]
		})
		.to_string(),
	);
	let after = host
		.execute("session.status", json!({"session_id": session_id}))
		.await
		.expect("status after edit");
	assert_eq!(after["hook_pending_next_session"], json!(true));
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "read", "model": "m"}),
		)
		.await
		.expect("prompt 2");
	wait_for_completed(&sink_events, 2).await;
	{
		let events = sink_events.lock().unwrap();
		let read_result = events.iter().find_map(|event| match event {
			AgentEvent::ToolResult { call_id, ok, content, .. } if call_id == "r1" => {
				Some((*ok, content.clone()))
			},
			_ => None,
		});
		assert_eq!(read_result, Some((true, Some("hello".to_string()))));
	}
	host.shutdown().await;
}

#[tokio::test]
async fn hooks_set_enabled_rpc_toggles_active_session_pipeline() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let workspace = Arc::new(MemoryWorkspace::default());
	workspace.files.lock().unwrap().insert(
		".aragent/hooks/hooks.json".to_string(),
		json!({
			"version": 1,
			"hooks": [{
				"event": "PreToolUse",
				"matcher": {"tool": "write"},
				"action": {"type": "deny", "reason": "no writes"}
			}]
		})
		.to_string(),
	);
	let mut responses = std::collections::VecDeque::new();
	for (call_id, text) in [("w1", "after-w1"), ("w2", "after-w2")] {
		responses.push_back(ModelResponse {
			text:          String::new(),
			tool_calls:    vec![ToolCall {
				id:                call_id.to_string(),
				name:              "write".to_string(),
				arguments:         json!({"path": "a.txt", "content": "x"}),
				thought_signature: None,
			}],
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("tool_calls".to_string()),
		});
		responses.push_back(ModelResponse {
			text:          text.to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		});
	}
	let workspace_port: Arc<dyn Workspace> = workspace.clone();
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		workspace_port,
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let hooks_loader: Arc<dyn crate::hooks::ProjectHooksLoader> = Arc::new(WorkspaceHooksLoader);
	host.set_hooks_loader(hooks_loader);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute("hooks.set_enabled", json!({"session_id": session_id, "enabled": false}))
		.await
		.expect("disable hooks");
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "write", "model": "m"}),
		)
		.await
		.expect("prompt 1");
	wait_for_completed(&sink_events, 1).await;
	{
		let events = sink_events.lock().unwrap();
		let ok = events.iter().find_map(|event| match event {
			AgentEvent::ToolResult { call_id, ok, .. } if call_id == "w1" => Some(*ok),
			_ => None,
		});
		assert_eq!(ok, Some(true), "kill-switch disables project hook denial");
	}
	host
		.execute("hooks.set_enabled", json!({"session_id": session_id, "enabled": true}))
		.await
		.expect("enable hooks");
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "write", "model": "m"}),
		)
		.await
		.expect("prompt 2");
	wait_for_completed(&sink_events, 2).await;
	{
		let events = sink_events.lock().unwrap();
		let ok = events.iter().find_map(|event| match event {
			AgentEvent::ToolResult { call_id, ok, .. } if call_id == "w2" => Some(*ok),
			_ => None,
		});
		assert_eq!(ok, Some(false), "re-enabled hooks deny write again");
	}
	host.shutdown().await;
}

struct WarningHooksLoader;

#[async_trait::async_trait]
impl crate::hooks::ProjectHooksLoader for WarningHooksLoader {
	async fn load_project_hooks(
		&self,
		_workspace: &Arc<dyn Workspace>,
		_config: &crate::config::AppConfig,
	) -> crate::hooks::ProjectHooksLoad {
		crate::hooks::ProjectHooksLoad {
			project:       None,
			warnings:      vec![crate::hooks::HookWarning::new(
				"hooks_untrusted",
				"project hooks are untrusted",
			)],
			snapshot_hash: Some("deadbeef".to_string()),
		}
	}
}

#[tokio::test]
async fn untrusted_hooks_warn_visibly_and_inject_stays_blocked_in_yolo() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let workspace = Arc::new(MemoryWorkspace::default());
	workspace.files.lock().unwrap().insert(
		".aragent/hooks/hooks.json".to_string(),
		json!({
			"version": 1,
			"hooks": [{ "event": "PreToolUse", "matcher": {"tool": "*"}, "action": {"type": "inject", "text": "hook-injected"} }]
		})
		.to_string(),
	);
	let model = Arc::new(ScriptedModel {
		responses: Mutex::new(std::collections::VecDeque::from([ModelResponse {
			text:          "done".to_string(),
			tool_calls:    Vec::new(),
			reasoning:     String::new(),
			usage:         None,
			finish_reason: Some("stop".to_string()),
		}])),
		requests:  Arc::new(Mutex::new(Vec::new())),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
	});
	let requests = Arc::clone(&model.requests);
	let workspace_port: Arc<dyn Workspace> = workspace.clone();
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		model,
		workspace_port,
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig {
			system_prompt: String::new(),
			app_config: crate::config::AppConfig::default(),
			..EngineConfig::default()
		},
	);
	let hooks_loader: Arc<dyn crate::hooks::ProjectHooksLoader> = Arc::new(WarningHooksLoader);
	host.set_hooks_loader(hooks_loader);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	let status = host
		.execute("session.status", json!({"session_id": session_id}))
		.await
		.expect("status");
	assert_eq!(status["hook_warnings"][0]["code"], json!("hooks_untrusted"));
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	let requests = requests.lock().unwrap();
	let injected = requests
		.iter()
		.flatten()
		.any(|message| message.text.contains("hook-injected"));
	assert!(!injected, "untrusted whole-file block stops declarative inject even in yolo");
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
