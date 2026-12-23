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
	time::Duration,
};

use async_trait::async_trait;
use pi_agent::{
	AgentConfig, AgentError, AgentLoop, AgentState, ChildDurabilityFactory, ChildStatus,
	ChunkStream, ContentPart, DelegationLimits, DurableBoundary, DurableError, Message,
	ModelProvider, ProviderError, Role, SteeringEvent, StopReason, StreamChunk, Supervisor,
	TaskTool, Tool, ToolCall, ToolCallDelta, ToolChoice, ToolRegistry, ToolResult,
};
use serde_json::{Value, json};

use aragent::{
	durable_session::DurableSession,
	output,
	session::{
		CURRENT_SESSION_VERSION, MessageContent, MessageEntry, SessionEntry, SessionHeader,
		SessionMessage, SessionOptions, SessionStore,
	},
	session_store::{NewIntent, NewSession, SqliteStore, StoreError},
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

	async fn compacted(
		&self,
		messages: &[Message],
		report: &pi_agent::CompactionReport,
	) -> Result<(), DurableError> {
		self.0.compacted(messages, report).await
	}

	async fn resync_messages(&self, messages: &[Message]) -> Result<(), DurableError> {
		self.0.resync_messages(messages).await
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

	async fn finish_turn(
		&self,
		stop_reason: &str,
		error_message: Option<&str>,
	) -> Result<(), DurableError> {
		self.0.finish_turn(stop_reason, error_message).await
	}
}

/// Delegates message/intent writes to the real store but fails `finish_execution`
/// for specified call ids (or all if None), simulating outcome write failure after effect.
#[derive(Debug)]
struct FailFinishExecution {
	session: Arc<DurableSession>,
	fail_call_id: Option<String>,
}

#[async_trait]
impl DurableBoundary for FailFinishExecution {
	async fn persist_messages(&self, messages: &[Message]) -> Result<(), DurableError> {
		self.session.persist_messages(messages).await
	}

	async fn compacted(
		&self,
		messages: &[Message],
		report: &pi_agent::CompactionReport,
	) -> Result<(), DurableError> {
		self.session.compacted(messages, report).await
	}

	async fn resync_messages(&self, messages: &[Message]) -> Result<(), DurableError> {
		self.session.resync_messages(messages).await
	}

	async fn begin_execution(&self, call: &ToolCall) -> Result<String, DurableError> {
		self.session.begin_execution(call).await
	}

	async fn finish_execution(
		&self,
		execution_id: &str,
		call: &ToolCall,
		result: &ToolResult,
	) -> Result<(), DurableError> {
		if self.fail_call_id.as_deref().is_none_or(|id| id == call.id) {
			return Err(DurableError::new("injected finish_execution failure"));
		}
		self.session.finish_execution(execution_id, call, result).await
	}

	async fn finish_turn(
		&self,
		stop_reason: &str,
		error_message: Option<&str>,
	) -> Result<(), DurableError> {
		self.session.finish_turn(stop_reason, error_message).await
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
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
			.expect("chmod temp dir");
	}
	path
}

fn create_private_dir(dir: &std::path::Path) {
	#[cfg(unix)]
	{
		use std::os::unix::fs::DirBuilderExt;
		std::fs::DirBuilder::new()
			.recursive(true)
			.mode(0o700)
			.create(dir)
			.expect("create private dir");
	}
	#[cfg(not(unix))]
	{
		std::fs::create_dir_all(dir).expect("create private dir");
	}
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
		stream_partial: pi_agent::state::StreamPartialConfig::default(),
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

/// Root and child share this provider. The child request is identified by its
/// task text; the root's post-tool request carries the tool result.
struct TaskFlowProvider {
	child_gate: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

impl TaskFlowProvider {
	fn new(child_gate: Option<tokio::sync::oneshot::Receiver<()>>) -> Self {
		Self { child_gate: Mutex::new(child_gate) }
	}
}

#[async_trait]
impl ModelProvider for TaskFlowProvider {
	async fn complete(
		&self,
		messages: &[Message],
		_tools: &[serde_json::Value],
		_tool_choice: &ToolChoice,
	) -> Result<Message, ProviderError> {
		let child_request = messages
			.iter()
			.rev()
			.find(|message| message.role == Role::User)
			.is_some_and(|message| message.content.contains("probe child work"));
		if child_request {
			let gate = self.child_gate.lock().unwrap().take();
			if let Some(gate) = gate {
				let _ = gate.await;
			}
			return Ok(Message::assistant("child done"));
		}
		if messages
			.iter()
			.any(|message| message.role == Role::Tool || !message.tool_calls.is_empty())
		{
			return Ok(Message::assistant("root done"));
		}
		Ok(Message::assistant_with_tools("", vec![ToolCall {
			id:          "call-task".to_string(),
			name:        "task".to_string(),
			arguments:   json!({ "task": "probe child work", "name": "probe" }),
		}]))
	}

	async fn stream(
		&self,
		messages: &[Message],
		tools: &[serde_json::Value],
		tool_choice: &ToolChoice,
	) -> Result<ChunkStream, ProviderError> {
		let reply = self.complete(messages, tools, tool_choice).await?;
		let deltas = reply
			.tool_calls
			.into_iter()
			.enumerate()
			.map(|(index, call)| ToolCallDelta {
				index,
				id: Some(call.id),
				name: Some(call.name),
				arguments_delta: Some(call.arguments.to_string()),
				content_index: None,
			})
			.collect::<Vec<_>>();
		let items: Vec<Result<StreamChunk, ProviderError>> = vec![
			Ok(StreamChunk {
				content: (!reply.content.is_empty()).then_some(reply.content),
				reasoning: None,
				refusal: None,
				tool_call_deltas: deltas,
				usage: None,
				is_done: false,
				content_index: None,
				signature: None,
				redacted: None,
				stop_reason: None,
				error_message: None,
				disabled_features: None,
			}),
			Ok(StreamChunk {
				content: None,
				reasoning: None,
				refusal: None,
				tool_call_deltas: Vec::new(),
				usage: None,
				is_done: true,
				content_index: None,
				signature: None,
				redacted: None,
				stop_reason: None,
				error_message: None,
				disabled_features: None,
			}),
		];
		Ok(Box::pin(futures::stream::iter(items)))
	}
}

/// A durable boundary that cannot open child scopes. `task` must stay denied.
#[derive(Debug)]
struct NoChildScopes(Arc<DurableSession>);

#[async_trait]
impl DurableBoundary for NoChildScopes {
	async fn persist_messages(&self, messages: &[Message]) -> Result<(), DurableError> {
		self.0.persist_messages(messages).await
	}

	async fn begin_execution(&self, call: &ToolCall) -> Result<String, DurableError> {
		self.0.begin_execution(call).await
	}

	async fn compacted(
		&self,
		messages: &[Message],
		report: &pi_agent::CompactionReport,
	) -> Result<(), DurableError> {
		self.0.compacted(messages, report).await
	}

	async fn resync_messages(&self, messages: &[Message]) -> Result<(), DurableError> {
		self.0.resync_messages(messages).await
	}

	async fn finish_execution(
		&self,
		execution_id: &str,
		call: &ToolCall,
		result: &ToolResult,
	) -> Result<(), DurableError> {
		self.0.finish_execution(execution_id, call, result).await
	}

	async fn finish_turn(
		&self,
		stop_reason: &str,
		error_message: Option<&str>,
	) -> Result<(), DurableError> {
		self.0.finish_turn(stop_reason, error_message).await
	}
}

fn task_root_loop(
	session: Arc<DurableSession>,
	provider: Arc<TaskFlowProvider>,
	supervisor: &Arc<Supervisor>,
) -> AgentLoop {
	let mut registry = ToolRegistry::new();
	registry.register(Arc::new(TaskTool::with_semaphore(
		Arc::clone(supervisor),
		0,
		Arc::new(tokio::sync::Semaphore::new(2)),
	)));
	let boundary: Arc<dyn DurableBoundary> = session;
	AgentLoop::new(config(&std::env::temp_dir()), provider, registry)
		.with_durable(Some(boundary))
}

async fn wait_supervisor_unshared(supervisor: &Arc<Supervisor>) {
	for _ in 0..500 {
		if Arc::strong_count(supervisor) == 1 {
			return;
		}
		tokio::time::sleep(Duration::from_millis(10)).await;
	}
	panic!("background child kept the supervisor alive");
}

async fn wait_child_settled(supervisor: &Arc<Supervisor>, id: &str) {
	for _ in 0..500 {
		if supervisor.children().into_iter().any(|record| {
			record.id == id
				&& matches!(
					record.status,
					ChildStatus::Completed | ChildStatus::Failed | ChildStatus::Aborted
				)
		}) {
			return;
		}
		tokio::time::sleep(Duration::from_millis(10)).await;
	}
	panic!("child {id} did not settle");
}

#[tokio::test]
async fn durable_session_task_spawns_a_persisted_child() {
	let dir = temp_dir("task-child");
	let db = dir.join("session.db");
	let sid = "s-task-child";
	let (session, _) = DurableSession::open(db, sid, header(sid, &dir)).expect("open");
	let session = Arc::new(session);
	let provider = Arc::new(TaskFlowProvider::new(None));
	let supervisor = Supervisor::new(
		ToolRegistry::new(),
		provider.clone(),
		None,
		DelegationLimits { max_depth: 2, max_concurrency: 4 },
	);
	supervisor.set_child_durability_factory(Some(session.durable_child_factory()));

	let agent = task_root_loop(Arc::clone(&session), provider, &supervisor);
	let mut state = AgentState { messages: Vec::new(), total_turns: 0 };
	agent
		.run_dialog("go", &mut state, None)
		.await
		.expect("durable task dialog");

	let tool_result = state
		.messages
		.iter()
		.find(|message| {
			message.role == Role::Tool && message.tool_call_id.as_deref() == Some("call-task")
		})
		.expect("task tool result");
	assert!(
		!tool_result.is_error,
		"task must run when child scopes are durable: {}",
		tool_result.content
	);
	assert!(tool_result.content.contains("child done"), "{}", tool_result.content);

	let record = supervisor
		.children()
		.into_iter()
		.find(|record| record.name == "probe")
		.expect("child record");
	assert_eq!(record.status, ChildStatus::Completed);
	let child_messages = session
		.durable_child_factory()
		.load_child_messages(&record.result_key)
		.expect("load child history")
		.expect("child session exists");
	assert!(
		child_messages.iter().any(|message| message.content.contains("child done")),
		"child conversation must be durably persisted"
	);
	assert!(
		state
			.messages
			.iter()
			.any(|message| message.role == Role::Assistant && message.content.contains("root done"))
	);

	drop(agent);
	drop(supervisor);
	drop(session);
	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_session_task_delivery_recovers_once_after_crash() {
	let dir = temp_dir("task-delivery");
	let db = dir.join("session.db");
	let sid = "s-task-delivery";
	let (session, _) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("open");
	let session = Arc::new(session);
	let (gate_tx, gate_rx) = tokio::sync::oneshot::channel();
	let provider = Arc::new(TaskFlowProvider::new(Some(gate_rx)));
	let supervisor = Supervisor::new(
		ToolRegistry::new(),
		provider.clone(),
		None,
		DelegationLimits { max_depth: 2, max_concurrency: 4 },
	);
	supervisor.set_child_durability_factory(Some(session.durable_child_factory()));

	let mut registry = ToolRegistry::new();
	registry.register(Arc::new(TaskTool::with_semaphore(
		Arc::clone(&supervisor),
		0,
		Arc::new(tokio::sync::Semaphore::new(2)),
	)));
	let boundary: Arc<dyn DurableBoundary> = Arc::clone(&session) as Arc<dyn DurableBoundary>;
	let agent = AgentLoop::new(config(&dir), provider, registry)
		.with_background_results(supervisor.owner_results_sink(None))
		.with_durable(Some(boundary));
	let mut state = AgentState { messages: Vec::new(), total_turns: 0 };
	agent
		.run_dialog("go", &mut state, None)
		.await
		.expect("durable background task dialog");
	assert!(
		state.messages.iter().all(|message| !message.content.contains("child done")),
		"the child must not complete before the simulated crash"
	);
	drop(agent);

	// Let the detached child finish, then drop the root session without ever
	// accepting the delivery: this is a process crash between completion and the
	// parent turn boundary.
	gate_tx.send(()).expect("release child");
	let record = supervisor
		.children()
		.into_iter()
		.find(|record| record.name == "probe")
		.expect("child record");
	wait_child_settled(&supervisor, &record.id).await;
	// The detached child must return its own supervisor handle before the root
	// writer lease can be released and the session reopened.
	wait_supervisor_unshared(&supervisor).await;
	let result_key = record.result_key;
	drop(supervisor);
	drop(session);

	let (reopened, loaded) =
		DurableSession::open(db, sid, header(sid, &dir)).expect("reopen after crash");
	let loaded = loaded.expect("loaded root session");
	assert!(
		loaded.branch_messages.iter().all(|entry| !entry.message.content.text().contains("child done")),
		"no delivery may be injected before the recovery turn"
	);
	let recovered = reopened
		.accept_pending_worker_deliveries()
		.await
		.expect("accept pending worker delivery");
	assert_eq!(recovered.len(), 1, "exactly one delivery row");
	assert_eq!(recovered[0].delivery_id, result_key);
	assert!(recovered[0].text.contains("child done"));
	assert!(
		reopened
			.accept_pending_worker_deliveries()
			.await
			.expect("repeat accept")
			.is_empty(),
		"recovery must deliver the completion only once"
	);
	let loaded = reopened.load().expect("load after recovery");
	assert_eq!(
		loaded
			.branch_messages
			.iter()
			.filter(|entry| entry.message.content.text().contains("child done"))
			.count(),
		1,
		"exactly one persisted completion message"
	);

	drop(reopened);
	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_session_task_stays_denied_without_child_scopes() {
	let dir = temp_dir("task-denied");
	let db = dir.join("session.db");
	let sid = "s-task-denied";
	let (session, _) = DurableSession::open(db, sid, header(sid, &dir)).expect("open");
	let session = Arc::new(session);
	let provider = Arc::new(TaskFlowProvider::new(None));
	let supervisor = Supervisor::new(
		ToolRegistry::new(),
		provider.clone(),
		None,
		DelegationLimits { max_depth: 2, max_concurrency: 4 },
	);
	supervisor.set_child_durability_factory(Some(session.durable_child_factory()));

	let mut registry = ToolRegistry::new();
	registry.register(Arc::new(TaskTool::with_semaphore(
		Arc::clone(&supervisor),
		0,
		Arc::new(tokio::sync::Semaphore::new(2)),
	)));
	let boundary: Arc<dyn DurableBoundary> = Arc::new(NoChildScopes(Arc::clone(&session)));
	let agent = AgentLoop::new(config(&dir), provider, registry).with_durable(Some(boundary));
	let mut state = AgentState { messages: Vec::new(), total_turns: 0 };
	agent
		.run_dialog("go", &mut state, None)
		.await
		.expect("denied task dialog");

	let tool_result = state
		.messages
		.iter()
		.find(|message| {
			message.role == Role::Tool && message.tool_call_id.as_deref() == Some("call-task")
		})
		.expect("task tool result");
	assert!(tool_result.is_error, "{}", tool_result.content);
	assert!(
		tool_result.content.contains("cannot open persistent child scopes"),
		"{}",
		tool_result.content
	);
	assert!(supervisor.children().is_empty(), "no child may be reserved or spawned");

	drop(agent);
	drop(supervisor);
	drop(session);
	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_session_nested_task_fails_closed() {
	let dir = temp_dir("task-nested-denied");
	let db = dir.join("session.db");
	let sid = "s-task-nested";
	let (session, _) = DurableSession::open(db, sid, header(sid, &dir)).expect("open");
	let session = Arc::new(session);
	let provider = Arc::new(TaskFlowProvider::new(None));
	let supervisor = Supervisor::new(
		ToolRegistry::new(),
		provider.clone(),
		None,
		DelegationLimits { max_depth: 3, max_concurrency: 4 },
	);
	supervisor.set_child_durability_factory(Some(session.durable_child_factory()));

	let nested_task = TaskTool::with_semaphore(
		Arc::clone(&supervisor),
		1,
		Arc::new(tokio::sync::Semaphore::new(2)),
	);
	let err = nested_task
		.execute(
			&json!({ "task": "grandchild work", "name": "grand" }),
			&pi_agent::state::AgentContext::new(dir.clone()),
		)
		.await
		.expect_err("nested durable task must fail closed");
	assert!(
		err.to_string().contains("scoped to the root session"),
		"{err}"
	);
	assert!(supervisor.children().is_empty(), "no grandchild may be reserved or spawned");

	drop(supervisor);
	drop(session);
	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_session_task_fails_closed_on_supervisor_factory_mismatch() {
	let dir = temp_dir("task-factory-mismatch");
	let db_a1 = dir.join("session-a1.db");
	let db_a2 = dir.join("session-a2.db");
	let db_a3 = dir.join("session-a3.db");
	let db_b = dir.join("session-b.db");
	let (session_a1, _) = DurableSession::open(db_a1, "s-a1", header("s-a1", &dir)).expect("open a1");
	let (session_a2, _) = DurableSession::open(db_a2, "s-a2", header("s-a2", &dir)).expect("open a2");
	let (session_a3, _) = DurableSession::open(db_a3, "s-a", header("s-a", &dir)).expect("open a3");
	let (session_b, _) = DurableSession::open(db_b, "s-b", header("s-b", &dir)).expect("open b");
	let session_a1 = Arc::new(session_a1);
	let session_a2 = Arc::new(session_a2);
	let session_a3 = Arc::new(session_a3);
	let session_b = Arc::new(session_b);

	// Case 1: durable boundary has child scopes, supervisor has no factory.
	let provider = Arc::new(TaskFlowProvider::new(None));
	let supervisor_none = Supervisor::new(
		ToolRegistry::new(),
		provider.clone(),
		None,
		DelegationLimits { max_depth: 2, max_concurrency: 4 },
	);
	let agent = task_root_loop(Arc::clone(&session_a1), provider.clone(), &supervisor_none);
	let mut state = AgentState { messages: Vec::new(), total_turns: 0 };
	agent.run_dialog("go", &mut state, None).await.expect("dialog missing factory");
	let tool_result = state
		.messages
		.iter()
		.find(|m| m.role == Role::Tool && m.tool_call_id.as_deref() == Some("call-task"))
		.expect("task tool result");
	assert!(tool_result.is_error, "{}", tool_result.content);
	assert!(
		tool_result.content.contains("supervisor has no child durability factory"),
		"{}",
		tool_result.content
	);
	assert!(supervisor_none.children().is_empty());
	drop(agent);

	// Case 2: supervisor factory targets a different session than the root boundary.
	let supervisor_other = Supervisor::new(
		ToolRegistry::new(),
		provider.clone(),
		None,
		DelegationLimits { max_depth: 2, max_concurrency: 4 },
	);
	supervisor_other.set_child_durability_factory(Some(session_b.durable_child_factory()));
	let agent = task_root_loop(Arc::clone(&session_a2), provider.clone(), &supervisor_other);
	let mut state = AgentState { messages: Vec::new(), total_turns: 0 };
	agent.run_dialog("go", &mut state, None).await.expect("dialog mismatched factory");
	let tool_result = state
		.messages
		.iter()
		.find(|m| m.role == Role::Tool && m.tool_call_id.as_deref() == Some("call-task"))
		.expect("task tool result");
	assert!(tool_result.is_error, "{}", tool_result.content);
	assert!(
		tool_result.content.contains("targets scope `s-b:"),
		"{}",
		tool_result.content
	);
	assert!(
		tool_result.content.contains("expected `s-a2:"),
		"{}",
		tool_result.content
	);
	assert!(supervisor_other.children().is_empty());

	drop(agent);
	drop(supervisor_other);

	// Case 3: distinct storage DBs sharing the exact same session_id must also fail closed.
	let db_same = dir.join("session-same-id.db");
	let (session_same_id, _) =
		DurableSession::open(db_same, "s-a", header("s-a", &dir)).expect("open same id");
	let session_same_id = Arc::new(session_same_id);
	let supervisor_same_id = Supervisor::new(
		ToolRegistry::new(),
		provider.clone(),
		None,
		DelegationLimits { max_depth: 2, max_concurrency: 4 },
	);
	supervisor_same_id.set_child_durability_factory(Some(session_same_id.durable_child_factory()));
	let agent = task_root_loop(Arc::clone(&session_a3), provider, &supervisor_same_id);
	let mut state = AgentState { messages: Vec::new(), total_turns: 0 };
	agent.run_dialog("go", &mut state, None).await.expect("dialog same id different db");
	let tool_result = state
		.messages
		.iter()
		.find(|m| m.role == Role::Tool && m.tool_call_id.as_deref() == Some("call-task"))
		.expect("task tool result");
	assert!(tool_result.is_error, "{}", tool_result.content);
	assert!(tool_result.content.contains("targets scope `s-a:"), "{}", tool_result.content);
	assert!(tool_result.content.contains("expected `s-a:"), "{}", tool_result.content);
	assert!(supervisor_same_id.children().is_empty());

	drop(agent);
	drop(supervisor_none);
	drop(supervisor_same_id);
	drop(session_a1);
	drop(session_a2);
	drop(session_a3);
	drop(session_b);
	drop(session_same_id);
	std::fs::remove_dir_all(dir).ok();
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
async fn begin_execution_failure_reopen_records_safe_result_and_permits_resume() {
	let dir = temp_dir("begin-fail-reopen");
	let db = dir.join("sessions.db");
	let session = Arc::new(
		DurableSession::create(db.clone(), header("s-bfail", &dir)).expect("create"),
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

	// Safe toolResult must be staged in-memory for admission failure:
	let tool_msgs: Vec<_> = state
		.messages
		.iter()
		.filter(|m| m.role == Role::Tool)
		.collect();
	assert_eq!(tool_msgs.len(), 1);
	assert_eq!(tool_msgs[0].tool_call_id.as_deref(), Some("call_fail"));
	assert!(tool_msgs[0].content.contains("tool not started"));

	drop(agent);
	drop(session);

	// Reopen session from disk:
	let (reopened, loaded) =
		DurableSession::open(db.clone(), "s-bfail", header("s-bfail", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");

	// 1. Unresolved intents is empty (intent was never persisted):
	let unresolved = reopened.unresolved_intents().expect("read unresolved");
	assert!(unresolved.is_empty(), "intent was never committed, unresolved must be empty");

	// 2. Safe toolResult was persisted to messages on disk:
	let tool_results: Vec<_> = loaded
		.branch_messages
		.iter()
		.filter(|e| e.message.role == "toolResult")
		.collect();
	assert_eq!(tool_results.len(), 1);
	assert_eq!(tool_results[0].message.tool_call_id.as_deref(), Some("call_fail"));

	// 3. Resume / next turn does NOT fail closed with dangling call; tool call was safely closed:
	let mut resume_messages =
		aragent::runtime::history_messages_from_entries(&loaded.branch_messages)
			.expect("replay stored branch");
	resume_messages.push(Message::user("resume turn"));
	reopened
		.persist_messages(&resume_messages)
		.await
		.expect("resume after admission failure must succeed");

	std::fs::remove_dir_all(dir).ok();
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
	// outcome. Drop the owner first so reopen can take the exclusive lease.
	// Reopening recovers a synthetic interrupted toolResult but keeps the
	// intent unresolved so the tool is not run again.
	drop(session);
	let reopened = DurableSession::open(db.clone(), "s3", header("s3", &dir))
		.expect("reopen")
		.0;
	let unresolved = reopened.unresolved_intents().expect("read intents");
	assert_eq!(unresolved.len(), 1);
	assert_eq!(unresolved[0].execution_id, execution);
	assert_eq!(unresolved[0].provider_call_id, call.id);
}

#[tokio::test]
async fn finish_execution_failure_leaves_unresolved_intent_and_recovers_with_ownership_gate() {
	let dir = temp_dir("finish-fail-reopen");
	let db = dir.join("sessions.db");
	let session = Arc::new(
		DurableSession::create(db.clone(), header("s-ffail", &dir)).expect("create"),
	);
	let runs = Arc::new(AtomicUsize::new(0));

	let asst = Message::assistant_with_tools(
		"calling two tools",
		vec![
			ToolCall {
				id: "call_ok".to_string(),
				name: "effect".to_string(),
				arguments: json!({}),
			},
			ToolCall {
				id: "call_fail".to_string(),
				name: "effect".to_string(),
				arguments: json!({}),
			},
		],
	);

	let provider = Arc::new(ScriptedProvider {
		script: Mutex::new(vec![asst, Message::assistant("done")].into()),
		calls: AtomicUsize::new(0),
		unresolved_on_second: Mutex::new(None),
		session: Arc::clone(&session),
	});

	let boundary: Arc<dyn DurableBoundary> = Arc::new(FailFinishExecution {
		session: Arc::clone(&session),
		fail_call_id: Some("call_fail".to_string()),
	});

	let agent = AgentLoop::new(config(&dir), provider, registry(Arc::clone(&runs)))
		.with_durable(Some(boundary));
	let mut state = AgentState { messages: Vec::new(), total_turns: 0 };
	let error = agent
		.run_dialog("go", &mut state, None)
		.await
		.expect_err("finish_execution failure must terminate the run");

	assert!(matches!(error, AgentError::Durable(_)), "{error:?}");
	assert_eq!(runs.load(Ordering::SeqCst), 2, "both tools ran before second finish failed");

	let tool_msgs: Vec<_> = state
		.messages
		.iter()
		.filter(|m| m.role == Role::Tool)
		.collect();
	assert_eq!(tool_msgs.len(), 1);
	assert_eq!(tool_msgs[0].tool_call_id.as_deref(), Some("call_ok"));

	drop(agent);
	drop(session);

	// Exclusive reopen recovers the unanswered call with a synthetic interrupted
	// toolResult while leaving the intent open (no durable outcome).
	let (reopened, loaded) =
		DurableSession::open(db.clone(), "s-ffail", header("s-ffail", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");

	let unresolved = reopened.unresolved_intents().expect("read unresolved");
	assert_eq!(unresolved.len(), 1);
	assert_eq!(unresolved[0].provider_call_id, "call_fail");
	assert!(
		reopened
			.execution(&unresolved[0].execution_id)
			.expect("execution")
			.expect("row")
			.outcome
			.is_none()
	);

	let interrupted = "Execution interrupted; outcome unknown; not retried.";
	let tool_results: Vec<_> = loaded
		.branch_messages
		.iter()
		.filter(|e| e.message.role == "toolResult")
		.collect();
	assert_eq!(tool_results.len(), 2);
	assert_eq!(tool_results[0].message.tool_call_id.as_deref(), Some("call_ok"));
	assert_eq!(tool_results[1].message.tool_call_id.as_deref(), Some("call_fail"));
	assert_eq!(tool_results[1].message.content.text(), interrupted);
	assert_eq!(tool_results[1].message.is_error, Some(true));

	// Second exclusive open is idempotent: no extra toolResult rows.
	drop(reopened);
	{
		let mut store = SqliteStore::open(&db).expect("store");
		assert_eq!(store.recover_unresolved_intents("s-ffail").expect("idempotent"), 0);
	}
	let (reopened, loaded) =
		DurableSession::open(db.clone(), "s-ffail", header("s-ffail", &dir)).expect("reopen again");
	let loaded = loaded.expect("loaded");
	assert_eq!(
		loaded
			.branch_messages
			.iter()
			.filter(|e| e.message.role == "toolResult")
			.count(),
		2
	);

	reopened
		.persist_messages(&[
			Message::user("go"),
			Message::assistant_with_tools("calling two tools", vec![
				ToolCall { id: "call_ok".to_string(), name: "effect".to_string(), arguments: json!({}) },
				ToolCall { id: "call_fail".to_string(), name: "effect".to_string(), arguments: json!({}) },
			]),
			Message::tool_with_status("call_ok", "effect", "effect ran", false),
			Message::tool_with_status("call_fail", "effect", interrupted, true),
			Message::assistant("recovered next turn"),
		])
		.await
		.expect("recovered interrupted result must unblock replay");

	std::fs::remove_dir_all(dir).ok();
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

	// Real production order: assistant turn is persisted before the tool effect finishes
	let asst1 = Message::assistant_with_tools("one", vec![call.clone()]);
	session
		.persist_messages(&[asst1.clone()])
		.await
		.expect("persist assistant one");

	let first = session.begin_execution(&call).await.expect("first intent");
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

	let asst2 = Message::assistant_with_tools("two", vec![call.clone()]);
	let messages_turn2 = vec![
		asst1.clone(),
		Message::tool_with_status(call.id.clone(), "effect", "ok", false),
		asst2.clone(),
	];
	session
		.persist_messages(&messages_turn2)
		.await
		.expect("persist assistant two");

	let second = session.begin_execution(&call).await.expect("second intent");
	assert_ne!(first, second, "execution identity must be store-owned");
	assert_ne!(first, call.id);
	assert_ne!(second, call.id);

	session
		.finish_execution(&second, &call, &result)
		.await
		.expect("second outcome");
	assert!(session.unresolved_intents().expect("intents").is_empty());

	// Two outcomes with the same provider id must both persist; only those
	// two occurrences are skipped. A third synthetic result with the same id is
	// a different execution and must still be written.
	let messages = vec![
		asst1,
		Message::tool_with_status(call.id.clone(), "effect", "ok", false),
		asst2,
		Message::tool_with_status(call.id.clone(), "effect", "ok", false),
		Message::assistant("three"),
		Message::tool_with_status(call.id.clone(), "effect", "synthetic", false),
	];
	session.persist_messages(&messages).await.expect("persist chain");
	let loaded = session.load().expect("load");
	let tools: Vec<_> = loaded
		.messages
		.iter()
		.filter(|entry| entry.message.role == "toolResult")
		.collect();
	assert_eq!(tools.len(), 3, "two outcomes plus the synthetic result");
	assert!(tools.iter().any(|entry| entry.message.content.text() == "synthetic"));

	// Check execution IDs linkage and replay order:
	let eids: Vec<_> = tools
		.iter()
		.map(|entry| {
			entry
				.message
				.extra
				.get("details")
				.and_then(|d| d.get("executionId"))
				.and_then(Value::as_str)
		})
		.collect();
	assert_eq!(eids[0], Some(first.as_str()));
	assert_eq!(eids[1], Some(second.as_str()));
	assert_eq!(eids[2], None, "synthetic tool result has no executionId");

	// Verify full branch message ordering:
	assert_eq!(
		loaded.branch_messages.len(),
		6,
		"Asst1 -> Tool1 -> Asst2 -> Tool2 -> Asst3 -> Tool3"
	);
	assert_eq!(loaded.branch_messages[0].message.role, "assistant");
	assert_eq!(loaded.branch_messages[1].message.role, "toolResult");
	assert_eq!(loaded.branch_messages[2].message.role, "assistant");
	assert_eq!(loaded.branch_messages[3].message.role, "toolResult");
	assert_eq!(loaded.branch_messages[4].message.role, "assistant");
	assert_eq!(loaded.branch_messages[5].message.role, "toolResult");

	std::fs::remove_dir_all(dir).ok();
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
	drop(store);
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

#[tokio::test]
async fn compaction_remaps_by_stable_revision_not_by_length() {
	let dir = temp_dir("compaction-revision");
	let session = Arc::new(
		DurableSession::create(dir.join("sessions.db"), header("s6", &dir)).expect("create"),
	);
	let original = vec![Message::user("first"), Message::assistant("second")];
	session
		.persist_messages(&original)
		.await
		.expect("persist original");
	assert_eq!(session.load().expect("load").messages.len(), 2);

	// A compaction notice is a new leading message; the retained tail is the
	// same assistant revision at its new index.
	let compacted = vec![Message::user("notice"), Message::assistant("second")];
	let report = pi_agent::CompactionReport { old_len: 2, leading_system: 0, kept_from: 1, kept_at: 1 };
	session
		.compacted(&compacted, &report)
		.await
		.expect("retained tail matches its persisted revision");
	session
		.persist_messages(&compacted)
		.await
		.expect("compacted view is already durable");
	assert_eq!(
		session.load().expect("load").messages.len(),
		2,
		"compaction must not duplicate the retained tail"
	);
	let loaded = session.load().expect("load projection");
	let projection = loaded.projection.expect("compaction projection persisted");
	assert_eq!(projection.kept.len(), 1, "only the retained archive row");
	assert_eq!(projection.synthetic.len(), 1, "only the runtime-only notice");

	// The next prompt extends the selected projection, not the stale archive.
	let next = vec![
		Message::user("notice"),
		Message::assistant("second"),
		Message::user("third"),
	];
	session.persist_messages(&next).await.expect("append after compaction");
	let projection = session
		.load()
		.expect("load projection")
		.projection
		.expect("projection survives the next write");
	assert_eq!(
		projection.kept.len(),
		2,
		"the new turn joins the compacted projection"
	);

	// Same compacted length, different retained content: the report must name
	// the current three-message conversation (the appended turn included). Its
	// shape and length guards pass, so only the retained-revision check can
	// refuse it, before any write.
	let diverged = vec![Message::user("notice"), Message::assistant("rewritten")];
	let current = pi_agent::CompactionReport { old_len: 3, leading_system: 0, kept_from: 2, kept_at: 1 };
	session
		.compacted(&diverged, &current)
		.await
		.expect_err("a rewritten retained message is not the persisted revision");

	// A refused rewrite must leave the durable view untouched: the archive, the
	// selected projection, and the write cursor still describe the three
	// messages written above, and the next write stays a no-op.
	let refused = session.load().expect("load after refusal");
	assert_eq!(refused.messages.len(), 3, "a refused compaction appends nothing");
	assert_eq!(
		refused.projection.as_ref().map(|projection| projection.kept.len()),
		Some(2),
		"a refused compaction keeps the selected projection"
	);
	session
		.persist_messages(&next)
		.await
		.expect("the refusal must not disturb later writes");
	assert_eq!(
		session.load().expect("load after retry").messages.len(),
		3,
		"the durable view is unchanged by the refusal"
	);

	// A report from before the appended turn is refused too. Staleness is a
	// behavioral contract, not a message-text one.
	session
		.compacted(&compacted, &report)
		.await
		.expect_err("a report from before the appended turn is stale");
	assert_eq!(
		session.load().expect("load after stale refusal").messages.len(),
		3,
		"a stale report must not rewrite the durable view"
	);
}

#[tokio::test]
async fn resume_seed_skips_terminal_error_turns_like_provider_replay() {
	let dir = temp_dir("resume-error-seed");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s7", &dir)).expect("create");
	let mut failed = Message::assistant("boom");
	failed.stop_reason = Some(StopReason::Error);
	session
		.persist_messages(&[Message::user("q"), failed])
		.await
		.expect("persist terminal error turn");
	drop(session);

	let reopened = DurableSession::open(db, "s7", header("s7", &dir))
		.expect("reopen")
		.0;
	// The provider replay drops the terminal error assistant, so the resume
	// seed must drop it too; otherwise the next write can never align.
	reopened
		.persist_messages(&[Message::user("q"), Message::user("next")])
		.await
		.expect("resume seed must match provider replay");
	let loaded = reopened.load().expect("load");
	assert!(
		loaded.messages.iter().any(|entry| {
			entry.message.role == "assistant"
				&& entry.message.stop_reason.as_deref() == Some("error")
		}),
		"archive must retain the terminal error turn"
	);
	assert_eq!(
		loaded
			.messages
			.iter()
			.filter(|entry| entry.message.role == "user")
			.count(),
		2,
		"the next request appends its new user turn"
	);
}

#[test]
fn replay_keeps_plain_text_tool_result_shape() {
	let entry: aragent::session::MessageEntry = serde_json::from_value(serde_json::json!({
		"type": "message",
		"id": "t1",
		"timestamp": "2026-01-01T00:00:00.000Z",
		"message": {
			"role": "toolResult",
			"toolCallId": "c1",
			"toolName": "bash",
			"content": "ok",
			"isError": false,
			"timestamp": 1
		}
	}))
	.expect("tool result fixture");
	let replayed = aragent::runtime::history_messages_from_entries(std::slice::from_ref(&entry))
		.expect("replay");
	assert_eq!(replayed.len(), 1);
	assert!(replayed[0].parts.is_empty(), "plain text stays a text content");
	assert_eq!(replayed[0].content, "ok");
}

/// Older durable/TS rows can archive tool images under `details.images`
/// instead of content parts; replay must restore them, never only the text.
#[test]
fn replay_restores_tool_images_archived_in_details() {
	let entry: aragent::session::MessageEntry = serde_json::from_value(serde_json::json!({
		"type": "message",
		"id": "t2",
		"timestamp": "2026-01-01T00:00:00.000Z",
		"message": {
			"role": "toolResult",
			"toolCallId": "c2",
			"toolName": "read",
			"content": "file content",
			"isError": false,
			"timestamp": 1,
			"details": {"images": [{"data": "aGVsbG8=", "mimeType": "image/png"}]}
		}
	}))
	.expect("legacy tool result fixture");
	let replayed = aragent::runtime::history_messages_from_entries(std::slice::from_ref(&entry))
		.expect("replay");
	assert_eq!(replayed.len(), 1);
	assert_eq!(replayed[0].content, "file content");
	assert!(
		replayed[0]
			.parts
			.iter()
			.any(|part| matches!(part, ContentPart::Image { .. })),
		"images archived under details must be replayed"
	);

	// The provider builds tool text from parts whenever any part exists, so the
	// replayed text must be visible on the wire next to the image attachment.
	use pi_agent::provider::{OpenAiContent, OpenAiContentPart, to_openai_messages};
	let wire = to_openai_messages(&replayed).expect("openai wire");
	let tool = wire
		.iter()
		.find(|message| message.role == "tool")
		.expect("tool wire message");
	assert!(
		matches!(&tool.content, Some(OpenAiContent::Text(text)) if text.as_str() == "file content"),
		"the tool answer text must reach the model, got {:?}",
		tool.content
	);
	assert!(
		wire.iter().any(|message| message.role == "user"
			&& matches!(&message.content, Some(OpenAiContent::Parts(parts))
				if parts.iter().any(|part| matches!(part, OpenAiContentPart::ImageUrl { .. })))),
		"the replayed image must be attached to the request"
	);
}

/// Tool outcomes are written before the loop builds the provider message, so
/// the outcome row must itself carry the text and image parts; otherwise the
/// live tracked revision and the next replay would disagree.
#[tokio::test]
async fn tool_outcome_archives_multimodal_content() {
	let dir = temp_dir("tool-outcome-images");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db, header("s14", &dir)).expect("create");
	let call = ToolCall {
		id: "c1".to_string(),
		name: "read".to_string(),
		arguments: json!({}),
	};
	let execution = session.begin_execution(&call).await.expect("intent");
	let result = ToolResult {
		tool_call_id: "c1".to_string(),
		content: "file content".to_string(),
		is_error: false,
		terminate: false,
		details: Some(json!({
			"images": [{"data": "aGVsbG8=", "mimeType": "image/png"}]
		})),
	};
	session
		.finish_execution(&execution, &call, &result)
		.await
		.expect("outcome");
	let loaded = session.load().expect("load");
	let entry = loaded
		.messages
		.iter()
		.find(|entry| entry.message.role == "toolResult")
		.expect("tool result row");
	assert_eq!(entry.message.content.text(), "file content");
	let parts = entry.message.content.parts();
	assert!(
		parts
			.iter()
			.any(|part| part.kind == "text" && part.text.as_deref() == Some("file content")),
		"text must be stored beside the image"
	);
	assert!(parts.iter().any(|part| part.kind == "image"), "image must be stored");
	let replayed =
		aragent::runtime::history_messages_from_entries(&loaded.branch_messages).expect("replay");
	assert!(
		replayed[0]
			.parts
			.iter()
			.any(|part| matches!(part, ContentPart::Image { .. })),
		"replay restores the multimodal tool result"
	);
	std::fs::remove_dir_all(dir).ok();
}

/// A terminal aborted turn stays archived but is absent from every replayed
/// view. The next REPL turn starts from that shorter history and must realign
/// instead of being rejected as divergence.
#[tokio::test]
async fn aborted_turn_does_not_block_the_next_turn() {
	let dir = temp_dir("aborted-next-turn");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db, header("s10", &dir)).expect("create");
	let mut aborted = Message::assistant("partial");
	aborted.stop_reason = Some(StopReason::Aborted);
	aborted.error_message = Some("Interrupted by user".to_string());
	session
		.persist_messages(&[Message::user("q"), aborted])
		.await
		.expect("persist aborted turn");

	// The next turn replays only the prompt, then appends its own user message.
	session
		.persist_messages(&[Message::user("q"), Message::user("next")])
		.await
		.expect("an aborted turn must not block the next turn");

	let loaded = session.load().expect("load");
	assert!(
		loaded.messages.iter().any(|entry| {
			entry.message.role == "assistant"
				&& entry.message.stop_reason.as_deref() == Some("aborted")
		}),
		"archive must retain the aborted turn"
	);
	assert_eq!(
		loaded
			.messages
			.iter()
			.filter(|entry| entry.message.role == "user")
			.count(),
		2,
		"both user turns are persisted"
	);
	std::fs::remove_dir_all(dir).ok();
}

/// A tool result can carry its answer text outside `parts` next to image
/// blocks; the persisted projection must keep both and replay to the same
/// revision.
#[tokio::test]
async fn tool_result_image_keeps_its_text_across_replay() {
	let dir = temp_dir("tool-image-text");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db, header("s11", &dir)).expect("create");
	let result = Message::tool_with_status_and_parts(
		"call_1",
		"read",
		"file content",
		vec![ContentPart::Image {
			data: "aGVsbG8=".to_string(),
			mime_type: "image/png".to_string(),
			detail: None,
		}],
		false,
	);
	session
		.persist_messages(&[Message::user("read it"), result])
		.await
		.expect("persist tool result");
	let loaded = session.load().expect("load");
	let entry = loaded
		.messages
		.iter()
		.find(|entry| entry.message.role == "toolResult")
		.expect("tool result row");
	assert_eq!(entry.message.content.text(), "file content", "text must survive");
	let parts = entry.message.content.parts();
	assert!(
		parts
			.iter()
			.any(|part| part.kind == "text" && part.text.as_deref() == Some("file content")),
		"the text part must be stored beside the image"
	);
	assert!(parts.iter().any(|part| part.kind == "image"), "the image must survive");

	// The replay projection (the next turn's history) must hash to the stored
	// revision, so appending after it aligns instead of diverging.
	let mut next = aragent::runtime::history_messages_from_entries(&loaded.branch_messages)
		.expect("replay stored branch");
	next.push(Message::user("next"));
	session
		.persist_messages(&next)
		.await
		.expect("replayed history must align with the stored revision");
	std::fs::remove_dir_all(dir).ok();
}

/// A supervisor that streams nothing and never answers; an interrupt must
/// still journal the aborted turn with the exact reason.
struct HangingProvider {
	started: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ModelProvider for HangingProvider {
	async fn complete(
		&self,
		_messages: &[Message],
		_tools: &[serde_json::Value],
		_tool_choice: &ToolChoice,
	) -> Result<Message, ProviderError> {
		self.started.notify_one();
		tokio::time::sleep(Duration::from_secs(3_600)).await;
		Err(ProviderError::Protocol("unreachable".to_string()))
	}

	async fn stream(
		&self,
		_messages: &[Message],
		_tools: &[serde_json::Value],
		_tool_choice: &ToolChoice,
	) -> Result<ChunkStream, ProviderError> {
		Err(ProviderError::Protocol("hanging provider has no stream".to_string()))
	}
}

/// Stalls the first request (so a steering interrupt can land mid-flight) and
/// answers every later one, recording exactly what each request saw.
struct HangThenAnswer {
	started: Arc<tokio::sync::Notify>,
	calls: AtomicUsize,
	seen: Mutex<Vec<Vec<Message>>>,
}

#[async_trait]
impl ModelProvider for HangThenAnswer {
	async fn complete(
		&self,
		messages: &[Message],
		_tools: &[serde_json::Value],
		_tool_choice: &ToolChoice,
	) -> Result<Message, ProviderError> {
		let call = self.calls.fetch_add(1, Ordering::SeqCst);
		self.seen.lock().unwrap().push(messages.to_vec());
		if call == 0 {
			self.started.notify_one();
			tokio::time::sleep(Duration::from_secs(3_600)).await;
		}
		Ok(Message::assistant("second".to_string()))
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

/// Records every provider request and always answers, so a test can assert the
/// exact history the model saw after a host reload.
struct RecordingProvider {
	seen: Mutex<Vec<Vec<Message>>>,
}

#[async_trait]
impl ModelProvider for RecordingProvider {
	async fn complete(
		&self,
		messages: &[Message],
		_tools: &[serde_json::Value],
		_tool_choice: &ToolChoice,
	) -> Result<Message, ProviderError> {
		self.seen.lock().unwrap().push(messages.to_vec());
		Ok(Message::assistant("answered".to_string()))
	}

	async fn stream(
		&self,
		_messages: &[Message],
		_tools: &[serde_json::Value],
		_tool_choice: &ToolChoice,
	) -> Result<ChunkStream, ProviderError> {
		Err(ProviderError::Protocol("recording provider has no stream".to_string()))
	}
}

/// The `--max-time` deadline reaches the loop as a reasoned interrupt; the
/// durable aborted turn must record that reason, not the user-interrupt label.
#[tokio::test]
async fn timeout_interrupt_records_its_own_reason() {
	let (session, dir) = run_interrupted_stall(
		"timeout-reason",
		"s12",
		SteeringEvent::InterruptWithReason(aragent::deadline::TIMEOUT_MESSAGE.to_string()),
	)
	.await;
	let loaded = session.load().expect("load");
	let aborted = loaded
		.messages
		.iter()
		.find(|entry| entry.message.role == "assistant")
		.expect("aborted assistant row");
	assert_eq!(aborted.message.stop_reason.as_deref(), Some("aborted"));
	assert_eq!(
		aborted.message.error_message.as_deref(),
		Some(aragent::deadline::TIMEOUT_MESSAGE),
		"the deadline reason must not be rewritten as a user interrupt"
	);
	std::fs::remove_dir_all(dir).ok();
}

/// A bare interrupt stays a user interrupt even though it takes the same
/// journaling path as the reasoned deadline interrupt.
#[tokio::test]
async fn user_interrupt_keeps_the_user_label() {
	let (session, dir) = run_interrupted_stall("user-interrupt-label", "s13", SteeringEvent::Interrupt).await;
	let loaded = session.load().expect("load");
	let aborted = loaded
		.messages
		.iter()
		.find(|entry| entry.message.role == "assistant")
		.expect("aborted assistant row");
	assert_eq!(aborted.message.stop_reason.as_deref(), Some("aborted"));
	assert_eq!(
		aborted.message.error_message.as_deref(),
		Some("Interrupted by user")
	);
	std::fs::remove_dir_all(dir).ok();
}

/// An interrupt that lands during a provider request must journal the accepted
/// steering *and* the aborted turn before the dialog unwinds, and the next turn
/// on the same store must start from that exact history.
#[tokio::test]
async fn interrupt_journals_injections_before_the_next_turn() {
	let dir = temp_dir("interrupt-injection");
	let db = dir.join("sessions.db");
	let session = Arc::new(DurableSession::create(db, header("s14", &dir)).expect("create"));
	let started = Arc::new(tokio::sync::Notify::new());
	let provider = Arc::new(HangThenAnswer {
		started: Arc::clone(&started),
		calls: AtomicUsize::new(0),
		seen: Mutex::new(Vec::new()),
	});
	let provider_dyn: Arc<dyn ModelProvider> = provider.clone();
	let agent = AgentLoop::new(config(&dir), provider_dyn, ToolRegistry::new())
		.with_durable(Some(Arc::clone(&session) as Arc<dyn DurableBoundary>));
	let mut state = AgentState::default();
	let (tx, rx) = tokio::sync::mpsc::channel(4);
	{
		let first = agent.run_dialog("first", &mut state, Some(rx));
		tokio::pin!(first);
		tokio::select! {
			_ = started.notified() => {},
			res = &mut first => panic!("dialog ended before the provider request started: {res:?}"),
		}
		tx.send(SteeringEvent::InjectMessage {
			parts: vec![ContentPart::text("please also note")],
			delivery_id: None,
		})
			.await
			.expect("accept injection");
		tx
			.send(SteeringEvent::InterruptWithReason(
				aragent::deadline::TIMEOUT_MESSAGE.to_string(),
			))
			.await
			.expect("accept interrupt");
		let result = tokio::time::timeout(Duration::from_secs(5), &mut first)
			.await
			.expect("the interrupt must stop the dialog");
		assert!(matches!(result, Err(AgentError::InterruptedReason(_))));
	}
	// Rows the host would reload on the abort boundary are already durable.
	let after_abort = session.load().expect("load after abort");
	assert!(
		after_abort
			.messages
			.iter()
			.any(|entry| entry.message.role == "user"
				&& entry.message.content.text().contains("please also note")),
		"the accepted steering must be durable before the interrupt surfaces"
	);

	let turns = agent
		.run_dialog("second", &mut state, None)
		.await
		.expect("the next turn proceeds on the same history");
	assert!(!turns.is_empty());
	{
		let seen = provider.seen.lock().unwrap();
		assert_eq!(seen.len(), 2, "the second request must carry the same history");
		assert!(
			seen[1]
				.iter()
				.any(|message| message.role == Role::User
					&& message.content.contains("please also note")),
			"the injected user message must precede the next request"
		);
	}
	let loaded = session.load().expect("load after the next turn");
	assert_eq!(
		loaded
			.messages
			.iter()
			.filter(|entry| entry.message.role == "assistant")
			.count(),
		2,
		"both assistant turns stay in the durable log"
	);
	std::fs::remove_dir_all(dir).ok();
}

/// A drain-boundary interrupt persists the accepted steering and returns
/// without any TurnEnd. The host rebuilds its next request from the durable
/// branch (that is what the CLI's error-path reload does); that request must
/// align with the seed and carry the injected user message.
#[tokio::test]
async fn drain_interrupt_survives_a_host_reload() {
	let dir = temp_dir("drain-reload");
	let db = dir.join("sessions.db");
	let session = Arc::new(DurableSession::create(db.clone(), header("s15", &dir)).expect("create"));
	let provider = Arc::new(RecordingProvider { seen: Mutex::new(Vec::new()) });
	let provider_dyn: Arc<dyn ModelProvider> = provider.clone();
	let agent = AgentLoop::new(config(&dir), provider_dyn, ToolRegistry::new())
		.with_durable(Some(Arc::clone(&session) as Arc<dyn DurableBoundary>));
	let mut state = AgentState::default();
	let (tx, rx) = tokio::sync::mpsc::channel(4);
	tx.send(SteeringEvent::InjectMessage {
		parts: vec![ContentPart::text("steer note")],
		delivery_id: None,
	})
		.await
		.expect("queue injection");
	tx
		.send(SteeringEvent::InterruptWithReason(
			aragent::deadline::TIMEOUT_MESSAGE.to_string(),
		))
		.await
		.expect("queue interrupt");
	let result = agent.run_dialog("first", &mut state, Some(rx)).await;
	assert!(matches!(result, Err(AgentError::InterruptedReason(_))));
	assert!(
		provider.seen.lock().unwrap().is_empty(),
		"the drain aborts before any provider request"
	);
	drop(agent);
	drop(session);

	// The host's error path reloads and the next prompt replays the branch.
	let reopened = DurableSession::open(db, "s15", header("s15", &dir))
		.expect("reopen")
		.0;
	let loaded = reopened.load().expect("load persisted branch");
	let history = aragent::runtime::history_messages_from_entries(&loaded.messages)
		.expect("replay the reloaded branch");
	assert!(
		history
			.iter()
			.any(|message| message.role == Role::User && message.content.contains("steer note")),
		"the host reload must see the accepted steering row"
	);
	let provider_dyn: Arc<dyn ModelProvider> = provider.clone();
	let agent = AgentLoop::new(config(&dir), provider_dyn, ToolRegistry::new())
		.with_durable(Some(Arc::new(reopened) as Arc<dyn DurableBoundary>));
	let mut state = AgentState { messages: history, total_turns: 0 };
	let turns = agent
		.run_dialog("second", &mut state, None)
		.await
		.expect("the next turn must align with the durable branch");
	assert!(!turns.is_empty());
	{
		let seen = provider.seen.lock().unwrap();
		assert_eq!(seen.len(), 1, "exactly one provider request after the reload");
		assert!(
			seen[0]
				.iter()
				.any(|message| message.role == Role::User
					&& message.content.contains("steer note")),
			"the injected message must be in the next provider request"
		);
	}
	std::fs::remove_dir_all(dir).ok();
}

/// Start a dialog against a provider that never answers, interrupt it, and
/// return the store the loop journaled into.
async fn run_interrupted_stall(
	label: &str,
	id: &str,
	interrupt: SteeringEvent,
) -> (Arc<DurableSession>, PathBuf) {
	let dir = temp_dir(label);
	let db = dir.join("sessions.db");
	let session = Arc::new(DurableSession::create(db, header(id, &dir)).expect("create"));
	let started = Arc::new(tokio::sync::Notify::new());
	let provider = HangingProvider { started: Arc::clone(&started) };
	let agent = AgentLoop::new(config(&dir), Arc::new(provider), ToolRegistry::new())
		.with_durable(Some(Arc::clone(&session) as Arc<dyn DurableBoundary>));
	let mut state = AgentState::default();
	let (tx, rx) = tokio::sync::mpsc::channel(4);
	let run = tokio::spawn(async move { agent.run_dialog("stall", &mut state, Some(rx)).await });
	tokio::time::timeout(Duration::from_secs(5), started.notified())
		.await
		.expect("provider request must start");
	tx.send(interrupt).await.expect("send interrupt");
	let result = tokio::time::timeout(Duration::from_secs(5), run)
		.await
		.expect("the interrupt must stop the dialog")
		.expect("join dialog");
	assert!(matches!(result, Err(AgentError::Interrupted | AgentError::InterruptedReason(_))));
	(session, dir)
}

#[tokio::test]
async fn finish_execution_records_outcome_and_message_atomically() {
	let dir = temp_dir("atomic-finish");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-atomic", &dir)).expect("create");

	let call = ToolCall {
		id: "call-atomic-1".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let execution_id = session.begin_execution(&call).await.expect("begin");

	let result = ToolResult {
		tool_call_id: call.id.clone(),
		content: "atomic output".to_string(),
		is_error: false,
		terminate: false,
		details: None,
	};
	session
		.finish_execution(&execution_id, &call, &result)
		.await
		.expect("finish");

	// Both outcome and message are durable.
	let loaded = session.load().expect("load");
	let tool_entry = loaded
		.messages
		.iter()
		.find(|m| m.message.role == "toolResult")
		.expect("toolResult message must be present");
	assert_eq!(tool_entry.message.content.text(), "atomic output");
	let details = tool_entry.message.extra.get("details").expect("details");
	assert_eq!(details.get("executionId").and_then(Value::as_str), Some(execution_id.as_str()));

	// No unresolved intents or unmessaged outcomes.
	assert!(session.unresolved_intents().expect("unresolved").is_empty());
	assert!(session.executions_needing_recovery().expect("needing recovery").is_empty());

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn reopened_session_recovers_legacy_outcome_without_message() {
	let dir = temp_dir("legacy-recover");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-legacy", &dir)).expect("create");

	// Persist an assistant message calling tool "call-leg-1".
	let asst_msg = Message::assistant_with_tools(
		"calling tool",
		vec![ToolCall {
			id: "call-leg-1".to_string(),
			name: "effect".to_string(),
			arguments: json!({}),
		}],
	);
	session
		.persist_messages(&[Message::user("hi"), asst_msg])
		.await
		.expect("persist assistant");
	drop(session);

	// Simulate legacy crash: open store directly, record intent and outcome, but no message.
	let execution_id;
	{
		let mut store = SqliteStore::open(&db).expect("open store");
		execution_id = store
			.record_intent(NewIntent {
				session_id: "s-legacy".to_string(),
				branch_id: "s-legacy.main".to_string(),
				provider_call_id: "call-leg-1".to_string(),
				tool_name: "effect".to_string(),
				payload: json!({}),
			})
			.expect("record intent");
		store
			.record_outcome(
				&execution_id,
				json!({ "content": "legacy output", "isError": false }),
			)
			.expect("record outcome");
		// Verify 1 execution needing recovery.
		assert_eq!(store.executions_needing_recovery("s-legacy").expect("needing").len(), 1);
	}

	// Reopen session with DurableSession::open.
	let (reopened, loaded) =
		DurableSession::open(db, "s-legacy", header("s-legacy", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");

	// Verify full deserialization of recovered message:
	assert_eq!(loaded.messages.len(), 3);
	assert_eq!(loaded.branch_messages.len(), 3);

	let recovered_msg = loaded
		.branch_messages
		.iter()
		.find(|m| m.message.role == "toolResult")
		.expect("recovered toolResult message must be on branch");
	assert_eq!(recovered_msg.message.content.text(), "legacy output");
	assert_eq!(recovered_msg.message.tool_call_id.as_deref(), Some("call-leg-1"));
	assert_eq!(recovered_msg.message.tool_name.as_deref(), Some("effect"));
	assert_eq!(recovered_msg.message.is_error, Some(false));
	let details = recovered_msg.message.extra.get("details").expect("details");
	assert_eq!(details.get("executionId").and_then(Value::as_str), Some(execution_id.as_str()));
	assert_eq!(details.get("recovered").and_then(Value::as_bool), Some(true));

	// Replay / write boundary succeeds with the recovered turn!
	reopened
		.persist_messages(&[
			Message::user("hi"),
			Message::assistant_with_tools("calling tool", vec![ToolCall {
				id: "call-leg-1".to_string(),
				name: "effect".to_string(),
				arguments: json!({}),
			}]),
			Message::tool_with_status("call-leg-1", "effect", "legacy output", false),
			Message::assistant("next response"),
		])
		.await
		.expect("write boundary must succeed after recovery without dangling calls");

	// Reopening resolved it: no executions need recovery anymore.
	assert!(reopened.executions_needing_recovery().expect("needing").is_empty());
	assert!(reopened.unresolved_intents().expect("unresolved").is_empty());

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn finish_execution_is_idempotent_with_different_message_id() {
	let dir = temp_dir("atomic-idempotent");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-idem", &dir)).expect("create");

	let call = ToolCall {
		id: "call-idem-1".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};

	let asst = Message::assistant_with_tools("calling tool", vec![call.clone()]);
	session
		.persist_messages(&[Message::user("start"), asst.clone()])
		.await
		.expect("persist assistant");

	let execution_id = session.begin_execution(&call).await.expect("begin");

	let result = ToolResult {
		tool_call_id: call.id.clone(),
		content: "first output".to_string(),
		is_error: false,
		terminate: false,
		details: None,
	};

	// First finish:
	session
		.finish_execution(&execution_id, &call, &result)
		.await
		.expect("first finish");

	// Second finish on the live session WITHOUT intermediate load (intermediate load resets in-memory cursor):
	// to_tool_entry generates a fresh UUID for the message entry, but it must be an idempotent no-op!
	session
		.finish_execution(&execution_id, &call, &result)
		.await
		.expect("second finish must succeed idempotently on live cursor");

	// Сначала выполни следующую запись на живом курсоре (без промежуточного load!):
	session
		.persist_messages(&[
			Message::user("start"),
			asst,
			Message::tool_with_status("call-idem-1", "effect", "first output", false),
			Message::assistant("post-tool turn done"),
		])
		.await
		.expect("followup persist_messages on live hot cursor must succeed");

	// Затем проверяй цепочку:
	let loaded = session.load().expect("load");
	let tool_count = loaded
		.messages
		.iter()
		.filter(|m| m.message.role == "toolResult")
		.count();
	assert_eq!(tool_count, 1, "live duplicate finish must not append second toolResult message");
	assert_eq!(loaded.branch_messages.len(), 4, "User -> Asst -> ToolResult -> Asst");
	assert_eq!(loaded.branch_messages[0].message.role, "user");
	assert_eq!(loaded.branch_messages[1].message.role, "assistant");
	assert_eq!(loaded.branch_messages[2].message.role, "toolResult");
	assert_eq!(loaded.branch_messages[3].message.role, "assistant");
	assert_eq!(
		loaded.branch_messages[3].parent_id.as_deref(),
		Some(loaded.branch_messages[2].id.as_str()),
		"followup assistant must chain directly to the single tool result"
	);

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn reopened_session_skips_legacy_result_without_execution_id() {
	let dir = temp_dir("legacy-no-exec-id");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-leg-no-exec", &dir)).expect("create");

	let asst_msg = Message::assistant_with_tools(
		"calling legacy tool",
		vec![ToolCall {
			id: "call-leg-no-exec".to_string(),
			name: "effect".to_string(),
			arguments: json!({}),
		}],
	);
	session
		.persist_messages(&[Message::user("hi"), asst_msg])
		.await
		.expect("persist assistant");
	drop(session);

	// Simulate legacy session: toolResult is already in messages with matching toolCallId but NO details.executionId.
	// Executions row has terminal outcome.
	let execution_id;
	{
		let mut store = SqliteStore::open(&db).expect("open store");
		let branch = store.branch("s-leg-no-exec.main").expect("branch").expect("main branch");
		let asst_id = branch.leaf_message_id.expect("leaf");

		store
			.append_message(aragent::session_store::NewMessage {
				id: "msg-legacy-tool".to_string(),
				session_id: "s-leg-no-exec".to_string(),
				branch_id: "s-leg-no-exec.main".to_string(),
				parent_message_id: Some(asst_id),
				payload: json!({
					"type": "message",
					"id": "msg-legacy-tool",
					"parentId": "msg-u",
					"timestamp": "2026-11-07T00:00:00.000Z",
					"message": {
						"role": "toolResult",
						"toolCallId": "call-leg-no-exec",
						"toolName": "effect",
						"content": "legacy output",
						"isError": false,
						"timestamp": 123456789
					}
				}),
			})
			.expect("append legacy tool message");

		execution_id = store
			.record_intent(NewIntent {
				session_id: "s-leg-no-exec".to_string(),
				branch_id: "s-leg-no-exec.main".to_string(),
				provider_call_id: "call-leg-no-exec".to_string(),
				tool_name: "effect".to_string(),
				payload: json!({}),
			})
			.expect("record intent");
		store
			.record_outcome(
				&execution_id,
				json!({ "content": "legacy output", "isError": false }),
			)
			.expect("record outcome");

		// Crucial guarantee: execution is NOT marked as needing recovery because the legacy message exists!
		assert!(store.executions_needing_recovery("s-leg-no-exec").expect("needing").is_empty());
	}

	// Reopen session:
	let (reopened, loaded) =
		DurableSession::open(db, "s-leg-no-exec", header("s-leg-no-exec", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");

	// Exactly 3 messages (User, Assistant, Legacy ToolResult). No duplicate recovered message appended!
	assert_eq!(loaded.branch_messages.len(), 3);
	assert!(reopened.executions_needing_recovery().expect("needing").is_empty());

	// Replay / next turn write succeeds cleanly:
	reopened
		.persist_messages(&[
			Message::user("hi"),
			Message::assistant_with_tools("calling legacy tool", vec![ToolCall {
				id: "call-leg-no-exec".to_string(),
				name: "effect".to_string(),
				arguments: json!({}),
			}]),
			Message::tool_with_status("call-leg-no-exec", "effect", "legacy output", false),
			Message::assistant("next turn response"),
		])
		.await
		.expect("next turn must align cleanly with legacy message");

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn reopened_session_recovers_missing_sibling_tool_result_when_first_already_persisted() {
	let dir = temp_dir("sibling-leaf-recover");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-sibling", &dir)).expect("create");

	// Assistant calls two tools: call-A and call-B in batch.
	let asst_msg = Message::assistant_with_tools(
		"calling batch",
		vec![
			ToolCall {
				id: "call-A".to_string(),
				name: "effect".to_string(),
				arguments: json!({}),
			},
			ToolCall {
				id: "call-B".to_string(),
				name: "effect".to_string(),
				arguments: json!({}),
			},
		],
	);
	session
		.persist_messages(&[Message::user("run batch"), asst_msg])
		.await
		.expect("persist assistant");
	drop(session);

	let exec_b_id;
	{
		let mut store = SqliteStore::open(&db).expect("open store");
		let branch = store.branch("s-sibling.main").expect("branch").expect("main branch");
		let asst_id = branch.leaf_message_id.expect("leaf");

		let exec_a = store
			.record_intent(NewIntent {
				session_id: "s-sibling".to_string(),
				branch_id: "s-sibling.main".to_string(),
				provider_call_id: "call-A".to_string(),
				tool_name: "effect".to_string(),
				payload: json!({}),
			})
			.expect("intent A");

		exec_b_id = store
			.record_intent(NewIntent {
				session_id: "s-sibling".to_string(),
				branch_id: "s-sibling.main".to_string(),
				provider_call_id: "call-B".to_string(),
				tool_name: "effect".to_string(),
				payload: json!({}),
			})
			.expect("intent B");

		// Tool A finished and its message was appended:
		store
			.record_outcome_with_message(
				&exec_a,
				json!({ "content": "output A", "isError": false }),
				aragent::session_store::NewMessage {
					id: "msg-tool-A".to_string(),
					session_id: "s-sibling".to_string(),
					branch_id: "s-sibling.main".to_string(),
					parent_message_id: Some(asst_id.clone()),
					payload: json!({
						"type": "message",
						"id": "msg-tool-A",
						"parentId": asst_id,
						"timestamp": "2026-11-07T00:00:00.000Z",
						"message": {
							"role": "toolResult",
							"toolCallId": "call-A",
							"toolName": "effect",
							"content": "output A",
							"isError": false,
							"timestamp": 1000,
							"details": { "executionId": exec_a }
						}
					}),
				},
			)
			.expect("record outcome A with message");

		// Tool B recorded outcome, but crash happened before its message was appended:
		store
			.record_outcome(
				&exec_b_id,
				json!({ "content": "output B", "isError": false }),
			)
			.expect("record outcome B");

		// Only B needs recovery:
		let needing = store.executions_needing_recovery("s-sibling").expect("needing");
		assert_eq!(needing.len(), 1);
		assert_eq!(needing[0].execution_id, exec_b_id);
	}

	// Reopen session:
	let (reopened, loaded) =
		DurableSession::open(db, "s-sibling", header("s-sibling", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");

	// Exactly 4 messages on branch: User, Assistant, ToolResult A, ToolResult B (recovered)!
	assert_eq!(loaded.branch_messages.len(), 4);
	assert_eq!(loaded.branch_messages[2].id, "msg-tool-A");
	assert_eq!(loaded.branch_messages[2].message.content.text(), "output A");

	let recovered_b = &loaded.branch_messages[3];
	assert_eq!(recovered_b.message.role, "toolResult");
	assert_eq!(recovered_b.message.tool_call_id.as_deref(), Some("call-B"));
	assert_eq!(recovered_b.message.content.text(), "output B");
	assert_eq!(recovered_b.parent_id.as_deref(), Some("msg-tool-A"), "recovered B must chain to sibling leaf A");
	let details_b = recovered_b.message.extra.get("details").expect("details");
	assert_eq!(details_b.get("executionId").and_then(Value::as_str), Some(exec_b_id.as_str()));
	assert_eq!(details_b.get("recovered").and_then(Value::as_bool), Some(true));

	// Reopening resolved B:
	assert!(reopened.executions_needing_recovery().expect("needing").is_empty());

	// Next turn write boundary succeeds:
	reopened
		.persist_messages(&[
			Message::user("run batch"),
			Message::assistant_with_tools("calling batch", vec![
				ToolCall { id: "call-A".to_string(), name: "effect".to_string(), arguments: json!({}) },
				ToolCall { id: "call-B".to_string(), name: "effect".to_string(), arguments: json!({}) },
			]),
			Message::tool_with_status("call-A", "effect", "output A", false),
			Message::tool_with_status("call-B", "effect", "output B", false),
			Message::assistant("batch done"),
		])
		.await
		.expect("next turn must align cleanly with recovered sibling B");

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn reopened_session_recovers_multiple_batch_tool_results_across_sibling_leaves() {
	let dir = temp_dir("multi-recover");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-multi", &dir)).expect("create");

	let asst_msg = Message::assistant_with_tools(
		"calling batch multi",
		vec![
			ToolCall { id: "call-M1".to_string(), name: "effect".to_string(), arguments: json!({}) },
			ToolCall { id: "call-M2".to_string(), name: "effect".to_string(), arguments: json!({}) },
		],
	);
	session
		.persist_messages(&[Message::user("run multi"), asst_msg])
		.await
		.expect("persist assistant");
	drop(session);

	let (exec_1, exec_2);
	{
		let mut store = SqliteStore::open(&db).expect("open store");
		exec_1 = store
			.record_intent(NewIntent {
				session_id: "s-multi".to_string(),
				branch_id: "s-multi.main".to_string(),
				provider_call_id: "call-M1".to_string(),
				tool_name: "effect".to_string(),
				payload: json!({}),
			})
			.expect("intent 1");
		exec_2 = store
			.record_intent(NewIntent {
				session_id: "s-multi".to_string(),
				branch_id: "s-multi.main".to_string(),
				provider_call_id: "call-M2".to_string(),
				tool_name: "effect".to_string(),
				payload: json!({}),
			})
			.expect("intent 2");

		// Both recorded outcomes in SQLite, neither appended message before crash:
		store
			.record_outcome(&exec_1, json!({ "content": "out 1", "isError": false }))
			.expect("outcome 1");
		store
			.record_outcome(&exec_2, json!({ "content": "out 2", "isError": false }))
			.expect("outcome 2");

		assert_eq!(store.executions_needing_recovery("s-multi").expect("needing").len(), 2);
	}

	// Reopen session:
	let (reopened, loaded) =
		DurableSession::open(db, "s-multi", header("s-multi", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");

	// Both tool results recovered in chain!
	assert_eq!(loaded.branch_messages.len(), 4);
	let rec_1 = &loaded.branch_messages[2];
	let rec_2 = &loaded.branch_messages[3];

	assert_eq!(rec_1.message.tool_call_id.as_deref(), Some("call-M1"));
	assert_eq!(rec_1.message.content.text(), "out 1");

	assert_eq!(rec_2.message.tool_call_id.as_deref(), Some("call-M2"));
	assert_eq!(rec_2.message.content.text(), "out 2");
	assert_eq!(rec_2.parent_id.as_deref(), Some(rec_1.id.as_str()), "M2 must chain to sibling M1");

	assert!(reopened.executions_needing_recovery().expect("needing").is_empty());

	// Next turn write boundary succeeds:
	reopened
		.persist_messages(&[
			Message::user("run multi"),
			Message::assistant_with_tools("calling batch multi", vec![
				ToolCall { id: "call-M1".to_string(), name: "effect".to_string(), arguments: json!({}) },
				ToolCall { id: "call-M2".to_string(), name: "effect".to_string(), arguments: json!({}) },
			]),
			Message::tool_with_status("call-M1", "effect", "out 1", false),
			Message::tool_with_status("call-M2", "effect", "out 2", false),
			Message::assistant("multi done"),
		])
		.await
		.expect("next turn must align cleanly with both recovered siblings");

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn finish_execution_validates_call_id_linkage() {
	let dir = temp_dir("call-id-link");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-link", &dir)).expect("create");

	let call = ToolCall {
		id: "call-correct".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let execution_id = session.begin_execution(&call).await.expect("begin");

	// Finish with mismatched provider call ID
	let wrong_call = ToolCall {
		id: "call-WRONG".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let result = ToolResult {
		tool_call_id: "call-WRONG".to_string(),
		content: "out".to_string(),
		is_error: false,
		terminate: false,
		details: None,
	};
	let err = session
		.finish_execution(&execution_id, &wrong_call, &result)
		.await
		.expect_err("mismatched call ID must fail validation");
	assert!(err.to_string().contains("call id"));

	// Neither outcome nor message committed
	assert_eq!(session.execution(&execution_id).expect("exec").unwrap().outcome, None);
	assert_eq!(session.unresolved_intents().expect("unresolved").len(), 1);

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn ownership_gated_recovery_writes_interrupted_and_keeps_intent_open() {
	let dir = temp_dir("fail-closed");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-fail", &dir)).expect("create");

	let asst_msg = Message::assistant_with_tools(
		"calling tool",
		vec![ToolCall {
			id: "call-dangling".to_string(),
			name: "effect".to_string(),
			arguments: json!({}),
		}],
	);
	session
		.persist_messages(&[Message::user("hi"), asst_msg])
		.await
		.expect("persist assistant");

	let call = ToolCall {
		id: "call-dangling".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let execution_id = session.begin_execution(&call).await.expect("begin");
	drop(session);

	let interrupted = "Execution interrupted; outcome unknown; not retried.";
	// Exclusive lease open recovers once; intent stays open (no outcome).
	let (reopened, loaded) =
		DurableSession::open(db.clone(), "s-fail", header("s-fail", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded");
	{
		let store = SqliteStore::open(&db).expect("store");
		assert_eq!(store.outcome(&execution_id).expect("outcome"), None);
	}

	let unresolved = reopened.unresolved_intents().expect("unresolved");
	assert_eq!(unresolved.len(), 1);
	assert_eq!(unresolved[0].execution_id, execution_id);

	let tool_results: Vec<_> = loaded
		.branch_messages
		.iter()
		.filter(|entry| entry.message.role == "toolResult")
		.collect();
	assert_eq!(tool_results.len(), 1);
	assert_eq!(tool_results[0].message.tool_call_id.as_deref(), Some("call-dangling"));
	assert_eq!(tool_results[0].message.content.text(), interrupted);

	reopened
		.persist_messages(&[
			Message::user("hi"),
			Message::assistant_with_tools("calling tool", vec![ToolCall {
				id: "call-dangling".to_string(),
				name: "effect".to_string(),
				arguments: json!({}),
			}]),
			Message::tool_with_status("call-dangling", "effect", interrupted, true),
			Message::assistant("next turn"),
		])
		.await
		.expect("interrupted recovery must permit resume");

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn ownership_gated_recovery_is_session_scoped_and_idempotent() {
	let dir = temp_dir("unresolved-interrupted");
	let db = dir.join("sessions.db");
	let session =
		DurableSession::create(db.clone(), header("s-unresolved", &dir)).expect("create");

	let asst_msg = Message::assistant_with_tools(
		"calling tool",
		vec![ToolCall {
			id: "call-unresolved".to_string(),
			name: "effect".to_string(),
			arguments: json!({}),
		}],
	);
	session
		.persist_messages(&[Message::user("hi"), asst_msg])
		.await
		.expect("persist assistant");
	let call = ToolCall {
		id: "call-unresolved".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let execution_id = session.begin_execution(&call).await.expect("begin");
	drop(session);

	{
		let _other = DurableSession::create(db.clone(), header("s-other", &dir)).expect("other");
	}

	let interrupted = "Execution interrupted; outcome unknown; not retried.";
	let (reopened, loaded) = DurableSession::open(
		db.clone(),
		"s-unresolved",
		header("s-unresolved", &dir),
	)
	.expect("reopen");
	let loaded = loaded.expect("loaded session");
	let recovered_id = {
		let mut store = SqliteStore::open(&db).expect("store");
		assert_eq!(store.recover_unresolved_intents("s-unresolved").expect("idempotent"), 0);
		assert!(
			store
				.session_messages("s-other")
				.expect("other messages")
				.is_empty(),
			"foreign session must not receive recovered toolResult"
		);
		store
			.branch("s-unresolved.main")
			.expect("branch")
			.expect("main")
			.leaf_message_id
			.expect("leaf")
	};

	let tool_results: Vec<_> = loaded
		.branch_messages
		.iter()
		.filter(|entry| entry.message.role == "toolResult")
		.collect();
	assert_eq!(tool_results.len(), 1);
	assert_eq!(tool_results[0].id, recovered_id);
	assert_eq!(tool_results[0].message.tool_call_id.as_deref(), Some("call-unresolved"));
	assert_eq!(tool_results[0].message.tool_name.as_deref(), Some("effect"));
	assert_eq!(tool_results[0].message.is_error, Some(true));
	assert_eq!(tool_results[0].message.content.text(), interrupted);

	let unresolved = reopened.unresolved_intents().expect("unresolved");
	assert_eq!(unresolved.len(), 1);
	assert_eq!(unresolved[0].execution_id, execution_id);
	assert_eq!(unresolved[0].session_id, "s-unresolved");
	assert_eq!(unresolved[0].provider_call_id, "call-unresolved");
	assert!(
		reopened
			.execution(&execution_id)
			.expect("execution")
			.expect("row")
			.outcome
			.is_none()
	);
	assert!(reopened.executions_needing_recovery().expect("needing").is_empty());

	drop(reopened);

	let (again, loaded_again) = DurableSession::open(
		db.clone(),
		"s-unresolved",
		header("s-unresolved", &dir),
	)
	.expect("second reopen");
	let loaded_again = loaded_again.expect("loaded again");
	assert_eq!(
		loaded_again
			.branch_messages
			.iter()
			.filter(|entry| entry.message.role == "toolResult")
			.count(),
		1
	);
	assert_eq!(again.unresolved_intents().expect("unresolved again").len(), 1);

	std::fs::remove_dir_all(dir).ok();
}


/// R10: an interrupted effect stays unresolved across recovery and a later
/// turn. The host may retry the prompt, but the runtime must never invent an
/// outcome, re-run the tool, or duplicate the synthetic interrupted result.
#[tokio::test]
async fn unresolved_effect_survives_a_later_turn_without_auto_retry() {
	let dir = temp_dir("r10-no-auto-retry");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-r10", &dir)).expect("create");
	let call = ToolCall {
		id: "call-r10".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	session
		.persist_messages(&[
			Message::user("run the effect"),
			Message::assistant_with_tools("calling effect", vec![call.clone()]),
		])
		.await
		.expect("persist interrupted turn");
	let execution_id = session.begin_execution(&call).await.expect("intent");
	drop(session);

	let (reopened, _loaded) =
		DurableSession::open(db.clone(), "s-r10", header("s-r10", &dir)).expect("reopen");
	let unresolved = reopened.unresolved_intents().expect("unresolved");
	assert_eq!(unresolved.len(), 1);
	assert_eq!(unresolved[0].execution_id, execution_id);

	// The host starts a later turn from the recovered branch. The synthetic
	// interrupted tool result is history, not a durable outcome.
	let interrupted = "Execution interrupted; outcome unknown; not retried.";
	reopened
		.persist_messages(&[
			Message::user("run the effect"),
			Message::assistant_with_tools("calling effect", vec![call]),
			Message::tool_with_status("call-r10", "effect", interrupted, true),
			Message::assistant("next answer"),
		])
		.await
		.expect("later turn must persist over the recovered history");

	let unresolved = reopened.unresolved_intents().expect("unresolved after next turn");
	assert_eq!(unresolved.len(), 1, "a later turn must not resolve the effect");
	assert!(
		reopened
			.execution(&execution_id)
			.expect("execution")
			.expect("row")
			.outcome
			.is_none(),
		"no outcome may be invented for an unconfirmed effect"
	);
	drop(reopened);

	let (again, loaded_again) =
		DurableSession::open(db.clone(), "s-r10", header("s-r10", &dir)).expect("reopen again");
	let loaded_again = loaded_again.expect("loaded");
	assert_eq!(
		loaded_again
			.branch_messages
			.iter()
			.filter(|entry| entry.message.role == "toolResult")
			.count(),
		1,
		"recovery must not duplicate or replay the interrupted result"
	);
	assert_eq!(again.unresolved_intents().expect("unresolved again").len(), 1);

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn reopen_with_missing_intent_refuses_dangling_replay_and_creates_no_execution() {
	let dir = temp_dir("missing-intent");
	let db = dir.join("sessions.db");
	let session =
		DurableSession::create(db.clone(), header("s-missing", &dir)).expect("create");

	// Crash window: assistant tool call persisted, intent never admitted.
	let asst_msg = Message::assistant_with_tools(
		"calling tool",
		vec![ToolCall {
			id: "call-missing".to_string(),
			name: "effect".to_string(),
			arguments: json!({}),
		}],
	);
	session
		.persist_messages(&[Message::user("hi"), asst_msg])
		.await
		.expect("persist assistant");
	drop(session);

	let execution_count = |path: &std::path::Path| -> i64 {
		let conn = rusqlite::Connection::open(path).expect("open raw sqlite");
		conn.query_row("SELECT COUNT(*) FROM executions", [], |row| row.get(0))
			.expect("count executions")
	};
	assert_eq!(execution_count(&db), 0, "no intent row may exist before reopen");

	let (reopened, loaded) =
		DurableSession::open(db.clone(), "s-missing", header("s-missing", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");

	// Missing intent is invisible to the executions table.
	assert!(
		reopened.unresolved_intents().expect("unresolved").is_empty(),
		"no intent row means unresolved_intents stays empty"
	);
	assert!(
		reopened.executions_needing_recovery().expect("needing").is_empty(),
		"no outcome means nothing needs recovery"
	);
	assert_eq!(loaded.branch_messages.len(), 2);

	// Raw read stays available.
	let before = reopened.load().expect("raw read of branch must stay available");
	assert_eq!(before.branch_messages.len(), 2);

	// Write/replay still fail closed on the dangling call — same refusal as unresolved intent.
	let err = reopened
		.persist_messages(&[Message::user("next turn")])
		.await
		.expect_err("write boundary must fail closed on missing-intent dangling call");
	assert!(
		err.to_string().contains("dangling tool call call-missing"),
		"error must cite the orphan call: {err}"
	);

	assert_eq!(
		reopened.load().expect("read after refuse").branch_messages.len(),
		2,
		"refused write must not append rows"
	);

	// Refusal is sticky: another write hits the same dangling seed error.
	let err_again = reopened
		.persist_messages(&[Message::user("retry turn")])
		.await
		.expect_err("second write must keep failing closed");
	assert!(
		err_again.to_string().contains("dangling tool call call-missing"),
		"second refuse must cite the same orphan call: {err_again}"
	);
	assert_eq!(
		reopened.load().expect("read after second refuse").branch_messages.len(),
		2,
		"second refused write must not append rows"
	);

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn ownership_gated_recovery_fails_closed_on_duplicate_call_ids() {
	let dir = temp_dir("dup-call-ids");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-dup", &dir)).expect("create");

	let asst_msg = Message::assistant_with_tools(
		"duplicate ids",
		vec![
			ToolCall {
				id: "dup".to_string(),
				name: "effect".to_string(),
				arguments: json!({}),
			},
			ToolCall {
				id: "dup".to_string(),
				name: "effect".to_string(),
				arguments: json!({}),
			},
		],
	);
	session
		.persist_messages(&[Message::user("hi"), asst_msg])
		.await
		.expect("persist assistant");
	let call = ToolCall {
		id: "dup".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let _execution_id = session.begin_execution(&call).await.expect("begin");
	drop(session);

	// Exclusive open recovers on lease; ambiguous trailing batch fails closed and
	// aborts the writer open (no synthetic toolResult written).
	let err = DurableSession::open(db.clone(), "s-dup", header("s-dup", &dir))
		.expect_err("ambiguous trailing batch must fail closed on exclusive open");
	assert!(
		err.to_string().contains("ambiguous duplicate toolCallId"),
		"{err}"
	);
	let store = SqliteStore::open(&db).expect("store");
	assert_eq!(store.branch_messages("s-dup.main").expect("msgs").len(), 2);
	assert_eq!(store.unresolved_intents("s-dup").expect("unresolved").len(), 1);

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn reopen_known_denial_result_is_left_unchanged() {
	let dir = temp_dir("known-denial");
	let db = dir.join("sessions.db");
	let session =
		DurableSession::create(db.clone(), header("s-denied", &dir)).expect("create");

	let asst_msg = Message::assistant_with_tools(
		"calling tool",
		vec![ToolCall {
			id: "call-denied".to_string(),
			name: "effect".to_string(),
			arguments: json!({}),
		}],
	);
	session
		.persist_messages(&[
			Message::user("hi"),
			asst_msg,
			Message::tool_with_status(
				"call-denied",
				"effect",
				"Tool execution denied: approval denied for effect",
				true,
			),
		])
		.await
		.expect("persist denial");
	drop(session);

	{
		let mut store = SqliteStore::open(&db).expect("store");
		assert_eq!(store.recover_unresolved_intents("s-denied").expect("recover"), 0);
	}

	let (reopened, loaded) =
		DurableSession::open(db, "s-denied", header("s-denied", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded");
	assert!(reopened.unresolved_intents().expect("unresolved").is_empty());
	assert_eq!(loaded.branch_messages.len(), 3);
	let tool = loaded
		.branch_messages
		.iter()
		.find(|entry| entry.message.role == "toolResult")
		.expect("denial result");
	assert_eq!(tool.message.tool_call_id.as_deref(), Some("call-denied"));
	assert!(tool.message.content.text().contains("approval denied"));
	assert_eq!(tool.message.is_error, Some(true));

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn ownership_gated_recovery_refuses_reused_call_id_with_earlier_unresolved() {
	let dir = temp_dir("reused-call-id");
	let db = dir.join("sessions.db");
	let session =
		DurableSession::create(db.clone(), header("s-reuse", &dir)).expect("create");

	let old_asst = Message::assistant_with_tools(
		"old call",
		vec![ToolCall {
			id: "shared".to_string(),
			name: "effect".to_string(),
			arguments: json!({}),
		}],
	);
	session
		.persist_messages(&[Message::user("first"), old_asst])
		.await
		.expect("persist old");
	let old_call = ToolCall {
		id: "shared".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let old_exec = session.begin_execution(&old_call).await.expect("old intent");
	drop(session);

	{
		let mut store = SqliteStore::open(&db).expect("raw");
		let branch = store.branch("s-reuse.main").expect("branch").expect("main");
		let leaf = branch.leaf_message_id.expect("leaf");
		store
			.append_message(aragent::session_store::NewMessage {
				id: "m-user-next".to_string(),
				session_id: "s-reuse".to_string(),
				branch_id: "s-reuse.main".to_string(),
				parent_message_id: Some(leaf.clone()),
				payload: json!({
					"type": "message",
					"id": "m-user-next",
					"parentId": leaf,
					"timestamp": "2026-11-09T00:00:00.000Z",
					"message": { "role": "user", "content": "continue" }
				}),
			})
			.expect("user next");
		store
			.append_message(aragent::session_store::NewMessage {
				id: "m-new-asst".to_string(),
				session_id: "s-reuse".to_string(),
				branch_id: "s-reuse.main".to_string(),
				parent_message_id: Some("m-user-next".to_string()),
				payload: json!({
					"type": "message",
					"id": "m-new-asst",
					"parentId": "m-user-next",
					"timestamp": "2026-11-09T00:00:01.000Z",
					"message": {
						"role": "assistant",
						"content": [{
							"type": "toolCall",
							"id": "shared",
							"name": "effect",
							"arguments": {}
						}]
					}
				}),
			})
			.expect("new asst");

		let err = store
			.recover_unresolved_intents("s-reuse")
			.expect_err("reused provider id must fail closed");
		assert!(
			err.to_string().contains("not uniquely attributable"),
			"{err}"
		);
		assert!(
			store
				.branch_messages("s-reuse.main")
				.expect("msgs")
				.iter()
				.all(|m| m.payload["message"]["role"] != "toolResult"),
			"no synthetic result for missing-intent reuse"
		);
		assert_eq!(store.unresolved_intents("s-reuse").expect("unresolved").len(), 1);
		assert_eq!(store.outcome(&old_exec).expect("outcome"), None);
	}

	std::fs::remove_dir_all(dir).ok();
}




#[tokio::test]
async fn multiple_outcomes_keep_distinct_execution_ids_and_call_ids() {
	let dir = temp_dir("multi-exec-ids");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-multi-ids", &dir)).expect("create");

	let call1 = ToolCall {
		id: "call-1".to_string(),
		name: "effect".to_string(),
		arguments: json!({"n": 1}),
	};
	let call2 = ToolCall {
		id: "call-2".to_string(),
		name: "effect".to_string(),
		arguments: json!({"n": 2}),
	};

	let asst = Message::assistant_with_tools("calling two", vec![call1.clone(), call2.clone()]);
	session
		.persist_messages(&[Message::user("go"), asst.clone()])
		.await
		.expect("persist asst");

	let exec1 = session.begin_execution(&call1).await.expect("begin 1");
	let exec2 = session.begin_execution(&call2).await.expect("begin 2");
	assert_ne!(exec1, exec2, "execution IDs must be distinct");

	let res1 = ToolResult {
		tool_call_id: "call-1".to_string(),
		content: "result 1".to_string(),
		is_error: false,
		terminate: false,
		details: None,
	};
	let res2 = ToolResult {
		tool_call_id: "call-2".to_string(),
		content: "result 2".to_string(),
		is_error: false,
		terminate: false,
		details: None,
	};

	// Cross-finishing exec1 with call2 must be rejected by validation
	let bad_finish = session.finish_execution(&exec1, &call2, &res2).await;
	assert!(bad_finish.is_err(), "cross-finishing exec1 with call2 must be rejected");

	// Finish exec1 with call1
	session.finish_execution(&exec1, &call1, &res1).await.expect("finish 1");
	// Finish exec2 with call2
	session.finish_execution(&exec2, &call2, &res2).await.expect("finish 2");

	// Perform next write on live hot cursor:
	session
		.persist_messages(&[
			Message::user("go"),
			asst,
			Message::tool_with_status("call-1", "effect", "result 1", false),
			Message::tool_with_status("call-2", "effect", "result 2", false),
			Message::assistant("both done"),
		])
		.await
		.expect("persist batch on hot cursor");

	// Verify chain and executionId mapping
	let loaded = session.load().expect("load");
	let tool_entries: Vec<_> = loaded
		.messages
		.iter()
		.filter(|m| m.message.role == "toolResult")
		.collect();
	assert_eq!(tool_entries.len(), 2);

	let entry1 = tool_entries.iter().find(|m| m.message.tool_call_id.as_deref() == Some("call-1")).expect("tool 1");
	let entry2 = tool_entries.iter().find(|m| m.message.tool_call_id.as_deref() == Some("call-2")).expect("tool 2");

	let eid1 = entry1.message.extra.get("details").and_then(|d| d.get("executionId")).and_then(Value::as_str);
	let eid2 = entry2.message.extra.get("details").and_then(|d| d.get("executionId")).and_then(Value::as_str);

	assert_eq!(eid1, Some(exec1.as_str()));
	assert_eq!(eid2, Some(exec2.as_str()));
	assert_ne!(eid1, eid2);

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn reopened_session_with_compaction_recovers_unmessaged_outcome_and_preserves_context() {
	let dir = temp_dir("compact-crash-recover");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-comp", &dir)).expect("create");

	// 1. Initial turns before compaction
	let original = vec![Message::user("first turn"), Message::assistant("first answer")];
	session.persist_messages(&original).await.expect("persist original");

	// 2. Compaction: retained tail is assistant("first answer") with a user-role notice
	let mut notice = Message::user(format!(
		"{}1 earlier turn(s) were pruned to fit the context limit]",
		pi_agent::compaction::COMPACTION_NOTICE_PREFIX
	));
	notice.custom_type = Some(pi_agent::compaction::COMPACTION_NOTICE_CUSTOM_TYPE.to_string());
	let compacted = vec![notice.clone(), Message::assistant("first answer")];
	let report = pi_agent::CompactionReport { old_len: 2, leading_system: 0, kept_from: 1, kept_at: 1 };
	session.compacted(&compacted, &report).await.expect("compacted");
	session.persist_messages(&compacted).await.expect("persist compacted");
	// 3. New assistant turn with a tool call after compaction
	let call = ToolCall {
		id: "call-compact-1".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let asst_tool = Message::assistant_with_tools("calling tool after compaction", vec![call.clone()]);
	let conversation_with_tool = vec![
		notice.clone(),
		Message::assistant("first answer"),
		Message::user("trigger tool"),
		asst_tool.clone(),
	];
	session.persist_messages(&conversation_with_tool).await.expect("persist conversation with tool");

	// 4. Begin execution
	let execution_id = session.begin_execution(&call).await.expect("begin");
	drop(session);

	// 5. Simulate pre-atomic / legacy crash: outcome is recorded in SQLite executions, but no toolResult message on branch
	{
		let mut store = SqliteStore::open(&db).expect("open store");
		store
			.record_outcome(
				&execution_id,
				json!({ "content": "compact effect output", "isError": false }),
			)
			.expect("record outcome");
		assert_eq!(store.executions_needing_recovery("s-comp").expect("needing").len(), 1);
	}

	// 6. Reopen session: load_parts runs recover_unmessaged_outcomes, which inserts message AND updates durableProjection.kept atomically!
	let (reopened, loaded) =
		DurableSession::open(db, "s-comp", header("s-comp", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");

	// Verify recovered message was inserted
	let recovered_msg = loaded
		.branch_messages
		.iter()
		.find(|m| m.message.role == "toolResult")
		.expect("recovered toolResult message must be present");
	assert_eq!(recovered_msg.message.content.text(), "compact effect output");
	let rec_id = recovered_msg.id.clone();

	// Verify durableProjection.kept was ATOMICALLY UPDATED to include the recovered message ID
	let projection = loaded.projection.expect("session must have durableProjection");
	assert!(
		projection.kept.contains(&rec_id),
		"durableProjection.kept must contain the recovered message ID {rec_id}, got: {:?}",
		projection.kept
	);

	// 7. Replay / next turn write boundary on reopened session must succeed without losing context!
	let next_turn = vec![
		notice,
		Message::assistant("first answer"),
		Message::user("trigger tool"),
		asst_tool,
		Message::tool_with_status("call-compact-1", "effect", "compact effect output", false),
		Message::assistant("final answer after tool"),
	];
	reopened
		.persist_messages(&next_turn)
		.await
		.expect("write boundary after compaction recovery must align and succeed");

	let final_loaded = reopened.load().expect("load final");
	let final_proj = final_loaded.projection.expect("final projection");
	assert!(final_proj.kept.contains(&rec_id));

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn reopened_session_with_compaction_backfills_unprojected_branch_suffix() {
	let dir = temp_dir("compact-backfill");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-backfill", &dir)).expect("create");

	let mut notice = Message::user(format!(
		"{}1 earlier turn(s) were pruned to fit the context limit]",
		pi_agent::compaction::COMPACTION_NOTICE_PREFIX
	));
	notice.custom_type = Some(pi_agent::compaction::COMPACTION_NOTICE_CUSTOM_TYPE.to_string());
	let original = vec![Message::user("first turn"), Message::assistant("first answer")];
	session.persist_messages(&original).await.expect("persist original");

	let compacted = vec![notice.clone(), Message::assistant("first answer")];
	let report = pi_agent::CompactionReport { old_len: 2, leading_system: 0, kept_from: 1, kept_at: 1 };
	session.compacted(&compacted, &report).await.expect("compacted");
	session.persist_messages(&compacted).await.expect("persist compacted");

	let call = ToolCall {
		id: "call-backfill-1".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let asst_tool = Message::assistant_with_tools("calling tool", vec![call.clone()]);
	session
		.persist_messages(&[
			notice.clone(),
			Message::assistant("first answer"),
			Message::user("do tool"),
			asst_tool.clone(),
		])
		.await
		.expect("persist asst with tool");

	let execution_id = session.begin_execution(&call).await.expect("begin");
	let result = ToolResult {
		tool_call_id: call.id.clone(),
		content: "backfill tool output".to_string(),
		is_error: false,
		terminate: false,
		details: None,
	};
	session
		.finish_execution(&execution_id, &call, &result)
		.await
		.expect("finish");
	drop(session);

	// Simulate legacy crash state: tool result message is in SQLite `messages`,
	// but its ID is missing from `durableProjection.kept`.
	let tool_msg_id;
	{
		let mut store = SqliteStore::open(&db).expect("open store");
		let branch = store.branch("s-backfill.main").expect("branch").expect("main branch");
		tool_msg_id = branch.leaf_message_id.expect("toolResult leaf");

		// Strip tool_msg_id from durableProjection.kept in sessions.payload_json:
		let mut payload = store.session("s-backfill").expect("session").expect("s-backfill").payload;
		let kept_arr = payload
			.get_mut("durableProjection")
			.and_then(|p| p.get_mut("kept"))
			.and_then(Value::as_array_mut)
			.expect("kept array");
		kept_arr.retain(|id| id.as_str() != Some(&tool_msg_id));
		store.update_session_payload("s-backfill", payload).expect("update payload");

		// Verify it is missing:
		let payload_check = store.session("s-backfill").expect("session").expect("s-backfill").payload;
		let kept_check = payload_check["durableProjection"]["kept"].as_array().expect("kept");
		assert!(!kept_check.iter().any(|v| v.as_str() == Some(&tool_msg_id)));
	}

	// Reopen session: load_parts calls reconcile_durable_projection which safely backfills the suffix!
	let (reopened, loaded) =
		DurableSession::open(db, "s-backfill", header("s-backfill", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");

	let projection = loaded.projection.expect("projection");
	assert!(
		projection.kept.contains(&tool_msg_id),
		"reconcile_durable_projection must backfill tool_msg_id into projection.kept"
	);

	// Next turn write boundary succeeds without dropping the tool result from context:
	let next_turn = vec![
		notice,
		Message::assistant("first answer"),
		Message::user("do tool"),
		asst_tool,
		Message::tool_with_status("call-backfill-1", "effect", "backfill tool output", false),
		Message::assistant("final response"),
	];
	reopened
		.persist_messages(&next_turn)
		.await
		.expect("next turn must align cleanly with reconciled projection suffix");

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn reopened_session_with_diverged_projection_fails_closed_and_preserves_header() {
	let dir = temp_dir("compact-corrupt-branch");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-corrupt", &dir)).expect("create");

	let original = vec![Message::user("first"), Message::assistant("first answer")];
	session.persist_messages(&original).await.expect("persist");
	drop(session);

	// Invalidate durableProjection.kept with an ID completely absent from the active branch (legacy branch cut crash state):
	{
		let mut store = SqliteStore::open(&db).expect("open store");
		let mut payload = store.session("s-corrupt").expect("session").expect("s-corrupt").payload;
		payload.as_object_mut().unwrap().insert(
			"durableProjection".to_string(),
			json!({
				"kept": ["msg-nonexistent-unrelated-branch"],
				"synthetic": []
			}),
		);
		store.update_session_payload("s-corrupt", payload).expect("update payload");
	}

	// A diverged projection must fail closed on open instead of silently falling back
	// to the raw branch or discarding the stored header.
	let error = DurableSession::open(db.clone(), "s-corrupt", header("s-corrupt", &dir))
		.expect_err("diverged projection must fail closed");
	assert!(matches!(error, StoreError::Corrupt(_)), "unexpected error: {error}");

	let store = SqliteStore::open(&db).expect("open store");
	let payload = store.session("s-corrupt").expect("session").expect("s-corrupt").payload;
	assert_eq!(
		payload["durableProjection"]["kept"],
		json!(["msg-nonexistent-unrelated-branch"]),
		"failed open must preserve the stored header"
	);
	let branch_messages = store.branch_messages("s-corrupt.main").expect("branch messages");
	assert_eq!(branch_messages.len(), 2, "branch history remains readable after the failed open");

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn branch_cut_via_append_entry_clears_projection_in_sqlite_and_in_memory() {
	let dir = temp_dir("branch-cut-proj");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-cut", &dir)).expect("create");
	let original = vec![Message::user("first turn"), Message::assistant("first answer")];
	session.persist_messages(&original).await.expect("persist original");

	let notice = Message::system(format!(
		"{}1 earlier turn(s) were pruned to fit the context limit]",
		pi_agent::compaction::COMPACTION_NOTICE_PREFIX
	));
	let compacted = vec![notice, Message::assistant("first answer")];
	let report = pi_agent::CompactionReport { old_len: 2, leading_system: 0, kept_from: 1, kept_at: 1 };
	session.compacted(&compacted, &report).await.expect("compacted");
	session.persist_messages(&compacted).await.expect("persist compacted");
	let loaded_before = session.load().expect("load");
	assert!(loaded_before.projection.is_some());
	let parent_id = loaded_before.leaf.clone();

	// Perform branch cut via append_entry with valid existing parent
	let cut_entry = SessionEntry {
		kind: "branch_summary".to_string(),
		id: "msg-cut-1".to_string(),
		parent_id,
		timestamp: output::iso8601(std::time::SystemTime::now()),
		extra: json!({}),
	};
	session.append_entry(cut_entry).expect("append branch cut");

	// Both in SQLite and in-memory, projection is None:
	let loaded = session.load().expect("load after cut");
	assert!(loaded.projection.is_none(), "projection must be None after branch cut");

	{
		let store = SqliteStore::open(&db).expect("open store");
		let payload = store.session("s-cut").expect("session").expect("s-cut").payload;
		assert!(payload.get("durableProjection").is_none(), "SQLite payload must not contain durableProjection");
	}

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn clear_projection_clears_both_sqlite_and_in_memory_state() {
	let dir = temp_dir("clear-proj");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-clear", &dir)).expect("create");

	let original = vec![Message::user("first turn"), Message::assistant("first answer")];
	session.persist_messages(&original).await.expect("persist original");

	let notice = Message::system(format!(
		"{}1 earlier turn(s) were pruned to fit the context limit]",
		pi_agent::compaction::COMPACTION_NOTICE_PREFIX
	));
	let compacted = vec![notice, Message::assistant("first answer")];
	let report = pi_agent::CompactionReport { old_len: 2, leading_system: 0, kept_from: 1, kept_at: 1 };
	session.compacted(&compacted, &report).await.expect("compacted");
	session.persist_messages(&compacted).await.expect("persist compacted");

	assert!(session.load().expect("load").projection.is_some());

	session.clear_projection().expect("clear_projection");

	// Verified: both in memory and SQLite cleared
	assert!(session.load().expect("load after clear").projection.is_none());

	{
		let store = SqliteStore::open(&db).expect("open store");
		let payload = store.session("s-clear").expect("session").expect("s-clear").payload;
		assert!(payload.get("durableProjection").is_none());
	}

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn reopened_session_preserves_compaction_with_offbranch_sibling_tool_results() {
	let dir = temp_dir("compact-sibling-replay");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-sib-replay", &dir)).expect("create");

	let call1 = ToolCall {
		id: "call-1".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};
	let call2 = ToolCall {
		id: "call-2".to_string(),
		name: "effect".to_string(),
		arguments: json!({}),
	};

	let asst = Message::assistant_with_tools("calling batch", vec![call1.clone(), call2.clone()]);
	session
		.persist_messages(&[Message::user("do batch"), asst.clone()])
		.await
		.expect("persist user + asst");

	// Finish call-1 on active branch:
	let exec1 = session.begin_execution(&call1).await.expect("begin 1");
	let res1 = ToolResult {
		tool_call_id: "call-1".to_string(),
		content: "result 1".to_string(),
		is_error: false,
		terminate: false,
		details: None,
	};
	session.finish_execution(&exec1, &call1, &res1).await.expect("finish 1");

	// Add sibling tool result for call-2 off-branch (recorded on child branch):
	let loaded_mid = session.load().expect("load mid");
	let tool1_id = loaded_mid.branch_messages[2].id.clone();

	let tool2_id = "msg-tool-sibling-2".to_string();
	{
		let mut store = SqliteStore::open(&db).expect("open store");
		store
			.create_branch(aragent::session_store::NewBranch {
				id: "s-sib-replay.alt".to_string(),
				session_id: "s-sib-replay".to_string(),
				parent_branch_id: Some("s-sib-replay.main".to_string()),
				parent_message_id: Some(tool1_id.clone()),
				payload: json!({}),
			})
			.expect("create alt branch");

		store
			.append_message(aragent::session_store::NewMessage {
				id: tool2_id.clone(),
				session_id: "s-sib-replay".to_string(),
				branch_id: "s-sib-replay.alt".to_string(),
				parent_message_id: Some(tool1_id.clone()),
				payload: json!({
					"type": "message",
					"id": tool2_id,
					"parentId": tool1_id,
					"timestamp": "2026-11-08T00:00:00.000Z",
					"message": {
						"role": "toolResult",
						"toolCallId": "call-2",
						"toolName": "effect",
						"content": "result 2",
						"isError": false,
						"timestamp": 2000
					}
				}),
			})
			.expect("append sibling tool 2");
	}

	// Reopen session to align tracked across all 4 messages (including off-branch sibling injected via seed_entries):
	drop(session);
	let (session, _) =
		DurableSession::open(db.clone(), "s-sib-replay", header("s-sib-replay", &dir)).expect("open");
	let full_history = vec![
		Message::user("do batch"),
		asst.clone(),
		Message::tool_with_status("call-1", "effect", "result 1", false),
		Message::tool_with_status("call-2", "effect", "result 2", false),
	];
	session
		.persist_messages(&full_history)
		.await
		.expect("align tracked history of 4 messages");

	// Compaction runs: notice, asst(call1, call2), tool1, tool2.
	let notice = Message::system(format!(
		"{}1 earlier turn(s) were pruned to fit the context limit]",
		pi_agent::compaction::COMPACTION_NOTICE_PREFIX
	));
	let compacted = vec![
		notice.clone(),
		asst.clone(),
		Message::tool_with_status("call-1", "effect", "result 1", false),
		Message::tool_with_status("call-2", "effect", "result 2", false),
	];
	let report = pi_agent::CompactionReport { old_len: 4, leading_system: 0, kept_from: 1, kept_at: 1 };
	session.compacted(&compacted, &report).await.expect("compacted");
	session.persist_messages(&compacted).await.expect("persist compacted");
	let proj_before = session.load().expect("load").projection.expect("has projection");
	assert!(proj_before.kept.contains(&"msg-tool-sibling-2".to_string()));

	drop(session);

	// Reopen session: reconcile_durable_projection must tolerate the off-branch sibling toolResult!
	let (reopened, loaded) =
		DurableSession::open(db, "s-sib-replay", header("s-sib-replay", &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");
	let proj_reopened = loaded.projection.expect("compaction projection must be preserved");
	assert!(
		proj_reopened.kept.contains(&"msg-tool-sibling-2".to_string()),
		"reopened projection must keep the offbranch sibling tool result"
	);

	// Replay / next turn write boundary succeeds:
	let next_turn = vec![
		notice,
		asst,
		Message::tool_with_status("call-1", "effect", "result 1", false),
		Message::tool_with_status("call-2", "effect", "result 2", false),
		Message::assistant("all batch tools completed"),
	];
	reopened
		.persist_messages(&next_turn)
		.await
		.expect("next turn must align cleanly under compacted projection");

	let final_loaded = reopened.load().expect("final load");
	assert!(final_loaded.projection.is_some(), "projection must remain active after next turn");
}

#[tokio::test]
async fn durable_session_finish_turn_amends_assistant_row_and_keeps_cancelled_batch_in_replay() {
	let dir = temp_dir("finish-turn-replay");
	let db = dir.join("sessions.db");
	let session = Arc::new(DurableSession::create(db.clone(), header("s-finish-turn", &dir)).expect("create"));

	let user_msg = Message::user("call a tool");
	let asst_msg = Message::assistant_with_tools(
		"starting tool",
		vec![ToolCall {
			id: "call_123".to_string(),
			name: "read".to_string(),
			arguments: serde_json::json!({"path": "foo.txt"}),
		}],
	);
	session
		.persist_messages(&[user_msg.clone(), asst_msg.clone()])
		.await
		.expect("persist initial turn");

	let loaded_initial = session.load().expect("load initial");
	let initial_asst = loaded_initial
		.messages
		.iter()
		.find(|m| m.message.role == "assistant")
		.expect("assistant message");
	assert_eq!(initial_asst.message.stop_reason.as_deref(), Some("toolUse"));

	// SIGINT interrupt: finish_turn is called with terminal aborted status
	session
		.finish_turn("aborted", Some("Interrupted by user"))
		.await
		.expect("finish_turn");

	// Interrupted tool results are persisted
	let tool_res = Message::tool_with_status(
		"call_123",
		"read",
		"[Tool execution interrupted by user]",
		true,
	);
	session
		.persist_messages(&[user_msg.clone(), asst_msg.clone(), tool_res.clone()])
		.await
		.expect("persist synthetic tool result");

	// The durable record in SQLite must have the amended stop_reason, error_message, and tool result
	let loaded_after = session.load().expect("load after finish_turn");
	let amended_asst = loaded_after
		.messages
		.iter()
		.find(|m| m.message.role == "assistant")
		.expect("assistant message");
	assert_eq!(amended_asst.message.stop_reason.as_deref(), Some("aborted"));
	assert_eq!(
		amended_asst.message.error_message.as_deref(),
		Some("Interrupted by user")
	);

	let stored_tool = loaded_after
		.messages
		.iter()
		.find(|m| m.message.role == "toolResult")
		.expect("toolResult message");
	assert_eq!(stored_tool.message.tool_call_id.as_deref(), Some("call_123"));
	assert_eq!(stored_tool.message.is_error, Some(true));

	// Replay keeps a cancelled tool batch: the amended assistant still names the
	// call, so its tool result remains legal context. Only a bare partial
	// assistant is archive-only.
	let replayable = aragent::session::replayable_message_entries(&loaded_after.branch_messages);
	assert!(
		replayable.iter().any(|m| m.message.role == "assistant"),
		"cancelled assistant batch must stay in replay: {replayable:?}"
	);
	assert!(
		replayable.iter().any(|m| m.message.role == "toolResult"),
		"paired toolResult must stay in replay: {replayable:?}"
	);
	assert_eq!(
		replayable.len(),
		3,
		"user turn plus the cancelled tool batch stays in replay"
	);
	// FailBegin wrapper also forwards finish_turn cleanly
	let fail_begin = FailBegin(Arc::clone(&session));
	fail_begin
		.finish_turn("aborted", Some("Interrupted by user"))
		.await
		.expect("fail_begin finish_turn forward");

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_worker_recovery_after_restart_loss_of_queue() {
	let dir = temp_dir("worker-rec");
	let db = dir.join("session.db");
	let sid = "s-worker-rec";

	// 1. Open session, spawn child worker via durability factory
	{
		let (session, _) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("open");
		let factory = session.child_durability_factory().expect("child factory");
		let child = factory.open_child("w1").expect("open child");

		// Persist initial user message
		session
			.persist_messages(&[Message::user("start work")])
			.await
			.expect("persist user");

		// Complete worker: writes completion and delivery to SQLite
		let completion = json!({ "status": "completed", "output": "worker done" });
		let delivery = json!({
			"version": 2,
			"kind": "task-result",
			"mode": "background",
			"notify_parent": true,
			"agent": "scout",
			"status": "completed",
			"text": "<task-result id=\"w1\" agent=\"scout\" status=\"completed\"><output>worker done</output></task-result>",
			"durationMs": 50,
			"usage": null,
			"outputId": null,
			"id": "w1",
		});
		child.complete(completion, delivery).expect("complete child");

		// Simulate process termination without in-memory delivery drain: drop session
	}

	// 2. Reopen session on restart
	let (reopened, loaded) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("reopen");
	let loaded = loaded.expect("loaded session");
	assert_eq!(loaded.branch_messages.len(), 1, "before recovery only initial user message on branch");

	// 3. Turn boundary: accept pending worker deliveries
	let recovered = reopened
		.accept_pending_worker_deliveries()
		.await
		.expect("accept pending worker deliveries");
	assert_eq!(recovered.len(), 1);
	assert_eq!(recovered[0].delivery_id, "w1");
	assert_eq!(recovered[0].worker_id, "w1");
	assert!(recovered[0].text.contains("<task-result id=\"w1\""));

	// 4. Repeated accept is idempotent: returns empty
	let recovered_again = reopened
		.accept_pending_worker_deliveries()
		.await
		.expect("accept again");
	assert!(recovered_again.is_empty(), "duplicate accept must return empty");

	// 5. Appending to history and subsequent persist causes zero duplicate rows
	let history = vec![Message::user("start work"), recovered[0].message.clone()];
	reopened
		.persist_messages(&history)
		.await
		.expect("persist conversation after recovery");

	let loaded_after = reopened.load().expect("load after recovery");
	assert_eq!(loaded_after.branch_messages.len(), 2, "exactly two messages: user + recovered worker");
	assert_eq!(loaded_after.branch_messages[1].message.content.text(), recovered[0].text);

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_worker_crash_boundary_delivered_unprocessed_no_re_injection() {
	let dir = temp_dir("worker-crash");
	let db = dir.join("session.db");
	let sid = "s-worker-crash";

	// 1. Session with accepted delivery but crash before model response (unprocessed)
	let delivery_text = "<task-result id=\"w-crash\" agent=\"scout\" status=\"completed\"><output>done</output></task-result>";
	{
		let (session, _) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("open");
		let factory = session.child_durability_factory().expect("child factory");
		let child = factory.open_child("w-crash").expect("open child");

		let completion = json!({ "status": "completed" });
		let delivery = json!({
			"version": 2,
			"kind": "task-result",
			"mode": "background",
			"notify_parent": true,
			"agent": "scout",
			"status": "completed",
			"text": delivery_text,
			"id": "w-crash",
		});
		child.complete(completion, delivery).expect("complete");

		let recovered = session
			.accept_pending_worker_deliveries()
			.await
			.expect("accept delivery");
		assert_eq!(recovered.len(), 1);
		// Crash here! delivered_at_ms is set, but mark_deliveries_processed was never called.
	}

	// 2. Reopen after crash
	let (reopened, loaded) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("reopen");
	let loaded = loaded.expect("loaded");
	assert_eq!(loaded.branch_messages.len(), 1, "history already has the message from SQLite");

	// Recovery must not re-inject delivered-but-unprocessed
	let recovered_after_reopen = reopened
		.accept_pending_worker_deliveries()
		.await
		.expect("accept after reopen");
	assert!(recovered_after_reopen.is_empty(), "must not re-inject already delivered completion");

	// Unconfirmed delivery IDs finds w-crash in messages
	let messages = vec![Message::user(delivery_text)];
	let unconfirmed = reopened
		.unconfirmed_delivery_ids(&messages)
		.await
		.expect("unconfirmed IDs");
	assert_eq!(unconfirmed, vec!["w-crash"]);

	// Model responds: mark processed
	reopened
		.mark_deliveries_processed(&unconfirmed)
		.await
		.expect("mark processed");

	// Unconfirmed is now empty
	let unconfirmed_after = reopened
		.unconfirmed_delivery_ids(&messages)
		.await
		.expect("unconfirmed after mark");
	assert!(unconfirmed_after.is_empty());

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_worker_branch_cut_consumes_into_active_branch() {
	let dir = temp_dir("worker-branch");
	let db = dir.join("session.db");
	let sid = "s-worker-branch";

	let (session, _) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("open");
	session
		.persist_messages(&[Message::user("m1 on b1")])
		.await
		.expect("persist m1");

	// Spawn child worker while active branch is root (b1)
	let factory = session.child_durability_factory().expect("child factory");
	let child = factory.open_child("w-cut").expect("open child");

	// Cut to new branch b2 via append_entry with branch_summary
	let loaded_before = session.load().expect("load before cut");
	let cut_entry = SessionEntry {
		kind: "branch_summary".to_string(),
		id: "msg-cut-1".to_string(),
		parent_id: loaded_before.leaf,
		timestamp: output::iso8601(std::time::SystemTime::now()),
		extra: json!({}),
	};
	session.append_entry(cut_entry).expect("append branch cut");
	let loaded_cut = session.load().expect("load after cut");
	let b2_id = loaded_cut.branch_id.clone();

	// Complete child worker
	let completion = json!({ "status": "completed" });
	let delivery = json!({
		"version": 2,
		"kind": "task-result",
		"mode": "background",
		"notify_parent": true,
		"agent": "worker",
		"status": "completed",
		"text": "<task-result id=\"w-cut\">ok</task-result>",
		"id": "w-cut",
	});
	child.complete(completion, delivery).expect("complete child");

	// Accept delivery: must consume into b2 (active branch), keeping origin b1
	let recovered = session
		.accept_pending_worker_deliveries()
		.await
		.expect("accept into active branch");
	assert_eq!(recovered.len(), 1);

	let loaded = session.load().expect("load");
	assert_eq!(loaded.branch_id, b2_id);
	assert!(
		loaded.branch_messages.iter().any(|m| m.message.content.text().contains("<task-result id=\"w-cut\">")),
		"message must land on active branch b2"
	);

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_worker_fails_closed_on_legacy_corrupt_row() {
	let dir = temp_dir("worker-failclosed");
	let db = dir.join("session.db");
	let sid = "s-worker-failclosed";

	let (session, _) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("open");
	session
		.persist_messages(&[Message::user("init")])
		.await
		.expect("persist");

	// Insert legacy corrupt row directly into SQLite (empty text)
	{
		let conn = rusqlite::Connection::open(&db).expect("open raw sqlite");
		conn.execute(
			"INSERT INTO deliveries (delivery_id, worker_id, session_id, origin_branch_id, payload_json, created_at_ms, delivered_at_ms, processed_at_ms, message_id) \
			 VALUES ('bad-del', 'w-bad', 's-worker-failclosed', 's-worker-failclosed.main', '{\"kind\":\"task-result\",\"text\":\"\"}', 10, NULL, NULL, NULL)",
			[],
		)
		.expect("insert delivery");
		conn.execute(
			"INSERT INTO worker_completions (worker_id, session_id, origin_branch_id, delivery_id, completion_json, completed_at_ms) \
			 VALUES ('w-bad', 's-worker-failclosed', 's-worker-failclosed.main', 'bad-del', '{\"status\":\"completed\"}', 10)",
			[],
		)
		.expect("insert completion");
	}

	// Turn boundary: accept_pending_worker_deliveries must fail closed
	let err = session.accept_pending_worker_deliveries().await;
	assert!(err.is_err(), "must fail closed on legacy corrupt row");

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_worker_projection_saved_and_survives_crash_before_assistant() {
	let dir = temp_dir("worker-proj-save");
	let db = dir.join("session.db");
	let sid = "s-proj-save";

	// 1. Session with compaction projection
	let (session, _) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("open");
	let original = vec![Message::user("turn 1"), Message::assistant("ans 1")];
	session.persist_messages(&original).await.expect("persist original");

	let mut notice = Message::user(format!(
		"{}1 earlier turn(s) were pruned to fit the context limit]",
		pi_agent::compaction::COMPACTION_NOTICE_PREFIX
	));
	notice.custom_type = Some(pi_agent::compaction::COMPACTION_NOTICE_CUSTOM_TYPE.to_string());
	let compacted = vec![notice.clone(), Message::assistant("ans 1")];
	let report = pi_agent::CompactionReport { old_len: 2, leading_system: 0, kept_from: 1, kept_at: 1 };
	session.compacted(&compacted, &report).await.expect("compacted");
	session.persist_messages(&compacted).await.expect("persist compacted");

	// 2. Child completes
	let factory = session.child_durability_factory().expect("factory");
	let child = factory.open_child("w-proj").expect("child");
	let completion = json!({ "status": "completed" });
	let delivery = json!({
		"version": 2,
		"kind": "task-result",
		"mode": "background",
		"notify_parent": true,
		"agent": "scout",
		"status": "completed",
		"text": "<task-result id=\"w-proj\">ok</task-result>",
		"id": "w-proj",
	});
	child.complete(completion, delivery).expect("complete child");

	// 3. Crash: drop every owner (session, factory Arc, child/completion handles)
	// so the root writer lease releases before reopen.
	drop(child);
	drop(factory);
	drop(session);

	// Directly consume delivery via raw SqliteStore without set_projection
	// (modeling crash immediately after consume_delivery).
	let delivery_msg = Message::user("<task-result id=\"w-proj\">ok</task-result>");
	let session_msg = SessionMessage::user(
		MessageContent::Text("<task-result id=\"w-proj\">ok</task-result>".to_string()),
		100,
	);
	let entry = MessageEntry::new(
		"msg-worker-w-proj".to_string(),
		None,
		output::iso8601(std::time::SystemTime::now()),
		session_msg,
	);
	{
		let mut store = SqliteStore::open(&db).expect("open store");
		store
			.consume_delivery(
				"w-proj",
				aragent::session_store::NewMessage {
					id: "msg-worker-w-proj".to_string(),
					session_id: sid.to_string(),
					branch_id: String::new(),
					parent_message_id: None,
					payload: serde_json::to_value(&entry).unwrap(),
				},
				100,
			)
			.expect("consume directly without set_projection");
	}

	// 4. Reopen: load_parts runs reconcile_durable_projection and backfills the projection
	let (reopened, loaded) =
		DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("reopen");
	let loaded = loaded.expect("loaded");
	let proj = loaded.projection.expect("has projection");
	assert!(
		proj.kept.contains(&"msg-worker-w-proj".to_string()),
		"reconcile must backfill consumed worker message into projection"
	);

	// 5. Normal persist of the next turn does not duplicate the worker message
	let history = vec![
		notice,
		Message::assistant("ans 1"),
		delivery_msg,
		Message::assistant("ans 2"),
	];
	reopened.persist_messages(&history).await.expect("persist history");

	let loaded_after = reopened.load().expect("load after persist");
	let worker_msgs: Vec<_> = loaded_after
		.branch_messages
		.iter()
		.filter(|m| m.message.content.text().contains("<task-result id=\"w-proj\">"))
		.collect();
	assert_eq!(worker_msgs.len(), 1, "worker message must appear exactly once on branch");

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_worker_unconfirmed_matches_namespaced_id() {
	let dir = temp_dir("worker-unconfirmed-ns");
	let db = dir.join("session.db");
	let sid = "s-unconfirmed-ns";

	let delivery_text = "<task-result id=\"task-1\" agent=\"scout\" status=\"completed\"><output>done</output></task-result>";
	{
		let (session, _) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("open");
		let factory = session.child_durability_factory().expect("factory");
		let child = factory.open_child("ns:task-1").expect("child");

		let completion = json!({ "status": "completed" });
		let delivery = json!({
			"version": 2,
			"kind": "task-result",
			"mode": "background",
			"notify_parent": true,
			"agent": "scout",
			"status": "completed",
			"text": delivery_text,
			"id": "task-1", // child local id
		});
		child.complete(completion, delivery).expect("complete");

		let recovered = session.accept_pending_worker_deliveries().await.expect("accept");
		assert_eq!(recovered.len(), 1);
		assert_eq!(recovered[0].delivery_id, "ns:task-1");
		assert_eq!(recovered[0].result_key.as_deref(), Some("ns:task-1"), "canonical result_key must match delivery_id");
	}

	// Reopen after crash before mark_deliveries_processed
	let (reopened, _) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("reopen");
	let messages = vec![Message::user(delivery_text)];
	let unconfirmed = reopened
		.unconfirmed_delivery_ids(&messages)
		.await
		.expect("unconfirmed");
	assert_eq!(unconfirmed, vec!["ns:task-1"], "must find ns:task-1 via branch message linkage");

	reopened.mark_deliveries_processed(&unconfirmed).await.expect("mark processed");
	let remaining = reopened.unconfirmed_delivery_ids(&messages).await.expect("remaining");
	assert!(remaining.is_empty());

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn real_user_message_with_summary_prefix_persists_and_resumes_intact() {
	let dir = temp_dir("user-summary-prefix");
	let db = dir.join("session.db");
	let sid = "s-user-prefix";

	let user_text = "Branch-return summary:\n\n<summary>\nUser wrote this explicitly\n</summary>";
	{
		let (session, _) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("open");
		session
			.persist_messages(&[Message::user(user_text)])
			.await
			.expect("persist user");
	}

	// Reopen session
	let (reopened, loaded) =
		DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("reopen");
	let loaded = loaded.expect("loaded");
	assert_eq!(loaded.branch_messages.len(), 1);
	assert_eq!(loaded.branch_messages[0].message.content.text(), user_text);

	// Persist next turn
	let history = vec![Message::user(user_text), Message::assistant("answer")];
	reopened.persist_messages(&history).await.expect("persist next turn");

	let loaded_after = reopened.load().expect("load");
	assert_eq!(loaded_after.branch_messages.len(), 2);
	assert_eq!(loaded_after.branch_messages[0].message.content.text(), user_text);
	assert_eq!(loaded_after.branch_messages[1].message.content.text(), "answer");

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn cut_branch_to_offbranch_point_succeeds_and_sets_correct_parent_branch() {
	let dir = temp_dir("cut-offbranch");
	let db = dir.join("session.db");
	let sid = "s-cut-offbranch";

	let (session, _) = DurableSession::open(db.clone(), sid, header(sid, &dir)).expect("open");
	session
		.persist_messages(&[Message::user("m1"), Message::assistant("a1"), Message::user("m2")])
		.await
		.expect("persist m1 a1 m2");

	let loaded = session.load().expect("load");
	let m1_id = loaded.branch_messages[0].id.clone();
	let m2_id = loaded.branch_messages[2].id.clone();
	let main_branch_id = loaded.branch_id.clone();

	// 1. Cut branch b1 at m1
	let cut_b1 = SessionEntry {
		kind: "branch_summary".to_string(),
		id: "b1-summary".to_string(),
		parent_id: Some(m1_id),
		timestamp: output::iso8601(std::time::SystemTime::now()),
		extra: json!({}),
	};
	session.append_entry(cut_b1).expect("cut b1");
	let b1_id = session.load().expect("load after b1").branch_id;
	assert_ne!(b1_id, main_branch_id);

	// Persist on b1
	session
		.persist_messages(&[Message::user("m1"), Message::user("on b1")])
		.await
		.expect("persist on b1");

	// 2. Cut branch b2 at m2 (which lives on main, NOT on b1)
	let cut_b2 = SessionEntry {
		kind: "branch_summary".to_string(),
		id: "b2-summary".to_string(),
		parent_id: Some(m2_id.clone()),
		timestamp: output::iso8601(std::time::SystemTime::now()),
		extra: json!({}),
	};
	session.append_entry(cut_b2).expect("cut b2 off-branch from m2");
	let b2_id = session.load().expect("load after b2").branch_id;
	assert_ne!(b2_id, b1_id);
	assert_ne!(b2_id, main_branch_id);

	// Verify in SQLite that b2's parent_branch_id is main_branch_id, and parent_message_id is m2_id
	let store = SqliteStore::open(&db).expect("open store");
	let branch_b2 = store.branch(&b2_id).expect("branch b2").expect("exists");
	assert_eq!(branch_b2.parent_branch_id.as_deref(), Some(main_branch_id.as_str()));
	assert_eq!(branch_b2.parent_message_id.as_deref(), Some(m2_id.as_str()));

	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn cut_branch_rejects_foreign_session_point() {
	let dir = temp_dir("cut-foreign");
	let db = dir.join("session.db");
	let s1 = "s-foreign-1";
	let s2 = "s-foreign-2";

	// Session 1 writes m1
	let (session1, _) = DurableSession::open(db.clone(), s1, header(s1, &dir)).expect("open s1");
	session1
		.persist_messages(&[Message::user("m1 in s1")])
		.await
		.expect("persist s1");
	let m1_id = session1.load().expect("load s1").branch_messages[0].id.clone();

	// Session 2 attempts to branch from m1
	let (session2, _) = DurableSession::open(db.clone(), s2, header(s2, &dir)).expect("open s2");
	let cut_foreign = SessionEntry {
		kind: "branch_summary".to_string(),
		id: "b-foreign-summary".to_string(),
		parent_id: Some(m1_id),
		timestamp: output::iso8601(std::time::SystemTime::now()),
		extra: json!({}),
	};
	let err = session2.append_entry(cut_foreign);
	assert!(err.is_err(), "branching from a foreign session point must fail");
	let err_msg = err.unwrap_err().to_string();
	assert!(
		err_msg.contains("belongs to session") && err_msg.contains(s1),
		"error must mention foreign session: {err_msg}"
	);

	std::fs::remove_dir_all(dir).ok();
}

#[test]
fn second_independent_open_of_live_session_is_refused_and_release_permits_reopen() {
	let dir = temp_dir("session-writer-lease");
	let db = dir.join("sessions.db");
	let id = "s-lease";
	let owner = DurableSession::create(db.clone(), header(id, &dir)).expect("create owner");

	let refused = DurableSession::open(db.clone(), id, header(id, &dir));
	assert!(
		refused.is_err(),
		"second independent open must not own the writer while the first is live"
	);

	let canonical = std::fs::canonicalize(&db).expect("canonicalize db");
	assert!(
		DurableSession::open(canonical, id, header(id, &dir)).is_err(),
		"canonical path alias must resolve to the same live writer ownership"
	);

	owner
		.load()
		.expect("owner must stay usable while an independent contender is refused");

	drop(owner);

	let (reopened, loaded) = DurableSession::open(db, id, header(id, &dir))
		.expect("release must permit reopen of the same session");
	assert!(loaded.is_some(), "reopen after release must load the stored session");
	drop(reopened);

	std::fs::remove_dir_all(dir).ok();
}

#[test]
fn different_session_ids_on_same_db_remain_independent_writers() {
	let dir = temp_dir("session-writer-independent");
	let db = dir.join("sessions.db");
	let a = DurableSession::create(db.clone(), header("s-a", &dir)).expect("create a");
	let b = DurableSession::create(db.clone(), header("s-b", &dir)).expect("create b");

	a.load().expect("session a usable");
	b.load().expect("session b usable");

	assert!(
		DurableSession::open(db.clone(), "s-a", header("s-a", &dir)).is_err(),
		"same session id stays exclusive even when another session on the db is live"
	);

	drop(a);
	let (reopened_a, _) = DurableSession::open(db, "s-a", header("s-a", &dir))
		.expect("releasing a must permit reopen while b remains live");
	reopened_a.load().expect("reopened a usable");
	b.load().expect("b still usable beside reopened a");
	drop(reopened_a);
	drop(b);

	std::fs::remove_dir_all(dir).ok();
}


#[test]
fn queued_job_arc_retains_child_lease_after_handle_drop() {
	use aragent::durable_session::SessionWriterLease;

	let dir = temp_dir("child-lease-arc");
	let db = dir.join("sessions.db");
	std::fs::write(&db, []).unwrap();
	let lock_root = dir.join("locks");
	std::fs::create_dir_all(&lock_root).unwrap();
	let lease = std::sync::Arc::new(
		SessionWriterLease::acquire_in(&lock_root, &db, "child-1").expect("lease"),
	);
	let job_hold = std::sync::Arc::clone(&lease);
	let (ready_tx, ready_rx) = std::sync::mpsc::channel();
	let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
	let worker = std::thread::spawn(move || {
		ready_tx.send(()).unwrap();
		release_rx.recv().unwrap();
		drop(job_hold);
	});
	ready_rx.recv().unwrap();
	drop(lease);
	let contended = SessionWriterLease::acquire_in(&lock_root, &db, "child-1");
	assert!(
		matches!(contended, Err(aragent::session_store::StoreError::Conflict(_))),
		"child lease must remain held while queued-job Arc is alive: {contended:?}"
	);
	release_tx.send(()).unwrap();
	worker.join().unwrap();
	SessionWriterLease::acquire_in(&lock_root, &db, "child-1").expect("unlocked after job Arc drop");
	std::fs::remove_dir_all(dir).ok();
}

#[test]
fn durable_open_occupied_when_lease_held() {
	use aragent::durable_session::SessionWriterLease;

	let dir = temp_dir("open-occupied");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-occ", &dir)).expect("create");
	let err = DurableSession::open(db.clone(), "s-occ", header("s-occ", &dir))
		.expect_err("second writer must be occupied");
	assert!(
		err.to_string().contains("already owned by another writer"),
		"{err}"
	);
	drop(session);
	DurableSession::open(db, "s-occ", header("s-occ", &dir)).expect("reopen after drop");
	std::fs::remove_dir_all(dir).ok();
}


#[test]
fn session_store_open_sets_occupied_when_lease_held() {
	use aragent::session::{SessionOptions, SessionStore};

	let dir = temp_dir("store-occupied");
	let db_dir = dir.join("project");
	create_private_dir(&db_dir);
	let live = DurableSession::create(
		aragent::durable_session::database_path(&db_dir),
		header("s-store", &db_dir),
	)
	.expect("create");
	let store = SessionStore::open(&SessionOptions {
		enabled: true,
		cwd: db_dir.clone(),
		model: None,
		provider: None,
		dir: Some(db_dir.clone()),
		id: Some("s-store".to_string()),
		continue_latest: false,
		parent_session: None,
		no_title: true,
	});
	assert!(!store.enabled(), "occupied open must not enable persistence");
	assert!(
		store.occupied().is_some_and(|msg| msg.contains("already owned")),
		"occupied message missing: {:?}",
		store.occupied()
	);
	drop(live);
	let store = SessionStore::open(&SessionOptions {
		enabled: true,
		cwd: db_dir.clone(),
		model: None,
		provider: None,
		dir: Some(db_dir),
		id: Some("s-store".to_string()),
		continue_latest: false,
		parent_session: None,
		no_title: true,
	});
	assert!(store.enabled(), "reopen after release must enable");
	assert!(store.occupied().is_none());
	std::fs::remove_dir_all(dir).ok();
}


#[test]
fn namespaced_child_session_id_acquires_lease() {
	use aragent::durable_session::SessionWriterLease;
	let dir = temp_dir("ns-child-lease");
	let db = dir.join("sessions.db");
	std::fs::write(&db, []).unwrap();
	let lock_root = dir.join("locks");
	std::fs::create_dir_all(&lock_root).unwrap();
	let id = "omp-owner-ns:task-1";
	let first = SessionWriterLease::acquire_in(&lock_root, &db, id).expect("namespaced id must lock");
	let second = SessionWriterLease::acquire_in(&lock_root, &db, id);
	assert!(
		matches!(second, Err(aragent::session_store::StoreError::Conflict(_))),
		"{second:?}"
	);
	drop(first);
	SessionWriterLease::acquire_in(&lock_root, &db, id).expect("reacquire");
	// Distinct child ids stay independent.
	let other = SessionWriterLease::acquire_in(&lock_root, &db, "omp-owner-ns:task-2").expect("peer");
	drop(other);
	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn namespaced_child_durable_open_succeeds() {
	use pi_agent::ChildDurabilityFactory;
	let dir = temp_dir("ns-child-open");
	let db = dir.join("sessions.db");
	let root = DurableSession::create(db.clone(), header("root-ns", &dir)).expect("root");
	let factory = root.durable_child_factory();
	let child = factory
		.open_child("omp-root-ns:task-1")
		.expect("namespaced child open must accept ':'");
	drop(child);
	drop(root);
	std::fs::remove_dir_all(dir).ok();
}


#[test]
fn path_unsafe_session_id_refused_for_lease() {
	use aragent::durable_session::SessionWriterLease;
	let dir = temp_dir("unsafe-id");
	let db = dir.join("sessions.db");
	std::fs::write(&db, []).unwrap();
	let lock_root = dir.join("locks");
	std::fs::create_dir_all(&lock_root).unwrap();
	for bad in ["a/b", "a\\b", "x\ny", ""] {
		let err = SessionWriterLease::acquire_in(&lock_root, &db, bad).expect_err("unsafe");
		assert!(
			matches!(err, aragent::session_store::StoreError::Validation(_)),
			"{bad:?} => {err:?}"
		);
	}
	std::fs::remove_dir_all(dir).ok();
}

/// An interrupted stream leaves a branch-scoped draft that recovery surfaces
/// once as an interrupted fragment: text only, never tool calls, consumed on
/// take. A later completed message clears the draft atomically with its own
/// append, so reopening never shows both.
#[tokio::test]
async fn interrupted_stream_draft_recovers_once_then_clears_on_complete() {
	let dir = temp_dir("stream-draft-recover");
	let db = dir.join("sessions.db");
	let session = DurableSession::create(db.clone(), header("s-draft", &dir)).expect("create");
	session.persist_partial_assistant("half-written reply", "1-0").await.expect("flush draft");
	drop(session);
	let (reopened, _) =
		DurableSession::open(db.clone(), "s-draft", header("s-draft", &dir)).expect("reopen");

	let draft = reopened.take_recovered_partial().expect("take draft");
	assert_eq!(draft.as_deref(), Some("half-written reply"), "draft text recovers");
	assert_eq!(reopened.take_recovered_partial().expect("retake").as_deref(), None, "take consumes");
	drop(reopened);

	// A new stream on the same branch must preserve, not overwrite, the
	// older attempt's draft: it becomes a prior fragment instead.
	let (session, _) =
		DurableSession::open(db.clone(), "s-draft", header("s-draft", &dir)).expect("reopen for flush");
	session.persist_partial_assistant("second try", "1-1").await.expect("flush again");
	session.persist_partial_assistant("new stream text", "1-2").await.expect("flush new attempt");
	let combined = session.peek_recovered_partial().expect("peek combined");
	let combined = combined.expect("draft present");
	assert!(combined.contains("second try"), "prior attempt preserved: {combined}");
	assert!(combined.contains("new stream text"), "current attempt present: {combined}");
	drop(session);
	let (reopened, _) =
		DurableSession::open(db.clone(), "s-draft", header("s-draft", &dir)).expect("reopen2");
	// A later user prompt must not delete the draft before its own terminal
	// message exists: no attempt marker, no clear.
	let user = Message::user("next prompt");
	reopened
		.persist_messages(std::slice::from_ref(&user))
		.await
		.expect("persist user");
	let after_user = reopened.peek_recovered_partial().expect("peek after user").expect("draft kept");
	assert!(after_user.contains("second try"), "user append keeps priors: {after_user}");
	// The terminal of attempt 1-2 clears the live draft and the delivered
	// priors atomically, in the same transaction as its own append.
	// `persist_messages` takes the whole conversation, not a delta.
	let mut terminal = Message::assistant("finished");
	terminal.stream_attempt = Some("1-2".to_string());
	reopened
		.persist_messages(&[user, terminal])
		.await
		.expect("persist completed");
	assert_eq!(
		reopened.take_recovered_partial().expect("take after complete").as_deref(),
		None,
		"completed append clears the draft atomically"
	);
	let loaded = reopened.load().expect("load");
	let assistant_rows: Vec<_> =
		loaded.branch_messages.iter().filter(|entry| entry.message.role == "assistant").collect();
	assert_eq!(assistant_rows.len(), 1, "exactly one completed assistant row, no replayed draft");
	assert!(assistant_rows[0].message.tool_name.is_none(), "no partial tool calls persisted");
	std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn durable_session_resume_after_compaction_preserves_projection_and_masks_user_id_secret() {
	let secret = "sk-ant-api03-durable-resume-secret-1234567890";
	aragent::auth::known_secrets::register(secret);
	let dir = temp_dir("durable-redact-resume");
	let db = dir.join("sessions.db");

	let mut sess_header = header("s-redact-resume", &dir);
	sess_header.title = Some(format!("session with {secret}"));

	let session = DurableSession::create(db.clone(), sess_header.clone()).expect("create session");

	// 1. Initial turns before compaction
	let original = vec![
		Message::user(format!("turn 1 query with {secret}")),
		Message::assistant("turn 1 reply"),
	];
	session.persist_messages(&original).await.expect("persist original");

	// 2. Compaction: notice + assistant turn 1
	let notice = Message::system(format!(
		"{}1 earlier turn(s) were pruned {secret}]",
		pi_agent::compaction::COMPACTION_NOTICE_PREFIX
	));
	let compacted = vec![notice.clone(), Message::assistant("turn 1 reply")];
	let report = pi_agent::CompactionReport { old_len: 2, leading_system: 0, kept_from: 1, kept_at: 1 };
	session.compacted(&compacted, &report).await.expect("compacted");
	session.persist_messages(&compacted).await.expect("persist compacted");

	// 3. New turn after compaction: assistant tool call + tool result
	// The toolCall arguments have a user field named "id" and a dynamic key with secret
	let call_id = "call-durable-comp-1";
	let call = ToolCall {
		id: call_id.to_string(),
		name: "query_tool".to_string(),
		arguments: json!({
			"id": format!("user-arg-id-{secret}"),
			format!("sk-dynamic-arg-{secret}"): "arg-val"
		}),
	};
	let asst_tool = Message::assistant_with_tools("calling tool", vec![call.clone()]);
	let tool_res = Message::tool_with_status_and_parts(
		call_id,
		"query_tool",
		format!("tool output {secret}"),
		vec![ContentPart::text(format!("tool output {secret}"))],
		false,
	);

	let conversation = vec![
		notice.clone(),
		Message::assistant("turn 1 reply"),
		asst_tool.clone(),
		tool_res.clone(),
	];
	session.persist_messages(&conversation).await.expect("persist conversation");
	drop(session);

	// 4. Reopen the session: loads stored session, verifies durableProjection and message IDs
	let (reopened, loaded) =
		DurableSession::open(db.clone(), "s-redact-resume", sess_header).expect("reopen");
	let loaded = loaded.expect("loaded session present");

	// Verify projection kept and anchor
	let projection = loaded.projection.expect("durableProjection present");
	assert_eq!(projection.kept.len(), 3);
	assert!(projection.anchor.is_none(), "compaction projection anchor is None");

	// Verify loaded messages maintain relational identities and tool call pairing
	let tool_call_msg = loaded
		.branch_messages
		.iter()
		.find(|m| {
			m.message.role == "assistant"
				&& m.message.content.parts().iter().any(|p| p.kind == "toolCall")
		})
		.expect("tool call assistant message present");
	let tool_call_parts = tool_call_msg.message.content.parts();
	let tool_call_part = tool_call_parts
		.iter()
		.find(|p| p.kind == "toolCall")
		.expect("tool call part present");
	assert!(
		tool_call_part.extra.get("id").and_then(Value::as_str) == Some(call_id),
		"tool call id must match"
	);
	assert!(
		tool_call_part
			.extra
			.get("arguments")
			.and_then(|a| a.get("id"))
			.and_then(Value::as_str)
			== Some("user-arg-id-[REDACTED]"),
		"tool argument id must be masked"
	);

	let tool_res_msg = loaded
		.branch_messages
		.iter()
		.find(|m| m.message.role == "toolResult")
		.expect("tool result message present");
	assert!(
		tool_res_msg.message.tool_call_id.as_deref() == Some(call_id),
		"tool call id must match"
	);
	assert!(
		tool_res_msg.message.content.text() == "tool output [REDACTED]",
		"tool result content must be masked"
	);

	// 5. Write boundary: persist next turn on reopened session
	let continuation = vec![
		notice,
		Message::assistant("turn 1 reply"),
		asst_tool,
		tool_res,
		Message::assistant("final answer continuation"),
	];
	reopened
		.persist_messages(&continuation)
		.await
		.expect("persist messages on reopened session must succeed without seed mismatch");

	// 6. Direct SQL check: secret must never appear in cleartext anywhere in the database
	let conn = rusqlite::Connection::open(&db).expect("open raw sqlite");
	let sess_json: String = conn
		.query_row("SELECT payload_json FROM sessions WHERE id = 's-redact-resume'", [], |r| r.get(0))
		.expect("query session row");
	assert!(!sess_json.contains(secret), "secret must not appear in cleartext in session row");

	let msg_count: i64 = conn
		.query_row(
			"SELECT COUNT(*) FROM messages WHERE session_id = 's-redact-resume' AND payload_json LIKE ?1",
			[format!("%{secret}%")],
			|r| r.get(0),
		)
		.expect("query matching rows");
	assert_eq!(msg_count, 0, "secret must not appear in any message row in the database");

	let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn child_generation_validation_tracks_parent_lineage() {
	let dir = temp_dir("child-generation");
	let db = dir.join("sessions.db");
	let root = DurableSession::create(&db, header("root", &dir)).expect("root session");
	let spawn_epoch = root.producer_generation();
	let factory = root.durable_child_factory();
	let (child, _) = factory
		.open_child_with_replay("ns:epoch-child")
		.expect("child scope");
	assert_eq!(
		child.identity().producer_generation,
		spawn_epoch,
		"the contract epoch is the admitting parent epoch"
	);
	assert!(factory.validate_child_generation("ns:epoch-child", spawn_epoch).is_ok());
	assert!(
		factory.validate_child_generation("ns:epoch-child", spawn_epoch + 1).is_err(),
		"a contract epoch newer than the parent must fail closed"
	);
	assert!(
		factory.validate_child_generation("ns:missing-child", spawn_epoch).is_err(),
		"a missing child session must fail closed"
	);
	{
		let mut store = SqliteStore::open(&db).expect("store");
		store
			.create_session(NewSession {
				id: "foreign".to_string(),
				parent_session_id: None,
				payload: json!({}),
				initial_branch_id: "b-foreign".to_string(),
				initial_branch_payload: json!({}),
			})
			.expect("foreign session");
	}
	assert!(
		factory.validate_child_generation("foreign", spawn_epoch).is_err(),
		"a session from another lineage must fail closed"
	);

	// One admission pins the current root epoch, so reopening advances it.
	factory
		.admit_child("ns:epoch-child", &json!({"task": "epoch"}))
		.expect("admit child");
	drop(child);
	drop(factory);
	drop(root);

	let root = DurableSession::open(&db, "root", header("root", &dir))
		.expect("reopen root")
		.0;
	let resumed_epoch = root.producer_generation();
	assert!(resumed_epoch > spawn_epoch, "reopen must advance the root epoch");
	let factory = root.durable_child_factory();
	assert!(
		factory.validate_child_generation("ns:epoch-child", spawn_epoch).is_ok(),
		"a contract from an earlier root epoch stays valid"
	);
	assert!(factory.validate_child_generation("ns:epoch-child", resumed_epoch).is_ok());
	assert!(
		factory
			.validate_child_generation("ns:epoch-child", resumed_epoch + 1)
			.is_err(),
		"a future epoch must fail closed"
	);
	drop(factory);
	drop(root);
	let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn peer_deliveries_replay_once_and_withdraw_unaccepted() {
	let dir = temp_dir("peer-replay");
	let path = dir.join("sessions.db");
	let session_id = "peer-root";
	let text = "[msg-1] peer-a: marker-peer-once";
	let delivery_id;
	{
		let root = Arc::new(
			DurableSession::create(&path, header(session_id, &dir)).expect("create root"),
		);
		let factory = root.durable_child_factory();
		delivery_id = factory
			.enqueue_peer_delivery(None, "peer-a", "msg-1", text)
			.expect("enqueue peer delivery");
		let rejected = factory
			.enqueue_peer_delivery(None, "peer-a", "msg-2", "never accepted")
			.expect("enqueue rejected delivery");
		factory
			.withdraw_peer_delivery(&rejected)
			.expect("withdraw rejected delivery");
	}

	let (root, _loaded) =
		DurableSession::open(&path, session_id, header(session_id, &dir)).expect("reopen root");
	let replayed = root
		.accept_pending_peer_deliveries(i64::MAX)
		.await
		.expect("replay pending peer deliveries");
	assert_eq!(replayed.len(), 1, "the withdrawn row must not replay");
	assert_eq!(replayed[0].delivery_id, delivery_id);
	assert_eq!(replayed[0].from, "peer-a");
	assert_eq!(replayed[0].text, text);
	assert_eq!(replayed[0].message.content, text);

	// Consuming is atomic: the next drain sees nothing and the row is delivered.
	assert!(
		root.accept_pending_peer_deliveries(i64::MAX)
			.await
			.expect("second drain")
			.is_empty()
	);
	// The loop appends the returned message; the boundary must not append a
	// second copy because the row already carries it.
	root.persist_messages(&[replayed[0].message.clone()])
		.await
		.expect("persist replayed message");

	let store = SqliteStore::open_read_only(&path).expect("read store");
	let delivered = store
		.delivery(&delivery_id)
		.expect("read delivery")
		.expect("delivery present");
	assert!(delivered.delivered_at_ms.is_some(), "consume marks delivered");
	let branch = store
		.branch_messages(&delivered.origin_branch_id)
		.expect("read branch");
	assert_eq!(branch.len(), 1, "exactly one persisted copy");
	assert!(
		serde_json::to_string(&branch[0].payload)
			.expect("payload json")
			.contains("marker-peer-once")
	);
	drop(store);
	drop(root);
	let _ = std::fs::remove_dir_all(dir);
}
