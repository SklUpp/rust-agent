use super::*;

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

pub(super) fn rewind_test_actor(
	session_id: &str,
	events: Arc<Mutex<Vec<JournalEvent>>>,
) -> SessionActor {
	SessionActor::new(
		session_id.to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events, seq: 0 }),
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
	)
}

#[tokio::test]
async fn rewind_clears_staging_store_and_hashline_registers() {
	let events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = rewind_test_actor("s-rewind-staging", Arc::clone(&events));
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
		.apply_rewind(1, RewindMode::Both)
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
async fn rewind_chat_only_truncates_journal_without_restoring_files_or_bumping_epoch() {
	let events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = rewind_test_actor("s-rewind-chat", Arc::clone(&events));
	for (turn_id, text, prompt_id) in [("t1", "first", "p1"), ("t2", "second", "p2")] {
		actor
			.append_event(EventKind::UserMessage {
				turn_id: turn_id.to_string(),
				data:    UserMessageData {
					text:        text.to_string(),
					prompt_id:   Some(prompt_id.to_string()),
					attachments: Vec::new(),
				},
			})
			.await
			.expect("append user event");
	}
	let git = Arc::new(RecordingGit::new());
	actor.git = git.clone();
	actor
		.snapshots
		.record("a.txt", "foo", None)
		.expect("snapshot recorded");
	actor
		.staging_store
		.stage("label".to_string(), vec![crate::tools::ByteEdit {
			path:         "a.txt".to_string(),
			base_hash:    crate::ports::stable_text_hash("foo"),
			before:       "foo".to_string(),
			after:        "bar".to_string(),
			replacements: 1,
		}]);
	let epoch_before = actor.mutation_epoch();
	let text = actor
		.apply_rewind(2, RewindMode::ChatOnly)
		.await
		.expect("chat_only rewind");
	assert_eq!(text, "second");
	let stored = events.lock().expect("events");
	assert_eq!(stored.len(), 1, "chat_only truncates before the target seq");
	assert!(matches!(&stored[0].kind, EventKind::UserMessage { data, .. } if data.text == "first"));
	drop(stored);
	assert!(git.restored.lock().expect("restored").is_empty(), "chat_only must not restore files");
	assert_eq!(
		actor.mutation_epoch(),
		epoch_before,
		"chat_only mutates no files, so the mutation epoch stays put"
	);
	assert!(actor.snapshots.head("a.txt").is_some(), "chat_only leaves file caches untouched");
	assert!(
		actor.staging_store.is_empty(),
		"chat_only clears conversational staging from the discarded tail"
	);
}

#[tokio::test]
async fn rewind_files_only_restores_files_bumps_epoch_and_keeps_journal() {
	let events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = rewind_test_actor("s-rewind-files", Arc::clone(&events));
	for (turn_id, text, prompt_id) in [("t1", "first", "p1"), ("t2", "second", "p2")] {
		actor
			.append_event(EventKind::UserMessage {
				turn_id: turn_id.to_string(),
				data:    UserMessageData {
					text:        text.to_string(),
					prompt_id:   Some(prompt_id.to_string()),
					attachments: Vec::new(),
				},
			})
			.await
			.expect("append user event");
	}
	let git = Arc::new(RecordingGit::new());
	actor.git = git.clone();
	actor
		.snapshots
		.record("a.txt", "foo", None)
		.expect("snapshot recorded");
	assert!(
		actor.apply_rewind(99, RewindMode::FilesOnly).await.is_err(),
		"files_only still validates the rewind target"
	);
	assert!(git.restored.lock().expect("restored").is_empty());
	let epoch_before = actor.mutation_epoch();
	let text = actor
		.apply_rewind(2, RewindMode::FilesOnly)
		.await
		.expect("files_only rewind");
	assert_eq!(text, "", "files_only leaves chat text unrewound");
	let stored = events.lock().expect("events");
	assert_eq!(stored.len(), 2, "files_only must not truncate the journal");
	assert_eq!(stored[0].seq, 1);
	assert_eq!(stored[1].seq, 2);
	drop(stored);
	assert_eq!(
		*git.restored.lock().expect("restored"),
		vec![("s-rewind-files".to_string(), 2)],
		"files_only restores the checkpoint for the target seq"
	);
	assert_eq!(
		actor.mutation_epoch(),
		epoch_before.wrapping_add(1),
		"files_only bumps the mutation epoch because files changed"
	);
	assert!(actor.snapshots.head("a.txt").is_none(), "file caches clear on file restore");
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
		.apply_rewind(1, RewindMode::Both)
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
