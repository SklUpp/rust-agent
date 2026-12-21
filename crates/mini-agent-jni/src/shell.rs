use std::{
	path::{Path, PathBuf},
	process::Stdio,
	sync::{
		Arc,
		atomic::{AtomicUsize, Ordering},
	},
	time::Duration,
};

use async_trait::async_trait;
use mini_agent::{
	ApiError, CancelSignal, ErrorCode, Result, Shell, ShellOutput, is_cancelled, wait_cancelled,
};
use tokio::{
	io::{AsyncRead, AsyncReadExt},
	process::Command,
};

const KILL_GRACE: Duration = Duration::from_millis(500);
const PIPE_GRACE: Duration = Duration::from_millis(250);

pub struct AndroidShell {
	sh_path: PathBuf,
	workspace: PathBuf,
	timeout: Duration,
	max_output_bytes: usize,
}

impl AndroidShell {
	pub fn new(workspace: PathBuf, timeout_ms: u64, max_output_bytes: usize) -> Result<Self> {
		Self::with_shell(
			default_shell_path(),
			workspace,
			Duration::from_millis(timeout_ms.max(1_000)),
			max_output_bytes.max(1),
		)
	}

	pub fn with_shell(
		sh_path: PathBuf,
		workspace: PathBuf,
		timeout: Duration,
		max_output_bytes: usize,
	) -> Result<Self> {
		std::fs::create_dir_all(&workspace).map_err(io_error)?;
		let workspace = std::fs::canonicalize(&workspace).map_err(io_error)?;
		if !sh_path.is_file() {
			return Err(ApiError::new(
				ErrorCode::UnsupportedCapability,
				"shell binary is not available",
			));
		}
		let tmp_dir = workspace.join(".mini-tmp");
		std::fs::create_dir_all(&tmp_dir).map_err(io_error)?;
		Ok(Self { sh_path, workspace, timeout, max_output_bytes: max_output_bytes.max(1) })
	}
}

fn default_shell_path() -> PathBuf {
	#[cfg(target_os = "android")]
	{
		PathBuf::from("/system/bin/sh")
	}
	#[cfg(not(target_os = "android"))]
	{
		PathBuf::from("/bin/sh")
	}
}

fn default_path_env() -> &'static str {
	#[cfg(target_os = "android")]
	{
		"/system/bin:/system/xbin:/vendor/bin"
	}
	#[cfg(not(target_os = "android"))]
	{
		"/usr/local/bin:/usr/bin:/bin"
	}
}

#[async_trait]
impl Shell for AndroidShell {
	async fn exec(&self, command: &str, cancel: CancelSignal) -> Result<ShellOutput> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let mut process = Command::new(&self.sh_path);
		process
			.arg("-c")
			.arg(command)
			.current_dir(&self.workspace)
			.env_clear()
			.env("PATH", default_path_env())
			.env("HOME", &self.workspace)
			.env("TMPDIR", self.workspace.join(".mini-tmp"))
			.stdin(Stdio::null())
			.stdout(Stdio::piped())
			.stderr(Stdio::piped())
			.kill_on_drop(true);
		#[cfg(unix)]
		{
			process.process_group(0);
		}
		let mut child = process.spawn().map_err(|error| {
			ApiError::new(ErrorCode::UnsupportedCapability, format!("cannot start shell: {error}"))
		})?;
		let pid = child.id().unwrap_or(0);
		let stdout = child.stdout.take();
		let stderr = child.stderr.take();
		let budget = Arc::new(AtomicUsize::new(self.max_output_bytes));
		let stdout_budget = Arc::clone(&budget);
		let stderr_budget = Arc::clone(&budget);
		let stdout_task = tokio::spawn(async move {
			match stdout {
				Some(pipe) => read_capped(pipe, stdout_budget).await,
				None => (Vec::new(), false),
			}
		});
		let stderr_task = tokio::spawn(async move {
			match stderr {
				Some(pipe) => read_capped(pipe, stderr_budget).await,
				None => (Vec::new(), false),
			}
		});

		let deadline = tokio::time::sleep(self.timeout);
		tokio::pin!(deadline);
		let mut cancel_watch = cancel;
		let mut cancelled = false;
		let wait_result = tokio::select! {
			result = child.wait() => Some(result),
			_ = &mut deadline => None,
			_ = wait_cancelled(&mut cancel_watch) => {
				cancelled = true;
				None
			},
		};
		let mut timed_out = false;
		let mut wait_error = None;
		let exit_code = match wait_result {
			Some(Ok(status)) => status.code(),
			Some(Err(error)) => {
				wait_error = Some(error);
				kill_group(pid);
				let _ = tokio::time::timeout(KILL_GRACE, child.wait()).await;
				None
			},
			None => {
				if !cancelled {
					timed_out = true;
				}
				kill_group(pid);
				let _ = tokio::time::timeout(KILL_GRACE, child.wait()).await;
				None
			},
		};
		let mut stdout_task = stdout_task;
		let mut stderr_task = stderr_task;
		let (stdout_wait, stderr_wait) = tokio::join!(
			tokio::time::timeout(PIPE_GRACE, &mut stdout_task),
			tokio::time::timeout(PIPE_GRACE, &mut stderr_task),
		);
		let mut reader_timed_out = false;
		let (stdout_bytes, stdout_truncated) = match stdout_wait {
			Ok(Ok(output)) => output,
			_ => {
				reader_timed_out = true;
				stdout_task.abort();
				(Vec::new(), false)
			},
		};
		let (stderr_bytes, stderr_truncated) = match stderr_wait {
			Ok(Ok(output)) => output,
			_ => {
				reader_timed_out = true;
				stderr_task.abort();
				(Vec::new(), false)
			},
		};
		if reader_timed_out {
			kill_group(pid);
		}
		if let Some(error) = wait_error {
			return Err(io_error(error));
		}
		if cancelled {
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

fn truncate_to_char_boundary(text: &mut String, max_bytes: usize) {
	if text.len() <= max_bytes {
		return;
	}
	let mut end = max_bytes;
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	text.truncate(end);
}

async fn read_capped<R: AsyncRead + Unpin>(
	mut reader: R,
	budget: Arc<AtomicUsize>,
) -> (Vec<u8>, bool) {
	let mut output = Vec::new();
	let mut buffer = [0u8; 8192];
	let mut truncated = false;
	loop {
		match reader.read(&mut buffer).await {
			Ok(0) | Err(_) => break,
			Ok(read) => {
				let take = reserve_budget(&budget, read);
				if take > 0 {
					output.extend_from_slice(&buffer[..take]);
				}
				if take < read {
					truncated = true;
				}
			},
		}
	}
	(output, truncated)
}

fn reserve_budget(budget: &AtomicUsize, want: usize) -> usize {
	let mut current = budget.load(Ordering::Acquire);
	loop {
		if current == 0 {
			return 0;
		}
		let take = current.min(want);
		match budget.compare_exchange_weak(
			current,
			current - take,
			Ordering::AcqRel,
			Ordering::Acquire,
		) {
			Ok(_) => return take,
			Err(actual) => current = actual,
		}
	}
}

#[cfg(unix)]
fn kill_group(pid: u32) {
	if pid == 0 {
		return;
	}
	let Ok(pid) = i32::try_from(pid) else {
		return;
	};
	// SAFETY: `process_group(0)` places the child in a group whose pgid is its
	// pid; negative pid targets only that group.
	unsafe {
		let _ = libc::kill(-pid, libc::SIGKILL);
	}
}

#[cfg(not(unix))]
fn kill_group(_pid: u32) {}

fn io_error(error: std::io::Error) -> ApiError {
	ApiError::internal(format!("shell error: {error}"))
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::sync::watch;

	#[tokio::test]
	async fn captures_output_and_bounds_it() {
		let workspace =
			std::env::temp_dir().join(format!("mini-shell-{}", mini_agent::unique_id("t")));
		let shell = AndroidShell::with_shell(
			PathBuf::from("/bin/sh"),
			workspace.clone(),
			Duration::from_secs(5),
			16,
		)
		.expect("shell");
		let (_tx, rx) = watch::channel(false);
		let output = shell
			.exec("printf '0123456789abcdefghij'", rx)
			.await
			.expect("output");
		assert_eq!(output.exit_code, Some(0));
		assert!(output.truncated);
		assert!(output.stdout.len() <= 16);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn output_cap_is_total_across_stdout_and_stderr() {
		let workspace =
			std::env::temp_dir().join(format!("mini-shell-{}", mini_agent::unique_id("t")));
		let shell = AndroidShell::with_shell(
			PathBuf::from("/bin/sh"),
			workspace.clone(),
			Duration::from_secs(5),
			16,
		)
		.expect("shell");
		let (_tx, rx) = watch::channel(false);
		let output = shell
			.exec("printf '1234567890'; printf 'abcdefghij' >&2", rx)
			.await
			.expect("output");
		assert!(output.truncated);
		assert!(output.stdout.len() + output.stderr.len() <= 16);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn cancel_kills_the_process() {
		let workspace =
			std::env::temp_dir().join(format!("mini-shell-{}", mini_agent::unique_id("t")));
		let shell = AndroidShell::with_shell(
			PathBuf::from("/bin/sh"),
			workspace.clone(),
			Duration::from_secs(30),
			1024,
		)
		.expect("shell");
		let (tx, rx) = watch::channel(false);
		let handle = tokio::spawn(async move { shell.exec("sleep 30", rx).await });
		tokio::time::sleep(Duration::from_millis(50)).await;
		let _ = tx.send(true);
		let result = handle.await.expect("join");
		assert_eq!(result.expect_err("cancelled").code, ErrorCode::Cancelled);
		let _ = std::fs::remove_dir_all(workspace);
	}
}
