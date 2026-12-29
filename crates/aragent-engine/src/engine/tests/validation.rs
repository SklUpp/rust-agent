use serde_json::json;

use super::*;

#[test]
fn followup_queue_cap_drops_newest_beyond_eight() {
	assert_eq!(MAX_PENDING_FOLLOWUPS, 8);
	let queue = Mutex::new(std::collections::VecDeque::new());
	let accepted: Vec<bool> = (0..10)
		.map(|index| {
			try_enqueue_followup(&queue, QueuedPrompt {
				input:   TurnPromptInput {
					prompt_id:         format!("p{index}"),
					text:              format!("text {index}"),
					model:             "m".to_string(),
					attachments:       Vec::new(),
					thinking_level:    None,
					max_output_tokens: None,
				},
				turn_id: format!("t{index}"),
			})
		})
		.collect();
	assert_eq!(accepted, vec![true, true, true, true, true, true, true, true, false, false]);
	let locked = queue.lock().expect("queue lock");
	let ids: Vec<&str> = locked
		.iter()
		.map(|queued| queued.input.prompt_id.as_str())
		.collect();
	assert_eq!(ids, vec!["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7"]);
}
#[test]
fn validate_prompt_thinking_level_and_max_output_boundaries() {
	fn input(thinking_level: Option<String>, max_output_tokens: Option<u64>) -> TurnPromptInput {
		TurnPromptInput {
			prompt_id: "p1".to_string(),
			text: "hi".to_string(),
			model: "m".to_string(),
			attachments: Vec::new(),
			thinking_level,
			max_output_tokens,
		}
	}
	// `None`/`None` accepted (legacy frames); nonzero max accepted.
	let mut none_input = input(None, None);
	assert!(validate_prompt(&mut none_input, 1024).is_ok());
	assert_eq!(none_input.thinking_level, None);
	assert!(validate_prompt(&mut input(Some("high".to_string()), Some(1)), 1024).is_ok());
	// Trimmed form is what gets stored (and later sent).
	let mut padded = input(Some("  high  ".to_string()), Some(42));
	assert!(validate_prompt(&mut padded, 1024).is_ok());
	assert_eq!(padded.thinking_level.as_deref(), Some("high"));
	assert_eq!(padded.max_output_tokens, Some(42));
	// Empty / whitespace-only after trim rejected as invalid_request.
	for level in ["", "   ", "\t\n"] {
		let error = validate_prompt(&mut input(Some(level.to_string()), None), 1024)
			.expect_err("empty thinking_level must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest, "{level:?}: {error:?}");
	}
	// 64 chars accepted (char count, not bytes: 64 two-byte chars pass);
	// 65 chars rejected.
	assert!(validate_prompt(&mut input(Some("a".repeat(64)), None), 1024).is_ok());
	assert!(validate_prompt(&mut input(Some("\u{00e9}".repeat(64)), None), 1024).is_ok());
	let error = validate_prompt(&mut input(Some("a".repeat(65)), None), 1024)
		.expect_err("65-char thinking_level must fail");
	assert_eq!(error.code, ErrorCode::InvalidRequest, "{error:?}");
	// Control characters anywhere in the trimmed value rejected.
	for level in ["a\nb", "a\tb", "a\u{7}b", "a\u{1f}b"] {
		let error = validate_prompt(&mut input(Some(level.to_string()), None), 1024)
			.expect_err("control char in thinking_level must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest, "{level:?}: {error:?}");
	}
	// Zero max rejected; the rest of the prompt is unaffected.
	let error = validate_prompt(&mut input(None, Some(0)), 1024)
		.expect_err("zero max_output_tokens must fail");
	assert_eq!(error.code, ErrorCode::InvalidRequest, "{error:?}");
	assert!(validate_prompt(&mut input(None, Some(u64::MAX)), 1024).is_ok());
}

#[test]
fn queued_prompt_preserves_per_prompt_model_fields() {
	let queue = Mutex::new(std::collections::VecDeque::new());
	let accepted = try_enqueue_followup(&queue, QueuedPrompt {
		input:   TurnPromptInput {
			prompt_id:         "p-steer".to_string(),
			text:              "second".to_string(),
			model:             "m2".to_string(),
			attachments:       Vec::new(),
			thinking_level:    Some("high".to_string()),
			max_output_tokens: Some(99),
		},
		turn_id: "t-steer".to_string(),
	});
	assert!(accepted);
	let mut locked = queue.lock().expect("queue lock");
	let queued = locked.pop_front().expect("queued prompt");
	assert_eq!(queued.input.thinking_level.as_deref(), Some("high"));
	assert_eq!(queued.input.max_output_tokens, Some(99));
	assert_eq!(queued.input.model, "m2");
}
#[test]
fn tool_argument_validation_rejects_unknown_and_malformed_args() {
	let config = EngineConfig::default();
	assert!(validate_tool_arguments("read", &json!({"path": "a"}), &config).is_ok());
	assert!(validate_tool_arguments("read", &json!({}), &config).is_err());
	assert!(
		validate_tool_arguments("read", &json!({"path": "a", "unknown": true}), &config).is_err()
	);
	assert!(validate_tool_arguments("read", &json!({"path": "a", "limit": 0}), &config).is_err());
	assert!(validate_tool_arguments("read", &json!({"path": "a", "limit": 2.0}), &config).is_ok());
	assert!(validate_tool_arguments("write", &json!({"path": "a"}), &config).is_err());
	assert!(validate_tool_arguments("bash", &json!({"command": "printf hi"}), &config).is_ok());
	assert!(validate_tool_arguments("unknown", &json!({}), &config).is_err());
	// Search-slice tools: valid shapes pass, malformed ones are rejected.
	assert!(validate_tool_arguments("glob", &json!({"pattern": "**/*.rs"}), &config).is_ok());
	assert!(validate_tool_arguments("glob", &json!({}), &config).is_err());
	assert!(validate_tool_arguments("glob", &json!({"pattern": " ", "limit": 0}), &config).is_err());
	assert!(
		validate_tool_arguments("glob", &json!({"pattern": "x", "hidden": "yes"}), &config).is_err()
	);
	assert!(
		validate_tool_arguments(
			"grep",
			&json!({"pattern": "foo", "case": false, "context": 2, "skip": 1}),
			&config
		)
		.is_ok()
	);
	assert!(
		validate_tool_arguments("grep", &json!({"pattern": "foo", "limit": 0}), &config).is_ok()
	);
	assert!(
		validate_tool_arguments("grep", &json!({"pattern": "foo", "bogus": 1}), &config).is_err()
	);
	assert!(
		validate_tool_arguments("ast_grep", &json!({"pat": "foo($X)", "skip": 1}), &config).is_ok()
	);
	assert!(validate_tool_arguments("ast_grep", &json!({"pat": "  "}), &config).is_err());
	assert!(validate_tool_arguments("ast_grep", &json!({"pat": "x", "skip": -1}), &config).is_err());
	assert!(
		validate_tool_arguments(
			"todo",
			&json!({"op": "init", "list": [{"phase": "P", "items": ["a"]}]}),
			&config
		)
		.is_ok()
	);
	assert!(validate_tool_arguments("todo", &json!({"op": "bogus"}), &config).is_err());
	assert!(validate_tool_arguments("todo", &json!({"op": "init", "items": [1]}), &config).is_err());
	assert!(
		validate_tool_arguments("todo", &json!({"op": "init", "list": [{"phase": "P"}]}), &config)
			.is_err()
	);
	assert!(validate_tool_arguments("todo", &json!({"op": "view"}), &config).is_ok());
	assert!(validate_tool_arguments("think", &json!({"thoughts": "draft"}), &config).is_ok());
	assert!(validate_tool_arguments("think", &json!({}), &config).is_err());
	assert!(
		validate_tool_arguments("think", &json!({"thoughts": "x", "extra": true}), &config).is_err()
	);
	// Slice-2 validation.
	assert!(validate_tool_arguments("web_search", &json!({"query": "rust"}), &config).is_ok());
	assert!(validate_tool_arguments("web_search", &json!({"query": "  "}), &config).is_err());
	assert!(
		validate_tool_arguments("web_search", &json!({"query": "x", "recency": "hour"}), &config)
			.is_err()
	);
	assert!(
		validate_tool_arguments("web_search", &json!({"query": "x", "bogus": 1}), &config).is_err()
	);
	let ask_args = json!({"questions": [{"id": "q1", "question": "Pick?", "options": [{"label": "A"}, {"label": "B"}]}]});
	assert!(validate_tool_arguments("ask", &ask_args, &config).is_ok());
	assert!(validate_tool_arguments("ask", &json!({"questions": []}), &config).is_err());
	assert!(
		validate_tool_arguments(
			"ask",
			&json!({"questions": [{"id": "q1", "question": "Pick?", "options": [{"label": "Other (type your own)"}]}]}),
			&config
		)
		.is_err()
	);
	// Optionless (free-text) questions are valid; duplicate
	// question ids are not.
	assert!(
		validate_tool_arguments(
			"ask",
			&json!({"questions": [{"id": "q1", "question": "Pick?", "options": []}]}),
			&config
		)
		.is_ok()
	);
	assert!(
		validate_tool_arguments(
			"ask",
			&json!({"questions": [
				{"id": "q1", "question": "Pick?", "options": [{"label": "A"}]},
				{"id": "q1", "question": "Again?", "options": [{"label": "B"}]}
			]}),
			&config
		)
		.is_err()
	);
	assert!(
		validate_tool_arguments(
			"ast_edit",
			&json!({"ops": [{"pat": "a", "out": "b"}], "paths": ["src"]}),
			&config
		)
		.is_ok()
	);
	assert!(
		validate_tool_arguments(
			"ast_edit",
			&json!({"ops": [{"pat": "a", "out": "b"}, {"pat": "a", "out": "c"}], "paths": ["src"]}),
			&config
		)
		.is_err()
	);
	assert!(
		validate_tool_arguments("ast_edit", &json!({"ops": [], "paths": ["src"]}), &config).is_err()
	);
	assert!(
		validate_tool_arguments("eval", &json!({"language": "py", "code": "1+1"}), &config).is_ok()
	);
	assert!(
		validate_tool_arguments("eval", &json!({"language": "js", "code": "1+1"}), &config).is_err()
	);
	assert!(validate_tool_arguments("eval", &json!({"code": "1+1"}), &config).is_err());
	assert!(
		validate_tool_arguments("eval", &json!({"language": "py", "code": "x", "bogus": 1}), &config)
			.is_err()
	);
	// Batch A parity: bash cwd accepted, pty/async true explicitly rejected.
	assert!(
		validate_tool_arguments("bash", &json!({"command": "pwd", "cwd": "sub"}), &config).is_ok()
	);
	assert!(
		validate_tool_arguments("bash", &json!({"command": "pwd", "cwd": "  "}), &config).is_err()
	);
	assert!(
		validate_tool_arguments("bash", &json!({"command": "pwd", "pty": false}), &config).is_ok()
	);
	assert!(
		validate_tool_arguments("bash", &json!({"command": "pwd", "pty": true}), &config)
			.expect_err("pty rejected")
			.message
			.contains("pty")
	);
	assert!(
		validate_tool_arguments("bash", &json!({"command": "pwd", "async": true}), &config)
			.expect_err("async rejected")
			.message
			.contains("async")
	);
	// Batch A parity: web_search OMP aliases accepted.
	assert!(
		validate_tool_arguments(
			"web_search",
			&json!({"query": "rust", "max_tokens": 100, "num_search_results": 3}),
			&config
		)
		.is_ok()
	);
	// Batch A parity: stray empty items on todo view tolerated (todo.ts:83-86).
	assert!(validate_tool_arguments("todo", &json!({"op": "view", "items": []}), &config).is_ok());
	assert!(
		validate_tool_arguments("todo", &json!({"op": "append", "items": []}), &config).is_err()
	);
	assert!(
		validate_tool_arguments(
			"eval",
			&json!({"language": "py", "code": "x", "timeout": 0}),
			&config
		)
		.is_ok()
	);
	// PR 2.3 D6: apply_patch canonical {input} + permanent
	// {patch} alias through the depth-0 dispatcher — exactly
	// one key (both, even equal, is an error), no unknowns,
	// size-capped; edit {input} validates syntactically (the
	// Hashline mode gate is an execute-time setting check).
	let patch = "*** Begin Patch\n*** Add File: a.txt\n+x\n*** End Patch";
	assert!(validate_tool_arguments("apply_patch", &json!({"input": patch}), &config).is_ok());
	assert!(validate_tool_arguments("apply_patch", &json!({"patch": patch}), &config).is_ok());
	assert!(
		validate_tool_arguments("apply_patch", &json!({"input": patch, "patch": patch}), &config)
			.is_err()
	);
	assert!(validate_tool_arguments("apply_patch", &json!({}), &config).is_err());
	assert!(
		validate_tool_arguments("apply_patch", &json!({"input": patch, "bogus": 1}), &config)
			.is_err()
	);
	assert!(
		validate_tool_arguments("edit", &json!({"input": "[a.txt#AB12]\nPUT 1.=1:\n+x\n"}), &config)
			.is_ok()
	);
}

#[test]
fn edit_context_extracts_three_lines_and_extends_closing_brackets() {
	let text = "zero\none\ntwo\nthree\nOLD\nfive\nsix\nseven\neight";
	let (before, after) = edit_context(text, "OLD");
	assert_eq!(before.as_deref(), Some("one\ntwo\nthree"));
	assert_eq!(after.as_deref(), Some("five\nsix\nseven"));

	let closing =
		"head1\nhead2\nhead3\nOLD\nafter1\nafter2\nafter3\n}\n]\n);\n;\n,\nafter_extra_stop\n}";
	let (before, after) = edit_context(closing, "OLD");
	assert_eq!(before.as_deref(), Some("head1\nhead2\nhead3"));
	assert_eq!(after.as_deref(), Some("after1\nafter2\nafter3\n}\n]\n);\n;"));

	let stopped = "first\nOLD\na\nb\nc\nnot-closing\n}";
	let (before, after) = edit_context(stopped, "OLD");
	assert_eq!(before.as_deref(), Some("first"));
	assert_eq!(after.as_deref(), Some("a\nb\nc"));

	let crlf = "one\r\nOLD\r\ntwo\r\n";
	let (before, after) = edit_context(crlf, "OLD");
	assert_eq!(before.as_deref(), Some("one"));
	assert_eq!(after.as_deref(), Some("two"));

	let multiline = "a\nold1\nold2\nb\n";
	let (before, after) = edit_context(multiline, "old1\nold2\n");
	assert_eq!(before.as_deref(), Some("a"));
	assert_eq!(after.as_deref(), Some("b"));

	let (before, after) = edit_context("OLD\nlast", "OLD");
	assert!(before.is_none());
	assert_eq!(after.as_deref(), Some("last"));

	let (before, after) = edit_context("first\nOLD", "OLD");
	assert_eq!(before.as_deref(), Some("first"));
	assert!(after.is_none());
}
