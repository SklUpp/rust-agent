//! The deliberately small git-CLI escape hatch.
//!
//! Two categories are allowed to spawn `git`, per the hybrid policy:
//! - **Credential-bound network transfers** — clone/fetch/push must reuse the
//!   user's ssh config and credential helpers, which are subprocess-based by
//!   design; no library reaches auth parity (and gitoxide has no send-pack).
//! - **Reftable ref access** — no in-process reftable implementation exists.
//!
//! The runner ports the hardened subprocess contract of the TS wrapper:
//! non-interactive env (`GIT_TERMINAL_PROMPT=0`, askpass rejection, `LC_ALL`
//! handling), `--no-optional-locks` for reads, fsmonitor/untracked-cache
//! disabled, ambient `GIT_DIR`-family vars stripped, bounded output capture,
//! and deadline + SIGTERM→SIGKILL termination via tokio.

use std::{
	path::{Path, PathBuf},
	process::Stdio,
	time::Duration,
};

use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use super::{GIT_BIN_ENV, GitRepo, resolve_git_bin};
use crate::{
	error::{Error, Result},
	types::{CloneOptions, PushOptions},
};

/// Default deadline for local git plumbing via the fallback runner.
pub const COMMAND_TIMEOUT: Duration = Duration::from_mins(5);
/// Default deadline for network transfers (`clone`/`fetch`/`push`); large-repo
/// transfers legitimately outlive [`COMMAND_TIMEOUT`].
pub const NETWORK_TIMEOUT: Duration = Duration::from_mins(30);
/// Deadline for synchronous plumbing on render paths (reftable HEAD reads):
/// a stalled invocation degrades instead of freezing the UI.
pub const SYNC_TIMEOUT: Duration = Duration::from_secs(5);
/// Maximum captured bytes per stream before truncation.
pub const OUTPUT_LIMIT_BYTES: usize = 8 * 1024 * 1024;

const TERMINATE_GRACE: Duration = Duration::from_secs(5);
/// Render paths must stay responsive; a stalled sync git gets a much shorter
/// polite window before the group is hard-killed.
const SYNC_TERMINATE_GRACE: Duration = Duration::from_millis(250);
pub(super) const TRUNCATION_MARKER: &str = "\n[git subprocess output truncated after 8 MiB]\n";

/// Captured result of a completed git invocation.
#[derive(Debug, Clone)]
pub(crate) struct CliOutput {
	/// Process exit code (`124` designates a deadline kill).
	pub exit_code: i32,
	/// Captured stdout, possibly truncated.
	pub stdout:    String,
	/// Captured stderr, possibly truncated.
	pub stderr:    String,
}

impl CliOutput {
	/// Convert a non-zero exit into [`Error::Cli`].
	pub fn into_checked(self, args: &[String]) -> Result<Self> {
		if self.exit_code == 0 {
			return Ok(self);
		}
		Err(Error::Cli {
			command:   format!("git {}", args.join(" ")),
			exit_code: self.exit_code,
			stdout:    self.stdout,
			stderr:    self.stderr,
		})
	}
}

/// Options for one fallback invocation.
#[derive(Debug, Default)]
pub(crate) struct RunOptions {
	/// Resolved absolute git executable. `None` fails the invocation with
	/// [`Error::Unavailable`]; a bare `git` is never spawned through `PATH`.
	pub git_bin:   Option<PathBuf>,
	/// Prefix `--no-optional-locks` and pin lock-free config for reads.
	pub read_only: bool,
	/// Deadline; [`COMMAND_TIMEOUT`] when unset.
	pub timeout:   Option<Duration>,
	/// Bytes piped to stdin (commit messages, `update-ref --stdin` scripts).
	pub stdin:     Option<Vec<u8>>,
	/// Cooperative cancellation: the child is terminated when triggered.
	pub cancel:    Option<CancellationToken>,
}

fn missing_git_bin_error() -> Error {
	Error::Unavailable {
		feature: format!(
			"no external `git` executable configured; pass an explicit path or set {GIT_BIN_ENV} to \
			 an absolute executable"
		),
	}
}

/// Build the hardened argv prefix: short-lived config pins that stop a
/// transient subprocess from mutating fsmonitor/untracked-cache state.
fn hardened_args(args: &[String], read_only: bool) -> Vec<String> {
	let mut out = Vec::with_capacity(args.len() + 5);
	for pin in ["core.fsmonitor=false", "core.untrackedCache=false"] {
		out.push("-c".to_owned());
		out.push(pin.to_owned());
	}
	if read_only && !args.iter().any(|arg| arg == "--no-optional-locks") {
		out.push("--no-optional-locks".to_owned());
	}
	out.extend(args.iter().cloned());
	out
}

/// Apply the non-interactive environment contract to a command builder:
/// prompts rejected, editors disabled, ambient repo-location overrides
/// stripped, `LC_MESSAGES=C` for parseable errors while preserving a UTF-8
/// character locale.
fn apply_env(cmd: &mut tokio::process::Command) {
	for stripped in [
		"GIT_DIR",
		"GIT_COMMON_DIR",
		"GIT_WORK_TREE",
		"GIT_INDEX_FILE",
		"GIT_OBJECT_DIRECTORY",
		"GIT_ALTERNATE_OBJECT_DIRECTORIES",
	] {
		cmd.env_remove(stripped);
	}
	if let Some(lc_all) = std::env::var_os("LC_ALL") {
		let lc_all = lc_all.to_string_lossy().into_owned();
		if is_utf8_locale(&lc_all) {
			cmd.env("LC_CTYPE", lc_all);
		}
	}
	cmd.env_remove("LC_ALL");
	cmd.env("LC_MESSAGES", "C");
	cmd.env("GIT_OPTIONAL_LOCKS", "0");
	cmd.env("GIT_ASKPASS", "true");
	cmd.env("GIT_EDITOR", "true");
	cmd.env("GIT_TERMINAL_PROMPT", "0");
	cmd.env("SSH_ASKPASS", "false");
}

/// Loose match for a UTF-8 character locale (`en_US.UTF-8`, `C.utf8`, …).
fn is_utf8_locale(value: &str) -> bool {
	let lower = value.to_ascii_lowercase();
	["utf-8", "utf8"].iter().any(|needle| {
		lower
			.split(['.', '_', '-', '@'])
			.any(|part| part == *needle)
			|| lower.ends_with(needle)
			|| lower.contains(&format!(".{needle}"))
	})
}

/// Run `git` asynchronously with bounded capture and a deadline.
/// Non-zero exits are returned in [`CliOutput`], not raised.
pub(crate) async fn run(cwd: &Path, args: &[String], options: &RunOptions) -> Result<CliOutput> {
	let git_bin = options
		.git_bin
		.as_deref()
		.ok_or_else(missing_git_bin_error)?;
	let argv = hardened_args(args, options.read_only);
	let mut cmd = tokio::process::Command::new(git_bin);
	cmd.args(&argv)
		.current_dir(cwd)
		.stdin(if options.stdin.is_some() {
			Stdio::piped()
		} else {
			Stdio::null()
		})
		.stdout(Stdio::piped())
		.stderr(Stdio::piped())
		.kill_on_drop(true);
	pi_sys::process::configure_new_process_group_tokio(&mut cmd);
	apply_env(&mut cmd);
	let mut child = cmd.spawn().map_err(|err| spawn_error(cwd, err))?;

	// Feed stdin concurrently with stdout/stderr draining: a child
	// that answers on stdout before consuming a large stdin (or a
	// child that exits early) must not deadlock the write.
	let stdin_task = match (options.stdin.as_ref(), child.stdin.take()) {
		(Some(stdin), Some(mut pipe)) => {
			let stdin = stdin.clone();
			Some(tokio::spawn(async move {
				use tokio::io::AsyncWriteExt;
				let _ = pipe.write_all(&stdin).await;
				let _ = pipe.shutdown().await;
			}))
		},
		_ => None,
	};

	let stdout = child.stdout.take().expect("stdout piped");
	let stderr = child.stderr.take().expect("stderr piped");
	let stdout_task = tokio::spawn(read_capped(stdout));
	let stderr_task = tokio::spawn(read_capped(stderr));

	let timeout = options.timeout.unwrap_or(COMMAND_TIMEOUT);
	let cancel = options.cancel.clone().unwrap_or_default();
	let exit = tokio::select! {
		status = tokio::time::timeout(timeout, child.wait()) => match status {
			Ok(status) => status.map_err(Error::Io)?,
			Err(_elapsed) => {
				terminate(&mut child).await;
				stdout_task.abort();
				stderr_task.abort();
				if let Some(task) = &stdin_task {
					task.abort();
				}
				return Err(Error::CliTimeout { command: format!("git {}", argv.join(" ")) });
			},
		},
		() = cancel.cancelled() => {
			terminate(&mut child).await;
			stdout_task.abort();
			stderr_task.abort();
			if let Some(task) = &stdin_task {
				task.abort();
			}
			return Err(Error::Canceled);
		},
	};
	if let Some(task) = stdin_task {
		task.abort();
	}

	let stdout = stdout_task
		.await
		.map_err(|err| Error::backend("git run", err))??;
	let stderr = stderr_task
		.await
		.map_err(|err| Error::backend("git run", err))??;
	Ok(CliOutput { exit_code: exit.code().unwrap_or(-1), stdout, stderr })
}

/// Run `git` asynchronously and map a non-zero exit to [`Error::Cli`].
pub(crate) async fn run_checked(
	cwd: &Path,
	args: &[String],
	options: &RunOptions,
) -> Result<CliOutput> {
	run(cwd, args, options).await?.into_checked(args)
}

/// Synchronous bounded runner for render paths (reftable ref reads). Enforces
/// [`SYNC_TIMEOUT`] by polling so a stalled git cannot freeze rendering.
pub(crate) fn run_sync(cwd: &Path, args: &[String], git_bin: Option<&Path>) -> Result<CliOutput> {
	let git_bin = git_bin.ok_or_else(missing_git_bin_error)?;
	let argv = hardened_args(args, true);
	let mut cmd = std::process::Command::new(git_bin);
	cmd.args(&argv)
		.current_dir(cwd)
		.stdin(Stdio::null())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped());
	pi_sys::process::configure_new_process_group_std(&mut cmd);
	// The sync and async builders expose the same env API surface; reuse the
	// async configurator through a tokio wrapper would allocate a runtime, so
	// mirror the pins directly.
	for stripped in [
		"GIT_DIR",
		"GIT_COMMON_DIR",
		"GIT_WORK_TREE",
		"GIT_INDEX_FILE",
		"GIT_OBJECT_DIRECTORY",
		"GIT_ALTERNATE_OBJECT_DIRECTORIES",
	] {
		cmd.env_remove(stripped);
	}
	cmd.env("LC_MESSAGES", "C");
	cmd.env("GIT_OPTIONAL_LOCKS", "0");
	cmd.env("GIT_TERMINAL_PROMPT", "0");
	let mut child = cmd.spawn().map_err(|err| spawn_error(cwd, err))?;
	// Drain both pipes concurrently with the wait: a child that fills a pipe
	// buffer never exits, so waiting first would deadlock on large output.
	let stdout_reader = child
		.stdout
		.take()
		.map(|stream| std::thread::spawn(move || read_capped_sync(stream)));
	let stderr_reader = child
		.stderr
		.take()
		.map(|stream| std::thread::spawn(move || read_capped_sync(stream)));

	let deadline = std::time::Instant::now() + SYNC_TIMEOUT;
	let status = loop {
		match child.try_wait() {
			Ok(Some(status)) => break Ok(status),
			Ok(None) if std::time::Instant::now() >= deadline => {
				terminate_sync(&mut child);
				let _ = child.wait();
				break Err(Error::CliTimeout { command: format!("git {}", argv.join(" ")) });
			},
			Ok(None) => std::thread::sleep(Duration::from_millis(10)),
			Err(err) => {
				terminate_sync(&mut child);
				let _ = child.wait();
				break Err(Error::Io(err));
			},
		}
	};
	let stdout = join_reader(stdout_reader)?;
	let stderr = join_reader(stderr_reader)?;
	let status = status?;
	Ok(CliOutput { exit_code: status.code().unwrap_or(-1), stdout, stderr })
}

/// Read a synchronous pipe to completion with the same cap/truncation contract
/// as [`read_capped`].
fn read_capped_sync(mut stream: impl std::io::Read) -> Result<String> {
	let mut retained: Vec<u8> = Vec::new();
	let mut buf = [0u8; 8 * 1024];
	let mut truncated = false;
	loop {
		let n = stream.read(&mut buf).map_err(Error::Io)?;
		if n == 0 {
			break;
		}
		if truncated {
			continue;
		}
		let remaining = OUTPUT_LIMIT_BYTES - retained.len();
		if n <= remaining {
			retained.extend_from_slice(&buf[..n]);
		} else {
			retained.extend_from_slice(&buf[..remaining]);
			truncated = true;
		}
	}
	let mut text = String::from_utf8_lossy(&retained).into_owned();
	if truncated {
		text.push_str(TRUNCATION_MARKER);
	}
	Ok(text)
}

fn join_reader(handle: Option<std::thread::JoinHandle<Result<String>>>) -> Result<String> {
	let Some(handle) = handle else {
		return Ok(String::new());
	};
	handle
		.join()
		.map_err(|_| Error::backend("git subprocess", "output reader thread panicked"))?
}

fn spawn_error(cwd: &Path, err: std::io::Error) -> Error {
	if err.kind() == std::io::ErrorKind::NotFound {
		// A deleted cwd also surfaces as spawn ENOENT; only blame the binary
		// when the working directory actually exists.
		if cwd.exists() {
			return Error::Unavailable {
				feature: "configured `git` CLI executable was not found; this operation needs an \
				          explicit external git binary"
					.to_owned(),
			};
		}
		return Error::backend(
			"git spawn",
			format!("working directory does not exist: {}", cwd.display()),
		);
	}
	// Android W^X / restrictive storage reports a non-executable binary as
	// EACCES, and a bad interpreter as ENOEXEC (8). Retrying cannot help, so
	// the caller sees the same typed unavailable error as a missing binary.
	if err.kind() == std::io::ErrorKind::PermissionDenied
		|| (cfg!(unix) && err.raw_os_error() == Some(8))
	{
		return Error::Unavailable {
			feature: format!(
				"`git` CLI cannot be executed ({}); this operation needs an executable external git \
				 binary",
				err
			),
		};
	}
	Error::Io(err)
}

/// Read a stream to completion, capping retention at [`OUTPUT_LIMIT_BYTES`]
/// while continuing to drain so the child never blocks on a full pipe.
async fn read_capped(mut stream: impl tokio::io::AsyncRead + Unpin) -> Result<String> {
	let mut retained: Vec<u8> = Vec::new();
	let mut buf = [0u8; 8 * 1024];
	let mut truncated = false;
	loop {
		let n = stream.read(&mut buf).await.map_err(Error::Io)?;
		if n == 0 {
			break;
		}
		if truncated {
			continue;
		}
		let remaining = OUTPUT_LIMIT_BYTES - retained.len();
		if n <= remaining {
			retained.extend_from_slice(&buf[..n]);
		} else {
			retained.extend_from_slice(&buf[..remaining]);
			truncated = true;
		}
	}
	let mut text = String::from_utf8_lossy(&retained).into_owned();
	if truncated {
		text.push_str(TRUNCATION_MARKER);
	}
	Ok(text)
}

/// SIGTERM the group, grace period, then SIGKILL; the direct child is killed
/// last so a group-less platform (Windows) still terminates it.
async fn terminate(child: &mut tokio::process::Child) {
	if let Some(pgid) = child.id().and_then(|pid| i32::try_from(pid).ok())
		&& pi_sys::process::kill_process_group(pgid, pi_sys::process::TERM_SIGNAL)
	{
		// The root may exit while descendants in its group survive; the KILL
		// wave still runs so nothing is left behind.
		let _ = tokio::time::timeout(TERMINATE_GRACE, child.wait()).await;
		let _ = pi_sys::process::kill_process_group(pgid, pi_sys::process::KILL_SIGNAL);
	}
	let _ = child.kill().await;
	let _ = tokio::time::timeout(TERMINATE_GRACE, child.wait()).await;
}

/// Blocking counterpart of [`terminate`] for render-path sync invocations:
/// group SIGTERM, a short grace poll, group SIGKILL, then the direct child.
pub(super) fn terminate_sync(child: &mut std::process::Child) {
	let Ok(pgid) = i32::try_from(child.id()) else {
		let _ = child.kill();
		return;
	};
	if pi_sys::process::kill_process_group(pgid, pi_sys::process::TERM_SIGNAL) {
		let deadline = std::time::Instant::now() + SYNC_TERMINATE_GRACE;
		while std::time::Instant::now() < deadline {
			match child.try_wait() {
				Ok(Some(_)) | Err(_) => break,
				Ok(None) => std::thread::sleep(Duration::from_millis(10)),
			}
		}
		// Group members may outlive the root; escalate regardless.
		let _ = pi_sys::process::kill_process_group(pgid, pi_sys::process::KILL_SIGNAL);
	}
	let _ = child.kill();
}

// ═══════════════════════════════════════════════════════════════════════════
// Network operations (public API)
// ═══════════════════════════════════════════════════════════════════════════

impl GitRepo {
	/// Push the current branch (branch-scoped: never follows tags).
	///
	/// `--no-follow-tags` overrides a user's `push.followTags = true`, which
	/// would otherwise ride every reachable annotated tag along with the
	/// branch — rejected refs on remotes the user cannot tag (e.g. PR-head
	/// forks) would fail the call after the branch itself already updated.
	pub async fn push(
		&self,
		options: &PushOptions,
		cancel: Option<CancellationToken>,
	) -> Result<()> {
		let mut args = vec!["push".to_owned(), "--no-follow-tags".to_owned()];
		if options.force_with_lease {
			args.push("--force-with-lease".to_owned());
		}
		if let Some(remote) = &options.remote {
			args.push(remote.clone());
		}
		if let Some(refspec) = &options.refspec {
			args.push(refspec.clone());
		}
		run_checked(self.root(), &args, &RunOptions {
			git_bin: self.git_bin().map(Path::to_path_buf),
			timeout: Some(NETWORK_TIMEOUT),
			cancel,
			..RunOptions::default()
		})
		.await?;
		Ok(())
	}

	/// Fetch `+source:target` from a remote.
	pub async fn fetch(
		&self,
		remote: &str,
		source: &str,
		target: &str,
		timeout: Option<Duration>,
		cancel: Option<CancellationToken>,
	) -> Result<()> {
		let args = vec!["fetch".to_owned(), remote.to_owned(), format!("+{source}:{target}")];
		run_checked(self.root(), &args, &RunOptions {
			git_bin: self.git_bin().map(Path::to_path_buf),
			timeout: Some(timeout.unwrap_or(NETWORK_TIMEOUT)),
			cancel,
			..RunOptions::default()
		})
		.await?;
		Ok(())
	}
}

/// Clone `url` into `target_dir`, removing the partial clone on any failure.
///
/// Shallow (`--depth 1 --single-branch`) unless a specific SHA is pinned:
/// a shallow clone only fetches the tip, so checking out a non-tip commit
/// would fail with "reference is not a tree".
pub async fn clone(
	url: &str,
	target_dir: &Path,
	options: &CloneOptions,
	cancel: Option<CancellationToken>,
) -> Result<()> {
	validate_clone_options(options)?;
	let git_bin = resolve_git_bin(None)?;
	let Some(git_bin) = git_bin else {
		return Err(missing_git_bin_error());
	};
	let absolute = std::path::absolute(target_dir)?;
	let parent = absolute
		.parent()
		.map_or_else(|| absolute.clone(), Path::to_owned);
	tokio::fs::create_dir_all(&parent).await?;
	// Only a destination this call created may be cleaned up on failure: a
	// pre-existing (possibly non-empty) directory belongs to the user.
	let preexisting = tokio::fs::symlink_metadata(&absolute).await.is_ok();

	let shallow = options.sha.is_none();
	let mut args = vec!["clone".to_owned()];
	if shallow {
		args.push("--depth".to_owned());
		args.push("1".to_owned());
	}
	if let Some(ref_name) = &options.ref_name {
		args.push("--branch".to_owned());
		args.push(ref_name.clone());
		args.push("--single-branch".to_owned());
	} else if shallow {
		args.push("--single-branch".to_owned());
	}
	args.push(url.to_owned());
	args.push(absolute.to_string_lossy().into_owned());

	let run_options = RunOptions {
		git_bin: Some(git_bin.clone()),
		timeout: Some(options.timeout.unwrap_or(NETWORK_TIMEOUT)),
		cancel: cancel.clone(),
		..RunOptions::default()
	};
	let outcome = run_checked(&parent, &args, &run_options).await;
	if let Err(err) = outcome {
		if !preexisting {
			let _ = tokio::fs::remove_dir_all(&absolute).await;
		}
		return Err(err);
	}

	if let Some(sha) = &options.sha {
		let checkout = run_checked(&absolute, &["checkout".to_owned(), sha.clone()], &RunOptions {
			git_bin: Some(git_bin),
			cancel,
			..RunOptions::default()
		})
		.await;
		if checkout.is_err() {
			if !preexisting {
				let _ = tokio::fs::remove_dir_all(&absolute).await;
			}
			return Err(Error::backend(
				"git clone",
				format!("failed to checkout SHA {sha} in cloned repository {url}"),
			));
		}
	}
	Ok(())
}

/// Validate clone options before any filesystem or subprocess side effect.
fn validate_clone_options(options: &CloneOptions) -> Result<()> {
	if let Some(ref_name) = options.ref_name.as_deref() {
		validate_clone_ref_name(ref_name)?;
	}
	if let Some(sha) = options.sha.as_deref() {
		validate_clone_sha(sha)?;
	}
	Ok(())
}

/// Clone SHAs must be a full 40- or 64-character hex object id (never an
/// option-looking argument).
fn validate_clone_sha(sha: &str) -> Result<()> {
	if sha.starts_with('-') {
		return Err(Error::backend(
			"git clone",
			format!("refusing clone SHA starting with '-': {sha:?}"),
		));
	}
	let valid =
		(sha.len() == 40 || sha.len() == 64) && sha.bytes().all(|byte| byte.is_ascii_hexdigit());
	if !valid {
		return Err(Error::backend(
			"git clone",
			format!("invalid clone SHA (expected 40 or 64 hex characters): {sha:?}"),
		));
	}
	Ok(())
}

/// Clone branch/tag names must not be empty, option-like, traversal-shaped,
/// or contain whitespace/control characters.
fn validate_clone_ref_name(name: &str) -> Result<()> {
	let unsafe_ref = name.is_empty()
		|| name.starts_with('-')
		|| name.contains("..")
		|| name.chars().any(|ch| ch.is_control() || ch.is_whitespace());
	if unsafe_ref {
		return Err(Error::backend("git clone", format!("unsafe clone ref name: {name:?}")));
	}
	Ok(())
}

#[cfg(test)]
mod clone_validation_tests {
	use super::*;

	fn clone_options(ref_name: Option<&str>, sha: Option<&str>) -> CloneOptions {
		CloneOptions {
			ref_name: ref_name.map(str::to_owned),
			sha: sha.map(str::to_owned),
			..CloneOptions::default()
		}
	}

	#[test]
	fn clone_sha_requires_full_hex_and_rejects_option_like_values() {
		for sha in ["a".repeat(40), "0123456789abcdef".repeat(4), "F".repeat(64)] {
			assert!(
				validate_clone_options(&clone_options(None, Some(&sha))).is_ok(),
				"expected valid SHA: {sha}"
			);
		}
		let invalid = [
			String::new(),
			"abc".to_owned(),
			format!("-{}", "a".repeat(39)),
			"g".repeat(40),
			"a".repeat(39),
			"a".repeat(41),
			"a".repeat(63),
			"a".repeat(65),
			"--upload-pack=evil".to_owned(),
		];
		for sha in invalid {
			assert!(
				validate_clone_options(&clone_options(None, Some(&sha))).is_err(),
				"expected invalid SHA: {sha:?}"
			);
		}
	}

	#[test]
	fn clone_ref_name_rejects_unsafe_values() {
		for name in [
			"",
			"-main",
			"--upload-pack=evil",
			"feature..main",
			"branch name",
			"branch\tname",
			"branch\nname",
			"branch\u{7f}name",
		] {
			assert!(
				validate_clone_options(&clone_options(Some(name), None)).is_err(),
				"expected unsafe ref name: {name:?}"
			);
		}
		for name in ["main", "feature/foo", "release-1.2.3", "v1.0.0"] {
			assert!(
				validate_clone_options(&clone_options(Some(name), None)).is_ok(),
				"expected safe ref name: {name}"
			);
		}
	}

	#[tokio::test]
	async fn clone_rejects_invalid_options_before_creating_target() {
		let temp = tempfile::tempdir().unwrap();
		let target = temp.path().join("nested").join("repo");
		let sha = "a".repeat(40);
		let bad_ref = clone(
			"https://example.invalid/repo.git",
			&target,
			&clone_options(Some("--upload-pack=evil"), Some(&sha)),
			None,
		)
		.await
		.expect_err("unsafe ref_name must be rejected");
		let bad_sha = clone(
			"https://example.invalid/repo.git",
			&target,
			&clone_options(Some("main"), Some("--upload-pack=evil")),
			None,
		)
		.await
		.expect_err("unsafe SHA must be rejected");
		assert!(matches!(bad_ref, Error::Backend { .. }), "unexpected error: {bad_ref:?}");
		assert!(matches!(bad_sha, Error::Backend { .. }), "unexpected error: {bad_sha:?}");
		assert!(!target.exists());
		assert!(!temp.path().join("nested").exists());
	}

	#[test]
	fn hardened_args_adds_no_optional_locks_only_for_reads() {
		// Wave 2 W2-TEST audit pin: the async CLI runner serves only
		// write/network operations (push/fetch/clone) which must NOT get
		// the flag, while the sync read path (run_sync) hardcodes
		// read_only=true. GIT_OPTIONAL_LOCKS=0 is set env-side for all.
		let read = hardened_args(&["status".to_owned()], true);
		assert!(read.contains(&"--no-optional-locks".to_owned()), "read args: {read:?}");
		let write = hardened_args(&["push".to_owned()], false);
		assert!(!write.contains(&"--no-optional-locks".to_owned()), "write args: {write:?}");
		let deduped = hardened_args(&["--no-optional-locks".to_owned(), "status".to_owned()], true);
		assert_eq!(
			deduped
				.iter()
				.filter(|arg| *arg == "--no-optional-locks")
				.count(),
			1,
			"flag must not duplicate: {deduped:?}"
		);
	}

	#[tokio::test]
	async fn run_requires_a_resolved_git_bin() {
		let err = run(Path::new("."), &["status".to_owned()], &RunOptions::default())
			.await
			.expect_err("missing git_bin must fail");
		assert!(matches!(err, Error::Unavailable { .. }), "unexpected error: {err:?}");
		let err = run_sync(Path::new("."), &["status".to_owned()], None)
			.expect_err("missing git_bin must fail");
		assert!(matches!(err, Error::Unavailable { .. }), "unexpected error: {err:?}");
	}
}

#[cfg(all(test, unix))]
mod tests {
	use std::{process::Stdio, time::Duration};

	use tokio::io::AsyncReadExt;

	use super::*;

	/// The timeout/cancel path must kill the whole process group: a descendant
	/// that ignores SIGTERM survives the polite wave and must fall to SIGKILL.
	/// EOF on the inherited stdout pipe proves the descendant actually died on
	/// both Linux and macOS (no `/proc` dependency).
	#[tokio::test]
	async fn terminate_kills_descendant_that_ignores_sigterm() {
		let nanos = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.expect("clock")
			.as_nanos();
		let marker =
			std::env::temp_dir().join(format!("omp-git-terminate-{}-{nanos}", std::process::id()));
		let script = format!("trap '' TERM; sleep 30 & echo $! > '{}'; exit 0", marker.display());
		let mut cmd = tokio::process::Command::new("sh");
		cmd.arg("-c")
			.arg(&script)
			.stdin(Stdio::null())
			.stdout(Stdio::piped())
			.stderr(Stdio::null());
		pi_sys::process::configure_new_process_group_tokio(&mut cmd);
		let mut child = cmd.spawn().expect("spawn stand-in");
		let mut stdout = child.stdout.take().expect("stdout piped");
		let pgid = i32::try_from(child.id().expect("pid")).expect("pid fits i32");

		// Wait for the descendant to exist before terminating, so the group is
		// non-empty when the signal waves run. The root ignores SIGTERM and
		// exits immediately after publishing the pid.
		let mut started = false;
		for _ in 0..200 {
			if let Ok(text) = std::fs::read_to_string(&marker)
				&& text.trim().parse::<i32>().is_ok()
			{
				started = true;
				break;
			}
			tokio::time::sleep(Duration::from_millis(10)).await;
		}
		let _ = std::fs::remove_file(&marker);
		assert!(started, "descendant never started");

		terminate(&mut child).await;

		// The descendant inherits the write end; EOF before the timeout proves
		// every writer in the group is gone.
		let mut discarded = Vec::new();
		let eof =
			tokio::time::timeout(Duration::from_secs(2), stdout.read_to_end(&mut discarded)).await;
		assert!(
			matches!(eof, Ok(Ok(_))),
			"descendant survived process-group {pgid} termination (stdout still open)"
		);
		assert!(child.try_wait().expect("try_wait").is_some());
	}
}
