use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		ensure_only_keys, optional_bool, optional_str, optional_usize, required_nonempty_str,
		split_path_list,
	},
	details::{GlobDetails, to_value},
	domain::{ApiError, Result},
	ports::{Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled},
};

/// Legacy glob defaults/clamps (crates/pi-agent/src/tools/mod.rs:112-113,
/// :4025-4044): default and maximum result count are both 200.
const DEFAULT_GLOB_LIMIT: usize = 200;
const MAX_GLOB_LIMIT: usize = 200;

/// `glob` tool: file paths matching a glob pattern via the `FileSearch`
/// port (schema/defaults unchanged from the legacy literal).
pub struct GlobTool;

impl Tool for GlobTool {
	fn name(&self) -> &str {
		"glob"
	}

	fn description(&self) -> &str {
		"Find files matching a glob pattern"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"pattern": {"type": "string", "description": "glob pattern to match"},
				"path": {"type": "string", "description": "glob, file, or directory to search; several roots as a semicolon-delimited list (\"src; tests\")"},
				"hidden": {"type": "boolean", "description": "include hidden files (default true)"},
				"gitignore": {"type": "boolean", "description": "respect .gitignore rules (default true)"},
				"limit": {"type": "number", "description": "max results"}
			},
			"required": ["pattern"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn summarize(&self, args: &Value) -> String {
		format!("glob {}", args.get("pattern").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["pattern", "path", "hidden", "gitignore", "limit"])?;
		let _ = required_nonempty_str(args, "pattern")?;
		let _ = optional_str(args, "path")?;
		let _ = optional_bool(args, "hidden")?;
		let _ = optional_bool(args, "gitignore")?;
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
			let max = ctx.limits.max_output_bytes;
			let pattern = required_nonempty_str(&args, "pattern")?;
			let include_hidden = optional_bool(&args, "hidden")?.unwrap_or(true);
			let gitignore = optional_bool(&args, "gitignore")?.unwrap_or(true);
			let limit = optional_usize(&args, "limit")?
				.unwrap_or(DEFAULT_GLOB_LIMIT)
				.clamp(1, MAX_GLOB_LIMIT);
			let mut files: Vec<String> = Vec::new();
			for root in split_path_list(optional_str(&args, "path")?) {
				if files.len() >= limit {
					break;
				}
				// Intentional over-fetch: ask for the global limit plus
				// already-collected paths (at most < 3 * limit after clamping)
				// so overlapping roots (e.g. "src;.") can still fill the budget
				// after duplicates are removed below.
				let found = ctx
					.file_search
					.list_files(
						Some(pattern),
						root.as_deref(),
						include_hidden,
						gitignore,
						limit.saturating_add(files.len()),
						ctx.cancel.clone(),
					)
					.await?;
				for file in found.paths {
					if !files.contains(&file) {
						files.push(file);
					}
				}
			}
			files.truncate(limit);
			let count = files.len();
			let joined = if files.is_empty() {
				"No files found matching pattern".to_string()
			} else {
				files.join("\n")
			};
			let (content, truncated) = crate::output_sink::bound_output(
				&joined,
				&crate::output_sink::OutputLimits::from_budget(max),
				ctx.artifact_store.as_ref(),
				&ctx.session_id,
				ctx.cancel.clone(),
				true,
			)
			.await;
			let details = to_value(&GlobDetails { count: Some(count), limit: Some(limit) });
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn hidden_schema_documents_default_true() {
		let tool = GlobTool;
		let schema = tool.schema();
		assert_eq!(
			schema["properties"]["hidden"]["description"],
			"include hidden files (default true)"
		);
	}

	#[test]
	fn hidden_argument_validation_accepts_omitted_and_bool_only() {
		let tool = GlobTool;
		assert!(
			tool
				.validate(&serde_json::json!({"pattern": "*.rs"}), 1024)
				.is_ok()
		);
		assert!(
			tool
				.validate(&serde_json::json!({"pattern": "*.rs", "hidden": true}), 1024)
				.is_ok()
		);
		assert!(
			tool
				.validate(&serde_json::json!({"pattern": "*.rs", "hidden": false}), 1024)
				.is_ok()
		);
		assert!(
			tool
				.validate(&serde_json::json!({"pattern": "*.rs", "hidden": "yes"}), 1024)
				.is_err()
		);
	}
}
