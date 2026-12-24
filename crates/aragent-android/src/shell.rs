use std::{
	collections::{HashMap, VecDeque},
	path::PathBuf,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
};

use crate::io_error;
use crate::paths::{ContainError, ContainedRoot};
use aragent_engine::{
	ApiError, CancelSignal, ErrorCode, Result, Shell, ShellOutput, ShellProgressCallback,
	is_cancelled, wait_cancelled,
};
use async_trait::async_trait;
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
/// values (`HOME`/`TMPDIR` inside the workspace, plus the bundled-Python
/// `PYTHONHOME`/`PYTHONPATH`/`LD_LIBRARY_PATH` when the host provisioned them
/// — see `PythonProvisioning` in the agent app), so API keys and other host
/// secrets never leak into the shell.
pub struct PiShellAdapter {
	shell: Arc<pi_shell::Shell>,
	contained: ContainedRoot,
	timeout_ms: u32,
	max_output_bytes: usize,
	initialized: AtomicBool,
}

impl PiShellAdapter {
	pub fn new(workspace: PathBuf, timeout_ms: u64, max_output_bytes: usize) -> Result<Self> {
		std::fs::create_dir_all(&workspace).map_err(io_error)?;
		let contained = ContainedRoot::new(&workspace).map_err(io_error)?;
		let workspace_root = contained.root().to_path_buf();
		let tmp_dir = workspace_root.join(".aragent-tmp");
		std::fs::create_dir_all(&tmp_dir).map_err(io_error)?;

		let mut session_env = HashMap::new();
		session_env.insert("HOME".to_string(), workspace_root.to_string_lossy().into_owned());
		session_env.insert("TMPDIR".to_string(), tmp_dir.to_string_lossy().into_owned());
		// Bundled-Python env provisioned by the host (`Os.setenv` in the agent
		// app) is filtered out by pi-shell's ambient allowlist; forward it
		// explicitly so spawned `python3` finds its stdlib and libraries.
		// PATH (with the app-private bin dir) is already allowlisted.
		for key in ["PYTHONHOME", "PYTHONPATH", "LD_LIBRARY_PATH"] {
			if let Ok(value) = std::env::var(key) {
				if !value.is_empty() {
					session_env.insert(key.to_string(), value);
				}
			}
		}

		let shell = pi_shell::Shell::new(Some(ShellOptions {
			session_env: Some(session_env),
			snapshot_path: None,
			minimizer: None,
		}));
		let timeout_ms = u32::try_from(timeout_ms.max(MIN_TIMEOUT_MS)).unwrap_or(u32::MAX);
		Ok(Self {
			shell: Arc::new(shell),
			contained,
			timeout_ms,
			max_output_bytes: max_output_bytes.max(1),
			initialized: AtomicBool::new(false),
		})
	}

	/// Resolve a `bash` `cwd` argument against the contained workspace
	/// root (see `ContainedRoot::resolve_cwd`); escapes are rejected.
	pub fn resolve_cwd(&self, cwd: &str) -> Result<PathBuf> {
		self
			.contained
			.resolve_cwd(cwd)
			.map_err(ContainError::into_api_error)
	}
}

/// Extract the cwd from the engine's subshell wrapping
/// `(cd -- '<cwd>' && <command>\n)` (`bash_command_with_cwd` +
/// POSIX single-quoting, where a literal `'` encodes as `'\''`).
/// Returns `None` for any command not in exactly that form.
fn parse_wrapped_cwd(command: &str) -> Option<String> {
	let mut rest = command.strip_prefix("(cd -- ")?.strip_prefix('\'')?;
	let mut cwd = String::new();
	loop {
		if let Some(stripped) = rest.strip_prefix("'\\''") {
			cwd.push('\'');
			rest = stripped;
		} else if let Some(stripped) = rest.strip_prefix('\'') {
			return stripped.starts_with(" && ").then_some(cwd);
		} else {
			let ch = rest.chars().next()?;
			cwd.push(ch);
			rest = &rest[ch.len_utf8()..];
		}
	}
}

#[async_trait]
impl Shell for PiShellAdapter {
	async fn exec(
		&self,
		command: &str,
		timeout: Option<std::time::Duration>,
		cancel: CancelSignal,
	) -> Result<ShellOutput> {
		self
			.exec_with_progress(command, timeout, cancel, None)
			.await
	}

	/// pi-shell already streams every chunk to the drain task below via
	/// its `on_chunk` sender (crates/pi-shell/src/shell.rs:277; live
	/// delivery proven by crates/pi-shell/tests/streaming_smoke.rs) —
	/// the previous buffered `exec` drained those chunks into the
	/// bounded tail but never forwarded them, so no live update could
	/// reach the host. Forwarding each chunk here (the engine
	/// coalesces before emitting `tool.update`) closes that gap with
	/// no buffering change: final output still comes from the same
	/// capped tail.
	async fn exec_with_progress(
		&self,
		command: &str,
		timeout: Option<std::time::Duration>,
		cancel: CancelSignal,
		on_progress: Option<ShellProgressCallback>,
	) -> Result<ShellOutput> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}

		// Engine `bash` cwd arrives pre-wrapped by `bash_command_with_cwd`
		// (`(cd -- '<cwd>' && <command>)`; absolute cwds were passed
		// through as-is). Clamp that cwd argument here, at the android
		// shell that owns the workspace root: an absolute cwd outside the
		// root (or a relative one escaping it) is rejected before anything
		// runs, matching workspace read semantics — never a silent
		// fallback to the root. Plain commands (including a literal
		// `cd …` in command text) are untouched: this gates the `cwd`
		// argument form only, it does not sandbox the persistent shell.
		if let Some(cwd) = parse_wrapped_cwd(command) {
			self
				.contained
				.resolve_cwd(&cwd)
				.map_err(ContainError::into_api_error)?;
		}

		// Pin cwd to the workspace until a command completes cleanly. A fresh
		// session or one reset by cancel/timeout/exit may still have the host
		// default cwd, so rely on adapter-local state rather than a snapshot.
		let cwd = (!self.initialized.load(Ordering::SeqCst))
			.then(|| self.contained.root().to_string_lossy().into_owned());

		// Bounded sink: the collector drains every chunk (backpressuring the
		// child instead of buffering unboundedly) and keeps only the capped
		// tail in memory.
		let (tx, rx) = flume::bounded::<String>(64);
		let cap = self.max_output_bytes;
		let drain = tokio::spawn(async move {
			let mut sink = BoundedText::new(cap);
			while let Ok(chunk) = rx.recv_async().await {
				sink.push(&chunk);
				if let Some(on_progress) = &on_progress {
					on_progress(chunk);
				}
			}
			sink
		});

		let timeout_ms = match timeout {
			None => self.timeout_ms,
			Some(duration) if duration.is_zero() => u32::MAX,
			Some(duration) => u32::try_from(duration.as_millis())
				.unwrap_or(u32::MAX)
				.max(MIN_TIMEOUT_MS as u32),
		};
		let mut cancel_token = CancelToken::new(Some(timeout_ms));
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
			timeout_ms: Some(timeout_ms),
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
		self
			.initialized
			.store(!result.timed_out && !result.session_reset, Ordering::SeqCst);
		let truncated = bounded.dropped > 0;
		let stdout = bounded.finish();
		Ok(ShellOutput {
			stdout,
			stderr: String::new(),
			exit_code: result.exit_code,
			truncated,
			timed_out: result.timed_out,
		})
	}
}

const BOUNDED_TEXT_CHUNK_BYTES: usize = 8 * 1024;

struct TextChunk {
	text: String,
	start: usize,
}

impl TextChunk {
	fn new(text: String) -> Self {
		Self { text, start: 0 }
	}

	fn len(&self) -> usize {
		self.text.len() - self.start
	}

	fn as_str(&self) -> &str {
		&self.text[self.start..]
	}

	fn drop_prefix(&mut self, cut: usize) {
		self.start += cut;
	}
}

/// Rolling string buffer that keeps the TAIL of long output past `cap`.
/// Adapted from `crates/pi-agent/src/tools/mod.rs` (`BoundedText`), using a
/// deque of bounded UTF-8 chunks so continuous pushes never shift the whole
/// retained tail.
struct BoundedText {
	chunks: VecDeque<TextChunk>,
	len: usize,
	dropped: usize,
	cap: usize,
}

impl BoundedText {
	fn new(cap: usize) -> Self {
		Self { chunks: VecDeque::new(), len: 0, dropped: 0, cap }
	}

	fn push(&mut self, chunk: &str) {
		if chunk.is_empty() {
			return;
		}
		let mut incoming = chunk;
		let mut overflow = self
			.len
			.saturating_add(incoming.len())
			.saturating_sub(self.cap);
		while overflow > 0 {
			if let Some(front_len) = self.chunks.front().map(|chunk| chunk.len()) {
				if overflow >= front_len {
					let removed = self.chunks.pop_front().map_or(0, |chunk| chunk.len());
					self.len -= removed;
					self.dropped = self.dropped.saturating_add(removed);
					overflow -= removed;
				} else {
					let cut = {
						let front = self.chunks.front_mut().expect("front chunk");
						let cut = ceil_char_boundary(front.as_str(), overflow);
						front.drop_prefix(cut);
						cut
					};
					self.len -= cut;
					self.dropped = self.dropped.saturating_add(cut);
					overflow = 0;
					if self.chunks.front().is_some_and(|front| front.len() == 0) {
						self.chunks.pop_front();
					}
				}
			} else if overflow >= incoming.len() {
				self.dropped = self.dropped.saturating_add(incoming.len());
				incoming = "";
				overflow = 0;
			} else {
				let cut = ceil_char_boundary(incoming, overflow);
				self.dropped = self.dropped.saturating_add(cut);
				incoming = &incoming[cut..];
				overflow = 0;
			}
		}
		while !incoming.is_empty() {
			let cut = if incoming.len() <= BOUNDED_TEXT_CHUNK_BYTES {
				incoming.len()
			} else {
				let cut = floor_char_boundary(incoming, BOUNDED_TEXT_CHUNK_BYTES);
				if cut == 0 {
					ceil_char_boundary(incoming, BOUNDED_TEXT_CHUNK_BYTES)
				} else {
					cut
				}
			};
			let part = &incoming[..cut];
			self.len += part.len();
			self.chunks.push_back(TextChunk::new(part.to_string()));
			incoming = &incoming[cut..];
		}
	}

	fn finish(mut self) -> String {
		if self.dropped == 0 {
			if self.chunks.len() <= 1 {
				return self
					.chunks
					.into_iter()
					.next()
					.map_or_else(String::new, |c| c.text);
			}
			let mut text = String::with_capacity(self.len);
			for chunk in self.chunks {
				text.push_str(chunk.as_str());
			}
			return text;
		}
		// Reserve the marker's own length inside `cap`: the returned text
		// (marker + retained tail) must fit `cap` so the engine's
		// head-truncation at the same cap cannot eat the output tail.
		// When truncating, the content budget is `cap - marker_len`;
		// dropping more front bytes can grow the marker (more digits),
		// so re-derive it until the retained tail fits.
		let prefix = loop {
			let marker =
				format!("[output truncated: {} earlier bytes dropped; showing tail]\n", self.dropped);
			let budget = self.cap.saturating_sub(marker.len());
			if self.len <= budget {
				break marker;
			}
			let mut excess = self.len - budget;
			while excess > 0 && !self.chunks.is_empty() {
				let front_len = self.chunks.front().expect("front chunk").len();
				if excess >= front_len {
					let removed = self.chunks.pop_front().map_or(0, |chunk| chunk.len());
					self.len -= removed;
					self.dropped = self.dropped.saturating_add(removed);
					excess -= removed;
				} else {
					let cut = {
						let front = self.chunks.front_mut().expect("front chunk");
						let cut = ceil_char_boundary(front.as_str(), excess);
						front.drop_prefix(cut);
						cut
					};
					self.len -= cut;
					self.dropped = self.dropped.saturating_add(cut);
					excess = excess.saturating_sub(cut);
					if self.chunks.front().is_some_and(|front| front.len() == 0) {
						self.chunks.pop_front();
					}
				}
			}
		};
		let mut text = String::with_capacity(prefix.len() + self.len);
		text.push_str(&prefix);
		for chunk in self.chunks {
			text.push_str(chunk.as_str());
		}
		text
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

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
	if index >= text.len() {
		return text.len();
	}
	while index > 0 && !text.is_char_boundary(index) {
		index -= 1;
	}
	index
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::Duration;
	use tokio::sync::watch;

	fn temp_workspace() -> PathBuf {
		std::env::temp_dir().join(format!("aragent-shell-{}", aragent_engine::unique_id("t")))
	}

	#[tokio::test]
	async fn persistent_cd_and_export_survive_across_calls() {
		let workspace = temp_workspace();
		std::fs::create_dir_all(workspace.join("sub")).expect("sub dir");
		let shell = PiShellAdapter::new(workspace.clone(), 10_000, 65_536).expect("shell");
		let (_tx, rx) = watch::channel(false);

		let first = shell
			.exec("cd sub && export ARAGENT_SHELL_VALUE=persisted", None, rx.clone())
			.await
			.expect("first");
		assert_eq!(first.exit_code, Some(0));

		let second = shell
			.exec("pwd; printf '%s' \"$ARAGENT_SHELL_VALUE\"", None, rx)
			.await
			.expect("second");
		assert_eq!(second.exit_code, Some(0));
		assert!(second.stdout.contains("/sub"), "cwd persisted: {}", second.stdout);
		assert!(second.stdout.contains("persisted"), "export persisted: {}", second.stdout);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn subshell_cwd_changes_dir_without_touching_session_cwd() {
		// The engine's bash `cwd` wrapping: `(cd -- <quoted> && <command>)`
		// must run in the target dir while the persistent session cwd
		// stays at the workspace root.
		let workspace = temp_workspace();
		std::fs::create_dir_all(workspace.join("sub")).expect("sub dir");
		let shell = PiShellAdapter::new(workspace.clone(), 10_000, 65_536).expect("shell");
		let canonical = std::fs::canonicalize(&workspace).expect("canonical");
		let (_tx, rx) = watch::channel(false);
		let sub = canonical.join("sub");
		let wrapped = format!("(cd -- '{}' && pwd)", sub.display());
		let inside = shell
			.exec(&wrapped, None, rx.clone())
			.await
			.expect("wrapped pwd");
		assert_eq!(inside.exit_code, Some(0), "wrapped: {wrapped} -> {}", inside.stdout);
		assert_eq!(inside.stdout.trim(), &*sub.to_string_lossy(), "runs in sub dir");
		let after = shell.exec("pwd", None, rx).await.expect("pwd after");
		assert_eq!(after.stdout.trim(), &*canonical.to_string_lossy(), "session cwd unchanged");
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn wrapped_cwd_outside_workspace_is_rejected() {
		let workspace = temp_workspace();
		let outside = temp_workspace();
		std::fs::create_dir_all(workspace.join("sub")).expect("sub dir");
		std::fs::create_dir_all(&outside).expect("outside dir");
		let shell = PiShellAdapter::new(workspace.clone(), 10_000, 65_536).expect("shell");
		let canonical_outside = std::fs::canonicalize(&outside).expect("canonical outside");
		let (_tx, rx) = watch::channel(false);
		// Absolute cwd outside the workspace (the engine passes absolute
		// cwds through as-is): rejected before anything runs.
		let wrapped = format!("(cd -- '{}' && pwd)", canonical_outside.display());
		let error = shell
			.exec(&wrapped, None, rx.clone())
			.await
			.expect_err("abs escape");
		assert_eq!(error.code, ErrorCode::InvalidRequest, "abs escape: {error:?}");
		assert_eq!(error.message, "path escapes the workspace");
		// Relative cwd escaping via `..` gets the lexical rejection.
		let error = shell
			.exec("(cd -- '../outside' && pwd)", None, rx.clone())
			.await
			.expect_err("rel escape");
		assert_eq!(error.code, ErrorCode::InvalidRequest, "rel escape: {error:?}");
		assert_eq!(error.message, "path must stay inside the workspace");
		// The helper mirrors the same decisions for direct callers.
		assert!(shell.resolve_cwd("sub").is_ok());
		assert!(
			shell
				.resolve_cwd(&canonical_outside.to_string_lossy())
				.is_err()
		);
		// Nothing ran: the session never left the workspace root.
		let after = shell
			.exec("pwd", None, rx)
			.await
			.expect("pwd after rejects");
		let canonical = std::fs::canonicalize(&workspace).expect("canonical");
		assert_eq!(after.stdout.trim(), &*canonical.to_string_lossy(), "session cwd unchanged");
		let _ = std::fs::remove_dir_all(workspace);
		let _ = std::fs::remove_dir_all(outside);
	}

	#[test]
	fn parse_wrapped_cwd_only_matches_engine_form() {
		assert_eq!(parse_wrapped_cwd("(cd -- '/ws/sub' && pwd\n)"), Some("/ws/sub".to_string()));
		assert_eq!(parse_wrapped_cwd("(cd -- 'a'\\''b' && pwd)"), Some("a'b".to_string()));
		assert_eq!(parse_wrapped_cwd("cd /ws && pwd"), None);
		assert_eq!(parse_wrapped_cwd("(cd -- /ws && pwd)"), None);
		assert_eq!(parse_wrapped_cwd("(cd -- '/ws' pwd)"), None);
	}

	#[tokio::test]
	async fn timeout_is_reported_without_hanging() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 200, 1024).expect("shell");
		let (_tx, rx) = watch::channel(false);
		let output = shell.exec("sleep 30", None, rx).await.expect("output");
		assert!(output.timed_out);
		assert_eq!(output.exit_code, None);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn per_call_timeout_overrides_adapter_default() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 30_000, 1024).expect("shell");
		let (_tx, rx) = watch::channel(false);
		let output = shell
			.exec("sleep 30", Some(Duration::from_millis(200)), rx)
			.await
			.expect("output");
		assert!(output.timed_out);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn cancellation_maps_to_cancelled_error() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 30_000, 1024).expect("shell");
		let (tx, rx) = watch::channel(false);
		let handle = tokio::spawn(async move { shell.exec("sleep 30", None, rx).await });
		tokio::time::sleep(Duration::from_millis(50)).await;
		let _ = tx.send(true);
		let result = handle.await.expect("join");
		assert_eq!(result.expect_err("cancelled").code, ErrorCode::Cancelled);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn progress_callback_receives_live_chunks() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 30_000, 65_536).expect("shell");
		let (_tx, rx) = watch::channel(false);
		let chunks = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
		let progress: ShellProgressCallback = {
			let chunks = std::sync::Arc::clone(&chunks);
			std::sync::Arc::new(move |chunk: String| {
				chunks.lock().expect("chunks").push(chunk);
			})
		};
		let output = shell
			.exec_with_progress("printf 'hel'; printf 'lo'", None, rx, Some(progress))
			.await
			.expect("output");
		let collected = chunks.lock().expect("chunks").join("");
		assert_eq!(collected, "hello", "progress chunks carry the produced output");
		assert_eq!(output.stdout, "hello", "final output stays authoritative");
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn first_call_and_post_timeout_pin_workspace_cwd() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 500, 1024).expect("shell");
		let canonical = std::fs::canonicalize(&workspace).expect("canonical");
		let expected = canonical.to_string_lossy().into_owned();
		let (_tx, rx) = watch::channel(false);

		let first = shell.exec("pwd", None, rx.clone()).await.expect("pwd");
		assert_eq!(first.stdout.trim(), expected);

		let timed_out = shell
			.exec("sleep 30", None, rx.clone())
			.await
			.expect("timeout");
		assert!(timed_out.timed_out);

		let after = shell
			.exec("pwd", None, rx)
			.await
			.expect("pwd after timeout");
		assert_eq!(after.stdout.trim(), expected);
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[test]
	fn bounded_text_keeps_exact_tail_and_marker() {
		// Marker reservation: with a cap smaller than the marker itself
		// the whole retained tail is dropped and only the marker (with
		// the final dropped count) remains.
		let mut bounded = BoundedText::new(10);
		bounded.push("0123456789");
		bounded.push("abc");
		assert_eq!(bounded.dropped, 3);
		assert_eq!(bounded.len, 10);
		assert_eq!(bounded.finish(), "[output truncated: 13 earlier bytes dropped; showing tail]\n");

		// With room for the marker, marker + tail fits `cap` exactly and
		// the tail end survives (engine head-truncation cannot eat it).
		let mut bounded = BoundedText::new(128);
		let input: String = (0..200)
			.map(|index| char::from(b'a' + (index % 26) as u8))
			.collect();
		bounded.push(&input);
		let finished = bounded.finish();
		assert!(finished.len() <= 128, "marker + tail within cap: {}", finished.len());
		assert!(finished.starts_with("[output truncated: "), "marker first: {finished:.60}");
		assert!(finished.ends_with(&input[input.len() - 10..]), "tail kept: {finished:.60}");

		let mut bounded = BoundedText::new(10);
		bounded.push("abc");
		bounded.push("def");
		assert_eq!(bounded.dropped, 0);
		assert_eq!(bounded.finish(), "abcdef");
	}

	#[test]
	fn bounded_text_truncates_on_utf8_boundaries() {
		let mut bounded = BoundedText::new(3);
		bounded.push("aé");
		bounded.push("bc");
		assert_eq!(bounded.dropped, 3);
		assert_eq!(bounded.finish(), "[output truncated: 5 earlier bytes dropped; showing tail]\n");

		let mut bounded = BoundedText::new(10);
		bounded.push("éééééé");
		bounded.push("x");
		assert_eq!(bounded.dropped, 4);
		assert_eq!(bounded.len, 9);
		assert_eq!(bounded.finish(), "[output truncated: 13 earlier bytes dropped; showing tail]\n");

		// Marker reservation drops on char boundaries too: the finished
		// text is valid UTF-8 (String) within cap, tail intact.
		let mut bounded = BoundedText::new(128);
		bounded.push(&"é".repeat(40));
		bounded.push(&"x".repeat(60));
		let finished = bounded.finish();
		assert!(finished.len() <= 128, "within cap: {}", finished.len());
		assert!(finished.ends_with(&"x".repeat(60)), "tail kept");
	}

	#[test]
	fn bounded_text_handles_large_and_chunked_inputs() {
		let mut bounded = BoundedText::new(16);
		let large: String = (0..10_000)
			.map(|index| char::from(b'a' + (index % 26) as u8))
			.collect();
		bounded.push("prefix");
		bounded.push(&large);
		let mut combined = String::from("prefix");
		combined.push_str(&large);
		assert_eq!(bounded.dropped, combined.len() - 16);
		assert_eq!(bounded.len, 16);
		// Cap (16) < marker length: only the marker remains, counting
		// every dropped byte.
		assert_eq!(
			bounded.finish(),
			format!("[output truncated: {} earlier bytes dropped; showing tail]\n", combined.len())
		);

		let mut bounded = BoundedText::new(20_000);
		let first = "a".repeat(12_000);
		let second = "b".repeat(12_000);
		bounded.push(&first);
		bounded.push(&second);
		assert_eq!(bounded.dropped, 4_000);
		assert_eq!(bounded.len, 20_000);
		let finished = bounded.finish();
		// Marker reservation drops 61 more front bytes (4061 total) so
		// marker + tail stays within the 20_000 cap.
		let prefix = "[output truncated: 4061 earlier bytes dropped; showing tail]\n";
		assert_eq!(finished.len(), 20_000);
		assert!(finished.starts_with(prefix));
		assert!(finished[prefix.len()..].starts_with('a'));
		assert!(finished.ends_with(&"b".repeat(12_000)));
	}

	#[tokio::test]
	async fn output_is_bounded_to_tail() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 10_000, 128).expect("shell");
		let (_tx, rx) = watch::channel(false);
		let input = format!("{}ghij", "a".repeat(196));
		let output = shell
			.exec(&format!("printf '%s' '{input}'"), None, rx)
			.await
			.expect("output");
		assert_eq!(output.exit_code, Some(0));
		assert!(output.truncated);
		assert!(output.stdout.len() <= 128, "bounded output: {}", output.stdout.len());
		assert!(output.stdout.ends_with("ghij"), "keeps tail: {}", output.stdout);
		let _ = std::fs::remove_dir_all(workspace);
	}
}
