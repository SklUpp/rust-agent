use serde_json::json;

use super::{builders::*, harness::*, *};

// ---- C1c workspace resolver fakes/tests ----

#[tokio::test]
async fn resolver_create_writes_canonical_header_and_rejects_before_close() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let resolver = fake_resolver();
	let host = resolver_host(
		Arc::new(MemorySessionLog::default()),
		Arc::clone(&sink_events),
		text_responses(&[]),
		Arc::clone(&resolver),
	);
	// Missing, empty, and literal "default" all select the default
	// bundle on the create path; the header stores its canonical id.
	assert_eq!(header_workspace(&host, json!({})).await, "/ws/default");
	assert_eq!(header_workspace(&host, json!({"workspace": ""})).await, "/ws/default");
	assert_eq!(header_workspace(&host, json!({"workspace": "default"})).await, "/ws/default");
	assert_eq!(header_workspace(&host, json!({"workspace": "/ws/a"})).await, "/ws/a");
	let active_id = {
		let created = host
			.execute("session.create", json!({"workspace": "/ws/b"}))
			.await
			.expect("create b");
		created["session"]["header"]["session_id"]
			.as_str()
			.expect("id")
			.to_string()
	};
	// A non-allowlisted workspace rejects before lifecycle/close:
	// the active session must survive untouched.
	let error = host
		.execute("session.create", json!({"workspace": "/ws/evil"}))
		.await
		.expect_err("non-allowlisted must fail");
	assert_eq!(error.code, ErrorCode::InvalidRequest);
	assert_eq!(error.message, "unsupported workspace");
	let status = session_status(&host, &active_id).await;
	assert_eq!(status["active"], true, "active session untouched: {status}");
	assert_eq!(status["matched"], true, "active session untouched: {status}");
	host.shutdown().await;
}

#[tokio::test]
async fn resolver_open_switches_bundles_and_rejects_legacy_default_header() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let resolver = fake_resolver();
	let store = Arc::new(MemorySessionLog::default());
	let host = resolver_host(
		store.clone(),
		Arc::clone(&sink_events),
		text_responses(&[]),
		Arc::clone(&resolver),
	);
	let created_a = host
		.execute("session.create", json!({"workspace": "/ws/a"}))
		.await
		.expect("create a");
	let id_a = created_a["session"]["header"]["session_id"]
		.as_str()
		.expect("id a")
		.to_string();
	let created_b = host
		.execute("session.create", json!({"workspace": "/ws/b"}))
		.await
		.expect("create b");
	let id_b = created_b["session"]["header"]["session_id"]
		.as_str()
		.expect("id b")
		.to_string();

	// Open resolves from the stored canonical header and switches.
	let opened = host
		.execute("session.open", json!({"session_id": id_a}))
		.await
		.expect("open a");
	assert_eq!(opened["session"]["header"]["workspace"], "/ws/a");
	assert_eq!(session_status(&host, &id_a).await["active"], true);

	// Legacy literal "default" headers are never aliased on open,
	// and the previous active session is closed (close-then-fail).
	store
		.create("s-legacy", "default")
		.await
		.expect("seed legacy");
	let error = host
		.execute("session.open", json!({"session_id": "s-legacy"}))
		.await
		.expect_err("legacy default header must fail");
	assert_eq!(error.code, ErrorCode::InvalidRequest);
	assert_eq!(error.message, "unsupported workspace");
	assert!(
		!resolver
			.resolve_calls
			.lock()
			.expect("calls")
			.iter()
			.any(|c| c == "default"),
		"resolve must not be called for a legacy default header"
	);
	assert_eq!(session_status(&host, &id_a).await["active"], false);
	assert_eq!(session_status(&host, &id_b).await["active"], false);
	host.shutdown().await;
}

#[tokio::test]
async fn resolver_actor_uses_bundle_workspace_after_switch() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let read_then_done = |marker_call: &str| {
		[
			ModelResponse {
				text:          String::new(),
				tool_calls:    vec![ToolCall {
					id:                marker_call.to_string(),
					name:              "read".to_string(),
					arguments:         json!({"path": "marker.txt"}),
					thought_signature: None,
				}],
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			},
			ModelResponse {
				text:          "done".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			},
		]
	};
	let mut responses: std::collections::VecDeque<ModelResponse> = read_then_done("c-a")
		.into_iter()
		.chain(read_then_done("c-b"))
		.collect();
	let host = resolver_host(
		store.clone(),
		Arc::clone(&sink_events),
		std::mem::take(&mut responses),
		fake_resolver(),
	);
	for (workspace, marker) in [("/ws/a", "marker:/ws/a"), ("/ws/b", "marker:/ws/b")] {
		let created = host
			.execute("session.create", json!({"workspace": workspace}))
			.await
			.expect("create");
		let session_id = created["session"]["header"]["session_id"]
			.as_str()
			.expect("id")
			.to_string();
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": "p1", "text": "read marker", "model": "m"}),
			)
			.await
			.expect("prompt");
		wait_for_completed(&sink_events, if workspace == "/ws/a" { 1 } else { 2 }).await;
		let events = stored_events(&store, &session_id);
		let contents: Vec<&str> = events
			.iter()
			.filter_map(|event| match &event.kind {
				EventKind::ToolResult { data, .. } => data.content.as_deref(),
				_ => None,
			})
			.collect();
		assert!(
			contents.iter().any(|content| content.contains(marker)),
			"{workspace} actor must read its bundle workspace ({marker:?}), got {contents:?}"
		);
	}
	host.shutdown().await;
}

#[tokio::test]
async fn absent_resolver_preserves_singleton_fallback_semantics() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(store.clone(), Arc::clone(&sink_events), &[]);
	let kernel = Arc::new(FakeEvalKernel::default());
	let kernel_port: Arc<dyn EvalKernelPort> = kernel.clone();
	host.set_eval_kernel(Some(kernel_port));

	// Default create still stores the config default workspace.
	assert_eq!(header_workspace(&host, json!({})).await, "default");
	assert_eq!(header_workspace(&host, json!({"workspace": "default"})).await, "default");
	let error = host
		.execute("session.create", json!({"workspace": "/ws/a"}))
		.await
		.expect_err("absent resolver keeps the singleton restriction");
	assert_eq!(error.code, ErrorCode::InvalidRequest);
	assert_eq!(error.message, "unsupported workspace");
	host.shutdown().await;
	assert_eq!(*kernel.dispose_all_calls.lock().expect("all"), 1);
}

#[tokio::test]
async fn resolver_delete_and_shutdown_fan_out_only_on_success() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let resolver = fake_resolver();
	let host = resolver_host(
		Arc::new(MemorySessionLog::default()),
		Arc::clone(&sink_events),
		text_responses(&[]),
		Arc::clone(&resolver),
	);
	let created = host
		.execute("session.create", json!({"workspace": "/ws/a"}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("id")
		.to_string();

	// Failed delete: no disposal fan-out.
	host
		.execute("session.delete", json!({"session_id": "s-nope"}))
		.await
		.expect_err("missing delete");
	assert!(
		resolver
			.disposed_sessions
			.lock()
			.expect("disposed")
			.is_empty()
	);
	assert_eq!(session_status(&host, &session_id).await["active"], true);

	host
		.execute("session.delete", json!({"session_id": session_id}))
		.await
		.expect("delete");
	assert_eq!(resolver.disposed_sessions.lock().expect("disposed").clone(), vec![
		session_id.clone()
	]);
	host.shutdown().await;
	assert_eq!(*resolver.dispose_all_calls.lock().expect("all"), 1);
}

struct ConflictDeleteStore {
	inner: Arc<MemorySessionLog>,
}

#[async_trait::async_trait]
impl SessionLog for ConflictDeleteStore {
	async fn list(&self) -> Result<Vec<SessionSummary>> {
		self.inner.list().await
	}

	async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
		self.inner.create(session_id, workspace).await
	}

	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
		self.inner.open_writer(session_id).await
	}

	async fn delete(&self, _session_id: &str) -> Result<()> {
		Err(ApiError::conflict("injected delete conflict"))
	}

	async fn fork(
		&self,
		source_session_id: &str,
		new_session_id: &str,
		at_seq: Option<u64>,
	) -> Result<SessionHeader> {
		self
			.inner
			.fork(source_session_id, new_session_id, at_seq)
			.await
	}
}

#[tokio::test]
async fn conflict_failed_delete_restores_active_without_resolver_disposal() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let resolver = fake_resolver();
	let inner = Arc::new(MemorySessionLog::default());
	inner.create("s-conflict", "/ws/a").await.expect("seed");
	let host = resolver_host(
		Arc::new(ConflictDeleteStore { inner }),
		Arc::clone(&sink_events),
		text_responses(&[]),
		Arc::clone(&resolver),
	);
	host
		.execute("session.open", json!({"session_id": "s-conflict"}))
		.await
		.expect("open");
	assert_eq!(session_status(&host, "s-conflict").await["active"], true);

	let error = host
		.execute("session.delete", json!({"session_id": "s-conflict"}))
		.await
		.expect_err("injected conflict must surface");
	assert_eq!(error.code, ErrorCode::Conflict);
	// The restore reopened the actor through the resolver bundle;
	// no disposal fan-out may have fired for the failed delete.
	assert_eq!(session_status(&host, "s-conflict").await["active"], true);
	assert!(
		resolver
			.disposed_sessions
			.lock()
			.expect("disposed")
			.is_empty()
	);
	host.shutdown().await;
}

struct CorruptOnOpenStore {
	inner: Arc<MemorySessionLog>,
}

#[async_trait::async_trait]
impl SessionLog for CorruptOnOpenStore {
	async fn list(&self) -> Result<Vec<SessionSummary>> {
		self.inner.list().await
	}

	async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
		self.inner.create(session_id, workspace).await
	}

	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
		let mut opened = self.inner.open_writer(session_id).await?;
		opened.corrupt = true;
		Ok(opened)
	}

	async fn delete(&self, session_id: &str) -> Result<()> {
		self.inner.delete(session_id).await
	}

	async fn fork(
		&self,
		source_session_id: &str,
		new_session_id: &str,
		at_seq: Option<u64>,
	) -> Result<SessionHeader> {
		self
			.inner
			.fork(source_session_id, new_session_id, at_seq)
			.await
	}
}

#[tokio::test]
async fn corrupt_open_branch_never_calls_the_resolver() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let resolver = fake_resolver();
	let inner = Arc::new(MemorySessionLog::default());
	inner
		.create("s-corrupt", "/ws/a")
		.await
		.expect("seed corrupt");
	let host = resolver_host(
		Arc::new(CorruptOnOpenStore { inner }),
		Arc::clone(&sink_events),
		text_responses(&[]),
		Arc::clone(&resolver),
	);
	let opened = host
		.execute("session.open", json!({"session_id": "s-corrupt"}))
		.await
		.expect("corrupt open is read-only success");
	assert_eq!(opened["session"]["corrupt"], true);
	assert!(
		resolver.resolve_calls.lock().expect("calls").is_empty(),
		"corrupt branch must return before any resolver call"
	);
	assert_eq!(session_status(&host, "s-corrupt").await["active"], false);
	host.shutdown().await;
}
