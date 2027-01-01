//! ATT-45 7.3 external-content taint: deterministic session fold,
//! journal seeding, and rewind recompute (no LLM involved).

use std::sync::Arc;

use super::{staging::rewind_test_actor, *};

fn tool_result(seq: u64, name: &str, ok: bool, external_content: bool) -> JournalEvent {
	JournalEvent {
		seq,
		event_id: format!("ev-{seq}"),
		ts: seq,
		kind: EventKind::ToolResult {
			turn_id: "t-1".to_string(),
			data:    ToolResultData {
				call_id: "call-1".to_string(),
				name: Some(name.to_string()),
				ok,
				content: Some("fetched page".to_string()),
				error: None,
				truncated: false,
				external_content,
				edit_context_before: None,
				edit_context_after: None,
				details: None,
				duration_ms: None,
				step_index: 0,
			},
		},
	}
}

#[test]
fn successful_external_result_taints_stickily_and_seeds_from_journal() {
	let events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = rewind_test_actor("s-taint", events);
	assert!(!actor.external_content_tainted);

	actor.apply_history(&tool_result(1, "web_fetch", true, true));
	assert!(actor.external_content_tainted, "fetch result taints the session");

	// Compaction folds away earlier rows but never clears live taint:
	// the summary may carry the fetched content.
	actor.apply_history(&JournalEvent {
		seq:      2,
		event_id: "ev-2".to_string(),
		ts:       2,
		kind:     EventKind::ContextCompacted {
			summary:             "summary mentioning the page".to_string(),
			compacted_until_seq: 1,
			tokens_before:       100,
			tokens_after:        40,
			model:               Some("m1".to_string()),
			usage:               None,
		},
	});
	assert!(actor.external_content_tainted, "compaction must not untaint");

	// Reopen: exact journal recompute (flag path and legacy name path).
	let mut reopened = test_actor(&[]);
	reopened.seed_external_content_taint(&[tool_result(1, "web_fetch", true, true)]);
	assert!(reopened.external_content_tainted);
	let mut legacy = test_actor(&[]);
	legacy.seed_external_content_taint(&[tool_result(1, "mcp__srv__tool", true, false)]);
	assert!(legacy.external_content_tainted, "legacy mcp__* success taints by name");
	let mut failed_only = test_actor(&[]);
	failed_only.seed_external_content_taint(&[tool_result(1, "web_search", false, false)]);
	assert!(!failed_only.external_content_tainted, "failed fetch carries no body");
	let mut local_only = test_actor(&[]);
	local_only.seed_external_content_taint(&[tool_result(1, "read", true, false)]);
	assert!(!local_only.external_content_tainted, "local reads never taint");
}

#[tokio::test]
async fn rewind_before_fetch_untaints_and_rewind_after_keeps_taint() {
	let events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = rewind_test_actor("s-taint-rewind", Arc::clone(&events));
	actor
		.append_event(EventKind::UserMessage {
			turn_id: "t1".to_string(),
			data:    UserMessageData {
				text:        "first".to_string(),
				prompt_id:   Some("p1".to_string()),
				attachments: Vec::new(),
			},
		})
		.await
		.expect("append user");
	actor
		.append_event(EventKind::ToolResult {
			turn_id: "t1".to_string(),
			data:    ToolResultData {
				call_id:             "call-1".to_string(),
				name:                Some("web_fetch".to_string()),
				ok:                  true,
				content:             Some("fetched page".to_string()),
				error:               None,
				truncated:           false,
				external_content:    true,
				edit_context_before: None,
				edit_context_after:  None,
				details:             None,
				duration_ms:         None,
				step_index:          0,
			},
		})
		.await
		.expect("append fetch result");
	assert!(actor.external_content_tainted);

	// Rewind to the user message discards the fetch tail: untainted.
	actor
		.apply_rewind(1, RewindMode::ChatOnly)
		.await
		.expect("rewind chat_only");
	assert!(!actor.external_content_tainted, "discarded fetch must untaint");

	// Rewind to a boundary after the fetch keeps the fetched row in the
	// journal prefix, so the session stays tainted.
	let events = Arc::new(Mutex::new(Vec::new()));
	let mut kept = rewind_test_actor("s-taint-kept", Arc::clone(&events));
	kept
		.append_event(EventKind::UserMessage {
			turn_id: "t1".to_string(),
			data:    UserMessageData {
				text:        "first".to_string(),
				prompt_id:   Some("p1".to_string()),
				attachments: Vec::new(),
			},
		})
		.await
		.expect("append user");
	kept
		.append_event(EventKind::ToolResult {
			turn_id: "t1".to_string(),
			data:    ToolResultData {
				call_id:             "call-1".to_string(),
				name:                Some("web_fetch".to_string()),
				ok:                  true,
				content:             Some("fetched page".to_string()),
				error:               None,
				truncated:           false,
				external_content:    true,
				edit_context_before: None,
				edit_context_after:  None,
				details:             None,
				duration_ms:         None,
				step_index:          0,
			},
		})
		.await
		.expect("append fetch result");
	kept
		.append_event(EventKind::UserMessage {
			turn_id: "t2".to_string(),
			data:    UserMessageData {
				text:        "second".to_string(),
				prompt_id:   Some("p2".to_string()),
				attachments: Vec::new(),
			},
		})
		.await
		.expect("append second user");
	assert!(kept.external_content_tainted);
	kept
		.apply_rewind(3, RewindMode::ChatOnly)
		.await
		.expect("rewind after fetch");
	assert!(kept.external_content_tainted, "kept fetch must keep taint");
}

#[tokio::test]
async fn append_tool_result_failed_external_name_taints_only_with_explicit_flag() {
	let events = Arc::new(Mutex::new(Vec::new()));
	let mut actor = rewind_test_actor("s-taint-append", Arc::clone(&events));
	let cancel = tokio::sync::watch::channel(false).1;
	let call = |id: &str| ToolCall {
		id:                id.to_string(),
		name:              "web_fetch".to_string(),
		arguments:         json!({"url": "https://example.com"}),
		thought_signature: None,
	};

	// Failed external-name call whose error was generated locally carries
	// no external body; the ok gate keeps it from tainting permanently.
	let local_failure = ToolExecution::failed(ApiError::internal("blocked before fetch"));
	actor
		.append_tool_result("t1", &call("c-local"), &local_failure, false, &cancel)
		.await
		.expect("append local failure");
	assert!(!actor.external_content_tainted, "locally generated failure error must not taint");

	// A failure that explicitly carries external server content still
	// taints even with ok=false.
	let external_failure =
		ToolExecution::failed(ApiError::internal("upstream error body")).with_external_content(true);
	actor
		.append_tool_result("t1", &call("c-ext"), &external_failure, true, &cancel)
		.await
		.expect("append external failure");
	assert!(
		actor.external_content_tainted,
		"failed external call with explicit external_content must taint"
	);
}
