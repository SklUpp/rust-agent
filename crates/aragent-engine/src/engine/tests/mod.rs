use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::*;
use crate::ports::{AstGrepOutput, GlobOutput, GrepOutput};

mod builders;
mod compaction;
mod context_blocks;
mod harness;
mod hooks;
mod resolver;
mod subagents;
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

#[tokio::test]
async fn context_window_warms_up_from_gateway_without_models_list() {
	struct WindowModel;
	#[async_trait::async_trait]
	impl ModelGateway for WindowModel {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			Ok(ModelResponse {
				text:          String::new(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}

		fn known_model_windows(&self) -> HashMap<String, u64> {
			[("warmed".to_string(), 1000)].into_iter().collect()
		}
	}
	let mut actor = xd_actor(Arc::new(AllowPolicy), Arc::new(AllowApproval));
	actor.model = Arc::new(WindowModel);
	// No models.list RPC populated the shared cache; the window
	// comes solely from the gateway's warmed-up knowledge.
	assert!(actor.model_windows.read().expect("windows").is_empty());
	let usage = ModelUsage { input_tokens: Some(500), ..ModelUsage::default() };
	let context = actor
		.context_for_usage(&usage, Some("warmed"))
		.expect("context with warmed window");
	assert_eq!(context.window, Some(1000));
	assert_eq!(context.percent, Some(50));
}

#[tokio::test]
async fn ast_edit_queue_newest_first_reject_empty_and_retain_failed() {
	let initial: HashMap<String, String> =
		[("a.txt".to_string(), "foo".to_string()), ("b.txt".to_string(), "baz".to_string())]
			.into_iter()
			.collect();
	let workspace = Arc::new(MemoryWorkspace {
		files:          Mutex::new(initial.clone()),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::new(Mutex::new(Vec::new())),
	});
	let file_search = Arc::new(MemoryFileSearch { files: Mutex::new(initial) });
	let mut actor = batch_a_actor(workspace.clone(), Arc::new(MemoryShell), file_search.clone());
	let (_tx, cancel) = watch::channel(false);
	let stage = |pat: &str, out: &str, path: &str| json!({"ops": [{"pat": pat, "out": out}], "paths": [path]});
	actor
		.execute_tool_inner("ast_edit", &stage("foo", "bar", "a.txt"), &cancel, "")
		.await
		.expect("stage a");
	actor
		.execute_tool_inner("ast_edit", &stage("baz", "qux", "b.txt"), &cancel, "")
		.await
		.expect("stage b");
	assert_eq!(actor.staging_store.len(), 2);
	// Resolve applies the newest (b) first, not the oldest staged (a).
	let resolved = actor
		.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "why"}), &cancel, "")
		.await
		.expect("resolve");
	assert!(resolved.ok, "resolve ok: {resolved:?}");
	assert_eq!(workspace.files.lock().expect("files")["b.txt"], "qux");
	assert_eq!(workspace.files.lock().expect("files")["a.txt"], "foo", "older preview still staged");
	assert_eq!(actor.staging_store.len(), 1);
	let rejected = actor
		.execute_tool_inner("write", &json!({"path": "xd://reject", "content": "no"}), &cancel, "")
		.await
		.expect("reject");
	assert!(rejected.ok);
	assert_eq!(actor.staging_store.len(), 0);
	// Reject with an empty queue succeeds (legacy pending.rs).
	let rejected_empty = actor
		.execute_tool_inner("write", &json!({"path": "xd://reject", "content": ""}), &cancel, "")
		.await
		.expect("reject empty");
	assert!(rejected_empty.ok, "reject-empty succeeds: {rejected_empty:?}");
	assert!(
		rejected_empty
			.content
			.expect("content")
			.contains("Nothing to reject")
	);
	// A failed file stays pending (only the failed remainder).
	{
		let mut ws_files = workspace.files.lock().expect("files");
		ws_files.insert("a.txt".to_string(), "foo".to_string());
		ws_files.insert("b.txt".to_string(), "foo".to_string());
	}
	{
		let mut fs_files = file_search.files.lock().expect("files");
		fs_files.insert("a.txt".to_string(), "foo".to_string());
		fs_files.insert("b.txt".to_string(), "foo".to_string());
	}
	workspace
		.write_failures
		.lock()
		.expect("failures")
		.insert("b.txt".to_string());
	actor
		.execute_tool_inner(
			"ast_edit",
			&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt", "b.txt"]}),
			&cancel,
			"",
		)
		.await
		.expect("stage both");
	let partial = actor
		.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "why"}), &cancel, "")
		.await
		.expect("partial resolve");
	assert!(!partial.ok, "partial apply fails: {partial:?}");
	assert_eq!(workspace.files.lock().expect("files")["a.txt"], "bar");
	assert_eq!(workspace.files.lock().expect("files")["b.txt"], "foo");
	assert_eq!(actor.staging_store.len(), 1, "failed preview retained");
	assert_eq!(actor.staging_store.snapshot()[0].files.len(), 1, "only failed file retained");
	assert_eq!(actor.staging_store.snapshot()[0].files[0].path, "b.txt");
	workspace.write_failures.lock().expect("failures").clear();
	let retried = actor
		.execute_tool_inner(
			"write",
			&json!({"path": "xd://resolve", "content": "again"}),
			&cancel,
			"",
		)
		.await
		.expect("retry resolve");
	assert!(retried.ok, "retry ok: {retried:?}");
	assert_eq!(workspace.files.lock().expect("files")["b.txt"], "bar");
	assert!(actor.staging_store.is_empty());
}

#[tokio::test]
async fn staging_store_cap_four_evicts_oldest_and_generation_grows() {
	let initial: HashMap<String, String> = [("a.txt".to_string(), "foo".to_string())]
		.into_iter()
		.collect();
	let workspace = Arc::new(MemoryWorkspace {
		files:          Mutex::new(initial.clone()),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::new(Mutex::new(Vec::new())),
	});
	let file_search = Arc::new(MemoryFileSearch { files: Mutex::new(initial) });
	let mut actor = batch_a_actor(workspace.clone(), Arc::new(MemoryShell), file_search);
	let (_tx, cancel) = watch::channel(false);
	assert_eq!(actor.staging_store.generation(), 0, "fresh actor store starts at 0");
	for _ in 0..5 {
		actor
			.execute_tool_inner(
				"ast_edit",
				&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt"]}),
				&cancel,
				"",
			)
			.await
			.expect("stage preview");
	}
	assert_eq!(actor.staging_store.len(), 4, "cap 4 after five stages");
	assert_eq!(actor.staging_store.generation(), 5, "each stage bumps generation");
	let generations: Vec<u64> = actor
		.staging_store
		.snapshot()
		.iter()
		.map(|batch| batch.generation)
		.collect();
	assert_eq!(generations, [2, 3, 4, 5], "oldest (generation 1) evicted");
	// Reject pops the newest and bumps; resolve applies the next
	// newest (still fresh: staging never wrote) and bumps again.
	let rejected = actor
		.execute_tool_inner("write", &json!({"path": "xd://reject", "content": "no"}), &cancel, "")
		.await
		.expect("reject newest");
	assert!(rejected.ok, "reject ok: {rejected:?}");
	assert_eq!(actor.staging_store.generation(), 6, "reject pop bumps generation");
	assert_eq!(actor.staging_store.len(), 3);
	let resolved = actor
		.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "go"}), &cancel, "")
		.await
		.expect("resolve newest remaining");
	assert!(resolved.ok, "resolve ok: {resolved:?}");
	assert_eq!(actor.staging_store.generation(), 7, "resolve finish bumps generation");
	assert_eq!(actor.staging_store.len(), 2);
	assert_eq!(workspace.files.lock().expect("files")["a.txt"], "bar");
}

struct RecordingGit {
	created:      Mutex<Vec<(String, u64)>>,
	restored:     Mutex<Vec<(String, u64)>>,
	fail_create:  bool,
	fail_restore: bool,
}

impl RecordingGit {
	fn new() -> Self {
		Self {
			created:      Mutex::new(Vec::new()),
			restored:     Mutex::new(Vec::new()),
			fail_create:  false,
			fail_restore: false,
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

	async fn diff(&self, _request: &crate::ports::GitDiffRequest) -> Result<String> {
		panic!("unused in checkpoint tests")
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
async fn rewind_clears_staging_store_and_hashline_registers() {
	let events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = SessionActor::new(
		"s-rewind-staging".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: Arc::clone(&events), seq: 0 }),
		Vec::new(),
		HashMap::new(),
		None,
		Vec::new(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(std::collections::VecDeque::new()),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		"test".to_string(),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	);
	actor
		.writer
		.append(EventKind::UserMessage {
			turn_id: "t1".to_string(),
			data:    UserMessageData {
				text:        "hello".to_string(),
				prompt_id:   Some("p1".to_string()),
				attachments: Vec::new(),
			},
		})
		.await
		.expect("append user event");
	actor
		.staging_store
		.stage("label".to_string(), vec![crate::tools::ByteEdit {
			path:         "a.txt".to_string(),
			base_hash:    crate::ports::stable_text_hash("foo"),
			before:       "foo".to_string(),
			after:        "bar".to_string(),
			replacements: 1,
		}]);
	actor
		.hashline_registers
		.lock()
		.expect("registers")
		.insert("x".to_string(), vec!["line".to_string()]);
	actor
		.snapshots
		.record("a.txt", "foo", None)
		.expect("snapshot recorded");
	assert!(actor.snapshots.head("a.txt").is_some(), "snapshot store seeded");
	let git = Arc::new(RecordingGit::new());
	actor.git = git.clone();
	assert_eq!(actor.staging_store.len(), 1);
	let generation_before = actor.staging_store.generation();
	let text = actor
		.apply_rewind(1)
		.await
		.expect("rewind to the user message");
	assert_eq!(text, "hello");
	assert!(actor.staging_store.is_empty(), "rewind clears staged batches");
	assert!(
		actor.staging_store.generation() > generation_before,
		"rewind clear bumps generation so in-flight resolves cannot resurrect"
	);
	assert!(
		actor
			.hashline_registers
			.lock()
			.expect("registers")
			.is_empty(),
		"rewind clears hashline registers alongside staging"
	);
	assert!(actor.snapshots.head("a.txt").is_none(), "rewind clears snapshots");
	assert_eq!(
		*git.restored.lock().expect("restored"),
		vec![("s-rewind-staging".to_string(), 1)],
		"rewind invokes the checkpoint restore hook for the rewound turn"
	);
}

#[tokio::test]
async fn turn_start_creates_checkpoint_per_turn_with_user_seq() {
	let mut actor = test_actor(&[]);
	let git = Arc::new(RecordingGit::new());
	actor.git = git.clone();
	actor.model = Arc::new(ScriptedModel {
		responses: Mutex::new(vec![text_response("one"), text_response("two")].into()),
		requests:  Arc::new(Mutex::new(Vec::new())),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
	});
	let (_tx, cancel) = watch::channel(false);
	for (seq, text) in [(1_u64, "first"), (2_u64, "second")] {
		let input = TurnPromptInput {
			prompt_id:         format!("p-{seq}"),
			text:              text.to_string(),
			model:             "m1".to_string(),
			attachments:       Vec::new(),
			thinking_level:    None,
			max_output_tokens: None,
		};
		let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
		actor
			.run_turn(&input, &format!("t-{seq}"), seq, cancel.clone(), &records)
			.await
			.expect("turn succeeds");
	}
	assert_eq!(
		*git.created.lock().expect("created"),
		vec![("s-test".to_string(), 1), ("s-test".to_string(), 2)],
		"each turn creates a checkpoint keyed by that turn's user seq"
	);
}

#[tokio::test]
async fn checkpoint_failures_are_best_effort_and_restore_error_keeps_rewind_ok() {
	let mut actor = test_actor(&[]);
	let mut recording = RecordingGit::new();
	recording.fail_create = true;
	recording.fail_restore = true;
	let git = Arc::new(recording);
	actor.git = git.clone();
	actor.model = Arc::new(ScriptedModel {
		responses: Mutex::new(vec![text_response("done")].into()),
		requests:  Arc::new(Mutex::new(Vec::new())),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
	});
	actor
		.writer
		.append(EventKind::UserMessage {
			turn_id: "t1".to_string(),
			data:    UserMessageData {
				text:        "hello".to_string(),
				prompt_id:   Some("p1".to_string()),
				attachments: Vec::new(),
			},
		})
		.await
		.expect("append user event");
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "hello".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	let (_tx, cancel) = watch::channel(false);
	actor
		.run_turn(&input, "t1", 1, cancel, &records)
		.await
		.expect("checkpoint create failure must not fail the turn");
	assert_eq!(*git.created.lock().expect("created"), vec![("s-test".to_string(), 1)]);
	let text = actor
		.apply_rewind(1)
		.await
		.expect("checkpoint restore failure must not fail rewind");
	assert_eq!(text, "hello");
	assert_eq!(*git.restored.lock().expect("restored"), vec![("s-test".to_string(), 1)]);
}

#[tokio::test]
async fn app_host_fallback_git_port_checkpoints_turn_with_user_seq() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(store, Arc::clone(&sink_events), &["done"]);
	let git = Arc::new(RecordingGit::new());
	host.set_git(Some(git.clone()));
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m1"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(
		*git.created.lock().expect("created"),
		vec![(session_id, 1)],
		"prompt path checkpoints with the journaled user-message seq via the fallback git port"
	);
	host.shutdown().await;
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
				id:        "c1".to_string(),
				name:      "bash".to_string(),
				arguments: json!({"command": "echo hi"}),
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
