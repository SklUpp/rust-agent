use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_str},
	details::{ThinkDetails, to_value},
	domain::{ApiError, Result},
	ports::{Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled},
};
/// `think` tool: stateless scratchpad (legacy
/// `crates/pi-agent/src/tools/think.rs:51-62` — the result is the
/// opaque legacy marker and the thoughts are never stored).
pub struct ThinkTool;

impl Tool for ThinkTool {
	fn name(&self) -> &str {
		"think"
	}

	fn description(&self) -> &str {
		"private scratchpad; not shown to user"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"thoughts": {
					"type": "string",
					"description": "private scratchpad; not shown to user"
				}
			},
			"required": ["thoughts"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["thoughts"])?;
		let _ = required_str(args, "thoughts")?;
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
			let _ = required_str(&args, "thoughts")?;
			Ok(ToolExecution::success("------".to_string(), false)
				.with_details(Some(to_value(&ThinkDetails { recorded: Some(true) }))))
		})
	}
}
