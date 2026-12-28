use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_bool, optional_str, required_nonempty_str, truncate_text},
	details::{AskDetails, to_value},
	domain::{ApiError, AskAnswer, AskOption, AskQuestion, Result},
	ports::{AskOutcome, AskPrompt, Tool, ToolContext, ToolExecution, is_cancelled},
};

/// Option labels the ask UI owns itself (OMP TS ask.ts:18-25; legacy
/// crates/pi-agent/src/tools/ask.rs:18-25, plus the Android UI custom option).
const RESERVED_ASK_LABELS: [&str; 4] =
	["Other (type your own)", "Chat about this", "Next →", "Custom answer…"];

/// `ask` tool: exclusive interactive round-trip (OMP ask.ts; legacy
/// crates/pi-agent/src/tools/ask.rs:408-518 narrowed to
/// selected/custom answers).
pub struct AskTool;

impl Tool for AskTool {
	fn name(&self) -> &str {
		"ask"
	}

	fn description(&self) -> &str {
		"Ask the user for clarification/input during task execution. Default to action and exhaust \
		 repo sources before asking; ask only when options have materially different tradeoffs the \
		 user must decide. Provide 2-5 concise distinct options per question; do not include an \
		 Other option (the UI adds free text). Use questions for related questions, not one at a \
		 time."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"questions": {
					"type": "array",
					"minItems": 1,
					"description": "questions to ask",
					"items": {
						"type": "object",
						"properties": {
							"id": {"type": "string", "description": "question id"},
							"question": {"type": "string", "description": "question text"},
							"header": {"type": "string", "description": "optional short display chip"},
							"hint": {"type": "string", "description": "optional hint text shown with the question"},
							"options": {
								"type": "array",
								"description": "available options",
								"items": {
									"type": "object",
									"properties": {
										"label": {"type": "string", "description": "display label"},
										"description": {"type": "string", "description": "optional explanatory text displayed below the label"},
										"preview": {"type": "string", "description": "optional rich preview content"}
									},
									"required": ["label"],
									"additionalProperties": false
								}
							},
							"multi": {"type": "boolean", "description": "allow multiple selections"},
							"recommended": {"type": "number", "description": "recommended option index (0-based)"}
						},
						"required": ["id", "question", "options"],
						"additionalProperties": false
					}
				}
			},
			"required": ["questions"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		let count = args
			.get("questions")
			.and_then(Value::as_array)
			.map_or(0, Vec::len);
		let first = args
			.get("questions")
			.and_then(Value::as_array)
			.and_then(|items| items.first())
			.and_then(|item| item.get("question"))
			.and_then(Value::as_str)
			.unwrap_or("?");
		format!("ask [{count} question(s)] {first}")
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["questions"])?;
		let _ = parse_ask_questions(args)?;
		Ok(())
	}

	fn prepare(&self, args: &Value, _max_text_bytes: usize) -> Result<crate::ports::ParsedArgs> {
		ensure_only_keys(args, &["questions"])?;
		Ok(crate::ports::ParsedArgs::Ask { questions: parse_ask_questions(args)? })
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let questions = parse_ask_questions(&args)?;
			self.execute_questions(ctx, questions).await
		})
	}

	fn execute_parsed<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		parsed: crate::ports::ParsedArgs,
		_raw_args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let crate::ports::ParsedArgs::Ask { questions } = parsed else {
				return Err(ApiError::internal("mismatched parsed arguments for ask"));
			};
			self.execute_questions(ctx, questions).await
		})
	}
}

impl AskTool {
	async fn execute_questions(
		&self,
		ctx: &ToolContext<'_>,
		questions: Vec<AskQuestion>,
	) -> Result<ToolExecution> {
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		let max = ctx.limits.max_output_bytes;
		let call_id = ctx.call_id.clone().unwrap_or_default();
		tracing::info!(
			ev = "ask.request",
			sid = %ctx.session_id,
			cid = %call_id,
			questions = questions.len(),
		);
		let prompt = AskPrompt {
			session_id: ctx.session_id.clone(),
			call_id:    call_id.clone(),
			questions:  questions.clone(),
		};
		match ctx.ask.ask(prompt, ctx.cancel.clone()).await {
			AskOutcome::Cancelled => {
				tracing::info!(
					ev = "ask.cancelled",
					sid = %ctx.session_id,
					cid = %call_id,
				);
				// Dismissed/unavailable ask aborts the turn (OMP
				// TS `ask.ts` `context.abort()`): signal the
				// running turn's cancel watch via the slot so the
				// batch ends instead of executing remaining tools.
				// No-op outside a live turn (direct test calls).
				if let Some(slot) = &ctx.cancel_slot
					&& let Some(cancel) = slot
						.lock()
						.unwrap_or_else(std::sync::PoisonError::into_inner)
						.as_ref()
				{
					let _ = cancel.send(true);
				}
				Ok(ToolExecution {
					ok:                  false,
					content:             Some("(cancelled)".to_string()),
					error:               Some(ApiError::cancelled()),
					truncated:           false,
					edit_context_before: None,
					edit_context_after:  None,
					details:             Some(to_value(&AskDetails {
						cancelled: Some(true),
						..AskDetails::default()
					})),
					duration_ms:         None,
				})
			},
			AskOutcome::Answered(answers) => {
				tracing::info!(
					ev = "ask.answered",
					sid = %ctx.session_id,
					cid = %call_id,
					answers = answers.len(),
				);
				if answers.len() != questions.len()
					|| answers.iter().zip(&questions).any(|(a, q)| a.id != q.id)
				{
					return Err(ApiError::internal(
						"ask dialog returned answers that do not match the requested questions",
					));
				}
				let content = format_ask_answers(&questions, &answers);
				let details = to_value(&AskDetails {
					cancelled: None,
					questions: Some(questions),
					answers:   Some(answers),
				});
				let (content, truncated) = truncate_text(&content, max);
				Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
			},
		}
	}
}
/// Parse + normalize `ask` arguments (OMP TS ask.ts schema narrowing;
/// legacy parse_questions/normalize_questions,
/// crates/pi-agent/src/tools/ask.rs:176-222): at least one question,
/// duplicate question ids rejected (the UI maps selections/customs by
/// question id), empty `options` allowed for free-text questions,
/// reserved runtime labels and duplicate option labels rejected.
pub(crate) fn parse_ask_questions(args: &Value) -> Result<Vec<AskQuestion>> {
	let raw = args
		.get("questions")
		.and_then(Value::as_array)
		.ok_or_else(|| ApiError::invalid_request("missing questions array"))?;
	if raw.is_empty() {
		return Err(ApiError::invalid_request("questions must contain at least one entry"));
	}
	let mut seen_ids: Vec<String> = Vec::new();
	let mut questions = Vec::with_capacity(raw.len());
	for (index, entry) in raw.iter().enumerate() {
		ensure_only_keys(entry, &[
			"id",
			"question",
			"header",
			"hint",
			"options",
			"multi",
			"recommended",
		])?;
		let id = required_nonempty_str(entry, "id")?.trim().to_string();
		if seen_ids.contains(&id) {
			return Err(ApiError::invalid_request(format!("duplicate question id \"{id}\"")));
		}
		seen_ids.push(id.clone());
		let question = required_nonempty_str(entry, "question")?.to_string();
		let header = optional_str(entry, "header")?
			.map(str::trim)
			.filter(|text| !text.is_empty())
			.map(str::to_string);
		let hint = optional_str(entry, "hint")?
			.map(str::trim)
			.filter(|text| !text.is_empty())
			.map(str::to_string);
		let raw_options = entry
			.get("options")
			.and_then(Value::as_array)
			.ok_or_else(|| {
				ApiError::invalid_request(format!("questions[{index}].options must be an array"))
			})?;
		let mut seen_labels: Vec<String> = Vec::new();
		let mut options = Vec::with_capacity(raw_options.len());
		for option in raw_options {
			ensure_only_keys(option, &["label", "description", "preview"])?;
			let label = required_nonempty_str(option, "label")?.trim().to_string();
			if RESERVED_ASK_LABELS.contains(&label.as_str()) {
				return Err(ApiError::invalid_request(format!(
					"question \"{id}\": option label \"{label}\" is reserved by the runtime"
				)));
			}
			if seen_labels.contains(&label) {
				return Err(ApiError::invalid_request(format!(
					"question \"{id}\": duplicate option label \"{label}\""
				)));
			}
			seen_labels.push(label.clone());
			let description = optional_str(option, "description")?
				.map(str::trim)
				.filter(|text| !text.is_empty())
				.map(str::to_string);
			let preview = optional_str(option, "preview")?
				.filter(|text| !text.trim().is_empty())
				.map(str::to_string);
			options.push(AskOption { label, description, preview });
		}
		let multi = optional_bool(entry, "multi")?.unwrap_or(false);
		// Out-of-range recommendations are dropped (not clamped to a
		// wrong option): the UI only badges the option whose index
		// equals `recommended`, so an invalid index is cosmetic.
		let recommended = match entry.get("recommended") {
			None | Some(Value::Null) => None,
			Some(value) => {
				let index = value
					.as_f64()
					.filter(|n| n.is_finite() && n.fract() == 0.0)
					.map(|n| n as i64)
					.ok_or_else(|| ApiError::invalid_request("recommended must be an integer index"))?;
				(0..(options.len() as i64))
					.contains(&index)
					.then_some(index)
			},
		};
		questions.push(AskQuestion { id, question, header, hint, options, multi, recommended });
	}
	Ok(questions)
}

/// Format ask answers for the model (legacy format_question_result /
/// format_single_question_response, crates/pi-agent/src/tools/ask.rs:252-326
/// narrowed: no note, no timed_out suffix). Selected options and custom
/// input are both preserved per question; unlike the OMP TS
/// `formatQuestionResult`, a custom entry never drops the ready selections.
pub(crate) fn format_ask_answers(questions: &[AskQuestion], answers: &[AskAnswer]) -> String {
	fn one(question: &AskQuestion, answer: &AskAnswer) -> String {
		let custom = answer
			.custom_input
			.as_deref()
			.map(str::trim)
			.filter(|text| !text.is_empty());
		let selected = if answer.selected_options.is_empty() {
			None
		} else if question.multi {
			Some(format!("[{}]", answer.selected_options.join(", ")))
		} else {
			Some(answer.selected_options[0].clone())
		};
		match (selected, custom) {
			(Some(selected), Some(custom)) => {
				format!("{}: {}; custom: \"{}\"", question.id, selected, custom)
			},
			(Some(selected), None) => format!("{}: {}", question.id, selected),
			(None, Some(custom)) => format!("{}: \"{}\"", question.id, custom),
			(None, None) if question.multi => format!("{}: []", question.id),
			(None, None) => format!("{}: (cancelled)", question.id),
		}
	}
	if questions.len() == 1 {
		let question = &questions[0];
		let answer = &answers[0];
		let mut parts: Vec<String> = Vec::new();
		if !answer.selected_options.is_empty() {
			parts.push(format!("User selected: {}", answer.selected_options.join(", ")));
		}
		if let Some(custom) = answer
			.custom_input
			.as_deref()
			.filter(|text| !text.trim().is_empty())
		{
			parts.push(format!("User provided custom input: {}", custom.trim()));
		}
		if parts.is_empty() {
			one(question, answer)
		} else {
			parts.join("\n")
		}
	} else {
		format!(
			"User answers:\n{}",
			questions
				.iter()
				.zip(answers)
				.map(|(q, a)| one(q, a))
				.collect::<Vec<_>>()
				.join("\n")
		)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn args_with_recommended(recommended: Value) -> Value {
		json!({
			"questions": [{
				"id": "q",
				"question": "which?",
				"options": [{"label": "a"}, {"label": "b"}],
				"recommended": recommended,
			}]
		})
	}

	#[test]
	fn recommended_within_options_is_kept() {
		let parsed = parse_ask_questions(&args_with_recommended(json!(1))).expect("valid question");
		assert_eq!(parsed[0].recommended, Some(1));
	}

	#[test]
	fn hint_is_parsed_trimmed_and_blank_is_dropped() {
		let args = json!({
			"questions": [{
				"id": "q",
				"question": "which?",
				"hint": "  pick one  ",
				"options": [{"label": "a"}],
			}, {
				"id": "q2",
				"question": "which?",
				"hint": "   ",
				"options": [{"label": "a"}],
			}, {
				"id": "q3",
				"question": "which?",
				"options": [{"label": "a"}],
			}]
		});
		let parsed = parse_ask_questions(&args).expect("valid questions");
		assert_eq!(parsed[0].hint.as_deref(), Some("pick one"));
		assert_eq!(parsed[1].hint, None);
		assert_eq!(parsed[2].hint, None);
	}

	#[test]
	fn hint_wire_shape_round_trips_and_legacy_payloads_parse() {
		let mut with_hint = question("q1", false);
		with_hint.hint = Some("pick one".to_string());
		let value = serde_json::to_value(&with_hint).expect("serialize");
		assert_eq!(value["hint"], "pick one");
		let parsed: AskQuestion = serde_json::from_value(value).expect("round trip");
		assert_eq!(parsed, with_hint);
		// `None` is omitted on the wire, and legacy payloads without
		// the field still deserialize (serde default).
		let legacy = serde_json::to_value(question("q2", false)).expect("serialize");
		assert!(legacy.get("hint").is_none());
		let parsed: AskQuestion = serde_json::from_value(legacy).expect("legacy parses");
		assert_eq!(parsed.hint, None);
	}

	#[test]
	fn recommended_outside_options_is_dropped() {
		for recommended in [json!(2), json!(-1), json!(99)] {
			let parsed = parse_ask_questions(&args_with_recommended(recommended.clone()))
				.expect("out-of-range recommendation is dropped, not an error");
			assert_eq!(parsed[0].recommended, None, "recommended {recommended}");
		}
	}

	fn question(id: &str, multi: bool) -> AskQuestion {
		AskQuestion {
			id: id.to_string(),
			question: "which?".to_string(),
			header: None,
			hint: None,
			options: vec![
				AskOption { label: "a".to_string(), description: None, preview: None },
				AskOption { label: "b".to_string(), description: None, preview: None },
			],
			multi,
			recommended: None,
		}
	}

	fn answer(id: &str, selected: &[&str], custom: Option<&str>) -> AskAnswer {
		AskAnswer {
			id:               id.to_string(),
			selected_options: selected.iter().map(|label| label.to_string()).collect(),
			custom_input:     custom.map(str::to_string),
		}
	}

	#[test]
	fn multi_question_multi_select_keeps_ready_and_custom() {
		let questions = vec![question("q1", true), question("q2", false)];
		let answers = vec![answer("q1", &["a", "b"], Some(" mine ")), answer("q2", &["a"], None)];
		assert_eq!(
			format_ask_answers(&questions, &answers),
			"User answers:\nq1: [a, b]; custom: \"mine\"\nq2: a"
		);
	}

	#[test]
	fn multi_question_mixed_answers_all_preserved() {
		let questions = vec![
			question("both_multi", true),
			question("picked", false),
			question("none_multi", true),
			question("none_single", false),
			question("custom_only", false),
			question("both_single", false),
		];
		let answers = vec![
			answer("both_multi", &["a", "b"], Some("extra")),
			answer("picked", &["b"], None),
			answer("none_multi", &[], None),
			answer("none_single", &[], None),
			answer("custom_only", &[], Some("free text")),
			answer("both_single", &["a"], Some("also mine")),
		];
		assert_eq!(
			format_ask_answers(&questions, &answers),
			"User answers:\nboth_multi: [a, b]; custom: \"extra\"\npicked: b\nnone_multi: \
			 []\nnone_single: (cancelled)\ncustom_only: \"free text\"\nboth_single: a; custom: \
			 \"also mine\""
		);
	}

	#[test]
	fn single_select_custom_only_stays_clear_in_batch() {
		let questions = vec![question("q1", false), question("q2", true)];
		let answers = vec![answer("q1", &[], Some("mine")), answer("q2", &["b"], None)];
		assert_eq!(format_ask_answers(&questions, &answers), "User answers:\nq1: \"mine\"\nq2: [b]");
	}

	#[test]
	fn blank_custom_is_omitted() {
		let questions = vec![question("q1", true), question("q2", false)];
		let answers = vec![answer("q1", &["a"], Some("   ")), answer("q2", &[], Some(""))];
		let formatted = format_ask_answers(&questions, &answers);
		assert_eq!(formatted, "User answers:\nq1: [a]\nq2: (cancelled)");
		assert!(!formatted.contains("custom:"));
	}

	#[test]
	fn ordering_is_deterministic_input_order() {
		let questions = vec![question("z_first", true), question("a_second", true)];
		let answers =
			vec![answer("z_first", &["b", "a"], Some("x")), answer("a_second", &["a"], None)];
		let expected = "User answers:\nz_first: [b, a]; custom: \"x\"\na_second: [a]";
		assert_eq!(format_ask_answers(&questions, &answers), expected);
		assert_eq!(format_ask_answers(&questions, &answers), expected);
	}

	#[test]
	fn single_question_output_unchanged_with_both_parts() {
		let questions = vec![question("q1", true)];
		let answers = vec![answer("q1", &["a", "b"], Some("mine"))];
		assert_eq!(
			format_ask_answers(&questions, &answers),
			"User selected: a, b\nUser provided custom input: mine"
		);
	}

	#[test]
	fn rejects_duplicate_question_ids_and_reserved_custom_answer_and_allows_optionless() {
		let dup = json!({
			"questions": [
				{"id": "q1", "question": "a?", "options": [{"label": "x"}]},
				{"id": "q1", "question": "b?", "options": [{"label": "y"}]}
			]
		});
		let err = parse_ask_questions(&dup).expect_err("duplicate question id must fail");
		assert!(err.message.contains("duplicate question id"), "{}", err.message);

		let reserved = json!({
			"questions": [
				{"id": "q1", "question": "a?", "options": [{"label": "Custom answer…"}]}
			]
		});
		let err = parse_ask_questions(&reserved).expect_err("Custom answer… is reserved");
		assert!(err.message.contains("reserved by the runtime"), "{}", err.message);

		let optionless = json!({
			"questions": [
				{"id": "q1", "question": "Enter API URL?", "options": []}
			]
		});
		let parsed = parse_ask_questions(&optionless).expect("optionless free-text question allowed");
		assert_eq!(parsed.len(), 1);
		assert!(parsed[0].options.is_empty());
		assert_eq!(parsed[0].recommended, None);
	}
}
