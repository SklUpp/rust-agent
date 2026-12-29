use std::sync::atomic::Ordering;

use super::{builders::*, harness::*, *};

#[tokio::test]
async fn compaction_at_threshold_journals_once_and_keeps_tail() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let big = "x".repeat(4000);
	let history = vec![
		Message::user(big.clone()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("second ask".to_string()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("third ask".to_string()),
		Message::assistant("third answer".to_string(), Vec::new()),
	];
	let mut actor = SessionActor::new(
		"s-test".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: Arc::clone(&writer_events), seq: 10 }),
		history_entries(history, &[1, 2, 3, 4, 5, 6]),
		HashMap::new(),
		Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) }),
		Vec::new(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(std::collections::VecDeque::from([ModelResponse {
				text:          "## Goals\nship the thing".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			}])),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		"test".to_string(),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch { files: Mutex::new(HashMap::new()) }),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	);
	let (_cancel_tx, cancel_rx) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel_rx, 400)
		.await;
	let journaled = writer_events.lock().expect("writer");
	assert_eq!(journaled.len(), 1);
	match &journaled[0].kind {
		EventKind::ContextCompacted {
			compacted_until_seq,
			tokens_before,
			tokens_after,
			summary,
			..
		} => {
			assert_eq!(*compacted_until_seq, 2);
			assert_eq!(*tokens_before, 900);
			// tokens_after includes the 400 system-block tokens
			// passed in plus the summary + kept tail estimates.
			assert!(*tokens_after >= 400, "tokens_after={tokens_after}");
			assert!(summary.contains("ship the thing"));
		},
		other => panic!("expected compaction event, got {other:?}"),
	}
	drop(journaled);
	assert_eq!(actor.history.len(), 5);
	assert!(actor.history[0].message.text.contains("ship the thing"));
	assert_eq!(actor.history[1].message.text, "second ask");
	// Compaction summary parents to the cut seq; kept tail rows
	// keep their folded linear parents.
	assert_eq!(actor.history[0].parent_seq, Some(2));
	assert_eq!(actor.history[1].parent_seq, Some(2));
	assert_eq!(actor.history[2].parent_seq, Some(3));
	assert_eq!(actor.history[1].seq, 3);
	// Second trigger over the same crossing is a no-op (anti-loop:
	// only the framed summary precedes the next user boundary).
	actor.last_context =
		Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) });
	actor
		.maybe_compact_history("m1", "test-turn", &cancel_rx, 0)
		.await;
	assert_eq!(writer_events.lock().expect("writer").len(), 1);
}

#[tokio::test]
async fn compaction_empty_summary_journals_billed_usage_only() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let big = "x".repeat(4000);
	let history = vec![
		Message::user(big.clone()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("second ask".to_string()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("third ask".to_string()),
		Message::assistant("third answer".to_string(), Vec::new()),
	];
	let mut actor = SessionActor::new(
		"s-test".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: Arc::clone(&writer_events), seq: 10 }),
		history_entries(history, &[1, 2, 3, 4, 5, 6]),
		HashMap::new(),
		Some(ContextUsage { used_tokens: 900, window: Some(1000), percent: Some(90) }),
		Vec::new(),
		Arc::new(ScriptedModel {
			responses: Mutex::new(std::collections::VecDeque::from([ModelResponse {
				text:          "   ".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         Some(ModelUsage {
					input_tokens: Some(120),
					output_tokens: Some(30),
					..ModelUsage::default()
				}),
				finish_reason: None,
			}])),
			requests:  Arc::new(Mutex::new(Vec::new())),
			recorded:  Arc::new(Mutex::new(Vec::new())),
			script:    Mutex::new(std::collections::VecDeque::new()),
		}),
		Arc::new(MemoryWorkspace::default()),
		"test".to_string(),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch { files: Mutex::new(HashMap::new()) }),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	);
	let (_cancel_tx, cancel_rx) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel_rx, 0)
		.await;
	let journaled = writer_events.lock().expect("writer");
	assert_eq!(journaled.len(), 1);
	match &journaled[0].kind {
		EventKind::AssistantMessage { turn_id, data } => {
			assert_eq!(turn_id, "test-turn");
			assert!(data.synthetic);
			let usage = data.usage.as_ref().expect("billed usage journaled");
			assert_eq!(usage.input_tokens, Some(120));
			assert_eq!(usage.output_tokens, Some(30));
		},
		other => panic!("expected synthetic usage row, got {other:?}"),
	}
	drop(journaled);
	// History untouched: no summary folded in.
	assert_eq!(actor.history.len(), 6);
	assert_eq!(actor.history[0].message.text, big);
	assert_eq!(actor.history[0].parent_seq, None);
	assert_eq!(actor.history[1].parent_seq, Some(1));
}

#[tokio::test]
async fn compaction_uses_fast_model_and_caps_output() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(Vec::new()));
	let model: Arc<dyn ModelGateway> = Arc::new(CompactionScriptModel {
		calls:    Arc::clone(&calls),
		outcomes: Mutex::new(
			vec![Ok(ModelResponse {
				text:          "fast summary".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			})]
			.into(),
		),
	});
	let config = EngineConfig { fast_model: Some("fast-m".to_string()), ..EngineConfig::default() };
	let mut actor = compaction_test_actor(model, config, Arc::clone(&writer_events));
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	let calls = calls.lock().unwrap();
	assert_eq!(calls.len(), 1);
	assert_eq!(calls[0].0, "fast-m", "summarizer uses fast_model");
	assert_eq!(calls[0].1, Some(4096), "explicit summarizer output cap");
	drop(calls);
	let journaled = writer_events.lock().unwrap();
	assert!(matches!(
		&journaled[0].kind,
		EventKind::ContextCompacted { model: Some(model), summary, .. }
			if model == "m1" && summary == "fast summary"
	));
	drop(journaled);
	assert!(!actor.compaction_in_flight.load(Ordering::SeqCst), "guard released after compaction");
}

#[tokio::test]
async fn compaction_context_overflow_halves_and_retries() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(Vec::new()));
	let model: Arc<dyn ModelGateway> = Arc::new(CompactionScriptModel {
		calls:    Arc::clone(&calls),
		outcomes: Mutex::new(
			vec![
				Err(ApiError::new(ErrorCode::ContextOverflow, "too large")),
				Ok(ModelResponse {
					text:          "recovered".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				}),
			]
			.into(),
		),
	});
	let mut actor = compaction_test_actor(
		model,
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::clone(&writer_events),
	);
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	let calls = calls.lock().unwrap();
	assert_eq!(calls.len(), 2, "overflow retries once then succeeds");
	assert!(calls[1].2.len() < calls[0].2.len(), "halved input is shorter");
	assert!(calls[1].2.contains("xxxx"), "fresh tail kept after halving");
	drop(calls);
	let journaled = writer_events.lock().unwrap();
	assert!(matches!(
		&journaled[0].kind,
		EventKind::ContextCompacted { summary, model: Some(model), .. }
			if summary == "recovered" && model == "m1"
	));
}

#[tokio::test]
async fn compaction_overflow_exhausted_sets_cooldown() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(Vec::new()));
	let model: Arc<dyn ModelGateway> = Arc::new(CompactionScriptModel {
		calls:    Arc::clone(&calls),
		outcomes: Mutex::new(
			vec![
				Err(ApiError::new(ErrorCode::ContextOverflow, "too large")),
				Err(ApiError::new(ErrorCode::ContextOverflow, "still too large")),
				Err(ApiError::new(ErrorCode::ContextOverflow, "still too large")),
			]
			.into(),
		),
	});
	let mut actor = compaction_test_actor(
		model,
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::clone(&writer_events),
	);
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	assert_eq!(calls.lock().unwrap().len(), 3, "initial call plus two bounded retries");
	assert!(writer_events.lock().unwrap().is_empty(), "no compaction journaled");
	assert!(actor.compaction_cooldown_until.is_some(), "exhausted retry sets cooldown");
	assert!(!actor.compaction_in_flight.load(Ordering::SeqCst));
	// Cooldown suppresses an immediate re-trigger: no further calls.
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	assert_eq!(calls.lock().unwrap().len(), 3);
}
