use std::{future::Future, path::PathBuf, pin::Pin, time::Duration};

use serde_json::{Value, json};

use crate::{
	args::{
		combine_output, command_timeout_notice, ensure_only_keys, optional_bool, optional_str,
		optional_usize, required_nonempty_str, required_str, shell_single_quote,
	},
	details::{EvalDetails, to_value},
	domain::{ApiError, ErrorCode, Result, unique_id},
	ports::{
		EvalKernelOutcome, EvalKernelRequest, ShellOutput, Tool, ToolContext, ToolExecution,
		is_cancelled,
	},
};

/// `eval` tool: python3 cell via the host [`EvalKernelPort`] when one is
/// configured (per-call or session kernel), else the legacy stateless
/// shell path (temp file + shared shell). A port reporting
/// `ErrorCode::NotFound` (no resolved interpreter) falls back to the
/// shell path unchanged. The pi-shell `tool.<name>()` bridge inside
/// cells is a separate host mechanism, unchanged here.
pub struct EvalTool;

impl Tool for EvalTool {
	fn name(&self) -> &str {
		"eval"
	}

	fn description(&self) -> &str {
		"Execute a python3 cell. Stateless by default; session mode retains kernel variables. Only \
		 py is supported."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"language": {"type": "string", "enum": ["py"], "description": "only py"},
				"code": {"type": "string", "description": "python code"},
				"title": {"type": "string", "description": "cell title"},
				"timeout": {"type": "number", "description": "seconds; 0=off, else 1..=3600, default 30"},
				"reset": {"type": "boolean", "description": "reset kernel first (session mode only)"}
			},
			"required": ["language", "code"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!("eval {}", args.get("language").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		let _ = Self::parse_eval_args(args, max_text_bytes)?;
		Ok(())
	}

	fn prepare(&self, args: &Value, max_text_bytes: usize) -> Result<crate::ports::ParsedArgs> {
		// `timeout_ms: 0` here means "absent" at prepare time (the
		// configured default applies at execute, where
		// `ToolLimits` is available); explicit `timeout: 0` ("no
		// deadline") arrives as MAX and is preserved below.
		let (code, timeout_ms, reset) = Self::parse_eval_args(args, max_text_bytes)?;
		Ok(crate::ports::ParsedArgs::Eval { code, timeout_ms, reset })
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let (code, timeout_ms, reset) = Self::parse_eval_args(&args, ctx.limits.max_text_bytes)?;
			self
				.execute_parsed_args(ctx, &code, timeout_ms, reset)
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
			let crate::ports::ParsedArgs::Eval { code, timeout_ms, reset } = parsed else {
				return Err(ApiError::internal("mismatched parsed arguments for eval"));
			};
			self
				.execute_parsed_args(ctx, &code, timeout_ms, reset)
				.await
		})
	}
}

impl EvalTool {
	fn parse_eval_args(args: &Value, max_text_bytes: usize) -> Result<(String, u64, bool)> {
		// Returns timeout_ms with 0 == absent (caller substitutes
		// the configured default); explicit zero stays MAX.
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
		let timeout_ms = match crate::args::optional_usize(args, "timeout")? {
			None => 0,
			Some(0) => u64::MAX,
			Some(seconds) => u64::try_from(seconds.min(3600)).unwrap_or(3600) * 1000,
		};
		let reset = optional_bool(args, "reset")?.unwrap_or(false);
		Ok((code.to_string(), timeout_ms, reset))
	}

	async fn execute_parsed_args(
		&self,
		ctx: &ToolContext<'_>,
		code: &str,
		timeout_ms: u64,
		reset: bool,
	) -> Result<ToolExecution> {
		let timeout_ms = if timeout_ms == 0 {
			ctx.limits.eval_timeout_secs.saturating_mul(1000)
		} else if timeout_ms == u64::MAX {
			// Explicit "no deadline" encodes as 0 at the kernel port.
			0
		} else {
			timeout_ms
		};
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		let max = ctx.limits.max_output_bytes;
		let timeout = Duration::from_millis(timeout_ms);
		let file_name = format!("eval-{}.py", unique_id("e"));
		let root = ctx.workspace.root().map(PathBuf::from);
		let guest_mount_active = ctx.workspace.guest_mount().is_some();
		if let Some(port) = &ctx.eval_kernel {
			let request = EvalKernelRequest {
				code: code.to_string(),
				session_id: ctx.session_id.clone(),
				reset,
				timeout_ms,
				cwd: root.clone().unwrap_or_default(),
				max_output_bytes: max,
				cancel: ctx.cancel.clone(),
			};
			match port.eval_python(request).await {
				Ok(outcome) => {
					if outcome.cancelled {
						return Ok(cancelled_execution_from_outcome(
							&outcome,
							max,
							(ctx.artifact_store.as_ref(), &ctx.session_id, ctx.cancel.clone()),
						)
						.await);
					}
					return Ok(execution_from_output(
						outcome.output,
						outcome.exit_code,
						outcome.timed_out,
						outcome.truncated,
						timeout,
						max,
						!outcome.persistent,
						(ctx.artifact_store.as_ref(), &ctx.session_id, ctx.cancel.clone()),
					)
					.await);
				},
				// No resolved interpreter on the host: keep the legacy
				// shell path (with its exit-127 hint) when not guest-mounted;
				// under active guest isolation, never fall back to the shell.
				Err(error) if error.code == ErrorCode::NotFound && !guest_mount_active => {},
				Err(error) => return Err(error),
			}
		} else if guest_mount_active {
			return Err(ApiError::new(
				ErrorCode::Unavailable,
				"eval kernel is required when guest_mount is active",
			));
		}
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
		ctx.workspace
			.write_text_cancelled(&rel, code, ctx.cancel.clone())
			.await?;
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
		// No `exit` wrapper: the shell is persistent (pi-shell),
		// and the shell port already reports this command's exit
		// code as the last command status.
		let command = format!("{interpreter} -u {quoted}");
		let outcome = ctx
			.shell
			.exec(&command, Some(timeout), ctx.cancel.clone())
			.await;
		let _ = ctx.workspace.remove_file(&rel).await;
		let output = outcome?;
		if output.cancelled {
			return Ok(cancelled_execution(
				&output,
				max,
				true,
				(ctx.artifact_store.as_ref(), &ctx.session_id, ctx.cancel.clone()),
			)
			.await);
		}
		Ok(execution_from_output(
			combine_output(&output),
			output.exit_code,
			output.timed_out,
			output.truncated,
			timeout,
			max,
			true,
			(ctx.artifact_store.as_ref(), &ctx.session_id, ctx.cancel.clone()),
		)
		.await)
	}
}

/// Cancelled stateless shell cell: preserve partial output and annotate
/// it with the OMP notice instead of falling into the missing-exit path.
async fn cancelled_execution(
	output: &ShellOutput,
	max: usize,
	stateless: bool,
	store: (&dyn crate::ports::ArtifactStore, &str, crate::ports::CancelSignal),
) -> ToolExecution {
	cancelled_execution_from_parts(combine_output(output), output.truncated, max, stateless, store)
		.await
}

/// Cancelled kernel-port cell: same preservation as the shell path,
/// taken from the outcome's collected partial output.
async fn cancelled_execution_from_outcome(
	outcome: &EvalKernelOutcome,
	max: usize,
	store: (&dyn crate::ports::ArtifactStore, &str, crate::ports::CancelSignal),
) -> ToolExecution {
	cancelled_execution_from_parts(
		outcome.output.clone(),
		outcome.truncated,
		max,
		!outcome.persistent,
		store,
	)
	.await
}

async fn cancelled_execution_from_parts(
	combined: String,
	truncated_flag: bool,
	max: usize,
	stateless: bool,
	store: (&dyn crate::ports::ArtifactStore, &str, crate::ports::CancelSignal),
) -> ToolExecution {
	let (mut content, truncated) = crate::output_sink::bound_output(
		&combined,
		&crate::output_sink::OutputLimits::from_budget(max),
		store.0,
		store.1,
		store.2,
		true,
	)
	.await;
	let notice = "[Command cancelled]";
	if content.is_empty() {
		content.push_str(notice);
	} else if content.ends_with('\n') {
		content.push_str(notice);
	} else {
		content.push_str("\n\n");
		content.push_str(notice);
	}
	let details = to_value(&EvalDetails {
		language: Some("py".to_string()),
		stateless: Some(stateless),
		cancelled: Some(true),
		persistent: (!stateless).then_some(true),
		..EvalDetails::default()
	});
	ToolExecution {
		ok:                  false,
		content:             Some(content),
		error:               Some(ApiError::cancelled()),
		truncated:           truncated || truncated_flag,
		external_content:    false,
		edit_context_before: None,
		edit_context_after:  None,
		details:             Some(details),
		duration_ms:         None,
		usage:               None,
	}
}

/// Build the `eval` [`ToolExecution`] from settled output, shared by the
/// shell path and the kernel port so both report identical content rules
/// and details (`language`/`stateless`/`exit_code`/`timed_out`).
async fn execution_from_output(
	combined: String,
	exit_code: Option<i32>,
	timed_out: bool,
	truncated_flag: bool,
	timeout: Duration,
	max: usize,
	stateless: bool,
	store: (&dyn crate::ports::ArtifactStore, &str, crate::ports::CancelSignal),
) -> ToolExecution {
	let (mut content, truncated) = crate::output_sink::bound_output(
		&combined,
		&crate::output_sink::OutputLimits::from_budget(max),
		store.0,
		store.1,
		store.2,
		true,
	)
	.await;
	// OMP eval.ts append rules: a nonzero exit appends
	// `\n\nCommand exited with code {n}` to real output, or
	// stands alone when there is none (no "(no output)"
	// placeholder); timeouts append the bracketed line.
	if timed_out {
		let notice = command_timeout_notice(Some(timeout));
		if content.is_empty() {
			content = notice;
		} else {
			content.push_str("\n\n");
			content.push_str(&notice);
		}
	} else if let Some(code) = exit_code {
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
	let details = to_value(&EvalDetails {
		language: Some("py".to_string()),
		stateless: Some(stateless),
		persistent: (!stateless).then_some(true),
		exit_code,
		timed_out: timed_out.then_some(true),
		..EvalDetails::default()
	});
	let mut execution = ToolExecution {
		ok:                  true,
		content:             Some(content),
		error:               None,
		truncated:           truncated || truncated_flag,
		external_content:    false,
		edit_context_before: None,
		edit_context_after:  None,
		details:             Some(details),
		duration_ms:         None,
		usage:               None,
	};
	if timed_out {
		execution.ok = false;
		execution.error = Some(ApiError::new(ErrorCode::Timeout, "eval timed out"));
	} else if exit_code != Some(0) {
		execution.ok = false;
		execution.error =
			Some(ApiError::new(ErrorCode::CommandFailed, format!("eval exited with {exit_code:?}")));
	}
	execution
}

#[cfg(test)]
mod tests {
	use std::{
		path::{Path, PathBuf},
		sync::{Arc, Mutex},
	};

	use async_trait::async_trait;

	use super::*;
	use crate::ports::{
		AstGrepOutput, CancelSignal, EvalKernelOutcome, EvalKernelPort, FileSearch, GlobOutput,
		GrepOutput, GrepRequest, Shell, ShellOutput, ToolLimits, Workspace,
	};

	struct FakeWorkspace {
		root:        Option<PathBuf>,
		guest_mount: Option<String>,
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

		fn guest_mount(&self) -> Option<&str> {
			self.guest_mount.as_deref()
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

	#[derive(Debug, Clone)]
	struct Recorded {
		code:       String,
		session_id: String,
		reset:      bool,
		timeout_ms: u64,
		cwd:        PathBuf,
	}

	struct FakePort {
		recorded: Arc<Mutex<Vec<Recorded>>>,
		respond:  Result<EvalKernelOutcome, (ErrorCode, String)>,
	}

	#[async_trait]
	impl EvalKernelPort for FakePort {
		async fn eval_python(&self, request: EvalKernelRequest) -> Result<EvalKernelOutcome> {
			self.recorded.lock().expect("recorded").push(Recorded {
				code:       request.code.clone(),
				session_id: request.session_id.clone(),
				reset:      request.reset,
				timeout_ms: request.timeout_ms,
				cwd:        request.cwd.clone(),
			});
			match &self.respond {
				Ok(outcome) => Ok(outcome.clone()),
				Err((code, message)) => Err(ApiError::new(code.clone(), message.clone())),
			}
		}
	}

	fn test_ctx(
		port: Option<Arc<dyn EvalKernelPort>>,
	) -> (ToolContext<'static>, tokio::sync::watch::Sender<bool>) {
		let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		let mut ctx = ToolContext::new(
			Arc::new(FakeWorkspace { root: Some(PathBuf::from("/ws")), guest_mount: None }),
			Arc::new(FakeFileSearch),
			cancel_rx,
			ToolLimits::new(4096, 1_048_576),
		);
		ctx.session_id = "sess-1".to_string();
		ctx.eval_kernel = port;
		(ctx, cancel_tx)
	}

	fn outcome(output: &str, exit_code: Option<i32>, persistent: bool) -> EvalKernelOutcome {
		EvalKernelOutcome {
			output: output.to_string(),
			exit_code,
			timed_out: false,
			cancelled: false,
			truncated: false,
			persistent,
		}
	}

	#[tokio::test]
	async fn port_receives_request_and_maps_success() {
		let recorded = Arc::new(Mutex::new(Vec::new()));
		let port: Arc<dyn EvalKernelPort> = Arc::new(FakePort {
			recorded: Arc::clone(&recorded),
			respond:  Ok(outcome("42\n", Some(0), false)),
		});
		let (ctx, _cancel_tx) = test_ctx(Some(port));
		let execution = EvalTool
			.execute(&ctx, json!({"language": "py", "code": "print(42)", "reset": true, "timeout": 7}))
			.await
			.expect("kernel execution");
		assert!(execution.ok);
		assert_eq!(execution.content.as_deref(), Some("42\n"));
		let details = execution.details.expect("details");
		assert_eq!(details["language"], "py");
		assert_eq!(details["stateless"], true);
		assert_eq!(details["exit_code"], 0);
		let recorded = recorded.lock().expect("recorded");
		assert_eq!(recorded.len(), 1);
		assert_eq!(recorded[0].code, "print(42)");
		assert_eq!(recorded[0].session_id, "sess-1");
		assert!(recorded[0].reset);
		assert_eq!(recorded[0].timeout_ms, 7_000);
		assert_eq!(recorded[0].cwd, PathBuf::from("/ws"));
	}

	#[tokio::test]
	async fn port_error_exit_and_persistent_details() {
		let port: Arc<dyn EvalKernelPort> = Arc::new(FakePort {
			recorded: Arc::new(Mutex::new(Vec::new())),
			respond:  Ok(outcome("boom\n", Some(1), true)),
		});
		let (ctx, _cancel_tx) = test_ctx(Some(port));
		let execution = EvalTool
			.execute(&ctx, json!({"language": "py", "code": "raise SystemExit(1)"}))
			.await
			.expect("kernel execution");
		assert!(!execution.ok);
		assert_eq!(execution.error.expect("error").code, ErrorCode::CommandFailed);
		assert_eq!(execution.content.as_deref(), Some("boom\n\n\nCommand exited with code 1"));
		let details = execution.details.expect("details");
		assert_eq!(details["stateless"], false);
		assert_eq!(details["persistent"], true);
		assert_eq!(details["exit_code"], 1);
	}

	#[tokio::test]
	async fn port_cancelled_outcome_preserves_partial_output() {
		let mut cancelled = outcome("partial line\n", None, true);
		cancelled.cancelled = true;
		cancelled.truncated = true;
		let port: Arc<dyn EvalKernelPort> =
			Arc::new(FakePort { recorded: Arc::new(Mutex::new(Vec::new())), respond: Ok(cancelled) });
		let (ctx, _cancel_tx) = test_ctx(Some(port));
		let execution = EvalTool
			.execute(&ctx, json!({"language": "py", "code": "print('partial line')"}))
			.await
			.expect("cancelled execution");
		assert!(!execution.ok);
		assert_eq!(execution.error.expect("error").code, ErrorCode::Cancelled);
		assert_eq!(execution.content.as_deref(), Some("partial line\n[Command cancelled]"));
		assert!(execution.truncated);
		let details = execution.details.expect("details");
		assert_eq!(details["cancelled"], true);
		assert_eq!(details["stateless"], false);
		assert_eq!(details["persistent"], true);
	}

	#[tokio::test]
	async fn no_port_uses_shell_path() {
		let (ctx, _cancel_tx) = test_ctx(None);
		let error = EvalTool
			.execute(&ctx, json!({"language": "py", "code": "print(1)"}))
			.await
			.expect_err("unavailable shell");
		// UnavailableShell proves the legacy shell path ran.
		assert_eq!(error.code, ErrorCode::Unavailable);
	}

	#[tokio::test]
	async fn not_found_port_falls_back_to_shell() {
		let port: Arc<dyn EvalKernelPort> = Arc::new(FakePort {
			recorded: Arc::new(Mutex::new(Vec::new())),
			respond:  Err((
				ErrorCode::NotFound,
				"bundled python3 unavailable in this build".to_string(),
			)),
		});
		let (ctx, _cancel_tx) = test_ctx(Some(port));
		let error = EvalTool
			.execute(&ctx, json!({"language": "py", "code": "print(1)"}))
			.await
			.expect_err("falls back to shell");
		assert_eq!(error.code, ErrorCode::Unavailable);
	}

	#[tokio::test]
	async fn guest_mount_forbids_shell_fallback_when_kernel_unavailable() {
		let port: Arc<dyn EvalKernelPort> = Arc::new(FakePort {
			recorded: Arc::new(Mutex::new(Vec::new())),
			respond:  Err((
				ErrorCode::NotFound,
				"bundled python3 unavailable in this build".to_string(),
			)),
		});
		let (mut ctx, _cancel_tx) = test_ctx(Some(port));
		ctx.workspace = Arc::new(FakeWorkspace {
			root:        Some(PathBuf::from("/ws")),
			guest_mount: Some("/workspace".to_string()),
		});
		let err = EvalTool
			.execute(&ctx, json!({"language": "py", "code": "print(1)"}))
			.await
			.expect_err("guest_mount must forbid shell fallback");
		assert_eq!(err.code, ErrorCode::NotFound);

		let (mut ctx_no_port, _) = test_ctx(None);
		ctx_no_port.workspace = Arc::new(FakeWorkspace {
			root:        Some(PathBuf::from("/ws")),
			guest_mount: Some("/workspace".to_string()),
		});
		let err = EvalTool
			.execute(&ctx_no_port, json!({"language": "py", "code": "print(1)"}))
			.await
			.expect_err("guest_mount without eval kernel must fail");
		assert_eq!(err.code, ErrorCode::Unavailable);
	}

	#[tokio::test]
	async fn other_port_errors_propagate() {
		let port: Arc<dyn EvalKernelPort> = Arc::new(FakePort {
			recorded: Arc::new(Mutex::new(Vec::new())),
			respond:  Err((ErrorCode::Internal, "kernel boom".to_string())),
		});
		let (ctx, _cancel_tx) = test_ctx(Some(port));
		let error = EvalTool
			.execute(&ctx, json!({"language": "py", "code": "print(1)"}))
			.await
			.expect_err("port error");
		assert_eq!(error.code, ErrorCode::Internal);
	}

	#[tokio::test]
	async fn cancelled_shell_preserves_partial_output() {
		let unavailable = crate::ports::UnavailableArtifactStore;
		let store = || {
			(
				&unavailable as &dyn crate::ports::ArtifactStore,
				"s-test",
				tokio::sync::watch::channel(false).1,
			)
		};
		let output = ShellOutput {
			stdout:    "partial line\n".to_string(),
			stderr:    String::new(),
			exit_code: None,
			truncated: true,
			timed_out: false,
			cancelled: true,
		};
		let execution = cancelled_execution(&output, 4096, true, store()).await;
		assert!(!execution.ok);
		assert_eq!(execution.error.expect("error").code, ErrorCode::Cancelled);
		assert_eq!(execution.content.as_deref(), Some("partial line\n[Command cancelled]"));
		assert!(execution.truncated);
		let details = execution.details.expect("details");
		assert_eq!(details["cancelled"], true);

		let empty = ShellOutput {
			stdout:    String::new(),
			stderr:    String::new(),
			exit_code: None,
			truncated: false,
			timed_out: false,
			cancelled: true,
		};
		let execution = cancelled_execution(&empty, 4096, true, store()).await;
		assert_eq!(execution.content.as_deref(), Some("[Command cancelled]"));
	}

	#[tokio::test]
	async fn output_builder_timeout_and_empty_rules() {
		let unavailable = crate::ports::UnavailableArtifactStore;
		let store = || {
			(
				&unavailable as &dyn crate::ports::ArtifactStore,
				"s-test",
				tokio::sync::watch::channel(false).1,
			)
		};
		let execution = execution_from_output(
			String::new(),
			None,
			true,
			false,
			Duration::from_secs(5),
			4096,
			true,
			store(),
		)
		.await;
		assert!(!execution.ok);
		assert_eq!(execution.error.expect("error").code, ErrorCode::Timeout);
		assert_eq!(execution.content.as_deref(), Some("[Command timed out after 5 seconds]"));
		let details = execution.details.expect("details");
		assert_eq!(details["timed_out"], true);
		assert!(details.get("exit_code").is_none());

		let execution = execution_from_output(
			String::new(),
			Some(0),
			false,
			false,
			Duration::ZERO,
			4096,
			true,
			store(),
		)
		.await;
		assert!(execution.ok);
		assert_eq!(execution.content.as_deref(), Some("(no output)"));

		let execution = execution_from_output(
			String::new(),
			Some(127),
			false,
			false,
			Duration::ZERO,
			4096,
			true,
			store(),
		)
		.await;
		assert_eq!(
			execution.content.as_deref(),
			Some("Command exited with code 127\nbundled python3 unavailable in this build")
		);
	}

	struct RecordingShell {
		commands: Arc<Mutex<Vec<String>>>,
	}

	#[async_trait]
	impl Shell for RecordingShell {
		async fn exec(
			&self,
			command: &str,
			_timeout: Option<Duration>,
			_cancel: CancelSignal,
		) -> Result<ShellOutput> {
			self
				.commands
				.lock()
				.expect("commands")
				.push(command.to_string());
			Ok(ShellOutput {
				stdout:    "boom\n".to_string(),
				stderr:    String::new(),
				exit_code: Some(3),
				truncated: false,
				timed_out: false,
				cancelled: false,
			})
		}
	}

	#[test]
	fn schema_documents_actual_timeout_default() {
		let schema = EvalTool.schema();
		let description = schema["properties"]["timeout"]["description"]
			.as_str()
			.expect("timeout description");
		assert!(description.contains("default 30"), "{description}");
		assert!(!description.contains("default 120"), "{description}");
	}

	#[tokio::test]
	async fn shell_fallback_command_has_no_exit_wrapper_and_maps_exit_code() {
		let commands = Arc::new(Mutex::new(Vec::new()));
		let (mut ctx, _cancel_tx) = test_ctx(None);
		ctx.shell = Arc::new(RecordingShell { commands: Arc::clone(&commands) });
		let execution = EvalTool
			.execute(&ctx, json!({"language": "py", "code": "raise SystemExit(3)"}))
			.await
			.expect("shell execution");
		assert!(!execution.ok);
		let details = execution.details.expect("details");
		assert_eq!(details["exit_code"], 3);
		let commands = commands.lock().expect("commands");
		assert_eq!(commands.len(), 1);
		assert!(commands[0].starts_with("command python3 -u "), "{}", commands[0]);
		assert!(
			!commands[0].contains("exit"),
			"persistent shell must not be exited: {}",
			commands[0]
		);
		assert!(!commands[0].contains("__ec"), "{}", commands[0]);
	}
}
