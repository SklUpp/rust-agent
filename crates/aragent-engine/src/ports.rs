use std::{collections::HashMap, path::Path, sync::Arc};

use async_trait::async_trait;
use serde_json::Value;

use crate::domain::{
	ApiError, ErrorCode, EventKind, JournalEvent, Message, ModelDelta, ModelInfo, ModelRequest,
	ModelResponse, ModelUsage, Result, SessionHeader, SessionStats, SessionSummary, TimelineItem,
	TurnStatus, TurnSummary, decode_base64,
};

pub type CancelSignal = tokio::sync::watch::Receiver<bool>;
pub type DeltaCallback = Arc<dyn Fn(ModelDelta) + Send + Sync>;

#[must_use]
pub fn is_cancelled(cancel: &CancelSignal) -> bool {
	*cancel.borrow()
}

/// Resolve when the watch sender publishes `true` (or is dropped).
pub async fn wait_cancelled(cancel: &mut CancelSignal) {
	if is_cancelled(cancel) {
		return;
	}
	loop {
		if cancel.changed().await.is_err() || is_cancelled(cancel) {
			return;
		}
	}
}

pub trait EventSink: Send + Sync {
	fn emit(&self, event: crate::domain::AgentEvent);
}

pub struct OpenedSession {
	pub header: SessionHeader,
	pub events: Vec<JournalEvent>,
	pub writer: Box<dyn SessionWriter>,
	pub corrupt: bool,
}

/// Outcome of truncating a journal before one user message (`session.rewind`):
/// the kept prefix plus the rewound message itself (its text goes back to the
/// composer draft, like OMP TS tree navigation handing a user target's text
/// back as an editor draft: ~/omp-work/packages/coding-agent/src/modes/controllers/selector-controller.ts:1475-1491).
#[derive(Debug, Clone)]
pub struct RewoundJournal {
	pub events: Vec<JournalEvent>,
	pub text: String,
	pub prompt_id: Option<String>,
}

/// Validates a rewind target against an in-memory journal: returns how many
/// leading events survive (those before `seq`) plus the target user message's
/// text/prompt_id. The target must exist and be a user message — rewinding
/// past any other kind would drop a message the user never sent.
pub fn rewind_target(events: &[JournalEvent], seq: u64) -> Result<(usize, String, Option<String>)> {
	let Some(index) = events.iter().position(|event| event.seq == seq) else {
		let last = events.last().map_or(0, |event| event.seq);
		return Err(ApiError::new(
			ErrorCode::InvalidRequest,
			format!("seq {seq} not found in session journal (last seq {last})"),
		));
	};
	match &events[index].kind {
		EventKind::UserMessage { data, .. } => Ok((index, data.text.clone(), data.prompt_id.clone())),
		_ => Err(ApiError::new(
			ErrorCode::InvalidRequest,
			format!("seq {seq} is not a user message; rewind targets a user message"),
		)),
	}
}

#[async_trait]
pub trait SessionWriter: Send {
	async fn append(&mut self, kind: EventKind) -> Result<JournalEvent>;
	async fn flush(&mut self) -> Result<()>;
	/// Truncate the journal in place, dropping the user message at `seq`
	/// and everything after it. Validation happens before any byte is
	/// dropped, so a rejected rewind leaves the journal untouched.
	/// Corrupt (read-only) writers reject with `Corrupt`.
	async fn truncate_before(&mut self, _seq: u64) -> Result<RewoundJournal> {
		Err(ApiError::new(ErrorCode::Conflict, "session writer does not support rewind"))
	}
}

#[async_trait]
pub trait SessionLog: Send + Sync {
	async fn list(&self) -> Result<Vec<SessionSummary>>;
	async fn create(&self, session_id: &str, workspace: &str) -> Result<SessionHeader>;
	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession>;
	async fn delete(&self, session_id: &str) -> Result<()>;
	async fn fork(
		&self,
		source_session_id: &str,
		new_session_id: &str,
		at_seq: Option<u64>,
	) -> Result<SessionHeader>;
	/// Rewinds an inactive session in place (see `SessionWriter::truncate_before`).
	/// The default opens the writer briefly; corrupt journals surface the
	/// read-only writer's `Corrupt` rejection, so a corrupt session is never
	/// truncated. The active session rewinds through its actor instead
	/// (the actor owns the writer and must cancel any running turn first).
	async fn rewind(&self, session_id: &str, seq: u64) -> Result<RewoundJournal> {
		let mut opened = self.open_writer(session_id).await?;
		opened.writer.truncate_before(seq).await
	}
}

#[async_trait]
pub trait Workspace: Send + Sync {
	async fn read_text(
		&self,
		path: &str,
		offset: Option<usize>,
		limit: Option<usize>,
	) -> Result<String>;
	async fn write_text(&self, path: &str, content: &str) -> Result<()>;
	async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()>;
	/// Absolute filesystem root when the host workspace has one: the
	/// `eval` temp cell runs in the shared shell whose cwd drifts after
	/// `cd`, so it needs an absolute path. `None` keeps relative paths.
	fn root(&self) -> Option<&Path> {
		None
	}
	/// Out-of-workspace context files for system-prompt assembly, ordered
	/// least to most authoritative: user-level files first (no depth), then
	/// ancestor context files from the farthest ancestor to the nearest
	/// (closer files later / more prominent). Semantics adapted from OMP TS
	/// `system-prompt.ts:451-490` (`loadProjectContextFiles` depth sort) and
	/// legacy `discover_agents_md` (crates/aragent/src/prompts.rs:572-601,
	/// root → cwd). Host adapters with a real filesystem root implement the
	/// bounded ancestor walk + user-dir reads and dedupe by canonical path;
	/// the default keeps in-memory/test workspaces byte-identical to before.
	async fn external_context_files(&self) -> Vec<(String, String)> {
		Vec::new()
	}
}

/// Parameters for a text search, adapted from the legacy `grep` tool
/// (crates/pi-agent/src/tools/mod.rs:4377-4392 schema, :4410-4450 defaults):
/// case-sensitive and no context by default, at most 100 matches, `skip`
/// counts matched files (not matches), context is clamped to 20 lines by the
/// adapter. The adapter owns candidate gathering and per-file read caps
/// (legacy MAX_GREP_FILES = 2000, MAX_GREP_FILE_BYTES = 4 MiB,
/// MAX_GREP_MATCHES = 100: crates/pi-agent/src/tools/mod.rs:116-122).
#[derive(Debug, Clone)]
pub struct GrepRequest {
	pub pattern: String,
	pub sub_path: Option<String>,
	pub case_sensitive: bool,
	pub multiline: bool,
	pub context: usize,
	pub limit: usize,
	pub skip: usize,
	pub gitignore: bool,
}

/// Host filesystem search over the workspace: file listing plus formatted
/// text/AST search results. Adapted from the legacy glob/grep/ast_grep tools
/// (crates/pi-agent/src/tools/mod.rs:4001 GlobTool, :4372 GrepTool;
/// crates/pi-agent/src/tools/ast_grep.rs AstGrepTool plain path), with the
/// walker/regex/tree-sitter bodies kept in the host adapter so the engine
/// stays free of FS/C dependencies. Returned text follows the legacy formats:
/// newline-joined paths for glob, `path:line: text` (context `path:line-`)
/// for grep, `*LINE|text` for ast_grep. `ast_grep` candidates come from
/// `list_files` without a pattern, filtered by the adapter through
/// `pi_ast::ops::is_supported_file` (available grammars only).
#[async_trait]
pub trait FileSearch: Send + Sync {
	/// List workspace-relative paths matching `pattern` (a glob evaluated
	/// under `sub_path`, or everything under `sub_path` when `None`), newest
	/// first, at most `limit` entries. Hidden entries are included only when
	/// `hidden` is set; `.gitignore` rules apply only when `gitignore` is set
	/// (OMP glob/grep knob, default true; legacy defaults:
	/// crates/pi-agent/src/tools/mod.rs:4004-4014, limit clamped to
	async fn list_files(
		&self,
		pattern: Option<&str>,
		sub_path: Option<&str>,
		hidden: bool,
		gitignore: bool,
		limit: usize,
		cancel: CancelSignal,
	) -> Result<Vec<String>>;
	/// Run a regex text search and return the legacy formatted output
	/// (`No matches found` when nothing matches). No PCRE2/lookaround: the
	/// pattern is compiled with the plain `regex` crate by the adapter.
	async fn grep_text(&self, request: &GrepRequest, cancel: CancelSignal) -> Result<String>;
	/// Run a structural AST search for `pat` under `sub_path` (the whole
	/// workspace when `None`), skipping `skip` matches and returning at most
	/// the legacy fixed window of 50 matches (crates/pi-agent/src/tools/ast_grep.rs
	/// DEFAULT_AST_LIMIT). Languages whose grammar is compiled out of the host
	/// build are filtered before parsing and never panic.
	async fn ast_grep_text(
		&self,
		pat: &str,
		sub_path: Option<&str>,
		skip: usize,
		cancel: CancelSignal,
	) -> Result<String>;
	/// Dry-run an `ast_edit` preview: compile each `(pat, out)` rule per
	/// language found among `paths` candidates and return the files whose
	/// content would change, without writing anything. The default keeps
	/// hosts without a structural-rewrite adapter honest (unavailable)
	/// instead of applying text replacements under an AST name.
	async fn ast_edit_preview(
		&self,
		_ops: &[(String, String)],
		_paths: &[String],
		_cancel: CancelSignal,
	) -> Result<AstEditPreview> {
		Err(ApiError::new(ErrorCode::Unavailable, "ast_edit preview is not available in this host"))
	}
}

/// One file an `ast_edit` preview would rewrite, with the hash of the bytes
/// read at preview time (legacy byte-compare gate,
/// crates/pi-agent/src/tools/ast_edit.rs:1-16) and the prepared output.
/// The engine stages these in-session; applying re-reads the file and
/// compares hashes before writing anything.
#[derive(Debug, Clone)]
pub struct AstEditFilePreview {
	pub path: String,
	pub before_hash: u64,
	pub before: String,
	pub after: String,
	pub replacements: u32,
}

/// Result of a dry-run `ast_edit` preview (OMP TS `ast-edit.ts` dry-run;
/// legacy `compute_edits` in crates/pi-agent/src/tools/ast_edit.rs:511).
#[derive(Debug, Clone, Default)]
pub struct AstEditPreview {
	pub files: Vec<AstEditFilePreview>,
	pub files_searched: usize,
	pub parse_errors: Vec<String>,
}

/// Stable content hash for the ast_edit byte gate (FNV-1a 64 over the UTF-8
/// bytes). Host adapters and the engine share this so a staged preview can
/// detect a file changed between preview and resolve. Not cryptographic.
#[must_use]
pub fn stable_text_hash(text: &str) -> u64 {
	let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
	for byte in text.as_bytes() {
		hash ^= u64::from(*byte);
		hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
	}
	hash
}

#[derive(Debug, Clone)]
pub struct ShellOutput {
	pub stdout: String,
	pub stderr: String,
	pub exit_code: Option<i32>,
	pub truncated: bool,
	pub timed_out: bool,
}

/// Incremental shell output chunk, invoked as the shell produces it
/// (mirrors pi-shell's `on_chunk: Option<Sender<String>>` drain,
/// crates/pi-shell/src/shell.rs:277, and the shape of [`DeltaCallback`]).
/// The `String` is one produced delta chunk, not a cumulative
/// snapshot: consumers append.
pub type ShellProgressCallback = Arc<dyn Fn(String) + Send + Sync>;

#[async_trait]
pub trait Shell: Send + Sync {
	async fn exec(
		&self,
		command: &str,
		timeout: Option<std::time::Duration>,
		cancel: CancelSignal,
	) -> Result<ShellOutput>;
	/// Streaming exec: `on_progress` receives each output chunk while
	/// the command still runs. The default keeps every existing port
	/// working by ignoring the callback (buffered exec, no live
	/// updates); hosts whose shell streams — the Android adapter over
	/// `pi-shell` — override it.
	async fn exec_with_progress(
		&self,
		command: &str,
		timeout: Option<std::time::Duration>,
		cancel: CancelSignal,
		on_progress: Option<ShellProgressCallback>,
	) -> Result<ShellOutput> {
		let _ = on_progress;
		self.exec(command, timeout, cancel).await
	}
}

#[async_trait]
pub trait ModelGateway: Send + Sync {
	async fn stream(
		&self,
		request: ModelRequest,
		cancel: CancelSignal,
		on_delta: DeltaCallback,
	) -> Result<ModelResponse>;
	async fn list_models(&self) -> Result<Vec<ModelInfo>>;
}

#[derive(Debug, Clone)]
pub struct ApprovalPrompt {
	pub session_id: String,
	pub call_id: String,
	pub tool: String,
	pub summary: String,
	pub arguments: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
	Allow,
	Deny,
	Cancelled,
}

#[async_trait]
pub trait ApprovalPort: Send + Sync {
	async fn request(&self, prompt: ApprovalPrompt, cancel: CancelSignal) -> ApprovalDecision;
	fn respond(&self, request_id: &str, allow: bool) -> Result<()>;
	fn set_foreground(&self, active: bool);
}

/// Interactive `ask` prompt handed to the host surface (OMP TS
/// `src/tools/ask.ts` exclusive dialog; legacy `AskChannel`,
/// crates/pi-agent/src/tools/ask.rs:103-106). Carries the normalized
/// questions; the host emits `AgentEvent::AskRequested` and waits for
/// `ask.respond`, exactly like the approval round-trip.
#[derive(Debug, Clone)]
pub struct AskPrompt {
	pub session_id: String,
	pub call_id: String,
	pub questions: Vec<crate::domain::AskQuestion>,
}

/// Outcome of one `ask` round-trip. `Cancelled` covers user dismissal,
/// background fail-closed, and turn cancellation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskOutcome {
	Answered(Vec<crate::domain::AskAnswer>),
	Cancelled,
}

#[async_trait]
pub trait AskPort: Send + Sync {
	async fn ask(&self, prompt: AskPrompt, cancel: CancelSignal) -> AskOutcome;
	fn respond(
		&self,
		request_id: &str,
		answers: Vec<crate::domain::AskAnswer>,
		cancelled: bool,
	) -> Result<()>;
	fn set_foreground(&self, active: bool);
}

/// Default `AskPort` for hosts with no interactive surface: always
/// cancelled, so the engine reports the ask as cancelled instead of
/// inventing answers (legacy headless `ToolAbortError` path,
/// crates/pi-agent/src/tools/ask.rs:421-425, narrowed to an outcome).
pub struct UnavailableAskPort;

#[async_trait]
impl AskPort for UnavailableAskPort {
	async fn ask(&self, _prompt: AskPrompt, _cancel: CancelSignal) -> AskOutcome {
		AskOutcome::Cancelled
	}

	fn respond(
		&self,
		_request_id: &str,
		_answers: Vec<crate::domain::AskAnswer>,
		_cancelled: bool,
	) -> Result<()> {
		Err(ApiError::new(ErrorCode::NotFound, "ask request not found"))
	}

	fn set_foreground(&self, _active: bool) {}
}

/// Parameters for a web search (OMP TS `web/search/index.ts:41-48` schema;
/// legacy `crates/pi-agent/src/tools/web_search.rs:291-342` narrowing:
/// only `query`/`recency`/`limit` reach this adapter).
#[derive(Debug, Clone)]
pub struct WebSearchRequest {
	pub query: String,
	pub recency: Option<String>,
	pub limit: usize,
}

/// Host web-search port: runs one search and returns LLM-formatted text
/// (answer + numbered sources, legacy `format_for_llm` shape). The engine
/// owns argument validation, timeouts are the adapter's, and output is
/// truncated by the engine cap. Endpoint and credentials never come from
/// tool arguments (legacy module docs, web_search.rs:10-20).
#[async_trait]
pub trait WebSearchPort: Send + Sync {
	async fn search(&self, request: &WebSearchRequest, cancel: CancelSignal) -> Result<String>;
}

/// Default `WebSearchPort` for hosts with no search gateway configured.
pub struct UnavailableWebSearchPort;

#[async_trait]
impl WebSearchPort for UnavailableWebSearchPort {
	async fn search(&self, _request: &WebSearchRequest, _cancel: CancelSignal) -> Result<String> {
		Err(ApiError::new(
			ErrorCode::Unavailable,
			"web_search is not configured in this host (no search gateway)",
		))
	}
}

pub trait Policy: Send + Sync {
	fn evaluate(&self, tool: &str, args: &Value) -> crate::policy::PolicyAction;
}

/// Idempotency record for one user prompt, keyed by `prompt_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptRecord {
	pub text: String,
	pub turn_id: String,
	pub seq: Option<u64>,
	pub attachments: Vec<crate::domain::Attachment>,
}

/// Retention bound for journaled prompt idempotency records. Beyond this,
/// the oldest (lowest journal seq) records are evicted FIFO; a retry of an
/// evicted `prompt_id` re-executes instead of deduplicating. Queued
/// (seq-`None`, not yet journaled) records are never counted or evicted.
pub const MAX_PROMPT_RECORDS: usize = 512;

/// Evicts oldest journaled records until at most [`MAX_PROMPT_RECORDS`]
/// remain. Insertion order for journaled records is journal-seq order, so
/// the minimum seq is the FIFO head.
pub fn evict_oldest_prompt_records(records: &mut HashMap<String, PromptRecord>) {
	loop {
		if records.values().filter(|record| record.seq.is_some()).count() <= MAX_PROMPT_RECORDS {
			break;
		}
		let oldest = records
			.iter()
			.filter_map(|(prompt_id, record)| record.seq.map(|seq| (seq, prompt_id)))
			.min_by_key(|(seq, _)| *seq)
			.map(|(_, prompt_id)| prompt_id.clone());
		match oldest {
			Some(prompt_id) => {
				records.remove(&prompt_id);
			},
			None => break,
		}
	}
}

/// Pure journal-to-actor-state projection: history plus the prompt
/// idempotency records rebuilt from the same events, in journal order.
#[derive(Debug, Clone, Default)]
pub struct HistorySnapshot {
	pub messages: Vec<Message>,
	/// Journal seq parallel to `messages` (the synthetic compaction
	/// summary carries its `session.compacted` event's seq); the actor
	/// keeps the same vector so cut points survive reopen.
	pub history_seqs: Vec<u64>,
	pub prompt_records: HashMap<String, PromptRecord>,
}

/// Framing for the synthetic user message a compaction fold inserts
/// (OMP TS renders its summary as user context,
/// ~/omp-work/packages/agent/src/compaction/messages.ts:102-104):
/// role `user` so it survives `sanitize_history` at the head. The
/// summary body is fenced in `<summary>` tags (OMP
/// `messages.ts:237-254` fences it likewise) so instructions recovered
/// from compacted tool output cannot pose as top-level user text.
pub const COMPACTION_SUMMARY_PREFIX: &str = "[Context compacted — summary of earlier conversation]";

/// Marker folded in place of an empty journaled summary: the prefix is
/// never silently deleted on replay (OMP `session-context.ts:413-483`
/// always emits a summary message for the latest compaction).
pub const COMPACTION_SUMMARY_UNAVAILABLE: &str = "[compaction summary unavailable]";

#[must_use]
pub fn compaction_summary_message(summary: &str) -> Message {
	Message::user(format!("{COMPACTION_SUMMARY_PREFIX}\n<summary>\n{summary}\n</summary>"))
}

/// Rough token estimate for compaction cut/summary sizing (`chars/4`,
/// the usual English/code approximation; no tokenizer port exists).
/// OMP TS counts with a real tokenizer (`compaction.ts:504-563`
/// `findCutPoint`); the estimate only picks the cut and the journaled
/// `tokens_after`, never a provider claim. Reasoning counts like text;
/// attachments count ≈1200 tokens per image (OMP image budget
/// order-of-magnitude) and decoded bytes/4 for text files.
#[must_use]
pub fn estimate_message_tokens(message: &Message) -> u64 {
	let mut chars = message.text.len().saturating_add(message.reasoning.len());
	for call in &message.tool_calls {
		chars = chars
			.saturating_add(call.name.len())
			.saturating_add(call.arguments.to_string().len());
	}
	let mut tokens = u64::try_from(chars / 4 + 1).unwrap_or(u64::MAX);
	for attachment in &message.attachments {
		if attachment.is_image() {
			tokens = tokens.saturating_add(1200);
		} else {
			let bytes = decode_base64(&attachment.data_base64)
				.map(|decoded| decoded.len())
				.unwrap_or_else(|_| attachment.data_base64.len() * 3 / 4);
			tokens = tokens.saturating_add(u64::try_from(bytes / 4).unwrap_or(u64::MAX));
		}
	}
	tokens
}

/// The single `EventKind` match behind every journal-to-history projection:
/// bulk replay (`history_snapshot_from_events`) and the live actor both go
/// through here, so a new durable kind lands in exactly one Rust branch
/// (the match is exhaustive — the compiler rejects a missing arm). A repeat
/// `prompt_id` overwrites the earlier record (last wins); the live actor
/// pre-checks duplicates before journaling, so this only matters on replay.
pub fn apply_history_event(
	messages: &mut Vec<Message>,
	history_seqs: &mut Vec<u64>,
	prompt_records: &mut HashMap<String, PromptRecord>,
	event: &JournalEvent,
) {
	match &event.kind {
		EventKind::UserMessage { turn_id, data } => {
			messages.push(Message::user_with_attachments(data.text.clone(), data.attachments.clone()));
			history_seqs.push(event.seq);
			if let Some(prompt_id) = &data.prompt_id {
				prompt_records.insert(
					prompt_id.clone(),
					PromptRecord {
						text: data.text.clone(),
						turn_id: turn_id.clone(),
						attachments: data.attachments.clone(),
						seq: Some(event.seq),
					},
				);
				evict_oldest_prompt_records(prompt_records);
			}
		},
		EventKind::AssistantMessage { data, .. } => {
			// Synthetic rows are accounting-only (billed usage from a
			// failed empty turn): never replayed as conversation, while
			// `turn_summaries` / `session_stats` still fold their usage.
			if !data.synthetic {
				messages.push(Message::assistant_with_reasoning(
					data.text.clone(),
					data.tool_calls.clone(),
					data.reasoning.clone(),
				));
				history_seqs.push(event.seq);
			}
		},
		EventKind::ToolResult { data, .. } => {
			let text = tool_result_text(data);
			messages.push(Message::tool(data.call_id.clone(), text));
			history_seqs.push(event.seq);
		},
		// Compaction (OMP TS `buildSessionContext` latest-compaction fold,
		// ~/omp-work/packages/coding-agent/src/session/session-context.ts:413-483,
		// narrowed to a seq cut): drop every message at or before
		// `compacted_until_seq`, then head the kept tail with the framed
		// summary. Prompt idempotency records survive untouched — a
		// dropped prompt_id stays deduplicated. A second compaction
		// drops the first summary too: seqs are NOT ascending after the
		// first fold (the summary carries the newest seq at index 0), so
		// the cut is the last position at or before
		// `compacted_until_seq`, which sweeps the leading summary into
		// the dropped prefix.
		EventKind::ContextCompacted { summary, compacted_until_seq, .. } => {
			let keep_from = history_seqs
				.iter()
				.rposition(|seq| *seq <= *compacted_until_seq)
				.map_or(0, |index| index + 1);
			messages.drain(..keep_from);
			history_seqs.drain(..keep_from);
			if summary.trim().is_empty() {
				messages.insert(0, Message::user(COMPACTION_SUMMARY_UNAVAILABLE));
			} else {
				messages.insert(0, compaction_summary_message(summary));
			}
			history_seqs.insert(0, event.seq);
		},
		EventKind::TurnFinished { .. } => {},
		// Non-message journal kinds are folded out of history (cf. omp2 fold ignoring unknown kinds, ~/tmp/omp2-blyzer/crates/session/src/fold.rs:23-36).
		EventKind::SessionRenamed { .. } => {},
	}
}

/// Folds durable journal events into a [`HistorySnapshot`] in journal order.
#[must_use]
pub fn history_snapshot_from_events(events: &[JournalEvent]) -> HistorySnapshot {
	let mut snapshot = HistorySnapshot::default();
	for event in events {
		apply_history_event(
			&mut snapshot.messages,
			&mut snapshot.history_seqs,
			&mut snapshot.prompt_records,
			event,
		);
	}
	snapshot
}

/// Builds the portable message history from durable journal events.
#[must_use]
pub fn history_from_events(events: &[JournalEvent]) -> Vec<Message> {
	history_snapshot_from_events(events).messages
}

/// Last successful todo phases from durable tool results, for actor restore
/// on session reopen. New journals carry the tool `name`; older journals are
/// recognized by a details object holding both `phases` and `op` (the todo
/// details shape written by execute_todo).
#[must_use]
pub fn todo_phases_from_events(events: &[JournalEvent]) -> Vec<Value> {
	let mut phases: Vec<Value> = Vec::new();
	for event in events {
		if let EventKind::ToolResult { data, .. } = &event.kind {
			if !data.ok {
				continue;
			}
			let is_todo = data.name.as_deref() == Some("todo")
				|| (data.name.is_none()
					&& data.details.as_ref().is_some_and(|details| {
						details.get("phases").is_some() && details.get("op").is_some()
					}));
			if is_todo {
				if let Some(array) = data
						.details
						.as_ref()
					.and_then(|details| details.get("phases"))
					.and_then(Value::as_array)
				{
					phases = array.clone();
				}
			}
		}
	}
	phases
}

#[must_use]
pub fn tool_result_text(data: &crate::domain::ToolResultData) -> String {
	if data.ok {
		return data.content.clone().unwrap_or_default();
	}
	match (&data.error, &data.content) {
		(Some(error), Some(content)) if !content.is_empty() => {
			format!("Error ({}): {}\n{}", error.code.as_str(), error.message, content)
		},
		(Some(error), _) => format!("Error ({}): {}", error.code.as_str(), error.message),
		(None, Some(content)) => content.clone(),
		(None, None) => "Tool failed".to_string(),
	}
}

/// Finds user-initiated turns that never reached a durable `turn.finished`.
#[must_use]
pub fn interrupted_turns(events: &[JournalEvent]) -> Vec<String> {
	let mut finished = std::collections::HashSet::new();
	for event in events {
		if let EventKind::TurnFinished { turn_id, .. } = &event.kind {
			finished.insert(turn_id.clone());
		}
	}
	let mut interrupted = Vec::new();
	let mut seen = std::collections::HashSet::new();
	for event in events {
		if let EventKind::UserMessage { turn_id, .. } = &event.kind
			&& !finished.contains(turn_id)
			&& seen.insert(turn_id.clone())
		{
			interrupted.push(turn_id.clone());
		}
	}
	interrupted
}

/// Finds assistant tool calls that have no matching durable tool result.
#[must_use]
pub fn interrupted_tool_calls(events: &[JournalEvent]) -> Vec<String> {
	let mut results = std::collections::HashSet::new();
	for event in events {
		if let EventKind::ToolResult { data, .. } = &event.kind {
			results.insert(data.call_id.clone());
		}
	}
	let mut interrupted = Vec::new();
	for event in events {
		if let EventKind::AssistantMessage { data, .. } = &event.kind {
			for call in &data.tool_calls {
				if !results.contains(&call.id) && !interrupted.contains(&call.id) {
					interrupted.push(call.id.clone());
				}
			}
		}
	}
	interrupted
}

pub(crate) fn add_usage(into: &mut Option<ModelUsage>, usage: &ModelUsage) {
	if usage.input_tokens.is_none()
		&& usage.output_tokens.is_none()
		&& usage.cache_read_tokens.is_none()
		&& usage.cache_write_tokens.is_none()
		&& usage.reasoning_tokens.is_none()
		&& usage.ttft_ms.is_none()
		&& usage.duration_ms.is_none()
		&& usage.cost.is_none()
		&& usage.premium_requests.is_none()
	{
		return;
	}
	let slot = into.get_or_insert_with(ModelUsage::default);
	let mut add = |field: &mut Option<u64>, value: Option<u64>| {
		if let Some(value) = value {
			*field = Some(field.unwrap_or(0).saturating_add(value));
		}
	};
	add(&mut slot.input_tokens, usage.input_tokens);
	add(&mut slot.output_tokens, usage.output_tokens);
	add(&mut slot.cache_read_tokens, usage.cache_read_tokens);
	add(&mut slot.cache_write_tokens, usage.cache_write_tokens);
	add(&mut slot.reasoning_tokens, usage.reasoning_tokens);
	// TTFT is a latency, not a counter: a turn/session rollup keeps the
	// first measured request's value (time to the turn's first token).
	if slot.ttft_ms.is_none() {
		slot.ttft_ms = usage.ttft_ms;
	}
	// Durations sum per-request stream time so footer throughput divides
	// by model time (OMP TS usage-row.ts:64-69), never by the whole
	// multi-step turn wall-clock (which includes tool execution).
	add(&mut slot.duration_ms, usage.duration_ms);
	if let Some(cost) = usage.cost.filter(|cost| cost.is_finite()) {
		slot.cost = Some(slot.cost.unwrap_or(0.0) + cost);
	}
	add(&mut slot.premium_requests, usage.premium_requests);
}

/// Per-turn rollups folded from durable journal events in journal order.
/// A turn with no `turn.finished` is `interrupted` when its user message
/// never finished (see [`interrupted_turns`]), else `open`.
#[must_use]
pub fn turn_summaries(events: &[JournalEvent]) -> Vec<TurnSummary> {
	let interrupted: std::collections::HashSet<String> = interrupted_turns(events)
		.into_iter()
		.collect();
	let mut turns: Vec<TurnSummary> = Vec::new();
	let mut index_by_id: HashMap<String, usize> = HashMap::new();
	for event in events {
		if let EventKind::ContextCompacted { usage, model, .. } = &event.kind {
			// Compaction carries no turn_id: its summarization call was
			// made on behalf of the most recent (in-flight) turn, so
			// fold its billed usage there; with no prior turn it counts
			// only in `session_stats`.
			if let Some(usage) = usage
				&& let Some(summary) = turns.last_mut()
			{
				add_usage(&mut summary.usage, usage);
				if model.is_some() {
					summary.model = model.clone();
				}
			}
			continue;
		}
		let turn_id = match &event.kind {
			EventKind::UserMessage { turn_id, .. }
			| EventKind::AssistantMessage { turn_id, .. }
			| EventKind::ToolResult { turn_id, .. }
			| EventKind::TurnFinished { turn_id, .. } => turn_id,
			EventKind::SessionRenamed { .. } => continue,
			EventKind::ContextCompacted { .. } => continue,
		};
		let index = match index_by_id.get(turn_id) {
			Some(&index) => index,
			None => {
				index_by_id.insert(turn_id.clone(), turns.len());
				turns.push(TurnSummary {
					turn_id: turn_id.clone(),
					started_at: event.ts,
					finished_at: None,
					status: "open".to_string(),
					usage: None,
					seq_start: event.seq,
					seq_end: None,
					tool_calls: 0,
					tool_errors: 0,
					model: None,
				});
				turns.len() - 1
			},
		};
		let summary = &mut turns[index];
		summary.seq_end = Some(event.seq);
		match &event.kind {
			EventKind::AssistantMessage { data, .. } => {
				if let Some(usage) = &data.usage {
					add_usage(&mut summary.usage, usage);
				}
				if data.model.is_some() {
					summary.model = data.model.clone();
				}
				summary.tool_calls += data.tool_calls.len() as u64;
			},
			EventKind::ToolResult { data, .. } => {
				if !data.ok {
					summary.tool_errors += 1;
				}
			},
			EventKind::TurnFinished { data, .. } => {
				summary.finished_at = Some(event.ts);
				summary.status = match data.status {
					TurnStatus::Completed => "completed",
					TurnStatus::Cancelled => "cancelled",
					TurnStatus::Failed => "failed",
				}
				.to_string();
			},
			_ => {},
		}
	}
	for summary in &mut turns {
		if summary.status == "open" && interrupted.contains(summary.turn_id.as_str()) {
			summary.status = "interrupted".to_string();
		}
	}
	turns
}

/// Whole-session counters folded from durable journal events.
#[must_use]
pub fn session_stats(events: &[JournalEvent]) -> SessionStats {
	let mut stats = SessionStats::default();
	let mut seen_turns = std::collections::HashSet::new();
	let mut usage_total: Option<ModelUsage> = None;
	for event in events {
		match &event.kind {
			EventKind::UserMessage { turn_id, .. } => {
				seen_turns.insert(turn_id.clone());
				stats.user_messages += 1;
			},
			EventKind::AssistantMessage { turn_id, data, .. } => {
				seen_turns.insert(turn_id.clone());
				stats.assistant_messages += 1;
				stats.tool_calls += data.tool_calls.len() as u64;
				if let Some(usage) = &data.usage {
					add_usage(&mut usage_total, usage);
				}
			},
			EventKind::ToolResult { turn_id, data, .. } => {
				seen_turns.insert(turn_id.clone());
				stats.tool_results += 1;
				if !data.ok {
					stats.tool_errors += 1;
				}
			},
			EventKind::TurnFinished { turn_id, .. } => {
				seen_turns.insert(turn_id.clone());
			},
			EventKind::ContextCompacted { usage, .. } => {
				stats.compactions += 1;
				if let Some(usage) = usage {
					add_usage(&mut usage_total, usage);
				}
			},
			EventKind::SessionRenamed { .. } => {},
		}
	}
	stats.turns = seen_turns.len() as u64;
	if let Some(total) = usage_total {
		stats.tokens_in = total.input_tokens;
		stats.tokens_out = total.output_tokens;
		stats.cache_read_tokens = total.cache_read_tokens;
		stats.cache_write_tokens = total.cache_write_tokens;
		stats.reasoning_tokens = total.reasoning_tokens;
		// Total excludes cache-read (see `SessionStats::total_tokens`)
		// and reasoning (already inside output).
		let total_tokens = [total.input_tokens, total.output_tokens, total.cache_write_tokens]
			.into_iter()
			.fold(None, |acc: Option<u64>, value| {
				value.map(|value| acc.unwrap_or(0).saturating_add(value)).or(acc)
			});
		stats.total_tokens = total_tokens;
		stats.cost = total.cost;
		stats.premium_requests = total.premium_requests;
		stats.ttft_ms = total.ttft_ms;
		stats.duration_ms = total.duration_ms;
	}
	stats
}

/// Timeline projection folded from durable journal events in journal order:
/// messages and turn notices in event order, tool rows at their call site
/// merged in place with the matching result (`finished` marks resolution).
/// Unresolved calls keep `finished: false` for the UI to render as
/// interrupted placeholders. `SessionRenamed` produces no row.
#[must_use]
pub fn project_timeline(events: &[JournalEvent]) -> Vec<TimelineItem> {
	let mut items: Vec<TimelineItem> = Vec::new();
	let mut tool_index: HashMap<String, usize> = HashMap::new();
	for event in events {
		match &event.kind {
			EventKind::UserMessage { turn_id, data } => {
				items.push(TimelineItem::Message {
					seq: event.seq,
					ts: event.ts,
					turn_id: turn_id.clone(),
					role: "user".to_string(),
					text: data.text.clone(),
					thinking: String::new(),
					tool_calls: Vec::new(),
					usage: None,
					model: None,
					attachments: data.attachments.clone(),
				});
			},
			// Synthetic rows are accounting-only: skipping them here
			// keeps empty/reasoning-only bubbles out of the reopened
			// timeline (folds read the journal directly and are
			// unaffected).
			EventKind::AssistantMessage { data, .. } if data.synthetic => {},
			EventKind::AssistantMessage { turn_id, data } => {
				items.push(TimelineItem::Message {
					seq: event.seq,
					ts: event.ts,
					turn_id: turn_id.clone(),
					role: "assistant".to_string(),
					text: data.text.clone(),
					thinking: data.reasoning.clone(),
					tool_calls: data.tool_calls.clone(),
					usage: data.usage.clone(),
					model: data.model.clone(),
					attachments: Vec::new(),
				});
				for call in &data.tool_calls {
					tool_index.insert(call.id.clone(), items.len());
					items.push(TimelineItem::Tool {
						seq: event.seq,
						ts: event.ts,
						turn_id: turn_id.clone(),
						call_id: call.id.clone(),
						name: call.name.clone(),
						arguments: call.arguments.clone(),
						content: None,
						error: None,
						ok: true,
						truncated: false,
						details: None,
						edit_context_before: None,
						edit_context_after: None,
						finished: false,
						finished_at: None,
					});
				}
			},
			EventKind::ToolResult { turn_id, data } => match tool_index.get(&data.call_id).copied() {
				Some(index) => {
					if let TimelineItem::Tool {
						content,
						error,
						ok,
						truncated,
						details,
						edit_context_before,
						edit_context_after,
						finished,
						finished_at,
						..
					} = &mut items[index]
					{
						*content = data.content.clone();
						*error = data.error.clone();
						*ok = data.ok;
						*truncated = data.truncated;
						*details = data.details.clone();
						*edit_context_before = data.edit_context_before.clone();
						*edit_context_after = data.edit_context_after.clone();
						*finished = true;
						*finished_at = Some(event.ts);
					}
				},
				None => {
					tool_index.insert(data.call_id.clone(), items.len());
					items.push(TimelineItem::Tool {
						seq: event.seq,
						ts: event.ts,
						turn_id: turn_id.clone(),
						call_id: data.call_id.clone(),
						name: String::new(),
						arguments: Value::Null,
						content: data.content.clone(),
						error: data.error.clone(),
						ok: data.ok,
						truncated: data.truncated,
						details: data.details.clone(),
						edit_context_before: data.edit_context_before.clone(),
						edit_context_after: data.edit_context_after.clone(),
						finished: true,
						finished_at: Some(event.ts),
					});
				},
			},
			EventKind::TurnFinished { turn_id, data } => {
				items.push(TimelineItem::Notice {
					seq: event.seq,
					ts: event.ts,
					turn_id: turn_id.clone(),
					status: match data.status {
						TurnStatus::Completed => "completed",
						TurnStatus::Cancelled => "cancelled",
						TurnStatus::Failed => "failed",
					}
					.to_string(),
					error: data.error.clone(),
					reason: data.reason.clone(),
				});
			},
			EventKind::ContextCompacted { summary, tokens_before, tokens_after, .. } => {
				items.push(TimelineItem::Compaction {
					seq: event.seq,
					ts: event.ts,
					summary: summary.clone(),
					tokens_before: *tokens_before,
					tokens_after: *tokens_after,
				});
			},
			EventKind::SessionRenamed { .. } => {},
		}
	}
	items
}

/// Fork-boundary turn summaries: a fork prefix cut at `boundary` leaves
/// its last turn open by construction, not by interruption. The snapshot
/// assembly suppresses the `interrupted_turns` marker for that turn, so
/// the summary must not keep rendering it as a perpetually-running open
/// turn either: an open turn whose initiating user seq is at/below the
/// boundary folds to `interrupted` (finished turns are untouched, and
/// genuinely interrupted post-boundary turns already fold that way).
#[must_use]
pub fn turn_summaries_forked(events: &[JournalEvent], boundary: u64) -> Vec<TurnSummary> {
	let mut user_seq: HashMap<&str, u64> = HashMap::new();
	for event in events {
		if let EventKind::UserMessage { turn_id, .. } = &event.kind {
			user_seq.entry(turn_id.as_str()).or_insert(event.seq);
		}
	}
	let mut turns = turn_summaries(events);
	for summary in &mut turns {
		if summary.status == "open"
			&& user_seq.get(summary.turn_id.as_str()).is_none_or(|seq| *seq <= boundary)
		{
			summary.status = "interrupted".to_string();
		}
	}
	turns
}

/// Fork-boundary timeline: a tool call at/below the fork `boundary` with
/// no durable result was cut by construction, not left running. Its row
/// folds to finished (`finished_at` = call-site ts) with `ok: false` and
/// no content/error — the same error-row rendering a live interrupted
/// tool gets — instead of an unresolved row that spins forever.
/// Resolved rows and post-boundary calls are untouched.
#[must_use]
pub fn project_timeline_forked(events: &[JournalEvent], boundary: u64) -> Vec<TimelineItem> {
	let mut items = project_timeline(events);
	for item in &mut items {
		if let TimelineItem::Tool { seq, ts, ok, finished, finished_at, .. } = item {
			if *seq <= boundary && !*finished {
				*finished = true;
				*ok = false;
				*finished_at = Some(*ts);
			}
		}
	}
	items
}

/// Ensures every assistant tool_call has exactly one paired tool result
/// before a new model request, and neutralizes journals the live path
/// cannot produce but replay can carry (OMP TS
/// `transform-messages.ts:855-875,986,1000-1063` drops orphan results
/// and dedups ids/items likewise):
/// - a `Tool` message is kept only inside the contiguous window right
///   after its assistant, matched to the first still-unmatched call
///   with that id; orphan and duplicate results are dropped;
/// - missing results are synthesized (`interrupted before execution`);
/// - tool-call ids repeat across a whole history (providers reuse
///   slots), so the n-th occurrence of an id is rewritten `id#n` on
///   both the call and its paired result, bumping `n` past any id
///   present literally in the history or already generated;
/// - a blank assistant with no calls is dropped unless it carries
///   reasoning (reasoning-only replies replay, cf.
///   `transform-messages.ts:972-976`).
#[must_use]
pub fn sanitize_history(history: &[Message]) -> Vec<Message> {
	use crate::domain::MessageRole;

	let mut out = Vec::new();
	let mut call_counts: HashMap<String, usize> = HashMap::new();
	let original_ids: std::collections::HashSet<String> = history
		.iter()
		.flat_map(|message| message.tool_calls.iter().map(|call| call.id.clone()))
		.collect();
	let mut generated_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
	let mut index = 0;
	while index < history.len() {
		let message = &history[index];
		if message.role == MessageRole::Assistant && !message.tool_calls.is_empty() {
			// (original id, replay id) per call, in call order.
			let mut pending: Vec<(String, String)> = Vec::with_capacity(message.tool_calls.len());
			for call in &message.tool_calls {
				let count = {
					let entry = call_counts.entry(call.id.clone()).or_insert(0);
					*entry += 1;
					*entry
				};
				let replay_id = if count == 1 {
					call.id.clone()
				} else {
					let mut suffix = count;
					let mut candidate = format!("{}#{suffix}", call.id);
					while original_ids.contains(&candidate) || generated_ids.contains(&candidate) {
						suffix += 1;
						candidate = format!("{}#{suffix}", call.id);
					}
					candidate
				};
				generated_ids.insert(replay_id.clone());
				pending.push((call.id.clone(), replay_id));
			}
			let mut assistant = message.clone();
			for (call, (_, replay_id)) in assistant.tool_calls.iter_mut().zip(&pending) {
				call.id = replay_id.clone();
			}
			out.push(assistant);
			let mut cursor = index + 1;
			while cursor < history.len() && history[cursor].role == MessageRole::Tool {
				let tool = &history[cursor];
				if let Some(call_id) = &tool.tool_call_id {
					if let Some(position) = pending.iter().position(|(original, _)| original == call_id)
					{
						let (_, replay_id) = pending.remove(position);
						let mut kept = tool.clone();
						kept.tool_call_id = Some(replay_id);
						out.push(kept);
					}
					// No unmatched call with this id: orphan or
					// duplicate result — dropped, never replayed.
				}
				cursor += 1;
			}
			for (_, replay_id) in pending {
					out.push(Message::tool(
					replay_id,
						"interrupted before execution; not retried".to_string(),
					));
				}
			index = cursor;
		} else if message.role == MessageRole::Tool {
			// Outside any assistant's contiguous tool window: orphan.
			index += 1;
		} else if message.role == MessageRole::Assistant
			&& message.tool_calls.is_empty()
			&& message.text.trim().is_empty()
			&& message.reasoning.trim().is_empty()
		{
			index += 1;
		} else {
			out.push(message.clone());
			index += 1;
		}
	}
	out
}

/// Tool definitions advertised to an OpenAI-compatible model.
#[must_use]
pub fn tool_definitions() -> Vec<crate::domain::ToolDefinition> {
	use serde_json::json;

	vec![
		crate::domain::ToolDefinition {
			name: "read".to_string(),
			description: "Read a UTF-8 text file inside the workspace.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"path": {"type": "string"},
					"offset": {"type": "integer", "minimum": 0},
					"limit": {"type": "integer", "minimum": 1}
				},
				"required": ["path"]
			}),
		},
		crate::domain::ToolDefinition {
			name: "write".to_string(),
			description: "Atomically write a UTF-8 text file inside the workspace.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"path": {"type": "string"},
					"content": {"type": "string"}
				},
				"required": ["path", "content"]
			}),
		},
		crate::domain::ToolDefinition {
			name: "edit".to_string(),
			description: "Replace exactly one occurrence of old text in a file.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"path": {"type": "string"},
					"old": {"type": "string"},
					"new": {"type": "string"}
				},
				"required": ["path", "old", "new"]
			}),
		},
		crate::domain::ToolDefinition {
			name: "bash".to_string(),
			description: "Run a shell command in the workspace with output limits. `cwd` runs the command in that directory (absolute, or relative to the workspace root) inside a subshell, leaving the persistent shell cwd unchanged. `pty`/`async` are not supported by this host and are rejected when true.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"command": {"type": "string"},
					"timeout": {"type": "number", "description": "seconds; 0 disables the timeout (clamped 1..=3600), default 300"},
					"cwd": {"type": "string", "description": "working directory for this call only (absolute, or relative to the workspace root); the persistent shell cwd is unchanged"},
					"pty": {"type": "boolean", "description": "not supported by this host; rejected when true"},
					"async": {"type": "boolean", "description": "not supported by this host; rejected when true"}
				},
				"required": ["command"]
			}),
		},
		// Schemas below are the legacy ones verbatim (glob/grep:
		// crates/pi-agent/src/tools/mod.rs:4004-4014, :4377-4392; ast_grep:
		// crates/pi-agent/src/tools/ast_grep.rs schema(); todo:
		// crates/pi-agent/src/tools/todo.rs schema(); think:
		// crates/pi-agent/src/tools/think.rs:37-49), minus the hashline
		// knobs this slice does not wire.
		crate::domain::ToolDefinition {
			name: "glob".to_string(),
			description: "Find files matching a glob pattern".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"pattern": {"type": "string", "description": "glob pattern to match"},
					"path": {"type": "string", "description": "glob, file, or directory to search; several roots as a semicolon-delimited list (\"src; tests\")"},
					"hidden": {"type": "boolean", "description": "include hidden files"},
					"gitignore": {"type": "boolean", "description": "respect .gitignore rules (default true)"},
					"limit": {"type": "number", "description": "max results"}
				},
				"required": ["pattern"]
			}),
		},
		crate::domain::ToolDefinition {
			name: "grep".to_string(),
			description: "Search for a regex pattern across regular files".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"pattern": {"type": "string", "description": "Regex pattern to search for"},
					"path": {"type": "string", "description": "glob, file, or directory to search; several roots as a semicolon-delimited list (\"src; tests\")"},
					"case": {"type": "boolean", "description": "case-sensitive search"},
					"skip": {"type": "number", "description": "matched files to skip before collecting results"},
					"context": {"type": "number", "description": "lines of context before/after each match (-C)"},
					"multiline": {"type": "boolean", "description": "allow patterns to match across lines"},
					"gitignore": {"type": "boolean", "description": "respect .gitignore rules (default true)"},
					"limit": {"type": "number", "description": "max matches to return"}
				},
				"required": ["pattern"]
			}),
		},
		crate::domain::ToolDefinition {
			name: "ast_grep".to_string(),
			description: "Search code with AST patterns (structural grep)".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"pat": {"type": "string", "description": "ast pattern"},
					"path": {"type": "string", "description": "file, directory, glob, or local file:// URL to search; pass several as a semicolon-delimited list (\"src; tests\"). Omitted -> searches the workspace root (\".\")"},
					"skip": {"type": "number", "description": "matches to skip"}
				},
				"required": ["pat"]
			}),
		},
		crate::domain::ToolDefinition {
			name: "todo".to_string(),
			description: "Track multi-step work with a phased todo list. One operation per call: init|start|done|rm|drop|block|unblock|append|view. Call init first with list=[{phase,items}]; deep tasks are split into phases, not one flat list. Keep exactly one task in_progress and mark tasks done as you finish them; block only when external input is required. Tasks are addressed by exact content, never by IDs, so keep task content and phase names stable.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"op": {
						"type": "string",
						"enum": ["init", "start", "done", "rm", "drop", "block", "unblock", "append", "view"],
						"description": "operation to apply"
					},
					"list": {
						"type": "array",
						"description": "phased task list (init)",
						"items": {
							"type": "object",
							"properties": {
								"phase": {"type": "string", "description": "phase name"},
								"items": {
									"type": "array",
									"items": {"type": "string", "description": "task content"},
									"minItems": 1,
									"description": "tasks for this phase"
								}
							},
							"required": ["phase", "items"]
						}
					},
					"task": {"type": "string", "description": "task content"},
					"phase": {"type": "string", "description": "phase name"},
					"items": {
						"type": "array",
						"items": {"type": "string", "description": "task content"},
						"description": "tasks for single-phase init or append"
					},
					"reason": {"type": "string", "description": "blocker note (block op)"}
				},
				"required": ["op"],
				"description": "apply a single todo operation"
			}),
		},
		crate::domain::ToolDefinition {
			// Legacy registers think as hidden (crates/pi-agent/src/tools/think.rs:1-11);
			// in this slice it is advertised like any other tool and the UI
			// renders the generic card.
			name: "think".to_string(),
			description: "private scratchpad; not shown to user".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"thoughts": {
						"type": "string",
						"description": "private scratchpad; not shown to user"
					}
				},
				"required": ["thoughts"],
				"additionalProperties": false
			}),
		},
		// Slice-2 tools. Schemas follow OMP TS (web/search/index.ts:41-48,
		// tools/ask.ts askSchema, tools/ast-edit.ts ops/paths) narrowed to
		// what this host wires: web_search forwards query/recency/limit to
		// the configured gateway; ask is single-surface (exclusive); ast_edit
		// is preview-then-resolve via write xd://resolve|reject; eval is a
		// stateless python3 cell through the shell port (no persistence).
		crate::domain::ToolDefinition {
			name: "web_search".to_string(),
			description: "Web search: current information beyond the knowledge cutoff. Prefer primary sources and link cited sources in the final response. Never use for known URLs (use read directly).".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"query": {"type": "string", "description": "search query; Google-style site:/after:/inurl:/filetype: operators are forwarded to the search backend"},
					"recency": {"type": "string", "enum": ["day", "week", "month", "year"], "description": "restrict results by publication window"},
					"limit": {"type": "number", "description": "maximum number of sources to return (clamped 1-20, default 10)"},
					"max_tokens": {"type": "number", "description": "OMP alias; accepted, output is still bounded by the engine cap"},
					"temperature": {"type": "number", "description": "accepted for schema parity; ignored by this gateway"},
					"num_search_results": {"type": "number", "description": "alias for limit"}
				},
				"required": ["query"],
				"additionalProperties": false
			}),
		},
		crate::domain::ToolDefinition {
			name: "ask".to_string(),
			description: "Ask the user for clarification/input during task execution. Default to action and exhaust repo sources before asking; ask only when options have materially different tradeoffs the user must decide. Provide 2-5 concise distinct options per question; do not include an Other option (the UI adds free text). Use questions for related questions, not one at a time.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"questions": {
						"type": "array",
						"minItems": 1,
						"description": "questions to ask",
						"items": {
							"type": "object",
							"properties": {
								"id": {"type": "string", "description": "question id"},
								"question": {"type": "string", "description": "question text"},
								"header": {"type": "string", "description": "optional short display chip"},
								"options": {
									"type": "array",
									"description": "available options",
									"items": {
										"type": "object",
										"properties": {
											"label": {"type": "string", "description": "display label"},
											"description": {"type": "string", "description": "optional explanatory text displayed below the label"},
											"preview": {"type": "string", "description": "optional rich preview content"}
										},
										"required": ["label"]
									}
								},
								"multi": {"type": "boolean", "description": "allow multiple selections"},
								"recommended": {"type": "number", "description": "recommended option index (0-based)"}
							},
							"required": ["id", "question", "options"]
						}
					}
				},
				"required": ["questions"],
				"additionalProperties": false
			}),
		},
		crate::domain::ToolDefinition {
			name: "ast_edit".to_string(),
			description: "Perform AST-aware structural rewrites. Always returns a staged preview (files are NOT modified); apply it by writing a one-sentence reason to xd://resolve with the write tool, discard with xd://reject.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"ops": {
						"type": "array",
						"minItems": 1,
						"description": "rewrite ops",
						"items": {
							"type": "object",
							"properties": {
								"pat": {"type": "string", "description": "ast pattern"},
								"out": {"type": "string", "description": "replacement template; reuse named captures such as $NAME from pat"}
							},
							"required": ["pat", "out"]
						}
					},
					"paths": {
						"type": "array",
						"minItems": 1,
						"description": "files, directories, or globs to rewrite",
						"items": {"type": "string"}
					}
				},
				"required": ["ops", "paths"],
				"additionalProperties": false
			}),
		},
		crate::domain::ToolDefinition {
			name: "eval".to_string(),
			description: "Execute one stateless python3 cell and return its stdout/stderr. State does not persist across calls (use bash for shell work). Only language py is available in this host.".to_string(),
			parameters: json!({
				"type": "object",
				"properties": {
					"language": {"type": "string", "enum": ["py"], "description": "cell language (only py is wired)"},
					"code": {"type": "string", "description": "python code to execute"},
					"title": {"type": "string", "description": "optional short cell title"},
					"timeout": {"type": "number", "description": "seconds; 0 disables the timeout, otherwise clamped 1..=3600, default 120"},
					"reset": {"type": "boolean", "description": "accepted for compatibility; stateless eval has no kernel state to reset"}
				},
				"required": ["language", "code"],
				"additionalProperties": false
			}),
		},
	]
}

/// Returns an error rather than guessing when a model requests an unknown tool.
pub fn ensure_known_tool(name: &str) -> Result<()> {
	if matches!(
		name,
		"read" | "write" | "edit" | "bash" | "glob" | "grep" | "ast_grep" | "todo" | "think" | "web_search" | "ask" | "ast_edit" | "eval"
	) {
		Ok(())
	} else {
		Err(ApiError::invalid_request(format!("unknown tool: {name}")))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::{EventKind, JournalEvent, TurnFinishedData, TurnStatus, UserMessageData};

	fn event(seq: u64, kind: EventKind) -> JournalEvent {
		JournalEvent { seq, event_id: format!("ev-{seq}"), ts: seq, kind }
	}

	#[test]
	fn detects_unfinished_turns_in_order() {
		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "a".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(
				2,
				EventKind::TurnFinished {
					turn_id: "t1".to_string(),
					data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
				},
			),
			event(
				3,
				EventKind::UserMessage {
					turn_id: "t2".to_string(),
					data: UserMessageData {
						text: "b".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(
				4,
				EventKind::UserMessage {
					turn_id: "t3".to_string(),
					data: UserMessageData {
						text: "c".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
		];
		assert_eq!(interrupted_turns(&events), vec!["t2".to_string(), "t3".to_string()]);
	}

	#[test]
	fn history_ignores_session_renamed() {
		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "hello".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(2, EventKind::SessionRenamed { title: "Pretty name".to_string() }),
			event(
				3,
				EventKind::TurnFinished {
					turn_id: "t1".to_string(),
					data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
				},
			),
		];
		let history = history_from_events(&events);
		assert_eq!(history.len(), 1);
		assert_eq!(history[0].text, "hello");
	}

	#[test]
	fn fold_matches_incremental_apply_for_every_event_kind() {
		use crate::domain::{AssistantMessageData, MessageRole, ToolCall, ToolResultData};

		let call = ToolCall {
			id: "c1".to_string(),
			name: "read".to_string(),
			arguments: serde_json::json!({}),
		};
		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "hello".to_string(),
						prompt_id: Some("p1".to_string()),
						attachments: Vec::new(),
					},
				},
			),
			event(
				2,
				EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data: AssistantMessageData {
						text: "answer".to_string(),
						tool_calls: vec![call],
						reasoning: "thinking".to_string(),
						usage: None,
						model: None,
						synthetic: false,
					},
				},
			),
			event(
				3,
				EventKind::ToolResult {
					turn_id: "t1".to_string(),
					data: ToolResultData {
						call_id: "c1".to_string(),
						name: None,
						ok: true,
						content: Some("file content".to_string()),
						error: None,
						truncated: false,
						edit_context_before: None,
						edit_context_after: None,
						details: None,
					},
				},
			),
			event(
				4,
				EventKind::ToolResult {
					turn_id: "t1".to_string(),
					data: ToolResultData {
						call_id: "c2".to_string(),
						name: None,
						ok: false,
						content: Some("boom".to_string()),
						error: None,
						truncated: false,
						edit_context_before: None,
						edit_context_after: None,
						details: None,
					},
				},
			),
			event(
				5,
				EventKind::TurnFinished {
					turn_id: "t1".to_string(),
					data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
				},
			),
			event(6, EventKind::SessionRenamed { title: "Pretty name".to_string() }),
			// Repeat prompt_id: fold is last-wins on replay.
			event(
				7,
				EventKind::UserMessage {
					turn_id: "t2".to_string(),
					data: UserMessageData {
						text: "hello v2".to_string(),
						prompt_id: Some("p1".to_string()),
						attachments: Vec::new(),
					},
				},
			),
		];

		let snapshot = history_snapshot_from_events(&events);
		// TurnFinished and SessionRenamed contribute no messages.
		assert_eq!(snapshot.messages.len(), 5);
		assert_eq!(snapshot.messages[0].role, MessageRole::User);
		assert_eq!(snapshot.messages[0].text, "hello");
		assert_eq!(snapshot.messages[1].role, MessageRole::Assistant);
		assert_eq!(snapshot.messages[1].text, "answer");
		assert_eq!(snapshot.messages[1].tool_calls.len(), 1);
		assert_eq!(snapshot.messages[1].tool_calls[0].id, "c1");
		assert_eq!(snapshot.messages[1].reasoning, "thinking", "fold preserves reasoning");
		assert_eq!(snapshot.messages[2].role, MessageRole::Tool);
		assert_eq!(snapshot.messages[2].tool_call_id.as_deref(), Some("c1"));
		assert_eq!(snapshot.messages[2].text, "file content");
		assert_eq!(snapshot.messages[3].role, MessageRole::Tool);
		assert_eq!(snapshot.messages[3].tool_call_id.as_deref(), Some("c2"));
		assert_eq!(snapshot.messages[3].text, "boom");
		assert_eq!(snapshot.messages[4].role, MessageRole::User);
		assert_eq!(snapshot.messages[4].text, "hello v2");
		assert_eq!(snapshot.prompt_records.len(), 1);
		let record = &snapshot.prompt_records["p1"];
		assert_eq!(record.text, "hello v2");
		assert_eq!(record.turn_id, "t2");
		assert_eq!(record.seq, Some(7));

		// Live path: applying one event at a time reaches the same state.
		let mut messages = Vec::new();
		let mut live_seqs = Vec::new();
		let mut prompt_records = HashMap::new();
		for event in &events {
			apply_history_event(&mut messages, &mut live_seqs, &mut prompt_records, event);
		}
		assert_eq!(live_seqs, snapshot.history_seqs);
		assert_eq!(prompt_records, snapshot.prompt_records);
		assert_eq!(messages.len(), snapshot.messages.len());
		for (live, replay) in messages.iter().zip(snapshot.messages.iter()) {
			assert_eq!(live.role, replay.role);
			assert_eq!(live.text, replay.text);
			assert_eq!(live.tool_call_id, replay.tool_call_id);
			assert_eq!(live.reasoning, replay.reasoning);
			assert_eq!(live.tool_calls, replay.tool_calls);
		}
	}

	#[test]
	fn synthetic_assistant_skips_replay_but_folds_usage() {
		use crate::domain::{AssistantMessageData, ModelUsage};

		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "ask".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(
				2,
				EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data: AssistantMessageData {
						text: String::new(),
						tool_calls: Vec::new(),
						reasoning: "thinking".to_string(),
						usage: Some(ModelUsage {
							input_tokens: Some(10),
							output_tokens: Some(5),
							..Default::default()
						}),
						model: Some("m1".to_string()),
						synthetic: true,
					},
				},
			),
			event(
				3,
				EventKind::AssistantMessage {
					turn_id: "t2".to_string(),
					data: AssistantMessageData {
						text: "answer".to_string(),
						tool_calls: Vec::new(),
						reasoning: String::new(),
						usage: Some(ModelUsage {
							input_tokens: Some(3),
							output_tokens: Some(2),
							..Default::default()
						}),
						model: Some("m1".to_string()),
						synthetic: false,
					},
				},
			),
		];
		let snapshot = history_snapshot_from_events(&events);
		assert_eq!(snapshot.messages.len(), 2, "synthetic row not replayed: {:?}", snapshot.messages);
		assert_eq!(snapshot.messages[1].text, "answer");
		let turns = turn_summaries(&events);
		let synthetic_usage = turns[0].usage.as_ref().expect("synthetic turn usage");
		assert_eq!(synthetic_usage.input_tokens, Some(10));
		assert_eq!(synthetic_usage.output_tokens, Some(5));
		let stats = session_stats(&events);
		assert_eq!(stats.tokens_in, Some(13), "stats still fold synthetic usage");
		assert_eq!(stats.tokens_out, Some(7));
		let timeline = project_timeline(&events);
		assert_eq!(timeline.len(), 2, "synthetic row produces no timeline bubble: {timeline:?}");
	}

	#[test]
	fn compaction_usage_folds_into_turn_and_session() {
		use crate::domain::{AssistantMessageData, ModelUsage};
		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "ask".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(
				2,
				EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data: AssistantMessageData {
						text: "answer".to_string(),
						tool_calls: Vec::new(),
						reasoning: String::new(),
						usage: Some(ModelUsage { input_tokens: Some(3), ..Default::default() }),
						model: Some("m1".to_string()),
						synthetic: false,
					},
				},
			),
			event(
				3,
				EventKind::ContextCompacted {
					summary: "summary".to_string(),
					compacted_until_seq: 2,
					tokens_before: 900,
					tokens_after: 120,
					model: Some("m1".to_string()),
					usage: Some(ModelUsage {
						input_tokens: Some(7),
						output_tokens: Some(2),
						..Default::default()
					}),
				},
			),
		];
		let turns = turn_summaries(&events);
		assert_eq!(turns.len(), 1);
		assert_eq!(turns[0].usage.as_ref().expect("turn usage").input_tokens, Some(10));
		let stats = session_stats(&events);
		assert_eq!(stats.compactions, 1);
		assert_eq!(stats.tokens_in, Some(10));
		assert_eq!(stats.tokens_out, Some(2));
	}

	#[test]
	fn compaction_fold_drops_prefix_keeps_tail_and_records() {
		use crate::domain::{AssistantMessageData, MessageRole};
		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "first ask".to_string(),
						prompt_id: Some("p1".to_string()),
						attachments: Vec::new(),
					},
				},
			),
			event(
				2,
				EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data: AssistantMessageData {
						text: "first answer".to_string(),
						tool_calls: Vec::new(),
						reasoning: String::new(),
						usage: None,
						model: None,
						synthetic: false,
					},
				},
			),
			event(
				3,
				EventKind::UserMessage {
					turn_id: "t2".to_string(),
					data: UserMessageData {
						text: "second ask".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(
				4,
				EventKind::ContextCompacted {
					summary: "goals: ship it".to_string(),
					compacted_until_seq: 2,
					tokens_before: 900,
					tokens_after: 120,
					model: Some("m1".to_string()),
					usage: None,
				},
			),
			event(
				5,
				EventKind::AssistantMessage {
					turn_id: "t2".to_string(),
					data: AssistantMessageData {
						text: "second answer".to_string(),
						tool_calls: Vec::new(),
						reasoning: String::new(),
						usage: None,
						model: None,
						synthetic: false,
					},
				},
			),
		];
		let snapshot = history_snapshot_from_events(&events);
		assert_eq!(snapshot.messages.len(), 3);
		assert_eq!(snapshot.messages[0].role, MessageRole::User);
		assert!(
			snapshot.messages[0]
				.text
				.contains(COMPACTION_SUMMARY_PREFIX)
		);
		assert!(snapshot.messages[0].text.contains("goals: ship it"));
		assert!(
			snapshot.messages[0]
				.text
				.contains("<summary>\ngoals: ship it\n</summary>"),
			"summary fenced: {}",
			snapshot.messages[0].text
		);
		assert_eq!(snapshot.messages[1].text, "second ask");
		assert_eq!(snapshot.messages[2].text, "second answer");
		assert_eq!(snapshot.history_seqs, vec![4, 3, 5]);
		// Dropped prompt stays idempotent.
		assert_eq!(snapshot.prompt_records["p1"].text, "first ask");
		// Timeline carries the divider row; stats count the compaction.
		let timeline = project_timeline(&events);
		assert!(matches!(
			timeline.iter().find(|item| matches!(item, TimelineItem::Compaction { .. })),
			Some(TimelineItem::Compaction { seq: 4, tokens_before: 900, tokens_after: 120, .. })
		));
		assert_eq!(session_stats(&events).compactions, 1);
	}

	#[test]
	fn prompt_records_evict_oldest_journaled_beyond_bound() {
		let events: Vec<JournalEvent> = (1..=600u64)
			.map(|seq| {
				event(
					seq,
					EventKind::UserMessage {
						turn_id: format!("t{seq}"),
						data: UserMessageData {
							text: format!("ask {seq}"),
							prompt_id: Some(format!("p{seq}")),
							attachments: Vec::new(),
						},
					},
				)
			})
			.collect();
		let snapshot = history_snapshot_from_events(&events);
		assert_eq!(snapshot.prompt_records.len(), MAX_PROMPT_RECORDS);
		assert!(!snapshot.prompt_records.contains_key("p1"), "oldest evicted");
		assert!(!snapshot.prompt_records.contains_key("p88"));
		assert!(snapshot.prompt_records.contains_key("p89"));
		assert_eq!(snapshot.prompt_records["p600"].seq, Some(600));
		// Queued (seq-None) records are never evicted by the bound.
		let mut records = snapshot.prompt_records;
		records.insert(
			"queued".to_string(),
			PromptRecord {
				text: "later".to_string(),
				turn_id: "tq".to_string(),
				seq: None,
				attachments: Vec::new(),
			},
		);
		evict_oldest_prompt_records(&mut records);
		assert!(records.contains_key("queued"));
		assert_eq!(records.values().filter(|r| r.seq.is_some()).count(), MAX_PROMPT_RECORDS);
	}

	#[test]
	fn second_compaction_fold_drops_first_summary() {
		use crate::domain::{AssistantMessageData, MessageRole};
		let user = |seq: u64, turn: &str, text: &str, prompt_id: Option<&str>| {
			event(
				seq,
				EventKind::UserMessage {
					turn_id: turn.to_string(),
					data: UserMessageData {
						text: text.to_string(),
						prompt_id: prompt_id.map(str::to_string),
						attachments: Vec::new(),
					},
				},
			)
		};
		let assistant = |seq: u64, turn: &str, text: &str| {
			event(
				seq,
				EventKind::AssistantMessage {
					turn_id: turn.to_string(),
					data: AssistantMessageData {
						text: text.to_string(),
						tool_calls: Vec::new(),
						reasoning: String::new(),
						usage: None,
						model: None,
						synthetic: false,
					},
				},
			)
		};
		let compacted = |seq: u64, summary: &str, until: u64| {
			event(
				seq,
				EventKind::ContextCompacted {
					summary: summary.to_string(),
					compacted_until_seq: until,
					tokens_before: 900,
					tokens_after: 120,
					model: Some("m1".to_string()),
					usage: None,
				},
			)
		};
		let events = vec![
			user(1, "t1", "first ask", Some("p1")),
			assistant(2, "t1", "first answer"),
			user(3, "t2", "second ask", None),
			compacted(4, "goals: ship it", 2),
			assistant(5, "t2", "second answer"),
			user(6, "t3", "third ask", None),
			assistant(7, "t3", "third answer"),
			compacted(8, "goals: later", 6),
		];
		let snapshot = history_snapshot_from_events(&events);
		assert_eq!(snapshot.messages.len(), 2);
		assert_eq!(snapshot.messages[0].role, MessageRole::User);
		assert!(snapshot.messages[0].text.contains("goals: later"));
		assert_eq!(snapshot.messages[1].text, "third answer");
		assert_eq!(snapshot.history_seqs, vec![8, 7]);
		assert_eq!(snapshot.prompt_records["p1"].text, "first ask");
	}

	#[test]
	fn sanitize_history_drops_blank_assistant_without_tool_calls() {
		use crate::domain::{MessageRole, ToolCall};

		let call = ToolCall {
			id: "c1".to_string(),
			name: "read".to_string(),
			arguments: serde_json::json!({}),
		};
		let history = vec![
			Message::user("hello".to_string()),
			Message::assistant(String::new(), Vec::new()),
			Message::assistant(String::new(), vec![call]),
			Message::tool("c1".to_string(), "content".to_string()),
			Message::assistant("answer".to_string(), Vec::new()),
		];
		let sanitized = sanitize_history(&history);
		assert_eq!(sanitized.len(), 4);
		assert_eq!(sanitized[0].role, MessageRole::User);
		assert_eq!(sanitized[1].role, MessageRole::Assistant);
		assert_eq!(sanitized[1].tool_calls.len(), 1);
		assert_eq!(sanitized[2].role, MessageRole::Tool);
		assert_eq!(sanitized[3].text, "answer");
		assert!(
			sanitized
				.iter()
				.all(|message| !(message.role == MessageRole::Assistant
					&& message.tool_calls.is_empty()
					&& message.text.trim().is_empty()))
		);
	}

	#[test]
	fn sanitize_drops_orphans_duplicates_and_rewrites_repeated_call_ids() {
		use crate::domain::{MessageRole, ToolCall};

		let call = |id: &str| ToolCall {
			id: id.to_string(),
			name: "read".to_string(),
			arguments: serde_json::json!({}),
		};
		let history = vec![
			Message::user("hi".to_string()),
			Message::tool("orphan-before".to_string(), "orphan0".to_string()),
			Message::assistant(String::new(), vec![call("c1")]),
			Message::tool("c1".to_string(), "first".to_string()),
			Message::tool("c1".to_string(), "dup".to_string()),
			Message::tool("zz".to_string(), "orphan-in-window".to_string()),
			Message::assistant("again".to_string(), vec![call("c1")]),
			Message::tool("c1".to_string(), "second-result".to_string()),
			Message::assistant_with_reasoning(String::new(), Vec::new(), "deep thought".to_string()),
			Message::tool("c1".to_string(), "late-orphan".to_string()),
			Message::assistant("done".to_string(), Vec::new()),
		];
		let sanitized = sanitize_history(&history);
		assert_eq!(sanitized.len(), 7, "sanitized={sanitized:?}");
		assert_eq!(sanitized[1].tool_calls[0].id, "c1");
		assert_eq!(sanitized[2].tool_call_id.as_deref(), Some("c1"));
		assert_eq!(sanitized[2].text, "first");
		assert_eq!(sanitized[3].tool_calls[0].id, "c1#2", "repeated id rewritten");
		assert_eq!(
			sanitized[4].tool_call_id.as_deref(),
			Some("c1#2"),
			"result rewritten with its call"
		);
		assert_eq!(sanitized[4].text, "second-result");
		assert_eq!(sanitized[5].role, MessageRole::Assistant);
		assert_eq!(sanitized[5].reasoning, "deep thought", "reasoning-only assistant kept");
		assert!(
			sanitized.iter().all(|message| !matches!(
				message.text.as_str(),
				"orphan0" | "dup" | "orphan-in-window" | "late-orphan"
			)),
			"orphans and duplicates dropped: {sanitized:?}"
		);
	}

	#[test]
	fn sanitize_rewritten_ids_skip_literal_and_generated_collisions() {
		use crate::domain::ToolCall;

		let call = |id: &str| ToolCall {
			id: id.to_string(),
			name: "read".to_string(),
			arguments: serde_json::json!({}),
		};
		let pair = |id: &str, result: &str| {
			vec![
				Message::assistant(String::new(), vec![call(id)]),
				Message::tool(id.to_string(), result.to_string()),
			]
		};
		let mut history = vec![Message::user("hi".to_string())];
		// Literal `c1#2` already present when the second `c1` is rewritten.
		history.extend(pair("c1", "first"));
		history.extend(pair("c1#2", "literal"));
		history.extend(pair("c1", "dup-after-literal"));
		// Second `d1` is rewritten before the literal `d1#2` appears.
		history.extend(pair("d1", "first-d"));
		history.extend(pair("d1", "dup-before-literal"));
		history.extend(pair("d1#2", "literal-d"));
		let sanitized = sanitize_history(&history);
		let call_ids: Vec<&str> = sanitized
			.iter()
			.flat_map(|message| message.tool_calls.iter().map(|call| call.id.as_str()))
			.collect();
		assert_eq!(call_ids, vec!["c1", "c1#2", "c1#3", "d1", "d1#3", "d1#2"]);
		let result_ids: Vec<Option<&str>> = sanitized
			.iter()
			.filter(|message| message.tool_call_id.is_some())
			.map(|message| message.tool_call_id.as_deref())
			.collect();
		assert_eq!(
			result_ids,
			call_ids.iter().map(|id| Some(*id)).collect::<Vec<_>>(),
			"results rewritten with their calls: {sanitized:?}"
		);
	}

	#[test]
	fn estimate_counts_reasoning_and_attachments() {
		use crate::domain::{Attachment, Message};

		let mut message =
			Message::assistant_with_reasoning("x".repeat(40), Vec::new(), "y".repeat(40));
		// (40 text + 40 reasoning) / 4 + 1 = 21.
		assert_eq!(estimate_message_tokens(&message), 21);
		message.attachments.push(Attachment {
			kind: "image".to_string(),
			mime: "image/png".to_string(),
			name: None,
			data_base64: "AAAA".to_string(),
		});
		assert_eq!(estimate_message_tokens(&message), 21 + 1200);
		message.attachments.push(Attachment {
			kind: "file".to_string(),
			mime: "text/plain".to_string(),
			name: Some("a.txt".to_string()),
			data_base64: "MDEyMzQ1Njc4OWFiY2RlZg==".to_string(),
		});
		// 16 decoded bytes / 4 = 4 tokens.
		assert_eq!(estimate_message_tokens(&message), 21 + 1200 + 4);
	}

	#[test]
	fn empty_summary_fold_inserts_unavailable_marker() {
		use crate::domain::MessageRole;

		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "first ask".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(
				2,
				EventKind::ContextCompacted {
					summary: String::new(),
					compacted_until_seq: 1,
					tokens_before: 10,
					tokens_after: 0,
					model: None,
					usage: None,
				},
			),
		];
		let snapshot = history_snapshot_from_events(&events);
		assert_eq!(snapshot.messages.len(), 1);
		assert_eq!(snapshot.messages[0].role, MessageRole::User);
		assert_eq!(snapshot.messages[0].text, COMPACTION_SUMMARY_UNAVAILABLE);
		assert_eq!(snapshot.history_seqs, vec![2]);
	}

	#[test]
	fn tool_definitions_include_search_slice_and_known_tools_match() {
		let definitions = tool_definitions();
		let names: Vec<&str> = definitions.iter().map(|tool| tool.name.as_str()).collect();
		for expected in [
			"read",
			"write",
			"edit",
			"bash",
			"glob",
			"grep",
			"ast_grep",
			"todo",
			"think",
			"web_search",
			"ask",
			"ast_edit",
			"eval",
		] {
			assert!(names.contains(&expected), "missing tool definition: {expected}");
			assert!(ensure_known_tool(expected).is_ok(), "tool must be known: {expected}");
		}
		assert!(ensure_known_tool("no_such_tool").is_err());
	}

	#[test]
	fn turn_summaries_and_stats_fold_journal() {
		use crate::domain::{AssistantMessageData, ModelUsage, ToolResultData};

		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "a".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(
				2,
				EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data: AssistantMessageData {
						text: "ok".to_string(),
						tool_calls: vec![crate::domain::ToolCall {
							id: "c1".to_string(),
							name: "read".to_string(),
							arguments: serde_json::json!({"path": "a.txt"}),
						}],
						reasoning: String::new(),
						usage: Some(ModelUsage {
							input_tokens: Some(10),
							output_tokens: Some(5),
							cache_read_tokens: Some(2),
							cache_write_tokens: Some(1),
							reasoning_tokens: None,
							ttft_ms: Some(120),
							duration_ms: Some(800),
							cost: Some(0.25),
							premium_requests: Some(1),
						}),
						model: Some("m1".to_string()),
						synthetic: false,
					},
				},
			),
			event(
				3,
				EventKind::ToolResult {
					turn_id: "t1".to_string(),
					data: ToolResultData {
						call_id: "c1".to_string(),
						name: None,
						ok: false,
						content: Some("boom".to_string()),
						error: None,
						truncated: false,
						edit_context_before: None,
						edit_context_after: None,
						details: None,
					},
				},
			),
			event(
				4,
				EventKind::TurnFinished {
					turn_id: "t1".to_string(),
					data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
				},
			),
			event(
				5,
				EventKind::UserMessage {
					turn_id: "t2".to_string(),
					data: UserMessageData {
						text: "b".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(
				6,
				EventKind::AssistantMessage {
					turn_id: "t2".to_string(),
					data: AssistantMessageData {
						text: "partial".to_string(),
						tool_calls: vec![],
						reasoning: String::new(),
						usage: Some(ModelUsage {
							input_tokens: Some(3),
							output_tokens: None,
							cache_read_tokens: None,
							cache_write_tokens: None,
							reasoning_tokens: None,
							ttft_ms: Some(50),
							duration_ms: Some(200),
							cost: Some(0.1),
							premium_requests: None,
						}),
						model: None,
						synthetic: false,
					},
				},
			),
		];
		let turns = turn_summaries(&events);
		assert_eq!(turns.len(), 2);
		assert_eq!(turns[0].status, "completed");
		assert_eq!(turns[0].seq_start, 1);
		assert_eq!(turns[0].seq_end, Some(4));
		assert!(turns[0].finished_at.is_some());
		assert_eq!(turns[0].tool_calls, 1);
		assert_eq!(turns[0].tool_errors, 1);
		assert_eq!(turns[0].model.as_deref(), Some("m1"));
		let usage0 = turns[0].usage.as_ref().expect("usage");
		assert_eq!(usage0.input_tokens, Some(10));
		assert_eq!(usage0.cache_write_tokens, Some(1));
		assert_eq!(usage0.ttft_ms, Some(120));
		assert_eq!(usage0.duration_ms, Some(800));
		assert_eq!(usage0.cost, Some(0.25));
		assert_eq!(usage0.premium_requests, Some(1));
		assert_eq!(turns[1].status, "interrupted");
		assert_eq!(turns[1].finished_at, None);
		let stats = session_stats(&events);
		assert_eq!(stats.turns, 2);
		assert_eq!(stats.user_messages, 2);
		assert_eq!(stats.assistant_messages, 2);
		assert_eq!(stats.tool_results, 1);
		assert_eq!(stats.tool_errors, 1);
		assert_eq!(stats.tool_calls, 1);
		assert_eq!(stats.tokens_in, Some(13));
		assert_eq!(stats.tokens_out, Some(5));
		assert_eq!(stats.cache_read_tokens, Some(2));
		assert_eq!(stats.cache_write_tokens, Some(1));
		// total = in(13) + out(5) + cache-write(1); cache-read(2) excluded.
		assert_eq!(stats.total_tokens, Some(19));
		assert_eq!(stats.ttft_ms, Some(120));
		assert_eq!(stats.duration_ms, Some(1000));
		assert_eq!(stats.premium_requests, Some(1));
		let cost = stats.cost.expect("cost");
		assert!((cost - 0.35).abs() < f64::EPSILON, "cost={cost}");
	}

	#[test]
	fn project_timeline_merges_tool_results_and_keeps_unresolved() {
		use crate::domain::{AssistantMessageData, ToolCall, ToolResultData};

		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData {
						text: "a".to_string(),
						prompt_id: None,
						attachments: Vec::new(),
					},
				},
			),
			event(
				2,
				EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data: AssistantMessageData {
						text: String::new(),
						tool_calls: vec![
							ToolCall {
								id: "c1".to_string(),
								name: "read".to_string(),
								arguments: serde_json::json!({"path": "a.txt"}),
							},
							ToolCall {
								id: "c2".to_string(),
								name: "bash".to_string(),
								arguments: serde_json::json!({"command": "ls"}),
							},
						],
						reasoning: "plan".to_string(),
						usage: None,
						model: None,
						synthetic: false,
					},
				},
			),
			event(
				3,
				EventKind::ToolResult {
					turn_id: "t1".to_string(),
					data: ToolResultData {
						call_id: "c1".to_string(),
						name: None,
						ok: true,
						content: Some("file body".to_string()),
						error: None,
						truncated: false,
						edit_context_before: None,
						edit_context_after: None,
						details: None,
					},
				},
			),
			event(
				4,
				EventKind::TurnFinished {
					turn_id: "t1".to_string(),
					data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
				},
			),
		];
		let items = project_timeline(&events);
		assert_eq!(items.len(), 5);
		assert!(matches!(&items[0], TimelineItem::Message { role, .. } if role == "user"));
		assert!(
			matches!(&items[1], TimelineItem::Message { role, thinking, .. } if role == "assistant" && thinking == "plan")
		);
		match &items[2] {
			TimelineItem::Tool { call_id, name, content, finished, .. } => {
				assert_eq!(call_id, "c1");
				assert_eq!(name, "read");
				assert_eq!(content.as_deref(), Some("file body"));
				assert!(*finished);
			},
			other => panic!("expected merged tool row, got {other:?}"),
		}
		match &items[3] {
			TimelineItem::Tool { call_id, finished, .. } => {
				assert_eq!(call_id, "c2");
				assert!(!*finished);
			},
			other => panic!("expected unresolved tool row, got {other:?}"),
		}
		assert!(matches!(&items[4], TimelineItem::Notice { status, .. } if status == "completed"));
	}

	#[test]
	fn forked_projections_settle_boundary_turn_and_tool() {
		use crate::domain::{AssistantMessageData, ToolCall};

		// Fork cut at seq 2: assistant tool call with no durable result.
		let events = vec![
			event(
				1,
				EventKind::UserMessage {
					turn_id: "t1".to_string(),
					data: UserMessageData { text: "ask".to_string(), prompt_id: None, attachments: Vec::new() },
				},
			),
			event(
				2,
				EventKind::AssistantMessage {
					turn_id: "t1".to_string(),
					data: AssistantMessageData {
						text: String::new(),
						tool_calls: vec![ToolCall {
							id: "c1".to_string(),
							name: "read".to_string(),
							arguments: serde_json::json!({"path": "a.txt"}),
						}],
						reasoning: String::new(),
						usage: None,
						model: None,
						synthetic: false,
					},
				},
			),
		];
		// Plain folds: unresolved tool row, boundary turn not completed.
		let plain_items = project_timeline(&events);
		assert!(
			matches!(&plain_items[2], TimelineItem::Tool { finished, .. } if !*finished),
			"plain timeline keeps the cut call unresolved"
		);
		// Forked folds at boundary 2: boundary turn → interrupted,
		// boundary tool → finished error row (no perpetual running).
		let turns = turn_summaries_forked(&events, 2);
		assert_eq!(turns.len(), 1);
		assert_eq!(turns[0].status, "interrupted");
		assert_eq!(turns[0].finished_at, None);
		let items = project_timeline_forked(&events, 2);
		match &items[2] {
			TimelineItem::Tool { call_id, finished, ok, finished_at, ts, .. } => {
				assert_eq!(call_id, "c1");
				assert!(*finished);
				assert!(!*ok);
				assert_eq!(*finished_at, Some(*ts));
			},
			other => panic!("expected settled boundary tool row, got {other:?}"),
		}
		// A completed boundary turn is untouched by the forked fold.
		let finished_events = vec![
			events[0].clone(),
			event(
				2,
				EventKind::TurnFinished {
					turn_id: "t1".to_string(),
					data: TurnFinishedData { status: TurnStatus::Completed, error: None, reason: None },
				},
			),
		];
		let finished_turns = turn_summaries_forked(&finished_events, 2);
		assert_eq!(finished_turns[0].status, "completed");
	}

	#[test]
	fn todo_phases_restore_prefers_last_success_and_legacy_fallback() {
		use crate::domain::ToolResultData;

		fn todo_event(
			seq: u64,
			name: Option<&str>,
			ok: bool,
			details: Option<serde_json::Value>,
		) -> JournalEvent {
			event(
				seq,
				EventKind::ToolResult {
					turn_id: "t1".to_string(),
					data: ToolResultData {
						call_id: format!("c{seq}"),
						name: name.map(str::to_string),
						ok,
						content: None,
						error: None,
						truncated: false,
						edit_context_before: None,
						edit_context_after: None,
						details,
					},
				},
			)
		}

		let events = vec![
			// Legacy journal: no name recorded, details carry phases + op.
			todo_event(
				1,
				None,
				true,
				Some(
					serde_json::json!({"op": "init", "phases": [{"name": "P1", "status": "pending"}]}),
				),
			),
			// Failed results never restore.
			todo_event(
				2,
				Some("todo"),
				false,
				Some(
					serde_json::json!({"op": "init", "phases": [{"name": "BAD", "status": "pending"}]}),
				),
			),
			todo_event(
				3,
				Some("todo"),
				true,
				Some(serde_json::json!({"op": "done", "phases": [{"name": "P1", "status": "done"}]})),
			),
		];
		let phases = todo_phases_from_events(&events);
		assert_eq!(phases.len(), 1);
		assert_eq!(phases[0]["name"], "P1");
		assert_eq!(phases[0]["status"], "done");
	}
}
