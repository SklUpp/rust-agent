use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_str},
	diff::numbered_diff,
	domain::{ApiError, ErrorCode, Result},
	ports::{BoundedFile, Tool, ToolContext, ToolExecution, is_cancelled},
};

/// Cap on file sections in one patch: sections execute sequentially
/// and each lands on disk before the next starts, so the count is the
/// unbounded multiplier a single call can request.
const MAX_PATCH_FILES: usize = 100;

const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const END_OF_FILE: &str = "*** End of File";

/// `apply_patch` tool (OMP TS multi-file apply-patch subset): one
/// `*** Begin Patch … *** End Patch` envelope carrying Add / Delete /
/// Update (with optional `*** Move to:`) file sections. Sections run
/// sequentially and stop on the first failure; sections already
/// applied stay applied and are reported as such.
pub struct ApplyPatchTool;

#[derive(Debug, Clone, PartialEq, Eq)]
enum HunkLine {
	Context(String),
	Remove(String),
	Add(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
	lines:       Vec<HunkLine>,
	end_of_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PatchOp {
	Add { path: String, lines: Vec<String> },
	Delete { path: String },
	Update { path: String, move_to: Option<String>, hunks: Vec<Hunk> },
}

impl PatchOp {
	fn path(&self) -> &str {
		match self {
			Self::Add { path, .. } | Self::Delete { path } | Self::Update { path, .. } => path,
		}
	}

	/// Destination path: the move target for a moved update, else the
	/// section path.
	fn dest(&self) -> &str {
		match self {
			Self::Update { path, move_to: Some(dest), .. } => dest,
			other => other.path(),
		}
	}

	fn kind(&self) -> &'static str {
		match self {
			Self::Add { .. } => "add",
			Self::Delete { .. } => "delete",
			Self::Update { move_to: Some(_), .. } => "move",
			Self::Update { .. } => "update",
		}
	}
}

fn invalid(message: impl Into<String>) -> ApiError {
	ApiError::invalid_request(message)
}

/// Bounded one-line snippet for error messages.
fn snippet(text: &str) -> String {
	text.chars().take(80).collect()
}

fn header_path(line: &str, prefix: &str) -> Result<String> {
	let path = line[prefix.len()..].trim();
	if path.is_empty() {
		return Err(invalid(format!("missing path after {prefix}")));
	}
	Ok(path.to_string())
}

fn is_hunk_header(line: &str) -> bool {
	line == "@@" || line.starts_with("@@ ") || line.starts_with("@@\t")
}

/// Parse the envelope. Strict: envelope markers, recognized section
/// headers only, `+`-prefixed Add bodies, and hunk lines prefixed
/// ` ` / `-` / `+` (a bare empty hunk line is an empty context line).
/// `*** End of File` may terminate a hunk and asserts that hunk ends
/// at EOF; a `*** Move to:` is only accepted directly after its
/// `*** Update File:` header.
fn parse_patch(patch: &str) -> Result<Vec<PatchOp>> {
	let all_lines: Vec<&str> = patch.lines().collect();
	let start = all_lines.iter().position(|line| !line.trim().is_empty());
	let end = all_lines.iter().rposition(|line| !line.trim().is_empty());
	let (Some(first), Some(last)) = (start, end) else {
		return Err(invalid("patch is empty"));
	};
	if all_lines[first] != BEGIN {
		return Err(invalid(format!(
			"patch must start with {BEGIN:?}, got: {}",
			snippet(all_lines[first])
		)));
	}
	if all_lines[last] != END {
		return Err(invalid(format!(
			"patch must end with {END:?}, got: {}",
			snippet(all_lines[last])
		)));
	}
	let lines = &all_lines[first + 1..last];
	let mut sections: Vec<PatchOp> = Vec::new();
	let mut index = 0usize;
	while index < lines.len() {
		let line = lines[index];
		if line.trim().is_empty() {
			index += 1;
			continue;
		}
		if let Some(_prefix) = line.strip_prefix("*** Add File:") {
			let path = header_path(line, "*** Add File:")?;
			index += 1;
			let mut body: Vec<String> = Vec::new();
			while index < lines.len() && !lines[index].starts_with("*** ") {
				let body_line = lines[index];
				let Some(content) = body_line.strip_prefix('+') else {
					return Err(invalid(format!(
						"add file {path}: line must start with '+': {}",
						snippet(body_line)
					)));
				};
				body.push(content.to_string());
				index += 1;
			}
			sections.push(PatchOp::Add { path, lines: body });
		} else if line.starts_with("*** Delete File:") {
			let path = header_path(line, "*** Delete File:")?;
			index += 1;
			if index < lines.len()
				&& !lines[index].starts_with("*** ")
				&& !lines[index].trim().is_empty()
			{
				return Err(invalid(format!(
					"delete file {path}: unexpected content line: {}",
					snippet(lines[index])
				)));
			}
			sections.push(PatchOp::Delete { path });
		} else if line.starts_with("*** Update File:") {
			let path = header_path(line, "*** Update File:")?;
			index += 1;
			let mut move_to: Option<String> = None;
			if index < lines.len() && lines[index].starts_with("*** Move to:") {
				move_to = Some(header_path(lines[index], "*** Move to:")?);
				index += 1;
			}
			let mut hunks: Vec<Hunk> = Vec::new();
			while index < lines.len() && is_hunk_header(lines[index]) {
				index += 1;
				let mut hunk_lines: Vec<HunkLine> = Vec::new();
				let mut end_of_file = false;
				while index < lines.len() {
					let hunk_line = lines[index];
					if hunk_line == END_OF_FILE {
						end_of_file = true;
						index += 1;
						break;
					}
					if hunk_line.starts_with("*** ") || is_hunk_header(hunk_line) {
						break;
					}
					let parsed = match hunk_line.chars().next() {
						Some(' ') => HunkLine::Context(hunk_line[1..].to_string()),
						Some('-') => HunkLine::Remove(hunk_line[1..].to_string()),
						Some('+') => HunkLine::Add(hunk_line[1..].to_string()),
						None => HunkLine::Context(String::new()),
						Some(other) => {
							return Err(invalid(format!(
								"update file {path}: hunk line must start with ' ', '-' or '+', got \
								 '{other}': {}",
								snippet(hunk_line)
							)));
						},
					};
					hunk_lines.push(parsed);
					index += 1;
				}
				if hunk_lines.is_empty() && !end_of_file {
					return Err(invalid(format!("update file {path}: empty hunk")));
				}
				hunks.push(Hunk { lines: hunk_lines, end_of_file });
			}
			if hunks.is_empty() && move_to.is_none() {
				return Err(invalid(format!("update file {path}: no hunks")));
			}
			sections.push(PatchOp::Update { path, move_to, hunks });
		} else if line.starts_with("*** ") {
			return Err(invalid(format!("unrecognized patch header: {}", snippet(line))));
		} else {
			return Err(invalid(format!(
				"expected a *** Add/Delete/Update File: header, got: {}",
				snippet(line)
			)));
		}
		if sections.len() > MAX_PATCH_FILES {
			return Err(invalid(format!("patch has more than {MAX_PATCH_FILES} file sections")));
		}
	}
	if sections.is_empty() {
		return Err(invalid("patch contains no file sections"));
	}
	Ok(sections)
}

/// First index at/after `cursor` where `needle` matches `lines`
/// contiguously. An empty needle (pure-insertion hunk) matches at the
/// cursor. A cursor past the last legal start never matches (later
/// hunks must not match before the previous hunk's end).
fn find_sequence(lines: &[String], needle: &[&str], cursor: usize) -> Option<usize> {
	if needle.is_empty() {
		return (cursor <= lines.len()).then_some(cursor);
	}
	if needle.len() > lines.len() {
		return None;
	}
	let max_start = lines.len() - needle.len();
	if cursor > max_start {
		return None;
	}
	(cursor..=max_start).find(|&at| {
		lines[at..at + needle.len()]
			.iter()
			.map(String::as_str)
			.eq(needle.iter().copied())
	})
}

/// Apply exact hunks (no fuzzy matching): each hunk's context/remove
/// sequence must match contiguously at/after the previous hunk's end.
/// The file's trailing-newline shape is preserved. Matching happens
/// in LF-normalized space (BOM stripped, CRLF → LF, mirroring the
/// host's `edit_text`); the file's BOM and dominant ending are
/// restored on output, so inserted lines take the file's EOL and no
/// mixed endings are produced.
fn apply_hunks(text: &str, hunks: &[Hunk], path: &str) -> Result<String> {
	let (bom, body) = match text.strip_prefix('\u{feff}') {
		Some(rest) => (true, rest),
		None => (false, text),
	};
	let crlf = body.contains("\r\n");
	let lf_body = body.replace("\r\n", "\n");
	let had_trailing_newline = lf_body.ends_with('\n');
	let mut lines: Vec<String> = if lf_body.is_empty() {
		Vec::new()
	} else {
		lf_body.split('\n').map(str::to_string).collect()
	};
	if had_trailing_newline {
		lines.pop();
	}
	let mut cursor = 0usize;
	for (hunk_index, hunk) in hunks.iter().enumerate() {
		let old_sequence: Vec<&str> = hunk
			.lines
			.iter()
			.filter_map(|line| match line {
				HunkLine::Context(text) | HunkLine::Remove(text) => Some(text.as_str()),
				HunkLine::Add(_) => None,
			})
			.collect();
		let new_sequence: Vec<String> = hunk
			.lines
			.iter()
			.filter_map(|line| match line {
				HunkLine::Context(text) => Some(text.clone()),
				HunkLine::Add(text) => Some(text.clone()),
				HunkLine::Remove(_) => None,
			})
			.collect();
		let Some(start) = find_sequence(&lines, &old_sequence, cursor) else {
			let expected = old_sequence.first().copied().unwrap_or_default();
			return Err(ApiError::conflict(format!(
				"{path}: hunk {} does not match (expected near: {})",
				hunk_index + 1,
				snippet(expected)
			)));
		};
		if hunk.end_of_file && start + old_sequence.len() != lines.len() {
			return Err(ApiError::conflict(format!(
				"{path}: hunk {} is marked {END_OF_FILE} but does not end at end of file",
				hunk_index + 1
			)));
		}
		let new_len = new_sequence.len();
		lines.splice(start..start + old_sequence.len(), new_sequence);
		cursor = start + new_len;
	}
	let mut out = lines.join("\n");
	if had_trailing_newline && !out.is_empty() {
		out.push('\n');
	}
	let restored = if crlf { out.replace('\n', "\r\n") } else { out };
	Ok(if bom {
		format!("\u{feff}{restored}")
	} else {
		restored
	})
}

/// Existence check via a bounded whole read: present (whole or
/// too-large) is `true`, workspace not-found is `false`, other
/// errors propagate.
async fn file_exists(ctx: &ToolContext<'_>, path: &str) -> Result<bool> {
	match ctx
		.workspace
		.read_whole_cancelled(path, ctx.cancel.clone())
		.await
	{
		Ok(BoundedFile::Whole(_)) | Ok(BoundedFile::TooLarge { .. }) => Ok(true),
		Err(error) if error.code == ErrorCode::NotFound => Ok(false),
		Err(error) => Err(error),
	}
}

/// Apply one section, returning `(before, after)` text for the diff.
/// Confinement is the workspace's (every operation goes through its
/// read/write/remove methods).
async fn apply_op(ctx: &ToolContext<'_>, op: &PatchOp) -> Result<(String, String)> {
	match op {
		PatchOp::Add { path, lines } => {
			if file_exists(ctx, path).await? {
				return Err(ApiError::conflict(format!("add file {path}: file already exists")));
			}
			let mut content = String::new();
			for line in lines {
				content.push_str(line);
				content.push('\n');
			}
			ctx.workspace
				.write_text_cancelled(path, &content, ctx.cancel.clone())
				.await?;
			Ok((String::new(), content))
		},
		PatchOp::Delete { path } => {
			// Deleting needs no whole content: a too-large file
			// diffs against empty `before` and is still removed.
			let before = match ctx
				.workspace
				.read_whole_cancelled(path, ctx.cancel.clone())
				.await
			{
				Ok(BoundedFile::Whole(text)) => text,
				Ok(BoundedFile::TooLarge { .. }) => String::new(),
				Err(error) => return Err(error),
			};
			ctx.workspace
				.remove_file_cancelled(path, ctx.cancel.clone())
				.await?;
			Ok((before, String::new()))
		},
		PatchOp::Update { path, move_to, hunks } => {
			let before = match ctx
				.workspace
				.read_whole_cancelled(path, ctx.cancel.clone())
				.await
			{
				Ok(BoundedFile::Whole(text)) => text,
				// Refuse before any write: a truncated read is not
				// the whole file, and rewriting it (in place or at a
				// move destination) would destroy the unread tail.
				Ok(BoundedFile::TooLarge { limit }) => {
					return Err(ApiError::invalid_request(format!(
						"{path}: file is too large to patch ({limit}-byte read cap); refusing to \
						 rewrite a truncated read"
					)));
				},
				Err(error) => return Err(error),
			};
			let after = apply_hunks(&before, hunks, path)?;
			match move_to {
				Some(dest) if dest != path => {
					if file_exists(ctx, dest).await? {
						return Err(ApiError::conflict(format!(
							"move destination already exists: {dest}"
						)));
					}
					ctx.workspace
						.write_text_cancelled(dest, &after, ctx.cancel.clone())
						.await?;
					ctx.workspace
						.remove_file_cancelled(path, ctx.cancel.clone())
						.await?;
				},
				_ => {
					if after != before || move_to.is_some() {
						ctx.workspace
							.write_text_cancelled(path, &after, ctx.cancel.clone())
							.await?;
					}
				},
			}
			Ok((before, after))
		},
	}
}

fn per_file_result(
	path: &str,
	kind: &str,
	before: &str,
	after: &str,
	error_text: Option<String>,
) -> Value {
	let (diff, first_changed_line) = numbered_diff(before, after);
	let mut result = json!({
		"path": path,
		"diff": diff,
		"op": kind,
		"isError": error_text.is_some(),
		"errorText": error_text,
	});
	if let Some(first_changed_line) = first_changed_line {
		result["firstChangedLine"] = json!(first_changed_line);
	}
	result
}

impl Tool for ApplyPatchTool {
	fn name(&self) -> &str {
		"apply_patch"
	}

	fn description(&self) -> &str {
		"Apply a multi-file patch envelope with Add, Update, Delete and Move file sections."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"patch": {"type": "string"}
			},
			"required": ["patch"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		let files = args
			.get("patch")
			.and_then(Value::as_str)
			.map(|patch| {
				patch
					.lines()
					.filter(|line| {
						line.starts_with("*** Add File:")
							|| line.starts_with("*** Delete File:")
							|| line.starts_with("*** Update File:")
					})
					.count()
			})
			.unwrap_or(0);
		if files > 0 {
			format!("apply_patch [{files} file(s)]")
		} else {
			"apply_patch".to_string()
		}
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["patch"])?;
		let patch = required_str(args, "patch")?;
		if patch.len() > max_text_bytes {
			return Err(invalid("patch exceeds maximum size"));
		}
		let _ = parse_patch(patch)?;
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
			let patch = required_str(&args, "patch")?.to_string();
			if patch.len() > ctx.limits.max_text_bytes {
				return Err(invalid("patch exceeds maximum size"));
			}
			let sections = parse_patch(&patch)?;
			let total = sections.len();
			let mut per_file: Vec<Value> = Vec::new();
			let mut applied: Vec<String> = Vec::new();
			let mut failed: Vec<String> = Vec::new();
			let mut content_sections: Vec<String> = Vec::new();
			let mut failure: Option<(usize, ApiError)> = None;
			for (index, op) in sections.iter().enumerate() {
				let dest = op.dest().to_string();
				if index > 0 && is_cancelled(&ctx.cancel) {
					let error = ApiError::cancelled();
					per_file.push(per_file_result(
						&dest,
						op.kind(),
						"",
						"",
						Some(error.message.clone()),
					));
					failed.push(dest);
					failure = Some((index, error));
					break;
				}
				match apply_op(ctx, op).await {
					Ok((before, after)) => {
						per_file.push(per_file_result(&dest, op.kind(), &before, &after, None));
						content_sections.push(format!("{} {dest}: ok", op.kind()));
						applied.push(dest);
					},
					Err(error) => {
						per_file.push(per_file_result(
							&dest,
							op.kind(),
							"",
							"",
							Some(error.message.clone()),
						));
						failed.push(dest);
						failure = Some((index, error));
						break;
					},
				}
			}
			let mut aggregate_parts: Vec<String> = Vec::new();
			for result in &per_file {
				if result["isError"] != json!(false) {
					continue;
				}
				let (Some(diff), Some(path)) = (result["diff"].as_str(), result["path"].as_str())
				else {
					continue;
				};
				if !diff.is_empty() {
					aggregate_parts.push(format!("{path}\n{diff}"));
				}
			}
			let aggregate_diff = aggregate_parts.join("\n\n");
			let details = json!({
				"path": sections.first().map_or("", PatchOp::dest),
				"diff": aggregate_diff,
				"files": sections.iter().map(PatchOp::dest).collect::<Vec<_>>(),
				"perFileResults": per_file,
				"applied": applied.clone(),
				"failed": failed,
			});
			match failure {
				None => Ok(ToolExecution::success(content_sections.join("\n\n"), false)
					.with_details(Some(details))),
				Some((index, error)) => {
					let dest = sections[index].dest();
					let message = format!(
						"Error applying patch to {dest} (file {} of {total}): {}",
						index + 1,
						error.message
					);
					let applied_line = if applied.is_empty() {
						"No files applied.".to_string()
					} else {
						format!("Files 1-{} already applied.", applied.len())
					};
					content_sections.push(format!(
						"{message}\n{applied_line} Files {}-{total} NOT applied; re-read the affected \
						 files before retrying.",
						index + 1
					));
					let mut execution =
						ToolExecution::failed(ApiError::new(error.code.clone(), message));
					execution.content = Some(content_sections.join("\n\n"));
					execution.details = Some(details);
					Ok(execution)
				},
			}
		})
	}
}

#[cfg(test)]
mod tests {
	use std::{collections::HashMap, sync::Arc};

	use serde_json::json;

	use super::*;
	use crate::ports::{
		AstGrepOutput, BoundedFile, FileSearch, GlobOutput, GrepOutput, GrepRequest, ToolLimits,
		WHOLE_FILE_READ_LIMIT, Workspace, slice_read_text,
	};

	struct MemoryWorkspace {
		files:           std::sync::Mutex<HashMap<String, String>>,
		// When set, `read_whole` reports `TooLarge` for every path
		// (the >cap host shape) without any marker string in the data.
		whole_too_large: bool,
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
			if self.whole_too_large {
				return Ok(BoundedFile::TooLarge { limit: WHOLE_FILE_READ_LIMIT });
			}
			Ok(BoundedFile::Whole(self.read_text(path, None, None).await?))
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
			Err(ApiError::internal("unused"))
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
		let workspace = Arc::new(MemoryWorkspace {
			files: std::sync::Mutex::new(
				files
					.iter()
					.map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
					.collect(),
			),
			whole_too_large,
		});
		let ctx = ToolContext::new(
			workspace.clone(),
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_000_000),
		);
		(ctx, workspace)
	}

	fn file_text(workspace: &MemoryWorkspace, path: &str) -> Option<String> {
		workspace
			.files
			.lock()
			.expect("files lock")
			.get(path)
			.cloned()
	}

	async fn run(ctx: &ToolContext<'_>, patch: &str) -> ToolExecution {
		ApplyPatchTool
			.execute(ctx, json!({"patch": patch}))
			.await
			.expect("patch executes")
	}

	#[tokio::test]
	async fn add_update_delete_move_across_files_succeed() {
		let (ctx, workspace) = test_ctx(&[
			("src/old.rs", "fn main() {}\n"),
			("src/gone.txt", "bye\n"),
			("src/edit.rs", "let a = 1;\nlet b = 2;\n"),
		]);
		let patch = concat!(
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
		let result = run(&ctx, patch).await;
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "src/new.txt").as_deref(), Some("hello\nworld\n"));
		assert_eq!(file_text(&workspace, "src/edit.rs").as_deref(), Some("let a = 1;\nlet b = 3;\n"));
		assert_eq!(file_text(&workspace, "src/gone.txt"), None);
		assert_eq!(file_text(&workspace, "src/old.rs"), None);
		assert_eq!(
			file_text(&workspace, "src/main.rs").as_deref(),
			Some("fn main() { println!(\"hi\"); }\n")
		);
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
	async fn middle_failure_stops_remaining_sections() {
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
		assert!(content.contains("add first.txt: ok"), "content: {content}");
		assert!(content.contains("Files 1-1 already applied."), "content: {content}");
		assert!(content.contains("Files 2-3 NOT applied"), "content: {content}");
		// First section persisted; the delete after the failure never ran.
		assert_eq!(file_text(&workspace, "first.txt").as_deref(), Some("first\n"));
		assert_eq!(file_text(&workspace, "keep.txt").as_deref(), Some("original\n"));
		let details = result.details.expect("details");
		let per_file = details["perFileResults"]
			.as_array()
			.expect("perFileResults");
		assert_eq!(per_file.len(), 2);
		assert_eq!(per_file[1]["isError"], json!(true));
		assert!(
			per_file[1]["errorText"]
				.as_str()
				.expect("errorText")
				.contains("does not match")
		);
		assert_eq!(per_file[1]["op"], "update");
		assert_eq!(details["failed"].as_array().expect("failed"), &vec![json!("keep.txt")]);
		assert_eq!(details["applied"].as_array().expect("applied"), &vec![json!("first.txt")]);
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
		}
	}

	#[test]
	fn strict_schema_and_size_validation() {
		let tool = ApplyPatchTool;
		// Unknown key, naming it and the accepted key.
		let valid_patch = "*** Begin Patch\n*** Add File: a.txt\n+x\n*** End Patch";
		let error = tool
			.validate(&json!({"patch": valid_patch, "bogus": 1}), 1_000_000)
			.expect_err("unknown key");
		assert!(error.message.contains("bogus"), "{}", error.message);
		assert!(error.message.contains("patch"), "{}", error.message);
		// Missing patch.
		assert!(tool.validate(&json!({}), 1_000_000).is_err());
		// Non-string patch.
		assert!(tool.validate(&json!({"patch": 1}), 1_000_000).is_err());
		// Oversize patch.
		let valid = "*** Begin Patch\n*** Add File: a.txt\n+x\n*** End Patch";
		assert!(tool.validate(&json!({"patch": valid}), 10).is_err());
		// Minimal valid patch passes.
		assert!(tool.validate(&json!({"patch": valid}), 1_000_000).is_ok());
		assert_eq!(tool.schema()["additionalProperties"], json!(false));
	}

	#[test]
	fn end_of_file_hunk_assertion_and_sequential_hunks() {
		let text = "a\nb\nc\n";
		let hunks = vec![
			Hunk {
				lines:       vec![
					HunkLine::Context("a".to_string()),
					HunkLine::Remove("b".to_string()),
					HunkLine::Add("B".to_string()),
				],
				end_of_file: false,
			},
			Hunk {
				lines:       vec![HunkLine::Remove("c".to_string()), HunkLine::Add("C".to_string())],
				end_of_file: true,
			},
		];
		assert_eq!(apply_hunks(text, &hunks, "f.txt").expect("applies"), "a\nB\nC\n");
		// Same hunks but the EOF-marked hunk targets the middle line.
		let bad = vec![Hunk {
			lines:       vec![HunkLine::Remove("b".to_string()), HunkLine::Add("B".to_string())],
			end_of_file: true,
		}];
		let error = apply_hunks(text, &bad, "f.txt").expect_err("eof assertion");
		assert!(error.message.contains(END_OF_FILE), "{}", error.message);
	}

	#[test]
	fn cursor_never_matches_before_cursor() {
		let lines: Vec<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
		// Cursor past the last legal start: no clamped match at "b".
		assert_eq!(find_sequence(&lines, &["b"], 2), None);
		assert_eq!(find_sequence(&lines, &["b"], 1), Some(1));
		assert_eq!(find_sequence(&lines, &["a"], 1), None);
		// Pure insertion past EOF also refuses.
		assert_eq!(find_sequence(&lines, &[], 3), None);
		assert_eq!(find_sequence(&lines, &[], 2), Some(2));
		// Integration: a second hunk cannot re-match consumed text.
		let hunks = vec![
			Hunk {
				lines:       vec![HunkLine::Remove("a".to_string()), HunkLine::Add("A".to_string())],
				end_of_file: false,
			},
			Hunk {
				lines:       vec![
					HunkLine::Remove("a".to_string()),
					HunkLine::Add("again".to_string()),
				],
				end_of_file: false,
			},
		];
		let error = apply_hunks("a\nb\n", &hunks, "f.txt").expect_err("no backward match");
		assert!(error.message.contains("does not match"), "{}", error.message);
	}

	#[test]
	fn crlf_and_bom_restored_and_insertions_use_file_eol() {
		let replace_two = vec![Hunk {
			lines:       vec![
				HunkLine::Context("one".to_string()),
				HunkLine::Remove("two".to_string()),
				HunkLine::Add("TWO".to_string()),
			],
			end_of_file: false,
		}];
		// CRLF file: output stays CRLF, no bare LF introduced.
		let crlf_out = apply_hunks("one\r\ntwo\r\n", &replace_two, "f.txt").expect("applies");
		assert_eq!(crlf_out, "one\r\nTWO\r\n");
		assert!(!crlf_out.replace("\r\n", "").contains('\n'), "mixed endings: {crlf_out:?}");
		// BOM + CRLF: BOM survives the round-trip.
		let bom_out = apply_hunks("\u{feff}one\r\ntwo\r\n", &replace_two, "f.txt").expect("applies");
		assert_eq!(bom_out, "\u{feff}one\r\nTWO\r\n");
		// BOM + LF: only the BOM is restored, endings stay LF.
		let lf_out = apply_hunks("\u{feff}one\ntwo\n", &replace_two, "f.txt").expect("applies");
		assert_eq!(lf_out, "\u{feff}one\nTWO\n");
		// Pure-insertion hunk into a CRLF+BOM file takes CRLF endings.
		let insert = vec![Hunk {
			lines:       vec![HunkLine::Add("inserted".to_string())],
			end_of_file: false,
		}];
		let inserted = apply_hunks("\u{feff}a\r\n", &insert, "f.txt").expect("applies");
		assert_eq!(inserted, "\u{feff}inserted\r\na\r\n");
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
		// The test workspace's `read_whole` reports `TooLarge` (no
		// marker string): an update must refuse before any write.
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
		// Nothing was rewritten.
		assert_eq!(file_text(&workspace, "big.txt").as_deref(), Some("x\n"));
		// A delete needs no whole content: it still removes the file.
		let deleted = run(&ctx, "*** Begin Patch\n*** Delete File: big.txt\n*** End Patch").await;
		assert!(deleted.ok, "error: {:?}", deleted.error);
		assert_eq!(file_text(&workspace, "big.txt"), None);
	}
}
