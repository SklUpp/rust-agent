//! Cross-platform fallback isolation: git worktree, or plain recursive copy.
//!
//! When `lower` is a git working tree, [`start`](IsolationBackend::start)
//! materializes `merged` via `git worktree add --detach <merged> HEAD`.
//! Stop tears it down with `git worktree remove --force`. This lets git
//! itself manage refs/index/HEAD inside `merged`, keeping
//! [`diff`](IsolationBackend::diff) on the `git diff` path.
//!
//! Otherwise we do a vanilla recursive copy, preserving file modes and
//! mtimes so the default mtime-skipping diff path stays fast. The copy is
//! budgeted ([`DEFAULT_RCOPY_MAX_BYTES`], overridable through
//! [`RCOPY_MAX_BYTES_ENV`]) and every file is byte-verified with `xxh3`.
//! Symlinks resolving outside the source root are skipped. There is no
//! file-system magic; the caller pays full filesystem-copy cost up front
//! and an `rm -rf` on teardown.

use std::path::Path;

use async_trait::async_trait;

use crate::{
	BackendKind, IsoError, IsoResult, IsolationBackend, ProbeResult, command_failed,
	file_content_hash, fsutil,
};

/// Default ceiling on the number of regular-file bytes the non-git recursive
/// fallback will copy. A larger workspace needs the copy budget raised
/// explicitly instead of silently filling the disk.
pub const DEFAULT_RCOPY_MAX_BYTES: u64 = 1024 * 1024 * 1024;

/// Environment override for [`DEFAULT_RCOPY_MAX_BYTES`], parsed as a decimal
/// byte count.
pub const RCOPY_MAX_BYTES_ENV: &str = "PI_ISO_RCOPY_MAX_BYTES";

pub struct RcopyBackend;

#[async_trait]
impl IsolationBackend for RcopyBackend {
	fn kind(&self) -> BackendKind {
		BackendKind::Rcopy
	}

	fn probe(&self) -> ProbeResult {
		// Pure-stdlib fallback path is always available. We don't probe for
		// `git` here because the non-git branch doesn't need it; the git
		// branch will surface a clear unavailable-error if `lower` is a git
		// tree but `git` is missing from PATH.
		ProbeResult::available()
	}

	fn start(&self, lower: &Path, merged: &Path) -> IsoResult<()> {
		let lower = fsutil::canonical_existing_dir(lower, "rcopy source")?;
		let merged = fsutil::absolutize(merged)?;
		prepare_destination(&merged)?;
		if is_git_worktree(&lower) {
			git_worktree_add(&lower, &merged)?;
			// `worktree add --detach HEAD` lands on a clean checkout. Aragent
			// (and friends) expect `merged` to mirror `lower`'s **live**
			// working tree, so seed the index + working tree + untracked
			// files exactly as they exist in lower. No applyBaseline call
			// in the caller — every backend's post-`start` invariant is
			// the same.
			seed_dirty_state(&lower, &merged)
		} else {
			recursive_copy(&lower, &merged)
		}
	}

	fn stop(&self, merged: &Path) -> IsoResult<()> {
		// Best-effort: if we recognise this path as a registered worktree,
		// use git to remove it (so the parent repo's worktree list stays
		// consistent). Otherwise just rm -rf.
		if is_git_worktree(merged) {
			let _ = git_worktree_remove(merged);
		}
		match std::fs::remove_dir_all(merged) {
			Ok(()) => Ok(()),
			Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
			Err(err) => Err(IsoError::other(format!("unable to remove {}: {err}", merged.display()))),
		}
	}
}

fn prepare_destination(merged: &Path) -> IsoResult<()> {
	if let Some(parent) = merged.parent() {
		std::fs::create_dir_all(parent)
			.map_err(|err| IsoError::other(format!("create parent of {}: {err}", merged.display())))?;
	}
	match std::fs::remove_dir_all(merged) {
		Ok(()) => {},
		Err(err) if err.kind() == std::io::ErrorKind::NotFound => {},
		Err(err) => {
			return Err(IsoError::other(format!(
				"unable to clear {} before rcopy: {err}",
				merged.display()
			)));
		},
	}
	Ok(())
}

fn is_git_worktree(path: &Path) -> bool {
	// A regular working tree has `.git` as a dir; a linked worktree has it
	// as a `gitdir: …` text file. Either way, presence of `.git` is the
	// signal git itself uses.
	std::fs::symlink_metadata(path.join(".git")).is_ok()
}

/// Materialize a detached worktree of `lower` at `merged`.
///
/// Runs in-process through `pi-vcs`; the git CLI is reached only when the
/// in-process backend cannot run at all ([`pi_vcs::Error::Unsupported`], e.g. a
/// reftable repository). Real failures surface instead of being retried
/// through a second code path.
fn git_worktree_add(lower: &Path, merged: &Path) -> IsoResult<()> {
	let repo = pi_vcs::detect(lower).map_err(|err| {
		IsoError::other(format!("detect git repository at {}: {err}", lower.display()))
	})?;
	// The caller gated on `.git` existing, so `None` means pi-vcs could not
	// parse that pointer; let the CLI report it in its own words.
	let Some(repo) = repo else {
		return git_worktree_add_cli(lower, merged);
	};
	match repo.as_git().worktree_add(merged, "HEAD", true) {
		Ok(()) => Ok(()),
		Err(pi_vcs::Error::Unsupported { .. }) => git_worktree_add_cli(lower, merged),
		Err(err) => Err(IsoError::other(format!("git worktree add: {err}"))),
	}
}

fn git_worktree_add_cli(lower: &Path, merged: &Path) -> IsoResult<()> {
	let output = crate::git_command()
		.arg("-C")
		.arg(lower)
		.args(["worktree", "add", "--detach"])
		.arg(merged)
		.arg("HEAD")
		.stdin(std::process::Stdio::null())
		.stdout(std::process::Stdio::piped())
		.stderr(std::process::Stdio::piped())
		.output()
		.map_err(|err| {
			if git_spawn_unavailable(&err) {
				IsoError::unavailable(
					"`git` cannot be executed; rcopy cannot materialise a worktree from a git source",
				)
			} else {
				IsoError::other(format!("spawn git worktree add: {err}"))
			}
		})?;
	if output.status.success() {
		return Ok(());
	}
	Err(command_failed("git worktree add", output.status.code().unwrap_or(-1), &output.stderr))
}

/// Unregister and delete the worktree at `merged`, in-process when possible.
///
/// Same fallback rule as [`git_worktree_add`]: the CLI only covers
/// [`pi_vcs::Error::Unsupported`].
fn git_worktree_remove(merged: &Path) -> IsoResult<()> {
	let repo = pi_vcs::detect(merged).map_err(|err| {
		IsoError::other(format!("detect git repository at {}: {err}", merged.display()))
	})?;
	let Some(repo) = repo else {
		return git_worktree_remove_cli(merged);
	};
	match repo.as_git().worktree_remove(merged, true) {
		Ok(_) => Ok(()),
		Err(pi_vcs::Error::Unsupported { .. }) => git_worktree_remove_cli(merged),
		Err(err) => Err(IsoError::other(format!("git worktree remove: {err}"))),
	}
}

fn git_worktree_remove_cli(merged: &Path) -> IsoResult<()> {
	let output = crate::git_command()
		.arg("-C")
		.arg(merged)
		.args(["worktree", "remove", "--force"])
		.arg(merged)
		.stdin(std::process::Stdio::null())
		.stdout(std::process::Stdio::piped())
		.stderr(std::process::Stdio::piped())
		.output()
		.map_err(|err| {
			if git_spawn_unavailable(&err) {
				IsoError::unavailable(
					"`git` cannot be executed; rcopy cannot unregister a worktree from a git source",
				)
			} else {
				IsoError::other(format!("spawn git worktree remove: {err}"))
			}
		})?;
	if output.status.success() {
		return Ok(());
	}
	Err(command_failed("git worktree remove", output.status.code().unwrap_or(-1), &output.stderr))
}

/// Replicate `lower`'s live working tree on top of a freshly-checked-out
/// worktree at `merged`. Three passes mirror what `git status` would
/// report at `lower`:
///
///  1. **Staged** — `git diff --binary --cached` from lower, applied to both
///     the index and the working tree of `merged`.
///  2. **Unstaged** — `git diff --binary` from lower, applied to the working
///     tree only.
///  3. **Untracked** — every path listed by `git ls-files --others
///     --exclude-standard -z` from lower, recursively copied into the same
///     relative location under `merged`.
///
/// Result: `git status` inside `merged` reports the same dirty set as
/// `lower` at the moment `start()` was called, so the rest of the PAL
/// contract ("merged mirrors lower's live working tree") holds for
/// rcopy on git inputs too.
fn seed_dirty_state(lower: &Path, merged: &Path) -> IsoResult<()> {
	let staged = git_diff_patch(lower, true)?;
	if !staged.is_empty() {
		git_apply(merged, &staged, true)?;
		git_apply(merged, &staged, false)?;
	}

	let unstaged = git_diff_patch(lower, false)?;
	if !unstaged.is_empty() {
		git_apply(merged, &unstaged, false)?;
	}

	let untracked = git_capture(lower, &["ls-files", "--others", "--exclude-standard", "-z"])?;
	for path_bytes in untracked.split(|b| *b == 0) {
		if path_bytes.is_empty() {
			continue;
		}
		let rel = std::str::from_utf8(path_bytes)
			.map_err(|err| IsoError::other(format!("untracked path is not valid UTF-8: {err}")))?;
		let src = lower.join(rel);
		let dst = merged.join(rel);
		if let Some(parent) = dst.parent() {
			std::fs::create_dir_all(parent)
				.map_err(|err| IsoError::other(format!("create {}: {err}", parent.display())))?;
		}
		copy_path(lower, &src, &dst)?;
	}

	Ok(())
}

/// Spawn failures that mean the external git CLI cannot be executed at all:
/// missing, non-executable (Android W^X EACCES), or an invalid interpreter
/// (ENOEXEC = 8). Retrying the same operation cannot succeed.
fn git_spawn_unavailable(err: &std::io::Error) -> bool {
	matches!(
		err.kind(),
		std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
	) || (cfg!(unix) && err.raw_os_error() == Some(8))
}

fn git_capture(cwd: &Path, args: &[&str]) -> IsoResult<Vec<u8>> {
	let output = crate::git_command()
		.arg("-C")
		.arg(cwd)
		.args(args)
		.stdin(std::process::Stdio::null())
		.stdout(std::process::Stdio::piped())
		.stderr(std::process::Stdio::piped())
		.output()
		.map_err(|err| {
			if git_spawn_unavailable(&err) {
				IsoError::unavailable(
					"`git` cannot be executed; rcopy cannot seed dirty state from a git source",
				)
			} else {
				IsoError::other(format!("spawn git {}: {err}", args.first().unwrap_or(&"<args>")))
			}
		})?;
	if !output.status.success() {
		return Err(command_failed(
			format_args!("git {}", args.join(" ")),
			output.status.code().unwrap_or(-1),
			&output.stderr,
		));
	}
	Ok(output.stdout)
}

/// Capture `git diff --binary [--cached]` as patch bytes.
///
/// Deliberately stays on the CLI, matching `pi-agent`'s `git_diff_bytes`
/// (`crates/pi-agent/src/tools/task_isolation.rs:766`). `pi_vcs::diff_text`
/// renders a lossy `String`, skips dirty `SubmoduleModification` entries, and
/// runs Git attribute filters that `pi_vcs::apply_patch` does not reproduce
/// when it rewrites raw worktree bytes; any of those gaps would seed the wrong
/// state with no error. Only the exact CLI bytes are trusted.
fn git_diff_patch(cwd: &Path, cached: bool) -> IsoResult<Vec<u8>> {
	let args: &[&str] = if cached {
		&["diff", "--binary", "--no-color", "--cached"]
	} else {
		&["diff", "--binary", "--no-color"]
	};
	git_capture(cwd, args)
}

fn git_apply(cwd: &Path, patch: &[u8], cached: bool) -> IsoResult<()> {
	let extra: &[&str] = if cached { &["--cached"] } else { &[] };
	git_apply_with_program(Path::new("git"), cwd, patch, extra)
}

fn git_apply_with_program(
	program: &Path,
	cwd: &Path,
	patch: &[u8],
	extra: &[&str],
) -> IsoResult<()> {
	use std::io::{Read as _, Write as _};
	let mut command = crate::git_command_for(program);
	let mut child = command
		.arg("-C")
		.arg(cwd)
		.args(["apply", "--binary", "--whitespace=nowarn"])
		.args(extra)
		.stdin(std::process::Stdio::piped())
		.stdout(std::process::Stdio::null())
		.stderr(std::process::Stdio::piped())
		.spawn()
		.map_err(|err| {
			if git_spawn_unavailable(&err) {
				IsoError::unavailable(
					"`git` cannot be executed; rcopy cannot seed dirty state from a git source",
				)
			} else {
				IsoError::other(format!("spawn git apply: {err}"))
			}
		})?;
	let mut stderr = child
		.stderr
		.take()
		.ok_or_else(|| IsoError::other("git apply: child stderr was not piped".to_string()))?;
	let stderr_reader = std::thread::Builder::new()
		.name("pi-iso-git-apply-stderr".to_string())
		.spawn(move || {
			let mut bytes = Vec::new();
			stderr.read_to_end(&mut bytes).map(|_| bytes)
		})
		.map_err(|err| IsoError::other(format!("spawn git apply stderr reader: {err}")))?;
	let write_result = {
		let mut stdin = child
			.stdin
			.take()
			.ok_or_else(|| IsoError::other("git apply: child stdin was not piped".to_string()))?;
		let result = stdin.write_all(patch);
		drop(stdin);
		result
	};
	let status = child
		.wait()
		.map_err(|err| IsoError::other(format!("wait git apply: {err}")))?;
	let stderr = stderr_reader
		.join()
		.map_err(|_| IsoError::other("wait git apply: stderr reader panicked".to_string()))?
		.map_err(|err| IsoError::other(format!("read git apply stderr: {err}")))?;
	if status.success() {
		write_result.map_err(|err| IsoError::other(format!("write patch to git apply: {err}")))?;
		return Ok(());
	}
	Err(command_failed("git apply", status.code().unwrap_or(-1), &stderr))
}

/// Copy a single path (regular file, symlink, or directory) from `src`
/// to `dst`, preserving mode and mtime on supported platforms. Used by
/// the untracked-files pass; directories are recursed via the existing
/// [`copy_dir_contents`] helper. Symlinks that resolve outside `root` are
/// skipped: copying them would hand the merged view a path out of the
/// source tree.
fn copy_path(root: &Path, src: &Path, dst: &Path) -> IsoResult<()> {
	let meta = std::fs::symlink_metadata(src)
		.map_err(|err| IsoError::other(format!("stat {}: {err}", src.display())))?;
	let file_type = meta.file_type();
	if file_type.is_symlink() {
		fsutil::copy_symlink_confined(src, dst, root)
	} else if file_type.is_dir() {
		std::fs::create_dir_all(dst)
			.map_err(|err| IsoError::other(format!("create {}: {err}", dst.display())))?;
		copy_dir_contents(root, src, dst)?;
		copy_file_mtime(src, dst);
		Ok(())
	} else if file_type.is_file() {
		copy_file_verified(src, dst)
	} else {
		// FIFOs, sockets, and devices have no copyable content; opening one
		// could block forever.
		Ok(())
	}
}

/// Copy a regular file and verify the destination bytes with `xxh3`.
fn copy_file_verified(src: &Path, dst: &Path) -> IsoResult<()> {
	std::fs::copy(src, dst).map_err(|err| {
		IsoError::other(format!("copy {} -> {}: {err}", src.display(), dst.display()))
	})?;
	copy_file_mtime(src, dst);
	let want = file_content_hash(src)?;
	let got = file_content_hash(dst)?;
	if want != got {
		let _ = std::fs::remove_file(dst);
		return Err(IsoError::other(format!(
			"copy verification failed for {} -> {} (xxh3 {want:016x} != {got:016x})",
			src.display(),
			dst.display()
		)));
	}
	Ok(())
}

/// Recursive copy preserving file modes (unix) and mtimes on both unix
/// and windows. We don't use `std::fs::copy` for the final mtime fix-up
/// because `copy` already preserves mtime on the macOS/Linux platforms we
/// care about — but we still set it explicitly to keep behaviour
/// consistent across hosts where the stdlib promise is weaker.
///
/// The tree is size-checked before the first byte is copied, so an
/// unbounded workspace fails without filling the destination disk.
fn recursive_copy(lower: &Path, merged: &Path) -> IsoResult<()> {
	recursive_copy_with_cap(lower, merged, rcopy_max_bytes()?)
}

fn rcopy_max_bytes() -> IsoResult<u64> {
	match std::env::var(RCOPY_MAX_BYTES_ENV) {
		Ok(raw) => raw
			.trim()
			.parse::<u64>()
			.map_err(|err| IsoError::other(format!("invalid {RCOPY_MAX_BYTES_ENV}={raw:?}: {err}"))),
		Err(std::env::VarError::NotPresent) => Ok(DEFAULT_RCOPY_MAX_BYTES),
		Err(err) => Err(IsoError::other(format!("read {RCOPY_MAX_BYTES_ENV}: {err}"))),
	}
}

fn recursive_copy_with_cap(lower: &Path, merged: &Path, max_bytes: u64) -> IsoResult<()> {
	// A canonical root lets `symlink_escapes` compare like with like.
	let lower = std::fs::canonicalize(lower).unwrap_or_else(|_| lower.to_path_buf());
	check_tree_budget(&lower, max_bytes)?;
	std::fs::create_dir_all(merged)
		.map_err(|err| IsoError::other(format!("create {}: {err}", merged.display())))?;
	let result = copy_dir_contents(&lower, &lower, merged);
	if result.is_err() {
		let _ = std::fs::remove_dir_all(merged);
	}
	result
}

/// Sum regular-file sizes under `dir` and fail as soon as the copy budget
/// is exceeded. Symlinks carry no copied bytes (and escaping ones are
/// skipped), so they are ignored.
fn check_tree_budget(root: &Path, max_bytes: u64) -> IsoResult<()> {
	let mut total = 0_u64;
	check_dir_budget(root, root, max_bytes, &mut total)
}

fn check_dir_budget(root: &Path, dir: &Path, max_bytes: u64, total: &mut u64) -> IsoResult<()> {
	let entries = std::fs::read_dir(dir)
		.map_err(|err| IsoError::other(format!("read_dir {}: {err}", dir.display())))?;
	for entry in entries {
		let entry =
			entry.map_err(|err| IsoError::other(format!("dir entry in {}: {err}", dir.display())))?;
		let file_type = entry
			.file_type()
			.map_err(|err| IsoError::other(format!("file_type {}: {err}", entry.path().display())))?;
		if file_type.is_symlink() {
			continue;
		}
		if file_type.is_dir() {
			check_dir_budget(root, &entry.path(), max_bytes, total)?;
		} else if file_type.is_file() {
			let len = entry
				.metadata()
				.map_err(|err| IsoError::other(format!("metadata {}: {err}", entry.path().display())))?
				.len();
			*total = total.saturating_add(len);
			if *total > max_bytes {
				return Err(IsoError::other(format!(
					"rcopy of {} exceeds the {max_bytes}-byte copy budget; raise {RCOPY_MAX_BYTES_ENV}",
					root.display()
				)));
			}
		}
	}
	Ok(())
}

fn copy_dir_contents(root: &Path, src: &Path, dst: &Path) -> IsoResult<()> {
	let entries = std::fs::read_dir(src)
		.map_err(|err| IsoError::other(format!("read_dir {}: {err}", src.display())))?;
	for entry in entries {
		let entry =
			entry.map_err(|err| IsoError::other(format!("dir entry in {}: {err}", src.display())))?;
		let file_type = entry
			.file_type()
			.map_err(|err| IsoError::other(format!("file_type {}: {err}", entry.path().display())))?;
		let src_path = entry.path();
		let dst_path = dst.join(entry.file_name());
		if file_type.is_symlink() {
			fsutil::copy_symlink_confined(&src_path, &dst_path, root)?;
		} else if file_type.is_dir() {
			std::fs::create_dir_all(&dst_path)
				.map_err(|err| IsoError::other(format!("create {}: {err}", dst_path.display())))?;
			copy_dir_contents(root, &src_path, &dst_path)?;
			copy_file_mtime(&src_path, &dst_path);
		} else if file_type.is_file() {
			copy_file_verified(&src_path, &dst_path)?;
		}
	}
	Ok(())
}

/// Mirror `src`'s timestamps onto `dst`. Applies to directories as well as
/// regular files: an mtime is metadata, not content. Failures are ignored —
/// the timestamp only feeds [`crate::diff`]'s `(size, mtime)` shortcut, it is
/// never a correctness requirement.
fn copy_file_mtime(src: &Path, dst: &Path) {
	let Ok(meta) = std::fs::metadata(src) else {
		return;
	};
	let _ = fsutil::set_times_nofollow(dst, &meta);
}

#[cfg(test)]
mod tests {
	use std::{
		fs,
		path::{Path, PathBuf},
		sync::atomic::{AtomicU64, Ordering},
		time::{SystemTime, UNIX_EPOCH},
	};

	use super::*;

	struct TempDirGuard(PathBuf);

	impl TempDirGuard {
		fn new() -> Self {
			static COUNTER: AtomicU64 = AtomicU64::new(0);
			let nanos = SystemTime::now()
				.duration_since(UNIX_EPOCH)
				.expect("system time should be after epoch")
				.as_nanos();
			let dir = std::env::temp_dir().join(format!(
				"pi-iso-rcopy-test-{}-{nanos}-{}",
				std::process::id(),
				COUNTER.fetch_add(1, Ordering::Relaxed)
			));
			fs::create_dir_all(&dir).expect("create temp test directory");
			Self(dir)
		}

		fn path(&self) -> &Path {
			&self.0
		}
	}

	impl Drop for TempDirGuard {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.0);
		}
	}

	/// Absolute path of the `sh` a test script's shebang must name.
	///
	/// Termux has no `/bin/sh`, so resolve through `PATH` like a real exec
	/// would and keep `/bin/sh` as the conventional last resort.
	#[cfg(unix)]
	fn shell_path() -> PathBuf {
		use std::os::unix::fs::PermissionsExt as _;

		if let Some(path) = std::env::var_os("PATH") {
			for dir in std::env::split_paths(&path) {
				let candidate = dir.join("sh");
				let executable = candidate
					.metadata()
					.is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0);
				// `#!` requires an absolute interpreter path and `PATH` may
				// hold relative entries (`.` / `./bin`), so canonicalize.
				if executable && let Ok(resolved) = candidate.canonicalize() {
					return resolved;
				}
			}
		}
		PathBuf::from("/bin/sh")
	}

	#[cfg(unix)]
	#[test]
	fn git_apply_drains_stderr_while_writing_stdin() {
		use std::os::unix::fs::PermissionsExt as _;

		let root = TempDirGuard::new();
		let fake_git = root.path().join("git");
		let script = format!(
			"#!{}\nprintf 'simulated apply failure\\n' >&2\nyes x | head -c 4194304 >&2\ncat \
			 >/dev/null\nexit 42\n",
			shell_path().display()
		);
		fs::write(&fake_git, script).expect("write fake git");
		fs::set_permissions(&fake_git, fs::Permissions::from_mode(0o755))
			.expect("make fake git executable");

		let patch = vec![b'p'; 4 * 1024 * 1024];
		let err = git_apply_with_program(&fake_git, root.path(), &patch, &[])
			.expect_err("fake git apply should fail after consuming stdin");
		let message = err.to_string();
		assert!(message.starts_with("git apply (exit 42): simulated apply failure"));
	}

	fn plain_source(root: &TempDirGuard) -> PathBuf {
		let source = root.path().join("src");
		fs::create_dir_all(&source).expect("create source");
		source
	}

	#[test]
	fn recursive_copy_rejects_tree_over_budget_before_copying() {
		let root = TempDirGuard::new();
		let source = plain_source(&root);
		fs::write(source.join("payload.bin"), vec![b'x'; 100]).expect("write payload");
		let merged = root.path().join("merged");

		let err =
			recursive_copy_with_cap(&source, &merged, 50).expect_err("over-budget tree must fail");
		assert!(err.to_string().contains("copy budget"), "{err}");
		assert!(!merged.exists(), "failed preflight must not create the destination");
	}

	#[test]
	fn recursive_copy_verifies_content_and_preserves_files() {
		let root = TempDirGuard::new();
		let source = plain_source(&root);
		fs::write(source.join("payload.txt"), b"hello rcopy").expect("write payload");
		fs::create_dir_all(source.join("nested")).expect("create nested");
		fs::write(source.join("nested/deep.txt"), b"deep").expect("write deep");
		let merged = root.path().join("merged");

		recursive_copy_with_cap(&source, &merged, DEFAULT_RCOPY_MAX_BYTES)
			.expect("within-budget tree must copy");
		assert_eq!(fs::read(merged.join("payload.txt")).unwrap(), b"hello rcopy");
		assert_eq!(fs::read(merged.join("nested/deep.txt")).unwrap(), b"deep");
	}

	#[cfg(unix)]
	#[test]
	fn recursive_copy_skips_symlinks_that_escape_the_source() {
		let root = TempDirGuard::new();
		let source = plain_source(&root);
		let source = fs::canonicalize(&source).expect("canonical source");
		let outside = root.path().join("outside.txt");
		fs::write(&outside, b"secret").expect("write outside file");
		fs::write(source.join("inside.txt"), b"inside").expect("write inside file");
		std::os::unix::fs::symlink("inside.txt", source.join("inside-link"))
			.expect("create inside symlink");
		std::os::unix::fs::symlink(&outside, source.join("escape-link"))
			.expect("create escape symlink");
		let merged = root.path().join("merged");

		recursive_copy_with_cap(&source, &merged, DEFAULT_RCOPY_MAX_BYTES)
			.expect("copy with symlinks");

		assert!(merged.join("inside-link").symlink_metadata().is_ok());
		assert!(
			merged.join("escape-link").symlink_metadata().is_err(),
			"escaping symlink must not be recreated"
		);
	}

	/// `GIT_DIR` and `GIT_INDEX_FILE` are process-global, so the assertion
	/// body runs in a child re-invocation of this test binary: mutating them
	/// here (even with `unsafe`) would race every other test that shells out
	/// to git. The parent hands the child the same test name, the override
	/// values, and the lower repo path, then checks the foreign repo is
	/// byte-identical afterwards.
	#[test]
	fn git_capture_ignores_inherited_git_dir_and_index() {
		const CHILD: &str = "PI_ISO_RCOPY_GIT_ENV_CHILD";
		const LOWER: &str = "PI_ISO_RCOPY_GIT_ENV_LOWER";
		if std::env::var_os(CHILD).is_some() {
			let lower = PathBuf::from(std::env::var_os(LOWER).expect("child lower repo path"));
			let git_dir = git_capture(&lower, &["rev-parse", "--absolute-git-dir"])
				.expect("rev-parse --absolute-git-dir");
			let git_dir =
				PathBuf::from(String::from_utf8(git_dir).expect("utf-8 git dir").trim());
			assert_eq!(
				fs::canonicalize(&git_dir).unwrap(),
				fs::canonicalize(lower.join(".git")).unwrap(),
				"git_capture resolved the foreign repository named by GIT_DIR"
			);
			let tracked = git_capture(&lower, &["ls-files", "-z"]).expect("ls-files");
			assert_eq!(
				tracked, b"lower.txt\0",
				"git_capture read the foreign repository's index"
			);
			assert!(
				git_diff_patch(&lower, false).expect("git diff").is_empty(),
				"git diff must compare lower's worktree against lower's index"
			);
			return;
		}

		let root = TempDirGuard::new();
		let lower = root.path().join("lower");
		let foreign = root.path().join("foreign");
		init_git_repo(&lower, "lower.txt");
		init_git_repo(&foreign, "foreign.txt");
		let foreign_git = foreign.join(".git");
		let foreign_index = foreign_git.join("index");
		let index_before = fs::read(&foreign_index).expect("read foreign index");
		let entries_before = dir_names(&foreign_git);

		let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
			.args([
				"--exact",
				"rcopy::tests::git_capture_ignores_inherited_git_dir_and_index",
			])
			.env(CHILD, "1")
			.env(LOWER, &lower)
			.env("GIT_DIR", &foreign_git)
			.env("GIT_INDEX_FILE", &foreign_index)
			.output()
			.expect("spawn child test process");
		let stdout = String::from_utf8_lossy(&output.stdout);
		assert!(
			output.status.success() && stdout.contains("1 passed"),
			"child assertion failed:\n{stdout}\n{}",
			String::from_utf8_lossy(&output.stderr)
		);
		assert_eq!(
			fs::read(&foreign_index).expect("read foreign index"),
			index_before,
			"inherited GIT_INDEX_FILE was rewritten by a git child"
		);
		assert_eq!(
			dir_names(&foreign_git),
			entries_before,
			"inherited GIT_DIR gained or lost entries"
		);
	}

	fn init_git_repo(dir: &Path, tracked: &str) {
		fs::create_dir_all(dir).expect("create repo dir");
		for args in [
			&["init", "-q"][..],
			&["config", "user.name", "Test"],
			&["config", "user.email", "test@example.com"],
		] {
			git_in(dir, args);
		}
		fs::write(dir.join(tracked), "base\n").expect("write tracked file");
		git_in(dir, &["add", tracked]);
		git_in(dir, &["commit", "-qm", "base"]);
	}

	fn git_in(dir: &Path, args: &[&str]) {
		let output = crate::git_command()
			.arg("-C")
			.arg(dir)
			.args(args)
			.output()
			.expect("spawn git");
		assert!(
			output.status.success(),
			"git {args:?} in {}: {}",
			dir.display(),
			String::from_utf8_lossy(&output.stderr)
		);
	}

	fn dir_names(dir: &Path) -> Vec<std::ffi::OsString> {
		let mut names: Vec<_> = fs::read_dir(dir)
			.expect("read dir")
			.map(|entry| entry.expect("dir entry").file_name())
			.collect();
		names.sort();
		names
	}
}
