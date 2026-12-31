//! Durable SQLite memory store for the Android host.
//!
//! Ported from the donor `crates/aragent/src/memory_store.rs` with the
//! two-bank contract (user = SQL `global`, project = SQL `project`; session
//! rows are never written) and without the legacy `learned.md` export/import,
//! embeddings, or consolidation machinery. What is preserved verbatim from
//! the donor:
//!
//! - `MEMORIES_V2_TABLE_DDL`, aux indexes/meta tables, embeddings table, and
//!   the FTS5 external-content schema including the update trigger
//!   `memories_fts_au` (the donor's fix for the missing-update-trigger bug from
//!   OMP mnemopi);
//! - schema `user_version` 0 -> 2 initialization, transactional v1 -> v2
//!   migration, and idempotent v2 aux/trigger repair;
//! - write/read sanitization (prompt-delimiter neutralization, then secret
//!   shape redaction, then length bound) and sha256 dedupe identity.
//!
//! The database lives at `<agent dir>/memory.db`, where the host passes its
//! app-private config dir (`filesDir/<configDir>`); paths never come from
//! tool arguments or guest mounts. [`SqliteMemoryPort`] implements the
//! engine [`aragent_engine::MemoryPort`] for the four memory tools.

use std::{
	collections::HashMap,
	fmt, fs,
	path::{Path, PathBuf},
	sync::{Arc, LazyLock, Mutex, MutexGuard},
	time::{SystemTime, UNIX_EPOCH},
};

use aragent_engine::{
	ApiError, CancelSignal, ErrorCode, MemoryEditOp, MemoryHit, MemoryItem, MemoryPort, Result,
	is_cancelled,
};
use async_trait::async_trait;
use rusqlite::{
	Connection, OptionalExtension as _, TransactionBehavior, params, params_from_iter, types::Value,
};
use sha2::{Digest as _, Sha256};

/// Database filename under the agent directory.
pub const MEMORY_DB_FILE: &str = "memory.db";
/// Schema version recorded in `PRAGMA user_version`.
pub const SCHEMA_VERSION: i64 = 2;
/// Default result bound for recall.
pub const DEFAULT_RECALL_LIMIT: usize = 20;
/// Hard upper bound for a recall result.
pub const MAX_RECALL_LIMIT: usize = 50;
/// Producer upper bound for the passive memory index; the engine applies
/// the configured `context.memory_index_bytes` cap on top.
const MEMORY_INDEX_MAX_BYTES: usize = 64 * 1024;
/// Per-field char caps (donor `local_memory` constants).
pub const MAX_LEARNED_CONTENT_CHARS: usize = 2000;
pub const MAX_LEARNED_CONTEXT_CHARS: usize = 400;
/// Derived artifact names under a project's memory root (`memory://root`).
pub const MEMORY_SUMMARY_FILE: &str = "memory_summary.md";
/// Longest record id: `lower(hex(randomblob(16)))`.
const RECORD_ID_LEN: usize = 32;
/// Columns selected by every record read, in [`row_to_record`] order.
pub const RECORD_COLUMNS: &str = "id, scope, cwd, session_id, body, context, origin, actor, \
                                  source, created_at, updated_at, access_count, last_accessed_at, \
                                  confidence, ttl_secs, consolidated_into";

const MEMORIES_V2_TABLE_DDL: &str = "
	CREATE TABLE memories (
		id TEXT PRIMARY KEY,
		scope TEXT NOT NULL CHECK (scope IN ('global', 'project', 'session')),
		cwd TEXT,
		session_id TEXT,
		body TEXT NOT NULL,
		context TEXT,
		origin TEXT NOT NULL CHECK (origin IN ('asserted', 'inferred')),
		actor TEXT,
		source TEXT,
		created_at INTEGER NOT NULL,
		updated_at INTEGER NOT NULL,
		dedupe_key TEXT,
		access_count INTEGER NOT NULL DEFAULT 0 CHECK (access_count >= 0),
		last_accessed_at INTEGER,
		confidence REAL NOT NULL DEFAULT 1.0 CHECK (confidence >= 0.0 AND confidence <= 1.0),
		ttl_secs INTEGER CHECK (ttl_secs IS NULL OR ttl_secs >= 0),
		consolidated_into TEXT REFERENCES memories (id) ON DELETE SET NULL,
		CHECK (
			(scope = 'global' AND cwd IS NULL AND session_id IS NULL)
			OR (scope = 'project' AND cwd IS NOT NULL AND length(cwd) > 0 AND session_id IS NULL)
			OR (scope = 'session' AND cwd IS NULL AND session_id IS NOT NULL AND length(session_id) > 0)
		),
		CHECK (consolidated_into IS NULL OR consolidated_into != id)
	);
";

const MEMORIES_V2_AUX_DDL: &str = "
	CREATE UNIQUE INDEX IF NOT EXISTS memories_dedupe
		ON memories (dedupe_key) WHERE dedupe_key IS NOT NULL;
	CREATE INDEX IF NOT EXISTS memories_scope_updated
		ON memories (scope, cwd, session_id, updated_at DESC);
	CREATE INDEX IF NOT EXISTS memories_consolidated
		ON memories (consolidated_into) WHERE consolidated_into IS NOT NULL;

	CREATE TABLE IF NOT EXISTS memory_meta (
		key TEXT PRIMARY KEY,
		value TEXT NOT NULL
	);
	CREATE TABLE IF NOT EXISTS memory_export_dirty (
		cwd TEXT PRIMARY KEY,
		dirty INTEGER NOT NULL DEFAULT 1,
		dirty_gen INTEGER NOT NULL DEFAULT 1
	);
";

const MEMORIES_FTS_DDL: &str = "
	CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
		body,
		context,
		content = 'memories',
		content_rowid = 'rowid',
		tokenize = 'unicode61'
	);

	CREATE TRIGGER IF NOT EXISTS memories_fts_ai AFTER INSERT ON memories BEGIN
		INSERT INTO memories_fts (rowid, body, context)
		VALUES (new.rowid, new.body, new.context);
	END;
	CREATE TRIGGER IF NOT EXISTS memories_fts_ad AFTER DELETE ON memories BEGIN
		INSERT INTO memories_fts (memories_fts, rowid, body, context)
		VALUES ('delete', old.rowid, old.body, old.context);
	END;
	CREATE TRIGGER IF NOT EXISTS memories_fts_au AFTER UPDATE OF body, context ON memories BEGIN
		INSERT INTO memories_fts (memories_fts, rowid, body, context)
		VALUES ('delete', old.rowid, old.body, old.context);
		INSERT INTO memories_fts (rowid, body, context)
		VALUES (new.rowid, new.body, new.context);
	END;
";

const MEMORY_EMBEDDINGS_DDL: &str = "
	CREATE TABLE IF NOT EXISTS memory_embeddings (
		memory_id TEXT NOT NULL REFERENCES memories (id) ON DELETE CASCADE,
		model TEXT NOT NULL,
		dim INTEGER NOT NULL CHECK (dim > 0),
		embedding BLOB NOT NULL,
		created_at INTEGER NOT NULL,
		PRIMARY KEY (memory_id, model)
	);
	CREATE INDEX IF NOT EXISTS memory_embeddings_model
		ON memory_embeddings (model);
";

/// Failure of one memory-store operation.
#[derive(Debug)]
pub enum MemoryStoreError {
	Sqlite(rusqlite::Error),
	Io(std::io::Error),
	Validation(String),
	NotFound(String),
	Conflict(String),
	Schema(String),
}

impl fmt::Display for MemoryStoreError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Sqlite(err) => write!(f, "memory store: {err}"),
			Self::Io(err) => write!(f, "memory store: {err}"),
			Self::Validation(err) => write!(f, "memory store: {err}"),
			Self::NotFound(err) => write!(f, "memory store: {err}"),
			Self::Conflict(err) => write!(f, "memory store conflict: {err}"),
			Self::Schema(err) => write!(f, "memory store schema: {err}"),
		}
	}
}

impl std::error::Error for MemoryStoreError {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Self::Sqlite(err) => Some(err),
			Self::Io(err) => Some(err),
			Self::Validation(_) | Self::NotFound(_) | Self::Conflict(_) | Self::Schema(_) => None,
		}
	}
}

impl From<rusqlite::Error> for MemoryStoreError {
	fn from(err: rusqlite::Error) -> Self {
		Self::Sqlite(err)
	}
}

impl From<std::io::Error> for MemoryStoreError {
	fn from(err: std::io::Error) -> Self {
		Self::Io(err)
	}
}

pub type MemoryResult<T> = std::result::Result<T, MemoryStoreError>;

/// Two-bank scope: the user bank maps to SQL `global` (no cwd), the project
/// bank maps to SQL `project` (row carries its canonical workspace path).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
	User,
	Project,
}

impl Scope {
	/// SQL `memories.scope` value (donor DDL vocabulary).
	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::User => "global",
			Self::Project => "project",
		}
	}

	/// Model/tool-facing bank label.
	#[must_use]
	pub fn label(self) -> &'static str {
		match self {
			Self::User => "user",
			Self::Project => "project",
		}
	}

	#[must_use]
	pub fn parse(raw: &str) -> Option<Self> {
		match raw {
			"global" | "user" => Some(Self::User),
			"project" => Some(Self::Project),
			_ => None,
		}
	}
}

/// How the record came to be asserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
	Asserted,
	Inferred,
}

impl Origin {
	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Asserted => "asserted",
			Self::Inferred => "inferred",
		}
	}

	#[must_use]
	pub fn parse(raw: &str) -> Option<Self> {
		match raw {
			"asserted" => Some(Self::Asserted),
			"inferred" => Some(Self::Inferred),
			_ => None,
		}
	}
}

/// One durable memory row.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryRecord {
	pub id:                String,
	pub scope:             Scope,
	pub cwd:               Option<String>,
	pub body:              String,
	pub context:           Option<String>,
	pub origin:            Origin,
	pub actor:             Option<String>,
	pub source:            Option<String>,
	pub created_at:        i64,
	pub updated_at:        i64,
	pub access_count:      u64,
	pub last_accessed_at:  Option<i64>,
	pub confidence:        f64,
	pub consolidated_into: Option<String>,
}

/// One `add` request.
#[derive(Debug, Clone)]
pub struct AddInput<'a> {
	pub scope:   Scope,
	pub cwd:     Option<&'a str>,
	pub body:    &'a str,
	pub context: Option<&'a str>,
	pub origin:  Origin,
	pub actor:   Option<&'a str>,
	pub source:  Option<&'a str>,
	/// When true, an identical `(scope, cwd, body, context)` record is
	/// touched instead of duplicated.
	pub dedupe:  bool,
}

/// One connection per agent directory, guarded by a mutex (matching the
/// donor's process-local path lock so concurrent opens/ops serialize).
pub struct MemoryStore {
	path:       PathBuf,
	connection: Mutex<Connection>,
}

impl MemoryStore {
	/// `<agent dir>/memory.db`.
	#[must_use]
	pub fn database_path(agent_dir: &Path) -> PathBuf {
		agent_dir.join(MEMORY_DB_FILE)
	}

	/// Open (creating or upgrading the schema if needed) the store.
	pub fn open(agent_dir: &Path) -> MemoryResult<Self> {
		Self::open_at(Self::database_path(agent_dir))
	}

	/// Open a store at an explicit path.
	pub fn open_at(path: impl Into<PathBuf>) -> MemoryResult<Self> {
		let path = path.into();
		if path.as_os_str().is_empty() {
			return Err(MemoryStoreError::Validation(
				"memory store path must not be empty".to_string(),
			));
		}
		let parent = path
			.parent()
			.filter(|parent| !parent.as_os_str().is_empty());
		let file_name = path
			.file_name()
			.ok_or_else(|| {
				MemoryStoreError::Validation("memory store path has no file name".to_string())
			})?
			.to_os_string();
		let parent = match parent {
			Some(parent) => {
				fs::create_dir_all(parent)?;
				fs::canonicalize(parent)?
			},
			None => fs::canonicalize(".")?,
		};
		let path = parent.join(file_name);
		with_path_lock(&path, || {
			let mut connection = Connection::open(&path)?;
			connection.busy_timeout(std::time::Duration::from_secs(5))?;
			let journal_mode: String =
				connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
			if !journal_mode.eq_ignore_ascii_case("wal") {
				return Err(MemoryStoreError::Schema(format!(
					"memory store journal mode is {journal_mode}, expected wal"
				)));
			}
			connection.pragma_update(None, "synchronous", "FULL")?;
			connection.pragma_update(None, "foreign_keys", "ON")?;
			// Incremental auto-vacuum: deleted rows (TTL cleanup) release
			// pages in bounded steps instead of a full-file VACUUM.
			connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
			initialize(&mut connection)?;
			// Existing databases keep their creation-time vacuum mode;
			// the pragma above is a no-op for them, so rebuild once
			// when the mode is not yet incremental.
			let auto_vacuum: i64 = connection.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
			if auto_vacuum != 2 {
				connection.execute_batch("VACUUM")?;
			}
			// Reclaim expired inferred rows in bounded batches on open.
			cleanup_expired_connection(&mut connection, TTL_CLEANUP_BATCH)?;
			Ok(Self { path: path.clone(), connection: Mutex::new(connection) })
		})
	}

	/// In-memory store with the same schema, for tests.
	pub fn open_in_memory() -> MemoryResult<Self> {
		let mut connection = Connection::open_in_memory()?;
		connection.busy_timeout(std::time::Duration::from_secs(5))?;
		connection.pragma_update(None, "foreign_keys", "ON")?;
		initialize(&mut connection)?;
		Ok(Self { path: PathBuf::from(":memory:"), connection: Mutex::new(connection) })
	}

	#[must_use]
	pub fn path(&self) -> &Path {
		&self.path
	}

	fn lock(&self) -> MutexGuard<'_, Connection> {
		self
			.connection
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	/// Insert a record, or touch the existing record with the same dedupe key.
	pub fn add(&self, input: &AddInput<'_>) -> MemoryResult<MemoryRecord> {
		let body = normalize_learned_text(input.body, MAX_LEARNED_CONTENT_CHARS);
		if body.is_empty() {
			return Err(MemoryStoreError::Validation(
				"memory body is empty after sanitization".to_string(),
			));
		}
		let context = input
			.context
			.map(|context| normalize_learned_text(context, MAX_LEARNED_CONTEXT_CHARS))
			.filter(|context| !context.is_empty());
		let cwd = normalize_scope(input.scope, input.cwd)?;
		let actor = clean_optional(input.actor);
		let source = clean_optional(input.source);
		let dedupe_key = input
			.dedupe
			.then(|| record_dedupe_key(input.scope, cwd.as_deref(), &body, context.as_deref()));
		with_path_lock(&self.path, || {
			let mut guard = self.lock();
			let transaction = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
			if let Some(key) = dedupe_key.as_deref()
				&& let Some(id) = transaction
					.query_row("SELECT id FROM memories WHERE dedupe_key = ?1", params![key], |row| {
						row.get::<_, String>(0)
					})
					.optional()?
			{
				let updated_at = next_timestamp(&transaction)?;
				transaction.execute(
					"UPDATE memories SET updated_at = ?1, consolidated_into = NULL WHERE id = ?2",
					params![updated_at, id],
				)?;
				let record = load_record(&transaction, &id)?
					.ok_or_else(|| MemoryStoreError::NotFound("memory record not found".to_string()))?;
				transaction.commit()?;
				return Ok(record);
			}
			let updated_at = next_timestamp(&transaction)?;
			let id: String = transaction.query_row(
				"INSERT INTO memories (id, scope, cwd, session_id, body, context, origin, actor, \
				 source, created_at, updated_at, dedupe_key) VALUES (lower(hex(randomblob(16))), ?1, \
				 ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) RETURNING id",
				params![
					input.scope.as_str(),
					cwd,
					body,
					context,
					input.origin.as_str(),
					actor,
					source,
					updated_at,
					updated_at,
					dedupe_key,
				],
				|row| row.get(0),
			)?;
			let record = load_record(&transaction, &id)?
				.ok_or_else(|| MemoryStoreError::NotFound("memory record not found".to_string()))?;
			transaction.commit()?;
			Ok(record)
		})
	}

	/// Bounded lexical recall over the user bank plus the project bank of
	/// `cwd` (user only when `cwd` is absent). Other projects' rows never
	/// enter the candidate window.
	pub fn recall(
		&self,
		query: &str,
		cwd: Option<&str>,
		limit: Option<usize>,
	) -> MemoryResult<Vec<MemoryRecord>> {
		let tokens = query_tokens(query);
		if tokens.is_empty() {
			return Ok(Vec::new());
		}
		let limit = limit
			.unwrap_or(DEFAULT_RECALL_LIMIT)
			.clamp(1, MAX_RECALL_LIMIT);
		let (clause, mut values) = filter_clause(cwd);
		let now = now_seconds();
		values.insert(0, Value::Text(fts_query(&tokens)));
		values.push(Value::Integer(now));
		// Read-only recall: a DEFERRED transaction takes no write lock and
		// no longer bumps `access_count`/`last_accessed_at`, so recall cannot
		// block writers or mutate the memory bank.
		let mut connection = self.lock();
		let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
		let sql = format!(
			"WITH hits AS ( SELECT rowid, bm25(memories_fts) AS rank FROM memories_fts WHERE \
			 memories_fts MATCH ? ) SELECT {RECORD_COLUMNS} FROM memories JOIN hits ON hits.rowid = \
			 memories.rowid WHERE {clause} AND consolidated_into IS NULL AND (ttl_secs IS NULL OR \
			 created_at + ttl_secs > ? OR origin = 'asserted') ORDER BY hits.rank ASC, updated_at \
			 DESC, memories.rowid ASC LIMIT {limit}"
		);
		let mut records = Vec::new();
		{
			let mut statement = transaction.prepare(&sql)?;
			let rows = statement.query_map(params_from_iter(values.iter()), row_to_record)?;
			for row in rows {
				records.push(row?);
			}
		}
		transaction.commit()?;
		Ok(records)
	}

	/// Delete expired inferred records (TTL elapsed; asserted records never
	/// expire) in bounded transactions of at most `batch_size` rows, then
	/// reclaim free pages incrementally. Returns the number of rows deleted.
	pub fn cleanup_expired(&self, batch_size: usize) -> MemoryResult<usize> {
		if batch_size == 0 {
			return Err(MemoryStoreError::Validation(
				"cleanup batch size must be greater than zero".to_string(),
			));
		}
		with_path_lock(&self.path, || {
			let mut connection = self.lock();
			cleanup_expired_connection(&mut connection, batch_size)
		})
	}

	/// Bounded most-recent index lines for the turn context (reviewer
	/// F3): one line per visible record, newest first, capped in bytes
	/// by `max_bytes`. Empty store yields empty text.
	pub fn recent_index(&self, cwd: Option<&str>, max_bytes: usize) -> MemoryResult<String> {
		let (clause, values) = filter_clause(cwd);
		let now = now_seconds();
		let connection = self.lock();
		let sql = format!(
			"SELECT {RECORD_COLUMNS} FROM memories WHERE {clause} AND consolidated_into IS NULL AND \
			 (ttl_secs IS NULL OR created_at + ttl_secs > ? OR origin = 'asserted') ORDER BY \
			 updated_at DESC, rowid DESC LIMIT 64"
		);
		let mut params: Vec<Value> = values;
		params.push(Value::Integer(now));
		let mut statement = connection.prepare(&sql)?;
		let rows = statement.query_map(params_from_iter(params.iter()), row_to_record)?;
		let mut out = String::new();
		for row in rows {
			let record = row?;
			let sep = usize::from(!out.is_empty());
			let budget = max_bytes.saturating_sub(out.len().saturating_add(sep));
			if budget == 0 {
				break;
			}
			let mut line = format!("[{}] {}", record.id, record.body.replace('\n', " "));
			// Char-boundary safe truncate: a
			// multi-byte body cut mid-character panicked every turn.
			// Shared engine primitive.
			if line.len() > budget {
				let cut = aragent_engine::floor_char_boundary(&line, budget);
				line.truncate(cut);
			}
			if sep == 1 {
				out.push('\n');
			}
			out.push_str(&line);
			if out.len() >= max_bytes {
				break;
			}
		}
		Ok(out)
	}

	/// Read one record visible in the caller's project bank (user rows are
	/// visible everywhere; project rows only under their own cwd).
	pub fn get_visible(&self, id: &str, cwd: Option<&str>) -> MemoryResult<MemoryRecord> {
		let id = normalize_record_id(id)?;
		let connection = self.lock();
		let record = load_record(&connection, &id)?
			.ok_or_else(|| MemoryStoreError::NotFound("memory record not found".to_string()))?;
		ensure_visible(&record, cwd)?;
		Ok(record)
	}

	/// Replace a visible record's body (dedupe identity follows the body).
	pub fn update_visible(
		&self,
		id: &str,
		cwd: Option<&str>,
		body: &str,
	) -> MemoryResult<MemoryRecord> {
		let id = normalize_record_id(id)?;
		let body = normalize_learned_text(body, MAX_LEARNED_CONTENT_CHARS);
		if body.is_empty() {
			return Err(MemoryStoreError::Validation(
				"memory body is empty after sanitization".to_string(),
			));
		}
		with_path_lock(&self.path, || {
			let mut guard = self.lock();
			let transaction = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
			let current = load_record(&transaction, &id)?
				.ok_or_else(|| MemoryStoreError::NotFound("memory record not found".to_string()))?;
			ensure_visible(&current, cwd)?;
			let dedupe_key = record_dedupe_key(
				current.scope,
				current.cwd.as_deref(),
				&body,
				current.context.as_deref(),
			);
			let collision: Option<String> = transaction
				.query_row(
					"SELECT id FROM memories WHERE dedupe_key = ?1 AND id != ?2",
					params![dedupe_key, id],
					|row| row.get(0),
				)
				.optional()?;
			if collision.is_some() {
				return Err(MemoryStoreError::Conflict(
					"record with this body already exists in the same bank".to_string(),
				));
			}
			let updated_at = next_timestamp(&transaction)?;
			transaction.execute(
				"UPDATE memories SET body = ?1, dedupe_key = ?2, updated_at = ?3 WHERE id = ?4",
				params![body, dedupe_key, updated_at, id],
			)?;
			transaction.execute("DELETE FROM memory_embeddings WHERE memory_id = ?1", params![id])?;
			let record = load_record(&transaction, &id)?
				.ok_or_else(|| MemoryStoreError::NotFound("memory record not found".to_string()))?;
			transaction.commit()?;
			Ok(record)
		})
	}

	/// Delete one visible record.
	pub fn delete_visible(&self, id: &str, cwd: Option<&str>) -> MemoryResult<()> {
		let id = normalize_record_id(id)?;
		with_path_lock(&self.path, || {
			let mut guard = self.lock();
			let transaction = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
			let current = load_record(&transaction, &id)?
				.ok_or_else(|| MemoryStoreError::NotFound("memory record not found".to_string()))?;
			ensure_visible(&current, cwd)?;
			transaction.execute("DELETE FROM memory_embeddings WHERE memory_id = ?1", params![id])?;
			transaction.execute("DELETE FROM memories WHERE id = ?1", params![id])?;
			transaction.commit()?;
			Ok(())
		})
	}

	/// Set one visible record's confidence in `0.0..=1.0`.
	pub fn set_confidence_visible(
		&self,
		id: &str,
		cwd: Option<&str>,
		confidence: f64,
	) -> MemoryResult<()> {
		let id = normalize_record_id(id)?;
		if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
			return Err(MemoryStoreError::Validation(
				"confidence must be a finite value in 0.0..=1.0".to_string(),
			));
		}
		with_path_lock(&self.path, || {
			let guard = self.lock();
			let current = load_record(&guard, &id)?
				.ok_or_else(|| MemoryStoreError::NotFound("memory record not found".to_string()))?;
			ensure_visible(&current, cwd)?;
			let changed =
				guard.execute("UPDATE memories SET confidence = ?1 WHERE id = ?2", params![
					Value::Real(confidence),
					id
				])?;
			if changed == 0 {
				return Err(MemoryStoreError::NotFound("memory record not found".to_string()));
			}
			Ok(())
		})
	}

	/// Mark a visible duplicate as consolidated into another visible record in
	/// the same bank (`(scope, cwd)` must match).
	pub fn set_consolidated_into_visible(
		&self,
		id: &str,
		cwd: Option<&str>,
		canonical: Option<&str>,
	) -> MemoryResult<()> {
		let id = normalize_record_id(id)?;
		let canonical = canonical.map(normalize_record_id).transpose()?;
		if canonical.as_deref() == Some(id.as_str()) {
			return Err(MemoryStoreError::Validation(
				"a record cannot be consolidated into itself".to_string(),
			));
		}
		with_path_lock(&self.path, || {
			let mut guard = self.lock();
			let transaction = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
			let source = load_record(&transaction, &id)?
				.ok_or_else(|| MemoryStoreError::NotFound("memory record not found".to_string()))?;
			ensure_visible(&source, cwd)?;
			if let Some(canonical_id) = canonical.as_deref() {
				let target = load_record(&transaction, canonical_id)?.ok_or_else(|| {
					MemoryStoreError::NotFound("consolidation target not found".to_string())
				})?;
				ensure_visible(&target, cwd)?;
				if source.scope != target.scope || source.cwd != target.cwd {
					return Err(MemoryStoreError::Validation(
						"consolidation target must share the same bank".to_string(),
					));
				}
			}
			let changed = transaction
				.execute("UPDATE memories SET consolidated_into = ?1 WHERE id = ?2", params![
					canonical, id
				])?;
			if changed == 0 {
				return Err(MemoryStoreError::NotFound("memory record not found".to_string()));
			}
			transaction.commit()?;
			Ok(())
		})
	}
}

impl Drop for MemoryStore {
	fn drop(&mut self) {
		if self.path == Path::new(":memory:") {
			return;
		}
		let connection = self
			.connection
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		// Close hygiene: fold the WAL back into the main database and
		// truncate it so an idle store does not retain a separate wal file.
		// `wal_checkpoint` returns a status row; query_row consumes it.
		let _ = connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
	}
}

/// Maximum rows deleted per TTL cleanup transaction on open.
const TTL_CLEANUP_BATCH: usize = 256;

/// Delete expired inferred memories in bounded batches (`origin = 'inferred'`
/// with an elapsed TTL); asserted rows are exempt from TTL expiry. Each batch
/// commits independently so a large cleanup never holds one long write lock.
fn cleanup_expired_connection(
	connection: &mut Connection,
	batch_size: usize,
) -> MemoryResult<usize> {
	let now = now_seconds();
	let mut removed = 0usize;
	loop {
		let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
		let ids: Vec<String> = {
			let mut statement = transaction.prepare(
				"SELECT id FROM memories WHERE origin = 'inferred' AND ttl_secs IS NOT NULL AND \
				 created_at + ttl_secs <= ?1 LIMIT ?2",
			)?;
			let rows = statement
				.query_map(params![now, i64::try_from(batch_size).unwrap_or(i64::MAX)], |row| {
					row.get::<_, String>(0)
				})?;
			let mut ids = Vec::new();
			for row in rows {
				ids.push(row?);
			}
			ids
		};
		if ids.is_empty() {
			transaction.commit()?;
			break;
		}
		let batch = ids.len();
		for id in &ids {
			// Embedding rows follow the memories row via ON DELETE CASCADE.
			transaction.execute("DELETE FROM memories WHERE id = ?1", params![id])?;
		}
		transaction.commit()?;
		removed = removed.saturating_add(batch);
		if batch < batch_size {
			break;
		}
	}
	if removed > 0 {
		let _ = connection.query_row("PRAGMA incremental_vacuum(64)", [], |_| Ok(()));
	}
	Ok(removed)
}

/// Process-local per-path lock serializing opens/mutations of one database.
static WRITE_CHAINS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
	LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
	mutex
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn with_path_lock<T>(path: &Path, op: impl FnOnce() -> MemoryResult<T>) -> MemoryResult<T> {
	if path == Path::new(":memory:") {
		return op();
	}
	let arc = {
		let mut chains = lock_unpoisoned(&WRITE_CHAINS);
		chains.entry(path.to_path_buf()).or_default().clone()
	};
	let guard = lock_unpoisoned(&arc);
	let out = op();
	drop(guard);
	{
		let mut chains = lock_unpoisoned(&WRITE_CHAINS);
		if Arc::strong_count(&arc) == 2 {
			chains.remove(path);
		}
	}
	out
}

fn initialize(connection: &mut Connection) -> MemoryResult<()> {
	let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
	let version: i64 = transaction.query_row("PRAGMA user_version", [], |row| row.get(0))?;
	match version {
		0 => {
			let existing: i64 = transaction.query_row(
				"SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('memories', \
				 'memory_meta', 'memories_fts', 'memory_embeddings')",
				[],
				|row| row.get(0),
			)?;
			if existing != 0 {
				return Err(MemoryStoreError::Schema(
					"memory tables exist without a schema version; refusing to recreate them"
						.to_string(),
				));
			}
			transaction.execute_batch(MEMORIES_V2_TABLE_DDL)?;
			transaction.execute_batch(MEMORIES_V2_AUX_DDL)?;
			ensure_export_dirty_gen(&transaction)?;
			transaction.execute_batch(MEMORIES_FTS_DDL)?;
			transaction.execute_batch(MEMORY_EMBEDDINGS_DDL)?;
			transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
		},
		1 => migrate_v1_to_v2(&transaction)?,
		SCHEMA_VERSION => {
			let memories: i64 = transaction.query_row(
				"SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'memories'",
				[],
				|row| row.get(0),
			)?;
			if memories == 0 {
				return Err(MemoryStoreError::Schema(
					"database records the memory schema version but has no memories table".to_string(),
				));
			}
			repair_v2_aux(&transaction)?;
		},
		version if version > SCHEMA_VERSION => {
			return Err(MemoryStoreError::Schema(format!(
				"database version {version} is newer than supported {SCHEMA_VERSION}"
			)));
		},
		version => {
			return Err(MemoryStoreError::Schema(format!(
				"database version {version} is older than supported {SCHEMA_VERSION}"
			)));
		},
	}
	transaction.commit()?;
	Ok(())
}

/// Transactional v1 -> v2 upgrade (rows keep ids/text/timestamps/dedupe keys;
/// the FTS index is rebuilt after the copy).
fn migrate_v1_to_v2(transaction: &Connection) -> MemoryResult<()> {
	let memories: i64 = transaction.query_row(
		"SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'memories'",
		[],
		|row| row.get(0),
	)?;
	if memories == 0 {
		return Err(MemoryStoreError::Schema(
			"database records schema v1 but has no memories table".to_string(),
		));
	}
	transaction.execute_batch("ALTER TABLE memories RENAME TO memories_v1;")?;
	transaction.execute_batch(MEMORIES_V2_TABLE_DDL)?;
	transaction.execute(
		"INSERT INTO memories (id, scope, cwd, session_id, body, context, origin, actor, source, \
		 created_at, updated_at, dedupe_key) SELECT id, scope, cwd, NULL, body, context, origin, \
		 actor, source, created_at, updated_at, dedupe_key FROM memories_v1",
		[],
	)?;
	transaction.execute_batch("DROP TABLE memories_v1;")?;
	transaction.execute_batch(MEMORIES_V2_AUX_DDL)?;
	ensure_export_dirty_gen(transaction)?;
	transaction.execute_batch(MEMORIES_FTS_DDL)?;
	transaction.execute_batch(MEMORY_EMBEDDINGS_DDL)?;
	transaction.execute_batch("INSERT INTO memories_fts (memories_fts) VALUES ('rebuild');")?;
	transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
	Ok(())
}

/// Recreate additive v2 indexes/tables/triggers if a hand-edited database
/// missing them still claims v2. The FTS index is rebuilt only when the
/// virtual table was actually absent.
fn repair_v2_aux(transaction: &Connection) -> MemoryResult<()> {
	let fts_existed: i64 = transaction.query_row(
		"SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'memories_fts'",
		[],
		|row| row.get(0),
	)?;
	transaction.execute_batch(MEMORIES_V2_AUX_DDL)?;
	ensure_export_dirty_gen(transaction)?;
	transaction.execute_batch(MEMORIES_FTS_DDL)?;
	transaction.execute_batch(MEMORY_EMBEDDINGS_DDL)?;
	if fts_existed == 0 {
		transaction.execute_batch("INSERT INTO memories_fts (memories_fts) VALUES ('rebuild');")?;
	}
	Ok(())
}

fn ensure_export_dirty_gen(connection: &Connection) -> MemoryResult<()> {
	let columns = {
		let mut statement = connection.prepare("PRAGMA table_info(memory_export_dirty)")?;
		let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
		let mut columns = Vec::new();
		for row in rows {
			columns.push(row?);
		}
		columns
	};
	if !columns.iter().any(|name| name.as_str() == "dirty_gen") {
		connection.execute_batch(
			"ALTER TABLE memory_export_dirty ADD COLUMN dirty_gen INTEGER NOT NULL DEFAULT 1",
		)?;
	}
	if !columns.iter().any(|name| name.as_str() == "dirty") {
		connection.execute_batch(
			"ALTER TABLE memory_export_dirty ADD COLUMN dirty INTEGER NOT NULL DEFAULT 1",
		)?;
	}
	Ok(())
}

fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryRecord> {
	let id: String = row.get(0)?;
	let scope_raw: String = row.get(1)?;
	let scope = Scope::parse(&scope_raw).ok_or_else(|| unusable_column(1, "scope"))?;
	let cwd: Option<String> = row.get(2)?;
	let _session_id: Option<String> = row.get(3)?;
	let raw_body: String = row.get(4)?;
	let body = normalize_learned_text(&raw_body, MAX_LEARNED_CONTENT_CHARS);
	let raw_context: Option<String> = row.get(5)?;
	let context = raw_context
		.map(|context| normalize_learned_text(&context, MAX_LEARNED_CONTEXT_CHARS))
		.filter(|context| !context.is_empty());
	let origin_raw: String = row.get(6)?;
	let origin = Origin::parse(&origin_raw).ok_or_else(|| unusable_column(6, "origin"))?;
	let actor: Option<String> = row.get(7)?;
	let source: Option<String> = row.get(8)?;
	let created_at: i64 = row.get(9)?;
	let updated_at: i64 = row.get(10)?;
	let access_count: i64 = row.get(11)?;
	let last_accessed_at: Option<i64> = row.get(12)?;
	let confidence: f64 = row.get(13)?;
	let _ttl_secs: Option<i64> = row.get(14)?;
	let consolidated_into: Option<String> = row.get(15)?;
	Ok(MemoryRecord {
		id,
		scope,
		cwd,
		body,
		context,
		origin,
		actor,
		source,
		created_at,
		updated_at,
		access_count: u64::try_from(access_count).unwrap_or(0),
		last_accessed_at,
		confidence,
		consolidated_into,
	})
}

fn unusable_column(index: usize, name: &str) -> rusqlite::Error {
	rusqlite::Error::InvalidColumnType(index, name.to_string(), rusqlite::types::Type::Text)
}

fn load_record(connection: &Connection, id: &str) -> MemoryResult<Option<MemoryRecord>> {
	let sql = format!("SELECT {RECORD_COLUMNS} FROM memories WHERE id = ?1");
	Ok(connection
		.query_row(&sql, params![id], row_to_record)
		.optional()?)
}

fn normalize_scope(scope: Scope, cwd: Option<&str>) -> MemoryResult<Option<String>> {
	match scope {
		Scope::User => {
			if cwd.is_some_and(|value| !value.trim().is_empty()) {
				return Err(MemoryStoreError::Validation(
					"user memory must not carry a project cwd".to_string(),
				));
			}
			Ok(None)
		},
		Scope::Project => {
			let cwd = cwd
				.map(str::trim)
				.filter(|value| !value.is_empty())
				.ok_or_else(|| {
					MemoryStoreError::Validation("project memory requires a non-empty cwd".to_string())
				})?;
			Ok(Some(cwd.to_string()))
		},
	}
}

fn ensure_visible(record: &MemoryRecord, cwd: Option<&str>) -> MemoryResult<()> {
	match record.scope {
		Scope::User => Ok(()),
		Scope::Project => {
			let cwd = cwd.map(str::trim).filter(|value| !value.is_empty());
			if cwd.is_some() && cwd == record.cwd.as_deref() {
				Ok(())
			} else {
				Err(MemoryStoreError::NotFound("memory record not found".to_string()))
			}
		},
	}
}

/// Record ids are `lower(hex(randomblob(16)))`; case-insensitive on input.
#[must_use]
pub fn is_record_id(raw: &str) -> bool {
	let raw = raw.trim();
	raw.len() == RECORD_ID_LEN && raw.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn normalize_record_id(id: &str) -> MemoryResult<String> {
	let id = id.trim().to_ascii_lowercase();
	if !is_record_id(&id) {
		return Err(MemoryStoreError::NotFound("memory record not found".to_string()));
	}
	Ok(id)
}

/// SQL predicate plus positional parameters for user + caller project banks.
fn filter_clause(cwd: Option<&str>) -> (String, Vec<Value>) {
	let cwd = cwd.map(str::trim).filter(|value| !value.is_empty());
	match cwd {
		Some(cwd) => {
			("(scope = 'global' OR (scope = 'project' AND cwd = ?))".to_string(), vec![Value::Text(
				cwd.to_string(),
			)])
		},
		None => ("scope = 'global'".to_string(), Vec::new()),
	}
}

fn query_tokens(query: &str) -> Vec<String> {
	let mut tokens: Vec<String> = Vec::new();
	for token in query.split(|ch: char| !ch.is_alphanumeric()) {
		if token.is_empty() {
			continue;
		}
		let token = token.to_lowercase();
		if !tokens.contains(&token) {
			tokens.push(token);
		}
		if tokens.len() == 16 {
			break;
		}
	}
	tokens
}

/// All tokens are alphanumeric, so quoting plus a prefix wildcard is safe for
/// FTS5 `unicode61` prefix matching.
fn fts_query(tokens: &[String]) -> String {
	tokens
		.iter()
		.map(|token| format!("\"{token}\"*"))
		.collect::<Vec<_>>()
		.join(" OR ")
}

fn record_dedupe_key(scope: Scope, cwd: Option<&str>, body: &str, context: Option<&str>) -> String {
	let mut hasher = Sha256::new();
	hasher.update(scope.as_str().as_bytes());
	hasher.update([0x1f]);
	hasher.update(cwd.unwrap_or_default().as_bytes());
	hasher.update([0x1f]);
	hasher.update(body.as_bytes());
	hasher.update([0x1f]);
	hasher.update(context.unwrap_or_default().as_bytes());
	hasher
		.finalize()
		.iter()
		.map(|byte| format!("{byte:02x}"))
		.collect()
}

fn next_timestamp(connection: &Connection) -> rusqlite::Result<i64> {
	let max: i64 =
		connection
			.query_row("SELECT COALESCE(MAX(updated_at), 0) FROM memories", [], |row| row.get(0))?;
	Ok(now_seconds().max(max.saturating_add(1)))
}

fn now_seconds() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |duration| duration.as_secs() as i64)
}

fn clean_optional(value: Option<&str>) -> Option<String> {
	value
		.map(str::trim)
		.filter(|value| !value.is_empty())
		.map(str::to_string)
}

// ═══════════════════════════════════════════════════════════════════════════
// Text sanitization (donor `local_memory` normalize chain, without the
// process-global known-secrets registry)
// ═══════════════════════════════════════════════════════════════════════════

/// Strip prompt-injection vectors, then redact credential shapes, then bound
/// to `max_chars` (donor order).
pub fn normalize_learned_text(text: &str, max_chars: usize) -> String {
	bound_chars(redact_secrets(&neutralize_injection(text)).trim(), max_chars)
}

/// Remove control/format characters, angle brackets, backticks, and collapse
/// `~` runs; collapse whitespace to single spaces.
#[must_use]
pub fn neutralize_injection(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	for ch in text.chars() {
		if ch.is_control() || is_format_char(ch) {
			out.push(' ');
		} else if matches!(ch, '<' | '>' | '`') {
			continue;
		} else if ch == '~' {
			if !out.ends_with('~') {
				out.push('~');
			}
		} else {
			out.push(ch);
		}
	}
	out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_format_char(ch: char) -> bool {
	matches!(
		ch,
		'\u{00ad}'
			| '\u{0600}'..='\u{0605}'
			| '\u{061c}'
			| '\u{06dd}'
			| '\u{070f}'
			| '\u{08e2}'
			| '\u{180e}'
			| '\u{200b}'..='\u{200f}'
			| '\u{202a}'..='\u{202e}'
			| '\u{2060}'..='\u{2064}'
			| '\u{2066}'..='\u{206f}'
			| '\u{feff}'
			| '\u{fff9}'..='\u{fffb}'
			| '\u{110bd}'
			| '\u{1d173}'..='\u{1d17a}'
			| '\u{e0001}'
			| '\u{e0020}'..='\u{e007f}'
	)
}

// Secret-shape redaction lives in the engine (`aragent_engine::secrets`)
// so router errors, logs, memory text, and session export share one
// scanner; re-exported here for existing callers in this module.
pub use aragent_engine::secrets::redact_secrets;

fn bound_chars(text: &str, max_chars: usize) -> String {
	text.chars().take(max_chars).collect()
}

// ═══════════════════════════════════════════════════════════════════════════
// Engine MemoryPort implementation
// ═══════════════════════════════════════════════════════════════════════════

/// SQLite-backed [`MemoryPort`] bound to the host-owned agent dir
/// (`<agent_dir>/memory.db`, paths never come from tool arguments or guest
/// mounts). The store opens lazily on the first call and is reused for the
/// port's lifetime, so schema initialization/repair runs once instead of on
/// every operation; a failed open is not cached.
#[derive(Clone)]
pub struct SqliteMemoryPort {
	agent_dir: PathBuf,
	store:     Arc<Mutex<Option<Arc<MemoryStore>>>>,
}

impl fmt::Debug for SqliteMemoryPort {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("SqliteMemoryPort")
			.field("agent_dir", &self.agent_dir)
			.finish_non_exhaustive()
	}
}

impl SqliteMemoryPort {
	#[must_use]
	pub fn new(agent_dir: PathBuf) -> Self {
		Self { agent_dir, store: Arc::new(Mutex::new(None)) }
	}

	#[must_use]
	pub fn agent_dir(&self) -> &Path {
		&self.agent_dir
	}

	/// Open the store once per port and reuse it across calls: initial
	/// open, schema init/repair and every operation stay on the blocking
	/// pool (per-call opens stalled the 2-worker low-RAM async runtime).
	/// A failed open is not cached, so the next call retries with the same
	/// path derivation.
	fn open_store(&self) -> Result<Arc<MemoryStore>> {
		let mut slot = lock_unpoisoned(&self.store);
		if let Some(store) = slot.as_ref() {
			return Ok(Arc::clone(store));
		}
		let store = Arc::new(MemoryStore::open(&self.agent_dir).map_err(port_error)?);
		*slot = Some(Arc::clone(&store));
		Ok(store)
	}

	/// Runs one synchronous store operation on the blocking pool.
	async fn run_blocking<T, F>(&self, task: F) -> Result<T>
	where
		T: Send + 'static,
		F: FnOnce(&MemoryStore) -> Result<T> + Send + 'static,
	{
		let port = self.clone();
		tokio::task::spawn_blocking(move || {
			let store = port.open_store()?;
			task(&store)
		})
		.await
		.map_err(|_| ApiError::internal("memory worker task failed"))?
	}
}

fn port_error(error: MemoryStoreError) -> ApiError {
	match error {
		MemoryStoreError::Validation(message) => ApiError::invalid_request(message),
		MemoryStoreError::NotFound(_) => {
			ApiError::new(ErrorCode::NotFound, "memory record not found")
		},
		MemoryStoreError::Conflict(message) => ApiError::invalid_request(message),
		MemoryStoreError::Sqlite(_) | MemoryStoreError::Io(_) | MemoryStoreError::Schema(_) => {
			ApiError::internal("memory store is unavailable")
		},
	}
}

fn cwd_text(cwd: Option<&Path>) -> Option<String> {
	cwd.map(|path| path.to_string_lossy().trim().to_string())
		.filter(|value| !value.is_empty())
}

fn hit_scope(scope: Scope) -> String {
	scope.label().to_string()
}

fn record_to_hit(record: MemoryRecord) -> MemoryHit {
	MemoryHit {
		id:      record.id,
		body:    record.body,
		context: record.context,
		scope:   hit_scope(record.scope),
	}
}

fn format_reflect_hits(hits: &[MemoryHit]) -> String {
	if hits.is_empty() {
		return "No relevant information found to reflect on.".to_string();
	}
	let mut out = String::from("Based on recalled memories:\n");
	for hit in hits {
		out.push_str(&format!("\n- [{}] [{}] {}\n", hit.id, hit.scope, hit.body.replace('\n', " ")));
		if let Some(context) = &hit.context {
			out.push_str(&format!("  context: {}\n", context.replace('\n', " ")));
		}
	}
	out.trim_end().to_string()
}

#[async_trait]
impl MemoryPort for SqliteMemoryPort {
	async fn retain(
		&self,
		cwd: Option<&Path>,
		items: &[MemoryItem],
		cancel: CancelSignal,
	) -> Result<usize> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let cwd = cwd_text(cwd);
		let items: Vec<MemoryItem> = items.to_vec();
		self
			.run_blocking(move |store| {
				let mut stored = 0usize;
				for item in &items {
					let content = item.content.trim();
					if content.is_empty() {
						continue;
					}
					let context = item
						.context
						.as_deref()
						.map(str::trim)
						.filter(|c| !c.is_empty());
					let (scope, cwd_value) = match cwd.as_deref() {
						Some(cwd) => (Scope::Project, Some(cwd)),
						None => (Scope::User, None),
					};
					store
						.add(&AddInput {
							scope,
							cwd: cwd_value,
							body: content,
							context,
							origin: Origin::Inferred,
							actor: Some("agent"),
							source: Some("retain"),
							dedupe: true,
						})
						.map_err(port_error)?;
					stored += 1;
				}
				Ok(stored)
			})
			.await
	}

	async fn recall(
		&self,
		cwd: Option<&Path>,
		query: &str,
		cancel: CancelSignal,
	) -> Result<Vec<MemoryHit>> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let cwd = cwd_text(cwd);
		let query = query.to_string();
		self
			.run_blocking(move |store| {
				let records = store
					.recall(&query, cwd.as_deref(), Some(MAX_RECALL_LIMIT))
					.map_err(port_error)?;
				Ok(records.into_iter().map(record_to_hit).collect())
			})
			.await
	}

	async fn get(
		&self,
		cwd: Option<&Path>,
		id: &str,
		cancel: CancelSignal,
	) -> Result<Option<MemoryHit>> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let cwd = cwd_text(cwd);
		let id = id.to_string();
		self
			.run_blocking(move |store| match store.get_visible(&id, cwd.as_deref()) {
				Ok(record) => Ok(Some(record_to_hit(record))),
				Err(MemoryStoreError::NotFound(_)) => Ok(None),
				Err(error) => Err(port_error(error)),
			})
			.await
	}

	async fn reflect(
		&self,
		cwd: Option<&Path>,
		query: &str,
		context: Option<&str>,
		cancel: CancelSignal,
	) -> Result<String> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let combined = match context.map(str::trim).filter(|c| !c.is_empty()) {
			Some(extra) => format!("{}\n\nAdditional context:\n{extra}", query.trim()),
			None => query.trim().to_string(),
		};
		let cwd = cwd_text(cwd);
		self
			.run_blocking(move |store| {
				let records = store
					.recall(&combined, cwd.as_deref(), None)
					.map_err(port_error)?;
				let hits: Vec<MemoryHit> = records.into_iter().map(record_to_hit).collect();
				Ok(format_reflect_hits(&hits))
			})
			.await
	}

	async fn index(&self, cwd: Option<&Path>, cancel: CancelSignal) -> Result<String> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let cwd = cwd_text(cwd);
		self
			.run_blocking(move |store| {
				store
					.recent_index(cwd.as_deref(), MEMORY_INDEX_MAX_BYTES)
					.map_err(port_error)
			})
			.await
	}

	async fn memory_edit(
		&self,
		cwd: Option<&Path>,
		op: MemoryEditOp,
		id: &str,
		content: Option<&str>,
		importance: Option<f64>,
		replacement_id: Option<&str>,
		cancel: CancelSignal,
	) -> Result<String> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let cwd = cwd_text(cwd);
		let id = id.to_string();
		let content = content.map(str::to_string);
		let replacement_id = replacement_id.map(str::to_string);
		self
			.run_blocking(move |store| match op {
				MemoryEditOp::Update => {
					if content.is_none() && importance.is_none() {
						return Err(ApiError::invalid_request(
							"memory_edit update requires content or importance",
						));
					}
					if let Some(body) = content.as_deref() {
						store
							.update_visible(&id, cwd.as_deref(), body)
							.map_err(port_error)?;
					}
					if let Some(importance) = importance {
						if !importance.is_finite() {
							return Err(ApiError::invalid_request("importance must be a finite number"));
						}
						store
							.set_confidence_visible(&id, cwd.as_deref(), importance.clamp(0.0, 1.0))
							.map_err(port_error)?;
					}
					Ok(format!("Memory {id} updated."))
				},
				MemoryEditOp::Forget => {
					store
						.delete_visible(&id, cwd.as_deref())
						.map_err(port_error)?;
					Ok(format!("Memory {id} forgotten."))
				},
				MemoryEditOp::Invalidate => {
					let Some(replacement) = replacement_id
						.as_deref()
						.map(str::trim)
						.filter(|s| !s.is_empty())
					else {
						return Err(ApiError::invalid_request(
							"memory_edit invalidate requires replacement_id",
						));
					};
					store
						.set_consolidated_into_visible(&id, cwd.as_deref(), Some(replacement))
						.map_err(port_error)?;
					Ok(format!("Memory {id} invalidated (consolidated into {replacement})."))
				},
			})
			.await
	}
}

// ═══════════════════════════════════════════════════════════════════════════
// `memory://root` resolution (file-backed namespace only in this slice)
// ═══════════════════════════════════════════════════════════════════════════

/// `memory://root` file namespace under `<agent dir>/memories/<encoded cwd>`.
#[must_use]
pub fn memories_dir(agent_dir: &Path) -> PathBuf {
	agent_dir.join("memories")
}

/// `encodeProjectPath`: strip leading separators, replace `/`, `\`, `:` with
/// `-`, wrap in `--…--`.
#[must_use]
pub fn encode_project_path(cwd: &str) -> String {
	let trimmed = cwd.trim_start_matches(['/', '\\']);
	let encoded: String = trimmed
		.chars()
		.map(|ch| {
			if matches!(ch, '/' | '\\' | ':') {
				'-'
			} else {
				ch
			}
		})
		.collect();
	format!("--{encoded}--")
}

/// Per-project memory root.
#[must_use]
pub fn memory_root(agent_dir: &Path, cwd: &Path) -> PathBuf {
	memories_dir(agent_dir).join(encode_project_path(&cwd.to_string_lossy()))
}

/// Resolve a file-backed `memory://root` URI: bare `memory://root` maps to
/// `memory_summary.md`, `memory://root/<relative>` reads a contained file
/// under the per-project memory root. `memory://<id>` row rendering is host
/// `MemoryPort` territory and is not handled here.
pub fn resolve_memory_root(agent_dir: &Path, cwd: &Path, uri: &str) -> Result<String> {
	use crate::paths::{AbsPath, ContainedRoot};

	let not_found = || ApiError::new(ErrorCode::NotFound, "memory resource not found");
	let raw = uri.trim();
	let Some(rest) = raw.strip_prefix("memory://") else {
		return Err(not_found());
	};
	let rest = rest.trim_start_matches('/');
	let relative = if rest.is_empty() || rest == "root" || rest == "root/" {
		MEMORY_SUMMARY_FILE.to_string()
	} else if let Some(rel) = rest.strip_prefix("root/") {
		let rel = rel.trim_start_matches('/');
		if rel.is_empty() {
			MEMORY_SUMMARY_FILE.to_string()
		} else {
			rel.to_string()
		}
	} else {
		return Err(not_found());
	};
	let root = memory_root(agent_dir, cwd);
	let contained = ContainedRoot::new(&root).map_err(|_| not_found())?;
	let path = contained
		.resolve_existing(&relative, AbsPath::Reject)
		.map_err(|_| not_found())?;
	if !path.is_file() {
		return Err(not_found());
	}
	fs::read_to_string(&path).map_err(|_| ApiError::internal("cannot read memory resource"))
}

/// Optional memory context index for `SessionActor::build_context_blocks`
/// (`memory_index` param, capped by the engine's configured
/// `context.memory_index_bytes`): the per-project
/// `memory_summary.md` through [`resolve_memory_root`]. Empty/absent renders
/// as `None`; turn-level auto-recall injection stays a host turn-build
/// concern and is not wired here.
#[must_use]
pub fn memory_index(agent_dir: &Path, cwd: &Path) -> Option<String> {
	let text = resolve_memory_root(agent_dir, cwd, "memory://root").ok()?;
	let trimmed = text.trim();
	if trimmed.is_empty() {
		None
	} else {
		Some(trimmed.to_string())
	}
}

#[cfg(test)]
mod tests {
	use std::sync::atomic::{AtomicU32, Ordering};

	use aragent_engine::unique_id;

	use super::*;

	static COUNTER: AtomicU32 = AtomicU32::new(0);

	fn temp_dir() -> PathBuf {
		let unique = format!(
			"aragent-android-memory-{}-{}",
			std::process::id(),
			COUNTER.fetch_add(1, Ordering::Relaxed)
		);
		let dir = std::env::temp_dir().join(unique);
		fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	fn input<'a>(scope: Scope, cwd: Option<&'a str>, body: &'a str) -> AddInput<'a> {
		AddInput {
			scope,
			cwd,
			body,
			context: None,
			origin: Origin::Inferred,
			actor: Some("agent"),
			source: Some("test"),
			dedupe: true,
		}
	}

	#[test]
	fn schema_creates_all_fts_triggers_including_update() {
		let store = MemoryStore::open_in_memory().expect("memory store");
		let connection = store.lock();
		let triggers: Vec<String> = connection
			.prepare("SELECT name FROM sqlite_master WHERE type = 'trigger' ORDER BY name")
			.expect("prepare triggers")
			.query_map([], |row| row.get(0))
			.expect("query triggers")
			.map(|row| row.expect("trigger row"))
			.collect();
		assert!(triggers.contains(&"memories_fts_ai".to_string()), "triggers: {triggers:?}");
		assert!(triggers.contains(&"memories_fts_ad".to_string()), "triggers: {triggers:?}");
		assert!(
			triggers.contains(&"memories_fts_au".to_string()),
			"memories_fts_au must exist: {triggers:?}"
		);
		let sql: String = connection
			.query_row(
				"SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'memories_fts_au'",
				[],
				|row| row.get(0),
			)
			.expect("au trigger sql");
		assert!(sql.contains("AFTER UPDATE OF body, context ON memories"), "sql: {sql}");
		let fts: i64 = connection
			.query_row(
				"SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'memories_fts'",
				[],
				|row| row.get(0),
			)
			.expect("fts table");
		assert_eq!(fts, 1);
	}

	#[test]
	fn recall_does_not_write_access_stats() {
		// Recall is read-only now: any UPDATE (including a bump) would trip
		// the sabotage trigger, so a successful recall proves no write runs.
		let store = MemoryStore::open_in_memory().expect("memory store");
		let first = store
			.add(&input(Scope::User, None, "rocket launch window alpha"))
			.expect("add first");
		let second = store
			.add(&input(Scope::User, None, "rocket launch window beta"))
			.expect("add second");
		{
			let connection = store.lock();
			connection
				.execute_batch(
					"CREATE TRIGGER sabotage_update BEFORE UPDATE ON memories BEGIN SELECT \
					 RAISE(ABORT, 'sabotaged'); END;",
				)
				.expect("install sabotage trigger");
		}
		let hits = store
			.recall("rocket launch", None, Some(2))
			.expect("recall succeeds");
		assert_eq!(hits.len(), 2);
		let connection = store.lock();
		for record in [&first, &second] {
			let (count, last): (i64, Option<i64>) = connection
				.query_row(
					"SELECT access_count, last_accessed_at FROM memories WHERE id = ?1",
					params![record.id],
					|row| Ok((row.get(0)?, row.get(1)?)),
				)
				.expect("read access stats");
			assert_eq!(count, 0, "recall must not bump access_count for {}", record.id);
			assert_eq!(last, None, "recall must not stamp last_accessed_at for {}", record.id);
		}
	}

	#[test]
	fn cleanup_expired_deletes_inferred_in_batches_and_keeps_asserted() {
		let store = MemoryStore::open_in_memory().expect("memory store");
		let expired_a = store
			.add(&input(Scope::User, None, "expiring alpha note"))
			.expect("add a");
		let expired_b = store
			.add(&input(Scope::User, None, "expiring beta note"))
			.expect("add b");
		let asserted = store
			.add(&input(Scope::User, None, "expiring asserted note"))
			.expect("add asserted");
		let past = now_seconds() - 1_000;
		{
			let connection = store.lock();
			connection
				.execute(
					"UPDATE memories SET ttl_secs = 1, created_at = ?1 WHERE id IN (?2, ?3)",
					params![past, expired_a.id, expired_b.id],
				)
				.expect("expire inferred rows");
			connection
				.execute(
					"UPDATE memories SET ttl_secs = 1, created_at = ?1, origin = 'asserted' WHERE id = \
					 ?2",
					params![past, asserted.id],
				)
				.expect("asserted row with elapsed ttl");
		}
		// Batch size 1 forces two independent cleanup transactions.
		assert_eq!(store.cleanup_expired(1).expect("cleanup"), 2);
		// The read guard must drop before `recall` re-locks the
		// same connection mutex on this thread (self-deadlock).
		{
			let connection = store.lock();
			let remaining: i64 = connection
				.query_row("SELECT COUNT(*) FROM memories", [], |row| row.get(0))
				.expect("count rows");
			assert_eq!(remaining, 1, "only the asserted row survives");
			let id: String = connection
				.query_row("SELECT id FROM memories", [], |row| row.get(0))
				.expect("survivor id");
			assert_eq!(id, asserted.id);
		}
		assert!(
			store
				.recall("expiring asserted", None, None)
				.expect("recall asserted")
				.len() == 1
		);
		assert_eq!(
			store
				.cleanup_expired(0)
				.unwrap_err()
				.to_string()
				.contains("batch"),
			true
		);
	}

	#[test]
	fn close_checkpoints_and_truncates_wal() {
		let dir = std::env::temp_dir().join(format!("aragent-memory-{}", unique_id("t")));
		fs::create_dir_all(&dir).expect("temp dir");
		let path = dir.join("memory.db");
		let store = MemoryStore::open_at(&path).expect("open store");
		let auto_vacuum: i64 = store
			.lock()
			.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
			.expect("auto_vacuum");
		assert_eq!(auto_vacuum, 2, "INCREMENTAL auto_vacuum enabled on a fresh store");
		store
			.add(&input(Scope::User, None, "durable close note"))
			.expect("add");
		drop(store);
		let wal = dir.join("memory.db-wal");
		if wal.exists() {
			assert_eq!(fs::metadata(&wal).expect("wal meta").len(), 0, "WAL truncated on close");
		}
		let reopened = MemoryStore::open_at(&path).expect("reopen");
		assert_eq!(
			reopened
				.recall("durable", None, None)
				.expect("recall")
				.len(),
			1
		);
		drop(reopened);
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn update_trigger_keeps_fts_index_in_sync() {
		let store = MemoryStore::open_in_memory().expect("memory store");
		let record = store
			.add(&input(Scope::User, None, "alpha original body"))
			.expect("add");
		let hits = store.recall("original", None, None).expect("recall");
		assert_eq!(hits.len(), 1);
		store
			.update_visible(&record.id, None, "beta replacement body")
			.expect("update");
		let old_hits = store.recall("original", None, None).expect("recall old");
		assert!(old_hits.is_empty(), "stale FTS row survived update: {old_hits:?}");
		let new_hits = store.recall("replacement", None, None).expect("recall new");
		assert_eq!(new_hits.len(), 1);
		assert_eq!(new_hits[0].body, "beta replacement body");
	}

	#[test]
	fn scope_isolation_user_vs_project_and_cross_project() {
		let store = MemoryStore::open_in_memory().expect("memory store");
		let user = store
			.add(&input(Scope::User, None, "shared deployment preference alpha"))
			.expect("user row");
		let project_a = store
			.add(&input(Scope::Project, Some("/work/a"), "project alice alpha notes"))
			.expect("project a row");
		let project_b = store
			.add(&input(Scope::Project, Some("/work/b"), "project bob alpha notes"))
			.expect("project b row");

		let hits_a = store
			.recall("alpha", Some("/work/a"), None)
			.expect("recall a");
		let ids_a: Vec<&str> = hits_a.iter().map(|record| record.id.as_str()).collect();
		assert!(ids_a.contains(&user.id.as_str()), "user bank visible in project A");
		assert!(ids_a.contains(&project_a.id.as_str()), "project A row visible in project A");
		assert!(!ids_a.contains(&project_b.id.as_str()), "project B row must not leak into A");

		let hits_user_only = store.recall("alpha", None, None).expect("recall user only");
		let ids_user: Vec<&str> = hits_user_only
			.iter()
			.map(|record| record.id.as_str())
			.collect();
		assert_eq!(ids_user, vec![user.id.as_str()], "no cwd sees only the user bank");

		let hits_b = store
			.recall("alpha", Some("/work/b"), None)
			.expect("recall b");
		let ids_b: Vec<&str> = hits_b.iter().map(|record| record.id.as_str()).collect();
		assert!(ids_b.contains(&project_b.id.as_str()));
		assert!(!ids_b.contains(&project_a.id.as_str()));

		// A record from another project bank is not visible to edit/delete.
		let error = store
			.get_visible(&project_b.id, Some("/work/a"))
			.expect_err("cross-project read must fail");
		assert!(matches!(error, MemoryStoreError::NotFound(_)));
		let error = store
			.update_visible(&project_b.id, Some("/work/a"), "hijacked")
			.expect_err("cross-project update must fail");
		assert!(matches!(error, MemoryStoreError::NotFound(_)));
		let error = store
			.delete_visible(&project_b.id, Some("/work/a"))
			.expect_err("cross-project delete must fail");
		assert!(matches!(error, MemoryStoreError::NotFound(_)));
		// User-bank rows are editable from any project.
		store
			.update_visible(&user.id, Some("/work/a"), "shared deployment preference gamma")
			.expect("user row editable");
	}

	#[tokio::test]
	async fn memory_port_retain_recall_reflect_edit_roundtrip() {
		let dir = temp_dir();
		let port = SqliteMemoryPort::new(dir.clone());
		let cwd = dir.join("workspace");
		fs::create_dir_all(&cwd).expect("workspace dir");
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);

		let items = vec![MemoryItem {
			content: "The build uses cargo with locked dependencies".to_string(),
			context: Some("from build log".to_string()),
		}];
		let stored = port
			.retain(Some(&cwd), &items, cancel.clone())
			.await
			.expect("retain");
		assert_eq!(stored, 1);

		let hits = port
			.recall(Some(&cwd), "cargo", cancel.clone())
			.await
			.expect("recall");
		assert_eq!(hits.len(), 1);
		assert_eq!(hits[0].scope, "project");
		assert_eq!(hits[0].context.as_deref(), Some("from build log"));
		assert!(MemoryStore::database_path(&dir).is_file(), "db under agent dir");

		let reflected = port
			.reflect(Some(&cwd), "cargo dependencies", None, cancel.clone())
			.await
			.expect("reflect");
		assert!(reflected.contains("Based on recalled memories"), "reflect: {reflected}");
		assert!(reflected.contains(&hits[0].id), "reflect cites hit id: {reflected}");

		let updated = port
			.memory_edit(
				Some(&cwd),
				MemoryEditOp::Update,
				&hits[0].id,
				Some("The build uses cargo offline with vendored crates"),
				Some(0.5),
				None,
				cancel.clone(),
			)
			.await
			.expect("update");
		assert!(updated.contains("updated"));
		let hits = port
			.recall(Some(&cwd), "vendored", cancel.clone())
			.await
			.expect("recall updated");
		assert_eq!(hits.len(), 1);
		let cwd_string = cwd.to_string_lossy().into_owned();
		let record = MemoryStore::open(&dir)
			.expect("reopen")
			.get_visible(&hits[0].id, Some(cwd_string.as_str()))
			.expect("record");
		assert!((record.confidence - 0.5).abs() < f64::EPSILON);

		let forgotten = port
			.memory_edit(
				Some(&cwd),
				MemoryEditOp::Forget,
				&hits[0].id,
				None,
				None,
				None,
				cancel.clone(),
			)
			.await
			.expect("forget");
		assert!(forgotten.contains("forgotten"));
		let hits = port
			.recall(Some(&cwd), "vendored", cancel.clone())
			.await
			.expect("recall gone");
		assert!(hits.is_empty(), "forgotten row must leave recall: {hits:?}");

		// Cancel before start is reported as Cancelled.
		let (_tx, cancelled) = tokio::sync::watch::channel(true);
		let error = port
			.retain(Some(&cwd), &items, cancelled)
			.await
			.expect_err("cancelled retain");
		assert_eq!(error.code, ErrorCode::Cancelled);

		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn memory_url_handler_resolves_real_sqlite_port_record_and_missing_id() {
		use aragent_engine::{InternalUrl, InternalUrlContext, InternalUrlHandler, MemoryUrlHandler};

		let dir = temp_dir();
		let port = Arc::new(SqliteMemoryPort::new(dir.clone()));
		let cwd = dir.join("workspace");
		fs::create_dir_all(&cwd).expect("workspace dir");
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		let items = vec![MemoryItem {
			content: "The deploy script uses pinned toolchain versions".to_string(),
			context: Some("from release notes".to_string()),
		}];
		let stored = port
			.retain(Some(&cwd), &items, cancel.clone())
			.await
			.expect("retain");
		assert_eq!(stored, 1);
		let hits = port
			.recall(Some(&cwd), "toolchain", cancel.clone())
			.await
			.expect("recall");
		assert_eq!(hits.len(), 1);
		let id = hits[0].id.clone();

		let got = port
			.get(Some(&cwd), &id, cancel.clone())
			.await
			.expect("native get");
		assert_eq!(got.as_ref().map(|hit| hit.id.as_str()), Some(id.as_str()));

		let memory: Arc<dyn MemoryPort> = port.clone();
		let handler = MemoryUrlHandler::new(memory, Some(cwd.clone()));
		let context = InternalUrlContext::new("s1");
		let record = handler
			.resolve(
				&InternalUrl::parse(&format!("memory://{id}")).expect("parse id"),
				&context,
				cancel.clone(),
			)
			.await
			.expect("resolve record");
		assert!(record.content.contains(&format!("# Memory {id}")), "{}", record.content);
		assert!(record.content.contains("pinned toolchain versions"), "{}", record.content);
		assert!(record.content.contains("context: from release notes"), "{}", record.content);

		let missing = handler
			.resolve(
				&InternalUrl::parse("memory://ffffffffffffffffffffffffffffffff")
					.expect("parse missing"),
				&context,
				cancel.clone(),
			)
			.await
			.expect_err("missing record");
		assert_eq!(missing.code, ErrorCode::NotFound);
		assert_eq!(missing.message, "memory record not found: ffffffffffffffffffffffffffffffff");

		let other = dir.join("other-workspace");
		fs::create_dir_all(&other).expect("other dir");
		let hidden = port
			.get(Some(&other), &id, cancel.clone())
			.await
			.expect("get hidden");
		assert!(hidden.is_none(), "project record must not leak to another cwd");
		let other_memory: Arc<dyn MemoryPort> = port.clone();
		let other_handler = MemoryUrlHandler::new(other_memory, Some(other));
		let hidden_error = other_handler
			.resolve(
				&InternalUrl::parse(&format!("memory://{id}")).expect("parse id"),
				&context,
				cancel,
			)
			.await
			.expect_err("hidden record");
		assert_eq!(hidden_error.code, ErrorCode::NotFound);

		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn recent_index_keeps_separator_within_byte_budget() {
		let store = MemoryStore::open_in_memory().expect("memory store");
		store
			.add(&input(Scope::User, None, "alpha body one"))
			.expect("first");
		store
			.add(&input(Scope::User, None, "beta body two"))
			.expect("second");
		let max_bytes = 90;
		let out = store.recent_index(None, max_bytes).expect("recent index");
		assert!(out.len() <= max_bytes, "len {} > {max_bytes}: {out:?}", out.len());
		assert!(out.contains('\n'), "second line included: {out:?}");
	}

	#[test]
	fn memory_port_reuses_store_lazily_and_retries_failed_open() {
		let dir = temp_dir();
		let port = SqliteMemoryPort::new(dir.clone());
		assert!(
			!MemoryStore::database_path(&dir).exists(),
			"database must not be created before the first operation"
		);
		let first = port.open_store().expect("first open");
		assert!(MemoryStore::database_path(&dir).is_file(), "db created on demand");
		let second = port.open_store().expect("reused open");
		assert!(Arc::ptr_eq(&first, &second), "port must reuse its open store");
		drop(first);
		drop(second);

		// Failed opens are not cached: fixing the path lets the next call open.
		let blocked = dir.join("blocked");
		fs::write(&blocked, b"not a directory").expect("blocking file");
		let failing = SqliteMemoryPort::new(blocked.clone());
		let error = failing
			.open_store()
			.err()
			.expect("open must fail on a file path");
		assert_eq!(error.code, ErrorCode::Internal);
		fs::remove_file(&blocked).expect("remove blocking file");
		fs::create_dir_all(&blocked).expect("unblock dir");
		let recovered = failing.open_store().expect("retry after fixing path");
		assert!(
			Arc::ptr_eq(&recovered, &failing.open_store().expect("reused after retry")),
			"successful retry is cached"
		);
		let _ = fs::remove_dir_all(&dir);
	}

	#[test]
	fn memory_root_resolution_is_contained_and_defaults_to_summary() {
		let dir = temp_dir();
		let cwd = dir.join("workspace");
		fs::create_dir_all(&cwd).expect("workspace");
		let root = memory_root(&dir, &cwd);
		fs::create_dir_all(&root).expect("memory root");
		fs::write(root.join(MEMORY_SUMMARY_FILE), "summary body").expect("summary");
		fs::write(root.join("learned.md"), "lesson body").expect("learned");
		fs::write(dir.join("outside.txt"), "secret").expect("outside");
		assert_eq!(
			resolve_memory_root(&dir, &cwd, "memory://root").expect("default summary"),
			"summary body"
		);
		assert_eq!(
			resolve_memory_root(&dir, &cwd, "memory://root/learned.md").expect("relative"),
			"lesson body"
		);
		let error = resolve_memory_root(&dir, &cwd, "memory://root/../../outside.txt")
			.expect_err("escape must fail");
		assert_eq!(error.message, "memory resource not found");
		let error = resolve_memory_root(&dir, &cwd, "memory://abcdef0123456789abcdef0123456789")
			.expect_err("record namespace unresolved here");
		assert_eq!(error.message, "memory resource not found");
		assert_eq!(
			memory_index(&dir, &cwd).as_deref(),
			Some("summary body"),
			"memory index reads the summary artifact"
		);
		assert!(memory_index(&dir, &dir.join("other-workspace")).is_none());
		let _ = fs::remove_dir_all(&dir);
	}
}
