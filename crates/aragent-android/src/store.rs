#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
	collections::HashSet,
	fs::{self, File, OpenOptions},
	io::Write,
	os::unix::io::AsRawFd,
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
};

use aragent_engine::{
	ApiError, EmbeddingPort, ErrorCode, JournalEvent, OpenedSession, Result, SessionHeader,
	SessionLog, SessionSummary, UnavailableEmbeddingPort, validate_session_id,
};
pub(crate) use aragent_engine::{EventKind, SessionWriter, unique_id};
use async_trait::async_trait;

pub(crate) use crate::io_error;

mod blob;
mod journal;
mod meta;
mod search;

pub(crate) use blob::BlobStore;
pub(crate) use journal::{JsonlSessionWriter, ReadOnlyWriter, read_journal};
pub(crate) use meta::{
	SessionMeta, corrupt_summary, load_meta_parts, meta_from_events, meta_path_for, read_meta,
	write_meta,
};

// Journal size ceiling. 256 MiB defers (does not eliminate) the brick risk:
// compaction is logical-only and never reclaims bytes, so an unbounded
// session eventually hits this cap on append/read/fork alike. Large
// attachment payloads are extracted to the CAS blob store on append
// (store/blob.rs); text payloads remain inline under the per-line cap
// enforced by the truncate guard in store/journal.rs.
pub(crate) const MAX_JOURNAL_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const MAX_HEADER_BYTES: u64 = 64 * 1024;
const FILE_MODE: u32 = 0o600;
const DIR_MODE: u32 = 0o700;

pub struct JsonlSessionStore {
	sessions_dir: PathBuf,
	/// Host embedding port for hybrid `session_search` (interior
	/// mutability: the bridge installs it after construction, once the
	/// boot-config embedding client exists). `None` keeps lexical-only
	/// FTS5 search.
	embeddings:   Mutex<Option<Arc<dyn EmbeddingPort>>>,
}

impl JsonlSessionStore {
	pub fn new(sessions_dir: PathBuf) -> Result<Self> {
		fs::create_dir_all(&sessions_dir).map_err(io_error)?;
		set_dir_mode(&sessions_dir);
		Ok(Self { sessions_dir, embeddings: Mutex::new(None) })
	}

	/// Installs the host embedding port used by hybrid `session_search`.
	/// Hosts call this once at startup (the same port instance memory
	/// recall uses); searches started afterwards snapshot it.
	pub fn set_embeddings(&self, port: Arc<dyn EmbeddingPort>) {
		*self
			.embeddings
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner) = Some(port);
	}

	pub(crate) fn embeddings_port(&self) -> Arc<dyn EmbeddingPort> {
		self
			.embeddings
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone()
			.unwrap_or_else(|| Arc::new(UnavailableEmbeddingPort))
	}

	fn spawn_clone(&self) -> Self {
		Self {
			sessions_dir: self.sessions_dir.clone(),
			embeddings:   Mutex::new(
				self
					.embeddings
					.lock()
					.unwrap_or_else(std::sync::PoisonError::into_inner)
					.clone(),
			),
		}
	}

	fn session_path(&self, session_id: &str) -> Result<PathBuf> {
		validate_session_id(session_id)?;
		Ok(self.sessions_dir.join(format!("{session_id}.jsonl")))
	}

	fn lock_path(&self, session_id: &str) -> Result<PathBuf> {
		validate_session_id(session_id)?;
		Ok(self.sessions_dir.join(format!("{session_id}.jsonl.lock")))
	}

	fn acquire_lock(&self, session_id: &str) -> Result<File> {
		let lock_path = self.lock_path(session_id)?;
		let mut options = OpenOptions::new();
		options.create(true).read(true).write(true);
		#[cfg(unix)]
		options.mode(FILE_MODE);
		let file = options.open(&lock_path).map_err(io_error)?;
		// SAFETY: file is a valid open descriptor held for the duration of the call.
		let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
		if rc != 0 {
			let error = std::io::Error::last_os_error();
			if error.kind() == std::io::ErrorKind::WouldBlock {
				return Err(ApiError::new(ErrorCode::Conflict, "session is busy"));
			}
			return Err(io_error(error));
		}
		set_file_mode(&lock_path);
		Ok(file)
	}

	fn list_sync(&self) -> Result<Vec<SessionSummary>> {
		let entries = fs::read_dir(&self.sessions_dir).map_err(io_error)?;
		let mut sessions = Vec::new();
		for entry in entries.flatten() {
			let file_name = entry.file_name();
			let Some(name) = file_name.to_str() else {
				continue;
			};
			let Some(session_id) = name.strip_suffix(".jsonl") else {
				continue;
			};
			if validate_session_id(session_id).is_err() {
				continue;
			}
			let path = entry.path();
			// Metadata via bounded header + sidecar cache (recomputed with a
			// bounded streaming scan only when the cache is missing/stale):
			// list never loads a whole journal into memory.
			match load_meta_parts(&self.sessions_dir, &path, session_id) {
				Some((header, meta, file_size_bytes, corrupt)) => {
					sessions.push(SessionSummary {
						id: header.session_id.clone(),
						created_at: header.created_at,
						workspace: header.workspace.clone(),
						title: meta.summary_title(),
						last_activity_at: meta.last_activity_at,
						file_size_bytes,
						message_count: Some(meta.message_count),
						model: meta.model.clone(),
						pinned: meta.pinned,
						archived: meta.archived,
						fork_of: meta.fork_of.clone(),
						parent_session_id: header.parent_session_id.clone(),
						last_turn_status: meta.last_turn_status.clone(),
						corrupt,
					});
				},
				// Header-corrupt journal (bad/oversized/unparseable first
				// line): keep it visible and deletable instead of vanishing
				// (OMP session-manager.ts:2948 invalid-file enumeration).
				None => sessions.push(corrupt_summary(&self.sessions_dir, &path, session_id)),
			}
		}
		// Newest activity first; sessions with no events yet (empty
		// journals have no `last_activity_at`) fall back to `created_at`
		// so a just-created session does not sink below ancient ones.
		sessions.sort_by(|left, right| {
			let left_key = left.last_activity_at.unwrap_or(left.created_at);
			let right_key = right.last_activity_at.unwrap_or(right.created_at);
			right_key
				.cmp(&left_key)
				.then_with(|| right.created_at.cmp(&left.created_at))
				.then_with(|| left.id.cmp(&right.id))
		});
		Ok(sessions)
	}

	fn open_writer_sync(&self, session_id: &str) -> Result<OpenedSession> {
		let path = self.session_path(session_id)?;
		if !path.exists() {
			return Err(ApiError::new(ErrorCode::NotFound, "session not found"));
		}
		let lock = self.acquire_lock(session_id)?;
		let blobs = BlobStore::new(self.sessions_dir.join("blobs"))?;
		let (header, mut events, recover_len) = match read_journal(&path, session_id) {
			Ok(parsed) if !parsed.corrupt => (parsed.header, parsed.events, parsed.recover_len),
			Ok(parsed) => {
				// Degraded read-only open: valid prefix only, no truncation,
				// no append handle; the writer rejects every append and the
				// journal bytes are never touched.
				let writer = ReadOnlyWriter { _lock: lock };
				let mut events = parsed.events;
				blobs.resolve_events(&mut events);
				return Ok(OpenedSession {
					header: parsed.header,
					events,
					writer: Box::new(writer),
					corrupt: true,
				});
			},
			Err(error) if error.code == ErrorCode::Corrupt => {
				// Header-corrupt journal (bad/oversized/unsupported header):
				// never rewritten or opened. The session stays listed as
				// corrupt and deletable via `corrupt_summary`.
				return Err(ApiError::new(
					ErrorCode::Corrupt,
					format!(
						"session journal header is corrupt and cannot be recovered ({}) — open \
						 read-only unavailable; delete the session from the session list if unwanted",
						error.message
					),
				));
			},
			Err(error) => return Err(error),
		};
		blobs.resolve_events(&mut events);
		if let Some(valid_len) = recover_len {
			let file = OpenOptions::new()
				.write(true)
				.open(&path)
				.map_err(io_error)?;
			file.set_len(valid_len).map_err(io_error)?;
			file.sync_all().map_err(io_error)?;
			let _ = sync_dir(&self.sessions_dir);
		}
		let std_file = OpenOptions::new()
			.append(true)
			.open(&path)
			.map_err(io_error)?;
		let size = std_file.metadata().map_err(io_error)?.len();
		let next_seq = events.last().map_or(1, |event| event.seq + 1);
		let meta_path = meta_path_for(&self.sessions_dir, session_id);
		let prior = read_meta(&meta_path);
		let mut meta = meta_from_events(&events, size);
		meta.adopt_durable(prior.as_ref());
		if meta.fork_of.is_none() {
			meta.fork_of = header.parent_session_id.clone();
		}
		let writer = JsonlSessionWriter {
			file: tokio::fs::File::from_std(std_file),
			path: path.clone(),
			_lock: lock,
			next_seq,
			size,
			poisoned: None,
			meta_path: meta_path.clone(),
			meta,
			blobs,
		};
		let _ = write_meta(&meta_path, &writer.meta);
		Ok(OpenedSession { header, events, writer: Box::new(writer), corrupt: false })
	}

	fn create_sync(
		&self,
		session_id: &str,
		workspace: &str,
		parent_session_id: Option<&str>,
	) -> Result<SessionHeader> {
		let path = self.session_path(session_id)?;
		let mut header = SessionHeader::new(session_id, workspace);
		header.parent_session_id = parent_session_id.map(str::to_string);
		let mut options = OpenOptions::new();
		options.write(true).create_new(true);
		#[cfg(unix)]
		options.mode(FILE_MODE);
		let mut file = match options.open(&path) {
			Ok(file) => file,
			Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
				return Err(ApiError::conflict("session already exists"));
			},
			Err(error) => return Err(io_error(error)),
		};
		let mut line = serde_json::to_string(&header).map_err(serialize_error)?;
		line.push('\n');
		file.write_all(line.as_bytes()).map_err(io_error)?;
		file.sync_all().map_err(io_error)?;
		set_file_mode(&path);
		let _ = sync_dir(&self.sessions_dir);
		let meta_path = meta_path_for(&self.sessions_dir, session_id);
		let _ = write_meta(&meta_path, &SessionMeta::empty(line.len() as u64));
		Ok(header)
	}

	fn delete_sync(&self, session_id: &str) -> Result<()> {
		let path = self.session_path(session_id)?;
		let lock_path = self.lock_path(session_id)?;
		let _lock = if path.exists() || lock_path.exists() {
			Some(self.acquire_lock(session_id)?)
		} else {
			None
		};
		match fs::remove_file(&path) {
			Ok(()) => {},
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
			Err(error) => return Err(io_error(error)),
		}
		match fs::remove_file(&lock_path) {
			Ok(()) => {},
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
			Err(error) => return Err(io_error(error)),
		}
		let meta_path = meta_path_for(&self.sessions_dir, session_id);
		match fs::remove_file(&meta_path) {
			Ok(()) => {},
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
			Err(error) => return Err(io_error(error)),
		}
		// Drop the session's hybrid-search index rows (events, FTS
		// entries via trigger, embeddings, file meta). Best-effort: the
		// journal is already deleted, and the next search's orphan
		// sweep reconciles anything left behind.
		search::cleanup_session_index(&self.sessions_dir, session_id);
		let _ = sync_dir(&self.sessions_dir);
		// Best-effort orphan GC: the session is already deleted, so a
		// failed sweep (or an unreadable journal aborting it) must not
		// fail the delete. The deleted session's lock is still held;
		// other sessions' in-flight puts are grace-protected.
		// The scan+unlink sweep runs inline here: `delete_sync` already
		// executes on a blocking thread, journals are big, and the
		// lifecycle gate must not stall on them.
		let blobs_root = self.sessions_dir.join("blobs");
		if blobs_root.exists() {
			if let Some(referenced) = referenced_blob_shas(&self.sessions_dir) {
				if let Ok(blobs) = BlobStore::new(blobs_root) {
					let _ = blobs.gc_unreferenced(&referenced);
				}
			}
		}
		Ok(())
	}

	fn fork_sync(
		&self,
		source_session_id: &str,
		new_session_id: &str,
		at_seq: Option<u64>,
	) -> Result<SessionHeader> {
		let source_path = self.session_path(source_session_id)?;
		let new_path = self.session_path(new_session_id)?;
		if !source_path.exists() {
			return Err(ApiError::new(ErrorCode::NotFound, "session not found"));
		}
		// Snapshot copy without the writer lock: forking the active (even running)
		// session is allowed because fork never mutates the source (legacy fork settles
		// writes, copies, then switches:
		// crates/aragent/src/rpc/session.rs:1828-1830,1900). read_journal drops a torn
		// final line left by a concurrent append (partial-tail recovery in
		// parse_journal), so the copy is a consistent prefix.
		let parsed = read_journal(&source_path, source_session_id)?;
		if parsed.corrupt {
			return Err(ApiError::new(
				ErrorCode::Corrupt,
				"session journal is corrupt; fork unavailable (valid prefix is not silently truncated)",
			));
		}
		let prefix: Vec<&JournalEvent> = parsed
			.events
			.iter()
			.filter(|event| at_seq.is_none_or(|seq| event.seq <= seq))
			.collect();
		// Unknown entry fails before any write (legacy fork semantics for an
		// unknown entry id: crates/aragent/src/rpc/session.rs fork validation).
		if let Some(seq) = at_seq {
			if seq == 0 {
				return Err(ApiError::new(
					ErrorCode::InvalidRequest,
					"at_seq 0 is invalid; journal seqs start at 1",
				));
			}
			let max_seq = parsed.events.last().map_or(0, |event| event.seq);
			if seq > max_seq {
				return Err(ApiError::new(
					ErrorCode::InvalidRequest,
					format!("at_seq {seq} is beyond last event seq {max_seq}"),
				));
			}
		}
		let last_seq = prefix.last().map_or(0, |event| event.seq);
		// Forked header: fresh id and timestamp, parent provenance (adapted from legacy
		// fork header rewrite: crates/aragent/src/session.rs:5507-5512, kept in place).
		let header = SessionHeader::forked(
			new_session_id,
			parsed.header.workspace.clone(),
			source_session_id,
			last_seq,
		);
		let mut options = OpenOptions::new();
		options.write(true).create_new(true);
		#[cfg(unix)]
		options.mode(FILE_MODE);
		let mut file = match options.open(&new_path) {
			Ok(file) => file,
			Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
				return Err(ApiError::conflict("session already exists"));
			},
			Err(error) => return Err(io_error(error)),
		};
		let result = (|file: &mut File| -> Result<()> {
			let mut line = serde_json::to_string(&header).map_err(serialize_error)?;
			line.push('\n');
			file.write_all(line.as_bytes()).map_err(io_error)?;
			for event in &prefix {
				let mut line = serde_json::to_string(event).map_err(serialize_error)?;
				line.push('\n');
				file.write_all(line.as_bytes()).map_err(io_error)?;
			}
			file.sync_all().map_err(io_error)
		})(&mut file);
		if let Err(error) = result {
			let _ = fs::remove_file(&new_path);
			let _ = sync_dir(&self.sessions_dir);
			return Err(error);
		}
		set_file_mode(&new_path);
		let _ = sync_dir(&self.sessions_dir);
		let journal_len = fs::metadata(&new_path)
			.map(|metadata| metadata.len())
			.unwrap_or(0);
		let mut meta = SessionMeta::empty(journal_len);
		for event in &prefix {
			meta.apply(&event.kind, event.ts);
		}
		meta.fork_of = Some(source_session_id.to_string());
		let _ = write_meta(&meta_path_for(&self.sessions_dir, new_session_id), &meta);
		Ok(header)
	}
}

/// Blob shas referenced by any live journal in `sessions_dir`, scanned
/// as `blob:<64 lowercase hex>` markers over lossy journal text (the
/// same `.jsonl` enumeration `list_sync` uses). Returns `None` — abort
/// GC, keep everything — when the directory or any journal cannot be
/// read: an unreadable journal might still reference blobs whose
/// deletion would dangle a marker on next load.
pub(super) fn referenced_blob_shas(sessions_dir: &Path) -> Option<HashSet<String>> {
	use std::io::Read as _;
	let entries = fs::read_dir(sessions_dir).ok()?;
	let mut referenced = HashSet::new();
	for entry in entries {
		let entry = entry.ok()?;
		let file_name = entry.file_name();
		let Some(name) = file_name.to_str() else {
			continue;
		};
		let Some(session_id) = name.strip_suffix(".jsonl") else {
			continue;
		};
		if validate_session_id(session_id).is_err() {
			continue;
		}
		// Bounded streaming scan: journals reach 256 MiB; the marker
		// search carries a 64-byte carry so a sha straddling a chunk
		// boundary is still found. Lossy-decode per chunk like the
		// previous whole-file read.
		let mut file = fs::File::open(entry.path()).ok()?;
		let mut buffer = vec![0u8; 64 * 1024];
		let mut carry = String::new();
		loop {
			let read = file.read(&mut buffer).ok()?;
			if read == 0 {
				break;
			}
			let mut text = std::mem::take(&mut carry);
			text.push_str(&String::from_utf8_lossy(&buffer[..read]));
			for (start, _) in text.match_indices(blob::BLOB_MARKER_PREFIX) {
				let sha_start = start + blob::BLOB_MARKER_PREFIX.len();
				if let Some(candidate) = text.get(sha_start..sha_start + 64) {
					if blob::is_sha256_hex(candidate) {
						referenced.insert(candidate.to_owned());
					}
				}
			}
			// Keep a tail longer than prefix+64 so boundary-straddling
			// markers match on the next chunk. Advance to the next
			// char boundary: journals carry Cyrillic/emoji text and a
			// fixed byte offset can land mid-codepoint.
			let keep = blob::BLOB_MARKER_PREFIX.len() + 64;
			carry = if text.len() > keep {
				let mut start = text.len() - keep;
				while start < text.len() && !text.is_char_boundary(start) {
					start += 1;
				}
				text[start..].to_owned()
			} else {
				text
			};
		}
	}
	Some(referenced)
}

/// Directory-entry durability: syncing the file alone does not persist
/// its name (create/fork/delete/meta-rename) across power loss.
/// Best-effort at call sites: some filesystems reject dir sync.
pub(crate) fn sync_dir(path: &Path) -> std::io::Result<()> {
	File::open(path)?.sync_all()
}

#[async_trait]
impl SessionLog for JsonlSessionStore {
	async fn list(&self) -> Result<Vec<SessionSummary>> {
		let store = self.spawn_clone();
		tokio::task::spawn_blocking(move || store.list_sync())
			.await
			.map_err(blocking_error)?
	}

	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
		let store = self.spawn_clone();
		let session_id = session_id.to_owned();
		tokio::task::spawn_blocking(move || store.open_writer_sync(&session_id))
			.await
			.map_err(blocking_error)?
	}

	async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
		let store = self.spawn_clone();
		let session_id = session_id.to_owned();
		let workspace = workspace.to_owned();
		tokio::task::spawn_blocking(move || store.create_sync(&session_id, &workspace, None))
			.await
			.map_err(blocking_error)?
	}

	async fn create_child(
		&self,
		session_id: &str,
		workspace: &str,
		parent_session_id: &str,
	) -> Result<SessionHeader> {
		let store = self.spawn_clone();
		let session_id = session_id.to_owned();
		let workspace = workspace.to_owned();
		let parent_session_id = parent_session_id.to_owned();
		tokio::task::spawn_blocking(move || {
			store.create_sync(&session_id, &workspace, Some(&parent_session_id))
		})
		.await
		.map_err(blocking_error)?
	}

	async fn delete(&self, session_id: &str) -> Result<()> {
		let store = self.spawn_clone();
		let session_id = session_id.to_owned();
		tokio::task::spawn_blocking(move || store.delete_sync(&session_id))
			.await
			.map_err(blocking_error)?
	}

	async fn fork(
		&self,
		source_session_id: &str,
		new_session_id: &str,
		at_seq: Option<u64>,
	) -> Result<SessionHeader> {
		let store = self.spawn_clone();
		let source_session_id = source_session_id.to_owned();
		let new_session_id = new_session_id.to_owned();
		tokio::task::spawn_blocking(move || {
			store.fork_sync(&source_session_id, &new_session_id, at_seq)
		})
		.await
		.map_err(blocking_error)?
	}
}

pub(crate) fn file_modified_ms(path: &Path) -> u64 {
	fs::metadata(path)
		.and_then(|metadata| metadata.modified())
		.ok()
		.and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
		.map_or(0, |duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
}

fn blocking_error(error: tokio::task::JoinError) -> ApiError {
	ApiError::internal(format!("storage blocking task failed: {error}"))
}

pub(crate) fn serialize_error(error: serde_json::Error) -> ApiError {
	ApiError::new(ErrorCode::Corrupt, format!("journal JSON error: {error}"))
}

fn set_dir_mode(path: &Path) {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let _ = fs::set_permissions(path, fs::Permissions::from_mode(DIR_MODE));
	}
	#[cfg(not(unix))]
	let _ = path;
}

pub(crate) fn set_file_mode(path: &Path) {
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let _ = fs::set_permissions(path, fs::Permissions::from_mode(FILE_MODE));
	}
	#[cfg(not(unix))]
	let _ = path;
}

#[cfg(test)]
mod tests {
	use aragent_engine::encode_base64;

	use super::*;

	fn temp_dir(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("{name}-{}", unique_id("test")));
		fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	#[tokio::test]
	async fn append_is_in_page_cache_before_returning() {
		let dir = temp_dir("aragent-store-append-visible");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-visible", "default").await.expect("create");
		let mut opened = store.open_writer("s-visible").await.expect("open");
		opened
			.writer
			.append(user("visible immediately"))
			.await
			.expect("append");
		// Tokio's fs::File can queue the write on its blocking pool; append
		// must await completion so a reader sees the event without drop/flush.
		let raw = fs::read_to_string(dir.join("s-visible.jsonl")).expect("journal bytes");
		assert!(
			raw.contains("visible immediately"),
			"acknowledged append must be visible immediately: {raw}"
		);
		drop(opened);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn writer_replays_and_recovers_partial_tail() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-one", "default").await.expect("create");
		let mut opened = store.open_writer("s-one").await.expect("open");
		opened
			.writer
			.append(EventKind::TurnFinished {
				turn_id: "t-one".to_string(),
				data:    aragent_engine::TurnFinishedData {
					status:  aragent_engine::TurnStatus::Completed,
					error:   None,
					reason:  None,
					summary: None,
				},
			})
			.await
			.expect("append");
		drop(opened);
		let path = dir.join("s-one.jsonl");
		let mut file = OpenOptions::new()
			.append(true)
			.open(&path)
			.expect("append open");
		file.write_all(b"{\"seq\":2").expect("partial tail");
		drop(file);
		let reopened = store.open_writer("s-one").await.expect("reopen");
		assert_eq!(reopened.events.len(), 1);
		assert!(fs::read(&path).expect("read").ends_with(b"\n"));
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn unsupported_v1_header_lists_corrupt_and_open_fails_without_healing() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let path = dir.join("bad.jsonl");
		let event_line = |seq: u64, ts: u64, kind: EventKind| {
			serde_json::to_string(&JournalEvent { seq, event_id: format!("ev-{seq}"), ts, kind })
				.expect("event json")
		};
		let mut journal = String::from(
			"{\"type\":\"session.header\",\"v\":1,\"session_id\":\"bad\",\"created_at\":7,\"\
			 workspace\":\"default\"}\n",
		);
		journal.push_str(&event_line(1, 11, user("v1 hello")));
		journal.push('\n');
		journal.push_str(&event_line(2, 12, assistant("hi", None)));
		journal.push('\n');
		journal.push_str("{\"seq\":3");
		fs::write(&path, journal.as_bytes()).expect("write");
		let sidecar = SessionMeta {
			journal_len:      fs::metadata(&path).expect("meta").len(),
			title:            Some("cached title".to_string()),
			first_user_title: None,
			last_activity_at: Some(12),
			message_count:    2,
			model:            None,
			pinned:           true,
			archived:         true,
			fork_of:          Some("s-parent".to_string()),
			last_turn_status: Some("failed".to_string()),
			corrupt:          false,
		};
		write_meta(&meta_path_for(&dir, "bad"), &sidecar).expect("write sidecar");
		let before = fs::read(&path).expect("read");
		// v=1 is unsupported since the C1b-1 header bump to v=2 (old
		// journals are unreadable by design): the journal is listed
		// corrupt (display fields still read best-effort), open fails
		// Corrupt, and the bytes are never rewritten — the torn tail
		// and the v1 header stay exactly as written.
		let sessions = store.list().await.expect("list");
		let bad = sessions
			.iter()
			.find(|s| s.id == "bad")
			.expect("corrupt listed");
		assert!(bad.corrupt);
		assert_eq!(bad.workspace, "default");
		assert_eq!(bad.created_at, 7);
		assert_eq!(bad.title.as_deref(), Some("cached title"));
		assert!(bad.pinned);
		assert!(bad.archived);
		assert_eq!(bad.fork_of.as_deref(), Some("s-parent"));
		assert_eq!(bad.last_turn_status.as_deref(), Some("failed"));
		let error = store
			.open_writer("bad")
			.await
			.err()
			.expect("v1 open must fail");
		assert_eq!(error.code, ErrorCode::Corrupt);
		assert!(error.message.contains("cannot be recovered"), "clear message: {}", error.message);
		assert!(
			error.message.contains("unsupported session log version"),
			"validate diagnostic preserved: {}",
			error.message
		);
		assert_eq!(fs::read(&path).expect("read"), before, "journal bytes untouched");
		store.delete("bad").await.expect("delete corrupt");
		assert!(!path.exists());
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn malformed_final_line_newline_terminated_torn_truncated_and_writable() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-one", "default").await.expect("create");
		let path = dir.join("s-one.jsonl");
		let header_len = fs::metadata(&path).expect("header meta").len();
		let mut file = OpenOptions::new()
			.append(true)
			.open(&path)
			.expect("append open");
		file
			.write_all(b"{broken}\n")
			.expect("malformed complete line");
		drop(file);
		// A malformed FINAL line is a recoverable torn tail even when
		// newline-terminated: truncated on open, session stays writable.
		let mut opened = store.open_writer("s-one").await.expect("open");
		assert!(!opened.corrupt);
		assert!(opened.events.is_empty());
		assert_eq!(fs::metadata(&path).expect("meta").len(), header_len);
		let appended = opened
			.writer
			.append(user("x"))
			.await
			.expect("append after torn truncation");
		assert_eq!(appended.seq, 1);
		drop(opened);
		let reopened = store.open_writer("s-one").await.expect("reopen");
		assert_eq!(reopened.events.len(), 1);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn corrupt_middle_opens_read_only_prefix_not_truncated() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-one", "default").await.expect("create");
		let path = dir.join("s-one.jsonl");
		let mut file = OpenOptions::new()
			.append(true)
			.open(&path)
			.expect("append open");
		file
			.write_all(b"{broken}\n{\"seq\":2")
			.expect("corrupt middle");
		drop(file);
		let before = fs::read(&path).expect("read");
		let mut opened = store.open_writer("s-one").await.expect("read-only open");
		assert!(opened.corrupt);
		assert!(opened.events.is_empty());
		let error = opened
			.writer
			.append(user("x"))
			.await
			.err()
			.expect("read-only append");
		assert_eq!(error.code, ErrorCode::Corrupt);
		assert_eq!(fs::read(&path).expect("read"), before);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn valid_prefix_before_torn_final_line_truncates_and_appends() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-one", "default").await.expect("create");
		{
			let mut opened = store.open_writer("s-one").await.expect("open");
			opened.writer.append(user("first")).await.expect("append 1");
			opened
				.writer
				.append(user("second"))
				.await
				.expect("append 2");
		}
		let path = dir.join("s-one.jsonl");
		let mut file = OpenOptions::new()
			.append(true)
			.open(&path)
			.expect("append open");
		file.write_all(b"{broken}\n").expect("bad line");
		drop(file);
		// The bad line is final: torn-tail recovery truncates it and the
		// valid prefix stays writable (seq resumes at 3).
		let mut opened = store.open_writer("s-one").await.expect("open");
		assert!(!opened.corrupt);
		assert_eq!(opened.events.len(), 2);
		assert_eq!(opened.events[0].seq, 1);
		assert_eq!(opened.events[1].seq, 2);
		let appended = opened
			.writer
			.append(user("third"))
			.await
			.expect("append after torn");
		assert_eq!(appended.seq, 3);
		drop(opened);
		let bytes = fs::read(&path).expect("read");
		assert!(!String::from_utf8_lossy(&bytes).contains("{broken}"));
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn list_does_not_mutate_journals_and_caps_header_reads() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-one", "default").await.expect("create");
		let path = dir.join("s-one.jsonl");
		let mut file = OpenOptions::new()
			.append(true)
			.open(&path)
			.expect("append open");
		file.write_all(b"{\"seq\":1").expect("partial tail");
		drop(file);
		let partial_before = fs::read(&path).expect("read");
		let huge_path = dir.join("bad.jsonl");
		let huge = vec![b'x'; 8_192];
		fs::write(&huge_path, &huge).expect("huge header");
		let sessions = store.list().await.expect("list");
		// Healthy session plus the unparseable-header file, listed corrupt.
		assert_eq!(sessions.len(), 2);
		assert!(
			!sessions
				.iter()
				.find(|s| s.id == "s-one")
				.expect("healthy")
				.corrupt
		);
		let bad = sessions
			.iter()
			.find(|s| s.id == "bad")
			.expect("corrupt listed");
		assert!(bad.corrupt);
		assert_eq!(bad.file_size_bytes, Some(8_192));
		assert_eq!(fs::read(&path).expect("read"), partial_before);
		assert_eq!(fs::read(&huge_path).expect("read"), huge);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn unrecoverable_header_lists_deletable_and_open_fails_corrupt() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let path = dir.join("junk.jsonl");
		fs::write(&path, b"this is not json\n{\"seq\":1}\n").expect("write");
		let sessions = store.list().await.expect("list");
		let junk = sessions
			.iter()
			.find(|s| s.id == "junk")
			.expect("corrupt listed");
		assert!(junk.corrupt);
		assert!(junk.created_at > 0, "created_at falls back to file mtime");
		let error = store
			.open_writer("junk")
			.await
			.err()
			.expect("unrecoverable open");
		assert_eq!(error.code, ErrorCode::Corrupt);
		assert!(error.message.contains("cannot be recovered"), "clear message: {}", error.message);
		store.delete("junk").await.expect("delete corrupt");
		assert!(!path.exists());
		assert!(store.list().await.expect("list").is_empty());
		let _ = fs::remove_dir_all(&dir);
	}

	fn assistant(text: &str, model: Option<&str>) -> EventKind {
		EventKind::AssistantMessage {
			turn_id: "t-1".to_string(),
			data:    aragent_engine::AssistantMessageData {
				text:       text.to_string(),
				tool_calls: Vec::new(),
				reasoning:  String::new(),
				usage:      None,
				model:      model.map(str::to_string),
				synthetic:  false,
				step_index: 0,
			},
		}
	}

	fn user(text: &str) -> EventKind {
		EventKind::UserMessage {
			turn_id: "t-1".to_string(),
			data:    aragent_engine::UserMessageData {
				text:        text.to_string(),
				prompt_id:   None,
				attachments: Vec::new(),
			},
		}
	}

	#[tokio::test]
	async fn list_reports_metadata_from_journal_scan() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store
			.create("s-renamed", "default")
			.await
			.expect("create renamed");
		let mut opened = store.open_writer("s-renamed").await.expect("open renamed");
		opened
			.writer
			.append(user("first user line\nsecond line"))
			.await
			.expect("user");
		opened
			.writer
			.append(assistant("answer one", Some("m-old")))
			.await
			.expect("a1");
		opened
			.writer
			.append(EventKind::SessionRenamed { title: "Pretty name".to_string() })
			.await
			.expect("rename");
		let last = opened
			.writer
			.append(assistant("answer two", Some("m-new")))
			.await
			.expect("a2");
		drop(opened);

		store
			.create("s-plain", "default")
			.await
			.expect("create plain");
		let mut opened = store.open_writer("s-plain").await.expect("open plain");
		let long_line = "x".repeat(120);
		opened
			.writer
			.append(user(&format!("{long_line}\nrest")))
			.await
			.expect("user");
		opened
			.writer
			.append(assistant("answer", None))
			.await
			.expect("assistant");
		drop(opened);

		let sessions = store.list().await.expect("list");
		let renamed = sessions
			.iter()
			.find(|s| s.id == "s-renamed")
			.expect("renamed summary");
		assert_eq!(renamed.title.as_deref(), Some("Pretty name"));
		assert_eq!(renamed.model.as_deref(), Some("m-new"));
		assert_eq!(renamed.message_count, Some(3));
		assert_eq!(renamed.last_activity_at, Some(last.ts));
		assert!(renamed.file_size_bytes.is_some_and(|size| size > 0));

		let plain = sessions
			.iter()
			.find(|s| s.id == "s-plain")
			.expect("plain summary");
		assert_eq!(plain.title.as_ref().map(|title| title.chars().count()), Some(80));
		assert_eq!(
			plain.title.as_deref(),
			Some(long_line.chars().take(80).collect::<String>().as_str())
		);
		assert!(plain.model.is_none());
		assert_eq!(plain.message_count, Some(2));
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn list_survives_corrupt_middle_line() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-corrupt", "default").await.expect("create");
		let mut opened = store.open_writer("s-corrupt").await.expect("open");
		opened
			.writer
			.append(user("hello corrupt world"))
			.await
			.expect("user");
		opened
			.writer
			.append(assistant("answer", Some("m-1")))
			.await
			.expect("assistant");
		drop(opened);
		let mut file = OpenOptions::new()
			.append(true)
			.open(dir.join("s-corrupt.jsonl"))
			.expect("open raw");
		file
			.write_all(b"this is not json\n{also broken}\n")
			.expect("append garbage");
		drop(file);
		let meta_path = meta_path_for(&dir, "s-corrupt");
		fs::remove_file(&meta_path).expect("remove sidecar");

		let sessions = store.list().await.expect("list");
		let corrupt = sessions
			.iter()
			.find(|s| s.id == "s-corrupt")
			.expect("corrupt-middle session still listed");
		// A bad line with lines after it is corrupt-middle: aggregates
		// stay best-effort, but the summary must not claim health.
		assert!(corrupt.corrupt);
		assert_eq!(corrupt.title.as_deref(), Some("hello corrupt world"));
		assert_eq!(corrupt.model.as_deref(), Some("m-1"));
		assert_eq!(corrupt.message_count, Some(2));
		assert!(meta_path.exists(), "list recomputes and rewrites the sidecar");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn list_recomputes_after_missing_or_corrupt_meta_sidecar() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-meta", "default").await.expect("create");
		let meta_path = meta_path_for(&dir, "s-meta");
		let journal_path = dir.join("s-meta.jsonl");
		{
			let mut opened = store.open_writer("s-meta").await.expect("open");
			opened
				.writer
				.append(user("meta hello"))
				.await
				.expect("user");
			opened
				.writer
				.append(assistant("answer", Some("m-meta")))
				.await
				.expect("assistant");
		}
		// Missing sidecar: recomputed and rewritten, healthy verdict.
		fs::remove_file(&meta_path).expect("remove sidecar");
		let sessions = store.list().await.expect("list after removal");
		let listed = sessions.iter().find(|s| s.id == "s-meta").expect("listed");
		assert!(!listed.corrupt);
		assert_eq!(listed.message_count, Some(2));
		assert_eq!(listed.title.as_deref(), Some("meta hello"));
		let rewritten = read_meta(&meta_path).expect("sidecar rewritten");
		assert!(!rewritten.corrupt);
		// Unparseable sidecar: same clean recomputation.
		fs::write(&meta_path, b"not json").expect("corrupt sidecar");
		let sessions = store.list().await.expect("list after corruption");
		let listed = sessions.iter().find(|s| s.id == "s-meta").expect("listed");
		assert!(!listed.corrupt);
		assert_eq!(listed.message_count, Some(2));
		assert!(!read_meta(&meta_path).expect("sidecar rewritten").corrupt);
		// Legacy sidecar without the `corrupt` key defaults to healthy
		// and is trusted while its journal_len matches.
		let journal_len = fs::metadata(&journal_path).expect("journal meta").len();
		let legacy = serde_json::json!({
			"journal_len": journal_len,
			"title": null,
			"first_user_title": "legacy cached",
			"last_activity_at": 12,
			"message_count": 2,
			"model": null,
		});
		fs::write(&meta_path, legacy.to_string()).expect("legacy sidecar");
		let sessions = store.list().await.expect("list legacy sidecar");
		let listed = sessions.iter().find(|s| s.id == "s-meta").expect("listed");
		assert!(!listed.corrupt, "legacy sidecar defaults corrupt=false");
		assert_eq!(listed.title.as_deref(), Some("legacy cached"));
		assert_eq!(listed.message_count, Some(2));
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn list_marks_seq_gap_corrupt() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-gap", "default").await.expect("create");
		let mut opened = store.open_writer("s-gap").await.expect("open");
		opened.writer.append(user("first")).await.expect("user");
		drop(opened);
		let gap_line = serde_json::to_string(&JournalEvent {
			seq:      3,
			event_id: "ev-3".to_string(),
			ts:       42,
			kind:     user("gap"),
		})
		.expect("gap event");
		let mut file = OpenOptions::new()
			.append(true)
			.open(dir.join("s-gap.jsonl"))
			.expect("open raw");
		file
			.write_all(format!("{gap_line}\n").as_bytes())
			.expect("append gap");
		drop(file);
		fs::remove_file(meta_path_for(&dir, "s-gap")).expect("remove sidecar");
		let sessions = store.list().await.expect("list");
		let gap = sessions
			.iter()
			.find(|s| s.id == "s-gap")
			.expect("gap listed");
		assert!(gap.corrupt, "seq gap (1 then 3) must list corrupt");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn list_marks_oversized_journal_corrupt() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-huge", "default").await.expect("create");
		let file = OpenOptions::new()
			.write(true)
			.open(dir.join("s-huge.jsonl"))
			.expect("open raw");
		file
			.set_len(MAX_JOURNAL_BYTES + 1)
			.expect("extend past cap");
		drop(file);
		let sessions = store.list().await.expect("list");
		let huge = sessions
			.iter()
			.find(|s| s.id == "s-huge")
			.expect("huge listed");
		assert!(huge.corrupt, "over-cap journal must list corrupt");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn empty_sessions_sort_by_created_at_fallback() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let header = |id: &str, created_at: u64| {
			format!(
				"{{\"type\":\"session.header\",\"v\":2,\"session_id\":\"{id}\",\"created_at\":\
				 {created_at},\"workspace\":\"default\"}}\n"
			)
		};
		fs::write(dir.join("s-old-empty.jsonl"), header("s-old-empty", 100)).expect("old empty");
		fs::write(dir.join("s-new-empty.jsonl"), header("s-new-empty", 200)).expect("new empty");
		let active_event = serde_json::to_string(&JournalEvent {
			seq:      1,
			event_id: "ev-1".to_string(),
			ts:       150,
			kind:     user("active"),
		})
		.expect("event");
		fs::write(dir.join("s-active.jsonl"), format!("{}{active_event}\n", header("s-active", 50)))
			.expect("active");
		let sessions = store.list().await.expect("list");
		let order: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
		// Empty sessions order by created_at (200, then activity 150,
		// then 100) instead of sinking below every active session.
		assert_eq!(order, vec!["s-new-empty", "s-active", "s-old-empty"]);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn repeated_rename_last_wins_in_list() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-one", "default").await.expect("create");
		let mut opened = store.open_writer("s-one").await.expect("open");
		opened.writer.append(user("hello")).await.expect("user");
		opened
			.writer
			.append(EventKind::SessionRenamed { title: "First".to_string() })
			.await
			.expect("rename 1");
		opened
			.writer
			.append(EventKind::SessionRenamed { title: "Second".to_string() })
			.await
			.expect("rename 2");
		drop(opened);
		let reopened = store.open_writer("s-one").await.expect("reopen");
		assert_eq!(reopened.events.len(), 3);
		drop(reopened);
		let sessions = store.list().await.expect("list");
		assert_eq!(sessions[0].title.as_deref(), Some("Second"));
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn fork_copies_all_or_prefix_with_parent_header() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-src", "default").await.expect("create");
		let mut opened = store.open_writer("s-src").await.expect("open");
		opened.writer.append(user("hello")).await.expect("user");
		opened
			.writer
			.append(assistant("answer", Some("m-1")))
			.await
			.expect("assistant");
		opened
			.writer
			.append(EventKind::TurnFinished {
				turn_id: "t-1".to_string(),
				data:    aragent_engine::TurnFinishedData {
					status:  aragent_engine::TurnStatus::Completed,
					error:   None,
					reason:  None,
					summary: None,
				},
			})
			.await
			.expect("finished");
		drop(opened);

		let header = store
			.fork("s-src", "s-fork-all", None)
			.await
			.expect("fork all");
		assert_eq!(header.parent_session_id.as_deref(), Some("s-src"));
		assert_eq!(header.forked_from_seq, Some(3));
		let forked = store
			.open_writer("s-fork-all")
			.await
			.expect("open fork all");
		assert_eq!(forked.events.len(), 3);
		assert_eq!(forked.header.parent_session_id.as_deref(), Some("s-src"));
		drop(forked);

		let header = store
			.fork("s-src", "s-fork-prefix", Some(1))
			.await
			.expect("fork prefix");
		assert_eq!(header.forked_from_seq, Some(1));
		let forked = store
			.open_writer("s-fork-prefix")
			.await
			.expect("open fork prefix");
		assert_eq!(forked.events.len(), 1);
		assert!(matches!(forked.events[0].kind, EventKind::UserMessage { .. }));
		drop(forked);

		let source = store.open_writer("s-src").await.expect("open source again");
		assert_eq!(source.events.len(), 3);
		drop(source);
		let error = store
			.fork("s-src", "s-fork-overflow", Some(99))
			.await
			.expect_err("at_seq beyond last event");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(
			!store
				.list()
				.await
				.expect("list")
				.iter()
				.any(|session| session.id == "s-fork-overflow")
		);
		let error = store
			.fork("s-src", "s-fork-zero", Some(0))
			.await
			.expect_err("at_seq zero");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(
			!store
				.list()
				.await
				.expect("list")
				.iter()
				.any(|session| session.id == "s-fork-zero")
		);

		let error = store
			.fork("s-missing", "s-fork-x", None)
			.await
			.expect_err("missing source");
		assert_eq!(error.code, ErrorCode::NotFound);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn fork_of_open_writer_and_torn_tail_succeeds() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-live", "default").await.expect("create");
		let mut opened = store.open_writer("s-live").await.expect("open");
		opened.writer.append(user("hello")).await.expect("user");
		// Writer is still open (active session): snapshot fork must not take the lock
		// or fail.
		let header = store
			.fork("s-live", "s-live-fork", None)
			.await
			.expect("fork live");
		assert_eq!(header.forked_from_seq, Some(1));
		drop(opened);
		// Simulate a torn append racing the copy: partial final line is dropped.
		let path = dir.join("s-live.jsonl");
		let mut file = OpenOptions::new()
			.append(true)
			.open(&path)
			.expect("append open");
		file.write_all(b"{\"seq\":2").expect("partial tail");
		drop(file);
		let header = store
			.fork("s-live", "s-live-fork-2", None)
			.await
			.expect("fork torn");
		assert_eq!(header.forked_from_seq, Some(1));
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn rewind_truncates_prefix_and_writer_continues_seq() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-rewind", "default").await.expect("create");
		let mut opened = store.open_writer("s-rewind").await.expect("open");
		opened.writer.append(user("first")).await.expect("user 1");
		opened
			.writer
			.append(assistant("answer one", Some("m")))
			.await
			.expect("assistant 1");
		opened.writer.append(user("second")).await.expect("user 2");
		opened
			.writer
			.append(assistant("answer two", Some("m")))
			.await
			.expect("assistant 2");
		// Writer stays open (active-session path): truncate before seq 3.
		let rewound = opened.writer.truncate_before(3).await.expect("truncate");
		assert_eq!(rewound.text, "second");
		assert_eq!(rewound.events.len(), 2);
		let appended = opened
			.writer
			.append(user("second retry"))
			.await
			.expect("append after rewind");
		assert_eq!(appended.seq, 3, "seq resumes from the kept prefix");
		drop(opened);

		let reopened = store.open_writer("s-rewind").await.expect("reopen");
		assert_eq!(reopened.events.len(), 3);
		assert!(matches!(
			&reopened.events[2].kind,
			EventKind::UserMessage { data, .. } if data.text == "second retry"
		));
		drop(reopened);
		// Inactive (SessionLog::rewind default) path, down to the root.
		let rewound = store.rewind("s-rewind", 1).await.expect("rewind oldest");
		assert_eq!(rewound.text, "first");
		assert!(rewound.events.is_empty());
		let reopened = store.open_writer("s-rewind").await.expect("reopen root");
		assert!(reopened.events.is_empty());
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn rewind_rejects_bad_target_and_corrupt_journal_without_mutating() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-rewind", "default").await.expect("create");
		let mut opened = store.open_writer("s-rewind").await.expect("open");
		opened.writer.append(user("first")).await.expect("user");
		opened
			.writer
			.append(assistant("answer", None))
			.await
			.expect("assistant");
		drop(opened);
		let path = dir.join("s-rewind.jsonl");
		let before = fs::read(&path).expect("read");
		for seq in [99u64, 2, 0] {
			let error = store
				.rewind("s-rewind", seq)
				.await
				.expect_err("bad rewind target");
			assert_eq!(error.code, ErrorCode::InvalidRequest, "seq {seq}");
			assert_eq!(fs::read(&path).expect("read"), before, "seq {seq} left bytes intact");
		}

		// Corrupt middle line: read-only open, rewind rejected as Corrupt.
		let mut file = OpenOptions::new()
			.append(true)
			.open(&path)
			.expect("append open");
		file
			.write_all(b"{broken}\n{also broken}\n")
			.expect("malformed lines");
		drop(file);
		let corrupt_before = fs::read(&path).expect("read");
		let error = store
			.rewind("s-rewind", 1)
			.await
			.expect_err("corrupt rewind");
		assert_eq!(error.code, ErrorCode::Corrupt);
		assert_eq!(fs::read(&path).expect("read"), corrupt_before, "corrupt bytes untouched");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn legacy_journal_without_new_fields_lists_and_opens() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let path = dir.join("s-legacy.jsonl");
		let journal = concat!(
			"{\"type\":\"session.header\",\"v\":2,\"session_id\":\"s-legacy\",\"created_at\":7,\"\
			 workspace\":\"default\"}\n",
			"{\"seq\":1,\"event_id\":\"ev-1\",\"ts\":11,\"type\":\"user.message\",\"turn_id\":\"t-1\"\
			 ,\"data\":{\"text\":\"legacy hello\"}}\n",
			"{\"seq\":2,\"event_id\":\"ev-2\",\"ts\":12,\"type\":\"assistant.message\",\"turn_id\":\"\
			 t-1\",\"data\":{\"text\":\"hi\"}}\n",
		);
		fs::write(&path, journal).expect("write legacy");
		let sessions = store.list().await.expect("list");
		assert_eq!(sessions.len(), 1);
		assert_eq!(sessions[0].title.as_deref(), Some("legacy hello"));
		assert!(sessions[0].model.is_none());
		assert_eq!(sessions[0].message_count, Some(2));
		assert_eq!(sessions[0].last_activity_at, Some(12));
		let opened = store.open_writer("s-legacy").await.expect("open legacy");
		assert!(opened.header.parent_session_id.is_none());
		assert!(opened.header.forked_from_seq.is_none());
		assert_eq!(opened.events.len(), 2);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn list_heals_stale_meta_after_appends_without_meta_rewrite() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-heal", "default").await.expect("create");
		let meta_path = meta_path_for(&dir, "s-heal");
		let journal_path = dir.join("s-heal.jsonl");
		let meta_at_open = read_meta(&meta_path).expect("meta written at create/open");
		let mut opened = store.open_writer("s-heal").await.expect("open");
		// >1 MiB line: counted by the heal scan under the raised 16 MiB cap.
		let big = format!("{}tail", "x".repeat(1024 * 1024 + 16));
		opened.writer.append(user(&big)).await.expect("big user");
		let last = opened
			.writer
			.append(assistant("answer", Some("m-heal")))
			.await
			.expect("assistant");
		// tokio fs File writes land on the blocking pool; flush
		// (sync_data) serializes after them, so the metadata
		// snapshot below observes the full journal deterministically.
		opened.writer.flush().await.expect("flush before snapshot");
		drop(opened);
		let stale = read_meta(&meta_path).expect("meta still readable");
		let file_len = fs::metadata(&journal_path).expect("journal meta").len();
		assert_eq!(stale.journal_len, meta_at_open.journal_len, "append must not rewrite meta");
		assert_ne!(stale.journal_len, file_len, "sidecar is stale until list heals it");
		let sessions = store.list().await.expect("list");
		let healed = sessions.iter().find(|s| s.id == "s-heal").expect("listed");
		assert_eq!(healed.message_count, Some(2));
		assert_eq!(healed.model.as_deref(), Some("m-heal"));
		assert_eq!(healed.title.as_deref(), Some("x".repeat(80).as_str()));
		assert_eq!(healed.last_activity_at, Some(last.ts));
		let rewritten = read_meta(&meta_path).expect("meta rewritten by heal");
		assert_eq!(rewritten.journal_len, file_len);
		assert_eq!(rewritten.message_count, 2);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn sidecar_state_fields_survive_heal_open_append_and_rewind_rebuild() {
		let dir = temp_dir("aragent-store-state");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-state", "default").await.expect("create");
		let meta_path = meta_path_for(&dir, "s-state");
		let mut opened = store.open_writer("s-state").await.expect("open");
		opened.writer.append(user("first")).await.expect("user 1");
		opened
			.writer
			.append(assistant("answer", Some("m-state")))
			.await
			.expect("assistant");
		opened
			.writer
			.append(EventKind::TurnFinished {
				turn_id: "t-1".to_string(),
				data:    aragent_engine::TurnFinishedData {
					status:  aragent_engine::TurnStatus::Completed,
					error:   None,
					reason:  None,
					summary: None,
				},
			})
			.await
			.expect("finished 1");
		opened.writer.append(user("second")).await.expect("user 2");
		opened.writer.flush().await.expect("flush");
		drop(opened);

		// Durable sidecar-only state (no mutation API yet): patch the
		// stale sidecar written at open.
		let mut patched = read_meta(&meta_path).expect("sidecar");
		patched.pinned = true;
		patched.archived = true;
		patched.fork_of = Some("s-parent".to_string());
		write_meta(&meta_path, &patched).expect("write patched sidecar");

		// Heal path: stale journal_len forces a journal rescan.
		let sessions = store.list().await.expect("list heal");
		let listed = sessions.iter().find(|s| s.id == "s-state").expect("listed");
		assert!(listed.pinned, "pinned survives heal");
		assert!(listed.archived, "archived survives heal");
		assert_eq!(listed.fork_of.as_deref(), Some("s-parent"));
		assert_eq!(listed.last_turn_status.as_deref(), Some("completed"));
		let healed = read_meta(&meta_path).expect("healed sidecar");
		assert!(healed.pinned && healed.archived);
		assert_eq!(healed.fork_of.as_deref(), Some("s-parent"));
		assert_eq!(healed.last_turn_status.as_deref(), Some("completed"));

		// Open rebuild: open_writer_sync recomputes aggregates and must
		// keep the sidecar-only fields.
		let mut opened = store.open_writer("s-state").await.expect("reopen");
		let opened_meta = read_meta(&meta_path).expect("sidecar after open");
		assert!(opened_meta.pinned && opened_meta.archived);
		assert_eq!(opened_meta.fork_of.as_deref(), Some("s-parent"));
		assert_eq!(opened_meta.last_turn_status.as_deref(), Some("completed"));

		// Append a terminal failed turn: latest status advances.
		opened
			.writer
			.append(EventKind::TurnFinished {
				turn_id: "t-2".to_string(),
				data:    aragent_engine::TurnFinishedData {
					status:  aragent_engine::TurnStatus::Failed,
					error:   None,
					reason:  None,
					summary: None,
				},
			})
			.await
			.expect("finished 2");
		opened.writer.flush().await.expect("flush 2");
		drop(opened);
		let sessions = store.list().await.expect("list after append");
		let listed = sessions.iter().find(|s| s.id == "s-state").expect("listed");
		assert!(listed.pinned && listed.archived);
		assert_eq!(listed.fork_of.as_deref(), Some("s-parent"));
		assert_eq!(listed.last_turn_status.as_deref(), Some("failed"));

		// Rewind rebuild: truncating the failed turn drops its status
		// while the sidecar-only fields survive.
		let mut opened = store.open_writer("s-state").await.expect("open rewind");
		opened.writer.truncate_before(1).await.expect("rewind");
		drop(opened);
		let rewound_meta = read_meta(&meta_path).expect("sidecar after rewind");
		assert!(rewound_meta.pinned && rewound_meta.archived);
		assert_eq!(rewound_meta.fork_of.as_deref(), Some("s-parent"));
		assert_eq!(rewound_meta.last_turn_status, None, "status rebuilt from kept prefix");
		let sessions = store.list().await.expect("list after rewind");
		let listed = sessions.iter().find(|s| s.id == "s-state").expect("listed");
		assert!(listed.pinned && listed.archived);
		assert_eq!(listed.fork_of.as_deref(), Some("s-parent"));
		assert_eq!(listed.last_turn_status, None);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn fork_records_fork_of_on_new_session_summary() {
		let dir = temp_dir("aragent-store-fork-of");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-src", "default").await.expect("create");
		let mut opened = store.open_writer("s-src").await.expect("open");
		opened.writer.append(user("hello")).await.expect("user");
		opened
			.writer
			.append(assistant("answer", None))
			.await
			.expect("assistant");
		opened
			.writer
			.append(EventKind::TurnFinished {
				turn_id: "t-1".to_string(),
				data:    aragent_engine::TurnFinishedData {
					status:  aragent_engine::TurnStatus::Cancelled,
					error:   None,
					reason:  None,
					summary: None,
				},
			})
			.await
			.expect("finished");
		opened.writer.flush().await.expect("flush");
		drop(opened);

		store
			.fork("s-src", "s-fork-all", None)
			.await
			.expect("fork all");
		let forked_meta = read_meta(&meta_path_for(&dir, "s-fork-all")).expect("fork sidecar");
		assert_eq!(forked_meta.fork_of.as_deref(), Some("s-src"));
		assert_eq!(forked_meta.last_turn_status.as_deref(), Some("cancelled"));
		assert!(!forked_meta.pinned && !forked_meta.archived);
		store
			.fork("s-src", "s-fork-prefix", Some(1))
			.await
			.expect("fork prefix");
		let prefix_meta = read_meta(&meta_path_for(&dir, "s-fork-prefix")).expect("prefix sidecar");
		assert_eq!(prefix_meta.fork_of.as_deref(), Some("s-src"));
		assert_eq!(prefix_meta.last_turn_status, None, "prefix excludes the finished turn");

		let sessions = store.list().await.expect("list");
		let forked = sessions
			.iter()
			.find(|s| s.id == "s-fork-all")
			.expect("forked listed");
		assert_eq!(forked.fork_of.as_deref(), Some("s-src"));
		assert_eq!(forked.last_turn_status.as_deref(), Some("cancelled"));
		let prefix = sessions
			.iter()
			.find(|s| s.id == "s-fork-prefix")
			.expect("prefix listed");
		assert_eq!(prefix.fork_of.as_deref(), Some("s-src"));
		assert_eq!(prefix.last_turn_status, None);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn large_attachment_extracts_to_blob_on_append_and_resolves_on_load() {
		let dir = temp_dir("aragent-store-blob");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-blob", "default").await.expect("create");
		let payload: Vec<u8> = (0u16..3000).map(|n| (n % 251) as u8).collect();
		let encoded = encode_base64(&payload);
		assert!(encoded.len() >= super::blob::BLOB_THRESHOLD_BYTES);
		let mut opened = store.open_writer("s-blob").await.expect("open");
		opened
			.writer
			.append(EventKind::UserMessage {
				turn_id: "t-blob".to_string(),
				data:    aragent_engine::UserMessageData {
					text:        "with attachment".to_string(),
					prompt_id:   None,
					attachments: vec![aragent_engine::Attachment {
						kind:        "image".to_string(),
						mime:        "image/png".to_string(),
						name:        None,
						data_base64: encoded.clone().into(),
						staged_path: None,
					}],
				},
			})
			.await
			.expect("append with attachment");
		opened.writer.flush().await.expect("flush");
		drop(opened);
		let raw = fs::read_to_string(dir.join("s-blob.jsonl")).expect("journal bytes");
		assert!(raw.contains("blob:"), "journal carries blob marker: {raw}");
		assert!(!raw.contains(&encoded), "inline payload not in journal");
		let reopened = store.open_writer("s-blob").await.expect("reopen");
		match &reopened.events[0].kind {
			EventKind::UserMessage { data, .. } => {
				assert_eq!(data.attachments.len(), 1);
				assert_eq!(
					data.attachments[0].data_base64.as_ref(),
					encoded.as_str(),
					"payload resolved on load"
				);
				assert_eq!(data.attachments[0].mime, "image/png", "sibling fields kept");
			},
			other => panic!("expected user message, got {other:?}"),
		}
		drop(reopened);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn oversized_event_truncates_instead_of_corrupting_journal() {
		let dir = temp_dir("aragent-store-truncate");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-big", "default").await.expect("create");
		let mut opened = store.open_writer("s-big").await.expect("open");
		let big = "x".repeat(super::journal::MAX_EVENT_LINE_BYTES + 1024 * 1024);
		let appended = opened
			.writer
			.append(user(&big))
			.await
			.expect("append oversized");
		assert_eq!(appended.seq, 1);
		drop(opened);
		let raw = fs::read(&dir.join("s-big.jsonl")).expect("journal bytes");
		let event_line_len = raw
			.split(|byte| *byte == b'\n')
			.nth(1)
			.expect("event line")
			.len();
		assert!(
			event_line_len <= super::journal::MAX_EVENT_LINE_BYTES - 1,
			"persisted line bounded to reader-accepted content: {event_line_len}"
		);
		// Reopen must succeed: the session never self-poisons to corrupt.
		let reopened = store.open_writer("s-big").await.expect("reopen oversized");
		assert!(!reopened.corrupt);
		assert_eq!(reopened.events.len(), 1);
		match &reopened.events[0].kind {
			EventKind::UserMessage { data, .. } => {
				assert!(data.text.contains("truncated for persistence"), "marker persisted");
				assert!(data.text.len() < big.len(), "text actually cut");
			},
			other => panic!("expected user message, got {other:?}"),
		}
		drop(reopened);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn rewind_prefix_resolves_blobbed_attachments() {
		let dir = temp_dir("aragent-store-rewind-blob");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store
			.create("s-rewind-blob", "default")
			.await
			.expect("create");
		let payload: Vec<u8> = (0u16..3000).map(|n| (n % 251) as u8).collect();
		let encoded = encode_base64(&payload);
		let mut opened = store.open_writer("s-rewind-blob").await.expect("open");
		opened
			.writer
			.append(EventKind::UserMessage {
				turn_id: "t-blob".to_string(),
				data:    aragent_engine::UserMessageData {
					text:        "first with attachment".to_string(),
					prompt_id:   Some("p-1".to_string()),
					attachments: vec![aragent_engine::Attachment {
						kind:        "image".to_string(),
						mime:        "image/png".to_string(),
						name:        None,
						data_base64: encoded.clone().into(),
						staged_path: None,
					}],
				},
			})
			.await
			.expect("user with attachment");
		opened
			.writer
			.append(assistant("answer", Some("m")))
			.await
			.expect("assistant");
		opened
			.writer
			.append(user("second"))
			.await
			.expect("rewind target");
		// Active-session rewind: the returned prefix feeds live history,
		// so its attachment must come back resolved, not as `blob:<sha>`.
		let rewound = opened.writer.truncate_before(3).await.expect("truncate");
		assert_eq!(rewound.events.len(), 2);
		match &rewound.events[0].kind {
			EventKind::UserMessage { data, .. } => {
				assert_eq!(
					data.attachments[0].data_base64.as_ref(),
					encoded.as_str(),
					"prefix attachment restored inline by rewind"
				);
			},
			other => panic!("expected user message, got {other:?}"),
		}
		drop(opened);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn tool_call_data_base64_argument_roundtrips_byte_identical() {
		let dir = temp_dir("aragent-store-toolarg");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-toolarg", "default").await.expect("create");
		let large = encode_base64(&vec![42u8; 2048]);
		assert!(large.len() >= super::blob::BLOB_THRESHOLD_BYTES);
		let arguments = serde_json::json!({
			"data_base64": large,
			"nested": {"data_base64": large, "kind": "image", "mime": "image/png"},
		});
		let mut opened = store.open_writer("s-toolarg").await.expect("open");
		opened
			.writer
			.append(EventKind::AssistantMessage {
				turn_id: "t-1".to_string(),
				data:    aragent_engine::AssistantMessageData {
					text:       String::new(),
					tool_calls: vec![aragent_engine::ToolCall {
						id:                "call-1".to_string(),
						name:              "inspect".to_string(),
						arguments:         arguments.clone(),
						thought_signature: None,
					}],
					reasoning:  String::new(),
					usage:      None,
					model:      Some("m".to_string()),
					synthetic:  false,
					step_index: 0,
				},
			})
			.await
			.expect("append tool call");
		drop(opened);
		let raw = fs::read_to_string(dir.join("s-toolarg.jsonl")).expect("journal bytes");
		assert!(raw.contains(&large), "tool argument stays inline in the journal");
		assert!(!raw.contains("blob:"), "no blob marker minted for a tool payload: {raw}");
		let reopened = store.open_writer("s-toolarg").await.expect("reopen");
		match &reopened.events[0].kind {
			EventKind::AssistantMessage { data, .. } => {
				assert_eq!(data.tool_calls.len(), 1);
				assert_eq!(
					serde_json::to_string(&data.tool_calls[0].arguments).expect("arguments json"),
					serde_json::to_string(&arguments).expect("before json"),
					"tool-call argument roundtrips byte-identical"
				);
			},
			other => panic!("expected assistant message, got {other:?}"),
		}
		drop(reopened);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn numeric_heavy_overflow_event_reopens_non_corrupt() {
		let dir = temp_dir("aragent-store-numeric");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-numeric", "default").await.expect("create");
		let mut opened = store.open_writer("s-numeric").await.expect("open");
		// ~40 MiB of numbers, no long strings: line-halving cannot fix
		// this; the deterministic container replacement must bound it.
		let readings: Vec<serde_json::Value> = vec![serde_json::json!(123_456_789u64); 4_200_000];
		let appended = opened
			.writer
			.append(EventKind::ToolResult {
				turn_id: "t-1".to_string(),
				data:    aragent_engine::ToolResultData {
					call_id:             "call-1".to_string(),
					name:                Some("probe".to_string()),
					ok:                  true,
					content:             None,
					error:               None,
					truncated:           false,
					external_content:    false,
					edit_context_before: None,
					edit_context_after:  None,
					details:             Some(serde_json::json!({"readings": readings})),
					duration_ms:         None,
					step_index:          0,
				},
			})
			.await
			.expect("append numeric-heavy");
		assert_eq!(appended.seq, 1);
		drop(opened);
		let raw = fs::read(&dir.join("s-numeric.jsonl")).expect("journal bytes");
		let event_line_len = raw
			.split(|byte| *byte == b'\n')
			.nth(1)
			.expect("event line")
			.len();
		assert!(
			event_line_len <= super::journal::MAX_EVENT_LINE_BYTES - 1,
			"persisted line bounded to reader-accepted content: {event_line_len}"
		);
		let reopened = store
			.open_writer("s-numeric")
			.await
			.expect("reopen numeric-heavy");
		assert!(!reopened.corrupt, "numeric-heavy overflow must not self-poison");
		assert_eq!(reopened.events.len(), 1);
		match &reopened.events[0].kind {
			EventKind::ToolResult { data, .. } => {
				let details = data.details.clone().expect("details kept");
				assert_eq!(data.call_id, "call-1", "typed data intact on reopen");
				assert!(
					details.to_string().contains("truncated for persistence"),
					"oversized subtree replaced by marker: {details}"
				);
			},
			other => panic!("expected tool result, got {other:?}"),
		}
		drop(reopened);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn tool_call_nested_attachments_argument_roundtrips_byte_identical() {
		let dir = temp_dir("aragent-store-nested-attachments");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store
			.create("s-nested-att", "default")
			.await
			.expect("create");
		let large = encode_base64(&vec![42u8; 2048]);
		assert!(large.len() >= super::blob::BLOB_THRESHOLD_BYTES);
		// An attachment-shaped array under an `attachments` key inside
		// tool-call arguments is caller payload: no blob marker may be
		// minted for it (resolve only rewrites user-message
		// attachments), and it must roundtrip byte-identical.
		let arguments = serde_json::json!({
			"attachments": [
				{"kind": "image", "mime": "image/png", "data_base64": large},
			],
		});
		let mut opened = store.open_writer("s-nested-att").await.expect("open");
		opened
			.writer
			.append(EventKind::AssistantMessage {
				turn_id: "t-1".to_string(),
				data:    aragent_engine::AssistantMessageData {
					text:       String::new(),
					tool_calls: vec![aragent_engine::ToolCall {
						id:                "call-1".to_string(),
						name:              "inspect".to_string(),
						arguments:         arguments.clone(),
						thought_signature: None,
					}],
					reasoning:  String::new(),
					usage:      None,
					model:      Some("m".to_string()),
					synthetic:  false,
					step_index: 0,
				},
			})
			.await
			.expect("append tool call");
		drop(opened);
		let raw = fs::read_to_string(dir.join("s-nested-att.jsonl")).expect("journal bytes");
		assert!(raw.contains(&large), "nested attachment payload stays inline in the journal");
		assert!(!raw.contains("blob:"), "no blob marker minted for a tool payload: {raw}");
		let reopened = store.open_writer("s-nested-att").await.expect("reopen");
		match &reopened.events[0].kind {
			EventKind::AssistantMessage { data, .. } => {
				assert_eq!(data.tool_calls.len(), 1);
				assert_eq!(
					serde_json::to_string(&data.tool_calls[0].arguments).expect("arguments json"),
					serde_json::to_string(&arguments).expect("before json"),
					"nested-attachments argument roundtrips byte-identical"
				);
			},
			other => panic!("expected assistant message, got {other:?}"),
		}
		drop(reopened);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn typed_container_overflow_append_rejects_and_journal_unchanged() {
		let dir = temp_dir("aragent-store-typed-overflow");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store
			.create("s-typed-overflow", "default")
			.await
			.expect("create");
		let mut opened = store.open_writer("s-typed-overflow").await.expect("open");
		opened
			.writer
			.append(EventKind::UserMessage {
				turn_id: "t-1".to_string(),
				data:    aragent_engine::UserMessageData {
					text:        "first".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			})
			.await
			.expect("append first");
		let journal_path = dir.join("s-typed-overflow.jsonl");
		let before = fs::read(&journal_path).expect("journal before");
		// Overflow carried only by the typed `tool_calls` container
		// (1M entries with empty-string id/name and empty `arguments`
		// `Value` slots, ~35 MiB serialized): no `Value`-slot subtree
		// is large enough to replace, so the append must reject
		// instead of writing an over-bound or unparsable line.
		let tool_calls = vec![
			aragent_engine::ToolCall {
				id:                String::new(),
				name:              String::new(),
				arguments:         serde_json::json!({}),
				thought_signature: None,
			};
			1_000_000
		];
		let rejected = opened
			.writer
			.append(EventKind::AssistantMessage {
				turn_id: "t-1".to_string(),
				data:    aragent_engine::AssistantMessageData {
					text: String::new(),
					tool_calls,
					reasoning: String::new(),
					usage: None,
					model: None,
					synthetic: false,
					step_index: 0,
				},
			})
			.await;
		let error = rejected.expect_err("typed-container overflow must reject");
		assert_eq!(error.message, "event is too large to persist within the journal line limit");
		assert_eq!(
			fs::read(&journal_path).expect("journal after"),
			before,
			"rejected append leaves the journal unchanged"
		);
		// The writer is still usable and the rejected append took no seq.
		let appended = opened
			.writer
			.append(EventKind::UserMessage {
				turn_id: "t-1".to_string(),
				data:    aragent_engine::UserMessageData {
					text:        "second".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			})
			.await
			.expect("append after rejection");
		assert_eq!(appended.seq, 2, "rejected append consumed no seq");
		drop(opened);
		let reopened = store.open_writer("s-typed-overflow").await.expect("reopen");
		assert!(!reopened.corrupt, "rejected overflow must not poison the journal");
		assert_eq!(reopened.events.len(), 2);
		drop(reopened);
		let _ = fs::remove_dir_all(&dir);
	}

	async fn append_large_attachment(store: &JsonlSessionStore, session_id: &str, encoded: &str) {
		let mut opened = store.open_writer(session_id).await.expect("open");
		opened
			.writer
			.append(EventKind::UserMessage {
				turn_id: "t-blob".to_string(),
				data:    aragent_engine::UserMessageData {
					text:        "with attachment".to_string(),
					prompt_id:   None,
					attachments: vec![aragent_engine::Attachment {
						kind:        "image".to_string(),
						mime:        "image/png".to_string(),
						name:        None,
						data_base64: encoded.into(),
						staged_path: None,
					}],
				},
			})
			.await
			.expect("append with attachment");
		opened.writer.flush().await.expect("flush");
		drop(opened);
	}

	fn blob_sha_in_journal(dir: &Path, session_id: &str) -> String {
		let raw = fs::read_to_string(dir.join(format!("{session_id}.jsonl"))).expect("journal");
		let start = raw.find("blob:").expect("blob marker") + "blob:".len();
		raw[start..start + 64].to_string()
	}

	fn age_blob(dir: &Path, sha: &str) {
		let file = OpenOptions::new()
			.write(true)
			.open(dir.join("blobs").join(sha))
			.expect("open blob to age");
		file
			.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(120))
			.expect("age blob");
	}

	#[tokio::test]
	async fn delete_gc_keeps_blob_shared_with_surviving_session_then_removes_after_last() {
		let dir = temp_dir("aragent-store-blob-gc-shared");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-one", "default").await.expect("create one");
		store.create("s-two", "default").await.expect("create two");
		let payload: Vec<u8> = (0u16..3000).map(|n| (n % 251) as u8).collect();
		let encoded = encode_base64(&payload);
		append_large_attachment(&store, "s-one", &encoded).await;
		append_large_attachment(&store, "s-two", &encoded).await;
		let sha = blob_sha_in_journal(&dir, "s-one");
		assert_eq!(sha, blob_sha_in_journal(&dir, "s-two"), "same payload, same blob");
		let blob_path = dir.join("blobs").join(&sha);
		assert!(blob_path.exists(), "blob stored");
		// Aged past grace, referenced by the survivor: must survive.
		age_blob(&dir, &sha);
		store.delete("s-one").await.expect("delete one");
		assert!(blob_path.exists(), "shared blob kept while s-two references it");
		store.delete("s-two").await.expect("delete two");
		assert!(!blob_path.exists(), "blob collected after last referencing session");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn delete_gc_removes_blob_only_referenced_by_deleted_session() {
		let dir = temp_dir("aragent-store-blob-gc-solo");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-solo", "default").await.expect("create");
		let payload: Vec<u8> = (0u16..3000).map(|n| (n % 251) as u8).collect();
		let encoded = encode_base64(&payload);
		append_large_attachment(&store, "s-solo", &encoded).await;
		let sha = blob_sha_in_journal(&dir, "s-solo");
		let blob_path = dir.join("blobs").join(&sha);
		assert!(blob_path.exists(), "blob stored");
		age_blob(&dir, &sha);
		store.delete("s-solo").await.expect("delete");
		assert!(!blob_path.exists(), "sole-referenced blob collected on delete");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn referenced_blob_shas_survives_chunk_boundaries() {
		let dir = temp_dir("aragent-store-refscan");
		fs::create_dir_all(&dir).expect("dir");
		let sha = "a".repeat(64);
		// Marker straddles the 64 KiB read boundary.
		let mut content = "x".repeat(64 * 1024 - 3);
		content.push_str(blob::BLOB_MARKER_PREFIX);
		content.push_str(&sha);
		content.push_str("\"}\n");
		// Second marker near the end of the same chunk carry zone.
		let sha2 = "0123456789abcdef".repeat(4);
		content.push_str(&"y".repeat(100));
		content.push_str(blob::BLOB_MARKER_PREFIX);
		content.push_str(&sha2);
		fs::write(dir.join("s-refscan.jsonl"), content).expect("journal");
		let referenced = referenced_blob_shas(&dir).expect("scan");
		assert!(referenced.contains(&sha), "boundary marker found: {referenced:?}");
		assert!(referenced.contains(&sha2), "inline marker found: {referenced:?}");
		assert_eq!(referenced.len(), 2);
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn referenced_blob_shas_handles_multibyte_text() {
		let dir = temp_dir("aragent-store-refscan-utf8");
		fs::create_dir_all(&dir).expect("dir");
		let sha = "b".repeat(64);
		// Cyrillic/emoji filler sized so the carry cut lands inside a
		// multi-byte character: the scan must advance to a boundary
		// instead of panicking.
		let mut content = "\u{444}".repeat(40_000);
		content.push_str(blob::BLOB_MARKER_PREFIX);
		content.push_str(&sha);
		content.push_str(&"\u{1f600}".repeat(50));
		fs::write(dir.join("s-refscan8.jsonl"), content).expect("journal");
		let referenced = referenced_blob_shas(&dir).expect("scan");
		assert!(referenced.contains(&sha), "marker found: {referenced:?}");
		let _ = fs::remove_dir_all(&dir);
	}
}
