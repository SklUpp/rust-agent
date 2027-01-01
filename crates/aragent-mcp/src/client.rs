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
		ElicitRequestParams, ElicitResult, ElicitationAction, ErrorData, Implementation,
		ListRootsRequestMethod, ListRootsResult, ProtocolVersion, ReadResourceRequestParams,
		ResourceContents,
	},
	serve_client_with_lifecycle,
	service::{RequestContext, RoleClient, RunningService},
	transport::IntoTransport,
};
use serde_json::{Map, Value};

use crate::{
	budget::{BudgetReport, ToolBudget},
	config::McpServerConfig,
	content::{
		DefaultTaintTagger, TaggedText, Taint, TaintTagger, clean_external_text, tag_external_text,
	},
	error::{McpError, bounded},
	naming::{exposed_tool_name, parse_exposed_tool_name, validate_tool_name},
	pinning::{PinnedToolDescriptor, RugPullReport, ToolPinStore},
	token::{TokenProvider, resolve_token},
	transport::{RedirectPolicyConfig, build_http_client},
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
	) -> Result<ElicitResult, ErrorData> {
		Ok(ElicitResult::new(ElicitationAction::Decline))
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
}

impl Default for ConnectOptions {
	fn default() -> Self {
		Self {
			url_policy:        UrlPolicy::default(),
			max_redirect_hops: 5,
			budget:            ToolBudget::default(),
			taint_tagger:      Arc::new(DefaultTaintTagger),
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
}

impl ToolDescriptor {
	fn pinned(&self) -> PinnedToolDescriptor {
		PinnedToolDescriptor {
			name:          self.raw_name.clone(),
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
	pub server:             String,
	/// Raw tool name that was called.
	pub raw_name:           String,
	/// Exposed name that was called.
	pub exposed_name:       String,
	/// Cleaned, tagged content chunks.
	pub content:            Vec<ContentChunk>,
	/// Structured content, if the server returned any.
	pub structured_content: Option<Value>,
	/// Whether the tool reported an error.
	pub is_error:           bool,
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

/// A connected MCP server session.
pub struct McpClient {
	server_name:            String,
	service:                Option<RunningService<RoleClient, McpClientHandler>>,
	budget:                 ToolBudget,
	taint_tagger:           Arc<dyn TaintTagger>,
	pins:                   Arc<Mutex<ToolPinStore>>,
	/// Raw name -> descriptor hash from the most recent listing;
	/// used for call-time rug-pull checks.
	last_descriptor_hashes: Arc<Mutex<BTreeMap<String, String>>>,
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
		config.validate()?;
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
		config.validate()?;
		let Some(command) = &config.command else {
			return Err(McpError::Connect("config has no 'command' for stdio transport".to_owned()));
		};
		let args = config.args.clone();
		let env_names = config.env.clone();
		let mut tokio_command = tokio::process::Command::new(command);
		tokio_command.args(&args);
		for name in &env_names {
			// Names come from config; values from the host env only.
			let value = std::env::var(name).map_err(|_| {
				McpError::Connect(format!("stdio env var '{name}' is not set in the host environment"))
			})?;
			tokio_command.env(name, value);
		}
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
			server_name:            config.name.clone(),
			service:                Some(service),
			budget:                 options.budget.clone(),
			taint_tagger:           Arc::clone(&options.taint_tagger),
			pins:                   Arc::new(Mutex::new(ToolPinStore::new())),
			last_descriptor_hashes: Arc::new(Mutex::new(BTreeMap::new())),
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
		Some(ServerInfoView {
			implementation_name:    implementation.map(|i| i.name.clone()),
			implementation_title:   implementation.and_then(|i| i.title.clone()),
			implementation_version: implementation.map(|i| i.version.clone()),
			protocol_version:       info.protocol_version.to_string(),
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

	/// List tools. Descriptors are cleaned; tools whose raw names
	/// violate the exposed-name charset are skipped (with a warning)
	/// rather than failing the whole listing. Budget filtering is
	/// separate: see [`Self::apply_budget`].
	pub async fn list_tools(&self) -> Result<Vec<ToolDescriptor>, McpError> {
		let tools = self
			.service()?
			.peer()
			.list_all_tools()
			.await
			.map_err(service_err)?;
		let mut descriptors = Vec::with_capacity(tools.len());
		let mut hashes = BTreeMap::new();
		for tool in &tools {
			let raw_name = tool.name.clone().into_owned();
			let Ok(exposed_name) = exposed_tool_name(&self.server_name, &raw_name) else {
				tracing::warn!(server = %self.server_name, tool = %raw_name, "skipping MCP tool with invalid name");
				continue;
			};
			let descriptor = ToolDescriptor {
				server: self.server_name.clone(),
				raw_name: raw_name.clone(),
				exposed_name,
				title: tool.title.as_ref().map(|t| clean_external_text(t).text),
				description: tool
					.description
					.as_ref()
					.map(|d| clean_external_text(d).text),
				input_schema: Value::Object((*tool.input_schema).clone()),
				output_schema: tool
					.output_schema
					.as_ref()
					.map(|schema| Value::Object((**schema).clone())),
			};
			hashes.insert(raw_name, descriptor.pinned().hash());
			descriptors.push(descriptor);
		}
		*lock(&self.last_descriptor_hashes) = hashes;
		Ok(descriptors)
	}

	/// Classify listed tools against the configured budget.
	pub fn apply_budget(&self, tools: &[ToolDescriptor]) -> BudgetReport {
		self.budget.filter(
			tools
				.iter()
				.map(|tool| (tool.raw_name.as_str(), &tool.input_schema)),
		)
	}

	/// Current pin store snapshot for persistence by the host.
	pub fn pin_store(&self) -> ToolPinStore {
		lock(&self.pins).clone()
	}

	/// Replace the pin store (e.g. restored from persistence).
	pub fn restore_pins(&self, store: ToolPinStore) {
		*lock(&self.pins) = store;
	}

	/// Pin the currently listed tool descriptors as the trusted
	/// baseline. Returns how many tools were pinned.
	pub async fn pin_current_tools(&self) -> Result<usize, McpError> {
		let tools = self.list_tools().await?;
		let pinned: Vec<PinnedToolDescriptor> = tools.iter().map(ToolDescriptor::pinned).collect();
		let count = pinned.len();
		lock(&self.pins).pin_all(&pinned);
		Ok(count)
	}

	/// Compare a fresh listing against the pins (rug-pull report).
	pub async fn rug_pull_report(&self) -> Result<RugPullReport, McpError> {
		let tools = self.list_tools().await?;
		let pinned: Vec<PinnedToolDescriptor> = tools.iter().map(ToolDescriptor::pinned).collect();
		Ok(lock(&self.pins).verify(&pinned))
	}

	/// Clear pins and re-pin from a fresh listing. Hosts must gate
	/// this behind explicit user consent (the tools changed).
	pub async fn reset_pins(&self) -> Result<usize, McpError> {
		lock(&self.pins).reset();
		self.pin_current_tools().await
	}

	/// Call a tool by raw name or exposed `mcp__<server>__<tool>`
	/// name. Enforces the allow/deny budget and, when the tool was
	/// pinned and previously listed, the rug-pull check.
	pub async fn call_tool(
		&self,
		name: &str,
		arguments: Map<String, Value>,
	) -> Result<ToolCallOutcome, McpError> {
		let raw_name = if let Ok((server, tool)) = parse_exposed_tool_name(name) {
			if server != self.server_name {
				return Err(McpError::ToolDenied(name.to_owned()));
			}
			tool
		} else {
			validate_tool_name(name)?;
			name.to_owned()
		};
		self
			.budget
			.check_callable(&raw_name)
			.map_err(|reason| McpError::BudgetRejected { tool: raw_name.clone(), reason })?;
		// Call-time rug-pull check against the latest listing.
		{
			let hashes = lock(&self.last_descriptor_hashes);
			if let Some(current_hash) = hashes.get(&raw_name) {
				let pins = lock(&self.pins);
				if let Some(pinned) = pins.get(&raw_name) {
					if pinned != current_hash {
						return Err(McpError::RugPull(RugPullReport {
							added:   Vec::new(),
							removed: Vec::new(),
							changed: vec![raw_name.clone()],
						}));
					}
				}
			}
		}

		let exposed_name = exposed_tool_name(&self.server_name, &raw_name)?;
		let params = CallToolRequestParams::new(raw_name.clone()).with_arguments(arguments);
		let response = self
			.service()?
			.call_tool_once(params)
			.await
			.map_err(service_err)?;
		match response {
			rmcp::model::CallToolResponse::Complete(result) => Ok(ToolCallOutcome {
				server: self.server_name.clone(),
				raw_name: raw_name.clone(),
				exposed_name,
				content: result
					.content
					.iter()
					.map(|block| self.map_content(block))
					.collect(),
				structured_content: result.structured_content,
				is_error: result.is_error.unwrap_or(false),
			}),
			rmcp::model::CallToolResponse::InputRequired(_) => {
				Err(McpError::UnsupportedServerInput("input-required rounds"))
			},
			rmcp::model::CallToolResponse::Task(_) => {
				Err(McpError::UnsupportedServerInput("task results"))
			},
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
				mime_type: image.mime_type.clone(),
				data:      image.data.clone(),
				taint:     self.taint_tagger.tag_external(&self.server_name, "tool"),
			},
			ContentBlock::Audio(audio) => ContentChunk::Audio {
				mime_type: audio.mime_type.clone(),
				data:      audio.data.clone(),
				taint:     self.taint_tagger.tag_external(&self.server_name, "tool"),
			},
			ContentBlock::Resource(embedded) => match &embedded.resource {
				ResourceContents::TextResourceContents { uri, mime_type, text, .. } => {
					ContentChunk::EmbeddedText {
						uri:       uri.clone(),
						mime_type: mime_type.clone(),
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
						uri:       uri.clone(),
						mime_type: mime_type.clone(),
						data:      blob.clone(),
						taint:     self
							.taint_tagger
							.tag_external(&self.server_name, "resource"),
					}
				},
			},
			ContentBlock::ResourceLink(link) => ContentChunk::ResourceLink {
				uri:   link.uri.clone(),
				name:  clean_external_text(&link.name).text,
				taint: self
					.taint_tagger
					.tag_external(&self.server_name, "resource-link"),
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
				uri:         resource.uri.clone(),
				name:        clean_external_text(&resource.name).text,
				title:       resource.title.as_ref().map(|t| clean_external_text(t).text),
				description: resource
					.description
					.as_ref()
					.map(|d| clean_external_text(d).text),
				mime_type:   resource.mime_type.clone(),
				size:        resource.size,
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
							uri:       uri.clone(),
							mime_type: mime_type.clone(),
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
							uri:       uri.clone(),
							mime_type: mime_type.clone(),
							kind:      ResourceBody::Blob {
								data:  blob.clone(),
								taint: self
									.taint_tagger
									.tag_external(&self.server_name, "resource"),
							},
						}
					},
				})
				.collect()),
			rmcp::model::ReadResourceResponse::InputRequired(_) => {
				Err(McpError::UnsupportedServerInput("input-required rounds"))
			},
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
	}
}
