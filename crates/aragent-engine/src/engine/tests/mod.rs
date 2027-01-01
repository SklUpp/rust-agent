use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::*;
use crate::ports::{AstGrepOutput, GlobOutput, GrepOutput};

mod builders;
mod compaction;
mod context_blocks;
mod harness;
mod hooks;
mod mcp;
mod resolver;
mod staging;
mod subagents;
mod taint;
mod tools_exec;
mod ttsr;
mod turn_host;
mod turn_loop_core;
mod validation;
mod xd_dispatch;
use builders::*;
use harness::*;

/// 2024-01-15T23:59:59Z: one second before UTC midnight, so the date
/// reminder's rollover immunity is pinned by tests.
const TEST_SESSION_CREATED_AT: u64 = 1_705_363_199_000;

struct RecordingGit {
	created:       Mutex<Vec<(String, u64)>>,
	restored:      Mutex<Vec<(String, u64)>>,
	diff_text:     Mutex<String>,
	diff_requests: Mutex<Vec<crate::ports::GitDiffRequest>>,
	fail_create:   bool,
	fail_restore:  bool,
}

impl RecordingGit {
	fn new() -> Self {
		Self {
			created:       Mutex::new(Vec::new()),
			restored:      Mutex::new(Vec::new()),
			diff_text:     Mutex::new(String::new()),
			diff_requests: Mutex::new(Vec::new()),
			fail_create:   false,
			fail_restore:  false,
		}
	}
}

#[async_trait::async_trait]
impl GitPort for RecordingGit {
	async fn repo_info(&self) -> Result<Option<crate::ports::RepoInfo>> {
		panic!("unused in checkpoint tests")
	}

	async fn status(&self) -> Result<crate::ports::RepoStatus> {
		panic!("unused in checkpoint tests")
	}

	async fn diff(&self, request: &crate::ports::GitDiffRequest) -> Result<String> {
		self
			.diff_requests
			.lock()
			.expect("diff requests")
			.push(request.clone());
		Ok(self.diff_text.lock().expect("diff text").clone())
	}

	async fn log(
		&self,
		_request: &crate::ports::GitLogRequest,
	) -> Result<Vec<crate::ports::GitCommit>> {
		panic!("unused in checkpoint tests")
	}

	async fn read_blob(&self, _rev: &str, _path: &str) -> Result<Vec<u8>> {
		panic!("unused in checkpoint tests")
	}

	async fn tracked_and_changed_files(&self) -> Result<Vec<String>> {
		panic!("unused in checkpoint tests")
	}

	async fn create_checkpoint(&self, checkpoint: &CheckpointRef) -> Result<()> {
		self
			.created
			.lock()
			.expect("created")
			.push((checkpoint.session_id.clone(), checkpoint.turn_seq));
		if self.fail_create {
			return Err(ApiError::internal("injected checkpoint failure"));
		}
		Ok(())
	}

	async fn restore_checkpoint(&self, checkpoint: &CheckpointRef) -> Result<()> {
		self
			.restored
			.lock()
			.expect("restored")
			.push((checkpoint.session_id.clone(), checkpoint.turn_seq));
		if self.fail_restore {
			return Err(ApiError::internal("injected restore failure"));
		}
		Ok(())
	}
}

#[derive(Default)]
struct RecordingArtifactStore {
	disposed: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl crate::ports::ArtifactStore for RecordingArtifactStore {
	async fn put(
		&self,
		_session_id: &str,
		_bytes: &[u8],
		_meta: &crate::ports::ArtifactMeta,
		_cancel: CancelSignal,
	) -> Result<crate::ports::ArtifactRef> {
		panic!("unused in dispose tests")
	}

	async fn resolve(&self, _session_id: &str, _id: &str) -> Result<crate::ports::ResolvedArtifact> {
		panic!("unused in dispose tests")
	}

	async fn read_ranges(
		&self,
		_session_id: &str,
		_id: &str,
		_ranges: &[crate::ports::LineRange],
		_raw: bool,
		_cancel: CancelSignal,
	) -> Result<crate::ports::ReadRangesResult> {
		panic!("unused in dispose tests")
	}

	async fn dispose_session(&self, session_id: &str) {
		self
			.disposed
			.lock()
			.expect("disposed")
			.push(session_id.to_string());
	}
}

#[tokio::test]
async fn inactive_rewind_restores_checkpoint_from_resolver_workspace_git() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let git = Arc::new(RecordingGit::new());
	let mut bundles = HashMap::new();
	let mut workspace_a = fake_bundle("/ws/a", "marker:/ws/a");
	workspace_a.git = git.clone();
	bundles.insert("/ws/a".to_string(), workspace_a);
	bundles.insert("/ws/b".to_string(), fake_bundle("/ws/b", "marker:/ws/b"));
	let resolver = Arc::new(FakeResolver {
		bundles,
		default_id: "/ws/a".to_string(),
		resolve_calls: Arc::new(Mutex::new(Vec::new())),
		disposed_sessions: Arc::new(Mutex::new(Vec::new())),
		dispose_all_calls: Arc::new(Mutex::new(0)),
	});
	let host = resolver_host(
		store,
		Arc::clone(&sink_events),
		text_responses(&["done"]),
		Arc::clone(&resolver),
	);
	let created = host
		.execute("session.create", json!({"workspace": "/ws/a"}))
		.await
		.expect("create a");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(*git.created.lock().expect("created"), vec![(session_id.clone(), 1)]);

	// Creating another workspace session closes the first actor.
	host
		.execute("session.create", json!({"workspace": "/ws/b"}))
		.await
		.expect("create b");
	let rewound = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 1}))
		.await
		.expect("inactive rewind");
	assert_eq!(rewound["text"], "hello");
	assert_eq!(*git.restored.lock().expect("restored"), vec![(session_id.clone(), 1)]);
	assert!(
		resolver
			.resolve_calls
			.lock()
			.expect("resolve calls")
			.contains(&"/ws/a".to_string()),
		"inactive rewind resolves the header workspace"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn inactive_rewind_falls_back_to_git_port_and_keeps_restore_failure_best_effort() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["done"]);
	let mut recording = RecordingGit::new();
	recording.fail_restore = true;
	let git = Arc::new(recording);
	host.set_git(Some(git.clone()));
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;

	// A second session creation closes the first actor, so rewind takes
	// the inactive path and uses the singleton git port fallback.
	host
		.execute("session.create", json!({}))
		.await
		.expect("create second");
	let rewound = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 1}))
		.await
		.expect("restore failure must not fail inactive rewind");
	assert_eq!(rewound["text"], "hello");
	assert_eq!(
		*git.restored.lock().expect("restored"),
		vec![(session_id, 1)],
		"inactive rewind restores the rewound turn's checkpoint"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn inactive_rewind_modes_touch_only_their_half() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["done"]);
	let git = Arc::new(RecordingGit::new());
	host.set_git(Some(git.clone()));
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	host
		.execute("session.create", json!({}))
		.await
		.expect("create second closes first");
	assert_eq!(stored_events(&store, &session_id).len(), 3);

	let files_only = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 1, "mode": "files_only"}))
		.await
		.expect("files_only");
	assert_eq!(files_only["text"], "");
	assert_eq!(
		stored_events(&store, &session_id).len(),
		3,
		"files_only leaves the journal untouched"
	);
	assert_eq!(
		*git.restored.lock().expect("restored"),
		vec![(session_id.clone(), 1)],
		"files_only restores files"
	);

	let chat_only = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 1, "mode": "chat_only"}))
		.await
		.expect("chat_only");
	assert_eq!(chat_only["text"], "hello");
	assert!(stored_events(&store, &session_id).is_empty(), "chat_only truncates the journal");
	assert_eq!(
		git.restored.lock().expect("restored").len(),
		1,
		"chat_only does not restore files again"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn rewind_preview_uses_checkpoint_diff_and_caps_at_64k() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(store, Arc::clone(&sink_events), &["done"]);
	let recording = RecordingGit::new();
	*recording.diff_text.lock().expect("diff text") =
		"x".repeat(crate::protocol::REWIND_PREVIEW_MAX_BYTES + 128);
	let git = Arc::new(recording);
	host.set_git(Some(git.clone()));
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("id")
		.to_string();
	// Seed a user message at seq 1 and close the session: preview
	// validates the target against the inactive journal.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	host
		.execute("session.create", json!({}))
		.await
		.expect("create second closes first");

	let preview = host
		.execute("session.rewind_preview", json!({"session_id": session_id, "seq": 1}))
		.await
		.expect("preview");
	assert_eq!(preview["session_id"], session_id.as_str());
	assert_eq!(preview["seq"], 1);
	assert_eq!(preview["truncated"], true);
	assert_eq!(
		preview["diff"].as_str().expect("diff").len(),
		crate::protocol::REWIND_PREVIEW_MAX_BYTES
	);
	let expected_ref = format!("refs/aragent/checkpoints/{session_id}/1");
	{
		let requests = git.diff_requests.lock().expect("diff requests");
		assert_eq!(requests.len(), 1);
		assert_eq!(requests[0].base.as_deref(), Some(expected_ref.as_str()));
		assert!(requests[0].head.is_none());
		assert!(!requests[0].staged);
		assert_eq!(
			requests[0].max_output_bytes,
			Some(crate::protocol::REWIND_PREVIEW_MAX_BYTES + 4),
			"preview bounds materialization at the port with a cap+4 probe"
		);
	}

	*git.diff_text.lock().expect("diff text") = "diff --git a/a b/a\n".to_string();
	let small = host
		.execute("session.rewind_preview", json!({"session_id": session_id, "seq": 1}))
		.await
		.expect("small preview");
	assert_eq!(small["truncated"], false);
	assert_eq!(small["diff"], "diff --git a/a b/a\n");
	host.shutdown().await;
}

#[tokio::test]
async fn fallback_artifact_store_disposed_on_delete_only_on_success() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(store, Arc::clone(&sink_events), &[]);
	let artifacts = Arc::new(RecordingArtifactStore::default());
	host.set_artifact_store(Some(artifacts.clone()));
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("id")
		.to_string();

	host
		.execute("session.delete", json!({"session_id": "s-nope"}))
		.await
		.expect_err("missing delete");
	assert!(artifacts.disposed.lock().expect("disposed").is_empty());

	host
		.execute("session.delete", json!({"session_id": session_id}))
		.await
		.expect("delete");
	assert_eq!(artifacts.disposed.lock().expect("disposed").clone(), vec![session_id]);
	host.shutdown().await;
}

#[tokio::test]
async fn turn_finished_summary_matches_fold_open_session() {
	let usage = |input: u64, output: u64, read: u64| {
		Some(ModelUsage {
			input_tokens: Some(input),
			output_tokens: Some(output),
			cache_read_tokens: Some(read),
			cache_write_tokens: None,
			reasoning_tokens: None,
			..ModelUsage::default()
		})
	};
	let model = Arc::new(ScriptedModel::with_script(vec![]));
	model.responses.lock().expect("responses").extend([
		ModelResponse {
			text:          String::new(),
			tool_calls:    vec![ToolCall {
				id:                "c1".to_string(),
				name:              "bash".to_string(),
				arguments:         json!({"command": "echo hi"}),
				thought_signature: None,
			}],
			reasoning:     String::new(),
			usage:         usage(10, 3, 2),
			finish_reason: Some("tool_calls".to_string()),
		},
		scripted_response("done", usage(20, 7, 5)),
	]);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	wait_for_completed(&sink_events, 1).await;

	let events = stored_events(&store, &session_id);
	let (finished_event, finished) = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some((event, data)),
			_ => None,
		})
		.expect("turn finished event");
	let live = finished.summary.as_ref().expect("embedded turn summary");
	assert_eq!(
		live.seq_end,
		Some(finished_event.seq),
		"seq_end includes the closing TurnFinished event, like the fold"
	);
	assert_eq!(
		live.finished_at,
		Some(finished_event.ts),
		"finished_at shares the TurnFinished event stamp"
	);
	let folded = crate::ports::turn_summaries(&events);
	assert_eq!(folded.len(), 1);
	assert_eq!(
		serde_json::to_value(live).expect("live summary json"),
		serde_json::to_value(&folded[0]).expect("folded summary json"),
		"live TurnFinished.summary must equal the folded turn summary"
	);
	host.shutdown().await;
}

/// Workspace double whose reads rendezvous: each `read_text` records
/// the in-flight count and waits at a barrier until `parties` reads
/// are concurrently inside, so a sequential executor times out and
/// fails the read instead of hanging the test.
struct BarrierWorkspace {
	files:         Mutex<HashMap<String, String>>,
	barrier:       Arc<tokio::sync::Barrier>,
	in_flight:     std::sync::atomic::AtomicUsize,
	max_in_flight: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl Workspace for BarrierWorkspace {
	async fn read_text(
		&self,
		path: &str,
		_offset: Option<i64>,
		_limit: Option<usize>,
	) -> Result<String> {
		// Missing files (e.g. context-file probes at turn start)
		// fail fast without rendezvousing; only seeded files wait.
		let Some(text) = self.files.lock().expect("files").get(path).cloned() else {
			return Err(ApiError::new(ErrorCode::NotFound, "file not found"));
		};
		let now_in_flight = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
		self
			.max_in_flight
			.fetch_max(now_in_flight, Ordering::SeqCst);
		let rendezvous = tokio::time::timeout(Duration::from_secs(2), self.barrier.wait()).await;
		self.in_flight.fetch_sub(1, Ordering::SeqCst);
		if rendezvous.is_err() {
			return Err(ApiError::internal("reads did not overlap"));
		}
		Ok(text)
	}

	async fn write_text(&self, path: &str, content: &str) -> Result<()> {
		self
			.files
			.lock()
			.expect("files")
			.insert(path.to_string(), content.to_string());
		Ok(())
	}

	async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
		Err(ApiError::internal("edit not used by barrier workspace"))
	}
}

struct CancellingMemory {
	cancel_tx:   Arc<Mutex<watch::Sender<bool>>>,
	cancel_next: AtomicBool,
}

#[async_trait::async_trait]
impl MemoryPort for CancellingMemory {
	async fn retain(
		&self,
		_cwd: Option<&std::path::Path>,
		_items: &[crate::ports::MemoryItem],
		_cancel: CancelSignal,
	) -> Result<usize> {
		Ok(0)
	}

	async fn recall(
		&self,
		_cwd: Option<&std::path::Path>,
		_query: &str,
		_cancel: CancelSignal,
	) -> Result<Vec<crate::ports::MemoryHit>> {
		Ok(Vec::new())
	}

	async fn reflect(
		&self,
		_cwd: Option<&std::path::Path>,
		_query: &str,
		_context: Option<&str>,
		_cancel: CancelSignal,
	) -> Result<String> {
		Ok(String::new())
	}

	async fn memory_edit(
		&self,
		_cwd: Option<&std::path::Path>,
		_op: crate::ports::MemoryEditOp,
		_id: &str,
		_content: Option<&str>,
		_importance: Option<f64>,
		_replacement_id: Option<&str>,
		_cancel: CancelSignal,
	) -> Result<String> {
		Ok(String::new())
	}

	async fn index(&self, _cwd: Option<&std::path::Path>, _cancel: CancelSignal) -> Result<String> {
		if self.cancel_next.swap(false, Ordering::SeqCst) {
			let _ = self.cancel_tx.lock().expect("cancel tx").send(true);
		}
		Ok("- [m1] remembered".to_string())
	}
}

#[tokio::test]
async fn cancelled_turn_does_not_latch_context_bands() {
	let mut actor = test_actor(&[]);
	actor.model = Arc::new(ScriptedModel {
		responses: Mutex::new(vec![text_response("done")].into()),
		requests:  Arc::new(Mutex::new(Vec::new())),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
	});
	let (first_tx, first_rx) = watch::channel(false);
	let cancel_tx = Arc::new(Mutex::new(first_tx));
	actor.memory = Arc::new(CancellingMemory {
		cancel_tx:   Arc::clone(&cancel_tx),
		cancel_next: AtomicBool::new(true),
	});
	let input = TurnPromptInput {
		prompt_id:         "p-cancel".to_string(),
		text:              "hello".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	actor
		.run_turn(&input, "t-cancel", 1, first_rx, &records)
		.await
		.expect("cancelled turn completes");
	assert!(
		actor.latched_bands.is_none(),
		"cancelled turn must not latch Frozen/Stable/Dynamic bands"
	);
	// The next turn rebuilds and latches the full band set.
	let (second_tx, second_rx) = watch::channel(false);
	*cancel_tx.lock().expect("cancel tx") = second_tx;
	actor
		.run_turn(&input, "t-next", 2, second_rx, &records)
		.await
		.expect("next turn completes");
	assert!(actor.latched_bands.is_some(), "next turn latches full bands");
	assert!(!actor.latched_context_blocks().is_empty());
}
