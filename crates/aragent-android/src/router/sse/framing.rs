//! SSE framing and payload parsing: data-line reading, multi-`data:`
//! event assembly, choice/tool-delta payload parsing, the
//! non-streaming JSON body fallback, and the byte-stream state
//! machine that dispatches parsed chunks.

use std::collections::VecDeque;

use aragent_engine::{ApiError, ErrorCode, Result};
use futures::{Stream, StreamExt};
use serde_json::{Map, Value, json};

use super::{
	ChunkStream, MAX_SSE_ACCUMULATED_BYTES, MAX_SSE_LINE_BYTES, StopReason, StreamChunk,
	ToolCallDelta,
	usage::{integral_count, parse_usage, timing_generation_ms},
};
use crate::router::is_context_overflow;

pub(super) fn empty_chunk(is_done: bool) -> StreamChunk {
	StreamChunk {
		content: None,
		reasoning: None,
		refusal: None,
		tool_call_deltas: Vec::new(),
		usage: None,
		native_generation_ms: None,
		is_done,
		stop_reason: None,
		finish_reason: None,
		error_message: None,
		embedded_error: None,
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

/// Split one `arguments` wire value into its string fragment and its
/// formed-value fragment (exactly one is `Some`). Some
/// OpenAI-compatible hosts stream an already-formed JSON value instead
/// of a string fragment (OMP `openai-completions.ts:1282-1305`): the
/// accumulator deep-merges those instead of concatenating bare JSON
/// texts into invalid JSON.
fn arguments_fragment(value: Option<&Value>) -> (Option<String>, Option<Value>) {
	match value {
		None | Some(Value::Null) => (None, None),
		Some(Value::String(text)) => ((!text.is_empty()).then(|| text.clone()), None),
		Some(other) => (None, Some(other.clone())),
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

/// Retry delay carried inside an error object, when present:
/// `retry_after_ms` verbatim, `retry_after` as seconds (OMP
/// `turn-recovery.ts:1872-1877` parses both spellings off the wire).
fn embedded_retry_after_ms(error: &Value) -> Option<u64> {
	let object = error.as_object()?;
	if let Some(ms) = ["retry_after_ms", "retryAfterMs"]
		.into_iter()
		.find_map(|key| object.get(key))
		.and_then(integral_count)
	{
		return Some(ms);
	}
	let seconds = ["retry_after", "retryAfter"]
		.into_iter()
		.find_map(|key| object.get(key))
		.and_then(|value| match value {
			Value::Number(number) => number.as_f64(),
			Value::String(text) => text.trim().parse::<f64>().ok(),
			_ => None,
		})?;
	(seconds.is_finite() && seconds >= 0.0).then(|| (seconds * 1000.0) as u64)
}

/// Map an in-band error's `type`/`code`/`status` to a retry class (OMP
/// `openai-completions.ts:589-630`: `SERVICE_UNAVAILABLE`/`INTERNAL` →
/// 503-class, `TOO_MANY_REQUESTS` → 429-class, `REQUEST_TIMEOUT` →
/// 408-class, numeric codes in 400..=599 pass through; anything else
/// stays a non-retryable protocol/runtime error).
fn embedded_error_code(object: &Map<String, Value>, message: &str) -> ErrorCode {
	let tokens: Vec<String> = ["type", "code", "status", "status_code", "kind"]
		.into_iter()
		.filter_map(|key| object.get(key))
		.filter_map(|value| match value {
			Value::String(text) => Some(text.trim().to_ascii_lowercase()),
			Value::Number(number) => Some(number.to_string()),
			_ => None,
		})
		.collect();
	let status_413 = tokens
		.iter()
		.any(|token| token == "413" || token.contains("payload_too_large"));
	if is_context_overflow(status_413.then_some(413), message) {
		return ErrorCode::ContextOverflow;
	}
	for token in &tokens {
		if token == "429"
			|| token.contains("rate_limit")
			|| token.contains("ratelimit")
			|| token.contains("too_many")
		{
			return ErrorCode::RateLimited;
		}
		if matches!(token.as_str(), "408" | "504")
			|| token.contains("timeout")
			|| token.contains("timed_out")
		{
			return ErrorCode::Timeout;
		}
		if matches!(token.as_str(), "500" | "502" | "503" | "529")
			|| token.contains("unavailable")
			|| token.contains("internal")
			|| token.contains("server_error")
			|| token.contains("overload")
			|| token.contains("capacity")
		{
			return ErrorCode::Unavailable;
		}
	}
	ErrorCode::Protocol
}

/// Return an error carried in-band by a provider payload, if any.
/// Transient classes map to their retryable codes instead of flattening
/// everything to `Protocol` (which the engine loop never retries):
/// `SERVICE_UNAVAILABLE`/`INTERNAL` → `Unavailable`, rate-limit →
/// `RateLimited`, timeout → `Timeout` (OMP
/// `openai-completions.ts:603-630`).
fn embedded_error(object: &Map<String, Value>) -> Option<ApiError> {
	if let Some(error) = object.get("error").filter(|value| !value.is_null()) {
		let message =
			describe_error(error).unwrap_or_else(|| "provider returned an error".to_string());
		let mut api_error =
			ApiError::new(embedded_error_code(error.as_object().unwrap_or(object), &message), message);
		api_error.retry_after_ms = embedded_retry_after_ms(error);
		return Some(api_error);
	}
	let error_type = object
		.get("type")
		.and_then(Value::as_str)
		.is_some_and(|kind| kind.eq_ignore_ascii_case("error"));
	if error_type && !object.contains_key("choices") {
		let message = describe_error_object(object);
		let mut api_error = ApiError::new(embedded_error_code(object, &message), message);
		api_error.retry_after_ms = embedded_retry_after_ms(&Value::Object(object.clone()));
		return Some(api_error);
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
		let (arguments_delta, arguments_object) = match function
			.and_then(|function| function.get("arguments"))
			.map(|value| arguments_fragment(Some(value)))
			.filter(|(text, object)| text.is_some() || object.is_some())
		{
			Some(parts) => parts,
			None => arguments_fragment(call.get("arguments")),
		};
		let thought_signature = call
			.get("extra_content")
			.and_then(Value::as_object)
			.and_then(|extra| extra.get("google"))
			.and_then(Value::as_object)
			.and_then(|google| google.get("thought_signature"))
			.and_then(Value::as_str)
			.filter(|signature| !signature.is_empty())
			.map(str::to_string);
		deltas.push(ToolCallDelta {
			index,
			fallback_index,
			id,
			name,
			arguments_delta,
			arguments_object,
			thought_signature,
		});
	}
	Ok(deltas)
}
struct ParsedMessageFields {
	content:          Option<String>,
	reasoning:        Option<String>,
	refusal:          Option<String>,
	tool_call_deltas: Vec<ToolCallDelta>,
}

fn parse_message_fields(
	object: &Map<String, Value>,
	streaming: bool,
) -> Result<ParsedMessageFields> {
	Ok(ParsedMessageFields {
		content:          extract_content(object.get("content")),
		reasoning:        first_reasoning_text(object),
		refusal:          extract_refusal(object.get("refusal")),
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
			content:          None,
			reasoning:        None,
			refusal:          None,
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
		native_generation_ms: None,
		is_done: false,
		stop_reason,
		finish_reason,
		error_message,
		embedded_error: None,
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

/// Parse one dispatched SSE event payload (the joined `data:` lines of
/// one event, OMP `utils/stream.ts:340-365`).
///
/// Returns `None` for frames that carry nothing the completions loop
/// consumes — `{}` pings and other choice-less, usage-less objects are
/// skipped, not protocol errors (OMP `openai-completions.ts:1120-1133`).
/// A frame carrying both an in-band error and choices/usage parses to a
/// chunk with `embedded_error` set so the accumulator can apply its
/// content/usage before raising; a pure error frame errors directly.
/// Malformed JSON and non-object frames stay protocol errors.
fn parse_sse_data(data: &str) -> Option<Result<StreamChunk>> {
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
	let embedded = embedded_error(object);
	// Provider timing metadata may arrive on a trailing frame after the
	// final choices chunk; folding it as an unknown frame would drop it.
	let has_timing =
		object.get("timings").is_some_and(Value::is_object) || object.contains_key("eval_duration");
	let recognized = object.contains_key("choices")
		|| object.get("usage").is_some_and(Value::is_object)
		|| has_timing;
	if !recognized {
		return match embedded {
			Some(error) => Some(Err(error)),
			None => None,
		};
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
			Ok(mut chunk) => {
				// Fall back to `choices[0].usage` when the top-level usage
				// is absent (vLLM-style hosts; OMP
				// `openai-completions.ts:1134-1140`).
				apply_usage_and_timing(&mut chunk, object, choice.get("usage"));
				chunk
			},
			Err(error) => return Some(Err(error)),
		},
		Ok(None) => {
			let mut chunk = empty_chunk(false);
			apply_usage_and_timing(&mut chunk, object, None);
			chunk
		},
		Err(error) => return Some(Err(error)),
	};
	chunk.embedded_error = embedded;
	Some(Ok(chunk))
}

/// Attach provider usage and native generation timing from the frame
/// root or its usage object (root usage first, then the choice-level
/// fallback). Missing/malformed timings stay `None`.
fn apply_usage_and_timing(
	chunk: &mut StreamChunk,
	object: &Map<String, Value>,
	choice_usage: Option<&Value>,
) {
	chunk.usage = parse_usage(object.get("usage")).or_else(|| parse_usage(choice_usage));
	let root_usage = object.get("usage").and_then(Value::as_object);
	chunk.native_generation_ms = timing_generation_ms(object)
		.or_else(|| root_usage.and_then(timing_generation_ms))
		.or_else(|| {
			choice_usage
				.and_then(Value::as_object)
				.and_then(timing_generation_ms)
		});
}

/// Parse one SSE line (`data: {...}` / `data: [DONE]`).
///
/// Returns `None` for lines that carry no payload (blank lines, `:`
/// comments, `event:`/`id:`/`retry:` fields and any other unknown field
/// line, which the SSE framing rules simply ignore — OMP
/// `utils/stream.ts:340-365`). Multi-`data:` events are joined by
/// [`sse_stream`] before dispatch; this single-line entry point remains
/// for direct `data:` lines and tests.
pub(crate) fn parse_sse_line(line: &str) -> Option<Result<StreamChunk>> {
	let trimmed = line.trim();
	trimmed
		.strip_prefix("data:")
		.and_then(|data| parse_sse_data(data.trim()))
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
	let embedded = embedded_error(object);
	let Some(choices_value) = object.get("choices") else {
		if let Some(error) = embedded {
			return Err(error);
		}
		if let Some(message) = ["message", "detail"]
			.into_iter()
			.find_map(|key| nonempty_string(object.get(key)))
		{
			let code = if is_context_overflow(None, &message) {
				ErrorCode::ContextOverflow
			} else {
				ErrorCode::Protocol
			};
			return Err(ApiError::new(code, format!("provider error: {message}")));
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
	apply_usage_and_timing(&mut chunk, object, choice.get("usage"));
	chunk.embedded_error = embedded;
	Ok(chunk)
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
/// the tail on EOF. Events are framed by blank lines: successive `data:`
/// lines join with `\n` before dispatch, and unknown field lines are
/// ignored (OMP `utils/stream.ts:340-365`). `[DONE]` terminates the
/// stream. EOF after a `finish_reason` also terminates it: the final
/// reason is carried on a synthetic done chunk.
pub(crate) fn sse_stream<S, B>(body: S) -> ChunkStream
where
	S: Stream<Item = Result<B>> + Send + Unpin + 'static,
	B: AsRef<[u8]> + Send + 'static,
{
	struct State<S> {
		body:          S,
		buf:           Vec<u8>,
		/// Start offset of the next unconsumed line in `buf`.
		start:         usize,
		pending:       VecDeque<StreamChunk>,
		done:          bool,
		/// Last terminal reason seen, used to close an EOF without `[DONE]`.
		stop_reason:   Option<StopReason>,
		finish_reason: Option<String>,
		error_message: Option<String>,
		/// True once any non-empty SSE transcript line has been seen.
		seen_line:     bool,
		/// In non-SSE JSON mode `buf` itself accumulates the body, so
		/// the first-line detection adopts the buffer in place
		/// instead of copying it into a second `Vec`.
		json_mode:     bool,
		/// Joined `data:` payloads of the event currently being
		/// framed (successive lines joined with `\n`, dispatched on
		/// the blank line — OMP `utils/stream.ts:340-365`). Reusable:
		/// cleared (capacity retained) after each dispatch.
		event_data:    String,
		/// True once any `data:` line has been appended to the
		/// current event; distinguishes an empty-payload event
		/// (`data:` alone) from no event, which the former
		/// `Vec<String>` emptiness check encoded.
		event_started: bool,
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
			native_generation_ms: None,
			is_done: true,
			stop_reason,
			finish_reason,
			error_message,
			embedded_error: None,
		}
	}

	/// Byte range of one `data:` line's payload within the line
	/// (one optional leading space is framing, not payload), or
	/// `None` for any other field line. A range (not an owned
	/// `String`) so callers slice the reusable buffer in place.
	/// The value is always a suffix of `line` (every step that
	/// produced it — `trim_start`, `strip_prefix` — yields a
	/// suffix), hence the offset arithmetic.
	fn data_value_range(line: &str) -> Option<std::ops::Range<usize>> {
		let rest = line.trim_start().strip_prefix("data:")?;
		let value = rest.strip_prefix(' ').unwrap_or(rest);
		let start = line.len() - value.len();
		Some(start..start + value.len())
	}

	/// Append one `data:` payload to the reusable event buffer,
	/// joining successive payloads with `\n` in place (the former
	/// per-line `String` push plus per-event `join` allocations).
	/// An event whose joined payload grows past
	/// `MAX_SSE_ACCUMULATED_BYTES` is a protocol error instead of
	/// buffering without bound until dispatch.
	fn push_event_data(
		event_data: &mut String,
		event_started: &mut bool,
		value: &str,
	) -> Result<()> {
		let added = value.len().saturating_add(usize::from(*event_started));
		if event_data.len().saturating_add(added) > MAX_SSE_ACCUMULATED_BYTES {
			return Err(ApiError::new(
				ErrorCode::Protocol,
				format!("router SSE event exceeded {MAX_SSE_ACCUMULATED_BYTES} bytes"),
			));
		}
		if *event_started {
			event_data.push('\n');
		}
		event_data.push_str(value);
		*event_started = true;
		Ok(())
	}

	/// Parse the framed `data:` lines of one event (OMP
	/// `utils/stream.ts:340-365`), then clear the reusable buffer
	/// for the next event.
	fn dispatch_event(
		event_data: &mut String,
		event_started: &mut bool,
	) -> Option<Result<StreamChunk>> {
		if !*event_started {
			return None;
		}
		*event_started = false;
		let result = parse_sse_data(event_data);
		event_data.clear();
		result
	}

	/// What one complete buffered line does, computed from a slice
	/// of the buffer before any mutation so no line copy is needed.
	enum LineAction {
		Blank,
		Data(std::ops::Range<usize>),
		Ignore,
		InvalidUtf8,
	}

	/// What the unterminated EOF tail does; owned outcomes only
	/// escape the borrow of the tail slice.
	enum TailAction {
		Ignore,
		InvalidUtf8,
		Data(std::ops::Range<usize>),
		Json(Result<StreamChunk>),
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
			json_mode: false,
			event_data: String::new(),
			event_started: false,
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

				if st.json_mode {
					match st.body.next().await {
						Some(Ok(bytes)) => {
							let bytes = bytes.as_ref();
							if st.buf.len().saturating_add(bytes.len()) > MAX_SSE_ACCUMULATED_BYTES {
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
							st.buf.extend_from_slice(bytes);
							continue;
						},
						Some(Err(err)) => {
							st.done = true;
							return Some((Err(err), st));
						},
						None => {
							match parse_completion_json(&st.buf) {
								Ok(chunk) => {
									record_terminal(
										&chunk,
										&mut st.stop_reason,
										&mut st.finish_reason,
										&mut st.error_message,
									);
									st.buf.clear();
									st.pending.push_back(chunk);
								},
								Err(err) => {
									st.done = true;
									return Some((Err(with_json_body_detail(err, &st.buf)), st));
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
						// Adopt the reusable buffer as the JSON body in
						// place: drop only the consumed prefix before it,
						// no copy of the body.
						if st.buf.len() - line_start > MAX_SSE_ACCUMULATED_BYTES {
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
						st.buf.drain(..line_start);
						st.start = 0;
						st.seen_line = true;
						st.json_mode = true;
						continue;
					}
					// Slice the line in place (no per-line copy). UTF-8 is
					// validated only once the terminating `\n` (ASCII)
					// has arrived, so a multi-byte character split across
					// transport chunks is reassembled in `buf` first;
					// invalid UTF-8 stays a protocol error, as before
					// (never lossy).
					let (action, non_whitespace) = {
						let line_bytes = &st.buf[line_start..line_end];
						let non_whitespace = line_bytes.iter().any(|byte| !byte.is_ascii_whitespace());
						let action = match std::str::from_utf8(line_bytes) {
							Err(_) => LineAction::InvalidUtf8,
							Ok(text) => {
								let content = text.strip_suffix('\r').unwrap_or(text);
								if content.trim().is_empty() {
									LineAction::Blank
								} else if let Some(range) = data_value_range(content) {
									LineAction::Data(line_start + range.start..line_start + range.end)
								} else {
									LineAction::Ignore
								}
							},
						};
						(action, non_whitespace)
					};
					if matches!(action, LineAction::InvalidUtf8) {
						st.done = true;
						return Some((
							Err(ApiError::new(ErrorCode::Protocol, "router SSE line is not UTF-8")),
							st,
						));
					}
					if non_whitespace {
						st.seen_line = true;
					}
					st.start = line_end + 1;
					match action {
						LineAction::Blank => {
							match dispatch_event(&mut st.event_data, &mut st.event_started) {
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
						},
						LineAction::Data(range) => {
							// `range` lies inside the line validated above,
							// at char boundaries derived from `&str`
							// suffixes, so re-slicing cannot fail.
							let value =
								std::str::from_utf8(&st.buf[range]).expect("data range validated above");
							if let Err(err) =
								push_event_data(&mut st.event_data, &mut st.event_started, value)
							{
								st.done = true;
								return Some((Err(err), st));
							}
						},
						LineAction::Ignore | LineAction::InvalidUtf8 => {},
					}
					// Buffer consumed exactly to its end: clear only after
					// the match above sliced any pending range from it.
					if st.start == st.buf.len() {
						st.buf.clear();
						st.start = 0;
					}
					// Any other field line (`event:`/`id:`/`retry:`/unknown)
					// is framing metadata and is ignored.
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
							// Slice the tail in place (no copy); only owned
							// outcomes escape its borrow. UTF-8 validation
							// stays a strict protocol error, as before.
							let tail_start = st.start;
							let tail_action = {
								let tail = &st.buf[tail_start..];
								if !st.seen_line && line_looks_like_json(tail) {
									TailAction::Json(match parse_completion_json(tail) {
										Ok(chunk) => Ok(chunk),
										Err(err) => Err(with_json_body_detail(err, tail)),
									})
								} else {
									match std::str::from_utf8(tail) {
										Err(_) => TailAction::InvalidUtf8,
										Ok(text) => {
											let content = text.strip_suffix('\r').unwrap_or(text);
											match data_value_range(content) {
												Some(range) => TailAction::Data(
													tail_start + range.start..tail_start + range.end,
												),
												None => TailAction::Ignore,
											}
										},
									}
								}
							};
							match tail_action {
								TailAction::Json(Ok(chunk)) => {
									record_terminal(
										&chunk,
										&mut st.stop_reason,
										&mut st.finish_reason,
										&mut st.error_message,
									);
									tail_done = chunk.is_done;
									st.pending.push_back(chunk);
								},
								TailAction::Json(Err(error)) => return Some((Err(error), st)),
								TailAction::Data(range) => {
									let value = std::str::from_utf8(&st.buf[range])
										.expect("data range validated above");
									if let Err(err) =
										push_event_data(&mut st.event_data, &mut st.event_started, value)
									{
										st.done = true;
										return Some((Err(err), st));
									}
								},
								TailAction::InvalidUtf8 => {
									return Some((
										Err(ApiError::new(
											ErrorCode::Protocol,
											"router SSE line is not UTF-8",
										)),
										st,
									));
								},
								TailAction::Ignore => {},
							}
							st.buf.clear();
							st.start = 0;
						}
						// Dispatch any event still framed at EOF (the stream
						// ended without its blank line).
						match dispatch_event(&mut st.event_data, &mut st.event_started) {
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

#[cfg(test)]
mod parser_tests {
	use super::*;

	fn chunk(data: &str) -> StreamChunk {
		parse_sse_data(data).expect("frame").expect("chunk")
	}

	fn frame_error(data: &str) -> String {
		parse_sse_data(data)
			.expect("frame")
			.expect_err("error")
			.message
	}

	#[tokio::test]
	async fn sse_stream_rejects_event_exceeding_accumulated_bytes() {
		// Continuous `data:` lines with no blank line are joined into
		// one event; growth past `MAX_SSE_ACCUMULATED_BYTES` must be a
		// protocol error instead of unbounded buffering until dispatch.
		let line = format!("data: {}\n", "a".repeat(1024));
		let body = line
			.repeat(MAX_SSE_ACCUMULATED_BYTES / 1024 + 2)
			.into_bytes();
		let mut stream = sse_stream(futures::stream::iter(vec![Ok::<_, ApiError>(body)]));
		let err = futures::StreamExt::next(&mut stream)
			.await
			.expect("first item")
			.expect_err("oversized event must fail");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("SSE event exceeded"), "unexpected: {}", err.message);
		assert!(
			futures::StreamExt::next(&mut stream).await.is_none(),
			"stream must stop after the error"
		);
	}

	#[test]
	fn content_and_tool_calls_mix() {
		let parsed = chunk(
			r#"{"choices":[{"delta":{"content":"hi ","reasoning_content":"think","tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"{\"path\":"}}]}}]}"#,
		);
		assert_eq!(parsed.content.as_deref(), Some("hi "));
		assert_eq!(parsed.reasoning.as_deref(), Some("think"));
		let delta = &parsed.tool_call_deltas[0];
		assert_eq!(delta.name.as_deref(), Some("read"));
		assert_eq!(delta.arguments_delta.as_deref(), Some("{\"path\":"));
	}

	#[test]
	fn object_form_arguments_and_call_level_fallback() {
		let parsed = chunk(
			r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"write","arguments":{"path":"a","nested":{"x":1}}}},{"index":1,"id":"c2","name":"bash","arguments":{"command":"ls"}}]}}]}"#,
		);
		assert_eq!(
			parsed.tool_call_deltas[0].arguments_object,
			Some(json!({"path": "a", "nested": {"x": 1}}))
		);
		assert_eq!(parsed.tool_call_deltas[1].arguments_object, Some(json!({"command": "ls"})));
		// Empty string-form function arguments fall back to call-level.
		let parsed = chunk(
			r#"{"choices":[{"delta":{"tool_calls":[{"id":"c1","function":{"name":"read","arguments":""},"arguments":"{}"}]}}]}"#,
		);
		assert_eq!(parsed.tool_call_deltas[0].arguments_delta.as_deref(), Some("{}"));
	}

	#[test]
	fn lenient_content_shapes() {
		// Numeric content is dropped, not an error; the tool call survives.
		let parsed = chunk(
			r#"{"choices":[{"delta":{"content":42,"tool_calls":[{"index":0,"id":"c1","function":{"name":"read","arguments":"{}"}}]}}]}"#,
		);
		assert_eq!(parsed.content, None);
		assert_eq!(parsed.tool_call_deltas.len(), 1);
		// Object-form text is trimmed; numeric reasoning folds to None.
		let parsed = chunk(r#"{"choices":[{"delta":{"content":{"text":" part "},"reasoning":7}}]}"#);
		assert_eq!(parsed.content.as_deref(), Some("part"));
		assert_eq!(parsed.reasoning, None);
		// Array-of-parts content joins in order.
		let parsed = chunk(
			r#"{"choices":[{"delta":{"content":[{"type":"text","text":"hi "},{"type":"text","text":"there"}]}}]}"#,
		);
		assert_eq!(parsed.content.as_deref(), Some("hi there"));
	}

	#[test]
	fn missing_delta_and_finish_reason_chunks() {
		assert_eq!(
			chunk(r#"{"choices":[{"finish_reason":"stop"}]}"#).stop_reason,
			Some(StopReason::Stop)
		);
		assert_eq!(
			chunk(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#).stop_reason,
			Some(StopReason::ToolUse)
		);
		assert_eq!(
			chunk(r#"{"choices":[{"delta":null,"message":null,"finish_reason":"length"}]}"#)
				.stop_reason,
			Some(StopReason::Length)
		);
		// Empty-string finish folds to the unknown-reason error branch.
		assert_eq!(
			chunk(r#"{"choices":[{"delta":{},"finish_reason":""}]}"#).stop_reason,
			Some(StopReason::Error)
		);
		// Non-string finish folds like `as_str`: no reason.
		assert_eq!(
			chunk(r#"{"choices":[{"delta":{"content":"x"},"finish_reason":3}]}"#).stop_reason,
			None
		);
	}

	#[test]
	fn timing_only_trailing_frames_are_not_dropped() {
		let timings_chunk = chunk(r#"{"timings":{"predicted_ms":250}}"#);
		assert_eq!(timings_chunk.native_generation_ms, Some(250));
		assert!(timings_chunk.usage.is_none());
		assert!(timings_chunk.content.is_none());

		let eval_duration_chunk = chunk(r#"{"eval_duration":2000000}"#);
		assert_eq!(eval_duration_chunk.native_generation_ms, Some(2));
	}

	#[test]
	fn usage_only_null_choices_and_skipped_frames() {
		assert!(
			chunk(r#"{"usage":{"prompt_tokens":3,"completion_tokens":2}}"#)
				.usage
				.is_some()
		);
		assert!(
			chunk(r#"{"choices":null,"usage":{"prompt_tokens":3,"completion_tokens":2}}"#)
				.usage
				.is_some()
		);
		assert!(
			chunk(r#"{"choices":null,"usage":{"total_tokens":3}}"#)
				.usage
				.is_none()
		);
		assert!(parse_sse_data("{}").is_none(), "empty ping is skipped");
		assert!(parse_sse_data(r#"{"unexpected":true}"#).is_none(), "unknown frame is skipped");
		let parsed = chunk(r#"{"choices":[]}"#);
		assert_eq!(parsed.content, None);
		assert!(parsed.usage.is_none());
	}

	#[test]
	fn embedded_error_frames() {
		assert!(
			frame_error(r#"{"error":{"message":"boom","type":"server_error"}}"#).contains("boom")
		);
		// Error plus choices: content parses, error rides along.
		let parsed = chunk(r#"{"error":{"message":"boom"},"choices":[{"delta":{"content":"hi"}}]}"#);
		assert_eq!(parsed.content.as_deref(), Some("hi"));
		assert!(parsed.embedded_error.is_some());
		assert!(frame_error(r#"{"type":"error","message":"bad","code":500}"#).contains("bad"));
	}

	#[test]
	fn embedded_errors_classify_context_overflow() {
		let error = parse_sse_data(
			r#"{"error":{"message":"This model's maximum context length is 128000 tokens","type":"invalid_request_error","code":"context_length_exceeded"}}"#,
		)
		.expect("frame")
		.expect_err("error");
		assert_eq!(error.code, ErrorCode::ContextOverflow);
		let error = parse_sse_data(r#"{"type":"error","message":"maximum prompt length exceeded"}"#)
			.expect("frame")
			.expect_err("error");
		assert_eq!(error.code, ErrorCode::ContextOverflow);
		// 413 without explicit token/context words stays non-overflow.
		let error = parse_sse_data(
			r#"{"error":{"message":"input is too long for requested model","code":"413"}}"#,
		)
		.expect("frame")
		.expect_err("error");
		assert_ne!(error.code, ErrorCode::ContextOverflow);
		// 413 with token evidence is overflow.
		let error = parse_sse_data(
			r#"{"error":{"message":"maximum context length is 128000 tokens","code":"413"}}"#,
		)
		.expect("frame")
		.expect_err("error");
		assert_eq!(error.code, ErrorCode::ContextOverflow);
		let error = parse_completion_json(
			br#"{"error":{"message":"maximum context length is 128000 tokens"}}"#,
		)
		.expect_err("error");
		assert_eq!(error.code, ErrorCode::ContextOverflow);
		let error = parse_completion_json(br#"{"message":"input is too long for requested model"}"#)
			.expect_err("error");
		assert_eq!(error.code, ErrorCode::ContextOverflow);
	}

	#[test]
	fn structural_frames_keep_exact_errors() {
		// Non-object choice after the primary is never inspected.
		assert_eq!(
			chunk(r#"{"choices":[{"index":0,"delta":{"content":"hi"}},7]}"#)
				.content
				.as_deref(),
			Some("hi")
		);
		assert_eq!(frame_error(r#"[{"delta":1}]"#), "router SSE frame must be a JSON object");
		assert_eq!(
			frame_error(r#"{"choices":[{"delta":1}]}"#),
			"router choice delta must be a JSON object"
		);
		assert_eq!(
			frame_error(r#"{"choices":[{"delta":{"tool_calls":{}}}]}"#),
			"router tool_calls must be an array"
		);
		assert_eq!(
			frame_error(r#"{"choices":[{"delta":{"tool_calls":[{"function":1}]}}]}"#),
			"router tool call function must be a JSON object"
		);
		assert_eq!(frame_error(r#"{"choices":7}"#), "router SSE choices must be an array");
		assert_eq!(frame_error("[]"), "router SSE frame must be a JSON object");
		assert_eq!(frame_error("{not json}"), "invalid router SSE JSON frame");
	}

	#[test]
	fn non_streaming_completion() {
		let chunk = parse_completion_json(
			br#"{"choices":[{"index":0,"message":{"role":"assistant","content":"answer","reasoning_text":"think"},"finish_reason":"stop"}],"usage":{"prompt_tokens":11,"completion_tokens":7}}"#,
		)
		.expect("chunk");
		assert_eq!(chunk.content.as_deref(), Some("answer"));
		assert_eq!(chunk.reasoning.as_deref(), Some("think"));
		assert!(chunk.is_done);
		assert!(chunk.usage.is_some());
		let chunk = parse_completion_json(
			br#"{"choices":[{"message":{"content":[{"text":"a"}],"tool_calls":[{"id":"c1","function":{"name":"read","arguments":{"p":1}},"extra_content":{"google":{"thought_signature":"sig-9"}}}]},"finish_reason":"tool_calls"}]}"#,
		)
		.expect("chunk");
		assert_eq!(chunk.content.as_deref(), Some("a"));
		assert_eq!(chunk.tool_call_deltas[0].arguments_object, Some(json!({"p": 1})));
		assert_eq!(chunk.tool_call_deltas[0].thought_signature.as_deref(), Some("sig-9"));
		assert_eq!(
			parse_completion_json(br#"{"choices":null}"#)
				.expect_err("error")
				.message,
			"router choices must be an array"
		);
		assert_eq!(
			parse_completion_json(br#"{"choices":[]}"#)
				.expect_err("error")
				.message,
			"router returned a completion without choices"
		);
		assert_eq!(
			parse_completion_json(br#"{"message":"upstream error"}"#)
				.expect_err("error")
				.message,
			"provider error: upstream error"
		);
		assert!(
			parse_completion_json(br#"{"error":{"message":"boom"}}"#)
				.expect_err("error")
				.message
				.contains("boom")
		);
		// Numeric message content is dropped, not an error.
		let chunk = parse_completion_json(
			br#"{"choices":[{"message":{"content":9},"finish_reason":"stop"}]}"#,
		)
		.expect("chunk");
		assert_eq!(chunk.content, None);
		assert!(chunk.is_done);
	}
}
