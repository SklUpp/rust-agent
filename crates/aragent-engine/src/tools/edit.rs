use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_nonempty_str, required_present_str, required_str},
	diff::{details_with_diff, edit_context},
	domain::{ApiError, Result},
	ports::{BoundedFile, Tool, ToolContext, ToolExecution, is_cancelled},
};

/// Cap on same-file batch entries (`edits`): each entry costs one
/// workspace read-modify-write, and the aggregate diff is built from
/// the first/last states, so the batch length is the only unbounded
/// multiplier a single call can request.
const MAX_BATCH_EDITS: usize = 100;

/// `edit` tool: replace exactly one occurrence of `old` with `new`, or
/// apply a same-file batch `edits: [{old, new}, …]` sequentially (each
/// entry sees the prior post-state; stop on first failure, mirroring
/// OMP TS `PatchParams` batch semantics). Exactly one of the single
/// `{old, new}` form and the `edits` form must be present.
pub struct EditTool;

/// Parse and validate the two argument forms into owned `(old, new)`
/// pairs plus whether the batch form was used. Size caps are checked
/// per entry against `max_text_bytes`.
fn parse_entries(args: &Value, max_text_bytes: usize) -> Result<(Vec<(String, String)>, bool)> {
	ensure_only_keys(args, &["path", "old", "new", "edits"])?;
	let _ = required_nonempty_str(args, "path")?;
	let has_edits = args.get("edits").is_some_and(|value| !value.is_null());
	let has_single = args.get("old").is_some() || args.get("new").is_some();
	match (has_single, has_edits) {
		(true, true) => Err(ApiError::invalid_request(
			"provide either old/new or edits, not both",
		)),
		(false, false) => Err(ApiError::invalid_request(
			"provide either old/new or a non-empty edits array",
		)),
		(true, false) => {
			let old = required_present_str(args, "old")?;
			let new = required_str(args, "new")?;
			if old.len() > max_text_bytes || new.len() > max_text_bytes {
				return Err(ApiError::invalid_request("edit text exceeds maximum size"));
			}
			Ok((vec![(old.to_string(), new.to_string())], false))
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
			check_sizes(&parsed, max_text_bytes)?;
			Ok((parsed, true))
		},
	}
}

fn check_sizes(entries: &[(String, String)], max_text_bytes: usize) -> Result<()> {
	for (old, new) in entries {
		if old.len() > max_text_bytes || new.len() > max_text_bytes {
			return Err(ApiError::invalid_request("edit text exceeds maximum size"));
		}
	}
	Ok(())
}

/// `replacen` in LF-normalized space for fallback diff synthesis:
/// the workspace host applies the edit and restores the file's
/// dominant EOL, while this helper returns LF-normalized post-edit
/// text; `diff_ops` compares via `str::lines()` so CRLF/LF remain
/// equivalent for display.
fn replacen_normalized_lf(text: &str, old: &str, new: &str) -> String {
	if !text.contains("\r\n") && !old.contains("\r\n") && !new.contains("\r\n") {
		return text.replacen(old, new, 1);
	}
	let lf_text = text.replace("\r\n", "\n");
	let lf_old = old.replace("\r\n", "\n");
	let lf_new = new.replace("\r\n", "\n");
	lf_text.replacen(&lf_old, &lf_new, 1)
}

impl Tool for EditTool {
	fn name(&self) -> &str {
		"edit"
	}

	fn description(&self) -> &str {
		"Replace exactly one occurrence of old text in a file (or a sequential batch of edits)."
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
				}
			},
			"required": ["path"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!("edit {}", args.get("path").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		let _ = parse_entries(args, max_text_bytes)?;
		Ok(())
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
			let path = required_nonempty_str(&args, "path")?.to_string();
			let (entries, is_batch) = parse_entries(&args, ctx.limits.max_text_bytes)?;
			if !is_batch {
				let (old, new) = &entries[0];
				let pre_edit = match ctx
					.workspace
					.read_whole_cancelled(&path, ctx.cancel.clone())
					.await
				{
					Ok(BoundedFile::Whole(text)) => text,
					Ok(BoundedFile::TooLarge { limit }) => {
						return Err(ApiError::invalid_request(format!(
							"{path}: file is too large to edit ({limit}-byte read cap)"
						)));
					},
					Err(error) => return Err(error),
				};
				ctx.workspace
					.edit_text_cancelled(&path, old, new, ctx.cancel.clone())
					.await?;
				let (edit_context_before, edit_context_after) = edit_context(&pre_edit, old);
				// Numbered diff: prefer the post-edit bytes over an
				// args-synthesized diff; a failed or too-large re-read
				// synthesizes the post-edit bytes in memory instead
				// (`edit_text` guarantees exactly one occurrence, so
				// `replacen` reproduces it).
				let post_edit = match ctx
					.workspace
					.read_whole_cancelled(&path, ctx.cancel.clone())
					.await
				{
					Ok(BoundedFile::Whole(post_edit)) => post_edit,
					Ok(BoundedFile::TooLarge { .. }) | Err(_) => {
						replacen_normalized_lf(&pre_edit, old, new)
					},
				};
				let details = details_with_diff(&path, &pre_edit, &post_edit);
				return Ok(ToolExecution::success("ok".to_string(), false)
					.with_edit_context(edit_context_before, edit_context_after)
					.with_details(Some(details)));
			}
			Ok(execute_batch(ctx, &path, &entries).await)
		})
	}
}

/// Sequential same-file batch: each entry goes through
/// `Workspace::edit_text` (exact-one occurrence, same as the single
/// form) so entry *i+1* sees the post-state of entry *i*. Stops on the
/// first failure (including cancellation between entries); entries
/// already applied stay applied, which the content and the
/// `applied`/`failedIndex` details state explicitly.
async fn execute_batch(
	ctx: &ToolContext<'_>,
	path: &str,
	entries: &[(String, String)],
) -> ToolExecution {
	let total = entries.len();
	let first_result = match ctx
		.workspace
		.read_whole_cancelled(path, ctx.cancel.clone())
		.await
	{
		Ok(BoundedFile::Whole(text)) => Ok(text),
		Ok(BoundedFile::TooLarge { limit }) => Err(ApiError::invalid_request(format!(
			"{path}: file is too large to edit ({limit}-byte read cap)"
		))),
		Err(error) => Err(error),
	};
	let first_before = match first_result {
		Ok(text) => text,
		Err(error) => {
			let message = format!("Error editing {path} (entry 1 of {total}): {}", error.message);
			let mut execution =
				ToolExecution::failed(ApiError::new(error.code.clone(), message.clone()));
			execution.content = Some(format!(
				"{message}\nNo entries applied. Entries 1-{total} NOT applied; re-read the file \
				 before retrying."
			));
			execution.details = Some(batch_details(path, "", "", entries, 0, Some(0), &error.message));
			return execution;
		},
	};
	// In-memory post-state, advanced only by successful entries, is the
	// fallback when the final re-read fails (each `edit_text` success
	// guarantees exactly one `replacen` happened host-side).
	let mut in_memory = first_before.clone();
	let mut applied = 0usize;
	let mut failure: Option<(usize, ApiError)> = None;
	for (index, (old, new)) in entries.iter().enumerate() {
		if index > 0 && is_cancelled(&ctx.cancel) {
			failure = Some((index, ApiError::cancelled()));
			break;
		}
		match ctx
			.workspace
			.edit_text_cancelled(path, old, new, ctx.cancel.clone())
			.await
		{
			Ok(()) => {
				applied += 1;
				in_memory = replacen_normalized_lf(&in_memory, old, new);
			},
			Err(error) => {
				failure = Some((index, error));
				break;
			},
		}
	}
	let last_after = match ctx
		.workspace
		.read_whole_cancelled(path, ctx.cancel.clone())
		.await
	{
		Ok(BoundedFile::Whole(post_edit)) => post_edit,
		Ok(BoundedFile::TooLarge { .. }) | Err(_) => in_memory,
	};
	let mut content_sections: Vec<String> = (0..applied).map(|_| "ok".to_string()).collect();
	match failure {
		None => {
			let details = batch_details(path, &first_before, &last_after, entries, applied, None, "");
			ToolExecution::success(content_sections.join("\n\n"), false).with_details(Some(details))
		},
		Some((index, error)) => {
			let message = format!(
				"Error editing {path} (entry {} of {total}): {}",
				index + 1,
				error.message
			);
			let applied_line = if applied > 0 {
				format!("Entries 1-{applied} already applied.")
			} else {
				"No entries applied.".to_string()
			};
			content_sections.push(format!(
				"{message}\n{applied_line} Entries {}-{total} NOT applied; re-read the file before retrying the remaining entries.",
				index + 1
			));
			let details =
				batch_details(path, &first_before, &last_after, entries, applied, Some(index), &error.message);
			let mut execution =
				ToolExecution::failed(ApiError::new(error.code.clone(), message));
			execution.content = Some(content_sections.join("\n\n"));
			execution.details = Some(details);
			execution
		},
	}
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
) -> Value {
	let mut details = details_with_diff(path, before, after);
	let entry_values: Vec<Value> = entries
		.iter()
		.enumerate()
		.map(|(index, _)| {
			let error_text = if Some(index) == failed_index {
				json!(failed_message)
			} else {
				Value::Null
			};
			json!({"index": index, "applied": index < applied, "error": error_text})
		})
		.collect();
	details["entries"] = json!(entry_values);
	details["appliedCount"] = json!(applied);
	if let Some(index) = failed_index {
		details["failedIndex"] = json!(index);
	}
	details
}

#[cfg(test)]
mod tests {
	use std::{collections::HashMap, sync::Arc};

	use serde_json::json;

	use super::*;
	use crate::{
		domain::ErrorCode,
		ports::{AstGrepOutput, FileSearch, GlobOutput, GrepOutput, GrepRequest, ToolLimits, Workspace, slice_read_text},
	};

	struct MemoryWorkspace {
		files: std::sync::Mutex<HashMap<String, String>>,
		// When set, the first successful edit publishes cancellation so
		// the batch loop's between-entries check fires.
		cancel_after_first_edit: Option<Arc<std::sync::Mutex<Option<tokio::sync::watch::Sender<bool>>>>>,
		edits_done: std::sync::Mutex<usize>,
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
			self.files
				.lock()
				.expect("files lock")
				.insert(path.to_string(), content.to_string());
			Ok(())
		}

		async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()> {
			if old.is_empty() {
				return Err(ApiError::invalid_request("old text must not be empty"));
			}
			{
				let mut files = self.files.lock().expect("files lock");
				let text = files
					.get_mut(path)
					.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
				match text.matches(old).count() {
					0 => return Err(ApiError::new(ErrorCode::NotFound, "old text not found")),
					1 => *text = text.replacen(old, new, 1),
					_ => return Err(ApiError::conflict("multiple occurrences")),
				}
			}
			let mut done = self.edits_done.lock().expect("edits lock");
			*done += 1;
			if *done == 1 {
				if let Some(slot) = &self.cancel_after_first_edit {
					if let Some(sender) = slot.lock().expect("cancel slot").as_ref() {
						let _ = sender.send(true);
					}
				}
			}
			Ok(())
		}

		async fn remove_file(&self, rel: &str) -> Result<()> {
			self.files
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
		flip_cancel_after_first_edit: bool,
	) -> (
		ToolContext<'static>,
		Arc<MemoryWorkspace>,
		Arc<std::sync::Mutex<Option<tokio::sync::watch::Sender<bool>>>>,
	) {
		let (tx, rx) = tokio::sync::watch::channel(false);
		let slot = Arc::new(std::sync::Mutex::new(Some(tx)));
		let workspace = Arc::new(MemoryWorkspace {
			files: std::sync::Mutex::new(
				files.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
			),
			cancel_after_first_edit: flip_cancel_after_first_edit.then(|| slot.clone()),
			edits_done: std::sync::Mutex::new(0),
		});
		let ctx = ToolContext::new(
			workspace.clone(),
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_000_000),
		);
		(ctx, workspace, slot)
	}

	fn file_text(workspace: &MemoryWorkspace, path: &str) -> String {
		workspace.files.lock().expect("files lock").get(path).cloned().unwrap_or_default()
	}

	#[tokio::test]
	async fn batch_success_aggregates_diff_and_ok_sections() {
		let (ctx, workspace, _slot) = test_ctx(&[("a.txt", "one\ntwo\nthree\n")], false);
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
	async fn batch_second_entry_sees_prior_post_state() {
		let (ctx, workspace, _slot) = test_ctx(&[("a.txt", "a\n")], false);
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
	async fn batch_second_entry_failure_persists_first_and_stops() {
		let (ctx, workspace, _slot) = test_ctx(&[("a.txt", "one\ntwo\n")], false);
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
		assert!(content.contains("ok"), "content: {content}");
		assert!(content.contains("Entries 1-1 already applied."), "content: {content}");
		assert!(content.contains("Entries 2-3 NOT applied"), "content: {content}");
		assert!(content.contains("re-read the file"), "content: {content}");
		// First entry persisted, third never attempted.
		assert_eq!(file_text(&workspace, "a.txt"), "1\ntwo\n");
		let details = result.details.expect("details");
		assert_eq!(details["failedIndex"], 1);
		assert_eq!(details["appliedCount"], 1);
		assert_eq!(details["diff"].as_str().expect("diff").contains("-2|two"), false);
		assert!(details["diff"].as_str().expect("diff").contains("+1|1"));
	}

	#[tokio::test]
	async fn batch_cancel_between_entries_stops_with_not_applied() {
		let (ctx, workspace, _slot) = test_ctx(&[("a.txt", "one\ntwo\n")], true);
		let result = EditTool
			.execute(
				&ctx,
				json!({"path": "a.txt", "edits": [
					{"old": "one", "new": "1"},
					{"old": "two", "new": "2"}
				]}),
			)
			.await
			.expect("batch executes");
		assert!(!result.ok);
		assert_eq!(result.error.expect("error").code, ErrorCode::Cancelled);
		let content = result.content.expect("content");
		assert!(content.contains("entry 2 of 2"), "content: {content}");
		assert!(content.contains("NOT applied"), "content: {content}");
		assert_eq!(file_text(&workspace, "a.txt"), "1\ntwo\n");
		assert_eq!(result.details.expect("details")["failedIndex"], 1);
	}

	#[test]
	fn validation_rejects_both_neither_empty_and_malformed_entries() {
		let tool = EditTool;
		// Both forms.
		let both = json!({"path": "a.txt", "old": "a", "new": "b", "edits": [{"old": "a", "new": "b"}]});
		assert!(tool.validate(&both, 1_000_000).is_err());
		// Neither form.
		assert!(tool.validate(&json!({"path": "a.txt"}), 1_000_000).is_err());
		// Empty batch.
		assert!(tool.validate(&json!({"path": "a.txt", "edits": []}), 1_000_000).is_err());
		// Non-array edits.
		assert!(tool.validate(&json!({"path": "a.txt", "edits": "x"}), 1_000_000).is_err());
		// Unknown entry key (strict nested keys).
		let bogus = json!({"path": "a.txt", "edits": [{"old": "a", "new": "b", "bogus": 1}]});
		let error = tool.validate(&bogus, 1_000_000).expect_err("bogus entry key");
		assert!(error.message.contains("bogus"), "{}", error.message);
		// Entry missing `new`.
		assert!(tool.validate(&json!({"path": "a.txt", "edits": [{"old": "a"}]}), 1_000_000).is_err());
		// Entry with empty `old`.
		assert!(
			tool.validate(&json!({"path": "a.txt", "edits": [{"old": "", "new": "b"}]}), 1_000_000)
				.is_err()
		);
		// Oversize entry text.
		assert!(
			tool.validate(&json!({"path": "a.txt", "edits": [{"old": "aaaa", "new": "b"}]}), 3).is_err()
		);
		// Single form still validates (and rejects oversize).
		assert!(tool.validate(&json!({"path": "a.txt", "old": "a", "new": "b"}), 1_000_000).is_ok());
		assert!(tool.validate(&json!({"path": "a.txt", "old": "aaaa", "new": "b"}), 3).is_err());
		// Unknown top-level key still rejected.
		assert!(
			tool.validate(&json!({"path": "a.txt", "old": "a", "new": "b", "bogus": 1}), 1_000_000)
				.is_err()
		);
	}

	#[test]
	fn replacen_normalized_lf_matches_host_lf_space() {
		// CRLF text, LF old/new: replaces in normalized space.
		assert_eq!(replacen_normalized_lf("a\r\nb\r\nc\r\n", "b", "B"), "a\nB\nc\n");
		// CRLF old against LF text.
		assert_eq!(replacen_normalized_lf("a\nb\n", "a\r\nb", "x"), "x\n");
		// No CRLF anywhere: unchanged replacen behavior.
		assert_eq!(replacen_normalized_lf("hello\n", "hello", "bye"), "bye\n");
		// Batch fallback: the normalized result feeds the next entry.
		let once = replacen_normalized_lf("a\r\nb\r\n", "a", "A");
		assert_eq!(replacen_normalized_lf(&once, "b", "B"), "A\nB\n");
	}

	#[tokio::test]
	async fn single_form_still_works() {
		let (ctx, workspace, _slot) = test_ctx(&[("a.txt", "hello\n")], false);
		let result = EditTool
			.execute(&ctx, json!({"path": "a.txt", "old": "hello", "new": "bye"}))
			.await
			.expect("single executes");
		assert!(result.ok);
		assert_eq!(result.content.as_deref(), Some("ok"));
		assert_eq!(file_text(&workspace, "a.txt"), "bye\n");
		assert!(result.details.expect("details")["diff"].as_str().expect("diff").contains("+1|bye"));
	}
}
