use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		ensure_only_keys, optional_bool, optional_str, optional_usize, required_present_str,
		split_path_list,
	},
	details::{GrepDetails, to_value},
	domain::{ApiError, Result},
	ports::{
		GrepOutput, GrepRequest, Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled,
	},
};

/// Legacy grep clamps (crates/pi-agent/src/tools/mod.rs:116-122,
/// :4410-4417): at most 100 matches, context clamped to 20 lines.
const MAX_GREP_MATCHES: usize = 100;
const MAX_GREP_CONTEXT: usize = 20;
/// Legacy scan-file cap mirrored by the host adapter (`MAX_GREP_FILES`)
/// for the model-visible truncation notice.
const GREP_SCAN_FILE_LIMIT: usize = 2000;

/// Diagnostics for a root with no emitted match lines. Bare
/// "No matches found" is synthesized globally; only typed diagnostics
/// keep legacy wording so mixed roots never drop them.
fn zero_match_diagnostics(out: &GrepOutput) -> Option<String> {
	let has_trailers = out.skipped_unreadable > 0 || out.oversized_files > 0;
	if !out.limit_reached && !has_trailers {
		return None;
	}
	let mut message = if out.limit_reached {
		format!(
			"Search limit reached ({GREP_SCAN_FILE_LIMIT} files scanned); scan truncated, more \
			 matching files may exist beyond this window"
		)
	} else {
		"No matches found".to_string()
	};
	if out.skipped_unreadable > 0 {
		message.push_str(&format!("\n[{} file(s) skipped: unreadable]", out.skipped_unreadable));
	}
	if out.oversized_files > 0 {
		message.push_str(&format!(
			"\n[searched first 4 MiB of oversized file; {} file(s)]",
			out.oversized_files
		));
	}
	Some(message)
}

/// Route one root result: emitted match text goes straight into `sections`;
/// zero-match typed diagnostics are deferred so an all-zero multi-root call
/// can still synthesize one aggregated `limit > skip-past-end > no-match`
/// message (mixed roots append deferred diagnostics after the matches).
fn push_root_section(
	sections: &mut Vec<String>,
	deferred_diagnostics: &mut Vec<String>,
	out: GrepOutput,
) {
	if out.text.is_empty() {
		if let Some(section) = zero_match_diagnostics(&out) {
			deferred_diagnostics.push(section);
		}
	} else {
		sections.push(out.text);
	}
}

fn empty_result_text(
	total_matching_files: usize,
	total_skipped_unreadable: usize,
	total_oversized_files: usize,
	any_limit_reached: bool,
	skip: usize,
) -> String {
	let mut message = if any_limit_reached {
		format!(
			"Search limit reached ({GREP_SCAN_FILE_LIMIT} files scanned); scan truncated, more \
			 matching files may exist beyond this window"
		)
	} else if total_matching_files > 0 && skip >= total_matching_files {
		format!("No more results ({total_matching_files} files total; skip={skip} is past the end)")
	} else {
		"No matches found".to_string()
	};
	if total_skipped_unreadable > 0 {
		message.push_str(&format!("\n[{total_skipped_unreadable} file(s) skipped: unreadable]"));
	}
	if total_oversized_files > 0 {
		message.push_str(&format!(
			"\n[searched first 4 MiB of oversized file; {total_oversized_files} file(s)]"
		));
	}
	message
}

fn compose_grep_text(
	sections: Vec<String>,
	deferred_diagnostics: Vec<String>,
	total_matching_files: usize,
	total_skipped_unreadable: usize,
	total_oversized_files: usize,
	any_limit_reached: bool,
	skip: usize,
) -> String {
	if sections.is_empty() {
		empty_result_text(
			total_matching_files,
			total_skipped_unreadable,
			total_oversized_files,
			any_limit_reached,
			skip,
		)
	} else {
		let mut sections = sections;
		sections.extend(deferred_diagnostics);
		sections.join("\n")
	}
}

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
		ensure_only_keys(args, &[
			"pattern",
			"path",
			"case",
			"multiline",
			"context",
			"limit",
			"skip",
			"gitignore",
		])?;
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
			let mut deferred_diagnostics: Vec<String> = Vec::new();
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
				remaining_skip_files = remaining_skip_files.saturating_sub(out.matching_files);
				remaining_limit = remaining_limit.saturating_sub(out.matches);
				push_root_section(&mut sections, &mut deferred_diagnostics, out);
			}
			let text = compose_grep_text(
				sections,
				deferred_diagnostics,
				total_matching_files,
				total_skipped_unreadable,
				total_oversized_files,
				any_limit_reached,
				skip,
			);
			let (content, truncated) = crate::output_sink::bound_output(
				&text,
				&crate::output_sink::OutputLimits::from_budget(max),
				ctx.artifact_store.as_ref(),
				&ctx.session_id,
				ctx.cancel.clone(),
				true,
			)
			.await;
			let details = to_value(&GrepDetails {
				matches:            Some(total_matches),
				matching_files:     Some(total_matching_files),
				files_searched:     Some(total_files_searched),
				skipped_unreadable: Some(total_skipped_unreadable),
				oversized_files:    Some(total_oversized_files),
				capped_files:       Some(total_capped_files),
				limit_reached:      Some(any_limit_reached),
				output_truncated:   Some(any_output_truncated),
				skip:               Some(skip),
				limit:              Some(limit),
			});
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}

#[cfg(test)]
mod tests {
	use super::{compose_grep_text, empty_result_text, push_root_section, zero_match_diagnostics};
	use crate::ports::GrepOutput;

	#[test]
	fn bare_no_match_root_is_omitted() {
		assert_eq!(zero_match_diagnostics(&GrepOutput::default()), None);
		let mut sections = Vec::new();
		let mut deferred = Vec::new();
		push_root_section(&mut sections, &mut deferred, GrepOutput::default());
		assert!(sections.is_empty());
		assert!(deferred.is_empty());
	}

	#[test]
	fn zero_match_limit_warning_keeps_precedence_and_trailers() {
		let out = GrepOutput {
			limit_reached: true,
			skipped_unreadable: 1,
			oversized_files: 2,
			..GrepOutput::default()
		};
		let text = zero_match_diagnostics(&out).expect("diagnostic");
		assert!(
			text.starts_with("Search limit reached (2000 files scanned); scan truncated"),
			"warning: {text}"
		);
		assert!(text.contains("[1 file(s) skipped: unreadable]"), "skipped: {text}");
		assert!(
			text.contains("[searched first 4 MiB of oversized file; 2 file(s)]"),
			"oversized: {text}"
		);
		assert!(empty_result_text(3, 0, 0, true, 3).starts_with(
			"Search limit reached (2000 files scanned); scan truncated, more matching files may \
			 exist beyond this window"
		));
	}

	#[test]
	fn mixed_roots_keep_zero_match_diagnostics() {
		let mut sections = vec!["a.txt:1: hit".to_string()];
		let mut deferred = Vec::new();
		push_root_section(&mut sections, &mut deferred, GrepOutput {
			limit_reached: true,
			..GrepOutput::default()
		});
		push_root_section(&mut sections, &mut deferred, GrepOutput {
			skipped_unreadable: 2,
			..GrepOutput::default()
		});
		let text = compose_grep_text(sections, deferred, 1, 2, 0, true, 0);
		let sections: Vec<&str> = text.split('\n').collect();
		assert!(
			sections
				.iter()
				.any(|line| line.starts_with("Search limit reached"))
		);
		assert!(
			sections
				.iter()
				.any(|line| line.contains("2 file(s) skipped: unreadable"))
		);
	}

	#[test]
	fn all_zero_root_with_trailers_keeps_skip_past_end_priority() {
		let mut sections = Vec::new();
		let mut deferred = Vec::new();
		push_root_section(&mut sections, &mut deferred, GrepOutput {
			matching_files: 1,
			skipped_unreadable: 1,
			oversized_files: 1,
			..GrepOutput::default()
		});
		let text = compose_grep_text(sections, deferred, 1, 1, 1, false, 1);
		assert!(
			text.starts_with("No more results (1 files total; skip=1 is past the end)"),
			"past-end: {text}"
		);
		assert!(text.contains("[1 file(s) skipped: unreadable]"), "skipped: {text}");
		assert!(
			text.contains("[searched first 4 MiB of oversized file; 1 file(s)]"),
			"oversized: {text}"
		);
	}

	#[test]
	fn empty_result_keeps_limit_priority_and_skip_past_end() {
		let limit = empty_result_text(3, 0, 0, true, 3);
		assert!(
			limit.starts_with("Search limit reached (2000 files scanned); scan truncated"),
			"{limit}"
		);
		let past_end = empty_result_text(3, 0, 0, false, 3);
		assert_eq!(past_end, "No more results (3 files total; skip=3 is past the end)");
		assert_eq!(empty_result_text(0, 0, 0, false, 0), "No matches found");
	}
}
