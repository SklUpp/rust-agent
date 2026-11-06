//! Concrete durable session owner.
//!
//! One synchronous [`SqliteStore`] lives on a dedicated thread; every caller —
//! including the async agent loop — sends a job and awaits its result. SQLite
//! work therefore never runs on a Tokio worker, and every write either commits
//! or returns its error to the caller.
//!
//! [`DurableSession`] implements [`pi_agent::DurableBoundary`] for the live
//! loop and exposes the small synchronous surface [`crate::session::SessionStore`]
//! needs. It is the only live session authority: no JSONL journal is written
//! beside it.

use std::{
	collections::HashSet,
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex,
		mpsc::{self, Sender},
	},
	time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use rusqlite::{OpenFlags, OptionalExtension as _};
use pi_agent::{
	DurableBoundary, DurableError,
	state::{Message, Role, StopReason, ToolCall, ToolResult},
};
use serde_json::Value;

use crate::{
	output,
	session::{
		ContentPart as SessionPart, MessageContent, MessageEntry, SessionEntry, SessionHeader,
		SessionMessage, Usage, derive_turn_history,
	},
	session_store::{
		NewBranch, NewIntent, NewMessage, NewSession, SessionRecord, SqliteStore, StoreError,
		StoreResult, UnresolvedIntent,
	},
};

/// One job on the writer thread. The reply channel is already captured by the
/// closure, so sending or awaiting the reply can never reorder a write.
type Job = Box<dyn FnOnce(&mut SqliteStore) + Send>;

/// Handle to the dedicated SQLite writer thread.
pub struct DurableWriter {
	/// `mpsc::Sender` is not guaranteed `Sync` on every toolchain; the mutex
	/// makes the handle explicitly shareable by concurrent tool tasks.
	sender: Mutex<Sender<Job>>,
}

impl std::fmt::Debug for DurableWriter {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.debug_struct("DurableWriter").finish_non_exhaustive()
	}
}

impl DurableWriter {
	/// Open the database and start its writer thread. The thread keeps the
	/// connection until every handle is dropped; queued jobs still run.
	pub fn open(path: impl Into<PathBuf>) -> StoreResult<Self> {
		let mut store = SqliteStore::open(path)?;
		let (sender, receiver) = mpsc::channel::<Job>();
		std::thread::Builder::new()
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
		Ok(Self { sender: Mutex::new(sender) })
	}

	fn send(&self, job: Job) -> StoreResult<()> {
		lock(&self.sender).send(job).map_err(|_| {
			StoreError::Io(std::io::Error::new(
				std::io::ErrorKind::BrokenPipe,
				"session store writer stopped",
			))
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
			StoreError::Io(std::io::Error::new(
				std::io::ErrorKind::BrokenPipe,
				"session store writer stopped before replying",
			))
		})?
	}

	/// Async call for the agent loop. No Tokio worker blocks on SQLite.
	pub async fn call_async<T: Send + 'static>(
		&self,
		operation: impl FnOnce(&mut SqliteStore) -> StoreResult<T> + Send + 'static,
	) -> StoreResult<T> {
		let (reply, receiver) = tokio::sync::oneshot::channel();
		self.send(Box::new(move |store| {
			let _ = reply.send(operation(store));
		}))?;
		receiver.await.map_err(|_| {
			StoreError::Io(std::io::Error::new(
				std::io::ErrorKind::BrokenPipe,
				"session store writer stopped before replying",
			))
		})?
	}
}

/// Mutable cursor shared by the loop boundary and the synchronous manager.
#[derive(Debug, Clone)]
struct Cursor {
	/// Number of conversation messages covered by the last successful write.
	persisted: usize,
	/// Active branch id (store branch row).
	branch: String,
	/// Last message id on the active branch, used as the next parent.
	leaf: Option<String>,
}

/// One session's durable handle. Cloning is cheap: all clones share the writer,
/// branch cursor, and message cursor.
#[derive(Debug)]
pub struct DurableSession {
	writer: Arc<DurableWriter>,
	session_id: String,
	cursor: Arc<Mutex<Cursor>>,
	/// Provider tool-call ids whose result row was written together with the
	/// durable outcome. Synthetic/unexecuted tool messages are not in this set.
	written_tools: Arc<Mutex<HashSet<String>>>,
}

/// Session state loaded from the authoritative database.
#[derive(Debug)]
pub struct LoadedSession {
	pub header: SessionHeader,
	pub branch_id: String,
	pub entries: Vec<SessionEntry>,
	pub messages: Vec<MessageEntry>,
}

impl DurableSession {
	/// Open the writer and create a new session plus its root branch in one
	/// transaction.
	pub fn create(
		db_path: impl Into<PathBuf>,
		header: SessionHeader,
	) -> StoreResult<Self> {
		let writer = Arc::new(DurableWriter::open(db_path)?);
		let session_id = header.id.clone();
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
			let parent = parent_session_id.filter(|parent| {
				store.session(parent).ok().flatten().is_some()
			});
			store.create_session(NewSession { parent_session_id: parent, ..session })
		})?;
		Ok(Self {
			writer,
			session_id,
			cursor: Arc::new(Mutex::new(Cursor {
				persisted: 0,
				branch: branch_id,
				leaf: None,
			})),
			written_tools: Arc::new(Mutex::new(HashSet::new())),
		})
	}

	/// Open an existing session or a new one. `None` means the row was absent
	/// and the header was inserted.
	pub fn open(
		db_path: impl Into<PathBuf>,
		session_id: &str,
		header: SessionHeader,
	) -> StoreResult<(Self, Option<LoadedSession>)> {
		let path = db_path.into();
		let writer = Arc::new(DurableWriter::open(path)?);
		let id = session_id.to_string();
		let existing = {
			let id = id.clone();
			writer.call(move |store| store.session(&id))?
		};
		match existing {
			Some(_) => {
				let (branch_id, entries, messages, stored_header) = {
					let id = id.clone();
					writer.call(move |store| load_parts(store, &id))?
				};
				let mut header = header;
				if let Some(stored) = stored_header {
					header = stored;
				}
				let leaf = entries.last().map(|entry| entry.id.clone());
				Ok((
					Self {
						writer,
						session_id: id,
						cursor: Arc::new(Mutex::new(Cursor {
							persisted: messages.len(),
							branch: branch_id.clone(),
							leaf,
						})),
						written_tools: Arc::new(Mutex::new(tool_ids(&messages))),
					},
					Some(LoadedSession { header, branch_id, entries, messages }),
				))
			},
			None => {
				let session_id = id.clone();
				let branch_id = root_branch_id(&session_id);
				let payload = serde_json::to_value(&header)?;
				let parent = header.parent_session.clone();
				let create_branch = branch_id.clone();
				writer.call(move |store| {
					let parent = parent
						.filter(|parent| store.session(parent).ok().flatten().is_some());
					store.create_session(NewSession {
						id: session_id,
						parent_session_id: parent,
						payload,
						initial_branch_id: create_branch,
						initial_branch_payload: Value::Null,
					})
				})?;
				Ok((
					Self {
						writer,
						session_id: id,
						cursor: Arc::new(Mutex::new(Cursor {
							persisted: 0,
							branch: branch_id,
							leaf: None,
						})),
						written_tools: Arc::new(Mutex::new(HashSet::new())),
					},
					None,
				))
			},
		}
	}

	#[must_use]
	pub fn session_id(&self) -> &str {
		&self.session_id
	}

	#[must_use]
	pub fn active_branch(&self) -> String {
		lock(&self.cursor).branch.clone()
	}

	/// Load the active branch and its full entry set. Used on resume and after
	/// an external durable write (the loop's assistant/tool rows).
	pub fn load(&self) -> StoreResult<LoadedSession> {
		let session_id = self.session_id.clone();
		let (branch_id, entries, messages, header) = {
			let writer = Arc::clone(&self.writer);
			let session_id = session_id.clone();
			writer.call(move |store| load_parts(store, &session_id))?
		};
		let header = header.ok_or_else(|| {
			StoreError::NotFound(format!("session {session_id} has no stored header"))
		})?;
		let leaf = entries.last().map(|entry| entry.id.clone());
		{
			let mut cursor = lock(&self.cursor);
			cursor.branch = branch_id.clone();
			cursor.leaf = leaf;
			cursor.persisted = messages.len();
		}
		*lock(&self.written_tools) = tool_ids(&messages);
		Ok(LoadedSession { header, branch_id, entries, messages })
	}

	/// Append one raw session entry (message or metadata) to the authoritative
	/// branch. A `branch_summary` opens a new branch at its parent first.
	pub fn append_entry(&self, entry: SessionEntry) -> StoreResult<String> {
		let id = entry.id.clone();
		let cursor = Arc::clone(&self.cursor);
		let session_id = self.session_id.clone();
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
				let (parent_branch_id, parent_message_id) = match &parent {
					Some(point) => (Some(cursor.branch.clone()), Some(point.clone())),
					// An explicit root cut starts an empty branch, not a child of
					// the current branch with a missing point.
					None => (None, None),
				};
				store.create_branch(NewBranch {
					id: branch_id.clone(),
					session_id: session_id.clone(),
					parent_branch_id,
					parent_message_id,
					payload: Value::Null,
				})?;
				store.set_active_branch(&session_id, &branch_id)?;
				cursor.branch = branch_id;
				cursor.leaf = parent.clone();
			}
			store.append_message(NewMessage {
				id: entry.id.clone(),
				session_id: session_id.clone(),
				branch_id: cursor.branch.clone(),
				parent_message_id: parent,
				payload: serde_json::to_value(&entry)?,
			})?;
			cursor.leaf = Some(entry.id.clone());
			Ok(())
		})?;
		Ok(id)
	}

	/// Unresolved executions for startup surfacing. Presence is not proof the
	/// effect ran; callers must not replay automatically.
	pub fn unresolved_intents(&self) -> StoreResult<Vec<UnresolvedIntent>> {
		let session_id = self.session_id.clone();
		self.writer.call(move |store| store.unresolved_intents(&session_id))
	}

	/// Persist a whole `MessageEntry` batch atomically on the current branch.
	pub fn append_message_entries(&self, entries: &[MessageEntry]) -> StoreResult<()> {
		if entries.is_empty() {
			return Ok(());
		}
		let cursor = Arc::clone(&self.cursor);
		let session_id = self.session_id.clone();
		let entries = entries.to_vec();
		self.writer.call(move |store| {
			let mut cursor = lock(&cursor);
			let mut batch = Vec::with_capacity(entries.len());
			let mut parent = cursor.leaf.clone();
			for entry in entries {
				batch.push(NewMessage {
					id: entry.id.clone(),
					session_id: session_id.clone(),
					branch_id: cursor.branch.clone(),
					parent_message_id: parent.clone(),
					payload: serde_json::to_value(&entry)?,
				});
				parent = Some(entry.id.clone());
			}
			store.append_messages(&batch)?;
			cursor.leaf = parent;
			Ok(())
		})
	}

	fn to_message_entry(&self, message: &Message, leaf: Option<String>) -> Option<MessageEntry> {
		let role = match message.role {
			Role::User => "user",
			Role::Assistant => "assistant",
			Role::Tool => "toolResult",
			// The provider contract has no session entry for system/developer
			// guidance; it is runtime context, not a persisted turn.
			Role::System | Role::Developer => return None,
		};
		let now = SystemTime::now();
		let timestamp_ms = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
		let mut parts: Vec<SessionPart> = message
			.parts
			.iter()
			.filter_map(SessionPart::from_agent_part)
			.collect();
		if parts.is_empty() && !message.content.is_empty() {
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
					message.stop_reason.map(StopReason::as_str).unwrap_or(if message
						.tool_calls
						.is_empty()
					{
						"stop"
					} else {
						"toolUse"
					}),
					timestamp_ms,
				);
				entry.error_message = message.error_message.clone();
				entry.disabled_features = message.disabled_features.clone();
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
		Some(MessageEntry::new(
			format!("msg-{}", output::session_id()),
			leaf,
			output::iso8601(now),
			session_message,
		))
	}

	fn to_tool_entry(
		&self,
		call: &ToolCall,
		result: &ToolResult,
		leaf: Option<String>,
	) -> MessageEntry {
		let now = SystemTime::now();
		let timestamp_ms = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
		let mut message = SessionMessage::tool_result(
			call.id.clone(),
			call.name.clone(),
			MessageContent::Text(result.content.clone()),
			result.is_error,
			timestamp_ms,
		);
		if let Some(details) = &result.details {
			message.extra.insert("details".to_string(), details.clone());
		}
		MessageEntry::new(
			format!("msg-{}", output::session_id()),
			leaf,
			output::iso8601(now),
			message,
		)
	}
}

#[async_trait]
impl DurableBoundary for DurableSession {
	async fn persist_messages(&self, messages: &[Message]) -> Result<(), DurableError> {
		let cursor = Arc::clone(&self.cursor);
		// A shorter history means a compaction/rewrite view, not an empty
		// transcript. Never re-append rows that are already durable; just move
		// the cursor so the next append is unambiguous.
		let (start, leaf) = {
			let mut state = lock(&cursor);
			if messages.len() < state.persisted {
				state.persisted = messages.len();
				return Ok(());
			}
			(state.persisted, state.leaf.clone())
		};
		if start >= messages.len() {
			return Ok(());
		}
		let mut entries = Vec::new();
		let mut parent = leaf;
		let written_tools = lock(&self.written_tools).clone();
		for message in &messages[start..] {
			if message.role == Role::Tool
				&& message
					.tool_call_id
					.as_deref()
					.is_some_and(|id| written_tools.contains(id))
			{
				// The outcome write already stored this tool result, in order.
				continue;
			}
			let Some(entry) = self.to_message_entry(message, parent.clone()) else {
				continue;
			};
			parent = Some(entry.id.clone());
			entries.push(entry);
		}
		let count = messages.len();
		let session_id = self.session_id.clone();
		let branch = lock(&cursor).branch.clone();
		self
			.writer
			.call_async(move |store| {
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
				state.persisted = count;
				state.leaf = previous;
				Ok(())
			})
			.await
			.map_err(|error| DurableError::new(error.to_string()))
	}

	async fn begin_execution(&self, call: &ToolCall) -> Result<String, DurableError> {
		let session_id = self.session_id.clone();
		let branch_id = lock(&self.cursor).branch.clone();
		let payload = serde_json::json!({
			"arguments": call.arguments.clone(),
			"providerCallId": call.id.clone(),
		});
		self
			.writer
			.call_async(move |store| {
				store.record_intent(NewIntent {
					session_id,
					branch_id,
					provider_call_id: call.id.clone(),
					tool_name: call.name.clone(),
					payload,
				})
			})
			.await
			.map_err(|error| DurableError::new(error.to_string()))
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
			self.to_tool_entry(&call, &result, leaf)
		};
		let branch = lock(&cursor).branch.clone();
		self
			.writer
			.call_async(move |store| {
				store.record_outcome(&execution_id, outcome)?;
				let mut state = lock(&cursor);
				store.append_message(NewMessage {
					id: tool_entry.id.clone(),
					session_id,
					branch_id: branch,
					parent_message_id: state.leaf.clone(),
					payload: serde_json::to_value(&tool_entry)?,
				})?;
				state.leaf = Some(tool_entry.id);
				lock(&written_tools).insert(call.id.clone());
				Ok(())
			})
			.await
			.map_err(|error| DurableError::new(error.to_string()))
	}
}

fn load_parts(
	store: &mut SqliteStore,
	session_id: &str,
) -> StoreResult<(
	String,
	Vec<SessionEntry>,
	Vec<MessageEntry>,
	Option<SessionHeader>,
)> {
	let record: SessionRecord = store
		.session(session_id)?
		.ok_or_else(|| StoreError::NotFound(format!("session {session_id} not found")))?;
	let header = serde_json::from_value::<SessionHeader>(record.payload.clone()).ok();
	let branch_id = record
		.active_branch_id
		.ok_or_else(|| StoreError::Corrupt(format!("session {session_id} has no active branch")))?;
	let rows = store.branch_messages(&branch_id)?;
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
	derive_turn_history(&messages).map_err(StoreError::Corrupt)?;
	Ok((branch_id, entries, messages, header))
}

fn tool_ids(messages: &[MessageEntry]) -> HashSet<String> {
	messages
		.iter()
		.filter(|entry| entry.message.role == "toolResult")
		.filter_map(|entry| entry.message.tool_call_id.clone())
		.collect()
}

fn root_branch_id(session_id: &str) -> String {
	format!("{session_id}.main")
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
	mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the database already contains this session. Opens (and if needed
/// creates) the schema only when the file exists; a missing file is answered
/// without creating one.
pub fn session_exists(db_path: &Path, session_id: &str) -> StoreResult<bool> {
	if !db_path.exists() {
		return Ok(false);
	}
	let store = SqliteStore::open(db_path)?;
	Ok(store.session(session_id)?.is_some())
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
