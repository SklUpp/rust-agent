//! Concrete durable session owner.
//!
//! One synchronous [`SqliteStore`] lives on a dedicated thread; every caller —
//! including the async agent loop — sends a job and awaits its result. SQLite
//! work therefore never runs on a Tokio worker, and every observed write either
//! commits or returns its error to the caller. A write whose await is cancelled
//! after enqueue may still commit: [`WriteTracker`] reports that unknown outcome
//! and the job is never retried.
//!
//! [`DurableSession`] implements [`pi_agent::DurableBoundary`] for the live
//! loop and exposes the small synchronous surface [`crate::session::SessionStore`]
//! needs. It is the only live session authority: no JSONL journal is written
//! beside it.

use std::{
	collections::{BTreeMap, HashMap, HashSet, VecDeque},
	fs::{File, OpenOptions},
	io,
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex,
		mpsc::{self, Sender},
	},
	thread::JoinHandle,
	time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use pi_agent::CompactionReport;
use pi_agent::{
	ChildDurability, ChildDurabilityFactory, DeliveredPeerMessage, DeliveredWorkerResult,
	DurableBoundary, DurableError,
	WorkerCompletionSink, WorkerIdentity,
	state::{Message, Role, StopReason, ToolCall, ToolResult},
};
use rusqlite::{OpenFlags, OptionalExtension as _};
use serde_json::Value;
use tokio::runtime::{Handle, RuntimeFlavor};
use xxhash_rust::xxh64::xxh64;

use crate::{
	output,
	session::{
		ContentPart as SessionPart, MessageContent, MessageEntry, SessionEntry, SessionHeader,
		SessionMessage, Usage, derive_turn_history,
	},
	session_store::{
		ExecutionRecord, NewBranch, NewDelivery, NewIntent, NewMessage, NewSession, NewTaskAdmission,
		SessionRecord, SqliteStore, StoreError, StoreResult, UnresolvedIntent, WorkerCompletion,
	},
};

/// Stable same-UID coordination root for session writer leases. Shared across
/// every program of this UID; not split by runtime env overrides. Tests use
/// [`SessionWriterLease::acquire_in`] with an explicit private root.
fn default_session_lock_root() -> io::Result<PathBuf> {
	let home = std::env::var_os("HOME")
		.filter(|value| !value.is_empty())
		.or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
		.map(PathBuf::from);
	resolve_session_lock_root(home)
}

/// Pure resolver so tests never mutate the process-wide `HOME`.
fn resolve_session_lock_root(home: Option<PathBuf>) -> io::Result<PathBuf> {
	home.map(|home| home.join(".aragent").join("run").join("session-writer"))
		.ok_or_else(|| {
			io::Error::new(
				io::ErrorKind::NotFound,
				"cannot resolve session writer lock root; HOME is unset",
			)
		})
}

fn canonical_db_identity(db_path: &Path) -> PathBuf {
	pi_agent::workspace_writer::canonical_identity(db_path)
}

fn lock_key_hash(canonical_db: &Path) -> String {
	#[cfg(unix)]
	{
		use std::os::unix::ffi::OsStrExt;
		format!("{:016x}", xxh64(canonical_db.as_os_str().as_bytes(), 0))
	}
	#[cfg(not(unix))]
	{
		format!("{:016x}", xxh64(canonical_db.to_string_lossy().as_bytes(), 0))
	}
}

fn ensure_private_lock_dir(dir: &Path) -> io::Result<()> {
	std::fs::create_dir_all(dir)?;
	let metadata = std::fs::symlink_metadata(dir)?;
	if metadata.file_type().is_symlink() {
		return Err(io::Error::new(
			io::ErrorKind::PermissionDenied,
			format!("{} is a symlink; refusing to use it as a lock root", dir.display()),
		));
	}
	if !metadata.is_dir() {
		return Err(io::Error::new(
			io::ErrorKind::NotADirectory,
			format!("{} is not a directory", dir.display()),
		));
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::{MetadataExt, PermissionsExt};
		// SAFETY: geteuid has no preconditions.
		let uid = unsafe { libc::geteuid() };
		if metadata.uid() != uid {
			return Err(io::Error::new(
				io::ErrorKind::PermissionDenied,
				format!("{} is owned by uid {} not the current user", dir.display(), metadata.uid()),
			));
		}
		let mut permissions = metadata.permissions();
		if permissions.mode() & 0o777 != 0o700 {
			permissions.set_mode(0o700);
			std::fs::set_permissions(dir, permissions)?;
		}
	}
	Ok(())
}

/// Refuse symlink leaves and hard-linked databases. WAL sidecars are
/// path-dependent; multi-link names are outside the cooperative contract.
fn assert_cooperative_db_path(db_path: &Path) -> StoreResult<()> {
	if db_path.as_os_str().is_empty() {
		return Err(StoreError::Validation("session store path must not be empty".to_string()));
	}
	match std::fs::symlink_metadata(db_path) {
		Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
		Err(error) => Err(StoreError::Io(error)),
		Ok(metadata) => {
			if metadata.file_type().is_symlink() {
				return Err(StoreError::Validation(format!(
					"session database {} is a symlink; refusing cooperative writer open",
					db_path.display()
				)));
			}
			if !metadata.is_file() {
				return Err(StoreError::Validation(format!(
					"session database {} is not a regular file",
					db_path.display()
				)));
			}
			#[cfg(unix)]
			{
				use std::os::unix::fs::MetadataExt;
				if metadata.nlink() > 1 {
					return Err(StoreError::Validation(format!(
						"session database {} has multiple hard links; WAL aliases are unsafe",
						db_path.display()
					)));
				}
			}
			Ok(())
		},
	}
}

fn validate_writer_session_id(session_id: &str) -> StoreResult<()> {
	// Lock keys must accept namespaced child ids (`owner:task-1`). Path safety
	// only: empty, `.`/`..`, and separator/control bytes are refused. The lock
	// *filename* is always a hash of the id (never the raw id).
	if session_id.is_empty() || session_id == "." || session_id == ".." {
		return Err(StoreError::Validation(format!(
			"invalid session id `{session_id}` for writer lease"
		)));
	}
	if session_id
		.bytes()
		.any(|b| b == 0 || b == b'/' || b == b'\\' || b == b'\n' || b == b'\r')
	{
		return Err(StoreError::Validation(format!(
			"session id `{session_id}` contains path-unsafe bytes; writer lease refused"
		)));
	}
	Ok(())
}

fn session_lock_file_name(session_id: &str) -> String {
	format!("{:016x}.lock", xxh64(session_id.as_bytes(), 0))
}

/// Exclusive cooperative writer lease for one (canonical database, session id).
///
/// Lock files are permanent (never unlinked). External rename/replace of the
/// database path while owned is outside this guarantee; cooperators that share
/// the same canonical pathname still contend on this lock namespace.
pub struct SessionWriterLease {
	file: File,
	canonical_db: PathBuf,
	session_id: String,
}

impl std::fmt::Debug for SessionWriterLease {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter
			.debug_struct("SessionWriterLease")
			.field("canonical_db", &self.canonical_db)
			.field("session_id", &self.session_id)
			.finish_non_exhaustive()
	}
}

impl SessionWriterLease {
	pub fn canonical_db(&self) -> &Path {
		&self.canonical_db
	}

	pub fn session_id(&self) -> &str {
		&self.session_id
	}

	/// Acquire under the process-wide same-UID lock root.
	pub fn acquire(db_path: &Path, session_id: &str) -> StoreResult<Self> {
		let root = default_session_lock_root().map_err(StoreError::Io)?;
		Self::acquire_in(&root, db_path, session_id)
	}

	/// Test seam: acquire under an explicit private lock root.
	pub fn acquire_in(lock_root: &Path, db_path: &Path, session_id: &str) -> StoreResult<Self> {
		validate_writer_session_id(session_id)?;
		assert_cooperative_db_path(db_path)?;
		let canonical_db = canonical_db_identity(db_path);
		ensure_private_lock_dir(lock_root).map_err(StoreError::Io)?;
		let db_dir = lock_root.join(lock_key_hash(&canonical_db));
		ensure_private_lock_dir(&db_dir).map_err(StoreError::Io)?;
		let lock_path = db_dir.join(session_lock_file_name(session_id));
		let file = open_session_lock_file(&lock_path).map_err(StoreError::Io)?;
		match try_lock_exclusive(&file) {
			Ok(()) => Ok(Self { file, canonical_db, session_id: session_id.to_string() }),
			Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
				Err(StoreError::Conflict(format!(
					"session {session_id} in {} is already owned by another writer",
					canonical_db.display()
				)))
			},
			Err(error) => Err(StoreError::Io(error)),
		}
	}
}

impl Drop for SessionWriterLease {
	fn drop(&mut self) {
		#[cfg(unix)]
		{
			use std::os::unix::io::AsRawFd;
			// SAFETY: descriptor valid until `file` drops below.
			unsafe {
				libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
			}
		}
	}
}

fn open_session_lock_file(path: &Path) -> io::Result<File> {
	let mut options = OpenOptions::new();
	options.read(true).write(true).create(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::OpenOptionsExt;
		options
			.mode(0o600)
			.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
	}
	options.open(path)
}

#[cfg(unix)]
fn try_lock_exclusive(file: &File) -> io::Result<()> {
	use std::os::unix::io::AsRawFd;
	// SAFETY: descriptor owned by `file`.
	if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
		Ok(())
	} else {
		Err(io::Error::last_os_error())
	}
}

#[cfg(not(unix))]
fn try_lock_exclusive(_file: &File) -> io::Result<()> {
	Err(io::Error::new(
		io::ErrorKind::Unsupported,
		"session writer leases need POSIX flock on this platform",
	))
}

/// One job on the writer thread. The reply channel is already captured by the
/// closure, so sending or awaiting the reply can never reorder a write.
type Job = Box<dyn FnOnce(&mut SqliteStore) + Send>;

/// Observable terminal state of one enqueued writer job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
	/// The writer thread ran the job and it returned `Ok`.
	Committed,
	/// The writer thread ran the job and it returned `Err`.
	Failed,
	/// No result was observed: the awaiting caller was cancelled or timed out,
	/// or the writer stopped before replying. The job may still commit.
	Unknown,
}

/// Handle that observes one enqueued job independently of its await.
///
/// Starts pending (no outcome). Dropping a cancelled
/// [`DurableWriter::call_async_tracked`] future marks it
/// [`WriteOutcome::Unknown`]; if the writer thread applies the job later the
/// state advances to `Committed`/`Failed`. The job is never retried.
#[derive(Debug, Clone, Default)]
pub struct WriteTracker {
	state: Arc<Mutex<Option<WriteOutcome>>>,
}

impl WriteTracker {
	/// Terminal state, or `None` while the job has not been settled (including a
	/// job that `send` rejected, so it never ran).
	#[must_use]
	pub fn outcome(&self) -> Option<WriteOutcome> {
		*lock(&self.state)
	}

	fn settle(&self, outcome: WriteOutcome) {
		*lock(&self.state) = Some(outcome);
	}

	fn settle_if_pending(&self, outcome: WriteOutcome) {
		let mut state = lock(&self.state);
		if state.is_none() {
			*state = Some(outcome);
		}
	}
}

/// Marks a cancelled in-flight call whose outcome is not yet known.
struct CancelGuard {
	tracker: WriteTracker,
	armed: bool,
}

impl Drop for CancelGuard {
	fn drop(&mut self) {
		if self.armed {
			self.tracker.settle_if_pending(WriteOutcome::Unknown);
		}
	}
}

/// Handle to the dedicated SQLite writer thread.
///
/// The root session lease lives here so every child/completion Arc keeps
/// exclusivity until queued jobs drain. [`Drop`] joins the writer thread on a
/// non-writer thread, then field teardown releases the lease.
pub struct DurableWriter {
	/// `mpsc::Sender` is not guaranteed `Sync` on every toolchain; the mutex
	/// makes the handle explicitly shareable by concurrent tool tasks.
	sender: Mutex<Option<Sender<Job>>>,
	join: Mutex<Option<JoinHandle<()>>>,
	/// Root session exclusivity. Held for the writer lifetime; children share
	/// this Arc and must not reacquire the same lock file.
	root_lease: Arc<SessionWriterLease>,
	db_path: PathBuf,
}

impl std::fmt::Debug for DurableWriter {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter
			.debug_struct("DurableWriter")
			.field("db_path", &self.db_path)
			.finish_non_exhaustive()
	}
}

impl DurableWriter {
	/// Open the database after the caller has acquired the root session lease.
	/// The lease is stored inside this writer so drain completes before unlock.
	pub fn open(path: impl Into<PathBuf>, root_lease: SessionWriterLease) -> StoreResult<Self> {
		let path = path.into();
		assert_cooperative_db_path(&path)?;
		let mut store = SqliteStore::open(&path)?;
		let (sender, receiver) = mpsc::channel::<Job>();
		// Writer thread captures only store/receiver — never joins itself.
		let join = std::thread::Builder::new()
			.name("omp-session-store".to_string())
			.spawn(move || {
				while let Ok(job) = receiver.recv() {
					job(&mut store);
				}
			})
			.map_err(|error| {
				StoreError::Io(std::io::Error::new(
					error.kind(),
					format!("cannot spawn session store writer: {error}"),
				))
			})?;
		Ok(Self {
			sender: Mutex::new(Some(sender)),
			join: Mutex::new(Some(join)),
			root_lease: Arc::new(root_lease),
			db_path: path,
		})
	}

	#[must_use]
	pub fn db_path(&self) -> &Path {
		&self.db_path
	}

	#[must_use]
	pub fn root_lease(&self) -> Arc<SessionWriterLease> {
		Arc::clone(&self.root_lease)
	}

	fn send(&self, job: Job) -> StoreResult<()> {
		let sender = lock(&self.sender);
		let Some(sender) = sender.as_ref() else {
			return Err(StoreError::Io(std::io::Error::new(
				std::io::ErrorKind::BrokenPipe,
				"session store writer stopped",
			)));
		};
		sender.send(job).map_err(|_| {
			StoreError::Io(std::io::Error::new(
				std::io::ErrorKind::BrokenPipe,
				"session store writer stopped",
			))
		})
	}

	/// Queue a no-op job and wait for it. Every write enqueued before this call
	/// has been applied by the writer thread when it returns, so a subsequent
	/// read on any connection observes them.
	pub fn barrier(&self) -> StoreResult<()> {
		let (reply, receiver) = mpsc::channel();
		self.send(Box::new(move |_store| {
			let _ = reply.send(());
		}))?;
		receiver.recv().map_err(|_| {
			// Enqueued but never reported: queued writes may or may not have
			// been applied.
			StoreError::UnknownOutcome(
				"session store writer stopped before reporting the barrier".to_string(),
			)
		})
	}

	/// Blocking call for the synchronous session manager. The SQLite work still
	/// happens on the writer thread; this thread only waits for the reply.
	pub fn call<T: Send + 'static>(
		&self,
		operation: impl FnOnce(&mut SqliteStore) -> StoreResult<T> + Send + 'static,
	) -> StoreResult<T> {
		let (reply, receiver) = mpsc::channel();
		self.send(Box::new(move |store| {
			let _ = reply.send(operation(store));
		}))?;
		receiver.recv().map_err(|_| {
			// Enqueued but never reported: the write may have committed.
			StoreError::UnknownOutcome(
				"session store writer stopped before reporting the write outcome".to_string(),
			)
		})?
	}

	/// Async call for the agent loop. No Tokio worker blocks on SQLite.
	///
	/// Once the job is enqueued, cancelling this future (timeout, `select!`,
	/// drop) does not cancel the write: it may still commit. Use
	/// [`Self::call_async_tracked`] to observe that unknown outcome. A job that
	/// fails inside `send` was never enqueued and definitely did not run.
	pub async fn call_async<T: Send + 'static>(
		&self,
		operation: impl FnOnce(&mut SqliteStore) -> StoreResult<T> + Send + 'static,
	) -> StoreResult<T> {
		self
			.call_async_tracked(WriteTracker::default(), operation)
			.await
	}

	/// Cancellation-aware [`Self::call_async`].
	///
	/// Once the job is enqueued, dropping this future marks `tracker`
	/// [`WriteOutcome::Unknown`]; the job is never retried. When the writer
	/// thread does apply it, the tracker records `Committed`/`Failed`, so a
	/// caller that cancelled can learn after the fact whether the write landed.
	/// A writer that stops before replying yields
	/// [`StoreError::UnknownOutcome`], never a clean failure.
	pub async fn call_async_tracked<T: Send + 'static>(
		&self,
		tracker: WriteTracker,
		operation: impl FnOnce(&mut SqliteStore) -> StoreResult<T> + Send + 'static,
	) -> StoreResult<T> {
		let (reply, receiver) = tokio::sync::oneshot::channel();
		let job_tracker = tracker.clone();
		self.send(Box::new(move |store| {
			let result = operation(store);
			job_tracker.settle(if result.is_ok() {
				WriteOutcome::Committed
			} else {
				WriteOutcome::Failed
			});
			let _ = reply.send(result);
		}))?;
		let mut guard = CancelGuard { tracker, armed: true };
		let received = receiver.await;
		guard.armed = false;
		match received {
			Ok(result) => result,
			Err(_) => {
				guard.tracker.settle_if_pending(WriteOutcome::Unknown);
				Err(StoreError::UnknownOutcome(
					"session store writer stopped before reporting the write outcome".to_string(),
				))
			},
		}
	}
}

impl Drop for DurableWriter {
	fn drop(&mut self) {
		// Close the channel so the writer thread exits after draining. Must not
		// run on the writer thread (it does not hold DurableWriter).
		{
			let mut sender = lock(&self.sender);
			*sender = None;
		}
		if let Some(join) = lock(&self.join).take() {
			let _ = join.join();
		}
		// `root_lease` drops after join: exclusivity covers queued jobs.
	}
}

impl From<StoreError> for DurableError {
	fn from(error: StoreError) -> Self {
		if error.is_unknown_outcome() {
			DurableError::unknown_outcome(error.to_string())
		} else {
			DurableError::new(error.to_string())
		}
	}
}

/// Mutable cursor shared by the loop boundary and the synchronous manager.
#[derive(Debug, Clone)]
struct Cursor {
	/// Active branch id (store branch row).
	branch: String,
	/// Last message id on the active branch, used as the next parent.
	leaf: Option<String>,
}

/// One session's durable handle. Cloning is cheap: all clones share the writer,
/// branch cursor, and message cursor.
///
/// Field order matters: `writer` is declared before `child_lease` so Drop
/// releases the writer Arc (and drains/joins on last ref) before this handle's
/// child-lease Arc. Queued async jobs clone that Arc so exclusivity survives
/// cancel/drop until the writer thread finishes the operation.
#[derive(Debug)]
pub struct DurableSession {
	writer: Arc<DurableWriter>,
	session_id: String,
	cursor: Arc<Mutex<Cursor>>,
	/// Provider tool-call ids whose result row was written together with the
	/// durable outcome. Synthetic/unexecuted tool messages are not in this set.
	written_tools: Arc<Mutex<HashMap<String, usize>>>,
	/// Stable revision (digest) of every conversation message in the last
	/// persisted view. Compaction remaps this by matching the retained tail,
	/// never by lengths alone.
	tracked: Arc<Mutex<Vec<u64>>>,
	/// Durable message id parallel to `tracked`; `None` for runtime-only
	/// messages (system prompt/compaction notice).
	tracked_ids: Arc<Mutex<Vec<Option<String>>>>,
	/// On resume, digests and ids of the stored (or projected) messages. The
	/// first live write aligns the incoming history against them before
	/// appending new messages.
	///
	/// A branch that cannot be projected is still stored as an error, not
	/// raised here: opening is a read and must stay available, while the first
	/// write boundary (before any provider request) fails the turn.
	resume_seed: Arc<Mutex<Option<StoreResult<Vec<(u64, Option<String>)>>>>>,
	written_tool_ids: Arc<Mutex<HashMap<String, VecDeque<String>>>>,
	/// Peer messages already appended by `consume_peer_delivery`, keyed by the
	/// digest of the exact loop message. The next `persist_messages` skips the
	/// append (the row exists) but still records its id in `tracked_ids`.
	preconsumed: Arc<Mutex<HashMap<u64, VecDeque<String>>>>,
	/// Selected compacted projection, mirrored in the session payload.
	projection: Arc<Mutex<Option<StoredProjection>>>,
	/// Last persisted assistant message id on the active branch, updated by
	/// `persist_messages` and amended on terminal abort by `finish_turn`.
	last_assistant_id: Arc<Mutex<Option<String>>>,
	/// Durable recovery epoch handed to every task admission this handle makes.
	producer_generation: u64,
	/// Per-child exclusivity when this handle is a worker session. Root sessions
	/// leave this `None`; root exclusivity lives inside [`DurableWriter`].
	/// Shared as Arc so every queued writer job retains ownership until the
	/// operation completes — dropping the DurableSession alone must not unlock
	/// while a cancelled child's job is still pending.
	/// Declared last so Drop releases this Arc after the writer Arc.
	child_lease: Option<Arc<SessionWriterLease>>,
}

fn empty_session_fields(
	writer: Arc<DurableWriter>,
	session_id: String,
	branch: String,
	leaf: Option<String>,
	producer_generation: u64,
	child_lease: Option<Arc<SessionWriterLease>>,
	projection: Option<StoredProjection>,
	resume_seed: Option<StoreResult<Vec<(u64, Option<String>)>>>,
) -> DurableSession {
	DurableSession {
		writer,
		session_id,
		cursor: Arc::new(Mutex::new(Cursor { branch, leaf })),
		written_tools: Arc::new(Mutex::new(HashMap::new())),
		written_tool_ids: Arc::new(Mutex::new(HashMap::new())),
		preconsumed: Arc::new(Mutex::new(HashMap::new())),
		tracked: Arc::new(Mutex::new(Vec::new())),
		tracked_ids: Arc::new(Mutex::new(Vec::new())),
		projection: Arc::new(Mutex::new(projection)),
		resume_seed: Arc::new(Mutex::new(resume_seed)),
		last_assistant_id: Arc::new(Mutex::new(None)),
		producer_generation,
		child_lease,
	}
}

/// The selected compressed conversation: archive rows referenced by id plus
/// runtime-only synthetic messages (the compaction notice). Full archive rows
/// remain in SQLite; no message body is duplicated except the synthetic
/// notice.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct StoredProjection {
	#[serde(default)]
	pub kept: Vec<String>,
	#[serde(default)]
	pub synthetic: Vec<Value>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub anchor: Option<String>,
	/// Tool-result content rewritten in place (supersede prune / shake), keyed
	/// by durable message id. Archive rows stay immutable; replay overlays these.
	#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
	pub rewrites: BTreeMap<String, String>,
	/// Content-only rewrite retained the full branch replay (guidance, branch
	/// summaries, custom entries) instead of selecting `kept` messages.
	#[serde(default, skip_serializing_if = "std::ops::Not::not")]
	pub preserve_branch: bool,
}

/// Structured provenance for one compaction entry.
///
/// Stored in the entry's `details` (the same place `tokensBefore` /
/// `messagesRemoved` already live) so a reload can reconstruct what was
/// compacted, how, and which anchor row the projection starts from without
/// scraping free text. Unknown/legacy entries parse to all-`None` fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompactionProvenance {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub method: Option<String>,
	#[serde(
		default,
		rename = "tokensBefore",
		skip_serializing_if = "Option::is_none"
	)]
	pub tokens_before: Option<u64>,
	#[serde(
		default,
		rename = "tokensAfter",
		skip_serializing_if = "Option::is_none"
	)]
	pub tokens_after: Option<u64>,
	#[serde(
		default,
		rename = "messagesRemoved",
		skip_serializing_if = "Option::is_none"
	)]
	pub messages_removed: Option<u64>,
	/// Summary text for summarizer-class compactions; the notice text for
	/// local prune/shake passes.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub summary: Option<String>,
	/// Archive anchor: the compaction entry whose projection `kept`/`rewrites`
	/// start from (`firstKeptEntryId` in the caller's result shape).
	#[serde(
		default,
		rename = "firstKeptEntryId",
		skip_serializing_if = "Option::is_none"
	)]
	pub first_kept: Option<String>,
}

impl CompactionProvenance {
	/// Extract provenance from a persisted compaction entry.
	#[must_use]
	pub fn from_entry(entry: &SessionEntry) -> Option<Self> {
		if entry.kind != "custom_message"
			|| entry.extra.get("customType").and_then(Value::as_str) != Some("compaction")
		{
			return None;
		}
		let details = entry.extra.get("details");
		let field_str = |key: &str| {
			details
				.and_then(|details| details.get(key))
				.and_then(Value::as_str)
				.map(str::to_string)
		};
		let field_u64 = |key: &str| details.and_then(|details| details.get(key)).and_then(Value::as_u64);
		let method = field_str("method").or_else(|| Some("summary".to_string()));
		let summary = field_str("summary").or_else(|| {
			let content = entry.extra.get("content").and_then(Value::as_str)?;
			// Local prune/shake entries store their notice as `content`; only
			// summarizer-class methods own a model summary there.
			(method.as_deref() == Some("summary")).then(|| content.to_string())
		});
		let provenance = Self {
			method,
			tokens_before: field_u64("tokensBefore"),
			tokens_after: field_u64("tokensAfter"),
			messages_removed: field_u64("messagesRemoved"),
			summary,
			first_kept: field_str("firstKeptEntryId"),
		};
		(provenance.method.is_some()
			|| provenance.tokens_before.is_some()
			|| provenance.messages_removed.is_some()
			|| provenance.summary.is_some())
		.then_some(provenance)
	}

	/// Merge provenance into a compaction entry's `details`, preserving fields
	/// the caller already wrote. Idempotent: a replayed legacy entry gains the
	/// fields it was missing without dropping its own.
	pub fn apply_to_entry(&self, entry: &mut SessionEntry) {
		if !entry.extra.is_object() {
			entry.extra = Value::Object(serde_json::Map::new());
		}
		let Some(extra) = entry.extra.as_object_mut() else {
			return;
		};
		extra
			.entry("details")
			.or_insert_with(|| Value::Object(serde_json::Map::new()));
		let Some(details) = extra.get_mut("details").and_then(Value::as_object_mut) else {
			return;
		};
		if let Some(method) = &self.method {
			details.entry("method").or_insert_with(|| Value::String(method.clone()));
		}
		if let Some(tokens) = self.tokens_before {
			details.entry("tokensBefore").or_insert_with(|| Value::from(tokens));
		}
		if let Some(tokens) = self.tokens_after {
			details.entry("tokensAfter").or_insert_with(|| Value::from(tokens));
		}
		if let Some(removed) = self.messages_removed {
			details.entry("messagesRemoved").or_insert_with(|| Value::from(removed));
		}
		if let Some(summary) = &self.summary
			&& self.method.as_deref() == Some("summary")
		{
			details.entry("summary").or_insert_with(|| Value::String(summary.clone()));
		}
		if let Some(anchor) = &self.first_kept {
			details.entry("firstKeptEntryId").or_insert_with(|| Value::String(anchor.clone()));
		}
	}
}

/// Runtime-only synthetic prefix for a compaction projection: everything the
/// next run must replay that has no archive row (the prune notice). Leading
/// system messages are excluded — the next run re-injects the system prompt.
fn compaction_synthetic_prefix(
	messages: &[pi_agent::Message],
	kept_at: usize,
) -> Result<Vec<Value>, DurableError> {
	let mut synthetic = Vec::new();
	for message in messages.iter().take(kept_at) {
		if message.role == Role::System {
			continue;
		}
		synthetic.push(
			serde_json::to_value(message).map_err(|error| DurableError::new(error.to_string()))?,
		);
	}
	Ok(synthetic)
}

/// Overlay in-place compaction rewrites onto archived entries.
///
/// Archive rows stay immutable, so replay applies the selected projection's
/// rewrite map by durable id. Inline images survive: a tool result that already
/// carried image parts keeps them and gains the rewritten text part, matching
/// the live loop's shake output.
pub(crate) fn apply_projection_rewrites(
	entries: &mut [MessageEntry],
	rewrites: &BTreeMap<String, String>,
) {
	if rewrites.is_empty() {
		return;
	}
	for entry in entries {
		let Some(content) = rewrites.get(&entry.id) else {
			continue;
		};
		let images: Vec<SessionPart> = entry
			.message
			.content
			.parts()
			.into_iter()
			.filter(SessionPart::is_image)
			.collect();
		entry.message.content = if images.is_empty() {
			MessageContent::Text(content.clone())
		} else {
			let mut parts = Vec::with_capacity(images.len() + 1);
			parts.push(SessionPart::text(content.clone()));
			parts.extend(images);
			MessageContent::Parts(parts)
		};
	}
}

pub(crate) struct LoadedParts {
	pub branch_id: String,
	pub leaf: Option<String>,
	pub entries: Vec<SessionEntry>,
	/// Active-branch path including non-message markers (`reset_boundary`).
	pub branch_path: Vec<SessionEntry>,
	pub messages: Vec<MessageEntry>,
	pub branch_messages: Vec<MessageEntry>,
	pub header: Option<SessionHeader>,
	pub projection: Option<StoredProjection>,
}

/// Session state loaded from the authoritative database.
#[derive(Debug)]
pub struct LoadedSession {
	pub header: SessionHeader,
	pub branch_id: String,
	pub leaf: Option<String>,
	/// Every entry in the session, all branches included.
	pub entries: Vec<SessionEntry>,
	pub messages: Vec<MessageEntry>,
	/// Entries on the active branch only, oldest first.
	pub branch_messages: Vec<MessageEntry>,
	/// Selected compacted projection, when one is persisted.
	pub projection: Option<StoredProjection>,
}

impl DurableSession {
	/// Open the writer and create a new session plus its root branch in one
	/// transaction. Acquires the exclusive cooperative writer lease first.
	pub fn create(db_path: impl Into<PathBuf>, header: SessionHeader) -> StoreResult<Self> {
		let db_path = db_path.into();
		let session_id = header.id.clone();
		let lease = SessionWriterLease::acquire(&db_path, &session_id)?;
		let writer = Arc::new(DurableWriter::open(db_path, lease)?);
		let branch_id = root_branch_id(&session_id);
		let payload = serde_json::to_value(&header)?;
		let parent_session_id = header.parent_session.clone();
		let session = NewSession {
			id: session_id.clone(),
			parent_session_id: None,
			payload,
			initial_branch_id: branch_id.clone(),
			initial_branch_payload: Value::Null,
		};
		writer.call(move |store| {
			// Lineage may name a session in another project's database; the FK
			// only accepts an id that exists here. The header keeps the original.
			let parent =
				parent_session_id.filter(|parent| store.session(parent).ok().flatten().is_some());
			store.create_session(NewSession { parent_session_id: parent, ..session })
		})?;
		let generation = {
			let id = session_id.clone();
			let generation = writer.call(move |store| store.next_producer_generation(&id))?;
			let id = session_id.clone();
			writer.call(move |store| store.set_session_producer_generation(&id, generation))?;
			generation
		};
		Ok(empty_session_fields(writer, session_id, branch_id, None, generation, None, None, None))
	}

	/// Open an existing session or a new one. `None` means the row was absent
	/// and the header was inserted. Acquires exclusivity before any recovery
	/// or mutation; contention returns [`StoreError::Conflict`].
	pub fn open(
		db_path: impl Into<PathBuf>,
		session_id: &str,
		header: SessionHeader,
	) -> StoreResult<(Self, Option<LoadedSession>)> {
		let db_path = db_path.into();
		let lease = SessionWriterLease::acquire(&db_path, session_id)?;
		let writer = Arc::new(DurableWriter::open(db_path, lease)?);
		Self::open_with_writer(writer, session_id, header)
	}

	/// Open on an existing writer thread. Used by the child factory so every
	/// child session shares the root's single SQLite writer. Acquires a
	/// distinct lease for the child session id; never reacquires the root lock.
	fn open_with_writer(
		writer: Arc<DurableWriter>,
		session_id: &str,
		header: SessionHeader,
	) -> StoreResult<(Self, Option<LoadedSession>)> {
		let id = session_id.to_string();
		let child_lease = if writer.root_lease().session_id() == id {
			None
		} else {
			Some(Arc::new(SessionWriterLease::acquire(writer.db_path(), &id)?))
		};
		let existing = {
			let id = id.clone();
			writer.call(move |store| store.session(&id))?
		};
		let generation = {
			let id = id.clone();
			writer.call(move |store| store.next_producer_generation(&id))?
		};
		match existing {
			Some(_) => {
				// Record the epoch this ownership claims before mutating.
				let epoch_id = id.clone();
				writer.call(move |store| store.set_session_producer_generation(&epoch_id, generation))?;
				// Exclusive ownership is proven: recover trailing unresolved
				// intents and close child admissions orphaned by the previous
				// owner before loading. Failure is fatal to writer open.
				let parts = {
					let id = id.clone();
					writer.call(move |store| {
						store.recover_unresolved_intents(&id)?;
						store.abandon_open_task_admissions(&id)?;
						load_parts(store, &id)
					})?
				};
				let mut header = header;
				if let Some(stored) = parts.header {
					header = stored;
				}
				let seed =
					seed_entries(
						&parts.branch_messages,
						parts.projection.as_ref(),
						&parts.messages,
						&parts.branch_path,
					);
				Ok((
					empty_session_fields(
						writer,
						id,
						parts.branch_id.clone(),
						parts.leaf.clone(),
						generation,
						child_lease,
						parts.projection.clone(),
						Some(seed),
					),
					Some(LoadedSession {
						header,
						branch_id: parts.branch_id,
						leaf: parts.leaf,
						entries: parts.entries,
						messages: parts.messages,
						branch_messages: parts.branch_messages,
						projection: parts.projection.clone(),
					}),
				))
			},
			None => {
				let session_id = id.clone();
				let branch_id = root_branch_id(&session_id);
				let payload = serde_json::to_value(&header)?;
				let parent = header.parent_session.clone();
				let create_branch = branch_id.clone();
				writer.call(move |store| {
					let parent = parent.filter(|parent| store.session(parent).ok().flatten().is_some());
					store.create_session(NewSession {
						id: session_id,
						parent_session_id: parent,
						payload,
						initial_branch_id: create_branch,
						initial_branch_payload: Value::Null,
					})
				})?;
				let persist_id = id.clone();
				writer.call(move |store| {
					store.set_session_producer_generation(&persist_id, generation)
				})?;
				Ok((
					empty_session_fields(
						writer,
						id,
						branch_id,
						None,
						generation,
						child_lease,
						None,
						None,
					),
					None,
				))
			},
		}
	}

	#[must_use]
	pub fn session_id(&self) -> &str {
		&self.session_id
	}

	/// Producer epoch claimed when this handle opened the session. Persisted on
	/// the session row and recorded in a child contract at spawn.
	#[must_use]
	pub fn producer_generation(&self) -> u64 {
		self.producer_generation
	}

	#[must_use]
	pub fn active_branch(&self) -> String {
		lock(&self.cursor).branch.clone()
	}

	/// Settle every write already queued on this session's writer.
	///
	/// A read-only snapshot opened on the same database afterwards (fork,
	/// replay) then observes the committed state: the agent loop queues writes
	/// asynchronously, so a fork that only sees `persist_turn_end` is not
	/// enough to prove quiescence.
	pub fn flush(&self) -> StoreResult<()> {
		self.writer.barrier()
	}

	/// Take the branch-scoped stream draft left by an interrupted stream, if
	/// any. Display the text as an interrupted fragment, never as a completed
	/// assistant response, and never convert it into tool calls: drafts carry
	/// text only by construction. Consumes the draft so reopening surfaces it
	/// once.
	pub fn take_recovered_partial(&self) -> StoreResult<Option<String>> {
		let session_id = self.session_id.clone();
		let branch_id = lock(&self.cursor).branch.clone();
		self.writer.call(move |store| {
			let draft = store.stream_draft(&session_id, &branch_id)?;
			if draft.is_some() {
				store.clear_stream_draft(&session_id, &branch_id)?;
			}
			Ok(draft)
		})
	}

	/// Peek at the branch-scoped stream draft without consuming it. Resume
	/// display uses this so a crash before the next completed turn keeps the
	/// fragment; the next persisted message clears it atomically.
	pub fn peek_recovered_partial(&self) -> StoreResult<Option<String>> {
		let session_id = self.session_id.clone();
		let branch_id = lock(&self.cursor).branch.clone();
		self
			.writer
			.call(move |store| store.stream_draft(&session_id, &branch_id))
	}
	/// Load the active branch and its full entry set. Used on resume and after
	/// an external durable write (the loop's assistant/tool rows).
	pub fn load(&self) -> StoreResult<LoadedSession> {
		let session_id = self.session_id.clone();
		let writer = Arc::clone(&self.writer);
		let parts = {
			let session_id = session_id.clone();
			writer.call(move |store| load_parts(store, &session_id))?
		};
		let header = parts.header.ok_or_else(|| {
			StoreError::NotFound(format!("session {session_id} has no stored header"))
		})?;
		{
			let mut cursor = lock(&self.cursor);
			cursor.branch = parts.branch_id.clone();
			cursor.leaf = parts.leaf.clone();
		}
		// Existing tool rows are part of the seed prefix, not pending outcomes.
		lock(&self.written_tools).clear();
		lock(&self.written_tool_ids).clear();
		lock(&self.preconsumed).clear();
		*lock(&self.projection) = parts.projection.clone();
		if lock(&self.tracked).is_empty() {
			let seed =
				seed_entries(
					&parts.branch_messages,
					parts.projection.as_ref(),
					&parts.messages,
					&parts.branch_path,
				);
			*lock(&self.resume_seed) = Some(seed);
		}
		Ok(LoadedSession {
			header,
			branch_id: parts.branch_id,
			leaf: parts.leaf,
			entries: parts.entries,
			messages: parts.messages,
			branch_messages: parts.branch_messages,
			projection: parts.projection.clone(),
		})
	}

	/// Append one raw session entry (message or metadata) to the authoritative
	/// branch. A `branch_summary` opens a new branch at its parent first.
	pub fn append_entry(&self, entry: SessionEntry) -> StoreResult<String> {
		let id = entry.id.clone();
		let cursor = Arc::clone(&self.cursor);
		let session_id = self.session_id.clone();
		let projection_arc = Arc::clone(&self.projection);
		let resume_seed_arc = Arc::clone(&self.resume_seed);
		self.writer.call(move |store| {
			let mut cursor = lock(&cursor);
			// A metadata entry chains to the current leaf; only a branch cut
			// explicitly names its branch point.
			let parent = if entry.kind == "branch_summary" {
				entry.parent_id.clone()
			} else {
				cursor.leaf.clone()
			};
			if entry.kind == "branch_summary" {
				let branch_id = format!("{}.branch-{}", session_id, output::session_id());
				let parent_branch_id = match &parent {
					Some(point) => {
						let record = store.message(point)?.ok_or_else(|| {
							StoreError::NotFound(format!("branch point message {point} not found"))
						})?;
						if record.session_id != session_id {
							return Err(StoreError::Validation(format!(
								"branch point message {point} belongs to session {}, not {session_id}",
								record.session_id
							)));
						}
						Some(record.branch_id)
					},
					// An explicit root cut starts an empty branch, not a child of
					// the current branch with a missing point.
					None => None,
				};
				let new_branch = NewBranch {
					id: branch_id.clone(),
					session_id: session_id.clone(),
					parent_branch_id,
					parent_message_id: parent.clone(),
					payload: Value::Null,
				};
				let summary_message = NewMessage {
					id: entry.id.clone(),
					session_id: session_id.clone(),
					branch_id: branch_id.clone(),
					parent_message_id: parent.clone(),
					payload: serde_json::to_value(&entry)?,
				};
				store.cut_branch(new_branch, summary_message)?;
				*lock(&projection_arc) = None;
				*lock(&resume_seed_arc) = None;
				cursor.branch = branch_id;
				cursor.leaf = Some(entry.id);
				return Ok(());
			}
			let mut stored = entry;
			stored.parent_id = parent.clone();
			store.append_message(NewMessage {
				id: stored.id.clone(),
				session_id: session_id.clone(),
				branch_id: cursor.branch.clone(),
				parent_message_id: parent,
				payload: serde_json::to_value(&stored)?,
			})?;
			cursor.leaf = Some(stored.id);
			Ok(())
		})?;
		Ok(id)
	}

	/// Persist a changed session header (auto title/rename). The id, lineage,
	/// and active branch are not touched.
	pub fn update_header(&self, header: &SessionHeader) -> StoreResult<()> {
		let session_id = self.session_id.clone();
		let payload = serde_json::to_value(header)?;
		self.writer.call(move |store| {
			// Preserve a selected compaction projection: it is session state,
			// not part of the typed header.
			let mut merged = store
				.session(&session_id)?
				.ok_or_else(|| StoreError::NotFound(format!("session {session_id} not found")))?
				.payload;
			let Some(source) = payload.as_object() else {
				return Err(StoreError::Corrupt("session header is not an object".to_string()));
			};
			let Some(target) = merged.as_object_mut() else {
				return Err(StoreError::Corrupt("session payload is not an object".to_string()));
			};
			for (key, value) in source {
				target.insert(key.clone(), value.clone());
			}
			store.update_session_payload(&session_id, merged)
		})
	}

	fn align_ids(
		&self,
		messages: &[Message],
		branch: &[MessageEntry],
	) -> StoreResult<Vec<Option<String>>> {
		// Terminal aborted/error turns are archive-only except for a completed
		// tool batch; align against the same scrubbed replay projection the
		// resumed conversation will contain. Live messages may carry compaction
		// rewrites already, so overlay them first.
		let rewrites = lock(&self.projection)
			.as_ref()
			.map(|projection| projection.rewrites.clone())
			.unwrap_or_default();
		let mut branch_owned = branch.to_vec();
		apply_projection_rewrites(&mut branch_owned, &rewrites);
		let persisted: Vec<&MessageEntry> = crate::session::replayable_message_entries(&branch_owned)
			.into_iter()
			.filter(|entry| durable_replay_role(entry))
			.collect();
		let mut ids = Vec::with_capacity(messages.len());
		let mut seen = 0usize;
		for message in messages {
			if Self::project_message(message).is_none() {
				ids.push(None);
				continue;
			}
			let digest = self.incoming_digest(message);
			let revision = persisted
				.get(seen)
				.map(|entry| projected_digest(*entry))
				.transpose()?;
			match revision {
				Some(revision) if revision == digest => {
					ids.push(Some(persisted[seen].id.clone()));
					seen += 1;
				},
				_ => ids.push(None),
			}
		}
		Ok(ids)
	}

	/// Index just past the incoming messages already persisted on the active
	/// branch.
	///
	/// Partial aborted/error assistant text (no tool batch) stays archived and
	/// is dropped from replay. A completed tool batch remains with its
	/// interrupted text/thinking stripped and its outcomes still paired. On a
	/// prefix mismatch, re-align against the stored branch's replay projection
	/// before declaring a real divergence.
	async fn align_start(
		&self,
		messages: &[Message],
		digests: &[u64],
	) -> Result<usize, DurableError> {
		let previous = {
			let mut tracked = lock(&self.tracked);
			let seed = if tracked.is_empty() {
				lock(&self.resume_seed).take()
			} else {
				None
			};
			if let Some(seed) = seed {
				// A stored branch that cannot be projected fails here, before the
				// provider request, while the session itself stays readable. The
				// error is put back so a retried turn cannot mistake the corrupt
				// branch for a brand-new conversation and duplicate its rows.
				let seed = match seed {
					Ok(seed) => seed,
					Err(error) => {
						let message = error.to_string();
						*lock(&self.resume_seed) = Some(Err(error));
						return Err(DurableError::new(message));
					},
				};
				// Resume: the stored projected view is a prefix of the incoming
				// persisted-role messages. Align it by stable revision, not by
				// assuming the caller's history length.
				let Some((boundary, matched)) = align_seed(messages, digests, &seed) else {
					return Err(DurableError::new(
						"resume history does not match the durable branch revision",
					));
				};
				*tracked = digests[..boundary].to_vec();
				*lock(&self.tracked_ids) = matched[..boundary].to_vec();
				return Ok(boundary);
			}
			let start = tracked.len();
			if start > 0 && messages.len() >= start && tracked.as_slice() == &digests[..start] {
				return Ok(start);
			}
			start
		};
		// Rebuild the seed from the stored branch and require the exact same
		// replay projection the incoming view carries.
		let session_id = self.session_id.clone();
		let parts = self
			.call_async_owned(move |store| load_parts(store, &session_id))
			.await
			.map_err(DurableError::from)?;
		{
			let mut cursor = lock(&self.cursor);
			cursor.branch = parts.branch_id;
			cursor.leaf = parts.leaf;
		}
		let seed = seed_entries(
			&parts.branch_messages,
			parts.projection.as_ref(),
			&parts.messages,
			&parts.branch_path,
		)
			.map_err(DurableError::from)?;
		let Some((boundary, matched)) = align_seed(messages, digests, &seed) else {
			return Err(DurableError::new(if messages.len() < previous {
				"conversation shrank without a compaction mapping"
			} else {
				"conversation diverged from the durable branch; resync required"
			}));
		};
		*lock(&self.tracked) = digests[..boundary].to_vec();
		*lock(&self.tracked_ids) = matched[..boundary].to_vec();
		Ok(boundary)
	}

	/// Enqueue an async writer job that retains child exclusivity until the
	/// operation finishes on the writer thread (even if the await is cancelled).
	async fn call_async_owned<T: Send + 'static>(
		&self,
		operation: impl FnOnce(&mut SqliteStore) -> StoreResult<T> + Send + 'static,
	) -> StoreResult<T> {
		let lease = self.child_lease.clone();
		self
			.writer
			.call_async(move |store| {
				let result = operation(store);
				drop(lease);
				result
			})
			.await
	}

	async fn set_projection(
		&self,
		projection: Option<StoredProjection>,
	) -> Result<(), DurableError> {
		let session_id = self.session_id.clone();
		self
			.call_async_owned(move |store| {
				let mut payload = store
					.session(&session_id)?
					.ok_or_else(|| StoreError::NotFound(format!("session {session_id} not found")))?
					.payload;
				let Some(map) = payload.as_object_mut() else {
					return Err(StoreError::Corrupt("session payload is not an object".to_string()));
				};
				match projection {
					Some(projection) => {
						map.insert("durableProjection".to_string(), serde_json::to_value(projection)?);
					},
					None => {
						map.remove("durableProjection");
					},
				}
				store.update_session_payload(&session_id, payload)
			})
			.await
			.map_err(DurableError::from)
	}

	/// Set or replace the selected projection synchronously.
	pub fn set_projection_sync(&self, projection: Option<StoredProjection>) -> StoreResult<()> {
		let session_id = self.session_id.clone();
		let proj_val = projection.as_ref().map(serde_json::to_value).transpose()?;
		self.writer.call(move |store| {
			let mut payload = store
				.session(&session_id)?
				.ok_or_else(|| StoreError::NotFound(format!("session {session_id} not found")))?
				.payload;
			let Some(map) = payload.as_object_mut() else {
				return Err(StoreError::Corrupt("session payload is not an object".to_string()));
			};
			match proj_val {
				Some(val) => {
					map.insert("durableProjection".to_string(), val);
				},
				None => {
					map.remove("durableProjection");
				},
			}
			store.update_session_payload(&session_id, payload)
		})?;
		let parts = self.writer.call({
			let session_id = self.session_id.clone();
			move |store| load_parts(store, &session_id)
		})?;
		let reconciled_proj = parts.projection.clone();
		*lock(&self.projection) = reconciled_proj.clone();
		lock(&self.tracked).clear();
		lock(&self.tracked_ids).clear();
		*lock(&self.resume_seed) =
			Some(seed_entries(
				&parts.branch_messages,
				reconciled_proj.as_ref(),
				&parts.messages,
				&parts.branch_path,
			));
		Ok(())
	}

	/// Remove the selected projection synchronously (branch cut/rewind).
	pub fn clear_projection(&self) -> StoreResult<()> {
		self.set_projection_sync(None)
	}

	/// Move the active leaf to an existing entry without writing `branch_summary`.
	pub fn set_active_leaf(&self, entry_id: &str) -> StoreResult<()> {
		let session_id = self.session_id.clone();
		let entry_id = entry_id.to_string();
		let cursor = Arc::clone(&self.cursor);
		let projection_arc = Arc::clone(&self.projection);
		let resume_seed_arc = Arc::clone(&self.resume_seed);
		let tracked_arc = Arc::clone(&self.tracked);
		let tracked_ids_arc = Arc::clone(&self.tracked_ids);
		self.writer.call(move |store| {
			let branch_id = store.set_active_leaf(&session_id, &entry_id)?;
			*lock(&projection_arc) = None;
			*lock(&resume_seed_arc) = None;
			// The previous branch's digests no longer describe the active
			// branch: leave no anchor for the next write, which then rebuilds the
			// seed from this branch instead of declaring a divergence.
			lock(&tracked_arc).clear();
			lock(&tracked_ids_arc).clear();
			let mut cursor = lock(&cursor);
			cursor.branch = branch_id;
			cursor.leaf = Some(entry_id);
			Ok(())
		})
	}

	/// Append a durable `/clear` marker. Model-context rebuild starts after it;
	/// full history stays in SQLite. Compaction projection is cleared.
	pub fn append_reset_boundary(&self) -> StoreResult<String> {
		let id = format!("entry-{}", output::session_id());
		let entry = SessionEntry {
			kind: "reset_boundary".to_string(),
			id: id.clone(),
			parent_id: None,
			timestamp: output::iso8601(SystemTime::now()),
			extra: Value::Object(serde_json::Map::new()),
		};
		self.append_entry(entry)?;
		self.clear_projection()?;
		*lock(&self.resume_seed) = None;
		lock(&self.tracked).clear();
		lock(&self.tracked_ids).clear();
		Ok(id)
	}

	/// Atomically append a compaction session entry and set the selected durable projection.
	pub fn compact_session(
		&self,
		entry: SessionEntry,
		mut projection: StoredProjection,
	) -> StoreResult<String> {
		let id = entry.id.clone();
		projection.anchor = Some(id.clone());
		let cursor = Arc::clone(&self.cursor);
		let session_id = self.session_id.clone();
		let projection_arc = Arc::clone(&self.projection);
		let resume_seed_arc = Arc::clone(&self.resume_seed);
		let tracked_arc = Arc::clone(&self.tracked);
		let tracked_ids_arc = Arc::clone(&self.tracked_ids);
		self.writer.call(move |store| {
			let mut cursor = lock(&cursor);
			let parent = cursor.leaf.clone();
			let mut stored = entry;
			stored.parent_id = parent.clone();
			// Make the entry self-describing: structured provenance travels with
			// the row so a reload never has to scrape the notice text or infer
			// which anchor the projection started from.
			if let Some(mut provenance) = CompactionProvenance::from_entry(&stored) {
				provenance.first_kept = provenance.first_kept.or_else(|| Some(stored.id.clone()));
				provenance.apply_to_entry(&mut stored);
			}
			let msg = NewMessage {
				id: stored.id.clone(),
				session_id: session_id.clone(),
				branch_id: cursor.branch.clone(),
				parent_message_id: parent,
				payload: serde_json::to_value(&stored)?,
			};
			store.compact_session(msg, projection.clone())?;
			cursor.leaf = Some(stored.id);
			lock(&tracked_arc).clear();
			lock(&tracked_ids_arc).clear();
			match load_parts(store, &session_id) {
				Ok(parts) => {
					let reconciled_proj = parts.projection.clone();
					*lock(&projection_arc) = reconciled_proj.clone();
					*lock(&resume_seed_arc) = Some(seed_entries(
						&parts.branch_messages,
						reconciled_proj.as_ref(),
						&parts.messages,
						&parts.branch_path,
					));
				},
				Err(err) => {
					eprintln!("warning: cannot reload session parts after compact: {err}");
					*lock(&projection_arc) = Some(projection);
					*lock(&resume_seed_arc) = None;
				},
			}
			Ok(())
		})?;
		Ok(id)
	}

	/// Structured provenance of the compaction that anchors the active
	/// projection, if any. Reads the persisted entry so a session written
	/// before provenance was structured still parses instead of erroring.
	pub fn compaction_provenance(&self) -> StoreResult<Option<CompactionProvenance>> {
		let Some(anchor) = lock(&self.projection)
			.as_ref()
			.and_then(|projection| projection.anchor.clone())
		else {
			return Ok(None);
		};
		self.writer.call(move |store| {
			let Some(record) = store.message(&anchor)? else {
				return Ok(None);
			};
			let entry: SessionEntry = serde_json::from_value(record.payload).map_err(|error| {
				StoreError::Corrupt(format!(
					"compaction anchor {anchor} is not a session entry: {error}"
				))
			})?;
			Ok(CompactionProvenance::from_entry(&entry))
		})
	}

	/// Unresolved executions for startup surfacing. Presence is not proof the
	/// effect ran; callers must not replay automatically.
	pub fn unresolved_intents(&self) -> StoreResult<Vec<UnresolvedIntent>> {
		let session_id = self.session_id.clone();
		self
			.writer
			.call(move |store| store.unresolved_intents(&session_id))
	}

	/// Executions that have a terminal outcome recorded in SQLite, but no corresponding
	/// tool-result message on the branch.
	pub fn executions_needing_recovery(&self) -> StoreResult<Vec<ExecutionRecord>> {
		let session_id = self.session_id.clone();
		self
			.writer
			.call(move |store| store.executions_needing_recovery(&session_id))
	}

	/// Read an execution record by id.
	pub fn execution(&self, execution_id: &str) -> StoreResult<Option<ExecutionRecord>> {
		let id = execution_id.to_string();
		self.writer.call(move |store| store.execution(&id))
	}

	/// A row was appended outside `persist_messages` (for example an
	/// interactive `!cmd`). Drop the in-memory cursor so the next turn
	/// re-seeds from the stored branch instead of appending a duplicate.
	pub fn invalidate_tracking(&self) {
		lock(&self.tracked).clear();
		lock(&self.tracked_ids).clear();
		*lock(&self.resume_seed) = None;
	}

	/// Persist a whole `MessageEntry` batch atomically on the current branch.
	pub fn append_message_entries(&self, entries: &[MessageEntry]) -> StoreResult<()> {
		if entries.is_empty() {
			return Ok(());
		}
		let cursor = Arc::clone(&self.cursor);
		let session_id = self.session_id.clone();
		let entries = entries.to_vec();
		writer_call(&self.writer, move |store| {
			let mut cursor = lock(&cursor);
			let mut batch = Vec::with_capacity(entries.len());
			let mut parent = cursor.leaf.clone();
			for mut entry in entries {
				entry.parent_id = parent.clone();
				parent = Some(entry.id.clone());
				batch.push(NewMessage {
					id: entry.id.clone(),
					session_id: session_id.clone(),
					branch_id: cursor.branch.clone(),
					parent_message_id: entry.parent_id.clone(),
					payload: serde_json::to_value(&entry)?,
				});
			}
			store.append_messages(&batch)?;
			cursor.leaf = parent;
			Ok(())
		})
	}

	/// Import a legacy child conversation once into this (new) child session.
	/// The imported tail becomes the resume seed, so the live loop's first
	/// persist appends only genuinely new messages instead of duplicating it.
	pub fn import_messages(&self, messages: &[Message]) -> StoreResult<()> {
		let mut entries = Vec::new();
		let mut ids = Vec::with_capacity(messages.len());
		for message in messages {
			if let Some(entry) = self.to_message_entry(message, None) {
				ids.push(Some(entry.id.clone()));
				entries.push(entry);
			} else {
				ids.push(None);
			}
		}
		self.append_message_entries(&entries)?;
		*lock(&self.tracked) = messages
			.iter()
			.map(|message| self.incoming_digest(message))
			.collect();
		*lock(&self.tracked_ids) = ids;
		*lock(&self.resume_seed) = None;
		Ok(())
	}

	fn incoming_digest(&self, message: &Message) -> u64 {
		// Hash the same provider-visible projection the durable seed replays:
		// interrupted tool batches lose their partial text/thinking there, so
		// hashing the raw live message would look like a new row on resume.
		let message = crate::runtime::provider_digest_message(message);
		match Self::project_message(&message) {
			Some(session) => session_digest(&session),
			// System/developer context is runtime-only but still occupies an
			// index in the compaction report; give it a stable revision too.
			None => xxh64(format!("{:?}\0{}", message.role, message.content).as_bytes(), 0),
		}
	}

	fn project_message(message: &Message) -> Option<SessionMessage> {
		// Host-injected hidden guidance (goal continuation) is runtime-only and
		// never a user turn in the durable journal.
		if message.custom_type.is_some() || pi_agent::compaction::is_compaction_notice(message) {
			return None;
		}
		let role = match message.role {
			Role::User => "user",
			Role::Assistant => "assistant",
			Role::Tool => "toolResult",
			// The provider contract has no session entry for system/developer
			// guidance; it is runtime context, not a persisted turn.
			Role::System | Role::Developer => return None,
		};
		let now = SystemTime::now();
		let timestamp_ms = now
			.duration_since(UNIX_EPOCH)
			.unwrap_or_default()
			.as_millis() as u64;
		// Image parts are replay-visible content: the resume seed and the live
		// history must project them identically, or a forked/imported session
		// can never align its first write with the stored branch.
		let mut parts: Vec<SessionPart> = message
			.parts
			.iter()
			.filter_map(|part| match part {
				pi_agent::state::ContentPart::Image { data, mime_type, .. } => {
					Some(SessionPart::image(data.clone(), mime_type.clone()))
				},
				part => SessionPart::from_agent_part(part),
			})
			.collect();
		// A tool result may carry its answer text in `content` alongside image
		// parts; keep both or replay silently loses the text. Plain text results
		// stay a string (no synthetic part), matching the TS storage shape.
		if role == "toolResult" {
			if !parts.is_empty()
				&& !message.content.is_empty()
				&& !parts.iter().any(|part| part.kind == "text")
			{
				parts.insert(0, SessionPart::text(message.content.clone()));
			}
		} else if parts.is_empty() && !message.content.is_empty() {
			parts.push(SessionPart::text(message.content.clone()));
		}
		if role == "assistant"
			&& !message.tool_calls.is_empty()
			&& !parts.iter().any(|part| part.kind == "toolCall")
		{
			for call in &message.tool_calls {
				parts.push(SessionPart::tool_call(
					call.id.clone(),
					call.name.clone(),
					call.arguments.clone(),
				));
			}
		}
		let content = if parts.is_empty() {
			MessageContent::Text(message.content.clone())
		} else {
			MessageContent::Parts(parts)
		};
		let session_message = match role {
			"user" => SessionMessage::user(content, timestamp_ms),
			"assistant" => {
				let mut entry = SessionMessage::assistant(
					content,
					message.api.clone().unwrap_or_default(),
					message.provider.clone().unwrap_or_default(),
					message.model.clone().unwrap_or_default(),
					message.usage.map(Usage::from),
					message.stop_reason.map(StopReason::as_str).unwrap_or(
						if message.tool_calls.is_empty() {
							"stop"
						} else {
							"toolUse"
						},
					),
					timestamp_ms,
				);
				entry.error_message = message.error_message.clone();
				entry.disabled_features = message.disabled_features.clone();
				// Terminal-stream identity for attempt-scoped draft clearing.
				// Only the loop stamps this on the terminal assistant; mirror
				// writes (RPC tail, replays) carry none and never clear.
				if let Some(attempt) = message.stream_attempt.clone() {
					entry
						.extra
						.insert("streamAttempt".to_string(), serde_json::Value::String(attempt));
				}
				entry
			},
			_ => {
				let mut entry = SessionMessage::tool_result(
					message.tool_call_id.clone().unwrap_or_default(),
					message.name.clone().unwrap_or_else(|| "tool".to_string()),
					content,
					message.is_error,
					timestamp_ms,
				);
				entry
			},
		};
		Some(session_message)
	}

	fn to_message_entry(&self, message: &Message, leaf: Option<String>) -> Option<MessageEntry> {
		let session_message = Self::project_message(message)?;
		let now = SystemTime::now();
		Some(MessageEntry::new(
			format!("msg-{}", output::session_id()),
			leaf,
			output::iso8601(now),
			session_message,
		))
	}

	fn to_tool_entry(
		&self,
		execution_id: &str,
		call: &ToolCall,
		result: &ToolResult,
		leaf: Option<String>,
	) -> MessageEntry {
		let now = SystemTime::now();
		// Mirror the loop's tool-message projection exactly: the same image
		// validation and the same text-then-image part order. Write the row and
		// replay must agree, or a multimodal result would lose its images (and a
		// later turn would see a different revision than the live loop tracked).
		let mut details = result.details.clone();
		if let Some(map) = details.as_mut().and_then(Value::as_object_mut) {
			map.insert("executionId".to_string(), Value::String(execution_id.to_string()));
		} else {
			let mut map = serde_json::Map::new();
			if let Some(val) = details {
				map.insert("value".to_string(), val);
			}
			map.insert("executionId".to_string(), Value::String(execution_id.to_string()));
			details = Some(Value::Object(map));
		}
		let (content, is_error, parts) = match pi_agent::tool_image_parts_of(result) {
			Ok(parts) => (result.content.clone(), result.is_error, parts),
			Err(error) => {
				// Rejected images must not be archived, or replay would reject
				// them a second time and duplicate the error note.
				if let Some(details) = details.as_mut().and_then(Value::as_object_mut) {
					details.remove("images");
				}
				(format!("{}\n\n[image payload rejected: {error}]", result.content), true, Vec::new())
			},
		};
		let message = if parts.is_empty() {
			Message::tool_with_status(call.id.clone(), call.name.clone(), &content, is_error)
		} else {
			Message::tool_with_status_and_parts(
				call.id.clone(),
				call.name.clone(),
				&content,
				parts,
				is_error,
			)
		};
		let mut message = Self::project_message(&message)
			.expect("tool result messages always have a durable projection");
		if let Some(details) = details {
			message.extra.insert("details".to_string(), details);
		}
		MessageEntry::new(
			format!("msg-{}", output::session_id()),
			leaf,
			output::iso8601(now),
			message,
		)
	}
}

impl DurableSession {
	/// Atomically append one accepted peer message and mark its delivery row
	/// delivered. The message id is deterministic from the delivery id and the
	/// entry timestamp comes from the row, so a retried consume is idempotent.
	async fn consume_peer_message(
		&self,
		delivery_id: &str,
		message: &Message,
	) -> Result<(), DurableError> {
		let lookup_id = delivery_id.to_string();
		let record = self
			.call_async_owned(move |store| store.delivery(&lookup_id))
			.await
			.map_err(DurableError::from)?
			.ok_or_else(|| {
				DurableError::new(format!("peer delivery {delivery_id} does not exist"))
			})?;
		if record.session_id != self.session_id {
			return Err(DurableError::new(format!(
				"peer delivery {delivery_id} belongs to session {}, not {}",
				record.session_id, self.session_id
			)));
		}
		let message_id = format!("msg-peer-{delivery_id}");
		let session_message = Self::project_message(message).ok_or_else(|| {
			DurableError::new("peer delivery is not a persistable message")
		})?;
		let created_ms = u64::try_from(record.created_at_ms).unwrap_or(0);
		let timestamp =
			output::iso8601(UNIX_EPOCH + std::time::Duration::from_millis(created_ms));
		let entry = MessageEntry::new(message_id.clone(), None, timestamp, session_message);
		let payload =
			serde_json::to_value(&entry).map_err(|error| DurableError::new(error.to_string()))?;
		let write_id = delivery_id.to_string();
		let session_id = self.session_id.clone();
		let write_message_id = message_id.clone();
		let at_ms = record.created_at_ms;
		self
			.call_async_owned(move |store| {
				store.consume_delivery(
					&write_id,
					NewMessage {
						id: write_message_id,
						session_id,
						branch_id: String::new(),
						parent_message_id: None,
						payload,
					},
					at_ms,
				)
			})
			.await
			.map_err(DurableError::from)?;
		lock(&self.cursor).leaf = Some(message_id.clone());
		let digest = self.incoming_digest(message);
		lock(&self.preconsumed)
			.entry(digest)
			.or_default()
			.push_back(message_id.clone());
		let mut projection = lock(&self.projection);
		if let Some(projection) = projection.as_mut()
			&& !projection.preserve_branch
			&& !projection.kept.contains(&message_id)
		{
			projection.kept.push(message_id);
		}
		Ok(())
	}
}

#[async_trait]
impl DurableBoundary for DurableSession {
	async fn persist_messages(&self, messages: &[Message]) -> Result<(), DurableError> {
		let digests: Vec<u64> = messages
			.iter()
			.map(|message| self.incoming_digest(message))
			.collect();
		let start = self.align_start(messages, &digests).await?;
		if start >= messages.len() {
			return Ok(());
		}

		let cursor = Arc::clone(&self.cursor);
		let tracked = Arc::clone(&self.tracked);
		let tracked_ids = Arc::clone(&self.tracked_ids);
		// Keep non-Send std mutex guards inside a lexical scope that ends before
		// the await below.
		let (entries, tail_ids, appended_kept) = {
			let mut written_tools = lock(&self.written_tools);
			let mut written_tool_ids = lock(&self.written_tool_ids);
			let leaf = lock(&self.cursor).leaf.clone();
			let mut entries = Vec::new();
			let mut tail_ids: Vec<Option<String>> = Vec::new();
			let mut parent = leaf;
			for (offset, message) in messages[start..].iter().enumerate() {
				// A peer delivery consumed earlier already appended this exact
				// message in its own transaction. Record the stored id and digest
				// in order without appending a second copy.
				let digest = digests[start + offset];
				let preconsumed_id = lock(&self.preconsumed)
					.get_mut(&digest)
					.and_then(|ids| ids.pop_front());
				if let Some(id) = preconsumed_id {
					parent = Some(id.clone());
					tail_ids.push(Some(id));
					continue;
				}
				if message.role == Role::Tool
					&& message
						.tool_call_id
						.as_deref()
						.is_some_and(|id| written_tools.get(id).is_some_and(|count| *count > 0))
				{
					// The outcome write already stored this tool result, in order.
					// Consume one occurrence: a provider may reuse a tool-call id.
					let id = message.tool_call_id.as_deref().unwrap_or_default();
					if let Some(count) = written_tools.get_mut(id) {
						*count = count.saturating_sub(1);
					}
					tail_ids.push(written_tool_ids.get_mut(id).and_then(|ids| ids.pop_front()));
					continue;
				}
				let Some(entry) = self.to_message_entry(message, parent.clone()) else {
					tail_ids.push(None);
					continue;
				};
				if message.role == Role::Assistant {
					*lock(&self.last_assistant_id) = Some(entry.id.clone());
				}
				parent = Some(entry.id.clone());
				tail_ids.push(Some(entry.id.clone()));
				entries.push(entry);
			}
			let appended_kept: Vec<String> = tail_ids.iter().flatten().cloned().collect();
			(entries, tail_ids, appended_kept)
		};
		let tail = digests[start..].to_vec();
		let session_id = self.session_id.clone();
		let branch = lock(&self.cursor).branch.clone();
		self
			.call_async_owned(move |store| {
				let mut batch = Vec::with_capacity(entries.len());
				let mut previous = lock(&cursor).leaf.clone();
				for mut entry in entries {
					entry.parent_id = previous.clone();
					batch.push(NewMessage {
						id: entry.id.clone(),
						session_id: session_id.clone(),
						branch_id: branch.clone(),
						parent_message_id: previous.clone(),
						payload: serde_json::to_value(&entry)?,
					});
					previous = Some(entry.id.clone());
				}
				if !batch.is_empty() {
					store.append_messages(&batch)?;
				}
				let mut state = lock(&cursor);
				state.leaf = previous;
				lock(&tracked).extend(tail);
				lock(&tracked_ids).extend(tail_ids);
				Ok(())
			})
			.await
			.map_err(DurableError::from)?;
		if !appended_kept.is_empty() {
			let projection = {
				let mut current = lock(&self.projection);
				current.as_mut().map(|projection| {
					if !projection.preserve_branch {
						for id in appended_kept {
							if !projection.kept.contains(&id) {
								projection.kept.push(id);
							}
						}
					}
					projection.clone()
				})
			};
			if let Some(projection) = projection {
				self.set_projection(Some(projection)).await?;
			}
		}
		Ok(())
	}

	async fn compacted(
		&self,
		messages: &[Message],
		report: &CompactionReport,
	) -> Result<(), DurableError> {
		let digests: Vec<u64> = messages
			.iter()
			.map(|message| self.incoming_digest(message))
			.collect();
		let tracked = lock(&self.tracked).clone();
		if report.old_len != tracked.len() {
			return Err(DurableError::new(format!(
				"compaction report covers {} messages but {} are tracked",
				report.old_len,
				tracked.len()
			)));
		}
		let tail = report
			.old_len
			.checked_sub(report.kept_from)
			.ok_or_else(|| DurableError::new("compaction report has an inverted range"))?;
		if report.kept_at.saturating_add(tail) != messages.len() {
			return Err(DurableError::new(
				"compaction report does not describe the compacted conversation",
			));
		}
		let tracked_ids = lock(&self.tracked_ids).clone();
		let mut kept = Vec::with_capacity(tail);
		let mut retained_ids: Vec<Option<String>> = vec![None; tail];
		for offset in 0..tail {
			let old_index = report.kept_from + offset;
			if digests[report.kept_at + offset] != tracked[old_index] {
				return Err(DurableError::new(
					"compaction retained a message that was never persisted",
				));
			}
			if let Some(id) = tracked_ids.get(old_index).cloned().flatten() {
				kept.push(id.clone());
				retained_ids[offset] = Some(id);
			}
		}
		// Runtime-only synthetic prefix (the compaction notice). The original
		// system prompt is re-injected by the next run, so it is not stored.
		let synthetic = compaction_synthetic_prefix(messages, report.kept_at)?;
		let previous_rewrites = lock(&self.projection)
			.as_ref()
			.map(|projection| projection.rewrites.clone())
			.unwrap_or_default();
		let rewrites = kept
			.iter()
			.filter_map(|id| previous_rewrites.get(id).map(|content| (id.clone(), content.clone())))
			.collect();
		let projection =
			StoredProjection { kept, synthetic, anchor: None, rewrites, preserve_branch: false };
		self.set_projection(Some(projection.clone())).await?;
		let mut next_ids = vec![None; report.kept_at];
		next_ids.extend(retained_ids);
		if next_ids.len() != messages.len() {
			return Err(DurableError::new(
				"compaction projection does not cover the compacted conversation",
			));
		}
		*lock(&self.tracked) = digests;
		*lock(&self.tracked_ids) = next_ids;
		*lock(&self.projection) = Some(projection);
		Ok(())
	}

	async fn compacted_rewrites(
		&self,
		messages: &[Message],
		report: Option<&CompactionReport>,
		rewritten_indices: &[usize],
	) -> Result<(), DurableError> {
		if rewritten_indices.is_empty() {
			return match report {
				Some(report) => self.compacted(messages, report).await,
				None => Ok(()),
			};
		}
		let digests: Vec<u64> = messages
			.iter()
			.map(|message| self.incoming_digest(message))
			.collect();
		let tracked = lock(&self.tracked).clone();
		let had_report = report.is_some();
		let report = report.copied().unwrap_or(CompactionReport {
			old_len: tracked.len(),
			leading_system: 0,
			kept_from: 0,
			kept_at: 0,
		});
		if report.old_len != tracked.len() {
			return Err(DurableError::new(format!(
				"compaction report covers {} messages but {} are tracked",
				report.old_len,
				tracked.len()
			)));
		}
		let tail = report
			.old_len
			.checked_sub(report.kept_from)
			.ok_or_else(|| DurableError::new("compaction report has an inverted range"))?;
		if report.kept_at.saturating_add(tail) != messages.len() {
			return Err(DurableError::new(
				"compaction report does not describe the compacted conversation",
			));
		}
		let tracked_ids = lock(&self.tracked_ids).clone();
		let mut rewritten_old = HashSet::new();
		let mut current_rewrites = BTreeMap::new();
		for &index in rewritten_indices {
			if index < report.kept_at || index >= messages.len() {
				return Err(DurableError::new(format!(
					"compaction rewrite index {index} is outside the retained tail"
				)));
			}
			if messages[index].role != Role::Tool {
				return Err(DurableError::new(format!(
					"compaction rewrite index {index} is not a tool result"
				)));
			}
			let old_index = report.kept_from + (index - report.kept_at);
			if old_index >= tracked.len() {
				return Err(DurableError::new(format!(
					"compaction rewrite index {index} has no tracked source"
				)));
			}
			let Some(id) = tracked_ids.get(old_index).cloned().flatten() else {
				return Err(DurableError::new(format!(
					"compaction rewrite index {index} has no durable message id"
				)));
			};
			rewritten_old.insert(old_index);
			current_rewrites.insert(id, messages[index].content.clone());
		}
		let mut kept = Vec::with_capacity(tail);
		let mut retained_ids: Vec<Option<String>> = vec![None; tail];
		let previous_rewrites = lock(&self.projection)
			.as_ref()
			.map(|projection| projection.rewrites.clone())
			.unwrap_or_default();
		let mut rewrites = BTreeMap::new();
		for offset in 0..tail {
			let old_index = report.kept_from + offset;
			let new_index = report.kept_at + offset;
			if !rewritten_old.contains(&old_index)
				&& digests[new_index] != tracked[old_index]
			{
				return Err(DurableError::new(
					"compaction retained a message that was never persisted",
				));
			}
			if let Some(id) = tracked_ids.get(old_index).cloned().flatten() {
				if let Some(content) = previous_rewrites.get(&id) {
					rewrites.insert(id.clone(), content.clone());
				}
				kept.push(id.clone());
				retained_ids[offset] = Some(id);
			}
		}
		rewrites.extend(current_rewrites);
		let projection = match (had_report, lock(&self.projection).clone()) {
			(false, Some(mut projection)) => {
				projection.rewrites = rewrites;
				projection
			},
			(false, None) => StoredProjection {
				kept: Vec::new(),
				synthetic: Vec::new(),
				anchor: None,
				rewrites,
				preserve_branch: true,
			},
			(true, _) => {
				let synthetic = compaction_synthetic_prefix(messages, report.kept_at)?;
				StoredProjection {
					kept,
					synthetic,
					anchor: None,
					rewrites,
					preserve_branch: false,
				}
			},
		};
		self.set_projection(Some(projection.clone())).await?;
		let mut next_ids = vec![None; report.kept_at];
		next_ids.extend(retained_ids);
		if next_ids.len() != messages.len() {
			return Err(DurableError::new(
				"compaction projection does not cover the compacted conversation",
			));
		}
		*lock(&self.tracked) = digests;
		*lock(&self.tracked_ids) = next_ids;
		*lock(&self.projection) = Some(projection);
		Ok(())
	}

	async fn resync_messages(&self, messages: &[Message]) -> Result<(), DurableError> {
		let session_id = self.session_id.clone();
		let parts = self
			.call_async_owned(move |store| load_parts(store, &session_id))
			.await
			.map_err(DurableError::from)?;
		{
			let mut cursor = lock(&self.cursor);
			cursor.branch = parts.branch_id;
			cursor.leaf = parts.leaf;
		}
		// Existing tool rows are part of the seed prefix, not pending outcomes.
		lock(&self.written_tools).clear();
		lock(&self.written_tool_ids).clear();
		lock(&self.preconsumed).clear();
		let ids = self
			.align_ids(messages, &parts.branch_messages)
			.map_err(DurableError::from)?;
		*lock(&self.tracked) = messages
			.iter()
			.map(|message| self.incoming_digest(message))
			.collect();
		*lock(&self.tracked_ids) = ids;
		*lock(&self.last_assistant_id) = None;
		*lock(&self.resume_seed) = None;
		*lock(&self.projection) = parts.projection;
		Ok(())
	}

	async fn begin_execution(&self, call: &ToolCall) -> Result<String, DurableError> {
		let session_id = self.session_id.clone();
		let branch_id = lock(&self.cursor).branch.clone();
		let provider_call_id = call.id.clone();
		let tool_name = call.name.clone();
		let payload = serde_json::json!({
			"arguments": call.arguments.clone(),
			"providerCallId": provider_call_id.clone(),
		});
		self
			.call_async_owned(move |store| {
				store.record_intent(NewIntent {
					session_id,
					branch_id,
					provider_call_id,
					tool_name,
					payload,
				})
			})
			.await
			.map_err(DurableError::from)
	}

	async fn finish_execution(
		&self,
		execution_id: &str,
		call: &ToolCall,
		result: &ToolResult,
	) -> Result<(), DurableError> {
		let execution_id = execution_id.to_string();
		let cursor = Arc::clone(&self.cursor);
		let written_tools = Arc::clone(&self.written_tools);
		let written_tool_ids = Arc::clone(&self.written_tool_ids);
		let session_id = self.session_id.clone();
		let outcome = serde_json::json!({
			"content": result.content,
			"isError": result.is_error,
			"terminate": result.terminate,
			"details": result.details,
		});
		let call = call.clone();
		let result = result.clone();
		let tool_entry = {
			let leaf = lock(&cursor).leaf.clone();
			self.to_tool_entry(&execution_id, &call, &result, leaf)
		};
		let branch = lock(&cursor).branch.clone();
		let projection_arc = Arc::clone(&self.projection);
		self
			.call_async_owned(move |store| {
				let mut state = lock(&cursor);
				let mut tool_entry = tool_entry;
				tool_entry.parent_id = state.leaf.clone();
				let msg = NewMessage {
					id: tool_entry.id.clone(),
					session_id,
					branch_id: branch,
					parent_message_id: state.leaf.clone(),
					payload: serde_json::to_value(&tool_entry)?,
				};
				let recorded = store.record_outcome_with_message(&execution_id, outcome, msg)?;
				if recorded {
					state.leaf = Some(tool_entry.id.clone());
					*lock(&written_tools).entry(call.id.clone()).or_insert(0) += 1;
					lock(&written_tool_ids)
						.entry(call.id.clone())
						.or_default()
						.push_back(tool_entry.id.clone());
					if let Some(projection) = lock(&projection_arc).as_mut() {
						if !projection.preserve_branch
							&& !projection.kept.contains(&tool_entry.id)
						{
							projection.kept.push(tool_entry.id);
						}
					}
				}
				Ok(())
			})
			.await
			.map_err(DurableError::from)
	}

	async fn finish_turn(
		&self,
		stop_reason: &str,
		error_message: Option<&str>,
	) -> Result<(), DurableError> {
		let session_id = self.session_id.clone();
		let branch_id = lock(&self.cursor).branch.clone();
		let assistant_id = lock(&self.last_assistant_id).clone();
		let stop_reason = stop_reason.to_string();
		let error_message = error_message.map(str::to_string);
		let target_id = self
			.call_async_owned(move |store| {
				store.update_message_terminal(
					&session_id,
					&branch_id,
					assistant_id.as_deref(),
					&stop_reason,
					error_message.as_deref(),
				)
			})
			.await
			.map_err(DurableError::from)?;
		*lock(&self.last_assistant_id) = Some(target_id);
		Ok(())
	}

	async fn persist_partial_assistant(
		&self,
		text: &str,
		attempt: &str,
	) -> Result<(), DurableError> {
		let session_id = self.session_id.clone();
		let branch_id = lock(&self.cursor).branch.clone();
		let text = text.to_string();
		let attempt = attempt.to_string();
		if text.is_empty() {
			return Ok(());
		}
		self
			.call_async_owned(move |store| {
				store.save_stream_draft(&session_id, &branch_id, &text, &attempt)
			})
			.await
			.map_err(DurableError::from)
	}

	async fn clear_partial_assistant(&self) -> Result<(), DurableError> {
		let session_id = self.session_id.clone();
		let branch_id = lock(&self.cursor).branch.clone();
		self
			.call_async_owned(move |store| store.clear_stream_draft(&session_id, &branch_id))
			.await
			.map_err(DurableError::from)
	}

	fn child_durability_factory(&self) -> Option<Arc<dyn ChildDurabilityFactory>> {
		Some(self.durable_child_factory())
	}
	async fn mark_deliveries_delivered(&self, delivery_ids: &[String]) -> Result<(), DurableError> {
		if delivery_ids.is_empty() {
			return Ok(());
		}
		let ids = delivery_ids.to_vec();
		let now = unix_ms();
		self
			.call_async_owned(move |store| {
				for id in &ids {
					store.mark_delivery_delivered(id, now)?;
				}
				Ok(())
			})
			.await
			.map_err(DurableError::from)
	}

	async fn mark_deliveries_processed(&self, delivery_ids: &[String]) -> Result<(), DurableError> {
		if delivery_ids.is_empty() {
			return Ok(());
		}
		let ids = delivery_ids.to_vec();
		let now = unix_ms();
		self
			.call_async_owned(move |store| {
				for id in &ids {
					store.mark_delivery_processed(id, now)?;
				}
				Ok(())
			})
			.await
			.map_err(DurableError::from)
	}

	async fn accept_pending_worker_deliveries(
		&self,
	) -> Result<Vec<DeliveredWorkerResult>, DurableError> {
		let session_id = self.session_id.clone();
		let cursor = Arc::clone(&self.cursor);
		let tracked = Arc::clone(&self.tracked);
		let tracked_ids = Arc::clone(&self.tracked_ids);
		let projection_slot = Arc::clone(&self.projection);

		let pending_items: Vec<(String, Value, i64)> = self
			.call_async_owned({
				let session_id = session_id.clone();
				move |store| {
					let records = store.pending_worker_deliveries(&session_id)?;
					Ok(records
						.into_iter()
						.map(|r| (r.delivery_id, r.payload, r.created_at_ms))
						.collect())
				}
			})
			.await
			.map_err(DurableError::from)?;

		if pending_items.is_empty() {
			return Ok(Vec::new());
		}

		let mut delivered = Vec::new();
		for (delivery_id, payload, _created_at) in pending_items {
			let mode = payload.get("mode").and_then(Value::as_str);
			let notify_parent = payload.get("notify_parent").and_then(Value::as_bool);
			if mode == Some("sync") || notify_parent == Some(false) {
				continue;
			}
			let version = payload.get("version").and_then(Value::as_i64).unwrap_or(0);
			if version < 2 && notify_parent.is_none() {
				return Err(DurableError::new(format!(
					"pending worker delivery {delivery_id} has ambiguous legacy payload; failing closed"
				)));
			}

			let text = payload
				.get("text")
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string();
			let agent = payload
				.get("agent")
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string();
			let status = payload
				.get("status")
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string();
			let duration_ms = payload
				.get("durationMs")
				.and_then(Value::as_u64)
				.unwrap_or(0);
			let output_id = payload
				.get("outputId")
				.and_then(Value::as_str)
				.map(str::to_string);
			let child_id = payload
				.get("id")
				.and_then(Value::as_str)
				.unwrap_or(&delivery_id)
				.to_string();
			let usage: Option<pi_agent::state::TokenUsage> = payload
				.get("usage")
				.and_then(|v| serde_json::from_value(v.clone()).ok());

			let message_id = format!("msg-worker-{}", delivery_id);
			let msg = Message::user(text.clone());
			let session_message = Self::project_message(&msg)
				.ok_or_else(|| DurableError::new("failed to project worker message"))?;
			let message_entry = MessageEntry::new(
				message_id.clone(),
				None,
				output::iso8601(SystemTime::now()),
				session_message,
			);
			let entry_payload =
				serde_json::to_value(&message_entry).map_err(|e| DurableError::new(e.to_string()))?;

			let session_id_clone = session_id.clone();
			let delivery_id_clone = delivery_id.clone();
			let message_id_clone = message_id.clone();
			let now = unix_ms();

			self
				.call_async_owned(move |store| {
					store.consume_delivery(
						&delivery_id_clone,
						NewMessage {
							id: message_id_clone,
							session_id: session_id_clone,
							branch_id: String::new(),
							parent_message_id: None,
							payload: entry_payload,
						},
						now,
					)
				})
				.await
				.map_err(DurableError::from)?;

			let digest = self.incoming_digest(&msg);
			let proj_to_save = {
				lock(&cursor).leaf = Some(message_id.clone());
				lock(&tracked).push(digest);
				lock(&tracked_ids).push(Some(message_id.clone()));
				let mut proj = lock(&projection_slot);
				if let Some(proj) = proj.as_mut() {
					if !proj.preserve_branch && !proj.kept.contains(&message_id) {
						proj.kept.push(message_id.clone());
					}
					Some(proj.clone())
				} else {
					None
				}
			};
			if let Some(p) = proj_to_save {
				self.set_projection(Some(p)).await?;
			}

			delivered.push(DeliveredWorkerResult {
				delivery_id: delivery_id.clone(),
				worker_id: child_id.clone(),
				message: msg,
				agent,
				status,
				text,
				duration_ms,
				usage,
				output_id,
				result_key: Some(delivery_id),
			});
		}

		Ok(delivered)
	}

	async fn unconfirmed_delivery_ids(
		&self,
		_messages: &[Message],
	) -> Result<Vec<String>, DurableError> {
		let session_id = self.session_id.clone();
		let active_branch = lock(&self.cursor).branch.clone();
		let unconfirmed: Vec<String> = self
			.call_async_owned(move |store| {
				let records = store.unprocessed_deliveries(&session_id)?;
				let parts = load_parts(store, &session_id)?;
				if parts.branch_id != active_branch {
					return Ok(Vec::new());
				}
				let active_ids: HashSet<String> = match &parts.projection {
					Some(proj) if !proj.preserve_branch => proj.kept.iter().cloned().collect(),
					_ => parts.branch_messages.iter().map(|m| m.id.clone()).collect(),
				};
				Ok(records
					.into_iter()
					.filter(|r| {
						r.message_id
							.as_ref()
							.is_some_and(|id| active_ids.contains(id))
					})
					.map(|r| r.delivery_id)
					.collect())
			})
			.await
			.map_err(DurableError::from)?;

		Ok(unconfirmed)
	}

	async fn consume_peer_delivery(
		&self,
		delivery_id: &str,
		message: &Message,
	) -> Result<(), DurableError> {
		self.consume_peer_message(delivery_id, message).await
	}

	async fn accept_pending_peer_deliveries(
		&self,
		cutoff_ms: i64,
	) -> Result<Vec<DeliveredPeerMessage>, DurableError> {
		let session_id = self.session_id.clone();
		let pending = self
			.call_async_owned(move |store| store.pending_peer_deliveries(&session_id))
			.await
			.map_err(DurableError::from)?;
		let mut delivered = Vec::with_capacity(pending.len());
		for record in pending {
			if record.created_at_ms >= cutoff_ms {
				continue;
			}
			let from = record
				.payload
				.get("from")
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string();
			let text = record
				.payload
				.get("text")
				.and_then(Value::as_str)
				.unwrap_or_default()
				.to_string();
			let message = Message::user(text.clone());
			self.consume_peer_message(&record.delivery_id, &message).await?;
			delivered.push(DeliveredPeerMessage {
				delivery_id: record.delivery_id,
				from,
				text,
				message,
			});
		}
		Ok(delivered)
	}

	async fn withdraw_pending_delivery(&self, delivery_id: &str) -> Result<(), DurableError> {
		let delivery_id = delivery_id.to_string();
		self
			.call_async_owned(move |store| {
				store.withdraw_pending_delivery(&delivery_id).map(|_| ())
			})
			.await
			.map_err(DurableError::from)
	}
}

/// Host child-scope factory backed by the root session's writer thread.
///
/// `worker_id` is the spawn-time result key. The origin session and branch are
/// frozen here, at spawn, so a later branch cut cannot redirect the parent
/// notification.
struct StoreChildDurabilityFactory {
	writer: Arc<DurableWriter>,
	session_id: String,
	cursor: Arc<Mutex<Cursor>>,
	producer_generation: u64,
	gates: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl std::fmt::Debug for StoreChildDurabilityFactory {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter
			.debug_struct("StoreChildDurabilityFactory")
			.field("session_id", &self.session_id)
			.finish_non_exhaustive()
	}
}

impl StoreChildDurabilityFactory {
	fn gate(&self, worker_id: &str) -> Arc<Mutex<()>> {
		let mut gates = lock(&self.gates);
		Arc::clone(
			gates
				.entry(worker_id.to_string())
				.or_insert_with(|| Arc::new(Mutex::new(()))),
		)
	}

	fn open_session(
		&self,
		worker_id: &str,
	) -> Result<(DurableSession, WorkerIdentity, Option<LoadedSession>), DurableError> {
		if worker_id.is_empty() {
			return Err(DurableError::new("worker id must not be empty"));
		}
		let origin_branch_id = lock(&self.cursor).branch.clone();
		let header = SessionHeader {
			kind: "session".to_string(),
			version: 3,
			id: worker_id.to_string(),
			timestamp: output::iso8601(SystemTime::now()),
			cwd: std::env::current_dir()
				.map(|path| path.display().to_string())
				.unwrap_or_default(),
			model: None,
			provider: None,
			title: None,
			title_source: None,
			additional_directories: Vec::new(),
			parent_session: Some(self.session_id.clone()),
			previous_session_files: Vec::new(),
			provider_prompt_cache_key: None,
		};
		let writer = Arc::clone(&self.writer);
		let child_id = worker_id.to_string();
		let (child, loaded) =
			run_blocking(move || DurableSession::open_with_writer(writer, &child_id, header))
				.map_err(DurableError::from)?;
		let identity = WorkerIdentity {
			worker_id: worker_id.to_string(),
			session_id: self.session_id.clone(),
			origin_branch_id,
			// The contract records the *parent* producer epoch that admitted
			// this child, so revive validates lineage against the parent's
			// recorded epoch (the child's own counter stays at 1 until it
			// spawns sub-workers and is not a lineage proof).
			producer_generation: self.producer_generation,
		};
		Ok((child, identity, loaded))
	}

	fn handle(child: DurableSession, identity: WorkerIdentity) -> ChildDurability {
		let completion = Arc::new(StoreWorkerCompletion {
			writer: Arc::clone(&child.writer),
			identity: identity.clone(),
		});
		ChildDurability::new(identity, Arc::new(child) as Arc<dyn DurableBoundary>, completion)
	}

	/// Admission rows are keyed by worker *and* producer generation, so a
	/// restarted session reusing the `task-N` name never collides with the
	/// previous generation's terminal row.
	fn admission_id(&self, worker_id: &str) -> String {
		format!("{worker_id}@{}", self.producer_generation)
	}

	fn admit_task(&self, worker_id: &str, spec: &Value) -> Result<(), DurableError> {
		let task_id = self.admission_id(worker_id);
		let session_id = self.session_id.clone();
		let branch_id = lock(&self.cursor).branch.clone();
		let worker_id = worker_id.to_string();
		let producer_generation = self.producer_generation;
		let spec = spec.clone();
		writer_call(&self.writer, move |store| {
			store.admit_task(NewTaskAdmission {
				task_id,
				parent_session_id: session_id,
				parent_branch_id: branch_id,
				worker_id,
				producer_generation,
				spec,
			})
		})
		.map_err(DurableError::from)
	}

	fn start_task(&self, worker_id: &str) -> Result<(), DurableError> {
		let task_id = self.admission_id(worker_id);
		match writer_call(&self.writer, move |store| store.mark_task_admission_started(&task_id)) {
			Ok(()) | Err(StoreError::Conflict(_)) | Err(StoreError::NotFound(_)) => Ok(()),
			Err(error) => Err(DurableError::from(error)),
		}
	}

	fn finish_task(&self, worker_id: &str, state: &str) -> Result<(), DurableError> {
		let task_id = self.admission_id(worker_id);
		let state = state.to_string();
		match writer_call(&self.writer, move |store| store.finish_task_admission(&task_id, &state)) {
			Ok(()) | Err(StoreError::Conflict(_)) | Err(StoreError::NotFound(_)) => Ok(()),
			Err(error) => Err(DurableError::from(error)),
		}
	}
}

fn replay_loaded_session(loaded: &LoadedSession) -> StoreResult<Vec<Message>> {
	let Some(projection) = &loaded.projection else {
		let mut messages = crate::runtime::history_messages_from_entries(&loaded.branch_messages)
			.map_err(|error| StoreError::Corrupt(error.to_string()))?;
		crate::runtime::normalize_history_lead(&mut messages);
		return Ok(messages);
	};
	if projection.preserve_branch {
		let mut branch = loaded.branch_messages.clone();
		apply_projection_rewrites(&mut branch, &projection.rewrites);
		let mut messages = crate::runtime::history_messages_from_entries(&branch)
			.map_err(|error| StoreError::Corrupt(error.to_string()))?;
		crate::runtime::normalize_history_lead(&mut messages);
		return Ok(messages);
	}
	let by_id: HashMap<&str, &MessageEntry> = loaded
		.messages
		.iter()
		.map(|entry| (entry.id.as_str(), entry))
		.collect();
	let mut restored = Vec::with_capacity(projection.kept.len() + projection.synthetic.len());
	for value in &projection.synthetic {
		restored.push(
			serde_json::from_value::<Message>(value.clone())
				.map_err(|error| StoreError::Corrupt(format!("child synthetic message: {error}")))?,
		);
	}
	let mut kept = Vec::with_capacity(projection.kept.len());
	for kept_id in &projection.kept {
		let Some(entry) = by_id.get(kept_id.as_str()) else {
			return Err(StoreError::Corrupt(format!(
				"child compaction projection references missing message {kept_id}"
			)));
		};
		kept.push((*entry).clone());
	}
	apply_projection_rewrites(&mut kept, &projection.rewrites);
	restored.extend(
		crate::runtime::history_messages_from_entries(&kept)
			.map_err(|error| StoreError::Corrupt(error.to_string()))?,
	);
	// Preserve a retained assistant/tool tail after the user compaction notice;
	// only an orphaned lead (no preceding user) is trimmed.
	crate::runtime::normalize_history_lead(&mut restored);
	Ok(restored)
}
impl ChildDurabilityFactory for StoreChildDurabilityFactory {
	fn owner_scope_key(&self) -> Option<String> {
		Some(format!("{}:{:#x}", self.session_id, Arc::as_ptr(&self.writer) as usize))
	}
	fn open_child(&self, worker_id: &str) -> Result<ChildDurability, DurableError> {
		let gate = self.gate(worker_id);
		let _guard = lock(&gate);
		let (child, identity, _) = self.open_session(worker_id)?;
		Ok(Self::handle(child, identity))
	}

	fn open_child_with_replay(
		&self,
		worker_id: &str,
	) -> Result<(ChildDurability, Option<Vec<Message>>), DurableError> {
		let gate = self.gate(worker_id);
		let _guard = lock(&gate);
		let (child, identity, loaded) = self.open_session(worker_id)?;
		let replay = loaded
			.as_ref()
			.map(replay_loaded_session)
			.transpose()
			.map_err(DurableError::from)?;
		Ok((Self::handle(child, identity), replay))
	}

	fn admit_child(&self, worker_id: &str, spec: &Value) -> Result<(), DurableError> {
		self.admit_task(worker_id, spec)
	}

	fn start_child(&self, worker_id: &str) -> Result<(), DurableError> {
		self.start_task(worker_id)
	}

	fn finish_child(&self, worker_id: &str, state: &str) -> Result<(), DurableError> {
		self.finish_task(worker_id, state)
	}

	fn import_legacy_child(
		&self,
		worker_id: &str,
		messages: &[Message],
	) -> Result<ChildDurability, DurableError> {
		let (child, identity, _) = self.open_session(worker_id)?;
		let id = worker_id.to_string();
		let existing = writer_call(&self.writer, move |store| {
			let Some(session) = store.session(&id)? else {
				return Ok(false);
			};
			let Some(branch) = session.active_branch_id else {
				return Ok(false);
			};
			Ok(!store.branch_messages(&branch)?.is_empty())
		});
		match existing {
			Ok(true) => {},
			Ok(false) => child
				.import_messages(messages)
				.map_err(DurableError::from)?,
			Err(error) => return Err(DurableError::from(error)),
		}
		Ok(Self::handle(child, identity))
	}

	fn load_child_messages(&self, worker_id: &str) -> Result<Option<Vec<Message>>, DurableError> {
		let id = worker_id.to_string();
		let db_path = self.writer.db_path().to_path_buf();
		// History revive is read-only: never take a writer lease and never run
		// load_parts (recover/reconcile).
		let messages = run_blocking(move || -> StoreResult<Option<Vec<Message>>> {
			let store = SqliteStore::open_read_only(&db_path)?;
			if store.session(&id)?.is_none() {
				return Ok(None);
			}
			let snapshot = store.load_session_snapshot(&id)?;
			let mut branch_messages = Vec::new();
			for row in &snapshot.branch_messages {
				let entry: SessionEntry = serde_json::from_value(row.payload.clone())
					.map_err(|error| StoreError::Corrupt(error.to_string()))?;
				if entry.kind == "message" {
					branch_messages.push(
						serde_json::from_value::<MessageEntry>(row.payload.clone())
							.map_err(|error| StoreError::Corrupt(error.to_string()))?,
					);
				}
			}
			let Some(projection) = snapshot.projection else {
				let mut messages = crate::runtime::history_messages_from_entries(&branch_messages)
					.map_err(|error| StoreError::Corrupt(error.to_string()))?;
				crate::runtime::normalize_history_lead(&mut messages);
				return Ok(Some(messages));
			};
			if projection.preserve_branch {
				apply_projection_rewrites(&mut branch_messages, &projection.rewrites);
				let mut messages = crate::runtime::history_messages_from_entries(&branch_messages)
					.map_err(|error| StoreError::Corrupt(error.to_string()))?;
				crate::runtime::normalize_history_lead(&mut messages);
				return Ok(Some(messages));
			}
			let mut session_messages = Vec::new();
			for row in &snapshot.session_messages {
				let entry: SessionEntry = serde_json::from_value(row.payload.clone())
					.map_err(|error| StoreError::Corrupt(error.to_string()))?;
				if entry.kind == "message" {
					session_messages.push(
						serde_json::from_value::<MessageEntry>(row.payload.clone())
							.map_err(|error| StoreError::Corrupt(error.to_string()))?,
					);
				}
			}
			let by_id: HashMap<&str, &MessageEntry> = session_messages
				.iter()
				.map(|entry| (entry.id.as_str(), entry))
				.collect();
			let mut restored = Vec::with_capacity(projection.kept.len() + projection.synthetic.len());
			for value in &projection.synthetic {
				restored.push(serde_json::from_value::<Message>(value.clone()).map_err(|error| {
					StoreError::Corrupt(format!("child synthetic message: {error}"))
				})?);
			}
			let mut kept = Vec::with_capacity(projection.kept.len());
			for kept_id in &projection.kept {
				let Some(entry) = by_id.get(kept_id.as_str()) else {
					return Err(StoreError::Corrupt(format!(
						"child compaction projection references missing message {kept_id}"
					)));
				};
				kept.push((*entry).clone());
			}
			apply_projection_rewrites(&mut kept, &projection.rewrites);
			restored.extend(
				crate::runtime::history_messages_from_entries(&kept)
					.map_err(|error| StoreError::Corrupt(error.to_string()))?,
			);
			crate::runtime::normalize_history_lead(&mut restored);
			Ok(Some(restored))
		})
		.map_err(DurableError::from)?;
		Ok(messages)
	}

	/// Cached ownership keeps the writer shared with the child, so a writer
	/// barrier is a proof of quiescence: every previously queued write is
	/// applied before the read-only snapshot opens. Without it a cached read
	/// could miss a write still sitting in the writer channel.
	fn load_child_messages_owned(
		&self,
		worker_id: &str,
		child: &ChildDurability,
	) -> Result<Option<Vec<Message>>, DurableError> {
		if child.identity().worker_id != worker_id {
			return Err(DurableError::new(
				"owned replay worker id does not match the cached child",
			));
		}
		let writer = Arc::clone(&self.writer);
		run_blocking(move || writer.barrier())
			.map_err(DurableError::from)?;
		self.load_child_messages(worker_id)
	}

	fn validate_child_generation(
		&self,
		worker_id: &str,
		producer_generation: u64,
	) -> Result<(), DurableError> {
		let parent_id = self.session_id.clone();
		let child_id = worker_id.to_string();
		writer_call(&self.writer, move |store| {
			// A contract epoch must never be newer than the epoch the parent
			// store has recorded: the parent only ever advances, so a stale
			// contract (spawned under an earlier root epoch) still passes.
			let Some(recorded) = store.session_producer_generation(&parent_id)? else {
				return Err(StoreError::Conflict(format!(
					"parent session {parent_id} has no recorded producer epoch"
				)));
			};
			if recorded < producer_generation {
				return Err(StoreError::Conflict(format!(
					"contract producer epoch {producer_generation} is newer than parent \
					 {parent_id} epoch {recorded}"
				)));
			}
			// The child row must belong to this parent; otherwise the contract
			// names a session owned by another lineage.
			let Some(child) = store.session(&child_id)? else {
				return Err(StoreError::NotFound(format!(
					"durable child session {child_id} does not exist"
				)));
			};
			if child.parent_session_id.as_deref() != Some(parent_id.as_str()) {
				return Err(StoreError::Corrupt(format!(
					"durable child session {child_id} is not parented to {parent_id}"
				)));
			}
			Ok(())
		})
		.map_err(DurableError::from)
	}

	fn enqueue_peer_delivery(
		&self,
		target_session: Option<&str>,
		sender: &str,
		message_id: &str,
		text: &str,
	) -> Result<String, DurableError> {
		let session_id = target_session
			.map(str::to_string)
			.unwrap_or_else(|| self.session_id.clone());
		let branch_session = session_id.clone();
		let origin_branch_id = writer_call(&self.writer, move |store| {
			let session = store.session(&branch_session)?.ok_or_else(|| {
				StoreError::NotFound(format!("target session {branch_session} does not exist"))
			})?;
			session.active_branch_id.ok_or_else(|| {
				StoreError::Corrupt(format!("target session {branch_session} has no active branch"))
			})
		})
		.map_err(DurableError::from)?;
		let delivery_id = format!("peer-{}", output::session_id());
		let payload = serde_json::json!({
			"kind": "peer-message",
			"from": sender,
			"msgId": message_id,
			"text": text,
			"deliveryId": delivery_id,
		});
		let record = NewDelivery {
			delivery_id: delivery_id.clone(),
			worker_id: format!("peer:{sender}"),
			session_id,
			origin_branch_id,
			payload,
		};
		writer_call(&self.writer, move |store| store.enqueue_delivery(record))
			.map_err(DurableError::from)?;
		Ok(delivery_id)
	}

	fn mark_peer_delivery_consumed(&self, delivery_id: &str) -> Result<(), DurableError> {
		let delivery_id = delivery_id.to_string();
		let now = unix_ms();
		writer_call(&self.writer, move |store| {
			store.mark_delivery_delivered(&delivery_id, now)?;
			store.mark_delivery_processed(&delivery_id, now)
		})
		.map_err(DurableError::from)
	}

	fn withdraw_peer_delivery(&self, delivery_id: &str) -> Result<(), DurableError> {
		let delivery_id = delivery_id.to_string();
		writer_call(&self.writer, move |store| {
			store.withdraw_pending_delivery(&delivery_id).map(|_| ())
		})
		.map_err(DurableError::from)
	}
}

#[derive(Debug)]
struct StoreWorkerCompletion {
	writer: Arc<DurableWriter>,
	identity: WorkerIdentity,
}

impl WorkerCompletionSink for StoreWorkerCompletion {
	fn complete_worker(
		&self,
		identity: &WorkerIdentity,
		completion: Value,
		delivery: Value,
	) -> Result<(), DurableError> {
		if identity != &self.identity {
			return Err(DurableError::new("worker identity does not match the opened child scope"));
		}
		let writer = Arc::clone(&self.writer);
		let record = WorkerCompletion {
			// The spawn-time result key is both durable identities. The delivery
			// id stays stable across retries and restarts.
			worker_id: identity.worker_id.clone(),
			delivery_id: identity.worker_id.clone(),
			session_id: identity.session_id.clone(),
			origin_branch_id: identity.origin_branch_id.clone(),
			completion,
			delivery,
		};
		writer_call(&writer, move |store| store.complete_worker(record))
			.map_err(DurableError::from)
	}
}

/// Run a synchronous writer job without blocking the async runtime. On a
/// multi-thread runtime the job runs on the blocking pool; elsewhere (tests,
/// pre-runtime callers) it runs inline.
fn run_blocking<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> T {
	match Handle::try_current() {
		Ok(handle) if handle.runtime_flavor() == RuntimeFlavor::MultiThread => {
			match tokio::task::block_in_place(|| handle.block_on(tokio::task::spawn_blocking(job))) {
				Ok(value) => value,
				Err(error) => panic!("session store blocking job failed: {error}"),
			}
		},
		_ => job(),
	}
}

fn writer_call<T: Send + 'static>(
	writer: &Arc<DurableWriter>,
	operation: impl FnOnce(&mut SqliteStore) -> StoreResult<T> + Send + 'static,
) -> StoreResult<T> {
	let writer = Arc::clone(writer);
	run_blocking(move || writer.call(operation))
}

fn unix_ms() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
}

impl DurableSession {
	/// Child-scope factory rooted at this session. The root writer thread is
	/// shared, so child messages/intents and root completions serialize on one
	/// SQLite connection.
	#[must_use]
	pub fn durable_child_factory(&self) -> Arc<dyn ChildDurabilityFactory> {
		Arc::new(StoreChildDurabilityFactory {
			writer: Arc::clone(&self.writer),
			session_id: self.session_id.clone(),
			cursor: Arc::clone(&self.cursor),
			producer_generation: self.producer_generation,
			gates: Arc::new(Mutex::new(HashMap::new())),
		})
	}
}

fn load_parts(store: &mut SqliteStore, session_id: &str) -> StoreResult<LoadedParts> {
	store.recover_unmessaged_outcomes(session_id)?;
	// Unresolved-intent recovery runs only from open_with_writer after the
	// exclusive cooperative lease is held. load_parts stays callable for live
	// reloads and must not recover again (would race a peer if called without
	// ownership). recover_unmessaged_outcomes remains idempotent repair here.
	store.reconcile_durable_projection(session_id)?;
	let record: SessionRecord = store
		.session(session_id)?
		.ok_or_else(|| StoreError::NotFound(format!("session {session_id} not found")))?;
	let projection = match record.payload.get("durableProjection") {
		None => None,
		Some(value) => Some(crate::session_store::parse_stored_projection(value)?),
	};
	let header = serde_json::from_value::<SessionHeader>(record.payload.clone()).ok();
	let branch_id = record
		.active_branch_id
		.ok_or_else(|| StoreError::Corrupt(format!("session {session_id} has no active branch")))?;
	let branch = store
		.branch(&branch_id)?
		.ok_or_else(|| StoreError::Corrupt(format!("branch {branch_id} not found")))?;
	let leaf = branch.leaf_message_id;
	let rows = store.session_messages(session_id)?;
	let mut entries = Vec::with_capacity(rows.len());
	let mut messages = Vec::new();
	for row in rows {
		if let Ok(entry) = serde_json::from_value::<SessionEntry>(row.payload.clone()) {
			entries.push(entry);
		}
		if let Ok(message) = serde_json::from_value::<MessageEntry>(row.payload) {
			messages.push(message);
		}
	}
	let mut branch_path: Vec<SessionEntry> = Vec::new();
	let mut branch_messages = Vec::new();
	for row in store.branch_messages(&branch_id)? {
		if let Ok(entry) = serde_json::from_value::<SessionEntry>(row.payload.clone()) {
			branch_path.push(entry);
		}
		if let Ok(message) = serde_json::from_value::<MessageEntry>(row.payload) {
			branch_messages.push(message);
		}
	}
	derive_turn_history(&branch_messages).map_err(StoreError::Corrupt)?;
	Ok(LoadedParts {
		branch_id,
		leaf,
		entries,
		branch_path,
		messages,
		branch_messages,
		header,
		projection,
	})
}

fn session_digest(message: &SessionMessage) -> u64 {
	// Revision identity is the replay-visible content only. Provider metadata
	// (api/model/usage/attribution/stopReason/disabledFeatures) is not restored
	// by every resume path, so including it would make a valid replay diverge.
	let mut canonical = serde_json::json!({
		"role": message.role,
		"content": message.content,
		"toolCallId": message.tool_call_id,
		"toolName": message.tool_name,
		"isError": message.is_error,
	});
	// Persistence masks credentials in the stored payload, so the revision
	// identity must be computed over the masked form too: hashing raw text
	// here would disagree with the stored row after a branch cut or a
	// message-keeping compaction and reject a valid resume seed.
	crate::auth::error::redact_session_message_value(&mut canonical);
	xxh64(&serde_json::to_vec(&canonical).unwrap_or_default(), 0)
}

/// Whether the synthetic prefix replayed before the first message row keeps a
/// leading assistant/tool run, mirroring `CheckpointHost::context_messages`
/// plus [`crate::runtime::normalize_history_lead`].
///
/// `normalize_history_lead` drops a leading assistant/tool run that follows
/// nothing but leading system blocks; a `Role::User` or `Role::Developer`
/// message keeps it. A non-preserving projection carries its prefix verbatim in
/// [`StoredProjection::synthetic`]. Under branch replay the prefix is derived
/// from the path entries after the latest `/clear`: a non-empty
/// `branch_summary` and a non-empty `compaction` custom message render as user
/// messages, prewalk continue/checklist guidance renders as developer guidance,
/// and every other marker renders as a system message.
fn synthetic_prefix_retains_lead(
	projection: Option<&StoredProjection>,
	path_entries: &[SessionEntry],
) -> bool {
	if let Some(projection) = projection.filter(|projection| !projection.preserve_branch) {
		for value in &projection.synthetic {
			let Ok(message) = serde_json::from_value::<Message>(value.clone()) else {
				continue;
			};
			if message.role == Role::System {
				continue;
			}
			// `normalize_history_lead` strips only a lead that follows nothing but
			// leading system blocks; a user or developer message keeps it.
			return matches!(message.role, Role::User | Role::Developer);
		}
		return false;
	}
	let start = path_entries
		.iter()
		.rposition(|entry| entry.kind == "reset_boundary")
		.map_or(0, |index| index + 1);
	let mut anchored = false;
	for entry in &path_entries[start..] {
		match entry.kind.as_str() {
			"message" => {
				// Archive-only rows never reach provider replay, so they cannot
				// terminate the synthetic prefix.
				if !path_message_replays(entry) {
					continue;
				}
				if matches!(path_message_role(entry), Some("user" | "developer")) {
					anchored = true;
				}
				break;
			},
			"branch_summary" => {
				if entry
					.extra
					.get("summary")
					.and_then(Value::as_str)
					.is_some_and(|summary| !summary.is_empty())
				{
					anchored = true;
				}
			},
			"custom_message" => {
				let Some(custom_type) =
					entry.extra.get("customType").and_then(Value::as_str)
				else {
					continue;
				};
				// `context_messages` never resurrects the one-run plan nudge.
				if custom_type == crate::prewalk::PREWALK_PLAN_TYPE {
					continue;
				}
				// Empty custom messages are not replayed at all.
				let Some(text) = path_custom_message_text(entry) else {
					continue;
				};
				if text.is_empty() {
					continue;
				}
				if custom_type == "compaction"
					|| custom_type == crate::prewalk::PREWALK_CONTINUE_TYPE
					|| custom_type == crate::prewalk::PREWALK_CHECKLIST_TYPE
				{
					anchored = true;
				}
			},
			_ => {},
		}
	}
	anchored
}

fn path_message_role(entry: &SessionEntry) -> Option<&str> {
	entry.extra.get("message")?.get("role")?.as_str()
}

/// The text `CheckpointHost::context_messages` replays for a custom message.
fn path_custom_message_text(entry: &SessionEntry) -> Option<String> {
	match entry.extra.get("content")? {
		Value::String(text) => Some(text.clone()),
		Value::Array(parts) => Some(
			parts
				.iter()
				.filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
				.filter_map(|part| part.get("text").and_then(Value::as_str))
				.collect::<Vec<_>>()
				.join("\n"),
		),
		_ => None,
	}
}

/// Whether a `"message"` path entry survives into provider replay. Mirrors
/// [`crate::session::replayable_message_entries`] (bare aborted/errored partial
/// assistants are archive-only) plus the developer-guidance empty-text skip in
/// `CheckpointHost::context_messages`.
fn path_message_replays(entry: &SessionEntry) -> bool {
	let Ok(message_entry) =
		serde_json::from_value::<MessageEntry>(serde_json::to_value(entry).unwrap_or(Value::Null))
	else {
		return true;
	};
	if message_entry.message.role == "developer"
		&& message_entry.message.content.text().trim().is_empty()
	{
		return false;
	}
	!crate::session::replayable_message_entries(std::slice::from_ref(&message_entry)).is_empty()
}

/// Roles the durable seed/replay machinery persists and aligns.
///
/// `bashExecution` joins only when the stored message is not excluded; its
/// provider projection is a user message, which `projected_digest` hashes
/// identically to the live `runtime::history_messages_from_entries` view.
fn durable_replay_role(entry: &MessageEntry) -> bool {
	match entry.message.role.as_str() {
		"user" | "assistant" | "toolResult" => true,
		"bashExecution" => {
			entry
				.message
				.extra
				.get("excludeFromContext")
				.and_then(serde_json::Value::as_bool)
				!= Some(true)
		},
		_ => false,
	}
}

/// Seed the resume cursor. A persisted projection selects the retained archive
/// rows (and omits the synthetic notice, which is runtime-only and replayed by
/// `context_messages`); otherwise the whole active branch is the seed.
fn seed_entries(
	branch: &[MessageEntry],
	projection: Option<&StoredProjection>,
	all: &[MessageEntry],
	path_entries: &[SessionEntry],
) -> StoreResult<Vec<(u64, Option<String>)>> {
	let by_id: HashMap<&str, &MessageEntry> =
		all.iter().map(|entry| (entry.id.as_str(), entry)).collect();
	let mut source: Vec<MessageEntry> = match projection {
		Some(projection) if !projection.preserve_branch => projection
			.kept
			.iter()
			.filter_map(|id| by_id.get(id.as_str()).map(|entry| (*entry).clone()))
			.collect(),
		_ => {
			// Mirror `CheckpointHost::context_messages`: an assistant batch may
			// have sibling tool results on another branch; they are replayed
			// immediately after the call. The seed must include them or resume
			// sees a shorter/different projection than the host.
			let mut ordered = Vec::with_capacity(branch.len());
			let mut emitted: HashSet<String> = HashSet::new();
			for entry in branch {
				if !emitted.insert(entry.id.clone()) {
					continue;
				}
				ordered.push(entry.clone());
				if entry.message.role != "assistant" {
					continue;
				}
				let call_ids: HashSet<String> = entry
					.message
					.content
					.parts()
					.iter()
					.filter(|part| part.kind == "toolCall")
					.filter_map(|part| {
						part
							.extra
							.get("id")
							.and_then(Value::as_str)
							.map(str::to_string)
					})
					.collect();
				for sibling in all.iter().filter(|sibling| {
					sibling.message.role == "toolResult"
						&& sibling
							.message
							.tool_call_id
							.as_deref()
							.is_some_and(|id| call_ids.contains(id))
						&& crate::session::chains_to_assistant(
							&by_id,
							sibling.parent_id.as_deref(),
							&entry.id,
						)
				}) {
					if emitted.insert(sibling.id.clone()) {
						ordered.push(sibling.clone());
					}
				}
			}
			ordered
		},
	};
	if let Some(projection) = projection {
		apply_projection_rewrites(&mut source, &projection.rewrites);
	}
	// Provider-replay projection: bare partial aborted/error assistants drop;
	// completed assistants with cancelled/errored tool outcomes stay, with
	// their interrupted text/thinking stripped by `projected_digest`. Then
	// apply the latest `/clear` reset_boundary so pre-boundary turns leave the
	// seed.
	let replayable = crate::session::replayable_message_entries(&source);
	let path_refs: Vec<&SessionEntry> = path_entries.iter().collect();
	let replayable = crate::session::filter_messages_after_reset(&path_refs, &replayable);
	// Match `normalize_history_lead`, which the live replay applies to the
	// branch/reset view: an orphaned assistant/tool lead is not part of the
	// normalized replay, so it must not be part of the resume seed either
	// (otherwise the first durable write aligns against a longer revision).
	// The lead survives only when the synthetic prefix that
	// `CheckpointHost::context_messages` emits ahead of the first message row
	// actually projects a `Role::User` anchor (compaction summary/notice or
	// branch summary); a system-only or absent prefix leaves the lead orphaned.
	let replayable: Vec<&MessageEntry> = if synthetic_prefix_retains_lead(projection, path_entries) {
		replayable
	} else {
		replayable
			.iter()
			.copied()
			.skip_while(|entry| {
				matches!(entry.message.role.as_str(), "assistant" | "toolResult")
			})
			.collect()
	};

	// Ensure replay avoids dangling calls, failing closed when unresolvable.
	for (idx, entry) in replayable.iter().enumerate() {
		if entry.message.role == "assistant" {
			let tool_calls: Vec<String> = entry
				.message
				.content
				.parts()
				.iter()
				.filter(|part| part.kind == "toolCall")
				.filter_map(|part| {
					part
						.extra
						.get("id")
						.and_then(Value::as_str)
						.map(str::to_string)
				})
				.collect();
			if !tool_calls.is_empty() {
				let mut matched = HashSet::new();
				for next in &replayable[idx + 1..] {
					if next.message.role == "toolResult" {
						if let Some(id) = &next.message.tool_call_id {
							matched.insert(id.clone());
						}
					} else if next.message.role == "assistant" || next.message.role == "user" {
						break;
					}
				}
				for call_id in &tool_calls {
					if !matched.contains(call_id) {
						return Err(StoreError::Corrupt(format!(
							"unresolvable dangling tool call {call_id} in assistant turn {}; replay refused",
							entry.id
						)));
					}
				}
			}
		}
	}

	replayable
		.into_iter()
		.filter(|entry| durable_replay_role(entry))
		.map(|entry| projected_digest(entry).map(|digest| (digest, Some(entry.id.clone()))))
		.collect()
}

/// Validate branch replay with the durable resume-seed pairing rules.
pub fn validate_replay_seed(branch: &[MessageEntry]) -> StoreResult<()> {
	seed_entries(branch, None, branch, &[]).map(|_| ())
}

#[cfg(test)]
mod runtime_replay_validation_tests {
	use super::validate_runtime_replay;
	use pi_agent::{Message, ToolCall};

	#[test]
	fn synthetic_tool_call_pairs_with_kept_tool_result() {
		let synthetic = Message::assistant_with_tools(
			"call",
			vec![ToolCall { id: "c1".into(), name: "tool".into(), arguments: serde_json::json!({}) }],
		);
		let result = Message::tool_with_status("c1", "tool", "ok", false);
		assert!(validate_runtime_replay(&[synthetic, result]).is_ok());
	}

	#[test]
	fn synthetic_dangling_tool_call_fails_closed() {
		let synthetic = Message::assistant_with_tools(
			"call",
			vec![ToolCall {
				id: "missing".into(),
				name: "tool".into(),
				arguments: serde_json::json!({}),
			}],
		);
		assert!(validate_runtime_replay(&[synthetic]).is_err());
	}
	#[test]
	fn duplicate_call_ids_require_matching_result_count() {
		let calls = Message::assistant_with_tools(
			"call",
			vec![
				ToolCall { id: "same".into(), name: "tool".into(), arguments: serde_json::json!({}) },
				ToolCall { id: "same".into(), name: "tool".into(), arguments: serde_json::json!({}) },
			],
		);
		let result = || Message::tool_with_status("same", "tool", "ok", false);
		assert!(validate_runtime_replay(&[calls.clone(), result()]).is_err());
		assert!(validate_runtime_replay(&[calls, result(), result()]).is_ok());
	}

	#[test]
	fn runtime_tool_call_representation_uses_single_canonical_source() {
		let mut message = Message::assistant_with_tools(
			"call",
			vec![ToolCall {
				id: "same".into(),
				name: "tool".into(),
				arguments: serde_json::json!({}),
			}],
		);
		message
			.parts
			.push(pi_agent::ContentPart::tool_call("same", "tool", serde_json::json!({})));
		let result = Message::tool_with_status("same", "tool", "ok", false);
		assert!(validate_runtime_replay(&[message, result]).is_ok());
	}
}

pub fn validate_runtime_replay(messages: &[pi_agent::Message]) -> StoreResult<()> {
	let mut pending: HashMap<String, usize> = HashMap::new();
	for message in messages {
		match message.role {
			pi_agent::Role::Assistant => {
				if !pending.is_empty() {
					return Err(StoreError::Corrupt(format!(
						"unresolvable dangling tool call(s): {}",
						pending.keys().cloned().collect::<Vec<_>>().join(", ")
					)));
				}
				if !message.tool_calls.is_empty() {
					for call in &message.tool_calls {
						*pending.entry(call.id.clone()).or_default() += 1;
					}
				} else {
					for part in &message.parts {
						if let pi_agent::ContentPart::ToolCall { id, .. } = part {
							*pending.entry(id.clone()).or_default() += 1;
						}
					}
				}
			},
			pi_agent::Role::Tool => {
				let id = message
					.tool_call_id
					.as_deref()
					.ok_or_else(|| StoreError::Corrupt("tool result missing toolCallId".into()))?;
				let Some(count) = pending.get_mut(id) else {
					return Err(StoreError::Corrupt(format!("tool result has no pending call {id}")));
				};
				*count -= 1;
				if *count == 0 {
					pending.remove(id);
				}
			},
			pi_agent::Role::User if !pending.is_empty() => {
				return Err(StoreError::Corrupt(
					"user message interrupts unresolved tool calls".into(),
				));
			},
			_ => {},
		}
	}
	if !pending.is_empty() {
		return Err(StoreError::Corrupt(format!(
			"unresolvable dangling tool call(s): {}",
			pending.keys().cloned().collect::<Vec<_>>().join(", ")
		)));
	}
	Ok(())
}

/// Revision of a stored row as the live loop will see it after replay.
///
/// Storage writers are not byte-compatible: TS/imported logs keep plain text
/// as a string, while this writer projects text-only turns as one text part.
/// The seed must therefore hash the provider-visible projection, not the raw
/// stored payload, or the same turn can never align on the next write. A row
/// that cannot be projected is corrupt, never silently hashed raw.
fn projected_digest(entry: &MessageEntry) -> StoreResult<u64> {
	let mut messages = crate::runtime::history_messages_from_entries(std::slice::from_ref(entry))
		.map_err(|error| {
			StoreError::Corrupt(format!("cannot project stored revision {}: {error}", entry.id))
		})?;
	let message = messages.pop().ok_or_else(|| {
		StoreError::Corrupt(format!("stored revision {} has no replayable projection", entry.id))
	})?;
	let projected = DurableSession::project_message(&message).ok_or_else(|| {
		StoreError::Corrupt(format!(
			"stored revision {} is runtime-only and cannot seed a conversation",
			entry.id
		))
	})?;
	Ok(session_digest(&projected))
}

/// Match an incoming conversation view against the stored replay seed.
///
/// Runtime-only messages occupy no durable row, so they are skipped. Returns
/// the boundary just past the last matched stored row plus the durable ids of
/// every matched message, or `None` when the incoming view diverges.
fn align_seed(
	messages: &[Message],
	digests: &[u64],
	seed: &[(u64, Option<String>)],
) -> Option<(usize, Vec<Option<String>>)> {
	let mut matched: Vec<Option<String>> = vec![None; messages.len()];
	let mut seen = 0usize;
	let mut boundary = seed.is_empty().then_some(0);
	for (index, message) in messages.iter().enumerate() {
		if DurableSession::project_message(message).is_none() {
			continue;
		}
		let Some((revision, id)) = seed.get(seen) else {
			break;
		};
		if digests[index] != *revision {
			break;
		}
		matched[index] = id.clone();
		seen += 1;
		if seen == seed.len() {
			boundary = Some(index + 1);
			break;
		}
	}
	boundary.map(|boundary| (boundary, matched))
}

fn root_branch_id(session_id: &str) -> String {
	format!("{session_id}.main")
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
	mutex
		.lock()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One stored session as ACP listing/export sees it.
#[derive(Debug, Clone)]
pub struct StoredSessionSummary {
	pub id: String,
	pub cwd: String,
	pub title: Option<String>,
	pub modified_ms: i64,
	/// Message-kind rows on the active branch (not branch_summary / reset markers).
	pub message_count: usize,
	/// Derived listing status: `interrupted` when a stream draft or unfinished
	/// tool-use turn is present; otherwise `idle`. Live process liveness is a
	/// Wave-2 concern (`active`).
	pub status: String,
}

/// Derive listing status from saved SQLite state only (no process table).
pub fn derive_session_status(
	store: &SqliteStore,
	record: &crate::session_store::SessionRecord,
) -> StoreResult<String> {
	let Some(branch_id) = record.active_branch_id.as_deref() else {
		return Ok("idle".to_string());
	};
	if store
		.stream_draft(&record.id, branch_id)?
		.is_some_and(|text| !text.is_empty())
	{
		return Ok("interrupted".to_string());
	}
	let rows = store.branch_messages(branch_id)?;
	for row in rows.iter().rev() {
		let Ok(entry) = serde_json::from_value::<MessageEntry>(row.payload.clone()) else {
			continue;
		};
		if entry.message.role != "assistant" {
			continue;
		}
		let stop = entry
			.message
			.stop_reason
			.as_deref()
			.and_then(pi_agent::StopReason::parse);
		if matches!(
			stop,
			Some(pi_agent::StopReason::Aborted | pi_agent::StopReason::Error)
		) {
			return Ok("interrupted".to_string());
		}
		if matches!(stop, Some(pi_agent::StopReason::ToolUse)) {
			let call_ids: HashSet<String> = entry
				.message
				.content
				.parts()
				.iter()
				.filter(|part| part.kind == "toolCall")
				.filter_map(|part| {
					part
						.extra
						.get("id")
						.and_then(Value::as_str)
						.map(str::to_string)
				})
				.collect();
			if call_ids.is_empty() {
				break;
			}
			let matched: HashSet<String> = rows
				.iter()
				.filter_map(|row| {
					serde_json::from_value::<MessageEntry>(row.payload.clone()).ok()
				})
				.filter(|msg| msg.message.role == "toolResult")
				.filter_map(|msg| msg.message.tool_call_id.clone())
				.filter(|id| call_ids.contains(id))
				.collect();
			if matched.len() < call_ids.len() {
				return Ok("interrupted".to_string());
			}
		}
		break;
	}
	Ok("idle".to_string())
}

/// List every session in one project's database, newest first. Returns an
/// empty list when the database does not exist; read-only (no writer lease).
pub fn list_session_summaries(dir: &Path) -> StoreResult<Vec<StoredSessionSummary>> {
	let db_path = database_path(dir);
	if !db_path.exists() {
		return Ok(Vec::new());
	}
	let store = SqliteStore::open_read_only(&db_path)?;
	let mut summaries = Vec::new();
	for record in store.list_sessions()? {
		let header = serde_json::from_value::<SessionHeader>(record.payload.clone()).ok();
		let message_count = record
			.active_branch_id
			.as_deref()
			.and_then(|branch| store.branch_messages(branch).ok())
			.map(|messages| {
				messages
					.iter()
					.filter(|row| {
						serde_json::from_value::<SessionEntry>(row.payload.clone())
							.ok()
							.is_some_and(|entry| entry.kind == "message")
					})
					.count()
			})
			.unwrap_or_default();
		let status = derive_session_status(&store, &record).unwrap_or_else(|_| "idle".to_string());
		summaries.push(StoredSessionSummary {
			id: record.id,
			cwd: header
				.as_ref()
				.map(|header| header.cwd.clone())
				.unwrap_or_default(),
			title: header.and_then(|header| header.title),
			modified_ms: record.updated_at_ms,
			message_count,
			status,
		});
	}
	Ok(summaries)
}

/// Delete a session tree (parent + child subagent sessions) and their artifact
/// directories. Rows for the whole tree are removed from this project's SQLite;
/// other sessions stay untouched. Shared blobs are **not** deleted here — the
/// blob store can be shared across projects/executions, so unreferenced blobs
/// are left to `arag gc`, which proves global absence with `--apply`.
pub fn delete_session_cascade(dir: &Path, session_id: &str) -> StoreResult<Vec<String>> {
	let db_path = database_path(dir);
	if !db_path.exists() {
		return Err(StoreError::NotFound(format!(
			"session database {} does not exist",
			db_path.display()
		)));
	}
	let mut store = SqliteStore::open(&db_path)?;
	if store.session(session_id)?.is_none() {
		return Err(StoreError::NotFound(format!("session {session_id} does not exist")));
	}
	let deleted = store.delete_session_tree(session_id)?;
	for id in &deleted {
		let Some(art) = crate::session::artifacts_directory_for(&session_path(dir, id)) else {
			continue;
		};
		if art.is_dir() {
			std::fs::remove_dir_all(&art).map_err(|error| {
				StoreError::Io(std::io::Error::new(
					std::io::ErrorKind::Other,
					format!("cannot remove artifacts {}: {error}", art.display()),
				))
			})?;
		}
	}
	Ok(deleted)
}

/// Virtual per-session path for a durable id. The content lives in the shared
/// database; this path keeps artifact directories and CLI arguments stable.
#[must_use]
pub fn session_path(dir: &Path, id: &str) -> PathBuf {
	dir.join(format!("{id}.jsonl"))
}

/// Whether the database already contains this session. Checks the database
/// in read-only mode without write locks or migrations; a missing file is
/// answered without creating one.
pub fn session_exists(db_path: &Path, session_id: &str) -> StoreResult<bool> {
	if !db_path.exists() {
		return Ok(false);
	}
	let connection =
		rusqlite::Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
	connection.busy_timeout(std::time::Duration::from_millis(5000))?;
	let exists = connection
		.query_row("SELECT 1 FROM sessions WHERE id = ? LIMIT 1", [session_id], |_row| Ok(()))
		.optional()?
		.is_some();
	Ok(exists)
}

/// Newest stored session id for `--continue`. Read-only query on the same
/// authority; the writer thread is not involved and nothing is created when
/// the database is absent.
pub fn latest_session_id(db_path: &Path) -> StoreResult<Option<String>> {
	if !db_path.exists() {
		return Ok(None);
	}
	let connection =
		rusqlite::Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
	connection.busy_timeout(std::time::Duration::from_secs(5))?;
	let id = connection
		.query_row(
			"SELECT id FROM sessions ORDER BY updated_at_ms DESC, created_at_ms DESC LIMIT 1",
			[],
			|row| row.get::<_, String>(0),
		)
		.optional()?;
	Ok(id)
}

/// Database path for one project's sessions. A single file is the authority for
/// every session in that directory.
#[must_use]
pub fn database_path(session_dir: &Path) -> PathBuf {
	session_dir.join("sessions.db")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn revision_digest_is_computed_over_the_masked_form() {
		// Persistence masks the payload; the revision identity must therefore
		// hash the masked text, or a branch cut followed by a resume-seed
		// comparison rejects a valid history.
		let secret = "digest-mask-secret-71ab2c";
		crate::auth::known_secrets::register(secret);
		let raw = SessionMessage::user(MessageContent::Text(format!("tool echoed {secret} here")), 7);
		let masked =
			SessionMessage::user(MessageContent::Text("tool echoed [REDACTED] here".to_string()), 7);
		assert_eq!(session_digest(&raw), session_digest(&masked));
	}

	fn header(id: &str, parent: Option<&str>) -> SessionHeader {
		SessionHeader {
			kind: "session".to_string(),
			version: 3,
			id: id.to_string(),
			timestamp: output::iso8601(SystemTime::now()),
			cwd: std::env::temp_dir().display().to_string(),
			model: None,
			provider: None,
			title: None,
			title_source: None,
			additional_directories: Vec::new(),
			parent_session: parent.map(str::to_string),
			previous_session_files: Vec::new(),
			provider_prompt_cache_key: None,
		}
	}

	fn temp_db(tag: &str) -> (PathBuf, PathBuf) {
		let dir = std::env::temp_dir().join(format!(
			"omp-durable-child-{}-{}-{tag}",
			std::process::id(),
			output::session_id()
		));
		crate::session_store::create_private_dir(&dir).expect("temp dir");
		let path = dir.join("sessions.db");
		(dir, path)
	}

	#[tokio::test]
	async fn content_only_rewrites_persist_and_replay_after_resume() {
		let (dir, path) = temp_db("rewrite-resume");
		let session =
			DurableSession::create(&path, header("rewrite", None)).expect("create session");
		let messages = vec![
			Message::user("read the file"),
			Message::assistant_with_tools(
				"reading",
				vec![ToolCall {
					id: "read-1".to_string(),
					name: "read".to_string(),
					arguments: serde_json::json!({ "path": "src/lib.rs" }),
				}],
			),
			Message::tool("read-1", "full file body ".repeat(50)),
			Message::user("continue"),
		];
		session.persist_messages(&messages).await.expect("persist");
		let mut rewritten = messages.clone();
		rewritten[2].content = "[read superseded]".to_string();
		session
			.compacted_rewrites(&rewritten, None, &[2])
			.await
			.expect("persist content-only rewrite");
		session
			.persist_messages(&rewritten)
			.await
			.expect("the next write must align with the rewritten digests");

		let loaded = session.load().expect("reload");
		assert_eq!(loaded.messages.len(), messages.len());
		let projection = loaded.projection.as_ref().expect("projection");
		assert!(projection.preserve_branch);
		assert!(projection.kept.is_empty());
		assert_eq!(projection.rewrites.len(), 1);
		let (rewritten_id, rewritten_content) =
			projection.rewrites.iter().next().expect("one rewrite");
		assert_eq!(rewritten_content.as_str(), "[read superseded]");
		let rewritten_id = rewritten_id.clone();
		let replay = replay_loaded_session(&loaded).expect("resume replay");
		assert_eq!(replay.len(), messages.len());
		assert_eq!(replay[2].content, "[read superseded]");
		assert_eq!(replay[2].role, Role::Tool);
		assert_eq!(replay[3].content, "continue");

		drop(session);
		let (reopened, loaded) =
			DurableSession::open(&path, "rewrite", header("rewrite", None)).expect("reopen");
		let loaded = loaded.expect("loaded session");
		assert_eq!(
			loaded
				.projection
				.as_ref()
				.and_then(|projection| projection.rewrites.get(&rewritten_id))
				.map(String::as_str),
			Some("[read superseded]")
		);
		let replay = replay_loaded_session(&loaded).expect("reopened replay");
		assert_eq!(replay[2].content, "[read superseded]");
		drop(reopened);
		std::fs::remove_dir_all(dir).ok();
	}

	#[tokio::test]
	async fn interrupted_tool_batch_digest_matches_scrubbed_replay_after_resume() {
		let (dir, path) = temp_db("interrupted-digest");
		let id = "interrupted-digest";
		let user = Message::user("run the tool");
		let mut assistant = Message::assistant_with_tools(
			"partial answer",
			vec![ToolCall {
				id: "call_dead".to_string(),
				name: "read".to_string(),
				arguments: serde_json::json!({"path": "a.txt"}),
			}],
		);
		assistant.parts = vec![
			pi_agent::ContentPart::text("partial answer"),
			pi_agent::ContentPart::thinking_with_signature("dead plan", "sig-dead"),
			pi_agent::ContentPart::tool_call(
				"call_dead",
				"read",
				serde_json::json!({"path": "a.txt"}),
			),
		];
		assistant.stop_reason = Some(StopReason::Aborted);
		assistant.error_message = Some("Interrupted by user".to_string());
		let result = Message::tool_with_status(
			"call_dead",
			"read",
			"[Tool execution interrupted by user]",
			true,
		);
		{
			let session = DurableSession::create(&path, header(id, None)).expect("create");
			session
				.persist_messages(&[user.clone(), assistant.clone(), result.clone()])
				.await
				.expect("persist completed batch");
			session
				.finish_turn("aborted", Some("Interrupted by user"))
				.await
				.expect("finish_turn");
		}

		let (session, loaded) = DurableSession::open(&path, id, header(id, None)).expect("reopen");
		let loaded = loaded.expect("loaded session");
		let stored = loaded
			.branch_messages
			.iter()
			.find(|entry| entry.message.role == "assistant")
			.expect("stored assistant");
		assert!(
			serde_json::to_string(stored)
				.expect("serialize stored")
				.contains("dead plan"),
			"archival data keeps the interrupted fragment"
		);
		let replay = replay_loaded_session(&loaded).expect("replay");
		let replayed = replay
			.iter()
			.find(|message| message.role == Role::Assistant)
			.expect("replayed assistant");
		assert_eq!(replayed.content, "");
		assert_eq!(replayed.parts.len(), 1);
		assert!(matches!(
			replayed.parts[0],
			pi_agent::ContentPart::ToolCall { .. }
		));
		let wire = serde_json::to_string(&replay).expect("serialize replay");
		assert!(!wire.contains("dead plan"), "interrupted thinking must not replay: {wire}");
		assert!(!wire.contains("partial answer"), "interrupted text must not replay: {wire}");

		// The live loop still holds the unscrubbed message. Re-persisting that
		// view after resume must align with the scrubbed seed, not duplicate the
		// aborted batch.
		session
			.persist_messages(&[user, assistant, result])
			.await
			.expect("live view re-persist");
		let after = session.load().expect("reload");
		assert_eq!(
			after.branch_messages.len(),
			3,
			"no duplicated aborted batch: {:?}",
			after.branch_messages
		);
		drop(session);
		std::fs::remove_dir_all(dir).ok();
	}

	#[tokio::test]
	async fn child_intent_precedes_effect_and_completion_keeps_spawn_origin() {
		let (dir, path) = temp_db("factory");
		let root = Arc::new(
			DurableSession::create(&path, header("root", None)).expect("create root session"),
		);
		let origin = root.active_branch();
		let factory = root.durable_child_factory();
		let child = factory.open_child("ns:task-1").expect("open child scope");
		assert_eq!(child.identity().session_id, "root");
		assert_eq!(child.identity().origin_branch_id, origin);

		let execution_id = child
			.boundary()
			.begin_execution(&ToolCall {
				id: "call-1".to_string(),
				name: "bash".to_string(),
				arguments: serde_json::json!({ "command": "true" }),
			})
			.await
			.expect("child intent before effect");
		let store = SqliteStore::open(&path).expect("reopen store");
		let unresolved = store
			.unresolved_intents("ns:task-1")
			.expect("child intents");
		assert_eq!(unresolved.len(), 1);
		assert_eq!(unresolved[0].execution_id, execution_id);
		assert_eq!(store.outcome(&execution_id).expect("outcome"), None);
		drop(store);

		child
			.complete(
				serde_json::json!({ "status": "completed" }),
				serde_json::json!({ "text": "done" }),
			)
			.expect("complete child");
		let store = SqliteStore::open(&path).expect("reopen store");
		let pending = store.pending_deliveries("root").expect("pending");
		assert_eq!(pending.len(), 1);
		assert_eq!(pending[0].worker_id, "ns:task-1");
		assert_eq!(
			pending[0].origin_branch_id, origin,
			"completion must use the branch captured at spawn"
		);
		drop(store);
		let _ = std::fs::remove_dir_all(dir);
	}

	#[test]
	fn child_admission_is_durable_and_abandoned_on_reopen() {
		let (dir, path) = temp_db("admission");
		let root = Arc::new(
			DurableSession::create(&path, header("root", None)).expect("create root session"),
		);
		let generation = root.producer_generation;
		let factory = root.durable_child_factory();
		let worker_id = "ns:task-9";
		factory
			.admit_child(worker_id, &serde_json::json!({"task": "write the report"}))
			.expect("admit child");
		let task_id = format!("{worker_id}@{generation}");
		{
			let store = SqliteStore::open(&path).expect("reopen store");
			let row = store
				.task_admission(&task_id)
				.expect("read")
				.expect("present");
			assert_eq!(row.state, "admitted");
			assert_eq!(row.producer_generation, generation);
		}

		let child = factory.open_child(worker_id).expect("open child scope");
		// Supervisor calls this once ownership is taken; opening the scope
		// alone never advances the admission.
		factory.start_child(worker_id).expect("start child");
		{
			let store = SqliteStore::open(&path).expect("reopen store");
			let row = store
				.task_admission(&task_id)
				.expect("read")
				.expect("present");
			assert_eq!(row.state, "started");
		}
		drop(child);
		drop(factory);
		drop(root);

		let (root, _loaded) =
			DurableSession::open(&path, "root", header("root", None)).expect("reopen root");
		assert!(root.producer_generation > generation, "recovery must advance the epoch");
		let store = SqliteStore::open(&path).expect("reopen store");
		let row = store
			.task_admission(&task_id)
			.expect("read")
			.expect("present");
		assert_eq!(row.state, "abandoned");
		drop(store);
		drop(root);
		let _ = std::fs::remove_dir_all(dir);
	}

	#[test]
	fn open_fails_closed_on_invalid_durable_projection() {
		let (dir, path) = temp_db("corrupt-projection");
		{
			let mut store = SqliteStore::open(&path).expect("store");
			store
				.create_session(NewSession {
					id: "corrupt".to_string(),
					parent_session_id: None,
					payload: serde_json::json!({"durableProjection": {"kept": ["missing"]}}),
					initial_branch_id: "corrupt.main".to_string(),
					initial_branch_payload: Value::Null,
				})
				.expect("session");
			store
				.append_message(NewMessage {
					id: "m1".to_string(),
					session_id: "corrupt".to_string(),
					branch_id: "corrupt.main".to_string(),
					parent_message_id: None,
					payload: serde_json::json!({"type": "message", "id": "m1", "message": {"role": "user", "content": "hi"}}),
				})
				.expect("message");
		}

		let error = DurableSession::open(&path, "corrupt", header("corrupt", None)).expect_err(
			"invalid durable projection must fail closed, not fall back to the raw branch",
		);
		assert!(matches!(error, StoreError::Corrupt(_)), "unexpected error: {error}");

		let store = SqliteStore::open(&path).expect("store");
		let session = store.session("corrupt").expect("session").expect("exists");
		assert_eq!(
			session.payload["durableProjection"]["kept"],
			serde_json::json!(["missing"]),
			"failed open must not delete or rewrite the stored header"
		);
		let _ = std::fs::remove_dir_all(dir);
	}

	#[test]
	fn open_fails_closed_on_malformed_projection_shape() {
		let (dir, path) = temp_db("malformed-projection-shape");
		{
			let mut store = SqliteStore::open(&path).expect("store");
			store
				.create_session(NewSession {
					id: "malformed".to_string(),
					parent_session_id: None,
					payload: serde_json::json!({"durableProjection": {"kept": "nope", "synthetic": []}}),
					initial_branch_id: "malformed.main".to_string(),
					initial_branch_payload: Value::Null,
				})
				.expect("session");
			store
				.append_message(NewMessage {
					id: "m1".to_string(),
					session_id: "malformed".to_string(),
					branch_id: "malformed.main".to_string(),
					parent_message_id: None,
					payload: serde_json::json!({"type": "message", "id": "m1", "message": {"role": "user", "content": "hi"}}),
				})
				.expect("message");
		}

		let error = DurableSession::open(&path, "malformed", header("malformed", None))
			.expect_err("malformed durable projection must fail closed");
		assert!(matches!(error, StoreError::Corrupt(_)), "unexpected error: {error}");

		let store = SqliteStore::open(&path).expect("store");
		let session = store
			.session("malformed")
			.expect("session")
			.expect("exists");
		assert_eq!(
			session.payload["durableProjection"]["kept"],
			serde_json::json!("nope"),
			"failed open must not rewrite the stored header"
		);
		let _ = std::fs::remove_dir_all(dir);
	}

	#[tokio::test]
	async fn imported_legacy_child_second_load_sees_appended_turns() {
		let (dir, path) = temp_db("legacy-second");
		let root = Arc::new(
			DurableSession::create(&path, header("root", None)).expect("create root session"),
		);
		let factory = root.durable_child_factory();
		let child = factory
			.import_legacy_child("legacy-task-1", &[Message::user("old turn")])
			.expect("import legacy child");
		child
			.boundary()
			.persist_messages(&[Message::user("old turn"), Message::assistant("new answer")])
			.await
			.expect("append after import");
		let messages = factory
			.load_child_messages("legacy-task-1")
			.expect("reload durable child")
			.expect("durable child exists");
		assert_eq!(messages.len(), 2);
		assert_eq!(messages[0].content, "old turn");
		assert_eq!(messages[1].content, "new answer");
		assert!(
			messages.iter().all(|message| message.role != Role::System),
			"revive inserts the real contract prompt, not a stale System from the transcript"
		);
		let _ = std::fs::remove_dir_all(dir);
	}
	#[tokio::test]
	async fn child_revive_skips_metadata_rows() {
		let (dir, path) = temp_db("child-metadata-revive");
		let root =
			Arc::new(DurableSession::create(&path, header("root", None)).expect("create root"));
		let factory = root.durable_child_factory();
		let child = factory.open_child("mixed-child").expect("open child");
		child
			.boundary()
			.persist_messages(&[Message::user("history")])
			.await
			.expect("persist history");
		let mut store = SqliteStore::open(&path).expect("open store");
		let parent = store
			.branch_messages("mixed-child.main")
			.expect("load branch")
			.last()
			.expect("history row")
			.id
			.clone();
		store.append_message(NewMessage {
            id: "meta-1".to_string(),
            session_id: "mixed-child".to_string(),
            branch_id: "mixed-child.main".to_string(),
            parent_message_id: Some(parent.clone()),
            payload: serde_json::json!({ "type": "model_change", "id": "meta-1", "parentId": parent, "timestamp": "2026-01-01T00:00:00Z", "model": "fixture" }),
        }).expect("append metadata");
		drop(store);
		let revived = factory
			.load_child_messages("mixed-child")
			.expect("revive")
			.expect("exists");
		assert_eq!(revived.len(), 1);
		assert_eq!(revived[0].content, "history");
		let _ = std::fs::remove_dir_all(dir);
	}

	#[test]
	fn owned_replay_barrier_flushes_a_queued_write() {
		let (dir, path) = temp_db("owned-replay-barrier");
		let root = Arc::new(
			DurableSession::create(&path, header("root", None)).expect("create root session"),
		);
		let factory = root.durable_child_factory();
		let worker_id = "ns:barrier-child";
		let child = factory.open_child(worker_id).expect("open child");

		// Occupy the writer thread so the queued write cannot be applied yet.
		let (blocked_tx, blocked_rx) = std::sync::mpsc::channel();
		let (release_tx, release_rx) = std::sync::mpsc::channel();
		let writer = Arc::clone(&root.writer);
		let blocker = std::thread::spawn(move || {
			writer.call(move |_store| {
				blocked_tx.send(()).expect("signal writer blocked");
				release_rx.recv().expect("wait for release");
				Ok(())
			})
		});
		blocked_rx
			.recv_timeout(std::time::Duration::from_secs(2))
			.expect("writer thread is blocked");

		// Queue the child write behind the blocker; `send` returns only after the
		// job is in the channel, so a later barrier is strictly behind it.
		let entry = MessageEntry {
			kind: "message".to_string(),
			id: "msg-barrier-1".to_string(),
			parent_id: None,
			timestamp: output::iso8601(SystemTime::now()),
			message: SessionMessage::user(
				MessageContent::Text("barrier flush".to_string()),
				u64::try_from(unix_ms()).unwrap_or_default(),
			),
			extra: serde_json::Map::new(),
		};
		let branch_id = root_branch_id(worker_id);
		let session_id = worker_id.to_string();
		root.writer
			.send(Box::new(move |store| {
				store
					.append_message(NewMessage {
						id: entry.id.clone(),
						session_id,
						branch_id,
						parent_message_id: None,
						payload: serde_json::to_value(&entry).expect("encode message entry"),
					})
					.expect("queued child write");
			}))
			.expect("queue child write");

		let (started_tx, started_rx) = std::sync::mpsc::channel();
		let (result_tx, result_rx) = std::sync::mpsc::channel();
		let read_factory = Arc::clone(&factory);
		let read_child = child.clone();
		let reader = std::thread::spawn(move || {
			started_tx.send(()).expect("signal reader start");
			let replayed = read_factory.load_child_messages_owned(worker_id, &read_child);
			result_tx.send(replayed).expect("send replay");
		});
		started_rx
			.recv_timeout(std::time::Duration::from_secs(2))
			.expect("reader started");
		assert!(
			result_rx.recv_timeout(std::time::Duration::from_millis(200)).is_err(),
			"owned replay must wait for the queued write to be applied"
		);

		release_tx.send(()).expect("release writer");
		let replayed = result_rx
			.recv_timeout(std::time::Duration::from_secs(5))
			.expect("owned replay after the barrier")
			.expect("replay read")
			.expect("replay messages");
		assert_eq!(replayed.len(), 1);
		assert_eq!(replayed[0].content, "barrier flush");

		reader.join().expect("reader thread");
		let _ = blocker.join().expect("blocker thread");
		let _ = std::fs::remove_dir_all(dir);
	}

	#[tokio::test]
	async fn fresh_child_replay_fails_closed_on_corrupt_projection() {
		let (dir, path) = temp_db("child-corrupt-projection");
		let root = Arc::new(
			DurableSession::create(&path, header("root", None)).expect("create root session"),
		);
		let factory = root.durable_child_factory();
		let child = factory
			.open_child("corrupt-child")
			.expect("open child scope");
		child
			.boundary()
			.persist_messages(&[Message::user("durable history")])
			.await
			.expect("persist child history");
		// Keep projection references valid so reconciliation preserves projection;
		// corrupt synthetic payload must fail during fresh-child replay.
		let mut store = SqliteStore::open(&path).expect("open fixture store");
		let message_id = store
			.branch_messages("corrupt-child.main")
			.expect("load child branch")
			.first()
			.expect("child history row")
			.id
			.clone();
		let mut payload = store
			.session("corrupt-child")
			.expect("load child session")
			.expect("child session exists")
			.payload;
		payload["durableProjection"] = serde_json::json!({
			 "kept": [message_id],
			 "synthetic": [{"not": "a message"}],
			 "anchor": null,
		});
		store
			.update_session_payload("corrupt-child", payload)
			.expect("persist corrupt projection");
		drop(store);
		drop(child);

		let error = factory
			.open_child_with_replay("corrupt-child")
			.expect_err("fresh-child replay must fail on corrupt projection");
		let message = error.to_string();
		assert!(
			message.contains("synthetic") || message.contains("missing field role"),
			"replay error must identify invalid synthetic projection data: {message}"
		);
		let _ = std::fs::remove_dir_all(dir);
	}

	#[tokio::test]
	async fn corrupt_resume_seed_stays_readable_and_fails_every_write() {
		let (dir, path) = temp_db("corrupt-seed");
		let session = DurableSession::create(&path, header("corrupt", None)).expect("create session");
		let user = MessageEntry::new(
			"msg-u",
			None,
			"2026-11-02T00:00:01.000Z",
			SessionMessage::user(MessageContent::Text("prior turn".to_string()), 1000),
		);
		// Parses as a valid entry, but the tool name is absent.
		let call: SessionPart = serde_json::from_value(serde_json::json!({
			"type": "toolCall",
			"id": "call-1",
			"arguments": { "path": "note.txt" },
		}))
		.expect("toolCall without a name still parses");
		let assistant = MessageEntry::new(
			"msg-a",
			Some("msg-u".to_string()),
			"2026-11-02T00:00:02.000Z",
			SessionMessage::assistant(
				MessageContent::Parts(vec![call]),
				"openai-completions",
				"mock",
				"mock-model",
				None,
				"toolUse",
				2000,
			),
		);
		session
			.append_message_entries(&[user, assistant])
			.expect("store the malformed context");
		drop(session);

		// Opening is a read: the corrupt branch stays available while the seed
		// carries its projection error.
		let (reopened, _) = DurableSession::open(&path, "corrupt", header("corrupt", None))
			.expect("a corrupt branch must stay readable");
		let before = reopened.load().expect("read").branch_messages.len();
		assert_eq!(before, 2, "both stored rows must load");
		for attempt in 0..2 {
			let error = reopened
				.persist_messages(&[Message::user("retry prompt")])
				.await
				.expect_err("every resume write must fail closed");
			assert!(
				error.to_string().contains("msg-a"),
				"attempt {attempt} must name the unreplayable revision: {error}"
			);
			assert_eq!(
				reopened.load().expect("read").branch_messages.len(),
				before,
				"attempt {attempt} must not append or duplicate rows"
			);
		}
		let _ = std::fs::remove_dir_all(dir);
	}

	#[tokio::test]
	async fn cancelled_async_write_reports_unknown_outcome_and_is_never_retried() {
		let (dir, path) = temp_db("cancel-unknown-outcome");
		let root = Arc::new(
			DurableSession::create(&path, header("root", None)).expect("create root session"),
		);
		let branch_id = root.active_branch();

		// Occupy the writer thread so the queued write cannot run before the
		// caller drops its future.
		let (blocked_tx, blocked_rx) = std::sync::mpsc::channel();
		let (release_tx, release_rx) = std::sync::mpsc::channel();
		let writer = Arc::clone(&root.writer);
		let blocker = std::thread::spawn(move || {
			writer.call(move |_store: &mut SqliteStore| -> StoreResult<()> {
				blocked_tx.send(()).expect("signal writer blocked");
				release_rx.recv().expect("wait for release");
				Ok(())
			})
		});
		blocked_rx
			.recv_timeout(std::time::Duration::from_secs(2))
			.expect("writer thread is blocked");

		let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
		let job_runs = Arc::clone(&runs);
		let session_id = root.session_id.clone();
		let write_branch = branch_id.clone();
		let operation = move |store: &mut SqliteStore| {
			job_runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
			store.append_message(NewMessage {
				id: "msg-cancelled".to_string(),
				session_id,
				branch_id: write_branch,
				parent_message_id: None,
				payload: serde_json::json!({ "type": "message", "id": "msg-cancelled" }),
			})
		};
		let tracker = WriteTracker::default();
		let observed = tracker.clone();
		let caller = Arc::clone(&root.writer);
		let call = caller.call_async_tracked(tracker, operation);
		let timed_out = tokio::time::timeout(std::time::Duration::from_millis(50), call)
			.await;
		assert!(timed_out.is_err(), "a blocked write must be cancelled by the timeout");
		assert_eq!(
			observed.outcome(),
			Some(WriteOutcome::Unknown),
			"a cancelled in-flight write is an unknown outcome"
		);
		assert_eq!(
			runs.load(std::sync::atomic::Ordering::SeqCst),
			0,
			"the job must not have run before the writer was released"
		);

		release_tx.send(()).expect("release writer");
		blocker.join().expect("blocker thread");
		root.writer.barrier().expect("drain writer");
		assert_eq!(
			observed.outcome(),
			Some(WriteOutcome::Committed),
			"the cancelled job still runs once and reports its real outcome"
		);
		assert_eq!(
			runs.load(std::sync::atomic::Ordering::SeqCst),
			1,
			"the cancelled write runs exactly once; never retried"
		);

		let store = SqliteStore::open(&path).expect("verify store");
		let messages = store.branch_messages(&branch_id).expect("branch messages");
		assert_eq!(messages.len(), 1, "exactly one row, no duplicate retry");
		assert_eq!(messages[0].id, "msg-cancelled");

		// Boundary callers keep the unknown-outcome classification.
		let boundary = DurableError::from(StoreError::UnknownOutcome("cancelled".to_string()));
		assert!(boundary.is_unknown_outcome());

		let _ = std::fs::remove_dir_all(dir);
	}

	#[tokio::test]
	async fn writer_death_after_enqueue_reports_unknown_outcome_not_clean_failure() {
		let (dir, path) = temp_db("writer-panic-outcome");
		let root = Arc::new(
			DurableSession::create(&path, header("root", None)).expect("create root session"),
		);
		let tracker = WriteTracker::default();
		let observed = tracker.clone();
		let panic_job = |_store: &mut SqliteStore| -> StoreResult<()> {
			panic!("writer job panicked after dequeue")
		};
		let writer = Arc::clone(&root.writer);
		let result = writer.call_async_tracked(tracker, panic_job).await;
		let error = result.expect_err("a lost reply after enqueue must not look like success");
		assert!(error.is_unknown_outcome(), "unexpected error: {error}");
		assert_eq!(observed.outcome(), Some(WriteOutcome::Unknown));

		// Wait for the panicking writer thread to fully exit: only then is the
		// next send guaranteed to fail before enqueue instead of racing a
		// half-unwound writer.
		let join = lock(&writer.join).take().expect("writer join handle");
		assert!(join.join().is_err(), "the panicking job must unwind the writer");

		// A failure inside `send` never enqueued: it stays a clean failure.
		let noop = |_store: &mut SqliteStore| -> StoreResult<()> { Ok(()) };
		let result = writer.call_async(noop).await;
		let next = result.expect_err("the panicked writer thread is gone");
		assert!(
			!next.is_unknown_outcome(),
			"pre-enqueue failure must not be classified as an unknown outcome: {next}"
		);

		let _ = std::fs::remove_dir_all(dir);
	}

	#[tokio::test]
	async fn boundary_write_with_lost_reply_is_unknown_outcome() {
		let (dir, path) = temp_db("boundary-unknown-outcome");
		let mut session = DurableSession::create(&path, header("root", None)).expect("create");
		let lease = session.writer.root_lease();
		let (sender, receiver) = mpsc::channel::<Job>();
		let join = std::thread::spawn(move || {
			while let Ok(job) = receiver.recv() {
				// Dequeue without running: the reply sender is dropped, so the
				// awaiting boundary cannot know whether the write committed.
				drop(job);
			}
		});
		session.writer = Arc::new(DurableWriter {
			sender: Mutex::new(Some(sender)),
			join: Mutex::new(Some(join)),
			root_lease: lease,
			db_path: path.clone(),
		});

		let call = ToolCall {
			id: "call-unknown".to_string(),
			name: "effect".to_string(),
			arguments: serde_json::json!({}),
		};
		let error = session.begin_execution(&call).await.expect_err("lost reply");
		assert!(
			error.is_unknown_outcome(),
			"begin_execution must keep the unknown-outcome flag: {error}"
		);

		let error = session
			.persist_messages(&[Message::user("hello")])
			.await
			.expect_err("lost reply");
		assert!(
			error.is_unknown_outcome(),
			"persist_messages must keep the unknown-outcome flag: {error}"
		);

		drop(session);
		let _ = std::fs::remove_dir_all(dir);
	}
}

#[cfg(test)]
mod projection_tests {
	use std::path::PathBuf;

	use super::{MessageEntry, SessionEntry, resolve_session_lock_root, seed_entries};
	use serde_json::{Value, json};

	fn entry(value: Value) -> MessageEntry {
		serde_json::from_value(value).expect("session entry fixture")
	}

	fn path_entry(value: Value) -> SessionEntry {
		serde_json::from_value(value).expect("path entry fixture")
	}

	fn path_of(message: &MessageEntry) -> SessionEntry {
		path_entry(serde_json::to_value(message).expect("serialize message entry"))
	}

	fn guidance(custom_type: &str, id: &str) -> SessionEntry {
		path_entry(json!({
			"type": "custom_message",
			"id": id,
			"timestamp": "2026-01-01T00:00:00.000Z",
			"customType": custom_type,
			"content": "guidance text"
		}))
	}

	fn user(id: &str) -> MessageEntry {
		entry(json!({
			"type": "message",
			"id": id,
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": { "role": "user", "content": id, "timestamp": 1 }
		}))
	}

	#[test]
	fn seed_replays_sibling_tool_results_in_context_order() {
		let assistant = entry(json!({
			"type": "message",
			"id": "a1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "assistant",
				"content": [{ "type": "toolCall", "id": "c1", "name": "bash", "arguments": {} }],
				"stopReason": "toolUse",
				"timestamp": 1
			}
		}));
		let sibling = entry(json!({
			"type": "message",
			"id": "t1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "toolResult",
				"toolCallId": "c1",
				"toolName": "bash",
				"content": "ok",
				"isError": false,
				"timestamp": 1
			}
		}));
		let branch = vec![user("u1"), assistant];
		let all = vec![user("u1"), branch[1].clone(), sibling];
		let ids: Vec<String> = seed_entries(&branch, None, &all, &[])
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert_eq!(ids, vec!["u1", "a1", "t1"], "sibling result is replayed after its call");
	}

	#[test]
	fn seed_skips_an_orphaned_lead_matching_normalized_replay() {
		let assistant = entry(json!({
			"type": "message",
			"id": "a1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": { "role": "assistant", "content": "plain answer", "timestamp": 1 }
		}));
		let tool = entry(json!({
			"type": "message",
			"id": "t1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "toolResult",
				"toolCallId": "c1",
				"toolName": "bash",
				"content": "ok",
				"isError": false,
				"timestamp": 1
			}
		}));
		let branch = vec![assistant, tool, user("u1")];
		let ids: Vec<String> = seed_entries(&branch, None, &branch, &[])
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert_eq!(
			ids,
			vec!["u1"],
			"the resume seed matches the normalized replay lead"
		);
	}

	#[test]
	fn seed_keeps_the_retained_tail_under_a_compaction_projection() {
		let assistant = entry(json!({
			"type": "message",
			"id": "a1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": { "role": "assistant", "content": "answer after the cut", "timestamp": 1 }
		}));
		let tool = entry(json!({
			"type": "message",
			"id": "t1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "toolResult",
				"toolCallId": "c1",
				"toolName": "bash",
				"content": "ok",
				"isError": false,
				"timestamp": 1
			}
		}));
		let projection = super::StoredProjection {
			kept:            vec!["a1".to_string(), "t1".to_string()],
			synthetic:       vec![json!({
				"role": "user",
				"content": "[System notice: pruned]",
				"custom_type": "compaction-notice"
			})],
			anchor:          None,
			rewrites:        Default::default(),
			preserve_branch: false,
		};
		let branch = vec![assistant, tool];
		let ids: Vec<String> = seed_entries(&branch, Some(&projection), &branch, &[])
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert_eq!(
			ids,
			vec!["a1", "t1"],
			"a synthetic user notice anchors the retained tail; the seed keeps it"
		);
	}

	#[test]
	fn seed_keeps_a_lead_anchored_by_a_branch_summary() {
		let assistant = entry(json!({
			"type": "message",
			"id": "a1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": { "role": "assistant", "content": "answer after the cut", "timestamp": 1 }
		}));
		let tool = entry(json!({
			"type": "message",
			"id": "t1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "toolResult",
				"toolCallId": "c1",
				"toolName": "bash",
				"content": "ok",
				"isError": false,
				"timestamp": 1
			}
		}));
		let summary = path_entry(json!({
			"type": "branch_summary",
			"id": "s1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"summary": "earlier work condensed"
		}));
		let branch = vec![assistant, tool, user("u2")];
		let ids: Vec<String> = seed_entries(&branch, None, &branch, &[summary])
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert_eq!(
			ids,
			vec!["a1", "t1", "u2"],
			"a branch_summary replays as a user message and anchors the retained lead"
		);
	}

	#[test]
	fn seed_drops_a_lead_when_the_projection_prefix_does_not_anchor_it() {
		let assistant = entry(json!({
			"type": "message",
			"id": "a1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": { "role": "assistant", "content": "answer after the cut", "timestamp": 1 }
		}));
		let tool = entry(json!({
			"type": "message",
			"id": "t1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "toolResult",
				"toolCallId": "c1",
				"toolName": "bash",
				"content": "ok",
				"isError": false,
				"timestamp": 1
			}
		}));
		let branch = vec![assistant, tool];
		let system_only = super::StoredProjection {
			kept:            vec!["a1".to_string(), "t1".to_string()],
			synthetic:       vec![json!({ "role": "system", "content": "Compaction summary" })],
			anchor:          None,
			rewrites:        Default::default(),
			preserve_branch: false,
		};
		let ids: Vec<String> = seed_entries(&branch, Some(&system_only), &branch, &[])
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert!(ids.is_empty(), "a system-only prefix leaves the lead orphaned");

		let preserving = super::StoredProjection {
			kept:            Vec::new(),
			synthetic:       Vec::new(),
			anchor:          None,
			rewrites:        Default::default(),
			preserve_branch: true,
		};
		let ids: Vec<String> = seed_entries(&branch, Some(&preserving), &branch, &[])
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert!(
			ids.is_empty(),
			"preserve_branch alone does not anchor: the prefix is inspected, not guessed"
		);
	}

	#[test]
	fn seed_keeps_a_lead_anchored_by_replayed_developer_guidance() {
		let assistant = entry(json!({
			"type": "message",
			"id": "a1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": { "role": "assistant", "content": "answer after the cut", "timestamp": 1 }
		}));
		let tool = entry(json!({
			"type": "message",
			"id": "t1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "toolResult",
				"toolCallId": "c1",
				"toolName": "bash",
				"content": "ok",
				"isError": false,
				"timestamp": 1
			}
		}));
		let branch = vec![assistant, tool];

		let mut path = vec![guidance(crate::prewalk::PREWALK_CONTINUE_TYPE, "g1")];
		path.extend(branch.iter().map(path_of));
		let ids: Vec<String> = seed_entries(&branch, None, &branch, &path)
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert_eq!(
			ids,
			vec!["a1", "t1"],
			"a replayed developer guidance message keeps the assistant lead"
		);

		// The one-run plan nudge is skipped by `context_messages`, so it cannot
		// anchor a lead the live replay normalizes away.
		let mut plan_path = vec![guidance(crate::prewalk::PREWALK_PLAN_TYPE, "g2")];
		plan_path.extend(branch.iter().map(path_of));
		let ids: Vec<String> = seed_entries(&branch, None, &branch, &plan_path)
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert!(ids.is_empty(), "prewalk-plan is never replayed and does not anchor");
	}

	#[test]
	fn seed_ignores_empty_compaction_messages_when_anchoring() {
		let assistant = entry(json!({
			"type": "message",
			"id": "a1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": { "role": "assistant", "content": "answer after the cut", "timestamp": 1 }
		}));
		let tool = entry(json!({
			"type": "message",
			"id": "t1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "toolResult",
				"toolCallId": "c1",
				"toolName": "bash",
				"content": "ok",
				"isError": false,
				"timestamp": 1
			}
		}));
		let branch = vec![assistant, tool];
		let compaction = |content: &str| {
			path_entry(json!({
				"type": "custom_message",
				"id": "c1",
				"timestamp": "2026-01-01T00:00:00.000Z",
				"customType": "compaction",
				"content": content
			}))
		};

		let mut empty_path = vec![compaction("")];
		empty_path.extend(branch.iter().map(path_of));
		let ids: Vec<String> = seed_entries(&branch, None, &branch, &empty_path)
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert!(ids.is_empty(), "an empty compaction message is not replayed and does not anchor");

		// `context_messages` checks `!content.is_empty()` (no trim), so a
		// whitespace-only body is replayed and anchors.
		let mut blank_path = vec![compaction("   ")];
		blank_path.extend(branch.iter().map(path_of));
		let ids: Vec<String> = seed_entries(&branch, None, &branch, &blank_path)
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert_eq!(ids, vec!["a1", "t1"], "whitespace-only content is non-empty to the replay");

		let mut filled_path = vec![compaction("compacted summary")];
		filled_path.extend(branch.iter().map(path_of));
		let ids: Vec<String> = seed_entries(&branch, None, &branch, &filled_path)
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert_eq!(ids, vec!["a1", "t1"], "a non-empty compaction message anchors the lead");
	}

	#[test]
	fn seed_keeps_a_branch_summary_after_an_archive_only_row() {
		let aborted = entry(json!({
			"type": "message",
			"id": "x1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "assistant",
				"content": "partial answer",
				"stopReason": "aborted",
				"timestamp": 1
			}
		}));
		let assistant = entry(json!({
			"type": "message",
			"id": "a1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": { "role": "assistant", "content": "answer after the cut", "timestamp": 1 }
		}));
		let tool = entry(json!({
			"type": "message",
			"id": "t1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "toolResult",
				"toolCallId": "c1",
				"toolName": "bash",
				"content": "ok",
				"isError": false,
				"timestamp": 1
			}
		}));
		let branch = vec![aborted, assistant, tool];
		let summary = path_entry(json!({
			"type": "branch_summary",
			"id": "s1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"summary": "earlier work condensed"
		}));
		let mut path = vec![path_of(&branch[0]), summary];
		path.extend(branch[1..].iter().map(path_of));
		let ids: Vec<String> = seed_entries(&branch, None, &branch, &path)
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert_eq!(
			ids,
			vec!["a1", "t1"],
			"the archive-only row does not end the prefix, so the later branch summary anchors"
		);
	}

	#[test]
	fn seed_does_not_steal_sibling_results_with_duplicate_call_ids_across_turns() {
		let a1 = entry(json!({
			"type": "message",
			"id": "a1",
			"parentId": "u1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "assistant",
				"content": [{ "type": "toolCall", "id": "c1", "name": "bash", "arguments": {} }],
				"stopReason": "toolUse",
				"timestamp": 1
			}
		}));
		let t1 = entry(json!({
			"type": "message",
			"id": "t1",
			"parentId": "a1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "toolResult",
				"toolCallId": "c1",
				"toolName": "bash",
				"content": "ok 1",
				"isError": false,
				"timestamp": 1
			}
		}));
		let u2 = entry(json!({
			"type": "message",
			"id": "u2",
			"parentId": "t1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "user",
				"content": "next",
				"timestamp": 2
			}
		}));
		let a2 = entry(json!({
			"type": "message",
			"id": "a2",
			"parentId": "u2",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "assistant",
				"content": [{ "type": "toolCall", "id": "c1", "name": "bash", "arguments": {} }],
				"stopReason": "toolUse",
				"timestamp": 2
			}
		}));
		let t2 = entry(json!({
			"type": "message",
			"id": "t2",
			"parentId": "a2",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "toolResult",
				"toolCallId": "c1",
				"toolName": "bash",
				"content": "ok 2",
				"isError": false,
				"timestamp": 2
			}
		}));
		let branch = vec![user("u1"), a1, t1, u2, a2, t2];
		let ids: Vec<String> = seed_entries(&branch, None, &branch, &[])
			.expect("seed with duplicate tool call ids across turns")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert_eq!(
			ids,
			vec!["u1", "a1", "t1", "u2", "a2", "t2"],
			"duplicate tool call ids in distinct turns must each retain their own results"
		);
	}

	#[test]
	fn seed_drops_terminal_error_turns_but_keeps_archive_input() {
		let failed = entry(json!({
			"type": "message",
			"id": "a1",
			"timestamp": "2026-01-01T00:00:00.000Z",
			"message": {
				"role": "assistant",
				"content": "boom",
				"stopReason": "error",
				"timestamp": 1
			}
		}));
		let branch = vec![user("u1"), failed];
		let ids: Vec<String> = seed_entries(&branch, None, &branch, &[])
			.expect("seed")
			.into_iter()
			.filter_map(|(_, id)| id)
			.collect();
		assert_eq!(ids, vec!["u1"], "terminal error turns are archive-only");
	}

	#[test]
	fn default_session_lock_root_uses_aragent_not_legacy_omp() {
		let home = PathBuf::from("/home/tester");
		assert_eq!(
			resolve_session_lock_root(Some(home.clone())).expect("lock root"),
			home.join(".aragent/run/session-writer")
		);
		assert!(resolve_session_lock_root(None).is_err(), "no home fails closed");
	}
}
