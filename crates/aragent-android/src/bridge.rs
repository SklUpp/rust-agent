use std::{
	path::{Path, PathBuf},
	sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}, mpsc},
};

use aragent_engine::{
	AgentEvent, ApiError, AppHost, ApprovalPort, AskPort, EngineConfig, EventSink, FileSearch,
	ModelGateway, Policy, Result, SessionLog, Shell, WebSearchPort, Workspace, now_ms,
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

/// Number of events buffered between engine producers and the
/// [`Bridge::events`] drain. The channel is bounded (see
/// [`EVENT_CHANNEL_CAP`]) so a client that stops draining cannot grow
/// process RAM without limit.
pub const EVENT_CHANNEL_CAP: usize = 1024;

fn event_channel() -> (mpsc::SyncSender<String>, mpsc::Receiver<String>) {
	mpsc::sync_channel(EVENT_CHANNEL_CAP)
}

struct ChannelSink {
	sender: mpsc::SyncSender<String>,
	/// Events dropped because the bounded channel was full, awaiting
	/// exactly one `bridge.overflow` marker at the next drain that
	/// reaches an empty queue (see [`EventDrain::drain_batch`]).
	dropped: Arc<AtomicU64>,
}

impl EventSink for ChannelSink {
	fn emit(&self, event: AgentEvent) {
		// Non-blocking by design: producers run on the 2-thread Tokio
		// runtime, so a blocking send on a full channel would starve
		// both workers (and, from the approval/ask gate, stall
		// `set_foreground`) whenever the Kotlin client pauses
		// draining. Overflow drops the event and counts it; the
		// drain synthesizes one `bridge.overflow` marker carrying the
		// count, so loss is always observable, never silent. The
		// consumer must treat the marker as resync (reload the
		// authoritative session snapshot), like a malformed durable
		// payload. Durable events replay from that snapshot; an
		// approval/ask prompt dropped under a >1024-event backlog
		// leaves its gate entry pending until respond/background/
		// cancel — accepted trade-off over deadlocking the runtime.
		// A disconnected receiver (shutdown) drops immediately.
		match self.sender.try_send(encode_event(&event)) {
			Ok(()) => {},
			Err(mpsc::TrySendError::Full(_)) => {
				self.dropped.fetch_add(1, Ordering::SeqCst);
			},
			Err(mpsc::TrySendError::Disconnected(_)) => {},
		}
	}
}

/// Wire shape of the overflow marker queued by the drain: same
/// `{"v":1,"kind":"event",...}` envelope as `encode_event`, with an
/// ephemeral `type` and no `seq`, so watermark/replay paths ignore it
/// as non-durable. Only numeric interpolation — no escaping needed.
fn overflow_marker(dropped: u64) -> String {
	format!(
		r#"{{"v":1,"kind":"event","type":"bridge.overflow","dropped":{dropped},"ts":{}}}"#,
		now_ms()
	)
}

/// Maximum estimated Binder parcel bytes of one [`Bridge::events`] batch.
/// The envelope re-serializes each event as a JSON string (escaping
/// `"`/`\`/controls a second time) and Java `String`s cross Binder as
/// UTF-16, so the cap is accounted in parcel bytes (see `parcel_cost`),
/// not raw event `String::len`. Sized well under the ~1 MiB shared
/// per-process Binder buffer, which concurrent `request()` calls also use.
pub const MAX_EVENT_BATCH_PARCEL_BYTES: usize = 512 * 1024;

/// Approximate Binder parcel cost of one event inside the drain envelope:
/// 2 bytes per UTF-16 unit of its JSON-escaped form, plus quotes/comma.
fn parcel_cost(event: &str) -> usize {
	let units: usize = event
		.chars()
		.map(|c| match c {
			'"' | '\\' | '\n' | '\r' | '\t' => 2,
			c if (c as u32) < 0x20 => 6,
			c => c.len_utf16(),
		})
		.sum();
	units.saturating_mul(2).saturating_add(4)
}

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
	cap_parcel_bytes: usize,
	/// Overflow drops counted by the sink (`ChannelSink::dropped`).
	dropped: Arc<AtomicU64>,
	/// Overflow marker held behind every queued real event; drained
	/// only once the channel is empty (see `next_event`).
	overflow_pending: Option<String>,
}

impl EventDrain {
	fn next_event(&mut self) -> Option<String> {
		// Priority: held lookahead, then queued channel events, then
		// the overflow marker — a marker therefore lands after every
		// event enqueued before its drops were counted.
		if let Some(event) = self.pending.take() {
			return Some(event);
		}
		match self.receiver.try_recv() {
			Ok(event) => Some(event),
			Err(_) => self.overflow_pending.take(),
		}
	}

	fn has_pending(&mut self) -> bool {
		if self.pending.is_some() || self.overflow_pending.is_some() {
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

	/// Pop events in order until the next one would push the summed parcel
	/// cost past `cap_parcel_bytes`. A single event larger than the cap is
	/// returned alone (never split mid-JSON); see the residual-risk note on
	/// [`Bridge::events`].
	fn drain_batch(&mut self) -> EventBatch {
		let mut events = Vec::new();
		let mut parcel_bytes = 0_usize;
		while let Some(event) = self.next_event() {
			let cost = parcel_cost(&event);
			if !events.is_empty() && parcel_bytes.saturating_add(cost) > self.cap_parcel_bytes {
				self.pending = Some(event);
				break;
			}
			parcel_bytes = parcel_bytes.saturating_add(cost);
			events.push(event);
			if parcel_bytes >= self.cap_parcel_bytes {
				break;
			}
		}
		// Overflow marker: swap the drop counter exactly once per
		// burst. Fits in this batch (and no held lookahead ahead of
		// it) -> append now; otherwise park it in `overflow_pending`,
		// where `next_event` delivers it only after every queued
		// real event. Drops landing after the swap form the next
		// marker.
		if self.overflow_pending.is_none() {
			let dropped = self.dropped.swap(0, Ordering::SeqCst);
			if dropped > 0 {
				let marker = overflow_marker(dropped);
				let cost = parcel_cost(&marker);
				if self.pending.is_none()
					&& (events.is_empty()
						|| parcel_bytes.saturating_add(cost) <= self.cap_parcel_bytes)
				{
					parcel_bytes = parcel_bytes.saturating_add(cost);
					events.push(marker);
				} else {
					self.overflow_pending = Some(marker);
				}
			}
		}
		let has_more = self.has_pending();
		EventBatch { events, has_more }
	}
}

#[cfg(test)]
mod event_batch_tests {
	use super::{
		EVENT_CHANNEL_CAP, EventBatch, EventDrain, MAX_EVENT_BATCH_PARCEL_BYTES, event_channel,
	};
	use std::sync::{Arc, atomic::AtomicU64, mpsc};

	fn drain_with(payloads: Vec<String>, cap: usize) -> (mpsc::Sender<String>, EventDrain) {
		let (sender, receiver) = mpsc::channel();
		for payload in &payloads {
			sender.send(payload.clone()).expect("send fixture event");
		}
		(
			sender,
			EventDrain {
				receiver,
				pending: None,
				cap_parcel_bytes: cap,
				dropped: Arc::new(AtomicU64::new(0)),
				overflow_pending: None,
			},
		)
	}

	fn contents(batch: &EventBatch) -> Vec<&str> {
		batch.events.iter().map(String::as_str).collect()
	}

	#[test]
	fn splits_past_cap_preserving_order_and_content() {
		let payloads = vec!["a".repeat(10), "b".repeat(10), "c".repeat(10), "d".repeat(10)];
		let (_sender, mut drain) = drain_with(payloads, 48);

		let first = drain.drain_batch();
		assert_eq!(contents(&first), vec!["a".repeat(10).as_str(), "b".repeat(10).as_str()]);
		assert!(first.has_more);

		let second = drain.drain_batch();
		assert_eq!(contents(&second), vec!["c".repeat(10).as_str(), "d".repeat(10).as_str()]);
		assert!(!second.has_more);
	}

	#[test]
	fn exact_cap_fit_is_single_batch_without_more() {
		let (_sender, mut drain) = drain_with(vec!["x".repeat(10), "y".repeat(15)], 58);

		let batch = drain.drain_batch();

		assert_eq!(batch.events.len(), 2);
		assert!(!batch.has_more);
	}

	#[test]
	fn oversized_single_event_returned_alone_unsplit() {
		let big = "z".repeat(MAX_EVENT_BATCH_PARCEL_BYTES + 1);
		let (_sender, mut drain) =
			drain_with(vec![big.clone(), "after".to_string()], MAX_EVENT_BATCH_PARCEL_BYTES);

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
		let (_sender, mut drain) = drain_with(Vec::new(), MAX_EVENT_BATCH_PARCEL_BYTES);

		let batch = drain.drain_batch();

		assert!(batch.events.is_empty());
		assert!(!batch.has_more);
	}

	#[test]
	fn parcel_cost_counts_escaping_and_utf16_units() {
		// 2 bytes per UTF-16 unit of the JSON-escaped form, +4 overhead.
		assert_eq!(super::parcel_cost("ab"), 8);
		assert_eq!(super::parcel_cost("\""), 8);
		assert_eq!(super::parcel_cost("\\"), 8);
		assert_eq!(super::parcel_cost("\n"), 8);
		assert_eq!(super::parcel_cost("\u{1}"), 16);
		assert_eq!(super::parcel_cost("\u{1F600}"), 8);
	}

	#[test]
	fn emit_on_full_channel_drops_and_counts_without_blocking() {
		use aragent_engine::EventSink as _;
		use std::{sync::atomic::Ordering, time::Duration};

		let (sender, receiver) = mpsc::sync_channel(2);
		let dropped = Arc::new(AtomicU64::new(0));
		let sink = super::ChannelSink { sender, dropped: dropped.clone() };
		let (done_tx, done_rx) = mpsc::channel();
		let emitter = std::thread::spawn(move || {
			for _ in 0..6 {
				sink.emit(aragent_engine::AgentEvent::TurnStarted {
					session_id: "s".to_string(),
					turn_id: "t".to_string(),
				});
			}
			let _ = done_tx.send(());
		});
		done_rx
			.recv_timeout(Duration::from_secs(2))
			.expect("emit must not block on a full channel");
		emitter.join().expect("emitter thread");
		assert_eq!(dropped.load(Ordering::SeqCst), 4, "6 emits, capacity 2");
		assert!(receiver.try_recv().is_ok());
		assert!(receiver.try_recv().is_ok());
		assert!(receiver.try_recv().is_err(), "only the 2 admitted events are queued");
	}

	#[test]
	fn drain_emits_overflow_marker_once() {
		use std::sync::atomic::Ordering;

		let (_sender, mut drain) =
			drain_with(vec!["x".to_string()], MAX_EVENT_BATCH_PARCEL_BYTES);
		drain.dropped.store(3, Ordering::SeqCst);
		let batch = drain.drain_batch();
		assert_eq!(batch.events.len(), 2);
		assert_eq!(batch.events[0], "x");
		assert!(
			batch.events[1].contains(r#""type":"bridge.overflow""#),
			"{}",
			batch.events[1]
		);
		assert!(batch.events[1].contains(r#""dropped":3"#), "{}", batch.events[1]);
		assert!(!batch.has_more);
		let again = drain.drain_batch();
		assert!(again.events.is_empty() && !again.has_more, "marker must not repeat");
	}

	#[test]
	fn drain_delivers_overflow_marker_after_queued_events() {
		use std::sync::atomic::Ordering;

		let payloads = vec!["a".repeat(10), "b".repeat(10), "c".repeat(10), "d".repeat(10)];
		let (_sender, mut drain) = drain_with(payloads, 48);
		drain.dropped.store(2, Ordering::SeqCst);

		let first = drain.drain_batch();
		assert_eq!(first.events.len(), 2, "marker must not jump the queue");
		assert!(first.has_more);
		let second = drain.drain_batch();
		assert_eq!(second.events.len(), 2);
		assert!(second.has_more, "overflow marker still pending");
		let third = drain.drain_batch();
		assert_eq!(third.events.len(), 1);
		assert!(third.events[0].contains(r#""type":"bridge.overflow""#), "{}", third.events[0]);
		assert!(third.events[0].contains(r#""dropped":2"#), "{}", third.events[0]);
		assert!(!third.has_more);
	}
}

	#[test]
	fn bounded_event_channel_holds_cap_then_accepts_after_drain() {
		assert_eq!(EVENT_CHANNEL_CAP, 1024);
		let (sender, receiver) = event_channel();
		for index in 0..EVENT_CHANNEL_CAP {
			sender.try_send(index.to_string()).expect("within cap");
		}
		assert!(
			matches!(sender.try_send("overflow".to_string()), Err(mpsc::TrySendError::Full(_))),
			"channel must be full at cap"
		);
		assert!(receiver.recv().is_ok(), "drain one event");
		sender.try_send("after drain".to_string()).expect("space freed by drain");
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
		let (sender, receiver) = event_channel();
		let dropped = Arc::new(AtomicU64::new(0));
		let sink: Arc<dyn EventSink> =
			Arc::new(ChannelSink { sender, dropped: dropped.clone() });
		let store: Arc<dyn SessionLog> =
			Arc::new(JsonlSessionStore::new(PathBuf::from(&sessions_dir))?);
		// User-level context files resolve from the host support dir: the
		// sessions dir's parent (Kotlin passes `configDir/sessions`, see
		// AgentConnection.kt:195-196), never a hardcoded home path.
		let user_context_dir = PathBuf::from(&sessions_dir).parent().map(Path::to_path_buf);
		let workspace: Arc<dyn Workspace> = Arc::new(AppPrivateWorkspace::with_user_context_dir(
			PathBuf::from(&workspace_dir),
			user_context_dir,
		)?);
		let shell_adapter = Arc::new(PiShellAdapter::new(
			PathBuf::from(&workspace_dir),
			300_000,
			config.max_output_bytes,
		)?);
		// The eval kernel reuses the shell adapter's stage-1 resolved
		// `python3` (host-process env, never shell-probed); `None` keeps
		// the engine's legacy shell fallback for eval cells.
		let eval_python = shell_adapter.resolved_python().map(Path::to_path_buf);
		let shell: Arc<dyn Shell> = shell_adapter;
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
		host.set_eval_kernel(Some(Arc::new(crate::eval_kernel::AndroidEvalKernel::new(
			eval_python,
			PathBuf::from(&workspace_dir),
		))));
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
				cap_parcel_bytes: MAX_EVENT_BATCH_PARCEL_BYTES,
				dropped,
				overflow_pending: None,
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
	/// [`MAX_EVENT_BATCH_PARCEL_BYTES`]) in emission order. `has_more` is true
	/// whenever the channel still holds events after this batch.
	///
	/// If producers dropped events on a full channel since the last
	/// drain, one ephemeral `bridge.overflow` marker (carrying the
	/// dropped count, no `seq`) is appended at the end of the drain
	/// that empties the queue. The consumer must treat it as resync:
	/// reload the authoritative session snapshot instead of trusting
	/// the live tail.
	///
	/// Residual risk: a single event whose parcel cost exceeds the cap is
	/// returned alone, unsplit (truncating it would corrupt its JSON), and
	/// can still exceed the Binder limit in the pathological case; the
	/// Kotlin side logs `TransactionTooLarge` and returns an empty batch,
	/// losing that one event until a future resync-on-TTL lands. In
	/// practice event payloads are bounded upstream: the engine default
	/// `max_output_bytes` is 256 KiB (tool results, the dominant payload,
	/// are capped to it), though e.g. assistant text is bounded by the
	/// separate 1 MiB `max_text_bytes`.
	#[must_use]
	pub fn events(&self) -> EventBatch {
		let mut drain = self
			.events
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		drain.drain_batch()
	}

	pub fn set_foreground(&self, active: bool) {
		self.approval.set_foreground(active);
		self.ask.set_foreground(active);
	}

	pub fn shutdown(&self) {
		// Drop the live receiver first so queued events are discarded
		// and later emits hit a disconnected channel. Producers never
		// block (`try_send` in `ChannelSink`), so shutdown cannot hang
		// on a full channel even if the client stopped draining.
		// Events after this point are moot.
		{
			let mut drain = self
				.events
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner);
			let (sender, receiver) = mpsc::channel();
			drain.receiver = receiver;
			drop(sender);
		}
		self.runtime.block_on(self.host.shutdown());
	}
}
