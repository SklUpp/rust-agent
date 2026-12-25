//! `WebSearchPort` adapter over the host's 9Router-compatible gateway:
//! `POST {base}/v1/search` with `{query, max_results, time_range?}` and a
//! Bearer API key, mapping the unified `{results[], answer, errors[]}`
//! envelope to LLM text. Contract source: legacy gateway search in
//! crates/pi-agent/src/tools/web_search.rs (`gateway_search` :644-695,
//! `map_gateway_response` :1375-1428, 9router/OmniRoute envelope), narrowed
//! to the single configured gateway the Android bridge already holds
//! (router base URL + generated loopback key). The endpoint and key come
//! from host construction only, never from tool arguments.
//!
//! Format follows OMP TS `formatForLLM`
//! (~/omp-work/packages/coding-agent/src/web/search/index.ts:65-123):
//! answer first, then numbered `[i] title / url / snippet (240 chars)`
//! source blocks. No SearXNG/DuckDuckGo fallback in this slice: gateway
//! failures surface as honest errors (404 = endpoint not served here).

use std::time::Duration;

use aragent_engine::{
	ApiError, CancelSignal, ErrorCode, Result, WebSearchPort, WebSearchRequest, wait_cancelled,
};
use async_trait::async_trait;
use reqwest::header;
use serde_json::{Value, json};

use crate::router::tls;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_BODY_CHARS: usize = 500;
const SNIPPET_MAX_CHARS: usize = 240;

pub struct GatewayWebSearch {
	base_url: String,
	api_key: String,
	client: reqwest::Client,
}

impl GatewayWebSearch {
	pub fn new(base_url: impl Into<String>, api_key: impl Into<String>) -> Result<Self> {
		let raw = base_url.into();
		let trimmed = raw.trim().trim_end_matches('/');
		let base = trimmed
			.strip_suffix("/v1")
			.unwrap_or(trimmed)
			.trim_end_matches('/')
			.to_string();
		if base.is_empty() {
			return Err(ApiError::invalid_request("web search gateway base URL must include a host"));
		}
		let url = reqwest::Url::parse(&format!("{base}/v1/search"))
			.map_err(|_| ApiError::invalid_request("invalid web search gateway base URL"))?;
		if !matches!(url.scheme(), "http" | "https") {
			return Err(ApiError::invalid_request("web search gateway URL must use http or https"));
		}
		if url.query().is_some()
			|| url.fragment().is_some()
			|| url.username() != ""
			|| url.password().is_some()
		{
			return Err(ApiError::invalid_request(
				"web search gateway URL must not contain credentials, query or fragment",
			));
		}
		let host = url.host_str().unwrap_or_default();
		let host = host.trim_start_matches('[').trim_end_matches(']');
		let loopback = host.eq_ignore_ascii_case("localhost")
			|| host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
		if !loopback {
			return Err(ApiError::invalid_request(
				"web search gateway URL is allowed only for loopback hosts",
			));
		}
		if url.path() != "/v1/search" {
			return Err(ApiError::invalid_request("web search gateway base URL must be a root URL"));
		}
		let api_key = api_key.into();
		let api_key = api_key.trim().to_string();
		if api_key.chars().any(char::is_control) {
			return Err(ApiError::invalid_request("web search API key contains control characters"));
		}
		if !api_key.is_empty() {
			header::HeaderValue::from_str(&format!("Bearer {api_key}")).map_err(|_| {
				ApiError::invalid_request("web search API key contains invalid header characters")
			})?;
		}
		let client = tls::loopback_client_builder().build().map_err(|error| {
			ApiError::internal(crate::router::redact_text(
				&api_key,
				&format!("HTTP client build failed: {error}"),
			))
		})?;
		Ok(Self { base_url: base, api_key, client })
	}

	fn endpoint(&self) -> String {
		format!("{}/v1/search", self.base_url)
	}

	fn redact(&self, text: &str) -> String {
		crate::router::redact_text(&self.api_key, text)
	}
}

#[async_trait]
impl WebSearchPort for GatewayWebSearch {
	async fn search(&self, request: &WebSearchRequest, cancel: CancelSignal) -> Result<String> {
		let mut payload = json!({
			"query": request.query,
			"max_results": request.limit,
		});
		if let Some(recency) = request.recency.as_deref().filter(|r| !r.trim().is_empty()) {
			payload["time_range"] = json!(recency);
		}
		let mut builder = self
			.client
			.post(self.endpoint())
			.header(header::ACCEPT, "application/json")
			.timeout(REQUEST_TIMEOUT)
			.json(&payload);
		if !self.api_key.is_empty() {
			if let Ok(value) = header::HeaderValue::from_str(&format!("Bearer {}", self.api_key)) {
				builder = builder.header(header::AUTHORIZATION, value);
			}
		}
		let send = async {
			let response = builder
				.send()
				.await
				.map_err(|error| self.transport_error(error))?;
			let status = response.status();
			let body = read_bounded_body(response, &self.api_key).await?;
			Ok::<_, ApiError>((status, body))
		};
		let mut cancel = cancel;
		let exchange = tokio::select! {
			_ = wait_cancelled(&mut cancel) => Err(ApiError::cancelled()),
			result = tokio::time::timeout(REQUEST_TIMEOUT, send) => match result {
				Ok(result) => result,
				Err(_) => Err(ApiError::new(
					ErrorCode::Timeout,
					format!("web search timed out after {}s", REQUEST_TIMEOUT.as_secs()),
				)),
			},
		}?;
		let (status, body) = exchange;
		if !status.is_success() {
			return Err(self.status_error(status, &body));
		}
		let payload: Value = serde_json::from_str(&body).map_err(|error| {
			ApiError::internal(
				self.redact(&format!("search gateway response was not valid JSON: {error}")),
			)
		})?;
		map_and_format(&payload, request.limit, &self.api_key)
	}
}

impl GatewayWebSearch {
	fn transport_error(&self, error: reqwest::Error) -> ApiError {
		if error.is_timeout() {
			return ApiError::new(
				ErrorCode::Timeout,
				format!("web search timed out after {}s", REQUEST_TIMEOUT.as_secs()),
			);
		}
		ApiError::new(ErrorCode::Network, self.redact(&format!("web search request failed: {error}")))
	}

	fn status_error(&self, status: reqwest::StatusCode, body: &str) -> ApiError {
		let detail = match status.as_u16() {
			401 => "401 unauthorized".to_string(),
			403 => "403 forbidden".to_string(),
			404 => "404 search endpoint not found at this gateway".to_string(),
			408 => "408 request timeout".to_string(),
			429 => "429 rate limited".to_string(),
			code => format!("HTTP {code}"),
		};
		let code = match status.as_u16() {
			401 | 403 => ErrorCode::AuthRejected,
			404 => ErrorCode::Unavailable,
			408 => ErrorCode::Timeout,
			429 => ErrorCode::RateLimited,
			_ => ErrorCode::Network,
		};
		// Scrub + collapse before truncation so a key cannot straddle
		// the cut and controls cannot forge error structure.
		let snippet = sanitize_error_detail(body, &self.api_key).unwrap_or_default();
		let message = if snippet.is_empty() {
			format!("search gateway: {detail}")
		} else {
			format!("search gateway: {detail}: {snippet}")
		};
		ApiError::new(code, self.redact(&message))
	}
}

async fn read_bounded_body(mut response: reqwest::Response, api_key: &str) -> Result<String> {
	if response.content_length().is_some_and(|length| length > MAX_RESPONSE_BYTES as u64) {
		return Err(ApiError::internal(format!(
			"search gateway response exceeded {MAX_RESPONSE_BYTES} bytes"
		)));
	}
	let mut buf: Vec<u8> = Vec::new();
	while let Some(chunk) = response.chunk().await.map_err(|error| {
		ApiError::new(
			ErrorCode::Network,
			crate::router::redact_text(api_key, &format!("web search response read failed: {error}")),
		)
	})? {
		if buf.len() + chunk.len() > MAX_RESPONSE_BYTES {
			return Err(ApiError::internal(format!(
				"search gateway response exceeded {MAX_RESPONSE_BYTES} bytes"
			)));
		}
		buf.extend_from_slice(&chunk);
	}
	Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Redact the API key before truncating, then collapse control
/// characters and whitespace into single spaces so a gateway body
/// cannot forge log/error structure (mirrors the router's
/// `sanitize_error_detail`, which is private there).
fn sanitize_error_detail(text: &str, secret: &str) -> Option<String> {
	let text = crate::router::redact_text(secret, text);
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
	Some(collapsed.chars().take(MAX_ERROR_BODY_CHARS).collect())
}

fn truncate_chars(text: &str, max: usize) -> String {
	text.chars().take(max).collect()
}

fn non_empty(value: &str) -> Option<&str> {
	let trimmed = value.trim();
	(!trimmed.is_empty()).then_some(trimmed)
}

fn gateway_answer(value: Option<&Value>) -> Option<String> {
	match value {
		None | Some(Value::Null) => None,
		Some(Value::String(text)) => non_empty(text).map(str::to_string),
		Some(Value::Array(items)) => {
			let parts: Vec<String> = items
				.iter()
				.filter_map(|item| match item {
					Value::String(text) => non_empty(text).map(str::to_string),
					Value::Object(_) => item
						.get("text")
						.and_then(Value::as_str)
						.and_then(non_empty)
						.map(str::to_string),
					_ => None,
				})
				.collect();
			(!parts.is_empty()).then(|| parts.join("\n"))
		},
		Some(Value::Object(_)) => value
			.and_then(|item| item.get("text"))
			.and_then(Value::as_str)
			.and_then(non_empty)
			.map(str::to_string),
		Some(_) => None,
	}
}

/// Map the unified gateway envelope onto LLM text (legacy
/// `map_gateway_response`, narrowed: no age computation, titles/snippets
/// only). Errors are scrubbed of `api_key` before returning.
pub(crate) fn map_and_format(payload: &Value, limit: usize, api_key: &str) -> Result<String> {
	let results: &[Value] = match payload.get("results") {
		None | Some(Value::Null) => &[],
		Some(Value::Array(items)) => items.as_slice(),
		Some(_) => {
			return Err(ApiError::internal(
				"search gateway response field `results` is not an array".to_string(),
			));
		},
	};
	struct Source {
		title: String,
		url: String,
		snippet: Option<String>,
	}
	let mut sources: Vec<Source> = Vec::new();
	for result in results {
		let Some(url) = result
			.get("url")
			.and_then(Value::as_str)
			.and_then(non_empty)
		else {
			continue;
		};
		let title = result
			.get("title")
			.and_then(Value::as_str)
			.and_then(non_empty)
			.unwrap_or(url);
		let snippet = result
			.get("snippet")
			.and_then(Value::as_str)
			.and_then(non_empty)
			.or_else(|| match result.get("content") {
				Some(Value::String(text)) => non_empty(text),
				Some(Value::Object(_)) => result
					.get("content")
					.and_then(|c| c.get("text"))
					.and_then(Value::as_str)
					.and_then(non_empty),
				_ => None,
			});
		sources.push(Source {
			title: title.to_string(),
			url: url.to_string(),
			snippet: snippet.map(str::to_string),
		});
		if sources.len() >= limit {
			break;
		}
	}
	let answer = gateway_answer(payload.get("answer"));
	if answer.is_none() && sources.is_empty() {
		let upstream = payload
			.get("errors")
			.and_then(Value::as_array)
			.filter(|errors| !errors.is_empty())
			.map(|errors| {
				let first = errors
					.iter()
					.find_map(|error| match error {
						Value::String(text) => non_empty(text).map(str::to_string),
						Value::Object(_) => error
							.get("message")
							.and_then(Value::as_str)
							.and_then(non_empty)
							.map(str::to_string),
						_ => None,
					})
					.unwrap_or_else(|| "upstream search failed".to_string());
				sanitize_error_detail(&first, api_key)
					.unwrap_or_else(|| "upstream search failed".to_string())
			});
		return Err(match upstream {
			Some(detail) => ApiError::new(ErrorCode::Unavailable, format!("search gateway: {detail}")),
			None => ApiError::new(
				ErrorCode::Unavailable,
				"search gateway returned no renderable search content".to_string(),
			),
		});
	}
	let mut parts: Vec<String> = Vec::new();
	if let Some(answer) = answer {
		parts.push(answer);
	}
	if !sources.is_empty() {
		// With an answer, sources get a header; without one they lead directly.
		if !parts.is_empty() {
			parts.push(format!("\n## Sources\n{} sources", sources.len()));
		}
		for (index, source) in sources.iter().enumerate() {
			let mut block = format!("[{}] {}\n    {}", index + 1, source.title, source.url);
			if let Some(snippet) = &source.snippet {
				block.push_str(&format!("\n    {}", truncate_chars(snippet, SNIPPET_MAX_CHARS)));
			}
			parts.push(block);
		}
	}
	Ok(parts.join("\n"))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn maps_answer_and_sources_with_snippet_cap() {
		let payload = json!({
			"answer": "Rust is a language.",
			"results": [
				{"title": "Rust", "url": "https://rust-lang.org", "snippet": "s".repeat(300)},
				{"url": "https://example.com/no-title"},
				{"title": "no url dropped"}
			]
		});
		let text = map_and_format(&payload, 10, "").expect("formatted");
		assert!(text.contains("Rust is a language."), "{text}");
		assert!(text.contains("[1] Rust\n    https://rust-lang.org"), "{text}");
		assert!(text.contains("[2] https://example.com/no-title"), "{text}");
		assert!(!text.contains("no url dropped"), "{text}");
		// Snippet capped at 240 chars.
		assert!(!text.contains(&"s".repeat(241)), "snippet must be capped");
	}

	#[test]
	fn empty_envelope_is_unavailable_and_errors_are_scrubbed() {
		let payload = json!({"errors": [{"message": "boom SECRETKEY123"}]});
		let error = map_and_format(&payload, 10, "SECRETKEY123").expect_err("must fail");
		assert_eq!(error.code, ErrorCode::Unavailable);
		assert!(!error.message.contains("SECRETKEY123"), "key leaked: {}", error.message);
		assert!(error.message.contains("[redacted]"), "{}", error.message);
	}

	#[test]
	fn gateway_new_strips_trailing_v1_and_rejects_bad_urls() {
		let search = GatewayWebSearch::new("http://127.0.0.1:20128/v1/", "k").expect("host");
		assert_eq!(search.endpoint(), "http://127.0.0.1:20128/v1/search");
		assert!(GatewayWebSearch::new("http://localhost:20128", "k").is_ok());
		assert!(GatewayWebSearch::new("https://[::1]:20128", "k").is_ok());
		assert!(GatewayWebSearch::new("http://127.0.0.1:20128/?q=1", "k").is_err());
		assert!(GatewayWebSearch::new("ftp://127.0.0.1", "k").is_err());
		assert!(GatewayWebSearch::new("http://example.com:20128", "k").is_err());
		assert!(GatewayWebSearch::new("http://10.0.0.5:20128", "k").is_err());
		assert!(GatewayWebSearch::new("http://127.0.0.1:20128/prefix", "k").is_err());
	}

	#[test]
	fn sanitize_collapses_controls_redacts_and_caps() {
		let detail = sanitize_error_detail("\n\t  hello\r\n\x00SECRET world\x1b[31m  again \t\n", "SECRET")
			.expect("detail");
		assert_eq!(detail, "hello [redacted] world [31m again");
		assert!(!detail.chars().any(char::is_control));
		assert!(sanitize_error_detail(" \r\n\t\x00", "").is_none());
		let capped = sanitize_error_detail(&"a".repeat(MAX_ERROR_BODY_CHARS + 100), "")
			.expect("detail");
		assert_eq!(capped.chars().count(), MAX_ERROR_BODY_CHARS);
	}
}
