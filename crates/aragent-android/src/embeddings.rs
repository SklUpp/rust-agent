//! `EmbeddingPort` adapter over an OpenAI-compatible
//! `POST {base}/v1/embeddings` endpoint.
//!
//! One request shape covers every configured backend: OpenAI-compatible
//! servers (OpenAI, llama-server, Ollama ≥0.1.32) all accept
//! `{model, input:[...]}` and answer `{data:[{index, embedding:[...]}]}`.
//! The legacy Ollama `/api/embeddings` shape is intentionally not
//! implemented; point a loopback backend at Ollama's OpenAI-compatible
//! `/v1` surface. `EmbedKind::Document` and `EmbedKind::Query` map to
//! the same request (the OpenAI API has no input-kind field); symmetric
//! models ignore the distinction, and callers keep the kind for
//! backends that can use task prefixes.
//!
//! Backends:
//! - `Disabled` (config default): [`embedding_port_from_config`] returns
//!   [`UnavailableEmbeddingPort`], so `info() == None` and recall stays
//!   byte-identical lexical FTS5.
//! - `Loopback`: loopback hosts only, no credential required.
//! - `OpenAiCompat`: loopback hosts work out of the box; a non-loopback host
//!   requires `embeddings.allow_remote = true`. A refused or invalid
//!   configuration logs a warning and falls back to `Disabled`.
//!
//! The `[embeddings]` section deliberately has no plaintext API-key key;
//! an optional bearer token is taken from `ARAGENT_EMBEDDINGS_API_KEY` (or
//! [`HttpEmbeddingClient::with_api_key`]) and sent only as an
//! `Authorization: Bearer` header. Task prefixes default to
//! `search_query: ` / `search_document: ` for `nomic-embed-*` models and
//! are overridable via `ARAGENT_EMBEDDINGS_QUERY_PREFIX` /
//! `ARAGENT_EMBEDDINGS_DOCUMENT_PREFIX` or
//! [`HttpEmbeddingClient::with_task_prefixes`].
//!
//! The endpoint and model come from host configuration only, never from
//! tool arguments. Every call is bounded by [`DEFAULT_EMBED_TIMEOUT_MS`]
//! and races the caller's cancel signal. Responses are size-bounded via
//! the shared [`read_bounded_body`] helper, parsed defensively (index
//! order, exact vector count, all finite numbers), and validated against
//! the vector dimension established by the first successful response
//! (`EmbeddingInfo.dim` is `0` until then).
//!
//! Construction happens once at host startup from the effective
//! [`AppConfig`]; `embeddings.*` are `Forbid` in project config and
//! `Restart`-scoped globally, so a live config reload does not swap the
//! port mid-process (the next process start picks up the new values).

use std::{
	sync::{
		Arc,
		atomic::{AtomicUsize, Ordering},
	},
	time::Duration,
};

use aragent_engine::{
	ApiError, AppConfig, CancelSignal, DEFAULT_EMBED_TIMEOUT_MS, EmbedKind, EmbeddingInfo,
	EmbeddingPort, ErrorCode, Result, UnavailableEmbeddingPort, is_cancelled, wait_cancelled,
};
use async_trait::async_trait;
use reqwest::header;
use serde_json::{Value, json};

use crate::{
	router::{join_endpoint, tls, validate_base_url},
	web_search::{read_bounded_body, sanitize_error_detail},
};

/// Upper bound for one HTTP exchange; matches the trait's default
/// [`EmbeddingPort::timeout_ms`] so the caller's own timeout and the
/// transport cap agree.
const REQUEST_TIMEOUT: Duration = Duration::from_millis(DEFAULT_EMBED_TIMEOUT_MS);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const API_KEY_ENV: &str = "ARAGENT_EMBEDDINGS_API_KEY";
const QUERY_PREFIX_ENV: &str = "ARAGENT_EMBEDDINGS_QUERY_PREFIX";
const DOCUMENT_PREFIX_ENV: &str = "ARAGENT_EMBEDDINGS_DOCUMENT_PREFIX";
const NOMIC_QUERY_PREFIX: &str = "search_query: ";
const NOMIC_DOCUMENT_PREFIX: &str = "search_document: ";

/// Configured embedding transport backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddingBackend {
	Disabled,
	Loopback,
	OpenAiCompat,
}

impl EmbeddingBackend {
	/// Parse the normalized `embeddings.backend` value.
	#[must_use]
	pub fn parse(raw: &str) -> Option<Self> {
		match raw.trim().to_ascii_lowercase().as_str() {
			"disabled" => Some(Self::Disabled),
			"loopback" => Some(Self::Loopback),
			"openai_compat" => Some(Self::OpenAiCompat),
			_ => None,
		}
	}
}

/// HTTP client implementing [`EmbeddingPort`] for a configured remote or
/// loopback OpenAI-compatible embeddings server.
pub struct HttpEmbeddingClient {
	backend:         EmbeddingBackend,
	model:           String,
	endpoint:        String,
	client:          reqwest::Client,
	/// Optional bearer token for `openai_compat` endpoints; never logged.
	api_key:         Option<String>,
	query_prefix:    String,
	document_prefix: String,
	/// Vector dimension established by the first successful response;
	/// `0` means not seen yet.
	dim:             AtomicUsize,
}

impl HttpEmbeddingClient {
	/// Build a client from the effective [`AppConfig`]. `Disabled` or
	/// unknown backends, and configurations rejected by the host URL
	/// rail, are errors here; use [`embedding_port_from_config`] for the
	/// fail-closed production composition that degrades to `Disabled`.
	pub fn new(config: &AppConfig) -> Result<Self> {
		let backend = EmbeddingBackend::parse(&config.embeddings_backend).ok_or_else(|| {
			ApiError::invalid_request(format!(
				"unknown embeddings backend '{}'",
				config.embeddings_backend
			))
		})?;
		Self::from_parts(
			backend,
			&config.embeddings_base_url,
			&config.embeddings_model,
			config.embeddings_allow_remote,
		)
	}

	fn from_parts(
		backend: EmbeddingBackend,
		base_url: &str,
		model: &str,
		allow_remote: bool,
	) -> Result<Self> {
		if backend == EmbeddingBackend::Disabled {
			return Err(ApiError::invalid_request("embeddings backend is disabled"));
		}
		// Loopback is always local regardless of `allow_remote`; only the
		// openai_compat backend can opt into a remote host.
		let allow_remote = backend == EmbeddingBackend::OpenAiCompat && allow_remote;
		let mut base_url = base_url.trim().trim_end_matches('/').to_string();
		if base_url.is_empty() {
			return Err(ApiError::invalid_request("embeddings base URL is required"));
		}
		// Accept a loopback base URL that already names the OpenAI `/v1`
		// surface (`http://127.0.0.1:11434/v1`) instead of rejecting it as
		// a non-root path; join_endpoint appends the endpoint path once.
		if reqwest::Url::parse(&base_url).is_ok_and(|url| url.path() == "/v1") {
			base_url = base_url
				.trim_end_matches("/v1")
				.trim_end_matches('/')
				.to_string();
		}
		validate_base_url(&base_url, allow_remote).map_err(|error| {
			if backend == EmbeddingBackend::OpenAiCompat && !allow_remote {
				ApiError::invalid_request(format!(
					"{} (set embeddings.allow_remote = true to reach a remote host)",
					error.message
				))
			} else {
				error
			}
		})?;
		// Plaintext HTTP to a non-loopback host would expose memory
		// text (and accept injected vectors): remote endpoints must
		// use HTTPS. Loopback http stays allowed for local servers.
		if allow_remote
			&& let Ok(url) = reqwest::Url::parse(&base_url)
			&& url.scheme() == "http"
		{
			let host = url
				.host_str()
				.unwrap_or_default()
				.trim_start_matches('[')
				.trim_end_matches(']');
			let loopback = host.eq_ignore_ascii_case("localhost")
				|| host
					.parse::<std::net::IpAddr>()
					.is_ok_and(|ip| ip.is_loopback());
			if !loopback {
				return Err(ApiError::invalid_request(
					"remote embeddings base URL must use https (http is loopback-only)",
				));
			}
		}
		let model = model.trim().to_string();
		if model.is_empty() {
			return Err(ApiError::invalid_request("embeddings model is required"));
		}
		let endpoint = join_endpoint(&base_url, "/v1/embeddings");
		let api_key = if backend == EmbeddingBackend::OpenAiCompat {
			std::env::var(API_KEY_ENV)
				.ok()
				.map(|value| value.trim().to_string())
				.filter(|value| !value.is_empty())
		} else {
			None
		};
		if let Some(key) = api_key.as_deref() {
			header::HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| {
				ApiError::invalid_request("embeddings API key contains invalid header characters")
			})?;
		}
		let nomic = model.to_ascii_lowercase().starts_with("nomic-embed");
		let query_prefix = std::env::var(QUERY_PREFIX_ENV).ok().unwrap_or_else(|| {
			if nomic {
				NOMIC_QUERY_PREFIX.to_string()
			} else {
				String::new()
			}
		});
		let document_prefix = std::env::var(DOCUMENT_PREFIX_ENV).ok().unwrap_or_else(|| {
			if nomic {
				NOMIC_DOCUMENT_PREFIX.to_string()
			} else {
				String::new()
			}
		});
		let builder = if allow_remote {
			tls::remote_client_builder()
		} else {
			tls::loopback_client_builder()
		};
		let client = builder
			.connect_timeout(CONNECT_TIMEOUT)
			.build()
			.map_err(|error| ApiError::internal(format!("HTTP client build failed: {error}")))?;
		Ok(Self {
			backend,
			model,
			endpoint,
			client,
			api_key,
			query_prefix,
			document_prefix,
			dim: AtomicUsize::new(0),
		})
	}

	/// Override the optional `Authorization: Bearer` token (empty clears).
	#[must_use]
	pub fn with_api_key(mut self, api_key: &str) -> Self {
		let key = api_key.trim();
		self.api_key = (!key.is_empty()).then(|| key.to_string());
		self
	}

	/// Override task instruction prefixes (`search_query:` /
	/// `search_document:` by default for `nomic-embed-*` models).
	#[must_use]
	pub fn with_task_prefixes(mut self, query_prefix: &str, document_prefix: &str) -> Self {
		self.query_prefix = query_prefix.to_string();
		self.document_prefix = document_prefix.to_string();
		self
	}

	#[must_use]
	pub fn endpoint(&self) -> &str {
		&self.endpoint
	}

	#[must_use]
	pub const fn backend(&self) -> EmbeddingBackend {
		self.backend
	}
}

fn transport_error(error: reqwest::Error) -> ApiError {
	if error.is_timeout() {
		return ApiError::new(
			ErrorCode::Timeout,
			format!("embeddings request timed out after {}ms", REQUEST_TIMEOUT.as_millis()),
		);
	}
	ApiError::new(ErrorCode::Network, format!("embeddings request failed: {error}"))
}

#[async_trait]
impl EmbeddingPort for HttpEmbeddingClient {
	fn info(&self) -> Option<EmbeddingInfo> {
		Some(EmbeddingInfo { model: self.model.clone(), dim: self.dim.load(Ordering::Acquire) })
	}

	fn timeout_ms(&self) -> u64 {
		DEFAULT_EMBED_TIMEOUT_MS
	}

	async fn embed(
		&self,
		kind: EmbedKind,
		inputs: &[String],
		cancel: CancelSignal,
	) -> Result<Vec<Vec<f32>>> {
		if inputs.is_empty() {
			return Ok(Vec::new());
		}
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let payload = build_embeddings_request(
			&self.model,
			inputs,
			kind,
			&self.query_prefix,
			&self.document_prefix,
		);
		let mut builder = self
			.client
			.post(&self.endpoint)
			.header(header::ACCEPT, "application/json")
			.timeout(REQUEST_TIMEOUT)
			.json(&payload);
		if self.backend == EmbeddingBackend::OpenAiCompat
			&& let Some(key) = self.api_key.as_deref()
		{
			let value = header::HeaderValue::from_str(&format!("Bearer {key}"))
				.map_err(|_| ApiError::invalid_request("embeddings API key is invalid"))?;
			builder = builder.header(header::AUTHORIZATION, value);
		}
		let send = async {
			let response = builder.send().await.map_err(transport_error)?;
			let status = response.status();
			let body = read_bounded_body(response, "", "embeddings").await?;
			Ok::<_, ApiError>((status, body))
		};
		let mut cancel = cancel;
		let (status, body) = tokio::select! {
			_ = wait_cancelled(&mut cancel) => return Err(ApiError::cancelled()),
			result = tokio::time::timeout(REQUEST_TIMEOUT, send) => match result {
				Ok(result) => result?,
				Err(_) => {
					return Err(ApiError::new(
						ErrorCode::Timeout,
						format!(
							"embeddings request timed out after {}ms",
							REQUEST_TIMEOUT.as_millis()
						),
					));
				},
			},
		};
		if !status.is_success() {
			return Err(status_error(status, &body));
		}
		let expected_dim = match self.dim.load(Ordering::Acquire) {
			0 => None,
			dim => Some(dim),
		};
		let vectors = parse_embeddings_response(&body, inputs.len(), expected_dim)?;
		let observed = vectors.first().map_or(0, Vec::len);
		if observed > 0 {
			match self
				.dim
				.compare_exchange(0, observed, Ordering::AcqRel, Ordering::Acquire)
			{
				Ok(_) => {},
				Err(existing) if existing == observed => {},
				Err(existing) => {
					return Err(ApiError::new(
						ErrorCode::Protocol,
						format!("embedding dimension mismatch: expected {existing}, got {observed}"),
					));
				},
			}
		}
		Ok(vectors)
	}
}

/// Build the OpenAI-compatible request payload. Both [`EmbedKind`] values
/// use the same shape: the API has no input-kind field; task prefixes are
/// prepended to each input text (`search_query: ` for queries,
/// `search_document: ` for documents) when configured for the model.
fn build_embeddings_request(
	model: &str,
	inputs: &[String],
	kind: EmbedKind,
	query_prefix: &str,
	document_prefix: &str,
) -> Value {
	let prefix = match kind {
		EmbedKind::Query => query_prefix,
		EmbedKind::Document => document_prefix,
	};
	if prefix.is_empty() {
		json!({ "model": model, "input": inputs })
	} else {
		let prefixed: Vec<String> = inputs
			.iter()
			.map(|input| format!("{prefix}{input}"))
			.collect();
		json!({ "model": model, "input": prefixed })
	}
}

/// Parse and validate `{data:[{index?, embedding:[...]}]}`.
///
/// Entries are ordered by `index` (positional when absent), the count
/// must equal the requested input count, every value must be a finite
/// `f32`, vectors must be non-empty, and every vector must match
/// `expected_dim` when known and each other regardless.
fn parse_embeddings_response(
	body: &str,
	expected_count: usize,
	expected_dim: Option<usize>,
) -> Result<Vec<Vec<f32>>> {
	let payload: Value = serde_json::from_str(body).map_err(|error| {
		ApiError::new(ErrorCode::Protocol, format!("embedding response was not valid JSON: {error}"))
	})?;
	let data = payload
		.get("data")
		.and_then(Value::as_array)
		.ok_or_else(|| ApiError::new(ErrorCode::Protocol, "embedding response is missing data[]"))?;
	if data.len() != expected_count {
		return Err(ApiError::new(
			ErrorCode::Protocol,
			format!("embedding response returned {} vectors for {expected_count} inputs", data.len()),
		));
	}
	let expected_dim = expected_dim.filter(|dim| *dim > 0);
	let mut ordered: Vec<Option<Vec<f32>>> = vec![None; expected_count];
	for (position, item) in data.iter().enumerate() {
		let index = match item.get("index") {
			Some(value) => value
				.as_u64()
				.and_then(|index| usize::try_from(index).ok())
				.ok_or_else(|| {
					ApiError::new(ErrorCode::Protocol, "embedding response has an invalid index")
				})?,
			None => position,
		};
		if index >= expected_count {
			return Err(ApiError::new(
				ErrorCode::Protocol,
				format!("embedding response index {index} is out of range"),
			));
		}
		if ordered[index].is_some() {
			return Err(ApiError::new(
				ErrorCode::Protocol,
				format!("embedding response repeats index {index}"),
			));
		}
		let embedding = item
			.get("embedding")
			.and_then(Value::as_array)
			.ok_or_else(|| {
				ApiError::new(ErrorCode::Protocol, "embedding response item is missing embedding[]")
			})?;
		if embedding.is_empty() {
			return Err(ApiError::new(
				ErrorCode::Protocol,
				"embedding response returned an empty vector",
			));
		}
		let dim = embedding.len();
		if let Some(expected_dim) = expected_dim
			&& dim != expected_dim
		{
			return Err(ApiError::new(
				ErrorCode::Protocol,
				format!("embedding dimension mismatch: expected {expected_dim}, got {dim}"),
			));
		}
		let mut vector = Vec::with_capacity(dim);
		for value in embedding {
			let number = value.as_f64().ok_or_else(|| {
				ApiError::new(
					ErrorCode::Protocol,
					"embedding response vector contains a non-numeric value",
				)
			})?;
			let value = number as f32;
			if !value.is_finite() {
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"embedding response vector contains a non-finite value",
				));
			}
			vector.push(value);
		}
		ordered[index] = Some(vector);
	}
	let mut vectors = Vec::with_capacity(expected_count);
	for vector in ordered {
		vectors.push(vector.ok_or_else(|| {
			ApiError::new(ErrorCode::Protocol, "embedding response is missing an index")
		})?);
	}
	if expected_dim.is_none()
		&& let Some(first) = vectors.first()
		&& vectors.iter().any(|vector| vector.len() != first.len())
	{
		return Err(ApiError::new(
			ErrorCode::Protocol,
			"embedding response vectors have inconsistent dimensions",
		));
	}
	Ok(vectors)
}

fn status_error(status: reqwest::StatusCode, body: &str) -> ApiError {
	let code = match status.as_u16() {
		401 | 403 => ErrorCode::AuthRejected,
		404 => ErrorCode::Unavailable,
		408 | 504 => ErrorCode::Timeout,
		429 => ErrorCode::RateLimited,
		400..=499 => ErrorCode::InvalidRequest,
		500..=599 => ErrorCode::Unavailable,
		_ => ErrorCode::Protocol,
	};
	let snippet = sanitize_error_detail(body, "").unwrap_or_default();
	let message = if snippet.is_empty() {
		format!("embeddings endpoint returned HTTP {}", status.as_u16())
	} else {
		format!("embeddings endpoint returned HTTP {}: {snippet}", status.as_u16())
	};
	ApiError::new(code, message)
}

/// Compose the production [`EmbeddingPort`] from the effective config.
///
/// `Disabled`, unknown backends, invalid URLs/models, and a remote
/// `openai_compat` endpoint without `embeddings.allow_remote = true`
/// all yield [`UnavailableEmbeddingPort`] (after a warning for the
/// non-default refusals), keeping the disabled FTS5 path byte-identical.
#[must_use]
pub fn embedding_port_from_config(config: &AppConfig) -> Arc<dyn EmbeddingPort> {
	let Some(backend) = EmbeddingBackend::parse(&config.embeddings_backend) else {
		tracing::warn!(
			backend = %config.embeddings_backend,
			"unknown embeddings backend; embeddings disabled"
		);
		return Arc::new(UnavailableEmbeddingPort);
	};
	if backend == EmbeddingBackend::Disabled {
		return Arc::new(UnavailableEmbeddingPort);
	}
	match HttpEmbeddingClient::from_parts(
		backend,
		&config.embeddings_base_url,
		&config.embeddings_model,
		config.embeddings_allow_remote,
	) {
		Ok(client) => Arc::new(client),
		Err(error) => {
			let message = error.message.as_str();
			tracing::warn!(
				backend = ?backend,
				error = %message,
				"embeddings backend refused; embeddings disabled"
			);
			Arc::new(UnavailableEmbeddingPort)
		},
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn app_config(backend: &str, base_url: &str, model: &str, allow_remote: bool) -> AppConfig {
		let mut config = AppConfig::default();
		config.embeddings_backend = backend.to_string();
		config.embeddings_base_url = base_url.to_string();
		config.embeddings_model = model.to_string();
		config.embeddings_allow_remote = allow_remote;
		config
	}

	#[tokio::test]
	async fn disabled_config_keeps_unavailable_port_without_info() {
		let config = app_config("disabled", "http://127.0.0.1:11434", "nomic-embed-text", true);
		let port = embedding_port_from_config(&config);
		assert!(port.info().is_none(), "disabled port reports no model");
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		let error = port
			.embed(EmbedKind::Query, &["q".to_string()], cancel)
			.await
			.expect_err("disabled port must report Unavailable");
		assert_eq!(error.code, ErrorCode::Unavailable);
	}

	#[tokio::test]
	async fn invalid_or_refused_config_falls_back_to_disabled() {
		for config in [
			app_config("loopback", "", "m", false),
			app_config("loopback", "http://127.0.0.1:11434", "", false),
			app_config("loopback", "http://10.0.0.5:11434", "m", true),
			app_config("openai_compat", "https://api.example.com/v1", "m", false),
			app_config("bogus", "http://127.0.0.1:11434", "m", false),
		] {
			let port = embedding_port_from_config(&config);
			assert!(
				port.info().is_none(),
				"must degrade to disabled: {:?}",
				config.embeddings_backend
			);
		}
	}

	#[test]
	fn loopback_accepts_root_local_hosts_and_ignores_allow_remote() {
		let local = app_config("loopback", "http://127.0.0.1:11434", "nomic-embed-text", false);
		let client = HttpEmbeddingClient::new(&local).expect("loopback client");
		assert_eq!(client.backend(), EmbeddingBackend::Loopback);
		assert_eq!(client.endpoint(), "http://127.0.0.1:11434/v1/embeddings");
		assert_eq!(client.info().expect("info").model, "nomic-embed-text");
		assert_eq!(client.info().expect("info").dim, 0, "dim established by first response");
		assert_eq!(client.timeout_ms(), DEFAULT_EMBED_TIMEOUT_MS);

		let localhost = app_config("loopback", "http://localhost:8080/", "m", false);
		assert_eq!(
			HttpEmbeddingClient::new(&localhost)
				.expect("localhost")
				.endpoint(),
			"http://localhost:8080/v1/embeddings"
		);
		let ipv6 = app_config("loopback", "http://[::1]:11434/", "m", false);
		assert_eq!(
			HttpEmbeddingClient::new(&ipv6).expect("ipv6").endpoint(),
			"http://[::1]:11434/v1/embeddings"
		);

		let remote = app_config("loopback", "https://api.example.com", "m", true);
		assert!(HttpEmbeddingClient::new(&remote).is_err(), "loopback stays local");
		let path = app_config("loopback", "http://127.0.0.1:11434/v1", "m", false);
		assert_eq!(
			HttpEmbeddingClient::new(&path)
				.expect("/v1 accepted")
				.endpoint(),
			"http://127.0.0.1:11434/v1/embeddings"
		);
		let path_slash = app_config("loopback", "http://127.0.0.1:11434/v1/", "m", false);
		assert_eq!(
			HttpEmbeddingClient::new(&path_slash)
				.expect("/v1/ accepted")
				.endpoint(),
			"http://127.0.0.1:11434/v1/embeddings"
		);
		let query = app_config("loopback", "http://127.0.0.1:11434?x=1", "m", false);
		assert!(HttpEmbeddingClient::new(&query).is_err());
	}

	#[test]
	fn openai_compat_remote_requires_allow_remote() {
		let refused = app_config("openai_compat", "https://api.example.com/v1", "m", false);
		let error = HttpEmbeddingClient::new(&refused)
			.err()
			.expect("remote refused");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(error.message.contains("allow_remote"), "{}", error.message);

		let allowed = app_config("openai_compat", "https://api.example.com/v1", "m", true);
		let client = HttpEmbeddingClient::new(&allowed).expect("remote allowed");
		assert_eq!(client.backend(), EmbeddingBackend::OpenAiCompat);
		assert_eq!(client.endpoint(), "https://api.example.com/v1/embeddings");

		let bare = app_config("openai_compat", "https://api.example.com", "m", true);
		assert_eq!(
			HttpEmbeddingClient::new(&bare).expect("bare").endpoint(),
			"https://api.example.com/v1/embeddings"
		);
		let versioned = app_config("openai_compat", "https://api.example.com/api/v1", "m", true);
		assert_eq!(
			HttpEmbeddingClient::new(&versioned)
				.expect("api/v1")
				.endpoint(),
			"https://api.example.com/api/v1/embeddings"
		);
		let local = app_config("openai_compat", "http://127.0.0.1:11434", "m", false);
		assert_eq!(
			HttpEmbeddingClient::new(&local)
				.expect("local compat")
				.endpoint(),
			"http://127.0.0.1:11434/v1/embeddings"
		);
	}

	#[test]
	fn openai_compat_remote_http_refused() {
		let remote = app_config("openai_compat", "http://api.example.com/v1", "m", true);
		let error = HttpEmbeddingClient::new(&remote)
			.err()
			.expect("http remote refused");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert!(error.message.contains("https"), "{}", error.message);

		let local = app_config("openai_compat", "http://localhost:11434", "m", true);
		assert_eq!(
			HttpEmbeddingClient::new(&local)
				.expect("loopback http allowed")
				.endpoint(),
			"http://localhost:11434/v1/embeddings"
		);
	}

	#[test]
	fn request_shaping_uses_openai_embeddings_shape_for_both_kinds() {
		let inputs = vec!["alpha".to_string(), "beta".to_string()];
		let document =
			build_embeddings_request("text-embedding-3-small", &inputs, EmbedKind::Document, "", "");
		let query =
			build_embeddings_request("text-embedding-3-small", &inputs, EmbedKind::Query, "", "");
		assert_eq!(document, query, "OpenAI embeddings has no input-kind field");
		assert_eq!(document, json!({"model": "text-embedding-3-small", "input": ["alpha", "beta"]}));
		assert_eq!(
			build_embeddings_request("m", &[], EmbedKind::Query, "", ""),
			json!({"model": "m", "input": []})
		);
	}

	#[test]
	fn nomic_task_prefixes_are_default_and_configurable() {
		let nomic = HttpEmbeddingClient::new(&app_config(
			"loopback",
			"http://127.0.0.1:11434",
			"nomic-embed-text",
			false,
		))
		.expect("nomic client");
		assert_eq!(nomic.query_prefix, "search_query: ");
		assert_eq!(nomic.document_prefix, "search_document: ");
		let inputs = vec!["alpha".to_string()];
		let query = build_embeddings_request(
			"nomic-embed-text",
			&inputs,
			EmbedKind::Query,
			&nomic.query_prefix,
			&nomic.document_prefix,
		);
		assert_eq!(query, json!({"model": "nomic-embed-text", "input": ["search_query: alpha"]}));
		let document = build_embeddings_request(
			"nomic-embed-text",
			&inputs,
			EmbedKind::Document,
			&nomic.query_prefix,
			&nomic.document_prefix,
		);
		assert_eq!(
			document,
			json!({"model": "nomic-embed-text", "input": ["search_document: alpha"]})
		);

		let non_nomic = HttpEmbeddingClient::new(&app_config(
			"loopback",
			"http://127.0.0.1:11434",
			"bge-m3",
			false,
		))
		.expect("non-nomic client");
		assert!(non_nomic.query_prefix.is_empty());
		assert!(non_nomic.document_prefix.is_empty());

		let custom = nomic.with_task_prefixes("query: ", "passage: ");
		assert_eq!(
			build_embeddings_request(
				"nomic-embed-text",
				&inputs,
				EmbedKind::Document,
				&custom.query_prefix,
				&custom.document_prefix,
			),
			json!({"model": "nomic-embed-text", "input": ["passage: alpha"]})
		);
	}

	#[test]
	fn openai_compat_api_key_is_optional_bearer() {
		let config = app_config("openai_compat", "http://127.0.0.1:11434", "m", false);
		let without = HttpEmbeddingClient::new(&config).expect("client");
		if std::env::var(API_KEY_ENV).is_err() {
			assert!(without.api_key.is_none(), "no key configured -> no auth header");
		}
		let with = without.with_api_key("  sk-test-secret  ");
		assert_eq!(with.api_key.as_deref(), Some("sk-test-secret"));
		let cleared = with.with_api_key("   ");
		assert!(cleared.api_key.is_none(), "empty key clears auth");
	}

	#[test]
	fn parse_response_orders_by_index_and_accepts_positional_order() {
		let body = r#"{"data":[
			{"index":1,"embedding":[3.0,4.0]},
			{"index":0,"embedding":[1.0,2.0]}
		],"model":"m","usage":{"prompt_tokens":2}}"#;
		let vectors = parse_embeddings_response(body, 2, None).expect("parsed");
		assert_eq!(vectors, vec![vec![1.0, 2.0], vec![3.0, 4.0]]);

		let positional = r#"{"data":[{"embedding":[1.0,2.0]},{"embedding":[3.0,4.0]}]}"#;
		assert_eq!(parse_embeddings_response(positional, 2, Some(2)).expect("positional"), vec![
			vec![1.0, 2.0],
			vec![3.0, 4.0]
		]);
	}

	#[test]
	fn parse_response_rejects_bad_count_index_shape_and_dimension() {
		let cases = [
			("not json", 1, None),
			(r#"{"data":[]}"#, 1, None),
			(r#"{"data":[{"index":0,"embedding":[1.0]},{"index":1,"embedding":[2.0]}]}"#, 1, None),
			(r#"{"data":[{"index":1,"embedding":[1.0]}]}"#, 1, None),
			(r#"{"data":[{"index":0,"embedding":[1.0]}]}"#, 2, None),
			(r#"{"data":[{"index":0,"embedding":[1.0]},{"index":0,"embedding":[2.0]}]}"#, 2, None),
			(r#"{"data":[{"index":"0","embedding":[1.0]}]}"#, 1, None),
			(r#"{"data":[{"index":0}]}"#, 1, None),
			(r#"{"data":[{"index":0,"embedding":[]}]}"#, 1, None),
			(r#"{"data":[{"index":0,"embedding":["x"]}]}"#, 1, None),
			(r#"{"data":[{"index":0,"embedding":[1.0,2.0]}]}"#, 1, Some(1)),
			(r#"{"data":[{"index":0,"embedding":[1.0]}]}"#, 1, Some(2)),
			(r#"{"data":[{"index":0,"embedding":[1.0,2.0]},{"index":1,"embedding":[3.0]}]}"#, 2, None),
		];
		for (body, count, dim) in cases {
			let error = parse_embeddings_response(body, count, dim)
				.err()
				.unwrap_or_else(|| panic!("must reject {body}"));
			assert_eq!(error.code, ErrorCode::Protocol, "{body}");
		}
	}

	#[test]
	fn parse_response_rejects_non_finite_values() {
		for body in [
			r#"{"data":[{"index":0,"embedding":[1e400]}]}"#,
			r#"{"data":[{"index":0,"embedding":[1e40]}]}"#,
			r#"{"data":[{"index":0,"embedding":[1.0,null]}]}"#,
		] {
			let error = parse_embeddings_response(body, 1, None)
				.err()
				.unwrap_or_else(|| panic!("must reject {body}"));
			assert_eq!(error.code, ErrorCode::Protocol, "{body}");
		}
		// Largest finite f32 round-trips.
		let ok =
			parse_embeddings_response(r#"{"data":[{"index":0,"embedding":[3.4e38,-0.5]}]}"#, 1, None)
				.expect("finite floats");
		assert!(ok[0].iter().all(|value| value.is_finite()));
	}

	#[tokio::test]
	async fn embed_short_circuits_empty_and_cancelled_without_network() {
		let config = app_config("loopback", "http://127.0.0.1:1", "m", false);
		let client = HttpEmbeddingClient::new(&config).expect("client");
		let (_cancel_tx, cancel) = tokio::sync::watch::channel(false);
		assert_eq!(
			client
				.embed(EmbedKind::Query, &[], cancel.clone())
				.await
				.expect("empty"),
			Vec::<Vec<f32>>::new()
		);
		let (_cancel_tx2, cancelled) = tokio::sync::watch::channel(true);
		let error = client
			.embed(EmbedKind::Document, &["x".to_string()], cancelled)
			.await
			.expect_err("cancelled");
		assert_eq!(error.code, ErrorCode::Cancelled);
	}

	#[test]
	fn status_error_classifies_http_failures() {
		for (status, code) in [
			(400, ErrorCode::InvalidRequest),
			(401, ErrorCode::AuthRejected),
			(403, ErrorCode::AuthRejected),
			(404, ErrorCode::Unavailable),
			(408, ErrorCode::Timeout),
			(429, ErrorCode::RateLimited),
			(500, ErrorCode::Unavailable),
			(503, ErrorCode::Unavailable),
			(504, ErrorCode::Timeout),
		] {
			let status = reqwest::StatusCode::from_u16(status).expect("status");
			assert_eq!(status_error(status, "").code, code, "{status}");
		}
		let detail = status_error(reqwest::StatusCode::BAD_REQUEST, "\n bad\nrequest\x00");
		assert!(detail.message.contains("bad request"), "{}", detail.message);
		assert!(!detail.message.chars().any(char::is_control));
	}
}
