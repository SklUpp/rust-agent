pub mod compaction;
pub mod dap;
pub mod delivery;
pub mod durable;
pub mod eval;
pub mod hooks;
pub mod lsp;
pub mod mailbox;
pub mod mcp;
#[path = "loop.rs"]
pub mod loop_module;
pub mod process_broker;
pub mod provider;
#[cfg(feature = "direct-providers")]
pub mod provider_anthropic;
#[cfg(feature = "direct-providers")]
pub mod provider_ollama;
pub mod security_primitives;
pub mod state;
pub mod subagent_advisor;
pub mod subagent_lifecycle;
pub mod supervisor;
pub mod task_persisted_revive;
pub mod tokenizer;
pub mod tool;
pub mod tools;
pub mod utok;
pub mod workspace_writer;
pub mod tls;

/// Resolve `program` the way `execvp` would: a path with a separator is used
/// as-is, otherwise each `PATH` entry is probed. Hosts without an external
/// shell (or without `git`) use this to fail closed with a typed unavailable
/// error instead of spawning and surfacing a raw ENOENT.
pub(crate) fn program_on_path(program: &str) -> bool {
	let path = std::path::Path::new(program);
	if path.is_absolute() || program.contains(std::path::MAIN_SEPARATOR) || program.contains('/') {
		return path.is_file();
	}
	let Some(search) = std::env::var_os("PATH") else {
		return false;
	};
	std::env::split_paths(&search).any(|dir| dir.join(program).is_file())
}

pub use compaction::{CompactionReport, Compactor};
// Aragent consumes these without a direct `pi-shell` dependency (its
// `Cargo.toml` stays pinned): the shell policy used by the approval gate and
// the recoverable-panic probe used by the crash reporter.
pub use pi_shell::panic_scope_active;
pub use pi_shell::policy as shell_policy;
pub use pi_shell::process::{KILL_SIGNAL, TERM_SIGNAL, kill_process_group};
pub use tls::{ensure_crypto_provider, http_client_builder, shared_rustls_config};
pub use durable::{
	ChildDurability, ChildDurabilityFactory, DURABILITY_ADMISSION_FAILURE_CODE,
	DURABILITY_FAILURE_CODE, DURABILITY_UNKNOWN_OUTCOME_CODE, DeliveredPeerMessage,
	DeliveredWorkerResult, DurableBoundary, DurableError, WorkerCompletionSink, WorkerIdentity,
};
pub use loop_module::{
	AgentError, AgentEvent, AgentLoop, AssistantGuard, InMemoryRewind, SteeringEvent,
	SteeringMode, TurnAck, TurnAckDecision, TurnAckRequest, TurnRewrite, TurnToolSelection,
	INTERRUPTED_TOOL_RESULT, UNLIMITED_TURNS, repair_tool_batch_boundary, tool_batch_end,
	image_parts_from_details, tool_image_parts_of,
};
pub use tokio_util::sync::CancellationToken;
pub use provider::{
	ChunkStream, ModelProvider, OpenAiChatRequest, OpenAiContent,
	OpenAiContentPart, OpenAiImageUrl, OpenAiMessage, OpenAiStreamOptions, OpenAiToolChoice,
	OpenAiToolChoiceFunction, OpenAiUsage, ProviderError, StreamAssembler, StreamBlockCursor,
	StreamBlockKind, StreamChunk, ToolCallDelta, ToolChoice, normalize_usage, parse_sse_line,
	sse_stream, to_openai_messages,
};
pub use provider::{empty_retry, oneshot_retry};
pub use provider::inject_stable_prefix_reminder;
pub use provider::timeout::{RequestTimeoutConfig, TimeoutProvider, is_timeout_error};
pub use state::{
	AcpClientBridge, AcpClientError, AgentConfig, AgentContext, AgentShell, AgentState,
	ApprovalHint, Attribution,
	CacheTtlUsage, ContentPart, ImagePart, Message, Role, ServerToolUsage, StopReason, TokenUsage,
	UsagePresence,
	StreamPartialConfig, ToolApprover, ToolCall, ToolResult, TurnResult, TurnStatus,
};
pub use tokenizer::Tokenizer;
pub use delivery::{BackgroundDelivery, BackgroundResultSink};
pub use supervisor::{
	CancelAttempt, ChildGuard, ChildRecord, ChildStatus, ChildToolSettings, DelegationLimits,
	Supervisor,
};
pub use tool::{Tool, ToolError};
pub use mailbox::{
	DEFAULT_IRC_TIMEOUT_MS, IrcMessage, MAIN_AGENT_ID, MAILBOX_CAP, Mailbox, MailboxWaiter,
	format_incoming,
};
pub use tools::{
	AskTool, AstGrepTool, BashArtifactSink, BashTool, CheckpointTool, EditTool, GithubTool,
	GlobTool, GrepTool, HubTool, InspectImageTool, MemoryEditOp, MemoryEditTool, MemoryHit,
	MemoryItem, MemoryToolBackend, PendingAction, PendingStore, REJECT_DEVICE_PATH,
	RESOLVE_DEVICE_PATH, ReadTool, RecallTool, ReflectTool, RetainTool, RewindTool, TaskTool,
	ThinkTool, TodoTool, VisionImage, VisionModelCaller, VisionResponse, WriteTool, YieldTool,
	registry::ToolRegistry, scheduler::ToolScheduler,
};
