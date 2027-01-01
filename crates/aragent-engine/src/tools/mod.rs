//! Migrated tools (Phases 2a/2b): all 23 builtin tools as
//! [`crate::ports::Tool`] impls over the port traits. Per-call state
//! (todo phases, staged ast_edit previews) arrives via the shared
//! `Arc<Mutex<…>>` handles on `ToolContext`.
mod apply_patch;
mod ask;
mod ast_edit;
mod ast_grep;
mod bash;
mod edit;
mod eval;
mod find;
mod git;
mod glob;
mod grep;
mod mcp;
mod memory_edit;
mod read;
mod recall;
mod reflect;
mod retain;
mod session_search;
mod task;
mod think;
mod todo;
mod web_fetch;
mod web_search;
mod write;

use std::sync::{Arc, LazyLock};

pub use apply_patch::ApplyPatchTool;
pub use ask::AskTool;
pub(crate) use ask::{format_ask_answers, parse_ask_questions};
pub use ast_edit::{AstEditTool, ByteEdit, StagedBatch, StagingStore};
pub(crate) use ast_edit::{
	execute_ast_edit_reject, execute_ast_edit_resolve, parse_ast_edit_ops, parse_ast_edit_paths,
};
pub use ast_grep::AstGrepTool;
pub use bash::BashTool;
pub use edit::EditTool;
pub use eval::EvalTool;
pub use find::FindTool;
pub use git::GitTool;
pub use glob::GlobTool;
pub use grep::GrepTool;
pub use mcp::{
	McpToolProxy, is_valid_mcp_exposed_name, mcp_exposed_name, mcp_tool_proxies,
	parse_mcp_exposed_name,
};
pub use memory_edit::MemoryEditTool;
pub use read::{ParsedTarget as ReadParsedTarget, ReadTool, TargetKind};
pub use recall::RecallTool;
pub use reflect::ReflectTool;
pub use retain::RetainTool;
use serde_json::Value;
pub use session_search::{SessionExportTool, SessionSearchTool};
pub use task::{
	AgentRole, DEFAULT_MAX_CONCURRENT_SUBAGENTS, EXPLORER_MAX_STEPS, MAX_SPAWN_DEPTH,
	REVIEWER_MAX_STEPS, SubagentOutcome, SubagentPorts, SubagentRequest, SubagentSemaphore,
	SubagentSemaphorePolicy, SubagentSpawner, TaskTool,
};
pub use think::ThinkTool;
pub use todo::TodoTool;
pub(crate) use todo::execute_todo_with_state;
pub use web_fetch::WebFetchTool;
pub use web_search::WebSearchTool;
pub use write::WriteTool;

use crate::{
	domain::{ApiError, Result},
	ports::{ToolLimits, ToolRegistry, ValidatedCall},
};

/// The migrated-tool registry, in definition order.
pub fn default_registry() -> ToolRegistry {
	ToolRegistry::new(vec![
		Arc::new(ReadTool),
		Arc::new(WriteTool),
		Arc::new(EditTool),
		Arc::new(ApplyPatchTool),
		Arc::new(BashTool),
		Arc::new(GlobTool),
		Arc::new(GrepTool),
		Arc::new(AstGrepTool),
		Arc::new(TodoTool),
		Arc::new(ThinkTool),
		Arc::new(WebSearchTool),
		Arc::new(AskTool),
		Arc::new(AstEditTool),
		Arc::new(EvalTool),
		Arc::new(GitTool),
		Arc::new(WebFetchTool),
		Arc::new(FindTool),
		Arc::new(RetainTool),
		Arc::new(RecallTool),
		Arc::new(ReflectTool),
		Arc::new(MemoryEditTool),
		Arc::new(SessionSearchTool),
		Arc::new(SessionExportTool),
	])
}

/// Process-wide shared registry (the migrated tools are stateless; all
/// per-call state arrives via `ToolContext`).
pub fn shared_registry() -> &'static ToolRegistry {
	static REGISTRY: LazyLock<ToolRegistry> = LazyLock::new(default_registry);
	&REGISTRY
}

/// Owned handle to a fresh full registry (host/test default for
/// per-actor injection; `shared_registry()` remains the borrowed
/// static used by validation helpers).
#[must_use]
pub fn shared_registry_arc() -> Arc<ToolRegistry> {
	Arc::new(default_registry())
}

/// Registry with dynamic MCP proxies appended after the builtins
/// (registration order is stable: builtins first, then host-exposed
/// MCP tools in host order). Duplicate exposed names keep the first
/// registration, matching [`ToolRegistry::new`].
#[must_use]
pub fn registry_with_mcp_tools(
	base: ToolRegistry,
	tools: Vec<crate::ports::McpExposedTool>,
) -> ToolRegistry {
	let mut registry = base;
	for proxy in crate::tools::mcp_tool_proxies(tools) {
		registry = registry.with_tool(proxy);
	}
	registry
}

/// Resolve and validate one tool call exactly once: object-shape
/// check, registry lookup, then the tool's own `validate` under
/// `limits`. There is no internal `ast_edit` `op` form: the write
/// tool handles `xd://resolve`/`xd://reject` directly over the
/// staging store, so an `op` arg fails `ast_edit`'s closed-schema
/// validation here at every depth.
pub(crate) fn prepare_call_with(
	registry: &ToolRegistry,
	name: &str,
	arguments: &Value,
	limits: ToolLimits,
) -> Result<ValidatedCall> {
	if !arguments.is_object() {
		return Err(ApiError::invalid_request("tool arguments must be an object"));
	}
	let tool = registry.by_name(name).ok_or_else(|| {
		let candidates: Vec<String> = registry
			.definitions()
			.into_iter()
			.map(|definition| definition.name)
			.collect();
		crate::args::unknown_tool_error(name, &candidates)
	})?;
	let parsed = tool.prepare(arguments, limits.max_text_bytes)?;
	Ok(ValidatedCall::new(tool, arguments.clone(), parsed, limits))
}

pub(crate) fn prepare_call(
	name: &str,
	arguments: &Value,
	limits: ToolLimits,
) -> Result<ValidatedCall> {
	prepare_call_with(shared_registry(), name, arguments, limits)
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use serde_json::{Value, json};

	use super::{
		MAX_SPAWN_DEPTH, SubagentOutcome, SubagentRequest, SubagentSemaphore, SubagentSpawner,
		TaskTool, default_registry, prepare_call,
	};
	use crate::{
		args::{approval_prompt_text, summarize_tool},
		domain::{ApiError, Result},
		ports::{
			AstGrepOutput, CancelSignal, FileSearch, GlobOutput, GrepOutput, GrepRequest,
			ToolConcurrency, ToolContext, ToolLimits, Workspace, tool_definitions,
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

	#[test]
	fn prepare_call_rejects_non_object_unknown_and_invalid_args() {
		let limits = ToolLimits::new(1024, 4096);
		assert_eq!(
			prepare_call("read", &json!("not-an-object"), limits)
				.err()
				.expect("non-object")
				.message,
			"tool arguments must be an object"
		);
		assert!(
			prepare_call("no_such_tool", &json!({}), limits)
				.err()
				.expect("unknown")
				.message
				.contains("unknown tool: no_such_tool")
		);
		assert!(prepare_call("read", &json!({}), limits).is_err(), "tool validate runs");
		// No internal ast_edit op form: `op` is an unknown key under
		// the closed ops/paths schema at every depth.
		assert!(prepare_call("ast_edit", &json!({"op": "resolve", "reason": "r"}), limits).is_err());
		assert!(
			prepare_call(
				"ast_edit",
				&json!({"ops": [{"pat": "a", "out": "b"}], "paths": ["a.txt"]}),
				limits
			)
			.is_ok()
		);
	}

	#[tokio::test]
	async fn validated_call_executes_with_prepared_arguments() {
		let limits = ToolLimits::new(1024, 4096);
		let call = prepare_call("bash", &json!({"command": "echo hi", "timeout": 12}), limits)
			.expect("prepare bash");
		assert_eq!(call.name(), "bash");
		assert_eq!(call.arguments(), &json!({"command": "echo hi", "timeout": 12}));
		assert!(matches!(
			call.parsed(),
			crate::ports::ParsedArgs::Bash { command, requested_timeout: Some(12), .. }
			if command == "echo hi"
		));
		let call = prepare_call("think", &json!({"thoughts": "hi"}), limits).expect("prepare think");
		assert_eq!(call.name(), "think");
		assert_eq!(call.arguments(), &json!({"thoughts": "hi"}));
		assert_eq!(call.limits(), limits);
		assert_eq!(call.concurrency(), ToolConcurrency::Shared);
		let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
		let ctx =
			ToolContext::new(Arc::new(StubWorkspace), Arc::new(StubFileSearch), cancel_rx, limits);
		let execution = call.execute(&ctx).await.expect("think executes");
		assert!(execution.ok);
		assert_eq!(execution.content.as_deref(), Some("------"));
	}

	fn closed(schema: &Value) -> bool {
		schema.get("additionalProperties") == Some(&Value::Bool(false))
	}

	#[test]
	fn tool_definitions_stay_within_schema_budget_and_are_closed() {
		// Cover the live Main roster (builtin registry + TaskTool as
		// added by AppHost), not just the 23 builtins.
		struct BudgetStubSpawner;
		#[async_trait::async_trait]
		impl SubagentSpawner for BudgetStubSpawner {
			async fn spawn(
				&self,
				_request: SubagentRequest,
			) -> crate::domain::Result<SubagentOutcome> {
				Err(crate::domain::ApiError::internal("budget test never spawns"))
			}
		}
		let task = Arc::new(TaskTool::new(
			0,
			MAX_SPAWN_DEPTH,
			Arc::new(BudgetStubSpawner),
			Arc::new(SubagentSemaphore::new(1)),
		));
		let definitions = default_registry().with_tool(task).definitions();
		let serialized = serde_json::to_string(&definitions).expect("serialize tool definitions");
		// Measured 13_531 bytes at introduction; budget = measured +
		// small headroom so schema growth fails loudly past ~70 bytes.
		assert!(
			serialized.len() <= 13_600,
			"live tool definitions must stay within 13_600 bytes, got {}",
			serialized.len()
		);
		for definition in &definitions {
			assert!(closed(&definition.parameters), "{} schema must be closed", definition.name);
		}
	}

	#[test]
	fn all_seventeen_schemas_closed_and_reject_unknown_args() {
		let registry = default_registry();
		let definitions = registry.definitions();
		assert_eq!(definitions.len(), 23, "23 builtin definitions");
		let names: Vec<&str> = definitions.iter().map(|d| d.name.as_str()).collect();
		assert_eq!(names, [
			"read",
			"write",
			"edit",
			"apply_patch",
			"bash",
			"glob",
			"grep",
			"ast_grep",
			"todo",
			"think",
			"web_search",
			"ask",
			"ast_edit",
			"eval",
			"git",
			"web_fetch",
			"find",
			"retain",
			"recall",
			"reflect",
			"memory_edit",
			"session_search",
			"session_export",
		]);

		for definition in &definitions {
			assert!(closed(&definition.parameters), "{} schema must be closed", definition.name);
		}

		// Nested object schemas are closed too.
		let ask = registry.by_name("ask").expect("ask tool");
		let ask_schema = ask.schema();
		let question = ask_schema
			.pointer("/properties/questions/items")
			.expect("question schema");
		assert!(closed(question), "ask question schema must be closed");
		let option = ask_schema
			.pointer("/properties/questions/items/properties/options/items")
			.expect("option schema");
		assert!(closed(option), "ask option schema must be closed");

		let ast_edit = registry.by_name("ast_edit").expect("ast_edit tool");
		let ops_item = ast_edit
			.schema()
			.pointer("/properties/ops/items")
			.expect("ops item schema")
			.clone();
		assert!(closed(&ops_item), "ast_edit ops item schema must be closed");

		let todo = registry.by_name("todo").expect("todo tool");
		let list_item = todo
			.schema()
			.pointer("/properties/list/items")
			.expect("list item schema")
			.clone();
		assert!(closed(&list_item), "todo list item schema must be closed");

		// Every tool rejects an unknown top-level key, naming it and
		// the accepted keys, on top of otherwise-valid minimal args.
		let minimal: [(&str, Value); 21] = [
			("read", json!({"path": "a.txt"})),
			("write", json!({"path": "a.txt", "content": "x"})),
			("edit", json!({"path": "a.txt", "old": "a", "new": "b"})),
			(
				"apply_patch",
				json!({"patch": "*** Begin Patch\n*** Add File: a.txt\n+x\n*** End Patch"}),
			),
			("bash", json!({"command": "ls"})),
			("glob", json!({"pattern": "*.rs"})),
			("grep", json!({"pattern": "x"})),
			("ast_grep", json!({"pat": "$A"})),
			("todo", json!({"op": "view"})),
			("think", json!({"thoughts": "t"})),
			("web_search", json!({"query": "q"})),
			(
				"ask",
				json!({"questions": [{"id": "q1", "question": "?", "options": [{"label": "Yes"}]}]}),
			),
			("ast_edit", json!({"ops": [{"pat": "a", "out": "b"}], "paths": ["a.txt"]})),
			("eval", json!({"language": "py", "code": "print(1)"})),
			("git", json!({"op": "info"})),
			("web_fetch", json!({"url": "https://example.com/a"})),
			("find", json!({"query": "needle"})),
			("retain", json!({"items": [{"content": "remember this"}]})),
			("recall", json!({"query": "remember"})),
			("reflect", json!({"query": "remember"})),
			("memory_edit", json!({"op": "forget", "id": "1"})),
		];
		for (name, valid) in minimal {
			let tool = registry.by_name(name).expect("tool");
			assert!(tool.validate(&valid, 1_000_000).is_ok(), "{name} minimal args must validate");
			let mut args = valid.as_object().expect("object").clone();
			args.insert("__bogus__".to_string(), json!(1));
			let error = tool
				.validate(&Value::Object(args), 1_000_000)
				.expect_err("unknown key must fail");
			assert!(error.message.contains("__bogus__"), "{name} error: {}", error.message);
			let schema = tool.schema();
			for key in schema["properties"].as_object().expect("properties").keys() {
				assert!(
					error.message.contains(key.as_str()),
					"{name} error must list accepted key {key}: {}",
					error.message
				);
			}
		}
	}

	#[test]
	fn summarize_matches_former_name_switch() {
		// Byte-identical to the args.rs name-match this replaces,
		// including missing/non-string fallbacks, per tool.
		let cases: [(&str, Value, &str); 24] = [
			("read", json!({"path": "a.txt"}), "read a.txt"),
			("write", json!({"path": "a.txt"}), "write a.txt"),
			("edit", json!({"path": "a.txt"}), "edit a.txt"),
			(
				"apply_patch",
				json!({"patch": "*** Begin Patch\n*** Add File: a.txt\n+x\n*** End Patch"}),
				"apply_patch [1 file(s)]",
			),
			("apply_patch", json!({}), "apply_patch"),
			("bash", json!({"command": "ls -la"}), "bash ls -la"),
			("glob", json!({"pattern": "*.rs"}), "glob *.rs"),
			("grep", json!({"pattern": "todo"}), "grep todo"),
			("ast_grep", json!({"pat": "$A"}), "ast_grep $A"),
			("todo", json!({"op": "init"}), "todo init"),
			("todo", json!({}), "todo view"),
			("todo", json!({"op": 1}), "todo view"),
			("think", json!({"thoughts": "hmm"}), "think"),
			("web_search", json!({"query": "rust"}), "web_search rust"),
			("web_fetch", json!({"url": "https://example.com/a"}), "web_fetch https://example.com/a"),
			("find", json!({"query": "needle"}), "find needle"),
			(
				"ask",
				json!({"questions": [{"question": "Which?"}, {"question": "When?"}]}),
				"ask [2 question(s)] Which?",
			),
			("ask", json!({}), "ask [0 question(s)] ?"),
			("ask", json!({"questions": "nope"}), "ask [0 question(s)] ?"),
			(
				"ast_edit",
				json!({"ops": [{}, {}], "paths": ["a", "b", "c"]}),
				"ast_edit [2 op(s) x 3 path(s)]",
			),
			("ast_edit", json!({}), "ast_edit [0 op(s) x 0 path(s)]"),
			("eval", json!({"language": "py"}), "eval py"),
			("read", json!({"path": 1}), "read ?"),
			("nope_tool", json!({"path": "a.txt"}), "nope_tool"),
		];
		for (name, args, expected) in cases {
			assert_eq!(summarize_tool(name, &args), expected, "{name} {args}");
		}

		// Caps unchanged: 160 for journal summaries, 2000 for the
		// approval prompt body.
		let long = json!({"command": "x".repeat(200)});
		let capped = summarize_tool("bash", &long);
		assert!(capped.ends_with("\n… [truncated]"), "{capped}");
		assert_eq!(capped.len(), 160 + "\n… [truncated]".len());
		assert_eq!(approval_prompt_text("bash", &long), format!("bash {}", "x".repeat(200)));
		// MCP summaries bypass the cap only at approval scale
		// (2000): full JSON arguments reach approvals/policy
		// verbatim (ATT-45 8.2), even past 2000 bytes. The live
		// 160-byte `ToolStarted` summary stays bounded (P3).
		let mcp_payload = "y".repeat(3000);
		let mcp_args = json!({"payload": mcp_payload, "nested": {"k": [1, 2, 3]}});
		let mcp_summary = summarize_tool("mcp__srv__tool", &mcp_args);
		assert_eq!(mcp_summary.len(), 160 + "\n… [truncated]".len(), "live mcp summary capped");
		assert!(!mcp_summary.contains(&"y".repeat(3000)), "live summary truncated");
		let approval_summary = approval_prompt_text("mcp__srv__tool", &mcp_args);
		assert!(approval_summary.contains(&"y".repeat(3000)), "approval uncapped");
		assert!(approval_summary.contains("\"nested\":{\"k\":[1,2,3]}"), "{approval_summary}");

		let approval_long = json!({"command": "x".repeat(2100)});
		let approval = approval_prompt_text("bash", &approval_long);
		assert!(approval.ends_with("\n… [truncated]"), "{approval}");
		assert_eq!(approval.len(), 2000 + "\n… [truncated]".len());
		assert_eq!(
			approval_prompt_text("bash", &json!({"command": "x".repeat(1995)})),
			format!("bash {}", "x".repeat(1995))
		);
		let exact_too_long = approval_prompt_text("bash", &json!({"command": "x".repeat(1996)}));
		assert_eq!(exact_too_long.len(), 2000 + "\n… [truncated]".len());

		// `think` relies on the trait-default summary (bare name).
		let think = default_registry().by_name("think").expect("think tool");
		assert_eq!(think.summarize(&json!({"thoughts": "hmm"})), "think");
	}
}
