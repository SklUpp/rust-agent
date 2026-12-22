use std::{
	path::{Path, PathBuf},
	sync::{Arc, Mutex, mpsc},
};

use aragent_engine::{
	AgentEvent, ApiError, AppHost, ApprovalPort, AskPort, EngineConfig, EventSink, FileSearch,
	ModelGateway, Policy, Result, SessionLog, Shell, WebSearchPort, Workspace,
	protocol::{encode_error, encode_event, encode_response, parse_command, parse_id_only},
};

use crate::{
	approval::ApprovalQueue,
	ask::AskQueue,
	file_search::WalkerFileSearch,
	policy::BashAwarePolicy,
	router::{RouterConfig, RouterModelGateway},
	shell::PiShellAdapter,
	store::JsonlSessionStore,
	web_search::GatewayWebSearch,
	workspace::AppPrivateWorkspace,
};

struct ChannelSink {
	sender: mpsc::Sender<String>,
}

impl EventSink for ChannelSink {
	fn emit(&self, event: AgentEvent) {
		let _ = self.sender.send(encode_event(&event));
	}
}

/// Testable host boundary with no Android dependencies.
pub struct Bridge {
	runtime: tokio::runtime::Runtime,
	host: Arc<AppHost>,
	approval: Arc<ApprovalQueue>,
	ask: Arc<AskQueue>,
	events: Mutex<mpsc::Receiver<String>>,
}

impl Bridge {
	pub fn new(
		sessions_dir: String,
		workspace_dir: String,
		router_url: String,
		router_api_key: String,
	) -> Result<Self> {
		let config = EngineConfig::default();
		let (sender, receiver) = mpsc::channel();
		let sink: Arc<dyn EventSink> = Arc::new(ChannelSink { sender });
		let store: Arc<dyn SessionLog> =
			Arc::new(JsonlSessionStore::new(PathBuf::from(&sessions_dir))?);
		// User-level context files resolve from the host support dir: the
		// sessions dir's parent (Kotlin passes `configDir/sessions`, see
		// AgentConnection.kt:195-196), never a hardcoded home path.
		let user_context_dir = PathBuf::from(&sessions_dir).parent().map(Path::to_path_buf);
		let workspace: Arc<dyn Workspace> = Arc::new(
			AppPrivateWorkspace::with_user_context_dir(PathBuf::from(&workspace_dir), user_context_dir)?,
		);
		let shell: Arc<dyn Shell> = Arc::new(PiShellAdapter::new(
			PathBuf::from(&workspace_dir),
			300_000,
			config.max_output_bytes,
		)?);
		let file_search: Arc<dyn FileSearch> =
			Arc::new(WalkerFileSearch::new(PathBuf::from(&workspace_dir))?);
		// Web search rides the same loopback gateway as the model router
		// (POST /v1/search, Bearer key) — one configured endpoint, no new
		// credentials. Built from clones before the router consumes them.
		let web_search: Arc<dyn WebSearchPort> =
			Arc::new(GatewayWebSearch::new(router_url.clone(), router_api_key.clone())?);
		let router: Arc<dyn ModelGateway> =
			Arc::new(RouterModelGateway::new(RouterConfig::new(router_url, router_api_key)?)?);
		let policy: Arc<dyn Policy> = Arc::new(BashAwarePolicy::new(
			aragent_engine::ToolPolicy::new(aragent_engine::PolicyConfig::default()),
		));
		let approval = ApprovalQueue::new(sink.clone());
		let approval_port: Arc<dyn ApprovalPort> = approval.clone();
		let ask = AskQueue::new(sink.clone());
		let ask_port: Arc<dyn AskPort> = ask.clone();
		let host = AppHost::new_with_extra(
			store,
			router,
			workspace,
			shell,
			file_search,
			policy,
			approval_port,
			ask_port,
			web_search,
			sink.clone(),
			config,
		);
		let runtime = tokio::runtime::Builder::new_multi_thread()
			.worker_threads(2)
			.enable_all()
			.thread_name("aragent-engine")
			.build()
			.map_err(|error| ApiError::internal(format!("runtime initialization failed: {error}")))?;
		Ok(Self { runtime, host, approval, ask, events: Mutex::new(receiver) })
	}

	/// Executes one protocol command frame and returns one response frame.
	pub fn request(&self, raw: &str) -> String {
		let (id, method, params) = match parse_command(raw) {
			Ok(command) => (command.id, command.method, command.params),
			Err((id, error)) => {
				let id = if id.is_empty() {
					parse_id_only(raw)
				} else {
					id
				};
				return encode_error(&id, error);
			},
		};
		let result = self.runtime.block_on(self.host.execute(&method, params));
		encode_response(&id, result)
	}

	#[must_use]
	pub fn events(&self) -> Vec<String> {
		let receiver = self
			.events
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		receiver.try_iter().collect()
	}

	pub fn set_foreground(&self, active: bool) {
		self.approval.set_foreground(active);
		self.ask.set_foreground(active);
	}

	pub fn shutdown(&self) {
		self.runtime.block_on(self.host.shutdown());
	}
}
