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

#[derive(Default)]
struct PinRecordingStore {
	puts:   Mutex<Vec<(String, bool, usize)>>,
	unpins: Mutex<Vec<String>>,
	next:   std::sync::atomic::AtomicU64,
}

#[async_trait::async_trait]
impl crate::ports::ArtifactStore for PinRecordingStore {
	async fn put(
		&self,
		_session_id: &str,
		bytes: &[u8],
		meta: &crate::ports::ArtifactMeta,
		_cancel: CancelSignal,
	) -> Result<crate::ports::ArtifactRef> {
		self
			.puts
			.lock()
			.expect("puts")
			.push((meta.content_type.clone(), meta.pin, bytes.len()));
		let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
		Ok(crate::ports::ArtifactRef {
			id:           id.to_string(),
			size:         bytes.len() as u64,
			content_type: meta.content_type.clone(),
		})
	}

	async fn resolve(&self, _session_id: &str, _id: &str) -> Result<crate::ports::ResolvedArtifact> {
		Err(ApiError::new(ErrorCode::Unavailable, "resolve unused"))
	}

	async fn read_ranges(
		&self,
		_session_id: &str,
		_id: &str,
		_ranges: &[crate::ports::LineRange],
		_raw: bool,
		_cancel: CancelSignal,
	) -> Result<crate::ports::ReadRangesResult> {
		Err(ApiError::new(ErrorCode::Unavailable, "read_ranges unused"))
	}

	async fn unpin(&self, _session_id: &str, artifact_id: &str) {
		self
			.unpins
			.lock()
			.expect("unpins")
			.push(artifact_id.to_string());
	}
}

#[allow(clippy::too_many_arguments)]
fn actor_from_history(
	history: Vec<Message>,
	seqs: &[u64],
	context: Option<ContextUsage>,
	model: Arc<dyn ModelGateway>,
	config: EngineConfig,
	writer_events: Arc<Mutex<Vec<JournalEvent>>>,
) -> SessionActor {
	SessionActor::new(
		"s-test".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: writer_events, seq: 10 }),
		history_entries(history, seqs),
		HashMap::new(),
		context,
		Vec::new(),
		model,
		Arc::new(MemoryWorkspace::default()),
		"test".to_string(),
		Arc::new(MemoryShell),
		Arc::new(MemoryFileSearch { files: Mutex::new(HashMap::new()) }),
		Arc::new(AllowPolicy),
		Arc::new(AllowApproval),
		Arc::new(RecordingSink { events: Arc::new(Mutex::new(Vec::new())) }),
		config,
		Arc::new(std::sync::RwLock::new(HashMap::new())),
		Arc::new(Mutex::new(None)),
		crate::tools::shared_registry_arc(),
	)
}

fn mask_history(tool_chars: usize) -> Vec<Message> {
	vec![
		Message::user("first ask"),
		Message {
			reasoning: "old-think".to_string(),
			tool_calls: vec![ToolCall {
				id:                "c1".to_string(),
				name:              "bash".to_string(),
				arguments:         json!({"command": "ls"}),
				thought_signature: Some("sig-old".to_string()),
			}],
			..Message::assistant("run ls", Vec::new())
		},
		Message::tool("c1", "x".repeat(tool_chars)),
		Message::user("second ask"),
		Message::assistant("tail answer".to_string(), Vec::new()),
	]
}

fn mask_context(used_tokens: u64) -> Option<ContextUsage> {
	Some(ContextUsage {
		used_tokens,
		window: Some(1000),
		percent: Some(90),
		input_limit: None,
		max_output_tokens: None,
		breakdown: None,
	})
}

fn mask_config() -> EngineConfig {
	let mut config = EngineConfig { system_prompt: String::new(), ..EngineConfig::default() };
	config.app_config.compaction_shake_min_tool_tokens = 10;
	config.app_config.compaction_keep_recent_tokens = 1;
	config
}

fn summary_response() -> ModelResponse {
	ModelResponse {
		text:          "summary".to_string(),
		tool_calls:    Vec::new(),
		reasoning:     String::new(),
		usage:         None,
		finish_reason: None,
	}
}

#[tokio::test]
async fn context_masked_spills_pinned_artifact_and_skips_summary_below_threshold() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(PinRecordingStore::default());
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel::with_script(Vec::new()));
	let mut actor = actor_from_history(
		mask_history(4000),
		&[1, 2, 3, 4, 5],
		mask_context(900),
		model,
		mask_config(),
		Arc::clone(&writer_events),
	);
	actor.artifact_store = store.clone();
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	let journaled = writer_events.lock().expect("writer");
	assert_eq!(journaled.len(), 1, "only the mask is journaled: {journaled:?}");
	match &journaled[0].kind {
		EventKind::ContextMasked {
			masked_until_seq,
			masked_results,
			tokens_before,
			tokens_after,
			model,
		} => {
			assert_eq!(*masked_until_seq, 3);
			assert_eq!(masked_results.len(), 1);
			assert_eq!(masked_results[0].call_id, "c1");
			assert_eq!(masked_results[0].artifact_ref, "artifact://1");
			assert_eq!(masked_results[0].original_bytes, 4000);
			assert_eq!(*tokens_before, 900);
			// Local bytes/4 estimate exceeds provider tokens for this
			// history; savings scale proportionally instead of saturating
			// `tokens_after` to zero.
			assert!(
				*tokens_after > 0 && *tokens_after < *tokens_before,
				"tokens_after={tokens_after} must stay proportional"
			);
			assert_eq!(model.as_deref(), Some("m1"));
		},
		other => panic!("expected ContextMasked, got {other:?}"),
	}
	drop(journaled);
	let puts = store.puts.lock().expect("puts");
	assert_eq!(puts.len(), 1);
	assert!(puts[0].1, "masked artifact spill must set pin=true");
	assert_eq!(puts[0].2, 4000);
	drop(puts);
	// Live fold replaced the heavy result and cleared reasoning/signature on
	// the completed assistant turn.
	assert!(
		actor.history[2]
			.message
			.text
			.starts_with("[tool output masked:")
	);
	assert!(actor.history[2].message.text.contains("artifact://1"));
	assert!(actor.history[1].message.reasoning.is_empty());
	assert!(
		actor.history[1].message.tool_calls[0]
			.thought_signature
			.is_none()
	);
}

#[tokio::test]
async fn context_masked_economy_gate_skips_mask_below_ten_percent() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(PinRecordingStore::default());
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel {
		responses: Mutex::new(std::collections::VecDeque::from([summary_response()])),
		requests:  Arc::new(Mutex::new(Vec::new())),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
	});
	let mut actor = actor_from_history(
		mask_history(600),
		&[1, 2, 3, 4, 5],
		mask_context(2000),
		model,
		mask_config(),
		Arc::clone(&writer_events),
	);
	actor.artifact_store = store.clone();
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	let journaled = writer_events.lock().expect("writer");
	assert_eq!(journaled.len(), 1, "{journaled:?}");
	assert!(
		matches!(journaled[0].kind, EventKind::ContextCompacted { .. }),
		"<10% economy skips ContextMasked directly to ContextCompacted: {journaled:?}"
	);
	assert!(store.puts.lock().expect("puts").is_empty(), "no spill when mask skipped");
}

#[tokio::test]
async fn context_masked_above_ten_percent_spills_then_compacts_with_artifact_index() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(PinRecordingStore::default());
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel {
		responses: Mutex::new(std::collections::VecDeque::from([summary_response()])),
		requests:  Arc::new(Mutex::new(Vec::new())),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
	});
	let mut actor = actor_from_history(
		mask_history(2800),
		&[1, 2, 3, 4, 5],
		mask_context(5000),
		model,
		mask_config(),
		Arc::clone(&writer_events),
	);
	actor.artifact_store = store.clone();
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	let journaled = writer_events.lock().expect("writer");
	assert_eq!(journaled.len(), 2, "mask then summary compaction: {journaled:?}");
	assert!(matches!(journaled[0].kind, EventKind::ContextMasked { .. }));
	match &journaled[1].kind {
		EventKind::ContextCompacted { summary, tokens_before, .. } => {
			assert!(summary.contains("artifact://1"), "summary artifact index: {summary}");
			assert!(*tokens_before < 5000, "stage 2 sees post-mask tokens: {tokens_before}");
		},
		other => panic!("expected ContextCompacted, got {other:?}"),
	}
	let tool_seq = match &journaled[0].kind {
		EventKind::ContextMasked { masked_results, .. } => masked_results[0].tool_seq,
		other => panic!("expected ContextMasked, got {other:?}"),
	};
	drop(journaled);
	// The summary references `artifact://1`, so its pin survives the
	// Stage-2 fold with its original tool seq (a later rewind between the
	// tool result and the summary must still retain it).
	assert!(
		store.unpins.lock().expect("unpins").is_empty(),
		"summary-referenced artifact must stay pinned"
	);
	assert_eq!(actor.masked_artifacts, vec![(tool_seq, "1".to_string())]);
}

#[tokio::test]
async fn context_compacted_releases_only_unreferenced_masked_pins() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(PinRecordingStore::default());
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel::with_script(Vec::new()));
	let mut actor =
		actor_from_history(Vec::new(), &[], None, model, mask_config(), Arc::clone(&writer_events));
	actor.artifact_store = store.clone();
	actor.seed_masked_artifacts(&[
		JournalEvent {
			seq:      3,
			event_id: "ev-3".to_string(),
			ts:       3,
			kind:     EventKind::ContextMasked {
				masked_until_seq: 3,
				masked_results:   vec![crate::domain::MaskedToolRef {
					call_id:        "c1".to_string(),
					tool_seq:       3,
					artifact_ref:   "artifact://1".to_string(),
					original_bytes: 10,
				}],
				tokens_before:    100,
				tokens_after:     20,
				model:            Some("m1".to_string()),
			},
		},
		JournalEvent {
			seq:      4,
			event_id: "ev-4".to_string(),
			ts:       4,
			kind:     EventKind::ContextCompacted {
				summary:             "summary with artifact://1".to_string(),
				compacted_until_seq: 3,
				tokens_before:       100,
				tokens_after:        30,
				model:               Some("m1".to_string()),
				usage:               None,
			},
		},
	]);
	assert_eq!(actor.masked_artifacts, vec![(3, "1".to_string())]);
	assert!(store.unpins.lock().expect("unpins").is_empty(), "seed never unpins");
	// A later summary that drops the reference releases the pin once.
	actor
		.append_event(EventKind::ContextCompacted {
			summary:             "summary without references".to_string(),
			compacted_until_seq: 4,
			tokens_before:       100,
			tokens_after:        20,
			model:               Some("m1".to_string()),
			usage:               None,
		})
		.await
		.expect("append compacted");
	assert!(actor.masked_artifacts.is_empty());
	assert_eq!(*store.unpins.lock().expect("unpins"), vec!["1".to_string()]);
}

#[tokio::test]
async fn seed_masked_artifacts_replays_compaction_prunes_without_unpin() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let store = Arc::new(PinRecordingStore::default());
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel::with_script(Vec::new()));
	let mut actor =
		actor_from_history(Vec::new(), &[], None, model, mask_config(), Arc::clone(&writer_events));
	actor.artifact_store = store.clone();
	let mask = JournalEvent {
		seq:      3,
		event_id: "ev-3".to_string(),
		ts:       3,
		kind:     EventKind::ContextMasked {
			masked_until_seq: 3,
			masked_results:   vec![
				crate::domain::MaskedToolRef {
					call_id:        "c1".to_string(),
					tool_seq:       3,
					artifact_ref:   "artifact://1".to_string(),
					original_bytes: 10,
				},
				crate::domain::MaskedToolRef {
					call_id:        "c2".to_string(),
					tool_seq:       3,
					artifact_ref:   "artifact://2".to_string(),
					original_bytes: 10,
				},
			],
			tokens_before:    100,
			tokens_after:     20,
			model:            Some("m1".to_string()),
		},
	};
	let compaction = JournalEvent {
		seq:      4,
		event_id: "ev-4".to_string(),
		ts:       4,
		kind:     EventKind::ContextCompacted {
			summary:             "keeps artifact://2 only".to_string(),
			compacted_until_seq: 3,
			tokens_before:       100,
			tokens_after:        30,
			model:               Some("m1".to_string()),
			usage:               None,
		},
	};
	actor.seed_masked_artifacts_with_fork(&[mask.clone(), compaction.clone()], Some(4));
	assert_eq!(actor.masked_artifacts, vec![(3, "2".to_string())]);
	assert!(store.unpins.lock().expect("unpins").is_empty(), "seed never unpins");
	// A real fork journal carries the copied prefix at/below the boundary
	// followed by the child's own events above it; both halves replay.
	actor.masked_artifacts.clear();
	actor.seed_masked_artifacts_with_fork(&[mask, compaction], Some(2));
	assert_eq!(
		actor.masked_artifacts,
		vec![(3, "2".to_string())],
		"post-fork events must replay instead of leaking pins"
	);
}

#[tokio::test]
async fn rewind_between_tool_and_summary_keeps_summary_referenced_pin() {
	use crate::domain::{AssistantMessageData, MaskedToolRef, ToolResultData, UserMessageData};
	let event = |seq: u64, kind: EventKind| JournalEvent {
		seq,
		event_id: format!("ev-{seq}"),
		ts: seq,
		kind,
	};
	let events = vec![
		event(1, EventKind::UserMessage {
			turn_id: "t0".to_string(),
			data:    UserMessageData {
				text:        "turn0".to_string(),
				prompt_id:   None,
				attachments: Vec::new(),
			},
		}),
		event(2, EventKind::AssistantMessage {
			turn_id: "t0".to_string(),
			data:    AssistantMessageData {
				text:       "run".to_string(),
				tool_calls: vec![ToolCall {
					id:                "c1".to_string(),
					name:              "bash".to_string(),
					arguments:         json!({"command": "ls"}),
					thought_signature: None,
				}],
				reasoning:  String::new(),
				usage:      None,
				model:      Some("m".to_string()),
				synthetic:  false,
				step_index: 0,
			},
		}),
		event(3, EventKind::ToolResult {
			turn_id: "t0".to_string(),
			data:    ToolResultData {
				call_id:             "c1".to_string(),
				name:                Some("bash".to_string()),
				ok:                  true,
				content:             Some("ORIGINAL".to_string()),
				error:               None,
				truncated:           false,
				external_content:    false,
				edit_context_before: None,
				edit_context_after:  None,
				details:             None,
				duration_ms:         None,
				step_index:          0,
			},
		}),
		event(4, EventKind::ContextMasked {
			masked_until_seq: 3,
			masked_results:   vec![MaskedToolRef {
				call_id:        "c1".to_string(),
				tool_seq:       3,
				artifact_ref:   "artifact://7".to_string(),
				original_bytes: 8,
			}],
			tokens_before:    900,
			tokens_after:     100,
			model:            Some("m".to_string()),
		}),
		event(5, EventKind::UserMessage {
			turn_id: "t1".to_string(),
			data:    UserMessageData {
				text:        "turn1".to_string(),
				prompt_id:   None,
				attachments: Vec::new(),
			},
		}),
		event(6, EventKind::ContextCompacted {
			summary:             "summary with artifact://7".to_string(),
			compacted_until_seq: 4,
			tokens_before:       100,
			tokens_after:        30,
			model:               Some("m".to_string()),
			usage:               None,
		}),
	];
	let writer_events = Arc::new(Mutex::new(events.clone()));
	let store = Arc::new(PinRecordingStore::default());
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel::with_script(Vec::new()));
	let mut actor = actor_from_history(
		Vec::new(),
		&[],
		None,
		model,
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::clone(&writer_events),
	);
	actor.artifact_store = store.clone();
	actor.seed_masked_artifacts(&events);
	assert_eq!(actor.masked_artifacts, vec![(3, "7".to_string())]);
	// Rewinding to the user message between the masked tool result (seq 3)
	// and the summary (seq 6) drops the summary compaction but keeps the
	// mask stub, so its pin must remain while tracked at tool_seq 3 (< 5).
	actor
		.apply_rewind(5, RewindMode::ChatOnly)
		.await
		.expect("rewind");
	assert_eq!(actor.masked_artifacts, vec![(3, "7".to_string())]);
	assert!(
		store.unpins.lock().expect("unpins").is_empty(),
		"pin for surviving mask must not release early"
	);
}

#[tokio::test]
async fn turn_accumulator_ignores_compaction_model() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel::with_script(Vec::new()));
	let mut actor = actor_from_history(
		Vec::new(),
		&[],
		None,
		model,
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::clone(&writer_events),
	);
	actor
		.append_event(EventKind::UserMessage {
			turn_id: "t1".to_string(),
			data:    UserMessageData {
				text:        "hello".to_string(),
				prompt_id:   None,
				attachments: Vec::new(),
			},
		})
		.await
		.expect("user");
	actor
		.append_event(EventKind::AssistantMessage {
			turn_id: "t1".to_string(),
			data:    AssistantMessageData {
				text:       "answer".to_string(),
				tool_calls: Vec::new(),
				reasoning:  String::new(),
				usage:      None,
				model:      Some("turn-model".to_string()),
				synthetic:  false,
				step_index: 0,
			},
		})
		.await
		.expect("assistant");
	actor
		.append_event(EventKind::ContextCompacted {
			summary:             "summary".to_string(),
			compacted_until_seq: 1,
			tokens_before:       100,
			tokens_after:        40,
			model:               Some("summarizer-model".to_string()),
			usage:               Some(ModelUsage { input_tokens: Some(1), ..ModelUsage::default() }),
		})
		.await
		.expect("compacted");
	actor
		.finish_turn("t1", TurnStatus::Completed, None, None)
		.await
		.expect("finish");
	let journaled = writer_events.lock().expect("writer");
	let EventKind::TurnFinished { data: TurnFinishedData { summary: Some(summary), .. }, .. } =
		&journaled.last().expect("finished event").kind
	else {
		panic!("expected turn.finished with summary: {journaled:?}");
	};
	assert_eq!(
		summary.model.as_deref(),
		Some("turn-model"),
		"compaction summarizer model must not replace the turn model"
	);
}

#[tokio::test]
async fn compaction_progress_guard_sets_cooldown_on_no_progress() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel {
		responses: Mutex::new(std::collections::VecDeque::from([
			summary_response(),
			summary_response(),
		])),
		requests:  Arc::new(Mutex::new(Vec::new())),
		recorded:  Arc::new(Mutex::new(Vec::new())),
		script:    Mutex::new(std::collections::VecDeque::new()),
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
	assert_eq!(writer_events.lock().expect("writer").len(), 1);
	assert!(
		actor.compaction_cooldown_until.is_some(),
		"insufficient shrink must arm the progress-guard cooldown"
	);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	assert_eq!(
		writer_events.lock().expect("writer").len(),
		1,
		"progress-guard cooldown prevents repeated compaction loop"
	);
}

#[tokio::test]
async fn compaction_413_headroom_guard_caps_retry_input() {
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
	let mut config = EngineConfig { system_prompt: String::new(), ..EngineConfig::default() };
	config.app_config.compaction_max_output_tokens = 500;
	config.app_config.compaction_http413_headroom_percent = 10;
	let big = "x".repeat(4000);
	let history = vec![
		Message::user(big.clone()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("second ask".to_string()),
		Message::assistant(big.clone(), Vec::new()),
		Message::user("third ask".to_string()),
		Message::assistant("third answer".to_string(), Vec::new()),
	];
	let actor_context = Some(ContextUsage {
		used_tokens:       900,
		window:            Some(1000),
		percent:           Some(90),
		input_limit:       None,
		max_output_tokens: None,
		breakdown:         None,
	});
	let mut actor = actor_from_history(
		history,
		&[1, 2, 3, 4, 5, 6],
		actor_context,
		model,
		config,
		Arc::clone(&writer_events),
	);
	let (_tx, cancel) = watch::channel(false);
	actor
		.maybe_compact_history("m1", "test-turn", &cancel, 0)
		.await;
	let calls = calls.lock().expect("calls");
	assert_eq!(calls.len(), 2, "overflow retried once");
	assert_eq!(calls[1].1, Some(500), "configured summarizer output cap");
	assert!(
		calls[1].2.len() <= calls[0].2.len(),
		"headroom cap keeps retry input bounded: {} vs {}",
		calls[1].2.len(),
		calls[0].2.len()
	);
	assert!(
		crate::ports::estimate_text_tokens(&calls[1].2) < 1000,
		"headroom guard leaves room under the window: {} chars",
		calls[1].2.len()
	);
}

fn signature_history() -> Vec<Message> {
	vec![
		Message::user("old ask"),
		Message {
			reasoning: "old-think".to_string(),
			tool_calls: vec![ToolCall {
				id:                "c-old".to_string(),
				name:              "bash".to_string(),
				arguments:         json!({"command": "ls"}),
				thought_signature: Some("sig-old".to_string()),
			}],
			..Message::assistant("old answer", Vec::new())
		},
		Message::tool("c-old", "ok"),
	]
}

async fn run_signature_recovery_case(message: &str) -> (usize, Vec<Message>, Vec<JournalEvent>) {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let model = Arc::new(ScriptedModel::with_script(vec![
		ScriptStep::FailBefore(ApiError::invalid_request(message)),
		ScriptStep::Deltas {
			deltas:   Vec::new(),
			response: ModelResponse {
				text:          "recovered".to_string(),
				tool_calls:    Vec::new(),
				reasoning:     String::new(),
				usage:         None,
				finish_reason: None,
			},
		},
	]));
	let recorded = Arc::clone(&model.recorded);
	let mut actor = actor_from_history(
		signature_history(),
		&[1, 2, 3],
		None,
		model,
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		Arc::clone(&writer_events),
	);
	let (_tx, cancel) = watch::channel(false);
	let records = Arc::new(Mutex::new(HashMap::new()));
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "continue".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	actor
		.run_turn(&input, "t1", 4, cancel, &records)
		.await
		.expect("turn returns");
	let recorded = recorded.lock().expect("recorded").clone();
	let events = writer_events.lock().expect("writer").clone();
	(
		recorded.len(),
		recorded
			.last()
			.map(|r| r.messages.clone())
			.unwrap_or_default(),
		events,
	)
}

#[tokio::test]
async fn one_shot_signature_recovery_anthropic_and_gemini_clear_history_only() {
	for message in [
		"Invalid `signature` in `thinking block`",
		"invalid thought signature",
		"corrupted `thought signature`",
		"signature bound to a different conversation",
	] {
		let (requests, last_messages, events) = run_signature_recovery_case(message).await;
		assert_eq!(requests, 2, "one-shot recovery retries once for {message}");
		let assistant = last_messages
			.iter()
			.find(|m| m.role == MessageRole::Assistant && !m.tool_calls.is_empty())
			.expect("historical assistant in retry request");
		assert!(assistant.reasoning.is_empty(), "historical reasoning cleared for {message}");
		assert!(
			assistant
				.tool_calls
				.iter()
				.all(|call| call.thought_signature.is_none()),
			"historical signatures cleared for {message}"
		);
		assert!(
			events
				.iter()
				.all(|event| !matches!(event.kind, EventKind::ToolResult { .. })),
			"recovery does not mutate the journal: {events:?}"
		);
	}
}

#[tokio::test]
async fn signature_recovery_skips_missing_and_expected_thinking_errors() {
	for message in
		["missing thought_signature in functionCall", "expected thinking block before tool call"]
	{
		let (requests, _messages, _events) = run_signature_recovery_case(message).await;
		assert_eq!(requests, 1, "missing/expected signature error is never retried: {message}");
	}
}

#[tokio::test]
async fn signature_clearing_never_touches_current_turn() {
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let mut history = signature_history();
	history.push(Message {
		reasoning: "current-think".to_string(),
		tool_calls: vec![ToolCall {
			id:                "c-current".to_string(),
			name:              "bash".to_string(),
			arguments:         json!({"command": "pwd"}),
			thought_signature: Some("sig-current".to_string()),
		}],
		..Message::assistant("current answer", Vec::new())
	});
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel::with_script(Vec::new()));
	let mut actor = actor_from_history(
		history,
		&[1, 2, 3, 4],
		None,
		model,
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		writer_events,
	);
	// Current turn starts at user_seq 4, so only seq < 4 (the historical
	// assistant at seq 2) is cleared; the current-turn row at seq 4 stays.
	let cleared = actor.clear_historical_reasoning_and_signatures(4);
	assert_eq!(cleared, 1);
	let historical = actor.history.iter().find(|e| e.seq == 2).expect("hist");
	assert!(historical.message.reasoning.is_empty());
	assert!(historical.message.tool_calls[0].thought_signature.is_none());
	let current = actor.history.iter().find(|e| e.seq == 4).expect("current");
	assert_eq!(current.message.reasoning, "current-think");
	assert_eq!(current.message.tool_calls[0].thought_signature.as_deref(), Some("sig-current"));
}

#[tokio::test]
async fn rewind_across_context_masked_restores_originals() {
	use crate::domain::{AssistantMessageData, MaskedToolRef, ToolResultData, UserMessageData};
	let event = |seq: u64, kind: EventKind| JournalEvent {
		seq,
		event_id: format!("ev-{seq}"),
		ts: seq * 100,
		kind,
	};
	let events = vec![
		event(1, EventKind::UserMessage {
			turn_id: "t0".to_string(),
			data:    UserMessageData {
				text:        "turn0".to_string(),
				prompt_id:   None,
				attachments: Vec::new(),
			},
		}),
		event(2, EventKind::AssistantMessage {
			turn_id: "t0".to_string(),
			data:    AssistantMessageData {
				text:       "run".to_string(),
				tool_calls: vec![ToolCall {
					id:                "c1".to_string(),
					name:              "bash".to_string(),
					arguments:         json!({"command": "ls"}),
					thought_signature: Some("sig-old".to_string()),
				}],
				reasoning:  "old-think".to_string(),
				usage:      None,
				model:      Some("m".to_string()),
				synthetic:  false,
				step_index: 0,
			},
		}),
		event(3, EventKind::ToolResult {
			turn_id: "t0".to_string(),
			data:    ToolResultData {
				call_id:             "c1".to_string(),
				name:                Some("bash".to_string()),
				ok:                  true,
				content:             Some("ORIGINAL".to_string()),
				error:               None,
				truncated:           false,
				external_content:    false,
				edit_context_before: None,
				edit_context_after:  None,
				details:             None,
				duration_ms:         None,
				step_index:          0,
			},
		}),
		event(4, EventKind::UserMessage {
			turn_id: "t1".to_string(),
			data:    UserMessageData {
				text:        "turn1".to_string(),
				prompt_id:   None,
				attachments: Vec::new(),
			},
		}),
		event(5, EventKind::ContextMasked {
			masked_until_seq: 3,
			masked_results:   vec![MaskedToolRef {
				call_id:        "c1".to_string(),
				tool_seq:       3,
				artifact_ref:   "artifact://7".to_string(),
				original_bytes: 8,
			}],
			tokens_before:    900,
			tokens_after:     100,
			model:            Some("m".to_string()),
		}),
		event(6, EventKind::AssistantMessage {
			turn_id: "t1".to_string(),
			data:    AssistantMessageData {
				text:       "after".to_string(),
				tool_calls: Vec::new(),
				reasoning:  "after-think".to_string(),
				usage:      None,
				model:      Some("m".to_string()),
				synthetic:  false,
				step_index: 0,
			},
		}),
	];
	let folded = crate::ports::history_snapshot_from_events(&events);
	let writer_events = Arc::new(Mutex::new(events));
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel::with_script(Vec::new()));
	let mut actor = SessionActor::new(
		"s-rewind-mask".to_string(),
		TEST_SESSION_CREATED_AT,
		Box::new(MemoryWriter { events: Arc::clone(&writer_events), seq: 6 }),
		folded.entries,
		folded.prompt_records,
		None,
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
	// Folded live state is masked/cleared.
	assert!(
		actor
			.history
			.iter()
			.any(|entry| entry.message.text.contains("artifact://7"))
	);
	assert!(
		actor
			.history
			.iter()
			.any(|entry| entry.seq == 2 && entry.message.reasoning.is_empty())
	);
	// Rewinding to user turn1 (seq 4) drops the ContextMasked event (seq 5)
	// and replays the unmasked originals from the truncated journal.
	actor
		.apply_rewind(4, RewindMode::ChatOnly)
		.await
		.expect("rewind");
	let tool = actor
		.history
		.iter()
		.find(|entry| entry.seq == 3)
		.expect("tool entry");
	assert_eq!(tool.message.text, "ORIGINAL");
	let assistant = actor
		.history
		.iter()
		.find(|entry| entry.seq == 2)
		.expect("assistant entry");
	assert_eq!(assistant.message.reasoning, "old-think");
	assert_eq!(assistant.message.tool_calls[0].thought_signature.as_deref(), Some("sig-old"));
	assert!(
		actor
			.history
			.iter()
			.all(|entry| !entry.message.text.contains("artifact://7")),
		"rewind restored masked output"
	);
}

#[tokio::test]
async fn at_compaction_boundary_refreshes_new_compaction_keys() {
	use crate::config::AppConfig;
	let writer_events = Arc::new(Mutex::new(Vec::new()));
	let model: Arc<dyn ModelGateway> = Arc::new(ScriptedModel::with_script(Vec::new()));
	let mut actor = actor_from_history(
		Vec::new(),
		&[],
		None,
		model,
		EngineConfig { system_prompt: String::new(), ..EngineConfig::default() },
		writer_events,
	);
	let live = Arc::clone(&actor.config.live_config);
	let mut pending = AppConfig::default();
	pending.compaction_shake_enabled = false;
	pending.compaction_shake_min_tool_tokens = 500;
	pending.compaction_progress_guard_percent = 55;
	pending.compaction_http413_headroom_percent = 25;
	*live.write().expect("live") = pending;
	// Before the boundary the latched snapshot is unchanged.
	assert!(actor.latched.compaction_shake_enabled);
	assert_eq!(actor.latched.compaction_progress_guard_percent, 80);
	actor
		.append_event(EventKind::ContextCompacted {
			summary:             "summary".to_string(),
			compacted_until_seq: 0,
			tokens_before:       10,
			tokens_after:        5,
			model:               Some("m".to_string()),
			usage:               None,
		})
		.await
		.expect("append compacted");
	assert!(!actor.latched.compaction_shake_enabled);
	assert_eq!(actor.latched.compaction_shake_min_tool_tokens, 500);
	assert_eq!(actor.latched.compaction_progress_guard_percent, 55);
	assert_eq!(actor.latched.compaction_http413_headroom_percent, 25);
}
