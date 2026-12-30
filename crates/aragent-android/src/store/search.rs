//! Streaming cross-session journal search / export over the JSONL files
//! owned by [`JsonlSessionStore`]: bounded line-capped scans, recent
//! sessions first, cancellation checked between files and periodically
//! within a file. Runs on `spawn_blocking` (sync file IO).

use std::{
	fs::{self, File},
	io::BufReader,
	path::PathBuf,
};

use aragent_engine::{
	CancelSignal, SessionExportFormat, SessionHit, SessionSearchPort, floor_char_boundary,
};
use async_trait::async_trait;
use serde_json::Value;

use super::{
	JsonlSessionStore, MAX_HEADER_BYTES,
	journal::{MAX_EVENT_LINE_BYTES, read_line_capped},
	validate_session_id,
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
		if validate_session_id(session_id).is_err() {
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
	match value {
		Value::String(text) => Value::String(aragent_engine::secrets::redact_secrets(&text)),
		Value::Array(items) => Value::Array(items.into_iter().map(redact_export_value).collect()),
		Value::Object(map) => Value::Object(
			map.into_iter()
				.map(|(key, item)| {
					if aragent_engine::secrets::is_sensitive_key(&key) {
						(key, Value::String("<redacted>".to_string()))
					} else {
						(key, redact_export_value(item))
					}
				})
				.collect(),
		),
		other => other,
	}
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
					render_markdown_event(&mut out, &value);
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
		let dir = self.sessions_dir.clone();
		let query = query.to_string();
		let hits = tokio::task::spawn_blocking(move || search_sync(dir, query, limit, cancel))
			.await
			.map_err(|err| {
				aragent_engine::ApiError::internal(format!("session search task failed: {err}"))
			})?;
		Ok(hits)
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
	use std::io::Write as _;

	use aragent_engine::unique_id;

	use super::*;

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
}
