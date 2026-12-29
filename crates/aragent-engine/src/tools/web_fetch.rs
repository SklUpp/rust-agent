use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_nonempty_str},
	details::{WebFetchDetails, to_value},
	domain::{ApiError, Result},
	ports::{
		LineRange, ReadRangesResult, Tool, ToolConcurrency, ToolContext, ToolExecution,
		WebFetchRequest, is_cancelled, merge_line_ranges, parse_line_ranges, slice_read_ranges,
	},
};

/// Default preview line budget (OMP TS `FETCH_DEFAULT_MAX_LINES`).
const FETCH_DEFAULT_MAX_LINES: usize = 300;
/// Selector tokens peeled from one URL (`:raw`, range/tail, ...).
const MAX_SELECTOR_TOKENS: usize = 4;

/// Parsed `web_fetch` target: selector-free http(s) URL plus the read-style
/// line selector peeled off its right edge.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedFetchTarget {
	url:    String,
	ranges: Vec<LineRange>,
	tail:   Option<usize>,
	raw:    bool,
}

/// `web_fetch` tool: fetches one http(s) URL through the `WebFetchPort`,
/// converts HTML to markdown in the host adapter, then applies read-style
/// URL line selectors (`:N`, `:N-M`, `:N+K`, `:N-`, `:-N`, comma lists,
/// `:raw`, `:raw:N-M`) and the 300-line default preview in the engine.
///
/// A trailing `:N` on a bare `host:N` is a selector (same contract as the
/// OMP URL read target); write an explicit path (`host/:N`) for a selector
/// and `host:port/` when a numeric port would otherwise be ambiguous.
pub struct WebFetchTool;

impl Tool for WebFetchTool {
	fn name(&self) -> &str {
		"web_fetch"
	}

	fn description(&self) -> &str {
		"Fetch one http(s) URL and return its content: HTML becomes markdown, plain text/JSON is \
		 returned as-is, capped at 4 MiB. Append a read-style URL selector for line ranges (:50, \
		 :50-100, :50+150, :50-, :-60, :5-10,20-30), :raw for the unconverted body, or :raw:N-M for \
		 a raw range. Private, loopback, link-local and metadata addresses are rejected. Default \
		 view is the first 300 lines."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"url": {
					"type": "string",
					"description": "http(s) URL, optionally with a trailing line selector (:N, :N-M, :N+K, :N-, :-N, comma list, :raw, :raw:N-M)"
				}
			},
			"required": ["url"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn summarize(&self, args: &Value) -> String {
		format!("web_fetch {}", args.get("url").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["url"])?;
		let raw = required_nonempty_str(args, "url")?;
		if raw.len() > max_text_bytes {
			return Err(ApiError::invalid_request("web_fetch url exceeds maximum size"));
		}
		let _ = parse_fetch_target(raw)?;
		Ok(())
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			if is_cancelled(&ctx.cancel) {
				return Err(ApiError::cancelled());
			}
			let max = ctx.limits.max_output_bytes;
			let raw_url = required_nonempty_str(&args, "url")?;
			let target = parse_fetch_target(raw_url)?;
			let request = WebFetchRequest {
				url:    target.url.clone(),
				ranges: target.ranges.clone(),
				raw:    target.raw,
			};
			let response = ctx.web_fetch.fetch(&request, ctx.cancel.clone()).await?;
			// Completed fetch keeps its result even if cancel landed while it ran.
			let (body, line_truncated) = render_fetch_body(&response.text, &target)?;
			let final_url = if response.final_url.trim().is_empty() {
				target.url.clone()
			} else {
				response.final_url.clone()
			};
			let content_type = if response.content_type.trim().is_empty() {
				"application/octet-stream".to_string()
			} else {
				response.content_type.clone()
			};
			let status = if response.status == 0 {
				200
			} else {
				response.status
			};
			let output = if target.raw && !body.is_empty() {
				body
			} else {
				format!(
					"URL: {final_url}\nContent-Type: {content_type}\nStatus: {status}\n---\n\n{body}"
				)
			};
			let (content, byte_truncated) = crate::output_sink::bound_output(
				&output,
				&crate::output_sink::OutputLimits::from_budget(max),
				ctx.artifact_store.as_ref(),
				&ctx.session_id,
				ctx.cancel.clone(),
				true,
			)
			.await;
			let truncated = line_truncated || byte_truncated;
			let mut ranges: Vec<String> = target.ranges.iter().map(LineRange::selector).collect();
			if let Some(count) = target.tail {
				ranges.push(format!("-{count}"));
			}
			let details = to_value(&WebFetchDetails {
				url:          Some(target.url),
				final_url:    Some(final_url),
				content_type: Some(content_type),
				status:       Some(status),
				raw:          Some(target.raw),
				ranges:       (!ranges.is_empty()).then_some(ranges),
				truncated:    Some(truncated),
				notes:        None,
			});
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}

fn is_http_url(value: &str) -> bool {
	let Some((scheme, rest)) = value.split_once("://") else {
		return false;
	};
	if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
		return false;
	}
	if rest.is_empty() || rest.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
		return false;
	}
	let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
	!authority.is_empty()
}

enum SelectorToken {
	Raw,
	Tail(usize),
	Ranges(Vec<LineRange>),
}

fn classify_selector_token(token: &str) -> Result<Option<SelectorToken>> {
	if token.eq_ignore_ascii_case("raw") {
		return Ok(Some(SelectorToken::Raw));
	}
	if let Some(rest) = token.strip_prefix('-') {
		if !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()) {
			let count = rest
				.parse::<usize>()
				.map_err(|_| ApiError::invalid_request("URL selector tail count is out of range"))?;
			if count == 0 {
				return Err(ApiError::invalid_request(
					"URL selector tail count must be at least 1 (e.g. :-60)",
				));
			}
			return Ok(Some(SelectorToken::Tail(count)));
		}
	}
	Ok(parse_line_ranges(token)?.map(SelectorToken::Ranges))
}

fn parse_fetch_target(raw: &str) -> Result<ParsedFetchTarget> {
	let trimmed = raw.trim();
	if trimmed.is_empty() {
		return Err(ApiError::invalid_request("web_fetch url must not be empty"));
	}
	let mut base = trimmed.to_string();
	let mut ranges: Vec<LineRange> = Vec::new();
	let mut range_groups = 0usize;
	let mut tail = None;
	let mut raw_flag = false;
	for _ in 0..MAX_SELECTOR_TOKENS {
		let Some(colon) = base.rfind(':') else {
			break;
		};
		let candidate = &base[colon + 1..];
		let remainder = &base[..colon];
		if candidate.is_empty() || !is_http_url(remainder) {
			break;
		}
		let Some(token) = classify_selector_token(candidate)? else {
			break;
		};
		match token {
			SelectorToken::Raw => {
				if raw_flag {
					return Err(ApiError::invalid_request("URL selector repeats :raw"));
				}
				raw_flag = true;
			},
			SelectorToken::Tail(count) => {
				if tail.replace(count).is_some() {
					return Err(ApiError::invalid_request("URL selector has multiple tail counts"));
				}
			},
			SelectorToken::Ranges(parsed) => {
				range_groups += 1;
				if range_groups > 1 {
					return Err(ApiError::invalid_request(
						"URL selector has multiple range groups; combine them with commas (e.g. \
						 :5-10,20-30)",
					));
				}
				ranges = parsed;
			},
		}
		base = remainder.to_string();
	}
	if !is_http_url(&base) {
		return Err(ApiError::invalid_request("web_fetch URL must be an http(s) URL with a host"));
	}
	Ok(ParsedFetchTarget { url: base, ranges, tail, raw: raw_flag })
}

/// First `max_lines` lines with a truncation footer when the body is longer.
fn preview_lines(text: &str, max_lines: usize) -> (String, bool) {
	let mut lines = text.lines();
	let mut out = String::new();
	let mut shown = 0usize;
	for line in lines.by_ref() {
		if shown >= max_lines {
			break;
		}
		if shown > 0 {
			out.push('\n');
		}
		out.push_str(line);
		shown += 1;
	}
	let truncated = lines.next().is_some();
	if truncated {
		out.push_str(&format!("\n… [truncated: showing first {max_lines} lines]"));
	}
	(out, truncated)
}

fn render_numbered_ranges(result: &ReadRangesResult) -> (String, Option<String>) {
	let mut lines: Vec<String> = Vec::new();
	let mut notices: Vec<String> = Vec::new();
	for slice in &result.slices {
		let range = slice.range;
		if range.start > result.total_lines {
			notices.push(format!(
				"[Range {range} is beyond end of document ({} lines total); skipped]",
				result.total_lines
			));
			continue;
		}
		if slice.content.is_empty() {
			continue;
		}
		for (index, segment) in slice.content.split_inclusive('\n').enumerate() {
			let line = segment.strip_suffix('\n').unwrap_or(segment);
			let line = line.strip_suffix('\r').unwrap_or(line);
			let number = range.start + index;
			lines.push(format!("{number}|{line}"));
		}
	}
	let notice = (!notices.is_empty()).then(|| notices.join("\n"));
	(lines.join("\n"), notice)
}

fn render_fetch_body(text: &str, target: &ParsedFetchTarget) -> Result<(String, bool)> {
	if target.ranges.is_empty() && target.tail.is_none() {
		return Ok(preview_lines(text, FETCH_DEFAULT_MAX_LINES));
	}
	let mut ranges = target.ranges.clone();
	if let Some(count) = target.tail {
		let total_lines = text.split_inclusive('\n').count();
		let start = total_lines.saturating_sub(count).saturating_add(1).max(1);
		let end = total_lines.max(start);
		ranges.push(LineRange::new(start, Some(end))?);
	}
	let merged = merge_line_ranges(&ranges)?;
	let sliced = slice_read_ranges(text, &merged)?;
	let (mut out, notice) = render_numbered_ranges(&sliced);
	if let Some(notice) = notice {
		if !out.is_empty() {
			out.push('\n');
		}
		out.push_str(&notice);
	}
	Ok((out, false))
}

#[cfg(test)]
mod tests {
	use std::sync::{Arc, Mutex};

	use serde_json::json;

	use super::*;
	use crate::{
		edit_core::r#virtual::test_support::MemoryWorkspace,
		ports::{
			AstGrepOutput, CancelSignal, FileSearch, GlobOutput, GrepOutput, GrepRequest, ToolLimits,
			WebFetchPort, WebFetchResponse,
		},
	};

	struct FakeFileSearch;

	#[async_trait::async_trait]
	impl FileSearch for FakeFileSearch {
		async fn list_files(
			&self,
			_pattern: Option<&str>,
			_sub_path: Option<&str>,
			_hidden: bool,
			_gitignore: bool,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<GlobOutput> {
			Ok(GlobOutput::default())
		}

		async fn grep_text(
			&self,
			_request: &GrepRequest,
			_cancel: CancelSignal,
		) -> Result<GrepOutput> {
			Ok(GrepOutput::default())
		}

		async fn ast_grep_text(
			&self,
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<AstGrepOutput> {
			Ok(AstGrepOutput::default())
		}
	}

	struct FakeFetch {
		response: WebFetchResponse,
		seen:     Mutex<Vec<(String, bool, usize)>>,
	}

	#[async_trait::async_trait]
	impl WebFetchPort for FakeFetch {
		async fn fetch(
			&self,
			request: &WebFetchRequest,
			_cancel: CancelSignal,
		) -> Result<WebFetchResponse> {
			self.seen.lock().expect("lock").push((
				request.url.clone(),
				request.raw,
				request.ranges.len(),
			));
			Ok(self.response.clone())
		}
	}

	impl FakeFetch {
		fn new(response: WebFetchResponse) -> Self {
			Self { response, seen: Mutex::new(Vec::new()) }
		}
	}

	fn test_ctx(fetch: Arc<dyn WebFetchPort>) -> ToolContext<'static> {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		std::mem::forget(_tx);
		let workspace = Arc::new(MemoryWorkspace::new(&[]));
		let mut ctx = ToolContext::new(
			workspace,
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(256 * 1024, 1_000_000),
		);
		ctx.web_fetch = fetch;
		ctx
	}

	fn response(text: &str, content_type: &str) -> WebFetchResponse {
		WebFetchResponse {
			text:         text.to_string(),
			final_url:    "https://example.com/final".to_string(),
			content_type: content_type.to_string(),
			status:       200,
		}
	}

	#[test]
	fn parses_url_line_selectors_and_raw_compounds() {
		let one = |raw: &str| parse_fetch_target(raw).expect("parse");
		let parsed = one("https://example.com/a:50");
		assert_eq!(parsed.url, "https://example.com/a");
		assert_eq!(parsed.ranges, vec![LineRange { start: 50, end: Some(50) }]);
		assert!(!parsed.raw);
		assert_eq!(parsed.tail, None);

		let parsed = one("https://example.com/a:50-100");
		assert_eq!(parsed.ranges, vec![LineRange { start: 50, end: Some(100) }]);
		let parsed = one("https://example.com/a:50+150");
		assert_eq!(parsed.ranges, vec![LineRange { start: 50, end: Some(199) }]);
		let parsed = one("https://example.com/a:50-");
		assert_eq!(parsed.ranges, vec![LineRange { start: 50, end: None }]);

		let parsed = one("https://example.com/a:-60");
		assert_eq!(parsed.url, "https://example.com/a");
		assert_eq!(parsed.tail, Some(60));
		assert!(parsed.ranges.is_empty());

		let parsed = one("https://example.com/a:raw");
		assert_eq!(parsed.url, "https://example.com/a");
		assert!(parsed.raw);
		assert!(parsed.ranges.is_empty());

		let parsed = one("https://example.com/a:raw:50-100");
		assert_eq!(parsed.url, "https://example.com/a");
		assert!(parsed.raw);
		assert_eq!(parsed.ranges, vec![LineRange { start: 50, end: Some(100) }]);

		let parsed = one("https://example.com/a:50-100:raw");
		assert_eq!(parsed.url, "https://example.com/a");
		assert!(parsed.raw);
		assert_eq!(parsed.ranges, vec![LineRange { start: 50, end: Some(100) }]);

		let parsed = one("https://example.com/a:5-10,20-30");
		assert_eq!(parsed.ranges, vec![LineRange { start: 5, end: Some(10) }, LineRange {
			start: 20,
			end:   Some(30),
		}]);

		// Authority port is not a selector when a path follows it.
		let parsed = one("https://example.com:8080/a");
		assert_eq!(parsed.url, "https://example.com:8080/a");
		assert!(parsed.ranges.is_empty());
	}

	#[test]
	fn rejects_non_http_urls_and_bad_selectors() {
		for bad in [
			"ftp://example.com/a",
			"file:///etc/passwd",
			"example.com/a",
			"https://",
			"https://example.com/a:0",
			"https://example.com/a:5-3",
			"https://example.com/a:5-10:20-30",
			"https://example.com/a:raw:raw",
		] {
			assert!(parse_fetch_target(bad).is_err(), "{bad} must be rejected");
		}
	}

	#[tokio::test]
	async fn slices_requested_ranges_and_reports_typed_details() {
		let fetch = Arc::new(FakeFetch::new(response("l1\nl2\nl3\nl4\nl5\n", "text/markdown")));
		let ctx = test_ctx(fetch.clone());
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc:2-3"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		assert!(content.contains("URL: https://example.com/final"), "{content}");
		assert!(content.contains("Content-Type: text/markdown"), "{content}");
		assert!(content.contains("2|l2"), "{content}");
		assert!(content.contains("3|l3"), "{content}");
		assert!(!content.contains("1|l1"), "{content}");
		assert!(!content.contains("4|l4"), "{content}");
		assert!(!result.truncated);
		let details = result.details.expect("details");
		assert_eq!(details["url"], json!("https://example.com/doc"));
		assert_eq!(details["finalUrl"], json!("https://example.com/final"));
		assert_eq!(details["contentType"], json!("text/markdown"));
		assert_eq!(details["status"], json!(200));
		assert_eq!(details["ranges"], json!(["2-3"]));
		let seen = fetch.seen.lock().expect("lock");
		assert_eq!(seen.len(), 1);
		assert_eq!(seen[0].0, "https://example.com/doc");
		assert!(!seen[0].1);
		assert_eq!(seen[0].2, 1);
	}

	#[tokio::test]
	async fn tail_selector_resolves_against_document_lines() {
		let fetch = Arc::new(FakeFetch::new(response("a\nb\nc\nd\ne\n", "text/plain")));
		let ctx = test_ctx(fetch);
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc:-2"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		assert!(content.contains("4|d"), "{content}");
		assert!(content.contains("5|e"), "{content}");
		assert!(!content.contains("3|c"), "{content}");
		assert_eq!(result.details.expect("details")["ranges"], json!(["-2"]));
	}

	#[tokio::test]
	async fn default_preview_caps_at_three_hundred_lines() {
		let body = (1..=400)
			.map(|n| format!("line {n}"))
			.collect::<Vec<_>>()
			.join("\n");
		let fetch = Arc::new(FakeFetch::new(response(&body, "text/plain")));
		let ctx = test_ctx(fetch);
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/big"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		assert!(content.contains("line 300"), "line 300 missing");
		assert!(!content.contains("line 301"), "preview exceeded 300 lines");
		assert!(content.contains("showing first 300 lines"), "{content}");
		assert!(result.truncated);
		assert_eq!(result.details.expect("details")["truncated"], json!(true));
	}

	#[tokio::test]
	async fn raw_body_skips_header_and_conversion_and_passes_flag() {
		let fetch = Arc::new(FakeFetch::new(response("raw <b>html</b>", "text/html")));
		let ctx = test_ctx(fetch.clone());
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/page:raw"}))
			.await
			.expect("fetch");
		assert_eq!(result.content.as_deref(), Some("raw <b>html</b>"));
		let details = result.details.expect("details");
		assert_eq!(details["raw"], json!(true));
		let seen = fetch.seen.lock().expect("lock");
		assert!(seen[0].1, "raw flag must reach the port");
	}

	#[test]
	fn schema_is_closed_and_validation_rejects_unknown_keys() {
		let tool = WebFetchTool;
		assert_eq!(tool.name(), "web_fetch");
		assert_eq!(tool.schema()["additionalProperties"], json!(false));
		assert!(
			tool
				.validate(&json!({"url": "https://example.com/a:10"}), 1024)
				.is_ok()
		);
		assert!(
			tool
				.validate(&json!({"url": "https://example.com/a", "bogus": 1}), 1024)
				.is_err()
		);
		assert!(tool.validate(&json!({}), 1024).is_err());
		assert!(
			tool
				.validate(&json!({"url": "ftp://example.com/a"}), 1024)
				.is_err()
		);
	}
}
