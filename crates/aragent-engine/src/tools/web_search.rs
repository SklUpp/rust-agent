use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		ensure_only_keys, optional_f64, optional_str, optional_usize, required_nonempty_str,
		truncate_head,
	},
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
		"Web search: current information beyond the knowledge cutoff. Prefer primary sources and \
		 link cited sources in the final response. No tool in this host fetches arbitrary URLs \
		 (`read` reads workspace files only), so do not use search results as a substitute for \
		 opening a known URL."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"query": {"type": "string", "description": "search query; Google-style site:/after:/inurl:/filetype: operators are forwarded to the search backend"},
				"recency": {"type": "string", "enum": ["day", "week", "month", "year"], "description": "restrict results by publication window"},
				"limit": {"type": "number", "description": "maximum number of sources to return (clamped 1-20, default 10)"},
				"max_tokens": {"type": "number", "description": "OMP alias; accepted, output is still bounded by the engine cap"},
				"temperature": {"type": "number", "description": "accepted for schema parity; ignored by this gateway"},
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
			let text = ctx.web_search.search(&request, ctx.cancel.clone()).await?;
			// Completed search keeps its real result even if cancel
			// landed while it ran (entry check above stays).
			let (content, truncated) = truncate_head(&text, max);
			let mut details = json!({"query": query, "backend": "gateway"});
			if let Some(recency) = recency {
				details["recency"] = json!(recency);
			}
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}
