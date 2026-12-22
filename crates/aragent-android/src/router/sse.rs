//! OpenAI-compatible SSE line parsing, framing and stream accumulation.
//!
//! Adapted from `crates/pi-agent/src/provider.rs` (`parse_sse_line`,
//! `sse_stream`, the OpenAI stream schema types and `StreamAssembler`) so the
//! router adapter reuses the proven provider transport parser instead of keeping
//! a second hand-written one. The error type, response limits and final
//! `ModelResponse` return shape are adapted to `aragent-engine`.

use std::{
	collections::{HashSet, VecDeque},
	pin::Pin,
};

use aragent_engine::{
	ApiError, DeltaCallback, ErrorCode, ModelDelta, ModelResponse, ModelUsage, Result, ToolCall,
};
use futures::{Stream, StreamExt};
use serde_json::{Map, Value, json};

/// Hard ceiling on one unterminated SSE line; a longer line is a protocol
/// error instead of unbounded buffering. Matches the former router bound.
pub(crate) const MAX_SSE_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Ceiling on accumulated assistant text plus tool-call fragments.
pub(crate) const MAX_SSE_ACCUMULATED_BYTES: usize = 4 * 1024 * 1024;

/// Delta chunk emitted by streaming completions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamChunk {
	pub content: Option<String>,
	pub reasoning: Option<String>,
	pub refusal: Option<String>,
	pub tool_call_deltas: Vec<ToolCallDelta>,
	pub usage: Option<ModelUsage>,
	pub is_done: bool,
	pub stop_reason: Option<StopReason>,
	pub finish_reason: Option<String>,
	pub error_message: Option<String>,
}

/// Incremental delta for a tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolCallDelta {
	/// Explicit provider `tool_calls[].index`, when present.
	pub index: Option<usize>,
	/// Array offset for a multi-entry `tool_calls` delta whose entries omit
	/// `index`, so sibling calls stay isolated.
	pub fallback_index: Option<usize>,
	pub id: Option<String>,
	pub name: Option<String>,
	pub arguments_delta: Option<String>,
}

/// Domain stop reason folded from an OpenAI-compatible `finish_reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StopReason {
	Stop,
	Length,
	ToolUse,
	Error,
}

/// Pinned async stream of chunks.
pub(crate) type ChunkStream = Pin<Box<dyn Stream<Item = Result<StreamChunk>> + Send>>;

fn empty_chunk(is_done: bool) -> StreamChunk {
	StreamChunk {
		content: None,
		reasoning: None,
		refusal: None,
		tool_call_deltas: Vec::new(),
		usage: None,
		is_done,
		stop_reason: None,
		finish_reason: None,
		error_message: None,
	}
}

fn nonempty_string(value: Option<&Value>) -> Option<String> {
	value
		.and_then(Value::as_str)
		.map(str::trim)
		.filter(|text| !text.is_empty())
		.map(str::to_string)
}

fn first_reasoning_text(object: &Map<String, Value>) -> Option<String> {
	// Array-of-parts reasoning (some gateways) is joined like content
	// parts; dropping it would glue the surrounding chunks together.
	["reasoning_content", "reasoning", "reasoning_text"]
		.into_iter()
		.find_map(|key| extract_content(object.get(key)).or_else(|| nonempty_string(object.get(key))))
}

fn usage_count(object: &Map<String, Value>, key: &str) -> Option<u64> {
	object.get(key).and_then(Value::as_u64)
}

fn usage_count_any(object: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
	keys.iter().find_map(|key| usage_count(object, key))
}

fn nested_usage_count(object: &Map<String, Value>, details_key: &str, field: &str) -> Option<u64> {
	object
		.get(details_key)
		.and_then(Value::as_object)
		.and_then(|details| usage_count(details, field))
}

fn has_usage(usage: &ModelUsage) -> bool {
	usage.input_tokens.is_some()
		|| usage.output_tokens.is_some()
		|| usage.cache_read_tokens.is_some()
		|| usage.cache_write_tokens.is_some()
		|| usage.reasoning_tokens.is_some()
		|| usage.cost.is_some()
		|| usage.premium_requests.is_some()
}

/// Provider-reported total cost: a bare numeric `cost` (OpenRouter-style)
/// or a `cost.total` object. Absent stays `None` — the router model
/// listing carries no pricing, so cost is never derived locally.
fn usage_cost(usage: &Map<String, Value>) -> Option<f64> {
	let cost = usage.get("cost")?;
	cost.as_f64()
		.or_else(|| cost.get("total").and_then(Value::as_f64))
		.filter(|value| value.is_finite() && *value >= 0.0)
}

fn parse_usage(value: Option<&Value>) -> Option<ModelUsage> {
	let usage = value?.as_object()?;
	// Normalize usage into disjoint counters so downstream sums of
	// input+cache describe the full prompt exactly once. OpenAI-style
	// `prompt_tokens` already includes cache reads/writes (legacy
	// `normalize_usage`, crates/pi-agent/src/provider.rs:1072-1129, port of
	// TS `calculateOpenAIUsageAccounting`): subtract the detail counters.
	// DeepSeek-style hit/miss pairs subtract only the hit (the miss is
	// already the uncached remainder). Anthropic-style `input_tokens`
	// excludes caches and is kept as-is.
	let prompt_tokens = usage_count(usage, "prompt_tokens");
	let cached_detail = usage_count(usage, "cached_tokens")
		.or_else(|| usage_count(usage, "prompt_cache_hit_tokens"))
		.or_else(|| nested_usage_count(usage, "prompt_tokens_details", "cached_tokens"))
		.or_else(|| nested_usage_count(usage, "input_tokens_details", "cached_tokens"))
		.or_else(|| usage_count(usage, "cachedContentTokenCount"));
	let write_detail = nested_usage_count(usage, "prompt_tokens_details", "cache_write_tokens")
		.or_else(|| nested_usage_count(usage, "input_tokens_details", "cache_write_tokens"));
	let cache_write_top =
		usage_count_any(usage, &["cache_creation_input_tokens", "cache_write_tokens"]);
	let deepseek_miss = usage_count(usage, "prompt_cache_miss_tokens");
	let deepseek_style = usage_count(usage, "prompt_cache_hit_tokens").is_some()
		&& deepseek_miss.is_some_and(|miss| miss > 0)
		&& write_detail.is_none();
	let cache_write_tokens = if deepseek_style {
		None
	} else {
		write_detail.or(cache_write_top)
	};
	let cache_read_tokens = cached_detail
		.or_else(|| usage_count(usage, "cache_read_input_tokens"))
		.or_else(|| usage_count(usage, "cache_read_tokens"));
	let input_tokens = match prompt_tokens {
		Some(prompt) if deepseek_style => Some(prompt.saturating_sub(cache_read_tokens.unwrap_or(0))),
		Some(prompt) => Some(
			prompt
				.saturating_sub(cache_read_tokens.unwrap_or(0))
				.saturating_sub(cache_write_tokens.unwrap_or(0)),
		),
		None => usage_count(usage, "input_tokens"),
	};
	let parsed = ModelUsage {
		input_tokens,
		output_tokens: usage_count_any(usage, &["completion_tokens", "output_tokens"]),
		cache_read_tokens,
		cache_write_tokens,
		reasoning_tokens: nested_usage_count(usage, "completion_tokens_details", "reasoning_tokens")
			.or_else(|| usage_count(usage, "reasoning_tokens")),
		ttft_ms: None,
		duration_ms: None,
		cost: usage_cost(usage),
		premium_requests: usage_count_any(usage, &["premium_requests", "premiumRequests"]),
	};
	has_usage(&parsed).then_some(parsed)
}

/// Normalize OpenAI `content` shapes: plain strings, nulls and arrays of text
/// parts are all accepted so an unusual content shape cannot discard a valid
/// tool call emitted in the same delta/frame.
fn extract_content(value: Option<&Value>) -> Option<String> {
	match value? {
		Value::String(text) => (!text.is_empty()).then(|| text.clone()),
		Value::Array(parts) => {
			let mut text = String::new();
			for part in parts {
				match part {
					Value::String(chunk) => text.push_str(chunk),
					Value::Object(object) => {
						if let Some(part_text) = object.get("text").and_then(Value::as_str) {
							text.push_str(part_text);
						}
					},
					_ => {},
				}
			}
			(!text.is_empty()).then_some(text)
		},
		Value::Object(object) => nonempty_string(object.get("text")),
		_ => None,
	}
}

fn extract_refusal(value: Option<&Value>) -> Option<String> {
	match value? {
		Value::String(text) => (!text.is_empty()).then(|| text.clone()),
		_ => None,
	}
}

fn arguments_fragment(value: Option<&Value>) -> Option<String> {
	match value {
		None | Some(Value::Null) => None,
		Some(Value::String(text)) => (!text.is_empty()).then(|| text.clone()),
		// Some OpenAI-compatible hosts stream an already-formed JSON value
		// instead of a string fragment; serialize it rather than failing the
		// whole frame and losing the tool call.
		Some(other) => Some(other.to_string()),
	}
}

fn describe_error_object(object: &Map<String, Value>) -> String {
	let message = object
		.get("message")
		.and_then(Value::as_str)
		.map(str::trim)
		.filter(|text| !text.is_empty());
	let kind = ["type", "code", "kind"]
		.into_iter()
		.find_map(|key| match object.get(key) {
			Some(Value::String(value)) if !value.trim().is_empty() => Some(value.trim().to_string()),
			Some(Value::Number(value)) => Some(value.to_string()),
			_ => None,
		});
	match (kind, message) {
		(Some(kind), Some(message)) => format!("{kind}: {message}"),
		(Some(kind), None) => kind,
		(None, Some(message)) => message.to_string(),
		(None, None) => "provider returned an error".to_string(),
	}
}

fn describe_error(error: &Value) -> Option<String> {
	match error {
		Value::Null => None,
		Value::String(text) => {
			let text = text.trim();
			(!text.is_empty()).then(|| text.to_string())
		},
		Value::Object(object) => Some(describe_error_object(object)),
		Value::Array(items) => {
			let joined = items
				.iter()
				.filter_map(describe_error)
				.collect::<Vec<_>>()
				.join("; ");
			(!joined.is_empty()).then_some(joined)
		},
		other => Some(other.to_string()),
	}
}

/// Attach a bounded body snippet to a non-SSE JSON parse error. A body over
/// the cap only records its size, so a credential can never survive as a
/// truncated prefix; router-level redaction runs on the string value.
fn with_json_body_detail(mut error: ApiError, body: &[u8]) -> ApiError {
	let mut details = match error.details.take() {
		Some(Value::Object(map)) => map,
		Some(other) => {
			let mut map = Map::new();
			map.insert("context".to_string(), other);
			map
		},
		None => Map::new(),
	};
	if body.len() <= 2048 {
		details.insert("body".to_string(), Value::String(String::from_utf8_lossy(body).into_owned()));
	} else {
		details.insert("body_bytes".to_string(), json!(body.len()));
	}
	error.details = Some(Value::Object(details));
	error
}

/// Return an error carried in-band by a provider payload, if any.
fn embedded_error(object: &Map<String, Value>) -> Option<ApiError> {
	if let Some(error) = object.get("error").filter(|value| !value.is_null()) {
		let message =
			describe_error(error).unwrap_or_else(|| "provider returned an error".to_string());
		return Some(ApiError::new(ErrorCode::Protocol, message));
	}
	let error_type = object
		.get("type")
		.and_then(Value::as_str)
		.is_some_and(|kind| kind.eq_ignore_ascii_case("error"));
	if error_type && !object.contains_key("choices") {
		return Some(ApiError::new(ErrorCode::Protocol, describe_error_object(object)));
	}
	None
}

fn primary_choice(choices: &[Value]) -> Result<Option<&Map<String, Value>>> {
	if choices.is_empty() {
		return Ok(None);
	}
	let mut first = None;
	for choice in choices {
		let object = choice.as_object().ok_or_else(|| {
			ApiError::new(ErrorCode::Protocol, "router choice must be a JSON object")
		})?;
		if first.is_none() {
			first = Some(object);
		}
		if object.get("index").and_then(Value::as_u64) == Some(0) {
			return Ok(Some(object));
		}
	}
	Ok(first)
}

fn parse_tool_call_deltas(value: Option<&Value>, streaming: bool) -> Result<Vec<ToolCallDelta>> {
	let Some(value) = value.filter(|value| !value.is_null()) else {
		return Ok(Vec::new());
	};
	let calls = value
		.as_array()
		.ok_or_else(|| ApiError::new(ErrorCode::Protocol, "router tool_calls must be an array"))?;
	let batch_len = calls.len();
	let mut deltas = Vec::with_capacity(calls.len());
	for (position, call) in calls.iter().enumerate() {
		let Some(call) = call.as_object() else {
			return Err(ApiError::new(ErrorCode::Protocol, "router tool call must be a JSON object"));
		};
		let raw_index = call
			.get("index")
			.and_then(Value::as_u64)
			.and_then(|index| usize::try_from(index).ok());
		let (index, fallback_index) = if streaming {
			match raw_index {
				Some(index) => (Some(index), None),
				None if batch_len > 1 => (None, Some(position)),
				None => (None, None),
			}
		} else {
			(raw_index.or(Some(position)), None)
		};
		let id = nonempty_string(call.get("id"));
		let function = match call.get("function") {
			None | Some(Value::Null) => None,
			Some(Value::Object(function)) => Some(function),
			Some(_) => {
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"router tool call function must be a JSON object",
				));
			},
		};
		let name = function
			.and_then(|function| nonempty_string(function.get("name")))
			.or_else(|| nonempty_string(call.get("name")));
		let arguments_delta = function
			.and_then(|function| arguments_fragment(function.get("arguments")))
			.or_else(|| arguments_fragment(call.get("arguments")));
		deltas.push(ToolCallDelta { index, fallback_index, id, name, arguments_delta });
	}
	Ok(deltas)
}

struct ParsedMessageFields {
	content: Option<String>,
	reasoning: Option<String>,
	refusal: Option<String>,
	tool_call_deltas: Vec<ToolCallDelta>,
}

fn parse_message_fields(
	object: &Map<String, Value>,
	streaming: bool,
) -> Result<ParsedMessageFields> {
	Ok(ParsedMessageFields {
		content: extract_content(object.get("content")),
		reasoning: first_reasoning_text(object),
		refusal: extract_refusal(object.get("refusal")),
		tool_call_deltas: parse_tool_call_deltas(object.get("tool_calls"), streaming)?,
	})
}

fn parse_choice(choice: &Map<String, Value>, streaming: bool) -> Result<StreamChunk> {
	let delta = match choice.get("delta") {
		None | Some(Value::Null) => None,
		Some(Value::Object(delta)) => Some(delta),
		Some(_) => {
			return Err(ApiError::new(
				ErrorCode::Protocol,
				"router choice delta must be a JSON object",
			));
		},
	};
	let message = match choice.get("message") {
		None | Some(Value::Null) => None,
		Some(Value::Object(message)) => Some(message),
		Some(_) => {
			return Err(ApiError::new(
				ErrorCode::Protocol,
				"router choice message must be a JSON object",
			));
		},
	};
	let payload = match delta.or(message) {
		Some(payload) => parse_message_fields(payload, streaming)?,
		None => ParsedMessageFields {
			content: None,
			reasoning: None,
			refusal: None,
			tool_call_deltas: Vec::new(),
		},
	};
	let finish_reason = choice
		.get("finish_reason")
		.and_then(Value::as_str)
		.map(str::to_string);
	let (stop_reason, error_message) = match finish_reason.as_deref() {
		Some(reason) => {
			let (mapped, message) = map_openai_finish_reason(reason);
			(Some(mapped), message)
		},
		None => (None, None),
	};
	Ok(StreamChunk {
		content: payload.content,
		reasoning: payload.reasoning,
		refusal: payload.refusal,
		tool_call_deltas: payload.tool_call_deltas,
		usage: None,
		is_done: false,
		stop_reason,
		finish_reason,
		error_message,
	})
}

/// Map an OpenAI-compatible `finish_reason` to a local stop reason.
///
/// Mirrors `map_openai_finish_reason` in `crates/pi-agent/src/provider.rs`:
/// reasons are folded to lowercase because some gateways fronting Gemini emit
/// `STOP`/`MAX_TOKENS`, and error-like/unknown reasons stay terminal errors.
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
		"error" => (StopReason::Error, Some("Provider returned error finish_reason".to_string())),
		"insufficient_system_resource" => (
			StopReason::Error,
			Some("Provider returned error finish_reason: insufficient_system_resource".to_string()),
		),
		_ => (StopReason::Error, Some(format!("Provider finish_reason: {reason}"))),
	}
}

/// Parse one SSE line (`data: {...}` / `data: [DONE]`).
///
/// Returns `None` for lines that carry no payload (blank lines, `:` comments,
/// `event:`/`id:`/`retry:` fields). Unknown non-data lines and malformed JSON
/// are protocol errors, matching the router adapter's strict frame handling.
pub(crate) fn parse_sse_line(line: &str) -> Option<Result<StreamChunk>> {
	let trimmed = line.trim();
	if trimmed.is_empty() || trimmed.starts_with(':') {
		return None;
	}
	if trimmed.starts_with("event:") || trimmed.starts_with("id:") || trimmed.starts_with("retry:") {
		return None;
	}
	let Some(data) = trimmed.strip_prefix("data:") else {
		return Some(Err(ApiError::new(ErrorCode::Protocol, "malformed router SSE line")));
	};
	let data = data.trim();
	if data == "[DONE]" {
		return Some(Ok(empty_chunk(true)));
	}

	let value: Value = match serde_json::from_str(data) {
		Ok(value) => value,
		Err(_) => {
			return Some(Err(ApiError::new(ErrorCode::Protocol, "invalid router SSE JSON frame")));
		},
	};
	let Some(object) = value.as_object() else {
		return Some(Err(ApiError::new(
			ErrorCode::Protocol,
			"router SSE frame must be a JSON object",
		)));
	};
	if let Some(error) = embedded_error(object) {
		return Some(Err(error));
	}
	// An arbitrary JSON object must not deserialize into an all-default chunk
	// and disappear as if it were a valid empty frame. Accept only frames that
	// carry a recognized OpenAI stream field, or a top-level error message.
	let recognized =
		object.contains_key("choices") || object.get("usage").is_some_and(Value::is_object);
	if !recognized {
		if let Some(message) = ["message", "detail"]
			.into_iter()
			.find_map(|key| nonempty_string(object.get(key)))
		{
			return Some(Err(ApiError::new(ErrorCode::Protocol, message)));
		}
		return Some(Err(ApiError::new(
			ErrorCode::Protocol,
			"router SSE frame has no recognized fields",
		)));
	}
	let choices: &[Value] = match object.get("choices") {
		None | Some(Value::Null) => &[][..],
		Some(Value::Array(choices)) => choices.as_slice(),
		Some(_) => {
			return Some(Err(ApiError::new(
				ErrorCode::Protocol,
				"router SSE choices must be an array",
			)));
		},
	};
	let mut chunk = match primary_choice(choices) {
		Ok(Some(choice)) => match parse_choice(choice, true) {
			Ok(chunk) => chunk,
			Err(error) => return Some(Err(error)),
		},
		Ok(None) => empty_chunk(false),
		Err(error) => return Some(Err(error)),
	};
	chunk.usage = parse_usage(object.get("usage"));
	Some(Ok(chunk))
}

/// Parse a non-streaming OpenAI chat-completion JSON body (or an in-band error
/// payload returned despite `stream: true`) into one synthetic terminal chunk.
///
/// Secret redaction happens in the router (which holds the API key); this
/// parser itself adds no body snippet, while the non-SSE fallback in
/// [`sse_stream`] and the router attach a bounded raw body snippet on errors.
pub(crate) fn parse_completion_json(body: &[u8]) -> Result<StreamChunk> {
	if body.iter().all(|byte| byte.is_ascii_whitespace()) {
		return Err(ApiError::new(ErrorCode::Protocol, "router returned an empty response body"));
	}
	let value: Value = serde_json::from_slice(body)
		.map_err(|_| ApiError::new(ErrorCode::Protocol, "router returned invalid JSON response"))?;
	let Some(object) = value.as_object() else {
		return Err(ApiError::new(ErrorCode::Protocol, "router JSON response must be an object"));
	};
	if let Some(error) = embedded_error(object) {
		return Err(error);
	}
	let Some(choices_value) = object.get("choices") else {
		if let Some(message) = ["message", "detail"]
			.into_iter()
			.find_map(|key| nonempty_string(object.get(key)))
		{
			return Err(ApiError::new(ErrorCode::Protocol, format!("provider error: {message}")));
		}
		return Err(ApiError::new(ErrorCode::Protocol, "router JSON response has no choices"));
	};
	let choices = choices_value
		.as_array()
		.ok_or_else(|| ApiError::new(ErrorCode::Protocol, "router choices must be an array"))?;
	let choice = primary_choice(choices)?.ok_or_else(|| {
		ApiError::new(ErrorCode::Protocol, "router returned a completion without choices")
	})?;
	let mut chunk = parse_choice(choice, false)?;
	chunk.is_done = true;
	chunk.usage = parse_usage(object.get("usage"));
	Ok(chunk)
}

fn parse_sse_bytes(line: &[u8]) -> Option<Result<StreamChunk>> {
	match std::str::from_utf8(line) {
		Ok(text) => parse_sse_line(text),
		Err(_) => Some(Err(ApiError::new(ErrorCode::Protocol, "router SSE line is not UTF-8"))),
	}
}

/// A body whose first meaningful byte is `{` or `[` is a non-SSE JSON
/// response (some routers ignore `stream: true`), not an SSE record.
fn line_looks_like_json(line: &[u8]) -> bool {
	let Some(offset) = line.iter().position(|byte| !byte.is_ascii_whitespace()) else {
		return false;
	};
	matches!(line[offset], b'{' | b'[')
}

/// Turn a raw byte stream of SSE records into parsed chunks.
///
/// Adapted from `sse_stream` in `crates/pi-agent/src/provider.rs`.
/// Transport-agnostic: any `Stream` of byte-ish `Result` items works, which
/// keeps the framing logic testable without a network.
///
/// Records may be split across transport chunks and the stream may end without
/// a trailing newline; both are handled by buffering until `\n` and flushing
/// the tail on EOF. `[DONE]` terminates the stream. EOF after a `finish_reason`
/// also terminates it: the final reason is carried on a synthetic done chunk.
pub(crate) fn sse_stream<S, B>(body: S) -> ChunkStream
where
	S: Stream<Item = Result<B>> + Send + Unpin + 'static,
	B: AsRef<[u8]> + Send + 'static,
{
	struct State<S> {
		body: S,
		buf: Vec<u8>,
		/// Start offset of the next unconsumed line in `buf`.
		start: usize,
		pending: VecDeque<StreamChunk>,
		done: bool,
		/// Last terminal reason seen, used to close an EOF without `[DONE]`.
		stop_reason: Option<StopReason>,
		finish_reason: Option<String>,
		error_message: Option<String>,
		/// True once any non-empty SSE transcript line has been seen.
		seen_line: bool,
		/// Buffered non-SSE JSON body after detecting a `{`/`[` first line.
		json: Option<Vec<u8>>,
	}

	/// Remember the terminal reason a parsed chunk carried.
	fn record_terminal(
		chunk: &StreamChunk,
		stop_reason: &mut Option<StopReason>,
		finish_reason: &mut Option<String>,
		error_message: &mut Option<String>,
	) {
		if chunk.stop_reason.is_some()
			|| chunk.finish_reason.is_some()
			|| chunk.error_message.is_some()
		{
			*stop_reason = chunk.stop_reason;
			*finish_reason = chunk.finish_reason.clone();
			*error_message = chunk.error_message.clone();
		}
	}

	/// Synthetic terminal chunk for a body that ended after `finish_reason`.
	fn terminal_chunk(
		stop_reason: Option<StopReason>,
		finish_reason: Option<String>,
		error_message: Option<String>,
	) -> StreamChunk {
		StreamChunk {
			content: None,
			reasoning: None,
			refusal: None,
			tool_call_deltas: Vec::new(),
			usage: None,
			is_done: true,
			stop_reason,
			finish_reason,
			error_message,
		}
	}

	futures::stream::unfold(
		State {
			body,
			buf: Vec::new(),
			start: 0,
			pending: VecDeque::new(),
			done: false,
			stop_reason: None,
			finish_reason: None,
			error_message: None,
			seen_line: false,
			json: None,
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

				if st.json.is_some() {
					match st.body.next().await {
						Some(Ok(bytes)) => {
							let bytes = bytes.as_ref();
							let buffered = st.json.as_ref().map_or(0, |json| json.len());
							if buffered.saturating_add(bytes.len()) > MAX_SSE_ACCUMULATED_BYTES {
								st.done = true;
								return Some((
									Err(ApiError::new(
										ErrorCode::Protocol,
										format!(
											"router JSON response exceeded {MAX_SSE_ACCUMULATED_BYTES} bytes"
										),
									)),
									st,
								));
							}
							if let Some(json) = st.json.as_mut() {
								json.extend_from_slice(bytes);
							}
							continue;
						},
						Some(Err(err)) => {
							st.done = true;
							return Some((Err(err), st));
						},
						None => {
							let json = st.json.take().expect("json mode");
							match parse_completion_json(&json) {
								Ok(chunk) => {
									record_terminal(
										&chunk,
										&mut st.stop_reason,
										&mut st.finish_reason,
										&mut st.error_message,
									);
									st.pending.push_back(chunk);
								},
								Err(err) => {
									st.done = true;
									return Some((Err(with_json_body_detail(err, &json)), st));
								},
							}
							continue;
						},
					}
				}

				if let Some(relative) = st.buf[st.start..].iter().position(|byte| *byte == b'\n') {
					let line_start = st.start;
					let line_end = line_start + relative;
					if !st.seen_line && line_looks_like_json(&st.buf[line_start..=line_end]) {
						let json = st.buf[line_start..].to_vec();
						if json.len() > MAX_SSE_ACCUMULATED_BYTES {
							st.done = true;
							return Some((
								Err(ApiError::new(
									ErrorCode::Protocol,
									format!(
										"router JSON response exceeded {MAX_SSE_ACCUMULATED_BYTES} bytes"
									),
								)),
								st,
							));
						}
						st.buf.clear();
						st.start = 0;
						st.seen_line = true;
						st.json = Some(json);
						continue;
					}
					if st.buf[line_start..=line_end]
						.iter()
						.any(|byte| !byte.is_ascii_whitespace())
					{
						st.seen_line = true;
					}
					let parsed = parse_sse_bytes(&st.buf[line_start..=line_end]);
					st.start = line_end + 1;
					if st.start == st.buf.len() {
						st.buf.clear();
						st.start = 0;
					}
					match parsed {
						None => {},
						Some(Ok(chunk)) => {
							record_terminal(
								&chunk,
								&mut st.stop_reason,
								&mut st.finish_reason,
								&mut st.error_message,
							);
							st.pending.push_back(chunk);
						},
						Some(Err(err)) => {
							st.done = true;
							return Some((Err(err), st));
						},
					}
					continue;
				}

				// All complete lines are consumed; drop the consumed prefix once
				// before polling for another transport chunk.
				if st.start > 0 {
					st.buf.drain(..st.start);
					st.start = 0;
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
									Err(ApiError::new(
										ErrorCode::Protocol,
										format!("router SSE line exceeded {MAX_SSE_LINE_BYTES} bytes"),
									)),
									st,
								));
							}
							pending = 0;
						}
						st.buf.extend_from_slice(bytes);
					},
					Some(Err(err)) => {
						st.done = true;
						return Some((Err(err), st));
					},
					None => {
						st.done = true;
						// Flush the tail record first: it may carry the terminal
						// reason or trailing usage trailer.
						let mut tail_done = false;
						if st.start < st.buf.len() {
							let tail = &st.buf[st.start..];
							if !st.seen_line && line_looks_like_json(tail) {
								match parse_completion_json(tail) {
									Ok(chunk) => {
										record_terminal(
											&chunk,
											&mut st.stop_reason,
											&mut st.finish_reason,
											&mut st.error_message,
										);
										tail_done = chunk.is_done;
										st.pending.push_back(chunk);
									},
									Err(err) => {
										let error = with_json_body_detail(err, tail);
										return Some((Err(error), st));
									},
								}
							} else {
								let parsed = parse_sse_bytes(tail);
								match parsed {
									None => {},
									Some(Ok(chunk)) => {
										record_terminal(
											&chunk,
											&mut st.stop_reason,
											&mut st.finish_reason,
											&mut st.error_message,
										);
										tail_done = chunk.is_done;
										st.pending.push_back(chunk);
									},
									Some(Err(err)) => return Some((Err(err), st)),
								}
							}
							st.buf.clear();
							st.start = 0;
						}
						// A closed body after `finish_reason` is a complete turn;
						// synthesize the terminator so the router sees `is_done`.
						if !tail_done
							&& (st.stop_reason.is_some()
								|| st.finish_reason.is_some()
								|| st.error_message.is_some())
						{
							st.pending.push_back(terminal_chunk(
								st.stop_reason,
								st.finish_reason.clone(),
								st.error_message.clone(),
							));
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

#[derive(Debug, Default)]
struct ToolCallAccumulator {
	stream_index: Option<usize>,
	fallback_index: Option<usize>,
	id: String,
	name: String,
	arguments: String,
}

fn id_compatible(current: &str, incoming: Option<&str>) -> bool {
	let Some(incoming) = incoming.filter(|id| !id.is_empty()) else {
		return true;
	};
	current.is_empty()
		|| current == incoming
		|| incoming.starts_with(current)
		|| current.starts_with(incoming)
}

fn complete_tool_call(call: &ToolCallAccumulator) -> bool {
	!call.name.trim().is_empty()
		&& !call.arguments.trim().is_empty()
		&& serde_json::from_str::<Value>(&call.arguments).is_ok()
}

/// Decide whether an incoming id delta belongs to an existing accumulator.
/// Repeated ids always match. A finished call with a different id starts a new
/// call even when the provider reused the same index (including prefix ids
/// such as `call-1` / `call-10`). An unfinished call with an explicit index may
/// still be receiving a fragmented id and accepts any non-empty id delta.
fn slot_accepts_id(call: &ToolCallAccumulator, incoming: Option<&str>, indexed: bool) -> bool {
	let Some(incoming) = incoming.filter(|id| !id.is_empty()) else {
		return true;
	};
	if call.id.is_empty() || call.id == incoming {
		return true;
	}
	if complete_tool_call(call) {
		return false;
	}
	indexed || id_compatible(&call.id, Some(incoming))
}

/// Merge a repeated or fragmented id/name delta. Providers commonly repeat the
/// full id/name in every delta (which must deduplicate, never become
/// `readread`), send a cumulative prefix (`re` -> `read`), or split a value
/// across deltas (`re` + `ad`).
fn merge_identity(current: &mut String, incoming: Option<&str>) {
	let Some(incoming) = incoming.filter(|value| !value.is_empty()) else {
		return;
	};
	if current.is_empty() {
		current.push_str(incoming);
		return;
	}
	if current == incoming {
		return;
	}
	if incoming.starts_with(current.as_str()) {
		*current = incoming.to_string();
		return;
	}
	if current.starts_with(incoming) {
		return;
	}
	current.push_str(incoming);
}

fn safe_reason_detail(reason: &str) -> String {
	let chars = reason.chars().count();
	if chars <= 200 {
		reason.to_string()
	} else {
		format!("<omitted: {chars} chars>")
	}
}

/// Accumulates router stream deltas into the final [`ModelResponse`].
///
/// Tool calls are joined by explicit `index` (or id/array position when the
/// provider omits `index`), repeated ids/names and split names are merged
/// deterministically, ids/names must be present, duplicate ids and
/// non-object/invalid argument JSON are rejected, and an empty final response
/// is a protocol error with finish-reason diagnostics.
#[derive(Debug, Default)]
pub(crate) struct StreamAccumulator {
	text: String,
	reasoning: String,
	usage: Option<ModelUsage>,
	tool_calls: Vec<ToolCallAccumulator>,
	last_slot: Option<usize>,
	had_reasoning: bool,
	had_refusal: bool,
	finish_reason: Option<String>,
	accumulated: usize,
}

impl StreamAccumulator {
	fn add_accumulated(&mut self, bytes: usize) -> Result<()> {
		self.accumulated = self.accumulated.saturating_add(bytes);
		if self.accumulated > MAX_SSE_ACCUMULATED_BYTES {
			return Err(ApiError::new(ErrorCode::Protocol, "router response is too large"));
		}
		Ok(())
	}

	fn new_slot(&mut self, stream_index: Option<usize>, fallback_index: Option<usize>) -> usize {
		let slot = self.tool_calls.len();
		self.tool_calls.push(ToolCallAccumulator {
			stream_index,
			fallback_index,
			..ToolCallAccumulator::default()
		});
		slot
	}

	fn resolve_tool_slot(&mut self, delta: &ToolCallDelta) -> usize {
		let incoming_id = delta.id.as_deref().filter(|id| !id.is_empty());

		if let Some(index) = delta.index {
			let mut matched = None;
			for (slot, call) in self.tool_calls.iter().enumerate().rev() {
				if call.stream_index == Some(index) && slot_accepts_id(call, incoming_id, true) {
					matched = Some((slot, false));
					break;
				}
			}
			if matched.is_none() {
				for (slot, call) in self.tool_calls.iter().enumerate().rev() {
					if call.stream_index.is_none()
						&& call.fallback_index == Some(index)
						&& slot_accepts_id(call, incoming_id, true)
					{
						matched = Some((slot, true));
						break;
					}
				}
			}
			if let Some((slot, bind_index)) = matched {
				if bind_index {
					let call = &mut self.tool_calls[slot];
					call.stream_index = Some(index);
					call.fallback_index = None;
				}
				return slot;
			}
			return self.new_slot(Some(index), None);
		}

		if let Some(id) = incoming_id {
			if let Some(slot) = self.tool_calls.iter().rposition(|call| call.id == id) {
				return slot;
			}
			if let Some(slot) = self
				.tool_calls
				.iter()
				.rposition(|call| !call.id.is_empty() && slot_accepts_id(call, Some(id), false))
			{
				return slot;
			}
		}

		if let Some(fallback) = delta.fallback_index {
			let mut matched = None;
			for (slot, call) in self.tool_calls.iter().enumerate().rev() {
				if call.stream_index.is_none()
					&& call.fallback_index == Some(fallback)
					&& slot_accepts_id(call, incoming_id, true)
				{
					matched = Some(slot);
					break;
				}
			}
			if matched.is_none() {
				for (slot, call) in self.tool_calls.iter().enumerate().rev() {
					if call.fallback_index.is_none()
						&& call.stream_index == Some(fallback)
						&& slot_accepts_id(call, incoming_id, true)
					{
						matched = Some(slot);
						break;
					}
				}
			}
			if let Some(slot) = matched {
				return slot;
			}
			return self.new_slot(None, Some(fallback));
		}

		if incoming_id.is_some()
			&& let Some(slot) = self.last_slot
			&& self.tool_calls[slot].id.is_empty()
		{
			return slot;
		}

		if incoming_id.is_none()
			&& let Some(slot) = self.last_slot
		{
			let (name_conflict, current_args_complete) = {
				let call = &self.tool_calls[slot];
				let name_conflict = match (call.name.as_str(), delta.name.as_deref()) {
					(current, Some(incoming)) if !current.is_empty() && !incoming.is_empty() => {
						let incoming = incoming.trim();
						current != incoming
							&& !incoming.starts_with(current)
							&& !current.starts_with(incoming)
					},
					_ => false,
				};
				let current_args_complete = !call.arguments.trim().is_empty()
					&& serde_json::from_str::<Value>(&call.arguments).is_ok();
				(name_conflict, current_args_complete)
			};
			if name_conflict && current_args_complete && delta.arguments_delta.is_some() {
				return self.new_slot(None, None);
			}
			return slot;
		}
		self.new_slot(None, None)
	}

	fn push_tool_delta(&mut self, delta: ToolCallDelta) -> usize {
		let slot = self.resolve_tool_slot(&delta);
		let entry = &mut self.tool_calls[slot];
		merge_identity(&mut entry.id, delta.id.as_deref());
		merge_identity(&mut entry.name, delta.name.as_deref());
		if let Some(arguments) = delta.arguments_delta
			&& !arguments.is_empty()
		{
			entry.arguments.push_str(&arguments);
		}
		self.last_slot = Some(slot);
		slot
	}

	/// Fold one parsed chunk into the accumulated response.
	pub(crate) fn push(&mut self, chunk: StreamChunk, on_delta: &DeltaCallback) -> Result<()> {
		let StreamChunk {
			content,
			reasoning,
			refusal,
			tool_call_deltas,
			usage,
			is_done: _,
			stop_reason,
			finish_reason,
			error_message,
		} = chunk;
		if let Some(reason) = finish_reason {
			self.finish_reason = Some(reason);
		}
		if let Some(message) = error_message {
			let mut error = ApiError::new(ErrorCode::Protocol, message);
			error.details = Some(json!({
				"finish_reason": self.finish_reason.as_deref().map(safe_reason_detail),
			}));
			return Err(error);
		}
		if stop_reason == Some(StopReason::Error) {
			let mut error =
				ApiError::new(ErrorCode::Protocol, "router stream reported an error finish_reason");
			error.details = Some(json!({
				"finish_reason": self.finish_reason.as_deref().map(safe_reason_detail),
			}));
			return Err(error);
		}
		if let Some(usage) = usage
			&& has_usage(&usage)
		{
			self.usage = Some(usage);
		}
		if let Some(reasoning) = reasoning
			&& !reasoning.is_empty()
		{
			self.add_accumulated(reasoning.len())?;
			self.had_reasoning = true;
			self.reasoning.push_str(&reasoning);
			on_delta(ModelDelta::Reasoning(reasoning));
		}
		if let Some(refusal) = refusal
			&& !refusal.is_empty()
		{
			self.add_accumulated(refusal.len())?;
			self.had_refusal = true;
		}
		if let Some(content) = content
			&& !content.is_empty()
		{
			self.add_accumulated(content.len())?;
			self.text.push_str(&content);
			on_delta(ModelDelta::Text(content));
		}
		for delta in tool_call_deltas {
			let added = delta.id.as_ref().map_or(0, String::len)
				+ delta.name.as_ref().map_or(0, String::len)
				+ delta.arguments_delta.as_ref().map_or(0, String::len);
			self.add_accumulated(added)?;
			// Capture the raw fragment before the merge consumes the
			// delta, then surface the *resolved* slot identity so
			// consumers can key the ephemeral preview without
			// re-implementing slot resolution.
			let arguments_delta = delta.arguments_delta.clone().unwrap_or_default();
			let slot = self.push_tool_delta(delta);
			let (id, name) = {
				let entry = &self.tool_calls[slot];
				(
					(!entry.id.is_empty()).then(|| entry.id.clone()),
					(!entry.name.is_empty()).then(|| entry.name.clone()),
				)
			};
			if !arguments_delta.is_empty() || id.is_some() {
				on_delta(ModelDelta::ToolArguments { slot, id, name, arguments_delta });
			}
		}
		Ok(())
	}

	/// Validate accumulated calls and produce the final response.
	pub(crate) fn finish(self) -> Result<ModelResponse> {
		let mut calls = Vec::with_capacity(self.tool_calls.len());
		let mut seen = HashSet::new();
		let truncated = self.finish_reason.as_deref().is_some_and(|reason| {
			reason.eq_ignore_ascii_case("length") || reason.eq_ignore_ascii_case("max_tokens")
		});
		for (ordinal, mut accumulator) in self.tool_calls.into_iter().enumerate() {
			if accumulator.id.trim().is_empty() || accumulator.name.trim().is_empty() {
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"router returned a tool call without id or name",
				));
			}
			if !seen.insert(accumulator.id.clone()) {
				return Err(ApiError::new(ErrorCode::Protocol, "duplicate tool call id"));
			}
			let mut arguments: Value = if accumulator.arguments.trim().is_empty() {
				Value::Object(serde_json::Map::new())
			} else {
				match serde_json::from_str(&accumulator.arguments) {
					Ok(parsed) => parsed,
					Err(_) if truncated => Value::Object(serde_json::Map::new()),
					Err(_) => {
						return Err(ApiError::new(
							ErrorCode::Protocol,
							"invalid tool call arguments JSON",
						));
					},
				}
			};
			if !arguments.is_object() {
				if truncated {
					arguments = Value::Object(serde_json::Map::new());
				} else {
					return Err(ApiError::new(
						ErrorCode::Protocol,
						"tool call arguments must be an object",
					));
				}
			}
			// Providers may interleave indexed tool-call deltas in any arrival
			// order; emit explicit/fallback indexes in index order and keep
			// index-less calls in stable arrival order after them.
			let order = match accumulator.stream_index.or(accumulator.fallback_index) {
				Some(index) => (0usize, index, ordinal),
				None => (1usize, ordinal, ordinal),
			};
			accumulator.arguments.clear();
			calls.push((order, ToolCall { id: accumulator.id, name: accumulator.name, arguments }));
		}
		calls.sort_by_key(|(order, _)| *order);
		let tool_calls = calls.into_iter().map(|(_, call)| call).collect::<Vec<_>>();
		if self.text.trim().is_empty() && tool_calls.is_empty() {
			let benign_stop = self.finish_reason.as_deref().is_some_and(|reason| {
				reason.eq_ignore_ascii_case("stop") || reason.eq_ignore_ascii_case("end")
			});
			if benign_stop && !self.had_refusal {
				return Ok(ModelResponse {
					text: self.text,
					tool_calls,
					reasoning: self.reasoning,
					usage: self.usage,
					finish_reason: self.finish_reason.clone(),
				});
			}
			let finish_reason = self.finish_reason.clone();
			let suffix = finish_reason.as_deref().map_or_else(
				|| " (finish_reason absent)".to_string(),
				|reason| format!(" (finish_reason={reason})"),
			);
			let limit_stop = finish_reason.as_deref().is_some_and(|reason| {
				reason.eq_ignore_ascii_case("length") || reason.eq_ignore_ascii_case("max_tokens")
			});
			let message = if self.had_reasoning {
				format!("router returned reasoning without visible text or tool calls{suffix}")
			} else if self.had_refusal {
				format!("provider refused to complete the response{suffix}")
			} else if limit_stop {
				format!(
					"router returned an empty response{suffix}: output token limit reached before content"
				)
			} else {
				format!("router returned an empty response{suffix}")
			};
			let details = json!({
				"finish_reason": finish_reason.as_deref().map(safe_reason_detail),
				"has_reasoning": self.had_reasoning,
				"has_refusal": self.had_refusal,
				"text_chars": self.text.chars().count(),
				"tool_calls": 0,
			});
			return Err(ApiError { code: ErrorCode::Protocol, message, details: Some(details) });
		}
		Ok(ModelResponse {
			text: self.text,
			tool_calls,
			reasoning: self.reasoning,
			usage: self.usage,
			finish_reason: self.finish_reason.clone(),
		})
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use super::*;

	fn delta_sink() -> DeltaCallback {
		Arc::new(|_: ModelDelta| {})
	}

	fn recording_delta_sink() -> (DeltaCallback, Arc<std::sync::Mutex<Vec<ModelDelta>>>) {
		let deltas = Arc::new(std::sync::Mutex::new(Vec::new()));
		let recorded = Arc::clone(&deltas);
		let sink: DeltaCallback = Arc::new(move |delta: ModelDelta| {
			recorded.lock().expect("deltas").push(delta);
		});
		(sink, deltas)
	}

	fn parse(line: &str) -> StreamChunk {
		parse_sse_line(line)
			.expect("data line")
			.expect("valid chunk")
	}

	#[test]
	fn parse_ignores_comments_and_non_data_fields() {
		assert!(parse_sse_line("").is_none());
		assert!(parse_sse_line(": keep-alive").is_none());
		assert!(parse_sse_line("event: message").is_none());
		assert!(parse_sse_line("id: 1").is_none());
		assert!(parse_sse_line("retry: 100").is_none());
	}

	#[test]
	fn parse_rejects_unknown_lines_and_malformed_json() {
		let err = parse_sse_line("garbage")
			.expect("some")
			.expect_err("malformed line");
		assert_eq!(err.code, ErrorCode::Protocol);

		let err = parse_sse_line("data: {not json}")
			.expect("some")
			.expect_err("malformed json");
		assert_eq!(err.code, ErrorCode::Protocol);

		let err = parse_sse_line("data: []")
			.expect("some")
			.expect_err("non-object frame");
		assert_eq!(err.code, ErrorCode::Protocol);
	}

	#[test]
	fn parse_rejects_unknown_object_frames_and_accepts_usage_or_choices_frames() {
		for line in [r#"data: {"message":"upstream error"}"#, r#"data: {"unexpected":true}"#] {
			let err = parse_sse_line(line)
				.expect("object frame")
				.expect_err("unrecognized object frame");
			assert_eq!(err.code, ErrorCode::Protocol);
		}

		let usage = parse(r#"data: {"usage":{"total_tokens":3}}"#);
		assert!(usage.content.is_none());
		assert!(usage.tool_call_deltas.is_empty());
		assert!(!usage.is_done);

		let choices = parse(r#"data: {"choices":[]}"#);
		assert!(choices.content.is_none());
		assert!(!choices.is_done);

		let content = parse(r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#);
		assert_eq!(content.content.as_deref(), Some("hi"));
	}

	#[test]
	fn parse_handles_done_content_tool_calls_and_provider_errors() {
		let done = parse("data: [DONE]");
		assert!(done.is_done);

		let chunk = parse(r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#);
		assert_eq!(chunk.content.as_deref(), Some("hi"));
		assert!(!chunk.is_done);

		let chunk = parse(
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"{}"}}]}}]}"#,
		);
		assert_eq!(chunk.tool_call_deltas.len(), 1);
		assert_eq!(chunk.tool_call_deltas[0].index, Some(0));

		let err = parse_sse_line(r#"data: {"error":{"message":"boom"}}"#)
			.expect("some")
			.expect_err("provider error frame");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("boom"));
	}

	#[test]
	fn parse_maps_finish_reasons() {
		let chunk = parse(r#"data: {"choices":[{"delta":{},"finish_reason":"STOP"}]}"#);
		assert_eq!(chunk.stop_reason, Some(StopReason::Stop));
		assert!(chunk.error_message.is_none());

		let chunk = parse(r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#);
		assert_eq!(chunk.stop_reason, Some(StopReason::ToolUse));

		let chunk = parse(r#"data: {"choices":[{"delta":{},"finish_reason":"content_filter"}]}"#);
		assert_eq!(chunk.stop_reason, Some(StopReason::Error));
		assert!(
			chunk
				.error_message
				.as_deref()
				.unwrap()
				.contains("content_filter")
		);
	}

	#[test]
	fn accumulator_parses_streamed_text_and_tool_calls() {
		let delta = delta_sink();
		let mut accumulator = StreamAccumulator::default();
		accumulator
			.push(parse(r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#), &delta)
			.expect("text");
		accumulator
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"{\"path\":\"a\"}"}}]}}]}"#),
				&delta,
			)
			.expect("tool");
		accumulator
			.push(parse("data: [DONE]"), &delta)
			.expect("done");
		let response = accumulator.finish().expect("response");
		assert_eq!(response.text, "hi");
		assert_eq!(response.tool_calls.len(), 1);
		assert_eq!(response.tool_calls[0].name, "read");
		assert_eq!(response.tool_calls[0].arguments["path"], "a");
	}

	#[test]
	fn accumulator_surfaces_streamed_tool_arguments_deltas() {
		let (delta, deltas) = recording_delta_sink();
		let mut accumulator = StreamAccumulator::default();
		accumulator
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"write","arguments":"{\"path\":\"a\",\"content\":\"he"}}]}}]}"#),
				&delta,
			)
			.expect("first tool chunk");
		accumulator
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"llo\"}"}}]}}]}"#),
				&delta,
			)
			.expect("second tool chunk");
		let recorded = deltas.lock().expect("deltas");
		assert_eq!(
			*recorded,
			vec![
				ModelDelta::ToolArguments {
					slot: 0,
					id: Some("call-1".to_string()),
					name: Some("write".to_string()),
					arguments_delta: "{\"path\":\"a\",\"content\":\"he".to_string(),
				},
				ModelDelta::ToolArguments {
					slot: 0,
					id: Some("call-1".to_string()),
					name: Some("write".to_string()),
					arguments_delta: "llo\"}".to_string(),
				},
			]
		);
	}

	#[test]
	fn accumulator_joins_split_tool_call_deltas_by_index() {
		let delta = delta_sink();
		let mut accumulator = StreamAccumulator::default();
		accumulator
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":2,"id":"call-1","function":{"name":"read"}}]}}]}"#),
				&delta,
			)
			.expect("first");
		accumulator
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":2,"function":{"arguments":"{\"path\":\"b\"}"}}]}}]}"#),
				&delta,
			)
			.expect("second");
		accumulator
			.push(parse("data: [DONE]"), &delta)
			.expect("done");
		let response = accumulator.finish().expect("response");
		assert_eq!(response.tool_calls.len(), 1);
		assert_eq!(response.tool_calls[0].arguments["path"], "b");
	}

	#[test]
	fn accumulator_rejects_duplicate_ids_non_object_args_and_empty_response() {
		let delta = delta_sink();
		let mut duplicate = StreamAccumulator::default();
		for index in [0, 1] {
			let line = format!(
				r#"data: {{"choices":[{{"delta":{{"tool_calls":[{{"index":{index},"id":"same","function":{{"name":"read","arguments":"{{}}"}}}}]}}}}]}}"#
			);
			duplicate.push(parse(&line), &delta).expect("push");
		}
		let err = duplicate.finish().expect_err("duplicate");
		assert_eq!(err.code, ErrorCode::Protocol);

		let mut non_object = StreamAccumulator::default();
		non_object
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"[1]"}}]}}]}"#),
				&delta,
			)
			.expect("push");
		let err = non_object.finish().expect_err("non-object args");
		assert_eq!(err.code, ErrorCode::Protocol);

		let mut malformed = StreamAccumulator::default();
		malformed
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"{"}}]}}]}"#),
				&delta,
			)
			.expect("push");
		let err = malformed.finish().expect_err("malformed args");
		assert_eq!(err.code, ErrorCode::Protocol);

		let err = StreamAccumulator::default()
			.finish()
			.expect_err("empty response");
		assert_eq!(err.code, ErrorCode::Protocol);

		let mut error_finish = StreamAccumulator::default();
		let err = error_finish
			.push(
				parse(r#"data: {"choices":[{"delta":{},"finish_reason":"content_filter"}]}"#),
				&delta,
			)
			.expect_err("error finish reason");
		assert_eq!(err.code, ErrorCode::Protocol);
	}

	#[tokio::test]
	async fn sse_stream_joins_a_record_split_across_transport_chunks() {
		let record = br#"data: {"choices":[{"delta":{"content":"hello"}}]}"#;
		let split = 10;
		let chunks = vec![
			Ok::<_, ApiError>(record[..split].to_vec()),
			Ok(record[split..].to_vec()),
			Ok(b"\n\n".to_vec()),
		];
		let mut stream = sse_stream(futures::stream::iter(chunks));
		let chunk = stream.next().await.expect("content chunk").expect("parsed");
		assert_eq!(chunk.content.as_deref(), Some("hello"));
		assert!(stream.next().await.is_none(), "no terminal reason means no synthetic done");
	}

	#[tokio::test]
	async fn sse_stream_flushes_eof_tail_and_synthesizes_done_after_finish_reason() {
		let chunks = vec![Ok::<_, ApiError>(
			br#"data: {"choices":[{"delta":{"content":"tail"},"finish_reason":"stop"}]}"#.to_vec(),
		)];
		let mut stream = sse_stream(futures::stream::iter(chunks));
		let chunk = stream.next().await.expect("content chunk").expect("parsed");
		assert_eq!(chunk.content.as_deref(), Some("tail"));
		assert_eq!(chunk.stop_reason, Some(StopReason::Stop));
		assert!(!chunk.is_done);
		let done = stream
			.next()
			.await
			.expect("synthetic done")
			.expect("parsed");
		assert!(done.is_done);
		assert_eq!(done.stop_reason, Some(StopReason::Stop));
		assert!(stream.next().await.is_none());
	}

	#[tokio::test]
	async fn sse_stream_rejects_oversized_line() {
		let chunks = vec![Ok::<_, ApiError>(vec![b'a'; MAX_SSE_LINE_BYTES]), Ok(vec![b'a'; 1])];
		let mut stream = sse_stream(futures::stream::iter(chunks));
		let err = stream
			.next()
			.await
			.expect("first item")
			.expect_err("oversized line must fail");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("SSE line exceeded"));
		assert!(stream.next().await.is_none(), "stream must stop after the error");
	}

	#[tokio::test]
	async fn sse_stream_rejects_oversized_line_after_newline_in_same_chunk() {
		for trailing in [false, true] {
			// Start with an empty line so no valid record precedes the
			// oversized line; the first item must be the size error.
			let mut chunk = vec![b'\n'];
			chunk.extend(vec![b'a'; MAX_SSE_LINE_BYTES + 1]);
			if trailing {
				chunk.push(b'\n');
			}
			let mut stream = sse_stream(futures::stream::iter(vec![Ok::<_, ApiError>(chunk)]));
			let err = stream
				.next()
				.await
				.expect("first item")
				.expect_err("oversized line must fail");
			assert_eq!(err.code, ErrorCode::Protocol);
			assert!(stream.next().await.is_none(), "stream must stop after the error");
		}
	}

	#[tokio::test]
	async fn sse_stream_handles_crlf_comments_and_data_without_space() {
		let body = b": keep-alive\r\nevent: message\r\nid: 1\r\ndata:{\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\r\n\r\ndata: [DONE]\r\n".to_vec();
		let mut stream = sse_stream(futures::stream::iter(vec![Ok::<_, ApiError>(body)]));
		let chunk = stream.next().await.expect("content chunk").expect("parsed");
		assert_eq!(chunk.content.as_deref(), Some("hi"));
		let done = stream.next().await.expect("done chunk").expect("parsed");
		assert!(done.is_done);
		assert!(stream.next().await.is_none());
	}

	#[tokio::test]
	async fn sse_stream_rejects_non_utf8_line() {
		let chunks = vec![Ok::<_, ApiError>(vec![b'd', b'a', b't', b'a', b':', 0xff, b'\n'])];
		let mut stream = sse_stream(futures::stream::iter(chunks));
		let err = stream
			.next()
			.await
			.expect("first item")
			.expect_err("non-utf8");
		assert_eq!(err.code, ErrorCode::Protocol);
	}

	#[test]
	fn parse_normalizes_content_variants_and_keeps_tool_calls() {
		let chunk = parse(
			r#"data: {"choices":[{"delta":{"content":null,"reasoning_content":"plan","tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":null}}]}}]}"#,
		);
		assert!(chunk.content.is_none());
		assert_eq!(chunk.reasoning.as_deref(), Some("plan"));
		assert_eq!(chunk.tool_call_deltas.len(), 1);
		assert_eq!(chunk.tool_call_deltas[0].name.as_deref(), Some("read"));

		let chunk = parse(
			r#"data: {"choices":[{"delta":{"content":[{"type":"text","text":"hi "},{"type":"text","text":"there"}],"reasoning":"think","refusal":"no","tool_calls":[{"index":1,"id":"call-2","function":{"name":"bash","arguments":{"command":"ls"}}}]}}]}"#,
		);
		assert_eq!(chunk.content.as_deref(), Some("hi there"));
		assert_eq!(chunk.reasoning.as_deref(), Some("think"));
		assert_eq!(chunk.refusal.as_deref(), Some("no"));
		assert_eq!(chunk.tool_call_deltas[0].index, Some(1));
		assert_eq!(chunk.tool_call_deltas[0].arguments_delta.as_deref(), Some(r#"{"command":"ls"}"#));

		let chunk = parse(
			r#"data: {"choices":[{"delta":{"reasoning_content":[{"type":"thinking","text":"deep "},{"type":"thinking","text":"thought"}]}}]}"#,
		);
		assert_eq!(chunk.reasoning.as_deref(), Some("deep thought"));
	}

	#[test]
	fn parse_handles_missing_delta_and_multiple_choices() {
		let chunk = parse(
			r#"data: {"choices":[{"index":0,"delta":{"content":"first"}},{"index":1,"delta":{"content":"second"}}]}"#,
		);
		assert_eq!(chunk.content.as_deref(), Some("first"));

		let chunk = parse(r#"data: {"choices":[{"index":0,"finish_reason":"stop"}]}"#);
		assert_eq!(chunk.stop_reason, Some(StopReason::Stop));
		assert_eq!(chunk.finish_reason.as_deref(), Some("stop"));
		assert!(chunk.content.is_none());

		let chunk = parse(r#"data: {"choices":[{"delta":null,"finish_reason":"tool_calls"}]}"#);
		assert_eq!(chunk.stop_reason, Some(StopReason::ToolUse));
	}

	#[test]
	fn parse_handles_string_error_and_message_payloads() {
		let err = parse_sse_line(r#"data: {"error":"boom"}"#)
			.expect("some")
			.expect_err("string error");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("boom"));

		let err = parse_sse_line(r#"data: {"message":"upstream failed"}"#)
			.expect("some")
			.expect_err("message payload");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("upstream failed"));
	}

	#[test]
	fn accumulator_deduplicates_repeated_tool_call_id_and_name() {
		let delta = delta_sink();
		let mut accumulator = StreamAccumulator::default();
		for line in [
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"{\"path\":"}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"\"a.txt\"}"}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":null}}]}}]}"#,
			r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
			"data: [DONE]",
		] {
			accumulator.push(parse(line), &delta).expect("push");
		}
		let response = accumulator.finish().expect("response");
		assert_eq!(response.tool_calls.len(), 1);
		assert_eq!(response.tool_calls[0].id, "call-1");
		assert_eq!(response.tool_calls[0].name, "read");
		assert_eq!(response.tool_calls[0].arguments["path"], "a.txt");
	}

	#[test]
	fn accumulator_reassembles_split_function_name() {
		let delta = delta_sink();
		let mut accumulator = StreamAccumulator::default();
		for line in [
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"re","arguments":""}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"ad","arguments":"{\"path\":\"x\"}"}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read"}}]}}]}"#,
			"data: [DONE]",
		] {
			accumulator.push(parse(line), &delta).expect("push");
		}
		let response = accumulator.finish().expect("response");
		assert_eq!(response.tool_calls.len(), 1);
		assert_eq!(response.tool_calls[0].name, "read");
		assert_eq!(response.tool_calls[0].arguments["path"], "x");
	}

	#[test]
	fn accumulator_handles_missing_index_and_multiple_tool_calls() {
		let delta = delta_sink();
		let mut batched = StreamAccumulator::default();
		for line in [
			r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"call-1","function":{"name":"read","arguments":"{\"path\":"}},{"id":"call-2","function":{"name":"write","arguments":"{\"path\":\"b\","}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"\"a.txt\"}"}},{"function":{"arguments":"\"content\":\"hi\"}"}}]}}]}"#,
			"data: [DONE]",
		] {
			batched.push(parse(line), &delta).expect("push");
		}
		let response = batched.finish().expect("response");
		assert_eq!(response.tool_calls.len(), 2);
		assert_eq!(response.tool_calls[0].id, "call-1");
		assert_eq!(response.tool_calls[0].name, "read");
		assert_eq!(response.tool_calls[0].arguments["path"], "a.txt");
		assert_eq!(response.tool_calls[1].id, "call-2");
		assert_eq!(response.tool_calls[1].name, "write");
		assert_eq!(response.tool_calls[1].arguments["path"], "b");
		assert_eq!(response.tool_calls[1].arguments["content"], "hi");

		let mut sequential = StreamAccumulator::default();
		for line in [
			r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"call-1","function":{"name":"read","arguments":"{\"path\":"}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"arguments":"\"single.txt\"}"}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"call-2","function":{"name":"bash","arguments":"{\"command\":\"ls\"}"}}]}}]}"#,
			"data: [DONE]",
		] {
			sequential.push(parse(line), &delta).expect("push");
		}
		let response = sequential.finish().expect("response");
		assert_eq!(response.tool_calls.len(), 2);
		assert_eq!(response.tool_calls[0].arguments["path"], "single.txt");
		assert_eq!(response.tool_calls[1].name, "bash");
		assert_eq!(response.tool_calls[1].arguments["command"], "ls");
	}

	#[test]
	fn accumulator_handles_interleaved_indexes_and_colliding_default_index() {
		let delta = delta_sink();
		let mut interleaved = StreamAccumulator::default();
		for line in [
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"id":"call-2","function":{"name":"write","arguments":"{\"path\":\"b\","}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"{\"path\":\"a\""}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":1,"function":{"arguments":"\"content\":\"hi\"}"}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"}"}}]}}]}"#,
			"data: [DONE]",
		] {
			interleaved.push(parse(line), &delta).expect("push");
		}
		let response = interleaved.finish().expect("response");
		assert_eq!(response.tool_calls.len(), 2);
		// Arrival order was index 1 then index 0; emitted order must follow
		// provider index so tool side effects run deterministically.
		assert_eq!(response.tool_calls[0].id, "call-1");
		assert_eq!(response.tool_calls[1].id, "call-2");
		let read = response
			.tool_calls
			.iter()
			.find(|call| call.id == "call-1")
			.expect("read");
		assert_eq!(read.name, "read");
		assert_eq!(read.arguments["path"], "a");
		let write = response
			.tool_calls
			.iter()
			.find(|call| call.id == "call-2")
			.expect("write");
		assert_eq!(write.name, "write");
		assert_eq!(write.arguments["content"], "hi");

		let mut colliding = StreamAccumulator::default();
		for line in [
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"{\"path\":\"a\"}"}}]}}]}"#,
			// Prefix-related id and a reused index after a completed call must
			// still start a new accumulator instead of concatenating arguments.
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-10","function":{"name":"write","arguments":"{\"path\":\"b\",\"content\":\"hi\"}"}}]}}]}"#,
			"data: [DONE]",
		] {
			colliding.push(parse(line), &delta).expect("push");
		}
		let response = colliding.finish().expect("response");
		assert_eq!(response.tool_calls.len(), 2);
		assert_eq!(response.tool_calls[0].id, "call-1");
		assert_eq!(response.tool_calls[0].name, "read");
		assert_eq!(response.tool_calls[1].id, "call-10");
		assert_eq!(response.tool_calls[1].name, "write");
	}

	#[test]
	fn accumulator_reassembles_fragmented_id_at_same_index() {
		let delta = delta_sink();
		let mut fragmented = StreamAccumulator::default();
		for line in [
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-","function":{"name":"read","arguments":""}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"1","function":{"arguments":"{\"path\":\"a.txt\"}"}}]}}]}"#,
			"data: [DONE]",
		] {
			fragmented.push(parse(line), &delta).expect("push");
		}
		let response = fragmented.finish().expect("response");
		assert_eq!(response.tool_calls.len(), 1);
		assert_eq!(response.tool_calls[0].id, "call-1");
		assert_eq!(response.tool_calls[0].name, "read");
		assert_eq!(response.tool_calls[0].arguments["path"], "a.txt");
	}

	#[test]
	fn accumulator_allows_benign_empty_stop_and_errors_on_refusal_length_and_absent() {
		let delta = delta_sink();
		let mut length = StreamAccumulator::default();
		length
			.push(parse(r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#), &delta)
			.expect("push");
		let err = length.finish().expect_err("length empty");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("empty response"));
		assert!(err.message.contains("finish_reason=length"));
		let details = err.details.expect("details");
		assert_eq!(details["finish_reason"].as_str(), Some("length"));
		assert_eq!(details["has_reasoning"].as_bool(), Some(false));

		let mut reasoning = StreamAccumulator::default();
		reasoning
			.push(
				parse(
					r#"data: {"choices":[{"delta":{"reasoning_content":"thinking"},"finish_reason":"stop"}]}"#,
				),
				&delta,
			)
			.expect("push reasoning");
		reasoning
			.push(parse(r#"data: {"usage":{"prompt_tokens":3,"completion_tokens":2}}"#), &delta)
			.expect("push usage");
		let response = reasoning.finish().expect("reasoning-only stop");
		assert!(response.text.is_empty());
		assert!(response.tool_calls.is_empty());
		assert_eq!(response.reasoning, "thinking");
		assert_eq!(
			response.usage,
			Some(ModelUsage {
				input_tokens: Some(3),
				output_tokens: Some(2),
				cache_read_tokens: None,
				cache_write_tokens: None,
				reasoning_tokens: None,
				..Default::default()
			})
		);

		let mut refusal = StreamAccumulator::default();
		refusal
			.push(
				parse(r#"data: {"choices":[{"delta":{"refusal":"nope"},"finish_reason":"stop"}]}"#),
				&delta,
			)
			.expect("push");
		let err = refusal.finish().expect_err("refusal only");
		assert!(err.message.contains("refused"));
		assert_eq!(err.details.expect("details")["has_refusal"].as_bool(), Some(true));

		let mut whitespace = StreamAccumulator::default();
		whitespace
			.push(parse(r#"data: {"choices":[{"delta":{"content":"   "}}]}"#), &delta)
			.expect("push");
		let err = whitespace.finish().expect_err("whitespace only");
		assert!(err.message.contains("finish_reason absent"));

		let mut error_finish = StreamAccumulator::default();
		let err = error_finish
			.push(
				parse(r#"data: {"choices":[{"delta":{},"finish_reason":"content_filter"}]}"#),
				&delta,
			)
			.expect_err("error finish reason");
		assert_eq!(err.details.expect("details")["finish_reason"].as_str(), Some("content_filter"));
	}

	#[test]
	fn accumulator_allows_totally_empty_stop_end_and_non_stream_empty_stop() {
		let delta = delta_sink();
		let mut empty_stop = StreamAccumulator::default();
		empty_stop
			.push(parse(r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}]}"#), &delta)
			.expect("push empty stop");
		let response = empty_stop.finish().expect("totally empty stop");
		assert!(response.text.is_empty());
		assert!(response.tool_calls.is_empty());
		assert!(response.reasoning.is_empty());
		assert!(response.usage.is_none());

		let mut empty_end = StreamAccumulator::default();
		empty_end
			.push(parse(r#"data: {"choices":[{"delta":{},"finish_reason":"END"}]}"#), &delta)
			.expect("push empty end");
		assert!(
			empty_end
				.finish()
				.expect("totally empty end")
				.text
				.is_empty()
		);

		let chunk = parse_completion_json(
			br#"{"choices":[{"message":{"role":"assistant","content":null},"finish_reason":"stop"}],"usage":{"prompt_tokens":4,"completion_tokens":0}}"#,
		)
		.expect("non-stream empty stop chunk");
		let mut non_stream = StreamAccumulator::default();
		non_stream
			.push(chunk, &delta)
			.expect("push non-stream empty stop");
		let response = non_stream.finish().expect("non-stream empty stop");
		assert!(response.text.is_empty());
		assert_eq!(response.usage.expect("usage").input_tokens, Some(4));
	}

	#[test]
	fn accumulator_streams_reasoning_deltas_and_keeps_latest_usage() {
		let (delta, deltas) = recording_delta_sink();
		let mut accumulator = StreamAccumulator::default();
		accumulator
			.push(
				parse(
					r#"data: {"choices":[{"delta":{"reasoning_content":"plan","reasoning":"ignored"}}]}"#,
				),
				&delta,
			)
			.expect("reasoning");
		accumulator
			.push(parse(r#"data: {"choices":[{"delta":{"content":"answer"}}]}"#), &delta)
			.expect("text");
		accumulator
			.push(
				parse(
					r#"data: {"usage":{"prompt_tokens":10,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":3},"cache_creation_input_tokens":2}}"#,
				),
				&delta,
			)
			.expect("usage");
		accumulator
			.push(
				parse(
					r#"data: {"usage":{"input_tokens":12,"output_tokens":6,"input_tokens_details":{"cached_tokens":4},"cache_write_tokens":7}}"#,
				),
				&delta,
			)
			.expect("latest usage");
		accumulator
			.push(parse("data: [DONE]"), &delta)
			.expect("done");
		let response = accumulator.finish().expect("response");
		assert_eq!(response.text, "answer");
		assert_eq!(response.reasoning, "plan");
		assert_eq!(
			response.usage,
			Some(ModelUsage {
				input_tokens: Some(12),
				output_tokens: Some(6),
				cache_read_tokens: Some(4),
				cache_write_tokens: Some(7),
				reasoning_tokens: None,
				..Default::default()
			})
		);
		let deltas = deltas.lock().expect("deltas").clone();
		assert_eq!(
			deltas,
			vec![ModelDelta::Reasoning("plan".to_string()), ModelDelta::Text("answer".to_string()),]
		);
	}

	#[test]
	fn parse_usage_maps_all_supported_aliases() {
		let anthropic = parse_usage(Some(&json!({
			"prompt_tokens": 20,
			"completion_tokens": 2,
			"cache_read_input_tokens": 9,
			"cache_creation_input_tokens": 3,
		})))
		.expect("anthropic usage");
		assert_eq!(
			anthropic,
			ModelUsage {
				input_tokens: Some(8),
				output_tokens: Some(2),
				cache_read_tokens: Some(9),
				cache_write_tokens: Some(3),
				reasoning_tokens: None,
				..Default::default()
			}
		);
		let aliases = parse_usage(Some(&json!({
			"input_tokens": 4,
			"output_tokens": 5,
			"cache_read_tokens": 8,
			"cache_write_tokens": 6,
		})))
		.expect("alias usage");
		assert_eq!(
			aliases,
			ModelUsage {
				input_tokens: Some(4),
				output_tokens: Some(5),
				cache_read_tokens: Some(8),
				cache_write_tokens: Some(6),
				reasoning_tokens: None,
				..Default::default()
			}
		);
		let top_cached = parse_usage(Some(&json!({
			"prompt_tokens": 20,
			"completion_tokens": 2,
			"cached_tokens": 5,
			"cache_creation_input_tokens": 3,
		})))
		.expect("top-level cached usage");
		assert_eq!(
			top_cached,
			ModelUsage {
				input_tokens: Some(12),
				output_tokens: Some(2),
				cache_read_tokens: Some(5),
				cache_write_tokens: Some(3),
				reasoning_tokens: None,
				..Default::default()
			}
		);
		let reasoning = parse_usage(Some(&json!({
			"input_tokens": 4,
			"output_tokens": 9,
			"completion_tokens_details": {"reasoning_tokens": 6},
		})))
		.expect("reasoning usage");
		assert_eq!(reasoning.reasoning_tokens, Some(6));
		let reasoning_only =
			parse_usage(Some(&json!({"reasoning_tokens": 7}))).expect("reasoning-only usage");
		assert_eq!(reasoning_only.reasoning_tokens, Some(7));
		// Provider-reported cost/premium are carried verbatim when present.
		let billed = parse_usage(Some(&json!({
			"input_tokens": 1,
			"output_tokens": 2,
			"cost": 0.0015,
			"premiumRequests": 3,
		})))
		.expect("billed usage");
		assert_eq!(billed.cost, Some(0.0015));
		assert_eq!(billed.premium_requests, Some(3));
		let billed_total = parse_usage(Some(&json!({
			"input_tokens": 1,
			"cost": {"total": 0.25},
		})))
		.expect("cost.total usage");
		assert_eq!(billed_total.cost, Some(0.25));
		assert_eq!(billed_total.premium_requests, None);
		assert!(parse_usage(Some(&json!({"total_tokens": 3}))).is_none());
		assert!(parse_usage(Some(&json!("bad"))).is_none());
	}

	#[test]
	fn parse_completion_json_collects_reasoning_and_usage() {
		let body = br#"{"id":"chatcmpl-1","choices":[{"index":0,"message":{"role":"assistant","content":"answer","reasoning_text":"think"},"finish_reason":"stop"}],"usage":{"prompt_tokens":11,"completion_tokens":7,"prompt_tokens_details":{"cached_tokens":2},"cache_creation_input_tokens":1}}"#;
		let chunk = parse_completion_json(body).expect("chunk");
		assert_eq!(chunk.reasoning.as_deref(), Some("think"));
		let usage = chunk.usage.clone().expect("usage");
		assert_eq!(
			usage,
			ModelUsage {
				input_tokens: Some(8),
				output_tokens: Some(7),
				cache_read_tokens: Some(2),
				cache_write_tokens: Some(1),
				reasoning_tokens: None,
				..Default::default()
			}
		);
		let delta = delta_sink();
		let mut accumulator = StreamAccumulator::default();
		accumulator.push(chunk, &delta).expect("push");
		let response = accumulator.finish().expect("response");
		assert_eq!(response.text, "answer");
		assert_eq!(response.reasoning, "think");
		assert_eq!(response.usage, Some(usage));
	}

	#[test]
	fn parse_completion_json_parses_non_stream_tool_call_response() {
		let body = br#"{"id":"chatcmpl-1","choices":[{"index":1,"message":{"role":"assistant","content":"ignored"},"finish_reason":"stop"},{"index":0,"message":{"role":"assistant","content":null,"reasoning_content":"thinking","tool_calls":[{"id":"call-1","type":"function","function":{"name":"read","arguments":"{\"path\":\"a.txt\"}"}}]},"finish_reason":"tool_calls"}]}"#;
		let chunk = parse_completion_json(body).expect("chunk");
		assert!(chunk.is_done);
		assert!(chunk.content.is_none());
		assert_eq!(chunk.reasoning.as_deref(), Some("thinking"));
		assert_eq!(chunk.finish_reason.as_deref(), Some("tool_calls"));
		assert_eq!(chunk.tool_call_deltas.len(), 1);
		assert_eq!(chunk.tool_call_deltas[0].index, Some(0));
		let delta = delta_sink();
		let mut accumulator = StreamAccumulator::default();
		accumulator.push(chunk, &delta).expect("push");
		let response = accumulator.finish().expect("response");
		assert_eq!(response.tool_calls.len(), 1);
		assert_eq!(response.tool_calls[0].name, "read");
		assert_eq!(response.tool_calls[0].arguments["path"], "a.txt");
	}

	#[test]
	fn parse_completion_json_rejects_error_payloads_and_malformed_json() {
		let err =
			parse_completion_json(br#"{"error":{"type":"invalid_request_error","message":"boom"}}"#)
				.expect_err("error payload");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("invalid_request_error"));
		assert!(err.message.contains("boom"));

		let err =
			parse_completion_json(br#"{"message":"upstream failed"}"#).expect_err("message payload");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("upstream failed"));

		let err = parse_completion_json(b"not json").expect_err("malformed");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("invalid JSON"));

		let err = parse_completion_json(b"  \n ").expect_err("empty body");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("empty response body"));

		let err = parse_completion_json(br#"{"choices":[]}"#).expect_err("no choices");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("without choices"));

		let err = parse_completion_json(br#"{"choices":"bad"}"#).expect_err("bad choices");
		assert_eq!(err.code, ErrorCode::Protocol);
	}

	#[tokio::test]
	async fn sse_stream_detects_non_sse_json_body() {
		let body = br#"
{
  "choices": [{
    "index": 0,
    "message": {
      "role": "assistant",
      "content": null,
      "tool_calls": [{
        "id": "call-1",
        "type": "function",
        "function": {"name": "read", "arguments": "{\"path\":\"a.txt\"}"}
      }]
    },
    "finish_reason": "tool_calls"
  }]
}
"#
		.to_vec();
		let mut stream = sse_stream(futures::stream::iter(vec![Ok::<_, ApiError>(body)]));
		let chunk = stream.next().await.expect("chunk").expect("parsed");
		assert!(chunk.is_done);
		assert_eq!(chunk.tool_call_deltas.len(), 1);
		assert_eq!(chunk.tool_call_deltas[0].name.as_deref(), Some("read"));
		assert!(stream.next().await.is_none());
	}

	#[tokio::test]
	async fn sse_stream_reports_non_sse_json_error_payload() {
		let body = br#"{"error":{"type":"upstream_error","message":"model failed"}}"#.to_vec();
		let mut stream = sse_stream(futures::stream::iter(vec![Ok::<_, ApiError>(body)]));
		let err = stream
			.next()
			.await
			.expect("item")
			.expect_err("error payload");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("model failed"));
		assert!(stream.next().await.is_none());
	}
}
