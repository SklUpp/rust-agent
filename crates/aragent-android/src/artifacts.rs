//! Filesystem-backed [`ArtifactStore`] for app-private session artifacts.
//!
//! Adapted from the `artifact://` reference implementation in
//! `crates/pi-agent/src/tools/internal_urls_artifact.rs` (numeric per-session
//! ids, `<id>.log` names, `O_NOFOLLOW` descriptor-relative opens, caller-owned
//! roots, 8 MiB full-content cap, chunked cancel-aware streaming), reworked for
//! the engine seam:
//! - one shared store rooted at `<sessions_dir>/artifacts/<session_id>`,
//!   constructed once by the workspace manager and passed through
//!   [`aragent_engine::ArtifactStore`];
//! - every id is validated as an ASCII digit string before it reaches the
//!   filesystem, and every path stays under a canonical [`ContainedRoot`];
//! - errors carry fixed wording only: no host path appears in an `ApiError`,
//!   tool content, or details;
//! - `resolve` returns identity/size metadata only, never a backing path;
//!   `read_ranges` streams the verified descriptor in 64 KiB chunks with a
//!   cancellation check between chunks and rejects unbounded raw reads past
//!   [`MAX_INLINE_ARTIFACT_BYTES`] with a ranged-read hint.
//!
//! Writes reuse the app's atomic-write discipline (`atomic_write_sync`:
//! exclusive temp, `sync_all`, mode `0o600`, rename, parent-dir sync). A new
//! store reseeds its next-id counter from the session's existing `<digits>.log`
//! files, so restarting a session never reuses an id.

use std::{
	collections::HashMap,
	fs,
	io::Read,
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
};

use aragent_engine::{
	ApiError, ArtifactMeta, ArtifactRef, ArtifactStore, CancelSignal, ErrorCode, LineRange,
	MAX_INLINE_ARTIFACT_BYTES, ReadRangeSlice, ReadRangesResult, ResolvedArtifact, Result,
	is_cancelled, merge_line_ranges, validate_session_id,
};
use async_trait::async_trait;

use crate::{
	atomic_write::{AtomicWriteOptions, DirSync, atomic_write_sync},
	paths::{ContainedRoot, set_dir_mode},
};

const FILE_MODE: u32 = 0o600;
const LOG_SUFFIX: &str = ".log";

/// Hard per-artifact write cap for `put` (spilled tool output is
/// bounded far below this by the kernel/shell caps; the cap exists so
/// a buggy caller cannot fill the app-private store in one call).
const MAX_ARTIFACT_PUT_BYTES: usize = 32 * 1024 * 1024;
/// Whole-store disk budget across all sessions. `put` rejects (does
/// not evict) past the budget — reads of existing artifacts stay
/// valid, and the engine output binder degrades to inline elision.
const MAX_ARTIFACT_STORE_BYTES: u64 = 256 * 1024 * 1024;

struct Inner {
	sessions_dir: PathBuf,
	/// Next candidate id per session; protected across concurrent puts.
	next_ids:     Mutex<HashMap<String, u64>>,
	budget_bytes: u64,
}

/// App-private artifact store shared across workspaces for one process.
#[derive(Clone)]
pub struct FsArtifactStore {
	inner: Arc<Inner>,
}

impl FsArtifactStore {
	#[must_use]
	pub fn new(sessions_dir: PathBuf) -> Self {
		Self {
			inner: Arc::new(Inner {
				sessions_dir,
				next_ids: Mutex::new(HashMap::new()),
				budget_bytes: MAX_ARTIFACT_STORE_BYTES,
			}),
		}
	}

	/// Total bytes of stored artifacts (regular `.log` files only,
	/// symlinks skipped) — the budget scan for `put`.
	fn stored_bytes(&self) -> u64 {
		let root = self.artifacts_root();
		let mut total: u64 = 0;
		let Ok(sessions) = fs::read_dir(&root) else {
			return 0;
		};
		for session in sessions.flatten() {
			if !session.file_type().is_ok_and(|kind| kind.is_dir()) {
				continue;
			}
			let Ok(files) = fs::read_dir(session.path()) else {
				continue;
			};
			for file in files.flatten() {
				let is_log = file.file_name().to_string_lossy().ends_with(LOG_SUFFIX);
				if is_log && file.file_type().is_ok_and(|kind| kind.is_file()) {
					total = total.saturating_add(file.metadata().map(|m| m.len()).unwrap_or(0));
				}
			}
		}
		total
	}

	fn artifacts_root(&self) -> PathBuf {
		self.inner.sessions_dir.join("artifacts")
	}

	fn ensure_root(&self) -> Result<ContainedRoot> {
		let root_path = self.artifacts_root();
		fs::create_dir_all(&root_path)
			.map_err(|_| ApiError::internal("artifact storage is unavailable"))?;
		set_dir_mode(&root_path);
		ContainedRoot::new(&root_path)
			.map_err(|_| ApiError::internal("artifact storage is unavailable"))
	}

	fn contained_session(&self, session_id: &str) -> Result<ContainedRoot> {
		validate_session_id(session_id)?;
		let root_path = self.artifacts_root();
		let root = ContainedRoot::new(&root_path).map_err(|error| match error.kind() {
			std::io::ErrorKind::NotFound => {
				ApiError::new(ErrorCode::NotFound, "No artifacts directory found")
			},
			_ => ApiError::internal("artifact storage is unavailable"),
		})?;
		let dir = root.root().join(session_id);
		match fs::symlink_metadata(&dir) {
			Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {},
			Ok(_) => return Err(ApiError::internal("artifact storage is unavailable")),
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
				return Err(ApiError::new(ErrorCode::NotFound, "No artifacts directory found"));
			},
			Err(_) => return Err(ApiError::internal("artifact storage is unavailable")),
		}
		let session = ContainedRoot::new(&dir).map_err(|error| match error.kind() {
			std::io::ErrorKind::NotFound => {
				ApiError::new(ErrorCode::NotFound, "No artifacts directory found")
			},
			_ => ApiError::internal("artifact storage is unavailable"),
		})?;
		if !session.root().starts_with(root.root()) {
			return Err(ApiError::internal("artifact storage is unavailable"));
		}
		Ok(session)
	}

	fn create_session(&self, session_id: &str) -> Result<ContainedRoot> {
		validate_session_id(session_id)?;
		let root = self.ensure_root()?;
		let dir = root.root().join(session_id);
		match fs::symlink_metadata(&dir) {
			Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {},
			Ok(_) => return Err(ApiError::internal("artifact storage is unavailable")),
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => match fs::create_dir(&dir) {
				Ok(()) => set_dir_mode(&dir),
				Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {},
				Err(_) => return Err(ApiError::internal("artifact write failed")),
			},
			Err(_) => return Err(ApiError::internal("artifact write failed")),
		}
		let session =
			ContainedRoot::new(&dir).map_err(|_| ApiError::internal("artifact write failed"))?;
		if !session.root().starts_with(root.root()) {
			return Err(ApiError::internal("artifact write failed"));
		}
		Ok(session)
	}

	fn put_sync(
		&self,
		session_id: &str,
		bytes: &[u8],
		meta: &ArtifactMeta,
		cancel: &CancelSignal,
	) -> Result<ArtifactRef> {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		if bytes.len() > MAX_ARTIFACT_PUT_BYTES {
			return Err(ApiError::invalid_request(format!(
				"artifact exceeds the {MAX_ARTIFACT_PUT_BYTES}-byte write cap"
			)));
		}
		if self.stored_bytes().saturating_add(bytes.len() as u64) > self.inner.budget_bytes {
			return Err(ApiError::internal("artifact storage budget exceeded"));
		}
		let contained = self.create_session(session_id)?;
		let id = {
			let mut next = self
				.inner
				.next_ids
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			let entry = next
				.entry(session_id.to_string())
				.or_insert_with(|| scan_next_id(contained.root()));
			let mut candidate = *entry;
			loop {
				let name = format!("{candidate}{LOG_SUFFIX}");
				if !contained.root().join(&name).exists() {
					*entry = candidate.saturating_add(1);
					break candidate;
				}
				candidate = candidate.saturating_add(1);
				if candidate == u64::MAX {
					return Err(ApiError::internal("artifact id space exhausted"));
				}
			}
		};
		let target = contained.root().join(format!("{id}{LOG_SUFFIX}"));
		// Reviewer F4: observe LIVE cancellation during the write. The
		// cancel watch channel has no blocking wait, so a short-lived
		// watcher thread polls `borrow()` and flips the shared flag the
		// atomic writer checks per chunk; joined before returning.
		let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(is_cancelled(cancel)));
		let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
		let watcher = {
			let flip = std::sync::Arc::clone(&cancelled);
			let stop = std::sync::Arc::clone(&stop);
			let mut watch_rx = cancel.clone();
			std::thread::spawn(move || {
				while !stop.load(std::sync::atomic::Ordering::Relaxed) {
					if *watch_rx.borrow() {
						flip.store(true, std::sync::atomic::Ordering::Relaxed);
						break;
					}
					std::thread::sleep(std::time::Duration::from_millis(5));
				}
			})
		};
		let write_result = atomic_write_sync(&target, bytes, &AtomicWriteOptions {
			mode:        Some(FILE_MODE),
			sync_dir:    DirSync::Required,
			cancelled:   &cancelled,
			commit_gate: None,
		});
		stop.store(true, std::sync::atomic::Ordering::Relaxed);
		let _ = watcher.join();
		// Live cancellation during the write reports Cancelled, not
		// Internal: the watcher flag is the same signal
		// the atomic writer aborted on.
		write_result.map_err(|_| {
			if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
				ApiError::cancelled()
			} else {
				ApiError::internal("artifact write failed")
			}
		})?;
		let content_type = if meta.content_type.is_empty() {
			"text/plain".to_string()
		} else {
			meta.content_type.clone()
		};
		Ok(ArtifactRef { id: id.to_string(), size: bytes.len() as u64, content_type })
	}

	fn open_verified(&self, session_id: &str, id: &str) -> Result<(fs::File, u64)> {
		validate_session_id(session_id)?;
		validate_artifact_id(id)?;
		let contained = self.contained_session(session_id)?;
		let available = list_artifact_ids(contained.root())?;
		if !available.iter().any(|known| known == id) {
			return Err(available_error(id, available));
		}
		let file = open_artifact_file(contained.root(), &format!("{id}{LOG_SUFFIX}"))?;
		let metadata = file
			.metadata()
			.map_err(|_| ApiError::internal("artifact storage is unavailable"))?;
		if metadata.is_dir() {
			return Err(ApiError::invalid_request(format!(
				"Artifact {id} resolved to a directory, not a file"
			)));
		}
		if !metadata.is_file() {
			return Err(ApiError::invalid_request(format!("Artifact {id} is not a regular file")));
		}
		Ok((file, metadata.len()))
	}

	fn resolve_sync(&self, session_id: &str, id: &str) -> Result<ResolvedArtifact> {
		let (_file, size) = self.open_verified(session_id, id)?;
		Ok(ResolvedArtifact {
			id: id.to_string(),
			size,
			content_type: "text/plain".to_string(),
			immutable: true,
		})
	}

	fn read_ranges_sync(
		&self,
		session_id: &str,
		id: &str,
		ranges: &[LineRange],
		raw: bool,
		cancel: &CancelSignal,
	) -> Result<ReadRangesResult> {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		let merged = merge_line_ranges(ranges)?;
		let (file, size) = self.open_verified(session_id, id)?;
		if raw
			&& merged.len() == 1
			&& merged[0].start == 1
			&& merged[0].end.is_none()
			&& size > MAX_INLINE_ARTIFACT_BYTES
		{
			return Err(ApiError::invalid_request(format!(
				"Unbounded raw read blocked for artifact://{id} ({size} bytes). Use \
				 artifact://{id}:raw:1-3000 for bounded verbatim chunks or artifact://{id}:1-3000 for \
				 range reads."
			)));
		}
		stream_ranges(id, file, &merged, cancel)
	}

	/// Remove one session's artifact directory and its retained next-id
	/// counter. Best-effort: absent or non-directory entries and
	/// containment refusals leave the store untouched, and a swapped
	/// symlink is never followed out of the store.
	fn dispose_session_sync(&self, session_id: &str) {
		if validate_session_id(session_id).is_err() {
			return;
		}
		let Ok(root) = ContainedRoot::new(&self.artifacts_root()) else {
			return;
		};
		let dir = root.root().join(session_id);
		let Ok(meta) = fs::symlink_metadata(&dir) else {
			return;
		};
		if !meta.is_dir() || meta.file_type().is_symlink() {
			return;
		}
		let Ok(contained) = ContainedRoot::new(&dir) else {
			return;
		};
		if !contained.root().starts_with(root.root()) {
			return;
		}
		if let Err(error) = fs::remove_dir_all(contained.root()) {
			tracing::warn!(ev = "artifacts.dispose_failed", sid = %session_id, error = %error);
			return;
		}
		// Counter cleared only after the directory is gone, so a
		// refused/failed disposal leaves the store untouched.
		self
			.inner
			.next_ids
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.remove(session_id);
	}
}

fn validate_artifact_id(id: &str) -> Result<()> {
	if id.is_empty() {
		return Err(ApiError::invalid_request("artifact:// URL requires a numeric ID: artifact://0"));
	}
	if !id.bytes().all(|byte| byte.is_ascii_digit()) {
		return Err(ApiError::invalid_request(format!("artifact:// ID must be numeric, got: {id}")));
	}
	Ok(())
}

fn scan_next_id(root: &Path) -> u64 {
	let mut max: Option<u64> = None;
	if let Ok(entries) = fs::read_dir(root) {
		for entry in entries.flatten() {
			let Some(name) = entry.file_name().to_str().map(str::to_string) else {
				continue;
			};
			let Some(stem) = name.strip_suffix(LOG_SUFFIX) else {
				continue;
			};
			if stem.is_empty() || !stem.bytes().all(|byte| byte.is_ascii_digit()) {
				continue;
			}
			if let Ok(value) = stem.parse::<u64>() {
				max = Some(max.map_or(value, |current| current.max(value)));
			}
		}
	}
	max.map_or(0, |value| value.saturating_add(1))
}

fn list_artifact_ids(root: &Path) -> Result<Vec<String>> {
	let entries = fs::read_dir(root).map_err(|error| match error.kind() {
		std::io::ErrorKind::NotFound => {
			ApiError::new(ErrorCode::NotFound, "No artifacts directory found")
		},
		_ => ApiError::internal("artifact storage is unavailable"),
	})?;
	let mut ids = Vec::new();
	for entry in entries {
		let entry = entry.map_err(|_| ApiError::internal("artifact storage is unavailable"))?;
		let Some(name) = entry.file_name().to_str().map(str::to_string) else {
			continue;
		};
		let Some(stem) = name.strip_suffix(LOG_SUFFIX) else {
			continue;
		};
		if !stem.is_empty() && stem.bytes().all(|byte| byte.is_ascii_digit()) {
			ids.push(stem.to_string());
		}
	}
	Ok(ids)
}

fn available_error(id: &str, mut available: Vec<String>) -> ApiError {
	available.sort_by_key(|value| value.parse::<u64>().unwrap_or(u64::MAX));
	available.dedup();
	let list = if available.is_empty() {
		"none".to_string()
	} else {
		available.join(", ")
	};
	ApiError::new(ErrorCode::NotFound, format!("Artifact {id} not found. Available: {list}"))
}

/// Open one artifact entry below `root` without following a symlink at either
/// the root or the leaf, so a swapped link cannot redirect the read outside the
/// session's artifact store. Ported from
/// `crates/pi-agent/src/tools/internal_urls_artifact.rs::open_artifact_file`
/// with fixed error wording (no host paths).
#[cfg(unix)]
fn open_artifact_file(root: &Path, name: &str) -> Result<fs::File> {
	use std::{
		ffi::CString,
		os::{
			fd::{AsRawFd, FromRawFd, OwnedFd},
			unix::ffi::OsStrExt,
		},
	};

	let root_c = CString::new(root.as_os_str().as_bytes())
		.map_err(|_| ApiError::internal("artifact storage is unavailable"))?;
	let name_c = CString::new(name).map_err(|_| ApiError::invalid_request("invalid artifact id"))?;
	// SAFETY: `root_c` is NUL-terminated and the returned fd is owned here.
	let root_fd = unsafe {
		libc::open(
			root_c.as_ptr(),
			libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
		)
	};
	if root_fd < 0 {
		let error = std::io::Error::last_os_error();
		return Err(match error.kind() {
			std::io::ErrorKind::NotFound => {
				ApiError::new(ErrorCode::NotFound, "No artifacts directory found")
			},
			_ => ApiError::internal("artifact storage is unavailable"),
		});
	}
	// SAFETY: `root_fd` is a fresh descriptor owned by `directory`.
	let directory = unsafe { OwnedFd::from_raw_fd(root_fd) };
	// SAFETY: `directory` is open and `name_c` is NUL-terminated. `O_NONBLOCK`
	// keeps a FIFO from parking the worker in `open`; the caller still rejects
	// non-regular files.
	let fd = unsafe {
		libc::openat(
			directory.as_raw_fd(),
			name_c.as_ptr(),
			libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
		)
	};
	if fd < 0 {
		let error = std::io::Error::last_os_error();
		return Err(match error.kind() {
			std::io::ErrorKind::NotFound => ApiError::new(ErrorCode::NotFound, "Artifact not found"),
			_ => ApiError::internal("artifact storage is unavailable"),
		});
	}
	// SAFETY: fresh descriptor, ownership moves into the `File`.
	Ok(fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
}

#[cfg(not(unix))]
fn open_artifact_file(_root: &Path, _name: &str) -> Result<fs::File> {
	Err(ApiError::new(ErrorCode::Unavailable, "artifact storage is unavailable"))
}

fn cap_error(id: &str) -> ApiError {
	ApiError::invalid_request(format!(
		"Artifact {id} read exceeds the {MAX_INLINE_ARTIFACT_BYTES} byte full-content cap; use \
		 narrower ranges such as artifact://{id}:1-3000."
	))
}

/// Index of the merged range containing 1-based `line_no`, advancing `cursor`
/// past ranges that ended before it.
fn selected_slice(line_no: usize, ranges: &[LineRange], cursor: &mut usize) -> Option<usize> {
	while *cursor < ranges.len() && ranges[*cursor].end.is_some_and(|end| end < line_no) {
		*cursor += 1;
	}
	let range = ranges.get(*cursor)?;
	(line_no >= range.start && range.end.is_none_or(|end| line_no <= end)).then_some(*cursor)
}

fn stream_ranges(
	id: &str,
	mut file: fs::File,
	ranges: &[LineRange],
	cancel: &CancelSignal,
) -> Result<ReadRangesResult> {
	let mut slice_bytes: Vec<Vec<u8>> = ranges.iter().map(|_| Vec::new()).collect();
	let mut total_lines = 0usize;
	let mut line_no = 1usize;
	let mut cursor = 0usize;
	let mut collected: u64 = 0;
	let mut current = selected_slice(line_no, ranges, &mut cursor);
	let mut line_has_bytes = false;
	let mut buffer = [0u8; 64 * 1024];
	loop {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		let read = file
			.read(&mut buffer)
			.map_err(|_| ApiError::internal("artifact storage is unavailable"))?;
		if read == 0 {
			break;
		}
		for &byte in &buffer[..read] {
			if let Some(index) = current {
				collected = collected.checked_add(1).ok_or_else(|| cap_error(id))?;
				if collected > MAX_INLINE_ARTIFACT_BYTES {
					return Err(cap_error(id));
				}
				slice_bytes[index].push(byte);
			}
			line_has_bytes = true;
			if byte == b'\n' {
				total_lines += 1;
				line_no += 1;
				current = selected_slice(line_no, ranges, &mut cursor);
				line_has_bytes = false;
			}
		}
	}
	if line_has_bytes {
		total_lines += 1;
	}
	if is_cancelled(cancel) {
		return Err(ApiError::cancelled());
	}
	let mut slices = Vec::with_capacity(ranges.len());
	for (range, bytes) in ranges.iter().zip(slice_bytes) {
		let content = String::from_utf8(bytes).map_err(|_| {
			ApiError::invalid_request(format!("Artifact {id} is not valid UTF-8 text"))
		})?;
		slices.push(ReadRangeSlice { range: *range, content });
	}
	Ok(ReadRangesResult { total_lines, slices })
}

#[async_trait]
impl ArtifactStore for FsArtifactStore {
	async fn put(
		&self,
		session_id: &str,
		bytes: &[u8],
		meta: &ArtifactMeta,
		cancel: CancelSignal,
	) -> Result<ArtifactRef> {
		let store = self.clone();
		let session_id = session_id.to_string();
		let bytes = bytes.to_vec();
		let meta = meta.clone();
		tokio::task::spawn_blocking(move || store.put_sync(&session_id, &bytes, &meta, &cancel))
			.await
			.map_err(|_| ApiError::internal("artifact write failed"))?
	}

	async fn resolve(&self, session_id: &str, id: &str) -> Result<ResolvedArtifact> {
		let store = self.clone();
		let session_id = session_id.to_string();
		let id = id.to_string();
		tokio::task::spawn_blocking(move || store.resolve_sync(&session_id, &id))
			.await
			.map_err(|_| ApiError::internal("artifact storage is unavailable"))?
	}

	async fn read_ranges(
		&self,
		session_id: &str,
		id: &str,
		ranges: &[LineRange],
		raw: bool,
		cancel: CancelSignal,
	) -> Result<ReadRangesResult> {
		let store = self.clone();
		let session_id = session_id.to_string();
		let id = id.to_string();
		let ranges = ranges.to_vec();
		tokio::task::spawn_blocking(move || {
			store.read_ranges_sync(&session_id, &id, &ranges, raw, &cancel)
		})
		.await
		.map_err(|_| ApiError::internal("artifact read failed"))?
	}

	async fn dispose_session(&self, session_id: &str) {
		let store = self.clone();
		let session_id = session_id.to_string();
		if let Err(error) =
			tokio::task::spawn_blocking(move || store.dispose_session_sync(&session_id)).await
		{
			tracing::warn!(ev = "artifacts.dispose_failed", error = %error);
		}
	}

	async fn list(&self, session_id: &str) -> Result<Vec<String>> {
		let store = self.clone();
		let session_id = session_id.to_string();
		tokio::task::spawn_blocking(move || match store.contained_session(&session_id) {
			Ok(contained) => {
				let mut ids = list_artifact_ids(contained.root())?;
				ids.sort_by_key(|value| value.parse::<u64>().unwrap_or(u64::MAX));
				Ok(ids)
			},
			Err(error) if error.code == ErrorCode::NotFound => Ok(Vec::new()),
			Err(error) => Err(error),
		})
		.await
		.map_err(|_| ApiError::internal("artifact storage is unavailable"))?
	}
}

#[cfg(test)]
mod tests {
	use std::time::{SystemTime, UNIX_EPOCH};

	use aragent_engine::unique_id;

	use super::*;

	fn temp_base(label: &str) -> PathBuf {
		let nanos = SystemTime::now()
			.duration_since(UNIX_EPOCH)
			.map(|duration| duration.as_nanos())
			.unwrap_or_default();
		let path = std::env::temp_dir().join(format!(
			"aragent-artifacts-{label}-{}-{}-{nanos}",
			std::process::id(),
			unique_id("t")
		));
		fs::create_dir_all(&path).expect("temp base");
		path
	}

	fn runtime() -> tokio::runtime::Runtime {
		tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.expect("runtime")
	}

	fn cancel() -> (tokio::sync::watch::Sender<bool>, CancelSignal) {
		tokio::sync::watch::channel(false)
	}

	#[test]
	fn put_resolve_and_ranged_read_roundtrip() {
		let base = temp_base("roundtrip");
		let sessions = base.join("sessions");
		let store = FsArtifactStore::new(sessions.clone());
		let (_tx, cancel) = cancel();
		let rt = runtime();
		let first = rt
			.block_on(store.put("s1", b"one\ntwo\nthree\n", &ArtifactMeta::text(), cancel.clone()))
			.expect("put");
		assert_eq!(first.id, "0");
		assert_eq!(first.size, 14);
		assert_eq!(first.content_type, "text/plain");
		assert!(sessions.join("artifacts/s1/0.log").exists());

		let second = rt
			.block_on(store.put("s1", b"second\n", &ArtifactMeta::text(), cancel.clone()))
			.expect("second put");
		assert_eq!(second.id, "1");

		let resolved = rt.block_on(store.resolve("s1", "0")).expect("resolve");
		assert_eq!(resolved.id, "0");
		assert_eq!(resolved.size, 14);
		assert!(resolved.immutable);
		assert_eq!(resolved.content_type, "text/plain");

		let ranged = rt
			.block_on(store.read_ranges(
				"s1",
				"0",
				&[LineRange { start: 2, end: Some(3) }],
				false,
				cancel.clone(),
			))
			.expect("ranged");
		assert_eq!(ranged.total_lines, 3);
		assert_eq!(ranged.slices.len(), 1);
		assert_eq!(ranged.slices[0].content, "two\nthree\n");

		let whole = rt
			.block_on(store.read_ranges(
				"s1",
				"0",
				&[LineRange { start: 1, end: None }],
				true,
				cancel.clone(),
			))
			.expect("whole raw");
		assert_eq!(whole.total_lines, 3);
		assert_eq!(whole.content(), "one\ntwo\nthree\n");

		// A fresh store reseeds from the existing files instead of reusing ids.
		let restarted = FsArtifactStore::new(sessions);
		let third = rt
			.block_on(restarted.put("s1", b"third\n", &ArtifactMeta::text(), cancel))
			.expect("reseeded put");
		assert_eq!(third.id, "2");
		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn errors_are_exact_and_never_leak_host_paths() {
		let base = temp_base("errors");
		let sessions = base.join("sessions");
		let store = FsArtifactStore::new(sessions.clone());
		let rt = runtime();
		let (_tx, cancel) = cancel();
		let leak = base.to_string_lossy().into_owned();

		let error = rt
			.block_on(store.resolve("s1", "0"))
			.expect_err("missing directory");
		assert_eq!(error.message, "No artifacts directory found");
		assert!(!error.message.contains(&leak), "no host path: {}", error.message);

		rt.block_on(store.put("s1", b"alpha\n", &ArtifactMeta::text(), cancel.clone()))
			.expect("put");
		let error = rt
			.block_on(store.resolve("s1", "abc"))
			.expect_err("non numeric");
		assert_eq!(error.message, "artifact:// ID must be numeric, got: abc");
		assert!(!error.message.contains(&leak));
		let error = rt
			.block_on(store.resolve("s1", "9"))
			.expect_err("not found");
		assert_eq!(error.message, "Artifact 9 not found. Available: 0");
		let error = rt.block_on(store.resolve("s1", "")).expect_err("empty id");
		assert_eq!(error.message, "artifact:// URL requires a numeric ID: artifact://0");

		// Symlinked leaves are rejected by O_NOFOLLOW without exposing paths.
		let outside = base.join("outside.log");
		fs::write(&outside, "secret\n").expect("outside");
		let link = sessions.join("artifacts/s1/7.log");
		std::os::unix::fs::symlink(&outside, &link).expect("symlink");
		let error = rt.block_on(store.resolve("s1", "7")).expect_err("symlink");
		assert_eq!(error.message, "artifact storage is unavailable");
		assert!(!error.message.contains(&leak));
		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn cancellation_and_unbounded_raw_cap_are_enforced() {
		let base = temp_base("caps");
		let sessions = base.join("sessions");
		let store = FsArtifactStore::new(sessions);
		let rt = runtime();
		let (cancelled_tx, cancelled) = cancel();
		let (tx, cancel) = cancel();
		rt.block_on(store.put("s1", b"ok\n", &ArtifactMeta::text(), cancel.clone()))
			.expect("put");
		let _ = cancelled_tx.send(true);
		let error = rt
			.block_on(store.put("s1", b"x", &ArtifactMeta::text(), cancelled.clone()))
			.expect_err("cancelled put");
		assert_eq!(error.code, ErrorCode::Cancelled);
		let error = rt
			.block_on(store.read_ranges(
				"s1",
				"0",
				&[LineRange { start: 1, end: None }],
				true,
				cancelled,
			))
			.expect_err("cancelled read");
		assert_eq!(error.code, ErrorCode::Cancelled);

		// Per-put cap rejects beyond 32 MiB before any write.
		let oversize = vec![b'x'; MAX_ARTIFACT_PUT_BYTES + 1];
		let error = rt
			.block_on(store.put("s1", &oversize, &ArtifactMeta::text(), cancel.clone()))
			.expect_err("oversize put");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		let big = vec![b'x'; usize::try_from(MAX_INLINE_ARTIFACT_BYTES).expect("cap") + 1];
		let big_ref = rt
			.block_on(store.put("s2", &big, &ArtifactMeta::text(), cancel.clone()))
			.expect("big put");
		let error = rt
			.block_on(store.read_ranges(
				"s2",
				&big_ref.id,
				&[LineRange { start: 1, end: None }],
				true,
				cancel.clone(),
			))
			.expect_err("unbounded raw");
		assert!(error.message.contains("Unbounded raw read blocked"), "{}", error.message);
		assert!(error.message.contains(":raw:1-3000"), "{}", error.message);
		assert!(!error.message.contains(&*base.to_string_lossy()), "{}", error.message);
		let _ = tx.send(true);
		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn put_rejects_when_store_budget_exceeded() {
		let base = temp_base("budget");
		let sessions = base.join("sessions");
		let mut store = FsArtifactStore::new(sessions);
		Arc::get_mut(&mut store.inner)
			.expect("unique inner")
			.budget_bytes = 10;
		let rt = runtime();
		let (_tx, cancel) = cancel();
		rt.block_on(store.put("s1", b"123456", &ArtifactMeta::text(), cancel.clone()))
			.expect("first put fits");
		let error = rt
			.block_on(store.put("s1", b"1234567", &ArtifactMeta::text(), cancel.clone()))
			.expect_err("budget exceeded");
		assert_eq!(error.code, ErrorCode::Internal);
		assert!(error.message.contains("budget"), "{}", error.message);
		assert!(rt.block_on(store.resolve("s1", "0")).is_ok(), "existing artifacts stay readable");
		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn dispose_session_removes_directory_and_frees_budget() {
		let base = temp_base("dispose");
		let sessions = base.join("sessions");
		let mut store = FsArtifactStore::new(sessions.clone());
		Arc::get_mut(&mut store.inner)
			.expect("unique inner")
			.budget_bytes = 10;
		let rt = runtime();
		let (_tx, cancel) = cancel();
		let first = rt
			.block_on(store.put("s1", b"123456", &ArtifactMeta::text(), cancel.clone()))
			.expect("first put");
		assert_eq!(first.id, "0");
		rt.block_on(store.put("s1", b"7890", &ArtifactMeta::text(), cancel.clone()))
			.expect("second put fills budget");
		let error = rt
			.block_on(store.put("s1", b"x", &ArtifactMeta::text(), cancel.clone()))
			.expect_err("budget full");
		assert!(error.message.contains("budget"), "{}", error.message);

		rt.block_on(store.dispose_session("s1"));
		assert!(!sessions.join("artifacts/s1").exists(), "session artifacts removed");
		assert!(store.inner.next_ids.lock().expect("next ids").is_empty());
		assert_eq!(store.stored_bytes(), 0);

		// Freed budget and a fresh id scan: the next put starts at 0.
		let fresh = rt
			.block_on(store.put("s1", b"1234567890", &ArtifactMeta::text(), cancel.clone()))
			.expect("put after dispose");
		assert_eq!(fresh.id, "0");

		// Unknown sessions and symlinked session dirs are safe no-ops.
		rt.block_on(store.dispose_session("s-missing"));
		let outside = base.join("outside");
		fs::create_dir_all(&outside).expect("outside");
		fs::write(outside.join("keep.log"), b"keep\n").expect("outside file");
		std::os::unix::fs::symlink(&outside, sessions.join("artifacts/s-link")).expect("symlink");
		rt.block_on(store.dispose_session("s-link"));
		assert!(outside.join("keep.log").exists(), "symlinked dir must not be followed");
		let _ = fs::remove_dir_all(&base);
	}
}
