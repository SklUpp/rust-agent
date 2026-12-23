use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_usize, required_nonempty_str, truncate_head},
	domain::{ApiError, Result},
	ports::{Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled},
};

/// `read` tool: UTF-8 text read inside the workspace (legacy
/// `crates/pi-agent/src/tools/mod.rs` read arm; schema unchanged).
pub struct ReadTool;

impl Tool for ReadTool {
	fn name(&self) -> &str {
		"read"
	}

	fn description(&self) -> &str {
		"Read a UTF-8 text file inside the workspace."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"path": {"type": "string"},
				"offset": {"type": "integer", "minimum": 0},
				"limit": {"type": "integer", "minimum": 1}
			},
			"required": ["path"]
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["path", "offset", "limit"])?;
		let _ = required_nonempty_str(args, "path")?;
		let _ = optional_usize(args, "offset")?;
		let _ = optional_usize(args, "limit")?;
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
			let offset = optional_usize(&args, "offset")?;
			let limit = optional_usize(&args, "limit")?.map(|limit| limit.max(1));
			let text = ctx.workspace.read_text(path, offset, limit).await?;
			let (content, truncated) = truncate_head(&text, ctx.max_output_bytes);
			Ok(ToolExecution::success(content, truncated))
		})
	}
}
