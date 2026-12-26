use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		combine_output, command_timeout_notice, ensure_bash_pty_async_supported, ensure_only_keys,
		optional_str, optional_usize, required_nonempty_str, truncate_text,
	},
	domain::{ApiError, ErrorCode, Result},
	ports::{Tool, ToolContext, ToolExecution, is_cancelled},
};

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
		"Run a shell command in the workspace with output limits. `cwd` runs the command in that directory (absolute, or relative to the workspace root) inside a subshell, leaving the persistent shell cwd unchanged. `pty`/`async` are not supported by this host and are rejected when true."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"command": {"type": "string"},
				"timeout": {"type": "number", "description": "seconds; 0 disables the timeout (clamped 1..=3600), default 300"},
				"cwd": {"type": "string", "description": "working directory for this call only (absolute, or relative to the workspace root); the persistent shell cwd is unchanged"},
				"pty": {"type": "boolean", "description": "not supported by this host; rejected when true"},
				"async": {"type": "boolean", "description": "not supported by this host; rejected when true"}
			},
			"required": ["command"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!("bash {}", args.get("command").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["command", "timeout", "cwd", "pty", "async"])?;
		let _ = required_nonempty_str(args, "command")?;
		let _ = optional_usize(args, "timeout")?;
		if let Some(cwd) = optional_str(args, "cwd")?
			&& cwd.trim().is_empty()
		{
			return Err(ApiError::invalid_request("bash cwd must not be empty"));
		}
		ensure_bash_pty_async_supported(args)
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
			let max = ctx.max_output_bytes;
			let command = required_nonempty_str(&args, "command")?;
			// OMP parity: `cwd` scopes this command to that directory
			// without touching the persistent shell's cwd; it travels
			// as the typed `Shell` port argument and the host shell
			// adapter validates containment against the workspace
			// root. `pty`/`async` true values are rejected explicitly,
			// not silently ignored.
			ensure_bash_pty_async_supported(&args)?;
			let cwd = optional_str(&args, "cwd")?;
			if cwd.is_some_and(|value| value.trim().is_empty()) {
				return Err(ApiError::invalid_request("bash cwd must not be empty"));
			}
			// OMP parity: model-settable timeout in seconds, clamped
			// 1..=3600; 0 disables; absent = host default.
			let timeout = optional_usize(&args, "timeout")?.map(|seconds| {
				if seconds == 0 {
					std::time::Duration::ZERO
				} else {
					std::time::Duration::from_secs(u64::try_from(seconds.min(3600)).unwrap_or(3600))
				}
			});
			let progress = ctx.progress.callback();
			let output = ctx
				.shell
				.exec_with_progress(command, cwd, timeout, ctx.cancel.clone(), progress)
				.await;
			let output = output?;
			// Completed output keeps its real result even if cancel
			// landed while the command ran (entry check above stays).
			let combined = combine_output(&output);
			let (mut content, truncated) = truncate_text(&combined, max);
			if content.is_empty() {
				content = "(no output)".to_string();
			}
			// OMP bash.ts append rules: the body always gains
			// `\n\nCommand exited with code {n}` on nonzero exit;
			// timeouts gain the bracketed seconds line.
			if output.timed_out {
				content.push_str("\n\n");
				content.push_str(&command_timeout_notice(timeout));
			} else if let Some(code) = output.exit_code {
				if code != 0 {
					content.push_str(&format!("\n\nCommand exited with code {code}"));
				}
			} else {
				content.push_str("\n[Exit code: unknown]");
			}
			let mut execution = ToolExecution {
				ok: true,
				content: Some(content),
				error: None,
				truncated,
				edit_context_before: None,
				edit_context_after: None,
				details: None,
				duration_ms: None,
			};
			execution.truncated = execution.truncated || output.truncated;
			if output.timed_out {
				execution.ok = false;
				execution.error = Some(ApiError::new(ErrorCode::Timeout, "command timed out"));
			} else if output.exit_code != Some(0) {
				execution.ok = false;
				execution.error = Some(ApiError::new(
					ErrorCode::CommandFailed,
					format!("command exited with {:?}", output.exit_code),
				));
			}
			Ok(execution)
		})
	}
}
