//! External-content hygiene for the engine: unicode cleanup of
//! untrusted text returned by `web_fetch` / `web_search` (and, in
//! Phase 8, MCP tools), plus the deterministic taint predicates the
//! memory gate uses. Pure functions only — no IO, no LLM calls.
//!
//! Taint model (ATT-45 Phase 7.3): a successful tool result from an
//! external-content source (`web_fetch`, `web_search`, or any
//! `mcp__*` tool) taints the whole session. The journaled
//! [`ToolResultData::external_content`] flag is the durable record;
//! [`events_contain_external_content`] recomputes the same verdict
//! from journal events on reopen/rewind, and
//! [`tool_result_is_external_content`] also recognizes legacy
//! journals that predate the flag by successful tool name. While a
//! session is tainted and `memory.allow_from_external_content` is
//! false, memory writes (`retain`, `memory_edit` update) are blocked
//! by [`external_content_write_block`] — deletes stay allowed.
//!
//! Scope boundary: taint is a property of the owning session's
//! journal. Cross-session surfaces (`session_search`, `session_export`,
//! artifacts owned by another session) and user-pasted content are
//! outside this model; the gate stops the direct fetch-to-memory path,
//! not whole-system information flow.

use std::borrow::Cow;

use crate::domain::{ApiError, ErrorCode, JournalEvent, ToolResultData};

/// Whether `ch` is an invisible/bidi control character that external
/// text must not carry into the model's context: Unicode tag
/// characters (U+E0000..U+E007F, the invisible-ASCII smuggling
/// range), zero-width characters, bidi embeddings/overrides and
/// isolates, the word joiner / invisible operators, the BOM, the
/// soft hyphen, and the Arabic letter mark / Mongolian vowel
/// separator. Newlines, tabs, and ordinary text always pass.
#[must_use]
pub fn is_external_invisible_control(ch: char) -> bool {
	let cp = ch as u32;
	(0xe0000..=0xe007f).contains(&cp)
		|| matches!(
			cp,
			0x00AD | 0x061C | 0x180E | 0xFEFF
				| 0x200B..=0x200F
				| 0x202A..=0x202E
				| 0x2060..=0x2064
				| 0x2066..=0x2069
		)
}

/// Strip invisible/bidi control characters (see
/// [`is_external_invisible_control`]) from external text, retaining
/// newlines and all other text. Borrows the input unchanged when it
/// contains no removable character, so clean output costs no
/// allocation.
#[must_use]
pub fn strip_external_invisible(text: &str) -> Cow<'_, str> {
	if !text.chars().any(is_external_invisible_control) {
		return Cow::Borrowed(text);
	}
	Cow::Owned(
		text
			.chars()
			.filter(|ch| !is_external_invisible_control(*ch))
			.collect(),
	)
}

/// Owned convenience wrapper around [`strip_external_invisible`] for
/// callers that already hold a `String` (and for future MCP wiring).
///
/// Note this also removes U+200D (ZWJ), which changes the rendering
/// of some emoji sequences but not their meaning; prompt-injection
/// smuggling via invisible characters is the worse failure mode.
#[must_use]
pub fn strip_external_invisible_owned(text: String) -> String {
	match strip_external_invisible(&text) {
		Cow::Borrowed(_) => text,
		Cow::Owned(cleaned) => cleaned,
	}
}

/// Whether results from the named tool count as external content:
/// the engine's own `web_fetch` / `web_search`, plus every future
/// MCP tool (names carry the `mcp__<server>__<tool>` prefix, Phase 8).
#[must_use]
pub fn is_external_content_tool_name(name: &str) -> bool {
	matches!(name, "web_fetch" | "web_search") || name.starts_with("mcp__")
}

/// Whether one journaled tool result marks its session tainted: the
/// durable `external_content` flag, or — for journals written before
/// the flag existed — a successful result from an external-content
/// tool name. Failed results never taint (they carry no fetched
/// body).
#[must_use]
pub fn tool_result_is_external_content(data: &ToolResultData) -> bool {
	data.external_content
		|| (data.ok
			&& data
				.name
				.as_deref()
				.is_some_and(is_external_content_tool_name))
}

/// Deterministic taint recompute over a journal prefix: true when
/// any event is an external-content tool result. Used on session
/// reopen (full journal, including events a compaction fold later
/// dropped from history — the content may live on in the summary)
/// and on rewind (the kept prefix only, so discarding the tail that
/// fetched the page untaints the session).
#[must_use]
pub fn events_contain_external_content(events: &[JournalEvent]) -> bool {
	events.iter().any(|event| {
		matches!(&event.kind, crate::domain::EventKind::ToolResult { data, .. } if tool_result_is_external_content(data))
	})
}

/// The blocked-memory-write error while a session is tainted and
/// `memory.allow_from_external_content` is false; `None` when the
/// write may proceed. `tool` names the blocked write (`retain` /
/// `memory_edit`) in the message.
#[must_use]
pub fn external_content_write_block(
	tool: &str,
	tainted: bool,
	allow_from_external_content: bool,
) -> Option<ApiError> {
	if tainted && !allow_from_external_content {
		Some(ApiError::new(
			ErrorCode::Denied,
			format!(
				"{tool} blocked: this session contains external content (web_fetch/web_search/MCP \
				 output) and memory.allow_from_external_content is false; set \
				 memory.allow_from_external_content = true to allow memory writes"
			),
		))
	} else {
		None
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::domain::EventKind;

	fn result(name: &str, ok: bool, external_content: bool) -> ToolResultData {
		ToolResultData {
			call_id: "c1".to_string(),
			name: Some(name.to_string()),
			ok,
			content: Some("body".to_string()),
			error: None,
			truncated: false,
			external_content,
			edit_context_before: None,
			edit_context_after: None,
			details: None,
			duration_ms: None,
			step_index: 0,
		}
	}

	#[test]
	fn strips_tag_zero_width_and_bidi_controls() {
		// Tag chars U+E0001/U+E0041, ZWSP/ZWNJ/ZWJ/word joiner, BOM,
		// soft hyphen, bidi embedding/override/isolate controls.
		let dirty = concat!(
			"a\u{E0001}b\u{E0041}c\u{200B}d\u{200C}e\u{200D}f\u{2060}g\u{FEFF}h\u{00AD}i",
			"\u{202A}j\u{202E}k\u{2066}l\u{2069}\u{200F}\u{200E}\u{2061}\u{2064}m",
		);
		assert_eq!(strip_external_invisible(dirty).as_ref(), "abcdefghijklm");
		// Range endpoints are covered too.
		assert_eq!(strip_external_invisible("\u{E0000}x\u{E007F}").as_ref(), "x");
		assert_eq!(strip_external_invisible("\u{202B}\u{202C}\u{202D}\u{2067}\u{2068}").as_ref(), "");
	}

	#[test]
	fn preserves_normal_text_and_newlines() {
		let clean = "Hello w\u{00F6}rld\nsecond line\ttabbed\r\nemoji \u{2764}\u{FE0F} end";
		assert_eq!(strip_external_invisible(clean).as_ref(), clean);
		assert!(matches!(strip_external_invisible(clean), Cow::Borrowed(_)));
		assert_eq!(strip_external_invisible_owned(clean.to_string()), clean);
		assert_eq!(strip_external_invisible_owned("a\u{200B}b".to_string()), "ab");
	}

	#[test]
	fn tool_names_classify_external_sources() {
		assert!(is_external_content_tool_name("web_fetch"));
		assert!(is_external_content_tool_name("web_search"));
		assert!(is_external_content_tool_name("mcp__srv__tool"));
		assert!(!is_external_content_tool_name("read"));
		assert!(!is_external_content_tool_name("retain"));
		assert!(!is_external_content_tool_name("mcp"));
	}

	#[test]
	fn taint_comes_from_flag_or_successful_external_name() {
		assert!(tool_result_is_external_content(&result("web_fetch", true, false)));
		assert!(tool_result_is_external_content(&result("mcp__s__t", true, false)));
		assert!(tool_result_is_external_content(&result("read", true, true)));
		assert!(!tool_result_is_external_content(&result("web_fetch", false, false)));
		assert!(!tool_result_is_external_content(&result("read", true, false)));
	}

	#[test]
	fn events_taint_recompute_matches_prefix() {
		let journal = |data: ToolResultData| JournalEvent {
			seq:      1,
			event_id: String::new(),
			ts:       0,
			kind:     EventKind::ToolResult { turn_id: "t1".to_string(), data },
		};
		let fetched = journal(result("web_fetch", true, true));
		let read = journal(result("read", true, false));
		assert!(events_contain_external_content(&[read.clone(), fetched.clone()]));
		assert!(!events_contain_external_content(&[read]));
		assert!(!events_contain_external_content(&[]));
		// Legacy journal (no flag) still taints via the tool name.
		assert!(events_contain_external_content(&[journal(result("web_search", true, false))]));
	}

	#[test]
	fn write_block_only_when_tainted_and_disallowed() {
		let blocked = external_content_write_block("retain", true, false).expect("blocked");
		assert_eq!(blocked.code, ErrorCode::Denied);
		assert!(
			blocked
				.message
				.contains("memory.allow_from_external_content"),
			"{}",
			blocked.message
		);
		assert!(external_content_write_block("retain", false, false).is_none());
		assert!(external_content_write_block("retain", true, true).is_none());
		assert!(external_content_write_block("memory_edit", false, true).is_none());
	}
}
