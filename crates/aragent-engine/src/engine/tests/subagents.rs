use serde_json::json;

use super::{builders::*, harness::*, *};

fn subagent_tool_response(id: &str, name: &str, arguments: Value) -> ModelResponse {
	ModelResponse {
		text:          String::new(),
		tool_calls:    vec![ToolCall {
			id: id.to_string(),
			name: name.to_string(),
			arguments,
			thought_signature: None,
		}],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	}
}

fn subagent_step(response: ModelResponse) -> ScriptStep {
	ScriptStep::Deltas { deltas: Vec::new(), response }
}

fn subagent_config_with_policy(
	max_concurrent_subagents: usize,
	subagent_semaphore_policy: SubagentSemaphorePolicy,
) -> EngineConfig {
	EngineConfig {
		system_prompt: String::new(),
		fast_model: Some("child-m".to_string()),
		subagents: crate::SubagentConfig {
			max_concurrent: max_concurrent_subagents,
			semaphore_policy: subagent_semaphore_policy,
			..crate::SubagentConfig::default()
		},
		..EngineConfig::default()
	}
}

fn subagent_config(max_concurrent_subagents: usize) -> EngineConfig {
	subagent_config_with_policy(max_concurrent_subagents, SubagentSemaphorePolicy::Reject)
}

fn subagent_host(
	store: Arc<MemorySessionLog>,
	sink_events: Arc<Mutex<Vec<AgentEvent>>>,
	script: Vec<ScriptStep>,
	config: EngineConfig,
) -> (Arc<AppHost>, Arc<Mutex<Vec<RecordedRequest>>>) {
	subagent_host_with_shell(Arc::new(MemoryShell), store, sink_events, script, config)
}

fn subagent_host_with_shell(
	shell: Arc<dyn Shell>,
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
		shell,
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: sink_events }),
		config,
	);
	(host, recorded)
}

struct StallShell;

#[async_trait::async_trait]
impl Shell for StallShell {
	async fn exec(
		&self,
		_command: &str,
		_timeout: Option<Duration>,
		mut cancel: CancelSignal,
	) -> Result<crate::ports::ShellOutput> {
		crate::ports::wait_cancelled(&mut cancel).await;
		Err(ApiError::cancelled())
	}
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

fn listed_session_ids(value: &Value) -> Vec<String> {
	value["sessions"]
		.as_array()
		.expect("sessions array")
		.iter()
		.filter_map(|summary| summary["id"].as_str().map(str::to_string))
		.collect()
}

#[tokio::test]
async fn app_host_task_completed_spawn_persists_child_journal_in_shared_store() {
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
	assert_eq!(created.len(), 1, "child journal persisted in shared store: {created:?}");
	assert!(deleted.is_empty(), "child cleanup leaves journal for drill-in: {deleted:?}");
	let child_id = created[0].clone();
	assert_eq!(
		result
			.details
			.as_ref()
			.and_then(|details| details.get("child_session_id"))
			.and_then(Value::as_str),
		Some(child_id.as_str()),
		"task details carry child_session_id: {:?}",
		result.details
	);
	{
		let sessions = store.sessions.lock().expect("sessions");
		let (header, _) = sessions.get(&child_id).expect("child stored");
		assert_eq!(header.parent_session_id.as_deref(), Some(session_id.as_str()));
	}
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
async fn persisted_child_opens_by_id_and_cascades_with_parent_delete() {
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
	let (host, _recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let (created, _) = subagent_lifecycle(&store);
	assert_eq!(created.len(), 1, "child persisted: {created:?}");
	let child_id = created[0].clone();

	// Drill-in: the child opens by id and names its parent.
	let opened = host
		.execute("session.open", json!({"session_id": child_id}))
		.await
		.expect("child opens by id");
	assert_eq!(opened["session"]["header"]["session_id"], json!(child_id));
	assert_eq!(opened["session"]["header"]["parent_session_id"], json!(session_id));

	// Cascade: deleting the parent deletes the child too.
	host
		.execute("session.delete", json!({"session_id": session_id}))
		.await
		.expect("parent delete");
	let sessions = store.sessions.lock().expect("sessions");
	assert!(!sessions.contains_key(&child_id), "child cascaded with parent");
	assert!(!sessions.contains_key(&session_id), "parent deleted");
	drop(sessions);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_parent_cancel_cancels_child_and_persists_journal() {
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
	let listed = host.execute("session.list", json!({})).await.expect("list");
	assert_eq!(listed_session_ids(&listed), vec![session_id.clone()]);
	assert_eq!(
		store.sessions.lock().expect("sessions").len(),
		2,
		"child journal persisted in the shared store while running"
	);
	let (created, deleted) = subagent_lifecycle(&store);
	assert_eq!(created.len(), 1, "child entered shared store: {created:?}");
	assert!(deleted.is_empty(), "no delete while the child is running: {deleted:?}");
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	wait_for_terminal(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let result = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.expect("task result journaled on cancel");
	assert!(!result.ok, "no partial text stays an error result: {result:?}");
	assert_eq!(result.error.as_ref().map(|error| error.code.clone()), Some(ErrorCode::Cancelled));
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
	assert_eq!(created.len(), 1, "child session persisted in shared store: {created:?}");
	assert!(deleted.is_empty(), "child cleanup stays out of shared store: {deleted:?}");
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
	let resolver: Arc<dyn crate::ports::WorkspaceResolver> = fake_resolver();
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
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 4, "parent, child taskcall, child read step, parent final");
	assert!(
		recorded_contains(&recorded, "marker:/ws/b"),
		"child read parent workspace B rather than host default: {recorded:?}"
	);
	drop(recorded);
	let (created_ids, deleted) = subagent_lifecycle(&store);
	assert_eq!(created_ids.len(), 1, "child session persisted in shared store: {created_ids:?}");
	assert!(deleted.is_empty(), "child cleanup stays out of shared store");
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_child_usage_excluded_from_parent_turn_summary() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let child_usage = ModelUsage {
		input_tokens: Some(11),
		output_tokens: Some(33),
		cache_read_tokens: Some(22),
		..ModelUsage::default()
	};
	let parent_usage = ModelUsage {
		input_tokens: Some(7),
		output_tokens: Some(5),
		cache_read_tokens: Some(3),
		..ModelUsage::default()
	};
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "gather facts"}),
		)),
		subagent_step(scripted_response("child report", Some(child_usage))),
		subagent_step(scripted_response("parent done", Some(parent_usage))),
	];
	let (host, _recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let summary = events
		.iter()
		.rev()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => data.summary.clone(),
			_ => None,
		})
		.expect("finished turn summary");
	let usage = summary.usage.expect("parent turn summary usage");
	assert_eq!(
		usage.input_tokens,
		Some(7),
		"parent turn summary excludes child input tokens: {usage:?}"
	);
	assert_eq!(
		usage.cache_read_tokens,
		Some(3),
		"parent turn summary excludes child cache_read: {usage:?}"
	);
	assert_eq!(
		usage.output_tokens,
		Some(5),
		"parent turn summary excludes child output tokens: {usage:?}"
	);
	assert_eq!(
		summary.model.as_deref(),
		Some("m"),
		"synthetic child-usage row must not overwrite TurnSummary.model with the child model"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_reviewer_inherits_parent_turn_model() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "reviewer", "prompt": "review facts"}),
		)),
		subagent_step(text_response("review report")),
		subagent_step(text_response("parent done")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let _session_id = create_and_prompt(&host, "go", "parent-m").await;
	wait_for_completed(&sink_events, 1).await;
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 3, "parent toolcall, child turn, parent final");
	assert_eq!(recorded[0].model, "parent-m");
	assert_eq!(
		recorded[1].model, recorded[0].model,
		"reviewer inherits the parent turn's model instead of fast_model"
	);
	assert_ne!(recorded[1].model, "child-m");
	drop(recorded);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_child_usage_excluded_from_context_usage_fold() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let child_usage = ModelUsage {
		input_tokens: Some(11),
		output_tokens: Some(33),
		cache_read_tokens: Some(22),
		..ModelUsage::default()
	};
	let parent_usage = ModelUsage {
		input_tokens: Some(7),
		output_tokens: Some(5),
		cache_read_tokens: Some(3),
		..ModelUsage::default()
	};
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "gather facts"}),
		)),
		subagent_step(scripted_response("child report", Some(child_usage))),
		subagent_step(scripted_response("parent done", Some(parent_usage))),
	];
	let (host, _recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let fold = crate::ports::fold_open_session(&events, None);
	let (last_usage, last_model, _) = fold.last_usage.expect("parent usage folded");
	assert_eq!(last_model.as_deref(), Some("m"));
	assert_eq!(
		last_usage.input_tokens,
		Some(7),
		"synthetic child usage must not become last_usage: {last_usage:?}"
	);
	assert_eq!(last_usage.output_tokens, Some(5));
	assert_eq!(last_usage.cache_read_tokens, Some(3));
	let context = ContextUsage::from_usage(&last_usage, None);
	assert_eq!(context.used_tokens, 10, "context usage excludes child usage: {context:?}");
	let summary = events
		.iter()
		.rev()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => data.summary.clone(),
			_ => None,
		})
		.expect("finished turn summary");
	let usage = summary.usage.expect("parent turn summary usage");
	assert_eq!(usage.input_tokens, Some(7), "parent turn summary excludes child synthetic usage");
	assert_eq!(usage.output_tokens, Some(5));
	assert_eq!(usage.cache_read_tokens, Some(3));
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_child_usage_preserved_when_parent_batch_cancelled() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let child_usage = ModelUsage {
		input_tokens: Some(11),
		output_tokens: Some(33),
		cache_read_tokens: Some(22),
		..ModelUsage::default()
	};
	let parent_calls = ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:                "c1".to_string(),
				name:              "task".to_string(),
				arguments:         json!({"agent_type": "explorer", "prompt": "gather facts"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c2".to_string(),
				name:              "bash".to_string(),
				arguments:         json!({"command": "sleep 99"}),
				thought_signature: None,
			},
		],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	};
	let script = vec![
		subagent_step(parent_calls),
		subagent_step(scripted_response("child report", Some(child_usage))),
	];
	let (host, _recorded) = subagent_host_with_shell(
		Arc::new(StallShell),
		Arc::clone(&store),
		Arc::clone(&sink_events),
		script,
		subagent_config(4),
	);
	let session_id = create_and_prompt(&host, "go", "m").await;
	let mut bash_started = false;
	for _ in 0..600 {
		if sink_events
			.lock()
			.expect("events")
			.iter()
			.any(|event| matches!(event, AgentEvent::ToolStarted { call_id, .. } if call_id == "c2"))
		{
			bash_started = true;
			break;
		}
		tokio::time::sleep(Duration::from_millis(5)).await;
	}
	assert!(bash_started, "second tool call must start after the task result");
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	wait_for_terminal(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let synthetic: Vec<&ModelUsage> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } if data.synthetic => data.usage.as_ref(),
			_ => None,
		})
		.collect();
	assert_eq!(synthetic.len(), 1, "one synthetic child-usage row: {events:?}");
	assert_eq!(synthetic[0].input_tokens, Some(11));
	assert_eq!(synthetic[0].output_tokens, Some(33));
	let synthetic_model = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } if data.synthetic => data.model.as_deref(),
			_ => None,
		})
		.expect("synthetic row model");
	assert_eq!(synthetic_model, "m", "synthetic row carries the parent turn model");
	let fold = crate::ports::fold_open_session(&events, None);
	let summary = fold.turns.last().expect("cancelled turn summary");
	let summary_usage = summary.usage.as_ref();
	assert_eq!(
		summary_usage.and_then(|u| u.input_tokens),
		None,
		"cancelled parent turn summary excludes synthetic child input: {:?}",
		summary.usage
	);
	assert_eq!(
		summary_usage.and_then(|u| u.output_tokens),
		None,
		"cancelled parent turn summary excludes synthetic child output: {:?}",
		summary.usage
	);
	assert_eq!(
		summary_usage.and_then(|u| u.cache_read_tokens),
		None,
		"cancelled parent turn summary excludes synthetic child cache read: {:?}",
		summary.usage
	);
	assert_eq!(summary.model.as_deref(), Some("m"));
	assert_eq!(
		fold.stats.tokens_in,
		Some(11),
		"child usage still counted in session stats after cancel"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_nested_child_usage_reaches_parent_outcome() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let grandchild_usage = ModelUsage {
		input_tokens: Some(11),
		output_tokens: Some(33),
		cache_read_tokens: Some(22),
		..ModelUsage::default()
	};
	let child_usage = ModelUsage {
		input_tokens: Some(5),
		output_tokens: Some(7),
		cache_read_tokens: Some(2),
		..ModelUsage::default()
	};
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
		subagent_step(scripted_response("grandchild report", Some(grandchild_usage))),
		subagent_step(scripted_response("child report", Some(child_usage))),
		subagent_step(text_response("parent done")),
	];
	let (host, _recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let _session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let events = stored_events(&store, &_session_id);
	let synthetic: Vec<&ModelUsage> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } if data.synthetic => data.usage.as_ref(),
			_ => None,
		})
		.collect();
	assert_eq!(synthetic.len(), 1, "one synthetic child-usage row on the root turn: {events:?}");
	let usage = synthetic[0];
	assert_eq!(
		usage.input_tokens,
		Some(16),
		"child outcome includes grandchild journal usage: {usage:?}"
	);
	assert_eq!(usage.output_tokens, Some(40));
	assert_eq!(usage.cache_read_tokens, Some(24));
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_queue_policy_waits_for_cap_and_runs_both() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let parent_calls = ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:                "c1".to_string(),
				name:              "task".to_string(),
				arguments:         json!({"agent_type": "explorer", "prompt": "first"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c2".to_string(),
				name:              "task".to_string(),
				arguments:         json!({"agent_type": "explorer", "prompt": "second"}),
				thought_signature: None,
			},
		],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	};
	let script = vec![
		subagent_step(parent_calls),
		subagent_step(text_response("child one")),
		subagent_step(text_response("child two")),
		subagent_step(text_response("parent done")),
	];
	let config = subagent_config_with_policy(1, SubagentSemaphorePolicy::Queue);
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, config);
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let results: Vec<&ToolResultData> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.collect();
	assert_eq!(results.len(), 2, "both task calls produced results");
	assert!(results.iter().all(|result| result.ok), "queued spawns succeeded: {results:?}");
	let contents: Vec<&str> = results
		.iter()
		.filter_map(|result| result.content.as_deref())
		.collect();
	assert!(contents.contains(&"child one"), "first child ran: {contents:?}");
	assert!(contents.contains(&"child two"), "queued child ran after release: {contents:?}");
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 4, "parent toolcall, two serialized child turns, parent final");
	drop(recorded);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_parent_cancel_salvages_partial_child_deltas() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "stall"}),
		)),
		ScriptStep::DeltasThenStall {
			deltas: vec![ModelDelta::Text("partial findings".to_string())],
		},
		subagent_step(text_response("canceled")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_model_requests(&recorded, 2).await;
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	wait_for_terminal(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let result = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.expect("task result journaled on cancel");
	assert!(result.ok, "salvage envelope is an ok result: {result:?}");
	assert_eq!(result.content.as_deref(), Some("[subagent incomplete: cancelled] partial findings"));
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

struct ChildReadRewrite;

impl MutatorHook for ChildReadRewrite {
	fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
		if call.tool == "read" {
			if let Some(object) = call.arguments.as_object_mut() {
				object.insert("path".to_string(), json!("b.txt"));
			}
		}
	}
}

struct ChildReadObserver {
	log: Arc<Mutex<Vec<String>>>,
}

impl ObserverHook for ChildReadObserver {
	fn on_tool_result(&self, event: &ToolResultEvent<'_>) {
		if event.tool == "read" {
			let path = event
				.arguments
				.get("path")
				.and_then(Value::as_str)
				.unwrap_or("?");
			self.log.lock().expect("hook log").push(path.to_string());
		}
	}
}

#[tokio::test]
async fn app_host_task_child_sees_hooks_set_after_session_open() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "read facts"}),
		)),
		subagent_step(subagent_tool_response("c2", "read", json!({"path": "a.txt"}))),
		subagent_step(text_response("child report")),
		subagent_step(text_response("parent done")),
	];
	let (host, _recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	// Opening the session builds the host's subagent spawner before any
	// hooks are installed; set_hooks afterwards must still reach children.
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	let log = Arc::new(Mutex::new(Vec::new()));
	let mut pipeline = HookPipeline::new();
	pipeline.add_mutator(Arc::new(ChildReadRewrite));
	pipeline.add_observer(Arc::new(ChildReadObserver { log: Arc::clone(&log) }));
	host.set_hooks(Arc::new(pipeline));
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "go", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(
		*log.lock().expect("hook log"),
		vec!["b.txt".to_string()],
		"child tool call must see hooks installed after the session opened"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_explorer_role_limit_reminds_ephemerally_in_request_tail() {
	const EXPLORER_SOFT: usize = 25;
	const EXPLORER_HARD: usize = 38;
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let mut script = vec![subagent_step(subagent_tool_response(
		"c1",
		"task",
		json!({"agent_type": "explorer", "prompt": "work"}),
	))];
	for step in 1..=EXPLORER_HARD {
		script.push(subagent_step(subagent_tool_response(
			&format!("r{step}"),
			"read",
			json!({"path": format!("file{step}.txt")}),
		)));
	}
	script.push(subagent_step(text_response("parent done")));
	let mut config = subagent_config(4);
	config.max_steps = 50;
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, config);
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let result = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.expect("task result journaled");
	assert!(!result.ok, "child stops at explorer role limit: {result:?}");
	let recorded = recorded.lock().expect("recorded");
	let child: Vec<&RecordedRequest> = recorded
		.iter()
		.filter(|request| request.model == "child-m")
		.collect();
	assert_eq!(child.len(), EXPLORER_HARD, "explorer hard cap bounds child steps");
	let marker = "<system-reminder>";
	for (index, request) in child.iter().enumerate() {
		let step = index + 1;
		assert!(
			request
				.system_messages
				.iter()
				.all(|message| !message.text.contains(marker)),
			"step {step}: reminder must stay out of system_messages"
		);
		let tail = request.messages.last().expect("request has messages");
		let expect_reminder = step > EXPLORER_SOFT;
		assert_eq!(
			tail.role == MessageRole::User && tail.text.contains(marker),
			expect_reminder,
			"step {step}: reminder tail presence"
		);
		let history = &request.messages[..request.messages.len().saturating_sub(1)];
		assert!(
			history.iter().all(|message| !message.text.contains(marker)),
			"step {step}: reminder must not enter journaled history"
		);
	}
	let first_tools = &child[0].tool_names;
	assert!(
		child
			.iter()
			.all(|request| &request.tool_names == first_tools),
		"reminder must not alter the child tool roster"
	);
	for request in recorded.iter().filter(|request| request.model != "child-m") {
		assert!(
			request
				.messages
				.iter()
				.chain(&request.system_messages)
				.all(|message| !message.text.contains(marker)),
			"parent request must not carry the child reminder"
		);
	}
	drop(recorded);
	assert!(
		events.iter().all(|event| !serde_json::to_string(event)
			.expect("serialize")
			.contains(marker)),
		"reminder is never journaled"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_parent_max_steps_caps_child_role_limit() {
	const PARENT_CAP: usize = 4;
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let mut script = vec![subagent_step(subagent_tool_response(
		"c1",
		"task",
		json!({"agent_type": "explorer", "prompt": "work"}),
	))];
	for step in 1..=PARENT_CAP {
		script.push(subagent_step(subagent_tool_response(
			&format!("r{step}"),
			"read",
			json!({"path": format!("file{step}.txt")}),
		)));
	}
	script.push(subagent_step(text_response("parent done")));
	let mut config = subagent_config(4);
	config.max_steps = PARENT_CAP;
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, config);
	let _session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let recorded = recorded.lock().expect("recorded");
	let child: Vec<&RecordedRequest> = recorded
		.iter()
		.filter(|request| request.model == "child-m")
		.collect();
	assert_eq!(child.len(), PARENT_CAP, "parent max_steps caps the higher explorer role limit");
	// Parent cap squeezes soft == hard == PARENT_CAP, so the wrap-up
	// window (completed steps >= soft_cap at request preparation)
	// never opens before the hard stop.
	let marker = "<system-reminder>";
	for request in &child {
		assert!(
			request
				.messages
				.iter()
				.all(|message| !message.text.contains(marker)),
			"parent-capped child never reaches its soft cap before the hard stop"
		);
	}
	for request in recorded.iter().filter(|request| request.model != "child-m") {
		assert!(
			request
				.messages
				.iter()
				.chain(&request.system_messages)
				.all(|message| !message.text.contains(marker)),
			"root session is not reminded"
		);
	}
	drop(recorded);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_soft_budget_warns_at_soft_then_hard_stops() {
	// Nested explorer override soft=2 with the common 1.5x multiplier:
	// hard cap = 3 under the default parent budget. The child loops on
	// `read`; the wrap-up reminder must appear from the request
	// prepared after 2 completed steps, and the hard stop must end the
	// child at exactly 3 requests with a salvage result to the parent.
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let mut script = vec![subagent_step(subagent_tool_response(
		"c1",
		"task",
		json!({"agent_type": "explorer", "prompt": "work"}),
	))];
	for step in 1..=6 {
		script.push(subagent_step(subagent_tool_response(
			&format!("r{step}"),
			"read",
			json!({"path": format!("file{step}.txt")}),
		)));
	}
	script.push(subagent_step(text_response("parent done")));
	let mut config = subagent_config(4);
	config.subagents.roles.explorer.soft_steps = Some(2);
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, config);
	let _session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let recorded = recorded.lock().expect("recorded");
	let child: Vec<&RecordedRequest> = recorded
		.iter()
		.filter(|request| request.model == "child-m")
		.collect();
	assert_eq!(child.len(), 3, "hard cap stops the child at ceil(2 * 1.5) requests");
	let marker = "<system-reminder>";
	for (index, request) in child.iter().enumerate() {
		let tail = request.messages.last().expect("request has messages");
		assert_eq!(
			tail.role == MessageRole::User && tail.text.contains(marker),
			index == 2,
			"request {}: wrap-up reminder only from the soft cap on",
			index + 1
		);
	}
	drop(recorded);
	host.shutdown().await;
}

#[test]
fn subagent_progress_line_uses_short_id_on_char_boundary_with_name_fallback() {
	let full = "s-sub-0123abcd-4567-89ab-cdef-0123456789ab";
	let line = crate::app_host::subagent_progress_line(full, "read", "read src/main.rs");
	assert_eq!(line, "[0123abcd] read src/main.rs\n");
	let fallback = crate::app_host::subagent_progress_line(full, "read", "  ");
	assert_eq!(fallback, "[0123abcd] read\n");
	let long = "é".repeat(100);
	let truncated = crate::app_host::subagent_progress_line(full, "read", &long);
	let body = truncated
		.strip_prefix("[0123abcd] ")
		.and_then(|rest| rest.strip_suffix('\n'))
		.expect("progress line framing");
	assert_eq!(body.len(), 120, "summary capped at ~120 bytes on a char boundary");
	assert!(body.chars().all(|ch| ch == 'é'));
	assert_eq!(
		crate::app_host::subagent_progress_line("s-sub-1", "read", "read x"),
		"[1] read x\n",
		"short suffix is kept whole"
	);
	assert_eq!(
		crate::app_host::subagent_progress_line("plain", "read", "read x"),
		"[plain] read x\n",
		"non-subagent ids pass through"
	);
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

#[tokio::test]
async fn reviewer_inherits_parent_thinking_level_at_same_model() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "reviewer", "prompt": "review the change"}),
		)),
		subagent_step(text_response("review done")),
		subagent_step(text_response("parent done")),
	];
	let config = subagent_config(4);
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, config);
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
			json!({
				"session_id": session_id,
				"prompt_id": "p1",
				"text": "go",
				"model": "m",
				"thinking_level": "high"
			}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 3, "parent task, child review, parent finish");
	assert!(
		recorded
			.iter()
			.all(|request| request.thinking_level.as_deref() == Some("high")),
		"reviewer at the parent's model inherits thinking_level: {:?}",
		recorded
			.iter()
			.map(|request| (&request.model, &request.thinking_level))
			.collect::<Vec<_>>()
	);
	drop(recorded);
	host.shutdown().await;
}
