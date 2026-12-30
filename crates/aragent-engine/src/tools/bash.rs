use std::{future::Future, pin::Pin, time::Instant};

use serde_json::{Value, json};

use crate::{
	args::{
		combine_output, command_timeout_notice, ensure_bash_pty_async_supported, ensure_only_keys,
		optional_str, optional_usize, required_nonempty_str,
	},
	details::{BashDetails, to_value},
	domain::{ApiError, ErrorCode, Result},
	ports::{Tool, ToolContext, ToolExecution, is_cancelled},
};

/// Append a bracketed notice to `content` with exactly one blank
/// line of separation: empty content and content already ending in
/// a blank line gain no extra spacing, a trailing newline gains
/// one more, and unterminated content gains the full separator.
fn append_notice(content: &mut String, notice: &str) {
	if content.is_empty() || content.ends_with("\n\n") {
		content.push_str(notice);
	} else if content.ends_with('\n') {
		content.push('\n');
		content.push_str(notice);
	} else {
		content.push_str("\n\n");
		content.push_str(notice);
	}
}

/// `bash` tool: run a shell command in the workspace with output
/// limits. Live progress streams through `ctx.progress` (the engine
/// buffers/coalesces `tool.update` events and flushes the tail after
/// exec; nested calls carry a noop sink and stay buffered).
pub struct BashTool;

impl Tool for BashTool {
	fn name(&self) -> &str {
		"bash"
	}

	fn description(&self) -> &str {
		"Run a shell command in the workspace. pty/async are unsupported and rejected when true."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"command": {"type": "string"},
				"timeout": {"type": "number", "description": "seconds; 0=off (1..=3600), default 300"},
				"cwd": {"type": "string", "description": "dir for this call only; persistent cwd unchanged"},
				"pty": {"type": "boolean", "description": "unsupported; rejected when true"},
				"async": {"type": "boolean", "description": "unsupported; rejected when true"}
			},
			"required": ["command"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!("bash {}", args.get("command").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		let _ = Self::parse_bash_args(args)?;
		Ok(())
	}

	fn prepare(&self, args: &Value, _max_text_bytes: usize) -> Result<crate::ports::ParsedArgs> {
		let (command, cwd, requested_timeout) = Self::parse_bash_args(args)?;
		Ok(crate::ports::ParsedArgs::Bash { command, cwd, requested_timeout })
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let (command, cwd, requested_timeout) = Self::parse_bash_args(&args)?;
			self
				.execute_parsed_args(ctx, &command, cwd.as_deref(), requested_timeout)
				.await
		})
	}

	fn execute_parsed<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		parsed: crate::ports::ParsedArgs,
		_raw_args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let crate::ports::ParsedArgs::Bash { command, cwd, requested_timeout } = parsed else {
				return Err(ApiError::internal("mismatched parsed arguments for bash"));
			};
			self
				.execute_parsed_args(ctx, &command, cwd.as_deref(), requested_timeout)
				.await
		})
	}
}

impl BashTool {
	fn parse_bash_args(args: &Value) -> Result<(String, Option<String>, Option<usize>)> {
		ensure_only_keys(args, &["command", "timeout", "cwd", "pty", "async"])?;
		let command = required_nonempty_str(args, "command")?.to_string();
		let requested_timeout = optional_usize(args, "timeout")?;
		let cwd = optional_str(args, "cwd")?.map(str::to_string);
		if cwd.as_deref().is_some_and(|value| value.trim().is_empty()) {
			return Err(ApiError::invalid_request("bash cwd must not be empty"));
		}
		ensure_bash_pty_async_supported(args)?;
		Ok((command, cwd, requested_timeout))
	}

	async fn execute_parsed_args(
		&self,
		ctx: &ToolContext<'_>,
		command: &str,
		cwd: Option<&str>,
		requested_timeout: Option<usize>,
	) -> Result<ToolExecution> {
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		let max = ctx.limits.max_output_bytes;
		let requested_timeout =
			requested_timeout.or(Some(usize::try_from(ctx.limits.bash_timeout_secs).unwrap_or(300)));
		let timeout = requested_timeout.map(|seconds| {
			if seconds == 0 {
				std::time::Duration::ZERO
			} else {
				std::time::Duration::from_secs(u64::try_from(seconds.min(3600)).unwrap_or(3600))
			}
		});
		let progress = ctx.progress.callback();
		let started = Instant::now();
		let output = ctx
			.shell
			.exec_with_progress(command, cwd, timeout, ctx.cancel.clone(), progress)
			.await;
		let output = output?;
		let wall_time_ms = started.elapsed().as_millis();
		// Completed output keeps its real result even if cancel
		// landed while the command ran (entry check above stays).
		let combined = combine_output(&output);
		let (mut content, truncated) = crate::output_sink::bound_output(
			&combined,
			&crate::output_sink::OutputLimits::from_budget(max),
			ctx.artifact_store.as_ref(),
			&ctx.session_id,
			ctx.cancel.clone(),
			true,
		)
		.await;
		if content.is_empty() && !output.cancelled {
			content = "(no output)".to_string();
		}
		// OMP bash.ts append rules: the body always gains
		// `\n\nCommand exited with code {n}` on nonzero exit;
		// timeouts gain the bracketed seconds line. A missing
		// exit status appends nothing here; it is surfaced via
		// the error message below instead. Cancelled runs keep
		// their drained partial output and gain only the
		// bracketed notice (empty partial -> notice alone, no
		// `(no output)` filler).
		if output.cancelled {
			append_notice(&mut content, "[Command cancelled]");
		} else if output.timed_out {
			content.push_str("\n\n");
			content.push_str(&command_timeout_notice(timeout));
		} else if let Some(code) = output.exit_code {
			if code != 0 {
				content.push_str(&format!("\n\nCommand exited with code {code}"));
			}
		}
		// OMP parity (bash.ts `details`): `exitCode` only on
		// nonzero exit, `timedOut` only when timed out, and the
		// timeout fields mirror the clamp above (`0` disables;
		// a clamped request also records what was asked for).
		// Nonzero exit and timeout stay non-benign failures
		// (`ok = false` below) — never a benign skip — so hosts
		// must surface them. An absent `timeout` resolves to the
		// configured ToolLimits default above, so it is claimed
		// like an explicit request (requested == effective).
		let mut details = BashDetails {
			wall_time_ms: Some(u64::try_from(wall_time_ms).unwrap_or(u64::MAX)),
			..BashDetails::default()
		};
		if let Some(code) = output.exit_code.filter(|code| *code != 0) {
			details.exit_code = Some(code);
		}
		if output.timed_out {
			details.timed_out = Some(true);
		}
		if output.cancelled {
			details.cancelled = Some(true);
		}
		match requested_timeout {
			Some(0) => {
				details.timeout_disabled = Some(true);
			},
			Some(requested) => {
				let effective = requested.min(3600);
				details.timeout_seconds = Some(effective);
				if requested != effective {
					details.requested_timeout_seconds = Some(requested);
				}
			},
			None => {},
		}
		let details = to_value(&details);
		let mut execution = ToolExecution {
			ok: true,
			content: Some(content),
			error: None,
			truncated,
			edit_context_before: None,
			edit_context_after: None,
			details: Some(details),
			duration_ms: None,
			usage: None,
		};
		execution.truncated = execution.truncated || output.truncated;
		if output.cancelled {
			execution.ok = false;
			execution.error = Some(ApiError::cancelled());
		} else if output.timed_out {
			execution.ok = false;
			execution.error = Some(ApiError::new(ErrorCode::Timeout, "command timed out"));
		} else if output.exit_code.is_none() {
			execution.ok = false;
			execution.error =
				Some(ApiError::new(ErrorCode::CommandFailed, "Command failed: missing exit status"));
		} else if let Some(code) = output.exit_code.filter(|code| *code != 0) {
			execution.ok = false;
			execution.error = Some(ApiError::new(
				ErrorCode::CommandFailed,
				format!("command exited with code {code}"),
			));
		}
		Ok(execution)
	}
}

#[cfg(test)]
mod tests {
	use std::{
		path::{Path, PathBuf},
		sync::Arc,
	};

	use async_trait::async_trait;

	use super::*;
	use crate::ports::{
		AstGrepOutput, CancelSignal, FileSearch, GlobOutput, GrepOutput, GrepRequest, Shell,
		ShellOutput, ToolLimits, Workspace,
	};

	struct FakeWorkspace {
		root: Option<PathBuf>,
	}

	#[async_trait]
	impl Workspace for FakeWorkspace {
		async fn read_text(
			&self,
			_path: &str,
			_offset: Option<i64>,
			_limit: Option<usize>,
		) -> Result<String> {
			Err(ApiError::new(ErrorCode::NotFound, "file not found"))
		}

		async fn write_text(&self, _path: &str, _content: &str) -> Result<()> {
			Ok(())
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}

		fn root(&self) -> Option<&Path> {
			self.root.as_deref()
		}
	}

	struct FakeFileSearch;

	#[async_trait]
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
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<AstGrepOutput> {
			Ok(AstGrepOutput::default())
		}
	}

	struct CannedShell {
		output: ShellOutput,
	}

	#[async_trait]
	impl Shell for CannedShell {
		async fn exec(
			&self,
			_command: &str,
			_timeout: Option<std::time::Duration>,
			_cancel: CancelSignal,
		) -> Result<ShellOutput> {
			Ok(self.output.clone())
		}
	}

	fn shell_output(stdout: &str, exit_code: Option<i32>, timed_out: bool) -> ShellOutput {
		ShellOutput {
			stdout: stdout.to_string(),
			stderr: String::new(),
			exit_code,
			truncated: false,
			timed_out,
			cancelled: false,
		}
	}

	fn cancelled_output(stdout: &str, stderr: &str) -> ShellOutput {
		let mut output = shell_output(stdout, None, false);
		output.stderr = stderr.to_string();
		output.truncated = true;
		output.cancelled = true;
		output
	}

	async fn run(output: ShellOutput, args: Value) -> ToolExecution {
		let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		let mut ctx = ToolContext::new(
			Arc::new(FakeWorkspace { root: Some(PathBuf::from("/ws")) }),
			Arc::new(FakeFileSearch),
			cancel_rx,
			ToolLimits::new(4096, 1_048_576),
		);
		ctx.shell = Arc::new(CannedShell { output });
		BashTool.execute(&ctx, args).await.expect("bash execution")
	}

	#[tokio::test]
	async fn exit_zero_has_details_without_exit_code() {
		let execution = run(shell_output("ok\n", Some(0), false), json!({"command": "true"})).await;
		assert!(execution.ok);
		let details = execution.details.expect("details");
		assert!(details.get("exitCode").is_none());
		assert!(details.get("timedOut").is_none());
		// Absent `timeout` resolves to the configured default
		// (300s in `ToolLimits::new`), so it is claimed.
		assert_eq!(details["timeoutSeconds"], 300);
		assert!(details["wallTimeMs"].as_u64().is_some());
	}

	#[tokio::test]
	async fn nonzero_exit_records_exit_code_detail() {
		let execution =
			run(shell_output("boom\n", Some(3), false), json!({"command": "false"})).await;
		assert!(!execution.ok);
		assert_eq!(execution.error.expect("error").code, ErrorCode::CommandFailed);
		assert!(
			execution
				.content
				.as_deref()
				.expect("content")
				.contains("Command exited with code 3")
		);
		let details = execution.details.expect("details");
		assert_eq!(details["exitCode"], 3);
	}

	#[tokio::test]
	async fn nonzero_exit_error_message_uses_plain_code_text() {
		let execution =
			run(shell_output("boom\n", Some(128), false), json!({"command": "false"})).await;
		assert!(!execution.ok);
		let error = execution.error.expect("error");
		assert_eq!(error.code, ErrorCode::CommandFailed);
		assert_eq!(error.message, "command exited with code 128");
		assert!(!error.message.contains("Some("), "{}", error.message);
		let details = execution.details.expect("details");
		assert_eq!(details["exitCode"], 128);
	}

	#[tokio::test]
	async fn timeout_records_timed_out_detail_and_notice() {
		let execution =
			run(shell_output("partial\n", None, true), json!({"command": "sleep 9", "timeout": 5}))
				.await;
		assert!(!execution.ok);
		assert_eq!(execution.error.expect("error").code, ErrorCode::Timeout);
		assert!(
			execution
				.content
				.as_deref()
				.expect("content")
				.contains("[Command timed out after 5 seconds]")
		);
		let details = execution.details.expect("details");
		assert_eq!(details["timedOut"], true);
		assert_eq!(details["timeoutSeconds"], 5);
	}

	#[tokio::test]
	async fn timeout_clamp_records_requested_and_effective() {
		let execution =
			run(shell_output("ok\n", Some(0), false), json!({"command": "true", "timeout": 9999}))
				.await;
		assert!(execution.ok);
		let details = execution.details.expect("details");
		assert_eq!(details["requestedTimeoutSeconds"], 9999);
		assert_eq!(details["timeoutSeconds"], 3600);
	}

	#[tokio::test]
	async fn timeout_zero_reports_disabled() {
		let execution =
			run(shell_output("ok\n", Some(0), false), json!({"command": "true", "timeout": 0})).await;
		assert!(execution.ok);
		let details = execution.details.expect("details");
		assert_eq!(details["timeoutDisabled"], true);
		assert!(details.get("timeoutSeconds").is_none());
		assert!(details.get("requestedTimeoutSeconds").is_none());
	}

	#[tokio::test]
	async fn missing_exit_status_uses_omp_message_without_unknown_append() {
		let execution = run(shell_output("hi\n", None, false), json!({"command": "true"})).await;
		assert!(!execution.ok);
		let error = execution.error.expect("error");
		assert_eq!(error.code, ErrorCode::CommandFailed);
		assert_eq!(error.message, "Command failed: missing exit status");
		assert_eq!(execution.content.as_deref(), Some("hi\n"));
		let details = execution.details.expect("details");
		assert!(details.get("exitCode").is_none());
		assert!(details["wallTimeMs"].as_u64().is_some());
	}

	#[tokio::test]
	async fn cancelled_preserves_partial_output_and_notice() {
		let execution =
			run(cancelled_output("partial out\n", "partial err\n"), json!({"command": "sleep 9"}))
				.await;
		assert!(!execution.ok);
		assert_eq!(execution.error.expect("error").code, ErrorCode::Cancelled);
		let content = execution.content.as_deref().expect("content");
		assert!(content.contains("partial out"), "{content}");
		assert!(content.contains("partial err"), "{content}");
		assert!(content.contains("[Command cancelled]"), "{content}");
		assert!(execution.truncated);
		let details = execution.details.expect("details");
		assert_eq!(details["cancelled"], true);
		assert!(details["wallTimeMs"].as_u64().is_some());
	}

	#[tokio::test]
	async fn cancelled_empty_partial_is_notice_only() {
		let execution = run(cancelled_output("", ""), json!({"command": "sleep 9"})).await;
		assert!(!execution.ok);
		assert_eq!(execution.error.expect("error").code, ErrorCode::Cancelled);
		assert_eq!(execution.content.as_deref(), Some("[Command cancelled]"));
		let details = execution.details.expect("details");
		assert_eq!(details["cancelled"], true);
	}
}
