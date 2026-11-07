//! Session-scoped staged workspace file operations with explicit apply.
//!
//! Tools (`write`, `edit`, `ast_edit`) stage operations here as a [`FileOpsAction`]
//! instead of mutating the workspace directly. A later write to `xd://resolve`
//! executes the staged operations after verifying base bytes across all affected
//! files.

use std::{
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
	state::{AgentContext, ToolResult},
	tool::{ToolError, tool_result},
	tools::{
		CommitState, WorkspaceWriteError,
		commit_workspace_file, create_workspace_file,
		hashline::{self, SnapshotStore, canonical_key, format_header},
		pending::{ActionTier, PendingAction},
		read::normalize_snapshot_text,
	},
};

/// Operation kind for a staged file change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
	Create,
	Update,
	Delete,
	Move,
}

impl OpKind {
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Create => "create",
			Self::Update => "update",
			Self::Delete => "delete",
			Self::Move => "move",
		}
	}
}

/// A single prepared file operation with its captured base version.
#[derive(Debug, Clone)]
pub struct PreparedOp {
	pub kind: OpKind,
	pub path: PathBuf,
	pub display: String,
	/// Exact raw bytes of the file at staging time. `None` for Create.
	pub base: Option<Vec<u8>>,
	/// Content to write. Empty for Delete.
	pub content: Vec<u8>,
	/// Explicit Unix mode permissions, if requested or preserved from metadata.
	pub mode: Option<u32>,
	/// Rename target path for Move operations.
	pub rename_to: Option<PathBuf>,
	/// Rename target display string.
	pub rename_to_display: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AttemptWrites {
	pub written: Vec<String>,
	pub invalidated: Vec<String>,
}

/// A staged batch of file operations implementing [`PendingAction`].
pub struct FileOpsAction {
	source_tool: String,
	label: String,
	ops: Vec<PreparedOp>,
	snapshots: Arc<SnapshotStore>,
	attempts: Mutex<AttemptWrites>,
	extra_details: Option<Value>,
}

impl FileOpsAction {
	pub fn new(
		source_tool: impl Into<String>,
		label: impl Into<String>,
		ops: Vec<PreparedOp>,
		snapshots: Arc<SnapshotStore>,
	) -> Self {
		Self {
			source_tool: source_tool.into(),
			label: label.into(),
			ops,
			snapshots,
			attempts: Mutex::new(AttemptWrites::default()),
			extra_details: None,
		}
	}

	pub fn with_extra_details(mut self, extra: Value) -> Self {
		self.extra_details = Some(extra);
		self
	}

	pub fn ops(&self) -> &[PreparedOp] {
		&self.ops
	}

	fn partial_result(
		&self,
		message: String,
		written: &[String],
		invalidated: &[String],
		fresh_tags: &[String],
		partial: bool,
		stale: bool,
		failed_target: Option<String>,
	) -> ToolResult {
		let mut details = json!({
			"stale": stale,
			"partial": partial,
			"writtenFiles": written,
			"snapshotInvalidations": invalidated,
			"freshTags": fresh_tags,
		});
		if let Some(target) = failed_target {
			details["failedFile"] = json!(target.clone());
			details["failedTarget"] = json!(target);
		}
		if let Some(extra) = &self.extra_details {
			if let Some(obj) = details.as_object_mut() {
				if let Some(extra_obj) = extra.as_object() {
					for (k, v) in extra_obj {
						obj.insert(k.clone(), v.clone());
					}
				}
			}
		}
		let mut res = tool_result(message, true);
		res.details = Some(details);
		res
	}

	async fn commit_single_op(&self, op: &PreparedOp, token: &CancellationToken) -> Result<(), String> {
		if token.is_cancelled() {
			return Err("cancelled".to_string());
		}
		match op.kind {
			OpKind::Create => {
				if let Some(parent) = op.path.parent() {
					tokio::fs::create_dir_all(parent).await.map_err(|e| e.to_string())?;
				}
				create_workspace_file(&op.path, &op.content, token).map_err(|e| match e {
					WorkspaceWriteError::Cancelled => "cancelled".to_string(),
					WorkspaceWriteError::Message(msg) => msg,
				})
			}
			OpKind::Update => {
				if let Some(parent) = op.path.parent() {
					tokio::fs::create_dir_all(parent).await.map_err(|e| e.to_string())?;
				}
				let commit_state = Arc::new(Mutex::new(CommitState::default()));
				commit_workspace_file(
					&op.path,
					&op.content,
					Some(&self.snapshots),
					token,
					&commit_state,
				)
				.map_err(|e| match e {
					WorkspaceWriteError::Cancelled => "cancelled".to_string(),
					WorkspaceWriteError::Message(msg) => msg,
				})
			}
			OpKind::Delete => {
				let meta = tokio::fs::symlink_metadata(&op.path)
					.await
					.map_err(|e| format!("stat {}: {e}", op.display))?;
				if !meta.file_type().is_file() && !meta.file_type().is_symlink() {
					return Err(format!("{} is not a regular file or symlink", op.display));
				}
				tokio::fs::remove_file(&op.path)
					.await
					.map_err(|e| format!("delete {}: {e}", op.display))
			}
			OpKind::Move => {
				let dest = op
					.rename_to
					.as_ref()
					.ok_or_else(|| "missing rename destination".to_string())?;
				if let Some(parent) = dest.parent() {
					tokio::fs::create_dir_all(parent)
						.await
						.map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
				}
				create_workspace_file(dest, &op.content, token).map_err(|e| match e {
					WorkspaceWriteError::Cancelled => "cancelled".to_string(),
					WorkspaceWriteError::Message(msg) => msg,
				})?;
				tokio::fs::remove_file(&op.path)
					.await
					.map_err(|e| format!("Wrote destination but failed to remove source {}: {e} (partial move)", op.display))
			}
		}
	}
}

#[async_trait]
impl PendingAction for FileOpsAction {
	fn label(&self) -> &str {
		&self.label
	}

	fn source_tool(&self) -> &str {
		&self.source_tool
	}

	fn tier(&self) -> Option<ActionTier> {
		Some(ActionTier::Write)
	}

	fn targets(&self) -> Vec<String> {
		let mut list = Vec::new();
		for op in &self.ops {
			list.push(op.display.clone());
			if let Some(dest) = &op.rename_to_display {
				list.push(dest.clone());
			}
		}
		list
	}

	async fn apply(&self, ctx: &AgentContext, _reason: &str) -> Result<ToolResult, ToolError> {
		if ctx.cancellation_token.is_cancelled() {
			return Err(ToolError::Aborted("File operations cancelled".to_string()));
		}

		// Gate 1: Check ALL affected files before any write begins
		let mut gate_failures = Vec::new();
		for op in &self.ops {
			if ctx.cancellation_token.is_cancelled() {
				return Err(ToolError::Aborted("File operations cancelled".to_string()));
			}
			match op.kind {
				OpKind::Create => {
					if tokio::fs::symlink_metadata(&op.path).await.is_ok() {
						gate_failures.push(format!("{}: file already exists", op.display));
					}
				}
				OpKind::Update => {
					match tokio::fs::read(&op.path).await {
						Ok(bytes) => {
							if let Some(base) = &op.base {
								if &bytes != base {
									gate_failures.push(format!("{}: content changed since preview", op.display));
								}
							}
						}
						Err(err) => gate_failures.push(format!("{}: {err}", op.display)),
					}
				}
				OpKind::Delete => {
					match tokio::fs::symlink_metadata(&op.path).await {
						Ok(meta) => {
							let ft = meta.file_type();
							if !ft.is_file() && !ft.is_symlink() {
								gate_failures.push(format!("{}: not a regular file or symlink", op.display));
							} else if let Some(base) = &op.base {
								match tokio::fs::read(&op.path).await {
									Ok(bytes) if &bytes == base => {},
									Ok(_) => gate_failures.push(format!("{}: content changed since preview", op.display)),
									Err(err) => gate_failures.push(format!("{}: {err}", op.display)),
								}
							}
						}
						Err(err) => gate_failures.push(format!("{}: {err}", op.display)),
					}
				}
				OpKind::Move => {
					if let Some(dest) = &op.rename_to {
						if tokio::fs::symlink_metadata(dest).await.is_ok() {
							let dest_name = op.rename_to_display.as_deref().unwrap_or("destination");
							gate_failures.push(format!("{dest_name}: destination already exists"));
						}
					}
					match tokio::fs::read(&op.path).await {
						Ok(bytes) => {
							if let Some(base) = &op.base {
								if &bytes != base {
									gate_failures.push(format!("{}: content changed since preview", op.display));
								}
							}
						}
						Err(err) => gate_failures.push(format!("{}: {err}", op.display)),
					}
				}
			}
		}

		if !gate_failures.is_empty() {
			let prior = self.attempts.lock().unwrap_or_else(|p| p.into_inner()).clone();
			let mut message = format!(
				"Preview is stale / no longer matches; this attempt applied nothing.\n{}",
				gate_failures.join("\n")
			);
			if !prior.written.is_empty() {
				message.push_str("\nPreviously written by this staged action: ");
				message.push_str(&prior.written.join(", "));
			}
			let mut result = tool_result(message, true);
			let mut details = json!({
				"stale": true,
				"partial": !prior.written.is_empty(),
				"gateFailures": gate_failures,
				"writtenFiles": prior.written,
				"snapshotInvalidations": prior.invalidated,
				"attemptWrittenFiles": [],
			});
			if let Some(extra) = &self.extra_details {
				if let Some(obj) = details.as_object_mut() {
					if let Some(extra_obj) = extra.as_object() {
						for (k, v) in extra_obj {
							obj.insert(k.clone(), v.clone());
						}
					}
				}
			}
			result.details = Some(details);
			return Ok(result);
		}

		let total_ops = self.ops.len();
		let mut written: Vec<String> = Vec::new();
		let mut invalidated: Vec<String> = Vec::new();
		let mut fresh_tags: Vec<String> = Vec::new();

		for op in &self.ops {
			if ctx.cancellation_token.is_cancelled() {
				return Ok(self.partial_result(
					format!("Cancelled after applying {} of {total_ops} operations; remaining operations were not performed.", written.len()),
					&written, &invalidated, &fresh_tags, !written.is_empty(), false, None,
				));
			}

			// Gate 2: narrow TOCTOU race window immediately before write
			match op.kind {
				OpKind::Create => {
					if tokio::fs::symlink_metadata(&op.path).await.is_ok() {
						return Ok(self.partial_result(
							format!("Cannot create {}: file was created concurrently. {} of {total_ops} operations were performed.", op.display, written.len()),
							&written, &invalidated, &fresh_tags, !written.is_empty(), true, Some(op.display.clone()),
						));
					}
				}
				OpKind::Update => {
					match tokio::fs::read(&op.path).await {
						Ok(bytes) => {
							if let Some(base) = &op.base {
								if &bytes != base {
									return Ok(self.partial_result(
										format!("Preview is stale / no longer matches at {} after {} of {total_ops} operations were performed. Remaining operations were not modified.", op.display, written.len()),
										&written, &invalidated, &fresh_tags, !written.is_empty(), true, Some(op.display.clone()),
									));
								}
							}
						}
						Err(err) => {
							return Ok(self.partial_result(
								format!("Cannot re-read {} before writing: {err}. {} of {total_ops} operations were performed.", op.display, written.len()),
								&written, &invalidated, &fresh_tags, !written.is_empty(), false, Some(op.display.clone()),
							));
						}
					}
				}
				OpKind::Delete => {
					if let Some(base) = &op.base {
						match tokio::fs::read(&op.path).await {
							Ok(bytes) if &bytes == base => {},
							Ok(_) => {
								return Ok(self.partial_result(
									format!("Preview is stale at {} after {} of {total_ops} operations. File content changed.", op.display, written.len()),
									&written, &invalidated, &fresh_tags, !written.is_empty(), true, Some(op.display.clone()),
								));
							}
							Err(err) => {
								return Ok(self.partial_result(
									format!("Cannot stat {} before deleting: {err}. {} of {total_ops} operations were performed.", op.display, written.len()),
									&written, &invalidated, &fresh_tags, !written.is_empty(), false, Some(op.display.clone()),
								));
							}
						}
					}
				}
				OpKind::Move => {
					if let Some(dest) = &op.rename_to {
						if tokio::fs::symlink_metadata(dest).await.is_ok() {
							let dest_name = op.rename_to_display.as_deref().unwrap_or("destination");
							return Ok(self.partial_result(
								format!("Cannot move to {dest_name}: destination already exists. {} of {total_ops} operations performed.", written.len()),
								&written, &invalidated, &fresh_tags, !written.is_empty(), true, Some(op.display.clone()),
							));
						}
					}
					if let Some(base) = &op.base {
						match tokio::fs::read(&op.path).await {
							Ok(bytes) if &bytes == base => {},
							_ => {
								return Ok(self.partial_result(
									format!("Source {} changed before move. {} of {total_ops} operations performed.", op.display, written.len()),
									&written, &invalidated, &fresh_tags, !written.is_empty(), true, Some(op.display.clone()),
								));
							}
						}
					}
				}
			}

			if ctx.cancellation_token.is_cancelled() {
				return Ok(self.partial_result(
					format!("Cancelled after applying {} of {total_ops} operations; remaining operations were not performed.", written.len()),
					&written, &invalidated, &fresh_tags, !written.is_empty(), false, None,
				));
			}

			match self.commit_single_op(op, &ctx.cancellation_token).await {
				Ok(()) => {
					written.push(op.display.clone());
					let key = canonical_key(&op.path);
					self.snapshots.invalidate(&key);
					invalidated.push(op.display.clone());

					{
						let mut attempts = self.attempts.lock().unwrap_or_else(|p| p.into_inner());
						attempts.written.push(op.display.clone());
						attempts.invalidated.push(op.display.clone());
					}

					let (record_path, record_bytes) = match op.kind {
						OpKind::Delete => (None, None),
						OpKind::Move => (op.rename_to.as_ref(), Some(&op.content)),
						OpKind::Create | OpKind::Update => (Some(&op.path), Some(&op.content)),
					};
					if let (Some(dest_p), Some(bytes)) = (record_path, record_bytes) {
						let dest_k = canonical_key(dest_p);
						let text = normalize_snapshot_text(bytes);
						let tag = self.snapshots.record_with_raw(&dest_k, bytes, &text, None);
						let display_p = op.rename_to_display.as_ref().unwrap_or(&op.display);
						fresh_tags.extend(tag.map(|t| format_header(display_p, &t)));
					}
				}
				Err(err) => {
					return Ok(self.partial_result(
						format!("Failed to apply {}: {err}. {} of {total_ops} operations were performed; remaining operations were not modified.", op.display, written.len()),
						&written,
						&invalidated,
						&fresh_tags,
						!written.is_empty(),
						false,
						Some(op.display.clone()),
					));
				}
			}
		}

		let mut message = format!("Applied {} staged file operation{}.", written.len(), if written.len() == 1 { "" } else { "s" });
		if !fresh_tags.is_empty() {
			message.push_str("\n\n");
			message.push_str(&fresh_tags.join("\n"));
		}
		let mut details = json!({
			"applied": true,
			"writtenFiles": written,
			"snapshotInvalidations": invalidated,
			"freshTags": fresh_tags,
		});
		if let Some(extra) = &self.extra_details {
			if let Some(obj) = details.as_object_mut() {
				if let Some(extra_obj) = extra.as_object() {
					for (k, v) in extra_obj {
						obj.insert(k.clone(), v.clone());
					}
				}
			}
		}
		let mut res = tool_result(message, false);
		res.details = Some(details);
		Ok(res)
	}

	async fn reject(&self, _ctx: &AgentContext, reason: &str) -> Result<ToolResult, ToolError> {
		let prior = self.attempts.lock().unwrap_or_else(|p| p.into_inner()).clone();
		let mut message = format!("Discarded: {}. Reason: {reason}", self.label());
		if !prior.written.is_empty() {
			message.push_str(&format!(
				" (Note: {} file(s) were previously written by an earlier attempt and remain modified: {})",
				prior.written.len(),
				prior.written.join(", ")
			));
		}
		let mut res = tool_result(message, false);
		res.details = Some(json!({
			"action": "discard",
			"reason": reason,
			"previouslyWritten": prior.written,
		}));
		Ok(res)
	}
}
