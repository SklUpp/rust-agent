use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_str, required_nonempty_str, truncate_head},
	details::{MemoryRetainDetails, to_value},
	domain::{ApiError, Result},
	ports::{MemoryItem, Tool, ToolContext, ToolExecution, is_cancelled},
};

/// `retain` tool: store important facts in long-term memory.
pub struct RetainTool;

impl Tool for RetainTool {
	fn name(&self) -> &str {
		"retain"
	}

	fn description(&self) -> &str {
		"Store facts in long-term memory"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"items": {
					"type": "array",
					"minItems": 1,
					"description": "memories",
					"items": {
						"type": "object",
						"properties": {
							"content": {
								"type": "string",
								"description": "content to remember"
							},
							"context": {
								"type": "string",
								"description": "context"
							}
						},
						"required": ["content"],
						"additionalProperties": false
					}
				}
			},
			"required": ["items"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		let count = args
			.get("items")
			.and_then(Value::as_array)
			.map_or(0, Vec::len);
		format!("retain [{count} item(s)]")
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["items"])?;
		let items = args
			.get("items")
			.and_then(Value::as_array)
			.ok_or_else(|| ApiError::invalid_request("'items' must be a non-empty array"))?;
		if items.is_empty() {
			return Err(ApiError::invalid_request("'items' must contain at least one entry"));
		}
		let mut total = 0usize;
		for (index, item) in items.iter().enumerate() {
			if !item.is_object() {
				return Err(ApiError::invalid_request(format!("items[{index}] must be an object")));
			}
			ensure_only_keys(item, &["content", "context"])?;
			let content = required_nonempty_str(item, "content")?;
			total = total.saturating_add(content.len());
			if let Some(context) = optional_str(item, "context")? {
				total = total.saturating_add(context.len());
			}
		}
		if total > max_text_bytes {
			return Err(ApiError::invalid_request("retained memory text exceeds maximum size"));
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
			// ATT-45 7.3: external content in this session blocks
			// memory writes unless the user opted in
			// (`memory.allow_from_external_content`, live-read into
			// the context by the scheduler).
			if let Some(blocked) = crate::text_safety::external_content_write_block(
				"retain",
				ctx.external_content_tainted,
				ctx.allow_from_external_content,
			) {
				return Err(blocked);
			}
			let items_val = args
				.get("items")
				.and_then(Value::as_array)
				.ok_or_else(|| ApiError::invalid_request("'items' must be a non-empty array"))?;
			let mut items: Vec<MemoryItem> = Vec::with_capacity(items_val.len());
			for item in items_val {
				let content = required_nonempty_str(item, "content")?.trim().to_string();
				let context = optional_str(item, "context")?
					.map(str::trim)
					.filter(|value| !value.is_empty())
					.map(str::to_string);
				items.push(MemoryItem { content, context });
			}
			let cwd = ctx.workspace.root();
			let count = ctx.memory.retain(cwd, &items, ctx.cancel.clone()).await?;
			let noun = if count == 1 { "memory" } else { "memories" };
			let (content, truncated) =
				truncate_head(&format!("{count} {noun} stored."), ctx.limits.max_output_bytes);
			let details = to_value(&MemoryRetainDetails { count: Some(count) });
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}
