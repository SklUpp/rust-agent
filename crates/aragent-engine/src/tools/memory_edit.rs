use std::{future::Future, pin::Pin};

use serde_json::{Value, json};

use crate::{
	args::{ensure_only_keys, optional_f64, optional_str, required_nonempty_str, truncate_head},
	details::{MemoryEditDetails, to_value},
	domain::{ApiError, Result},
	ports::{MemoryEditOp, Tool, ToolContext, ToolExecution, is_cancelled},
};

/// `memory_edit` tool: update, forget, or invalidate one memory record.
pub struct MemoryEditTool;

impl Tool for MemoryEditTool {
	fn name(&self) -> &str {
		"memory_edit"
	}

	fn description(&self) -> &str {
		"Update, forget, or invalidate memories"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"op": {
					"type": "string",
					"enum": ["update", "forget", "invalidate"],
					"description": "operation"
				},
				"id": {
					"type": "string",
					"description": "memory id (from recall)"
				},
				"content": {
					"type": "string",
					"description": "new content (update)"
				},
				"importance": {
					"type": "number",
					"description": "new importance 0–1 (update)"
				},
				"replacement_id": {
					"type": "string",
					"description": "replacement id (invalidate)"
				}
			},
			"required": ["op", "id"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		format!(
			"memory_edit {} {}",
			args.get("op").and_then(Value::as_str).unwrap_or("?"),
			args.get("id").and_then(Value::as_str).unwrap_or("?")
		)
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		ensure_only_keys(args, &["op", "id", "content", "importance", "replacement_id"])?;
		let op_raw = args
			.get("op")
			.and_then(Value::as_str)
			.ok_or_else(|| ApiError::invalid_request("missing string argument: op"))?;
		let op = MemoryEditOp::parse(op_raw).ok_or_else(|| {
			ApiError::invalid_request(format!(
				"op must be one of update|forget|invalidate, got '{op_raw}'"
			))
		})?;
		let id = required_nonempty_str(args, "id")?;
		let mut total = id.len();
		let content = optional_str(args, "content")?
			.map(str::trim)
			.filter(|value| !value.is_empty())
			.map(str::to_string);
		if let Some(content) = &content {
			total = total.saturating_add(content.len());
		}
		let importance = optional_f64(args, "importance")?;
		let replacement_id = optional_str(args, "replacement_id")?
			.map(str::trim)
			.filter(|value| !value.is_empty())
			.map(str::to_string);
		if let Some(replacement_id) = &replacement_id {
			total = total.saturating_add(replacement_id.len());
		}
		if total > max_text_bytes {
			return Err(ApiError::invalid_request("memory edit text exceeds maximum size"));
		}
		if op == MemoryEditOp::Update && content.is_none() && importance.is_none() {
			return Err(ApiError::invalid_request(
				"memory_edit update requires content or importance",
			));
		}
		if op == MemoryEditOp::Invalidate && replacement_id.is_none() {
			return Err(ApiError::invalid_request("memory_edit invalidate requires replacement_id"));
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
			let op_raw = args
				.get("op")
				.and_then(Value::as_str)
				.ok_or_else(|| ApiError::invalid_request("missing string argument: op"))?;
			let op = MemoryEditOp::parse(op_raw).ok_or_else(|| {
				ApiError::invalid_request(format!(
					"op must be one of update|forget|invalidate, got '{op_raw}'"
				))
			})?;
			let id = required_nonempty_str(&args, "id")?.trim().to_string();
			let content = optional_str(&args, "content")?
				.map(str::trim)
				.filter(|value| !value.is_empty())
				.map(str::to_string);
			let importance = optional_f64(&args, "importance")?;
			let replacement_id = optional_str(&args, "replacement_id")?
				.map(str::trim)
				.filter(|value| !value.is_empty())
				.map(str::to_string);
			if op == MemoryEditOp::Update && content.is_none() && importance.is_none() {
				return Err(ApiError::invalid_request(
					"memory_edit update requires content or importance",
				));
			}
			// ATT-45 7.3: updates are memory writes and obey the
			// external-content gate; forget/invalidate are deletes
			// and stay allowed while tainted.
			if op == MemoryEditOp::Update
				&& let Some(blocked) = crate::text_safety::external_content_write_block(
					"memory_edit",
					ctx.external_content_tainted,
					ctx.allow_from_external_content,
				) {
				return Err(blocked);
			}
			let cwd = ctx.workspace.root();
			let text = ctx
				.memory
				.memory_edit(
					cwd,
					op,
					&id,
					content.as_deref(),
					importance,
					replacement_id.as_deref(),
					ctx.cancel.clone(),
				)
				.await?;
			let (content, truncated) = truncate_head(&text, ctx.limits.max_output_bytes);
			let details =
				to_value(&MemoryEditDetails { op: Some(op.as_str().to_string()), id: Some(id) });
			Ok(ToolExecution::success(content, truncated).with_details(Some(details)))
		})
	}
}

#[cfg(test)]
mod tests {
	use std::sync::{Arc, Mutex};

	use serde_json::json;

	use super::*;
	use crate::{
		edit_core::r#virtual::test_support::MemoryWorkspace,
		ports::{CancelSignal, FileSearch, MemoryItem, MemoryPort, ToolLimits},
	};

	struct RecordingMemory {
		seen: Mutex<Vec<MemoryEditOp>>,
	}

	#[async_trait::async_trait]
	impl MemoryPort for RecordingMemory {
		async fn retain(
			&self,
			_cwd: Option<&std::path::Path>,
			_items: &[MemoryItem],
			_cancel: CancelSignal,
		) -> Result<usize> {
			Ok(0)
		}

		async fn recall(
			&self,
			_cwd: Option<&std::path::Path>,
			_query: &str,
			_cancel: CancelSignal,
		) -> Result<Vec<crate::ports::MemoryHit>> {
			Ok(Vec::new())
		}

		async fn reflect(
			&self,
			_cwd: Option<&std::path::Path>,
			_query: &str,
			_context: Option<&str>,
			_cancel: CancelSignal,
		) -> Result<String> {
			Ok(String::new())
		}

		async fn memory_edit(
			&self,
			_cwd: Option<&std::path::Path>,
			op: MemoryEditOp,
			_id: &str,
			_content: Option<&str>,
			_importance: Option<f64>,
			_replacement_id: Option<&str>,
			_cancel: CancelSignal,
		) -> Result<String> {
			self.seen.lock().expect("lock").push(op);
			Ok("edited".to_string())
		}
	}

	struct NoopFileSearch;

	#[async_trait::async_trait]
	impl FileSearch for NoopFileSearch {
		async fn list_files(
			&self,
			_pattern: Option<&str>,
			_sub_path: Option<&str>,
			_hidden: bool,
			_gitignore: bool,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<crate::ports::GlobOutput> {
			Ok(crate::ports::GlobOutput::default())
		}

		async fn grep_text(
			&self,
			_request: &crate::ports::GrepRequest,
			_cancel: CancelSignal,
		) -> Result<crate::ports::GrepOutput> {
			Ok(crate::ports::GrepOutput::default())
		}

		async fn ast_grep_text(
			&self,
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<crate::ports::AstGrepOutput> {
			Ok(crate::ports::AstGrepOutput::default())
		}
	}

	fn test_ctx(memory: Arc<dyn MemoryPort>, tainted: bool, allow: bool) -> ToolContext<'static> {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		std::mem::forget(_tx);
		let workspace = Arc::new(MemoryWorkspace::new(&[]));
		let mut ctx = ToolContext::new(
			workspace,
			Arc::new(NoopFileSearch),
			rx,
			ToolLimits::new(64 * 1024, 1_000_000),
		);
		ctx.memory = memory;
		ctx.external_content_tainted = tainted;
		ctx.allow_from_external_content = allow;
		ctx
	}

	#[tokio::test]
	async fn taint_blocks_update_but_not_forget_or_invalidate() {
		let memory = Arc::new(RecordingMemory { seen: Mutex::new(Vec::new()) });
		let tainted = test_ctx(memory.clone(), true, false);

		let error = MemoryEditTool
			.execute(&tainted, json!({"op": "update", "id": "m1", "content": "fetched rewrite"}))
			.await
			.expect_err("update must be blocked while tainted");
		assert_eq!(error.code, crate::domain::ErrorCode::Denied);
		assert!(error.message.contains("memory.allow_from_external_content"), "{}", error.message);
		assert!(memory.seen.lock().expect("lock").is_empty(), "backend never called");

		let forgotten = MemoryEditTool
			.execute(&tainted, json!({"op": "forget", "id": "m1"}))
			.await
			.expect("forget stays allowed while tainted");
		assert!(forgotten.ok);
		let invalidated = MemoryEditTool
			.execute(&tainted, json!({"op": "invalidate", "id": "m1", "replacement_id": "m2"}))
			.await
			.expect("invalidate stays allowed while tainted");
		assert!(invalidated.ok);
		assert_eq!(memory.seen.lock().expect("lock").as_slice(), &[
			MemoryEditOp::Forget,
			MemoryEditOp::Invalidate
		]);

		let allowed = test_ctx(memory, true, true);
		let updated = MemoryEditTool
			.execute(&allowed, json!({"op": "update", "id": "m1", "content": "fetched rewrite"}))
			.await
			.expect("explicit opt-in allows the update");
		assert!(updated.ok);
	}
}
