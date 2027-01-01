use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, required_nonempty_str, required_str, truncate_head},
	diff::details_with_diff_warnings,
	domain::{ApiError, Result},
	edit_core::{hashline::strip_hashline_prefixes, publish_snapshot, text::DecodedText},
	ports::{BoundedFile, Tool, ToolContext, ToolExecution, WHOLE_FILE_READ_LIMIT, is_cancelled},
	tools::{execute_ast_edit_reject, execute_ast_edit_resolve},
};

/// `write` tool: atomic UTF-8 file write, plus generic `xd://` device
/// dispatch (OMP `tools/write.ts`/`xdev.ts`): `path` `xd://<tool>`
/// invokes `<tool>` through the context invoker with the JSON args
/// object parsed from `content`. The `xd://resolve`/`xd://reject`
/// devices are NOT generic dispatch: they call the staged-batch
/// helpers ([`execute_ast_edit_resolve`]/[`execute_ast_edit_reject`])
/// directly over the context staging store, with the plain-text
/// content as the reason — there is no internal `ast_edit {op}` call
/// and no nested-invoker/policy round-trip. Nested generic results
/// fold into the outer `details["nested"]`.
pub struct WriteTool;

impl Tool for WriteTool {
	fn name(&self) -> &str {
		"write"
	}

	fn description(&self) -> &str {
		"Atomically write a UTF-8 file in the workspace."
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

	fn matcher_digest(&self, args: &Value) -> Option<String> {
		args
			.get("content")
			.and_then(Value::as_str)
			.map(str::to_string)
	}

	fn matcher_entries(&self, args: &Value) -> Vec<String> {
		match args.get("content").and_then(Value::as_str) {
			Some(content) => vec![content.to_string()],
			None => Vec::new(),
		}
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		let _ = Self::parse_write_args(args, max_text_bytes)?;
		Ok(())
	}

	fn prepare(&self, args: &Value, max_text_bytes: usize) -> Result<crate::ports::ParsedArgs> {
		let (path, content, device_name) = Self::parse_write_args(args, max_text_bytes)?;
		Ok(crate::ports::ParsedArgs::Write { path, content, device_name })
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let (path, content, device_name) =
				Self::parse_write_args(&args, ctx.limits.max_text_bytes)?;
			self
				.execute_parsed_args(ctx, &path, &content, device_name.as_deref())
				.await
		})
	}

	fn execute_parsed<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		parsed: crate::ports::ParsedArgs,
		_raw_args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let crate::ports::ParsedArgs::Write { path, content, device_name } = parsed else {
				return Err(ApiError::internal("mismatched parsed arguments for write"));
			};
			self
				.execute_parsed_args(ctx, &path, &content, device_name.as_deref())
				.await
		})
	}
}

impl WriteTool {
	fn parse_write_args(
		args: &Value,
		max_text_bytes: usize,
	) -> Result<(String, String, Option<String>)> {
		ensure_only_keys(args, &["path", "content"])?;
		let path = required_nonempty_str(args, "path")?;
		let content = required_str(args, "content")?;
		if content.len() > max_text_bytes {
			return Err(ApiError::invalid_request("file content exceeds maximum size"));
		}
		let device = path.trim();
		let device_name = device
			.get(..5)
			.filter(|prefix| prefix.eq_ignore_ascii_case("xd://"))
			.map(|_| device[5..].trim().to_string());
		if let Some(name) = &device_name {
			if name.is_empty() {
				return Err(ApiError::invalid_request(
					"xd:// device requires a tool name (xd://<tool>)",
				));
			}
		} else {
			let (stripped, _) = strip_hashline_prefixes(content);
			DecodedText::decode(&stripped)?;
		}
		Ok((path.to_string(), content.to_string(), device_name))
	}

	async fn execute_parsed_args(
		&self,
		ctx: &ToolContext<'_>,
		path: &str,
		content: &str,
		device_name: Option<&str>,
	) -> Result<ToolExecution> {
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		if let Some(name) = device_name {
			// Resolution devices: apply/discard the newest staged
			// ast_edit batch directly over the staging store; the
			// plain-text content is the reason, verbatim (never
			// hashline-stripped, never written to a file). Every
			// `xd://` path returns through this device branch, so
			// the stripped file-write path below is unreachable
			// for device paths.
			if name.eq_ignore_ascii_case("resolve") {
				return execute_ast_edit_resolve(ctx, content).await;
			}
			if name.eq_ignore_ascii_case("reject") {
				return Ok(execute_ast_edit_reject(&ctx.staging_store, content));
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
		// File-write path only (the xd:// branches above own
		// their content verbatim): strip hashline display
		// prefixes a model copied from read output, then
		// write, diff, and size-gate the stripped text.
		let (stripped, was_stripped) = strip_hashline_prefixes(content);
		let content: &str = if was_stripped { &stripped } else { content };
		DecodedText::decode(content)?;
		// Overwrite diff (mirror of the edit tool): pre-read the
		// current content so the result can carry a numbered
		// diff. A too-large or unreadable existing file skips
		// the diff instead of diffing a truncated read, and so
		// does an oversized new payload (both sides must fit the
		// whole-file read bound for a diff to be built).
		let (pre_write, existed) = match ctx
			.workspace
			.read_whole_cancelled(path, ctx.cancel.clone())
			.await
		{
			Ok(BoundedFile::Whole(text)) => {
				let pre_write =
					should_build_write_diff(text.len(), content.len(), WHOLE_FILE_READ_LIMIT)
						.then_some(text);
				(pre_write, true)
			},
			// Existing but too large to diff: the omission check on
			// overwrite still applies, the diff just stays absent.
			Ok(BoundedFile::TooLarge { .. }) => (None, true),
			_ => (None, false),
		};
		ctx.workspace
			.write_text_cancelled(path, content, ctx.cancel.clone())
			.await?;
		publish_snapshot(ctx.snapshots.as_ref(), ctx.workspace.root(), path, content);
		let mut warnings = if ctx.edit_settings.syntax_check {
			crate::syntax_check::syntax_delta(path, pre_write.as_deref().unwrap_or(""), content)
		} else {
			Vec::new()
		};
		if existed {
			warnings.extend(
				crate::edit_core::omission::find(path, content)
					.into_iter()
					.map(|(line, excerpt)| {
						format!("{path}:{line}: omission placeholder detected: {excerpt}")
					}),
			);
		}
		let warning_suffix = if warnings.is_empty() {
			String::new()
		} else {
			format!("\n{}", warnings.join("\n"))
		};
		let (warnings_wire, warnings_truncated) = if warnings.is_empty() {
			(None, None)
		} else {
			let (kept, dropped) = crate::tools::read::cap_warning_list(&warnings);
			(Some(kept), (dropped > 0).then_some(dropped))
		};
		let mut ok_content = if was_stripped {
			"ok\nNote: auto-stripped hashline display prefixes from content before writing."
				.to_string()
		} else {
			"ok".to_string()
		};
		ok_content.push_str(&warning_suffix);
		let details = match pre_write {
			Some(pre_write) => Some(details_with_diff_warnings(
				path,
				&pre_write,
				content,
				warnings_wire,
				warnings_truncated,
			)),
			None if warnings_wire.is_some() => {
				Some(details_with_diff_warnings(path, "", content, warnings_wire, warnings_truncated))
			},
			None => None,
		};
		Ok(ToolExecution::success(ok_content, false).with_details(details))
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
		external_content: inner.external_content,
		edit_context_before: inner.edit_context_before,
		edit_context_after: inner.edit_context_after,
		details,
		duration_ms: inner.duration_ms,
		usage: inner.usage,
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
	use std::{collections::HashMap, sync::Arc};

	use serde_json::json;

	use super::*;
	use crate::{
		domain::ErrorCode,
		ports::{
			AstGrepOutput, FileSearch, GlobOutput, GrepOutput, GrepRequest, ToolLimits, Workspace,
			slice_read_text, stable_text_hash,
		},
		tools::ByteEdit,
	};

	struct MemoryWorkspace {
		files: std::sync::Mutex<HashMap<String, String>>,
	}

	#[async_trait::async_trait]
	impl Workspace for MemoryWorkspace {
		async fn read_text(
			&self,
			path: &str,
			offset: Option<i64>,
			limit: Option<usize>,
		) -> Result<String> {
			let text = self
				.files
				.lock()
				.expect("files lock")
				.get(path)
				.cloned()
				.ok_or_else(|| ApiError::new(ErrorCode::NotFound, "file not found"))?;
			slice_read_text(&text, offset, limit)
		}

		async fn read_whole(&self, path: &str) -> Result<BoundedFile> {
			let text = self.read_text(path, None, None).await?;
			if text.len() > WHOLE_FILE_READ_LIMIT {
				return Ok(BoundedFile::TooLarge { limit: WHOLE_FILE_READ_LIMIT });
			}
			Ok(BoundedFile::Whole(text))
		}

		async fn write_text(&self, path: &str, content: &str) -> Result<()> {
			self
				.files
				.lock()
				.expect("files lock")
				.insert(path.to_string(), content.to_string());
			Ok(())
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}
	}

	struct FakeFileSearch;

	#[async_trait::async_trait]
	impl FileSearch for FakeFileSearch {
		async fn list_files(
			&self,
			_pattern: Option<&str>,
			_sub_path: Option<&str>,
			_hidden: bool,
			_gitignore: bool,
			_limit: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<GlobOutput> {
			Ok(GlobOutput::default())
		}

		async fn grep_text(
			&self,
			_request: &GrepRequest,
			_cancel: crate::ports::CancelSignal,
		) -> Result<GrepOutput> {
			Ok(GrepOutput::default())
		}

		async fn ast_grep_text(
			&self,
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: crate::ports::CancelSignal,
		) -> Result<AstGrepOutput> {
			Ok(AstGrepOutput::default())
		}
	}

	fn test_ctx(files: &[(&str, &str)]) -> (ToolContext<'static>, Arc<MemoryWorkspace>) {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		std::mem::forget(_tx);
		let workspace = Arc::new(MemoryWorkspace {
			files: std::sync::Mutex::new(
				files
					.iter()
					.map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
					.collect(),
			),
		});
		let ctx = ToolContext::new(
			workspace.clone(),
			Arc::new(FakeFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_000_000),
		);
		(ctx, workspace)
	}

	fn file_text(workspace: &MemoryWorkspace, path: &str) -> Option<String> {
		workspace
			.files
			.lock()
			.expect("files lock")
			.get(path)
			.cloned()
	}

	#[test]
	fn write_diff_requires_both_sides_within_limit() {
		assert!(should_build_write_diff(0, 0, 1024));
		assert!(should_build_write_diff(1024, 1024, 1024));
		assert!(!should_build_write_diff(1025, 1, 1024), "oversized old side skips the diff");
		assert!(!should_build_write_diff(1, 1025, 1024), "oversized new side skips the diff");
	}

	#[tokio::test]
	async fn uniform_prefixed_content_is_stripped_with_note() {
		let (ctx, workspace) = test_ctx(&[("a.txt", "old\n")]);
		let result = WriteTool
			.execute(&ctx, json!({"path": "a.txt", "content": "1|foo\n2|bar\n"}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "a.txt").as_deref(), Some("foo\nbar\n"));
		let content = result.content.expect("content");
		assert!(content.contains("ok"), "content: {content}");
		assert!(content.contains("auto-stripped hashline display prefixes"), "content: {content}");
		let diff = result.details.expect("details")["diff"]
			.as_str()
			.expect("diff")
			.to_string();
		assert!(diff.contains("+1|foo"), "diff: {diff}");
		let head = ctx.snapshots.head("a.txt").expect("write snapshot");
		assert_eq!(head.raw_bytes(), Some(b"foo\nbar\n".as_slice()));
		assert_eq!(head.text, "foo\nbar\n");
	}

	#[tokio::test]
	async fn header_plus_uniform_content_is_stripped() {
		let (ctx, workspace) = test_ctx(&[]);
		let result = WriteTool
			.execute(&ctx, json!({"path": "a.txt", "content": "[a.txt#AB12]\n1|foo\n"}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "a.txt").as_deref(), Some("foo\n"));
	}

	#[tokio::test]
	async fn non_uniform_content_is_written_verbatim_without_note() {
		let (ctx, workspace) = test_ctx(&[]);
		let content = "1| not a prefix\nplain line\n";
		let result = WriteTool
			.execute(&ctx, json!({"path": "a.txt", "content": content}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "a.txt").as_deref(), Some(content));
		assert_eq!(result.content.as_deref(), Some("ok"));
	}

	#[tokio::test]
	async fn xd_branch_content_is_never_stripped_or_written() {
		let (ctx, workspace) = test_ctx(&[]);
		// xd://resolve on an empty staging store is handled directly
		// (no invoker): it reports no staged preview with a real
		// InvalidRequest code, and the device content is never
		// hashline-stripped into a file write.
		let result = WriteTool
			.execute(&ctx, json!({"path": "xd://resolve", "content": "1|foo\n2|bar\n"}))
			.await
			.expect("xd resolve executes directly");
		assert!(!result.ok, "empty resolve fails: {result:?}");
		assert_eq!(
			result.error.expect("error").code,
			ErrorCode::InvalidRequest,
			"empty resolve error code"
		);
		assert!(workspace.files.lock().expect("files lock").is_empty());
	}

	#[tokio::test]
	async fn xd_resolve_and_reject_apply_directly_without_device_file() {
		let (ctx, workspace) = test_ctx(&[("a.txt", "foo\n")]);
		ctx.staging_store
			.stage("AST Edit: 1 replacement in 1 file".to_string(), vec![ByteEdit {
				path:         "a.txt".to_string(),
				base_hash:    stable_text_hash("foo\n"),
				before:       "foo\n".to_string(),
				after:        "bar\n".to_string(),
				replacements: 1,
			}]);
		// Direct resolve: applies the staged batch, writes no
		// `xd://resolve` file, and empties the store.
		let resolved = WriteTool
			.execute(&ctx, json!({"path": "xd://resolve", "content": "looks good"}))
			.await
			.expect("direct resolve executes");
		assert!(resolved.ok, "direct resolve applies: {resolved:?}");
		assert_eq!(file_text(&workspace, "a.txt").as_deref(), Some("bar\n"));
		assert_eq!(file_text(&workspace, "xd://resolve"), None, "device path is never written");
		assert!(ctx.staging_store.is_empty(), "applied batch leaves the store");
		let head = ctx
			.snapshots
			.head("a.txt")
			.expect("ast_edit resolve snapshot");
		assert_eq!(head.raw_bytes(), Some(b"bar\n".as_slice()));
		assert_eq!(head.text, "bar\n");
		let details = resolved.details.expect("resolve details");
		assert_eq!(details["action"], "apply");
		assert_eq!(details["applied"], json!(["a.txt"]));
		assert_eq!(details["pending"], false);
		// Direct reject: verbatim prefixed reason, nothing written.
		ctx.staging_store
			.stage("AST Edit: 1 replacement in 1 file".to_string(), vec![ByteEdit {
				path:         "a.txt".to_string(),
				base_hash:    stable_text_hash("bar\n"),
				before:       "bar\n".to_string(),
				after:        "baz\n".to_string(),
				replacements: 1,
			}]);
		let rejected = WriteTool
			.execute(&ctx, json!({"path": "xd://reject", "content": "1|not now"}))
			.await
			.expect("direct reject executes");
		assert!(rejected.ok, "direct reject discards: {rejected:?}");
		assert_eq!(file_text(&workspace, "a.txt").as_deref(), Some("bar\n"), "reject writes nothing");
		assert_eq!(file_text(&workspace, "xd://reject"), None, "device path is never written");
		assert!(ctx.staging_store.is_empty(), "rejected batch leaves the store");
		let content = rejected.content.expect("reject content");
		assert!(content.contains("1|not now"), "reason kept verbatim, not stripped: {content}");
	}

	#[tokio::test]
	async fn empty_content_writes_empty_without_note() {
		let (ctx, workspace) = test_ctx(&[]);
		let result = WriteTool
			.execute(&ctx, json!({"path": "a.txt", "content": ""}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "a.txt").as_deref(), Some(""));
		assert_eq!(result.content.as_deref(), Some("ok"));
	}

	#[tokio::test]
	async fn creating_valid_source_file_keeps_details_none() {
		let (ctx, workspace) = test_ctx(&[]);
		let result = WriteTool
			.execute(&ctx, json!({"path": "src/new.rs", "content": "fn main() {}\n"}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(file_text(&workspace, "src/new.rs").as_deref(), Some("fn main() {}\n"));
		assert_eq!(result.content.as_deref(), Some("ok"));
		assert!(result.details.is_none(), "valid create keeps details None: {:?}", result.details);
	}

	#[tokio::test]
	async fn creating_broken_source_file_warns_and_keeps_details() {
		let (ctx, _workspace) = test_ctx(&[]);
		let result = WriteTool
			.execute(&ctx, json!({"path": "src/broken.rs", "content": "fn main( {}\n"}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert!(content.starts_with("ok\n"), "{content}");
		assert!(content.contains("src/broken.rs:1:"), "{content}");
		assert!(content.contains("syntax delta"), "{content}");
		let details = result.details.expect("syntax details");
		let warning = details["warnings"][0].as_str().expect("warning");
		assert!(warning.contains("syntax delta"), "{warning}");
	}

	#[tokio::test]
	async fn overwriting_with_broken_source_warns_alongside_diff() {
		let (ctx, _workspace) = test_ctx(&[("src/a.rs", "fn a() {}\n")]);
		let result = WriteTool
			.execute(&ctx, json!({"path": "src/a.rs", "content": "fn a( {}\n"}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert!(content.contains("syntax delta"), "{content}");
		let details = result.details.expect("details");
		assert!(
			details["diff"]
				.as_str()
				.is_some_and(|diff| !diff.is_empty()),
			"{details}"
		);
		assert!(
			details["warnings"][0]
				.as_str()
				.is_some_and(|warning| warning.contains("syntax delta")),
			"{details}"
		);
	}

	#[tokio::test]
	async fn overwriting_existing_source_with_omission_warns_without_blocking() {
		let (ctx, workspace) = test_ctx(&[("src/a.rs", "fn a() {}\n")]);
		let replacement = "fn a() {\n\t// ... rest of file ...\n}\n";
		let result = WriteTool
			.execute(&ctx, json!({"path": "src/a.rs", "content": replacement}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert!(content.contains("src/a.rs:2: omission placeholder detected"), "{content}");
		let details = result.details.expect("details");
		assert!(
			details["warnings"]
				.as_array()
				.is_some_and(|warnings| warnings.iter().any(|warning| warning
					.as_str()
					.is_some_and(|warning| warning.contains("omission placeholder")))),
			"{details}"
		);
		assert_eq!(file_text(&workspace, "src/a.rs").as_deref(), Some(replacement));
	}

	#[tokio::test]
	async fn overwriting_too_large_existing_file_with_omission_warns() {
		let big = "x".repeat(WHOLE_FILE_READ_LIMIT + 1);
		let (ctx, workspace) = test_ctx(&[("src/big.rs", &big)]);
		let replacement = "// ... rest of file ...\nfn a() {}\n";
		let result = WriteTool
			.execute(&ctx, json!({"path": "src/big.rs", "content": replacement}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert!(content.contains("omission placeholder detected"), "{content}");
		assert_eq!(file_text(&workspace, "src/big.rs").as_deref(), Some(replacement));
	}

	#[tokio::test]
	async fn creating_source_with_omission_does_not_warn() {
		let (ctx, _workspace) = test_ctx(&[]);
		let result = WriteTool
			.execute(&ctx, json!({"path": "src/new.rs", "content": "// ... existing code ...\n"}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		assert_eq!(result.content.as_deref(), Some("ok"));
		assert!(result.details.is_none(), "clean create keeps details None: {:?}", result.details);
	}

	#[tokio::test]
	async fn overwriting_markdown_with_placeholder_does_not_warn() {
		let (ctx, _workspace) = test_ctx(&[("README.md", "old\n")]);
		let result = WriteTool
			.execute(&ctx, json!({"path": "README.md", "content": "... rest of file ...\n"}))
			.await
			.expect("write executes");
		assert!(result.ok, "error: {:?}", result.error);
		let content = result.content.expect("content");
		assert_eq!(content, "ok");
		let details = result.details.expect("diff details");
		assert!(details.get("warnings").is_none(), "{details}");
	}
}
