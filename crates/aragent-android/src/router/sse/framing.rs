//! SSE framing and payload parsing: data-line reading, multi-`data:`
//! event assembly, choice/tool-delta payload parsing, the
//! non-streaming JSON body fallback, and the byte-stream state
//! machine that dispatches parsed chunks.

use std::collections::VecDeque;

use aragent_engine::{ApiError, ErrorCode, Result};
use futures::{Stream, StreamExt};
use serde::{
	Deserialize, Deserializer,
	de::{Error as _, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde::de::value::MapAccessDeserializer;
use serde_json::{Map, Value, json};

use super::{
	ChunkStream, MAX_SSE_ACCUMULATED_BYTES, MAX_SSE_LINE_BYTES, StopReason, StreamChunk,
	ToolCallDelta,
};
use super::usage::{integral_count, parse_usage};

pub(super) fn empty_chunk(is_done: bool) -> StreamChunk {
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
// ---- Typed wire envelope (primary path) ----
//
// `ChunkEnvelope` and friends are the typed shape of one SSE frame's
// choices/delta/tool_calls subtree. Field leniency mirrors the legacy
// `Value` navigation in `parse_sse_data_value` exactly (see the
// `de_*` helpers: `as_str`/`as_u64`/`nonempty_string`/`extract_content`
// semantics, never strict `String`/`usize` fields), so a frame the
// typed parse accepts folds to the same `StreamChunk` the `Value`
// path produced. Where eager typed validation could still diverge —
// e.g. a non-object choice *after* the primary (`index: 0`) choice,
// which the `Value` path never inspects, or a non-object `delta` on a
// non-primary choice — the typed parse fails and the entry points
// fall back to the retained `Value` path, which reproduces the exact
// legacy outcome (including error messages). `usage` stays
// `serde_json::Value` and is handed to `parse_usage` unchanged.

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ChunkEnvelope {
	#[serde(deserialize_with = "de_choices")]
	choices: ChoicesWire,
	usage: Option<Value>,
	// Error-frame fields, kept so `embedded_error` can run over a
	// reconstructed object map exactly as it ran over the whole frame.
	error: Option<Value>,
	message: Option<Value>,
	detail: Option<Value>,
	#[serde(rename = "type")]
	error_type: Option<Value>,
	code: Option<Value>,
	kind: Option<Value>,
	status: Option<Value>,
	status_code: Option<Value>,
	retry_after_ms: Option<Value>,
	#[serde(rename = "retryAfterMs")]
	retry_after_ms_camel: Option<Value>,
	retry_after: Option<Value>,
	#[serde(rename = "retryAfter")]
	retry_after_camel: Option<Value>,
}

/// `choices` presence matters: the streaming path treats missing and
/// `null` alike (empty), but recognition (`contains_key`) and the
/// non-streaming body path (present-but-non-array is a protocol
/// error) distinguish all three.
#[derive(Debug, Default)]
enum ChoicesWire {
	#[default]
	Missing,
	Null,
	Array(Vec<ChoiceWire>),
}

impl<'de> Deserialize<'de> for ChoicesWire {
	fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		struct ChoicesVisitor;

		impl<'de> Visitor<'de> for ChoicesVisitor {
			type Value = ChoicesWire;

			fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				formatter.write_str("choices array or null")
			}

			fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
				Ok(ChoicesWire::Null)
			}

			fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
				Ok(ChoicesWire::Null)
			}

			fn visit_some<D>(self, deserializer: D) -> std::result::Result<Self::Value, D::Error>
			where
				D: Deserializer<'de>,
			{
				deserializer.deserialize_any(ChoicesVisitor)
			}

			fn visit_seq<A>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error>
			where
				A: SeqAccess<'de>,
			{
				let mut choices = Vec::new();
				while let Some(choice) = seq.next_element::<ObjectOnly<ChoiceWire>>()? {
					choices.push(choice.0);
				}
				Ok(ChoicesWire::Array(choices))
			}

			fn visit_str<E>(self, _value: &str) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router SSE choices must be an array"))
			}

			fn visit_string<E>(self, _value: String) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router SSE choices must be an array"))
			}

			fn visit_bool<E>(self, _value: bool) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router SSE choices must be an array"))
			}

			fn visit_i64<E>(self, _value: i64) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router SSE choices must be an array"))
			}

			fn visit_u64<E>(self, _value: u64) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router SSE choices must be an array"))
			}

			fn visit_f64<E>(self, _value: f64) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router SSE choices must be an array"))
			}

			fn visit_map<A>(self, _map: A) -> std::result::Result<Self::Value, A::Error>
			where
				A: MapAccess<'de>,
			{
				Err(<A::Error as serde::de::Error>::custom(
					"router SSE choices must be an array",
				))
			}
		}

		deserializer.deserialize_option(ChoicesVisitor)
	}
}

/// Deserialize `T` only from a JSON object: derived structs would
/// otherwise accept positional arrays via `visit_seq`, a shape the
/// `Value` path rejects. Non-objects fail the typed parse, and the
/// entry points fall back to the `Value` path for exact errors.
struct ObjectOnly<T>(T);

impl<'de, T> Deserialize<'de> for ObjectOnly<T>
where
	T: Deserialize<'de>,
{
	fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		struct ObjectVisitor<T>(std::marker::PhantomData<T>);

		impl<'de, T> Visitor<'de> for ObjectVisitor<T>
		where
			T: Deserialize<'de>,
		{
			type Value = ObjectOnly<T>;

			fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				formatter.write_str("a JSON object")
			}

			fn visit_map<A>(self, map: A) -> std::result::Result<Self::Value, A::Error>
			where
				A: MapAccess<'de>,
			{
				T::deserialize(MapAccessDeserializer::new(map)).map(ObjectOnly)
			}
		}

		deserializer.deserialize_any(ObjectVisitor(std::marker::PhantomData))
	}
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ChoiceWire {
	#[serde(deserialize_with = "de_lenient_u64")]
	index: Option<u64>,
	#[serde(deserialize_with = "de_delta")]
	delta: Option<PayloadWire>,
	#[serde(deserialize_with = "de_message")]
	message: Option<PayloadWire>,
	#[serde(deserialize_with = "de_lenient_string")]
	finish_reason: Option<String>,
	usage: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PayloadWire {
	#[serde(deserialize_with = "de_content")]
	content: Option<String>,
	#[serde(deserialize_with = "de_reasoning")]
	reasoning_content: Option<String>,
	#[serde(deserialize_with = "de_reasoning")]
	reasoning: Option<String>,
	#[serde(deserialize_with = "de_reasoning")]
	reasoning_text: Option<String>,
	#[serde(deserialize_with = "de_refusal")]
	refusal: Option<String>,
	#[serde(deserialize_with = "de_tool_calls")]
	tool_calls: ToolCallsWire,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ToolCallWire {
	#[serde(deserialize_with = "de_lenient_usize")]
	index: Option<usize>,
	#[serde(deserialize_with = "de_nonempty_string")]
	id: Option<String>,
	#[serde(deserialize_with = "de_nonempty_string")]
	name: Option<String>,
	#[serde(deserialize_with = "de_function")]
	function: Option<FunctionWire>,
	arguments: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FunctionWire {
	#[serde(deserialize_with = "de_nonempty_string")]
	name: Option<String>,
	arguments: Option<Value>,
}

#[derive(Debug, Default)]
struct ToolCallsWire(Vec<ToolCallWire>);

impl<'de> Deserialize<'de> for ToolCallsWire {
	fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		struct ToolCallsVisitor;

		impl<'de> Visitor<'de> for ToolCallsVisitor {
			type Value = ToolCallsWire;

			fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				formatter.write_str("tool_calls array or null")
			}

			fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
				Ok(ToolCallsWire(Vec::new()))
			}

			fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
				Ok(ToolCallsWire(Vec::new()))
			}

			fn visit_some<D>(self, deserializer: D) -> std::result::Result<Self::Value, D::Error>
			where
				D: Deserializer<'de>,
			{
				deserializer.deserialize_any(ToolCallsVisitor)
			}

			fn visit_seq<A>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error>
			where
				A: SeqAccess<'de>,
			{
				let mut calls = Vec::new();
				while let Some(call) = seq.next_element::<ObjectOnly<ToolCallWire>>()? {
					calls.push(call.0);
				}
				Ok(ToolCallsWire(calls))
			}

			fn visit_str<E>(self, _value: &str) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router tool_calls must be an array"))
			}

			fn visit_string<E>(self, _value: String) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router tool_calls must be an array"))
			}

			fn visit_bool<E>(self, _value: bool) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router tool_calls must be an array"))
			}

			fn visit_i64<E>(self, _value: i64) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router tool_calls must be an array"))
			}

			fn visit_u64<E>(self, _value: u64) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router tool_calls must be an array"))
			}

			fn visit_f64<E>(self, _value: f64) -> std::result::Result<Self::Value, E>
			where
				E: serde::de::Error,
			{
				Err(E::custom("router tool_calls must be an array"))
			}

			fn visit_map<A>(self, _map: A) -> std::result::Result<Self::Value, A::Error>
			where
				A: MapAccess<'de>,
			{
				Err(<A::Error as serde::de::Error>::custom(
					"router tool_calls must be an array",
				))
			}
		}

		deserializer.deserialize_option(ToolCallsVisitor)
	}
}

/// Consume-and-discard a seq/map payload so lenient scalar fields fold
/// exotic wire shapes to `None` (the `Value` path's `as_*` semantics)
/// instead of failing the typed parse.
fn consume_seq<'de, A>(mut seq: A) -> std::result::Result<(), A::Error>
where
	A: SeqAccess<'de>,
{
	while seq.next_element::<IgnoredAny>()?.is_some() {}
	Ok(())
}

fn consume_map<'de, A>(mut map: A) -> std::result::Result<(), A::Error>
where
	A: MapAccess<'de>,
{
	while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
	Ok(())
}

struct LenientU64Visitor;

impl<'de> Visitor<'de> for LenientU64Visitor {
	type Value = Option<u64>;

	fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str("a lenient u64")
	}

	fn visit_u64<E>(self, value: u64) -> std::result::Result<Self::Value, E> {
		Ok(Some(value))
	}

	fn visit_i64<E>(self, value: i64) -> std::result::Result<Self::Value, E> {
		Ok(u64::try_from(value).ok())
	}

	fn visit_f64<E>(self, _value: f64) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_str<E>(self, _value: &str) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_bool<E>(self, _value: bool) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_some<D>(self, deserializer: D) -> std::result::Result<Self::Value, D::Error>
	where
		D: Deserializer<'de>,
	{
		deserializer.deserialize_any(LenientU64Visitor)
	}

	fn visit_seq<A>(self, seq: A) -> std::result::Result<Self::Value, A::Error>
	where
		A: SeqAccess<'de>,
	{
		consume_seq(seq)?;
		Ok(None)
	}

	fn visit_map<A>(self, map: A) -> std::result::Result<Self::Value, A::Error>
	where
		A: MapAccess<'de>,
	{
		consume_map(map)?;
		Ok(None)
	}
}

fn de_lenient_u64<'de, D>(deserializer: D) -> std::result::Result<Option<u64>, D::Error>
where
	D: Deserializer<'de>,
{
	deserializer.deserialize_any(LenientU64Visitor)
}

fn de_lenient_usize<'de, D>(deserializer: D) -> std::result::Result<Option<usize>, D::Error>
where
	D: Deserializer<'de>,
{
	Ok(deserializer
		.deserialize_any(LenientU64Visitor)?
		.and_then(|index| usize::try_from(index).ok()))
}

#[derive(Clone, Copy)]
enum StrMode {
	Raw,
	TrimmedNonempty,
	Nonempty,
}

struct LenientStrVisitor {
	mode: StrMode,
}

impl<'de> Visitor<'de> for LenientStrVisitor {
	type Value = Option<String>;

	fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str("a lenient string")
	}

	fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E> {
		Ok(match self.mode {
			StrMode::Raw => Some(value.to_string()),
			StrMode::TrimmedNonempty => {
				let trimmed = value.trim();
				(!trimmed.is_empty()).then(|| trimmed.to_string())
			},
			StrMode::Nonempty => (!value.is_empty()).then(|| value.to_string()),
		})
	}

	fn visit_bool<E>(self, _value: bool) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_i64<E>(self, _value: i64) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_u64<E>(self, _value: u64) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_f64<E>(self, _value: f64) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_some<D>(self, deserializer: D) -> std::result::Result<Self::Value, D::Error>
	where
		D: Deserializer<'de>,
	{
		deserializer.deserialize_any(self)
	}

	fn visit_seq<A>(self, seq: A) -> std::result::Result<Self::Value, A::Error>
	where
		A: SeqAccess<'de>,
	{
		consume_seq(seq)?;
		Ok(None)
	}

	fn visit_map<A>(self, map: A) -> std::result::Result<Self::Value, A::Error>
	where
		A: MapAccess<'de>,
	{
		consume_map(map)?;
		Ok(None)
	}
}

/// `finish_reason`: `as_str` only, untrimmed, empty kept — a strict
/// `Option<String>` field would reject numeric reasons the `Value`
/// path folds to `None`, and a trimming one would change the
/// unknown-reason error text for `" stop"`.
fn de_lenient_string<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
	D: Deserializer<'de>,
{
	deserializer.deserialize_any(LenientStrVisitor { mode: StrMode::Raw })
}

fn de_nonempty_string<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
	D: Deserializer<'de>,
{
	deserializer.deserialize_any(LenientStrVisitor { mode: StrMode::TrimmedNonempty })
}

/// One array element of a `content` value: a string chunk or an object
/// part's `text` (untrimmed, matching `extract_content`); anything else
/// is dropped.
enum ContentPartWire {
	Text(String),
	Ignored,
}

impl<'de> Deserialize<'de> for ContentPartWire {
	fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		struct PartVisitor;

		impl<'de> Visitor<'de> for PartVisitor {
			type Value = ContentPartWire;

			fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				formatter.write_str("a content part")
			}

			fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E> {
				Ok(ContentPartWire::Text(value.to_string()))
			}

			fn visit_map<A>(self, mut map: A) -> std::result::Result<Self::Value, A::Error>
			where
				A: MapAccess<'de>,
			{
				let mut text = None;
				while let Some(key) = map.next_key::<String>()? {
					if key == "text" {
						text = map.next_value::<LenientStrValue>()?.0;
					} else {
						let _ = map.next_value::<IgnoredAny>()?;
					}
				}
				Ok(match text {
					Some(text) => ContentPartWire::Text(text),
					None => ContentPartWire::Ignored,
				})
			}

			fn visit_seq<A>(self, seq: A) -> std::result::Result<Self::Value, A::Error>
			where
				A: SeqAccess<'de>,
			{
				consume_seq(seq)?;
				Ok(ContentPartWire::Ignored)
			}

			fn visit_bool<E>(self, _value: bool) -> std::result::Result<Self::Value, E> {
				Ok(ContentPartWire::Ignored)
			}

			fn visit_i64<E>(self, _value: i64) -> std::result::Result<Self::Value, E> {
				Ok(ContentPartWire::Ignored)
			}

			fn visit_u64<E>(self, _value: u64) -> std::result::Result<Self::Value, E> {
				Ok(ContentPartWire::Ignored)
			}

			fn visit_f64<E>(self, _value: f64) -> std::result::Result<Self::Value, E> {
				Ok(ContentPartWire::Ignored)
			}

			fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
				Ok(ContentPartWire::Ignored)
			}

			fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
				Ok(ContentPartWire::Ignored)
			}
		}

		deserializer.deserialize_any(PartVisitor)
	}
}

/// Nested `text` value: raw string only, every other shape folds to
/// `None` (the `Value` path's `as_str`).
struct LenientStrValue(Option<String>);

impl<'de> Deserialize<'de> for LenientStrValue {
	fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
	where
		D: Deserializer<'de>,
	{
		Ok(LenientStrValue(deserializer.deserialize_any(LenientStrVisitor {
			mode: StrMode::Raw,
		})?))
	}
}

/// Streaming fold of `extract_content`: string (untrimmed, non-empty),
/// array of parts (joined), or an object's trimmed `text`.
struct ContentVisitor;

impl<'de> Visitor<'de> for ContentVisitor {
	type Value = Option<String>;

	fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str("OpenAI content")
	}

	fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E> {
		Ok((!value.is_empty()).then(|| value.to_string()))
	}

	fn visit_seq<A>(self, mut seq: A) -> std::result::Result<Self::Value, A::Error>
	where
		A: SeqAccess<'de>,
	{
		let mut text = String::new();
		while let Some(part) = seq.next_element::<ContentPartWire>()? {
			if let ContentPartWire::Text(part) = part {
				text.push_str(&part);
			}
		}
		Ok((!text.is_empty()).then_some(text))
	}

	fn visit_map<A>(self, mut map: A) -> std::result::Result<Self::Value, A::Error>
	where
		A: MapAccess<'de>,
	{
		let mut text = None;
		while let Some(key) = map.next_key::<String>()? {
			if key == "text" {
				text = map.next_value::<LenientStrValue>()?.0;
			} else {
				let _ = map.next_value::<IgnoredAny>()?;
			}
		}
		Ok(text.and_then(|text| {
			let trimmed = text.trim();
			(!trimmed.is_empty()).then(|| trimmed.to_string())
		}))
	}

	fn visit_bool<E>(self, _value: bool) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_i64<E>(self, _value: i64) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_u64<E>(self, _value: u64) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_f64<E>(self, _value: f64) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}

	fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
		Ok(None)
	}
}

fn de_content<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
	D: Deserializer<'de>,
{
	deserializer.deserialize_any(ContentVisitor)
}

/// Reasoning folds identically to content: `extract_content` wins for
/// every shape `nonempty_string` could also produce (untrimmed string,
/// joined parts, trimmed object text).
fn de_reasoning<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
	D: Deserializer<'de>,
{
	deserializer.deserialize_any(ContentVisitor)
}

fn de_refusal<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
	D: Deserializer<'de>,
{
	deserializer.deserialize_any(LenientStrVisitor { mode: StrMode::Nonempty })
}

/// Optional nested object payload (`delta`/`message`/`function`):
/// missing and `null` fold to `None`, objects stream into `T`, and
/// every other shape fails the typed parse so the entry points fall
/// back to the `Value` path with its exact error messages.
fn de_object_payload<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
where
	D: Deserializer<'de>,
	T: Deserialize<'de>,
{
	struct OptVisitor<T>(std::marker::PhantomData<T>);

	impl<'de, T> Visitor<'de> for OptVisitor<T>
	where
		T: Deserialize<'de>,
	{
		type Value = Option<T>;

		fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
			formatter.write_str("an optional JSON object")
		}

		fn visit_none<E>(self) -> std::result::Result<Self::Value, E> {
			Ok(None)
		}

		fn visit_unit<E>(self) -> std::result::Result<Self::Value, E> {
			Ok(None)
		}

		fn visit_some<D>(self, deserializer: D) -> std::result::Result<Self::Value, D::Error>
		where
			D: Deserializer<'de>,
		{
			ObjectOnly::<T>::deserialize(deserializer).map(|object| Some(object.0))
		}
	}

	deserializer.deserialize_option(OptVisitor(std::marker::PhantomData))
}

fn de_delta<'de, D>(deserializer: D) -> std::result::Result<Option<PayloadWire>, D::Error>
where
	D: Deserializer<'de>,
{
	de_object_payload(deserializer)
}

fn de_message<'de, D>(deserializer: D) -> std::result::Result<Option<PayloadWire>, D::Error>
where
	D: Deserializer<'de>,
{
	de_object_payload(deserializer)
}

fn de_function<'de, D>(deserializer: D) -> std::result::Result<Option<FunctionWire>, D::Error>
where
	D: Deserializer<'de>,
{
	de_object_payload(deserializer)
}

fn de_choices<'de, D>(deserializer: D) -> std::result::Result<ChoicesWire, D::Error>
where
	D: Deserializer<'de>,
{
	ChoicesWire::deserialize(deserializer)
}

fn de_tool_calls<'de, D>(deserializer: D) -> std::result::Result<ToolCallsWire, D::Error>
where
	D: Deserializer<'de>,
{
	ToolCallsWire::deserialize(deserializer)
}

impl ChunkEnvelope {
	/// Run the unchanged `embedded_error` over just the fields it
	/// reads, reconstructed into the map shape it expects. The
	/// `choices` marker preserves its `contains_key("choices")`
	/// suppression of the `type: "error"` branch.
	fn embedded_error(&self) -> Option<ApiError> {
		let has_error = self.error.as_ref().is_some_and(|value| !value.is_null());
		let error_type = self
			.error_type
			.as_ref()
			.and_then(Value::as_str)
			.is_some_and(|kind| kind.eq_ignore_ascii_case("error"));
		if !has_error && !error_type {
			return None;
		}
		let mut object = Map::new();
		for (key, field) in [
			("error", &self.error),
			("message", &self.message),
			("type", &self.error_type),
			("code", &self.code),
			("kind", &self.kind),
			("status", &self.status),
			("status_code", &self.status_code),
			("retry_after_ms", &self.retry_after_ms),
			("retryAfterMs", &self.retry_after_ms_camel),
			("retry_after", &self.retry_after),
			("retryAfter", &self.retry_after_camel),
		] {
			if let Some(value) = field {
				object.insert(key.to_string(), value.clone());
			}
		}
		if !matches!(self.choices, ChoicesWire::Missing) {
			object.insert("choices".to_string(), Value::Array(Vec::new()));
		}
		embedded_error(&object)
	}

	fn choices_vec(self) -> (Vec<ChoiceWire>, Option<Value>, Option<ApiError>) {
		let embedded = self.embedded_error();
		let usage = self.usage;
		let choices = match self.choices {
			ChoicesWire::Array(choices) => choices,
			ChoicesWire::Missing | ChoicesWire::Null => Vec::new(),
		};
		(choices, usage, embedded)
	}

	/// Streaming-frame conversion, mirroring `parse_sse_data_value`:
	/// unrecognized frames skip (or surface a pure embedded error),
	/// recognized frames fold the primary choice plus usage.
	fn into_streaming_chunk(self) -> Option<Result<StreamChunk>> {
		let recognized = !matches!(self.choices, ChoicesWire::Missing)
			|| self.usage.as_ref().is_some_and(Value::is_object);
		if !recognized {
			return match self.embedded_error() {
				Some(error) => Some(Err(error)),
				None => None,
			};
		}
		let (choices, usage, embedded) = self.choices_vec();
		let mut chunk = match primary_choice_wire(&choices) {
			Some(choice) => {
				let mut chunk = choice_chunk(choice, true);
				chunk.usage =
					parse_usage(usage.as_ref()).or_else(|| parse_usage(choice.usage.as_ref()));
				chunk
			},
			None => {
				let mut chunk = empty_chunk(false);
				chunk.usage = parse_usage(usage.as_ref());
				chunk
			},
		};
		chunk.embedded_error = embedded;
		Some(Ok(chunk))
	}

	/// Non-streaming-body conversion, mirroring
	/// `parse_completion_json_value` (missing `choices` is the
	/// provider-error branch, present-but-non-array was already
	/// rejected by the typed parse and reaches the fallback there;
	/// `null` is reclassified here to the same protocol error).
	fn into_completion_chunk(self) -> Result<StreamChunk> {
		if matches!(self.choices, ChoicesWire::Missing) {
			if let Some(error) = self.embedded_error() {
				return Err(error);
			}
			if let Some(message) = [&self.message, &self.detail]
				.into_iter()
				.find_map(|field| nonempty_string(field.as_ref()))
			{
				return Err(ApiError::new(ErrorCode::Protocol, format!("provider error: {message}")));
			}
			return Err(ApiError::new(ErrorCode::Protocol, "router JSON response has no choices"));
		}
		if matches!(self.choices, ChoicesWire::Null) {
			return Err(ApiError::new(ErrorCode::Protocol, "router choices must be an array"));
		}
		let (choices, usage, embedded) = self.choices_vec();
		let choice = primary_choice_wire(&choices).ok_or_else(|| {
			ApiError::new(ErrorCode::Protocol, "router returned a completion without choices")
		})?;
		let mut chunk = choice_chunk(choice, false);
		chunk.is_done = true;
		chunk.usage = parse_usage(usage.as_ref()).or_else(|| parse_usage(choice.usage.as_ref()));
		chunk.embedded_error = embedded;
		Ok(chunk)
	}
}

fn primary_choice_wire(choices: &[ChoiceWire]) -> Option<&ChoiceWire> {
	choices
		.iter()
		.find(|choice| choice.index == Some(0))
		.or_else(|| choices.first())
}

fn tool_call_deltas_wire(calls: &[ToolCallWire], streaming: bool) -> Vec<ToolCallDelta> {
	let batch_len = calls.len();
	calls
		.iter()
		.enumerate()
		.map(|(position, call)| {
			let (index, fallback_index) = if streaming {
				match call.index {
					Some(index) => (Some(index), None),
					None if batch_len > 1 => (None, Some(position)),
					None => (None, None),
				}
			} else {
				(call.index.or(Some(position)), None)
			};
			let function = call.function.as_ref();
			let name = function
				.and_then(|function| function.name.clone())
				.or_else(|| call.name.clone());
			let (arguments_delta, arguments_object) = match function
				.and_then(|function| function.arguments.as_ref())
				.map(|value| arguments_fragment(Some(value)))
				.filter(|(text, object)| text.is_some() || object.is_some())
			{
				Some(parts) => parts,
				None => arguments_fragment(call.arguments.as_ref()),
			};
			ToolCallDelta {
				index,
				fallback_index,
				id: call.id.clone(),
				name,
				arguments_delta,
				arguments_object,
			}
		})
		.collect()
}

fn choice_chunk(choice: &ChoiceWire, streaming: bool) -> StreamChunk {
	let payload = choice.delta.as_ref().or(choice.message.as_ref());
	let (content, reasoning, refusal, tool_call_deltas) = match payload {
		Some(payload) => (
			payload.content.clone(),
			payload
				.reasoning_content
				.clone()
				.or_else(|| payload.reasoning.clone())
				.or_else(|| payload.reasoning_text.clone()),
			payload.refusal.clone(),
			tool_call_deltas_wire(&payload.tool_calls.0, streaming),
		),
		None => (None, None, None, Vec::new()),
	};
	let finish_reason = choice.finish_reason.clone();
	let (stop_reason, error_message) = match finish_reason.as_deref() {
		Some(reason) => {
			let (mapped, message) = map_openai_finish_reason(reason);
			(Some(mapped), message)
		},
		None => (None, None),
	};
	StreamChunk {
		content,
		reasoning,
		refusal,
		tool_call_deltas,
		usage: None,
		is_done: false,
		stop_reason,
		finish_reason,
		error_message,
		embedded_error: None,
	}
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
/// Typed-envelope entry point; frames the typed parse rejects (see
/// the envelope notes above) fall back to the `Value` path, which
/// reproduces the legacy outcome and error messages exactly.
fn parse_sse_data(data: &str) -> Option<Result<StreamChunk>> {
	let data = data.trim();
	if data == "[DONE]" {
		return Some(Ok(empty_chunk(true)));
	}
	// serde_json accepts JSON arrays as positional structs
	// (visit_seq); the typed path is object-only, anything else
	// takes the legacy Value path with its exact outcomes.
	if !data.starts_with('{') {
		return parse_sse_data_value(data);
	}
	match serde_json::from_str::<ChunkEnvelope>(data) {
		Ok(envelope) => envelope.into_streaming_chunk(),
		Err(_) => parse_sse_data_value(data),
	}
}

fn parse_sse_data_value(data: &str) -> Option<Result<StreamChunk>> {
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
	let first = body
		.iter()
		.find(|byte| !byte.is_ascii_whitespace());
	if first != Some(&b'{') {
		return parse_completion_json_value(body);
	}
	match serde_json::from_slice::<ChunkEnvelope>(body) {
		Ok(envelope) => envelope.into_completion_chunk(),
		Err(_) => parse_completion_json_value(body),
	}
}

fn parse_completion_json_value(body: &[u8]) -> Result<StreamChunk> {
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
		/// In non-SSE JSON mode `buf` itself accumulates the body, so
		/// the first-line detection adopts the buffer in place
		/// instead of copying it into a second `Vec`.
		json_mode: bool,
		/// Joined `data:` payloads of the event currently being
		/// framed (successive lines joined with `\n`, dispatched on
		/// the blank line — OMP `utils/stream.ts:340-365`). Reusable:
		/// cleared (capacity retained) after each dispatch.
		event_data: String,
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
	fn push_event_data(event_data: &mut String, event_started: &mut bool, value: &str) {
		if *event_started {
			event_data.push('\n');
		}
		event_data.push_str(value);
		*event_started = true;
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
						let non_whitespace =
							line_bytes.iter().any(|byte| !byte.is_ascii_whitespace());
						let action = match std::str::from_utf8(line_bytes) {
							Err(_) => LineAction::InvalidUtf8,
							Ok(text) => {
								let content = text.strip_suffix('\r').unwrap_or(text);
								if content.trim().is_empty() {
									LineAction::Blank
								} else if let Some(range) = data_value_range(content) {
									LineAction::Data(
										line_start + range.start..line_start + range.end,
									)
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
							Err(ApiError::new(
								ErrorCode::Protocol,
								"router SSE line is not UTF-8",
							)),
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
							let value = std::str::from_utf8(&st.buf[range])
								.expect("data range validated above");
							push_event_data(&mut st.event_data, &mut st.event_started, value);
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
													tail_start + range.start
														..tail_start + range.end,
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
									push_event_data(&mut st.event_data, &mut st.event_started, value);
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
mod envelope_equivalence_tests {
	use super::*;

	fn outcome(data: &str) -> String {
		match parse_sse_data(data) {
			None => "skip".to_string(),
			Some(Ok(chunk)) => format!("ok:{chunk:?}"),
			Some(Err(error)) => format!("err:{:?}:{}:{:?}", error.code, error.message, error.details),
		}
	}

	fn value_outcome(data: &str) -> String {
		match parse_sse_data_value(data) {
			None => "skip".to_string(),
			Some(Ok(chunk)) => format!("ok:{chunk:?}"),
			Some(Err(error)) => format!("err:{:?}:{}:{:?}", error.code, error.message, error.details),
		}
	}

	/// The typed-envelope entry point must produce exactly the chunk
	/// (or skip/error) the retained `Value` path produces.
	fn assert_equivalent(data: &str) {
		assert_eq!(outcome(data), value_outcome(data), "frame: {data}");
	}

	#[test]
	fn content_and_tool_calls_mix() {
		assert_equivalent(
			r#"{"choices":[{"delta":{"content":"hi ","reasoning_content":"think","tool_calls":[{"index":0,"id":"call-1","function":{"name":"read","arguments":"{\"path\":"}}]}}]}"#,
		);
	}

	#[test]
	fn object_form_arguments_and_call_level_fallback() {
		assert_equivalent(
			r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"write","arguments":{"path":"a","nested":{"x":1}}}},{"index":1,"id":"c2","name":"bash","arguments":{"command":"ls"}}]}}]}"#,
		);
		// Empty string-form function arguments fall back to the
		// call-level `arguments`, exactly as the `Value` path did.
		assert_equivalent(
			r#"{"choices":[{"delta":{"tool_calls":[{"id":"c1","function":{"name":"read","arguments":""},"arguments":"{}"}]}}]}"#,
		);
	}

	#[test]
	fn numeric_content_is_dropped_not_an_error() {
		assert_equivalent(
			r#"{"choices":[{"delta":{"content":42,"tool_calls":[{"index":0,"id":"c1","function":{"name":"read","arguments":"{}"}}]}}]}"#,
		);
		assert_equivalent(r#"{"choices":[{"delta":{"content":{"text":" part "},"reasoning":7}}]}"#);
		assert_equivalent(
			r#"{"choices":[{"delta":{"content":[{"type":"text","text":"hi "},{"type":"text","text":"there"}]}}]}"#,
		);
	}

	#[test]
	fn missing_delta_and_finish_reason_chunks() {
		assert_equivalent(r#"{"choices":[{"finish_reason":"stop"}]}"#);
		assert_equivalent(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#);
		assert_equivalent(r#"{"choices":[{"delta":null,"message":null,"finish_reason":"length"}]}"#);
		// Empty-string and non-string finish reasons fold like `as_str`.
		assert_equivalent(r#"{"choices":[{"delta":{},"finish_reason":""}]}"#);
		assert_equivalent(r#"{"choices":[{"delta":{"content":"x"},"finish_reason":3}]}"#);
	}

	#[test]
	fn usage_only_null_choices_and_skipped_frames() {
		assert_equivalent(r#"{"usage":{"prompt_tokens":3,"completion_tokens":2}}"#);
		assert_equivalent(r#"{"choices":null,"usage":{"total_tokens":3}}"#);
		assert_equivalent(r#"{}"#);
		assert_equivalent(r#"{"unexpected":true}"#);
		assert_equivalent(r#"{"choices":[]}"#);
	}

	#[test]
	fn embedded_error_frames_match() {
		assert_equivalent(r#"{"error":{"message":"boom","type":"server_error"}}"#);
		assert_equivalent(r#"{"error":{"message":"boom"},"choices":[{"delta":{"content":"hi"}}]}"#);
		assert_equivalent(r#"{"type":"error","message":"bad","code":500}"#);
	}

	#[test]
	fn structural_divergences_fall_back_to_value_path() {
		// Non-object choice after the primary: never inspected by the
		// `Value` path, rejected by eager typed validation.
		assert_equivalent(r#"{"choices":[{"index":0,"delta":{"content":"hi"}},7]}"#);
		// Non-object delta / tool_calls / function keep legacy messages.
		assert_equivalent(r#"[{"delta":1}]"#);
		assert_equivalent(r#"{"choices":[{"delta":1}]}"#);
		assert_equivalent(r#"{"choices":[{"delta":{"tool_calls":{}}}]}"#);
		assert_equivalent(r#"{"choices":[{"delta":{"tool_calls":[{"function":1}]}}]}"#);
		assert_equivalent(r#"{"choices":7}"#);
		assert_equivalent(r#"[]"#);
		assert_equivalent(r#"{not json}"#);
	}

	fn completion_outcome(body: &[u8]) -> String {
		match parse_completion_json(body) {
			Ok(chunk) => format!("ok:{chunk:?}"),
			Err(error) => format!("err:{:?}:{}:{:?}", error.code, error.message, error.details),
		}
	}

	fn completion_value_outcome(body: &[u8]) -> String {
		match parse_completion_json_value(body) {
			Ok(chunk) => format!("ok:{chunk:?}"),
			Err(error) => format!("err:{:?}:{}:{:?}", error.code, error.message, error.details),
		}
	}

	#[test]
	fn non_streaming_completion_matches_value_path() {
		for body in [
			br#"{"choices":[{"index":0,"message":{"role":"assistant","content":"answer","reasoning_text":"think"},"finish_reason":"stop"}],"usage":{"prompt_tokens":11,"completion_tokens":7}}"#.as_slice(),
			br#"{"choices":[{"message":{"content":[{"text":"a"}],"tool_calls":[{"id":"c1","function":{"name":"read","arguments":{"p":1}}}]},"finish_reason":"tool_calls"}]}"#.as_slice(),
			br#"{"choices":null}"#.as_slice(),
			br#"{"choices":[]}"#.as_slice(),
			br#"{"message":"upstream error"}"#.as_slice(),
			br#"{"error":{"message":"boom"}}"#.as_slice(),
			br#"{"choices":[{"message":{"content":9},"finish_reason":"stop"}]}"#.as_slice(),
		] {
			assert_eq!(
				completion_outcome(body),
				completion_value_outcome(body),
				"body: {}",
				String::from_utf8_lossy(body)
			);
		}
	}
}
