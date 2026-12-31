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
		Some(ContextUsage {
			used_tokens:       900,
			window:            Some(1000),
			percent:           Some(90),
			input_limit:       None,
			max_output_tokens: None,
			breakdown:         None,
		}),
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
	actor.last_context = Some(ContextUsage {
		used_tokens:       900,
		window:            Some(1000),
		percent:           Some(90),
		input_limit:       None,
		max_output_tokens: None,
		breakdown:         None,
	});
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
		Some(ContextUsage {
			used_tokens:       900,
			window:            Some(1000),
			percent:           Some(90),
			input_limit:       None,
			max_output_tokens: None,
			breakdown:         None,
		}),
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
async fn compaction_output_cap_uses_configured_value() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let calls = Arc::new(Mutex::new(Vec::new()));
	let model: Arc<dyn ModelGateway> = Arc::new(CompactionScriptModel {
		calls:    Arc::clone(&calls),
		outcomes: Mutex::new(
			vec![Ok(ModelResponse {
				text:          "configured summary".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			})]
			.into(),
		),
	});
	let mut config = EngineConfig::default();
	config.app_config.compaction_max_output_tokens = 8192;
	let mut actor = compaction_test_actor(model, config, Arc::clone(&writer_events));
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	let calls = calls.lock().unwrap();
	assert_eq!(calls.len(), 1);
	assert_eq!(calls[0].1, Some(8192), "configured summarizer output cap");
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

/// Builds a history large enough for a forced compaction cut with an
/// 8000-token window (keep-recent budget 2000) while leaving
/// `last_context` at 6% (below the 85% threshold).
fn reactive_overflow_actor(
	model: Arc<ScriptedModel>,
	writer_events: Arc<Mutex<Vec<JournalEvent>>>,
) -> SessionActor {
	let big = "x".repeat(8000);
	let history = vec![
		Message::user(big.clone()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("second ask".to_string()),
		Message::assistant(big, Vec::new()),
		Message::user("third ask".to_string()),
		Message::assistant("third answer".to_string(), Vec::new()),
	];
	SessionActor::new(
		"s-reactive".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: writer_events, seq: 10 }),
		history_entries(history, &[1, 2, 3, 4, 5, 6]),
		HashMap::new(),
		Some(ContextUsage {
			used_tokens:       500,
			window:            Some(8000),
			percent:           Some(6),
			input_limit:       None,
			max_output_tokens: None,
			breakdown:         None,
		}),
		Vec::new(),
		model,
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
	)
}

#[tokio::test]
async fn reactive_context_overflow_compacts_once_and_retries() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let recorded = Arc::new(Mutex::new(Vec::new()));
	let model = Arc::new(ScriptedModel {
		responses: Mutex::new(std::collections::VecDeque::new()),
		requests:  Arc::clone(&requests),
		recorded:  Arc::clone(&recorded),
		script:    Mutex::new(std::collections::VecDeque::from([
			ScriptStep::FailBefore(ApiError::new(
				ErrorCode::ContextOverflow,
				"maximum context length is 128000 tokens",
			)),
			ScriptStep::Deltas {
				deltas:   Vec::new(),
				response: ModelResponse {
					text:          "## Goals\nreactive summary".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				},
			},
			ScriptStep::Deltas {
				deltas:   vec![ModelDelta::Text("recovered".to_string())],
				response: ModelResponse {
					text:          "recovered".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				},
			},
		])),
	});
	let mut actor = reactive_overflow_actor(model, Arc::clone(&writer_events));
	let (_tx, cancel) = watch::channel(false);
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "continue".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	actor
		.run_turn(&input, "t-reactive", 1, cancel, &records)
		.await
		.expect("turn completes after reactive compaction");
	// Initial rejected call + summarizer call + retried step.
	assert_eq!(requests.lock().expect("requests").len(), 3);
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 3);
	assert_eq!(
		recorded[1].max_output_tokens,
		Some(4096),
		"second call is the bounded compaction summarizer"
	);
	assert!(
		recorded[2]
			.messages
			.iter()
			.any(|message| message.text.contains("reactive summary")),
		"retried request carries the compacted summary: {:?}",
		recorded[2].messages
	);
	assert!(recorded[2].messages.len() < recorded[0].messages.len(), "history shrank");
	let journaled = writer_events.lock().expect("writer");
	assert!(
		journaled.iter().any(|event| matches!(
			&event.kind,
			EventKind::ContextCompacted { summary, .. } if summary == "## Goals\nreactive summary"
		)),
		"compaction journaled: {journaled:?}"
	);
	assert!(
		journaled.iter().any(|event| matches!(
			&event.kind,
			EventKind::AssistantMessage { data, .. } if data.text == "recovered"
		)),
		"retried response journaled: {journaled:?}"
	);
}

#[tokio::test]
async fn reactive_context_overflow_does_not_retry_after_emitted_delta() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let model = Arc::new(ScriptedModel {
		responses: Mutex::new(std::collections::VecDeque::new()),
		requests:  Arc::clone(&requests),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::from([ScriptStep::FailAfter {
			deltas: vec![ModelDelta::Text("partial".to_string())],
			error:  ApiError::new(ErrorCode::ContextOverflow, "maximum context length exceeded"),
		}])),
	});
	let mut actor = reactive_overflow_actor(model, Arc::clone(&writer_events));
	let (_tx, cancel) = watch::channel(false);
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "continue".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	actor
		.run_turn(&input, "t-emitted", 1, cancel, &records)
		.await
		.expect("failed turn is journaled, not returned as an error");
	assert_eq!(requests.lock().expect("requests").len(), 1, "emitted delta vetoes retry");
	let journaled = writer_events.lock().expect("writer");
	assert!(
		!journaled
			.iter()
			.any(|event| matches!(event.kind, EventKind::ContextCompacted { .. })),
		"no compaction after committed delta: {journaled:?}"
	);
	assert!(
		journaled.iter().any(|event| matches!(
			&event.kind,
			EventKind::TurnFinished { data, .. }
				if data.status == TurnStatus::Failed
					&& data.error.as_ref().is_some_and(|error| error.code == ErrorCode::ContextOverflow)
		)),
		"turn fails with the overflow error: {journaled:?}"
	);
}

#[tokio::test]
async fn reactive_context_overflow_after_thinking_only_delta_bypasses_retry_and_compacts() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let model = Arc::new(ScriptedModel {
		responses: Mutex::new(std::collections::VecDeque::new()),
		requests:  Arc::clone(&requests),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::from([
			ScriptStep::FailAfter {
				deltas: vec![ModelDelta::Reasoning("plan".to_string())],
				error:  ApiError::new(ErrorCode::ContextOverflow, "maximum context length exceeded"),
			},
			ScriptStep::Deltas {
				deltas:   Vec::new(),
				response: ModelResponse {
					text:          "## Goals\nreactive summary".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				},
			},
			ScriptStep::FailBefore(ApiError::new(ErrorCode::ContextOverflow, "still too large")),
		])),
	});
	let mut actor = reactive_overflow_actor(model, Arc::clone(&writer_events));
	let (_tx, cancel) = watch::channel(false);
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "continue".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	actor
		.run_turn(&input, "t-overflow-thinking", 1, cancel, &records)
		.await
		.expect("failed turn is journaled, not returned as an error");
	assert_eq!(
		requests.lock().expect("requests").len(),
		3,
		"overflow bypasses stream retries: reject + summarizer + retried step"
	);
	let journaled = writer_events.lock().expect("writer");
	assert!(
		journaled.iter().any(|event| matches!(
			&event.kind,
			EventKind::ContextCompacted { summary, .. } if summary.contains("reactive summary")
		)),
		"compaction journaled after thinking-only overflow: {journaled:?}"
	);
	let stale: Vec<&str> = journaled
		.iter()
		.filter_map(|event| match &event.kind {
			EventKind::AssistantMessage { data, .. } if data.reasoning.contains("plan") => {
				Some(data.reasoning.as_str())
			},
			_ => None,
		})
		.collect();
	assert!(stale.is_empty(), "overflow attempt's uncommitted reasoning must be cleared: {stale:?}");
}

fn manual_compact_test_actor(
	writer_events: Arc<Mutex<Vec<JournalEvent>>>,
	context: Option<ContextUsage>,
) -> SessionActor {
	let big = "x".repeat(4000);
	let history = vec![
		Message::user(big.clone()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("second ask".to_string()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("third ask".to_string()),
		Message::assistant("third answer".to_string(), Vec::new()),
	];
	SessionActor::new(
		"s-test".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: writer_events, seq: 10 }),
		history_entries(history, &[1, 2, 3, 4, 5, 6]),
		HashMap::new(),
		context,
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
	)
}

#[tokio::test]
async fn input_limit_usable_cap_triggers_before_percent_window() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	// 950/2000 = 47.5% — below the 85% window trigger (1700), but the
	// usable cap is 1000 - min(20_000, 100) = 900 <= 950.
	let context = ContextUsage {
		used_tokens:       950,
		window:            Some(2000),
		percent:           Some(47),
		input_limit:       Some(1000),
		max_output_tokens: Some(100),
		breakdown:         None,
	};
	let mut actor = manual_compact_test_actor(Arc::clone(&writer_events), Some(context));
	let (_cancel_tx, cancel_rx) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel_rx, 0)
		.await;
	let journaled = writer_events.lock().expect("writer");
	assert_eq!(journaled.len(), 1, "usable-cap hit must compact: {journaled:?}");
	assert!(matches!(journaled[0].kind, EventKind::ContextCompacted { .. }));
}

#[tokio::test]
async fn input_limit_absent_keeps_percent_trigger_only() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let context = ContextUsage {
		used_tokens:       950,
		window:            Some(2000),
		percent:           Some(47),
		input_limit:       None,
		max_output_tokens: None,
		breakdown:         None,
	};
	let mut actor = manual_compact_test_actor(Arc::clone(&writer_events), Some(context));
	let (_cancel_tx, cancel_rx) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel_rx, 0)
		.await;
	assert!(
		writer_events.lock().expect("writer").is_empty(),
		"47.5% of the window stays below the percent trigger"
	);
}

#[tokio::test]
async fn superseded_read_results_collapse_only_in_summarizer_input() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let read_call = |id: &str, path: &str| ToolCall {
		id:                id.to_string(),
		name:              "read".to_string(),
		arguments:         json!({"path": path}),
		thought_signature: None,
	};
	let assistant = |text: &str, calls: Vec<ToolCall>| Message {
		tool_calls: calls,
		..Message::assistant(text.to_string(), Vec::new())
	};
	let big = |marker: &str| format!("{marker}{}", "x".repeat(4000));
	let history = vec![
		Message::user("first ask".to_string()),
		assistant("", vec![read_call("c1", "a.txt")]),
		Message::tool("c1".to_string(), big("OLD-A-CONTENT")),
		Message::user("second ask".to_string()),
		assistant("", vec![read_call("c2", "a.txt")]),
		Message::tool("c2".to_string(), big("NEW-A-CONTENT")),
		Message::user("third ask".to_string()),
		assistant("", vec![read_call("c3", "b.txt")]),
		Message::tool("c3".to_string(), big("B-CONTENT")),
		assistant("", vec![ToolCall {
			id:                "c4".to_string(),
			name:              "todo".to_string(),
			arguments:         json!({"op": "list"}),
			thought_signature: None,
		}]),
		Message::tool("c4".to_string(), big("TODO-STATE")),
		Message::user("fourth ask".to_string()),
		Message::assistant("tail answer".to_string(), Vec::new()),
	];
	let model = Arc::new(ScriptedModel {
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
	});
	let recorded = Arc::clone(&model.recorded);
	let mut actor = SessionActor::new(
		"s-test".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: Arc::clone(&writer_events), seq: 20 }),
		history_entries(history, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]),
		HashMap::new(),
		Some(ContextUsage {
			used_tokens:       900,
			window:            Some(1000),
			percent:           Some(90),
			input_limit:       None,
			max_output_tokens: None,
			breakdown:         None,
		}),
		Vec::new(),
		model,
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
	// Journal gained exactly the compaction event — the pre-pass is
	// projection-only and never rewrites recorded history.
	let journaled = writer_events.lock().expect("writer");
	assert_eq!(journaled.len(), 1, "only the compaction event is journaled: {journaled:?}");
	assert!(matches!(journaled[0].kind, EventKind::ContextCompacted { .. }));
	drop(journaled);
	let recorded = recorded.lock().expect("recorded");
	assert_eq!(recorded.len(), 1, "one summarizer request");
	let summarizer_text = recorded[0]
		.messages
		.iter()
		.map(|message| message.text.as_str())
		.collect::<Vec<_>>()
		.join("\n");
	assert!(
		summarizer_text.contains("[Superseded by a newer read of this file]"),
		"superseded read collapses to the marker: {summarizer_text}"
	);
	assert!(!summarizer_text.contains("OLD-A-CONTENT"), "stale copy dropped: {summarizer_text}");
	assert!(summarizer_text.contains("NEW-A-CONTENT"), "newest read kept: {summarizer_text}");
	// The other read and the todo output sit in the kept tail: never
	// part of the summarizer prefix, so the pre-pass cannot touch them.
	assert!(!summarizer_text.contains("B-CONTENT"), "tail read not summarized: {summarizer_text}");
	assert!(
		actor
			.history
			.iter()
			.any(|entry| entry.message.text.contains("B-CONTENT")),
		"tail read survives compaction in history"
	);
	assert!(
		actor
			.history
			.iter()
			.any(|entry| entry.message.text.contains("TODO-STATE")),
		"todo output survives compaction in history"
	);
}

#[test]
fn superseded_read_walk_branches() {
	fn read_pair(id: &str, arguments: serde_json::Value, result: &str) -> (Message, Message) {
		(
			Message {
				tool_calls: vec![ToolCall {
					id: id.to_string(),
					name: "read".to_string(),
					arguments,
					thought_signature: None,
				}],
				..Message::assistant(String::new(), Vec::new())
			},
			Message::tool(id.to_string(), result.to_string()),
		)
	}
	fn superseded(messages: Vec<Message>) -> std::collections::HashSet<usize> {
		let count = messages.len();
		let seqs: Vec<u64> = (1..=u64::try_from(count).expect("count")).collect();
		let entries = history_entries(messages, &seqs.iter().copied().collect::<Vec<_>>());
		crate::compaction::superseded_read_results(&entries)
	}
	// (a) Distinct numeric offsets are distinct slices: neither is
	// superseded by the other.
	let (a1, r1) = read_pair("c1", json!({"path": "a.txt", "offset": 1}), "slice one");
	let (a2, r2) = read_pair("c2", json!({"path": "a.txt", "offset": 500}), "slice two");
	assert!(superseded(vec![a1, r1, a2, r2]).is_empty(), "distinct offsets survive");
	// (b) A newer failure never hides an older success.
	let (a1, r1) = read_pair("c1", json!({"path": "a.txt"}), "good content");
	let (a2, r2) = read_pair("c2", json!({"path": "a.txt"}), "Error (io): gone");
	assert!(superseded(vec![a1, r1, a2, r2]).is_empty(), "older success survives newer failure");
	// (c) A newer failure supersedes an older failure (result index 1).
	let (a1, r1) = read_pair("c1", json!({"path": "a.txt"}), "Error (io): gone");
	let (a2, r2) = read_pair("c2", json!({"path": "a.txt"}), "Error (io): still gone");
	assert_eq!(superseded(vec![a1, r1, a2, r2]), std::collections::HashSet::from([1]));
	// (d) `./a.txt` and `a.txt` normalize to the same target.
	let (a1, r1) = read_pair("c1", json!({"path": "./a.txt"}), "old");
	let (a2, r2) = read_pair("c2", json!({"path": "a.txt"}), "new");
	assert_eq!(superseded(vec![a1, r1, a2, r2]), std::collections::HashSet::from([1]));
}

#[tokio::test]
async fn manual_compact_journals_and_rejects_parallel_call() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let context = ContextUsage {
		used_tokens:       900,
		window:            Some(1000),
		percent:           Some(90),
		input_limit:       None,
		max_output_tokens: None,
		breakdown:         None,
	};
	let mut actor = manual_compact_test_actor(Arc::clone(&writer_events), Some(context));
	actor.compaction_in_flight.store(true, Ordering::SeqCst);
	let rejected = actor.manual_compact(Some("m1")).await;
	assert!(
		matches!(&rejected, Err(error) if error.message.contains("already in progress")),
		"parallel manual compaction must be rejected: {rejected:?}"
	);
	actor.compaction_in_flight.store(false, Ordering::SeqCst);
	assert_eq!(
		actor
			.manual_compact(Some("m1"))
			.await
			.expect("manual compact"),
		true
	);
	let journaled = writer_events.lock().expect("writer");
	assert_eq!(journaled.len(), 1, "manual compaction journals once: {journaled:?}");
	assert!(matches!(journaled[0].kind, EventKind::ContextCompacted { .. }));
}
