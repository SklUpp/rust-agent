use std::{future::Future, pin::Pin, sync::Arc};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{
	args::{ensure_only_keys, optional_str, required_nonempty_str, truncate_text},
	domain::{ApiError, ErrorCode, Result},
	ports::{
		ArtifactStore, AskPort, CancelSignal, EvalKernelPort, FileSearch, GitPort, InternalUrlRouter,
		MemoryPort, SessionSearchPort, Shell, Tool, ToolConcurrency, ToolContext, ToolExecution,
		ToolProgress, WebFetchPort, WebSearchPort, Workspace, is_cancelled,
	},
};

/// Maximum subagent spawn nesting depth (PLAN Block C.4): a child at
/// this depth never gets the `task` tool in its registry subset.
pub const MAX_SPAWN_DEPTH: u32 = 2;

/// Default host-wide cap on concurrently running subagents.
pub const DEFAULT_MAX_CONCURRENT_SUBAGENTS: usize = 4;

/// Role of a session spawned through the `task` tool. `Main` is the
/// root session (never spawned through `task`); only `Explorer` and
/// `Reviewer` are accepted as `agent_type` parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentRole {
	Main,
	Explorer,
	Reviewer,
}

/// Read-only context-gathering subset: no writes, shell, or eval.
const EXPLORER_TOOL_NAMES: &[&str] = &[
	"read",
	"find",
	"glob",
	"grep",
	"ast_grep",
	"web_search",
	"web_fetch",
	"think",
	"session_search",
];

/// Read-only subset plus `git` (diff/log/show) for code review.
const REVIEWER_TOOL_NAMES: &[&str] = &[
	"read",
	"find",
	"glob",
	"grep",
	"ast_grep",
	"git",
	"think",
	"web_search",
	"web_fetch",
	"session_search",
];

impl AgentRole {
	/// Parse the model-facing `agent_type` parameter. `main` is
	/// intentionally rejected: it is not a spawnable role.
	pub fn parse_child(value: &str) -> Result<Self> {
		match value {
			"explorer" => Ok(Self::Explorer),
			"reviewer" => Ok(Self::Reviewer),
			other => Err(ApiError::invalid_request(format!(
				"unsupported agent_type: {other} (expected: explorer, reviewer)"
			))),
		}
	}

	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::Main => "main",
			Self::Explorer => "explorer",
			Self::Reviewer => "reviewer",
		}
	}

	/// Role system prompt compiled into the engine binary.
	#[must_use]
	pub const fn system_prompt(self) -> &'static str {
		match self {
			Self::Main => include_str!("../../prompts/system.md"),
			Self::Explorer => include_str!("../../prompts/explorer.md"),
			Self::Reviewer => include_str!("../../prompts/reviewer.md"),
		}
	}

	/// Tool names visible to a child at `child_depth`. At or past
	/// `max_depth` the `task` tool is excluded so recursion is bounded
	/// by the registry subset itself, not only by a runtime check.
	#[must_use]
	pub fn allowed_tool_names(self, child_depth: u32, max_depth: u32) -> Vec<String> {
		let mut names: Vec<&str> = match self {
			Self::Main => Vec::new(),
			Self::Explorer => EXPLORER_TOOL_NAMES.to_vec(),
			Self::Reviewer => REVIEWER_TOOL_NAMES.to_vec(),
		};
		if child_depth < max_depth {
			names.push("task");
		}
		names.into_iter().map(str::to_string).collect()
	}
}

/// Parent-session ports and workspace identity carried from the
/// invoking [`ToolContext`] so the child actor runs in the same
/// workspace bundle as its parent, never the host singleton defaults.
pub struct SubagentPorts {
	pub workspace:      Arc<dyn Workspace>,
	/// Canonical workspace id of the parent session.
	pub workspace_name: String,
	pub file_search:    Arc<dyn FileSearch>,
	pub shell:          Arc<dyn Shell>,
	pub ask:            Arc<dyn AskPort>,
	pub web_search:     Arc<dyn WebSearchPort>,
	pub web_fetch:      Arc<dyn WebFetchPort>,
	pub memory:         Arc<dyn MemoryPort>,
	pub eval_kernel:    Option<Arc<dyn EvalKernelPort>>,
	pub git:            Arc<dyn GitPort>,
	pub session_search: Arc<dyn SessionSearchPort>,
	pub artifact_store: Arc<dyn ArtifactStore>,
	pub internal_urls:  Arc<InternalUrlRouter>,
}

/// Request handed to the host spawner for one isolated child turn.
pub struct SubagentRequest {
	/// Parent session id (diagnostics and parent-scoped ports).
	pub parent_session_id: String,
	pub role:              AgentRole,
	pub prompt:            String,
	pub context:           Option<String>,
	/// Nesting depth assigned to the child TaskTool (parent depth + 1).
	pub spawn_depth:       u32,
	/// Fail-closed tool subset names for the child registry.
	pub allowed_tools:     Vec<String>,
	/// `TaskTool` instance at `spawn_depth` when the subset includes
	/// `task`; `None` at the depth limit.
	pub child_task:        Option<Arc<dyn Tool>>,
	pub cancel:            CancelSignal,
	/// Parent live-progress sink; child tool lines arrive prefixed
	/// `[<child-id>] <tool>`.
	pub progress:          ToolProgress,
	/// Parent session ports/workspace bundle for the child actor.
	pub ports:             SubagentPorts,
	/// Concurrency slot acquired for this spawn; the spawner's detached
	/// supervisor releases it only after child cleanup completes.
	pub permit:            OwnedSemaphorePermit,
}

/// Host seam that runs one isolated child session turn and returns its
/// final assistant text. Implemented by `AppHost`; tests can inject a
/// stub.
#[async_trait]
pub trait SubagentSpawner: Send + Sync {
	async fn spawn(&self, request: SubagentRequest) -> Result<String>;
}

/// Cancel-safe subagent concurrency gate. Overflow is rejected
/// immediately (no queue): the `task` call fails with a structured
/// error instead of piling up child actors on low-RAM devices.
pub struct SubagentSemaphore {
	permits: Arc<Semaphore>,
	max:     usize,
}

impl SubagentSemaphore {
	#[must_use]
	pub fn new(max: usize) -> Self {
		let max = max.max(1);
		Self { permits: Arc::new(Semaphore::new(max)), max }
	}

	/// Try to claim one slot without waiting; rejects when all slots
	/// are occupied.
	pub fn try_acquire(&self) -> Result<OwnedSemaphorePermit> {
		Arc::clone(&self.permits).try_acquire_owned().map_err(|_| {
			ApiError::new(
				ErrorCode::Unavailable,
				format!(
					"subagent concurrency limit reached (max {}); retry after a running subagent \
					 finishes",
					self.max
				),
			)
		})
	}
}

/// `task` tool: spawns a fresh-context read-only subagent (`explorer` or
/// `reviewer`) and returns its final assistant report. Constructed by
/// the host (`AppHost::tool_registry_port`) because it carries the
/// spawner seam, depth and shared semaphore; never part of
/// `default_registry()`.
pub struct TaskTool {
	depth:     u32,
	max_depth: u32,
	spawner:   Arc<dyn SubagentSpawner>,
	semaphore: Arc<SubagentSemaphore>,
}

impl TaskTool {
	#[must_use]
	pub fn new(
		depth: u32,
		max_depth: u32,
		spawner: Arc<dyn SubagentSpawner>,
		semaphore: Arc<SubagentSemaphore>,
	) -> Self {
		Self { depth, max_depth: max_depth.max(1), spawner, semaphore }
	}
}

struct TaskArgs {
	role:    AgentRole,
	prompt:  String,
	context: Option<String>,
}

fn depth_limit_message(max_depth: u32) -> String {
	format!(
		"subagent spawn depth limit reached (max {max_depth}): task tool is unavailable at this \
		 depth"
	)
}

fn parse_task_args(args: &Value, max_text_bytes: usize) -> Result<TaskArgs> {
	ensure_only_keys(args, &["agent_type", "prompt", "context"])?;
	let agent_type = required_nonempty_str(args, "agent_type")?;
	let role = AgentRole::parse_child(agent_type)?;
	let prompt = required_nonempty_str(args, "prompt")?;
	if prompt.len() > max_text_bytes {
		return Err(ApiError::invalid_request("prompt exceeds maximum size"));
	}
	let context = optional_str(args, "context")?;
	let context = match context {
		Some(text) => {
			if text.len() > max_text_bytes {
				return Err(ApiError::invalid_request("context exceeds maximum size"));
			}
			if prompt.len().saturating_add(text.len()) > max_text_bytes {
				return Err(ApiError::invalid_request("prompt and context exceed maximum size"));
			}
			Some(text.to_string())
		},
		None => None,
	};
	Ok(TaskArgs { role, prompt: prompt.to_string(), context })
}

impl TaskTool {
	async fn execute_spawn(
		&self,
		ctx: &ToolContext<'_>,
		role: AgentRole,
		prompt: String,
		context: Option<String>,
	) -> Result<ToolExecution> {
		if is_cancelled(&ctx.cancel) {
			return Err(ApiError::cancelled());
		}
		if self.depth >= self.max_depth {
			return Err(ApiError::invalid_request(depth_limit_message(self.max_depth)));
		}
		// Reject-on-overflow: the permit travels into the spawner's
		// detached supervisor and is released after child cleanup.
		let permit = self.semaphore.try_acquire()?;
		let child_depth = self.depth.saturating_add(1);
		let allowed_tools = role.allowed_tool_names(child_depth, self.max_depth);
		let child_task = allowed_tools.iter().any(|name| name == "task").then(|| {
			Arc::new(TaskTool {
				depth:     child_depth,
				max_depth: self.max_depth,
				spawner:   Arc::clone(&self.spawner),
				semaphore: Arc::clone(&self.semaphore),
			}) as Arc<dyn Tool>
		});
		let request = SubagentRequest {
			parent_session_id: ctx.session_id.clone(),
			role,
			prompt,
			context,
			spawn_depth: child_depth,
			allowed_tools,
			child_task,
			cancel: ctx.cancel.clone(),
			progress: ctx.progress.clone(),
			ports: SubagentPorts {
				workspace:      Arc::clone(&ctx.workspace),
				workspace_name: ctx.workspace_name.clone(),
				file_search:    Arc::clone(&ctx.file_search),
				shell:          Arc::clone(&ctx.shell),
				ask:            Arc::clone(&ctx.ask),
				web_search:     Arc::clone(&ctx.web_search),
				web_fetch:      Arc::clone(&ctx.web_fetch),
				memory:         Arc::clone(&ctx.memory),
				eval_kernel:    ctx.eval_kernel.clone(),
				git:            Arc::clone(&ctx.git),
				session_search: Arc::clone(&ctx.session_search),
				artifact_store: Arc::clone(&ctx.artifact_store),
				internal_urls:  Arc::clone(&ctx.internal_urls),
			},
			permit,
		};
		let report = self.spawner.spawn(request).await?;
		let (text, truncated) = truncate_text(&report, ctx.limits.max_output_bytes);
		Ok(ToolExecution::success(text, truncated))
	}
}

impl Tool for TaskTool {
	fn name(&self) -> &str {
		"task"
	}

	fn description(&self) -> &str {
		"Spawn a read-only subagent in a fresh context and return its final report. `explorer` is \
		 the fast search/read role; `reviewer` adds git diff/log/show for code review. Read-only; \
		 use only for self-contained research or review work."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"agent_type": {
					"type": "string",
					"enum": ["explorer", "reviewer"],
					"description": "Subagent role: explorer (fast read-only search/read) or reviewer (read-only + git diff)"
				},
				"prompt": {
					"type": "string",
					"description": "Self-contained task for the subagent to perform and report on"
				},
				"context": {
					"type": "string",
					"description": "Optional extra context prepended to the subagent task"
				}
			},
			"required": ["agent_type", "prompt"],
			"additionalProperties": false
		})
	}

	fn summarize(&self, args: &Value) -> String {
		let role = args
			.get("agent_type")
			.and_then(Value::as_str)
			.unwrap_or("?");
		let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
		format!("task {role}: {prompt}")
	}

	fn concurrency(&self) -> ToolConcurrency {
		ToolConcurrency::Shared
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		parse_task_args(args, max_text_bytes).map(|_| ())
	}

	fn execute<'a>(
		&'a self,
		ctx: &'a ToolContext<'a>,
		args: Value,
	) -> Pin<Box<dyn Future<Output = Result<ToolExecution>> + Send + 'a>> {
		Box::pin(async move {
			let TaskArgs { role, prompt, context } =
				parse_task_args(&args, ctx.limits.max_text_bytes)?;
			self.execute_spawn(ctx, role, prompt, context).await
		})
	}
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use serde_json::json;
	use tokio::sync::watch;

	use super::{
		AgentRole, MAX_SPAWN_DEPTH, SubagentRequest, SubagentSemaphore, SubagentSpawner, TaskTool,
		depth_limit_message,
	};
	use crate::{
		domain::{ApiError, ErrorCode, Result},
		ports::{
			AstGrepOutput, CancelSignal, FileSearch, GlobOutput, GrepOutput, GrepRequest, Tool,
			ToolContext, ToolLimits, Workspace,
		},
	};

	struct StubWorkspace;

	#[async_trait::async_trait]
	impl Workspace for StubWorkspace {
		async fn read_text(
			&self,
			_path: &str,
			_offset: Option<i64>,
			_limit: Option<usize>,
		) -> Result<String> {
			Err(ApiError::internal("unused"))
		}

		async fn write_text(&self, _path: &str, _content: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}

		async fn edit_text(&self, _path: &str, _old: &str, _new: &str) -> Result<()> {
			Err(ApiError::internal("unused"))
		}
	}

	struct StubFileSearch;

	#[async_trait::async_trait]
	impl FileSearch for StubFileSearch {
		async fn list_files(
			&self,
			_pattern: Option<&str>,
			_sub_path: Option<&str>,
			_hidden: bool,
			_gitignore: bool,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<GlobOutput> {
			Ok(GlobOutput::default())
		}

		async fn grep_text(
			&self,
			_request: &GrepRequest,
			_cancel: CancelSignal,
		) -> Result<GrepOutput> {
			Ok(GrepOutput::default())
		}

		async fn ast_grep_text(
			&self,
			_pat: &str,
			_sub_path: Option<&str>,
			_skip: usize,
			_limit: usize,
			_cancel: CancelSignal,
		) -> Result<AstGrepOutput> {
			Ok(AstGrepOutput::default())
		}
	}

	struct UnusedSpawner;

	#[async_trait::async_trait]
	impl SubagentSpawner for UnusedSpawner {
		async fn spawn(&self, _request: SubagentRequest) -> Result<String> {
			Err(ApiError::internal("spawner should not be called"))
		}
	}

	fn task_tool(depth: u32) -> TaskTool {
		TaskTool::new(
			depth,
			MAX_SPAWN_DEPTH,
			Arc::new(UnusedSpawner),
			Arc::new(SubagentSemaphore::new(1)),
		)
	}

	#[test]
	fn child_subset_excludes_task_at_max_depth() {
		let task: Arc<dyn Tool> = Arc::new(task_tool(MAX_SPAWN_DEPTH - 1));
		let registry = crate::tools::default_registry().with_tool(task);
		for role in [AgentRole::Explorer, AgentRole::Reviewer] {
			let allowed = role.allowed_tool_names(MAX_SPAWN_DEPTH - 1, MAX_SPAWN_DEPTH);
			assert!(allowed.iter().any(|name| name == "task"), "{role:?}: {allowed:?}");
			let refs: Vec<&str> = allowed.iter().map(String::as_str).collect();
			let subset = registry.subset(&refs).expect("depth-1 subset resolves");
			assert!(subset.by_name("task").is_some());
			assert!(subset.by_name("read").is_some());

			let allowed_max = role.allowed_tool_names(MAX_SPAWN_DEPTH, MAX_SPAWN_DEPTH);
			assert!(!allowed_max.iter().any(|name| name == "task"), "{role:?}: {allowed_max:?}");
			let refs: Vec<&str> = allowed_max.iter().map(String::as_str).collect();
			let subset = registry.subset(&refs).expect("max-depth subset resolves");
			assert!(subset.by_name("task").is_none(), "task must be excluded at max depth");
			assert!(subset.by_name("read").is_some());
		}
	}

	#[tokio::test]
	async fn depth_error_message_is_pinned() {
		let tool = task_tool(MAX_SPAWN_DEPTH);
		let (_cancel_tx, cancel_rx) = watch::channel(false);
		let ctx = ToolContext::new(
			Arc::new(StubWorkspace),
			Arc::new(StubFileSearch),
			cancel_rx,
			ToolLimits::new(1024, 4096),
		);
		let error = tool
			.execute(&ctx, json!({"agent_type": "explorer", "prompt": "find the parser"}))
			.await
			.expect_err("spawning at max depth must fail");
		assert_eq!(error.code, ErrorCode::InvalidRequest);
		assert_eq!(
			error.message,
			"subagent spawn depth limit reached (max 2): task tool is unavailable at this depth"
		);
		assert_eq!(error.message, depth_limit_message(MAX_SPAWN_DEPTH));
	}

	#[tokio::test]
	async fn semaphore_rejects_overflow_without_queueing() {
		let semaphore = Arc::new(SubagentSemaphore::new(1));
		let held = semaphore.try_acquire().expect("first slot");
		let tool = TaskTool::new(0, MAX_SPAWN_DEPTH, Arc::new(UnusedSpawner), Arc::clone(&semaphore));
		let (_cancel_tx, cancel_rx) = watch::channel(false);
		let ctx = ToolContext::new(
			Arc::new(StubWorkspace),
			Arc::new(StubFileSearch),
			cancel_rx,
			ToolLimits::new(1024, 4096),
		);
		let error = tool
			.execute(&ctx, json!({"agent_type": "explorer", "prompt": "find the parser"}))
			.await
			.expect_err("second concurrent subagent must be rejected");
		assert_eq!(error.code, ErrorCode::Unavailable);
		assert_eq!(
			error.message,
			"subagent concurrency limit reached (max 1); retry after a running subagent finishes"
		);
		drop(held);
		let error = tool
			.execute(&ctx, json!({"agent_type": "explorer", "prompt": "find the parser"}))
			.await
			.expect_err("released slot reaches the spawner stub");
		assert_eq!(error.code, ErrorCode::Internal);
		assert_eq!(error.message, "spawner should not be called");
	}

	#[test]
	fn role_prompts_and_parsing_are_role_specific() {
		let explorer = AgentRole::Explorer.system_prompt();
		let reviewer = AgentRole::Reviewer.system_prompt();
		assert!(explorer.contains("Explorer"));
		assert!(reviewer.contains("Reviewer"));
		assert_ne!(explorer, reviewer);
		assert_eq!(AgentRole::Explorer.as_str(), "explorer");
		assert_eq!(AgentRole::Reviewer.as_str(), "reviewer");
		assert_eq!(AgentRole::parse_child("explorer").expect("explorer"), AgentRole::Explorer);
		assert_eq!(AgentRole::parse_child("reviewer").expect("reviewer"), AgentRole::Reviewer);
		assert!(AgentRole::parse_child("main").is_err());
		assert!(AgentRole::parse_child("unknown").is_err());
	}
}
