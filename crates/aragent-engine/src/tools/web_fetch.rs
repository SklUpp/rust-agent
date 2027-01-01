use std::{
	collections::HashMap,
	future::Future,
	pin::Pin,
	sync::Arc,
	time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_nonempty_str},
	details::{WebFetchDetails, to_value},
	domain::{ApiError, Result},
	ports::{
		CancelSignal, EmbedKind, EmbeddingPort, LineRange, ReadRangesResult, Tool, ToolConcurrency,
		ToolContext, ToolExecution, WebFetchRequest, is_cancelled, merge_line_ranges,
		parse_line_ranges, slice_read_ranges, wait_cancelled,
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
/// BM25 candidates handed to the Stage-2 embedding rerank.
const RERANK_CANDIDATE_LIMIT: usize = 16;
/// Wall-clock budget for the whole Stage-2 rerank (query + passage
/// embeds), raced against cancellation; on expiry the BM25 order stands.
const RERANK_TIMEOUT: Duration = Duration::from_millis(2500);
/// Soft absolute cosine floor for semantic candidates (noise vectors
/// below it never reach the fusion).
const RERANK_MIN_SEMANTIC_SCORE: f64 = 0.20;
/// Reciprocal-rank-fusion constant (standard `k = 60`).
const RERANK_RRF_K: f64 = 60.0;
/// Character cap for one embedding input (passages are already capped
/// at [`PASSAGE_MAX_CHARS`]; the query is bounded to the same window).
const RERANK_EMBED_INPUT_CHARS: usize = 2000;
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
/// With an explicit `query`, BM25 passage ranking runs first; when the
/// host wired an embedding port, the top candidates are re-ranked by
/// embedding cosine similarity fused via RRF (Stage-2), falling back to
/// the identical BM25 result on any embedding failure, timeout, or
/// cancellation.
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
					"description": "In-page passage ranking query"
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
			// External-content hygiene: strip invisible/bidi controls
			// from the fetched body (and header fields) before the
			// text reaches ranking or the model (ATT-45 7.3).
			let cleaned_text = crate::text_safety::strip_external_invisible(&response.text);
			let cleaned_final_url =
				crate::text_safety::strip_external_invisible(&response.final_url).into_owned();
			let cleaned_content_type =
				crate::text_safety::strip_external_invisible(&response.content_type).into_owned();
			// Completed fetch keeps its result even if cancel landed while it ran.
			let (body, line_truncated, notes) = render_fetch_body(
				&cleaned_text,
				&target,
				query.as_deref(),
				&ctx.embeddings,
				&ctx.cancel,
			)
			.await?;
			let final_url = if cleaned_final_url.trim().is_empty() {
				target.url.clone()
			} else {
				cleaned_final_url
			};
			let content_type = if cleaned_content_type.trim().is_empty() {
				"application/octet-stream".to_string()
			} else {
				cleaned_content_type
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
			Ok(ToolExecution::success(content, truncated)
				.with_external_content(true)
				.with_details(Some(details)))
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
		// Authority port (`https://example.com:8080`) is not a
		// selector: with no path after the authority the trailing
		// digits belong to the URL (same rule as internal_url.rs).
		if candidate.bytes().all(|byte| byte.is_ascii_digit())
			&& remainder
				.split_once("://")
				.is_some_and(|(_, rest)| !rest.contains('/'))
		{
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

async fn render_fetch_body(
	text: &str,
	target: &ParsedFetchTarget,
	query: Option<&str>,
	embeddings: &Arc<dyn EmbeddingPort>,
	cancel: &CancelSignal,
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
	// Ranked excerpts only for an explicit query with BM25 hits;
	// query-less and no-match fetches keep the documented default
	// 300-line preview (ATT-40 Этап 4 fallback).
	let preview = || {
		let (out, truncated) = preview_lines(text, FETCH_DEFAULT_MAX_LINES);
		Ok((out, truncated, None))
	};
	let mut query_terms = query.map(tokenize_terms).unwrap_or_default();
	query_terms.sort();
	query_terms.dedup();
	if query_terms.is_empty() {
		return preview();
	}
	let passages = split_passages(text);
	let scores = bm25_scores(&passages, &query_terms);
	if scores.iter().all(|score| *score <= 0.0) {
		return preview();
	}
	let mut order: Vec<usize> = (0..passages.len())
		.filter(|&index| scores[index] > 0.0)
		.collect();
	order.sort_by(|&a, &b| {
		scores[b]
			.partial_cmp(&scores[a])
			.unwrap_or(std::cmp::Ordering::Equal)
			.then_with(|| a.cmp(&b))
	});
	let candidates: Vec<usize> = order.iter().take(RERANK_CANDIDATE_LIMIT).copied().collect();
	// Stage-2 rerank over the BM25 candidates; any failure (disabled
	// port, embed error, timeout, cancellation, unusable vectors)
	// keeps the identical BM25 top-5 below.
	let mut order = match rerank_candidates(
		query.unwrap_or_default(),
		&passages,
		&candidates,
		embeddings,
		cancel,
	)
	.await
	{
		Some(ranked) => ranked,
		None => order.iter().take(RANK_TOP_N).copied().collect(),
	};
	order.sort_unstable();
	if order.is_empty() {
		return preview();
	}
	let truncated = order.len() < passages.len();
	let ranges = order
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
	Ok((out, truncated, Some(notes)))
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
	let mut in_fence = false;
	for (index, raw_line) in text.lines().enumerate() {
		let line = raw_line.trim();
		// Fenced code lines never form heading/blank boundaries
		// (a `# comment` inside ``` is not a Markdown heading).
		let was_in_fence = in_fence;
		if line.starts_with("```") {
			in_fence = !in_fence;
		}
		if line.is_empty() && !was_in_fence {
			prev_blank = true;
			continue;
		}
		let line_chars = line.chars().count();
		// Single over-cap lines split into char windows for ranking;
		// rendering still emits whole lines (bound_output caps).
		if line_chars > PASSAGE_MAX_CHARS && !was_in_fence {
			push_passage(&mut passages, &mut start, end, &mut buffer, &mut chars);
			for window in char_windows(line, PASSAGE_MAX_CHARS) {
				passages.push(Passage {
					start: index + 1,
					end:   index + 1,
					text:  window.to_string(),
					chars: window.chars().count(),
				});
			}
			prev_blank = false;
			continue;
		}
		let is_heading = !was_in_fence && line.starts_with('#');
		let boundary = !was_in_fence
			&& start.is_some()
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

/// Consecutive `max_chars`-bounded char windows of `text`.
fn char_windows(text: &str, max_chars: usize) -> Vec<&str> {
	let mut windows = Vec::new();
	let mut window_start = 0usize;
	let mut count = 0usize;
	for (byte_index, _) in text.char_indices() {
		if count == max_chars {
			windows.push(&text[window_start..byte_index]);
			window_start = byte_index;
			count = 0;
		}
		count += 1;
	}
	if window_start < text.len() {
		windows.push(&text[window_start..]);
	}
	windows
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

/// Stage-2 rerank: embed the query and the BM25 candidate passages,
/// rank passages by cosine similarity to the query, and fuse the two
/// orders with RRF (`k = 60`). Returns the top [`RANK_TOP_N`] passage
/// indices in rank order (the caller re-sorts into document order), or
/// `None` on any failure — disabled port, embed error, timeout,
/// cancellation, or unusable vectors — so the caller keeps BM25.
async fn rerank_candidates(
	query: &str,
	passages: &[Passage],
	candidates: &[usize],
	embeddings: &Arc<dyn EmbeddingPort>,
	cancel: &CancelSignal,
) -> Option<Vec<usize>> {
	if candidates.is_empty() || embeddings.info().is_none() || is_cancelled(cancel) {
		return None;
	}
	let budget = RERANK_TIMEOUT.min(Duration::from_millis(embeddings.timeout_ms().max(1)));
	let deadline = Instant::now() + budget;
	let query_input: String = query.chars().take(RERANK_EMBED_INPUT_CHARS).collect();
	if query_input.trim().is_empty() {
		return None;
	}
	let query_vectors = embed_bounded(
		embeddings.embed(EmbedKind::Query, std::slice::from_ref(&query_input), cancel.clone()),
		deadline,
		cancel,
	)
	.await?;
	let mut query_iter = query_vectors.into_iter();
	let query_vector = query_iter.next()?;
	if query_iter.next().is_some() || !vector_usable(&query_vector) {
		return None;
	}
	let inputs: Vec<String> = candidates
		.iter()
		.map(|&index| {
			passages[index]
				.text
				.chars()
				.take(RERANK_EMBED_INPUT_CHARS)
				.collect()
		})
		.collect();
	let passage_vectors = embed_bounded(
		embeddings.embed(EmbedKind::Document, &inputs, cancel.clone()),
		deadline,
		cancel,
	)
	.await?;
	if passage_vectors.len() != inputs.len() {
		return None;
	}
	let semantic = semantic_rerank_order(&query_vector, &passage_vectors, candidates);
	Some(rrf_rank_order(candidates, &semantic, RANK_TOP_N))
}

/// One bounded embed call: races the shared rerank deadline and the
/// caller's cancellation signal; any failure collapses to `None`.
async fn embed_bounded(
	future: impl Future<Output = Result<Vec<Vec<f32>>>>,
	deadline: Instant,
	cancel: &CancelSignal,
) -> Option<Vec<Vec<f32>>> {
	if is_cancelled(cancel) {
		return None;
	}
	let remaining = deadline.saturating_duration_since(Instant::now());
	if remaining.is_zero() {
		return None;
	}
	let mut cancel_wait = cancel.clone();
	tokio::pin!(future);
	tokio::select! {
		biased;
		_ = wait_cancelled(&mut cancel_wait) => None,
		result = tokio::time::timeout(remaining, future.as_mut()) => match result {
			Ok(Ok(vectors)) => Some(vectors),
			Ok(Err(_)) | Err(_) => None,
		},
	}
}

/// NaN/zero-norm guard: every component finite and the L2 norm finite
/// and non-zero, for query and passage vectors alike.
fn vector_usable(vector: &[f32]) -> bool {
	if vector.is_empty() {
		return false;
	}
	let mut norm_sq = 0.0f64;
	for &value in vector {
		if !value.is_finite() {
			return false;
		}
		let value = f64::from(value);
		norm_sq += value * value;
	}
	norm_sq.is_finite() && norm_sq > 1e-24
}

/// Cosine similarity between two finite, same-length vectors; `None`
/// for mismatched lengths, non-finite components, or a zero norm.
fn cosine_similarity(a: &[f32], b: &[f32]) -> Option<f64> {
	if a.is_empty() || a.len() != b.len() {
		return None;
	}
	let mut dot = 0.0f64;
	let mut norm_a = 0.0f64;
	let mut norm_b = 0.0f64;
	for (&left, &right) in a.iter().zip(b) {
		if !left.is_finite() || !right.is_finite() {
			return None;
		}
		let (left, right) = (f64::from(left), f64::from(right));
		dot += left * right;
		norm_a += left * left;
		norm_b += right * right;
	}
	let denom = norm_a.sqrt() * norm_b.sqrt();
	if !denom.is_finite() || denom <= 1e-12 {
		return None;
	}
	let score = dot / denom;
	score.is_finite().then_some(score)
}

/// Semantic candidate order: passage indices ranked by cosine
/// similarity (descending, ties by document order), keeping only
/// usable vectors at or above [`RERANK_MIN_SEMANTIC_SCORE`].
fn semantic_rerank_order(query: &[f32], vectors: &[Vec<f32>], candidates: &[usize]) -> Vec<usize> {
	if !vector_usable(query) {
		return Vec::new();
	}
	let mut scored: Vec<(usize, f64)> = Vec::new();
	for (position, &index) in candidates.iter().enumerate() {
		let Some(vector) = vectors.get(position) else {
			continue;
		};
		if !vector_usable(vector) {
			continue;
		}
		let Some(score) = cosine_similarity(query, vector) else {
			continue;
		};
		if score.is_finite() && score >= RERANK_MIN_SEMANTIC_SCORE {
			scored.push((index, score));
		}
	}
	scored.sort_by(|&(left, left_score), &(right, right_score)| {
		right_score
			.partial_cmp(&left_score)
			.unwrap_or(std::cmp::Ordering::Equal)
			.then_with(|| left.cmp(&right))
	});
	scored.into_iter().map(|(index, _)| index).collect()
}

/// Reciprocal-rank fusion (`k = 60`) over the BM25 and semantic ranked
/// passage lists. Scores accumulate `1 / (k + rank + 1)` per list;
/// ties resolve by first appearance (BM25 list first), then the
/// output is truncated to `limit`.
fn rrf_rank_order(bm25: &[usize], semantic: &[usize], limit: usize) -> Vec<usize> {
	if limit == 0 {
		return Vec::new();
	}
	let mut scores: Vec<(usize, f64, usize)> = Vec::new();
	let mut add = |list: &[usize], scores: &mut Vec<(usize, f64, usize)>| {
		for (rank, &index) in list.iter().enumerate() {
			let gain = 1.0 / (RERANK_RRF_K + rank as f64 + 1.0);
			if let Some(entry) = scores.iter_mut().find(|(existing, ..)| *existing == index) {
				entry.1 += gain;
			} else {
				let first_seen = scores.len();
				scores.push((index, gain, first_seen));
			}
		}
	};
	add(bm25, &mut scores);
	add(semantic, &mut scores);
	scores.sort_by(|left, right| {
		right
			.1
			.partial_cmp(&left.1)
			.unwrap_or(std::cmp::Ordering::Equal)
			.then_with(|| left.2.cmp(&right.2))
	});
	scores.truncate(limit);
	scores.into_iter().map(|(index, ..)| index).collect()
}

#[cfg(test)]
mod tests {
	use std::sync::{Arc, Mutex};

	use serde_json::json;

	use super::*;
	use crate::{
		domain::ErrorCode,
		edit_core::r#virtual::test_support::MemoryWorkspace,
		ports::{
			AstGrepOutput, CancelSignal, EmbedKind, EmbeddingInfo, EmbeddingPort, FileSearch,
			GlobOutput, GrepOutput, GrepRequest, ToolLimits, WebFetchPort, WebFetchResponse,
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

	fn test_ctx_with(
		fetch: Arc<dyn WebFetchPort>,
		embeddings: Arc<dyn EmbeddingPort>,
	) -> ToolContext<'static> {
		let mut ctx = test_ctx(fetch);
		ctx.embeddings = embeddings;
		ctx
	}

	fn test_ctx_with_cancel(
		fetch: Arc<dyn WebFetchPort>,
		embeddings: Arc<dyn EmbeddingPort>,
	) -> (ToolContext<'static>, tokio::sync::watch::Sender<bool>) {
		let (tx, rx) = tokio::sync::watch::channel(false);
		let workspace = Arc::new(MemoryWorkspace::new(&[]));
		let mut ctx = ToolContext::new(
			workspace,
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(256 * 1024, 1_000_000),
		);
		ctx.web_fetch = fetch;
		ctx.embeddings = embeddings;
		(ctx, tx)
	}

	fn response(text: &str, content_type: &str) -> WebFetchResponse {
		WebFetchResponse {
			text:         text.to_string(),
			final_url:    "https://example.com/final".to_string(),
			content_type: content_type.to_string(),
			status:       200,
		}
	}

	#[derive(Debug, Clone, Copy, PartialEq, Eq)]
	enum FakeEmbedMode {
		Keyword,
		KeywordNan,
		Error,
		Slow,
	}

	struct FakeEmbeddings {
		mode:             FakeEmbedMode,
		disabled:         bool,
		timeout_ms_value: u64,
		calls:            Mutex<Vec<(EmbedKind, usize)>>,
	}

	impl FakeEmbeddings {
		fn new(mode: FakeEmbedMode) -> Arc<Self> {
			Arc::new(Self {
				mode,
				disabled: false,
				timeout_ms_value: 10_000,
				calls: Mutex::new(Vec::new()),
			})
		}

		fn disabled() -> Arc<Self> {
			Arc::new(Self {
				mode:             FakeEmbedMode::Keyword,
				disabled:         true,
				timeout_ms_value: 10_000,
				calls:            Mutex::new(Vec::new()),
			})
		}

		fn slow(timeout_ms_value: u64) -> Arc<Self> {
			Arc::new(Self {
				mode: FakeEmbedMode::Slow,
				disabled: false,
				timeout_ms_value,
				calls: Mutex::new(Vec::new()),
			})
		}

		fn call_log(&self) -> Vec<(EmbedKind, usize)> {
			self.calls.lock().expect("lock").clone()
		}
	}

	/// Query `shared` embeds as `[1, 0]`; only passage `p6` is
	/// semantically close (or NaN in `KeywordNan` mode); every other
	/// passage is orthogonal noise.
	fn fake_vector(text: &str, nan_p6: bool) -> Vec<f32> {
		if text.trim() == "shared" {
			vec![1.0, 0.0]
		} else if text.starts_with("p6:") {
			if nan_p6 {
				vec![f32::NAN, 0.0]
			} else {
				vec![0.9, 0.435_89]
			}
		} else {
			vec![0.0, 1.0]
		}
	}

	#[async_trait::async_trait]
	impl EmbeddingPort for FakeEmbeddings {
		fn info(&self) -> Option<EmbeddingInfo> {
			(!self.disabled)
				.then(|| EmbeddingInfo { model: "fake-rerank-model".to_string(), dim: 2 })
		}

		fn timeout_ms(&self) -> u64 {
			self.timeout_ms_value
		}

		async fn embed(
			&self,
			kind: EmbedKind,
			inputs: &[String],
			_cancel: CancelSignal,
		) -> Result<Vec<Vec<f32>>> {
			self.calls.lock().expect("lock").push((kind, inputs.len()));
			match self.mode {
				FakeEmbedMode::Error => {
					Err(ApiError::new(ErrorCode::Unavailable, "embeddings unavailable"))
				},
				FakeEmbedMode::Slow => {
					tokio::time::sleep(Duration::from_secs(60)).await;
					Ok(inputs.iter().map(|_| vec![1.0, 0.0]).collect())
				},
				FakeEmbedMode::Keyword | FakeEmbedMode::KeywordNan => {
					let nan_p6 = self.mode == FakeEmbedMode::KeywordNan;
					Ok(inputs
						.iter()
						.map(|text| fake_vector(text, nan_p6))
						.collect())
				},
			}
		}
	}

	/// Eight passages whose BM25 order for `shared` is p1..p8 (`p1` has
	/// the most occurrences): BM25 top-5 is p1..p5, so a semantic win
	/// for p6 must visibly displace p5.
	fn ranked_body() -> String {
		(1..=8)
			.map(|n| long_paragraph(&format!("p{n}"), &"shared ".repeat(9 - n)))
			.collect::<Vec<_>>()
			.join("\n\n")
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

		// ...nor when no path follows the authority at all.
		let parsed = one("https://example.com:8080");
		assert_eq!(parsed.url, "https://example.com:8080");
		assert!(parsed.ranges.is_empty());
		let parsed = one("https://[::1]:8080");
		assert_eq!(parsed.url, "https://[::1]:8080");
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

	#[tokio::test]
	async fn successful_fetch_is_tainted_and_stripped_of_invisible_controls() {
		let dirty = "clean \u{E0041}text\u{200B} more\u{202E} end";
		let fetch = Arc::new(FakeFetch::new(response(dirty, "text/plain")));
		let ctx = test_ctx(fetch);
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/page"}))
			.await
			.expect("fetch");
		assert!(result.ok);
		assert!(result.external_content, "fetch output must taint the session");
		let content = result.content.expect("content");
		assert!(content.contains("clean text more end"), "controls stripped: {content}");
		assert!(!content.contains('\u{E0041}'));
		assert!(!content.contains('\u{200B}'));
		assert!(!content.contains('\u{202E}'));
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
	async fn queryless_fetch_uses_documented_preview() {
		// ATT-40 Этап 4: no query -> first-300-lines preview keeps the
		// document start (no ranking, no passages notes).
		let body = (0..6)
			.map(|index| long_paragraph(&format!("prose{index}"), "content words here"))
			.collect::<Vec<_>>()
			.join("\n\n");
		let fetch = Arc::new(FakeFetch::new(response(&body, "text/plain")));
		let ctx = test_ctx(fetch);
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		assert!(content.contains("prose0:"), "preview keeps document start: {content}");
		assert!(content.contains("prose5:"), "short doc previews whole: {content}");
		assert!(
			result.details.expect("details").get("notes").is_none(),
			"preview path has no ranker notes"
		);
	}

	#[tokio::test]
	async fn query_no_match_falls_back_to_preview() {
		let body = long_paragraph("p1", "alpha beta");
		let fetch = Arc::new(FakeFetch::new(response(&body, "text/plain")));
		let ctx = test_ctx(fetch);
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc", "query": "zzznomatch"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		assert!(content.contains("p1:"), "no-match falls back to preview: {content}");
		assert!(result.details.expect("details").get("notes").is_none());
	}

	#[tokio::test]
	async fn ranked_fetch_reports_truncation_when_passages_dropped() {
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
		assert!(result.truncated, "dropped passages must report truncation");
	}

	#[test]
	fn long_single_line_splits_into_capped_windows() {
		let line = "word ".repeat(900);
		let passages = split_passages(&line);
		assert!(passages.len() >= 3, "expected windows, got {}", passages.len());
		assert!(
			passages
				.iter()
				.all(|passage| passage.chars <= PASSAGE_MAX_CHARS),
			"every window within cap"
		);
	}

	#[test]
	fn fenced_code_lines_do_not_split_passages() {
		let text = "intro words here\n\n```\n# not a heading\ncode();\n```\n\noutro words here";
		let passages = split_passages(text);
		assert_eq!(passages.len(), 1, "fenced # must not fragment: {passages:?}");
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

	#[tokio::test]
	async fn rerank_surfaces_semantic_passage_and_keeps_document_order() {
		let fake = FakeEmbeddings::new(FakeEmbedMode::Keyword);
		let fetch = Arc::new(FakeFetch::new(response(&ranked_body(), "text/plain")));
		let ctx = test_ctx_with(fetch, fake.clone());
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc", "query": "shared"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		// BM25 top-5 is p1..p5; the semantic winner p6 displaces p5.
		assert!(content.contains("|p6:"), "semantic winner missing: {content}");
		assert!(!content.contains("|p5:"), "BM25 fifth passage must drop out: {content}");
		let positions: Vec<usize> = ["|p1:", "|p2:", "|p3:", "|p4:", "|p6:"]
			.iter()
			.map(|label| content.find(label).expect("passage present"))
			.collect();
		assert!(
			positions.windows(2).all(|pair| pair[0] < pair[1]),
			"passages must stay in document order: {content}"
		);
		let details = result.details.expect("details");
		assert_eq!(details["notes"], json!(["passages: 1, 3, 5, 7, 11"]));
		assert_eq!(fake.call_log(), vec![(EmbedKind::Query, 1), (EmbedKind::Document, 8)]);
	}

	#[tokio::test]
	async fn rerank_timeout_falls_back_to_bm25() {
		let fake = FakeEmbeddings::slow(50);
		let fetch = Arc::new(FakeFetch::new(response(&ranked_body(), "text/plain")));
		let ctx = test_ctx_with(fetch, fake.clone());
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc", "query": "shared"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		assert!(content.contains("|p5:"), "BM25 fallback keeps top-5: {content}");
		assert!(!content.contains("|p6:"), "timed-out rerank must not surface p6: {content}");
		assert_eq!(fake.call_log(), vec![(EmbedKind::Query, 1)]);
	}

	#[tokio::test]
	async fn rerank_error_falls_back_to_bm25() {
		let fake = FakeEmbeddings::new(FakeEmbedMode::Error);
		let fetch = Arc::new(FakeFetch::new(response(&ranked_body(), "text/plain")));
		let ctx = test_ctx_with(fetch, fake.clone());
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc", "query": "shared"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		assert!(content.contains("|p5:"), "BM25 fallback keeps top-5: {content}");
		assert!(!content.contains("|p6:"), "failed rerank must not surface p6: {content}");
		assert_eq!(fake.call_log(), vec![(EmbedKind::Query, 1)]);
		let details = result.details.expect("details");
		assert_eq!(details["notes"], json!(["passages: 1, 3, 5, 7, 9"]));
	}

	#[tokio::test]
	async fn rerank_cancellation_falls_back_to_bm25() {
		let fake = FakeEmbeddings::new(FakeEmbedMode::Slow);
		let fetch = Arc::new(FakeFetch::new(response(&ranked_body(), "text/plain")));
		let (ctx, tx) = test_ctx_with_cancel(fetch, fake.clone());
		let handle = tokio::spawn(async move {
			WebFetchTool
				.execute(&ctx, json!({"url": "https://example.com/doc", "query": "shared"}))
				.await
		});
		for _ in 0..10_000 {
			if !fake.calls.lock().expect("lock").is_empty() {
				break;
			}
			tokio::task::yield_now().await;
		}
		assert!(!fake.call_log().is_empty(), "rerank embed must have started");
		tx.send(true).expect("cancel");
		let result = handle.await.expect("join").expect("fetch");
		let content = result.content.expect("content");
		assert!(content.contains("|p5:"), "BM25 fallback keeps top-5: {content}");
		assert!(!content.contains("|p6:"), "cancelled rerank must not surface p6: {content}");
	}

	#[tokio::test]
	async fn rerank_disabled_port_and_nan_vector_keep_bm25() {
		let fetch = Arc::new(FakeFetch::new(response(&ranked_body(), "text/plain")));
		let disabled = FakeEmbeddings::disabled();
		let ctx = test_ctx_with(fetch.clone(), disabled.clone());
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc", "query": "shared"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		assert!(content.contains("|p5:"), "disabled port keeps BM25: {content}");
		assert!(!content.contains("|p6:"));
		assert!(disabled.call_log().is_empty(), "no embed call when disabled");

		let nan_fake = FakeEmbeddings::new(FakeEmbedMode::KeywordNan);
		let ctx = test_ctx_with(fetch, nan_fake.clone());
		let result = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc", "query": "shared"}))
			.await
			.expect("fetch");
		let content = result.content.expect("content");
		assert!(content.contains("|p5:"), "NaN winner must be guarded out: {content}");
		assert!(!content.contains("|p6:"));
		assert_eq!(nan_fake.call_log(), vec![(EmbedKind::Query, 1), (EmbedKind::Document, 8)]);
	}

	#[tokio::test]
	async fn queryless_and_unmatched_fetches_skip_embeddings() {
		let fake = FakeEmbeddings::new(FakeEmbedMode::Keyword);
		let fetch = Arc::new(FakeFetch::new(response(&ranked_body(), "text/plain")));
		let ctx = test_ctx_with(fetch, fake.clone());
		let queryless = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc"}))
			.await
			.expect("fetch");
		let content = queryless.content.expect("content");
		assert!(content.contains("p8:"), "queryless preview keeps document start: {content}");
		assert!(queryless.details.expect("details").get("notes").is_none());
		let unmatched = WebFetchTool
			.execute(&ctx, json!({"url": "https://example.com/doc", "query": "zzznomatch"}))
			.await
			.expect("fetch");
		let content = unmatched.content.expect("content");
		assert!(content.contains("p1:"), "no-match preview fallback: {content}");
		assert!(unmatched.details.expect("details").get("notes").is_none());
		assert!(fake.call_log().is_empty(), "no embedding call without query or BM25 hits");
	}

	#[test]
	fn rrf_rank_order_fuses_ranks_deterministically() {
		// 0: 1/61 + 1/62, 2: 1/63 + 1/61, 1: 1/62 → [0, 2, 1].
		assert_eq!(rrf_rank_order(&[0, 1, 2], &[2, 0], 3), vec![0, 2, 1]);
		assert_eq!(rrf_rank_order(&[0, 1, 2], &[2, 0], 2), vec![0, 2]);
		// Equal gains resolve by first appearance (BM25 list first).
		assert_eq!(rrf_rank_order(&[5], &[9], 2), vec![5, 9]);
		assert!(rrf_rank_order(&[1], &[1], 0).is_empty());
	}

	#[test]
	fn semantic_rerank_order_guards_nan_zero_and_noise() {
		let candidates = vec![0, 1, 2, 3];
		let vectors = vec![vec![f32::NAN, 0.0], vec![0.0, 0.0], vec![0.0, 1.0], vec![0.9, 0.435_89]];
		assert_eq!(semantic_rerank_order(&[1.0, 0.0], &vectors, &candidates), vec![3]);
		assert!(semantic_rerank_order(&[f32::NAN, 1.0], &vectors, &candidates).is_empty());
		assert!(semantic_rerank_order(&[0.0, 0.0], &vectors, &candidates).is_empty());
	}
}
