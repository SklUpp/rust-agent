use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::domain::{
	AgentEvent, ApiError, Attachment, ErrorCode, ModelInfo, PendingGateView, Result, RewindMode,
	SessionSnapshot, SessionSummary,
};

/// Hard cap for the `session.rewind_preview` diff text (64 KiB).
pub const REWIND_PREVIEW_MAX_BYTES: usize = 64 * 1024;

/// Bound a rewind diff preview to [`REWIND_PREVIEW_MAX_BYTES`],
/// truncating on a UTF-8 char boundary. Returns the kept text and
/// whether anything was dropped.
#[must_use]
pub fn truncate_rewind_preview(diff: &str) -> (String, bool) {
	if diff.len() <= REWIND_PREVIEW_MAX_BYTES {
		return (diff.to_owned(), false);
	}
	let mut end = REWIND_PREVIEW_MAX_BYTES;
	while !diff.is_char_boundary(end) {
		end -= 1;
	}
	(diff[..end].to_owned(), true)
}

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandEnvelope {
	#[serde(default)]
	pub v:      Option<u32>,
	#[serde(default)]
	pub id:     String,
	pub method: String,
	#[serde(default)]
	pub params: Value,
}

#[derive(Debug, Serialize)]
struct WireResponse<'a> {
	v:      u32,
	id:     &'a str,
	ok:     bool,
	#[serde(skip_serializing_if = "Option::is_none")]
	result: Option<Value>,
	#[serde(skip_serializing_if = "Option::is_none")]
	error:  Option<&'a ApiError>,
}

/// Parse one command frame and validate its envelope version.
pub fn parse_command(raw: &str) -> std::result::Result<CommandEnvelope, (String, ApiError)> {
	let envelope: CommandEnvelope = serde_json::from_str(raw).map_err(|error| {
		(String::new(), ApiError::invalid_request(format!("invalid command JSON: {error}")))
	})?;
	if envelope.v != Some(PROTOCOL_VERSION) {
		let message = match envelope.v {
			Some(version) => format!("unsupported protocol version: {version}"),
			None => "missing protocol version".to_string(),
		};
		return Err((envelope.id, ApiError::invalid_request(message)));
	}
	Ok(envelope)
}

pub fn parse_params<T: DeserializeOwned>(params: Value) -> Result<T> {
	serde_json::from_value(params)
		.map_err(|error| ApiError::invalid_request(format!("invalid params: {error}")))
}

#[must_use]
pub fn encode_response(id: &str, result: std::result::Result<Value, ApiError>) -> String {
	let (ok, value, error) = match result {
		Ok(value) => (true, Some(value), None),
		Err(error) => (false, None, Some(error)),
	};
	let response =
		WireResponse { v: PROTOCOL_VERSION, id, ok, result: value, error: error.as_ref() };
	serde_json::to_string(&response).unwrap_or_else(|_| {
		r#"{"v":1,"id":"","ok":false,"error":{"code":"Internal","message":"serialize failed"}}"#
			.to_string()
	})
}

#[must_use]
pub fn encode_error(id: &str, error: ApiError) -> String {
	encode_response(id, Err(error))
}

/// Serialize a typed `*Result` into the `Value` the dispatch transport
/// carries. Field declaration order is the wire order (the workspace
/// `serde_json` keeps insertion order), so results stay byte-identical
/// to the former hand-built `json!` literals they replace.
pub fn result_value<T: Serialize>(result: T) -> Result<Value> {
	serde_json::to_value(result)
		.map_err(|error| ApiError::internal(format!("serialize result: {error}")))
}

#[derive(Debug, Serialize)]
struct WireEvent<'a> {
	v:     u32,
	kind:  &'static str,
	#[serde(flatten)]
	event: &'a AgentEvent,
}

#[must_use]
pub fn encode_event(event: &AgentEvent) -> String {
	let wire = WireEvent { v: PROTOCOL_VERSION, kind: "event", event };
	serde_json::to_string(&wire)
		.unwrap_or_else(|_| r#"{"v":1,"kind":"event","type":"protocol.error"}"#.to_string())
}

pub fn parse_id_only(raw: &str) -> String {
	serde_json::from_str::<Value>(raw)
		.ok()
		.and_then(|value| {
			value
				.get("id")
				.and_then(Value::as_str)
				.map(ToOwned::to_owned)
		})
		.unwrap_or_default()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionCreateParams {
	#[serde(default)]
	pub workspace: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionOpenParams {
	pub session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionDeleteParams {
	pub session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRenameParams {
	pub session_id: String,
	pub title:      String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionForkParams {
	pub session_id: String,
	#[serde(default)]
	pub at_seq:     Option<u64>,
}

/// `session.rewind`: rewind this session at the user message `seq`.
/// `mode` defaults to `both` (journal truncation + file restore);
/// `chat_only` truncates the journal only; `files_only` restores files
/// only without touching the journal.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRewindParams {
	pub session_id: String,
	pub seq:        u64,
	#[serde(default)]
	pub mode:       RewindMode,
}

/// `session.rewind_preview`: bounded (≤64 KiB) diff of the files that
/// `session.rewind` would restore from the checkpoint at `seq`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRewindPreviewParams {
	pub session_id: String,
	pub seq:        u64,
}

/// `session.compact`: manual single-flight compaction of the active
/// session. `model` is used as the summarizer only when no
/// `fast_model` is configured (`fast_model` always wins, as in
/// automatic compaction).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionCompactParams {
	pub session_id: String,
	#[serde(default)]
	pub model:      Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SessionCompactResult {
	pub session_id: String,
	/// Whether a compaction summary was journaled (history shrank).
	pub compacted:  bool,
}

/// `session.status`: read-only liveness probe for the active
/// session's actor (running turn id when busy). Never opens,
/// closes, or otherwise disturbs the active session.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionStatusParams {
	pub session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnPromptParams {
	pub session_id:        String,
	pub prompt_id:         String,
	pub text:              String,
	pub model:             String,
	/// Additive: absent on legacy frames, decodes to empty.
	#[serde(default)]
	pub attachments:       Vec<Attachment>,
	/// Additive: absent on legacy frames, decodes to `None`.
	#[serde(default)]
	pub thinking_level:    Option<String>,
	/// Additive: absent on legacy frames, decodes to `None`.
	#[serde(default)]
	pub max_output_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnCancelParams {
	#[serde(default)]
	pub session_id: Option<String>,
}

/// `queue.list`: snapshot of not-yet-journaled prompts (steers /
/// follow-ups) of the active session, FIFO order. `session_id` absent
/// targets the active session, like `turn.cancel`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueListParams {
	#[serde(default)]
	pub session_id: Option<String>,
}

/// `queue.drop`: remove one queued (not yet journaled) prompt by id.
/// Absorbed/journaled prompts are unaffected (`dropped: false`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueDropParams {
	#[serde(default)]
	pub session_id: Option<String>,
	pub prompt_id:  String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalRespondParams {
	pub request_id:      String,
	pub allow:           bool,
	/// When non-empty (with `allow`), remember these patterns.
	#[serde(default)]
	pub always_patterns: Vec<String>,
	/// When present, deny with this feedback for the model/user.
	#[serde(default)]
	pub deny_reason:     Option<String>,
}

/// `ask.respond`: answer one `ask.requested` prompt. `answers` carries one
/// entry per question (id + selected labels and/or free text);
/// `cancelled: true` dismisses instead. Mirrors `approval.respond`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskRespondParams {
	pub request_id: String,
	#[serde(default)]
	pub answers:    Vec<crate::domain::AskAnswer>,
	#[serde(default)]
	pub cancelled:  bool,
}

/// `policy.set`: install a permission-mode preset on the live
/// policy handle. `mode` is the lowercase wire name; unknown
/// values are rejected before touching the policy.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicySetParams {
	pub mode: String,
}

/// Typed RPC results (C2). One struct per method response; field order
/// and `skip_serializing_if` attributes reproduce the exact wire JSON
/// of the hand-built literals these replaced (pinned by snapshot tests
/// below). `session.create`/`session.open`/`session.fork` share
/// [`SessionResult`]; `turn.cancel`, `approval.respond`, and
/// `ask.respond` share [`EmptyResult`].
#[derive(Debug, Serialize)]
pub struct SessionListResult {
	pub sessions: Vec<SessionSummary>,
}

#[derive(Debug, Serialize)]
pub struct SessionResult {
	pub session: SessionSnapshot,
	/// Attachment limits (SSOT for UI validation).
	/// `#[serde(default)]` drives only the Kotlin DTO generator default.
	#[serde(default)]
	pub limits:  SessionLimits,
}

/// Attachment caps reported to clients on session open/create/fork.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLimits {
	pub max_attachments:             usize,
	pub max_attachment_bytes:        usize,
	pub max_attachment_name_chars:   usize,
	pub max_staged_attachment_bytes: usize,
}

impl SessionLimits {
	pub fn current() -> Self {
		Self {
			max_attachments:             crate::domain::MAX_ATTACHMENTS,
			max_attachment_bytes:        crate::domain::MAX_ATTACHMENT_BYTES,
			max_attachment_name_chars:   crate::domain::MAX_ATTACHMENT_NAME_CHARS,
			max_staged_attachment_bytes: crate::domain::MAX_STAGED_ATTACHMENT_BYTES,
		}
	}
}

#[derive(Debug, Serialize)]
pub struct SessionDeleteResult {
	pub deleted: bool,
}

#[derive(Debug, Serialize)]
pub struct SessionRenameResult {
	pub session_id: String,
	pub title:      String,
}

#[derive(Debug, Serialize)]
pub struct SessionRewindResult {
	pub session_id: String,
	pub seq:        u64,
	pub text:       String,
}

#[derive(Debug, Serialize)]
pub struct SessionRewindPreviewResult {
	pub session_id:           String,
	pub seq:                  u64,
	pub diff:                 String,
	pub truncated:            bool,
	/// Nested repositories skipped by the checkpoint capture; restoring
	/// files will leave these directories untouched. Omitted when empty.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub skipped_nested_repos: Vec<String>,
}

/// `session.status` result. `turn_id` is double-optional to keep the
/// wire byte-identical: outer `None` omits the key (no active session /
/// unanswered actor shapes), `Some(None)` serializes explicit `null`
/// (answered idle actor), `Some(Some(id))` while running.
#[derive(Debug, Serialize)]
pub struct SessionStatusResult {
	pub running:                   bool,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub turn_id:                   Option<Option<String>>,
	pub active:                    bool,
	pub matched:                   bool,
	/// Outstanding approval/ask gates for this session, sorted by
	/// `request_id`. Omitted when empty so existing status shapes
	/// stay byte-identical.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub pending_gates:             Vec<PendingGateView>,
	/// Visible project-hook warnings (untrusted/broken file, shell warns).
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub hook_warnings:             Vec<crate::hooks::HookWarning>,
	/// `Some(true)` when the project hooks changed after this session
	/// snapshotted them (NextSession pending badge; omitted otherwise).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub hook_pending_next_session: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HooksSetEnabledParams {
	pub session_id: String,
	pub enabled:    bool,
}

/// `hooks.trust` params: confirm trust for the session's current
/// project-hooks snapshot (recorded by the host loader).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HooksTrustParams {
	pub session_id: String,
}

#[derive(Debug, Serialize)]
pub struct TurnPromptResult {
	pub turn_id: String,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub seq:     Option<u64>,
}

/// One `queue.list` entry. `attachments` is omitted when empty, like
/// the hand-built view it replaces.
#[derive(Debug, Serialize)]
pub struct QueueEntryResult {
	pub prompt_id:   String,
	pub text:        String,
	pub turn_id:     String,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub attachments: Vec<Attachment>,
}

#[derive(Debug, Serialize)]
pub struct QueueListResult {
	pub queue: Vec<QueueEntryResult>,
}

#[derive(Debug, Serialize)]
pub struct QueueDropResult {
	pub prompt_id: String,
	pub dropped:   bool,
}

#[derive(Debug, Serialize)]
pub struct ModelsListResult {
	pub models: Vec<ModelInfo>,
}

#[derive(Debug, Serialize)]
pub struct EmptyResult {}

/// `policy.set` reply: the mode now in force.
#[derive(Debug, Serialize)]
pub struct PolicySetResult {
	pub mode: String,
}

/// `mcp.list` result: every configured MCP server with its trust,
/// enablement, tool roster and warnings (ATT-45 8.2/8.3). Field
/// order is the wire order; snake_case names match the Android
/// DTO generator's camel-case mapping (`trust_hash` → `trustHash`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpListResult {
	#[serde(default)]
	pub servers: Vec<McpServerView>,
}

/// One configured MCP server as shown by `mcp.list`. `status` is the
/// wire key the UI normalizes (`ready`/`disabled`/`untrusted`/
/// `error`/`pending_restart`); `rug_pull` marks a tool-set hash
/// change after trust.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpServerView {
	pub id:         String,
	#[serde(default)]
	pub transport:  String,
	#[serde(default)]
	pub url:        Option<String>,
	#[serde(default)]
	pub command:    Option<String>,
	#[serde(default)]
	pub enabled:    bool,
	#[serde(default)]
	pub trusted:    bool,
	#[serde(default)]
	pub trust_hash: Option<String>,
	#[serde(default)]
	pub status:     String,
	#[serde(default)]
	pub tools:      Vec<McpToolView>,
	#[serde(default)]
	pub error:      Option<String>,
	#[serde(default)]
	pub rug_pull:   bool,
	#[serde(default)]
	pub warnings:   Vec<McpWarningView>,
}

/// One tool advertised by an MCP server (`mcp.list` roster). `name`
/// is the raw server-side name; `exposed_name` is the engine tool
/// name (`mcp__<server>__<tool>`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpToolView {
	pub name:         String,
	#[serde(default)]
	pub exposed_name: String,
	#[serde(default)]
	pub description:  String,
	#[serde(default)]
	pub enabled:      bool,
	#[serde(default)]
	pub denied:       bool,
}

/// One MCP warning banner entry (`mcp_untrusted`, `mcp_rug_pull`, …).
/// `hash`/`expected_hash` carry the observed/trusted snapshot hashes
/// when the warning is hash-related.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpWarningView {
	pub code:          String,
	#[serde(default)]
	pub server:        String,
	#[serde(default)]
	pub message:       String,
	#[serde(default)]
	pub hash:          Option<String>,
	#[serde(default)]
	pub expected_hash: Option<String>,
}

/// `mcp.list` params: intentionally empty (roster has no options).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpListParams {}

/// `mcp.set_enabled` params.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpSetEnabledParams {
	pub server:  String,
	pub enabled: bool,
}

/// `mcp.trust` params: `expected_hash` must equal the server's
/// current snapshot hash exactly (the port enforces the match).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpTrustParams {
	pub server:        String,
	pub expected_hash: String,
}

/// `mcp.refresh` params: `server` absent refreshes every server.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpRefreshParams {
	#[serde(default)]
	pub server: Option<String>,
}

pub fn invalid_method(method: &str) -> ApiError {
	ApiError::new(ErrorCode::InvalidRequest, format!("unknown method: {method}"))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn command_envelope_requires_version_one() {
		assert!(parse_command(r#"{"v":1,"id":"1","method":"session.list"}"#).is_ok());
		let (id, error) = parse_command(r#"{"id":"2","method":"session.list"}"#)
			.expect_err("missing version must fail");
		assert_eq!(id, "2");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(parse_command(r#"{"v":2,"id":"3","method":"session.list"}"#).is_err());
		assert!(parse_command(r#"{"v":"1","id":"4","method":"session.list"}"#).is_err());
	}

	#[test]
	fn command_envelope_rejects_unknown_fields() {
		let (id, error) = parse_command(r#"{"v":1,"id":"9","method":"session.list","bogus":1}"#)
			.expect_err("unknown envelope field must fail");
		// Deserialization fails before `id` can be extracted.
		assert_eq!(id, "");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(error.message.contains("bogus"), "error: {}", error.message);
		assert!(error.message.contains("unknown field"), "error: {}", error.message);
	}

	#[test]
	fn all_params_accept_minimal_and_reject_unknown_fields() {
		macro_rules! check {
			($t:ty, $valid:expr) => {{
				let valid: Value = serde_json::from_str($valid).expect("valid json");
				assert!(
					parse_params::<$t>(valid.clone()).is_ok(),
					concat!(stringify!($t), " minimal must parse")
				);
				let mut unknown = valid.as_object().expect("object").clone();
				unknown.insert("__bogus__".to_string(), serde_json::json!(1));
				let error = parse_params::<$t>(Value::Object(unknown))
					.expect_err(concat!(stringify!($t), " must reject unknown fields"));
				assert!(
					error.message.contains("__bogus__") && error.message.contains("unknown field"),
					"{} error: {}",
					stringify!($t),
					error.message
				);
			}};
		}
		check!(SessionCreateParams, "{}");
		check!(SessionOpenParams, r#"{"session_id":"s"}"#);
		check!(SessionDeleteParams, r#"{"session_id":"s"}"#);
		check!(SessionRenameParams, r#"{"session_id":"s","title":"t"}"#);
		check!(SessionForkParams, r#"{"session_id":"s"}"#);
		check!(SessionRewindParams, r#"{"session_id":"s","seq":1}"#);
		check!(SessionRewindPreviewParams, r#"{"session_id":"s","seq":1}"#);
		check!(SessionStatusParams, r#"{"session_id":"s"}"#);
		check!(TurnPromptParams, r#"{"session_id":"s","prompt_id":"p","text":"hi","model":"m"}"#);
		check!(TurnCancelParams, "{}");
		check!(QueueListParams, "{}");
		check!(QueueDropParams, r#"{"prompt_id":"p"}"#);
		check!(ApprovalRespondParams, r#"{"request_id":"r","allow":true}"#);
		check!(AskRespondParams, r#"{"request_id":"r"}"#);
	}

	#[test]
	fn session_rewind_mode_defaults_to_both_and_parses_wire_names() {
		let params = parse_params::<SessionRewindParams>(serde_json::json!({
			"session_id": "s",
			"seq": 1
		}))
		.expect("minimal rewind params");
		assert_eq!(params.mode, RewindMode::Both);
		for (wire, expected) in [
			("both", RewindMode::Both),
			("chat_only", RewindMode::ChatOnly),
			("files_only", RewindMode::FilesOnly),
		] {
			let params = parse_params::<SessionRewindParams>(serde_json::json!({
				"session_id": "s",
				"seq": 1,
				"mode": wire
			}))
			.unwrap_or_else(|error| panic!("mode {wire}: {}", error.message));
			assert_eq!(params.mode, expected);
		}
		let error = parse_params::<SessionRewindParams>(serde_json::json!({
			"session_id": "s",
			"seq": 1,
			"mode": "bogus"
		}))
		.expect_err("unknown rewind mode must be rejected");
		assert!(error.message.contains("bogus"), "error: {}", error.message);
	}

	#[test]
	fn rewind_preview_cap_truncates_on_a_char_boundary() {
		let short = "diff";
		let (kept, truncated) = truncate_rewind_preview(short);
		assert_eq!(kept, short);
		assert!(!truncated);

		let mut oversized = "a".repeat(REWIND_PREVIEW_MAX_BYTES - 1);
		oversized.push('é');
		oversized.push_str("tail");
		let (kept, truncated) = truncate_rewind_preview(&oversized);
		assert!(truncated);
		assert!(kept.len() <= REWIND_PREVIEW_MAX_BYTES);
		assert_eq!(kept, "a".repeat(REWIND_PREVIEW_MAX_BYTES - 1));
	}

	#[test]
	fn session_id_typo_is_rejected() {
		for error in [
			parse_params::<TurnCancelParams>(serde_json::json!({"sessionId": "s"}))
				.expect_err("turn.cancel sessionId typo"),
			parse_params::<QueueListParams>(serde_json::json!({"sessionId": "s"}))
				.expect_err("queue.list sessionId typo"),
			parse_params::<QueueDropParams>(serde_json::json!({"sessionId": "s", "prompt_id": "p"}))
				.expect_err("queue.drop sessionId typo"),
		] {
			assert!(error.message.contains("sessionId"), "error: {}", error.message);
		}
	}

	#[test]
	fn nested_wire_structs_reject_unknown_fields() {
		let error = parse_params::<TurnPromptParams>(serde_json::json!({
			"session_id": "s",
			"prompt_id": "p",
			"text": "hi",
			"model": "m",
			"attachments": [{"kind": "image", "mime": "image/png", "data_base64": "AA==", "bogus": 1}]
		}))
		.expect_err("Attachment unknown field");
		assert!(error.message.contains("bogus"), "error: {}", error.message);

		let error = parse_params::<AskRespondParams>(serde_json::json!({
			"request_id": "r",
			"answers": [{"id": "q1", "bogus": 1}]
		}))
		.expect_err("AskAnswer unknown field");
		assert!(error.message.contains("bogus"), "error: {}", error.message);
	}

	#[test]
	fn encodes_event_with_envelope_and_exact_fields() {
		let event =
			AgentEvent::TurnStarted { session_id: "s-1".to_string(), turn_id: "t-1".to_string() };
		let encoded = encode_event(&event);
		let value: Value = serde_json::from_str(&encoded).expect("parse event");
		assert_eq!(value["v"], 1);
		assert_eq!(value["kind"], "event");
		assert_eq!(value["type"], "turn.started");
		assert_eq!(value["session_id"], "s-1");
		assert_eq!(value["turn_id"], "t-1");
	}

	#[test]
	fn encodes_reasoning_usage_and_live_event_timestamps() {
		use crate::domain::{ContextUsage, ModelUsage, TurnStatus};

		let event = AgentEvent::AssistantMessage {
			session_id: "s-1".to_string(),
			seq:        2,
			ts:         1234,
			turn_id:    "t-1".to_string(),
			text:       "answer".to_string(),
			tool_calls: Vec::new(),
			reasoning:  "thinking".to_string(),
			usage:      Some(ModelUsage {
				input_tokens: Some(10),
				output_tokens: Some(5),
				cache_read_tokens: Some(2),
				cache_write_tokens: None,
				reasoning_tokens: None,
				..Default::default()
			}),
			model:      Some("m-1".to_string()),
			context:    Some(ContextUsage {
				used_tokens:       12,
				window:            Some(1000),
				percent:           Some(1),
				input_limit:       None,
				max_output_tokens: None,
				breakdown:         None,
			}),
			step_index: 2,
		};
		let value: Value = serde_json::from_str(&encode_event(&event)).expect("parse event");
		assert_eq!(value["type"], "assistant.message");
		assert_eq!(value["ts"], 1234);
		assert_eq!(value["reasoning"], "thinking");
		assert_eq!(value["step_index"], 2);
		assert_eq!(value["usage"]["input_tokens"], 10);
		assert_eq!(value["usage"]["cache_read_tokens"], 2);
		assert!(value.get("tool_calls").is_none());
		assert_eq!(value["model"], "m-1");
		assert_eq!(value["context"]["percent"], 1);

		let minimal = AgentEvent::AssistantMessage {
			session_id: "s-1".to_string(),
			seq:        2,
			ts:         1234,
			turn_id:    "t-1".to_string(),
			text:       "answer".to_string(),
			tool_calls: Vec::new(),
			reasoning:  String::new(),
			usage:      None,
			model:      None,
			context:    None,
			step_index: 0,
		};
		let value: Value = serde_json::from_str(&encode_event(&minimal)).expect("parse event");
		assert!(value.get("reasoning").is_none());
		assert!(value.get("usage").is_none());
		assert!(value.get("model").is_none());
		assert!(value.get("step_index").is_none(), "zero step_index omitted");

		let delta = AgentEvent::AssistantReasoningDelta {
			session_id: "s-1".into(),
			turn_id:    "t-1".into(),
			text:       "plan".to_string(),
			step_index: 3,
		};
		let value: Value = serde_json::from_str(&encode_event(&delta)).expect("parse event");
		assert_eq!(value["type"], "assistant.reasoning_delta");
		assert_eq!(value["text"], "plan");
		assert_eq!(value["step_index"], 3);

		let text_delta = AgentEvent::AssistantDelta {
			session_id: "s-1".into(),
			turn_id:    "t-1".into(),
			text:       "hi".to_string(),
			step_index: 0,
		};
		let value: Value = serde_json::from_str(&encode_event(&text_delta)).expect("parse event");
		assert_eq!(value["type"], "assistant.delta");
		assert!(value.get("step_index").is_none(), "zero step_index omitted");

		let tool = AgentEvent::ToolResult {
			session_id:          "s-1".to_string(),
			seq:                 3,
			ts:                  1235,
			call_id:             "call-1".to_string(),
			ok:                  true,
			content:             None,
			error:               None,
			truncated:           false,
			edit_context_before: None,
			edit_context_after:  None,
			details:             Some(serde_json::json!({"phases": [{"name": "P"}]})),
			duration_ms:         Some(7),
			step_index:          2,
		};
		let value: Value = serde_json::from_str(&encode_event(&tool)).expect("parse event");
		assert_eq!(value["type"], "tool.result");
		assert_eq!(value["ts"], 1235);
		assert_eq!(value["details"]["phases"][0]["name"], "P");
		assert_eq!(value["duration_ms"], 7);
		assert_eq!(value["step_index"], 2);

		let started = AgentEvent::ToolStarted {
			session_id:   "s-1".to_string(),
			call_id:      "call-9".to_string(),
			name:         "bash".to_string(),
			arguments:    serde_json::json!({"command": "ls"}),
			args_summary: "bash ls".to_string(),
			ts:           Some(999),
			step_index:   2,
		};
		let value: Value = serde_json::from_str(&encode_event(&started)).expect("parse event");
		assert_eq!(value["type"], "tool.started");
		assert_eq!(value["arguments"]["command"], "ls");
		assert_eq!(value["args_summary"], "bash ls");
		assert_eq!(value["ts"], 999);
		assert_eq!(value["step_index"], 2);

		let update = AgentEvent::ToolUpdate {
			session_id: "s-1".to_string(),
			call_id:    "call-9".to_string(),
			text:       "partial".to_string(),
		};
		let value: Value = serde_json::from_str(&encode_event(&update)).expect("parse event");
		assert_eq!(value["type"], "tool.update");
		assert_eq!(value["session_id"], "s-1");
		assert_eq!(value["call_id"], "call-9");
		assert_eq!(value["text"], "partial");

		let args_delta = AgentEvent::ToolArgumentsDelta {
			session_id:      "s-1".into(),
			turn_id:         "t-1".into(),
			slot:            2,
			attempt:         1,
			call_id:         "call-3".to_string(),
			name:            "write".to_string(),
			arguments_delta: "{\"content\":\"he".to_string(),
			step_index:      2,
		};
		let value: Value = serde_json::from_str(&encode_event(&args_delta)).expect("parse event");
		assert_eq!(value["type"], "tool.arguments_delta");
		assert_eq!(value["turn_id"], "t-1");
		assert_eq!(value["slot"], 2);
		assert_eq!(value["attempt"], 1);
		assert_eq!(value["call_id"], "call-3");
		assert_eq!(value["name"], "write");
		assert_eq!(value["arguments_delta"], "{\"content\":\"he");
		assert_eq!(value["step_index"], 2);
		// Absent identity renders as absent (no fabricated empty keys).
		let bare = AgentEvent::ToolArgumentsDelta {
			session_id:      "s-1".into(),
			turn_id:         "t-1".into(),
			slot:            0,
			attempt:         0,
			call_id:         String::new(),
			name:            String::new(),
			arguments_delta: "{".to_string(),
			step_index:      0,
		};
		let value: Value = serde_json::from_str(&encode_event(&bare)).expect("parse event");
		assert!(value.get("slot").is_none());
		assert!(value.get("attempt").is_none());
		assert!(value.get("call_id").is_none());
		assert!(value.get("name").is_none());

		let user = AgentEvent::UserMessage {
			session_id:  "s-1".to_string(),
			seq:         1,
			ts:          1230,
			turn_id:     "t-1".to_string(),
			text:        "hello".to_string(),
			prompt_id:   Some("p-1".to_string()),
			attachments: Vec::new(),
		};
		let value: Value = serde_json::from_str(&encode_event(&user)).expect("parse event");
		assert_eq!(value["type"], "user.message");
		assert_eq!(value["seq"], 1);
		assert_eq!(value["turn_id"], "t-1");
		assert_eq!(value["text"], "hello");
		assert_eq!(value["prompt_id"], "p-1");

		let finished = AgentEvent::TurnFinished {
			session_id: "s-1".to_string(),
			seq:        4,
			ts:         1236,
			turn_id:    "t-1".to_string(),
			status:     TurnStatus::Completed,
			error:      None,
			reason:     None,
			summary:    Some(crate::domain::TurnSummary {
				turn_id:     "t-1".to_string(),
				started_at:  1230,
				finished_at: Some(1236),
				status:      "completed".to_string(),
				usage:       None,
				seq_start:   1,
				seq_end:     Some(4),
				tool_calls:  0,
				tool_errors: 0,
				model:       Some("m-1".to_string()),
			}),
		};
		let value: Value = serde_json::from_str(&encode_event(&finished)).expect("parse event");
		assert_eq!(value["type"], "turn.finished");
		assert_eq!(value["ts"], 1236);
		assert_eq!(value["summary"]["turn_id"], "t-1");
		assert_eq!(value["summary"]["status"], "completed");
	}

	#[test]
	fn legacy_payloads_without_new_fields_still_parse() {
		use crate::domain::{JournalEvent, TimelineItem, ToolResultData, UserMessageData};

		// Pre-`duration_ms` journal row: field defaults to `None`.
		let legacy: ToolResultData =
			serde_json::from_str(r#"{"call_id":"c1","ok":true,"content":"done"}"#)
				.expect("legacy tool result");
		assert_eq!(legacy.duration_ms, None);
		assert_eq!(legacy.step_index, 0);
		let journal: JournalEvent = serde_json::from_str(
			r#"{"seq":3,"event_id":"ev-3","ts":300,"type":"tool.result","turn_id":"t1","data":{"call_id":"c1","ok":true}}"#,
		)
		.expect("legacy journal event");
		assert_eq!(journal.ts, 300);

		// Pre-`ts` live events: `ts` defaults to `None` instead of failing.
		for (json, expected) in [
			(
				r#"{"type":"tool.started","session_id":"s","call_id":"c","name":"bash"}"#,
				"tool.started",
			),
			(
				r#"{"type":"approval.requested","request_id":"r","session_id":"s","call_id":"c","tool":"bash","summary":"run"}"#,
				"approval.requested",
			),
			(
				r#"{"type":"ask.requested","request_id":"r","session_id":"s","call_id":"c","questions":[]}"#,
				"ask.requested",
			),
		] {
			let event: AgentEvent = serde_json::from_str(json).expect("legacy live event");
			let ts = match &event {
				AgentEvent::ToolStarted { ts, step_index, .. } => {
					assert_eq!(*step_index, 0, "{expected} legacy step_index");
					*ts
				},
				AgentEvent::ApprovalRequested { ts, .. } | AgentEvent::AskRequested { ts, .. } => *ts,
				other => panic!("unexpected event {other:?}"),
			};
			assert_eq!(ts, None, "{expected} legacy ts");
		}

		// Pre-`duration_ms` timeline row (snapshot payloads): defaults too.
		let row: TimelineItem = serde_json::from_str(
			r#"{"kind":"tool","seq":1,"ts":10,"turn_id":"t","call_id":"c","name":"read","ok":true,"finished":false}"#,
		)
		.expect("legacy timeline row");
		assert!(matches!(row, TimelineItem::Tool {
			duration_ms: None,
			finished_at: None,
			step_index: 0,
			..
		}));

		// Legacy journal user message without `attachments`: defaults to empty.
		let user: UserMessageData =
			serde_json::from_str(r#"{"text":"hello","prompt_id":"p1"}"#).expect("legacy user message");
		assert!(user.attachments.is_empty());

		// Absent optionals serialize as absent (never fabricated keys).
		let encoded = serde_json::to_string(&legacy).expect("encode legacy");
		assert!(!encoded.contains("duration_ms"), "encoded: {encoded}");
		assert!(!encoded.contains("step_index"), "encoded: {encoded}");

		// Legacy finish without `summary` decodes to `None`.
		let finish: crate::domain::TurnFinishedData =
			serde_json::from_str(r#"{"status":"completed"}"#).expect("legacy turn finished");
		assert!(finish.summary.is_none());
	}

	/// Wire snapshots: typed `*Result` structs must serialize
	/// byte-identically to the hand-built `json!` literals they replaced
	/// in `engine.rs` dispatch (field order = declaration order).
	#[test]
	fn typed_results_serialize_byte_identically() {
		let encode = |value: Value| serde_json::to_string(&value).expect("encode result");
		assert_eq!(encode(result_value(EmptyResult {}).expect("empty")), "{}");
		assert_eq!(
			encode(result_value(SessionDeleteResult { deleted: true }).expect("delete")),
			r#"{"deleted":true}"#
		);
		assert_eq!(
			encode(
				result_value(SessionRenameResult {
					session_id: "s1".to_string(),
					title:      "T".to_string(),
				})
				.expect("rename")
			),
			r#"{"session_id":"s1","title":"T"}"#
		);
		assert_eq!(
			encode(
				result_value(SessionRewindResult {
					session_id: "s1".to_string(),
					seq:        7,
					text:       "draft".to_string(),
				})
				.expect("rewind")
			),
			r#"{"session_id":"s1","seq":7,"text":"draft"}"#
		);
		// session.status: answered shapes carry `turn_id` (null when
		// idle); no-active and unanswered shapes omit it entirely.
		assert_eq!(
			encode(
				result_value(SessionStatusResult {
					running:                   false,
					turn_id:                   None,
					active:                    false,
					matched:                   false,
					pending_gates:             Vec::new(),
					hook_warnings:             Vec::new(),
					hook_pending_next_session: None,
				})
				.expect("status no-active")
			),
			r#"{"running":false,"active":false,"matched":false}"#
		);
		assert_eq!(
			encode(
				result_value(SessionStatusResult {
					running:                   false,
					turn_id:                   Some(None),
					active:                    true,
					matched:                   true,
					pending_gates:             Vec::new(),
					hook_warnings:             Vec::new(),
					hook_pending_next_session: None,
				})
				.expect("status idle")
			),
			r#"{"running":false,"turn_id":null,"active":true,"matched":true}"#
		);
		assert_eq!(
			encode(
				result_value(SessionStatusResult {
					running:                   true,
					turn_id:                   Some(Some("t1".to_string())),
					active:                    true,
					matched:                   true,
					pending_gates:             Vec::new(),
					hook_warnings:             Vec::new(),
					hook_pending_next_session: None,
				})
				.expect("status running")
			),
			r#"{"running":true,"turn_id":"t1","active":true,"matched":true}"#
		);
		assert_eq!(
			encode(
				result_value(SessionStatusResult {
					running:                   false,
					turn_id:                   None,
					active:                    false,
					matched:                   true,
					pending_gates:             Vec::new(),
					hook_warnings:             Vec::new(),
					hook_pending_next_session: None,
				})
				.expect("status unanswered")
			),
			r#"{"running":false,"active":false,"matched":true}"#
		);
		assert_eq!(
			encode(
				result_value(TurnPromptResult { turn_id: "t1".to_string(), seq: Some(3) })
					.expect("prompt journaled")
			),
			r#"{"turn_id":"t1","seq":3}"#
		);
		assert_eq!(
			encode(
				result_value(TurnPromptResult { turn_id: "t1".to_string(), seq: None })
					.expect("prompt queued")
			),
			r#"{"turn_id":"t1"}"#
		);
		assert_eq!(
			encode(
				result_value(QueueListResult {
					queue: vec![QueueEntryResult {
						prompt_id:   "p1".to_string(),
						text:        "hi".to_string(),
						turn_id:     "t1".to_string(),
						attachments: Vec::new(),
					}],
				})
				.expect("queue")
			),
			r#"{"queue":[{"prompt_id":"p1","text":"hi","turn_id":"t1"}]}"#
		);
		assert_eq!(
			encode(
				result_value(QueueDropResult { prompt_id: "p1".to_string(), dropped: true })
					.expect("drop")
			),
			r#"{"prompt_id":"p1","dropped":true}"#
		);
		assert_eq!(
			encode(
				result_value(ModelsListResult {
					models: vec![ModelInfo { id: "m1".to_string(), ..Default::default() }],
				})
				.expect("models")
			),
			r#"{"models":[{"id":"m1"}]}"#
		);
	}

	#[test]
	fn pending_gate_view_serializes_typed_payloads() {
		use crate::domain::{ApprovalPrompt, ApprovalTier, AskOption, AskPrompt, AskQuestion};

		let approval = PendingGateView {
			request_id: "appr-1".to_string(),
			kind:       "approval".to_string(),
			approval:   Some(ApprovalPrompt {
				session_id:      "s1".to_string(),
				call_id:         "c1".to_string(),
				tool:            "write".to_string(),
				summary:         "write a".to_string(),
				arguments:       serde_json::json!({"path": "a"}),
				always_patterns: vec!["write:a".to_string()],
				origin:          None,
				tier:            ApprovalTier::Routine,
			}),
			ask:        None,
		};
		let ask = PendingGateView {
			request_id: "ask-1".to_string(),
			kind:       "ask".to_string(),
			approval:   None,
			ask:        Some(AskPrompt {
				session_id: "s1".to_string(),
				call_id:    "c2".to_string(),
				questions:  vec![AskQuestion {
					id:          "q1".to_string(),
					question:    "Pick".to_string(),
					header:      None,
					hint:        None,
					options:     vec![AskOption {
						label:       "A".to_string(),
						description: None,
						preview:     None,
					}],
					multi:       false,
					recommended: None,
				}],
			}),
		};
		let encoded = serde_json::to_value(
			result_value(SessionStatusResult {
				running:                   true,
				turn_id:                   Some(Some("t1".to_string())),
				active:                    true,
				matched:                   true,
				pending_gates:             vec![approval, ask],
				hook_warnings:             Vec::new(),
				hook_pending_next_session: None,
			})
			.expect("status with gates"),
		)
		.expect("encode status");

		let gates = encoded["pending_gates"]
			.as_array()
			.expect("pending_gates array");
		assert_eq!(gates.len(), 2);
		assert_eq!(gates[0]["request_id"], "appr-1");
		assert_eq!(gates[0]["kind"], "approval");
		assert_eq!(gates[0]["approval"]["session_id"], "s1");
		assert_eq!(gates[0]["approval"]["call_id"], "c1");
		assert_eq!(gates[0]["approval"]["tier"], "routine");
		assert!(gates[0].get("ask").is_none());
		assert_eq!(gates[1]["request_id"], "ask-1");
		assert_eq!(gates[1]["kind"], "ask");
		assert_eq!(gates[1]["ask"]["session_id"], "s1");
		assert_eq!(gates[1]["ask"]["questions"][0]["id"], "q1");
		assert!(gates[1].get("approval").is_none());
	}

	#[test]
	fn session_result_wraps_snapshot_without_extra_keys() {
		let snapshot: SessionSnapshot = serde_json::from_str(
			r#"{"header":{"type":"session.header","v":2,"session_id":"s1","created_at":1,"workspace":"w"},"interrupted_calls":[]}"#,
		)
		.expect("minimal snapshot");
		let expected = format!(
			"{{\"session\":{},\"limits\":{}}}",
			serde_json::to_string(&snapshot).expect("encode snapshot"),
			serde_json::to_string(&SessionLimits::current()).expect("encode limits")
		);
		let encoded = serde_json::to_string(
			&result_value(SessionResult { session: snapshot, limits: SessionLimits::current() })
				.expect("session result"),
		)
		.expect("encode result");
		assert_eq!(encoded, expected);
		let list = SessionListResult { sessions: Vec::new() };
		assert_eq!(
			serde_json::to_string(&result_value(list).expect("list")).expect("encode list"),
			r#"{"sessions":[]}"#
		);
	}
}
