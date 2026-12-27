use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		ensure_only_keys, optional_bool, optional_str, optional_usize, required_present_str,
		split_path_list, truncate_head,
	},
	domain::{ApiError, Result},
	ports::{GrepRequest, Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled},
};

/// Legacy grep clamps (crates/pi-agent/src/tools/mod.rs:116-122,
/// :4410-4417): at most 100 matches, context clamped to 20 lines.
const MAX_GREP_MATCHES: usize = 100;
const MAX_GREP_CONTEXT: usize = 20;

/// `grep` tool: regex search via the `FileSearch` port (schema/defaults
/// unchanged; the regex walk and per-file caps live in the adapter).
pub struct GrepTool;

impl Tool for GrepTool {
	fn name(&self) -> &str {
		"grep"
	}

	fn description(&self) -> &str {
		"Search for a regex pattern across regular files"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"pattern": {"type": "string", "description": "Regex pattern to search for"},
				"path": {"type": "string", "description": "glob, file, or directory to search; several roots as a semicolon-delimited list (\"src; tests\")"},
				"case": {"type": "boolean", "description": "case-sensitive search"},
				"skip": {"type": "number", "description": "matched files to skip before collecting results"},
				"context": {"type": "number", "description": "lines of context before/after each match (-C)"},
				"multiline": {"type": "boolean", "description": "allow patterns to match across lines"},
				"gitignore": {"type": "boolean", "description": "respect .gitignore rules (default true)"},
				"limit": {"type": "number", "description": "max matches to return"}
			},
			"required": ["pattern"],
			"additionalProperties": false
		})
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn summarize(&self, args: &Value) -> String {
		format!("grep {}", args.get("pattern").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, _max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(
			args,
			&["pattern", "path", "case", "multiline", "context", "limit", "skip", "gitignore"],
		)?;
		let _ = required_present_str(args, "pattern")?;
		let _ = optional_str(args, "path")?;
		let _ = optional_bool(args, "case")?;
		let _ = optional_bool(args, "multiline")?;
		let _ = optional_bool(args, "gitignore")?;
		let _ = optional_usize(args, "context")?;
		let _ = optional_usize(args, "skip")?;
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
			let pattern = required_present_str(&args, "pattern")?;
			let case_sensitive = optional_bool(&args, "case")?.unwrap_or(true);
			let multiline = optional_bool(&args, "multiline")?.unwrap_or(false);
			let gitignore = optional_bool(&args, "gitignore")?.unwrap_or(true);
			let context = optional_usize(&args, "context")?
				.unwrap_or(0)
				.min(MAX_GREP_CONTEXT);
			let limit = optional_usize(&args, "limit")?
				.unwrap_or(MAX_GREP_MATCHES)
				.clamp(1, MAX_GREP_MATCHES);
			let skip = optional_usize(&args, "skip")?.unwrap_or(0);
			let mut sections: Vec<String> = Vec::new();
			let mut total_matches = 0usize;
			let mut total_matching_files = 0usize;
			let mut total_files_searched = 0usize;
			let mut total_skipped_unreadable = 0usize;
			let mut total_oversized_files = 0usize;
			let mut total_capped_files = 0usize;
			let mut any_limit_reached = false;
			let mut any_output_truncated = false;
			let mut remaining_limit = limit;
			let mut remaining_skip_files = skip;
			for root in split_path_list(optional_str(&args, "path")?) {
				if remaining_limit == 0 {
					break;
				}
				let request = GrepRequest {
					pattern: pattern.to_string(),
					sub_path: root,
					case_sensitive,
					multiline,
					context,
					limit: remaining_limit,
					skip: remaining_skip_files,
					gitignore,
				};
				let out = ctx
					.file_search
					.grep_text(&request, ctx.cancel.clone())
					.await?;
				total_matches += out.matches;
				total_matching_files += out.matching_files;
				total_files_searched += out.files_searched;
				total_skipped_unreadable += out.skipped_unreadable;
				total_oversized_files += out.oversized_files;
				total_capped_files += out.capped_files;
				any_limit_reached |= out.limit_reached;
				any_output_truncated |= out.output_truncated;
				if !out.text.is_empty() {
					sections.push(out.text);
				}
				remaining_skip_files = remaining_skip_files.saturating_sub(out.matching_files);
				remaining_limit = remaining_limit.saturating_sub(out.matches);
			}
			let text = if sections.is_empty() {
				let mut message = if total_matching_files > 0 && skip >= total_matching_files {
					format!(
						"No more results ({total_matching_files} files total; skip={skip} is past the \
						 end)"
					)
				} else {
					"No matches found".to_string()
				};
				if total_skipped_unreadable > 0 {
					message
						.push_str(&format!("\n[{total_skipped_unreadable} file(s) skipped: unreadable]"));
				}
				if total_oversized_files > 0 {
					message.push_str(&format!(
						"\n[searched first 4 MiB of oversized file; {total_oversized_files} file(s)]"
					));
				}
				message
			} else {
				sections.join("\n")
			};
			let (content, truncated) = truncate_head(&text, max);
			let details = json!({
				"matches": total_matches,
				"matchingFiles": total_matching_files,
				"filesSearched": total_files_searched,
				"skippedUnreadable": total_skipped_unreadable,
				"oversizedFiles": total_oversized_files,
				"cappedFiles": total_capped_files,
				"limitReached": any_limit_reached,
				"outputTruncated": any_output_truncated,
				"skip": skip,
				"limit": limit,
			});
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}
