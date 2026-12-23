//! Backend-agnostic change capture.
//!
//! Two code paths, both producing a [`Diff`] = list of [`FileChange`]:
//!
//! - **Git mode.** When `merged/.git` exists we shell `git diff --no-color
//!   HEAD` plus `git ls-files --others --exclude-standard` (for untracked),
//!   split the output on `diff --git` headers, and emit one [`FileChange`] per
//!   file. Binary entries surface as `diff: None`.
//! - **Plain mode.** No `.git`; we walk both trees in parallel, short-circuit
//!   on `(size, mtime-truncated-to-seconds)` equality, and emit a unified diff
//!   for each surviving pair via `similar`. NUL within the first 8 KiB
//!   classifies the file as binary → `diff: None`.
//!
//! Per the PAL contract: for binary files we don't materialize the bytes
//! in the patch — callers that want them read directly from `merged`
//! (for `Added`/`Modified`) or `lower` (for `Removed`).

use std::{
	collections::BTreeMap,
	fs::Metadata,
	path::{Path, PathBuf},
	time::SystemTime,
};

use tokio::process::Command;

use crate::{IsoError, IsoResult, command_failed, file_content_hash};

/// Captured changes between a `lower` baseline and a `merged` view.
#[derive(Debug, Clone, Default)]
pub struct Diff {
	pub files: Vec<FileChange>,
}

impl Diff {
	pub const fn is_empty(&self) -> bool {
		self.files.is_empty()
	}

	/// Concatenated unified-diff text for every text-representable entry.
	/// Binary entries are skipped — enumerate via [`files`](Self::files)
	/// and copy them out-of-band if you need their contents.
	pub fn unified_text(&self) -> String {
		let mut out = String::new();
		for file in &self.files {
			let Some(diff) = &file.diff else { continue };
			if diff.is_empty() {
				continue;
			}
			if !out.is_empty() && !out.ends_with('\n') {
				out.push('\n');
			}
			out.push_str(diff);
		}
		out
	}
}

/// One entry in a [`Diff`].
///
/// `path` is relative to `merged`. `diff = None` means the file is binary
/// or otherwise text-unrepresentable — copy the contents from the merged
/// tree if you need them (or skip if you only care about text).
#[derive(Debug, Clone)]
pub struct FileChange {
	pub path: PathBuf,
	pub op:   ChangeKind,
	pub diff: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
	Added,
	Modified,
	Removed,
}

/// Default backend diff: git when available, mtime-skipped walk otherwise.
pub async fn default_diff(lower: &Path, merged: &Path) -> IsoResult<Diff> {
	if is_git_tree(merged).await {
		git_diff(merged).await
	} else {
		walk_diff(lower, merged).await
	}
}

async fn is_git_tree(merged: &Path) -> bool {
	tokio::fs::symlink_metadata(merged.join(".git"))
		.await
		.is_ok()
}

// ─── git mode ───────────────────────────────────────────────────────────────

async fn git_diff(merged: &Path) -> IsoResult<Diff> {
	// `--no-color`: keep ANSI out of patch text.
	// No `--binary`: we *want* git's `Binary files … differ` placeholder
	// so we can map it to `diff: None`.
	let tracked =
		git_run(merged, &["-c", "core.quotepath=off", "diff", "--no-color", "HEAD"]).await?;

	let untracked_list = git_run(merged, &[
		"-c",
		"core.quotepath=off",
		"ls-files",
		"--others",
		"--exclude-standard",
		"-z",
	])
	.await?;

	let mut files = parse_git_diff(&tracked);

	let mut untracked_paths: Vec<&[u8]> = untracked_list
		.split(|b| *b == 0)
		.filter(|s| !s.is_empty())
		.collect();
	untracked_paths.sort_unstable();

	for path_bytes in untracked_paths {
		let path_str = std::str::from_utf8(path_bytes)
			.map_err(|err| IsoError::other(format!("untracked path is not valid UTF-8: {err}")))?;
		let one = git_run_allow_exit1(merged, &[
			"-c",
			"core.quotepath=off",
			"diff",
			"--no-color",
			"--no-index",
			git_null_path(),
			path_str,
		])
		.await?;
		files.extend(parse_git_diff(&one));
	}

	files.sort_by(|a, b| a.path.cmp(&b.path));
	Ok(Diff { files })
}

#[cfg(windows)]
const fn git_null_path() -> &'static str {
	"NUL"
}

#[cfg(not(windows))]
const fn git_null_path() -> &'static str {
	"/dev/null"
}

/// Format a failed `git` invocation, rendering a signal death as `exit ?`.
fn git_failure(args: &[&str], output: &std::process::Output) -> IsoError {
	command_failed(
		format_args!("git {}", args.join(" ")),
		output
			.status
			.code()
			.map_or_else(|| "?".into(), |c| c.to_string()),
		&output.stderr,
	)
}

async fn git_run(cwd: &Path, args: &[&str]) -> IsoResult<Vec<u8>> {
	let output = git_spawn(cwd, args).await?;
	if !output.status.success() {
		return Err(git_failure(args, &output));
	}
	Ok(output.stdout)
}

/// `git diff --no-index` returns exit code 1 when files differ — that's
/// not an error for us, treat it as success with the produced patch.
async fn git_run_allow_exit1(cwd: &Path, args: &[&str]) -> IsoResult<Vec<u8>> {
	let output = git_spawn(cwd, args).await?;
	if output.status.success() || output.status.code() == Some(1) {
		return Ok(output.stdout);
	}
	Err(git_failure(args, &output))
}

async fn git_spawn(cwd: &Path, args: &[&str]) -> IsoResult<std::process::Output> {
	let mut cmd = Command::from(crate::git_command());
	cmd.arg("-C").arg(cwd).args(args);
	cmd.stdin(std::process::Stdio::null());
	cmd.output().await.map_err(|err| {
		if err.kind() == std::io::ErrorKind::NotFound {
			IsoError::unavailable("`git` not on PATH; cannot capture diff for git-tracked tree")
		} else {
			IsoError::other(format!("spawn git: {err}"))
		}
	})
}

/// Split a `git diff` blob into per-file [`FileChange`] entries. Each
/// entry covers exactly one `diff --git a/<path> b/<path>` block. Binary
/// blocks are emitted with `diff: None`; the rest carry their original
/// unified-diff slice unchanged so `git apply` produces byte-identical
/// results downstream.
fn parse_git_diff(blob: &[u8]) -> Vec<FileChange> {
	let Ok(text) = std::str::from_utf8(blob) else {
		return Vec::new();
	};
	let mut out = Vec::<FileChange>::new();
	let iter = text.split_inclusive('\n');
	let mut buf = String::new();
	let mut header_path: Option<PathBuf> = None;
	let mut header_kind = ChangeKind::Modified;
	let mut header_binary = false;

	let flush = |buf: &mut String,
	             path: &mut Option<PathBuf>,
	             kind: &mut ChangeKind,
	             binary: &mut bool,
	             out: &mut Vec<FileChange>| {
		if let Some(p) = path.take() {
			let diff = if *binary {
				None
			} else {
				Some(std::mem::take(buf))
			};
			out.push(FileChange { path: p, op: *kind, diff });
		}
		buf.clear();
		*kind = ChangeKind::Modified;
		*binary = false;
	};

	for line in iter {
		if let Some(rest) = line.strip_prefix("diff --git ") {
			flush(&mut buf, &mut header_path, &mut header_kind, &mut header_binary, &mut out);
			let trimmed = rest.trim_end_matches('\n');
			if let Some((_, b)) = trimmed.split_once(' ') {
				let path = b.strip_prefix("b/").unwrap_or(b);
				header_path = Some(PathBuf::from(path));
			}
			buf.push_str(line);
			continue;
		}
		if header_path.is_some() {
			if line.starts_with("new file mode ") {
				header_kind = ChangeKind::Added;
			} else if line.starts_with("deleted file mode ") {
				header_kind = ChangeKind::Removed;
			} else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
				header_binary = true;
			}
			buf.push_str(line);
		}
	}
	flush(&mut buf, &mut header_path, &mut header_kind, &mut header_binary, &mut out);
	out
}

// ─── plain mode ─────────────────────────────────────────────────────────────

/// Plain-mode (non-git) diff for callers that already run on a blocking
/// thread. Same walk, mtime short-circuit, and unified rendering as
/// [`default_diff`] uses for a tree without `.git`.
pub fn plain_diff_blocking(lower: &Path, merged: &Path) -> IsoResult<Diff> {
	walk_diff_blocking(lower, merged)
}

async fn walk_diff(lower: &Path, merged: &Path) -> IsoResult<Diff> {
	let lower = lower.to_path_buf();
	let merged = merged.to_path_buf();
	tokio::task::spawn_blocking(move || walk_diff_blocking(&lower, &merged))
		.await
		.map_err(|err| IsoError::other(format!("walk_diff join: {err}")))?
}

fn walk_diff_blocking(lower: &Path, merged: &Path) -> IsoResult<Diff> {
	let lower_index = index_tree(lower)?;
	let merged_index = index_tree(merged)?;

	let mut files: Vec<FileChange> = Vec::new();

	for (rel, m_meta) in &merged_index {
		match lower_index.get(rel) {
			None => files.push(plain_change(merged, rel, ChangeKind::Added, None)?),
			Some(l_meta) => {
				if metas_equal(l_meta, m_meta) {
					continue;
				}
				// Metadata moved, but if both sides are regular files of the
				// same size, verify content before reporting: a touch (or a
				// copy that lost mtime precision) is not a change. This keeps
				// `xxh3` in the fast path instead of rendering a full diff.
				if l_meta.len() == m_meta.len()
					&& l_meta.is_file()
					&& m_meta.is_file()
					&& file_content_hash(&lower.join(rel))? == file_content_hash(&merged.join(rel))?
				{
					continue;
				}
				files.push(plain_change(merged, rel, ChangeKind::Modified, Some(lower))?);
			},
		}
	}
	for rel in lower_index.keys() {
		if !merged_index.contains_key(rel) {
			files.push(plain_change(lower, rel, ChangeKind::Removed, None)?);
		}
	}

	files.sort_by(|a, b| a.path.cmp(&b.path));
	Ok(Diff { files })
}

fn metas_equal(a: &Metadata, b: &Metadata) -> bool {
	if a.len() != b.len() {
		return false;
	}
	match (a.modified(), b.modified()) {
		(Ok(ma), Ok(mb)) => systime_eq(ma, mb),
		_ => false,
	}
}

fn systime_eq(a: SystemTime, b: SystemTime) -> bool {
	// Filesystems carry mtime at different resolutions (HFS+ seconds, APFS
	// nanos, FAT 2 seconds). Compare at second granularity so a metadata-
	// preserving copy that flushed through a coarse layer doesn't look
	// modified.
	let to_secs = |t: SystemTime| {
		t.duration_since(SystemTime::UNIX_EPOCH)
			.map_or(0, |d| d.as_secs())
	};
	to_secs(a) == to_secs(b)
}

fn index_tree(root: &Path) -> IsoResult<BTreeMap<PathBuf, Metadata>> {
	let mut out = BTreeMap::new();
	if !root.exists() {
		return Ok(out);
	}
	walk(root, root, &mut out)?;
	Ok(out)
}

fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Metadata>) -> IsoResult<()> {
	let entries = std::fs::read_dir(dir)
		.map_err(|err| IsoError::other(format!("read_dir {}: {err}", dir.display())))?;
	for entry in entries {
		let entry =
			entry.map_err(|err| IsoError::other(format!("dir entry in {}: {err}", dir.display())))?;
		let path = entry.path();
		// `file_type` never follows symlinks: a symlinked directory must not be
		// recursed into (that can leave the tree or loop forever).
		let file_type = entry
			.file_type()
			.map_err(|err| IsoError::other(format!("file_type {}: {err}", path.display())))?;
		if file_type.is_symlink() {
			// Same predicate as rcopy and plain capture. Skipping here on both
			// sides keeps an omitted link from becoming a deletion or addition.
			if crate::symlink_escapes(root, &path) {
				continue;
			}
			let meta = std::fs::symlink_metadata(&path)
				.map_err(|err| IsoError::other(format!("metadata {}: {err}", path.display())))?;
			let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
			out.insert(rel, meta);
			continue;
		}
		if file_type.is_dir() {
			walk(root, &path, out)?;
			continue;
		}
		// FIFOs, sockets, and devices: never open them (a FIFO can block
		// forever) and never treat them as mergeable content.
		if !file_type.is_file() {
			continue;
		}
		let meta = entry
			.metadata()
			.map_err(|err| IsoError::other(format!("metadata {}: {err}", path.display())))?;
		let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
		out.insert(rel, meta);
	}
	Ok(())
}

/// Build a [`FileChange`] for an entry observed by [`walk_diff_blocking`].
///
/// `op == Modified` requires `peer_root = Some(lower)` so we can read the
/// counterpart; `Added`/`Removed` only need the side we already know about.
fn plain_change(
	side: &Path,
	rel: &Path,
	op: ChangeKind,
	peer_root: Option<&Path>,
) -> IsoResult<FileChange> {
	let full = side.join(rel);
	// Symlinks (including broken ones) are reported as changed without
	// following the target: reading through a link can escape the tree.
	if is_symlink(&full)
		|| peer_root.is_some_and(|peer| is_symlink(&peer.join(rel)))
	{
		return Ok(FileChange { path: rel.to_path_buf(), op, diff: None });
	}
	// Special files never enter the index; guard direct callers too so a FIFO
	// cannot block the diff thread.
	let meta = std::fs::symlink_metadata(&full)
		.map_err(|err| IsoError::other(format!("metadata {}: {err}", full.display())))?;
	if !meta.is_file() {
		return Ok(FileChange { path: rel.to_path_buf(), op, diff: None });
	}
	let primary = std::fs::read(&full)
		.map_err(|err| IsoError::other(format!("read {}: {err}", full.display())))?;
	if looks_binary(&primary) {
		return Ok(FileChange { path: rel.to_path_buf(), op, diff: None });
	}
	let (old_bytes, new_bytes) = match op {
		ChangeKind::Added => (Vec::new(), primary),
		ChangeKind::Removed => (primary, Vec::new()),
		ChangeKind::Modified => {
			let peer = peer_root.expect("modified change requires peer root");
			let peer_full = peer.join(rel);
			let peer_bytes = std::fs::read(&peer_full)
				.map_err(|err| IsoError::other(format!("read {}: {err}", peer_full.display())))?;
			if looks_binary(&peer_bytes) {
				return Ok(FileChange { path: rel.to_path_buf(), op, diff: None });
			}
			(peer_bytes, primary)
		},
	};
	let (Ok(old_text), Ok(new_text)) =
		(std::str::from_utf8(&old_bytes), std::str::from_utf8(&new_bytes))
	else {
		return Ok(FileChange { path: rel.to_path_buf(), op, diff: None });
	};
	Ok(FileChange {
		path: rel.to_path_buf(),
		op,
		diff: Some(render_unified(rel, op, old_text, new_text)),
	})
}

fn render_unified(rel: &Path, op: ChangeKind, old: &str, new: &str) -> String {
	let rel_str = rel.to_string_lossy();
	let (from_label, to_label) = match op {
		ChangeKind::Added => (String::from("/dev/null"), format!("b/{rel_str}")),
		ChangeKind::Removed => (format!("a/{rel_str}"), String::from("/dev/null")),
		ChangeKind::Modified => (format!("a/{rel_str}"), format!("b/{rel_str}")),
	};
	use std::fmt::Write as _;
	let mut out = String::new();
	let _ = writeln!(out, "diff --git a/{rel_str} b/{rel_str}");
	match op {
		ChangeKind::Added => {
			let _ = writeln!(out, "new file mode 100644");
		},
		ChangeKind::Removed => {
			let _ = writeln!(out, "deleted file mode 100644");
		},
		ChangeKind::Modified => {},
	}
	let body = similar::TextDiff::from_lines(old, new)
		.unified_diff()
		.context_radius(3)
		.header(&from_label, &to_label)
		.to_string();
	out.push_str(&body);
	if !out.ends_with('\n') {
		out.push('\n');
	}
	out
}

fn looks_binary(bytes: &[u8]) -> bool {
	bytes.iter().take(8192).any(|&b| b == 0)
}

fn is_symlink(path: &Path) -> bool {
	std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

#[cfg(test)]
mod tests {
	use std::{
		fs,
		path::{Path, PathBuf},
		sync::atomic::{AtomicU64, Ordering},
		time::{Duration, SystemTime, UNIX_EPOCH},
	};

	use xxhash_rust::xxh3::xxh3_64;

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
				"pi-iso-diff-test-{}-{nanos}-{}",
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

	fn pair(root: &TempDirGuard) -> (PathBuf, PathBuf) {
		let lower = root.path().join("lower");
		let merged = root.path().join("merged");
		fs::create_dir_all(&lower).expect("create lower");
		fs::create_dir_all(&merged).expect("create merged");
		(lower, merged)
	}

	fn set_mtime(path: &Path, secs: u64) {
		let file = fs::OpenOptions::new()
			.write(true)
			.open(path)
			.expect("open for mtime");
		file
			.set_modified(UNIX_EPOCH + Duration::from_secs(secs))
			.expect("set mtime");
	}

	#[test]
	fn plain_diff_skips_mtime_only_change() {
		let root = TempDirGuard::new();
		let (lower, merged) = pair(&root);
		fs::write(lower.join("same.txt"), b"identical bytes\n").expect("write lower");
		fs::write(merged.join("same.txt"), b"identical bytes\n").expect("write merged");
		set_mtime(&lower.join("same.txt"), 10);
		set_mtime(&merged.join("same.txt"), 20);

		let diff = plain_diff_blocking(&lower, &merged).expect("plain diff");
		assert!(diff.is_empty(), "content-identical file reported as changed: {:?}", diff.files);
	}

	#[test]
	fn plain_diff_reports_same_size_content_change() {
		let root = TempDirGuard::new();
		let (lower, merged) = pair(&root);
		fs::write(lower.join("same.txt"), b"left\n").expect("write lower");
		fs::write(merged.join("same.txt"), b"rght\n").expect("write merged");
		set_mtime(&lower.join("same.txt"), 10);
		set_mtime(&merged.join("same.txt"), 20);

		let diff = plain_diff_blocking(&lower, &merged).expect("plain diff");
		assert_eq!(diff.files.len(), 1);
		assert_eq!(diff.files[0].op, ChangeKind::Modified);
		assert!(
			diff.files[0]
				.diff
				.as_deref()
				.is_some_and(|text| text.contains("-left"))
		);
	}

	#[cfg(unix)]
	#[test]
	fn escaping_and_broken_symlinks_are_not_reported() {
		use std::os::unix::fs::symlink;

		let root = TempDirGuard::new();
		let (lower, merged) = pair(&root);
		let outside = root.path().join("outside.txt");
		fs::write(&outside, b"secret").expect("write outside");
		// Escaping link omitted from the merged tree would otherwise look like
		// a child-side deletion of the parent link.
		symlink(&outside, lower.join("escape")).expect("escape link");
		// Broken/unresolvable links are excluded on both sides too.
		symlink("missing-target", merged.join("broken")).expect("broken link");

		let diff = plain_diff_blocking(&lower, &merged).expect("plain diff");
		assert!(
			diff.is_empty(),
			"excluded links must not become added/removed files: {:?}",
			diff.files
		);
	}

	#[cfg(unix)]
	#[test]
	fn special_files_are_ignored_without_reading() {
		use std::os::unix::net::UnixListener;

		let root = TempDirGuard::new();
		let (lower, merged) = pair(&root);
		let _socket = UnixListener::bind(lower.join("agent.sock")).expect("bind socket");
		let _merged_socket = UnixListener::bind(merged.join("agent.sock")).expect("bind socket");

		// A FIFO without a writer would block on read; the walker must skip it.
		let fifo = lower.join("pipe");
		let fifo_ready = std::process::Command::new("mkfifo")
			.arg(&fifo)
			.status()
			.is_ok_and(|status| status.success());

		let diff = plain_diff_blocking(&lower, &merged).expect("plain diff");
		assert!(
			diff.is_empty(),
			"sockets/fifos are not mergeable content (fifo created: {fifo_ready}): {:?}",
			diff.files
		);
	}

	#[test]
	fn file_content_hash_matches_xxh3_64_small_and_streamed() {
		let root = TempDirGuard::new();
		let small = root.path().join("small.bin");
		fs::write(&small, b"abc").expect("write small");
		assert_eq!(file_content_hash(&small).unwrap(), xxh3_64(b"abc"));

		// Above the one-shot cutoff, so the streaming hasher runs.
		let big_bytes = vec![0xa5_u8; 70 * 1024];
		let big = root.path().join("big.bin");
		fs::write(&big, &big_bytes).expect("write big");
		assert_eq!(file_content_hash(&big).unwrap(), xxh3_64(&big_bytes));
	}
}
