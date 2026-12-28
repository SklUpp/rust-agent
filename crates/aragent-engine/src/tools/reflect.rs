use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_str, required_nonempty_str, truncate_head},
	domain::{ApiError, Result},
	ports::{Tool, ToolContext, ToolExecution, is_cancelled},
};

/// `reflect` tool: synthesize an answer from long-term memory (the host
/// derives it from bounded recall; no model call).
pub struct ReflectTool;

impl Tool for ReflectTool {
	fn name(&self) -> &str {
		"reflect"
	}

	fn description(&self) -> &str {
		"Synthesize an answer from long-term memory"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"query": {
					"type": "string",
					"description": "question to answer"
				},
				"context": {
					"type": "string",
					"description": "optional context"
				}
			},
			"required": ["query"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!("reflect {}", args.get("query").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["query", "context"])?;
		let query = required_nonempty_str(args, "query")?;
		let mut total = query.len();
		if let Some(context) = optional_str(args, "context")? {
			total = total.saturating_add(context.len());
		}
		if total > max_text_bytes {
			return Err(ApiError::invalid_request("memory query exceeds maximum size"));
		}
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
			let query = required_nonempty_str(&args, "query")?.trim().to_string();
			let context = optional_str(&args, "context")?
				.map(str::trim)
				.filter(|value| !value.is_empty())
				.map(str::to_string);
			let cwd = ctx.workspace.root();
			let text = ctx
				.memory
				.reflect(cwd, &query, context.as_deref(), ctx.cancel.clone())
				.await?;
			let (content, truncated) = truncate_head(&text, ctx.limits.max_output_bytes);
			Ok(ToolExecution::success(content, truncated))
		})
	}
}
