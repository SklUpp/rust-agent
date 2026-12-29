use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		ensure_only_keys, optional_str, optional_usize, required_nonempty_str, required_str,
		split_path_list,
	},
	details::{AstGrepDetails, to_value},
	domain::{ApiError, Result},
	ports::{AstGrepOutput, Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled},
};

const DEFAULT_AST_LIMIT: usize = 50;

/// Upper bound for the `skip` paging argument:
/// keeps the adapter's retained-heap capacity bounded.
const MAX_AST_SKIP: usize = 10_000;

/// Parse-issue section for a root with no emitted match lines, matching
/// the legacy no-match wording. Clean "No matches found" stays global.
fn parse_error_diagnostics(out: &AstGrepOutput, skip: usize) -> Option<String> {
	if out.parse_errors.is_empty() && out.parse_errors_total == 0 {
		return None;
	}
	let mut message = if out.total_matches == 0 {
		"No matches found".to_string()
	} else {
		format!("No more results ({} matches total; skip={skip} is past the end)", out.total_matches)
	};
	if !out.parse_errors.is_empty() {
		message.push_str("\nParse issues:");
		for error in &out.parse_errors {
			message.push_str("\n- ");
			message.push_str(error);
		}
		if out.parse_errors_total > out.parse_errors.len() {
			message.push_str(&format!(
				"\n({} more parse issues)",
				out.parse_errors_total - out.parse_errors.len()
			));
		}
	}
	Some(message)
}

/// Append one root's model-visible section, keeping typed parse-issue
/// diagnostics even when another root produced matches.
fn push_root_section(sections: &mut Vec<String>, out: AstGrepOutput, skip: usize) {
	if out.text.is_empty() {
		if let Some(section) = parse_error_diagnostics(&out, skip) {
			sections.push(section);
		}
	} else {
		sections.push(out.text);
	}
}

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
				"pat": {"type": "string", "description": "AST pattern"},
				"path": {"type": "string", "description": "file, dir, glob, or file:// URL; semicolon-separated roots; default workspace root"},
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
			// Clamped: unbounded skip made the
			// adapter retained-heap capacity unbounded, defeating
			// the display limit and retaining every match.
			let skip = optional_usize(&args, "skip")?
				.unwrap_or(0)
				.min(MAX_AST_SKIP);
			let limit = DEFAULT_AST_LIMIT;
			let mut sections: Vec<String> = Vec::new();
			let mut total_matches = 0usize;
			let mut total_returned = 0usize;
			let mut total_files_searched = 0usize;
			let mut total_parse_errors = 0usize;
			let mut any_limit_reached = false;
			let mut remaining_skip = skip;
			let mut remaining_limit = limit;
			for root in split_path_list(optional_str(&args, "path")?) {
				if remaining_limit == 0 {
					break;
				}
				let root_skip = remaining_skip;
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
				remaining_skip = remaining_skip.saturating_sub(out.total_matches);
				remaining_limit = remaining_limit.saturating_sub(out.matches_returned);
				push_root_section(&mut sections, out, root_skip);
			}
			let text = if sections.is_empty() {
				if total_matches == 0 {
					"No matches found".to_string()
				} else {
					format!(
						"No more results ({total_matches} matches total; skip={skip} is past the end)"
					)
				}
			} else {
				sections.join("\n")
			};
			let (content, truncated) = crate::output_sink::bound_output(
				&text,
				&crate::output_sink::OutputLimits::from_budget(max),
				ctx.artifact_store.as_ref(),
				&ctx.session_id,
				ctx.cancel.clone(),
				true,
			)
			.await;
			let details = to_value(&AstGrepDetails {
				total_matches:      Some(total_matches),
				matches_returned:   Some(total_returned),
				files_searched:     Some(total_files_searched),
				parse_errors_total: Some(total_parse_errors),
				limit_reached:      Some(any_limit_reached),
				skip:               Some(skip),
			});
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}

#[cfg(test)]
mod tests {
	use super::{parse_error_diagnostics, push_root_section};
	use crate::ports::AstGrepOutput;

	#[test]
	fn clean_no_match_root_is_omitted() {
		let out = AstGrepOutput::default();
		assert_eq!(parse_error_diagnostics(&out, 0), None);
		let mut sections = Vec::new();
		push_root_section(&mut sections, out, 0);
		assert!(sections.is_empty());
	}

	#[test]
	fn parse_errors_survive_mixed_roots() {
		let out = AstGrepOutput {
			parse_errors: vec!["bad.rs: parse error".to_string()],
			parse_errors_total: 2,
			..AstGrepOutput::default()
		};
		let text = parse_error_diagnostics(&out, 0).expect("diagnostic");
		assert_eq!(
			text,
			"No matches found\nParse issues:\n- bad.rs: parse error\n(1 more parse issues)"
		);
		let mut sections = vec!["ok.rs:\n*1|hit".to_string()];
		push_root_section(&mut sections, out, 0);
		assert_eq!(sections.len(), 2);
		assert_eq!(sections[1], text);
	}

	#[test]
	fn skipped_matches_with_parse_errors_use_past_end_wording() {
		let out = AstGrepOutput {
			total_matches: 3,
			parse_errors: vec!["bad.rs: parse error".to_string()],
			parse_errors_total: 1,
			..AstGrepOutput::default()
		};
		assert_eq!(
			parse_error_diagnostics(&out, 3).as_deref(),
			Some(
				"No more results (3 matches total; skip=3 is past the end)\nParse issues:\n- bad.rs: \
				 parse error"
			)
		);
	}
}
