use std::{
	fmt,
	sync::Arc,
	time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub type SessionId = String;
pub type EventId = String;
pub type TurnId = String;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub enum ErrorCode {
	InvalidRequest,
	NotFound,
	Conflict,
	Cancelled,
	Timeout,
	Network,
	AuthRejected,
	RateLimited,
	Unavailable,
	Denied,
	Protocol,
	Internal,
	CommandFailed,
	Corrupt,
	UnsupportedCapability,
	MaxSteps,
	ContextOverflow,
}

impl ErrorCode {
	#[must_use]
	pub const fn as_str(&self) -> &'static str {
		match self {
			Self::InvalidRequest => "InvalidRequest",
			Self::NotFound => "NotFound",
			Self::Conflict => "Conflict",
			Self::Cancelled => "Cancelled",
			Self::Timeout => "Timeout",
			Self::Network => "Network",
			Self::AuthRejected => "AuthRejected",
			Self::RateLimited => "RateLimited",
			Self::Unavailable => "Unavailable",
			Self::Denied => "Denied",
			Self::Protocol => "Protocol",
			Self::Internal => "Internal",
			Self::CommandFailed => "CommandFailed",
			Self::Corrupt => "Corrupt",
			Self::UnsupportedCapability => "UnsupportedCapability",
			Self::MaxSteps => "MaxSteps",
			Self::ContextOverflow => "ContextOverflow",
		}
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
	pub code:           ErrorCode,
	pub message:        String,
	pub details:        Option<Value>,
	/// Server-asked retry delay (`Retry-After`, OMP
	/// `turn-recovery.ts:2086-2091` + `openai-completions.ts` error
	/// mapping): the loop raises its exponential backoff to this when
	/// larger instead of burning the retry budget while rate-limited.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub retry_after_ms: Option<u64>,
}

impl ApiError {
	#[must_use]
	pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
		Self { code, message: message.into(), details: None, retry_after_ms: None }
	}

	#[must_use]
	pub fn cancelled() -> Self {
		Self::new(ErrorCode::Cancelled, "operation cancelled")
	}

	#[must_use]
	pub fn internal(message: impl Into<String>) -> Self {
		Self::new(ErrorCode::Internal, message)
	}

	#[must_use]
	pub fn invalid_request(message: impl Into<String>) -> Self {
		Self::new(ErrorCode::InvalidRequest, message)
	}

	#[must_use]
	pub fn conflict(message: impl Into<String>) -> Self {
		Self::new(ErrorCode::Conflict, message)
	}
}

impl fmt::Display for ApiError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{}: {}", self.code.as_str(), self.message)
	}
}

impl std::error::Error for ApiError {}

pub type Result<T, E = ApiError> = std::result::Result<T, E>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
	Completed,
	Cancelled,
	Failed,
}

/// Approval prompt prominence: `ActionRequired` prompts (protected
/// writes, exec-capable tools) are styled distinctly from routine
/// path approvals in host UIs.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalTier {
	#[default]
	Routine,
	ActionRequired,
}

/// Which halves of a session `session.rewind` restores. `Both` is the
/// default (journal truncation + file restore); `chat_only` truncates
/// the journal only; `files_only` restores files only.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RewindMode {
	#[default]
	Both,
	ChatOnly,
	FilesOnly,
}

impl RewindMode {
	/// Whether this mode truncates the session journal.
	#[must_use]
	pub const fn truncates_journal(self) -> bool {
		!matches!(self, Self::FilesOnly)
	}

	/// Whether this mode restores workspace files from the checkpoint.
	#[must_use]
	pub const fn restores_files(self) -> bool {
		!matches!(self, Self::ChatOnly)
	}
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
	System,
	User,
	Assistant,
	Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
	pub id:                String,
	pub name:              String,
	pub arguments:         Value,
	/// Provider replay metadata: Gemini requires its
	/// `extra_content.google.thought_signature` echoed verbatim on the
	/// replayed tool call or the follow-up request fails validation.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub thought_signature: Option<String>,
}

/// One heavy historical tool result replaced by an `artifact://` stub in
/// the `session.context_masked` fold. `artifact_ref` is stored as the
/// canonical `artifact://<id>` reference (the fold also accepts a bare id).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaskedToolRef {
	pub call_id:        String,
	/// Journal seq of the masked tool-result entry. Duplicate call
	/// ids across turns are sanitize-renamed live (`c1#2`) but stay
	/// journal-true on reopen, so folds match on seq when set.
	#[serde(default)]
	pub tool_seq:       u64,
	pub artifact_ref:   String,
	pub original_bytes: u64,
}

/// Prefix of the stub a `session.context_masked` fold writes in place of
/// one spilled heavy tool result. Together with `artifact://` it also
/// identifies an already-masked result so a later compaction never
/// re-spills a stub.
pub const MASKED_TOOL_STUB_PREFIX: &str = "[tool output masked:";

/// Pure replacement text for a masked tool result. Accepts either a bare
/// artifact id or a canonical `artifact://<id>` reference and normalizes
/// to the latter so live and reopened folds produce byte-identical text.
#[must_use]
pub fn masked_tool_stub(artifact_ref: &str, original_bytes: u64) -> String {
	let reference = artifact_ref.trim();
	let url = if reference.starts_with("artifact://") {
		reference.to_string()
	} else {
		format!("artifact://{reference}")
	};
	format!("{MASKED_TOOL_STUB_PREFIX} {url} ({original_bytes} original bytes)]")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
	pub name:        String,
	pub description: String,
	pub parameters:  Value,
}

/// FNV-1a 64 over name/description/parameters in roster order; `0`
/// for an empty roster (the router treats `0` as "never cache").
/// Deterministic across processes, unlike `DefaultHasher`.
#[must_use]
pub fn roster_fingerprint(tools: &[ToolDefinition]) -> u64 {
	if tools.is_empty() {
		return 0;
	}
	let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
	let mut mix = |bytes: &[u8]| {
		for &byte in bytes {
			hash ^= u64::from(byte);
			hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
		}
		hash ^= 0xff;
		hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
	};
	for tool in tools {
		mix(tool.name.as_bytes());
		mix(tool.description.as_bytes());
		mix(tool.parameters.to_string().as_bytes());
	}
	hash
}

/// Rough token estimate for one tool roster (`chars/4`, matching
/// `ports::estimate_message_tokens`). Called once when the roster is
/// latched so `ContextUsage` recomputes reuse the cached value instead
/// of re-serializing tool schemas.
#[must_use]
pub fn estimate_tools_tokens(tools: &[ToolDefinition]) -> u64 {
	if tools.is_empty() {
		return 0;
	}
	serde_json::to_string(tools)
		.map(|json| u64::try_from(json.len() / 4).unwrap_or(u64::MAX))
		.unwrap_or(0)
}

/// Latched per-actor tool roster: built once per model and reused
/// across steps so per-step requests share one allocation.
#[derive(Debug, Clone)]
pub struct RosterLatch {
	pub model:          String,
	/// Roster-shaping keys: a change in either rebuilds the latch
	/// even within the same model (KV-cache integrity).
	pub edit_mode:      crate::edit_core::EditMode,
	/// The latched base mode this effective mode was resolved from;
	/// a boundary change to the base re-resolves the override.
	pub base_edit_mode: crate::edit_core::EditMode,
	pub tools_disabled: Vec<String>,
	pub tools:          Arc<[ToolDefinition]>,
	pub fingerprint:    u64,
	/// Cached [`estimate_tools_tokens`] of `tools`, reused by context
	/// breakdown recomputes until the roster changes.
	pub tools_tokens:   u64,
}
/// One user-prompt attachment (OMP TS `ImageContent` adapted to the
/// minimal text+parts message model, `packages/ai/src/types.ts:759-782`):
/// transport and journal shape are the same bounded inline payload —
/// `kind: "image"` carries an image the provider receives as an
/// `image_url` data URI, `kind: "file"` carries UTF-8 text inlined as a
/// fenced block by the router. Content-addressed blob storage (omp2
/// `crates/journal/src/data.rs:25-37`) is deliberately out of slice 1:
/// the journal persists the bounded base64 inline so replay needs no
/// second lookup, and the size caps below keep that honest.
pub const MAX_ATTACHMENTS: usize = 4;
pub const MAX_ATTACHMENT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_ATTACHMENT_NAME_CHARS: usize = 255;
/// Decoded cap for staged attachments (host-materialized from the
/// private staging dir before the engine sees the bytes): the Binder
/// prompt path never carries them, only the materialized inline data
/// in-process does. Inline attachments stay capped at
/// [`MAX_ATTACHMENT_BYTES`].
pub const MAX_STAGED_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;

fn arc_str_is_empty(s: &Arc<str>) -> bool {
	s.is_empty()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
	pub kind:        String,
	pub mime:        String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub name:        Option<String>,
	#[serde(default, skip_serializing_if = "arc_str_is_empty")]
	pub data_base64: Arc<str>,
	/// Host staging reference (relative path inside the host-private
	/// staging dir). The host materializes the bytes into `data_base64`
	/// before the engine validates/journals, so replay never needs the
	/// staging file; the decoded cap then follows
	/// [`MAX_STAGED_ATTACHMENT_BYTES`]. Absent on inline attachments.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub staged_path: Option<String>,
}

/// Staging references are relative, `/`-separated, and contain-free:
/// no absolute root, no `..`, no empty components, no backslashes.
fn validate_staged_path(path: &str) -> Result<()> {
	let invalid = || ApiError::invalid_request("invalid staged attachment path");
	if path.is_empty() || path.len() > MAX_ATTACHMENT_NAME_CHARS || path.contains('\\') {
		return Err(invalid());
	}
	for component in path.split('/') {
		if component.is_empty() || component == "." || component == ".." {
			return Err(invalid());
		}
	}
	Ok(())
}

impl Attachment {
	#[must_use]
	pub fn is_image(&self) -> bool {
		self.kind == "image"
	}

	/// Bounds and allowlist for one attachment (legacy picker caps:
	/// `android/feature/chat/.../ChatComposer.kt:428-461` 2 MiB per image).
	/// Errors name the violated bound so the UI can surface them verbatim;
	/// nothing is silently dropped or truncated.
	pub fn validate(&self) -> Result<()> {
		let is_image_mime =
			matches!(self.mime.as_str(), "image/png" | "image/jpeg" | "image/webp" | "image/gif");
		let is_text_mime = self.mime.starts_with("text/") || self.mime == "application/json";
		match self.kind.as_str() {
			"image" if is_image_mime => {},
			"image" => {
				return Err(ApiError::invalid_request(format!(
					"unsupported image mime '{}': expected image/png, image/jpeg, image/webp or \
					 image/gif",
					self.mime
				)));
			},
			"file" if is_text_mime => {},
			"file" => {
				return Err(ApiError::invalid_request(format!(
					"unsupported file mime '{}': expected a text/* or application/json file",
					self.mime
				)));
			},
			other => {
				return Err(ApiError::invalid_request(format!(
					"unsupported attachment kind '{other}': expected 'image' or 'file'"
				)));
			},
		}
		if let Some(name) = &self.name {
			if name.chars().count() > MAX_ATTACHMENT_NAME_CHARS {
				return Err(ApiError::invalid_request(format!(
					"attachment name exceeds {MAX_ATTACHMENT_NAME_CHARS} characters"
				)));
			}
			if name.chars().any(char::is_control) {
				return Err(ApiError::invalid_request("attachment name contains control characters"));
			}
		}
		let staged = self.staged_path.is_some();
		if staged {
			validate_staged_path(self.staged_path.as_deref().expect("checked is_some"))?;
		}
		if self.data_base64.is_empty() {
			// Pre-materialization staged reference: the host contract is
			// to fill `data_base64` from the staging file before the
			// engine consumes the prompt (journal then persists bytes).
			if staged {
				return Ok(());
			}
			return Err(ApiError::invalid_request("attachment data must not be empty"));
		}
		let cap = if staged {
			MAX_STAGED_ATTACHMENT_BYTES
		} else {
			MAX_ATTACHMENT_BYTES
		};
		// Encoded-length pre-check bounds the decode allocation.
		let max_encoded = cap.div_ceil(3) * 4;
		if self.data_base64.len() > max_encoded {
			return Err(ApiError::invalid_request(format!(
				"attachment exceeds the {cap}-byte size limit"
			)));
		}
		let decoded = decode_base64(&self.data_base64)?;
		if decoded.len() > cap {
			return Err(ApiError::invalid_request(format!(
				"attachment exceeds the {cap}-byte size limit"
			)));
		}
		if self.kind == "file" && std::str::from_utf8(&decoded).is_err() {
			return Err(ApiError::invalid_request("text file attachment is not valid UTF-8"));
		}
		Ok(())
	}
}

/// Strict standard-alphabet base64 decode (padding required, no
/// whitespace) so wire payloads round-trip byte-exact into data URIs.
/// Output is bounded by the input length check in [`Attachment::validate`]
/// before this is called on untrusted data.
///
/// Drift vs the previous hand-rolled decoder: the `base64` crate's
/// `STANDARD` engine rejects nonzero trailing bits in the final symbol
/// (the old decoder silently discarded them). Canonical encoders never
/// emit those, so only hand-mangled payloads are affected.
pub fn decode_base64(input: &str) -> Result<Vec<u8>> {
	STANDARD
		.decode(input)
		.map_err(|_| ApiError::invalid_request("attachment data is not valid base64"))
}

/// Standard-alphabet base64 with padding; inverse of [`decode_base64`].
#[must_use]
pub fn encode_base64(bytes: &[u8]) -> String {
	STANDARD.encode(bytes)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
	pub role:         MessageRole,
	pub text:         String,
	/// Provider reasoning/thinking for assistant messages, replayed on
	/// the next request (OMP TS preserves thinking blocks in history,
	/// `session-context.ts:505-546`). Empty for non-assistant roles and
	/// for providers that report none; serde default keeps pre-field
	/// journals deserializable.
	#[serde(default, skip_serializing_if = "String::is_empty")]
	pub reasoning:    String,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub attachments:  Vec<Attachment>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub tool_calls:   Vec<ToolCall>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub tool_call_id: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub name:         Option<String>,
}

impl Message {
	#[must_use]
	pub fn system(text: impl Into<String>) -> Self {
		Self {
			role:         MessageRole::System,
			text:         text.into(),
			reasoning:    String::new(),
			attachments:  Vec::new(),
			tool_calls:   Vec::new(),
			tool_call_id: None,
			name:         None,
		}
	}

	#[must_use]
	pub fn user(text: impl Into<String>) -> Self {
		Self {
			role:         MessageRole::User,
			text:         text.into(),
			reasoning:    String::new(),
			attachments:  Vec::new(),
			tool_calls:   Vec::new(),
			tool_call_id: None,
			name:         None,
		}
	}

	/// User message carrying prompt attachments (OMP TS builds
	/// `[{type:"text"}, ...images]`, `session/agent-session.ts:5791-5794`;
	/// here the text stays primary and attachments ride alongside it).
	#[must_use]
	pub fn user_with_attachments(text: impl Into<String>, attachments: Vec<Attachment>) -> Self {
		Self {
			role: MessageRole::User,
			text: text.into(),
			reasoning: String::new(),
			attachments,
			tool_calls: Vec::new(),
			tool_call_id: None,
			name: None,
		}
	}

	#[must_use]
	pub fn assistant(text: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
		Self::assistant_with_reasoning(text, tool_calls, String::new())
	}

	/// Assistant message carrying the provider's reasoning so the fold
	/// and replay preserve it (`AssistantMessageData.reasoning`).
	#[must_use]
	pub fn assistant_with_reasoning(
		text: impl Into<String>,
		tool_calls: Vec<ToolCall>,
		reasoning: impl Into<String>,
	) -> Self {
		Self {
			role: MessageRole::Assistant,
			text: text.into(),
			reasoning: reasoning.into(),
			attachments: Vec::new(),
			tool_calls,
			tool_call_id: None,
			name: None,
		}
	}

	#[must_use]
	pub fn tool(call_id: impl Into<String>, text: impl Into<String>) -> Self {
		Self {
			role:         MessageRole::Tool,
			text:         text.into(),
			reasoning:    String::new(),
			attachments:  Vec::new(),
			tool_calls:   Vec::new(),
			tool_call_id: Some(call_id.into()),
			name:         None,
		}
	}
}

/// One stored history row pairing a journaled message with its
/// provenance: `seq` is the journal seq that produced it (the
/// synthetic compaction summary carries its `session.compacted`
/// event's seq; a sanitize-synthesized tool result reuses its
/// assistant's seq), and `parent_seq` chains it to the previous
/// entry in the linear fold (`None` for the first entry). `step_index`
/// is the 1-based LLM-request ordinal within the entry's turn (`0` for
/// legacy rows and non-step entries).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
	pub seq:        u64,
	pub parent_seq: Option<u64>,
	pub message:    Message,
	#[serde(default, skip_serializing_if = "is_zero_u32")]
	pub step_index: u32,
}

impl HistoryEntry {
	#[must_use]
	pub fn new(seq: u64, parent_seq: Option<u64>, message: Message, step_index: u32) -> Self {
		Self { seq, parent_seq, message, step_index }
	}
}

/// Current journal header version. Bumped once for the
/// `HistoryEntry` internalization (C1b-1); v1 journals are rejected
/// by [`SessionHeader::validate`] as unsupported.
pub const SESSION_HEADER_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionHeader {
	#[serde(rename = "type")]
	pub kind:              String,
	pub v:                 u32,
	pub session_id:        String,
	pub created_at:        u64,
	pub workspace:         String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub parent_session_id: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub forked_from_seq:   Option<u64>,
}

impl SessionHeader {
	#[must_use]
	pub fn new(session_id: impl Into<String>, workspace: impl Into<String>) -> Self {
		Self {
			kind:              "session.header".to_string(),
			v:                 SESSION_HEADER_VERSION,
			session_id:        session_id.into(),
			created_at:        now_ms(),
			workspace:         workspace.into(),
			parent_session_id: None,
			forked_from_seq:   None,
		}
	}

	#[must_use]
	pub fn forked(
		session_id: impl Into<String>,
		workspace: impl Into<String>,
		parent_session_id: impl Into<String>,
		forked_from_seq: u64,
	) -> Self {
		let mut header = Self::new(session_id, workspace);
		header.parent_session_id = Some(parent_session_id.into());
		header.forked_from_seq = Some(forked_from_seq);
		header
	}

	pub fn validate(&self, expected_id: &str) -> Result<()> {
		if self.kind != "session.header" {
			return Err(ApiError::new(ErrorCode::Corrupt, "invalid session header type"));
		}
		if self.v != SESSION_HEADER_VERSION {
			return Err(ApiError::new(ErrorCode::Corrupt, "unsupported session log version"));
		}
		if self.session_id != expected_id {
			return Err(ApiError::new(ErrorCode::Corrupt, "session id mismatch in journal"));
		}
		Ok(())
	}
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserMessageData {
	pub text:        String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub prompt_id:   Option<String>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssistantMessageData {
	pub text:       String,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub tool_calls: Vec<ToolCall>,
	#[serde(default, skip_serializing_if = "String::is_empty")]
	pub reasoning:  String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub usage:      Option<ModelUsage>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub model:      Option<String>,
	#[serde(default, skip_serializing_if = "is_false")]
	pub synthetic:  bool,
	/// 1-based LLM-request ordinal within `turn_id` (0 = legacy/absent).
	#[serde(default, skip_serializing_if = "is_zero_u32")]
	pub step_index: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResultData {
	pub call_id:             String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub name:                Option<String>,
	pub ok:                  bool,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub content:             Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub error:               Option<ApiError>,
	#[serde(default, skip_serializing_if = "is_false")]
	pub truncated:           bool,
	/// External-content taint (ATT-45 7.3): true when this result
	/// carries content fetched from outside the workspace
	/// (`web_fetch` / `web_search` / MCP outputs). Any such result
	/// in the session taints later memory writes unless
	/// `memory.allow_from_external_content` is set. Absent (false)
	/// on legacy journals.
	#[serde(default, skip_serializing_if = "is_false")]
	pub external_content:    bool,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub edit_context_before: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub edit_context_after:  Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub details:             Option<Value>,
	/// Engine-measured wall-clock duration of `tool.execute` in ms.
	/// `None` on legacy journals (field absent) and on results that
	/// never dispatched (denied, skipped). Err paths record dispatch
	/// elapsed, which is ~0 when cancellation lands before dispatch.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub duration_ms:         Option<u64>,
	/// 1-based LLM-request ordinal within `turn_id` that produced this
	/// call (0 = legacy/absent).
	#[serde(default, skip_serializing_if = "is_zero_u32")]
	pub step_index:          u32,
}
/// One selectable answer in an `ask` question (OMP TS
/// `~/omp-work/packages/coding-agent/src/tools/ask.ts:54-67` OptionItem;
/// legacy `crates/pi-agent/src/tools/ask.rs:50-58`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskOption {
	pub label:       String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub description: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub preview:     Option<String>,
}

/// One normalized `ask` question handed to the interactive surface
/// (legacy `crates/pi-agent/src/tools/ask.rs:60-73`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskQuestion {
	pub id:          String,
	pub question:    String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub header:      Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub hint:        Option<String>,
	pub options:     Vec<AskOption>,
	#[serde(default, skip_serializing_if = "is_false")]
	pub multi:       bool,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub recommended: Option<i64>,
}

/// Answer for one `ask` question: the chosen option labels and/or a
/// free-text ("Other") entry. `custom_input` absent renders as absent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskAnswer {
	pub id:               String,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub selected_options: Vec<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub custom_input:     Option<String>,
}

/// Interactive approval prompt handed to the host surface (also used
/// as a `PendingGateView` payload on the wire).
#[derive(Debug, Clone, Serialize)]
pub struct ApprovalPrompt {
	pub session_id:      String,
	pub call_id:         String,
	pub tool:            String,
	pub summary:         String,
	pub arguments:       Value,
	/// Subject-derived patterns an `AllowAlways` decision would
	/// remember (empty = one-shot only).
	pub always_patterns: Vec<String>,
	/// Short subagent session id for prompts raised inside a
	/// subagent turn; `None` at the top level.
	pub origin:          Option<String>,
	pub tier:            ApprovalTier,
}

/// Interactive `ask` prompt handed to the host surface (OMP TS
/// `src/tools/ask.ts` exclusive dialog; legacy `AskChannel`,
/// crates/pi-agent/src/tools/ask.rs:103-106). Carries the normalized
/// questions; the host emits `AgentEvent::AskRequested` and waits for
/// `ask.respond`, exactly like the approval round-trip.
#[derive(Debug, Clone, Serialize)]
pub struct AskPrompt {
	pub session_id: String,
	pub call_id:    String,
	pub questions:  Vec<AskQuestion>,
}

/// One outstanding host gate in a `session.status` result. `kind` is
/// `"approval"` or `"ask"` and selects which existing prompt payload
/// is present; the other stays absent on the wire.
#[derive(Debug, Clone, Serialize)]
pub struct PendingGateView {
	pub request_id: String,
	pub kind:       String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub approval:   Option<ApprovalPrompt>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub ask:        Option<AskPrompt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnFinishedData {
	pub status:  TurnStatus,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub error:   Option<ApiError>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub reason:  Option<String>,
	/// Engine-accumulated turn rollup so live consumers do not have to
	/// re-derive it from events.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub summary: Option<TurnSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum EventKind {
	#[serde(rename = "user.message")]
	UserMessage { turn_id: TurnId, data: UserMessageData },
	#[serde(rename = "assistant.message")]
	AssistantMessage { turn_id: TurnId, data: AssistantMessageData },
	#[serde(rename = "tool.result")]
	ToolResult { turn_id: TurnId, data: ToolResultData },
	#[serde(rename = "turn.finished")]
	TurnFinished { turn_id: TurnId, data: TurnFinishedData },
	#[serde(rename = "session.renamed")]
	SessionRenamed { title: String },
	/// Automatic context compaction (OMP TS `CompactionEntry`,
	/// ~/omp-work/packages/agent/src/compaction/entries.ts:38-56, narrowed
	/// to this journal): `summary` replaces every history message with
	/// `seq <= compacted_until_seq` on fold; the kept tail plus the
	/// framed summary stay in context. `tokens_after` is an estimate
	/// (chars/4) of summary + kept tail, never provider-reported.
	#[serde(rename = "session.compacted")]
	ContextCompacted {
		summary:             String,
		compacted_until_seq: u64,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		tokens_before:       u64,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		tokens_after:        u64,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		model:               Option<String>,
		/// Provider usage billed for the summarization call itself.
		/// `None` on legacy journals written before this field existed;
		/// folds count it when present so cumulative stats include the
		/// compaction request.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		usage:               Option<ModelUsage>,
	},
	/// Soft context shake: heavy historical tool results before
	/// `masked_until_seq` are replaced by `artifact://` stubs in the pure
	/// history fold, and completed assistant rows with `seq <=` this
	/// event's seq drop `reasoning` + `thought_signature` atomically
	/// (provider signature recovery after the prefix changes).
	#[serde(rename = "session.context_masked")]
	ContextMasked {
		masked_until_seq: u64,
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		masked_results:   Vec<MaskedToolRef>,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		tokens_before:    u64,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		tokens_after:     u64,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		model:            Option<String>,
	},
	/// Stream-rule (TTSR) injection delivered for `turn_id`
	/// (PR 2.4): `rules` names the fired stream rules and
	/// `injection` persists the injected text, so session folds on
	/// reopen can materialize the `<system-reminder>` message from
	/// the journal alone without in-memory rules. Both are omitted
	/// when empty on the wire.
	#[serde(rename = "ttsr_injection")]
	TtsrInjection {
		turn_id:   TurnId,
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		rules:     Vec<String>,
		#[serde(default, skip_serializing_if = "String::is_empty")]
		injection: String,
	},
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalEvent {
	pub seq:      u64,
	pub event_id: String,
	pub ts:       u64,
	#[serde(flatten)]
	pub kind:     EventKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
	pub id:                String,
	pub created_at:        u64,
	pub workspace:         String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub title:             Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub last_activity_at:  Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub file_size_bytes:   Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub message_count:     Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub model:             Option<String>,
	#[serde(default, skip_serializing_if = "is_false")]
	pub pinned:            bool,
	#[serde(default, skip_serializing_if = "is_false")]
	pub archived:          bool,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub fork_of:           Option<String>,
	/// Parent session for persisted subagent children (drill-in);
	/// `None` for top-level and forked sessions use `fork_of`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub parent_session_id: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub last_turn_status:  Option<String>,
	/// Header-corrupt journal: listed from filename/file metadata so the session
	/// stays visible and deletable (OMP session-manager.ts:2948: a
	/// missing/empty/invalid file has no usable session, but is still enumerated
	/// by directory scan).
	#[serde(default, skip_serializing_if = "is_false")]
	pub corrupt:           bool,
}

/// Estimated Binder parcel budget for one `session.open`/`session.fork`
/// snapshot reply. Snapshot responses cross Binder as a single
/// `request()` reply, which shares the ~1 MiB per-process buffer with
/// concurrent 512 KiB event batches (`MAX_EVENT_BATCH_PARCEL_BYTES` in
/// the Android bridge), so the snapshot cap stays well under both:
/// an unbounded reply fails with `TransactionTooLarge` and the client
/// reads it as connection loss, leaving the session unopenable.
pub const SNAPSHOT_PARCEL_BUDGET_BYTES: usize = 384 * 1024;

/// Placeholder replacing an attachment payload elided by
/// [`SessionSnapshot::elide_to_parcel_budget`]. The `blob:` prefix is
/// never valid base64 (`:` is outside the alphabet), so the sentinel
/// can never decode as a bogus image downstream; the UI renders the
/// attachment shell (kind/mime/name kept) as a placeholder instead.
pub const ELIDED_ATTACHMENT_DATA: &str = "blob:elided";

const SNAPSHOT_TRUNCATION_MARKER: &str = "\n...[truncated for snapshot budget]";
const SNAPSHOT_ELISION_MAX_ROUNDS: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSnapshot {
	pub header:            SessionHeader,
	pub interrupted_calls: Vec<String>,
	#[serde(default)]
	pub interrupted_turns: Vec<TurnId>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub context:           Option<ContextUsage>,
	#[serde(default)]
	pub turns:             Vec<TurnSummary>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub stats:             Option<SessionStats>,
	#[serde(default)]
	pub timeline:          Vec<TimelineItem>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub last_model:        Option<String>,
	/// Replay watermark folded from the raw journal events
	/// (pre-projection max `seq`/`ts`): timeline rows alone undercount
	/// both — a merged tool row keeps its call-site `seq`/`ts`
	/// (`finished_at` aside) and synthetic assistant rows project no
	/// row at all — so clients seeding replay dedup from the timeline
	/// could double-apply the tail. `None` on an empty journal.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub last_seq:          Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub last_event_ts:     Option<u64>,
	#[serde(default)]
	pub corrupt:           bool,
}

impl SessionSnapshot {
	/// Bounds this UI-facing snapshot to [`SNAPSHOT_PARCEL_BUDGET_BYTES`]
	/// of estimated Binder parcel cost (escaped UTF-16 units x2, the
	/// bridge's `parcel_cost` accounting) so a `session.open`/`fork`
	/// reply can never blow the shared parcel buffer. Applied only to
	/// the snapshot handed to clients: the engine actor's history and
	/// provider replay fold from journal events, never from the
	/// snapshot, so elision here loses nothing durable.
	///
	/// Elision order, largest-first, stopping as soon as the estimate
	/// fits: (a) inline attachment payloads replaced by
	/// [`ELIDED_ATTACHMENT_DATA`], (b) tool content/details (and edit
	/// contexts / error payloads) string leaves halved with a head +
	/// marker, (c) the remaining largest timeline strings the same
	/// way, (d) structural elision: oldest timeline rows, then oldest
	/// turn summaries, dropped from the front (newest kept) once
	/// string leaves reach the marker floor — many short rows can
	/// still bust the budget on count alone. Snapshots already under
	/// budget are byte-identical.
	pub fn elide_to_parcel_budget(&mut self) {
		let Some(mut cost) = snapshot_parcel_cost(self) else {
			return;
		};
		if cost <= SNAPSHOT_PARCEL_BUDGET_BYTES {
			return;
		}
		// (a) Attachment payloads, largest first.
		let sentinel_units = json_string_utf16_units(ELIDED_ATTACHMENT_DATA);
		let mut payloads: Vec<(usize, usize, usize)> = Vec::new();
		for (item_index, item) in self.timeline.iter().enumerate() {
			if let TimelineItem::Message { attachments, .. } = item {
				for (attachment_index, attachment) in attachments.iter().enumerate() {
					let units = json_string_utf16_units(&attachment.data_base64);
					if units > sentinel_units {
						payloads.push((item_index, attachment_index, units));
					}
				}
			}
		}
		payloads.sort_by(|left, right| right.2.cmp(&left.2));
		for (item_index, attachment_index, units) in payloads {
			if cost <= SNAPSHOT_PARCEL_BUDGET_BYTES {
				break;
			}
			let TimelineItem::Message { attachments, .. } = &mut self.timeline[item_index] else {
				continue;
			};
			let Some(attachment) = attachments.get_mut(attachment_index) else {
				continue;
			};
			attachment.data_base64 = Arc::from(ELIDED_ATTACHMENT_DATA);
			cost = cost.saturating_sub(units.saturating_sub(sentinel_units).saturating_mul(2));
		}
		// (b) Tool content/details strings, largest first, halved per round.
		let mut rounds = 0usize;
		while cost > SNAPSHOT_PARCEL_BUDGET_BYTES && rounds < SNAPSHOT_ELISION_MAX_ROUNDS {
			rounds += 1;
			let target = self
				.timeline
				.iter()
				.map(tool_timeline_max_len)
				.max()
				.unwrap_or(0);
			if target <= SNAPSHOT_TRUNCATION_MARKER.len() {
				break;
			}
			let mut removed = 0usize;
			for item in &mut self.timeline {
				removed = removed.saturating_add(tool_timeline_truncate_largest(item, target));
			}
			if removed == 0 {
				break;
			}
			cost = cost.saturating_sub(removed.saturating_mul(2));
		}
		// (c) Last resort: the remaining largest timeline strings.
		let mut rounds = 0usize;
		while cost > SNAPSHOT_PARCEL_BUDGET_BYTES && rounds < SNAPSHOT_ELISION_MAX_ROUNDS {
			rounds += 1;
			let target = self
				.timeline
				.iter()
				.map(timeline_string_max_len)
				.max()
				.unwrap_or(0);
			if target <= SNAPSHOT_TRUNCATION_MARKER.len() {
				break;
			}
			let mut removed = 0usize;
			for item in &mut self.timeline {
				removed = removed.saturating_add(timeline_truncate_largest(item, target));
				if removed > 0 {
					break;
				}
			}
			if removed == 0 {
				break;
			}
			cost = cost.saturating_sub(removed.saturating_mul(2));
		}
		// (d) Structural elision: phases (a)-(c) stop at the marker
		// floor, so a long session of many short rows still exceeds
		// the budget on row count alone. Drop oldest timeline rows
		// first, then oldest turn summaries. Per-row costs are
		// computed once per bulk pass (never re-serialized per row);
		// each pass then re-verifies the exact cost, so the loop
		// exits only at or under budget (or at the floor: one row /
		// one summary, which with marker-floored strings and the
		// never-dropped small header/interrupted lists is
		// structurally far under budget). `last_seq`/`last_event_ts`
		// and `stats` are folded pre-elision by the engine and are
		// deliberately NOT recomputed here: clients seed replay
		// dedup from those scalars, so a timeline starting mid-seq
		// is safe, and counts keep reporting the full session.
		if cost > SNAPSHOT_PARCEL_BUDGET_BYTES {
			while self.timeline.len() > 1 {
				let Some(exact) = snapshot_parcel_cost(self) else {
					return;
				};
				if exact <= SNAPSHOT_PARCEL_BUDGET_BYTES {
					break;
				}
				let row_costs: Vec<usize> = self
					.timeline
					.iter()
					.map(timeline_item_parcel_cost)
					.collect();
				let drop_count = oldest_drop_count(exact, &row_costs);
				if drop_count == 0 {
					break;
				}
				self.timeline.drain(..drop_count);
			}
			while self.turns.len() > 1 {
				let Some(exact) = snapshot_parcel_cost(self) else {
					return;
				};
				if exact <= SNAPSHOT_PARCEL_BUDGET_BYTES {
					break;
				}
				let turn_costs: Vec<usize> = self.turns.iter().map(turn_summary_parcel_cost).collect();
				let drop_count = oldest_drop_count(exact, &turn_costs);
				if drop_count == 0 {
					break;
				}
				self.turns.drain(..drop_count);
			}
		}
	}
}

/// Escaped UTF-16 unit count of `text` inside a JSON string, mirroring
/// serde_json's output: `"`/`\`/newline/CR/tab/BS/FF cost 2 units
/// (`\b`/`\f` are two-char escapes), other controls 6 (`\u00XX`),
/// everything else its UTF-16 length.
///
/// Public so hosts estimating Binder parcel bytes (the Android
/// bridge's drained-event batches) share this one accounting instead
/// of a private copy. The bridge previously charged BS/FF as 6 units
/// (a conservative overestimate); this exact count charges 2. That
/// only lowers the estimate, and only for raw BS/FF characters —
/// serialized JSON never contains them raw (serde emits `\b`/`\f`),
/// so real wire batches are counted identically either way and the
/// parcel budget stays safe (see the bridge `parcel_cost` note).
#[must_use]
pub fn json_string_utf16_units(text: &str) -> usize {
	text
		.chars()
		.map(|c| match c {
			'"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
			c if (c as u32) < 0x20 => 6,
			c => c.len_utf16(),
		})
		.sum()
}

/// Plain UTF-16 unit count of an already-serialized JSON text. The
/// serializer has already applied escapes, so counting them again
/// with [`json_string_utf16_units`] would double-count every
/// quote/backslash/control sequence in the payload.
fn json_serialized_utf16_units(text: &str) -> usize {
	text.encode_utf16().count()
}

/// Estimated Binder parcel bytes of `snapshot` serialized as JSON:
/// 2 bytes per UTF-16 unit of the serialized (already escaped) JSON,
/// plus quotes/comma slack. Raw-string deltas during elision still
/// use [`json_string_utf16_units`], which equals the plain UTF-16
/// length of that string's serialized form — so the incremental
/// accounting in `elide_to_parcel_budget` stays consistent.
pub(crate) fn snapshot_parcel_cost(snapshot: &SessionSnapshot) -> Option<usize> {
	let json = serde_json::to_string(snapshot).ok()?;
	Some(
		json_serialized_utf16_units(&json)
			.saturating_mul(2)
			.saturating_add(4),
	)
}

/// Parcel-cost contribution of one array element serialized
/// standalone: serialized UTF-16 units x2, plus 2 for the separating
/// comma its removal also frees (exact while a remainder stays).
/// Unserializable elements cost 0 and simply never satisfy the
/// budget on their own — the caller's exact re-check still applies.
fn timeline_item_parcel_cost(item: &TimelineItem) -> usize {
	serde_json::to_string(item).map_or(0, |json| {
		json_serialized_utf16_units(&json)
			.saturating_mul(2)
			.saturating_add(2)
	})
}

fn turn_summary_parcel_cost(summary: &TurnSummary) -> usize {
	serde_json::to_string(summary).map_or(0, |json| {
		json_serialized_utf16_units(&json)
			.saturating_mul(2)
			.saturating_add(2)
	})
}

/// How many oldest elements to drop from the front so `cost` falls
/// to the budget, keeping at least one element. Pure prefix-sum
/// over precomputed per-element costs — no serialization here.
fn oldest_drop_count(cost: usize, element_costs: &[usize]) -> usize {
	let mut drop_count = 0usize;
	let mut accounted = cost;
	while accounted > SNAPSHOT_PARCEL_BUDGET_BYTES && drop_count + 1 < element_costs.len() {
		accounted = accounted.saturating_sub(element_costs[drop_count]);
		drop_count += 1;
	}
	drop_count
}

/// Halves `text` by chars, keeping the head plus the truncation
/// marker. Returns the escaped-unit count removed (0 when the string
/// is already marker-sized, so callers can stop instead of looping).
fn truncate_string_head(text: &mut String) -> usize {
	if text.len() <= SNAPSHOT_TRUNCATION_MARKER.len() {
		return 0;
	}
	let old_units = json_string_utf16_units(text);
	let keep = text.chars().count() / 2;
	let mut head: String = text.chars().take(keep).collect();
	head.push_str(SNAPSHOT_TRUNCATION_MARKER);
	let removed = old_units.saturating_sub(json_string_utf16_units(&head));
	if removed > 0 {
		*text = head;
	}
	removed
}

fn truncate_if_matches(text: &mut String, target: usize) -> usize {
	if text.len() == target {
		truncate_string_head(text)
	} else {
		0
	}
}

fn value_string_max_len(value: &Value) -> usize {
	match value {
		Value::String(text) => text.len(),
		Value::Array(items) => items.iter().map(value_string_max_len).max().unwrap_or(0),
		Value::Object(map) => map.values().map(value_string_max_len).max().unwrap_or(0),
		_ => 0,
	}
}

fn value_truncate_largest(value: &mut Value, target: usize) -> usize {
	match value {
		Value::String(text) if text.len() == target => truncate_string_head(text),
		Value::Array(items) => {
			for item in items {
				let removed = value_truncate_largest(item, target);
				if removed > 0 {
					return removed;
				}
			}
			0
		},
		Value::Object(map) => {
			for item in map.values_mut() {
				let removed = value_truncate_largest(item, target);
				if removed > 0 {
					return removed;
				}
			}
			0
		},
		_ => 0,
	}
}

fn api_error_max_len(error: &ApiError) -> usize {
	let details = error.details.as_ref().map_or(0, value_string_max_len);
	error.message.len().max(details)
}

fn api_error_truncate_largest(error: &mut ApiError, target: usize) -> usize {
	if error.message.len() == target {
		let removed = truncate_string_head(&mut error.message);
		if removed > 0 {
			return removed;
		}
	}
	match &mut error.details {
		Some(details) => value_truncate_largest(details, target),
		None => 0,
	}
}

fn tool_timeline_max_len(item: &TimelineItem) -> usize {
	let TimelineItem::Tool {
		arguments,
		content,
		details,
		edit_context_before,
		edit_context_after,
		error,
		..
	} = item
	else {
		return 0;
	};
	let mut max = value_string_max_len(arguments);
	max = max.max(content.as_ref().map_or(0, String::len));
	max = max.max(details.as_ref().map_or(0, value_string_max_len));
	max = max.max(edit_context_before.as_ref().map_or(0, String::len));
	max = max.max(edit_context_after.as_ref().map_or(0, String::len));
	if let Some(error) = error {
		max = max.max(api_error_max_len(error));
	}
	max
}

fn tool_timeline_truncate_largest(item: &mut TimelineItem, target: usize) -> usize {
	let TimelineItem::Tool {
		arguments,
		content,
		details,
		edit_context_before,
		edit_context_after,
		error,
		..
	} = item
	else {
		return 0;
	};
	let removed = value_truncate_largest(arguments, target);
	if removed > 0 {
		return removed;
	}
	if let Some(content) = content {
		let removed = truncate_if_matches(content, target);
		if removed > 0 {
			return removed;
		}
	}
	if let Some(details) = details {
		let removed = value_truncate_largest(details, target);
		if removed > 0 {
			return removed;
		}
	}
	if let Some(before) = edit_context_before {
		let removed = truncate_if_matches(before, target);
		if removed > 0 {
			return removed;
		}
	}
	if let Some(after) = edit_context_after {
		let removed = truncate_if_matches(after, target);
		if removed > 0 {
			return removed;
		}
	}
	match error {
		Some(error) => api_error_truncate_largest(error, target),
		None => 0,
	}
}

fn timeline_string_max_len(item: &TimelineItem) -> usize {
	match item {
		TimelineItem::Message { text, thinking, tool_calls, attachments, .. } => {
			let mut max = text.len().max(thinking.len());
			for call in tool_calls {
				max = max.max(value_string_max_len(&call.arguments));
			}
			for attachment in attachments {
				max = max.max(attachment.name.as_deref().map_or(0, str::len));
			}
			max
		},
		TimelineItem::Tool { .. } => tool_timeline_max_len(item),
		TimelineItem::Notice { status, reason, error, .. } => {
			let mut max = status.len().max(reason.as_deref().map_or(0, str::len));
			if let Some(error) = error {
				max = max.max(api_error_max_len(error));
			}
			max
		},
		TimelineItem::Compaction { summary, .. } => summary.len(),
	}
}

fn timeline_truncate_largest(item: &mut TimelineItem, target: usize) -> usize {
	match item {
		TimelineItem::Message { text, thinking, tool_calls, attachments, .. } => {
			if text.len() == target {
				let removed = truncate_string_head(text);
				if removed > 0 {
					return removed;
				}
			}
			if thinking.len() == target {
				let removed = truncate_string_head(thinking);
				if removed > 0 {
					return removed;
				}
			}
			for call in tool_calls {
				let removed = value_truncate_largest(&mut call.arguments, target);
				if removed > 0 {
					return removed;
				}
			}
			for attachment in attachments {
				if let Some(name) = &mut attachment.name {
					let removed = truncate_if_matches(name, target);
					if removed > 0 {
						return removed;
					}
				}
			}
			0
		},
		TimelineItem::Tool { .. } => tool_timeline_truncate_largest(item, target),
		TimelineItem::Notice { status, reason, error, .. } => {
			if status.len() == target {
				let removed = truncate_string_head(status);
				if removed > 0 {
					return removed;
				}
			}
			if let Some(reason) = reason {
				let removed = truncate_if_matches(reason, target);
				if removed > 0 {
					return removed;
				}
			}
			match error {
				Some(error) => api_error_truncate_largest(error, target),
				None => 0,
			}
		},
		TimelineItem::Compaction { summary, .. } => {
			if summary.len() == target {
				truncate_string_head(summary)
			} else {
				0
			}
		},
	}
}

/// Per-turn rollup folded from the journal by the engine
/// (`ports::turn_summaries`), so every UI renders identical turn footers
/// instead of re-deriving them.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TurnSummary {
	pub turn_id:     String,
	pub started_at:  u64,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub finished_at: Option<u64>,
	/// `completed` | `failed` | `cancelled` | `interrupted` | `open`.
	pub status:      String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub usage:       Option<ModelUsage>,
	pub seq_start:   u64,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub seq_end:     Option<u64>,
	pub tool_calls:  u64,
	pub tool_errors: u64,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub model:       Option<String>,
}

/// Whole-session counters folded from the journal (`ports::session_stats`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionStats {
	pub turns:              u64,
	pub user_messages:      u64,
	pub assistant_messages: u64,
	pub tool_results:       u64,
	pub tool_errors:        u64,
	#[serde(default)]
	pub tool_calls:         u64,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub tokens_in:          Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub tokens_out:         Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub cache_read_tokens:  Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub reasoning_tokens:   Option<u64>,
	/// Input + output + cache-read across the session, where cache-write
	/// counts are already folded into input (two-counter invariant:
	/// total_prompt = input + cache-read; OMP TS session-stats
	/// `totalTokens` = Σ `usage.totalTokens`,
	/// omp-work/packages/coding-agent/src/session/session-stats.ts:96-119).
	/// Reasoning is a subset of output and never added separately.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub total_tokens:       Option<u64>,
	/// Provider-reported cost summed over requests that reported one;
	/// `None` when no provider reported cost (never priced locally).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub cost:               Option<f64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub premium_requests:   Option<u64>,
	/// First measured time-to-first-token of the session's first request.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub ttft_ms:            Option<u64>,
	/// Sum of per-request stream durations (successful attempts only).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub duration_ms:        Option<u64>,
	/// Number of durable `session.compacted` events folded so far.
	#[serde(default)]
	pub compactions:        u64,
}

/// One display row of the folded timeline projection
/// (`ports::project_timeline`). Tool rows are created at their call site and
/// merged with the result in place; `finished: false` marks a call with no
/// durable result yet.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum TimelineItem {
	#[serde(rename = "message")]
	Message {
		seq:         u64,
		ts:          u64,
		turn_id:     String,
		/// 1-based LLM-request ordinal within the turn (0 = legacy/absent).
		#[serde(default, skip_serializing_if = "is_zero_u32")]
		step_index:  u32,
		role:        String,
		text:        String,
		#[serde(default, skip_serializing_if = "String::is_empty")]
		thinking:    String,
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		tool_calls:  Vec<ToolCall>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		usage:       Option<ModelUsage>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		model:       Option<String>,
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		attachments: Vec<Attachment>,
	},
	#[serde(rename = "tool")]
	Tool {
		seq:                 u64,
		ts:                  u64,
		turn_id:             String,
		/// 1-based LLM-request ordinal within the turn that produced the
		/// call (0 = legacy/absent).
		#[serde(default, skip_serializing_if = "is_zero_u32")]
		step_index:          u32,
		call_id:             String,
		name:                String,
		#[serde(default)]
		arguments:           Value,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		content:             Option<String>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		error:               Option<ApiError>,
		ok:                  bool,
		#[serde(default)]
		truncated:           bool,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		details:             Option<Value>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		edit_context_before: Option<String>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		edit_context_after:  Option<String>,
		finished:            bool,
		/// `ts` of the merging `ToolResult` event (`ts` above stays the
		/// call-site ts); absent only on live in-flight rows with no
		/// durable result. Interrupted replay rows carry it (= call ts)
		/// while `finished` stays false.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		finished_at:         Option<u64>,
		/// Engine-measured `tool.execute` duration carried from the
		/// merging `ToolResult`; absent on legacy journals and while no
		/// durable result exists.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		duration_ms:         Option<u64>,
	},
	#[serde(rename = "notice")]
	Notice {
		seq:     u64,
		ts:      u64,
		turn_id: String,
		status:  String,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		error:   Option<ApiError>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		reason:  Option<String>,
	},
	/// Slim divider for a durable `session.compacted` event (OMP TS
	/// compaction summary divider,
	/// ~/omp-work/packages/coding-agent/src/modes/components/
	/// compaction-summary-message.ts:93-163, minus method/frames): summary text
	/// rides along for an expandable row; absent/empty renders as a counts-only
	/// note.
	#[serde(rename = "compaction")]
	Compaction {
		seq:           u64,
		ts:            u64,
		#[serde(default, skip_serializing_if = "String::is_empty")]
		summary:       String,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		tokens_before: u64,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		tokens_after:  u64,
	},
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelInfo {
	pub id:                String,
	#[serde(default, skip_serializing_if = "Option::is_none", alias = "context_length")]
	pub context_window:    Option<u64>,
	/// Provider-declared input-token cap when input and output limits
	/// are split; compaction reserves output headroom against it.
	#[serde(default, skip_serializing_if = "Option::is_none", alias = "input_token_limit")]
	pub input_limit:       Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none", alias = "max_tokens")]
	pub max_output_tokens: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub display_name:      Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub owned_by:          Option<String>,
	/// Reasoning capability when upstream declares it (legacy catalog
	/// `reasoning`, crates/aragent/src/catalog.rs:51; OMP TS
	/// config/model-registry.ts:2768). Tri-state: `None` = undeclared,
	/// so absence renders as absence instead of a fabricated `false`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub reasoning:         Option<bool>,
	/// Declared thinking/reasoning effort levels when upstream sends
	/// them (`thinking.levels` on the wire; normalized lowercase,
	/// `"off"` mapped to `"none"`, capped at 8). `None` = undeclared —
	/// consumers fall back to `reasoning` alone.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub thinking_levels:   Option<Vec<String>>,
	/// Input modalities when declared (`input` on the wire; legacy
	/// catalog `input`, crates/aragent/src/catalog.rs:39; OMP TS
	/// config/model-registry.ts:2770). `input_modalities`/`modalities`
	/// accepted as aliases for upstream dialects.
	#[serde(
		default,
		skip_serializing_if = "Option::is_none",
		alias = "input_modalities",
		alias = "modalities"
	)]
	pub input:             Option<Vec<String>>,
	/// Normalized per-token cost rates when declared (legacy catalog
	/// `cost`, crates/aragent/src/catalog.rs:58; OMP TS
	/// config/model-registry.ts:2772). `None` = undeclared.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub cost:              Option<ModelCost>,
}

impl ModelInfo {
	/// Declared image input (OMP TS `model.input` gate,
	/// `session/session-provider-boundary.ts:233`): `Some(true)` only when
	/// the upstream declared an `image` modality. Undeclared (`None` in
	/// `input`) is not evidence either way — callers decide their own
	/// fallback instead of reading a fabricated `false` here.
	#[must_use]
	pub fn supports_images(&self) -> bool {
		self
			.input
			.as_ref()
			.is_some_and(|modalities| modalities.iter().any(|m| m.eq_ignore_ascii_case("image")))
	}
}

/// Upstream-declared cost rates for one token class, as sent by the
/// provider (units are the upstream's; consumers must not reinterpret).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelCost {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub input:       Option<f64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub output:      Option<f64>,
	#[serde(default, skip_serializing_if = "Option::is_none", alias = "cacheRead")]
	pub cache_read:  Option<f64>,
	#[serde(default, skip_serializing_if = "Option::is_none", alias = "cacheWrite")]
	pub cache_write: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct ModelRequest {
	pub model:               String,
	/// Owned system-context prefix, sent before `messages`.
	pub system_messages:     Vec<Message>,
	/// History messages: shared snapshot of the actor's message
	/// mirror (one-off requests own their vec via `Arc::new`), so a
	/// per-step clone is a refcount bump, never an element clone.
	pub messages:            Arc<Vec<Message>>,
	/// Date/cwd-prepended replacement for `messages[index]` (the first
	/// user message): one additional cloned message, and the stored
	/// history is never mutated for the wire.
	pub first_user_override: Option<(usize, Message)>,
	/// Tool definitions advertised to the model: the actor's latched
	/// roster (`RosterLatch`), shared by `Arc` across steps of a turn.
	pub tools:               Arc<[ToolDefinition]>,
	/// `roster_fingerprint(tools)`; `0` when the roster is empty or
	/// unset by a one-off caller (the router then never caches).
	pub roster_fingerprint:  u64,
	/// Per-prompt reasoning effort level, passed through verbatim
	/// (already trimmed/validated by the engine prompt path); `None`
	/// keeps the provider default and emits no wire field.
	pub thinking_level:      Option<String>,
	/// Per-prompt output-token cap; `None` keeps the provider default
	/// and emits no wire field.
	pub max_output_tokens:   Option<u64>,
}

impl ModelRequest {
	/// Wire-order messages: system prefix, then history with the
	/// first-user override substituted at its index.
	pub fn iter_messages(&self) -> impl Iterator<Item = &Message> {
		let override_ref = self.first_user_override.as_ref();
		let history =
			self
				.messages
				.iter()
				.enumerate()
				.map(move |(index, message)| match override_ref {
					Some((override_index, override_message)) if *override_index == index => {
						override_message
					},
					_ => message,
				});
		self.system_messages.iter().chain(history)
	}

	/// Owned wire-order copy (recording test fakes cannot hold the
	/// borrowed history slice).
	pub fn materialized_messages(&self) -> Vec<Message> {
		self.iter_messages().cloned().collect()
	}
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelUsage {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub input_tokens:       Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub output_tokens:      Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub cache_read_tokens:  Option<u64>,
	/// Legacy-journal carrier only: parsers fold cache writes into
	/// `input_tokens` and never set this; legacy `.jsonl` folds still
	/// read it into `input_tokens` for backward compatibility.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub cache_write_tokens: Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub reasoning_tokens:   Option<u64>,
	/// Engine-measured time from stream start to the first delta of this
	/// request (milliseconds); `None` when no delta arrived (e.g. a
	/// non-streaming response) or timing was not measured.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub ttft_ms:            Option<u64>,
	/// Engine-measured duration of this request's successful stream
	/// attempt, in milliseconds. Turn/session folds sum these so footer
	/// throughput divides by model time, not tool/idle wall-clock.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub duration_ms:        Option<u64>,
	/// Decode-span time in milliseconds: provider-native generation
	/// timing (`timings.predicted_ms` / `eval_duration`) when reported,
	/// otherwise the engine's stall-filtered inter-delta span. Turn and
	/// session folds sum these for footer throughput.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub generation_ms:      Option<u64>,
	/// Provider-reported total cost for this request, when the provider
	/// itself reports one in its usage payload. The router model listing
	/// carries no pricing, so this stays `None` unless reported — it is
	/// never derived from a local price table.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub cost:               Option<f64>,
	/// Provider-reported premium-request count for this request, when
	/// reported; `None` otherwise (no local source exists to derive it).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub premium_requests:   Option<u64>,
}

impl ModelUsage {
	/// True when any token counter is present. Timing-only records
	/// (engine-measured `ttft_ms`/`duration_ms` on a response whose
	/// provider reported no usage) return false so context derivation
	/// never reads them as a zero-token prompt.
	pub fn has_token_counts(&self) -> bool {
		self.input_tokens.is_some()
			|| self.output_tokens.is_some()
			|| self.cache_read_tokens.is_some()
			// Legacy journals may carry a write count outside input.
			|| self.cache_write_tokens.is_some()
			|| self.reasoning_tokens.is_some()
	}
}

/// Estimated token composition of the current context beside the
/// authoritative provider-reported [`ContextUsage::used_tokens`]. Every
/// field is a local `chars/4` estimate (`estimated: true`), never a
/// provider claim; the breakdown is optional and never feeds percent or
/// compaction math.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBreakdown {
	/// System blocks (base prompt, workspace rules, memory, model line).
	#[serde(default)]
	pub system:       u64,
	/// Serialized tool roster (`RosterLatch::tools_tokens`).
	#[serde(default)]
	pub tools:        u64,
	/// User/assistant conversation messages in history.
	#[serde(default)]
	pub conversation: u64,
	/// Tool result messages in history.
	#[serde(default)]
	pub tool_results: u64,
	/// Compaction summary message at the head of history, when present.
	#[serde(default)]
	pub summary:      u64,
	/// Always true: these are local estimates, not provider counts.
	#[serde(default)]
	pub estimated:    bool,
}

/// Prompt-token load of the latest assistant reply against the model's
/// context window, computed by the engine so every UI renders the same
/// percent. `used_tokens` is input + cache-read of that reply's usage
/// (two-counter invariant: total prompt = input + cache-read; legacy
/// cache-write records are normalized into input here).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUsage {
	pub used_tokens:       u64,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub window:            Option<u64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub percent:           Option<u32>,
	/// Resolved input-token cap for the responding model, when the
	/// provider declares one (compaction reserve math).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub input_limit:       Option<u64>,
	/// Resolved max output tokens for the responding model, when
	/// declared (compaction reserve math).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_output_tokens: Option<u64>,
	/// Optional estimated composition of the current context, attached at
	/// `ContextUsage` recompute boundaries. Absent in older payloads.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub breakdown:         Option<ContextBreakdown>,
}

impl ContextUsage {
	pub fn from_usage(usage: &ModelUsage, window: Option<u64>) -> Self {
		// Legacy normalization: older journals stored the write count
		// separately (input' = input + write), so fold it back in.
		let used_tokens = usage
			.input_tokens
			.unwrap_or(0)
			.saturating_add(usage.cache_write_tokens.unwrap_or(0))
			.saturating_add(usage.cache_read_tokens.unwrap_or(0));
		let window = window.filter(|w| *w > 0);
		let percent = window
			.map(|w| u32::try_from((used_tokens.saturating_mul(100) / w).min(100)).unwrap_or(100));
		Self {
			used_tokens,
			window,
			percent,
			input_limit: None,
			max_output_tokens: None,
			breakdown: None,
		}
	}
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelDelta {
	Text(String),
	Reasoning(String),
	/// One streamed tool-call chunk while the provider is still emitting
	/// arguments (before the final `ModelResponse`). `slot` is the
	/// provider's stable ordinal for this call within the streamed
	/// response (the router accumulator's resolved slot); `id`/`name`
	/// are the best-known identity *after* merging this chunk, so early
	/// chunks may still carry `None`. `arguments_delta` is the raw
	/// arguments fragment (usually partial JSON) — consumers must treat
	/// it as an ephemeral preview only; the parsed arguments in the
	/// final response stay authoritative. Adapted by principle from OMP
	/// TS streaming tool previews (`__partialJson` stash,
	/// ~/omp-work/.../modes/components/tool-execution.ts:130-149).
	ToolArguments {
		slot:            usize,
		id:              Option<String>,
		name:            Option<String>,
		arguments_delta: String,
	},
}

#[derive(Debug, Clone)]
pub struct ModelResponse {
	pub text:          String,
	pub tool_calls:    Vec<ToolCall>,
	pub reasoning:     String,
	pub usage:         Option<ModelUsage>,
	pub finish_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum AgentEvent {
	#[serde(rename = "turn.started")]
	TurnStarted { session_id: String, turn_id: TurnId },
	#[serde(rename = "assistant.delta")]
	AssistantDelta {
		session_id: Arc<str>,
		turn_id:    Arc<str>,
		text:       String,
		/// 1-based LLM-request ordinal within `turn_id` (0 = legacy/absent).
		#[serde(default, skip_serializing_if = "is_zero_u32")]
		step_index: u32,
	},
	#[serde(rename = "assistant.reasoning_delta")]
	AssistantReasoningDelta {
		session_id: Arc<str>,
		turn_id:    Arc<str>,
		text:       String,
		/// 1-based LLM-request ordinal within `turn_id` (0 = legacy/absent).
		#[serde(default, skip_serializing_if = "is_zero_u32")]
		step_index: u32,
	},
	#[serde(rename = "assistant.message")]
	AssistantMessage {
		session_id: String,
		seq:        u64,
		ts:         u64,
		turn_id:    TurnId,
		text:       String,
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		tool_calls: Vec<ToolCall>,
		#[serde(default, skip_serializing_if = "String::is_empty")]
		reasoning:  String,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		usage:      Option<ModelUsage>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		model:      Option<String>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		context:    Option<ContextUsage>,
		/// 1-based LLM-request ordinal within `turn_id` (0 = legacy/absent).
		#[serde(default, skip_serializing_if = "is_zero_u32")]
		step_index: u32,
	},
	#[serde(rename = "user.message")]
	UserMessage {
		session_id:  String,
		seq:         u64,
		ts:          u64,
		turn_id:     String,
		text:        String,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		prompt_id:   Option<String>,
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		attachments: Vec<Attachment>,
	},
	#[serde(rename = "tool.started")]
	ToolStarted {
		session_id:   String,
		call_id:      String,
		name:         String,
		#[serde(default)]
		arguments:    Value,
		#[serde(default, skip_serializing_if = "String::is_empty")]
		args_summary: String,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		ts:           Option<u64>,
		/// 1-based LLM-request ordinal within the turn (0 = legacy/absent).
		#[serde(default, skip_serializing_if = "is_zero_u32")]
		step_index:   u32,
	},
	/// Incremental output chunk from a still-running tool (bash via the
	/// `Shell::exec_with_progress` port): delta semantics like
	/// `assistant.delta` — consumers append `text` to the running tool
	/// keyed by `call_id`. Ephemeral (no `seq`, never journaled); the
	/// durable `tool.result` that follows supersedes it and stays
	/// authoritative. Adapted from pi-agent `ToolUpdate`
	/// (crates/pi-agent/src/loop.rs:328-332), narrowed to a text delta.
	#[serde(rename = "tool.update")]
	ToolUpdate { session_id: String, call_id: String, text: String },
	/// Ephemeral streamed tool-arguments chunk emitted while the model
	/// is still streaming a tool call (before `assistant.message` /
	/// `tool.started`): delta semantics like `assistant.delta` —
	/// consumers append `arguments_delta` keyed by `slot` (bounded
	/// preview only). No `seq`, never journaled; the durable
	/// `assistant.message` tool calls and `tool.started` arguments that
	/// follow supersede it and stay authoritative. A distinct variant
	/// (not `ToolUpdate`, which reports output of an already-running
	/// tool) because this fires *before* the tool exists and carries
	/// call identity (`slot`/`call_id`/`name`), not output text.
	/// Principle from OMP TS streaming diff previews
	/// (~/omp-work/.../modes/components/tool-execution.ts:108-118,130-149).
	#[serde(rename = "tool.arguments_delta")]
	ToolArgumentsDelta {
		session_id:      Arc<str>,
		turn_id:         Arc<str>,
		/// Provider ordinal of this call within the streamed response;
		/// stable across chunks of one attempt. Pairs with `attempt`
		/// to key pre-id fragments.
		#[serde(default, skip_serializing_if = "is_zero_usize")]
		slot:            usize,
		/// Provider retry attempt that produced the chunk (0 = first);
		/// a retried stream reuses slots, so previews must not append
		/// across attempts.
		#[serde(default, skip_serializing_if = "is_zero_u32")]
		attempt:         u32,
		#[serde(default, skip_serializing_if = "String::is_empty")]
		call_id:         String,
		#[serde(default, skip_serializing_if = "String::is_empty")]
		name:            String,
		arguments_delta: String,
		/// 1-based LLM-request ordinal within `turn_id` (0 = legacy/absent).
		#[serde(default, skip_serializing_if = "is_zero_u32")]
		step_index:      u32,
	},
	/// Ephemeral (never journaled): the retry loop is about to sleep
	/// `delay_ms` before retrying the step after a transient provider
	/// failure. Cancellable like any live work (`turn.cancel` aborts the
	/// wait); superseded by the next delta/terminal event. `reason` is
	/// the triggering `ErrorCode` wire name (`RateLimited`, `Timeout`, …).
	#[serde(rename = "turn.retry_wait")]
	RetryWait {
		session_id: String,
		turn_id:    String,
		/// 1-based retry ordinal (first retry after the initial attempt).
		attempt:    u32,
		/// Planned sleep before the next attempt, in milliseconds.
		delay_ms:   u64,
		reason:     String,
	},
	#[serde(rename = "tool.result")]
	ToolResult {
		session_id:          String,
		seq:                 u64,
		ts:                  u64,
		call_id:             String,
		ok:                  bool,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		content:             Option<String>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		error:               Option<ApiError>,
		#[serde(default, skip_serializing_if = "is_false")]
		truncated:           bool,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		edit_context_before: Option<String>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		edit_context_after:  Option<String>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		details:             Option<Value>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		duration_ms:         Option<u64>,
		/// 1-based LLM-request ordinal within the turn that produced the
		/// call (0 = legacy/absent).
		#[serde(default, skip_serializing_if = "is_zero_u32")]
		step_index:          u32,
	},
	#[serde(rename = "approval.requested")]
	ApprovalRequested {
		request_id:      String,
		session_id:      String,
		call_id:         String,
		tool:            String,
		summary:         String,
		#[serde(default)]
		arguments:       Value,
		/// Subject-derived `AllowAlways` patterns the approval can
		/// be remembered by (empty = one-shot only).
		#[serde(default)]
		always_patterns: Vec<String>,
		/// Short subagent session id when the prompt originates
		/// inside a subagent turn; absent at the top level.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		origin:          Option<String>,
		#[serde(default)]
		tier:            ApprovalTier,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		ts:              Option<u64>,
	},
	/// Ephemeral interactive `ask` prompt (OMP TS `ask.ts` dialog; legacy
	/// `AskChannel`, crates/pi-agent/src/tools/ask.rs:103-106): the tool is
	/// waiting on the user. Wire shape mirrors `approval.requested` plus the
	/// normalized questions. Never journaled; the durable `tool.result`
	/// carries the formatted answer.
	#[serde(rename = "ask.requested")]
	AskRequested {
		request_id: String,
		session_id: String,
		call_id:    String,
		questions:  Vec<AskQuestion>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		ts:         Option<u64>,
	},
	#[serde(rename = "turn.finished")]
	TurnFinished {
		session_id: String,
		seq:        u64,
		ts:         u64,
		turn_id:    TurnId,
		status:     TurnStatus,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		error:      Option<ApiError>,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		reason:     Option<String>,
		/// Engine-accumulated turn rollup (absent on legacy events).
		#[serde(default, skip_serializing_if = "Option::is_none")]
		summary:    Option<TurnSummary>,
	},
	#[serde(rename = "session.renamed")]
	SessionRenamed { session_id: String, seq: u64, ts: u64, title: String },
	/// Ephemeral (never journaled): a `session.rewind` truncated this
	/// session's journal before `target_seq`, dropping that user message and
	/// everything after it. Clients reload the authoritative snapshot
	/// (rewinds are snapshot-affecting, not event-append affecting) and
	/// restore `text` to the composer draft. `target_seq` is the dropped
	/// user message's seq, NOT this event's own seq — it carries no journal
	/// seq and must not advance replay watermarks.
	#[serde(rename = "session.rewound")]
	SessionRewound {
		session_id: String,
		target_seq: u64,
		#[serde(default, skip_serializing_if = "String::is_empty")]
		text:       String,
	},
	/// Live mirror of a durable `session.compacted` journal event.
	#[serde(rename = "session.compacted")]
	ContextCompacted {
		session_id:          String,
		seq:                 u64,
		ts:                  u64,
		#[serde(default, skip_serializing_if = "String::is_empty")]
		summary:             String,
		compacted_until_seq: u64,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		tokens_before:       u64,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		tokens_after:        u64,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		model:               Option<String>,
		/// Provider usage billed for the summarization call (mirrors the
		/// durable event field; absent on legacy journals).
		#[serde(default, skip_serializing_if = "Option::is_none")]
		usage:               Option<ModelUsage>,
		/// Compacted context load (summary+tail estimate vs window),
		/// mirroring `AssistantMessage.context` so live UIs drop their
		/// percent immediately instead of on the next reply.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		context:             Option<ContextUsage>,
	},
	/// Live mirror of a durable `session.context_masked` journal event.
	/// The event is journaled but not part of the replay watermark set on
	/// the client (see `ProtocolEventDecoder.kt`): its seq never advances
	/// the durable watermark and never triggers a gap resync.
	#[serde(rename = "session.context_masked")]
	ContextMasked {
		session_id:       String,
		seq:              u64,
		ts:               u64,
		masked_until_seq: u64,
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		masked_results:   Vec<MaskedToolRef>,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		tokens_before:    u64,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		tokens_after:     u64,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		model:            Option<String>,
	},
	/// Live mirror of a durable `ttsr_injection` journal event,
	/// mirroring the [`Self::SessionRenamed`] shape. Like
	/// `SessionRenamed`, its `seq` is NOT a replay watermark source
	/// on the client (see `ProtocolEventDecoder.kt`).
	#[serde(rename = "ttsr_injection")]
	TtsrInjection {
		session_id: String,
		seq:        u64,
		ts:         u64,
		turn_id:    TurnId,
		#[serde(default, skip_serializing_if = "Vec::is_empty")]
		rules:      Vec<String>,
	},
	/// Ephemeral bridge congestion marker (emitted by the Android bridge
	/// when its bounded event queue dropped events): carries the dropped
	/// count and emit time, no `seq`/`session_id`, never journaled.
	/// Consumers strip it before decoding and resync the authoritative
	/// session snapshot instead of watermarking or rendering it.
	/// `durable_dropped` counts only dropped events from the
	/// durable watermark set (`ToolResult`/`AssistantMessage`/
	/// `UserMessage`/`ContextCompacted` plus control kinds); when it
	/// is non-zero the marker is delivered at the head of the next
	/// drain batch so the client resyncs immediately instead of
	/// replaying a stale backlog first. Omitted from the wire when 0
	/// (back-compat with older clients).
	#[serde(rename = "bridge.overflow")]
	BridgeOverflow {
		dropped:         u64,
		ts:              u64,
		#[serde(default, skip_serializing_if = "is_zero_u64")]
		durable_dropped: u64,
	},
}

fn is_false(value: &bool) -> bool {
	!*value
}

fn is_zero_usize(value: &usize) -> bool {
	*value == 0
}

fn is_zero_u32(value: &u32) -> bool {
	*value == 0
}

fn is_zero_u64(value: &u64) -> bool {
	*value == 0
}

#[must_use]
pub fn now_ms() -> u64 {
	let duration = SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.unwrap_or_default();
	u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Howard Hinnant's `civil_from_days` (public domain formula): days
/// since the Unix epoch to `(year, month, day)`. Single home for the
/// civil-date algorithm (context-build date reminder).
#[must_use]
pub fn civil_from_days(z_in: i64) -> (i64, u32, u32) {
	let z = z_in + 719_468;
	let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
	let doe = (z - era * 146_097) as u64;
	let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
	let y = yoe as i64 + era * 400;
	let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
	let mp = (5 * doy + 2) / 153;
	let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
	let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
	(y + if month <= 2 { 1 } else { 0 }, month, d)
}

/// Exact length of the `serde_json` serialization of `value`, counted
/// through a writing sink instead of allocating the serialized String:
/// `Value`'s `Display` streams its serialization through the
/// formatter, so the count is definitionally
/// `value.to_string().len()` with no allocation.
#[must_use]
pub fn json_serialized_len(value: &Value) -> usize {
	struct CountingWriter(usize);
	impl std::fmt::Write for CountingWriter {
		fn write_str(&mut self, s: &str) -> std::fmt::Result {
			self.0 = self.0.saturating_add(s.len());
			Ok(())
		}
	}
	let mut counter = CountingWriter(0);
	let _ = std::fmt::Write::write_fmt(&mut counter, format_args!("{value}"));
	counter.0
}

/// Opaque ID without `:` or path separators: `{prefix}-{uuid-v4}`
/// (lowercase hyphenated hex, so `validate_session_id` accepts it
/// wherever session-shaped ids are checked).
///
/// Random rather than timestamp/pid/counter as before: no caller
/// sorts by these IDs — journal order is `seq`, session lists order
/// by activity timestamps with id only as an equal-key tie-break —
/// so the old monotonic-ish ordering bought nothing.
#[must_use]
pub fn unique_id(prefix: &str) -> String {
	format!("{prefix}-{}", Uuid::new_v4())
}

pub fn validate_session_id(id: &str) -> Result<()> {
	if id.is_empty() || id == "." || id == ".." || id.len() > 128 {
		return Err(ApiError::invalid_request("invalid session id"));
	}
	if !id
		.bytes()
		.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
	{
		return Err(ApiError::invalid_request(
			"session id allows only [A-Za-z0-9._-] and no path separators",
		));
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn session_ids_reject_colons_and_paths() {
		assert!(validate_session_id("s-1").is_ok());
		assert!(validate_session_id("bad:id").is_err());
		assert!(validate_session_id("..").is_err());
		assert!(validate_session_id("a/b").is_err());
	}

	#[test]
	fn model_info_metadata_is_additive_and_absent_when_undeclared() {
		let bare: ModelInfo = serde_json::from_str(r#"{"id":"m"}"#).expect("legacy payload");
		assert_eq!(bare.reasoning, None);
		assert_eq!(bare.input, None);
		assert_eq!(bare.cost, None);
		let bare_value = serde_json::to_value(&bare).expect("serialize bare");
		assert!(bare_value.get("reasoning").is_none());
		assert!(bare_value.get("input").is_none());
		assert!(bare_value.get("cost").is_none());

		let rich: ModelInfo = serde_json::from_str(
			r#"{"id":"m","reasoning":true,"input_modalities":["text","image"],"cost":{"input":1.5,"output":6,"cacheRead":0.3}}"#,
		)
		.expect("rich payload");
		assert_eq!(rich.reasoning, Some(true));
		assert_eq!(rich.input.as_deref(), Some(["text".to_string(), "image".to_string()].as_slice()));
		let cost = rich.cost.expect("cost");
		assert_eq!(cost.input, Some(1.5));
		assert_eq!(cost.output, Some(6.0));
		assert_eq!(cost.cache_read, Some(0.3));
		assert_eq!(cost.cache_write, None);
	}

	#[test]
	fn assistant_message_data_serializes_reasoning_and_usage_additively() {
		let data = AssistantMessageData {
			text:       "hi".to_string(),
			tool_calls: Vec::new(),
			reasoning:  "think".to_string(),
			usage:      Some(ModelUsage {
				input_tokens: Some(10),
				output_tokens: Some(5),
				cache_read_tokens: Some(2),
				cache_write_tokens: None,
				reasoning_tokens: None,
				..Default::default()
			}),
			model:      Some("m-1".to_string()),
			synthetic:  false,
			step_index: 0,
		};
		let value = serde_json::to_value(&data).expect("serialize");
		assert!(value.get("step_index").is_none(), "zero step_index is omitted");
		assert_eq!(value["text"], "hi");
		assert_eq!(value["reasoning"], "think");
		assert_eq!(value["usage"]["input_tokens"], 10);
		assert_eq!(value["usage"]["output_tokens"], 5);
		assert_eq!(value["usage"]["cache_read_tokens"], 2);
		assert!(value["usage"].get("cache_write_tokens").is_none());
		assert!(value["usage"].get("ttft_ms").is_none());
		assert!(value["usage"].get("duration_ms").is_none());
		assert!(value["usage"].get("generation_ms").is_none());
		assert!(value["usage"].get("cost").is_none());
		assert!(value["usage"].get("premium_requests").is_none());
		assert_eq!(value["model"], "m-1");
		assert!(value.get("synthetic").is_none(), "non-synthetic rows omit the flag");

		let minimal: AssistantMessageData =
			serde_json::from_str(r#"{"text":"legacy"}"#).expect("legacy data");
		assert_eq!(minimal.reasoning, "");
		assert!(minimal.usage.is_none());
		assert!(minimal.model.is_none());
		assert!(!minimal.synthetic, "legacy rows default to non-synthetic");
		assert_eq!(minimal.step_index, 0, "legacy rows have no step ordinal");

		let empty = AssistantMessageData {
			text:       "legacy".to_string(),
			tool_calls: Vec::new(),
			reasoning:  String::new(),
			usage:      None,
			model:      None,
			synthetic:  true,
			step_index: 2,
		};
		let value = serde_json::to_value(&empty).expect("serialize");
		assert!(value.get("reasoning").is_none());
		assert!(value.get("usage").is_none());
		assert_eq!(value["synthetic"], true, "synthetic rows serialize the flag");
		assert_eq!(value["step_index"], 2);
	}

	#[test]
	fn legacy_header_and_summary_parse_without_new_fields() {
		let header: SessionHeader = serde_json::from_str(
			r#"{"type":"session.header","v":1,"session_id":"s-1","created_at":7,"workspace":"default"}"#,
		)
		.expect("legacy header");
		assert!(header.parent_session_id.is_none());
		assert!(header.forked_from_seq.is_none());
		let value = serde_json::to_value(&header).expect("header");
		assert!(value.get("parent_session_id").is_none());
		assert!(value.get("forked_from_seq").is_none());

		let summary: SessionSummary =
			serde_json::from_str(r#"{"id":"s-1","created_at":7,"workspace":"default"}"#)
				.expect("legacy summary");
		assert!(summary.title.is_none());
		assert!(summary.last_activity_at.is_none());
		assert!(summary.file_size_bytes.is_none());
		assert!(summary.message_count.is_none());
		assert!(summary.model.is_none());
		assert!(!summary.pinned);
		assert!(!summary.archived);
		assert!(summary.fork_of.is_none());
		assert!(summary.last_turn_status.is_none());
		assert!(!summary.corrupt);
		let value = serde_json::to_value(&summary).expect("summary");
		assert!(value.get("title").is_none());
		assert!(value.get("model").is_none());
		assert!(value.get("pinned").is_none());
		assert!(value.get("archived").is_none());
		assert!(value.get("fork_of").is_none());
		assert!(value.get("last_turn_status").is_none());
		assert!(value.get("corrupt").is_none());

		let event: JournalEvent = serde_json::from_str(
			r#"{"seq":1,"event_id":"ev-1","ts":9,"type":"assistant.message","turn_id":"t-1","data":{"text":"hi"}}"#,
		)
		.expect("legacy event");
		match event.kind {
			EventKind::AssistantMessage { data, .. } => assert!(data.model.is_none()),
			other => panic!("unexpected kind: {other:?}"),
		}
	}

	#[test]
	fn header_v2_validates_and_v1_is_rejected() {
		let current = SessionHeader::new("s-1", "workspace");
		assert_eq!(current.v, SESSION_HEADER_VERSION);
		assert_eq!(SESSION_HEADER_VERSION, 2);
		assert!(current.validate("s-1").is_ok());
		// v1 still parses (legacy shape above) but validation rejects
		// it: old journals are unreadable by design after the bump.
		let legacy: SessionHeader = serde_json::from_str(
			r#"{"type":"session.header","v":1,"session_id":"s-1","created_at":7,"workspace":"default"}"#,
		)
		.expect("legacy header parses");
		let error = legacy.validate("s-1").expect_err("v1 rejected");
		assert_eq!(error.code, ErrorCode::Corrupt);
		assert_eq!(error.message, "unsupported session log version");
	}

	#[test]
	fn session_renamed_event_round_trips() {
		let event = JournalEvent {
			seq:      3,
			event_id: "ev-3".to_string(),
			ts:       42,
			kind:     EventKind::SessionRenamed { title: "New name".to_string() },
		};
		let value = serde_json::to_value(&event).expect("serialize event");
		assert_eq!(value["type"], "session.renamed");
		assert_eq!(value["title"], "New name");
		let parsed: JournalEvent = serde_json::from_value(value).expect("parse event");
		match parsed.kind {
			EventKind::SessionRenamed { title } => assert_eq!(title, "New name"),
			other => panic!("unexpected kind: {other:?}"),
		}
	}

	#[test]
	fn ttsr_injection_and_context_overflow_wire_shapes() {
		assert_eq!(ErrorCode::ContextOverflow.as_str(), "ContextOverflow");
		assert_eq!(
			serde_json::to_value(ErrorCode::ContextOverflow).expect("serialize code"),
			serde_json::json!("ContextOverflow")
		);
		let event = JournalEvent {
			seq:      4,
			event_id: "ev-4".to_string(),
			ts:       43,
			kind:     EventKind::TtsrInjection {
				turn_id:   "t1".to_string(),
				rules:     vec!["probe-check".to_string()],
				injection: "probe the endpoint".to_string(),
			},
		};
		let value = serde_json::to_value(&event).expect("serialize event");
		assert_eq!(value["type"], "ttsr_injection");
		assert_eq!(value["turn_id"], "t1");
		assert_eq!(value["rules"], serde_json::json!(["probe-check"]));
		assert_eq!(value["injection"], "probe the endpoint");
		let parsed: JournalEvent = serde_json::from_value(value).expect("parse event");
		match parsed.kind {
			EventKind::TtsrInjection { turn_id, rules, injection } => {
				assert_eq!(turn_id, "t1");
				assert_eq!(rules, vec!["probe-check".to_string()]);
				assert_eq!(injection, "probe the endpoint");
			},
			other => panic!("unexpected kind: {other:?}"),
		}
		// Empty rules are omitted on the wire and default on parse.
		let empty = AgentEvent::TtsrInjection {
			session_id: "s1".to_string(),
			seq:        4,
			ts:         43,
			turn_id:    "t1".to_string(),
			rules:      Vec::new(),
		};
		let value = serde_json::to_value(&empty).expect("serialize live event");
		assert_eq!(value["type"], "ttsr_injection");
		assert!(value.get("rules").is_none());
		let parsed: AgentEvent = serde_json::from_value(serde_json::json!({
			"type": "ttsr_injection",
			"session_id": "s1",
			"seq": 4,
			"ts": 43,
			"turn_id": "t1"
		}))
		.expect("parse live event");
		match parsed {
			AgentEvent::TtsrInjection { rules, .. } => assert!(rules.is_empty()),
			other => panic!("unexpected event: {other:?}"),
		}
	}

	#[test]
	fn bridge_overflow_wire_shape() {
		let event = AgentEvent::BridgeOverflow {
			dropped:         3,
			ts:              123,
			durable_dropped: 0,
		};
		let value = serde_json::to_value(&event).expect("serialize live event");
		assert_eq!(value["type"], "bridge.overflow");
		assert_eq!(value["dropped"], 3);
		assert_eq!(value["ts"], 123);
		// durable_dropped omitted at 0 (back-compat with older clients).
		assert!(value.get("durable_dropped").is_none());
		assert!(value.get("seq").is_none());
		assert!(value.get("session_id").is_none());
		let parsed: AgentEvent = serde_json::from_value(value).expect("parse live event");
		match parsed {
			AgentEvent::BridgeOverflow { dropped, ts, durable_dropped } => {
				assert_eq!(dropped, 3);
				assert_eq!(ts, 123);
				assert_eq!(durable_dropped, 0);
			},
			other => panic!("unexpected event: {other:?}"),
		}
		// A durable marker carries the count on the wire.
		let durable = AgentEvent::BridgeOverflow {
			dropped:         5,
			ts:              124,
			durable_dropped: 2,
		};
		let value = serde_json::to_value(&durable).expect("serialize durable marker");
		assert_eq!(value["dropped"], 5);
		assert_eq!(value["durable_dropped"], 2);
		let parsed: AgentEvent = serde_json::from_value(value).expect("parse durable marker");
		match parsed {
			AgentEvent::BridgeOverflow { dropped, ts, durable_dropped } => {
				assert_eq!(dropped, 5);
				assert_eq!(ts, 124);
				assert_eq!(durable_dropped, 2);
			},
			other => panic!("unexpected event: {other:?}"),
		}
	}

	#[test]
	fn ids_are_opaque_and_unique() {
		let first = unique_id("ev");
		let second = unique_id("ev");
		assert_ne!(first, second);
		assert!(!first.contains(':'));
		assert!(validate_session_id(&first).is_ok());
	}

	#[test]
	fn context_usage_sums_prompt_counters_and_clamps_percent() {
		let usage = ModelUsage {
			input_tokens: Some(8),
			output_tokens: Some(100),
			cache_read_tokens: Some(2),
			cache_write_tokens: Some(1),
			reasoning_tokens: None,
			..Default::default()
		};
		let windowed = ContextUsage::from_usage(&usage, Some(1000));
		assert_eq!(windowed.used_tokens, 11);
		assert_eq!(windowed.percent, Some(1));
		let unwindowed = ContextUsage::from_usage(&usage, None);
		assert_eq!(unwindowed.window, None);
		assert_eq!(unwindowed.percent, None);
		let over = ContextUsage::from_usage(&usage, Some(5));
		assert_eq!(over.percent, Some(100));
	}

	#[test]
	fn context_usage_breakdown_is_optional_and_marks_estimates() {
		let legacy: ContextUsage =
			serde_json::from_str(r#"{"used_tokens":42,"window":100,"percent":42}"#)
				.expect("legacy payload without breakdown decodes");
		assert_eq!(legacy.used_tokens, 42);
		assert!(legacy.breakdown.is_none(), "old payloads carry no breakdown");

		let value = serde_json::to_value(ContextUsage {
			used_tokens:       42,
			window:            Some(100),
			percent:           Some(42),
			input_limit:       None,
			max_output_tokens: None,
			breakdown:         Some(ContextBreakdown {
				system:       10,
				tools:        20,
				conversation: 5,
				tool_results: 3,
				summary:      4,
				estimated:    true,
			}),
		})
		.expect("serialize context usage");
		assert_eq!(value["breakdown"]["estimated"], true);
		assert_eq!(value["breakdown"]["system"], 10);
		assert_eq!(value["breakdown"]["tool_results"], 3);
		let roundtrip: ContextUsage = serde_json::from_value(value).expect("roundtrip usage");
		assert_eq!(roundtrip.breakdown.expect("breakdown").tools, 20);

		let partial: ContextBreakdown =
			serde_json::from_str(r#"{"system":7,"estimated":true}"#).expect("partial breakdown");
		assert_eq!(partial.system, 7);
		assert_eq!(partial.tools, 0);
		assert_eq!(partial.conversation, 0);

		let usage = ModelUsage { input_tokens: Some(8), ..Default::default() };
		let plain = serde_json::to_value(ContextUsage::from_usage(&usage, None))
			.expect("serialize plain usage");
		assert!(plain.get("breakdown").is_none(), "absent breakdown is omitted");
	}

	#[test]
	fn estimate_tools_tokens_sizes_serialized_roster() {
		assert_eq!(estimate_tools_tokens(&[]), 0);
		let tool = ToolDefinition {
			name:        "read".to_string(),
			description: "read a file".to_string(),
			parameters:  serde_json::json!({"type": "object", "properties": {}}),
		};
		let serialized = serde_json::to_string(std::slice::from_ref(&tool)).expect("serialize");
		assert_eq!(
			estimate_tools_tokens(std::slice::from_ref(&tool)),
			u64::try_from(serialized.len() / 4).expect("length fits")
		);
		let larger = ToolDefinition { description: "d".repeat(400), ..tool.clone() };
		assert!(estimate_tools_tokens(&[larger]) > estimate_tools_tokens(&[tool]));
	}

	#[test]
	fn attachment_validation_bounds_and_allowlist() {
		let image = Attachment {
			kind:        "image".to_string(),
			mime:        "image/png".to_string(),
			name:        Some("cat.png".to_string()),
			data_base64: "aGVsbG8=".into(),
			staged_path: None,
		};
		assert!(image.validate().is_ok());
		assert_eq!(decode_base64("aGVsbG8=").expect("decode"), b"hello");
		assert_eq!(decode_base64("aGk=").expect("decode"), b"hi");
		assert!(decode_base64("aGk").is_err());
		assert_eq!(encode_base64(b"hello"), "aGVsbG8=");
		assert!(decode_base64("aGl=").is_err(), "nonzero trailing bits reject");
		let bad_mime = Attachment { mime: "image/tiff".to_string(), ..image.clone() };
		assert!(bad_mime.validate().is_err());
		let bad_kind = Attachment { kind: "audio".to_string(), ..image.clone() };
		assert!(bad_kind.validate().is_err());
		let bad_b64 = Attachment { data_base64: "not*base64".into(), ..image.clone() };
		assert!(bad_b64.validate().is_err());
		let text_file = Attachment {
			kind:        "file".to_string(),
			mime:        "text/plain".to_string(),
			name:        Some("notes.txt".to_string()),
			data_base64: "aGVsbG8=".into(),
			staged_path: None,
		};
		assert!(text_file.validate().is_ok());
		let binary_file = Attachment { data_base64: "/w==".into(), ..text_file.clone() };
		assert!(binary_file.validate().is_err());
		let oversize = Attachment {
			data_base64: "A".repeat(MAX_ATTACHMENT_BYTES / 3 * 4 + 8).into(),
			..image.clone()
		};
		assert!(oversize.validate().is_err());

		// Staged references: pre-materialization (empty data) is valid,
		// traversal/absolute paths reject, and the staged cap (16 MiB)
		// replaces the inline 2 MiB cap once bytes are materialized.
		let staged_empty = Attachment {
			data_base64: "".into(),
			staged_path: Some("att-1.png".to_string()),
			..image.clone()
		};
		assert!(staged_empty.validate().is_ok());
		for bad_path in ["../x.png", "/abs/x.png", "a//b.png", "a\\b.png", "a/./b.png", ""] {
			let bad = Attachment {
				data_base64: "".into(),
				staged_path: Some(bad_path.to_string()),
				..image.clone()
			};
			assert!(bad.validate().is_err(), "path {bad_path:?} must reject");
		}
		let staged_big = Attachment {
			data_base64: "A".repeat(3 * 1024 * 1024 / 3 * 4).into(),
			staged_path: Some("att-big.png".to_string()),
			..image.clone()
		};
		assert!(staged_big.validate().is_ok(), "3 MiB decoded fits the staged cap");
		let inline_big = Attachment { staged_path: None, ..staged_big.clone() };
		assert!(inline_big.validate().is_err(), "same bytes exceed the inline cap");
	}

	#[test]
	fn user_message_without_attachments_serializes_legacy_shape() {
		let data = UserMessageData {
			text:        "hi".to_string(),
			prompt_id:   None,
			attachments: Vec::new(),
		};
		let encoded = serde_json::to_string(&data).expect("encode");
		assert_eq!(encoded, r#"{"text":"hi"}"#);
		let decoded: UserMessageData =
			serde_json::from_str(r#"{"text":"hi","prompt_id":"p1"}"#).expect("legacy journal");
		assert!(decoded.attachments.is_empty());
	}

	fn snapshot_with_timeline(timeline: Vec<TimelineItem>) -> SessionSnapshot {
		SessionSnapshot {
			header: SessionHeader::new("s-1", "workspace"),
			interrupted_calls: Vec::new(),
			interrupted_turns: Vec::new(),
			context: None,
			turns: Vec::new(),
			stats: None,
			timeline,
			last_model: None,
			last_seq: None,
			last_event_ts: None,
			corrupt: false,
		}
	}

	fn message_item(text: &str, attachments: Vec<Attachment>) -> TimelineItem {
		TimelineItem::Message {
			seq: 1,
			ts: 0,
			turn_id: "t-1".to_string(),
			step_index: 0,
			role: "user".to_string(),
			text: text.to_string(),
			thinking: String::new(),
			tool_calls: Vec::new(),
			usage: None,
			model: None,
			attachments,
		}
	}

	fn sequenced_message(seq: u64, text: &str) -> TimelineItem {
		TimelineItem::Message {
			seq,
			ts: seq,
			turn_id: format!("t-{seq}"),
			step_index: 0,
			role: "assistant".to_string(),
			text: text.to_string(),
			thinking: String::new(),
			tool_calls: Vec::new(),
			usage: None,
			model: None,
			attachments: Vec::new(),
		}
	}

	fn sequenced_turn(index: u64) -> TurnSummary {
		TurnSummary {
			turn_id: format!("t-{index}"),
			started_at: index,
			status: "completed".to_string(),
			seq_start: index,
			..Default::default()
		}
	}

	#[test]
	fn small_snapshot_is_byte_identical_after_elision() {
		let attachment = Attachment {
			kind:        "image".to_string(),
			mime:        "image/png".to_string(),
			name:        Some("tiny.png".to_string()),
			data_base64: "aGVsbG8=".into(),
			staged_path: None,
		};
		let mut snapshot = snapshot_with_timeline(vec![message_item("hello", vec![attachment])]);
		let before = serde_json::to_string(&snapshot).expect("encode");
		snapshot.elide_to_parcel_budget();
		assert_eq!(serde_json::to_string(&snapshot).expect("encode"), before);
	}

	#[test]
	fn snapshot_elision_caps_oversized_attachment_and_tool_content() {
		let big_attachment = Attachment {
			kind:        "image".to_string(),
			mime:        "image/png".to_string(),
			name:        Some("big.png".to_string()),
			data_base64: "A".repeat(2 * 1024 * 1024).into(),
			staged_path: None,
		};
		let tool_content = "x".repeat(600 * 1024);
		let mut snapshot = snapshot_with_timeline(vec![
			message_item("with attachment", vec![big_attachment]),
			TimelineItem::Tool {
				seq:                 2,
				ts:                  0,
				turn_id:             "t-1".to_string(),
				step_index:          0,
				call_id:             "c-1".to_string(),
				name:                "read".to_string(),
				arguments:           serde_json::json!({"path": "note.txt"}),
				content:             Some(tool_content),
				error:               None,
				ok:                  true,
				truncated:           false,
				details:             Some(serde_json::json!({"blob": "y".repeat(300 * 1024)})),
				edit_context_before: None,
				edit_context_after:  None,
				finished:            true,
				finished_at:         None,
				duration_ms:         None,
			},
		]);
		snapshot.elide_to_parcel_budget();
		let cost = snapshot_parcel_cost(&snapshot).expect("cost");
		assert!(cost <= SNAPSHOT_PARCEL_BUDGET_BYTES, "cost {cost} over budget");
		let TimelineItem::Message { attachments, .. } = &snapshot.timeline[0] else {
			panic!("first item is the attachment message");
		};
		assert_eq!(attachments[0].data_base64.as_ref(), ELIDED_ATTACHMENT_DATA);
		assert_eq!(attachments[0].name.as_deref(), Some("big.png"));
		assert!(
			decode_base64(ELIDED_ATTACHMENT_DATA).is_err(),
			"sentinel must never decode as a valid payload"
		);
		let TimelineItem::Tool { content, details, .. } = &snapshot.timeline[1] else {
			panic!("second item is the tool row");
		};
		let content = content.as_ref().expect("tool content kept");
		assert!(content.len() < 600 * 1024, "tool content truncated");
		assert!(content.contains("truncated for snapshot budget"), "marker kept");
		let details_text = details.as_ref().expect("details kept").to_string();
		assert!(details_text.len() < 300 * 1024, "details string leaf truncated");
		assert!(details_text.contains("truncated for snapshot budget"), "details marker kept");
	}

	#[test]
	fn snapshot_elision_drops_only_the_largest_attachments_first() {
		let largest = Attachment {
			kind:        "image".to_string(),
			mime:        "image/png".to_string(),
			name:        None,
			data_base64: "A".repeat(400 * 1024).into(),
			staged_path: None,
		};
		let small = Attachment {
			kind:        "file".to_string(),
			mime:        "text/plain".to_string(),
			name:        Some("small.txt".to_string()),
			data_base64: "aGVsbG8=".into(),
			staged_path: None,
		};
		let mut snapshot = snapshot_with_timeline(vec![message_item("hi", vec![largest, small])]);
		snapshot.elide_to_parcel_budget();
		assert!(snapshot_parcel_cost(&snapshot).expect("cost") <= SNAPSHOT_PARCEL_BUDGET_BYTES);
		let TimelineItem::Message { attachments, .. } = &snapshot.timeline[0] else {
			panic!("message item");
		};
		assert_eq!(attachments[0].data_base64.as_ref(), ELIDED_ATTACHMENT_DATA);
		assert_eq!(attachments[1].data_base64.as_ref(), "aGVsbG8=", "small payload untouched");
	}

	fn message_seq(item: &TimelineItem) -> u64 {
		match item {
			TimelineItem::Message { seq, .. } => *seq,
			TimelineItem::Tool { seq, .. } => *seq,
			TimelineItem::Notice { seq, .. } => *seq,
			TimelineItem::Compaction { seq, .. } => *seq,
		}
	}

	#[test]
	fn snapshot_elision_drops_oldest_rows_for_long_sessions() {
		let mut snapshot =
			snapshot_with_timeline((0..3000).map(|seq| sequenced_message(seq, "hi")).collect());
		snapshot.interrupted_calls = vec!["call-x".to_string()];
		snapshot.last_seq = Some(2999);
		snapshot.last_event_ts = Some(2999);
		snapshot.stats = Some(SessionStats { turns: 3000, ..Default::default() });
		assert!(
			snapshot_parcel_cost(&snapshot).expect("cost") > SNAPSHOT_PARCEL_BUDGET_BYTES,
			"synthetic long session must start over budget"
		);
		snapshot.elide_to_parcel_budget();
		let cost = snapshot_parcel_cost(&snapshot).expect("cost");
		assert!(cost <= SNAPSHOT_PARCEL_BUDGET_BYTES, "cost {cost} over budget");
		assert!(
			snapshot.timeline.len() > 1,
			"bulk drop keeps a newest suffix, got {}",
			snapshot.timeline.len()
		);
		assert!(snapshot.timeline.len() < 3000, "oldest rows dropped");
		assert!(message_seq(&snapshot.timeline[0]) > 0, "oldest row gone");
		assert_eq!(
			message_seq(snapshot.timeline.last().expect("rows kept")),
			2999,
			"newest row retained"
		);
		let TimelineItem::Message { text, .. } = snapshot.timeline.last().expect("rows kept") else {
			panic!("message item");
		};
		assert_eq!(text, "hi", "short strings untouched by structural elision");
		assert_eq!(snapshot.last_seq, Some(2999), "watermark scalar untouched");
		assert_eq!(snapshot.last_event_ts, Some(2999), "watermark ts untouched");
		assert_eq!(snapshot.stats.as_ref().expect("stats").turns, 3000, "count scalar untouched");
		assert_eq!(snapshot.interrupted_calls, vec!["call-x".to_string()], "interrupted list kept");
	}

	#[test]
	fn snapshot_elision_drops_oldest_turns_when_rows_alone_fit() {
		let mut snapshot = snapshot_with_timeline(vec![sequenced_message(2999, "hi")]);
		snapshot.turns = (0..3000).map(sequenced_turn).collect();
		snapshot.last_seq = Some(2999);
		snapshot.stats = Some(SessionStats { turns: 3000, ..Default::default() });
		assert!(
			snapshot_parcel_cost(&snapshot).expect("cost") > SNAPSHOT_PARCEL_BUDGET_BYTES,
			"turn summaries alone must start over budget"
		);
		snapshot.elide_to_parcel_budget();
		let cost = snapshot_parcel_cost(&snapshot).expect("cost");
		assert!(cost <= SNAPSHOT_PARCEL_BUDGET_BYTES, "cost {cost} over budget");
		assert_eq!(snapshot.timeline.len(), 1, "single timeline row kept");
		assert!(
			snapshot.turns.len() > 1 && snapshot.turns.len() < 3000,
			"turns bulk-dropped to a suffix"
		);
		assert!(snapshot.turns[0].seq_start > 0, "oldest turn gone");
		assert_eq!(
			snapshot.turns.last().expect("turns kept").turn_id,
			"t-2999",
			"newest turn retained"
		);
		assert_eq!(snapshot.stats.as_ref().expect("stats").turns, 3000, "count scalar untouched");
		assert_eq!(snapshot.last_seq, Some(2999), "watermark scalar untouched");
	}

	#[test]
	fn snapshot_elision_bounds_combined_rows_and_turns() {
		let mut snapshot =
			snapshot_with_timeline((0..3000).map(|seq| sequenced_message(seq, "hi")).collect());
		snapshot.turns = (0..3000).map(sequenced_turn).collect();
		snapshot.last_seq = Some(2999);
		snapshot.stats = Some(SessionStats { turns: 3000, ..Default::default() });
		assert!(
			snapshot_parcel_cost(&snapshot).expect("cost") > SNAPSHOT_PARCEL_BUDGET_BYTES,
			"combined rows+turns must start over budget"
		);
		snapshot.elide_to_parcel_budget();
		let cost = snapshot_parcel_cost(&snapshot).expect("cost");
		assert!(cost <= SNAPSHOT_PARCEL_BUDGET_BYTES, "cost {cost} over budget");
		assert!(!snapshot.timeline.is_empty(), "newest row retained at the floor");
		assert_eq!(message_seq(snapshot.timeline.last().expect("rows kept")), 2999);
		assert_eq!(
			snapshot.turns.last().expect("turns kept").turn_id,
			"t-2999",
			"newest turn retained"
		);
		assert_eq!(snapshot.stats.as_ref().expect("stats").turns, 3000, "count scalar untouched");
		assert_eq!(snapshot.last_seq, Some(2999), "watermark scalar untouched");
	}

	#[test]
	fn snapshot_elision_bounds_single_oversized_tool_arguments_row() {
		let row = TimelineItem::Tool {
			seq:                 7,
			ts:                  70,
			turn_id:             "t-7".to_string(),
			step_index:          0,
			call_id:             "c-7".to_string(),
			name:                "write".to_string(),
			arguments:           serde_json::json!({"path": "f.txt", "content": "x".repeat(600_000)}),
			content:             None,
			error:               None,
			ok:                  false,
			truncated:           false,
			details:             None,
			edit_context_before: None,
			edit_context_after:  None,
			finished:            false,
			finished_at:         None,
			duration_ms:         None,
		};
		let mut snapshot = snapshot_with_timeline(vec![row]);
		assert!(
			snapshot_parcel_cost(&snapshot).expect("cost") > SNAPSHOT_PARCEL_BUDGET_BYTES,
			"oversized arguments must start over budget"
		);
		snapshot.elide_to_parcel_budget();
		let cost = snapshot_parcel_cost(&snapshot).expect("cost");
		assert!(cost <= SNAPSHOT_PARCEL_BUDGET_BYTES, "cost {cost} over budget");
		assert_eq!(snapshot.timeline.len(), 1, "single newest row retained");
		match &snapshot.timeline[0] {
			TimelineItem::Tool { arguments, .. } => {
				assert!(
					arguments
						.to_string()
						.contains("truncated for snapshot budget"),
					"arguments elided in place"
				);
			},
			_ => panic!("expected tool row"),
		}
	}

	#[test]
	fn moderate_snapshot_is_byte_identical_after_elision() {
		let mut snapshot = snapshot_with_timeline(
			(0..100)
				.map(|seq| sequenced_message(seq, "hello"))
				.collect(),
		);
		snapshot.turns = (0..100).map(sequenced_turn).collect();
		snapshot.last_seq = Some(99);
		snapshot.stats = Some(SessionStats { turns: 100, ..Default::default() });
		assert!(
			snapshot_parcel_cost(&snapshot).expect("cost") <= SNAPSHOT_PARCEL_BUDGET_BYTES,
			"moderate snapshot must start under budget"
		);
		let before = serde_json::to_string(&snapshot).expect("encode");
		snapshot.elide_to_parcel_budget();
		assert_eq!(serde_json::to_string(&snapshot).expect("encode"), before);
	}

	#[test]
	fn snapshot_parcel_cost_counts_serialized_escapes_once() {
		let snapshot = snapshot_with_timeline(vec![message_item(
			"quote \" backslash \\ newline\n tab\t emoji \u{1F600}",
			vec![],
		)]);
		let serialized = serde_json::to_string(&snapshot).expect("encode");
		let expected = serialized.encode_utf16().count() * 2 + 4;
		assert_eq!(snapshot_parcel_cost(&snapshot), Some(expected));
		// The raw-string helper still measures exactly one escape pass
		// (what elision deltas subtract), matching serde's escapes.
		assert_eq!(json_string_utf16_units("\""), 2);
		assert_eq!(json_string_utf16_units("\u{1}"), 6);
		assert_eq!(json_string_utf16_units("\u{8}"), 2);
		assert_eq!(json_string_utf16_units("\u{c}"), 2);
	}

	#[test]
	fn utf16_helper_matches_serde_escape_units() {
		// BS/FF are two-char escapes (2 units), other controls \u00XX
		// (6); the helper must equal the plain UTF-16 length of
		// serde's serialized string body for any raw text. This is
		// the parity the Android bridge relies on after dropping its
		// conservative BS/FF=6 copy: identical counts on real wire
		// text, exact (never understated) counts on raw text.
		for raw in ["", "plain", "\"\\/\n\r\t\u{8}\u{c}\u{1}\u{1f}", "emoji \u{1F600} \u{301}"] {
			let serialized = serde_json::to_string(raw).expect("encode");
			let body_units = serialized.encode_utf16().count() - 2;
			assert_eq!(json_string_utf16_units(raw), body_units, "raw={raw:?}");
		}
		assert_eq!(json_string_utf16_units("\u{8}\u{c}"), 4);
		assert_eq!(json_string_utf16_units("\u{1F600}"), 2);
	}

	#[test]
	fn snapshot_elision_bounds_control_char_mix() {
		// Regression: BS/FF serialize as two-char escapes, not \u00XX.
		// Under-counting them while halving strings used to zero the
		// tracked cost and skip structural elision, leaving an
		// over-budget snapshot.
		let unit = "\u{8}\"\u{8}\"x";
		let text = unit.repeat(60_000);
		let mut snapshot = snapshot_with_timeline(vec![message_item(&text, vec![])]);
		let before = snapshot_parcel_cost(&snapshot).expect("cost");
		assert!(
			before > SNAPSHOT_PARCEL_BUDGET_BYTES,
			"mixed control/quote snapshot must start over budget, got {before}"
		);
		snapshot.elide_to_parcel_budget();
		let cost = snapshot_parcel_cost(&snapshot).expect("cost");
		assert!(cost <= SNAPSHOT_PARCEL_BUDGET_BYTES, "cost {cost} over budget");
	}

	#[test]
	fn timing_fields_round_trip_and_absent_when_none() {
		// Durable journal payload carries the measured duration.
		let data = ToolResultData {
			call_id:             "c1".to_string(),
			name:                Some("read".to_string()),
			ok:                  true,
			content:             Some("body".to_string()),
			error:               None,
			truncated:           false,
			edit_context_before: None,
			edit_context_after:  None,
			details:             None,
			external_content:    false,
			duration_ms:         Some(123),
			step_index:          4,
		};
		let value: serde_json::Value =
			serde_json::from_str(&serde_json::to_string(&data).expect("encode")).expect("parse");
		assert_eq!(value["duration_ms"], 123);
		assert_eq!(value["step_index"], 4);
		let back: ToolResultData = serde_json::from_value(value).expect("decode");
		assert_eq!(back.duration_ms, Some(123));
		assert_eq!(back.step_index, 4);

		// Snapshot timeline row carries duration + finished_at together.
		let row = TimelineItem::Tool {
			seq:                 2,
			ts:                  1000,
			turn_id:             "t-1".to_string(),
			step_index:          3,
			call_id:             "c1".to_string(),
			name:                "read".to_string(),
			arguments:           serde_json::json!({"path": "a.txt"}),
			content:             Some("body".to_string()),
			error:               None,
			ok:                  true,
			truncated:           false,
			details:             None,
			edit_context_before: None,
			edit_context_after:  None,
			finished:            true,
			finished_at:         Some(1123),
			duration_ms:         Some(123),
		};
		let encoded = serde_json::to_string(&row).expect("encode row");
		let value: serde_json::Value = serde_json::from_str(&encoded).expect("parse row");
		assert_eq!(value["kind"], "tool");
		assert_eq!(value["duration_ms"], 123);
		assert_eq!(value["finished_at"], 1123);
		assert_eq!(value["step_index"], 3);
		let back: TimelineItem = serde_json::from_value(value).expect("decode row");
		assert!(matches!(&back, TimelineItem::Tool {
			finished_at: Some(1123),
			duration_ms: Some(123),
			step_index: 3,
			..
		}));

		// Live prompt/start events carry `ts` under the `type` tag.
		let events = [
			AgentEvent::ToolStarted {
				session_id:   "s".to_string(),
				call_id:      "c1".to_string(),
				name:         "read".to_string(),
				arguments:    serde_json::Value::Null,
				args_summary: String::new(),
				ts:           Some(42),
				step_index:   3,
			},
			AgentEvent::ApprovalRequested {
				request_id:      "r1".to_string(),
				session_id:      "s".to_string(),
				call_id:         "c1".to_string(),
				tool:            "read".to_string(),
				summary:         "ok?".to_string(),
				arguments:       serde_json::Value::Null,
				always_patterns: Vec::new(),
				origin:          None,
				tier:            ApprovalTier::Routine,
				ts:              Some(42),
			},
			AgentEvent::AskRequested {
				request_id: "r2".to_string(),
				session_id: "s".to_string(),
				call_id:    "c1".to_string(),
				questions:  Vec::new(),
				ts:         Some(42),
			},
		];
		for event in &events {
			let encoded = serde_json::to_string(event).expect("encode event");
			let value: serde_json::Value = serde_json::from_str(&encoded).expect("parse event");
			assert_eq!(value["ts"], 42, "encoded: {encoded}");
			let back: AgentEvent = serde_json::from_value(value).expect("decode event");
			let ts = match &back {
				AgentEvent::ToolStarted { ts, .. }
				| AgentEvent::ApprovalRequested { ts, .. }
				| AgentEvent::AskRequested { ts, .. } => *ts,
				other => panic!("unexpected event {other:?}"),
			};
			assert_eq!(ts, Some(42));
		}

		// `None` renders as absent on the wire (no fabricated keys).
		let bare = AgentEvent::ToolStarted {
			session_id:   "s".to_string(),
			call_id:      "c1".to_string(),
			name:         "read".to_string(),
			arguments:    serde_json::Value::Null,
			args_summary: String::new(),
			ts:           None,
			step_index:   0,
		};
		let value: serde_json::Value =
			serde_json::from_str(&serde_json::to_string(&bare).expect("encode")).expect("parse");
		assert!(value.get("ts").is_none(), "bare event: {value}");
		assert!(value.get("step_index").is_none(), "zero step_index omitted: {value}");
	}
}
