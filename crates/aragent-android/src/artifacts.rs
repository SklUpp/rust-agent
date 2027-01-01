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
//! Writes follow the app's atomic-write discipline (exclusive temp,
//! `sync_all`, mode `0o600`, rename, parent-dir sync). A new store reseeds
//! its next-id counter from the session's existing `<digits>.log` files and
//! the persisted `.next_id` counter file, so restarting a session — even
//! after LRU eviction removed every log — never reuses an id. The
//! `.next_id` file is exempt from eviction and counting and is removed only
//! by `dispose_session`.

use std::{
	collections::{HashMap, HashSet},
	fs,
	io::{Read, Write},
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
	time::SystemTime,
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
/// Marker beside a pinned artifact (`<id>.pin`): pinned artifacts are
/// exempt from LRU eviction even in inactive sessions.
const PIN_SUFFIX: &str = ".pin";
/// Persisted next-id counter (`.next_id`): survives LRU eviction of every
/// `.log` file so a restarted store never reuses an id; removed only with
/// the session directory in `dispose_session`.
const NEXT_ID_NAME: &str = ".next_id";

impl Drop for ActivePut<'_> {
	fn drop(&mut self) {
		let mut active = self
			.inner
			.active_sessions
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		if let Some(count) = active.get_mut(&self.session) {
			*count = count.saturating_sub(1);
			if *count == 0 {
				active.remove(&self.session);
			}
		}
	}
}

/// Hard per-artifact write cap for `put` (spilled tool output is
/// bounded far below this by the kernel/shell caps; the cap exists so
/// a buggy caller cannot fill the app-private store in one call).
const MAX_ARTIFACT_PUT_BYTES: usize = 32 * 1024 * 1024;
/// Whole-store disk budget across all sessions. `put` rejects (does
/// not evict) past the budget — reads of existing artifacts stay
/// valid, and the engine output binder degrades to inline elision.
const MAX_ARTIFACT_STORE_BYTES: u64 = 256 * 1024 * 1024;

struct Inner {
	sessions_dir:    PathBuf,
	/// Next candidate id per session; protected across concurrent puts.
	next_ids:        Mutex<HashMap<String, u64>>,
	budget_bytes:    u64,
	/// Tracked total bytes of stored `.log` files; updated atomically on
	/// put/dispose/eviction instead of rescanning the store per put.
	size_bytes:      AtomicU64,
	/// Sessions with an in-flight `put` (counted): LRU eviction never
	/// touches any of them, not just the session issuing the put.
	active_sessions: Mutex<HashMap<String, usize>>,
}

/// Marks a session active for the lifetime of one `put`; eviction skips it.
struct ActivePut<'a> {
	inner:   &'a Inner,
	session: String,
}

/// App-private artifact store shared across workspaces for one process.
#[derive(Clone)]
pub struct FsArtifactStore {
	inner: Arc<Inner>,
}

impl FsArtifactStore {
	#[must_use]
	pub fn new(sessions_dir: PathBuf) -> Self {
		let store = Self {
			inner: Arc::new(Inner {
				sessions_dir,
				next_ids: Mutex::new(HashMap::new()),
				budget_bytes: MAX_ARTIFACT_STORE_BYTES,
				size_bytes: AtomicU64::new(0),
				active_sessions: Mutex::new(HashMap::new()),
			}),
		};
		store.startup_sweep();
		store
	}

	/// Startup hygiene: drop artifact session directories that no longer
	/// have a journal (`<sid>.jsonl`) in the sessions directory, then seed the
	/// atomic size tracker from what remains. Runs once at construction;
	/// symlinked directories are never followed. When the sessions directory
	/// cannot be read the live set is unknown, so the sweep is skipped
	/// (fail-safe: never delete artifacts against an unknown live set).
	fn startup_sweep(&self) {
		let root = self.artifacts_root();
		let Ok(entries) = fs::read_dir(&root) else {
			return;
		};
		let Ok(sessions) = fs::read_dir(&self.inner.sessions_dir) else {
			self.recount_bytes();
			return;
		};
		let mut live: HashSet<String> = HashSet::new();
		for entry in sessions {
			let Ok(entry) = entry else {
				// Partial read: the live set would be incomplete, so
				// refuse the sweep entirely (fail-safe like blob GC).
				self.recount_bytes();
				return;
			};
			if let Some(sid) = entry
				.file_name()
				.to_str()
				.and_then(|name| name.strip_suffix(".jsonl"))
			{
				live.insert(sid.to_string());
			}
		}
		for entry in entries.flatten() {
			let Ok(kind) = entry.file_type() else {
				continue;
			};
			if !kind.is_dir() || kind.is_symlink() {
				continue;
			}
			let name = entry.file_name();
			let Some(name) = name.to_str() else {
				continue;
			};
			if validate_session_id(name).is_err() || live.contains(name) {
				continue;
			}
			if fs::remove_dir_all(entry.path()).is_ok() {
				self
					.inner
					.next_ids
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.remove(name);
			}
		}
		self.recount_bytes();
	}

	/// Seed the atomic size tracker from a one-time scan of remaining `.log`
	/// files (regular files only; symlinks skipped).
	fn recount_bytes(&self) {
		let mut total: u64 = 0;
		let Ok(sessions) = fs::read_dir(self.artifacts_root()) else {
			self.inner.size_bytes.store(0, Ordering::Release);
			return;
		};
		for session in sessions.flatten() {
			if !session
				.file_type()
				.is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
			{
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
		self.inner.size_bytes.store(total, Ordering::Release);
	}

	/// Total bytes of stored artifacts tracked by the atomic counter.
	fn stored_bytes(&self) -> u64 {
		self.inner.size_bytes.load(Ordering::Acquire)
	}

	fn mark_active(&self, session_id: &str) -> ActivePut<'_> {
		*self
			.inner
			.active_sessions
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.entry(session_id.to_string())
			.or_insert(0) += 1;
		ActivePut { inner: &self.inner, session: session_id.to_string() }
	}

	/// Lease an open actor's session against LRU eviction (counted;
	/// pairs with [`Self::release_session_lease`]).
	pub fn retain_session_lease(&self, session_id: &str) {
		*self
			.inner
			.active_sessions
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.entry(session_id.to_string())
			.or_insert(0) += 1;
	}

	/// Release one open-actor lease; unknown leases are a no-op.
	pub fn release_session_lease(&self, session_id: &str) {
		let mut active = self
			.inner
			.active_sessions
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		if let Some(count) = active.get_mut(session_id) {
			*count = count.saturating_sub(1);
			if *count == 0 {
				active.remove(session_id);
			}
		}
	}

	fn release_bytes(&self, bytes: u64) {
		let _ = self
			.inner
			.size_bytes
			.fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
				Some(current.saturating_sub(bytes))
			});
	}

	/// Reserve `bytes` against the store budget, evicting LRU files from
	/// INACTIVE sessions (never the session being written, never pinned
	/// artifacts) when over budget. Atomic CAS prevents concurrent puts from
	/// overshooting the budget.
	fn reserve_bytes(&self, active_session: &str, bytes: u64) -> Result<()> {
		let mut evicted = false;
		loop {
			let current = self.inner.size_bytes.load(Ordering::Acquire);
			if current.saturating_add(bytes) <= self.inner.budget_bytes {
				if self
					.inner
					.size_bytes
					.compare_exchange(current, current + bytes, Ordering::AcqRel, Ordering::Acquire)
					.is_ok()
				{
					return Ok(());
				}
				continue;
			}
			if evicted {
				break;
			}
			evicted = true;
			let needed = current
				.saturating_add(bytes)
				.saturating_sub(self.inner.budget_bytes);
			if self.evict_inactive_bytes(active_session, needed) == 0 {
				break;
			}
		}
		Err(ApiError::internal("artifact storage budget exceeded"))
	}

	/// Evict least-recently-used artifact files from sessions other than
	/// `active_session` until at least `needed` bytes are freed. Pinned
	/// artifacts (`<id>.pin`) are skipped. Returns bytes freed.
	fn evict_inactive_bytes(&self, active_session: &str, needed: u64) -> u64 {
		let Ok(sessions) = fs::read_dir(self.artifacts_root()) else {
			return 0;
		};
		let active: HashSet<String> = self
			.inner
			.active_sessions
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.keys()
			.cloned()
			.collect();
		let mut candidates: Vec<(SystemTime, PathBuf, u64, String)> = Vec::new();
		for session in sessions.flatten() {
			let Ok(kind) = session.file_type() else {
				continue;
			};
			if !kind.is_dir() || kind.is_symlink() {
				continue;
			}
			let Some(sid) = session.file_name().to_str().map(str::to_string) else {
				continue;
			};
			if sid == active_session || active.contains(&sid) {
				continue;
			}
			let Ok(files) = fs::read_dir(session.path()) else {
				continue;
			};
			for file in files.flatten() {
				let Ok(kind) = file.file_type() else {
					continue;
				};
				if !kind.is_file() {
					continue;
				}
				let Some(name) = file.file_name().to_str().map(str::to_string) else {
					continue;
				};
				let Some(stem) = name.strip_suffix(LOG_SUFFIX) else {
					continue;
				};
				if stem.is_empty() || !stem.bytes().all(|byte| byte.is_ascii_digit()) {
					continue;
				}
				if session.path().join(format!("{stem}{PIN_SUFFIX}")).exists() {
					continue;
				}
				let Ok(meta) = file.metadata() else {
					continue;
				};
				if !meta.is_file() {
					continue;
				}
				let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
				candidates.push((modified, file.path(), meta.len(), sid.clone()));
			}
		}
		candidates.sort_by_key(|(modified, ..)| *modified);
		let mut freed = 0u64;
		for (_, path, len, sid) in candidates {
			if freed >= needed {
				break;
			}
			// A put may have started after the snapshot: never evict
			// files of a session that is active now.
			if self
				.inner
				.active_sessions
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.contains_key(&sid)
			{
				continue;
			}
			if fs::remove_file(&path).is_err() {
				continue;
			}
			self.release_bytes(len);
			freed = freed.saturating_add(len);
			self.drop_empty_session_dir(&sid);
		}
		freed
	}

	/// After eviction, remove a session directory that holds neither any
	/// `.log` artifact nor the persisted `.next_id` counter, and clear its
	/// in-memory next-id counter. `.next_id` is protected from eviction:
	/// only `dispose_session` removes it (with the whole directory).
	fn drop_empty_session_dir(&self, session_id: &str) {
		if validate_session_id(session_id).is_err() {
			return;
		}
		if self
			.inner
			.active_sessions
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.contains_key(session_id)
		{
			return;
		}
		let dir = self.artifacts_root().join(session_id);
		let Ok(meta) = fs::symlink_metadata(&dir) else {
			return;
		};
		if !meta.is_dir() || meta.file_type().is_symlink() {
			return;
		}
		let has_log = fs::read_dir(&dir).is_ok_and(|entries| {
			entries.flatten().any(|entry| {
				entry.file_type().is_ok_and(|kind| kind.is_file())
					&& entry.file_name().to_string_lossy().ends_with(LOG_SUFFIX)
			})
		});
		let has_next_id = fs::symlink_metadata(dir.join(NEXT_ID_NAME))
			.is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink());
		if !has_log && !has_next_id && fs::remove_dir_all(&dir).is_ok() {
			self
				.inner
				.next_ids
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.remove(session_id);
		}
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
		let _active = self.mark_active(session_id);
		let reserved = bytes.len() as u64;
		self.reserve_bytes(session_id, reserved)?;
		let result = self.put_reserved(session_id, bytes, meta, cancel);
		if result.is_err() {
			self.release_bytes(reserved);
		}
		result
	}

	fn put_reserved(
		&self,
		session_id: &str,
		bytes: &[u8],
		meta: &ArtifactMeta,
		cancel: &CancelSignal,
	) -> Result<ArtifactRef> {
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
					// Persist the monotonic counter while holding the
					// allocation lock, so concurrent puts cannot persist a
					// regressed value out of order. `.next_id` survives LRU
					// eviction of every `.log`, so ids are never reused
					// across a restart while the session lives.
					let never_cancelled = AtomicBool::new(false);
					let persisted = atomic_write_sync(
						&contained.root().join(NEXT_ID_NAME),
						entry.to_string().as_bytes(),
						&AtomicWriteOptions {
							mode:        Some(FILE_MODE),
							sync_dir:    DirSync::Required,
							cancelled:   &never_cancelled,
							commit_gate: None,
						},
					);
					if persisted.is_err() {
						return Err(ApiError::internal("artifact write failed"));
					}
					break candidate;
				}
				candidate = candidate.saturating_add(1);
				if candidate == u64::MAX {
					return Err(ApiError::internal("artifact id space exhausted"));
				}
			}
		};
		let target = contained.root().join(format!("{id}{LOG_SUFFIX}"));
		// Live cancellation is checked on this blocking thread per 64 KiB
		// chunk inside `write_artifact_file` (no watcher thread): the watch
		// signal is snapshotted into the `AtomicBool` flag the chunk loop
		// loads before each chunk.
		write_artifact_file(contained.root(), id, bytes, cancel)?;
		if meta.pin {
			let pin_path = contained.root().join(format!("{id}{PIN_SUFFIX}"));
			let never_cancelled = std::sync::atomic::AtomicBool::new(false);
			let pin_result = atomic_write_sync(&pin_path, b"", &AtomicWriteOptions {
				mode:        Some(FILE_MODE),
				sync_dir:    DirSync::Required,
				cancelled:   &never_cancelled,
				commit_gate: None,
			});
			if pin_result.is_err() {
				// A pin that cannot be recorded must not leave an unpinned
				// artifact behind: remove the just-written log and fail.
				let _ = fs::remove_file(&target);
				return Err(ApiError::internal("artifact write failed"));
			}
		}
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
		let mut released = 0u64;
		if let Ok(files) = fs::read_dir(contained.root()) {
			for file in files.flatten() {
				let is_log = file.file_name().to_string_lossy().ends_with(LOG_SUFFIX);
				if is_log && file.file_type().is_ok_and(|kind| kind.is_file()) {
					released = released.saturating_add(file.metadata().map_or(0, |meta| meta.len()));
				}
			}
		}
		if let Err(error) = fs::remove_dir_all(contained.root()) {
			tracing::warn!(ev = "artifacts.dispose_failed", sid = %session_id, error = %error);
			return;
		}
		self.release_bytes(released);
		// Counter cleared only after the directory is gone, so a
		// refused/failed disposal leaves the store untouched.
		self
			.inner
			.next_ids
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.remove(session_id);
	}

	/// Remove the pin marker for one artifact. Strictly numeric ids only
	/// (via [`validate_artifact_id`]): `parse::<u64>` would accept `"+1"`,
	/// aliasing a different artifact's pin file.
	fn unpin_sync(&self, session_id: &str, artifact_id: &str) -> Result<()> {
		validate_session_id(session_id)?;
		validate_artifact_id(artifact_id)?;
		let contained = self.contained_session(session_id)?;
		let _ = fs::remove_file(contained.root().join(format!("{artifact_id}{PIN_SUFFIX}")));
		Ok(())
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
	let from_logs = max.map_or(0, |value| value.saturating_add(1));
	from_logs.max(persisted_next_id(root))
}

/// Read the persisted `.next_id` counter from a session root. Strictly
/// ASCII digits (no sign, no inner whitespace); anything else — missing,
/// symlinked, non-UTF-8, overflowing — counts as absent (`0`).
fn persisted_next_id(root: &Path) -> u64 {
	let path = root.join(NEXT_ID_NAME);
	let Ok(meta) = fs::symlink_metadata(&path) else {
		return 0;
	};
	if !meta.is_file() || meta.file_type().is_symlink() {
		return 0;
	}
	let Ok(content) = fs::read_to_string(&path) else {
		return 0;
	};
	let trimmed = content.trim();
	if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
		return 0;
	}
	trimmed.parse().unwrap_or(0)
}

/// Write one artifact body to `<id>.log` under `root` following the
/// atomic-write discipline (exclusive `<id>.tmp` temp, mode `0o600`,
/// `sync_all`, rename, parent-dir sync), checking cancellation per
/// 64 KiB chunk on the caller's blocking thread — no watcher thread.
/// The watch signal is snapshotted into `cancel_flag`, which the chunk
/// loop loads (relaxed) before each chunk.
fn write_artifact_file(root: &Path, id: u64, bytes: &[u8], cancel: &CancelSignal) -> Result<()> {
	let temp_path = root.join(format!("{id}.tmp"));
	let target = root.join(format!("{id}{LOG_SUFFIX}"));
	let write_failed = || ApiError::internal("artifact write failed");
	#[cfg(unix)]
	use std::os::unix::fs::OpenOptionsExt;
	let mut options = fs::OpenOptions::new();
	options.write(true).create_new(true);
	#[cfg(unix)]
	options.mode(FILE_MODE);
	// Exclusive create; a leftover temp from a crashed put of this same
	// (never-reused) id is stale by construction, so clear it and retry once.
	let mut temp_file = None;
	for _ in 0..2 {
		match options.open(&temp_path) {
			Ok(file) => {
				temp_file = Some(file);
				break;
			},
			Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
				let _ = fs::remove_file(&temp_path);
			},
			Err(_) => return Err(write_failed()),
		}
	}
	let mut temp_file = temp_file.ok_or_else(write_failed)?;
	let cancel_flag = AtomicBool::new(is_cancelled(cancel));
	let mut outcome: Result<()> = Ok(());
	for chunk in bytes.chunks(64 * 1024) {
		cancel_flag.store(is_cancelled(cancel), Ordering::Relaxed);
		if cancel_flag.load(Ordering::Relaxed) {
			outcome = Err(ApiError::cancelled());
			break;
		}
		if temp_file.write_all(chunk).is_err() {
			outcome = Err(write_failed());
			break;
		}
	}
	if outcome.is_ok() {
		cancel_flag.store(is_cancelled(cancel), Ordering::Relaxed);
		if cancel_flag.load(Ordering::Relaxed) {
			outcome = Err(ApiError::cancelled());
		}
	}
	if outcome.is_ok() {
		outcome = temp_file.sync_all().map_err(|_| write_failed());
	}
	// Re-apply the restrictive mode after sync so a pathological
	// umask cannot strip owner bits from the temp file.
	#[cfg(unix)]
	if outcome.is_ok() {
		use std::os::unix::fs::PermissionsExt;
		outcome = temp_file
			.set_permissions(fs::Permissions::from_mode(FILE_MODE))
			.map_err(|_| write_failed());
	}
	// Cancellation arriving during sync_all must still abort before
	// the rename commits the artifact.
	if outcome.is_ok() && is_cancelled(cancel) {
		outcome = Err(ApiError::cancelled());
	}
	drop(temp_file);
	if outcome.is_err() {
		let _ = fs::remove_file(&temp_path);
		return outcome;
	}
	if fs::rename(&temp_path, &target).is_err() {
		let _ = fs::remove_file(&temp_path);
		return Err(write_failed());
	}
	// Required parent-dir sync, matching `DirSync::Required` callers.
	// If it fails after the rename landed, remove the target so the
	// caller's reserve accounting stays consistent with what is on disk.
	let dir_sync = fs::File::open(root).and_then(|dir| dir.sync_all());
	if dir_sync.is_err() {
		let _ = fs::remove_file(&target);
		return Err(write_failed());
	}
	Ok(())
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
	Ok(ReadRangesResult { total_lines, total_lines_capped: false, slices })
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

	async fn session_opened(&self, session_id: &str) {
		self.retain_session_lease(session_id);
	}

	async fn session_closed(&self, session_id: &str) {
		self.release_session_lease(session_id);
	}

	async fn unpin(&self, session_id: &str, artifact_id: &str) {
		// The trait is fire-and-forget (returns `()`), so a validation
		// failure surfaces only as a no-op here; `unpin_sync` carries the
		// `Err`. Strictly numeric ids only: anything else never came from
		// a mask spill and must not reach the filesystem path join.
		let store = self.clone();
		let session_id = session_id.to_string();
		let artifact_id = artifact_id.to_string();
		let _ = tokio::task::spawn_blocking(move || {
			let _ = store.unpin_sync(&session_id, &artifact_id);
		})
		.await;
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
		// The session stays live because its journal is present (orphan sweep
		// removes artifact dirs that have no `<sid>.jsonl`).
		fs::create_dir_all(&sessions).expect("sessions dir");
		fs::write(sessions.join("s1.jsonl"), b"").expect("live session journal");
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
	fn startup_sweep_removes_orphan_session_dirs_and_keeps_live() {
		let base = temp_base("sweep");
		let sessions = base.join("sessions");
		let artifacts = sessions.join("artifacts");
		let outside = base.join("outside");
		fs::create_dir_all(artifacts.join("s-dead")).expect("dead dir");
		fs::create_dir_all(artifacts.join("s-live")).expect("live dir");
		fs::create_dir_all(&outside).expect("outside dir");
		fs::write(artifacts.join("s-dead/0.log"), b"dead\n").expect("dead log");
		fs::write(artifacts.join("s-live/0.log"), b"live\n").expect("live log");
		fs::write(outside.join("0.log"), b"keep\n").expect("outside log");
		fs::write(sessions.join("s-live.jsonl"), b"").expect("live journal");
		std::os::unix::fs::symlink(&outside, artifacts.join("s-link")).expect("symlink");

		let store = FsArtifactStore::new(sessions);
		assert!(!artifacts.join("s-dead").exists(), "orphan artifacts swept");
		assert!(artifacts.join("s-live/0.log").exists(), "live session artifacts kept");
		assert!(outside.join("0.log").exists(), "symlinked dir never followed");
		assert_eq!(store.stored_bytes(), 5, "tracker seeded from remaining logs");
		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn put_evicts_oldest_inactive_files_respecting_pin_and_active_session() {
		let base = temp_base("lru");
		let sessions = base.join("sessions");
		fs::create_dir_all(&sessions).expect("sessions dir");
		for sid in ["s-old", "s-new", "s-active"] {
			fs::write(sessions.join(format!("{sid}.jsonl")), b"").expect("journal");
		}
		let mut store = FsArtifactStore::new(sessions.clone());
		Arc::get_mut(&mut store.inner)
			.expect("unique inner")
			.budget_bytes = 10;
		let rt = runtime();
		let (_tx, cancel) = cancel();

		// Inactive session s-old: one plain artifact + one pinned artifact.
		let old_plain = rt
			.block_on(store.put("s-old", b"aaaa", &ArtifactMeta::text(), cancel.clone()))
			.expect("old plain");
		let pinned_meta = ArtifactMeta { content_type: "text/plain".to_string(), pin: true };
		let old_pinned = rt
			.block_on(store.put("s-old", b"pppp", &pinned_meta, cancel.clone()))
			.expect("old pinned");
		assert!(sessions.join("artifacts/s-old/1.pin").exists(), "pin marker written");
		let aged = SystemTime::now() - std::time::Duration::from_secs(7200);
		for id in [&old_plain.id, &old_pinned.id] {
			let file = fs::OpenOptions::new()
				.write(true)
				.open(sessions.join(format!("artifacts/s-old/{id}.log")))
				.expect("open aged");
			file.set_modified(aged).expect("set mtime");
		}

		// s-new put overflows (8 + 4 > 10): evicts s-old's aged UNPINNED file.
		let new_put = rt
			.block_on(store.put("s-new", b"nnnn", &ArtifactMeta::text(), cancel.clone()))
			.expect("new put after eviction");
		assert_eq!(new_put.id, "0");
		assert!(
			!sessions
				.join(format!("artifacts/s-old/{}.log", old_plain.id))
				.exists()
		);
		assert!(
			sessions
				.join(format!("artifacts/s-old/{}.log", old_pinned.id))
				.exists()
		);
		assert!(sessions.join("artifacts/s-new/0.log").exists());
		assert_eq!(store.stored_bytes(), 8, "eviction updated tracker");

		// s-old's pinned file protects the dir from being dropped; its next-id
		// counter stays valid and the active session fills the remaining budget.
		assert!(sessions.join("artifacts/s-old").exists(), "pinned dir retained");
		let active_put = rt
			.block_on(store.put("s-active", b"ac", &ArtifactMeta::text(), cancel.clone()))
			.expect("active put fits");
		assert_eq!(active_put.id, "0");
		assert_eq!(store.stored_bytes(), 10);
		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn open_actor_lease_protects_session_from_eviction_until_released() {
		// ATT-33: an open actor's session is leased against LRU
		// eviction; once released, its artifacts evict normally.
		let base = temp_base("lease");
		let sessions = base.join("sessions");
		fs::create_dir_all(&sessions).expect("sessions dir");
		for sid in ["s-old", "s-new"] {
			fs::write(sessions.join(format!("{sid}.jsonl")), b"").expect("journal");
		}
		let mut store = FsArtifactStore::new(sessions.clone());
		Arc::get_mut(&mut store.inner)
			.expect("unique inner")
			.budget_bytes = 10;
		let rt = runtime();
		let (_tx, cancel) = cancel();

		let old = rt
			.block_on(store.put("s-old", b"aaaaaaaa", &ArtifactMeta::text(), cancel.clone()))
			.expect("old put");
		let aged = SystemTime::now() - std::time::Duration::from_secs(7200);
		fs::OpenOptions::new()
			.write(true)
			.open(sessions.join(format!("artifacts/s-old/{}.log", old.id)))
			.expect("open aged")
			.set_modified(aged)
			.expect("set mtime");
		let old_path = sessions.join(format!("artifacts/s-old/{}.log", old.id));

		store.retain_session_lease("s-old");
		let blocked = rt.block_on(store.put("s-new", b"nnnn", &ArtifactMeta::text(), cancel.clone()));
		assert!(blocked.is_err(), "leased session cannot make room: {blocked:?}");
		assert!(old_path.exists(), "leased artifact survives eviction pressure");

		store.release_session_lease("s-old");
		rt.block_on(store.put("s-new", b"nnnn", &ArtifactMeta::text(), cancel.clone()))
			.expect("released session evicts normally");
		assert!(!old_path.exists(), "released artifact evicted");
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

	#[test]
	fn next_id_survives_lru_eviction_and_restart() {
		let base = temp_base("next-id");
		let sessions = base.join("sessions");
		fs::create_dir_all(&sessions).expect("sessions dir");
		for sid in ["s-old", "s-new"] {
			fs::write(sessions.join(format!("{sid}.jsonl")), b"").expect("journal");
		}
		let mut store = FsArtifactStore::new(sessions.clone());
		Arc::get_mut(&mut store.inner)
			.expect("unique inner")
			.budget_bytes = 10;
		let rt = runtime();
		let (_tx, cancel) = cancel();
		let first = rt
			.block_on(store.put("s-old", b"aaaa", &ArtifactMeta::text(), cancel.clone()))
			.expect("first put");
		let second = rt
			.block_on(store.put("s-old", b"bbbb", &ArtifactMeta::text(), cancel.clone()))
			.expect("second put");
		assert_eq!(first.id, "0");
		assert_eq!(second.id, "1");
		let next_id_path = sessions.join("artifacts/s-old/.next_id");
		assert_eq!(fs::read_to_string(&next_id_path).expect("persisted counter"), "2");
		assert_eq!(store.stored_bytes(), 8, ".next_id excluded from budget counting");
		assert_eq!(
			rt.block_on(store.list("s-old")).expect("list"),
			vec!["0".to_string(), "1".to_string()],
			".next_id excluded from list"
		);

		// Age both logs, then overflow the budget from s-new so LRU eviction
		// removes every s-old log (6 bytes needed > one 4-byte file).
		let aged = SystemTime::now() - std::time::Duration::from_secs(7200);
		for id in [&first.id, &second.id] {
			fs::OpenOptions::new()
				.write(true)
				.open(sessions.join(format!("artifacts/s-old/{id}.log")))
				.expect("open aged")
				.set_modified(aged)
				.expect("set mtime");
		}
		rt.block_on(store.put("s-new", b"nnnnnnnn", &ArtifactMeta::text(), cancel.clone()))
			.expect("evicting put");
		assert!(!sessions.join("artifacts/s-old/0.log").exists(), "oldest evicted");
		assert!(!sessions.join("artifacts/s-old/1.log").exists(), "newest evicted");
		// Eviction must not take the persisted counter (or the session dir).
		assert!(sessions.join("artifacts/s-old").is_dir(), "session dir retained for .next_id");
		assert_eq!(fs::read_to_string(&next_id_path).expect("counter survives eviction"), "2");

		// Restart (:server): reseed from `.next_id`, never reuse 0/1, so old
		// artifact:// links can never silently change content.
		let restarted = FsArtifactStore::new(sessions.clone());
		assert!(sessions.join("artifacts/s-old").exists(), "live session kept by sweep");
		let third = rt
			.block_on(restarted.put("s-old", b"cc", &ArtifactMeta::text(), cancel.clone()))
			.expect("put after restart");
		assert_eq!(third.id, "2", "id monotonic across eviction + restart");
		assert_eq!(
			rt.block_on(restarted.list("s-old"))
				.expect("list after restart"),
			vec!["2".to_string()]
		);

		// Only dispose_session removes the counter (with the directory).
		rt.block_on(restarted.dispose_session("s-old"));
		assert!(!sessions.join("artifacts/s-old").exists(), "dispose removes counter");
		let _ = fs::remove_dir_all(&base);
	}

	#[test]
	fn unpin_rejects_non_digit_ids() {
		let base = temp_base("unpin");
		let sessions = base.join("sessions");
		let store = FsArtifactStore::new(sessions.clone());
		let rt = runtime();
		let (_tx, cancel) = cancel();
		let pinned_meta = ArtifactMeta { content_type: "text/plain".to_string(), pin: true };
		rt.block_on(store.put("s1", b"aaaa", &pinned_meta, cancel.clone()))
			.expect("first pinned");
		rt.block_on(store.put("s1", b"bbbb", &pinned_meta, cancel.clone()))
			.expect("second pinned");
		let pin1 = sessions.join("artifacts/s1/1.pin");
		assert!(pin1.exists(), "second artifact pinned");

		// `parse::<u64>` accepts "+1" and would remove 1.pin; the strict
		// digit validator must reject it (and the trait call must no-op).
		let error = store
			.unpin_sync("s1", "+1")
			.expect_err("plus-prefixed id rejected");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert_eq!(error.message, "artifact:// ID must be numeric, got: +1");
		rt.block_on(store.unpin("s1", "+1"));
		assert!(pin1.exists(), "trait unpin('+1') must not alias artifact 1");
		for bad in ["", " 1", "1 ", "1a", "../1"] {
			assert!(store.unpin_sync("s1", bad).is_err(), "{bad:?} rejected");
		}
		assert!(pin1.exists());

		store.unpin_sync("s1", "1").expect("valid unpin");
		assert!(!pin1.exists(), "valid unpin removes the pin");
		assert!(sessions.join("artifacts/s1/0.pin").exists(), "other pin untouched");
		let _ = fs::remove_dir_all(&base);
	}
}
