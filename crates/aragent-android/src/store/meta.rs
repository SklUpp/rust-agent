use std::{
	fs::{self, File},
	io::BufReader,
	path::{Path, PathBuf},
};

use aragent_engine::{EventKind, JournalEvent, SessionHeader, SessionSummary, TurnStatus};
use serde::{Deserialize, Serialize};

use super::{
	MAX_HEADER_BYTES, MAX_JOURNAL_BYTES, file_modified_ms,
	journal::{MAX_EVENT_LINE_BYTES, read_header_bounded, read_line_capped, read_line_into},
	set_file_mode, unique_id,
};

fn is_false(value: &bool) -> bool {
	!*value
}
/// Aggregated list metadata cached next to the journal (`<id>.meta.json`).
/// Written at create/open/rewind/fork and by the `session.list` heal path;
/// `session.list` trusts it only when its `journal_len` matches the journal
/// file size, otherwise the aggregates are recomputed with a bounded
/// streaming scan and the cache is rewritten. Appends advance only the
/// in-memory copy, so a stale sidecar self-heals on the next list.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SessionMeta {
	pub(crate) journal_len:      u64,
	pub(crate) title:            Option<String>,
	pub(crate) first_user_title: Option<String>,
	pub(crate) last_activity_at: Option<u64>,
	pub(crate) message_count:    u64,
	pub(crate) model:            Option<String>,
	#[serde(default, skip_serializing_if = "is_false")]
	pub(crate) pinned:           bool,
	#[serde(default, skip_serializing_if = "is_false")]
	pub(crate) archived:         bool,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) fork_of:          Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub(crate) last_turn_status: Option<String>,
	#[serde(default, skip_serializing_if = "is_false")]
	pub(crate) corrupt:          bool,
}

impl SessionMeta {
	pub(crate) fn empty(journal_len: u64) -> Self {
		Self {
			journal_len,
			title: None,
			first_user_title: None,
			last_activity_at: None,
			message_count: 0,
			model: None,
			pinned: false,
			archived: false,
			fork_of: None,
			last_turn_status: None,
			corrupt: false,
		}
	}

	/// Copies the sidecar-only UI flags (`pinned`/`archived`) and fork
	/// provenance across a rebuild from journal events: those fields
	/// cannot be derived from the journal, so healing must not drop them.
	pub(crate) fn adopt_durable(&mut self, prior: Option<&SessionMeta>) {
		if let Some(prior) = prior {
			self.pinned = prior.pinned;
			self.archived = prior.archived;
			self.fork_of = prior.fork_of.clone();
		}
	}

	pub(crate) fn apply(&mut self, kind: &EventKind, ts: u64) {
		self.last_activity_at = Some(ts);
		match kind {
			EventKind::UserMessage { data, .. } => {
				self.message_count += 1;
				if self.first_user_title.is_none() {
					self.first_user_title = title_from_user_text(&data.text);
				}
			},
			// Synthetic assistant rows are hidden by the folds: they
			// count neither as a message nor as the model's source.
			EventKind::AssistantMessage { data, .. } if !data.synthetic => {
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
			EventKind::TurnFinished { data, .. } => {
				self.last_turn_status = Some(turn_status_wire(data.status).to_string());
			},
			// Synthetic TTSR reminders (and other non-message kinds)
			// count neither as a message nor as the model's source,
			// like `SessionRenamed` above apart from its title effect;
			// `last_activity_at` still advances at the top of `apply`.
			EventKind::AssistantMessage { .. }
			| EventKind::ToolResult { .. }
			| EventKind::TtsrInjection { .. }
			| EventKind::ContextCompacted { .. }
			| EventKind::ContextMasked { .. } => {},
		}
	}

	pub(crate) fn summary_title(&self) -> Option<String> {
		self.title.clone().or_else(|| self.first_user_title.clone())
	}
}

/// Wire form of `last_turn_status`, matching `TurnStatus`'s serde
/// `rename_all = "snake_case"` representation.
fn turn_status_wire(status: TurnStatus) -> &'static str {
	match status {
		TurnStatus::Completed => "completed",
		TurnStatus::Cancelled => "cancelled",
		TurnStatus::Failed => "failed",
	}
}

pub(crate) fn meta_from_events(events: &[JournalEvent], journal_len: u64) -> SessionMeta {
	let mut meta = SessionMeta::empty(journal_len);
	for event in events {
		meta.apply(&event.kind, event.ts);
	}
	meta
}

pub(crate) fn meta_path_for(sessions_dir: &Path, session_id: &str) -> PathBuf {
	sessions_dir.join(format!("{session_id}.meta.json"))
}

pub(crate) fn read_meta(path: &Path) -> Option<SessionMeta> {
	let data = fs::read(path).ok()?;
	serde_json::from_slice(&data).ok()
}
/// Cache sidecar write: temp file + atomic rename, deliberately
/// without `sync_all`/`sync_dir` — the meta cache is advisory
/// (`journal_len` mismatch triggers recompute on list), so power
/// loss can at worst lose the cache, never journal data.
pub(crate) fn write_meta(path: &Path, meta: &SessionMeta) -> std::io::Result<()> {
	let tmp_path = path.with_extension(format!("{}.tmp", unique_id("meta")));
	let result = (|tmp_path: &Path| -> std::io::Result<()> {
		let data = serde_json::to_string(meta)
			.map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
		fs::write(tmp_path, data.as_bytes())?;
		set_file_mode(tmp_path);
		fs::rename(tmp_path, path)?;
		set_file_mode(path);
		Ok(())
	})(&tmp_path);
	if result.is_err() {
		let _ = fs::remove_file(&tmp_path);
	}
	result
}
/// Bounded streaming recomputation of list aggregates (self-heal path when
/// the sidecar cache is missing or stale): header and every event line are
/// read through caps, unparsable/oversized lines are skipped instead of
/// hiding the whole session. Aggregate semantics: latest rename wins, else
/// first user line as title, model of the last assistant that carries one;
/// latest-rename replay adapted from legacy title_change handling
/// (crates/aragent/src/rpc/session.rs:4015-4017).
pub(crate) fn compute_meta_parts(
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
pub(crate) fn load_meta_parts(
	sessions_dir: &Path,
	path: &Path,
	session_id: &str,
) -> Option<(SessionHeader, SessionMeta, Option<u64>, bool)> {
	let file_size_bytes = fs::metadata(path).map(|metadata| metadata.len()).ok();
	let oversized = file_size_bytes.is_some_and(|size| size > MAX_JOURNAL_BYTES);
	let meta_path = meta_path_for(sessions_dir, session_id);
	let cached = read_meta(&meta_path);
	let is_fresh = cached
		.as_ref()
		.is_some_and(|meta| file_size_bytes == Some(meta.journal_len));
	if is_fresh {
		if let Some(header) = read_header_bounded(path, session_id) {
			let mut meta = cached.expect("fresh sidecar meta");
			if meta.fork_of.is_none() {
				meta.fork_of = header.parent_session_id.clone();
			}
			let corrupt = meta.corrupt || oversized;
			return Some((header, meta, file_size_bytes, corrupt));
		}
	}
	let (header, mut meta, corrupt) = compute_meta_parts(path, session_id)?;
	meta.corrupt = corrupt;
	meta.adopt_durable(cached.as_ref());
	if meta.fork_of.is_none() {
		meta.fork_of = header.parent_session_id.clone();
	}
	if oversized {
		meta.last_turn_status = cached
			.as_ref()
			.and_then(|meta| meta.last_turn_status.clone());
	}
	if !oversized {
		let _ = write_meta(&meta_path, &meta);
	}
	Some((header, meta, file_size_bytes, corrupt || oversized))
}
/// Summary for a header-corrupt journal: identity from the (validated)
/// filename, timestamps/size from file metadata, title/activity/model
/// best-effort from the sidecar cache. Never reads the whole journal.
pub(crate) fn corrupt_summary(
	sessions_dir: &Path,
	path: &Path,
	session_id: &str,
) -> SessionSummary {
	let metadata = fs::metadata(path).ok();
	let file_size_bytes = metadata.as_ref().map(|metadata| metadata.len());
	let modified_ms = file_modified_ms(path);
	// Best-effort display fields only: bounded first-line JSON parse, no
	// validation, no rewrite — the journal stays corrupt and deletable.
	let header_value: Option<serde_json::Value> = File::open(path).ok().and_then(|file| {
		let mut reader = BufReader::with_capacity(8 * 1024, file);
		let line = read_line_capped(&mut reader, MAX_HEADER_BYTES as usize)??;
		serde_json::from_slice(&line).ok()
	});
	let workspace = header_value
		.as_ref()
		.and_then(|value| value.get("workspace"))
		.and_then(serde_json::Value::as_str)
		.unwrap_or_default()
		.to_string();
	let created_at = header_value
		.as_ref()
		.and_then(|value| value.get("created_at"))
		.and_then(serde_json::Value::as_u64)
		.filter(|created_at| *created_at > 0)
		.unwrap_or(modified_ms);
	let meta = read_meta(&meta_path_for(sessions_dir, session_id));
	let meta = meta.as_ref();
	SessionSummary {
		id: session_id.to_string(),
		created_at,
		workspace,
		title: meta.and_then(SessionMeta::summary_title),
		last_activity_at: meta
			.and_then(|meta| meta.last_activity_at)
			.filter(|ts| *ts > 0)
			.or_else(|| (modified_ms > 0).then_some(modified_ms)),
		file_size_bytes,
		message_count: meta.map(|meta| meta.message_count),
		model: meta.and_then(|meta| meta.model.clone()),
		pinned: meta.is_some_and(|meta| meta.pinned),
		archived: meta.is_some_and(|meta| meta.archived),
		fork_of: meta.and_then(|meta| meta.fork_of.clone()),
		parent_session_id: header_value
			.as_ref()
			.and_then(|value| value.get("parent_session_id"))
			.and_then(serde_json::Value::as_str)
			.map(str::to_string),
		last_turn_status: meta.and_then(|meta| meta.last_turn_status.clone()),
		corrupt: true,
	}
}
fn title_from_user_text(text: &str) -> Option<String> {
	let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
	Some(line.chars().take(80).collect())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn assistant(model: Option<&str>, synthetic: bool) -> EventKind {
		EventKind::AssistantMessage {
			turn_id: "t-1".to_string(),
			data:    aragent_engine::AssistantMessageData {
				text: String::new(),
				tool_calls: Vec::new(),
				reasoning: String::new(),
				usage: None,
				model: model.map(str::to_string),
				synthetic,
				step_index: 0,
			},
		}
	}

	#[test]
	fn synthetic_assistant_counts_neither_message_nor_model() {
		let mut meta = SessionMeta::empty(0);
		meta.apply(&assistant(Some("synthetic-model"), true), 5);
		assert_eq!(meta.message_count, 0);
		assert_eq!(meta.model, None);
		assert_eq!(meta.last_activity_at, Some(5));
		meta.apply(&assistant(Some("real-model"), false), 7);
		assert_eq!(meta.message_count, 1);
		assert_eq!(meta.model.as_deref(), Some("real-model"));
	}

	#[test]
	fn ttsr_injection_counts_neither_message_nor_model() {
		let mut meta = SessionMeta::empty(0);
		meta.apply(
			&EventKind::TtsrInjection {
				turn_id:   "t-1".to_string(),
				rules:     vec!["no-badword".to_string()],
				injection: "do not use badword".to_string(),
			},
			9,
		);
		assert_eq!(meta.message_count, 0);
		assert_eq!(meta.model, None);
		assert_eq!(meta.first_user_title, None);
		assert_eq!(meta.last_activity_at, Some(9));
	}

	#[test]
	fn corrupt_bool_defaults_false_for_legacy_sidecars_and_skips_false() {
		// Legacy sidecars predate the persisted verdict: no `corrupt` key.
		let legacy: SessionMeta = serde_json::from_str(
			r#"{"journal_len":3,"title":null,"first_user_title":null,"last_activity_at":null,"message_count":0,"model":null}"#,
		)
		.expect("legacy sidecar");
		assert!(!legacy.corrupt);
		let corrupt: SessionMeta = serde_json::from_str(
			r#"{"journal_len":3,"title":null,"first_user_title":null,"last_activity_at":null,"message_count":0,"model":null,"corrupt":true}"#,
		)
		.expect("corrupt sidecar");
		assert!(corrupt.corrupt);
		assert!(!SessionMeta::empty(0).corrupt);
		let healthy_json = serde_json::to_string(&SessionMeta::empty(0)).expect("healthy json");
		assert!(!healthy_json.contains("corrupt"), "false is skipped: {healthy_json}");
		let mut meta = SessionMeta::empty(0);
		meta.corrupt = true;
		let corrupt_json = serde_json::to_string(&meta).expect("corrupt json");
		assert!(corrupt_json.contains("\"corrupt\":true"), "true is kept: {corrupt_json}");
	}

	#[test]
	fn turn_finished_tracks_latest_status_in_turn_status_wire_form() {
		let finished = |status: TurnStatus| EventKind::TurnFinished {
			turn_id: "t-1".to_string(),
			data:    aragent_engine::TurnFinishedData {
				status,
				error: None,
				reason: None,
				summary: None,
			},
		};
		let mut meta = SessionMeta::empty(0);
		meta.apply(&finished(TurnStatus::Completed), 3);
		assert_eq!(meta.last_turn_status.as_deref(), Some("completed"));
		meta.apply(&finished(TurnStatus::Failed), 5);
		assert_eq!(meta.last_turn_status.as_deref(), Some("failed"));
		meta.apply(&finished(TurnStatus::Cancelled), 7);
		assert_eq!(meta.last_turn_status.as_deref(), Some("cancelled"));
		// Persisted wire spelling stays identical to the journal's own
		// `TurnStatus` serde representation.
		for status in [TurnStatus::Completed, TurnStatus::Cancelled, TurnStatus::Failed] {
			assert_eq!(
				serde_json::to_value(status).expect("status json"),
				serde_json::Value::String(turn_status_wire(status).to_string())
			);
		}
	}

	#[test]
	fn session_state_fields_default_for_legacy_sidecars_and_skip_empty() {
		// Sidecars predating pin/archive/fork/status carry none of the keys.
		let legacy: SessionMeta = serde_json::from_str(
			r#"{"journal_len":3,"title":null,"first_user_title":null,"last_activity_at":null,"message_count":0,"model":null}"#,
		)
		.expect("legacy sidecar");
		assert!(!legacy.pinned);
		assert!(!legacy.archived);
		assert!(legacy.fork_of.is_none());
		assert!(legacy.last_turn_status.is_none());
		let empty_json = serde_json::to_string(&SessionMeta::empty(0)).expect("empty json");
		for key in ["pinned", "archived", "fork_of", "last_turn_status"] {
			assert!(!empty_json.contains(key), "{key} skipped when default: {empty_json}");
		}
		let mut meta = SessionMeta::empty(0);
		meta.pinned = true;
		meta.archived = true;
		meta.fork_of = Some("s-src".to_string());
		meta.last_turn_status = Some("failed".to_string());
		let value = serde_json::to_value(&meta).expect("meta json");
		assert_eq!(value["pinned"], true);
		assert_eq!(value["archived"], true);
		assert_eq!(value["fork_of"], "s-src");
		assert_eq!(value["last_turn_status"], "failed");
	}
}
