use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_nonempty_str, truncate_head},
	details::{MemoryRecallDetails, to_value},
	domain::{ApiError, Result},
	ports::{MemoryHit, Tool, ToolContext, ToolExecution, is_cancelled},
};

/// `recall` tool: search memory for relevant prior context.
pub struct RecallTool;

fn format_hits(hits: &[MemoryHit]) -> String {
	if hits.is_empty() {
		return "No relevant memories found.".to_string();
	}
	let mut out = format!(
		"Found {} {}:\n",
		hits.len(),
		if hits.len() == 1 {
			"memory"
		} else {
			"memories"
		}
	);
	for hit in hits {
		out.push_str(&format!("- [{}] [{}] {}\n", hit.id, hit.scope, hit.body.replace('\n', " ")));
		if let Some(context) = &hit.context {
			out.push_str(&format!("  context: {}\n", context.replace('\n', " ")));
		}
	}
	out
}

impl Tool for RecallTool {
	fn name(&self) -> &str {
		"recall"
	}

	fn description(&self) -> &str {
		"Search memory for prior context"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"query": {
					"type": "string",
					"description": "natural language query"
				}
			},
			"required": ["query"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!("recall {}", args.get("query").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["query"])?;
		let query = required_nonempty_str(args, "query")?;
		if query.len() > max_text_bytes {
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
			let query = required_nonempty_str(&args, "query")?.trim();
			let cwd = ctx.workspace.root();
			let limit = ctx.limits.memory_recall_limit.max(1);
			let mut hits = ctx
				.memory
				.recall_with_limit(cwd, query, limit, ctx.cancel.clone())
				.await?;
			hits.truncate(limit);
			let count = hits.len();
			let text = format_hits(&hits);
			let (content, truncated) = truncate_head(&text, ctx.limits.max_output_bytes);
			let details = to_value(&MemoryRecallDetails { count: Some(count) });
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}
