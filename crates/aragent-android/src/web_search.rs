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
//! source blocks.
//!
//! Fallback (Q2): when the loopback gateway does not serve search
//! (404, a 5xx, or a connection-level failure), the same query is
//! retried against the free DuckDuckGo HTML endpoint with no API
//! key attached. Auth rejections, rate limits, timeouts and
//! cancellation stay honest errors and never fall back.

use std::time::Duration;

use aragent_engine::{
	ApiError, CancelSignal, ErrorCode, Result, WebSearchPort, WebSearchRequest, WebSearchResponse,
	WebSearchSource, wait_cancelled,
};
use async_trait::async_trait;
use reqwest::header;
use serde_json::{Value, json};

use crate::router::tls;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_BODY_CHARS: usize = 500;
const SNIPPET_MAX_CHARS: usize = 240;
const DUCKDUCKGO_HTML_URL: &str = "https://html.duckduckgo.com/html/";
const DUCKDUCKGO_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 15) AppleWebKit/537.36 (KHTML, \
                                     like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";

pub struct GatewayWebSearch {
	base_url:     String,
	api_key:      String,
	client:       reqwest::Client,
	ddg_client:   reqwest::Client,
	ddg_base_url: String,
	/// `web.search_fallback_ddg`: retry via DuckDuckGo when the
	/// gateway search exchange fails at connection/status level.
	ddg_fallback: bool,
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
			|| host
				.parse::<std::net::IpAddr>()
				.is_ok_and(|ip| ip.is_loopback());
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
		let ddg_client = tls::remote_client_builder()
			.no_proxy()
			.build()
			.map_err(|error| {
				ApiError::internal(crate::router::redact_text(
					&api_key,
					&format!("HTTP client build failed: {error}"),
				))
			})?;
		Ok(Self {
			base_url: base,
			api_key,
			client,
			ddg_client,
			ddg_base_url: DUCKDUCKGO_HTML_URL.to_string(),
			ddg_fallback: true,
		})
	}

	/// `web.search_fallback_ddg` toggle (default on).
	#[must_use]
	pub const fn with_ddg_fallback(mut self, enabled: bool) -> Self {
		self.ddg_fallback = enabled;
		self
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
		Ok(self.search_sources(request, cancel).await?.text)
	}

	async fn search_sources(
		&self,
		request: &WebSearchRequest,
		cancel: CancelSignal,
	) -> Result<WebSearchResponse> {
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
			let body = read_bounded_body(response, &self.api_key, "search gateway").await?;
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
		};
		// Q2 fallback: connection-level gateway failure or a status
		// saying the gateway does not serve search (404 / 5xx) retry
		// against DuckDuckGo. Auth, rate-limit, timeout and cancel
		// errors stay honest and never reach this branch.
		let Some((status, body)) = (match exchange {
			Ok(pair) => Some(pair),
			Err(error) if should_fallback_error(&error) => None,
			Err(error) => return Err(error),
		}) else {
			if self.ddg_fallback {
				return self.duckduckgo_search(request, cancel).await;
			}
			return Err(ApiError::new(
				ErrorCode::Unavailable,
				"web search gateway unreachable and DuckDuckGo fallback is disabled",
			));
		};
		if !status.is_success() {
			if self.ddg_fallback && should_fallback_status(status) {
				return self.duckduckgo_search(request, cancel).await;
			}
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

	/// Free DuckDuckGo HTML fallback (Q2). The gateway API key is
	/// never sent here — no Authorization header, keyless request.
	async fn duckduckgo_search(
		&self,
		request: &WebSearchRequest,
		cancel: CancelSignal,
	) -> Result<WebSearchResponse> {
		let mut url = reqwest::Url::parse(&self.ddg_base_url)
			.map_err(|_| ApiError::internal("DuckDuckGo search URL is invalid".to_string()))?;
		url.query_pairs_mut().append_pair("q", &request.query);
		if let Some(df) = duckduckgo_time_range(request.recency.as_deref()) {
			url.query_pairs_mut().append_pair("df", df);
		}
		let send = async {
			let response = self
				.ddg_client
				.get(url)
				.header(header::ACCEPT, "text/html")
				.header(header::USER_AGENT, DUCKDUCKGO_USER_AGENT)
				.timeout(REQUEST_TIMEOUT)
				.send()
				.await
				.map_err(|error| self.transport_error(error))?;
			let status = response.status();
			let body = read_bounded_body(response, &self.api_key, "DuckDuckGo search").await?;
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
						format!("web search timed out after {}s", REQUEST_TIMEOUT.as_secs()),
					));
				}
			},
		};
		if status.as_u16() == 202 {
			return Err(self.duckduckgo_antibot_error("HTTP 202"));
		}
		if !status.is_success() {
			return Err(self.duckduckgo_status_error(status, &body));
		}
		if is_duckduckgo_antibot_body(&body) {
			return Err(self.duckduckgo_antibot_error("anomaly challenge page"));
		}
		parse_duckduckgo_html(&body, request.limit)
	}

	fn duckduckgo_antibot_error(&self, detail: &str) -> ApiError {
		ApiError::new(
			ErrorCode::Unavailable,
			self.redact(&format!(
				"DuckDuckGo search blocked by anti-bot challenge ({detail}); retry later or configure \
				 a search gateway"
			)),
		)
	}

	fn duckduckgo_status_error(&self, status: reqwest::StatusCode, body: &str) -> ApiError {
		let code = match status.as_u16() {
			408 => ErrorCode::Timeout,
			429 => ErrorCode::RateLimited,
			500..=599 => ErrorCode::Unavailable,
			_ => ErrorCode::Network,
		};
		let snippet = sanitize_error_detail(body, &self.api_key).unwrap_or_default();
		let message = if snippet.is_empty() {
			format!("DuckDuckGo search: HTTP {}", status.as_u16())
		} else {
			format!("DuckDuckGo search: HTTP {}: {snippet}", status.as_u16())
		};
		ApiError::new(code, self.redact(&message))
	}
}

/// Gateway statuses meaning "no search endpoint served here":
/// 404 or any 5xx. Auth (401/403), 408 and 429 stay honest errors.
fn should_fallback_status(status: reqwest::StatusCode) -> bool {
	status.as_u16() == 404 || status.is_server_error()
}

/// Connection-level gateway failures (refused/unreachable) fall
/// back; timeouts and cancellations do not.
fn should_fallback_error(error: &ApiError) -> bool {
	error.code == ErrorCode::Network
}

/// Map the gateway `time_range` vocabulary onto DuckDuckGo's
/// `df=` date filter (`d`/`w`/`m`/`y`); unknown values are omitted.
fn duckduckgo_time_range(recency: Option<&str>) -> Option<&'static str> {
	let value = recency?.trim().to_ascii_lowercase();
	if value.contains("day") || value == "d" || value == "24h" {
		Some("d")
	} else if value.contains("week") || value == "w" {
		Some("w")
	} else if value.contains("month") || value == "m" {
		Some("m")
	} else if value.contains("year") || value == "y" {
		Some("y")
	} else {
		None
	}
}

struct FormattedSource {
	title:   String,
	url:     String,
	snippet: Option<String>,
}

/// Pair the formatted LLM text with bounded structured sources.
fn finish_response(text: String, sources: Vec<FormattedSource>) -> WebSearchResponse {
	let sources = sources
		.into_iter()
		.map(|source| WebSearchSource {
			title:   source.title,
			url:     source.url,
			snippet: source
				.snippet
				.map(|snippet| truncate_chars(&snippet, SNIPPET_MAX_CHARS))
				.unwrap_or_default(),
		})
		.collect();
	WebSearchResponse { text, sources }
}

/// Numbered `[i] title / url / snippet(240)` blocks — the shared
/// LLM shape for gateway and DuckDuckGo sources alike.
fn format_sources(sources: &[FormattedSource]) -> String {
	sources
		.iter()
		.enumerate()
		.map(|(index, source)| {
			let mut block = format!("[{}] {}\n    {}", index + 1, source.title, source.url);
			if let Some(snippet) = &source.snippet {
				block.push_str(&format!("\n    {}", truncate_chars(snippet, SNIPPET_MAX_CHARS)));
			}
			block
		})
		.collect::<Vec<String>>()
		.join("\n")
}

/// DuckDuckGo anti-bot marker page: the HTML response still has HTTP 200
/// but contains the anomaly modal / challenge form instead of results.
fn is_duckduckgo_antibot_body(html: &str) -> bool {
	html.contains("anomaly-modal__box")
		|| html.contains("id=\"challenge-form\"")
		|| html.contains("id='challenge-form'")
		|| html.contains("#challenge-form")
}

/// Parse the DuckDuckGo HTML results page (`result__a` anchors with
/// `result__snippet` bodies) into the shared source-block format.
/// Redirect `uddg=` hrefs are unwrapped; only http(s) URLs with a
/// host survive. A page with no renderable result is Unavailable.
fn parse_duckduckgo_html(html: &str, limit: usize) -> Result<WebSearchResponse> {
	let limit = limit.max(1);
	let mut sources: Vec<FormattedSource> = Vec::new();
	let mut rest = html;
	while let Some(pos) = rest.find("result__a") {
		let Some(open) = rest[..pos].rfind('<') else {
			rest = &rest[pos + "result__a".len()..];
			continue;
		};
		let tag_rest = &rest[open..];
		let is_anchor = tag_rest.starts_with("<a")
			&& tag_rest[2..]
				.chars()
				.next()
				.is_some_and(|ch| ch == '>' || ch.is_ascii_whitespace());
		if !is_anchor || rest[open..pos].contains('>') {
			rest = &rest[pos + "result__a".len()..];
			continue;
		}
		let Some(tag_end) = tag_rest.find('>') else {
			break;
		};
		let tag = &tag_rest[..tag_end];
		let inner_start = tag_end + 1;
		let Some(close) = tag_rest[inner_start..].find("</a>") else {
			break;
		};
		let title_html = &tag_rest[inner_start..inner_start + close];
		let after_title = &tag_rest[inner_start + close + 4..];
		let Some(href) = extract_href(tag) else {
			rest = after_title;
			continue;
		};
		let Some(url) = decode_duckduckgo_href(&href) else {
			rest = after_title;
			continue;
		};
		let result_end = after_title.find("result__a").unwrap_or(after_title.len());
		let result_block = &after_title[..result_end];
		let snippet = match result_block.find("result__snippet") {
			Some(spos) => {
				let s_after = &result_block[spos..];
				match (s_after.find('>'), s_after.find("</a>")) {
					(Some(open_end), Some(snippet_close)) if open_end < snippet_close => {
						let raw = &s_after[open_end + 1..snippet_close];
						let text = clean_html_text(raw);
						(!text.is_empty()).then_some(text)
					},
					_ => None,
				}
			},
			None => None,
		};
		let title = clean_html_text(title_html);
		sources.push(FormattedSource {
			title: if title.is_empty() { url.clone() } else { title },
			url,
			snippet,
		});
		if sources.len() >= limit {
			break;
		}
		rest = after_title;
	}
	if sources.is_empty() {
		return Err(ApiError::new(
			ErrorCode::Unavailable,
			"DuckDuckGo search returned no renderable results".to_string(),
		));
	}
	let text = format_sources(&sources);
	Ok(finish_response(text, sources))
}

fn extract_href(tag: &str) -> Option<String> {
	let bytes = tag.as_bytes();
	let mut search_from = 0;
	while let Some(found) = tag[search_from..].find("href") {
		let start = search_from + found;
		search_from = start + "href".len();
		if start == 0 || !bytes[start - 1].is_ascii_whitespace() {
			continue;
		}
		let rest = tag[search_from..].trim_start();
		let Some(rest) = rest.strip_prefix('=') else {
			continue;
		};
		let rest = rest.trim_start();
		let quote = rest.chars().next()?;
		if quote != '"' && quote != '\'' {
			return None;
		}
		let value_start = quote.len_utf8();
		let end = rest[value_start..].find(quote)? + value_start;
		return Some(rest[value_start..end].to_string());
	}
	None
}

/// Unwrap a DuckDuckGo redirect href (`//duckduckgo.com/l/?uddg=…`)
/// to its target and keep only absolute http(s) URLs with a host.
fn decode_duckduckgo_href(href: &str) -> Option<String> {
	let decoded = decode_html_entities(href.trim());
	let target = match decoded.find("uddg=") {
		Some(pos) => {
			let value = &decoded[pos + 5..];
			let value = value.split('&').next()?;
			percent_decode(value)
		},
		None => decoded,
	};
	let target = target.trim();
	let target = if let Some(stripped) = target.strip_prefix("//") {
		format!("https://{stripped}")
	} else {
		target.to_string()
	};
	let url = reqwest::Url::parse(&target).ok()?;
	if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
		return None;
	}
	Some(url.to_string())
}

fn percent_decode(input: &str) -> String {
	let bytes = input.as_bytes();
	let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
	let mut i = 0;
	while i < bytes.len() {
		match bytes[i] {
			b'%' if i + 2 < bytes.len() => {
				let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
				match u8::from_str_radix(hex, 16) {
					Ok(byte) => {
						out.push(byte);
						i += 3;
					},
					Err(_) => {
						out.push(b'%');
						i += 1;
					},
				}
			},
			b'+' => {
				out.push(b' ');
				i += 1;
			},
			byte => {
				out.push(byte);
				i += 1;
			},
		}
	}
	String::from_utf8_lossy(&out).into_owned()
}

fn decode_html_entities(text: &str) -> String {
	let mut out = String::with_capacity(text.len());
	let mut rest = text;
	while let Some(pos) = rest.find('&') {
		out.push_str(&rest[..pos]);
		let after = &rest[pos + 1..];
		let Some(semi) = after.find(';') else {
			// No terminating `;` anywhere ahead: the `&` is literal text.
			// Emit it once and advance past it, so the tail is not
			// duplicated by the final `push_str(rest)` below.
			out.push('&');
			rest = after;
			break;
		};
		let entity = &after[..semi];
		let decoded = match entity {
			"amp" => Some('&'),
			"lt" => Some('<'),
			"gt" => Some('>'),
			"quot" => Some('"'),
			"apos" | "#39" => Some('\''),
			"nbsp" => Some(' '),
			_ => {
				if let Some(hex) = entity
					.strip_prefix("#x")
					.or_else(|| entity.strip_prefix("#X"))
				{
					u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
				} else if let Some(dec) = entity.strip_prefix('#') {
					dec.parse::<u32>().ok().and_then(char::from_u32)
				} else {
					None
				}
			},
		};
		match decoded {
			Some(ch) => {
				out.push(ch);
				rest = &after[semi + 1..];
			},
			None => {
				out.push('&');
				rest = after;
			},
		}
	}
	out.push_str(rest);
	out
}

/// Strip tags, decode entities, collapse whitespace — the plain
/// text form of an HTML fragment.
fn clean_html_text(html: &str) -> String {
	let mut text = String::with_capacity(html.len());
	let mut in_tag = false;
	for ch in html.chars() {
		match ch {
			'<' => in_tag = true,
			'>' => in_tag = false,
			_ if !in_tag => text.push(ch),
			_ => {},
		}
	}
	decode_html_entities(&text)
		.split_whitespace()
		.collect::<Vec<&str>>()
		.join(" ")
}

pub(crate) async fn read_bounded_body(
	mut response: reqwest::Response,
	api_key: &str,
	source: &str,
) -> Result<String> {
	if response
		.content_length()
		.is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
	{
		return Err(ApiError::internal(format!(
			"{source} response exceeded {MAX_RESPONSE_BYTES} bytes"
		)));
	}
	let mut buf: Vec<u8> = Vec::new();
	while let Some(chunk) = response.chunk().await.map_err(|error| {
		if error.is_timeout() {
			return ApiError::new(ErrorCode::Timeout, format!("{source} response read timed out"));
		}
		ApiError::new(
			ErrorCode::Network,
			crate::router::redact_text(api_key, &format!("{source} response read failed: {error}")),
		)
	})? {
		if buf.len() + chunk.len() > MAX_RESPONSE_BYTES {
			return Err(ApiError::internal(format!(
				"{source} response exceeded {MAX_RESPONSE_BYTES} bytes"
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
pub(crate) fn sanitize_error_detail(text: &str, secret: &str) -> Option<String> {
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
pub(crate) fn map_and_format(
	payload: &Value,
	limit: usize,
	api_key: &str,
) -> Result<WebSearchResponse> {
	let results: &[Value] = match payload.get("results") {
		None | Some(Value::Null) => &[],
		Some(Value::Array(items)) => items.as_slice(),
		Some(_) => {
			return Err(ApiError::internal(
				"search gateway response field `results` is not an array".to_string(),
			));
		},
	};
	let mut sources: Vec<FormattedSource> = Vec::new();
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
		sources.push(FormattedSource {
			title:   title.to_string(),
			url:     url.to_string(),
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
		parts.push(format_sources(&sources));
	}
	let text = parts.join("\n");
	Ok(finish_response(text, sources))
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
		let response = map_and_format(&payload, 10, "").expect("formatted");
		let text = response.text;
		assert!(text.contains("Rust is a language."), "{text}");
		assert!(text.contains("[1] Rust\n    https://rust-lang.org"), "{text}");
		assert!(text.contains("[2] https://example.com/no-title"), "{text}");
		assert!(!text.contains("no url dropped"), "{text}");
		// Snippet capped at 240 chars.
		assert!(!text.contains(&"s".repeat(241)), "snippet must be capped");
		assert_eq!(response.sources.len(), 2);
		assert_eq!(response.sources[0].title, "Rust");
		assert_eq!(response.sources[0].url, "https://rust-lang.org");
		assert_eq!(response.sources[0].snippet.chars().count(), SNIPPET_MAX_CHARS);
		assert_eq!(response.sources[1].title, "https://example.com/no-title");
		assert_eq!(response.sources[1].snippet, "");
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
		let detail =
			sanitize_error_detail("\n\t  hello\r\n\x00SECRET world\x1b[31m  again \t\n", "SECRET")
				.expect("detail");
		assert_eq!(detail, "hello [redacted] world [31m again");
		assert!(!detail.chars().any(char::is_control));
		assert!(sanitize_error_detail(" \r\n\t\x00", "").is_none());
		let capped =
			sanitize_error_detail(&"a".repeat(MAX_ERROR_BODY_CHARS + 100), "").expect("detail");
		assert_eq!(capped.chars().count(), MAX_ERROR_BODY_CHARS);
	}

	const DDG_FIXTURE: &str = r##"
<div class="result results_links">
  <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.rust-lang.org%2Flearn&amp;rut=abc">Rust &amp; <b>borrow</b> checker</a>
  <a class="result__snippet" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.rust-lang.org%2Flearn">Learn what the borrow checker &lt;guarantees&gt;.</a>
  <a class="result__a" href="https://example.com/direct">Direct &quot;result&quot;</a>
  <a class="result__snippet" href="https://example.com/direct">A direct snippet &#8212; dash.</a>
  <a class="result__a" href="javascript:alert(1)">Bad scheme dropped</a>
</div>
"##;

	#[test]
	fn duckduckgo_antibot_markers_and_http_202_are_explicit_errors() {
		use crate::web_search::is_duckduckgo_antibot_body as antibot;
		assert!(antibot("<div class=\"anomaly-modal__box\">verify</div>"));
		assert!(antibot("<form id=\"challenge-form\" action=\"/anomaly.js\">"));
		assert!(!antibot(DDG_FIXTURE));

		let search = GatewayWebSearch::new("http://127.0.0.1:8299", "").expect("search");
		let error = search.duckduckgo_antibot_error("HTTP 202");
		assert_eq!(error.code, ErrorCode::Unavailable);
		assert!(error.message.contains("anti-bot"), "{}", error.message);
	}

	#[test]
	fn fallback_decision_covers_404_5xx_and_connection_only() {
		for code in [404u16, 500, 502, 503] {
			assert!(
				should_fallback_status(reqwest::StatusCode::from_u16(code).expect("status")),
				"{code}"
			);
		}
		for code in [200u16, 400, 401, 403, 408, 429] {
			assert!(
				!should_fallback_status(reqwest::StatusCode::from_u16(code).expect("status")),
				"{code}"
			);
		}
		assert!(should_fallback_error(&ApiError::new(ErrorCode::Network, "refused")));
		assert!(!should_fallback_error(&ApiError::new(ErrorCode::Timeout, "slow")));
		assert!(!should_fallback_error(&ApiError::new(ErrorCode::AuthRejected, "no")));
		assert!(!should_fallback_error(&ApiError::new(ErrorCode::RateLimited, "no")));
		assert!(!should_fallback_error(&ApiError::cancelled()));
		assert!(!should_fallback_error(&ApiError::new(ErrorCode::Unavailable, "empty")));
	}

	#[test]
	fn duckduckgo_time_range_maps_gateway_vocabulary() {
		assert_eq!(duckduckgo_time_range(Some("day")), Some("d"));
		assert_eq!(duckduckgo_time_range(Some("past week")), Some("w"));
		assert_eq!(duckduckgo_time_range(Some("MONTH")), Some("m"));
		assert_eq!(duckduckgo_time_range(Some("year")), Some("y"));
		assert_eq!(duckduckgo_time_range(Some("anytime")), None);
		assert_eq!(duckduckgo_time_range(None), None);
	}

	#[test]
	fn duckduckgo_parser_unwraps_redirects_decodes_and_caps() {
		let response = parse_duckduckgo_html(DDG_FIXTURE, 10).expect("parsed");
		let text = response.text;
		assert!(
			text.contains("[1] Rust & borrow checker\n    https://www.rust-lang.org/learn"),
			"{text}"
		);
		assert!(text.contains("Learn what the borrow checker <guarantees>."), "{text}");
		assert!(text.contains("[2] Direct \"result\"\n    https://example.com/direct"), "{text}");
		assert!(text.contains("A direct snippet — dash."), "{text}");
		assert!(!text.contains("Bad scheme"), "{text}");
		assert!(!text.contains("uddg"), "{text}");
		assert_eq!(response.sources.len(), 2);
		assert_eq!(response.sources[0].title, "Rust & borrow checker");
		assert_eq!(response.sources[0].url, "https://www.rust-lang.org/learn");
		assert_eq!(response.sources[0].snippet, "Learn what the borrow checker <guarantees>.");
		assert_eq!(response.sources[1].url, "https://example.com/direct");
		let capped = parse_duckduckgo_html(DDG_FIXTURE, 1).expect("parsed");
		assert!(!capped.text.contains("[2]"), "{}", capped.text);
		assert_eq!(capped.sources.len(), 1);
		let error = parse_duckduckgo_html("<p>no results</p>", 5).expect_err("no results");
		assert_eq!(error.code, ErrorCode::Unavailable);
	}

	#[test]
	fn duckduckgo_parser_reads_href_regardless_of_attribute_order() {
		let html = r##"
<a class="result__a" data-href="https://decoy.example/wrong" href="https://first.example/x">First</a>
<a href="https://second.example/y" class="result__a">Second</a>
"##;
		let response = parse_duckduckgo_html(html, 10).expect("parsed");
		assert_eq!(response.sources.len(), 2);
		assert_eq!(response.sources[0].url, "https://first.example/x");
		assert_eq!(response.sources[0].title, "First");
		assert_eq!(response.sources[1].url, "https://second.example/y");
		assert_eq!(response.sources[1].title, "Second");
	}

	#[test]
	fn duckduckgo_parser_does_not_steal_next_results_snippet() {
		let html = r##"
<a class="result__a" href="https://first.example/x">First</a>
<a class="result__a" href="https://second.example/y">Second</a>
<a class="result__snippet" href="https://second.example/y">Second snippet</a>
"##;
		let response = parse_duckduckgo_html(html, 10).expect("parsed");
		let text = response.text;
		let first = text.split("[2]").next().expect("first block");
		assert!(!first.contains("Second snippet"), "{text}");
		assert!(text.contains("[2] Second\n    https://second.example/y"), "{text}");
		assert!(text.contains("Second snippet"), "{text}");
		assert_eq!(response.sources.len(), 2);
		assert_eq!(response.sources[1].snippet, "Second snippet");
	}

	#[tokio::test]
	async fn gateway_connection_refused_falls_back_to_duckduckgo() {
		use tokio::io::{AsyncReadExt, AsyncWriteExt};
		// One-shot HTTP server serving the DDG fixture page.
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
			.await
			.expect("bind");
		let port = listener.local_addr().expect("addr").port();
		let fixture = DDG_FIXTURE.to_string();
		let server = tokio::spawn(async move {
			let (mut socket, _) = listener.accept().await.expect("accept");
			let mut buf = vec![0u8; 4096];
			let mut request = String::new();
			loop {
				let n = socket.read(&mut buf).await.expect("read");
				if n == 0 {
					break;
				}
				request.push_str(&String::from_utf8_lossy(&buf[..n]));
				if request.contains("\r\n\r\n") {
					break;
				}
			}
			assert!(request.contains("q=rust"), "ddg query missing: {request}");
			assert!(
				!request.to_ascii_lowercase().contains("authorization"),
				"api key must never reach DuckDuckGo: {request}"
			);
			let response = format!(
				"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: \
				 close\r\n\r\n{}",
				fixture.len(),
				fixture
			);
			socket.write_all(response.as_bytes()).await.expect("write");
		});
		// Gateway port with nothing listening: connection refused.
		let dead = tokio::net::TcpListener::bind("127.0.0.1:0")
			.await
			.expect("bind dead");
		let dead_port = dead.local_addr().expect("addr").port();
		drop(dead);
		let mut search =
			GatewayWebSearch::new(format!("http://127.0.0.1:{dead_port}"), "SECRETKEY").expect("host");
		search.ddg_base_url = format!("http://127.0.0.1:{port}/html/");
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let request = WebSearchRequest { query: "rust".to_string(), limit: 5, recency: None };
		let text = search
			.search(&request, cancel)
			.await
			.expect("fallback result");
		server.await.expect("server task");
		assert!(text.contains("[1] Rust & borrow checker"), "{text}");
		assert!(!text.contains("SECRETKEY"), "key leaked: {text}");
	}

	#[test]
	fn decode_html_entities_leaves_bare_ampersands_unchanged() {
		assert_eq!(decode_html_entities("foo & bar"), "foo & bar");
		assert_eq!(
			decode_html_entities("https://example.com/?a=1&b=2"),
			"https://example.com/?a=1&b=2"
		);
		assert_eq!(decode_html_entities("a &"), "a &");
		assert_eq!(decode_html_entities("AT&T"), "AT&T");
		// Existing decoding intact.
		assert_eq!(decode_html_entities("Fish &amp; Chips"), "Fish & Chips");
		assert_eq!(
			decode_html_entities("&lt;tag&gt; &quot;q&quot; &#8212; &#x2014;"),
			"<tag> \"q\" — —"
		);
		assert_eq!(decode_html_entities("unknown &bogus; entity"), "unknown &bogus; entity");
		assert_eq!(decode_html_entities("a & b &amp; c"), "a & b & c");
	}
}
