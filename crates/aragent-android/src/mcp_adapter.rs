//! Engine [`aragent_engine::McpPort`] adapter over the Android host
//! `McpHost` (ATT-45 Phase 8.3).
//!
//! The engine owns tool registration, exposed-name validation, approval
//! gates and taint; this adapter only forwards roster/trust/call
//! operations and maps host views/errors onto the engine protocol.
//!
//! Project `.mcp.json` loading is workspace-scoped in `McpHost`; the
//! Android bridge binds one host-global port (global `[mcp]` config
//! only) because `SessionPorts` snapshots a single `McpPort` per
//! session. Project servers therefore require a per-workspace port
//! reload, which this adapter does not expose yet.

use std::{
	path::Path,
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
};

use aragent_engine::{
	ApiError, CancelSignal, ErrorCode, McpCallOutcome, McpExposedTool, McpPort, Result,
	is_cancelled,
	protocol::{McpServerView, McpToolView, McpWarningView},
	wait_cancelled,
};
use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::mcp_host::{McpCallView, McpHost, McpHostError};
#[cfg(test)]
use crate::mcp_host::{McpContentView, McpTaintView};

/// [`McpPort`] implementation backed by the Android `McpHost`.
pub struct AndroidMcpPort {
	host: Mutex<McpHost>,
}

impl AndroidMcpPort {
	/// Wrap an already loaded host.
	pub fn new(host: McpHost) -> Self {
		Self { host: Mutex::new(host) }
	}

	/// Load the host from `global_config_path`, a state directory and
	/// the initial workspace root (optional `.mcp.json`).
	pub fn load(
		global_config_path: &Path,
		state_dir: &Path,
		workspace_root: Option<&Path>,
	) -> std::result::Result<Self, McpHostError> {
		let host = McpHost::load(global_config_path, state_dir, workspace_root)?;
		Ok(Self::new(host))
	}
}

fn map_error(error: McpHostError) -> ApiError {
	match error {
		McpHostError::Cancelled => ApiError::cancelled(),
		err @ (McpHostError::UnknownServer(_)
		| McpHostError::BlankTrustHash
		| McpHostError::TrustHashMismatch) => ApiError::invalid_request(err.to_string()),
		err @ (McpHostError::DisabledServer(_)
		| McpHostError::NotTrusted(_)
		| McpHostError::ToolDenied(_)) => ApiError::new(ErrorCode::Denied, err.to_string()),
		err @ (McpHostError::Config(_) | McpHostError::Io(_)) => {
			ApiError::new(ErrorCode::Unavailable, err.to_string())
		},
		err @ McpHostError::Connect(_) => ApiError::new(ErrorCode::Network, err.to_string()),
	}
}

/// Map host lifecycle keys onto the UI wire vocabulary:
/// `ready`/`disabled`/`untrusted`/`error`/`pending_restart`.
fn map_status(host_status: &str) -> String {
	match host_status {
		"connected" | "disconnected" => "ready".to_owned(),
		"changed" | "untrusted" => "untrusted".to_owned(),
		"disabled" => "disabled".to_owned(),
		"error" => "error".to_owned(),
		other => other.to_owned(),
	}
}

fn map_server(view: crate::mcp_host::McpServerView) -> McpServerView {
	let tools = view
		.tools
		.into_iter()
		.map(|tool| McpToolView {
			name:         tool.name,
			exposed_name: tool.exposed_name,
			description:  tool.description.unwrap_or_default(),
			enabled:      tool.enabled,
			denied:       tool.denied,
		})
		.collect();
	let warnings = view
		.warnings
		.into_iter()
		.map(|warning| McpWarningView {
			code:          warning.code,
			server:        warning.server,
			message:       warning.message,
			hash:          warning.hash,
			expected_hash: warning.expected_hash,
		})
		.collect();
	McpServerView {
		id: view.id,
		transport: view.transport,
		url: view.url,
		command: view.command,
		enabled: view.enabled,
		trusted: view.trusted,
		trust_hash: view.trust_hash,
		status: map_status(&view.status),
		tools,
		error: view.error,
		rug_pull: view.rug_pull,
		warnings,
	}
}

/// Flatten host content chunks into the engine text outcome.
///
/// Host per-chunk taint is intentionally dropped: the engine proxy
/// re-taints every successful MCP result as external content, so
/// provenance is uniform by construction. Non-text chunks become kind
/// placeholders (base64 payloads never enter the model response).
fn flatten_call(view: McpCallView) -> McpCallOutcome {
	let mut parts = Vec::new();
	for chunk in &view.content {
		if let Some(text) = chunk.text.as_deref().filter(|text| !text.is_empty()) {
			parts.push(text.to_owned());
		} else if let Some(uri) = &chunk.uri {
			parts.push(uri.clone());
		} else if let Some(name) = &chunk.name {
			parts.push(name.clone());
		} else {
			parts.push(format!("[mcp {} content omitted]", chunk.kind));
		}
	}
	if let Some(structured) = &view.structured_content {
		parts.push(structured.to_string());
	}
	// Engine `McpCallOutcome` has no taint channel; engine marks successful
	// MCP proxy results external by tool-name rule, so host chunk/structured
	// provenance cannot loosen that decision (structured_taint is ignored).
	McpCallOutcome { content: parts.join("\n"), is_error: view.is_error }
}

#[async_trait]
impl McpPort for AndroidMcpPort {
	async fn list_servers(&self) -> Result<Vec<McpServerView>> {
		let host = self.host.lock().await;
		Ok(host.list_views().into_iter().map(map_server).collect())
	}

	async fn refresh(&self, server: Option<&str>) -> Result<()> {
		let mut host = self.host.lock().await;
		host.refresh(server).await.map_err(map_error)?;
		Ok(())
	}

	async fn set_enabled(&self, server: &str, enabled: bool) -> Result<()> {
		let mut host = self.host.lock().await;
		host.set_enabled(server, enabled).await.map_err(map_error)
	}

	async fn trust(&self, server: &str, expected_hash: &str) -> Result<()> {
		let mut host = self.host.lock().await;
		host.trust(server, expected_hash).await.map_err(map_error)
	}

	async fn exposed_tools(&self) -> Result<Vec<McpExposedTool>> {
		let mut host = self.host.lock().await;
		let tools = host.exposed_tool_descriptors().await;
		Ok(tools
			.into_iter()
			.map(|tool| McpExposedTool {
				server:       tool.server,
				name:         tool.raw_name,
				exposed_name: tool.exposed_name,
				description:  tool.description,
				input_schema: tool.input_schema,
			})
			.collect())
	}

	async fn call_tool(
		&self,
		server: &str,
		name: &str,
		args: Value,
		cancel: CancelSignal,
	) -> Result<McpCallOutcome> {
		if is_cancelled(&cancel) {
			return Err(ApiError::cancelled());
		}
		let Value::Object(args) = args else {
			return Err(ApiError::invalid_request("MCP tool arguments must be a JSON object"));
		};
		let cancelled = Arc::new(AtomicBool::new(false));
		let watcher = {
			let flag = Arc::clone(&cancelled);
			let mut cancel = cancel.clone();
			tokio::spawn(async move {
				wait_cancelled(&mut cancel).await;
				flag.store(true, Ordering::Relaxed);
			})
		};
		let result = {
			let mut host = self.host.lock().await;
			host.call(server, name, args, &cancelled).await
		};
		watcher.abort();
		let view = result.map_err(map_error)?;
		Ok(flatten_call(view))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn temp_dir(name: &str) -> std::path::PathBuf {
		let dir =
			std::env::temp_dir().join(format!("aragent-mcp-adapter-{name}-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&dir);
		std::fs::create_dir_all(&dir).expect("temp dir");
		dir
	}

	#[test]
	fn status_mapping_covers_host_lifecycle() {
		assert_eq!(map_status("connected"), "ready");
		assert_eq!(map_status("disconnected"), "ready");
		assert_eq!(map_status("disabled"), "disabled");
		assert_eq!(map_status("untrusted"), "untrusted");
		assert_eq!(map_status("changed"), "untrusted");
		assert_eq!(map_status("error"), "error");
		assert_eq!(map_status("custom"), "custom");
	}

	#[test]
	fn host_errors_map_to_engine_codes() {
		assert_eq!(map_error(McpHostError::BlankTrustHash).code, ErrorCode::InvalidRequest);
		assert_eq!(map_error(McpHostError::TrustHashMismatch).code, ErrorCode::InvalidRequest);
		assert_eq!(map_error(McpHostError::NotTrusted("s".into())).code, ErrorCode::Denied);
		assert_eq!(map_error(McpHostError::Connect("c".into())).code, ErrorCode::Network);
		assert_eq!(map_error(McpHostError::Config("c".into())).code, ErrorCode::Unavailable);
	}

	#[tokio::test]
	async fn adapter_lists_loaded_server_views() {
		let dir = temp_dir("adapter");
		let config = dir.join("config.toml");
		std::fs::write(
			&config,
			"[mcp]\nmax_schema_tokens = 100000\n\n[mcp_servers.fs]\nurl = \
			 \"https://example.com/mcp\"\n",
		)
		.expect("write config");
		let port = AndroidMcpPort::load(&config, &dir, None).expect("load host");
		let servers = port.list_servers().await.expect("list");
		assert_eq!(servers.len(), 1);
		assert_eq!(servers[0].id, "fs");
		assert_eq!(servers[0].status, "untrusted");
		assert!(!servers[0].trusted);
		assert!(servers[0].trust_hash.is_some());
		let _ = std::fs::remove_dir_all(dir);
	}

	#[tokio::test]
	async fn adapter_rejects_unknown_server_and_bad_hash_without_network() {
		let dir = temp_dir("adapter-reject");
		let port = AndroidMcpPort::load(&dir.join("config.toml"), &dir, None).expect("load host");
		let unknown = port
			.refresh(Some("missing"))
			.await
			.expect_err("unknown server");
		assert_eq!(unknown.code, ErrorCode::InvalidRequest);
		let blank = port.trust("missing", " ").await.expect_err("blank hash");
		assert_eq!(blank.code, ErrorCode::InvalidRequest);
		let _ = std::fs::remove_dir_all(dir);
	}

	#[test]
	fn flatten_keeps_text_uri_names_and_placeholders() {
		let chunk =
			|kind: &str, text: Option<&str>, uri: Option<&str>, name: Option<&str>| McpContentView {
				kind:      kind.to_owned(),
				text:      text.map(str::to_owned),
				mime_type: None,
				uri:       uri.map(str::to_owned),
				name:      name.map(str::to_owned),
				data:      None,
				taint:     McpTaintView::External { server: "s".to_owned(), source: "tool".to_owned() },
			};
		let view = McpCallView {
			server:             "s".to_owned(),
			name:               "t".to_owned(),
			exposed_name:       "mcp__s__t".to_owned(),
			content:            vec![
				chunk("text", Some("hello"), None, None),
				chunk("resource-link", None, Some("file:///a"), None),
				chunk("embedded-text", None, None, Some("notes")),
				chunk("image", None, None, None),
			],
			structured_content: Some(serde_json::json!({"ok": true})),
			structured_taint:   McpTaintView::External {
				server: "s".to_owned(),
				source: "tool".to_owned(),
			},
			is_error:           false,
		};
		let outcome = flatten_call(view);
		assert_eq!(
			outcome.content,
			"hello\nfile:///a\nnotes\n[mcp image content omitted]\n{\"ok\":true}"
		);
		assert!(!outcome.is_error);
	}
}
