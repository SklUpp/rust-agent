//! Behavioral durability tests for the live loop boundary.
//!
//! These use a scripted provider, a counting tool, and a real SQLite store on
//! disk. They assert ordering and recovery behavior, not source text.

use std::{
	collections::VecDeque,
	path::PathBuf,
	sync::{
		Arc, Mutex,
		atomic::{AtomicUsize, Ordering},
	},
};

use async_trait::async_trait;
use pi_agent::{
	AgentConfig, AgentError, AgentLoop, AgentState, ChunkStream, DurableBoundary, DurableError,
	Message, ModelProvider, ProviderError, Tool, ToolCall, ToolChoice, ToolRegistry, ToolResult,
};
use serde_json::json;

use omp_cli::{
	durable_session::DurableSession,
	output,
	session::{
		CURRENT_SESSION_VERSION, MessageContent, MessageEntry, SessionHeader, SessionMessage,
		SessionOptions, SessionStore,
	},
};

struct CountingTool {
	runs: Arc<AtomicUsize>,
}

#[async_trait]
impl Tool for CountingTool {
	fn name(&self) -> &str {
		"effect"
	}

	fn description(&self) -> &str {
		"counts one effect"
	}

	fn schema(&self) -> serde_json::Value {
		json!({"type": "object", "properties": {}})
	}

	async fn execute(
		&self,
		_arguments: &serde_json::Value,
		_ctx: &pi_agent::AgentContext,
	) -> Result<ToolResult, pi_agent::ToolError> {
		self.runs.fetch_add(1, Ordering::SeqCst);
		Ok(ToolResult {
			tool_call_id: String::new(),
			content: "effect ran".to_string(),
			is_error: false,
			terminate: false,
			details: None,
		})
	}
}

struct ScriptedProvider {
	script: Mutex<VecDeque<Message>>,
	calls: AtomicUsize,
	/// Set on the second request: number of unresolved executions observed.
	unresolved_on_second: Mutex<Option<usize>>,
	session: Arc<DurableSession>,
}

#[async_trait]
impl ModelProvider for ScriptedProvider {
	async fn complete(
		&self,
		_messages: &[Message],
		_tools: &[serde_json::Value],
		_tool_choice: &ToolChoice,
	) -> Result<Message, ProviderError> {
		let call = self.calls.fetch_add(1, Ordering::SeqCst);
		if call == 1 {
			let unresolved = self
				.session
				.unresolved_intents()
				.map_err(|error| ProviderError::Protocol(error.to_string()))?;
			*self.unresolved_on_second.lock().unwrap() = Some(unresolved.len());
		}
		self
			.script
			.lock()
			.unwrap()
			.pop_front()
			.ok_or_else(|| ProviderError::Protocol("script exhausted".to_string()))
	}

	async fn stream(
		&self,
		_messages: &[Message],
		_tools: &[serde_json::Value],
		_tool_choice: &ToolChoice,
	) -> Result<ChunkStream, ProviderError> {
		Err(ProviderError::Protocol("scripted provider has no stream".to_string()))
	}
}

/// Delegates message/outcome writes to the real store but fails the intent
/// write, simulating a save failure before the effect.
#[derive(Debug)]
struct FailBegin(Arc<DurableSession>);

#[async_trait]
impl DurableBoundary for FailBegin {
	async fn persist_messages(&self, messages: &[Message]) -> Result<(), DurableError> {
		self.0.persist_messages(messages).await
	}

	async fn begin_execution(&self, _call: &ToolCall) -> Result<String, DurableError> {
		Err(DurableError::new("injected intent write failure"))
	}

	async fn finish_execution(
		&self,
		execution_id: &str,
		call: &ToolCall,
		result: &ToolResult,
	) -> Result<(), DurableError> {
		self.0.finish_execution(execution_id, call, result).await
	}
}

fn temp_dir(label: &str) -> PathBuf {
	static NEXT: AtomicUsize = AtomicUsize::new(0);
	let path = std::env::temp_dir().join(format!(
		"omp-durable-{label}-{}-{}",
		std::process::id(),
		NEXT.fetch_add(1, Ordering::SeqCst)
	));
	std::fs::create_dir_all(&path).expect("create temp dir");
	path
}

fn header(id: &str, cwd: &std::path::Path) -> SessionHeader {
	SessionHeader {
		kind: "session".to_string(),
		version: CURRENT_SESSION_VERSION,
		id: id.to_string(),
		timestamp: output::iso8601(std::time::SystemTime::now()),
		cwd: cwd.display().to_string(),
		model: None,
		provider: None,
		title: None,
		title_source: None,
		additional_directories: Vec::new(),
		parent_session: None,
		previous_session_files: Vec::new(),
		provider_prompt_cache_key: None,
	}
}

fn tool_call(id: &str) -> Message {
	Message::assistant_with_tools(
		"",
		vec![ToolCall {
			id: id.to_string(),
			name: "effect".to_string(),
			arguments: json!({}),
		}],
	)
}

fn config(cwd: &std::path::Path) -> AgentConfig {
	AgentConfig {
		max_turns: 4,
		context_limit: 100_000,
		system_prompt: None,
		cwd: cwd.to_path_buf(),
	}
}

fn registry(runs: Arc<AtomicUsize>) -> ToolRegistry {
	let mut registry = ToolRegistry::new();
	registry.register(Arc::new(CountingTool { runs }));
	registry
}

async fn run_loop(
	session: Arc<DurableSession>,
	script: Vec<Message>,
	runs: Arc<AtomicUsize>,
	cwd: &std::path::Path,
) -> (Result<Vec<pi_agent::TurnResult>, AgentError>, Arc<ScriptedProvider>) {
	let provider = Arc::new(ScriptedProvider {
		script: Mutex::new(script.into()),
		calls: AtomicUsize::new(0),
		unresolved_on_second: Mutex::new(None),
		session: Arc::clone(&session),
	});
	let boundary: Arc<dyn DurableBoundary> = session;
	let agent = AgentLoop::new(config(cwd), provider.clone(), registry(runs))
		.with_durable(Some(boundary));
	let mut state = AgentState { messages: Vec::new(), total_turns: 0 };
	let result = agent.run_dialog("go", &mut state, None).await;
	(result, provider)
}

#[tokio::test]
async fn intent_failure_prevents_the_effect() {
	let dir = temp_dir("intent-failure");
	let session = Arc::new(
		DurableSession::create(dir.join("sessions.db"), header("s1", &dir)).expect("create"),
	);
	let runs = Arc::new(AtomicUsize::new(0));
	let provider = Arc::new(ScriptedProvider {
		script: Mutex::new([tool_call("call_fail"), Message::assistant("done")].into()),
		calls: AtomicUsize::new(0),
		unresolved_on_second: Mutex::new(None),
		session: Arc::clone(&session),
	});
	let boundary: Arc<dyn DurableBoundary> = Arc::new(FailBegin(Arc::clone(&session)));
	let agent =
		AgentLoop::new(config(&dir), provider, registry(Arc::clone(&runs))).with_durable(Some(boundary));
	let mut state = AgentState { messages: Vec::new(), total_turns: 0 };
	let error = agent
		.run_dialog("go", &mut state, None)
		.await
		.expect_err("intent write failure must terminate the run");
	assert!(matches!(error, AgentError::Durable(_)), "{error:?}");
	assert_eq!(runs.load(Ordering::SeqCst), 0, "no effect may run after intent failure");
}

#[tokio::test]
async fn outcome_is_durable_before_the_next_model_request() {
	let dir = temp_dir("outcome-order");
	let session = Arc::new(
		DurableSession::create(dir.join("sessions.db"), header("s2", &dir)).expect("create"),
	);
	let runs = Arc::new(AtomicUsize::new(0));
	let (result, provider) = run_loop(
		Arc::clone(&session),
		vec![tool_call("call_1"), Message::assistant("done")],
		Arc::clone(&runs),
		&dir,
	)
	.await;
	result.expect("dialog");
	assert_eq!(runs.load(Ordering::SeqCst), 1);
	assert_eq!(
		*provider.unresolved_on_second.lock().unwrap(),
		Some(0),
		"the tool outcome must be committed before the second provider request"
	);
	let loaded = session.load().expect("reload");
	assert!(loaded
		.messages
		.iter()
		.any(|entry| entry.message.role == "toolResult"));
}

#[tokio::test]
async fn reopened_unresolved_intent_is_not_replayed() {
	let dir = temp_dir("unresolved");
	let db = dir.join("sessions.db");
	let session =
		DurableSession::create(db.clone(), header("s3", &dir)).expect("create");
	let call = ToolCall {
		id: "provider_duplicate".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let execution = session.begin_execution(&call).await.expect("intent");
	// No finish: this models a crash after admission and before a durable
	// outcome. Reopening must surface the intent, not run the tool again.
	let reopened = DurableSession::open(db.clone(), "s3", header("s3", &dir))
		.expect("reopen")
		.0;
	let unresolved = reopened.unresolved_intents().expect("read intents");
	assert_eq!(unresolved.len(), 1);
	assert_eq!(unresolved[0].execution_id, execution);
	assert_eq!(unresolved[0].provider_call_id, call.id);
}

#[tokio::test]
async fn duplicate_provider_call_ids_get_distinct_execution_ids() {
	let dir = temp_dir("duplicate-ids");
	let session = Arc::new(
		DurableSession::create(dir.join("sessions.db"), header("s4", &dir)).expect("create"),
	);
	let call = ToolCall {
		id: "same_provider_id".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let first = session.begin_execution(&call).await.expect("first intent");
	let second = session.begin_execution(&call).await.expect("second intent");
	assert_ne!(first, second, "execution identity must be store-owned");
	assert_ne!(first, call.id);
	assert_ne!(second, call.id);
	let result = ToolResult {
		tool_call_id: call.id.clone(),
		content: "ok".to_string(),
		is_error: false,
		terminate: false,
		details: None,
	};
	session
		.finish_execution(&first, &call, &result)
		.await
		.expect("first outcome");
	session
		.finish_execution(&second, &call, &result)
		.await
		.expect("second outcome");
	assert!(session.unresolved_intents().expect("intents").is_empty());
}

#[test]
fn session_store_uses_one_sqlite_authority_and_no_jsonl_journal() {
	let dir = temp_dir("store-authority");
	let options = SessionOptions {
		enabled: true,
		cwd: dir.clone(),
		model: None,
		provider: None,
		dir: Some(dir.clone()),
		id: Some("s5".to_string()),
		continue_latest: false,
		no_title: false,
		parent_session: None,
	};
	let mut store = SessionStore::open(&options);
	assert!(store.enabled(), "durable store must be enabled");
	let entry = MessageEntry::new(
		"msg-1",
		None,
		output::iso8601(std::time::SystemTime::now()),
		SessionMessage::user(MessageContent::Text("hello".to_string()), 1),
	);
	store.append_message(&entry).expect("append to sqlite");
	let reopened = SessionStore::open(&options);
	assert!(reopened.enabled());
	assert_eq!(reopened.messages().len(), 1);
	assert_eq!(reopened.messages()[0].id, "msg-1");
	assert!(
		!dir.join("s5.jsonl").exists(),
		"a durable session must not create a second live JSONL journal"
	);
	assert!(dir.join("sessions.db").exists());
}
