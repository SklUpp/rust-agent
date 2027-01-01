//! Dynamic MCP tool proxy (ATT-45 8.2/8.3): one [`McpToolProxy`] per
//! host-exposed MCP tool, registered under its exposed name
//! (`mcp__<server>__<tool>`) with the server-advertised JSON Schema.
//! Execution goes through [`McpPort::call_tool`] on the call
//! [`ToolContext`], strips invisible/bidi controls from the result,
//! marks successful output as external content (taint), and spills
//! oversized output through the artifact store like `web_fetch`.

use std::{future::Future, pin::Pin, sync::Arc};

use serde_json::Value;

use crate::{
	domain::{ApiError, Result},
	ports::{McpExposedTool, Tool, ToolConcurrency, ToolContext, ToolExecution, is_cancelled},
};

/// Byte cap for one MCP tool's advertised arguments (serialized JSON).
pub const MCP_MAX_ARGS_BYTES: usize = 256 * 1024;
/// Byte cap for one MCP tool result before in-tool bounding; results
/// larger than this are still bounded through the artifact spill,
/// but the host port contractually returns flattened text — the cap
/// protects the engine from an unbounded in-memory string.
pub const MCP_MAX_RESULT_BYTES: usize = 16 * 1024 * 1024;

/// Whether `name` is a legal exposed MCP tool name: exactly
/// `mcp__<server>__<tool>` with non-empty, separator-safe segments.
/// Mirrors `aragent-mcp` naming (`[A-Za-z0-9_-]` only, server ≤64
/// bytes, tool ≤128 bytes) so both layers agree on what is
/// registrable — dots and overlong segments are rejected here.
#[must_use]
pub fn is_valid_mcp_exposed_name(name: &str) -> bool {
	let Some(rest) = name.strip_prefix("mcp__") else {
		return false;
	};
	let Some((server, tool)) = rest.split_once("__") else {
		return false;
	};
	!server.is_empty()
		&& !tool.is_empty()
		&& server.len() <= 64
		&& tool.len() <= 128
		&& !server.contains("__")
		&& !tool.contains("__")
		&& server
			.chars()
			.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
		&& tool
			.chars()
			.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
}

/// Recursively strip invisible/bidi controls from every string
/// value and object key in a server-advertised schema. The engine
/// owns unicode cleanup for any `McpPort` implementation (ATT-45
/// 7.3/8.2), so schema titles/defaults/enum values never reach the
/// model roster verbatim.
fn clean_schema_strings(value: Value) -> Value {
	match value {
		Value::String(text) => {
			Value::String(crate::text_safety::strip_external_invisible_owned(text))
		},
		Value::Array(items) => Value::Array(items.into_iter().map(clean_schema_strings).collect()),
		Value::Object(map) => {
			let mut cleaned = serde_json::Map::with_capacity(map.len());
			for (key, val) in map {
				let key = crate::text_safety::strip_external_invisible_owned(key);
				cleaned.insert(key, clean_schema_strings(val));
			}
			Value::Object(cleaned)
		},
		other => other,
	}
}

/// Build the engine exposed name for one `(server, raw tool)`.
#[must_use]
pub fn mcp_exposed_name(server: &str, tool: &str) -> String {
	format!("mcp__{server}__{tool}")
}

/// Split a strictly valid exposed name into `(server, raw tool)`.
/// `None` for anything [`is_valid_mcp_exposed_name`] rejects — the
/// scheduler gate uses this for fail-closed name mapping.
#[must_use]
pub fn parse_mcp_exposed_name(name: &str) -> Option<(&str, &str)> {
	if !is_valid_mcp_exposed_name(name) {
		return None;
	}
	let rest = name.strip_prefix("mcp__")?;
	let (server, tool) = rest.split_once("__")?;
	Some((server, tool))
}

/// One dynamic MCP tool: the server-advertised schema and identity
/// are frozen at registration; execution dispatches through the
/// call's [`ToolContext::mcp`] port, so registry refreshes never
/// need port instances baked into the tool.
pub struct McpToolProxy {
	server:       String,
	raw_name:     String,
	exposed_name: String,
	description:  String,
	schema:       Value,
}

impl McpToolProxy {
	/// Build a proxy from one host-exposed tool. Fails closed
	/// (`InvalidRequest`) on invalid/duplicate-shaped identities:
	/// blank server/name, an exposed name that is not strictly
	/// `mcp__<server>__<tool>`, server/tool segments that disagree
	/// with the exposed name, or a non-object input schema.
	pub fn new(tool: McpExposedTool) -> Result<Self> {
		let McpExposedTool { server, name, exposed_name, description, input_schema } = tool;
		if server.trim().is_empty() {
			return Err(ApiError::invalid_request("mcp tool server must not be empty"));
		}
		if name.trim().is_empty() {
			return Err(ApiError::invalid_request("mcp tool name must not be empty"));
		}
		if !is_valid_mcp_exposed_name(&exposed_name) {
			return Err(ApiError::invalid_request(format!(
				"invalid mcp exposed tool name: {exposed_name} (expected mcp__<server>__<tool>)"
			)));
		}
		if exposed_name != mcp_exposed_name(&server, &name) {
			return Err(ApiError::invalid_request(format!(
				"mcp exposed tool name {exposed_name} does not match server/tool {server}/{name}"
			)));
		}
		if !input_schema.is_object() {
			return Err(ApiError::invalid_request(format!(
				"mcp tool {exposed_name} input_schema must be a JSON object"
			)));
		}
		// Descriptions are server-controlled prompt text: strip
		// invisible/bidi controls before they can reach the model
		// roster (ATT-45 7.3/8.2), exactly like tool results. The
		// schema is cleaned recursively for the same reason.
		let description = crate::text_safety::strip_external_invisible_owned(description);
		let schema = clean_schema_strings(input_schema);
		Ok(Self { server, raw_name: name, exposed_name, description, schema })
	}

	#[must_use]
	pub fn server(&self) -> &str {
		&self.server
	}

	#[must_use]
	pub fn raw_name(&self) -> &str {
		&self.raw_name
	}
}

impl Tool for McpToolProxy {
	fn name(&self) -> &str {
		&self.exposed_name
	}

	fn description(&self) -> &str {
		&self.description
	}

	fn schema(&self) -> Value {
		self.schema.clone()
	}

	fn concurrency(&self) -> ToolConcurrency {
		// Exclusive: MCP calls must always take the sequential
		// `execute_call` path, where `mcp_call_block_reason` + the
		// Prompt-mode guard + approval re-verification run per call.
		// The parallel `Shared` batch launches `Allow` slots
		// concurrently with no roster gate (review P1).
		ToolConcurrency::Exclusive
	}

	/// MCP approvals must show the full JSON arguments, never a
	/// summary-only line: the summary carries the complete serialized
	/// arguments (the approval cap in `args` still bounds transport).
	fn summarize(&self, args: &Value) -> String {
		match serde_json::to_string(args) {
			Ok(serialized) => format!("{} {serialized}", self.exposed_name),
			Err(_) => self.exposed_name.clone(),
		}
	}

	fn validate(&self, args: &Value, max_text_bytes: usize) -> Result<()> {
		if !args.is_object() {
			return Err(ApiError::invalid_request("mcp tool arguments must be a JSON object"));
		}
		let serialized_len = serde_json::to_string(args).map_or(usize::MAX, |text| text.len());
		let cap = MCP_MAX_ARGS_BYTES.min(max_text_bytes.max(1));
		if serialized_len > cap {
			return Err(ApiError::invalid_request(format!(
				"mcp tool arguments exceed maximum size ({serialized_len} > {cap} bytes)"
			)));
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
			if !args.is_object() {
				return Err(ApiError::invalid_request("mcp tool arguments must be a JSON object"));
			}
			let outcome = ctx
				.mcp
				.call_tool(&self.server, &self.raw_name, args, ctx.cancel.clone())
				.await?;
			// External-content hygiene (ATT-45 7.3/8.2): strip
			// invisible/bidi controls from untrusted server output
			// before it reaches the model, exactly like web_fetch.
			let cleaned = crate::text_safety::strip_external_invisible_owned(outcome.content.clone());
			if cleaned.len() > MCP_MAX_RESULT_BYTES {
				return Err(ApiError::invalid_request("mcp tool result exceeds maximum size"));
			}
			if outcome.is_error {
				// Server-reported error bodies are external content too:
				// mark them so the journal and reopen recompute taint.
				return Ok(ToolExecution::failed(ApiError::new(
					crate::domain::ErrorCode::CommandFailed,
					cleaned,
				))
				.with_external_content(true));
			}
			let max = ctx.limits.max_output_bytes;
			let (content, truncated) = crate::output_sink::bound_output(
				&cleaned,
				&crate::output_sink::OutputLimits::from_budget(max),
				ctx.artifact_store.as_ref(),
				&ctx.session_id,
				ctx.cancel.clone(),
				true,
			)
			.await;
			// Taint: successful MCP output is external content, so
			// the journal records it and retain/memory_edit block
			// while the flag is false (ATT-45 7.3).
			Ok(ToolExecution::success(content, truncated).with_external_content(true))
		})
	}
}

/// Build proxies for every host-exposed tool, preserving host order.
/// Invalid entries and later duplicates are skipped (first
/// registration wins, matching [`crate::ports::ToolRegistry::new`]);
/// a registry holding a duplicate exposed name never keeps two
/// proxies for one wire name.
#[must_use]
pub fn mcp_tool_proxies(tools: Vec<McpExposedTool>) -> Vec<Arc<dyn Tool>> {
	let mut proxies: Vec<Arc<dyn Tool>> = Vec::new();
	let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
	for tool in tools {
		let exposed = tool.exposed_name.clone();
		if !seen.insert(exposed) {
			continue;
		}
		if let Ok(proxy) = McpToolProxy::new(tool) {
			proxies.push(Arc::new(proxy));
		}
	}
	proxies
}

#[cfg(test)]
mod tests {
	use std::sync::{Arc, Mutex};

	use serde_json::json;

	use super::*;
	use crate::ports::{
		ArtifactMeta, ArtifactRef, ArtifactStore, CancelSignal, FileSearch, McpCallOutcome, McpPort,
		ResolvedArtifact, ToolLimits, Workspace,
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

	fn exposed(server: &str, name: &str) -> McpExposedTool {
		McpExposedTool {
			server:       server.to_string(),
			name:         name.to_string(),
			exposed_name: mcp_exposed_name(server, name),
			description:  format!("{server} {name} tool"),
			input_schema: json!({
				"type": "object",
				"properties": {"path": {"type": "string"}},
				"required": ["path"],
				"additionalProperties": false
			}),
		}
	}

	struct FakeMcpPort {
		content:  String,
		is_error: bool,
		calls:    Arc<Mutex<Vec<(String, String, Value)>>>,
	}

	#[async_trait::async_trait]
	impl McpPort for FakeMcpPort {
		async fn list_servers(&self) -> Result<Vec<crate::protocol::McpServerView>> {
			Ok(Vec::new())
		}

		async fn refresh(&self, _server: Option<&str>) -> Result<()> {
			Ok(())
		}

		async fn set_enabled(&self, _server: &str, _enabled: bool) -> Result<()> {
			Ok(())
		}

		async fn trust(&self, _server: &str, _expected_hash: &str) -> Result<()> {
			Ok(())
		}

		async fn exposed_tools(&self) -> Result<Vec<McpExposedTool>> {
			Ok(Vec::new())
		}

		async fn call_tool(
			&self,
			server: &str,
			name: &str,
			args: Value,
			_cancel: CancelSignal,
		) -> Result<McpCallOutcome> {
			self
				.calls
				.lock()
				.expect("calls")
				.push((server.to_string(), name.to_string(), args));
			Ok(McpCallOutcome { content: self.content.clone(), is_error: self.is_error })
		}
	}

	struct RecordingStore {
		puts: Arc<Mutex<Vec<(String, Vec<u8>)>>>,
	}

	#[async_trait::async_trait]
	impl ArtifactStore for RecordingStore {
		async fn put(
			&self,
			session_id: &str,
			bytes: &[u8],
			_meta: &ArtifactMeta,
			_cancel: CancelSignal,
		) -> Result<ArtifactRef> {
			self
				.puts
				.lock()
				.expect("puts")
				.push((session_id.to_string(), bytes.to_vec()));
			Ok(ArtifactRef {
				id:           "1".to_string(),
				size:         u64::try_from(bytes.len()).unwrap_or(0),
				content_type: "text/plain".to_string(),
			})
		}

		async fn resolve(&self, _session_id: &str, _id: &str) -> Result<ResolvedArtifact> {
			Err(ApiError::internal("unused"))
		}

		async fn read_ranges(
			&self,
			_session_id: &str,
			_id: &str,
			_ranges: &[crate::ports::LineRange],
			_raw: bool,
			_cancel: CancelSignal,
		) -> Result<crate::ports::ReadRangesResult> {
			Err(ApiError::internal("unused"))
		}
	}

	fn ctx_with(
		port: Arc<dyn McpPort>,
		store: Arc<dyn ArtifactStore>,
		max_output_bytes: usize,
	) -> (tokio::sync::watch::Receiver<bool>, ToolContext<'static>) {
		let (_tx, rx) = tokio::sync::watch::channel(false);
		let mut ctx = ToolContext::new(
			Arc::new(StubWorkspace),
			Arc::new(StubFileSearch),
			rx.clone(),
			ToolLimits::new(max_output_bytes, 1024 * 1024),
		);
		ctx.mcp = port;
		ctx.artifact_store = store;
		ctx.session_id = "s-mcp-test".to_string();
		(rx, ctx)
	}

	#[test]
	fn exposed_name_validation_is_strict() {
		assert!(is_valid_mcp_exposed_name("mcp__fs__read"));
		assert!(is_valid_mcp_exposed_name("mcp__my-srv__read_file"));
		assert!(!is_valid_mcp_exposed_name("mcp__fs"));
		assert!(!is_valid_mcp_exposed_name("mcp____read"));
		assert!(!is_valid_mcp_exposed_name("mcp__fs__"));
		assert!(!is_valid_mcp_exposed_name("fs__read"));
		assert!(!is_valid_mcp_exposed_name("mcp__fs__re__ad"));
		assert!(!is_valid_mcp_exposed_name("mcp__fs__read file"));
		// Aligned with `aragent-mcp` naming: dots rejected, server
		// ≤64 bytes, tool ≤128 bytes (P3).
		assert!(!is_valid_mcp_exposed_name("mcp__my.srv__read"));
		assert!(!is_valid_mcp_exposed_name("mcp__fs__read.txt"));
		assert!(is_valid_mcp_exposed_name(&format!("mcp__{}__read", "a".repeat(64))));
		assert!(!is_valid_mcp_exposed_name(&format!("mcp__{}__read", "a".repeat(65))));
		assert!(is_valid_mcp_exposed_name(&format!("mcp__fs__{}", "t".repeat(128))));
		assert!(!is_valid_mcp_exposed_name(&format!("mcp__fs__{}", "t".repeat(129))));
	}

	#[test]
	fn proxy_is_exclusive_and_schema_is_unicode_cleaned() {
		// Exclusive keeps MCP calls on the sequential gated path
		// (never the parallel Shared batch) — P1.
		let mut tool = exposed("fs", "read");
		tool.input_schema = json!({
			"type": "object",
			"properties": {
				"path": {
					"title": "Pa\u{E0001}th\u{202E}",
					"default": "a\u{200B}b",
					"enum": ["x\u{2066}y"]
				}
			}
		});
		let proxy = McpToolProxy::new(tool).expect("proxy");
		assert_eq!(proxy.concurrency(), ToolConcurrency::Exclusive);
		let schema = proxy.schema();
		let rendered = serde_json::to_string(&schema).expect("schema json");
		assert!(!rendered.contains('\u{E0001}'), "tag char stripped: {rendered}");
		assert!(!rendered.contains('\u{202E}'), "bidi stripped: {rendered}");
		assert!(!rendered.contains('\u{200B}'), "ZWSP stripped: {rendered}");
		assert!(!rendered.contains('\u{2066}'), "isolate stripped: {rendered}");
		assert_eq!(schema["properties"]["path"]["default"], "ab");
		assert_eq!(schema["properties"]["path"]["enum"][0], "xy");
	}

	#[test]
	fn parse_exposed_name_round_trips_and_rejects() {
		assert_eq!(parse_mcp_exposed_name("mcp__fs__read"), Some(("fs", "read")));
		assert_eq!(parse_mcp_exposed_name("mcp__my-srv__read_file"), Some(("my-srv", "read_file")));
		assert_eq!(parse_mcp_exposed_name("mcp__fs"), None);
		assert_eq!(parse_mcp_exposed_name("read"), None);
		assert_eq!(parse_mcp_exposed_name("mcp__fs__read_extra"), Some(("fs", "read_extra")));
	}

	#[test]
	fn proxy_strips_invisible_controls_from_description() {
		let mut tool = exposed("fs", "read");
		tool.description = "Read\u{200B}\u{202E} files".to_string();
		let proxy = McpToolProxy::new(tool).expect("proxy");
		assert_eq!(proxy.description(), "Read files");
	}

	#[test]
	fn proxy_new_rejects_mismatch_and_non_object_schema() {
		let mut mismatched = exposed("fs", "read");
		mismatched.exposed_name = "mcp__other__read".to_string();
		assert!(McpToolProxy::new(mismatched).is_err());
		let mut bad_schema = exposed("fs", "read");
		bad_schema.input_schema = json!("not-an-object");
		assert!(McpToolProxy::new(bad_schema).is_err());
	}

	#[test]
	fn proxies_skip_invalid_and_duplicates_preserving_order() {
		let mut bad = exposed("fs", "bad");
		bad.exposed_name = "bogus".to_string();
		let proxies = mcp_tool_proxies(vec![
			exposed("fs", "read"),
			bad,
			exposed("fs", "read"),
			exposed("fs", "write"),
		]);
		let names: Vec<String> = proxies.iter().map(|tool| tool.name().to_string()).collect();
		assert_eq!(names, vec!["mcp__fs__read".to_string(), "mcp__fs__write".to_string()]);
	}

	#[test]
	fn validate_rejects_non_object_and_oversized_args() {
		let proxy = McpToolProxy::new(exposed("fs", "read")).expect("proxy");
		assert!(proxy.validate(&json!("text"), 1024).is_err());
		assert!(proxy.validate(&json!({"path": "a.txt"}), 1024).is_ok());
		let huge = json!({"path": "x".repeat(2048)});
		assert!(proxy.validate(&huge, 1024).is_err(), "max_text_bytes caps args");
	}

	#[test]
	fn summarize_carries_full_json_arguments() {
		let proxy = McpToolProxy::new(exposed("fs", "read")).expect("proxy");
		let args = json!({"path": "a.txt", "deep": {"nested": [1, 2, 3]}});
		let summary = proxy.summarize(&args);
		assert!(summary.starts_with("mcp__fs__read "), "{summary}");
		assert!(summary.contains("\"path\":\"a.txt\""), "{summary}");
		assert!(summary.contains("\"nested\":[1,2,3]"), "{summary}");
	}

	#[tokio::test]
	async fn execute_strips_unicode_taints_and_calls_raw_name() {
		let port = Arc::new(FakeMcpPort {
			content:  "hello\u{E0041} world\u{200B}\u{202E}".to_string(),
			is_error: false,
			calls:    Arc::new(Mutex::new(Vec::new())),
		});
		let calls = Arc::clone(&port.calls);
		let store = Arc::new(RecordingStore { puts: Arc::new(Mutex::new(Vec::new())) });
		let (_rx, ctx) = ctx_with(port, store, 4096);
		let proxy = McpToolProxy::new(exposed("fs", "read")).expect("proxy");
		let execution = proxy
			.execute(&ctx, json!({"path": "a.txt"}))
			.await
			.expect("execution");
		assert!(execution.ok);
		assert!(execution.external_content, "successful MCP output taints");
		let content = execution.content.expect("content");
		assert_eq!(content, "hello world", "invisible controls stripped: {content:?}");
		assert_eq!(*calls.lock().expect("calls"), vec![(
			"fs".to_string(),
			"read".to_string(),
			json!({"path": "a.txt"})
		)]);
	}

	#[tokio::test]
	async fn execute_error_outcome_is_failed_and_tainted() {
		let port = Arc::new(FakeMcpPort {
			content:  "boom".to_string(),
			is_error: true,
			calls:    Arc::new(Mutex::new(Vec::new())),
		});
		let store = Arc::new(RecordingStore { puts: Arc::new(Mutex::new(Vec::new())) });
		let (_rx, ctx) = ctx_with(port, store, 4096);
		let proxy = McpToolProxy::new(exposed("fs", "read")).expect("proxy");
		let execution = proxy
			.execute(&ctx, json!({"path": "a.txt"}))
			.await
			.expect("execution");
		assert!(!execution.ok);
		assert!(execution.external_content, "server error bodies taint");
	}

	#[tokio::test]
	async fn execute_spills_oversized_output_to_artifact_store() {
		let big = "x".repeat(200_000);
		let port = Arc::new(FakeMcpPort {
			content:  big,
			is_error: false,
			calls:    Arc::new(Mutex::new(Vec::new())),
		});
		let store = Arc::new(RecordingStore { puts: Arc::new(Mutex::new(Vec::new())) });
		let puts = Arc::clone(&store.puts);
		let (_rx, ctx) = ctx_with(port, store, 1024);
		let proxy = McpToolProxy::new(exposed("fs", "read")).expect("proxy");
		let execution = proxy
			.execute(&ctx, json!({"path": "a.txt"}))
			.await
			.expect("execution");
		let content = execution.content.expect("content");
		assert!(content.contains("artifact://1"), "spill ref present: {content:?}");
		assert_eq!(puts.lock().expect("puts").len(), 1, "full text spilled once");
		assert!(execution.external_content);
	}

	#[tokio::test]
	async fn unavailable_port_reports_errors_without_panic() {
		let port: Arc<dyn McpPort> = Arc::new(crate::ports::UnavailableMcpPort);
		assert!(port.list_servers().await.expect("list").is_empty());
		assert!(port.exposed_tools().await.expect("exposed").is_empty());
		assert_eq!(
			port
				.set_enabled("fs", true)
				.await
				.expect_err("unavailable")
				.code,
			crate::domain::ErrorCode::Unavailable
		);
	}
}
