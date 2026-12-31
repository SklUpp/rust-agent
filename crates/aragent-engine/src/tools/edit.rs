use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_nonempty_str, required_present_str, required_str},
	details::{EditBatchDetails, EditBatchEntry, EditHashlineDetails, PerFileDetails, to_value},
	diff::{DiffOp, details_with_diff_warnings, diff_ops, edit_context, numbered_diff},
	domain::{ApiError, ErrorCode, Result},
	edit_core::{
		EditEngine, EditMode, PreparedFile, hashline::parse_hashline, publish_prepared_files,
		publish_snapshot, rollback_note, r#virtual::CommitFailure,
	},
	ports::{Tool, ToolContext, ToolExecution, is_cancelled},
};

/// Cap on same-file batch entries (`edits`): entries apply
/// sequentially in memory, so the batch length is the only
/// unbounded multiplier a single call can request.
const MAX_BATCH_EDITS: usize = 100;

/// Single-line corrective hint for any invalid key combination.
const INVALID_FORM_ERROR: &str = "edit requires exactly one form: replace {path, old, new}, batch \
                                  {path, edits: [{old, new}, ...]}, or hashline {input} (Hashline \
                                  mode only); provide keys of one form only";

/// The three argument forms of the `edit` tool. Exactly one form
/// must be present: single `{old, new}`, batch `{edits}`, or the
/// hashline `{input}` payload (hashline mode only, checked at
/// execute time because `validate` has no settings).
enum EditForm {
	Replace { path: String, entries: Vec<(String, String)>, is_batch: bool },
	Hashline { input: String, path: Option<String> },
}

/// Parse and validate the argument forms. Size caps are checked
/// per entry (or for the whole hashline payload) against
/// `max_text_bytes`.
fn parse_form(args: &Value, max_text_bytes: usize) -> Result<EditForm> {
	ensure_only_keys(args, &["path", "old", "new", "edits", "input"])?;
	let has_input = args.get("input").is_some_and(|value| !value.is_null());
	let has_edits = args.get("edits").is_some_and(|value| !value.is_null());
	let has_single = args.get("old").is_some() || args.get("new").is_some();
	if has_input && (has_single || has_edits) {
		return Err(ApiError::invalid_request(INVALID_FORM_ERROR));
	}
	if has_input {
		let input = required_str(args, "input")?;
		if input.len() > max_text_bytes {
			return Err(ApiError::invalid_request("hashline input exceeds maximum size"));
		}
		let path = match args.get("path") {
			None | Some(Value::Null) => None,
			Some(_) => Some(required_nonempty_str(args, "path")?.to_string()),
		};
		return Ok(EditForm::Hashline { input: input.to_string(), path });
	}
	let path = required_nonempty_str(args, "path")?.to_string();
	match (has_single, has_edits) {
		(true, true) => Err(ApiError::invalid_request(INVALID_FORM_ERROR)),
		(false, false) => Err(ApiError::invalid_request(INVALID_FORM_ERROR)),
		(true, false) => {
			let old = required_present_str(args, "old")?;
			let new = required_str(args, "new")?;
			if old.len() > max_text_bytes || new.len() > max_text_bytes {
				return Err(ApiError::invalid_request("edit text exceeds maximum size"));
			}
			Ok(EditForm::Replace {
				path,
				entries: vec![(old.to_string(), new.to_string())],
				is_batch: false,
			})
		},
		(false, true) => {
			let entries = args
				.get("edits")
				.and_then(Value::as_array)
				.ok_or_else(|| ApiError::invalid_request("edits must be an array"))?;
			if entries.is_empty() {
				return Err(ApiError::invalid_request("edits must not be empty"));
			}
			if entries.len() > MAX_BATCH_EDITS {
				return Err(ApiError::invalid_request(format!(
					"edits has {} entries, exceeding the maximum of {MAX_BATCH_EDITS}",
					entries.len()
				)));
			}
			let mut parsed = Vec::with_capacity(entries.len());
			for (index, entry) in entries.iter().enumerate() {
				ensure_only_keys(entry, &["old", "new"]).map_err(|error| {
					ApiError::invalid_request(format!("edits[{index}]: {}", error.message))
				})?;
				let old = required_present_str(entry, "old").map_err(|error| {
					ApiError::invalid_request(format!("edits[{index}]: {}", error.message))
				})?;
				let new = required_str(entry, "new").map_err(|error| {
					ApiError::invalid_request(format!("edits[{index}]: {}", error.message))
				})?;
				parsed.push((old.to_string(), new.to_string()));
			}
			for (old, new) in &parsed {
				if old.len() > max_text_bytes || new.len() > max_text_bytes {
					return Err(ApiError::invalid_request("edit text exceeds maximum size"));
				}
			}
			Ok(EditForm::Replace { path, entries: parsed, is_batch: true })
		},
	}
}

/// `edit` tool: replace exactly one occurrence of `old` with
/// `new` (through the edit-core matcher ladder), or apply a
/// same-file batch `edits: [{old, new}, …]` sequentially in
/// memory with a single commit, or — in Hashline mode only —
/// apply a `{input}` payload of `[PATH#TAG]` sections. Exactly
/// one form must be present. Prepare failures apply nothing;
/// commit failures roll back and say so.
pub struct EditTool;

impl Tool for EditTool {
	fn name(&self) -> &str {
		"edit"
	}

	fn description(&self) -> &str {
		"Replace one occurrence of old text, or a sequential batch via edits. In Hashline mode use \
		 {input} with [PATH#TAG] sections."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"path": {"type": "string"},
				"old": {"type": "string"},
				"new": {"type": "string"},
				"edits": {
					"type": "array",
					"items": {
						"type": "object",
						"properties": {
							"old": {"type": "string"},
							"new": {"type": "string"}
						},
						"required": ["old", "new"],
						"additionalProperties": false
					}
				},
				"input": {"type": "string", "description": "Hashline payload ([PATH#TAG] sections)"}
			},
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		if let Some(input) = args.get("input").and_then(Value::as_str) {
			let sections = input
				.lines()
				.filter(|line| line.trim_start().starts_with('['))
				.count();
			if sections > 0 {
				format!("edit [hashline: {sections} section(s)]")
			} else {
				"edit [hashline]".to_string()
			}
		} else {
			format!("edit {}", args.get("path").and_then(Value::as_str).unwrap_or("?"))
		}
	}

	fn matcher_digest(&self, args: &Value) -> Option<String> {
		if let Some(input) = args.get("input").and_then(Value::as_str) {
			return Some(input.to_string());
		}
		let entries = self.matcher_entries(args);
		if entries.is_empty() {
			None
		} else {
			Some(entries.join("\n"))
		}
	}

	fn matcher_entries(&self, args: &Value) -> Vec<String> {
		if let Some(input) = args.get("input").and_then(Value::as_str) {
			return vec![input.to_string()];
		}
		if let Some(edits) = args.get("edits").and_then(Value::as_array) {
			return edits
				.iter()
				.filter_map(|edit| edit.get("new").and_then(Value::as_str).map(str::to_string))
				.collect();
		}
		match args.get("new").and_then(Value::as_str) {
			Some(new) => vec![new.to_string()],
			None => Vec::new(),
		}
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		let _ = parse_form(args, max_text_bytes)?;
		Ok(())
	}

	fn prepare(&self, args: &Value, max_text_bytes: usize) -> Result<crate::ports::ParsedArgs> {
		match parse_form(args, max_text_bytes)? {
			EditForm::Replace { path, entries, is_batch } => {
				Ok(crate::ports::ParsedArgs::EditReplace { path, entries, is_batch })
			},
			EditForm::Hashline { input, path } => {
				Ok(crate::ports::ParsedArgs::EditHashline { input, path })
			},
		}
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
			match parse_form(&args, ctx.limits.max_text_bytes)? {
				EditForm::Replace { path, entries, is_batch } => {
					execute_replace(ctx, &path, &entries, is_batch).await
				},
				EditForm::Hashline { input, path } => {
					execute_hashline(ctx, &input, path.as_deref()).await
				},
			}
		})
	}

	fn execute_parsed<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		parsed: crate::ports::ParsedArgs,
		_raw_args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			if is_cancelled(&ctx.cancel) {
				return Err(ApiError::cancelled());
			}
			match parsed {
				crate::ports::ParsedArgs::EditReplace { path, entries, is_batch } => {
					execute_replace(ctx, &path, &entries, is_batch).await
				},
				crate::ports::ParsedArgs::EditHashline { input, path } => {
					execute_hashline(ctx, &input, path.as_deref()).await
				},
				_ => Err(ApiError::internal("mismatched parsed arguments for edit")),
			}
		})
	}
}

/// Omission-placeholder warnings for every replacement `new` text,
/// numbered by line within that replacement.
fn omission_warnings(path: &str, entries: &[(String, String)]) -> Vec<String> {
	entries
		.iter()
		.flat_map(|(_, new)| crate::edit_core::omission::find(path, new))
		.map(|(line, excerpt)| {
			format!("{path}: replacement line {line}: omission placeholder detected: {excerpt}")
		})
		.collect()
}

async fn execute_replace(
	ctx: &ToolContext<'_>,
	path: &str,
	entries: &[(String, String)],
	is_batch: bool,
) -> Result<ToolExecution> {
	let total = entries.len();
	let mut engine = EditEngine::new(ctx.workspace.as_ref(), ctx.cancel.clone(), ctx.edit_settings);
	engine.set_snapshot_store(ctx.snapshots.clone());
	let prepared = match engine.prepare_replace(path, entries).await {
		Ok(prepared) => prepared,
		Err(failure) if !is_batch => return Err(failure.error),
		Err(failure) => {
			// The batch is prepare-all: a failed entry means no
			// entry was written, so the diff is empty and every
			// entry is reported NOT applied.
			let message = format!(
				"Error editing {path} (entry {} of {total}): {}",
				failure.index + 1,
				failure.error.message
			);
			let mut execution =
				ToolExecution::failed(ApiError::new(failure.error.code.clone(), message.clone()));
			execution.content = Some(format!(
				"{message}\nNo entries applied. Entries 1-{total} NOT applied; re-read the file \
				 before retrying."
			));
			execution.details = Some(to_value(&batch_details(
				path,
				"",
				"",
				entries,
				0,
				Some(failure.index),
				&failure.error.message,
				&[],
			)));
			return Ok(execution);
		},
	};
	match engine.commit().await {
		Ok(_report) => {
			publish_snapshot(ctx.snapshots.as_ref(), ctx.workspace.root(), path, &prepared.after);
			let mut warnings = if ctx.edit_settings.syntax_check {
				crate::syntax_check::syntax_delta(path, &prepared.before, &prepared.after)
			} else {
				Vec::new()
			};
			warnings.extend(omission_warnings(path, entries));
			let warning_suffix = if warnings.is_empty() {
				String::new()
			} else {
				format!("\n{}", warnings.join("\n"))
			};
			if !is_batch {
				let (before_context, after_context) = edit_context(&prepared.before, &entries[0].0);
				let (kept, dropped) = crate::tools::read::cap_warning_list(&warnings);
				let capped = if warnings.is_empty() {
					(None, None)
				} else {
					(Some(kept), (dropped > 0).then_some(dropped))
				};
				Ok(ToolExecution::success(format!("ok{warning_suffix}"), false)
					.with_edit_context(before_context, after_context)
					.with_details(Some(details_with_diff_warnings(
						path,
						&prepared.before,
						&prepared.after,
						capped.0,
						capped.1,
					))))
			} else {
				let content = format!("{}{warning_suffix}", vec!["ok"; total].join("\n\n"));
				let details = batch_details(
					path,
					&prepared.before,
					&prepared.after,
					entries,
					total,
					None,
					"",
					&warnings,
				);
				Ok(ToolExecution::success(content, false).with_details(Some(to_value(&details))))
			}
		},
		Err(commit_failure) => Ok(replace_commit_failure(
			path,
			entries,
			is_batch,
			&prepared.before,
			&prepared.after,
			&commit_failure,
			ctx.edit_settings.syntax_check,
		)),
	}
}

fn replace_commit_failure(
	path: &str,
	entries: &[(String, String)],
	is_batch: bool,
	before: &str,
	after: &str,
	commit_failure: &CommitFailure,
	syntax_check: bool,
) -> ToolExecution {
	let total = entries.len();
	let report = &commit_failure.report;
	let still_applied = report.not_rolled_back.iter().any(|rolled| rolled == path);
	let applied_count = if still_applied { total } else { 0 };
	let actual_after = if still_applied { after } else { before };
	let warnings = if still_applied {
		let mut warnings = if syntax_check {
			crate::syntax_check::syntax_delta(path, before, after)
		} else {
			Vec::new()
		};
		warnings.extend(omission_warnings(path, entries));
		warnings
	} else {
		Vec::new()
	};
	let mut details =
		batch_details(path, before, actual_after, entries, applied_count, None, "", &warnings);
	if !report.rolled_back.is_empty() {
		details.rolled_back = Some(report.rolled_back.clone());
	}
	if !report.not_rolled_back.is_empty() {
		details.not_rolled_back = Some(report.not_rolled_back.clone());
	}
	let message = format!("Error editing {path}: {}", commit_failure.error.message);
	let note = rollback_note(report);
	let warning_suffix = if warnings.is_empty() {
		String::new()
	} else {
		format!("\n{}", warnings.join("\n"))
	};
	let content = if is_batch && !still_applied {
		format!(
			"{message}\n{note}Entries 1-{total} NOT applied; re-read the file before \
			 retrying.{warning_suffix}"
		)
	} else {
		format!("{message}\n{note}Re-read the file before retrying.{warning_suffix}")
	};
	let mut execution =
		ToolExecution::failed(ApiError::new(commit_failure.error.code.clone(), message));
	execution.content = Some(content);
	execution.details = Some(to_value(&details));
	execution
}

/// Aggregate details for a batch: the numbered diff from the first
/// pre-state to the last post-state, per-entry applied flags, the
/// applied count, and (on failure) the 0-based `failedIndex`.
fn batch_details(
	path: &str,
	before: &str,
	after: &str,
	entries: &[(String, String)],
	applied: usize,
	failed_index: Option<usize>,
	failed_message: &str,
	warnings: &[String],
) -> EditBatchDetails {
	let (diff, first_changed_line) = numbered_diff(before, after);
	let entry_values: Vec<EditBatchEntry> = entries
		.iter()
		.enumerate()
		.map(|(index, _)| {
			let error = if Some(index) == failed_index {
				Some(failed_message.to_string())
			} else {
				None
			};
			EditBatchEntry {
				index:   Some(index),
				applied: Some(index < applied),
				error:   Some(error),
			}
		})
		.collect();
	let (warnings, warnings_truncated) = if warnings.is_empty() {
		(None, None)
	} else {
		let (kept, dropped) = crate::tools::read::cap_warning_list(warnings);
		(Some(kept), (dropped > 0).then_some(dropped))
	};
	EditBatchDetails {
		path: Some(path.to_string()),
		diff: Some(diff),
		first_changed_line,
		entries: Some(entry_values),
		applied_count: Some(applied),
		failed_index,
		rolled_back: None,
		not_rolled_back: None,
		warnings,
		warnings_truncated,
	}
}

async fn execute_hashline(
	ctx: &ToolContext<'_>,
	input: &str,
	path: Option<&str>,
) -> Result<ToolExecution> {
	if ctx.edit_settings.mode != EditMode::Hashline {
		return Err(ApiError::invalid_request(format!(
			"edit {{input}} (hashline) requires Hashline edit mode, current mode is {}; use \
			 apply_patch for an atomic multi-file edit, or parallel edit calls with path+edits for \
			 same-file batches",
			ctx.edit_settings.mode.label()
		)));
	}
	let sections = parse_hashline(input)?;
	if let Some(expected) = path {
		if let Some(section) = sections.iter().find(|section| section.path != expected) {
			return Err(ApiError::invalid_request(format!(
				"path {expected} does not match hashline section path {}",
				section.path
			)));
		}
	}
	let mut engine = EditEngine::new(ctx.workspace.as_ref(), ctx.cancel.clone(), ctx.edit_settings);
	engine.set_hashline_registers(ctx.hashline_registers.clone());
	engine.set_snapshot_store(ctx.snapshots.clone());
	let mut prepared = match engine.prepare_hashline(&sections).await {
		Ok(prepared) => prepared,
		Err(failure) if failure.error.code == ErrorCode::Conflict => {
			let path = sections
				.get(failure.index)
				.or_else(|| sections.first())
				.map(|section| section.path.clone())
				.unwrap_or_default();
			let hint = hashline_failure_hint(ctx);
			return Ok(hashline_miss_execution(failure.error, path, hint));
		},
		Err(failure) => return Err(failure.error),
	};
	// Omission placeholders introduced by this edit warn like the
	// other paths: only lines the edit added (vs the staged before),
	// and never for brand-new files (write-create semantics).
	use std::collections::{HashMap, HashSet};
	for file in &mut prepared {
		if file.kind == "delete" || file.before.is_empty() || file.after.is_empty() {
			continue;
		}
		let mut before_counts: HashMap<&str, usize> = HashMap::new();
		for line in file.before.lines() {
			*before_counts.entry(line).or_default() += 1;
		}
		let mut added_lines: HashSet<usize> = HashSet::new();
		for (index, line) in file.after.lines().enumerate() {
			match before_counts.get_mut(line) {
				Some(count) if *count > 0 => {
					*count -= 1;
				},
				_ => {
					added_lines.insert(index + 1);
				},
			}
		}
		if added_lines.is_empty() {
			continue;
		}
		let path = file.path.clone();
		let mut extra: Vec<String> = crate::edit_core::omission::find(&path, &file.after)
			.into_iter()
			.filter(|(line_no, _)| added_lines.contains(line_no))
			.map(|(line_no, excerpt)| {
				format!("{path}:{line_no}: omission placeholder detected: {excerpt}")
			})
			.collect();
		file.warnings.append(&mut extra);
	}
	match engine.commit().await {
		Ok(_report) => {
			publish_prepared_files(ctx.snapshots.as_ref(), ctx.workspace.root(), &prepared);
			ctx.hashline_failures
				.store(0, std::sync::atomic::Ordering::SeqCst);
			Ok(hashline_success(&prepared, ctx.edit_settings.hashline_post_context_lines.min(40)))
		},
		Err(commit_failure) => {
			let mut execution = hashline_commit_failure(&prepared, &commit_failure);
			append_hashline_hint(&mut execution, hashline_failure_hint(ctx));
			Ok(execution)
		},
	}
}

/// Increments the consecutive-failure counter and returns the one-time
/// `apply_patch` fallback hint at the first failure where the
/// threshold is reached and `apply_patch` is on the roster (a series
/// suppressed while the tool was disabled fires on the first failure
/// after re-enable; emitting resets the counter for the next series).
fn hashline_failure_hint(ctx: &ToolContext<'_>) -> Option<String> {
	let failures = ctx
		.hashline_failures
		.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
		+ 1;
	let threshold = ctx.edit_settings.hashline_fallback_after;
	if threshold > 0 && failures >= threshold && ctx.edit_settings.apply_patch_available {
		ctx.hashline_failures
			.store(0, std::sync::atomic::Ordering::SeqCst);
		Some(format!(
			"Hashline has failed {threshold} times in a row this session — consider `apply_patch` \
			 with a {{input}} V4A envelope for this edit (available in every edit mode), or re-read \
			 the file and retry with a fresh tag."
		))
	} else {
		None
	}
}

fn append_hashline_hint(execution: &mut ToolExecution, hint: Option<String>) {
	let Some(hint) = hint else {
		return;
	};
	let mut content = execution.content.take().unwrap_or_default();
	if !content.is_empty() {
		content.push_str("\n\n");
	}
	content.push_str(&hint);
	execution.content = Some(content);
}

/// Hash-miss prepare failure shaped as `ToolExecution::failed` with
/// `EditHashlineDetails` (no auto-rescue, no turn abort).
fn hashline_miss_execution(error: ApiError, path: String, hint: Option<String>) -> ToolExecution {
	let message = error.message.clone();
	let mut execution = ToolExecution::failed(error);
	let mut content = message.clone();
	if let Some(hint) = hint {
		content.push_str("\n\n");
		content.push_str(&hint);
	}
	execution.content = Some(content);
	let per_file = PerFileDetails {
		path:               Some(path.clone()),
		diff:               Some(String::new()),
		op:                 Some("hashline".to_string()),
		is_error:           Some(true),
		error_text:         Some(Some(message)),
		first_changed_line: None,
		warnings:           None,
		warnings_truncated: None,
	};
	let details = EditHashlineDetails {
		path:               Some(path.clone()),
		diff:               Some(String::new()),
		per_file_results:   Some(vec![per_file]),
		applied:            Some(Vec::new()),
		failed:             Some(vec![path]),
		mode:               Some("hashline".to_string()),
		warnings:           None,
		warnings_truncated: None,
		rolled_back:        None,
		not_rolled_back:    None,
	};
	execution.details = Some(to_value(&details));
	execution
}

/// Post-edit refresh window: numbered ` {n}|{text}` rows from the
/// post-edit text around the changed range, ±`width` lines, capped at
/// 40 lines per file.
fn hashline_refresh_window(before: &str, after: &str, width: usize) -> String {
	let width = width.min(40);
	let lines: Vec<&str> = after.lines().collect();
	if lines.is_empty() {
		return String::new();
	}
	let mut changed: Vec<usize> = Vec::new();
	for op in diff_ops(before, after) {
		match op {
			DiffOp::Delete { new_line, .. } => changed.push(new_line),
			DiffOp::Insert { new_line, .. } => changed.push(new_line),
			DiffOp::Context { .. } => {},
		}
	}
	let Some(min_line) = changed.iter().copied().min() else {
		return String::new();
	};
	let Some(max_line) = changed.iter().copied().max() else {
		return String::new();
	};
	let line_count = lines.len();
	let min_line = min_line.clamp(1, line_count);
	let max_line = max_line.clamp(1, line_count);
	let mut start = min_line.saturating_sub(width).max(1);
	let mut end = max_line.saturating_add(width).min(line_count);
	let span = end.saturating_sub(start) + 1;
	if span > 40 {
		// Shrink only outer context: the changed lines themselves
		// must stay inside the emitted window.
		let changed_span = max_line - min_line + 1;
		if changed_span >= 40 {
			start = min_line;
			end = (min_line + 39).min(line_count);
		} else {
			let extra = span - 40;
			let shrink_before = extra / 2;
			let shrink_after = extra - shrink_before;
			start = (start + shrink_before).min(min_line);
			end = end.saturating_sub(shrink_after).max(max_line);
		}
	}
	let mut out = Vec::new();
	for line_no in start..=end {
		let text = lines.get(line_no - 1).copied().unwrap_or("");
		out.push(format!(" {line_no}|{text}"));
	}
	out.join("\n")
}

fn hashline_per_file(f: &PreparedFile, error_text: Option<String>) -> PerFileDetails {
	let (diff, first_changed_line) = if error_text.is_some() {
		(String::new(), None)
	} else {
		numbered_diff(&f.before, &f.after)
	};
	let (warnings, warnings_truncated) = if f.warnings.is_empty() {
		(None, None)
	} else {
		let (kept, dropped) = crate::tools::read::cap_warning_list(&f.warnings);
		(Some(kept), (dropped > 0).then_some(dropped))
	};
	PerFileDetails {
		path: Some(f.path.clone()),
		diff: Some(diff),
		op: Some(f.kind.to_string()),
		is_error: Some(error_text.is_some()),
		error_text: Some(error_text),
		first_changed_line,
		warnings,
		warnings_truncated,
	}
}

fn hashline_header(f: &PreparedFile) -> String {
	match (f.kind, &f.new_tag) {
		("delete", _) => format!("[{}] deleted", f.path),
		(_, Some(tag)) => format!("[{}#{tag}]", f.path),
		_ => format!("[{}]", f.path),
	}
}

fn hashline_success(prepared: &[PreparedFile], post_context_lines: usize) -> ToolExecution {
	let mut segments: Vec<String> = Vec::new();
	let mut aggregate_parts: Vec<String> = Vec::new();
	let mut per_file: Vec<PerFileDetails> = Vec::new();
	let mut applied: Vec<String> = Vec::new();
	for f in prepared {
		let (diff, _) = numbered_diff(&f.before, &f.after);
		let header = hashline_header(f);
		let window = hashline_refresh_window(&f.before, &f.after, post_context_lines);
		let header = if window.is_empty() {
			header
		} else {
			format!("{header}\n{window}")
		};
		let mut segment = if diff.is_empty() && f.kind == "move" {
			format!("{header}\nmoved from {}", f.source_path)
		} else if diff.is_empty() {
			header
		} else {
			format!("{header}\n{diff}")
		};
		for warning in &f.warnings {
			segment.push('\n');
			segment.push_str(warning);
		}
		segments.push(segment);
		if !diff.is_empty() {
			aggregate_parts.push(format!("{}\n{}", f.path, diff));
		}
		per_file.push(hashline_per_file(f, None));
		applied.push(f.path.clone());
	}
	// Owner plan: single-file hashline edit also exposes root
	// `warnings` (optional, skipped when empty) so the unified
	// warning channel reads one shape for one file.
	let (warnings, warnings_truncated) = if prepared.len() == 1 && !prepared[0].warnings.is_empty() {
		let (kept, dropped) = crate::tools::read::cap_warning_list(&prepared[0].warnings);
		(Some(kept), (dropped > 0).then_some(dropped))
	} else {
		(None, None)
	};
	let details = to_value(&EditHashlineDetails {
		path: Some(prepared.first().map_or(String::new(), |f| f.path.clone())),
		diff: Some(aggregate_parts.join("\n\n")),
		per_file_results: Some(per_file),
		applied: Some(applied),
		failed: Some(Vec::new()),
		mode: Some("hashline".to_string()),
		warnings,
		warnings_truncated,
		rolled_back: None,
		not_rolled_back: None,
	});
	ToolExecution::success(segments.join("\n\n"), false).with_details(Some(details))
}

fn hashline_commit_failure(
	prepared: &[PreparedFile],
	commit_failure: &CommitFailure,
) -> ToolExecution {
	let report = &commit_failure.report;
	let mut per_file: Vec<PerFileDetails> = Vec::new();
	let mut applied: Vec<String> = Vec::new();
	let mut failed: Vec<String> = Vec::new();
	for f in prepared {
		if report.not_rolled_back.contains(&f.path) {
			per_file.push(hashline_per_file(f, None));
			applied.push(f.path.clone());
		} else {
			let error_text = if report.rolled_back.contains(&f.path) {
				format!("rolled back after commit failure: {}", commit_failure.error.message)
			} else {
				commit_failure.error.message.clone()
			};
			per_file.push(hashline_per_file(f, Some(error_text)));
			failed.push(f.path.clone());
		}
	}
	let message = format!(
		"Error editing {}: {}",
		prepared.first().map_or("?", |f| f.path.as_str()),
		commit_failure.error.message
	);
	let mut execution =
		ToolExecution::failed(ApiError::new(commit_failure.error.code.clone(), message.clone()));
	execution.content = Some(format!(
		"{message}\n{}Files NOT applied: {}; re-read the affected files before retrying.",
		rollback_note(report),
		failed.join(", ")
	));
	let details = EditHashlineDetails {
		path:               Some(prepared.first().map_or(String::new(), |f| f.path.clone())),
		diff:               Some(String::new()),
		per_file_results:   Some(per_file),
		applied:            Some(applied),
		failed:             Some(failed),
		mode:               Some("hashline".to_string()),
		warnings:           None,
		warnings_truncated: None,
		rolled_back:        (!report.rolled_back.is_empty()).then(|| report.rolled_back.clone()),
		not_rolled_back:    (!report.not_rolled_back.is_empty())
			.then(|| report.not_rolled_back.clone()),
	};
	execution.details = Some(to_value(&details));
	execution
}

#[cfg(test)]
mod tests {
	use std::{collections::HashMap, sync::Arc};

	use serde_json::json;

	use super::*;
	use crate::{
		domain::ErrorCode,
		edit_core::{EditSettings, text::DecodedText},
		ports::{
			AstGrepOutput, FileSearch, GlobOutput, GrepOutput, GrepRequest, ToolLimits, Workspace,
			slice_read_text,
		},
		tools::{ReadTool, prepare_call},
	};

	struct MemoryWorkspace {
		files: std::sync::Mutex<HashMap<String, String>>,
	}

	#[async_trait::async_trait]
	impl Workspace for MemoryWorkspace {
		async fn read_text(
			&self,
			path: &str,
			offset: Option<i64>,
			limit: Option<usize>,
		) -> Result<String> {
			let text = self
				.files
				.lock()
				.expect("files lock")
				.get(path)
				.cloned()
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
			slice_read_text(&text, offset, limit)
		}

		async fn write_text(&self, path: &str, content: &str) -> Result<()> {
			self
				.files
				.lock()
				.expect("files lock")
				.insert(path.to_string(), content.to_string());
			Ok(())
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Err(ApiError::internal("unused: edit goes through edit_core"))
		}

		async fn remove_file(&self, rel: &str) -> Result<()> {
			self
				.files
				.lock()
				.expect("files lock")
				.remove(rel)
				.map(|_| ())
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))
		}
	}

	struct FakeFileSearch;

	#[async_trait::async_trait]
	impl FileSearch for FakeFileSearch {
		async fn list_files(
			&self,
			_pattern: Option<&str>,
			_sub_path: Option<&str>,
			_hidden: bool,
			_gitignore: bool,
			_limit: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<GlobOutput> {
			Ok(GlobOutput::default())
		}

		async fn grep_text(
			&self,
			_request: &GrepRequest,
			_cancel: crate::ports::CancelSignal,
		) -> Result<GrepOutput> {
			Ok(GrepOutput::default())
		}

		async fn ast_grep_text(
			&self,
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<AstGrepOutput> {
			Ok(AstGrepOutput::default())
		}
	}

	fn test_ctx(
		files: &[(&str, &str)],
	) -> (ToolContext<'static>, Arc<MemoryWorkspace>, tokio::sync::watch::Sender<bool>) {
		let (tx, rx) = tokio::sync::watch::channel(false);
		let workspace = Arc::new(MemoryWorkspace {
			files: std::sync::Mutex::new(
				files
					.iter()
					.map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
					.collect(),
			),
		});
		let ctx = ToolContext::new(
			workspace.clone(),
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_000_000),
		);
		(ctx, workspace, tx)
	}

	fn hashline_ctx<'a>(ctx: &'a ToolContext<'a>, enforce_seen_lines: bool) -> ToolContext<'a> {
		let mut ctx = ctx.clone();
		ctx.edit_settings = EditSettings {
			mode: EditMode::Hashline,
			enforce_seen_lines,
			syntax_check: true,
			..EditSettings::default()
		};
		ctx
	}

	fn file_text(workspace: &MemoryWorkspace, path: &str) -> String {
		workspace
			.files
			.lock()
			.expect("files lock")
			.get(path)
			.cloned()
			.unwrap_or_default()
	}

	fn tag_of(text: &str) -> String {
		DecodedText::decode(text).expect("decode").content_tag()
	}

	#[tokio::test]
	async fn batch_success_aggregates_diff_and_ok_sections() {
		let (ctx, workspace, _tx) = test_ctx(&[("a.txt", "one\ntwo\nthree\n")]);
		let result = EditTool
			.execute(
				&ctx,
				json!({"path": "a.txt", "edits": [
					{"old": "one", "new": "1"},
					{"old": "three", "new": "3"}
				]}),
			)
			.await
			.expect("batch executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(result.content.as_deref(), Some("ok\n\nok"));
		assert_eq!(file_text(&workspace, "a.txt"), "1\ntwo\n3\n");
		let details = result.details.expect("details");
		let diff = details["diff"].as_str().expect("diff");
		assert!(diff.contains("-1|one"), "diff: {diff}");
		assert!(diff.contains("+1|1"), "diff: {diff}");
		assert!(diff.contains("-3|three"), "diff: {diff}");
		assert!(diff.contains("+3|3"), "diff: {diff}");
		assert_eq!(details["appliedCount"], 2);
		assert_eq!(details["entries"].as_array().expect("entries").len(), 2);
		assert!(details.get("failedIndex").is_none());
	}

	#[tokio::test]
	async fn replacement_with_omission_warns_without_blocking() {
		let (ctx, workspace, _tx) = test_ctx(&[("src/a.rs", "fn a() {}\n")]);
		let replacement = "fn a() {\n\t// ... rest of file ...\n}";
		let result = EditTool
			.execute(&ctx, json!({"path": "src/a.rs", "old": "fn a() {}", "new": replacement}))
			.await
			.expect("edit executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert!(content.starts_with("ok\n"), "{content}");
		assert!(
			content.contains("src/a.rs: replacement line 2: omission placeholder detected"),
			"{content}"
		);
		let details = result.details.expect("details");
		assert!(
			details["warnings"]
				.as_array()
				.is_some_and(|warnings| warnings.iter().any(|warning| warning
					.as_str()
					.is_some_and(|warning| warning.contains("omission placeholder")))),
			"{details}"
		);
		assert_eq!(file_text(&workspace, "src/a.rs"), format!("{replacement}\n"));
	}

	#[tokio::test]
	async fn replacement_ordinary_comment_does_not_warn() {
		let (ctx, workspace, _tx) = test_ctx(&[("src/a.rs", "fn a() {}\n")]);
		let result = EditTool
			.execute(
				&ctx,
				json!({"path": "src/a.rs", "old": "fn a() {}", "new": "fn a() {\n\t// TODO: ... fix later\n}"}),
			)
			.await
			.expect("edit executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(result.content.as_deref(), Some("ok"));
		let details = result.details.expect("details");
		assert!(details.get("warnings").is_none(), "{details}");
		assert_eq!(file_text(&workspace, "src/a.rs"), "fn a() {\n\t// TODO: ... fix later\n}\n");
	}

	#[tokio::test]
	async fn hashline_added_omission_line_warns() {
		let before = "fn a() {}\nfn b() {}\n";
		let (ctx, workspace, _tx) = test_ctx(&[("src/a.rs", before)]);
		let ctx = hashline_ctx(&ctx, false);
		let input = format!(
			"[src/a.rs#{}]\nPUT 2.=2:\n-fn b() {{}}\n+// ... rest of file ...\n",
			tag_of(before)
		);
		let result = EditTool
			.execute(&ctx, json!({"input": input}))
			.await
			.expect("edit executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert!(content.contains("omission placeholder detected"), "{content}");
		assert_eq!(file_text(&workspace, "src/a.rs"), "fn a() {}\n// ... rest of file ...\n");
	}

	#[tokio::test]
	async fn hashline_preserved_omission_line_does_not_warn() {
		let before = "fn a() {}\n// ... rest of file ...\n";
		let (ctx, workspace, _tx) = test_ctx(&[("src/a.rs", before)]);
		let ctx = hashline_ctx(&ctx, false);
		let input =
			format!("[src/a.rs#{}]\nPUT 1.=1:\n-fn a() {{}}\n+fn a2() {{}}\n", tag_of(before));
		let result = EditTool
			.execute(&ctx, json!({"input": input}))
			.await
			.expect("edit executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert!(!content.contains("omission placeholder"), "{content}");
		assert_eq!(file_text(&workspace, "src/a.rs"), "fn a2() {}\n// ... rest of file ...\n");
	}

	#[tokio::test]
	async fn hashline_empty_existing_file_omission_does_not_warn() {
		// The before.is_empty() guard: placeholder lines in an
		// initially-empty file warn nowhere (write-create parity).
		let (ctx, workspace, _tx) = test_ctx(&[("src/empty.rs", "")]);
		let ctx = hashline_ctx(&ctx, false);
		let input = format!("[src/empty.rs#{}]\nPUT 1.=1:\n+// ... existing code ...\n", tag_of(""));
		let result = EditTool
			.execute(&ctx, json!({"input": input}))
			.await
			.expect("edit executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert!(!content.contains("omission placeholder"), "{content}");
		// PUT on the phantom sole line of an empty file yields no
		// trailing newline (the original had none to restore).
		assert_eq!(file_text(&workspace, "src/empty.rs"), "// ... existing code ...");
	}

	#[tokio::test]
	async fn hashline_absent_file_is_rejected() {
		// Hashline has no create path: load() reports NotFound and
		// the tool fails without touching the workspace.
		let (ctx, workspace, _tx) = test_ctx(&[]);
		let ctx = hashline_ctx(&ctx, false);
		let input = format!("[src/new.rs#{}]\nPUT 1.=1:\n+// ... existing code ...\n", tag_of(""));
		let error = EditTool
			.execute(&ctx, json!({"input": input}))
			.await
			.expect_err("hashline must reject absent files");
		assert_eq!(error.code, ErrorCode::NotFound);
		assert_eq!(file_text(&workspace, "src/new.rs"), "");
	}

	#[tokio::test]
	async fn batch_second_entry_sees_prior_post_state() {
		let (ctx, workspace, _tx) = test_ctx(&[("a.txt", "a\n")]);
		let result = EditTool
			.execute(
				&ctx,
				json!({"path": "a.txt", "edits": [
					{"old": "a", "new": "b"},
					{"old": "b", "new": "c"}
				]}),
			)
			.await
			.expect("batch executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "a.txt"), "c\n");
	}

	#[tokio::test]
	async fn batch_second_entry_failure_applies_nothing() {
		// Prepare-all semantics (intentional change from the old
		// per-entry write-through): entry 2 failing in memory
		// leaves the file at its original content.
		let (ctx, workspace, _tx) = test_ctx(&[("a.txt", "one\ntwo\n")]);
		let result = EditTool
			.execute(
				&ctx,
				json!({"path": "a.txt", "edits": [
					{"old": "one", "new": "1"},
					{"old": "missing", "new": "x"},
					{"old": "two", "new": "2"}
				]}),
			)
			.await
			.expect("batch executes");
		assert!(!result.ok);
		let error = result.error.expect("error set");
		assert!(error.message.contains("Error editing a.txt (entry 2 of 3)"), "{}", error.message);
		let content = result.content.expect("content");
		assert!(content.contains("No entries applied."), "content: {content}");
		assert!(content.contains("NOT applied"), "content: {content}");
		assert!(content.contains("re-read the file"), "content: {content}");
		assert_eq!(file_text(&workspace, "a.txt"), "one\ntwo\n");
		let details = result.details.expect("details");
		assert_eq!(details["failedIndex"], 1);
		assert_eq!(details["appliedCount"], 0);
		assert_eq!(details["diff"].as_str().expect("diff").contains("-2|two"), false);
		assert_eq!(details["diff"].as_str().expect("diff").contains("+1|1"), false);
	}

	#[test]
	fn replace_commit_failure_omits_not_applied_note_when_entry_stayed_applied() {
		let entries = vec![("a\n".to_string(), "b\n".to_string())];
		let still_applied = CommitFailure {
			error:       ApiError::internal("disk full"),
			report:      crate::edit_core::r#virtual::CommitReport {
				applied:         vec!["a.txt".to_string()],
				rolled_back:     Vec::new(),
				not_rolled_back: vec!["a.txt".to_string()],
			},
			failed_path: Some("a.txt".to_string()),
		};
		let execution =
			replace_commit_failure("a.txt", &entries, true, "a\n", "b\n", &still_applied, true);
		let content = execution.content.expect("content");
		assert!(!content.contains("NOT applied"), "content: {content}");
		assert!(content.contains("NOT rolled back: a.txt"), "content: {content}");
		assert!(content.contains("Re-read the file before retrying"), "content: {content}");

		let rolled_back = CommitFailure {
			error:       ApiError::internal("disk full"),
			report:      crate::edit_core::r#virtual::CommitReport {
				applied:         Vec::new(),
				rolled_back:     vec!["a.txt".to_string()],
				not_rolled_back: Vec::new(),
			},
			failed_path: Some("a.txt".to_string()),
		};
		let execution =
			replace_commit_failure("a.txt", &entries, true, "a\n", "b\n", &rolled_back, true);
		let content = execution.content.expect("content");
		assert!(content.contains("Entries 1-1 NOT applied;"), "content: {content}");
	}

	#[tokio::test]
	async fn cancelled_before_start_applies_nothing() {
		let (ctx, workspace, tx) = test_ctx(&[("a.txt", "one\ntwo\n")]);
		let _ = tx.send(true);
		let error = EditTool
			.execute(
				&ctx,
				json!({"path": "a.txt", "edits": [
					{"old": "one", "new": "1"},
					{"old": "two", "new": "2"}
				]}),
			)
			.await
			.expect_err("cancelled");
		assert_eq!(error.code, ErrorCode::Cancelled);
		assert_eq!(file_text(&workspace, "a.txt"), "one\ntwo\n");
	}

	#[test]
	fn invalid_key_combinations_share_one_line_form_hint() {
		let tool = EditTool;
		let cases = [
			json!({"input": "[a.txt#AB12]\nPUT 1.=1:\n+x\n", "old": "a", "new": "b"}),
			json!({"path": "a.txt", "old": "a", "new": "b", "edits": [{"old": "a", "new": "b"}]}),
			json!({"path": "a.txt"}),
		];
		for args in cases {
			let error = tool
				.validate(&args, 1_000_000)
				.expect_err("invalid key combination");
			assert_eq!(error.code, ErrorCode::InvalidRequest);
			assert_eq!(error.message, INVALID_FORM_ERROR, "{args}");
			assert_eq!(error.message.lines().count(), 1, "{args}");
			for form in ["replace", "batch", "hashline"] {
				assert!(error.message.contains(form), "{form}: {}", error.message);
			}
		}
	}

	#[tokio::test]
	async fn validation_rejects_both_neither_empty_and_malformed_entries() {
		let tool = EditTool;
		let both =
			json!({"path": "a.txt", "old": "a", "new": "b", "edits": [{"old": "a", "new": "b"}]});
		assert!(tool.validate(&both, 1_000_000).is_err());
		assert!(tool.validate(&json!({"path": "a.txt"}), 1_000_000).is_err());
		assert!(
			tool
				.validate(&json!({"path": "a.txt", "edits": []}), 1_000_000)
				.is_err()
		);
		assert!(
			tool
				.validate(&json!({"path": "a.txt", "edits": "x"}), 1_000_000)
				.is_err()
		);
		let bogus = json!({"path": "a.txt", "edits": [{"old": "a", "new": "b", "bogus": 1}]});
		let error = tool
			.validate(&bogus, 1_000_000)
			.expect_err("bogus entry key");
		assert!(error.message.contains("bogus"), "{}", error.message);
		assert!(
			tool
				.validate(&json!({"path": "a.txt", "edits": [{"old": "a"}]}), 1_000_000)
				.is_err()
		);
		assert!(
			tool
				.validate(&json!({"path": "a.txt", "edits": [{"old": "", "new": "b"}]}), 1_000_000)
				.is_err()
		);
		assert!(
			tool
				.validate(&json!({"path": "a.txt", "edits": [{"old": "aaaa", "new": "b"}]}), 3)
				.is_err()
		);
		assert!(
			tool
				.validate(&json!({"path": "a.txt", "old": "a", "new": "b"}), 1_000_000)
				.is_ok()
		);
		assert!(
			tool
				.validate(&json!({"path": "a.txt", "old": "aaaa", "new": "b"}), 3)
				.is_err()
		);
		assert!(
			tool
				.validate(&json!({"path": "a.txt", "old": "a", "new": "b", "bogus": 1}), 1_000_000)
				.is_err()
		);
		// Hashline form: input alone (or with path) validates by
		// shape/size only; mixing forms fails here, malformed
		// payloads fail at execute time.
		let hashline = "[a.txt#AB12]\nPUT 1.=1:\n+x\n";
		assert!(
			tool
				.validate(&json!({"input": hashline}), 1_000_000)
				.is_ok()
		);
		assert!(
			tool
				.validate(&json!({"path": "a.txt", "input": hashline}), 1_000_000)
				.is_ok()
		);
		assert!(
			tool
				.validate(&json!({"input": hashline, "old": "a", "new": "b"}), 1_000_000)
				.is_err()
		);
		assert!(
			tool
				.validate(&json!({"input": "not hashline"}), 1_000_000)
				.is_ok(),
			"malformed hashline is rejected at execute time, not validation"
		);
		assert!(tool.validate(&json!({"input": hashline}), 3).is_err());
		let (base, _workspace, _tx) = test_ctx(&[("a.txt", "one\n")]);
		let ctx = hashline_ctx(&base, false);
		let error = EditTool
			.execute(&ctx, json!({"input": "not hashline"}))
			.await
			.expect_err("malformed hashline rejected in Hashline mode");
		assert!(error.message.contains("input must begin with"), "{}", error.message);
	}

	#[tokio::test]
	async fn single_form_still_works() {
		let (ctx, workspace, _tx) = test_ctx(&[("a.txt", "hello\n")]);
		let result = EditTool
			.execute(&ctx, json!({"path": "a.txt", "old": "hello", "new": "bye"}))
			.await
			.expect("single executes");
		assert!(result.ok);
		assert_eq!(result.content.as_deref(), Some("ok"));
		assert_eq!(file_text(&workspace, "a.txt"), "bye\n");
		assert!(
			result.details.expect("details")["diff"]
				.as_str()
				.expect("diff")
				.contains("+1|bye")
		);
		let head = ctx.snapshots.head("a.txt").expect("published snapshot");
		assert_eq!(head.raw_bytes(), Some(b"bye\n".as_slice()));
		assert_eq!(head.text, "bye\n");
	}

	#[tokio::test]
	async fn single_form_replace_ladder_and_mixed_eol() {
		let (ctx, workspace, _tx) = test_ctx(&[("a.txt", "x\r\ny\n")]);
		// Trailing-space rung: `old` carries a space the file line lacks.
		let result = EditTool
			.execute(&ctx, json!({"path": "a.txt", "old": "x ", "new": "z"}))
			.await
			.expect("ladder executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "a.txt"), "z\r\ny\n");
	}

	#[tokio::test]
	async fn hashline_form_requires_hashline_mode() {
		let (ctx, workspace, _tx) = test_ctx(&[("a.txt", "one\n")]);
		let payload = format!("[a.txt#{}]\nPUT 1.=1:\n+ONE\n", tag_of("one\n"));
		let error = EditTool
			.execute(&ctx, json!({"input": payload}))
			.await
			.expect_err("mode gate");
		assert!(error.message.contains("requires Hashline edit mode"), "{}", error.message);
		assert!(error.message.contains("apply_patch"), "{}", error.message);
		assert_eq!(file_text(&workspace, "a.txt"), "one\n");
	}

	#[tokio::test]
	async fn hashline_form_succeeds_and_chains_with_new_tag() {
		let (ctx, workspace, _tx) = test_ctx(&[("a.txt", "one\ntwo\n")]);
		let ctx = hashline_ctx(&ctx, false);
		let payload = format!("[a.txt#{}]\nPUT 1.=1:\n+ONE\n", tag_of("one\ntwo\n"));
		let result = EditTool
			.execute(&ctx, json!({"input": payload}))
			.await
			.expect("hashline executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "a.txt"), "ONE\ntwo\n");
		let content = result.content.expect("content");
		let new_tag = tag_of("ONE\ntwo\n");
		assert!(content.contains(&format!("[a.txt#{new_tag}]")), "content: {content}");
		assert!(content.contains("-1|one"), "content: {content}");
		assert!(content.contains("+1|ONE"), "content: {content}");
		let head = ctx.snapshots.head("a.txt").expect("published snapshot");
		assert_eq!(head.hash, new_tag);
		assert_eq!(head.raw_bytes(), Some(b"ONE\ntwo\n".as_slice()));
		let details = result.details.expect("details");
		assert_eq!(details["applied"], json!(["a.txt"]));
		assert_eq!(details["mode"], "hashline");
		// Chaining: the returned tag drives the next edit without
		// a re-read.
		let payload2 = format!("[a.txt#{new_tag}]\nPUT 2.=2:\n+TWO\n");
		let result2 = EditTool
			.execute(&ctx, json!({"input": payload2}))
			.await
			.expect("chain executes");
		assert!(result2.ok, "error: {:?}", result2.error);
		assert_eq!(file_text(&workspace, "a.txt"), "ONE\nTWO\n");
	}

	#[tokio::test]
	async fn read_then_hashline_edit_enforces_seen_lines() {
		let (base, workspace, _tx) = test_ctx(&[("a.txt", "one\ntwo\nthree\n")]);
		let read_ctx = hashline_ctx(&base, false);
		let whole = ReadTool
			.execute(&read_ctx, json!({"path": "a.txt"}))
			.await
			.expect("read whole");
		let whole_header = whole
			.content
			.expect("content")
			.lines()
			.next()
			.expect("header")
			.to_string();
		let edit_ctx = hashline_ctx(&base, true);
		let payload = format!("{whole_header}\nPUT 2.=2:\n+TWO\n");
		let result = EditTool
			.execute(&edit_ctx, json!({"input": payload}))
			.await
			.expect("whole read authorizes edit");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "a.txt"), "one\nTWO\nthree\n");

		// A range read proves only the displayed line: anchoring an unseen
		// line fails closed, and the unseen reveal lets a straight retry pass.
		let (base, workspace, _tx) = test_ctx(&[("a.txt", "one\ntwo\nthree\n")]);
		let read_ctx = hashline_ctx(&base, false);
		let ranged = ReadTool
			.execute(&read_ctx, json!({"path": "a.txt:1"}))
			.await
			.expect("read range");
		let range_header = ranged
			.content
			.expect("content")
			.lines()
			.next()
			.expect("header")
			.to_string();
		let edit_ctx = hashline_ctx(&base, true);
		let payload = format!("{range_header}\nPUT 2.=2:\n+TWO\n");
		let error = EditTool
			.execute(&edit_ctx, json!({"input": payload.clone()}))
			.await
			.expect_err("unseen line rejects");
		assert!(error.message.contains("never displayed"), "{}", error.message);
		assert_eq!(file_text(&workspace, "a.txt"), "one\ntwo\nthree\n");
		let retry = EditTool
			.execute(&edit_ctx, json!({"input": payload}))
			.await
			.expect("retry after reveal");
		assert!(retry.ok, "error: {:?}", retry.error);
		assert_eq!(file_text(&workspace, "a.txt"), "one\nTWO\nthree\n");
	}

	#[tokio::test]
	async fn stale_tag_recovery_uses_read_snapshot() {
		let (base, workspace, _tx) = test_ctx(&[("a.txt", "one\ntwo\nthree\n")]);
		let read_ctx = hashline_ctx(&base, false);
		let read = ReadTool
			.execute(&read_ctx, json!({"path": "a.txt"}))
			.await
			.expect("read");
		let header = read
			.content
			.expect("content")
			.lines()
			.next()
			.expect("header")
			.to_string();
		// External write shifts lines after the read: the old tag is stale,
		// and recovery remaps the anchor through the read snapshot.
		workspace
			.files
			.lock()
			.expect("files lock")
			.insert("a.txt".to_string(), "zero\none\ntwo\nthree\n".to_string());
		let edit_ctx = hashline_ctx(&base, false);
		let payload = format!("{header}\nPUT 2.=2:\n+TWO\n");
		let result = EditTool
			.execute(&edit_ctx, json!({"input": payload}))
			.await
			.expect("recovered edit");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "a.txt"), "zero\none\nTWO\nthree\n");
		let details = result.details.expect("details");
		let warnings = details["perFileResults"][0]["warnings"].to_string();
		assert!(warnings.contains("Recovered"), "recovery warning: {warnings}");
	}

	#[tokio::test]
	async fn post_edit_chain_without_reread_keeps_raw_provenance() {
		let (base, workspace, _tx) = test_ctx(&[("a.txt", "one\ntwo\n")]);
		let read_ctx = hashline_ctx(&base, false);
		let read = ReadTool
			.execute(&read_ctx, json!({"path": "a.txt"}))
			.await
			.expect("read");
		let first_header = read
			.content
			.expect("content")
			.lines()
			.next()
			.expect("header")
			.to_string();
		assert_eq!(first_header, format!("[a.txt#{}]", tag_of("one\ntwo\n")));
		let edit_ctx = hashline_ctx(&base, false);
		let first = EditTool
			.execute(&edit_ctx, json!({"input": format!("{first_header}\nPUT 1.=1:\n+ONE\n")}))
			.await
			.expect("first edit");
		assert!(first.ok, "error: {:?}", first.error);
		let new_tag = tag_of("ONE\ntwo\n");
		let content = first.content.expect("content");
		assert!(content.contains(&format!("[a.txt#{new_tag}]")), "{content}");
		let head = base.snapshots.head("a.txt").expect("published snapshot");
		assert_eq!(head.hash, new_tag);
		assert_eq!(head.raw_bytes(), Some(b"ONE\ntwo\n".as_slice()));
		assert_eq!(head.seen_lines, None, "post-commit publication has no seen lines");
		let chain_ctx = hashline_ctx(&base, true);
		let second = EditTool
			.execute(&chain_ctx, json!({"input": format!("[a.txt#{new_tag}]\nPUT 2.=2:\n+TWO\n")}))
			.await
			.expect("chained edit");
		assert!(second.ok, "error: {:?}", second.error);
		assert_eq!(file_text(&workspace, "a.txt"), "ONE\nTWO\n");
	}

	#[tokio::test]
	async fn hashline_stale_tag_is_failed_execution_with_details() {
		let (ctx, workspace, _tx) = test_ctx(&[("a.txt", "one\n")]);
		let ctx = hashline_ctx(&ctx, false);
		let result = EditTool
			.execute(&ctx, json!({"input": "[a.txt#0000]\nPUT 1.=1:\n+ONE\n"}))
			.await
			.expect("stale tag is a failed execution, not an Err");
		assert!(!result.ok);
		let error = result.error.expect("error");
		assert_eq!(error.code, ErrorCode::Conflict);
		assert!(error.message.contains("expected 0000"), "{}", error.message);
		let content = result.content.expect("content");
		assert!(content.contains("expected 0000"), "{}", content);
		let details = result.details.expect("details");
		assert_eq!(details["mode"], json!("hashline"));
		assert_eq!(details["failed"], json!(["a.txt"]));
		assert_eq!(details["perFileResults"][0]["isError"], json!(true));
		assert!(
			details["perFileResults"][0]["errorText"]
				.as_str()
				.is_some_and(|text| text.contains("expected 0000")),
			"{details}"
		);
		assert_eq!(file_text(&workspace, "a.txt"), "one\n");
	}

	#[tokio::test]
	async fn hashline_success_window_uses_config_width_and_cap() {
		let before = (1..=60).map(|n| format!("l{n}\n")).collect::<String>();
		let (base, _workspace, _tx) = test_ctx(&[("a.txt", &before)]);
		let mut ctx = hashline_ctx(&base, false);
		ctx.edit_settings.hashline_post_context_lines = 3;
		let payload = format!("[a.txt#{}]\nPUT 10.=10:\n+ten\n", tag_of(&before));
		let result = EditTool
			.execute(&ctx, json!({"input": payload}))
			.await
			.expect("edit executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert!(content.contains(" 7|l7"), "width 3 shows line 7: {content}");
		assert!(content.contains(" 13|l13"), "width 3 shows line 13: {content}");
		assert!(!content.contains(" 6|l6"), "outside width 3: {content}");

		let before = (1..=100).map(|n| format!("l{n}\n")).collect::<String>();
		let (base, _workspace, _tx) = test_ctx(&[("a.txt", &before)]);
		let mut ctx = hashline_ctx(&base, false);
		ctx.edit_settings.hashline_post_context_lines = 500;
		let payload = format!("[a.txt#{}]\nPUT 50.=50:\n+fifty\n", tag_of(&before));
		let result = EditTool
			.execute(&ctx, json!({"input": payload}))
			.await
			.expect("edit executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert!(content.contains(" 30|l30"), "clamped window starts at line 30: {content}");
		assert!(content.contains(" 69|l69"), "clamped window ends at line 69: {content}");
		assert!(!content.contains(" 29|l29"), "no lines past shrink before: {content}");
		assert!(!content.contains(" 70|l70"), "no lines past shrink after: {content}");
		let window_rows = content
			.lines()
			.filter(|line| line.starts_with(' ') && line.contains('|'))
			.count();
		assert!(window_rows >= 40, "refresh window present: {content}");
	}

	#[tokio::test]
	async fn hashline_miss_context_uses_configured_width() {
		let before = (1..=20).map(|n| format!("l{n}\n")).collect::<String>();
		let (base, _workspace, _tx) = test_ctx(&[("a.txt", &before)]);
		let mut ctx = hashline_ctx(&base, false);
		ctx.edit_settings.hashline_post_context_lines = 4;
		let result = EditTool
			.execute(&ctx, json!({"input": "[a.txt#0000]\nPUT 9.=9:\n+nine\n"}))
			.await
			.expect("stale tag is failed execution");
		let content = result.content.expect("content");
		assert!(content.contains("*9:l9"), "{content}");
		assert!(content.contains(" 5:l5"), "width 4 context: {content}");
		assert!(content.contains(" 13:l13"), "width 4 context: {content}");
		assert!(!content.contains(" 4:l4"), "outside width 4: {content}");
	}

	#[tokio::test]
	async fn hashline_fallback_hint_is_one_time_and_respects_apply_patch_availability() {
		let (base, _workspace, _tx) = test_ctx(&[("a.txt", "one\ntwo\n")]);
		let mut ctx = hashline_ctx(&base, false);
		ctx.edit_settings.hashline_fallback_after = 3;
		for attempt in 1..=4 {
			let result = EditTool
				.execute(&ctx, json!({"input": "[a.txt#0000]\nPUT 1.=1:\n+ONE\n"}))
				.await
				.expect("failed execution");
			let content = result.content.expect("content");
			let hinted = content.contains("consider `apply_patch`");
			assert_eq!(hinted, attempt == 3, "attempt {attempt}: {content}");
		}

		let (base, _workspace, _tx) = test_ctx(&[("a.txt", "one\ntwo\n")]);
		let mut ctx = hashline_ctx(&base, false);
		ctx.edit_settings.hashline_fallback_after = 1;
		ctx.edit_settings.apply_patch_available = false;
		let result = EditTool
			.execute(&ctx, json!({"input": "[a.txt#0000]\nPUT 1.=1:\n+ONE\n"}))
			.await
			.expect("failed execution");
		let content = result.content.expect("content");
		assert!(
			!content.contains("consider `apply_patch`"),
			"suppressed when apply_patch is disabled: {content}"
		);
	}

	#[tokio::test]
	async fn hashline_path_mismatch_rejected_at_tool_level() {
		let (ctx, workspace, _tx) = test_ctx(&[("a.txt", "one\n")]);
		let ctx = hashline_ctx(&ctx, false);
		let payload = format!("[a.txt#{}]\nPUT 1.=1:\n+ONE\n", tag_of("one\n"));
		let error = EditTool
			.execute(&ctx, json!({"path": "b.txt", "input": payload}))
			.await
			.expect_err("path mismatch");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(
			error
				.message
				.contains("does not match hashline section path a.txt"),
			"{}",
			error.message
		);
		assert_eq!(file_text(&workspace, "a.txt"), "one\n");
	}

	#[tokio::test]
	async fn edit_input_in_replace_mode_reports_mode_error_not_hashline_parse() {
		let (ctx, workspace, _tx) = test_ctx(&[("a.txt", "one\n")]);
		let limits = ToolLimits::new(64 * 1024, 1_000_000);
		let call = prepare_call(
			"edit",
			&json!({"input": "*** Begin Patch\n*** Add File: b.txt\n+x\n*** End Patch\n"}),
			limits,
		)
		.expect("replace mode prepares the payload without hashline parsing");
		let error = call
			.execute(&ctx)
			.await
			.expect_err("replace mode rejects input");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(error.message.contains("requires Hashline edit mode"), "{}", error.message);
		assert!(error.message.contains("apply_patch"), "{}", error.message);
		assert!(!error.message.contains("[PATH#"), "{}", error.message);
		assert_eq!(file_text(&workspace, "a.txt"), "one\n");
	}

	#[test]
	fn summarize_handles_input() {
		let tool = EditTool;
		assert_eq!(tool.summarize(&json!({"path": "a.txt"})), "edit a.txt");
		assert_eq!(
			tool.summarize(&json!({"input": "[a.txt#AB12]\nPUT 1.=1:\n+x\n[b.txt#CD34]\nREM\n"})),
			"edit [hashline: 2 section(s)]"
		);
		assert_eq!(tool.summarize(&json!({"input": "junk"})), "edit [hashline]");
	}
}
