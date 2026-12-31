use std::{
	collections::HashMap,
	fmt,
	pin::Pin,
	sync::{Arc, LazyLock, RwLock},
	time::{Duration, Instant},
};

use aragent_engine::{
	ApiError, CancelSignal, DeltaCallback, ErrorCode, Message, MessageRole, ModelCost, ModelGateway,
	ModelInfo, ModelRequest, ModelResponse, Result, ToolDefinition, is_cancelled,
	roster_fingerprint, secrets::redact_secrets, tool_definitions, wait_cancelled,
};
use async_trait::async_trait;
use futures::{Stream, StreamExt};
use reqwest::Url;
use serde_json::{Value, json};

mod sse;
pub(crate) mod tls;

use sse::{
	ChunkStream, StreamAccumulator, attach_usage_to_error, parse_completion_json, sse_stream,
};

#[derive(Clone)]
pub struct RouterConfig {
	pub base_url:             String,
	/// Allow a non-loopback origin host (CLI direct API). Android hosts
	/// keep the default `false` loopback-only rail.
	pub allow_remote_api_url: bool,
	api_key:                  String,
}

impl fmt::Debug for RouterConfig {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("RouterConfig")
			.field("base_url", &self.base_url)
			.field("allow_remote_api_url", &self.allow_remote_api_url)
			.field("api_key", &"<redacted>")
			.finish()
	}
}

impl RouterConfig {
	pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Result<Self> {
		Self::with_origin_rail(base_url, api_key, false, false)
	}

	/// Loopback variant for local proxies needing no credential
	/// (Ollama-style): an empty key is accepted, control characters
	/// are still rejected.
	pub fn with_loopback_optional_key(
		base_url: impl Into<String>,
		api_key: impl Into<String>,
	) -> Result<Self> {
		Self::with_origin_rail(base_url, api_key, false, true)
	}

	/// Builder: opt into any `http`/`https` origin host (direct API).
	pub fn with_remote_api_url(
		base_url: impl Into<String>,
		api_key: impl Into<String>,
	) -> Result<Self> {
		Self::with_origin_rail(base_url, api_key, true, false)
	}

	fn with_origin_rail(
		base_url: impl Into<String>,
		api_key: impl Into<String>,
		allow_remote_api_url: bool,
		allow_empty_key: bool,
	) -> Result<Self> {
		let base_url = base_url.into().trim().trim_end_matches('/').to_string();
		let raw_key = api_key.into();
		if (raw_key.trim().is_empty() && !allow_empty_key) || raw_key.chars().any(char::is_control) {
			return Err(ApiError::invalid_request(
				"router API key is required and must not contain control characters",
			));
		}
		let api_key = raw_key.trim().to_string();
		validate_base_url(&base_url, allow_remote_api_url)?;
		Ok(Self { base_url, allow_remote_api_url, api_key })
	}
}

pub(crate) fn validate_base_url(base_url: &str, allow_remote_api_url: bool) -> Result<()> {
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
	if base_url_has_dot_segments(base_url) {
		return Err(ApiError::invalid_request("router base URL must not contain dot segments"));
	}
	if !allow_remote_api_url && url.path() != "/" && !url.path().is_empty() {
		return Err(ApiError::invalid_request("router base URL must be a root URL"));
	}
	let host = url.host_str().unwrap_or_default();
	let host = host.trim_start_matches('[').trim_end_matches(']');
	let loopback = host.eq_ignore_ascii_case("localhost")
		|| host
			.parse::<std::net::IpAddr>()
			.is_ok_and(|ip| ip.is_loopback());
	if !loopback && !allow_remote_api_url {
		return Err(ApiError::invalid_request("router base URL is allowed only for loopback hosts"));
	}
	Ok(())
}

/// True when the raw base URL path carries a `.` or `..` segment (literal
/// or percent-encoded). Checked before `Url::parse` normalizes them away.
fn base_url_has_dot_segments(base_url: &str) -> bool {
	let after_scheme = base_url
		.split_once("://")
		.map_or(base_url, |(_, rest)| rest);
	let Some((_, path)) = after_scheme.split_once('/') else {
		return false;
	};
	path.split('/').any(|segment| {
		let decoded = segment.to_ascii_lowercase().replace("%2e", ".");
		decoded == "." || decoded == ".."
	})
}

/// Join a base URL with an endpoint path. A bare origin gets the
/// endpoint's `/v1/...` path verbatim; a base URL that already carries a
/// path (`/v1`, `/api/v1`, `/v1beta/openai`) replaces the endpoint's own
/// `/v1` prefix instead of duplicating it.
pub(crate) fn join_endpoint(base_url: &str, path: &str) -> String {
	let base = base_url.trim_end_matches('/');
	let base_path = base
		.split_once("://")
		.map_or("", |(_, rest)| rest.split_once('/').map_or("", |(_, path)| path));
	if base_path.is_empty() {
		format!("{base}{path}")
	} else {
		let endpoint = path.strip_prefix("/v1").unwrap_or(path);
		format!("{base}{endpoint}")
	}
}

/// Tri-state image support declared by a listed model: `Some(true)`
/// when its input modalities include `image`, `Some(false)` when a
/// non-empty modality list omits `image`, and `None` when modalities
/// are undeclared (mirrors the UI `supportsVision` gate: undeclared
/// permits images).
fn declared_image_support(model: &ModelInfo) -> Option<bool> {
	let modalities = model
		.input
		.as_ref()
		.filter(|modalities| !modalities.is_empty())?;
	Some(
		modalities
			.iter()
			.any(|modality| modality.eq_ignore_ascii_case("image")),
	)
}

/// Whether one model from a successful models list accepts images. An
/// unlisted model or undeclared input modalities stay unknown and
/// permit images, matching the UI gate.
fn listed_supports_images(models: &[ModelInfo], model: &str) -> bool {
	models
		.iter()
		.find(|listed| listed.id == model)
		.map_or(true, |listed| declared_image_support(listed).unwrap_or(true))
}

/// TTL for image-support resolutions (including cached unknown) and
/// recorded model windows: the next stream after expiry re-fetches the
/// models list instead of trusting stale knowledge for the process
/// lifetime.
const MODEL_CACHE_TTL: Duration = Duration::from_secs(300);

/// Hard bound on the per-model caches (expired entries pruned on
/// insert; new keys beyond the bound are not recorded).
const MODEL_CACHE_MAX_ENTRIES: usize = 1024;

/// Bound on the decoded-attachment cache (successful decodes only;
/// entries expire after [`MODEL_CACHE_TTL`], and the oldest entry
/// is evicted when the cache is full).
const DECODED_ATTACHMENT_MAX_ENTRIES: usize = 16;

pub struct RouterModelGateway {
	config:              RouterConfig,
	client:              reqwest::Client,
	/// Tri-state image support per model id (`Some(true)` declared
	/// `image`, `Some(false)` declared non-image modalities, `None`
	/// undeclared/unknown — permits images like the UI), stamped at
	/// resolution time. Resolved once per model from a *successful*
	/// models fetch; failed/timed-out fetches cache nothing, so a
	/// transient outage does not poison the model as text-only.
	/// Entries expire after [`MODEL_CACHE_TTL`] so a gateway-side
	/// capability change is picked up without a restart.
	image_cache:         RwLock<HashMap<String, (Option<bool>, Instant)>>,
	/// Context windows learned from successful models fetches,
	/// exposed to the engine via `known_model_windows` so
	/// auto-compaction works before any explicit `models.list` RPC.
	/// Entries expire after [`MODEL_CACHE_TTL`]; the next stream
	/// re-fetches on a miss or expiry.
	model_windows:       RwLock<HashMap<String, (u64, Instant)>>,
	/// Input caps / max outputs learned alongside `model_windows`
	/// (same TTL discipline) for engine compaction reserve math.
	model_input_limits:  RwLock<HashMap<String, (u64, Instant)>>,
	model_max_outputs:   RwLock<HashMap<String, (u64, Instant)>>,
	/// Successful non-image attachment base64 decodes, reused across
	/// request builds (history replay re-decodes every turn).
	/// Entries expire after [`MODEL_CACHE_TTL`]; bounded by
	/// [`DECODED_ATTACHMENT_MAX_ENTRIES`] with oldest-first eviction.
	decoded_attachments: DecodedAttachmentCache,
}

/// Outcome of the (at most one) models-list fetch attempted for a
/// single stream: warm-up and the image gate share it, so a cold
/// cache with an image attachment never pays for two fetches (the
/// second only ever re-ran after the first failed or timed out).
#[derive(Debug)]
enum ModelsFetch {
	/// No fetch attempted yet this stream (cache already knew the
	/// model); a later consumer may still fetch once.
	Known,
	/// Fetch succeeded and was recorded via `record_models`.
	Fetched(Vec<ModelInfo>),
	/// Fetch attempted this stream and failed, timed out, or was
	/// cancelled. Nothing was cached; later streams may retry, but
	/// this stream must not fetch again.
	Failed,
}

impl RouterModelGateway {
	pub fn new(config: RouterConfig) -> Result<Self> {
		validate_base_url(&config.base_url, config.allow_remote_api_url)?;
		let client_builder = if config.allow_remote_api_url {
			tls::remote_client_builder()
		} else {
			tls::loopback_client_builder()
		};
		let client = client_builder
			.connect_timeout(CONNECT_TIMEOUT)
			.build()
			.map_err(|error| ApiError::internal(format!("HTTP client build failed: {error}")))?;
		Ok(Self {
			config,
			client,
			image_cache: RwLock::new(HashMap::new()),
			model_windows: RwLock::new(HashMap::new()),
			model_input_limits: RwLock::new(HashMap::new()),
			model_max_outputs: RwLock::new(HashMap::new()),
			decoded_attachments: RwLock::new(HashMap::new()),
		})
	}

	fn endpoint(&self, path: &str) -> String {
		join_endpoint(&self.config.base_url, path)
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
		// Capture before the body read consumes the response (OMP
		// `turn-recovery.ts:2086-2091` honors the server-asked delay).
		let retry_after_ms = parse_retry_after_ms(response.headers());
		let detail = match read_error_body(response, cancel).await? {
			Some(body) => sanitize_error_text(&body, &self.config.api_key),
			None => None,
		};
		Ok(status_error_with_detail(status, detail, retry_after_ms))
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
		let warm = self.warm_model_windows(&request.model, &cancel).await;
		let supports_images = self
			.resolve_supports_images_after_warm(&request, &cancel, &warm)
			.await;
		let body = chat_request_body(&request, supports_images, &self.decoded_attachments)?;
		let request_builder = self
			.request(reqwest::Method::POST, "/v1/chat/completions")?
			.header(reqwest::header::CONTENT_TYPE, "application/json")
			.body(body);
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

	/// Cached tri-state image resolution for `model`, expiring entries
	/// past [`MODEL_CACHE_TTL`]. The outer `Option` is a cache hit
	/// (including a cached `None` unknown entry); the inner value is
	/// the tri-state capability. A failed re-fetch after expiry caches
	/// nothing and resolves unknown (permit) for that request; later
	/// streams retry.
	fn cached_image_support(&self, model: &str) -> Option<Option<bool>> {
		let now = Instant::now();
		let mut cache = self.image_cache.write().ok()?;
		match cache.get(model) {
			Some(&(supports, stamped)) if now.duration_since(stamped) < MODEL_CACHE_TTL => {
				Some(supports)
			},
			Some(_) => {
				cache.remove(model);
				None
			},
			None => None,
		}
	}

	/// Recorded context window for `model`, expiring stale entries.
	fn cached_model_window(&self, model: &str) -> Option<u64> {
		let now = Instant::now();
		let mut cache = self.model_windows.write().ok()?;
		match cache.get(model) {
			Some(&(window, stamped)) if now.duration_since(stamped) < MODEL_CACHE_TTL => Some(window),
			Some(_) => {
				cache.remove(model);
				None
			},
			None => None,
		}
	}

	/// Record one successful models fetch: image support for every
	/// listed model plus its positive context window, when declared.
	/// Callers invoke this only on the `Ok(models)` path — failures
	/// must not be recorded as negative knowledge.
	fn record_models(&self, models: &[ModelInfo]) {
		let now = Instant::now();
		if let Ok(mut cache) = self.image_cache.write() {
			prune_expired_images(&mut cache, now);
			for model in models {
				insert_bounded(&mut cache, model.id.clone(), (declared_image_support(model), now));
			}
		}
		if let Ok(mut windows) = self.model_windows.write() {
			prune_expired_windows(&mut windows, now);
			for model in models {
				if let Some(window) = model.context_window.filter(|w| *w > 0) {
					insert_bounded(&mut windows, model.id.clone(), (window, now));
				}
			}
		}
		if let Ok(mut limits) = self.model_input_limits.write() {
			prune_expired_windows(&mut limits, now);
			for model in models {
				if let Some(limit) = model.input_limit.filter(|w| *w > 0) {
					insert_bounded(&mut limits, model.id.clone(), (limit, now));
				}
			}
		}
		if let Ok(mut outputs) = self.model_max_outputs.write() {
			prune_expired_windows(&mut outputs, now);
			for model in models {
				if let Some(max_output) = model.max_output_tokens.filter(|w| *w > 0) {
					insert_bounded(&mut outputs, model.id.clone(), (max_output, now));
				}
			}
		}
	}

	/// Fetch the models list once for `model` and, only on success,
	/// record it via `record_models` (plus negative image knowledge
	/// when the model is absent from a successful list). Any failure,
	/// timeout, or cancel records nothing and yields
	/// [`ModelsFetch::Failed`]. This is the single fetch attempt
	/// shared by warm-up and the image gate within one stream.
	async fn fetch_and_record_models(&self, model: &str, cancel: &CancelSignal) -> ModelsFetch {
		let mut cancel_watch = cancel.clone();
		let fetched = tokio::select! {
			biased;
			_ = wait_cancelled(&mut cancel_watch) => return ModelsFetch::Failed,
			result = tokio::time::timeout(LIST_MODELS_TIMEOUT, self.list_models_inner()) => result,
		};
		match fetched {
			Ok(Ok(models)) => {
				self.record_models(&models);
				if !models.iter().any(|listed| listed.id == model) {
					if let Ok(mut cache) = self.image_cache.write() {
						insert_bounded(&mut cache, model.to_string(), (None, Instant::now()));
					}
				}
				ModelsFetch::Fetched(models)
			},
			_ => ModelsFetch::Failed,
		}
	}

	/// Best-effort context-window warmup on the stream path: when the
	/// requested model has no recorded window (and no resolved image
	/// entry, which implies a successful fetch already happened),
	/// fetch the model list once so the engine's auto-compaction has
	/// a window even if no `models.list` RPC ran first. Success is
	/// recorded via `record_models` (which also serves the image
	/// gate); any failure/timeout/cancel records nothing and is
	/// retried on a later stream. The fetch races the caller's
	/// cancel token, like the image-gate fetch. The outcome is
	/// returned so the image gate reuses this stream's attempt
	/// instead of refetching.
	async fn warm_model_windows(&self, model: &str, cancel: &CancelSignal) -> ModelsFetch {
		let known =
			self.cached_model_window(model).is_some() || self.cached_image_support(model).is_some();
		if known {
			return ModelsFetch::Known;
		}
		self.fetch_and_record_models(model, cancel).await
	}

	/// Standalone image resolution (no warm-up ran for this stream):
	/// delegates with [`ModelsFetch::Known`] so this call may make
	/// the stream's one fetch attempt itself.
	#[cfg(test)]
	async fn resolve_supports_images(&self, request: &ModelRequest, cancel: &CancelSignal) -> bool {
		self
			.resolve_supports_images_after_warm(request, cancel, &ModelsFetch::Known)
			.await
	}

	/// Image capability for one request (OMP TS `model.input` gate,
	/// `session/session-provider-boundary.ts:233`): declared input
	/// modalities decide, mirroring the UI tri-state permit (undeclared
	/// modalities or an unlisted model permit images; explicit
	/// non-image modalities block them). The resolution is fetched once
	/// per model (via the models list) and cached per model in
	/// `image_cache` only on a successful fetch; a model absent from a
	/// successful list, or one declaring no modalities, caches unknown
	/// (`None`, permits images). A failed/timed-out fetch resolves
	/// unknown (permits) for this request but caches nothing, so a
	/// later request can retry once the router is reachable again. The
	/// fetch races the caller's cancel token so cancelling during the
	/// models fetch is honored immediately; a cancelled fetch caches
	/// nothing.
	///
	/// `warm` is this stream's already-attempted fetch outcome: a
	/// fetched list is reused directly, and a failed attempt resolves
	/// unknown without a second fetch this stream.
	async fn resolve_supports_images_after_warm(
		&self,
		request: &ModelRequest,
		cancel: &CancelSignal,
		warm: &ModelsFetch,
	) -> bool {
		let has_image = request
			.iter_messages()
			.flat_map(|message| message.attachments.iter())
			.any(|attachment| attachment.is_image());
		if !has_image {
			return false;
		}
		if let Some(supports) = self.cached_image_support(&request.model) {
			return supports.unwrap_or(true);
		}
		match warm {
			ModelsFetch::Fetched(models) => listed_supports_images(models, &request.model),
			ModelsFetch::Failed => true,
			ModelsFetch::Known => match self.fetch_and_record_models(&request.model, cancel).await {
				ModelsFetch::Fetched(models) => listed_supports_images(&models, &request.model),
				_ => true,
			},
		}
	}

	async fn consume_stream_chunks(
		&self,
		chunks: ChunkStream,
		cancel: &CancelSignal,
		on_delta: &DeltaCallback,
	) -> Result<ModelResponse> {
		consume_stream_chunks_with_grace(chunks, cancel, on_delta, POST_FINISH_GRACE).await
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
			.map_err(|error| {
				let usage = accumulator.usage_snapshot();
				attach_usage_to_error(error, usage.as_ref())
			})
			.map_err(|error| non_stream_error(error, &body, secret))?;
		let usage = accumulator.usage_snapshot();
		accumulator
			.finish()
			.map_err(|error| attach_usage_to_error(error, usage.as_ref()))
			.map_err(|error| non_stream_error(error, &body, secret))
	}
}

/// Drain parsed chunks into the final response.
///
/// Once a `finish_reason` has been seen, the deadline for the next
/// chunk shrinks to `grace` (OMP `openai-completions.ts:589,1099-1133`
/// post-finish grace of 2.5s): compliant hosts follow the finish chunk
/// with an optional usage trailer and `[DONE]`, so the window only
/// elapses on hosts that hold the connection open after the response
/// logically completed. Expiry finalizes the accumulated response as a
/// success (synthetic terminal) instead of letting the idle timeout
/// discard a complete answer; the 60s idle timeout remains the
/// pre-finish behavior enforced by `guarded_body_stream`.
async fn consume_stream_chunks_with_grace(
	mut chunks: ChunkStream,
	cancel: &CancelSignal,
	on_delta: &DeltaCallback,
	grace: Duration,
) -> Result<ModelResponse> {
	let mut accumulator = StreamAccumulator::default();
	let mut terminal = false;
	loop {
		if is_cancelled(cancel) {
			let usage = accumulator.usage_snapshot();
			return Err(attach_usage_to_error(ApiError::cancelled(), usage.as_ref()));
		}
		let next = if accumulator.finish_reason_seen() {
			let mut cancel_watch = cancel.clone();
			tokio::select! {
				biased;
				_ = wait_cancelled(&mut cancel_watch) => {
					let usage = accumulator.usage_snapshot();
					return Err(attach_usage_to_error(ApiError::cancelled(), usage.as_ref()));
				},
				_ = tokio::time::sleep(grace) => {
					terminal = true;
					break;
				},
				item = chunks.next() => item,
			}
		} else {
			chunks.next().await
		};
		let Some(item) = next else {
			break;
		};
		let chunk = item.map_err(|error| {
			let usage = accumulator.usage_snapshot();
			attach_usage_to_error(error, usage.as_ref())
		})?;
		let is_done = chunk.is_done;
		accumulator.push(chunk, on_delta).map_err(|error| {
			let usage = accumulator.usage_snapshot();
			attach_usage_to_error(error, usage.as_ref())
		})?;
		if is_done {
			terminal = true;
			break;
		}
	}
	if !terminal {
		let usage = accumulator.usage_snapshot();
		return Err(attach_usage_to_error(
			ApiError::new(ErrorCode::Protocol, "router stream ended without a terminal event"),
			usage.as_ref(),
		));
	}
	let usage = accumulator.usage_snapshot();
	accumulator
		.finish()
		.map_err(|error| attach_usage_to_error(error, usage.as_ref()))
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
		self.record_models(&models);
		Ok(models)
	}

	fn known_model_windows(&self) -> HashMap<String, u64> {
		let now = Instant::now();
		self
			.model_windows
			.read()
			.map(|cache| {
				cache
					.iter()
					.filter(|(_, (_, stamped))| now.duration_since(*stamped) < MODEL_CACHE_TTL)
					.map(|(id, (window, _))| (id.clone(), *window))
					.collect()
			})
			.unwrap_or_default()
	}

	fn known_model_input_limits(&self) -> HashMap<String, u64> {
		let now = Instant::now();
		self
			.model_input_limits
			.read()
			.map(|cache| {
				cache
					.iter()
					.filter(|(_, (_, stamped))| now.duration_since(*stamped) < MODEL_CACHE_TTL)
					.map(|(id, (limit, _))| (id.clone(), *limit))
					.collect()
			})
			.unwrap_or_default()
	}

	fn known_model_max_output_tokens(&self) -> HashMap<String, u64> {
		let now = Instant::now();
		self
			.model_max_outputs
			.read()
			.map(|cache| {
				cache
					.iter()
					.filter(|(_, (_, stamped))| now.duration_since(*stamped) < MODEL_CACHE_TTL)
					.map(|(id, (max_output, _))| (id.clone(), *max_output))
					.collect()
			})
			.unwrap_or_default()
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
/// Total SSE wire bound. The 4 MiB predecessor counted per-token SSE
/// framing overhead (~100B per 1-3 char delta), so a long completion
/// died mid-stream despite a small accumulated payload; OMP's
/// `readSseJson` (`utils/stream.ts:239+`) imposes no total cap. 64 MiB
/// keeps a hard safety bound without the framing false positives.
const MAX_SSE_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_ERROR_MESSAGE_CHARS: usize = 500;
const MAX_ERROR_DETAIL_CHARS: usize = 500;
const MAX_ERROR_BODY_BYTES: usize = 16 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const LIST_MODELS_TIMEOUT: Duration = Duration::from_secs(30);
const RESPONSE_HEADER_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Post-finish grace before finalizing without `[DONE]` (OMP
/// `openai-completions.ts:589` `OPENAI_COMPLETIONS_POST_FINISH_GRACE_MS`).
const POST_FINISH_GRACE: Duration = Duration::from_millis(2500);
const ERROR_BODY_TIMEOUT: Duration = Duration::from_secs(2);

/// ASCII case-insensitive substring lookup used by the provider-error
/// text classifiers.
fn contains_ascii_case_insensitive(text: &str, needle: &str) -> bool {
	!needle.is_empty()
		&& text
			.as_bytes()
			.windows(needle.len())
			.any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

/// Context-capacity evidence in provider error text: the message needles
/// ported from omp2 `crates/ai/src/error.rs`
/// (`has_context_overflow_evidence`, MIT, Copyright (c) 2026 Stencil Labs,
/// Inc.; see THIRD-PARTY-NOTICES.txt), plus the common OpenAI
/// `context_length_exceeded` / `context_window_exceeded` /
/// `token_limit_exceeded` code spellings.
/// The upstream helper is private; the list is copied verbatim apart from
/// those three underscore aliases.
pub(super) fn has_context_overflow_evidence(text: &str) -> bool {
	const DIRECT: &[&str] = &[
		"prompt is too long",
		"input is too long for requested model",
		"exceeds the context window",
		"maximum context length",
		"maximum prompt length",
		"reduce the length of the messages",
		"exceeds the available context size",
		"context window exceeded",
		"context window overflow",
		"context window too small",
		"context length exceeded",
		"context length overflow",
		"context length too small",
		"context size exceeded",
		"context size overflow",
		"context size too small",
		"too many tokens",
		"token limit exceeded",
		"model_context_window_exceeded",
		"prompt filled the context window",
		"context_length_exceeded",
		"context_window_exceeded",
		"token_limit_exceeded",
	];
	let contains = |needle: &str| contains_ascii_case_insensitive(text, needle);
	DIRECT.iter().any(|needle| contains(needle))
		|| (contains("request_too_large") && contains("token"))
		|| (contains("requested token") && (contains("exceed") || contains("maximum")))
		|| (contains("exceeds the limit of") && contains("token"))
		|| (contains("chat history exceeds the") && contains("-message limit"))
}

/// Explicit context/token capacity words required before an HTTP 413
/// (payload too large) is treated as a context overflow.
fn has_explicit_context_or_token_words(text: &str) -> bool {
	contains_ascii_case_insensitive(text, "token")
		|| contains_ascii_case_insensitive(text, "context")
}

/// True when `status` + `text` identify a context-capacity overflow. A bare
/// HTTP 413 stays `InvalidRequest` unless the body also names tokens or
/// context explicitly.
pub(super) fn is_context_overflow(status: Option<u16>, text: &str) -> bool {
	has_context_overflow_evidence(text)
		&& (status != Some(413) || has_explicit_context_or_token_words(text))
}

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

/// Redact the API key, then collapse control characters and whitespace into
/// single spaces so a provider body cannot forge log/error structure. Returns
/// the full collapsed text so callers can classify it before redacting the
/// credential shapes and capping the stored detail.
fn sanitize_error_text(body: &[u8], secret: &str) -> Option<String> {
	let mut text = String::from_utf8_lossy(body).into_owned();
	text = redact_text(secret, &text);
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
	Some(collapsed)
}

/// Redact the API key and credential shapes before truncating, then collapse
/// control characters and whitespace into single spaces so a provider body
/// cannot forge log/error structure.
fn sanitize_error_detail(body: &[u8], secret: &str) -> Option<String> {
	let collapsed = redact_secrets(&sanitize_error_text(body, secret)?);
	Some(collapsed.chars().take(MAX_ERROR_DETAIL_CHARS).collect())
}

/// Replace every occurrence of `secret` with `[redacted]`; empty
/// secret returns the text unchanged. Single redaction rule for the
/// router and web_search error paths.
pub(crate) fn redact_text(secret: &str, text: &str) -> String {
	if secret.is_empty() {
		text.to_string()
	} else {
		text.replace(secret, "[redacted]")
	}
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
	let ApiError { code, message, details, retry_after_ms } = error;
	let message = redact_text(secret, &message);
	let message = redact_secrets(&message);
	let message = truncate_error_message(&message);
	let details = details.map(|value| sanitize_error_body_detail(redact_value(value, secret)));
	ApiError { code, message, details, retry_after_ms }
}

/// Normalize the optional raw body snippet attached by SSE JSON fallback
/// errors: collapse control characters/whitespace and cap its length exactly as
/// the non-stream path does, keeping secrets already redacted by
/// `redact_value`.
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
		Value::String(text) => Value::String(redact_secrets(&redact_text(secret, &text))),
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
	// Per-entry tolerance: the body parses as a generic value first and
	// each entry is read field-by-field, so one non-object or mistyped
	// entry is skipped instead of failing the whole list. Only a body
	// that is not a `{"data": [...]}` object or a bare array at all is
	// a protocol error.
	fn positive(value: Option<&Value>) -> Option<u64> {
		let count =
			match value? {
				Value::Number(number) => number
					.as_u64()
					.or_else(|| number.as_i64().and_then(|n| u64::try_from(n).ok()))
					.or_else(|| {
						number.as_f64().and_then(|float| {
							(float.is_finite()
								&& float >= 0.0 && float.fract() == 0.0
								&& float < 18_446_744_073_709_551_616.0)
								.then(|| float as u64)
						})
					}),
				Value::String(text) => {
					let text = text.trim();
					text.parse::<u64>().ok().or_else(|| {
						text.parse::<f64>().ok().and_then(|float| {
							(float.is_finite()
								&& float >= 0.0 && float.fract() == 0.0
								&& float < 18_446_744_073_709_551_616.0)
								.then(|| float as u64)
						})
					})
				},
				_ => None,
			}?;
		(count > 0).then_some(count)
	}
	fn text(value: Option<&Value>) -> Option<String> {
		value.and_then(Value::as_str).map(str::to_string)
	}
	fn nested<'a>(parent: Option<&'a Value>, key: &str) -> Option<&'a Value> {
		parent.and_then(|value| value.get(key))
	}
	fn flag(value: Option<&Value>) -> Option<bool> {
		match value {
			Some(Value::Bool(flag)) => Some(*flag),
			Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
				"true" => Some(true),
				"false" => Some(false),
				_ => None,
			},
			_ => None,
		}
	}
	fn modalities(value: Option<&Value>) -> Option<Vec<String>> {
		let items: Vec<String> = match value {
			Some(Value::Array(items)) => items
				.iter()
				.filter_map(Value::as_str)
				.map(|text| text.trim().to_string())
				.filter(|text| !text.is_empty())
				.collect(),
			Some(Value::String(text)) => text
				.split(',')
				.map(|part| part.trim().to_string())
				.filter(|part| !part.is_empty())
				.collect(),
			_ => Vec::new(),
		};
		(!items.is_empty()).then_some(items)
	}
	/// Thinking effort levels from `thinking.levels[]` (or a bare
	/// `thinking[]` array): normalized lowercase, `"off"` mapped to
	/// `"none"`, deduped in declaration order, capped at 8.
	fn parse_thinking_levels(value: Option<&Value>) -> Option<Vec<String>> {
		let items = match value {
			Some(Value::Array(items)) => items,
			Some(Value::Object(map)) => map.get("levels")?.as_array()?,
			_ => return None,
		};
		let mut levels: Vec<String> = Vec::new();
		for item in items {
			let Some(text) = item.as_str() else {
				continue;
			};
			let level = text.trim().to_lowercase();
			if level.is_empty() {
				continue;
			}
			let level = if level == "off" {
				"none".to_string()
			} else {
				level
			};
			if !levels.contains(&level) {
				levels.push(level);
			}
			if levels.len() >= 8 {
				break;
			}
		}
		(!levels.is_empty()).then_some(levels)
	}
	fn rate(value: Option<&Value>) -> Option<f64> {
		let raw = match value? {
			Value::Number(number) => number.as_f64()?,
			Value::String(text) => text.trim().parse::<f64>().ok()?,
			_ => return None,
		};
		(raw.is_finite() && raw >= 0.0).then_some(raw)
	}
	fn rate_of(parent: Option<&Value>, keys: &[&str]) -> Option<f64> {
		keys.iter().find_map(|key| rate(nested(parent, key)))
	}
	// Cost shapes seen on /v1/models wires: OMP/legacy catalog
	// `{input,output,cacheRead,cacheWrite}` and OpenRouter-style
	// `pricing{prompt,completion,...}` with string rates. Unknown or
	// negative entries are dropped per-field; all-absent stays absent.
	fn parse_cost(block: Option<&Value>) -> Option<ModelCost> {
		let cost = ModelCost {
			input:       rate_of(block, &["input", "prompt"]),
			output:      rate_of(block, &["output", "completion"]),
			cache_read:  rate_of(block, &["cache_read", "cacheRead", "cache_read_tokens"]),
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
	let root: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
	let entries: &Vec<Value> = match &root {
		Value::Array(items) => items,
		Value::Object(object) => match object.get("data").and_then(Value::as_array) {
			Some(items) => items,
			None => return Err(invalid()),
		},
		_ => return Err(invalid()),
	};
	let models: Vec<ModelInfo> = entries
		.iter()
		.filter_map(|entry| {
			let object = entry.as_object()?;
			let id = object.get("id").and_then(Value::as_str)?.to_string();
			let get = |key: &str| object.get(key);
			let limit = get("limit");
			let model_info = get("model_info");
			let capabilities = get("capabilities");
			let context_length = positive(get("context_length"));
			let max_context_length = positive(get("max_context_length"));
			// A deployment cap (`max_context_length`) below the model
			// window (`context_length`) binds: both present takes the
			// smaller, at the `context_length` precedence position.
			let paired_window = match (context_length, max_context_length) {
				(Some(length), Some(cap)) => Some(length.min(cap)),
				(Some(length), None) => Some(length),
				(None, _) => None,
			};
			let context_window = positive(get("context_window"))
				.or(paired_window)
				.or_else(|| positive(get("max_model_len")))
				.or(max_context_length)
				.or_else(|| positive(get("contextWindow")))
				.or_else(|| positive(get("max_input_tokens")))
				.or_else(|| positive(nested(limit, "context")))
				.or_else(|| positive(nested(model_info, "max_input_tokens")));
			let input_limit = positive(get("input_limit"))
				.or_else(|| positive(get("input_token_limit")))
				.or_else(|| positive(nested(limit, "input")));
			let max_output_tokens = positive(get("max_output_tokens"))
				.or_else(|| positive(get("max_tokens")))
				.or_else(|| positive(get("max_completion_tokens")))
				.or_else(|| positive(nested(limit, "output")))
				.map(|output| context_window.map_or(output, |window| output.min(window)));
			// Optional capability/cost metadata (OMP TS
			// config/model-registry.ts:2768-2772): absent upstream
			// stays absent here and renders as no badge downstream.
			let reasoning = flag(get("reasoning"))
				.or_else(|| flag(nested(capabilities, "reasoning")))
				.or_else(|| get("thinking").filter(|v| v.is_object()).map(|_| true));
			let mut input = modalities(get("input"))
				.or_else(|| modalities(get("input_modalities")))
				.or_else(|| modalities(get("supportedInputModalities")))
				.or_else(|| modalities(get("modalities")))
				.or_else(|| modalities(nested(capabilities, "input")));
			if input.is_none() && flag(nested(capabilities, "vision")) == Some(true) {
				input = Some(vec!["image".to_string()]);
			}
			let cost = parse_cost(get("cost")).or_else(|| parse_cost(get("pricing")));
			let thinking_levels = parse_thinking_levels(get("thinking"));
			Some(ModelInfo {
				id,
				context_window,
				input_limit,
				max_output_tokens,
				display_name: text(get("display_name")).or_else(|| text(get("name"))),
				owned_by: text(get("owned_by")),
				reasoning,
				thinking_levels,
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

/// Parse a `Retry-After` header into milliseconds: delay-seconds
/// (integer or fractional) or an HTTP-date in any RFC 9110 form
/// (IMF-fixdate, RFC 850, asctime — via the `httpdate` crate).
/// Past dates and garbage yield `None`.
fn parse_retry_after_ms(headers: &reqwest::header::HeaderMap) -> Option<u64> {
	let value = headers
		.get(reqwest::header::RETRY_AFTER)?
		.to_str()
		.ok()?
		.trim();
	if value.is_empty() {
		return None;
	}
	if let Ok(seconds) = value.parse::<u64>() {
		return seconds.checked_mul(1000);
	}
	if let Ok(seconds) = value.parse::<f64>()
		&& seconds.is_finite()
		&& seconds >= 0.0
	{
		return Some((seconds * 1000.0).round() as u64);
	}
	let target = parse_http_date_epoch_secs(value)?;
	let now = std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.ok()?
		.as_secs();
	target
		.checked_sub(now)
		.and_then(|delta| delta.checked_mul(1000))
}

/// Parse an HTTP-date to epoch seconds via the `httpdate` crate.
/// Unlike the previous hand-rolled parser this also accepts the
/// obsolete RFC 850/asctime forms (RFC 9110 recipients must parse all
/// three) and rejects impossible calendar dates the old arithmetic
/// rolled over; pre-epoch dates yield `None` via `duration_since`.
fn parse_http_date_epoch_secs(value: &str) -> Option<u64> {
	let parsed = httpdate::parse_http_date(value).ok()?;
	parsed
		.duration_since(std::time::UNIX_EPOCH)
		.ok()
		.map(|duration| duration.as_secs())
}

fn status_error_with_detail(
	status: reqwest::StatusCode,
	detail: Option<String>,
	retry_after_ms: Option<u64>,
) -> ApiError {
	let mut error = status_error(status);
	if let Some(detail) = detail {
		// Classify on the full untruncated message before capping the
		// stored detail so an overflow phrase past the 500-char cap
		// still triggers reactive compaction.
		if is_context_overflow(Some(status.as_u16()), &detail) {
			error.code = ErrorCode::ContextOverflow;
		}
		let detail: String = redact_secrets(&detail)
			.chars()
			.take(MAX_ERROR_DETAIL_CHARS)
			.collect();
		error.details = Some(Value::String(detail));
	}
	error.retry_after_ms = retry_after_ms;
	error
}

/// Serialized `tools` arrays keyed by roster fingerprint, so
/// per-actor latched rosters and subagents share one cache entry
/// per distinct roster instead of re-serializing every step.
/// Bounded (cleared wholesale at capacity); fingerprint `0`
/// (empty/unset roster) never enters the cache.
static TOOLS_JSON_CACHE: LazyLock<std::sync::RwLock<std::collections::HashMap<u64, Arc<str>>>> =
	LazyLock::new(|| std::sync::RwLock::new(std::collections::HashMap::new()));

fn tools_json_cached(tools: &[ToolDefinition], fingerprint: u64) -> Arc<str> {
	if let Some(hit) = TOOLS_JSON_CACHE
		.read()
		.unwrap_or_else(std::sync::PoisonError::into_inner)
		.get(&fingerprint)
	{
		return Arc::clone(hit);
	}
	let serialized: Arc<str> = Arc::from(serialize_tools(tools).as_str());
	let mut cache = TOOLS_JSON_CACHE
		.write()
		.unwrap_or_else(std::sync::PoisonError::into_inner);
	if cache.len() >= 8 {
		cache.clear();
	}
	cache.insert(fingerprint, Arc::clone(&serialized));
	serialized
}

/// The `tools` construction the request body carried before
/// caching, kept verbatim (same `json!` tree, same key order under
/// `preserve_order`) so the cached bytes are identical to the old
/// per-step `Value` serialization.
fn serialize_tools(tools: &[ToolDefinition]) -> String {
	let values: Vec<Value> = tools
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
		.collect();
	serde_json::to_string(&values).expect("tool definitions are plain JSON values")
}

/// Successful attachment base64 decodes shared across request builds,
/// each stamped at decode time for [`MODEL_CACHE_TTL`] expiry.
///
/// Keys are bounded samples of the payload (length + first/last
/// bytes), never the full multi-MiB string: hashing the entire
/// base64 text on every lookup cost more than the decode it saved.
/// A sample-key hit is served only after full-equality verification
/// against the retained payload (a memcmp on hits only), preserving
/// the old exact-key equivalence — a hit can never serve another
/// attachment's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct AttachmentCacheKey {
	len:  usize,
	head: [u8; ATTACHMENT_KEY_SAMPLE],
	tail: [u8; ATTACHMENT_KEY_SAMPLE],
}

const ATTACHMENT_KEY_SAMPLE: usize = 32;

fn attachment_cache_key(data_base64: &str) -> AttachmentCacheKey {
	let bytes = data_base64.as_bytes();
	let len = bytes.len();
	let mut head = [0u8; ATTACHMENT_KEY_SAMPLE];
	let head_len = len.min(ATTACHMENT_KEY_SAMPLE);
	head[..head_len].copy_from_slice(&bytes[..head_len]);
	let mut tail = [0u8; ATTACHMENT_KEY_SAMPLE];
	if len > 0 {
		let tail_len = len.min(ATTACHMENT_KEY_SAMPLE);
		tail[..tail_len].copy_from_slice(&bytes[len - tail_len..]);
	}
	AttachmentCacheKey { len, head, tail }
}

type DecodedAttachmentCache = RwLock<HashMap<AttachmentCacheKey, (Arc<str>, Arc<[u8]>, Instant)>>;

/// Decode `data_base64` through the bounded cache; failures are not
/// cached. Entries expire after [`MODEL_CACHE_TTL`]; when the cache
/// is full the oldest entry is evicted (never a wholesale clear).
fn decode_attachment_cached(
	cache: &DecodedAttachmentCache,
	data_base64: &Arc<str>,
) -> Option<Arc<[u8]>> {
	let now = Instant::now();
	let key = attachment_cache_key(data_base64);
	if let Ok(read) = cache.read()
		&& let Some((payload, bytes, stamped)) = read.get(&key)
		&& now.duration_since(*stamped) < MODEL_CACHE_TTL
		&& &**payload == &**data_base64
	{
		return Some(Arc::clone(bytes));
	}
	let decoded: Arc<[u8]> = aragent_engine::decode_base64(data_base64).ok()?.into();
	if let Ok(mut write) = cache.write() {
		// Expired entries go first; then, if still at the bound and
		// the key is new, evict only the oldest entry.
		write.retain(|_, (_, _, stamped)| now.duration_since(*stamped) < MODEL_CACHE_TTL);
		if write.len() >= DECODED_ATTACHMENT_MAX_ENTRIES && !write.contains_key(&key) {
			if let Some(oldest) = write
				.iter()
				.min_by_key(|(_, (_, _, stamped))| *stamped)
				.map(|(key, _)| *key)
			{
				write.remove(&oldest);
			}
		}
		write.insert(key, (Arc::clone(data_base64), Arc::clone(&decoded), Instant::now()));
	}
	Some(decoded)
}

/// Drop expired image resolutions before recording a fresh fetch.
fn prune_expired_images(cache: &mut HashMap<String, (Option<bool>, Instant)>, now: Instant) {
	cache.retain(|_, (_, stamped)| now.duration_since(*stamped) < MODEL_CACHE_TTL);
}

/// Drop expired model windows before recording a fresh fetch.
fn prune_expired_windows(cache: &mut HashMap<String, (u64, Instant)>, now: Instant) {
	cache.retain(|_, (_, stamped)| now.duration_since(*stamped) < MODEL_CACHE_TTL);
}

/// Insert unless the cache is at its bound and the key is new.
fn insert_bounded<K, V>(cache: &mut HashMap<K, V>, key: K, value: V)
where
	K: Eq + std::hash::Hash,
{
	if cache.len() >= MODEL_CACHE_MAX_ENTRIES && !cache.contains_key(&key) {
		return;
	}
	cache.insert(key, value);
}

fn chat_request_body(
	request: &ModelRequest,
	supports_images: bool,
	decode_cache: &DecodedAttachmentCache,
) -> Result<String> {
	if request.model.trim().is_empty() {
		return Err(ApiError::invalid_request("model must not be empty"));
	}
	// Glue every system-role message (the system-context prefix plus any
	// system message carried in history, e.g. compaction) into ONE
	// leading `role: system` message. Some OpenAI-compatible proxies and
	// CPA translators keep only the first or last system message; a
	// single block gets every provider the same text. The first system
	// message (the Frozen/Stable prefix) stays byte-for-byte at the start,
	// with subsequent blocks appended after `\n\n`.
	let mut system_text = String::new();
	let mut system_attachments = Vec::new();
	let mut has_system = false;
	let mut messages = Vec::new();
	for message in request.iter_messages() {
		if message.role == MessageRole::System {
			if has_system {
				system_text.push_str("\n\n");
			}
			has_system = true;
			system_text.push_str(&message.text);
			system_attachments.extend(message.attachments.iter().cloned());
			continue;
		}
		messages.push(wire_message(message, supports_images, decode_cache));
	}
	if has_system {
		let mut system = Message::system(system_text);
		system.attachments = system_attachments;
		messages.insert(0, wire_message(&system, supports_images, decode_cache));
	}
	// Manual assembly instead of a `RawValue` embed (the workspace
	// `serde_json` enables only `preserve_order`, not `raw_value`):
	// serialize the same head object the old code built, then
	// splice the cached tools bytes in before the closing brace.
	// Key order is the old insertion order: model, stream,
	// stream_options, messages, tools, tool_choice. The optional
	// per-prompt fields (`reasoning_effort`, then
	// `max_completion_tokens`) are appended after those keys only
	// when `Some`, so a request with both `None` stays
	// byte-identical to the pre-field shape.
	let head = json!({
		"model": request.model,
		"stream": true,
		"stream_options": {
			"include_usage": true,
		},
		"messages": messages,
	});
	let mut body = serde_json::to_string(&head)
		.map_err(|error| ApiError::internal(format!("request body serialize failed: {error}")))?;
	if !request.tools.is_empty() {
		// Fingerprint-keyed cache: latched rosters borrow the cached
		// segment; fingerprint 0 (unset) serializes per request.
		let cached = (request.roster_fingerprint != 0)
			.then(|| tools_json_cached(&request.tools, request.roster_fingerprint));
		let serialized;
		let tools_json: &str = if let Some(cached) = &cached {
			cached.as_ref()
		} else {
			serialized = serialize_tools(&request.tools);
			serialized.as_str()
		};
		body.pop();
		body.push_str(",\"tools\":");
		body.push_str(tools_json);
		body.push_str(",\"tool_choice\":\"auto\"}");
	}
	let mut extra = String::new();
	if let Some(level) = &request.thinking_level {
		extra.push_str(",\"reasoning_effort\":");
		extra.push_str(
			&serde_json::to_string(level).map_err(|error| {
				ApiError::internal(format!("request body serialize failed: {error}"))
			})?,
		);
	}
	if let Some(max_output_tokens) = request.max_output_tokens {
		extra.push_str(&format!(",\"max_completion_tokens\":{max_output_tokens}"));
	}
	if !extra.is_empty() {
		body.pop();
		body.push_str(&extra);
		body.push('}');
	}
	Ok(body)
}

fn wire_message(
	message: &Message,
	supports_images: bool,
	decode_cache: &DecodedAttachmentCache,
) -> Value {
	let role = match message.role {
		MessageRole::System => "system",
		MessageRole::User => "user",
		MessageRole::Assistant => "assistant",
		MessageRole::Tool => "tool",
	};
	let mut value = json!({
		"role": role,
		"content": wire_content(message, supports_images, decode_cache),
	});
	// Replay preserved reasoning for thinking providers (OMP
	// `transform-messages.ts:972-976`): `Message.reasoning` is added by
	// the loop/context slice; emitted only when non-empty so plain
	// assistant turns stay byte-identical.
	if message.role == MessageRole::Assistant && !message.reasoning.is_empty() {
		value["reasoning_content"] = json!(message.reasoning);
	}
	if message.role == MessageRole::Assistant && !message.tool_calls.is_empty() {
		let calls = message
			.tool_calls
			.iter()
			.map(|call| {
				let mut object = json!({
					"id": call.id,
					"type": "function",
					"function": {
						"name": call.name,
						"arguments": serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".to_string())
					}
				});
				if let Some(signature) = &call.thought_signature {
					object["extra_content"] = json!({"google": {"thought_signature": signature}});
				}
				object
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
fn wire_content(
	message: &Message,
	supports_images: bool,
	decode_cache: &DecodedAttachmentCache,
) -> Value {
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
			match decode_attachment_cached(decode_cache, &attachment.data_base64) {
				Some(bytes) => {
					let content = String::from_utf8_lossy(&bytes).into_owned();
					parts.push(json!({
						"type": "text",
						"text": format!(
							"\n\n<file name=\"{}\" mime=\"{}\">\n````\n{}\n````\n</file>",
							name, attachment.mime, content
						),
					}));
				},
				None => text.push_str(&format!("\n[File #{} could not be decoded]", index + 1)),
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
	fn loopback_optional_key_allows_empty_on_loopback_only() {
		assert!(RouterConfig::with_loopback_optional_key("http://127.0.0.1:8317", "").is_ok());
		assert!(RouterConfig::with_loopback_optional_key("http://localhost:8317", "").is_ok());
		assert!(RouterConfig::with_loopback_optional_key("http://10.0.0.5:8317", "").is_err());
		assert!(
			RouterConfig::with_loopback_optional_key("http://127.0.0.1:8317", "bad\nkey").is_err()
		);
		assert!(RouterConfig::with_remote_api_url("https://api.example.com", "").is_err());
		assert!(RouterConfig::new("http://127.0.0.1:8317", "").is_err());
	}

	#[test]
	fn rejects_non_loopback_https_and_accepts_loopback_variants() {
		assert!(RouterConfig::new("https://127.0.0.1:8317", "key").is_ok());
		assert!(RouterConfig::new("https://localhost:8317", "key").is_ok());
		assert!(RouterConfig::new("https://[::1]:8317", "key").is_ok());
		assert!(RouterConfig::new("https://example.com:8317", "key").is_err());
		assert!(RouterConfig::with_remote_api_url("https://example.com:8317", "key").is_ok());
		assert!(RouterConfig::with_remote_api_url("https://example.com:8317/v1", "key").is_ok());
		assert!(RouterConfig::with_remote_api_url("https://example.com:8317/api/v1", "key").is_ok());
		assert!(
			RouterConfig::with_remote_api_url("https://example.com:8317/v1beta/openai", "key").is_ok()
		);
		assert!(RouterConfig::new("https://127.0.0.2:8317", "key").is_ok());
	}

	#[test]
	fn rejects_dot_segments_in_remote_base_url() {
		for base in [
			"https://example.com:8317/..",
			"https://example.com:8317/../v1",
			"https://example.com:8317/v1/../admin",
			"https://example.com:8317/v1/%2e%2e/admin",
			"https://example.com:8317/./v1",
		] {
			assert!(
				RouterConfig::with_remote_api_url(base, "key").is_err(),
				"{base} must be rejected"
			);
		}
		assert!(
			RouterConfig::with_remote_api_url("https://example.com:8317/v1/my..path", "key").is_ok()
		);
	}

	#[test]
	fn joins_endpoint_without_duplicating_base_path() {
		assert_eq!(
			join_endpoint("https://host", "/v1/chat/completions"),
			"https://host/v1/chat/completions"
		);
		assert_eq!(
			join_endpoint("https://host/", "/v1/chat/completions"),
			"https://host/v1/chat/completions"
		);
		assert_eq!(
			join_endpoint("https://host/v1", "/v1/chat/completions"),
			"https://host/v1/chat/completions"
		);
		assert_eq!(join_endpoint("https://host/v1/", "/v1/models"), "https://host/v1/models");
		assert_eq!(
			join_endpoint("https://host/api/v1", "/v1/chat/completions"),
			"https://host/api/v1/chat/completions"
		);
		assert_eq!(
			join_endpoint("https://host/v1beta/openai", "/v1/chat/completions"),
			"https://host/v1beta/openai/chat/completions"
		);
		assert_eq!(
			join_endpoint("https://host/api", "/v1/chat/completions"),
			"https://host/api/chat/completions"
		);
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
				{"id":"d","reasoning":"yes","input":[],"cost":{"input":-2,"output":"junk"}},
				{"id":"e","thinking":{"levels":["low","high"]},"supportedInputModalities":["text","image"]},
				{"id":"f","thinking":["off"," Medium ","low","low",""]}
			]}"#,
		)
		.expect("models");
		assert_eq!(models[0].reasoning, Some(true));
		assert_eq!(
			models[0].input.as_deref(),
			Some(["text".to_string(), "image".to_string()].as_slice())
		);
		let cost_a = models[0].cost.as_ref().expect("cost a");
		assert_eq!(cost_a.input, Some(1.5));
		assert_eq!(cost_a.output, Some(6.0));
		assert_eq!(cost_a.cache_read, Some(0.3));
		assert_eq!(cost_a.cache_write, Some(2.0));

		assert_eq!(models[1].reasoning, Some(false));
		assert_eq!(
			models[1].input.as_deref(),
			Some(["text".to_string(), "image".to_string()].as_slice())
		);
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

		assert_eq!(models[4].reasoning, Some(true));
		assert_eq!(
			models[4].input.as_deref(),
			Some(["text".to_string(), "image".to_string()].as_slice())
		);
		assert_eq!(
			models[4].thinking_levels.as_deref(),
			Some(["low".to_string(), "high".to_string()].as_slice())
		);
		assert_eq!(models[0].thinking_levels, None);
		// "off" normalizes to "none"; trim/lowercase/dedupe applied.
		assert_eq!(
			models[5].thinking_levels.as_deref(),
			Some(["none".to_string(), "medium".to_string(), "low".to_string()].as_slice())
		);
	}

	#[test]
	fn system_messages_are_glued_into_one_leading_message_preserving_prefix() {
		let request = ModelRequest {
			model:               "m".to_string(),
			system_messages:     vec![
				Message::system("FROZEN_PREFIX"),
				Message::system("STABLE"),
				Message::system("DYNAMIC"),
			],
			messages:            Arc::new(vec![
				Message::system("HISTORY_SYSTEM"),
				Message::user("hi"),
			]),
			first_user_override: None,
			tools:               Arc::default(),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		};
		let body =
			chat_request_body(&request, false, &DecodedAttachmentCache::default()).expect("body");
		let parsed: Value = serde_json::from_str(&body).expect("body parses");
		let messages = parsed["messages"].as_array().expect("messages array");
		assert_eq!(messages.len(), 2, "only one system message plus the user message");
		assert_eq!(messages[0]["role"], "system");
		let content = messages[0]["content"].as_str().expect("system content");
		assert_eq!(content, "FROZEN_PREFIX\n\nSTABLE\n\nDYNAMIC\n\nHISTORY_SYSTEM");
		assert!(content.starts_with("FROZEN_PREFIX"), "prefix bytes stay at the start");
		assert_eq!(messages[1]["role"], "user");

		// A single system message stays byte-identical.
		let single = ModelRequest {
			model:               "m".to_string(),
			system_messages:     vec![Message::system("ONLY_PREFIX")],
			messages:            Arc::new(vec![Message::user("hi")]),
			first_user_override: None,
			tools:               Arc::default(),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		};
		let body =
			chat_request_body(&single, false, &DecodedAttachmentCache::default()).expect("body");
		assert_eq!(
			body,
			r#"{"model":"m","stream":true,"stream_options":{"include_usage":true},"messages":[{"role":"system","content":"ONLY_PREFIX"},{"role":"user","content":"hi"}]}"#
		);
	}

	#[test]
	fn streaming_request_asks_for_usage_trailer() {
		let request = ModelRequest {
			model:               "m".to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![Message::user("hi")]),
			first_user_override: None,
			tools:               Arc::default(),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		};
		let body =
			chat_request_body(&request, false, &DecodedAttachmentCache::default()).expect("body");
		let body: Value = serde_json::from_str(&body).expect("body parses");
		assert_eq!(body["stream"], true);
		assert_eq!(body["stream_options"]["include_usage"], true);
		assert!(body.get("tools").is_none());
	}

	#[test]
	fn static_tools_segment_is_cached_and_byte_identical() {
		let request = ModelRequest {
			model:               "m".to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![Message::user("hi")]),
			first_user_override: None,
			tools:               Arc::from(tool_definitions()),
			roster_fingerprint:  roster_fingerprint(tool_definitions()),
			thinking_level:      None,
			max_output_tokens:   None,
		};
		let first =
			chat_request_body(&request, false, &DecodedAttachmentCache::default()).expect("body");
		let second =
			chat_request_body(&request, false, &DecodedAttachmentCache::default()).expect("body");
		assert_eq!(first, second);
		let segment = |body: &str| {
			let start = body.find("\"tools\":").expect("tools key") + "\"tools\":".len();
			let end = body.find(",\"tool_choice\"").expect("tool_choice key");
			body[start..end].to_string()
		};
		assert_eq!(segment(&first), serialize_tools(tool_definitions()));
		assert!(first.ends_with(",\"tool_choice\":\"auto\"}"), "{first}");
		let keys = [
			"\"model\"",
			"\"stream\"",
			"\"stream_options\"",
			"\"messages\"",
			"\"tools\"",
			"\"tool_choice\"",
		];
		let positions: Vec<usize> = keys
			.iter()
			.map(|key| first.find(key).expect("key present"))
			.collect();
		assert!(
			positions.windows(2).all(|pair| pair[0] < pair[1]),
			"key order changed: {positions:?}"
		);
	}

	#[test]
	fn non_static_tools_serialize_per_request_and_empty_tools_omit_the_key() {
		let custom = vec![ToolDefinition {
			name:        "custom_tool".to_string(),
			description: "custom".to_string(),
			parameters:  json!({"type": "object"}),
		}];
		let request = ModelRequest {
			model:               "m".to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![Message::user("hi")]),
			first_user_override: None,
			tools:               Arc::from(custom),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		};
		let body =
			chat_request_body(&request, false, &DecodedAttachmentCache::default()).expect("body");
		assert!(body.contains("\"name\":\"custom_tool\""), "{body}");
		assert!(body.ends_with(",\"tool_choice\":\"auto\"}"), "{body}");

		let request = ModelRequest {
			model:               "m".to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![Message::user("hi")]),
			first_user_override: None,
			tools:               Arc::default(),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		};
		let body =
			chat_request_body(&request, false, &DecodedAttachmentCache::default()).expect("body");
		assert!(!body.contains("\"tools\""), "{body}");
	}

	#[test]
	fn optional_model_fields_omit_wire_keys_when_none() {
		fn request(
			thinking_level: Option<&str>,
			max_output_tokens: Option<u64>,
			with_tools: bool,
		) -> ModelRequest {
			ModelRequest {
				model: "m".to_string(),
				system_messages: Vec::new(),
				messages: Arc::new(vec![Message::user("hi")]),
				first_user_override: None,
				tools: if with_tools {
					Arc::from(tool_definitions())
				} else {
					Arc::default()
				},
				roster_fingerprint: 0,
				thinking_level: thinking_level.map(str::to_string),
				max_output_tokens,
			}
		}
		// Both `None` (no tools): byte-identical to the pre-field shape.
		let body =
			chat_request_body(&request(None, None, false), false, &DecodedAttachmentCache::default())
				.expect("body");
		assert_eq!(
			body,
			r#"{"model":"m","stream":true,"stream_options":{"include_usage":true},"messages":[{"role":"user","content":"hi"}]}"#
		);
		// Both `None` (static tools): no optional keys, cached tools segment intact.
		let body =
			chat_request_body(&request(None, None, true), false, &DecodedAttachmentCache::default())
				.expect("body");
		assert!(!body.contains("\"reasoning_effort\""), "{body}");
		assert!(!body.contains("\"max_completion_tokens\""), "{body}");
		assert!(body.ends_with(",\"tool_choice\":\"auto\"}"), "{body}");
		let tools_at = body.find("\"tools\":").expect("tools key");
		let segment_end = body.find(",\"tool_choice\"").expect("tool_choice key");
		assert_eq!(
			&body[tools_at + "\"tools\":".len()..segment_end],
			serialize_tools(tool_definitions()).as_str()
		);
	}

	#[test]
	fn optional_model_fields_emit_after_existing_keys_only_when_some() {
		fn request(
			thinking_level: Option<&str>,
			max_output_tokens: Option<u64>,
			with_tools: bool,
		) -> ModelRequest {
			ModelRequest {
				model: "m".to_string(),
				system_messages: Vec::new(),
				messages: Arc::new(vec![Message::user("hi")]),
				first_user_override: None,
				tools: if with_tools {
					Arc::from(tool_definitions())
				} else {
					Arc::default()
				},
				roster_fingerprint: 0,
				thinking_level: thinking_level.map(str::to_string),
				max_output_tokens,
			}
		}
		fn body_of(request: &ModelRequest) -> String {
			chat_request_body(request, false, &DecodedAttachmentCache::default()).expect("body")
		}
		// Both set, with tools: after `tool_choice`, reasoning before max.
		let body = body_of(&request(Some("high"), Some(42), true));
		assert!(
			body.ends_with(
				",\"tool_choice\":\"auto\",\"reasoning_effort\":\"high\",\"max_completion_tokens\":42}",
			),
			"{body}"
		);
		let parsed: Value = serde_json::from_str(&body).expect("body parses");
		assert_eq!(parsed["reasoning_effort"], "high");
		assert_eq!(parsed["max_completion_tokens"], 42);
		let positions: Vec<usize> =
			["\"tools\"", "\"tool_choice\"", "\"reasoning_effort\"", "\"max_completion_tokens\""]
				.iter()
				.map(|key| body.find(key).expect("key present"))
				.collect();
		assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "key order: {positions:?}");
		// Both set, no tools: after `messages`.
		let body = body_of(&request(Some("high"), Some(42), false));
		assert!(
			body.ends_with(
				r#"{"role":"user","content":"hi"}],"reasoning_effort":"high","max_completion_tokens":42}"#
			),
			"{body}"
		);
		let parsed: Value = serde_json::from_str(&body).expect("body parses");
		assert_eq!(parsed["reasoning_effort"], "high");
		assert_eq!(parsed["max_completion_tokens"], 42);
		assert!(parsed.get("tools").is_none(), "{body}");
		// Only thinking, with tools.
		let body = body_of(&request(Some("low"), None, true));
		assert!(body.ends_with(",\"tool_choice\":\"auto\",\"reasoning_effort\":\"low\"}"), "{body}");
		assert!(!body.contains("\"max_completion_tokens\""), "{body}");
		// Only max, no tools.
		let body = body_of(&request(None, Some(7), false));
		assert!(
			body.ends_with(r#"{"role":"user","content":"hi"}],"max_completion_tokens":7}"#),
			"{body}"
		);
		assert!(!body.contains("\"reasoning_effort\""), "{body}");
		let parsed: Value = serde_json::from_str(&body).expect("body parses");
		assert_eq!(parsed["max_completion_tokens"], 7);
		// Only max, with tools.
		let body = body_of(&request(None, Some(7), true));
		assert!(body.ends_with(",\"tool_choice\":\"auto\",\"max_completion_tokens\":7}"), "{body}");
		assert!(!body.contains("\"reasoning_effort\""), "{body}");
		// Only thinking, no tools; quoting is JSON-escaped, not raw-spliced.
		let body = body_of(&request(Some("hi\"x"), None, false));
		let parsed: Value = serde_json::from_str(&body).expect("body parses");
		assert_eq!(parsed["reasoning_effort"], "hi\"x");
		assert!(!body.contains("\"max_completion_tokens\""), "{body}");
	}

	#[test]
	fn attachments_become_parts_or_placeholders() {
		use aragent_engine::Attachment;
		let image = Attachment {
			kind:        "image".to_string(),
			mime:        "image/png".to_string(),
			name:        Some("cat.png".to_string()),
			data_base64: "aGVsbG8=".into(),
			staged_path: None,
		};
		let file = Attachment {
			kind:        "file".to_string(),
			mime:        "text/plain".to_string(),
			name:        Some("notes.txt".to_string()),
			data_base64: "aGVsbG8=".into(),
			staged_path: None,
		};
		let mut message = Message::user_with_attachments("look", vec![image.clone(), file]);
		let decode_cache = DecodedAttachmentCache::default();
		let capable = wire_message(&message, true, &decode_cache);
		let content = capable["content"].as_array().expect("parts");
		assert_eq!(content[0], json!({"type": "text", "text": "look"}));
		assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,aGVsbG8=");
		assert!(
			content[2]["text"]
				.as_str()
				.expect("file text")
				.contains("hello")
		);

		let incapable = wire_message(&message, false, &decode_cache);
		let rendered = incapable["content"].to_string();
		assert!(rendered.contains("[Image #1 attached: cat.png]"), "{rendered}");
		assert!(!rendered.contains("image_url"), "{rendered}");

		message.attachments.clear();
		assert_eq!(wire_message(&message, true, &decode_cache)["content"], "look");
	}

	#[test]
	fn wire_message_echoes_gemini_thought_signature() {
		use aragent_engine::{MessageRole, ToolCall};
		let mut message = Message::user("create");
		message.role = MessageRole::Assistant;
		message.tool_calls = vec![ToolCall {
			id:                "call-1".to_string(),
			name:              "write".to_string(),
			arguments:         json!({"path": "a.txt"}),
			thought_signature: Some("sig-123".to_string()),
		}];
		let decode_cache = DecodedAttachmentCache::default();
		let wire = wire_message(&message, true, &decode_cache);
		assert_eq!(wire["tool_calls"][0]["extra_content"]["google"]["thought_signature"], "sig-123");
		message.tool_calls[0].thought_signature = None;
		let wire = wire_message(&message, true, &decode_cache);
		assert!(wire["tool_calls"][0].get("extra_content").is_none(), "{wire}");
	}

	#[test]
	fn attachment_decodes_are_cached_and_failures_are_not() {
		use aragent_engine::Attachment;
		let cache = DecodedAttachmentCache::default();
		let file = Attachment {
			kind:        "file".to_string(),
			mime:        "text/plain".to_string(),
			name:        Some("notes.txt".to_string()),
			data_base64: "aGVsbG8=".into(),
			staged_path: None,
		};
		let message = Message::user_with_attachments("look", vec![file]);
		let first = wire_message(&message, false, &cache);
		assert!(first["content"].to_string().contains("hello"), "{first}");
		assert_eq!(cache.read().expect("cache").len(), 1, "successful decode cached");
		let second = wire_message(&message, false, &cache);
		assert_eq!(first, second);
		assert_eq!(cache.read().expect("cache").len(), 1, "second build reuses the cache");

		let bad = Attachment {
			kind:        "file".to_string(),
			mime:        "text/plain".to_string(),
			name:        None,
			data_base64: "!!!not-base64!!!".into(),
			staged_path: None,
		};
		let message = Message::user_with_attachments("look", vec![bad]);
		let rendered = wire_message(&message, false, &cache);
		assert!(
			rendered["content"]
				.to_string()
				.contains("could not be decoded"),
			"{rendered}"
		);
		assert_eq!(cache.read().expect("cache").len(), 1, "failed decode is not cached");
	}

	#[test]
	fn expired_decoded_attachment_is_redecoded() {
		let cache = DecodedAttachmentCache::default();
		let payload: Arc<str> = "aGVsbG8=".into();
		let stale = Instant::now() - MODEL_CACHE_TTL - Duration::from_secs(1);
		cache.write().expect("cache").insert(
			attachment_cache_key(&payload),
			(Arc::clone(&payload), Arc::from("stale".as_bytes()), stale),
		);
		let decoded = decode_attachment_cached(&cache, &payload).expect("decode");
		assert_eq!(
			decoded.to_vec(),
			b"hello".to_vec(),
			"expired entry must be re-decoded, not served"
		);
		let guard = cache.read().expect("cache");
		assert_eq!(guard.len(), 1);
		assert_eq!(
			guard
				.get(&attachment_cache_key(&payload))
				.expect("entry")
				.1
				.to_vec(),
			b"hello".to_vec()
		);
	}

	#[test]
	fn decoded_attachment_cache_evicts_oldest_at_bound() {
		let cache = DecodedAttachmentCache::default();
		let now = Instant::now();
		{
			let mut guard = cache.write().expect("cache");
			for i in 0..DECODED_ATTACHMENT_MAX_ENTRIES {
				let payload: Arc<str> = format!("seed-{i}").into();
				let age = Duration::from_secs((DECODED_ATTACHMENT_MAX_ENTRIES - i) as u64);
				guard.insert(
					attachment_cache_key(&payload),
					(payload, Arc::from(vec![i as u8]), now - age),
				);
			}
		}
		let extra: Arc<str> = "aGVsbG8=".into();
		decode_attachment_cached(&cache, &extra).expect("decode");
		let guard = cache.read().expect("cache");
		assert_eq!(guard.len(), DECODED_ATTACHMENT_MAX_ENTRIES, "bound holds");
		assert!(guard.get(&attachment_cache_key("seed-0")).is_none(), "oldest entry evicted");
		assert!(
			guard.get(&attachment_cache_key("seed-1")).is_some(),
			"eviction is single-entry, not a wholesale clear"
		);
		assert!(guard.contains_key(&attachment_cache_key(&extra)), "new decode cached");
	}

	#[test]
	fn attachment_cache_key_collision_never_serves_wrong_bytes() {
		// Distinct payloads with identical length and identical
		// first/last sampled bytes (only the middle differs) share a
		// bounded key; full-equality verification must reject the hit.
		let cache = DecodedAttachmentCache::default();
		let a_bytes = vec![0u8; 96];
		let mut b_bytes = vec![0u8; 96];
		b_bytes[48] = 0xff;
		let a: Arc<str> = aragent_engine::encode_base64(&a_bytes).into();
		let b: Arc<str> = aragent_engine::encode_base64(&b_bytes).into();
		assert_eq!(attachment_cache_key(&a), attachment_cache_key(&b), "keys collide by design");
		assert_ne!(a_bytes, b_bytes);
		assert_eq!(
			decode_attachment_cached(&cache, &a)
				.expect("decode a")
				.to_vec(),
			a_bytes
		);
		assert_eq!(
			decode_attachment_cached(&cache, &b)
				.expect("decode b")
				.to_vec(),
			b_bytes,
			"colliding key must not serve the other payload's bytes"
		);
		assert_eq!(
			decode_attachment_cached(&cache, &b)
				.expect("decode b again")
				.to_vec(),
			b_bytes
		);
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
			code:           ErrorCode::Protocol,
			message:        format!("provider echoed {secret}"),
			details:        Some(json!({"note": format!("again {secret}")})),
			retry_after_ms: None,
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
				retry_after_ms: None,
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
			code:           ErrorCode::Protocol,
			message:        "invalid JSON".to_string(),
			details:        Some(json!({"body": body})),
			retry_after_ms: None,
		};
		let redacted = redact_error(error, secret);
		let details = redacted.details.expect("details");
		let detail = details["body"].as_str().expect("body detail");
		assert!(detail.chars().count() <= MAX_ERROR_DETAIL_CHARS);
		assert!(!detail.contains(secret));
		assert!(detail.contains("[redacted]"));
		assert!(!detail.chars().any(|ch| ch.is_control() || ch == '\n'));

		let empty = ApiError {
			code:           ErrorCode::Protocol,
			message:        "invalid JSON".to_string(),
			details:        Some(json!({"body": "\n\t\x00"})),
			retry_after_ms: None,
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
		let error = status_error_with_detail(
			reqwest::StatusCode::UNAUTHORIZED,
			Some("bad key".to_string()),
			Some(60_000),
		);
		assert_eq!(error.code, ErrorCode::AuthRejected);
		assert_eq!(error.details, Some(Value::String("bad key".to_string())));
		assert_eq!(error.retry_after_ms, Some(60_000));
		let plain = status_error_with_detail(reqwest::StatusCode::BAD_GATEWAY, None, None);
		assert_eq!(plain.code, ErrorCode::Unavailable);
		assert!(plain.details.is_none());
		assert_eq!(plain.retry_after_ms, None);
	}

	#[test]
	fn status_error_classifies_context_overflow_before_truncation() {
		let overflow = "This model's maximum context length is 128000 tokens";
		let error = status_error_with_detail(
			reqwest::StatusCode::BAD_REQUEST,
			Some(overflow.to_string()),
			None,
		);
		assert_eq!(error.code, ErrorCode::ContextOverflow, "HTTP 400 overflow text");
		// Overflow evidence past the detail cap must still classify.
		let long = format!("{} {overflow}", "x".repeat(MAX_ERROR_DETAIL_CHARS + 20));
		let error = status_error_with_detail(reqwest::StatusCode::BAD_REQUEST, Some(long), None);
		assert_eq!(error.code, ErrorCode::ContextOverflow, "classified before truncation");
		let detail = error.details.expect("detail");
		assert_eq!(
			detail.as_str().expect("string detail").chars().count(),
			MAX_ERROR_DETAIL_CHARS,
			"stored detail stays capped"
		);
		// 413 needs explicit token/context words; bare payload rejection
		// stays InvalidRequest.
		let error = status_error_with_detail(
			reqwest::StatusCode::PAYLOAD_TOO_LARGE,
			Some(overflow.to_string()),
			None,
		);
		assert_eq!(error.code, ErrorCode::ContextOverflow, "413 with token/context words");
		let error = status_error_with_detail(
			reqwest::StatusCode::PAYLOAD_TOO_LARGE,
			Some("request entity too large".to_string()),
			None,
		);
		assert_eq!(error.code, ErrorCode::InvalidRequest, "bare 413 is not overflow");
		let error = status_error_with_detail(
			reqwest::StatusCode::PAYLOAD_TOO_LARGE,
			Some("prompt is too long".to_string()),
			None,
		);
		assert_eq!(
			error.code,
			ErrorCode::InvalidRequest,
			"413 without explicit token/context words is not overflow"
		);
	}

	#[test]
	fn sanitize_error_detail_redacts_foreign_token_shapes() {
		let foreign_sk = "sk-live_foreignsecret123456";
		let foreign_ghp = "ghp_abcdefghijklmnopqrst";
		let body = format!("provider echoed {foreign_sk} and {foreign_ghp} in body");
		let detail = sanitize_error_detail(body.as_bytes(), "own-router-secret").expect("detail");
		assert!(!detail.contains(foreign_sk), "sk- shape redacted: {detail}");
		assert!(!detail.contains(foreign_ghp), "ghp_ shape redacted: {detail}");
		assert!(detail.contains("<redacted>"), "{detail}");
	}

	#[test]
	fn redact_error_redacts_foreign_token_shapes_before_truncation() {
		let foreign_sk = "sk-live_foreignsecret123456";
		let foreign_ghp = "ghp_abcdefghijklmnopqrst";
		let message = format!("{} {foreign_sk} {foreign_ghp} {}", "a".repeat(480), "b".repeat(600));
		let error = ApiError {
			code: ErrorCode::Protocol,
			message,
			details: Some(json!({"note": format!("details {foreign_ghp}")})),
			retry_after_ms: None,
		};
		let redacted = redact_error(error, "own-router-secret");
		assert!(redacted.message.chars().count() <= MAX_ERROR_MESSAGE_CHARS);
		assert!(!redacted.message.contains(foreign_sk), "{:?}", redacted.message);
		assert!(!redacted.message.contains(foreign_ghp), "{:?}", redacted.message);
		let details = redacted.details.expect("details").to_string();
		assert!(!details.contains(foreign_ghp), "{details}");
	}

	#[test]
	fn parses_retry_after_seconds_fraction_and_http_date() {
		fn headers(value: &str) -> reqwest::header::HeaderMap {
			let mut headers = reqwest::header::HeaderMap::new();
			headers.insert(
				reqwest::header::RETRY_AFTER,
				reqwest::header::HeaderValue::from_str(value).expect("header value"),
			);
			headers
		}
		assert_eq!(parse_retry_after_ms(&headers("120")), Some(120_000));
		assert_eq!(parse_retry_after_ms(&headers("0")), Some(0));
		assert_eq!(parse_retry_after_ms(&headers("1.5")), Some(1500));
		assert!(
			parse_retry_after_ms(&headers("Wed, 21 Oct 2099 07:28:00 GMT")).is_some_and(|ms| ms > 0)
		);
		assert_eq!(parse_retry_after_ms(&headers("Wed, 21 Oct 2015 07:28:00 GMT")), None);
		// RFC 850 and asctime forms parse via httpdate; impossible
		// calendar dates reject.
		// RFC 850 two-digit year 29 maps to 2029 (future, Sunday).
		assert!(
			parse_retry_after_ms(&headers("Sunday, 21-Oct-29 07:28:00 GMT")).is_some_and(|ms| ms > 0)
		);
		assert!(parse_retry_after_ms(&headers("Wed Oct 21 07:28:00 2099")).is_some_and(|ms| ms > 0));
		assert_eq!(parse_retry_after_ms(&headers("Mon, 30 Feb 2099 00:00:00 GMT")), None);
		assert_eq!(parse_retry_after_ms(&headers("soon")), None);
		assert_eq!(parse_retry_after_ms(&reqwest::header::HeaderMap::new()), None);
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

	#[test]
	fn model_list_skips_bad_entries_and_accepts_numeric_forms() {
		let models = parse_models(
			br#"{"data":["junk",42,null,{"id":"str","context_length":"128000"},{"id":"float","context_length":64000.0},{"id":"capped","context_length":100000,"max_context_length":50000},{"id":"plain","context_length":777000,"max_context_length":999000}]}"#,
		)
		.expect("one bad entry must not fail the list");
		let by_id: std::collections::HashMap<&str, Option<u64>> = models
			.iter()
			.map(|model| (model.id.as_str(), model.context_window))
			.collect();
		assert_eq!(by_id.get("str"), Some(&Some(128000)));
		assert_eq!(by_id.get("float"), Some(&Some(64000)));
		assert_eq!(by_id.get("capped"), Some(&Some(50000)));
		assert_eq!(by_id.get("plain"), Some(&Some(777000)));
		assert_eq!(models.len(), 4);
	}

	#[test]
	fn wire_message_emits_reasoning_content_only_when_present() {
		let mut message = Message::assistant("answer", Vec::new());
		assert!(
			wire_message(&message, false, &DecodedAttachmentCache::default())
				.get("reasoning_content")
				.is_none()
		);
		message.reasoning = "thinking".to_string();
		let wired = wire_message(&message, false, &DecodedAttachmentCache::default());
		assert_eq!(wired["reasoning_content"], "thinking");
		assert_eq!(wired["content"], "answer");
	}

	fn image_request(model: &str) -> ModelRequest {
		use aragent_engine::Attachment;
		ModelRequest {
			model:               model.to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![Message::user_with_attachments("look", vec![
				Attachment {
					kind:        "image".to_string(),
					mime:        "image/png".to_string(),
					name:        None,
					data_base64: "aGVsbG8=".into(),
					staged_path: None,
				},
			])]),
			first_user_override: None,
			tools:               Arc::default(),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		}
	}

	#[tokio::test]
	async fn image_gate_uses_cached_resolution_without_fetch() {
		let gateway =
			RouterModelGateway::new(RouterConfig::new("http://127.0.0.1:9", "key").expect("config"))
				.expect("gateway");
		gateway
			.image_cache
			.write()
			.expect("cache")
			.insert("vision".to_string(), (Some(true), Instant::now()));
		gateway
			.image_cache
			.write()
			.expect("cache")
			.insert("text".to_string(), (Some(false), Instant::now()));
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		assert!(
			gateway
				.resolve_supports_images(&image_request("vision"), &cancel)
				.await
		);
		assert!(
			!gateway
				.resolve_supports_images(&image_request("text"), &cancel)
				.await
		);
	}

	#[tokio::test]
	async fn expired_negative_image_resolution_refetches() {
		let stub = ModelsStub::start(
			"200 OK",
			r#"{"data":[{"id":"vision","context_window":128000,"input":["text","image"]}]}"#,
		);
		let gateway = RouterModelGateway::new(
			RouterConfig::new(format!("http://{}", stub.addr), "key").expect("config"),
		)
		.expect("gateway");
		let stale = Instant::now() - MODEL_CACHE_TTL - Duration::from_secs(1);
		gateway
			.image_cache
			.write()
			.expect("cache")
			.insert("vision".to_string(), (Some(false), stale));
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		assert!(
			gateway
				.resolve_supports_images(&image_request("vision"), &cancel)
				.await,
			"expired negative resolution must re-fetch and observe image support"
		);
		assert_eq!(stub.hits(), 1, "expired negative entry triggered exactly one fetch");
		stub.stop();
	}

	#[tokio::test]
	async fn expired_positive_image_resolution_refetches() {
		let stub = ModelsStub::start(
			"200 OK",
			r#"{"data":[{"id":"vision","context_window":128000,"input":["text"]}]}"#,
		);
		let gateway = RouterModelGateway::new(
			RouterConfig::new(format!("http://{}", stub.addr), "key").expect("config"),
		)
		.expect("gateway");
		let stale = Instant::now() - MODEL_CACHE_TTL - Duration::from_secs(1);
		gateway
			.image_cache
			.write()
			.expect("cache")
			.insert("vision".to_string(), (Some(true), stale));
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		assert!(
			!gateway
				.resolve_supports_images(&image_request("vision"), &cancel)
				.await,
			"expired positive resolution must re-fetch and observe text-only input"
		);
		assert_eq!(stub.hits(), 1, "expired positive entry triggered exactly one fetch");
		stub.stop();
	}

	#[tokio::test]
	async fn image_gate_unknown_fetch_permits_images_and_caches_nothing() {
		let gateway =
			RouterModelGateway::new(RouterConfig::new("http://127.0.0.1:9", "key").expect("config"))
				.expect("gateway");
		// Failed fetch (nothing listens on the discard port) leaves the
		// capability unknown, which permits images like the UI gate,
		// but must NOT cache anything: a transient outage would
		// otherwise poison the model as text-only and never retry.
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		assert!(
			gateway
				.resolve_supports_images(&image_request("ghost"), &cancel)
				.await
		);
		assert!(
			gateway
				.image_cache
				.read()
				.expect("cache")
				.get("ghost")
				.is_none(),
			"failed fetch must not be cached"
		);
		assert!(gateway.known_model_windows().is_empty(), "failed fetch records no windows");
		// A cancelled fetch returns promptly and caches nothing.
		let (tx, cancelled) = tokio::sync::watch::channel(true);
		drop(tx);
		assert!(
			gateway
				.resolve_supports_images(&image_request("other"), &cancelled)
				.await
		);
		assert!(
			gateway
				.image_cache
				.read()
				.expect("cache")
				.get("other")
				.is_none(),
			"cancelled resolution must not be cached"
		);
	}

	#[test]
	fn successful_models_fetch_records_windows_for_engine_warmup() {
		let gateway =
			RouterModelGateway::new(RouterConfig::new("http://127.0.0.1:9", "key").expect("config"))
				.expect("gateway");
		let models = parse_models(
			br#"{"data":[{"id":"vision","context_window":128000,"input":["text","image"]},{"id":"plain"},{"id":"text_only","input":["text"]}]}"#,
		)
		.expect("models parse");
		// The exact hook every successful fetch path (list_models,
		// image resolution, stream warmup) funnels through.
		gateway.record_models(&models);
		assert_eq!(gateway.known_model_windows().get("vision"), Some(&128_000));
		assert!(!gateway.known_model_windows().contains_key("plain"));
		assert_eq!(
			gateway
				.image_cache
				.read()
				.expect("cache")
				.get("vision")
				.map(|entry| entry.0),
			Some(Some(true))
		);
		assert_eq!(
			gateway
				.image_cache
				.read()
				.expect("cache")
				.get("plain")
				.map(|entry| entry.0),
			Some(None),
			"undeclared modalities cache unknown, not text-only"
		);
		assert_eq!(
			gateway
				.image_cache
				.read()
				.expect("cache")
				.get("text_only")
				.map(|entry| entry.0),
			Some(Some(false))
		);
	}

	/// Loopback HTTP stub serving one canned `/v1/models` response
	/// and counting requests, so stream tests can prove warm-up and
	/// the image gate share a single fetch.
	struct ModelsStub {
		addr:   String,
		hits:   std::sync::Arc<std::sync::atomic::AtomicUsize>,
		stop:   std::sync::Arc<std::sync::atomic::AtomicBool>,
		handle: Option<std::thread::JoinHandle<()>>,
	}

	impl ModelsStub {
		fn start(status: &'static str, body: &'static str) -> Self {
			use std::{
				io::{Read, Write},
				sync::atomic::{AtomicBool, AtomicUsize, Ordering},
			};

			let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("stub bind");
			listener.set_nonblocking(true).expect("stub nonblocking");
			let addr = listener.local_addr().expect("stub addr").to_string();
			let hits = std::sync::Arc::new(AtomicUsize::new(0));
			let stop = std::sync::Arc::new(AtomicBool::new(false));
			let thread_hits = std::sync::Arc::clone(&hits);
			let thread_stop = std::sync::Arc::clone(&stop);
			let handle = std::thread::spawn(move || {
				while !thread_stop.load(Ordering::SeqCst) {
					match listener.accept() {
						Ok((mut stream, _)) => {
							let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
							let mut request = [0u8; 8192];
							let _ = stream.read(&mut request);
							thread_hits.fetch_add(1, Ordering::SeqCst);
							let response = format!(
								"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: \
								 {}\r\nConnection: close\r\n\r\n{body}",
								body.len()
							);
							let _ = stream.write_all(response.as_bytes());
							let _ = stream.flush();
						},
						Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
							std::thread::sleep(Duration::from_millis(2));
						},
						Err(_) => break,
					}
				}
			});
			Self { addr, hits, stop, handle: Some(handle) }
		}

		fn hits(&self) -> usize {
			self.hits.load(std::sync::atomic::Ordering::SeqCst)
		}

		fn stop(mut self) {
			self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
			if let Some(handle) = self.handle.take() {
				let _ = handle.join();
			}
		}
	}

	#[tokio::test]
	async fn stream_warmup_and_image_gate_share_fetch_present_image_model() {
		let stub = ModelsStub::start(
			"200 OK",
			r#"{"data":[{"id":"vision","context_window":128000,"input":["text","image"]}]}"#,
		);
		let gateway = RouterModelGateway::new(
			RouterConfig::new(format!("http://{}", stub.addr), "key").expect("config"),
		)
		.expect("gateway");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let warm = gateway.warm_model_windows("vision", &cancel).await;
		assert!(matches!(warm, ModelsFetch::Fetched(_)), "warm fetch succeeded");
		assert!(
			gateway
				.resolve_supports_images_after_warm(&image_request("vision"), &cancel, &warm)
				.await,
			"listed image model resolves supported"
		);
		assert_eq!(stub.hits(), 1, "warm-up and image gate share one fetch");
		assert_eq!(
			gateway
				.image_cache
				.read()
				.expect("cache")
				.get("vision")
				.map(|entry| entry.0),
			Some(Some(true))
		);
		assert_eq!(gateway.known_model_windows().get("vision"), Some(&128_000));
		stub.stop();
	}

	#[tokio::test]
	async fn stream_warmup_and_image_gate_share_fetch_absent_model() {
		let stub = ModelsStub::start(
			"200 OK",
			r#"{"data":[{"id":"other","context_window":1000,"input":["text","image"]}]}"#,
		);
		let gateway = RouterModelGateway::new(
			RouterConfig::new(format!("http://{}", stub.addr), "key").expect("config"),
		)
		.expect("gateway");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let warm = gateway.warm_model_windows("ghost", &cancel).await;
		assert!(matches!(warm, ModelsFetch::Fetched(_)), "warm fetch succeeded");
		assert!(
			gateway
				.resolve_supports_images_after_warm(&image_request("ghost"), &cancel, &warm)
				.await,
			"model absent from a successful list stays unknown and permits images"
		);
		assert_eq!(stub.hits(), 1, "warm-up and image gate share one fetch");
		assert_eq!(
			gateway
				.image_cache
				.read()
				.expect("cache")
				.get("ghost")
				.map(|entry| entry.0),
			Some(None),
			"successful list without the model caches unknown"
		);
		stub.stop();
	}

	#[tokio::test]
	async fn undeclared_modalities_permit_images_and_cache_unknown() {
		let stub =
			ModelsStub::start("200 OK", r#"{"data":[{"id":"undeclared","context_window":1000}]}"#);
		let gateway = RouterModelGateway::new(
			RouterConfig::new(format!("http://{}", stub.addr), "key").expect("config"),
		)
		.expect("gateway");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let warm = gateway.warm_model_windows("undeclared", &cancel).await;
		assert!(matches!(warm, ModelsFetch::Fetched(_)), "warm fetch succeeded");
		assert!(
			gateway
				.resolve_supports_images_after_warm(&image_request("undeclared"), &cancel, &warm,)
				.await,
			"undeclared input modalities permit images"
		);
		assert_eq!(
			gateway
				.image_cache
				.read()
				.expect("cache")
				.get("undeclared")
				.map(|entry| entry.0),
			Some(None),
			"undeclared modalities cache unknown, never false"
		);
		stub.stop();
	}

	#[tokio::test]
	async fn stream_warmup_failure_skips_second_fetch_and_caches_nothing() {
		let stub = ModelsStub::start("500 Internal Server Error", "{}");
		let gateway = RouterModelGateway::new(
			RouterConfig::new(format!("http://{}", stub.addr), "key").expect("config"),
		)
		.expect("gateway");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let warm = gateway.warm_model_windows("vision", &cancel).await;
		assert!(matches!(warm, ModelsFetch::Failed), "warm fetch failed: {warm:?}");
		assert!(
			gateway
				.resolve_supports_images_after_warm(&image_request("vision"), &cancel, &warm)
				.await,
			"failed fetch leaves capability unknown and permits images for this stream"
		);
		assert_eq!(stub.hits(), 1, "no second fetch within the same stream");
		assert!(
			gateway
				.image_cache
				.read()
				.expect("cache")
				.get("vision")
				.is_none(),
			"failed fetch caches no image resolution"
		);
		assert!(gateway.known_model_windows().is_empty(), "failed fetch records no windows");
		// Nothing was cached, so a later stream may retry the fetch.
		let warm = gateway.warm_model_windows("vision", &cancel).await;
		assert!(matches!(warm, ModelsFetch::Failed), "retry fetch also fails");
		assert_eq!(stub.hits(), 2, "later stream retries after a failed fetch");
		stub.stop();
	}

	#[tokio::test]
	async fn post_finish_grace_finalizes_without_done() {
		use sse::parse_sse_line;
		let finish =
			parse_sse_line(r#"data: {"choices":[{"delta":{"content":"hi"},"finish_reason":"stop"}]}"#)
				.expect("data line")
				.expect("finish chunk");
		let chunks = futures::stream::iter(vec![Ok::<_, ApiError>(finish)])
			.chain(futures::stream::pending())
			.boxed();
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let delta: DeltaCallback = std::sync::Arc::new(|_: aragent_engine::ModelDelta| {});
		let response =
			consume_stream_chunks_with_grace(chunks, &cancel, &delta, Duration::from_millis(50))
				.await
				.expect("grace expiry finalizes the accumulated response");
		assert_eq!(response.text, "hi");
	}

	#[tokio::test]
	async fn done_only_stream_finalizes_as_benign_empty() {
		use sse::parse_sse_line;
		let chunks: Vec<Result<sse::StreamChunk>> = vec![Ok(parse_sse_line("data: [DONE]")
			.expect("data line")
			.expect("done chunk"))];
		let chunks = futures::stream::iter(chunks).boxed();
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let delta: DeltaCallback = std::sync::Arc::new(|_: aragent_engine::ModelDelta| {});
		let response =
			consume_stream_chunks_with_grace(chunks, &cancel, &delta, Duration::from_millis(50))
				.await
				.expect("DONE-only empty stream is a benign stop, not Protocol");
		assert!(response.text.is_empty());
		assert!(response.tool_calls.is_empty());
	}
}
