//! OpenAI-compatible SSE line parsing, framing and stream accumulation.
//!
//! Adapted from `crates/pi-agent/src/provider.rs` (`parse_sse_line`,
//! `sse_stream`, the OpenAI stream schema types and `StreamAssembler`) so the
//! router adapter reuses the proven provider transport parser instead of
//! keeping a second hand-written one. The error type, response limits and final
//! `ModelResponse` return shape are adapted to `aragent-engine`.

use std::pin::Pin;

use aragent_engine::{ApiError, ModelUsage, Result};
use futures::Stream;
use serde_json::Value;

/// Hard ceiling on one unterminated SSE line; a longer line is a protocol
/// error instead of unbounded buffering. Matches the former router bound.
pub(crate) const MAX_SSE_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Ceiling on accumulated assistant text plus tool-call fragments.
pub(crate) const MAX_SSE_ACCUMULATED_BYTES: usize = 4 * 1024 * 1024;

/// Delta chunk emitted by streaming completions.
#[derive(Debug, Clone)]
pub(crate) struct StreamChunk {
	pub content:              Option<String>,
	pub reasoning:            Option<String>,
	pub refusal:              Option<String>,
	pub tool_call_deltas:     Vec<ToolCallDelta>,
	pub usage:                Option<ModelUsage>,
	/// Native generation timing in milliseconds parsed from the frame's
	/// root or usage object (`timings.predicted_ms` or `eval_duration`
	/// ns); merged separately so root-level timings survive split frames.
	pub native_generation_ms: Option<u64>,
	pub is_done:              bool,
	pub stop_reason:          Option<StopReason>,
	pub finish_reason:        Option<String>,
	pub error_message:        Option<String>,
	/// In-band provider error carried by a frame that also carried
	/// choices/usage. The accumulator applies the frame's
	/// content/usage/tool deltas first (OMP
	/// `openai-completions.ts:1159+` processes the delta before the
	/// error throw at `:1395+`) and only then raises this.
	pub embedded_error:       Option<ApiError>,
}

/// Incremental delta for a tool call.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolCallDelta {
	/// Explicit provider `tool_calls[].index`, when present.
	pub index:             Option<usize>,
	/// Array offset for a multi-entry `tool_calls` delta whose entries omit
	/// `index`, so sibling calls stay isolated.
	pub fallback_index:    Option<usize>,
	pub id:                Option<String>,
	pub name:              Option<String>,
	/// String-form argument fragment (OpenAI contract), concatenated by
	/// the accumulator exactly as streamed.
	pub arguments_delta:   Option<String>,
	/// Non-string argument fragment (MiniMax-style hosts stream a formed
	/// JSON value instead of a string fragment). Mutually exclusive with
	/// `arguments_delta` per slot: object fragments deep-merge in the
	/// accumulator (OMP `openai-completions.ts:1282-1305`), mixing the
	/// two modes on one slot is a protocol error.
	pub arguments_object:  Option<Value>,
	/// Gemini `extra_content.google.thought_signature` carried by this
	/// delta, when the provider sent one; replayed verbatim by the
	/// router on the wire.
	pub thought_signature: Option<String>,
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

mod accumulator;
mod framing;
mod usage;

pub(crate) use accumulator::StreamAccumulator;
pub(crate) use framing::{parse_completion_json, parse_sse_line, sse_stream};
pub(crate) use usage::attach_usage_to_error;
#[cfg(test)]
use usage::parse_usage;

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use aragent_engine::{DeltaCallback, ErrorCode, ModelDelta};
	use futures::StreamExt;
	use serde_json::json;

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
	fn accumulator_captures_gemini_thought_signature() {
		let delta = delta_sink();
		let mut accumulator = StreamAccumulator::default();
		accumulator
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"write","arguments":"{}"},"extra_content":{"google":{"thought_signature":"sig-1"}}}]}}]}"#),
				&delta,
			)
			.expect("tool");
		// Last non-empty signature wins; an empty one must not clear it.
		accumulator
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"extra_content":{"google":{"thought_signature":"sig-2"}}}]}}]}"#),
				&delta,
			)
			.expect("sig");
		accumulator
			.push(
				parse(r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"extra_content":{"google":{"thought_signature":""}}}]}}]}"#),
				&delta,
			)
			.expect("empty sig");
		accumulator
			.push(parse("data: [DONE]"), &delta)
			.expect("done");
		let response = accumulator.finish().expect("response");
		assert_eq!(response.tool_calls[0].thought_signature.as_deref(), Some("sig-2"));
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
		assert_eq!(*recorded, vec![
			ModelDelta::ToolArguments {
				slot:            0,
				id:              Some("call-1".to_string()),
				name:            Some("write".to_string()),
				arguments_delta: "{\"path\":\"a\",\"content\":\"he".to_string(),
			},
			ModelDelta::ToolArguments {
				slot:            0,
				id:              Some("call-1".to_string()),
				name:            Some("write".to_string()),
				arguments_delta: "llo\"}".to_string(),
			},
		]);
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
	async fn sse_stream_split_mid_line_and_mid_utf8_char_matches_unsplit() {
		// `é` is 2 bytes and `→` is 3 bytes in UTF-8; split the
		// transport chunks inside both characters (and thus also
		// mid-line). The reassembled buffer must yield events
		// identical to the unsplit stream.
		let record = "data: {\"choices\":[{\"delta\":{\"content\":\"héllo→\"}}]}\n\ndata: [DONE]\n\n";
		let bytes = record.as_bytes();
		let mid_e = bytes
			.iter()
			.position(|byte| *byte == 0xc3)
			.expect("é lead byte")
			+ 1;
		let mid_arrow = bytes
			.iter()
			.position(|byte| *byte == 0xe2)
			.expect("→ lead byte")
			+ 1;
		let split_chunks = vec![
			Ok::<_, ApiError>(bytes[..mid_e].to_vec()),
			Ok(bytes[mid_e..mid_arrow].to_vec()),
			Ok(bytes[mid_arrow..].to_vec()),
		];
		let unsplit_chunks = vec![Ok::<_, ApiError>(bytes.to_vec())];

		async fn contents(chunks: Vec<Result<Vec<u8>>>) -> Vec<(Option<String>, bool)> {
			let mut stream = sse_stream(futures::stream::iter(chunks));
			let mut events = Vec::new();
			while let Some(chunk) = stream.next().await {
				let chunk = chunk.expect("parsed");
				events.push((chunk.content, chunk.is_done));
			}
			events
		}

		let split = contents(split_chunks).await;
		let unsplit = contents(unsplit_chunks).await;
		assert_eq!(split, unsplit, "split feeds must yield identical events");
		assert_eq!(split, vec![(Some("héllo→".to_string()), false), (None, true)]);
	}

	#[tokio::test]
	async fn sse_stream_chunk_ending_at_data_line_newline_does_not_panic() {
		// Regression: a transport chunk ending exactly at the newline
		// after a `data:` line must not clear the buffer before the
		// pending line range is sliced from it.
		let chunks = vec![
			Ok::<_, ApiError>(br#"data: {"choices":[{"delta":{"content":"hi"}}]}"#.to_vec()),
			Ok(b"\n".to_vec()),
			Ok(b"\n".to_vec()),
			Ok(b"data: [DONE]\n".to_vec()),
			Ok(b"\n".to_vec()),
		];
		let mut stream = sse_stream(futures::stream::iter(chunks));
		let mut events = Vec::new();
		while let Some(chunk) = stream.next().await {
			let chunk = chunk.expect("parsed");
			events.push((chunk.content, chunk.is_done));
		}
		assert_eq!(events, vec![(Some("hi".to_string()), false), (None, true)]);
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
		// Frame 2 is Responses-inclusive shape E (input_tokens_details
		// carries cached_tokens): input normalizes to 12 - 4 = 8
		// (write folded into input), cache_read=4, no separate write.
		assert_eq!(
			response.usage,
			Some(ModelUsage {
				input_tokens: Some(8),
				output_tokens: Some(6),
				cache_read_tokens: Some(4),
				cache_write_tokens: None,
				reasoning_tokens: None,
				..Default::default()
			})
		);
		let deltas = deltas.lock().expect("deltas").clone();
		assert_eq!(deltas, vec![
			ModelDelta::Reasoning("plan".to_string()),
			ModelDelta::Text("answer".to_string()),
		]);
	}

	#[test]
	fn accumulator_merges_split_usage_frames_per_field() {
		let delta = delta_sink();
		let mut accumulator = StreamAccumulator::default();
		accumulator
			.push(
				parse(
					r#"data: {"usage":{"prompt_tokens":10,"prompt_tokens_details":{"cached_tokens":3},"cache_creation_input_tokens":2}}"#,
				),
				&delta,
			)
			.expect("input frame");
		accumulator
			.push(
				parse(
					r#"data: {"usage":{"completion_tokens":5,"completion_tokens_details":{"reasoning_tokens":1}}}"#,
				),
				&delta,
			)
			.expect("output frame");
		accumulator
			.push(parse("data: [DONE]"), &delta)
			.expect("done");
		let response = accumulator.finish().expect("response");
		assert_eq!(
			response.usage,
			Some(ModelUsage {
				input_tokens: Some(7),
				output_tokens: Some(5),
				cache_read_tokens: Some(3),
				cache_write_tokens: None,
				reasoning_tokens: Some(1),
				..Default::default()
			})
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
		assert_eq!(anthropic, ModelUsage {
			input_tokens: Some(11),
			output_tokens: Some(2),
			cache_read_tokens: Some(9),
			cache_write_tokens: None,
			reasoning_tokens: None,
			..Default::default()
		});
		let aliases = parse_usage(Some(&json!({
			"input_tokens": 4,
			"output_tokens": 5,
			"cache_read_tokens": 8,
			"cache_write_tokens": 6,
		})))
		.expect("alias usage");
		assert_eq!(aliases, ModelUsage {
			input_tokens: Some(10),
			output_tokens: Some(5),
			cache_read_tokens: Some(8),
			cache_write_tokens: None,
			reasoning_tokens: None,
			..Default::default()
		});
		let top_cached = parse_usage(Some(&json!({
			"prompt_tokens": 20,
			"completion_tokens": 2,
			"cached_tokens": 5,
			"cache_creation_input_tokens": 3,
		})))
		.expect("top-level cached usage");
		assert_eq!(top_cached, ModelUsage {
			input_tokens: Some(15),
			output_tokens: Some(2),
			cache_read_tokens: Some(5),
			cache_write_tokens: None,
			reasoning_tokens: None,
			..Default::default()
		});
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
	fn parse_usage_gemini_and_top_level_cache_aliases() {
		// Gemini-native usageMetadata shape: promptTokenCount is
		// inclusive (cached subset inside), candidatesTokenCount is
		// output — disjoint normalization subtracts the cache read.
		let gemini = parse_usage(Some(&json!({
			"promptTokenCount": 20,
			"candidatesTokenCount": 2,
			"cachedContentTokenCount": 9,
		})))
		.expect("gemini usage");
		assert_eq!(gemini, ModelUsage {
			input_tokens: Some(11),
			output_tokens: Some(2),
			cache_read_tokens: Some(9),
			cache_write_tokens: None,
			reasoning_tokens: None,
			..Default::default()
		});
		// Compat-gateway top-level spellings: exclusive input_tokens
		// folds cache_creation into input; cache_read stays separate.
		let aliases = parse_usage(Some(&json!({
			"input_tokens": 4,
			"output_tokens": 5,
			"cache_read": 8,
			"cache_creation": 6,
		})))
		.expect("top-level cache alias usage");
		assert_eq!(aliases, ModelUsage {
			input_tokens: Some(10),
			output_tokens: Some(5),
			cache_read_tokens: Some(8),
			cache_write_tokens: None,
			reasoning_tokens: None,
			..Default::default()
		});
		// CamelCase cacheRead with an inclusive prompt: only the read is
		// subtracted (write folded into input).
		let camel = parse_usage(Some(&json!({
			"prompt_tokens": 20,
			"completion_tokens": 2,
			"cacheRead": 5,
			"cache_creation": 3,
		})))
		.expect("camelCase cache alias usage");
		assert_eq!(camel.input_tokens, Some(15));
		assert_eq!(camel.cache_read_tokens, Some(5));
		assert_eq!(camel.cache_write_tokens, None);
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
		assert_eq!(zero_skip.cache_write_tokens, None);
		assert_eq!(zero_skip.input_tokens, Some(200));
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
		assert_eq!(blocked.cache_write_tokens, None);
		assert_eq!(blocked.input_tokens, Some(200));
		// Miss-only: the miss is the write counter, folded into input so
		// input stays the full prompt total.
		let miss_only = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"prompt_cache_miss_tokens": 200,
		})))
		.expect("miss-only usage");
		assert_eq!(miss_only.cache_write_tokens, None);
		assert_eq!(miss_only.input_tokens, Some(1000));
		// A zero detail write count must not block top-level fallback.
		let zero_detail = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"cached_tokens": 800,
			"prompt_tokens_details": {"cache_write_tokens": 0},
			"cache_creation_input_tokens": 100,
		})))
		.expect("zero-detail usage");
		assert_eq!(zero_detail.cache_write_tokens, None);
		assert_eq!(zero_detail.input_tokens, Some(200));
		// A defined zero detail write blocks the DeepSeek miss
		// fallback: write resolves to 0 and input is prompt-cached,
		// not prompt-cached-miss ≈ 0.
		let deepseek_zero_detail = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"prompt_cache_hit_tokens": 800,
			"prompt_cache_miss_tokens": 200,
			"prompt_tokens_details": {"cached_tokens": 800, "cache_write_tokens": 0},
		})))
		.expect("deepseek zero-detail usage");
		assert_eq!(deepseek_zero_detail.cache_read_tokens, Some(800));
		assert_eq!(deepseek_zero_detail.cache_write_tokens, None);
		assert_eq!(deepseek_zero_detail.input_tokens, Some(200));
		// Mirror: a defined zero TOP-LEVEL write also blocks the
		// miss fallback (reviewer P2) — write resolves to 0, input is
		// prompt-hit, not prompt-hit-miss ≈ 0.
		let deepseek_zero_top = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"prompt_cache_hit_tokens": 800,
			"prompt_cache_miss_tokens": 200,
			"cache_write_tokens": 0,
		})))
		.expect("deepseek zero-top usage");
		assert_eq!(deepseek_zero_top.cache_read_tokens, Some(800));
		assert_eq!(deepseek_zero_top.cache_write_tokens, None);
		assert_eq!(deepseek_zero_top.input_tokens, Some(200));
		// Shape F (defense-in-depth): exclusive prompt == miss with a
		// positive hit — input stays verbatim, never miss-as-write.
		let exclusive = parse_usage(Some(&json!({
			"prompt_tokens": 200,
			"completion_tokens": 5,
			"prompt_cache_hit_tokens": 800,
			"prompt_cache_miss_tokens": 200,
		})))
		.expect("exclusive-prompt usage");
		assert_eq!(exclusive.cache_read_tokens, Some(800));
		assert_eq!(exclusive.cache_write_tokens, None);
		assert_eq!(exclusive.input_tokens, Some(200));
		// Shape F+explicit write: an Anthropic-mapped exclusive prompt
		// carrying cache_creation folds the write into input (never
		// dropped, never a separate counter).
		let exclusive_write = parse_usage(Some(&json!({
			"prompt_tokens": 200,
			"completion_tokens": 5,
			"prompt_cache_hit_tokens": 800,
			"prompt_cache_miss_tokens": 200,
			"cache_creation_input_tokens": 50,
		})))
		.expect("exclusive-prompt explicit-write usage");
		assert_eq!(exclusive_write.cache_read_tokens, Some(800));
		assert_eq!(exclusive_write.cache_write_tokens, None);
		assert_eq!(exclusive_write.input_tokens, Some(250));
		// Shape E: Responses-native inclusive input_tokens with
		// input_tokens_details — subtract only read; write is folded
		// into input.
		let responses = parse_usage(Some(&json!({
			"input_tokens": 1000,
			"output_tokens": 5,
			"input_tokens_details": {"cached_tokens": 800, "cache_write_tokens": 100},
		})))
		.expect("responses usage");
		assert_eq!(responses.cache_read_tokens, Some(800));
		assert_eq!(responses.cache_write_tokens, None);
		assert_eq!(responses.input_tokens, Some(200));
		// Shape D guard: Anthropic exclusive trio (no details object):
		// cache_creation folds into input_tokens.
		let anthropic = parse_usage(Some(&json!({
			"input_tokens": 200,
			"output_tokens": 5,
			"cache_read_input_tokens": 800,
			"cache_creation_input_tokens": 100,
		})))
		.expect("anthropic usage");
		assert_eq!(anthropic.input_tokens, Some(300));
		assert_eq!(anthropic.cache_read_tokens, Some(800));
		assert_eq!(anthropic.cache_write_tokens, None);
		// B2 variant: hit only inside prompt_tokens_details (top-level
		// hit stripped) still selects the DeepSeek branch.
		let details_hit = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"prompt_tokens_details": {"cached_tokens": 800},
			"prompt_cache_miss_tokens": 200,
		})))
		.expect("details-hit usage");
		assert_eq!(details_hit.cache_read_tokens, Some(800));
		assert_eq!(details_hit.cache_write_tokens, None);
		assert_eq!(details_hit.input_tokens, Some(200));
		// Shape F-details variant: exclusive prompt==miss with the hit
		// ONLY inside prompt_tokens_details (top-level stripped) —
		// detection must use the details hit too (pass-2 residual).
		let exclusive_details = parse_usage(Some(&json!({
			"prompt_tokens": 200,
			"completion_tokens": 5,
			"prompt_tokens_details": {"cached_tokens": 800},
			"prompt_cache_miss_tokens": 200,
		})))
		.expect("exclusive-details usage");
		assert_eq!(exclusive_details.cache_read_tokens, Some(800));
		assert_eq!(exclusive_details.cache_write_tokens, None);
		assert_eq!(exclusive_details.input_tokens, Some(200));
		// Zero top-level hit must not shadow a positive details hit:
		// exclusive detection resolves hit_any first-positive (800),
		// so input stays the verbatim exclusive prompt (200), never
		// saturating_sub(800) = 0 (RevRustTokensA nit 1).
		let zero_shadow = parse_usage(Some(&json!({
			"prompt_tokens": 200,
			"completion_tokens": 5,
			"prompt_tokens_details": {"cached_tokens": 800},
			"prompt_cache_hit_tokens": 0,
			"prompt_cache_miss_tokens": 200,
		})))
		.expect("zero-shadow-hit usage");
		assert_eq!(zero_shadow.cache_read_tokens, Some(800));
		assert_eq!(zero_shadow.cache_write_tokens, None);
		assert_eq!(zero_shadow.input_tokens, Some(200));
	}

	#[test]
	fn parse_usage_zero_prompt_keeps_exclusive_input_tokens() {
		// A translator-synthesized `prompt_tokens: 0` must not shadow a
		// positive exclusive `input_tokens`; the cache write folds into
		// input and the cache read stays separate.
		let zero_prompt = parse_usage(Some(&json!({
			"prompt_tokens": 0,
			"input_tokens": 42,
			"output_tokens": 3,
			"cache_read_input_tokens": 10,
			"cache_creation_input_tokens": 5,
		})))
		.expect("zero-prompt usage");
		assert_eq!(zero_prompt.input_tokens, Some(47));
		assert_eq!(zero_prompt.cache_read_tokens, Some(10));
		assert_eq!(zero_prompt.cache_write_tokens, None);
		assert_eq!(zero_prompt.output_tokens, Some(3));

		// A zero prompt next to inclusive details clamps the read
		// subtraction to the exclusive input value.
		let zero_prompt_details = parse_usage(Some(&json!({
			"prompt_tokens": 0,
			"input_tokens": 42,
			"input_tokens_details": {"cached_tokens": 60},
		})))
		.expect("zero-prompt responses usage");
		assert_eq!(zero_prompt_details.input_tokens, Some(0));
		assert_eq!(zero_prompt_details.cache_read_tokens, Some(60));

		// With no other count, a defined zero still reports input zero.
		let zero_only = parse_usage(Some(&json!({
			"prompt_tokens": 0,
			"completion_tokens": 1,
		})))
		.expect("zero-only usage");
		assert_eq!(zero_only.input_tokens, Some(0));
	}

	#[test]
	fn parse_usage_creation_detail_spelling_and_first_positive_output_reasoning() {
		// Anthropic-dialect detail spelling `cache_creation_tokens`
		// (CPA accepts it at openai_claude_response.go:1045): the
		// write counter is folded into input, like `cache_write_tokens`.
		let creation_detail = parse_usage(Some(&json!({
			"prompt_tokens": 1000,
			"completion_tokens": 5,
			"prompt_tokens_details": {"cached_tokens": 800, "cache_creation_tokens": 100},
		})))
		.expect("creation-detail usage");
		assert_eq!(creation_detail.cache_read_tokens, Some(800));
		assert_eq!(creation_detail.cache_write_tokens, None);
		assert_eq!(creation_detail.input_tokens, Some(200));
		// Same spelling inside `input_tokens_details` (Responses
		// shape): inclusive input subtracts only read (write folded
		// into input).
		let responses_creation = parse_usage(Some(&json!({
			"input_tokens": 1000,
			"output_tokens": 5,
			"input_tokens_details": {"cached_tokens": 800, "cache_creation_tokens": 100},
		})))
		.expect("responses-creation usage");
		assert_eq!(responses_creation.cache_write_tokens, None);
		assert_eq!(responses_creation.input_tokens, Some(200));
		// Responses shape with ONLY the creation detail (no cached
		// key): detection must still flip to inclusive subtraction
		// (read=0) and keep the write folded inside input.
		let responses_creation_only = parse_usage(Some(&json!({
			"input_tokens": 1000,
			"output_tokens": 5,
			"input_tokens_details": {"cache_creation_tokens": 100},
		})))
		.expect("responses-creation-only usage");
		assert_eq!(responses_creation_only.cache_read_tokens, None);
		assert_eq!(responses_creation_only.cache_write_tokens, None);
		assert_eq!(responses_creation_only.input_tokens, Some(1000));
		// First-positive output: a zero `completion_tokens` must not
		// shadow a positive `output_tokens`.
		let output_zero = parse_usage(Some(&json!({
			"prompt_tokens": 10,
			"completion_tokens": 0,
			"output_tokens": 7,
		})))
		.expect("output zero-shadow usage");
		assert_eq!(output_zero.output_tokens, Some(7));
		// Responses-API reasoning detail spelling.
		let reasoning_detail = parse_usage(Some(&json!({
			"prompt_tokens": 10,
			"completion_tokens": 12,
			"output_tokens_details": {"reasoning_tokens": 4},
		})))
		.expect("reasoning-detail usage");
		assert_eq!(reasoning_detail.reasoning_tokens, Some(4));
		// A zero nested reasoning count must not shadow the positive
		// top-level counter.
		let reasoning_zero = parse_usage(Some(&json!({
			"prompt_tokens": 10,
			"completion_tokens": 12,
			"completion_tokens_details": {"reasoning_tokens": 0},
			"reasoning_tokens": 9,
		})))
		.expect("reasoning zero-shadow usage");
		assert_eq!(reasoning_zero.reasoning_tokens, Some(9));
	}

	#[test]
	fn parse_completion_json_collects_reasoning_and_usage() {
		let body = br#"{"id":"chatcmpl-1","choices":[{"index":0,"message":{"role":"assistant","content":"answer","reasoning_text":"think"},"finish_reason":"stop"}],"usage":{"prompt_tokens":11,"completion_tokens":7,"prompt_tokens_details":{"cached_tokens":2},"cache_creation_input_tokens":1}}"#;
		let chunk = parse_completion_json(body).expect("chunk");
		assert_eq!(chunk.reasoning.as_deref(), Some("think"));
		let usage = chunk.usage.clone().expect("usage");
		assert_eq!(usage, ModelUsage {
			input_tokens: Some(9),
			output_tokens: Some(7),
			cache_read_tokens: Some(2),
			cache_write_tokens: None,
			reasoning_tokens: None,
			..Default::default()
		});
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
			(
				r#"data: {"error":{"type":"SERVICE_UNAVAILABLE","message":"down"}}"#,
				ErrorCode::Unavailable,
			),
			(r#"data: {"error":{"type":"INTERNAL","message":"oops"}}"#, ErrorCode::Unavailable),
			(r#"data: {"error":{"code":"internal_error","message":"oops"}}"#, ErrorCode::Unavailable),
			(
				r#"data: {"error":{"type":"TOO_MANY_REQUESTS","message":"slow down"}}"#,
				ErrorCode::RateLimited,
			),
			(r#"data: {"error":{"code":429,"message":"slow down"}}"#, ErrorCode::RateLimited),
			(r#"data: {"error":{"type":"REQUEST_TIMEOUT","message":"late"}}"#, ErrorCode::Timeout),
			(
				r#"data: {"error":{"type":"invalid_request_error","message":"bad"}}"#,
				ErrorCode::Protocol,
			),
		];
		for (line, expected) in cases {
			let err = parse_sse_line(line)
				.expect("some")
				.expect_err("error frame");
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
		let usage = err
			.details
			.as_ref()
			.expect("details")
			.get("usage")
			.expect("usage detail");
		assert_eq!(usage["input_tokens"], 60);
		assert_eq!(usage["output_tokens"], 5);
		assert_eq!(usage["cache_read_tokens"], 40);
		assert!(usage.get("cache_write_tokens").is_none());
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
		assert_eq!(deltas.lock().expect("deltas").clone(), vec![ModelDelta::Text(
			"kept".to_string()
		)]);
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
		assert_eq!(deltas.lock().expect("deltas").clone(), vec![
			ModelDelta::Reasoning("plan".to_string()),
			ModelDelta::Reasoning(" more".to_string()),
			ModelDelta::Text("answer".to_string()),
		]);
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
		reasoning_only
			.push(parse("data: [DONE]"), &delta)
			.expect("done");
		let response = reasoning_only
			.finish()
			.expect("DONE-only reasoning-only is benign");
		assert_eq!(response.reasoning, "thinking");

		// Without DONE, an empty accumulation still errors.
		let err = StreamAccumulator::default()
			.finish()
			.expect_err("no terminal event");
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

	#[test]
	fn parse_usage_extracts_native_generation_timings_or_none() {
		let predicted = parse_usage(Some(&json!({
			"prompt_tokens": 10,
			"completion_tokens": 4,
			"timings": {"predicted_ms": 123.6},
			"eval_duration": 9_000_000_000u64,
		})))
		.expect("predicted timing usage");
		assert_eq!(predicted.generation_ms, Some(124), "predicted_ms wins and rounds to ms");

		let ollama = parse_usage(Some(&json!({
			"prompt_tokens": 10,
			"completion_tokens": 4,
			"eval_duration": 2_500_000_000u64,
		})))
		.expect("ollama timing usage");
		assert_eq!(ollama.generation_ms, Some(2_500), "eval_duration ns converts to ms");

		for malformed in [
			json!({"prompt_tokens": 1, "timings": {"predicted_ms": -5}}),
			json!({"prompt_tokens": 1, "timings": {"predicted_ms": "oops"}}),
			json!({"prompt_tokens": 1, "timings": []}),
			json!({"prompt_tokens": 1, "eval_duration": -1}),
			json!({"prompt_tokens": 1, "eval_duration": "slow"}),
		] {
			let parsed = parse_usage(Some(&malformed)).expect("usage still parses");
			assert_eq!(parsed.generation_ms, None, "malformed timing stays None: {malformed}");
		}
		let absent = parse_usage(Some(&json!({"prompt_tokens": 1, "completion_tokens": 1})))
			.expect("usage without timing");
		assert_eq!(absent.generation_ms, None);
	}

	#[test]
	fn accumulator_merges_root_timing_and_choice_usage_timing() {
		let delta = delta_sink();
		let mut root = StreamAccumulator::default();
		root
			.push(
				parse(
					r#"data: {"choices":[{"delta":{"content":"hi"}}],"timings":{"predicted_ms":432.4}}"#,
				),
				&delta,
			)
			.expect("timing frame");
		root.push(parse("data: [DONE]"), &delta).expect("done");
		let response = root.finish().expect("response");
		assert_eq!(
			response
				.usage
				.expect("timing-only usage created")
				.generation_ms,
			Some(432)
		);

		let mut split = StreamAccumulator::default();
		split
			.push(parse(r#"data: {"usage":{"prompt_tokens":7,"completion_tokens":3}}"#), &delta)
			.expect("usage frame");
		split
			.push(
				parse(
					r#"data: {"choices":[{"delta":{"content":"ok"},"usage":{"eval_duration":1500000000}}],"timings":{"predicted_ms":250}}"#,
				),
				&delta,
			)
			.expect("final timing frame");
		split.push(parse("data: [DONE]"), &delta).expect("done");
		let usage = split
			.finish()
			.expect("split response")
			.usage
			.expect("usage");
		assert_eq!(usage.input_tokens, Some(7));
		assert_eq!(usage.output_tokens, Some(3));
		assert_eq!(usage.generation_ms, Some(250), "root timing wins over usage timing");

		let mut choice_only = StreamAccumulator::default();
		choice_only
			.push(
				parse(
					r#"data: {"choices":[{"delta":{"content":"x"},"usage":{"completion_tokens":2,"timings":{"predicted_ms":77}}}]}"#,
				),
				&delta,
			)
			.expect("choice usage timing");
		choice_only
			.push(parse("data: [DONE]"), &delta)
			.expect("done");
		let usage = choice_only
			.finish()
			.expect("response")
			.usage
			.expect("usage");
		assert_eq!(usage.output_tokens, Some(2));
		assert_eq!(usage.generation_ms, Some(77));
	}

	#[test]
	fn parse_completion_json_and_sse_keep_absent_or_malformed_timings_none() {
		let body = br#"{"choices":[{"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}],"timings":{"predicted_ms":-1},"eval_duration":"bad"}"#;
		let chunk = parse_completion_json(body).expect("chunk");
		assert_eq!(chunk.native_generation_ms, None);
		let response = {
			let mut accumulator = StreamAccumulator::default();
			accumulator.push(chunk, &delta_sink()).expect("push");
			accumulator.finish().expect("response")
		};
		assert_eq!(response.usage, None, "no timing means no usage record invented");

		let chunk = parse(
			r#"data: {"choices":[{"delta":{"content":"hi"}}],"usage":{"completion_tokens":2},"timings":{"predicted_ms":"bad"},"eval_duration":-3}"#,
		);
		assert_eq!(chunk.native_generation_ms, None);
		assert_eq!(
			chunk.usage.as_ref().and_then(|usage| usage.generation_ms),
			None,
			"malformed root timing never leaks into usage"
		);

		let body = br#"{"choices":[{"message":{"role":"assistant","content":"hi"},"finish_reason":"stop"}],"timings":{"predicted_ms":321}}"#;
		let chunk = parse_completion_json(body).expect("completion chunk");
		assert_eq!(chunk.native_generation_ms, Some(321));
		let mut accumulator = StreamAccumulator::default();
		accumulator.push(chunk, &delta_sink()).expect("push");
		let response = accumulator.finish().expect("response");
		assert_eq!(response.usage.expect("timing usage").generation_ms, Some(321));
	}
}
