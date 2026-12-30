use std::{future::Future, path::Component, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_bool, optional_str, optional_usize, required_nonempty_str},
	domain::{ApiError, Result},
	ports::{
		GitCommit, GitDiffRequest, GitLogRequest, HeadState, RepoInfo, Tool, ToolConcurrency,
		ToolContext, ToolExecution, is_cancelled,
	},
};

const GIT_OPERATIONS: [&str; 6] = ["info", "status", "diff", "log", "show", "files"];
const GIT_ARG_KEYS: [&str; 9] =
	["op", "rev", "path", "base", "head", "staged", "paths", "context", "limit"];
const DEFAULT_LOG_LIMIT: usize = 20;
const MAX_LOG_LIMIT: usize = 100;
const MAX_DIFF_CONTEXT: usize = 20;

enum GitRequest {
	Info,
	Status,
	Files,
	Diff {
		base:    Option<String>,
		head:    Option<String>,
		staged:  bool,
		paths:   Vec<String>,
		context: Option<u32>,
	},
	Log {
		limit: usize,
		path:  Option<String>,
	},
	Show {
		rev:  String,
		path: String,
	},
}

fn parse_request(args: &Value) -> Result<GitRequest> {
	// Top-level closure first so an unknown key names every schema property;
	// per-op keys are narrowed below.
	ensure_only_keys(args, &GIT_ARG_KEYS)?;
	let op = required_nonempty_str(args, "op")?;
	match op {
		"info" => {
			ensure_only_keys(args, &["op"])?;
			Ok(GitRequest::Info)
		},
		"status" => {
			ensure_only_keys(args, &["op"])?;
			Ok(GitRequest::Status)
		},
		"files" => {
			ensure_only_keys(args, &["op"])?;
			Ok(GitRequest::Files)
		},
		"diff" => parse_diff(args),
		"log" => parse_log(args),
		"show" => parse_show(args),
		other => Err(ApiError::invalid_request(format!(
			"unsupported git op: {other} (expected one of: {})",
			GIT_OPERATIONS.join(", ")
		))),
	}
}

fn parse_diff(args: &Value) -> Result<GitRequest> {
	ensure_only_keys(args, &["op", "base", "head", "staged", "paths", "context"])?;
	let base = optional_rev(args, "base")?;
	let head = optional_rev(args, "head")?;
	if head.is_some() && base.is_none() {
		return Err(ApiError::invalid_request("git diff head requires base"));
	}
	let staged = optional_bool(args, "staged")?.unwrap_or(false);
	if staged && (base.is_some() || head.is_some()) {
		return Err(ApiError::invalid_request(
			"git diff staged cannot be combined with base or head",
		));
	}
	let paths = optional_paths(args, "paths")?;
	let context = optional_usize(args, "context")?.map(|value| value.min(MAX_DIFF_CONTEXT) as u32);
	Ok(GitRequest::Diff { base, head, staged, paths, context })
}

fn parse_log(args: &Value) -> Result<GitRequest> {
	ensure_only_keys(args, &["op", "limit", "path"])?;
	let limit = optional_usize(args, "limit")?
		.unwrap_or(DEFAULT_LOG_LIMIT)
		.clamp(1, MAX_LOG_LIMIT);
	let path = optional_path(args, "path")?;
	Ok(GitRequest::Log { limit, path })
}

fn parse_show(args: &Value) -> Result<GitRequest> {
	ensure_only_keys(args, &["op", "rev", "path"])?;
	let rev = match optional_str(args, "rev")? {
		Some(rev) => {
			validate_rev(rev)?;
			rev.to_owned()
		},
		None => "HEAD".to_string(),
	};
	let path = required_nonempty_str(args, "path")?;
	validate_repo_path(path)?;
	Ok(GitRequest::Show { rev, path: path.to_owned() })
}

fn optional_rev(args: &Value, key: &str) -> Result<Option<String>> {
	let Some(value) = optional_str(args, key)? else {
		return Ok(None);
	};
	validate_rev(value)?;
	Ok(Some(value.to_owned()))
}

fn optional_path(args: &Value, key: &str) -> Result<Option<String>> {
	let Some(value) = optional_str(args, key)? else {
		return Ok(None);
	};
	validate_repo_path(value)?;
	Ok(Some(value.to_owned()))
}

fn optional_paths(args: &Value, key: &str) -> Result<Vec<String>> {
	match args.get(key) {
		None | Some(Value::Null) => Ok(Vec::new()),
		Some(Value::Array(items)) => items
			.iter()
			.map(|item| {
				let path = item.as_str().ok_or_else(|| {
					ApiError::invalid_request(format!("{key} must be an array of strings"))
				})?;
				validate_repo_path(path)?;
				Ok(path.to_owned())
			})
			.collect(),
		Some(_) => Err(ApiError::invalid_request(format!("{key} must be an array of strings"))),
	}
}

fn validate_rev(rev: &str) -> Result<()> {
	let invalid = rev.is_empty()
		|| rev.starts_with('-')
		|| rev.contains('\0')
		|| rev.contains(':')
		|| rev.contains("..")
		|| rev.chars().any(char::is_whitespace);
	if invalid {
		return Err(ApiError::invalid_request("invalid git revision"));
	}
	Ok(())
}

fn validate_repo_path(path: &str) -> Result<()> {
	let parsed = std::path::Path::new(path);
	let invalid = path.is_empty()
		|| path.contains('\0')
		|| path.starts_with('-')
		|| parsed.is_absolute()
		|| !parsed
			.components()
			.all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
	if invalid {
		return Err(ApiError::invalid_request("git path must be repository-relative"));
	}
	Ok(())
}

/// `git` tool: read-only repository inspection over the [`GitPort`] seam.
/// Checkpoint creation/restore stay engine-internal and are never exposed.
///
/// [`GitPort`]: crate::ports::GitPort
pub struct GitTool;

impl Tool for GitTool {
	fn name(&self) -> &str {
		"git"
	}

	fn description(&self) -> &str {
		"Read-only git inspection; never mutates the repository."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"op": {
					"type": "string",
					"enum": GIT_OPERATIONS,
					"description": "op"
				},
				"rev": {"type": "string", "description": "show: rev (default HEAD)"},
				"path": {"type": "string", "description": "show: path (required); log: path filter"},
				"base": {"type": "string", "description": "diff: base rev (optional head)"},
				"head": {"type": "string", "description": "diff: head rev (needs base)"},
				"staged": {"type": "boolean", "description": "diff: index vs HEAD"},
				"paths": {
					"type": "array",
					"items": {"type": "string"},
					"description": "diff: repo paths"
				},
				"context": {"type": "integer", "minimum": 0, "description": "diff: context lines (max 20)"},
				"limit": {"type": "integer", "minimum": 1, "description": "log: max commits (default 20, max 100)"}
			},
			"required": ["op"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn summarize(&self, args: &Value) -> String {
		format!("git {}", args.get("op").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		let _ = parse_request(args)?;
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
			let request = parse_request(&args)?;
			let max = ctx.limits.max_output_bytes;
			match request {
				GitRequest::Info => execute_info(ctx).await,
				GitRequest::Status => execute_status(ctx, max).await,
				GitRequest::Files => execute_files(ctx, max).await,
				GitRequest::Diff { base, head, staged, paths, context } => {
					execute_diff(ctx, base, head, staged, paths, context, max).await
				},
				GitRequest::Log { limit, path } => execute_log(ctx, limit, path, max).await,
				GitRequest::Show { rev, path } => execute_show(ctx, &rev, &path, max).await,
			}
		})
	}
}

async fn execute_info(ctx: &ToolContext<'_>) -> Result<ToolExecution> {
	let Some(info) = ctx.git.repo_info().await? else {
		let details = json!({"op": "info", "inRepo": false});
		return Ok(ToolExecution::success("not a git repository".to_string(), false)
			.with_details(Some(details)));
	};
	let (content, details) = format_info(&info);
	Ok(ToolExecution::success(content, false).with_details(Some(details)))
}

/// Render repository info without any host path fields (`RepoInfo` carries
/// absolute checkout paths; only branch/HEAD state/storage are model-visible).
fn format_info(info: &RepoInfo) -> (String, Value) {
	let (head_line, details) = match &info.head_state {
		HeadState::Ref { ref_name, branch, commit } => {
			let name = branch.as_deref().unwrap_or(ref_name.as_str());
			let head_line = match commit.as_deref() {
				Some(commit) => format!("branch: {name}\nhead: {commit}"),
				None => format!("branch: {name}\nhead: (unborn)"),
			};
			let details = json!({
				"op": "info",
				"inRepo": true,
				"headKind": "ref",
				"refName": ref_name,
				"branch": branch.as_deref(),
				"commit": commit.as_deref(),
				"isReftable": info.is_reftable,
			});
			(head_line, details)
		},
		HeadState::Detached { commit } => {
			let head_line = match commit.as_deref() {
				Some(commit) => format!("detached HEAD: {commit}"),
				None => "detached HEAD: (unreadable)".to_string(),
			};
			let details = json!({
				"op": "info",
				"inRepo": true,
				"headKind": "detached",
				"commit": commit.as_deref(),
				"isReftable": info.is_reftable,
			});
			(head_line, details)
		},
	};
	let content = format!("{head_line}\nreftable: {}", info.is_reftable);
	(content, details)
}

async fn execute_status(ctx: &ToolContext<'_>, max: usize) -> Result<ToolExecution> {
	let status = ctx.git.status().await?;
	let clean = status.staged_files.is_empty()
		&& status.unstaged_files.is_empty()
		&& status.untracked_files.is_empty();
	let content = if clean {
		"working tree clean".to_string()
	} else {
		let mut lines = Vec::new();
		push_status_section(&mut lines, "staged", status.staged, &status.staged_files);
		push_status_section(&mut lines, "unstaged", status.unstaged, &status.unstaged_files);
		push_status_section(&mut lines, "untracked", status.untracked, &status.untracked_files);
		lines.join("\n")
	};
	let (content, truncated) = crate::output_sink::bound_output(
		&content,
		&crate::output_sink::OutputLimits::from_budget(max),
		ctx.artifact_store.as_ref(),
		&ctx.session_id,
		ctx.cancel.clone(),
		true,
	)
	.await;
	let details = json!({
		"op": "status",
		"staged": status.staged,
		"unstaged": status.unstaged,
		"untracked": status.untracked,
	});
	Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
}

fn push_status_section(lines: &mut Vec<String>, label: &str, count: u32, files: &[String]) {
	lines.push(format!("{label}: {count}"));
	lines.extend(files.iter().map(|path| format!("  {path}")));
}

async fn execute_files(ctx: &ToolContext<'_>, max: usize) -> Result<ToolExecution> {
	let files = ctx.git.tracked_and_changed_files().await?;
	let count = files.len();
	let joined = if files.is_empty() {
		"No files".to_string()
	} else {
		files.join("\n")
	};
	let (content, truncated) = crate::output_sink::bound_output(
		&joined,
		&crate::output_sink::OutputLimits::from_budget(max),
		ctx.artifact_store.as_ref(),
		&ctx.session_id,
		ctx.cancel.clone(),
		true,
	)
	.await;
	let details = json!({"op": "files", "count": count});
	Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
}

async fn execute_diff(
	ctx: &ToolContext<'_>,
	base: Option<String>,
	head: Option<String>,
	staged: bool,
	paths: Vec<String>,
	context: Option<u32>,
	max: usize,
) -> Result<ToolExecution> {
	let request = GitDiffRequest {
		base: base.clone(),
		head: head.clone(),
		staged,
		paths: paths.clone(),
		context,
		max_output_bytes: None,
	};
	let text = ctx.git.diff(&request).await?;
	let byte_count = text.len();
	let body = if text.is_empty() {
		"(no diff)".to_string()
	} else {
		text
	};
	let (content, truncated) = crate::output_sink::bound_output(
		&body,
		&crate::output_sink::OutputLimits::from_budget(max),
		ctx.artifact_store.as_ref(),
		&ctx.session_id,
		ctx.cancel.clone(),
		true,
	)
	.await;
	let details = json!({
		"op": "diff",
		"base": base,
		"head": head,
		"staged": staged,
		"paths": paths,
		"context": context,
		"bytes": byte_count,
	});
	Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
}

async fn execute_log(
	ctx: &ToolContext<'_>,
	limit: usize,
	path: Option<String>,
	max: usize,
) -> Result<ToolExecution> {
	let request = GitLogRequest { limit, path: path.clone() };
	let commits = ctx.git.log(&request).await?;
	let body = if commits.is_empty() {
		"No commits found".to_string()
	} else {
		commits
			.iter()
			.map(format_commit)
			.collect::<Vec<_>>()
			.join("\n")
	};
	let (content, truncated) = crate::output_sink::bound_output(
		&body,
		&crate::output_sink::OutputLimits::from_budget(max),
		ctx.artifact_store.as_ref(),
		&ctx.session_id,
		ctx.cancel.clone(),
		true,
	)
	.await;
	let shas: Vec<&str> = commits.iter().map(|commit| commit.sha.as_str()).collect();
	let details = json!({
		"op": "log",
		"limit": limit,
		"path": path,
		"count": commits.len(),
		"shas": shas,
	});
	Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
}

fn format_commit(commit: &GitCommit) -> String {
	let mut out = format!("commit {}\n", commit.sha);
	if !commit.parents.is_empty() {
		out.push_str(&format!("parents: {}\n", commit.parents.join(" ")));
	}
	out.push_str(&format!("author: {} <{}>\n", commit.author_name, commit.author_email));
	for line in commit.message.lines() {
		out.push_str(&format!("    {line}\n"));
	}
	out
}

async fn execute_show(
	ctx: &ToolContext<'_>,
	rev: &str,
	path: &str,
	max: usize,
) -> Result<ToolExecution> {
	let bytes = ctx.git.read_blob(rev, path).await?;
	let byte_count = bytes.len();
	let (content, truncated, binary) = match String::from_utf8(bytes) {
		Ok(text) => {
			let (content, truncated) = crate::output_sink::bound_output(
				&text,
				&crate::output_sink::OutputLimits::from_budget(max),
				ctx.artifact_store.as_ref(),
				&ctx.session_id,
				ctx.cancel.clone(),
				true,
			)
			.await;
			(content, truncated, false)
		},
		Err(_) => (format!("[binary blob: {byte_count} bytes]"), false, true),
	};
	let details = json!({
		"op": "show",
		"rev": rev,
		"path": path,
		"bytes": byte_count,
		"binary": binary,
	});
	Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
}

#[cfg(test)]
mod tests {
	use std::{path::PathBuf, sync::Arc};

	use async_trait::async_trait;
	use serde_json::json;

	use super::*;
	use crate::{
		domain::ErrorCode,
		ports::{
			AstGrepOutput, CancelSignal, CheckpointRef, FileSearch, GitPort, GlobOutput, GrepOutput,
			GrepRequest, RepoStatus, ToolLimits, Workspace,
		},
	};

	struct StubWorkspace;

	#[async_trait]
	impl Workspace for StubWorkspace {
		async fn read_text(
			&self,
			_path: &str,
			_offset: Option<i64>,
			_limit: Option<usize>,
		) -> Result<String> {
			Err(ApiError::internal("unused"))
		}

		async fn write_text(&self, _path: &str, _content: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}
	}

	struct StubFileSearch;

	#[async_trait]
	impl FileSearch for StubFileSearch {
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
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<AstGrepOutput> {
			Ok(AstGrepOutput::default())
		}
	}

	struct FakeGitPort {
		in_repo: bool,
		info:    Option<RepoInfo>,
		status:  RepoStatus,
		diff:    String,
		log:     Vec<GitCommit>,
		blob:    Vec<u8>,
		files:   Vec<String>,
	}

	impl FakeGitPort {
		fn outside() -> Self {
			Self {
				in_repo: false,
				info:    None,
				status:  RepoStatus::default(),
				diff:    String::new(),
				log:     Vec::new(),
				blob:    Vec::new(),
				files:   Vec::new(),
			}
		}

		fn inside(info: RepoInfo) -> Self {
			Self { in_repo: true, info: Some(info), ..Self::outside() }
		}

		fn outside_error<T>() -> Result<T> {
			Err(ApiError::new(ErrorCode::NotFound, "not a git repository"))
		}
	}

	#[async_trait]
	impl GitPort for FakeGitPort {
		async fn repo_info(&self) -> Result<Option<RepoInfo>> {
			if self.in_repo {
				Ok(self.info.clone())
			} else {
				Ok(None)
			}
		}

		async fn status(&self) -> Result<RepoStatus> {
			if !self.in_repo {
				return Self::outside_error();
			}
			Ok(self.status.clone())
		}

		async fn diff(&self, _request: &GitDiffRequest) -> Result<String> {
			if !self.in_repo {
				return Self::outside_error();
			}
			Ok(self.diff.clone())
		}

		async fn log(&self, _request: &GitLogRequest) -> Result<Vec<GitCommit>> {
			if !self.in_repo {
				return Self::outside_error();
			}
			Ok(self.log.clone())
		}

		async fn read_blob(&self, _rev: &str, _path: &str) -> Result<Vec<u8>> {
			if !self.in_repo {
				return Self::outside_error();
			}
			Ok(self.blob.clone())
		}

		async fn tracked_and_changed_files(&self) -> Result<Vec<String>> {
			if !self.in_repo {
				return Self::outside_error();
			}
			Ok(self.files.clone())
		}

		async fn create_checkpoint(&self, _checkpoint: &CheckpointRef) -> Result<()> {
			Self::outside_error()
		}

		async fn restore_checkpoint(&self, _checkpoint: &CheckpointRef) -> Result<()> {
			Self::outside_error()
		}
	}

	fn repo_info() -> RepoInfo {
		RepoInfo {
			root:           PathBuf::from("/host/secret/workspace"),
			git_entry_path: PathBuf::from("/host/secret/workspace/.git"),
			git_dir:        PathBuf::from("/host/secret/workspace/.git"),
			common_dir:     PathBuf::from("/host/secret/workspace/.git"),
			head_path:      PathBuf::from("/host/secret/workspace/.git/HEAD"),
			head_state:     HeadState::Ref {
				ref_name: "refs/heads/main".to_string(),
				branch:   Some("main".to_string()),
				commit:   Some("abc123".to_string()),
			},
			is_reftable:    false,
		}
	}

	fn context_with(
		git: Arc<dyn GitPort>,
		max_output_bytes: usize,
	) -> (ToolContext<'static>, tokio::sync::watch::Sender<bool>) {
		let (tx, cancel_rx) = tokio::sync::watch::channel(false);
		let mut ctx = ToolContext::new(
			Arc::new(StubWorkspace),
			Arc::new(StubFileSearch),
			cancel_rx,
			ToolLimits::new(max_output_bytes, 4096),
		);
		ctx.git = git;
		(ctx, tx)
	}

	#[test]
	fn schema_is_closed_shared_and_rejects_non_read_only_ops() {
		let tool = GitTool;
		assert_eq!(tool.concurrency(), ToolConcurrency::Shared);
		assert_eq!(tool.name(), "git");
		let schema = tool.schema();
		assert_eq!(schema["additionalProperties"], json!(false));
		assert_eq!(schema["required"], json!(["op"]));
		for args in [
			json!({"op": "info"}),
			json!({"op": "status"}),
			json!({"op": "files"}),
			json!({"op": "diff"}),
			json!({"op": "diff", "base": "HEAD", "head": "HEAD~1", "staged": false, "paths": ["src"]}),
			json!({"op": "log", "limit": 5, "path": "src/lib.rs"}),
			json!({"op": "show", "rev": "HEAD", "path": "a.txt"}),
		] {
			assert!(tool.validate(&args, 1024).is_ok(), "valid: {args}");
		}
		for args in [
			json!({"op": "checkpoint"}),
			json!({"op": "restore"}),
			json!({"op": "commit"}),
			json!({"op": "info", "bogus": 1}),
			json!({"op": "diff", "head": "HEAD"}),
			json!({"op": "diff", "staged": true, "base": "HEAD"}),
			json!({"op": "show"}),
			json!({"op": "show", "path": "../escape"}),
			json!({"op": "diff", "paths": ["/abs/path"]}),
			json!({"op": "log", "limit": "five"}),
		] {
			assert!(tool.validate(&args, 1024).is_err(), "invalid: {args}");
		}
	}

	#[tokio::test]
	async fn outside_repository_info_succeeds_and_other_ops_fail_typed() {
		let (ctx, _cancel) = context_with(Arc::new(FakeGitPort::outside()), 4096);
		let execution = GitTool
			.execute(&ctx, json!({"op": "info"}))
			.await
			.expect("info outside repo");
		assert!(execution.ok);
		assert_eq!(execution.content.as_deref(), Some("not a git repository"));
		assert_eq!(execution.details.expect("details")["inRepo"], json!(false));

		let error = GitTool
			.execute(&ctx, json!({"op": "status"}))
			.await
			.expect_err("status outside repo");
		assert_eq!(error.code, ErrorCode::NotFound);
		assert_eq!(error.message, "not a git repository");
	}

	#[tokio::test]
	async fn info_never_leaks_host_paths() {
		let (ctx, _cancel) = context_with(Arc::new(FakeGitPort::inside(repo_info())), 4096);
		let execution = GitTool
			.execute(&ctx, json!({"op": "info"}))
			.await
			.expect("info");
		let content = execution.content.expect("content");
		let details_value = execution.details.expect("details");
		let details = details_value.to_string();
		assert!(!content.contains("/host/secret"), "content leaked path: {content}");
		assert!(!details.contains("/host/secret"), "details leaked path: {details}");
		assert!(content.contains("main"));
		assert!(content.contains("abc123"));
		assert_eq!(details_value["headKind"], json!("ref"));
	}

	#[tokio::test]
	async fn diff_output_is_bounded_and_details_typed() {
		let mut git = FakeGitPort::inside(repo_info());
		git.diff = "x".repeat(5000);
		let (ctx, _cancel) = context_with(Arc::new(git), 128);
		let execution = GitTool
			.execute(&ctx, json!({"op": "diff", "base": "HEAD", "paths": ["a.txt"]}))
			.await
			.expect("diff");
		assert!(execution.truncated, "long diff must be marked truncated");
		let content = execution.content.expect("content");
		assert!(content.len() < 1000, "content must be bounded, got {}", content.len());
		let details = execution.details.expect("details");
		assert_eq!(details["op"], json!("diff"));
		assert_eq!(details["base"], json!("HEAD"));
		assert_eq!(details["bytes"], json!(5000));
	}

	#[tokio::test]
	async fn status_log_files_and_show_format_typed_results() {
		let mut git = FakeGitPort::inside(repo_info());
		git.status = RepoStatus {
			staged:          1,
			unstaged:        1,
			untracked:       1,
			staged_files:    vec!["staged.txt".to_string()],
			unstaged_files:  vec!["unstaged.txt".to_string()],
			untracked_files: vec!["new.txt".to_string()],
		};
		git.log = vec![GitCommit {
			sha:          "0123456789abcdef".to_string(),
			parents:      vec!["fedcba9876543210".to_string()],
			author_name:  "Dev".to_string(),
			author_email: "dev@example.com".to_string(),
			message:      "subject line\nbody".to_string(),
		}];
		git.files = vec!["a.txt".to_string(), "b.txt".to_string()];
		git.blob = b"hello\n".to_vec();
		let (ctx, _cancel) = context_with(Arc::new(git), 4096);

		let status = GitTool
			.execute(&ctx, json!({"op": "status"}))
			.await
			.expect("status");
		let content = status.content.expect("content");
		assert!(content.contains("staged: 1"));
		assert!(content.contains("staged.txt"));
		assert!(content.contains("unstaged.txt"));
		assert!(content.contains("new.txt"));
		let details = status.details.expect("details");
		assert_eq!(details["staged"], json!(1));
		assert_eq!(details["unstaged"], json!(1));
		assert_eq!(details["untracked"], json!(1));

		let log = GitTool
			.execute(&ctx, json!({"op": "log", "limit": 3}))
			.await
			.expect("log");
		let content = log.content.expect("content");
		assert!(content.contains("0123456789abcdef"));
		assert!(content.contains("Dev <dev@example.com>"));
		assert!(content.contains("subject line"));
		let details = log.details.expect("details");
		assert_eq!(details["count"], json!(1));
		assert_eq!(details["shas"], json!(["0123456789abcdef"]));

		let files = GitTool
			.execute(&ctx, json!({"op": "files"}))
			.await
			.expect("files");
		assert_eq!(files.content.as_deref(), Some("a.txt\nb.txt"));
		assert_eq!(files.details.expect("details")["count"], json!(2));

		let show = GitTool
			.execute(&ctx, json!({"op": "show", "rev": "HEAD", "path": "a.txt"}))
			.await
			.expect("show");
		assert_eq!(show.content.as_deref(), Some("hello\n"));
		let details = show.details.expect("details");
		assert_eq!(details["bytes"], json!(6));
		assert_eq!(details["binary"], json!(false));
	}

	#[tokio::test]
	async fn show_reports_binary_blobs_without_dumping_bytes() {
		let mut git = FakeGitPort::inside(repo_info());
		git.blob = vec![0xff, 0xfe, 0x00];
		let (ctx, _cancel) = context_with(Arc::new(git), 4096);
		let execution = GitTool
			.execute(&ctx, json!({"op": "show", "path": "image.bin"}))
			.await
			.expect("show binary");
		assert_eq!(execution.content.as_deref(), Some("[binary blob: 3 bytes]"));
		let details = execution.details.expect("details");
		assert_eq!(details["binary"], json!(true));
		assert_eq!(details["rev"], json!("HEAD"));
	}
}
