use std::{future::Future, pin::Pin, sync::Arc};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{
	args::{ensure_only_keys, optional_str, required_nonempty_str, truncate_text},
	domain::{ApiError, ErrorCode, ModelUsage, Result, TurnStatus},
	ports::{
		ArtifactStore, AskPort, CancelSignal, EmbeddingPort, EvalKernelPort, FileSearch, GitPort,
		InternalUrlRouter, MemoryPort, SessionSearchPort, Shell, Tool, ToolConcurrency, ToolContext,
		ToolExecution, ToolProgress, WebFetchPort, WebSearchPort, Workspace, is_cancelled,
		wait_cancelled,
	},
};

/// Maximum subagent spawn nesting depth (PLAN Block C.4): a child at
/// this depth never gets the `task` tool in its registry subset.
pub const MAX_SPAWN_DEPTH: u32 = 2;

/// Default host-wide cap on concurrently running subagents.
pub const DEFAULT_MAX_CONCURRENT_SUBAGENTS: usize = 4;

/// Turn step budget for an explorer child (PLAN Supplement 3 item 1.4).
/// The effective child cap is `min(role_cap, parent.max_steps)`.
pub const EXPLORER_MAX_STEPS: usize = 25;

/// Turn step budget for a reviewer child (PLAN Supplement 3 item 1.4).
/// The effective child cap is `min(role_cap, parent.max_steps)`.
pub const REVIEWER_MAX_STEPS: usize = 35;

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
/// Includes `git` (diff/log/show), `recall`, and `session_search`.
const EXPLORER_TOOL_NAMES: &[&str] =
	&["read", "glob", "grep", "ast_grep", "find", "git", "recall", "session_search"];

/// Reviewer shares the read-only subset (`git` supplies diff/log/show);
/// only the role prompt differs.
const REVIEWER_TOOL_NAMES: &[&str] = EXPLORER_TOOL_NAMES;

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
	pub embeddings:     Arc<dyn EmbeddingPort>,
	pub eval_kernel:    Option<Arc<dyn EvalKernelPort>>,
	pub git:            Arc<dyn GitPort>,
	pub session_search: Arc<dyn SessionSearchPort>,
	// MCP-excluded by design: child roles never name `mcp__*` tools
	// (`AgentRole::allowed_tool_names`), so subagents carry no live
	// `McpPort` either — Phase 8 (8.1–8.3) requires no inheritance.
	// The scheduler roster gate stays fail-closed if a future role
	// ever names one without a port.
	pub artifact_store: Arc<dyn ArtifactStore>,
	pub internal_urls:  Arc<InternalUrlRouter>,
}

/// Request handed to the host spawner for one isolated child turn.
pub struct SubagentRequest {
	/// Parent session id (diagnostics and parent-scoped ports).
	pub parent_session_id:     String,
	/// Parent turn's current model id (empty when unknown); roles inherit
	/// it when they have no more specific configured model.
	pub parent_model:          String,
	/// Effective `max_steps` of the invoking session, when known; the
	/// spawner caps the child by it so nested spawns cannot exceed the
	/// parent session's own step budget.
	pub parent_max_steps:      Option<usize>,
	/// Thinking level of the parent's current turn (Reviewer children
	/// inherit it when they run the same model).
	pub parent_thinking_level: Option<String>,
	pub role:                  AgentRole,
	pub prompt:                String,
	pub context:               Option<String>,
	/// Nesting depth assigned to the child TaskTool (parent depth + 1).
	pub spawn_depth:           u32,
	/// Fail-closed tool subset names for the child registry.
	pub allowed_tools:         Vec<String>,
	/// `TaskTool` instance at `spawn_depth` when the subset includes
	/// `task`; `None` at the depth limit.
	pub child_task:            Option<Arc<dyn Tool>>,
	pub cancel:                CancelSignal,
	/// Parent live-progress sink; child tool lines arrive prefixed
	/// `[<child-id>] <tool>`.
	pub progress:              ToolProgress,
	/// Parent session ports/workspace bundle for the child actor.
	pub ports:                 SubagentPorts,
	/// Concurrency slot acquired for this spawn; the spawner's detached
	/// supervisor releases it only after child cleanup completes.
	pub permit:                OwnedSemaphorePermit,
}

/// Result of one isolated child session turn returned by a spawner.
#[derive(Debug, Clone)]
pub struct SubagentOutcome {
	pub status:           TurnStatus,
	pub error:            Option<ApiError>,
	/// Final assistant text for a completed turn.
	pub text:             String,
	/// Best-effort latest assistant text captured when the turn did not
	/// complete (streamed deltas or the last completed assistant reply).
	pub partial_text:     String,
	/// Summed child model usage for the whole child turn.
	pub usage:            Option<ModelUsage>,
	/// Persisted child session id for drill-in; `None` for stub
	/// spawners that run no real child journal.
	pub child_session_id: Option<String>,
	/// True when the child session journal contains external
	/// content (web/MCP) and its report must taint the parent.
	pub external_content: bool,
}

/// Host seam that runs one isolated child session turn and returns its
/// outcome. Implemented by `AppHost`; tests can inject a stub.
#[async_trait]
pub trait SubagentSpawner: Send + Sync {
	async fn spawn(&self, request: SubagentRequest) -> Result<SubagentOutcome>;
}

/// How a `task` spawn behaves when every subagent slot is occupied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SubagentSemaphorePolicy {
	/// Low-RAM Android: fail the spawn immediately with `Unavailable`.
	#[default]
	Reject,
	/// Normal hosts: wait for a slot; cancellation while queued aborts
	/// without leaking a permit.
	Queue,
}

/// Cancel-safe subagent concurrency gate honoring the host's
/// [`SubagentSemaphorePolicy`].
pub struct SubagentSemaphore {
	permits: Arc<Semaphore>,
	max:     usize,
	policy:  SubagentSemaphorePolicy,
}

impl SubagentSemaphore {
	#[must_use]
	pub fn new(max: usize) -> Self {
		Self::with_policy(max, SubagentSemaphorePolicy::Reject)
	}

	#[must_use]
	pub fn with_policy(max: usize, policy: SubagentSemaphorePolicy) -> Self {
		let max = max.max(1);
		Self { permits: Arc::new(Semaphore::new(max)), max, policy }
	}

	fn overflow_error(&self) -> ApiError {
		ApiError::new(
			ErrorCode::Unavailable,
			format!(
				"subagent concurrency limit reached (max {}); retry after a running subagent finishes",
				self.max
			),
		)
	}

	/// Try to claim one slot without waiting; rejects when all slots
	/// are occupied.
	pub fn try_acquire(&self) -> Result<OwnedSemaphorePermit> {
		Arc::clone(&self.permits)
			.try_acquire_owned()
			.map_err(|_| self.overflow_error())
	}

	/// Acquire one slot under the host policy. `Queue` waits for a
	/// running subagent to finish, honoring `cancel` while queued
	/// (dropping the acquire future removes the waiter, so no permit
	/// leaks).
	pub async fn acquire(&self, cancel: &CancelSignal) -> Result<OwnedSemaphorePermit> {
		match self.policy {
			SubagentSemaphorePolicy::Reject => self.try_acquire(),
			SubagentSemaphorePolicy::Queue => {
				if is_cancelled(cancel) {
					return Err(ApiError::cancelled());
				}
				let mut cancel = cancel.clone();
				let acquire = Arc::clone(&self.permits).acquire_owned();
				tokio::pin!(acquire);
				tokio::select! {
					biased;
					_ = wait_cancelled(&mut cancel) => Err(ApiError::cancelled()),
					permit = &mut acquire => permit.map_err(|_| self.overflow_error()),
				}
			},
		}
	}
}

/// `task` tool: spawns a fresh-context read-only subagent (`explorer` or
/// `reviewer`) and returns its final assistant report. Constructed by
/// the host (`AppHost::tool_registry_port`) because it carries the
/// spawner seam, depth and shared semaphore; never part of
/// `default_registry()`.
pub struct TaskTool {
	depth:          u32,
	max_depth:      u32,
	spawner:        Arc<dyn SubagentSpawner>,
	semaphore:      Arc<SubagentSemaphore>,
	live_semaphore: Option<Arc<std::sync::RwLock<Arc<SubagentSemaphore>>>>,
}

impl TaskTool {
	#[must_use]
	pub fn new(
		depth: u32,
		max_depth: u32,
		spawner: Arc<dyn SubagentSpawner>,
		semaphore: Arc<SubagentSemaphore>,
	) -> Self {
		Self { depth, max_depth, spawner, semaphore, live_semaphore: None }
	}

	/// Host-constructed variant whose concurrency gate follows live config
	/// reloads (existing actors see a replaced semaphore on the next spawn).
	#[must_use]
	pub fn new_live(
		depth: u32,
		max_depth: u32,
		spawner: Arc<dyn SubagentSpawner>,
		live_semaphore: Arc<std::sync::RwLock<Arc<SubagentSemaphore>>>,
	) -> Self {
		let semaphore = Arc::clone(
			&live_semaphore
				.read()
				.unwrap_or_else(std::sync::PoisonError::into_inner),
		);
		Self { depth, max_depth, spawner, semaphore, live_semaphore: Some(live_semaphore) }
	}

	fn semaphore(&self) -> Arc<SubagentSemaphore> {
		self
			.live_semaphore
			.as_ref()
			.map(|live| {
				Arc::clone(
					&*live
						.read()
						.unwrap_or_else(std::sync::PoisonError::into_inner),
				)
			})
			.unwrap_or_else(|| Arc::clone(&self.semaphore))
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
		// The permit travels into the spawner's detached supervisor and
		// is released after child cleanup; Reject fails fast, Queue waits
		// cancellably. Nested spawns (depth > 0) never queue: ancestor
		// permits are held by their own supervisors for the whole child
		// turn, so queued descendants could self-deadlock until the
		// finish-wait timeout.
		let permit = if self.depth > 0 {
			self.semaphore().try_acquire()?
		} else {
			self.semaphore().acquire(&ctx.cancel).await?
		};
		let child_depth = self.depth.saturating_add(1);
		let allowed_tools = role.allowed_tool_names(child_depth, self.max_depth);
		let child_task = allowed_tools.iter().any(|name| name == "task").then(|| {
			Arc::new(TaskTool {
				depth:          child_depth,
				max_depth:      self.max_depth,
				spawner:        Arc::clone(&self.spawner),
				semaphore:      self.semaphore(),
				live_semaphore: self.live_semaphore.as_ref().map(Arc::clone),
			}) as Arc<dyn Tool>
		});
		let request = SubagentRequest {
			parent_session_id: ctx.session_id.clone(),
			parent_model: ctx.model.clone(),
			parent_max_steps: ctx.session_max_steps,
			parent_thinking_level: ctx.thinking_level.clone(),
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
				embeddings:     Arc::clone(&ctx.embeddings),
				eval_kernel:    ctx.eval_kernel.clone(),
				git:            Arc::clone(&ctx.git),
				session_search: Arc::clone(&ctx.session_search),

				artifact_store: Arc::clone(&ctx.artifact_store),
				internal_urls:  Arc::clone(&ctx.internal_urls),
			},
			permit,
		};
		let outcome = self.spawner.spawn(request).await?;
		let usage = outcome.usage;
		let child_external = outcome.external_content;
		let child_session_id = outcome.child_session_id.clone();
		let details = child_session_id
			.as_ref()
			.map(|id| json!({"child_session_id": id}));
		let (content, truncated) = match outcome.status {
			TurnStatus::Completed => truncate_text(&outcome.text, ctx.limits.max_output_bytes),
			TurnStatus::Cancelled | TurnStatus::Failed => {
				if outcome.partial_text.trim().is_empty() {
					let error = match outcome.status {
						TurnStatus::Cancelled => ApiError::cancelled(),
						_ => outcome
							.error
							.unwrap_or_else(|| ApiError::internal("subagent turn failed")),
					};
					return Ok(ToolExecution::failed(error)
						.with_usage(usage)
						.with_external_content(child_external)
						.with_details(details.clone()));
				}
				let reason = outcome
					.error
					.map(|error| error.message)
					.filter(|message| !message.trim().is_empty())
					.unwrap_or_else(|| match outcome.status {
						TurnStatus::Cancelled => "cancelled".to_string(),
						_ => "failed".to_string(),
					});
				let envelope = format!("[subagent incomplete: {reason}] {}", outcome.partial_text);
				truncate_text(&envelope, ctx.limits.max_output_bytes)
			},
		};
		Ok(ToolExecution::success(content, truncated)
			.with_usage(usage)
			.with_external_content(child_external)
			.with_details(details))
	}
}

impl Tool for TaskTool {
	fn name(&self) -> &str {
		"task"
	}

	fn description(&self) -> &str {
		"Spawn a read-only subagent in a fresh context and return its final report. `explorer` is \
		 the fast search/read role; `reviewer` is the critical review role with the same read-only + \
		 git subset. Read-only; use only for self-contained research or review work."
	}

	fn schema(&self) -> Value {
		json!({
			"type": "object",
			"properties": {
				"agent_type": {
					"type": "string",
					"enum": ["explorer", "reviewer"],
					"description": "Subagent role"
				},
				"prompt": {
					"type": "string",
					"description": "Task the subagent should perform"
				},
				"context": {
					"type": "string",
					"description": "Optional context prepended to the task"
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
		AgentRole, EXPLORER_MAX_STEPS, MAX_SPAWN_DEPTH, REVIEWER_MAX_STEPS, SubagentOutcome,
		SubagentRequest, SubagentSemaphore, SubagentSemaphorePolicy, SubagentSpawner, TaskTool,
		depth_limit_message,
	};
	use crate::{
		domain::{ApiError, ErrorCode, Result, TurnStatus},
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
		async fn spawn(&self, _request: SubagentRequest) -> Result<SubagentOutcome> {
			Err(ApiError::internal("spawner should not be called"))
		}
	}

	struct FixedSpawner(SubagentOutcome);

	#[async_trait::async_trait]
	impl SubagentSpawner for FixedSpawner {
		async fn spawn(&self, _request: SubagentRequest) -> Result<SubagentOutcome> {
			Ok(self.0.clone())
		}
	}

	struct RecordingSpawner(Arc<std::sync::Mutex<Vec<Option<usize>>>>);

	#[async_trait::async_trait]
	impl SubagentSpawner for RecordingSpawner {
		async fn spawn(&self, request: SubagentRequest) -> Result<SubagentOutcome> {
			self
				.0
				.lock()
				.expect("record")
				.push(request.parent_max_steps);
			Ok(SubagentOutcome {
				status:           TurnStatus::Completed,
				error:            None,
				text:             "done".to_string(),
				partial_text:     String::new(),
				usage:            None,
				child_session_id: None,
				external_content: false,
			})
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
	fn role_subsets_match_spec_exactly() {
		let expected: Vec<String> =
			["read", "glob", "grep", "ast_grep", "find", "git", "recall", "session_search"]
				.iter()
				.map(|name| (*name).to_string())
				.collect();
		for role in [AgentRole::Explorer, AgentRole::Reviewer] {
			let at_limit = role.allowed_tool_names(MAX_SPAWN_DEPTH, MAX_SPAWN_DEPTH);
			assert_eq!(at_limit, expected, "{role:?} subset");
			for excluded in ["web_search", "web_fetch", "think", "write", "bash", "eval"] {
				assert!(
					!at_limit.iter().any(|name| name == excluded),
					"{role:?} must not include {excluded}: {at_limit:?}"
				);
			}
			let mut below_limit = role.allowed_tool_names(MAX_SPAWN_DEPTH - 1, MAX_SPAWN_DEPTH);
			assert_eq!(below_limit.pop().as_deref(), Some("task"));
			assert_eq!(below_limit, expected, "{role:?} subset below depth limit");
		}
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

	#[tokio::test]
	async fn queue_policy_waits_for_slot_then_runs() {
		let semaphore = Arc::new(SubagentSemaphore::with_policy(1, SubagentSemaphorePolicy::Queue));
		let (_tx, rx) = watch::channel(false);
		let held = semaphore.acquire(&rx).await.expect("first slot");
		let second_semaphore = Arc::clone(&semaphore);
		let second_cancel = rx.clone();
		let waiter = tokio::spawn(async move { second_semaphore.acquire(&second_cancel).await });
		tokio::task::yield_now().await;
		assert!(!waiter.is_finished(), "second acquire must wait while first holds the slot");
		drop(held);
		let permit = waiter
			.await
			.expect("join")
			.expect("second slot after release");
		drop(permit);
	}

	#[tokio::test]
	async fn queue_policy_cancel_while_queued_errors_without_leak() {
		let semaphore = Arc::new(SubagentSemaphore::with_policy(1, SubagentSemaphorePolicy::Queue));
		let (_hold_tx, hold_rx) = watch::channel(false);
		let held = semaphore.acquire(&hold_rx).await.expect("first slot");
		let (cancel_tx, cancel_rx) = watch::channel(false);
		let second_semaphore = Arc::clone(&semaphore);
		let waiter = tokio::spawn(async move { second_semaphore.acquire(&cancel_rx).await });
		tokio::task::yield_now().await;
		assert!(!waiter.is_finished(), "second acquire waits while first holds the slot");
		cancel_tx.send(true).expect("send cancel");
		let error = waiter
			.await
			.expect("join")
			.expect_err("queued acquire cancelled");
		assert_eq!(error.code, ErrorCode::Cancelled);
		drop(held);
		let (_tx, rx) = watch::channel(false);
		let permit = semaphore
			.acquire(&rx)
			.await
			.expect("permit returned after cancel");
		drop(permit);
	}

	#[tokio::test]
	async fn nested_spawn_under_queue_policy_rejects_instead_of_queueing() {
		let semaphore = Arc::new(SubagentSemaphore::with_policy(1, SubagentSemaphorePolicy::Queue));
		let (_hold_tx, hold_rx) = watch::channel(false);
		let _held = semaphore.acquire(&hold_rx).await.expect("first slot");
		// Depth-1 (nested) spawns must fail fast: queueing behind the
		// ancestor's own permit would self-deadlock until timeout.
		let tool = TaskTool::new(1, MAX_SPAWN_DEPTH, Arc::new(UnusedSpawner), Arc::clone(&semaphore));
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
			.expect_err("nested spawn must reject, not queue");
		assert_eq!(error.code, ErrorCode::Unavailable);
	}

	#[tokio::test]
	async fn spawn_request_carries_parent_session_max_steps() {
		let recorded = Arc::new(std::sync::Mutex::new(Vec::<Option<usize>>::new()));
		let tool = TaskTool::new(
			1,
			MAX_SPAWN_DEPTH,
			Arc::new(RecordingSpawner(Arc::clone(&recorded))),
			Arc::new(SubagentSemaphore::new(2)),
		);
		let (_tx, rx) = watch::channel(false);
		let mut ctx = ToolContext::new(
			Arc::new(StubWorkspace),
			Arc::new(StubFileSearch),
			rx,
			ToolLimits::new(1024, 4096),
		);
		// Depth-1 session already capped by its role (Explorer 25);
		// its reviewer grandchild must inherit that cap, not the host's.
		ctx.session_max_steps = Some(25);
		let execution = tool
			.execute(&ctx, json!({"agent_type": "reviewer", "prompt": "review the change"}))
			.await
			.expect("spawn ok");
		assert!(execution.ok, "{:?}", execution.error);
		let (_tx2, rx2) = watch::channel(false);
		let ctx2 = ToolContext::new(
			Arc::new(StubWorkspace),
			Arc::new(StubFileSearch),
			rx2,
			ToolLimits::new(1024, 4096),
		);
		let execution = tool
			.execute(&ctx2, json!({"agent_type": "reviewer", "prompt": "review the change"}))
			.await
			.expect("spawn ok");
		assert!(execution.ok, "{:?}", execution.error);
		assert_eq!(*recorded.lock().expect("record"), vec![Some(25), None]);
	}

	#[tokio::test]
	async fn incomplete_outcome_maps_to_salvage_envelope_or_error() {
		let partial = SubagentOutcome {
			status:           TurnStatus::Cancelled,
			error:            None,
			text:             String::new(),
			partial_text:     "partial findings".to_string(),
			usage:            None,
			child_session_id: None,
			external_content: false,
		};
		let tool = TaskTool::new(
			0,
			MAX_SPAWN_DEPTH,
			Arc::new(FixedSpawner(partial)),
			Arc::new(SubagentSemaphore::new(1)),
		);
		let (_cancel_tx, cancel_rx) = watch::channel(false);
		let ctx = ToolContext::new(
			Arc::new(StubWorkspace),
			Arc::new(StubFileSearch),
			cancel_rx,
			ToolLimits::new(1024, 4096),
		);
		let execution = tool
			.execute(&ctx, json!({"agent_type": "explorer", "prompt": "stall"}))
			.await
			.expect("salvage envelope");
		assert!(execution.ok);
		assert_eq!(
			execution.content.as_deref(),
			Some("[subagent incomplete: cancelled] partial findings")
		);
		let empty = SubagentOutcome {
			status:           TurnStatus::Cancelled,
			error:            None,
			text:             String::new(),
			partial_text:     String::new(),
			usage:            None,
			child_session_id: None,
			external_content: false,
		};
		let tool = TaskTool::new(
			0,
			MAX_SPAWN_DEPTH,
			Arc::new(FixedSpawner(empty)),
			Arc::new(SubagentSemaphore::new(1)),
		);
		let (_cancel_tx_empty, cancel_rx_empty) = watch::channel(false);
		let ctx = ToolContext::new(
			Arc::new(StubWorkspace),
			Arc::new(StubFileSearch),
			cancel_rx_empty,
			ToolLimits::new(1024, 4096),
		);
		let execution = tool
			.execute(&ctx, json!({"agent_type": "explorer", "prompt": "stall"}))
			.await
			.expect("empty partial is a failed execution carrying usage");
		assert!(!execution.ok);
		assert_eq!(execution.error.map(|error| error.code), Some(ErrorCode::Cancelled));
	}

	#[tokio::test]
	async fn subagent_external_content_taints_parent_result() {
		let outcome = SubagentOutcome {
			status:           TurnStatus::Completed,
			error:            None,
			text:             "report".to_string(),
			partial_text:     String::new(),
			usage:            None,
			child_session_id: None,
			external_content: true,
		};
		let tool = TaskTool::new(
			0,
			MAX_SPAWN_DEPTH,
			Arc::new(FixedSpawner(outcome)),
			Arc::new(SubagentSemaphore::new(1)),
		);
		let (_cancel_tx, cancel_rx) = watch::channel(false);
		let ctx = ToolContext::new(
			Arc::new(StubWorkspace),
			Arc::new(StubFileSearch),
			cancel_rx,
			ToolLimits::new(1024, 4096),
		);
		let execution = tool
			.execute(&ctx, json!({"agent_type": "explorer", "prompt": "fetch"}))
			.await
			.expect("task result");
		assert!(execution.external_content, "child taint must reach the parent journal");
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
		let config = crate::SubagentConfig::default();
		assert_eq!(config.role_soft_steps(AgentRole::Explorer), Some(EXPLORER_MAX_STEPS));
		assert_eq!(config.role_soft_steps(AgentRole::Reviewer), Some(REVIEWER_MAX_STEPS));
		assert_eq!(config.role_soft_steps(AgentRole::Main), None);
		assert!(EXPLORER_MAX_STEPS < REVIEWER_MAX_STEPS);
		assert_eq!(AgentRole::parse_child("explorer").expect("explorer"), AgentRole::Explorer);
		assert_eq!(AgentRole::parse_child("reviewer").expect("reviewer"), AgentRole::Reviewer);
		assert!(AgentRole::parse_child("main").is_err());
		assert!(AgentRole::parse_child("unknown").is_err());
	}

	#[test]
	fn subagent_caps_common_default_nested_override_and_clamps() {
		let mut config = crate::SubagentConfig::default();
		// Common default (25) applies to explorer; reviewer carries a
		// nested override (35) over the common value.
		assert_eq!(config.caps(AgentRole::Explorer, 100), Some((25, 38)));
		assert_eq!(config.caps(AgentRole::Reviewer, 100), Some((35, 53)));
		config.soft_steps = 10;
		assert_eq!(config.caps(AgentRole::Explorer, 100), Some((10, 15)));
		assert_eq!(config.caps(AgentRole::Reviewer, 100), Some((35, 53)));
		config.roles.explorer.soft_steps = Some(4);
		assert_eq!(config.caps(AgentRole::Explorer, 100), Some((4, 6)));
		// The parent budget squeezes soft and hard together.
		assert_eq!(config.caps(AgentRole::Reviewer, 20), Some((20, 20)));
		// Multiplier clamps to >= 1.0 (and non-finite falls back to 1.5).
		config.hard_step_multiplier = 0.5;
		assert_eq!(config.caps(AgentRole::Explorer, 100), Some((4, 4)));
		config.hard_step_multiplier = f32::NAN;
		assert_eq!(config.caps(AgentRole::Explorer, 100), Some((4, 6)));
		assert_eq!(config.caps(AgentRole::Main, 10), None);
		// Zero budgets rescue to 1 instead of a 0-step child.
		config.roles.explorer.soft_steps = Some(0);
		config.hard_step_multiplier = 1.5;
		assert_eq!(config.caps(AgentRole::Explorer, 100), Some((1, 2)));
		assert_eq!(config.caps(AgentRole::Explorer, 0), Some((1, 1)));
		config.hard_step_multiplier = f32::INFINITY;
		config.roles.explorer.soft_steps = Some(4);
		assert_eq!(config.caps(AgentRole::Explorer, 100), Some((4, 6)));
	}
}
