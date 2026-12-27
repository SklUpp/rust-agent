//! Shared synchronous atomic-write primitive for the workspace and
//! blob-store adapters.
//!
//! One implementation owns the safety-critical sequence both
//! callers need: exclusive temp file in the target directory →
//! chunked write → `sync_all` → mode → atomic rename → parent-dir
//! sync. Callers keep their own policy (workspace containment,
//! mode choice, and async abort guard; blob dedupe and racing-put
//! tolerance) and pass it in via [`AtomicWriteOptions`].
//!
//! Invariants:
//! - The temp file is created with `create_new` in the target's directory,
//!   retrying over unique tags (bounded), so the rename stays on one filesystem
//!   and never follows a pre-planted path.
//! - Bytes land in 64 KiB chunks with a cancellation check before each chunk; a
//!   cancelled or failed write removes the temp file (best-effort) and leaves
//!   the target untouched.
//! - `sync_all` precedes the rename, and the requested mode is re-applied to
//!   the temp path after the sync but before the rename, so umask cannot strip
//!   preserved permission or special bits from the landed file.
//! - The rename is the commit point. The temp guard is disarmed immediately
//!   after it, so a parent-dir sync failure can never delete the landed file.
//! - [`DirSync::BestEffort`] ignores dir-sync errors (workspace legacy);
//!   [`DirSync::Required`] propagates them (blob legacy: the rename has landed,
//!   so a racing-put caller tolerates an already-existing target).

use std::{
	fs,
	io::{self, Write},
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const CHUNK_BYTES: usize = 64 * 1024;
const MAX_TEMP_ATTEMPTS: usize = 64;

/// Parent-directory sync applied after the rename commits.
#[derive(Clone, Copy)]
pub(crate) enum DirSync {
	/// Best-effort: open the parent and `sync_all` it, ignore errors.
	BestEffort,
	/// Required: propagate parent-sync errors to the caller.
	Required,
}

/// Per-write policy for [`atomic_write_sync`]. Both production
/// callers fill every field; there are no implicit defaults hiding
/// a mode or sync choice.
pub(crate) struct AtomicWriteOptions<'a> {
	/// Unix permission bits (special bits included) applied at temp
	/// creation and re-applied after `sync_all`, before the rename.
	/// `None` creates the temp `0o600` on unix and applies nothing
	/// further; ignored on non-unix, matching both legacy callers.
	pub(crate) mode:        Option<u32>,
	/// How the parent directory is synced after the rename.
	pub(crate) sync_dir:    DirSync,
	/// Polled before the temp write, before each chunk, after the
	/// sync, and immediately before the rename.
	pub(crate) cancelled:   &'a AtomicBool,
	/// When set, the rename runs under this gate (see
	/// [`CommitGate`]). `None` renames after a plain flag check.
	pub(crate) commit_gate: Option<&'a CommitGate>,
}

#[derive(Default)]
struct CommitState {
	cancelled: bool,
	committed: bool,
}

/// Cancel-vs-rename gate shared by the blocking writer and an
/// [`AbortGuard`]. Single-use: one gate per write attempt.
///
/// The rename runs while holding the lock and sets `committed`
/// before releasing it. [`CommitGate::abort`] takes the same
/// lock: if it runs first it sets `cancelled` and the writer
/// refuses to rename; if the writer commits first, `abort` sees
/// `committed` and leaves the landed file alone. A bare
/// `AtomicBool` check immediately before the rename cannot close
/// that window (cancellation could land between check and
/// rename), which is why the workspace's async abort guard arms
/// this gate instead of only flipping the flag the chunk loop
/// polls.
#[derive(Default)]
pub(crate) struct CommitGate {
	state: Mutex<CommitState>,
}

impl CommitGate {
	pub(crate) fn new() -> Self {
		Self::default()
	}

	/// Marks the write cancelled unless it already committed.
	pub(crate) fn abort(&self) {
		let mut lock = self.lock();
		if !lock.committed {
			lock.cancelled = true;
		}
	}

	fn lock(&self) -> std::sync::MutexGuard<'_, CommitState> {
		self
			.state
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn rename(&self, temp_path: &Path, target: &Path, cancelled: &AtomicBool) -> io::Result<()> {
		let mut lock = self.lock();
		if lock.cancelled || cancelled.load(Ordering::SeqCst) {
			return Err(cancelled_error());
		}
		fs::rename(temp_path, target)?;
		lock.committed = true;
		Ok(())
	}
}

/// Drops the write token on future drop/cancellation so a detached
/// blocking worker cannot rename after its caller stopped waiting.
/// Flipping the flag alone only stops the chunk loop promptly;
/// arming the [`CommitGate`] is what closes the rename race.
pub(crate) struct AbortGuard {
	cancelled: Option<Arc<AtomicBool>>,
	gate:      Option<Arc<CommitGate>>,
}

impl AbortGuard {
	pub(crate) fn new(cancelled: Arc<AtomicBool>, gate: Arc<CommitGate>) -> Self {
		Self { cancelled: Some(cancelled), gate: Some(gate) }
	}

	pub(crate) fn disarm(&mut self) {
		self.cancelled = None;
		self.gate = None;
	}
}

impl Drop for AbortGuard {
	fn drop(&mut self) {
		if let Some(cancelled) = self.cancelled.take() {
			cancelled.store(true, Ordering::SeqCst);
		}
		if let Some(gate) = self.gate.take() {
			gate.abort();
		}
	}
}

/// Guard that removes a temporary file on drop unless disarmed
/// (disarm happens immediately after a successful rename).
struct TempFileGuard {
	path: Option<PathBuf>,
}

impl TempFileGuard {
	fn new(path: PathBuf) -> Self {
		Self { path: Some(path) }
	}

	fn disarm(&mut self) {
		self.path = None;
	}
}

impl Drop for TempFileGuard {
	fn drop(&mut self) {
		if let Some(path) = self.path.take() {
			let _ = fs::remove_file(path);
		}
	}
}

fn cancelled_error() -> io::Error {
	io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

fn check_cancelled(cancelled: &AtomicBool) -> io::Result<()> {
	if cancelled.load(Ordering::SeqCst) {
		return Err(cancelled_error());
	}
	Ok(())
}

fn create_exclusive_temp(target: &Path, mode: Option<u32>) -> io::Result<(PathBuf, fs::File)> {
	let dir = target
		.parent()
		.filter(|parent| !parent.as_os_str().is_empty())
		.unwrap_or_else(|| Path::new("."));

	#[cfg(unix)]
	let create_mode = mode.map_or(0o600, |bits| bits & 0o7777);
	#[cfg(not(unix))]
	let _ = mode;

	for _ in 0..MAX_TEMP_ATTEMPTS {
		let nanos = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.map_or(0, |duration| duration.as_nanos() as u64);
		let tag = nanos
			.wrapping_mul(0x517c_c1b7_2722_0a95)
			.wrapping_add(TEMP_COUNTER.fetch_add(1, Ordering::Relaxed))
			.wrapping_add((std::process::id() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
		let path = dir.join(format!(".aragent-{tag:016x}.tmp"));

		let mut options = fs::OpenOptions::new();
		options.write(true).create_new(true);
		#[cfg(unix)]
		options.mode(create_mode);

		match options.open(&path) {
			Ok(file) => return Ok((path, file)),
			Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
			Err(error) => return Err(error),
		}
	}
	Err(io::Error::new(io::ErrorKind::AlreadyExists, "could not allocate a unique temporary file"))
}

fn apply_mode(path: &Path, mode: u32) -> io::Result<()> {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o7777))
	}
	#[cfg(not(unix))]
	{
		let _ = (path, mode);
		Ok(())
	}
}

fn sync_parent_dir(target: &Path) -> io::Result<()> {
	let parent = target
		.parent()
		.filter(|parent| !parent.as_os_str().is_empty())
		.unwrap_or_else(|| Path::new("."));
	fs::File::open(parent)?.sync_all()
}

/// Atomically replaces `target` with `bytes` (see module docs for
/// the invariants). On error before the rename the temp file is
/// removed and `target` is untouched; on error from the rename
/// itself the temp file is likewise removed. With
/// [`DirSync::Required`] a post-rename dir-sync error is returned
/// even though the file has landed — callers that tolerate an
/// existing target (racing blob puts) check for it themselves.
pub(crate) fn atomic_write_sync(
	target: &Path,
	bytes: &[u8],
	options: &AtomicWriteOptions<'_>,
) -> io::Result<()> {
	check_cancelled(options.cancelled)?;

	let (temp_path, mut temp_file) = create_exclusive_temp(target, options.mode)?;
	let mut guard = TempFileGuard::new(temp_path.clone());

	for chunk in bytes.chunks(CHUNK_BYTES) {
		check_cancelled(options.cancelled)?;
		temp_file.write_all(chunk)?;
	}
	temp_file.flush()?;
	temp_file.sync_all()?;
	drop(temp_file);

	check_cancelled(options.cancelled)?;
	if let Some(mode) = options.mode {
		apply_mode(&temp_path, mode)?;
	}

	match options.commit_gate {
		Some(gate) => gate.rename(&temp_path, target, options.cancelled)?,
		None => {
			check_cancelled(options.cancelled)?;
			fs::rename(&temp_path, target)?;
		},
	}
	guard.disarm();

	match options.sync_dir {
		DirSync::BestEffort => {
			let _ = sync_parent_dir(target);
		},
		DirSync::Required => sync_parent_dir(target)?,
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn temp_root(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("{name}-{}", aragent_engine::unique_id("t")));
		fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	fn options<'a>(cancelled: &'a AtomicBool) -> AtomicWriteOptions<'a> {
		AtomicWriteOptions { mode: None, sync_dir: DirSync::BestEffort, cancelled, commit_gate: None }
	}

	fn temp_litter(dir: &Path) -> Vec<String> {
		fs::read_dir(dir)
			.expect("read dir")
			.flatten()
			.map(|entry| entry.file_name().to_string_lossy().into_owned())
			.filter(|name| name.starts_with(".aragent-"))
			.collect()
	}

	#[test]
	fn write_replaces_in_chunks_applies_mode_and_leaves_no_temp() {
		let dir = temp_root("aragent-atomic-write");
		let target = dir.join("file.bin");
		fs::write(&target, b"old").expect("seed target");
		// >64 KiB so the chunked path runs more than once.
		let payload: Vec<u8> = (0..200_000u32).map(|value| (value % 251) as u8).collect();
		let cancelled = AtomicBool::new(false);
		let gate = CommitGate::new();
		let mut write_options = options(&cancelled);
		write_options.mode = Some(0o664);
		write_options.commit_gate = Some(&gate);

		atomic_write_sync(&target, &payload, &write_options).expect("atomic write");

		assert_eq!(fs::read(&target).expect("read target"), payload);
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt;
			let mode = fs::metadata(&target).expect("meta").permissions().mode() & 0o7777;
			assert_eq!(mode, 0o664, "mode re-applied after sync, before rename");
		}
		assert!(temp_litter(&dir).is_empty(), "temp guard disarmed after rename");
		// The gate recorded the commit; a later abort cannot
		// retroactively cancel the landed write.
		gate.abort();
		let state = gate.lock();
		assert!(state.committed && !state.cancelled, "commit wins over late abort");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn cancelled_write_leaves_original_intact_and_no_temp() {
		let dir = temp_root("aragent-atomic-cancelled");
		let target = dir.join("file.txt");
		fs::write(&target, b"original").expect("seed target");
		let cancelled = AtomicBool::new(true);

		let error = atomic_write_sync(&target, b"replacement", &options(&cancelled))
			.expect_err("pre-cancelled write must fail");

		assert_eq!(error.kind(), io::ErrorKind::Interrupted);
		assert_eq!(fs::read(&target).expect("read target"), b"original");
		assert!(temp_litter(&dir).is_empty(), "no temp litter: {:?}", temp_litter(&dir));
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn gate_abort_before_rename_leaves_original_intact_and_no_temp() {
		let dir = temp_root("aragent-atomic-gate");
		let target = dir.join("file.txt");
		fs::write(&target, b"original").expect("seed target");
		// Abort lands before the writer reaches the rename: the
		// fully written temp must be rejected under the gate lock
		// (even though the chunk-loop flag was never flipped) and
		// the guard must remove it.
		let cancelled = AtomicBool::new(false);
		let gate = CommitGate::new();
		gate.abort();
		let mut write_options = options(&cancelled);
		write_options.commit_gate = Some(&gate);

		let error = atomic_write_sync(&target, b"replacement", &write_options)
			.expect_err("gate-aborted write must fail at rename");

		assert_eq!(error.kind(), io::ErrorKind::Interrupted);
		assert_eq!(fs::read(&target).expect("read target"), b"original");
		assert!(temp_litter(&dir).is_empty(), "written temp removed: {:?}", temp_litter(&dir));
		let _ = fs::remove_dir_all(&dir);
	}
}
