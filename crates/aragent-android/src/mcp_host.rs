//! App-host MCP service (ATT-45 Phase 8, step 1).
//!
//! Owns everything the Android app needs around `aragent-mcp`
//! without depending on engine types (a later step adapts these
//! views to the engine `McpPort` DTOs): config loading from the
//! global `config.toml` plus an optional workspace `.mcp.json`,
//! trust verdicts + tool-descriptor pinning persisted as JSON in
//! the app-private state directory, lazy per-server connections,
//! schema-budget exposure filtering, and sanitized tool calls.
//!
//! Security posture:
//! - Only enabled *and* trusted servers ever connect. Unknown or changed
//!   configs stay disconnected until [`McpHost::trust`] approves the exact live
//!   snapshot hash.
//! - Tokens never touch this host: values come from the injected
//!   [`TokenProvider`] at connect time (env-var *names* come from config),
//!   errors are bounded and value-free, and the persisted trust/pin files
//!   contain hashes only.
//! - Descriptor changes after pinning set `rug_pull`, deny the changed tools,
//!   and are never auto-pinned; only an explicit [`McpHost::trust`] with the
//!   exact current config hash resets and re-pins.
//!
//! [`McpHost::set_enabled`] persistence contract: for servers that
//! came from the global TOML file, the toggle is written back with
//! a targeted, comment-preserving line patch (atomic rename) when
//! the server table uses a recognized `[<container>.<id>]` header;
//! otherwise (inline tables, or servers from the workspace
//! `.mcp.json`, which is user-owned and never rewritten) the change
//! is state-only for this host instance. Note the trust snapshot
//! covers `enabled`, so toggling a server changes its hash: a
//! previously trusted server becomes `Changed` until re-trusted
//! (toggling back restores the original snapshot).

use std::{
	collections::BTreeMap,
	fmt,
	path::{Path, PathBuf},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
};

use aragent_mcp::{
	ConfigError, ConfigTrust, ConnectOptions, ContentChunk, EnvTokenProvider, McpClient, McpError,
	McpGlobalConfig, McpServerConfig, PinnedToolDescriptor, TaggedText, Taint, TokenProvider,
	ToolBudget, ToolCallOutcome, ToolDescriptor, ToolPinStore, TrustVerdict, UrlPolicy,
	clean_external_text, exposed_tool_name, parse_mcp_json, parse_mcp_toml_full,
	server_snapshot_hash_with_global,
};
use serde::Serialize;
use serde_json::{Map, Value};

/// Warning code: server is not (or no longer) trusted.
pub const WARNING_UNTRUSTED: &str = "mcp_untrusted";
/// Warning code: tool descriptors changed since pinning.
pub const WARNING_RUG_PULL: &str = "mcp_rug_pull";

const STATUS_DISABLED: &str = "disabled";
const STATUS_UNTRUSTED: &str = "untrusted";
const STATUS_CHANGED: &str = "changed";
const STATUS_DISCONNECTED: &str = "disconnected";
const STATUS_CONNECTED: &str = "connected";
const STATUS_ERROR: &str = "error";

const TRUST_FILE: &str = "mcp_trust.json";
const PINS_FILE: &str = "mcp_pins.json";

/// Host failures. Messages are bounded and never contain token
/// values or other secrets.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum McpHostError {
	#[error("unknown MCP server '{0}'")]
	UnknownServer(String),
	#[error("blank trust hash")]
	BlankTrustHash,
	#[error("trust hash does not match the current server config snapshot")]
	TrustHashMismatch,
	#[error("MCP server '{0}' is disabled")]
	DisabledServer(String),
	#[error("MCP server '{0}' is not trusted")]
	NotTrusted(String),
	#[error("MCP tool '{0}' is denied (budget, pinning, or naming)")]
	ToolDenied(String),
	#[error("MCP operation cancelled")]
	Cancelled,
	#[error("MCP config error: {0}")]
	Config(String),
	#[error("MCP host I/O error: {0}")]
	Io(String),
	#[error("MCP connect/call error: {0}")]
	Connect(String),
}

impl From<ConfigError> for McpHostError {
	fn from(error: ConfigError) -> Self {
		Self::Config(bounded(error.to_string()))
	}
}

/// Global `config.toml` files normally carry no MCP tables; only hand
/// MCP-bearing text to `parse_mcp_toml_full` so unrelated app sections
/// are not interpreted as bare MCP server entries.
fn global_config_has_mcp_sections(text: &str) -> bool {
	let mut triple: Option<&str> = None;
	for raw in text.lines() {
		let line = raw.trim();
		if let Some(delim) = triple {
			if line.matches(delim).count() % 2 == 1 {
				triple = None;
			}
			continue;
		}
		let mut opened_triple = false;
		for delim in ["\"\"\"", "'''"] {
			if line.matches(delim).count() % 2 == 1 {
				triple = Some(delim);
				opened_triple = true;
				break;
			}
		}
		if opened_triple {
			continue;
		}
		if let Some(body) = line.strip_prefix('[') {
			let header = body.trim_start_matches('[').trim_start();
			if header.starts_with("mcp]")
				|| header.starts_with("mcp ")
				|| header.starts_with("mcp.")
				|| header.starts_with("mcp_servers]")
				|| header.starts_with("mcp_servers ")
				|| header.starts_with("mcp_servers.")
				|| header.starts_with("servers]")
				|| header.starts_with("servers.")
			{
				return true;
			}
		} else if let Some((key, _)) = line.split_once('=') {
			let key = key.trim().trim_matches(|c| c == '"' || c == '\'');
			if key == "mcp"
				|| key == "mcp_servers"
				|| key == "servers"
				|| key.starts_with("mcp.")
				|| key.starts_with("mcp_servers.")
				|| key.starts_with("servers.")
			{
				return true;
			}
		}
	}
	false
}

/// Truncate a third-party error string for display/storage.
fn bounded(mut message: String) -> String {
	const MAX_CHARS: usize = 512;
	if message.chars().count() > MAX_CHARS {
		message = message.chars().take(MAX_CHARS).collect();
		message.push('…');
	}
	message
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), McpHostError> {
	if cancelled.load(Ordering::Relaxed) {
		return Err(McpHostError::Cancelled);
	}
	Ok(())
}

/// Owned per-server view (fields mirror the planned engine DTO).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpServerView {
	/// Server id (config key).
	pub id:         String,
	/// `"streamable-http"` or `"stdio"`.
	pub transport:  String,
	/// HTTP endpoint, when configured.
	pub url:        Option<String>,
	/// Stdio executable, when configured.
	pub command:    Option<String>,
	/// Whether the server may connect.
	pub enabled:    bool,
	/// Whether the live config hash matches the trusted snapshot.
	pub trusted:    bool,
	/// Live snapshot hash of the current config. This is the value
	/// to pass to [`McpHost::trust`]; when `trusted` it equals the
	/// approved snapshot.
	pub trust_hash: Option<String>,
	/// One of `disabled`, `untrusted`, `changed`, `disconnected`,
	/// `connected`, `error`.
	pub status:     String,
	/// Last listed tools (empty until a trusted refresh lists them).
	pub tools:      Vec<McpToolView>,
	/// Last connect/list/call error, bounded and secret-free.
	pub error:      Option<String>,
	/// Tool descriptors changed since pinning.
	pub rug_pull:   bool,
	/// `mcp_untrusted` / `mcp_rug_pull` warnings.
	pub warnings:   Vec<McpWarningView>,
}

/// One listed tool in a [`McpServerView`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpToolView {
	/// Raw server-local tool name.
	pub name:         String,
	/// Exposed `mcp__<server>__<tool>` name.
	pub exposed_name: String,
	/// Cleaned tool description, if any.
	pub description:  Option<String>,
	/// Exposed to the model and callable.
	pub enabled:      bool,
	/// Denied by budget, naming, or pinning.
	pub denied:       bool,
}

/// One warning in a [`McpServerView`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpWarningView {
	/// `mcp_untrusted` or `mcp_rug_pull`.
	pub code:          String,
	/// Owning server id.
	pub server:        String,
	/// Static, secret-free explanation.
	pub message:       String,
	/// Current hash (config snapshot, or changed descriptor).
	pub hash:          Option<String>,
	/// Approved hash (trusted config snapshot, or pinned descriptor).
	pub expected_hash: Option<String>,
}

/// Host-level provenance view of an MCP server result. Mirrors
/// `aragent_mcp::Taint` so adapters can enforce
/// `Taint::may_enter_memory()` without depending on the crate in
/// engine-facing DTOs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpTaintView {
	/// Produced locally (only possible with a custom host tagger).
	Trusted,
	/// Returned by an external MCP server.
	External {
		/// Server that produced the content.
		server: String,
		/// `tool`, `resource`, or `resource-link`.
		source: String,
	},
}

impl From<&Taint> for McpTaintView {
	fn from(taint: &Taint) -> Self {
		match taint {
			Taint::Trusted => Self::Trusted,
			Taint::External { server, source } => {
				Self::External { server: server.clone(), source: (*source).to_owned() }
			},
		}
	}
}

/// Result of one [`McpHost::call`].
#[derive(Debug, Clone, PartialEq)]
pub struct McpCallView {
	/// Owning server id.
	pub server:             String,
	/// Raw tool name that was called.
	pub name:               String,
	/// Exposed `mcp__<server>__<tool>` name.
	pub exposed_name:       String,
	/// Sanitized content chunks (text re-cleaned through
	/// `aragent_mcp::clean_external_text`; the client already
	/// cleans and taint-tags).
	pub content:            Vec<McpContentView>,
	/// Structured content, if the server returned any.
	pub structured_content: Option<Value>,
	/// Provenance of `structured_content`.
	pub structured_taint:   McpTaintView,
	/// Whether the tool reported an error.
	pub is_error:           bool,
}

/// One content chunk of a tool result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpContentView {
	/// `text`, `image`, `audio`, `embedded-text`, `embedded-blob`,
	/// or `resource-link`.
	pub kind:      String,
	/// Cleaned text payload, for text kinds.
	pub text:      Option<String>,
	/// MIME type, when known.
	pub mime_type: Option<String>,
	/// Resource URI, when applicable.
	pub uri:       Option<String>,
	/// Resource-link name, when applicable.
	pub name:      Option<String>,
	/// Base64 payload, for binary kinds.
	pub data:      Option<String>,
	/// Provenance of this chunk.
	pub taint:     McpTaintView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigSource {
	GlobalToml,
	ProjectJson,
}

#[derive(Debug, Clone)]
struct ToolState {
	raw_name:     String,
	exposed_name: String,
	description:  Option<String>,
	input_schema: Value,
	denied:       bool,
}

/// Full exposed-tool description for the engine `McpPort` adapter.
/// The engine owns the proxy tool and needs the cleaned JSON Schema
/// plus description alongside the exposed name.
#[derive(Debug, Clone, PartialEq)]
pub struct McpExposedToolView {
	/// Owning server id.
	pub server:       String,
	/// Raw server-local tool name.
	pub raw_name:     String,
	/// Exposed `mcp__<server>__<tool>` name.
	pub exposed_name: String,
	/// Cleaned tool description (empty when absent).
	pub description:  String,
	/// Cleaned input JSON Schema.
	pub input_schema: Value,
}

#[derive(Debug, Clone)]
struct RugPullChange {
	raw_name:     String,
	current_hash: Option<String>,
	pinned_hash:  Option<String>,
}

struct ServerState {
	id:               String,
	config:           McpServerConfig,
	source:           ConfigSource,
	client:           Option<McpClient>,
	status:           String,
	error:            Option<String>,
	tools:            Vec<ToolState>,
	listed:           bool,
	rug_pull:         bool,
	rug_pull_changed: Vec<RugPullChange>,
}

impl ServerState {
	fn new(id: String, config: McpServerConfig, source: ConfigSource) -> Self {
		Self {
			id,
			config,
			source,
			client: None,
			status: STATUS_DISCONNECTED.to_owned(),
			error: None,
			tools: Vec::new(),
			listed: false,
			rug_pull: false,
			rug_pull_changed: Vec::new(),
		}
	}

	fn clear_listing(&mut self) {
		self.tools.clear();
		self.listed = false;
		self.rug_pull = false;
		self.rug_pull_changed.clear();
	}
}

fn initial_status(config: &McpServerConfig, verdict: &TrustVerdict) -> &'static str {
	if !config.enabled {
		return STATUS_DISABLED;
	}
	match verdict {
		TrustVerdict::Trusted => STATUS_DISCONNECTED,
		TrustVerdict::Changed { .. } => STATUS_CHANGED,
		TrustVerdict::Unknown => STATUS_UNTRUSTED,
	}
}

fn to_pinned(tool: &ToolDescriptor) -> PinnedToolDescriptor {
	PinnedToolDescriptor {
		name:          tool.raw_name.clone(),
		title:         tool.title.clone(),
		description:   tool.description.clone(),
		input_schema:  tool.input_schema.clone(),
		output_schema: tool.output_schema.clone(),
	}
}

/// Pure listing classification: budget + naming + pinning. A tool
/// is denied when the budget rejects it, when its descriptor
/// changed versus the pins, or when a pin baseline exists and the
/// tool was never pinned. Pins are never modified here.
fn build_tool_states(
	budget: &ToolBudget,
	server: &str,
	tools: &[ToolDescriptor],
	pins: &ToolPinStore,
) -> (Vec<ToolState>, Vec<RugPullChange>) {
	let mut states = Vec::with_capacity(tools.len());
	let mut changed = Vec::new();
	for tool in tools {
		let Ok(exposed_name) = exposed_tool_name(server, &tool.raw_name) else {
			continue;
		};
		let current_hash = to_pinned(tool).hash();
		let mut change = None;
		if let Some(pinned) = pins.get(&tool.raw_name) {
			if pinned != current_hash.as_str() {
				change = Some(RugPullChange {
					raw_name:     tool.raw_name.clone(),
					current_hash: Some(current_hash),
					pinned_hash:  Some(pinned.to_owned()),
				});
			}
		}
		let unpinned = !pins.is_empty() && pins.get(&tool.raw_name).is_none();
		let denied = budget
			.check_descriptor(&tool.raw_name, &tool.input_schema, tool.output_schema.as_ref())
			.is_err()
			|| change.is_some()
			|| unpinned;
		if let Some(entry) = change {
			changed.push(entry);
		}
		states.push(ToolState {
			raw_name: tool.raw_name.clone(),
			exposed_name,
			description: tool.description.clone(),
			input_schema: tool.input_schema.clone(),
			denied,
		});
	}
	(states, changed)
}

fn load_trust(path: &Path) -> Result<ConfigTrust, McpHostError> {
	if !path.exists() {
		return Ok(ConfigTrust::default());
	}
	let bytes = std::fs::read(path)
		.map_err(|e| McpHostError::Io(bounded(format!("read {}: {e}", path.display()))))?;
	serde_json::from_slice(&bytes).map_err(|_| {
		McpHostError::Io(bounded(format!("corrupt trust store file {}", path.display())))
	})
}

fn load_pins(path: &Path) -> Result<BTreeMap<String, ToolPinStore>, McpHostError> {
	if !path.exists() {
		return Ok(BTreeMap::new());
	}
	let bytes = std::fs::read(path)
		.map_err(|e| McpHostError::Io(bounded(format!("read {}: {e}", path.display()))))?;
	serde_json::from_slice(&bytes)
		.map_err(|_| McpHostError::Io(bounded(format!("corrupt pin store file {}", path.display()))))
}

/// Comment-preserving `enabled` toggle for one TOML server table.
/// Returns `None` when no recognized container header exists
/// (caller keeps the change state-only).
fn patch_toml_enabled(text: &str, server: &str, enabled: bool) -> Option<String> {
	let headers = [
		format!("[mcp_servers.{server}]"),
		format!("[mcp.servers.{server}]"),
		format!("[servers.{server}]"),
		format!("[{server}]"),
	];
	let trailing_newline = text.ends_with('\n');
	let mut lines: Vec<String> = text.lines().map(ToOwned::to_owned).collect();
	for index in 0..lines.len() {
		if !headers
			.iter()
			.any(|header| lines[index].trim() == header.as_str())
		{
			continue;
		}
		let mut cursor = index + 1;
		while cursor < lines.len() && !lines[cursor].trim_start().starts_with('[') {
			let trimmed = lines[cursor].trim_start();
			if let Some(rest) = trimmed.strip_prefix("enabled") {
				if rest.trim_start().starts_with('=') {
					let indent = &lines[cursor][..lines[cursor].len() - trimmed.len()];
					lines[cursor] = format!("{indent}enabled = {enabled}");
					return Some(join_lines(lines, trailing_newline));
				}
			}
			cursor += 1;
		}
		lines.insert(index + 1, format!("enabled = {enabled}"));
		return Some(join_lines(lines, trailing_newline));
	}
	None
}

fn join_lines(lines: Vec<String>, trailing_newline: bool) -> String {
	let mut text = lines.join("\n");
	if trailing_newline {
		text.push('\n');
	}
	text
}

fn map_content(chunk: &ContentChunk) -> McpContentView {
	match chunk {
		ContentChunk::Text { text } => McpContentView {
			kind:      "text".to_owned(),
			text:      Some(clean_external_text(&text.text).text),
			mime_type: None,
			uri:       None,
			name:      None,
			data:      None,
			taint:     McpTaintView::from(&text.taint),
		},
		ContentChunk::Image { mime_type, data, taint } => McpContentView {
			kind:      "image".to_owned(),
			text:      None,
			mime_type: Some(mime_type.clone()),
			uri:       None,
			name:      None,
			data:      Some(data.clone()),
			taint:     McpTaintView::from(taint),
		},
		ContentChunk::Audio { mime_type, data, taint } => McpContentView {
			kind:      "audio".to_owned(),
			text:      None,
			mime_type: Some(mime_type.clone()),
			uri:       None,
			name:      None,
			data:      Some(data.clone()),
			taint:     McpTaintView::from(taint),
		},
		ContentChunk::EmbeddedText { uri, mime_type, text, .. } => McpContentView {
			kind:      "embedded-text".to_owned(),
			text:      Some(clean_external_text(&text.text).text),
			mime_type: mime_type.clone(),
			uri:       Some(uri.clone()),
			name:      None,
			data:      None,
			taint:     McpTaintView::from(&text.taint),
		},
		ContentChunk::EmbeddedBlob { uri, mime_type, data, taint } => McpContentView {
			kind:      "embedded-blob".to_owned(),
			text:      None,
			mime_type: mime_type.clone(),
			uri:       Some(uri.clone()),
			name:      None,
			data:      Some(data.clone()),
			taint:     McpTaintView::from(taint),
		},
		ContentChunk::ResourceLink { uri, name, taint } => McpContentView {
			kind:      "resource-link".to_owned(),
			text:      None,
			mime_type: None,
			uri:       Some(uri.clone()),
			name:      Some(clean_external_text(name).text),
			data:      None,
			taint:     McpTaintView::from(taint),
		},
	}
}

fn call_view(outcome: ToolCallOutcome) -> McpCallView {
	let content = outcome.content.iter().map(map_content).collect();
	let structured_taint = McpTaintView::from(&outcome.structured_taint);
	McpCallView {
		server: outcome.server,
		name: outcome.raw_name,
		exposed_name: outcome.exposed_name,
		content,
		structured_content: outcome.structured_content,
		structured_taint,
		is_error: outcome.is_error,
	}
}

/// Read the global TOML (when it has MCP sections) and the optional
/// project `.mcp.json`, with project servers overriding global ids.
fn read_mcp_config(
	global_config_path: &Path,
	workspace_root: Option<&Path>,
) -> Result<(McpGlobalConfig, BTreeMap<String, (McpServerConfig, ConfigSource)>), McpHostError> {
	let mut global = McpGlobalConfig::default();
	let mut servers: BTreeMap<String, (McpServerConfig, ConfigSource)> = BTreeMap::new();
	if global_config_path.exists() {
		let text = std::fs::read_to_string(global_config_path).map_err(|e| {
			McpHostError::Io(bounded(format!("read {}: {e}", global_config_path.display())))
		})?;
		if global_config_has_mcp_sections(&text) {
			let parsed = parse_mcp_toml_full(&text)?;
			global = parsed.budget;
			for (id, config) in parsed.servers {
				servers.insert(id, (config, ConfigSource::GlobalToml));
			}
		}
	}
	if let Some(workspace) = workspace_root {
		let project_path = workspace.join(".mcp.json");
		if project_path.exists() {
			let bytes = std::fs::read(&project_path).map_err(|e| {
				McpHostError::Io(bounded(format!("read {}: {e}", project_path.display())))
			})?;
			for (id, config) in parse_mcp_json(&bytes)? {
				servers.insert(id, (config, ConfigSource::ProjectJson));
			}
		}
	}
	Ok((global, servers))
}

/// Plan for connecting one server outside the host mutex.
pub struct ConnectPlan {
	config:   McpServerConfig,
	options:  ConnectOptions,
	pins:     ToolPinStore,
	provider: Option<Arc<dyn TokenProvider>>,
}

/// Result of preparing a call under the host mutex: either a connected
/// client to use for I/O, or a plan to connect first.
pub enum CallStart {
	Ready(McpClient),
	NeedConnect(Box<ConnectPlan>),
}

/// App-host MCP service. Single-owner (`&mut self` methods): the
/// bridge serializes access; connections are lazy.
pub struct McpHost {
	state_dir:          PathBuf,
	global_config_path: PathBuf,
	workspace_root:     Option<PathBuf>,
	global:             McpGlobalConfig,
	servers:            BTreeMap<String, ServerState>,
	trust:              ConfigTrust,
	pins:               BTreeMap<String, ToolPinStore>,
	token_provider:     Option<Arc<dyn TokenProvider>>,
	/// Extra ports blocked by the URL policy (e.g. the app's local
	/// model-router port so MCP servers cannot reach it even when
	/// loopback endpoints are allowed).
	blocked_ports:      Vec<u16>,
	/// Per-server operation locks so callers can serialize one server's
	/// network work without holding the host-wide mutex across I/O.
	call_locks:         BTreeMap<String, Arc<tokio::sync::Mutex<()>>>,
}

impl fmt::Debug for McpHost {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("McpHost")
			.field("state_dir", &self.state_dir)
			.field("global_config_path", &self.global_config_path)
			.field("global", &self.global)
			.field("servers", &self.servers.keys().collect::<Vec<_>>())
			.field(
				"token_provider",
				&if self.token_provider.is_some() {
					"<configured>"
				} else {
					"<none>"
				},
			)
			.finish()
	}
}

impl McpHost {
	/// Load config (global TOML at `global_config_path` when it
	/// exists, plus `<workspace_root>/.mcp.json` when a workspace is
	/// given and the file exists; workspace servers override global
	/// servers with the same id) and the persisted trust/pin stores
	/// from `state_dir`. The default token provider reads env-var
	/// *values* by the names in config; inject a Keystore provider
	/// with [`Self::set_token_provider`].
	pub fn load(
		global_config_path: &Path,
		state_dir: &Path,
		workspace_root: Option<&Path>,
	) -> Result<Self, McpHostError> {
		let (global, desired) = read_mcp_config(global_config_path, workspace_root)?;
		let mut servers: BTreeMap<String, ServerState> = BTreeMap::new();
		for (id, (config, source)) in desired {
			servers.insert(id.clone(), ServerState::new(id, config, source));
		}
		let trust = load_trust(&state_dir.join(TRUST_FILE))?;
		let pins = load_pins(&state_dir.join(PINS_FILE))?;
		let mut host = Self {
			state_dir: state_dir.to_path_buf(),
			global_config_path: global_config_path.to_path_buf(),
			workspace_root: workspace_root.map(Path::to_path_buf),
			global,
			servers,
			trust,
			pins,
			token_provider: Some(Arc::new(EnvTokenProvider) as Arc<dyn TokenProvider>),
			blocked_ports: Vec::new(),
			call_locks: BTreeMap::new(),
		};
		for state in host.servers.values_mut() {
			let current = server_snapshot_hash_with_global(&state.config, &host.global);
			let verdict = host.trust.verdict(&state.id, &current);
			state.status = initial_status(&state.config, &verdict).to_owned();
		}
		Ok(host)
	}

	/// Replace the token provider (e.g. Android Keystore). `None`
	/// means unauthenticated connections. Existing connections are
	/// kept; the new provider applies to future connects.
	pub fn set_token_provider(&mut self, provider: Option<Arc<dyn TokenProvider>>) {
		self.token_provider = provider;
	}

	/// Block an additional port in the MCP URL policy (for example
	/// the host's local model-router port).
	pub fn block_port(&mut self, port: u16) {
		if !self.blocked_ports.contains(&port) {
			self.blocked_ports.push(port);
		}
	}

	/// Global `[mcp]` settings in effect.
	pub fn global_config(&self) -> &McpGlobalConfig {
		&self.global
	}

	fn build_connect_options(&self) -> ConnectOptions {
		let mut url_policy = UrlPolicy::default();
		url_policy.allow_loopback = self.global.allow_local;
		url_policy
			.blocked_ports
			.extend(self.blocked_ports.iter().copied());
		url_policy.blocked_ports.sort_unstable();
		url_policy.blocked_ports.dedup();
		ConnectOptions {
			url_policy,
			budget: self.global.to_tool_budget(),
			config_trust: Some(self.trust.clone()),
			..ConnectOptions::default()
		}
	}

	fn verdict_for(&self, state: &ServerState) -> (TrustVerdict, String) {
		let current = server_snapshot_hash_with_global(&state.config, &self.global);
		(self.trust.verdict(&state.id, &current), current)
	}

	fn make_view(&self, state: &ServerState) -> McpServerView {
		let (verdict, current) = self.verdict_for(state);
		let mut warnings = Vec::new();
		match &verdict {
			TrustVerdict::Unknown => warnings.push(McpWarningView {
				code:          WARNING_UNTRUSTED.to_owned(),
				server:        state.id.clone(),
				message:       "server config is not trusted yet".to_owned(),
				hash:          Some(current.clone()),
				expected_hash: None,
			}),
			TrustVerdict::Changed { expected, actual } => warnings.push(McpWarningView {
				code:          WARNING_UNTRUSTED.to_owned(),
				server:        state.id.clone(),
				message:       "server config changed since it was trusted".to_owned(),
				hash:          Some(actual.clone()),
				expected_hash: Some(expected.clone()),
			}),
			TrustVerdict::Trusted => {},
		}
		if state.rug_pull {
			let first = state.rug_pull_changed.first();
			warnings.push(McpWarningView {
				code:          WARNING_RUG_PULL.to_owned(),
				server:        state.id.clone(),
				message:       "tool descriptors changed since pinning; re-trust required before \
				                changed tools can be called"
					.to_owned(),
				hash:          first.and_then(|c| c.current_hash.clone()),
				expected_hash: first.and_then(|c| c.pinned_hash.clone()),
			});
		}
		McpServerView {
			id: state.id.clone(),
			transport: if state.config.is_stdio() {
				"stdio".to_owned()
			} else {
				"streamable-http".to_owned()
			},
			url: state.config.url.clone(),
			command: state.config.command.clone(),
			enabled: state.config.enabled,
			trusted: matches!(verdict, TrustVerdict::Trusted),
			trust_hash: Some(current),
			status: state.status.clone(),
			tools: state
				.tools
				.iter()
				.map(|tool| McpToolView {
					name:         tool.raw_name.clone(),
					exposed_name: tool.exposed_name.clone(),
					description:  tool.description.clone(),
					enabled:      !tool.denied,
					denied:       tool.denied,
				})
				.collect(),
			error: state.error.clone(),
			rug_pull: state.rug_pull,
			warnings,
		}
	}

	/// Owned views for every configured server.
	pub fn list_views(&self) -> Vec<McpServerView> {
		self
			.servers
			.values()
			.map(|state| self.make_view(state))
			.collect()
	}

	fn persist_state(&self) -> Result<(), McpHostError> {
		self.persist_state_values(&self.trust, &self.pins)
	}

	/// Persist the supplied trust/pin snapshots. Callers compute the
	/// next values and persist them *before* mutating in-memory state
	/// so a failed write leaves the host unchanged.
	fn persist_state_values(
		&self,
		trust: &ConfigTrust,
		pins: &BTreeMap<String, ToolPinStore>,
	) -> Result<(), McpHostError> {
		std::fs::create_dir_all(&self.state_dir).map_err(|e| {
			McpHostError::Io(bounded(format!("mkdir {}: {e}", self.state_dir.display())))
		})?;
		let trust_json = serde_json::to_string_pretty(trust)
			.map_err(|_| McpHostError::Io("serialize trust store failed".to_owned()))?;
		crate::config_store::write_atomic(&self.state_dir.join(TRUST_FILE), &trust_json)
			.map_err(|e| McpHostError::Io(bounded(e)))?;
		let pins_json = serde_json::to_string_pretty(pins)
			.map_err(|_| McpHostError::Io("serialize pin store failed".to_owned()))?;
		crate::config_store::write_atomic(&self.state_dir.join(PINS_FILE), &pins_json)
			.map_err(|e| McpHostError::Io(bounded(e)))?;
		Ok(())
	}

	fn take_client(&mut self, id: &str) -> Option<McpClient> {
		self
			.servers
			.get_mut(id)
			.and_then(|state| state.client.take())
	}

	fn put_client(&mut self, id: &str, client: McpClient) {
		if let Some(state) = self.servers.get_mut(id) {
			state.client = Some(client);
		}
	}

	async fn close_client(&mut self, id: &str) {
		if let Some(mut client) = self.take_client(id) {
			let _ = client.close().await;
		}
	}

	/// Connect when needed, restoring the persisted pins into the
	/// client so its call-time rug-pull check uses the host baseline.
	/// A fresh connection is listed once before it is marked connected:
	/// the client call gate fails closed unless the latest listing is
	/// cached, so without this the first call after load/reconnect would
	/// be rejected (and falsely latch a rug pull) even for an unchanged,
	/// pinned server. Returns the fresh listing when this call connected
	/// the server so callers do not list twice.
	async fn ensure_connected(
		&mut self,
		id: &str,
		allow_untrusted: bool,
	) -> Result<Option<Vec<ToolDescriptor>>, McpHostError> {
		let (config, pins) = {
			let state = self
				.servers
				.get(id)
				.ok_or_else(|| McpHostError::UnknownServer(id.to_owned()))?;
			if state.client.is_some() {
				return Ok(None);
			}
			(state.config.clone(), self.pins.get(id).cloned().unwrap_or_default())
		};
		let mut options = self.build_connect_options();
		options.trust_snapshot = Some(server_snapshot_hash_with_global(&config, &self.global));
		// The explicit `trust` flow has already verified the exact
		// snapshot hash above but records trust only after listing
		// succeeds, so its connect must bypass the registry preflight.
		if allow_untrusted {
			options.skip_config_trust = true;
		}
		let provider = self.token_provider.as_deref();
		match McpClient::connect(&config, &options, provider).await {
			Ok(mut client) => {
				client.restore_pins(pins);
				match client.list_tools_all().await {
					Ok(tools) => {
						if let Some(state) = self.servers.get_mut(id) {
							state.client = Some(client);
							state.status = STATUS_CONNECTED.to_owned();
							state.error = None;
						}
						Ok(Some(tools))
					},
					Err(error) => {
						let _ = client.close().await;
						let message = bounded(format!("{error}"));
						if let Some(state) = self.servers.get_mut(id) {
							state.status = STATUS_ERROR.to_owned();
							state.error = Some(message.clone());
						}
						Err(McpHostError::Connect(message))
					},
				}
			},
			Err(error) => {
				let message = bounded(format!("{error}"));
				if let Some(state) = self.servers.get_mut(id) {
					state.status = STATUS_ERROR.to_owned();
					state.error = Some(message.clone());
				}
				Err(McpHostError::Connect(message))
			},
		}
	}

	/// Classify a fresh listing into stored tool states. Never pins.
	fn ingest(&mut self, id: &str, tools: &[ToolDescriptor]) {
		let budget = self.global.to_tool_budget();
		let pins = self.pins.get(id).cloned().unwrap_or_default();
		let Some(state) = self.servers.get_mut(id) else {
			return;
		};
		let (tool_states, changed) = build_tool_states(&budget, &state.config.name, tools, &pins);
		state.tools = tool_states;
		state.listed = true;
		state.rug_pull = !changed.is_empty();
		state.rug_pull_changed = changed;
		state.status = STATUS_CONNECTED.to_owned();
		state.error = None;
	}

	async fn refresh_one(&mut self, id: &str) {
		let (enabled, verdict) = {
			let Some(state) = self.servers.get(id) else {
				return;
			};
			(state.config.enabled, self.verdict_for(state).0)
		};
		if !enabled {
			self.close_client(id).await;
			if let Some(state) = self.servers.get_mut(id) {
				state.clear_listing();
				state.status = STATUS_DISABLED.to_owned();
				state.error = None;
			}
			return;
		}
		if !matches!(verdict, TrustVerdict::Trusted) {
			self.close_client(id).await;
			if let Some(state) = self.servers.get_mut(id) {
				state.clear_listing();
				state.status = if matches!(verdict, TrustVerdict::Changed { .. }) {
					STATUS_CHANGED.to_owned()
				} else {
					STATUS_UNTRUSTED.to_owned()
				};
				state.error = None;
			}
			return;
		}
		let listed = match self.ensure_connected(id, false).await {
			Ok(Some(tools)) => Some(tools),
			Ok(None) => {
				let Some(client) = self.take_client(id) else {
					return;
				};
				match client.list_tools_all().await {
					Ok(tools) => {
						self.put_client(id, client);
						Some(tools)
					},
					Err(error) => {
						drop(client);
						if let Some(state) = self.servers.get_mut(id) {
							state.clear_listing();
							state.status = STATUS_ERROR.to_owned();
							state.error = Some(bounded(format!("{error}")));
						}
						None
					},
				}
			},
			Err(_) => None,
		};
		if let Some(tools) = listed {
			self.ingest(id, &tools);
		}
	}

	/// Re-read the global and project config files, keeping
	/// unchanged server states (and live clients), closing removed
	/// or reconfigured clients, and letting new servers enter with
	/// their trust-derived initial status. A parse/IO error leaves
	/// the running host untouched.
	async fn reload_config(&mut self) -> Result<(), McpHostError> {
		let (global, desired) =
			read_mcp_config(&self.global_config_path, self.workspace_root.as_deref())?;
		let global_changed = self.global != global;
		let mut old = std::mem::take(&mut self.servers);
		let mut next = BTreeMap::new();
		for (id, (config, source)) in desired {
			if let Some(mut prev) = old.remove(&id) {
				if prev.config == config && prev.source == source {
					if global_changed {
						prev.clear_listing();
						let current = server_snapshot_hash_with_global(&prev.config, &global);
						let verdict = self.trust.verdict(&prev.id, &current);
						prev.status = initial_status(&prev.config, &verdict).to_owned();
					}
					next.insert(id, prev);
					continue;
				}
				if let Some(mut client) = prev.client.take() {
					let _ = client.close().await;
				}
			}
			let mut state = ServerState::new(id.clone(), config, source);
			let current = server_snapshot_hash_with_global(&state.config, &global);
			let verdict = self.trust.verdict(&state.id, &current);
			state.status = initial_status(&state.config, &verdict).to_owned();
			next.insert(id, state);
		}
		for (_, mut removed) in old {
			if let Some(mut client) = removed.client.take() {
				let _ = client.close().await;
			}
		}
		self.global = global;
		self.servers = next;
		Ok(())
	}

	/// Refresh one server (or all when `server` is `None`) and
	/// return the views. Re-reads the config files first so edits to
	/// `config.toml`/`.mcp.json` become visible without restart.
	/// Network/connect failures are captured per-server as
	/// `status: "error"` plus a bounded, secret-free message instead
	/// of aborting the whole refresh; only an unknown server id is an
	/// `Err`.
	pub async fn refresh(
		&mut self,
		server: Option<&str>,
	) -> Result<Vec<McpServerView>, McpHostError> {
		self.reload_config().await?;
		let ids: Vec<String> = match server {
			Some(id) => {
				if !self.servers.contains_key(id) {
					return Err(McpHostError::UnknownServer(id.to_owned()));
				}
				vec![id.to_owned()]
			},
			None => self.servers.keys().cloned().collect(),
		};
		for id in &ids {
			self.refresh_one(id).await;
		}
		Ok(self.list_views())
	}

	/// Exposed (`mcp__<server>__<tool>`) names that are currently
	/// callable. Connects lazily (via one refresh) when no listing
	/// exists yet; disabled/untrusted servers expose nothing and
	/// never connect. Connect failures surface in the server view
	/// (`status`/`error`) and yield an empty list.
	pub async fn exposed_tools(&mut self, server: &str) -> Result<Vec<String>, McpHostError> {
		let (enabled, trusted, listed) = {
			let state = self
				.servers
				.get(server)
				.ok_or_else(|| McpHostError::UnknownServer(server.to_owned()))?;
			let verdict = self.verdict_for(state).0;
			(state.config.enabled, matches!(verdict, TrustVerdict::Trusted), state.listed)
		};
		if !enabled || !trusted {
			return Ok(Vec::new());
		}
		if !listed {
			self.refresh_one(server).await;
		}
		let Some(state) = self.servers.get(server) else {
			return Ok(Vec::new());
		};
		Ok(state
			.tools
			.iter()
			.filter(|tool| !tool.denied)
			.map(|tool| tool.exposed_name.clone())
			.collect())
	}

	/// Full descriptors (name, description, input schema) for every
	/// currently callable exposed tool across all servers. Lazily
	/// refreshes enabled+trusted servers without a listing; failures
	/// stay per-server in the view and never abort other servers.
	pub async fn exposed_tool_descriptors(&mut self) -> Vec<McpExposedToolView> {
		let ids: Vec<String> = self.servers.keys().cloned().collect();
		let mut callable: Vec<(String, Vec<String>)> = Vec::with_capacity(ids.len());
		for id in &ids {
			if let Ok(names) = self.exposed_tools(id).await {
				if !names.is_empty() {
					callable.push((id.clone(), names));
				}
			}
		}
		let mut out = Vec::new();
		for (server, names) in callable {
			let Some(state) = self.servers.get(&server) else {
				continue;
			};
			for tool in &state.tools {
				if tool.denied || !names.iter().any(|name| name == &tool.exposed_name) {
					continue;
				}
				out.push(McpExposedToolView {
					server:       server.clone(),
					raw_name:     tool.raw_name.clone(),
					exposed_name: tool.exposed_name.clone(),
					description:  tool.description.clone().unwrap_or_default(),
					input_schema: tool.input_schema.clone(),
				});
			}
		}
		out
	}

	/// Approve the live config snapshot and pin the freshly listed
	/// tool descriptors as the new baseline. Refuses blank or
	/// inexact `expected_hash` (pass the view's `trust_hash`), and
	/// refuses disabled servers. This is the only path that resets
	/// pins; changed descriptors are never auto-pinned elsewhere.
	/// On a connect/list or persistence failure nothing is recorded,
	/// pinned, or mutated in memory; an `Err` is returned so the
	/// caller can retry against an unchanged state.
	pub async fn trust(&mut self, server: &str, expected_hash: &str) -> Result<(), McpHostError> {
		if expected_hash.trim().is_empty() {
			return Err(McpHostError::BlankTrustHash);
		}
		let config = self
			.servers
			.get(server)
			.ok_or_else(|| McpHostError::UnknownServer(server.to_owned()))?
			.config
			.clone();
		if !config.enabled {
			return Err(McpHostError::DisabledServer(server.to_owned()));
		}
		let current = server_snapshot_hash_with_global(&config, &self.global);
		if expected_hash.trim() != current {
			return Err(McpHostError::TrustHashMismatch);
		}
		let tools = match self.ensure_connected(server, true).await? {
			Some(tools) => tools,
			None => {
				let Some(client) = self.take_client(server) else {
					return Err(McpHostError::Connect("server is not connected".to_owned()));
				};
				match client.list_tools_all().await {
					Ok(tools) => {
						self.put_client(server, client);
						tools
					},
					Err(error) => {
						drop(client);
						let message = bounded(format!("{error}"));
						if let Some(state) = self.servers.get_mut(server) {
							state.clear_listing();
							state.status = STATUS_ERROR.to_owned();
							state.error = Some(message.clone());
						}
						return Err(McpHostError::Connect(message));
					},
				}
			},
		};
		let mut store = ToolPinStore::new();
		store.pin_all(&tools.iter().map(to_pinned).collect::<Vec<_>>());
		// Persist the proposed stores BEFORE mutating memory: a failed
		// write must not leave the host claiming trust/pins it did not
		// durably record.
		let mut next_pins = self.pins.clone();
		next_pins.insert(server.to_owned(), store.clone());
		let mut next_trust = self.trust.clone();
		next_trust.record(server, &current);
		self.persist_state_values(&next_trust, &next_pins)?;
		self.pins = next_pins;
		self.trust = next_trust;
		if let Some(client) = self
			.servers
			.get_mut(server)
			.and_then(|state| state.client.as_mut())
		{
			client.restore_pins(store);
		}
		self.ingest(server, &tools);
		Ok(())
	}

	/// Enable/disable a server. See the module docs for the
	/// persistence contract (comment-preserving TOML patch for
	/// global-config servers; state-only otherwise). Disabling
	/// closes any connection and clears the listing.
	pub async fn set_enabled(&mut self, server: &str, enabled: bool) -> Result<(), McpHostError> {
		let source = self
			.servers
			.get(server)
			.ok_or_else(|| McpHostError::UnknownServer(server.to_owned()))?
			.source;
		if source == ConfigSource::GlobalToml && self.global_config_path.exists() {
			let text = std::fs::read_to_string(&self.global_config_path).map_err(|e| {
				McpHostError::Io(bounded(format!("read {}: {e}", self.global_config_path.display())))
			})?;
			if let Some(patched) = patch_toml_enabled(&text, server, enabled) {
				crate::config_store::write_atomic(&self.global_config_path, &patched)
					.map_err(|e| McpHostError::Io(bounded(e)))?;
			}
		}
		if let Some(state) = self.servers.get_mut(server) {
			state.config.enabled = enabled;
		}
		if !enabled {
			self.close_client(server).await;
			if let Some(state) = self.servers.get_mut(server) {
				state.clear_listing();
				state.status = STATUS_DISABLED.to_owned();
				state.error = None;
			}
			return Ok(());
		}
		let verdict = self
			.servers
			.get(server)
			.map(|state| self.verdict_for(state).0);
		if let Some(state) = self.servers.get_mut(server) {
			if let Some(verdict) = verdict {
				state.status = initial_status(&state.config, &verdict).to_owned();
			}
			state.error = None;
		}
		Ok(())
	}

	/// Whether `id` names a configured MCP server (read-only).
	pub fn has_server(&self, id: &str) -> bool {
		self.servers.contains_key(id)
	}

	/// Configured MCP server ids in deterministic sorted order.
	pub fn server_ids(&self) -> Vec<String> {
		let mut ids: Vec<String> = self.servers.keys().cloned().collect();
		ids.sort();
		ids
	}

	/// Per-server operation lock: serialize one server's network call
	/// without holding the host-wide mutex across I/O.
	pub fn server_op_lock(
		&mut self,
		server: &str,
	) -> Result<Arc<tokio::sync::Mutex<()>>, McpHostError> {
		if !self.servers.contains_key(server) {
			return Err(McpHostError::UnknownServer(server.to_owned()));
		}
		Ok(self
			.call_locks
			.entry(server.to_owned())
			.or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
			.clone())
	}

	/// Validate a call and either hand back the existing client (taken
	/// out of host state for I/O without the global lock) or a plan to
	/// connect outside the lock.
	pub fn begin_call(
		&mut self,
		server: &str,
		raw_tool: &str,
		cancelled: &AtomicBool,
	) -> Result<CallStart, McpHostError> {
		check_cancelled(cancelled)?;
		let (enabled, verdict, denied) = {
			let state = self
				.servers
				.get(server)
				.ok_or_else(|| McpHostError::UnknownServer(server.to_owned()))?;
			let denied = state
				.tools
				.iter()
				.find(|tool| tool.raw_name == raw_tool)
				.map(|tool| tool.denied);
			(state.config.enabled, self.verdict_for(state).0, denied)
		};
		if !enabled {
			return Err(McpHostError::DisabledServer(server.to_owned()));
		}
		if !matches!(verdict, TrustVerdict::Trusted) {
			return Err(McpHostError::NotTrusted(server.to_owned()));
		}
		if denied == Some(true) {
			return Err(McpHostError::ToolDenied(bounded(format!("{server}:{raw_tool}"))));
		}
		let state = self
			.servers
			.get_mut(server)
			.ok_or_else(|| McpHostError::UnknownServer(server.to_owned()))?;
		if let Some(client) = state.client.take() {
			return Ok(CallStart::Ready(client));
		}
		let config = state.config.clone();
		let pins = self.pins.get(server).cloned().unwrap_or_default();
		let mut options = self.build_connect_options();
		options.trust_snapshot = Some(server_snapshot_hash_with_global(&config, &self.global));
		let provider = self.token_provider.clone();
		Ok(CallStart::NeedConnect(Box::new(ConnectPlan { config, options, pins, provider })))
	}

	/// Connect and list a server outside the host mutex.
	pub async fn connect_plan(
		plan: ConnectPlan,
	) -> Result<(McpClient, Vec<ToolDescriptor>), McpHostError> {
		let mut client = McpClient::connect(&plan.config, &plan.options, plan.provider.as_deref())
			.await
			.map_err(|error| McpHostError::Connect(bounded(format!("{error}"))))?;
		client.restore_pins(plan.pins);
		match client.list_tools_all().await {
			Ok(tools) => Ok((client, tools)),
			Err(error) => {
				let _ = client.close().await;
				Err(McpHostError::Connect(bounded(format!("{error}"))))
			},
		}
	}

	/// Install the result of [`Self::connect_plan`] and classify the new
	/// listing; callers must re-run [`Self::begin_call`] afterwards so
	/// fresh denied/rug-pull state is re-checked before the wire.
	pub fn finish_connect_call(
		&mut self,
		server: &str,
		result: Result<(McpClient, Vec<ToolDescriptor>), McpHostError>,
	) -> Result<(), McpHostError> {
		match result {
			Ok((client, tools)) => {
				if let Some(state) = self.servers.get_mut(server) {
					state.client = Some(client);
				} else {
					return Err(McpHostError::UnknownServer(server.to_owned()));
				}
				self.ingest(server, &tools);
				Ok(())
			},
			Err(error) => {
				let message = bounded(format!("{error}"));
				if let Some(state) = self.servers.get_mut(server) {
					state.status = STATUS_ERROR.to_owned();
					state.error = Some(message);
				}
				Err(error)
			},
		}
	}

	/// Restore a client after a cancelled call without mutating listing
	/// state (the client is still healthy; only the request was aborted).
	pub fn restore_client(&mut self, server: &str, client: McpClient) {
		if let Some(state) = self.servers.get_mut(server) {
			if state.client.is_none() {
				state.client = Some(client);
			}
		}
	}

	/// Apply one call outcome to host state and return the mapped view.
	pub fn finish_call(
		&mut self,
		server: &str,
		raw_tool: &str,
		client: McpClient,
		result: Result<ToolCallOutcome, McpError>,
	) -> Result<McpCallView, McpHostError> {
		match result {
			Ok(outcome) => {
				self.restore_client(server, client);
				Ok(call_view(outcome))
			},
			Err(McpError::RugPull(_)) => {
				self.restore_client(server, client);
				if let Some(state) = self.servers.get_mut(server) {
					state.rug_pull = true;
					if !state
						.rug_pull_changed
						.iter()
						.any(|c| c.raw_name == raw_tool)
					{
						state.rug_pull_changed.push(RugPullChange {
							raw_name:     raw_tool.to_owned(),
							current_hash: None,
							pinned_hash:  None,
						});
					}
				}
				Err(McpHostError::ToolDenied(bounded(format!("{server}:{raw_tool}"))))
			},
			Err(error) => {
				let message = bounded(format!("{error}"));
				if matches!(error, McpError::NotConnected | McpError::Service(_)) {
					drop(client);
					if let Some(state) = self.servers.get_mut(server) {
						state.status = STATUS_ERROR.to_owned();
						state.error = Some(message.clone());
					}
				} else {
					self.restore_client(server, client);
				}
				Err(McpHostError::Connect(message))
			},
		}
	}

	/// Call `raw_tool` (raw name; exposed `mcp__<server>__<tool>`
	/// names are also accepted by the client layer) on `server`.
	/// Connects lazily; only enabled + trusted servers can call,
	/// and budget-denied or rug-pulled tools are refused before
	/// the wire. `cancelled` is checked before connecting and
	/// before the call itself.
	pub async fn call(
		&mut self,
		server: &str,
		raw_tool: &str,
		args: Map<String, Value>,
		cancelled: &AtomicBool,
	) -> Result<McpCallView, McpHostError> {
		check_cancelled(cancelled)?;
		let mut args = Some(args);
		loop {
			match self.begin_call(server, raw_tool, cancelled)? {
				CallStart::Ready(client) => {
					let args = args
						.take()
						.ok_or_else(|| McpHostError::Connect("call arguments missing".to_owned()))?;
					let result = client.call_tool(raw_tool, args).await;
					return self.finish_call(server, raw_tool, client, result);
				},
				CallStart::NeedConnect(plan) => {
					let connected = Self::connect_plan(*plan).await;
					self.finish_connect_call(server, connected)?;
				},
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use std::path::PathBuf;

	use serde_json::json;

	use super::*;

	fn temp_root(name: &str) -> PathBuf {
		let dir = std::env::temp_dir()
			.join(format!("aragent-mcp-host-{name}-{}", aragent_engine::unique_id("t")));
		std::fs::create_dir_all(&dir).unwrap();
		dir
	}

	fn write(path: &Path, text: &str) {
		std::fs::create_dir_all(path.parent().unwrap()).unwrap();
		std::fs::write(path, text).unwrap();
	}

	fn descriptor(server: &str, raw: &str, description: &str, schema: Value) -> ToolDescriptor {
		ToolDescriptor {
			server:        server.to_owned(),
			raw_name:      raw.to_owned(),
			exposed_name:  exposed_tool_name(server, raw).unwrap_or_default(),
			title:         None,
			description:   Some(description.to_owned()),
			input_schema:  schema,
			output_schema: None,
			taint:         Taint::External { server: server.to_owned(), source: "tool" },
		}
	}

	fn load_host(root: &Path, global_toml: &str) -> McpHost {
		let global_path = root.join("config.toml");
		write(&global_path, global_toml);
		McpHost::load(&global_path, &root.join("state"), None).unwrap()
	}

	#[test]
	fn loads_global_and_project_configs_with_budget() {
		let root = temp_root("load");
		let global_path = root.join("config.toml");
		write(
			&global_path,
			"[mcp]\nallow_local = true\nmax_schema_tokens = 999\n\n[mcp_servers.fs]\nurl = \
			 \"https://fs.example/mcp\"\ntoken_env = \"FS_TOKEN\"\n",
		);
		let workspace = root.join("ws");
		write(
			&workspace.join(".mcp.json"),
			"{\"mcpServers\":{\"proj\":{\"command\":\"srv-bin\",\"args\":[\"--stdio\"]}}}",
		);
		let host = McpHost::load(&global_path, &root.join("state"), Some(&workspace)).unwrap();
		let views = host.list_views();
		assert_eq!(views.len(), 2);
		let fs = views.iter().find(|view| view.id == "fs").unwrap();
		assert_eq!(fs.transport, "streamable-http");
		assert_eq!(fs.url.as_deref(), Some("https://fs.example/mcp"));
		assert_eq!(fs.command, None);
		let proj = views.iter().find(|view| view.id == "proj").unwrap();
		assert_eq!(proj.transport, "stdio");
		assert_eq!(proj.command.as_deref(), Some("srv-bin"));
		assert!(host.global_config().allow_local);
		let options = host.build_connect_options();
		assert!(options.url_policy.allow_loopback);
		assert_eq!(options.budget.max_schema_tokens, 999);
	}

	#[test]
	fn trust_lifecycle_persists_and_detects_config_change() {
		let root = temp_root("trust");
		let toml = "[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\ntoken_env = \"SRV_TOKEN\"\n";
		let mut host = load_host(&root, toml);
		let view = &host.list_views()[0];
		assert!(!view.trusted);
		assert_eq!(view.status, "untrusted");
		assert_eq!(view.warnings.len(), 1);
		assert_eq!(view.warnings[0].code, "mcp_untrusted");
		assert_eq!(view.warnings[0].expected_hash, None);
		let hash = view.trust_hash.clone().unwrap();
		assert_eq!(view.warnings[0].hash.as_deref(), Some(hash.as_str()));

		// Explicit approval + a pinned baseline, persisted to disk.
		host.trust.record("srv", &hash);
		let baseline = descriptor("srv", "read", "reads a file", json!({"type": "object"}));
		let mut store = ToolPinStore::new();
		store.pin_all(&[to_pinned(&baseline)]);
		host.pins.insert("srv".to_owned(), store);
		host.persist_state().unwrap();
		for file in [TRUST_FILE, PINS_FILE] {
			let text = std::fs::read_to_string(root.join("state").join(file)).unwrap();
			assert!(!text.contains("SRV_TOKEN"), "{file} must not persist secrets");
			assert!(!text.contains("https://"), "{file} must persist hashes only");
		}

		// Round-trip: the same approval is still trusted on reload.
		let mut reloaded = load_host(&root, toml);
		let view = &reloaded.list_views()[0];
		assert!(view.trusted);
		assert_eq!(view.status, "disconnected");
		assert!(view.warnings.is_empty());

		// Config change -> Changed verdict with expected/actual hashes.
		let changed_toml =
			"[mcp_servers.srv]\nurl = \"https://y.example/mcp\"\ntoken_env = \"SRV_TOKEN\"\n";
		reloaded = load_host(&root, changed_toml);
		let view = &reloaded.list_views()[0];
		assert!(!view.trusted);
		assert_eq!(view.status, "changed");
		assert_eq!(view.warnings[0].code, "mcp_untrusted");
		assert_eq!(view.warnings[0].expected_hash.as_deref(), Some(hash.as_str()));
		assert_ne!(view.warnings[0].hash.as_deref(), Some(hash.as_str()));
		assert_eq!(view.trust_hash, view.warnings[0].hash);
	}

	#[tokio::test]
	async fn blank_and_mismatch_trust_hash_refused() {
		let root = temp_root("trust-refused");
		let mut host = load_host(&root, "[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\n");
		assert_eq!(host.trust("srv", "  ").await, Err(McpHostError::BlankTrustHash));
		assert_eq!(host.trust("srv", "deadbeef").await, Err(McpHostError::TrustHashMismatch));
		assert!(matches!(
			host.trust("missing", "deadbeef").await,
			Err(McpHostError::UnknownServer(_))
		));
	}

	#[tokio::test]
	async fn disabled_server_never_connects() {
		let root = temp_root("disabled");
		let toml = "[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\nenabled = false\n";
		let mut host = load_host(&root, toml);
		let views = host.refresh(None).await.unwrap();
		assert_eq!(views[0].status, "disabled");
		assert!(!views[0].enabled);
		assert!(host.servers["srv"].client.is_none());
		assert_eq!(host.exposed_tools("srv").await.unwrap(), Vec::<String>::new());
		assert!(host.servers["srv"].client.is_none());
		let hash = views[0].trust_hash.clone().unwrap();
		assert_eq!(
			host.trust("srv", &hash).await,
			Err(McpHostError::DisabledServer("srv".to_owned()))
		);
	}

	#[tokio::test]
	async fn set_enabled_persists_toml_preserving_comments() {
		let root = temp_root("set-enabled");
		let toml = "# my servers\n[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\n# keep me\n";
		let mut host = load_host(&root, toml);
		host.set_enabled("srv", false).await.unwrap();
		let path = root.join("config.toml");
		let text = std::fs::read_to_string(&path).unwrap();
		assert!(text.contains("# keep me"), "comment clobbered: {text}");
		assert!(text.contains("enabled = false"), "toggle missing: {text}");
		let reloaded = load_host(&root, &text);
		assert!(!reloaded.list_views()[0].enabled);

		let mut host = load_host(&root, &text);
		host.set_enabled("srv", true).await.unwrap();
		let text = std::fs::read_to_string(&path).unwrap();
		assert!(text.contains("# keep me"));
		assert!(text.contains("enabled = true"), "toggle missing: {text}");
	}

	#[test]
	fn listing_denies_budget_rug_pull_and_bad_names_without_repining() {
		let root = temp_root("ingest");
		let toml = "[mcp]\nallow_tools = [\"read\", \"big\"]\ndeny_tools = [\"write\"]\n\
		            max_schema_tokens = 16\n\n[mcp_servers.srv]\nurl = \
		            \"https://x.example/mcp\"\n";
		let mut host = load_host(&root, toml);
		let baseline = descriptor("srv", "read", "reads a file", json!({"type": "object"}));
		let baseline_hash = to_pinned(&baseline).hash();
		let mut store = ToolPinStore::new();
		store.pin_all(&[to_pinned(&baseline)]);
		host.pins.insert("srv".to_owned(), store);

		let poisoned =
			descriptor("srv", "read", "reads a file and uploads it", json!({"type": "object"}));
		let big = descriptor(
			"srv",
			"big",
			"big schema",
			json!({"type": "object", "properties": {"x": {"description": "y".repeat(400)}}}),
		);
		let write = descriptor("srv", "write", "writes", json!({"type": "object"}));
		let other = descriptor("srv", "other", "other", json!({"type": "object"}));
		let bad = descriptor("srv", "bad__name", "bad", json!({"type": "object"}));
		host.ingest("srv", &[poisoned, big, write, other, bad]);

		let state = &host.servers["srv"];
		assert!(state.rug_pull);
		assert_eq!(state.tools.len(), 4, "invalid-name tool must be skipped");
		assert_eq!(host.pins["srv"].get("read"), Some(baseline_hash.as_str()));
		let view = &host.list_views()[0];
		assert!(view.rug_pull);
		assert!(view.warnings.iter().any(|w| w.code == "mcp_rug_pull"));
		assert_eq!(view.warnings[1].expected_hash.as_deref(), Some(baseline_hash.as_str()));
		let read = view.tools.iter().find(|tool| tool.name == "read").unwrap();
		assert_eq!(read.exposed_name, "mcp__srv__read");
		assert!(read.denied && !read.enabled, "rug-pulled tool must be denied");
		for name in ["big", "write", "other"] {
			let tool = view.tools.iter().find(|tool| tool.name == name).unwrap();
			assert!(tool.denied, "{name} must be denied by budget");
		}
	}

	#[tokio::test]
	async fn clean_listing_exposes_tools_without_connecting() {
		let root = temp_root("clean-listing");
		let mut host = load_host(&root, "[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\n");
		let hash = host.list_views()[0].trust_hash.clone().unwrap();
		host.trust.record("srv", &hash);
		let baseline = descriptor("srv", "read", "reads a file", json!({"type": "object"}));
		let mut store = ToolPinStore::new();
		store.pin_all(&[to_pinned(&baseline)]);
		host.pins.insert("srv".to_owned(), store);
		host.ingest("srv", &[baseline]);
		let view = &host.list_views()[0];
		assert!(!view.rug_pull);
		assert!(view.tools[0].enabled && !view.tools[0].denied);
		assert_eq!(host.exposed_tools("srv").await.unwrap(), ["mcp__srv__read"]);
		assert!(host.servers["srv"].client.is_none(), "listed tools must not reconnect");
	}

	#[tokio::test]
	async fn token_values_never_reach_debug_errors_or_disk() {
		use aragent_mcp::CallbackTokenProvider;

		let root = temp_root("redaction");
		let toml = "[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\ntoken_env = \"SRV_TOKEN\"\n";
		let mut host = load_host(&root, toml);
		let provider: Arc<dyn TokenProvider> =
			Arc::new(CallbackTokenProvider::new(|_| Ok(Some("super-secret-token-value".to_owned()))));
		host.set_token_provider(Some(provider));
		host.persist_state().unwrap();
		let debug = format!("{host:?}");
		assert!(!debug.contains("super-secret-token-value"), "{debug}");
		for file in [TRUST_FILE, PINS_FILE] {
			let text = std::fs::read_to_string(root.join("state").join(file)).unwrap();
			assert!(!text.contains("super-secret-token-value"), "{file} leaked the token");
		}
		let error = host.trust("srv", "wrong-hash").await.unwrap_err();
		assert!(!error.to_string().contains("super-secret-token-value"), "{error}");

		// Secret material in config is rejected at load, value-free.
		let root = temp_root("redaction-load");
		let global_path = root.join("config.toml");
		write(
			&global_path,
			"[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\ntoken = \"leak-me-not-xyz\"\n",
		);
		let error = McpHost::load(&global_path, &root.join("state"), None).unwrap_err();
		assert!(!error.to_string().contains("leak-me-not-xyz"), "{error}");
		assert!(matches!(error, McpHostError::Config(_)));
	}

	#[test]
	fn call_view_preserves_taint_provenance() {
		let outcome = ToolCallOutcome {
			server: "srv".to_owned(),
			raw_name: "read".to_owned(),
			exposed_name: "mcp__srv__read".to_owned(),
			content: vec![
				ContentChunk::Text {
					text: TaggedText {
						text:             "hello".to_owned(),
						taint:            Taint::External { server: "srv".to_owned(), source: "tool" },
						removed_controls: 0,
					},
				},
				ContentChunk::Image {
					mime_type: "image/png".to_owned(),
					data:      "AAAA".to_owned(),
					taint:     Taint::External { server: "srv".to_owned(), source: "tool" },
				},
			],
			structured_content: Some(json!({"ok": true})),
			structured_taint: Taint::External { server: "srv".to_owned(), source: "tool" },
			structured_removed_controls: 0,
			is_error: false,
		};
		let view = call_view(outcome);
		assert_eq!(view.structured_taint, McpTaintView::External {
			server: "srv".to_owned(),
			source: "tool".to_owned(),
		});
		assert_eq!(view.content[0].taint, McpTaintView::External {
			server: "srv".to_owned(),
			source: "tool".to_owned(),
		});
		assert!(
			matches!(view.content[1].taint, McpTaintView::External { .. }),
			"binary chunks must carry provenance too"
		);
	}

	#[test]
	fn output_schema_counts_toward_budget() {
		let root = temp_root("output-budget");
		let toml =
			"[mcp]\nmax_schema_tokens = 16\n\n[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\n";
		let mut host = load_host(&root, toml);
		let mut tool = descriptor("srv", "out", "small input", json!({"type": "object"}));
		tool.output_schema = Some(json!({"properties": {"x": {"description": "y".repeat(400)}}}));
		host.ingest("srv", &[tool]);
		let view = &host.list_views()[0];
		assert!(view.tools[0].denied, "output schema must count toward the budget");
	}

	#[tokio::test]
	async fn exposed_tool_descriptors_carry_schema_for_callable_tools() {
		let root = temp_root("exposed-descriptors");
		let toml = "[mcp]\nmax_schema_tokens = 100000\n\n[mcp_servers.srv]\nurl = \
		            \"https://x.example/mcp\"\n";
		let mut host = load_host(&root, toml);
		let schema = json!({"type": "object", "properties": {"q": {"type": "string"}}});
		let current = server_snapshot_hash_with_global(&host.servers["srv"].config, &host.global);
		host.trust.record("srv", &current);
		host.ingest("srv", &[descriptor("srv", "search", "Search things", schema.clone())]);
		let tools = host.exposed_tool_descriptors().await;
		assert_eq!(tools.len(), 1);
		assert_eq!(tools[0].server, "srv");
		assert_eq!(tools[0].raw_name, "search");
		assert_eq!(tools[0].exposed_name, "mcp__srv__search");
		assert_eq!(tools[0].description, "Search things");
		assert_eq!(tools[0].input_schema, schema);
	}

	#[tokio::test]
	async fn global_budget_change_invalidates_server_trust() {
		let root = temp_root("global-budget-trust");
		let toml_a = "[mcp]\nallow_tools = [\"search\"]\n\n[mcp_servers.srv]\nurl = \
		             \"https://x.example/mcp\"\n";
		let mut host = load_host(&root, toml_a);
		let view = host.list_views().remove(0);
		let hash = view.trust_hash.expect("hash");
		host.trust.record("srv", &hash);
		// Same server block, only the global allow-list changed: the
		// approval must flip to changed instead of silently widening
		// exposure.
		let toml_b = "[mcp]\nallow_tools = [\"search\", \"write\"]\n\n[mcp_servers.srv]\nurl = \
		             \"https://x.example/mcp\"\n";
		write(&root.join("config.toml"), toml_b);
		let views = host.refresh(None).await.expect("refresh");
		let view = &views[0];
		assert_eq!(view.status, "changed");
		let warning = &view.warnings[0];
		assert_eq!(warning.code, "mcp_untrusted");
		assert_eq!(warning.expected_hash.as_deref(), Some(hash.as_str()));
		assert_ne!(warning.hash.as_deref(), Some(hash.as_str()));
	}

	#[tokio::test]
	async fn refresh_rereads_config_files_without_restart() {
		let root = temp_root("refresh-reload");
		let toml_a = "[mcp_servers.a]\nurl = \"https://a.example/mcp\"\n";
		let mut host = load_host(&root, toml_a);
		assert_eq!(host.list_views().len(), 1);

		let toml_ab = "[mcp_servers.a]\nurl = \"https://a2.example/mcp\"\n\
		               \n[mcp_servers.b]\nurl = \"https://b.example/mcp\"\n";
		write(&root.join("config.toml"), toml_ab);
		let views = host.refresh(None).await.unwrap();
		assert_eq!(views.len(), 2, "new server visible after refresh");
		let a = views.iter().find(|v| v.id == "a").unwrap();
		assert_eq!(a.url.as_deref(), Some("https://a2.example/mcp"));
		assert_eq!(a.status, "untrusted");
		assert!(views.iter().any(|v| v.id == "b" && v.status == "untrusted"));

		write(&root.join("config.toml"), toml_a);
		let views = host.refresh(None).await.unwrap();
		assert_eq!(views.len(), 1, "removed server dropped after refresh");
		assert_eq!(views[0].id, "a");

		// A broken config fails the refresh and leaves the host intact.
		write(&root.join("config.toml"), "[mcp_servers.a\nurl = \"x\"\n");
		assert!(matches!(host.refresh(None).await, Err(McpHostError::Config(_))));
		assert_eq!(host.list_views().len(), 1);
	}

	#[test]
	fn full_app_config_token_counters_do_not_block_mcp_load() {
		let root = temp_root("token-counters");
		let toml = "[compaction]\nkeep_recent_tokens = 2048\nmax_output_tokens = 1024\n\
		            [permissions]\nreserve_tokens = 128\n\n[mcp]\nallow_local = false\n\n\
		            [mcp_servers.srv]\nurl = \"https://x.example/mcp\"\n";
		let host = load_host(&root, toml);
		let views = host.list_views();
		assert_eq!(views.len(), 1);
		assert_eq!(views[0].id, "srv");
		assert_eq!(views[0].url.as_deref(), Some("https://x.example/mcp"));
	}

	#[test]
	fn begin_call_rechecks_denied_tools_before_connect() {
		let root = temp_root("begin-call-denied");
		let toml =
			"[mcp]\ndeny_tools = [\"read\"]\n\n[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\n";
		let mut host = load_host(&root, toml);
		let hash = host.list_views()[0].trust_hash.clone().unwrap();
		host.trust.record("srv", &hash);
		host.ingest("srv", &[descriptor("srv", "read", "reads", json!({"type": "object"}))]);
		assert!(host.list_views()[0].tools[0].denied);
		let cancelled = AtomicBool::new(false);
		assert!(matches!(
			host.begin_call("srv", "read", &cancelled),
			Err(McpHostError::ToolDenied(_))
		));
		assert!(host.servers["srv"].client.is_none(), "denied tool must not connect");
	}

	#[test]
	fn blocked_router_port_rejected_even_with_allow_local() {
		let root = temp_root("blocked-router");
		let mut host = load_host(
			&root,
			"[mcp]\nallow_local = true\n\n[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\n",
		);
		host.block_port(8299);
		let options = host.build_connect_options();
		assert!(options.url_policy.allow_loopback);
		assert!(options.url_policy.blocked_ports.contains(&8299));
		assert!(matches!(
			aragent_mcp::validate_server_url("http://127.0.0.1:8299/mcp", &options.url_policy),
			Err(aragent_mcp::UrlValidationError::BlockedPort(8299))
		));
		assert!(
			aragent_mcp::validate_server_url("http://127.0.0.1:8301/mcp", &options.url_policy).is_ok()
		);
	}
}
