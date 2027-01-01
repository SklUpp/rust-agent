//! ATT-45 Phase 8 (Step 2): AppHost `mcp.*` RPC dispatch, registry
//! rebuild/push, and the engine-side fail-closed MCP call gate
//! (trust/rug-pull/enable/deny filtering + Prompt-mode approval).

use std::collections::HashMap;

use serde_json::json;

use super::{harness::*, *};
use crate::{
	policy::{PermissionMode, PolicyAction, ToolPolicy},
	ports::{ApprovalDecision, CancelSignal, McpCallOutcome, McpExposedTool, McpPort},
	protocol::{McpServerView, McpToolView},
};

const HASH: &str = "abc123";

fn read_view(enabled: bool, denied: bool) -> McpToolView {
	McpToolView {
		name: "read".to_string(),
		exposed_name: "mcp__fs__read".to_string(),
		description: "Read a file".to_string(),
		enabled,
		denied,
	}
}

#[derive(Default)]
struct FakeMcpState {
	enabled:   bool,
	trusted:   bool,
	rug_pull:  bool,
	tool_on:   bool,
	denied:    bool,
	calls:     Vec<(String, String, Value)>,
	trusts:    Vec<(String, String)>,
	refreshes: Vec<Option<String>>,
	sets:      Vec<(String, bool)>,
}

struct FakeMcpPort {
	state: Arc<Mutex<FakeMcpState>>,
}

impl FakeMcpPort {
	fn new(state: Arc<Mutex<FakeMcpState>>) -> Self {
		Self { state }
	}

	fn view(&self) -> McpServerView {
		let s = self.state.lock().expect("state");
		McpServerView {
			id:         "fs".to_string(),
			transport:  "streamable-http".to_string(),
			url:        Some("http://127.0.0.1:9/mcp".to_string()),
			command:    None,
			enabled:    s.enabled,
			trusted:    s.trusted,
			trust_hash: Some(HASH.to_string()),
			status:     "ready".to_string(),
			tools:      vec![read_view(s.tool_on, s.denied)],
			error:      None,
			rug_pull:   s.rug_pull,
			warnings:   Vec::new(),
		}
	}
}

#[async_trait::async_trait]
impl McpPort for FakeMcpPort {
	async fn list_servers(&self) -> Result<Vec<McpServerView>> {
		Ok(vec![self.view()])
	}

	async fn refresh(&self, server: Option<&str>) -> Result<()> {
		self
			.state
			.lock()
			.expect("state")
			.refreshes
			.push(server.map(str::to_string));
		Ok(())
	}

	async fn set_enabled(&self, server: &str, enabled: bool) -> Result<()> {
		let mut s = self.state.lock().expect("state");
		s.sets.push((server.to_string(), enabled));
		s.enabled = enabled;
		Ok(())
	}

	async fn trust(&self, server: &str, expected_hash: &str) -> Result<()> {
		if expected_hash.trim().is_empty() {
			return Err(ApiError::invalid_request("expected_hash must not be empty"));
		}
		if expected_hash.trim() != HASH {
			return Err(ApiError::invalid_request("trust hash mismatch"));
		}
		let mut s = self.state.lock().expect("state");
		s.trusts
			.push((server.to_string(), expected_hash.to_string()));
		s.trusted = true;
		Ok(())
	}

	async fn exposed_tools(&self) -> Result<Vec<McpExposedTool>> {
		{
			let s = self.state.lock().expect("state");
			if !s.enabled || !s.trusted || s.rug_pull {
				return Ok(Vec::new());
			}
		}
		Ok(vec![McpExposedTool {
			server:       "fs".to_string(),
			name:         "read".to_string(),
			exposed_name: "mcp__fs__read".to_string(),
			description:  "Read a file".to_string(),
			input_schema: json!({
				"type": "object",
				"properties": {"path": {"type": "string"}},
				"required": ["path"],
				"additionalProperties": false
			}),
		}])
	}

	async fn call_tool(
		&self,
		server: &str,
		name: &str,
		args: Value,
		_cancel: CancelSignal,
	) -> Result<McpCallOutcome> {
		self
			.state
			.lock()
			.expect("state")
			.calls
			.push((server.to_string(), name.to_string(), args));
		Ok(McpCallOutcome { content: "file body".to_string(), is_error: false })
	}
}

fn callable_state() -> Arc<Mutex<FakeMcpState>> {
	Arc::new(Mutex::new(FakeMcpState {
		enabled:   true,
		trusted:   true,
		rug_pull:  false,
		tool_on:   true,
		denied:    false,
		calls:     Vec::new(),
		trusts:    Vec::new(),
		refreshes: Vec::new(),
		sets:      Vec::new(),
	}))
}

fn host_with_mcp(
	state: Arc<Mutex<FakeMcpState>>,
	policy: Arc<dyn Policy>,
	approval: Arc<dyn ApprovalPort>,
	responses: Vec<ModelResponse>,
) -> Arc<AppHost> {
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses.into()),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		policy,
		approval,
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	host.set_mcp(Some(Arc::new(FakeMcpPort::new(state))));
	host
}

fn tool_response() -> ModelResponse {
	ModelResponse {
		text:          String::new(),
		tool_calls:    vec![ToolCall {
			id:                "c1".to_string(),
			name:              "mcp__fs__read".to_string(),
			arguments:         json!({"path": "a.txt"}),
			thought_signature: None,
		}],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	}
}

async fn create_session(host: &AppHost) -> String {
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	created["session"]["header"]["session_id"]
		.as_str()
		.expect("id")
		.to_string()
}

fn tool_result_texts(events: &[AgentEvent]) -> Vec<String> {
	events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolResult { content, error, .. } => Some(
				content
					.clone()
					.or_else(|| error.as_ref().map(|e| e.message.clone()))
					.unwrap_or_default(),
			),
			_ => None,
		})
		.collect()
}

#[tokio::test]
async fn mcp_rpc_validation_and_dispatch() {
	let state = callable_state();
	let host =
		host_with_mcp(Arc::clone(&state), Arc::new(AllowPolicy), Arc::new(AllowApproval), Vec::new());

	// mcp.list returns the roster.
	let listed = host.execute("mcp.list", json!({})).await.expect("list");
	assert_eq!(listed["servers"][0]["id"], "fs");
	assert_eq!(listed["servers"][0]["trust_hash"], HASH);

	// Blank server / hash rejected by the engine before the port.
	let err = host
		.execute("mcp.set_enabled", json!({"server": "  ", "enabled": true}))
		.await
		.expect_err("blank server");
	assert_eq!(err.code, ErrorCode::InvalidRequest);
	let err = host
		.execute("mcp.trust", json!({"server": "fs", "expected_hash": ""}))
		.await
		.expect_err("blank hash");
	assert_eq!(err.code, ErrorCode::InvalidRequest);
	assert!(state.lock().expect("state").trusts.is_empty(), "blank hash never reaches port");

	// Wrong hash reaches the port and is rejected there.
	let err = host
		.execute("mcp.trust", json!({"server": "fs", "expected_hash": "nope"}))
		.await
		.expect_err("mismatch");
	assert_eq!(err.code, ErrorCode::InvalidRequest);

	// Exact hash trusts; set_enabled records; refresh forwards scope.
	host
		.execute("mcp.trust", json!({"server": "fs", "expected_hash": HASH}))
		.await
		.expect("trust");
	host
		.execute("mcp.set_enabled", json!({"server": "fs", "enabled": false}))
		.await
		.expect("set_enabled");
	host
		.execute("mcp.refresh", json!({"server": "fs"}))
		.await
		.expect("refresh one");
	host
		.execute("mcp.refresh", json!({}))
		.await
		.expect("refresh all");
	let err = host
		.execute("mcp.refresh", json!({"server": " "}))
		.await
		.expect_err("blank refresh server");
	assert_eq!(err.code, ErrorCode::InvalidRequest);

	let s = state.lock().expect("state");
	assert_eq!(s.trusts, vec![("fs".to_string(), HASH.to_string())]);
	assert_eq!(s.sets, vec![("fs".to_string(), false)]);
	assert_eq!(s.refreshes, vec![Some("fs".to_string()), None]);
}

#[tokio::test]
async fn mcp_rpc_unavailable_without_port() {
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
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
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let listed = host
		.execute("mcp.list", json!({}))
		.await
		.expect("empty roster");
	assert_eq!(listed["servers"].as_array().expect("array").len(), 0);
	let err = host
		.execute("mcp.trust", json!({"server": "fs", "expected_hash": HASH}))
		.await
		.expect_err("unavailable");
	assert_eq!(err.code, ErrorCode::Unavailable);
}

async fn prompt_mode_host(
	state: Arc<Mutex<FakeMcpState>>,
	approval: Arc<dyn ApprovalPort>,
	policy: Arc<dyn Policy>,
) -> (Arc<AppHost>, Arc<Mutex<Vec<AgentEvent>>>, String) {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(tool_response());
	responses.push_back(scripted_response("done", None));
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		policy,
		approval,
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	host.set_mcp(Some(Arc::new(FakeMcpPort::new(state))));
	let session_id = create_session(&host).await;
	(host, sink_events, session_id)
}

fn prompt_policy() -> Arc<ToolPolicy> {
	Arc::new(ToolPolicy::from_app_config(&crate::config::AppConfig {
		permissions_mode: PermissionMode::Prompt,
		..crate::config::AppConfig::default()
	}))
}

#[tokio::test]
async fn mcp_call_in_prompt_mode_requires_approval_and_shows_full_args() {
	let state = callable_state();
	let approval = Arc::new(RecordingApproval {
		prompts:  Arc::new(Mutex::new(Vec::new())),
		decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
	});
	let prompts = Arc::clone(&approval.prompts);
	let (host, sink_events, session_id) =
		prompt_mode_host(state.clone(), approval, prompt_policy()).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "read it", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;

	let prompts = prompts.lock().expect("prompts");
	assert_eq!(prompts.len(), 1, "exactly one approval prompt");
	assert_eq!(prompts[0].tool, "mcp__fs__read");
	assert!(
		prompts[0].summary.contains("\"path\":\"a.txt\""),
		"full arguments in approval summary: {}",
		prompts[0].summary
	);
	drop(prompts);
	let calls = state.lock().expect("state").calls.clone();
	assert_eq!(calls, vec![("fs".to_string(), "read".to_string(), json!({"path": "a.txt"}))]);
	let results = tool_result_texts(&sink_events.lock().expect("events"));
	assert!(results.iter().any(|t| t.contains("file body")), "{results:?}");
}

#[tokio::test]
async fn mcp_call_denied_approval_never_reaches_port() {
	let state = callable_state();
	let approval = Arc::new(RecordingApproval {
		prompts:  Arc::new(Mutex::new(Vec::new())),
		decision: Arc::new(Mutex::new(ApprovalDecision::Deny)),
	});
	let (host, sink_events, session_id) =
		prompt_mode_host(state.clone(), approval, prompt_policy()).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "read it", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert!(state.lock().expect("state").calls.is_empty(), "denied call never reaches port");
	let results = tool_result_texts(&sink_events.lock().expect("events"));
	assert!(results.iter().any(|t| t.contains("denied")), "denial surfaced to model: {results:?}");
}

#[tokio::test]
async fn mcp_call_fails_closed_when_untrusted_or_rug_pull() {
	for (label, mutate) in [
		("untrusted", |s: &mut FakeMcpState| s.trusted = false),
		("rug_pull", |s: &mut FakeMcpState| s.rug_pull = true),
		("denied", |s: &mut FakeMcpState| s.denied = true),
		("disabled_tool", |s: &mut FakeMcpState| s.tool_on = false),
		("disabled_server", |s: &mut FakeMcpState| s.enabled = false),
	] {
		let state = callable_state();
		mutate(&mut state.lock().expect("state"));
		let approval = Arc::new(RecordingApproval {
			prompts:  Arc::new(Mutex::new(Vec::new())),
			decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
		});
		let (host, sink_events, session_id) =
			prompt_mode_host(state.clone(), approval, prompt_policy()).await;
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "read it", "model": "m"}),
			)
			.await
			.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		assert!(
			state.lock().expect("state").calls.is_empty(),
			"{label}: blocked call never reaches port"
		);
		let results = tool_result_texts(&sink_events.lock().expect("events"));
		assert!(
			results.iter().any(|t| t.contains("denied")
				|| t.contains("untrusted")
				|| t.contains("rug pull")
				|| t.contains("disabled")),
			"{label}: block reason surfaced: {results:?}"
		);
	}
}

#[test]
fn mcp_policy_known_and_overrides() {
	use crate::policy::Policy as _;
	// The scheduler judges via subjects (known=true only when the
	// tool is in the actor registry); MCP exposed names must also
	// count as known so Prompt mode can floor them at Ask instead
	// of an unknown-tool Deny.
	fn judge(policy: &ToolPolicy, tool: &str) -> PolicyAction {
		let args = json!({"path": "a.txt"});
		policy.evaluate_subjects_parsed_known(
			&crate::policy::call_subjects(tool, &args),
			&crate::ports::ParsedArgs::Raw(args.clone()),
			&args,
			false,
		)
	}
	let prompt = prompt_policy();
	assert_eq!(judge(&prompt, "mcp__fs__read"), PolicyAction::Ask);
	// Explicit per-tool Deny override wins even in Prompt mode.
	let deny = ToolPolicy::from_app_config(&crate::config::AppConfig {
		permissions_mode: PermissionMode::Prompt,
		permissions_tool_overrides: HashMap::from([(
			"mcp__fs__read".to_string(),
			PolicyAction::Deny,
		)]),
		..crate::config::AppConfig::default()
	});
	assert_eq!(judge(&deny, "mcp__fs__read"), PolicyAction::Deny);
	// YOLO allows MCP (known), unknown non-MCP still denies.
	let yolo = ToolPolicy::new(crate::policy::PolicyConfig::default());
	assert_eq!(judge(&yolo, "mcp__fs__read"), PolicyAction::Allow);
	assert_eq!(judge(&yolo, "nope_tool"), PolicyAction::Deny);
}
