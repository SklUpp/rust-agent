use std::{collections::HashMap, future::Future, pin::Pin};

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
/// Passage bounds (characters) for the query-less/web_fetch ranker.
const PASSAGE_MIN_CHARS: usize = 200;
const PASSAGE_MAX_CHARS: usize = 2000;
/// Best-scoring passages kept; emitted in document order.
const RANK_TOP_N: usize = 5;
/// Boilerplate tokens penalized by the query-less fallback.
const BOILERPLATE_TOKENS: &[&str] = &[
	"advertisement",
	"cookie",
	"cookies",
	"copyright",
	"login",
	"menu",
	"navigation",
	"newsletter",
	"privacy",
	"signin",
	"subscribe",
	"terms",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Passage {
	start: usize,
	end:   usize,
	text:  String,
	chars: usize,
}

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
		"Fetch one http(s) URL: HTML becomes markdown, text/JSON as-is, capped 4 MiB. Trailing \
		 selector :50, :50-100, :50+150, :50-, :-60, :5-10,20-30, :raw, :raw:N-M; private, loopback, \
		 link-local, metadata addresses rejected; default first 300 lines."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"url": {
					"type": "string",
					"description": "URL to fetch"
				},
				"query": {
					"type": "string",
					"description": "Search query"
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
		ensure_only_keys(args, &["url", "query"])?;
		if let Some(query) = args.get("query")
			&& !query.is_string()
		{
			return Err(ApiError::invalid_request("argument must be a string: query"));
		}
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
			let query = match args.get("query") {
				Some(Value::String(value)) if !value.trim().is_empty() => {
					Some(value.trim().to_string())
				},
				_ => None,
			};
			let request = WebFetchRequest {
				url:    target.url.clone(),
				ranges: target.ranges.clone(),
				raw:    target.raw,
			};
			let response = ctx.web_fetch.fetch(&request, ctx.cancel.clone()).await?;
			// Completed fetch keeps its result even if cancel landed while it ran.
			let (body, line_truncated, notes) =
				render_fetch_body(&response.text, &target, query.as_deref())?;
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
				url: Some(target.url),
				final_url: Some(final_url),
				content_type: Some(content_type),
				status: Some(status),
				raw: Some(target.raw),
				ranges: (!ranges.is_empty()).then_some(ranges),
				truncated: Some(truncated),
				notes,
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

fn render_fetch_body(
	text: &str,
	target: &ParsedFetchTarget,
	query: Option<&str>,
) -> Result<(String, bool, Option<Vec<String>>)> {
	if target.raw || !target.ranges.is_empty() || target.tail.is_some() {
		if target.ranges.is_empty() && target.tail.is_none() {
			let (out, truncated) = preview_lines(text, FETCH_DEFAULT_MAX_LINES);
			return Ok((out, truncated, None));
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
		return Ok((out, false, None));
	}
	let (body, notes) = render_ranked_body(text, query)?;
	Ok((body, false, notes))
}

/// Split a document into line-range passages on blank lines and Markdown
/// headings, merging short blocks and capping at [`PASSAGE_MAX_CHARS`].
fn split_passages(text: &str) -> Vec<Passage> {
	let mut passages = Vec::new();
	let mut start: Option<usize> = None;
	let mut end = 0usize;
	let mut buffer = String::new();
	let mut chars = 0usize;
	let mut prev_blank = true;
	for (index, raw_line) in text.lines().enumerate() {
		let line = raw_line.trim();
		if line.is_empty() {
			prev_blank = true;
			continue;
		}
		let line_chars = line.chars().count();
		let is_heading = line.starts_with('#');
		let boundary = start.is_some()
			&& (is_heading
				|| (prev_blank && chars >= PASSAGE_MIN_CHARS)
				|| chars + line_chars > PASSAGE_MAX_CHARS);
		if boundary {
			push_passage(&mut passages, &mut start, end, &mut buffer, &mut chars);
		}
		if start.is_none() {
			start = Some(index + 1);
		}
		if !buffer.is_empty() {
			buffer.push('\n');
		}
		buffer.push_str(line);
		chars += line_chars;
		end = index + 1;
		prev_blank = false;
	}
	push_passage(&mut passages, &mut start, end, &mut buffer, &mut chars);
	passages
}

fn push_passage(
	passages: &mut Vec<Passage>,
	start: &mut Option<usize>,
	end: usize,
	buffer: &mut String,
	chars: &mut usize,
) {
	if let Some(start_line) = start.take()
		&& !buffer.is_empty()
	{
		passages.push(Passage {
			start: start_line,
			end,
			text: std::mem::take(buffer),
			chars: *chars,
		});
	}
	buffer.clear();
	*chars = 0;
}

/// Pure lexical tokenizer: split on non-word characters, lowercase.
fn tokenize_terms(text: &str) -> Vec<String> {
	text
		.split(|ch: char| !ch.is_alphanumeric() && ch != '_')
		.filter(|token| !token.is_empty())
		.map(str::to_lowercase)
		.collect()
}

/// Total byte span of Markdown `[text](href)` links in `text`.
fn link_chars(text: &str) -> usize {
	let mut total = 0usize;
	let mut rest = text;
	while let Some(start) = rest.find('[') {
		let from_start = &rest[start..];
		if let Some(mid) = from_start.find("](")
			&& let Some(end) = from_start[mid + 2..].find(')')
		{
			let link_len = mid + 2 + end + 1;
			total += link_len;
			rest = &from_start[link_len..];
			continue;
		}
		rest = &rest[start + 1..];
	}
	total
}

fn fallback_passage_score(passage: &Passage) -> f64 {
	let heading_bonus = if passage
		.text
		.lines()
		.any(|line| line.trim_start().starts_with('#'))
	{
		3.0
	} else {
		0.0
	};
	let length_score = (passage.chars as f64 / PASSAGE_MAX_CHARS as f64).min(1.0);
	let short_penalty = if passage.chars < PASSAGE_MIN_CHARS {
		(PASSAGE_MIN_CHARS - passage.chars) as f64 / PASSAGE_MIN_CHARS as f64 * 0.5
	} else {
		0.0
	};
	let chars = passage.chars.max(1) as f64;
	let link_density = (link_chars(&passage.text) as f64 / chars).min(1.0);
	let terms = tokenize_terms(&passage.text);
	let boilerplate_density = if terms.is_empty() {
		0.0
	} else {
		let hits = terms
			.iter()
			.filter(|term| BOILERPLATE_TOKENS.contains(&term.as_str()))
			.count();
		hits as f64 / terms.len() as f64
	};
	heading_bonus + length_score - short_penalty - 2.0 * link_density - 4.0 * boilerplate_density
}

fn bm25_scores(passages: &[Passage], query_terms: &[String]) -> Vec<f64> {
	let docs: Vec<HashMap<String, usize>> = passages
		.iter()
		.map(|passage| {
			let mut tf = HashMap::new();
			for term in tokenize_terms(&passage.text) {
				*tf.entry(term).or_insert(0usize) += 1;
			}
			tf
		})
		.collect();
	let doc_lens: Vec<usize> = docs.iter().map(|tf| tf.values().sum()).collect();
	let total_len: usize = doc_lens.iter().sum();
	let avgdl = if docs.is_empty() {
		0.0
	} else {
		total_len as f64 / docs.len() as f64
	};
	if avgdl <= 0.0 {
		return vec![0.0; passages.len()];
	}
	let doc_count = docs.len() as f64;
	let mut scores = vec![0.0; passages.len()];
	for term in query_terms {
		let doc_freq = docs.iter().filter(|tf| tf.contains_key(term)).count() as f64;
		let idf = (1.0 + (doc_count - doc_freq + 0.5) / (doc_freq + 0.5)).ln();
		for (index, tf_map) in docs.iter().enumerate() {
			let tf = *tf_map.get(term).unwrap_or(&0) as f64;
			if tf == 0.0 {
				continue;
			}
			let dl = doc_lens[index] as f64;
			let norm = 1.0 - 0.75 + 0.75 * dl / avgdl;
			scores[index] += idf * (tf * 2.2) / (tf + 1.2 * norm);
		}
	}
	scores
}

/// Pick up to [`RANK_TOP_N`] passage indices, returned in document order.
fn select_passage_indices(passages: &[Passage], query: Option<&str>) -> Vec<usize> {
	if passages.is_empty() {
		return Vec::new();
	}
	let mut query_terms = query.map(tokenize_terms).unwrap_or_default();
	query_terms.sort();
	query_terms.dedup();
	let bm25 = if query_terms.is_empty() {
		vec![0.0; passages.len()]
	} else {
		bm25_scores(passages, &query_terms)
	};
	let use_bm25 = bm25.iter().any(|score| *score > 0.0);
	let scores = if use_bm25 {
		bm25
	} else {
		passages.iter().map(fallback_passage_score).collect()
	};
	let mut order: Vec<usize> = (0..passages.len())
		.filter(|&index| !use_bm25 || scores[index] > 0.0)
		.collect();
	order.sort_by(|&a, &b| {
		scores[b]
			.partial_cmp(&scores[a])
			.unwrap_or(std::cmp::Ordering::Equal)
			.then_with(|| a.cmp(&b))
	});
	order.truncate(RANK_TOP_N);
	order.sort_unstable();
	order
}

fn render_ranked_body(text: &str, query: Option<&str>) -> Result<(String, Option<Vec<String>>)> {
	let passages = split_passages(text);
	let indices = select_passage_indices(&passages, query);
	if indices.is_empty() {
		return Ok((String::new(), None));
	}
	let ranges = indices
		.iter()
		.map(|&index| {
			let passage = &passages[index];
			LineRange::new(passage.start, Some(passage.end))
		})
		.collect::<Result<Vec<_>>>()?;
	let merged = merge_line_ranges(&ranges)?;
	let sliced = slice_read_ranges(text, &merged)?;
	let (out, _notice) = render_numbered_ranges(&sliced);
	let selectors = merged.iter().map(LineRange::selector).collect::<Vec<_>>();
	let notes = vec![format!("passages: {}", selectors.join(", "))];
	Ok((out, Some(notes)))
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
	async fn raw_preview_caps_at_three_hundred_lines() {
		let body = (1..=400)
			.map(|n| format!("line {n}"))
			.collect::<Vec<_>>()
			.join("\n");
		let fetch = Arc::new(FakeFetch::new(response(&body, "text/plain")));
		let ctx = test_ctx(fetch);
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/big:raw"}))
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
				.validate(&json!({"url": "https://example.com/a", "query": "rust"}), 1024)
				.is_ok()
		);
		assert!(
			tool
				.validate(&json!({"url": "https://example.com/a", "query": 1}), 1024)
				.is_err()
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

	fn long_paragraph(label: &str, terms: &str) -> String {
		format!("{label}: {terms} {}", "filler ".repeat(40))
	}

	#[tokio::test]
	async fn query_ranks_passages_and_preserves_document_order() {
		let body = [
			long_paragraph("p1", "shared alpha"),
			long_paragraph("p2", "beta gamma"),
			long_paragraph("p3", "delta epsilon"),
			long_paragraph("p4", "shared omega"),
		]
		.join("\n\n");
		let fetch = Arc::new(FakeFetch::new(response(&body, "text/plain")));
		let ctx = test_ctx(fetch);
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc", "query": "shared"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		let first = content.find("|p1:").expect("p1 passage missing");
		let last = content.find("|p4:").expect("p4 passage missing");
		assert!(first < last, "passages must stay in document order: {content}");
		assert!(!content.contains("|p2:"), "unmatched passage should not be ranked: {content}");
		assert!(!content.contains("|p3:"), "unmatched passage should not be ranked: {content}");
		assert!(content.contains("1|"), "{content}");
		assert!(content.contains("7|"), "{content}");
		let details = result.details.expect("details");
		assert_eq!(details["notes"], json!(["passages: 1, 7"]));
	}

	#[tokio::test]
	async fn queryless_fallback_deprioritizes_navigation_and_link_blocks() {
		let nav_line = "- [Home](https://example.com/home) | [About](https://example.com/about) \
		                | [Privacy](https://example.com/privacy) | [Terms](https://example.com/terms) \
		                | [Login](https://example.com/login)";
		let nav = [nav_line; 4].join("\n");
		let mut body = vec![nav];
		for index in 0..6 {
			body.push(long_paragraph(&format!("prose{index}"), "content words here"));
		}
		let body = body.join("\n\n");
		let passages = split_passages(&body);
		assert!(passages.len() > RANK_TOP_N, "expected more passages than top-N");
		let nav_index = 0;
		assert!(
			fallback_passage_score(&passages[nav_index]) < fallback_passage_score(&passages[1]),
			"navigation block must score below prose"
		);
		let selected = select_passage_indices(&passages, None);
		assert_eq!(selected.len(), RANK_TOP_N);
		assert!(!selected.contains(&nav_index), "navigation block must be deprioritized");
		let mut sorted = selected.clone();
		sorted.sort_unstable();
		assert_eq!(selected, sorted, "selection must be in document order");
	}

	#[tokio::test]
	async fn line_selectors_and_raw_bypass_ranker() {
		let body = [
			long_paragraph("p1", "shared alpha"),
			long_paragraph("p2", "shared beta"),
			long_paragraph("p3", "gamma"),
		]
		.join("\n\n");
		let fetch = Arc::new(FakeFetch::new(response(&body, "text/plain")));
		let ctx = test_ctx(fetch.clone());
		let selected = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc:2-3", "query": "shared"}))
			.await
			.expect("fetch");
		let content = selected.content.expect("content");
		assert!(content.contains("2|"), "{content}");
		assert!(content.contains("3|"), "{content}");
		assert!(!content.contains("|p1:"), "selector must not be reranked: {content}");
		let details = selected.details.expect("details");
		assert!(details.get("notes").is_none(), "selector path has no ranker notes");

		let raw_fetch = Arc::new(FakeFetch::new(response("raw shared body", "text/plain")));
		let raw_ctx = test_ctx(raw_fetch);
		let raw = WebFetchTool
			.execute(&raw_ctx, json!({"url": "https://example.com/doc:raw", "query": "shared"}))
			.await
			.expect("fetch");
		assert_eq!(raw.content.as_deref(), Some("raw shared body"));
		assert!(raw.details.expect("details").get("notes").is_none());
	}
}
