use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_f64, optional_str, required_nonempty_str, truncate_head},
	details::{MemoryEditDetails, to_value},
	domain::{ApiError, Result},
	ports::{MemoryEditOp, Tool, ToolContext, ToolExecution, is_cancelled},
};

/// `memory_edit` tool: update, forget, or invalidate one memory record.
pub struct MemoryEditTool;

impl Tool for MemoryEditTool {
	fn name(&self) -> &str {
		"memory_edit"
	}

	fn description(&self) -> &str {
		"Update, forget, or invalidate memories"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"op": {
					"type": "string",
					"enum": ["update", "forget", "invalidate"],
					"description": "memory edit operation"
				},
				"id": {
					"type": "string",
					"description": "memory id from recall output"
				},
				"content": {
					"type": "string",
					"description": "replacement content for update"
				},
				"importance": {
					"type": "number",
					"description": "replacement importance for update (0–1)"
				},
				"replacement_id": {
					"type": "string",
					"description": "replacement memory id for invalidate"
				}
			},
			"required": ["op", "id"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!(
			"memory_edit {} {}",
			args.get("op").and_then(Value::as_str).unwrap_or("?"),
			args.get("id").and_then(Value::as_str).unwrap_or("?")
		)
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["op", "id", "content", "importance", "replacement_id"])?;
		let op_raw = args
			.get("op")
			.and_then(Value::as_str)
			.ok_or_else(|| ApiError::invalid_request("missing string argument: op"))?;
		let op = MemoryEditOp::parse(op_raw).ok_or_else(|| {
			ApiError::invalid_request(format!(
				"op must be one of update|forget|invalidate, got '{op_raw}'"
			))
		})?;
		let id = required_nonempty_str(args, "id")?;
		let mut total = id.len();
		let content = optional_str(args, "content")?
			.map(str::trim)
			.filter(|value| !value.is_empty())
			.map(str::to_string);
		if let Some(content) = &content {
			total = total.saturating_add(content.len());
		}
		let importance = optional_f64(args, "importance")?;
		let replacement_id = optional_str(args, "replacement_id")?
			.map(str::trim)
			.filter(|value| !value.is_empty())
			.map(str::to_string);
		if let Some(replacement_id) = &replacement_id {
			total = total.saturating_add(replacement_id.len());
		}
		if total > max_text_bytes {
			return Err(ApiError::invalid_request("memory edit text exceeds maximum size"));
		}
		if op == MemoryEditOp::Update && content.is_none() && importance.is_none() {
			return Err(ApiError::invalid_request(
				"memory_edit update requires content or importance",
			));
		}
		if op == MemoryEditOp::Invalidate && replacement_id.is_none() {
			return Err(ApiError::invalid_request("memory_edit invalidate requires replacement_id"));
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
			let op_raw = args
				.get("op")
				.and_then(Value::as_str)
				.ok_or_else(|| ApiError::invalid_request("missing string argument: op"))?;
			let op = MemoryEditOp::parse(op_raw).ok_or_else(|| {
				ApiError::invalid_request(format!(
					"op must be one of update|forget|invalidate, got '{op_raw}'"
				))
			})?;
			let id = required_nonempty_str(&args, "id")?.trim().to_string();
			let content = optional_str(&args, "content")?
				.map(str::trim)
				.filter(|value| !value.is_empty())
				.map(str::to_string);
			let importance = optional_f64(&args, "importance")?;
			let replacement_id = optional_str(&args, "replacement_id")?
				.map(str::trim)
				.filter(|value| !value.is_empty())
				.map(str::to_string);
			if op == MemoryEditOp::Update && content.is_none() && importance.is_none() {
				return Err(ApiError::invalid_request(
					"memory_edit update requires content or importance",
				));
			}
			let cwd = ctx.workspace.root();
			let text = ctx
				.memory
				.memory_edit(
					cwd,
					op,
					&id,
					content.as_deref(),
					importance,
					replacement_id.as_deref(),
					ctx.cancel.clone(),
				)
				.await?;
			let (content, truncated) = truncate_head(&text, ctx.limits.max_output_bytes);
			let details =
				to_value(&MemoryEditDetails { op: Some(op.as_str().to_string()), id: Some(id) });
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}
