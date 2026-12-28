use std::{future::Future, pin::Pin, sync::Mutex};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_str, required_str},
	details::{TodoDetails, to_value},
	domain::{ApiError, Result},
	ports::{Tool, ToolContext, ToolExecution, is_cancelled},
	todo::{
		TodoOp, TodoPhase, apply_todo_params, format_todo_summary, resolve_todo_params,
		todo_completion_transitions,
	},
};

/// `todo` tool: phased todo state machine (legacy
/// `crates/pi-agent/src/tools/todo.rs`); state lives in the shared
/// `ToolContext.todo_state` (the actor owns the single `Arc`, restored
/// from durable journal results on open).
pub struct TodoTool;

impl Tool for TodoTool {
	fn name(&self) -> &str {
		"todo"
	}

	fn description(&self) -> &str {
		"Track multi-step work with a phased todo list. One operation per call: \
		 init|start|done|rm|drop|block|unblock|append|view. Call init first with \
		 list=[{phase,items}]; deep tasks are split into phases, not one flat list. Keep exactly one \
		 task in_progress and mark tasks done as you finish them; block only when external input is \
		 required. Tasks are addressed by exact content, never by IDs, so keep task content and \
		 phase names stable."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"op": {
					"type": "string",
					"enum": ["init", "start", "done", "rm", "drop", "block", "unblock", "append", "view"],
					"description": "operation to apply"
				},
				"list": {
					"type": "array",
					"description": "phased task list (init)",
					"items": {
						"type": "object",
						"properties": {
							"phase": {"type": "string", "description": "phase name"},
							"items": {
								"type": "array",
								"items": {"type": "string", "description": "task content"},
								"minItems": 1,
								"description": "tasks for this phase"
							}
						},
						"required": ["phase", "items"],
						"additionalProperties": false
					}
				},
				"task": {"type": "string", "description": "task content"},
				"phase": {"type": "string", "description": "phase name"},
				"items": {
					"type": "array",
					"items": {"type": "string", "description": "task content"},
					"description": "tasks for single-phase init or append"
				},
				"reason": {"type": "string", "description": "blocker note (block op)"}
			},
			"required": ["op"],
			"additionalProperties": false,
			"description": "apply a single todo operation"
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!("todo {}", args.get("op").and_then(Value::as_str).unwrap_or("view"))
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		validate_todo_args(args)
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			if is_cancelled(&ctx.cancel) {
				return Err(ApiError::cancelled());
			}
			Ok(execute_todo_with_state(&ctx.todo_state, &args))
		})
	}
}

/// Argument-shape validation (legacy schemas; semantic errors surface
/// from execution like the legacy tool results). Verbatim from the
/// former `validate_tool_arguments` todo arm.
fn validate_todo_args(args: &Value) -> Result<()> {
	ensure_only_keys(args, &["op", "list", "task", "phase", "items", "reason"])?;
	if let Some(op) = args.get("op").filter(|value| !value.is_null()) {
		let op = op
			.as_str()
			.ok_or_else(|| ApiError::invalid_request("\"op\" must be a valid operation"))?;
		if !matches!(
			op,
			"init" | "start" | "done" | "rm" | "drop" | "block" | "unblock" | "append" | "view"
		) {
			return Err(ApiError::invalid_request("\"op\" must be a valid operation"));
		}
	}
	let _ = optional_str(args, "task")?;
	let _ = optional_str(args, "phase")?;
	let _ = optional_str(args, "reason")?;
	if let Some(items) = args.get("items").filter(|value| !value.is_null()) {
		let items = items
			.as_array()
			.ok_or_else(|| ApiError::invalid_request("\"items\" must be an array of strings"))?;
		// OMP todo.ts:83-86: a stray empty `items` on an op that
		// ignores it (e.g. `view`) must not hard-reject.
		if items.is_empty() && args.get("op").and_then(Value::as_str) != Some("view") {
			return Err(ApiError::invalid_request("\"items\" must contain at least one item"));
		}
		if items.iter().any(|item| !item.is_string()) {
			return Err(ApiError::invalid_request("\"items\" must be an array of strings"));
		}
	}
	if let Some(list) = args.get("list").filter(|value| !value.is_null()) {
		let list = list
			.as_array()
			.ok_or_else(|| ApiError::invalid_request("\"list\" must be an array of phases"))?;
		for entry in list {
			ensure_only_keys(entry, &["phase", "items"])?;
			// An empty phase name is allowed; the per-entry
			// items rules below still apply.
			let _ = required_str(entry, "phase")?;
			let entry_items = entry
				.get("items")
				.and_then(Value::as_array)
				.ok_or_else(|| ApiError::invalid_request("\"items\" must be an array of strings"))?;
			if entry_items.is_empty() {
				return Err(ApiError::invalid_request("\"items\" must contain at least one item"));
			}
			if entry_items.iter().any(|item| !item.is_string()) {
				return Err(ApiError::invalid_request("\"items\" must be an array of strings"));
			}
		}
	}
	Ok(())
}

/// Adapted from the legacy `TodoTool::execute`
/// (crates/pi-agent/src/tools/todo.rs execute): resolve params (with the
/// missing-`op` inference), apply to a clone, discard the whole batch on
/// any error, normalize the single in-progress pointer, and commit only
/// on success. The result content is the JSON details text including the
/// rendered summary; storage is `session` (the actor is journal-backed
/// and todo results are restored on reopen via
/// `todo_phases_from_events`). Kept as a free fn over the shared state
/// so the engine's actor wrapper (and its tests) keep working.
pub(crate) fn execute_todo_with_state(
	state: &Mutex<Vec<TodoPhase>>,
	args: &Value,
) -> ToolExecution {
	let mut guard = state
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	let previous = guard.clone();
	let params = match resolve_todo_params(args, !previous.is_empty()) {
		Ok(params) => params,
		Err(error) => {
			let message = error.message.clone();
			let details = to_value(&TodoDetails {
				op: Some(
					args
						.get("op")
						.and_then(Value::as_str)
						.unwrap_or("view")
						.to_string(),
				),
				phases: Some(previous),
				storage: Some("session".to_string()),
				error: Some(message),
				..TodoDetails::default()
			});
			let content = serde_json::to_string(&details).unwrap_or_default();
			return ToolExecution {
				ok:                  false,
				content:             Some(content),
				error:               Some(error),
				truncated:           false,
				edit_context_before: None,
				edit_context_after:  None,
				details:             Some(details),
				duration_ms:         None,
			};
		},
	};
	let op = params.op.unwrap_or(TodoOp::View);
	let read_only = op == TodoOp::View;
	let (updated, errors) = if read_only {
		(Vec::new(), Vec::new())
	} else {
		apply_todo_params(&previous, &params)
	};
	let failed = !errors.is_empty();
	let changed = !read_only && !failed;
	let effective = if changed { &updated } else { &previous };
	let summary = format_todo_summary(effective, &errors, read_only);
	let completed_tasks = if changed {
		let completed = todo_completion_transitions(&previous, &updated);
		(!completed.is_empty()).then_some(completed)
	} else {
		None
	};
	let details = to_value(&TodoDetails {
		op: Some(op.as_str().to_string()),
		phases: Some(effective.clone()),
		storage: Some("session".to_string()),
		summary: Some(summary),
		completed_tasks,
		error: None,
	});
	if changed {
		*guard = updated;
	}
	let content = serde_json::to_string(&details).unwrap_or_default();
	if failed {
		ToolExecution {
			ok:                  false,
			content:             Some(content),
			error:               Some(ApiError::invalid_request(format!(
				"todo operation failed: {}",
				errors.join("; ")
			))),
			truncated:           false,
			edit_context_before: None,
			edit_context_after:  None,
			details:             Some(details),
			duration_ms:         None,
		}
	} else {
		ToolExecution::success(content, false).with_details(Some(details))
	}
}
