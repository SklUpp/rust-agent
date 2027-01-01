use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		ensure_only_keys, optional_f64, optional_str, optional_usize, required_nonempty_str,
		truncate_head,
	},
	details::{WebSearchDetails, WebSearchSourceDetails, to_value},
	domain::{ApiError, Result},
	ports::{Tool, ToolConcurrency, ToolContext, ToolExecution, WebSearchRequest, is_cancelled},
};

/// Default/max result counts (legacy web_search.rs:53-55 defaults).
const DEFAULT_WEB_SEARCH_LIMIT: usize = 10;
const MAX_WEB_SEARCH_LIMIT: usize = 20;

/// `web_search` tool: one configured gateway via the `WebSearchPort`.
pub struct WebSearchTool;

impl Tool for WebSearchTool {
	fn name(&self) -> &str {
		"web_search"
	}

	fn description(&self) -> &str {
		"Web search beyond the knowledge cutoff; cite primary sources; snippets are no substitute \
		 for the source page."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"query": {"type": "string", "description": "query; site:/after:/inurl:/filetype: supported"},
				"recency": {"type": "string", "enum": ["day", "week", "month", "year"], "description": "publication window"},
				"limit": {"type": "number", "description": "1-20, default 10"},
				"max_tokens": {"type": "number", "description": "accepted; engine caps output"},
				"temperature": {"type": "number", "description": "accepted; ignored"},
				"num_search_results": {"type": "number", "description": "alias for limit"}
			},
			"required": ["query"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn summarize(&self, args: &Value) -> String {
		format!("web_search {}", args.get("query").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &[
			"query",
			"recency",
			"limit",
			"max_tokens",
			"num_search_results",
			"temperature",
		])?;
		let query = required_nonempty_str(args, "query")?;
		if query.len() > max_text_bytes {
			return Err(ApiError::invalid_request("search query exceeds maximum size"));
		}
		if let Some(recency) = optional_str(args, "recency")? {
			if !matches!(recency, "day" | "week" | "month" | "year") {
				return Err(ApiError::invalid_request("recency must be one of day, week, month, year"));
			}
		}
		let _ = optional_usize(args, "limit")?;
		let _ = optional_usize(args, "max_tokens")?;
		let _ = optional_usize(args, "num_search_results")?;
		// `temperature` is accepted for schema parity and ignored.
		let _ = optional_f64(args, "temperature")?;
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
			let query = required_nonempty_str(&args, "query")?.trim().to_string();
			let recency = optional_str(&args, "recency")?.map(str::to_string);
			// OMP schema aliases: `num_search_results` aliases `limit`
			// (explicit `limit` wins); `max_tokens`/`temperature` are
			// accepted for schema parity and ignored by this gateway.
			let _ = optional_usize(&args, "max_tokens")?;
			let _ = optional_f64(&args, "temperature")?;
			let limit = optional_usize(&args, "limit")?
				.or(optional_usize(&args, "num_search_results")?)
				.map(|value| {
					if value == 0 {
						DEFAULT_WEB_SEARCH_LIMIT
					} else {
						value.clamp(1, MAX_WEB_SEARCH_LIMIT)
					}
				})
				.unwrap_or(DEFAULT_WEB_SEARCH_LIMIT);
			let request = WebSearchRequest { query: query.clone(), recency: recency.clone(), limit };
			let response = ctx
				.web_search
				.search_sources(&request, ctx.cancel.clone())
				.await?;
			// External-content hygiene: strip invisible/bidi controls
			// from the gateway text and source fields before they
			// reach the model or the journal (ATT-45 7.3).
			let cleaned = crate::text_safety::strip_external_invisible(&response.text);
			let text: &str = &cleaned;
			// Completed search keeps its real result even if cancel
			// landed while it ran (entry check above stays).
			let (content, truncated) = truncate_head(text, max);
			let sources = if response.sources.is_empty() {
				None
			} else {
				Some(
					response
						.sources
						.into_iter()
						.map(|source| WebSearchSourceDetails {
							title:   Some(crate::text_safety::strip_external_invisible_owned(
								source.title,
							)),
							url:     Some(crate::text_safety::strip_external_invisible_owned(source.url)),
							snippet: Some(crate::text_safety::strip_external_invisible_owned(
								source.snippet,
							)),
						})
						.collect::<Vec<_>>(),
				)
			};
			let details = to_value(&WebSearchDetails {
				query: Some(query),
				backend: Some("gateway".to_string()),
				recency,
				count: sources.as_ref().map(Vec::len),
				sources,
			});
			Ok(ToolExecution::success(content, truncated)
				.with_external_content(true)
				.with_details(Some(details)))
		})
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use serde_json::json;

	use super::*;
	use crate::{
		edit_core::r#virtual::test_support::MemoryWorkspace,
		ports::{
			AstGrepOutput, CancelSignal, FileSearch, GlobOutput, GrepOutput, GrepRequest, ToolLimits,
			WebSearchPort, WebSearchResponse, WebSearchSource,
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

	struct SourcedSearch(Vec<WebSearchSource>);

	#[async_trait::async_trait]
	impl WebSearchPort for SourcedSearch {
		async fn search(&self, _request: &WebSearchRequest, _cancel: CancelSignal) -> Result<String> {
			Ok("formatted text".to_string())
		}

		async fn search_sources(
			&self,
			_request: &WebSearchRequest,
			_cancel: CancelSignal,
		) -> Result<WebSearchResponse> {
			Ok(WebSearchResponse { text: "formatted text".to_string(), sources: self.0.clone() })
		}
	}

	fn test_ctx(web_search: Arc<dyn WebSearchPort>) -> ToolContext<'static> {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		std::mem::forget(_tx);
		let workspace = Arc::new(MemoryWorkspace::new(&[]));
		let mut ctx = ToolContext::new(
			workspace,
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_000_000),
		);
		ctx.web_search = web_search;
		ctx
	}

	#[tokio::test]
	async fn details_include_sources_and_count_when_backend_returns_them() {
		let ctx = test_ctx(Arc::new(SourcedSearch(vec![WebSearchSource {
			title:   "Rust".to_string(),
			url:     "https://rust-lang.org".to_string(),
			snippet: "A language".to_string(),
		}])));
		let result = WebSearchTool
			.execute(&ctx, json!({"query": "rust"}))
			.await
			.expect("search executes");
		assert!(result.ok);
		let details = result.details.expect("details");
		assert_eq!(details["count"], json!(1));
		assert_eq!(details["sources"][0]["title"], json!("Rust"));
		assert_eq!(details["sources"][0]["url"], json!("https://rust-lang.org"));
		assert_eq!(details["sources"][0]["snippet"], json!("A language"));
	}

	#[tokio::test]
	async fn successful_search_is_tainted_and_stripped_of_invisible_controls() {
		struct DirtySearch;
		#[async_trait::async_trait]
		impl WebSearchPort for DirtySearch {
			async fn search(
				&self,
				_request: &WebSearchRequest,
				_cancel: CancelSignal,
			) -> Result<String> {
				Ok("formatted text".to_string())
			}

			async fn search_sources(
				&self,
				_request: &WebSearchRequest,
				_cancel: CancelSignal,
			) -> Result<WebSearchResponse> {
				Ok(WebSearchResponse {
					text:    "hit\u{E0001} one\u{2066} two".to_string(),
					sources: vec![WebSearchSource {
						title:   "T\u{200B}itle".to_string(),
						url:     "https://example.com".to_string(),
						snippet: "snip\u{202E}pet".to_string(),
					}],
				})
			}
		}
		let ctx = test_ctx(Arc::new(DirtySearch));
		let result = WebSearchTool
			.execute(&ctx, json!({"query": "rust"}))
			.await
			.expect("search executes");
		assert!(result.ok);
		assert!(result.external_content, "search output must taint the session");
		let content = result.content.expect("content");
		assert_eq!(content, "hit one two");
		let details = result.details.expect("details");
		assert_eq!(details["sources"][0]["title"], json!("Title"));
		assert_eq!(details["sources"][0]["snippet"], json!("snippet"));
	}

	#[tokio::test]
	async fn details_omit_sources_when_backend_has_none() {
		let ctx = test_ctx(Arc::new(SourcedSearch(Vec::new())));
		let result = WebSearchTool
			.execute(&ctx, json!({"query": "rust"}))
			.await
			.expect("search executes");
		let details = result.details.expect("details");
		assert!(details.get("sources").is_none());
		assert!(details.get("count").is_none());
		assert_eq!(details["query"], json!("rust"));
	}
}
