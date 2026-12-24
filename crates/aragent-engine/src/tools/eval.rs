use std::{future::Future, path::PathBuf, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		command_timeout_notice, combine_output, ensure_only_keys, eval_timeout_duration, optional_bool,
		optional_str, optional_usize, required_nonempty_str, required_str, shell_single_quote,
		truncate_text,
	},
	domain::{ApiError, ErrorCode, Result, unique_id},
	ports::{Tool, ToolContext, ToolExecution, is_cancelled},
};

/// `eval` tool: stateless python3 cell via Workspace+Shell ports
/// (OMP eval py backend narrowed: no persistent kernel, no js/rb/jl,
/// reset is a no-op — see tool description). The pi-shell `tool.<name>()`
/// bridge inside cells is a separate host mechanism, unchanged here.
pub struct EvalTool;

impl Tool for EvalTool {
	fn name(&self) -> &str {
		"eval"
	}

	fn description(&self) -> &str {
		"Execute one stateless python3 cell and return its stdout/stderr. State does not persist across calls (use bash for shell work). Only language py is available in this host."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"language": {"type": "string", "enum": ["py"], "description": "cell language (only py is wired)"},
				"code": {"type": "string", "description": "python code to execute"},
				"title": {"type": "string", "description": "optional short cell title"},
				"timeout": {"type": "number", "description": "seconds; 0 disables the timeout, otherwise clamped 1..=3600, default 120"},
				"reset": {"type": "boolean", "description": "accepted for compatibility; stateless eval has no kernel state to reset"}
			},
			"required": ["language", "code"],
			"additionalProperties": false
		})
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["language", "code", "title", "timeout", "reset"])?;
		let language = required_nonempty_str(args, "language")?;
		if language != "py" {
			return Err(ApiError::invalid_request(format!(
				"unknown eval language `{language}` (expected py; js/rb/jl are not wired in this host)"
			)));
		}
		let code = required_str(args, "code")?;
		if code.len() > max_text_bytes {
			return Err(ApiError::invalid_request("eval code exceeds maximum size"));
		}
		let _ = optional_str(args, "title")?;
		let _ = optional_usize(args, "timeout")?;
		let _ = optional_bool(args, "reset")?;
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
			let max = ctx.max_output_bytes;
			let code = required_str(&args, "code")?;
			// OMP parity (eval.ts:97): timeout 0 disables the cell
			// deadline (Duration::ZERO = no deadline in the shell port).
			let timeout = eval_timeout_duration(&args)?;
			let file_name = format!("eval-{}.py", unique_id("e"));
			let root = ctx.workspace.root().map(PathBuf::from);
			// Temp cells live under the workspace temp dir when the host
			// exposes one: strip the root prefix to get the
			// workspace-relative path `write_text`/`remove_file` take,
			// or use a relative temp dir as-is. Hosts with no temp dir
			// (or an absolute one unrelated to the root) keep the
			// legacy root-relative cell path.
			let rel: String = ctx
				.workspace
				.temp_dir()
				.and_then(|temp_dir| {
					if let Some(root) = root.as_deref() {
						temp_dir
							.strip_prefix(root)
							.ok()
							.filter(|relative| !relative.as_os_str().is_empty())
							.map(|relative| relative.join(&file_name))
					} else if temp_dir.is_relative() {
						Some(temp_dir.join(&file_name))
					} else {
						None
					}
				})
				.map(|path| path.to_string_lossy().into_owned())
				.unwrap_or_else(|| file_name.clone());
			ctx.workspace.write_text(&rel, code).await?;
			// The shared shell's cwd drifts after `cd`, so run the
			// cell by absolute path when the workspace exposes its
			// root. Cleanup is host-side via `remove_file` below (not
			// shell `rm`): it runs even when python3 is missing/fails
			// and does not depend on a fresh cancellation token.
			let target = root
				.as_ref()
				.map(|root| root.join(&rel).to_string_lossy().into_owned())
				.unwrap_or_else(|| rel.clone());
			let quoted = shell_single_quote(&target);
			// Pinned absolute interpreter when the host resolved one;
			// otherwise `command python3` (bypasses shell functions,
			// still PATH-resolved) rather than a bare name a
			// session-defined function could shadow.
			let interpreter = ctx
				.shell
				.python3_path()
				.map(|path| shell_single_quote(&path.to_string_lossy()))
				.unwrap_or_else(|| "command python3".to_string());
			let command = format!("{interpreter} -u {quoted}; __ec=$?; exit $__ec");
			let outcome = ctx
				.shell
				.exec(&command, Some(timeout), ctx.cancel.clone())
				.await;
			let _ = ctx.workspace.remove_file(&rel).await;
			let output = outcome?;
			let combined = combine_output(&output);
			let (mut content, truncated) = truncate_text(&combined, max);
			// OMP eval.ts append rules: a nonzero exit appends
			// `\n\nCommand exited with code {n}` to real output, or
			// stands alone when there is none (no "(no output)"
			// placeholder); timeouts append the bracketed line.
			if output.timed_out {
				let notice = command_timeout_notice(Some(timeout));
				if content.is_empty() {
					content = notice;
				} else {
					content.push_str("\n\n");
					content.push_str(&notice);
				}
			} else if let Some(code) = output.exit_code {
				if code != 0 {
					if content.is_empty() {
						content = format!("Command exited with code {code}");
					} else {
						content.push_str(&format!("\n\nCommand exited with code {code}"));
					}
					if code == 127 {
						content.push_str("\nbundled python3 unavailable in this build");
					}
				} else if content.is_empty() {
					content = "(no output)".to_string();
				}
			} else {
				if content.is_empty() {
					content = "(no output)".to_string();
				}
				content.push_str("\n[Exit code: unknown]");
			}
			let mut details = json!({"language": "py", "stateless": true});
			if let Some(code) = output.exit_code {
				details["exit_code"] = json!(code);
			}
			if output.timed_out {
				details["timed_out"] = json!(true);
			}
			let mut execution = ToolExecution {
				ok: true,
				content: Some(content),
				error: None,
				truncated: truncated || output.truncated,
				edit_context_before: None,
				edit_context_after: None,
				details: Some(details),
			};
			if output.timed_out {
				execution.ok = false;
				execution.error = Some(ApiError::new(ErrorCode::Timeout, "eval timed out"));
			} else if output.exit_code != Some(0) {
				execution.ok = false;
				execution.error = Some(ApiError::new(
					ErrorCode::CommandFailed,
					format!("eval exited with {:?}", output.exit_code),
				));
			}
			Ok(execution)
		})
	}
}
