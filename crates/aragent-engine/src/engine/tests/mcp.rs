//! ATT-45 Phase 8 (Step 2): AppHost `mcp.*` RPC dispatch, registry
//! rebuild/push, and the engine-side fail-closed MCP call gate
//! (trust/rug-pull/enable/deny filtering + Prompt-mode approval).

use std::collections::BTreeMap;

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
	enabled:      bool,
	trusted:      bool,
	rug_pull:     bool,
	tool_on:      bool,
	denied:       bool,
	// Extra exposed tools beyond the canonical `fs.read`, used to
	// exercise registry filtering (invalid name, unknown server,
	// denied/disabled roster, non-object schema, duplicate builtin).
	// Roster flags live on the view only (`McpExposedTool` has none):
	// `denied_names`/`off_names` key the mirrored `McpToolView`s by
	// exposed name.
	extras:       Vec<McpExposedTool>,
	denied_names: Vec<String>,
	off_names:    Vec<String>,
	calls:        Vec<(String, String, Value)>,
	trusts:       Vec<(String, String)>,
	refreshes:    Vec<Option<String>>,
	sets:         Vec<(String, bool)>,
}

fn exposed(server: &str, name: &str) -> McpExposedTool {
	McpExposedTool {
		server:       server.to_string(),
		name:         name.to_string(),
		exposed_name: format!("mcp__{server}__{name}"),
		description:  format!("{server} {name}"),
		input_schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
	}
}

fn tool_view(server: &str, name: &str, enabled: bool, denied: bool) -> McpToolView {
	McpToolView {
		name: name.to_string(),
		exposed_name: format!("mcp__{server}__{name}"),
		description: format!("{server} {name}"),
		enabled,
		denied,
	}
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
			tools:      {
				let mut tools = vec![read_view(s.tool_on, s.denied)];
				for extra in &s.extras {
					let denied = s.denied_names.contains(&extra.exposed_name);
					let enabled = !s.off_names.contains(&extra.exposed_name);
					tools.push(tool_view(&extra.server, &extra.name, enabled, denied));
				}
				tools
			},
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
		let extras = {
			let s = self.state.lock().expect("state");
			if !s.enabled || !s.trusted || s.rug_pull {
				return Ok(Vec::new());
			}
			s.extras.clone()
		};
		let mut out = vec![McpExposedTool {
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
		}];
		out.extend(extras);
		Ok(out)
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
		enabled:      true,
		trusted:      true,
		rug_pull:     false,
		tool_on:      true,
		denied:       false,
		extras:       Vec::new(),
		denied_names: Vec::new(),
		off_names:    Vec::new(),
		calls:        Vec::new(),
		trusts:       Vec::new(),
		refreshes:    Vec::new(),
		sets:         Vec::new(),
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
	let cases: [(&str, fn(&mut FakeMcpState)); 5] = [
		("untrusted", |s: &mut FakeMcpState| s.trusted = false),
		("rug_pull", |s: &mut FakeMcpState| s.rug_pull = true),
		("denied", |s: &mut FakeMcpState| s.denied = true),
		("disabled_tool", |s: &mut FakeMcpState| s.tool_on = false),
		("disabled_server", |s: &mut FakeMcpState| s.enabled = false),
	];
	for (label, mutate) in cases {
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
	use crate::ports::Policy as _;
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
		permissions_tool_overrides: BTreeMap::from([(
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

/// Approval port that flips shared fake state mid-request (a
/// rug-pull landing while the prompt is open) before answering.
struct FlipApproval {
	state:    Arc<Mutex<FakeMcpState>>,
	decision: ApprovalDecision,
	prompts:  Arc<Mutex<Vec<ApprovalPrompt>>>,
}

#[async_trait::async_trait]
impl ApprovalPort for FlipApproval {
	async fn request(&self, prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
		self.prompts.lock().expect("prompts").push(prompt);
		self.state.lock().expect("state").rug_pull = true;
		self.decision.clone()
	}

	fn respond(&self, _request_id: &str, _decision: ApprovalDecision) -> Result<()> {
		Ok(())
	}

	fn set_foreground(&self, _active: bool) {}
}

fn definition_names(registry: &crate::ports::ToolRegistry) -> Vec<String> {
	registry
		.definitions()
		.iter()
		.map(|d| d.name.clone())
		.collect()
}

#[tokio::test]
async fn mcp_registry_exposes_only_callable_tools() {
	let state = callable_state();
	{
		let mut s = state.lock().expect("state");
		let mut bad_schema = exposed("fs", "badschema");
		bad_schema.input_schema = json!("not-an-object");
		let mut invalid_name = exposed("fs", "weird");
		invalid_name.exposed_name = "mcp__fs".to_string();
		let mut mismatch = exposed("fs", "write");
		mismatch.exposed_name = "mcp__other__write".to_string();
		s.extras = vec![
			exposed("fs", "write"),
			bad_schema,
			invalid_name,
			mismatch,
			exposed("ghost", "boo"),
			exposed("fs", "deniedtool"),
			exposed("fs", "offtool"),
			exposed("fs", "read"),
		];
		// Host budget classification flags (mirrored onto the view):
		// deniedtool is budget-denied, offtool is disabled.
		s.denied_names = vec!["mcp__fs__deniedtool".to_string()];
		s.off_names = vec!["mcp__fs__offtool".to_string()];
	}
	let host =
		host_with_mcp(Arc::clone(&state), Arc::new(AllowPolicy), Arc::new(AllowApproval), Vec::new());
	let registry = host.refresh_mcp_registry().await.expect("registry");
	let names = definition_names(&registry);
	assert!(names.contains(&"mcp__fs__read".to_string()), "canonical kept: {names:?}");
	assert!(names.contains(&"mcp__fs__write".to_string()), "write kept: {names:?}");
	assert!(!names.contains(&"mcp__fs__badschema".to_string()), "non-object schema dropped");
	assert!(!names.contains(&"mcp__fs__weird".to_string()), "invalid name dropped");
	assert!(!names.contains(&"mcp__other__write".to_string()), "mismatched identity dropped");
	assert!(!names.contains(&"mcp__ghost__boo".to_string()), "unknown server dropped");
	assert!(!names.contains(&"mcp__fs__deniedtool".to_string()), "budget-denied dropped");
	assert!(!names.contains(&"mcp__fs__offtool".to_string()), "disabled tool dropped");
	assert!(
		names.iter().filter(|n| *n == "mcp__fs__read").count() == 1,
		"duplicate exposed name registered once: {names:?}"
	);
	// Builtins are untouched by MCP filtering.
	assert!(names.contains(&"read".to_string()), "builtin read present: {names:?}");
	assert!(names.contains(&"bash".to_string()), "builtin bash present: {names:?}");
}

#[tokio::test]
async fn mcp_registry_drops_denied_disabled_and_untrusted() {
	let cases: [(&str, fn(&mut FakeMcpState)); 5] = [
		("denied", |s: &mut FakeMcpState| s.denied = true),
		("tool_off", |s: &mut FakeMcpState| s.tool_on = false),
		("untrusted", |s: &mut FakeMcpState| s.trusted = false),
		("rug_pull", |s: &mut FakeMcpState| s.rug_pull = true),
		("server_off", |s: &mut FakeMcpState| s.enabled = false),
	];
	for (label, mutate) in cases {
		let state = callable_state();
		mutate(&mut state.lock().expect("state"));
		let host = host_with_mcp(
			Arc::clone(&state),
			Arc::new(AllowPolicy),
			Arc::new(AllowApproval),
			Vec::new(),
		);
		let registry = host.refresh_mcp_registry().await.expect("registry");
		let names = definition_names(&registry);
		assert!(
			!names.contains(&"mcp__fs__read".to_string()),
			"{label}: read must not be exposed: {names:?}"
		);
		assert!(names.contains(&"read".to_string()), "{label}: builtin read kept");
	}
}

#[tokio::test]
async fn mcp_trust_makes_tools_callable_via_rpc() {
	let state = callable_state();
	state.lock().expect("state").trusted = false;
	let host =
		host_with_mcp(Arc::clone(&state), Arc::new(AllowPolicy), Arc::new(AllowApproval), Vec::new());
	let before = host.refresh_mcp_registry().await.expect("registry");
	assert!(!definition_names(&before).contains(&"mcp__fs__read".to_string()));
	host
		.execute("mcp.trust", json!({"server": "fs", "expected_hash": HASH}))
		.await
		.expect("trust");
	let after = host.refresh_mcp_registry().await.expect("registry");
	assert!(definition_names(&after).contains(&"mcp__fs__read".to_string()));
	assert_eq!(state.lock().expect("state").trusts, vec![("fs".to_string(), HASH.to_string())]);
}

#[tokio::test]
async fn mcp_set_enabled_rebuilds_registry() {
	let state = callable_state();
	let host =
		host_with_mcp(Arc::clone(&state), Arc::new(AllowPolicy), Arc::new(AllowApproval), Vec::new());
	let on = host.refresh_mcp_registry().await.expect("registry");
	assert!(definition_names(&on).contains(&"mcp__fs__read".to_string()));
	host
		.execute("mcp.set_enabled", json!({"server": "fs", "enabled": false}))
		.await
		.expect("disable");
	let off = host.refresh_mcp_registry().await.expect("registry");
	assert!(!definition_names(&off).contains(&"mcp__fs__read".to_string()));
	host
		.execute("mcp.set_enabled", json!({"server": "fs", "enabled": true}))
		.await
		.expect("enable");
	let back = host.refresh_mcp_registry().await.expect("registry");
	assert!(definition_names(&back).contains(&"mcp__fs__read".to_string()));
	assert_eq!(state.lock().expect("state").sets, vec![
		("fs".to_string(), false),
		("fs".to_string(), true)
	]);
}

#[tokio::test]
async fn mcp_tools_appear_in_model_roster_when_trusted() {
	let state = callable_state();
	let recorded = Arc::new(Mutex::new(Vec::new()));
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(scripted_response("hello", None));
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::clone(&recorded),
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
	host.set_mcp(Some(Arc::new(FakeMcpPort::new(state))));
	let session_id = create_session(&host).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	for _ in 0..600 {
		if !recorded.lock().expect("recorded").is_empty() {
			break;
		}
		tokio::time::sleep(std::time::Duration::from_millis(5)).await;
	}
	let recorded = recorded.lock().expect("recorded");
	assert!(!recorded.is_empty(), "model stream called");
	assert!(
		recorded[0].tool_names.iter().any(|n| n == "mcp__fs__read"),
		"mcp tool in roster: {:?}",
		recorded[0].tool_names
	);
	assert!(
		recorded[0].tool_names.iter().any(|n| n == "read"),
		"builtin read still in roster: {:?}",
		recorded[0].tool_names
	);
}

#[tokio::test]
async fn mcp_no_port_means_no_mcp_tools_anywhere() {
	// Portability: without a host port the default registry carries
	// no dynamic tools and the initial registry is the plain base.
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
	let registry = host.refresh_mcp_registry().await.expect("registry");
	let names = definition_names(&registry);
	assert!(
		!names.iter().any(|n| n.starts_with("mcp__")),
		"no dynamic tools without a port: {names:?}"
	);
	assert!(names.contains(&"read".to_string()));
}

#[tokio::test]
async fn mcp_rug_pull_during_approval_blocks_call() {
	let state = callable_state();
	let approval = Arc::new(FlipApproval {
		state:    Arc::clone(&state),
		decision: ApprovalDecision::Allow,
		prompts:  Arc::new(Mutex::new(Vec::new())),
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
		"rug-pull after approval must block the port call"
	);
	let results = tool_result_texts(&sink_events.lock().expect("events"));
	assert!(
		results.iter().any(|t| t.contains("rug pull")),
		"re-verify reason surfaced: {results:?}"
	);
}

#[tokio::test]
async fn mcp_remembered_approval_still_reverifies() {
	let state = callable_state();
	let approval = Arc::new(RecordingApproval {
		prompts:  Arc::new(Mutex::new(Vec::new())),
		decision: Arc::new(Mutex::new(ApprovalDecision::AllowAlways {
			patterns: vec!["mcp__fs__read:mcp://*".to_string()],
		})),
	});
	let prompts = Arc::clone(&approval.prompts);
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(tool_response());
	responses.push_back(scripted_response("turn one", None));
	responses.push_back(tool_response());
	responses.push_back(scripted_response("turn two", None));
	let sink_events = Arc::new(Mutex::new(Vec::new()));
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
		prompt_policy(),
		approval,
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	host.set_mcp(Some(Arc::new(FakeMcpPort::new(Arc::clone(&state)))));
	let session_id = create_session(&host).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "read it", "model": "m"}),
		)
		.await
		.expect("prompt one");
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(state.lock().expect("state").calls.len(), 1, "first turn called the port");
	assert_eq!(prompts.lock().expect("prompts").len(), 1, "first turn prompted");

	// Rug-pull lands between turns; the remembered approval must
	// not bypass the roster gate on the second turn.
	state.lock().expect("state").rug_pull = true;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "read again", "model": "m"}),
		)
		.await
		.expect("prompt two");
	wait_for_completed(&sink_events, 2).await;
	assert_eq!(
		state.lock().expect("state").calls.len(),
		1,
		"remembered approval must not bypass rug-pull gate"
	);
	assert_eq!(prompts.lock().expect("prompts").len(), 1, "no second prompt needed");
	let results = tool_result_texts(&sink_events.lock().expect("events"));
	assert!(
		results.iter().any(|t| t.contains("rug pull")),
		"block reason surfaced on remembered path: {results:?}"
	);
}

#[tokio::test]
async fn mcp_allow_always_is_never_remembered() {
	let state = callable_state();
	let approval = Arc::new(RecordingApproval {
		prompts:  Arc::new(Mutex::new(Vec::new())),
		decision: Arc::new(Mutex::new(ApprovalDecision::AllowAlways {
			patterns: vec!["mcp__fs__read:mcp://*".to_string()],
		})),
	});
	let prompts = Arc::clone(&approval.prompts);
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(tool_response());
	responses.push_back(scripted_response("turn one", None));
	responses.push_back(tool_response());
	responses.push_back(scripted_response("turn two", None));
	let sink_events = Arc::new(Mutex::new(Vec::new()));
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
		prompt_policy(),
		approval,
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	host.set_mcp(Some(Arc::new(FakeMcpPort::new(Arc::clone(&state)))));
	let session_id = create_session(&host).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "read it", "model": "m"}),
		)
		.await
		.expect("prompt one");
	wait_for_completed(&sink_events, 1).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "read again", "model": "m"}),
		)
		.await
		.expect("prompt two");
	wait_for_completed(&sink_events, 2).await;
	assert_eq!(prompts.lock().expect("prompts").len(), 2, "each MCP call re-prompts");
	assert_eq!(state.lock().expect("state").calls.len(), 2, "both approved calls run");
}

#[tokio::test]
async fn mcp_prompt_mode_allow_override_still_requires_approval() {
	let state = callable_state();
	let approval = Arc::new(RecordingApproval {
		prompts:  Arc::new(Mutex::new(Vec::new())),
		decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
	});
	let prompts = Arc::clone(&approval.prompts);
	let policy = Arc::new(ToolPolicy::from_app_config(&crate::config::AppConfig {
		permissions_mode: PermissionMode::Prompt,
		permissions_tool_overrides: BTreeMap::from([(
			"mcp__fs__read".to_string(),
			PolicyAction::Allow,
		)]),
		..crate::config::AppConfig::default()
	}));
	let (host, sink_events, session_id) = prompt_mode_host(state.clone(), approval, policy).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "read it", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(
		prompts.lock().expect("prompts").len(),
		1,
		"Prompt-mode Allow override must still prompt for mcp__*"
	);
	let calls = state.lock().expect("state").calls.clone();
	assert_eq!(calls.len(), 1, "approved call reaches the port");
}

#[tokio::test]
async fn mcp_call_without_prompt_mode_is_denied() {
	// YOLO/Accept (default Allow or explicit Ask/Allow overrides) must
	// fail closed without prompting or touching the port.
	let policies = [
		ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Yolo,
			..crate::config::AppConfig::default()
		}),
		ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Yolo,
			permissions_tool_overrides: BTreeMap::from([(
				"mcp__fs__read".to_string(),
				PolicyAction::Ask,
			)]),
			..crate::config::AppConfig::default()
		}),
		ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Accept,
			..crate::config::AppConfig::default()
		}),
		ToolPolicy::from_app_config(&crate::config::AppConfig {
			permissions_mode: PermissionMode::Accept,
			permissions_tool_overrides: BTreeMap::from([(
				"mcp__fs__read".to_string(),
				PolicyAction::Allow,
			)]),
			..crate::config::AppConfig::default()
		}),
	];
	for policy in policies {
		let state = callable_state();
		let approval = Arc::new(RecordingApproval {
			prompts:  Arc::new(Mutex::new(Vec::new())),
			decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
		});
		let prompts = Arc::clone(&approval.prompts);
		let (host, sink_events, session_id) =
			prompt_mode_host(state.clone(), approval, Arc::new(policy)).await;
		host
			.execute(
				"turn.prompt",
				json!({
					"session_id": session_id,
					"prompt_id": "p1",
					"text": "read it",
					"model": "m"
				}),
			)
			.await
			.expect("prompt");
		wait_for_completed(&sink_events, 1).await;
		assert!(prompts.lock().expect("prompts").is_empty(), "guard denies before prompting");
		assert!(state.lock().expect("state").calls.is_empty(), "guard denies before port");
		let results = tool_result_texts(&sink_events.lock().expect("events"));
		assert!(
			results.iter().any(|t| t.contains("prompt mode")),
			"non-Prompt guard reason surfaced: {results:?}"
		);
	}
}

#[tokio::test]
async fn mcp_rpc_rejects_malformed_params() {
	let state = callable_state();
	let host =
		host_with_mcp(Arc::clone(&state), Arc::new(AllowPolicy), Arc::new(AllowApproval), Vec::new());
	for (method, params) in [
		("mcp.set_enabled", json!({"server": "fs"})),
		("mcp.set_enabled", json!({"server": "fs", "enabled": "yes"})),
		("mcp.set_enabled", json!({"server": "fs", "enabled": true, "extra": 1})),
		("mcp.trust", json!({"server": "fs"})),
		("mcp.trust", json!({"expected_hash": HASH})),
		("mcp.trust", json!({"server": 42, "expected_hash": HASH})),
		("mcp.refresh", json!({"server": 42})),
		("mcp.list", json!({"bogus": true})),
	] {
		let err = host
			.execute(method, params)
			.await
			.expect_err("malformed params must fail");
		assert_eq!(err.code, ErrorCode::InvalidRequest, "{method}");
	}
	let s = state.lock().expect("state");
	assert!(
		s.sets.is_empty() && s.trusts.is_empty() && s.refreshes.is_empty(),
		"malformed params never reach the port"
	);
}

fn two_call_response() -> ModelResponse {
	ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:                "c1".to_string(),
				name:              "mcp__fs__read".to_string(),
				arguments:         json!({"path": "a.txt"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c2".to_string(),
				name:              "mcp__fs__read".to_string(),
				arguments:         json!({"path": "b.txt"}),
				thought_signature: None,
			},
		],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	}
}

async fn two_call_prompt_host(
	state: Arc<Mutex<FakeMcpState>>,
	approval: Arc<dyn ApprovalPort>,
) -> (Arc<AppHost>, Arc<Mutex<Vec<AgentEvent>>>, String) {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(two_call_response());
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
		prompt_policy(),
		approval,
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	host.set_mcp(Some(Arc::new(FakeMcpPort::new(state))));
	let session_id = create_session(&host).await;
	(host, sink_events, session_id)
}

#[tokio::test]
async fn mcp_two_call_batch_allowed_in_prompt_mode() {
	// P1 regression: two consecutive MCP calls must take the gated
	// sequential path (Exclusive) and prompt per call.
	let state = callable_state();
	let approval = Arc::new(RecordingApproval {
		prompts:  Arc::new(Mutex::new(Vec::new())),
		decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
	});
	let prompts = Arc::clone(&approval.prompts);
	let (host, sink_events, session_id) = two_call_prompt_host(state.clone(), approval).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "read both", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(prompts.lock().expect("prompts").len(), 2, "one approval per MCP call");
	let calls = state.lock().expect("state").calls.clone();
	assert_eq!(calls.len(), 2, "both calls reached port: {calls:?}");
	assert!(calls.iter().all(|(_, name, _)| name == "read"));
}

#[tokio::test]
async fn mcp_two_call_batch_fails_closed_on_rug_pull() {
	// P1 regression: a rug-pull landing before a two-call step must
	// deny both slots without reaching the port, even though the
	// stale proxies remain in the actor registry.
	let state = callable_state();
	state.lock().expect("state").rug_pull = true;
	let approval = Arc::new(RecordingApproval {
		prompts:  Arc::new(Mutex::new(Vec::new())),
		decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
	});
	let prompts = Arc::clone(&approval.prompts);
	let (host, sink_events, session_id) = two_call_prompt_host(state.clone(), approval).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "read both", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert!(state.lock().expect("state").calls.is_empty(), "blocked batch never reaches port");
	assert!(prompts.lock().expect("prompts").is_empty(), "gate runs before approval");
	let results = tool_result_texts(&sink_events.lock().expect("events"));
	assert!(
		results.iter().filter(|t| t.contains("rug pull")).count() >= 2,
		"both slots denied with rug-pull reason: {results:?}"
	);
}

fn mcp_actor(
	state: Arc<Mutex<FakeMcpState>>,
	policy: Arc<dyn Policy>,
	approval: Arc<dyn ApprovalPort>,
) -> SessionActor {
	let mut actor = xd_actor(policy, approval);
	actor.mcp = Arc::new(FakeMcpPort::new(Arc::clone(&state)));
	// Stale proxy deliberately registered: the gate, not the
	// registry, must decide callability.
	let registry =
		crate::tools::registry_with_mcp_tools((*actor.registry).clone(), vec![exposed("fs", "read")]);
	actor.registry = Arc::new(registry);
	actor
}

#[tokio::test]
async fn mcp_nested_xd_allowed_when_trusted() {
	let state = callable_state();
	let approval = Arc::new(RecordingApproval {
		prompts:  Arc::new(Mutex::new(Vec::new())),
		decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
	});
	let prompts = Arc::clone(&approval.prompts);
	let mut actor = mcp_actor(state.clone(), prompt_policy(), approval);
	let (_tx, cancel) = watch::channel(false);
	let outcome = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://mcp__fs__read", "content": "{\"path\":\"a.txt\"}"}),
			&cancel,
			"outer-1",
		)
		.await
		.expect("trusted nested call runs");
	assert!(outcome.ok, "nested result ok: {outcome:?}");
	assert_eq!(prompts.lock().expect("prompts").len(), 1, "nested prompt shown");
	assert_eq!(state.lock().expect("state").calls, vec![(
		"fs".to_string(),
		"read".to_string(),
		json!({"path": "a.txt"})
	)]);
}

#[tokio::test]
async fn mcp_nested_xd_fails_closed_on_rug_pull_and_untrusted() {
	let cases: [(&str, fn(&mut FakeMcpState)); 2] = [
		("rug_pull", |s: &mut FakeMcpState| s.rug_pull = true),
		("untrusted", |s: &mut FakeMcpState| s.trusted = false),
	];
	for (label, mutate) in cases {
		let state = callable_state();
		mutate(&mut state.lock().expect("state"));
		let mut actor = mcp_actor(
			state.clone(),
			prompt_policy(),
			Arc::new(RecordingApproval {
				prompts:  Arc::new(Mutex::new(Vec::new())),
				decision: Arc::new(Mutex::new(ApprovalDecision::Allow)),
			}),
		);
		let (_tx, cancel) = watch::channel(false);
		let error = actor
			.execute_tool_inner(
				"write",
				&json!({"path": "xd://mcp__fs__read", "content": "{\"path\":\"a.txt\"}"}),
				&cancel,
				"outer-1",
			)
			.await
			.expect_err("nested call must fail closed");
		assert_eq!(error.code, ErrorCode::Denied, "{label}: {error:?}");
		assert!(
			state.lock().expect("state").calls.is_empty(),
			"{label}: port never called via xd://"
		);
	}
}

#[tokio::test]
async fn mcp_nested_xd_denied_without_prompt_mode() {
	// Even with a callable roster and Allow policy, `xd://` MCP
	// dispatch must require Prompt mode (interactive approval),
	// mirroring depth-0.
	let state = callable_state();
	let mut actor = mcp_actor(state.clone(), Arc::new(AllowPolicy), Arc::new(AllowApproval));
	let (_tx, cancel) = watch::channel(false);
	let error = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://mcp__fs__read", "content": "{\"path\":\"a.txt\"}"}),
			&cancel,
			"outer-1",
		)
		.await
		.expect_err("non-Prompt nested MCP must be denied");
	assert_eq!(error.code, ErrorCode::Denied);
	assert!(state.lock().expect("state").calls.is_empty());
}

#[tokio::test]
async fn mcp_set_tool_registry_clears_stale_cache() {
	// P3: override → refresh (caches override) →
	// set_tool_registry(None) → next open must rebuild
	// default+MCP, never reuse the stale override cache.
	let state = callable_state();
	let host =
		host_with_mcp(Arc::clone(&state), Arc::new(AllowPolicy), Arc::new(AllowApproval), Vec::new());
	let tiny = Arc::new(crate::ports::ToolRegistry::new(Vec::new()));
	host.set_tool_registry(Some(Arc::clone(&tiny)));
	let cached = host
		.refresh_mcp_registry()
		.await
		.expect("refresh under override");
	assert_eq!(cached.definitions().len(), 0, "override returned as-is");
	host.set_tool_registry(None);
	let rebuilt = host
		.refresh_mcp_registry()
		.await
		.expect("rebuild after clear");
	let names = definition_names(&rebuilt);
	assert!(names.contains(&"mcp__fs__read".to_string()), "MCP rebuilt: {names:?}");
	assert!(names.contains(&"read".to_string()), "builtins back: {names:?}");
	assert!(names.len() > 1, "not the stale empty override: {names:?}");
}

#[test]
fn mcp_subagents_are_excluded_from_mcp_tools() {
	// P2 decision: subagents are MCP-excluded — no role ever names
	// `mcp__*`, so children never receive proxies or a live port.
	for role in [
		crate::tools::AgentRole::Main,
		crate::tools::AgentRole::Explorer,
		crate::tools::AgentRole::Reviewer,
	] {
		for depth in [0u32, 1, 9] {
			let names = role.allowed_tool_names(depth, 3);
			assert!(
				!names.iter().any(|n| n.starts_with("mcp__")),
				"{role:?} depth {depth} must not name MCP tools: {names:?}"
			);
		}
	}
}

#[test]
fn mcp_summary_cap_bounds_live_but_not_approval() {
	// P3: the 160-byte live summary stays bounded for MCP calls;
	// the 2000-byte approval path still carries full arguments.
	let registry =
		crate::tools::registry_with_mcp_tools(crate::tools::default_registry(), vec![exposed(
			"fs", "read",
		)]);
	let big = json!({"path": "x".repeat(5000)});
	let live = crate::args::summarize_tool_with(&registry, "mcp__fs__read", &big);
	assert!(live.len() <= 160 + "\n… [truncated]".len(), "live bounded: {}", live.len());
	assert!(!live.contains(&"x".repeat(200)), "live truncated: {live}");
	let approval = crate::args::approval_prompt_text_with(&registry, "mcp__fs__read", &big);
	assert!(approval.contains(&"x".repeat(5000)), "approval keeps full args");
}
