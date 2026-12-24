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

/// Maximum summed JSON payload bytes (`String::len` of each encoded event)
/// returned by one [`Bridge::events`] batch. Sized well under the ~1 MiB
/// Binder transaction limit so a batch crosses AIDL as one `String` safely.
pub const MAX_EVENT_BATCH_BYTES: usize = 256 * 1024;

/// One capped drain of the event channel.
pub struct EventBatch {
	pub events: Vec<String>,
	/// True when more events remain queued after this batch; the caller
	/// should drain again immediately instead of sleeping.
	pub has_more: bool,
}

/// Channel receiver plus a one-event lookahead, so the batch cap can stop
/// *before* an event that would overflow it without dropping it.
struct EventDrain {
	receiver: mpsc::Receiver<String>,
	pending: Option<String>,
	cap_bytes: usize,
}

impl EventDrain {
	fn next_event(&mut self) -> Option<String> {
		if let Some(event) = self.pending.take() {
			return Some(event);
		}
		self.receiver.try_recv().ok()
	}

	fn has_pending(&mut self) -> bool {
		if self.pending.is_some() {
			return true;
		}
		match self.receiver.try_recv() {
			Ok(event) => {
				self.pending = Some(event);
				true
			},
			Err(_) => false,
		}
	}

	/// Pop events in order until the next one would push the summed payload
	/// past `cap_bytes`. A single event larger than the cap is returned alone
	/// (never split mid-JSON); see the residual-risk note on
	/// [`Bridge::events`].
	fn drain_batch(&mut self) -> EventBatch {
		let mut events = Vec::new();
		let mut bytes = 0_usize;
		while let Some(event) = self.next_event() {
			let len = event.len();
			if !events.is_empty() && bytes.saturating_add(len) > self.cap_bytes {
				self.pending = Some(event);
				break;
			}
			bytes = bytes.saturating_add(len);
			events.push(event);
			if bytes >= self.cap_bytes {
				break;
			}
		}
		let has_more = self.has_pending();
		EventBatch { events, has_more }
	}
}

#[cfg(test)]
mod event_batch_tests {
	use super::{EventBatch, EventDrain, MAX_EVENT_BATCH_BYTES};
	use std::sync::mpsc;

	fn drain_with(payloads: Vec<String>, cap: usize) -> (mpsc::Sender<String>, EventDrain) {
		let (sender, receiver) = mpsc::channel();
		for payload in &payloads {
			sender.send(payload.clone()).expect("send fixture event");
		}
		(sender, EventDrain { receiver, pending: None, cap_bytes: cap })
	}

	fn contents(batch: &EventBatch) -> Vec<&str> {
		batch.events.iter().map(String::as_str).collect()
	}

	#[test]
	fn splits_past_cap_preserving_order_and_content() {
		let payloads = vec!["a".repeat(10), "b".repeat(10), "c".repeat(10), "d".repeat(10)];
		let (_sender, mut drain) = drain_with(payloads, 25);

		let first = drain.drain_batch();
		assert_eq!(contents(&first), vec!["a".repeat(10).as_str(), "b".repeat(10).as_str()]);
		assert!(first.has_more);

		let second = drain.drain_batch();
		assert_eq!(contents(&second), vec!["c".repeat(10).as_str(), "d".repeat(10).as_str()]);
		assert!(!second.has_more);
	}

	#[test]
	fn exact_cap_fit_is_single_batch_without_more() {
		let (_sender, mut drain) = drain_with(vec!["x".repeat(10), "y".repeat(15)], 25);

		let batch = drain.drain_batch();

		assert_eq!(batch.events.len(), 2);
		assert!(!batch.has_more);
	}

	#[test]
	fn oversized_single_event_returned_alone_unsplit() {
		let big = "z".repeat(MAX_EVENT_BATCH_BYTES + 1);
		let (_sender, mut drain) =
			drain_with(vec![big.clone(), "after".to_string()], MAX_EVENT_BATCH_BYTES);

		let first = drain.drain_batch();
		assert_eq!(first.events.len(), 1);
		assert_eq!(first.events[0], big);
		assert!(first.has_more);

		let second = drain.drain_batch();
		assert_eq!(contents(&second), vec!["after"]);
		assert!(!second.has_more);
	}

	#[test]
	fn empty_channel_is_empty_batch_without_more() {
		let (_sender, mut drain) = drain_with(Vec::new(), MAX_EVENT_BATCH_BYTES);

		let batch = drain.drain_batch();

		assert!(batch.events.is_empty());
		assert!(!batch.has_more);
	}
}

/// Testable host boundary with no Android dependencies.
pub struct Bridge {
	runtime: tokio::runtime::Runtime,
	host: Arc<AppHost>,
	approval: Arc<ApprovalQueue>,
	ask: Arc<AskQueue>,
	events: Mutex<EventDrain>,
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
		Ok(Self {
			runtime,
			host,
			approval,
			ask,
			events: Mutex::new(EventDrain {
				receiver,
				pending: None,
				cap_bytes: MAX_EVENT_BATCH_BYTES,
			}),
		})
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

	/// Returns the next capped batch of queued events (see
	/// [`MAX_EVENT_BATCH_BYTES`]) in emission order. `has_more` is true
	/// whenever the channel still holds events after this batch.
	///
	/// Residual risk: a single event larger than the cap is returned alone,
	/// unsplit (truncating it would corrupt its JSON). Such an event can
	/// still exceed the Binder/AIDL limit in the pathological case.
	/// In practice event payloads are bounded upstream: the engine default
	/// `max_output_bytes` is 256 KiB (tool results, the dominant payload,
	/// are capped to it), though e.g. assistant text is bounded by the
	/// separate 1 MiB `max_text_bytes`.
	#[must_use]
	pub fn events(&self) -> EventBatch {
		let mut drain = self.events.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		drain.drain_batch()
	}

	pub fn set_foreground(&self, active: bool) {
		self.approval.set_foreground(active);
		self.ask.set_foreground(active);
	}

	pub fn shutdown(&self) {
		self.runtime.block_on(self.host.shutdown());
	}
}
