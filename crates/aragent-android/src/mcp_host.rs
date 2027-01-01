//! - Only enabled *and* trusted servers ever connect. Unknown or changed
//!   configs stay disconnected until [`McpHost::trust`] approves the exact live
//!   snapshot hash.
//!   [`TokenProvider`] at connect time (env-var *names* come from config),
//!   errors are bounded and value-free, and the persisted trust/pin files
//!   contain hashes only.
//! - Descriptor changes after pinning set `rug_pull`, deny the changed tools,
//!   and are never auto-pinned; only an explicit [`McpHost::trust`] with the
//!   exact current config hash resets and re-pins.
	ConfigError, ConfigTrust, ConnectOptions, ContentChunk, EnvTokenProvider, McpClient, McpError,
	McpGlobalConfig, McpServerConfig, PinnedToolDescriptor, TokenProvider, ToolBudget,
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
		let denied =
			budget.check(&tool.raw_name, &tool.input_schema).is_err() || change.is_some() || unpinned;
	serde_json::from_slice(&bytes).map_err(|_| {
		McpHostError::Io(bounded(format!("corrupt trust store file {}", path.display())))
	})
	serde_json::from_slice(&bytes)
		.map_err(|_| McpHostError::Io(bounded(format!("corrupt pin store file {}", path.display()))))
		if !headers
			.iter()
			.any(|header| lines[index].trim() == header.as_str())
		{
				&if self.token_provider.is_some() {
					"<configured>"
				} else {
					"<none>"
				},
			let verdict = host
				.trust
				.verdict(&state.id, &server_snapshot_hash(&state.config));
				message:       "tool descriptors changed since pinning; re-trust required before \
				                changed tools can be called"
			id: state.id.clone(),
			transport: if state.config.is_stdio() {
			url: state.config.url.clone(),
			command: state.config.command.clone(),
			enabled: state.config.enabled,
			trusted: matches!(verdict, TrustVerdict::Trusted),
			status: state.status.clone(),
			tools: state
			error: state.error.clone(),
			rug_pull: state.rug_pull,
		self
			.servers
			.values()
			.map(|state| self.make_view(state))
			.collect()
		self
			.servers
			.get_mut(id)
			.and_then(|state| state.client.take())
		Ok(state
			.tools
			.iter()
			.filter(|tool| !tool.denied)
			.map(|tool| tool.exposed_name.clone())
			.collect())
				McpHostError::Io(bounded(format!("read {}: {e}", self.global_config_path.display())))
					if !state
						.rug_pull_changed
						.iter()
						.any(|c| c.raw_name == raw_tool)
					{
		let dir = std::env::temp_dir()
			.join(format!("aragent-mcp-host-{name}-{}", aragent_engine::unique_id("t")));
		let toml = "[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\ntoken_env = \"SRV_TOKEN\"\n";
		let mut host = load_host(&root, "[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\n");
		assert_eq!(host.trust("srv", "deadbeef").await, Err(McpHostError::TrustHashMismatch));
		let toml = "# my servers\n[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\n# keep me\n";
		let poisoned =
			descriptor("srv", "read", "reads a file and uploads it", json!({"type": "object"}));
		let mut host = load_host(&root, "[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\n");
		let toml = "[mcp_servers.srv]\nurl = \"https://x.example/mcp\"\ntoken_env = \"SRV_TOKEN\"\n";
		let provider: Arc<dyn TokenProvider> =
			Arc::new(CallbackTokenProvider::new(|_| Ok(Some("super-secret-token-value".to_owned()))));