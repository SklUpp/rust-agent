use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::resolve_patch_input,
	details::{ApplyPatchDetails, PerFileDetails, to_value},
	diff::numbered_diff,
	domain::{ApiError, Result},
	edit_core::{
		EditEngine, PreparedFile,
		patch::{PatchOp, parse_patch},
		publish_prepared_files, rollback_note,
		r#virtual::CommitFailure,
	},
	ports::{Tool, ToolContext, ToolExecution, is_cancelled},
};

/// `apply_patch` tool (OMP TS multi-file apply-patch subset): one
/// `*** Begin Patch … *** End Patch` envelope carrying Add /
/// Delete / Update (with optional `*** Move to:`) file sections,
/// passed as `{input}` (canonical, decision D6) or the permanent
/// `{patch}` alias — exactly one of the two. Sections prepare
/// against the edit core's virtual workspace and commit once:
/// a prepare failure applies nothing, and a commit failure
/// rolls back what it can and reports the rest honestly.
pub struct ApplyPatchTool;

const ENVELOPE_DESCRIPTION: &str =
	"Multi-file patch format:\n*** Begin Patch\n*** Add File: <path>\n+<line>\n*** Update File: \
	 <path>\n*** Move to: <dest> (optional, after Update \
	 File)\n@@\n<context>\n-<removed>\n+<added>\n*** End of File (optional; asserts EOF)\n*** \
	 Delete File: <path>\n*** End Patch\nPass in {input} or {patch} (exactly one).";

fn per_file_result(
	path: &str,
	kind: &str,
	before: &str,
	after: &str,
	error_text: Option<String>,
	warnings: &[String],
) -> PerFileDetails {
	let (diff, first_changed_line) = numbered_diff(before, after);
	let (warnings, warnings_truncated) = if warnings.is_empty() {
		(None, None)
	} else {
		let (kept, dropped) = crate::tools::read::cap_warning_list(warnings);
		(Some(kept), (dropped > 0).then_some(dropped))
	};
	PerFileDetails {
		path: Some(path.to_string()),
		diff: Some(diff),
		op: Some(kind.to_string()),
		is_error: Some(error_text.is_some()),
		error_text: Some(error_text),
		first_changed_line,
		warnings,
		warnings_truncated,
	}
}

fn aggregate_diff(per_file: &[PerFileDetails]) -> String {
	let mut aggregate_parts: Vec<String> = Vec::new();
	for result in per_file {
		if result.is_error != Some(false) {
			continue;
		}
		let (Some(diff), Some(path)) = (result.diff.as_deref(), result.path.as_deref()) else {
			continue;
		};
		if !diff.is_empty() {
			aggregate_parts.push(format!("{path}\n{diff}"));
		}
	}
	aggregate_parts.join("\n\n")
}

impl Tool for ApplyPatchTool {
	fn name(&self) -> &str {
		"apply_patch"
	}

	fn description(&self) -> &str {
		ENVELOPE_DESCRIPTION
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"input": {"type": "string", "description": "Envelope ({input} canonical; {patch} alias); exactly one."},
				"patch": {"type": "string", "description": "Alias for input; exactly one of input/patch."}
			},
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		// Count by parsing, so a hunk context line whose content
		// starts with `*** ` is never misclassified as a header.
		let files = resolve_patch_input(args)
			.and_then(|patch| parse_patch(patch))
			.map(|sections| sections.len())
			.unwrap_or(0);
		if files > 0 {
			format!("apply_patch [{files} file(s)]")
		} else {
			"apply_patch".to_string()
		}
	}

	fn matcher_digest(&self, args: &Value) -> Option<String> {
		resolve_patch_input(args).ok().map(str::to_string)
	}

	fn matcher_entries(&self, args: &Value) -> Vec<String> {
		match resolve_patch_input(args) {
			Ok(patch) => vec![patch.to_string()],
			Err(_) => Vec::new(),
		}
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		let _ = Self::parse_patch_arg(args, max_text_bytes)?;
		Ok(())
	}

	fn prepare(&self, args: &Value, max_text_bytes: usize) -> Result<crate::ports::ParsedArgs> {
		let patch = Self::parse_patch_arg(args, max_text_bytes)?;
		Ok(crate::ports::ParsedArgs::ApplyPatch { patch })
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let patch = Self::parse_patch_arg(&args, ctx.limits.max_text_bytes)?;
			self.execute_patch_text(ctx, &patch).await
		})
	}

	fn execute_parsed<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		parsed: crate::ports::ParsedArgs,
		_raw_args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let crate::ports::ParsedArgs::ApplyPatch { patch } = parsed else {
				return Err(ApiError::internal("mismatched parsed arguments for apply_patch"));
			};
			self.execute_patch_text(ctx, &patch).await
		})
	}
}

impl ApplyPatchTool {
	fn parse_patch_arg(args: &Value, max_text_bytes: usize) -> Result<String> {
		let patch = resolve_patch_input(args)?;
		if patch.len() > max_text_bytes {
			return Err(ApiError::invalid_request("patch exceeds maximum size"));
		}
		let _ = parse_patch(patch)?;
		Ok(patch.to_string())
	}

	async fn execute_patch_text(&self, ctx: &ToolContext<'_>, patch: &str) -> Result<ToolExecution> {
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		let sections = parse_patch(patch)?;
		let total = sections.len();
		let mut engine =
			EditEngine::new(ctx.workspace.as_ref(), ctx.cancel.clone(), ctx.edit_settings);
		let prepared = match engine.prepare_patch(&sections).await {
			Ok(prepared) => prepared,
			Err(failure) => {
				return Ok(prepare_failure_execution(&sections, failure.index, &failure.error));
			},
		};
		match engine.commit().await {
			Ok(_report) => {
				publish_prepared_files(ctx.snapshots.as_ref(), ctx.workspace.root(), &prepared);
				Ok(success_execution(&prepared, ctx.edit_settings.syntax_check))
			},
			Err(commit_failure) => Ok(commit_failure_execution(
				&sections,
				&prepared,
				&commit_failure,
				ctx.edit_settings.syntax_check,
			)),
		}
	}
}

fn files_of(sections: &[PatchOp]) -> Vec<String> {
	sections.iter().map(|op| op.dest().to_string()).collect()
}

fn prepare_failure_execution(
	sections: &[PatchOp],
	index: usize,
	error: &ApiError,
) -> ToolExecution {
	let total = sections.len();
	let mut per_file: Vec<PerFileDetails> = Vec::new();
	for (position, op) in sections.iter().enumerate().take(index + 1) {
		let error_text = if position == index {
			error.message.clone()
		} else {
			"not applied: preparation failed before any file was written".to_string()
		};
		per_file.push(per_file_result(op.dest(), op.kind(), "", "", Some(error_text), &[]));
	}
	let dest = sections[index].dest();
	let details = to_value(&ApplyPatchDetails {
		path:             Some(
			sections
				.first()
				.map_or(String::new(), |op| op.dest().to_string()),
		),
		diff:             Some(String::new()),
		files:            Some(files_of(sections)),
		per_file_results: Some(per_file),
		applied:          Some(Vec::new()),
		failed:           Some(vec![dest.to_string()]),
		rolled_back:      None,
		not_rolled_back:  None,
	});
	let message =
		format!("Error applying patch to {dest} (file {} of {total}): {}", index + 1, error.message);
	let mut execution = ToolExecution::failed(ApiError::new(error.code.clone(), message.clone()));
	execution.content = Some(format!(
		"{message}\nNo files applied. Files 1-{total} NOT applied; re-read the affected files \
		 before retrying."
	));
	execution.details = Some(details);
	execution
}

fn success_execution(prepared: &[PreparedFile], syntax_check: bool) -> ToolExecution {
	let mut per_file: Vec<PerFileDetails> = Vec::new();
	let mut content_sections: Vec<String> = Vec::new();
	let mut applied: Vec<String> = Vec::new();
	for f in prepared {
		let warnings: &[String] = if syntax_check { &f.warnings } else { &[] };
		per_file.push(per_file_result(&f.path, f.kind, &f.before, &f.after, None, warnings));
		let mut section = format!("{} {}: ok", f.kind, f.path);
		if !warnings.is_empty() {
			section.push('\n');
			section.push_str(&warnings.join("\n"));
		}
		content_sections.push(section);
		applied.push(f.path.clone());
	}
	let details = to_value(&ApplyPatchDetails {
		path:             Some(prepared.first().map_or(String::new(), |f| f.path.clone())),
		diff:             Some(aggregate_diff(&per_file)),
		files:            Some(prepared.iter().map(|f| f.path.clone()).collect::<Vec<_>>()),
		per_file_results: Some(per_file),
		applied:          Some(applied),
		failed:           Some(Vec::new()),
		rolled_back:      None,
		not_rolled_back:  None,
	});
	ToolExecution::success(content_sections.join("\n\n"), false).with_details(Some(details))
}

fn commit_failure_execution(
	sections: &[PatchOp],
	prepared: &[PreparedFile],
	commit_failure: &CommitFailure,
	syntax_check: bool,
) -> ToolExecution {
	let total = sections.len();
	let report = &commit_failure.report;
	let error = &commit_failure.error;
	let mut per_file: Vec<PerFileDetails> = Vec::new();
	let mut content_sections: Vec<String> = Vec::new();
	let mut applied: Vec<String> = Vec::new();
	let mut failed: Vec<String> = Vec::new();
	for f in prepared {
		// A move whose destination could not be rolled back is
		// a partial move (destination live, source still live),
		// never an `ok`: report the source path as failed.
		let is_move = f.source_path != f.path;
		let dest_not_rolled_back = report.not_rolled_back.contains(&f.path);
		if dest_not_rolled_back && !is_move {
			let warnings: &[String] = if syntax_check { &f.warnings } else { &[] };
			per_file.push(per_file_result(&f.path, f.kind, &f.before, &f.after, None, warnings));
			content_sections.push(format!("{} {}: ok", f.kind, f.path));
			applied.push(f.path.clone());
		} else {
			let source_failed =
				is_move && commit_failure.failed_path.as_deref() == Some(f.source_path.as_str());
			let error_text = if is_move && dest_not_rolled_back {
				format!(
					"partial move: destination {} was written but source {} could not be removed, and \
					 the destination could not be rolled back: {}",
					f.path, f.source_path, error.message
				)
			} else if source_failed {
				format!(
					"move source {} could not be removed (destination {} rolled back): {}",
					f.source_path, f.path, error.message
				)
			} else if report.rolled_back.contains(&f.path) {
				format!("rolled back after commit failure: {}", error.message)
			} else {
				error.message.clone()
			};
			if is_move && dest_not_rolled_back {
				content_sections.push(error_text.clone());
			}
			per_file.push(per_file_result(&f.path, f.kind, "", "", Some(error_text), &[]));
			failed.push(if is_move {
				f.source_path.clone()
			} else {
				f.path.clone()
			});
		}
	}
	let mut details = ApplyPatchDetails {
		path:             Some(
			sections
				.first()
				.map_or(String::new(), |op| op.dest().to_string()),
		),
		diff:             Some(aggregate_diff(&per_file)),
		files:            Some(files_of(sections)),
		per_file_results: Some(per_file),
		applied:          Some(applied),
		failed:           Some(failed.clone()),
		rolled_back:      None,
		not_rolled_back:  None,
	};
	if !report.rolled_back.is_empty() {
		details.rolled_back = Some(report.rolled_back.clone());
	}
	if !report.not_rolled_back.is_empty() {
		details.not_rolled_back = Some(report.not_rolled_back.clone());
	}
	let failed_dest = commit_failure
		.failed_path
		.clone()
		.unwrap_or_else(|| sections.first().map_or("?", PatchOp::dest).to_string());
	let failed_index = sections
		.iter()
		.position(|op| op.dest() == failed_dest || op.path() == failed_dest)
		.unwrap_or(0);
	let message = format!(
		"Error applying patch to {failed_dest} (file {} of {total}): {}",
		failed_index + 1,
		error.message
	);
	content_sections.push(format!(
		"{message}\n{}Files NOT applied: {}; re-read the affected files before retrying.",
		rollback_note(report),
		failed.join(", ")
	));
	let mut execution = ToolExecution::failed(ApiError::new(error.code.clone(), message));
	execution.content = Some(content_sections.join("\n\n"));
	execution.details = Some(to_value(&details));
	execution
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use serde_json::json;

	use super::*;
	use crate::{
		edit_core::r#virtual::test_support::MemoryWorkspace,
		ports::{
			AstGrepOutput, FileSearch, GlobOutput, GrepOutput, GrepRequest, ToolLimits,
			WHOLE_FILE_READ_LIMIT,
		},
		tools::prepare_call,
	};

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

	fn test_ctx(files: &[(&str, &str)]) -> (ToolContext<'static>, Arc<MemoryWorkspace>) {
		test_ctx_whole(files, false)
	}

	fn test_ctx_too_large_whole(
		files: &[(&str, &str)],
	) -> (ToolContext<'static>, Arc<MemoryWorkspace>) {
		test_ctx_whole(files, true)
	}

	fn test_ctx_whole(
		files: &[(&str, &str)],
		whole_too_large: bool,
	) -> (ToolContext<'static>, Arc<MemoryWorkspace>) {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		std::mem::forget(_tx);
		let workspace = Arc::new(MemoryWorkspace::new(files));
		if whole_too_large {
			for (path, _) in files {
				workspace.mark_too_large(path);
			}
		}
		let ctx = ToolContext::new(
			workspace.clone(),
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_000_000),
		);
		(ctx, workspace)
	}

	fn file_text(workspace: &MemoryWorkspace, path: &str) -> Option<String> {
		workspace.file_text(path)
	}

	async fn run(ctx: &ToolContext<'_>, patch: &str) -> ToolExecution {
		run_args(ctx, json!({"patch": patch})).await
	}

	async fn run_input(ctx: &ToolContext<'_>, patch: &str) -> ToolExecution {
		run_args(ctx, json!({"input": patch})).await
	}

	async fn run_args(ctx: &ToolContext<'_>, args: Value) -> ToolExecution {
		ApplyPatchTool
			.execute(ctx, args)
			.await
			.expect("patch executes")
	}

	const FULL_PATCH: &str = concat!(
		"*** Begin Patch\n",
		"*** Add File: src/new.txt\n",
		"+hello\n",
		"+world\n",
		"*** Update File: src/edit.rs\n",
		"@@\n",
		" let a = 1;\n",
		"-let b = 2;\n",
		"+let b = 3;\n",
		"*** Delete File: src/gone.txt\n",
		"*** Update File: src/old.rs\n",
		"*** Move to: src/main.rs\n",
		"@@\n",
		"-fn main() {}\n",
		"+fn main() { println!(\"hi\"); }\n",
		"*** End Patch",
	);

	fn full_ctx() -> (ToolContext<'static>, Arc<MemoryWorkspace>) {
		test_ctx(&[
			("src/old.rs", "fn main() {}\n"),
			("src/gone.txt", "bye\n"),
			("src/edit.rs", "let a = 1;\nlet b = 2;\n"),
		])
	}

	#[tokio::test]
	async fn add_update_delete_move_across_files_succeed() {
		let (ctx, workspace) = full_ctx();
		ctx.snapshots
			.record("src/gone.txt", "bye\n", None)
			.expect("seed gone");
		ctx.snapshots
			.record("src/old.rs", "fn main() {}\n", None)
			.expect("seed old");
		let result = run(&ctx, FULL_PATCH).await;
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "src/new.txt").as_deref(), Some("hello\nworld\n"));
		assert_eq!(file_text(&workspace, "src/edit.rs").as_deref(), Some("let a = 1;\nlet b = 3;\n"));
		assert_eq!(file_text(&workspace, "src/gone.txt"), None);
		assert_eq!(file_text(&workspace, "src/old.rs"), None);
		assert_eq!(
			file_text(&workspace, "src/main.rs").as_deref(),
			Some("fn main() { println!(\"hi\"); }\n")
		);
		assert_eq!(
			ctx.snapshots
				.head("src/new.txt")
				.expect("add snapshot")
				.raw_bytes(),
			Some(b"hello\nworld\n".as_slice())
		);
		assert_eq!(
			ctx.snapshots
				.head("src/edit.rs")
				.expect("update snapshot")
				.raw_bytes(),
			Some(b"let a = 1;\nlet b = 3;\n".as_slice())
		);
		assert_eq!(
			ctx.snapshots
				.head("src/main.rs")
				.expect("move snapshot")
				.raw_bytes(),
			Some(b"fn main() { println!(\"hi\"); }\n".as_slice())
		);
		assert!(ctx.snapshots.head("src/gone.txt").is_none(), "delete drops snapshot");
		assert!(ctx.snapshots.head("src/old.rs").is_none(), "move drops source snapshot");
		let content = result.content.expect("content");
		for expected in [
			"add src/new.txt: ok",
			"update src/edit.rs: ok",
			"delete src/gone.txt: ok",
			"move src/main.rs: ok",
		] {
			assert!(content.contains(expected), "content: {content}");
		}
		let details = result.details.expect("details");
		let per_file = details["perFileResults"]
			.as_array()
			.expect("perFileResults");
		assert_eq!(per_file.len(), 4);
		let ops: Vec<&str> = per_file
			.iter()
			.map(|entry| entry["op"].as_str().expect("op"))
			.collect();
		assert_eq!(ops, ["add", "update", "delete", "move"]);
		for entry in per_file {
			assert_eq!(entry["isError"], json!(false), "{entry}");
			assert_eq!(entry["errorText"], Value::Null, "{entry}");
			assert!(entry["path"].is_string(), "{entry}");
			assert!(entry["diff"].is_string(), "{entry}");
		}
		assert_eq!(details["applied"].as_array().expect("applied"), &vec![
			json!("src/new.txt"),
			json!("src/edit.rs"),
			json!("src/gone.txt"),
			json!("src/main.rs")
		]);
		assert_eq!(details["failed"].as_array().expect("failed").len(), 0);
		assert!(
			details["diff"]
				.as_str()
				.expect("diff")
				.contains("src/edit.rs\n 1|let a = 1;")
		);
		assert!(
			details["diff"]
				.as_str()
				.expect("diff")
				.contains("+2|let b = 3;")
		);
		assert_eq!(details["files"].as_array().expect("files").len(), 4);
		// No rollback key on the success path.
		assert!(details.get("rolledBack").is_none());
	}

	#[tokio::test]
	async fn input_canonical_and_patch_alias_both_execute() {
		let (ctx, workspace) = full_ctx();
		let result = run_input(&ctx, FULL_PATCH).await;
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "src/new.txt").as_deref(), Some("hello\nworld\n"));
		// The legacy alias keeps working on a fresh workspace.
		let (ctx, workspace) = full_ctx();
		let result = run(&ctx, FULL_PATCH).await;
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "src/new.txt").as_deref(), Some("hello\nworld\n"));
	}

	#[tokio::test]
	async fn add_file_aggregate_diff_uses_bare_path_header() {
		let (ctx, workspace) = test_ctx(&[]);
		let patch = concat!(
			"*** Begin Patch\n",
			"*** Add File: _tool_demo/extra.py\n",
			"+x = 1\n",
			"+y = 2\n",
			"+z = 3\n",
			"+a = 4\n",
			"+b = 5\n",
			"+c = 6\n",
			"*** End Patch",
		);
		let result = run(&ctx, patch).await;
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(
			file_text(&workspace, "_tool_demo/extra.py").as_deref(),
			Some("x = 1\ny = 2\nz = 3\na = 4\nb = 5\nc = 6\n")
		);
		let content = result.content.expect("content");
		assert!(content.contains("add _tool_demo/extra.py: ok"), "content: {content}");
		let details = result.details.expect("details");
		let diff = details["diff"].as_str().expect("aggregate diff");
		assert!(diff.starts_with("_tool_demo/extra.py\n"), "diff: {diff}");
		assert!(!diff.lines().any(|line| line.starts_with("--- ")), "diff: {diff}");
		assert!(!diff.lines().any(|line| line.starts_with('-')), "diff: {diff}");
		let per_file = details["perFileResults"]
			.as_array()
			.expect("perFileResults");
		let file_diff = per_file[0]["diff"].as_str().expect("per-file diff");
		assert_eq!(
			file_diff
				.lines()
				.filter(|line| line.starts_with('+'))
				.count(),
			6,
			"{file_diff}"
		);
		assert_eq!(
			file_diff
				.lines()
				.filter(|line| line.starts_with('-'))
				.count(),
			0,
			"{file_diff}"
		);
	}

	#[tokio::test]
	async fn middle_failure_applies_nothing_prepare_all() {
		// Intentional contract change: preparation is all-or-
		// nothing, so the first (valid) section is NOT persisted
		// when a later section fails to prepare.
		let (ctx, workspace) = test_ctx(&[("keep.txt", "original\n")]);
		let patch = concat!(
			"*** Begin Patch\n",
			"*** Add File: first.txt\n",
			"+first\n",
			"*** Update File: keep.txt\n",
			"@@\n",
			" not-present\n",
			"*** Delete File: keep.txt\n",
			"*** End Patch",
		);
		let result = run(&ctx, patch).await;
		assert!(!result.ok);
		let failed_message = result.error.expect("error").message;
		assert!(
			failed_message.contains("Error applying patch to keep.txt (file 2 of 3)"),
			"{failed_message}"
		);
		let content = result.content.expect("content");
		assert!(content.contains("No files applied."), "content: {content}");
		assert!(content.contains("NOT applied"), "content: {content}");
		assert_eq!(file_text(&workspace, "first.txt"), None);
		assert_eq!(file_text(&workspace, "keep.txt").as_deref(), Some("original\n"));
		let details = result.details.expect("details");
		let per_file = details["perFileResults"]
			.as_array()
			.expect("perFileResults");
		assert_eq!(per_file.len(), 2);
		assert_eq!(per_file[0]["isError"], json!(true));
		assert_eq!(per_file[1]["isError"], json!(true));
		assert!(
			per_file[1]["errorText"]
				.as_str()
				.expect("errorText")
				.contains("does not match")
		);
		assert_eq!(per_file[1]["op"], "update");
		assert_eq!(details["failed"].as_array().expect("failed"), &vec![json!("keep.txt")]);
		assert_eq!(details["applied"].as_array().expect("applied").len(), 0);
		assert!(details.get("rolledBack").is_none());
	}

	#[tokio::test]
	async fn commit_failure_rolls_back_and_reports() {
		let (ctx, workspace) = test_ctx(&[("keep.txt", "original\n")]);
		workspace.set_fail_write_at(Some(2));
		let patch = concat!(
			"*** Begin Patch\n",
			"*** Add File: first.txt\n",
			"+first\n",
			"*** Update File: keep.txt\n",
			"@@\n",
			"-original\n",
			"+changed\n",
			"*** End Patch",
		);
		let result = run(&ctx, patch).await;
		assert!(!result.ok);
		// Created file removed again by rollback; update intact.
		assert_eq!(file_text(&workspace, "first.txt"), None);
		assert_eq!(file_text(&workspace, "keep.txt").as_deref(), Some("original\n"));
		let details = result.details.expect("details");
		assert_eq!(details["rolledBack"], json!(["first.txt"]));
		assert_eq!(details["applied"].as_array().expect("applied").len(), 0);
		let content = result.content.expect("content");
		assert!(content.contains("Rolled back: first.txt"), "content: {content}");
	}

	#[tokio::test]
	async fn add_existing_and_delete_missing_fail() {
		let (ctx, workspace) = test_ctx(&[("here.txt", "x\n")]);
		let add_patch = "*** Begin Patch\n*** Add File: here.txt\n+y\n*** End Patch";
		let result = run(&ctx, add_patch).await;
		assert!(!result.ok);
		assert!(
			result
				.error
				.expect("error")
				.message
				.contains("already exists")
		);
		assert_eq!(file_text(&workspace, "here.txt").as_deref(), Some("x\n"));

		let delete_patch = "*** Begin Patch\n*** Delete File: missing.txt\n*** End Patch";
		let result = run(&ctx, delete_patch).await;
		assert!(!result.ok);
		assert_eq!(result.details.expect("details")["perFileResults"][0]["op"], "delete");
	}

	#[test]
	fn malformed_and_empty_patches_are_rejected() {
		let tool = ApplyPatchTool;
		for patch in [
			"",
			"   \n",
			"*** Add File: a.txt\n+x\n",
			"*** Begin Patch\n*** End Patch",
			"*** Begin Patch\n*** Frobnicate File: a.txt\n*** End Patch",
			"*** Begin Patch\n*** Add File: a.txt\nno-plus-prefix\n*** End Patch",
			"*** Begin Patch\n*** Update File: a.txt\n@@\n!bad-prefix\n*** End Patch",
			"*** Begin Patch\n*** Update File: a.txt\n*** End Patch",
			"*** Begin Patch\n*** Delete File: a.txt\nstray\n*** End Patch",
			"*** Begin Patch\n*** Add File: a.txt\n+x\n",
		] {
			let error = tool
				.validate(&json!({"patch": patch}), 1_000_000)
				.expect_err("must reject");
			assert!(!error.message.is_empty(), "patch: {patch:?}");
			// The canonical key rejects identically.
			assert!(tool.validate(&json!({"input": patch}), 1_000_000).is_err(), "patch: {patch:?}");
		}
	}

	#[test]
	fn strict_schema_size_and_d6_validation() {
		let tool = ApplyPatchTool;
		let valid_patch = "*** Begin Patch\n*** Add File: a.txt\n+x\n*** End Patch";
		// Unknown key, naming it and the accepted keys.
		let error = tool
			.validate(&json!({"input": valid_patch, "bogus": 1}), 1_000_000)
			.expect_err("unknown key");
		assert!(error.message.contains("bogus"), "{}", error.message);
		assert!(error.message.contains("input"), "{}", error.message);
		assert!(error.message.contains("patch"), "{}", error.message);
		// Neither key.
		assert!(tool.validate(&json!({}), 1_000_000).is_err());
		// Both keys — even with equal values — are an error.
		let both = tool
			.validate(&json!({"input": valid_patch, "patch": valid_patch}), 1_000_000)
			.expect_err("both keys");
		assert!(both.message.contains("not both"), "{}", both.message);
		assert!(
			tool
				.validate(
					&json!({"input": valid_patch, "patch": "*** Begin Patch\n*** End Patch"}),
					1_000_000
				)
				.is_err()
		);
		// Non-string values.
		assert!(tool.validate(&json!({"input": 1}), 1_000_000).is_err());
		assert!(tool.validate(&json!({"patch": 1}), 1_000_000).is_err());
		// Oversize under either key.
		assert!(tool.validate(&json!({"input": valid_patch}), 10).is_err());
		assert!(tool.validate(&json!({"patch": valid_patch}), 10).is_err());
		// Each single key passes.
		assert!(
			tool
				.validate(&json!({"input": valid_patch}), 1_000_000)
				.is_ok()
		);
		assert!(
			tool
				.validate(&json!({"patch": valid_patch}), 1_000_000)
				.is_ok()
		);
		assert_eq!(tool.schema()["additionalProperties"], json!(false));
	}

	#[test]
	fn d6_cases_through_prepare_call() {
		let limits = ToolLimits::new(64 * 1024, 1_000_000);
		let valid_patch = "*** Begin Patch\n*** Add File: a.txt\n+x\n*** End Patch";
		assert!(prepare_call("apply_patch", &json!({"input": valid_patch}), limits).is_ok());
		assert!(prepare_call("apply_patch", &json!({"patch": valid_patch}), limits).is_ok());
		assert!(
			prepare_call("apply_patch", &json!({"input": valid_patch, "patch": valid_patch}), limits)
				.is_err()
		);
		assert!(prepare_call("apply_patch", &json!({}), limits).is_err());
		assert!(
			prepare_call("apply_patch", &json!({"input": valid_patch, "bogus": 1}), limits).is_err()
		);
		assert!(
			prepare_call(
				"apply_patch",
				&json!({"input": valid_patch}),
				ToolLimits::new(64 * 1024, 10)
			)
			.is_err()
		);
	}

	#[tokio::test]
	async fn crlf_bom_update_round_trips_through_workspace() {
		let (ctx, workspace) = test_ctx(&[("f.txt", "\u{feff}one\r\ntwo\r\n")]);
		let patch = concat!(
			"*** Begin Patch\n",
			"*** Update File: f.txt\n",
			"@@\n",
			" one\r\n",
			"-two\r\n",
			"+TWO\r\n",
			"*** End Patch",
		);
		let result = run(&ctx, patch).await;
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "f.txt").as_deref(), Some("\u{feff}one\r\nTWO\r\n"));
	}

	#[tokio::test]
	async fn truncated_read_is_refused_before_any_write() {
		let (ctx, workspace) = test_ctx_too_large_whole(&[("big.txt", "x\n")]);
		let patch = concat!(
			"*** Begin Patch\n",
			"*** Update File: big.txt\n",
			"@@\n",
			"-x\n",
			"+y\n",
			"*** End Patch",
		);
		let result = run(&ctx, patch).await;
		assert!(!result.ok);
		let message = result.error.expect("error").message;
		assert!(message.contains("too large to patch"), "{message}");
		assert!(message.contains("truncated"), "{message}");
		assert!(message.contains(&format!("{WHOLE_FILE_READ_LIMIT}-byte")), "{message}");
		assert_eq!(file_text(&workspace, "big.txt").as_deref(), Some("x\n"));
		// A delete needs no whole content: it still removes the file.
		let deleted = run(&ctx, "*** Begin Patch\n*** Delete File: big.txt\n*** End Patch").await;
		assert!(deleted.ok, "error: {:?}", deleted.error);
		assert_eq!(file_text(&workspace, "big.txt"), None);
	}

	#[tokio::test]
	async fn move_source_removal_failure_reports_source_path() {
		// PR 2.3 review P2: commit writes the destination, then
		// the source removal fails (`failed_path` is the source);
		// attribution must name the source, not only the move
		// destination.
		let (ctx, workspace) = test_ctx(&[("src.txt", "body\n")]);
		workspace.set_fail_remove_at(Some(1));
		let patch = "*** Begin Patch\n*** Update File: src.txt\n*** Move to: \
		             dst.txt\n@@\n-body\n+moved\n*** End Patch";
		let result = run(&ctx, patch).await;
		assert!(!result.ok);
		// Destination rolled back; source intact.
		assert_eq!(file_text(&workspace, "dst.txt"), None);
		assert_eq!(file_text(&workspace, "src.txt").as_deref(), Some("body\n"));
		let details = result.details.expect("details");
		assert_eq!(details["failed"].as_array().expect("failed"), &vec![json!("src.txt")]);
		assert_eq!(details["perFileResults"][0]["isError"], json!(true));
		assert!(
			details["perFileResults"][0]["errorText"]
				.as_str()
				.expect("errorText")
				.contains("src.txt")
		);
		let content = result.content.expect("content");
		assert!(!content.contains("move dst.txt: ok"), "content: {content}");
		assert!(content.contains("Error applying patch to src.txt"), "content: {content}");
	}

	#[test]
	fn partial_move_destination_not_rolled_back_is_not_ok() {
		// Direct attribution check: a destination that stayed
		// live after the source removal failed and its rollback
		// failed is a partial move reported against the source,
		// never `move <dest>: ok`.
		let sections = parse_patch(
			"*** Begin Patch\n*** Update File: src.txt\n*** Move to: dst.txt\n@@\n-body\n+moved\n*** \
			 End Patch",
		)
		.expect("parses");
		let prepared = vec![PreparedFile {
			path:        "dst.txt".to_string(),
			source_path: "src.txt".to_string(),
			kind:        "move",
			before:      "body\n".to_string(),
			after:       "moved\n".to_string(),
			new_tag:     None,
			warnings:    Vec::new(),
		}];
		let failure = CommitFailure {
			error:       ApiError::internal("simulated remove failure"),
			report:      crate::edit_core::r#virtual::CommitReport {
				applied:         vec!["dst.txt".to_string()],
				rolled_back:     Vec::new(),
				not_rolled_back: vec!["dst.txt".to_string()],
			},
			failed_path: Some("src.txt".to_string()),
		};
		let execution = commit_failure_execution(&sections, &prepared, &failure, true);
		let details = execution.details.expect("details");
		assert_eq!(details["failed"].as_array().expect("failed"), &vec![json!("src.txt")]);
		assert!(details["applied"].as_array().expect("applied").is_empty());
		assert_eq!(details["perFileResults"][0]["isError"], json!(true));
		let content = execution.content.expect("content");
		assert!(!content.contains("move dst.txt: ok"), "content: {content}");
		assert!(content.contains("partial move"), "content: {content}");
		assert!(content.contains("Error applying patch to src.txt"), "content: {content}");
	}

	#[test]
	fn summarize_counts_parsed_sections_not_context_lines() {
		// A context line whose content starts with `*** ` must
		// not be counted as a section header.
		let patch = "*** Begin Patch\n*** Update File: f.txt\n@@\n *** Update File: \
		             fake.txt\n-old\n+new\n*** End Patch";
		assert_eq!(ApplyPatchTool.summarize(&json!({"patch": patch})), "apply_patch [1 file(s)]");
	}
}
