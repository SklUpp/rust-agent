//! Streaming cross-session journal search / export over the JSONL files
//! owned by [`JsonlSessionStore`]: bounded line-capped scans, recent
//! sessions first, cancellation checked between files and periodically
//! within a file. Runs on `spawn_blocking` (sync file IO).

use std::{
	collections::{HashMap, HashSet},
	fs::{self, File},
	io::BufReader,
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
	time::Duration,
};

use aragent_engine::{
	CancelSignal, EmbedKind, EmbeddingPort, SessionExportFormat, SessionHit, SessionSearchPort,
	floor_char_boundary,
};
use async_trait::async_trait;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use super::{
	JsonlSessionStore, MAX_HEADER_BYTES,
	journal::{MAX_EVENT_LINE_BYTES, read_line_capped, read_line_into},
	validate_session_id,
};
use crate::memory_store::{
	EMBED_INPUT_CHARS, MAX_EMBEDDING_BLOB_BYTES, MAX_EMBEDDING_ROWS, cosine_similarity,
	decode_embedding, embed_query, embed_with_timeout, embedding_norm_usable, fts_query,
	normalize_embedding, query_tokens, rrf_merge, semantic_score_floor,
};

/// Search/export scan bounds (lines longer than the cap are skipped).
const SEARCH_LINE_CAP_BYTES: usize = 8 * 1024 * 1024;
const MAX_SESSIONS_SCANNED: usize = 512;
const MAX_LINES_SCANNED: usize = 500_000;
/// Extracted event text is searched only within this prefix.
const MAX_TEXT_SCAN_BYTES: usize = 1024 * 1024;
const SNIPPET_CONTEXT_CHARS: usize = 60;
/// Export stops emitting after this many bytes (partial output kept).
const MAX_EXPORT_BYTES: usize = 16 * 1024 * 1024;
const MARKDOWN_TOOL_CHARS: usize = 8192;

/// Database filename for the hybrid session-search index, stored beside
/// the journals in the sessions dir (separate file: the memory DB and
/// the journal layout stay untouched).
pub(crate) const SESSION_SEARCH_DB_FILE: &str = "session_search.db";
/// Bounded lazy backfill: at most this many not-yet-embedded events are
/// embedded per search (mirrors the memory recall batching).
pub(crate) const SESSION_EMBED_BACKFILL_LIMIT: usize = 16;
/// Wall-clock budget for one backfill embed call; on expiry the search
/// keeps the results computed so far.
const SESSION_EMBED_BACKFILL_BUDGET: Duration = Duration::from_secs(3);
/// Candidate pool cap for one hybrid search stage (lexical fetch and the
/// fused output before the caller's `limit`).
const MAX_INDEX_CANDIDATES: usize = 512;
/// Leading-excerpt length (chars) for semantic-only hits that carry no
/// substring anchor for the query.
const SEMANTIC_SNIPPET_CHARS: usize = 180;
/// Lexical candidate over-fetch multiplier: RRF fusion needs a pool
/// larger than the final `limit`.
const LEXICAL_FETCH_MULTIPLIER: usize = 4;

const SESSION_INDEX_DDL: &str = "
	CREATE TABLE IF NOT EXISTS session_events (
		session_id TEXT NOT NULL,
		seq INTEGER NOT NULL,
		ts INTEGER NOT NULL DEFAULT 0,
		kind TEXT NOT NULL,
		text TEXT NOT NULL,
		content_hash TEXT NOT NULL,
		PRIMARY KEY (session_id, seq)
	);
	CREATE VIRTUAL TABLE IF NOT EXISTS session_events_fts USING fts5(
		text,
		content = 'session_events',
		content_rowid = 'rowid',
		tokenize = 'unicode61'
	);
	CREATE TRIGGER IF NOT EXISTS session_events_fts_ai AFTER INSERT ON session_events BEGIN
		INSERT INTO session_events_fts (rowid, text) VALUES (new.rowid, new.text);
	END;
	CREATE TRIGGER IF NOT EXISTS session_events_fts_ad AFTER DELETE ON session_events BEGIN
		INSERT INTO session_events_fts (session_events_fts, rowid, text)
		VALUES ('delete', old.rowid, old.text);
	END;
	CREATE TRIGGER IF NOT EXISTS session_events_fts_au AFTER UPDATE OF text ON session_events BEGIN
		INSERT INTO session_events_fts (session_events_fts, rowid, text)
		VALUES ('delete', old.rowid, old.text);
		INSERT INTO session_events_fts (rowid, text) VALUES (new.rowid, new.text);
	END;
	CREATE TABLE IF NOT EXISTS session_event_embeddings (
		session_id TEXT NOT NULL,
		seq INTEGER NOT NULL,
		model TEXT NOT NULL,
		dim INTEGER NOT NULL CHECK (dim > 0),
		embedding BLOB NOT NULL,
		PRIMARY KEY (session_id, seq, model),
		FOREIGN KEY (session_id, seq) REFERENCES session_events (session_id, seq)
			ON DELETE CASCADE
	);
	CREATE INDEX IF NOT EXISTS session_event_embeddings_model
		ON session_event_embeddings (model);
	CREATE TABLE IF NOT EXISTS session_index_files (
		session_id TEXT PRIMARY KEY,
		indexed_lines INTEGER NOT NULL,
		indexed_bytes INTEGER NOT NULL,
		mtime_ms INTEGER NOT NULL
	);
";

/// One indexed journal event (the `session_events` row shape).
#[derive(Debug, Clone, PartialEq)]
struct IndexedEvent {
	session_id: String,
	seq:        u64,
	ts:         u64,
	kind:       String,
	text:       String,
}

impl IndexedEvent {
	/// RRF identity: session ids exclude `:` ([`validate_session_id`]), so
	/// the composite key is unambiguous.
	fn key(&self) -> String {
		event_key(&self.session_id, self.seq)
	}
}

fn event_key(session_id: &str, seq: u64) -> String {
	format!("{session_id}:{seq}")
}

/// Deterministic content fingerprint (FNV-1a 64) for upsert change
/// detection; the std hasher is keyed per process and cannot persist.
fn content_hash(kind: &str, text: &str, ts: u64) -> String {
	let mut hash = 0xcbf2_9ce4_8422_2325u64;
	let mut mix = |bytes: &[u8]| {
		for &byte in bytes {
			hash ^= u64::from(byte);
			hash = hash.wrapping_mul(0x100_0000_01b3);
		}
	};
	mix(kind.as_bytes());
	mix(&[0xff]);
	mix(text.as_bytes());
	mix(&ts.to_le_bytes());
	format!("{hash:016x}")
}

fn index_db_path(dir: &Path) -> PathBuf {
	dir.join(SESSION_SEARCH_DB_FILE)
}

fn open_index_db(dir: &Path) -> rusqlite::Result<Connection> {
	let connection = Connection::open(index_db_path(dir))?;
	connection.busy_timeout(Duration::from_secs(5))?;
	connection.pragma_update(None, "foreign_keys", "ON")?;
	connection.execute_batch(SESSION_INDEX_DDL)?;
	Ok(connection)
}

fn delete_session_index_rows(connection: &Connection, session_id: &str) -> rusqlite::Result<()> {
	connection
		.execute("DELETE FROM session_event_embeddings WHERE session_id = ?1", params![session_id])?;
	// FTS entries follow via the `session_events_fts_ad` trigger.
	connection.execute("DELETE FROM session_events WHERE session_id = ?1", params![session_id])?;
	connection
		.execute("DELETE FROM session_index_files WHERE session_id = ?1", params![session_id])?;
	Ok(())
}

/// Best-effort index cleanup for one deleted session (called from the
/// journal delete path; failures reconcile on the next search's orphan
/// sweep). A missing index file means nothing was ever indexed.
pub(crate) fn cleanup_session_index(sessions_dir: &Path, session_id: &str) {
	if !index_db_path(sessions_dir).exists() {
		return;
	}
	if let Ok(connection) = open_index_db(sessions_dir) {
		let _ = delete_session_index_rows(&connection, session_id);
	}
}

/// Internal subagent journals (`s-sub-<uuid>`) never appear in the session
/// list/search; indexing them would leak child scratch work into parent
/// search hits and waste the scan budget.
fn is_subagent_session(session_id: &str) -> bool {
	session_id.starts_with("s-sub-")
}

fn all_session_ids(dir: &Path) -> HashSet<String> {
	let mut ids = HashSet::new();
	if let Ok(entries) = fs::read_dir(dir) {
		for entry in entries.flatten() {
			if let Some(name) = entry.file_name().to_str()
				&& let Some(session_id) = name.strip_suffix(".jsonl")
				&& validate_session_id(session_id).is_ok()
				&& !is_subagent_session(session_id)
			{
				ids.insert(session_id.to_string());
			}
		}
	}
	ids
}

/// Drops index rows for sessions whose journal file no longer exists
/// (external deletion bypassing `delete_sync`, e.g. a manual sweep).
fn cleanup_orphan_sessions(connection: &Connection, dir: &Path) -> rusqlite::Result<()> {
	let live = all_session_ids(dir);
	let mut statement = connection.prepare("SELECT DISTINCT session_id FROM session_events")?;
	let indexed: Vec<String> = statement
		.query_map([], |row| row.get::<_, String>(0))?
		.collect::<Result<_, _>>()?;
	drop(statement);
	for session_id in indexed {
		if !live.contains(&session_id) {
			delete_session_index_rows(connection, &session_id)?;
		}
	}
	Ok(())
}

fn load_index_meta(
	connection: &Connection,
	session_id: &str,
) -> rusqlite::Result<Option<(i64, i64, i64)>> {
	connection
		.query_row(
			"SELECT indexed_lines, indexed_bytes, mtime_ms FROM session_index_files WHERE session_id \
			 = ?1",
			params![session_id],
			|row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?)),
		)
		.optional()
}

fn max_indexed_seq(connection: &Connection, session_id: &str) -> rusqlite::Result<Option<u64>> {
	let best: Option<i64> = connection.query_row(
		"SELECT MAX(seq) FROM session_events WHERE session_id = ?1",
		params![session_id],
		|row| row.get(0),
	)?;
	Ok(best.filter(|value| *value > 0).map(|value| value as u64))
}

/// Incrementally indexes one journal into `session_events` (plus the FTS5
/// external-content virtual table via triggers). Resume state lives in
/// `session_index_files`: appends continue after the indexed line count;
/// a shrunk file (rewind / torn-tail recovery) or a rewritten prefix
/// (an event at or below the highest indexed seq on resume) rebuilds
/// the session from scratch. Total work stays bounded by
/// `lines_budget` across the whole backfill pass.
fn index_session_file(
	connection: &Connection,
	path: &Path,
	session_id: &str,
	mtime_ms: u64,
	cancel: &CancelSignal,
	lines_budget: &mut usize,
) -> rusqlite::Result<()> {
	let file_size = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
	let meta = load_index_meta(connection, session_id)?;
	let mut resume_lines = meta.map_or(0, |(lines, ..)| lines.max(0) as u64);
	let mut resume_bytes = meta.map_or(0, |(_, bytes, _)| bytes.max(0) as u64);
	// Fast skip for an unchanged journal: same complete size and mtime as
	// the indexed state means there is nothing new to scan (avoids both
	// the line-skip pass and spending the global lines budget).
	if resume_lines > 0
		&& file_size == resume_bytes
		&& meta.is_some_and(|(_, _, stored_mtime)| stored_mtime.max(0) as u64 == mtime_ms)
	{
		return Ok(());
	}
	if resume_lines > 0 && file_size < resume_bytes {
		delete_session_index_rows(connection, session_id)?;
		resume_lines = 0;
		resume_bytes = 0;
	}
	let snapshot_max_seq = if resume_lines > 0 {
		max_indexed_seq(connection, session_id)?
	} else {
		// Fresh scan: clear prior rows first so a truncated tail cannot
		// survive as ghost hits (embeddings rebuild via backfill).
		delete_session_index_rows(connection, session_id)?;
		None
	};
	// `seen` counts every line read this scan (skip progress, cancel
	// checks); `lines_read`/`bytes_read` count only lines past the
	// resumed prefix. Stored meta is the absolute resume offset plus
	// the processed counters. Byte accounting uses the actual bytes
	// consumed per line (including the discarded tail of an over-cap
	// line), so offsets past the 8 MiB line cap stay exact and the
	// shrink guard/fast-skip compare against the real file size.
	let mut seen = 0u64;
	let mut lines_read = 0u64;
	let mut bytes_read = 0u64;
	let mut to_skip = resume_lines;
	let mut restarted = false;
	let mut line_buf: Vec<u8> = Vec::new();
	'attempts: loop {
		let Ok(file) = File::open(path) else {
			return Ok(());
		};
		let mut reader = BufReader::with_capacity(8 * 1024, file);
		loop {
			if *lines_budget == 0 {
				break 'attempts;
			}
			if seen % 1024 == 0 && seen > 0 && cancelled(cancel) {
				break 'attempts;
			}
			let Some(line) = read_line_into(&mut reader, SEARCH_LINE_CAP_BYTES, &mut line_buf) else {
				break 'attempts;
			};
			*lines_budget = lines_budget.saturating_sub(1);
			seen += 1;
			if to_skip > 0 {
				to_skip -= 1;
				continue;
			}
			lines_read += 1;
			bytes_read += line.consumed();
			if line.too_long() {
				continue;
			}
			// First line of a fresh scan is the session header, never an event.
			if seen == 1 && resume_lines == 0 {
				continue;
			}
			let Ok(value) = serde_json::from_slice::<Value>(&line_buf) else {
				continue;
			};
			let Some((kind, text)) = extract_text(&value) else {
				continue;
			};
			let seq = value.get("seq").and_then(Value::as_u64).unwrap_or(0);
			if !restarted
				&& resume_lines > 0
				&& seq > 0
				&& snapshot_max_seq.is_some_and(|max| seq <= max)
			{
				delete_session_index_rows(connection, session_id)?;
				resume_lines = 0;
				resume_bytes = 0;
				seen = 0;
				lines_read = 0;
				bytes_read = 0;
				to_skip = 0;
				restarted = true;
				continue 'attempts;
			}
			let ts = value.get("ts").and_then(Value::as_u64).unwrap_or(0);
			let scan_len = floor_char_boundary(&text, MAX_TEXT_SCAN_BYTES.min(text.len()));
			let stored_text = &text[..scan_len];
			connection.execute(
				"INSERT INTO session_events (session_id, seq, ts, kind, text, content_hash) VALUES \
				 (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(session_id, seq) DO UPDATE SET ts = \
				 excluded.ts, kind = excluded.kind, text = excluded.text, content_hash = \
				 excluded.content_hash WHERE session_events.content_hash <> excluded.content_hash",
				params![
					session_id,
					seq as i64,
					ts as i64,
					kind,
					stored_text,
					content_hash(&kind, stored_text, ts)
				],
			)?;
		}
	}
	connection.execute(
		"INSERT INTO session_index_files (session_id, indexed_lines, indexed_bytes, mtime_ms) \
		 VALUES (?1, ?2, ?3, ?4) ON CONFLICT(session_id) DO UPDATE SET indexed_lines = \
		 excluded.indexed_lines, indexed_bytes = excluded.indexed_bytes, mtime_ms = \
		 excluded.mtime_ms",
		params![
			session_id,
			(resume_lines + lines_read) as i64,
			(resume_bytes + bytes_read) as i64,
			mtime_ms as i64
		],
	)?;
	Ok(())
}

/// Bounded incremental indexing pass over every journal (recent sessions
/// first, [`MAX_LINES_SCANNED`] total line budget, cancellation checked
/// periodically). Unchanged append-only tails cost only a metadata and
/// line-skip pass.
fn backfill_index(
	connection: &Connection,
	dir: &Path,
	cancel: &CancelSignal,
) -> rusqlite::Result<()> {
	cleanup_orphan_sessions(connection, dir)?;
	let mut lines_budget = MAX_LINES_SCANNED;
	for (path, session_id, mtime_ms) in session_files(dir) {
		if lines_budget == 0 || cancelled(cancel) {
			break;
		}
		index_session_file(connection, &path, &session_id, mtime_ms, cancel, &mut lines_budget)?;
	}
	Ok(())
}

/// FTS5 lexical candidates in BM25 order (ties: newest first, then
/// session id and seq for a stable deterministic order).
fn lexical_candidates(
	connection: &Connection,
	tokens: &[String],
	limit: usize,
) -> rusqlite::Result<Vec<IndexedEvent>> {
	if tokens.is_empty() || limit == 0 {
		return Ok(Vec::new());
	}
	let sql = format!(
		"WITH hits AS ( SELECT rowid, bm25(session_events_fts) AS rank FROM session_events_fts \
		 WHERE session_events_fts MATCH ?1 ) SELECT e.session_id, e.seq, e.ts, e.kind, e.text FROM \
		 session_events e JOIN hits ON hits.rowid = e.rowid ORDER BY hits.rank ASC, e.ts DESC, \
		 e.session_id ASC, e.seq ASC LIMIT {limit}"
	);
	let mut statement = connection.prepare(&sql)?;
	let rows = statement.query_map(params![fts_query(tokens)], |row| {
		Ok(IndexedEvent {
			session_id: row.get(0)?,
			seq:        row.get::<_, i64>(1)?.max(0) as u64,
			ts:         row.get::<_, i64>(2)?.max(0) as u64,
			kind:       row.get(3)?,
			text:       row.get(4)?,
		})
	})?;
	let mut out = Vec::new();
	for row in rows {
		out.push(row?);
	}
	Ok(out)
}

fn cancelled(cancel: &CancelSignal) -> bool {
	*cancel.borrow()
}

fn session_files(dir: &std::path::Path) -> Vec<(PathBuf, String, u64)> {
	let Ok(entries) = fs::read_dir(dir) else {
		return Vec::new();
	};
	let mut files: Vec<(PathBuf, String, u64)> = Vec::new();
	for entry in entries.flatten() {
		let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
			continue;
		};
		let Some(session_id) = name.strip_suffix(".jsonl") else {
			continue;
		};
		if validate_session_id(session_id).is_err() || is_subagent_session(session_id) {
			continue;
		}
		let mtime = entry
			.metadata()
			.and_then(|meta| meta.modified())
			.ok()
			.and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
			.map(|dur| dur.as_millis() as u64)
			.unwrap_or(0);
		files.push((entry.path(), session_id.to_string(), mtime));
	}
	// Recent activity first, then session id for a stable order.
	files.sort_by(|left, right| right.2.cmp(&left.2).then_with(|| left.1.cmp(&right.1)));
	files.truncate(MAX_SESSIONS_SCANNED);
	files
}

/// Extracts `(kind wire name, searchable text)` from one journal event
/// line. Only message-like kinds carry searchable text.
fn extract_text(value: &Value) -> Option<(String, String)> {
	let kind = value.get("type")?.as_str()?.to_string();
	let data = value.get("data");
	let text = match kind.as_str() {
		"user.message" | "assistant.message" => data?.get("text")?.as_str()?.to_string(),
		"tool.result" => data?.get("content")?.as_str()?.to_string(),
		"session.compacted" => value.get("summary")?.as_str()?.to_string(),
		_ => return None,
	};
	Some((kind, text))
}

fn make_snippet(text: &str, query_lower: &str) -> Option<String> {
	let scan_len = floor_char_boundary(text, MAX_TEXT_SCAN_BYTES.min(text.len()));
	let scan = &text[..scan_len];
	// Per-character fold map: `folded[i]` is a lowercased char and
	// `origin[i]` the index of the source char it came from. Whole-
	// string lowercasing can expand one char into several (`İ` →
	// `i̇`), which shifts byte/char offsets between the folded and
	// original text; mapping through `origin` keeps the snippet
	// window exact and in bounds.
	let chars: Vec<char> = scan.chars().collect();
	let mut folded: Vec<char> = Vec::with_capacity(chars.len());
	let mut origin: Vec<usize> = Vec::with_capacity(chars.len());
	for (index, ch) in chars.iter().enumerate() {
		for lowered in ch.to_lowercase() {
			folded.push(lowered);
			origin.push(index);
		}
	}
	// Whole-string lowercasing folds word-final `Σ` to `ς`, while the
	// per-char text fold always yields `σ`; normalize so both sides
	// compare equal.
	let query_chars: Vec<char> = query_lower
		.chars()
		.map(|c| if c == 'ς' { 'σ' } else { c })
		.collect();
	if query_chars.is_empty() || query_chars.len() > folded.len() {
		return None;
	}
	let fold_start = folded
		.windows(query_chars.len())
		.position(|w| w == query_chars.as_slice())?;
	let char_pos = origin[fold_start];
	let query_end_pos = origin[fold_start + query_chars.len() - 1] + 1;
	let start = char_pos.saturating_sub(SNIPPET_CONTEXT_CHARS);
	let end = (query_end_pos + SNIPPET_CONTEXT_CHARS)
		.min(chars.len())
		.max(start);
	let mut snippet: String = chars[start..end]
		.iter()
		.collect::<String>()
		.split_whitespace()
		.collect::<Vec<_>>()
		.join(" ");
	if start > 0 {
		snippet.insert(0, '…');
	}
	if end < chars.len() {
		snippet.push('…');
	}
	Some(snippet)
}

fn search_sync(dir: PathBuf, query: String, limit: usize, cancel: CancelSignal) -> Vec<SessionHit> {
	let query_lower = query.to_lowercase();
	let mut hits = Vec::new();
	let mut lines_scanned: usize = 0;
	for (path, session_id, _mtime) in session_files(&dir) {
		if hits.len() >= limit || lines_scanned >= MAX_LINES_SCANNED || cancelled(&cancel) {
			break;
		}
		let Ok(file) = File::open(&path) else {
			continue;
		};
		let mut reader = BufReader::with_capacity(8 * 1024, file);
		// First line is the session header, never an event.
		let _ = read_line_capped(&mut reader, MAX_HEADER_BYTES as usize);
		loop {
			if hits.len() >= limit || lines_scanned >= MAX_LINES_SCANNED {
				break;
			}
			if lines_scanned % 1024 == 0 && cancelled(&cancel) {
				break;
			}
			let line = match read_line_capped(&mut reader, SEARCH_LINE_CAP_BYTES) {
				None => break,
				Some(None) => continue,
				Some(Some(bytes)) => bytes,
			};
			lines_scanned += 1;
			let Ok(value) = serde_json::from_slice::<Value>(&line) else {
				continue;
			};
			let Some((kind, text)) = extract_text(&value) else {
				continue;
			};
			if let Some(snippet) = make_snippet(&text, &query_lower) {
				hits.push(SessionHit {
					session_id: session_id.clone(),
					seq: value.get("seq").and_then(Value::as_u64).unwrap_or(0),
					ts: value.get("ts").and_then(Value::as_u64).unwrap_or(0),
					kind,
					snippet,
				});
			}
		}
	}
	hits
}

/// Decoded embedding rows for one model plus coverage flags, loaded
/// under the shared row/byte caps (over-cap corpora skip the semantic
/// stage entirely, mirroring memory recall). Event text is deliberately
/// NOT loaded here: up to [`MAX_EMBEDDING_ROWS`] texts of up to 1 MiB
/// each would materialize the whole corpus per search. Text is fetched
/// afterwards only for the merged keys that survive fusion
/// ([`fetch_events_by_key`]); loaded rows carry empty `text`.
struct SemanticLoad {
	rows:        Vec<IndexedEvent>,
	vectors:     HashMap<String, Vec<f32>>,
	has_any:     bool,
	has_missing: bool,
}

fn load_semantic_rows(connection: &Connection, model: &str) -> rusqlite::Result<SemanticLoad> {
	let (has_any, has_missing): (i64, i64) = connection.query_row(
		"SELECT EXISTS(SELECT 1 FROM session_event_embeddings WHERE model = ?1), EXISTS(SELECT 1 \
		 FROM session_events e WHERE NOT EXISTS (SELECT 1 FROM session_event_embeddings x WHERE \
		 x.session_id = e.session_id AND x.seq = e.seq AND x.model = ?1))",
		params![model],
		|row| Ok((row.get(0)?, row.get(1)?)),
	)?;
	let mut load = SemanticLoad {
		rows:        Vec::new(),
		vectors:     HashMap::new(),
		has_any:     has_any != 0,
		has_missing: has_missing != 0,
	};
	if has_any == 0 {
		return Ok(load);
	}
	let (count, total_bytes): (i64, i64) = connection.query_row(
		"SELECT COUNT(*), COALESCE(SUM(LENGTH(embedding)), 0) FROM session_event_embeddings WHERE \
		 model = ?1",
		params![model],
		|row| Ok((row.get(0)?, row.get(1)?)),
	)?;
	if usize::try_from(count).unwrap_or(usize::MAX) > MAX_EMBEDDING_ROWS
		|| usize::try_from(total_bytes).unwrap_or(usize::MAX) > MAX_EMBEDDING_BLOB_BYTES
	{
		return Ok(load);
	}
	let mut statement = connection.prepare(
		"SELECT e.session_id, e.seq, e.ts, e.kind, x.dim, x.embedding FROM session_event_embeddings \
		 x JOIN session_events e ON e.session_id = x.session_id AND e.seq = x.seq WHERE x.model = \
		 ?1 ORDER BY e.ts DESC, e.session_id ASC, e.seq ASC",
	)?;
	let rows = statement.query_map(params![model], |row| {
		Ok((
			row.get::<_, String>(0)?,
			row.get::<_, i64>(1)?,
			row.get::<_, i64>(2)?,
			row.get::<_, String>(3)?,
			row.get::<_, i64>(4)?,
			row.get::<_, Vec<u8>>(5)?,
		))
	})?;
	let mut loaded_bytes = 0usize;
	for row in rows {
		let (session_id, seq, ts, kind, dim, blob) = row?;
		let Some(vector) = decode_embedding(dim, &blob) else {
			continue;
		};
		loaded_bytes = loaded_bytes.saturating_add(blob.len());
		if load.rows.len() >= MAX_EMBEDDING_ROWS || loaded_bytes > MAX_EMBEDDING_BLOB_BYTES {
			load.rows.clear();
			load.vectors.clear();
			return Ok(load);
		}
		let event = IndexedEvent {
			session_id,
			seq: seq.max(0) as u64,
			ts: ts.max(0) as u64,
			kind,
			// Deferred: fetched by key only for fused survivors.
			text: String::new(),
		};
		load.vectors.insert(event.key(), vector);
		load.rows.push(event);
	}
	Ok(load)
}

/// Semantic candidate keys ranked by cosine similarity to `query`:
/// only usable vectors (finite, non-zero norm, matching dimension via
/// [`cosine_similarity`]) at or above the shared noise floor
/// ([`semantic_score_floor`] of the top score) survive; ties resolve by
/// newest event, then session id and seq. Pure — unit-tested directly.
fn semantic_order(
	query: &[f32],
	rows: &[IndexedEvent],
	vectors: &HashMap<String, Vec<f32>>,
) -> Vec<String> {
	if !embedding_norm_usable(query) {
		return Vec::new();
	}
	let mut scored: Vec<(usize, f64)> = Vec::new();
	for (index, row) in rows.iter().enumerate() {
		let Some(vector) = vectors.get(&row.key()) else {
			continue;
		};
		if !embedding_norm_usable(vector) {
			continue;
		}
		let Some(score) = cosine_similarity(query, vector) else {
			continue;
		};
		if score.is_finite() {
			scored.push((index, score));
		}
	}
	let top = scored
		.iter()
		.map(|&(_, score)| score)
		.fold(f64::MIN, f64::max);
	let floor = semantic_score_floor(top);
	scored.retain(|&(_, score)| score >= floor);
	scored.sort_by(|&(left, left_score), &(right, right_score)| {
		right_score
			.partial_cmp(&left_score)
			.unwrap_or(std::cmp::Ordering::Equal)
			.then_with(|| rows[right].ts.cmp(&rows[left].ts))
			.then_with(|| rows[left].session_id.cmp(&rows[right].session_id))
			.then_with(|| rows[left].seq.cmp(&rows[right].seq))
	});
	scored
		.into_iter()
		.map(|(index, _)| rows[index].key())
		.collect()
}

/// Snippet for one hit: the legacy substring window when the raw query
/// (or one of its tokens, for token/prefix FTS matches) appears in the
/// text, otherwise a bounded leading excerpt for semantic-only hits.
fn session_snippet(text: &str, query: &str, tokens: &[String]) -> String {
	if let Some(snippet) = make_snippet(text, &query.to_lowercase()) {
		return snippet;
	}
	for token in tokens {
		if let Some(snippet) = make_snippet(text, token) {
			return snippet;
		}
	}
	leading_excerpt(text)
}

fn leading_excerpt(text: &str) -> String {
	let scan_len = floor_char_boundary(text, MAX_TEXT_SCAN_BYTES.min(text.len()));
	let scan = &text[..scan_len];
	let truncated = scan.chars().nth(SEMANTIC_SNIPPET_CHARS).is_some();
	let head: String = scan.chars().take(SEMANTIC_SNIPPET_CHARS).collect();
	let mut out = head.split_whitespace().collect::<Vec<_>>().join(" ");
	if truncated {
		out.push('…');
	}
	out
}

/// Blocking stage A of a hybrid search: open the index, run the bounded
/// incremental backfill, and fetch BM25-ordered lexical candidates.
fn search_phase_a(
	connection: &Connection,
	dir: &Path,
	query: &str,
	lexical_limit: usize,
	cancel: &CancelSignal,
) -> rusqlite::Result<Vec<IndexedEvent>> {
	backfill_index(connection, dir, cancel)?;
	lexical_candidates(connection, &query_tokens(query), lexical_limit)
}

/// Lock the single per-search index connection (poison-safe: a panicked
/// reader must not turn every later search into a lexical fallback).
fn lock_connection(connection: &Mutex<Connection>) -> std::sync::MutexGuard<'_, Connection> {
	connection
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Blocking semantic stage: loads stored embeddings for `model`, ranks
/// them against `query_vector`, and fuses with the lexical keys via RRF
/// (`k = 60`, shared [`rrf_merge`]). Also reports whether a bounded
/// embedding backfill should run (coverage absent, mirroring memory
/// recall's gate).
fn load_semantic_merge(
	connection: &Connection,
	model: &str,
	query_vector: &[f32],
	lexical_keys: &[String],
	limit: usize,
) -> rusqlite::Result<(Vec<String>, Vec<IndexedEvent>, bool)> {
	let load = load_semantic_rows(connection, model)?;
	let semantic_keys = semantic_order(query_vector, &load.rows, &load.vectors);
	// Any missing embedding deserves the bounded backfill, not only an
	// empty result: after the first batch exists a lexical hit must not
	// starve newer journal events from ever being embedded.
	let needs_backfill = load.has_missing;
	let merged = rrf_merge(lexical_keys, &semantic_keys, limit);
	Ok((merged, load.rows, needs_backfill))
}

/// Fetches full event rows (including text) for merged keys that came
/// from the semantic stage, whose load defers text. Bounded by the
/// merged key count (at most the caller's `limit`); lexical rows
/// already carry text and are never re-fetched by the caller.
fn fetch_events_by_key(
	connection: &Connection,
	keys: &[String],
) -> rusqlite::Result<Vec<IndexedEvent>> {
	let mut out = Vec::new();
	for key in keys {
		// Keys are `session_id:seq`; session ids exclude `:`.
		let Some((session_id, seq)) = key.rsplit_once(':') else {
			continue;
		};
		let Ok(seq) = seq.parse::<i64>() else {
			continue;
		};
		let row = connection
			.query_row(
				"SELECT session_id, seq, ts, kind, text FROM session_events WHERE session_id = ?1 AND \
				 seq = ?2",
				params![session_id, seq],
				|row| {
					Ok(IndexedEvent {
						session_id: row.get(0)?,
						seq:        row.get::<_, i64>(1)?.max(0) as u64,
						ts:         row.get::<_, i64>(2)?.max(0) as u64,
						kind:       row.get(3)?,
						text:       row.get(4)?,
					})
				},
			)
			.optional()?;
		if let Some(event) = row {
			out.push(event);
		}
	}
	Ok(out)
}

/// Best-effort bounded backfill: embeds at most
/// [`SESSION_EMBED_BACKFILL_LIMIT`] not-yet-embedded events (newest
/// first) under [`SESSION_EMBED_BACKFILL_BUDGET`], storing
/// L2-normalized finite vectors as little-endian `f32` BLOBs. Any
/// failure (port error, timeout, cancellation, unusable vectors)
/// returns `false` and the caller keeps its current results.
async fn backfill_missing_embeddings(
	connection: &Arc<Mutex<Connection>>,
	port: &Arc<dyn EmbeddingPort>,
	model: &str,
	cancel: &CancelSignal,
) -> bool {
	if cancelled(cancel) {
		return false;
	}
	let load_connection = Arc::clone(connection);
	let load_model = model.to_string();
	let missing =
		tokio::task::spawn_blocking(move || -> rusqlite::Result<Vec<(String, i64, String)>> {
			let connection = lock_connection(&load_connection);
			let mut statement = connection.prepare(
				"SELECT e.session_id, e.seq, e.text FROM session_events e WHERE NOT EXISTS (SELECT 1 \
				 FROM session_event_embeddings x WHERE x.session_id = e.session_id AND x.seq = e.seq \
				 AND x.model = ?1) AND length(trim(e.text)) > 0 ORDER BY e.ts DESC, e.session_id ASC, \
				 e.seq ASC LIMIT ?2",
			)?;
			let rows = statement.query_map(
				params![load_model.as_str(), SESSION_EMBED_BACKFILL_LIMIT as i64],
				|row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?)),
			)?;
			rows.collect::<Result<_, _>>()
		})
		.await;
	let Ok(Ok(missing)) = missing else {
		return false;
	};
	if missing.is_empty() || cancelled(cancel) {
		return false;
	}
	let (keys, inputs): (Vec<(String, i64)>, Vec<String>) = missing
		.into_iter()
		.map(|(session_id, seq, text)| {
			((session_id, seq), text.chars().take(EMBED_INPUT_CHARS).collect())
		})
		.unzip();
	let started = std::time::Instant::now();
	let vectors = match tokio::time::timeout(
		SESSION_EMBED_BACKFILL_BUDGET,
		embed_with_timeout(port, EmbedKind::Document, inputs, cancel),
	)
	.await
	{
		Ok(Ok(vectors)) => vectors,
		Ok(Err(_)) | Err(_) => return false,
	};
	if vectors.len() != keys.len()
		|| cancelled(cancel)
		|| started.elapsed() >= SESSION_EMBED_BACKFILL_BUDGET
	{
		return false;
	}
	let pairs: Vec<(String, i64, Vec<f32>)> = keys
		.into_iter()
		.zip(vectors)
		.map(|((session_id, seq), vector)| (session_id, seq, vector))
		.collect();
	let store_connection = Arc::clone(connection);
	let store_model = model.to_string();
	let stored = tokio::task::spawn_blocking(move || -> rusqlite::Result<usize> {
		let connection = lock_connection(&store_connection);
		let mut stored = 0usize;
		for (session_id, seq, vector) in &pairs {
			let Ok(normalized) = normalize_embedding(vector) else {
				continue;
			};
			let mut blob = Vec::with_capacity(normalized.len() * 4);
			for value in &normalized {
				blob.extend_from_slice(&value.to_le_bytes());
			}
			if connection
				.execute(
					"INSERT OR REPLACE INTO session_event_embeddings (session_id, seq, model, dim, \
					 embedding) VALUES (?1, ?2, ?3, ?4, ?5)",
					params![
						session_id.as_str(),
						*seq,
						store_model.as_str(),
						normalized.len() as i64,
						blob
					],
				)
				.is_ok()
			{
				stored += 1;
			}
		}
		Ok(stored)
	})
	.await;
	matches!(stored, Ok(Ok(count)) if count > 0)
}

fn render_markdown_event(out: &mut String, value: &Value) {
	let seq = value.get("seq").and_then(Value::as_u64).unwrap_or(0);
	let Some((kind, text)) = extract_text(value) else {
		return;
	};
	match kind.as_str() {
		"user.message" => {
			out.push_str(&format!("## [{seq}] User\n\n{text}\n\n"));
		},
		"assistant.message" => {
			out.push_str(&format!("## [{seq}] Assistant\n\n{text}\n\n"));
			if let Some(calls) = value
				.get("data")
				.and_then(|data| data.get("tool_calls"))
				.and_then(Value::as_array)
			{
				let names: Vec<&str> = calls
					.iter()
					.filter_map(|call| call.get("name").and_then(Value::as_str))
					.collect();
				if !names.is_empty() {
					out.push_str(&format!("Tools: {}\n\n", names.join(", ")));
				}
			}
		},
		"tool.result" => {
			let name = value
				.get("data")
				.and_then(|data| data.get("name"))
				.and_then(Value::as_str)
				.unwrap_or("tool");
			let truncated_text: String = text.chars().take(MARKDOWN_TOOL_CHARS).collect();
			out.push_str(&format!(
				"## [{seq}] Tool result ({name})\n\n~~~~\n{truncated_text}\n~~~~\n\n"
			));
		},
		"session.compacted" => {
			out.push_str(&format!("## [{seq}] Context summary\n\n> {text}\n\n"));
		},
		_ => {},
	}
}

fn redact_export_value(value: Value) -> Value {
	aragent_engine::secrets::redact_json_value(value)
}

fn export_sync(
	dir: PathBuf,
	session_id: String,
	format: SessionExportFormat,
	cancel: CancelSignal,
) -> aragent_engine::Result<String> {
	validate_session_id(&session_id)?;
	let path = dir.join(format!("{session_id}.jsonl"));
	let file = File::open(&path).map_err(crate::io_error)?;
	let mut reader = BufReader::with_capacity(8 * 1024, file);
	let mut out = String::new();
	if format == SessionExportFormat::Markdown {
		out.push_str(&format!("# Session {session_id}\n\n"));
	}
	let _ = read_line_capped(&mut reader, MAX_HEADER_BYTES as usize);
	let mut lines: usize = 0;
	loop {
		if out.len() >= MAX_EXPORT_BYTES || cancelled(&cancel) {
			break;
		}
		if lines % 1024 == 0 && lines > 0 && cancelled(&cancel) {
			break;
		}
		let line = match read_line_capped(&mut reader, MAX_EVENT_LINE_BYTES) {
			None => break,
			Some(None) => continue,
			Some(Some(bytes)) => bytes,
		};
		lines += 1;
		match format {
			SessionExportFormat::Jsonl => {
				if let Ok(value) = serde_json::from_slice::<Value>(&line) {
					// Structural redaction keeps every line valid JSON:
					// sensitive-keyed values collapse wholesale, other
					// strings take the shared shape scanner.
					out.push_str(&redact_export_value(value).to_string());
					out.push('\n');
				}
			},
			SessionExportFormat::Markdown => {
				if let Ok(value) = serde_json::from_slice::<Value>(&line) {
					// Same structural redaction as JSONL: a secret in a
					// user/assistant/tool text must not leak via the
					// Markdown share path either.
					render_markdown_event(&mut out, &redact_export_value(value));
				}
			},
		}
	}
	Ok(out)
}

#[async_trait]
impl SessionSearchPort for JsonlSessionStore {
	async fn search(
		&self,
		query: &str,
		limit: usize,
		cancel: CancelSignal,
	) -> aragent_engine::Result<Vec<SessionHit>> {
		if limit == 0 || cancelled(&cancel) {
			return Ok(Vec::new());
		}
		let dir = self.sessions_dir.clone();
		let query_owned = query.to_string();
		let lexical_limit = limit
			.saturating_mul(LEXICAL_FETCH_MULTIPLIER)
			.max(limit)
			.min(MAX_INDEX_CANDIDATES);
		// One SQLite connection per search: schema open, incremental
		// backfill, lexical/semantic reads, survivor fetch, and vector
		// backfill store all reuse it instead of reopening the same file
		// five times.
		let opened = {
			let open_dir = dir.clone();
			tokio::task::spawn_blocking(move || open_index_db(&open_dir)).await
		};
		let connection = match opened {
			Ok(Ok(connection)) => Arc::new(Mutex::new(connection)),
			_ => {
				let hits =
					tokio::task::spawn_blocking(move || search_sync(dir, query_owned, limit, cancel))
						.await
						.map_err(|err| {
							aragent_engine::ApiError::internal(format!(
								"session search task failed: {err}"
							))
						})?;
				return Ok(hits);
			},
		};
		let phase_a = {
			let dir = dir.clone();
			let query = query_owned.clone();
			let cancel = cancel.clone();
			let connection = Arc::clone(&connection);
			tokio::task::spawn_blocking(move || {
				let connection = lock_connection(&connection);
				search_phase_a(&connection, &dir, &query, lexical_limit, &cancel)
			})
			.await
		};
		let lexical = match phase_a {
			Ok(Ok(rows)) => rows,
			_ => {
				// Index unavailable (open/schema/scan failure): the legacy
				// substring scan keeps the pre-index behavior exactly.
				let hits =
					tokio::task::spawn_blocking(move || search_sync(dir, query_owned, limit, cancel))
						.await
						.map_err(|err| {
							aragent_engine::ApiError::internal(format!(
								"session search task failed: {err}"
							))
						})?;
				return Ok(hits);
			},
		};
		let tokens = query_tokens(&query_owned);
		let lexical_keys: Vec<String> = lexical.iter().map(IndexedEvent::key).collect();
		let mut merged_keys = lexical_keys.clone();
		let mut rows_by_key: HashMap<String, IndexedEvent> =
			lexical.into_iter().map(|row| (row.key(), row)).collect();
		// Hybrid stage: only with a configured embedding port and a usable
		// query vector. Disabled/unavailable/error/timeout/cancelled all
		// keep the deterministic lexical (FTS5 BM25) result above.
		let embeddings = self.embeddings_port();
		if let Some(info) = embeddings.info() {
			if !cancelled(&cancel) {
				if let Some(query_vector) = embed_query(&embeddings, &query_owned, &cancel).await {
					let model = info.model.clone();
					let query_vec = query_vector.clone();
					let keys = lexical_keys.clone();
					let merge_connection = Arc::clone(&connection);
					if let Ok(Ok((merged, semantic_rows, needs_backfill))) =
						tokio::task::spawn_blocking(move || {
							let connection = lock_connection(&merge_connection);
							load_semantic_merge(&connection, &model, &query_vec, &keys, limit)
						})
						.await
					{
						for row in semantic_rows {
							rows_by_key.entry(row.key()).or_insert(row);
						}
						merged_keys = merged;
						if needs_backfill
							&& !cancelled(&cancel)
							&& backfill_missing_embeddings(&connection, &embeddings, &info.model, &cancel)
								.await
						{
							let model = info.model.clone();
							let keys = lexical_keys.clone();
							let merge_connection = Arc::clone(&connection);
							if let Ok(Ok((merged, semantic_rows))) =
								tokio::task::spawn_blocking(move || {
									let connection = lock_connection(&merge_connection);
									load_semantic_merge(&connection, &model, &query_vector, &keys, limit)
										.map(|(merged, rows, _)| (merged, rows))
								})
								.await
							{
								for row in semantic_rows {
									rows_by_key.entry(row.key()).or_insert(row);
								}
								merged_keys = merged;
							}
						}
					}
				}
			}
		}
		merged_keys.truncate(limit);
		// Semantic-stage rows were loaded without text (deferred):
		// fetch full rows only for surviving non-lexical keys so snippet
		// rendering stays bounded by the final hit count. A failed fetch
		// keeps the placeholder rows (empty snippet) rather than failing
		// the search.
		let lexical_key_set: HashSet<String> = lexical_keys.iter().cloned().collect();
		let missing: Vec<String> = merged_keys
			.iter()
			.filter(|key| !lexical_key_set.contains(*key))
			.cloned()
			.collect();
		if !missing.is_empty() && !cancelled(&cancel) {
			let fetch_connection = Arc::clone(&connection);
			if let Ok(Ok(fetched)) = tokio::task::spawn_blocking(move || {
				let connection = lock_connection(&fetch_connection);
				fetch_events_by_key(&connection, &missing)
			})
			.await
			{
				for row in fetched {
					rows_by_key.insert(row.key(), row);
				}
			}
		}
		Ok(merged_keys
			.iter()
			.filter_map(|key| rows_by_key.get(key))
			.map(|row| SessionHit {
				session_id: row.session_id.clone(),
				seq:        row.seq,
				ts:         row.ts,
				kind:       row.kind.clone(),
				snippet:    session_snippet(&row.text, &query_owned, &tokens),
			})
			.collect())
	}

	async fn export(
		&self,
		session_id: &str,
		format: SessionExportFormat,
		cancel: CancelSignal,
	) -> aragent_engine::Result<String> {
		let dir = self.sessions_dir.clone();
		let session_id = session_id.to_string();
		tokio::task::spawn_blocking(move || export_sync(dir, session_id, format, cancel))
			.await
			.map_err(|err| {
				aragent_engine::ApiError::internal(format!("session export task failed: {err}"))
			})?
	}
}

#[cfg(test)]
mod tests {
	use std::{
		io::Write as _,
		sync::{Arc, Mutex},
	};

	use aragent_engine::{
		ApiError, EmbedKind, EmbeddingInfo, ErrorCode, SessionSearchPort as _, unique_id,
	};

	use super::*;

	#[derive(Debug, Clone, Copy, PartialEq, Eq)]
	enum FakeMode {
		Keyword,
		Error,
	}

	struct FakeEmbeddings {
		mode:       FakeMode,
		doc_calls:  Arc<Mutex<usize>>,
		doc_inputs: Arc<Mutex<usize>>,
	}

	impl FakeEmbeddings {
		fn new(mode: FakeMode) -> Arc<Self> {
			Arc::new(Self {
				mode,
				doc_calls: Arc::new(Mutex::new(0)),
				doc_inputs: Arc::new(Mutex::new(0)),
			})
		}

		fn doc_call_count(&self) -> usize {
			*self.doc_calls.lock().expect("lock")
		}

		fn doc_input_count(&self) -> usize {
			*self.doc_inputs.lock().expect("lock")
		}
	}

	/// Keyword fake: automobile queries and car-engine passages share one
	/// direction; everything else is orthogonal noise.
	fn fake_vector(text: &str) -> Vec<f32> {
		let lower = text.to_lowercase();
		if lower.contains("automobile") || lower.contains("car engine") {
			vec![1.0, 0.0]
		} else {
			vec![0.0, 1.0]
		}
	}

	#[async_trait::async_trait]
	impl EmbeddingPort for FakeEmbeddings {
		fn info(&self) -> Option<EmbeddingInfo> {
			Some(EmbeddingInfo { model: "fake-session-model".to_string(), dim: 2 })
		}

		async fn embed(
			&self,
			kind: EmbedKind,
			inputs: &[String],
			_cancel: CancelSignal,
		) -> aragent_engine::Result<Vec<Vec<f32>>> {
			if kind == EmbedKind::Document {
				*self.doc_calls.lock().expect("lock") += 1;
				*self.doc_inputs.lock().expect("lock") += inputs.len();
			}
			match self.mode {
				FakeMode::Error => Err(ApiError::new(ErrorCode::Unavailable, "embeddings unavailable")),
				FakeMode::Keyword => Ok(inputs.iter().map(|text| fake_vector(text)).collect()),
			}
		}
	}

	fn hybrid_store(dir: &Path, embeddings: Arc<dyn EmbeddingPort>) -> JsonlSessionStore {
		let store = JsonlSessionStore::new(dir.to_path_buf()).expect("store");
		store.set_embeddings(embeddings);
		store
	}

	fn watch_cancel() -> CancelSignal {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		std::mem::forget(_tx);
		rx
	}

	fn index_counts(dir: &Path, session_id: &str) -> (i64, i64) {
		let connection = Connection::open(index_db_path(dir)).expect("index db");
		connection
			.query_row(
				"SELECT (SELECT COUNT(*) FROM session_events WHERE session_id = ?1), (SELECT COUNT(*) \
				 FROM session_event_embeddings WHERE session_id = ?1)",
				params![session_id],
				|row| Ok((row.get(0)?, row.get(1)?)),
			)
			.expect("counts")
	}

	fn append_journal_event(dir: &Path, session_id: &str, event: &str) {
		let mut file = fs::OpenOptions::new()
			.append(true)
			.open(dir.join(format!("{session_id}.jsonl")))
			.expect("append open");
		writeln!(file, "{event}").expect("append line");
	}

	fn index_meta(dir: &Path, session_id: &str) -> (i64, i64) {
		let connection = Connection::open(index_db_path(dir)).expect("index db");
		connection
			.query_row(
				"SELECT indexed_lines, indexed_bytes FROM session_index_files WHERE session_id = ?1",
				params![session_id],
				|row| Ok((row.get(0)?, row.get(1)?)),
			)
			.expect("meta")
	}

	fn write_hybrid_journals(dir: &Path) {
		write_journal(dir, "s-main", &[
			r#"{"seq":1,"event_id":"e1","ts":10,"type":"user.message","turn_id":"t1","data":{"text":"the rust parser handles tokens"}}"#,
			r#"{"seq":2,"event_id":"e2","ts":11,"type":"user.message","turn_id":"t1","data":{"text":"how to fix the car engine noise"}}"#,
		]);
		write_journal(dir, "s-other", &[
			r#"{"seq":1,"event_id":"e3","ts":12,"type":"user.message","turn_id":"t1","data":{"text":"banana smoothie recipe"}}"#,
		]);
	}

	fn temp_dir(name: &str) -> PathBuf {
		let dir = std::env::temp_dir().join(format!("{name}-{}", unique_id("test")));
		fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	fn write_journal(dir: &std::path::Path, session_id: &str, events: &[&str]) {
		let mut file = File::create(dir.join(format!("{session_id}.jsonl"))).expect("journal file");
		writeln!(file, "{{\"session_id\":\"{session_id}\",\"created_at\":1}}").expect("header");
		for event in events {
			writeln!(file, "{event}").expect("event line");
		}
	}

	#[test]
	fn search_finds_user_and_tool_but_skips_headers_and_other_kinds() {
		let dir = temp_dir("session-search");
		write_journal(&dir, "s-main", &[
			r#"{"seq":1,"event_id":"e1","ts":10,"type":"user.message","turn_id":"t1","data":{"text":"please fix the Rust parser"}}"#,
			r#"{"seq":2,"event_id":"e2","ts":11,"type":"tool.result","turn_id":"t1","data":{"call_id":"c1","name":"read","ok":true,"content":"RUST parser output"}}"#,
			r#"{"seq":3,"event_id":"e3","ts":12,"type":"turn.finished","turn_id":"t1","data":{}}"#,
		]);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let hits = search_sync(dir.clone(), "rust".to_string(), 10, rx);
		assert_eq!(hits.len(), 2);
		assert_eq!(hits[0].seq, 1);
		assert_eq!(hits[0].kind, "user.message");
		assert!(hits[0].snippet.contains("Rust parser"));
		assert_eq!(hits[1].kind, "tool.result");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn export_renders_markdown_and_jsonl() {
		let dir = temp_dir("session-export");
		write_journal(&dir, "s1", &[
			r#"{"seq":1,"event_id":"e1","ts":10,"type":"user.message","turn_id":"t1","data":{"text":"hello there"}}"#,
			r#"{"seq":2,"event_id":"e2","ts":11,"type":"assistant.message","turn_id":"t1","data":{"text":"general kenobi","tool_calls":[{"name":"read"}]}}"#,
			r#"{"seq":3,"event_id":"e3","ts":12,"type":"user.message","turn_id":"t1","data":{"text":"key is sk-abcdefghijklmnopqr","api_key":"supersecretvalue123"}}"#,
			"not json at all",
		]);
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let markdown =
			export_sync(dir.clone(), "s1".to_string(), SessionExportFormat::Markdown, rx.clone())
				.expect("markdown export");
		assert!(markdown.contains("# Session s1"));
		assert!(markdown.contains("## [1] User\n\nhello there"));
		assert!(markdown.contains("## [2] Assistant\n\ngeneral kenobi"));
		assert!(markdown.contains("Tools: read"));
		assert!(!markdown.contains("supersecretvalue123"), "raw api_key leaked: {markdown}");
		assert!(!markdown.contains("sk-abcdefghijklmnopqr"), "raw token shape leaked: {markdown}");
		let jsonl = export_sync(dir.clone(), "s1".to_string(), SessionExportFormat::Jsonl, rx)
			.expect("jsonl export");
		assert_eq!(jsonl.lines().count(), 3, "header and bad lines excluded: {jsonl}");
		for line in jsonl.lines() {
			serde_json::from_str::<Value>(line).expect("exported JSONL line stays valid JSON");
		}
		assert!(jsonl.contains("<redacted>"), "secrets redacted on export: {jsonl}");
		assert!(!jsonl.contains("supersecretvalue123"), "raw api_key leaked: {jsonl}");
		assert!(!jsonl.contains("sk-abcdefghijklmnopqr"), "raw token shape leaked: {jsonl}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn snippet_windows_are_char_safe() {
		let text = format!("{}needle{}", "a".repeat(200), "b".repeat(200));
		let snippet = make_snippet(&text, "needle").expect("match");
		assert!(snippet.starts_with('…'));
		assert!(snippet.ends_with('…'));
		assert!(snippet.contains("needle"));
		assert!(make_snippet("nothing here", "absent").is_none());
		// Multibyte text around the match must not panic or split chars.
		let text = "héllo wörld — needle — ünïcode tail";
		let snippet = make_snippet(text, "needle").expect("match");
		assert!(snippet.contains("needle"));
		// Case-expanding folds (İ → i̇) before the match must not
		// panic or mis-window (char_pos from a whole-string lowercase
		// would exceed the original char count here).
		let text = format!("{}needle tail", "İ".repeat(200));
		let snippet = make_snippet(&text, "needle").expect("match after expanding folds");
		assert!(snippet.contains("needle"), "snippet: {snippet}");
		// Window end clamps exactly at the text end (no trailing
		// ellipsis past the last char).
		assert!(snippet.ends_with("tail"), "window reaches text end: {snippet}");
		// Word-final sigma folds align on both sides: the caller passes
		// the whole-string-lowercased query (`…ΟΓΟΣ` → `…ογος` with
		// final `ς`), the text folds per char to `σ`.
		let query = "ΛΟΓΟΣ".to_lowercase();
		assert!(query.ends_with('ς'), "whole-string fold ends in final sigma: {query}");
		let snippet = make_snippet("ρξΛΟΓΟΣ done", &query).expect("final-sigma match");
		assert!(snippet.contains("ΛΟΓΟΣ"), "snippet: {snippet}");
	}

	#[tokio::test]
	async fn lexical_search_without_embeddings_keeps_fts_hits() {
		let dir = temp_dir("session-hybrid-lexical");
		write_hybrid_journals(&dir);
		// No embedding port installed: deterministic lexical-only FTS5.
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let hits = store
			.search("rust", 10, watch_cancel())
			.await
			.expect("search");
		assert_eq!(hits.len(), 1);
		assert_eq!(hits[0].seq, 1);
		assert!(hits[0].snippet.contains("rust"));
		let hits = store
			.search("automobile", 10, watch_cancel())
			.await
			.expect("search");
		assert!(hits.is_empty(), "no lexical hit expected: {hits:?}");
		assert!(index_db_path(&dir).exists(), "FTS index built beside the journals");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn hybrid_backfill_surfaces_semantic_hit_without_substring() {
		let dir = temp_dir("session-hybrid-semantic");
		write_hybrid_journals(&dir);
		let fake = FakeEmbeddings::new(FakeMode::Keyword);
		let store = hybrid_store(&dir, fake.clone());
		// `automobile repair` shares no token with the car-engine event:
		// only the bounded backfill + cosine/RRF stage can surface it.
		let hits = store
			.search("automobile repair", 10, watch_cancel())
			.await
			.expect("search");
		assert_eq!(hits.len(), 1, "noise events must stay below the floor: {hits:?}");
		assert_eq!(hits[0].session_id, "s-main");
		assert_eq!(hits[0].seq, 2);
		assert!(hits[0].snippet.contains("car engine"), "semantic snippet: {}", hits[0].snippet);
		assert_eq!(fake.doc_call_count(), 1, "one bounded backfill batch");
		assert_eq!(index_counts(&dir, "s-main"), (2, 2));
		// Coverage now exists: a repeat search embeds nothing new.
		let hits = store
			.search("automobile repair", 10, watch_cancel())
			.await
			.expect("search");
		assert_eq!(hits.len(), 1);
		assert_eq!(fake.doc_call_count(), 1, "backfill must not repeat once covered");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn embedding_error_falls_back_to_lexical() {
		let dir = temp_dir("session-hybrid-error");
		write_hybrid_journals(&dir);
		let store = hybrid_store(&dir, FakeEmbeddings::new(FakeMode::Error));
		let hits = store
			.search("rust", 10, watch_cancel())
			.await
			.expect("search");
		assert_eq!(hits.len(), 1);
		assert_eq!(hits[0].seq, 1);
		let hits = store
			.search("automobile", 10, watch_cancel())
			.await
			.expect("search");
		assert!(hits.is_empty(), "error port must not invent semantic hits: {hits:?}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn backfill_is_bounded_per_search() {
		let dir = temp_dir("session-hybrid-bounded");
		let lines: Vec<String> = (1..=20)
			.map(|seq| {
				format!(
					r#"{{"seq":{seq},"event_id":"e{seq}","ts":{},"type":"user.message","turn_id":"t1","data":{{"text":"filler topic {seq} rust parser"}}}}"#,
					100 + seq
				)
			})
			.collect();
		let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
		write_journal(&dir, "s-many", &refs);
		let fake = FakeEmbeddings::new(FakeMode::Keyword);
		let store = hybrid_store(&dir, fake.clone());
		let hits = store
			.search("rust", 5, watch_cancel())
			.await
			.expect("search");
		assert_eq!(hits.len(), 5);
		assert_eq!(
			fake.doc_input_count(),
			SESSION_EMBED_BACKFILL_LIMIT,
			"at most one bounded backfill batch per search"
		);
		assert_eq!(index_counts(&dir, "s-many").1, SESSION_EMBED_BACKFILL_LIMIT as i64);
		// A lexical hit must not stop the bounded backfill from covering
		// events that are still missing embeddings.
		let _ = store
			.search("rust", 5, watch_cancel())
			.await
			.expect("second search");
		assert_eq!(
			index_counts(&dir, "s-many").1,
			20,
			"remaining missing events are embedded on the next bounded search"
		);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn delete_cleans_index_rows() {
		let dir = temp_dir("session-hybrid-delete");
		write_hybrid_journals(&dir);
		let store = hybrid_store(&dir, FakeEmbeddings::new(FakeMode::Keyword));
		let hits = store
			.search("rust", 10, watch_cancel())
			.await
			.expect("search");
		// Hybrid backfill also embeds the noise journal, so assert the
		// lexical target row exists rather than exact total hit count.
		assert!(
			hits
				.iter()
				.any(|hit| hit.session_id == "s-main" && hit.seq == 1),
			"lexical hit missing: {hits:?}"
		);
		assert_eq!(index_counts(&dir, "s-main"), (2, 2));
		store.delete_sync("s-main").expect("delete");
		assert_eq!(index_counts(&dir, "s-main"), (0, 0), "events and embeddings cleaned");
		let hits = store
			.search("rust", 10, watch_cancel())
			.await
			.expect("search");
		assert!(
			hits.iter().all(|hit| hit.session_id != "s-main"),
			"deleted session haunts: {hits:?}"
		);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn appended_events_are_indexed_incrementally() {
		let dir = temp_dir("session-hybrid-append");
		write_journal(&dir, "s-main", &[
			r#"{"seq":1,"event_id":"e1","ts":10,"type":"user.message","turn_id":"t1","data":{"text":"the rust parser"}}"#,
		]);
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let hits = store
			.search("rust", 10, watch_cancel())
			.await
			.expect("search");
		assert_eq!(hits.len(), 1);
		{
			let mut file = fs::OpenOptions::new()
				.append(true)
				.open(dir.join("s-main.jsonl"))
				.expect("append open");
			writeln!(
				file,
				"{}",
				r#"{"seq":2,"event_id":"e2","ts":11,"type":"user.message","turn_id":"t1","data":{"text":"rustacean borrow checker"}}"#
			)
			.expect("append line");
		}
		let hits = store
			.search("rust", 10, watch_cancel())
			.await
			.expect("search");
		let mut seqs: Vec<u64> = hits.iter().map(|hit| hit.seq).collect();
		seqs.sort_unstable();
		assert_eq!(seqs, vec![1, 2]);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn oversized_line_offsets_stay_exact_for_incremental_resume() {
		let dir = temp_dir("session-oversize-offset");
		let big = "x".repeat(SEARCH_LINE_CAP_BYTES + 4096);
		let big_line = format!(
			r#"{{"seq":1,"event_id":"e1","ts":10,"type":"user.message","turn_id":"t1","data":{{"text":"{big} needle"}}}}"#
		);
		write_journal(&dir, "s-main", &[
			big_line.as_str(),
			r#"{"seq":2,"event_id":"e2","ts":11,"type":"user.message","turn_id":"t1","data":{"text":"after needle"}}"#,
		]);
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let hits = store
			.search("needle", 10, watch_cancel())
			.await
			.expect("search");
		assert_eq!(hits.iter().map(|hit| hit.seq).collect::<Vec<_>>(), vec![2]);
		let journal = dir.join("s-main.jsonl");
		let file_len = fs::metadata(&journal).expect("meta").len() as i64;
		assert_eq!(
			index_meta(&dir, "s-main"),
			(3, file_len),
			"meta bytes must cover the discarded >8MiB tail, not stop at the cap"
		);
		// Appending after an over-cap line must resume from the exact
		// byte offset and pick up the new event without a rebuild.
		append_journal_event(
			&dir,
			"s-main",
			r#"{"seq":3,"event_id":"e3","ts":12,"type":"user.message","turn_id":"t1","data":{"text":"third needle"}}"#,
		);
		let hits = store
			.search("needle", 10, watch_cancel())
			.await
			.expect("resumed search");
		let mut seqs: Vec<u64> = hits.iter().map(|hit| hit.seq).collect();
		seqs.sort_unstable();
		assert_eq!(seqs, vec![2, 3]);
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn unchanged_journal_fast_skip_keeps_meta_and_rows() {
		let dir = temp_dir("session-fast-skip");
		write_journal(&dir, "s-main", &[
			r#"{"seq":1,"event_id":"e1","ts":10,"type":"user.message","turn_id":"t1","data":{"text":"rust parser"}}"#,
		]);
		let connection = open_index_db(&dir).expect("db");
		let mut budget = usize::MAX;
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let path = dir.join("s-main.jsonl");
		let mtime_ms = fs::metadata(&path)
			.expect("meta")
			.modified()
			.expect("mtime")
			.duration_since(std::time::UNIX_EPOCH)
			.expect("epoch")
			.as_millis() as u64;
		index_session_file(&connection, &path, "s-main", mtime_ms, &cancel, &mut budget)
			.expect("first");
		let first = index_meta(&dir, "s-main");
		// Second pass with the same size+mtime must skip via fast path and
		// leave the stored meta/rows untouched.
		let mut second_budget = usize::MAX;
		index_session_file(&connection, &path, "s-main", mtime_ms, &cancel, &mut second_budget)
			.expect("second");
		assert_eq!(index_meta(&dir, "s-main"), first);
		assert_eq!(second_budget, usize::MAX, "fast-skip must not consume lines budget");
		assert_eq!(index_counts(&dir, "s-main").0, 1);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn subagent_journals_are_excluded_from_search_and_index() {
		let dir = temp_dir("session-subagent-skip");
		write_journal(&dir, "s-main", &[
			r#"{"seq":1,"event_id":"e1","ts":10,"type":"user.message","turn_id":"t1","data":{"text":"parent rust"}}"#,
		]);
		write_journal(&dir, "s-sub-1234", &[
			r#"{"seq":1,"event_id":"e9","ts":11,"type":"user.message","turn_id":"t1","data":{"text":"subagent rust secret"}}"#,
		]);
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let hits = store
			.search("rust", 10, watch_cancel())
			.await
			.expect("search");
		assert!(hits.iter().all(|hit| hit.session_id == "s-main"), "subagent leaked: {hits:?}");
		assert_eq!(hits.len(), 1);
		let connection = Connection::open(index_db_path(&dir)).expect("db");
		let sub_rows: i64 = connection
			.query_row(
				"SELECT COUNT(*) FROM session_events WHERE session_id = 's-sub-1234'",
				[],
				|row| row.get(0),
			)
			.expect("count");
		assert_eq!(sub_rows, 0, "subagent journal must not be indexed");
		let (_tx, rx) = tokio::sync::watch::channel(false);
		assert!(search_sync(dir.clone(), "secret".to_string(), 10, rx).is_empty());
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn semantic_order_guards_nan_zero_dim_and_noise() {
		let row = |seq: u64, ts: u64| IndexedEvent {
			session_id: "s-a".to_string(),
			seq,
			ts,
			kind: "user.message".to_string(),
			text: "event".to_string(),
		};
		let rows = vec![row(1, 10), row(2, 20), row(3, 30), row(4, 40), row(5, 50), row(6, 60)];
		let mut vectors: HashMap<String, Vec<f32>> = HashMap::new();
		vectors.insert(event_key("s-a", 1), vec![2.0, 0.0]);
		vectors.insert(event_key("s-a", 2), vec![f32::NAN, 0.0]);
		vectors.insert(event_key("s-a", 3), vec![0.0, 0.0]);
		vectors.insert(event_key("s-a", 4), vec![0.0, 1.0]);
		vectors.insert(event_key("s-a", 5), vec![0.1, 0.995]);
		vectors.insert(event_key("s-a", 6), vec![1.0, 0.0, 0.0]);
		assert_eq!(semantic_order(&[1.0, 0.0], &rows, &vectors), vec!["s-a:1".to_string()]);
		assert!(semantic_order(&[f32::NAN, 1.0], &rows, &vectors).is_empty());
		assert!(semantic_order(&[0.0, 0.0], &rows, &vectors).is_empty());
	}

	#[tokio::test]
	async fn resume_counters_do_not_double_count_across_appends() {
		let dir = temp_dir("session-hybrid-resume");
		write_journal(&dir, "s-main", &[
			r#"{"seq":1,"event_id":"e1","ts":10,"type":"user.message","turn_id":"t1","data":{"text":"the rust parser handles tokens"}}"#,
		]);
		let fake = FakeEmbeddings::new(FakeMode::Keyword);
		let store = hybrid_store(&dir, fake.clone());
		let journal = dir.join("s-main.jsonl");
		let file_len = |path: &Path| fs::metadata(path).expect("journal meta").len() as i64;
		// First search indexes header+seq1 and embeds seq1 once.
		let hits = store
			.search("rust", 10, watch_cancel())
			.await
			.expect("search");
		assert_eq!(hits.iter().map(|hit| hit.seq).collect::<Vec<_>>(), vec![1]);
		assert_eq!(index_meta(&dir, "s-main"), (2, file_len(&journal)));
		assert_eq!(index_counts(&dir, "s-main"), (1, 1));
		assert_eq!(fake.doc_input_count(), 1);
		// Two appends, each followed by a search (two resumes): meta
		// stays absolute and earlier embeddings are never wiped/rebuilt.
		for (seq, event) in [
			(
				2u64,
				r#"{"seq":2,"event_id":"e2","ts":11,"type":"user.message","turn_id":"t1","data":{"text":"rust borrow checker"}}"#,
			),
			(
				3u64,
				r#"{"seq":3,"event_id":"e3","ts":12,"type":"user.message","turn_id":"t1","data":{"text":"rust async runtime"}}"#,
			),
		] {
			append_journal_event(&dir, "s-main", event);
			let hits = store
				.search("rust", 10, watch_cancel())
				.await
				.expect("search");
			let mut seqs: Vec<u64> = hits.iter().map(|hit| hit.seq).collect();
			seqs.sort_unstable();
			assert_eq!(seqs, (1..=seq).collect::<Vec<_>>());
			assert_eq!(
				index_meta(&dir, "s-main"),
				((seq + 1) as i64, file_len(&journal)),
				"resume meta must stay absolute, not double-counted"
			);
			assert_eq!(index_counts(&dir, "s-main").0, seq as i64);
			assert_eq!(index_counts(&dir, "s-main").1, seq as i64);
			assert_eq!(
				fake.doc_input_count(),
				seq as usize,
				"each event is embedded once; resume must not wipe rows and re-embed earlier events"
			);
		}
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn semantic_load_defers_oversized_text_and_fetches_survivor_text() {
		let dir = temp_dir("session-hybrid-deferred-text");
		let filler = "filler ".repeat(120_000);
		let events: Vec<String> = vec![
			format!(
				r#"{{"seq":1,"event_id":"e1","ts":10,"type":"user.message","turn_id":"t1","data":{{"text":"rust parser {filler}"}}}}"#
			),
			format!(
				r#"{{"seq":2,"event_id":"e2","ts":11,"type":"user.message","turn_id":"t1","data":{{"text":"car engine repair {filler}"}}}}"#
			),
			format!(
				r#"{{"seq":3,"event_id":"e3","ts":12,"type":"user.message","turn_id":"t1","data":{{"text":"banana smoothie {filler}"}}}}"#
			),
		];
		let refs: Vec<&str> = events.iter().map(String::as_str).collect();
		write_journal(&dir, "s-big", &refs);
		let store = hybrid_store(&dir, FakeEmbeddings::new(FakeMode::Keyword));
		let hits = store
			.search("automobile repair", 10, watch_cancel())
			.await
			.expect("search");
		assert_eq!(hits.len(), 1, "{hits:?}");
		assert_eq!(hits[0].seq, 2);
		assert!(hits[0].snippet.contains("car engine"), "fetched snippet: {}", hits[0].snippet);
		assert!(
			hits[0].snippet.chars().count() < 1000,
			"snippet stays bounded: {}",
			hits[0].snippet.len()
		);
		// The semantic load itself must not materialize corpus text:
		// rows carry empty text until the survivor-only fetch.
		let connection = Connection::open(index_db_path(&dir)).expect("index db");
		let load = load_semantic_rows(&connection, "fake-session-model").expect("load");
		assert_eq!(load.rows.len(), 3);
		assert!(
			load.rows.iter().all(|row| row.text.is_empty()),
			"text must stay deferred in the semantic load"
		);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn cancelled_search_returns_empty_without_hanging() {
		let dir = temp_dir("session-hybrid-cancelled");
		write_hybrid_journals(&dir);
		let store = JsonlSessionStore::new(dir.clone()).expect("store");
		let (_tx, rx) = tokio::sync::watch::channel(true);
		let hits = store.search("rust", 10, rx).await.expect("search");
		assert!(hits.is_empty());
		let _ = fs::remove_dir_all(&dir);
	}
}
