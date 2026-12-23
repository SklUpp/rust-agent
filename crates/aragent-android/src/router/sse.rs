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
#[derive(Debug, Clone)]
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
	/// In-band provider error carried by a frame that also carried
	/// choices/usage. The accumulator applies the frame's
	/// content/usage/tool deltas first (OMP
	/// `openai-completions.ts:1159+` processes the delta before the
	/// error throw at `:1395+`) and only then raises this.
	pub embedded_error: Option<ApiError>,
}

/// Incremental delta for a tool call.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolCallDelta {
	/// Explicit provider `tool_calls[].index`, when present.
	pub index: Option<usize>,
	/// Array offset for a multi-entry `tool_calls` delta whose entries omit
	/// `index`, so sibling calls stay isolated.
	pub fallback_index: Option<usize>,
	pub id: Option<String>,
	pub name: Option<String>,
	/// String-form argument fragment (OpenAI contract), concatenated by
	/// the accumulator exactly as streamed.
	pub arguments_delta: Option<String>,
	/// Non-string argument fragment (MiniMax-style hosts stream a formed
	/// JSON value instead of a string fragment). Mutually exclusive with
	/// `arguments_delta` per slot: object fragments deep-merge in the
	/// accumulator (OMP `openai-completions.ts:1282-1305`), mixing the
	/// two modes on one slot is a protocol error.
	pub arguments_object: Option<Value>,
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

/// One usage counter as `u64`. Providers encode counts as `4096.0` on
/// some wires (OMP F6): integral floats (and numeric strings carrying
/// either form) count; fractional, negative or non-finite values do not.
fn integral_count(value: &Value) -> Option<u64> {
	fn from_f64(value: f64) -> Option<u64> {
		(value.is_finite() && value >= 0.0 && value.fract() == 0.0 && value < 18_446_744_073_709_551_616.0)
			.then(|| value as u64)
	}
	match value {
		Value::Number(number) => number.as_u64().or_else(|| number.as_f64().and_then(from_f64)),
		Value::String(text) => {
			let text = text.trim();
			text.parse::<u64>().ok().or_else(|| text.parse::<f64>().ok().and_then(from_f64))
		},
		_ => None,
	}
}

fn usage_count(object: &Map<String, Value>, key: &str) -> Option<u64> {
	object.get(key).and_then(integral_count)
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
/// Attach already-accumulated usage to a stream error's `details` as
/// typed `{"usage": {...}}` JSON so the engine can journal billed
/// tokens from a failed attempt instead of discarding them. Existing
/// object details are preserved (only `body` is sanitized downstream);
/// a prior `usage` key is replaced by the latest snapshot.
pub(crate) fn attach_usage_to_error(mut error: ApiError, usage: Option<&ModelUsage>) -> ApiError {
	let Some(usage) = usage.filter(|usage| has_usage(usage)) else {
		return error;
	};
	let Ok(value) = serde_json::to_value(usage) else {
		return error;
	};
	let details = match error.details.take() {
		Some(Value::Object(mut map)) => {
			map.insert("usage".to_string(), value);
			Value::Object(map)
		},
		Some(other) => json!({ "context": other, "usage": value }),
		None => json!({ "usage": value }),
	};
	error.details = Some(details);
	error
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
	// input+cache describe the full prompt exactly once. Faithful port of
	// legacy `normalize_usage` (crates/pi-agent/src/provider.rs:1072-1129)
	// and OMP `calculateOpenAIUsageAccounting` + `firstPositiveNumber`
	// (openai-shared.ts:434-449, openai-completions.ts:166-171,1833-1845):
	// OpenAI-style `prompt_tokens` already includes cache reads/writes:
	// subtract the detail counters. DeepSeek-style hit/miss pairs subtract
	// only the hit (the miss is already the uncached remainder). A
	// miss-only report counts the miss as the write. Anthropic-style
	// `input_tokens` excludes caches and is kept as-is.
	let prompt_tokens = usage_count(usage, "prompt_tokens");
	// firstPositiveNumber chain: an explicit zero in an early spelling
	// must not shadow a positive count in a later spelling. Presence is
	// still preserved when every spelling reports zero.
	let cache_read_candidates = [
		usage_count(usage, "cached_tokens"),
		usage_count(usage, "prompt_cache_hit_tokens"),
		nested_usage_count(usage, "prompt_tokens_details", "cached_tokens"),
		nested_usage_count(usage, "input_tokens_details", "cached_tokens"),
		usage_count(usage, "cachedContentTokenCount"),
		usage_count(usage, "cache_read_input_tokens"),
		usage_count(usage, "cache_read_tokens"),
	];
	let cache_read_tokens = cache_read_candidates
		.iter()
		.copied()
		.flatten()
		.find(|value| *value > 0)
		.or_else(|| cache_read_candidates.iter().copied().flatten().next());
	let write_detail = nested_usage_count(usage, "prompt_tokens_details", "cache_write_tokens")
		.or_else(|| nested_usage_count(usage, "input_tokens_details", "cache_write_tokens"));
	let cache_write_top =
		usage_count_any(usage, &["cache_creation_input_tokens", "cache_write_tokens"]);
	let deepseek_miss = usage_count(usage, "prompt_cache_miss_tokens");
	// OMP `isDeepSeekUsage`: hit+miss both reported, no explicit write
	// counter (detail or top-level) defined, and a positive miss.
	let deepseek_style = usage_count(usage, "prompt_cache_hit_tokens").is_some()
		&& deepseek_miss.is_some_and(|miss| miss > 0)
		&& write_detail.is_none()
		&& cache_write_top.is_none();
	let cache_write_tokens = if deepseek_style {
		None
	} else {
		// OMP `cacheWriteOpenRouter ?? cacheWriteDeepSeek`, with a zero
		// detail count treated as absent so it cannot block the
		// top-level fallback (and a miss-only report still lands here).
		[write_detail, cache_write_top, deepseek_miss]
			.into_iter()
			.flatten()
			.find(|value| *value > 0)
			.or_else(|| write_detail.or(cache_write_top).or(deepseek_miss))
	};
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
	if let Some(ms) = ["retry_after_ms", "retryAfterMs"].into_iter().find_map(|key| object.get(key)).and_then(integral_count) {
		return Some(ms);
	}
	let seconds = ["retry_after", "retryAfter"].into_iter().find_map(|key| object.get(key)).and_then(|value| match value {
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
fn embedded_error_code(object: &Map<String, Value>) -> ErrorCode {
	let tokens: Vec<String> = ["type", "code", "status", "status_code", "kind"]
		.into_iter()
		.filter_map(|key| object.get(key))
		.filter_map(|value| match value {
			Value::String(text) => Some(text.trim().to_ascii_lowercase()),
			Value::Number(number) => Some(number.to_string()),
			_ => None,
		})
		.collect();
	for token in &tokens {
		if token == "429" || token.contains("rate_limit") || token.contains("ratelimit") || token.contains("too_many") {
			return ErrorCode::RateLimited;
		}
		if matches!(token.as_str(), "408" | "504") || token.contains("timeout") || token.contains("timed_out") {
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
		let mut api_error = ApiError::new(embedded_error_code(error.as_object().unwrap_or(object)), message);
		api_error.retry_after_ms = embedded_retry_after_ms(error);
		return Some(api_error);
	}
	let error_type = object
		.get("type")
		.and_then(Value::as_str)
		.is_some_and(|kind| kind.eq_ignore_ascii_case("error"));
	if error_type && !object.contains_key("choices") {
		let mut api_error = ApiError::new(embedded_error_code(object), describe_error_object(object));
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
		deltas.push(ToolCallDelta { index, fallback_index, id, name, arguments_delta, arguments_object });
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
	let recognized =
		object.contains_key("choices") || object.get("usage").is_some_and(Value::is_object);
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
				chunk.usage = parse_usage(object.get("usage"))
					.or_else(|| parse_usage(choice.get("usage")));
				chunk
			},
			Err(error) => return Some(Err(error)),
		},
		Ok(None) => {
			let mut chunk = empty_chunk(false);
			chunk.usage = parse_usage(object.get("usage"));
			chunk
		},
		Err(error) => return Some(Err(error)),
	};
	chunk.embedded_error = embedded;
	Some(Ok(chunk))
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
	trimmed.strip_prefix("data:").and_then(|data| parse_sse_data(data.trim()))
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
	chunk.usage = parse_usage(object.get("usage")).or_else(|| parse_usage(choice.get("usage")));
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
		/// `data:` payloads of the event currently being framed; joined
		/// with `\n` and dispatched on the blank line (OMP
		/// `utils/stream.ts:340-365`).
		event_data: Vec<String>,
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
			embedded_error: None,
		}
	}

	/// Payload of one `data:` line (one optional leading space is
	/// framing, not payload), or `None` for any other field line.
	fn data_value(line: &str) -> Option<String> {
		let rest = line.trim_start().strip_prefix("data:")?;
		Some(rest.strip_prefix(' ').unwrap_or(rest).to_string())
	}

	/// Join the framed `data:` lines of one event with `\n` and parse
	/// the dispatched payload (OMP `utils/stream.ts:340-365`).
	fn dispatch_event(event_data: &mut Vec<String>) -> Option<Result<StreamChunk>> {
		if event_data.is_empty() {
			return None;
		}
		let data = event_data.join("\n");
		event_data.clear();
		parse_sse_data(&data)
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
			event_data: Vec::new(),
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
					let line_bytes = st.buf[line_start..line_end].to_vec();
					let line_text = match std::str::from_utf8(&line_bytes) {
						Ok(text) => text.to_string(),
						Err(_) => {
							st.done = true;
							return Some((
								Err(ApiError::new(
									ErrorCode::Protocol,
									"router SSE line is not UTF-8",
								)),
								st,
							));
						},
					};
					if line_bytes.iter().any(|byte| !byte.is_ascii_whitespace()) {
						st.seen_line = true;
					}
					st.start = line_end + 1;
					if st.start == st.buf.len() {
						st.buf.clear();
						st.start = 0;
					}
					let content = line_text.strip_suffix('\r').unwrap_or(&line_text);
					if content.trim().is_empty() {
						// Blank line dispatches the framed event.
						match dispatch_event(&mut st.event_data) {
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
					} else if let Some(value) = data_value(content) {
						st.event_data.push(value);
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
							let tail = st.buf[st.start..].to_vec();
							if !st.seen_line && line_looks_like_json(&tail) {
								match parse_completion_json(&tail) {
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
										let error = with_json_body_detail(err, &tail);
										return Some((Err(error), st));
									},
								}
							} else {
								match std::str::from_utf8(&tail) {
									Err(_) => {
										return Some((
											Err(ApiError::new(
												ErrorCode::Protocol,
												"router SSE line is not UTF-8",
											)),
											st,
										));
									},
									Ok(text) => {
										let content = text.strip_suffix('\r').unwrap_or(text);
										if let Some(value) = data_value(content) {
											st.event_data.push(value);
										}
									},
								}
							}
							st.buf.clear();
							st.start = 0;
						}
						// Dispatch any event still framed at EOF (the stream
						// ended without its blank line).
						match dispatch_event(&mut st.event_data) {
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

#[derive(Debug, Default)]
struct ToolCallAccumulator {
	stream_index: Option<usize>,
	fallback_index: Option<usize>,
	id: String,
	name: String,
	arguments: String,
	/// Deep-merged object-form argument fragments (OMP
	/// `openai-completions.ts:389+` `mergeStreamingArgumentObjects`):
	/// serialized once by `finish()`, never re-concatenated per chunk.
	object_args: Option<Value>,
	/// True once a string-form fragment landed on this slot; mixing
	/// string fragments with object fragments on one slot is Protocol.
	has_string_args: bool,
	/// Identity bytes already charged against the accumulated-size cap,
	/// so repeated id/name deltas for one slot are charged once, not
	/// once per delta.
	charged_id: usize,
	charged_name: usize,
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
	if call.name.trim().is_empty() {
		return false;
	}
	if let Some(object_args) = &call.object_args {
		return object_args.is_object();
	}
	!call.arguments.trim().is_empty() && serde_json::from_str::<Value>(&call.arguments).is_ok()
}

/// Deep-merge one object-form argument fragment into the accumulated
/// value: nested objects merge by key, later keys win (OMP
/// `openai-completions.ts:389+`).
fn merge_argument_objects(accumulated: &mut Value, fragment: Value) {
	match (accumulated, fragment) {
		(Value::Object(target), Value::Object(source)) => {
			for (key, value) in source {
				match target.get_mut(&key) {
					Some(existing) => merge_argument_objects(existing, value),
					None => {
						target.insert(key, value);
					},
				}
			}
		},
		(target, source) => {
			*target = source;
		},
	}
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
	done_seen: bool,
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
				let current_args_complete = complete_tool_call(call);
				(name_conflict, current_args_complete)
			};
			if name_conflict && current_args_complete && (delta.arguments_delta.is_some() || delta.arguments_object.is_some()) {
				return self.new_slot(None, None);
			}
			return slot;
		}
		self.new_slot(None, None)
	}

	/// Apply one tool-call delta; returns the slot and the bytes to
	/// charge against the accumulated cap (identity growth since the
	/// last charge for this slot — repeated id/name deltas charge
	/// nothing further — plus this fragment).
	fn push_tool_delta(&mut self, delta: ToolCallDelta) -> Result<(usize, usize)> {
		let slot = self.resolve_tool_slot(&delta);
		let mut charged = 0usize;
		{
			let entry = &mut self.tool_calls[slot];
			if delta.arguments_object.is_some() && entry.has_string_args {
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"tool call arguments mix string and object fragments",
				));
			}
			if delta.arguments_delta.as_deref().is_some_and(|text| !text.is_empty())
				&& entry.object_args.is_some()
			{
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"tool call arguments mix string and object fragments",
				));
			}
			merge_identity(&mut entry.id, delta.id.as_deref());
			merge_identity(&mut entry.name, delta.name.as_deref());
			charged += entry.id.len().saturating_sub(entry.charged_id);
			entry.charged_id = entry.id.len();
			charged += entry.name.len().saturating_sub(entry.charged_name);
			entry.charged_name = entry.name.len();
			if let Some(arguments) = delta.arguments_delta.as_ref().filter(|text| !text.is_empty()) {
				entry.has_string_args = true;
				entry.arguments.push_str(arguments);
				charged += arguments.len();
			}
			if let Some(fragment) = delta.arguments_object.clone() {
				charged += fragment.to_string().len();
				match &mut entry.object_args {
					Some(accumulated) => merge_argument_objects(accumulated, fragment),
					None => entry.object_args = Some(fragment),
				}
			}
		}
		self.last_slot = Some(slot);
		Ok((slot, charged))
	}

	/// Whether any chunk carried a `finish_reason` (drives the router's
	/// post-finish grace window in `consume_stream_chunks`).
	pub(crate) fn finish_reason_seen(&self) -> bool {
		self.finish_reason.is_some()
	}
	pub(crate) fn usage_snapshot(&self) -> Option<ModelUsage> {
		self.usage.clone()
	}


	/// Fold one parsed chunk into the accumulated response.
	///
	/// Content, reasoning, usage and tool deltas of the chunk are
	/// applied first — including live delta emission — and only then is
	/// a deferred error raised (embedded provider error, or an
	/// error-valued `finish_reason`): the final delta of an error frame
	/// must not be dropped (OMP `openai-completions.ts:1159+` processes
	/// the delta before throwing at `:1395+`). `finish_reason="error"`
	/// (and the capacity wording `insufficient_system_resource`) maps to
	/// retryable `Unavailable`; other error reasons stay `Protocol`.
	pub(crate) fn push(&mut self, chunk: StreamChunk, on_delta: &DeltaCallback) -> Result<()> {
		let StreamChunk {
			content,
			reasoning,
			refusal,
			tool_call_deltas,
			usage,
			is_done,
			stop_reason,
			finish_reason,
			error_message,
			embedded_error,
		} = chunk;
		if let Some(reason) = finish_reason {
			self.finish_reason = Some(reason);
		}
		if is_done {
			self.done_seen = true;
		}
		let finish_is_unavailable = self.finish_reason.as_deref().is_some_and(|reason| {
			reason.eq_ignore_ascii_case("error")
				|| reason.eq_ignore_ascii_case("insufficient_system_resource")
		});
		let mut deferred_error = embedded_error;
		if deferred_error.is_none()
			&& let Some(message) = error_message
		{
			let code = if finish_is_unavailable {
				ErrorCode::Unavailable
			} else {
				ErrorCode::Protocol
			};
			let mut error = ApiError::new(code, message);
			error.details = Some(json!({
				"finish_reason": self.finish_reason.as_deref().map(safe_reason_detail),
			}));
			deferred_error = Some(error);
		}
		if deferred_error.is_none() && stop_reason == Some(StopReason::Error) {
			let code = if finish_is_unavailable {
				ErrorCode::Unavailable
			} else {
				ErrorCode::Protocol
			};
			let mut error = ApiError::new(code, "router stream reported an error finish_reason");
			error.details = Some(json!({
				"finish_reason": self.finish_reason.as_deref().map(safe_reason_detail),
			}));
			deferred_error = Some(error);
		}
		if let Some(usage) = usage
			&& has_usage(&usage)
		{
			self.usage = Some(usage);
		}
		if let Some(reasoning) = reasoning
			&& !reasoning.is_empty()
		{
			// Cumulative hosts resend the growing reasoning text each
			// chunk: when the incoming text has everything accumulated
			// so far as a prefix it replaces the accumulation (only the
			// new suffix is emitted/charged); otherwise it is a plain
			// delta and appends (OMP `openai-completions.ts:980-1002`
			// `appendThinkingDelta` cumulative handling).
			let suffix: String = if !self.reasoning.is_empty() && reasoning.starts_with(self.reasoning.as_str()) {
				let suffix = reasoning[self.reasoning.len()..].to_string();
				self.reasoning = reasoning;
				suffix
			} else {
				self.reasoning.push_str(&reasoning);
				reasoning
			};
			if !suffix.is_empty() {
				self.add_accumulated(suffix.len())?;
				self.had_reasoning = true;
				on_delta(ModelDelta::Reasoning(suffix));
			}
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
			// Capture the raw fragment before the merge consumes the
			// delta, then surface the *resolved* slot identity so
			// consumers can key the ephemeral preview without
			// re-implementing slot resolution. Object-form fragments
			// emit no per-chunk preview text (concatenating their JSON
			// would be invalid); `finish()` serializes the merged
			// object once (OMP `openai-completions.ts:858-876`).
			let arguments_delta = delta.arguments_delta.clone().unwrap_or_default();
			let has_object_fragment = delta.arguments_object.is_some();
			let (slot, charged) = self.push_tool_delta(delta)?;
			self.add_accumulated(charged)?;
			let (id, name) = {
				let entry = &self.tool_calls[slot];
				(
					(!entry.id.is_empty()).then(|| entry.id.clone()),
					(!entry.name.is_empty()).then(|| entry.name.clone()),
				)
			};
			if (!arguments_delta.is_empty() && !has_object_fragment) || id.is_some() {
				on_delta(ModelDelta::ToolArguments { slot, id, name, arguments_delta });
			}
		}
		match deferred_error {
			Some(error) => Err(attach_usage_to_error(error, self.usage.as_ref())),
			None => Ok(()),
		}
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
			// Object fragments were deep-merged as fragments arrived;
			// the merged value is authoritative here (serialized once,
			// never re-parsed from a concatenation).
			let mut arguments: Value = if let Some(object_args) = accumulator.object_args.take() {
				object_args
			} else if accumulator.arguments.trim().is_empty() {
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
			// `[DONE]` without any `finish_reason` finalizes as a stop
			// (OMP `openai-completions.ts:1355-1368` maps a null reason
			// to stop): an empty/reasoning-only body then flows to the
			// engine's empty-stop handling instead of dying here as a
			// non-retryable Protocol error.
			let benign_done = self.done_seen && self.finish_reason.is_none();
			let benign_stop = benign_done
				|| self.finish_reason.as_deref().is_some_and(|reason| {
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
			return Err(ApiError {
				code: ErrorCode::Protocol,
				message,
				details: Some(details),
				retry_after_ms: None,
			});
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
	fn parse_ignores_unknown_fields_and_rejects_malformed_json() {
		// Unknown field lines are framing metadata, not payload (OMP
		// `utils/stream.ts:340-365` ignores them).
		assert!(parse_sse_line("garbage").is_none());
		assert!(parse_sse_line("x-keepalive: 1").is_none());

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
	fn parse_skips_choice_less_non_usage_frames_and_accepts_usage_or_choices_frames() {
		// `{}` pings and other choice-less, usage-less frames are
		// skipped, not protocol errors (OMP
		// `openai-completions.ts:1120-1133`).
		for line in [
			r#"data: {}"#,
			r#"data: {"message":"upstream error"}"#,
			r#"data: {"unexpected":true}"#,
			r#"data: {"id":"chatcmpl-1","object":"chat.completion.chunk"}"#,
		] {
			assert!(parse_sse_line(line).is_none(), "frame must be skipped: {line}");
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
		assert_eq!(chunk.tool_call_deltas[0].arguments_delta, None);
		assert_eq!(chunk.tool_call_deltas[0].arguments_object, Some(json!({"command": "ls"})));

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
	fn parse_handles_string_error_and_skips_message_payloads() {
		let err = parse_sse_line(r#"data: {"error":"boom"}"#)
			.expect("some")
			.expect_err("string error");
		assert_eq!(err.code, ErrorCode::Protocol);
		assert!(err.message.contains("boom"));

		// A bare `message` object with no choices/usage/error is a
		// choice-less non-usage frame and is skipped, not an error.
		assert!(parse_sse_line(r#"data: {"message":"upstream failed"}"#).is_none());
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
	fn parse_usage_zero_skip_deepseek_and_miss_only_edges() {
		// firstPositiveNumber: a zero top-level cached count must not
		// shadow the positive detail count.
		let zero_skip = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"cached_tokens": 0,
			"prompt_tokens_details": {"cached_tokens": 800, "cache_write_tokens": 100},
		})))
		.expect("zero-skip usage");
		assert_eq!(zero_skip.cache_read_tokens, Some(800));
		assert_eq!(zero_skip.cache_write_tokens, Some(100));
		assert_eq!(zero_skip.input_tokens, Some(100));
		// DeepSeek hit+miss: only the hit is subtracted; the miss stays
		// inside input (disjoint total still equals prompt).
		let deepseek = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"prompt_cache_hit_tokens": 800,
			"prompt_cache_miss_tokens": 200,
		})))
		.expect("deepseek usage");
		assert_eq!(deepseek.cache_read_tokens, Some(800));
		assert_eq!(deepseek.cache_write_tokens, None);
		assert_eq!(deepseek.input_tokens, Some(200));
		// An explicit top-level write counter blocks the DeepSeek branch.
		let blocked = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"prompt_cache_hit_tokens": 800,
			"prompt_cache_miss_tokens": 200,
			"cache_creation_input_tokens": 50,
		})))
		.expect("deepseek-blocked usage");
		assert_eq!(blocked.cache_write_tokens, Some(50));
		assert_eq!(blocked.input_tokens, Some(150));
		// Miss-only: the miss is the write counter.
		let miss_only = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"prompt_cache_miss_tokens": 200,
		})))
		.expect("miss-only usage");
		assert_eq!(miss_only.cache_write_tokens, Some(200));
		assert_eq!(miss_only.input_tokens, Some(800));
		// A zero detail write count must not block top-level fallback.
		let zero_detail = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"cached_tokens": 800,
			"prompt_tokens_details": {"cache_write_tokens": 0},
			"cache_creation_input_tokens": 100,
		})))
		.expect("zero-detail usage");
		assert_eq!(zero_detail.cache_write_tokens, Some(100));
		assert_eq!(zero_detail.input_tokens, Some(100));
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

	#[test]
	fn embedded_error_types_map_to_retryable_codes() {
		let cases = [
			(r#"data: {"error":{"type":"SERVICE_UNAVAILABLE","message":"down"}}"#, ErrorCode::Unavailable),
			(r#"data: {"error":{"type":"INTERNAL","message":"oops"}}"#, ErrorCode::Unavailable),
			(r#"data: {"error":{"code":"internal_error","message":"oops"}}"#, ErrorCode::Unavailable),
			(r#"data: {"error":{"type":"TOO_MANY_REQUESTS","message":"slow down"}}"#, ErrorCode::RateLimited),
			(r#"data: {"error":{"code":429,"message":"slow down"}}"#, ErrorCode::RateLimited),
			(r#"data: {"error":{"type":"REQUEST_TIMEOUT","message":"late"}}"#, ErrorCode::Timeout),
			(r#"data: {"error":{"type":"invalid_request_error","message":"bad"}}"#, ErrorCode::Protocol),
		];
		for (line, expected) in cases {
			let err = parse_sse_line(line).expect("some").expect_err("error frame");
			assert_eq!(err.code, expected, "{line}");
		}
		let retryable = parse_sse_line(
			r#"data: {"error":{"type":"SERVICE_UNAVAILABLE","message":"down","retry_after":2}}"#,
		)
		.expect("some")
		.expect_err("error frame");
		assert_eq!(retryable.retry_after_ms, Some(2000));
	}

	#[test]
	fn error_finish_applies_content_before_raising_unavailable() {
		let (delta, deltas) = recording_delta_sink();
		let mut accumulator = StreamAccumulator::default();
		let err = accumulator
			.push(
				parse(r#"data: {"choices":[{"delta":{"content":"partial"},"finish_reason":"error"}]}"#),
				&delta,
			)
			.expect_err("error finish reason");
		assert_eq!(err.code, ErrorCode::Unavailable);
		let recorded = deltas.lock().expect("deltas").clone();
		assert_eq!(recorded, vec![ModelDelta::Text("partial".to_string())]);
	}
	#[test]
	fn error_frame_usage_attaches_to_error_details() {
		let delta = delta_sink();
		let mut accumulator = StreamAccumulator::default();
		let err = accumulator
			.push(
				parse(
					r#"data: {"error":{"message":"down"},"usage":{"prompt_tokens":100,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":40},"cache_creation_input_tokens":10}}"#,
				),
				&delta,
			)
			.expect_err("embedded error");
		let usage = err.details.as_ref().expect("details").get("usage").expect("usage detail");
		assert_eq!(usage["input_tokens"], 50);
		assert_eq!(usage["output_tokens"], 5);
		assert_eq!(usage["cache_read_tokens"], 40);
		assert_eq!(usage["cache_write_tokens"], 10);
	}


	#[test]
	fn embedded_error_with_choices_applies_content_before_raising() {
		let (delta, deltas) = recording_delta_sink();
		let mut accumulator = StreamAccumulator::default();
		let chunk = parse(
			r#"data: {"error":{"type":"SERVICE_UNAVAILABLE","message":"down"},"choices":[{"delta":{"content":"kept"}}]}"#,
		);
		let err = accumulator.push(chunk, &delta).expect_err("embedded error");
		assert_eq!(err.code, ErrorCode::Unavailable);
		assert_eq!(
			deltas.lock().expect("deltas").clone(),
			vec![ModelDelta::Text("kept".to_string())]
		);
	}

	#[test]
	fn accumulator_deep_merges_object_argument_fragments() {
		let delta = delta_sink();
		let mut accumulator = StreamAccumulator::default();
		for line in [
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"write","arguments":{"path":"a","nested":{"x":1}}}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":{"nested":{"y":2},"content":"hi"}}}]}}]}"#,
			r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":{"path":"b"}}}]}}]}"#,
			"data: [DONE]",
		] {
			accumulator.push(parse(line), &delta).expect("push");
		}
		let response = accumulator.finish().expect("merged response");
		assert_eq!(response.tool_calls.len(), 1);
		assert_eq!(response.tool_calls[0].arguments["path"], "b");
		assert_eq!(response.tool_calls[0].arguments["content"], "hi");
		assert_eq!(response.tool_calls[0].arguments["nested"]["x"], 1);
		assert_eq!(response.tool_calls[0].arguments["nested"]["y"], 2);

		// Mixing string and object fragments on one slot is Protocol.
		let mut mixed = StreamAccumulator::default();
		mixed
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"{\"path\":"}}]}}]}"#),
				&delta,
			)
			.expect("string fragment");
		let err = mixed
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":{"path":"a"}}}]}}]}"#),
				&delta,
			)
			.expect_err("mixed fragments");
		assert_eq!(err.code, ErrorCode::Protocol);
	}

	#[test]
	fn choice_level_usage_and_float_counts_parse() {
		let chunk = parse(
			r#"data: {"choices":[{"delta":{"content":"hi"},"usage":{"prompt_tokens":4096.0,"completion_tokens":12.0}}]}"#,
		);
		let usage = chunk.usage.expect("choice usage fallback");
		assert_eq!(usage.input_tokens, Some(4096));
		assert_eq!(usage.output_tokens, Some(12));

		let top = parse_usage(Some(&json!({"prompt_tokens": 20.0, "completion_tokens": 2.5})))
			.expect("top-level float counts");
		assert_eq!(top.input_tokens, Some(20));
		assert_eq!(top.output_tokens, None, "fractional counts do not count");
	}

	#[test]
	fn cumulative_reasoning_replaces_instead_of_appending() {
		let (delta, deltas) = recording_delta_sink();
		let mut accumulator = StreamAccumulator::default();
		for line in [
			r#"data: {"choices":[{"delta":{"reasoning_content":"plan"}}]}"#,
			r#"data: {"choices":[{"delta":{"reasoning_content":"plan more"}}]}"#,
			r#"data: {"choices":[{"delta":{"reasoning_content":"plan more"}}]}"#,
			r#"data: {"choices":[{"delta":{"content":"answer"}}]}"#,
			"data: [DONE]",
		] {
			accumulator.push(parse(line), &delta).expect("push");
		}
		let response = accumulator.finish().expect("response");
		assert_eq!(response.reasoning, "plan more");
		assert_eq!(
			deltas.lock().expect("deltas").clone(),
			vec![
				ModelDelta::Reasoning("plan".to_string()),
				ModelDelta::Reasoning(" more".to_string()),
				ModelDelta::Text("answer".to_string()),
			]
		);
	}

	#[test]
	fn done_only_empty_and_reasoning_only_finalize_benign() {
		let delta = delta_sink();
		let mut empty = StreamAccumulator::default();
		empty.push(parse("data: [DONE]"), &delta).expect("done");
		let response = empty.finish().expect("DONE-only empty is benign");
		assert!(response.text.is_empty());
		assert!(response.finish_reason.is_none());

		let mut reasoning_only = StreamAccumulator::default();
		reasoning_only
			.push(parse(r#"data: {"choices":[{"delta":{"reasoning_content":"thinking"}}]}"#), &delta)
			.expect("reasoning");
		reasoning_only.push(parse("data: [DONE]"), &delta).expect("done");
		let response = reasoning_only.finish().expect("DONE-only reasoning-only is benign");
		assert_eq!(response.reasoning, "thinking");

		// Without DONE, an empty accumulation still errors.
		let err = StreamAccumulator::default().finish().expect_err("no terminal event");
		assert_eq!(err.code, ErrorCode::Protocol);
	}

	#[tokio::test]
	async fn sse_stream_joins_multi_data_event_and_skips_ping_frames() {
		let body = concat!(
			"x-keepalive: 1\n",
			"data: {}\n",
			"\n",
			"data: {\"choices\":[{\"delta\":{\"content\":\n",
			"data: \"hi\"}}]}\n",
			"\n",
			"data: [DONE]\n",
			"\n",
		)
		.as_bytes()
		.to_vec();
		let mut stream = sse_stream(futures::stream::iter(vec![Ok::<_, ApiError>(body)]));
		let chunk = stream.next().await.expect("content chunk").expect("parsed");
		assert_eq!(chunk.content.as_deref(), Some("hi"));
		let done = stream.next().await.expect("done chunk").expect("parsed");
		assert!(done.is_done);
		assert!(stream.next().await.is_none());
	}
}
