use std::{
	fs::{self, File, OpenOptions},
	io::{BufRead, BufReader, Read, Write},
	os::unix::io::AsRawFd,
	path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use aragent_engine::{
	ApiError, ErrorCode, EventKind, JournalEvent, OpenedSession, Result, SessionHeader, SessionLog,
	SessionSummary, SessionWriter, now_ms, unique_id, validate_session_id,
};
use async_trait::async_trait;
use tokio::io::AsyncWriteExt;

const MAX_JOURNAL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_HEADER_BYTES: u64 = 4096;
const FILE_MODE: u32 = 0o600;
const DIR_MODE: u32 = 0o700;

pub struct JsonlSessionStore {
	sessions_dir: PathBuf,
}

impl JsonlSessionStore {
	pub fn new(sessions_dir: PathBuf) -> Result<Self> {
		fs::create_dir_all(&sessions_dir).map_err(io_error)?;
		set_dir_mode(&sessions_dir);
		Ok(Self { sessions_dir })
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
}

struct JsonlSessionWriter {
	file: tokio::fs::File,
	_lock: File,
	next_seq: u64,
	size: u64,
	poisoned: Option<String>,
}

impl JsonlSessionWriter {
	async fn rollback_failed_append(&mut self, error: std::io::Error) -> ApiError {
		let size = self.size;
		let rollback = {
			let file = &mut self.file;
			async move {
				file.set_len(size).await?;
				file.sync_data().await
			}
			.await
		};
		match rollback {
			Ok(()) => io_error(error),
			Err(rollback_error) => {
				let message =
					format!("journal append failed: {error}; rollback failed: {rollback_error}");
				self.poisoned = Some(message.clone());
				ApiError::internal(message)
			},
		}
	}
}

#[async_trait]
impl SessionWriter for JsonlSessionWriter {
	async fn append(&mut self, kind: EventKind) -> Result<JournalEvent> {
		if let Some(reason) = &self.poisoned {
			return Err(ApiError::internal(format!("session journal writer is poisoned: {reason}")));
		}
		let event =
			JournalEvent { seq: self.next_seq, event_id: unique_id("ev"), ts: now_ms(), kind };
		let mut line = serde_json::to_string(&event).map_err(serialize_error)?;
		line.push('\n');
		let line_len = line.len() as u64;
		if self.size.saturating_add(line_len) > MAX_JOURNAL_BYTES {
			return Err(ApiError::new(
				ErrorCode::Conflict,
				"session journal has reached its size limit",
			));
		}
		if let Err(error) = self.file.write_all(line.as_bytes()).await {
			return Err(self.rollback_failed_append(error).await);
		}
		if let Err(error) = self.file.sync_data().await {
			return Err(self.rollback_failed_append(error).await);
		}
		self.size = self.size.saturating_add(line_len);
		self.next_seq += 1;
		Ok(event)
	}

	async fn flush(&mut self) -> Result<()> {
		if let Some(reason) = &self.poisoned {
			return Err(ApiError::internal(format!("session journal writer is poisoned: {reason}")));
		}
		self.file.sync_data().await.map_err(io_error)
	}
}

#[async_trait]
impl SessionLog for JsonlSessionStore {
	async fn list(&self) -> Result<Vec<SessionSummary>> {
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
			let Ok(file) = File::open(&path) else {
				continue;
			};
			let mut reader = BufReader::new(file.take(MAX_HEADER_BYTES));
			let mut line = String::new();
			match reader.read_line(&mut line) {
				Ok(0) | Err(_) => continue,
				Ok(_) => {},
			}
			let Ok(header) = serde_json::from_str::<SessionHeader>(line.trim_end()) else {
				continue;
			};
			if header.validate(session_id).is_err() {
				continue;
			}
			sessions.push(SessionSummary {
				id: header.session_id,
				created_at: header.created_at,
				workspace: header.workspace,
			});
		}
		sessions.sort_by(|left, right| {
			right
				.created_at
				.cmp(&left.created_at)
				.then_with(|| left.id.cmp(&right.id))
		});
		Ok(sessions)
	}

	async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader> {
		let path = self.session_path(session_id)?;
		let header = SessionHeader::new(session_id, workspace);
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
		Ok(header)
	}

	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
		let path = self.session_path(session_id)?;
		if !path.exists() {
			return Err(ApiError::new(ErrorCode::NotFound, "session not found"));
		}
		let lock = self.acquire_lock(session_id)?;
		let parsed = read_journal(&path, session_id)?;
		if let Some(valid_len) = parsed.recover_len {
			let file = OpenOptions::new()
				.write(true)
				.open(&path)
				.map_err(io_error)?;
			file.set_len(valid_len).map_err(io_error)?;
			file.sync_all().map_err(io_error)?;
		}
		let std_file = OpenOptions::new()
			.append(true)
			.open(&path)
			.map_err(io_error)?;
		let size = std_file.metadata().map_err(io_error)?.len();
		let next_seq = parsed.events.last().map_or(1, |event| event.seq + 1);
		let writer = JsonlSessionWriter {
			file: tokio::fs::File::from_std(std_file),
			_lock: lock,
			next_seq,
			size,
			poisoned: None,
		};
		Ok(OpenedSession { header: parsed.header, events: parsed.events, writer: Box::new(writer) })
	}

	async fn delete(&self, session_id: &str) -> Result<()> {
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
		Ok(())
	}
}

struct ParsedJournal {
	header: SessionHeader,
	events: Vec<JournalEvent>,
	recover_len: Option<u64>,
}

fn read_journal(path: &Path, session_id: &str) -> Result<ParsedJournal> {
	let file = File::open(path).map_err(io_error)?;
	let metadata = file.metadata().map_err(io_error)?;
	if metadata.len() > MAX_JOURNAL_BYTES {
		return Err(ApiError::new(ErrorCode::Corrupt, "session journal is too large"));
	}
	let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0));
	let mut limited = file.take(MAX_JOURNAL_BYTES + 1);
	limited.read_to_end(&mut bytes).map_err(io_error)?;
	if bytes.len() as u64 > MAX_JOURNAL_BYTES {
		return Err(ApiError::new(ErrorCode::Corrupt, "session journal is too large"));
	}
	parse_journal(&bytes, session_id)
}

fn parse_journal(bytes: &[u8], session_id: &str) -> Result<ParsedJournal> {
	if bytes.is_empty() {
		return Err(ApiError::new(ErrorCode::Corrupt, "empty session journal"));
	}
	let (valid_len, recover_len) = if bytes.ends_with(b"\n") {
		(bytes.len(), None)
	} else {
		let Some(last_newline) = bytes.iter().rposition(|byte| *byte == b'\n') else {
			return Err(ApiError::new(ErrorCode::Corrupt, "incomplete session header"));
		};
		let length = last_newline + 1;
		(length, Some(length as u64))
	};
	let text = std::str::from_utf8(&bytes[..valid_len])
		.map_err(|_| ApiError::new(ErrorCode::Corrupt, "session journal is not UTF-8"))?;
	let mut lines = text.lines();
	let Some(header_line) = lines.next() else {
		return Err(ApiError::new(ErrorCode::Corrupt, "missing session header"));
	};
	let header: SessionHeader = serde_json::from_str(header_line).map_err(serialize_error)?;
	header.validate(session_id)?;
	let mut events = Vec::new();
	let mut expected_seq = 1u64;
	for line in lines {
		if line.is_empty() {
			return Err(ApiError::new(ErrorCode::Corrupt, "empty journal event line"));
		}
		let event: JournalEvent = serde_json::from_str(line).map_err(serialize_error)?;
		if event.seq != expected_seq {
			return Err(ApiError::new(ErrorCode::Corrupt, "non-contiguous event sequence"));
		}
		expected_seq += 1;
		events.push(event);
	}
	Ok(ParsedJournal { header, events, recover_len })
}

fn io_error(error: std::io::Error) -> ApiError {
	ApiError::internal(format!("storage error: {error}"))
}

fn serialize_error(error: serde_json::Error) -> ApiError {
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

fn set_file_mode(path: &Path) {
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
	use super::*;

	fn temp_dir(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("{name}-{}", unique_id("test")));
		fs::create_dir_all(&dir).expect("temp dir");
		dir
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
				data: aragent_engine::TurnFinishedData {
					status: aragent_engine::TurnStatus::Completed,
					error: None,
					reason: None,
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
	async fn corrupt_header_with_partial_tail_is_not_truncated() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let path = dir.join("bad.jsonl");
		let bytes = b"{\"type\":\"session.header\",\"v\":2,\"session_id\":\"bad\",\"created_at\":0,\"workspace\":\"default\"}\n{\"seq\":1";
		fs::write(&path, bytes).expect("write");
		let error = store
			.open_writer("bad")
			.await
			.err()
			.expect("corrupt header");
		assert_eq!(error.code, ErrorCode::Corrupt);
		assert_eq!(fs::read(&path).expect("read"), bytes.to_vec());
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn malformed_complete_line_is_corrupt_and_not_truncated() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-one", "default").await.expect("create");
		let path = dir.join("s-one.jsonl");
		let mut file = OpenOptions::new()
			.append(true)
			.open(&path)
			.expect("append open");
		file
			.write_all(b"{broken}\n")
			.expect("malformed complete line");
		drop(file);
		let before = fs::read(&path).expect("read");
		let error = store
			.open_writer("s-one")
			.await
			.err()
			.expect("corrupt line");
		assert_eq!(error.code, ErrorCode::Corrupt);
		assert_eq!(fs::read(&path).expect("read"), before);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn corrupt_middle_with_partial_tail_is_not_truncated() {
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
		let error = store
			.open_writer("s-one")
			.await
			.err()
			.expect("corrupt middle");
		assert_eq!(error.code, ErrorCode::Corrupt);
		assert_eq!(fs::read(&path).expect("read"), before);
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
		assert_eq!(sessions.len(), 1);
		assert_eq!(sessions[0].id, "s-one");
		assert_eq!(fs::read(&path).expect("read"), partial_before);
		assert_eq!(fs::read(&huge_path).expect("read"), huge);
		let _ = fs::remove_dir_all(&dir);
	}
}
