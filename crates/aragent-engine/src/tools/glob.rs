use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{
		ensure_only_keys, floor_char_boundary, optional_bool, optional_str, optional_usize,
		required_nonempty_str, split_path_list,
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
		"Find files by glob pattern"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"pattern": {"type": "string", "description": "glob pattern"},
				"path": {"type": "string", "description": "glob/file/dir roots (semicolon-separated)"},
				"hidden": {"type": "boolean", "description": "include hidden files (default true)"},
				"gitignore": {"type": "boolean", "description": "respect .gitignore (default true)"},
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
			// A root that returns its full requested count may have
			// further matches beyond it (the port reports no
			// limit-reached flag), so the cap is possibly hit.
			let mut any_cap_hit = false;
			for root in split_path_list(optional_str(&args, "path")?) {
				if files.len() >= limit {
					break;
				}
				// Intentional over-fetch: ask for the global limit plus
				// already-collected paths (at most < 3 * limit after clamping)
				// so overlapping roots (e.g. "src;.") can still fill the budget
				// after duplicates are removed below.
				let requested = limit.saturating_add(files.len());
				let found = ctx
					.file_search
					.list_files(
						Some(pattern),
						root.as_deref(),
						include_hidden,
						gitignore,
						requested,
						ctx.cancel.clone(),
					)
					.await?;
				any_cap_hit |= found.paths.len() >= requested;
				for file in found.paths {
					if !files.contains(&file) {
						files.push(file);
					}
				}
			}
			let pre_truncate_len = files.len();
			files.truncate(limit);
			let limit_reached = any_cap_hit || files.len() < pre_truncate_len;
			let count = files.len();
			let joined = if files.is_empty() {
				"No files found matching pattern".to_string()
			} else {
				files.join("\n")
			};
			// No limit note line is appended to the content: glob
			// consumers count every content line as a path, so a note
			// would inflate their counts. The cap travels in details
			// (`limitReached`) below instead.
			let (content, truncated) = crate::output_sink::bound_output(
				&joined,
				&crate::output_sink::OutputLimits::from_budget(max),
				ctx.artifact_store.as_ref(),
				&ctx.session_id,
				ctx.cancel.clone(),
				true,
			)
			.await;
			// Parity: the meta pill reports `count`, so `count` must be
			// the file lines actually visible after byte bounding —
			// the same lines the model received — not the pre-bound
			// total (kept as `total`; the elision marker and spill
			// footer in the content carry the elided remainder).
			let visible = if truncated {
				shown_file_lines(&content, &files)
			} else {
				count
			};
			let details = to_value(&GlobDetails {
				count:         Some(visible),
				limit:         Some(limit),
				total:         Some(count),
				truncated:     Some(truncated),
				limit_reached: Some(limit_reached),
			});
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}

/// Count of `files` lines actually present in bounded `content`: a
/// file line survives bounding verbatim, or in its per-line-clamped
/// form for paths over the output-sink line cap. Elision markers,
/// spill footers, and recovered section labels are not file lines
/// and never match.
fn shown_file_lines(content: &str, files: &[String]) -> usize {
	// Mirrors output_sink per-line clamp (512-byte cap, floor-boundary
	// prefix plus this marker); keep in sync with `output_sink.rs`.
	const MAX_LINE_BYTES: usize = 512;
	const LINE_TRUNCATED_MARKER: &str = "… [line truncated]";
	let forms: std::collections::HashSet<String> = files
		.iter()
		.map(|file| {
			if file.len() <= MAX_LINE_BYTES {
				file.clone()
			} else {
				format!("{}{LINE_TRUNCATED_MARKER}", &file[..floor_char_boundary(file, MAX_LINE_BYTES)])
			}
		})
		.collect();
	content.lines().filter(|line| forms.contains(*line)).count()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn shown_counts_only_file_lines_in_bounded_content() {
		let files: Vec<String> = ["src/a.rs", "src/b.rs", "src/c.rs", "src/d.rs"]
			.map(String::from)
			.to_vec();
		// Head/tail kept, middle elided: marker and spill footer lines
		// must not inflate the shown count.
		let content = "src/a.rs\nsrc/b.rs\n... [10 bytes, 1 lines elided] ...\nsrc/d.rs\n[raw \
		               output: artifact://x:raw:1-4]";
		assert_eq!(shown_file_lines(content, &files), 3);
		assert_eq!(shown_file_lines("No files found matching pattern", &[]), 0);
		assert_eq!(shown_file_lines("src/a.rs\nsrc/b.rs", &files), 2);
	}

	#[test]
	fn shown_counts_per_line_clamped_paths() {
		let long = format!("{}tail.rs", "d".repeat(600));
		let clamped = format!("{}… [line truncated]", "d".repeat(512));
		let content = format!("{clamped}\nshort.rs");
		assert_eq!(shown_file_lines(&content, &[long, "short.rs".into()]), 2);
	}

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
