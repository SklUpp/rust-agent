use std::{
	collections::{BTreeMap, VecDeque},
	pin::Pin,
};

use async_trait::async_trait;
use futures::{Stream, StreamExt};
use serde::{Deserialize, Serialize};

use crate::state::{Message, Role, StopReason, TokenUsage, ToolCall, UsagePresence};

/// Maximum characters of an error response body kept for diagnostics.
pub(crate) const ERROR_BODY_CHARS: usize = 2048;

/// Hard ceiling on one unterminated SSE line; a longer line is a protocol
/// error instead of unbounded buffering.
const MAX_SSE_LINE_BYTES: usize = 1024 * 1024;

/// Bounded, redacted response-body handling shared by the HTTP adapters.
pub(crate) mod body;

/// Replay-safe stream retries: buffer until the first meaningful chunk, then
/// allow empty-completion retries only while nothing visible escaped.
pub mod empty_retry;

/// Semantic provider-error classification (flags, rate-limit reasons, OAuth
/// retryability) ported from `packages/ai/src/error/`.
pub mod error_flags;

/// Shared HTTP retry policy: status classification, `Retry-After` parsing and
/// backoff schedules.
pub(crate) mod retry;

/// OpenAI-compatible chat-completions transport.
pub mod http;

/// Transient-failure retry for non-mutating oneshot `complete()` calls.
pub mod oneshot_retry;

/// Thinking-loop guard over streamed reasoning deltas (OpenAI-compatible path).
pub mod thinking_loop;

/// Per-model-request timeout with bounded retry after timeout.
pub mod timeout;

/// OpenAI-wire message hygiene: malformed-call removal and tool-call id
/// clamping/deduplication.
pub(crate) mod transform;

/// Per-request credential callback (C6 exact OAuth). Called before every HTTP
/// request with `force_refresh=false`; called again with `true` only after a
/// 401/403 whose parsed body is exactly `invalid_key`, and the same request body
/// is reissued once. `None` keeps the static provider key untouched.
pub type CredentialCallback =
	std::sync::Arc<dyn Fn(bool) -> Result<String, String> + Send + Sync>;

/// Optional caller-supplied scrubber for provider diagnostics. Runs after the
/// built-in credential redaction, so it can remove host-specific secrets a
/// gateway might echo back.
pub type DiagnosticRedactor = std::sync::Arc<dyn Fn(&str) -> String + Send + Sync>;

/// Exact `invalid_key` classification for an auth-retry decision. Parses the
/// body; status codes and free-form text alone never trigger a refresh.
#[must_use]
pub fn is_invalid_key_body(body: &str) -> bool {
	let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
		return false;
	};
	let error = value.get("error").unwrap_or(&value);
	["code", "type", "status"].iter().any(|key| {
		error
			.get(*key)
			.and_then(serde_json::Value::as_str)
			.is_some_and(|value| value == "invalid_key")
	})
}

/// Error returned by a model provider or stream processing.
#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
	#[error("Network error: {0}")]
	Network(String),
	#[error("HTTP status {0}: {1}")]
	HttpStatus(u16, String),
	#[error("Credential refresh failed: {0}")]
	AuthRefresh(String),
	#[error("Serialization error: {0}")]
	Serialization(#[from] serde_json::Error),
	#[error("Stream protocol error: {0}")]
	Protocol(String),
	#[error("Invalid base URL: {0}")]
	InvalidBaseUrl(String),
	#[error("Unsupported image: {0}")]
	UnsupportedImage(String),
	#[error("Invalid tool choice: {0}")]
	InvalidToolChoice(String),
	/// Per-model-request timeout (possibly after bounded retries).
	#[error("Model request timed out: {0}")]
	Timeout(String),
}

impl ProviderError {
	/// True when the provider rejected the request for context-window overflow.
	///
	/// Used by the agent loop to trigger one overflow compaction + single retry.
	/// Classification reuses the OpenAI-compatible overflow text patterns in
	/// [`error_flags`].
	#[must_use]
	pub fn is_context_overflow(&self) -> bool {
		// Explicit context-window / prompt-length evidence only. Generic
		// "exceeds the limit of N" and bare 400/(no body) are intentionally
		// excluded so rate/token-per-minute/media budgets never trigger
		// destructive overflow compaction.
		fn overflow_text(text: &str) -> bool {
			error_flags::has_token_context_overflow_evidence(text)
		}
		match self {
			Self::HttpStatus(status, body) => {
				overflow_text(body) || (*status == 413 && body.trim().is_empty())
			},
			Self::Network(msg)
			| Self::AuthRefresh(msg)
			| Self::Protocol(msg)
			| Self::InvalidBaseUrl(msg)
			| Self::UnsupportedImage(msg)
			| Self::InvalidToolChoice(msg)
			| Self::Timeout(msg) => overflow_text(msg),
			Self::Serialization(err) => overflow_text(&err.to_string()),
		}
	}
}

/// Request-scoped tool selection.
///
/// Mirrors the upstream one-shot `toolChoice` contract: the value belongs to a
/// single [`ModelProvider::complete`]/[`ModelProvider::stream`] call and is
/// never stored on the provider, so it cannot stick between requests or leak to
/// sibling agents.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ToolChoice {
	/// Let the model decide (the default; the wire field is omitted entirely).
	#[default]
	Auto,
	/// Forbid tool calls for this request (`tool_choice: "none"`). Distinct from
	/// [`Self::Auto`], which leaves the field out.
	None,
	/// Force exactly this tool. Only adapters that support forced selection may
	/// accept it; the name must be non-empty and offered in the same request.
	Tool { name: String },
	/// Require any tool call. Unlike [`Self::Tool`] the model picks which one;
	/// adapters that cannot express it fall back to their own policy.
	Required,
}

/// Kind of a streamed content block, in first-occurrence order (TS
/// `AssistantMessage.content`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamBlockKind {
	Thinking,
	Text,
	/// Provider-encrypted reasoning; carried opaque, never printed as answer.
	Redacted,
}

/// First-occurrence block cursor (TS `appendText`/`appendThinking`): a new block
/// opens whenever the delta kind flips, so delta `contentIndex` values and the
/// finalized message parts agree for any reasoning/answer order.
#[derive(Debug, Default)]
pub struct StreamBlockCursor {
	blocks:  usize,
	current: Option<StreamBlockKind>,
}

impl StreamBlockCursor {
	pub fn reset(&mut self) {
		*self = Self::default();
	}

	/// Index of the block this delta belongs to, opening a new one on a flip.
	pub fn open(&mut self, kind: StreamBlockKind) -> usize {
		if self.current == Some(kind) {
			return self.blocks.saturating_sub(1);
		}
		self.current = Some(kind);
		let index = self.blocks;
		self.blocks += 1;
		index
	}
}

/// Delta chunk emitted by streaming completions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamChunk {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub content: Option<String>,
	/// Public provider-supplied reasoning delta for this chunk.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub reasoning: Option<String>,
	/// Safety-refusal fragment. Streamed refusals arrive as deltas like text;
	/// the assembler concatenates them and decides at `finish` whether the turn
	/// is a refusal-only error.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub refusal: Option<String>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub tool_call_deltas: Vec<ToolCallDelta>,
	/// Usage snapshot the provider reported with this chunk, when the dialect
	/// sends one. Each snapshot describes the whole request, so consumers keep
	/// the last one instead of adding them up.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub usage: Option<TokenUsage>,
	pub is_done: bool,
	/// Position of this delta's block in the assistant content array, spanning
	/// text, thinking, redacted and tool-call blocks. `None` keeps the legacy
	/// first-occurrence flip order used by OpenAI-compatible dialects.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub content_index: Option<usize>,
	/// Signature for the thinking block at `content_index` (Anthropic
	/// `signature_delta`). Rejected when it cannot be attached to that block.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub signature: Option<String>,
	/// Opaque encrypted reasoning appended to the block at `content_index`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub redacted: Option<String>,
	/// Provider terminal reason, normally on the done chunk.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub stop_reason: Option<crate::state::StopReason>,
	/// Provider error/refusal text paired with `stop_reason == error`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub error_message: Option<String>,
	/// Features the provider silently dropped after a server rejection and
	/// retried without (TS `disabledFeatures`), e.g. `["priority"]`. Terminal
	/// chunk only; absent means the provider reported nothing.
	#[serde(default, rename = "disabledFeatures", skip_serializing_if = "Option::is_none")]
	pub disabled_features: Option<Vec<String>>,
}

/// Incremental delta for a tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallDelta {
	/// Tool-call slot this delta belongs to (stable across argument chunks).
	pub index: usize,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub id: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub name: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub arguments_delta: Option<String>,
	/// Content-array position of this call's `ToolCall` block. Required when a
	/// dialect interleaves calls with text; otherwise the call opens the next
	/// free block.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub content_index: Option<usize>,
}

/// Pinned async stream of chunks.
pub type ChunkStream = Pin<Box<dyn Stream<Item = Result<StreamChunk, ProviderError>> + Send>>;

/// Model provider interface supporting both a whole-turn completion and an SSE stream.
///
/// Implementations own their transport. The agent loop only needs messages and
/// tool schemas, so anything from a raw HTTP client to a host-side callback can
/// satisfy this trait.
#[async_trait]
pub trait ModelProvider: Send + Sync {
	/// Complete a dialog turn with a single (non-streaming) request.
	///
	/// `tool_choice` is request-scoped; adapters that cannot honour a forced
	/// selection must reject it rather than silently ignoring it.
	async fn complete(
		&self,
		messages: &[Message],
		tools: &[serde_json::Value],
		tool_choice: &ToolChoice,
	) -> Result<Message, ProviderError>;

	/// Stream a dialog turn as OpenAI-style server-sent events.
	async fn stream(
		&self,
		messages: &[Message],
		tools: &[serde_json::Value],
		tool_choice: &ToolChoice,
	) -> Result<ChunkStream, ProviderError>;

	/// Dialect name stamped on produced messages (TS `AssistantMessage.api`),
	/// e.g. `openai-completions`, `anthropic-messages`, `ollama`.
	fn api(&self) -> Option<&str> {
		None
	}

	/// Configured gateway/provider identity stamped on produced messages.
	fn provider(&self) -> Option<&str> {
		None
	}

	/// Model id stamped on produced messages.
	fn model(&self) -> Option<&str> {
		None
	}

	/// Whether this provider supports multimodal image inputs.
	fn supports_images(&self) -> bool {
		false
	}

	/// Validate that message contents are supported by this provider.
	fn check_support(&self, messages: &[Message]) -> Result<(), ProviderError> {
		if !self.supports_images() && messages.iter().any(Message::has_image) {
			return Err(ProviderError::UnsupportedImage(
				"provider does not support image content".to_string(),
			));
		}
		for m in messages {
			for img in m.image_parts() {
				if let Err(err) = img.validate() {
					return Err(ProviderError::UnsupportedImage(format!(
						"invalid image payload: {err}"
					)));
				}
			}
		}
		Ok(())
	}
}

/// Accumulates streaming deltas into the final assistant message.
///
/// Text deltas are concatenated in arrival order; tool-call deltas are joined by
/// their `index`, so a call whose name arrives in one chunk and whose arguments
/// arrive in later chunks still becomes one [`ToolCall`].
///
/// Usage snapshots are replaced, never summed: each one describes the whole
/// request, and the terminal usage-only trailer repeats the counters.
#[derive(Debug, Default)]
pub struct StreamAssembler {
	/// Terminal `disabledFeatures` carried by the done chunk.
	disabled_features: Option<Vec<String>>,
	/// Assistant content blocks keyed by their stream `contentIndex` (TS
	/// `output.content`). One map holds text, thinking, redacted and tool-call
	/// blocks, so a call that precedes later text keeps its boundary instead of
	/// being regrouped by a separate accumulator.
	blocks:        BTreeMap<usize, AssembledBlock>,
	/// Tool-call slot index (OpenAI `tool_calls[].index`) to the content block
	/// it owns, so continuation deltas that omit the content index route back.
	tool_blocks:   BTreeMap<usize, usize>,
	usage:         Option<TokenUsage>,
	stop_reason:   Option<crate::state::StopReason>,
	error_message: Option<String>,
	/// Concatenated safety-refusal deltas, in arrival order.
	refusal_buf:   String,
}

#[derive(Debug)]
enum AssembledBlock {
	Text(String),
	Thinking { text: String, signature: Option<String> },
	Redacted(String),
	ToolCall(PendingCall),
}

impl AssembledBlock {
	fn matches(&self, kind: StreamBlockKind) -> bool {
		matches!(
			(self, kind),
			(Self::Text(_), StreamBlockKind::Text)
				| (Self::Thinking { .. }, StreamBlockKind::Thinking)
				| (Self::Redacted(_), StreamBlockKind::Redacted)
		)
	}
}

#[derive(Debug, Default)]
struct PendingCall {
	tool_index: usize,
	id:        Option<String>,
	name:      Option<String>,
	arguments: String,
}

impl PendingCall {
	/// Resolve the call, rejecting a completed call with no usable tool name.
	fn resolve(self) -> Result<ToolCall, ProviderError> {
		let Some(name) = self.name.filter(|n| !n.trim().is_empty()) else {
			return Err(ProviderError::Protocol(format!(
				"streamed tool call at index {} is missing or has empty tool name",
				self.tool_index
			)));
		};
		let arguments = if self.arguments.trim().is_empty() {
			serde_json::Value::Object(serde_json::Map::new())
		} else {
			serde_json::from_str(&self.arguments)
				.unwrap_or(serde_json::Value::String(self.arguments))
		};
		Ok(ToolCall {
			id: self.id.unwrap_or_else(|| format!("call_{}", self.tool_index)),
			name,
			arguments,
		})
	}
}

impl StreamAssembler {
	pub fn new() -> Self {
		Self::default()
	}

	/// Fold one streamed chunk into the accumulated turn.
	///
	/// Explicit `content_index` values are authoritative; when absent, a delta
	/// joins the last block of the same kind or opens the next free block (the
	/// legacy OpenAI-compatible flip order).
	pub fn push(&mut self, chunk: &StreamChunk) -> Result<(), ProviderError> {
		// TS `openai-completions.ts:1160-1192`: reasoning in one chunk precedes
		// its content, which is what decides first-occurrence block order.
		if let Some(delta) = chunk.reasoning.as_deref() {
			if delta.is_empty() {
				// Anthropic `thinking.display: "omitted"` still opens the block
				// but streams no text. Keep the explicit index so the signature
				// arriving at `content_block_stop` has a thinking block to
				// attach to; unindexed legacy deltas stay ignored when empty.
				if let Some(index) = chunk.content_index {
					self.ensure_thinking(index)?;
				}
			} else {
				self.append(chunk.content_index, StreamBlockKind::Thinking, delta)?;
			}
		}
		if let Some(delta) = chunk.content.as_deref().filter(|delta| !delta.is_empty()) {
			self.append(chunk.content_index, StreamBlockKind::Text, delta)?;
		}
		if let Some(data) = chunk.redacted.as_deref().filter(|data| !data.is_empty()) {
			self.append(chunk.content_index, StreamBlockKind::Redacted, data)?;
		}
		if let Some(signature) = &chunk.signature {
			let index = chunk.content_index.ok_or_else(|| {
				ProviderError::Protocol(
					"thinking signature arrived without a content index".to_string(),
				)
			})?;
			self.set_signature(index, signature)?;
		}
		if let Some(refusal) = &chunk.refusal {
			self.refusal_buf.push_str(refusal);
		}
		if let Some(usage) = chunk.usage {
			self.usage = Some(usage);
		}
		// A provider error already surfaced (content filter, stream error) wins
		// over a later benign `finish_reason: "stop"` chunk.
		if let Some(reason) = chunk.stop_reason
			&& !(self.error_message.is_some() && reason != StopReason::Error)
		{
			self.stop_reason = Some(reason);
		}
		if let Some(message) = &chunk.error_message {
			self.error_message = Some(message.clone());
		}
		if let Some(features) = &chunk.disabled_features {
			self.disabled_features = Some(features.clone());
		}
		for delta in &chunk.tool_call_deltas {
			self.push_tool_delta(delta)?;
		}
		Ok(())
	}

	/// Open an empty thinking block at an explicit index, or verify that the
	/// index already belongs to one. An omitted-display thinking block streams
	/// no text, so the opener is the only signal that the index is thinking.
	fn ensure_thinking(&mut self, index: usize) -> Result<(), ProviderError> {
		match self.blocks.get(&index) {
			Some(AssembledBlock::Thinking { .. }) => Ok(()),
			Some(_) => Err(ProviderError::Protocol(format!(
				"content index {index} carries conflicting block kinds"
			))),
			None => {
				self.blocks.insert(
					index,
					AssembledBlock::Thinking { text: String::new(), signature: None },
				);
				Ok(())
			},
		}
	}

	/// Attach a signature to the thinking block at `index`. A block that
	/// streamed no text (omitted display, or an opener the adapter skipped) is
	/// opened here; a signature may never take over a text/tool/redacted block.
	fn set_signature(&mut self, index: usize, signature: &str) -> Result<(), ProviderError> {
		match self.blocks.get_mut(&index) {
			Some(AssembledBlock::Thinking { signature: slot, .. }) => match slot {
				Some(existing) if existing != signature => Err(ProviderError::Protocol(format!(
					"thinking block {index} received a second, different signature"
				))),
				Some(_) => Ok(()),
				None => {
					*slot = Some(signature.to_string());
					Ok(())
				},
			},
			Some(_) => Err(ProviderError::Protocol(format!(
				"thinking signature refers to non-thinking block {index}"
			))),
			None => {
				self.blocks.insert(
					index,
					AssembledBlock::Thinking {
						text:      String::new(),
						signature: Some(signature.to_string()),
					},
				);
				Ok(())
			},
		}
	}

	/// Append a text/thinking/redacted delta, opening a block when needed.
	fn append(
		&mut self,
		index: Option<usize>,
		kind: StreamBlockKind,
		delta: &str,
	) -> Result<(), ProviderError> {
		let index = match index {
			Some(index) => index,
			None => {
				// Legacy OpenAI-compatible deltas carry no content index. Tool
				// calls live in the same map now, so a text delta arriving after
				// a call must still join the previous text block instead of
				// splitting the answer; only trailing tool blocks are skipped.
				let mut index = self.next_index();
				for (&candidate, block) in self.blocks.iter().rev() {
					if block.matches(kind) {
						index = candidate;
						break;
					}
					if !matches!(block, AssembledBlock::ToolCall(_)) {
						break;
					}
				}
				index
			},
		};
		match self.blocks.get_mut(&index) {
			Some(block) if block.matches(kind) => match block {
				AssembledBlock::Text(text)
				| AssembledBlock::Redacted(text) => text.push_str(delta),
				AssembledBlock::Thinking { text, .. } => text.push_str(delta),
				AssembledBlock::ToolCall(_) => unreachable!("matches() excluded tool calls"),
			},
			Some(_) => {
				return Err(ProviderError::Protocol(format!(
					"content index {index} carries conflicting block kinds"
				)));
			},
			None => {
				self.blocks.insert(
					index,
					match kind {
						StreamBlockKind::Text => AssembledBlock::Text(delta.to_string()),
						StreamBlockKind::Thinking => AssembledBlock::Thinking {
							text:      delta.to_string(),
							signature: None,
						},
						StreamBlockKind::Redacted => AssembledBlock::Redacted(delta.to_string()),
					},
				);
			},
		}
		Ok(())
	}

	fn push_tool_delta(&mut self, delta: &ToolCallDelta) -> Result<(), ProviderError> {
		let known = self.tool_blocks.get(&delta.index).copied();
		let content_index = match (delta.content_index, known) {
			(Some(explicit), Some(existing)) if explicit != existing => {
				return Err(ProviderError::Protocol(format!(
					"tool call {} moved from content index {existing} to {explicit}",
					delta.index
				)));
			},
			(Some(explicit), _) => explicit,
			(None, Some(existing)) => existing,
			(None, None) => self.next_index(),
		};
		let block = self.blocks.entry(content_index).or_insert_with(|| {
			AssembledBlock::ToolCall(PendingCall { tool_index: delta.index, ..Default::default() })
		});
		let AssembledBlock::ToolCall(pending) = block else {
			return Err(ProviderError::Protocol(format!(
				"tool call {} collides with a non-tool block at content index {content_index}",
				delta.index
			)));
		};
		// Two distinct tool slots may not claim one content block: the second
		// would overwrite the first call's identity and splice its arguments.
		if pending.tool_index != delta.index {
			return Err(ProviderError::Protocol(format!(
				"tool call {} claims content index {content_index} already owned by tool call {}",
				delta.index, pending.tool_index
			)));
		}
		pending.tool_index = delta.index;
		if let Some(id) = &delta.id {
			pending.id = Some(id.clone());
		}
		if let Some(name) = &delta.name {
			pending.name = Some(name.clone());
		}
		if let Some(arguments) = &delta.arguments_delta {
			pending.arguments.push_str(arguments);
		}
		self.tool_blocks.insert(delta.index, content_index);
		Ok(())
	}

	fn next_index(&self) -> usize {
		self.blocks.keys().next_back().map_or(0, |index| index + 1)
	}

	/// The answer text: every text block, in block order.
	fn text(&self) -> String {
		self
			.blocks
			.values()
			.filter_map(|block| match block {
				AssembledBlock::Text(text) => Some(text.as_str()),
				_ => None,
			})
			.collect()
	}

	/// Ordered parts, empty when only plain answer text streamed so text-only
	/// messages keep the string wire form. Tool calls are included while
	/// finalizing; a partial/aborted turn omits them because they never ran.
	fn parts(&self, include_tools: bool) -> Result<Vec<crate::state::ContentPart>, ProviderError> {
		let has_structured = self.blocks.values().any(|block| {
			matches!(
				block,
				AssembledBlock::Thinking { .. } | AssembledBlock::Redacted(_)
			) || (include_tools && matches!(block, AssembledBlock::ToolCall(_)))
		});
		if !has_structured {
			return Ok(Vec::new());
		}
		let mut parts = Vec::with_capacity(self.blocks.len());
		for block in self.blocks.values() {
			match block {
				AssembledBlock::Text(text) => {
					parts.push(crate::state::ContentPart::Text { text: text.clone() });
				},
				AssembledBlock::Thinking { text, signature } => {
					parts.push(match signature {
						Some(signature) => crate::state::ContentPart::thinking_with_signature(
							text.clone(),
							signature.clone(),
						),
						None => crate::state::ContentPart::thinking(text.clone()),
					});
				},
				AssembledBlock::Redacted(data) => {
					parts.push(crate::state::ContentPart::redacted_thinking(data.clone()));
				},
				AssembledBlock::ToolCall(pending) => {
					if include_tools {
						// Resolution is repeated in `finish`; a partial turn never
						// reaches this branch. Cloning keeps block order exact.
						let call = PendingCall {
							tool_index: pending.tool_index,
							id:        pending.id.clone(),
							name:      pending.name.clone(),
							arguments: pending.arguments.clone(),
						}
						.resolve()?;
						parts.push(crate::state::ContentPart::ToolCall {
							id:        call.id,
							name:      call.name,
							arguments: call.arguments,
						});
					}
				},
			}
		}
		Ok(parts)
	}

	/// Finish the turn, producing an assistant message with reassembled tool calls.
	///
	/// Returns a protocol error if any completed tool call lacks a name.
	pub fn finish(self) -> Result<Message, ProviderError> {
		let content = self.text();
		let parts = self.parts(true)?;
		// Execution projection of the ordered ToolCall blocks, same order.
		let tool_calls: Vec<ToolCall> = parts
			.iter()
			.filter_map(|part| match part {
				crate::state::ContentPart::ToolCall { id, name, arguments } => Some(ToolCall {
					id: id.clone(),
					name: name.clone(),
					arguments: arguments.clone(),
				}),
				_ => None,
			})
			.collect();
		let mut message = Message::assistant_with_tools(content, tool_calls);
		// A refusal-only turn (no visible content, no tool calls, no other
		// provider error) is a terminal safety error, even when the host also
		// reported a benign `finish_reason: "stop"`.
		if !self.refusal_buf.trim().is_empty()
			&& message.content.trim().is_empty()
			&& message.tool_calls.is_empty()
			&& self.error_message.is_none()
		{
			message.stop_reason = Some(StopReason::Error);
			message.error_message = Some(self.refusal_buf);
		}
		message.parts = parts;
		message.usage = self.usage;
		if message.error_message.is_none() {
			message.stop_reason = self.stop_reason;
		}
		message.error_message = message.error_message.or(self.error_message);
		message.disabled_features = self.disabled_features;
		Ok(message)
	}

	/// Produce a partial assistant message (content only, no tool calls) for aborted or failed turns.
	///
	/// Carries whatever usage the provider already reported, so a failed or
	/// cancelled request is accounted exactly once instead of silently dropped.
	pub(crate) fn finish_partial(&self) -> Message {
		let mut message = Message::assistant(self.text());
		message.parts = self.parts(false).unwrap_or_default();
		message.usage = self.usage;
		message.disabled_features = self.disabled_features.clone();
		message.stop_reason = self.stop_reason;
		message.error_message = self.error_message.clone();
		message
	}
}

/// Wire field carrying the output-token cap on an OpenAI-compatible request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MaxTokensField {
	/// Legacy `max_tokens` (Mistral, native Kimi/Moonshot, Z.ai/Zhipu, Chutes,
	/// Fireworks, DeepSeek's first-party API).
	MaxTokens,
	/// `max_completion_tokens`, used by OpenAI and every host that does not
	/// require the legacy field.
	#[default]
	MaxCompletionTokens,
}

/// Request schema for the OpenAI Chat Completions REST API.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiChatRequest {
	pub model: String,
	pub messages: Vec<OpenAiMessage>,
	#[serde(skip_serializing_if = "Vec::is_empty")]
	pub tools: Vec<serde_json::Value>,
	/// OpenAI-compatible `tool_choice`; omitted for auto.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub tool_choice: Option<OpenAiToolChoice>,
	#[serde(default)]
	pub stream: bool,
	/// OpenAI-compatible `stream_options`; omitted for non-streaming requests
	/// and for dialects without streaming usage support.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub stream_options: Option<OpenAiStreamOptions>,
	/// OpenAI-compatible `store`; omitted when the host rejects it.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub store: Option<bool>,
	/// OpenAI-compatible `reasoning_effort`; omitted when unset.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub reasoning_effort: Option<String>,
	/// OpenAI-compatible `prompt_cache_key`; omitted when unset.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub prompt_cache_key: Option<String>,
	/// OpenAI-compatible `service_tier`; omitted when unset.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub service_tier: Option<String>,
	/// Output-token cap for legacy chat-completions models (`max_tokens`).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_tokens: Option<u64>,
	/// Output-token cap for reasoning-era models (`max_completion_tokens`).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_completion_tokens: Option<u64>,
	/// Sampling temperature (`0.0`..=`2.0`); omitted when unset.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub temperature: Option<f64>,
	/// Nucleus-sampling probability mass; omitted when unset.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub top_p: Option<f64>,
	/// Stop sequence(s); a string or array of strings, passed through verbatim.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub stop: Option<serde_json::Value>,
	/// End-user identifier for abuse monitoring; omitted when unset.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub user: Option<String>,
	/// Request metadata object, passed through verbatim.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub metadata: Option<serde_json::Value>,
}

/// `stream_options` body field asking the host for a usage trailer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiStreamOptions {
	pub include_usage: bool,
}

/// OpenAI chat-completions `tool_choice`: a bare mode string (`"required"`) or
/// a forced function object (`{"type":"function",…}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OpenAiToolChoice {
	/// Bare mode string, e.g. `"required"`.
	Mode(OpenAiToolChoiceMode),
	Function {
		#[serde(rename = "type")]
		kind:     OpenAiToolChoiceKind,
		function: OpenAiToolChoiceFunction,
	},
}

/// String-mode `tool_choice` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenAiToolChoiceMode {
	None,
	Required,
}

/// Object discriminator for the forced-function form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenAiToolChoiceKind {
	Function,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiToolChoiceFunction {
	pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAiImageUrl {
	pub url: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum OpenAiContentPart {
	#[serde(rename = "text")]
	Text { text: String },
	#[serde(rename = "image_url")]
	ImageUrl { image_url: OpenAiImageUrl },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OpenAiContent {
	Text(String),
	Parts(Vec<OpenAiContentPart>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiMessage {
	pub role: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub name: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub content: Option<OpenAiContent>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub tool_calls: Option<Vec<OpenAiToolCall>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub tool_call_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiToolCall {
	pub id: String,
	#[serde(rename = "type")]
	pub call_type: String,
	pub function: OpenAiFunctionCall,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiFunctionCall {
	pub name: String,
	pub arguments: String,
}

/// Response schema for a non-streaming OpenAI chat completion.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiChatResponse {
	#[serde(default)]
	pub choices: Vec<OpenAiChoice>,
	/// Absent when the host reports no usage; never synthesized.
	#[serde(default)]
	pub usage: Option<OpenAiUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiChoice {
	pub message: OpenAiResponseMessage,
	/// OpenAI-compatible terminal reason (TS `finish_reason`); absent when the
	/// host reports none, never synthesized.
	#[serde(default)]
	pub finish_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiResponseMessage {
	#[serde(default)]
	pub content: Option<String>,
	#[serde(default)]
	pub reasoning_content: Option<String>,
	#[serde(default)]
	pub reasoning: Option<String>,
	#[serde(default)]
	pub reasoning_text: Option<String>,
	#[serde(default)]
	pub tool_calls: Option<Vec<OpenAiToolCall>>,
	/// Safety refusal text; omitted when the host reports none.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub refusal: Option<String>,
	/// Structured annotations (citations, file references) carried verbatim.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub annotations: Option<Vec<serde_json::Value>>,
}

/// SSE chunk schema for a streamed chat completion.
///
/// A `stream_options.include_usage` trailer typically arrives with an empty
/// `choices` array, so `usage` must be read independently of the deltas.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiStreamChunk {
	#[serde(default)]
	pub choices: Vec<OpenAiStreamChoice>,
	#[serde(default)]
	pub usage: Option<OpenAiUsage>,
	#[serde(default)]
	pub error: Option<OpenAiStreamError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiStreamError {
	#[serde(default, alias = "type")]
	pub kind: String,
	#[serde(default)]
	pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiStreamChoice {
	pub delta: OpenAiDelta,
	/// Terminal reason carried by the final delta chunk; absent otherwise.
	#[serde(default)]
	pub finish_reason: Option<String>,
	/// vLLM-style per-choice usage; only read when the chunk has no top-level
	/// `usage` (TS `parseChunkUsage` choice fallback).
	#[serde(default)]
	pub usage: Option<OpenAiUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiDelta {
	#[serde(default)]
	pub content: Option<String>,
	#[serde(default)]
	pub reasoning_content: Option<String>,
	#[serde(default)]
	pub reasoning: Option<String>,
	#[serde(default)]
	pub reasoning_text: Option<String>,
	#[serde(default)]
	pub tool_calls: Option<Vec<OpenAiStreamToolCall>>,
	/// Safety refusal text; omitted when the host reports none.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub refusal: Option<String>,
	/// Structured annotations carried verbatim; omitted when absent.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub annotations: Option<Vec<serde_json::Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiStreamToolCall {
	pub index: usize,
	#[serde(default)]
	pub id: Option<String>,
	#[serde(default)]
	pub function: Option<OpenAiStreamFunctionCall>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiStreamFunctionCall {
	#[serde(default)]
	pub name: Option<String>,
	#[serde(default)]
	pub arguments: Option<String>,
}

/// Usage payload as OpenAI-compatible hosts report it.
///
/// Every counter is optional and lenient: a host that sends a malformed or
/// unknown counter shape must not fail the whole response/stream, and TS
/// (`parseChunkUsage`) likewise treats any non-number as absent.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OpenAiUsage {
	#[serde(default, deserialize_with = "lenient_count")]
	pub prompt_tokens: Option<u64>,
	/// Anthropic-style input counter (excludes caches), reported by
	/// gateways fronting Anthropic models instead of `prompt_tokens`.
	#[serde(default, deserialize_with = "lenient_count")]
	pub input_tokens: Option<u64>,
	#[serde(default, deserialize_with = "lenient_count")]
	pub completion_tokens: Option<u64>,
	/// Anthropic-style output counter, the `output_tokens` spelling.
	#[serde(default, deserialize_with = "lenient_count")]
	pub output_tokens: Option<u64>,
	#[serde(default, deserialize_with = "lenient_count")]
	pub cached_tokens: Option<u64>,
	/// Anthropic-style cache-read counter.
	#[serde(default, deserialize_with = "lenient_count")]
	pub cache_read_input_tokens: Option<u64>,
	/// Top-level cache-read counter alias (router `parse_usage` spelling).
	#[serde(default, deserialize_with = "lenient_count")]
	pub cache_read_tokens: Option<u64>,
	/// Anthropic-style cache-write counter.
	#[serde(default, deserialize_with = "lenient_count")]
	pub cache_creation_input_tokens: Option<u64>,
	/// Top-level cache-write counter (OpenRouter-style spelling).
	#[serde(default, deserialize_with = "lenient_count")]
	pub cache_write_tokens: Option<u64>,
	/// DeepSeek-shaped cache read counter.
	#[serde(default, deserialize_with = "lenient_count")]
	pub prompt_cache_hit_tokens: Option<u64>,
	/// DeepSeek-shaped cache write counter.
	#[serde(default, deserialize_with = "lenient_count")]
	pub prompt_cache_miss_tokens: Option<u64>,
	/// Top-level reasoning counter (subset of output).
	#[serde(default, deserialize_with = "lenient_count")]
	pub reasoning_tokens: Option<u64>,
	/// Vertex/Gemini cache read counter behind an OpenAI-compatible gateway.
	#[serde(
		default,
		rename = "cachedContentTokenCount",
		deserialize_with = "lenient_count"
	)]
	pub cached_content_token_count: Option<u64>,
	#[serde(default)]
	pub prompt_tokens_details: Option<OpenAiPromptTokenDetails>,
	#[serde(default)]
	pub input_tokens_details: Option<OpenAiPromptTokenDetails>,
	#[serde(default)]
	pub completion_tokens_details: Option<OpenAiCompletionTokenDetails>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OpenAiPromptTokenDetails {
	#[serde(default, deserialize_with = "lenient_count")]
	pub cached_tokens: Option<u64>,
	#[serde(default, deserialize_with = "lenient_count")]
	pub cache_write_tokens: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OpenAiCompletionTokenDetails {
	#[serde(default, deserialize_with = "lenient_count")]
	pub reasoning_tokens: Option<u64>,
}

/// Accept any JSON value as an optional token count: numbers count, everything
/// else is absent. Keeps an anomalous `usage` payload from failing the stream.
fn lenient_count<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
	D: serde::Deserializer<'de>,
{
	let value = Option::<serde_json::Value>::deserialize(deserializer)?;
	Ok(value.and_then(|value| {
		value
			.as_u64()
			.or_else(|| value.as_f64().filter(|n| *n > 0.0).map(|n| n as u64))
	}))
}

/// Normalize a reported usage payload into disjoint [`TokenUsage`] counters.
///
/// Port of TS `calculateOpenAIUsageAccounting`
/// (`packages/ai/src/providers/openai-shared.ts`), aligned with the
/// router `parse_usage`: `input` is the prefill total minus cache
/// reads and cache writes, cache reads arrive under several vendor
/// spellings (including Anthropic `cache_read_input_tokens` /
/// `cache_creation_input_tokens`), and DeepSeek reports the write
/// side as `prompt_cache_miss_tokens` (already included in
/// `prompt_tokens`, so it is not charged twice). Without
/// `prompt_tokens`, Anthropic-style `input_tokens` is kept as-is.
pub fn normalize_usage(raw: &OpenAiUsage) -> TokenUsage {
	let output = raw.completion_tokens.or(raw.output_tokens).unwrap_or(0);
	let details = raw.prompt_tokens_details.as_ref();
	let input_details = raw.input_tokens_details.as_ref();
	let cache_read = [
		raw.cached_tokens,
		raw.prompt_cache_hit_tokens,
		details.and_then(|details| details.cached_tokens),
		input_details.and_then(|details| details.cached_tokens),
		raw.cached_content_token_count,
		raw.cache_read_input_tokens,
		raw.cache_read_tokens,
	]
	.into_iter()
	.flatten()
	.find(|value| *value > 0)
	.unwrap_or(0);
	let cache_read_reported = raw.cached_tokens.is_some()
		|| raw.prompt_cache_hit_tokens.is_some()
		|| details.and_then(|details| details.cached_tokens).is_some()
		|| input_details.and_then(|details| details.cached_tokens).is_some()
		|| raw.cached_content_token_count.is_some()
		|| raw.cache_read_input_tokens.is_some()
		|| raw.cache_read_tokens.is_some();
	let write_detail = details
		.and_then(|details| details.cache_write_tokens)
		.or_else(|| input_details.and_then(|details| details.cache_write_tokens));
	let write_top = raw.cache_creation_input_tokens.or(raw.cache_write_tokens);
	let write_deepseek = raw.prompt_cache_miss_tokens;
	// TS `isDeepSeekUsage`: both DeepSeek counters present, no explicit
	// write counter (detail, including a defined zero, or top-level),
	// and a positive miss count.
	let deepseek_style = raw.prompt_cache_hit_tokens.is_some()
		&& write_deepseek.is_some()
		&& write_detail.is_none()
		&& write_top.is_none()
		&& write_deepseek.unwrap_or(0) > 0;
	// Router chain (see `parse_usage`): a defined write count at
	// either level (including 0) blocks the DeepSeek miss
	// fallback; the first positive count wins, otherwise the
	// first defined one. A zero detail must not shadow a
	// positive top-level write.
	let miss_fallback =
		if write_detail.is_some() || write_top.is_some() { None } else { write_deepseek };
	let write = [write_detail, write_top, miss_fallback]
		.into_iter()
		.flatten()
		.find(|value| *value > 0)
		.or_else(|| write_detail.or(write_top).or(miss_fallback))
		.unwrap_or(0);
	let reasoning = raw
		.completion_tokens_details
		.as_ref()
		.and_then(|details| details.reasoning_tokens)
		.or(raw.reasoning_tokens);
	let input = match raw.prompt_tokens {
		Some(prompt) if deepseek_style => prompt.saturating_sub(cache_read),
		Some(prompt) => prompt.saturating_sub(cache_read).saturating_sub(write),
		None => raw.input_tokens.unwrap_or(0),
	};
	let cache_write = if deepseek_style { 0 } else { write };

	TokenUsage {
		input,
		output,
		cache_read,
		cache_write,
		total_tokens: input + output + cache_read + cache_write,
		// Domain/wire compatibility: only positive reasoning is persisted as a
		// value; explicit zero is carried by `presence.reasoning` for diagnostics.
		reasoning_tokens: reasoning.filter(|tokens| *tokens > 0),
		presence: UsagePresence {
			input:       raw.prompt_tokens.is_some() || raw.input_tokens.is_some(),
			output:      raw.completion_tokens.is_some() || raw.output_tokens.is_some(),
			cache_read:  cache_read_reported,
			cache_write: write_detail.is_some() || write_top.is_some() || write_deepseek.is_some(),
			reasoning:   reasoning.is_some(),
		},
		// OpenAI reports no Anthropic cache-ttl/server-tool breakdown.
		..TokenUsage::default()
	}
}

/// Inject a volatile date/cwd reminder into the first user message so the
/// system prompt can stay a stable prefix for prompt caching.
///
/// Returns a new `Vec` when injection happens; returns a clone of `messages`
/// when there is no user message or the reminder is already present. Never
/// mutates the caller's session history.
#[must_use]
pub fn inject_stable_prefix_reminder(messages: &[Message], reminder: &str) -> Vec<Message> {
	if reminder.is_empty() {
		return messages.to_vec();
	}
	let Some(index) = messages.iter().position(|message| message.role == Role::User) else {
		return messages.to_vec();
	};
	let first = &messages[index];
	if first.content.starts_with(reminder) {
		return messages.to_vec();
	}
	if first.parts.iter().any(|part| matches!(part, crate::state::ContentPart::Text { text } if text == reminder)) {
		return messages.to_vec();
	}
	let mut out = messages.to_vec();
	let injected = &mut out[index];
	if injected.parts.is_empty() {
		injected.content = format!("{reminder}\n\n{}", injected.content);
	} else {
		injected.parts.insert(
			0,
			crate::state::ContentPart::Text {
				text: reminder.to_string(),
			},
		);
		// Keep `content` aligned with the leading text part for consumers that
		// still read the flat field.
		if injected.content.is_empty() {
			injected.content = reminder.to_string();
		} else if !injected.content.starts_with(reminder) {
			injected.content = format!("{reminder}\n\n{}", injected.content);
		}
	}
	out
}

/// Convert pi-agent domain messages into OpenAI API messages.
///
/// Keeps the historical behavior: `Role::Developer` is sent as `"developer"`.
pub fn to_openai_messages(messages: &[Message]) -> Result<Vec<OpenAiMessage>, ProviderError> {
	to_openai_messages_with_developer_role(messages, true)
}

/// Convert domain messages honoring the host's `supportsDeveloperRole`
/// decision: when false, `Role::Developer` folds into `"system"`.
pub fn to_openai_messages_with_developer_role(
	messages: &[Message],
	supports_developer_role: bool,
) -> Result<Vec<OpenAiMessage>, ProviderError> {
	let transformed = transform::transform_messages(messages);
	let messages = transformed.as_ref();
	let mut out = Vec::new();
	let mut i = 0;
	while i < messages.len() {
		let m = &messages[i];
		if m.role == Role::Tool {
			let mut j = i;
			let mut image_parts = Vec::new();
			while j < messages.len() && messages[j].role == Role::Tool {
				let tm = &messages[j];
				let mut this_tool_images = Vec::new();
				let mut text_parts = Vec::new();
				for part in &tm.parts {
					match part {
						crate::state::ContentPart::Text { text } => {
							if !text.is_empty() {
								text_parts.push(text.clone());
							}
						}
						// Public/redacted reasoning is print/persist only; never
						// replayed to an OpenAI-compatible endpoint.
						crate::state::ContentPart::Thinking { .. }
						| crate::state::ContentPart::RedactedThinking { .. } => {}
						crate::state::ContentPart::ToolCall { .. } => {}
						crate::state::ContentPart::Image { data, mime_type, detail } => {
							let (clean_b64, mime) = crate::state::normalize_image_payload(data, mime_type)
								.map_err(|err| ProviderError::UnsupportedImage(format!("invalid image payload: {err}")))?;
							this_tool_images.push(OpenAiContentPart::ImageUrl {
								image_url: OpenAiImageUrl {
									url: format!("data:{mime};base64,{clean_b64}"),
									detail: detail.clone(),
								},
							});
						}
					}
				}
				let has_images = !this_tool_images.is_empty();
				let text_result = if !tm.parts.is_empty() {
					text_parts.join("\n")
				} else {
					tm.content.clone()
				};
				let content_str = if !text_result.is_empty() {
					text_result
				} else if has_images {
					"(see attached image)".to_string()
				} else {
					tm.content.clone()
				};

				out.push(OpenAiMessage {
					role: "tool".to_string(),
					name: tm.name.clone(),
					content: Some(OpenAiContent::Text(content_str)),
					tool_calls: None,
					tool_call_id: tm.tool_call_id.clone(),
				});
				image_parts.extend(this_tool_images);
				j += 1;
			}

			if !image_parts.is_empty() {
				let mut user_parts = Vec::with_capacity(1 + image_parts.len());
				user_parts.push(OpenAiContentPart::Text {
					text: "Attached image(s) from tool result:".to_string(),
				});
				user_parts.extend(image_parts);
				out.push(OpenAiMessage {
					role: "user".to_string(),
					name: None,
					content: Some(OpenAiContent::Parts(user_parts)),
					tool_calls: None,
					tool_call_id: None,
				});
			}

			i = j;
			continue;
		}

		let role = match m.role {
			Role::System => "system",
			Role::User => "user",
			Role::Assistant => "assistant",
			Role::Tool => unreachable!(),
			Role::Developer => {
				if supports_developer_role {
					"developer"
				} else {
					"system"
				}
			},
		};

		let tool_calls = if m.tool_calls.is_empty() {
			None
		} else {
			Some(
				m.tool_calls
					.iter()
					.map(|tc| OpenAiToolCall {
						id: tc.id.clone(),
						call_type: "function".to_string(),
						function: OpenAiFunctionCall {
							name: tc.name.clone(),
							arguments: tc.arguments.to_string(),
						},
					})
					.collect(),
			)
		};

		// ToolCall blocks are rendered from `m.tool_calls`; reasoning never
		// reaches this wire, so neither forces the structured-content form.
		let has_parts = m.parts.iter().any(crate::state::ContentPart::is_replayable_content);
		let content = if m.role == Role::Assistant {
			// TS `openai-completions.ts:2052-2065`: assistant content is always
			// a plain string. Some OpenAI-compatible backends mirror an array
			// of text blocks back to the model literally, which would recurse
			// into nested content on the next turn. Concatenate visible text
			// blocks in order with no separator; fall back to the projection
			// when no block carries text. Reasoning/redacted blocks stay
			// print/persist only and never reach this wire.
			let text = {
				let mut text = String::new();
				for part in &m.parts {
					if let crate::state::ContentPart::Text { text: visible } = part
						&& !visible.trim().is_empty()
					{
						text.push_str(visible);
					}
				}
				if text.is_empty() {
					m.content.clone()
				} else {
					text
				}
			};
			if text.is_empty() && tool_calls.is_some() {
				None
			} else {
				Some(OpenAiContent::Text(text))
			}
		} else if m.has_image() || has_parts {
			let mut parts = Vec::new();
			for part in &m.parts {
				match part {
					crate::state::ContentPart::Text { text } => {
						if !text.is_empty() {
							parts.push(OpenAiContentPart::Text {
								text: text.clone(),
							});
						}
					}
					// Public/redacted reasoning is print/persist only; never
					// replayed to an OpenAI-compatible endpoint.
					crate::state::ContentPart::Thinking { .. }
					| crate::state::ContentPart::RedactedThinking { .. }
					| crate::state::ContentPart::ToolCall { .. } => {}
					crate::state::ContentPart::Image { data, mime_type, detail } => {
						let (clean_b64, mime) = crate::state::normalize_image_payload(data, mime_type)
							.map_err(|err| ProviderError::UnsupportedImage(format!("invalid image payload: {err}")))?;
						parts.push(OpenAiContentPart::ImageUrl {
							image_url: OpenAiImageUrl {
								url: format!("data:{mime};base64,{clean_b64}"),
								detail: detail.clone(),
							},
						});
					}
				}
			}
			if !m.content.is_empty()
				&& !parts.iter().any(|p| matches!(p, OpenAiContentPart::Text { .. }))
			{
				parts.insert(
					0,
					OpenAiContentPart::Text {
						text: m.content.clone(),
					},
				);
			}
			Some(OpenAiContent::Parts(parts))
		} else if m.content.is_empty() && tool_calls.is_some() {
			None
		} else {
			Some(OpenAiContent::Text(m.content.clone()))
		};

		out.push(OpenAiMessage {
			role: role.to_string(),
			name: m.name.clone(),
			content,
			tool_calls,
			tool_call_id: m.tool_call_id.clone(),
		});
		i += 1;
	}
	Ok(out)
}

/// Convert an OpenAI response message into a domain assistant [`Message`].
///
/// Tool arguments that are not valid JSON are preserved verbatim as a string so
/// the tool layer reports the malformed call instead of the model turn silently
/// losing it.
pub fn from_openai_response(resp_msg: OpenAiResponseMessage) -> Message {
	let mut tool_calls = Vec::new();
	if let Some(calls) = resp_msg.tool_calls {
		for call in calls {
			let arguments = serde_json::from_str(&call.function.arguments)
				.unwrap_or(serde_json::Value::String(call.function.arguments));
			tool_calls.push(ToolCall { id: call.id, name: call.function.name, arguments });
		}
	}

	let content = resp_msg.content.unwrap_or_default();
	let mut message = Message::assistant_with_tools(content.clone(), tool_calls);
	// A refusal-only reply is a terminal safety error, not an empty answer.
	let refusal = resp_msg
		.refusal
		.as_deref()
		.filter(|text| !text.trim().is_empty())
		.filter(|_| content.trim().is_empty() && message.tool_calls.is_empty())
		.map(str::to_string);
	if let Some(reasoning) = first_nonempty([
		resp_msg.reasoning_content.as_deref(),
		resp_msg.reasoning.as_deref(),
		resp_msg.reasoning_text.as_deref(),
	]) {
		let mut parts = vec![crate::state::ContentPart::thinking(reasoning)];
		if !content.is_empty() {
			parts.push(crate::state::ContentPart::Text { text: content });
		}
		message.parts = parts;
	}
	if let Some(refusal) = refusal {
		message.stop_reason = Some(StopReason::Error);
		message.error_message = Some(refusal);
	}
	message
}

/// Map an OpenAI-compatible `finish_reason` to the domain stop reason,
/// mirroring TS `mapStopReason` (`openai-completions.ts`). Reasons are folded
/// to lowercase because some gateways fronting Gemini emit `STOP`/`MAX_TOKENS`.
fn map_openai_finish_reason(reason: &str) -> (StopReason, Option<String>) {
	match reason.to_ascii_lowercase().as_str() {
		"stop" | "end" => (StopReason::Stop, None),
		"length" | "max_tokens" => (StopReason::Length, None),
		"function_call" | "tool_calls" => (StopReason::ToolUse, None),
		"content_filter" => {
			(StopReason::Error, Some("Provider finish_reason: content_filter".to_string()))
		},
		"network_error" => {
			(StopReason::Error, Some("Provider finish_reason: network_error".to_string()))
		},
		"error" => {
			(StopReason::Error, Some("Provider returned error finish_reason".to_string()))
		},
		"insufficient_system_resource" => (
			StopReason::Error,
			Some("Provider returned error finish_reason: insufficient_system_resource".to_string()),
		),
		_ => (StopReason::Error, Some(format!("Provider finish_reason: {reason}"))),
	}
}

/// First public reasoning field a chunk carries, ignoring empty strings.
fn first_nonempty<'a, const N: usize>(candidates: [Option<&'a str>; N]) -> Option<&'a str> {
	candidates.into_iter().flatten().find(|value| !value.is_empty())
}

/// Parse one SSE line (`data: {...}` / `data: [DONE]`).
///
/// Returns `None` for lines that carry no payload (blank lines, `:` comments,
/// non-`data:` fields).
pub fn parse_sse_line(line: &str) -> Option<Result<StreamChunk, ProviderError>> {
	let trimmed = line.trim();
	if trimmed.is_empty() || trimmed.starts_with(':') {
		return None;
	}

	let data = trimmed.strip_prefix("data:")?.trim();
	if data == "[DONE]" {
		return Some(Ok(StreamChunk {
			refusal: None,
			content: None,
			reasoning: None,
			tool_call_deltas: Vec::new(),
			usage: None,
			is_done: true,
			disabled_features: None,
			content_index: None,
			signature: None,
			redacted: None,
			stop_reason: None,
			error_message: None,
		}));
	}

	match serde_json::from_str::<OpenAiStreamChunk>(data) {
		Ok(chunk) => {
			if let Some(error) = chunk.error {
				let message = if error.message.is_empty() {
					"provider stream error".to_string()
				} else {
					error.message
				};
				return Some(Err(ProviderError::Protocol(if error.kind.is_empty() {
					message
				} else {
					format!("{}: {message}", error.kind)
				})));
			}
			let mut content = None;
			let mut reasoning = None;
			let mut refusal = None;
			let mut stop_reason = None;
			let mut error_message = None;
			let mut tool_call_deltas = Vec::new();
			// TS reads the top-level payload first and only falls back to the
			// first choice's usage (vLLM-style hosts).
			let choice_usage = chunk.choices.first().and_then(|choice| choice.usage.as_ref());
			let usage = chunk
				.usage
				.as_ref()
				.or(choice_usage)
				.map(normalize_usage);

			for choice in chunk.choices {
				if let Some(reason) = choice.finish_reason.as_deref() {
					let (mapped, message) = map_openai_finish_reason(reason);
					stop_reason = Some(mapped);
					error_message = message;
				}
				if let Some(delta) = choice.delta.content {
					content = Some(delta);
				}
				if let Some(text) = choice.delta.refusal.as_deref().filter(|text| !text.is_empty()) {
					refusal = Some(text.to_string());
				}
				if let Some(delta) = first_nonempty([
					choice.delta.reasoning_content.as_deref(),
					choice.delta.reasoning.as_deref(),
					choice.delta.reasoning_text.as_deref(),
				]) {
					reasoning = Some(delta.to_string());
				}
				for tc in choice.delta.tool_calls.unwrap_or_default() {
					let (name, arguments_delta) = match tc.function {
						Some(func) => (func.name, func.arguments),
						None => (None, None),
					};
					tool_call_deltas.push(ToolCallDelta {
						index: tc.index,
						id: tc.id,
						name,
						arguments_delta,
						content_index: None,
					});
				}
			}

			Some(Ok(StreamChunk {
				refusal,
				content,
				reasoning,
				tool_call_deltas,
				usage,
				is_done: false,
				disabled_features: None,
				// OpenAI-compatible deltas carry no explicit block index, so the
				// assembler keeps its legacy flip order for them.
				content_index: None,
				signature: None,
				redacted: None,
				stop_reason,
				error_message,
			}))
		},
		Err(err) => Some(Err(ProviderError::Serialization(err))),
	}
}

/// Turn a raw byte stream of SSE records into parsed chunks.
///
/// Transport-agnostic: any `Stream` of byte-ish `Result` items works, which
/// keeps the framing logic testable without a network.
///
/// Records may be split across transport chunks and the stream may end without a
/// trailing newline; both are handled by buffering until `\n` and flushing the
/// tail on EOF. `[DONE]` terminates the stream. EOF after a `finish_reason` also
/// terminates it: the final reason is carried on a synthetic done chunk
/// (TS accepts a closed body after the terminal reason, but keeps draining
/// usage trailers before that).
pub fn sse_stream<S, B, E>(body: S) -> ChunkStream
where
	S: Stream<Item = Result<B, E>> + Send + Unpin + 'static,
	B: AsRef<[u8]> + Send + 'static,
	E: std::fmt::Display + Send + 'static,
{
	struct State<S> {
		body: S,
		buf: Vec<u8>,
		pending: VecDeque<StreamChunk>,
		done: bool,
		/// Last terminal reason seen, used to close an EOF without `[DONE]`.
		stop_reason: Option<StopReason>,
		error_message: Option<String>,
	}

	/// Remember the terminal reason a parsed chunk carried.
	fn record_terminal(
		chunk: &StreamChunk,
		stop_reason: &mut Option<StopReason>,
		error_message: &mut Option<String>,
	) {
		if chunk.stop_reason.is_some() || chunk.error_message.is_some() {
			*stop_reason = chunk.stop_reason;
			*error_message = chunk.error_message.clone();
		}
	}

	/// Synthetic terminal chunk for a body that ended after `finish_reason`.
	fn terminal_chunk(stop_reason: Option<StopReason>, error_message: Option<String>) -> StreamChunk {
		StreamChunk {
			refusal: None,
			content: None,
			reasoning: None,
			tool_call_deltas: Vec::new(),
			usage: None,
			is_done: true,
			disabled_features: None,
			content_index: None,
			signature: None,
			redacted: None,
			stop_reason,
			error_message,
		}
	}

	futures::stream::unfold(
		State {
			body,
			buf: Vec::new(),
			pending: VecDeque::new(),
			done: false,
			stop_reason: None,
			error_message: None,
		},
		|mut st| async move {
			loop {
				if let Some(chunk) = st.pending.pop_front() {
					if chunk.is_done {
						st.done = true;
					}
					return Some((Ok(chunk), st));
				}
				if st.done {
					return None;
				}

				if let Some(pos) = st.buf.iter().position(|byte| *byte == b'\n') {
					let line: Vec<u8> = st.buf.drain(..=pos).collect();
					match parse_sse_line(&String::from_utf8_lossy(&line)) {
						None => {},
						Some(Ok(chunk)) => {
							record_terminal(&chunk, &mut st.stop_reason, &mut st.error_message);
							st.pending.push_back(chunk);
						},
						Some(Err(err)) => {
							st.done = true;
							return Some((Err(err), st));
						},
					}
					continue;
				}

				match st.body.next().await {
					Some(Ok(bytes)) => {
						let bytes = bytes.as_ref();
						// Each newline starts a fresh line: the first segment
						// continues the pending line in `buf`, later segments
						// are whole lines inside this chunk. Every one must fit.
						let mut pending = st.buf.len();
						for segment in bytes.split(|byte| *byte == b'\n') {
							if pending + segment.len() > MAX_SSE_LINE_BYTES {
								st.done = true;
								return Some((
									Err(ProviderError::Protocol(format!(
										"SSE line exceeded {MAX_SSE_LINE_BYTES} bytes"
									))),
									st,
								));
							}
							pending = 0;
						}
						st.buf.extend_from_slice(bytes);
					},
					Some(Err(err)) => {
						st.done = true;
						return Some((Err(ProviderError::Network(err.to_string())), st));
					},
					None => {
						st.done = true;
						// Flush the tail record first: it may carry the terminal
						// reason or a trailing usage trailer.
						let mut tail_done = false;
						if !st.buf.is_empty() {
							let line: Vec<u8> = std::mem::take(&mut st.buf);
							match parse_sse_line(&String::from_utf8_lossy(&line)) {
								None => {},
								Some(Ok(chunk)) => {
									record_terminal(
										&chunk,
										&mut st.stop_reason,
										&mut st.error_message,
									);
									tail_done = chunk.is_done;
									st.pending.push_back(chunk);
								},
								Some(Err(err)) => return Some((Err(err), st)),
							}
						}
						// A closed body after `finish_reason` is a complete turn
						// (TS); synthesize the terminator so the assembler sees
						// `is_done` instead of a truncated stream. Without either
						// `[DONE]` or a reason, keep the truncation error.
						if !tail_done
							&& (st.stop_reason.is_some() || st.error_message.is_some())
						{
							st.pending
								.push_back(terminal_chunk(st.stop_reason, st.error_message.clone()));
						}
						if st.pending.is_empty() {
							return None;
						}
						continue;
					},
				}
			}
		},
	)
	.boxed()
}

pub(crate) fn snippet(text: &str) -> String {
	text.chars().take(ERROR_BODY_CHARS).collect()
}

/// Replace every known credential value in diagnostics. Shared with providers
/// that echo stream errors so a gateway cannot leak the key it received.
pub(crate) fn redact_with(text: &str, secrets: &[String]) -> String {
	// Own the ordering here so no caller can leak a fragment: longer secrets
	// first, duplicates removed, blank values skipped.
	let mut secrets: Vec<&str> =
		secrets.iter().map(String::as_str).filter(|secret| !secret.trim().is_empty()).collect();
	secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
	secrets.dedup();
	let mut redacted = text.to_string();
	for secret in secrets {
		redacted = redacted.replace(secret, "[redacted]");
	}
	redacted
}

/// Credential redaction followed by any caller-installed diagnostic scrubber.
pub(crate) fn redact_diagnostic_with(
	text: &str,
	secrets: &[String],
	redactor: Option<&DiagnosticRedactor>,
) -> String {
	let redacted = redact_with(text, secrets);
	match redactor {
		Some(redactor) => redactor(&redacted),
		None => redacted,
	}
}

/// Prompt-cache retention policy (TS `CacheRetention`). Lives in the
/// feature-independent provider module so default `aragent` builds that do not
/// enable `direct-providers` can still resolve it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CacheRetention {
	/// No `cache_control` breakpoints.
	#[default]
	None,
	Short,
	Long,
}

/// Shared placeholder for an inline image sent to a model without vision
/// support. Providers that cannot accept the image substitute this text rather
/// than failing the request (donor `NON_VISION_IMAGE_PLACEHOLDER`).
pub const NON_VISION_IMAGE_PLACEHOLDER: &str = "[image omitted: model does not support vision]";

/// Inject one Anthropic-style `cache_control` breakpoint into a serialized
/// OpenAI chat-completions payload.
///
/// Gateways that front Anthropic models over the OpenAI dialect (OpenRouter
/// `anthropic/*`) accept the Anthropic field on the newest turn. The donor
/// (`maybeAddAnthropicCacheControl`) walks messages newest-first, skips
/// empty/non-text content and messages already carrying a breakpoint, and
/// upgrades a bare string body to a text part so the marker has a home.
/// Serialized payloads are the only place the typed OpenAI content model
/// cannot already express it, so this runs after serialization.
pub fn apply_anthropic_cache_control(payload: &mut serde_json::Value) {
	let Some(messages) = payload.get_mut("messages").and_then(serde_json::Value::as_array_mut)
	else {
		return;
	};
	for message in messages.iter_mut().rev() {
		let role = message.get("role").and_then(serde_json::Value::as_str);
		if !matches!(role, Some("user" | "assistant" | "developer")) {
			continue;
		}
		// Clone the candidate content so the mutable write below never overlaps
		// the immutable lookup borrow.
		let content = message.get("content").cloned();
		match content {
			Some(serde_json::Value::String(text)) => {
				if text.trim().is_empty() {
					continue;
				}
				// A string body becomes a single text part; the marker rides it.
				message["content"] = serde_json::json!([{
					"type": "text",
					"text": text,
					"cache_control": { "type": "ephemeral" },
				}]);
				return;
			},
			Some(serde_json::Value::Array(mut parts)) => {
				let mut applied = false;
				for part in parts.iter_mut().rev() {
					if part.get("type").and_then(serde_json::Value::as_str) != Some("text") {
						continue;
					}
					let empty = part
						.get("text")
						.and_then(serde_json::Value::as_str)
						.is_none_or(|text| text.trim().is_empty());
					if empty {
						continue;
					}
					if part.get("cache_control").is_some() {
						// Already cached: do not stack a second breakpoint.
						return;
					}
					part["cache_control"] = serde_json::json!({ "type": "ephemeral" });
					applied = true;
					break;
				}
				if applied {
					// `parts` is a clone of the message content: write it back or
					// the breakpoint is dropped on the floor.
					message["content"] = serde_json::Value::Array(parts);
					return;
				}
			},
			_ => {},
		}
	}
}


#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn finish_rejects_missing_tool_name() {
		let mut assembler = StreamAssembler::new();
		assembler.push(&StreamChunk {
			refusal: None,
			content: Some("text".into()),
			tool_call_deltas: vec![ToolCallDelta {
				index: 0,
				id: Some("call_1".into()),
				name: None,
				arguments_delta: Some("{}".into()),
				content_index: None,
			}],
			usage: None,
			reasoning: None,
			is_done: false,
			disabled_features: None,
			content_index: None,
			signature: None,
			redacted: None,
			stop_reason: None,
			error_message: None,
		})
		.unwrap();
		let err = assembler.finish().unwrap_err();
		assert!(matches!(err, ProviderError::Protocol(_)));
	}

	#[test]
	fn finish_rejects_empty_or_whitespace_tool_name() {
		let mut assembler = StreamAssembler::new();
		assembler.push(&StreamChunk {
			refusal: None,
			content: Some("text".into()),
			tool_call_deltas: vec![ToolCallDelta {
				index: 0,
				id: Some("call_1".into()),
				name: Some("   ".into()),
				arguments_delta: Some("{}".into()),
				content_index: None,
			}],
			usage: None,
			reasoning: None,
			is_done: false,
			disabled_features: None,
			content_index: None,
			signature: None,
			redacted: None,
			stop_reason: None,
			error_message: None,
		})
		.unwrap();
		let err = assembler.finish().unwrap_err();
		assert!(matches!(err, ProviderError::Protocol(_)));
	}

	#[test]
	fn finish_accepts_valid_tool_call() {
		let mut assembler = StreamAssembler::new();
		assembler.push(&StreamChunk {
			refusal: None,
			content: Some("text".into()),
			tool_call_deltas: vec![ToolCallDelta {
				index: 0,
				id: Some("call_1".into()),
				name: Some("read".into()),
				arguments_delta: Some("{}".into()),
				content_index: None,
			}],
			usage: None,
			reasoning: None,
			is_done: false,
			disabled_features: None,
			content_index: None,
			signature: None,
			redacted: None,
			stop_reason: None,
			error_message: None,
		})
		.unwrap();
		let msg = assembler.finish().unwrap();
		assert_eq!(msg.content, "text");
		assert_eq!(msg.tool_calls.len(), 1);
		assert_eq!(msg.tool_calls[0].name, "read");
	}

	#[test]
	fn to_openai_messages_groups_tool_results_and_hoists_images() {
		let t1 = Message::tool_with_status_and_parts(
			"c1",
			"tool1",
			"text 1",
			vec![
				crate::state::ContentPart::text("text 1"),
				crate::state::ContentPart::image("aW1hZ2Ux", "image/png").unwrap(),
			],
			false,
		);
		let t2 = Message::tool_with_status_and_parts(
			"c2",
			"tool2",
			"text 2",
			vec![crate::state::ContentPart::text("text 2")],
			false,
		);
		let wire = to_openai_messages(&[t1, t2]).expect("to wire");
		assert_eq!(wire.len(), 3);
		assert_eq!(wire[0].role, "tool");
		assert_eq!(wire[0].tool_call_id.as_deref(), Some("c1"));
		assert_eq!(wire[0].content, Some(OpenAiContent::Text("text 1".to_string())));

		assert_eq!(wire[1].role, "tool");
		assert_eq!(wire[1].tool_call_id.as_deref(), Some("c2"));
		assert_eq!(wire[1].content, Some(OpenAiContent::Text("text 2".to_string())));

		assert_eq!(wire[2].role, "user");
		assert_eq!(wire[2].tool_call_id, None);
		if let Some(OpenAiContent::Parts(parts)) = &wire[2].content {
			assert_eq!(parts.len(), 2);
			assert_eq!(parts[0], OpenAiContentPart::Text {
				text: "Attached image(s) from tool result:".to_string(),
			});
			assert_eq!(parts[1], OpenAiContentPart::ImageUrl {
				image_url: OpenAiImageUrl {
					url: "data:image/png;base64,aW1hZ2Ux".to_string(),
					detail: None,
				},
			});
		} else {
			panic!("expected OpenAiContent::Parts for user image message");
		}
	}

	#[test]
	fn to_openai_messages_carries_image_detail() {
		let mut image = crate::state::ContentPart::image("aW1hZ2Ux", "image/png").unwrap();
		if let crate::state::ContentPart::Image { detail, .. } = &mut image {
			*detail = Some("original".to_string());
		}
		let wire = to_openai_messages(&[Message::user_with_parts(vec![image])]).expect("to wire");
		let Some(OpenAiContent::Parts(parts)) = &wire[0].content else {
			panic!("expected structured user content");
		};
		assert!(parts.iter().any(|part| matches!(
			part,
			OpenAiContentPart::ImageUrl { image_url } if image_url.detail.as_deref() == Some("original")
		)));
	}

	#[test]
	fn to_openai_messages_image_only_tool_result_placeholder() {
		let t1 = Message::tool_with_status_and_parts(
			"c1",
			"tool1",
			"",
			vec![crate::state::ContentPart::image("aW1hZ2Ux", "image/png").unwrap()],
			false,
		);
		let wire = to_openai_messages(&[t1]).expect("to wire");
		assert_eq!(wire.len(), 2);
		assert_eq!(wire[0].role, "tool");
		assert_eq!(wire[0].content, Some(OpenAiContent::Text("(see attached image)".to_string())));
		assert_eq!(wire[1].role, "user");
	}

	#[test]
	fn to_openai_messages_tool_result_fails_closed_on_invalid_image() {
		let t1 = Message {
			role: Role::Tool,
			content: String::new(),
			parts: vec![crate::state::ContentPart::Image {
				data: "not-base64!".to_string(),
				mime_type: "image/png".to_string(),
				detail: None,
			}],
			name: Some("tool".to_string()),
			tool_calls: Vec::new(),
			tool_call_id: Some("c1".to_string()),
			is_error: false,
			usage: None,
			stop_reason: None,
			error_message: None,
			api: None,
			provider: None,
			model: None,
			attribution: None,
			custom_type: None,
			disabled_features: None,
			stream_attempt: None,
		};
		let err = to_openai_messages(&[t1]).unwrap_err();
		assert!(matches!(err, ProviderError::UnsupportedImage(_)));
	}

	#[tokio::test]
	async fn sse_stream_rejects_oversized_line() {
		let chunks = vec![
			Ok::<_, String>(vec![b'a'; MAX_SSE_LINE_BYTES]),
			Ok(vec![b'a'; 1]),
		];
		let mut stream = sse_stream(futures::stream::iter(chunks));
		let err = stream.next().await.expect("first item").expect_err("oversized line must fail");
		assert!(
			matches!(&err, ProviderError::Protocol(text) if text.contains("SSE line exceeded")),
			"got {err:?}"
		);
		assert!(stream.next().await.is_none(), "stream must stop after the error");
	}

	#[tokio::test]
	async fn sse_stream_rejects_oversized_line_after_newline_in_same_chunk() {
		for trailing in [false, true] {
			let mut chunk = b"data: {}\n\n".to_vec();
			chunk.extend(vec![b'a'; MAX_SSE_LINE_BYTES + 1]);
			if trailing {
				chunk.push(b'\n');
			}
			let mut stream = sse_stream(futures::stream::iter(vec![Ok::<_, String>(chunk)]));
			let err =
				stream.next().await.expect("first item").expect_err("oversized line must fail");
			assert!(
				matches!(&err, ProviderError::Protocol(text) if text.contains("SSE line exceeded")),
				"got {err:?}"
			);
			assert!(stream.next().await.is_none(), "stream must stop after the error");
		}
	}

	#[tokio::test]
	async fn sse_stream_joins_a_record_split_across_transport_chunks() {
		let record = br#"data: {"choices":[{"delta":{"content":"hello"}}]}"#;
		let split = 10;
		let chunks = vec![
			Ok::<_, String>(record[..split].to_vec()),
			Ok(record[split..].to_vec()),
			Ok(b"\n\n".to_vec()),
		];
		let mut stream = sse_stream(futures::stream::iter(chunks));
		let chunk = stream.next().await.expect("content chunk").expect("parsed");
		assert_eq!(chunk.content.as_deref(), Some("hello"));
		assert!(stream.next().await.is_none(), "no terminal reason means no synthetic done");
	}

	#[tokio::test]
	async fn sse_stream_flushes_eof_tail_and_synthesizes_done_without_marker() {
		let chunks = vec![Ok::<_, String>(
			br#"data: {"choices":[{"delta":{"content":"tail"},"finish_reason":"stop"}]}"#.to_vec(),
		)];
		let mut stream = sse_stream(futures::stream::iter(chunks));
		let chunk = stream.next().await.expect("content chunk").expect("parsed");
		assert_eq!(chunk.content.as_deref(), Some("tail"));
		assert_eq!(chunk.stop_reason, Some(StopReason::Stop));
		assert!(!chunk.is_done);
		let done = stream.next().await.expect("synthetic done").expect("parsed");
		assert!(done.is_done);
		assert_eq!(done.stop_reason, Some(StopReason::Stop));
		assert!(stream.next().await.is_none());
	}

	#[test]
	fn redact_with_sorts_longest_first_and_dedups() {
		let secrets = vec![
			"sk-secret".to_string(),
			"   ".to_string(),
			"sk-secret-long".to_string(),
			"sk-secret-long".to_string(),
		];
		assert_eq!(redact_with("token sk-secret-long", &secrets), "token [redacted]");
	}

	/// Minimal stream chunk for assembler tests; adapters fill the rest.
	fn stream_chunk(
		content: Option<&str>,
		stop_reason: Option<StopReason>,
		error_message: Option<&str>,
	) -> StreamChunk {
		StreamChunk {
			refusal: None,
			content: content.map(str::to_string),
			reasoning: None,
			tool_call_deltas: Vec::new(),
			usage: None,
			is_done: false,
			content_index: None,
			signature: None,
			redacted: None,
			stop_reason,
			error_message: error_message.map(str::to_string),
			disabled_features: None,
		}
	}

	#[test]
	fn developer_role_folds_to_system_when_host_does_not_support_it() {
		let messages = [Message::developer("policy"), Message::user("hi")];
		let folded =
			to_openai_messages_with_developer_role(&messages, false).expect("wire messages");
		assert_eq!(folded[0].role, "system");
		assert_eq!(folded[1].role, "user");
		// Backwards-compatible entry point keeps the `developer` role.
		let kept = to_openai_messages(&messages).expect("wire messages");
		assert_eq!(kept[0].role, "developer");
	}

	#[test]
	fn parse_sse_line_carries_refusal_delta_without_deciding() {
		let line = r#"data: {"choices":[{"delta":{"refusal":"I cannot help with that"}}]}"#;
		let chunk = parse_sse_line(line).expect("chunk").expect("parsed");
		assert_eq!(chunk.refusal.as_deref(), Some("I cannot help with that"));
		assert_eq!(chunk.stop_reason, None);
		assert!(chunk.error_message.is_none());
		assert!(chunk.content.is_none());
	}

	#[test]
	fn parse_sse_line_keeps_refusal_alongside_content_or_tools() {
		let with_content =
			r#"data: {"choices":[{"delta":{"content":"answer","refusal":"nope"}}]}"#;
		let chunk = parse_sse_line(with_content).expect("chunk").expect("parsed");
		assert_eq!(chunk.refusal.as_deref(), Some("nope"));
		assert_eq!(chunk.stop_reason, None);
		assert!(chunk.error_message.is_none());

		let with_tool = r#"data: {"choices":[{"delta":{"refusal":"nope","tool_calls":[{"index":0,"id":"call_1","function":{"name":"read","arguments":"{}"}}]}}]}"#;
		let chunk = parse_sse_line(with_tool).expect("chunk").expect("parsed");
		assert_eq!(chunk.refusal.as_deref(), Some("nope"));
		assert_eq!(chunk.stop_reason, None);
		assert!(chunk.error_message.is_none());
		assert_eq!(chunk.tool_call_deltas.len(), 1);
	}

	#[test]
	fn assembler_accumulates_split_refusal_deltas_into_terminal_error() {
		let mut assembler = StreamAssembler::new();
		// A standalone `" "` fragment must survive parsing and assembly.
		for fragment in ["I cannot", " ", "help with that"] {
			let line = format!(
				r#"data: {{"choices":[{{"delta":{{"refusal":{}}}}}]}}"#,
				serde_json::to_string(fragment).expect("json")
			);
			let chunk = parse_sse_line(&line).expect("chunk").expect("parsed");
			assembler.push(&chunk).expect("refusal chunk");
		}
		assembler
			.push(&stream_chunk(None, Some(StopReason::Stop), None))
			.expect("trailing stop chunk");
		let message = assembler.finish().expect("finish");
		assert!(message.content.is_empty());
		assert_eq!(message.stop_reason, Some(StopReason::Error));
		assert_eq!(message.error_message.as_deref(), Some("I cannot help with that"));
	}

	#[test]
	fn assembler_keeps_tool_use_when_refusal_and_tool_call_chunks_differ() {
		let mut assembler = StreamAssembler::new();
		assembler
			.push(&StreamChunk {
				refusal: Some("nope".into()),
				..stream_chunk(None, None, None)
			})
			.expect("refusal chunk");
		assembler
			.push(&StreamChunk {
				tool_call_deltas: vec![ToolCallDelta {
					index: 0,
					id: Some("call_1".into()),
					name: Some("read".into()),
					arguments_delta: Some("{}".into()),
					content_index: None,
				}],
				..stream_chunk(None, None, None)
			})
			.expect("tool chunk");
		assembler
			.push(&stream_chunk(None, Some(StopReason::ToolUse), None))
			.expect("trailing tool_use chunk");
		let message = assembler.finish().expect("finish");
		assert_eq!(message.stop_reason, Some(StopReason::ToolUse));
		assert!(message.error_message.is_none());
		assert_eq!(message.tool_calls.len(), 1);
		assert_eq!(message.tool_calls[0].name, "read");
	}

	#[test]
	fn from_openai_response_surfaces_refusal_only_reply_as_error() {
		let message = from_openai_response(OpenAiResponseMessage {
			content: None,
			reasoning_content: None,
			reasoning: None,
			reasoning_text: None,
			tool_calls: None,
			refusal: Some("I cannot help with that".to_string()),
			annotations: None,
		});
		assert!(message.content.is_empty());
		assert_eq!(message.stop_reason, Some(StopReason::Error));
		assert_eq!(message.error_message.as_deref(), Some("I cannot help with that"));
	}

	#[test]
	fn from_openai_response_keeps_refusal_with_content_or_tools_and_ignores_blank() {
		let with_content = from_openai_response(OpenAiResponseMessage {
			content: Some("answer".to_string()),
			reasoning_content: None,
			reasoning: None,
			reasoning_text: None,
			tool_calls: None,
			refusal: Some("nope".to_string()),
			annotations: None,
		});
		assert_eq!(with_content.stop_reason, None);
		assert!(with_content.error_message.is_none());

		let with_tool = from_openai_response(OpenAiResponseMessage {
			content: None,
			reasoning_content: None,
			reasoning: None,
			reasoning_text: None,
			tool_calls: Some(vec![OpenAiToolCall {
				id:        "call_1".to_string(),
				call_type: "function".to_string(),
				function:  OpenAiFunctionCall {
					name:      "read".to_string(),
					arguments: "{}".to_string(),
				},
			}]),
			refusal: Some("nope".to_string()),
			annotations: None,
		});
		assert_eq!(with_tool.stop_reason, None);
		assert!(with_tool.error_message.is_none());

		let blank = from_openai_response(OpenAiResponseMessage {
			content: None,
			reasoning_content: None,
			reasoning: None,
			reasoning_text: None,
			tool_calls: None,
			refusal: Some("   ".to_string()),
			annotations: None,
		});
		assert_eq!(blank.stop_reason, None);
		assert!(blank.error_message.is_none());
	}
}

#[cfg(test)]
mod cache_control_tests {
	use super::apply_anthropic_cache_control;

	#[test]
	fn breakpoint_lands_on_the_newest_text_body() {
		let mut payload = serde_json::json!({
			"messages": [
				{ "role": "system", "content": "sys" },
				{ "role": "user", "content": "first" },
				{ "role": "assistant", "content": "second" },
			]
		});
		apply_anthropic_cache_control(&mut payload);
		assert_eq!(payload["messages"][0]["content"], "sys", "system stays untouched");
		assert_eq!(payload["messages"][1]["content"], "first");
		assert_eq!(
			payload["messages"][2]["content"],
			serde_json::json!([{
				"type": "text",
				"text": "second",
				"cache_control": { "type": "ephemeral" },
			}])
		);
	}

	#[test]
	fn structured_array_content_gets_the_breakpoint_written_back() {
		let mut payload = serde_json::json!({
			"messages": [
				{ "role": "user", "content": [
					{ "type": "text", "text": "first" },
					{ "type": "image_url", "image_url": { "url": "x" } }
				] },
			]
		});
		apply_anthropic_cache_control(&mut payload);
		assert_eq!(
			payload["messages"][0]["content"][0]["cache_control"],
			serde_json::json!({ "type": "ephemeral" }),
			"the structured content write-back carries the marker into the payload"
		);
		assert_eq!(payload["messages"][0]["content"][1]["type"], "image_url");
	}

	#[test]
	fn existing_breakpoint_is_not_duplicated_and_blank_text_is_skipped() {
		let mut payload = serde_json::json!({
			"messages": [
				{ "role": "user", "content": [{ "type": "image_url", "image_url": { "url": "x" } }] },
				{ "role": "assistant", "content": [{ "type": "text", "text": "cached", "cache_control": { "type": "ephemeral" } }] },
			]
		});
		apply_anthropic_cache_control(&mut payload);
		assert_eq!(
			payload["messages"][0]["content"],
			serde_json::json!([{ "type": "image_url", "image_url": { "url": "x" } }]),
			"image-only turns have no text block to carry the marker"
		);
		assert_eq!(
			payload["messages"][1]["content"][0]["cache_control"],
			serde_json::json!({ "type": "ephemeral" }),
			"the existing breakpoint is preserved, not duplicated"
		);
	}
}
