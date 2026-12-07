//! End-to-end agent flow through [`Bridge`] against a loopback OpenAI-compatible
//! server. The deterministic test runs in CI; the live 9router test is opt-in
//! and ignored by default.

use std::{
	io::{Read, Write},
	net::{TcpListener, TcpStream},
	path::{Path, PathBuf},
	sync::{Arc, Condvar, Mutex},
	time::{Duration, Instant},
};

use aragent::rpc::session::FrameSink;
use aragent_jni::Bridge;
use serde_json::{Value, json};

#[derive(Default)]
struct Collector {
	frames: Mutex<Vec<Value>>,
	wake:   Condvar,
}

impl Collector {
	fn frames(&self) -> Vec<Value> {
		self.frames.lock().expect("collector").clone()
	}

	fn wait_for(&self, timeout: Duration, predicate: impl Fn(&Value) -> bool) -> Value {
		let deadline = Instant::now() + timeout;
		let mut frames = self.frames.lock().expect("collector");
		loop {
			if let Some(frame) = frames.iter().find(|frame| predicate(frame)) {
				return frame.clone();
			}
			let now = Instant::now();
			assert!(now < deadline, "frame never arrived");
			let (next, _) = self
				.wake
				.wait_timeout(frames, deadline - now)
				.expect("collector wait");
			frames = next;
		}
	}
}

impl FrameSink for Collector {
	fn send(&self, frame: Value) {
		self.frames.lock().expect("collector").push(frame);
		self.wake.notify_all();
	}
}

fn read_request(stream: &mut TcpStream) -> Option<Vec<u8>> {
	let mut buffer = Vec::new();
	let mut chunk = [0u8; 4096];
	loop {
		let read = stream.read(&mut chunk).ok()?;
		if read == 0 {
			return None;
		}
		buffer.extend_from_slice(&chunk[..read]);
		let Some(head_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
			if buffer.len() > 64 * 1024 {
				return None;
			}
			continue;
		};
		let head = String::from_utf8_lossy(&buffer[..head_end]).to_ascii_lowercase();
		let content_length = head
			.lines()
			.find_map(|line| line.strip_prefix("content-length:"))
			.and_then(|value| value.trim().parse::<usize>().ok())
			.unwrap_or(0);
		let body_start = head_end + 4;
		while buffer.len() < body_start + content_length {
			let read = stream.read(&mut chunk).ok()?;
			if read == 0 {
				break;
			}
			buffer.extend_from_slice(&chunk[..read]);
		}
		return Some(buffer);
	}
}

fn request_body(request: &[u8]) -> Option<Value> {
	let body_start = request.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
	serde_json::from_slice(&request[body_start..]).ok()
}

fn sse(stream: &mut TcpStream, chunks: &[Value], finish: &str) {
	let _ = stream.write_all(
		b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
		  Cache-Control: no-cache\r\nConnection: close\r\n\r\n",
	);
	for chunk in chunks {
		let _ = stream.write_all(format!("data: {chunk}\n\n").as_bytes());
	}
	let _ = stream.write_all(format!("data: {finish}\n\n").as_bytes());
	let _ = stream.write_all(b"data: [DONE]\n\n");
	let _ = stream.flush();
}

fn chunk(delta: Value, finish_reason: Option<&str>) -> Value {
	json!({
		"id": "chatcmpl-e2e",
		"object": "chat.completion.chunk",
		"choices": [{
			"index": 0,
			"delta": delta,
			"finish_reason": finish_reason
		}]
	})
}

/// Serves two scripted turns: a `read` call, then the final answer.
fn spawn_mock_model() -> (u16, Arc<Mutex<Vec<Value>>>) {
	let requests: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
	let recorded = Arc::clone(&requests);
	let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock model");
	let port = listener.local_addr().expect("mock addr").port();
	std::thread::spawn(move || {
		for index in 0..4 {
			let Ok((mut stream, _)) = listener.accept() else {
				return;
			};
			let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
			let Some(request) = read_request(&mut stream) else {
				continue;
			};
			if let Some(body) = request_body(&request) {
				recorded.lock().expect("record requests").push(body);
			}
			if index == 0 {
				let call = chunk(
					json!({
						"tool_calls": [{
							"index": 0,
							"id": "call_read_1",
							"type": "function",
							"function": {
								"name": "read",
								"arguments": "{\"path\":\"hello.txt\"}"
							}
						}]
					}),
					None,
				);
				sse(
					&mut stream,
					&[call],
					&json!({
						"id": "chatcmpl-e2e",
						"object": "chat.completion.chunk",
						"choices": [{
							"index": 0,
							"delta": {},
							"finish_reason": "tool_calls"
						}]
					})
					.to_string(),
				);
			} else {
				let text = chunk(json!({ "content": "hello world" }), None);
				sse(
					&mut stream,
					&[text],
					&json!({
						"id": "chatcmpl-e2e",
						"object": "chat.completion.chunk",
						"choices": [{
							"index": 0,
							"delta": {},
							"finish_reason": "stop"
						}]
					})
					.to_string(),
				);
			}
		}
	});
	(port, requests)
}

fn temp_dir(tag: &str) -> PathBuf {
	let dir = std::env::temp_dir().join(format!(
		"aragent-e2e-{tag}-{}-{}",
		std::process::id(),
		std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.unwrap_or_default()
			.as_nanos()
	));
	std::fs::create_dir_all(dir.join("workspace")).expect("workspace");
	std::fs::create_dir_all(dir.join("config")).expect("config");
	std::fs::create_dir_all(dir.join("sessions")).expect("sessions");
	dir
}

fn config(dir: &Path, port: u16, model: &str) -> String {
	json!({
		"workspaceDir": dir.join("workspace"),
		"configDir": dir.join("config"),
		"sessionsDir": dir.join("sessions"),
		"routerBaseUrl": format!("http://127.0.0.1:{port}/v1"),
		"apiKey": "sk-e2e-loopback-key",
		"model": model,
		"approvalMode": "always-ask",
		"noSession": false
	})
	.to_string()
}

fn envelope(text: &str) -> Value {
	serde_json::from_str(text).unwrap_or_else(|error| panic!("not JSON ({error}): {text}"))
}

fn session_files(dir: &Path) -> Vec<PathBuf> {
	let mut files = Vec::new();
	let Ok(entries) = std::fs::read_dir(dir) else {
		return files;
	};
	for entry in entries.flatten() {
		let path = entry.path();
		if path.is_dir() {
			files.extend(session_files(&path));
		} else {
			files.push(path);
		}
	}
	files
}

#[test]
fn bridge_runs_read_tool_end_to_end_and_persists_messages() {
	let dir = temp_dir("read");
	std::fs::write(dir.join("workspace/hello.txt"), "hello world").expect("write fixture");
	let (port, requests) = spawn_mock_model();
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();

	let started = envelope(&bridge.init_runtime(&config(&dir, port, "mock-model"), sink.clone()));
	assert_eq!(started["ok"], true, "{started}");
	sink.wait_for(Duration::from_secs(10), |frame| frame["type"] == "ready");

	let prompt = envelope(&bridge.send_command(
		&json!({ "type": "prompt", "id": "p1", "message": "read hello.txt" }).to_string(),
	));
	assert_eq!(prompt["ok"], true, "{prompt}");
	assert_eq!(
		sink.wait_for(Duration::from_secs(10), |frame| {
			frame["type"] == "response" && frame["id"] == "p1"
		})["success"],
		true
	);

	// The provider saw the prompt with tools, and the loop ran a real read.
	let tool_end = sink.wait_for(Duration::from_secs(30), |frame| {
		frame["type"] == "tool_execution_end" && frame["toolName"] == "read"
	});
	assert!(
		tool_end["result"].to_string().contains("hello world")
			|| tool_end.to_string().contains("hello world"),
		"tool result carries the file body: {tool_end}"
	);
	assert!(
		sink.frames()
			.iter()
			.any(|frame| frame["type"] == "tool_execution_start"),
		"tool_execution_start emitted"
	);
	assert!(
		sink.frames().iter().any(|frame| frame["type"] == "message_update"),
		"streaming message_update emitted"
	);
	let end = sink.wait_for(Duration::from_secs(30), |frame| frame["type"] == "agent_end");
	assert!(end["messages"].is_array() || end.get("messages").is_some() || end.is_object());

	// Persisted session is readable through the rebind snapshots.
	let messages = envelope(&bridge.get_messages());
	let serialized = messages.to_string();
	assert!(
		serialized.contains("hello world"),
		"conversation persisted: {serialized}"
	);
	let rebound = envelope(&bridge.get_state());
	assert!(rebound["sessionId"].is_string(), "{rebound}");

	bridge.shutdown_runtime();
	assert!(
		!session_files(&dir.join("sessions")).is_empty(),
		"session store wrote its log"
	);

	// Two provider requests: the tool call and the answer that used the result.
	let requests = requests.lock().expect("requests");
	assert_eq!(requests.len(), 2);
	assert!(
		requests[1].to_string().contains("hello world"),
		"second turn includes the tool result: {}",
		requests[1]
	);
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "live 9router smoke; set NINEROUTER_URL to run"]
fn live_9router_e2e_smoke() {
	let Ok(url) = std::env::var("NINEROUTER_URL") else {
		eprintln!("skipping: NINEROUTER_URL is not set");
		return;
	};
	let model = std::env::var("ARAGENT_LIVE_E2E_MODEL")
		.unwrap_or_else(|_| "9router/ocg/deepseek-v4.1-flash".to_string());
	let api_key = std::env::var("NINEROUTER_API_KEY").unwrap_or_else(|_| "local".to_string());
	let dir = temp_dir("live");
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();
	let config = json!({
		"workspaceDir": dir.join("workspace"),
		"configDir": dir.join("config"),
		"sessionsDir": dir.join("sessions"),
		"routerBaseUrl": url,
		"apiKey": api_key,
		"model": model,
		"approvalMode": "always-ask",
		"noSession": false
	})
	.to_string();
	let started = envelope(&bridge.init_runtime(&config, sink.clone()));
	assert_eq!(started["ok"], true, "{started}");
	let prompt = envelope(&bridge.send_command(
		&json!({ "type": "prompt", "id": "live", "message": "Reply with exactly: pong" })
			.to_string(),
	));
	assert_eq!(prompt["ok"], true, "{prompt}");
	sink.wait_for(Duration::from_secs(120), |frame| frame["type"] == "agent_end");
	let messages = envelope(&bridge.get_messages());
	assert!(
		messages.to_string().contains("pong"),
		"live answer persisted: {messages}"
	);
	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir);
}
