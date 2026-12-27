use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_nonempty_str, required_str, truncate_head},
	diff::details_with_diff,
	domain::{ApiError, Result},
	ports::{BoundedFile, Tool, ToolContext, ToolExecution, WHOLE_FILE_READ_LIMIT, is_cancelled},
};

/// `write` tool: atomic UTF-8 file write, plus generic `xd://` device
/// dispatch (OMP `tools/write.ts`/`xdev.ts`): `path` `xd://<tool>`
/// invokes `<tool>` through the context invoker with the JSON args
/// object parsed from `content`; `xd://resolve`/`xd://reject` route
/// to the `ast_edit` tool's staged-preview handling (the plain-text
/// reason becomes its `reason` arg). Nested results fold into the
/// outer `details["nested"]`.
pub struct WriteTool;

impl Tool for WriteTool {
	fn name(&self) -> &str {
		"write"
	}

	fn description(&self) -> &str {
		"Atomically write a UTF-8 text file inside the workspace."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"path": {"type": "string"},
				"content": {"type": "string"}
			},
			"required": ["path", "content"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!("write {}", args.get("path").and_then(Value::as_str).unwrap_or("?"))
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["path", "content"])?;
		let _ = required_nonempty_str(args, "path")?;
		let content = required_str(args, "content")?;
		if content.len() > max_text_bytes {
			return Err(ApiError::invalid_request("file content exceeds maximum size"));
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
			let content = required_str(&args, "content")?;
			let device = path.trim();
			let device_name = device
				.get(..5)
				.filter(|prefix| prefix.eq_ignore_ascii_case("xd://"))
				.map(|_| device[5..].trim());
			if let Some(name) = device_name {
				if name.is_empty() {
					return Err(ApiError::invalid_request(
						"xd:// device requires a tool name (xd://<tool>)",
					));
				}
				// Resolution devices: the staged ast_edit preview is
				// applied/discarded by the ast_edit tool itself; the
				// plain-text content is its reason.
				if name.eq_ignore_ascii_case("resolve") || name.eq_ignore_ascii_case("reject") {
					let op = if name.eq_ignore_ascii_case("resolve") { "resolve" } else { "reject" };
					let inner = ctx
						.invoker
						.invoke("ast_edit", json!({"op": op, "reason": content}), ctx.clone())
						.await?;
					return Ok(wrap_nested(ctx, "ast_edit", inner));
				}
				// Generic device dispatch (OMP parseDeviceArgs): content
				// is the JSON args object for the named tool.
				let parsed: Value = serde_json::from_str(content).map_err(|error| {
					ApiError::invalid_request(format!(
						"xd://{name} expects a JSON args object as content ({error})"
					))
				})?;
				if !parsed.is_object() {
					return Err(ApiError::invalid_request(format!(
						"xd://{name} content must be a JSON object"
					)));
				}
				let inner = ctx.invoker.invoke(name, parsed, ctx.clone()).await?;
				return Ok(wrap_nested(ctx, name, inner));
			}
			// Overwrite diff (mirror of the edit tool): pre-read the
			// current content so the result can carry a numbered
			// diff. A too-large or unreadable existing file skips
			// the diff instead of diffing a truncated read, and so
			// does an oversized new payload (both sides must fit the
			// whole-file read bound for a diff to be built).
			let pre_write = match ctx.workspace.read_whole_cancelled(path, ctx.cancel.clone()).await {
				Ok(BoundedFile::Whole(text))
					if should_build_write_diff(text.len(), content.len(), WHOLE_FILE_READ_LIMIT) =>
				{
					Some(text)
				},
				_ => None,
			};
			ctx.workspace
				.write_text_cancelled(path, content, ctx.cancel.clone())
				.await?;
			Ok(match pre_write {
				Some(pre_write) => ToolExecution::success("ok".to_string(), false)
					.with_details(Some(details_with_diff(path, &pre_write, content))),
				None => ToolExecution::success("ok".to_string(), false),
			})
		})
	}
}

/// Fold one nested execution into the outer result: content/error pass
/// through verbatim, and the inner outcome is recorded under
/// `details["nested"][0]` (merged into the inner details object when
/// it is one, mirroring OMP's `details.xdev.inner` shape). The nested
/// entry deliberately omits `details`: the outer result already
/// carries the inner details merged at top level (the shape UI
/// consumers read), and embedding a second copy in the entry would
/// duplicate it at every `xd://` nesting level (2^d growth).
fn wrap_nested(ctx: &ToolContext<'_>, name: &str, inner: ToolExecution) -> ToolExecution {
	let content = inner.content.clone().unwrap_or_default();
	let (nested_content, nested_truncated) = truncate_head(&content, ctx.limits.max_output_bytes);
	let mut entry = json!({
		"name": name,
		"ok": inner.ok,
		"content": nested_content,
		"truncated": inner.truncated || nested_truncated,
	});
	if let Some(error) = &inner.error {
		entry["error"] = json!({"code": error.code.as_str(), "message": error.message});
	}
	let details = Some(match inner.details.clone() {
		Some(Value::Object(mut map)) => {
			map.insert("nested".to_string(), json!([entry]));
			Value::Object(map)
		},
		other => json!({"inner": other, "nested": [entry]}),
	});
	ToolExecution {
		ok: inner.ok,
		content: inner.content,
		error: inner.error,
		truncated: inner.truncated,
		edit_context_before: inner.edit_context_before,
		edit_context_after: inner.edit_context_after,
		details,
		duration_ms: inner.duration_ms,
	}
}

/// Whether an overwrite diff may be built: both the pre-read old
/// content and the new payload must fit `limit`, so diffing never
/// runs over an unbounded new side (the old side already comes from
/// the bounded whole-file read).
fn should_build_write_diff(old_len: usize, new_len: usize, limit: usize) -> bool {
	old_len <= limit && new_len <= limit
}

#[cfg(test)]
mod tests {
	use super::should_build_write_diff;

	#[test]
	fn write_diff_requires_both_sides_within_limit() {
		assert!(should_build_write_diff(0, 0, 1024));
		assert!(should_build_write_diff(1024, 1024, 1024));
		assert!(!should_build_write_diff(1025, 1, 1024), "oversized old side skips the diff");
		assert!(!should_build_write_diff(1, 1025, 1024), "oversized new side skips the diff");
	}
}
