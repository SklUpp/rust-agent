use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_nonempty_str, required_present_str, required_str},
	diff::{details_with_diff, edit_context},
	domain::{ApiError, Result},
	ports::{Tool, ToolContext, ToolExecution, is_cancelled},
};

/// `edit` tool: replace exactly one occurrence of `old` with `new`.
pub struct EditTool;

impl Tool for EditTool {
	fn name(&self) -> &str {
		"edit"
	}

	fn description(&self) -> &str {
		"Replace exactly one occurrence of old text in a file."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"path": {"type": "string"},
				"old": {"type": "string"},
				"new": {"type": "string"}
			},
			"required": ["path", "old", "new"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!("edit {}", args.get("path").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["path", "old", "new"])?;
		let _ = required_nonempty_str(args, "path")?;
		let old = required_present_str(args, "old")?;
		let new = required_str(args, "new")?;
		if old.len() > max_text_bytes || new.len() > max_text_bytes {
			return Err(ApiError::invalid_request("edit text exceeds maximum size"));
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
			let path = required_nonempty_str(&args, "path")?;
			let old = required_present_str(&args, "old")?;
			let new = required_str(&args, "new")?;
			let pre_edit = ctx.workspace.read_text(path, None, None).await?;
			ctx.workspace.edit_text(path, old, new).await?;
			let (edit_context_before, edit_context_after) = edit_context(&pre_edit, old);
			// Numbered diff: prefer the post-edit bytes over an
			// args-synthesized diff; a failed re-read synthesizes the
			// post-edit bytes in memory instead (`edit_text` guarantees
			// exactly one occurrence, so `replacen` reproduces it).
			let post_edit = match ctx.workspace.read_text(path, None, None).await {
				Ok(post_edit) => post_edit,
				Err(_) => pre_edit.replacen(old, new, 1),
			};
			let details = details_with_diff(path, &pre_edit, &post_edit);
			Ok(ToolExecution::success("ok".to_string(), false)
				.with_edit_context(edit_context_before, edit_context_after)
				.with_details(Some(details)))
		})
	}
}
