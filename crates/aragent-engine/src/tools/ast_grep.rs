use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		ensure_only_keys, optional_str, optional_usize, required_nonempty_str, required_str,
		split_path_list, truncate_head,
	},
	domain::{ApiError, Result},
	ports::{Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled},
};

/// `ast_grep` tool: structural search via the `FileSearch` port (plain
/// path adapted from crates/pi-agent/src/tools/ast_grep.rs run_ast_grep;
/// the fixed 50-match window and candidate filtering live in the adapter).
pub struct AstGrepTool;

impl Tool for AstGrepTool {
	fn name(&self) -> &str {
		"ast_grep"
	}

	fn description(&self) -> &str {
		"Search code with AST patterns (structural grep)"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"pat": {"type": "string", "description": "ast pattern"},
				"path": {"type": "string", "description": "file, directory, glob, or local file:// URL to search; pass several as a semicolon-delimited list (\"src; tests\"). Omitted -> searches the workspace root (\".\")"},
				"skip": {"type": "number", "description": "matches to skip"}
			},
			"required": ["pat"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn summarize(&self, args: &Value) -> String {
		format!("ast_grep {}", args.get("pat").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["pat", "path", "skip"])?;
		let _ = required_nonempty_str(args, "pat")?;
		let _ = optional_str(args, "path")?;
		let _ = optional_usize(args, "skip")?;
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
			let pat = required_str(&args, "pat")?.trim().to_string();
			let skip = optional_usize(&args, "skip")?.unwrap_or(0);
			let mut sections: Vec<String> = Vec::new();
			for root in split_path_list(optional_str(&args, "path")?) {
				let text = ctx
					.file_search
					.ast_grep_text(&pat, root.as_deref(), skip, ctx.cancel.clone())
					.await?;
				if text != "No matches found" {
					sections.push(text);
				}
			}
			let text = if sections.is_empty() {
				"No matches found".to_string()
			} else {
				sections.join("\n")
			};
			let (content, truncated) = truncate_head(&text, max);
			Ok(ToolExecution::success(content, truncated))
		})
	}
}
