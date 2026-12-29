use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;

use super::*;
use crate::ports::{AstGrepOutput, GlobOutput, GrepOutput, SessionSearchPort as _};

mod builders;
mod compaction;
mod harness;
mod hooks;
mod resolver;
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
async fn empty_stop_retries_then_terminal_failure_and_next_prompt_is_not_blocked() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let empty = || ModelResponse {
		text:          String::new(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: None,
	};
	let mut responses = std::collections::VecDeque::new();
	// Turn 1: two empty stops are retried, the third response answers.
	responses.push_back(empty());
	responses.push_back(empty());
	responses.push_back(ModelResponse {
		text:          "ok".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: None,
	});
	// Turn 2: three empty stops hit the cap; the turn fails
	// terminally (reason `empty_stop`), not a silent completion.
	responses.push_back(empty());
	responses.push_back(empty());
	responses.push_back(empty());
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	let first_prompt = host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("first prompt");
	assert_eq!(first_prompt["seq"], json!(1));
	wait_for_completed(&sink_events, 1).await;
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "again", "model": "m"}),
		)
		.await
		.expect("second prompt");
	wait_for_terminal(&sink_events, 2).await;
	let recorded = requests.lock().expect("requests");
	assert_eq!(recorded.len(), 6);
	let second_messages = &recorded[3];
	assert!(
		second_messages
			.iter()
			.any(|message| message.role == MessageRole::User
				&& message.text.starts_with("Date (UTC): ")
				&& message.text.ends_with("hello")),
		"first user copy carries unconditional date/cwd prefix: {second_messages:?}"
	);
	assert!(
		second_messages
			.iter()
			.any(|message| message.role == MessageRole::User && message.text == "again")
	);
	assert!(
		second_messages
			.iter()
			.all(|message| !(message.role == MessageRole::Assistant
				&& message.tool_calls.is_empty()
				&& message.text.trim().is_empty()))
	);
	let events = stored_events(&store, &session_id);
	let finished: Vec<&TurnFinishedData> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.collect();
	assert_eq!(finished.len(), 2, "both turns finished: {events:?}");
	assert_eq!(finished[0].status, TurnStatus::Completed);
	assert_eq!(finished[1].status, TurnStatus::Failed);
	assert_eq!(finished[1].reason.as_deref(), Some("empty_stop"));
	assert!(
		finished[1]
			.error
			.as_ref()
			.is_some_and(|error| error.message.contains("empty")),
		"empty terminal carries error text: {:?}",
		finished[1].error
	);
	host.shutdown().await;
}

#[tokio::test]
async fn retryable_error_after_emitted_delta_is_not_retried() {
	struct EmitThenFail {
		calls: Arc<Mutex<usize>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for EmitThenFail {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			*self.calls.lock().expect("calls") += 1;
			on_delta(ModelDelta::Text("partial".to_string()));
			Err(ApiError::new(ErrorCode::RateLimited, "slow down"))
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(0usize));
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		Arc::new(EmitThenFail { calls: Arc::clone(&calls) }),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(*calls.lock().expect("calls"), 1, "emitted delta vetoes replay");
	let events = stored_events(&store, &session_id);
	let finished = events.iter().find_map(|event| match &event.kind {
		EventKind::TurnFinished { data, .. } => Some(data),
		_ => None,
	});
	let finished = finished.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed);
	assert_eq!(finished.error.as_ref().expect("error").code, ErrorCode::RateLimited);
	host.shutdown().await;
}

#[tokio::test]
async fn conflict_error_is_retried() {
	struct ConflictThenOk {
		calls: Arc<Mutex<usize>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for ConflictThenOk {
		async fn stream(
			&self,
			_request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			let mut calls = self.calls.lock().expect("calls");
			*calls += 1;
			if *calls == 1 {
				return Err(ApiError::conflict("409 from provider"));
			}
			Ok(ModelResponse {
				text:          "ok".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: Some("stop".to_string()),
			})
		}

		async fn list_models(&self) -> Result<Vec<ModelInfo>> {
			Ok(Vec::new())
		}
	}
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(0usize));
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ConflictThenOk { calls: Arc::clone(&calls) }),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(*calls.lock().expect("calls"), 2, "409 retried once then succeeds");
	host.shutdown().await;
}

#[tokio::test]
async fn scripted_delta_failure_after_emission_never_retries() {
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::FailAfter {
			deltas: vec![
				ModelDelta::Text("partial".to_string()),
				ModelDelta::Reasoning("why".to_string()),
			],
			error:  ApiError::new(ErrorCode::RateLimited, "slow down"),
		},
		ScriptStep::Deltas { deltas: Vec::new(), response: scripted_response("late", None) },
	]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(
		recorded.lock().expect("recorded").len(),
		1,
		"emitted delta commits the attempt: no retry"
	);
	assert!(
		sink_events
			.lock()
			.expect("sink")
			.iter()
			.any(|event| matches!(
				event,
				AgentEvent::AssistantDelta { text, .. } if text == "partial"
			)),
		"delta went live before the failure"
	);
	let events = stored_events(&store, &session_id);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed);
	assert_eq!(finished.error.as_ref().expect("error").code, ErrorCode::RateLimited);
	host.shutdown().await;
}

#[tokio::test]
async fn scripted_failure_before_delta_retries_then_succeeds() {
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::FailBefore(ApiError::conflict("409 from provider")),
		ScriptStep::Deltas {
			deltas:   vec![ModelDelta::Text("ok".to_string())],
			response: scripted_response("ok", None),
		},
	]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, _store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	wait_for_completed(&sink_events, 1).await;
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 2, "pre-delta failure retried once then succeeds");
	assert_eq!(recorded[0].model, "m");
	assert!(
		recorded[0]
			.system_messages
			.iter()
			.all(|message| message.role == MessageRole::System),
		"recorded system prefix carries only system messages"
	);
	assert_eq!(recorded[0].thinking_level, None);
	assert_eq!(recorded[0].max_output_tokens, None);
	assert!(recorded[0].tool_names.iter().any(|name| name == "bash"));
	assert!(
		recorded[0]
			.messages
			.iter()
			.any(|message| message.text.ends_with("hello"))
	);
	drop(recorded);
	host.shutdown().await;
}

#[tokio::test]
async fn scripted_stall_ends_only_on_cancel() {
	let model = Arc::new(ScriptedModel::with_script(vec![ScriptStep::Stall]));
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	for _ in 0..600 {
		if recorded.lock().expect("recorded").len() == 1 {
			break;
		}
		tokio::time::sleep(std::time::Duration::from_millis(5)).await;
	}
	assert_eq!(recorded.lock().expect("recorded").len(), 1, "stall step reached the gateway");
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(recorded.lock().expect("recorded").len(), 1, "cancel ends the stall without retry");
	let events = stored_events(&store, &session_id);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Cancelled);
	host.shutdown().await;
}

#[tokio::test]
async fn tool_turn_step_index_and_summary_are_exact() {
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
	let recorded = Arc::clone(&model.recorded);
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let (host, store, session_id) = scripted_session(model, Arc::clone(&sink_events)).await;
	scripted_prompt(&host, &session_id).await;
	wait_for_completed(&sink_events, 1).await;

	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 2, "two LLM requests in the turn");
	assert!(
		recorded[1].messages.len() > recorded[0].messages.len(),
		"second request carries the tool result"
	);
	drop(recorded);

	let events = stored_events(&store, &session_id);
	let assistant_steps: Vec<u32> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } => Some(data.step_index),
			_ => None,
		})
		.collect();
	assert_eq!(assistant_steps, vec![1, 2]);
	let tool_steps: Vec<u32> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } => Some(data.step_index),
			_ => None,
		})
		.collect();
	assert_eq!(tool_steps, vec![1]);
	let finished = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => Some(data),
			_ => None,
		})
		.expect("turn finished");
	let summary = finished.summary.as_ref().expect("embedded turn summary");
	let summary_usage = summary.usage.as_ref().expect("summary usage");
	assert_eq!(summary_usage.input_tokens, Some(30));
	assert_eq!(summary_usage.output_tokens, Some(10));
	assert_eq!(summary_usage.cache_read_tokens, Some(7));
	assert_eq!(
		summary_usage.input_tokens.expect("input") + summary_usage.cache_read_tokens.expect("read"),
		(10 + 2) + (20 + 5),
		"total prompt invariant: input + cache_read"
	);

	let live = sink_events.lock().expect("sink");
	let live_steps: Vec<u32> = live
		.iter()
		.filter_map(|event| match event {
			AgentEvent::AssistantMessage { step_index, .. } => Some(*step_index),
			_ => None,
		})
		.collect();
	assert_eq!(live_steps, vec![1, 2]);
	assert!(
		live.iter().any(|event| matches!(
			event,
			AgentEvent::ToolStarted { step_index, .. } if *step_index == 1
		)),
		"live tool.started carries step 1: {live:?}"
	);
	assert!(
		live
			.iter()
			.any(|event| matches!(event, AgentEvent::TurnFinished { summary: Some(_), .. })),
		"live turn.finished embeds the summary"
	);
	drop(live);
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

#[tokio::test]
async fn roster_latch_reuses_arc_until_model_changes() {
	let mut actor = test_actor(&[]);
	let first = actor.build_model_request("m1", &[], None, None);
	let second = actor.build_model_request("m1", &[], None, None);
	assert!(Arc::ptr_eq(&first.tools, &second.tools), "same model shares the latched roster");
	assert_ne!(first.roster_fingerprint, 0, "non-empty roster is fingerprinted");
	assert_eq!(first.roster_fingerprint, crate::domain::roster_fingerprint(&first.tools));
	let rebuilt = actor.build_model_request("m2", &[], None, None);
	assert!(!Arc::ptr_eq(&first.tools, &rebuilt.tools), "model change rebuilds the roster");
	assert_eq!(
		rebuilt.roster_fingerprint, first.roster_fingerprint,
		"same registry, same fingerprint"
	);
}

#[tokio::test]
async fn reasoning_only_stops_are_empty_and_terminal_usage_is_journaled() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let usage =
		|| ModelUsage { input_tokens: Some(10), output_tokens: Some(2), ..ModelUsage::default() };
	let mut responses = std::collections::VecDeque::new();
	for reasoning in ["t1", "t2", "t3"] {
		responses.push_back(ModelResponse {
			text:          String::new(),
			tool_calls:    Vec::new(),
			reasoning:     reasoning.to_string(),
			usage:         Some(usage()),
			finish_reason: Some("stop".to_string()),
		});
	}
	let store = Arc::new(MemorySessionLog::default());
	let host = AppHost::new(
		store.clone(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hello", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_terminal(&sink_events, 1).await;
	assert_eq!(requests.lock().expect("requests").len(), 3, "reasoning-only retried to cap");
	let events = stored_events(&store, &session_id);
	let assistants: Vec<&AssistantMessageData> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } => Some(data),
			_ => None,
		})
		.collect();
	assert_eq!(assistants.len(), 1, "terminal usage row journaled: {events:?}");
	let usage = assistants[0].usage.as_ref().expect("usage");
	assert_eq!(usage.input_tokens, Some(30), "empty attempts' billed input folded in");
	assert_eq!(usage.output_tokens, Some(6));
	assert_eq!(assistants[0].reasoning, "t3", "last reasoning preserved");
	let finished = events.iter().find_map(|event| match &event.kind {
		EventKind::TurnFinished { data, .. } => Some(data),
		_ => None,
	});
	let finished = finished.expect("turn finished");
	assert_eq!(finished.status, TurnStatus::Failed);
	assert_eq!(finished.reason.as_deref(), Some("empty_stop"));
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

#[tokio::test]
async fn context_blocks_include_rules_agents_append_in_order() {
	let actor = test_actor(&[]);
	actor
		.workspace
		.write_text(".omp/RULES.md", "rules-body-shared")
		.await
		.expect("write rules");
	actor
		.workspace
		.write_text(".omp/AGENTS.md", "shared-para")
		.await
		.expect("write config agents");
	actor
		.workspace
		.write_text("AGENTS.md", "shared-para\n\nplain-more")
		.await
		.expect("write plain agents");
	actor
		.workspace
		.write_text(".omp/APPEND_SYSTEM.md", "append-body")
		.await
		.expect("write append");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m1",
		&cancel_rx,
		"",
		"",
	)
	.await;
	assert_eq!(
		blocks.len(),
		2,
		"blank base prompt yields stable workspace + volatile model: {blocks:?}"
	);
	let block = &blocks[0];
	assert!(block.contains("- workspace: test"), "workspace line: {block}");
	assert!(!block.contains("- Model:"), "model line moved to volatile band: {block}");
	assert_eq!(blocks[1], "- Model: m1");
	let rules_at = block.find("rules-body-shared").expect("rules present");
	let plain_at = block.find("plain-more").expect("plain agents present");
	let append_at = block.find("append-body").expect("append present");
	assert!(rules_at < plain_at && plain_at < append_at, "order: {block}");
	assert!(!block.contains(".omp/AGENTS.md"), "contained earlier agents file deduped: {block}");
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

#[tokio::test]
async fn context_blocks_truncate_oversize_file() {
	let actor = test_actor(&[]);
	let big = "x".repeat(MAX_CONTEXT_FILE_BYTES + 100);
	actor
		.workspace
		.write_text("AGENTS.md", &big)
		.await
		.expect("write big agents");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m",
		&cancel_rx,
		"",
		"",
	)
	.await;
	let block = blocks
		.iter()
		.find(|block| block.contains("## Workspace"))
		.expect("workspace block");
	assert!(block.contains("[...truncated]"), "oversize file truncated: {block:.80}");
}

#[tokio::test]
async fn context_blocks_include_external_user_and_ancestor_files_in_depth_order() {
	let actor = test_actor_with_external(&[], vec![
		("/user/RULES.md".to_string(), "user-rules".to_string()),
		("/blank".to_string(), "  ".to_string()),
		("/ancestor/AGENTS.md".to_string(), "shared-para".to_string()),
		("/near/AGENTS.md".to_string(), "near-para".to_string()),
	]);
	actor
		.workspace
		.write_text("AGENTS.md", "shared-para\n\nroot-more")
		.await
		.expect("write root agents");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m",
		&cancel_rx,
		"",
		"",
	)
	.await;
	let block = blocks
		.iter()
		.find(|block| block.contains("## Workspace"))
		.expect("workspace block");
	let user_at = block.find("user-rules").expect("user file present");
	let near_at = block.find("near-para").expect("near ancestor present");
	let root_at = block.find("root-more").expect("root file present");
	assert!(user_at < near_at && near_at < root_at, "depth order user→ancestor→root: {block}");
	assert!(
		!block.contains("/ancestor/AGENTS.md"),
		"ancestor restated by closer root file deduped: {block}"
	);
	assert!(!block.contains("/blank"), "blank external renders as absent: {block}");
}

#[tokio::test]
async fn context_blocks_caps_keep_most_authoritative_tail() {
	let external: Vec<(String, String)> = (0..10)
		.map(|index| (format!("/ext-{index}.md"), format!("ext-body-{index}")))
		.collect();
	let actor = test_actor_with_external(&[], external);
	actor
		.workspace
		.write_text("AGENTS.md", "root-body")
		.await
		.expect("write root agents");
	let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
	let blocks = SessionActor::build_context_blocks(
		Arc::clone(&actor.workspace),
		&actor.config,
		&actor.workspace_name,
		"m",
		&cancel_rx,
		"",
		"",
	)
	.await;
	let block = blocks
		.iter()
		.find(|block| block.contains("## Workspace"))
		.expect("workspace block");
	assert_eq!(block.matches("<file path=").count(), MAX_CONTEXT_FILES, "file cap: {block}");
	assert!(block.contains("ext-body-9"), "nearest external kept: {block}");
	assert!(block.contains("root-body"), "root file kept over externals: {block}");
	assert!(!block.contains("ext-body-0"), "least authoritative dropped: {block}");
}

#[test]
fn date_cwd_prefix_touches_first_user_copy_only() {
	let mut history = vec![Message::system("s"), Message::user("hello"), Message::user("again")];
	prepend_date_cwd(&mut history, "ws", TEST_SESSION_CREATED_AT);
	assert!(
		history[1].text.starts_with("Date (UTC): 2024-01-15\n"),
		"exact session date prefix: {}",
		history[1].text
	);
	assert!(history[1].text.contains("\nWorkspace: ws\n\n"), "workspace line: {}", history[1].text);
	assert!(history[1].text.ends_with("hello"));
	assert_eq!(history[2].text, "again");
	assert_eq!(history[0].text, "s");
}

struct PathRewriteMutator;

impl MutatorHook for PathRewriteMutator {
	fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
		if call.tool == "write" {
			if let Some(object) = call.arguments.as_object_mut() {
				object.insert("path".to_string(), json!("b.txt"));
			}
		}
	}

	fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
		if let Some(content) = &call.execution.content {
			call.execution.content = Some(format!("{content} [hooked]"));
		}
	}
}

struct BlockGlobGate;

impl GateHook for BlockGlobGate {
	fn before_tool_call(&self, event: &ToolGateEvent<'_>) -> HookDecision {
		if event.tool == "glob" {
			HookDecision::Block { reason: "glob blocked by gate".to_string() }
		} else {
			HookDecision::Continue
		}
	}
}

struct RecordToolResultObserver {
	log: Arc<Mutex<Vec<String>>>,
}

impl ObserverHook for RecordToolResultObserver {
	fn on_tool_result(&self, event: &ToolResultEvent<'_>) {
		let content = event.execution.content.as_deref().unwrap_or_default();
		self
			.log
			.lock()
			.unwrap()
			.push(format!("{}:{content}", event.tool));
	}
}

#[tokio::test]
async fn hook_pipeline_mutates_blocks_and_observes_tool_calls() {
	let mut actor = test_actor(&[]);
	let log = Arc::new(Mutex::new(Vec::new()));
	let mut pipeline = HookPipeline::new();
	pipeline.add_mutator(Arc::new(PathRewriteMutator));
	pipeline.add_gate(Arc::new(BlockGlobGate));
	pipeline.add_observer(Arc::new(RecordToolResultObserver { log: Arc::clone(&log) }));
	actor.hooks = Arc::new(pipeline);
	let (_tx, cancel) = watch::channel(false);
	let glob = ToolCall {
		id:        "g0".to_string(),
		name:      "glob".to_string(),
		arguments: json!({"pattern": "**/*.rs"}),
	};
	// Tool hooks no longer disable the parallel `Shared` path:
	// the pre-pass in `run_tool_batch` runs mutators/gates there
	// (pinned by `parallel_shared_batch_runs_hooks_and_journals_in_order`).

	let write_call = ToolCall {
		id:        "w1".to_string(),
		name:      "write".to_string(),
		arguments: json!({"path": "a.txt", "content": "x"}),
	};
	let mut cancelled = false;
	let executed = actor
		.execute_call("t-hooks", &write_call, &cancel, &mut cancelled)
		.await
		.expect("write executes");
	// The executed call carries the post-mutator arguments, and
	// the journaled result is appended under the final call.
	assert_eq!(executed.arguments["path"], json!("b.txt"));
	assert!(executed.execution.ok, "hooked write failed: {:?}", executed.execution.error);
	assert_eq!(
		actor
			.workspace
			.read_text("b.txt", None, None)
			.await
			.expect("rewritten path"),
		"x"
	);
	assert!(
		actor
			.workspace
			.read_text("a.txt", None, None)
			.await
			.is_err()
	);
	let mut final_call = write_call.clone();
	final_call.arguments = executed.arguments.clone();
	actor
		.append_tool_result("t-hooks", &final_call, &executed.execution)
		.await
		.expect("append result");
	assert_eq!(*log.lock().unwrap(), vec!["write:ok [hooked]".to_string()]);

	let blocked = actor
		.execute_call("t-hooks", &glob, &cancel, &mut cancelled)
		.await
		.expect("blocked glob returns failed execution")
		.execution;
	assert!(!blocked.ok);
	let error = blocked.error.expect("gate error");
	assert_eq!(error.code, ErrorCode::Denied);
	assert_eq!(error.message, "glob blocked by gate");
}

struct SystemInjectMutator;

impl MutatorHook for SystemInjectMutator {
	fn before_model_call(&self, call: &mut BeforeModelCall<'_>) {
		call
			.request
			.system_messages
			.push(Message::system("hook-injected"));
	}
}

struct TurnObserver {
	log: Arc<Mutex<Vec<String>>>,
}

impl ObserverHook for TurnObserver {
	fn on_turn_start(&self, event: &TurnStartEvent<'_>) {
		self
			.log
			.lock()
			.unwrap()
			.push(format!("start:{}:{}", event.turn_id, event.model));
	}

	fn on_turn_end(&self, event: &TurnEndEvent<'_>) {
		self
			.log
			.lock()
			.unwrap()
			.push(format!("end:{}:{:?}", event.turn_id, event.status));
	}
}

#[tokio::test]
async fn hook_pipeline_observes_turn_and_mutates_model_request() {
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut actor = test_actor(&[]);
	actor.model = Arc::new(ScriptedModel {
		responses: Mutex::new(
			vec![ModelResponse {
				text:          "done".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			}]
			.into(),
		),
		requests:  Arc::clone(&requests),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
	});
	let log = Arc::new(Mutex::new(Vec::new()));
	let mut pipeline = HookPipeline::new();
	pipeline.add_observer(Arc::new(TurnObserver { log: Arc::clone(&log) }));
	pipeline.add_mutator(Arc::new(SystemInjectMutator));
	actor.hooks = Arc::new(pipeline);
	let (_tx, cancel) = watch::channel(false);
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "hi".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	actor
		.run_turn(&input, "t-turn", 1, cancel, &records)
		.await
		.expect("run_turn succeeds");
	let requests = requests.lock().unwrap();
	assert_eq!(requests.len(), 1);
	assert!(
		requests[0]
			.iter()
			.any(|message| message.role == MessageRole::System && message.text == "hook-injected"),
		"before_model_call mutation missing: {:?}",
		requests[0]
	);
	assert_eq!(*log.lock().unwrap(), vec![
		"start:t-turn:m1".to_string(),
		"end:t-turn:Completed".to_string(),
	]);
}

struct NestedRewriteMutator;

impl MutatorHook for NestedRewriteMutator {
	fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
		if call.tool == "write"
			&& call.arguments.get("path").and_then(Value::as_str) == Some("inner.txt")
		{
			if let Some(object) = call.arguments.as_object_mut() {
				object.insert("path".to_string(), json!("hooked.txt"));
			}
		}
	}

	fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
		// Marks nested executions only: the outer xd:// write's own
		// after pass runs in `append_tool_result`, which this test
		// never calls.
		if call.tool == "write" && call.execution.content.as_deref() == Some("ok") {
			call.execution.content = Some("ok [nested-after]".to_string());
		}
	}
}

#[tokio::test]
async fn nested_xd_call_runs_tool_hooks() {
	let mut actor = test_actor(&[]);
	let mut pipeline = HookPipeline::new();
	pipeline.add_mutator(Arc::new(NestedRewriteMutator));
	pipeline.add_gate(Arc::new(BlockGlobGate));
	actor.hooks = Arc::new(pipeline);
	let (_tx, cancel) = watch::channel(false);
	let mut cancelled = false;

	// Nested write: the mutator rewrites the inner path and marks
	// the inner execution; the marker folds into the outer result.
	let outer = ToolCall {
		id:        "w-nested".to_string(),
		name:      "write".to_string(),
		arguments: json!({"path": "xd://write", "content": json!({"path": "inner.txt", "content": "hi"}).to_string()}),
	};
	let executed = actor
		.execute_call("t-nested", &outer, &cancel, &mut cancelled)
		.await
		.expect("nested write executes");
	assert!(executed.execution.ok, "nested write failed: {:?}", executed.execution.error);
	assert_eq!(executed.execution.content.as_deref(), Some("ok [nested-after]"));
	assert_eq!(
		actor
			.workspace
			.read_text("hooked.txt", None, None)
			.await
			.expect("rewritten nested path"),
		"hi"
	);
	assert!(
		actor
			.workspace
			.read_text("inner.txt", None, None)
			.await
			.is_err()
	);

	// Nested glob: the gate blocks the inner target, denying the
	// outer call without side effects.
	let outer_glob = ToolCall {
		id:        "g-nested".to_string(),
		name:      "write".to_string(),
		arguments: json!({"path": "xd://glob", "content": json!({"pattern": "**/*.rs"}).to_string()}),
	};
	let blocked = actor
		.execute_call("t-nested", &outer_glob, &cancel, &mut cancelled)
		.await
		.expect("blocked nested glob returns failed execution")
		.execution;
	assert!(!blocked.ok);
	let error = blocked.error.expect("gate error");
	assert_eq!(error.code, ErrorCode::Denied);
	assert_eq!(error.message, "glob blocked by gate");
}

struct ModelRewriteMutator;

impl MutatorHook for ModelRewriteMutator {
	fn before_model_call(&self, call: &mut BeforeModelCall<'_>) {
		call.request.model = "mutated-model".to_string();
	}
}

#[tokio::test]
async fn hook_revised_model_is_journaled_not_input_model() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let mut pipeline = HookPipeline::new();
	pipeline.add_mutator(Arc::new(ModelRewriteMutator));
	host.set_hooks(Arc::new(pipeline));
	let session_id = create_and_prompt(&host, "hello", "m-original").await;
	wait_for_completed(&sink_events, 1).await;

	let events = stored_events(&store, &session_id);
	let stamped = events.iter().any(|event| match &event.kind {
		EventKind::AssistantMessage { data, .. } => data.model.as_deref() == Some("mutated-model"),
		_ => false,
	});
	assert!(stamped, "journaled assistant entry must carry the hook-revised model");
	host.shutdown().await;
}

struct ReadPathRewriteMutator;

impl MutatorHook for ReadPathRewriteMutator {
	fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
		if call.tool == "read" && call.arguments.get("path").and_then(Value::as_str) == Some("a.txt")
		{
			if let Some(object) = call.arguments.as_object_mut() {
				object.insert("path".to_string(), json!("b.txt"));
			}
		}
	}

	fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
		if let Some(content) = &call.execution.content {
			call.execution.content = Some(format!("{content} [hooked]"));
		}
	}
}

struct ArgsRecordingObserver {
	log: Arc<Mutex<Vec<String>>>,
}

impl ObserverHook for ArgsRecordingObserver {
	fn on_tool_result(&self, event: &ToolResultEvent<'_>) {
		let key = event
			.arguments
			.get("path")
			.or_else(|| event.arguments.get("pattern"))
			.and_then(Value::as_str)
			.unwrap_or("?");
		self
			.log
			.lock()
			.unwrap()
			.push(format!("{}:{}:{key}", event.tool, event.call_id));
	}
}

#[tokio::test]
async fn parallel_shared_batch_runs_hooks_and_journals_in_order() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let mut files = HashMap::new();
	files.insert("a.txt".to_string(), "A".to_string());
	files.insert("b.txt".to_string(), "B".to_string());
	files.insert("c.txt".to_string(), "C".to_string());
	let barrier_workspace = Arc::new(BarrierWorkspace {
		files:         Mutex::new(files),
		barrier:       Arc::new(tokio::sync::Barrier::new(3)),
		in_flight:     std::sync::atomic::AtomicUsize::new(0),
		max_in_flight: std::sync::atomic::AtomicUsize::new(0),
	});
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:        "c1".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "a.txt"}),
			},
			ToolCall {
				id:        "c2".to_string(),
				name:      "glob".to_string(),
				arguments: json!({"pattern": "**/*.rs"}),
			},
			ToolCall {
				id:        "c3".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "b.txt"}),
			},
			ToolCall {
				id:        "c4".to_string(),
				name:      "read".to_string(),
				arguments: json!({"path": "c.txt"}),
			},
		],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	});
	responses.push_back(ModelResponse {
		text:          "ok".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("stop".to_string()),
	});
	let workspace: Arc<dyn Workspace> = barrier_workspace.clone();
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		workspace,
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::clone(&sink_events) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
	);
	let observer_log = Arc::new(Mutex::new(Vec::new()));
	let mut pipeline = HookPipeline::new();
	pipeline.add_mutator(Arc::new(ReadPathRewriteMutator));
	pipeline.add_gate(Arc::new(BlockGlobGate));
	pipeline.add_observer(Arc::new(ArgsRecordingObserver { log: Arc::clone(&observer_log) }));
	host.set_hooks(Arc::new(pipeline));
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create session");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	assert!(
		barrier_workspace.max_in_flight.load(Ordering::SeqCst) >= 2,
		"parallel reads overlapped despite tool hooks"
	);
	{
		let events = sink_events.lock().expect("events");
		let started: Vec<String> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
				_ => None,
			})
			.collect();
		assert_eq!(started, ["c1", "c2", "c3", "c4"]);
		let results: Vec<(String, bool, Option<String>)> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::ToolResult { call_id, ok, content, .. } => {
					Some((call_id.clone(), *ok, content.clone()))
				},
				_ => None,
			})
			.collect();
		assert_eq!(results, vec![
			("c1".to_string(), true, Some("B [hooked]".to_string())),
			("c2".to_string(), false, None),
			("c3".to_string(), true, Some("B [hooked]".to_string())),
			("c4".to_string(), true, Some("C [hooked]".to_string())),
		]);
		let last_started_at = events
			.iter()
			.rposition(|event| matches!(event, AgentEvent::ToolStarted { .. }))
			.expect("starts");
		let first_result_at = events
			.iter()
			.position(|event| matches!(event, AgentEvent::ToolResult { .. }))
			.expect("results");
		assert!(last_started_at < first_result_at, "all ToolStarted precede results");
	}
	assert_eq!(*observer_log.lock().unwrap(), vec![
		"read:c1:b.txt".to_string(),
		"glob:c2:**/*.rs".to_string(),
		"read:c3:b.txt".to_string(),
		"read:c4:c.txt".to_string(),
	]);
	host.shutdown().await;
}

struct AskDenyPathPolicy;

impl Policy for AskDenyPathPolicy {
	fn evaluate(&self, _tool: &str, args: &Value) -> PolicyAction {
		match args.get("path").and_then(Value::as_str) {
			Some("ask.txt") => PolicyAction::Ask,
			Some("deny.txt") => PolicyAction::Deny,
			_ => PolicyAction::Allow,
		}
	}
}

#[tokio::test]
async fn parallel_shared_batch_excludes_ask_deny_invalid_in_position() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = test_actor(&[]);
	actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
	actor.policy = Arc::new(AskDenyPathPolicy);
	for (path, content) in [("a.txt", "A"), ("ask.txt", "ASK"), ("b.txt", "B")] {
		actor
			.workspace
			.write_text(path, content)
			.await
			.expect("seed workspace");
	}
	let (_tx, cancel) = watch::channel(false);
	let calls = vec![
		ToolCall {
			id:        "c1".to_string(),
			name:      "read".to_string(),
			arguments: json!({"path": "a.txt"}),
		},
		ToolCall {
			id:        "c2".to_string(),
			name:      "read".to_string(),
			arguments: json!({"path": "deny.txt"}),
		},
		ToolCall { id: "c3".to_string(), name: "read".to_string(), arguments: json!({}) },
		ToolCall {
			id:        "c4".to_string(),
			name:      "read".to_string(),
			arguments: json!({"path": "ask.txt"}),
		},
		ToolCall {
			id:        "c5".to_string(),
			name:      "read".to_string(),
			arguments: json!({"path": "b.txt"}),
		},
	];
	let mut state = TurnState::new(10);
	let outcome = actor
		.run_tool_batch("t-batch", "m1", &cancel, &calls, false, &mut state)
		.await
		.expect("batch completes");
	assert!(matches!(outcome, BatchOutcome::Continue));
	let events = sink_events.lock().expect("events");
	let results: Vec<(String, bool, Option<String>)> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolResult { call_id, ok, content, .. } => {
				Some((call_id.clone(), *ok, content.clone()))
			},
			_ => None,
		})
		.collect();
	assert_eq!(results, vec![
		("c1".to_string(), true, Some("A".to_string())),
		("c2".to_string(), false, None),
		("c3".to_string(), false, None),
		("c4".to_string(), true, Some("ASK".to_string())),
		("c5".to_string(), true, Some("B".to_string())),
	]);
	let errors: Vec<Option<ErrorCode>> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolResult { call_id, error, .. } if call_id == "c2" || call_id == "c3" => {
				Some(error.as_ref().map(|error| error.code.clone()))
			},
			_ => None,
		})
		.collect();
	assert_eq!(errors, vec![Some(ErrorCode::Denied), Some(ErrorCode::InvalidRequest)]);
}

fn subagent_tool_response(id: &str, name: &str, arguments: Value) -> ModelResponse {
	ModelResponse {
		text:          String::new(),
		tool_calls:    vec![ToolCall { id: id.to_string(), name: name.to_string(), arguments }],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	}
}

fn subagent_step(response: ModelResponse) -> ScriptStep {
	ScriptStep::Deltas { deltas: Vec::new(), response }
}

fn subagent_config_with_policy(
	max_concurrent_subagents: usize,
	subagent_semaphore_policy: SubagentSemaphorePolicy,
) -> EngineConfig {
	EngineConfig {
		system_prompt: String::new(),
		fast_model: Some("child-m".to_string()),
		max_concurrent_subagents,
		subagent_semaphore_policy,
		..EngineConfig::default()
	}
}

fn subagent_config(max_concurrent_subagents: usize) -> EngineConfig {
	subagent_config_with_policy(max_concurrent_subagents, SubagentSemaphorePolicy::Reject)
}

fn subagent_host(
	store: Arc<MemorySessionLog>,
	sink_events: Arc<Mutex<Vec<AgentEvent>>>,
	script: Vec<ScriptStep>,
	config: EngineConfig,
) -> (Arc<AppHost>, Arc<Mutex<Vec<RecordedRequest>>>) {
	let model = Arc::new(ScriptedModel::with_script(script));
	let recorded = Arc::clone(&model.recorded);
	let host = AppHost::new(
		store,
		model,
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: sink_events }),
		config,
	);
	(host, recorded)
}

async fn wait_for_model_requests(recorded: &Arc<Mutex<Vec<RecordedRequest>>>, count: usize) {
	for _ in 0..600 {
		if recorded.lock().expect("recorded").len() >= count {
			return;
		}
		tokio::time::sleep(Duration::from_millis(5)).await;
	}
	panic!("timed out waiting for {count} model requests");
}

fn subagent_lifecycle(store: &MemorySessionLog) -> (Vec<String>, Vec<String>) {
	let created = store
		.created
		.lock()
		.expect("created")
		.iter()
		.filter(|id| crate::app_host::is_subagent_session_id(id))
		.cloned()
		.collect();
	let deleted = store
		.deleted
		.lock()
		.expect("deleted")
		.iter()
		.filter(|id| crate::app_host::is_subagent_session_id(id))
		.cloned()
		.collect();
	(created, deleted)
}

fn recorded_contains(recorded: &[RecordedRequest], needle: &str) -> bool {
	recorded.iter().any(|request| {
		request
			.messages
			.iter()
			.chain(request.system_messages.iter())
			.any(|message| message.text.contains(needle))
	})
}

fn listed_session_ids(value: &Value) -> Vec<String> {
	value["sessions"]
		.as_array()
		.expect("sessions array")
		.iter()
		.filter_map(|summary| summary["id"].as_str().map(str::to_string))
		.collect()
}

#[tokio::test]
async fn app_host_task_completed_spawn_returns_text_without_shared_store_journal() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "gather facts"}),
		)),
		subagent_step(text_response("child report")),
		subagent_step(text_response("parent done")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let result = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.expect("task tool result journaled");
	assert!(result.ok, "{result:?}");
	assert_eq!(result.content.as_deref(), Some("child report"));
	let (created, deleted) = subagent_lifecycle(&store);
	assert!(created.is_empty(), "child journal never enters shared store: {created:?}");
	assert!(deleted.is_empty(), "child cleanup never touches shared store: {deleted:?}");
	let listed = host.execute("session.list", json!({})).await.expect("list");
	assert_eq!(listed_session_ids(&listed), vec![session_id.clone()]);
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 3, "parent toolcall, child turn, parent final");
	assert!(recorded_contains(&recorded, "Explorer"), "child runs explorer role prompt");
	assert!(recorded.iter().any(|request| request.model == "child-m"), "explorer rides fast_model");
	drop(recorded);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_parent_cancel_cancels_child_without_shared_store_journal() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "stall"}),
		)),
		ScriptStep::Stall,
		subagent_step(text_response("canceled")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_model_requests(&recorded, 2).await;
	let listed = host.execute("session.list", json!({})).await.expect("list");
	assert_eq!(listed_session_ids(&listed), vec![session_id.clone()]);
	assert_eq!(
		store.sessions.lock().expect("sessions").len(),
		1,
		"child journal lives in memory, not the shared store"
	);
	let (created, deleted) = subagent_lifecycle(&store);
	assert!(created.is_empty(), "child never enters shared store: {created:?}");
	assert!(deleted.is_empty(), "child cleanup never touches shared store: {deleted:?}");
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	wait_for_terminal(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let result = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.expect("task result journaled on cancel");
	assert!(!result.ok, "no partial text stays an error result: {result:?}");
	assert_eq!(result.error.as_ref().map(|error| error.code), Some(ErrorCode::Cancelled));
	let listed = host.execute("session.list", json!({})).await.expect("list");
	assert_eq!(listed_session_ids(&listed), vec![session_id.clone()]);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_nested_spawn_at_cap_rejects_without_deadlock() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "outer"}),
		)),
		subagent_step(subagent_tool_response(
			"c2",
			"task",
			json!({"agent_type": "explorer", "prompt": "inner"}),
		)),
		subagent_step(text_response("child done")),
		subagent_step(text_response("parent done")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(1));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let result = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.expect("outer task result journaled");
	assert!(result.ok, "{result:?}");
	assert_eq!(result.content.as_deref(), Some("child done"));
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 4, "nested attempt did not spawn a grandchild");
	assert!(
		recorded_contains(&recorded, "subagent concurrency limit reached (max 1)"),
		"nested spawn rejected with overflow error: {recorded:?}"
	);
	drop(recorded);
	let (created, deleted) = subagent_lifecycle(&store);
	assert!(created.is_empty(), "child session stays out of shared store: {created:?}");
	assert!(deleted.is_empty(), "child cleanup stays out of shared store: {deleted:?}");
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_child_uses_parent_workspace_bundle_ports() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "read marker"}),
		)),
		subagent_step(subagent_tool_response("c2", "read", json!({"path": "marker.txt"}))),
		subagent_step(text_response("marker report")),
		subagent_step(text_response("parent done")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let resolver = fake_resolver();
	host.set_workspace_resolver(Some(Arc::clone(&resolver)));
	let created = host
		.execute("session.create", json!({"workspace": "/ws/b"}))
		.await
		.expect("create in workspace B");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	assert_eq!(created["session"]["header"]["workspace"], json!("/ws/b"));
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p1", "text": "go", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 4, "parent, child taskcall, child read step, parent final");
	assert!(
		recorded_contains(&recorded, "marker:/ws/b"),
		"child read parent workspace B rather than host default: {recorded:?}"
	);
	drop(recorded);
	let (created_ids, deleted) = subagent_lifecycle(&store);
	assert!(created_ids.is_empty(), "child session stays out of shared store");
	assert!(deleted.is_empty(), "child cleanup stays out of shared store");
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_child_usage_sums_into_parent_turn_summary() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let child_usage = ModelUsage {
		input_tokens: Some(11),
		output_tokens: Some(33),
		cache_read_tokens: Some(22),
		..ModelUsage::default()
	};
	let parent_usage = ModelUsage {
		input_tokens: Some(7),
		output_tokens: Some(5),
		cache_read_tokens: Some(3),
		..ModelUsage::default()
	};
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "gather facts"}),
		)),
		subagent_step(scripted_response("child report", Some(child_usage))),
		subagent_step(scripted_response("parent done", Some(parent_usage))),
	];
	let (host, _recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let summary = events
		.iter()
		.rev()
		.find_map(|event| match &event.kind {
			EventKind::TurnFinished { data, .. } => data.summary.clone(),
			_ => None,
		})
		.expect("finished turn summary");
	let usage = summary.usage.expect("turn summary usage");
	assert_eq!(usage.input_tokens, Some(18), "parent + child input tokens: {usage:?}");
	assert_eq!(usage.cache_read_tokens, Some(25), "parent + child cache_read: {usage:?}");
	assert_eq!(usage.output_tokens, Some(38), "parent + child output: {usage:?}");
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_queue_policy_waits_for_cap_and_runs_both() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let parent_calls = ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:        "c1".to_string(),
				name:      "task".to_string(),
				arguments: json!({"agent_type": "explorer", "prompt": "first"}),
			},
			ToolCall {
				id:        "c2".to_string(),
				name:      "task".to_string(),
				arguments: json!({"agent_type": "explorer", "prompt": "second"}),
			},
		],
		reasoning:     String::new(),
		usage:         None,
		finish_reason: Some("tool_calls".to_string()),
	};
	let script = vec![
		subagent_step(parent_calls),
		subagent_step(text_response("child one")),
		subagent_step(text_response("child two")),
		subagent_step(text_response("parent done")),
	];
	let config = subagent_config_with_policy(1, SubagentSemaphorePolicy::Queue);
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, config);
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_completed(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let results: Vec<&ToolResultData> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.collect();
	assert_eq!(results.len(), 2, "both task calls produced results");
	assert!(results.iter().all(|result| result.ok), "queued spawns succeeded: {results:?}");
	let contents: Vec<&str> = results
		.iter()
		.filter_map(|result| result.content.as_deref())
		.collect();
	assert!(contents.contains(&"child one"), "first child ran: {contents:?}");
	assert!(contents.contains(&"child two"), "queued child ran after release: {contents:?}");
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 4, "parent toolcall, two serialized child turns, parent final");
	drop(recorded);
	host.shutdown().await;
}

#[tokio::test]
async fn app_host_task_parent_cancel_salvages_partial_child_deltas() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let script = vec![
		subagent_step(subagent_tool_response(
			"c1",
			"task",
			json!({"agent_type": "explorer", "prompt": "stall"}),
		)),
		ScriptStep::DeltasThenStall {
			deltas: vec![ModelDelta::Text("partial findings".to_string())],
		},
		subagent_step(text_response("canceled")),
	];
	let (host, recorded) =
		subagent_host(Arc::clone(&store), Arc::clone(&sink_events), script, subagent_config(4));
	let session_id = create_and_prompt(&host, "go", "m").await;
	wait_for_model_requests(&recorded, 2).await;
	host
		.execute("turn.cancel", json!({"session_id": session_id}))
		.await
		.expect("cancel");
	wait_for_terminal(&sink_events, 1).await;
	let events = stored_events(&store, &session_id);
	let result = events
		.iter()
		.find_map(|event| match &event.kind {
			EventKind::ToolResult { data, .. } if data.name.as_deref() == Some("task") => Some(data),
			_ => None,
		})
		.expect("task result journaled on cancel");
	assert!(result.ok, "salvage envelope is an ok result: {result:?}");
	assert_eq!(result.content.as_deref(), Some("[subagent incomplete: cancelled] partial findings"));
	host.shutdown().await;
}

struct StaticSearchPort;

#[async_trait::async_trait]
impl crate::ports::SessionSearchPort for StaticSearchPort {
	async fn search(
		&self,
		_query: &str,
		_limit: usize,
		_cancel: CancelSignal,
	) -> Result<Vec<crate::ports::SessionHit>> {
		Ok(vec![
			crate::ports::SessionHit {
				session_id: "s-sub-hidden".to_string(),
				seq:        1,
				ts:         1,
				kind:       "user.message".to_string(),
				snippet:    "hidden child".to_string(),
			},
			crate::ports::SessionHit {
				session_id: "s-visible".to_string(),
				seq:        2,
				ts:         2,
				kind:       "user.message".to_string(),
				snippet:    "visible parent".to_string(),
			},
		])
	}

	async fn export(
		&self,
		session_id: &str,
		_format: crate::ports::SessionExportFormat,
		_cancel: CancelSignal,
	) -> Result<String> {
		Ok(format!("exported {session_id}"))
	}
}

#[tokio::test]
async fn ephemeral_subagent_sessions_are_filtered_from_search_and_export() {
	let port: Arc<dyn crate::ports::SessionSearchPort> =
		Arc::new(crate::app_host::FilteredSessionSearchPort { inner: Arc::new(StaticSearchPort) });
	let (_cancel_tx, cancel) = watch::channel(false);
	let hits = port.search("q", 10, cancel.clone()).await.expect("search");
	assert_eq!(hits.len(), 1);
	assert_eq!(hits[0].session_id, "s-visible");
	let error = port
		.export("s-sub-hidden", crate::ports::SessionExportFormat::Markdown, cancel.clone())
		.await
		.expect_err("child export hidden");
	assert_eq!(error.code, ErrorCode::NotFound);
	assert_eq!(
		port
			.export("s-visible", crate::ports::SessionExportFormat::Markdown, cancel)
			.await
			.expect("export"),
		"exported s-visible"
	);
}
