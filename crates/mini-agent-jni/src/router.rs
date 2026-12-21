use std::{pin::Pin, time::Duration};

use async_trait::async_trait;
use futures::{Stream, StreamExt};
use mini_agent::{
	ApiError, CancelSignal, DeltaCallback, ErrorCode, Message, MessageRole, ModelGateway, ModelInfo,
	ModelRequest, ModelResponse, Result, is_cancelled, wait_cancelled,
};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};

mod sse;
mod tls;

use sse::{StreamAccumulator, sse_stream};
use tls::http_client_builder;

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
		let client = http_client_builder()
			.no_proxy()
			.redirect(reqwest::redirect::Policy::none())
			.connect_timeout(CONNECT_TIMEOUT)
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

	fn redact_error(&self, error: ApiError) -> ApiError {
		redact_error(error, &self.config.api_key)
	}

	async fn stream_inner(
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
		let body_stream = guarded_body_stream(response.bytes_stream(), cancel.clone());
		let mut chunks = sse_stream(body_stream);
		let mut accumulator = StreamAccumulator::default();
		let mut terminal = false;
		while let Some(item) = chunks.next().await {
			if is_cancelled(&cancel) {
				return Err(ApiError::cancelled());
			}
			let chunk = item?;
			accumulator.push(&chunk, &on_delta)?;
			if chunk.is_done {
				terminal = true;
				break;
			}
		}
		if !terminal {
			return Err(ApiError::new(
				ErrorCode::Protocol,
				"router stream ended without a terminal event",
			));
		}
		accumulator.finish()
	}
}

const MAX_MODELS_BYTES: usize = 4 * 1024 * 1024;
const MAX_SSE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_MESSAGE_CHARS: usize = 500;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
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
	fn rejects_credentials_query_fragment_and_bad_keys() {
		assert!(RouterConfig::new("http://user:pass@127.0.0.1:8317", "key").is_err());
		assert!(RouterConfig::new("http://127.0.0.1:8317?x=1", "key").is_err());
		assert!(RouterConfig::new("http://127.0.0.1:8317#frag", "key").is_err());
		assert!(RouterConfig::new("http://127.0.0.1:8317", "key\n").is_err());
		assert!(RouterConfig::new("http://127.0.0.1:8317", "key\r").is_err());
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
	fn maps_http_status_classes() {
		assert_eq!(status_error(reqwest::StatusCode::BAD_REQUEST).code, ErrorCode::InvalidRequest);
		assert_eq!(status_error(reqwest::StatusCode::IM_A_TEAPOT).code, ErrorCode::InvalidRequest);
		assert_eq!(status_error(reqwest::StatusCode::UNAUTHORIZED).code, ErrorCode::AuthRejected);
		assert_eq!(status_error(reqwest::StatusCode::FORBIDDEN).code, ErrorCode::AuthRejected);
		assert_eq!(status_error(reqwest::StatusCode::NOT_FOUND).code, ErrorCode::NotFound);
		assert_eq!(status_error(reqwest::StatusCode::REQUEST_TIMEOUT).code, ErrorCode::Timeout);
		assert_eq!(status_error(reqwest::StatusCode::CONFLICT).code, ErrorCode::Conflict);
		assert_eq!(status_error(reqwest::StatusCode::TOO_MANY_REQUESTS).code, ErrorCode::RateLimited);
		assert_eq!(status_error(reqwest::StatusCode::BAD_GATEWAY).code, ErrorCode::Unavailable);
		assert_eq!(status_error(reqwest::StatusCode::GATEWAY_TIMEOUT).code, ErrorCode::Timeout);
	}
}
