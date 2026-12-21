use std::{
	collections::HashMap,
	path::PathBuf,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
};

use async_trait::async_trait;
use mini_agent::{
	ApiError, CancelSignal, ErrorCode, Result, Shell, ShellOutput, is_cancelled, wait_cancelled,
};
use pi_shell::{
	ShellOptions, ShellRunOptions,
	cancel::{AbortReason, CancelToken},
};

const MIN_TIMEOUT_MS: u64 = 1;

/// Thin persistent-shell adapter over `pi_shell::Shell` (brush from OMP/Aragent).
///
/// One instance owns one persistent session for one workspace: `cd`, exported
/// variables, and shell functions survive between calls. Ambient environment is
/// filtered by `pi-shell` to platform essentials; we add only explicit session
/// values (`HOME`/`TMPDIR` inside the workspace), so API keys and other host
/// secrets never leak into the shell.
pub struct PiShellAdapter {
	shell: Arc<pi_shell::Shell>,
	workspace: PathBuf,
	timeout_ms: u32,
	max_output_bytes: usize,
	initialized: AtomicBool,
}

impl PiShellAdapter {
	pub fn new(workspace: PathBuf, timeout_ms: u64, max_output_bytes: usize) -> Result<Self> {
		std::fs::create_dir_all(&workspace).map_err(io_error)?;
		let workspace = std::fs::canonicalize(&workspace).map_err(io_error)?;
		let tmp_dir = workspace.join(".mini-tmp");
		std::fs::create_dir_all(&tmp_dir).map_err(io_error)?;

		let mut session_env = HashMap::new();
		session_env.insert("HOME".to_string(), workspace.to_string_lossy().into_owned());
		session_env.insert("TMPDIR".to_string(), tmp_dir.to_string_lossy().into_owned());

		let shell = pi_shell::Shell::new(Some(ShellOptions {
			session_env: Some(session_env),
			snapshot_path: None,
			minimizer: None,
		}));
		let timeout_ms = u32::try_from(timeout_ms.max(MIN_TIMEOUT_MS)).unwrap_or(u32::MAX);
		Ok(Self {
			shell: Arc::new(shell),
			workspace,
			timeout_ms,
			max_output_bytes: max_output_bytes.max(1),
			initialized: AtomicBool::new(false),
		})
	}

	#[must_use]
	pub fn workspace(&self) -> &std::path::Path {
		&self.workspace
	}
}

#[async_trait]
impl Shell for PiShellAdapter {
	async fn exec(&self, command: &str, cancel: CancelSignal) -> Result<ShellOutput> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}

		// Pin cwd to the workspace until a command completes cleanly. A fresh
		// session or one reset by cancel/timeout/exit may still have the host
		// default cwd, so rely on adapter-local state rather than a snapshot.
		let cwd = (!self.initialized.load(Ordering::SeqCst))
			.then(|| self.workspace.to_string_lossy().into_owned());

		// Bounded sink: the collector drains every chunk (backpressuring the
		// child instead of buffering unboundedly) and keeps only the capped
		// tail in memory.
		let (tx, rx) = flume::bounded::<String>(64);
		let cap = self.max_output_bytes;
		let drain = tokio::spawn(async move {
			let mut sink = BoundedText::new(cap);
			while let Ok(chunk) = rx.recv_async().await {
				sink.push(&chunk);
			}
			sink
		});

		let mut cancel_token = CancelToken::new(Some(self.timeout_ms));
		let abort_token = cancel_token.emplace_abort_token();
		let mut cancel_watch = cancel;
		let watcher = tokio::spawn(async move {
			wait_cancelled(&mut cancel_watch).await;
			abort_token.abort(AbortReason::Signal);
		});

		let options = ShellRunOptions {
			command: command.to_string(),
			cwd,
			env: None,
			timeout_ms: Some(self.timeout_ms),
		};
		let outcome = self.shell.run(options, Some(tx), cancel_token).await;
		watcher.abort();

		let bounded = match drain.await {
			Ok(bounded) => bounded,
			Err(error) => {
				self.initialized.store(false, Ordering::SeqCst);
				return Err(ApiError::internal(format!("shell output collector failed: {error}")));
			},
		};
		let result = match outcome {
			Ok(result) => result,
			Err(error) => {
				self.initialized.store(false, Ordering::SeqCst);
				let message = error.to_string();
				return Err(if message.contains("Shell execution task failed") {
					ApiError::internal(format!("shell execution failed: {message}"))
				} else {
					ApiError::new(ErrorCode::CommandFailed, format!("shell command failed: {message}"))
				});
			},
		};
		if result.cancelled {
			self.initialized.store(false, Ordering::SeqCst);
			return Err(ApiError::cancelled());
		}
		let mut stdout = String::from_utf8_lossy(&stdout_bytes).into_owned();
		let mut stderr = String::from_utf8_lossy(&stderr_bytes).into_owned();
		let mut truncated = stdout_truncated || stderr_truncated;
		let limit = self.max_output_bytes;
		if stdout.len().saturating_add(stderr.len()) > limit {
			let stdout_len = stdout.len().min(limit);
			truncate_to_char_boundary(&mut stdout, stdout_len);
			let remaining = limit.saturating_sub(stdout.len());
			truncate_to_char_boundary(&mut stderr, remaining);
			truncated = true;
		}
		Ok(ShellOutput { stdout, stderr, exit_code, truncated, timed_out })
	}
}

fn io_error(error: std::io::Error) -> ApiError {
	ApiError::internal(format!("shell error: {error}"))
}

/// Rolling string buffer that keeps the TAIL of long output past `cap`.
/// Adapted from `crates/pi-agent/src/tools/mod.rs` (`BoundedText`).
struct BoundedText {
	text: String,
	dropped: usize,
	cap: usize,
}

impl BoundedText {
	fn new(cap: usize) -> Self {
		Self { text: String::with_capacity(cap.min(8 * 1024)), dropped: 0, cap }
	}

	fn push(&mut self, chunk: &str) {
		if chunk.is_empty() {
			return;
		}
		self.text.push_str(chunk);
		if self.text.len() <= self.cap {
			return;
		}
		let overflow = self.text.len() - self.cap;
		let cut = ceil_char_boundary(&self.text, overflow);
		self.dropped = self.dropped.saturating_add(cut);
		self.text.drain(..cut);
	}
}

fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
	if index >= text.len() {
		return text.len();
	}
	while index < text.len() && !text.is_char_boundary(index) {
		index += 1;
	}
	index
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::Duration;
	use tokio::sync::watch;

	fn temp_workspace() -> PathBuf {
		std::env::temp_dir().join(format!("mini-shell-{}", mini_agent::unique_id("t")))
	}

	#[tokio::test]
	async fn persistent_cd_and_export_survive_across_calls() {
		let workspace = temp_workspace();
		std::fs::create_dir_all(workspace.join("sub")).expect("sub dir");
		let shell = PiShellAdapter::new(workspace.clone(), 10_000, 65_536).expect("shell");
		let (_tx, rx) = watch::channel(false);

		let first = shell
			.exec("cd sub && export MINI_SHELL_VALUE=persisted", rx.clone())
			.await
			.expect("first");
		assert_eq!(first.exit_code, Some(0));

		let second = shell
			.exec("pwd; printf '%s' \"$MINI_SHELL_VALUE\"", rx)
			.await
			.expect("second");
		assert_eq!(second.exit_code, Some(0));
		assert!(second.stdout.contains("/sub"), "cwd persisted: {}", second.stdout);
		assert!(second.stdout.contains("persisted"), "export persisted: {}", second.stdout);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn timeout_is_reported_without_hanging() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 200, 1024).expect("shell");
		let (_tx, rx) = watch::channel(false);
		let output = shell.exec("sleep 30", rx).await.expect("output");
		assert!(output.timed_out);
		assert_eq!(output.exit_code, None);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn cancellation_maps_to_cancelled_error() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 30_000, 1024).expect("shell");
		let (tx, rx) = watch::channel(false);
		let handle = tokio::spawn(async move { shell.exec("sleep 30", rx).await });
		tokio::time::sleep(Duration::from_millis(50)).await;
		let _ = tx.send(true);
		let result = handle.await.expect("join");
		assert_eq!(result.expect_err("cancelled").code, ErrorCode::Cancelled);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn first_call_and_post_timeout_pin_workspace_cwd() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 500, 1024).expect("shell");
		let canonical = std::fs::canonicalize(&workspace).expect("canonical");
		let expected = canonical.to_string_lossy().into_owned();
		let (_tx, rx) = watch::channel(false);

		let first = shell.exec("pwd", rx.clone()).await.expect("pwd");
		assert_eq!(first.stdout.trim(), expected);

		let timed_out = shell.exec("sleep 30", rx.clone()).await.expect("timeout");
		assert!(timed_out.timed_out);

		let after = shell.exec("pwd", rx).await.expect("pwd after timeout");
		assert_eq!(after.stdout.trim(), expected);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn output_is_bounded_to_tail() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 10_000, 16).expect("shell");
		let (_tx, rx) = watch::channel(false);
		let output = shell
			.exec("printf '0123456789abcdefghij'", rx)
			.await
			.expect("output");
		assert_eq!(output.exit_code, Some(0));
		assert!(output.truncated);
		assert!(output.stdout.len() < 128, "bounded output: {}", output.stdout.len());
		assert!(output.stdout.ends_with("ghij"), "keeps tail: {}", output.stdout);
		let _ = std::fs::remove_dir_all(workspace);
	}
}
