use std::{
	fs::{self, File, OpenOptions},
	io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
	os::unix::io::AsRawFd,
	path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use aragent_engine::{
	ApiError, ErrorCode, EventKind, JournalEvent, OpenedSession, Result, RewoundJournal,
	SessionHeader, SessionLog, SessionSummary, SessionWriter, now_ms, unique_id, validate_session_id,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader as TokioBufReader};

// Journal size ceiling. 256 MiB defers (does not eliminate) the brick risk:
// compaction is logical-only and never reclaims bytes, so an unbounded
// session eventually hits this cap on append/read/fork alike. The real fix
// is a CAS blob store for large payloads, already deferred in §14.
const MAX_JOURNAL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_HEADER_BYTES: u64 = 64 * 1024;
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

/// Aggregated list metadata cached next to the journal (`<id>.meta.json`).
/// Written at create/open/rewind/fork and by the `session.list` heal path;
/// `session.list` trusts it only when its `journal_len` matches the journal
/// file size, otherwise the aggregates are recomputed with a bounded
/// streaming scan and the cache is rewritten. Appends advance only the
/// in-memory copy, so a stale sidecar self-heals on the next list.
#[derive(Clone, Serialize, Deserialize)]
struct SessionMeta {
	journal_len: u64,
	title: Option<String>,
	first_user_title: Option<String>,
	last_activity_at: Option<u64>,
	message_count: u64,
	model: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	corrupt: Option<bool>,
}

impl SessionMeta {
	fn empty(journal_len: u64) -> Self {
		Self {
			journal_len,
			title: None,
			first_user_title: None,
			last_activity_at: None,
			message_count: 0,
			model: None,
			corrupt: None,
		}
	}

	fn apply(&mut self, kind: &EventKind, ts: u64) {
		self.last_activity_at = Some(ts);
		match kind {
			EventKind::UserMessage { data, .. } => {
				self.message_count += 1;
				if self.first_user_title.is_none() {
					self.first_user_title = title_from_user_text(&data.text);
				}
			},
			EventKind::AssistantMessage { data, .. } => {
				self.message_count += 1;
				if data.model.is_some() {
					self.model = data.model.clone();
				}
			},
			EventKind::SessionRenamed { title } => {
				let title = title.trim();
				if !title.is_empty() {
					self.title = Some(title.to_string());
				}
			},
			EventKind::ToolResult { .. }
			| EventKind::TurnFinished { .. }
			| EventKind::ContextCompacted { .. } => {},
		}
	}

	fn summary_title(&self) -> Option<String> {
		self.title.clone().or_else(|| self.first_user_title.clone())
	}
}

fn meta_from_events(events: &[JournalEvent], journal_len: u64) -> SessionMeta {
	let mut meta = SessionMeta::empty(journal_len);
	for event in events {
		meta.apply(&event.kind, event.ts);
	}
	meta
}

fn meta_path_for(sessions_dir: &Path, session_id: &str) -> PathBuf {
	sessions_dir.join(format!("{session_id}.meta.json"))
}

fn read_meta(path: &Path) -> Option<SessionMeta> {
	let data = fs::read(path).ok()?;
	serde_json::from_slice(&data).ok()
}

/// Directory-entry durability: syncing the file alone does not persist
/// its name (create/fork/delete/meta-rename) across power loss.
/// Best-effort at call sites: some filesystems reject dir sync.
fn sync_dir(path: &Path) -> std::io::Result<()> {
	File::open(path)?.sync_all()
}

fn write_meta(path: &Path, meta: &SessionMeta) -> std::io::Result<()> {
	let tmp_path = path.with_extension("meta.tmp");
	let data = serde_json::to_string(meta)
		.map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
	fs::write(&tmp_path, data.as_bytes())?;
	OpenOptions::new().write(true).open(&tmp_path)?.sync_all()?;
	set_file_mode(&tmp_path);
	fs::rename(&tmp_path, path)?;
	set_file_mode(path);
	if let Some(parent) = path.parent() {
		let _ = sync_dir(parent);
	}
	Ok(())
}

/// Outcome of one capped line read: `consumed` counts every byte taken
/// from the reader (including a discarded over-cap tail), `terminated`
/// records whether the line ended at `\n` (vs EOF mid-line).
#[derive(Clone, Copy)]
enum CappedLine {
	Line { consumed: u64, terminated: bool },
	TooLong { consumed: u64, terminated: bool },
}

impl CappedLine {
	fn consumed(&self) -> u64 {
		match self {
			CappedLine::Line { consumed, .. } | CappedLine::TooLong { consumed, .. } => *consumed,
		}
	}

	fn terminated(&self) -> bool {
		match self {
			CappedLine::Line { terminated, .. } | CappedLine::TooLong { terminated, .. } => {
				*terminated
			},
		}
	}

	fn too_long(&self) -> bool {
		matches!(self, CappedLine::TooLong { .. })
	}
}

/// Reads one line into the reused `out` buffer without ever storing more
/// than `cap` bytes: `None` = EOF with nothing read, `TooLong` = line
/// exceeded the cap (tail discarded up to the newline, `out` cleared).
fn read_line_into<R: BufRead>(
	reader: &mut R,
	cap: usize,
	out: &mut Vec<u8>,
) -> Option<CappedLine> {
	out.clear();
	let mut consumed: u64 = 0;
	let mut too_long = false;
	loop {
		let (take, found_newline) = {
			let buf = reader.fill_buf().ok()?;
			if buf.is_empty() {
				return if consumed == 0 && !too_long {
					None
				} else if too_long {
					out.clear();
					Some(CappedLine::TooLong { consumed, terminated: false })
				} else {
					Some(CappedLine::Line { consumed, terminated: false })
				};
			}
			match buf.iter().position(|byte| *byte == b'\n') {
				Some(pos) => {
					if !too_long && out.len() + pos + 1 <= cap {
						out.extend_from_slice(&buf[..pos + 1]);
					} else {
						too_long = true;
					}
					(pos + 1, true)
				},
				None => {
					if !too_long && out.len() + buf.len() <= cap {
						out.extend_from_slice(buf);
					} else {
						too_long = true;
					}
					(buf.len(), false)
				},
			}
		};
		consumed += take as u64;
		reader.consume(take);
		if found_newline {
			return Some(if too_long {
				out.clear();
				CappedLine::TooLong { consumed, terminated: true }
			} else {
				CappedLine::Line { consumed, terminated: true }
			});
		}
	}
}

/// Async twin of [`read_line_into`] for the tokio reader in
/// `truncate_before`: chunked reads, at most `cap` bytes stored, the
/// rest of an over-cap line discarded without unbounded growth.
async fn read_line_capped_async<R: tokio::io::AsyncBufRead + Unpin>(
	reader: &mut R,
	cap: usize,
	out: &mut Vec<u8>,
) -> std::io::Result<Option<CappedLine>> {
	use tokio::io::AsyncBufReadExt;

	out.clear();
	let mut consumed: u64 = 0;
	let mut too_long = false;
	loop {
		let (take, found_newline) = {
			let buf = reader.fill_buf().await?;
			if buf.is_empty() {
				return Ok(if consumed == 0 && !too_long {
					None
				} else if too_long {
					out.clear();
					Some(CappedLine::TooLong { consumed, terminated: false })
				} else {
					Some(CappedLine::Line { consumed, terminated: false })
				});
			}
			match buf.iter().position(|byte| *byte == b'\n') {
				Some(pos) => {
					if !too_long && out.len() + pos + 1 <= cap {
						out.extend_from_slice(&buf[..pos + 1]);
					} else {
						too_long = true;
					}
					(pos + 1, true)
				},
				None => {
					if !too_long && out.len() + buf.len() <= cap {
						out.extend_from_slice(buf);
					} else {
						too_long = true;
					}
					(buf.len(), false)
				},
			}
		};
		consumed += take as u64;
		reader.consume(take);
		if found_newline {
			return Ok(Some(if too_long {
				out.clear();
				CappedLine::TooLong { consumed, terminated: true }
			} else {
				CappedLine::Line { consumed, terminated: true }
			}));
		}
	}
}

/// Reads one `\n`-terminated line without ever buffering more than `cap`
/// bytes: `None` = EOF with nothing read, `Some(None)` = line exceeded the
/// cap (discarded up to the newline), `Some(Some(bytes))` = the line.
fn read_line_capped<R: BufRead>(reader: &mut R, cap: usize) -> Option<Option<Vec<u8>>> {
	let mut out: Vec<u8> = Vec::new();
	match read_line_into(reader, cap, &mut out) {
		None => None,
		Some(CappedLine::Line { .. }) => Some(Some(out)),
		Some(CappedLine::TooLong { .. }) => Some(None),
	}
}

fn read_header_bounded(path: &Path, session_id: &str) -> Option<SessionHeader> {
	let file = File::open(path).ok()?;
	let mut reader = BufReader::with_capacity(8 * 1024, file);
	let line = read_line_capped(&mut reader, MAX_HEADER_BYTES as usize)??;
	let header: SessionHeader = serde_json::from_slice(&line).ok()?;
	header.validate(session_id).ok()?;
	Some(header)
}
struct JsonlSessionWriter {
	file: tokio::fs::File,
	_lock: File,
	next_seq: u64,
	size: u64,
	poisoned: Option<String>,
	meta_path: PathBuf,
	path: PathBuf,
	meta: SessionMeta,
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
		self.meta.apply(&event.kind, event.ts);
		self.meta.journal_len = self.size;
		Ok(event)
	}

	async fn flush(&mut self) -> Result<()> {
		if let Some(reason) = &self.poisoned {
			return Err(ApiError::internal(format!("session journal writer is poisoned: {reason}")));
		}
		self.file.sync_data().await.map_err(io_error)
	}

	/// `session.rewind` prefix truncation: stream-scan the journal once,
	/// validating the target (must be the user message at `seq`) before
	/// dropping a single byte; only then `set_len` to the target line's
	/// start and resync writer state (size, next seq, list metadata) from
	/// the kept prefix. A corrupt/oversized line rejects the rewind with
	/// `Corrupt` — the valid prefix is never silently truncated here
	/// (same stance as `fork`).
	async fn truncate_before(&mut self, seq: u64) -> Result<RewoundJournal> {
		if let Some(reason) = &self.poisoned {
			return Err(ApiError::internal(format!("session journal writer is poisoned: {reason}")));
		}
		if seq == 0 {
			return Err(ApiError::new(
				ErrorCode::InvalidRequest,
				"seq 0 is invalid; journal seqs start at 1",
			));
		}
		self.file.sync_data().await.map_err(io_error)?;
		let reader_file = tokio::fs::File::open(&self.path).await.map_err(io_error)?;
		let mut reader = TokioBufReader::new(reader_file);
		let mut offset: u64 = 0;
		let mut prefix: Vec<JournalEvent> = Vec::new();
		let mut target: Option<(u64, String, Option<String>)> = None;
		let mut buf: Vec<u8> = Vec::new();
		let mut pending_bad = false;
		// Header line: never a rewind target, just advance the offset.
		// Capped chunked discard: an over-cap header tail is skipped
		// without unbounded buffering (the writer was opened on a valid
		// journal, so the header itself is not re-validated here).
		match read_line_capped_async(&mut reader, MAX_HEADER_BYTES as usize, &mut buf)
			.await
			.map_err(io_error)?
		{
			None => {
				return Err(ApiError::new(ErrorCode::Corrupt, "empty session journal"));
			},
			Some(line) => offset += line.consumed(),
		}
		loop {
			let line_start = offset;
			let Some(line) =
				read_line_capped_async(&mut reader, MAX_EVENT_LINE_BYTES, &mut buf)
					.await
					.map_err(io_error)?
			else {
				break;
			};
			offset += line.consumed();
			// A further line after an unparsable/over-cap one makes that
			// line corrupt-middle, not a torn tail (cf. parse_body): any
			// invalid UTF-8 in the scanned prefix surfaces here as
			// Corrupt, never as an Internal io error.
			if pending_bad {
				return Err(ApiError::new(
					ErrorCode::Corrupt,
					"session journal is corrupt; rewind unavailable (unparsable journal line)",
				));
			}
			if !line.terminated() {
				// Unterminated final fragment: torn tail, stop the scan
				// (target already matched above or genuinely absent).
				break;
			}
			if line.too_long() {
				pending_bad = true;
				continue;
			}
			let mut content: &[u8] = &buf;
			if content.last() == Some(&b'\n') {
				content = &content[..content.len() - 1];
			}
			if content.last() == Some(&b'\r') {
				content = &content[..content.len() - 1];
			}
			if content.is_empty() {
				return Err(ApiError::new(
					ErrorCode::Corrupt,
					"session journal is corrupt; rewind unavailable (blank journal line)",
				));
			}
			let event: JournalEvent =
				match std::str::from_utf8(content).ok().and_then(|text| serde_json::from_str(text).ok()) {
					Some(event) => event,
					None => {
						// Unparsable (incl. invalid UTF-8): torn only if
						// final — decided when the next line (or EOF)
						// arrives, via `pending_bad` above.
						pending_bad = true;
						continue;
					},
				};
			if event.seq > seq {
				let last = prefix.last().map_or(0, |kept| kept.seq);
				return Err(ApiError::new(
					ErrorCode::InvalidRequest,
					format!("seq {seq} not found in session journal (last seq {last})"),
				));
			}
			if event.seq == seq {
				match &event.kind {
					EventKind::UserMessage { data, .. } => {
						target = Some((line_start, data.text.clone(), data.prompt_id.clone()));
					},
					_ => {
						return Err(ApiError::new(
							ErrorCode::InvalidRequest,
							format!(
								"seq {seq} is not a user message; rewind targets a user message"
							),
						));
					},
				}
				break;
			}
			prefix.push(event);
		}
		let Some((keep_len, text, prompt_id)) = target else {
			let last = prefix.last().map_or(0, |kept| kept.seq);
			return Err(ApiError::new(
				ErrorCode::InvalidRequest,
				format!("seq {seq} not found in session journal (last seq {last})"),
			));
		};
		if let Err(error) = self.file.set_len(keep_len).await {
			let message = format!("journal truncate failed: {error}");
			self.poisoned = Some(message.clone());
			return Err(ApiError::internal(message));
		}
		if let Err(error) = self.file.sync_data().await {
			let message = format!("journal truncate sync failed: {error}");
			self.poisoned = Some(message.clone());
			return Err(ApiError::internal(message));
		}
		self.size = keep_len;
		self.next_seq = prefix.last().map_or(1, |kept| kept.seq + 1);
		self.meta = meta_from_events(&prefix, self.size);
		let _ = write_meta(&self.meta_path, &self.meta);
		Ok(RewoundJournal { events: prefix, text, prompt_id })
	}
}

/// Writer handed out for corrupt journals: holds the session lock so no
/// concurrent writer can open it, rejects every append.
struct ReadOnlyWriter {
	_lock: File,
}

#[async_trait]
impl SessionWriter for ReadOnlyWriter {
	async fn append(&mut self, _kind: EventKind) -> Result<JournalEvent> {
		Err(ApiError::new(
			ErrorCode::Corrupt,
			"session journal is corrupt; session is read-only",
		))
	}

	async fn flush(&mut self) -> Result<()> {
		Ok(())
	}

	async fn truncate_before(&mut self, _seq: u64) -> Result<RewoundJournal> {
		Err(ApiError::new(
			ErrorCode::Corrupt,
			"session journal is corrupt; rewind unavailable (session is read-only)",
		))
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
		let _ = sync_dir(&self.sessions_dir);
		let meta_path = meta_path_for(&self.sessions_dir, session_id);
		let _ = write_meta(&meta_path, &SessionMeta::empty(line.len() as u64));
		Ok(header)
	}

	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession> {
		let path = self.session_path(session_id)?;
		if !path.exists() {
			return Err(ApiError::new(ErrorCode::NotFound, "session not found"));
		}
		let lock = self.acquire_lock(session_id)?;
		let (header, events, recover_len) = match read_journal(&path, session_id) {
			Ok(parsed) if !parsed.corrupt => (parsed.header, parsed.events, parsed.recover_len),
			Ok(parsed) => {
				// Degraded read-only open: valid prefix only, no truncation,
				// no append handle; the writer rejects every append and the
				// journal bytes are never touched.
				let writer = ReadOnlyWriter { _lock: lock };
				return Ok(OpenedSession {
					header: parsed.header,
					events: parsed.events,
					writer: Box::new(writer),
					corrupt: true,
				});
			},
			Err(error) if error.code == ErrorCode::Corrupt => {
				// Header-corrupt journal: where a header is salvageable
				// (workspace present, session_id not contradicting the
				// request) and the body is seq-contiguous, the body events
				// are returned and the header line is healed in place
				// (atomic rewrite via temp file + rename) before appends
				// resume with the next seq. A corrupt body degrades to a
				// read-only prefix open. Oversized journals keep the
				// original Corrupt error.
				let too_large =
					fs::metadata(&path).map_or(false, |meta| meta.len() > MAX_JOURNAL_BYTES);
				if too_large {
					return Err(ApiError::new(
						ErrorCode::Corrupt,
						format!(
							"session journal header is corrupt and cannot be recovered ({}) — open read-only unavailable; delete the session from the session list if unwanted",
							error.message
						),
					));
				}
				match salvage_journal(&path, session_id) {
					Some(salvaged) if salvaged.contiguous_valid => {
						match heal_header_file(
							&path,
							&salvaged.header,
							salvaged.body_start,
							salvaged.body_valid_len,
						) {
							Ok(healed_header) => (healed_header, salvaged.events, None),
							Err(_) => {
								let writer = ReadOnlyWriter { _lock: lock };
								return Ok(OpenedSession {
									header: salvaged.header,
									events: salvaged.events,
									writer: Box::new(writer),
									corrupt: true,
								});
							},
						}
					},
					Some(salvaged) => {
						let writer = ReadOnlyWriter { _lock: lock };
						return Ok(OpenedSession {
							header: salvaged.header,
							events: salvaged.events,
							writer: Box::new(writer),
							corrupt: true,
						});
					},
					None => {
						return Err(ApiError::new(
							ErrorCode::Corrupt,
							format!(
								"session journal header is corrupt and cannot be recovered ({}) — open read-only unavailable; delete the session from the session list if unwanted",
								error.message
							),
						));
					},
				}
			},
			Err(error) => return Err(error),
		};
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
		let meta = meta_from_events(&events, size);
		let writer = JsonlSessionWriter {
			file: tokio::fs::File::from_std(std_file),
			path: path.clone(),
			_lock: lock,
			next_seq,
			size,
			poisoned: None,
			meta_path: meta_path.clone(),
			meta,
		};
		let _ = write_meta(&meta_path, &writer.meta);
		Ok(OpenedSession { header, events, writer: Box::new(writer), corrupt: false })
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
		let meta_path = meta_path_for(&self.sessions_dir, session_id);
		match fs::remove_file(&meta_path) {
			Ok(()) => {},
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
			Err(error) => return Err(io_error(error)),
		}
		let _ = sync_dir(&self.sessions_dir);
		Ok(())
	}

	async fn fork(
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
		// Snapshot copy without the writer lock: forking the active (even running) session is allowed because fork never mutates the source (legacy fork settles writes, copies, then switches: crates/aragent/src/rpc/session.rs:1828-1830,1900). read_journal drops a torn final line left by a concurrent append (partial-tail recovery in parse_journal), so the copy is a consistent prefix.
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
		// Forked header: fresh id and timestamp, parent provenance (adapted from legacy fork header rewrite: crates/aragent/src/session.rs:5507-5512, kept in place).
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
		let _ = write_meta(&meta_path_for(&self.sessions_dir, new_session_id), &meta);
		Ok(header)
	}
}

struct ParsedJournal {
	header: SessionHeader,
	events: Vec<JournalEvent>,
	recover_len: Option<u64>,
	corrupt: bool,
}

// Heal-scan line bound: covers the worst validation-legal event line
// (4 attachments ≈ 11.2 MiB base64 + text/prompt_id/model JSON-escaped
// bounded by max_text_bytes); larger configured text bounds could still
// exceed it — then only meta heals incompletely, the journal stays
// authoritative.
const MAX_EVENT_LINE_BYTES: usize = 32 * 1024 * 1024;

/// Bounded streaming recomputation of list aggregates (self-heal path when
/// the sidecar cache is missing or stale): header and every event line are
/// read through caps, unparsable/oversized lines are skipped instead of
/// hiding the whole session. Aggregate semantics: latest rename wins, else
/// first user line as title, model of the last assistant that carries one;
/// latest-rename replay adapted from legacy title_change handling
/// (crates/aragent/src/rpc/session.rs:4015-4017).
fn compute_meta_parts(
	path: &Path,
	session_id: &str,
) -> Option<(SessionHeader, SessionMeta, bool)> {
	let journal_len = fs::metadata(path).map(|metadata| metadata.len()).ok()?;
	let file = File::open(path).ok()?;
	let mut reader = BufReader::with_capacity(64 * 1024, file);
	let header_line = read_line_capped(&mut reader, MAX_HEADER_BYTES as usize)??;
	let header: SessionHeader = serde_json::from_slice(&header_line).ok()?;
	header.validate(session_id).ok()?;
	if journal_len > MAX_JOURNAL_BYTES {
		// Over-cap journals cannot open (read_journal rejects them):
		// list them corrupt without scanning an unbounded body.
		return Some((header, SessionMeta::empty(journal_len), true));
	}
	let mut meta = SessionMeta::empty(journal_len);
	let mut expected_seq: u64 = 1;
	let mut corrupt = false;
	// An unparsable/over-cap line is only torn-tail (recoverable) when
	// final; the next line's arrival proves it corrupt-middle. Aggregates
	// stay best-effort (later valid events still fold), seq continuity
	// (1..=N, no gaps/dups) decides the corrupt flag.
	let mut pending_bad = false;
	let mut buf: Vec<u8> = Vec::new();
	loop {
		let Some(line) = read_line_into(&mut reader, MAX_EVENT_LINE_BYTES, &mut buf) else {
			break;
		};
		if pending_bad {
			corrupt = true;
			pending_bad = false;
		}
		if line.too_long() {
			pending_bad = true;
			continue;
		}
		let mut content: &[u8] = &buf;
		if content.last() == Some(&b'\n') {
			content = &content[..content.len() - 1];
		}
		if content.last() == Some(&b'\r') {
			content = &content[..content.len() - 1];
		}
		if content.is_empty() {
			corrupt = true;
			continue;
		}
		match std::str::from_utf8(content)
			.ok()
			.and_then(|text| serde_json::from_str::<JournalEvent>(text).ok())
		{
			Some(event) => {
				if event.seq != expected_seq {
					corrupt = true;
					if event.seq >= expected_seq {
						expected_seq = event.seq.saturating_add(1);
					}
				} else {
					expected_seq += 1;
				}
				meta.apply(&event.kind, event.ts);
			},
			None => pending_bad = true,
		}
	}
	Some((header, meta, corrupt))
}

/// Fast path for `session.list`: bounded header read + sidecar aggregates
/// when the sidecar journal length matches the file size; otherwise the
/// bounded streaming recomputation above (and the sidecar is rewritten).
/// The returned flag marks journals that would not open cleanly (seq
/// gaps/dups, corrupt-middle lines, over-cap size); a torn final line
/// alone stays healthy.
fn load_meta_parts(
	sessions_dir: &Path,
	path: &Path,
	session_id: &str,
) -> Option<(SessionHeader, SessionMeta, Option<u64>, bool)> {
	let file_size_bytes = fs::metadata(path).map(|metadata| metadata.len()).ok();
	let oversized = file_size_bytes.is_some_and(|size| size > MAX_JOURNAL_BYTES);
	let meta_path = meta_path_for(sessions_dir, session_id);
	if let (Some(size), Some(meta)) = (file_size_bytes, read_meta(&meta_path)) {
		if meta.journal_len == size {
			if let Some(header) = read_header_bounded(path, session_id) {
				// Legacy sidecars (written before the corrupt verdict was
				// persisted) carry None: fall through to recomputation,
				// which rewrites the sidecar with the verdict known.
				if let Some(cached_corrupt) = meta.corrupt {
					return Some((header, meta, file_size_bytes, cached_corrupt || oversized));
				}
			}
		}
	}
	let (header, mut meta, corrupt) = compute_meta_parts(path, session_id)?;
	meta.corrupt = Some(corrupt);
	if !oversized {
		let _ = write_meta(&meta_path, &meta);
	}
	Some((header, meta, file_size_bytes, corrupt || oversized))
}

fn file_modified_ms(path: &Path) -> u64 {
	fs::metadata(path)
		.and_then(|metadata| metadata.modified())
		.ok()
		.and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
		.map_or(0, |duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
}

/// Lenient first-line parse for corrupt journals: extracts header fields
/// without validation. Bounded by MAX_HEADER_BYTES; an oversized/unterminated
/// first line yields nothing.
fn salvage_header_value(path: &Path) -> Option<serde_json::Value> {
	let file = File::open(path).ok()?;
	let mut reader = BufReader::with_capacity(8 * 1024, file);
	let line = read_line_capped(&mut reader, MAX_HEADER_BYTES as usize)??;
	serde_json::from_slice(&line).ok()
}

/// Summary for a header-corrupt journal: identity from the (validated)
/// filename, timestamps/size from file metadata, title/activity/model
/// best-effort from the sidecar cache. Never reads the whole journal.
fn corrupt_summary(sessions_dir: &Path, path: &Path, session_id: &str) -> SessionSummary {
	let metadata = fs::metadata(path).ok();
	let file_size_bytes = metadata.as_ref().map(|metadata| metadata.len());
	let modified_ms = file_modified_ms(path);
	let salvaged = salvage_header_value(path);
	let workspace = salvaged
		.as_ref()
		.and_then(|value| value.get("workspace"))
		.and_then(serde_json::Value::as_str)
		.unwrap_or_default()
		.to_string();
	let created_at = salvaged
		.as_ref()
		.and_then(|value| value.get("created_at"))
		.and_then(serde_json::Value::as_u64)
		.filter(|created_at| *created_at > 0)
		.unwrap_or(modified_ms);
	let meta = read_meta(&meta_path_for(sessions_dir, session_id));
	SessionSummary {
		id: session_id.to_string(),
		created_at,
		workspace,
		title: meta.as_ref().and_then(SessionMeta::summary_title),
		last_activity_at: meta
			.as_ref()
			.and_then(|meta| meta.last_activity_at)
			.filter(|ts| *ts > 0)
			.or_else(|| (modified_ms > 0).then_some(modified_ms)),
		file_size_bytes,
		message_count: meta.as_ref().map(|meta| meta.message_count),
		model: meta.and_then(|meta| meta.model),
		corrupt: true,
	}
}

/// Header recoverable enough for a salvage open: a workspace is present
/// and any session_id in the file matches the requested id. Version/type
/// mismatches are tolerated (the healed rewrite stamps v=1);
/// identity is taken from the requested id, which delete/list also use.
fn salvaged_header_from_value(
	value: &serde_json::Value,
	path: &Path,
	session_id: &str,
) -> Option<SessionHeader> {
	let workspace = value.get("workspace")?.as_str()?.trim();
	if workspace.is_empty() {
		return None;
	}
	if let Some(file_id) = value.get("session_id").and_then(serde_json::Value::as_str) {
		if file_id != session_id {
			return None;
		}
	}
	let created_at = value
		.get("created_at")
		.and_then(serde_json::Value::as_u64)
		.filter(|created_at| *created_at > 0)
		.unwrap_or_else(|| file_modified_ms(path));
	Some(SessionHeader {
		kind: "session.header".to_string(),
		v: value
			.get("v")
			.and_then(serde_json::Value::as_u64)
			.and_then(|v| u32::try_from(v).ok())
			.unwrap_or(1),
		session_id: session_id.to_string(),
		created_at,
		workspace: workspace.to_string(),
		parent_session_id: value
			.get("parent_session_id")
			.and_then(serde_json::Value::as_str)
			.map(str::to_string),
		forked_from_seq: value.get("forked_from_seq").and_then(serde_json::Value::as_u64),
	})
}

/// Salvaged header plus its body parse: `body_valid_len` is the byte
/// length of the valid contiguous body prefix (raw bytes preserved by
/// the heal rewrite); `contiguous_valid` is false when the body itself
/// is corrupt-middle / seq-gapped (prefix events still returned).
struct SalvagedJournal {
	header: SessionHeader,
	events: Vec<JournalEvent>,
	body_start: u64,
	body_valid_len: u64,
	contiguous_valid: bool,
}

fn salvage_journal(path: &Path, session_id: &str) -> Option<SalvagedJournal> {
	let file = File::open(path).ok()?;
	let mut reader = BufReader::with_capacity(64 * 1024, file);
	let mut buf: Vec<u8> = Vec::new();
	let header_len = match read_line_into(&mut reader, MAX_HEADER_BYTES as usize, &mut buf)? {
		CappedLine::Line { consumed, .. } => consumed,
		CappedLine::TooLong { .. } => return None,
	};
	let value: serde_json::Value = serde_json::from_slice(&buf).ok()?;
	let header = salvaged_header_from_value(&value, path, session_id)?;
	let body = parse_body(&mut reader, header_len, MAX_EVENT_LINE_BYTES);
	Some(SalvagedJournal {
		header,
		events: body.events,
		body_start: header_len,
		body_valid_len: body.valid_end.saturating_sub(header_len),
		contiguous_valid: !body.corrupt,
	})
}

/// Rewrites a salvageable journal with a valid header line (v=1,
/// salvaged workspace/id/created_at/provenance) followed by the raw
/// valid body bytes verbatim, via temp file + fsync + atomic rename +
/// dir sync. Returns the healed header now live in the file.
fn heal_header_file(
	path: &Path,
	header: &SessionHeader,
	body_start: u64,
	body_valid_len: u64,
) -> std::io::Result<SessionHeader> {
	let mut healed = header.clone();
	healed.kind = "session.header".to_string();
	healed.v = 1;
	let mut line = serde_json::to_string(&healed)
		.map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
	line.push('\n');
	let tmp_path = path.with_extension("heal.tmp");
	let result = (|tmp_path: &Path| -> std::io::Result<()> {
		let mut tmp = File::create(tmp_path)?;
		tmp.write_all(line.as_bytes())?;
		let mut source = File::open(path)?;
		source.seek(SeekFrom::Start(body_start))?;
		let copied = std::io::copy(&mut source.take(body_valid_len), &mut tmp)?;
		if copied != body_valid_len {
			return Err(std::io::Error::new(
				std::io::ErrorKind::UnexpectedEof,
				"salvaged body shrank during heal",
			));
		}
		tmp.sync_all()?;
		set_file_mode(tmp_path);
		fs::rename(tmp_path, path)?;
		set_file_mode(path);
		if let Some(parent) = path.parent() {
			let _ = sync_dir(parent);
		}
		Ok(())
	})(&tmp_path);
	if result.is_err() {
		let _ = fs::remove_file(&tmp_path);
	}
	result.map(|()| healed)
}

fn title_from_user_text(text: &str) -> Option<String> {
	let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
	Some(line.chars().take(80).collect())
}

fn read_journal(path: &Path, session_id: &str) -> Result<ParsedJournal> {
	let file = File::open(path).map_err(io_error)?;
	let metadata = file.metadata().map_err(io_error)?;
	if metadata.len() > MAX_JOURNAL_BYTES {
		return Err(ApiError::new(ErrorCode::Corrupt, "session journal is too large"));
	}
	// Streaming parse: header + body lines through capped, reused
	// buffers — never a whole-file Vec (up to the 256 MiB cap).
	let mut reader = BufReader::with_capacity(64 * 1024, file);
	parse_journal(&mut reader, session_id)
}

/// Streaming body parse shared by the strict journal parse and the
/// salvage path. Seq continuity (1..=N) is enforced; a malformed
/// (unparsable / invalid-UTF-8 / over-cap) FINAL line — terminated by
/// `\n` or not — is a recoverable torn tail (`recover_len` = its start
/// offset, valid prefix kept, `corrupt` stays false), while a bad line
/// with anything after it, a blank line, or a seq gap/dup is corrupt.
/// An unterminated final fragment is torn even when it happens to
/// parse (its event was never acked): dropped, `recover_len` its start.
/// `valid_end` is the offset just past the last valid event line.
struct BodyParse {
	events: Vec<JournalEvent>,
	corrupt: bool,
	recover_len: Option<u64>,
	valid_end: u64,
}

fn parse_body<R: BufRead>(reader: &mut R, start_offset: u64, cap: usize) -> BodyParse {
	let mut events: Vec<JournalEvent> = Vec::new();
	let mut expected_seq: u64 = 1;
	let mut corrupt = false;
	let mut recover_len: Option<u64> = None;
	let mut offset = start_offset;
	let mut valid_end = start_offset;
	let mut pending_bad: Option<u64> = None;
	let mut buf: Vec<u8> = Vec::new();
	loop {
		let line_start = offset;
		let Some(line) = read_line_into(reader, cap, &mut buf) else { break };
		offset += line.consumed();
		if pending_bad.is_some() {
			corrupt = true;
			break;
		}
		if !line.terminated() {
			recover_len = Some(line_start);
			break;
		}
		if line.too_long() {
			pending_bad = Some(line_start);
			continue;
		}
		let mut content: &[u8] = &buf;
		if content.last() == Some(&b'\n') {
			content = &content[..content.len() - 1];
		}
		if content.last() == Some(&b'\r') {
			content = &content[..content.len() - 1];
		}
		if content.is_empty() {
			corrupt = true;
			break;
		}
		match std::str::from_utf8(content)
			.ok()
			.and_then(|text| serde_json::from_str::<JournalEvent>(text).ok())
		{
			Some(event) => {
				if event.seq != expected_seq {
					corrupt = true;
					break;
				}
				expected_seq += 1;
				valid_end = offset;
				events.push(event);
			},
			None => pending_bad = Some(line_start),
		}
	}
	if !corrupt {
		if let Some(start) = pending_bad {
			recover_len = Some(start);
		}
	}
	BodyParse { events, corrupt, recover_len, valid_end }
}

fn parse_journal<R: BufRead>(reader: &mut R, session_id: &str) -> Result<ParsedJournal> {
	let mut buf: Vec<u8> = Vec::new();
	let header_len = match read_line_into(reader, MAX_HEADER_BYTES as usize, &mut buf) {
		None => {
			return Err(ApiError::new(ErrorCode::Corrupt, "empty session journal"));
		},
		Some(CappedLine::TooLong { .. }) => {
			return Err(ApiError::new(
				ErrorCode::Corrupt,
				"session journal header is too large",
			));
		},
		Some(CappedLine::Line { consumed, terminated }) => {
			if !terminated {
				return Err(ApiError::new(ErrorCode::Corrupt, "incomplete session header"));
			}
			consumed
		},
	};
	let mut content: &[u8] = &buf;
	if content.last() == Some(&b'\n') {
		content = &content[..content.len() - 1];
	}
	if content.last() == Some(&b'\r') {
		content = &content[..content.len() - 1];
	}
	let header_line = std::str::from_utf8(content).map_err(|_| {
		ApiError::new(ErrorCode::Corrupt, "session journal is not UTF-8")
	})?;
	let header: SessionHeader = serde_json::from_str(header_line).map_err(serialize_error)?;
	header.validate(session_id)?;
	let body = parse_body(reader, header_len, MAX_EVENT_LINE_BYTES);
	Ok(ParsedJournal { header, events: body.events, recover_len: body.recover_len, corrupt: body.corrupt })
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
	async fn salvage_header_heals_and_returns_body_events() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let path = dir.join("bad.jsonl");
		let event_line = |seq: u64, ts: u64, kind: EventKind| {
			serde_json::to_string(&JournalEvent {
				seq,
				event_id: format!("ev-{seq}"),
				ts,
				kind,
			})
			.expect("event json")
		};
		let mut journal = String::from(
			"{\"type\":\"session.header\",\"v\":2,\"session_id\":\"bad\",\"created_at\":7,\"workspace\":\"default\"}\n",
		);
		journal.push_str(&event_line(1, 11, user("salvaged hello")));
		journal.push('\n');
		journal.push_str(&event_line(2, 12, assistant("hi", None)));
		journal.push('\n');
		journal.push_str("{\"seq\":3");
		fs::write(&path, journal.as_bytes()).expect("write");
		// v=2 header is validate-corrupt but salvageable (workspace +
		// matching session_id), and the body is seq-contiguous: body
		// events come back, the torn partial tail is dropped, and the
		// header line is healed to a valid v=1 header before appends.
		let mut opened = store.open_writer("bad").await.expect("salvage open");
		assert!(!opened.corrupt);
		assert_eq!(opened.events.len(), 2);
		assert_eq!(opened.events[0].seq, 1);
		assert_eq!(opened.events[1].seq, 2);
		assert_eq!(opened.header.session_id, "bad");
		assert_eq!(opened.header.workspace, "default");
		assert_eq!(opened.header.v, 1);
		assert_eq!(opened.header.created_at, 7);
		let appended = opened.writer.append(user("after heal")).await.expect("append after heal");
		assert_eq!(appended.seq, 3);
		drop(opened);
		let reopened = store.open_writer("bad").await.expect("reopen healed");
		assert!(!reopened.corrupt);
		assert_eq!(reopened.events.len(), 3);
		assert_eq!(reopened.header.v, 1);
		drop(reopened);
		let bytes = fs::read(&path).expect("read");
		assert!(bytes.ends_with(b"\n"));
		assert!(!String::from_utf8_lossy(&bytes).contains("\"v\":2"));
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
		let appended = opened.writer.append(user("x")).await.expect("append after torn truncation");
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
			opened.writer.append(user("second")).await.expect("append 2");
		}
		let path = dir.join("s-one.jsonl");
		let mut file = OpenOptions::new().append(true).open(&path).expect("append open");
		file.write_all(b"{broken}\n").expect("bad line");
		drop(file);
		// The bad line is final: torn-tail recovery truncates it and the
		// valid prefix stays writable (seq resumes at 3).
		let mut opened = store.open_writer("s-one").await.expect("open");
		assert!(!opened.corrupt);
		assert_eq!(opened.events.len(), 2);
		assert_eq!(opened.events[0].seq, 1);
		assert_eq!(opened.events[1].seq, 2);
		let appended = opened.writer.append(user("third")).await.expect("append after torn");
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
			!sessions.iter().find(|s| s.id == "s-one").expect("healthy").corrupt
		);
		let bad = sessions.iter().find(|s| s.id == "bad").expect("corrupt listed");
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
		let junk = sessions.iter().find(|s| s.id == "junk").expect("corrupt listed");
		assert!(junk.corrupt);
		assert!(junk.created_at > 0, "created_at falls back to file mtime");
		let error = store.open_writer("junk").await.err().expect("unsalvageable open");
		assert_eq!(error.code, ErrorCode::Corrupt);
		assert!(
			error.message.contains("cannot be recovered"),
			"clear message: {}",
			error.message
		);
		store.delete("junk").await.expect("delete corrupt");
		assert!(!path.exists());
		assert!(store.list().await.expect("list").is_empty());
		let _ = fs::remove_dir_all(&dir);
	}

	fn assistant(text: &str, model: Option<&str>) -> EventKind {
		EventKind::AssistantMessage {
			turn_id: "t-1".to_string(),
			data: aragent_engine::AssistantMessageData {
				text: text.to_string(),
				tool_calls: Vec::new(),
				reasoning: String::new(),
				usage: None,
				model: model.map(str::to_string),
				synthetic: false,
			},
		}
	}

	fn user(text: &str) -> EventKind {
		EventKind::UserMessage {
			turn_id: "t-1".to_string(),
			data: aragent_engine::UserMessageData { text: text.to_string(), prompt_id: None, attachments: Vec::new() },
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
	async fn list_marks_seq_gap_corrupt() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-gap", "default").await.expect("create");
		let mut opened = store.open_writer("s-gap").await.expect("open");
		opened.writer.append(user("first")).await.expect("user");
		drop(opened);
		let gap_line = serde_json::to_string(&JournalEvent {
			seq: 3,
			event_id: "ev-3".to_string(),
			ts: 42,
			kind: user("gap"),
		})
		.expect("gap event");
		let mut file = OpenOptions::new()
			.append(true)
			.open(dir.join("s-gap.jsonl"))
			.expect("open raw");
		file.write_all(format!("{gap_line}\n").as_bytes()).expect("append gap");
		drop(file);
		fs::remove_file(meta_path_for(&dir, "s-gap")).expect("remove sidecar");
		let sessions = store.list().await.expect("list");
		let gap = sessions.iter().find(|s| s.id == "s-gap").expect("gap listed");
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
		file.set_len(MAX_JOURNAL_BYTES + 1).expect("extend past cap");
		drop(file);
		let sessions = store.list().await.expect("list");
		let huge = sessions.iter().find(|s| s.id == "s-huge").expect("huge listed");
		assert!(huge.corrupt, "over-cap journal must list corrupt");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn empty_sessions_sort_by_created_at_fallback() {
		let dir = temp_dir("aragent-store");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let header = |id: &str, created_at: u64| {
			format!(
				"{{\"type\":\"session.header\",\"v\":1,\"session_id\":\"{id}\",\"created_at\":{created_at},\"workspace\":\"default\"}}\n"
			)
		};
		fs::write(dir.join("s-old-empty.jsonl"), header("s-old-empty", 100)).expect("old empty");
		fs::write(dir.join("s-new-empty.jsonl"), header("s-new-empty", 200)).expect("new empty");
		let active_event = serde_json::to_string(&JournalEvent {
			seq: 1,
			event_id: "ev-1".to_string(),
			ts: 150,
			kind: user("active"),
		})
		.expect("event");
		fs::write(
			dir.join("s-active.jsonl"),
			format!("{}{active_event}\n", header("s-active", 50)),
		)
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
				data: aragent_engine::TurnFinishedData {
					status: aragent_engine::TurnStatus::Completed,
					error: None,
					reason: None,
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
		// Writer is still open (active session): snapshot fork must not take the lock or fail.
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
		opened.writer.append(assistant("answer one", Some("m"))).await.expect("assistant 1");
		opened.writer.append(user("second")).await.expect("user 2");
		opened.writer.append(assistant("answer two", Some("m"))).await.expect("assistant 2");
		// Writer stays open (active-session path): truncate before seq 3.
		let rewound = opened.writer.truncate_before(3).await.expect("truncate");
		assert_eq!(rewound.text, "second");
		assert_eq!(rewound.events.len(), 2);
		let appended = opened.writer.append(user("second retry")).await.expect("append after rewind");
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
		opened.writer.append(assistant("answer", None)).await.expect("assistant");
		drop(opened);
		let path = dir.join("s-rewind.jsonl");
		let before = fs::read(&path).expect("read");
		for seq in [99u64, 2, 0] {
			let error = store.rewind("s-rewind", seq).await.expect_err("bad rewind target");
			assert_eq!(error.code, ErrorCode::InvalidRequest, "seq {seq}");
			assert_eq!(fs::read(&path).expect("read"), before, "seq {seq} left bytes intact");
		}

		// Corrupt middle line: read-only open, rewind rejected as Corrupt.
		let mut file = OpenOptions::new().append(true).open(&path).expect("append open");
		file.write_all(b"{broken}\n{also broken}\n").expect("malformed lines");
		drop(file);
		let corrupt_before = fs::read(&path).expect("read");
		let error = store.rewind("s-rewind", 1).await.expect_err("corrupt rewind");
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
			"{\"type\":\"session.header\",\"v\":1,\"session_id\":\"s-legacy\",\"created_at\":7,\"workspace\":\"default\"}\n",
			"{\"seq\":1,\"event_id\":\"ev-1\",\"ts\":11,\"type\":\"user.message\",\"turn_id\":\"t-1\",\"data\":{\"text\":\"legacy hello\"}}\n",
			"{\"seq\":2,\"event_id\":\"ev-2\",\"ts\":12,\"type\":\"assistant.message\",\"turn_id\":\"t-1\",\"data\":{\"text\":\"hi\"}}\n",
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
}
