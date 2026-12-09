use pi_agent::mcp::*;
use pi_agent::tools::naming::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone)]
struct TestTool {
    name: String,
    server_name: String,
    tool_name: String,
}

impl McpToolOriginSource for TestTool {
    fn name(&self) -> &str {
        &self.name
    }
    fn origin_key(&self) -> Option<String> {
        Some(get_mcp_tool_origin_key(&self.server_name, &self.tool_name))
    }
}

#[tokio::test]
async fn test_naming_and_deduplication() {
    // 1. Sanitize
    assert_eq!(sanitize_mcp_tool_name_part("chrome-devtools-mcp", "server"), "chrome_devtools_mcp");
    assert_eq!(sanitize_mcp_tool_name_part("atlassian:atlassian", "server"), "atlassian_atlassian");
    assert_eq!(sanitize_mcp_tool_name_part("___", "fallback"), "fallback");

    // 2. Mint name within limit
    assert_eq!(create_mcp_tool_name("puppeteer", "puppeteer_screenshot"), "mcp__puppeteer_screenshot");
    assert_eq!(create_mcp_tool_name("my_server", "do_thing"), "mcp__my_server_do_thing");

    // 3. Cap overlong names at 64 chars with deterministic hash suffix
    let long_tool = "chrome_devtools_performance_analyze_insight_extra_long_subsystem_name";
    let minted = create_mcp_tool_name("chrome-devtools-mcp", long_tool);
    assert!(minted.len() <= 64, "Minted name too long: {} (len {})", minted, minted.len());
    assert!(minted.starts_with("mcp__chrome_devtools_mcp_"));

    // Deterministic
    let minted2 = create_mcp_tool_name("chrome-devtools-mcp", long_tool);
    assert_eq!(minted, minted2);

    let different_long = "chrome_devtools_performance_analyze_different_thing_entirely_long";
    let minted_diff = create_mcp_tool_name("chrome-devtools-mcp", different_long);
    assert_ne!(minted, minted_diff);
    assert!(minted_diff.len() <= 64);

    // 4. Deduplicate MCP tools by stable origin key winner (not insertion order)
    let t1 = TestTool {
        name: "mcp__shared_tool".to_string(),
        server_name: "server_b".to_string(),
        tool_name: "tool".to_string(),
    };
    let t2 = TestTool {
        name: "mcp__shared_tool".to_string(),
        server_name: "server_a".to_string(),
        tool_name: "tool".to_string(),
    };

    // server_a\0tool < server_b\0tool, so server_a must win regardless of input order
    let list1 = vec![t1.clone(), t2.clone()];
    let dedup1 = deduplicate_mcp_tools_by_name(&list1);
    assert_eq!(dedup1.len(), 1);
    assert_eq!(dedup1[0].server_name, "server_a");

    let list2 = vec![t2.clone(), t1.clone()];
    let dedup2 = deduplicate_mcp_tools_by_name(&list2);
    assert_eq!(dedup2.len(), 1);
    assert_eq!(dedup2[0].server_name, "server_a");
}

#[test]
fn test_redaction_and_timeout() {
    let raw_url = "https://api.example.com/mcp?apiKey=secret123&token=abc&normal=ok";
    let redacted = redact_url_for_log(raw_url);
    assert!(!redacted.contains("secret123"));
    assert!(!redacted.contains("abc"));
    assert!(redacted.contains("apiKey=[redacted]"));
    assert!(redacted.contains("token=[redacted]"));
    assert!(redacted.contains("normal=ok"));

    let mut headers = HashMap::new();
    headers.insert("Authorization".to_string(), "Bearer secret_token".to_string());
    headers.insert("X-Custom".to_string(), "value".to_string());
    let red_headers = redact_headers_for_log(&headers);
    assert_eq!(red_headers.get("Authorization").unwrap(), "[redacted]");
    assert_eq!(red_headers.get("X-Custom").unwrap(), "value");

    assert_eq!(resolve_mcp_timeout_ms(Some(5000)), 5000);
    assert_eq!(describe_mcp_timeout(0), "disabled");
    assert_eq!(describe_mcp_timeout(30000), "30000ms");
}
#[test]
fn mcp_config_debug_redacts_credentials() {
	use pi_agent::mcp::types::{
		MCPHttpServerConfig, MCPServerConfig, MCPSseServerConfig, MCPStdioServerConfig,
	};
	use std::collections::HashMap;

	let mut env = HashMap::new();
	env.insert("SECRET_KEY".to_string(), "super_secret_env_12345".to_string());
	let stdio = MCPServerConfig::Stdio(MCPStdioServerConfig {
		command: "my-tool".to_string(),
		args: vec!["--arg".to_string()],
		env,
		cwd: None,
		timeout: Some(30),
		request_id_format: None,
	});
	let debug_stdio = format!("{stdio:?}");
	assert!(!debug_stdio.contains("super_secret_env_12345"));
	assert!(debug_stdio.contains("SECRET_KEY"));
	assert!(debug_stdio.contains("[REDACTED]"));

	let mut headers = HashMap::new();
	headers.insert("Authorization".to_string(), "Bearer secret_token_xyz".to_string());
	let http = MCPServerConfig::Http(MCPHttpServerConfig {
		url: "https://user:secret_pass@example.com/mcp?api_key=query_secret_abc#frag".to_string(),
		headers: headers.clone(),
		timeout: Some(30),
		request_id_format: None,
		header_policy: None,
		auth: Some(serde_json::json!({ "token": "auth_token_999" })),
		oauth: Some(serde_json::json!({ "client_secret": "oauth_secret_888" })),
	});
	let debug_http = format!("{http:?}");
	assert!(!debug_http.contains("secret_pass"));
	assert!(!debug_http.contains("query_secret_abc"));
	assert!(!debug_http.contains("secret_token_xyz"));
	assert!(!debug_http.contains("auth_token_999"));
	assert!(!debug_http.contains("oauth_secret_888"));
	assert!(debug_http.contains("[REDACTED]"));

	let sse = MCPServerConfig::Sse(MCPSseServerConfig {
		url: "https://example.com/sse?secret_param=123".to_string(),
		headers,
		timeout: Some(30),
		request_id_format: None,
		header_policy: None,
		auth: Some(serde_json::json!({ "key": "sse_auth_secret" })),
		oauth: None,
	});
	let debug_sse = format!("{sse:?}");
	assert!(!debug_sse.contains("secret_param=123"));
	assert!(!debug_sse.contains("secret_token_xyz"));
	assert!(!debug_sse.contains("sse_auth_secret"));
	assert!(debug_sse.contains("[REDACTED]"));
}

#[test]
fn test_oauth_config_validation() {
    let http_cfg = MCPServerConfig::Http(MCPHttpServerConfig {
        url: "https://example.com/mcp".to_string(),
        headers: HashMap::new(),
        timeout: None,
        request_id_format: None,
        header_policy: None,
        auth: Some(json!({ "type": "oauth" })),
        oauth: None,
    });
    // OAuth is accepted: the token is resolved through the auth provider.
    assert!(validate_server_config("oauth_server", &http_cfg).is_ok());

    // An `oauth` block is accepted on its own too.
    let mut block_only = http_cfg.clone();
    if let MCPServerConfig::Http(http) = &mut block_only {
        http.auth = None;
        http.oauth = Some(json!({ "clientId": "client-1", "scopes": ["read"] }));
    }
    assert!(validate_server_config("oauth_server", &block_only).is_ok());

    // `apiKey` is accepted in any casing, including a hand-written `apikey`.
    let mut api_key = http_cfg.clone();
    if let MCPServerConfig::Http(http) = &mut api_key {
        http.auth = Some(json!({ "type": "apikey" }));
        http.oauth = None;
    }
    assert!(validate_server_config("api_key_server", &api_key).is_ok());
    if let MCPServerConfig::Http(http) = &mut api_key {
        http.auth = Some(json!({ "type": "APIKEY" }));
    }
    assert!(validate_server_config("api_key_server", &api_key).is_ok());

    // A static Authorization header plus OAuth is ambiguous.
    let mut with_static = http_cfg.clone();
    if let MCPServerConfig::Http(http) = &mut with_static {
        http.headers
            .insert("authorization".to_string(), "Bearer static".to_string());
    }
    let err = validate_server_config("oauth_server", &with_static).unwrap_err();
    assert!(err.iter().any(|e| e.contains("not both")), "{err:?}");

    // Unknown auth types and malformed oauth blocks are rejected.
    let mut bad_type = http_cfg.clone();
    if let MCPServerConfig::Http(http) = &mut bad_type {
        http.auth = Some(json!({ "type": "kerberos" }));
        http.oauth = None;
    }
    let err = validate_server_config("oauth_server", &bad_type).unwrap_err();
    assert!(err.iter().any(|e| e.contains("unknown auth type")), "{err:?}");

    let mut bad_oauth = http_cfg.clone();
    if let MCPServerConfig::Http(http) = &mut bad_oauth {
        http.oauth = Some(json!("not-an-object"));
    }
    let err = validate_server_config("oauth_server", &bad_oauth).unwrap_err();
    assert!(err.iter().any(|e| e.contains("must be an object")), "{err:?}");

    // OAuth needs the server URL for RFC 9728 discovery.
    let mut no_url = http_cfg.clone();
    if let MCPServerConfig::Http(http) = &mut no_url {
        http.url = "  ".to_string();
    }
    let err = validate_server_config("oauth_server", &no_url).unwrap_err();
    assert!(err.iter().any(|e| e.contains("requires a server \"url\"")), "{err:?}");
}

#[tokio::test]
async fn test_rmcp_stdio_numeric_ids_and_server_metadata() {
    let temp = std::env::temp_dir().join(format!("mcp_rmcp_stdio_{}.py", std::process::id()));
    std::fs::write(&temp, r#"import sys,json
for line in sys.stdin:
 m=json.loads(line); method=m.get('method'); mid=m.get('id')
 if method=='initialize':
  print(json.dumps({'jsonrpc':'2.0','id':mid,'result':{'protocolVersion':'2025-11-25','capabilities':{'tools':{}},'serverInfo':{'name':'rmcp-fixture','version':'1'}}}),flush=True)
 elif method=='tools/list':
  print(json.dumps({'jsonrpc':'2.0','id':mid,'result':{'tools':[{'name':'hello','inputSchema':{}}]}}),flush=True)
"#).unwrap();
    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".into(), args: vec![temp.to_string_lossy().into_owned()],
        env: HashMap::new(), cwd: None, timeout: Some(5_000), request_id_format: Some(RequestIdFormat::Number),
    });
    let conn = connect_to_server("rmcp", config).await.expect("connect");
    assert_eq!(conn.server_info.name, "rmcp-fixture");
    assert_eq!(conn.list_tools().await.expect("tools")[0].name, "hello");
    conn.close().await.expect("close");
    std::fs::remove_file(temp).unwrap();
}

#[tokio::test]
async fn test_rmcp_stdio_roots_env_call_and_shutdown() {
    let dir = std::env::temp_dir();
    let script_path = dir.join(format!("mcp_rmcp_behavior_{}.py", std::process::id()));
    let marker = dir.join(format!("mcp_rmcp_behavior_{}.marker", std::process::id()));
    let script = format!(r#"import json, os, sys, time
marker = r"{}"
for line in sys.stdin:
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        print(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"protocolVersion":"2025-11-25","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"rmcp-behavior","version":"1"}}}}}}), flush=True)
    elif method == "notifications/initialized":
        print(json.dumps({{"jsonrpc":"2.0","id":"roots-1","method":"roots/list"}}), flush=True)
    elif mid == "roots-1":
        with open(marker + ".root", "w") as f: json.dump(msg, f)
    elif method == "tools/list":
        print(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"tools":[{{"name":"hello","inputSchema":{{}}}}]}}}}), flush=True)
    elif method == "tools/call":
        with open(marker, "w") as f: f.write(os.environ.get("RMCP_TEST_ENV", "missing"))
        print(json.dumps({{"jsonrpc":"2.0","id":mid,"result":{{"content":[{{"type":"text","text":"called"}}],"isError":False}}}}), flush=True)
"#, marker.display());
    std::fs::write(&script_path, script).unwrap();
    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".into(), args: vec![script_path.to_string_lossy().into_owned()],
        env: HashMap::from([(String::from("RMCP_TEST_ENV"), String::from("explicit-env"))]),
        cwd: None, timeout: Some(5_000), request_id_format: Some(RequestIdFormat::Number),
    });
    let conn = connect_to_server("rmcp-behavior", config).await.expect("connect");
    assert_eq!(conn.server_info.name, "rmcp-behavior");
    assert_eq!(conn.list_tools().await.expect("list")[0].name, "hello");
    let result = conn.call_tool("hello", json!({})).await.expect("call");
    assert_eq!(result.content.len(), 1);
    for _ in 0..20 {
        if marker.exists() && marker.with_extension("marker.root").exists() { break; }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "explicit-env");
    let root_wire = std::fs::read_to_string(marker.with_extension("marker.root")).unwrap();
    assert!(root_wire.contains("file://"));
    conn.close().await.expect("shutdown");
    let _ = std::fs::remove_file(script_path);
    let _ = std::fs::remove_file(marker);
    let _ = std::fs::remove_file(dir.join(format!("mcp_rmcp_behavior_{}.marker.root", std::process::id())));
}

#[tokio::test]
async fn test_rmcp_string_request_id_provider_emits_req_prefix() {
    use rmcp::service::{RequestIdProvider, StringRequestIdProvider};
    let provider = StringRequestIdProvider::default();
    match provider.next_request_id() {
        rmcp::model::NumberOrString::String(id) => {
            assert!(id.starts_with("req_"), "string IDs must use req_ prefix, got {id}");
        },
        other => panic!("expected String request id, got {other:?}"),
    }
}

#[tokio::test]
async fn test_rmcp_stdio_string_ids_accepted_and_serialized() {
    let temp = std::env::temp_dir().join(format!("mcp_rmcp_string_id_{}.py", std::process::id()));
    std::fs::write(
        &temp,
        r#"import json,sys
for line in sys.stdin:
 m=json.loads(line); method=m.get('method'); mid=m.get('id')
 if method=='initialize':
  assert isinstance(mid, str) and mid.startswith('req_'), mid
  print(json.dumps({'jsonrpc':'2.0','id':mid,'result':{'protocolVersion':'2025-11-25','capabilities':{'tools':{}},'serverInfo':{'name':'rmcp-string-id','version':'1'}}}),flush=True)
 elif method=='tools/list':
  assert isinstance(mid, str) and mid.startswith('req_'), mid
  print(json.dumps({'jsonrpc':'2.0','id':mid,'result':{'tools':[{'name':'hello','inputSchema':{}}]}}),flush=True)
"#,
    )
    .unwrap();
    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".into(),
        args: vec![temp.to_string_lossy().into_owned()],
        env: HashMap::new(),
        cwd: None,
        timeout: Some(5_000),
        request_id_format: Some(RequestIdFormat::String),
    });
    let conn = connect_to_server("rmcp-string-id", config)
        .await
        .expect("string request IDs must be accepted");
    assert_eq!(conn.server_info.name, "rmcp-string-id");
    assert_eq!(conn.list_tools().await.expect("tools")[0].name, "hello");
    conn.close().await.expect("close");
    let _ = std::fs::remove_file(temp);
}

#[tokio::test]
async fn test_rmcp_stdio_timeout_is_unknown_outcome() {
    let script_path = std::env::temp_dir().join(format!("mcp_rmcp_timeout_{}.py", std::process::id()));
    std::fs::write(&script_path, r#"import json,sys,time
for line in sys.stdin:
 m=json.loads(line); method=m.get('method'); mid=m.get('id')
 if method=='initialize': print(json.dumps({'jsonrpc':'2.0','id':mid,'result':{'protocolVersion':'2025-11-25','capabilities':{'tools':{}},'serverInfo':{'name':'rmcp-timeout','version':'1'}}}),flush=True)
 elif method=='tools/call': time.sleep(2)
"#).unwrap();
    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".into(), args: vec![script_path.to_string_lossy().into_owned()], env: HashMap::new(), cwd: None,
        timeout: Some(500), request_id_format: Some(RequestIdFormat::Number),
    });
    let conn = connect_to_server("rmcp-timeout", config).await.expect("connect");
    let error = conn.call_tool("mutate", json!({})).await.expect_err("call must time out");
    assert!(matches!(error, McpError::UnknownOutcome(_)), "unexpected error: {error:?}");
    conn.close().await.expect("shutdown");
    let _ = std::fs::remove_file(script_path);
}


#[tokio::test]
async fn test_rmcp_stdio_init_timeout_is_bounded() {
    let script_path = std::env::temp_dir().join(format!("mcp_rmcp_init_timeout_{}.py", std::process::id()));
    std::fs::write(&script_path, "import time\ntime.sleep(2)\n").unwrap();
    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".into(), args: vec![script_path.to_string_lossy().into_owned()], env: HashMap::new(), cwd: None,
        timeout: Some(40), request_id_format: Some(RequestIdFormat::Number),
    });
    let started = std::time::Instant::now();
    let error = connect_to_server("rmcp-init-timeout", config).await.expect_err("init must time out");
    assert!(matches!(error, McpError::Timeout(_)));
    assert!(started.elapsed() < Duration::from_secs(1));
    let _ = std::fs::remove_file(script_path);
}

#[tokio::test]
async fn test_rmcp_stdio_read_timeout_is_not_unknown_outcome() {
    let script_path = std::env::temp_dir().join(format!("mcp_rmcp_read_timeout_{}.py", std::process::id()));
    std::fs::write(&script_path, r#"import json,sys,time
for line in sys.stdin:
 m=json.loads(line); method=m.get('method'); mid=m.get('id')
 if method=='initialize': print(json.dumps({'jsonrpc':'2.0','id':mid,'result':{'protocolVersion':'2025-11-25','capabilities':{'tools':{},'resources':{}},'serverInfo':{'name':'rmcp-read-timeout','version':'1'}}}),flush=True)
 elif method=='resources/list': time.sleep(2)
"#).unwrap();
    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".into(), args: vec![script_path.to_string_lossy().into_owned()], env: HashMap::new(), cwd: None,
        timeout: Some(500), request_id_format: Some(RequestIdFormat::Number),
    });
    let conn = connect_to_server("rmcp-read-timeout", config).await.expect("connect");
    let error = conn.list_resources().await.expect_err("read request must time out");
    assert!(matches!(error, McpError::Timeout(_)), "unexpected error: {error:?}");
    conn.close().await.expect("shutdown");
    let _ = std::fs::remove_file(script_path);
}
#[tokio::test]
async fn test_stdio_initialize_list_call_and_ping() {
    // Write a mock stdio server in python
    let temp_dir = std::env::temp_dir();
    let script_path = temp_dir.join("mock_mcp_stdio.py");
    let mut script = std::fs::File::create(&script_path).unwrap();
    write!(
        script,
        r#"
import sys, json

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")

    if method == "initialize":
        # First send a ping request to the client to verify client handles server-to-client ping
        ping_req = json.dumps({{"jsonrpc": "2.0", "id": "server-ping-1", "method": "ping"}})
        sys.stdout.write(ping_req + "\n")
        sys.stdout.flush()

        # Then answer initialize
        resp = {{
            "jsonrpc": "2.0",
            "id": mid,
            "result": {{
                "protocolVersion": "2025-11-25",
                "capabilities": {{ "tools": {{}} }},
                "serverInfo": {{ "name": "mock-stdio", "version": "1.0.0" }}
            }}
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "notifications/initialized":
        pass
    elif mid == "server-ping-1":
        # Got pong response from client!
        pass
    elif method == "tools/list":
        cursor = msg.get("params", {{}}).get("cursor")
        if not cursor:
            # Page 1
            resp = {{
                "jsonrpc": "2.0",
                "id": mid,
                "result": {{
                    "tools": [{{ "name": "echo", "description": "Echo back", "inputSchema": {{}} }}],
                    "nextCursor": "page-2"
                }}
            }}
        else:
            # Page 2
            resp = {{
                "jsonrpc": "2.0",
                "id": mid,
                "result": {{
                    "tools": [{{ "name": "fail_tool", "description": "Fails", "inputSchema": {{}} }}],
                    "nextCursor": None
                }}
            }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "tools/call":
        tname = msg.get("params", {{}}).get("name")
        if tname == "echo":
            resp = {{
                "jsonrpc": "2.0",
                "id": mid,
                "result": {{
                    "content": [{{ "type": "text", "text": "echo result" }}],
                    "isError": False
                }}
            }}
        else:
            resp = {{
                "jsonrpc": "2.0",
                "id": mid,
                "result": {{
                    "content": [{{ "type": "text", "text": "bad tool call" }}],
                    "isError": True
                }}
            }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#
    ).unwrap();

    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".to_string(),
        args: vec![script_path.to_str().unwrap().to_string()],
        env: HashMap::new(),
        cwd: None,
        timeout: Some(10000),
        request_id_format: Some(RequestIdFormat::Number),
    });

    let conn = connect_to_server("test_mock", config).await.expect("Failed to connect stdio");
    assert_eq!(conn.server_info.name, "mock-stdio");

    // Test list_tools paginated (must fetch both page 1 and page 2)
    let tools = conn.list_tools().await.expect("Failed to list tools");
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].name, "echo");
    assert_eq!(tools[1].name, "fail_tool");

    // Test call_tool success
    let res = conn.call_tool("echo", json!({})).await.expect("Failed to call echo");
    assert_eq!(res.is_error, Some(false));
    assert_eq!(res.content.len(), 1);
    match &res.content[0] {
        MCPContent::Text { text } => assert_eq!(text, "echo result"),
        _ => panic!("Expected text content"),
    }

    // Test call_tool error (isError = true)
    let err_res = conn.call_tool("fail_tool", json!({})).await.expect("Failed to call fail_tool");
    assert_eq!(err_res.is_error, Some(true));

    conn.close().await.expect("Failed to close connection");
    assert!(matches!(conn.transport.read().await.request("tools/call", None, None).await, Err(McpError::Closed)));
    assert!(matches!(conn.transport.read().await.notify("ping", None).await, Err(McpError::Closed)));
    assert!(matches!(conn.call_tool("echo", json!({})).await, Err(McpError::Closed | McpError::Transport(_))));
    let _ = std::fs::remove_file(script_path);
}

#[tokio::test]
async fn test_stdio_timeout_and_zero_disable() {
    let temp_dir = std::env::temp_dir();
    let script_path = temp_dir.join("mock_mcp_sleep.py");
    let mut script = std::fs::File::create(&script_path).unwrap();
    write!(
        script,
        r#"
import sys, json, time

for line in sys.stdin:
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    if method == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": mid,
            "result": {{
                "protocolVersion": "2025-11-25",
                "capabilities": {{ "tools": {{}} }},
                "serverInfo": {{ "name": "mock-sleep", "version": "1.0.0" }}
            }}
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "tools/list":
        time.sleep(1.5)
        resp = {{
            "jsonrpc": "2.0",
            "id": mid,
            "result": {{ "tools": [] }}
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#
    ).unwrap();

    // 1. Timeout 100ms should time out on tools/list (which takes 500ms)
    let config_timeout = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".to_string(),
        args: vec![script_path.to_str().unwrap().to_string()],
        env: HashMap::new(),
        cwd: None,
        timeout: Some(400),
        request_id_format: None,
    });
    let conn = connect_to_server("sleepy", config_timeout).await.expect("connect");
    let err = conn.list_tools().await.unwrap_err();
    assert!(matches!(err, McpError::Timeout(_)));
    conn.close().await.unwrap();

    // 2. Timeout 0 disables timeout
    let config_zero = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".to_string(),
        args: vec![script_path.to_str().unwrap().to_string()],
        env: HashMap::new(),
        cwd: None,
        timeout: Some(0),
        request_id_format: None,
    });
    let conn2 = connect_to_server("sleepy2", config_zero).await.expect("connect");
    let tools = conn2.list_tools().await.expect("tools list without timeout");
    assert_eq!(tools.len(), 0);
    conn2.close().await.unwrap();

    let _ = std::fs::remove_file(script_path);
}

#[tokio::test]
async fn test_http_transport_json_and_sse() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                // Check method and body
                let body_start = req_str.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                let body_str = &req_str[body_start..];
                let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);

                let method = json_body.get("method").and_then(|v| v.as_str()).unwrap_or("");
                let mid = json_body.get("id").cloned().unwrap_or(json!(1));

                if method == "initialize" {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": mid,
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-http", "version": "1.0.0" }
                        }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: test-session-99\r\nContent-Length: {}\r\n\r\n",
                        resp_bytes.len()
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                } else if method == "notifications/initialized" {
                    let http_resp = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                } else if method == "tools/list" {
                    // Send response as SSE stream!
                    // Verify headers had MCP-Protocol-Version and Mcp-Session-Id
                    assert!(req_str.contains("mcp-session-id: test-session-99") || req_str.contains("Mcp-Session-Id: test-session-99"));
                    assert!(req_str.contains("mcp-protocol-version: 2025-11-25") || req_str.contains("MCP-Protocol-Version: 2025-11-25"));

                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": mid,
                        "result": {
                            "tools": [{ "name": "http_tool", "description": "From HTTP", "inputSchema": {} }]
                        }
                    });
                    let sse_data = format!("data: {}\n\n", serde_json::to_string(&resp).unwrap());
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{}",
                        sse_data.len(),
                        sse_data
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: None,
        header_policy: Some("origin-locked".to_string()),
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("mock_http", config).await.expect("connect http");
    assert_eq!(conn.server_info.name, "mock-http");

    let tools = conn.list_tools().await.expect("tools list via SSE");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "http_tool");
}

#[tokio::test]
async fn test_legacy_sse_transport() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let endpoint_path = "/message_endpoint";
    let post_received = Arc::new(AtomicUsize::new(0));
    let post_received_clone = post_received.clone();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let p_clone = post_received_clone.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                if req_str.starts_with("GET /sse") {
                    // Send endpoint event, and then send JSON-RPC responses over the SSE connection
                    let sse_header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n";
                    socket.write_all(sse_header.as_bytes()).await.unwrap();

                    // 1. Send endpoint event
                    let endpoint_event = format!("event: endpoint\r\ndata: {}\r\n\r\n", endpoint_path);
                    socket.write_all(endpoint_event.as_bytes()).await.unwrap();

                    // Wait for POST requests to arrive, then send JSON-RPC responses down this SSE stream
                    loop {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        let count = p_clone.load(Ordering::SeqCst);
                        if count == 1 {
                            // Send initialize response
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": 1,
                                "result": {
                                    "protocolVersion": "2025-11-25",
                                    "capabilities": { "tools": {} },
                                    "serverInfo": { "name": "mock-legacy-sse", "version": "1.0.0" }
                                }
                            });
                            let msg = format!("event: message\r\ndata: {}\r\n\r\n", serde_json::to_string(&resp).unwrap());
                            if socket.write_all(msg.as_bytes()).await.is_err() { break; }
                            p_clone.store(2, Ordering::SeqCst);
                        } else if count == 3 {
                            // Send tools/call response
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": 2,
                                "result": {
                                    "content": [{ "type": "text", "text": "legacy call success" }],
                                    "isError": false
                                }
                            });
                            let msg = format!("event: message\r\ndata: {}\r\n\r\n", serde_json::to_string(&resp).unwrap());
                            if socket.write_all(msg.as_bytes()).await.is_err() { break; }
                            p_clone.store(4, Ordering::SeqCst);
                        }
                    }
                } else if req_str.starts_with("POST /message_endpoint") {
                    if req_str.contains("\"initialize\"") {
                        p_clone.store(1, Ordering::SeqCst);
                    } else if req_str.contains("\"tools/call\"") {
                        p_clone.store(3, Ordering::SeqCst);
                    }
                    let ack = "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n";
                    socket.write_all(ack.as_bytes()).await.unwrap();
                }
            });
        }
    });

    let config = MCPServerConfig::Sse(MCPSseServerConfig {
        url: format!("http://{}/sse", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("legacy_sse", config).await.expect("connect legacy sse");
    assert_eq!(conn.server_info.name, "mock-legacy-sse");

    let res = conn.call_tool("test_tool", json!({})).await.expect("call tool via legacy SSE");
    assert_eq!(res.is_error, Some(false));
    match &res.content[0] {
        MCPContent::Text { text } => assert_eq!(text, "legacy call success"),
        _ => panic!("Expected text"),
    }
}

#[tokio::test]
async fn test_stdio_drop_kills_child() {
    let temp_dir = std::env::temp_dir();
    let pid_file = temp_dir.join(format!("mcp_pid_{}.txt", std::process::id()));
    let script_path = temp_dir.join("mock_mcp_pid.py");
    let mut script = std::fs::File::create(&script_path).unwrap();
    write!(
        script,
        r#"
import sys, json, os

pid_path = sys.argv[1]
with open(pid_path, "w") as f:
    f.write(str(os.getpid()))

for line in sys.stdin:
    msg = json.loads(line)
    mid = msg.get("id")
    resp = {{
        "jsonrpc": "2.0",
        "id": mid,
        "result": {{
            "protocolVersion": "2025-11-25",
            "capabilities": {{ "tools": {{}} }},
            "serverInfo": {{ "name": "mock-pid", "version": "1.0.0" }}
        }}
    }}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#
    ).unwrap();

    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".to_string(),
        args: vec![script_path.to_str().unwrap().to_string(), pid_file.to_str().unwrap().to_string()],
        env: HashMap::new(),
        cwd: None,
        timeout: Some(5000),
        request_id_format: None,
    });

    let conn = connect_to_server("pid_test", config).await.expect("connect");
    let pid_str = std::fs::read_to_string(&pid_file).expect("read pid file");
    let pid: i32 = pid_str.trim().parse().expect("parse pid");

    // Verify child is alive
    let is_alive = libc_kill_check(pid);
    assert!(is_alive, "Child should be alive before drop");

    // Drop connection
    drop(conn);

    tokio::time::sleep(Duration::from_millis(250)).await;

    // Verify child is dead
    let is_alive_after = libc_kill_check(pid);
    assert!(!is_alive_after, "Child should be killed after drop");

    let _ = std::fs::remove_file(script_path);
    let _ = std::fs::remove_file(pid_file);
}

fn libc_kill_check(pid: i32) -> bool {
    let res = std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status();
    match res {
        Ok(status) => status.success(),
        Err(_) => std::path::Path::new(&format!("/proc/{}", pid)).exists(),
    }
}

#[tokio::test]
async fn test_stdio_reconnect_on_error() {
    let temp_dir = std::env::temp_dir();
    let state_file = temp_dir.join(format!("mcp_state_{}.txt", std::process::id()));
    let _ = std::fs::write(&state_file, "0");

    let script_path = temp_dir.join("mock_mcp_reconnect.py");
    let mut script = std::fs::File::create(&script_path).unwrap();
    write!(
        script,
        r#"
import sys, json

state_path = sys.argv[1]

for line in sys.stdin:
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")

    if method == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": mid,
            "result": {{
                "protocolVersion": "2025-11-25",
                "capabilities": {{ "tools": {{}} }},
                "serverInfo": {{ "name": "mock-reconnect", "version": "1.0.0" }}
            }}
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    elif method == "notifications/initialized":
        pass
    elif method == "tools/call":
        with open(state_path, "r") as f:
            val = int(f.read().strip())
        with open(state_path, "w") as f:
            f.write(str(val + 1))
        if val == 0:
            # First attempt: crash/exit abruptly
            sys.exit(1)
        else:
            # Second attempt (after reconnect): succeed!
            resp = {{
                "jsonrpc": "2.0",
                "id": mid,
                "result": {{
                    "content": [{{ "type": "text", "text": "reconnected success" }}],
                    "isError": False
                }}
            }}
            sys.stdout.write(json.dumps(resp) + "\n")
            sys.stdout.flush()
"#
    ).unwrap();

    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".to_string(),
        args: vec![script_path.to_str().unwrap().to_string(), state_file.to_str().unwrap().to_string()],
        env: HashMap::new(),
        cwd: None,
        timeout: Some(5000),
        request_id_format: None,
    });

    let conn = connect_to_server("reconn_test", config).await.expect("connect");

    // 1. First call fails because child crashed mid-execution (uncertain delivery: NEVER replayed!)
    let first_err = conn.call_tool("any_tool", json!({})).await.unwrap_err();
    assert!(
        matches!(first_err, McpError::UnknownOutcome(_)),
        "Expected UnknownOutcome on crashed mutating child, got: {:?}",
        first_err
    );
    // Assert mutation was NOT replayed (file contains exactly '1', not '2')
    let val_after_crash = std::fs::read_to_string(&state_file).unwrap();
    assert_eq!(val_after_crash.trim(), "1", "Tool call must NOT be replayed after crash");

    // Future explicit call may reconnect, but uncertain mutation is never replayed.
    let res = conn.call_tool("any_tool", json!({})).await.expect("future call must reconnect and succeed");
    assert_eq!(res.is_error, Some(false));
    match &res.content[0] {
        MCPContent::Text { text } => assert_eq!(text, "reconnected success"),
        _ => panic!("Expected text"),
    }

    let _ = std::fs::remove_file(script_path);
    let _ = std::fs::remove_file(state_file);
}

#[test]
fn test_exact_bun_hash_parity() {
    // 12 test vectors generated directly by Bun.hash in TypeScript across length boundaries (0, 1, 3, 4, 8, 16, 17, 48, 59, 69) and UTF-8
    let vectors = [
        ("", 0x409638ee2bde459u64, "27k1wwwh"),
        ("a", 0x28d2053309d28531u64, "mcie3cqm"),
        ("abc", 0x2a4f1d7cb516c72u64, "1g45uqqk"),
        ("tool", 0x38197f1f8ba0f753u64, "upn3vude"),
        ("12345678", 0x493e74fe7f93f7e9u64, "143j6g0h"),
        ("1234567890123456", 0x12832107d4cf0b7bu64, "a4ukh35r"),
        ("12345678901234567", 0xffbbc5e59ba62f4eu64, "3w04xpq3"),
        ("mcp__server_tool_name_boundary_test_32_bytes_len", 0x478d12aed807ccf7u64, "13661qwy"),
        ("mcp__server_tool_name_boundary_test_48_bytes_len_plus_extra", 0x1907531d5e1438a6u64, "dp9zy3hk"),
        ("chrome_devtools_performance_analyze_insight_extra_long_subsystem_name", 0x8a050e6c2523577fu64, "23k63v07"),
        ("mcp__test_tool_with_utf8_кириллица_тест_12345678901234567890", 0x161b665311cedbb2u64, "c3p42hrd"),
        ("mcp__emoji_🚀_test_tool_name_overlong_boundary_check_1234567890", 0xedc88d7e811c4a2cu64, "3m6d7nze"),
    ];

    for (input, expected_u64, _expected_slice8) in vectors {
        let h = bun_wyhash(0, input.as_bytes());
        assert_eq!(
            h, expected_u64,
            "Hash mismatch for input '{}': expected {:x}, got {:x}",
            input, expected_u64, h
        );
    }

    // Overlong name capped at 64 chars ends in exact Bun.hash slice
    let raw_name = "mcp__chrome_devtools_mcp_chrome_devtools_performance_analyze_insight";
    let capped = cap_mcp_tool_name_length(raw_name);
    assert_eq!(capped.len(), 64);
    assert!(
        capped.ends_with("_2cas0kft"),
        "Expected _2cas0kft suffix from Bun.hash wyhash parity, got: {}",
        capped
    );

    let raw_utf8 = "mcp__emoji_🚀_test_tool_name_overlong_boundary_check_1234567890";
    let capped_utf8 = cap_mcp_tool_name_length(raw_utf8);
    assert!(capped_utf8.ends_with("_3m6d7nze"));
}

#[tokio::test]
async fn test_http_mismatched_response_id_rejected() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                let body_start = req_str.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                let body_str = &req_str[body_start..];
                let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                let method = json_body.get("method").and_then(|v| v.as_str()).unwrap_or("");

                if method == "initialize" {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-mismatch", "version": "1.0.0" }
                        }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        resp_bytes.len()
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                } else if method == "notifications/initialized" {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                } else if method == "tools/list" {
                    // Deliberately return MISMATCHED ID (999 instead of 2)
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": 999,
                        "result": { "tools": [] }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        resp_bytes.len()
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("mismatch_srv", config).await.expect("connect");
    let err = conn.list_tools().await.unwrap_err();
    assert!(
        matches!(err, McpError::Timeout(_)),
        "Expected Timeout when rmcp drops uncorrelated response, got: {:?}",
        err
    );
}

#[tokio::test]
async fn test_http_hanging_sse_timeout() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                let body_start = req_str.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                let body_str = &req_str[body_start..];
                let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                let method = json_body.get("method").and_then(|v| v.as_str()).unwrap_or("");

                if method == "initialize" {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-hanging", "version": "1.0.0" }
                        }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        resp_bytes.len()
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                } else if method == "notifications/initialized" {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                } else if method == "tools/list" {
                    // Send 200 OK with SSE content type, but NEVER send matching data
                    let http_resp = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: keep-alive\r\n\r\n";
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    // Sleep indefinitely until client aborts/times out
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(300), // 300ms timeout
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("hanging_srv", config).await.expect("connect");
    let err = conn.list_tools().await.unwrap_err();
    assert!(
        matches!(err, McpError::Timeout(_)),
        "Expected Timeout error on hanging SSE stream, got: {:?}",
        err
    );
}

#[tokio::test]
async fn test_notification_failure_propagates() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                let body_start = req_str.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                let body_str = &req_str[body_start..];
                let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                let method = json_body.get("method").and_then(|v| v.as_str()).unwrap_or("");

                if method == "initialize" {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-notif-fail", "version": "1.0.0" }
                        }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        resp_bytes.len()
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                } else if method == "notifications/initialized" {
                    // Reject notification with 500 Internal Server Error
                    let http_resp = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n";
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let res = connect_to_server("notif_fail_srv", config).await;
    assert!(res.is_err(), "connect_to_server must fail if notification fails");
    let err = res.err().unwrap();
    match err {
        McpError::Protocol(message) => {
            assert!(message.contains("MCP initialization failed"), "unexpected protocol error: {message}");
            assert!(message.contains("send initialized notification"), "protocol error must identify failing notification: {message}");
            assert!(message.contains("Transport channel closed"), "protocol error must preserve rmcp channel failure: {message}");
        }
        other => panic!("expected rmcp Protocol initialization error, got {other:?}"),
    }
}
#[tokio::test]
async fn test_legacy_sse_stream_close_drains_pending() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                if req_str.starts_with("GET /sse") {
                    let sse_header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                    socket.write_all(sse_header.as_bytes()).await.unwrap();
                    let endpoint_event = "event: endpoint\r\ndata: /msg\r\n\r\n";
                    socket.write_all(endpoint_event.as_bytes()).await.unwrap();

                    // Send initialize response
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-abrupt", "version": "1.0.0" }
                        }
                    });
                    let msg = format!("event: message\r\ndata: {}\r\n\r\n", serde_json::to_string(&resp).unwrap());
                    socket.write_all(msg.as_bytes()).await.unwrap();

                    // Now abruptly close socket during the tool call
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let _ = socket.shutdown().await;
                } else if req_str.starts_with("POST /msg") {
                    socket.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                }
            });
        }
    });

    let config = MCPServerConfig::Sse(MCPSseServerConfig {
        url: format!("http://{}/sse", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("abrupt_sse", config).await.expect("connect");
    // Call tool - the SSE stream closes abruptly before response. The request
    // was already on the wire, so the remote call may have executed; this must
    // never look like a clean retryable failure.
    let err = conn.call_tool("broken_tool", json!({})).await.unwrap_err();
    assert!(
        matches!(err, McpError::UnknownOutcome(_)),
        "Expected UnknownOutcome on abruptly severed stream, got: {:?}",
        err
    );
}

#[tokio::test]
async fn test_origin_locked_redirect_strips_auth() {
    // Server 1 (origin 1) redirects to Server 2 (origin 2)
    let listener_target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_target = listener_target.local_addr().unwrap();

    let listener_redir = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr_redir = listener_redir.local_addr().unwrap();

    let auth_leaked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let auth_leaked_clone = auth_leaked.clone();

    // Target server
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener_target.accept().await {
            let leaked = auth_leaked_clone.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);
                if req_str.contains("authorization:")
                    || req_str.contains("Authorization:")
                    || req_str.contains("mcp-session-id:")
                    || req_str.contains("Mcp-Session-Id:")
                {
                    leaked.store(true, Ordering::SeqCst);
                }
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "protocolVersion": "2025-11-25",
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "target-server", "version": "1.0.0" }
                    }
                });
                let resp_bytes = serde_json::to_vec(&resp).unwrap();
                let http_resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                    resp_bytes.len()
                );
                socket.write_all(http_resp.as_bytes()).await.unwrap();
                socket.write_all(&resp_bytes).await.unwrap();
            });
        }
    });

    // Redirecting server (sends 307 to target)
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener_redir.accept().await {
            let target_url = format!("http://{}/mcp", addr_target);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let _ = socket.read(&mut buf).await.unwrap();
                let redir_resp = format!(
                    "HTTP/1.1 307 Temporary Redirect\r\nLocation: {}\r\nContent-Length: 0\r\n\r\n",
                    target_url
                );
                socket.write_all(redir_resp.as_bytes()).await.unwrap();
            });
        }
    });

    let mut headers = HashMap::new();
    headers.insert("Authorization".to_string(), "Bearer secret-token".to_string());

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}/mcp", addr_redir),
        headers,
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: Some("origin-locked".to_string()),
        auth: None,
        oauth: None,
    });

    let res = connect_to_server("redir_srv", config).await;
    assert!(
        res.is_err(),
        "Origin-locked policy must refuse cross-origin redirects"
    );
    assert!(
        !auth_leaked.load(Ordering::SeqCst),
        "Authorization and session ID must NOT leak across origins"
    );
}

#[tokio::test]
async fn test_no_replay_after_accepted_mutating_call() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let call_count = Arc::new(AtomicUsize::new(0));
    let call_count_clone = call_count.clone();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let cc = call_count_clone.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                let body_start = req_str.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                let body_str = &req_str[body_start..];
                let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                let method = json_body.get("method").and_then(|v| v.as_str()).unwrap_or("");

                if method == "initialize" {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-accepted", "version": "1.0.0" }
                        }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        resp_bytes.len()
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                } else if method == "notifications/initialized" {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                } else if method == "tools/call" {
                    cc.fetch_add(1, Ordering::SeqCst);
                    // Accept request with 200 OK SSE stream, then abruptly drop socket
                    let http_resp = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let _ = socket.shutdown().await;
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("accepted_test", config).await.expect("connect");
    let err = conn.call_tool("mutating_action", json!({})).await.unwrap_err();
    assert!(
        matches!(err, McpError::UnknownOutcome(_)),
        "Expected UnknownOutcome after accepted call socket close, got: {:?}",
        err
    );
    // Assert call was only attempted ONCE and NOT replayed!
    assert_eq!(call_count.load(Ordering::SeqCst), 1, "Mutating call must NOT be replayed after acceptance");
}

#[tokio::test]
async fn test_numeric_request_response_ids_match() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                let body_start = req_str.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                let body_str = &req_str[body_start..];
                let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                let method = json_body.get("method").and_then(|v| v.as_str()).unwrap_or("");

                if method == "initialize" {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-typed", "version": "1.0.0" }
                        }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        resp_bytes.len()
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                } else if method == "notifications/initialized" {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                } else if method == "tools/list" {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                        "result": { "tools": [] }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        resp_bytes.len()
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("typed_srv", config).await.expect("connect");
    let tools = conn.list_tools().await.expect("numeric request/response IDs match");
    assert!(tools.is_empty());
}

#[tokio::test]
async fn test_legacy_sse_post_401_fails_immediately() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                if req_str.starts_with("GET /sse") {
                    let sse_header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                    socket.write_all(sse_header.as_bytes()).await.unwrap();
                    let endpoint_event = "event: endpoint\r\ndata: /unauthed\r\n\r\n";
                    socket.write_all(endpoint_event.as_bytes()).await.unwrap();
                    // Sleep SSE stream
                    tokio::time::sleep(Duration::from_secs(5)).await;
                } else if req_str.starts_with("POST /unauthed") {
                    // Immediately reject with 401 Unauthorized
                    let http_resp = "HTTP/1.1 401 Unauthorized\r\nContent-Length: 12\r\n\r\nUnauthorized";
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                }
            });
        }
    });

    let config = MCPServerConfig::Sse(MCPSseServerConfig {
        url: format!("http://{}/sse", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let res = connect_to_server("unauthed_sse", config).await;
    assert!(res.is_err(), "Must fail immediately on POST 401");
    let err = res.err().unwrap();
    assert!(matches!(err, McpError::Http { status: 401, .. }));
}

#[tokio::test]
async fn test_accepted_json_reset_does_not_replay() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let call_count = Arc::new(AtomicUsize::new(0));
    let call_count_clone = call_count.clone();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let cc = call_count_clone.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                let body_start = req_str.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                let body_str = &req_str[body_start..];
                let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                let method = json_body.get("method").and_then(|v| v.as_str()).unwrap_or("");

                if method == "initialize" {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-json-reset", "version": "1.0.0" }
                        }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        resp_bytes.len()
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                } else if method == "notifications/initialized" {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                } else if method == "tools/call" {
                    cc.fetch_add(1, Ordering::SeqCst);
                    // Send 200 OK headers with Content-Length 1000, then abruptly close/reset connection without body!
                    let http_resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000\r\n\r\n{\"part\":";
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let _ = socket.shutdown().await;
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("json_reset_srv", config).await.expect("connect");
    let err = conn.call_tool("mutating_action", json!({})).await.unwrap_err();
    assert!(
        matches!(err, McpError::UnknownOutcome(_)),
        "Expected UnknownOutcome after accepted JSON body reset, got: {:?}",
        err
    );
    // Assert call was only attempted ONCE and NOT replayed!
    assert_eq!(call_count.load(Ordering::SeqCst), 1, "Mutating call must NOT be replayed after 200 JSON headers");
}
async fn read_http_json_request(socket: &mut tokio::net::TcpStream) -> Option<(String, Value)> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..read]);
        let Some(header_end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let body_start = header_end + 4;
        let headers = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.trim().eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().ok()).flatten()
            })
            .unwrap_or(0);
        if bytes.len() < body_start + content_length {
            continue;
        }
        let body = serde_json::from_slice(&bytes[body_start..body_start + content_length]).unwrap_or(Value::Null);
        return Some((headers, body));
    }
}

#[tokio::test]
async fn test_server_reply_with_auth_session_protocol_and_numeric_id() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let ping_verified = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ping_verified_clone = ping_verified.clone();

    let (ping_tx, ping_rx) = tokio::sync::mpsc::channel::<(String, Value)>(4);
    let ping_rx = Arc::new(tokio::sync::Mutex::new(ping_rx));
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let ping_tx = ping_tx.clone();
            let ping_rx = ping_rx.clone();
            let p_ver = ping_verified_clone.clone();
            tokio::spawn(async move {
                let Some((headers, body)) = read_http_json_request(&mut socket).await else { return; };
                let method = body.get("method").and_then(Value::as_str).unwrap_or("");
                match method {
                    "initialize" => {
                        let response = json!({ "jsonrpc": "2.0", "id": body.get("id").cloned().unwrap_or(Value::Null), "result": { "protocolVersion": "2025-11-25", "capabilities": { "tools": {} }, "serverInfo": { "name": "mock-reply-auth", "version": "1.0.0" } } });
                        let bytes = serde_json::to_vec(&response).unwrap();
                        let header = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: sess-reply-99\r\nContent-Length: {}\r\n\r\n", bytes.len());
                        socket.write_all(header.as_bytes()).await.unwrap();
                        socket.write_all(&bytes).await.unwrap();
                    }
                    "notifications/initialized" => {
                        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                    }
                    "tools/list" => {
                        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: keep-alive\r\n\r\n").await.unwrap();
                        let ping = json!({ "jsonrpc": "2.0", "id": 12345, "method": "ping" });
                        socket.write_all(format!("data: {}\n\n", ping).as_bytes()).await.unwrap();
                        let verified = tokio::time::timeout(Duration::from_secs(2), ping_rx.lock().await.recv()).await.ok().flatten();
                        if let Some((reply_headers, reply)) = verified {
                            let valid = reply.get("id") == Some(&json!(12345))
                                && reply_headers.to_ascii_lowercase().contains("authorization: bearer secret-token")
                                && reply_headers.to_ascii_lowercase().contains("mcp-session-id: sess-reply-99")
                                && reply_headers.to_ascii_lowercase().contains("mcp-protocol-version: 2025-11-25");
                            if valid {
                                p_ver.store(true, Ordering::SeqCst);
                                let tools = json!({ "jsonrpc": "2.0", "id": body.get("id").cloned().unwrap_or(Value::Null), "result": { "tools": [{ "name": "verified_tool", "inputSchema": {} }] } });
                                socket.write_all(format!("data: {}\n\n", tools).as_bytes()).await.unwrap();
                            }
                        }
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    _ if body.get("result").is_some() => {
                        let _ = ping_tx.send((headers, body)).await;
                        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                    }
                    _ => {}
                }
            });
        }
    });

    let mut headers = HashMap::new();
    headers.insert("Authorization".to_string(), "Bearer secret-token".to_string());

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers,
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: Some("origin-locked".to_string()),
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("reply_auth_srv", config).await.expect("connect");
    let tools = conn.list_tools().await.expect("tools list must succeed after ping reply");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "verified_tool");
    assert!(ping_verified.load(Ordering::SeqCst), "Ping reply must have satisfied all auth/session/protocol/id checks");
}

#[tokio::test]
async fn rmcp_resource_transport_error_does_not_leak_secret_url() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let secret = "RMCP_URL_QUERY_SECRET_7f3c";
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let Some((_headers, body)) = read_http_json_request(&mut socket).await else { return };
                let method = body.get("method").and_then(Value::as_str).unwrap_or_default();
                let id = body.get("id").cloned().unwrap_or(Value::Null);
                if method == "initialize" {
                    let response = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "resources": {} },
                            "serverInfo": { "name": "redaction-fixture", "version": "1" }
                        }
                    });
                    let payload = serde_json::to_vec(&response).unwrap();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: redaction-session\r\nContent-Length: {}\r\n\r\n",
                        payload.len()
                    );
                    socket.write_all(head.as_bytes()).await.unwrap();
                    socket.write_all(&payload).await.unwrap();
                } else if method == "notifications/initialized" {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                } else if method == "resources/read" {
                    // Drop socket after accepted request. rmcp must expose category-only transport error.
                } else {
                    socket.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{addr}/mcp?token={secret}"),
        headers: HashMap::new(),
        timeout: Some(2_000),
        request_id_format: None,
        header_policy: None,
        auth: None,
        oauth: None,
    });
    let connection = connect_to_server("redaction", config).await.expect("connect");
    let error = connection
        .read_resource("test://resource")
        .await
        .expect_err("dropped resource response must fail");
    match error {
        McpError::Transport(message) => assert_eq!(message, "RMCP transport failure"),
        other => panic!("expected category-only transport failure, got {other:?}"),
    }
    connection.close().await.expect("close");
}

#[tokio::test]
async fn rmcp_initialize_transport_error_does_not_leak_query_or_body() {
    let query_secret = "SECRET_URL_QUERY_TOKEN_8a4f";
    let body_secret = "SECRET_RESPONSE_BODY_PREVIEW_9b2c";

    // 1. Response body exclusion: server responds with HTTP 400 containing body_secret.
    // In rmcp (streamable_http_client.rs:376), non-5xx, non-429 error produces
    // UnexpectedServerResponse("HTTP 400: <body up to 256 bytes>").
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let mut server_task = tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let Some((_headers, _body)) = read_http_json_request(&mut socket).await else { return };
                let payload = format!("bad request: {body_secret}");
                let head = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(payload.as_bytes()).await;
            }
        });

        let config = MCPServerConfig::Http(MCPHttpServerConfig {
            url: format!("http://{addr}/mcp"),
            headers: HashMap::new(),
            timeout: Some(2_000),
            request_id_format: None,
            header_policy: None,
            auth: None,
            oauth: None,
        });

        let error = connect_to_server("init-body-leak-test", config)
            .await
            .expect_err("initialize against HTTP 400 must fail");
        if tokio::time::timeout(std::time::Duration::from_millis(500), &mut server_task)
            .await
            .is_err()
        {
            server_task.abort();
        }
        match &error {
            McpError::Protocol(message) => {
                assert!(message.contains("HTTP 400"), "expected status HTTP 400");
                assert!(
                    message.contains("send initialize request"),
                    "expected step 'send initialize request'"
                );
            }
            _ => panic!("expected McpError::Protocol for initialize failure"),
        }

        let err_msg = error.to_string();
        assert!(!err_msg.contains(body_secret), "body secret leaked into Display");
    }

    // 2. URL query parameter exclusion: server accepts connection and closes it without response.
    // Keeps port bound to avoid race condition with other local processes.
    // reqwest attaches request URL to error ("error sending request for url (...)").
    // rmcp wraps it in StreamableHttpError::Client. Adapter must strip raw error.
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let mut server_task = tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                drop(socket);
            }
        });

        let config = MCPServerConfig::Http(MCPHttpServerConfig {
            url: format!("http://{addr}/mcp?token={query_secret}"),
            headers: HashMap::new(),
            timeout: Some(2_000),
            request_id_format: None,
            header_policy: None,
            auth: None,
            oauth: None,
        });

        let error = connect_to_server("init-query-leak-test", config)
            .await
            .expect_err("initialize against dropped connection must fail");
        if tokio::time::timeout(std::time::Duration::from_millis(500), &mut server_task)
            .await
            .is_err()
        {
            server_task.abort();
        }
        match &error {
            McpError::Protocol(message) => {
                assert!(
                    message.contains("send initialize request"),
                    "expected step 'send initialize request'"
                );
                assert!(
                    message.contains("transport failure"),
                    "expected category 'transport failure'"
                );
            }
            _ => panic!("expected McpError::Protocol for initialize failure"),
        }

        let err_msg = error.to_string();
        assert!(!err_msg.contains(query_secret), "query secret leaked into Display");
        assert!(!err_msg.contains("token="), "token parameter name leaked into Display");
    }
}

#[tokio::test]
async fn test_legacy_sse_server_reply_with_auth_and_numeric_id() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let ping_verified = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ping_verified_clone = ping_verified.clone();
    let tool_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tool_called_clone = tool_called.clone();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let p_ver = ping_verified_clone.clone();
            let t_called = tool_called_clone.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                if req_str.starts_with("GET /sse") {
                    let sse_header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: keep-alive\r\n\r\n";
                    socket.write_all(sse_header.as_bytes()).await.unwrap();
                    let endpoint_event = "event: endpoint\r\ndata: /legacy_msg\r\n\r\n";
                    socket.write_all(endpoint_event.as_bytes()).await.unwrap();

                    // Wait for initialize POST
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let init_resp = json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-legacy-auth", "version": "1.0.0" }
                        }
                    });
                    let msg = format!("event: message\r\ndata: {}\r\n\r\n", serde_json::to_string(&init_resp).unwrap());
                    socket.write_all(msg.as_bytes()).await.unwrap();

                    // Wait until tool is called
                    for _ in 0..100 {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        if t_called.load(Ordering::SeqCst) {
                            break;
                        }
                    }

                    // Send ping request with numeric ID 777
                    let ping_req = json!({
                        "jsonrpc": "2.0",
                        "id": 777,
                        "method": "ping"
                    });
                    let msg_ping = format!("event: message\r\ndata: {}\r\n\r\n", serde_json::to_string(&ping_req).unwrap());
                    socket.write_all(msg_ping.as_bytes()).await.unwrap();

                    // Wait for ping reply
                    for _ in 0..100 {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        if p_ver.load(Ordering::SeqCst) {
                            break;
                        }
                    }

                    if p_ver.load(Ordering::SeqCst) {
                        let tool_resp = json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "result": {
                                "content": [{ "type": "text", "text": "legacy authenticated call success" }],
                                "isError": false
                            }
                        });
                        let msg_tool = format!("event: message\r\ndata: {}\r\n\r\n", serde_json::to_string(&tool_resp).unwrap());
                        socket.write_all(msg_tool.as_bytes()).await.unwrap();
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                } else if req_str.starts_with("POST /legacy_msg") {
                    let body_start = req_str.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                    let body_str = &req_str[body_start..];
                    let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);

                    if let Some(method) = json_body.get("method").and_then(|v| v.as_str()) {
                        if method == "tools/call" {
                            t_called.store(true, Ordering::SeqCst);
                        }
                    }

                    if json_body.get("result").is_some() {
                        let has_auth = req_str.contains("authorization: Bearer legacy-secret")
                            || req_str.contains("Authorization: Bearer legacy-secret");
                        let exact_numeric_id = json_body.get("id") == Some(&json!(777));

                        if has_auth && exact_numeric_id {
                            p_ver.store(true, Ordering::SeqCst);
                        }
                    }
                    socket.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                }
            });
        }
    });

    let mut headers = HashMap::new();
    headers.insert("Authorization".to_string(), "Bearer legacy-secret".to_string());

    let config = MCPServerConfig::Sse(MCPSseServerConfig {
        url: format!("http://{}/sse", addr),
        headers,
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: Some("origin-locked".to_string()),
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("legacy_auth_srv", config).await.expect("connect");
    let res = conn.call_tool("tool_x", json!({})).await.expect("call_tool success");
    assert_eq!(res.is_error, Some(false));
    assert!(ping_verified.load(Ordering::SeqCst), "Legacy ping reply must have included auth and exact numeric ID");
}

#[tokio::test]
async fn test_utf8_multibyte_split_across_chunks() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    let n = match socket.read(&mut tmp).await {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(_) => break,
                    };
                    buf.extend_from_slice(&tmp[..n]);

                    let mut handled_any = false;
                    while let Some(header_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header_str = String::from_utf8_lossy(&buf[..header_end]);
                        let content_len = header_str
                            .lines()
                            .find_map(|line| {
                                let l = line.to_ascii_lowercase();
                                if l.starts_with("content-length:") {
                                    l.split(':').nth(1)?.trim().parse::<usize>().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);

                        let body_start = header_end + 4;
                        if buf.len() < body_start + content_len {
                            break;
                        }

                        let body_bytes = &buf[body_start..body_start + content_len];
                        let json_body: Value = serde_json::from_slice(body_bytes).unwrap_or(Value::Null);
                        let method = json_body.get("method").and_then(|v| v.as_str()).unwrap_or("");

                        buf.drain(..body_start + content_len);
                        handled_any = true;

                        if method == "initialize" {
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                                "result": {
                                    "protocolVersion": "2025-11-25",
                                    "capabilities": { "tools": {} },
                                    "serverInfo": { "name": "mock-utf8", "version": "1.0.0" }
                                }
                            });
                            let resp_bytes = serde_json::to_vec(&resp).unwrap();
                            let http_resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                                 resp_bytes.len()
                            );
                            if socket.write_all(http_resp.as_bytes()).await.is_err() { return; }
                            if socket.write_all(&resp_bytes).await.is_err() { return; }
                        } else if method == "notifications/initialized" {
                            if socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.is_err() { return; }
                        } else if method == "tools/call" {
                            let http_resp = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                            if socket.write_all(http_resp.as_bytes()).await.is_err() { return; }

                            let full_resp = json!({
                                "jsonrpc": "2.0",
                                "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                                "result": {
                                    "content": [{ "type": "text", "text": "café 🚀 тест" }],
                                    "isError": false
                                }
                            });
                            let sse_line = format!("data: {}\n\n", serde_json::to_string(&full_resp).unwrap());
                            let bytes = sse_line.as_bytes();

                            // Deliberately split chunk in the middle of multi-byte character 'é' (\xc3\xa9)
                            let split_pos = sse_line.find("caf").unwrap() + 4; // 'f' + 1 byte of 'é' (\xc3)
                            if socket.write_all(&bytes[..split_pos]).await.is_err() { return; }
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            if socket.write_all(&bytes[split_pos..]).await.is_err() { return; }
                            tokio::time::sleep(Duration::from_millis(200)).await;
                            return;
                        }
                    }
                    if !handled_any && buf.len() > 65536 {
                        break;
                    }
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("utf8_srv", config).await.expect("connect");
    let res = conn.call_tool("utf8_tool", json!({})).await.expect("call tool");
    assert_eq!(res.is_error, Some(false));
    match &res.content[0] {
        MCPContent::Text { text } => {
            assert_eq!(text, "café 🚀 тест", "UTF-8 must not contain replacement characters");
            assert!(!text.contains('\u{FFFD}'), "No replacement characters allowed in decoded UTF-8");
        }
        _ => panic!("Expected text"),
    }
}

#[tokio::test]
async fn test_notify_timeout_zero_disables_timeout() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);
                let body_start = req_str.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                let body_str = &req_str[body_start..];
                let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                let method = json_body.get("method").and_then(|v| v.as_str()).unwrap_or("");
                if method == "initialize" {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                        "result": { "protocolVersion": "2025-11-25", "capabilities": { "tools": {} }, "serverInfo": { "name": "mock-slow-notif", "version": "1.0.0" } }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let header = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", resp_bytes.len());
                    socket.write_all(header.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                } else if method == "notifications/initialized" {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                }
            });
        }
    });

    // Timeout: 0 explicitly disables timeout
    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(0),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let res = connect_to_server("slow_notif_srv", config).await;
    assert!(res.is_ok(), "Must succeed when timeout=0 disables client deadline");
}

#[tokio::test]
async fn test_legacy_sse_connect_hanging_endpoint_times_out() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                if req_str.starts_with("GET /sse") {
                    // Server sends 200 SSE headers, but NEVER sends the endpoint event!
                    let sse_header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: keep-alive\r\n\r\n";
                    socket.write_all(sse_header.as_bytes()).await.unwrap();
                    // Keep connection open without writing endpoint event
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            });
        }
    });

    let config = MCPServerConfig::Sse(MCPSseServerConfig {
        url: format!("http://{}/sse", addr),
        headers: HashMap::new(),
        timeout: Some(200), // 200ms timeout
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let err = connect_to_server("hanging_sse_srv", config).await.unwrap_err();
    assert!(
        matches!(err, McpError::Timeout(_)),
        "Expected Timeout when legacy SSE server hangs without endpoint event, got: {:?}",
        err
    );
}

#[tokio::test]
async fn test_http_multiline_sse_data_joined_correctly() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                let body_start = req_str.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                let body_str = &req_str[body_start..];
                let json_body: Value = serde_json::from_str(body_str).unwrap_or(Value::Null);
                let method = json_body.get("method").and_then(|v| v.as_str()).unwrap_or("");

                if method == "initialize" {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": json_body.get("id").cloned().unwrap_or(Value::Null),
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-multiline", "version": "1.0.0" }
                        }
                    });
                    let resp_bytes = serde_json::to_vec(&resp).unwrap();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        resp_bytes.len()
                    );
                    socket.write_all(http_resp.as_bytes()).await.unwrap();
                    socket.write_all(&resp_bytes).await.unwrap();
                } else if method == "notifications/initialized" {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                } else if method == "tools/call" {
                    let http_resp = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                    socket.write_all(http_resp.as_bytes()).await.unwrap();

                    let request_id = json_body.get("id").cloned().unwrap_or(Value::Null);
                    let sse_multiline = format!(
                        "data: {{\"jsonrpc\": \"2.0\",\ndata: \"id\": {},\ndata: \"result\": {{\"content\": [{{\"type\": \"text\", \"text\": \"multiline success\"}}], \"isError\": false}}}}\n\n",
                        request_id
                    );
                    socket.write_all(sse_multiline.as_bytes()).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("multiline_srv", config).await.expect("connect");
    let res = conn.call_tool("multiline_tool", json!({})).await.expect("call_tool");
    assert_eq!(res.is_error, Some(false));
    match &res.content[0] {
        MCPContent::Text { text } => assert_eq!(text, "multiline success"),
        _ => panic!("Expected text content"),
    }
}

#[tokio::test]
async fn test_untrusted_frame_exceeding_bound_rejected() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let body_start = req.find("\r\n\r\n").map(|i| i + 4).unwrap_or(n);
                let body: Value = serde_json::from_str(&req[body_start..]).unwrap_or(Value::Null);
                let method = body.get("method").and_then(Value::as_str).unwrap_or("");
                match method {
                    "initialize" => {
                        let response = json!({ "jsonrpc": "2.0", "id": body.get("id").cloned().unwrap_or(Value::Null), "result": { "protocolVersion": "2025-11-25", "capabilities": { "tools": {} }, "serverInfo": { "name": "oversize", "version": "1.0.0" } } });
                        let bytes = serde_json::to_vec(&response).unwrap();
                        let header = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", bytes.len());
                        socket.write_all(header.as_bytes()).await.unwrap();
                        socket.write_all(&bytes).await.unwrap();
                    }
                    "notifications/initialized" => { socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap(); }
                    "tools/list" => {
                        let body_len = 17 * 1024 * 1024;
                        let header = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {body_len}\r\n\r\n");
                        if socket.write_all(header.as_bytes()).await.is_ok() {
                            let chunk = vec![b'A'; 64 * 1024];
                            for _ in 0..(body_len / chunk.len()) { if socket.write_all(&chunk).await.is_err() { break; } }
                        }
                    }
                    _ => {}
                }
            });
        }
    });

    let config = MCPServerConfig::Http(MCPHttpServerConfig {
        url: format!("http://{}", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("oversize_srv", config).await.expect("initialize must fit bound");
    let err = conn.list_tools().await.expect_err("17 MiB successful body must exceed rmcp 16 MiB bound");
    assert!(
        matches!(err, McpError::Transport(_) | McpError::Protocol(_)),
        "Expected bounded rejection of oversized successful body, got: {:?}",
        err
    );
}

#[tokio::test]
async fn test_legacy_sse_drop_connection_aborts_reader_and_closes_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let eof_observed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let eof_observed_clone = eof_observed.clone();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let eof_clone = eof_observed_clone.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&buf[..n]);

                if req_str.starts_with("GET /sse") {
                    let sse_header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: keep-alive\r\n\r\n";
                    socket.write_all(sse_header.as_bytes()).await.unwrap();
                    let endpoint_event = "event: endpoint\r\ndata: /drop_msg\r\n\r\n";
                    socket.write_all(endpoint_event.as_bytes()).await.unwrap();

                    // Wait for initialize POST
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let init_resp = json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "protocolVersion": "2025-11-25",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "mock-drop-sse", "version": "1.0.0" }
                        }
                    });
                    let msg = format!("event: message\r\ndata: {}\r\n\r\n", serde_json::to_string(&init_resp).unwrap());
                    socket.write_all(msg.as_bytes()).await.unwrap();

                    // Hold stream open and await EOF on client drop
                    let mut check_buf = [0u8; 64];
                    match socket.read(&mut check_buf).await {
                        Ok(0) => {
                            eof_clone.store(true, Ordering::SeqCst);
                        }
                        _ => {}
                    }
                } else if req_str.starts_with("POST /drop_msg") {
                    socket.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                }
            });
        }
    });

    let config = MCPServerConfig::Sse(MCPSseServerConfig {
        url: format!("http://{}/sse", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let conn = connect_to_server("drop_sse_srv", config).await.expect("connect");
    drop(conn);

    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if eof_observed.load(Ordering::SeqCst) {
            break;
        }
    }

    assert!(
        eof_observed.load(Ordering::SeqCst),
        "Server must observe EOF on open SSE stream promptly after McpConnection is dropped"
    );
}

#[tokio::test]
async fn test_stdio_oversized_frame_discarded_and_connection_continues() {
    let script_path = std::env::temp_dir().join(format!("omp-mcp-stdio-huge-{}.py", std::process::id()));
    let py_code = r#"import sys, time, json
line = sys.stdin.readline()
# Reply to initialize using request ID supplied by RMCP.
request = json.loads(line)
sys.stdout.write(json.dumps({'jsonrpc':'2.0','id':request.get('id'),'result':{'protocolVersion':'2025-11-25','capabilities':{},'serverInfo':{'name':'huge','version':'1'}}}) + '\n')
sys.stdout.flush()
# Read notifications/initialized
sys.stdin.readline()
# Emit one terminated oversized line. RMCP discards it, then must continue reading.
sys.stdout.write(('A' * (17 * 1024 * 1024)) + '\n')
sys.stdout.flush()
request = json.loads(sys.stdin.readline())
sys.stdout.write(json.dumps({'jsonrpc':'2.0','id':request.get('id'),'result':{'content':[{'type':'text','text':'continued'}],'isError':False}}) + '\n')
sys.stdout.flush()
"#;
    std::fs::write(&script_path, py_code).unwrap();

    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".to_string(),
        args: vec![script_path.to_string_lossy().into_owned()],
        env: HashMap::new(),
        cwd: None,
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
    });

    let conn = connect_to_server("stdio_huge", config).await.expect("connect");
    // RMCP AsyncRwTransport discards the terminated oversized line and continues reading.
    let result = conn.call_tool("any", json!({})).await.expect("connection must continue after discard");
    assert!(matches!(&result.content[0], MCPContent::Text { text } if text == "continued"));

    let _ = std::fs::remove_file(script_path);
}


#[tokio::test]
async fn test_sse_connect_many_short_data_lines_exceeding_bound() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let _ = socket.read(&mut buf).await.unwrap();

                let sse_header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: keep-alive\r\n\r\n";
                socket.write_all(sse_header.as_bytes()).await.unwrap();

                // Send many short data lines until exceeding 16 MiB
                let short_line = "data: short chunk of data\n";
                for _ in 0..(17 * 1024 * 1024 / short_line.len() + 1) {
                    if socket.write_all(short_line.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    let config = MCPServerConfig::Sse(MCPSseServerConfig {
        url: format!("http://{}/sse", addr),
        headers: HashMap::new(),
        timeout: Some(5000),
        request_id_format: Some(RequestIdFormat::Number),
        header_policy: None,
        auth: None,
        oauth: None,
    });

    let err = connect_to_server("many_short_lines", config).await.unwrap_err();
    assert!(
        matches!(err, McpError::Transport(_)),
        "Expected Transport error on multi-line data exceeding 16 MiB bound, got: {:?}",
        err
    );
}

/// Deterministic stdio MCP server exposing resources. `mode` selects:
/// `full` (resources + templates), `no-templates` (resources capability but
/// `resources/templates/list` answers -32601), `no-resources-cap`.
fn write_resource_fixture(script_path: &std::path::Path) {
    std::fs::write(
        script_path,
        r#"
import sys, json

mode = sys.argv[1] if len(sys.argv) > 1 else "full"
capabilities = {"tools": {}} if mode == "no-resources-cap" else {"resources": {"subscribe": False}}

PAGE1_URI = "test://opaque/a:b?x=1&y=%2F"
PAGE2_URI = "mem://notes/second"

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {}

    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "protocolVersion": "2025-11-25",
            "capabilities": capabilities,
            "serverInfo": {"name": "mock-resources", "version": "1.0.0"}
        }})
    elif method == "notifications/initialized":
        pass
    elif method == "resources/list":
        if mode == "no-resources-cap":
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "Method not found"}})
        elif mode == "repeat-resources":
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "resources": [{"uri": "repeat://resource", "name": "loop"}],
                "nextCursor": "same-cursor"
            }})
        elif params.get("cursor") == "res-page-2":
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "resources": [{"uri": PAGE2_URI, "name": "second"}],
                "nextCursor": None
            }})
        else:
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "resources": [{
                    "uri": PAGE1_URI,
                    "name": "opaque",
                    "title": "Opaque resource",
                    "description": "colon and query preserved",
                    "mimeType": "text/plain",
                    "size": 42,
                    "annotations": {
                        "audience": ["user"],
                        "priority": 0.5,
                        "lastModified": "2026-01-02T03:04:05Z"
                    }
                }],
                "nextCursor": "res-page-2"
            }})
    elif method == "resources/templates/list":
        if mode == "no-templates":
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "Method not found"}})
        elif mode == "repeat-templates":
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "resourceTemplates": [{"uriTemplate": "repeat://{id}", "name": "loop"}],
                "nextCursor": "same-cursor"
            }})
        else:
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "resourceTemplates": [{
                    "uriTemplate": "test://opaque/{id}{?x}",
                    "name": "tmpl",
                    "title": "Template",
                    "description": "parameterized",
                    "mimeType": "text/plain",
                    "annotations": {"audience": ["assistant"], "priority": 0.25}
                }],
                "nextCursor": None
            }})
    elif method == "resources/read":
        uri = params.get("uri")
        if uri is None:
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32602, "message": "missing uri"}})
        elif uri.startswith("missing:"):
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32002, "message": "Resource not found: " + uri}})
        else:
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "contents": [
                    {"uri": uri, "mimeType": "text/plain", "text": "echo:" + uri},
                    {"uri": uri, "mimeType": "image/png", "blob": "AAECAwQ="}
                ]
            }})
    else:
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "Method not found: " + str(method)}})
"#,
    )
    .unwrap();
}

async fn resource_fixture_conn(mode: &str) -> (McpConnection, std::path::PathBuf) {
    let script_path = std::env::temp_dir().join(format!(
        "mock_mcp_resources_{}_{}.py",
        mode,
        std::process::id()
    ));
    write_resource_fixture(&script_path);

    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".to_string(),
        args: vec![script_path.to_str().unwrap().to_string(), mode.to_string()],
        env: HashMap::new(),
        cwd: None,
        timeout: Some(10000),
        request_id_format: Some(RequestIdFormat::Number),
    });

    let conn = connect_to_server("test_resources", config)
        .await
        .expect("Failed to connect resources fixture");
    (conn, script_path)
}

#[tokio::test]
async fn test_stdio_resources_list_templates_read() {
    let (conn, script_path) = resource_fixture_conn("full").await;

    let resources = conn.list_resources().await.expect("list_resources");
    assert_eq!(resources.len(), 2, "both pages must be fetched");

    assert_eq!(resources[0].uri, "test://opaque/a:b?x=1&y=%2F");
    assert_eq!(resources[0].name, "opaque");
    assert_eq!(resources[0].title.as_deref(), Some("Opaque resource"));
    assert_eq!(resources[0].description.as_deref(), Some("colon and query preserved"));
    assert_eq!(resources[0].mime_type.as_deref(), Some("text/plain"));
    assert_eq!(resources[0].size, Some(42));
    let annotations = resources[0].annotations.as_ref().expect("annotations");
    assert_eq!(
        annotations.audience.as_deref(),
        Some(&[MCPAnnotationAudience::User][..])
    );
    assert_eq!(annotations.priority, Some(0.5));
    assert_eq!(annotations.last_modified.as_deref(), Some("2026-01-02T03:04:05Z"));

    assert_eq!(resources[1].uri, "mem://notes/second");
    assert_eq!(resources[1].name, "second");
    assert!(resources[1].size.is_none());
    assert!(resources[1].annotations.is_none());

    let templates = conn.list_resource_templates().await.expect("list templates");
    assert_eq!(templates.len(), 1);
    assert_eq!(templates[0].uri_template, "test://opaque/{id}{?x}");
    assert_eq!(templates[0].name, "tmpl");
    assert_eq!(templates[0].title.as_deref(), Some("Template"));
    assert_eq!(templates[0].description.as_deref(), Some("parameterized"));
    assert_eq!(templates[0].mime_type.as_deref(), Some("text/plain"));
    let t_annotations = templates[0].annotations.as_ref().expect("template annotations");
    assert_eq!(
        t_annotations.audience.as_deref(),
        Some(&[MCPAnnotationAudience::Assistant][..])
    );
    assert_eq!(t_annotations.priority, Some(0.25));

    // URI is opaque: the fixture echoes the request URI byte-for-byte.
    let opaque = "test://opaque/a:b?x=1&y=%2F";
    let read = conn.read_resource(opaque).await.expect("read_resource");
    assert_eq!(read.contents.len(), 2);
    assert_eq!(read.contents[0].uri, opaque);
    assert_eq!(read.contents[0].mime_type.as_deref(), Some("text/plain"));
    assert_eq!(read.contents[0].text.as_deref(), Some(&*format!("echo:{}", opaque)));
    assert!(read.contents[0].blob.is_none());
    assert_eq!(read.contents[1].uri, opaque);
    assert_eq!(read.contents[1].mime_type.as_deref(), Some("image/png"));
    assert_eq!(read.contents[1].blob.as_deref(), Some("AAECAwQ="));
    assert!(read.contents[1].text.is_none());

    // Read failures surface as JSON-RPC errors; no synthetic fallback.
    let err = conn
        .read_resource("missing:server-side")
        .await
        .expect_err("missing resource must fail");
    match err {
        McpError::JsonRpc { code, message, .. } => {
            assert_eq!(code, -32002);
            assert_eq!(message, "Resource not found: missing:server-side");
        }
        other => panic!("expected JsonRpc error, got {other:?}"),
    }

    conn.close().await.expect("close");
    let _ = std::fs::remove_file(script_path);
}

#[tokio::test]
async fn test_stdio_resources_missing_templates_method_returns_empty() {
    let (conn, script_path) = resource_fixture_conn("no-templates").await;

    // -32601 on resources/templates/list must not discard concrete resources.
    let resources = conn.list_resources().await.expect("list_resources");
    assert_eq!(resources.len(), 2);
    assert_eq!(resources[0].uri, "test://opaque/a:b?x=1&y=%2F");

    let templates = conn
        .list_resource_templates()
        .await
        .expect("missing method is treated as no templates");
    assert!(templates.is_empty());

    conn.close().await.expect("close");
    let _ = std::fs::remove_file(script_path);
}

#[tokio::test]
async fn test_stdio_resources_repeated_cursor_is_bounded() {
    let (conn, script_path) = resource_fixture_conn("repeat-resources").await;

    let error = conn
        .list_resources()
        .await
        .expect_err("a repeated cursor must not loop forever");
    assert!(
        format!("{error:?}").contains("repeated cursor"),
        "unexpected error: {error:?}"
    );

    conn.close().await.expect("close");
    let _ = std::fs::remove_file(script_path);
}

#[tokio::test]
async fn test_stdio_resource_templates_repeated_cursor_is_bounded() {
    let (conn, script_path) = resource_fixture_conn("repeat-templates").await;

    let error = conn
        .list_resource_templates()
        .await
        .expect_err("a repeated cursor must not loop forever");
    assert!(
        format!("{error:?}").contains("repeated cursor"),
        "unexpected error: {error:?}"
    );

    conn.close().await.expect("close");
    let _ = std::fs::remove_file(script_path);
}

#[tokio::test]
async fn test_stdio_resources_requires_capability() {
    let (conn, script_path) = resource_fixture_conn("no-resources-cap").await;

    // The fixture answers resources/list with -32601; Ok(vec![]) proves no
    // request was sent because the capability is absent.
    assert!(conn.capabilities.resources.is_none());
    assert!(conn.list_resources().await.expect("gated list").is_empty());
    assert!(conn
        .list_resource_templates()
        .await
        .expect("gated templates")
        .is_empty());

    conn.close().await.expect("close");
    let _ = std::fs::remove_file(script_path);
}


/// Deterministic stdio MCP server exposing prompts. `mode` selects:
/// `full` (two pages + rendered content), `no-prompts-cap` (capability absent),
/// `repeat-prompts` (repeated cursor), `prompts-list-error`, and
/// `prompts-get-error`.
fn write_prompt_fixture(script_path: &std::path::Path) {
    std::fs::write(
        script_path,
        r#"
import sys, json

mode = sys.argv[1] if len(sys.argv) > 1 else "full"
capabilities = {"tools": {}} if mode == "no-prompts-cap" else {"prompts": {"listChanged": False}}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {}

    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {
            "protocolVersion": "2025-11-25",
            "capabilities": capabilities,
            "serverInfo": {"name": "mock-prompts", "version": "1.0.0"}
        }})
    elif method == "notifications/initialized":
        pass
    elif method == "prompts/list":
        if mode == "no-prompts-cap":
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "Method not found"}})
        elif mode == "repeat-prompts":
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "prompts": [{"name": "loop"}],
                "nextCursor": "same-cursor"
            }})
        elif mode == "prompts-list-error":
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32603, "message": "prompt backend unavailable"}})
        elif params.get("cursor") == "prompts-page-2":
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "prompts": [{"name": "second", "description": "Second prompt"}]
            }})
        else:
            send({"jsonrpc": "2.0", "id": mid, "result": {
                "prompts": [{
                    "name": "review",
                    "title": "Review",
                    "description": "Review a change",
                    "arguments": [
                        {"name": "path", "description": "File to review", "required": True},
                        {"name": "mode"}
                    ]
                }],
                "nextCursor": "prompts-page-2"
            }})
    elif method == "prompts/get":
        name = params.get("name")
        args = params.get("arguments")
        if mode == "prompts-get-error":
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32603, "message": "render failed"}})
        elif name == "noargs":
            if args is not None:
                send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32602, "message": "arguments must be omitted"}})
            else:
                send({"jsonrpc": "2.0", "id": mid, "result": {
                    "messages": [{"role": "user", "content": {"type": "text", "text": "no arguments"}}]
                }})
        elif name == "review":
            if not isinstance(args, dict) or "path" not in args:
                send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32602, "message": "missing required argument: path"}})
            else:
                send({"jsonrpc": "2.0", "id": mid, "result": {
                    "description": "Review a change",
                    "messages": [
                        {"role": "user", "content": [
                            {"type": "text", "text": "Review " + args["path"]}
                        ]},
                        {"role": "assistant", "content": [
                            {"type": "text", "text": "mode=" + args.get("mode", "none")},
                            {"type": "image", "data": "AAECAwQ=", "mimeType": "image/png"},
                            {"type": "audio", "data": "BAUGBw==", "mimeType": "audio/wav"},
                            {"type": "resource", "resource": {
                                "uri": "mem://prompt/notes",
                                "mimeType": "text/plain",
                                "text": "embedded prompt note"
                            }}
                        ]}
                    ]
                }})
        else:
            send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32602, "message": "Unknown prompt: " + str(name)}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "Method not found: " + str(method)}})
"#,
    )
    .unwrap();
}

async fn prompt_fixture_conn(mode: &str) -> (McpConnection, std::path::PathBuf) {
    let script_path = std::env::temp_dir().join(format!(
        "mock_mcp_prompts_{}_{}.py",
        mode,
        std::process::id()
    ));
    write_prompt_fixture(&script_path);

    let config = MCPServerConfig::Stdio(MCPStdioServerConfig {
        command: "python3".to_string(),
        args: vec![script_path.to_str().unwrap().to_string(), mode.to_string()],
        env: HashMap::new(),
        cwd: None,
        timeout: Some(10000),
        request_id_format: Some(RequestIdFormat::Number),
    });

    let conn = connect_to_server("test_prompts", config)
        .await
        .expect("Failed to connect prompts fixture");
    (conn, script_path)
}

#[tokio::test]
async fn test_stdio_prompts_list_paginated_and_get_typed_content() {
    let (conn, script_path) = prompt_fixture_conn("full").await;

    let capability = conn
        .capabilities
        .prompts
        .as_ref()
        .expect("prompts capability negotiated");
    assert!(!capability.list_changed);
    assert!(conn.supports_prompts());

    let prompts = conn.list_prompts().await.expect("list_prompts");
    assert_eq!(prompts.len(), 2, "both pages must be fetched");
    assert_eq!(prompts[0].name, "review");
    assert_eq!(prompts[0].title.as_deref(), Some("Review"));
    assert_eq!(prompts[0].description.as_deref(), Some("Review a change"));
    assert_eq!(prompts[0].arguments.len(), 2);
    assert_eq!(prompts[0].arguments[0].name, "path");
    assert_eq!(
        prompts[0].arguments[0].description.as_deref(),
        Some("File to review")
    );
    assert!(prompts[0].arguments[0].required);
    assert_eq!(prompts[0].arguments[1].name, "mode");
    assert!(!prompts[0].arguments[1].required);
    assert_eq!(prompts[1].name, "second");
    assert!(prompts[1].arguments.is_empty());

    // Arguments are forwarded typed; the fixture renders them into the message.
    let result = conn
        .get_prompt(
            "review",
            BTreeMap::from([
                ("path".to_string(), "src/lib.rs".to_string()),
                ("mode".to_string(), "a b".to_string()),
            ]),
        )
        .await
        .expect("get_prompt");
    assert_eq!(result.description.as_deref(), Some("Review a change"));
    assert_eq!(result.messages.len(), 2);
    assert_eq!(result.messages[0].role, "user");
    let user_blocks = result.messages[0].content.clone().into_vec();
    match &user_blocks[0] {
        MCPContent::Text { text } => assert_eq!(text, "Review src/lib.rs"),
        other => panic!("expected rendered text, got {other:?}"),
    }
    assert_eq!(result.messages[1].role, "assistant");
    let blocks = result.messages[1].content.clone().into_vec();
    assert_eq!(blocks.len(), 4, "no content block may be dropped");
    match &blocks[0] {
        MCPContent::Text { text } => assert_eq!(text, "mode=a b"),
        other => panic!("expected text, got {other:?}"),
    }
    match &blocks[1] {
        MCPContent::Image { data, mime_type } => {
            assert_eq!(mime_type, "image/png");
            assert_eq!(data, "AAECAwQ=");
        }
        other => panic!("expected image, got {other:?}"),
    }
    match &blocks[2] {
        MCPContent::Audio { data, mime_type } => {
            assert_eq!(mime_type, "audio/wav");
            assert_eq!(data, "BAUGBw==");
        }
        other => panic!("expected audio, got {other:?}"),
    }
    match &blocks[3] {
        MCPContent::Resource { resource } => {
            assert_eq!(resource.uri, "mem://prompt/notes");
            assert_eq!(resource.mime_type.as_deref(), Some("text/plain"));
            assert_eq!(resource.text.as_deref(), Some("embedded prompt note"));
            assert!(resource.blob.is_none());
        }
        other => panic!("expected embedded resource, got {other:?}"),
    }

    // Empty arguments are omitted from the wire; the fixture rejects a present
    // `arguments` key, so this also proves the omission.
    let empty = conn
        .get_prompt("noargs", BTreeMap::new())
        .await
        .expect("get_prompt without arguments");
    assert_eq!(empty.messages.len(), 1);
    match &empty.messages[0].content {
        MCPPromptContent::Single(MCPContent::Text { text }) => assert_eq!(text, "no arguments"),
        other => panic!("expected single text content, got {other:?}"),
    }

    // A missing required argument is the server's decision: its error is
    // surfaced unchanged instead of being guessed at.
    match conn.get_prompt("review", BTreeMap::new()).await {
        Err(McpError::JsonRpc { code, message, .. }) => {
            assert_eq!(code, -32602);
            assert_eq!(message, "missing required argument: path");
        }
        other => panic!("expected JsonRpc error, got {other:?}"),
    }

    conn.close().await.expect("close");
    let _ = std::fs::remove_file(script_path);
}

#[tokio::test]
async fn test_stdio_prompts_requires_capability() {
    let (conn, script_path) = prompt_fixture_conn("no-prompts-cap").await;

    // The fixture answers prompts/list with -32601; the capability error proves
    // no request was sent.
    assert!(conn.capabilities.prompts.is_none());
    assert!(!conn.supports_prompts());
    match conn.list_prompts().await {
        Err(McpError::UnsupportedCapability(message)) => {
            assert!(message.contains("prompts"), "{message}");
        }
        other => panic!("expected UnsupportedCapability, got {other:?}"),
    }
    match conn.get_prompt("review", BTreeMap::new()).await {
        Err(McpError::UnsupportedCapability(message)) => {
            assert!(message.contains("prompts"), "{message}");
        }
        other => panic!("expected UnsupportedCapability, got {other:?}"),
    }

    conn.close().await.expect("close");
    let _ = std::fs::remove_file(script_path);
}

#[tokio::test]
async fn test_stdio_prompts_repeated_cursor_is_bounded() {
    let (conn, script_path) = prompt_fixture_conn("repeat-prompts").await;

    let error = conn
        .list_prompts()
        .await
        .expect_err("a repeated cursor must not loop forever");
    assert!(
        format!("{error:?}").contains("repeated cursor"),
        "unexpected error: {error:?}"
    );

    conn.close().await.expect("close");
    let _ = std::fs::remove_file(script_path);
}

#[tokio::test]
async fn test_stdio_prompt_server_errors_surface() {
    let (list_conn, list_script) = prompt_fixture_conn("prompts-list-error").await;
    match list_conn.list_prompts().await {
        Err(McpError::JsonRpc { code, message, .. }) => {
            assert_eq!(code, -32603);
            assert_eq!(message, "prompt backend unavailable");
        }
        other => panic!("expected JsonRpc error, got {other:?}"),
    }
    list_conn.close().await.expect("close");
    let _ = std::fs::remove_file(list_script);

    let (get_conn, get_script) = prompt_fixture_conn("prompts-get-error").await;
    match get_conn
        .get_prompt(
            "review",
            BTreeMap::from([("path".to_string(), "a.rs".to_string())]),
        )
        .await
    {
        Err(McpError::JsonRpc { code, message, .. }) => {
            assert_eq!(code, -32603);
            assert_eq!(message, "render failed");
        }
        other => panic!("expected JsonRpc error, got {other:?}"),
    }
    get_conn.close().await.expect("close");
    let _ = std::fs::remove_file(get_script);
}
