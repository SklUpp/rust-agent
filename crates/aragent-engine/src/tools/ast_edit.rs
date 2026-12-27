use std::{future::Future, pin::Pin, sync::Mutex};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_nonempty_str, truncate_head},
	diff::{diff_lines_from_ops, diff_ops, numbered_diff, numbered_diff_from_ops},
	domain::{ApiError, ErrorCode, Result},
	ports::{
		AstEditPreview, BoundedFile, Tool, ToolContext, ToolExecution, is_cancelled,
		stable_text_hash,
	},
};

/// One staged ast_edit file awaiting `write xd://resolve` (legacy
/// PendingStore/staged_ops shape, crates/pi-agent/src/tools/pending.rs:1-12):
/// the preview-time content hash gates the apply.
#[derive(Debug, Clone)]
pub(crate) struct StagedAstEditFile {
	pub(crate) path: String,
	pub(crate) before_hash: u64,
	pub(crate) before: String,
	pub(crate) after: String,
	pub(crate) replacements: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct StagedAstEdit {
	pub(crate) label: String,
	pub(crate) files: Vec<StagedAstEditFile>,
}

/// Slice-2 caps (OMP/legacy schemas carry no explicit ceilings).
const MAX_AST_EDIT_OPS: usize = 16;
const MAX_AST_EDIT_PATHS: usize = 64;

/// `ast_edit` tool: dry-run preview staged in-session; applying happens
/// through `write xd://resolve` (routed back here by the write tool's
/// generic device dispatch with `{"op": "resolve"|"reject", "reason"}`),
/// discarding through `xd://reject`.
pub struct AstEditTool;

impl Tool for AstEditTool {
	fn name(&self) -> &str {
		"ast_edit"
	}

	fn description(&self) -> &str {
		"Perform AST-aware structural rewrites. Always returns a staged preview (files are NOT modified); apply it by writing a one-sentence reason to xd://resolve with the write tool, discard with xd://reject."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"ops": {
					"type": "array",
					"minItems": 1,
					"description": "rewrite ops",
					"items": {
						"type": "object",
						"properties": {
							"pat": {"type": "string", "description": "ast pattern"},
							"out": {"type": "string", "description": "replacement template; reuse named captures such as $NAME from pat"}
						},
						"required": ["pat", "out"],
						"additionalProperties": false
					}
				},
				"paths": {
					"type": "array",
					"minItems": 1,
					"description": "files, directories, or globs to rewrite",
					"items": {"type": "string"}
				}
			},
			"required": ["ops", "paths"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		let ops = args
			.get("ops")
			.and_then(Value::as_array)
			.map_or(0, Vec::len);
		let paths = args
			.get("paths")
			.and_then(Value::as_array)
			.map_or(0, Vec::len);
		format!("ast_edit [{ops} op(s) x {paths} path(s)]")
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		// Staged-preview resolution routed through xd:// dispatch
		// (`write xd://resolve|reject` → ast_edit `op` args): validate
		// that internal shape; direct calls keep ops/paths rules.
		// Depth-0 direct calls never reach policy with this shape: the
		// engine's depth-0 preparation (`prepare_depth0_call`) rejects
		// `op` before the policy gate, while nested invoker calls
		// dispatch straight to this `validate`.
		if let Some(op) = args.get("op").and_then(Value::as_str) {
			ensure_only_keys(args, &["op", "reason"])?;
			if !matches!(op, "resolve" | "reject") {
				return Err(ApiError::invalid_request("\"op\" must be resolve or reject"));
			}
			let _ = args.get("reason").and_then(Value::as_str).ok_or_else(|| {
				ApiError::invalid_request("\"reason\" must be a string")
			})?;
			return Ok(());
		}
		ensure_only_keys(args, &["ops", "paths"])?;
		let _ = parse_ast_edit_ops(args)?;
		let _ = parse_ast_edit_paths(args)?;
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
			// Internal staged-op shape is only reachable via the write
			// tool's xd:// dispatch (depth ≥ 1, where the outer write
			// already passed policy/approval). A direct depth-0 call
			// must not apply/reject staged edits behind that gate.
			if ctx.depth == 0 && args.get("op").is_some() {
				return Err(ApiError::invalid_request(
					"\"op\" is internal: resolve staged edits via write xd://resolve",
				));
			}
			// Staged-op routing (xd://resolve|reject via the write
			// tool's generic dispatch): handled here over ast_state.
			match args.get("op").and_then(Value::as_str) {
				Some("resolve") => {
					let reason = args.get("reason").and_then(Value::as_str).unwrap_or("");
					return execute_ast_edit_resolve(ctx, reason).await;
				},
				Some("reject") => {
					let reason = args.get("reason").and_then(Value::as_str).unwrap_or("");
					return Ok(execute_ast_edit_reject(&ctx.ast_state, reason));
				},
				Some(other) => {
					return Err(ApiError::invalid_request(format!(
						"\"op\" must be resolve or reject, got {other:?}"
					)));
				},
				None => {},
			}
			let ops = parse_ast_edit_ops(&args)?;
			let paths = parse_ast_edit_paths(&args)?;
			let preview = ctx.file_search.ast_edit_preview(&ops, &paths, ctx.cancel.clone()).await?;
			Ok(stage_ast_edit(&ctx.ast_state, preview, ctx.limits.max_output_bytes))
		})
	}
}

/// Stage a dry-run ast_edit preview for a later write xd://resolve
/// (legacy preview_pending_notice + plain-line rendering,
/// crates/pi-agent/src/tools/ast_edit.rs:60-66,814-859 narrowed: no
/// hashline tags). An unchanged preview stages nothing.
fn stage_ast_edit(
	state: &Mutex<Vec<StagedAstEdit>>,
	preview: AstEditPreview,
	max: usize,
) -> ToolExecution {
	let total_replacements: u32 = preview.files.iter().map(|f| f.replacements).sum();
	let mut details = json!({
		"applied": false,
		"totalReplacements": total_replacements,
		"filesTouched": preview.files.len(),
		"filesSearched": preview.files_searched,
		"files": preview.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
	});
	if !preview.parse_errors.is_empty() {
		details["parseErrors"] = json!(preview.parse_errors);
	}
	if preview.files.is_empty() {
		let content = "No replacements made".to_string();
		return ToolExecution::success(content, false).with_details(Some(details));
	}
	let label = format!(
		"AST Edit: {} replacement{} in {} file{}",
		total_replacements,
		if total_replacements == 1 { "" } else { "s" },
		preview.files.len(),
		if preview.files.len() == 1 { "" } else { "s" },
	);
	let mut lines = vec![
		"Staged as a proposal — files NOT modified yet. To apply: write a one-sentence reason to xd://resolve. To discard: write to xd://reject.".to_string(),
		String::new(),
		label.clone(),
	];
	let mut staged_files = Vec::with_capacity(preview.files.len());
	let mut diff_parts: Vec<String> = Vec::with_capacity(preview.files.len());
	for file in &preview.files {
		lines.push(String::new());
		lines.push(format!(
			"{} ({} replacement{}):",
			file.path,
			file.replacements,
			if file.replacements == 1 { "" } else { "s" }
		));
		let ops = diff_ops(&file.before, &file.after);
		lines.extend(diff_lines_from_ops(&ops));
		let (file_diff, _) = numbered_diff_from_ops(&ops);
		if !file_diff.is_empty() {
			diff_parts.push(format!("{}\n{file_diff}", file.path));
		}
		staged_files.push(StagedAstEditFile {
			path: file.path.clone(),
			before_hash: file.before_hash,
			before: file.before.clone(),
			after: file.after.clone(),
			replacements: file.replacements,
		});
	}
	// Multi-file details.diff: per-file numbered blocks joined under a
	// bare path header line (choice: no angle brackets/count suffix, so
	// headers stay distinguishable from `-n|`/`+n|`/` n|` rows).
	if !diff_parts.is_empty() {
		details["diff"] = json!(diff_parts.join("\n\n"));
	}
	if !preview.parse_errors.is_empty() {
		lines.push(String::new());
		lines.push("Parse issues:".to_string());
		for error in &preview.parse_errors {
			lines.push(format!("- {error}"));
		}
	}
	state
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.push(StagedAstEdit { label, files: staged_files });
	let (content, truncated) = truncate_head(&lines.join("\n"), max);
	ToolExecution::success(content, truncated).with_details(Some(details))
}

fn execute_ast_edit_reject(state: &Mutex<Vec<StagedAstEdit>>, reason: &str) -> ToolExecution {
	// Legacy pending.rs reject: discard the newest staged preview;
	// with nothing pending this succeeds (the requested end-state
	// already holds) instead of erroring.
	let reason = reason.trim();
	let staged = state
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.pop();
	let Some(staged) = staged else {
		return ToolExecution::success(
			"Nothing to reject; no pending action remains.".to_string(),
			false,
		)
		.with_details(Some(json!({"discarded": false, "action": "discard", "reason": reason})));
	};
	let content = if reason.is_empty() {
		format!("Discarded: {}.", staged.label)
	} else {
		format!("Discarded: {}. Reason: {reason}", staged.label)
	};
	ToolExecution::success(content, false)
		.with_details(Some(json!({"discarded": true, "label": staged.label})))
}

/// Outcome of re-verifying one staged file at resolve time.
enum ResolveRead {
	Fresh,
	Stale,
	TooLarge(usize),
	Failed(ApiError),
}

/// Classify the bounded re-read of one staged file: a hash match is
/// fresh, a mismatch is stale, an over-limit file is its own
/// failure (never stale), and a read error (including cancellation)
/// propagates as `Failed` for the caller to disposition.
fn classify_resolve_read(read: Result<BoundedFile, ApiError>, before_hash: u64) -> ResolveRead {
	match read {
		Ok(BoundedFile::Whole(current)) if stable_text_hash(&current) == before_hash => {
			ResolveRead::Fresh
		},
		Ok(BoundedFile::Whole(_)) => ResolveRead::Stale,
		Ok(BoundedFile::TooLarge { limit }) => ResolveRead::TooLarge(limit),
		Err(error) => ResolveRead::Failed(error),
	}
}

/// Apply the newest staged preview (legacy pending.rs resolve,
/// crates/pi-agent/src/tools/pending.rs:267-295): each file's hash is
/// re-verified immediately before that file is written (TOCTOU); a
/// stale file is retained as failed while the others proceed. A
/// failure mid-apply is reported as a partial apply (never a
/// transaction) and the failed files stay pending for retry or a
/// later reject.
async fn execute_ast_edit_resolve(ctx: &ToolContext<'_>, reason: &str) -> Result<ToolExecution> {
	let staged = {
		let guard = ctx.ast_state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		guard.last().cloned()
	};
	let Some(staged) = staged else {
		return Ok(ToolExecution {
			ok: false,
			content: Some("No staged ast_edit preview to apply.".to_string()),
			error: Some(ApiError::invalid_request("no staged ast_edit preview")),
			truncated: false,
			edit_context_before: None,
			edit_context_after: None,
			details: None,
			duration_ms: None,
		});
	};
	let mut applied: Vec<String> = Vec::new();
	let mut diff_parts: Vec<String> = Vec::new();
	let mut failed: Vec<String> = Vec::new();
	let mut failed_files: Vec<StagedAstEditFile> = Vec::new();
	for file in &staged.files {
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		// Re-verify this file's hash immediately before writing it:
		// a change since the preview makes only this file
		// failed/retained; the rest still proceed. Cancellation is
		// never reported as stale — it aborts the apply (the staged
		// state is left untouched, so already-applied files read as
		// stale on a later retry; applies are never transactions).
		match classify_resolve_read(
			ctx.workspace.read_whole_cancelled(&file.path, ctx.cancel.clone()).await,
			file.before_hash,
		) {
			ResolveRead::Fresh => {},
			ResolveRead::Stale => {
				failed.push(format!("{}: changed since preview (stale)", file.path));
				failed_files.push(file.clone());
				continue;
			},
			ResolveRead::TooLarge(limit) => {
				failed.push(format!(
					"{}: too large to verify against preview (>{limit} bytes)",
					file.path
				));
				failed_files.push(file.clone());
				continue;
			},
			ResolveRead::Failed(error) => {
				if error.code == ErrorCode::Cancelled || is_cancelled(&ctx.cancel) {
					return Err(if is_cancelled(&ctx.cancel) {
						ApiError::cancelled()
					} else {
						error
					});
				}
				failed.push(format!("{}: unreadable since preview ({error})", file.path));
				failed_files.push(file.clone());
				continue;
			},
		}
		match ctx.workspace.write_text_cancelled(&file.path, &file.after, ctx.cancel.clone()).await {
			Ok(()) => {
				applied.push(file.path.clone());
				let (file_diff, _) = numbered_diff(&file.before, &file.after);
				if !file_diff.is_empty() {
					diff_parts.push(format!("{}\n{file_diff}", file.path));
				}
			},
			Err(error) => {
				if error.code == ErrorCode::Cancelled || is_cancelled(&ctx.cancel) {
					return Err(error);
				}
				failed.push(format!("{}: {error}", file.path));
				failed_files.push(file.clone());
			},
		}
	}
	{
		let mut guard = ctx.ast_state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		if failed_files.is_empty() {
			guard.pop();
		} else if let Some(pending) = guard.last_mut() {
			// Applied files are done; only the failed remainder stays staged.
			pending.files = failed_files;
		}
	}
	let reason = reason.trim();
	let mut content = format!(
		"Applied: {} ({} file{}). Reason: {reason}",
		staged.label,
		applied.len(),
		if applied.len() == 1 { "" } else { "s" }
	);
	if !failed.is_empty() {
		content.push_str(&format!(
			"\nPartial apply — {} file(s) failed to write: {}. The failed files remain staged; retry with xd://resolve or discard with xd://reject.",
			failed.len(),
			failed.join("; ")
		));
	}
	let ok = failed.is_empty();
	let mut details = json!({
		"applied": applied,
		"failed": failed,
		"retained": !ok,
		"label": staged.label,
	});
	if !diff_parts.is_empty() {
		details["diff"] = json!(diff_parts.join("\n\n"));
	}
	Ok(ToolExecution {
		ok,
		content: Some(content),
		error: if ok {
			None
		} else {
			Some(ApiError::internal("ast_edit apply partially failed"))
		},
		truncated: false,
		edit_context_before: None,
		edit_context_after: None,
		details: Some(details),
		duration_ms: None,
	})
}

/// Parse ast_edit ops (legacy parse_ops,
/// crates/pi-agent/src/tools/ast_edit.rs:434-476): 1..=16 entries,
/// non-empty unique patterns.
pub(crate) fn parse_ast_edit_ops(args: &Value) -> Result<Vec<(String, String)>> {
	let entries = args
		.get("ops")
		.and_then(Value::as_array)
		.ok_or_else(|| ApiError::invalid_request("missing 'ops' parameter"))?;
	if entries.is_empty() || entries.len() > MAX_AST_EDIT_OPS {
		return Err(ApiError::invalid_request(format!(
			"`ops` must include 1..={MAX_AST_EDIT_OPS} op entries"
		)));
	}
	let mut seen: Vec<String> = Vec::new();
	let mut ops = Vec::with_capacity(entries.len());
	for (index, entry) in entries.iter().enumerate() {
		ensure_only_keys(entry, &["pat", "out"])?;
		let pat = required_nonempty_str(entry, "pat")?.to_string();
		let out = entry
			.get("out")
			.and_then(Value::as_str)
			.ok_or_else(|| ApiError::invalid_request(format!("`ops[{index}].out` must be a string")))?
			.to_string();
		if seen.contains(&pat) {
			return Err(ApiError::invalid_request(format!("Duplicate rewrite pattern: {pat}")));
		}
		seen.push(pat.clone());
		ops.push((pat, out));
	}
	Ok(ops)
}

/// Parse ast_edit paths (legacy parse_paths,
/// crates/pi-agent/src/tools/ast_edit.rs:478-501): 1..=64 non-blank strings.
pub(crate) fn parse_ast_edit_paths(args: &Value) -> Result<Vec<String>> {
	let entries = args
		.get("paths")
		.and_then(Value::as_array)
		.ok_or_else(|| ApiError::invalid_request("missing 'paths' parameter"))?;
	if entries.is_empty() || entries.len() > MAX_AST_EDIT_PATHS {
		return Err(ApiError::invalid_request(format!(
			"`paths` must include 1..={MAX_AST_EDIT_PATHS} entries"
		)));
	}
	let mut paths = Vec::with_capacity(entries.len());
	for (index, entry) in entries.iter().enumerate() {
		let path = entry
			.as_str()
			.ok_or_else(|| ApiError::invalid_request(format!("`paths[{index}]` must be a string")))?;
		if path.trim().is_empty() {
			return Err(ApiError::invalid_request(format!("`paths[{index}]` must be a non-empty path")));
		}
		paths.push(path.to_string());
	}
	Ok(paths)
}

#[cfg(test)]
mod tests {
	use super::{ResolveRead, classify_resolve_read};
	use crate::{
		domain::{ApiError, ErrorCode},
		ports::{BoundedFile, WHOLE_FILE_READ_LIMIT, stable_text_hash},
	};

	#[test]
	fn resolve_read_classifies_fresh_stale_and_too_large() {
		let before = stable_text_hash("fn main() {}\n");
		assert!(matches!(
			classify_resolve_read(Ok(BoundedFile::Whole("fn main() {}\n".to_string())), before),
			ResolveRead::Fresh
		));
		assert!(matches!(
			classify_resolve_read(Ok(BoundedFile::Whole("changed\n".to_string())), before),
			ResolveRead::Stale
		));
		// Over-limit is its own failure class, never stale.
		assert!(matches!(
			classify_resolve_read(
				Ok(BoundedFile::TooLarge { limit: WHOLE_FILE_READ_LIMIT }),
				before
			),
			ResolveRead::TooLarge(limit) if limit == WHOLE_FILE_READ_LIMIT
		));
	}

	#[test]
	fn resolve_read_propagates_cancellation_as_failed() {
		// Cancellation surfaces as a failed read carrying the
		// cancelled code, so the resolve loop aborts instead of
		// labeling the file stale.
		match classify_resolve_read(Err(ApiError::cancelled()), 0) {
			ResolveRead::Failed(error) => assert_eq!(error.code, ErrorCode::Cancelled),
			ResolveRead::Fresh | ResolveRead::Stale | ResolveRead::TooLarge(_) => {
				panic!("cancelled read must classify as Failed")
			},
		}
	}
}
