//! OpenAI-compatible SSE line parsing, framing and stream accumulation.
//!
//! Adapted from `crates/pi-agent/src/provider.rs` (`parse_sse_line`,
//! `sse_stream`, the OpenAI stream schema types and `StreamAssembler`) so the
//! router adapter reuses the proven provider transport parser instead of keeping
//! a second hand-written one. The error type, response limits and final
//! `ModelResponse` return shape are adapted to `aragent-engine`.

use std::{
	collections::{BTreeMap, HashSet, VecDeque},
	pin::Pin,
};

use aragent_engine::{ApiError, DeltaCallback, ErrorCode, ModelResponse, Result, ToolCall};
use futures::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Hard ceiling on one unterminated SSE line; a longer line is a protocol
/// error instead of unbounded buffering. Matches the former router bound.
pub(crate) const MAX_SSE_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Ceiling on accumulated assistant text plus tool-call fragments.
pub(crate) const MAX_SSE_ACCUMULATED_BYTES: usize = 4 * 1024 * 1024;

/// Delta chunk emitted by streaming completions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamChunk {
	pub content: Option<String>,
	pub tool_call_deltas: Vec<ToolCallDelta>,
	pub is_done: bool,
	pub stop_reason: Option<StopReason>,
	pub error_message: Option<String>,
}

/// Incremental delta for a tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolCallDelta {
	pub index: usize,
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

/// SSE chunk schema for a streamed chat completion.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct OpenAiStreamChunk {
	#[serde(default)]
	choices: Vec<OpenAiStreamChoice>,
	#[serde(default)]
	error: Option<OpenAiStreamError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OpenAiStreamError {
	#[serde(default, alias = "type")]
	kind: String,
	#[serde(default)]
	message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OpenAiStreamChoice {
	delta: OpenAiDelta,
	#[serde(default)]
	finish_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OpenAiDelta {
	#[serde(default)]
	content: Option<String>,
	#[serde(default)]
	tool_calls: Option<Vec<OpenAiStreamToolCall>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OpenAiStreamToolCall {
	index: usize,
	#[serde(default)]
	id: Option<String>,
	#[serde(default)]
	function: Option<OpenAiStreamFunctionCall>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OpenAiStreamFunctionCall {
	#[serde(default)]
	name: Option<String>,
	#[serde(default)]
	arguments: Option<String>,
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
		return Some(Ok(StreamChunk {
			content: None,
			tool_call_deltas: Vec::new(),
			is_done: true,
			stop_reason: None,
			error_message: None,
		}));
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
	// An arbitrary JSON object must not deserialize into an all-default chunk
	// and disappear as if it were a valid empty frame. Accept only frames that
	// carry a recognized OpenAI stream field.
	let recognized = object.contains_key("choices")
		|| object.get("error").is_some_and(|error| !error.is_null())
		|| object.get("usage").is_some_and(Value::is_object);
	if !recognized {
		return Some(Err(ApiError::new(
			ErrorCode::Protocol,
			"router SSE frame has no recognized fields",
		)));
	}
	let chunk = match serde_json::from_value::<OpenAiStreamChunk>(value) {
		Ok(chunk) => chunk,
		Err(_) => {
			return Some(Err(ApiError::new(ErrorCode::Protocol, "invalid router SSE JSON frame")));
		},
	};

	if let Some(error) = chunk.error {
		let message = if error.message.is_empty() {
			"provider stream error".to_string()
		} else {
			error.message
		};
		let message = if error.kind.is_empty() {
			message
		} else {
			format!("{}: {message}", error.kind)
		};
		return Some(Err(ApiError::new(ErrorCode::Protocol, message)));
	}
	let mut content = None;
	let mut stop_reason = None;
	let mut error_message = None;
	let mut tool_call_deltas = Vec::new();

	for choice in chunk.choices {
		if let Some(reason) = choice.finish_reason.as_deref() {
			let (mapped, message) = map_openai_finish_reason(reason);
			stop_reason = Some(mapped);
			error_message = message;
		}
		if let Some(delta) = choice.delta.content {
			content = Some(delta);
		}
		for tc in choice.delta.tool_calls.unwrap_or_default() {
			let (name, arguments_delta) = match tc.function {
				Some(func) => (func.name, func.arguments),
				None => (None, None),
			};
			tool_call_deltas.push(ToolCallDelta { index: tc.index, id: tc.id, name, arguments_delta });
		}
	}

	Some(Ok(StreamChunk { content, tool_call_deltas, is_done: false, stop_reason, error_message }))
}

fn parse_sse_bytes(line: &[u8]) -> Option<Result<StreamChunk>> {
	match std::str::from_utf8(line) {
		Ok(text) => parse_sse_line(text),
		Err(_) => Some(Err(ApiError::new(ErrorCode::Protocol, "router SSE line is not UTF-8"))),
	}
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
	fn terminal_chunk(
		stop_reason: Option<StopReason>,
		error_message: Option<String>,
	) -> StreamChunk {
		StreamChunk {
			content: None,
			tool_call_deltas: Vec::new(),
			is_done: true,
			stop_reason,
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

				if let Some(relative) = st.buf[st.start..].iter().position(|byte| *byte == b'\n') {
					let line_start = st.start;
					let line_end = line_start + relative;
					let parsed = parse_sse_bytes(&st.buf[line_start..=line_end]);
					st.start = line_end + 1;
					if st.start == st.buf.len() {
						st.buf.clear();
						st.start = 0;
					}
					match parsed {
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
							let parsed = parse_sse_bytes(&st.buf[st.start..]);
							match parsed {
								None => {},
								Some(Ok(chunk)) => {
									record_terminal(&chunk, &mut st.stop_reason, &mut st.error_message);
									tail_done = chunk.is_done;
									st.pending.push_back(chunk);
								},
								Some(Err(err)) => return Some((Err(err), st)),
							}
							st.buf.clear();
							st.start = 0;
						}
						// A closed body after `finish_reason` is a complete turn;
						// synthesize the terminator so the router sees `is_done`.
						if !tail_done && (st.stop_reason.is_some() || st.error_message.is_some()) {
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

#[derive(Debug, Default)]
struct ToolCallAccumulator {
	id: String,
	name: String,
	arguments: String,
}

/// Accumulates router stream deltas into the final [`ModelResponse`].
///
/// Adapted from `StreamAssembler` in `crates/pi-agent/src/provider.rs` with
/// the minimal requirements kept: tool calls are joined by `index`, ids/names
/// must be present, duplicate ids and non-object/invalid argument JSON are
/// rejected, and an empty final response is a protocol error.
#[derive(Debug, Default)]
pub(crate) struct StreamAccumulator {
	text: String,
	tool_calls: BTreeMap<usize, ToolCallAccumulator>,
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

	/// Fold one parsed chunk into the accumulated response.
	pub(crate) fn push(&mut self, chunk: StreamChunk, on_delta: &DeltaCallback) -> Result<()> {
		if let Some(message) = chunk.error_message {
			return Err(ApiError::new(ErrorCode::Protocol, message));
		}
		if chunk.stop_reason == Some(StopReason::Error) {
			return Err(ApiError::new(
				ErrorCode::Protocol,
				"router stream reported an error finish_reason",
			));
		}
		if let Some(content) = chunk.content {
			if !content.is_empty() {
				self.add_accumulated(content.len())?;
				self.text.push_str(&content);
				on_delta(content);
			}
		}
		for delta in chunk.tool_call_deltas {
			let added = delta.id.as_ref().map_or(0, String::len)
				+ delta.name.as_ref().map_or(0, String::len)
				+ delta.arguments_delta.as_ref().map_or(0, String::len);
			self.add_accumulated(added)?;
			let entry = self.tool_calls.entry(delta.index).or_default();
			if let Some(id) = delta.id {
				if entry.id.is_empty() {
					entry.id = id;
				} else {
					entry.id.push_str(&id);
				}
			}
			if let Some(name) = delta.name {
				if entry.name.is_empty() {
					entry.name = name;
				} else {
					entry.name.push_str(&name);
				}
			}
			if let Some(arguments) = delta.arguments_delta {
				if entry.arguments.is_empty() {
					entry.arguments = arguments;
				} else {
					entry.arguments.push_str(&arguments);
				}
			}
		}
		Ok(())
	}

	/// Validate accumulated calls and produce the final response.
	pub(crate) fn finish(self) -> Result<ModelResponse> {
		let mut tool_calls = Vec::new();
		let mut seen = HashSet::new();
		for (_index, mut accumulator) in self.tool_calls {
			if accumulator.id.trim().is_empty() || accumulator.name.trim().is_empty() {
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"router returned a tool call without id or name",
				));
			}
			if !seen.insert(accumulator.id.clone()) {
				return Err(ApiError::new(ErrorCode::Protocol, "duplicate tool call id"));
			}
			let arguments: Value = if accumulator.arguments.trim().is_empty() {
				Value::Object(serde_json::Map::new())
			} else {
				serde_json::from_str(&accumulator.arguments).map_err(|_| {
					ApiError::new(ErrorCode::Protocol, "invalid tool call arguments JSON")
				})?
			};
			if !arguments.is_object() {
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"tool call arguments must be an object",
				));
			}
			accumulator.arguments.clear();
			tool_calls.push(ToolCall { id: accumulator.id, name: accumulator.name, arguments });
		}
		if self.text.is_empty() && tool_calls.is_empty() {
			return Err(ApiError::new(ErrorCode::Protocol, "router returned an empty response"));
		}
		Ok(ModelResponse { text: self.text, tool_calls })
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use super::*;

	fn delta_sink() -> DeltaCallback {
		Arc::new(|_: String| {})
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
		assert_eq!(chunk.tool_call_deltas[0].index, 0);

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
}
