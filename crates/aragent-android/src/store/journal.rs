use std::{
	fs::{self, File},
	io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
	path::{Path, PathBuf},
};

use aragent_engine::{
	ApiError, ErrorCode, EventKind, JournalEvent, Result, RewoundJournal, SessionHeader,
	SessionWriter, now_ms, unique_id,
};
use async_trait::async_trait;
use tokio::io::{AsyncWriteExt, BufReader as TokioBufReader};

use super::meta::{SessionMeta, meta_from_events, write_meta};
use super::{
	BlobStore, MAX_HEADER_BYTES, MAX_JOURNAL_BYTES, file_modified_ms, io_error, serialize_error,
	set_file_mode, sync_dir,
};
/// Outcome of one capped line read: `consumed` counts every byte taken
/// from the reader (including a discarded over-cap tail), `terminated`
/// records whether the line ended at `\n` (vs EOF mid-line).
#[derive(Clone, Copy)]
pub(crate) enum CappedLine {
	Line { consumed: u64, terminated: bool },
	TooLong { consumed: u64, terminated: bool },
}

impl CappedLine {
	pub(crate) fn consumed(&self) -> u64 {
		match self {
			CappedLine::Line { consumed, .. } | CappedLine::TooLong { consumed, .. } => *consumed,
		}
	}

	pub(crate) fn terminated(&self) -> bool {
		match self {
			CappedLine::Line { terminated, .. } | CappedLine::TooLong { terminated, .. } => {
				*terminated
			},
		}
	}

	pub(crate) fn too_long(&self) -> bool {
		matches!(self, CappedLine::TooLong { .. })
	}
}

/// Reads one line into the reused `out` buffer without ever storing more
/// than `cap` bytes: `None` = EOF with nothing read, `TooLong` = line
/// exceeded the cap (tail discarded up to the newline, `out` cleared).
pub(crate) fn read_line_into<R: BufRead>(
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
pub(crate) fn read_line_capped<R: BufRead>(reader: &mut R, cap: usize) -> Option<Option<Vec<u8>>> {
	let mut out: Vec<u8> = Vec::new();
	match read_line_into(reader, cap, &mut out) {
		None => None,
		Some(CappedLine::Line { .. }) => Some(Some(out)),
		Some(CappedLine::TooLong { .. }) => Some(None),
	}
}

pub(crate) fn read_header_bounded(path: &Path, session_id: &str) -> Option<SessionHeader> {
	let file = File::open(path).ok()?;
	let mut reader = BufReader::with_capacity(8 * 1024, file);
	let line = read_line_capped(&mut reader, MAX_HEADER_BYTES as usize)??;
	let header: SessionHeader = serde_json::from_slice(&line).ok()?;
	header.validate(session_id).ok()?;
	Some(header)
}
pub(crate) struct JsonlSessionWriter {
	pub(crate) file: tokio::fs::File,
	pub(crate) _lock: File,
	pub(crate) next_seq: u64,
	pub(crate) size: u64,
	pub(crate) poisoned: Option<String>,
	pub(crate) meta_path: PathBuf,
	pub(crate) path: PathBuf,
	pub(crate) meta: SessionMeta,
	pub(crate) blobs: BlobStore,
}

/// Fsync policy A (OMP TS parity, `session-storage.ts:17-38`): appends are
/// synchronous writes into the page cache with no per-append fsync, so a
/// software crash still sees every acknowledged entry, while power loss
/// may still drop the last page — events since the last sync below (or an
/// explicit `flush`) are lost. Only critical kinds sync on append:
/// `turn.finished` is the terminal turn boundary a completed turn is
/// acknowledged on (its `sync_data` also flushes the whole turn's earlier
/// page-cache events), and `session.compacted` is a structural checkpoint
/// that replaces all history up to `compacted_until_seq` — losing it while
/// later events survive would silently resurrect the pre-compaction
/// history. Both are rare (once per turn / per compaction), so the cost is
/// one sync per turn instead of one per event. Mid-turn kinds and
/// `session.renamed` (cosmetic, re-appliable) do not sync; loss is bounded
/// to the in-progress turn. The rollback path keeps its own `sync_data`
/// so a truncated failed append cannot resurrect after power loss.
fn append_requires_sync(kind: &EventKind) -> bool {
	matches!(kind, EventKind::TurnFinished { .. } | EventKind::ContextCompacted { .. })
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
		// Persistence intercept: the returned event keeps inline payloads,
		// but the journal line extracts large attachments to the CAS blob
		// store and is truncate-bounded to MAX_EVENT_LINE_BYTES, so a
		// session can never append a line its own reader would reject.
		let mut value = serde_json::to_value(&event).map_err(serialize_error)?;
		self.blobs.extract_value(&mut value)?;
		let mut line = serde_json::to_string(&value).map_err(serialize_error)?;
		// The reader's cap counts content + `\n`, so a line the reader
		// accepts has content <= MAX_EVENT_LINE_BYTES - 1. Bound to
		// that, and never write a line still over it: after the
		// truncate guard, reject rather than self-poison the journal
		// into a corrupt reopen.
		let bound = MAX_EVENT_LINE_BYTES - 1;
		if line.len() > bound {
			truncate_value_to_fit(&mut value, bound);
			line = serde_json::to_string(&value).map_err(serialize_error)?;
			if line.len() > bound {
				return Err(ApiError::new(
					ErrorCode::InvalidRequest,
					"event is too large to persist within the journal line limit",
				));
			}
		}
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
		// Fsync policy A: only critical kinds sync here (see
		// `append_requires_sync`); other appends are durable against a
		// software crash via the synchronous page-cache write above and
		// are flushed by the next critical append or explicit `flush`.
		if append_requires_sync(&event.kind) {
			if let Err(error) = self.file.sync_data().await {
				return Err(self.rollback_failed_append(error).await);
			}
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
			let Some(line) = read_line_capped_async(&mut reader, MAX_EVENT_LINE_BYTES, &mut buf)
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
			let event: JournalEvent = match std::str::from_utf8(content)
				.ok()
				.and_then(|text| serde_json::from_str(text).ok())
			{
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
							format!("seq {seq} is not a user message; rewind targets a user message"),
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
		// The kept prefix was parsed straight off the journal lines, so
		// attachment payloads still carry `blob:<sha256>` markers. The
		// engine folds this prefix into live history (image data URIs,
		// decode checks), so resolve exactly like the open path does —
		// an unresolved marker would reach the provider as invalid
		// image data.
		self.blobs.resolve_events(&mut prefix);
		Ok(RewoundJournal { events: prefix, text, prompt_id })
	}
}

/// Suffix stamped on any string cut by the persistence truncate guard.
const TRUNCATED_MARKER: &str = "...[truncated for persistence]";
/// Per-string hard cap (bytes) applied first by the truncate guard,
/// mirroring OMP `truncateForPersistence` (500k chars per string field).
const PER_STRING_CAP_BYTES: usize = 500_000;
/// Iteratively bounds a serialized event value to `max_bytes` and
/// reports whether it now fits. First caps every over-long string at
/// [`PER_STRING_CAP_BYTES`], then halves the longest remaining string
/// value (values only; schema keys are short and fixed). If that
/// bounded loop degenerates — many strings, or the overflow lives in
/// numbers/containers rather than strings — a deterministic final
/// phase shrinks every long string per pass and replaces the largest
/// remaining container subtree under a `details`/`arguments`
/// arbitrary-`Value` slot with the marker until the bound holds
/// or nothing shrinkable remains. Short (schema-skeleton) strings are
/// never touched by the final phase, so a fitted line still parses
/// back as its event kind. The returned event in memory is never
/// mutated — only the journal line; `false` means the caller must
/// reject the append instead of writing an over-bound line.
fn truncate_value_to_fit(value: &mut serde_json::Value, max_bytes: usize) -> bool {
	cap_long_strings(value, PER_STRING_CAP_BYTES);
	for _ in 0..64 {
		if serialized_len(value) <= max_bytes {
			return true;
		}
		if !halve_longest_string(value) {
			break;
		}
	}
	force_fit(value, max_bytes)
}

fn serialized_len(value: &serde_json::Value) -> usize {
	serde_json::to_string(value).map_or(usize::MAX, |line| line.len())
}

/// Deterministic convergence phase (see [`truncate_value_to_fit`]):
/// every pass either halves all strings over 128 bytes or replaces the
/// largest `Value`-slot container subtree with [`TRUNCATED_MARKER`]
/// (removing that container from candidacy), so each pass strictly
/// shrinks or structurally reduces the line and the loop terminates —
/// with the bound met, or with `false` when nothing shrinkable is
/// left (the caller then rejects the append; an over-bound line is
/// never written).
fn force_fit(value: &mut serde_json::Value, max_bytes: usize) -> bool {
	for _ in 0..256 {
		if serialized_len(value) <= max_bytes {
			return true;
		}
		if shrink_long_strings_once(value) {
			continue;
		}
		if replace_largest_container(value) {
			continue;
		}
		return false;
	}
	serialized_len(value) <= max_bytes
}

/// Halves every string over 128 bytes (the truncate guard's lossy
/// payload strings); shorter strings — schema skeleton like the
/// event `type`, ids — stay untouched so the fitted line still
/// deserializes as the intended event. Returns whether anything shrank.
fn shrink_long_strings_once(value: &mut serde_json::Value) -> bool {
	fn visit(value: &mut serde_json::Value, changed: &mut bool) {
		match value {
			serde_json::Value::String(text) => {
				if text.len() > 128 {
					let half = text.len() / 2;
					truncate_string(text, half);
					*changed = true;
				}
			},
			serde_json::Value::Array(items) => {
				for item in items {
					visit(item, changed);
				}
			},
			serde_json::Value::Object(map) => {
				for (_, child) in map.iter_mut() {
					visit(child, changed);
				}
			},
			_ => {},
		}
	}
	let mut changed = false;
	visit(value, &mut changed);
	changed
}

/// Replaces the largest container subtree beneath an
/// arbitrary-`Value` slot with the marker string. Eligible slots are
/// exactly the `details` and `arguments` keys (`ToolResultData` /
/// `ApiError.details` and `ToolCall.arguments`, all
/// `serde_json::Value` in the schema) and every subtree under them;
/// typed containers — the root, `data`, `tool_calls`, `attachments`,
/// `usage`, `error` itself — are never candidates, so replacing a
/// candidate can never turn a typed field into a string and make the
/// line reopen as an unparsable event. Candidates are ranked by a
/// single-pass lower-bound size estimate (raw string lengths plus
/// punctuation; JSON escaping only makes the true size larger)
/// instead of re-serializing every container per pass, and only a
/// candidate estimated larger than the marker is replaced.
fn replace_largest_container(value: &mut serde_json::Value) -> bool {
	#[derive(Clone)]
	enum Seg {
		Key(String),
		Idx(usize),
	}
	fn digit_count(mut value: u64) -> usize {
		let mut len = 1;
		while value >= 10 {
			value /= 10;
			len += 1;
		}
		len
	}
	fn number_len(number: &serde_json::Number) -> usize {
		if let Some(unsigned) = number.as_u64() {
			digit_count(unsigned)
		} else if let Some(signed) = number.as_i64() {
			digit_count(signed.unsigned_abs()) + usize::from(signed < 0)
		} else {
			// Floats are rare in journal payloads; exact length here
			// keeps the estimate a lower bound everywhere else.
			number.to_string().len()
		}
	}
	fn visit(
		value: &serde_json::Value,
		path: &mut Vec<Seg>,
		in_value_slot: bool,
		best: &mut Option<(Vec<Seg>, usize)>,
	) -> usize {
		match value {
			serde_json::Value::Null => 4,
			serde_json::Value::Bool(flag) => {
				if *flag {
					4
				} else {
					5
				}
			},
			serde_json::Value::Number(number) => number_len(number),
			serde_json::Value::String(text) => text.len().saturating_add(2),
			serde_json::Value::Array(items) => {
				let mut est = 2usize;
				for (index, item) in items.iter().enumerate() {
					path.push(Seg::Idx(index));
					let child_est = visit(item, path, in_value_slot, best);
					if in_value_slot
						&& (item.is_array() || item.is_object())
						&& best
							.as_ref()
							.map_or(true, |(_, best_est)| child_est > *best_est)
					{
						*best = Some((path.clone(), child_est));
					}
					est = est.saturating_add(child_est);
					path.pop();
				}
				if items.len() > 1 {
					est = est.saturating_add(items.len() - 1);
				}
				est
			},
			serde_json::Value::Object(map) => {
				let mut est = 2usize;
				for (key, child) in map {
					let child_in_value_slot = in_value_slot || key == "details" || key == "arguments";
					path.push(Seg::Key(key.clone()));
					let child_est = visit(child, path, child_in_value_slot, best);
					if child_in_value_slot
						&& (child.is_array() || child.is_object())
						&& best
							.as_ref()
							.map_or(true, |(_, best_est)| child_est > *best_est)
					{
						*best = Some((path.clone(), child_est));
					}
					// Key quotes + colon, plus the child estimate.
					est = est.saturating_add(key.len() + 3).saturating_add(child_est);
					path.pop();
				}
				if map.len() > 1 {
					est = est.saturating_add(map.len() - 1);
				}
				est
			},
		}
	}
	fn at_path_mut<'v>(
		value: &'v mut serde_json::Value,
		path: &[Seg],
	) -> Option<&'v mut serde_json::Value> {
		let mut current = value;
		for seg in path {
			current = match (current, seg) {
				(serde_json::Value::Object(map), Seg::Key(key)) => map.get_mut(key.as_str())?,
				(serde_json::Value::Array(items), Seg::Idx(index)) => items.get_mut(*index)?,
				_ => return None,
			};
		}
		Some(current)
	}
	let mut best: Option<(Vec<Seg>, usize)> = None;
	visit(value, &mut Vec::new(), false, &mut best);
	let Some((path, est)) = best else {
		return false;
	};
	// The marker (plus its JSON quotes) must actually shrink the line.
	// The estimate is a lower bound on the true serialized length, so
	// exceeding the marker here guarantees a strict shrink.
	if est <= TRUNCATED_MARKER.len() + 2 {
		return false;
	}
	let Some(slot) = at_path_mut(value, &path) else {
		return false;
	};
	*slot = serde_json::Value::String(TRUNCATED_MARKER.to_string());
	true
}

fn cap_long_strings(value: &mut serde_json::Value, cap: usize) {
	match value {
		serde_json::Value::String(text) => truncate_string(text, cap),
		serde_json::Value::Array(items) => {
			for item in items {
				cap_long_strings(item, cap);
			}
		},
		serde_json::Value::Object(map) => {
			for (_, child) in map.iter_mut() {
				cap_long_strings(child, cap);
			}
		},
		_ => {},
	}
}

fn halve_longest_string(value: &mut serde_json::Value) -> bool {
	fn longest_mut(value: &mut serde_json::Value) -> Option<&mut String> {
		match value {
			serde_json::Value::String(text) => Some(text),
			serde_json::Value::Array(items) => items
				.iter_mut()
				.filter_map(longest_mut)
				.max_by_key(|text| text.len()),
			serde_json::Value::Object(map) => map
				.values_mut()
				.filter_map(longest_mut)
				.max_by_key(|text| text.len()),
			_ => None,
		}
	}
	let Some(text) = longest_mut(value) else {
		return false;
	};
	if text.len() <= 64 {
		// No string worth cutting remains; the force phase takes over
		// (clearing short strings here could erase schema skeleton).
		return false;
	}
	let half = text.len() / 2;
	truncate_string(text, half);
	true
}

fn truncate_string(text: &mut String, max_bytes: usize) {
	if text.len() <= max_bytes {
		return;
	}
	let mut end = max_bytes;
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	text.truncate(end);
	text.push_str(TRUNCATED_MARKER);
}
/// Writer handed out for corrupt journals: holds the session lock so no
/// concurrent writer can open it, rejects every append.
pub(crate) struct ReadOnlyWriter {
	pub(crate) _lock: File,
}

#[async_trait]
impl SessionWriter for ReadOnlyWriter {
	async fn append(&mut self, _kind: EventKind) -> Result<JournalEvent> {
		Err(ApiError::new(ErrorCode::Corrupt, "session journal is corrupt; session is read-only"))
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
pub(crate) struct ParsedJournal {
	pub(crate) header: SessionHeader,
	pub(crate) events: Vec<JournalEvent>,
	pub(crate) recover_len: Option<u64>,
	pub(crate) corrupt: bool,
}

// Heal-scan line bound: covers the worst validation-legal event line
// (4 attachments ≈ 11.2 MiB base64 + text/prompt_id/model JSON-escaped
// bounded by max_text_bytes); larger configured text bounds could still
// exceed it — then only meta heals incompletely, the journal stays
// authoritative.
pub(crate) const MAX_EVENT_LINE_BYTES: usize = 32 * 1024 * 1024;
/// Lenient first-line parse for corrupt journals: extracts header fields
/// without validation. Bounded by MAX_HEADER_BYTES; an oversized/unterminated
/// first line yields nothing.
pub(crate) fn salvage_header_value(path: &Path) -> Option<serde_json::Value> {
	let file = File::open(path).ok()?;
	let mut reader = BufReader::with_capacity(8 * 1024, file);
	let line = read_line_capped(&mut reader, MAX_HEADER_BYTES as usize)??;
	serde_json::from_slice(&line).ok()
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
		forked_from_seq: value
			.get("forked_from_seq")
			.and_then(serde_json::Value::as_u64),
	})
}
/// Salvaged header plus its body parse: `body_valid_len` is the byte
/// length of the valid contiguous body prefix (raw bytes preserved by
/// the heal rewrite); `contiguous_valid` is false when the body itself
/// is corrupt-middle / seq-gapped (prefix events still returned).
pub(crate) struct SalvagedJournal {
	pub(crate) header: SessionHeader,
	pub(crate) events: Vec<JournalEvent>,
	pub(crate) body_start: u64,
	pub(crate) body_valid_len: u64,
	pub(crate) contiguous_valid: bool,
}

pub(crate) fn salvage_journal(path: &Path, session_id: &str) -> Option<SalvagedJournal> {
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
pub(crate) fn heal_header_file(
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
	let tmp_path = path.with_extension(format!("{}.tmp", unique_id("heal")));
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
pub(crate) fn read_journal(path: &Path, session_id: &str) -> Result<ParsedJournal> {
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
		let Some(line) = read_line_into(reader, cap, &mut buf) else {
			break;
		};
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
			return Err(ApiError::new(ErrorCode::Corrupt, "session journal header is too large"));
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
	let header_line = std::str::from_utf8(content)
		.map_err(|_| ApiError::new(ErrorCode::Corrupt, "session journal is not UTF-8"))?;
	let header: SessionHeader = serde_json::from_str(header_line).map_err(serialize_error)?;
	header.validate(session_id)?;
	let body = parse_body(reader, header_len, MAX_EVENT_LINE_BYTES);
	Ok(ParsedJournal {
		header,
		events: body.events,
		recover_len: body.recover_len,
		corrupt: body.corrupt,
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn truncate_value_to_fit_bounds_line_and_stamps_marker() {
		let mut value = serde_json::json!({
			"text": "x".repeat(700_000),
			"details": {"output": "y".repeat(700_000), "note": "keep me"},
			"seq": 3,
		});
		truncate_value_to_fit(&mut value, 10_000);
		let line = serde_json::to_string(&value).expect("value json");
		assert!(line.len() <= 10_000, "bounded line: {} bytes", line.len());
		assert!(line.contains(TRUNCATED_MARKER), "marker stamped: {line}");
		assert!(line.contains("keep me"), "small strings untouched: {line}");
		assert_eq!(value["seq"], 3, "non-string fields untouched");
	}

	#[test]
	fn truncate_value_to_fit_leaves_fitting_value_unchanged() {
		let mut value = serde_json::json!({"text": "hello", "seq": 1});
		let before = serde_json::to_string(&value).expect("before");
		truncate_value_to_fit(&mut value, MAX_EVENT_LINE_BYTES);
		assert_eq!(serde_json::to_string(&value).expect("after"), before);
	}

	#[test]
	fn truncate_string_respects_char_boundaries() {
		let mut text = "héllo wörld".repeat(100);
		truncate_string(&mut text, 10);
		assert!(text.is_char_boundary(text.len() - TRUNCATED_MARKER.len()));
		assert!(text.ends_with(TRUNCATED_MARKER));
		assert!(std::str::from_utf8(text.as_bytes()).is_ok());
	}

	#[test]
	fn reader_accepts_exact_cap_line_and_rejects_one_over() {
		// The reader cap counts content + `\n`: content of cap-1 fits
		// exactly, content of cap is TooLong. The writer bounds content
		// to MAX_EVENT_LINE_BYTES - 1 to match.
		let cap = 16usize;
		let mut out = Vec::new();
		let mut exact = std::io::Cursor::new(vec![b'x'; cap - 1]);
		exact.get_mut().push(b'\n');
		let line = read_line_into(&mut exact, cap, &mut out).expect("line");
		assert!(line.terminated() && !line.too_long(), "cap-1 content + newline accepted");
		assert_eq!(out.len(), cap);
		let mut over = std::io::Cursor::new(vec![b'x'; cap]);
		over.get_mut().push(b'\n');
		let line = read_line_into(&mut over, cap, &mut out).expect("line");
		assert!(line.too_long(), "cap content + newline exceeds the reader cap");
	}

	#[test]
	fn truncate_value_to_fit_bounds_non_string_heavy_overflow() {
		// Overflow carried by numbers (no long strings to halve): the
		// deterministic phase must still converge by replacing the
		// oversized container, keeping short schema strings intact.
		let numbers: Vec<serde_json::Value> = (0..200_000).map(|n| serde_json::json!(n)).collect();
		let mut value = serde_json::json!({
			"type": "tool.result",
			"seq": 7,
			"details": {"readings": numbers},
		});
		assert!(serde_json::to_string(&value).expect("before").len() > 10_000);
		assert!(truncate_value_to_fit(&mut value, 10_000), "overflow converged");
		let line = serde_json::to_string(&value).expect("value json");
		assert!(line.len() <= 10_000, "bounded line: {} bytes", line.len());
		assert_eq!(value["type"], "tool.result", "schema skeleton strings kept");
		assert_eq!(value["seq"], 7);
		assert!(line.contains(TRUNCATED_MARKER), "oversized subtree replaced: {line}");
	}

	#[test]
	fn truncate_replaces_details_not_typed_data() {
		use aragent_engine::ToolResultData;
		// Real serialized shape: overflow under `data.details` (a
		// `Value` slot). The `data` object itself is the largest typed
		// container on the line; replacing it (the old behavior) would
		// make the line reopen as unparsable. Only the `details`
		// subtree may be replaced, leaving `data` intact.
		let numbers: Vec<serde_json::Value> = (0..200_000).map(|n| serde_json::json!(n)).collect();
		let mut value = serde_json::json!({
			"type": "tool.result",
			"seq": 7,
			"turn_id": "t-1",
			"data": {"call_id": "call-1", "ok": true, "details": {"readings": numbers}},
		});
		assert!(serde_json::to_string(&value).expect("before").len() > 10_000);
		assert!(truncate_value_to_fit(&mut value, 10_000), "overflow converged");
		let line = serde_json::to_string(&value).expect("value json");
		assert!(line.len() <= 10_000, "bounded line: {} bytes", line.len());
		assert!(value["data"].is_object(), "typed data container intact: {line}");
		assert_eq!(
			value["data"]["details"],
			serde_json::json!(TRUNCATED_MARKER),
			"Value slot replaced by marker: {line}"
		);
		let data: ToolResultData =
			serde_json::from_value(value["data"].clone()).expect("data reopens as ToolResultData");
		assert_eq!(data.call_id, "call-1");
		assert_eq!(data.details, Some(serde_json::json!(TRUNCATED_MARKER)));
	}

	#[test]
	fn truncate_reports_false_when_overflow_lives_only_in_typed_containers() {
		// Many typed `tool_calls` entries, each with an empty
		// `arguments` (the only `Value` slot present, far below
		// marker size) and short schema strings: nothing may be
		// replaced, so the bound is reported unmet (`false`) and the
		// value is left structurally intact for the caller to reject.
		let tool_calls: Vec<serde_json::Value> = (0..5_000)
			.map(|_| serde_json::json!({"id": "c1", "name": "probe", "arguments": {}}))
			.collect();
		let mut value = serde_json::json!({
			"type": "assistant.message",
			"seq": 9,
			"turn_id": "t-1",
			"data": {"text": "hi", "tool_calls": tool_calls},
		});
		assert!(serde_json::to_string(&value).expect("before").len() > 10_000);
		assert!(
			!truncate_value_to_fit(&mut value, 10_000),
			"typed-container overflow must report false"
		);
		assert_eq!(
			value["data"]["tool_calls"]
				.as_array()
				.expect("tool_calls array")
				.len(),
			5_000,
			"typed tool_calls container untouched"
		);
		assert_eq!(value["data"]["text"], "hi");
		assert!(
			!serde_json::to_string(&value)
				.expect("after")
				.contains(TRUNCATED_MARKER),
			"no marker stamped into typed containers"
		);
	}

	#[test]
	fn truncate_value_to_fit_reports_hopeless_bound() {
		// A bound smaller than the schema skeleton itself cannot be
		// met without destroying the event shape: report `false` so
		// the caller rejects instead of writing an over-bound line.
		let mut value = serde_json::json!({"type": "user.message", "seq": 1});
		assert!(!truncate_value_to_fit(&mut value, 4));
	}

	#[test]
	fn append_syncs_only_on_critical_kinds() {
		use aragent_engine::{
			AssistantMessageData, ToolResultData, TurnFinishedData, TurnStatus, UserMessageData,
		};
		let non_critical = [
			EventKind::UserMessage {
				turn_id: "t-1".to_string(),
				data: UserMessageData {
					text: "hi".to_string(),
					prompt_id: None,
					attachments: Vec::new(),
				},
			},
			EventKind::AssistantMessage {
				turn_id: "t-1".to_string(),
				data: AssistantMessageData {
					text: "hello".to_string(),
					tool_calls: Vec::new(),
					reasoning: String::new(),
					usage: None,
					model: None,
					synthetic: false,
				},
			},
			EventKind::ToolResult {
				turn_id: "t-1".to_string(),
				data: ToolResultData {
					call_id: "c-1".to_string(),
					name: None,
					ok: true,
					content: None,
					error: None,
					truncated: false,
					edit_context_before: None,
					edit_context_after: None,
					details: None,
					duration_ms: None,
				},
			},
			EventKind::SessionRenamed { title: "t".to_string() },
		];
		for kind in &non_critical {
			assert!(!append_requires_sync(kind), "non-critical kind must not sync: {kind:?}");
		}
		assert!(append_requires_sync(&EventKind::TurnFinished {
			turn_id: "t-1".to_string(),
			data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
		}));
		assert!(append_requires_sync(&EventKind::ContextCompacted {
			summary: "s".to_string(),
			compacted_until_seq: 1,
			tokens_before: 0,
			tokens_after: 0,
			model: None,
			usage: None,
		}));
	}

	#[tokio::test]
	async fn non_critical_append_visible_on_reopen_without_flush() {
		use super::super::JsonlSessionStore;
		use aragent_engine::{SessionLog, UserMessageData};
		let dir = std::env::temp_dir().join(format!("aragent-journal-sync-{}", unique_id("test")));
		fs::create_dir_all(&dir).expect("temp dir");
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		store.create("s-sync", "default").await.expect("create");
		let mut opened = store.open_writer("s-sync").await.expect("open");
		// Non-critical append: returns after the synchronous page-cache
		// write with no fsync and no flush; dropping the writer (as a
		// software crash / close would) must still leave the event
		// readable on reopen.
		opened
			.writer
			.append(EventKind::UserMessage {
				turn_id: "t-1".to_string(),
				data: UserMessageData {
					text: "durable-enough".to_string(),
					prompt_id: None,
					attachments: Vec::new(),
				},
			})
			.await
			.expect("append");
		drop(opened);
		let reopened = store.open_writer("s-sync").await.expect("reopen");
		assert_eq!(reopened.events.len(), 1, "page-cache append survives reopen without flush");
		assert_eq!(reopened.events[0].seq, 1);
		drop(reopened);
		let _ = fs::remove_dir_all(&dir);
	}
}
