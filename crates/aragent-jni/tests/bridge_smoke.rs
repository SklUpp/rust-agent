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
use aragent_jni::{Bridge, bridge::QueuedFrameSink};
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
	value["approvalMode"] = json!("invalid-mode");
	assert_eq!(
		envelope(&bridge.init_runtime(&value.to_string(), sink.clone()))["ok"],
		false
	);

	// Router URL without the key is a config error, not a half-configured host.
	value["approvalMode"] = json!("yolo");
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

#[test]
fn bridge_routes_extension_ui_response_control_frame() {
	let dir = temp_dir("control");
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();
	assert_eq!(
		envelope(&bridge.init_runtime(&config(&dir), sink.clone()))["ok"],
		true
	);
	let dialog = bridge.extension_ui().expect("live UI bridge");
	let handle = {
		let dialog = Arc::clone(&dialog);
		std::thread::spawn(move || {
			dialog.request(json!({ "method": "confirm", "title": "Approve" }), Some(Duration::from_secs(10)))
		})
	};
	let request = sink.wait_for(|frame| frame["method"] == "confirm" && frame["title"] == "Approve");
	let id = request["id"].as_str().expect("dialog id").to_string();

	// Kotlin answers through the frozen sendCommand JNI method.
	let ack = envelope(&bridge.send_command(
		&json!({ "type": "extension_ui_response", "id": id, "confirmed": true }).to_string(),
	));
	assert_eq!(ack["ok"], true, "{ack}");
	let response = handle.join().expect("dialog thread").expect("answer");
	assert_eq!(response.confirmed, Some(true));

	// Malformed control frames are rejected, never treated as commands.
	let bad = envelope(
		&bridge.send_command(&json!({ "type": "extension_ui_response", "confirmed": true }).to_string()),
	);
	assert_eq!(bad["ok"], false);

	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shutdown_fails_pending_dialogs_immediately() {
	let dir = temp_dir("shutdown-dialog");
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();
	assert_eq!(
		envelope(&bridge.init_runtime(&config(&dir), sink.clone()))["ok"],
		true
	);
	let dialog = bridge.extension_ui().expect("live UI bridge");
	let handle = {
		let dialog = Arc::clone(&dialog);
		std::thread::spawn(move || {
			dialog.request(json!({ "method": "confirm", "title": "lingering" }), Some(Duration::from_secs(30)))
		})
	};
	sink.wait_for(|frame| frame["method"] == "confirm" && frame["title"] == "lingering");
	let started = Instant::now();
	bridge.shutdown_runtime();
	assert!(handle.join().expect("dialog thread").is_none());
	assert!(started.elapsed() < Duration::from_secs(2), "shutdown denied promptly");
	sink.wait_for(|frame| frame["method"] == "cancel" && frame["reason"] == DENIED_UNATTENDED);
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn background_transition_discards_buffered_approval_answer() {
	let dir = temp_dir("stale-answer");
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();
	assert_eq!(
		envelope(&bridge.init_runtime(&config(&dir), sink.clone()))["ok"],
		true
	);
	let dialog = bridge.extension_ui().expect("live UI bridge");
	let mut approval = RpcApprovalInput::new(Arc::clone(&dialog), Some(Duration::from_secs(10)));

	let reader = std::thread::spawn(move || {
		let answer = approval.fill_buf().map(|bytes| bytes.to_vec());
		(approval, answer)
	});
	let request = sink.wait_for(|frame| frame["method"] == "confirm");
	let id = request["id"].as_str().expect("dialog id").to_string();
	assert_eq!(
		envelope(&bridge.send_command(
			&json!({ "type": "extension_ui_response", "id": id, "confirmed": true }).to_string(),
		))["ok"],
		true
	);
	let (mut approval, answer) = reader.join().expect("approval thread");
	assert_eq!(answer.expect("approved"), b"yes\n");

	// The buffered "yes" is from the previous foreground epoch: after a
	// background transition it must not be reused for the next tool.
	bridge.set_foreground_active(false);
	let error = approval.fill_buf().expect_err("stale answer discarded");
	assert_eq!(error.to_string(), DENIED_UNATTENDED);
	bridge.set_foreground_active(true);

	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir);
}

struct AsyncProbeSink {
	inner:  Arc<Collector>,
	bridge: Arc<Bridge>,
	fired:  std::sync::atomic::AtomicBool,
}

impl FrameSink for AsyncProbeSink {
	fn send(&self, frame: Value) {
		let trigger = frame["type"] == "response"
			&& !self.fired.swap(true, std::sync::atomic::Ordering::SeqCst);
		self.inner.push(frame);
		if trigger {
			let bridge = Arc::clone(&self.bridge);
			let inner = Arc::clone(&self.inner);
			// Emulates Kotlin calling getState() from inside onFrame: it must
			// complete while the sendCommand JNI entry still holds the mutex.
			std::thread::spawn(move || {
				let state = serde_json::from_str::<Value>(&bridge.get_state())
					.unwrap_or(Value::Null);
				inner.push(json!({ "type": "callback_state", "state": state }));
			});
		}
	}
}

#[test]
fn frame_callback_can_call_get_state_without_deadlock() {
	let dir = temp_dir("callback");
	let collector = Arc::new(Collector::default());
	let bridge = Arc::new(Bridge::new());
	let sink = Arc::new(AsyncProbeSink {
		inner:  Arc::clone(&collector),
		bridge: Arc::clone(&bridge),
		fired:  std::sync::atomic::AtomicBool::new(false),
	});
	assert_eq!(
		envelope(&bridge.init_runtime(&config(&dir), sink))["ok"],
		true
	);
	assert_eq!(
		envelope(&bridge.send_command(
			&json!({ "type": "negotiate_protocol", "id": "probe", "protocolVersion": 2 }).to_string()
		))["ok"],
		true
	);
	let callback = collector.wait_for(|frame| frame["type"] == "callback_state");
	assert!(
		callback["state"].is_object() || callback["state"].is_null(),
		"getState returned from the callback: {callback}"
	);
	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir);
}


#[test]
fn queued_frame_sink_runs_reentrant_get_state() {
	let dir = temp_dir("queued-state");
	let collector = Arc::new(Collector::default());
	let bridge = Arc::new(Bridge::new());
	let callback_bridge = Arc::clone(&bridge);
	let callback_frames = Arc::clone(&collector);
	let mut fired = false;
	let sink = Arc::new(QueuedFrameSink::new(move |json: String| {
		let frame = serde_json::from_str::<Value>(&json).unwrap_or(Value::Null);
		let response = frame["type"] == "response";
		callback_frames.push(frame);
		if response && !fired {
			fired = true;
			let state = serde_json::from_str::<Value>(&callback_bridge.get_state())
				.unwrap_or(Value::Null);
			callback_frames.push(json!({ "type": "callback_state", "state": state }));
		}
	}));
	assert_eq!(
		envelope(&bridge.init_runtime(&config(&dir), sink))["ok"],
		true
	);
	assert_eq!(
		envelope(&bridge.send_command(
			&json!({ "type": "negotiate_protocol", "id": "probe", "protocolVersion": 2 }).to_string()
		))["ok"],
		true
	);
	let callback = collector.wait_for(|frame| frame["type"] == "callback_state");
	assert!(callback["state"]["sessionId"].is_string(), "{callback}");
	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn queued_frame_sink_shutdown_inside_on_frame_does_not_self_join() {
	let dir = temp_dir("queued-shutdown");
	let collector = Arc::new(Collector::default());
	let bridge = Arc::new(Bridge::new());
	let callback_bridge = Arc::clone(&bridge);
	let callback_frames = Arc::clone(&collector);
	let mut fired = false;
	let sink = Arc::new(QueuedFrameSink::new(move |json: String| {
		let frame = serde_json::from_str::<Value>(&json).unwrap_or(Value::Null);
		let response = frame["type"] == "response";
		callback_frames.push(frame);
		if response && !fired {
			fired = true;
			callback_frames.push(json!({ "type": "shutdown_started" }));
			// Kotlin may call shutdownRuntime directly from FrameSink.onFrame.
			// The host (and this sink) drop on the worker thread here.
			callback_bridge.shutdown_runtime();
			callback_frames.push(json!({ "type": "shutdown_done" }));
		}
	}));
	assert_eq!(
		envelope(&bridge.init_runtime(&config(&dir), sink))["ok"],
		true
	);
	assert_eq!(
		envelope(&bridge.send_command(
			&json!({ "type": "negotiate_protocol", "id": "bye", "protocolVersion": 2 }).to_string()
		))["ok"],
		true
	);
	collector.wait_for(|frame| frame["type"] == "shutdown_done");
	let off = envelope(&bridge.get_state());
	assert_eq!(off["ok"], false, "runtime shut down from the callback");
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn queued_frame_sink_never_drops_critical_frames() {
	let collected: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
	let gate: Arc<(Mutex<bool>, Condvar)> = Arc::new((Mutex::new(false), Condvar::new()));
	let entered: Arc<(Mutex<bool>, Condvar)> = Arc::new((Mutex::new(false), Condvar::new()));
	let sink = {
		let collected = Arc::clone(&collected);
		let gate = Arc::clone(&gate);
		let entered = Arc::clone(&entered);
		Arc::new(QueuedFrameSink::new(move |json: String| {
			{
				let (blocked, wake) = &*entered;
				*blocked.lock().expect("entered") = true;
				wake.notify_all();
			}
			{
				let (released, wake) = &*gate;
				let mut released = released.lock().expect("gate");
				while !*released {
					released = wake.wait(released).expect("gate wait");
				}
			}
			collected
				.lock()
				.expect("collected")
				.push(serde_json::from_str(&json).expect("frame json"));
		}))
	};

	// Block the worker on the opening frame, then overflow the droppable queue.
	sink.send(json!({ "type": "message_start" }));
	{
		let (blocked, wake) = &*entered;
		let mut blocked = blocked.lock().expect("entered");
		while !*blocked {
			blocked = wake.wait(blocked).expect("entered wait");
		}
	}
	let updates = QueuedFrameSink::UPDATE_CAPACITY + 1024;
	for n in 0..updates {
		sink.send(json!({ "type": "message_update", "n": n }));
	}
	// Critical frames queued behind the updates must survive, in order.
	sink.send(json!({ "type": "message_end" }));
	sink.send(json!({ "type": "response", "id": "r1" }));
	sink.send(json!({ "type": "agent_end", "messages": [] }));

	{
		let (released, wake) = &*gate;
		*released.lock().expect("gate") = true;
		wake.notify_all();
	}

	let expected = 1 + QueuedFrameSink::UPDATE_CAPACITY + 3;
	let deadline = Instant::now() + Duration::from_secs(5);
	loop {
		let len = collected.lock().expect("collected").len();
		if len >= expected {
			assert_eq!(len, expected, "unexpected extra frames");
			break;
		}
		assert!(
			Instant::now() < deadline,
			"worker did not finish; got {len} of {expected} frames"
		);
		std::thread::sleep(Duration::from_millis(10));
	}

	let frames = collected.lock().expect("collected").clone();
	assert_eq!(frames[0]["type"], "message_start");
	// Only the oldest 1024 updates were dropped; survivors keep strict FIFO.
	let first_survivor = updates - QueuedFrameSink::UPDATE_CAPACITY;
	for (offset, frame) in frames[1..1 + QueuedFrameSink::UPDATE_CAPACITY].iter().enumerate() {
		assert_eq!(frame["type"], "message_update");
		assert_eq!(
			frame["n"].as_u64(),
			Some((first_survivor + offset) as u64),
			"updates lost FIFO order at survivor {offset}"
		);
	}
	let tail = &frames[1 + QueuedFrameSink::UPDATE_CAPACITY..];
	assert_eq!(
		tail
			.iter()
			.map(|frame| frame["type"].as_str().expect("frame type"))
			.collect::<Vec<_>>(),
		["message_end", "response", "agent_end"]
	);
}

#[test]
fn list_sessions_and_delete_session_manage_durable_and_legacy() {
	let dir = temp_dir("sessions");
	let sessions_dir = dir.join("sessions");
	std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
	let legacy_path = sessions_dir.join("legacy-1.jsonl");
	std::fs::write(&legacy_path, "{\"type\":\"session\",\"name\":\"Legacy\"}\n").expect("legacy");

	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();
	let cfg = json!({
		"workspaceDir": dir.join("workspace"),
		"configDir": dir.join("config"),
		"sessionsDir": sessions_dir,
		"approvalMode": "always-ask",
		"noSession": false
	})
	.to_string();
	assert_eq!(envelope(&bridge.init_runtime(&cfg, sink.clone()))["ok"], true);
	assert_eq!(sink.wait_for(|frame| frame["type"] == "ready")["type"], "ready");

	let state: Value = serde_json::from_str(&bridge.get_state()).expect("state JSON");
	let session_id = state["sessionId"].as_str().expect("session id").to_string();
	let dir_str = sessions_dir.to_string_lossy().to_string();

	let listed = envelope(&bridge.list_sessions(&dir_str));
	assert_eq!(listed["ok"], true, "{listed}");
	let items = listed["sessions"].as_array().expect("sessions array");
	assert!(items.iter().any(|item| item["id"] == session_id), "{listed}");
	assert!(
		items.iter().any(|item| item["id"] == "legacy-1" && item["status"] == "legacy"),
		"{listed}"
	);

	assert_eq!(envelope(&bridge.delete_session(&dir_str, "../escape"))["ok"], false);
	assert_eq!(envelope(&bridge.delete_session(&dir_str, "legacy-1"))["ok"], true);
	assert!(!legacy_path.exists());

	bridge.shutdown_runtime();
	assert_eq!(envelope(&bridge.delete_session(&dir_str, &session_id))["ok"], true);

	let after = envelope(&bridge.list_sessions(&dir_str));
	assert_eq!(after["ok"], true, "{after}");
	assert!(after["sessions"].as_array().expect("sessions array").is_empty(), "{after}");

	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn init_runtime_resumes_existing_session_id_and_skips_missing() {
	let dir = temp_dir("resume_id");
	let sessions_dir = dir.join("sessions");
	std::fs::create_dir_all(&sessions_dir).expect("sessions dir");

	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();
	let base_cfg = json!({
		"workspaceDir": dir.join("workspace"),
		"configDir": dir.join("config"),
		"sessionsDir": sessions_dir,
		"approvalMode": "always-ask",
		"noSession": false
	});
	assert_eq!(envelope(&bridge.init_runtime(&base_cfg.to_string(), sink.clone()))["ok"], true);
	assert_eq!(sink.wait_for(|frame| frame["type"] == "ready")["type"], "ready");
	let first_id = serde_json::from_str::<Value>(&bridge.get_state())
		.expect("state JSON")["sessionId"]
		.as_str()
		.expect("sessionId")
		.to_string();
	bridge.shutdown_runtime();

	let mut resume_cfg = base_cfg.clone();
	resume_cfg["sessionId"] = json!(first_id);
	assert_eq!(envelope(&bridge.init_runtime(&resume_cfg.to_string(), sink.clone()))["ok"], true);
	let resumed_id = serde_json::from_str::<Value>(&bridge.get_state())
		.expect("resumed state")["sessionId"]
		.as_str()
		.expect("sessionId")
		.to_string();
	assert_eq!(resumed_id, first_id);
	bridge.shutdown_runtime();

	let mut missing_cfg = base_cfg;
	missing_cfg["sessionId"] = json!("nonexistent-session-id");
	assert_eq!(envelope(&bridge.init_runtime(&missing_cfg.to_string(), sink))["ok"], true);
	let fresh_id = serde_json::from_str::<Value>(&bridge.get_state())
		.expect("fresh state")["sessionId"]
		.as_str()
		.expect("sessionId")
		.to_string();
	assert_ne!(fresh_id, "nonexistent-session-id");
	assert_ne!(fresh_id, first_id);
	bridge.shutdown_runtime();

	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn init_runtime_applies_and_rejects_thinking_level() {
	let dir = temp_dir("thinking");
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();

	let mut bad: Value = serde_json::from_str(&config(&dir)).expect("config");
	bad["thinking"] = json!("bogus");
	let rejected = envelope(&bridge.init_runtime(&bad.to_string(), sink.clone()));
	assert_eq!(rejected["ok"], false, "{rejected}");
	assert!(rejected["error"].as_str().unwrap_or_default().contains("thinking"));

	let mut good: Value = serde_json::from_str(&config(&dir)).expect("config");
	good["thinking"] = json!("medium");
	let started = envelope(&bridge.init_runtime(&good.to_string(), sink.clone()));
	assert_eq!(started["ok"], true, "{started}");
	assert_eq!(sink.wait_for(|frame| frame["type"] == "ready")["type"], "ready");
	let state: Value = serde_json::from_str(&bridge.get_state()).expect("state JSON");
	assert_eq!(state["thinkingLevel"], "medium");
	assert_eq!(state["autoCompactionEnabled"], true);
	bridge.shutdown_runtime();

	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_catalog_and_set_setting_use_the_host_config_dir() {
	let dir = temp_dir("settings");
	let workspace = dir.join("workspace");
	let config_dir = dir.join("config");
	let bridge = Bridge::new();
	let workspace_str = workspace.to_string_lossy().to_string();
	let config_str = config_dir.to_string_lossy().to_string();
	let key = "model.streamPartial.memorySnapshotChunks";

	let catalog = envelope(&bridge.get_settings_catalog(&workspace_str, &config_str));
	assert_eq!(catalog["ok"], true, "{catalog}");
	let settings = catalog["settings"].as_array().expect("settings array");
	assert!(settings.len() > 1, "{catalog}");
	let initial = settings
		.iter()
		.find(|entry| entry["path"] == key)
		.expect("schema entry")
		.clone();
	assert_eq!(initial["credential"], false);
	assert_eq!(initial["isModified"], false);
	assert!(initial["effectiveValue"].is_number(), "{initial}");
	assert!(initial["ui"].is_object(), "{initial}");

	assert_eq!(envelope(&bridge.set_setting(&workspace_str, &config_str, key, "7"))["ok"], true);
	let updated = envelope(&bridge.get_settings_catalog(&workspace_str, &config_str));
	let updated = updated["settings"]
		.as_array()
		.expect("settings array")
		.iter()
		.find(|entry| entry["path"] == key)
		.expect("schema entry")
		.clone();
	assert_eq!(updated["effectiveValue"], json!(7));
	assert_eq!(updated["isModified"], true);

	// `null` deletes the key; malformed values and unknown keys are refused.
	assert_eq!(
		envelope(&bridge.set_setting(&workspace_str, &config_str, key, "null"))["ok"],
		true
	);
	assert_eq!(
		envelope(&bridge.set_setting(&workspace_str, &config_str, key, "not json"))["ok"],
		false
	);
	assert_eq!(
		envelope(&bridge.set_setting(&workspace_str, &config_str, "nope.nope", "1"))["ok"],
		false
	);

	// Credentials are flagged but never exposed.
	let secret = "searxng.token";
	assert_eq!(
		envelope(&bridge.set_setting(&workspace_str, &config_str, secret, "\"tok\""))["ok"],
		true
	);
	let redacted = envelope(&bridge.get_settings_catalog(&workspace_str, &config_str));
	let entry = redacted["settings"]
		.as_array()
		.expect("settings array")
		.iter()
		.find(|entry| entry["path"] == secret)
		.expect("credential entry")
		.clone();
	assert_eq!(entry["credential"], true);
	assert_eq!(entry["redacted"], true);
	assert!(entry.get("effectiveValue").is_none(), "{entry}");

	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn blob_gc_counts_and_deletes_only_unreferenced_orphans() {
	let dir = temp_dir("blob-gc");
	let sessions_dir = dir.join("sessions");
	let blobs_dir = dir.join("blobs");
	std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
	std::fs::create_dir_all(&blobs_dir).expect("blobs dir");
	let hash = "c".repeat(64);
	let blob = blobs_dir.join(&hash);
	std::fs::write(&blob, b"orphan").expect("blob");
	// The GC keeps blobs written inside its 5 minute write-grace window.
	let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
	std::fs::File::options()
		.write(true)
		.open(&blob)
		.expect("open blob")
		.set_modified(old)
		.expect("set mtime");

	let bridge = Bridge::new();
	let dir_str = sessions_dir.to_string_lossy().to_string();

	let dry = envelope(&bridge.run_blob_gc(&dir_str, false));
	assert_eq!(dry["ok"], true, "{dry}");
	assert_eq!(dry["referenced"], json!(0));
	assert_eq!(dry["candidates"], json!(1));
	assert_eq!(dry["wouldDelete"], json!(1));
	assert_eq!(dry["deleted"], json!(0));
	assert!(blob.is_file(), "dry run must not delete");

	let applied = envelope(&bridge.run_blob_gc(&dir_str, true));
	assert_eq!(applied["ok"], true, "{applied}");
	assert_eq!(applied["deleted"], json!(1));
	assert_eq!(applied["bytes"], json!(6));
	assert!(!blob.exists(), "apply must delete the orphan");

	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn move_session_and_export_session_zip_round_trip() {
	let dir = temp_dir("move-export");
	let sessions_dir = dir.join("sessions");
	let target = dir.join("target");
	std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
	std::fs::create_dir_all(&target).expect("target dir");

	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();
	let cfg = json!({
		"workspaceDir": dir.join("workspace"),
		"configDir": dir.join("config"),
		"sessionsDir": sessions_dir,
		"approvalMode": "always-ask",
		"noSession": false
	})
	.to_string();
	assert_eq!(envelope(&bridge.init_runtime(&cfg, sink.clone()))["ok"], true);
	assert_eq!(sink.wait_for(|frame| frame["type"] == "ready")["type"], "ready");
	let session_id = serde_json::from_str::<Value>(&bridge.get_state())
		.expect("state JSON")["sessionId"]
		.as_str()
		.expect("sessionId")
		.to_string();
	bridge.shutdown_runtime();

	let dir_str = sessions_dir.to_string_lossy().to_string();
	let target_str = target.to_string_lossy().to_string();
	let moved = envelope(&bridge.move_session(&dir_str, &session_id, &target_str));
	assert_eq!(moved["ok"], true, "{moved}");
	assert_eq!(
		moved["sessionPath"].as_str().expect("sessionPath").to_string(),
		sessions_dir
			.join(format!("{session_id}.jsonl"))
			.to_string_lossy()
			.to_string()
	);
	assert_eq!(
		moved["cwd"].as_str().expect("cwd").to_string(),
		std::fs::canonicalize(&target)
			.expect("canonical target")
			.to_string_lossy()
			.to_string()
	);

	let output = dir.join("export.zip");
	let output_str = output.to_string_lossy().to_string();
	let exported = envelope(&bridge.export_session_zip(&dir_str, &session_id, &output_str));
	assert_eq!(exported["ok"], true, "{exported}");
	assert_eq!(exported["outputPath"], json!(output_str));
	assert!(output.is_file(), "zip must exist");
	assert_eq!(
		exported["bytes"].as_u64().expect("bytes"),
		std::fs::metadata(&output).expect("zip metadata").len()
	);

	assert_eq!(
		envelope(&bridge.export_session_zip(&dir_str, "../escape", &output_str))["ok"],
		false
	);
	assert_eq!(
		envelope(&bridge.export_session_zip(&dir_str, "missing-session", &output_str))["ok"],
		false
	);
	assert_eq!(envelope(&bridge.move_session(&dir_str, "missing-session", &target_str))["ok"], false);

	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn side_question_context_breakdown_and_queue_commands_respond() {
	let dir = temp_dir("side");
	let sink = Arc::new(Collector::default());
	let bridge = Bridge::new();
	assert_eq!(envelope(&bridge.init_runtime(&config(&dir), sink.clone()))["ok"], true);
	assert_eq!(sink.wait_for(|frame| frame["type"] == "ready")["type"], "ready");

	let sent = envelope(&bridge.send_command(
		&json!({ "type": "get_context_breakdown", "id": "c1" }).to_string(),
	));
	assert_eq!(sent["ok"], true, "{sent}");
	let breakdown = sink.wait_for(|frame| frame["type"] == "response" && frame["id"] == "c1");
	assert_eq!(breakdown["success"], true, "{breakdown}");
	let data = &breakdown["data"];
	assert!(data["totalTokens"].is_u64(), "{data}");
	assert!(data["contextWindow"].is_u64(), "{data}");
	assert!(data["autoCompactBuffer"].is_u64(), "{data}");
	assert!(data["freeTokens"].is_u64(), "{data}");
	let categories = data["categories"].as_array().expect("categories");
	let keys: Vec<&str> = categories
		.iter()
		.filter_map(|category| category["key"].as_str())
		.collect();
	assert_eq!(
		keys,
		["systemPrompt", "systemTools", "systemContext", "skills", "messages"]
	);

	let sent = envelope(&bridge.send_command(&json!({ "type": "get_queue", "id": "q1" }).to_string()));
	assert_eq!(sent["ok"], true, "{sent}");
	let queue = sink.wait_for(|frame| frame["type"] == "response" && frame["id"] == "q1");
	assert_eq!(queue["success"], true, "{queue}");
	assert_eq!(queue["data"]["steering"], json!([]));
	assert_eq!(queue["data"]["followUp"], json!([]));

	// Removing from an empty queue reports no removal instead of failing.
	let sent = envelope(&bridge.send_command(
		&json!({ "type": "remove_queued", "id": "q2", "queue": "steering", "index": 3 })
			.to_string(),
	));
	assert_eq!(sent["ok"], true, "{sent}");
	let removed = sink.wait_for(|frame| frame["type"] == "response" && frame["id"] == "q2");
	assert_eq!(removed["success"], true, "{removed}");
	assert_eq!(removed["data"]["removed"], Value::Null);
	assert_eq!(removed["data"]["steering"], json!([]));

	// A blank side question is rejected before any provider call.
	let sent =
		envelope(&bridge.send_command(&json!({ "type": "btw", "id": "b1", "question": "  " }).to_string()));
	assert_eq!(sent["ok"], true, "{sent}");
	let refused = sink.wait_for(|frame| frame["type"] == "response" && frame["id"] == "b1");
	assert_eq!(refused["success"], false, "{refused}");
	assert!(
		refused["error"]
			.as_str()
			.unwrap_or_default()
			.contains("btw requires a question"),
		"{refused}"
	);

	// `get_state` now carries both queue arrays next to the count.
	let state: Value = serde_json::from_str(&bridge.get_state()).expect("state JSON");
	assert_eq!(state["queuedSteering"], json!([]));
	assert_eq!(state["queuedFollowUp"], json!([]));
	assert_eq!(state["queuedMessageCount"], json!(0));

	bridge.shutdown_runtime();
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn blob_gc_refuses_a_root_that_is_not_a_sessions_directory() {
	let dir = temp_dir("blob-gc-guard");
	let blobs_dir = dir.join("blobs");
	std::fs::create_dir_all(&blobs_dir).expect("blobs dir");
	let hash = "d".repeat(64);
	let blob = blobs_dir.join(&hash);
	std::fs::write(&blob, b"referenced").expect("blob");
	let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
	std::fs::File::options()
		.write(true)
		.open(&blob)
		.expect("open blob")
		.set_modified(old)
		.expect("set mtime");

	let bridge = Bridge::new();
	// Deriving `<agent dir>` from a missing root would scan `<dir>/blobs`, so the
	// call must fail before any reference scan or deletion.
	let missing = dir.join("missing").to_string_lossy().to_string();
	let refused = envelope(&bridge.run_blob_gc(&missing, true));
	assert_eq!(refused["ok"], false, "{refused}");
	assert!(
		refused["error"]
			.as_str()
			.unwrap_or_default()
			.contains("not a sessions directory"),
		"{refused}"
	);

	// An existing directory that is not named `sessions` is refused as well.
	let wrong = dir.join("wrong");
	std::fs::create_dir_all(&wrong).expect("wrong dir");
	let wrong = wrong.to_string_lossy().to_string();
	let refused = envelope(&bridge.run_blob_gc(&wrong, true));
	assert_eq!(refused["ok"], false, "{refused}");
	assert!(refused["error"].as_str().unwrap_or_default().contains("sessions"), "{refused}");

	assert!(blob.is_file(), "a refused run must not delete blobs");
	let _ = std::fs::remove_dir_all(&dir);
}
