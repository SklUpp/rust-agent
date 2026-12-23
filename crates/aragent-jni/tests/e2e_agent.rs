//! End-to-end agent flow through [`Bridge`] against a loopback OpenAI-compatible
//! server. The deterministic tests run in CI; the live 9router test is opt-in
//! and ignored by default.

use std::{
	io::{Read, Write},
	net::{TcpListener, TcpStream},
	path::{Path, PathBuf},
	sync::{
		Arc, Condvar, Mutex,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration, Instant},
};

use aragent::rpc::session::FrameSink;
use aragent_jni::Bridge;
use serde_json::{Value, json};

#[derive(Default)]
struct Collector {
	frames: Mutex<Vec<Value>>,
	wake: Condvar,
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
	let body_start = request
		.windows(4)
		.position(|window| window == b"\r\n\r\n")?
		+ 4;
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

fn finish_chunk(reason: &str) -> String {
	json!({
		"id": "chatcmpl-e2e",
		"object": "chat.completion.chunk",
		"choices": [{
			"index": 0,
			"delta": {},
			"finish_reason": reason
		}]
	})
	.to_string()
}

/// Scripted loopback model: first turn calls `tool` (when set), every later
/// turn returns `final_text`. The accept loop is bounded and joined on drop.
struct MockModel {
	port: u16,
	requests: Arc<Mutex<Vec<Value>>>,
	stop: Arc<AtomicBool>,
	worker: Option<std::thread::JoinHandle<()>>,
}

impl MockModel {
	fn start(tool: Option<(&str, &str)>, final_text: &str) -> Self {
		let requests: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
		let recorded = Arc::clone(&requests);
		let stop = Arc::new(AtomicBool::new(false));
		let worker_stop = Arc::clone(&stop);
		let tool = tool.map(|(name, arguments)| (name.to_string(), arguments.to_string()));
		let final_text = final_text.to_string();
		let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock model");
		listener.set_nonblocking(true).expect("nonblocking mock");
		let port = listener.local_addr().expect("mock addr").port();
		let worker = std::thread::spawn(move || {
			let mut turn = 0;
			while !worker_stop.load(Ordering::SeqCst) {
				let (mut stream, _) = match listener.accept() {
					Ok(connection) => connection,
					Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
						std::thread::sleep(Duration::from_millis(5));
						continue;
					},
					Err(_) => break,
				};
				// Drop's wake connection must return without waiting for the read
				// timeout just to discover that shutdown started.
				if worker_stop.load(Ordering::Acquire) {
					break;
				}
				let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
				let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
				let Some(request) = read_request(&mut stream) else {
					continue;
				};
				if let Some(body) = request_body(&request) {
					recorded.lock().expect("record requests").push(body);
				}
				if turn == 0
					&& let Some((name, arguments)) = &tool
				{
					let call = chunk(
						json!({
							"tool_calls": [{
								"index": 0,
								"id": "call_e2e_1",
								"type": "function",
								"function": { "name": name, "arguments": arguments }
							}]
						}),
						None,
					);
					sse(&mut stream, &[call], &finish_chunk("tool_calls"));
				} else {
					let text = chunk(json!({ "content": final_text }), None);
					sse(&mut stream, &[text], &finish_chunk("stop"));
				}
				turn += 1;
			}
		});
		Self { port, requests, stop, worker: Some(worker) }
	}

	fn url(&self) -> String {
		format!("http://127.0.0.1:{}/v1", self.port)
	}
}

impl Drop for MockModel {
	fn drop(&mut self) {
		self.stop.store(true, Ordering::SeqCst);
		// Wake a nonblocking accept loop's sleep quickly.
		let _ = TcpStream::connect(("127.0.0.1", self.port));
		if let Some(worker) = self.worker.take() {
			let _ = worker.join();
		}
	}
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

fn config(dir: &Path, model_url: &str, model: &str) -> String {
	json!({
		"workspaceDir": dir.join("workspace"),
		"configDir": dir.join("config"),
		"sessionsDir": dir.join("sessions"),
		"routerBaseUrl": model_url,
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

fn answer_confirmation(bridge: &Bridge, sink: &Collector, title: &str) -> String {
	let request = sink.wait_for(Duration::from_secs(30), |frame| {
		frame["method"] == "confirm" && frame["title"] == title
	});
	let id = request["id"].as_str().expect("dialog id").to_string();
	let ack = envelope(&bridge.send_command(
		&json!({ "type": "extension_ui_response", "id": id, "confirmed": true }).to_string(),
	));
	assert_eq!(ack["ok"], true, "{ack}");
	id
}

#[test]
fn bridge_runs_read_tool_end_to_end_and_persists_messages() {
	let dir = temp_dir("read");
	std::fs::write(dir.join("workspace/hello.txt"), "hello world").expect("write fixture");
	let mock = MockModel::start(Some(("read", r#"{"path":"hello.txt"}"#)), "hello world");
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();

	let started =
		envelope(&bridge.init_runtime(&config(&dir, &mock.url(), "mock-model"), sink.clone()));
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
		tool_end.to_string().contains("hello world"),
		"tool result carries the file body: {tool_end}"
	);
	let end = sink.wait_for(Duration::from_secs(30), |frame| frame["type"] == "agent_end");
	let end_messages = end["messages"]
		.as_array()
		.expect("agent_end.messages array");
	assert!(!end_messages.is_empty(), "agent_end carried the conversation");
	assert!(
		sink
			.frames()
			.iter()
			.any(|frame| frame["type"] == "tool_execution_start"),
		"tool_execution_start emitted"
	);
	assert!(
		sink
			.frames()
			.iter()
			.any(|frame| frame["type"] == "message_update"),
		"streaming message_update emitted"
	);

	// Persisted session is readable through the rebind snapshots.
	let messages = envelope(&bridge.get_messages());
	let serialized = messages.to_string();
	assert!(serialized.contains("hello world"), "conversation persisted: {serialized}");
	let rebound = envelope(&bridge.get_state());
	assert!(rebound["sessionId"].is_string(), "{rebound}");

	bridge.shutdown_runtime();
	assert!(!session_files(&dir.join("sessions")).is_empty(), "session store wrote its log");

	// Two provider requests: the tool call and the answer that used the result.
	let requests = mock.requests.lock().expect("requests");
	assert_eq!(requests.len(), 2);
	assert!(
		requests[1].to_string().contains("hello world"),
		"second turn includes the tool result: {}",
		requests[1]
	);
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bridge_runs_write_tool_after_approval_round_trip() {
	let dir = temp_dir("write");
	let mock = MockModel::start(
		Some(("write", r#"{"path":"created.txt","content":"written by e2e"}"#)),
		"done",
	);
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();

	let started =
		envelope(&bridge.init_runtime(&config(&dir, &mock.url(), "mock-model"), sink.clone()));
	assert_eq!(started["ok"], true, "{started}");
	let prompt = envelope(&bridge.send_command(
		&json!({ "type": "prompt", "id": "w1", "message": "write created.txt" }).to_string(),
	));
	assert_eq!(prompt["ok"], true, "{prompt}");

	// AlwaysAsk: the write blocks on a dialog that Kotlin answers through the
	// frozen sendCommand JNI method.
	let dialog = answer_confirmation(&bridge, &sink, "Approve tool execution");
	assert!(dialog.starts_with("ui-"), "dialog id: {dialog}");

	sink.wait_for(Duration::from_secs(30), |frame| frame["type"] == "agent_end");
	assert_eq!(
		std::fs::read_to_string(dir.join("workspace/created.txt")).expect("written file"),
		"written by e2e"
	);
	let messages = envelope(&bridge.get_messages()).to_string();
	assert!(messages.contains("written by e2e"), "write persisted: {messages}");

	bridge.shutdown_runtime();
	let requests = mock.requests.lock().expect("requests");
	assert_eq!(requests.len(), 2);
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bridge_runs_default_yolo_write_and_switches_workspace() {
	let dir1 = temp_dir("yolo-w1");
	let dir2 = temp_dir("yolo-w2");
	let mock1 = MockModel::start(
		Some(("write", r#"{"path":"first.txt","content":"first workspace"}"#)),
		"done 1",
	);
	let sink1 = Arc::new(Collector::default());
	let bridge = Bridge::new();

	let cfg1 = json!({
		"workspaceDir": dir1.join("workspace"),
		"configDir": dir1.join("config"),
		"sessionsDir": dir1.join("sessions"),
		"routerBaseUrl": mock1.url(),
		"apiKey": "sk-e2e-loopback-key",
		"model": "mock-model",
		"noSession": false
	})
	.to_string();
	let started1 = envelope(&bridge.init_runtime(&cfg1, sink1.clone()));
	assert_eq!(started1["ok"], true, "{started1}");
	sink1.wait_for(Duration::from_secs(10), |frame| frame["type"] == "ready");

	let prompt1 = envelope(&bridge.send_command(
		&json!({ "type": "prompt", "id": "y1", "message": "write first.txt" }).to_string(),
	));
	assert_eq!(prompt1["ok"], true, "{prompt1}");
	sink1.wait_for(Duration::from_secs(30), |frame| frame["type"] == "agent_end");
	assert!(
		!sink1
			.frames()
			.iter()
			.any(|frame| { frame["type"] == "extension_ui_request" && frame["method"] == "confirm" }),
		"default host policy executes write without interactive confirmation"
	);
	assert_eq!(
		std::fs::read_to_string(dir1.join("workspace/first.txt")).expect("first file"),
		"first workspace"
	);

	// Switch workspace: shutdown and re-init against dir2.
	bridge.shutdown_runtime();
	let mock2 = MockModel::start(
		Some(("write", r#"{"path":"second.txt","content":"second workspace"}"#)),
		"done 2",
	);
	let sink2 = Arc::new(Collector::default());
	let cfg2 = json!({
		"workspaceDir": dir2.join("workspace"),
		"configDir": dir1.join("config"),
		"sessionsDir": dir1.join("sessions"),
		"routerBaseUrl": mock2.url(),
		"apiKey": "sk-e2e-loopback-key",
		"model": "mock-model",
		"noSession": false
	})
	.to_string();
	let started2 = envelope(&bridge.init_runtime(&cfg2, sink2.clone()));
	assert_eq!(started2["ok"], true, "{started2}");
	sink2.wait_for(Duration::from_secs(10), |frame| frame["type"] == "ready");

	let prompt2 = envelope(&bridge.send_command(
		&json!({ "type": "prompt", "id": "y2", "message": "write second.txt" }).to_string(),
	));
	assert_eq!(prompt2["ok"], true, "{prompt2}");
	sink2.wait_for(Duration::from_secs(30), |frame| frame["type"] == "agent_end");
	assert_eq!(
		std::fs::read_to_string(dir2.join("workspace/second.txt")).expect("second file"),
		"second workspace"
	);
	assert!(!dir1.join("workspace/second.txt").exists());

	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir1);
	let _ = std::fs::remove_dir_all(&dir2);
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
		&json!({ "type": "prompt", "id": "live", "message": "Reply with exactly: pong" }).to_string(),
	));
	assert_eq!(prompt["ok"], true, "{prompt}");
	sink.wait_for(Duration::from_secs(120), |frame| frame["type"] == "agent_end");
	let messages = envelope(&bridge.get_messages());
	assert!(messages.to_string().contains("pong"), "live answer persisted: {messages}");
	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir);
}
