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
	time::{Duration, SystemTime, UNIX_EPOCH},
};

use aragent_engine::{
	ApiError, CancelSignal, EmbedKind, EmbeddingPort, ErrorCode, MemoryEditOp, MemoryHit,
	MemoryItem, MemoryPort, Result, UnavailableEmbeddingPort, is_cancelled, wait_cancelled,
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
/// Row cap for one hybrid recall's embedding load: above this the recall
/// falls back to lexical FTS5 instead of scanning unbounded vectors.
pub const MAX_EMBEDDING_ROWS: usize = 1024;
/// BLOB byte cap for one hybrid recall's embedding load (8 MiB).
pub const MAX_EMBEDDING_BLOB_BYTES: usize = 8 * 1024 * 1024;
/// Reciprocal-rank-fusion constant (standard `k = 60`).
pub const RRF_K: f64 = 60.0;
/// Soft absolute cosine floor for semantic candidates: scores below this
/// are noise (near-orthogonal vectors) and are dropped before RRF fusion.
pub const MIN_SEMANTIC_SCORE: f64 = 0.20;
/// Relative semantic floor as a fraction of the top semantic score: the
/// effective floor is `max(MIN_SEMANTIC_SCORE, MIN_SEMANTIC_RELATIVE_SCORE *
/// top)`.
pub const MIN_SEMANTIC_RELATIVE_SCORE: f64 = 0.25;
/// Bounded lazy backfill batch: at most this many visible records are
/// embedded per recall miss (hard ceiling 16).
pub const EMBED_BACKFILL_LIMIT: usize = 8;
/// Wall-clock budget for one lazy backfill embedding call. On expiry the
/// caller silently falls back to its lexical FTS result.
pub const EMBED_BACKFILL_BUDGET: Duration = Duration::from_secs(3);
/// Wall-clock budget for the best-effort single-record re-embed after a
/// content-changing `memory_edit(Update)`. On expiry or failure the edit
/// is kept and the record simply has no stored embedding.
pub const EMBED_EDIT_REEMBED_BUDGET: Duration = Duration::from_secs(3);
/// Character cap for one embedding input text.
pub(crate) const EMBED_INPUT_CHARS: usize = 4000;
/// Token cap for one FTS query tokenization.
const QUERY_TOKEN_LIMIT: usize = 16;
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

/// One decoded `memory_embeddings` row for a visible record.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredEmbedding {
	pub memory_id: String,
	pub vector:    Vec<f32>,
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
			// Read the creation-time vacuum mode BEFORE trying to set
			// INCREMENTAL: the pragma only takes effect on an empty
			// database before the first write — and switching to WAL
			// already writes page 1 — so the read, the pragma and the
			// schema probe must all run before `journal_mode=WAL`. The
			// pre-read decides whether a one-time VACUUM rebuild is
			// needed for an existing database below.
			let auto_vacuum_before: i64 =
				connection.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
			let table_count_before: i64 = connection.query_row(
				"SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
				[],
				|row| row.get(0),
			)?;
			// Incremental auto-vacuum: deleted rows (TTL cleanup) release
			// pages in bounded steps instead of a full-file VACUUM.
			connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
			let journal_mode: String =
				connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
			if !journal_mode.eq_ignore_ascii_case("wal") {
				return Err(MemoryStoreError::Schema(format!(
					"memory store journal mode is {journal_mode}, expected wal"
				)));
			}
			connection.pragma_update(None, "synchronous", "FULL")?;
			connection.pragma_update(None, "foreign_keys", "ON")?;
			initialize(&mut connection)?;
			// Existing non-empty databases keep their creation-time vacuum
			// mode (the pragma above is a no-op for them), so rebuild once
			// when still not incremental. Fresh/empty databases already
			// got INCREMENTAL before their tables were created (or were
			// just created empty) and skip the rebuild entirely.
			if auto_vacuum_before != 2 && table_count_before > 0 {
				let auto_vacuum_after: i64 =
					connection.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
				if auto_vacuum_after != 2 {
					match connection.execute_batch("VACUUM") {
						Ok(()) => {},
						// SQLITE_FULL: a rebuild needs roughly a
						// database-worth of free space; never fail
						// startup for it — the store stays usable in
						// its old vacuum mode and a later open retries.
						Err(error) if is_sqlite_full(&error) => {},
						Err(error) => return Err(MemoryStoreError::from(error)),
					}
				}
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
		// Read-only recall: a DEFERRED transaction takes no write lock and
		// no longer bumps `access_count`/`last_accessed_at`, so recall cannot
		// block writers or mutate the memory bank.
		let mut connection = self.lock();
		let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
		let records = recall_fts_in_txn(&transaction, &tokens, cwd, limit)?;
		transaction.commit()?;
		Ok(records)
	}

	/// Persist one L2-normalized embedding for `memory_id` under `model`.
	///
	/// Rejects empty, non-finite, or zero-norm vectors; stores `f32` little
	/// endian bytes in the existing `memory_embeddings` table (0 DDL). The
	/// vector must be computed by the caller outside any SQLite transaction;
	/// this method only opens one short write transaction for the row.
	pub fn put_embedding(&self, memory_id: &str, model: &str, vector: &[f32]) -> MemoryResult<()> {
		self.put_embedding_checked(memory_id, model, vector, None)
	}

	/// Like [`Self::put_embedding`] but skips the write when the current
	/// body no longer equals `expected_body`: a newer edit owns the
	/// embedding (and may already have invalidated or replaced it), so a
	/// vector computed from an older body must not be stored.
	pub(crate) fn put_embedding_if_body_unchanged(
		&self,
		memory_id: &str,
		model: &str,
		vector: &[f32],
		expected_body: &str,
	) -> MemoryResult<()> {
		self.put_embedding_checked(memory_id, model, vector, Some(expected_body))
	}

	fn put_embedding_checked(
		&self,
		memory_id: &str,
		model: &str,
		vector: &[f32],
		expected_body: Option<&str>,
	) -> MemoryResult<()> {
		let memory_id = normalize_record_id(memory_id)?;
		let model = model.trim();
		if model.is_empty() {
			return Err(MemoryStoreError::Validation("embedding model must not be empty".to_string()));
		}
		let normalized = normalize_embedding(vector)?;
		let dim = i64::try_from(normalized.len())
			.map_err(|_| MemoryStoreError::Validation("embedding dimension overflow".to_string()))?;
		let mut blob = Vec::with_capacity(normalized.len() * 4);
		for value in &normalized {
			blob.extend_from_slice(&value.to_le_bytes());
		}
		with_path_lock(&self.path, || {
			let mut guard = self.lock();
			let transaction = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
			let current_body: Option<String> = transaction
				.query_row("SELECT body FROM memories WHERE id = ?1", params![memory_id], |row| {
					row.get(0)
				})
				.optional()?;
			let Some(current_body) = current_body else {
				return Err(MemoryStoreError::NotFound("memory record not found".to_string()));
			};
			if let Some(expected) = expected_body
				&& current_body.as_str() != expected
			{
				return Ok(());
			}
			transaction.execute(
				"INSERT INTO memory_embeddings (memory_id, model, dim, embedding, created_at) VALUES \
				 (?1, ?2, ?3, ?4, ?5) ON CONFLICT(memory_id, model) DO UPDATE SET dim = excluded.dim, \
				 embedding = excluded.embedding, created_at = excluded.created_at",
				params![memory_id, model, dim, blob, now_seconds()],
			)?;
			transaction.commit()?;
			Ok(())
		})
	}

	/// Load embeddings for visible records under `model`.
	///
	/// Caps: at most [`MAX_EMBEDDING_ROWS`] rows and
	/// [`MAX_EMBEDDING_BLOB_BYTES`] BLOB bytes; `Ok(None)` signals the caps
	/// were exceeded so the caller falls back to lexical FTS5. Corrupt rows
	/// (wrong byte length, non-finite values) are skipped.
	pub fn load_visible_embeddings(
		&self,
		cwd: Option<&str>,
		model: &str,
	) -> MemoryResult<Option<Vec<StoredEmbedding>>> {
		let connection = self.lock();
		load_visible_embeddings_on(&connection, cwd, model)
	}

	/// Hybrid lexical + semantic recall inside one `DEFERRED` read
	/// transaction (never updates `access_count`).
	///
	/// Ranks FTS5 candidates and cosine similarity over visible
	/// `memory_embeddings` rows with reciprocal-rank fusion (`k = 60`).
	/// Falls back to the exact lexical [`Self::recall`] query when
	/// `query_embedding` is empty/non-finite, when no vectors are stored,
	/// or when [`Self::load_visible_embeddings`] hits its caps.
	pub fn recall_with_embedding(
		&self,
		query: &str,
		cwd: Option<&str>,
		limit: Option<usize>,
		query_embedding: &[f32],
		model: &str,
	) -> MemoryResult<Vec<MemoryRecord>> {
		let tokens = query_tokens(query);
		if tokens.is_empty() && query.trim().is_empty() {
			return Ok(Vec::new());
		}
		let limit = limit
			.unwrap_or(DEFAULT_RECALL_LIMIT)
			.clamp(1, MAX_RECALL_LIMIT);
		let model = model.trim();
		if query_embedding.is_empty()
			|| query_embedding.iter().any(|value| !value.is_finite())
			|| !embedding_norm_usable(query_embedding)
			|| model.is_empty()
		{
			return self.recall(query, cwd, Some(limit));
		}
		let mut connection = self.lock();
		let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
		let Some(embeddings) = load_visible_embeddings_on(&transaction, cwd, model)? else {
			// Over the load caps: graceful lexical fallback.
			let records = fts_or_empty(&transaction, &tokens, cwd, limit)?;
			transaction.commit()?;
			return Ok(records);
		};
		if embeddings.is_empty() {
			let records = fts_or_empty(&transaction, &tokens, cwd, limit)?;
			transaction.commit()?;
			return Ok(records);
		}
		let candidate_limit = limit.saturating_mul(4).clamp(64, MAX_EMBEDDING_ROWS);
		let fts_records = fts_or_empty(&transaction, &tokens, cwd, candidate_limit)?;
		let fts_ids: Vec<String> = fts_records.iter().map(|record| record.id.clone()).collect();
		// Semantic candidates: cosine at/above the soft floor only —
		// near-orthogonal/negative vectors are noise and must not enter
		// RRF. The NaN/zero-norm guard runs per stored vector (and
		// `cosine_similarity` itself yields `None` for non-finite scores).
		// Cosine desc with id asc for determinism.
		let mut scored: Vec<(String, f64)> = embeddings
			.iter()
			.filter_map(|entry| {
				if !embedding_norm_usable(&entry.vector) {
					return None;
				}
				let score = cosine_similarity(query_embedding, &entry.vector)?;
				(score.is_finite() && score >= MIN_SEMANTIC_SCORE)
					.then(|| (entry.memory_id.clone(), score))
			})
			.collect();
		scored.sort_by(|a, b| {
			b.1.partial_cmp(&a.1)
				.unwrap_or(std::cmp::Ordering::Equal)
				.then_with(|| a.0.cmp(&b.0))
		});
		let top_score = scored.first().map(|(_, score)| *score).unwrap_or(0.0);
		let floor = semantic_score_floor(top_score);
		scored.retain(|(_, score)| *score >= floor);
		scored.truncate(candidate_limit);
		let semantic_ids: Vec<String> = scored.into_iter().map(|(id, _)| id).collect();
		let merged = rrf_merge(&fts_ids, &semantic_ids, limit);
		let mut by_id: HashMap<String, MemoryRecord> = fts_records
			.into_iter()
			.map(|record| (record.id.clone(), record))
			.collect();
		let mut records = Vec::with_capacity(merged.len());
		for id in merged {
			let record = match by_id.remove(&id) {
				Some(record) => record,
				None => match load_record(&transaction, &id)? {
					Some(record) => record,
					None => continue,
				},
			};
			records.push(record);
		}
		transaction.commit()?;
		Ok(records)
	}

	/// Bounded list of visible records lacking an embedding for `model`,
	/// most recently updated first, as `(id, embedding_input)` pairs.
	pub fn visible_missing_embeddings(
		&self,
		cwd: Option<&str>,
		model: &str,
		limit: usize,
	) -> MemoryResult<Vec<(String, String)>> {
		let model = model.trim();
		if model.is_empty() || limit == 0 {
			return Ok(Vec::new());
		}
		let limit = limit.min(EMBED_BACKFILL_LIMIT);
		let (clause, mut values) = filter_clause(cwd);
		let now = now_seconds();
		values.push(Value::Integer(now));
		values.push(Value::Text(model.to_string()));
		values.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
		let sql = format!(
			"SELECT {RECORD_COLUMNS} FROM memories WHERE {clause} AND consolidated_into IS NULL AND \
			 (ttl_secs IS NULL OR created_at + ttl_secs > ? OR origin = 'asserted') AND NOT EXISTS \
			 (SELECT 1 FROM memory_embeddings e WHERE e.memory_id = memories.id AND e.model = ?) \
			 ORDER BY updated_at DESC, memories.rowid DESC LIMIT ?"
		);
		let connection = self.lock();
		let mut statement = connection.prepare(&sql)?;
		let rows = statement.query_map(params_from_iter(values.iter()), row_to_record)?;
		let mut out = Vec::new();
		for row in rows {
			let record = row?;
			out.push((record.id.clone(), embedding_document_text(&record)));
		}
		Ok(out)
	}

	/// `(has_any_embedding, has_missing_embedding)` over visible records
	/// for `model` (same visibility/TTL predicate as the embedding load).
	/// Drives the lazy-backfill gate: a lexical-only hit set with zero
	/// stored embeddings still backfills, while any existing embedding
	/// coverage suppresses repeat backfills on non-empty results.
	pub fn embedding_coverage(&self, cwd: Option<&str>, model: &str) -> MemoryResult<(bool, bool)> {
		let model = model.trim();
		if model.is_empty() {
			return Ok((false, false));
		}
		let (clause, clause_values) = filter_clause(cwd);
		let now = now_seconds();
		let sql = format!(
			"SELECT EXISTS (SELECT 1 FROM memory_embeddings e JOIN memories m ON m.id = e.memory_id \
			 WHERE e.model = ? AND {clause} AND m.consolidated_into IS NULL AND (m.ttl_secs IS NULL \
			 OR m.created_at + m.ttl_secs > ? OR m.origin = 'asserted')), EXISTS (SELECT 1 FROM \
			 memories m WHERE {clause} AND m.consolidated_into IS NULL AND (m.ttl_secs IS NULL OR \
			 m.created_at + m.ttl_secs > ? OR m.origin = 'asserted') AND NOT EXISTS (SELECT 1 FROM \
			 memory_embeddings e WHERE e.memory_id = m.id AND e.model = ?))"
		);
		let mut values: Vec<Value> = Vec::with_capacity(clause_values.len() * 2 + 3);
		values.push(Value::Text(model.to_string()));
		values.extend(clause_values.iter().cloned());
		values.push(Value::Integer(now));
		values.extend(clause_values.iter().cloned());
		values.push(Value::Integer(now));
		values.push(Value::Text(model.to_string()));
		let connection = self.lock();
		let (has_any, has_missing): (i64, i64) =
			connection.query_row(&sql, params_from_iter(values.iter()), |row| {
				Ok((row.get(0)?, row.get(1)?))
			})?;
		Ok((has_any != 0, has_missing != 0))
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
			 updated_at DESC, rowid DESC"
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

	/// Edit a visible record's body and/or confidence in ONE transaction.
	///
	/// All validation runs BEFORE the write transaction opens (non-empty
	/// sanitized body; finite confidence in `0.0..=1.0` — never clamped),
	/// so a rejected edit can never leave a half-applied write behind. A
	/// body change invalidates stored embeddings in the same transaction;
	/// they are recomputed lazily by the next hybrid-recall backfill. An
	/// unchanged body (or a confidence-only change) keeps the (still
	/// valid) embedding; the confidence-only case also does not bump
	/// `updated_at`.
	pub fn edit_visible(
		&self,
		id: &str,
		cwd: Option<&str>,
		body: Option<&str>,
		confidence: Option<f64>,
	) -> MemoryResult<MemoryRecord> {
		self
			.edit_visible_with_change(id, cwd, body, confidence)
			.map(|(record, _)| record)
	}

	/// Like [`Self::edit_visible`], additionally reporting whether the
	/// stored body changed in this transaction (callback-free single-pass:
	/// callers that re-embed use the transactional result instead of a
	/// racy pre-read; importance-only/unchanged edits return `false`).
	pub(crate) fn edit_visible_with_change(
		&self,
		id: &str,
		cwd: Option<&str>,
		body: Option<&str>,
		confidence: Option<f64>,
	) -> MemoryResult<(MemoryRecord, bool)> {
		let id = normalize_record_id(id)?;
		if body.is_none() && confidence.is_none() {
			return Err(MemoryStoreError::Validation(
				"memory edit requires a body or a confidence".to_string(),
			));
		}
		if let Some(confidence) = confidence
			&& (!confidence.is_finite() || !(0.0..=1.0).contains(&confidence))
		{
			return Err(MemoryStoreError::Validation(
				"confidence must be a finite value in 0.0..=1.0".to_string(),
			));
		}
		let body: Option<String> = match body {
			Some(body) => {
				let body = normalize_learned_text(body, MAX_LEARNED_CONTENT_CHARS);
				if body.is_empty() {
					return Err(MemoryStoreError::Validation(
						"memory body is empty after sanitization".to_string(),
					));
				}
				Some(body)
			},
			None => None,
		};
		with_path_lock(&self.path, || {
			let mut guard = self.lock();
			let transaction = guard.transaction_with_behavior(TransactionBehavior::Immediate)?;
			let current = load_record(&transaction, &id)?
				.ok_or_else(|| MemoryStoreError::NotFound("memory record not found".to_string()))?;
			ensure_visible(&current, cwd)?;
			let body_changed = body
				.as_deref()
				.is_some_and(|body_text| body_text != current.body.as_str());
			let mut dedupe_key: Option<String> = None;
			if let Some(body_text) = body.as_deref() {
				let key = record_dedupe_key(
					current.scope,
					current.cwd.as_deref(),
					body_text,
					current.context.as_deref(),
				);
				let collision: Option<String> = transaction
					.query_row(
						"SELECT id FROM memories WHERE dedupe_key = ?1 AND id != ?2",
						params![key, id],
						|row| row.get(0),
					)
					.optional()?;
				if collision.is_some() {
					return Err(MemoryStoreError::Conflict(
						"record with this body already exists in the same bank".to_string(),
					));
				}
				dedupe_key = Some(key);
			}
			let updated_at = next_timestamp(&transaction)?;
			match (body.as_deref(), confidence) {
				(Some(body_text), Some(confidence)) => {
					transaction.execute(
						"UPDATE memories SET body = ?1, dedupe_key = ?2, confidence = ?3, updated_at = \
						 ?4 WHERE id = ?5",
						params![body_text, dedupe_key, confidence, updated_at, id],
					)?;
				},
				(Some(body_text), None) => {
					transaction.execute(
						"UPDATE memories SET body = ?1, dedupe_key = ?2, updated_at = ?3 WHERE id = ?4",
						params![body_text, dedupe_key, updated_at, id],
					)?;
				},
				(None, Some(confidence)) => {
					transaction
						.execute("UPDATE memories SET confidence = ?1 WHERE id = ?2", params![
							confidence, id
						])?;
				},
				(None, None) => {},
			}
			if body_changed {
				transaction
					.execute("DELETE FROM memory_embeddings WHERE memory_id = ?1", params![id])?;
			}
			let record = load_record(&transaction, &id)?
				.ok_or_else(|| MemoryStoreError::NotFound("memory record not found".to_string()))?;
			transaction.commit()?;
			Ok((record, body_changed))
		})
	}

	/// Replace a visible record's body (dedupe identity follows the body).
	pub fn update_visible(
		&self,
		id: &str,
		cwd: Option<&str>,
		body: &str,
	) -> MemoryResult<MemoryRecord> {
		self.edit_visible(id, cwd, Some(body), None)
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
		self
			.edit_visible(id, cwd, None, Some(confidence))
			.map(|_| ())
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

/// True when a SQLite failure is `SQLITE_FULL` ("database or disk is
/// full"), e.g. a one-time VACUUM rebuild with no free space left.
fn is_sqlite_full(error: &rusqlite::Error) -> bool {
	let text = error.to_string().to_lowercase();
	text.contains("disk is full") || text.contains("sqlite_full")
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

pub(crate) fn query_tokens(query: &str) -> Vec<String> {
	let mut tokens: Vec<String> = Vec::new();
	for token in query.split(|ch: char| !ch.is_alphanumeric()) {
		if token.is_empty() {
			continue;
		}
		let token = token.to_lowercase();
		if !tokens.contains(&token) {
			tokens.push(token);
		}
		if tokens.len() == QUERY_TOKEN_LIMIT {
			break;
		}
	}
	tokens
}

/// Tokens for a reflect FTS query: query tokens come first (capped at
/// [`QUERY_TOKEN_LIMIT`] by [`query_tokens`]); context tokens only fill
/// remaining slots and are deduped against the query. Context can never
/// truncate a query token out of the capped list.
fn reflect_tokens(query: &str, context: Option<&str>) -> Vec<String> {
	let mut tokens = query_tokens(query);
	if let Some(context) = context {
		for token in query_tokens(context) {
			if tokens.len() >= QUERY_TOKEN_LIMIT {
				break;
			}
			if !tokens.contains(&token) {
				tokens.push(token);
			}
		}
	}
	tokens
}

/// All tokens are alphanumeric, so quoting plus a prefix wildcard is safe for
/// FTS5 `unicode61` prefix matching.
pub(crate) fn fts_query(tokens: &[String]) -> String {
	tokens
		.iter()
		.map(|token| format!("\"{token}\"*"))
		.collect::<Vec<_>>()
		.join(" OR ")
}

/// L2-normalize `vector`. Rejects empty, non-finite, or zero-norm vectors so
/// a corrupt or failed embed can never poison the store.
pub fn normalize_embedding(vector: &[f32]) -> MemoryResult<Vec<f32>> {
	if vector.is_empty() {
		return Err(MemoryStoreError::Validation("embedding vector must not be empty".to_string()));
	}
	let mut sum_sq = 0.0f64;
	for &value in vector {
		if !value.is_finite() {
			return Err(MemoryStoreError::Validation(
				"embedding vector contains a non-finite value".to_string(),
			));
		}
		let value = f64::from(value);
		sum_sq += value * value;
	}
	let norm = sum_sq.sqrt();
	if !norm.is_finite() || norm <= 1e-12 {
		return Err(MemoryStoreError::Validation(
			"embedding vector must have a finite non-zero norm".to_string(),
		));
	}
	let normalized: Vec<f32> = vector
		.iter()
		.map(|&value| (f64::from(value) / norm) as f32)
		.collect();
	if normalized.iter().any(|value| !value.is_finite()) {
		return Err(MemoryStoreError::Validation(
			"embedding vector contains a non-finite value".to_string(),
		));
	}
	Ok(normalized)
}

/// Cosine similarity between two finite, same-length vectors; `None` for
/// mismatched lengths, non-finite components, or a zero norm.
#[must_use]
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> Option<f64> {
	if a.is_empty() || a.len() != b.len() {
		return None;
	}
	let mut dot = 0.0f64;
	let mut norm_a = 0.0f64;
	let mut norm_b = 0.0f64;
	for (&left, &right) in a.iter().zip(b) {
		if !left.is_finite() || !right.is_finite() {
			return None;
		}
		let (left, right) = (f64::from(left), f64::from(right));
		dot += left * right;
		norm_a += left * left;
		norm_b += right * right;
	}
	let denom = norm_a.sqrt() * norm_b.sqrt();
	if !denom.is_finite() || denom <= 1e-12 {
		return None;
	}
	let score = dot / denom;
	score.is_finite().then_some(score)
}

/// NaN/zero-norm guard for one embedding vector: every component must be
/// finite and the L2 norm finite and non-zero. Applied to query vectors
/// (fallback to FTS when unusable) and to stored vectors before scoring.
#[must_use]
pub fn embedding_norm_usable(vector: &[f32]) -> bool {
	if vector.is_empty() {
		return false;
	}
	let mut sum_sq = 0.0f64;
	for &value in vector {
		if !value.is_finite() {
			return false;
		}
		let value = f64::from(value);
		sum_sq += value * value;
	}
	let norm = sum_sq.sqrt();
	norm.is_finite() && norm > 1e-12
}

/// Effective semantic cosine floor for one ranked candidate list: the soft
/// absolute [`MIN_SEMANTIC_SCORE`], raised to
/// [`MIN_SEMANTIC_RELATIVE_SCORE`] of the top score when that is higher, so
/// a strong hit does not drag near-orthogonal noise into RRF.
#[must_use]
pub fn semantic_score_floor(top_score: f64) -> f64 {
	if !top_score.is_finite() || top_score <= 0.0 {
		return MIN_SEMANTIC_SCORE;
	}
	MIN_SEMANTIC_SCORE.max(MIN_SEMANTIC_RELATIVE_SCORE * top_score)
}

/// Reciprocal-rank fusion (`k = 60`) over the lexical and semantic ranked
/// id lists. Scores accumulate `1 / (k + rank + 1)` per list; ties resolve
/// by first appearance (lexical list first), then output is truncated to
/// `limit`.
#[must_use]
pub fn rrf_merge(fts_ids: &[String], semantic_ids: &[String], limit: usize) -> Vec<String> {
	if limit == 0 {
		return Vec::new();
	}
	let mut scores: Vec<(String, f64, usize)> = Vec::new();
	let mut add = |ids: &[String], out: &mut Vec<(String, f64, usize)>| {
		for (rank, id) in ids.iter().enumerate() {
			let gain = 1.0 / (RRF_K + rank as f64 + 1.0);
			if let Some(entry) = out.iter_mut().find(|(existing, ..)| existing == id) {
				entry.1 += gain;
			} else {
				let first_seen = out.len();
				out.push((id.clone(), gain, first_seen));
			}
		}
	};
	add(fts_ids, &mut scores);
	add(semantic_ids, &mut scores);
	scores.sort_by(|a, b| {
		b.1.partial_cmp(&a.1)
			.unwrap_or(std::cmp::Ordering::Equal)
			.then_with(|| a.2.cmp(&b.2))
	});
	scores.truncate(limit);
	scores.into_iter().map(|(id, ..)| id).collect()
}

pub(crate) fn decode_embedding(dim: i64, blob: &[u8]) -> Option<Vec<f32>> {
	let dim = usize::try_from(dim).ok()?;
	if dim == 0 || blob.len() != dim.checked_mul(4)? {
		return None;
	}
	let mut vector = Vec::with_capacity(dim);
	for chunk in blob.chunks_exact(4) {
		let value = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
		if !value.is_finite() {
			return None;
		}
		vector.push(value);
	}
	Some(vector)
}

fn embedding_document_text(record: &MemoryRecord) -> String {
	let mut text = record.body.clone();
	if let Some(context) = record.context.as_deref() {
		text.push('\n');
		text.push_str(context);
	}
	bound_chars(&text, EMBED_INPUT_CHARS)
}

fn recall_fts_in_txn(
	connection: &Connection,
	tokens: &[String],
	cwd: Option<&str>,
	limit: usize,
) -> MemoryResult<Vec<MemoryRecord>> {
	let (clause, mut values) = filter_clause(cwd);
	let now = now_seconds();
	values.insert(0, Value::Text(fts_query(tokens)));
	values.push(Value::Integer(now));
	let sql = format!(
		"WITH hits AS ( SELECT rowid, bm25(memories_fts) AS rank FROM memories_fts WHERE \
		 memories_fts MATCH ? ) SELECT {RECORD_COLUMNS} FROM memories JOIN hits ON hits.rowid = \
		 memories.rowid WHERE {clause} AND consolidated_into IS NULL AND (ttl_secs IS NULL OR \
		 created_at + ttl_secs > ? OR origin = 'asserted') ORDER BY hits.rank ASC, updated_at DESC, \
		 memories.rowid ASC LIMIT {limit}"
	);
	let mut records = Vec::new();
	let mut statement = connection.prepare(&sql)?;
	let rows = statement.query_map(params_from_iter(values.iter()), row_to_record)?;
	for row in rows {
		records.push(row?);
	}
	Ok(records)
}

fn fts_or_empty(
	connection: &Connection,
	tokens: &[String],
	cwd: Option<&str>,
	limit: usize,
) -> MemoryResult<Vec<MemoryRecord>> {
	if tokens.is_empty() {
		return Ok(Vec::new());
	}
	recall_fts_in_txn(connection, tokens, cwd, limit)
}

fn load_visible_embeddings_on(
	connection: &Connection,
	cwd: Option<&str>,
	model: &str,
) -> MemoryResult<Option<Vec<StoredEmbedding>>> {
	let model = model.trim();
	if model.is_empty() {
		return Ok(None);
	}
	let (clause, clause_values) = filter_clause(cwd);
	let now = now_seconds();
	let stats_sql = format!(
		"SELECT COUNT(*), COALESCE(SUM(LENGTH(e.embedding)), 0) FROM memory_embeddings e JOIN \
		 memories m ON m.id = e.memory_id WHERE e.model = ? AND {clause} AND m.consolidated_into IS \
		 NULL AND (m.ttl_secs IS NULL OR m.created_at + m.ttl_secs > ? OR m.origin = 'asserted')"
	);
	let mut stats_values = Vec::with_capacity(clause_values.len() + 2);
	stats_values.push(Value::Text(model.to_string()));
	stats_values.extend(clause_values.iter().cloned());
	stats_values.push(Value::Integer(now));
	let (count, total_bytes): (i64, i64) =
		connection.query_row(&stats_sql, params_from_iter(stats_values.iter()), |row| {
			Ok((row.get(0)?, row.get(1)?))
		})?;
	if count <= 0 {
		return Ok(Some(Vec::new()));
	}
	if usize::try_from(count).unwrap_or(usize::MAX) > MAX_EMBEDDING_ROWS
		|| usize::try_from(total_bytes).unwrap_or(usize::MAX) > MAX_EMBEDDING_BLOB_BYTES
	{
		return Ok(None);
	}
	let load_sql = format!(
		"SELECT e.memory_id, e.dim, e.embedding FROM memory_embeddings e JOIN memories m ON m.id = \
		 e.memory_id WHERE e.model = ? AND {clause} AND m.consolidated_into IS NULL AND (m.ttl_secs \
		 IS NULL OR m.created_at + m.ttl_secs > ? OR m.origin = 'asserted') ORDER BY e.memory_id ASC"
	);
	let mut load_values = Vec::with_capacity(clause_values.len() + 2);
	load_values.push(Value::Text(model.to_string()));
	load_values.extend(clause_values);
	load_values.push(Value::Integer(now));
	let mut out = Vec::new();
	let mut loaded_bytes = 0usize;
	let mut statement = connection.prepare(&load_sql)?;
	let rows = statement.query_map(params_from_iter(load_values.iter()), |row| {
		Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, Vec<u8>>(2)?))
	})?;
	for row in rows {
		let (memory_id, dim, blob) = row?;
		let Some(vector) = decode_embedding(dim, &blob) else {
			continue;
		};
		loaded_bytes = loaded_bytes.saturating_add(blob.len());
		if out.len() >= MAX_EMBEDDING_ROWS || loaded_bytes > MAX_EMBEDDING_BLOB_BYTES {
			return Ok(None);
		}
		out.push(StoredEmbedding { memory_id, vector });
	}
	Ok(Some(out))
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
	agent_dir:  PathBuf,
	store:      Arc<Mutex<Option<Arc<MemoryStore>>>>,
	embeddings: Arc<dyn EmbeddingPort>,
}

impl fmt::Debug for SqliteMemoryPort {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("SqliteMemoryPort")
			.field("agent_dir", &self.agent_dir)
			.finish_non_exhaustive()
	}
}

impl SqliteMemoryPort {
	/// Default with embeddings disabled: recall stays byte-identical lexical
	/// FTS5 and retain never calls an embedding backend.
	#[must_use]
	pub fn new(agent_dir: PathBuf) -> Self {
		Self::with_embeddings(agent_dir, Arc::new(UnavailableEmbeddingPort))
	}

	/// Port with a host-provided [`EmbeddingPort`]. `info() == None` keeps
	/// the disabled path identical to [`Self::new`].
	#[must_use]
	pub fn with_embeddings(agent_dir: PathBuf, embeddings: Arc<dyn EmbeddingPort>) -> Self {
		Self { agent_dir, store: Arc::new(Mutex::new(None)), embeddings }
	}

	#[must_use]
	pub fn agent_dir(&self) -> &Path {
		&self.agent_dir
	}

	async fn recall_lexical(
		&self,
		cwd: Option<String>,
		query: String,
		limit: Option<usize>,
	) -> Result<Vec<MemoryHit>> {
		self
			.run_blocking(move |store| {
				let records = store
					.recall(&query, cwd.as_deref(), limit)
					.map_err(port_error)?;
				Ok(records.into_iter().map(record_to_hit).collect())
			})
			.await
	}

	/// Best-effort embedding of at most [`EMBED_BACKFILL_LIMIT`] visible,
	/// still-unembedded records; returns whether at least one was stored.
	/// Uses the [`EMBED_BACKFILL_BUDGET`] wall-clock cap.
	async fn backfill_embeddings(
		&self,
		cwd: Option<String>,
		model: String,
		limit: usize,
		cancel: &CancelSignal,
	) -> bool {
		self
			.backfill_embeddings_with_budget(cwd, model, limit, cancel, EMBED_BACKFILL_BUDGET)
			.await
	}

	/// [`Self::backfill_embeddings`] under an explicit wall-clock budget.
	/// Cancellation is raced throughout (before the batch load, during the
	/// embed call — which also carries the port timeout — and before
	/// storing); every failure mode returns `false` so callers silently
	/// keep their lexical FTS result.
	async fn backfill_embeddings_with_budget(
		&self,
		cwd: Option<String>,
		model: String,
		limit: usize,
		cancel: &CancelSignal,
		budget: Duration,
	) -> bool {
		let limit = limit.clamp(1, EMBED_BACKFILL_LIMIT);
		if is_cancelled(cancel) {
			return false;
		}
		let started = std::time::Instant::now();
		let missing = {
			let cwd = cwd.clone();
			let model = model.clone();
			self
				.run_blocking(move |store| {
					store
						.visible_missing_embeddings(cwd.as_deref(), &model, limit)
						.map_err(port_error)
				})
				.await
		};
		let Ok(missing) = missing else {
			return false;
		};
		if missing.is_empty() || is_cancelled(cancel) || started.elapsed() >= budget {
			return false;
		}
		let (ids, inputs): (Vec<String>, Vec<String>) = missing.into_iter().unzip();
		let vectors = match tokio::time::timeout(
			budget.saturating_sub(started.elapsed()),
			embed_with_timeout(&self.embeddings, EmbedKind::Document, inputs, cancel),
		)
		.await
		{
			Ok(Ok(vectors)) => vectors,
			Ok(Err(_)) | Err(_) => return false,
		};
		if vectors.len() != ids.len() || is_cancelled(cancel) || started.elapsed() >= budget {
			return false;
		}
		let pairs: Vec<(String, Vec<f32>)> = ids.into_iter().zip(vectors).collect();
		let stored = self
			.run_blocking(move |store| {
				let mut stored = 0usize;
				for (id, vector) in &pairs {
					if store.put_embedding(id, &model, vector).is_ok() {
						stored += 1;
					}
				}
				Ok(stored)
			})
			.await;
		matches!(stored, Ok(count) if count > 0)
	}

	/// Hybrid recall shared by `recall` and `reflect`: embed `embed_text`
	/// via the port (racing cancel + port timeout), fuse lexical+semantic
	/// in the store, and lazily backfill one bounded batch when semantic
	/// coverage is absent. `limit` is forwarded unchanged to the store —
	/// this helper never substitutes its own default. Disabled/failing
	/// embedding ports, coverage-check errors, backfill failure/timeout
	/// and a failed retry all silently fall back to the lexical FTS hits.
	async fn hybrid_recall(
		&self,
		cwd: Option<String>,
		embed_text: String,
		fts_text: String,
		limit: Option<usize>,
		cancel: &CancelSignal,
	) -> Result<Vec<MemoryHit>> {
		let Some(info) = self.embeddings.info() else {
			return self.recall_lexical(cwd, fts_text, limit).await;
		};
		let model = info.model;
		let Some(query_vector) = embed_query(&self.embeddings, &embed_text, cancel).await else {
			return self.recall_lexical(cwd, fts_text, limit).await;
		};
		let records = {
			let cwd = cwd.clone();
			let model = model.clone();
			let query_vector = query_vector.clone();
			let query = fts_text.clone();
			self
				.run_blocking(move |store| {
					store
						.recall_with_embedding(&query, cwd.as_deref(), limit, &query_vector, &model)
						.map_err(port_error)
				})
				.await?
		};
		// Backfill gate: NOT only on an empty result. A lexical-only hit
		// set with zero stored embeddings still backfills one bounded
		// batch so later recalls gain semantic coverage; once any
		// embedding exists, a non-empty result needs no backfill.
		let needs_backfill = if is_cancelled(cancel) {
			false
		} else {
			let coverage_cwd = cwd.clone();
			let coverage_model = model.clone();
			match self
				.run_blocking(move |store| {
					store
						.embedding_coverage(coverage_cwd.as_deref(), &coverage_model)
						.map_err(port_error)
				})
				.await
			{
				Ok((has_any, has_missing)) => has_missing && (records.is_empty() || !has_any),
				Err(_) => records.is_empty(),
			}
		};
		if !needs_backfill {
			return Ok(records.into_iter().map(record_to_hit).collect());
		}
		// Embedding happens outside any SQLite transaction; failure or
		// timeout keeps the lexical hits computed above. The batch size
		// respects the caller's recall limit (bounded by the hard batch
		// cap) instead of always spending the full batch budget.
		let backfill_limit = limit
			.unwrap_or(DEFAULT_RECALL_LIMIT)
			.clamp(1, EMBED_BACKFILL_LIMIT);
		let backfilled = self
			.backfill_embeddings(cwd.clone(), model.clone(), backfill_limit, cancel)
			.await;
		if !backfilled {
			return Ok(records.into_iter().map(record_to_hit).collect());
		}
		let retried = {
			let cwd = cwd.clone();
			let model = model.clone();
			let query_vector = query_vector.clone();
			let query = fts_text.clone();
			self
				.run_blocking(move |store| {
					store
						.recall_with_embedding(&query, cwd.as_deref(), limit, &query_vector, &model)
						.map_err(port_error)
				})
				.await
		};
		match retried {
			Ok(retried_records) if !retried_records.is_empty() => {
				Ok(retried_records.into_iter().map(record_to_hit).collect())
			},
			_ => Ok(records.into_iter().map(record_to_hit).collect()),
		}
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

/// Bounded call into the host [`EmbeddingPort`]: races the port's declared
/// timeout and the caller's cancel signal. Callers treat any error as a
/// graceful lexical fallback.
pub(crate) async fn embed_with_timeout(
	port: &Arc<dyn EmbeddingPort>,
	kind: EmbedKind,
	inputs: Vec<String>,
	cancel: &CancelSignal,
) -> Result<Vec<Vec<f32>>> {
	if inputs.is_empty() {
		return Ok(Vec::new());
	}
	if is_cancelled(cancel) {
		return Err(ApiError::cancelled());
	}
	let timeout = Duration::from_millis(
		port
			.timeout_ms()
			.clamp(1, aragent_engine::DEFAULT_EMBED_TIMEOUT_MS),
	);
	let mut cancel_wait = cancel.clone();
	let mut cancel_arg = cancel.clone();
	let future = port.embed(kind, &inputs, cancel_arg);
	tokio::pin!(future);
	let result = tokio::select! {
		biased;
		_ = wait_cancelled(&mut cancel_wait) => return Err(ApiError::cancelled()),
		timed = tokio::time::timeout(timeout, future.as_mut()) => match timed {
			Ok(result) => result?,
			Err(_) => return Err(ApiError::new(ErrorCode::Timeout, "embedding request timed out")),
		},
	};
	Ok(result)
}

/// Embed one query string as [`EmbedKind::Query`], returning `None` on any
/// failure or an empty/non-finite vector so recall falls back to FTS5.
pub(crate) async fn embed_query(
	port: &Arc<dyn EmbeddingPort>,
	query: &str,
	cancel: &CancelSignal,
) -> Option<Vec<f32>> {
	let input = bound_chars(query.trim(), EMBED_INPUT_CHARS);
	if input.is_empty() {
		return None;
	}
	let mut vectors = embed_with_timeout(port, EmbedKind::Query, vec![input], cancel)
		.await
		.ok()?;
	if vectors.len() != 1 {
		return None;
	}
	let vector = vectors.pop()?;
	if !embedding_norm_usable(&vector) {
		return None;
	}
	Some(vector)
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
		let (stored, pending) = self
			.run_blocking(move |store| {
				let mut stored = 0usize;
				let mut pending: Vec<(String, String)> = Vec::new();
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
					let record = store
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
					pending.push((record.id.clone(), embedding_document_text(&record)));
					stored += 1;
				}
				Ok((stored, pending))
			})
			.await?;
		// Embeddings are computed outside the SQLite write transaction and
		// stored after the commit; failures never fail the retain call.
		if !pending.is_empty()
			&& !is_cancelled(&cancel)
			&& let Some(info) = self.embeddings.info()
		{
			let inputs: Vec<String> = pending.iter().map(|(_, text)| text.clone()).collect();
			let vectors = embed_with_timeout(&self.embeddings, EmbedKind::Document, inputs, &cancel)
				.await
				.unwrap_or_default();
			if vectors.len() == pending.len() {
				let model = info.model;
				let pairs: Vec<(String, Vec<f32>)> =
					pending.into_iter().map(|(id, _)| id).zip(vectors).collect();
				let _ = self
					.run_blocking(move |store| {
						for (id, vector) in &pairs {
							let _ = store.put_embedding(id, &model, vector);
						}
						Ok(())
					})
					.await;
			}
		}
		Ok(stored)
	}

	async fn recall(
		&self,
		cwd: Option<&Path>,
		query: &str,
		cancel: CancelSignal,
	) -> Result<Vec<MemoryHit>> {
		// Legacy unbounded trait call keeps the historical MAX cap.
		self
			.recall_with_limit(cwd, query, MAX_RECALL_LIMIT, cancel)
			.await
	}

	async fn recall_with_limit(
		&self,
		cwd: Option<&Path>,
		query: &str,
		limit: usize,
		cancel: CancelSignal,
	) -> Result<Vec<MemoryHit>> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		// Disabled port: byte-identical lexical FTS5 path (inside the
		// helper). The caller limit is forwarded unchanged into SQL,
		// hybrid ranking, and the bounded backfill batch.
		let limit = limit.clamp(1, MAX_RECALL_LIMIT);
		self
			.hybrid_recall(cwd_text(cwd), query.to_string(), query.to_string(), Some(limit), &cancel)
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
		let query = query.trim();
		let context = context.map(str::trim).filter(|c| !c.is_empty());
		// Lexical tokens prioritize the query: context tokens only fill
		// remaining slots in the token cap, never truncating query tokens
		// (and the literal "Additional context" label never enters FTS).
		let fts_text = reflect_tokens(query, context).join(" ");
		// Embedding text keeps the query first with context appended after,
		// so the embed-input char bound truncates the context tail, never
		// the query. The trait carries no caller limit, so reflect mirrors
		// recall's bound and forwards it explicitly (no store default).
		let embed_text = match context {
			Some(extra) => format!("{query}\n\nAdditional context:\n{extra}"),
			None => query.to_string(),
		};
		let hits = self
			.hybrid_recall(cwd_text(cwd), embed_text, fts_text, Some(MAX_RECALL_LIMIT), &cancel)
			.await?;
		Ok(format_reflect_hits(&hits))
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
		let (message, pending_embed) = self
			.run_blocking(move |store| match op {
				MemoryEditOp::Update => {
					if content.is_none() && importance.is_none() {
						return Err(ApiError::invalid_request(
							"memory_edit update requires content or importance",
						));
					}
					// Validate importance BEFORE any write (finite and in
					// range, never clamped) so a bad value cannot leave a
					// half-applied body update behind. The store re-checks
					// before its transaction and applies body+confidence
					// (and embedding invalidation) atomically.
					if let Some(importance) = importance
						&& (!importance.is_finite() || !(0.0..=1.0).contains(&importance))
					{
						return Err(ApiError::invalid_request(
							"importance must be a finite number in 0.0..=1.0",
						));
					}
					// Body-change detection comes from the edit
					// transaction itself (no racy pre-read): an unchanged
					// body or importance-only edit keeps its embedding.
					let (record, body_changed) = store
						.edit_visible_with_change(&id, cwd.as_deref(), content.as_deref(), importance)
						.map_err(port_error)?;
					let pending_embed = if body_changed {
						Some((record.id.clone(), record.body.clone(), embedding_document_text(&record)))
					} else {
						None
					};
					Ok((format!("Memory {id} updated."), pending_embed))
				},
				MemoryEditOp::Forget => {
					store
						.delete_visible(&id, cwd.as_deref())
						.map_err(port_error)?;
					Ok((format!("Memory {id} forgotten."), None))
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
					Ok((format!("Memory {id} invalidated (consolidated into {replacement})."), None))
				},
			})
			.await?;
		// Best-effort re-embed of the single edited record, computed
		// outside the SQLite transaction and stored after the commit
		// (mirroring `retain`): without it the invalidated embedding would
		// suppress lazy backfill whenever any other embedding exists, and
		// the edited record would drop out of semantic recall. Failures,
		// timeouts and cancellation never roll the edit back; the record
		// simply keeps the invalidated (no-embedding) state.
		if let Some((record_id, expected_body, text)) = pending_embed
			&& !is_cancelled(&cancel)
			&& let Some(info) = self.embeddings.info()
		{
			let vectors = match tokio::time::timeout(
				EMBED_EDIT_REEMBED_BUDGET,
				embed_with_timeout(&self.embeddings, EmbedKind::Document, vec![text], &cancel),
			)
			.await
			{
				Ok(Ok(vectors)) => vectors,
				Ok(Err(_)) | Err(_) => Vec::new(),
			};
			if vectors.len() == 1 {
				let model = info.model;
				let _ = self
					.run_blocking(move |store| {
						let _ = store.put_embedding_if_body_unchanged(
							&record_id,
							&model,
							&vectors[0],
							&expected_body,
						);
						Ok(())
					})
					.await;
			}
		}
		Ok(message)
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
	fn open_at_vacuum_converts_existing_nonincremental_db_once() {
		let dir = temp_dir();
		let path = dir.join("memory.db");
		{
			let connection = Connection::open(&path).expect("raw open");
			let before: i64 = connection
				.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
				.expect("auto_vacuum before");
			assert_eq!(before, 0, "seeded database starts non-incremental");
			connection
				.execute_batch(
					"CREATE TABLE dummy (note TEXT NOT NULL); INSERT INTO dummy VALUES ('keep me');",
				)
				.expect("seed dummy table");
		}
		let store = MemoryStore::open_at(&path).expect("open converts the existing db");
		let after: i64 = store
			.lock()
			.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
			.expect("auto_vacuum after");
		assert_eq!(after, 2, "one-time VACUUM enabled INCREMENTAL");
		let note: String = store
			.lock()
			.query_row("SELECT note FROM dummy", [], |row| row.get(0))
			.expect("dummy row survives vacuum");
		assert_eq!(note, "keep me");
		drop(store);
		// Reopen is a no-op conversion: already incremental, opens cleanly.
		let reopened = MemoryStore::open_at(&path).expect("reopen");
		let after: i64 = reopened
			.lock()
			.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
			.expect("auto_vacuum reopened");
		assert_eq!(after, 2);
		let _ = fs::remove_dir_all(&dir);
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
	fn edit_visible_validates_before_write_and_applies_atomically() {
		let store = MemoryStore::open_in_memory().expect("memory store");
		let record = store
			.add(&input(Scope::User, None, "alpha original body"))
			.expect("add");
		store
			.put_embedding(&record.id, "m1", &[1.0, 0.0])
			.expect("embedding");
		let embedding_count = |store: &MemoryStore, id: &str| -> i64 {
			store
				.lock()
				.query_row(
					"SELECT COUNT(*) FROM memory_embeddings WHERE memory_id = ?1",
					params![id],
					|row| row.get(0),
				)
				.expect("embedding count")
		};

		// NaN importance with a body change: rejected BEFORE any write, so
		// neither the body nor the embedding may change (no partial update).
		for bad in [f64::NAN, f64::INFINITY, -0.5, 1.5] {
			let error = store
				.edit_visible(&record.id, None, Some("beta replacement body"), Some(bad))
				.expect_err("invalid confidence must be rejected, not clamped");
			assert!(matches!(error, MemoryStoreError::Validation(_)), "{bad}: {error}");
			let current = store.get_visible(&record.id, None).expect("record");
			assert_eq!(current.body, "alpha original body", "bad={bad}");
			assert!((current.confidence - 1.0).abs() < f64::EPSILON, "bad={bad}");
			assert_eq!(embedding_count(&store, &record.id), 1, "bad={bad}");
		}

		// Combined body+confidence edit applies in one transaction and
		// invalidates the stale embedding in that same transaction.
		let edited = store
			.edit_visible(&record.id, None, Some("beta replacement body"), Some(0.25))
			.expect("combined edit");
		assert_eq!(edited.body, "beta replacement body");
		assert!((edited.confidence - 0.25).abs() < f64::EPSILON);
		assert_eq!(embedding_count(&store, &record.id), 0, "embedding invalidated");
		assert_eq!(
			store
				.recall("replacement", None, None)
				.expect("recall")
				.len(),
			1
		);

		// Confidence-only edit keeps the (still valid) embedding.
		store
			.put_embedding(&record.id, "m1", &[1.0, 0.0])
			.expect("re-embed");
		let edited = store
			.edit_visible(&record.id, None, None, Some(0.75))
			.expect("confidence only");
		assert_eq!(edited.body, "beta replacement body");
		assert!((edited.confidence - 0.75).abs() < f64::EPSILON);
		assert_eq!(embedding_count(&store, &record.id), 1, "embedding preserved");

		assert!(matches!(
			store
				.edit_visible(&record.id, None, None, None)
				.expect_err("empty edit"),
			MemoryStoreError::Validation(_)
		));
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

	struct FixedEmbeddingPort {
		model:          String,
		vector:         Vec<f32>,
		kinds:          Arc<Mutex<Vec<EmbedKind>>>,
		inputs:         Arc<Mutex<Vec<String>>>,
		fail:           bool,
		fail_documents: bool,
		delay:          Duration,
	}

	impl FixedEmbeddingPort {
		fn new(vector: &[f32]) -> Self {
			Self {
				model:          "test-model".to_string(),
				vector:         vector.to_vec(),
				kinds:          Arc::new(Mutex::new(Vec::new())),
				inputs:         Arc::new(Mutex::new(Vec::new())),
				fail:           false,
				fail_documents: false,
				delay:          Duration::ZERO,
			}
		}

		fn failing(vector: &[f32]) -> Self {
			Self { fail: true, ..Self::new(vector) }
		}

		fn failing_documents(vector: &[f32]) -> Self {
			Self { fail_documents: true, ..Self::new(vector) }
		}

		fn slow(vector: &[f32], delay: Duration) -> Self {
			Self { delay, ..Self::new(vector) }
		}
	}

	#[async_trait::async_trait]
	impl EmbeddingPort for FixedEmbeddingPort {
		fn info(&self) -> Option<aragent_engine::EmbeddingInfo> {
			Some(aragent_engine::EmbeddingInfo { model: self.model.clone(), dim: self.vector.len() })
		}

		async fn embed(
			&self,
			kind: EmbedKind,
			inputs: &[String],
			_cancel: CancelSignal,
		) -> Result<Vec<Vec<f32>>> {
			self
				.kinds
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.extend(std::iter::repeat(kind).take(inputs.len()));
			self
				.inputs
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.extend(inputs.iter().cloned());
			if !self.delay.is_zero() {
				tokio::time::sleep(self.delay).await;
			}
			if self.fail || (self.fail_documents && kind == EmbedKind::Document) {
				return Err(ApiError::new(ErrorCode::Unavailable, "embedding backend down"));
			}
			Ok(inputs.iter().map(|_| self.vector.clone()).collect())
		}
	}

	fn sql_insert_record_with_embedding(
		connection: &Connection,
		id: &str,
		body: &str,
		model: &str,
		dim: i64,
		blob: &[u8],
	) {
		connection
			.execute(
				"INSERT INTO memories (id, scope, cwd, session_id, body, context, origin, actor, \
				 source, created_at, updated_at, dedupe_key) VALUES (?1, 'global', NULL, NULL, ?2, \
				 NULL, 'asserted', NULL, 'test', 1, 1, NULL)",
				params![id, body],
			)
			.expect("insert memory row");
		connection
			.execute(
				"INSERT INTO memory_embeddings (memory_id, model, dim, embedding, created_at) VALUES \
				 (?1, ?2, ?3, ?4, 1)",
				params![id, model, dim, blob],
			)
			.expect("insert embedding row");
	}

	#[test]
	fn normalize_embedding_normalizes_and_rejects_non_finite() {
		let normalized = normalize_embedding(&[3.0, 4.0]).expect("normalize");
		assert!((normalized[0] - 0.6).abs() < 1e-6, "{normalized:?}");
		assert!((normalized[1] - 0.8).abs() < 1e-6, "{normalized:?}");
		let norm: f64 = normalized
			.iter()
			.map(|v| f64::from(*v).powi(2))
			.sum::<f64>()
			.sqrt();
		assert!((norm - 1.0).abs() < 1e-6, "unit norm, got {norm}");
		for bad in [vec![], vec![0.0, 0.0], vec![f32::NAN, 1.0], vec![1.0, f32::INFINITY], vec![
			f32::NEG_INFINITY,
		]] {
			let error = normalize_embedding(&bad).expect_err("must reject");
			assert!(matches!(error, MemoryStoreError::Validation(_)), "{bad:?}: {error}");
		}

		let store = MemoryStore::open_in_memory().expect("memory store");
		let record = store
			.add(&input(Scope::User, None, "embed me"))
			.expect("add record");
		let error = store
			.put_embedding(&record.id, "test-model", &[f32::NAN, 1.0])
			.expect_err("non-finite rejected");
		assert!(matches!(error, MemoryStoreError::Validation(_)));
		store
			.put_embedding(&record.id, "test-model", &[3.0, 4.0])
			.expect("put embedding");
		let (dim, blob): (i64, Vec<u8>) = store
			.lock()
			.query_row(
				"SELECT dim, embedding FROM memory_embeddings WHERE memory_id = ?1 AND model = \
				 'test-model'",
				params![record.id],
				|row| Ok((row.get(0)?, row.get(1)?)),
			)
			.expect("stored embedding row");
		assert_eq!(dim, 2);
		assert_eq!(blob.len(), 8, "two f32 little-endian values");
		let x = f32::from_le_bytes(blob[0..4].try_into().expect("x bytes"));
		let y = f32::from_le_bytes(blob[4..8].try_into().expect("y bytes"));
		assert!((x - 0.6).abs() < 1e-6, "x={x}");
		assert!((y - 0.8).abs() < 1e-6, "y={y}");
		let error = store
			.put_embedding("ffffffffffffffffffffffffffffffff", "test-model", &[1.0])
			.expect_err("missing record");
		assert!(matches!(error, MemoryStoreError::NotFound(_)));
		let error = store
			.put_embedding(&record.id, "  ", &[1.0])
			.expect_err("empty model");
		assert!(matches!(error, MemoryStoreError::Validation(_)));
	}

	#[test]
	fn cosine_similarity_and_rrf_merge_order() {
		let same = cosine_similarity(&[1.0, 0.0], &[2.0, 0.0]).expect("cosine");
		assert!((same - 1.0).abs() < 1e-9, "same={same}");
		let orthogonal = cosine_similarity(&[1.0, 0.0], &[0.0, 1.0]).expect("cosine");
		assert!(orthogonal.abs() < 1e-9, "orthogonal={orthogonal}");
		let opposite = cosine_similarity(&[1.0, 0.0], &[-1.0, 0.0]).expect("cosine");
		assert!((opposite + 1.0).abs() < 1e-9, "opposite={opposite}");
		assert!(cosine_similarity(&[1.0, 0.0], &[1.0, 0.0, 0.0]).is_none());
		assert!(cosine_similarity(&[], &[]).is_none());
		assert!(cosine_similarity(&[0.0, 0.0], &[1.0, 0.0]).is_none());
		assert!(cosine_similarity(&[f32::NAN, 1.0], &[1.0, 0.0]).is_none());

		let ids = |names: &[&str]| {
			names
				.iter()
				.map(|name| name.to_string())
				.collect::<Vec<_>>()
		};
		let fts = ids(&["a", "b"]);
		let semantic = ids(&["b", "c"]);
		let merged = rrf_merge(&fts, &semantic, 10);
		assert_eq!(merged, vec!["b", "a", "c"], "k=60 double-listed id wins: {merged:?}");
		let limited = rrf_merge(&fts, &semantic, 2);
		assert_eq!(limited, vec!["b", "a"], "limit truncates after ranking");
		// Equal RRF scores resolve by first appearance (lexical list first).
		let tied = rrf_merge(&ids(&["x"]), &ids(&["y"]), 10);
		assert_eq!(tied, vec!["x", "y"]);
		assert!(rrf_merge(&fts, &semantic, 0).is_empty());
	}

	#[test]
	fn guarded_put_embedding_skips_stale_body_snapshot() {
		let store = MemoryStore::open_in_memory().expect("memory store");
		let record = store
			.add(&input(Scope::User, None, "alpha rocket"))
			.expect("add");
		let (edited, changed) = store
			.edit_visible_with_change(&record.id, None, Some("beta ocean"), None)
			.expect("edit");
		assert!(changed);
		store
			.put_embedding_if_body_unchanged(&edited.id, "m1", &[1.0, 0.0], "beta ocean")
			.expect("fresh guarded embedding");
		let stored = store
			.load_visible_embeddings(None, "m1")
			.expect("load")
			.expect("under caps");
		assert_eq!(stored.len(), 1);
		// A later edit invalidates the embedding; a guarded put carrying
		// the old body snapshot must not resurrect the stale vector.
		let (newer, changed_again) = store
			.edit_visible_with_change(&edited.id, None, Some("gamma satellite"), None)
			.expect("second edit");
		assert!(changed_again);
		store
			.put_embedding_if_body_unchanged(&newer.id, "m1", &[0.0, 1.0], "beta ocean")
			.expect("stale guarded put skipped");
		let stored = store
			.load_visible_embeddings(None, "m1")
			.expect("load")
			.expect("under caps");
		assert!(stored.is_empty(), "stale vector must not be stored: {stored:?}");
	}

	#[test]
	fn hybrid_recall_drops_noisy_semantic_hits_below_floor() {
		assert!((semantic_score_floor(1.0) - 0.25).abs() < 1e-12);
		assert!((semantic_score_floor(0.4) - MIN_SEMANTIC_SCORE).abs() < 1e-12);
		assert!((semantic_score_floor(0.0) - MIN_SEMANTIC_SCORE).abs() < 1e-12);
		assert!((semantic_score_floor(f64::NAN) - MIN_SEMANTIC_SCORE).abs() < 1e-12);
		assert!(embedding_norm_usable(&[1.0, 0.0]));
		assert!(!embedding_norm_usable(&[0.0, 0.0]));
		assert!(!embedding_norm_usable(&[f32::NAN, 1.0]));
		assert!(!embedding_norm_usable(&[]));

		let store = MemoryStore::open_in_memory().expect("memory store");
		let strong = store
			.add(&input(Scope::User, None, "strong rocket"))
			.expect("strong");
		let mid = store
			.add(&input(Scope::User, None, "mid ocean"))
			.expect("mid");
		let weak = store
			.add(&input(Scope::User, None, "weak desert"))
			.expect("weak");
		let zero = store
			.add(&input(Scope::User, None, "zero tundra"))
			.expect("zero");
		// Query [1, 0]: strong cos=1.0; mid cos~0.22 (above the absolute
		// 0.20 floor but below the 0.25 relative floor vs top 1.0); weak
		// cos~0.10 (below the absolute floor). None of mid/weak may reach RRF.
		store
			.put_embedding(&strong.id, "m1", &[1.0, 0.0])
			.expect("strong emb");
		store
			.put_embedding(&mid.id, "m1", &[0.22, 0.975_5])
			.expect("mid emb");
		store
			.put_embedding(&weak.id, "m1", &[0.1, 0.995])
			.expect("weak emb");
		{
			// Zero-norm stored vector (finite bytes, zero norm): dropped
			// by the norm guard, never scored into RRF.
			let blob = 0.0f32.to_le_bytes().repeat(2);
			let guard = store.lock();
			guard
				.execute(
					"INSERT INTO memory_embeddings (memory_id, model, dim, embedding, created_at) \
					 VALUES (?1, 'm1', 2, ?2, 1)",
					params![zero.id, blob],
				)
				.expect("zero embedding row");
		}
		let hits = store
			.recall_with_embedding("zzz", None, Some(5), &[1.0, 0.0], "m1")
			.expect("hybrid");
		let ids: Vec<&str> = hits.iter().map(|record| record.id.as_str()).collect();
		assert_eq!(ids, vec![strong.id.as_str()], "only the strong hit survives: {ids:?}");
	}

	#[test]
	fn reflect_tokens_prioritize_query_over_context() {
		let tokens = reflect_tokens("alpha beta", Some("alpha gamma delta"));
		assert_eq!(tokens.iter().map(String::as_str).collect::<Vec<_>>(), vec![
			"alpha", "beta", "gamma", "delta"
		]);
		// A full query token list is never truncated by context tokens.
		let query = (1..=16)
			.map(|index| format!("q{index:02}"))
			.collect::<Vec<_>>()
			.join(" ");
		let tokens = reflect_tokens(&query, Some("contexttoken extratoken"));
		assert_eq!(tokens.len(), QUERY_TOKEN_LIMIT);
		assert!(tokens.iter().all(|token| token.starts_with('q')), "{tokens:?}");
		assert_eq!(
			reflect_tokens("alpha", None)
				.iter()
				.map(String::as_str)
				.collect::<Vec<_>>(),
			vec!["alpha"]
		);
	}

	#[test]
	fn hybrid_recall_ranks_by_cosine_and_falls_back_to_fts() {
		let store = MemoryStore::open_in_memory().expect("memory store");
		let alpha = store
			.add(&input(Scope::User, None, "alpha rocket"))
			.expect("add alpha");
		let beta = store
			.add(&input(Scope::User, None, "beta ocean"))
			.expect("add beta");
		// alpha: cos([1,0]) = 0.5; beta: cos([1,0]) = 1.0.
		store
			.put_embedding(&alpha.id, "m1", &[0.5, 0.866_025_4])
			.expect("alpha embedding");
		store
			.put_embedding(&beta.id, "m1", &[1.0, 0.0])
			.expect("beta embedding");

		// Lexical miss ("zzz") still returns semantic hits ranked by cosine.
		let hits = store
			.recall_with_embedding("zzz", None, Some(5), &[1.0, 0.0], "m1")
			.expect("hybrid recall");
		let ids: Vec<&str> = hits.iter().map(|record| record.id.as_str()).collect();
		assert_eq!(ids, vec![beta.id.as_str(), alpha.id.as_str()], "cosine order");

		// Query along the y axis matches only alpha (beta has cos 0).
		let hits = store
			.recall_with_embedding("zzz", None, Some(5), &[0.0, 1.0], "m1")
			.expect("hybrid recall y");
		let ids: Vec<&str> = hits.iter().map(|record| record.id.as_str()).collect();
		assert_eq!(ids, vec![alpha.id.as_str()]);

		// Lexical hit plus semantic second list fuse with RRF.
		let hits = store
			.recall_with_embedding("alpha", None, Some(5), &[1.0, 0.0], "m1")
			.expect("hybrid recall fused");
		let ids: Vec<&str> = hits.iter().map(|record| record.id.as_str()).collect();
		assert_eq!(
			ids,
			vec![alpha.id.as_str(), beta.id.as_str()],
			"alpha in both lists outranks beta's semantic-only rank"
		);

		// Empty query vector falls back to the exact lexical query.
		let lexical = store.recall("alpha", None, None).expect("lexical");
		let fallback = store
			.recall_with_embedding("alpha", None, None, &[], "m1")
			.expect("fallback");
		assert_eq!(fallback, lexical);
	}

	#[test]
	fn embedding_load_caps_fall_back_to_fts() {
		let store = MemoryStore::open_in_memory().expect("memory store");
		{
			let mut guard = store.lock();
			let transaction = guard.transaction().expect("txn");
			let blob = 0.5f32.to_le_bytes().repeat(2);
			for index in 0..(MAX_EMBEDDING_ROWS + 1) {
				let id = format!("{:032x}", index + 1);
				sql_insert_record_with_embedding(
					&transaction,
					&id,
					&format!("row {index}"),
					"m1",
					2,
					&blob,
				);
			}
			transaction.commit().expect("commit");
		}
		assert!(
			store
				.load_visible_embeddings(None, "m1")
				.expect("load")
				.is_none(),
			"row cap overflows to None"
		);
		let lexical = store.recall("row 5", None, Some(5)).expect("lexical");
		let hybrid = store
			.recall_with_embedding("row 5", None, Some(5), &[1.0, 0.0], "m1")
			.expect("hybrid fallback");
		assert_eq!(
			hybrid
				.iter()
				.map(|record| record.id.clone())
				.collect::<Vec<_>>(),
			lexical
				.iter()
				.map(|record| record.id.clone())
				.collect::<Vec<_>>(),
			"row cap falls back to exact FTS order"
		);

		// Byte cap: one BLOB larger than 8 MiB overflows even with one row.
		let store = MemoryStore::open_in_memory().expect("memory store");
		{
			let guard = store.lock();
			let blob = vec![0u8; MAX_EMBEDDING_BLOB_BYTES + 4];
			let dim = i64::try_from(blob.len() / 4).expect("dim");
			sql_insert_record_with_embedding(
				&guard,
				"00000000000000000000000000000001",
				"alpha huge vector",
				"m1",
				dim,
				&blob,
			);
		}
		assert!(
			store
				.load_visible_embeddings(None, "m1")
				.expect("load")
				.is_none(),
			"byte cap overflows to None"
		);
		let hybrid = store
			.recall_with_embedding("alpha", None, None, &[1.0, 0.0], "m1")
			.expect("hybrid byte-cap fallback");
		assert_eq!(hybrid.len(), 1);
	}

	#[tokio::test]
	async fn disabled_or_failing_port_recall_matches_lexical_fts() {
		let dir = temp_dir();
		let port = SqliteMemoryPort::new(dir.clone());
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		let items = vec![
			MemoryItem {
				content: "The build uses cargo with locked dependencies".to_string(),
				context: None,
			},
			MemoryItem { content: "Rocket launch checklist".to_string(), context: None },
		];
		assert_eq!(
			port
				.retain(None, &items, cancel.clone())
				.await
				.expect("retain"),
			2
		);
		let store = port.open_store().expect("store");
		let baseline = store
			.recall("cargo", None, Some(MAX_RECALL_LIMIT))
			.expect("baseline");
		let baseline_ids: Vec<String> = baseline.iter().map(|record| record.id.clone()).collect();
		let hits = port
			.recall(None, "cargo", cancel.clone())
			.await
			.expect("disabled recall");
		let hit_ids: Vec<String> = hits.iter().map(|hit| hit.id.clone()).collect();
		assert_eq!(hit_ids, baseline_ids, "disabled port must keep FTS order");
		{
			let count: i64 = store
				.lock()
				.query_row("SELECT COUNT(*) FROM memory_embeddings", [], |row| row.get(0))
				.expect("embedding count");
			assert_eq!(count, 0, "disabled port writes no embeddings");
		}

		// Unavailable port reports Unavailable directly.
		let error = UnavailableEmbeddingPort
			.embed(EmbedKind::Query, &["q".to_string()], cancel.clone())
			.await
			.expect_err("unavailable");
		assert_eq!(error.code, ErrorCode::Unavailable);

		// Failing backend falls back to lexical recall and retain still succeeds.
		let failing_port = SqliteMemoryPort::with_embeddings(
			dir.clone(),
			Arc::new(FixedEmbeddingPort::failing(&[1.0, 0.0, 0.0])),
		);
		let hits = failing_port
			.recall(None, "cargo", cancel.clone())
			.await
			.expect("failing recall");
		let hit_ids: Vec<String> = hits.iter().map(|hit| hit.id.clone()).collect();
		assert_eq!(hit_ids, baseline_ids, "failing backend keeps FTS order");
		let stored = failing_port
			.retain(None, &items, cancel.clone())
			.await
			.expect("retain succeeds despite embedding failure");
		assert_eq!(stored, 2);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn retain_captures_ids_and_embeds_after_commit() {
		let dir = temp_dir();
		let embedding = Arc::new(FixedEmbeddingPort::new(&[1.0, 0.0, 0.0]));
		let port = SqliteMemoryPort::with_embeddings(dir.clone(), embedding.clone());
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		let items =
			vec![MemoryItem { content: "build uses cargo".to_string(), context: None }, MemoryItem {
				content: "deploy uses scripts".to_string(),
				context: Some("ops".to_string()),
			}];
		assert_eq!(
			port
				.retain(None, &items, cancel.clone())
				.await
				.expect("retain"),
			2
		);
		let store = port.open_store().expect("store");
		let records = store.recall("build", None, None).expect("recall record");
		assert_eq!(records.len(), 1);
		let stored = store
			.load_visible_embeddings(None, "test-model")
			.expect("load embeddings")
			.expect("under caps");
		assert_eq!(stored.len(), 2, "both retained ids captured and embedded");
		let ids: Vec<String> = stored.iter().map(|entry| entry.memory_id.clone()).collect();
		assert!(ids.contains(&records[0].id), "embedding keyed by MemoryRecord.id: {ids:?}");
		assert_eq!(stored[0].vector, vec![1.0, 0.0, 0.0]);
		let kinds = embedding
			.kinds
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.clone();
		assert_eq!(kinds.len(), 2);
		assert!(kinds.iter().all(|kind| *kind == EmbedKind::Document));
		let hits = port
			.recall(None, "build", cancel.clone())
			.await
			.expect("recall hybrid");
		assert_eq!(hits.len(), 2, "hybrid recall returns lexical + semantic rows");
		assert_eq!(hits[0].id, records[0].id);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn lexical_hit_without_embeddings_triggers_bounded_backfill() {
		let dir = temp_dir();
		let embedding = Arc::new(FixedEmbeddingPort::new(&[1.0, 0.0, 0.0]));
		let port = SqliteMemoryPort::with_embeddings(dir.clone(), embedding);
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		let cargo_id = {
			let store = port.open_store().expect("store");
			let cargo = store
				.add(&input(Scope::User, None, "cargo build note"))
				.expect("cargo");
			store
				.add(&input(Scope::User, None, "alpha note"))
				.expect("alpha");
			store
				.add(&input(Scope::User, None, "beta note"))
				.expect("beta");
			cargo.id
		};
		// Lexical hit only, zero embeddings stored: the backfill gate must
		// not short-circuit on the non-empty FTS result — one bounded
		// batch runs and the retry surfaces all three records.
		let hits = port
			.recall(None, "cargo", cancel.clone())
			.await
			.expect("recall");
		assert_eq!(hits.len(), 3, "backfilled then retried: {hits:?}");
		assert!(hits.iter().any(|hit| hit.id == cargo_id), "{hits:?}");
		let store = port.open_store().expect("store");
		let embedded: i64 = store
			.lock()
			.query_row("SELECT COUNT(*) FROM memory_embeddings", [], |row| row.get(0))
			.expect("embedding count");
		assert_eq!(embedded, 3);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn backfill_failure_timeout_and_cancel_fall_back_to_fts() {
		let dir = temp_dir();
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		// Document-embedding failure: the query embedding succeeds, the
		// backfill fails silently, and the lexical hit is returned as-is.
		let failing = SqliteMemoryPort::with_embeddings(
			dir.clone(),
			Arc::new(FixedEmbeddingPort::failing_documents(&[1.0, 0.0, 0.0])),
		);
		failing
			.open_store()
			.expect("store")
			.add(&input(Scope::User, None, "cargo build note"))
			.expect("add");
		let hits = failing
			.recall(None, "cargo", cancel.clone())
			.await
			.expect("recall falls back to FTS");
		assert_eq!(hits.len(), 1);
		assert!(hits[0].body.contains("cargo"), "{hits:?}");
		{
			let store = failing.open_store().expect("store");
			let embedded: i64 = store
				.lock()
				.query_row("SELECT COUNT(*) FROM memory_embeddings", [], |row| row.get(0))
				.expect("embedding count");
			assert_eq!(embedded, 0, "failed backfill stores nothing");
		}
		// Timeout: a slow backend exceeds the explicit budget -> false.
		let slow = SqliteMemoryPort::with_embeddings(
			dir.clone(),
			Arc::new(FixedEmbeddingPort::slow(&[1.0, 0.0, 0.0], Duration::from_secs(5))),
		);
		assert!(
			!slow
				.backfill_embeddings_with_budget(
					None,
					"test-model".to_string(),
					EMBED_BACKFILL_LIMIT,
					&cancel,
					Duration::from_millis(50),
				)
				.await,
			"timed-out backfill stores nothing"
		);
		// Cancelled before start -> false without touching the backend.
		let (_cancel_tx2, cancelled) = tokio::sync::watch::channel(true);
		assert!(
			!slow
				.backfill_embeddings(None, "test-model".to_string(), EMBED_BACKFILL_LIMIT, &cancelled)
				.await
		);
		{
			let store = slow.open_store().expect("store");
			let embedded: i64 = store
				.lock()
				.query_row("SELECT COUNT(*) FROM memory_embeddings", [], |row| row.get(0))
				.expect("embedding count");
			assert_eq!(embedded, 0);
		}
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn memory_edit_rejects_invalid_importance_without_partial_write() {
		let dir = temp_dir();
		let port = SqliteMemoryPort::new(dir.clone());
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		let items = vec![MemoryItem { content: "original cargo body".to_string(), context: None }];
		assert_eq!(
			port
				.retain(None, &items, cancel.clone())
				.await
				.expect("retain"),
			1
		);
		let hits = port
			.recall(None, "cargo", cancel.clone())
			.await
			.expect("recall");
		assert_eq!(hits.len(), 1);
		let id = hits[0].id.clone();
		for bad in [f64::NAN, 2.0] {
			let error = port
				.memory_edit(
					None,
					MemoryEditOp::Update,
					&id,
					Some("must not apply"),
					Some(bad),
					None,
					cancel.clone(),
				)
				.await
				.expect_err("invalid importance rejected before any write");
			assert_eq!(error.code, ErrorCode::InvalidRequest, "bad={bad}");
			assert!(error.message.contains("importance"), "bad={bad}: {}", error.message);
		}
		let record = port
			.get(None, &id, cancel.clone())
			.await
			.expect("get")
			.expect("record still present");
		assert_eq!(record.body, "original cargo body", "no partial write");
		assert!(
			port
				.recall(None, "must", cancel.clone())
				.await
				.expect("recall must")
				.is_empty(),
			"rejected body never landed"
		);
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn memory_edit_update_reembeds_edited_record_for_semantic_recall() {
		let dir = temp_dir();
		let embedding = Arc::new(FixedEmbeddingPort::new(&[1.0, 0.0, 0.0]));
		let port = SqliteMemoryPort::with_embeddings(dir.clone(), embedding.clone());
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		let items = vec![
			MemoryItem { content: "alpha rocket checklist".to_string(), context: None },
			MemoryItem { content: "beta ocean checklist".to_string(), context: None },
		];
		assert_eq!(
			port
				.retain(None, &items, cancel.clone())
				.await
				.expect("retain"),
			2
		);
		let (first_id, second_id) = {
			let store = port.open_store().expect("store");
			let first = store.recall("alpha", None, None).expect("first");
			let second = store.recall("beta", None, None).expect("second");
			assert_eq!(first.len(), 1);
			assert_eq!(second.len(), 1);
			let stored = store
				.load_visible_embeddings(None, "test-model")
				.expect("load embeddings")
				.expect("under caps");
			assert_eq!(stored.len(), 2, "both records embedded before the edit");
			(first[0].id.clone(), second[0].id.clone())
		};
		let inputs_before = embedding
			.inputs
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.len();

		let message = port
			.memory_edit(
				None,
				MemoryEditOp::Update,
				&first_id,
				Some("gamma satellite telemetry"),
				None,
				None,
				cancel.clone(),
			)
			.await
			.expect("edit");
		assert_eq!(message, format!("Memory {first_id} updated."));
		{
			let inputs = embedding
				.inputs
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.clone();
			assert_eq!(inputs.len(), inputs_before + 1, "exactly one re-embed: {inputs:?}");
			assert_eq!(inputs.last().map(String::as_str), Some("gamma satellite telemetry"));
			let kinds = embedding
				.kinds
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.clone();
			assert_eq!(kinds.last(), Some(&EmbedKind::Document));
		}
		let record = port
			.get(None, &first_id, cancel.clone())
			.await
			.expect("get")
			.expect("edited record present");
		assert_eq!(record.body, "gamma satellite telemetry");

		// "zebra" is lexically absent from every body: only semantic recall
		// can find the edited record, and only if the edit re-embedded it
		// (the other record's embedding alone would suppress backfill).
		let hits = port
			.recall(None, "zebra", cancel.clone())
			.await
			.expect("recall");
		assert_eq!(hits.len(), 2, "edited record kept semantic coverage: {hits:?}");
		assert!(
			hits
				.iter()
				.any(|hit| hit.id == first_id && hit.body == "gamma satellite telemetry"),
			"{hits:?}"
		);
		assert!(hits.iter().any(|hit| hit.id == second_id), "{hits:?}");

		// Unchanged-content and importance-only edits skip the re-embed and
		// keep the still-valid embedding.
		let inputs_before = embedding
			.inputs
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.len();
		port
			.memory_edit(
				None,
				MemoryEditOp::Update,
				&first_id,
				Some("gamma satellite telemetry"),
				None,
				None,
				cancel.clone(),
			)
			.await
			.expect("unchanged edit");
		port
			.memory_edit(None, MemoryEditOp::Update, &first_id, None, Some(0.5), None, cancel.clone())
			.await
			.expect("importance-only edit");
		{
			let inputs = embedding
				.inputs
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.clone();
			assert_eq!(inputs.len(), inputs_before, "unchanged edits never re-embed: {inputs:?}");
			let store = port.open_store().expect("store");
			let stored = store
				.load_visible_embeddings(None, "test-model")
				.expect("load embeddings")
				.expect("under caps");
			assert_eq!(stored.len(), 2, "valid embeddings preserved: {stored:?}");
			assert!(stored.iter().any(|entry| entry.memory_id == first_id), "{stored:?}");
		}
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn memory_edit_update_keeps_edit_when_reembed_fails() {
		let dir = temp_dir();
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		let good = SqliteMemoryPort::with_embeddings(
			dir.clone(),
			Arc::new(FixedEmbeddingPort::new(&[1.0, 0.0, 0.0])),
		);
		let items = vec![
			MemoryItem { content: "alpha rocket checklist".to_string(), context: None },
			MemoryItem { content: "beta ocean checklist".to_string(), context: None },
		];
		assert_eq!(
			good
				.retain(None, &items, cancel.clone())
				.await
				.expect("retain"),
			2
		);
		let first_id = {
			let store = good.open_store().expect("store");
			let first = store.recall("alpha", None, None).expect("first");
			assert_eq!(first.len(), 1);
			first[0].id.clone()
		};

		// Document embedding fails after the edit commits: the edit is kept
		// (best-effort) and the edited record keeps the invalidated
		// no-embedding state while the untouched record keeps its vector.
		let failing = SqliteMemoryPort::with_embeddings(
			dir.clone(),
			Arc::new(FixedEmbeddingPort::failing_documents(&[1.0, 0.0, 0.0])),
		);
		let message = failing
			.memory_edit(
				None,
				MemoryEditOp::Update,
				&first_id,
				Some("gamma satellite telemetry"),
				None,
				None,
				cancel.clone(),
			)
			.await
			.expect("edit kept despite re-embed failure");
		assert_eq!(message, format!("Memory {first_id} updated."));
		let record = failing
			.get(None, &first_id, cancel.clone())
			.await
			.expect("get")
			.expect("edited record present");
		assert_eq!(record.body, "gamma satellite telemetry");
		{
			let store = failing.open_store().expect("store");
			let stored = store
				.load_visible_embeddings(None, "test-model")
				.expect("load embeddings")
				.expect("under caps");
			assert_eq!(stored.len(), 1, "only the untouched record stays embedded: {stored:?}");
			assert!(!stored.iter().any(|entry| entry.memory_id == first_id), "{stored:?}");
		}
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn reflect_uses_hybrid_recall_via_embedding_port() {
		let dir = temp_dir();
		let embedding = Arc::new(FixedEmbeddingPort::new(&[1.0, 0.0, 0.0]));
		let port = SqliteMemoryPort::with_embeddings(dir.clone(), embedding);
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		let items =
			vec![MemoryItem { content: "rocket launch checklist".to_string(), context: None }];
		assert_eq!(
			port
				.retain(None, &items, cancel.clone())
				.await
				.expect("retain"),
			1
		);
		// "zebra" is a pure lexical miss: only hybrid semantic recall finds it.
		let reflected = port
			.reflect(None, "zebra", None, cancel.clone())
			.await
			.expect("reflect");
		assert!(reflected.contains("Based on recalled memories"), "{reflected}");
		assert!(reflected.contains("rocket launch checklist"), "{reflected}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn reflect_forwards_limit_not_store_default() {
		let dir = temp_dir();
		let port = SqliteMemoryPort::new(dir.clone());
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		{
			let store = port.open_store().expect("store");
			for index in 0..25 {
				store
					.add(&input(Scope::User, None, &format!("alpha note {index}")))
					.expect("add");
			}
		}
		let reflected = port
			.reflect(None, "alpha", None, cancel.clone())
			.await
			.expect("reflect");
		// 25 > DEFAULT_RECALL_LIMIT (20): the forwarded MAX bound applies.
		assert_eq!(reflected.matches("\n- [").count(), 25, "reflect forwards its limit: {reflected}");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn recall_limit_is_propagated_and_bounds_backfill_batch() {
		let dir = temp_dir();
		let embedding = Arc::new(FixedEmbeddingPort::new(&[1.0, 0.0, 0.0]));
		let port = SqliteMemoryPort::with_embeddings(dir.clone(), embedding);
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		{
			let store = port.open_store().expect("store");
			for index in 0..12 {
				store
					.add(&input(Scope::User, None, &format!("limit note {index}")))
					.expect("add");
			}
		}
		// Disabled embeddings: SQL limit is honored (3 of 12 records), not
		// the old hardcoded MAX_RECALL_LIMIT (50).
		let lexical = SqliteMemoryPort::new(dir.clone());
		let hits = lexical
			.recall_with_limit(None, "limit note", 3, cancel.clone())
			.await
			.expect("limited recall");
		assert_eq!(hits.len(), 3, "limit reaches the SQL query: {hits:?}");
		// Query miss with embeddings: the backfill batch is bounded by the
		// caller limit (3), not always EMBED_BACKFILL_LIMIT (8).
		let hits = port
			.recall_with_limit(None, "zebra", 3, cancel.clone())
			.await
			.expect("limited backfill recall");
		assert!(hits.len() <= 3, "returned hits respect limit: {hits:?}");
		let store = port.open_store().expect("store");
		let embedded: i64 = store
			.lock()
			.query_row("SELECT COUNT(*) FROM memory_embeddings", [], |row| row.get(0))
			.expect("embedding count");
		assert_eq!(embedded, 3, "backfill batch respects caller limit");
		let _ = fs::remove_dir_all(&dir);
	}

	#[tokio::test]
	async fn recall_miss_backfills_at_most_bounded_batch() {
		let dir = temp_dir();
		let embedding = Arc::new(FixedEmbeddingPort::new(&[1.0, 0.0, 0.0]));
		let port = SqliteMemoryPort::with_embeddings(dir.clone(), embedding);
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		{
			let store = port.open_store().expect("store");
			for index in 0..(EMBED_BACKFILL_LIMIT + 2) {
				store
					.add(&input(Scope::User, None, &format!("note {index}")))
					.expect("add");
			}
		}
		let hits = port
			.recall(None, "zebra", cancel.clone())
			.await
			.expect("recall miss");
		assert_eq!(hits.len(), EMBED_BACKFILL_LIMIT, "backfill batch is bounded");
		let store = port.open_store().expect("store");
		let embedded: i64 = store
			.lock()
			.query_row("SELECT COUNT(*) FROM memory_embeddings", [], |row| row.get(0))
			.expect("embedding count");
		assert_eq!(embedded, EMBED_BACKFILL_LIMIT as i64);
		// A later recall now has semantic hits, so no extra backfill runs:
		// the per-call batch stays bounded and repeat calls do not embed the
		// remaining rows.
		let hits = port
			.recall(None, "zebra", cancel.clone())
			.await
			.expect("recall miss 2");
		assert_eq!(hits.len(), EMBED_BACKFILL_LIMIT);
		let embedded: i64 = store
			.lock()
			.query_row("SELECT COUNT(*) FROM memory_embeddings", [], |row| row.get(0))
			.expect("embedding count 2");
		assert_eq!(embedded, EMBED_BACKFILL_LIMIT as i64);
		let _ = fs::remove_dir_all(&dir);
	}
}
