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
pub mod snapcompact;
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

/// Resolve a program against an explicit cwd and `PATH` environment. Relative
/// path-like programs (`./hook.sh`, `scripts/hook`) are resolved against the
/// caller's cwd before the executable check, matching how the child spawn would
/// resolve them. Android W^X hosts report a missing execute bit as EACCES, so
/// the preflight requires the executable bit and fails closed before spawn.
pub(crate) fn program_available(
	program: &str,
	cwd: Option<&std::path::Path>,
	path_env: Option<&std::ffi::OsStr>,
) -> bool {
	if program.is_empty() {
		return false;
	}
	let path = std::path::Path::new(program);
	if path.is_absolute() || program.contains(std::path::MAIN_SEPARATOR) || program.contains('/')
	{
		let resolved = match cwd {
			Some(cwd) if path.is_relative() => cwd.join(path),
			_ => path.to_path_buf(),
		};
		return is_executable(&resolved);
	}
	let Some(search) = path_env else {
		return false;
	};
	std::env::split_paths(search).any(|dir| is_executable(&dir.join(program)))
}

/// An existing non-directory file with at least one execute bit (Unix). On
/// non-Unix targets the executable-bit concept does not apply.
pub(crate) fn is_executable(path: &std::path::Path) -> bool {
	let Ok(metadata) = std::fs::metadata(path) else {
		return false;
	};
	if !metadata.is_file() {
		return false;
	}
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt as _;
		metadata.permissions().mode() & 0o111 != 0
	}
	#[cfg(not(unix))]
	{
		true
	}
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

#[cfg(test)]
mod tests {
	use std::path::Path;

	use super::{is_executable, program_available};

	#[test]
	fn preflight_rejects_missing_and_non_executable_programs() {
		let dir = std::env::temp_dir().join(format!(
			"omp-program-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.expect("clock")
				.as_nanos()
		));
		std::fs::create_dir_all(&dir).expect("temp dir");
		let script = dir.join("hook.sh");
		std::fs::write(&script, b"#!/bin/sh\n").expect("script");
		if cfg!(unix) {
			assert!(!is_executable(&script), "no execute bit");
			assert!(!program_available("./hook.sh", Some(&dir), None));
		}
		#[cfg(unix)]
		{
			use std::os::unix::fs::PermissionsExt as _;
			std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
				.expect("chmod");
			assert!(program_available("./hook.sh", Some(&dir), None));
		}
		assert!(!program_available("definitely-missing-omp-binary", Some(Path::new("/")), None));
		let _ = std::fs::remove_dir_all(&dir);
	}
}
