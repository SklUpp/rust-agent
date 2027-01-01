use std::{
	collections::HashMap,
	future::Future,
	marker::PhantomData,
	path::{Path, PathBuf},
	pin::Pin,
	sync::{Arc, LazyLock},
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::{
	ApiError, ErrorCode, EventKind, JournalEvent, ModelDelta, ModelInfo, ModelRequest,
	ModelResponse, ModelUsage, Result, SessionHeader, SessionSummary,
};
pub use crate::domain::{ApprovalPrompt, AskPrompt};
#[cfg(test)]
use crate::domain::{Message, TimelineItem};

mod folds;
mod history;
mod sanitize;

pub(crate) use folds::add_usage;
pub use folds::{
	OpenSessionFold, fold_live_session, fold_open_session, interrupted_tool_calls,
	interrupted_turns, journal_watermark, project_timeline, project_timeline_forked, session_stats,
	turn_summaries, turn_summaries_forked,
};
pub use history::{
	COMPACTION_SUMMARY_PREFIX, COMPACTION_SUMMARY_UNAVAILABLE, HistorySnapshot, MAX_PROMPT_RECORDS,
	PromptRecord, apply_history_event, compaction_summary_message, estimate_context_blocks_tokens,
	estimate_context_breakdown, estimate_message_tokens, estimate_text_tokens,
	evict_oldest_prompt_records, history_from_events, history_snapshot_from_events,
	todo_phases_from_events, tool_result_text,
};
pub use sanitize::{sanitize_history, sanitize_history_entries};

/// Session snapshot store (hashline read-side provenance): owned by the
/// actor, shared through [`ToolContext::snapshots`], cleared on rewind.
pub use crate::edit_core::hashline::snapshot::SnapshotStore;
/// Staged ast_edit batch types (D7): defined beside the ast_edit tool
/// and re-exported here with the other port-adjacent types so hosts can
/// name them at the crate root without reaching into `tools`.
pub use crate::internal_url::{
	ARTIFACT_SCHEME, ArtifactUrlHandler, GitUrlHandler, HttpUrlHandler, InternalResource,
	InternalUrl, InternalUrlContext, InternalUrlHandler, InternalUrlRouter, MemoryUrlHandler,
	RESERVED_SCHEMES, Sel, SkillUrlHandler, UrlSelectors, parse_selector, scheme_of,
	split_internal_selector, unknown_protocol_error,
};
pub use crate::tools::{ByteEdit, ReadParsedTarget, StagedBatch, StagingStore, TargetKind};

/// Low-RAM default byte cap for one session's [`SnapshotStore`] (8 MiB).
pub const DEFAULT_SNAPSHOT_CAP_BYTES: usize = 8 * 1024 * 1024;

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
	pub header:  SessionHeader,
	pub events:  Vec<JournalEvent>,
	pub writer:  Box<dyn SessionWriter>,
	pub corrupt: bool,
}

/// Outcome of truncating a journal before one user message (`session.rewind`):
/// the kept prefix plus the rewound message itself (its text goes back to the
/// composer draft, like OMP TS tree navigation handing a user target's text
/// back as an editor draft:
/// ~/omp-work/packages/coding-agent/src/modes/controllers/selector-controller.
/// ts:1475-1491).
#[derive(Debug, Clone)]
pub struct RewoundJournal {
	pub events:    Vec<JournalEvent>,
	pub text:      String,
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
	/// Append one event to the journal.
	///
	/// Durability contract (fsync policy A, mirroring OMP TS
	/// `session-storage.ts:17-38`): durable implementations perform a
	/// synchronous write into the page cache but do NOT fsync per append,
	/// except on critical kinds (`turn.finished`, `session.compacted`).
	/// A software crash therefore still sees every acknowledged entry,
	/// while power loss may drop the last page — events appended since
	/// the last critical-kind sync or [`flush`](SessionWriter::flush)
	/// may be lost. `flush` forces all prior appends to stable storage.
	async fn append(&mut self, kind: EventKind) -> Result<JournalEvent>;
	/// Append one event whose payload is built from the exact journal
	/// position `(seq, ts)` the writer stamps on it. Self-referential
	/// payloads (e.g. `TurnFinishedData.summary`'s `seq_end` and
	/// `finished_at`) must use this so the embedded rollup matches what
	/// folding the journal produces.
	async fn append_prepared(
		&mut self,
		prepare: Box<dyn FnOnce(u64, u64) -> EventKind + Send>,
	) -> Result<JournalEvent>;
	/// Sync all previously appended events to stable storage.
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
	/// Create a child session linked to `parent_session_id` so the
	/// host UI can drill into it after the turn. Default: plain
	/// create — stores that honor the link override this to stamp
	/// the header.
	async fn create_child(
		&self,
		session_id: &str,
		workspace: &str,
		_parent_session_id: &str,
	) -> Result<SessionHeader> {
		self.create(session_id, workspace).await
	}
	async fn open_writer(&self, session_id: &str) -> Result<OpenedSession>;
	async fn delete(&self, session_id: &str) -> Result<()>;
	async fn fork(
		&self,
		source_session_id: &str,
		new_session_id: &str,
		at_seq: Option<u64>,
	) -> Result<SessionHeader>;
	/// Rewinds an inactive session in place (see
	/// `SessionWriter::truncate_before`). The default opens the writer briefly;
	/// corrupt journals surface the read-only writer's `Corrupt` rejection, so
	/// a corrupt session is never truncated. The active session rewinds through
	/// its actor instead (the actor owns the writer and must cancel any running
	/// turn first).
	async fn rewind(&self, session_id: &str, seq: u64) -> Result<RewoundJournal> {
		let mut opened = self.open_writer(session_id).await?;
		opened.writer.truncate_before(seq).await
	}
}

/// Validate a `read` line window (D3 baseline, strict 1-based):
/// `offset: 0` is an error (never "first line"), a negative offset is a
/// tail request and cannot carry an explicit `limit`, and `limit: 0`
/// is an error. Shared by the read tool and every `Workspace` impl so
/// a window accepted at one layer cannot silently mean another at the
/// next.
pub fn validate_read_range(offset: Option<i64>, limit: Option<usize>) -> Result<()> {
	match offset {
		Some(0) => {
			return Err(ApiError::invalid_request(
				"read offset is 1-based: 0 is invalid, use offset 1 or selector :1 for the first line",
			));
		},
		Some(value) if value < 0 && limit.is_some() => {
			return Err(ApiError::invalid_request(
				"negative read offset (tail) cannot be combined with limit",
			));
		},
		_ => {},
	}
	if limit == Some(0) {
		return Err(ApiError::invalid_request("read limit must be at least 1"));
	}
	Ok(())
}

/// Resolve a validated window against `total` lines: `(skip, take)`
/// segment indices. Negative offset = last `|offset|` lines (clamped
/// to the whole file); absent offset/limit = whole file.
pub fn read_window(
	total: usize,
	offset: Option<i64>,
	limit: Option<usize>,
) -> Result<(usize, usize)> {
	validate_read_range(offset, limit)?;
	let (skip, take) = match offset {
		None => (0, limit.unwrap_or(usize::MAX)),
		Some(value) if value > 0 => {
			let start = usize::try_from(value).unwrap_or(usize::MAX);
			(start.saturating_sub(1), limit.unwrap_or(usize::MAX))
		},
		Some(value) => {
			let tail = usize::try_from(value.unsigned_abs()).unwrap_or(usize::MAX);
			let skip = total.saturating_sub(tail);
			(skip, total - skip)
		},
	};
	Ok((skip, take.min(total.saturating_sub(skip))))
}

/// Apply a read window to in-memory `text`, byte-faithful via
/// `split_inclusive('\n')` segments (CRLF and a trailing newline
/// survive, like the Android workspace's ranged path). A window
/// starting past EOF returns an explanatory message instead of an
/// empty string so "past EOF" is distinguishable from "empty".
pub fn slice_read_text(text: &str, offset: Option<i64>, limit: Option<usize>) -> Result<String> {
	validate_read_range(offset, limit)?;
	if offset.is_none() && limit.is_none() {
		return Ok(text.to_owned());
	}
	let segments: Vec<&str> = text.split_inclusive('\n').collect();
	let (skip, take) = read_window(segments.len(), offset, limit)?;
	if skip >= segments.len() {
		let line_no = match offset {
			Some(value) if value > 0 => usize::try_from(value).unwrap_or(usize::MAX),
			_ => 1,
		};
		let total = segments.len();
		return Ok(if total == 0 {
			format!("Line {line_no} is beyond end of file (0 lines total). The file is empty.")
		} else {
			format!(
				"Line {line_no} is beyond end of file ({total} lines total). Use :1 to read from the \
				 start, or :{total} to read the last line."
			)
		});
	}
	let capacity: usize = segments
		.iter()
		.skip(skip)
		.take(take)
		.map(|segment| segment.len())
		.sum();
	let mut selected = String::with_capacity(capacity);
	for segment in segments.iter().skip(skip).take(take) {
		selected.push_str(segment);
	}
	Ok(selected)
}

/// One inclusive, 1-based line range from an inline read selector
/// (OMP TS `LineRange`, `path-utils.ts:214-243`): `end: None` is
/// open-ended (to EOF). A bare `N` is the single line `N` here,
/// preserving the D3 baseline (`path:N` == `offset=N, limit=1`)
/// rather than OMP's open-ended bare chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineRange {
	pub start: usize,
	pub end:   Option<usize>,
}

impl LineRange {
	pub fn new(start: usize, end: Option<usize>) -> Result<Self> {
		if start == 0 || end == Some(0) {
			return Err(ApiError::invalid_request(
				"read path selector is 1-based: 0 is invalid, use :1 for the first line",
			));
		}
		if matches!(end, Some(end) if end < start) {
			return Err(ApiError::invalid_request(
				"read path selector range end is before its start (1-based, e.g. :10-20)",
			));
		}
		Ok(Self { start, end })
	}

	pub fn single(start: usize) -> Result<Self> {
		Self::new(start, Some(start))
	}

	/// Canonical selector spelling: `N`, `N-M`, or `N-` (open-ended).
	pub fn selector(&self) -> String {
		match self.end {
			None => format!("{}-", self.start),
			Some(end) if end == self.start => self.start.to_string(),
			Some(end) => format!("{}-{}", self.start, end),
		}
	}
}

impl std::fmt::Display for LineRange {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(&self.selector())
	}
}

fn selector_number(digits: &str) -> Result<usize> {
	digits
		.parse::<usize>()
		.map_err(|_| ApiError::invalid_request("read path selector number is out of range"))
}

/// Parse one selector chunk: `N`, `N-M`, `N-`, `N+K` (K lines from
/// N), `N..M`/`N..`, each with an optional leading `L` on either
/// number. `Ok(None)` means the chunk is not selector-shaped at all
/// (callers treat the whole string as a literal path); a chunk that
/// is selector-shaped but invalid (0, end before start, `+0`,
/// overflow) is an error.
fn parse_line_range_chunk(chunk: &str) -> Result<Option<LineRange>> {
	let body = chunk
		.strip_prefix('L')
		.or_else(|| chunk.strip_prefix('l'))
		.unwrap_or(chunk);
	let digits_end = body
		.find(|byte: char| !byte.is_ascii_digit())
		.unwrap_or(body.len());
	if digits_end == 0 {
		return Ok(None);
	}
	let (digits, tail) = body.split_at(digits_end);
	if tail.is_empty() {
		return Ok(Some(LineRange::single(selector_number(digits)?)?));
	}
	let (is_count, rhs) = if let Some(rest) = tail.strip_prefix("..") {
		(false, rest)
	} else if let Some(rest) = tail.strip_prefix('-') {
		(false, rest)
	} else if let Some(rest) = tail.strip_prefix('+') {
		(true, rest)
	} else {
		return Ok(None);
	};
	let rhs = rhs
		.strip_prefix('L')
		.or_else(|| rhs.strip_prefix('l'))
		.unwrap_or(rhs);
	if !rhs.bytes().all(|byte| byte.is_ascii_digit()) {
		return Ok(None);
	}
	let start = selector_number(digits)?;
	if is_count {
		if rhs.is_empty() {
			// `N+` with no count is not selector-shaped: literal path.
			return Ok(None);
		}
		let count = selector_number(rhs)?;
		if count == 0 {
			return Err(ApiError::invalid_request(
				"read path selector range count must be at least 1 (e.g. :10+5)",
			));
		}
		let end = start
			.checked_add(count - 1)
			.ok_or_else(|| ApiError::invalid_request("read path selector number is out of range"))?;
		return Ok(Some(LineRange::new(start, Some(end))?));
	}
	if rhs.is_empty() {
		return Ok(Some(LineRange::new(start, None)?));
	}
	Ok(Some(LineRange::new(start, Some(selector_number(rhs)?))?))
}

/// Validate, sort ascending, and merge overlapping or adjacent
/// ranges; an open-ended range absorbs everything after it.
pub fn merge_line_ranges(ranges: &[LineRange]) -> Result<Vec<LineRange>> {
	if ranges.is_empty() {
		return Err(ApiError::invalid_request("read ranges must not be empty"));
	}
	let mut sorted: Vec<LineRange> = ranges
		.iter()
		.map(|range| LineRange::new(range.start, range.end))
		.collect::<Result<_>>()?;
	sorted.sort_by(|a, b| {
		a.start.cmp(&b.start).then_with(|| {
			a.end
				.unwrap_or(usize::MAX)
				.cmp(&b.end.unwrap_or(usize::MAX))
		})
	});
	let mut merged: Vec<LineRange> = Vec::with_capacity(sorted.len());
	for range in sorted {
		match merged.last_mut() {
			Some(last) if last.end.is_none() => {},
			Some(last) if range.start <= last.end.unwrap_or(0).saturating_add(1) => {
				if range.end.is_none() || range.end.unwrap() > last.end.unwrap_or(0) {
					last.end = range.end;
				}
			},
			_ => merged.push(range),
		}
	}
	Ok(merged)
}

/// Parse a comma-separated selector (`5-16,960-973`), returning the
/// merged ranges, or `None` when any chunk is not selector-shaped
/// (the whole string is then a literal path). Selector-shaped but
/// invalid chunks are errors, matching the D3 single-range messages.
pub fn parse_line_ranges(selector: &str) -> Result<Option<Vec<LineRange>>> {
	if selector.is_empty() {
		return Ok(None);
	}
	let mut ranges = Vec::new();
	for chunk in selector.split(',') {
		let Some(range) = parse_line_range_chunk(chunk)? else {
			return Ok(None);
		};
		ranges.push(range);
	}
	Ok(Some(merge_line_ranges(&ranges)?))
}

/// The raw text sliced out for one (merged) range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRangeSlice {
	pub range:   LineRange,
	pub content: String,
}

/// Result of a multi-range read: total line count (segments by
/// `split_inclusive('\n')`, like [`slice_read_text`]) plus one slice
/// per merged range, in ascending order. A range starting past EOF
/// yields an empty slice so callers can render a past-EOF notice.
///
/// When the host stops scanning before EOF (oversized-file streaming
/// reads), `total_lines_capped` is set and `total_lines` is only the
/// prefix scanned so far — not the file's line count. Callers must
/// not report it as a total (no "N lines total", no past-EOF claim
/// based on it) while the flag is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRangesResult {
	pub total_lines:        usize,
	pub total_lines_capped: bool,
	pub slices:             Vec<ReadRangeSlice>,
}

impl ReadRangesResult {
	pub fn ranges(&self) -> Vec<LineRange> {
		self.slices.iter().map(|slice| slice.range).collect()
	}

	/// All slices joined in order, with a newline inserted after a
	/// slice that does not end in one (except the last).
	pub fn content(&self) -> String {
		let mut out = String::new();
		for (index, slice) in self.slices.iter().enumerate() {
			if index > 0 && !out.is_empty() && !out.ends_with('\n') {
				out.push('\n');
			}
			out.push_str(&slice.content);
		}
		out
	}
}

/// Slice `ranges` out of in-memory `text` in one pass over its
/// `split_inclusive('\n')` segments. Ranges are validated, sorted,
/// and merged first, so callers may pass them in any order.
pub fn slice_read_ranges(text: &str, ranges: &[LineRange]) -> Result<ReadRangesResult> {
	let merged = merge_line_ranges(ranges)?;
	let segments: Vec<&str> = text.split_inclusive('\n').collect();
	let total_lines = segments.len();
	let mut slices = Vec::with_capacity(merged.len());
	for range in merged {
		let skip = range.start.saturating_sub(1);
		let take = match range.end {
			Some(end) => end.saturating_sub(range.start).saturating_add(1),
			None => usize::MAX,
		};
		let content: String = segments.iter().skip(skip).take(take).copied().collect();
		slices.push(ReadRangeSlice { range, content });
	}
	Ok(ReadRangesResult { total_lines, total_lines_capped: false, slices })
}

/// Whole-file read cap shared by workspace hosts: a whole-file read
/// past it reports [`BoundedFile::TooLarge`] instead of returning a
/// truncated prefix that callers could mistake for the full content.
pub const WHOLE_FILE_READ_LIMIT: usize = 4 * 1024 * 1024;

/// Outcome of a whole-file read: the complete contents, or the cap
/// the file exceeded (its contents were not materialized).
#[derive(Debug, PartialEq, Eq)]
pub enum BoundedFile {
	Whole(String),
	TooLarge { limit: usize },
}

#[async_trait]
pub trait Workspace: Send + Sync {
	/// Read `path` with an optional 1-based line window:
	/// `offset: None`/`Some(1)` starts at the first line, `Some(n>1)`
	/// at line `n`, `Some(n<0)` yields the last `|n|` lines (tail;
	/// `limit` must be absent), `limit: Some(k)` caps the line count.
	/// `offset: 0`, negative offset with `limit`, and `limit: 0` are
	/// errors (see [`validate_read_range`]); implementations must not
	/// silently reinterpret them.
	async fn read_text(
		&self,
		path: &str,
		offset: Option<i64>,
		limit: Option<usize>,
	) -> Result<String>;
	/// Read `path` once and slice `ranges` (validated, sorted, and
	/// merged) out of it; see [`slice_read_ranges`]. The default keeps
	/// every test double compiling; filesystem hosts with a streaming
	/// ranged path may override for files past their whole-file cap.
	async fn read_ranges(&self, path: &str, ranges: &[LineRange]) -> Result<ReadRangesResult> {
		let merged = merge_line_ranges(ranges)?;
		let text = self.read_text(path, None, None).await?;
		slice_read_ranges(&text, &merged)
	}
	/// Read the whole of `path` when it fits under
	/// [`WHOLE_FILE_READ_LIMIT`]. The default goes through
	/// [`read_text`](Workspace::read_text); filesystem hosts override
	/// it so oversized files report `TooLarge` instead of a windowed
	/// prefix (the windowed `read_text`/`read_ranges` behavior for
	/// oversized files is unchanged).
	async fn read_whole(&self, path: &str) -> Result<BoundedFile> {
		Ok(BoundedFile::Whole(self.read_text(path, None, None).await?))
	}
	/// Last-modified timestamps (milliseconds since the UNIX epoch) for
	/// workspace-relative `paths`, aligned by index; `None` when the host
	/// has no filesystem metadata or the path is missing. Hosts without a
	/// real filesystem keep the all-`None` default so tools never touch
	/// host paths directly.
	async fn modified_times_ms(&self, paths: &[String]) -> Vec<Option<u64>> {
		vec![None; paths.len()]
	}
	/// Whether `path` names an existing regular workspace file as a
	/// literal string. `read` probes the full target string before
	/// peeling `:selector` suffixes and `;` path lists, so a file
	/// literally named `x:10-20` stays readable. Hosts without a
	/// filesystem probe keep the `Ok(false)` default (selector parsing
	/// unchanged); a cancelled probe reports [`ApiError::cancelled`].
	async fn probe_literal_path(&self, _path: &str, _cancel: &CancelSignal) -> Result<bool> {
		Ok(false)
	}
	async fn write_text(&self, path: &str, content: &str) -> Result<()>;
	/// POSIX permission bits (`mode & 0o7777`) of an existing file for
	/// staging/rollback mode restoration. Hosts without POSIX modes
	/// return `Ok(None)` (the default), and callers fall back to their
	/// normal mode policy.
	async fn file_mode(&self, _path: &str) -> Result<Option<u32>> {
		Ok(None)
	}
	/// Write like [`write_text`](Workspace::write_text), but restore
	/// `mode` exactly when `Some` (rollback of a deleted/moved/replaced
	/// file) instead of deriving a fresh mode. Defaults to
	/// `write_text`, so test doubles and non-POSIX hosts stay
	/// unchanged.
	async fn write_text_with_mode(
		&self,
		path: &str,
		content: &str,
		mode: Option<u32>,
	) -> Result<()> {
		let _ = mode;
		self.write_text(path, content).await
	}
	/// Legacy host-side exact-one substring replace. New edit
	/// flows go through `edit_core` (in-memory ladder + staged
	/// commit) and do not call this; hosts keep it for existing
	/// test doubles and non-engine callers. Implementations must
	/// reject zero and multiple occurrences.
	async fn edit_text(&self, path: &str, old: &str, new: &str) -> Result<()>;
	/// Absolute filesystem root when the host workspace has one: the
	/// `eval` temp cell runs in the shared shell whose cwd drifts after
	/// `cd`, so it needs an absolute path. `None` keeps relative paths.
	fn root(&self) -> Option<&Path> {
		None
	}
	/// Guest POSIX mount root when an isolated guest filesystem maps this
	/// workspace (for example `/workspace`). `None` outside guest isolation.
	fn guest_mount(&self) -> Option<&str> {
		None
	}
	/// Host temp directory for short-lived tool files (the `eval` cell):
	/// absolute under [`Workspace::root`] on filesystem hosts, or a
	/// workspace-relative path on in-memory ones. `None` keeps callers on
	/// their legacy root-relative path.
	fn temp_dir(&self) -> Option<&Path> {
		None
	}
	/// Remove the workspace-relative file `rel` (host-side deletion, not
	/// via the shared shell). Hosts without a real filesystem keep the
	/// `Unavailable` default; filesystem hosts treat a missing file as
	/// success (cleanup must be idempotent under cancel/timeout races).
	async fn remove_file(&self, _rel: &str) -> Result<()> {
		Err(ApiError::new(
			ErrorCode::Unavailable,
			"workspace remove_file is not available in this host",
		))
	}
	/// Stage a short-lived private host file OUTSIDE the workspace (hook
	/// payloads): create `name` inside the host's private cache directory
	/// exclusively (`O_CREAT | O_EXCL`, mode 0600), write `content`, and
	/// return the absolute path. The workspace is agent-writable, so
	/// payloads must never land there. Hosts without a private cache
	/// return `Unavailable`; callers fail closed (never fall back to an
	/// in-workspace payload).
	async fn stage_private_file(&self, name: &str, content: &str) -> Result<String> {
		let _ = (name, content);
		Err(ApiError::new(
			ErrorCode::Unavailable,
			"private file staging is not available in this host",
		))
	}
	/// Remove a file staged by
	/// [`stage_private_file`](Workspace::stage_private_file) (absolute path;
	/// idempotent, never deletes outside the staging directory). Default:
	/// no-op.
	async fn remove_private_file(&self, _abs_path: &str) -> Result<()> {
		Ok(())
	}
	/// `read_text` raced against `cancel`: an already-set signal (or
	/// one landing mid-read) returns `Cancelled` promptly instead of
	/// waiting for the host read to finish. Hosts may override with a
	/// natively cancellable read; the default keeps every existing
	/// implementation working unchanged.
	async fn read_text_cancelled(
		&self,
		path: &str,
		offset: Option<i64>,
		limit: Option<usize>,
		cancel: CancelSignal,
	) -> Result<String> {
		let mut cancel = cancel;
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut cancel) => Err(ApiError::cancelled()),
			result = self.read_text(path, offset, limit) => result,
		}
	}
	/// Head-window read bounded by `max_bytes` at the I/O layer:
	/// at most `max_lines` leading lines and never more than
	/// `max_bytes` UTF-8 bytes read from disk. Used by budgeted
	/// searches (`find`) so the byte budget caps what is actually
	/// loaded, not only what is scored afterwards. The default uses
	/// [`read_text_cancelled`](Workspace::read_text_cancelled) and
	/// truncates at a UTF-8 boundary; filesystem hosts override with
	/// a streaming read so oversized leading lines are never
	/// materialized.
	async fn read_text_prefix_cancelled(
		&self,
		path: &str,
		max_lines: usize,
		max_bytes: usize,
		cancel: CancelSignal,
	) -> Result<String> {
		if max_lines == 0 || max_bytes == 0 {
			return Ok(String::new());
		}
		let text = self
			.read_text_cancelled(path, Some(1), Some(max_lines), cancel)
			.await?;
		if text.len() <= max_bytes {
			return Ok(text);
		}
		let mut end = max_bytes;
		while end > 0 && !text.is_char_boundary(end) {
			end -= 1;
		}
		Ok(text[..end].to_owned())
	}
	/// `read_ranges` raced against `cancel`; see
	/// [`read_text_cancelled`](Workspace::read_text_cancelled).
	async fn read_ranges_cancelled(
		&self,
		path: &str,
		ranges: &[LineRange],
		cancel: CancelSignal,
	) -> Result<ReadRangesResult> {
		let mut cancel = cancel;
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut cancel) => Err(ApiError::cancelled()),
			result = self.read_ranges(path, ranges) => result,
		}
	}
	/// `read_whole` raced against `cancel`; see
	/// [`read_text_cancelled`](Workspace::read_text_cancelled).
	async fn read_whole_cancelled(&self, path: &str, cancel: CancelSignal) -> Result<BoundedFile> {
		let mut cancel = cancel;
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut cancel) => Err(ApiError::cancelled()),
			result = self.read_whole(path) => result,
		}
	}
	/// `write_text` raced against `cancel`; see
	/// [`read_text_cancelled`](Workspace::read_text_cancelled).
	async fn write_text_cancelled(
		&self,
		path: &str,
		content: &str,
		cancel: CancelSignal,
	) -> Result<()> {
		let mut cancel = cancel;
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut cancel) => Err(ApiError::cancelled()),
			result = self.write_text(path, content) => result,
		}
	}
	/// `edit_text` raced against `cancel`; see
	/// [`read_text_cancelled`](Workspace::read_text_cancelled).
	async fn edit_text_cancelled(
		&self,
		path: &str,
		old: &str,
		new: &str,
		cancel: CancelSignal,
	) -> Result<()> {
		let mut cancel = cancel;
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut cancel) => Err(ApiError::cancelled()),
			result = self.edit_text(path, old, new) => result,
		}
	}
	/// `remove_file` raced against `cancel`; see
	/// [`read_text_cancelled`](Workspace::read_text_cancelled).
	async fn remove_file_cancelled(&self, rel: &str, cancel: CancelSignal) -> Result<()> {
		let mut cancel = cancel;
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut cancel) => Err(ApiError::cancelled()),
			result = self.remove_file(rel) => result,
		}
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

	/// `external_context_files` raced against `cancel`; a cancelled
	/// walk yields no files (context files are best-effort). Hosts may
	/// override with native cooperative checks inside the walk.
	async fn external_context_files_cancelled(&self, cancel: CancelSignal) -> Vec<(String, String)> {
		let mut cancel = cancel;
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut cancel) => Vec::new(),
			files = self.external_context_files() => files,
		}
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
	pub pattern:        String,
	pub sub_path:       Option<String>,
	pub case_sensitive: bool,
	pub multiline:      bool,
	pub context:        usize,
	pub limit:          usize,
	pub skip:           usize,
	pub gitignore:      bool,
}

/// Typed result of one [`FileSearch::grep_text`] root scan. `text` is
/// the formatted match lines plus adapter trailers, empty when no
/// matches were emitted; counters mirror the trailers so tool layers
/// never parse text sentinels. `matching_files` is the number of
/// matched files observed in this root (scan stops at its limits;
/// drives engine-side global file-skip accounting across roots).
#[derive(Debug, Clone, Default)]
pub struct GrepOutput {
	pub text:               String,
	pub matches:            usize,
	pub matching_files:     usize,
	pub files_searched:     usize,
	pub skipped_unreadable: usize,
	pub oversized_files:    usize,
	pub capped_files:       usize,
	pub limit_reached:      bool,
	pub output_truncated:   bool,
}

/// Typed result of one [`FileSearch::ast_grep_text`] root scan.
/// `text` is the formatted matches plus adapter trailers, empty
/// when no matches were returned.
#[derive(Debug, Clone, Default)]
pub struct AstGrepOutput {
	pub text:               String,
	pub total_matches:      usize,
	pub matches_returned:   usize,
	pub files_searched:     usize,
	pub parse_errors:       Vec<String>,
	pub parse_errors_total: usize,
	pub limit_reached:      bool,
}

/// Typed result of one [`FileSearch::list_files`] root scan.
#[derive(Debug, Clone, Default)]
pub struct GlobOutput {
	pub paths: Vec<String>,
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
	/// first, at most `limit` entries. Whether hidden entries are included
	/// is caller-controlled via the `hidden` argument (the `glob` tool
	/// defaults it to `true`); `.gitignore` rules apply only when
	/// `gitignore` is set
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
	) -> Result<GlobOutput>;
	/// Run a regex text search over one root and return the typed
	/// output (`text` is empty when nothing matches; the tool layer
	/// synthesizes the legacy empty-result wording). No
	/// PCRE2/lookaround: the pattern is compiled with the plain
	/// `regex` crate by the adapter.
	async fn grep_text(&self, request: &GrepRequest, cancel: CancelSignal) -> Result<GrepOutput>;
	/// Run a structural AST search for `pat` under `sub_path` (the whole
	/// workspace when `None`), skipping `skip` matches and returning
	/// at most `limit` matches. Languages whose grammar is compiled
	/// out of the host build are filtered before parsing and never
	/// panic.
	async fn ast_grep_text(
		&self,
		pat: &str,
		sub_path: Option<&str>,
		skip: usize,
		limit: usize,
		cancel: CancelSignal,
	) -> Result<AstGrepOutput>;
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

/// Scheduling class of a tool (OMP TS `AgentTool.concurrency`,
/// `packages/agent/src/types.ts:780`): `Shared` tools may run alongside
/// other shared tools; `Exclusive` tools run alone, in call order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolConcurrency {
	Shared,
	Exclusive,
}

/// Live-progress sink handed to a running tool (OMP `onUpdate`; legacy
/// pi-agent `AgentContext::report_progress` channel). The Phase-2a
/// read-only tools never report progress, so the engine passes
/// [`ToolProgress::noop`]; 2b wires the buffered `tool.update` path.
#[derive(Clone)]
pub struct ToolProgress {
	callback: Option<Arc<dyn Fn(String) + Send + Sync>>,
}

impl ToolProgress {
	#[must_use]
	pub fn noop() -> Self {
		Self { callback: None }
	}

	#[must_use]
	pub fn from_callback(callback: Arc<dyn Fn(String) + Send + Sync>) -> Self {
		Self { callback: Some(callback) }
	}

	pub fn report(&self, chunk: String) {
		if let Some(callback) = &self.callback {
			callback(chunk);
		}
	}

	/// The raw shell-progress callback, if this sink carries one (the
	/// engine wires it only for live top-level calls; nested calls keep
	/// the buffered path via a noop sink).
	#[must_use]
	pub fn callback(&self) -> Option<ShellProgressCallback> {
		self.callback.clone()
	}
}

impl Default for ToolProgress {
	fn default() -> Self {
		Self::noop()
	}
}

impl std::fmt::Debug for ToolProgress {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("ToolProgress")
			.field("callback", &self.callback.as_ref().map(|_| "<callback>"))
			.finish()
	}
}

/// Per-call size caps for one tool invocation: `max_output_bytes`
/// bounds the result text a tool may return, `max_text_bytes`
/// bounds its textual arguments. Carried as one value so a prepared
/// call and its execution context cannot disagree on the caps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolLimits {
	pub max_output_bytes:    usize,
	pub max_text_bytes:      usize,
	/// Default bash timeout when the call omits `timeout`.
	pub bash_timeout_secs:   u64,
	/// Default eval timeout when the call omits `timeout`.
	pub eval_timeout_secs:   u64,
	/// Max hits one memory recall returns.
	pub memory_recall_limit: usize,
}

impl ToolLimits {
	#[must_use]
	pub const fn new(max_output_bytes: usize, max_text_bytes: usize) -> Self {
		Self {
			max_output_bytes,
			max_text_bytes,
			bash_timeout_secs: 300,
			eval_timeout_secs: 30,
			memory_recall_limit: 20,
		}
	}
}

/// Invocation context for one tool call: the ports a tool may use, its
/// cancellation signal, and nesting state. Phase 2b adds the mutating
/// tools' ports (`shell`, `ask`, `web_search`), the shared session
/// tool state (`todo_state`, `staging_store` — the actor owns the
/// single `Arc` for each and clones it into every context), and the
/// nested invocation seam (`invoker`, `depth`, `parent_call_id` — the
/// live approval fallback — and `cancel_slot`, kept for C1b-2). All
/// fields are owned `Arc`s, so the lifetime is a phantom tie to the
/// executing future. [`ToolContext::new`] fills unavailable defaults;
/// the engine overrides every field per call.
#[derive(Clone)]
pub struct ToolContext<'a> {
	pub workspace: Arc<dyn Workspace>,
	pub file_search: Arc<dyn FileSearch>,
	pub shell: Arc<dyn Shell>,
	pub ask: Arc<dyn AskPort>,
	pub web_search: Arc<dyn WebSearchPort>,
	pub web_fetch: Arc<dyn WebFetchPort>,
	pub memory: Arc<dyn MemoryPort>,
	/// Host embedding seam for Stage-2 reranking (`web_fetch`); the
	/// default [`UnavailableEmbeddingPort`] keeps the BM25-only result.
	pub embeddings: Arc<dyn EmbeddingPort>,
	pub eval_kernel: Option<Arc<dyn EvalKernelPort>>,
	/// Session-scoped read-side snapshot store (hashline `seen_lines`
	/// provenance; owned by the actor, cleared on rewind, byte cap from
	/// `EngineConfig::snapshot_cap_bytes`).
	pub snapshots: Arc<SnapshotStore>,
	/// Workspace-rooted git seam (default [`UnavailableGitPort`]); the
	/// actor clones the bundle's port into every context.
	pub git: Arc<dyn GitPort>,
	/// Cross-session journal search/export seam (default
	/// [`UnavailableSessionSearchPort`]); the actor clones the bundle's
	/// port into every context like `git`.
	pub session_search: Arc<dyn SessionSearchPort>,
	/// Session-scoped spilled-output store (`artifact://<id>`); default
	/// [`UnavailableArtifactStore`].
	pub artifact_store: Arc<dyn ArtifactStore>,
	/// Host MCP client seam (ATT-45 8.2/8.3); default
	/// [`UnavailableMcpPort`] (no servers, mutations unavailable).
	/// The actor clones the bundle's port into every context like
	/// `session_search`; dynamic `mcp__*` tools call through it.
	pub mcp: Arc<dyn McpPort>,
	/// Scheme-keyed internal URL router consulted by `read` before any
	/// filesystem probe; default empty (unknown schemes are protocol errors).
	pub internal_urls: Arc<InternalUrlRouter>,
	pub todo_state: Arc<std::sync::Mutex<Vec<crate::todo::TodoPhase>>>,
	/// Staged ast_edit preview batches awaiting `write xd://resolve` /
	/// `xd://reject` (D7 [`crate::tools::StagingStore`]: cap 4,
	/// generation-guarded, cleared on rewind alongside the hashline
	/// registers below).
	pub staging_store: Arc<crate::tools::StagingStore>,
	/// Per-session hashline clipboard registers (`CUT … @name` →
	/// `PUT … @name` across calls; actor-owned like `staging_store`,
	/// cleared on `session.rewind` alongside it).
	pub hashline_registers: Arc<std::sync::Mutex<std::collections::BTreeMap<String, Vec<String>>>>,
	/// Consecutive hashline failure counter shared with the actor;
	/// reset on success, model switch, and file-restoring rewind.
	pub hashline_failures: Arc<std::sync::atomic::AtomicUsize>,
	pub edit_settings: crate::edit_core::EditSettings,
	pub session_id: String,
	/// Model id of the turn that built this context (empty when
	/// unknown); `task` passes it to subagents as their fallback model.
	pub model: String,
	/// Thinking level of the current parent turn/step (inherited by
	/// Reviewer subagents at the same model).
	pub thinking_level: Option<String>,
	/// Effective `max_steps` of the owning session (invalid/unknown
	/// sessions leave `None`); `task` forwards it as the parent cap so
	/// nested spawns never exceed the invoking session's own budget.
	pub session_max_steps: Option<usize>,
	/// Canonical workspace id of the owning session (bundle
	/// `workspace_id` or stored header workspace), used by `task` to
	/// create child sessions in the parent's workspace.
	pub workspace_name: String,
	/// External-content taint of the owning session at context
	/// build time (ATT-45 7.3): true once any `web_fetch` /
	/// `web_search` / MCP result is journaled in this session.
	/// `retain` / `memory_edit` read it (with
	/// `allow_from_external_content`) to gate memory writes.
	pub external_content_tainted: bool,
	/// Live `memory.allow_from_external_content` snapshot for this
	/// call (the key is `Live`-scoped, read per context build).
	pub allow_from_external_content: bool,
	pub call_id: Option<String>,
	pub cancel_slot: Option<Arc<std::sync::Mutex<Option<tokio::sync::watch::Sender<bool>>>>>,
	pub cancel: CancelSignal,
	pub progress: ToolProgress,
	pub invoker: Arc<dyn ToolInvoker>,
	pub depth: u32,
	pub parent_call_id: Option<String>,
	pub limits: ToolLimits,
	_marker: PhantomData<&'a ()>,
}

impl<'a> ToolContext<'a> {
	pub fn new(
		workspace: Arc<dyn Workspace>,
		file_search: Arc<dyn FileSearch>,
		cancel: CancelSignal,
		limits: ToolLimits,
	) -> Self {
		Self {
			workspace,
			file_search,
			shell: Arc::new(UnavailableShell),
			ask: Arc::new(UnavailableAskPort),
			web_search: Arc::new(UnavailableWebSearchPort),
			web_fetch: Arc::new(UnavailableWebFetchPort),
			memory: Arc::new(UnavailableMemoryPort),
			embeddings: Arc::new(UnavailableEmbeddingPort),
			eval_kernel: None,
			snapshots: Arc::new(SnapshotStore::with_capacity(DEFAULT_SNAPSHOT_CAP_BYTES)),
			git: Arc::new(UnavailableGitPort),
			session_search: Arc::new(UnavailableSessionSearchPort),
			artifact_store: Arc::new(UnavailableArtifactStore),
			mcp: Arc::new(UnavailableMcpPort),
			internal_urls: Arc::new(InternalUrlRouter::new()),
			todo_state: Arc::new(std::sync::Mutex::new(Vec::new())),
			staging_store: Arc::new(crate::tools::StagingStore::new()),
			hashline_registers: Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new())),
			hashline_failures: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
			edit_settings: crate::edit_core::EditSettings::default(),
			session_id: String::new(),
			model: String::new(),
			thinking_level: None,
			session_max_steps: None,
			workspace_name: String::new(),
			external_content_tainted: false,
			allow_from_external_content: false,
			call_id: None,
			cancel_slot: None,
			cancel,
			progress: ToolProgress::noop(),
			invoker: Arc::new(NoopToolInvoker),
			depth: 0,
			parent_call_id: None,
			limits,
			_marker: PhantomData,
		}
	}

	/// Sets the current turn's model id on this context.
	#[must_use]
	pub fn with_model(mut self, model: impl Into<String>) -> Self {
		self.model = model.into();
		self
	}
}

/// Maximum `xd://` nesting depth: a tool at this depth may not invoke
/// another tool (the engine's `ActorToolInvoker` enforces it).
pub const MAX_NESTED_DEPTH: u32 = 8;

/// Default shell for contexts built without a host shell.
pub struct UnavailableShell;

#[async_trait]
impl Shell for UnavailableShell {
	async fn exec(
		&self,
		_command: &str,
		_timeout: Option<std::time::Duration>,
		_cancel: CancelSignal,
	) -> Result<ShellOutput> {
		Err(ApiError::new(ErrorCode::Unavailable, "shell is not configured in this host"))
	}
}

/// Nested tool invocation seam: a running tool invokes another tool
/// through the engine, depth-bounded by [`MAX_NESTED_DEPTH`]. The
/// engine's implementation validates+executes directly: policy and
/// approval run again on the nested call itself (no outer-approval
/// shortcut is recorded on the child context).
/// Boxed futures (`Pin<Box<dyn Future>>`) keep this trait object-safe
/// for `Arc<dyn ToolInvoker>` dispatch, unlike the `async_trait` ports
/// below which never need trait-object storage.
pub trait ToolInvoker: Send + Sync {
	fn invoke<'a>(
		&'a self,
		name: &'a str,
		args: Value,
		ctx: ToolContext<'a>,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>>;
}

/// Default invoker for contexts built without an engine: nested
/// dispatch is unavailable rather than silently dropped.
pub struct NoopToolInvoker;

impl ToolInvoker for NoopToolInvoker {
	fn invoke<'a>(
		&'a self,
		name: &'a str,
		_args: Value,
		_ctx: ToolContext<'a>,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move { Err(api_error_unavailable_nested(name)) })
	}
}

fn api_error_unavailable_nested(name: &str) -> ApiError {
	ApiError::new(
		ErrorCode::Unavailable,
		format!("nested tool invocation is not available in this host (xd://{name})"),
	)
}

/// Result of one tool execution, journaled as the call's tool result.
/// Moved from `engine.rs` (ports-side, like the legacy registry) so tool
/// implementations and the engine share one shape.
#[derive(Debug, Clone)]
pub struct ToolExecution {
	pub ok:                  bool,
	pub content:             Option<String>,
	pub error:               Option<ApiError>,
	pub truncated:           bool,
	/// External-content taint marker (ATT-45 7.3): set by
	/// `web_fetch` / `web_search` (and future MCP tools via
	/// [`Self::with_external_content`]) on successful outputs. The
	/// journal fold copies it onto `ToolResultData` verbatim.
	pub external_content:    bool,
	pub edit_context_before: Option<String>,
	pub edit_context_after:  Option<String>,
	pub details:             Option<Value>,
	/// Engine-measured `tool.execute` duration in ms, stamped by the
	/// engine after execution; tools leave it `None`. Results that
	/// never dispatched keep `None`; Err paths record dispatch elapsed
	/// (~0 when cancellation lands before dispatch).
	pub duration_ms:         Option<u64>,
	/// Child model usage a composed tool (subagent `task`) folds into
	/// the parent turn's usage accumulator; never journaled on the
	/// tool result itself.
	pub usage:               Option<ModelUsage>,
}

impl ToolExecution {
	#[must_use]
	pub fn success(content: String, truncated: bool) -> Self {
		Self {
			ok: true,
			content: Some(content),
			error: None,
			truncated,
			external_content: false,
			edit_context_before: None,
			edit_context_after: None,
			details: None,
			duration_ms: None,
			usage: None,
		}
	}

	/// Marks (or clears) this execution as carrying external
	/// content. The public builder future MCP tool executors use so
	/// their outputs taint the session exactly like `web_fetch` /
	/// `web_search` results do.
	#[must_use]
	pub fn with_external_content(mut self, external_content: bool) -> Self {
		self.external_content = external_content;
		self
	}

	#[must_use]
	pub fn with_edit_context(mut self, before: Option<String>, after: Option<String>) -> Self {
		self.edit_context_before = before;
		self.edit_context_after = after;
		self
	}

	#[must_use]
	pub fn with_details(mut self, details: Option<Value>) -> Self {
		self.details = details;
		self
	}

	#[must_use]
	pub fn with_usage(mut self, usage: Option<ModelUsage>) -> Self {
		self.usage = usage;
		self
	}

	#[must_use]
	pub const fn failed(error: ApiError) -> Self {
		Self {
			ok:                  false,
			content:             None,
			error:               Some(error),
			truncated:           false,
			external_content:    false,
			edit_context_before: None,
			edit_context_after:  None,
			duration_ms:         None,
			details:             None,
			usage:               None,
		}
	}
}

/// Neutral tool contract (legacy `crates/pi-agent/src/tool.rs` `Tool`
/// trait; OMP `AgentTool`, `packages/agent/src/types.ts:762-810`):
/// name/description/schema advertised to the model, a concurrency
/// class for scheduling, argument validation (same messages the engine's
/// `validate_tool_arguments` produced for migrated tools), and boxed-future
/// execution so `Arc<dyn Tool>` stays object-safe without `async_trait`.
/// Unlike the `async_trait` ports this trait is stored as
/// `Arc<dyn Tool>`, so execution stays a boxed future.
pub trait Tool: Send + Sync {
	fn name(&self) -> &str;
	fn description(&self) -> &str;
	fn schema(&self) -> Value;
	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Exclusive
	}
	/// One-line, uncapped summary of one call's arguments for journal /
	/// approval display (`args::summarize_tool` applies the cap).
	/// Default is the bare tool name; each tool overrides with its own
	/// argument shape so callers never switch on tool names.
	fn summarize(&self, _args: &Value) -> String {
		self.name().to_string()
	}

	/// L3 stream-rule projection of one call's arguments: the
	/// `matcher_digest` stream rules compare against, if the tool
	/// has a single canonical text payload (`write` content). Default
	/// none; text-producing tools override.
	fn matcher_digest(&self, _args: &Value) -> Option<String> {
		None
	}

	/// L3 stream-rule projection entries for one call's arguments
	/// (each entry compared for equality against rule entries).
	/// Default empty; tools with several text payloads (`edit`
	/// batch news) override to list them.
	fn matcher_entries(&self, _args: &Value) -> Vec<String> {
		Vec::new()
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()>;

	/// Parse and validate `args` once, returning a typed payload that
	/// travels with [`ValidatedCall`] so execution and policy evaluation
	/// do not re-parse raw `Value` JSON. Default wraps the raw `Value`.
	fn prepare(&self, args: &Value, max_text_bytes: usize) -> Result<ParsedArgs> {
		self.validate(args, max_text_bytes)?;
		Ok(ParsedArgs::Raw(args.clone()))
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>>;

	/// Execute from a pre-validated [`ParsedArgs`]. Default forwards
	/// the raw JSON value; tools returning typed [`ParsedArgs`] override
	/// this to consume the parsed form directly.
	fn execute_parsed<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		parsed: ParsedArgs,
		raw_args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		let _ = parsed;
		self.execute(ctx, raw_args)
	}

	/// Model-facing definition derived from this tool's schema.
	fn definition(&self) -> crate::domain::ToolDefinition {
		crate::domain::ToolDefinition {
			name:        self.name().to_string(),
			description: self.description().to_string(),
			parameters:  self.schema(),
		}
	}
}

/// Typed, already-validated argument payload carried inside [`ValidatedCall`].
#[derive(Debug, Clone)]
pub enum ParsedArgs {
	Bash {
		command:           String,
		cwd:               Option<String>,
		requested_timeout: Option<usize>,
	},
	Eval {
		code:       String,
		timeout_ms: u64,
		reset:      bool,
	},
	Write {
		path:        String,
		content:     String,
		device_name: Option<String>,
	},
	EditReplace {
		path:     String,
		entries:  Vec<(String, String)>,
		is_batch: bool,
	},
	EditHashline {
		input: String,
		path:  Option<String>,
	},
	ApplyPatch {
		patch: String,
	},
	AstEdit {
		ops:   Vec<(String, String)>,
		paths: Vec<String>,
	},
	Ask {
		questions: Vec<crate::domain::AskQuestion>,
	},
	Read {
		targets:   Vec<crate::tools::ReadParsedTarget>,
		summarize: bool,
	},
	Raw(Value),
}

/// One tool call that has passed validation exactly once (object
/// shape, registry lookup, and the tool's own `prepare` — see
/// `crate::tools::prepare_call`): the resolved tool, its
/// concurrency class, the caps it was validated under, its typed
/// parsed arguments, and raw JSON travel together so dispatch and
/// policy never re-parse or re-resolve by name.
pub struct ValidatedCall {
	tool:        Arc<dyn Tool>,
	name:        String,
	arguments:   Value,
	parsed:      ParsedArgs,
	limits:      ToolLimits,
	concurrency: ToolConcurrency,
}

impl ValidatedCall {
	pub(crate) fn new(
		tool: Arc<dyn Tool>,
		arguments: Value,
		parsed: ParsedArgs,
		limits: ToolLimits,
	) -> Self {
		let name = tool.name().to_string();
		let concurrency = tool.concurrency();
		Self { tool, name, arguments, parsed, limits, concurrency }
	}

	#[must_use]
	pub fn name(&self) -> &str {
		&self.name
	}

	#[must_use]
	pub fn arguments(&self) -> &Value {
		&self.arguments
	}

	#[must_use]
	pub fn parsed(&self) -> &ParsedArgs {
		&self.parsed
	}

	#[must_use]
	pub fn limits(&self) -> ToolLimits {
		self.limits
	}

	#[must_use]
	pub fn concurrency(&self) -> ToolConcurrency {
		self.concurrency
	}

	pub fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		self
			.tool
			.execute_parsed(ctx, self.parsed.clone(), self.arguments.clone())
	}
}

/// Registry of migrated tools (legacy registry lives ports-side). The
/// engine looks tools up by name for validation, concurrency class and
/// execution; unmigrated tools keep their engine-side paths.
pub struct ToolRegistry {
	tools: Vec<Arc<dyn Tool>>,
}

/// Cheap clone: shares the same `Arc<dyn Tool>` instances (tools are
/// stateless; per-call state arrives via `ToolContext`), so hosts can
/// derive an MCP-enriched copy without rebuilding builtins.
impl Clone for ToolRegistry {
	fn clone(&self) -> Self {
		Self { tools: self.tools.clone() }
	}
}

impl ToolRegistry {
	/// Builds a registry keyed by tool name: later duplicates are
	/// dropped (first registration wins), so `by_name` is unambiguous.
	pub fn new(mut tools: Vec<Arc<dyn Tool>>) -> Self {
		let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
		tools.retain(|tool| seen.insert(tool.name().to_string()));
		Self { tools }
	}

	#[must_use]
	pub fn by_name(&self, name: &str) -> Option<Arc<dyn Tool>> {
		self
			.tools
			.iter()
			.find(|tool| tool.name() == name)
			.map(Arc::clone)
	}

	/// Model-facing definitions derived from each tool's schema, in
	/// registration order.
	#[must_use]
	pub fn definitions(&self) -> Vec<crate::domain::ToolDefinition> {
		self.tools.iter().map(|tool| tool.definition()).collect()
	}

	/// Appends `tool` when its name is not already registered (first
	/// registration wins, matching [`ToolRegistry::new`]). Hosts use
	/// this to add actor-local tools without rebuilding the shared
	/// default registry.
	pub fn with_tool(mut self, tool: Arc<dyn Tool>) -> Self {
		if self.by_name(tool.name()).is_none() {
			self.tools.push(tool);
		}
		self
	}

	/// Fail-closed named subset: every name must resolve in this
	/// registry, in the caller's order; duplicates collapse via
	/// [`ToolRegistry::new`]. Unknown names are an error, never a
	/// silently widened registry.
	pub fn subset(&self, allowed: &[&str]) -> Result<ToolRegistry> {
		let mut tools = Vec::with_capacity(allowed.len());
		for name in allowed {
			match self.by_name(name) {
				Some(tool) => tools.push(tool),
				None => {
					return Err(ApiError::invalid_request(format!(
						"unknown tool in registry subset: {name}"
					)));
				},
			}
		}
		Ok(Self::new(tools))
	}
}

/// Tool definitions for one specific (possibly subset) registry;
/// contrast [`tool_definitions`] over the shared registry.
#[must_use]
pub fn tool_definitions_for(registry: &ToolRegistry) -> Vec<crate::domain::ToolDefinition> {
	registry.definitions()
}

/// One file an `ast_edit` preview would rewrite, with the hash of the bytes
/// read at preview time (legacy byte-compare gate,
/// crates/pi-agent/src/tools/ast_edit.rs:1-16) and the prepared output.
/// The engine stages these in-session; applying re-reads the file and
/// compares hashes before writing anything.
#[derive(Debug, Clone)]
pub struct AstEditFilePreview {
	pub path:         String,
	pub before_hash:  u64,
	pub before:       String,
	pub after:        String,
	pub replacements: u32,
}

/// Result of a dry-run `ast_edit` preview (OMP TS `ast-edit.ts` dry-run;
/// legacy `compute_edits` in crates/pi-agent/src/tools/ast_edit.rs:511).
#[derive(Debug, Clone, Default)]
pub struct AstEditPreview {
	pub files:          Vec<AstEditFilePreview>,
	pub files_searched: usize,
	pub parse_errors:   Vec<String>,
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

/// Host shell result. `cancelled` is set only when the host aborted
/// a running command (user cancel), in which case `stdout`/`stderr`
/// hold the drained partial output, `exit_code` is `None`, and
/// `timed_out` is `false`; callers surface it as a cancelled
/// failure carrying that partial output instead of dropping it.
#[derive(Debug, Clone)]
pub struct ShellOutput {
	pub stdout:    String,
	pub stderr:    String,
	pub exit_code: Option<i32>,
	pub truncated: bool,
	pub timed_out: bool,
	pub cancelled: bool,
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
	/// the command still runs. `cwd` is the typed `bash` working
	/// directory (absolute, or relative to the host workspace root);
	/// a host overriding this method MUST validate it against its
	/// workspace root before running and keep the command scoped to
	/// it (the Android adapter resolves it via
	/// `ContainedRoot::resolve_cwd`; escapes are rejected, never
	/// clamped). The default keeps every existing port working by
	/// ignoring `cwd` and the callback (buffered exec, no live
	/// updates); hosts whose shell streams — the Android adapter over
	/// `pi-shell` — override it.
	async fn exec_with_progress(
		&self,
		command: &str,
		cwd: Option<&str>,
		timeout: Option<std::time::Duration>,
		cancel: CancelSignal,
		on_progress: Option<ShellProgressCallback>,
	) -> Result<ShellOutput> {
		let _ = (cwd, on_progress);
		self.exec(command, timeout, cancel).await
	}
	/// One-shot isolated exec (project hooks): runs `command` in a fresh,
	/// non-persistent shell rooted at `cwd` (the workspace root) with the
	/// host's base shell environment plus `env` entries for the whole
	/// command (so `cmd1 && cmd2` both see them). Isolates hook execution
	/// from the model's persistent shell session (`cd`, exported
	/// variables, functions) in both directions. The default keeps every
	/// existing test double compiling by delegating to [`exec`](Shell::exec).
	async fn exec_isolated(
		&self,
		command: &str,
		_cwd: Option<&str>,
		_env: &[(String, String)],
		timeout: Option<std::time::Duration>,
		cancel: CancelSignal,
	) -> Result<ShellOutput> {
		self.exec(command, timeout, cancel).await
	}
	/// Host-resolved absolute `python3` for `eval` cells, pinned at host
	/// construction from the *host process* environment (never probed
	/// through the model-mutable shared shell, whose cwd/functions/PATH
	/// exports the model controls). `None` keeps the legacy bare
	/// `python3` lookup (callers use `command python3`, which bypasses
	/// shell functions but not PATH at exec time).
	fn python3_path(&self) -> Option<&Path> {
		None
	}
}
/// One Python cell for a host-managed eval kernel (the Android host's
/// extracted `pi-agent` kernel). `session_id` keys retained kernels in
/// session mode; hosts in per-call mode may ignore it beyond diagnostics.
/// `timeout_ms == 0` disables the cell deadline.
#[derive(Debug, Clone)]
pub struct EvalKernelRequest {
	pub code:             String,
	pub session_id:       String,
	pub reset:            bool,
	pub timeout_ms:       u64,
	pub cwd:              PathBuf,
	pub max_output_bytes: usize,
	pub cancel:           CancelSignal,
}

/// Settled kernel cell: combined stdout/stderr text plus the exit shape
/// the shell eval path already reports (`exit_code`/`timed_out`/`truncated`).
/// `persistent` marks a retained (session-mode) kernel. `cancelled` marks
/// a user-cancelled cell: `exit_code` is `None` and `output` holds the
/// partial output collected before cancellation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalKernelOutcome {
	pub output:     String,
	pub exit_code:  Option<i32>,
	pub timed_out:  bool,
	pub cancelled:  bool,
	pub truncated:  bool,
	pub persistent: bool,
}

/// Host Python kernel for the `eval` tool. Implementations return
/// `ErrorCode::NotFound` when no interpreter is resolved, which the eval
/// tool treats as "fall back to the legacy shell path".
#[async_trait]
pub trait EvalKernelPort: Send + Sync {
	async fn eval_python(&self, request: EvalKernelRequest) -> Result<EvalKernelOutcome>;

	/// Drop any kernel retained for `session_id` (best-effort; called on
	/// session delete). Default: retain nothing.
	async fn dispose_session(&self, _session_id: &str) {}

	/// Host shutdown: drop every retained kernel (all sessions).
	/// Default: retain nothing.
	async fn dispose_all(&self) {}
}

/// HEAD resolution: engine mirror of `pi-vcs`'s `HeadState`.
/// Distinguishes symbolic-ref HEAD (born or unborn) from detached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadState {
	/// HEAD is a symbolic ref.
	Ref {
		/// Full ref name (`refs/heads/main`).
		ref_name: String,
		/// Short branch name under `refs/heads/`; `None` outside it.
		branch:   Option<String>,
		/// Commit the ref points at; `None` for an unborn branch.
		commit:   Option<String>,
	},
	/// HEAD points directly at a commit; `None` when unreadable.
	Detached {
		/// The commit SHA; `None` when HEAD is unreadable/empty.
		commit: Option<String>,
	},
}

impl HeadState {
	/// Commit SHA HEAD ultimately resolves to, when born.
	pub fn commit(&self) -> Option<&str> {
		match self {
			HeadState::Ref { commit, .. } => commit.as_deref(),
			HeadState::Detached { commit } => commit.as_deref(),
		}
	}
}

/// Resolved repository metadata for a workspace checkout. Plain engine
/// mirror of `pi-vcs`'s `GitRepoInfo`: no git library types cross the
/// [`GitPort`] seam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoInfo {
	/// Checkout root: directory containing the `.git` entry.
	pub root:           PathBuf,
	/// The `.git` entry (directory or linked-worktree pointer file).
	pub git_entry_path: PathBuf,
	/// Resolved git directory (worktree-private for linked worktrees).
	pub git_dir:        PathBuf,
	/// Shared common directory (equals `git_dir` for primary checkouts).
	pub common_dir:     PathBuf,
	/// Path of the `HEAD` file inside `git_dir`.
	pub head_path:      PathBuf,
	/// HEAD resolution state (ref/unborn/detached disambiguated).
	pub head_state:     HeadState,
	/// Whether refs use reftable storage (`extensions.refStorage`).
	pub is_reftable:    bool,
}

/// Working-tree summary returned by [`GitPort::status`], files split by
/// area (staged / unstaged / untracked) with counts mirroring lengths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoStatus {
	pub staged:          u32,
	pub unstaged:        u32,
	pub untracked:       u32,
	pub staged_files:    Vec<String>,
	pub unstaged_files:  Vec<String>,
	pub untracked_files: Vec<String>,
}

/// Request for [`GitPort::diff`]: optional revision range, optional path
/// scope, and whether staged (index vs HEAD) changes are requested.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitDiffRequest {
	pub base:             Option<String>,
	pub head:             Option<String>,
	pub staged:           bool,
	pub paths:            Vec<String>,
	pub context:          Option<u32>,
	/// Stop rendering once the patch exceeds this many bytes. Bounds
	/// materialization at the port, not just the caller's copy.
	pub max_output_bytes: Option<usize>,
}

/// Request for [`GitPort::log`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitLogRequest {
	pub limit: usize,
	pub path:  Option<String>,
}

impl Default for GitLogRequest {
	fn default() -> Self {
		Self { limit: 20, path: None }
	}
}

/// One commit row returned by [`GitPort::log`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommit {
	pub sha:          String,
	pub parents:      Vec<String>,
	pub author_name:  String,
	pub author_email: String,
	pub message:      String,
}

/// Private rewind checkpoint reference for one session turn:
/// `refs/aragent/checkpoints/<session_id>/<turn_seq>` (never `HEAD` or
/// the index).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointRef {
	pub session_id: String,
	pub turn_seq:   u64,
}

impl CheckpointRef {
	#[must_use]
	pub fn new(session_id: impl Into<String>, turn_seq: u64) -> Self {
		Self { session_id: session_id.into(), turn_seq }
	}

	#[must_use]
	pub fn ref_name(&self) -> String {
		format!("refs/aragent/checkpoints/{}/{}", self.session_id, self.turn_seq)
	}
}

fn git_unavailable<T>() -> Result<T> {
	Err(ApiError::new(ErrorCode::Unavailable, "git is not configured in this host"))
}

/// One `session_search` hit: the journal event whose extracted text
/// contained the query, with a bounded snippet around the match.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionHit {
	pub session_id: String,
	pub seq:        u64,
	pub ts:         u64,
	/// Journal kind wire name (`user.message`, `assistant.message`, …).
	pub kind:       String,
	pub snippet:    String,
}

/// Output shape for a `session_export` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionExportFormat {
	Markdown,
	Jsonl,
}

/// Host seam behind the `session_search` / `session_export` tools:
/// streaming access to every session journal on disk (the host owns
/// the journal files; the engine only sees hits and rendered text).
#[async_trait]
pub trait SessionSearchPort: Send + Sync {
	/// Streaming substring search across journals; implementations stop
	/// at `limit` hits and honour `cancel` between lines. Recent
	/// sessions are searched first.
	async fn search(
		&self,
		query: &str,
		limit: usize,
		cancel: CancelSignal,
	) -> Result<Vec<SessionHit>>;
	/// Render one session journal as Markdown or JSONL event lines.
	/// Both forms are secret-redacted by the tool on the export path
	/// (Markdown whole-text, JSONL structurally per line), so
	/// implementations may return raw journal lines.
	async fn export(
		&self,
		session_id: &str,
		format: SessionExportFormat,
		cancel: CancelSignal,
	) -> Result<String>;
}

/// Default session-search seam for hosts without a journal store.
pub struct UnavailableSessionSearchPort;

#[async_trait]
impl SessionSearchPort for UnavailableSessionSearchPort {
	async fn search(
		&self,
		_query: &str,
		_limit: usize,
		_cancel: CancelSignal,
	) -> Result<Vec<SessionHit>> {
		Err(ApiError::new(ErrorCode::Unavailable, "session search is not configured in this host"))
	}

	async fn export(
		&self,
		_session_id: &str,
		_format: SessionExportFormat,
		_cancel: CancelSignal,
	) -> Result<String> {
		Err(ApiError::new(ErrorCode::Unavailable, "session export is not configured in this host"))
	}
}

/// File universe selected by a `find` call's `git_scope`
/// (`tracked`, `changed`, `staged`, `diff:<rev>`, `recent:<N>`; the
/// default `all` scope needs no git query and stays walker-only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitFileScope {
	/// Paths present in the index (`git ls-files`).
	Tracked,
	/// Staged + unstaged + untracked working-tree paths.
	Changed,
	/// Index-vs-HEAD paths (`git diff --cached`).
	Staged,
	/// Paths changed between `rev` and the working tree (`git diff <rev>`).
	Diff { rev: String },
	/// Paths touched by the last `count` commits.
	Recent { count: usize },
}

/// Checkpoint-vs-worktree rewind preview returned by
/// [`GitPort::checkpoint_preview`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckpointPreview {
	/// Unified diff, bounded to the rewind preview byte cap.
	pub diff:                 String,
	/// Whether `diff` was cut at the preview byte cap.
	pub truncated:            bool,
	/// Nested repositories skipped by the checkpoint capture (these
	/// directories are never snapshotted or restored).
	pub skipped_nested_repos: Vec<String>,
}

/// Engine-facing git seam rooted at one workspace. Hosts implement it
/// over `pi-vcs`/gix; every value crossing the seam is a plain engine
/// type (no gix types in the engine).
#[async_trait]
pub trait GitPort: Send + Sync {
	/// Repository metadata for the workspace root, or `Ok(None)` when
	/// the workspace is not inside a git checkout.
	async fn repo_info(&self) -> Result<Option<RepoInfo>>;
	/// Working-tree status summary.
	async fn status(&self) -> Result<RepoStatus>;
	/// Unified diff text for the requested range/scope.
	async fn diff(&self, request: &GitDiffRequest) -> Result<String>;
	/// Recent commit rows.
	async fn log(&self, request: &GitLogRequest) -> Result<Vec<GitCommit>>;
	/// Raw blob bytes at `rev:path`.
	async fn read_blob(&self, rev: &str, path: &str) -> Result<Vec<u8>>;
	/// Tracked files plus current changed/untracked files (relative paths).
	async fn tracked_and_changed_files(&self) -> Result<Vec<String>>;
	/// Files selected by one [`GitFileScope`] (relative paths). Default
	/// reports [`ErrorCode::Unavailable`], so hosts without scoped git
	/// keep compiling unchanged.
	async fn files_for_scope(&self, _scope: &GitFileScope) -> Result<Vec<String>> {
		git_unavailable()
	}
	/// Write the current worktree tree into the private checkpoint ref
	/// without touching `HEAD` or the index.
	async fn create_checkpoint(&self, checkpoint: &CheckpointRef) -> Result<()>;
	/// Restore the worktree to a previously created checkpoint.
	async fn restore_checkpoint(&self, checkpoint: &CheckpointRef) -> Result<()>;
	/// Preview the file changes restoring `checkpoint` would apply.
	/// Default: bounded diff against the checkpoint ref name with no
	/// nested-repository report, so hosts without a shadow store keep
	/// working unchanged.
	async fn checkpoint_preview(&self, checkpoint: &CheckpointRef) -> Result<CheckpointPreview> {
		let request = GitDiffRequest {
			base:             Some(checkpoint.ref_name()),
			head:             None,
			staged:           false,
			paths:            Vec::new(),
			context:          None,
			max_output_bytes: Some(crate::protocol::REWIND_PREVIEW_MAX_BYTES + 4),
		};
		let raw = self.diff(&request).await?;
		let (diff, truncated) = crate::protocol::truncate_rewind_preview(&raw);
		Ok(CheckpointPreview { diff, truncated, skipped_nested_repos: Vec::new() })
	}
	/// Current tree hash for the session checkout, used by repeat-call
	/// detection to tell whether a repeated tool call changed the tree.
	/// Default reports [`ErrorCode::UnsupportedCapability`], so hosts
	/// without a write-tree backend keep compiling unchanged.
	async fn write_tree(&self, _session_id: &str) -> Result<String> {
		Err(ApiError::new(
			ErrorCode::UnsupportedCapability,
			"git write_tree is not supported by this host",
		))
	}
	/// Drop any checkpoint refs retained for `session_id` (best-effort;
	/// called on session delete). Default: retain nothing.
	async fn dispose_session(&self, _session_id: &str) {}
}

/// Default git port for hosts without a git backend: every call reports
/// [`ErrorCode::Unavailable`].
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableGitPort;

#[async_trait]
impl GitPort for UnavailableGitPort {
	async fn repo_info(&self) -> Result<Option<RepoInfo>> {
		git_unavailable()
	}

	async fn status(&self) -> Result<RepoStatus> {
		git_unavailable()
	}

	async fn diff(&self, _request: &GitDiffRequest) -> Result<String> {
		git_unavailable()
	}

	async fn log(&self, _request: &GitLogRequest) -> Result<Vec<GitCommit>> {
		git_unavailable()
	}

	async fn read_blob(&self, _rev: &str, _path: &str) -> Result<Vec<u8>> {
		git_unavailable()
	}

	async fn tracked_and_changed_files(&self) -> Result<Vec<String>> {
		git_unavailable()
	}

	async fn create_checkpoint(&self, _checkpoint: &CheckpointRef) -> Result<()> {
		git_unavailable()
	}

	async fn restore_checkpoint(&self, _checkpoint: &CheckpointRef) -> Result<()> {
		git_unavailable()
	}
}

/// Everything one workspace needs to run a session actor: the canonical
/// `workspace_id` written into the session header, plus the host ports
/// rooted at that workspace. `eval_kernel` and `git` are per-workspace
/// so a session switch also switches the kernel (and its user-context
/// paths) and repository seam, not just the file/shell ports.
/// Full-content cap for one artifact read: larger artifacts stay addressable
/// through bounded line ranges (`artifact://<id>:1-3000`).
pub const MAX_INLINE_ARTIFACT_BYTES: u64 = 8 * 1024 * 1024;

/// Metadata recorded with one spilled artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactMeta {
	pub content_type: String,
	/// When true the host must never evict this artifact under storage
	/// pressure (the engine pins artifacts that active context references).
	pub pin:          bool,
}

impl Default for ArtifactMeta {
	fn default() -> Self {
		Self { content_type: "text/plain".to_string(), pin: false }
	}
}

impl ArtifactMeta {
	#[must_use]
	pub fn text() -> Self {
		Self::default()
	}
}

/// Reference returned by [`ArtifactStore::put`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRef {
	pub id:           String,
	pub size:         u64,
	pub content_type: String,
}

/// Metadata for one resolved artifact. Carries no host path: identity is the
/// per-session numeric id, never a filesystem location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedArtifact {
	pub id:           String,
	pub size:         u64,
	pub content_type: String,
	pub immutable:    bool,
}

fn artifact_unavailable<T>() -> Result<T> {
	Err(ApiError::new(ErrorCode::Unavailable, "artifact store is not configured in this host"))
}

/// Session-scoped store for spilled tool output (`artifact://<id>`): immutable
/// text artifacts with numeric ids, bounded line-range reads, and an 8 MiB
/// full-content cap. Hosts implement it over app-private storage; values
/// crossing the seam carry no host paths.
#[async_trait]
pub trait ArtifactStore: Send + Sync {
	/// Store `bytes` for `session_id`, returning the allocated id and size.
	async fn put(
		&self,
		session_id: &str,
		bytes: &[u8],
		meta: &ArtifactMeta,
		cancel: CancelSignal,
	) -> Result<ArtifactRef>;

	/// Resolve `id` for `session_id` without reading its bytes.
	async fn resolve(&self, session_id: &str, id: &str) -> Result<ResolvedArtifact>;

	/// Read the requested 1-based line `ranges` from `id`. `raw` suppresses
	/// numbering at the tool layer; an unbounded raw read past the full-content
	/// cap is rejected with a ranged-read hint (never a host path).
	async fn read_ranges(
		&self,
		session_id: &str,
		id: &str,
		ranges: &[LineRange],
		raw: bool,
		cancel: CancelSignal,
	) -> Result<ReadRangesResult>;

	/// Drop state retained for `session_id`. Default: retain nothing.
	async fn dispose_session(&self, _session_id: &str) {}

	/// A live actor now owns `session_id` (session opened/created):
	/// hosts lease the session against LRU eviction until the
	/// matching [`session_closed`](Self::session_closed). Default:
	/// no lease.
	async fn session_opened(&self, _session_id: &str) {}

	/// The actor owning `session_id` closed. Default: no lease.
	async fn session_closed(&self, _session_id: &str) {}

	/// Release the never-evict pin on one artifact whose stub
	/// became unreachable (rewind truncation or summary folding).
	/// Default: nothing pinned to release.
	async fn unpin(&self, _session_id: &str, _artifact_id: &str) {}

	/// List artifact ids retained for `session_id`, sorted. Default: empty
	/// so hosts without listing keep compiling.
	async fn list(&self, _session_id: &str) -> Result<Vec<String>> {
		Ok(Vec::new())
	}
}

/// Default artifact port for hosts without artifact storage: every call
/// reports [`ErrorCode::Unavailable`].
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableArtifactStore;

#[async_trait]
impl ArtifactStore for UnavailableArtifactStore {
	async fn put(
		&self,
		_session_id: &str,
		_bytes: &[u8],
		_meta: &ArtifactMeta,
		_cancel: CancelSignal,
	) -> Result<ArtifactRef> {
		artifact_unavailable()
	}

	async fn resolve(&self, _session_id: &str, _id: &str) -> Result<ResolvedArtifact> {
		artifact_unavailable()
	}

	async fn read_ranges(
		&self,
		_session_id: &str,
		_id: &str,
		_ranges: &[LineRange],
		_raw: bool,
		_cancel: CancelSignal,
	) -> Result<ReadRangesResult> {
		artifact_unavailable()
	}
}

/// Reads one skill body (`SKILL.md`) on behalf of the engine's `skill://`
/// resolver. The engine owns parsing, frontmatter stripping, and the index;
/// the host owns every filesystem touch. `path` is the host path recorded on
/// the discovered [`crate::skills::Skill`] entry (canonical at scan time).
///
/// Implementations MUST:
/// - keep the read contained under the skill roots they were configured with
///   (canonicalize the root once and verify the canonical target stays under it
///   before reading; reject lexical `..` escapes);
/// - open the leaf with `O_NOFOLLOW` (never follow a symlink swapped in after
///   discovery) and accept only regular files;
/// - refuse files larger than 256 KiB (read at most 256 KiB + 1 byte and abort
///   before materializing an unbounded buffer).
///
/// Errors must be fixed, host-path-free strings: a missing/unreadable target
/// reports [`ErrorCode::NotFound`] ("skill not found") or
/// [`ErrorCode::Internal`] ("cannot read skill"); a rejected containment or
/// file-type check reports [`ErrorCode::InvalidRequest`].
#[async_trait]
pub trait SkillReader: Send + Sync {
	async fn read_skill(&self, path: &Path) -> Result<Vec<u8>>;
}

/// Default skill reader for hosts (and tests) with no file-backed skills:
/// every read reports [`ErrorCode::NotFound`] ("skill not found") without
/// touching the filesystem.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableSkillReader;

#[async_trait]
impl SkillReader for UnavailableSkillReader {
	async fn read_skill(&self, _path: &Path) -> Result<Vec<u8>> {
		Err(ApiError::new(ErrorCode::NotFound, "skill not found"))
	}
}

/// Everything one workspace needs to run a session actor: the canonical
/// `workspace_id` written into the session header, plus the host ports
/// rooted at that workspace. `eval_kernel`, `git`, `artifact_store`, and
/// `internal_urls` are per-workspace so a session switch also switches the
/// kernel (and its user-context paths), repository seam, artifact store, and
/// internal URL handlers, not just the file/shell ports.
pub struct WorkspaceBundle {
	pub workspace_id:   String,
	pub workspace:      Arc<dyn Workspace>,
	pub shell:          Arc<dyn Shell>,
	pub file_search:    Arc<dyn FileSearch>,
	pub eval_kernel:    Option<Arc<dyn EvalKernelPort>>,
	pub git:            Arc<dyn GitPort>,
	pub artifact_store: Arc<dyn ArtifactStore>,
	pub internal_urls:  Arc<InternalUrlRouter>,
}

/// Resolves a workspace bundle for `session.create` / `session.open` and
/// owns disposal fan-out. The two resolve methods intentionally differ:
/// `resolve` is the create path, where a missing/empty/`"default"`
/// request selects the host's default workspace; `resolve_open` is the
/// stored-header path, where `"default"` is a legacy literal that is
/// never aliased (unsupported workspace). The default `resolve_open`
/// enforces that split and delegates everything else to `resolve`, so
/// hosts (and test fakes) implement only `resolve`.
#[async_trait]
pub trait WorkspaceResolver: Send + Sync {
	async fn resolve(&self, requested: &str) -> Result<WorkspaceBundle>;

	/// Create-path resolution that returns any evicted workspace kernels
	/// instead of disposing them: the host disposes them only after it
	/// closes the active session, so an eviction cannot tear down a
	/// still-live actor's kernel. Default: delegates to [`resolve`],
	/// retaining nothing (hosts without an eviction cache dispose eagerly).
	async fn resolve_create(
		&self,
		requested: &str,
	) -> Result<(WorkspaceBundle, Vec<Arc<dyn EvalKernelPort>>)> {
		Ok((self.resolve(requested).await?, Vec::new()))
	}

	/// Non-activating cached-bundle lookup by stored workspace id,
	/// for best-effort side operations (inactive-rewind checkpoint
	/// restore) that must not mark the bundle active, build a new
	/// one, or evict others. Default: no peek (callers fall back).
	async fn peek_bundle(&self, _workspace_id: &str) -> Option<WorkspaceBundle> {
		None
	}

	/// Open semantics for a stored header workspace id: reject the
	/// legacy empty/`"default"` literals, delegate the rest.
	async fn resolve_open(&self, workspace_id: &str) -> Result<WorkspaceBundle> {
		if workspace_id.is_empty() || workspace_id == "default" {
			return Err(ApiError::invalid_request("unsupported workspace"));
		}
		self.resolve(workspace_id).await
	}

	/// Drop state retained for `session_id` (its owning workspace's eval
	/// kernel). Default: retain nothing.
	async fn dispose_session(&self, _session_id: &str) {}

	/// Host shutdown: drop every retained workspace bundle/kernel.
	/// Default: retain nothing.
	async fn dispose_all(&self) {}
}

#[async_trait]
pub trait ModelGateway: Send + Sync {
	async fn stream(
		&self,
		request: ModelRequest,
		cancel: CancelSignal,
		on_delta: DeltaCallback,
	) -> Result<ModelResponse>;
	/// One-shot completion without streaming deltas: wraps `stream`
	/// with a noop delta callback. Defaulted so existing gateways are
	/// unaffected; callers that need no live deltas (e.g. compaction
	/// summarization) use this instead of wiring a sink themselves.
	async fn complete_oneshot(
		&self,
		request: ModelRequest,
		cancel: CancelSignal,
	) -> Result<ModelResponse> {
		self.stream(request, cancel, Arc::new(|_| {})).await
	}
	async fn list_models(&self) -> Result<Vec<ModelInfo>>;
	/// Context windows learned from any successful models fetch the
	/// gateway already performed (e.g. image-capability resolution
	/// during `stream`), keyed by model id. The engine merges these
	/// into its shared window cache so auto-compaction works when a
	/// turn streams before any explicit `models.list` RPC populated
	/// the engine-side cache. Default: the gateway learned nothing
	/// (the engine then relies on `models.list` alone).
	fn known_model_windows(&self) -> HashMap<String, u64> {
		HashMap::new()
	}

	/// Input-token caps learned from successful model-list fetches,
	/// keyed by model id (compaction reserve math). Default: none
	/// learned; providers without a split input limit stay unmapped.
	fn known_model_input_limits(&self) -> HashMap<String, u64> {
		HashMap::new()
	}

	/// Max output tokens learned alongside
	/// [`Self::known_model_input_limits`] (compaction reserve math).
	fn known_model_max_output_tokens(&self) -> HashMap<String, u64> {
		HashMap::new()
	}
}

/// Snapshot of one pending approval gate: the wire `request_id` plus
/// the prompt payload the host retained when the gate was registered.
#[derive(Debug, Clone)]
pub struct PendingApproval {
	pub request_id: String,
	pub prompt:     ApprovalPrompt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalDecision {
	Allow,
	/// Allow and remember `patterns` for the rest of the session
	/// (never covers protected writes, which always prompt).
	AllowAlways {
		patterns: Vec<String>,
	},
	Deny,
	DenyWithFeedback {
		reason: String,
	},
	Cancelled,
}

#[async_trait]
pub trait ApprovalPort: Send + Sync {
	async fn request(&self, prompt: ApprovalPrompt, cancel: CancelSignal) -> ApprovalDecision;
	fn respond(&self, request_id: &str, decision: ApprovalDecision) -> Result<()>;
	fn set_foreground(&self, active: bool);

	/// Pending approvals currently queued by the host gate (empty when
	/// the host has no queryable gate).
	fn pending_approvals(&self) -> Vec<PendingApproval> {
		Vec::new()
	}
}

/// Snapshot of one pending ask gate: the wire `request_id` plus the
/// prompt payload retained when the gate was registered.
#[derive(Debug, Clone)]
pub struct PendingAsk {
	pub request_id: String,
	pub prompt:     AskPrompt,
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

	/// Pending `ask` gate, if any (the port is exclusive by design;
	/// hosts without a queryable gate return `None`).
	fn pending_ask(&self) -> Option<PendingAsk> {
		None
	}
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
	pub query:   String,
	pub recency: Option<String>,
	pub limit:   usize,
}

/// One structured web-search result returned by a [`WebSearchPort`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebSearchSource {
	pub title:   String,
	pub url:     String,
	pub snippet: String,
}

/// Outcome of one structured web-search call: the LLM-formatted text
/// (answer + numbered sources, legacy `format_for_llm` shape) plus any
/// structured sources the backend returned (empty when unavailable).
#[derive(Debug, Clone, Default)]
pub struct WebSearchResponse {
	pub text:    String,
	pub sources: Vec<WebSearchSource>,
}

/// Host web-search port: runs one search and returns LLM-formatted text
/// (answer + numbered sources, legacy `format_for_llm` shape). The engine
/// owns argument validation, timeouts are the adapter's, and output is
/// truncated by the engine cap. Endpoint and credentials never come from
/// tool arguments (legacy module docs, web_search.rs:10-20).
#[async_trait]
pub trait WebSearchPort: Send + Sync {
	async fn search(&self, request: &WebSearchRequest, cancel: CancelSignal) -> Result<String>;

	/// Structured variant returning source metadata alongside the text.
	/// The default delegates to [`WebSearchPort::search`] with no
	/// structured sources so text-only hosts keep working unchanged.
	async fn search_sources(
		&self,
		request: &WebSearchRequest,
		cancel: CancelSignal,
	) -> Result<WebSearchResponse> {
		let text = self.search(request, cancel).await?;
		Ok(WebSearchResponse { text, sources: Vec::new() })
	}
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

/// source context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryItem {
	pub content: String,
	pub context: Option<String>,
}

/// One recall hit returned to the model (`recall` tool output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryHit {
	pub id:      String,
	pub body:    String,
	pub context: Option<String>,
	pub scope:   String,
}

/// `memory_edit` operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryEditOp {
	Update,
	Forget,
	Invalidate,
}

impl MemoryEditOp {
	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Update => "update",
			Self::Forget => "forget",
			Self::Invalidate => "invalidate",
		}
	}

	#[must_use]
	pub fn parse(raw: &str) -> Option<Self> {
		match raw {
			"update" => Some(Self::Update),
			"forget" => Some(Self::Forget),
			"invalidate" => Some(Self::Invalidate),
			_ => None,
		}
	}
}

/// Host memory port behind the four memory tools. Mirrors the pi-agent
/// `MemoryToolBackend` shape with plain owned types: the host owns the
/// durable store (Android SQLite on the app-private agent dir; never tool
/// args, never guest mounts) and resolves `cwd` (the workspace root) into
/// its project bank. Cancellation is passed through; hosts return
/// `Cancelled` before starting work.
#[async_trait]
pub trait MemoryPort: Send + Sync {
	async fn retain(
		&self,
		cwd: Option<&Path>,
		items: &[MemoryItem],
		cancel: CancelSignal,
	) -> Result<usize>;

	async fn recall(
		&self,
		cwd: Option<&Path>,
		query: &str,
		cancel: CancelSignal,
	) -> Result<Vec<MemoryHit>>;

	/// Bounded recall: hosts override this to push `limit` into the store
	/// query/backfill; the default truncates [`Self::recall`] for hosts
	/// that only implement the unbounded trait method.
	async fn recall_with_limit(
		&self,
		cwd: Option<&Path>,
		query: &str,
		limit: usize,
		cancel: CancelSignal,
	) -> Result<Vec<MemoryHit>> {
		let mut hits = self.recall(cwd, query, cancel).await?;
		hits.truncate(limit);
		Ok(hits)
	}

	/// Resolve one record by id (`memory://<id>`). Hosts with a native
	/// lookup override this; the default searches [`Self::recall`] hits
	/// for the exact id.
	async fn get(
		&self,
		cwd: Option<&Path>,
		id: &str,
		cancel: CancelSignal,
	) -> Result<Option<MemoryHit>> {
		let hits = self.recall(cwd, id, cancel).await?;
		Ok(hits.into_iter().find(|hit| hit.id.eq_ignore_ascii_case(id)))
	}

	async fn reflect(
		&self,
		cwd: Option<&Path>,
		query: &str,
		context: Option<&str>,
		cancel: CancelSignal,
	) -> Result<String>;

	async fn memory_edit(
		&self,
		cwd: Option<&Path>,
		op: MemoryEditOp,
		id: &str,
		content: Option<&str>,
		importance: Option<f64>,
		replacement_id: Option<&str>,
		cancel: CancelSignal,
	) -> Result<String>;

	/// Bounded one-line-per-record memory index for the turn context
	/// (reviewer F3): most-recent-first, host-capped at 4 KiB total.
	/// Default empty so hosts without a store inject nothing.
	async fn index(&self, _cwd: Option<&Path>, _cancel: CancelSignal) -> Result<String> {
		Ok(String::new())
	}
}

fn memory_unavailable() -> ApiError {
	ApiError::new(ErrorCode::Unavailable, "memory is not configured in this host")
}

/// Default `MemoryPort` for hosts with no memory store configured.
pub struct UnavailableMemoryPort;

#[async_trait]
impl MemoryPort for UnavailableMemoryPort {
	async fn retain(
		&self,
		_cwd: Option<&Path>,
		_items: &[MemoryItem],
		_cancel: CancelSignal,
	) -> Result<usize> {
		Err(memory_unavailable())
	}

	async fn recall(
		&self,
		_cwd: Option<&Path>,
		_query: &str,
		_cancel: CancelSignal,
	) -> Result<Vec<MemoryHit>> {
		Err(memory_unavailable())
	}

	async fn reflect(
		&self,
		_cwd: Option<&Path>,
		_query: &str,
		_context: Option<&str>,
		_cancel: CancelSignal,
	) -> Result<String> {
		Err(memory_unavailable())
	}

	async fn memory_edit(
		&self,
		_cwd: Option<&Path>,
		_op: MemoryEditOp,
		_id: &str,
		_content: Option<&str>,
		_importance: Option<f64>,
		_replacement_id: Option<&str>,
		_cancel: CancelSignal,
	) -> Result<String> {
		Err(memory_unavailable())
	}
}

/// Default bounded timeout for one [`EmbeddingPort::embed`] call.
pub const DEFAULT_EMBED_TIMEOUT_MS: u64 = 10_000;

/// Input kind for one embedding request. Symmetric models may ignore it;
/// asymmetric retrieval models (e.g. `nomic-embed`) prepend a task prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedKind {
	Document,
	Query,
}

impl EmbedKind {
	#[must_use]
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Document => "document",
			Self::Query => "query",
		}
	}

	#[must_use]
	pub fn parse(raw: &str) -> Option<Self> {
		match raw {
			"document" => Some(Self::Document),
			"query" => Some(Self::Query),
			_ => None,
		}
	}
}

/// Model identity of the vectors an [`EmbeddingPort`] produces. Rows in
/// `memory_embeddings` are keyed by `(memory_id, model)`, so a model change
/// never mixes incompatible vector spaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingInfo {
	pub model: String,
	pub dim:   usize,
}

/// Host embedding seam for memory recall (`memory_embeddings` table).
///
/// Implementations MUST bound every call to at most [`Self::timeout_ms`]
/// (the host enforces its own cap; callers wrap the call too), honor
/// `cancel`, and return one finite vector per input in the same order.
/// A disabled/unconfigured port reports `info() == None` and returns
/// [`ErrorCode::Unavailable`]; hosts own endpoint and credentials, never
/// tool arguments.
#[async_trait]
pub trait EmbeddingPort: Send + Sync {
	/// Active model identity, or `None` when embeddings are disabled.
	fn info(&self) -> Option<EmbeddingInfo> {
		None
	}

	/// Upper bound in milliseconds for one [`Self::embed`] call.
	fn timeout_ms(&self) -> u64 {
		DEFAULT_EMBED_TIMEOUT_MS
	}

	async fn embed(
		&self,
		kind: EmbedKind,
		inputs: &[String],
		cancel: CancelSignal,
	) -> Result<Vec<Vec<f32>>>;
}

/// Default `EmbeddingPort` for hosts with no embedding backend: disabled,
/// every call reports [`ErrorCode::Unavailable`] so callers keep lexical FTS
/// recall unchanged.
pub struct UnavailableEmbeddingPort;

#[async_trait]
impl EmbeddingPort for UnavailableEmbeddingPort {
	async fn embed(
		&self,
		_kind: EmbedKind,
		_inputs: &[String],
		_cancel: CancelSignal,
	) -> Result<Vec<Vec<f32>>> {
		Err(ApiError::new(ErrorCode::Unavailable, "embeddings are not configured in this host"))
	}
}

/// Parameters for one `web_fetch` call: the selector-free URL, the parsed
/// 1-based line ranges (`:N`, `:N-M`, `:N+K`, `:N-`, lists; tails resolved by
/// the engine), and whether `:raw` was requested (the adapter returns the
/// decoded body without HTML conversion).
#[derive(Debug, Clone)]
pub struct WebFetchRequest {
	pub url:    String,
	pub ranges: Vec<LineRange>,
	pub raw:    bool,
}

/// Outcome of one [`WebFetchPort::fetch`] call: the body text (markdown for
/// HTML unless `raw`), the post-redirect final URL, the primary content type
/// and the final HTTP status.
#[derive(Debug, Clone, Default)]
pub struct WebFetchResponse {
	pub text:         String,
	pub final_url:    String,
	pub content_type: String,
	pub status:       u16,
}

/// Host URL-fetch port: fetches one http(s) URL with SSRF protection and a
/// bounded body, returning text (HTML converted to markdown unless raw).
/// The engine owns argument/selector validation, line slicing, output
/// header rendering and truncation. Endpoint/SSRF policy never comes from
/// tool arguments.
#[async_trait]
pub trait WebFetchPort: Send + Sync {
	async fn fetch(
		&self,
		request: &WebFetchRequest,
		cancel: CancelSignal,
	) -> Result<WebFetchResponse>;
}

/// Default `WebFetchPort` for hosts with no outbound fetch adapter.
pub struct UnavailableWebFetchPort;

#[async_trait]
impl WebFetchPort for UnavailableWebFetchPort {
	async fn fetch(
		&self,
		_request: &WebFetchRequest,
		_cancel: CancelSignal,
	) -> Result<WebFetchResponse> {
		Err(ApiError::new(
			ErrorCode::Unavailable,
			"web_fetch is not configured in this host (no URL fetch adapter)",
		))
	}
}

/// One exposed MCP tool handed to the engine registry: the raw
/// server-side `name` plus the engine-facing `exposed_name`
/// (`mcp__<server>__<tool>`). `input_schema` is the server-advertised
/// JSON Schema for the tool's arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct McpExposedTool {
	pub server:       String,
	pub name:         String,
	pub exposed_name: String,
	pub description:  String,
	pub input_schema: Value,
}

/// Outcome of one MCP `tools/call`: the flattened text content and
/// whether the server reported it as an error. Error outcomes must
/// never be marked external content by engine tools (they carry no
/// trusted fetched body; a failed call still carries the server's
/// error text, but the taint contract keys on success).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpCallOutcome {
	pub content:  String,
	pub is_error: bool,
}

/// Host MCP client seam (ATT-45 8.2/8.3): server roster/trust/
/// enablement for `mcp.list`/`mcp.trust`/`mcp.set_enabled`/
/// `mcp.refresh` RPCs, plus the exposed-tool surface and call
/// dispatch for dynamic `mcp__*` tools. The engine owns exposed-name
/// validation, unicode cleanup, taint, spill and approval; the host
/// (aragent-mcp) owns transport, config trust pinning and SSRF.
/// Implementations MUST enforce exact-hash trust (`trust` rejects
/// unless `expected_hash` equals the server's current snapshot hash)
/// and blank-server rejection.
#[async_trait]
pub trait McpPort: Send + Sync {
	/// Current server roster with trust/tool/warning views.
	async fn list_servers(&self) -> Result<Vec<crate::protocol::McpServerView>>;
	/// Re-read config / reconnect one server (`None` = every server).
	async fn refresh(&self, server: Option<&str>) -> Result<()>;
	/// Enable or disable one server.
	async fn set_enabled(&self, server: &str, enabled: bool) -> Result<()>;
	/// Trust one server's current snapshot; `expected_hash` must match
	/// exactly (a mismatch or blank hash is `InvalidRequest`).
	async fn trust(&self, server: &str, expected_hash: &str) -> Result<()>;
	/// Tools the engine may register as dynamic `mcp__*` tools now.
	async fn exposed_tools(&self) -> Result<Vec<McpExposedTool>>;
	/// Call one raw server tool with object arguments.
	async fn call_tool(
		&self,
		server: &str,
		name: &str,
		args: Value,
		cancel: CancelSignal,
	) -> Result<McpCallOutcome>;
}

/// Default [`McpPort`] for hosts without an MCP adapter: empty
/// roster/exposed surface, mutations and calls unavailable (never a
/// panic). `mcp.list` against this port returns empty servers and
/// every other `mcp.*` method is `Unavailable`.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableMcpPort;

#[async_trait]
impl McpPort for UnavailableMcpPort {
	async fn list_servers(&self) -> Result<Vec<crate::protocol::McpServerView>> {
		Ok(Vec::new())
	}

	async fn refresh(&self, _server: Option<&str>) -> Result<()> {
		Err(ApiError::new(ErrorCode::Unavailable, "mcp is not configured in this host"))
	}

	async fn set_enabled(&self, _server: &str, _enabled: bool) -> Result<()> {
		Err(ApiError::new(ErrorCode::Unavailable, "mcp is not configured in this host"))
	}

	async fn trust(&self, _server: &str, _expected_hash: &str) -> Result<()> {
		Err(ApiError::new(ErrorCode::Unavailable, "mcp is not configured in this host"))
	}

	async fn exposed_tools(&self) -> Result<Vec<McpExposedTool>> {
		Ok(Vec::new())
	}

	async fn call_tool(
		&self,
		_server: &str,
		_name: &str,
		_args: Value,
		_cancel: CancelSignal,
	) -> Result<McpCallOutcome> {
		Err(ApiError::new(ErrorCode::Unavailable, "mcp is not configured in this host"))
	}
}

pub trait Policy: Send + Sync {
	fn evaluate(&self, tool: &str, args: &Value) -> crate::policy::PolicyAction;

	/// Evaluate policy using the pre-parsed typed arguments produced during
	/// `Tool::prepare`. Default delegates to [`Policy::evaluate`] with raw
	/// JSON so existing implementations remain compatible; security-sensitive
	/// hosts override this to inspect the typed payload directly.
	fn evaluate_parsed(
		&self,
		tool: &str,
		_parsed: &ParsedArgs,
		raw_args: &Value,
	) -> crate::policy::PolicyAction {
		self.evaluate(tool, raw_args)
	}

	/// Protected-write Ask floor: true when a filesystem write
	/// targets a protected path under the CURRENT mode. Default:
	/// built-in protected paths always floor. `ToolPolicy`
	/// overrides: in YOLO the floor drops (honest YOLO — only
	/// explicit `deny_commands`/`tool_overrides` deny); other
	/// modes floor with the configured globs.
	fn protected_floor(&self, subjects: &[crate::policy::CallSubject]) -> bool {
		crate::policy::protected_write(subjects)
	}

	/// Subject-based policy: folds per-subject verdicts through the
	/// lattice (`Deny > Ask > Allow`) after the protected-write
	/// floor ([`Policy::protected_floor`]).
	fn evaluate_subjects(
		&self,
		subjects: &[crate::policy::CallSubject],
		raw_args: &Value,
	) -> crate::policy::PolicyAction {
		use crate::policy::PolicyAction;

		if self.protected_floor(subjects) {
			// Fold continues below; Ask is the floor the rule sets.
			let folded = subjects.iter().fold(PolicyAction::Ask, |acc, subject| {
				acc.restrictive(self.evaluate(&subject.tool, raw_args))
			});
			return folded;
		}
		let mut seen: Vec<&str> = Vec::new();
		let mut acc = PolicyAction::Allow;
		for subject in subjects {
			if seen.contains(&subject.tool.as_str()) {
				continue;
			}
			seen.push(subject.tool.as_str());
			acc = acc.restrictive(self.evaluate(&subject.tool, raw_args));
			if acc == PolicyAction::Deny {
				break;
			}
		}
		acc
	}

	/// Subject-based policy over pre-parsed arguments: the same
	/// `hooks_dir_write` floor and `Deny > Ask > Allow` fold as
	/// [`Policy::evaluate_subjects`], but each distinct subject tool
	/// is judged through [`Policy::evaluate_parsed`] with the call's
	/// typed payload (zero JSON re-parse). Hosts with typed checks
	/// (command inspection) override the per-tool step only.
	fn evaluate_subjects_parsed(
		&self,
		subjects: &[crate::policy::CallSubject],
		parsed: &ParsedArgs,
		raw_args: &Value,
	) -> crate::policy::PolicyAction {
		use crate::policy::PolicyAction;

		let mut acc = if self.protected_floor(subjects) {
			PolicyAction::Ask
		} else {
			PolicyAction::Allow
		};
		let mut seen: Vec<&str> = Vec::new();
		for subject in subjects {
			if seen.contains(&subject.tool.as_str()) {
				continue;
			}
			seen.push(subject.tool.as_str());
			acc = acc.restrictive(self.evaluate_parsed(&subject.tool, parsed, raw_args));
			if acc == PolicyAction::Deny {
				break;
			}
		}
		acc
	}

	/// Install a user-facing permission mode (`yolo`/`accept`/
	/// `prompt`/`readonly`). Hosts that own the policy handle push
	/// the preset; engines without a live-retunable policy report
	/// unsupported. Default: unsupported (no silent no-op).
	fn set_permission_mode(
		&self,
		_mode: crate::policy::PermissionMode,
	) -> std::result::Result<(), String> {
		Err("permission mode is not supported by this policy".to_string())
	}

	/// Re-seed permissions (mode matrix, user overrides, deny
	/// list, protected globs) from an effective `AppConfig`.
	/// Default is a no-op so test doubles stay valid; real
	/// policies (`ToolPolicy`, host `BashAwarePolicy`) override.
	fn apply_permissions(&self, _app: &crate::config::AppConfig) {}

	/// [`Policy::evaluate_subjects_parsed`] with the caller-supplied
	/// known-tool fact: production sites pass `known = true`
	/// because the call was already prepared against the actor's
	/// registry, so actor-local tools never fall into the shared
	/// registry's unknown-tool deny. Default delegates unchanged.
	fn evaluate_subjects_parsed_known(
		&self,
		subjects: &[crate::policy::CallSubject],
		parsed: &ParsedArgs,
		raw_args: &Value,
		_known: bool,
	) -> crate::policy::PolicyAction {
		self.evaluate_subjects_parsed(subjects, parsed, raw_args)
	}

	/// Optional model-facing guidance appended to a `Deny` error.
	fn denial_hint(&self, _tool: &str, _args: &Value) -> Option<&'static str> {
		None
	}

	/// Learn `AllowAlways` patterns approved by the user. Default:
	/// ignore (hosts without a cache keep prompting).
	fn record_allow_always(&self, _patterns: &[String]) {}

	/// Whether every subject is covered by previously approved
	/// `AllowAlways` patterns. Default: never (always prompt).
	fn allow_always_matches(&self, _subjects: &[crate::policy::CallSubject]) -> bool {
		false
	}

	/// Forget every remembered `AllowAlways` pattern (root-session
	/// switch/delete and permission-mode changes). Default: no-op.
	fn clear_allow_always(&self) {}

	/// Current permission mode. Default: `Yolo` (non-Prompt), so
	/// callers gating Prompt-only behaviour (MCP interactive
	/// approval) fail closed for custom policies that do not track
	/// a mode; `ToolPolicy` overrides with its live mode.
	fn mode(&self) -> crate::policy::PermissionMode {
		crate::policy::PermissionMode::Yolo
	}
}

/// Tool definitions advertised to an OpenAI-compatible model: built
/// once from the shared registry (registration order in
/// `crate::tools::default_registry` is the single order source) and
/// borrowed thereafter, so no per-step schema clone is built.
#[must_use]
pub fn tool_definitions() -> &'static [crate::domain::ToolDefinition] {
	static DEFINITIONS: LazyLock<Vec<crate::domain::ToolDefinition>> =
		LazyLock::new(|| crate::tools::shared_registry().definitions());
	&DEFINITIONS
}

/// Returns an error rather than guessing when a model requests an unknown tool.
/// Trailing-segment suggestions from the shared registry stay advisory only.
pub fn ensure_known_tool(name: &str) -> Result<()> {
	if crate::tools::shared_registry().by_name(name).is_some() {
		Ok(())
	} else {
		let names: Vec<String> = crate::tools::shared_registry()
			.definitions()
			.into_iter()
			.map(|definition| definition.name)
			.collect();
		Err(crate::args::unknown_tool_error(name, &names))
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
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "a".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(2, EventKind::TurnFinished {
				turn_id: "t1".to_string(),
				data:    TurnFinishedData {
					status:  TurnStatus::Completed,
					error:   None,
					reason:  None,
					summary: None,
				},
			}),
			event(3, EventKind::UserMessage {
				turn_id: "t2".to_string(),
				data:    UserMessageData {
					text:        "b".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(4, EventKind::UserMessage {
				turn_id: "t3".to_string(),
				data:    UserMessageData {
					text:        "c".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
		];
		assert_eq!(interrupted_turns(&events), vec!["t2".to_string(), "t3".to_string()]);
	}

	#[test]
	fn history_ignores_session_renamed() {
		let events = vec![
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "hello".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(2, EventKind::SessionRenamed { title: "Pretty name".to_string() }),
			event(3, EventKind::TurnFinished {
				turn_id: "t1".to_string(),
				data:    TurnFinishedData {
					status:  TurnStatus::Completed,
					error:   None,
					reason:  None,
					summary: None,
				},
			}),
		];
		let history = history_from_events(&events);
		assert_eq!(history.len(), 1);
		assert_eq!(history[0].text, "hello");
	}

	#[test]
	fn fold_matches_incremental_apply_for_every_event_kind() {
		use crate::domain::{AssistantMessageData, MessageRole, ToolCall, ToolResultData};

		let call = ToolCall {
			id:                "c1".to_string(),
			name:              "read".to_string(),
			arguments:         serde_json::json!({}),
			thought_signature: None,
		};
		let events = vec![
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "hello".to_string(),
					prompt_id:   Some("p1".to_string()),
					attachments: Vec::new(),
				},
			}),
			event(2, EventKind::AssistantMessage {
				turn_id: "t1".to_string(),
				data:    AssistantMessageData {
					text:       "answer".to_string(),
					tool_calls: vec![call],
					reasoning:  "thinking".to_string(),
					usage:      None,
					model:      None,
					synthetic:  false,
					step_index: 1,
				},
			}),
			event(3, EventKind::ToolResult {
				turn_id: "t1".to_string(),
				data:    ToolResultData {
					call_id:             "c1".to_string(),
					name:                None,
					ok:                  true,
					content:             Some("file content".to_string()),
					error:               None,
					truncated:           false,
					external_content:    false,
					edit_context_before: None,
					edit_context_after:  None,
					details:             None,
					duration_ms:         None,
					step_index:          1,
				},
			}),
			event(4, EventKind::ToolResult {
				turn_id: "t1".to_string(),
				data:    ToolResultData {
					call_id:             "c2".to_string(),
					name:                None,
					ok:                  false,
					content:             Some("boom".to_string()),
					error:               None,
					truncated:           false,
					external_content:    false,
					edit_context_before: None,
					edit_context_after:  None,
					details:             None,
					duration_ms:         None,
					step_index:          2,
				},
			}),
			event(5, EventKind::TurnFinished {
				turn_id: "t1".to_string(),
				data:    TurnFinishedData {
					status:  TurnStatus::Completed,
					error:   None,
					reason:  None,
					summary: None,
				},
			}),
			event(6, EventKind::SessionRenamed { title: "Pretty name".to_string() }),
			// Repeat prompt_id: fold is last-wins on replay.
			event(7, EventKind::UserMessage {
				turn_id: "t2".to_string(),
				data:    UserMessageData {
					text:        "hello v2".to_string(),
					prompt_id:   Some("p1".to_string()),
					attachments: Vec::new(),
				},
			}),
		];

		let snapshot = history_snapshot_from_events(&events);
		// TurnFinished and SessionRenamed contribute no messages.
		assert_eq!(snapshot.entries.len(), 5);
		assert_eq!(snapshot.entries[0].message.role, MessageRole::User);
		assert_eq!(snapshot.entries[0].message.text, "hello");
		assert_eq!(snapshot.entries[1].message.role, MessageRole::Assistant);
		assert_eq!(snapshot.entries[1].message.text, "answer");
		assert_eq!(snapshot.entries[1].message.tool_calls.len(), 1);
		assert_eq!(snapshot.entries[1].message.tool_calls[0].id, "c1");
		assert_eq!(snapshot.entries[1].message.reasoning, "thinking", "fold preserves reasoning");
		assert_eq!(snapshot.entries[2].message.role, MessageRole::Tool);
		assert_eq!(snapshot.entries[2].message.tool_call_id.as_deref(), Some("c1"));
		assert_eq!(snapshot.entries[2].message.text, "file content");
		assert_eq!(snapshot.entries[3].message.role, MessageRole::Tool);
		assert_eq!(snapshot.entries[3].message.tool_call_id.as_deref(), Some("c2"));
		assert_eq!(snapshot.entries[3].message.text, "boom");
		assert_eq!(snapshot.entries[4].message.role, MessageRole::User);
		assert_eq!(snapshot.entries[4].message.text, "hello v2");
		// Steps ride on history entries and reopen timeline rows; users
		// and non-step events stay at 0.
		assert_eq!(
			snapshot
				.entries
				.iter()
				.map(|entry| entry.step_index)
				.collect::<Vec<_>>(),
			vec![0, 1, 1, 2, 0]
		);
		let fold = fold_open_session(&events, None);
		assert_eq!(
			fold
				.timeline
				.iter()
				.filter_map(|item| match item {
					TimelineItem::Message { step_index, .. } => Some(*step_index),
					TimelineItem::Tool { step_index, .. } => Some(*step_index),
					_ => None,
				})
				.collect::<Vec<_>>(),
			vec![0, 1, 1, 2, 0]
		);
		// Linear prev-entry parent chain over the folded seqs.
		assert_eq!(snapshot.seqs(), vec![1, 2, 3, 4, 7]);
		assert_eq!(
			snapshot
				.entries
				.iter()
				.map(|entry| entry.parent_seq)
				.collect::<Vec<_>>(),
			vec![None, Some(1), Some(2), Some(3), Some(4)]
		);
		// Rewind folds the kept prefix through this same snapshot:
		// dropping the tail (seq 7 user row) leaves survivors' parents
		// pointing at kept seqs.
		let prefix = history_snapshot_from_events(&events[..5]);
		assert_eq!(prefix.seqs(), vec![1, 2, 3, 4]);
		assert_eq!(
			prefix
				.entries
				.iter()
				.map(|entry| entry.parent_seq)
				.collect::<Vec<_>>(),
			vec![None, Some(1), Some(2), Some(3)]
		);
		assert_eq!(snapshot.prompt_records.len(), 1);
		let record = &snapshot.prompt_records["p1"];
		assert_eq!(record.text, "hello v2");
		assert_eq!(record.turn_id, "t2");
		assert_eq!(record.seq, Some(7));

		// Live path: applying one event at a time reaches the same state.
		let mut live_entries = Vec::new();
		let mut prompt_records = HashMap::new();
		for event in &events {
			apply_history_event(&mut live_entries, &mut prompt_records, event);
		}
		assert_eq!(
			live_entries
				.iter()
				.map(|entry| entry.seq)
				.collect::<Vec<_>>(),
			snapshot.seqs()
		);
		assert_eq!(prompt_records, snapshot.prompt_records);
		assert_eq!(live_entries.len(), snapshot.entries.len());
		for (live, replay) in live_entries.iter().zip(snapshot.entries.iter()) {
			assert_eq!(live.seq, replay.seq);
			assert_eq!(live.parent_seq, replay.parent_seq);
			assert_eq!(live.message.role, replay.message.role);
			assert_eq!(live.message.text, replay.message.text);
			assert_eq!(live.message.tool_call_id, replay.message.tool_call_id);
			assert_eq!(live.message.reasoning, replay.message.reasoning);
			assert_eq!(live.message.tool_calls, replay.message.tool_calls);
		}
	}

	#[test]
	fn synthetic_assistant_skips_replay_and_turn_usage_but_folds_session_stats() {
		use crate::domain::{AssistantMessageData, ModelUsage};

		let events = vec![
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "ask".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(2, EventKind::AssistantMessage {
				turn_id: "t1".to_string(),
				data:    AssistantMessageData {
					text:       String::new(),
					tool_calls: Vec::new(),
					reasoning:  "thinking".to_string(),
					usage:      Some(ModelUsage {
						input_tokens: Some(10),
						output_tokens: Some(5),
						..Default::default()
					}),
					model:      Some("m1".to_string()),
					synthetic:  true,
					step_index: 0,
				},
			}),
			event(3, EventKind::AssistantMessage {
				turn_id: "t2".to_string(),
				data:    AssistantMessageData {
					text:       "answer".to_string(),
					tool_calls: Vec::new(),
					reasoning:  String::new(),
					usage:      Some(ModelUsage {
						input_tokens: Some(3),
						output_tokens: Some(2),
						..Default::default()
					}),
					model:      Some("m1".to_string()),
					synthetic:  false,
					step_index: 0,
				},
			}),
		];
		let snapshot = history_snapshot_from_events(&events);
		assert_eq!(snapshot.entries.len(), 2, "synthetic row not replayed: {:?}", snapshot.entries);
		assert_eq!(snapshot.entries[1].message.text, "answer");
		let turns = turn_summaries(&events);
		assert!(
			turns[0].usage.is_none(),
			"turn summary excludes synthetic child usage: {:?}",
			turns[0].usage
		);
		let real_usage = turns[1].usage.as_ref().expect("real turn usage");
		assert_eq!(real_usage.input_tokens, Some(3));
		assert_eq!(real_usage.output_tokens, Some(2));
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
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "ask".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(2, EventKind::AssistantMessage {
				turn_id: "t1".to_string(),
				data:    AssistantMessageData {
					text:       "answer".to_string(),
					tool_calls: Vec::new(),
					reasoning:  String::new(),
					usage:      Some(ModelUsage { input_tokens: Some(3), ..Default::default() }),
					model:      Some("m1".to_string()),
					synthetic:  false,
					step_index: 0,
				},
			}),
			event(3, EventKind::ContextCompacted {
				summary:             "summary".to_string(),
				compacted_until_seq: 2,
				tokens_before:       900,
				tokens_after:        120,
				model:               Some("m1".to_string()),
				usage:               Some(ModelUsage {
					input_tokens: Some(7),
					output_tokens: Some(2),
					..Default::default()
				}),
			}),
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
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "first ask".to_string(),
					prompt_id:   Some("p1".to_string()),
					attachments: Vec::new(),
				},
			}),
			event(2, EventKind::AssistantMessage {
				turn_id: "t1".to_string(),
				data:    AssistantMessageData {
					text:       "first answer".to_string(),
					tool_calls: Vec::new(),
					reasoning:  String::new(),
					usage:      None,
					model:      None,
					synthetic:  false,
					step_index: 0,
				},
			}),
			event(3, EventKind::UserMessage {
				turn_id: "t2".to_string(),
				data:    UserMessageData {
					text:        "second ask".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(4, EventKind::ContextCompacted {
				summary:             "goals: ship it".to_string(),
				compacted_until_seq: 2,
				tokens_before:       900,
				tokens_after:        120,
				model:               Some("m1".to_string()),
				usage:               None,
			}),
			event(5, EventKind::AssistantMessage {
				turn_id: "t2".to_string(),
				data:    AssistantMessageData {
					text:       "second answer".to_string(),
					tool_calls: Vec::new(),
					reasoning:  String::new(),
					usage:      None,
					model:      None,
					synthetic:  false,
					step_index: 0,
				},
			}),
		];
		let snapshot = history_snapshot_from_events(&events);
		assert_eq!(snapshot.entries.len(), 3);
		assert_eq!(snapshot.entries[0].message.role, MessageRole::User);
		assert!(
			snapshot.entries[0]
				.message
				.text
				.contains(COMPACTION_SUMMARY_PREFIX)
		);
		assert!(snapshot.entries[0].message.text.contains("goals: ship it"));
		assert!(
			snapshot.entries[0]
				.message
				.text
				.contains("<summary>\ngoals: ship it\n</summary>"),
			"summary fenced: {}",
			snapshot.entries[0].message.text
		);
		assert_eq!(snapshot.entries[1].message.text, "second ask");
		assert_eq!(snapshot.entries[2].message.text, "second answer");
		assert_eq!(snapshot.seqs(), vec![4, 3, 5]);
		// Summary parents to the compacted-until seq (2); kept tail
		// keeps folded parents (3's parent is 2, 5's parent is 3).
		assert_eq!(snapshot.entries[0].parent_seq, Some(2));
		assert_eq!(snapshot.entries[1].parent_seq, Some(2));
		assert_eq!(snapshot.entries[2].parent_seq, Some(3));
		// Dropped prompt stays idempotent.
		assert_eq!(snapshot.prompt_records["p1"].text, "first ask");
		// Timeline carries the divider row; stats count the compaction.
		let timeline = project_timeline(&events);
		assert!(matches!(
			timeline
				.iter()
				.find(|item| matches!(item, TimelineItem::Compaction { .. })),
			Some(TimelineItem::Compaction { seq: 4, tokens_before: 900, tokens_after: 120, .. })
		));
		assert_eq!(session_stats(&events).compactions, 1);
	}

	#[test]
	fn prompt_records_evict_oldest_journaled_beyond_bound() {
		let events: Vec<JournalEvent> = (1..=600u64)
			.map(|seq| {
				event(seq, EventKind::UserMessage {
					turn_id: format!("t{seq}"),
					data:    UserMessageData {
						text:        format!("ask {seq}"),
						prompt_id:   Some(format!("p{seq}")),
						attachments: Vec::new(),
					},
				})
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
		records.insert("queued".to_string(), PromptRecord {
			text:        "later".to_string(),
			turn_id:     "tq".to_string(),
			seq:         None,
			attachments: Vec::new(),
		});
		evict_oldest_prompt_records(&mut records);
		assert!(records.contains_key("queued"));
		assert_eq!(records.values().filter(|r| r.seq.is_some()).count(), MAX_PROMPT_RECORDS);
	}

	#[test]
	fn second_compaction_fold_drops_first_summary() {
		use crate::domain::{AssistantMessageData, MessageRole};
		let user = |seq: u64, turn: &str, text: &str, prompt_id: Option<&str>| {
			event(seq, EventKind::UserMessage {
				turn_id: turn.to_string(),
				data:    UserMessageData {
					text:        text.to_string(),
					prompt_id:   prompt_id.map(str::to_string),
					attachments: Vec::new(),
				},
			})
		};
		let assistant = |seq: u64, turn: &str, text: &str| {
			event(seq, EventKind::AssistantMessage {
				turn_id: turn.to_string(),
				data:    AssistantMessageData {
					text:       text.to_string(),
					tool_calls: Vec::new(),
					reasoning:  String::new(),
					usage:      None,
					model:      None,
					synthetic:  false,
					step_index: 0,
				},
			})
		};
		let compacted = |seq: u64, summary: &str, until: u64| {
			event(seq, EventKind::ContextCompacted {
				summary:             summary.to_string(),
				compacted_until_seq: until,
				tokens_before:       900,
				tokens_after:        120,
				model:               Some("m1".to_string()),
				usage:               None,
			})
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
		assert_eq!(snapshot.entries.len(), 2);
		assert_eq!(snapshot.entries[0].message.role, MessageRole::User);
		assert!(snapshot.entries[0].message.text.contains("goals: later"));
		assert_eq!(snapshot.entries[1].message.text, "third answer");
		assert_eq!(snapshot.seqs(), vec![8, 7]);
		assert_eq!(snapshot.entries[0].parent_seq, Some(6));
		assert_eq!(snapshot.entries[1].parent_seq, Some(6));
		assert_eq!(snapshot.prompt_records["p1"].text, "first ask");
	}

	#[test]
	fn sanitize_history_drops_blank_assistant_without_tool_calls() {
		use crate::domain::{MessageRole, ToolCall};

		let call = ToolCall {
			id:                "c1".to_string(),
			name:              "read".to_string(),
			arguments:         serde_json::json!({}),
			thought_signature: None,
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
			id:                id.to_string(),
			name:              "read".to_string(),
			arguments:         serde_json::json!({}),
			thought_signature: None,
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
			id:                id.to_string(),
			name:              "read".to_string(),
			arguments:         serde_json::json!({}),
			thought_signature: None,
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
			kind:        "image".to_string(),
			mime:        "image/png".to_string(),
			name:        None,
			data_base64: "AAAA".into(),
			staged_path: None,
		});
		assert_eq!(estimate_message_tokens(&message), 21 + 1200);
		message.attachments.push(Attachment {
			kind:        "file".to_string(),
			mime:        "text/plain".to_string(),
			name:        Some("a.txt".to_string()),
			data_base64: "MDEyMzQ1Njc4OWFiY2RlZg==".into(),
			staged_path: None,
		});
		// 16 decoded bytes / 4 = 4 tokens.
		assert_eq!(estimate_message_tokens(&message), 21 + 1200 + 4);
	}

	#[test]
	fn estimate_context_breakdown_classifies_and_sums_segments() {
		use crate::domain::{HistoryEntry, Message, MessageRole};

		let system_note = Message { role: MessageRole::System, ..Message::user("sys note") };
		let entries = vec![
			HistoryEntry::new(1, None, Message::user("hello"), 0),
			HistoryEntry::new(2, Some(1), Message::assistant("world", Vec::new()), 0),
			HistoryEntry::new(3, Some(2), Message::tool("c1", "result"), 0),
			HistoryEntry::new(4, Some(3), compaction_summary_message("earlier work"), 0),
			HistoryEntry::new(5, Some(4), system_note.clone(), 0),
		];
		let breakdown = estimate_context_breakdown(30, 120, &entries);
		assert!(breakdown.estimated);
		assert_eq!(breakdown.tools, 120);
		assert_eq!(
			breakdown.system,
			30 + estimate_message_tokens(&system_note),
			"system rows add to the latched blocks"
		);
		assert_eq!(
			breakdown.conversation,
			estimate_message_tokens(&entries[0].message)
				.saturating_add(estimate_message_tokens(&entries[1].message))
		);
		assert_eq!(breakdown.tool_results, estimate_message_tokens(&entries[2].message));
		assert_eq!(breakdown.summary, estimate_message_tokens(&entries[3].message));
		let total = breakdown
			.system
			.saturating_add(breakdown.tools)
			.saturating_add(breakdown.conversation)
			.saturating_add(breakdown.tool_results)
			.saturating_add(breakdown.summary);
		let expected = 30u64.saturating_add(120).saturating_add(
			entries
				.iter()
				.map(|entry| estimate_message_tokens(&entry.message))
				.sum::<u64>(),
		);
		assert_eq!(total, expected, "segments partition the estimated context");
		assert_eq!(estimate_context_blocks_tokens(&["x".repeat(40)]), 10);
		assert_eq!(estimate_text_tokens("12345678"), 2);
	}

	#[test]
	fn sanitize_entries_synthesized_result_parents_to_assistant_seq() {
		use crate::domain::{HistoryEntry, ToolCall};

		let call = ToolCall {
			id:                "c1".to_string(),
			name:              "read".to_string(),
			arguments:         serde_json::json!({}),
			thought_signature: None,
		};
		let entries = vec![
			HistoryEntry::new(1, None, Message::user("hi".to_string()), 0),
			HistoryEntry::new(2, Some(1), Message::assistant(String::new(), vec![call]), 0),
			// Orphan result (no contiguous window): dropped, and its
			// seq leaves with it; survivors keep their parents.
			HistoryEntry::new(3, Some(2), Message::tool("zz".to_string(), "orphan".to_string()), 0),
			HistoryEntry::new(4, Some(3), Message::user("next".to_string()), 0),
		];
		let sanitized = sanitize_history_entries(&entries);
		assert_eq!(sanitized.len(), 4);
		assert_eq!(sanitized[0].parent_seq, None);
		assert_eq!(sanitized[1].seq, 2);
		assert_eq!(sanitized[1].parent_seq, Some(1));
		// Synthesized missing result: seq and parent are the
		// assistant's seq (2), inserted before the next user row.
		assert_eq!(sanitized[2].seq, 2);
		assert_eq!(sanitized[2].parent_seq, Some(2));
		assert_eq!(sanitized[2].message.tool_call_id.as_deref(), Some("c1"));
		assert_eq!(sanitized[3].message.text, "next");
		assert_eq!(sanitized[3].seq, 4);
		// Kept rows retain folded parents even though the orphan
		// entry (seq 3) between them was dropped.
		assert_eq!(sanitized[3].parent_seq, Some(3));
	}

	#[test]
	fn empty_summary_fold_inserts_unavailable_marker() {
		use crate::domain::MessageRole;

		let events = vec![
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "first ask".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(2, EventKind::ContextCompacted {
				summary:             String::new(),
				compacted_until_seq: 1,
				tokens_before:       10,
				tokens_after:        0,
				model:               None,
				usage:               None,
			}),
		];
		let snapshot = history_snapshot_from_events(&events);
		assert_eq!(snapshot.entries.len(), 1);
		assert_eq!(snapshot.entries[0].message.role, MessageRole::User);
		assert_eq!(snapshot.entries[0].message.text, COMPACTION_SUMMARY_UNAVAILABLE);
		assert_eq!(snapshot.seqs(), vec![2]);
		assert_eq!(snapshot.entries[0].parent_seq, Some(1));
	}

	#[test]
	fn registry_new_deduplicates_by_name_keep_first() {
		use std::sync::Arc;

		use crate::tools::{ReadTool, WriteTool};

		let registry = ToolRegistry::new(vec![
			Arc::new(ReadTool) as Arc<dyn Tool>,
			Arc::new(ReadTool),
			Arc::new(WriteTool),
			Arc::new(ReadTool),
		]);
		let definitions = registry.definitions();
		let names: Vec<&str> = definitions.iter().map(|tool| tool.name.as_str()).collect();
		assert_eq!(names, ["read", "write"], "later duplicates dropped, order kept");
		assert!(registry.by_name("read").is_some());
	}

	#[test]
	fn registry_subset_is_fail_closed_and_ordered() {
		let full = crate::tools::shared_registry();
		let subset = full.subset(&["read", "write"]).expect("subset resolves");
		let names: Vec<String> = subset
			.definitions()
			.iter()
			.map(|tool| tool.name.clone())
			.collect();
		assert_eq!(names, ["read", "write"], "subset keeps caller order");
		assert_eq!(tool_definitions_for(&subset).len(), 2);
		let err = match full.subset(&["read", "no_such_tool"]) {
			Ok(_) => panic!("unknown name must fail closed"),
			Err(error) => error,
		};
		assert!(err.message.contains("no_such_tool"), "error names the tool: {err:?}");
		assert!(
			full
				.subset(&[])
				.expect("empty subset")
				.definitions()
				.is_empty()
		);
	}

	#[test]
	fn tool_definitions_include_search_slice_and_known_tools_match() {
		let definitions = tool_definitions();
		// Built once (LazyLock): repeated calls borrow the same slice.
		assert!(std::ptr::eq(definitions, tool_definitions()));
		let names: Vec<&str> = definitions.iter().map(|tool| tool.name.as_str()).collect();
		// Exact names in registry order (single order source:
		// `crate::tools::default_registry`).
		assert_eq!(names, [
			"read",
			"write",
			"edit",
			"apply_patch",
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
			"git",
			"web_fetch",
			"find",
			"retain",
			"recall",
			"reflect",
			"memory_edit",
			"session_search",
			"session_export",
		]);
		for expected in &names {
			assert!(ensure_known_tool(expected).is_ok(), "tool must be known: {expected}");
		}
		assert!(ensure_known_tool("no_such_tool").is_err());
	}

	#[test]
	fn turn_summaries_and_stats_fold_journal() {
		use crate::domain::{AssistantMessageData, ModelUsage, ToolResultData};

		let events = vec![
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "a".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(2, EventKind::AssistantMessage {
				turn_id: "t1".to_string(),
				data:    AssistantMessageData {
					text:       "ok".to_string(),
					tool_calls: vec![crate::domain::ToolCall {
						id:                "c1".to_string(),
						name:              "read".to_string(),
						arguments:         serde_json::json!({"path": "a.txt"}),
						thought_signature: None,
					}],
					reasoning:  String::new(),
					usage:      Some(ModelUsage {
						input_tokens:       Some(10),
						output_tokens:      Some(5),
						cache_read_tokens:  Some(2),
						cache_write_tokens: Some(1),
						reasoning_tokens:   None,
						ttft_ms:            Some(120),
						duration_ms:        Some(800),
						generation_ms:      None,
						cost:               Some(0.25),
						premium_requests:   Some(1),
					}),
					model:      Some("m1".to_string()),
					synthetic:  false,
					step_index: 0,
				},
			}),
			event(3, EventKind::ToolResult {
				turn_id: "t1".to_string(),
				data:    ToolResultData {
					call_id:             "c1".to_string(),
					name:                None,
					ok:                  false,
					content:             Some("boom".to_string()),
					error:               None,
					truncated:           false,
					external_content:    false,
					edit_context_before: None,
					edit_context_after:  None,
					details:             None,
					duration_ms:         None,
					step_index:          0,
				},
			}),
			event(4, EventKind::TurnFinished {
				turn_id: "t1".to_string(),
				data:    TurnFinishedData {
					status:  TurnStatus::Completed,
					error:   None,
					reason:  None,
					summary: None,
				},
			}),
			event(5, EventKind::UserMessage {
				turn_id: "t2".to_string(),
				data:    UserMessageData {
					text:        "b".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(6, EventKind::AssistantMessage {
				turn_id: "t2".to_string(),
				data:    AssistantMessageData {
					text:       "partial".to_string(),
					tool_calls: vec![],
					reasoning:  String::new(),
					usage:      Some(ModelUsage {
						input_tokens:       Some(3),
						output_tokens:      None,
						cache_read_tokens:  None,
						cache_write_tokens: None,
						reasoning_tokens:   None,
						ttft_ms:            Some(50),
						duration_ms:        Some(200),
						generation_ms:      None,
						cost:               Some(0.1),
						premium_requests:   None,
					}),
					model:      None,
					synthetic:  false,
					step_index: 0,
				},
			}),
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
		// Legacy write count folds into input; the fold never emits a
		// separate write counter.
		assert_eq!(usage0.input_tokens, Some(11));
		assert_eq!(usage0.cache_write_tokens, None);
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
		assert_eq!(stats.tokens_in, Some(14));
		assert_eq!(stats.tokens_out, Some(5));
		assert_eq!(stats.cache_read_tokens, Some(2));
		// total = in(14, incl. legacy write 1) + out(5) + cache-read(2).
		assert_eq!(stats.total_tokens, Some(21));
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
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "a".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(2, EventKind::AssistantMessage {
				turn_id: "t1".to_string(),
				data:    AssistantMessageData {
					text:       String::new(),
					tool_calls: vec![
						ToolCall {
							id:                "c1".to_string(),
							name:              "read".to_string(),
							arguments:         serde_json::json!({"path": "a.txt"}),
							thought_signature: None,
						},
						ToolCall {
							id:                "c2".to_string(),
							name:              "bash".to_string(),
							arguments:         serde_json::json!({"command": "ls"}),
							thought_signature: None,
						},
					],
					reasoning:  "plan".to_string(),
					usage:      None,
					model:      None,
					synthetic:  false,
					step_index: 0,
				},
			}),
			event(3, EventKind::ToolResult {
				turn_id: "t1".to_string(),
				data:    ToolResultData {
					call_id:             "c1".to_string(),
					name:                None,
					ok:                  true,
					content:             Some("file body".to_string()),
					error:               None,
					truncated:           false,
					external_content:    false,
					edit_context_before: None,
					edit_context_after:  None,
					details:             None,
					duration_ms:         None,
					step_index:          0,
				},
			}),
			event(4, EventKind::TurnFinished {
				turn_id: "t1".to_string(),
				data:    TurnFinishedData {
					status:  TurnStatus::Completed,
					error:   None,
					reason:  None,
					summary: None,
				},
			}),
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
			event(1, EventKind::UserMessage {
				turn_id: "t1".to_string(),
				data:    UserMessageData {
					text:        "ask".to_string(),
					prompt_id:   None,
					attachments: Vec::new(),
				},
			}),
			event(2, EventKind::AssistantMessage {
				turn_id: "t1".to_string(),
				data:    AssistantMessageData {
					text:       String::new(),
					tool_calls: vec![ToolCall {
						id:                "c1".to_string(),
						name:              "read".to_string(),
						arguments:         serde_json::json!({"path": "a.txt"}),
						thought_signature: None,
					}],
					reasoning:  String::new(),
					usage:      None,
					model:      None,
					synthetic:  false,
					step_index: 0,
				},
			}),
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
			event(2, EventKind::TurnFinished {
				turn_id: "t1".to_string(),
				data:    TurnFinishedData {
					status:  TurnStatus::Completed,
					error:   None,
					reason:  None,
					summary: None,
				},
			}),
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
			event(seq, EventKind::ToolResult {
				turn_id: "t1".to_string(),
				data:    ToolResultData {
					call_id: format!("c{seq}"),
					name: name.map(str::to_string),
					ok,
					content: None,
					error: None,
					truncated: false,
					external_content: false,
					edit_context_before: None,
					edit_context_after: None,
					details,
					duration_ms: None,
					step_index: 0,
				},
			})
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

	#[test]
	fn line_range_forms_parse() {
		let one = |sel: &str| parse_line_ranges(sel).expect("parse").expect("selector");
		assert_eq!(one("10"), vec![LineRange { start: 10, end: Some(10) }]);
		assert_eq!(one("10-20"), vec![LineRange { start: 10, end: Some(20) }]);
		assert_eq!(one("10-"), vec![LineRange { start: 10, end: None }]);
		assert_eq!(one("10+5"), vec![LineRange { start: 10, end: Some(14) }]);
		assert_eq!(one("10..20"), vec![LineRange { start: 10, end: Some(20) }]);
		assert_eq!(one("10.."), vec![LineRange { start: 10, end: None }]);
		assert_eq!(one("L10-L20"), vec![LineRange { start: 10, end: Some(20) }]);
		assert_eq!(one("l10+3"), vec![LineRange { start: 10, end: Some(12) }]);
		assert_eq!(LineRange { start: 10, end: Some(10) }.selector(), "10");
		assert_eq!(LineRange { start: 10, end: None }.selector(), "10-");
	}

	#[test]
	fn line_ranges_sort_merge_and_reject() {
		let parsed = parse_line_ranges("20-30,1-5,4-10,11-12")
			.expect("parse")
			.expect("selector");
		assert_eq!(parsed, vec![LineRange { start: 1, end: Some(12) }, LineRange {
			start: 20,
			end:   Some(30),
		},]);
		// An open-ended range absorbs everything after it.
		let open = parse_line_ranges("9-10,3-,5-6")
			.expect("parse")
			.expect("selector");
		assert_eq!(open, vec![LineRange { start: 3, end: None }]);
		for bad in ["0", "0-5", "5-3", "5+0", "5-0", "99999999999999999999999"] {
			assert!(parse_line_ranges(bad).is_err(), "{bad}");
		}
		assert!(
			parse_line_ranges("5-3")
				.expect_err("end before start")
				.message
				.contains("before its start")
		);
		assert!(
			parse_line_ranges("0-5")
				.expect_err("zero")
				.message
				.contains("1-based")
		);
		for literal in ["", "abc", "1x", "-3", "1,,2", "10:20", "10+", "10+L"] {
			assert_eq!(parse_line_ranges(literal).expect("parse"), None, "{literal}");
		}
		assert!(merge_line_ranges(&[]).is_err());
	}

	#[test]
	fn slice_read_ranges_slices_in_order_and_marks_past_eof_empty() {
		let text = "a\nb\nc\nd\n";
		let ranges = parse_line_ranges("3-4,1,99-100")
			.expect("parse")
			.expect("selector");
		let result = slice_read_ranges(text, &ranges).expect("slice");
		assert_eq!(result.total_lines, 4);
		assert_eq!(result.slices.len(), 3);
		assert_eq!(result.slices[0].content, "a\n");
		assert_eq!(result.slices[1].content, "c\nd\n");
		assert_eq!(result.slices[2].content, "");
		assert_eq!(result.content(), "a\nc\nd\n");
		assert_eq!(result.ranges(), vec![
			LineRange { start: 1, end: Some(1) },
			LineRange { start: 3, end: Some(4) },
			LineRange { start: 99, end: Some(100) },
		]);
	}

	struct CancelProbeWorkspace;

	#[async_trait::async_trait]
	impl Workspace for CancelProbeWorkspace {
		async fn read_text(
			&self,
			_path: &str,
			_offset: Option<i64>,
			_limit: Option<usize>,
		) -> Result<String> {
			Ok("body\n".to_string())
		}

		async fn write_text(&self, _path: &str, _content: &str) -> Result<()> {
			Ok(())
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Ok(())
		}
	}

	#[tokio::test]
	async fn workspace_cancelled_defaults_return_cancelled_when_signal_set() {
		let workspace = CancelProbeWorkspace;
		let (_tx, rx) = tokio::sync::watch::channel(false);
		assert_eq!(
			workspace
				.read_whole_cancelled("a.txt", rx.clone())
				.await
				.expect("whole"),
			BoundedFile::Whole("body\n".to_string())
		);
		let (_cancel_tx, cancelled) = tokio::sync::watch::channel(true);
		assert_eq!(
			workspace
				.read_text_cancelled("a.txt", None, None, cancelled.clone())
				.await
				.expect_err("cancelled")
				.code,
			ErrorCode::Cancelled
		);
		assert_eq!(
			workspace
				.read_ranges_cancelled(
					"a.txt",
					&[LineRange { start: 1, end: Some(1) }],
					cancelled.clone(),
				)
				.await
				.expect_err("cancelled")
				.code,
			ErrorCode::Cancelled
		);
		assert_eq!(
			workspace
				.read_whole_cancelled("a.txt", cancelled.clone())
				.await
				.expect_err("cancelled")
				.code,
			ErrorCode::Cancelled
		);
		assert_eq!(
			workspace
				.write_text_cancelled("a.txt", "x", cancelled.clone())
				.await
				.expect_err("cancelled")
				.code,
			ErrorCode::Cancelled
		);
		assert_eq!(
			workspace
				.edit_text_cancelled("a.txt", "x", "y", cancelled.clone())
				.await
				.expect_err("cancelled")
				.code,
			ErrorCode::Cancelled
		);
		assert_eq!(
			workspace
				.remove_file_cancelled("a.txt", cancelled.clone())
				.await
				.expect_err("cancelled")
				.code,
			ErrorCode::Cancelled
		);
	}
}
