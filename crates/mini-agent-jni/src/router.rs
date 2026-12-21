use std::{
	collections::{BTreeMap, HashSet},
	sync::{Arc, LazyLock},
	time::Duration,
};

use async_trait::async_trait;
use futures::StreamExt;
use mini_agent::{
	ApiError, CancelSignal, DeltaCallback, ErrorCode, Message, MessageRole, ModelGateway, ModelInfo,
	ModelRequest, ModelResponse, Result, ToolCall, is_cancelled, wait_cancelled,
};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};

static TLS_PROVIDER: LazyLock<()> = LazyLock::new(|| {
	let _ = rustls::crypto::ring::default_provider().install_default();
});

static TLS_CONFIG: LazyLock<rustls::ClientConfig> = LazyLock::new(|| {
	let _ = *TLS_PROVIDER;
	let mut roots = rustls::RootCertStore::empty();
	roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
	let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
		rustls::crypto::ring::default_provider(),
	))
	.with_safe_default_protocol_versions()
	.expect("safe TLS versions")
	.with_root_certificates(roots)
	.with_no_client_auth();
	config.alpn_protocols = vec![b"http/1.1".to_vec()];
	config
});

#[derive(Debug, Clone)]
pub struct RouterConfig {
	pub base_url: String,
	api_key: String,
}

impl RouterConfig {
	pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Result<Self> {
		let base_url = base_url.into().trim().trim_end_matches('/').to_string();
		let api_key = api_key.into().trim().to_string();
		if api_key.is_empty() || api_key.contains('\r') || api_key.contains('\n') {
			return Err(ApiError::invalid_request("router API key is required"));
		}
		validate_loopback_base_url(&base_url)?;
		Ok(Self { base_url, api_key })
	}
}

fn validate_loopback_base_url(base_url: &str) -> Result<()> {
	let url =
		Url::parse(base_url).map_err(|_| ApiError::invalid_request("invalid router base URL"))?;
	if !matches!(url.scheme(), "http" | "https") {
		return Err(ApiError::invalid_request("router base URL must use http or https"));
	}
	if url.query().is_some()
		|| url.fragment().is_some()
		|| url.username() != ""
		|| url.password().is_some()
	{
		return Err(ApiError::invalid_request(
			"router base URL must not contain credentials, query or fragment",
		));
	}
	if url.path() != "/" && !url.path().is_empty() {
		return Err(ApiError::invalid_request("router base URL must be a root URL"));
	}
	let host = url.host_str().unwrap_or_default();
	let host = host.trim_start_matches('[').trim_end_matches(']');
	let loopback = host.eq_ignore_ascii_case("localhost")
		|| host
			.parse::<std::net::IpAddr>()
			.is_ok_and(|ip| ip.is_loopback());
	if !loopback {
		return Err(ApiError::invalid_request("router base URL is allowed only for loopback hosts"));
	}
	Ok(())
}

pub struct RouterModelGateway {
	config: RouterConfig,
	client: reqwest::Client,
}

impl RouterModelGateway {
	pub fn new(config: RouterConfig) -> Result<Self> {
		validate_loopback_base_url(&config.base_url)?;
		let _ = *TLS_PROVIDER;
		let client = reqwest::Client::builder()
			.use_preconfigured_tls(TLS_CONFIG.clone())
			.no_proxy()
			.redirect(reqwest::redirect::Policy::none())
			.connect_timeout(Duration::from_secs(10))
			.build()
			.map_err(|error| ApiError::internal(format!("HTTP client build failed: {error}")))?;
		Ok(Self { config, client })
	}

	fn endpoint(&self, path: &str) -> String {
		format!("{}{}", self.config.base_url, path)
	}

	fn request(&self, method: reqwest::Method, path: &str) -> Result<reqwest::RequestBuilder> {
		let mut builder = self.client.request(method, self.endpoint(path));
		let value =
			reqwest::header::HeaderValue::from_str(&format!("Bearer {}", self.config.api_key))
				.map_err(|_| {
					ApiError::invalid_request("router API key contains invalid header characters")
				})?;
		builder = builder.header(reqwest::header::AUTHORIZATION, value);
		Ok(builder)
	}

	async fn send_cancellable(
		&self,
		request: reqwest::RequestBuilder,
		cancel: &CancelSignal,
	) -> Result<reqwest::Response> {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		let mut cancel_watch = cancel.clone();
		let response = tokio::select! {
			result = tokio::time::timeout(RESPONSE_HEADER_TIMEOUT, request.send()) => match result {
				Ok(response) => response.map_err(|error| {
					request_error("router request failed", error)
				})?,
				Err(_) => {
					return Err(ApiError::new(
						ErrorCode::Timeout,
						"router response headers timed out",
					));
				},
			},
			_ = wait_cancelled(&mut cancel_watch) => return Err(ApiError::cancelled()),
		};
		let status = response.status();
		if !status.is_success() {
			return Err(status_error(status));
		}
		Ok(response)
	}
}

#[async_trait]
impl ModelGateway for RouterModelGateway {
	async fn list_models(&self) -> Result<Vec<ModelInfo>> {
		tokio::time::timeout(LIST_MODELS_TIMEOUT, self.list_models_inner())
			.await
			.map_err(|_| ApiError::new(ErrorCode::Timeout, "router model list timed out"))?
	}

	async fn stream(
		&self,
		request: ModelRequest,
		cancel: CancelSignal,
		on_delta: DeltaCallback,
	) -> Result<ModelResponse> {
		let body = chat_request_body(&request)?;
		let request_builder = self
			.request(reqwest::Method::POST, "/v1/chat/completions")?
			.json(&body);
		let response = self.send_cancellable(request_builder, &cancel).await?;
		let mut stream = response.bytes_stream();
		let mut parser = SseParser::default();
		let mut cancel_watch = cancel.clone();
		loop {
			let next = tokio::select! {
				item = tokio::time::timeout(STREAM_IDLE_TIMEOUT, stream.next()) => match item {
					Ok(item) => item,
					Err(_) => {
						return Err(ApiError::new(
							ErrorCode::Timeout,
							"router stream timed out waiting for data",
						));
					},
				},
				_ = wait_cancelled(&mut cancel_watch) => return Err(ApiError::cancelled()),
			};
			let Some(chunk) = next else { break };
			let chunk = chunk.map_err(|error| request_error("router stream failed", error))?;
			parser.feed(&chunk, &on_delta)?;
			if parser.done {
				break;
			}
		}
		if !parser.done {
			parser.process_leftover(&on_delta)?;
		}
		if !parser.done {
			return Err(ApiError::new(ErrorCode::Protocol, "router stream ended without [DONE]"));
		}
		parser.finish()
	}
}

const MAX_MODELS_BYTES: usize = 4 * 1024 * 1024;
const LIST_MODELS_TIMEOUT: Duration = Duration::from_secs(30);
const RESPONSE_HEADER_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

fn request_error(context: &str, error: reqwest::Error) -> ApiError {
	let code = if error.is_timeout() {
		ErrorCode::Timeout
	} else {
		ErrorCode::Network
	};
	ApiError::new(code, format!("{context}: {error}"))
}

impl RouterModelGateway {
	async fn list_models_inner(&self) -> Result<Vec<ModelInfo>> {
		let response = self
			.request(reqwest::Method::GET, "/v1/models")?
			.send()
			.await
			.map_err(|error| request_error("router request failed", error))?;
		let status = response.status();
		if !status.is_success() {
			return Err(status_error(status));
		}
		if response
			.content_length()
			.is_some_and(|length| length > MAX_MODELS_BYTES as u64)
		{
			return Err(ApiError::new(ErrorCode::Protocol, "router model list is too large"));
		}
		let mut stream = response.bytes_stream();
		let mut body = Vec::new();
		while let Some(chunk) = stream.next().await {
			let chunk = chunk.map_err(|error| request_error("router response failed", error))?;
			if body.len().saturating_add(chunk.len()) > MAX_MODELS_BYTES {
				return Err(ApiError::new(ErrorCode::Protocol, "router model list is too large"));
			}
			body.extend_from_slice(&chunk);
		}
		parse_models(&body)
	}
}

fn parse_models(body: &[u8]) -> Result<Vec<ModelInfo>> {
	let parsed: ModelsResponse = serde_json::from_slice(body)
		.map_err(|_| ApiError::new(ErrorCode::Protocol, "invalid router model list JSON"))?;
	Ok(parsed
		.data
		.into_iter()
		.map(|entry| ModelInfo { id: entry.id })
		.collect())
}

#[derive(Debug, Deserialize)]
struct ModelsResponse {
	data: Vec<ModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
	id: String,
}

fn status_error(status: reqwest::StatusCode) -> ApiError {
	let code = match status.as_u16() {
		401 | 403 => ErrorCode::AuthRejected,
		404 => ErrorCode::NotFound,
		408 | 504 => ErrorCode::Timeout,
		409 => ErrorCode::Conflict,
		429 => ErrorCode::RateLimited,
		400..=499 => ErrorCode::InvalidRequest,
		500..=599 => ErrorCode::Unavailable,
		_ => ErrorCode::Protocol,
	};
	ApiError::new(code, format!("router returned HTTP {}", status.as_u16()))
}

fn chat_request_body(request: &ModelRequest) -> Result<Value> {
	if request.model.trim().is_empty() {
		return Err(ApiError::invalid_request("model must not be empty"));
	}
	let messages = request
		.messages
		.iter()
		.map(wire_message)
		.collect::<Vec<_>>();
	let tools = request
		.tools
		.iter()
		.map(|tool| {
			json!({
				"type": "function",
				"function": {
					"name": tool.name,
					"description": tool.description,
					"parameters": tool.parameters
				}
			})
		})
		.collect::<Vec<_>>();
	let mut body = json!({
		"model": request.model,
		"stream": true,
		"messages": messages,
	});
	if !tools.is_empty() {
		body["tools"] = Value::Array(tools);
		body["tool_choice"] = json!("auto");
	}
	Ok(body)
}

fn wire_message(message: &Message) -> Value {
	let role = match message.role {
		MessageRole::System => "system",
		MessageRole::User => "user",
		MessageRole::Assistant => "assistant",
		MessageRole::Tool => "tool",
	};
	let mut value = json!({
		"role": role,
		"content": message.text,
	});
	if message.role == MessageRole::Assistant && !message.tool_calls.is_empty() {
		let calls = message
			.tool_calls
			.iter()
			.map(|call| {
				json!({
					"id": call.id,
					"type": "function",
					"function": {
						"name": call.name,
						"arguments": serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".to_string())
					}
				})
			})
			.collect::<Vec<_>>();
		value["tool_calls"] = Value::Array(calls);
	}
	if message.role == MessageRole::Tool
		&& let Some(call_id) = &message.tool_call_id
	{
		value["tool_call_id"] = json!(call_id);
	}
	value
}

#[derive(Default)]
struct ToolCallAccumulator {
	id: String,
	name: String,
	arguments: String,
}

#[derive(Default)]
struct SseParser {
	buffer: Vec<u8>,
	pending_data: String,
	text: String,
	tool_calls: BTreeMap<usize, ToolCallAccumulator>,
	accumulated: usize,
	done: bool,
}

const MAX_SSE_BUFFER: usize = 4 * 1024 * 1024;
const MAX_SSE_ACCUMULATED: usize = 4 * 1024 * 1024;

impl SseParser {
	fn add_accumulated(&mut self, bytes: usize) -> Result<()> {
		self.accumulated = self.accumulated.saturating_add(bytes);
		if self.accumulated > MAX_SSE_ACCUMULATED {
			return Err(ApiError::new(ErrorCode::Protocol, "router response is too large"));
		}
		Ok(())
	}

	fn feed(&mut self, bytes: &[u8], on_delta: &DeltaCallback) -> Result<()> {
		self.buffer.extend_from_slice(bytes);
		if self.buffer.len() > MAX_SSE_BUFFER {
			return Err(ApiError::new(ErrorCode::Protocol, "router SSE line is too large"));
		}
		while let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') {
			let line: Vec<u8> = self.buffer.drain(..=position).collect();
			self.process_line(&line, on_delta)?;
			if self.done {
				break;
			}
		}
		Ok(())
	}

	fn process_leftover(&mut self, on_delta: &DeltaCallback) -> Result<()> {
		if !self.buffer.is_empty() {
			let line = std::mem::take(&mut self.buffer);
			self.process_line(&line, on_delta)?;
		}
		if !self.done && !self.pending_data.is_empty() {
			let block = std::mem::take(&mut self.pending_data);
			self.dispatch_data(&block, on_delta)?;
		}
		Ok(())
	}

	fn process_line(&mut self, raw: &[u8], on_delta: &DeltaCallback) -> Result<()> {
		let mut line = raw;
		if let Some(stripped) = line.strip_suffix(b"\n") {
			line = stripped;
		}
		if let Some(stripped) = line.strip_suffix(b"\r") {
			line = stripped;
		}
		if line.is_empty() {
			if !self.pending_data.is_empty() {
				let block = std::mem::take(&mut self.pending_data);
				self.dispatch_data(&block, on_delta)?;
			}
			return Ok(());
		}
		if line.starts_with(b":") {
			return Ok(());
		}
		let line = std::str::from_utf8(line)
			.map_err(|_| ApiError::new(ErrorCode::Protocol, "router SSE line is not UTF-8"))?;
		if let Some(data) = line.strip_prefix("data:") {
			let data = data.strip_prefix(' ').unwrap_or(data);
			self.push_data_line(data, on_delta)
		} else if line.starts_with("event:") || line.starts_with("id:") || line.starts_with("retry:")
		{
			Ok(())
		} else {
			Err(ApiError::new(ErrorCode::Protocol, "malformed router SSE line"))
		}
	}

	fn push_data_line(&mut self, data: &str, on_delta: &DeltaCallback) -> Result<()> {
		if data.trim() == "[DONE]" {
			if !self.pending_data.is_empty() {
				let block = std::mem::take(&mut self.pending_data);
				self.dispatch_data(&block, on_delta)?;
			}
			self.done = true;
			return Ok(());
		}
		if !self.pending_data.is_empty() {
			if serde_json::from_str::<Value>(&self.pending_data).is_ok() {
				let block = std::mem::take(&mut self.pending_data);
				self.dispatch_data(&block, on_delta)?;
			} else {
				self.pending_data.push('\n');
				self.pending_data.push_str(data);
				return Ok(());
			}
		}
		self.pending_data.push_str(data);
		Ok(())
	}

	fn dispatch_data(&mut self, data: &str, on_delta: &DeltaCallback) -> Result<()> {
		if data.trim() == "[DONE]" {
			self.done = true;
			return Ok(());
		}
		let value: Value = serde_json::from_str(data)
			.map_err(|_| ApiError::new(ErrorCode::Protocol, "invalid router SSE JSON"))?;
		let Some(object) = value.as_object() else {
			return Err(ApiError::new(ErrorCode::Protocol, "router SSE frame must be a JSON object"));
		};
		if let Some(error) = object.get("error").filter(|value| !value.is_null()) {
			let message = error
				.get("message")
				.and_then(Value::as_str)
				.or_else(|| error.as_str())
				.unwrap_or("router stream error");
			return Err(ApiError::new(ErrorCode::Protocol, truncate_message(message)));
		}
		let choices = object
			.get("choices")
			.and_then(Value::as_array)
			.ok_or_else(|| ApiError::new(ErrorCode::Protocol, "router SSE frame missing choices"))?;
		let Some(choice) = choices.first() else {
			return Ok(());
		};
		let choice = choice.as_object().ok_or_else(|| {
			ApiError::new(ErrorCode::Protocol, "router SSE choice must be an object")
		})?;
		let delta = choice
			.get("delta")
			.and_then(Value::as_object)
			.ok_or_else(|| ApiError::new(ErrorCode::Protocol, "router SSE frame missing delta"))?;
		match delta.get("content") {
			None | Some(Value::Null) => {},
			Some(Value::String(content)) => {
				if !content.is_empty() {
					self.add_accumulated(content.len())?;
					self.text.push_str(content);
					on_delta(content.clone());
				}
			},
			Some(_) => {
				return Err(ApiError::new(ErrorCode::Protocol, "router SSE content must be a string"));
			},
		}
		match delta.get("tool_calls") {
			None | Some(Value::Null) => {},
			Some(Value::Array(calls)) => {
				for call in calls {
					let call = call.as_object().ok_or_else(|| {
						ApiError::new(ErrorCode::Protocol, "router SSE tool call must be an object")
					})?;
					let index = match call.get("index") {
						None | Some(Value::Null) => 0usize,
						Some(value) => value.as_u64().ok_or_else(|| {
							ApiError::new(
								ErrorCode::Protocol,
								"router SSE tool call index must be an integer",
							)
						})? as usize,
					};
					let id = optional_string_field(call, "id")?;
					let function = match call.get("function") {
						None | Some(Value::Null) => None,
						Some(Value::Object(map)) => Some(map),
						Some(_) => {
							return Err(ApiError::new(
								ErrorCode::Protocol,
								"router SSE tool call function must be an object",
							));
						},
					};
					let name = match function {
						Some(map) => optional_string_field(map, "name")?,
						None => None,
					};
					let arguments = match function {
						Some(map) => optional_string_field(map, "arguments")?,
						None => None,
					};
					let added =
						id.map_or(0, str::len) + name.map_or(0, str::len) + arguments.map_or(0, str::len);
					self.add_accumulated(added)?;
					let entry = self.tool_calls.entry(index).or_default();
					if let Some(id) = id {
						entry.id.push_str(id);
					}
					if let Some(name) = name {
						entry.name.push_str(name);
					}
					if let Some(arguments) = arguments {
						entry.arguments.push_str(arguments);
					}
				}
			},
			Some(_) => {
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"router SSE tool_calls must be an array",
				));
			},
		}
		Ok(())
	}

	fn finish(self) -> Result<ModelResponse> {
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
			let arguments = if accumulator.arguments.trim().is_empty() {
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

fn optional_string_field<'a>(
	object: &'a serde_json::Map<String, Value>,
	key: &str,
) -> Result<Option<&'a str>> {
	match object.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(Value::String(value)) => Ok(Some(value.as_str())),
		Some(_) => Err(ApiError::new(
			ErrorCode::Protocol,
			format!("router SSE field must be a string: {key}"),
		)),
	}
}

fn truncate_message(message: &str) -> String {
	let mut end = message.len().min(500);
	while end > 0 && !message.is_char_boundary(end) {
		end -= 1;
	}
	message[..end].to_string()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn rejects_non_loopback_cleartext_and_paths() {
		assert!(RouterConfig::new("http://127.0.0.1:8317", "key").is_ok());
		assert!(RouterConfig::new("http://localhost:8317", "key").is_ok());
		assert!(RouterConfig::new("http://10.0.0.5:8317", "key").is_err());
		assert!(RouterConfig::new("http://127.0.0.1:8317/v1", "key").is_err());
		assert!(RouterConfig::new("http://127.0.0.1:8317", "").is_err());
	}

	#[test]
	fn parses_streamed_text_and_tool_calls() {
		let mut parser = SseParser::default();
		let delta: DeltaCallback = Arc::new(|_: String| {});
		parser
			.feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n", &delta)
			.expect("text");
		parser
			.feed(
				b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-1\",\"function\":{\"name\":\"read\",\"arguments\":\"{\\\"path\\\":\\\"a\\\"}\"}}]}}]}\n",
				&delta,
			)
			.expect("tool");
		parser.feed(b"data: [DONE]\n", &delta).expect("done");
		let response = parser.finish().expect("response");
		assert_eq!(response.text, "hi");
		assert_eq!(response.tool_calls.len(), 1);
		assert_eq!(response.tool_calls[0].name, "read");
	}

	#[test]
	fn rejects_non_loopback_https_and_accepts_loopback_variants() {
		assert!(RouterConfig::new("https://127.0.0.1:8317", "key").is_ok());
		assert!(RouterConfig::new("https://localhost:8317", "key").is_ok());
		assert!(RouterConfig::new("https://[::1]:8317", "key").is_ok());
		assert!(RouterConfig::new("https://example.com:8317", "key").is_err());
		assert!(RouterConfig::new("https://127.0.0.2:8317", "key").is_ok());
	}

	#[test]
	fn model_list_preserves_order_duplicates_and_empty_ids() {
		let models =
			parse_models(br#"{"data":[{"id":"b"},{"id":"a"},{"id":"b"},{"id":""}]}"#).expect("models");
		let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
		assert_eq!(ids, vec!["b", "a", "b", ""]);
	}

	#[test]
	fn parses_event_blocks_multiline_data_and_rejects_unknown_frames() {
		let delta: DeltaCallback = Arc::new(|_: String| {});
		let mut parser = SseParser::default();
		parser
			.feed(
				b"event: message\ndata: {\"choices\":[{\"delta\":{\"content\":\"he\"}}]}\n\n",
				&delta,
			)
			.expect("event");
		parser
			.feed(
				b"data: {\"choices\":[{\"delta\":\ndata: {\"content\":\"llo\"}}]}\n\ndata: [DONE]\n\n",
				&delta,
			)
			.expect("multiline");
		let response = parser.finish().expect("response");
		assert_eq!(response.text, "hello");

		let mut bad = SseParser::default();
		let error = bad
			.feed(b"data: {\"unexpected\":true}\n\n", &delta)
			.unwrap_err();
		assert_eq!(error.code, ErrorCode::Protocol);

		let mut error_frame = SseParser::default();
		let error = error_frame
			.feed(b"data: {\"error\":{\"message\":\"boom\"}}\n\n", &delta)
			.unwrap_err();
		assert_eq!(error.code, ErrorCode::Protocol);
	}

	#[test]
	fn maps_http_status_classes() {
		assert_eq!(status_error(reqwest::StatusCode::BAD_REQUEST).code, ErrorCode::InvalidRequest);
		assert_eq!(status_error(reqwest::StatusCode::IM_A_TEAPOT).code, ErrorCode::InvalidRequest);
		assert_eq!(status_error(reqwest::StatusCode::UNAUTHORIZED).code, ErrorCode::AuthRejected);
		assert_eq!(status_error(reqwest::StatusCode::NOT_FOUND).code, ErrorCode::NotFound);
		assert_eq!(status_error(reqwest::StatusCode::TOO_MANY_REQUESTS).code, ErrorCode::RateLimited);
		assert_eq!(status_error(reqwest::StatusCode::BAD_GATEWAY).code, ErrorCode::Unavailable);
	}
}
