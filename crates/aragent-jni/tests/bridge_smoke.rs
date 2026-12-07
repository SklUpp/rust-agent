//! Host smoke tests for the pure-Rust bridge. No JVM is involved.

use std::{
	io::BufRead,
	sync::{Arc, Condvar, Mutex},
	time::{Duration, Instant},
};

use aragent::rpc::{
	input::{DENIED_UNATTENDED, RpcApprovalInput},
	session::FrameSink,
};
use aragent_jni::Bridge;
use serde_json::{Value, json};

#[derive(Default)]
struct Collector {
	frames: Mutex<Vec<Value>>,
	wake:   Condvar,
}

impl Collector {
	fn push(&self, frame: Value) {
		self.frames.lock().expect("collector").push(frame);
		self.wake.notify_all();
	}

	fn frames(&self) -> Vec<Value> {
		self.frames.lock().expect("collector").clone()
	}

	fn wait_for(&self, predicate: impl Fn(&Value) -> bool) -> Value {
		let deadline = Instant::now() + Duration::from_secs(5);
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
		self.push(frame);
	}
}

fn config(dir: &std::path::Path) -> String {
	json!({
		"workspaceDir": dir.join("workspace"),
		"configDir": dir.join("config"),
		"approvalMode": "always-ask",
		"noSession": true
	})
	.to_string()
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
	let dir = std::env::temp_dir().join(format!(
		"aragent-jni-{tag}-{}-{}",
		std::process::id(),
		std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.unwrap_or_default()
			.as_nanos()
	));
	std::fs::create_dir_all(dir.join("workspace")).expect("temp workspace");
	std::fs::create_dir_all(dir.join("config")).expect("temp config");
	dir
}

fn envelope(text: &str) -> Value {
	serde_json::from_str(text).unwrap_or_else(|error| panic!("not JSON ({error}): {text}"))
}

#[test]
fn bridge_lifecycle_dispatch_and_rebind_snapshots() {
	let dir = temp_dir("lifecycle");
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();

	let started = envelope(&bridge.init_runtime(&config(&dir), sink.clone()));
	assert_eq!(started["ok"], true, "{started}");
	assert_eq!(sink.wait_for(|frame| frame["type"] == "ready")["type"], "ready");

	// D56: a second init on a live runtime is refused.
	let second = envelope(&bridge.init_runtime(&config(&dir), sink.clone()));
	assert_eq!(second["ok"], false);
	assert!(second["error"].as_str().unwrap_or_default().contains("D56"));

	let sent = envelope(&bridge.send_command(
		&json!({ "type": "negotiate_protocol", "id": "n1", "protocolVersion": 2 }).to_string(),
	));
	assert_eq!(sent["ok"], true, "{sent}");
	let negotiated = sink.wait_for(|frame| frame["type"] == "response" && frame["id"] == "n1");
	assert_eq!(negotiated["success"], true);

	assert_eq!(
		envelope(&bridge.send_command(
			&json!({ "type": "get_state", "id": "s1" }).to_string()
		))["ok"],
		true
	);
	let state = sink.wait_for(|frame| frame["type"] == "response" && frame["id"] == "s1");
	assert_eq!(state["success"], true);
	let session_id = state["data"]["sessionId"]
		.as_str()
		.expect("session id")
		.to_string();

	// Rebind snapshots do not consume a command id.
	let rebound: Value = serde_json::from_str(&bridge.get_state()).expect("state JSON");
	assert_eq!(rebound["sessionId"], session_id);
	let messages: Value = serde_json::from_str(&bridge.get_messages()).expect("messages JSON");
	assert!(messages["messages"].is_array());

	// Backgrounded: commands and snapshots still work; UI gates are tested below.
	bridge.set_foreground_active(false);
	assert_eq!(
		serde_json::from_str::<Value>(&bridge.get_messages()).expect("messages JSON")["messages"]
			.as_array()
			.expect("array")
			.len(),
		0
	);

	assert_eq!(envelope(&bridge.cancel_turn())["ok"], true);
	// Cancel with no live turn is still an accepted no-op, not an error.
	assert_eq!(
		envelope(&bridge.send_command(&json!({ "type": "abort", "id": "a1" }).to_string()))["ok"],
		true
	);

	bridge.shutdown_runtime();
	bridge.shutdown_runtime();
	let off = envelope(&bridge.get_state());
	assert_eq!(off["ok"], false);

	// A new runtime may start after a clean shutdown.
	let restarted = envelope(&bridge.init_runtime(&config(&dir), sink));
	assert_eq!(restarted["ok"], true, "{restarted}");
	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bridge_rejects_invalid_config_and_missing_router_secret() {
	let dir = temp_dir("invalid");
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();

	assert_eq!(envelope(&bridge.init_runtime("not json", sink.clone()))["ok"], false);

	let mut value: Value = serde_json::from_str(&config(&dir)).expect("config");
	value["approvalMode"] = json!("yolo");
	assert_eq!(
		envelope(&bridge.init_runtime(&value.to_string(), sink.clone()))["ok"],
		false
	);

	// Router URL without the key is a config error, not a half-configured host.
	value["approvalMode"] = json!("always-ask");
	value["routerBaseUrl"] = json!("http://127.0.0.1:9/v1");
	assert_eq!(envelope(&bridge.init_runtime(&value.to_string(), sink))["ok"], false);
	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn background_transition_denies_pending_ui_with_denied_unattended() {
	let dir = temp_dir("foreground");
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();
	assert_eq!(
		envelope(&bridge.init_runtime(&config(&dir), sink.clone()))["ok"],
		true
	);

	// This is the same bridge object the host uses for approvals/ask.
	let dialog = bridge.extension_ui().expect("live UI bridge");
	let handle = {
		let pending_ui = Arc::clone(&dialog);
		std::thread::spawn(move || {
			pending_ui.request(
				json!({ "method": "confirm", "title": "Approve", "message": "run?" }),
				Some(Duration::from_secs(30)),
			)
		})
	};
	// The dialog is on screen; backgrounding must fail it immediately.
	sink.wait_for(|frame| frame["method"] == "confirm" && frame["title"] == "Approve");
	let started = Instant::now();
	bridge.set_foreground_active(false);
	assert!(handle.join().expect("dialog thread").is_none());
	assert!(started.elapsed() < Duration::from_secs(1));

	let denial = sink.wait_for(|frame| {
		frame["method"] == "cancel" && frame["reason"] == DENIED_UNATTENDED
	});
	assert!(denial["targetId"].is_string());
	assert!(denial.get("title").is_none() && denial.get("message").is_none());

	// Incoming requests are denied without emitting a second dialog.
	let started = Instant::now();
	assert!(
		dialog
			.request(json!({ "method": "confirm", "title": "late" }), Some(Duration::from_secs(30)))
			.is_none()
	);
	assert!(started.elapsed() < Duration::from_secs(1));

	// The approval gate reports the typed denial to the tool.
	let mut approval = RpcApprovalInput::new(dialog, None);
	let error = approval.fill_buf().expect_err("approval denied");
	assert_eq!(error.to_string(), DENIED_UNATTENDED);

	bridge.set_foreground_active(true);
	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir);
}
