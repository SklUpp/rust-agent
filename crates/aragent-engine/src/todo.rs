use std::collections::HashMap;

use serde_json::{Value, json};

use crate::domain::{ApiError, Result};

/// Phase name used by a flat `items` init when no `phase` is given
/// (crates/pi-agent/src/tools/todo.rs DEFAULT_INIT_PHASE).
pub(crate) const DEFAULT_TODO_INIT_PHASE: &str = "Tasks";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TodoStatus {
	Pending,
	InProgress,
	Completed,
	Abandoned,
	Blocked,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TodoItem {
	pub(crate) content: String,
	pub(crate) status:  TodoStatus,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) blocker: Option<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TodoPhase {
	pub(crate) name:  String,
	pub(crate) tasks: Vec<TodoItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TodoOp {
	Init,
	Start,
	Done,
	Rm,
	Drop,
	Block,
	Unblock,
	Append,
	View,
}

impl TodoOp {
	pub(crate) fn as_str(self) -> &'static str {
		match self {
			Self::Init => "init",
			Self::Start => "start",
			Self::Done => "done",
			Self::Rm => "rm",
			Self::Drop => "drop",
			Self::Block => "block",
			Self::Unblock => "unblock",
			Self::Append => "append",
			Self::View => "view",
		}
	}
}

#[derive(Debug, Clone, serde::Serialize)]
pub(crate) struct TodoCompletionTransition {
	pub(crate) phase:   String,
	pub(crate) content: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub(crate) struct TodoInitListEntry {
	pub(crate) phase: String,
	pub(crate) items: Vec<String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub(crate) struct TodoParams {
	pub(crate) op:     Option<TodoOp>,
	pub(crate) list:   Option<Vec<TodoInitListEntry>>,
	pub(crate) task:   Option<String>,
	pub(crate) phase:  Option<String>,
	pub(crate) items:  Option<Vec<String>>,
	pub(crate) reason: Option<String>,
}

fn todo_non_empty(value: &Option<String>) -> Option<&str> {
	value.as_deref().filter(|value| !value.is_empty())
}

fn find_todo_task(phases: &[TodoPhase], content: &str) -> Option<(usize, usize)> {
	for (phase_index, phase) in phases.iter().enumerate() {
		if let Some(task_index) = phase.tasks.iter().position(|task| task.content == content) {
			return Some((phase_index, task_index));
		}
	}
	None
}

fn find_todo_phase(phases: &[TodoPhase], name: &str) -> Option<usize> {
	phases.iter().position(|phase| phase.name == name)
}

fn resolve_todo_task(
	phases: &[TodoPhase],
	content: Option<&str>,
	errors: &mut Vec<String>,
) -> Option<(usize, usize)> {
	let Some(content) = content else {
		errors.push("Missing task content".to_string());
		return None;
	};
	match find_todo_task(phases, content) {
		Some(hit) => Some(hit),
		None => {
			if is_todo_task_id(content) {
				errors.push(format!(
					"Task \"{content}\" not found. Tasks are referenced by content, not by IDs — pass \
					 the task's full text from the previous result."
				));
			} else {
				let total_tasks: usize = phases.iter().map(|phase| phase.tasks.len()).sum();
				let hint = if total_tasks == 0 {
					" (todo list is empty — was it replaced or not yet created?)"
				} else {
					""
				};
				errors.push(format!("Task \"{content}\" not found{hint}"));
			}
			None
		},
	}
}

fn is_todo_task_id(content: &str) -> bool {
	let Some(rest) = content.strip_prefix("task-") else {
		return false;
	};
	!rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit())
}

fn resolve_todo_phase(
	phases: &[TodoPhase],
	name: Option<&str>,
	errors: &mut Vec<String>,
) -> Option<usize> {
	let Some(name) = name else {
		errors.push("Missing phase name".to_string());
		return None;
	};
	let hit = find_todo_phase(phases, name);
	if hit.is_none() {
		errors.push(format!("Phase \"{name}\" not found"));
	}
	hit
}

/// Resolved task targets for `done`/`drop`/`block`/`unblock`: one
/// task, or every task in one explicitly named phase. With neither
/// target this is an error and resolves to no tasks — never an
/// implicit apply-to-everything (`block`/`unblock` guard earlier
/// with their own op-specific messages).
fn todo_task_targets(
	phases: &[TodoPhase],
	params: &TodoParams,
	errors: &mut Vec<String>,
) -> Vec<(usize, usize)> {
	if let Some(task) = todo_non_empty(&params.task) {
		return resolve_todo_task(phases, Some(task), errors)
			.into_iter()
			.collect();
	}
	if let Some(phase) = todo_non_empty(&params.phase) {
		return match resolve_todo_phase(phases, Some(phase), errors) {
			Some(index) => (0..phases[index].tasks.len())
				.map(|task| (index, task))
				.collect(),
			None => Vec::new(),
		};
	}
	errors.push(format!(
		"{} requires a task or phase target",
		params.op.map(|op| op.as_str()).unwrap_or("todo operation")
	));
	Vec::new()
}

fn init_todo_phases(params: &TodoParams, errors: &mut Vec<String>) -> Vec<TodoPhase> {
	let list = match &params.list {
		Some(list) => list.clone(),
		None => match &params.items {
			Some(items) if !items.is_empty() => vec![TodoInitListEntry {
				phase: params
					.phase
					.clone()
					.unwrap_or_else(|| DEFAULT_TODO_INIT_PHASE.to_string()),
				items: items.clone(),
			}],
			_ => {
				errors.push("Missing list for init operation".to_string());
				return Vec::new();
			},
		},
	};
	let mut seen_phases = std::collections::HashSet::new();
	let mut seen_tasks = std::collections::HashSet::new();
	for entry in &list {
		if !seen_phases.insert(entry.phase.clone()) {
			errors.push(format!("Duplicate phase \"{}\" in init list", entry.phase));
		}
		for content in &entry.items {
			if !seen_tasks.insert(content.clone()) {
				errors.push(format!("Duplicate task \"{content}\" in init list"));
			}
		}
	}
	list
		.into_iter()
		.map(|entry| TodoPhase {
			name:  entry.phase,
			tasks: entry
				.items
				.into_iter()
				.map(|content| TodoItem { content, status: TodoStatus::Pending, blocker: None })
				.collect(),
		})
		.collect()
}

fn append_todo_items(phases: &mut Vec<TodoPhase>, params: &TodoParams, errors: &mut Vec<String>) {
	let Some(phase_name) = todo_non_empty(&params.phase) else {
		errors.push("Missing phase name for append operation".to_string());
		return;
	};
	let Some(items) = params.items.as_ref().filter(|items| !items.is_empty()) else {
		errors.push("Missing items for append operation".to_string());
		return;
	};
	let mut seen = std::collections::HashSet::new();
	let mut has_duplicate = false;
	for content in items {
		if seen.contains(content) || find_todo_task(phases, content).is_some() {
			errors.push(format!("Task \"{content}\" already exists"));
			has_duplicate = true;
		}
		seen.insert(content.clone());
	}
	if has_duplicate {
		return;
	}
	let phase_index = match find_todo_phase(phases, phase_name) {
		Some(index) => index,
		None => {
			phases.push(TodoPhase { name: phase_name.to_string(), tasks: Vec::new() });
			phases.len() - 1
		},
	};
	for content in items {
		phases[phase_index].tasks.push(TodoItem {
			content: content.clone(),
			status:  TodoStatus::Pending,
			blocker: None,
		});
	}
}

fn remove_todo_tasks(phases: &mut Vec<TodoPhase>, params: &TodoParams, errors: &mut Vec<String>) {
	if let Some(task) = todo_non_empty(&params.task) {
		match resolve_todo_task(phases, Some(task), errors) {
			Some((phase, index)) => {
				phases[phase].tasks.remove(index);
			},
			None => {},
		}
		return;
	}
	if let Some(phase_name) = todo_non_empty(&params.phase) {
		if let Some(index) = resolve_todo_phase(phases, Some(phase_name), errors) {
			phases[index].tasks.clear();
		}
		return;
	}
	errors.push("rm requires a task or phase target".to_string());
}

fn normalize_todo_blocker(reason: &Option<String>) -> Option<String> {
	let reason = reason.as_deref()?;
	let collapsed = reason.split_whitespace().collect::<Vec<_>>().join(" ");
	if collapsed.is_empty() {
		None
	} else {
		Some(collapsed)
	}
}

fn apply_todo_entry(phases: &mut Vec<TodoPhase>, params: &TodoParams, errors: &mut Vec<String>) {
	match params.op {
		Some(TodoOp::Init) => {
			*phases = init_todo_phases(params, errors);
		},
		Some(TodoOp::Start) => {
			let Some((phase, task)) = resolve_todo_task(phases, todo_non_empty(&params.task), errors)
			else {
				return;
			};
			for (phase_index, value) in phases.iter_mut().enumerate() {
				for (task_index, item) in value.tasks.iter_mut().enumerate() {
					if item.status == TodoStatus::InProgress
						&& (phase_index != phase || task_index != task)
					{
						item.status = TodoStatus::Pending;
					}
				}
			}
			phases[phase].tasks[task].status = TodoStatus::InProgress;
			phases[phase].tasks[task].blocker = None;
		},
		Some(TodoOp::Done) => {
			for (phase, task) in todo_task_targets(phases, params, errors) {
				phases[phase].tasks[task].status = TodoStatus::Completed;
				phases[phase].tasks[task].blocker = None;
			}
		},
		Some(TodoOp::Drop) => {
			for (phase, task) in todo_task_targets(phases, params, errors) {
				phases[phase].tasks[task].status = TodoStatus::Abandoned;
				phases[phase].tasks[task].blocker = None;
			}
		},
		Some(TodoOp::Block) => {
			if todo_non_empty(&params.task).is_none() && todo_non_empty(&params.phase).is_none() {
				errors.push("block requires a task or phase target".to_string());
				return;
			}
			let reason = normalize_todo_blocker(&params.reason);
			for (phase, task) in todo_task_targets(phases, params, errors) {
				let item = &mut phases[phase].tasks[task];
				if !matches!(
					item.status,
					TodoStatus::Pending | TodoStatus::InProgress | TodoStatus::Blocked
				) {
					continue;
				}
				item.status = TodoStatus::Blocked;
				item.blocker = reason.clone();
			}
		},
		Some(TodoOp::Unblock) => {
			if todo_non_empty(&params.task).is_none() && todo_non_empty(&params.phase).is_none() {
				errors.push("unblock requires a task or phase target".to_string());
				return;
			}
			for (phase, task) in todo_task_targets(phases, params, errors) {
				let item = &mut phases[phase].tasks[task];
				if item.status == TodoStatus::Blocked {
					item.status = TodoStatus::Pending;
					item.blocker = None;
				}
			}
		},
		Some(TodoOp::Rm) => remove_todo_tasks(phases, params, errors),
		Some(TodoOp::Append) => append_todo_items(phases, params, errors),
		Some(TodoOp::View) | None => {},
	}
}

fn normalize_todo_in_progress(phases: &mut [TodoPhase]) {
	let ordered: Vec<(usize, usize)> = phases
		.iter()
		.enumerate()
		.flat_map(|(phase, value)| (0..value.tasks.len()).map(move |task| (phase, task)))
		.collect();
	if ordered.is_empty() {
		return;
	}
	let in_progress: Vec<(usize, usize)> = ordered
		.iter()
		.copied()
		.filter(|(phase, task)| phases[*phase].tasks[*task].status == TodoStatus::InProgress)
		.collect();
	if in_progress.len() > 1 {
		for (phase, task) in in_progress.iter().skip(1) {
			phases[*phase].tasks[*task].status = TodoStatus::Pending;
		}
	}
	if !in_progress.is_empty() {
		return;
	}
	if let Some((phase, task)) = ordered
		.into_iter()
		.find(|(phase, task)| phases[*phase].tasks[*task].status == TodoStatus::Pending)
	{
		phases[phase].tasks[task].status = TodoStatus::InProgress;
	}
}

pub(crate) fn todo_completion_transitions(
	previous: &[TodoPhase],
	updated: &[TodoPhase],
) -> Vec<TodoCompletionTransition> {
	let previous_statuses: HashMap<(&str, &str), TodoStatus> = previous
		.iter()
		.flat_map(|phase| {
			phase
				.tasks
				.iter()
				.map(move |task| ((phase.name.as_str(), task.content.as_str()), task.status))
		})
		.collect();
	let mut transitions = Vec::new();
	for phase in updated {
		for task in &phase.tasks {
			if task.status != TodoStatus::Completed {
				continue;
			}
			match previous_statuses.get(&(phase.name.as_str(), task.content.as_str())) {
				Some(status) if *status != TodoStatus::Completed => {
					transitions.push(TodoCompletionTransition {
						phase:   phase.name.clone(),
						content: task.content.clone(),
					})
				},
				_ => {},
			}
		}
	}
	transitions
}

pub(crate) fn format_todo_summary(
	phases: &[TodoPhase],
	errors: &[String],
	read_only: bool,
) -> String {
	let task_count: usize = phases.iter().map(|phase| phase.tasks.len()).sum();
	if task_count == 0 {
		if !errors.is_empty() {
			return format!("Errors: {}", errors.join("; "));
		}
		return if read_only {
			"Todo list is empty.".to_string()
		} else {
			"Todo list cleared.".to_string()
		};
	}
	let remaining: Vec<(&str, &TodoItem)> = phases
		.iter()
		.flat_map(|phase| {
			phase
				.tasks
				.iter()
				.filter(|task| matches!(task.status, TodoStatus::Pending | TodoStatus::InProgress))
				.map(move |task| (phase.name.as_str(), task))
		})
		.collect();
	let mut lines = Vec::new();
	if !errors.is_empty() {
		lines.push(format!("Errors: {}", errors.join("; ")));
	}
	if remaining.is_empty() {
		lines.push("Remaining items: none.".to_string());
	} else {
		lines.push(format!("Remaining items ({}):", remaining.len()));
		for (phase, task) in &remaining {
			lines.push(format!(
				"  - {} [{}] ({})",
				task.content,
				todo_status_label(task.status),
				phase
			));
		}
	}
	let closed_all = phases
		.iter()
		.flat_map(|phase| &phase.tasks)
		.filter(|task| matches!(task.status, TodoStatus::Completed | TodoStatus::Abandoned))
		.count();
	let blocked_all = phases
		.iter()
		.flat_map(|phase| &phase.tasks)
		.filter(|task| task.status == TodoStatus::Blocked)
		.count();
	let current_index = phases
		.iter()
		.position(|phase| {
			phase
				.tasks
				.iter()
				.any(|task| matches!(task.status, TodoStatus::Pending | TodoStatus::InProgress))
		})
		.unwrap_or_else(|| phases.len() - 1);
	let current = &phases[current_index];
	let current_done = current
		.tasks
		.iter()
		.filter(|task| matches!(task.status, TodoStatus::Completed | TodoStatus::Abandoned))
		.count();
	let worked_ahead = phases.iter().enumerate().any(|(index, phase)| {
		index > current_index
			&& phase
				.tasks
				.iter()
				.any(|task| matches!(task.status, TodoStatus::Completed | TodoStatus::Abandoned))
	});
	let blocked_suffix = if blocked_all > 0 {
		format!(", {blocked_all} blocked")
	} else {
		String::new()
	};
	lines.push(format!(
		"Overall: {closed_all}/{task_count} done, {} open{blocked_suffix}.",
		remaining.len()
	));
	lines.push(format!(
		"Active phase {}/{} \"{}\" ({}/{}){}",
		current_index + 1,
		phases.len(),
		current.name,
		current_done,
		current.tasks.len(),
		if worked_ahead {
			" — earliest phase with open tasks; the in-progress pointer auto-advances to the earliest \
			 open task on each completion, so it can sit behind out-of-order work (nothing was \
			 un-completed)."
		} else {
			"."
		}
	));
	for phase in phases {
		lines.push(format!("  {}:", phase.name));
		for task in &phase.tasks {
			let checkbox = if task.status == TodoStatus::Completed {
				"[X]"
			} else {
				"[ ]"
			};
			let tag = match task.status {
				TodoStatus::InProgress => " (in progress)".to_string(),
				TodoStatus::Abandoned => " (dropped)".to_string(),
				TodoStatus::Blocked => match &task.blocker {
					Some(blocker) => format!(" (blocked: {blocker})"),
					None => " (blocked)".to_string(),
				},
				TodoStatus::Pending | TodoStatus::Completed => String::new(),
			};
			lines.push(format!("    - {checkbox} {}{tag}", task.content));
		}
	}
	lines.join("\n")
}

fn todo_status_label(status: TodoStatus) -> &'static str {
	match status {
		TodoStatus::Pending => "pending",
		TodoStatus::InProgress => "in_progress",
		TodoStatus::Completed => "completed",
		TodoStatus::Abandoned => "abandoned",
		TodoStatus::Blocked => "blocked",
	}
}

/// Infer a missing `op` from an unambiguous payload shape.
fn infer_todo_op(raw: &Value, has_existing_phases: bool) -> Option<TodoOp> {
	let list_non_empty = raw
		.get("list")
		.and_then(Value::as_array)
		.is_some_and(|list| !list.is_empty());
	if list_non_empty {
		return Some(TodoOp::Init);
	}
	let items_non_empty = raw
		.get("items")
		.and_then(Value::as_array)
		.is_some_and(|items| !items.is_empty());
	if items_non_empty {
		let phase_non_empty = raw
			.get("phase")
			.and_then(Value::as_str)
			.is_some_and(|phase| !phase.is_empty());
		if phase_non_empty {
			return Some(TodoOp::Append);
		}
		if !has_existing_phases {
			return Some(TodoOp::Init);
		}
	}
	None
}

fn validate_todo_list(params: &TodoParams) -> Result<()> {
	if let Some(list) = &params.list
		&& list.iter().any(|entry| entry.items.is_empty())
	{
		return Err(ApiError::invalid_request(
			"Invalid todo arguments: each phase in `list` needs at least one task",
		));
	}
	Ok(())
}

pub(crate) fn resolve_todo_params(raw: &Value, has_existing_phases: bool) -> Result<TodoParams> {
	match serde_json::from_value::<TodoParams>(raw.clone()) {
		Ok(mut params) => {
			if params.op.is_none() {
				if raw.get("op").is_some() {
					return Err(ApiError::invalid_request(
						"Invalid todo arguments: \"op\" must be a valid operation",
					));
				}
				match infer_todo_op(raw, has_existing_phases) {
					Some(op) => params.op = Some(op),
					None => {
						return Err(ApiError::invalid_request(
							"Invalid todo arguments: missing \"op\" parameter",
						));
					},
				}
			}
			validate_todo_list(&params)?;
			Ok(params)
		},
		Err(err) => {
			if raw.is_object() && raw.get("op").is_none() {
				if let Some(op) = infer_todo_op(raw, has_existing_phases) {
					let mut repaired = raw.clone();
					repaired["op"] = json!(op.as_str());
					if let Ok(params) = serde_json::from_value::<TodoParams>(repaired) {
						validate_todo_list(&params)?;
						return Ok(params);
					}
				}
			}
			Err(ApiError::invalid_request(format!("Invalid todo arguments: {err}")))
		},
	}
}

pub(crate) fn apply_todo_params(
	previous: &[TodoPhase],
	params: &TodoParams,
) -> (Vec<TodoPhase>, Vec<String>) {
	let mut phases = previous.to_vec();
	let mut errors = Vec::new();
	apply_todo_entry(&mut phases, params, &mut errors);
	normalize_todo_in_progress(&mut phases);
	(phases, errors)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn item(content: &str) -> TodoItem {
		TodoItem { content: content.to_string(), status: TodoStatus::Pending, blocker: None }
	}

	fn fixture() -> Vec<TodoPhase> {
		vec![TodoPhase { name: "P1".to_string(), tasks: vec![item("a"), item("b")] }, TodoPhase {
			name:  "P2".to_string(),
			tasks: vec![item("c")],
		}]
	}

	fn op_params(op: TodoOp) -> TodoParams {
		TodoParams { op: Some(op), ..Default::default() }
	}

	fn contents(phases: &[TodoPhase]) -> Vec<&str> {
		phases
			.iter()
			.flat_map(|phase| phase.tasks.iter().map(|task| task.content.as_str()))
			.collect()
	}

	fn status_of(phases: &[TodoPhase], content: &str) -> TodoStatus {
		phases
			.iter()
			.flat_map(|phase| phase.tasks.iter())
			.find(|task| task.content == content)
			.expect("task exists")
			.status
	}

	#[test]
	fn done_drop_rm_without_target_error_and_preserve_list() {
		for op in [TodoOp::Done, TodoOp::Drop, TodoOp::Rm] {
			let previous = fixture();
			let (updated, errors) = apply_todo_params(&previous, &op_params(op));
			assert_eq!(errors.len(), 1, "{op:?} errors: {errors:?}");
			assert!(
				errors[0].contains("requires a task or phase target"),
				"{op:?} message: {}",
				errors[0]
			);
			// Nothing mutated: no task completed/abandoned/removed.
			assert_eq!(contents(&updated), contents(&previous), "{op:?} contents preserved");
			assert!(
				updated
					.iter()
					.flat_map(|phase| phase.tasks.iter())
					.all(|task| !matches!(task.status, TodoStatus::Completed | TodoStatus::Abandoned)),
				"{op:?} statuses preserved: {updated:?}"
			);
		}
	}

	#[test]
	fn block_unblock_without_target_still_error() {
		for op in [TodoOp::Block, TodoOp::Unblock] {
			let (updated, errors) = apply_todo_params(&fixture(), &op_params(op));
			assert_eq!(errors.len(), 1, "{op:?} errors: {errors:?}");
			assert!(errors[0].contains("requires a task or phase target"), "{op:?}: {}", errors[0]);
			assert_eq!(contents(&updated), vec!["a", "b", "c"]);
		}
	}

	#[test]
	fn targeted_done_drop_rm_still_apply() {
		// Single task target.
		let mut params = op_params(TodoOp::Done);
		params.task = Some("a".to_string());
		let (updated, errors) = apply_todo_params(&fixture(), &params);
		assert!(errors.is_empty(), "{errors:?}");
		assert_eq!(status_of(&updated, "a"), TodoStatus::Completed);
		assert_eq!(status_of(&updated, "c"), TodoStatus::Pending);

		// Explicit phase target applies to that phase only.
		let mut params = op_params(TodoOp::Drop);
		params.phase = Some("P1".to_string());
		let (updated, errors) = apply_todo_params(&fixture(), &params);
		assert!(errors.is_empty(), "{errors:?}");
		assert_eq!(status_of(&updated, "a"), TodoStatus::Abandoned);
		assert_eq!(status_of(&updated, "b"), TodoStatus::Abandoned);
		assert_eq!(status_of(&updated, "c"), TodoStatus::InProgress);

		// Rm by task removes only that task.
		let mut params = op_params(TodoOp::Rm);
		params.task = Some("b".to_string());
		let (updated, errors) = apply_todo_params(&fixture(), &params);
		assert!(errors.is_empty(), "{errors:?}");
		assert_eq!(contents(&updated), vec!["a", "c"]);
	}
}
