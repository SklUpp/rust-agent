use super::{harness::*, *};

pub(super) fn batch_a_actor(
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

pub(super) fn xd_actor(policy: Arc<dyn Policy>, approval: Arc<dyn ApprovalPort>) -> SessionActor {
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

pub(super) async fn wait_for_completed(events: &Arc<Mutex<Vec<AgentEvent>>>, count: usize) {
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

pub(super) async fn wait_for_terminal(events: &Arc<Mutex<Vec<AgentEvent>>>, count: usize) {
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

pub(super) fn scripted_response(text: &str, usage: Option<ModelUsage>) -> ModelResponse {
	ModelResponse {
		text: text.to_string(),
		tool_calls: Vec::new(),
		reasoning: String::new(),
		usage,
		finish_reason: Some("stop".to_string()),
	}
}

pub(super) async fn scripted_session(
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

pub(super) async fn scripted_prompt(host: &AppHost, session_id: &str) {
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
}

pub(super) fn test_host(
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

pub(super) fn stored_events(store: &MemorySessionLog, session_id: &str) -> Vec<JournalEvent> {
	let sessions = store.sessions.lock().expect("sessions");
	let (_, events) = sessions.get(session_id).expect("stored session");
	events.lock().expect("events").clone()
}

pub(super) async fn create_and_prompt(host: &AppHost, text: &str, model: &str) -> String {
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

/// Test rows with the linear prev-entry parent chain the fold
/// would have assigned (`parent_seq` = previous row's seq).
pub(super) fn history_entries(messages: Vec<Message>, seqs: &[u64]) -> Vec<HistoryEntry> {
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

pub(super) fn test_actor(files: &[(&str, &str)]) -> SessionActor {
	test_actor_with_external(files, Vec::new())
}

pub(super) fn test_actor_with_external(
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

pub(super) fn text_responses(texts: &[&str]) -> std::collections::VecDeque<ModelResponse> {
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

pub(super) fn resolver_host(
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

pub(super) async fn header_workspace(host: &AppHost, params: Value) -> String {
	let created = host
		.execute("session.create", params)
		.await
		.expect("create");
	created["session"]["header"]["workspace"]
		.as_str()
		.expect("workspace")
		.to_string()
}

pub(super) async fn session_status(host: &AppHost, session_id: &str) -> Value {
	host
		.execute("session.status", json!({"session_id": session_id}))
		.await
		.expect("status")
}
