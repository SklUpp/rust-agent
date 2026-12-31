use std::{
	collections::{HashMap, VecDeque},
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
};

use aragent_engine::{
	ApiError, CancelSignal, ErrorCode, Result, Shell, ShellOutput, ShellProgressCallback,
	is_cancelled, wait_cancelled,
};
use async_trait::async_trait;
use pi_shell::{
	ShellOptions, ShellRunOptions,
	cancel::{AbortReason, CancelToken},
};

use crate::{
	io_error,
	paths::{ContainError, ContainedRoot},
};

const MIN_TIMEOUT_MS: u64 = 1;

/// Thin persistent-shell adapter over `pi_shell::Shell` (brush from
/// OMP/Aragent).
///
/// One instance owns one persistent session for one workspace: `cd`, exported
/// variables, and shell functions survive between calls. Ambient environment is
/// filtered by `pi-shell` to platform essentials; we add only explicit session
/// values (`HOME`/`TMPDIR` inside the workspace, plus the bundled-Python
/// `PYTHONHOME`/`PYTHONPATH`/`LD_LIBRARY_PATH` when the host provisioned them
/// — see `PythonProvisioning` in the agent app), so API keys and other host
/// secrets never leak into the shell.
pub struct PiShellAdapter {
	shell:            Arc<pi_shell::Shell>,
	contained:        ContainedRoot,
	timeout_ms:       u32,
	max_output_bytes: usize,
	initialized:      AtomicBool,
	/// Absolute `python3` resolved once at construction from the host
	/// process environment (see `resolve_python3`); `None` falls back
	/// to legacy PATH resolution in the shell.
	python3_path:     Option<PathBuf>,
}

/// Base session environment for one workspace root: `HOME`/`TMPDIR`
/// inside the workspace, plus the bundled-Python
/// `PYTHONHOME`/`PYTHONPATH`/`LD_LIBRARY_PATH` when the host
/// provisioned them (pi-shell's ambient allowlist filters those out;
/// PATH with the app-private bin dir is already allowlisted).
/// Shared by the persistent session and one-shot isolated runs so
/// both see the same base environment.
fn session_env_for(root: &Path) -> HashMap<String, String> {
	let tmp_dir = root.join(crate::workspace::TEMP_DIR_NAME);
	let mut session_env = HashMap::new();
	session_env.insert("HOME".to_string(), root.to_string_lossy().into_owned());
	session_env.insert("TMPDIR".to_string(), tmp_dir.to_string_lossy().into_owned());
	for key in ["PYTHONHOME", "PYTHONPATH", "LD_LIBRARY_PATH"] {
		if let Ok(value) = std::env::var(key) {
			if !value.is_empty() {
				session_env.insert(key.to_string(), value);
			}
		}
	}
	session_env
}

impl PiShellAdapter {
	pub fn new(workspace: PathBuf, timeout_ms: u64, max_output_bytes: usize) -> Result<Self> {
		std::fs::create_dir_all(&workspace).map_err(io_error)?;
		let contained = ContainedRoot::new(&workspace).map_err(io_error)?;
		let workspace_root = contained.root().to_path_buf();
		let tmp_dir = workspace_root.join(crate::workspace::TEMP_DIR_NAME);
		std::fs::create_dir_all(&tmp_dir).map_err(io_error)?;

		let session_env = session_env_for(&workspace_root);

		let shell = pi_shell::Shell::new(Some(ShellOptions {
			session_env:   Some(session_env),
			snapshot_path: None,
			minimizer:     Some(pi_shell::minimizer::MinimizerOptions {
				enabled: Some(true),
				..Default::default()
			}),
		}));
		let timeout_ms = u32::try_from(timeout_ms.max(MIN_TIMEOUT_MS)).unwrap_or(u32::MAX);
		Ok(Self {
			shell: Arc::new(shell),
			contained,
			timeout_ms,
			max_output_bytes: max_output_bytes.max(1),
			initialized: AtomicBool::new(false),
			python3_path: resolve_python3(),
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

	/// The host-pinned absolute `python3` for `eval` cells, if one
	/// resolved at construction; `None` keeps legacy shell PATH
	/// resolution (with the engine's exit-127 hint).
	#[must_use]
	pub fn resolved_python(&self) -> Option<&Path> {
		self.python3_path.as_deref()
	}

	/// Shared run+drain+timeout+cancel machinery for one command on
	/// `shell`: bounded output collector (drained chunks also reach
	/// `on_progress`), watch-cancel forwarded to pi-shell's abort
	/// token, and the cancelled/timeout output shapes. `track_initialized`
	/// gates the persistent session's cwd-pinning state: only the
	/// shared model shell may update it; one-shot isolated runs leave
	/// the persistent session's pin untouched.
	async fn run_with(
		&self,
		shell: &pi_shell::Shell,
		command: String,
		cwd: Option<String>,
		env: Option<HashMap<String, String>>,
		timeout: Option<std::time::Duration>,
		cancel: CancelSignal,
		on_progress: Option<ShellProgressCallback>,
		track_initialized: bool,
	) -> Result<ShellOutput> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}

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

		let options = ShellRunOptions { command, cwd, env, timeout_ms: Some(timeout_ms) };
		let outcome = shell.run(options, Some(tx), cancel_token).await;
		watcher.abort();

		let bounded = match drain.await {
			Ok(bounded) => bounded,
			Err(error) => {
				if track_initialized {
					self.initialized.store(false, Ordering::SeqCst);
				}
				return Err(ApiError::internal(format!("shell output collector failed: {error}")));
			},
		};
		let result = match outcome {
			Ok(result) => result,
			Err(error) => {
				if track_initialized {
					self.initialized.store(false, Ordering::SeqCst);
				}
				let message = error.to_string();
				return Err(if message.contains("Shell execution task failed") {
					ApiError::internal(format!("shell execution failed: {message}"))
				} else {
					ApiError::new(ErrorCode::CommandFailed, format!("shell command failed: {message}"))
				});
			},
		};
		let truncated = bounded.dropped > 0;
		let stdout = bounded.finish();
		if result.cancelled {
			// Preserve the drained partial output: the caller turns
			// it into a cancelled failure carrying the output plus
			// the cancel notice, instead of dropping it here.
			if track_initialized {
				self.initialized.store(false, Ordering::SeqCst);
			}
			return Ok(ShellOutput {
				stdout,
				stderr: String::new(),
				exit_code: None,
				truncated,
				timed_out: false,
				cancelled: true,
			});
		}
		if track_initialized {
			self
				.initialized
				.store(!result.timed_out && !result.session_reset, Ordering::SeqCst);
		}
		Ok(ShellOutput {
			stdout,
			stderr: String::new(),
			exit_code: result.exit_code,
			truncated,
			timed_out: result.timed_out,
			cancelled: false,
		})
	}
}

fn is_executable_file(path: &Path) -> bool {
	let Ok(metadata) = std::fs::metadata(path) else {
		return false;
	};
	if !metadata.is_file() {
		return false;
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		metadata.permissions().mode() & 0o111 != 0
	}
	#[cfg(not(unix))]
	{
		true
	}
}

/// Absolute host-PATH directories only: an empty segment means the
/// process cwd and a relative segment resolves against it — both are
/// model-influenceable once the shared shell session runs, so neither
/// may anchor the pinned interpreter.
fn python_search_dirs(path_var: &std::ffi::OsStr) -> Vec<PathBuf> {
	std::env::split_paths(path_var)
		.filter(|dir| dir.is_absolute())
		.collect()
}

/// Resolution order: 1) `$PYTHONHOME/bin/python3` (the bundled-Python
/// provisioning the host sets via `Os.setenv`, forwarded into the
/// shell session above), 2) the first executable `python3` on the
/// *host process* `PATH` (app-process env, not the model-mutable
/// shell session — no shell probing, so session-defined functions,
/// exports, and cwd cannot hijack it). On Termux layouts this finds
/// `$PREFIX/bin/python3` in PATH when no bundled Python is pinned.
/// `None` keeps the legacy bare-`python3` fallback (exit-127 hint).
fn resolve_bundled_python3_from(
	pythonhome: Option<&Path>,
	path_var: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
	if let Some(home) = pythonhome.filter(|home| !home.as_os_str().is_empty()) {
		for candidate in [home.join("bin/python3"), home.join("../bin/python3")] {
			if is_executable_file(&candidate) {
				return Some(candidate);
			}
		}
	}
	let path_var = path_var?;
	for dir in python_search_dirs(path_var) {
		let candidate = dir.join("libaragent_py.so");
		if is_executable_file(&candidate) {
			return Some(candidate);
		}
	}
	None
}

fn resolve_python3_from(
	pythonhome: Option<&Path>,
	path_var: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
	if let Some(home) = pythonhome.filter(|home| !home.as_os_str().is_empty()) {
		let candidate = home.join("bin").join("python3");
		if is_executable_file(&candidate) {
			return Some(candidate);
		}
	}
	let path_var = path_var?;
	for dir in python_search_dirs(path_var) {
		let candidate = dir.join("python3");
		if is_executable_file(&candidate) {
			return Some(candidate);
		}
	}
	None
}

pub(crate) fn resolve_bundled_python3() -> Option<PathBuf> {
	resolve_bundled_python3_from(
		std::env::var_os("PYTHONHOME").as_deref().map(Path::new),
		std::env::var_os("PATH").as_deref(),
	)
}

pub(crate) fn resolve_python3() -> Option<PathBuf> {
	resolve_python3_from(
		std::env::var_os("PYTHONHOME").as_deref().map(Path::new),
		std::env::var_os("PATH").as_deref(),
	)
}

/// POSIX single-quote a value for shell embedding.
fn shell_single_quote(value: &str) -> String {
	format!("'{}'", value.replace('\'', "'\\''"))
}

/// Scope `command` to an already-resolved `dir` in a subshell.
/// `pi-shell`'s own `cwd` option becomes the persistent session's
/// working directory, so it cannot scope a single call; the subshell
/// leaves the session cwd untouched. Grouping behind `&&` keeps a
/// failed `cd` (only possible via a race after `resolve_cwd`
/// canonicalized the directory) from running any part of the command
/// in the old cwd, and propagates the `cd` exit status. The newline
/// before the closing parens keeps heredoc terminators and trailing
/// `#` comments from absorbing them.
fn command_in_cwd(command: &str, dir: &Path) -> String {
	format!("(cd -- {} && ({command}\n))", shell_single_quote(&dir.to_string_lossy()))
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
			.exec_with_progress(command, None, timeout, cancel, None)
			.await
	}

	fn python3_path(&self) -> Option<&Path> {
		self.resolved_python()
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
		cwd: Option<&str>,
		timeout: Option<std::time::Duration>,
		cancel: CancelSignal,
		on_progress: Option<ShellProgressCallback>,
	) -> Result<ShellOutput> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}

		// The typed `bash` cwd is validated here, at the android shell
		// that owns the workspace root: `resolve_cwd` canonicalizes it
		// and rejects escapes (absolute outside the root, relative via
		// `..`), missing paths, and non-directories before anything
		// runs, matching workspace read semantics — never a silent
		// fallback to the root. The command itself is passed through
		// untouched; scoping it to the resolved dir is the adapter's
		// own subshell wrap (see `command_in_cwd`). This gates the
		// `cwd` argument only, it does not sandbox the persistent
		// shell: plain commands (including a literal `cd …` in command
		// text) behave exactly as before.
		let owned_command;
		let command = match cwd {
			Some(cwd) => {
				let dir = self
					.contained
					.resolve_cwd(cwd)
					.map_err(ContainError::into_api_error)?;
				owned_command = command_in_cwd(command, &dir);
				owned_command.as_str()
			},
			None => command,
		};

		// Pin cwd to the workspace until a command completes cleanly. A fresh
		// session or one reset by cancel/timeout/exit may still have the host
		// default cwd, so rely on adapter-local state rather than a snapshot.
		// (Scoped commands still land in their dir: the subshell `cd`s
		// from wherever the session starts.)
		let pin_cwd = (!self.initialized.load(Ordering::SeqCst))
			.then(|| self.contained.root().to_string_lossy().into_owned());

		self
			.run_with(
				&self.shell,
				command.to_string(),
				pin_cwd,
				None,
				timeout,
				cancel,
				on_progress,
				true,
			)
			.await
	}

	/// One-shot isolated exec for project hooks: a fresh `pi_shell`
	/// session per call (no `cd`/exports/functions shared with the
	/// model's persistent shell, in either direction), rooted at the
	/// validated `cwd` (the workspace root when absent) with the
	/// shared base session environment plus `env` for the whole
	/// command. Buffered (no progress callback on this port).
	async fn exec_isolated(
		&self,
		command: &str,
		cwd: Option<&str>,
		env: &[(String, String)],
		timeout: Option<std::time::Duration>,
		cancel: CancelSignal,
	) -> Result<ShellOutput> {
		let root = self.contained.root();
		let cwd = match cwd {
			Some(cwd) => self
				.contained
				.resolve_cwd(cwd)
				.map_err(ContainError::into_api_error)?
				.to_string_lossy()
				.into_owned(),
			None => root.to_string_lossy().into_owned(),
		};
		let env: HashMap<String, String> = env.iter().cloned().collect();
		let shell = pi_shell::Shell::new(Some(ShellOptions {
			session_env:   Some(session_env_for(root)),
			snapshot_path: None,
			minimizer:     None,
		}));
		self
			.run_with(&shell, command.to_string(), Some(cwd), Some(env), timeout, cancel, None, false)
			.await
	}
}

const BOUNDED_TEXT_CHUNK_BYTES: usize = 8 * 1024;

struct TextChunk {
	text:  String,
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

/// Rolling string buffer keeping HEAD and TAIL of long output past `cap`,
/// omitting the middle. The head holds the leading `cap/2` bytes and a deque
/// of bounded UTF-8 chunks holds the retained suffix, so continuous pushes
/// never shift the whole retained tail. All cuts land on char boundaries and
/// `omitted_bytes` is the exact byte count missing between head and tail.
struct BoundedText {
	head:       String,
	chunks:     VecDeque<TextChunk>,
	len:        usize,
	dropped:    usize,
	cap:        usize,
	head_limit: usize,
}

fn truncated_marker(omitted: usize) -> String {
	format!("[output truncated: {omitted} bytes omitted; showing head and tail]\n")
}

impl BoundedText {
	fn new(cap: usize) -> Self {
		let head_limit = cap / 2;
		Self { head: String::new(), chunks: VecDeque::new(), len: 0, dropped: 0, cap, head_limit }
	}

	fn tail_len(&self) -> usize {
		self.chunks.iter().map(TextChunk::len).sum()
	}

	fn push(&mut self, chunk: &str) {
		if chunk.is_empty() {
			return;
		}
		let mut incoming = chunk;
		// Fill the retained head first, never splitting a UTF-8 character.
		// Once bytes have spilled past the head, later bytes must not
		// leapfrog into it (multibyte boundary would reorder output).
		if self.head.len() < self.head_limit && self.chunks.is_empty() && self.dropped == 0 {
			let room = self.head_limit - self.head.len();
			let cut = if incoming.len() <= room {
				incoming.len()
			} else {
				floor_char_boundary(incoming, room)
			};
			if cut > 0 {
				self.head.push_str(&incoming[..cut]);
				self.len += cut;
				incoming = &incoming[cut..];
			}
		}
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

	/// Bytes retained if head keeps at most `budget/2` and tail keeps the
	/// largest char-boundary suffix fitting the remainder.
	fn retained_within(&self, budget: usize) -> (usize, usize) {
		let head_keep = floor_char_boundary(&self.head, self.head.len().min(budget / 2));
		let tail_budget = budget - head_keep;
		let tail_total = self.tail_len();
		if tail_total <= tail_budget {
			return (head_keep, tail_total);
		}
		let mut excess = tail_total - tail_budget;
		let mut dropped = 0usize;
		for chunk in &self.chunks {
			if excess == 0 {
				break;
			}
			let len = chunk.len();
			if excess >= len {
				dropped += len;
				excess -= len;
			} else {
				dropped += ceil_char_boundary(chunk.as_str(), excess);
				break;
			}
		}
		(head_keep, tail_total - dropped)
	}

	/// Drop the tail's front bytes down to at most `keep_bytes`, on char
	/// boundaries.
	fn trim_tail(&mut self, keep_bytes: usize) {
		let tail_len = self.tail_len();
		if tail_len <= keep_bytes {
			return;
		}
		let mut excess = tail_len - keep_bytes;
		while excess > 0 {
			let Some(front_len) = self.chunks.front().map(|chunk| chunk.len()) else {
				break;
			};
			if excess >= front_len {
				self.chunks.pop_front();
				excess -= front_len;
			} else {
				let cut = {
					let front = self.chunks.front_mut().expect("front chunk");
					let cut = ceil_char_boundary(front.as_str(), excess);
					front.drop_prefix(cut);
					cut
				};
				excess = excess.saturating_sub(cut);
				if self.chunks.front().is_some_and(|front| front.len() == 0) {
					self.chunks.pop_front();
				}
			}
		}
	}

	fn finish(mut self) -> String {
		if self.dropped == 0 {
			if self.head.is_empty() && self.chunks.len() <= 1 {
				return self
					.chunks
					.into_iter()
					.next()
					.map_or_else(String::new, |c| c.text);
			}
			let mut text = String::with_capacity(self.len);
			text.push_str(&self.head);
			for chunk in self.chunks {
				text.push_str(chunk.as_str());
			}
			return text;
		}
		let total = self.len.saturating_add(self.dropped);
		let mut omitted = self.dropped;
		let mut converged = None;
		for _ in 0..16 {
			let marker = truncated_marker(omitted);
			if marker.len() >= self.cap {
				// Cap cannot even hold the marker: omit every content byte.
				return truncated_marker(total);
			}
			let budget = self.cap - marker.len();
			let (head_keep, tail_keep) = self.retained_within(budget);
			let omitted_next = total.saturating_sub(head_keep + tail_keep);
			if omitted_next == omitted {
				converged = Some((marker, head_keep, tail_keep));
				break;
			}
			omitted = omitted_next;
		}
		let Some((_marker, head_keep, tail_keep)) = converged else {
			return truncated_marker(total);
		};
		self.head.truncate(head_keep);
		self.trim_tail(tail_keep);
		let omitted_final = total.saturating_sub(self.head.len() + self.tail_len());
		let marker = truncated_marker(omitted_final);
		let mut text = String::with_capacity(marker.len() + self.head.len() + self.tail_len());
		text.push_str(&marker);
		text.push_str(&self.head);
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

/// Local name over the shared engine primitive.
fn floor_char_boundary(text: &str, index: usize) -> usize {
	aragent_engine::floor_char_boundary(text, index)
}

#[cfg(test)]
mod tests {
	use std::time::Duration;

	use tokio::sync::{oneshot, watch};

	use super::*;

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
	async fn typed_cwd_scopes_command_without_touching_session_cwd() {
		// The typed `bash` cwd must run in the target dir while the
		// persistent session cwd stays at the workspace root.
		let workspace = temp_workspace();
		std::fs::create_dir_all(workspace.join("sub")).expect("sub dir");
		std::fs::create_dir_all(workspace.join("a'b")).expect("quoted dir");
		let shell = PiShellAdapter::new(workspace.clone(), 10_000, 65_536).expect("shell");
		let canonical = std::fs::canonicalize(&workspace).expect("canonical");
		let (_tx, rx) = watch::channel(false);
		let sub = canonical.join("sub");
		let inside = shell
			.exec_with_progress("pwd", Some(&*sub.to_string_lossy()), None, rx.clone(), None)
			.await
			.expect("typed pwd");
		assert_eq!(inside.exit_code, Some(0), "typed cwd: {}", inside.stdout);
		assert_eq!(inside.stdout.trim(), &*sub.to_string_lossy(), "runs in sub dir");
		// Relative cwd resolves against the workspace root; a quote in
		// the directory name survives the adapter's subshell scoping.
		let quoted = shell
			.exec_with_progress("pwd", Some("a'b"), None, rx.clone(), None)
			.await
			.expect("quoted cwd pwd");
		assert_eq!(quoted.exit_code, Some(0), "quoted cwd: {}", quoted.stdout);
		assert_eq!(
			quoted.stdout.trim(),
			&*canonical.join("a'b").to_string_lossy(),
			"runs in quoted dir"
		);
		let after = shell.exec("pwd", None, rx).await.expect("pwd after");
		assert_eq!(after.stdout.trim(), &*canonical.to_string_lossy(), "session cwd unchanged");
		let _ = std::fs::remove_dir_all(workspace);
	}

	#[tokio::test]
	async fn typed_cwd_outside_workspace_is_rejected() {
		let workspace = temp_workspace();
		let outside = temp_workspace();
		std::fs::create_dir_all(workspace.join("sub")).expect("sub dir");
		std::fs::create_dir_all(&outside).expect("outside dir");
		let shell = PiShellAdapter::new(workspace.clone(), 10_000, 65_536).expect("shell");
		let canonical_outside = std::fs::canonicalize(&outside).expect("canonical outside");
		let (_tx, rx) = watch::channel(false);
		// Absolute cwd outside the workspace: rejected before anything runs.
		let error = shell
			.exec_with_progress(
				"pwd",
				Some(&*canonical_outside.to_string_lossy()),
				None,
				rx.clone(),
				None,
			)
			.await
			.expect_err("abs escape");
		assert_eq!(error.code, ErrorCode::InvalidRequest, "abs escape: {error:?}");
		assert_eq!(error.message, "path escapes the workspace");
		// Relative cwd escaping via `..` gets the lexical rejection.
		let error = shell
			.exec_with_progress("pwd", Some("../outside"), None, rx.clone(), None)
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
	async fn cancellation_returns_cancelled_output_with_partial() {
		let workspace = temp_workspace();
		let shell = PiShellAdapter::new(workspace.clone(), 30_000, 1024).expect("shell");
		let (tx, rx) = watch::channel(false);
		let (ready_tx, ready_rx) = oneshot::channel();
		let ready_tx = std::sync::Arc::new(std::sync::Mutex::new(Some(ready_tx)));
		let progress: ShellProgressCallback = {
			let ready_tx = std::sync::Arc::clone(&ready_tx);
			std::sync::Arc::new(move |chunk: String| {
				if chunk.contains("partial")
					&& let Some(sender) = ready_tx.lock().expect("ready").take()
				{
					let _ = sender.send(());
				}
			})
		};
		let handle = tokio::spawn(async move {
			shell
				.exec_with_progress("printf partial; sleep 30", None, None, rx, Some(progress))
				.await
		});
		tokio::time::timeout(Duration::from_secs(5), ready_rx)
			.await
			.expect("wait for partial output")
			.expect("progress channel");
		let _ = tx.send(true);
		let output = handle.await.expect("join").expect("cancelled output");
		assert!(output.cancelled);
		assert_eq!(output.exit_code, None);
		assert!(!output.timed_out);
		assert!(output.stdout.contains("partial"), "partial output preserved: {:?}", output.stdout);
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
			.exec_with_progress("printf 'hel'; printf 'lo'", None, None, rx, Some(progress))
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

	fn marker_omitted(finished: &str) -> Option<usize> {
		finished
			.strip_prefix("[output truncated: ")?
			.split(' ')
			.next()?
			.parse()
			.ok()
	}

	fn marker_len(finished: &str) -> usize {
		finished
			.find('\n')
			.map(|index| index + 1)
			.expect("marker newline")
	}

	#[test]
	fn bounded_text_keeps_head_and_tail_with_exact_omitted_bytes() {
		// Marker reservation: with a cap smaller than the marker itself
		// the whole retained content is dropped and only the marker (with
		// the final omitted count) remains.
		let mut bounded = BoundedText::new(10);
		bounded.push("0123456789");
		bounded.push("abc");
		assert_eq!(bounded.dropped, 3);
		assert_eq!(bounded.len, 10);
		assert_eq!(bounded.finish(), "[output truncated: 13 bytes omitted; showing head and tail]\n");

		// With room for the marker, head + tail fit `cap` and the omitted
		// byte count is exact relative to what was actually kept.
		let mut bounded = BoundedText::new(128);
		let input: String = (0..200)
			.map(|index| char::from(b'a' + (index % 26) as u8))
			.collect();
		bounded.push(&input);
		let finished = bounded.finish();
		assert!(finished.len() <= 128, "marker + content within cap: {}", finished.len());
		assert!(finished.starts_with("[output truncated: "), "marker first: {finished:.60}");
		let marker = marker_len(&finished);
		let omitted = marker_omitted(&finished).expect("omitted count");
		assert_eq!(omitted, input.len() - (finished.len() - marker), "exact omitted bytes");
		assert!(finished[marker..].starts_with('a'), "head kept: {finished:.60}");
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
		assert_eq!(bounded.dropped, 2);
		assert_eq!(bounded.len, 3);
		assert_eq!(bounded.finish(), "[output truncated: 5 bytes omitted; showing head and tail]\n");

		let mut bounded = BoundedText::new(10);
		bounded.push("éééééé");
		bounded.push("x");
		assert_eq!(bounded.dropped, 4);
		assert_eq!(bounded.len, 9);
		assert_eq!(bounded.finish(), "[output truncated: 13 bytes omitted; showing head and tail]\n");

		// Marker reservation cuts on char boundaries: the finished text is
		// valid UTF-8 within cap, head and tail both kept, accounting exact.
		let mut bounded = BoundedText::new(128);
		bounded.push(&"é".repeat(40));
		bounded.push(&"x".repeat(60));
		let finished = bounded.finish();
		assert!(finished.len() <= 128, "within cap: {}", finished.len());
		let marker = marker_len(&finished);
		let omitted = marker_omitted(&finished).expect("omitted count");
		assert_eq!(omitted, 140 - (finished.len() - marker), "exact omitted bytes");
		assert!(finished[marker..].starts_with('é'), "head kept on char boundary");
		assert!(finished.ends_with('x'), "tail kept");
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
		// every omitted byte.
		assert_eq!(
			bounded.finish(),
			format!("[output truncated: {} bytes omitted; showing head and tail]\n", combined.len())
		);

		let mut bounded = BoundedText::new(20_000);
		let first = "a".repeat(12_000);
		let second = "b".repeat(12_000);
		bounded.push(&first);
		bounded.push(&second);
		assert_eq!(bounded.dropped, 4_000);
		assert_eq!(bounded.len, 20_000);
		let finished = bounded.finish();
		// Marker reservation trims head and tail so marker + content fits cap.
		let marker = marker_len(&finished);
		assert_eq!(finished.len(), 20_000);
		assert!(finished.starts_with("[output truncated: "));
		assert_eq!(
			marker_omitted(&finished).expect("omitted count"),
			24_000 - (finished.len() - marker),
			"exact omitted bytes"
		);
		assert!(finished[marker..].starts_with('a'), "head kept");
		assert!(finished.ends_with(&"b".repeat(1_000)), "tail kept");
	}

	#[tokio::test]
	async fn output_is_bounded_to_head_and_tail() {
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
		let marker = marker_len(&output.stdout);
		assert!(output.stdout[marker..].starts_with('a'), "keeps head: {}", output.stdout);
		let _ = std::fs::remove_dir_all(workspace);
	}

	fn fake_bin(dir: &Path, name: &str, executable: bool) -> PathBuf {
		std::fs::create_dir_all(dir).expect("mkdir");
		let candidate = dir.join(name);
		std::fs::write(&candidate, "#!/bin/sh\n").expect("fake bin");
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let mode = if executable { 0o755 } else { 0o644 };
			std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(mode))
				.expect("chmod");
		}
		candidate
	}

	#[test]
	fn resolved_python_prefers_pythonhome_then_first_executable_on_host_path() {
		let base = temp_workspace();
		let home_bin = base.join("home/bin");
		let bundled = fake_bin(&home_bin, "python3", true);
		let path_first = fake_bin(&base.join("path1"), "python3", false);
		let path_second = fake_bin(&base.join("path2"), "python3", true);
		let path_third = fake_bin(&base.join("path3"), "python3", true);
		let lib_bin = fake_bin(&base.join("native"), "libaragent_py.so", true);
		let host_path = std::env::join_paths([
			base.join("path1"),
			base.join("path2"),
			base.join("path3"),
			base.join("native"),
		])
		.expect("join path");
		// PYTHONHOME (host-provisioned bundled Python) wins over PATH.
		assert_eq!(
			resolve_python3_from(Some(&base.join("home")), Some(host_path.as_os_str())),
			Some(bundled.clone())
		);
		assert_eq!(
			resolve_bundled_python3_from(Some(&base.join("home")), Some(host_path.as_os_str())),
			Some(bundled.clone())
		);
		// Bundled helper skips plain PATH python3 and falls back only to
		// libaragent_py.so.
		assert_eq!(resolve_bundled_python3_from(None, Some(host_path.as_os_str())), Some(lib_bin));
		// Without it: first *executable* PATH hit (non-executable skipped).
		assert!(path_first.is_file());
		assert_eq!(
			resolve_python3_from(None, Some(host_path.as_os_str())),
			Some(path_second.clone())
		);
		assert!(path_third.is_file());
		assert_eq!(resolve_python3_from(Some(&base.join("missing")), None), None);
		let _ = std::fs::remove_dir_all(base);
	}

	#[test]
	fn python_search_dirs_skips_empty_and_relative_segments() {
		// Hijack regression: empty/relative PATH segments resolve
		// against the (model-drifted) shell cwd, so resolution must
		// ignore them outright — only absolute host dirs qualify.
		let dirs = python_search_dirs(std::ffi::OsStr::new(":/abs/one::rel/bin:/abs/two:"));
		assert_eq!(dirs, vec![PathBuf::from("/abs/one"), PathBuf::from("/abs/two")]);
	}
}
