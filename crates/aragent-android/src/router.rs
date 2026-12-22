use std::{collections::HashMap, fmt, pin::Pin, sync::RwLock, time::Duration};

use aragent_engine::{
	ApiError, CancelSignal, DeltaCallback, ErrorCode, Message, MessageRole, ModelCost, ModelGateway,
	ModelInfo, ModelRequest, ModelResponse, Result, is_cancelled, wait_cancelled,
};
use async_trait::async_trait;
use futures::{Stream, StreamExt};
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};

mod sse;
pub(crate) mod tls;

use sse::{ChunkStream, StreamAccumulator, parse_completion_json, sse_stream};
use tls::http_client_builder;

#[derive(Clone)]
pub struct RouterConfig {
	pub base_url: String,
	api_key: String,
}

impl fmt::Debug for RouterConfig {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("RouterConfig")
			.field("base_url", &self.base_url)
			.field("api_key", &"<redacted>")
			.finish()
	}
}

impl RouterConfig {
	pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Result<Self> {
		let base_url = base_url.into().trim().trim_end_matches('/').to_string();
		let raw_key = api_key.into();
		if raw_key.trim().is_empty() || raw_key.chars().any(char::is_control) {
			return Err(ApiError::invalid_request(
				"router API key is required and must not contain control characters",
			));
		}
		let api_key = raw_key.trim().to_string();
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
	/// Declared input modalities per model id, learned from `models.list`
	/// so image attachments can be gated per request without a fetch on
	/// the hot path. `None` value = upstream declared no modalities.
	model_inputs: RwLock<HashMap<String, Option<Vec<String>>>>,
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
		Ok(Self { config, client, model_inputs: RwLock::new(HashMap::new()) })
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
			return Err(self.response_error(status, response, Some(cancel)).await?);
		}
		Ok(response)
	}

	async fn response_error(
		&self,
		status: reqwest::StatusCode,
		response: reqwest::Response,
		cancel: Option<&CancelSignal>,
	) -> Result<ApiError> {
		let detail = match read_error_body(response, cancel).await? {
			Some(body) => sanitize_error_detail(&body, &self.config.api_key),
			None => None,
		};
		Ok(status_error_with_detail(status, detail))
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
		let supports_images = self.resolve_supports_images(&request).await;
		let body = chat_request_body(&request, supports_images)?;
		let request_builder = self
			.request(reqwest::Method::POST, "/v1/chat/completions")?
			.json(&body);
		let response = self.send_cancellable(request_builder, &cancel).await?;
		let content_type = response
			.headers()
			.get(reqwest::header::CONTENT_TYPE)
			.and_then(|value| value.to_str().ok())
			.map(str::to_ascii_lowercase);
		let is_sse = content_type
			.as_deref()
			.is_some_and(|value| value.contains("text/event-stream"));
		let is_json = content_type
			.as_deref()
			.is_some_and(|value| value.contains("json"));
		if is_json {
			let body_stream = guarded_body_stream(response.bytes_stream(), cancel.clone());
			let bytes = collect_body(body_stream, &cancel).await?;
			return self.consume_non_stream_body(bytes, &cancel, &on_delta);
		}
		if is_sse {
			let chunks = sse_stream(guarded_body_stream(response.bytes_stream(), cancel.clone()));
			return self.consume_stream_chunks(chunks, &cancel, &on_delta).await;
		}

		// Unknown/other content type: peek at the first meaningful byte so a
		// non-SSE JSON body is handled as JSON while real SSE stays streaming.
		let mut body_stream = guarded_body_stream(response.bytes_stream(), cancel.clone());
		let mut prefix = Vec::new();
		while let Some(item) = body_stream.next().await {
			let chunk = item?;
			prefix.extend_from_slice(chunk.as_ref());
			if prefix.iter().any(|byte| !byte.is_ascii_whitespace()) {
				break;
			}
		}
		let Some(first) = prefix
			.iter()
			.copied()
			.find(|byte| !byte.is_ascii_whitespace())
		else {
			return self.consume_non_stream_body(prefix, &cancel, &on_delta);
		};
		if first == b'{' || first == b'[' {
			while let Some(item) = body_stream.next().await {
				let chunk = item?;
				prefix.extend_from_slice(chunk.as_ref());
			}
			return self.consume_non_stream_body(prefix, &cancel, &on_delta);
		}
		let rest = body_stream.map(|item| item.map(|chunk| chunk.to_vec()));
		let prefix_stream = futures::stream::once(async move { Ok::<Vec<u8>, ApiError>(prefix) });
		let chunks = sse_stream(Box::pin(prefix_stream.chain(rest)));
		self.consume_stream_chunks(chunks, &cancel, &on_delta).await
	}

	/// Image capability for one request (OMP TS `model.input` gate,
	/// `session/session-provider-boundary.ts:233`): declared modalities
	/// decide; undeclared models are attempted with `image_url` parts
	/// (many OpenAI-compatible endpoints declare nothing) and the
	/// provider's own error surfaces instead of a silent strip. Only a
	/// model that declared modalities without `image` gets placeholders.
	async fn resolve_supports_images(&self, request: &ModelRequest) -> bool {
		let has_image = request
			.messages
			.iter()
			.flat_map(|message| message.attachments.iter())
			.any(|attachment| attachment.is_image());
		if !has_image {
			return false;
		}
		let cached = |gateway: &Self| -> Option<Option<Vec<String>>> {
			gateway
				.model_inputs
				.read()
				.ok()
				.and_then(|cache| cache.get(&request.model).cloned())
		};
		if cached(self).is_none()
			&& let Ok(models) =
				tokio::time::timeout(LIST_MODELS_TIMEOUT, self.list_models_inner()).await
			&& let Ok(models) = models
			&& let Ok(mut cache) = self.model_inputs.write()
		{
			for model in &models {
				cache.insert(model.id.clone(), model.input.clone());
			}
		}
		match cached(self) {
			Some(Some(modalities)) => {
				modalities.iter().any(|m| m.eq_ignore_ascii_case("image"))
			},
			_ => true,
		}
	}

	async fn consume_stream_chunks(
		&self,
		mut chunks: ChunkStream,
		cancel: &CancelSignal,
		on_delta: &DeltaCallback,
	) -> Result<ModelResponse> {
		let mut accumulator = StreamAccumulator::default();
		let mut terminal = false;
		while let Some(item) = chunks.next().await {
			if is_cancelled(cancel) {
				return Err(ApiError::cancelled());
			}
			let chunk = item?;
			let is_done = chunk.is_done;
			accumulator.push(chunk, on_delta)?;
			if is_done {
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

	fn consume_non_stream_body(
		&self,
		body: Vec<u8>,
		cancel: &CancelSignal,
		on_delta: &DeltaCallback,
	) -> Result<ModelResponse> {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		let secret = &self.config.api_key;
		let chunk =
			parse_completion_json(&body).map_err(|error| non_stream_error(error, &body, secret))?;
		let mut accumulator = StreamAccumulator::default();
		accumulator
			.push(chunk, on_delta)
			.map_err(|error| non_stream_error(error, &body, secret))?;
		accumulator
			.finish()
			.map_err(|error| non_stream_error(error, &body, secret))
	}
}

async fn collect_body<S, B>(mut stream: S, cancel: &CancelSignal) -> Result<Vec<u8>>
where
	S: Stream<Item = Result<B>> + Unpin,
	B: AsRef<[u8]>,
{
	let mut body = Vec::new();
	while let Some(item) = stream.next().await {
		if is_cancelled(cancel) {
			return Err(ApiError::cancelled());
		}
		let chunk = item?;
		body.extend_from_slice(chunk.as_ref());
	}
	Ok(body)
}

#[async_trait]
impl ModelGateway for RouterModelGateway {
	async fn list_models(&self) -> Result<Vec<ModelInfo>> {
		let result = tokio::time::timeout(LIST_MODELS_TIMEOUT, self.list_models_inner())
			.await
			.unwrap_or_else(|_| Err(ApiError::new(ErrorCode::Timeout, "router model list timed out")));
		let models = result.map_err(|error| self.redact_error(error))?;
		if let Ok(mut cache) = self.model_inputs.write() {
			for model in &models {
				cache.insert(model.id.clone(), model.input.clone());
			}
		}
		Ok(models)
	}


	async fn stream(
		&self,
		request: ModelRequest,
		cancel: CancelSignal,
		on_delta: DeltaCallback,
	) -> Result<ModelResponse> {
		self
			.stream_inner(request, cancel, on_delta)
			.await
			.map_err(|error| self.redact_error(error))
	}
}

const MAX_MODELS_BYTES: usize = 4 * 1024 * 1024;
const MAX_SSE_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_MESSAGE_CHARS: usize = 500;
const MAX_ERROR_DETAIL_CHARS: usize = 500;
const MAX_ERROR_BODY_BYTES: usize = 16 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const LIST_MODELS_TIMEOUT: Duration = Duration::from_secs(30);
const RESPONSE_HEADER_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const ERROR_BODY_TIMEOUT: Duration = Duration::from_secs(2);

fn request_error(context: &str, error: reqwest::Error) -> ApiError {
	let code = if error.is_timeout() {
		ErrorCode::Timeout
	} else {
		ErrorCode::Network
	};
	ApiError::new(code, format!("{context}: {error}"))
}

/// Wrap the response body stream with the router's per-poll idle timeout,
/// cancellation check and total response-size bound.
fn guarded_body_stream<S, B>(
	stream: S,
	cancel: CancelSignal,
) -> Pin<Box<dyn Stream<Item = Result<B>> + Send>>
where
	S: Stream<Item = std::result::Result<B, reqwest::Error>> + Send + 'static,
	B: AsRef<[u8]> + Send + 'static,
{
	let stream = Box::pin(stream);
	let state = (stream, cancel, 0usize);
	Box::pin(futures::stream::unfold(state, |(mut stream, cancel, mut received)| async move {
		if is_cancelled(&cancel) {
			return Some((Err(ApiError::cancelled()), (stream, cancel, received)));
		}
		let next = {
			let mut cancel_watch = cancel.clone();
			tokio::select! {
				result = tokio::time::timeout(STREAM_IDLE_TIMEOUT, stream.next()) => match result {
					Ok(item) => Ok(item),
					Err(_) => Err(ApiError::new(
						ErrorCode::Timeout,
						"router stream timed out waiting for data",
					)),
				},
				_ = wait_cancelled(&mut cancel_watch) => Err(ApiError::cancelled()),
			}
		};
		let next = match next {
			Ok(item) => item,
			Err(error) => {
				return Some((Err(error), (stream, cancel, received)));
			},
		};
		match next {
			Some(Ok(bytes)) => {
				received = received.saturating_add(bytes.as_ref().len());
				if received > MAX_SSE_RESPONSE_BYTES {
					return Some((
						Err(ApiError::new(ErrorCode::Protocol, "router response is too large")),
						(stream, cancel, received),
					));
				}
				Some((Ok(bytes), (stream, cancel, received)))
			},
			Some(Err(error)) => {
				Some((Err(request_error("router stream failed", error)), (stream, cancel, received)))
			},
			None => None,
		}
	}))
}

/// Read a bounded non-2xx body. Returns `Ok(None)` when the body is too large,
/// times out or fails to read so callers fall back to the plain status error.
/// Cancellation is propagated as `Err(Cancelled)`.
async fn read_error_body(
	response: reqwest::Response,
	cancel: Option<&CancelSignal>,
) -> Result<Option<Vec<u8>>> {
	if let Some(cancel) = cancel
		&& is_cancelled(cancel)
	{
		return Err(ApiError::cancelled());
	}
	if response
		.content_length()
		.is_some_and(|length| length > MAX_ERROR_BODY_BYTES as u64)
	{
		return Ok(None);
	}
	let read = async move {
		let mut stream = response.bytes_stream();
		let mut body = Vec::new();
		while let Some(chunk) = stream.next().await {
			let chunk = chunk.ok()?;
			if body.len().saturating_add(chunk.len()) > MAX_ERROR_BODY_BYTES {
				return None;
			}
			body.extend_from_slice(&chunk);
		}
		Some(body)
	};
	if let Some(cancel) = cancel {
		let mut cancel_watch = cancel.clone();
		tokio::select! {
			biased;
			_ = wait_cancelled(&mut cancel_watch) => Err(ApiError::cancelled()),
			result = tokio::time::timeout(ERROR_BODY_TIMEOUT, read) => {
				if is_cancelled(cancel) {
					Err(ApiError::cancelled())
				} else {
					Ok(result.ok().flatten())
				}
			},
		}
	} else {
		Ok(tokio::time::timeout(ERROR_BODY_TIMEOUT, read)
			.await
			.ok()
			.flatten())
	}
}

/// Redact the API key before truncating, then collapse control characters and
/// whitespace into single spaces so a provider body cannot forge log/error
/// structure.
fn sanitize_error_detail(body: &[u8], secret: &str) -> Option<String> {
	let mut text = String::from_utf8_lossy(body).into_owned();
	if !secret.is_empty() {
		text = text.replace(secret, "[redacted]");
	}
	let mut collapsed = String::new();
	let mut pending_space = false;
	for ch in text.chars() {
		if ch.is_control() || ch.is_whitespace() {
			if !collapsed.is_empty() {
				pending_space = true;
			}
		} else {
			if pending_space {
				collapsed.push(' ');
				pending_space = false;
			}
			collapsed.push(ch);
		}
	}
	if collapsed.is_empty() {
		return None;
	}
	Some(collapsed.chars().take(MAX_ERROR_DETAIL_CHARS).collect())
}

fn truncate_error_message(message: &str) -> String {
	message.chars().take(MAX_ERROR_MESSAGE_CHARS).collect()
}

/// Attach a redacted, bounded body snippet to a non-stream JSON error, then
/// apply the normal message redaction/truncation. Redaction runs before any
/// truncation so a key cut at a boundary can never leak a fragment.
fn non_stream_error(mut error: ApiError, body: &[u8], secret: &str) -> ApiError {
	if let Some(snippet) = sanitize_error_detail(body, secret) {
		let details = match error.details.take() {
			Some(Value::Object(mut details)) => {
				details
					.entry("body".to_string())
					.or_insert(Value::String(snippet));
				Value::Object(details)
			},
			Some(other) => json!({"context": other, "body": snippet}),
			None => json!({"body": snippet}),
		};
		error.details = Some(details);
	}
	redact_error(error, secret)
}

fn redact_error(error: ApiError, secret: &str) -> ApiError {
	let ApiError { code, message, details } = error;
	let message = if secret.is_empty() {
		message
	} else {
		message.replace(secret, "[redacted]")
	};
	let message = truncate_error_message(&message);
	let details = details.map(|value| {
		let value = if secret.is_empty() {
			value
		} else {
			redact_value(value, secret)
		};
		sanitize_error_body_detail(value)
	});
	ApiError { code, message, details }
}

/// Normalize the optional raw body snippet attached by SSE JSON fallback
/// errors: collapse control characters/whitespace and cap its length exactly as
/// the non-stream path does, keeping secrets already redacted by `redact_value`.
fn sanitize_error_body_detail(value: Value) -> Value {
	let Value::Object(mut map) = value else {
		return value;
	};
	let sanitized = match map.get("body") {
		Some(Value::String(body)) => sanitize_error_detail(body.as_bytes(), ""),
		_ => return Value::Object(map),
	};
	if let Some(sanitized) = sanitized {
		map.insert("body".to_string(), Value::String(sanitized));
	} else {
		map.remove("body");
	}
	Value::Object(map)
}

fn redact_value(value: Value, secret: &str) -> Value {
	match value {
		Value::String(text) => Value::String(text.replace(secret, "[redacted]")),
		Value::Array(items) => Value::Array(
			items
				.into_iter()
				.map(|item| redact_value(item, secret))
				.collect(),
		),
		Value::Object(map) => Value::Object(
			map.into_iter()
				.map(|(key, value)| (key, redact_value(value, secret)))
				.collect(),
		),
		other => other,
	}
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
			return Err(self.response_error(status, response, None).await?);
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
	fn positive(value: Option<serde_json::Value>) -> Option<u64> {
		value.and_then(|v| v.as_u64()).filter(|n| *n > 0)
	}
	fn text(value: Option<serde_json::Value>) -> Option<String> {
		value.and_then(|v| v.as_str().map(str::to_string))
	}
	fn nested_value(parent: &Option<serde_json::Value>, key: &str) -> Option<serde_json::Value> {
		parent.as_ref().and_then(|v| v.get(key)).cloned()
	}
	fn flag(value: Option<serde_json::Value>) -> Option<bool> {
		match value {
			Some(serde_json::Value::Bool(b)) => Some(b),
			Some(serde_json::Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
				"true" => Some(true),
				"false" => Some(false),
				_ => None,
			},
			_ => None,
		}
	}
	fn modalities(value: Option<serde_json::Value>) -> Option<Vec<String>> {
		let items: Vec<String> = match value {
			Some(serde_json::Value::Array(items)) => items
				.iter()
				.filter_map(|item| item.as_str())
				.map(|s| s.trim().to_string())
				.filter(|s| !s.is_empty())
				.collect(),
			Some(serde_json::Value::String(s)) => s
				.split(',')
				.map(|part| part.trim().to_string())
				.filter(|part| !part.is_empty())
				.collect(),
			_ => Vec::new(),
		};
		if items.is_empty() {
			None
		} else {
			Some(items)
		}
	}
	fn rate(value: Option<serde_json::Value>) -> Option<f64> {
		let raw = value.and_then(|v| match &v {
			serde_json::Value::Number(n) => n.as_f64(),
			serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
			_ => None,
		})?;
		if raw.is_finite() && raw >= 0.0 {
			Some(raw)
		} else {
			None
		}
	}
	fn rate_of(parent: &Option<serde_json::Value>, keys: &[&str]) -> Option<f64> {
		keys.iter()
			.find_map(|key| rate(nested_value(parent, key)))
	}
	// Cost shapes seen on /v1/models wires: OMP/legacy catalog
	// `{input,output,cacheRead,cacheWrite}` and OpenRouter-style
	// `pricing{prompt,completion,...}` with string rates. Unknown or
	// negative entries are dropped per-field; all-absent stays absent.
	fn parse_cost(block: &Option<serde_json::Value>) -> Option<ModelCost> {
		let cost = ModelCost {
			input: rate_of(block, &["input", "prompt"]),
			output: rate_of(block, &["output", "completion"]),
			cache_read: rate_of(block, &["cache_read", "cacheRead", "cache_read_tokens"]),
			cache_write: rate_of(block, &["cache_write", "cacheWrite", "cache_write_tokens"]),
		};
		if cost.input.is_none()
			&& cost.output.is_none()
			&& cost.cache_read.is_none()
			&& cost.cache_write.is_none()
		{
			None
		} else {
			Some(cost)
		}
	}
	let invalid = || ApiError::new(ErrorCode::Protocol, "invalid router model list JSON");
	let entries: Vec<ModelEntry> = match serde_json::from_slice::<ModelsResponse>(body) {
		Ok(parsed) => parsed.data,
		Err(_) => serde_json::from_slice(body).map_err(|_| invalid())?,
	};
	let models: Vec<ModelInfo> = entries
		.into_iter()
		.filter_map(|entry| {
			let id = entry.id.as_ref().and_then(serde_json::Value::as_str)?.to_string();
			let limit_context = nested_value(&entry.limit, "context");
			let limit_output = nested_value(&entry.limit, "output");
			let model_info_context = nested_value(&entry.model_info, "max_input_tokens");
			let context_window = positive(entry.context_window)
				.or_else(|| positive(entry.context_length))
				.or_else(|| positive(entry.max_model_len))
				.or_else(|| positive(entry.max_context_length))
				.or_else(|| positive(entry.context_window_camel))
				.or_else(|| positive(entry.max_input_tokens))
				.or_else(|| positive(limit_context))
				.or_else(|| positive(model_info_context));
			let max_output_tokens = positive(entry.max_output_tokens)
				.or_else(|| positive(entry.max_tokens))
				.or_else(|| positive(entry.max_completion_tokens))
				.or_else(|| positive(limit_output))
				.map(|output| context_window.map_or(output, |window| output.min(window)));
			// Optional capability/cost metadata (OMP TS
			// config/model-registry.ts:2768-2772): absent upstream
			// stays absent here and renders as no badge downstream.
			let capabilities = entry.capabilities.clone();
			let reasoning = flag(entry.reasoning)
				.or_else(|| flag(nested_value(&capabilities, "reasoning")));
			let mut input = modalities(entry.input)
				.or_else(|| modalities(entry.input_modalities))
				.or_else(|| modalities(entry.modalities))
				.or_else(|| modalities(nested_value(&capabilities, "input")));
			if input.is_none() && flag(nested_value(&capabilities, "vision")) == Some(true) {
				input = Some(vec!["image".to_string()]);
			}
			let cost = parse_cost(&entry.cost).or_else(|| parse_cost(&entry.pricing));
			Some(ModelInfo {
				id,
				context_window,
				max_output_tokens,
				display_name: text(entry.display_name).or_else(|| text(entry.name)),
				owned_by: text(entry.owned_by),
				reasoning,
				input,
				cost,
			})
		})
		.collect();
	// Dedupe by id keeping the last occurrence (catalog dedupe; matches
	// the engine window cache, which inserts in list order — last wins).
	let mut seen = std::collections::HashSet::new();
	let mut deduped: Vec<ModelInfo> = Vec::new();
	for model in models.into_iter().rev() {
		if seen.insert(model.id.clone()) {
			deduped.push(model);
		}
	}
	deduped.reverse();
	Ok(deduped)
}

#[derive(Debug, Deserialize)]
struct ModelsResponse {
	data: Vec<ModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
	id: Option<serde_json::Value>,
	#[serde(default)]
	context_window: Option<serde_json::Value>,
	#[serde(default)]
	context_length: Option<serde_json::Value>,
	#[serde(default)]
	max_model_len: Option<serde_json::Value>,
	#[serde(default)]
	max_context_length: Option<serde_json::Value>,
	#[serde(default, rename = "contextWindow")]
	context_window_camel: Option<serde_json::Value>,
	#[serde(default)]
	max_input_tokens: Option<serde_json::Value>,
	#[serde(default)]
	max_output_tokens: Option<serde_json::Value>,
	#[serde(default)]
	max_tokens: Option<serde_json::Value>,
	#[serde(default)]
	max_completion_tokens: Option<serde_json::Value>,
	#[serde(default)]
	display_name: Option<serde_json::Value>,
	#[serde(default)]
	name: Option<serde_json::Value>,
	#[serde(default)]
	owned_by: Option<serde_json::Value>,
	#[serde(default)]
	limit: Option<serde_json::Value>,
	#[serde(default)]
	model_info: Option<serde_json::Value>,
	#[serde(default)]
	reasoning: Option<serde_json::Value>,
	#[serde(default)]
	input: Option<serde_json::Value>,
	#[serde(default)]
	input_modalities: Option<serde_json::Value>,
	#[serde(default)]
	modalities: Option<serde_json::Value>,
	#[serde(default)]
	cost: Option<serde_json::Value>,
	#[serde(default)]
	pricing: Option<serde_json::Value>,
	#[serde(default)]
	capabilities: Option<serde_json::Value>,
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

fn status_error_with_detail(status: reqwest::StatusCode, detail: Option<String>) -> ApiError {
	let mut error = status_error(status);
	if let Some(detail) = detail {
		error.details = Some(Value::String(detail));
	}
	error
}

fn chat_request_body(request: &ModelRequest, supports_images: bool) -> Result<Value> {
	if request.model.trim().is_empty() {
		return Err(ApiError::invalid_request("model must not be empty"));
	}
	let messages = request
		.messages
		.iter()
		.map(|message| wire_message(message, supports_images))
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
		"stream_options": {
			"include_usage": true,
		},
		"messages": messages,
	});
	if !tools.is_empty() {
		body["tools"] = Value::Array(tools);
		body["tool_choice"] = json!("auto");
	}
	Ok(body)
}

fn wire_message(message: &Message, supports_images: bool) -> Value {
	let role = match message.role {
		MessageRole::System => "system",
		MessageRole::User => "user",
		MessageRole::Assistant => "assistant",
		MessageRole::Tool => "tool",
	};
	let mut value = json!({
		"role": role,
		"content": wire_content(message, supports_images),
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

/// OpenAI-compatible content for one message (OMP TS provider shape,
/// `packages/ai/src/providers/openai-shared.ts:2297-2319`): no
/// attachments keeps the plain string content byte-identical; images
/// become `image_url` data-URI parts for capable models and a named
/// placeholder (never a silent drop, cf. TS `vision-guard.ts:14-25`)
/// otherwise; text files inline as a fenced block.
fn wire_content(message: &Message, supports_images: bool) -> Value {
	if message.attachments.is_empty() {
		return json!(message.text);
	}
	let mut text = message.text.clone();
	let mut parts: Vec<Value> = Vec::new();
	for (index, attachment) in message.attachments.iter().enumerate() {
		if attachment.is_image() {
			if supports_images {
				parts.push(json!({
					"type": "image_url",
					"image_url": {
						"url": format!("data:{};base64,{}", attachment.mime, attachment.data_base64),
					},
				}));
			} else {
				let name = attachment.name.as_deref().unwrap_or_default();
				if name.is_empty() {
					text.push_str(&format!("\n[Image #{} attached]", index + 1));
				} else {
					text.push_str(&format!("\n[Image #{} attached: {}]", index + 1, name));
				}
			}
		} else {
			let name = attachment
				.name
				.as_deref()
				.unwrap_or("attachment")
				.replace(['"', '`'], "'");
			match aragent_engine::decode_base64(&attachment.data_base64) {
				Ok(bytes) => {
					let content = String::from_utf8_lossy(&bytes).into_owned();
					parts.push(json!({
						"type": "text",
						"text": format!(
							"\n\n<file name=\"{}\" mime=\"{}\">\n````\n{}\n````\n</file>",
							name, attachment.mime, content
						),
					}));
				},
				Err(_) => text.push_str(&format!("\n[File #{} could not be decoded]", index + 1)),
			}
		}
	}
	if !text.is_empty() || parts.is_empty() {
		parts.insert(0, json!({"type": "text", "text": text}));
	}
	Value::Array(parts)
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
	fn model_list_dedupes_by_id_keeping_last_occurrence() {
		let models = parse_models(
			br#"{"data":[{"id":"b","context_window":100},{"id":"a"},{"id":"b","context_window":200},{"id":""}]}"#,
		)
		.expect("models");
		let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
		assert_eq!(ids, vec!["a", "b", ""]);
		assert_eq!(models[1].context_window, Some(200));
	}

	#[test]
	fn model_list_parses_metadata_aliases_and_skips_garbage() {
		let models = parse_models(
			br#"{"data":[
				{"id":"a","context_length":200000,"max_tokens":8192,"display_name":"A","owned_by":"opencode-go"},
				{"id":"b","context_window":"128k","max_output_tokens":-1},
				{"id":"c","max_model_len":64000,"name":"C"}
			]}"#,
		)
		.expect("models");
		assert_eq!(models[0].context_window, Some(200000));
		assert_eq!(models[0].max_output_tokens, Some(8192));
		assert_eq!(models[0].display_name.as_deref(), Some("A"));
		assert_eq!(models[0].owned_by.as_deref(), Some("opencode-go"));
		assert_eq!(models[1].context_window, None);
		assert_eq!(models[1].max_output_tokens, None);
		assert_eq!(models[2].context_window, Some(64000));
		assert_eq!(models[2].display_name.as_deref(), Some("C"));
	}

	#[test]
	fn model_list_skips_idless_entries_and_accepts_bare_arrays() {
		let models = parse_models(
			br#"{"data":[{"context_length":100},{"id":"ok","max_completion_tokens":50,"limit":{"context":1000,"output":2000}}]}"#,
		)
		.expect("models");
		assert_eq!(models.len(), 1);
		assert_eq!(models[0].id, "ok");
		assert_eq!(models[0].context_window, Some(1000));
		assert_eq!(models[0].max_output_tokens, Some(50));
		let bare = parse_models(br#"[{"id":"x","contextWindow":32000}]"#).expect("bare");
		assert_eq!(bare[0].context_window, Some(32000));
	}

	#[test]
	fn model_list_parses_reasoning_modalities_and_cost_when_sent() {
		let models = parse_models(
			br#"{"data":[
				{"id":"a","reasoning":true,"input":["text","image"],"cost":{"input":1.5,"output":6,"cacheRead":0.3,"cacheWrite":2}},
				{"id":"b","reasoning":"false","input_modalities":"text,image","pricing":{"prompt":"0.000003","completion":"0.000015","image":"-1"}},
				{"id":"c","capabilities":{"vision":true,"reasoning":true}},
				{"id":"d","reasoning":"yes","input":[],"cost":{"input":-2,"output":"junk"}}
			]}"#,
		)
		.expect("models");
		assert_eq!(models[0].reasoning, Some(true));
		assert_eq!(models[0].input.as_deref(), Some(["text".to_string(), "image".to_string()].as_slice()));
		let cost_a = models[0].cost.as_ref().expect("cost a");
		assert_eq!(cost_a.input, Some(1.5));
		assert_eq!(cost_a.output, Some(6.0));
		assert_eq!(cost_a.cache_read, Some(0.3));
		assert_eq!(cost_a.cache_write, Some(2.0));

		assert_eq!(models[1].reasoning, Some(false));
		assert_eq!(models[1].input.as_deref(), Some(["text".to_string(), "image".to_string()].as_slice()));
		let cost_b = models[1].cost.as_ref().expect("cost b");
		assert_eq!(cost_b.input, Some(0.000003));
		assert_eq!(cost_b.output, Some(0.000015));
		assert_eq!(cost_b.cache_read, None);

		assert_eq!(models[2].reasoning, Some(true));
		assert_eq!(models[2].input.as_deref(), Some(["image".to_string()].as_slice()));
		assert_eq!(models[2].cost, None);

		assert_eq!(models[3].reasoning, None);
		assert_eq!(models[3].input, None);
		assert_eq!(models[3].cost, None);
	}

	#[test]
	fn streaming_request_asks_for_usage_trailer() {
		let request = ModelRequest {
			model: "m".to_string(),
			messages: vec![Message::user("hi")],
			tools: Vec::new(),
		};
		let body = chat_request_body(&request, false).expect("body");
		assert_eq!(body["stream"], true);
		assert_eq!(body["stream_options"]["include_usage"], true);
	}

	#[test]
	fn attachments_become_parts_or_placeholders() {
		use aragent_engine::Attachment;
		let image = Attachment {
			kind: "image".to_string(),
			mime: "image/png".to_string(),
			name: Some("cat.png".to_string()),
			data_base64: "aGVsbG8=".to_string(),
		};
		let file = Attachment {
			kind: "file".to_string(),
			mime: "text/plain".to_string(),
			name: Some("notes.txt".to_string()),
			data_base64: "aGVsbG8=".to_string(),
		};
		let mut message = Message::user_with_attachments("look", vec![image.clone(), file]);
		let capable = wire_message(&message, true);
		let content = capable["content"].as_array().expect("parts");
		assert_eq!(content[0], json!({"type": "text", "text": "look"}));
		assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,aGVsbG8=");
		assert!(content[2]["text"].as_str().expect("file text").contains("hello"));

		let incapable = wire_message(&message, false);
		let rendered = incapable["content"].to_string();
		assert!(rendered.contains("[Image #1 attached: cat.png]"), "{rendered}");
		assert!(!rendered.contains("image_url"), "{rendered}");

		message.attachments.clear();
		assert_eq!(wire_message(&message, true)["content"], "look");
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

	#[test]
	fn redacts_api_key_from_error_messages_and_details() {
		let secret = "sk-router-secret";
		let error = ApiError {
			code: ErrorCode::Protocol,
			message: format!("provider echoed {secret}"),
			details: Some(json!({"note": format!("again {secret}")})),
		};
		let redacted = redact_error(error, secret);
		assert!(!redacted.message.contains(secret));
		assert!(redacted.message.contains("[redacted]"));
		assert!(!redacted.details.unwrap().to_string().contains(secret));
	}

	#[test]
	fn redacts_api_key_before_truncating_provider_error() {
		let secret = "sk-router-secret-key-0123456789";
		let key_prefix = &secret[..1];
		let key_suffix = &secret[secret.len() - 1..];
		// Offsets straddle the 500-char truncation boundary so truncating
		// before redaction would leave a key fragment behind.
		for offset in [0usize, 480, 490, 495, 496, 498, 499, 501] {
			let message = format!("{}{}{}", "x".repeat(offset), secret, "y".repeat(600));
			let error = ApiError {
				code: ErrorCode::Protocol,
				message,
				details: Some(json!({"note": format!("provider echoed {secret}")})),
			};
			let redacted = redact_error(error, secret);
			assert!(
				redacted.message.chars().count() <= MAX_ERROR_MESSAGE_CHARS,
				"message must stay bounded at offset {offset}"
			);
			assert!(!redacted.message.contains(key_prefix), "key prefix leaked at offset {offset}");
			assert!(!redacted.message.contains(key_suffix), "key suffix leaked at offset {offset}");
			assert!(!redacted.message.contains(secret));
			assert!(!redacted.details.unwrap().to_string().contains(secret));
		}
	}

	#[test]
	fn debug_redacts_api_key() {
		let config =
			RouterConfig::new("http://127.0.0.1:8317", "sk-router-secret").expect("router config");
		let debug = format!("{config:?}");
		assert!(!debug.contains("sk-router-secret"));
		assert!(debug.contains("api_key: \"<redacted>\""));
		assert!(debug.contains("http://127.0.0.1:8317"));
	}

	#[test]
	fn redact_error_sanitizes_body_details_from_json_fallback() {
		let secret = "sk-router-secret-key-0123456789";
		let body = format!("line1\nsecret {secret}\x00\x1b[31m{}", "x".repeat(600));
		let error = ApiError {
			code: ErrorCode::Protocol,
			message: "invalid JSON".to_string(),
			details: Some(json!({"body": body})),
		};
		let redacted = redact_error(error, secret);
		let details = redacted.details.expect("details");
		let detail = details["body"].as_str().expect("body detail");
		assert!(detail.chars().count() <= MAX_ERROR_DETAIL_CHARS);
		assert!(!detail.contains(secret));
		assert!(detail.contains("[redacted]"));
		assert!(!detail.chars().any(|ch| ch.is_control() || ch == '\n'));

		let empty = ApiError {
			code: ErrorCode::Protocol,
			message: "invalid JSON".to_string(),
			details: Some(json!({"body": "\n\t\x00"})),
		};
		assert!(
			redact_error(empty, secret)
				.details
				.expect("details")
				.get("body")
				.is_none()
		);
	}

	#[test]
	fn sanitizes_error_details_before_truncation_and_caps_them() {
		let secret = "sk-router-secret-key-0123456789";
		let key_prefix = &secret[..1];
		let key_suffix = &secret[secret.len() - 1..];
		for offset in [0usize, 480, 490, 495, 499] {
			let body = format!("{}{}{}", "x".repeat(offset), secret, "y".repeat(600));
			let detail = sanitize_error_detail(body.as_bytes(), secret).expect("detail");
			assert!(detail.chars().count() <= MAX_ERROR_DETAIL_CHARS);
			assert!(!detail.contains(key_prefix), "key prefix leaked at offset {offset}");
			assert!(!detail.contains(key_suffix), "key suffix leaked at offset {offset}");
			assert!(!detail.contains(secret));
		}

		let capped = sanitize_error_detail("a".repeat(MAX_ERROR_DETAIL_CHARS + 100).as_bytes(), "")
			.expect("capped detail");
		assert_eq!(capped.chars().count(), MAX_ERROR_DETAIL_CHARS);

		let collapsed = sanitize_error_detail(b"\n\t  hello\r\n\x00 world\x1b[31m  again  \t\n", "")
			.expect("collapsed detail");
		assert_eq!(collapsed, "hello world [31m again");
		assert!(sanitize_error_detail(b" \r\n\t\x00", "").is_none());
	}

	#[test]
	fn status_error_with_detail_keeps_classification() {
		let error =
			status_error_with_detail(reqwest::StatusCode::UNAUTHORIZED, Some("bad key".to_string()));
		assert_eq!(error.code, ErrorCode::AuthRejected);
		assert_eq!(error.details, Some(Value::String("bad key".to_string())));
		let plain = status_error_with_detail(reqwest::StatusCode::BAD_GATEWAY, None);
		assert_eq!(plain.code, ErrorCode::Unavailable);
		assert!(plain.details.is_none());
	}

	#[tokio::test]
	async fn guarded_body_stream_honors_cancellation_and_size_bound() {
		let (tx, rx) = tokio::sync::watch::channel(true);
		drop(tx);
		let chunks: Vec<std::result::Result<Vec<u8>, reqwest::Error>> = vec![Ok(vec![b'a'])];
		let mut stream = guarded_body_stream(futures::stream::iter(chunks), rx);
		let err = stream.next().await.expect("item").expect_err("cancelled");
		assert_eq!(err.code, ErrorCode::Cancelled);

		let (_tx, rx) = tokio::sync::watch::channel(false);
		let chunks: Vec<std::result::Result<Vec<u8>, reqwest::Error>> =
			vec![Ok(vec![b'a'; MAX_SSE_RESPONSE_BYTES + 1])];
		let mut stream = guarded_body_stream(futures::stream::iter(chunks), rx);
		let err = stream.next().await.expect("item").expect_err("too large");
		assert_eq!(err.code, ErrorCode::Protocol);
	}

	#[test]
	fn non_stream_json_tool_call_response_parses_read_call() {
		let body = br#"{"id":"chatcmpl-1","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call-1","type":"function","function":{"name":"read","arguments":"{\"path\":\"a.txt\"}"}}]},"finish_reason":"tool_calls"}]}"#;
		let chunk = parse_completion_json(body).expect("chunk");
		assert!(chunk.is_done);
		let delta: DeltaCallback = std::sync::Arc::new(|_: aragent_engine::ModelDelta| {});
		let mut accumulator = StreamAccumulator::default();
		accumulator.push(chunk, &delta).expect("push");
		let response = accumulator.finish().expect("response");
		assert_eq!(response.tool_calls.len(), 1);
		assert_eq!(response.tool_calls[0].name, "read");
		assert_eq!(response.tool_calls[0].arguments["path"], "a.txt");
	}

	#[test]
	fn non_stream_body_error_redacts_and_bounds_body() {
		let secret = "sk-router-secret-key-0123456789";
		let body = br#"{"error":{"type":"invalid_request_error","message":"upstream echoed sk-router-secret-key-0123456789"}}"#;
		let error = parse_completion_json(body)
			.map(|_| ())
			.expect_err("error payload");
		let error = non_stream_error(error, body, secret);
		assert_eq!(error.code, ErrorCode::Protocol);
		assert!(error.message.contains("invalid_request_error"));
		assert!(!error.message.contains(secret));
		assert!(error.message.contains("[redacted]"));
		let details = error.details.expect("details").to_string();
		assert!(!details.contains(secret));
		assert!(details.contains("[redacted]"));
		assert!(details.contains("body"));
	}

	#[test]
	fn non_stream_malformed_json_attaches_redacted_bounded_body() {
		let secret = "sk-router-secret-key-0123456789";
		let key_prefix = &secret[..1];
		let key_suffix = &secret[secret.len() - 1..];
		for offset in [0usize, 480, 495] {
			let body = format!("{}{}{}", "x".repeat(offset), secret, "y".repeat(600));
			let error = parse_completion_json(body.as_bytes())
				.map(|_| ())
				.expect_err("malformed");
			let error = non_stream_error(error, body.as_bytes(), secret);
			assert_eq!(error.code, ErrorCode::Protocol);
			let details = error.details.expect("details");
			let detail = details["body"].as_str().expect("body detail");
			assert!(detail.chars().count() <= MAX_ERROR_DETAIL_CHARS);
			assert!(!detail.contains(secret));
			assert!(!detail.contains(key_prefix), "key prefix leaked at offset {offset}");
			assert!(!detail.contains(key_suffix), "key suffix leaked at offset {offset}");
		}
	}

	#[test]
	fn non_stream_empty_body_reports_protocol_error() {
		let body = b" \r\n\t ";
		let error = parse_completion_json(body)
			.map(|_| ())
			.expect_err("empty body");
		let error = non_stream_error(error, body, "sk-router-secret");
		assert_eq!(error.code, ErrorCode::Protocol);
		assert!(error.message.contains("empty response body"));
		assert!(error.details.is_none());
	}
}
