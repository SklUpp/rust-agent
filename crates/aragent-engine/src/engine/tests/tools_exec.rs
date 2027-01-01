use std::sync::atomic::Ordering;

use super::{builders::*, harness::*, *};

#[tokio::test]
async fn bash_cwd_passed_typed_to_shell_and_pty_async_rejected() {
	// `cwd` travels as the typed `Shell` port argument, raw as the
	// model sent it (resolution/containment is the host adapter's
	// job); the command text itself is never rewritten.
	let commands = Arc::new(Mutex::new(Vec::new()));
	let shell: Arc<dyn Shell> = Arc::new(RecordingShell { commands: Arc::clone(&commands) });
	let mut actor = batch_a_actor(
		Arc::new(MemoryWorkspace::default()),
		shell,
		Arc::new(MemoryFileSearch::default()),
	);
	let (_tx, cancel) = watch::channel(false);
	actor
		.execute_tool_inner("bash", &json!({"command": "pwd", "cwd": "sub"}), &cancel, "")
		.await
		.expect("bash cwd");
	actor
		.execute_tool_inner("bash", &json!({"command": "pwd", "cwd": "/abs/dir"}), &cancel, "")
		.await
		.expect("bash abs cwd");
	actor
		.execute_tool_inner("bash", &json!({"command": "pwd"}), &cancel, "")
		.await
		.expect("bash no cwd");
	let recorded = commands.lock().expect("commands").clone();
	// Absent `timeout` resolves to the configured shell default
	// (300s); `cwd` stays exactly as sent.
	let default_timeout = Some(std::time::Duration::from_secs(300));
	assert_eq!(recorded[0], ("pwd".to_string(), Some("sub".to_string()), default_timeout));
	assert_eq!(recorded[1], ("pwd".to_string(), Some("/abs/dir".to_string()), default_timeout));
	assert_eq!(recorded[2], ("pwd".to_string(), None, default_timeout), "absent cwd stays absent");
	for key in ["pty", "async"] {
		let err = actor
			.execute_tool_inner("bash", &json!({"command": "pwd", key: true}), &cancel, "")
			.await
			.expect_err("pty/async true rejected");
		assert!(err.message.contains(key), "{key} named: {err:?}");
	}
	assert_eq!(commands.lock().expect("commands").len(), 3, "pty/async never reach the shell");
}

#[test]
fn eval_timeout_zero_disables_deadline() {
	assert_eq!(eval_timeout_duration(&json!({"timeout": 0})).expect("zero"), Duration::ZERO);
	assert_eq!(eval_timeout_duration(&json!({"timeout": 3})).expect("3s"), Duration::from_secs(3));
	assert_eq!(eval_timeout_duration(&json!({})).expect("default"), Duration::from_secs(30));
	assert_eq!(
		eval_timeout_duration(&json!({"timeout": 99999})).expect("clamped"),
		Duration::from_secs(3600)
	);
}

#[tokio::test]
async fn web_search_aliases_map_to_limit() {
	let limits = Arc::new(Mutex::new(Vec::new()));
	let mut actor = batch_a_actor(
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
	);
	actor.web_search = Arc::new(RecordingWebSearch { limits: Arc::clone(&limits) });
	let (_tx, cancel) = watch::channel(false);
	actor
		.execute_tool_inner(
			"web_search",
			&json!({"query": "rust", "num_search_results": 3, "max_tokens": 100, "temperature": 0.5}),
			&cancel,
			"",
		)
		.await
		.expect("alias search");
	actor
		.execute_tool_inner(
			"web_search",
			&json!({"query": "rust", "limit": 5, "num_search_results": 3}),
			&cancel,
			"",
		)
		.await
		.expect("limit wins");
	assert_eq!(*limits.lock().expect("limits"), vec![3, 5]);
}

#[test]
fn todo_view_empty_items_and_session_storage_label() {
	let actor = batch_a_actor(
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
	);
	let result = actor.execute_todo(&json!({"op": "view", "items": []}));
	assert!(result.ok, "view with stray items succeeds: {result:?}");
	let details = result.details.expect("details");
	assert_eq!(details["storage"], json!("session"));
	assert_eq!(details["op"], json!("view"));
	actor.execute_todo(&json!({"op": "init", "list": [{"phase": "P", "items": ["task one"]}]}));
	let viewed = actor.execute_todo(&json!({"op": "view", "items": []}));
	assert!(viewed.ok);
	assert_eq!(viewed.details.expect("details")["storage"], json!("session"));
}

#[test]
fn validate_allows_whitespace_only_edit_old_and_grep_pattern() {
	let config = EngineConfig::default();
	assert!(
		validate_tool_arguments("edit", &json!({"path": "a.txt", "old": " ", "new": "x"}), &config)
			.is_ok(),
		"whitespace-only old allowed"
	);
	assert!(
		validate_tool_arguments("edit", &json!({"path": "a.txt", "old": "", "new": "x"}), &config)
			.is_err(),
		"truly empty old rejected"
	);
	assert!(
		validate_tool_arguments("grep", &json!({"pattern": " "}), &config).is_ok(),
		"whitespace-only pattern allowed"
	);
	assert!(
		validate_tool_arguments("grep", &json!({"pattern": ""}), &config).is_err(),
		"truly empty pattern rejected"
	);
}

#[test]
fn ask_parse_allows_uncapped_counts_and_rejects_duplicate_ids() {
	let question = |index: usize, options: usize| {
		json!({
			"id": format!("q{index}"),
			"question": "which?",
			"options": (0..options).map(|opt| json!({"label": format!("opt{opt}")})).collect::<Vec<_>>()
		})
	};
	let args = json!({"questions": (0..9).map(|index| question(index, 9)).collect::<Vec<_>>()});
	let parsed = parse_ask_questions(&args).expect("9 questions x 9 options, distinct ids");
	assert_eq!(parsed.len(), 9);
	assert_eq!(parsed[0].options.len(), 9);
	let dup_args = json!({
		"questions": [question(0, 1), question(0, 1)]
	});
	assert!(parse_ask_questions(&dup_args).is_err(), "duplicate question ids rejected");
	assert!(parse_ask_questions(&json!({"questions": []})).is_err(), "zero questions rejected");
	let no_options = json!({"questions": [{"id": "a", "question": "q?", "options": []}]});
	let parsed_free = parse_ask_questions(&no_options).expect("optionless free-text allowed");
	assert!(parsed_free[0].options.is_empty());
}

#[test]
fn todo_init_allows_empty_phase_name_but_not_empty_items() {
	let config = EngineConfig::default();
	assert!(
		validate_tool_arguments(
			"todo",
			&json!({"op": "init", "list": [{"phase": "", "items": ["task one"]}]}),
			&config
		)
		.is_ok(),
		"empty phase name allowed"
	);
	assert!(
		validate_tool_arguments(
			"todo",
			&json!({"op": "init", "list": [{"phase": "", "items": []}]}),
			&config
		)
		.is_err(),
		"empty items still rejected"
	);
	let actor = batch_a_actor(
		Arc::new(MemoryWorkspace::default()),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
	);
	let result =
		actor.execute_todo(&json!({"op": "init", "list": [{"phase": "", "items": ["task one"]}]}));
	assert!(result.ok, "init with empty phase executes: {result:?}");
	let details = result.details.expect("details");
	assert_eq!(details["phases"][0]["name"], json!(""), "empty phase name kept: {details}");
}

#[tokio::test]
async fn bash_and_eval_notices_follow_omp_text() {
	let (_tx, cancel) = watch::channel(false);
	let actor_with = |shell: CannedShell| {
		batch_a_actor(
			Arc::new(MemoryWorkspace::default()),
			Arc::new(shell),
			Arc::new(MemoryFileSearch::default()),
		)
	};
	// Bash nonzero exit with output: blank line + OMP notice.
	let mut actor =
		actor_with(CannedShell { stdout: "oops", exit_code: Some(3), timed_out: false });
	let execution = actor
		.execute_tool_inner("bash", &json!({"command": "false"}), &cancel, "")
		.await
		.expect("bash nonzero");
	assert!(!execution.ok, "nonzero bash fails: {execution:?}");
	assert_eq!(execution.content.expect("content"), "oops\n\nCommand exited with code 3");
	// Bash nonzero exit without output keeps the "(no output)" body.
	let mut actor = actor_with(CannedShell { stdout: "", exit_code: Some(3), timed_out: false });
	let execution = actor
		.execute_tool_inner("bash", &json!({"command": "false"}), &cancel, "")
		.await
		.expect("bash nonzero empty");
	assert_eq!(execution.content.expect("content"), "(no output)\n\nCommand exited with code 3");
	// Bash timeout: bracketed seconds line from the requested timeout.
	let mut actor =
		actor_with(CannedShell { stdout: "partial", exit_code: None, timed_out: true });
	let execution = actor
		.execute_tool_inner("bash", &json!({"command": "sleep 99", "timeout": 5}), &cancel, "")
		.await
		.expect("bash timeout");
	assert!(!execution.ok, "timed-out bash fails: {execution:?}");
	assert_eq!(
		execution.content.expect("content"),
		"partial\n\n[Command timed out after 5 seconds]"
	);
	// Eval nonzero exit without output: the notice stands alone.
	let mut actor = actor_with(CannedShell { stdout: "", exit_code: Some(2), timed_out: false });
	let execution = actor
		.execute_tool_inner(
			"eval",
			&json!({"language": "py", "code": "raise SystemExit(2)"}),
			&cancel,
			"",
		)
		.await
		.expect("eval nonzero");
	assert!(!execution.ok, "nonzero eval fails: {execution:?}");
	assert_eq!(execution.content.expect("content"), "Command exited with code 2");
	// Eval timeout: bracketed line with the eval timeout (default-parsed 7s).
	let mut actor =
		actor_with(CannedShell { stdout: "partial", exit_code: None, timed_out: true });
	let execution = actor
		.execute_tool_inner(
			"eval",
			&json!({"language": "py", "code": "import time; time.sleep(99)", "timeout": 7}),
			&cancel,
			"",
		)
		.await
		.expect("eval timeout");
	assert_eq!(
		execution.content.expect("content"),
		"partial\n\n[Command timed out after 7 seconds]"
	);
}

#[tokio::test]
async fn eval_removes_temp_cell_after_success_and_cancel() {
	// Success path: the temp cell under `.aragent-tmp/` is
	// host-removed and no longer in the workspace.
	let removed = Arc::new(Mutex::new(Vec::new()));
	let workspace = Arc::new(MemoryWorkspace {
		files:          Mutex::new(HashMap::new()),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::clone(&removed),
	});
	let (_tx, cancel) = watch::channel(false);
	let mut actor = batch_a_actor(
		Arc::clone(&workspace),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch::default()),
	);
	let execution = actor
		.execute_tool_inner("eval", &json!({"language": "py", "code": "print(1)"}), &cancel, "")
		.await
		.expect("eval success");
	assert!(execution.ok, "eval must succeed: {:?}", execution.error);
	{
		let removed = removed.lock().expect("removed");
		assert_eq!(removed.len(), 1, "one host removal: {removed:?}");
		assert!(removed[0].starts_with(".aragent-tmp/eval-"), "temp cell path: {}", removed[0]);
		assert!(removed[0].ends_with(".py"), "temp cell suffix: {}", removed[0]);
		assert!(
			!workspace
				.files
				.lock()
				.expect("files")
				.contains_key(&removed[0]),
			"temp cell gone after success"
		);
	}
	// Cancel path: the shell errors after flipping the cancel
	// signal; cleanup must still run host-side (no fresh-token
	// shell rm) and the error must surface as cancelled.
	let removed = Arc::new(Mutex::new(Vec::new()));
	let workspace = Arc::new(MemoryWorkspace {
		files:          Mutex::new(HashMap::new()),
		external:       Vec::new(),
		write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
		removed_files:  Arc::clone(&removed),
	});
	let (tx, cancel) = watch::channel(false);
	let mut actor = batch_a_actor(
		Arc::clone(&workspace),
		Arc::new(CancelFlipShell { flip: tx }),
		Arc::new(MemoryFileSearch::default()),
	);
	let error = actor
		.execute_tool_inner("eval", &json!({"language": "py", "code": "print(1)"}), &cancel, "")
		.await
		.expect_err("cancelled eval must fail");
	assert_eq!(error.code, ErrorCode::Cancelled, "cancel surfaces: {error:?}");
	let removed = removed.lock().expect("removed");
	assert_eq!(removed.len(), 1, "cleanup after cancel: {removed:?}");
	assert!(removed[0].starts_with(".aragent-tmp/eval-"), "temp cell path: {}", removed[0]);
	assert!(
		!workspace
			.files
			.lock()
			.expect("files")
			.contains_key(&removed[0]),
		"temp cell gone after cancel"
	);
}

#[tokio::test]
async fn ast_edit_resolve_d7_stale_batch_writes_zero_files() {
	let initial: HashMap<String, String> =
		[("a.txt".to_string(), "foo".to_string()), ("b.txt".to_string(), "foo".to_string())]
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
	actor
		.execute_tool_inner(
			"ast_edit",
			&json!({"ops": [{"pat": "foo", "out": "bar"}], "paths": ["a.txt", "b.txt"]}),
			&cancel,
			"",
		)
		.await
		.expect("stage both");
	let generation_after_stage = actor.staging_store.generation();
	// b.txt changes between preview and resolve: D7 stops the whole
	// batch — ZERO files are written (a.txt stays at its preview
	// bytes too), the batch remains pending untouched, and the
	// failure is a real Conflict.
	workspace
		.files
		.lock()
		.expect("files")
		.insert("b.txt".to_string(), "changed".to_string());
	let resolved = actor
		.execute_tool_inner("write", &json!({"path": "xd://resolve", "content": "why"}), &cancel, "")
		.await
		.expect("resolve");
	assert!(!resolved.ok, "stale batch must fail: {resolved:?}");
	assert_eq!(
		resolved.error.expect("conflict error").code,
		ErrorCode::Conflict,
		"D7 stale resolve reports Conflict"
	);
	assert_eq!(
		workspace.files.lock().expect("files")["a.txt"],
		"foo",
		"D7: fresh file NOT written when a sibling is stale"
	);
	assert_eq!(workspace.files.lock().expect("files")["b.txt"], "changed", "stale file untouched");
	assert_eq!(actor.staging_store.len(), 1, "whole batch retained");
	assert_eq!(actor.staging_store.snapshot()[0].files.len(), 2, "both files retained untouched");
	assert_eq!(
		actor.staging_store.generation(),
		generation_after_stage,
		"stale resolve does not bump/mutate the store"
	);
	let details = resolved.details.expect("resolve details");
	assert_eq!(details["action"], "apply");
	assert_eq!(details["applied"], json!([]));
	assert_eq!(details["pending"], true);
	assert_eq!(details["retained"], true);
	let content = resolved.content.expect("content");
	assert!(content.contains("changed since preview"), "stale reason named: {content}");
	assert!(content.contains("no files were written"), "zero-write outcome named: {content}");
}

#[tokio::test]
async fn consecutive_read_only_calls_run_concurrently_and_journal_in_call_order() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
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
	let workspace: Arc<dyn Workspace> = barrier_workspace.clone();
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:                "c1".to_string(),
				name:              "read".to_string(),
				arguments:         json!({"path": "a.txt"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c2".to_string(),
				name:              "read".to_string(),
				arguments:         json!({"path": "b.txt"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c3".to_string(),
				name:              "read".to_string(),
				arguments:         json!({"path": "c.txt"}),
				thought_signature: None,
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
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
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
		"consecutive reads overlapped (max in flight {})",
		barrier_workspace.max_in_flight.load(Ordering::SeqCst)
	);
	let events = sink_events.lock().expect("events");
	let started: Vec<String> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
			_ => None,
		})
		.collect();
	let results: Vec<(String, bool, Option<String>)> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolResult { call_id, ok, content, .. } => {
				Some((call_id.clone(), *ok, content.clone()))
			},
			_ => None,
		})
		.collect();
	assert_eq!(started, ["c1", "c2", "c3"]);
	assert_eq!(results, vec![
		("c1".to_string(), true, Some("A".to_string())),
		("c2".to_string(), true, Some("B".to_string())),
		("c3".to_string(), true, Some("C".to_string())),
	]);
	let last_started_at = events
		.iter()
		.rposition(|event| matches!(event, AgentEvent::ToolStarted { .. }))
		.expect("tool started events");
	let first_result_at = events
		.iter()
		.position(|event| matches!(event, AgentEvent::ToolResult { .. }))
		.expect("tool result events");
	assert!(last_started_at < first_result_at, "all ToolStarted events precede execution results");
	drop(events);
	host.shutdown().await;
}

#[tokio::test]
async fn mixed_batch_keeps_order_and_mutating_tools_stay_sequential() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let workspace: Arc<dyn Workspace> = Arc::new(MemoryWorkspace::default());
	workspace
		.write_text("a.txt", "old")
		.await
		.expect("seed file");
	let mut responses = std::collections::VecDeque::new();
	responses.push_back(ModelResponse {
		text:          String::new(),
		tool_calls:    vec![
			ToolCall {
				id:                "c1".to_string(),
				name:              "read".to_string(),
				arguments:         json!({"path": "a.txt"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c2".to_string(),
				name:              "write".to_string(),
				arguments:         json!({"path": "a.txt", "content": "new"}),
				thought_signature: None,
			},
			ToolCall {
				id:                "c3".to_string(),
				name:              "read".to_string(),
				arguments:         json!({"path": "a.txt"}),
				thought_signature: None,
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
	let host = AppHost::new(
		Arc::new(MemorySessionLog::default()),
		Arc::new(ScriptedModel {
			responses: Mutex::new(responses),
			requests:  Arc::clone(&requests),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::clone(&workspace),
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
			json!({"session_id": session_id, "prompt_id": "p1", "text": "hi", "model": "m"}),
		)
		.await
		.expect("prompt");
	wait_for_completed(&sink_events, 1).await;
	let events = sink_events.lock().expect("events");
	let started: Vec<String> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolStarted { call_id, .. } => Some(call_id.clone()),
			_ => None,
		})
		.collect();
	let results: Vec<(String, bool, Option<String>)> = events
		.iter()
		.filter_map(|event| match event {
			AgentEvent::ToolResult { call_id, ok, content, .. } => {
				Some((call_id.clone(), *ok, content.clone()))
			},
			_ => None,
		})
		.collect();
	assert_eq!(started, ["c1", "c2", "c3"]);
	// The write in the middle is sequential: the first read sees the
	// old content, the trailing read sees the new content.
	assert_eq!(results, vec![
		("c1".to_string(), true, Some("old".to_string())),
		("c2".to_string(), true, Some("ok".to_string())),
		("c3".to_string(), true, Some("new".to_string())),
	]);
	drop(events);
	host.shutdown().await;
}

#[test]
fn project_journal_event_passes_ts_reasoning_and_usage() {
	use crate::domain::ModelUsage;

	let usage = ModelUsage {
		input_tokens: Some(10),
		output_tokens: Some(5),
		cache_read_tokens: Some(2),
		cache_write_tokens: None,
		reasoning_tokens: None,
		..Default::default()
	};
	let event = JournalEvent {
		seq:      2,
		event_id: "ev-2".to_string(),
		ts:       1234,
		kind:     EventKind::AssistantMessage {
			turn_id: "t-1".to_string(),
			data:    AssistantMessageData {
				text:       "answer".to_string(),
				tool_calls: Vec::new(),
				reasoning:  "thinking".to_string(),
				usage:      Some(usage.clone()),
				model:      Some("m-1".to_string()),
				synthetic:  false,
				step_index: 0,
			},
		},
	};
	match project_journal_event("s-1", &event, None) {
		Some(AgentEvent::AssistantMessage {
			session_id,
			seq,
			ts,
			turn_id,
			text,
			reasoning,
			usage: projected_usage,
			model,
			..
		}) => {
			assert_eq!(session_id, "s-1");
			assert_eq!(seq, 2);
			assert_eq!(ts, 1234);
			assert_eq!(turn_id, "t-1");
			assert_eq!(text, "answer");
			assert_eq!(reasoning, "thinking");
			assert_eq!(projected_usage, Some(usage));
			assert_eq!(model.as_deref(), Some("m-1"));
		},
		other => panic!("unexpected projection: {other:?}"),
	}

	let tool_event = JournalEvent {
		seq:      3,
		event_id: "ev-3".to_string(),
		ts:       1235,
		kind:     EventKind::ToolResult {
			turn_id: "t-1".to_string(),
			data:    ToolResultData {
				call_id:             "call-1".to_string(),
				name:                None,
				ok:                  true,
				content:             Some("ok".to_string()),
				error:               None,
				truncated:           false,
				external_content:    false,
				edit_context_before: Some("before".to_string()),
				edit_context_after:  Some("after".to_string()),
				details:             Some(json!({"phases": [{"name": "P", "tasks": []}]})),
				duration_ms:         Some(42),
				step_index:          0,
			},
		},
	};
	match project_journal_event("s-1", &tool_event, None) {
		Some(AgentEvent::ToolResult {
			seq,
			ts,
			edit_context_before,
			edit_context_after,
			details,
			duration_ms,
			..
		}) => {
			assert_eq!(seq, 3);
			assert_eq!(ts, 1235);
			assert_eq!(edit_context_before.as_deref(), Some("before"));
			assert_eq!(edit_context_after.as_deref(), Some("after"));
			assert_eq!(details, Some(json!({"phases": [{"name": "P", "tasks": []}]})));
			assert_eq!(duration_ms, Some(42));
		},
		other => panic!("unexpected projection: {other:?}"),
	}

	let finished_event = JournalEvent {
		seq:      4,
		event_id: "ev-4".to_string(),
		ts:       1236,
		kind:     EventKind::TurnFinished {
			turn_id: "t-1".to_string(),
			data:    TurnFinishedData {
				status:  TurnStatus::Completed,
				error:   None,
				reason:  None,
				summary: None,
			},
		},
	};
	match project_journal_event("s-1", &finished_event, None) {
		Some(AgentEvent::TurnFinished { seq, ts, .. }) => {
			assert_eq!(seq, 4);
			assert_eq!(ts, 1236);
		},
		other => panic!("unexpected projection: {other:?}"),
	}
}

#[tokio::test]
async fn per_turn_model_is_stamped_in_journal_and_live_event() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let session_id = create_and_prompt(&host, "hello", "m-stamp").await;
	wait_for_completed(&sink_events, 1).await;

	let events = stored_events(&store, &session_id);
	let stamped = events.iter().any(|event| match &event.kind {
		EventKind::AssistantMessage { data, .. } => data.model.as_deref() == Some("m-stamp"),
		_ => false,
	});
	assert!(stamped, "assistant journal entry must carry the per-turn model");
	let live = sink_events
		.lock()
		.expect("sink")
		.iter()
		.any(|event| match event {
			AgentEvent::AssistantMessage { model, .. } => model.as_deref() == Some("m-stamp"),
			_ => false,
		});
	assert!(live, "live assistant.message must carry the per-turn model");
	host.shutdown().await;
}

#[tokio::test]
async fn rename_appends_journal_entry_and_rejects_empty_title() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let session_id = create_and_prompt(&host, "hello", "m").await;
	wait_for_completed(&sink_events, 1).await;

	let renamed = host
		.execute("session.rename", json!({"session_id": session_id, "title": "  My\nTitle  "}))
		.await
		.expect("rename active");
	assert_eq!(renamed["title"], "My Title");

	let error = host
		.execute("session.rename", json!({"session_id": session_id, "title": "   "}))
		.await
		.expect_err("empty title must fail");
	assert_eq!(error.code, ErrorCode::InvalidRequest);

	host
		.execute("session.rename", json!({"session_id": session_id, "title": "Second"}))
		.await
		.expect("rename again");

	let events = stored_events(&store, &session_id);
	let titles: Vec<&str> = events
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::SessionRenamed { title } => Some(title.as_str()),
			_ => None,
		})
		.collect();
	assert_eq!(titles, vec!["My Title", "Second"]);
	assert_eq!(history_snapshot_from_events(&events).entries.len(), 2);
	let live = sink_events
		.lock()
		.expect("sink")
		.iter()
		.any(|event| match event {
			AgentEvent::SessionRenamed { title, .. } => title == "My Title",
			_ => false,
		});
	assert!(live, "live session.renamed must be emitted");

	// Inactive path: after shutdown the rename appends through a fresh writer.
	host.shutdown().await;
	host
		.execute("session.rename", json!({"session_id": session_id, "title": "Third"}))
		.await
		.expect("rename inactive");
	let events = stored_events(&store, &session_id);
	assert!(
		matches!(events.last().map(|event| &event.kind), Some(EventKind::SessionRenamed { title }) if title.as_str() == "Third")
	);
}

#[tokio::test]
async fn fork_via_wire_copies_prefix_or_all_and_activates() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let source_id = create_and_prompt(&host, "hello", "m").await;
	wait_for_completed(&sink_events, 1).await;

	let forked = host
		.execute("session.fork", json!({"session_id": source_id, "at_seq": 1}))
		.await
		.expect("fork prefix");
	assert_eq!(forked["session"]["header"]["parent_session_id"].as_str(), Some(source_id.as_str()));
	assert_eq!(forked["session"]["header"]["forked_from_seq"], 1);
	assert_eq!(
		forked["session"]["timeline"]
			.as_array()
			.expect("timeline")
			.len(),
		1
	);
	assert_eq!(
		forked["session"]["interrupted_turns"]
			.as_array()
			.expect("interrupted turns")
			.len(),
		0
	);
	assert_eq!(
		forked["session"]["interrupted_calls"]
			.as_array()
			.expect("interrupted calls")
			.len(),
		0
	);

	let forked_all = host
		.execute("session.fork", json!({"session_id": source_id}))
		.await
		.expect("fork all");
	assert_eq!(forked_all["session"]["header"]["forked_from_seq"], 3);
	assert_eq!(
		forked_all["session"]["timeline"]
			.as_array()
			.expect("timeline")
			.len(),
		3
	);

	assert_eq!(stored_events(&store, &source_id).len(), 3);
	host.shutdown().await;
}

#[tokio::test]
async fn open_and_fork_snapshots_elide_oversized_attachment_payloads() {
	use crate::domain::{
		Attachment, ELIDED_ATTACHMENT_DATA, SNAPSHOT_PARCEL_BUDGET_BYTES, snapshot_parcel_cost,
	};

	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();

	// Seed a journaled user message carrying a 2 MiB inline payload
	// (post blob-resolve shape) directly in the memory store.
	{
		let sessions = store.sessions.lock().expect("sessions");
		let (_, events) = sessions.get(&session_id).expect("stored session");
		events.lock().expect("events").push(JournalEvent {
			seq:      1,
			event_id: "ev-big-attachment".to_string(),
			ts:       0,
			kind:     EventKind::UserMessage {
				turn_id: "t-big".to_string(),
				data:    UserMessageData {
					text:        "see attached".to_string(),
					prompt_id:   Some("p-big".to_string()),
					attachments: vec![Attachment {
						kind:        "image".to_string(),
						mime:        "image/png".to_string(),
						name:        Some("big.png".to_string()),
						data_base64: "A".repeat(2 * 1024 * 1024).into(),
						staged_path: None,
					}],
				},
			},
		});
	}

	for (method, params) in [
		("session.open", json!({"session_id": session_id})),
		("session.fork", json!({"session_id": session_id})),
	] {
		let response = host.execute(method, params).await.expect("snapshot reply");
		let snapshot: SessionSnapshot =
			serde_json::from_value(response["session"].clone()).expect("decode snapshot");
		let cost = snapshot_parcel_cost(&snapshot).expect("cost");
		assert!(cost <= SNAPSHOT_PARCEL_BUDGET_BYTES, "{method} cost {cost} over budget");
		assert!(
			response.to_string().len() <= SNAPSHOT_PARCEL_BUDGET_BYTES,
			"{method} reply JSON over budget"
		);
		let attachment = &snapshot.timeline[0];
		let crate::domain::TimelineItem::Message { attachments, .. } = attachment else {
			panic!("{method}: first timeline item is the user message");
		};
		assert_eq!(attachments[0].data_base64.as_ref(), ELIDED_ATTACHMENT_DATA, "{method}");
		assert_eq!(attachments[0].name.as_deref(), Some("big.png"), "{method} shell kept");
	}
	// The journal itself is untouched: elision is snapshot-only.
	let events = stored_events(&store, &session_id);
	assert!(matches!(&events[0].kind, EventKind::UserMessage { data, .. }
			if data.attachments[0].data_base64.len() == 2 * 1024 * 1024));
	host.shutdown().await;
}

#[tokio::test]
async fn rewind_via_wire_truncates_to_prefix_restores_text_and_continues() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host =
		test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok-one", "ok-two", "ok-three"]);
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
			json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
		)
		.await
		.expect("first prompt");
	wait_for_completed(&sink_events, 1).await;
	let second = host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("second prompt");
	assert_eq!(second["seq"], 4, "second user message seq: {second}");
	wait_for_completed(&sink_events, 2).await;
	assert_eq!(stored_events(&store, &session_id).len(), 6);

	let rewound = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 4}))
		.await
		.expect("rewind");
	assert_eq!(rewound["text"], "second");
	assert_eq!(rewound["session_id"], session_id.as_str());
	assert!(
		sink_events
			.lock()
			.expect("sink")
			.iter()
			.any(|event| matches!(event, AgentEvent::SessionRewound { target_seq: 4, .. })),
		"session.rewound live event emitted"
	);
	let kept = stored_events(&store, &session_id);
	assert_eq!(kept.len(), 3, "only the first turn survives: {kept:?}");
	assert!(matches!(&kept[0].kind, EventKind::UserMessage { .. }));

	// The rewound prompt_id is retryable (records rebuilt from prefix)
	// and the session continues normally on the truncated history.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("resend after rewind");
	wait_for_completed(&sink_events, 3).await;
	let after = stored_events(&store, &session_id);
	assert_eq!(after.len(), 6);
	assert_eq!(after[3].seq, 4, "seqs resume from the truncated prefix");
	host.shutdown().await;
}

#[tokio::test]
async fn rewind_to_oldest_user_message_leaves_empty_prefix() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host =
		test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok-one", "ok-two", "ok-three"]);
	let created = host
		.execute("session.create", json!({}))
		.await
		.expect("create");
	let session_id = created["session"]["header"]["session_id"]
		.as_str()
		.expect("session id")
		.to_string();
	for (index, (prompt_id, text)) in [("p1", "first"), ("p2", "second")].into_iter().enumerate() {
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": prompt_id, "text": text, "model": "m"}),
			)
			.await
			.expect("prompt");
		// Wait for this turn to finish before the next prompt, so the
		// next prompt is its own turn (not a steer into this one).
		wait_for_completed(&sink_events, index + 1).await;
	}

	let rewound = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 1}))
		.await
		.expect("rewind oldest");
	assert_eq!(rewound["text"], "first");
	assert!(stored_events(&store, &session_id).is_empty(), "clean empty prefix");
	let opened = host
		.execute("session.open", json!({"session_id": session_id}))
		.await
		.expect("reopen after rewind");
	assert!(
		opened["session"].get("events").is_none(),
		"snapshot must not duplicate the journal events"
	);
	assert_eq!(
		opened["session"]["timeline"]
			.as_array()
			.expect("timeline")
			.len(),
		0
	);

	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p3", "text": "again", "model": "m"}),
		)
		.await
		.expect("prompt after root rewind");
	wait_for_completed(&sink_events, 3).await;
	assert_eq!(stored_events(&store, &session_id).len(), 3);
	host.shutdown().await;
}

#[tokio::test]
async fn rewind_rejects_unknown_and_non_user_seq_without_mutating() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok"]);
	let session_id = create_and_prompt(&host, "hello", "m").await;
	wait_for_completed(&sink_events, 1).await;
	assert_eq!(stored_events(&store, &session_id).len(), 3);

	for seq in [99u64, 2, 0] {
		let result = host
			.execute("session.rewind", json!({"session_id": session_id, "seq": seq}))
			.await;
		assert!(result.is_err(), "seq {seq} must be rejected: {result:?}");
		assert_eq!(stored_events(&store, &session_id).len(), 3, "seq {seq} left journal intact");
	}
	host.shutdown().await;
}

#[tokio::test]
async fn rewind_wire_modes_route_to_actor_per_mode() {
	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(MemorySessionLog::default());
	let host = test_host(Arc::clone(&store), Arc::clone(&sink_events), &["ok-one", "ok-two"]);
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
	for (prompt_id, text, completed) in [("p1", "first", 1), ("p2", "second", 2)] {
		host
			.execute(
				"turn.prompt",
				json!({"session_id": session_id, "prompt_id": prompt_id, "text": text, "model": "m"}),
			)
			.await
			.expect("prompt");
		wait_for_completed(&sink_events, completed).await;
	}
	assert_eq!(stored_events(&store, &session_id).len(), 6);

	// files_only at the second user message seq 4: files restore, journal
	// stays intact, and no session.rewound event is emitted.
	let files_only = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 4, "mode": "files_only"}))
		.await
		.expect("files_only");
	assert_eq!(files_only["text"], "");
	assert_eq!(stored_events(&store, &session_id).len(), 6);
	assert_eq!(
		*git.restored.lock().expect("restored"),
		vec![(session_id.clone(), 4)],
		"files_only restores the target checkpoint"
	);
	assert!(
		!sink_events
			.lock()
			.expect("sink")
			.iter()
			.any(|event| matches!(event, AgentEvent::SessionRewound { .. })),
		"files_only does not emit session.rewound"
	);

	// chat_only at seq 4: journal truncates, files stay untouched.
	let chat_only = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 4, "mode": "chat_only"}))
		.await
		.expect("chat_only");
	assert_eq!(chat_only["text"], "second");
	assert_eq!(stored_events(&store, &session_id).len(), 3);
	assert_eq!(git.restored.lock().expect("restored").len(), 1, "chat_only does not restore files");
	assert!(
		sink_events
			.lock()
			.expect("sink")
			.iter()
			.any(|event| matches!(event, AgentEvent::SessionRewound { target_seq: 4, .. })),
		"chat_only emits session.rewound for journal reload"
	);
	host.shutdown().await;
}

#[tokio::test]
async fn rewind_running_turn_cancels_first_and_drops_queue() {
	struct GateFirstModel {
		release:  Arc<tokio::sync::Notify>,
		calls:    Arc<Mutex<usize>>,
		requests: Arc<Mutex<Vec<Vec<Message>>>>,
	}
	#[async_trait::async_trait]
	impl ModelGateway for GateFirstModel {
		async fn stream(
			&self,
			request: ModelRequest,
			_cancel: CancelSignal,
			_on_delta: DeltaCallback,
		) -> Result<ModelResponse> {
			let call = {
				let mut calls = self.calls.lock().expect("calls");
				let call = *calls;
				*calls += 1;
				call
			};
			self
				.requests
				.lock()
				.expect("requests")
				.push(request.materialized_messages());
			if call == 0 {
				self.release.notified().await;
			}
			Ok(ModelResponse {
				text:          if call == 0 {
					"one".to_string()
				} else {
					"ok".to_string()
				},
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
	let requests = Arc::new(Mutex::new(Vec::new()));
	let release = Arc::new(tokio::sync::Notify::new());
	let store = Arc::new(MemorySessionLog::default());
	let store_dyn: Arc<dyn SessionLog> = store.clone();
	let host = AppHost::new(
		store_dyn,
		Arc::new(GateFirstModel {
			release:  Arc::clone(&release),
			calls:    Arc::new(Mutex::new(0)),
			requests: Arc::clone(&requests),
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
			json!({"session_id": session_id, "prompt_id": "p1", "text": "first", "model": "m"}),
		)
		.await
		.expect("first prompt");
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	while requests.lock().expect("requests").is_empty() {
		assert!(std::time::Instant::now() < deadline, "first model call did not start");
		tokio::time::sleep(std::time::Duration::from_millis(10)).await;
	}
	// Steer queued behind the running (gated) turn.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("steer prompt accepted");

	// files_only mid-turn is rejected before any cancel: the turn, the
	// queued steer, and the journal all survive untouched.
	let files_only_error = host
		.execute("session.rewind", json!({"session_id": session_id, "seq": 1, "mode": "files_only"}))
		.await
		.expect_err("files_only mid-turn must be rejected");
	assert_eq!(files_only_error.code, ErrorCode::Unavailable);
	let queue = host
		.execute("queue.list", json!({"session_id": session_id}))
		.await
		.expect("queue list after reject");
	assert_eq!(
		queue["queue"].as_array().expect("queue").len(),
		1,
		"queued steer survives the rejected rewind"
	);
	assert!(
		stored_events(&store, &session_id)
			.iter()
			.any(|event| matches!(
				&event.kind,
				EventKind::UserMessage { data, .. } if data.text == "first"
			)),
		"journal keeps the running turn after the rejected rewind"
	);

	// Rewind the running turn's own user message: the turn is cancelled
	// first (abort-drop), then the journal truncates before seq 1.
	let rewind_host = Arc::clone(&host);
	let rewind_session = session_id.clone();
	let rewind_task = tokio::spawn(async move {
		rewind_host
			.execute("session.rewind", json!({"session_id": rewind_session, "seq": 1}))
			.await
	});
	release.notify_one();
	let rewound = rewind_task
		.await
		.expect("rewind task")
		.expect("rewind running turn");
	assert_eq!(rewound["text"], "first");
	assert!(stored_events(&store, &session_id).is_empty(), "running turn dropped from journal");
	let queue = host
		.execute("queue.list", json!({"session_id": session_id}))
		.await
		.expect("queue list");
	assert_eq!(queue["queue"].as_array().expect("queue").len(), 0, "queued steer dropped");

	// Session continues: the dropped steer prompt_id is retryable.
	host
		.execute(
			"turn.prompt",
			json!({"session_id": session_id, "prompt_id": "p2", "text": "second", "model": "m"}),
		)
		.await
		.expect("resend after rewind");
	// Poll the journal (not completed-turn count): the cancelled turn
	// may or may not have raced to a Completed finish before the
	// cancel landed, and that finish is truncated away either way.
	let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
	loop {
		if stored_events(&store, &session_id).len() >= 3 {
			break;
		}
		assert!(std::time::Instant::now() < deadline, "resent turn did not journal");
		tokio::time::sleep(std::time::Duration::from_millis(10)).await;
	}
	let events = stored_events(&store, &session_id);
	assert_eq!(events.len(), 3);
	assert!(matches!(
		&events[0].kind,
		EventKind::UserMessage { data, .. } if data.text == "second"
	));
	host.shutdown().await;
}

#[test]
fn merge_prompt_records_drains_shared_and_keeps_folded() {
	fn record(text: &str, seq: Option<u64>) -> PromptRecord {
		PromptRecord {
			text: text.to_string(),
			turn_id: "t-1".to_string(),
			seq,
			attachments: Vec::new(),
		}
	}
	let mut actor = test_actor(&[]);
	actor
		.prompt_records
		.insert("base".to_string(), record("base ask", Some(1)));
	actor
		.prompt_records
		.insert("dropped".to_string(), record("queued ask", None));
	// Turn start: map is taken into the shared slot, not cloned.
	let shared = Arc::new(std::sync::Mutex::new(std::mem::take(&mut actor.prompt_records)));
	assert!(actor.prompt_records.is_empty());
	{
		let mut locked = shared.lock().expect("shared");
		locked.remove("dropped");
		locked.insert("steer".to_string(), record("steer ask", Some(3)));
	}
	// Fold-inserted during the turn (absorbed steer duplicate).
	actor
		.prompt_records
		.insert("steer".to_string(), record("steer ask", Some(3)));
	actor.merge_prompt_records(&shared);
	assert!(shared.lock().expect("shared").is_empty(), "drained by move");
	assert_eq!(actor.prompt_records["base"].text, "base ask");
	assert_eq!(actor.prompt_records["steer"].seq, Some(3));
	assert!(!actor.prompt_records.contains_key("dropped"), "mid-turn drop stays retryable");
	assert_eq!(actor.prompt_records.len(), 2);
}

#[test]
fn cross_turn_warning_attaches_to_last_tool_message_without_touching_prefix() {
	fn event(seq: u64, kind: EventKind) -> JournalEvent {
		JournalEvent { seq, event_id: format!("ev-{seq}"), ts: seq, kind }
	}
	let mut actor = test_actor(&[]);
	actor.apply_history(&event(1, EventKind::UserMessage {
		turn_id: "t-1".to_string(),
		data:    UserMessageData {
			text:        "hello".to_string(),
			prompt_id:   None,
			attachments: Vec::new(),
		},
	}));
	actor.apply_history(&event(2, EventKind::AssistantMessage {
		turn_id: "t-1".to_string(),
		data:    AssistantMessageData {
			text:       "calling".to_string(),
			tool_calls: vec![ToolCall {
				id:                "call-1".to_string(),
				name:              "bash".to_string(),
				arguments:         json!({}),
				thought_signature: None,
			}],
			reasoning:  String::new(),
			usage:      None,
			model:      None,
			synthetic:  false,
			step_index: 0,
		},
	}));
	actor.apply_history(&event(3, EventKind::ToolResult {
		turn_id: "t-1".to_string(),
		data:    ToolResultData {
			call_id:             "call-1".to_string(),
			name:                Some("bash".to_string()),
			ok:                  true,
			content:             Some("ok".to_string()),
			error:               None,
			truncated:           false,
			external_content:    false,
			edit_context_before: None,
			edit_context_after:  None,
			details:             None,
			duration_ms:         None,
			step_index:          0,
		},
	}));
	actor.cross_turn_warning_pending = true;
	let request = actor.build_model_request("m", &["ctx".to_string()], None, None);
	assert_eq!(request.system_messages.len(), 1, "redirect must not enter system_messages");
	assert_eq!(request.system_messages[0].text, "ctx");
	assert_eq!(request.messages[0].role, MessageRole::User);
	assert!(
		request.messages[0].text.contains("hello")
			&& !request.messages[0].text.contains("tool_loop_detected"),
		"messages[0] prefix must stay byte-stable: {}",
		request.messages[0].text
	);
	assert!(request.messages[2].text.contains("ok"), "{}", request.messages[2].text);
	assert!(
		request.messages[2].text.contains("tool_loop_detected"),
		"redirect attaches to the last Tool message: {}",
		request.messages[2].text
	);
	assert!(!actor.cross_turn_warning_pending, "pending flag is consumed once");
	let second = actor.build_model_request("m", &["ctx".to_string()], None, None);
	assert!(
		!second.messages[2].text.contains("tool_loop_detected"),
		"history mirror must stay untouched by the attach-on-copy: {}",
		second.messages[2].text
	);
}

#[test]
fn build_model_request_mirror_tracks_history_mutations() {
	fn event(seq: u64, kind: EventKind) -> JournalEvent {
		JournalEvent { seq, event_id: format!("ev-{seq}"), ts: seq, kind }
	}
	fn assert_mirrored(actor: &SessionActor, request: &ModelRequest) {
		let expected: Vec<(MessageRole, String, Option<String>)> = actor
			.history
			.iter()
			.map(|entry| {
				(entry.message.role, entry.message.text.clone(), entry.message.tool_call_id.clone())
			})
			.collect();
		let actual: Vec<(MessageRole, String, Option<String>)> = request
			.messages
			.iter()
			.map(|message| (message.role, message.text.clone(), message.tool_call_id.clone()))
			.collect();
		assert_eq!(actual, expected);
	}
	let mut actor = test_actor(&[]);
	actor.apply_history(&event(1, EventKind::UserMessage {
		turn_id: "t-1".to_string(),
		data:    UserMessageData {
			text:        "hello".to_string(),
			prompt_id:   None,
			attachments: Vec::new(),
		},
	}));
	actor.apply_history(&event(2, EventKind::AssistantMessage {
		turn_id: "t-1".to_string(),
		data:    AssistantMessageData {
			text:       "calling".to_string(),
			tool_calls: vec![ToolCall {
				id:                "call-1".to_string(),
				name:              "bash".to_string(),
				arguments:         json!({}),
				thought_signature: None,
			}],
			reasoning:  String::new(),
			usage:      None,
			model:      None,
			synthetic:  false,
			step_index: 0,
		},
	}));
	actor.apply_history(&event(3, EventKind::ToolResult {
		turn_id: "t-1".to_string(),
		data:    ToolResultData {
			call_id:             "call-1".to_string(),
			name:                Some("bash".to_string()),
			ok:                  true,
			content:             Some("ok".to_string()),
			error:               None,
			truncated:           false,
			external_content:    false,
			edit_context_before: None,
			edit_context_after:  None,
			details:             None,
			duration_ms:         None,
			step_index:          0,
		},
	}));
	let first = actor.build_model_request("m", &[], None, None);
	assert_mirrored(&actor, &first);
	assert_eq!(first.messages.len(), 3);
	let (override_index, override_message) = first
		.first_user_override
		.as_ref()
		.expect("first-user override");
	assert_eq!(*override_index, 0);
	assert!(override_message.text.contains("Workspace: test\n\nhello"), "{}", override_message.text);
	assert_eq!(first.materialized_messages()[0].text, override_message.text);
	// Unchanged history: the next step reuses the same snapshot.
	let second = actor.build_model_request("m", &[], None, None);
	assert!(Arc::ptr_eq(&first.messages, &second.messages), "mirror must be shared");
	drop(second);
	// Live append: mirror picks up only the new entry, and the
	// earlier in-flight snapshot stays frozen.
	actor.apply_history(&event(4, EventKind::UserMessage {
		turn_id: "t-1".to_string(),
		data:    UserMessageData {
			text:        "again".to_string(),
			prompt_id:   None,
			attachments: Vec::new(),
		},
	}));
	let third = actor.build_model_request("m", &[], None, None);
	assert_eq!(first.messages.len(), 3, "in-flight snapshot must stay frozen");
	assert_mirrored(&actor, &third);
	assert_eq!(third.messages[3].text, "again");
	// Unpaired append + sanitize: synthesized pairing row syncs.
	actor.apply_history(&event(5, EventKind::AssistantMessage {
		turn_id: "t-1".to_string(),
		data:    AssistantMessageData {
			text:       "more".to_string(),
			tool_calls: vec![ToolCall {
				id:                "call-2".to_string(),
				name:              "bash".to_string(),
				arguments:         json!({}),
				thought_signature: None,
			}],
			reasoning:  String::new(),
			usage:      None,
			model:      None,
			synthetic:  false,
			step_index: 0,
		},
	}));
	actor.sanitize_in_place();
	let fourth = actor.build_model_request("m", &[], None, None);
	assert_mirrored(&actor, &fourth);
	let synthesized = fourth.messages.last().expect("synthesized tool result");
	assert_eq!(synthesized.role, MessageRole::Tool);
	assert_eq!(synthesized.text, "interrupted before execution; not retried");
	assert_eq!(synthesized.tool_call_id.as_deref(), Some("call-2"));
	// Compaction fold: summary heads the kept tail, and the
	// first-user override moves to the first real user message.
	actor.apply_history(&event(6, EventKind::ContextCompacted {
		summary:             "sum".to_string(),
		compacted_until_seq: 2,
		tokens_before:       0,
		tokens_after:        0,
		model:               None,
		usage:               None,
	}));
	let fifth = actor.build_model_request("m", &[], None, None);
	assert_mirrored(&actor, &fifth);
	assert!(
		fifth.messages[0]
			.text
			.starts_with(crate::ports::COMPACTION_SUMMARY_PREFIX)
	);
	assert!(
		fifth.messages[0]
			.text
			.contains("<summary>\nsum\n</summary>")
	);
	let (override_index, override_message) = fifth
		.first_user_override
		.as_ref()
		.expect("first-user override after compaction");
	assert_eq!(*override_index, 2);
	assert!(override_message.text.ends_with("again"), "{}", override_message.text);
}

#[tokio::test]
async fn execute_glob_grep_ast_grep_and_think_via_memory_file_search() {
	let mut actor = test_actor(&[
		("src/main.rs", "fn main() { foo(1); }\nsecond line\n"),
		("src/lib.rs", "pub fn helper() { foo(2); }\n"),
		("notes.txt", "foo in text\n"),
	]);
	let (_tx, cancel) = watch::channel(false);

	let glob = actor
		.execute_tool("glob", &json!({"pattern": "**/*.rs"}), &cancel)
		.await
		.expect("glob executes");
	assert!(glob.ok);
	let glob_text = glob.content.expect("glob content");
	assert!(glob_text.contains("src/main.rs"), "glob lists rs files: {glob_text}");
	assert!(glob_text.contains("src/lib.rs"), "glob lists rs files: {glob_text}");
	assert!(!glob_text.contains("notes.txt"), "glob pattern filters txt: {glob_text}");

	let empty_glob = actor
		.execute_tool("glob", &json!({"pattern": "**/*.py"}), &cancel)
		.await
		.expect("glob executes");
	assert_eq!(empty_glob.content.as_deref(), Some("No files found matching pattern"));

	let grep = actor
		.execute_tool("grep", &json!({"pattern": "foo", "context": 1}), &cancel)
		.await
		.expect("grep executes");
	assert!(grep.ok);
	let grep_text = grep.content.expect("grep content");
	assert!(
		grep_text.contains("src/main.rs:1: fn main() { foo(1); }"),
		"grep formats matches: {grep_text}"
	);
	assert!(grep_text.contains("src/main.rs:2- second line"), "grep formats context: {grep_text}");

	let ast = actor
		.execute_tool("ast_grep", &json!({"pat": "foo"}), &cancel)
		.await
		.expect("ast_grep executes");
	assert!(ast.ok);
	let ast_text = ast.content.expect("ast_grep content");
	assert!(ast_text.contains("*1|fn main() { foo(1); }"), "ast_grep lines: {ast_text}");

	let think = actor
		.execute_tool("think", &json!({"thoughts": "draft"}), &cancel)
		.await
		.expect("think executes");
	assert!(think.ok);
	assert_eq!(think.content.as_deref(), Some("------"));
}

#[tokio::test]
async fn execute_search_tools_global_limit_skip_and_details() {
	let mut actor = test_actor(&[
		("r1/a.txt", "foo 1\nfoo 2\nfoo 3\n"),
		("r1/b.txt", "foo 4\nfoo 5\nfoo 6\n"),
		("r2/c.txt", "foo 7\nfoo 8\nfoo 9\n"),
	]);
	let (_tx, cancel) = watch::channel(false);

	// Global grep limit across roots: 3 from r1/a + 1 from r1/b fills
	// limit=4, so r2 is never queried.
	let limited = actor
		.execute_tool("grep", &json!({"pattern": "foo", "path": "r1;r2", "limit": 4}), &cancel)
		.await
		.expect("grep limited executes");
	assert!(limited.ok);
	let limited_text = limited.content.expect("grep limited content");
	assert!(limited_text.contains("foo 4"), "fourth match kept: {limited_text}");
	assert!(!limited_text.contains("foo 5"), "fifth match over limit: {limited_text}");
	assert!(!limited_text.contains("foo 7"), "second root over limit: {limited_text}");
	let details = limited.details.expect("grep limited details");
	assert_eq!(details["matches"], json!(4), "details: {details}");
	assert_eq!(details["matchingFiles"], json!(2), "details: {details}");
	assert_eq!(details["limit"], json!(4), "details: {details}");
	assert_eq!(details["skip"], json!(0), "details: {details}");
	assert_eq!(details["limitReached"], json!(false), "details: {details}");

	// Global grep skip counts matched files across roots: skip=1 drops
	// all of r1/a.txt, then r1/b.txt and r2/c.txt contribute 3 each.
	let skipped = actor
		.execute_tool(
			"grep",
			&json!({"pattern": "foo", "path": "r1;r2", "skip": 1, "limit": 10}),
			&cancel,
		)
		.await
		.expect("grep skipped executes");
	let skipped_text = skipped.content.expect("grep skipped content");
	assert!(!skipped_text.contains("foo 1"), "skipped file absent: {skipped_text}");
	assert!(skipped_text.contains("foo 4"), "second file kept: {skipped_text}");
	assert!(skipped_text.contains("foo 9"), "second root kept: {skipped_text}");
	let details = skipped.details.expect("grep skipped details");
	assert_eq!(details["matches"], json!(6), "details: {details}");
	assert_eq!(details["matchingFiles"], json!(3), "details: {details}");
	assert_eq!(details["skip"], json!(1), "details: {details}");

	// Skip past the end synthesizes the legacy wording from typed totals.
	let past_end = actor
		.execute_tool("grep", &json!({"pattern": "foo", "path": "r1;r2", "skip": 3}), &cancel)
		.await
		.expect("grep past end executes");
	assert_eq!(
		past_end.content.as_deref(),
		Some("No more results (3 files total; skip=3 is past the end)")
	);
	let details = past_end.details.expect("grep past end details");
	assert_eq!(details["matches"], json!(0), "details: {details}");
	assert_eq!(details["matchingFiles"], json!(3), "details: {details}");

	// No matches synthesizes the legacy empty wording.
	let none = actor
		.execute_tool("grep", &json!({"pattern": "absent", "path": "r1"}), &cancel)
		.await
		.expect("grep none executes");
	assert_eq!(none.content.as_deref(), Some("No matches found"));
	let details = none.details.expect("grep none details");
	assert_eq!(details["matches"], json!(0), "details: {details}");
	assert_eq!(details["matchingFiles"], json!(0), "details: {details}");

	// Global ast_grep skip counts matches across roots: skip=4 drops
	// foo 1..4 (r1/a all + r1/b first), returns foo 5..9.
	let ast = actor
		.execute_tool("ast_grep", &json!({"pat": "foo", "path": "r1;r2", "skip": 4}), &cancel)
		.await
		.expect("ast_grep executes");
	let ast_text = ast.content.expect("ast_grep content");
	assert!(!ast_text.contains("foo 1"), "skipped matches absent: {ast_text}");
	assert!(ast_text.contains("foo 5"), "fifth match kept: {ast_text}");
	assert!(ast_text.contains("foo 9"), "second root kept: {ast_text}");
	let details = ast.details.expect("ast_grep details");
	assert_eq!(details["totalMatches"], json!(9), "details: {details}");
	assert_eq!(details["matchesReturned"], json!(5), "details: {details}");
	assert_eq!(details["filesSearched"], json!(3), "details: {details}");
	assert_eq!(details["skip"], json!(4), "details: {details}");

	let ast_none = actor
		.execute_tool("ast_grep", &json!({"pat": "absent", "path": "r1"}), &cancel)
		.await
		.expect("ast_grep none executes");
	assert_eq!(ast_none.content.as_deref(), Some("No matches found"));
	let details = ast_none.details.expect("ast_grep none details");
	assert_eq!(details["totalMatches"], json!(0), "details: {details}");
	assert_eq!(details["matchesReturned"], json!(0), "details: {details}");

	// Global glob limit across roots.
	let glob = actor
		.execute_tool("glob", &json!({"pattern": "*.txt", "path": "r1;r2", "limit": 2}), &cancel)
		.await
		.expect("glob executes");
	let glob_text = glob.content.expect("glob content");
	assert!(glob_text.contains("r1/a.txt"), "glob first root: {glob_text}");
	assert!(glob_text.contains("r1/b.txt"), "glob first root: {glob_text}");
	assert!(!glob_text.contains("r2/c.txt"), "glob limit stops before r2: {glob_text}");
	let details = glob.details.expect("glob details");
	assert_eq!(details["count"], json!(2), "details: {details}");
	assert_eq!(details["limit"], json!(2), "details: {details}");
	assert_eq!(details["total"], json!(2), "details: {details}");
	assert_eq!(details["truncated"], json!(false), "details: {details}");
	assert_eq!(details["limitReached"], json!(true), "details: {details}");
}

#[tokio::test]
async fn glob_exact_limit_fill_is_not_flagged_as_truncated() {
	let mut actor = test_actor(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
	let (_tx, cancel) = watch::channel(false);
	let glob = actor
		.execute_tool("glob", &json!({"pattern": "*.txt", "limit": 2}), &cancel)
		.await
		.expect("glob exact fill executes");
	assert!(glob.ok);
	let text = glob.content.expect("glob exact fill content");
	assert!(text.contains("a.txt") && text.contains("b.txt"), "both files listed: {text}");
	let details = glob.details.expect("glob exact fill details");
	assert_eq!(details["count"], json!(2), "details: {details}");
	assert_eq!(details["total"], json!(2), "details: {details}");
	assert_eq!(details["truncated"], json!(false), "details: {details}");
	assert_eq!(details["limitReached"], json!(false), "details: {details}");
}

#[tokio::test]
async fn file_root_grep_skip_and_overlapping_glob_limits_are_global() {
	let mut actor = test_actor(&[
		("src/x/a.txt", "foo 1\n"),
		("src/x/b.txt", "foo 4\n"),
		("src/y/c.txt", "x\n"),
		("src/y/d.txt", "x\n"),
		("src/y/e.txt", "x\n"),
	]);
	let (_tx, cancel) = watch::channel(false);

	// Single-file roots still honor the global file skip: skip=1 drops
	// src/x/a.txt and emits only src/x/b.txt.
	let skipped = actor
		.execute_tool(
			"grep",
			&json!({"pattern": "foo", "path": "src/x/a.txt;src/x/b.txt", "skip": 1}),
			&cancel,
		)
		.await
		.expect("grep file roots executes");
	assert!(skipped.ok);
	let skipped_text = skipped.content.expect("grep file roots content");
	assert!(!skipped_text.contains("foo 1"), "first file skipped: {skipped_text}");
	assert!(skipped_text.contains("foo 4"), "second file kept: {skipped_text}");
	let details = skipped.details.expect("grep file roots details");
	assert_eq!(details["matches"], json!(1), "details: {details}");
	assert_eq!(details["matchingFiles"], json!(2), "details: {details}");

	// Overlapping roots must not starve the global glob limit: src/x
	// returns its two lexicographically-first paths, then src re-lists
	// them first and must still contribute three novel paths to reach
	// limit=5.
	let glob = actor
		.execute_tool(
			"glob",
			&json!({"pattern": "**/*.txt", "path": "src/x;src", "limit": 5}),
			&cancel,
		)
		.await
		.expect("glob overlapping roots executes");
	assert!(glob.ok);
	let glob_text = glob.content.expect("glob overlapping roots content");
	for path in ["src/x/a.txt", "src/x/b.txt", "src/y/c.txt", "src/y/d.txt", "src/y/e.txt"] {
		assert!(glob_text.contains(path), "missing {path}: {glob_text}");
	}
	let details = glob.details.expect("glob overlapping roots details");
	assert_eq!(details["count"], json!(5), "details: {details}");
	// Exactly filling the limit without any root hitting its requested
	// count is not a truncation: no limitReached flag.
	assert_eq!(details["total"], json!(5), "details: {details}");
	assert_eq!(details["truncated"], json!(false), "details: {details}");
	assert_eq!(details["limitReached"], json!(false), "details: {details}");
}

#[tokio::test]
async fn glob_bounded_output_reports_visible_count_below_total() {
	// 200 matches at ~270 bytes each overflow the 50 KiB inline
	// budget, so bounding elides the middle: the meta-pill `count`
	// must drop to the model-visible file lines (below `total`), and
	// the details must say the output was truncated.
	let names: Vec<String> = (0..200)
		.map(|index| format!("{}{index:03}.txt", "x".repeat(260)))
		.collect();
	let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "body\n")).collect();
	let mut actor = test_actor(&files);
	let (_tx, cancel) = watch::channel(false);

	let glob = actor
		.execute_tool("glob", &json!({"pattern": "*.txt"}), &cancel)
		.await
		.expect("glob executes");
	assert!(glob.ok);
	assert!(glob.truncated, "bounded glob must be marked truncated");
	let glob_text = glob.content.expect("glob content");
	assert!(glob_text.contains("lines elided"), "elision marker: {glob_text}");
	let path_set: std::collections::HashSet<&str> = names.iter().map(String::as_str).collect();
	let visible = glob_text
		.lines()
		.filter(|line| path_set.contains(line))
		.count();
	let details = glob.details.expect("glob details");
	assert_eq!(details["total"], json!(200), "details: {details}");
	assert_eq!(details["truncated"], json!(true), "details: {details}");
	assert_eq!(details["count"], json!(visible), "details: {details}");
	assert!(visible > 0 && visible < 200, "visible {visible} must be a strict subset");
	// Exact fill (200/200): byte bounding sets `truncated`, but the
	// count limit was not reached beyond the fill.
	assert_eq!(details["limitReached"], json!(false), "details: {details}");
}

#[tokio::test]
async fn execute_todo_phases_init_start_done_block_and_view() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);

	let init = actor
		.execute_tool(
			"todo",
			&json!({"op": "init", "list": [
				{"phase": "Foundation", "items": ["Scaffold", "Wire"]},
				{"phase": "Verification", "items": ["Run tests"]}
			]}),
			&cancel,
		)
		.await
		.expect("todo init");
	assert!(init.ok, "init must succeed: {:?}", init.error);
	let init_json: Value = init.details.clone().expect("todo details");
	assert_eq!(
		init.content.as_deref(),
		init_json["summary"].as_str(),
		"content is the compact summary only, JSON rides in details"
	);
	assert_eq!(init_json["phases"][0]["name"], "Foundation");
	assert_eq!(init_json["phases"][0]["tasks"][0]["status"], "in_progress");
	assert_eq!(init_json["phases"][0]["tasks"][1]["status"], "pending");
	assert!(
		init_json["summary"]
			.as_str()
			.expect("summary")
			.contains("Active phase 1/2 \"Foundation\" (0/2)")
	);

	let done = actor
		.execute_tool("todo", &json!({"op": "done", "task": "Scaffold"}), &cancel)
		.await
		.expect("todo done");
	assert!(done.ok);
	let done_json: Value = done.details.clone().expect("todo details");
	assert_eq!(done_json["phases"][0]["tasks"][0]["status"], "completed");
	assert_eq!(done_json["phases"][0]["tasks"][1]["status"], "in_progress");
	assert_eq!(done_json["completedTasks"], json!([{"phase": "Foundation", "content": "Scaffold"}]));

	let blocked = actor
		.execute_tool(
			"todo",
			&json!({"op": "block", "task": "Wire", "reason": "waiting on CI"}),
			&cancel,
		)
		.await
		.expect("todo block");
	assert!(blocked.ok);
	let blocked_json: Value = blocked.details.clone().expect("todo details");
	assert_eq!(blocked_json["phases"][0]["tasks"][1]["status"], "blocked");
	assert_eq!(blocked_json["phases"][0]["tasks"][1]["blocker"], "waiting on CI");

	let view = actor
		.execute_tool("todo", &json!({"op": "view"}), &cancel)
		.await
		.expect("todo view");
	assert!(view.ok);
	let view_json: Value = view.details.clone().expect("todo details");
	assert_eq!(view_json["phases"][0]["tasks"][1]["status"], "blocked");

	// A failing batch is discarded wholesale: Wire stays blocked.
	let failed = actor
		.execute_tool("todo", &json!({"op": "start", "task": "missing"}), &cancel)
		.await
		.expect("todo failure is a tool result");
	assert!(!failed.ok);
	assert!(
		failed
			.content
			.as_deref()
			.is_some_and(|content| content.contains("Errors:")),
		"failed content carries the summary errors line: {:?}",
		failed.content
	);
	let failed_json: Value = failed.details.clone().expect("todo details");
	assert_eq!(failed_json["phases"][0]["tasks"][1]["status"], "blocked");
	assert_eq!(
		failed.details.expect("failed todo details")["phases"][0]["tasks"][1]["status"],
		"blocked"
	);
}

struct ScriptedAsk {
	answers: Vec<AskAnswer>,
	seen:    Arc<Mutex<Option<Vec<AskQuestion>>>>,
}

#[async_trait::async_trait]
impl AskPort for ScriptedAsk {
	async fn ask(&self, prompt: AskPrompt, _cancel: CancelSignal) -> AskOutcome {
		*self.seen.lock().expect("seen") = Some(prompt.questions.clone());
		AskOutcome::Answered(self.answers.clone())
	}

	fn respond(&self, _request_id: &str, _answers: Vec<AskAnswer>, _cancelled: bool) -> Result<()> {
		Ok(())
	}

	fn set_foreground(&self, _active: bool) {}
}

struct ScriptedWebSearch;

#[async_trait::async_trait]
impl WebSearchPort for ScriptedWebSearch {
	async fn search(&self, request: &WebSearchRequest, _cancel: CancelSignal) -> Result<String> {
		Ok(format!("[1] Result for {}\n    https://example.com\n    snippet", request.query))
	}
}

#[tokio::test]
async fn execute_slice2_tools_web_search_ask_ast_edit_eval() {
	let seen = Arc::new(Mutex::new(None));
	let mut actor = test_actor(&[("src/main.rs", "fn main() { foo(1); }\n")]);
	actor.ask = Arc::new(ScriptedAsk {
		answers: vec![AskAnswer {
			id:               "q1".to_string(),
			selected_options: vec!["Rust".to_string()],
			custom_input:     None,
		}],
		seen:    Arc::clone(&seen),
	});
	actor.web_search = Arc::new(ScriptedWebSearch);
	let (_tx, cancel) = watch::channel(false);

	let search = actor
		.execute_tool("web_search", &json!({"query": "rust cli"}), &cancel)
		.await
		.expect("web_search executes");
	assert!(search.ok, "search must succeed: {:?}", search.error);
	assert!(
		search
			.content
			.expect("search content")
			.contains("https://example.com")
	);

	let asked = actor
		.execute_tool(
			"ask",
			&json!({"questions": [{"id": "q1", "question": "Language?", "options": [{"label": "Rust"}, {"label": "Go"}]}]}),
			&cancel,
		)
		.await
		.expect("ask executes");
	assert!(asked.ok);
	assert_eq!(asked.content.as_deref(), Some("User selected: Rust"));
	assert_eq!(
		seen
			.lock()
			.expect("seen")
			.as_ref()
			.expect("ask saw questions")[0]
			.id,
		"q1"
	);

	// eval via MemoryShell ("hello", exit 0) after writing the cell file.
	let eval = actor
		.execute_tool("eval", &json!({"language": "py", "code": "print(1)"}), &cancel)
		.await
		.expect("eval executes");
	assert!(eval.ok, "eval must succeed: {:?}", eval.error);
	assert_eq!(eval.details.expect("eval details")["language"], json!("py"));

	// ast_edit: preview stages, does not write; resolve applies after
	// the byte gate; the workspace copy is seeded to the same bytes.
	actor
		.workspace
		.write_text("src/main.rs", "fn main() { foo(1); }\n")
		.await
		.expect("seed workspace file");
	let preview = actor
		.execute_tool(
			"ast_edit",
			&json!({"ops": [{"pat": "foo(1)", "out": "bar(1)"}], "paths": ["src/main.rs"]}),
			&cancel,
		)
		.await
		.expect("ast_edit executes");
	assert!(preview.ok, "preview must succeed: {:?}", preview.error);
	let preview_text = preview.content.expect("preview content");
	assert!(preview_text.contains("NOT modified yet"), "preview notice: {preview_text}");
	assert!(preview_text.contains("-1:"), "preview diff: {preview_text}");
	assert_eq!(
		actor
			.workspace
			.read_text("src/main.rs", None, None)
			.await
			.expect("read back"),
		"fn main() { foo(1); }\n",
		"preview must not write"
	);
	let applied = actor
		.execute_tool("write", &json!({"path": "xd://resolve", "content": "looks good"}), &cancel)
		.await
		.expect("resolve executes");
	assert!(applied.ok, "resolve must succeed: {:?}", applied.error);
	assert_eq!(
		actor
			.workspace
			.read_text("src/main.rs", None, None)
			.await
			.expect("read back"),
		"fn main() { bar(1); }\n"
	);

	// Second preview discarded via xd://reject leaves the file alone.
	// (The fake FileSearch map still holds the pre-edit bytes, so the
	// second preview re-stages foo(1); xd://reject never checks hashes.)
	let preview2 = actor
		.execute_tool(
			"ast_edit",
			&json!({"ops": [{"pat": "foo(1)", "out": "baz(1)"}], "paths": ["src/main.rs"]}),
			&cancel,
		)
		.await
		.expect("second preview executes");
	assert!(preview2.ok, "second preview: {:?}", preview2.error);
	let rejected = actor
		.execute_tool("write", &json!({"path": "xd://reject", "content": "not now"}), &cancel)
		.await
		.expect("reject executes");
	assert!(rejected.ok);
	assert_eq!(
		actor
			.workspace
			.read_text("src/main.rs", None, None)
			.await
			.expect("read back"),
		"fn main() { bar(1); }\n"
	);
}

#[tokio::test]
async fn ast_edit_resolve_rejects_stale_preview_without_writing() {
	let mut actor = test_actor(&[("src/main.rs", "foo(1)\n")]);
	let (_tx, cancel) = watch::channel(false);
	actor
		.workspace
		.write_text("src/main.rs", "foo(1)\n")
		.await
		.expect("seed");
	let preview = actor
		.execute_tool(
			"ast_edit",
			&json!({"ops": [{"pat": "foo(1)", "out": "bar(1)"}], "paths": ["src/main.rs"]}),
			&cancel,
		)
		.await
		.expect("preview");
	assert!(preview.ok);
	// File changes between preview and resolve: nothing is written and
	// the staged preview stays (so it can still be discarded).
	actor
		.workspace
		.write_text("src/main.rs", "changed()\n")
		.await
		.expect("mutate");
	let resolved = actor
		.execute_tool("write", &json!({"path": "xd://resolve", "content": "go"}), &cancel)
		.await
		.expect("resolve");
	assert!(!resolved.ok, "stale resolve must fail");
	assert_eq!(
		actor
			.workspace
			.read_text("src/main.rs", None, None)
			.await
			.expect("read back"),
		"changed()\n"
	);
	let rejected = actor
		.execute_tool("write", &json!({"path": "xd://reject", "content": "stale"}), &cancel)
		.await
		.expect("reject");
	assert!(rejected.ok);
}

#[test]
fn numbered_diff_limits_context_and_reports_first_changed_line() {
	let (diff, first) = numbered_diff("a\nb\nc\nd\ne\nf\ng\n", "a\nb\nC\nd\ne\nf\ng\n");
	assert_eq!(diff, " 1|a\n 2|b\n-3|c\n+3|C\n 4|d\n 5|e");
	assert_eq!(first, Some(3));
	// Deletion-only: firstChangedLine is the new-file position.
	let (diff, first) = numbered_diff("a\nb\nc\n", "a\nc\n");
	assert_eq!(diff, " 1|a\n-2|b\n 2|c");
	assert_eq!(first, Some(2));
	assert_eq!(numbered_diff("a\n", "a\n"), (String::new(), None));
}

#[tokio::test]
async fn execute_edit_attaches_numbered_diff_details() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	actor
		.workspace
		.write_text("src/a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n")
		.await
		.expect("seed");
	let edited = actor
		.execute_tool("edit", &json!({"path": "src/a.txt", "old": "three", "new": "THREE"}), &cancel)
		.await
		.expect("edit executes");
	assert!(edited.ok, "edit must succeed: {:?}", edited.error);
	assert!(edited.edit_context_before.is_some(), "edit_context back-compat kept");
	let details = edited.details.expect("edit details");
	assert_eq!(details["path"], json!("src/a.txt"));
	assert_eq!(details["diff"], json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five"));
	assert_eq!(details["firstChangedLine"], json!(3));
}

#[tokio::test]
async fn execute_write_overwrite_attaches_numbered_diff_details() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	actor
		.workspace
		.write_text("src/a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n")
		.await
		.expect("seed");
	let written = actor
		.execute_tool(
			"write",
			&json!({"path": "src/a.txt", "content": "one\ntwo\nTHREE\nfour\nfive\nsix\n"}),
			&cancel,
		)
		.await
		.expect("write executes");
	assert!(written.ok, "write must succeed: {:?}", written.error);
	let details = written.details.expect("overwrite details");
	assert_eq!(details["path"], json!("src/a.txt"));
	assert_eq!(details["diff"], json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five"));
	assert_eq!(details["firstChangedLine"], json!(3));
}

#[tokio::test]
async fn execute_write_create_has_no_diff_details() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	let written = actor
		.execute_tool("write", &json!({"path": "src/new.txt", "content": "hello\n"}), &cancel)
		.await
		.expect("write executes");
	assert!(written.ok, "write must succeed: {:?}", written.error);
	assert!(
		written.details.is_none(),
		"create keeps the plain ok result (no pre content to diff): {:?}",
		written.details
	);
	assert_eq!(
		actor
			.workspace
			.read_text("src/new.txt", None, None)
			.await
			.expect("read back"),
		"hello\n"
	);
}

/// Workspace double that fails reads once a write has occurred,
/// verifying edit attaches its diff without relying on post-write reads.
struct FailPostWriteReadWorkspace {
	inner:   MemoryWorkspace,
	written: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl Workspace for FailPostWriteReadWorkspace {
	async fn read_text(
		&self,
		path: &str,
		offset: Option<i64>,
		limit: Option<usize>,
	) -> Result<String> {
		if self.written.load(std::sync::atomic::Ordering::SeqCst) {
			return Err(ApiError::internal("injected post-edit read failure"));
		}
		self.inner.read_text(path, offset, limit).await
	}

	async fn write_text(&self, path: &str, content: &str) -> Result<()> {
		self
			.written
			.store(true, std::sync::atomic::Ordering::SeqCst);
		self.inner.write_text(path, content).await
	}

	async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()> {
		self.inner.edit_text(path, old, new).await
	}
}

#[tokio::test]
async fn execute_edit_attaches_diff_when_post_read_fails() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	let mut files = HashMap::new();
	files.insert("src/a.txt".to_string(), "one\ntwo\nthree\nfour\nfive\nsix\n".to_string());
	actor.workspace = Arc::new(FailPostWriteReadWorkspace {
		inner:   MemoryWorkspace {
			files:          Mutex::new(files),
			external:       Vec::new(),
			write_failures: Arc::new(Mutex::new(std::collections::HashSet::new())),
			removed_files:  Arc::new(Mutex::new(Vec::new())),
		},
		written: std::sync::atomic::AtomicBool::new(false),
	});
	let edited = actor
		.execute_tool("edit", &json!({"path": "src/a.txt", "old": "three", "new": "THREE"}), &cancel)
		.await
		.expect("edit executes");
	assert!(edited.ok, "edit must succeed: {:?}", edited.error);
	let details = edited.details.expect("edit details despite failed re-read");
	assert_eq!(details["diff"], json!(" 1|one\n 2|two\n-3|three\n+3|THREE\n 4|four\n 5|five"));
	assert_eq!(details["firstChangedLine"], json!(3));
}

#[tokio::test]
async fn execute_edit_failure_has_no_diff_details() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	actor
		.workspace
		.write_text("src/a.txt", "one\n")
		.await
		.expect("seed");
	// Not-found `old`: the tool errors before any details are built, so
	// no ToolExecution (and no details.diff) is produced; the live
	// execute_call path converts this to a failed result with details None.
	let missing_old = actor
		.execute_tool("edit", &json!({"path": "src/a.txt", "old": "absent", "new": "x"}), &cancel)
		.await;
	assert!(missing_old.is_err(), "not-found old must fail without diff details");
	let missing_file = actor
		.execute_tool("edit", &json!({"path": "src/nope.txt", "old": "one", "new": "x"}), &cancel)
		.await;
	assert!(missing_file.is_err(), "missing file must fail without diff details");
}

#[tokio::test]
async fn ast_edit_stage_and_resolve_attach_numbered_diff_details() {
	let mut actor = test_actor(&[("src/main.rs", "fn main() { foo(1); }\nsecond\n")]);
	let (_tx, cancel) = watch::channel(false);
	actor
		.workspace
		.write_text("src/main.rs", "fn main() { foo(1); }\nsecond\n")
		.await
		.expect("seed");
	let preview = actor
		.execute_tool(
			"ast_edit",
			&json!({"ops": [{"pat": "foo(1)", "out": "bar(1)"}], "paths": ["src/main.rs"]}),
			&cancel,
		)
		.await
		.expect("ast_edit executes");
	assert!(preview.ok, "preview must succeed: {:?}", preview.error);
	let expected = "src/main.rs\n-1|fn main() { foo(1); }\n+1|fn main() { bar(1); }\n 2|second";
	let preview_details = preview.details.expect("preview details");
	assert_eq!(preview_details["diff"], json!(expected));
	assert_eq!(preview_details["totalReplacements"], json!(1));
	assert_eq!(preview_details["filesTouched"], json!(1));
	let applied = actor
		.execute_tool("write", &json!({"path": "xd://resolve", "content": "looks good"}), &cancel)
		.await
		.expect("resolve executes");
	assert!(applied.ok, "resolve must succeed: {:?}", applied.error);
	let applied_details = applied.details.expect("resolve details");
	assert_eq!(applied_details["diff"], json!(expected));
	assert_eq!(applied_details["applied"], json!(["src/main.rs"]));
}

#[test]
fn tool_result_data_without_details_still_deserializes() {
	let legacy: crate::domain::ToolResultData =
		serde_json::from_str(r#"{"call_id":"c1","ok":true,"content":"x","truncated":false}"#)
			.expect("legacy tool result");
	assert_eq!(legacy.details, None);
}

#[tokio::test]
async fn executed_tool_stamps_duration_ms_sequential_and_error_paths() {
	let mut actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	// Sequential Ok path: stamped around `tool.execute`.
	let executed = actor
		.execute_tool("write", &json!({"path": "a.txt", "content": "x"}), &cancel)
		.await
		.expect("write executes");
	assert!(executed.ok, "write must succeed: {:?}", executed.error);
	assert!(executed.duration_ms.is_some(), "executed tool must carry measured duration");
	// Error path: `tool.execute` returns `Err`, `execute_call` converts
	// it to a failed execution and stamps the dispatch elapsed.
	let call = ToolCall {
		id:                "c-err".to_string(),
		name:              "edit".to_string(),
		arguments:         json!({"path": "a.txt", "old": "absent", "new": "y"}),
		thought_signature: None,
	};
	let mut cancelled = false;
	let failed = actor
		.execute_call("t-test", &call, &cancel, &mut cancelled)
		.await
		.expect("execute_call returns a failed execution")
		.execution;
	assert!(!failed.ok);
	assert!(failed.duration_ms.is_some(), "error-path execution must carry duration");
}

#[test]
fn subset_registry_blocks_excluded_tool_at_depth0() {
	let mut actor = test_actor(&[("a.txt", "hi")]);
	actor.registry = Arc::new(
		crate::tools::shared_registry()
			.subset(&["read"])
			.expect("read-only subset"),
	);
	assert!(
		prepare_depth0_call(
			&actor.registry,
			"write",
			&json!({"path": "b.txt", "content": "x"}),
			&actor.config
		)
		.is_err(),
		"excluded tool cannot prepare at depth 0"
	);
	assert!(
		prepare_depth0_call(&actor.registry, "read", &json!({"path": "a.txt"}), &actor.config)
			.is_ok(),
		"included tool still prepares"
	);
}

#[tokio::test]
async fn subset_registry_blocks_excluded_tool_nested() {
	let mut actor = test_actor(&[("a.txt", "hi")]);
	actor.registry = Arc::new(
		crate::tools::shared_registry()
			.subset(&["read"])
			.expect("read-only subset"),
	);
	let (_tx, cancel) = watch::channel(false);
	let error = actor
		.execute_tool_inner("write", &json!({"path": "b.txt", "content": "x"}), &cancel, "")
		.await
		.expect_err("excluded tool must fail nested too");
	assert!(error.message.contains("unknown tool"), "nested exclusion error: {error:?}");
}

#[tokio::test]
async fn concurrent_read_only_run_stamps_duration_ms() {
	let actor = test_actor(&[]);
	let (_tx, cancel) = watch::channel(false);
	let calls = vec![
		(
			"g1".to_string(),
			prepare_depth0_call(
				&actor.registry,
				"glob",
				&json!({"pattern": "**/*.rs"}),
				&actor.config,
			)
			.expect("glob g1 prepares"),
		),
		(
			"g2".to_string(),
			prepare_depth0_call(
				&actor.registry,
				"glob",
				&json!({"pattern": "**/*.toml"}),
				&actor.config,
			)
			.expect("glob g2 prepares"),
		),
	];
	let call_count = calls.len();
	let (ctx, _buffer) = actor.make_tool_context(&cancel, None, "t-test");
	let executions = SessionActor::execute_read_only_run_concurrent(
		ctx,
		calls,
		&cancel,
		actor.config.max_concurrent_read_only_tools,
	)
	.await;
	assert_eq!(executions.len(), call_count);
	assert!(
		executions
			.iter()
			.all(|execution| execution.duration_ms.is_some()),
		"every concurrent execution must carry measured duration: {executions:?}"
	);
}
