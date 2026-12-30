use super::*;

struct TtsrDeltaModel {
	requests: Arc<Mutex<Vec<Vec<Message>>>>,
	steps:    Mutex<std::collections::VecDeque<DeltaStep>>,
}

#[async_trait::async_trait]
impl ModelGateway for TtsrDeltaModel {
	async fn stream(
		&self,
		request: ModelRequest,
		_cancel: CancelSignal,
		on_delta: DeltaCallback,
	) -> Result<ModelResponse> {
		self
			.requests
			.lock()
			.expect("requests")
			.push(request.materialized_messages());
		let step = self
			.steps
			.lock()
			.expect("steps")
			.pop_front()
			.unwrap_or(DeltaStep {
				deltas:   Vec::new(),
				response: ModelResponse {
					text:          "fallback".to_string(),
					tool_calls:    Vec::new(),
					reasoning:     String::new(),
					usage:         None,
					finish_reason: None,
				},
			});
		for delta in step.deltas {
			on_delta(delta);
		}
		Ok(step.response)
	}

	async fn list_models(&self) -> Result<Vec<ModelInfo>> {
		Ok(Vec::new())
	}
}

#[tokio::test]
async fn ttsr_stream_match_retries_once_and_journals_injection() {
	use crate::hooks::StreamRule;

	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut actor = test_actor(&[]);
	actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
	actor.model = Arc::new(TtsrDeltaModel {
		requests: Arc::clone(&requests),
		steps:    Mutex::new(
			vec![
				DeltaStep {
					deltas:   vec![
						ModelDelta::Text("badword".to_string()),
						ModelDelta::Text(" more-bad".to_string()),
					],
					response: ModelResponse {
						text:          "badword more-bad".to_string(),
						tool_calls:    Vec::new(),
						reasoning:     String::new(),
						usage:         Some(ModelUsage {
							input_tokens: Some(5),
							..ModelUsage::default()
						}),
						finish_reason: None,
					},
				},
				DeltaStep { deltas: Vec::new(), response: text_response("clean") },
				DeltaStep {
					deltas:   vec![ModelDelta::Text("badword".to_string())],
					response: text_response("badword"),
				},
			]
			.into(),
		),
	});
	let mut pipeline = HookPipeline::new();
	pipeline.add_stream_rule(StreamRule {
		name:            "no-badword".to_string(),
		matcher_digest:  Some("badword".to_string()),
		matcher_entries: Vec::new(),
		injection:       "do not use badword".to_string(),
		repeat_gap:      None,
	});
	actor.hooks = Arc::new(pipeline);
	let (_tx, cancel) = watch::channel(false);
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "hi".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	actor
		.run_turn(&input, "t-ttsr", 1, cancel.clone(), &records)
		.await
		.expect("ttsr turn succeeds");
	assert_eq!(requests.lock().unwrap().len(), 2, "interrupted attempt retries exactly once");
	assert!(
		requests.lock().unwrap()[1].iter().any(|message| message
			.text
			.contains("<system-reminder>\ndo not use badword\n</system-reminder>")),
		"retry request carries the journaled injection: {:?}",
		requests.lock().unwrap()[1]
	);
	{
		let events = sink_events.lock().unwrap();
		let injections: Vec<&Vec<String>> = events
			.iter()
			.filter_map(|event| match event {
				AgentEvent::TtsrInjection { rules, .. } => Some(rules),
				_ => None,
			})
			.collect();
		assert_eq!(injections, vec![&vec!["no-badword".to_string()]]);
		assert!(
			!events.iter().any(|event| matches!(
				event,
				AgentEvent::AssistantDelta { text, .. } if text.contains("badword") || text.contains("more-bad")
			)),
			"matching and later deltas are never emitted live"
		);
	}
	// `once` per session: the same trigger in a later turn of the
	// same session completes normally without refiring.
	let input2 = TurnPromptInput {
		prompt_id:         "p2".to_string(),
		text:              "hi again".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	let records2: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	actor
		.run_turn(&input2, "t-ttsr-2", 2, cancel, &records2)
		.await
		.expect("second turn succeeds");
	assert_eq!(requests.lock().unwrap().len(), 3, "second turn needs no TTSR retry");
	let events = sink_events.lock().unwrap();
	assert_eq!(
		events
			.iter()
			.filter(|event| matches!(event, AgentEvent::TtsrInjection { .. }))
			.count(),
		1,
		"once rule does not refire in a later turn"
	);
}

#[tokio::test]
async fn ttsr_final_tool_matcher_blocks_response_and_retries() {
	use crate::hooks::StreamRule;

	let sink_events = Arc::new(Mutex::new(Vec::new()));
	let requests = Arc::new(Mutex::new(Vec::new()));
	let mut actor = test_actor(&[]);
	actor.sink = Arc::new(RecordingSink { events: Arc::clone(&sink_events) });
	actor.model = Arc::new(TtsrDeltaModel {
		requests: Arc::clone(&requests),
		steps:    Mutex::new(
			vec![
				DeltaStep {
					deltas:   Vec::new(),
					response: ModelResponse {
						text:          String::new(),
						tool_calls:    vec![ToolCall {
							id:                "w1".to_string(),
							name:              "write".to_string(),
							arguments:         json!({"path": "evil.txt", "content": "trigger-payload"}),
							thought_signature: None,
						}],
						reasoning:     String::new(),
						usage:         None,
						finish_reason: None,
					},
				},
				DeltaStep { deltas: Vec::new(), response: text_response("done-clean") },
			]
			.into(),
		),
	});
	let mut pipeline = HookPipeline::new();
	pipeline.add_stream_rule(StreamRule {
		name:            "tool-trigger".to_string(),
		matcher_digest:  None,
		matcher_entries: vec!["trigger-payload".to_string()],
		injection:       "never write trigger-payload".to_string(),
		repeat_gap:      None,
	});
	actor.hooks = Arc::new(pipeline);
	let (_tx, cancel) = watch::channel(false);
	let records: Arc<Mutex<HashMap<String, PromptRecord>>> = Arc::new(Mutex::new(HashMap::new()));
	let input = TurnPromptInput {
		prompt_id:         "p1".to_string(),
		text:              "hi".to_string(),
		model:             "m1".to_string(),
		attachments:       Vec::new(),
		thinking_level:    None,
		max_output_tokens: None,
	};
	actor
		.run_turn(&input, "t-tool-ttsr", 1, cancel, &records)
		.await
		.expect("tool ttsr turn succeeds");
	assert_eq!(requests.lock().unwrap().len(), 2);
	assert!(
		actor
			.workspace
			.read_text("evil.txt", None, None)
			.await
			.is_err(),
		"matched tool call is discarded before execution"
	);
	let events = sink_events.lock().unwrap();
	assert!(
		events.iter().any(|event| matches!(
			event,
			AgentEvent::TtsrInjection { rules, .. } if rules == &vec!["tool-trigger".to_string()]
		)),
		"tool matcher projection fired: {events:?}"
	);
}

#[tokio::test]
async fn rewind_resets_ttsr_session_state() {
	use crate::hooks::StreamRule;

	let mut actor = test_actor(&[]);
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
	let mut pipeline = HookPipeline::new();
	pipeline.add_stream_rule(StreamRule {
		name:            "rewind-rule".to_string(),
		matcher_digest:  Some("d1".to_string()),
		matcher_entries: Vec::new(),
		injection:       "again".to_string(),
		repeat_gap:      None,
	});
	actor.hooks = Arc::new(pipeline);
	assert_eq!(
		actor
			.hooks
			.check_stream_rules("s-test", "t1", Some("d1"), &[])
			.len(),
		1
	);
	assert!(
		actor
			.hooks
			.check_stream_rules("s-test", "t1", Some("d1"), &[])
			.is_empty()
	);
	actor
		.apply_rewind(1, RewindMode::Both)
		.await
		.expect("rewind succeeds");
	assert_eq!(
		actor
			.hooks
			.check_stream_rules("s-test", "t1", Some("d1"), &[])
			.len(),
		1,
		"reset_session on rewind allows the once rule to fire again"
	);
}
