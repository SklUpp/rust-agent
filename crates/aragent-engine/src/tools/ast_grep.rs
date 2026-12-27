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

const DEFAULT_AST_LIMIT: usize = 50;

/// `ast_grep` tool: structural search via the `FileSearch` port (plain
/// path adapted from crates/pi-agent/src/tools/ast_grep.rs run_ast_grep;
/// candidate filtering lives in the adapter). Limit/skip accounting
/// is global across roots in this layer.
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
			let limit = DEFAULT_AST_LIMIT;
			let mut sections: Vec<String> = Vec::new();
			let mut total_matches = 0usize;
			let mut total_returned = 0usize;
			let mut total_files_searched = 0usize;
			let mut all_parse_errors: Vec<String> = Vec::new();
			let mut total_parse_errors = 0usize;
			let mut any_limit_reached = false;
			let mut remaining_skip = skip;
			let mut remaining_limit = limit;
			for root in split_path_list(optional_str(&args, "path")?) {
				if remaining_limit == 0 {
					break;
				}
				let out = ctx
					.file_search
					.ast_grep_text(
						&pat,
						root.as_deref(),
						remaining_skip,
						remaining_limit,
						ctx.cancel.clone(),
					)
					.await?;
				total_matches += out.total_matches;
				total_returned += out.matches_returned;
				total_files_searched += out.files_searched;
				total_parse_errors += out.parse_errors_total;
				any_limit_reached |= out.limit_reached;
				all_parse_errors.extend(out.parse_errors.iter().cloned());
				if !out.text.is_empty() {
					sections.push(out.text);
				}
				remaining_skip = remaining_skip.saturating_sub(out.total_matches);
				remaining_limit = remaining_limit.saturating_sub(out.matches_returned);
			}
			let text = if sections.is_empty() {
				let mut message = if total_matches == 0 {
					"No matches found".to_string()
				} else {
					format!(
						"No more results ({total_matches} matches total; skip={skip} is past the end)"
					)
				};
				if !all_parse_errors.is_empty() {
					message.push_str("\nParse issues:");
					for error in &all_parse_errors {
						message.push_str("\n- ");
						message.push_str(error);
					}
					if total_parse_errors > all_parse_errors.len() {
						message.push_str(&format!(
							"\n({} more parse issues)",
							total_parse_errors - all_parse_errors.len()
						));
					}
				}
				message
			} else {
				sections.join("\n")
			};
			let (content, truncated) = truncate_head(&text, max);
			let details = json!({
				"totalMatches": total_matches,
				"matchesReturned": total_returned,
				"filesSearched": total_files_searched,
				"parseErrorsTotal": total_parse_errors,
				"limitReached": any_limit_reached,
				"skip": skip,
			});
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}
