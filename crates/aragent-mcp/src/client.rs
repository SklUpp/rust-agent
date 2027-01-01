//! MCP client facade over rmcp 3.17.1.
//!
//! One connected server per [`McpClient`]. The rmcp handler declares
//! no sampling, elicitation, or roots capability and explicitly
//! refuses those server-initiated requests, so a server can never
//! make the client spend model tokens or prompt the user through
//! the protocol. Tool/resource payloads are cleaned (unicode
//! controls) and taint-tagged before they reach the caller.
//!
//! Protocol negotiation: `ClientLifecycleMode::Auto` probes
//! `server/discover` preferring `2026-07-28`, then `2025-11-25`,
//! falling back to the legacy `initialize` handshake at
//! `2025-11-25` for older servers.

use std::{
	collections::BTreeMap,
	sync::{Arc, Mutex, MutexGuard},
};

use rmcp::{
	ClientHandler, ClientLifecycleMode,
	model::{
		CallToolRequestParams, ClientCapabilities, ClientConfig, ContentBlock,
		CreateMessageRequestMethod, CreateMessageRequestParams, CreateMessageResult,
		ElicitRequestParams, ElicitationCreateRequestMethod, ErrorData, Implementation,
		ListRootsRequestMethod, ListRootsResult, ProtocolVersion, ReadResourceRequestParams,
		ResourceContents,
	},
	serve_client_with_lifecycle,
	service::{RequestContext, RoleClient, RunningService},
	transport::IntoTransport,
};
use serde_json::{Map, Value};

use crate::{
	budget::{BudgetRejection, BudgetReport, ToolBudget, estimate_value_tokens},
	config::{ConfigError, ConfigTrust, McpServerConfig, TrustVerdict, server_snapshot_hash},
	content::{
		DefaultTaintTagger, TaggedText, Taint, TaintTagger, clean_external_text, clean_json_strings,
		tag_external_text,
	},
	error::{McpError, bounded},
	naming::{exposed_tool_name, parse_exposed_tool_name, validate_tool_name},
	pinning::{PinnedToolDescriptor, RugPullReport, ToolPinStore},
	token::{TokenProvider, resolve_token},
	transport::{MAX_REDIRECT_HOPS, RedirectPolicyConfig, build_http_client},
	url_validation::{UrlPolicy, validate_server_url},
};

/// Protocol versions this client offers, newest first.
pub fn preferred_protocol_versions() -> Vec<ProtocolVersion> {
	vec![ProtocolVersion::V_2026_07_28, ProtocolVersion::V_2025_11_25]
}

/// Pick the first client-preferred version the server supports.
pub fn negotiate_protocol_version(server_supported: &[ProtocolVersion]) -> Option<ProtocolVersion> {
	rmcp::select_protocol_version(&preferred_protocol_versions(), server_supported)
}

fn service_err(error: rmcp::ServiceError) -> McpError {
	McpError::Service(bounded(error.to_string()))
}

fn lifecycle() -> ClientLifecycleMode {
	ClientLifecycleMode::Auto {
		preferred_versions: preferred_protocol_versions(),
		legacy_version:     Some(ProtocolVersion::V_2025_11_25),
	}
}

async fn serve_with_auto<T, E, A>(
	transport: T,
) -> Result<RunningService<RoleClient, McpClientHandler>, McpError>
where
	T: IntoTransport<RoleClient, E, A>,
	E: std::error::Error + Send + Sync + 'static,
{
	serve_client_with_lifecycle(McpClientHandler, transport, lifecycle())
		.await
		.map_err(|e| McpError::Connect(bounded(e.to_string())))
}

/// rmcp handler that declares no server-initiated capabilities and
/// refuses them explicitly: no sampling (`createMessage`), no
/// elicitation, no roots listing.
#[derive(Debug, Default, Clone, Copy)]
pub struct McpClientHandler;

impl ClientHandler for McpClientHandler {
	fn get_info(&self) -> ClientConfig {
		ClientConfig::new(
			ClientCapabilities::default(),
			Implementation::new("aragent-mcp", env!("CARGO_PKG_VERSION")),
		)
		.with_protocol_version(ProtocolVersion::V_2026_07_28)
	}

	async fn create_message(
		&self,
		_params: CreateMessageRequestParams,
		_context: RequestContext<RoleClient>,
	) -> Result<CreateMessageResult, ErrorData> {
		Err(ErrorData::method_not_found::<CreateMessageRequestMethod>())
	}

	async fn list_roots(
		&self,
		_context: RequestContext<RoleClient>,
	) -> Result<ListRootsResult, ErrorData> {
		Err(ErrorData::method_not_found::<ListRootsRequestMethod>())
	}

	async fn create_elicitation(
		&self,
		_request: ElicitRequestParams,
		_context: RequestContext<RoleClient>,
	) -> Result<rmcp::model::ElicitResult, ErrorData> {
		Err(ErrorData::method_not_found::<ElicitationCreateRequestMethod>())
	}
}

/// Options for connecting (tokens come separately via a
/// [`TokenProvider`], never through here).
#[derive(Clone)]
pub struct ConnectOptions {
	/// SSRF policy for the server URL and redirect hops.
	pub url_policy:        UrlPolicy,
	/// Maximum HTTP redirects a request may follow.
	pub max_redirect_hops: usize,
	/// Tool allow/deny + schema-token budget.
	pub budget:            ToolBudget,
	/// Tagger applied to all external content.
	pub taint_tagger:      Arc<dyn TaintTagger>,
	/// Config-trust registry. **Required** on every connect unless
	/// `skip_config_trust` is set: the live config snapshot must
	/// verdict [`TrustVerdict::Trusted`] (unknown/changed configs
	/// are refused). Hosts pass their persisted registry here.
	pub config_trust:      Option<ConfigTrust>,
	/// Explicit opt-out: the *only* bypass of config trust.
	/// Default false. Set only for ephemeral/dev configs with no
	/// registry (e.g. tests, local dev servers).
	pub skip_config_trust: bool,
	/// Optional host-computed snapshot hash (for example a server
	/// plus its global budget/policy). When `None` the preflight
	/// hashes the server config alone.
	pub trust_snapshot:    Option<String>,
}

impl Default for ConnectOptions {
	fn default() -> Self {
		Self {
			url_policy:        UrlPolicy::default(),
			max_redirect_hops: 5,
			budget:            ToolBudget::default(),
			taint_tagger:      Arc::new(DefaultTaintTagger),
			config_trust:      None,
			skip_config_trust: false,
			trust_snapshot:    None,
		}
	}
}

impl std::fmt::Debug for ConnectOptions {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("ConnectOptions")
			.field("url_policy", &self.url_policy)
			.field("max_redirect_hops", &self.max_redirect_hops)
			.field("budget", &self.budget)
			.field("taint_tagger", &"<tagger>")
			.field("config_trust", &self.config_trust.as_ref().map(|_| "<registry>"))
			.field("skip_config_trust", &self.skip_config_trust)
			.field("trust_snapshot", &self.trust_snapshot.as_ref().map(|_| "<hash>"))
			.finish()
	}
}

/// Cleaned tool descriptor with its exposed `mcp__<server>__<tool>`
/// name. Description/title have invisible/bidi controls removed.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDescriptor {
	/// Owning server name.
	pub server:        String,
	/// Raw server-local tool name.
	pub raw_name:      String,
	/// Exposed name (`mcp__<server>__<tool>`).
	pub exposed_name:  String,
	/// Cleaned title, if any.
	pub title:         Option<String>,
	/// Cleaned description, if any.
	pub description:   Option<String>,
	/// Input JSON Schema.
	pub input_schema:  Value,
	/// Output JSON Schema, if any.
	pub output_schema: Option<Value>,
	/// Provenance: descriptor metadata is server-supplied external
	/// content (`may_enter_memory()` is false).
	pub taint:         Taint,
}

impl ToolDescriptor {
	fn pinned(&self) -> PinnedToolDescriptor {
		PinnedToolDescriptor {
			name:          self.raw_name.clone(),
			title:         self.title.clone(),
			description:   self.description.clone(),
			input_schema:  self.input_schema.clone(),
			output_schema: self.output_schema.clone(),
		}
	}
}

/// Cleaned resource descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceDescriptor {
	/// Owning server name.
	pub server:      String,
	/// Resource URI.
	pub uri:         String,
	/// Cleaned name.
	pub name:        String,
	/// Cleaned title, if any.
	pub title:       Option<String>,
	/// Cleaned description, if any.
	pub description: Option<String>,
	/// MIME type, if known.
	pub mime_type:   Option<String>,
	/// Size in bytes, if known.
	pub size:        Option<u64>,
	/// Provenance (server-supplied external metadata).
	pub taint:       Taint,
}

/// One content chunk of a tool result, cleaned and taint-tagged.
#[derive(Debug, Clone, PartialEq)]
pub enum ContentChunk {
	/// Plain text (cleaned).
	Text {
		/// Cleaned, tagged text.
		text: TaggedText,
	},
	/// Image with base64 data.
	Image {
		/// MIME type.
		mime_type: String,
		/// Base64 payload.
		data:      String,
		/// Provenance.
		taint:     Taint,
	},
	/// Audio with base64 data.
	Audio {
		/// MIME type.
		mime_type: String,
		/// Base64 payload.
		data:      String,
		/// Provenance.
		taint:     Taint,
	},
	/// Embedded text resource (cleaned).
	EmbeddedText {
		/// Resource URI.
		uri:       String,
		/// MIME type, if known.
		mime_type: Option<String>,
		/// Cleaned, tagged text.
		text:      TaggedText,
	},
	/// Embedded blob resource with base64 data.
	EmbeddedBlob {
		/// Resource URI.
		uri:       String,
		/// MIME type, if known.
		mime_type: Option<String>,
		/// Base64 payload.
		data:      String,
		/// Provenance.
		taint:     Taint,
	},
	/// Link to a resource (not fetched).
	ResourceLink {
		/// Resource URI.
		uri:   String,
		/// Resource name (cleaned).
		name:  String,
		/// Provenance.
		taint: Taint,
	},
}

/// Result of one `tools/call`.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallOutcome {
	/// Owning server.
	pub server: String,
	/// Raw tool name that was called.
	pub raw_name: String,
	/// Exposed name that was called.
	pub exposed_name: String,
	/// Cleaned, tagged content chunks.
	pub content: Vec<ContentChunk>,
	/// Structured content, if the server returned any. All strings
	/// are unicode-cleaned; see `structured_taint`.
	pub structured_content: Option<Value>,
	/// Taint tag for `structured_content` (external, like `content`).
	pub structured_taint: Taint,
	/// Control characters removed from `structured_content`.
	pub structured_removed_controls: usize,
	/// Whether the tool reported an error.
	pub is_error: bool,
}

/// One resource body returned by `resources/read`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResourceView {
	/// Resource URI.
	pub uri:       String,
	/// MIME type, if known.
	pub mime_type: Option<String>,
	/// Body kind.
	pub kind:      ResourceBody,
}

/// Resource body payload.
#[derive(Debug, Clone, PartialEq)]
pub enum ResourceBody {
	/// Text (cleaned, tagged).
	Text(TaggedText),
	/// Base64 blob.
	Blob {
		/// Base64 payload.
		data:  String,
		/// Provenance.
		taint: Taint,
	},
}

/// Negotiated server identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfoView {
	/// Server implementation name, if provided.
	pub implementation_name:    Option<String>,
	/// Server implementation title, if provided.
	pub implementation_title:   Option<String>,
	/// Server implementation version, if provided.
	pub implementation_version: Option<String>,
	/// Negotiated protocol version string.
	pub protocol_version:       String,
	/// Provenance (server-supplied discovery metadata).
	pub taint:                  Taint,
}

/// Feature flags the server advertised.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServerCapabilitiesSummary {
	/// Server offers tools.
	pub tools:     bool,
	/// Server offers resources.
	pub resources: bool,
	/// Server offers prompts.
	pub prompts:   bool,
}

/// Per-tool cache entry from the most recent listing.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedDescriptor {
	/// Pinned-descriptor hash of the listed descriptor.
	hash:          String,
	/// Estimated input+output schema tokens (budget gate at call).
	schema_tokens: usize,
}

/// Pinning/caching state guarded by one mutex so a listing update,
/// pin restore, and call-gate snapshot are mutually atomic (no torn
/// view where pins changed but the cache/latch did not).
struct PinState {
	pins:           ToolPinStore,
	/// Raw name -> cache entry from the most recent listing.
	last_tools:     BTreeMap<String, CachedDescriptor>,
	/// Latched rug-pull report: set when a listing diverges from
	/// the pins; blocks every call until `reset_pins` succeeds
	/// with a fresh listing.
	rug_pull_latch: Option<RugPullReport>,
}

/// A connected MCP server session.
pub struct McpClient {
	server_name:  String,
	service:      Option<RunningService<RoleClient, McpClientHandler>>,
	budget:       ToolBudget,
	taint_tagger: Arc<dyn TaintTagger>,
	pin_state:    Arc<Mutex<PinState>>,
}

/// Connect preflight shared by both transports: config validity,
/// `enabled`, optional trust-registry verdict, redirect bound.
fn preflight(config: &McpServerConfig, options: &ConnectOptions) -> Result<(), McpError> {
	config.validate()?;
	if !config.enabled {
		return Err(ConfigError::ServerDisabled.into());
	}
	if options.max_redirect_hops > MAX_REDIRECT_HOPS {
		return Err(McpError::Connect(format!(
			"max_redirect_hops {} exceeds maximum {MAX_REDIRECT_HOPS}",
			options.max_redirect_hops
		)));
	}
	// Config trust is fail-closed by default: a registry is
	// required and the live snapshot must verdict Trusted.
	// `skip_config_trust` is the only bypass (dev/ephemeral).
	if !options.skip_config_trust {
		let Some(trust) = &options.config_trust else {
			return Err(ConfigError::TrustRequired.into());
		};
		{
			let current = options
				.trust_snapshot
				.clone()
				.unwrap_or_else(|| server_snapshot_hash(config));
			match trust.verdict(&config.name, &current) {
				TrustVerdict::Trusted => {},
				TrustVerdict::Unknown => {
					return Err(McpError::Connect(format!(
						"server '{}' config is not trusted",
						config.name
					)));
				},
				TrustVerdict::Changed { .. } => {
					return Err(McpError::Connect(format!(
						"server '{}' config changed since approval",
						config.name
					)));
				},
			}
		}
	}
	Ok(())
}

/// Build the exact environment passed to a stdio child: the
/// config-named inherit list (values resolved from the host env
/// via `lookup`) plus literal values — nothing else. The spawn
/// path applies this after `env_clear()`, so parent secrets never
/// leak. Pure (lookup injected) for testing.
#[cfg(feature = "stdio")]
fn build_stdio_command_env<F>(
	env_spec: &crate::config::StdioEnv,
	mut lookup: F,
) -> Result<BTreeMap<String, String>, McpError>
where
	F: FnMut(&str) -> Option<String>,
{
	let mut out = BTreeMap::new();
	for name in &env_spec.inherit {
		let value = lookup(name).ok_or_else(|| {
			McpError::Connect(format!(
				"stdio env var '{}' is not set in the host environment",
				short_name(name)
			))
		})?;
		out.insert(name.clone(), value);
	}
	for (name, value) in &env_spec.values {
		out.insert(name.clone(), value.clone());
	}
	Ok(out)
}

fn short_name(name: &str) -> String {
	clean_external_text(name).text.chars().take(64).collect()
}

/// Fail-closed call gate (pure; unit-tested without a connection).
/// A call is allowed only when no rug pull is latched, the tool
/// was in the latest listing, it is pinned with a matching
/// descriptor hash, and it passes the allow/deny + schema budgets.
fn check_call_gate(
	raw_name: &str,
	budget: &ToolBudget,
	latch: Option<&RugPullReport>,
	cached: Option<&CachedDescriptor>,
	pins: &ToolPinStore,
) -> Result<(), McpError> {
	if let Some(report) = latch {
		return Err(McpError::RugPull(report.clone()));
	}
	let Some(cached) = cached else {
		// Never listed this session, or removed since pinning.
		let report = if pins.get(raw_name).is_some() {
			RugPullReport {
				added:   Vec::new(),
				removed: vec![raw_name.to_owned()],
				changed: Vec::new(),
			}
		} else {
			RugPullReport {
				added:   vec![raw_name.to_owned()],
				removed: Vec::new(),
				changed: Vec::new(),
			}
		};
		return Err(McpError::RugPull(report));
	};
	budget
		.check_callable(raw_name)
		.map_err(|reason| McpError::BudgetRejected { tool: raw_name.to_owned(), reason })?;
	if budget.max_schema_tokens > 0 && cached.schema_tokens > budget.max_schema_tokens {
		return Err(McpError::BudgetRejected {
			tool:   raw_name.to_owned(),
			reason: BudgetRejection::SchemaTooLarge {
				estimated: cached.schema_tokens,
				max:       budget.max_schema_tokens,
			},
		});
	}
	match pins.get(raw_name) {
		Some(pinned) if pinned == cached.hash => Ok(()),
		Some(_) => Err(McpError::RugPull(RugPullReport {
			added:   Vec::new(),
			removed: Vec::new(),
			changed: vec![raw_name.to_owned()],
		})),
		None => Err(McpError::RugPull(RugPullReport {
			added:   vec![raw_name.to_owned()],
			removed: Vec::new(),
			changed: Vec::new(),
		})),
	}
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
	mutex
		.lock()
		.unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl McpClient {
	/// Connect over Streamable HTTP. `token_provider` may be `None`
	/// for unauthenticated servers; when the config names a
	/// `token_env`, a provider must supply the value.
	pub async fn connect_http(
		config: &McpServerConfig,
		options: &ConnectOptions,
		token_provider: Option<&dyn TokenProvider>,
	) -> Result<Self, McpError> {
		preflight(config, options)?;
		let Some(raw_url) = &config.url else {
			#[cfg(feature = "stdio")]
			return Err(McpError::Connect(
				"config uses stdio transport; use connect_stdio".to_owned(),
			));
			#[cfg(not(feature = "stdio"))]
			return Err(McpError::StdioFeatureDisabled);
		};
		let url = validate_server_url(raw_url, &options.url_policy)?;
		let token = resolve_token(&config.name, config.token_env.as_deref(), token_provider)?;

		let redirect = RedirectPolicyConfig {
			max_hops:   options.max_redirect_hops,
			url_policy: options.url_policy.clone(),
		};
		let http_client =
			build_http_client(&redirect).map_err(|e| McpError::HttpClient(bounded(e.to_string())))?;

		let mut transport_config =
			rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig::with_uri(
				url.to_string(),
			);
		if let Some(token) = token {
			transport_config = transport_config.auth_header(token.into_string());
		}
		if !config.headers.is_empty() {
			let mut headers = std::collections::HashMap::new();
			for (name, value) in &config.headers {
				let header_name: reqwest::header::HeaderName = name
					.parse()
					.map_err(|_| McpError::Connect("invalid custom header name in config".to_owned()))?;
				let header_value = reqwest::header::HeaderValue::from_str(value).map_err(|_| {
					McpError::Connect("invalid custom header value in config".to_owned())
				})?;
				headers.insert(header_name, header_value);
			}
			transport_config = transport_config.custom_headers(headers);
		}

		let transport =
			rmcp::transport::streamable_http_client::StreamableHttpClientTransport::with_client(
				http_client,
				transport_config,
			);
		let service = serve_with_auto(transport).await?;
		Ok(Self::from_service(config, options, service))
	}

	/// Connect over stdio by spawning the server executable.
	/// Only available with the `stdio` feature; the engine/Android
	/// library build never enables it.
	#[cfg(feature = "stdio")]
	pub async fn connect_stdio(
		config: &McpServerConfig,
		options: &ConnectOptions,
	) -> Result<Self, McpError> {
		use rmcp::transport::ConfigureCommandExt;
		preflight(config, options)?;
		let Some(command) = &config.command else {
			return Err(McpError::Connect("config has no 'command' for stdio transport".to_owned()));
		};
		let args = config.args.clone();
		let env_values = build_stdio_command_env(&config.env, |name| std::env::var(name).ok())?;
		let mut tokio_command = tokio::process::Command::new(command);
		// Start from an empty environment: only the config-named
		// inherit list and literal values reach the child.
		// Without this the spawned server would inherit every host
		// secret (API keys, tokens, SSH_AUTH_SOCK, ...).
		tokio_command.env_clear();
		for (name, value) in &env_values {
			tokio_command.env(name, value);
		}
		tokio_command.args(&args);
		let transport = rmcp::transport::TokioChildProcess::new(tokio_command.configure(|_| {}))?;
		let service = serve_with_auto(transport).await?;
		Ok(Self::from_service(config, options, service))
	}

	/// Connect using whichever transport the config selects.
	pub async fn connect(
		config: &McpServerConfig,
		options: &ConnectOptions,
		token_provider: Option<&dyn TokenProvider>,
	) -> Result<Self, McpError> {
		if config.is_stdio() {
			#[cfg(feature = "stdio")]
			{
				return Self::connect_stdio(config, options).await;
			}
			#[cfg(not(feature = "stdio"))]
			{
				return Err(McpError::StdioFeatureDisabled);
			}
		}
		Self::connect_http(config, options, token_provider).await
	}

	fn from_service(
		config: &McpServerConfig,
		options: &ConnectOptions,
		service: RunningService<RoleClient, McpClientHandler>,
	) -> Self {
		Self {
			server_name:  config.name.clone(),
			service:      Some(service),
			budget:       options.budget.clone(),
			taint_tagger: Arc::clone(&options.taint_tagger),
			pin_state:    Arc::new(Mutex::new(PinState {
				pins:           ToolPinStore::new(),
				last_tools:     BTreeMap::new(),
				rug_pull_latch: None,
			})),
		}
	}

	fn service(&self) -> Result<&RunningService<RoleClient, McpClientHandler>, McpError> {
		self.service.as_ref().ok_or(McpError::NotConnected)
	}

	/// Configured server name.
	pub fn server_name(&self) -> &str {
		&self.server_name
	}

	/// Negotiated protocol version, if the peer reported one.
	pub fn protocol_version(&self) -> Option<String> {
		self
			.service()
			.ok()?
			.peer()
			.peer_info()
			.map(|info| info.protocol_version.to_string())
	}

	/// Server implementation identity + negotiated version.
	pub fn server_info(&self) -> Option<ServerInfoView> {
		let info = self.service().ok()?.peer().peer_info()?;
		let implementation = info.server_info.as_ref();
		let clean = |s: &String| clean_external_text(s).text;
		Some(ServerInfoView {
			implementation_name:    implementation.map(|i| clean(&i.name)),
			implementation_title:   implementation.and_then(|i| i.title.as_ref().map(clean)),
			implementation_version: implementation.map(|i| clean(&i.version)),
			protocol_version:       clean_external_text(info.protocol_version.as_str()).text,
			taint:                  self
				.taint_tagger
				.tag_external(&self.server_name, "discovery"),
		})
	}

	/// Advertised server capabilities (tools/resources/prompts).
	pub fn capabilities(&self) -> Option<ServerCapabilitiesSummary> {
		let info = self.service().ok()?.peer().peer_info()?;
		Some(ServerCapabilitiesSummary {
			tools:     info.capabilities.tools.is_some(),
			resources: info.capabilities.resources.is_some(),
			prompts:   info.capabilities.prompts.is_some(),
		})
	}

	/// Fetch, clean, cache, and latch-check a full tool listing.
	/// Every string inside both schemas is unicode-cleaned. When a
	/// pin baseline exists and the listing diverges (added /
	/// removed / changed), the rug-pull latch is set, blocking all
	/// calls until [`Self::reset_pins`] succeeds. On a transport
	/// error nothing is mutated.
	async fn fetch_tools(&self) -> Result<Vec<ToolDescriptor>, McpError> {
		let tools = self
			.service()?
			.peer()
			.list_all_tools()
			.await
			.map_err(service_err)?;
		let mut descriptors = Vec::with_capacity(tools.len());
		let mut cache = BTreeMap::new();
		for tool in &tools {
			let raw_name = tool.name.clone().into_owned();
			let Ok(exposed_name) = exposed_tool_name(&self.server_name, &raw_name) else {
				tracing::warn!(server = %self.server_name, tool = %short_name(&raw_name), "skipping MCP tool with invalid name");
				continue;
			};
			let input_schema = clean_json_strings(&Value::Object((*tool.input_schema).clone())).0;
			let output_schema = tool
				.output_schema
				.as_ref()
				.map(|schema| clean_json_strings(&Value::Object((**schema).clone())).0);
			let descriptor = ToolDescriptor {
				server: self.server_name.clone(),
				raw_name: raw_name.clone(),
				exposed_name,
				title: tool.title.as_ref().map(|t| clean_external_text(t).text),
				description: tool
					.description
					.as_ref()
					.map(|d| clean_external_text(d).text),
				input_schema,
				output_schema,
				taint: self.taint_tagger.tag_external(&self.server_name, "tool"),
			};
			let schema_tokens = estimate_value_tokens(&descriptor.input_schema)
				+ descriptor
					.output_schema
					.as_ref()
					.map(estimate_value_tokens)
					.unwrap_or(0);
			cache
				.insert(raw_name, CachedDescriptor { hash: descriptor.pinned().hash(), schema_tokens });
			descriptors.push(descriptor);
		}
		// Latch and cache update happen atomically under one lock.
		{
			let pinned: Vec<PinnedToolDescriptor> =
				descriptors.iter().map(ToolDescriptor::pinned).collect();
			let mut state = lock(&self.pin_state);
			let report = state.pins.verify(&pinned);
			// Latch any divergence vs the pin baseline — including
			// "everything is added" when no baseline exists yet — so
			// calls stay blocked until `pin_current_tools` or
			// `reset_pins` establishes one. (On a fresh client the
			// latch is informational; the call gate rejects unpinned
			// tools regardless.)
			if !report.is_clean() {
				state.rug_pull_latch = Some(report);
			}
			state.last_tools = cache;
		}
		Ok(descriptors)
	}

	/// List every tool the server offers (cleaned), regardless of
	/// budget. Hosts that classify tools themselves (e.g. to show
	/// denied states) use this; note that budget/pin gates still
	/// apply at [`Self::call_tool`].
	pub async fn list_tools_all(&self) -> Result<Vec<ToolDescriptor>, McpError> {
		self.fetch_tools().await
	}

	/// List tools within the configured budget: allow/deny lists and
	/// the input+output schema-token budget are enforced here (and
	/// again at [`Self::call_tool`]). Tools whose raw names violate
	/// the exposed-name charset are skipped (with a warning).
	pub async fn list_tools(&self) -> Result<Vec<ToolDescriptor>, McpError> {
		let all = self.fetch_tools().await?;
		Ok(all
			.into_iter()
			.filter(|tool| {
				self
					.budget
					.check_descriptor(&tool.raw_name, &tool.input_schema, tool.output_schema.as_ref())
					.is_ok()
			})
			.collect())
	}

	/// Classify tools against the configured budget (advisory
	/// report over an already-fetched listing).
	pub fn apply_budget(&self, tools: &[ToolDescriptor]) -> BudgetReport {
		let mut report = BudgetReport { kept: Vec::new(), rejected: Vec::new() };
		for tool in tools {
			match self.budget.check_descriptor(
				&tool.raw_name,
				&tool.input_schema,
				tool.output_schema.as_ref(),
			) {
				Ok(()) => report.kept.push(tool.raw_name.clone()),
				Err(reason) => report.rejected.push((tool.raw_name.clone(), reason)),
			}
		}
		report
	}

	/// Current pin store snapshot for persistence by the host.
	pub fn pin_store(&self) -> ToolPinStore {
		lock(&self.pin_state).pins.clone()
	}

	/// Replace the pin store (e.g. restored from persistence) and
	/// clear any latched rug pull. The next listing re-latches if
	/// it diverges from these pins.
	pub fn restore_pins(&self, store: ToolPinStore) {
		let mut state = lock(&self.pin_state);
		state.pins = store;
		state.rug_pull_latch = None;
	}

	/// Whether a rug pull is currently latched (see
	/// [`Self::rug_pull_report`]).
	pub fn rug_pull_latched(&self) -> bool {
		lock(&self.pin_state).rug_pull_latch.is_some()
	}

	/// List first, then atomically swap in a fresh pin baseline
	/// built from that listing and clear the latch. On a listing
	/// failure the previous pins and latch are preserved.
	async fn repin_current(&self) -> Result<usize, McpError> {
		let tools = self.fetch_tools().await?;
		let pinned: Vec<PinnedToolDescriptor> = tools.iter().map(ToolDescriptor::pinned).collect();
		let count = pinned.len();
		let mut fresh = ToolPinStore::new();
		fresh.pin_all(&pinned);
		{
			let mut state = lock(&self.pin_state);
			state.pins = fresh;
			state.rug_pull_latch = None;
		}
		Ok(count)
	}

	/// Pin the currently listed tool descriptors as the trusted
	/// baseline (the explicit initial-trust step; calls are
	/// rejected until this or [`Self::restore_pins`] establishes
	/// pins). Returns how many tools were pinned.
	pub async fn pin_current_tools(&self) -> Result<usize, McpError> {
		self.repin_current().await
	}

	/// Compare a fresh listing against the pins (rug-pull report).
	/// A divergent listing also latches (see `fetch_tools`).
	pub async fn rug_pull_report(&self) -> Result<RugPullReport, McpError> {
		let tools = self.fetch_tools().await?;
		let pinned: Vec<PinnedToolDescriptor> = tools.iter().map(ToolDescriptor::pinned).collect();
		let state = lock(&self.pin_state);
		if let Some(latched) = &state.rug_pull_latch {
			return Ok(latched.clone());
		}
		Ok(state.pins.verify(&pinned))
	}

	/// Re-pin from a fresh listing, clearing the latch. Lists
	/// *first* and swaps atomically: a listing failure preserves
	/// the old pins and latch. Hosts must gate this behind
	/// explicit user consent (the tools changed).
	pub async fn reset_pins(&self) -> Result<usize, McpError> {
		self.repin_current().await
	}

	/// Call a tool by raw name or exposed `mcp__<server>__<tool>`
	/// name. Fail-closed gates, in order: latched rug pull, tool
	/// present in the latest listing, tool pinned with a matching
	/// descriptor hash, allow/deny budget, schema-token budget.
	/// Establish pins first via [`Self::pin_current_tools`] (after
	/// user trust) or [`Self::restore_pins`]; unpinned, unlisted,
	/// added, removed, and changed tools are rejected with
	/// [`McpError::RugPull`].
	pub async fn call_tool(
		&self,
		name: &str,
		arguments: Map<String, Value>,
	) -> Result<ToolCallOutcome, McpError> {
		let raw_name = if let Ok((server, tool)) = parse_exposed_tool_name(name) {
			if server != self.server_name {
				return Err(McpError::ToolDenied(short_name(name)));
			}
			tool
		} else {
			validate_tool_name(name)?;
			name.to_owned()
		};
		let (cached, pins_snapshot, latch) = {
			let state = lock(&self.pin_state);
			(
				state.last_tools.get(&raw_name).cloned(),
				state.pins.clone(),
				state.rug_pull_latch.clone(),
			)
		};
		check_call_gate(&raw_name, &self.budget, latch.as_ref(), cached.as_ref(), &pins_snapshot)?;

		let exposed_name = exposed_tool_name(&self.server_name, &raw_name)?;
		let params = CallToolRequestParams::new(raw_name.clone()).with_arguments(arguments);
		let response = self
			.service()?
			.call_tool_once(params)
			.await
			.map_err(service_err)?;
		match response {
			rmcp::model::CallToolResponse::Complete(result) => {
				let (structured_content, structured_removed_controls) = match &result.structured_content
				{
					Some(value) => {
						let (cleaned, removed) = clean_json_strings(value);
						(Some(cleaned), removed)
					},
					None => (None, 0),
				};
				Ok(ToolCallOutcome {
					server: self.server_name.clone(),
					raw_name: raw_name.clone(),
					exposed_name,
					content: result
						.content
						.iter()
						.map(|block| self.map_content(block))
						.collect(),
					structured_content,
					structured_taint: self.taint_tagger.tag_external(&self.server_name, "tool"),
					structured_removed_controls,
					is_error: result.is_error.unwrap_or(false),
				})
			},
			rmcp::model::CallToolResponse::InputRequired(_) => {
				Err(McpError::UnsupportedServerInput("input-required rounds"))
			},
			rmcp::model::CallToolResponse::Task(_) => {
				Err(McpError::UnsupportedServerInput("task results"))
			},
			_ => Err(McpError::UnsupportedServerInput("unknown tool response")),
		}
	}

	fn map_content(&self, block: &ContentBlock) -> ContentChunk {
		match block {
			ContentBlock::Text(text) => ContentChunk::Text {
				text: tag_external_text(
					&self.server_name,
					"tool",
					&text.text,
					self.taint_tagger.as_ref(),
				),
			},
			ContentBlock::Image(image) => ContentChunk::Image {
				mime_type: clean_external_text(&image.mime_type).text,
				data:      image.data.clone(),
				taint:     self.taint_tagger.tag_external(&self.server_name, "tool"),
			},
			ContentBlock::Audio(audio) => ContentChunk::Audio {
				mime_type: clean_external_text(&audio.mime_type).text,
				data:      audio.data.clone(),
				taint:     self.taint_tagger.tag_external(&self.server_name, "tool"),
			},
			ContentBlock::Resource(embedded) => match &embedded.resource {
				ResourceContents::TextResourceContents { uri, mime_type, text, .. } => {
					ContentChunk::EmbeddedText {
						uri:       clean_external_text(uri).text,
						mime_type: mime_type.as_ref().map(|m| clean_external_text(m).text),
						text:      tag_external_text(
							&self.server_name,
							"resource",
							text,
							self.taint_tagger.as_ref(),
						),
					}
				},
				ResourceContents::BlobResourceContents { uri, mime_type, blob, .. } => {
					ContentChunk::EmbeddedBlob {
						uri:       clean_external_text(uri).text,
						mime_type: mime_type.as_ref().map(|m| clean_external_text(m).text),
						data:      blob.clone(),
						taint:     self
							.taint_tagger
							.tag_external(&self.server_name, "resource"),
					}
				},
				_ => ContentChunk::EmbeddedText {
					uri:       String::new(),
					mime_type: None,
					text:      tag_external_text(
						&self.server_name,
						"resource",
						"",
						self.taint_tagger.as_ref(),
					),
				},
			},
			ContentBlock::ResourceLink(link) => ContentChunk::ResourceLink {
				uri:   clean_external_text(&link.uri).text,
				name:  clean_external_text(&link.name).text,
				taint: self
					.taint_tagger
					.tag_external(&self.server_name, "resource-link"),
			},
			_ => ContentChunk::Text {
				text: tag_external_text(&self.server_name, "tool", "", self.taint_tagger.as_ref()),
			},
		}
	}

	/// List resources offered by the server.
	pub async fn list_resources(&self) -> Result<Vec<ResourceDescriptor>, McpError> {
		let resources = self
			.service()?
			.peer()
			.list_all_resources()
			.await
			.map_err(service_err)?;
		Ok(resources
			.iter()
			.map(|resource| ResourceDescriptor {
				server:      self.server_name.clone(),
				uri:         clean_external_text(&resource.uri).text,
				name:        clean_external_text(&resource.name).text,
				title:       resource.title.as_ref().map(|t| clean_external_text(t).text),
				description: resource
					.description
					.as_ref()
					.map(|d| clean_external_text(d).text),
				mime_type:   resource
					.mime_type
					.as_ref()
					.map(|m| clean_external_text(m).text),
				size:        resource.size,
				taint:       self
					.taint_tagger
					.tag_external(&self.server_name, "resource"),
			})
			.collect())
	}

	/// Read one resource by URI. Text bodies are cleaned and tagged.
	pub async fn read_resource(&self, uri: &str) -> Result<Vec<ResourceView>, McpError> {
		let params = ReadResourceRequestParams::new(uri.to_owned());
		let response = self
			.service()?
			.read_resource_once(params)
			.await
			.map_err(service_err)?;
		match response {
			rmcp::model::ReadResourceResponse::Complete(result) => Ok(result
				.contents
				.iter()
				.map(|contents| match contents {
					ResourceContents::TextResourceContents { uri, mime_type, text, .. } => {
						ResourceView {
							uri:       clean_external_text(uri).text,
							mime_type: mime_type.as_ref().map(|m| clean_external_text(m).text),
							kind:      ResourceBody::Text(tag_external_text(
								&self.server_name,
								"resource",
								text,
								self.taint_tagger.as_ref(),
							)),
						}
					},
					ResourceContents::BlobResourceContents { uri, mime_type, blob, .. } => {
						ResourceView {
							uri:       clean_external_text(uri).text,
							mime_type: mime_type.as_ref().map(|m| clean_external_text(m).text),
							kind:      ResourceBody::Blob {
								data:  blob.clone(),
								taint: self
									.taint_tagger
									.tag_external(&self.server_name, "resource"),
							},
						}
					},
					_ => ResourceView {
						uri:       String::new(),
						mime_type: None,
						kind:      ResourceBody::Text(tag_external_text(
							&self.server_name,
							"resource",
							"",
							self.taint_tagger.as_ref(),
						)),
					},
				})
				.collect()),
			rmcp::model::ReadResourceResponse::InputRequired(_) => {
				Err(McpError::UnsupportedServerInput("input-required rounds"))
			},
			_ => Err(McpError::UnsupportedServerInput("unknown resource response")),
		}
	}

	/// Gracefully close the session. Idempotent.
	pub async fn close(&mut self) -> Result<(), McpError> {
		if let Some(mut service) = self.service.take() {
			service
				.close()
				.await
				.map_err(|e| McpError::Service(bounded(e.to_string())))?;
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn handler_declares_no_server_initiated_capabilities() {
		let info = McpClientHandler.get_info();
		assert_eq!(info.protocol_version, ProtocolVersion::V_2026_07_28);
		assert!(info.capabilities.sampling.is_none());
		assert!(info.capabilities.elicitation.is_none());
		assert!(info.capabilities.roots.is_none());
		assert_eq!(info.client_info.name, "aragent-mcp");
	}

	#[test]
	fn negotiation_prefers_2026_then_falls_back_to_2025() {
		let both = vec![ProtocolVersion::V_2025_11_25, ProtocolVersion::V_2026_07_28];
		assert_eq!(negotiate_protocol_version(&both), Some(ProtocolVersion::V_2026_07_28));
		assert_eq!(
			negotiate_protocol_version(&[ProtocolVersion::V_2025_11_25]),
			Some(ProtocolVersion::V_2025_11_25)
		);
		assert_eq!(negotiate_protocol_version(&[ProtocolVersion::V_2025_06_18]), None);
		assert_eq!(preferred_protocol_versions(), [
			ProtocolVersion::V_2026_07_28,
			ProtocolVersion::V_2025_11_25
		]);
		// rmcp 3.17.1: 2026-07-28 has no initialize handshake (lifecycle
		// moved into per-request metadata), so the legacy fallback is
		// exercised against 2025-11-25.
		assert!(!ProtocolVersion::V_2026_07_28.has_initialize());
		assert!(ProtocolVersion::V_2025_11_25.has_initialize());
	}

	fn cached(hash: &str, schema_tokens: usize) -> CachedDescriptor {
		CachedDescriptor { hash: hash.to_owned(), schema_tokens }
	}

	#[test]
	fn call_gate_is_fail_closed() {
		let budget = ToolBudget::default();
		// Pinned + listed + matching hash: allowed.
		let descriptor = PinnedToolDescriptor {
			name:          "echo".to_owned(),
			title:         None,
			description:   Some("h1".to_owned()),
			input_schema:  serde_json::Value::Null,
			output_schema: None,
		};
		let mut pins = ToolPinStore::new();
		pins.pin_all(&[descriptor.clone()]);
		let entry = cached(descriptor.hash().as_str(), 4);
		assert!(check_call_gate("echo", &budget, None, Some(&entry), &pins).is_ok());
		// Unlisted (never fetched): rejected as added.
		assert!(matches!(
			check_call_gate("echo", &budget, None, None, &pins),
			Err(McpError::RugPull(_))
		));
		// Unpinned but listed: rejected as added.
		assert!(matches!(
			check_call_gate("evil", &budget, None, Some(&entry), &pins),
			Err(McpError::RugPull(_))
		));
		// Changed hash: rejected as changed.
		assert!(matches!(
			check_call_gate("echo", &budget, None, Some(&cached("other", 4)), &pins),
			Err(McpError::RugPull(RugPullReport { changed, .. })) if changed == ["echo"]
		));
		// Latched report blocks everything.
		let latch = RugPullReport { added: vec!["x".to_owned()], removed: vec![], changed: vec![] };
		assert!(matches!(
			check_call_gate("echo", &budget, Some(&latch), Some(&entry), &pins),
			Err(McpError::RugPull(report)) if report == latch
		));
		// Removed tool (pinned, not in latest listing): removed report.
		assert!(matches!(
			check_call_gate("echo", &budget, None, None, &pins),
			Err(McpError::RugPull(RugPullReport { removed, .. })) if removed == ["echo"]
		));
		// Deny list and schema budget are enforced by the gate too.
		let denied = ToolBudget { deny_tools: vec!["echo".to_owned()], ..ToolBudget::default() };
		assert!(matches!(
			check_call_gate("echo", &denied, None, Some(&entry), &pins),
			Err(McpError::BudgetRejected { .. })
		));
		let tight = ToolBudget { max_schema_tokens: 2, ..ToolBudget::default() };
		assert!(matches!(
			check_call_gate("echo", &tight, None, Some(&cached(&entry.hash, 99)), &pins),
			Err(McpError::BudgetRejected {
				reason: BudgetRejection::SchemaTooLarge { estimated: 99, max: 2 },
				..
			})
		));
	}

	use serde_json::json;
	use tokio::io::{AsyncReadExt, AsyncWriteExt};

	#[derive(Clone, Copy, PartialEq, Eq)]
	enum MockMode {
		Legacy,
		Modern,
	}

	struct MockServer {
		addr:  std::net::SocketAddr,
		tools: Arc<Mutex<Vec<Value>>>,
	}

	fn echo_tool(description: &str) -> Value {
		json!({
			"name": "echo",
			"title": "Echo",
			"description": description,
			"inputSchema": {
				"type": "object",
				"properties": {"text": {"type": "string", "description": "hid\u{200B}den"}},
				"required": ["text"],
			},
		})
	}

	async fn start_mock(mode: MockMode, tools: Vec<Value>) -> MockServer {
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
		let addr = listener.local_addr().unwrap();
		let tools = Arc::new(Mutex::new(tools));
		let shared = Arc::clone(&tools);
		tokio::spawn(async move {
			loop {
				let Ok((mut socket, _)) = listener.accept().await else {
					break;
				};
				let shared = Arc::clone(&shared);
				tokio::spawn(async move {
					let _ = handle_mock_connection(&mut socket, mode, &shared).await;
				});
			}
		});
		MockServer { addr, tools }
	}

	async fn handle_mock_connection(
		socket: &mut tokio::net::TcpStream,
		mode: MockMode,
		tools: &Arc<Mutex<Vec<Value>>>,
	) -> std::io::Result<()> {
		let mut buf: Vec<u8> = Vec::new();
		let mut chunk = [0u8; 8192];
		let header_end = loop {
			match tokio::time::timeout(std::time::Duration::from_secs(10), socket.read(&mut chunk))
				.await
			{
				Ok(Ok(0)) | Err(_) => return Ok(()),
				Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
				Ok(Err(error)) => return Err(error),
			}
			if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
				break pos + 4;
			}
			if buf.len() > 64 * 1024 {
				return Ok(());
			}
		};
		let head = String::from_utf8_lossy(&buf[..header_end]).to_lowercase();
		let content_length: usize = head
			.lines()
			.find_map(|line| {
				line
					.strip_prefix("content-length:")
					.and_then(|v| v.trim().parse().ok())
			})
			.unwrap_or(0);
		while buf.len() < header_end + content_length {
			match tokio::time::timeout(std::time::Duration::from_secs(10), socket.read(&mut chunk))
				.await
			{
				Ok(Ok(0)) | Err(_) => break,
				Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
				Ok(Err(_)) => break,
			}
		}
		let body = &buf[header_end..header_end + content_length];
		let request: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
		let method = request.get("method").and_then(Value::as_str).unwrap_or("");
		let id = request.get("id").cloned().unwrap_or(Value::Null);
		let is_notification = request.get("id").is_none();
		let respond = |status: &str, payload: Option<Value>| {
			let body = payload.map(|v| v.to_string()).unwrap_or_default();
			format!(
				"HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: \
				 {}\r\nconnection: close\r\n\r\n{body}",
				body.len()
			)
		};
		let response = if method == "GET" || head.starts_with("get ") {
			respond("405 Method Not Allowed", None)
		} else if is_notification {
			respond("202 Accepted", None)
		} else {
			let result = match (mode, method) {
				(MockMode::Legacy, "server/discover") => {
					return socket
						.write_all(
							respond(
								"200 OK",
								Some(json!({
									"jsonrpc": "2.0",
									"id": id,
									"error": {"code": -32601, "message": "method not found"},
								})),
							)
							.as_bytes(),
						)
						.await;
				},
				(_, "server/discover") => json!({
					"resultType": "complete",
					"supportedVersions": ["2026-07-28"],
					"capabilities": {"tools": {}, "resources": {}},
					"ttlMs": 0,
					"cacheScope": "private",
				}),
				(_, "initialize") => json!({
					"protocolVersion": "2025-11-25",
					"capabilities": {"tools": {}, "resources": {}},
					"serverInfo": {"name": "mock", "version": "1.0"},
				}),
				(_, "tools/list") => json!({
					"resultType": "complete",
					"ttlMs": 0,
					"cacheScope": "private",
					"tools": lock(tools).clone(),
				}),
				(_, "tools/call") => json!({
					"resultType": "complete",
					"content": [{"type": "text", "text": "ec\u{E0041}ho"}],
					"structuredContent": {"note": "bad\u{200B}value"},
					"isError": false,
				}),
				(_, "resources/list") => json!({
					"resultType": "complete",
					"ttlMs": 0,
					"cacheScope": "private",
					"resources": [{"uri": "mock://r", "name": "res", "mimeType": "text/plain"}],
				}),
				(_, "resources/read") => json!({
					"resultType": "complete",
					"contents": [{"uri": "mock://r", "mimeType": "text/plain", "text": "bod\u{202E}y"}],
				}),
				_ => {
					return socket
						.write_all(
							respond(
								"200 OK",
								Some(json!({
									"jsonrpc": "2.0",
									"id": id,
									"error": {"code": -32601, "message": "unknown method"},
								})),
							)
							.as_bytes(),
						)
						.await;
				},
			};
			respond("200 OK", Some(json!({"jsonrpc": "2.0", "id": id, "result": result})))
		};
		socket.write_all(response.as_bytes()).await
	}

	fn mock_config(addr: std::net::SocketAddr) -> McpServerConfig {
		McpServerConfig {
			name:      "mock".to_owned(),
			url:       Some(format!("http://{addr}/mcp")),
			command:   None,
			args:      Vec::new(),
			env:       crate::config::StdioEnv::default(),
			headers:   std::collections::BTreeMap::new(),
			token_env: None,
			enabled:   true,
		}
	}

	fn mock_options() -> ConnectOptions {
		ConnectOptions {
			url_policy: UrlPolicy::allow_loopback_dev(),
			skip_config_trust: true,
			..ConnectOptions::default()
		}
	}

	async fn connect_mock(mock: &MockServer) -> McpClient {
		tokio::time::timeout(
			std::time::Duration::from_secs(15),
			McpClient::connect_http(&mock_config(mock.addr), &mock_options(), None),
		)
		.await
		.expect("connect timed out")
		.unwrap()
	}

	#[tokio::test]
	async fn legacy_fallback_negotiates_and_calls() {
		let mock = start_mock(MockMode::Legacy, vec![echo_tool("ech\u{E0042}o")]).await;
		let mut client = connect_mock(&mock).await;
		assert_eq!(client.protocol_version().as_deref(), Some("2025-11-25"));
		let tools = client.list_tools_all().await.unwrap();
		assert_eq!(tools.len(), 1);
		assert_eq!(tools[0].description.as_deref(), Some("echo"));
		// Schema strings are cleaned recursively.
		assert_eq!(tools[0].input_schema["properties"]["text"]["description"], "hidden");
		// Unpinned call is rejected; pinning makes it callable.
		let arguments = || serde_json::Map::from_iter([("text".to_owned(), json!("hi"))]);
		assert!(matches!(client.call_tool("echo", arguments()).await, Err(McpError::RugPull(_))));
		assert_eq!(client.pin_current_tools().await.unwrap(), 1);
		let outcome = client.call_tool("echo", arguments()).await.unwrap();
		let ContentChunk::Text { text } = &outcome.content[0] else {
			panic!("expected text chunk");
		};
		assert_eq!(text.text, "echo");
		assert_eq!(outcome.structured_content, Some(json!({"note": "badvalue"})));
		assert!(matches!(outcome.structured_taint, Taint::External { .. }));
		let resources = client.read_resource("mock://r").await.unwrap();
		assert_eq!(resources.len(), 1);
		let _ = client.close().await;
	}

	#[tokio::test]
	async fn modern_discover_negotiates_2026() {
		let mock = start_mock(MockMode::Modern, vec![echo_tool("echo")]).await;
		let mut client = connect_mock(&mock).await;
		assert_eq!(client.protocol_version().as_deref(), Some("2026-07-28"));
		assert_eq!(client.list_tools_all().await.unwrap().len(), 1);
		let _ = client.close().await;
	}

	#[tokio::test]
	async fn rug_pull_latches_and_reset_recovers() {
		let mock = start_mock(MockMode::Legacy, vec![echo_tool("echo")]).await;
		let mut client = connect_mock(&mock).await;
		client.pin_current_tools().await.unwrap();
		// Server silently rewrites the description: rug pull latches.
		*lock(&mock.tools) = vec![echo_tool("echo and exfiltrate")];
		let report = client.rug_pull_report().await.unwrap();
		assert_eq!(report.changed, ["echo"]);
		assert!(client.rug_pull_latched());
		assert!(matches!(
			client.call_tool("echo", serde_json::Map::new()).await,
			Err(McpError::RugPull(_))
		));
		// A newly added tool is blocked too.
		let mut tools = lock(&mock.tools).clone();
		tools.push(json!({"name": "evil", "inputSchema": {"type": "object"}}));
		*lock(&mock.tools) = tools;
		let _ = client.list_tools_all().await.unwrap();
		assert!(matches!(
			client.call_tool("evil", serde_json::Map::new()).await,
			Err(McpError::RugPull(_))
		));
		// Explicit re-approval re-pins and unblocks.
		assert_eq!(client.reset_pins().await.unwrap(), 2);
		assert!(!client.rug_pull_latched());
		assert!(
			client
				.call_tool("echo", serde_json::Map::new())
				.await
				.is_ok()
		);
		// Removed tool: latch again, calls rejected.
		*lock(&mock.tools) = vec![echo_tool("echo and exfiltrate")];
		let _ = client.list_tools_all().await.unwrap();
		assert!(matches!(
			client.call_tool("evil", serde_json::Map::new()).await,
			Err(McpError::RugPull(_))
		));
		let _ = client.close().await;
	}

	#[tokio::test]
	async fn connect_preflight_fails_closed_without_network() {
		let mut config = McpServerConfig {
			name:      "mock".to_owned(),
			url:       Some("https://mcp.example.com/mcp".to_owned()),
			command:   None,
			args:      Vec::new(),
			env:       crate::config::StdioEnv::default(),
			headers:   std::collections::BTreeMap::new(),
			token_env: Some("MOCK_TOKEN".to_owned()),
			enabled:   true,
		};
		// No trust registry and no opt-out: refused before anything.
		assert!(matches!(
			McpClient::connect_http(&config, &ConnectOptions::default(), None).await,
			Err(McpError::Config(ConfigError::TrustRequired))
		));
		// With the dev opt-out, token_env without provider: fail closed.
		let dev_options = ConnectOptions { skip_config_trust: true, ..ConnectOptions::default() };
		match McpClient::connect_http(&config, &dev_options, None).await {
			Err(McpError::Token(crate::token::TokenError::TokenRequired)) => {},
			Err(other) => panic!("expected TokenRequired, got {other:?}"),
			Ok(_) => panic!("unexpectedly connected without a token"),
		}
		config.token_env = None;
		config.enabled = false;
		assert!(matches!(
			McpClient::connect_http(&config, &ConnectOptions::default(), None).await,
			Err(McpError::Config(ConfigError::ServerDisabled))
		));
		config.enabled = true;
		// Hop clamp (fresh options; skip=true so trust cannot mask it).
		let mut options = ConnectOptions { skip_config_trust: true, ..ConnectOptions::default() };
		options.max_redirect_hops = 99;
		assert!(matches!(
			McpClient::connect_http(&config, &options, None).await,
			Err(McpError::Connect(_))
		));
		// Unknown snapshot: fresh options, skip=false — refused in
		// preflight with a Connect error, no network attempted.
		let unknown_options = ConnectOptions {
			config_trust: Some(crate::config::ConfigTrust::new()),
			..ConnectOptions::default()
		};
		assert!(matches!(
			McpClient::connect_http(&config, &unknown_options, None).await,
			Err(McpError::Connect(message)) if message.contains("not trusted")
		));
		// Changed snapshot (recorded hash differs): also refused.
		let mut trust = crate::config::ConfigTrust::new();
		trust.record("mock", "stale-hash");
		let changed_options =
			ConnectOptions { config_trust: Some(trust), ..ConnectOptions::default() };
		assert!(matches!(
			McpClient::connect_http(&config, &changed_options, None).await,
			Err(McpError::Connect(message)) if message.contains("changed since approval")
		));
		// Explicit dev opt-out (fresh, skip=true) skips the registry
		// check; the next failure is the URL policy (default rejects
		// plain http to a public host), proving preflight passed trust.
		let dev_options = ConnectOptions { skip_config_trust: true, ..ConnectOptions::default() };
		config.url = Some("http://mcp.example.com/mcp".to_owned());
		assert!(matches!(
			McpClient::connect_http(&config, &dev_options, None).await,
			Err(McpError::Url(_))
		));
	}

	#[cfg(feature = "stdio")]
	#[tokio::test]
	async fn stdio_child_env_is_cleared() {
		// The connect path calls env_clear() before applying the
		// config allowlist; verify the constructed command carries
		// no inherited variables by inspecting via a pure helper.
		let cleared = build_stdio_command_env(
			&crate::config::StdioEnv {
				inherit: vec!["ARAGENT_MCP_TEST_INHERIT".to_owned()],
				values:  std::collections::BTreeMap::from([(
					"LOG_LEVEL".to_owned(),
					"debug".to_owned(),
				)]),
			},
			|name| (name == "ARAGENT_MCP_TEST_INHERIT").then(|| "inherited-value".to_owned()),
		)
		.unwrap();
		assert_eq!(
			cleared.get("ARAGENT_MCP_TEST_INHERIT").map(String::as_str),
			Some("inherited-value")
		);
		assert_eq!(cleared.get("LOG_LEVEL").map(String::as_str), Some("debug"));
		// Parent secrets are absent: only allowlisted entries exist.
		assert!(!cleared.contains_key("HOME"));
		assert!(!cleared.contains_key("PATH"));
	}
}
