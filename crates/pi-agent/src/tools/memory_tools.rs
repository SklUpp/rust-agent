//! Memory tools (`retain` / `recall` / `reflect` / `memory_edit`).
//!
//! Host injects a [`MemoryToolBackend`]; this module owns only the tool surface
//! and OMP-shaped schemas. Local store wiring lives in `aragent`.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};

use crate::state::{AgentContext, ToolResult};
use crate::tool::{
	Tool, ToolError, args_object, reject_unknown, require_non_empty_str, require_str, tool_result,
};

/// One retain item (content + optional source context).
#[derive(Debug, Clone, Copy)]
pub struct MemoryItem<'a> {
	pub content: &'a str,
	pub context: Option<&'a str>,
}

/// One recall hit returned to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryHit {
	pub id: String,
	pub body: String,
	pub context: Option<String>,
	pub scope: String,
}

/// `memory_edit` operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryEditOp {
	Update,
	Forget,
	Invalidate,
}

impl MemoryEditOp {
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Update => "update",
			Self::Forget => "forget",
			Self::Invalidate => "invalidate",
		}
	}

	pub fn parse(raw: &str) -> Option<Self> {
		match raw {
			"update" => Some(Self::Update),
			"forget" => Some(Self::Forget),
			"invalidate" => Some(Self::Invalidate),
			_ => None,
		}
	}
}

/// Backend-agnostic memory operations for the four tools.
#[async_trait]
pub trait MemoryToolBackend: Send + Sync {
	async fn retain(
		&self,
		items: &[MemoryItem<'_>],
		ctx: &AgentContext,
	) -> Result<usize, ToolError>;

	async fn recall(
		&self,
		query: &str,
		ctx: &AgentContext,
	) -> Result<Vec<MemoryHit>, ToolError>;

	async fn reflect(
		&self,
		query: &str,
		context: Option<&str>,
		ctx: &AgentContext,
	) -> Result<String, ToolError>;

	async fn memory_edit(
		&self,
		op: MemoryEditOp,
		id: &str,
		content: Option<&str>,
		importance: Option<f64>,
		replacement_id: Option<&str>,
		ctx: &AgentContext,
	) -> Result<String, ToolError>;
}

fn format_hits(hits: &[MemoryHit]) -> String {
	if hits.is_empty() {
		return "No relevant memories found.".to_string();
	}
	let mut out = format!("Found {} {}:\n", hits.len(), if hits.len() == 1 { "memory" } else { "memories" });
	for hit in hits {
		out.push_str(&format!("- [{}] [{}] {}\n", hit.id, hit.scope, hit.body.replace('\n', " ")));
		if let Some(context) = &hit.context {
			out.push_str(&format!("  context: {}\n", context.replace('\n', " ")));
		}
	}
	out
}

/// Store important facts in long-term memory.
pub struct RetainTool {
	backend: Arc<dyn MemoryToolBackend>,
}

impl RetainTool {
	#[must_use]
	pub fn new(backend: Arc<dyn MemoryToolBackend>) -> Self {
		Self { backend }
	}
}

#[async_trait]
impl Tool for RetainTool {
	fn name(&self) -> &str {
		"retain"
	}

	fn description(&self) -> &str {
		"Store important facts in long-term memory"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"items": {
					"type": "array",
					"minItems": 1,
					"description": "memories to retain",
					"items": {
						"type": "object",
						"properties": {
							"content": {
								"type": "string",
								"description": "information to remember"
							},
							"context": {
								"type": "string",
								"description": "source context"
							}
						},
						"required": ["content"],
						"additionalProperties": false
					}
				}
			},
			"required": ["items"],
			"additionalProperties": false
		})
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		if ctx.cancellation_token.is_cancelled() {
			return Err(ToolError::Aborted("retain aborted".into()));
		}
		let obj = args_object(args)?;
		reject_unknown(obj, &["items"])?;
		let items_val = obj
			.get("items")
			.and_then(Value::as_array)
			.ok_or_else(|| ToolError::InvalidArguments("'items' must be a non-empty array".into()))?;
		if items_val.is_empty() {
			return Err(ToolError::InvalidArguments("'items' must contain at least one entry".into()));
		}
		let mut owned: Vec<(String, Option<String>)> = Vec::with_capacity(items_val.len());
		for (index, item) in items_val.iter().enumerate() {
			let map = item.as_object().ok_or_else(|| {
				ToolError::InvalidArguments(format!("items[{index}] must be an object"))
			})?;
			reject_unknown(map, &["content", "context"])?;
			let content = require_non_empty_str(map, "content")?.to_string();
			let context = optional_string(map, "context")?;
			owned.push((content, context));
		}
		let items: Vec<MemoryItem<'_>> = owned
			.iter()
			.map(|(content, context)| MemoryItem {
				content: content.as_str(),
				context: context.as_deref(),
			})
			.collect();
		let count = self.backend.retain(&items, ctx).await?;
		let noun = if count == 1 { "memory" } else { "memories" };
		let mut result = tool_result(format!("{count} {noun} stored."), false);
		result.details = Some(json!({ "count": count }));
		Ok(result)
	}
}

/// Search memory for relevant prior context.
pub struct RecallTool {
	backend: Arc<dyn MemoryToolBackend>,
}

impl RecallTool {
	#[must_use]
	pub fn new(backend: Arc<dyn MemoryToolBackend>) -> Self {
		Self { backend }
	}
}

#[async_trait]
impl Tool for RecallTool {
	fn name(&self) -> &str {
		"recall"
	}

	fn description(&self) -> &str {
		"Search memory for relevant prior context"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"query": {
					"type": "string",
					"description": "natural language search query"
				}
			},
			"required": ["query"],
			"additionalProperties": false
		})
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		if ctx.cancellation_token.is_cancelled() {
			return Err(ToolError::Aborted("recall aborted".into()));
		}
		let obj = args_object(args)?;
		reject_unknown(obj, &["query"])?;
		let query = require_non_empty_str(obj, "query")?;
		let hits = self.backend.recall(query, ctx).await?;
		let mut result = tool_result(format_hits(&hits), false);
		result.details = Some(json!({ "count": hits.len() }));
		Ok(result)
	}
}

/// Synthesize an answer from long-term memory.
pub struct ReflectTool {
	backend: Arc<dyn MemoryToolBackend>,
}

impl ReflectTool {
	#[must_use]
	pub fn new(backend: Arc<dyn MemoryToolBackend>) -> Self {
		Self { backend }
	}
}

#[async_trait]
impl Tool for ReflectTool {
	fn name(&self) -> &str {
		"reflect"
	}

	fn description(&self) -> &str {
		"Synthesize an answer from long-term memory"
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"query": {
					"type": "string",
					"description": "question to answer"
				},
				"context": {
					"type": "string",
					"description": "optional context"
				}
			},
			"required": ["query"],
			"additionalProperties": false
		})
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		if ctx.cancellation_token.is_cancelled() {
			return Err(ToolError::Aborted("reflect aborted".into()));
		}
		let obj = args_object(args)?;
		reject_unknown(obj, &["query", "context"])?;
		let query = require_non_empty_str(obj, "query")?;
		let context = optional_string(obj, "context")?;
		let text = self.backend.reflect(query, context.as_deref(), ctx).await?;
		Ok(tool_result(text, false))
	}
}

/// Update, forget, or invalidate memories.
pub struct MemoryEditTool {
	backend: Arc<dyn MemoryToolBackend>,
}

impl MemoryEditTool {
	#[must_use]
	pub fn new(backend: Arc<dyn MemoryToolBackend>) -> Self {
		Self { backend }
	}
}

#[async_trait]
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
					"description": "memory edit operation"
				},
				"id": {
					"type": "string",
					"description": "memory id from recall output"
				},
				"content": {
					"type": "string",
					"description": "replacement content for update"
				},
				"importance": {
					"type": "number",
					"description": "replacement importance for update (0–1)"
				},
				"replacement_id": {
					"type": "string",
					"description": "replacement memory id for invalidate"
				}
			},
			"required": ["op", "id"],
			"additionalProperties": false
		})
	}

	async fn execute(&self, args: &Value, ctx: &AgentContext) -> Result<ToolResult, ToolError> {
		if ctx.cancellation_token.is_cancelled() {
			return Err(ToolError::Aborted("memory_edit aborted".into()));
		}
		let obj = args_object(args)?;
		reject_unknown(obj, &["op", "id", "content", "importance", "replacement_id"])?;
		let op_raw = require_str(obj, "op")?;
		let op = MemoryEditOp::parse(op_raw).ok_or_else(|| {
			ToolError::InvalidArguments(format!(
				"op must be one of update|forget|invalidate, got '{op_raw}'"
			))
		})?;
		let id = require_non_empty_str(obj, "id")?;
		let content = optional_string(obj, "content")?;
		let importance = optional_f64(obj, "importance")?;
		let replacement_id = optional_string(obj, "replacement_id")?;
		if op == MemoryEditOp::Update && content.is_none() && importance.is_none() {
			return Err(ToolError::InvalidArguments(
				"memory_edit update requires content or importance".into(),
			));
		}
		let text = self
			.backend
			.memory_edit(
				op,
				id,
				content.as_deref(),
				importance,
				replacement_id.as_deref(),
				ctx,
			)
			.await?;
		Ok(tool_result(text, false))
	}
}

fn optional_string(
	map: &Map<String, Value>,
	key: &str,
) -> Result<Option<String>, ToolError> {
	match map.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => value
			.as_str()
			.map(|text| {
				let trimmed = text.trim();
				if trimmed.is_empty() {
					None
				} else {
					Some(trimmed.to_string())
				}
			})
			.ok_or_else(|| ToolError::InvalidArguments(format!("'{key}' must be a string"))),
	}
}

fn optional_f64(map: &Map<String, Value>, key: &str) -> Result<Option<f64>, ToolError> {
	match map.get(key) {
		None | Some(Value::Null) => Ok(None),
		Some(value) => value
			.as_f64()
			.map(Some)
			.ok_or_else(|| ToolError::InvalidArguments(format!("'{key}' must be a number"))),
	}
}
