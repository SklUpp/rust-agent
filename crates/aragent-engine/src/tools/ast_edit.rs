use std::{future::Future, pin::Pin, sync::Mutex};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_nonempty_str},
	details::{AstEditStageDetails, AstEditStagedDetails, to_value},
	diff::{diff_lines_from_ops, diff_ops, numbered_diff, numbered_diff_from_ops},
	domain::{ApiError, ErrorCode, Result},
	edit_core::publish_snapshot,
	ports::{
		AstEditPreview, BoundedFile, Tool, ToolContext, ToolExecution, is_cancelled, stable_text_hash,
	},
};

/// Maximum staged batches retained per session (PR 2.4 D7): staging a
/// further batch drops the oldest so a long session cannot accumulate
/// unbounded before/after text in memory.
pub(crate) const STAGING_STORE_CAP: usize = 4;

/// Legacy parity caps for ast_edit request parsing (`parse_ops` /
/// `parse_paths` in the donor): at most 16 rewrite ops and 64 paths
/// per request.
const MAX_AST_EDIT_OPS: usize = 16;
const MAX_AST_EDIT_PATHS: usize = 64;

/// One staged file rewrite awaiting `write xd://resolve`: `base_hash`
/// is the preview-time content hash (`AstEditFilePreview.before_hash`,
/// see [`crate::ports::stable_text_hash`]) gating the apply.
#[derive(Debug, Clone)]
pub struct ByteEdit {
	pub path:         String,
	pub base_hash:    u64,
	pub before:       String,
	pub after:        String,
	pub replacements: u32,
}

impl ByteEdit {
	/// Compatibility alias for the preview-time hash name.
	#[must_use]
	pub fn before_hash(&self) -> u64 {
		self.base_hash
	}
}

/// One staged preview batch (legacy PendingStore shape,
/// crates/pi-agent/src/tools/pending.rs): newest applies first.
#[derive(Debug, Clone)]
pub struct StagedBatch {
	pub label:      String,
	pub files:      Vec<ByteEdit>,
	/// Store generation assigned when this batch was staged.
	pub generation: u64,
}

#[derive(Debug)]
struct StagingInner {
	stack:      Vec<StagedBatch>,
	generation: u64,
}

/// Session-scoped staging stack for ast_edit previews (D7): cap
/// [`STAGING_STORE_CAP`] with oldest-first eviction, plus a monotonic
/// `generation` bumped on every stage/pop/clear/finish so a
/// resolve/reject already in flight cannot resurrect or clobber a
/// batch staged (or cleared by a rewind) after it started. The store
/// owns its mutex; callers hold only the `Arc`.
#[derive(Debug)]
pub struct StagingStore {
	inner: Mutex<StagingInner>,
}

impl Default for StagingStore {
	fn default() -> Self {
		Self::new()
	}
}

impl StagingStore {
	#[must_use]
	pub fn new() -> Self {
		Self { inner: Mutex::new(StagingInner { stack: Vec::new(), generation: 0 }) }
	}

	fn lock(&self) -> std::sync::MutexGuard<'_, StagingInner> {
		self
			.inner
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	/// Current monotonic generation (bumped on stage/pop/clear/finish).
	#[must_use]
	pub fn generation(&self) -> u64 {
		self.lock().generation
	}

	#[must_use]
	pub fn len(&self) -> usize {
		self.lock().stack.len()
	}

	#[must_use]
	pub fn is_empty(&self) -> bool {
		self.len() == 0
	}

	/// Oldest-first snapshot of the staged stack (test/diagnostic seam).
	#[must_use]
	pub fn snapshot(&self) -> Vec<StagedBatch> {
		self.lock().stack.clone()
	}

	/// Newest batch plus the generation captured atomically with it:
	/// the pair a resolve compares against when finishing.
	#[must_use]
	pub fn newest_with_generation(&self) -> (Option<StagedBatch>, u64) {
		let guard = self.lock();
		(guard.stack.last().cloned(), guard.generation)
	}

	/// Push a batch, dropping oldest batches past the cap. Returns the
	/// new store generation (also the batch's `generation`).
	pub fn stage(&self, label: String, files: Vec<ByteEdit>) -> u64 {
		let mut inner = self.lock();
		inner.generation = inner.generation.saturating_add(1);
		let generation = inner.generation;
		inner.stack.push(StagedBatch { label, files, generation });
		while inner.stack.len() > STAGING_STORE_CAP {
			inner.stack.remove(0);
			tracing::warn!(ev = "staging.evict_oldest", cap = STAGING_STORE_CAP,);
		}
		generation
	}

	/// Atomically pop the newest batch, returning it with the
	/// generation captured before the pop (the reject path).
	pub fn take_newest(&self) -> (Option<StagedBatch>, u64) {
		let mut inner = self.lock();
		let generation = inner.generation;
		let popped = inner.stack.pop();
		if popped.is_some() {
			inner.generation = inner.generation.saturating_add(1);
		}
		(popped, generation)
	}

	/// Finish a resolve that started at `started_generation`: only if
	/// no stage/pop/clear intervened, pop the batch (no failures) or
	/// replace its files with the failed/unwritten remainder. Returns
	/// whether the store was mutated; `false` means the batch was
	/// superseded mid-apply and nothing is resurrected.
	pub fn finish_resolve(&self, started_generation: u64, failed_files: Vec<ByteEdit>) -> bool {
		let mut inner = self.lock();
		if inner.generation != started_generation || inner.stack.is_empty() {
			return false;
		}
		if failed_files.is_empty() {
			inner.stack.pop();
		} else if let Some(top) = inner.stack.last_mut() {
			top.files = failed_files;
		} else {
			return false;
		}
		inner.generation = inner.generation.saturating_add(1);
		true
	}

	/// Drop every staged batch (rewind reset); always bumps generation
	/// so an in-flight resolve/reject finishing afterwards is a no-op.
	pub fn clear(&self) {
		let mut inner = self.lock();
		inner.stack.clear();
		inner.generation = inner.generation.saturating_add(1);
	}
}

pub struct AstEditTool;

/// `ast_edit` tool: dry-run preview staged in-session; applying happens
/// through `write xd://resolve`, discarding through `xd://reject`
/// (both handled directly by the write tool over the staging store —
/// there is no internal `ast_edit {op}` form).

impl Tool for AstEditTool {
	fn name(&self) -> &str {
		"ast_edit"
	}

	fn description(&self) -> &str {
		"AST structural rewrite; stages a preview without editing files. Apply via write to \
		 xd://resolve (one-sentence reason) or xd://reject."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"ops": {
					"type": "array",
					"minItems": 1,
					"description": "ops",
					"items": {
						"type": "object",
						"properties": {
							"pat": {"type": "string", "description": "AST pattern"},
							"out": {"type": "string", "description": "replacement; reuse $NAME captures from pat"}
						},
						"required": ["pat", "out"],
						"additionalProperties": false
					}
				},
				"paths": {
					"type": "array",
					"minItems": 1,
					"description": "files, dirs, or globs",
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
		ensure_only_keys(args, &["ops", "paths"])?;
		let _ = parse_ast_edit_ops(args)?;
		let _ = parse_ast_edit_paths(args)?;
		Ok(())
	}

	fn prepare(&self, args: &Value, _max_text_bytes: usize) -> Result<crate::ports::ParsedArgs> {
		ensure_only_keys(args, &["ops", "paths"])?;
		let ops = parse_ast_edit_ops(args)?;
		let paths = parse_ast_edit_paths(args)?;
		Ok(crate::ports::ParsedArgs::AstEdit { ops, paths })
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let ops = parse_ast_edit_ops(&args)?;
			let paths = parse_ast_edit_paths(&args)?;
			self.execute_parsed_args(ctx, ops, paths).await
		})
	}

	fn execute_parsed<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		parsed: crate::ports::ParsedArgs,
		_raw_args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let crate::ports::ParsedArgs::AstEdit { ops, paths } = parsed else {
				return Err(ApiError::internal("mismatched parsed arguments for ast_edit"));
			};
			self.execute_parsed_args(ctx, ops, paths).await
		})
	}
}

impl AstEditTool {
	async fn execute_parsed_args(
		&self,
		ctx: &ToolContext<'_>,
		ops: Vec<(String, String)>,
		paths: Vec<String>,
	) -> Result<ToolExecution> {
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		let preview = ctx
			.file_search
			.ast_edit_preview(&ops, &paths, ctx.cancel.clone())
			.await?;
		Ok(stage_ast_edit(ctx, preview, ctx.limits.max_output_bytes).await)
	}
}

/// Stage a dry-run ast_edit preview for a later write xd://resolve
/// (legacy preview_pending_notice + plain-line rendering,
/// crates/pi-agent/src/tools/ast_edit.rs:60-66,814-859 narrowed: no
/// hashline tags). An unchanged preview stages nothing.
async fn stage_ast_edit(
	ctx: &ToolContext<'_>,
	preview: AstEditPreview,
	max: usize,
) -> ToolExecution {
	let total_replacements: u32 = preview.files.iter().map(|f| f.replacements).sum();
	let mut details = AstEditStageDetails {
		applied: Some(false),
		total_replacements: Some(total_replacements),
		files_touched: Some(preview.files.len()),
		files_searched: Some(preview.files_searched),
		files: Some(
			preview
				.files
				.iter()
				.map(|f| f.path.clone())
				.collect::<Vec<_>>(),
		),
		..AstEditStageDetails::default()
	};
	if !preview.parse_errors.is_empty() {
		let (kept, dropped) = crate::tools::read::cap_warning_list(&preview.parse_errors);
		details.parse_errors = Some(kept);
		if dropped > 0 {
			details.parse_errors_truncated = Some(dropped);
		}
	}
	if preview.files.is_empty() {
		let content = "No replacements made".to_string();
		return ToolExecution::success(content, false).with_details(Some(to_value(&details)));
	}
	let label = format!(
		"AST Edit: {} replacement{} in {} file{}",
		total_replacements,
		if total_replacements == 1 { "" } else { "s" },
		preview.files.len(),
		if preview.files.len() == 1 { "" } else { "s" },
	);
	let mut lines = vec![
		"Staged as a proposal — files NOT modified yet. To apply: write a one-sentence reason to \
		 xd://resolve. To discard: write to xd://reject."
			.to_string(),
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
		staged_files.push(ByteEdit {
			path:         file.path.clone(),
			base_hash:    file.before_hash,
			before:       file.before.clone(),
			after:        file.after.clone(),
			replacements: file.replacements,
		});
	}
	// Multi-file details.diff: per-file numbered blocks joined under a
	// bare path header line (choice: no angle brackets/count suffix, so
	// headers stay distinguishable from `-n|`/`+n|`/` n|` rows).
	if !diff_parts.is_empty() {
		details.diff = Some(diff_parts.join("\n\n"));
	}
	if !preview.parse_errors.is_empty() {
		lines.push(String::new());
		lines.push("Parse issues:".to_string());
		for error in &preview.parse_errors {
			lines.push(format!("- {error}"));
		}
	}
	let generation = ctx.staging_store.stage(label, staged_files);
	details.generation = Some(generation);
	details.pending = Some(true);
	let body = lines.join("\n");
	let (content, truncated) = crate::output_sink::bound_output(
		&body,
		&crate::output_sink::OutputLimits::from_budget(max),
		ctx.artifact_store.as_ref(),
		&ctx.session_id,
		ctx.cancel.clone(),
		true,
	)
	.await;
	ToolExecution::success(content, truncated).with_details(Some(to_value(&details)))
}

/// Symmetric details shape for staged-batch resolution: resolve and
/// reject both report the action taken, what applied/discarded, any
/// failures, whether a batch remains pending, its label, the caller's
/// reason, and the store generation captured when the call started.
/// (`label` is `null` when nothing was staged.)
fn staged_details(
	action: &str,
	applied: &[String],
	failed: &[String],
	retained: bool,
	discarded: bool,
	label: Option<&str>,
	reason: &str,
	generation: u64,
) -> AstEditStagedDetails {
	AstEditStagedDetails {
		action:     Some(action.to_string()),
		applied:    Some(applied.to_vec()),
		failed:     Some(failed.to_vec()),
		retained:   Some(retained),
		pending:    Some(retained),
		discarded:  Some(discarded),
		label:      Some(label.map(str::to_string)),
		reason:     Some(reason.to_string()),
		generation: Some(generation),
		diff:       None,
	}
}

/// Discard the newest staged batch (legacy pending.rs reject): with
/// nothing pending this succeeds (the requested end-state already
/// holds) instead of erroring. Called directly by the write tool for
/// `xd://reject`; the generation is captured atomically with the pop.
pub(crate) fn execute_ast_edit_reject(store: &StagingStore, reason: &str) -> ToolExecution {
	let reason = reason.trim();
	let (staged, generation) = store.take_newest();
	let Some(staged) = staged else {
		tracing::debug!(ev = "staging.reject_empty");
		return ToolExecution::success(
			"Nothing to reject; no pending action remains.".to_string(),
			false,
		)
		.with_details(Some(to_value(&staged_details(
			"discard",
			&[],
			&[],
			false,
			false,
			None,
			reason,
			generation,
		))));
	};
	tracing::info!(
		ev = "staging.reject",
		label = %staged.label,
		files = staged.files.len(),
		generation = generation,
	);
	let content = if reason.is_empty() {
		format!("Discarded: {}.", staged.label)
	} else {
		format!("Discarded: {}. Reason: {reason}", staged.label)
	};
	ToolExecution::success(content, false).with_details(Some(to_value(&staged_details(
		"discard",
		&[],
		&[],
		false,
		true,
		Some(&staged.label),
		reason,
		generation,
	))))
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

/// Apply the newest staged batch (D7 stop-on-stale; legacy
/// pending.rs resolve, crates/pi-agent/src/tools/pending.rs:267-295):
/// BEFORE any disk write, every batch file is re-read bounded and
/// hash-checked against its preview-time `base_hash`. If any file is
/// not fresh (stale, too large, or unreadable), ZERO files are
/// written, the whole batch stays pending untouched, and the result
/// is a real `Conflict` failure. Only an all-fresh batch is written;
/// a write failure mid-apply then retains just the failed/unwritten
/// remainder (applies are never transactions). Cancellation during
/// apply commits already-written files through `finish_resolve` and
/// keeps the unwritten remainder staged; the store generation captured
/// at start guards the finish so a batch staged/cleared meanwhile is
/// never clobbered or resurrected. Called directly by the write tool
/// for `xd://resolve`.
pub(crate) async fn execute_ast_edit_resolve(
	ctx: &ToolContext<'_>,
	reason: &str,
) -> Result<ToolExecution> {
	let reason = reason.trim();
	let (staged, started_generation) = ctx.staging_store.newest_with_generation();
	let Some(staged) = staged else {
		tracing::debug!(ev = "staging.resolve_empty");
		return Ok(ToolExecution {
			ok:                  false,
			content:             Some("No staged ast_edit preview to apply.".to_string()),
			error:               Some(ApiError::invalid_request("no staged ast_edit preview")),
			truncated:           false,
			external_content:    false,
			edit_context_before: None,
			edit_context_after:  None,
			details:             Some(to_value(&staged_details(
				"apply",
				&[],
				&[],
				false,
				false,
				None,
				reason,
				started_generation,
			))),
			duration_ms:         None,
			usage:               None,
		});
	};
	// D7 pre-check: read and hash ALL batch files before the first
	// write; collect every non-fresh file so the failure names them
	// all, and write nothing if the list is non-empty.
	let mut stale_failed: Vec<String> = Vec::new();
	for file in &staged.files {
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		match classify_resolve_read(
			ctx.workspace
				.read_whole_cancelled(&file.path, ctx.cancel.clone())
				.await,
			file.before_hash(),
		) {
			ResolveRead::Fresh => {},
			ResolveRead::Stale => {
				stale_failed.push(format!("{}: changed since preview (stale)", file.path));
			},
			ResolveRead::TooLarge(limit) => {
				stale_failed.push(format!(
					"{}: too large to verify against preview (>{limit} bytes)",
					file.path
				));
			},
			ResolveRead::Failed(error) => {
				if error.code == ErrorCode::Cancelled || is_cancelled(&ctx.cancel) {
					return Err(if is_cancelled(&ctx.cancel) {
						ApiError::cancelled()
					} else {
						error
					});
				}
				stale_failed.push(format!("{}: unreadable since preview ({error})", file.path));
			},
		}
	}
	if !stale_failed.is_empty() {
		tracing::warn!(
			ev = "staging.stale_reject",
			label = %staged.label,
			files = stale_failed.len(),
			generation = started_generation,
		);
		let joined = stale_failed.join("; ");
		let content = format!(
			"Staged batch is stale \u{2014} no files were written: {joined}. The staged batch \
			 remains pending; retry with xd://resolve or discard with xd://reject."
		);
		return Ok(ToolExecution {
			ok:                  false,
			content:             Some(content),
			error:               Some(ApiError::conflict(format!(
				"staged ast_edit batch is stale: {joined}"
			))),
			truncated:           false,
			external_content:    false,
			edit_context_before: None,
			edit_context_after:  None,
			details:             Some(to_value(&staged_details(
				"apply",
				&[],
				&stale_failed,
				true,
				false,
				Some(&staged.label),
				reason,
				started_generation,
			))),
			duration_ms:         None,
			usage:               None,
		});
	}
	// All fresh: write the batch. A write failure retains the failed
	// file plus every not-yet-attempted file (applied files are done).
	let mut applied: Vec<String> = Vec::new();
	let mut diff_parts: Vec<String> = Vec::new();
	let mut failed: Vec<String> = Vec::new();
	let mut failed_files: Vec<ByteEdit> = Vec::new();
	for (index, file) in staged.files.iter().enumerate() {
		if is_cancelled(&ctx.cancel) {
			// Cancellation mid-apply: commit the files already written
			// (pops them from the batch) and keep the current plus
			// unwritten remainder staged, instead of returning with the
			// whole batch still containing applied files.
			ctx.staging_store
				.finish_resolve(started_generation, staged.files[index..].to_vec());
			return Err(ApiError::cancelled());
		}
		match ctx
			.workspace
			.write_text_cancelled(&file.path, &file.after, ctx.cancel.clone())
			.await
		{
			Ok(()) => {
				publish_snapshot(ctx.snapshots.as_ref(), ctx.workspace.root(), &file.path, &file.after);
				applied.push(file.path.clone());
				let (file_diff, _) = numbered_diff(&file.before, &file.after);
				if !file_diff.is_empty() {
					diff_parts.push(format!("{}\n{file_diff}", file.path));
				}
			},
			Err(error) => {
				if error.code == ErrorCode::Cancelled || is_cancelled(&ctx.cancel) {
					ctx.staging_store
						.finish_resolve(started_generation, staged.files[index..].to_vec());
					return Err(if is_cancelled(&ctx.cancel) {
						ApiError::cancelled()
					} else {
						error
					});
				}
				failed.push(format!("{}: {error}", file.path));
				failed_files.push(file.clone());
				failed_files.extend(staged.files[index + 1..].iter().cloned());
				break;
			},
		}
	}
	let finish_applied = ctx
		.staging_store
		.finish_resolve(started_generation, failed_files.clone());
	let retained = !failed_files.is_empty() && finish_applied;
	let mut content = format!(
		"Applied: {} ({} file{}). Reason: {reason}",
		staged.label,
		applied.len(),
		if applied.len() == 1 { "" } else { "s" }
	);
	if !failed.is_empty() {
		content.push_str(&format!(
			"\nPartial apply \u{2014} {} file(s) failed to write: {}. {}",
			failed.len(),
			failed.join("; "),
			if retained {
				"The failed files remain staged; retry with xd://resolve or discard with xd://reject."
			} else {
				"The staged batch changed during apply, so the failed files were not re-staged."
			}
		));
	}
	let ok = failed.is_empty();
	let mut details = staged_details(
		"apply",
		&applied,
		&failed,
		retained,
		false,
		Some(&staged.label),
		reason,
		started_generation,
	);
	if !diff_parts.is_empty() {
		details.diff = Some(diff_parts.join("\n\n"));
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
		external_content: false,
		edit_context_before: None,
		edit_context_after: None,
		details: Some(to_value(&details)),
		duration_ms: None,
		usage: None,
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
			return Err(ApiError::invalid_request(format!(
				"`paths[{index}]` must be a non-empty path"
			)));
		}
		paths.push(path.to_string());
	}
	Ok(paths)
}

#[cfg(test)]
mod tests {
	use std::{
		collections::HashMap,
		sync::{Arc, Mutex},
	};

	use super::{
		ByteEdit, ResolveRead, StagingStore, classify_resolve_read, execute_ast_edit_reject,
		execute_ast_edit_resolve,
	};
	use crate::{
		domain::{ApiError, ErrorCode, Result},
		ports::{
			AstGrepOutput, BoundedFile, CancelSignal, FileSearch, GlobOutput, GrepOutput, GrepRequest,
			ToolContext, ToolLimits, WHOLE_FILE_READ_LIMIT, Workspace, slice_read_text,
			stable_text_hash,
		},
	};

	fn byte_edit(path: &str) -> ByteEdit {
		ByteEdit {
			path:         path.to_string(),
			base_hash:    stable_text_hash("foo"),
			before:       "foo".to_string(),
			after:        "bar".to_string(),
			replacements: 1,
		}
	}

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

	#[test]
	fn staging_store_caps_at_four_dropping_oldest() {
		let store = StagingStore::new();
		for index in 1..=5u64 {
			let generation = store.stage(format!("b{index}"), vec![byte_edit("a.txt")]);
			assert_eq!(generation, index, "stage stamps monotonic generation");
			assert_eq!(store.generation(), index);
		}
		assert_eq!(store.len(), 4, "cap 4 retains only the newest four");
		let labels: Vec<String> = store
			.snapshot()
			.iter()
			.map(|batch| batch.label.clone())
			.collect();
		assert_eq!(labels, ["b2", "b3", "b4", "b5"], "oldest batch evicted first");
		let generations: Vec<u64> = store
			.snapshot()
			.iter()
			.map(|batch| batch.generation)
			.collect();
		assert_eq!(generations, [2, 3, 4, 5]);
		// ByteEdit keeps the preview hash under both names.
		let edit = byte_edit("a.txt");
		assert_eq!(edit.before_hash(), edit.base_hash);
	}

	#[test]
	fn staging_store_generation_bumps_and_finish_resolve_guards_superseded() {
		let store = StagingStore::new();
		assert_eq!(store.generation(), 0);
		store.stage("one".to_string(), vec![byte_edit("a.txt")]);
		assert_eq!(store.generation(), 1);
		// A finish claiming a stale start generation must not mutate.
		assert!(!store.finish_resolve(99, Vec::new()));
		assert_eq!(store.len(), 1, "superseded finish leaves the newer batch alone");
		assert_eq!(store.generation(), 1, "superseded finish does not bump");
		// A matching finish with failures retains only the remainder.
		assert!(store.finish_resolve(1, vec![byte_edit("b.txt")]));
		assert_eq!(store.generation(), 2, "finish bumps generation");
		assert_eq!(store.snapshot()[0].files[0].path, "b.txt");
		// Take (reject) captures the pre-pop generation and bumps.
		let (popped, captured) = store.take_newest();
		assert_eq!(captured, 2);
		assert_eq!(popped.expect("popped").label, "one");
		assert_eq!(store.generation(), 3);
		// Take on empty does not bump; clear always does (rewind guard).
		let (none, captured_empty) = store.take_newest();
		assert!(none.is_none());
		assert_eq!(captured_empty, 3);
		assert_eq!(store.generation(), 3);
		store.clear();
		assert_eq!(store.generation(), 4);
		assert!(store.is_empty());
	}

	#[test]
	fn reject_details_are_symmetric_and_clear_the_batch() {
		let store = StagingStore::new();
		store.stage("AST Edit: 1 replacement".to_string(), vec![byte_edit("a.txt")]);
		let rejected = execute_ast_edit_reject(&store, "not now");
		assert!(rejected.ok);
		assert!(store.is_empty(), "reject discards the staged batch");
		let details = rejected.details.expect("reject details");
		for key in [
			"action",
			"applied",
			"failed",
			"retained",
			"pending",
			"discarded",
			"label",
			"reason",
			"generation",
		] {
			assert!(details.get(key).is_some(), "reject details carry {key}: {details}");
		}
		assert_eq!(details["action"], "discard");
		assert_eq!(details["discarded"], true);
		assert_eq!(details["pending"], false);
		assert_eq!(details["label"], "AST Edit: 1 replacement");
		assert_eq!(details["reason"], "not now");
		// Empty reject: same keys, null label, discarded false.
		let empty = execute_ast_edit_reject(&store, "again");
		assert!(empty.ok, "empty reject succeeds: {empty:?}");
		let details = empty.details.expect("empty reject details");
		assert_eq!(details["discarded"], false);
		assert_eq!(details["label"], serde_json::Value::Null);
		assert_eq!(details["action"], "discard");
	}

	struct MemoryWorkspace {
		files:     Mutex<HashMap<String, String>>,
		cancel_on: Option<String>,
		cancel_tx: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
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

		async fn read_whole(&self, path: &str) -> Result<BoundedFile> {
			let text = self.read_text(path, None, None).await?;
			if text.len() > WHOLE_FILE_READ_LIMIT {
				return Ok(BoundedFile::TooLarge { limit: WHOLE_FILE_READ_LIMIT });
			}
			Ok(BoundedFile::Whole(text))
		}

		async fn write_text(&self, path: &str, content: &str) -> Result<()> {
			self
				.files
				.lock()
				.expect("files lock")
				.insert(path.to_string(), content.to_string());
			if self.cancel_on.as_deref() == Some(path) {
				if let Some(tx) = self.cancel_tx.lock().expect("tx lock").take() {
					let _ = tx.send(true);
				}
			}
			Ok(())
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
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
			_cancel: CancelSignal,
		) -> Result<GlobOutput> {
			Ok(GlobOutput::default())
		}

		async fn grep_text(
			&self,
			_request: &GrepRequest,
			_cancel: CancelSignal,
		) -> Result<GrepOutput> {
			Ok(GrepOutput::default())
		}

		async fn ast_grep_text(
			&self,
			_pattern: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<AstGrepOutput> {
			Ok(AstGrepOutput::default())
		}
	}

	#[tokio::test]
	async fn resolve_cancelled_mid_apply_commits_written_files_and_retains_remainder() {
		let (tx, rx) = tokio::sync::watch::channel(false);
		let workspace = Arc::new(MemoryWorkspace {
			files:     Mutex::new(HashMap::from([
				("a.txt".to_string(), "foo".to_string()),
				("b.txt".to_string(), "foo".to_string()),
			])),
			cancel_on: Some("a.txt".to_string()),
			cancel_tx: Mutex::new(Some(tx)),
		});
		let ctx = ToolContext::new(
			workspace.clone(),
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_000_000),
		);
		let edit = |path: &str| ByteEdit {
			path:         path.to_string(),
			base_hash:    stable_text_hash("foo"),
			before:       "foo".to_string(),
			after:        "bar".to_string(),
			replacements: 1,
		};
		let generation = ctx
			.staging_store
			.stage("batch".to_string(), vec![edit("a.txt"), edit("b.txt")]);
		let error = execute_ast_edit_resolve(&ctx, "go")
			.await
			.expect_err("cancelled mid-apply");
		assert_eq!(error.code, ErrorCode::Cancelled);
		assert_eq!(
			workspace.files.lock().expect("files lock")["a.txt"],
			"bar",
			"already-written file stays applied"
		);
		assert_eq!(
			workspace.files.lock().expect("files lock")["b.txt"],
			"foo",
			"unwritten file untouched"
		);
		let snapshot = ctx.staging_store.snapshot();
		assert_eq!(snapshot.len(), 1, "batch still pending for the unwritten remainder");
		let remaining: Vec<&str> = snapshot[0]
			.files
			.iter()
			.map(|file| file.path.as_str())
			.collect();
		assert_eq!(remaining, vec!["b.txt"]);
		assert!(ctx.staging_store.generation() > generation, "finish_resolve commits the generation");
	}
}
