//! Layered hook pipeline (PR 2.1): extension points behind one
//! [`HookPipeline`] seam, always invoked in registration order.
//!
//! - **L0 Observer** ([`ObserverHook`]): turn/tool-result notifications; no
//!   mutation, no veto.
//! - **L1 Mutator** ([`MutatorHook`]): in-place revision of the model request,
//!   tool arguments, or tool execution.
//! - **L2 Gate** ([`GateHook`]): `Continue`/`Block` veto evaluated on the final
//!   (post-mutation) arguments; hosts back gates with policy or approval ports.
//! - **L3 Stream rules** ([`StreamRule`]): skeleton matching on
//!   `matcher_digest`/`matcher_entries`, firing at most once per rule per
//!   session by default, or again after `repeat_gap` completed turns
//!   (`Some(gap)`; `on_turn_end` advances the per-session completed-turn
//!   counter and does not forget fired rules) — in-memory only, scoped to this
//!   pipeline instance (limits reset when the pipeline is dropped or via
//!   [`HookPipeline::reset_session`], which integration calls on
//!   rewind/compaction). Per-session state is bounded: at most the 64 most
//!   recently inserted sessions are retained. PR 2.4 wires the durable
//!   `ttsr_injection` journaling into `turn_loop.rs`; this module does not
//!   journal yet.
//!
//! An empty pipeline is a no-op everywhere (`before_tool_call`
//! returns [`HookDecision::Continue`]). Portable by construction:
//! `std` plus `crate::domain`/`crate::ports` types only — no Android,
//! JNI, HTTP, SQLite, `fastproot`, or `pi-agent` dependencies.

use std::{
	collections::{HashMap, VecDeque},
	sync::{Arc, Mutex, PoisonError},
};

use serde_json::Value;

use crate::{
	domain::{ApiError, ModelRequest, TurnStatus},
	ports::ToolExecution,
};

/// Outcome of a [`GateHook`] check on one tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookDecision {
	/// Let the call proceed (with any mutator revisions applied).
	Continue,
	/// Reject the call; `reason` surfaces to the model/user as-is.
	Block { reason: String },
}

/// L0 observer: notified after facts happen; cannot mutate or veto.
/// Every method is a no-op by default, so implementations override
/// only the events they care about.
pub trait ObserverHook: Send + Sync {
	fn on_turn_start(&self, _event: &TurnStartEvent<'_>) {}
	fn on_turn_end(&self, _event: &TurnEndEvent<'_>) {}
	fn on_tool_result(&self, _event: &ToolResultEvent<'_>) {}
}

/// L1 mutator: revises the request/arguments/execution in place.
/// Mutators run in registration order, each seeing the previous
/// mutators' revisions; in `before_tool_call` they all run before
/// any [`GateHook`] sees the arguments. No-op by default.
pub trait MutatorHook: Send + Sync {
	fn before_model_call(&self, _call: &mut BeforeModelCall<'_>) {}
	fn before_tool_call(&self, _call: &mut BeforeToolCall<'_>) {}
	fn after_tool_call(&self, _call: &mut AfterToolCall<'_>) {}
}

/// L2 gate: veto point evaluated on the final (post-mutation)
/// arguments. The pipeline returns the first [`HookDecision::Block`]
/// and does not consult later gates. Defaults to `Continue`.
pub trait GateHook: Send + Sync {
	fn before_tool_call(&self, _event: &ToolGateEvent<'_>) -> HookDecision {
		HookDecision::Continue
	}
}

/// Payload for [`ObserverHook::on_turn_start`].
#[derive(Debug)]
pub struct TurnStartEvent<'a> {
	pub session_id: &'a str,
	pub turn_id:    &'a str,
	pub model:      &'a str,
}

/// Payload for [`ObserverHook::on_turn_end`]. `error` is `Some` on
/// failed turns; `reason` carries a human-readable stop cause when
/// the engine has one (cancellation, max steps, ...).
#[derive(Debug)]
pub struct TurnEndEvent<'a> {
	pub session_id: &'a str,
	pub turn_id:    &'a str,
	pub status:     TurnStatus,
	pub error:      Option<&'a ApiError>,
	pub reason:     Option<&'a str>,
}

/// Payload for [`ObserverHook::on_tool_result`]: the settled
/// execution of one call, as journaled.
#[derive(Debug)]
pub struct ToolResultEvent<'a> {
	pub session_id: &'a str,
	pub turn_id:    &'a str,
	pub call_id:    &'a str,
	pub tool:       &'a str,
	pub arguments:  &'a Value,
	pub execution:  &'a ToolExecution,
}

/// Payload for [`MutatorHook::before_model_call`]: the
/// `'static`-parameterized request the engine is about to send.
#[derive(Debug)]
pub struct BeforeModelCall<'a> {
	pub session_id: &'a str,
	pub turn_id:    &'a str,
	pub request:    &'a mut ModelRequest,
}

/// Payload for [`MutatorHook::before_tool_call`]: `arguments` is the
/// exact `Value` about to be validated/executed, so mutators revise
/// what gates and the tool will see.
#[derive(Debug)]
pub struct BeforeToolCall<'a> {
	pub session_id: &'a str,
	pub turn_id:    &'a str,
	pub call_id:    &'a str,
	pub tool:       &'a str,
	pub arguments:  &'a mut Value,
	/// Policy subjects extracted from the pre-mutation arguments;
	/// schedulers recompute subjects from the final arguments after
	/// mutators run (policy always sees post-mutation subjects).
	pub subjects:   Vec<crate::policy::CallSubject>,
}

/// Payload for [`GateHook::before_tool_call`]: read-only view of the
/// final arguments after every mutator ran.
#[derive(Debug)]
pub struct ToolGateEvent<'a> {
	pub session_id: &'a str,
	pub turn_id:    &'a str,
	pub call_id:    &'a str,
	pub tool:       &'a str,
	pub arguments:  &'a Value,
	/// Subjects recomputed from the final (post-mutation) arguments.
	pub subjects:   Vec<crate::policy::CallSubject>,
}

/// Payload for [`MutatorHook::after_tool_call`]: `execution` is the
/// settled result before journaling, so mutators can rewrite the
/// content/error the model and journal will see.
#[derive(Debug)]
pub struct AfterToolCall<'a> {
	pub session_id: &'a str,
	pub turn_id:    &'a str,
	pub call_id:    &'a str,
	pub tool:       &'a str,
	pub arguments:  &'a Value,
	pub execution:  &'a mut ToolExecution,
}

/// L3 stream rule (skeleton, PR 2.1): fires when the streamed
/// `matcher_digest` equals `matcher_digest` or any provided entry
/// equals one of `matcher_entries`. Rule `name`s are expected to be
/// unique within a pipeline — the per-session limit is keyed by name.
/// `repeat_gap: None` is OMP `repeatMode: "once"` (fires once per
/// session); `Some(gap)` is `repeatMode: "after-gap"` (eligible again
/// once the session's completed-turn counter has advanced by at least
/// `gap` since the last fire; `Some(0)` behaves as `Some(1)`, so a rule
/// still fires at most once per turn). `injection` is handed back in
/// the [`StreamRuleMatch`] for the caller to insert; PR 2.4
/// journals it as `ttsr_injection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRule {
	pub name:            String,
	pub matcher_digest:  Option<String>,
	pub matcher_entries: Vec<String>,
	pub injection:       String,
	pub repeat_gap:      Option<u32>,
}

/// One fired [`StreamRule`]: the rule name and its injection text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRuleMatch {
	pub rule:      String,
	pub injection: String,
}

/// Ordered registry of L0–L3 hooks. Registration order is the
/// invocation order within every layer; `before_tool_call` runs
/// all mutators first, then gates on the final arguments. `Send` +
/// `Sync`: hooks are `Arc`-shared trait objects and the L3
/// per-session state is a `Mutex`, so a pipeline can be shared across
/// sessions/turns. The L3 limits are per pipeline instance and
/// in-memory only (see the module docs).
#[derive(Default)]
pub struct HookPipeline {
	observers:          Vec<Arc<dyn ObserverHook>>,
	mutators:           Vec<Arc<dyn MutatorHook>>,
	gates:              Vec<Arc<dyn GateHook>>,
	stream_rules:       Vec<StreamRule>,
	fired_stream_rules: Mutex<FiredStreamRules>,
}

/// Hard cap on sessions retained in the L3 per-session state: the
/// oldest-inserted session's state evicts first beyond the cap.
const MAX_STREAM_SESSIONS: usize = 64;

/// Per-session L3 repeat state: completed-turn counter (advanced by
/// `on_turn_end`) plus, per rule name, the counter value at its last
/// fire.
#[derive(Default)]
struct SessionStreamState {
	turn_count: u64,
	last_fired: HashMap<String, u64>,
}

impl SessionStreamState {
	fn eligible(&self, rule: &StreamRule) -> bool {
		match (rule.repeat_gap, self.last_fired.get(&rule.name)) {
			(_, None) => true,
			(None, Some(_)) => false,
			(Some(gap), Some(&last)) => self.turn_count.saturating_sub(last) >= u64::from(gap.max(1)),
		}
	}
}

/// Bounded L3 state: per-session repeat state plus the
/// insertion-ordered session ids backing the cap, so the
/// oldest-inserted session evicts first.
#[derive(Default)]
struct FiredStreamRules {
	order:    VecDeque<String>,
	sessions: HashMap<String, SessionStreamState>,
}

impl FiredStreamRules {
	fn session_mut(&mut self, session_id: &str) -> &mut SessionStreamState {
		if let Some(state) = self.sessions.get_mut(session_id) {
			return state;
		}
		self.order.push_back(session_id.to_owned());
		while self.order.len() > MAX_STREAM_SESSIONS {
			let Some(evicted) = self.order.pop_front() else {
				break;
			};
			self.sessions.remove(&evicted);
		}
		self.sessions.entry(session_id.to_owned()).or_default()
	}

	fn record_turn_end(&mut self, session_id: &str) {
		let state = self.session_mut(session_id);
		state.turn_count = state.turn_count.saturating_add(1);
	}

	fn reset_session(&mut self, session_id: &str) {
		self.sessions.remove(session_id);
		self.order.retain(|session| session != session_id);
	}
}

impl HookPipeline {
	#[must_use]
	pub fn new() -> Self {
		Self::default()
	}

	pub fn add_observer(&mut self, observer: Arc<dyn ObserverHook>) {
		self.observers.push(observer);
	}

	pub fn add_mutator(&mut self, mutator: Arc<dyn MutatorHook>) {
		self.mutators.push(mutator);
	}

	pub fn add_gate(&mut self, gate: Arc<dyn GateHook>) {
		self.gates.push(gate);
	}

	/// Registers a stream rule by name: re-registering the same name
	/// replaces the previous rule in place (order and `last_fired`
	/// continuity preserved), so two rules never share one name.
	pub fn add_stream_rule(&mut self, rule: StreamRule) {
		match self
			.stream_rules
			.iter_mut()
			.find(|existing| existing.name == rule.name)
		{
			Some(existing) => *existing = rule,
			None => self.stream_rules.push(rule),
		}
	}

	/// No observers, mutators, gates, or stream rules registered.
	#[must_use]
	pub fn is_empty(&self) -> bool {
		self.observers.is_empty()
			&& self.mutators.is_empty()
			&& self.gates.is_empty()
			&& self.stream_rules.is_empty()
	}

	/// Any mutators or gates registered (observers and stream
	/// rules do not count). The engine uses this to skip the
	/// pre-dispatch hook pass entirely on the hot path.
	#[must_use]
	pub fn has_tool_hooks(&self) -> bool {
		!self.mutators.is_empty() || !self.gates.is_empty()
	}

	pub fn on_turn_start(&self, event: &TurnStartEvent<'_>) {
		for observer in &self.observers {
			observer.on_turn_start(event);
		}
	}

	pub fn on_turn_end(&self, event: &TurnEndEvent<'_>) {
		// Advance the session's completed-turn counter for L3
		// after-gap eligibility; fired rules are NOT forgotten here
		// (`reset_session` clears them on rewind/compaction). Skip
		// the state entirely when no stream rules are registered.
		if !self.stream_rules.is_empty() {
			self
				.fired_stream_rules
				.lock()
				.unwrap_or_else(PoisonError::into_inner)
				.record_turn_end(event.session_id);
		}
		for observer in &self.observers {
			observer.on_turn_end(event);
		}
	}

	pub fn on_tool_result(&self, event: &ToolResultEvent<'_>) {
		for observer in &self.observers {
			observer.on_tool_result(event);
		}
	}

	pub fn before_model_call(&self, call: &mut BeforeModelCall<'_>) {
		for mutator in &self.mutators {
			mutator.before_model_call(call);
		}
	}

	/// L1 only: run every mutator in registration order on
	/// `call.arguments` (each sees the previous mutators' revisions).
	/// Split from gates so parallel `Shared` batches can interleave
	/// `prepare_*_call`/`Policy` between mutation and gating.
	pub fn run_before_mutators(&self, call: &mut BeforeToolCall<'_>) {
		for mutator in &self.mutators {
			mutator.before_tool_call(call);
		}
	}

	/// L2 only: judge the final (post-mutation) `arguments` with
	/// every gate in registration order; the first
	/// [`HookDecision::Block`] wins and later gates are not consulted.
	pub fn run_gates(
		&self,
		session_id: &str,
		turn_id: &str,
		call_id: &str,
		tool: &str,
		arguments: &Value,
	) -> HookDecision {
		let event = ToolGateEvent {
			session_id,
			turn_id,
			call_id,
			tool,
			arguments,
			subjects: crate::policy::call_subjects(tool, arguments),
		};
		for gate in &self.gates {
			let decision = gate.before_tool_call(&event);
			if matches!(decision, HookDecision::Block { .. }) {
				tracing::warn!(
					ev = "hook.gate_blocked",
					sid = %session_id,
					turn_id = %turn_id,
					cid = %call_id,
					tool = %tool,
				);
				return decision;
			}
		}
		HookDecision::Continue
	}

	/// Mutators revise `call.arguments` in order, then gates judge
	/// the final arguments in order; the first `Block` wins and
	/// later gates are not consulted. Composition of
	/// [`Self::run_before_mutators`] then [`Self::run_gates`], so
	/// existing sequential/nested callers keep identical behavior.
	pub fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) -> HookDecision {
		self.run_before_mutators(call);
		self.run_gates(call.session_id, call.turn_id, call.call_id, call.tool, &*call.arguments)
	}

	pub fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
		for mutator in &self.mutators {
			mutator.after_tool_call(call);
		}
	}

	/// L3 check for one streamed unit: a rule matches when
	/// `matcher_digest` equals the rule's digest (both `Some`) or
	/// any provided entry equals one of the rule's entries. Limits
	/// are per session (see [`StreamRule::repeat_gap`]): a `None` rule
	/// fires once per session however many turns pass, a `Some(gap)`
	/// rule fires again once the session's completed-turn counter
	/// (advanced by [`Self::on_turn_end`]) has moved at least `gap`
	/// since its last fire. `turn_id` is accepted for call-site
	/// compatibility; eligibility no longer keys on it. The state is
	/// in-memory and per pipeline instance; PR 2.4 adds
	/// `ttsr_injection` journaling on top of the matches. Results are
	/// in rule registration order.
	pub fn check_stream_rules(
		&self,
		session_id: &str,
		turn_id: &str,
		matcher_digest: Option<&str>,
		matcher_entries: &[String],
	) -> Vec<StreamRuleMatch> {
		self.check_with(session_id, turn_id, |rule| {
			stream_rule_matches(rule, matcher_digest, matcher_entries)
		})
	}

	/// Shared core of [`Self::check_stream_rules`] and
	/// [`Self::check_buffer`]: eligibility gating, fire recording and
	/// the match log live here; the per-rule match test is injected
	/// so the streaming path compares slices without allocating.
	fn check_with(
		&self,
		session_id: &str,
		turn_id: &str,
		matches_rule: impl Fn(&StreamRule) -> bool,
	) -> Vec<StreamRuleMatch> {
		if self.stream_rules.is_empty() {
			return Vec::new();
		}
		let mut fired = self
			.fired_stream_rules
			.lock()
			.unwrap_or_else(PoisonError::into_inner);
		let mut matches = Vec::new();
		for rule in &self.stream_rules {
			if !matches_rule(rule) {
				continue;
			}
			// Sessions with no state yet have never fired: eligible
			// without materializing state for a non-firing probe.
			let eligible = match fired.sessions.get(session_id) {
				None => true,
				Some(state) => state.eligible(rule),
			};
			if !eligible {
				continue;
			}
			let state = fired.session_mut(session_id);
			let fired_at = state.turn_count;
			state.last_fired.insert(rule.name.clone(), fired_at);
			matches.push(StreamRuleMatch {
				rule:      rule.name.clone(),
				injection: rule.injection.clone(),
			});
		}
		drop(fired);
		if !matches.is_empty() {
			let rules: Vec<&str> = matches.iter().map(|item| item.rule.as_str()).collect();
			tracing::warn!(
				ev = "ttsr.match",
				sid = %session_id,
				turn_id = %turn_id,
				rules = ?rules,
			);
		}
		matches
	}

	/// Clear transient per-turn stream-buffer state. This pipeline
	/// stores no stream buffer (the `turn_loop` delta collector owns
	/// the buffer integration-side), so this is a documented no-op:
	/// per-session repeat state is intentionally untouched — use
	/// [`Self::reset_session`] for that.
	pub fn reset_buffer(&self) {}

	/// Clear one session's L3 repeat state (completed-turn counter
	/// and last-fired turns), so its rules can fire again. Other
	/// sessions are unaffected. Integration calls this on rewind and
	/// after compaction.
	pub fn reset_session(&self, session_id: &str) {
		self
			.fired_stream_rules
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.reset_session(session_id);
	}
}

/// Slice form of [`HookPipeline::check_stream_rules`] for the streaming
/// hot path: the accumulated buffer acts as both
/// digest and sole entry, compared against rule digests/entries by
/// equality — the same semantics as the `&[String]` form without
/// cloning the whole buffer (and allocating a one-element `Vec`) on
/// every token. Eligibility/repeat gating identical.
impl HookPipeline {
	pub fn check_buffer(
		&self,
		session_id: &str,
		turn_id: &str,
		buffer: &str,
	) -> Vec<StreamRuleMatch> {
		self.check_with(session_id, turn_id, |rule| {
			rule.matcher_digest.as_deref() == Some(buffer)
				|| rule
					.matcher_entries
					.iter()
					.any(|configured| configured == buffer)
		})
	}
}

fn stream_rule_matches(
	rule: &StreamRule,
	matcher_digest: Option<&str>,
	matcher_entries: &[String],
) -> bool {
	let digest_matches = matches!(
		(matcher_digest, &rule.matcher_digest),
		(Some(provided), Some(configured)) if provided == configured.as_str()
	);
	digest_matches
		|| matcher_entries
			.iter()
			.any(|entry| rule.matcher_entries.contains(entry))
}

#[cfg(test)]
mod tests {
	use std::borrow::Cow;

	use serde_json::json;

	use super::*;
	use crate::domain::Message;

	struct RecordingObserver {
		name: &'static str,
		log:  Arc<Mutex<Vec<String>>>,
	}

	impl ObserverHook for RecordingObserver {
		fn on_turn_start(&self, event: &TurnStartEvent<'_>) {
			self
				.log
				.lock()
				.unwrap()
				.push(format!("{}:start:{}:{}", self.name, event.session_id, event.model));
		}

		fn on_turn_end(&self, event: &TurnEndEvent<'_>) {
			self
				.log
				.lock()
				.unwrap()
				.push(format!("{}:end:{:?}", self.name, event.status));
		}

		fn on_tool_result(&self, event: &ToolResultEvent<'_>) {
			self
				.log
				.lock()
				.unwrap()
				.push(format!("{}:result:{}:{}", self.name, event.tool, event.call_id));
		}
	}

	struct NoopObserver;

	impl ObserverHook for NoopObserver {}

	struct NoopMutator;

	impl MutatorHook for NoopMutator {}

	struct NoopGate;

	impl GateHook for NoopGate {}

	struct SetPathMutator;

	impl MutatorHook for SetPathMutator {
		fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
			if let Some(object) = call.arguments.as_object_mut() {
				object.insert("path".to_string(), json!("mutated"));
			}
		}
	}

	struct RecordPathMutator {
		log: Arc<Mutex<Vec<String>>>,
	}

	impl MutatorHook for RecordPathMutator {
		fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) {
			let path = call
				.arguments
				.get("path")
				.and_then(Value::as_str)
				.unwrap_or("<none>");
			self.log.lock().unwrap().push(format!("mutator-b:{path}"));
		}
	}

	struct RecordingGate {
		name:       &'static str,
		block_path: Option<&'static str>,
		log:        Arc<Mutex<Vec<String>>>,
	}

	impl GateHook for RecordingGate {
		fn before_tool_call(&self, event: &ToolGateEvent<'_>) -> HookDecision {
			let path = event
				.arguments
				.get("path")
				.and_then(Value::as_str)
				.unwrap_or("<none>");
			self
				.log
				.lock()
				.unwrap()
				.push(format!("{}:{path}", self.name));
			match self.block_path {
				Some(blocked) if path == blocked => {
					HookDecision::Block { reason: format!("{} blocked {blocked}", self.name) }
				},
				_ => HookDecision::Continue,
			}
		}
	}

	struct AppendContentMutator;

	impl MutatorHook for AppendContentMutator {
		fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
			if let Some(content) = &call.execution.content {
				call.execution.content = Some(format!("{content}+after"));
			}
			call.execution.truncated = true;
		}
	}

	struct ModelMutator;

	impl MutatorHook for ModelMutator {
		fn before_model_call(&self, call: &mut BeforeModelCall<'_>) {
			call.request.model = "mutated-model".to_string();
			call.request.system_messages.push(Message::system("extra"));
			call.request.thinking_level = Some("high".to_string());
		}
	}

	fn test_request() -> ModelRequest {
		ModelRequest {
			model:               "orig-model".to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![Message::user("hi")]),
			first_user_override: None,
			tools:               Arc::default(),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		}
	}

	fn stream_rule(
		name: &str,
		matcher_digest: Option<&str>,
		matcher_entries: &[&str],
	) -> StreamRule {
		StreamRule {
			name:            name.to_string(),
			matcher_digest:  matcher_digest.map(|digest| digest.to_string()),
			matcher_entries: matcher_entries
				.iter()
				.map(|entry| entry.to_string())
				.collect(),
			injection:       format!("inject-{name}"),
			repeat_gap:      None,
		}
	}

	fn stream_match(rule: &str) -> StreamRuleMatch {
		StreamRuleMatch { rule: rule.to_string(), injection: format!("inject-{rule}") }
	}

	fn end_turn(pipeline: &HookPipeline, session_id: &str, turn_id: &str) {
		pipeline.on_turn_end(&TurnEndEvent {
			session_id,
			turn_id,
			status: TurnStatus::Completed,
			error: None,
			reason: None,
		});
	}

	#[test]
	fn pipeline_is_send_and_sync() {
		fn assert_send_sync<T: Send + Sync>() {}
		assert_send_sync::<HookPipeline>();
	}

	#[test]
	fn observers_run_in_registration_order() {
		let log = Arc::new(Mutex::new(Vec::new()));
		let mut pipeline = HookPipeline::new();
		pipeline.add_observer(Arc::new(RecordingObserver { name: "first", log: Arc::clone(&log) }));
		pipeline.add_observer(Arc::new(RecordingObserver { name: "second", log: Arc::clone(&log) }));

		pipeline.on_turn_start(&TurnStartEvent {
			session_id: "s1",
			turn_id:    "t1",
			model:      "m1",
		});
		let error = ApiError::internal("boom");
		pipeline.on_turn_end(&TurnEndEvent {
			session_id: "s1",
			turn_id:    "t1",
			status:     TurnStatus::Failed,
			error:      Some(&error),
			reason:     Some("nope"),
		});
		let arguments = json!({ "path": "a.rs" });
		let execution = ToolExecution::success("ok".to_string(), false);
		pipeline.on_tool_result(&ToolResultEvent {
			session_id: "s1",
			turn_id:    "t1",
			call_id:    "c1",
			tool:       "read",
			arguments:  &arguments,
			execution:  &execution,
		});

		assert_eq!(*log.lock().unwrap(), vec![
			"first:start:s1:m1".to_string(),
			"second:start:s1:m1".to_string(),
			"first:end:Failed".to_string(),
			"second:end:Failed".to_string(),
			"first:result:read:c1".to_string(),
			"second:result:read:c1".to_string(),
		]);
	}

	#[test]
	fn mutators_run_before_gates_and_first_block_wins() {
		let log = Arc::new(Mutex::new(Vec::new()));
		let mut pipeline = HookPipeline::new();
		pipeline.add_mutator(Arc::new(SetPathMutator));
		pipeline.add_mutator(Arc::new(RecordPathMutator { log: Arc::clone(&log) }));
		pipeline.add_gate(Arc::new(RecordingGate {
			name:       "gate-a",
			block_path: None,
			log:        Arc::clone(&log),
		}));
		pipeline.add_gate(Arc::new(RecordingGate {
			name:       "gate-b",
			block_path: Some("mutated"),
			log:        Arc::clone(&log),
		}));
		pipeline.add_gate(Arc::new(RecordingGate {
			name:       "gate-c",
			block_path: None,
			log:        Arc::clone(&log),
		}));

		let mut arguments = json!({ "path": "original" });
		let mut call = BeforeToolCall {
			session_id: "s1",
			turn_id:    "t1",
			call_id:    "c1",
			tool:       "read",
			arguments:  &mut arguments,
			subjects:   Vec::new(),
		};
		let decision = pipeline.before_tool_call(&mut call);

		// Gate-b blocks on the value mutator-b already saw revised,
		// and gate-c is never consulted after the first Block.
		assert_eq!(decision, HookDecision::Block { reason: "gate-b blocked mutated".to_string() });
		assert_eq!(arguments["path"], json!("mutated"));
		assert_eq!(*log.lock().unwrap(), vec![
			"mutator-b:mutated".to_string(),
			"gate-a:mutated".to_string(),
			"gate-b:mutated".to_string(),
		]);
	}

	#[test]
	fn before_tool_call_continues_when_no_gate_blocks() {
		let log = Arc::new(Mutex::new(Vec::new()));
		let mut pipeline = HookPipeline::new();
		pipeline.add_mutator(Arc::new(SetPathMutator));
		pipeline.add_gate(Arc::new(RecordingGate {
			name:       "gate-a",
			block_path: Some("something-else"),
			log:        Arc::clone(&log),
		}));

		let mut arguments = json!({ "path": "original" });
		let mut call = BeforeToolCall {
			session_id: "s1",
			turn_id:    "t1",
			call_id:    "c1",
			tool:       "read",
			arguments:  &mut arguments,
			subjects:   Vec::new(),
		};
		assert_eq!(pipeline.before_tool_call(&mut call), HookDecision::Continue);
		assert_eq!(arguments["path"], json!("mutated"));
		assert_eq!(*log.lock().unwrap(), vec!["gate-a:mutated".to_string()]);
	}

	#[test]
	fn run_before_mutators_then_run_gates_preserves_ordering() {
		let log = Arc::new(Mutex::new(Vec::new()));
		let mut pipeline = HookPipeline::new();
		pipeline.add_mutator(Arc::new(SetPathMutator));
		pipeline.add_mutator(Arc::new(RecordPathMutator { log: Arc::clone(&log) }));
		pipeline.add_gate(Arc::new(RecordingGate {
			name:       "gate-a",
			block_path: None,
			log:        Arc::clone(&log),
		}));
		pipeline.add_gate(Arc::new(RecordingGate {
			name:       "gate-b",
			block_path: Some("mutated"),
			log:        Arc::clone(&log),
		}));
		pipeline.add_gate(Arc::new(RecordingGate {
			name:       "gate-c",
			block_path: None,
			log:        Arc::clone(&log),
		}));

		let mut arguments = json!({ "path": "original" });
		{
			let mut call = BeforeToolCall {
				session_id: "s1",
				turn_id:    "t1",
				call_id:    "c1",
				tool:       "read",
				arguments:  &mut arguments,
				subjects:   Vec::new(),
			};
			pipeline.run_before_mutators(&mut call);
		}
		// Mutators alone ran (and saw each other's revisions); no gate yet.
		assert_eq!(arguments["path"], json!("mutated"));
		assert_eq!(*log.lock().unwrap(), vec!["mutator-b:mutated".to_string()]);

		// Gates then judge exactly the arguments handed to them, and
		// the first Block still skips gate-c.
		let decision = pipeline.run_gates("s1", "t1", "c1", "read", &arguments);
		assert_eq!(decision, HookDecision::Block { reason: "gate-b blocked mutated".to_string() });
		assert_eq!(*log.lock().unwrap(), vec![
			"mutator-b:mutated".to_string(),
			"gate-a:mutated".to_string(),
			"gate-b:mutated".to_string(),
		]);
		// Unmutated arguments pass the same gates.
		let original = json!({ "path": "original" });
		assert_eq!(pipeline.run_gates("s1", "t1", "c2", "read", &original), HookDecision::Continue);
	}

	#[test]
	fn after_tool_call_mutates_execution() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_mutator(Arc::new(AppendContentMutator));

		let arguments = json!({ "path": "a.rs" });
		let mut execution = ToolExecution::success("ok".to_string(), false);
		let mut call = AfterToolCall {
			session_id: "s1",
			turn_id:    "t1",
			call_id:    "c1",
			tool:       "read",
			arguments:  &arguments,
			execution:  &mut execution,
		};
		pipeline.after_tool_call(&mut call);

		assert!(execution.ok);
		assert_eq!(execution.content.as_deref(), Some("ok+after"));
		assert!(execution.truncated);
	}

	#[test]
	fn before_model_call_mutates_request() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_mutator(Arc::new(ModelMutator));

		let mut request = test_request();
		let mut call =
			BeforeModelCall { session_id: "s1", turn_id: "t1", request: &mut request };
		pipeline.before_model_call(&mut call);

		assert_eq!(request.model, "mutated-model");
		assert_eq!(request.system_messages.len(), 1);
		assert_eq!(request.system_messages[0].text, "extra");
		assert_eq!(request.thinking_level.as_deref(), Some("high"));
	}

	#[test]
	fn stream_rules_match_by_digest_or_entry() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(stream_rule("digest-rule", Some("d1"), &[]));
		pipeline.add_stream_rule(stream_rule("entries-rule", None, &["needle"]));
		pipeline.add_stream_rule(stream_rule("both-rule", Some("d2"), &["hay"]));

		// Digest equality alone matches.
		assert_eq!(pipeline.check_stream_rules("s1", "t1", Some("d1"), &[]), vec![stream_match(
			"digest-rule"
		)]);
		// Any provided entry overlapping the rule's entries matches.
		let entries = vec!["miss".to_string(), "needle".to_string()];
		assert_eq!(pipeline.check_stream_rules("s1", "t2", None, &entries), vec![stream_match(
			"entries-rule"
		)]);
		// A digest+entries rule matches on digest alone...
		assert_eq!(pipeline.check_stream_rules("s1", "t3", Some("d2"), &["zzz".to_string()]), vec![
			stream_match("both-rule")
		]);
		// ...or on an entry alone — but the t3 fire suppresses it for
		// this session (once-per-session default) until reset.
		assert!(
			pipeline
				.check_stream_rules("s1", "t4", Some("other"), &["hay".to_string()])
				.is_empty()
		);
		pipeline.reset_session("s1");
		assert_eq!(
			pipeline.check_stream_rules("s1", "t4", Some("other"), &["hay".to_string()]),
			vec![stream_match("both-rule")]
		);
		// Neither digest nor entries overlapping: no match.
		assert_eq!(
			pipeline.check_stream_rules("s1", "t5", Some("nope"), &["nope".to_string()]),
			Vec::<StreamRuleMatch>::new()
		);
		// `None` digest + no entries matches nothing (no `None`==`None`
		// false positive against digest-less or digest-ful rules).
		assert_eq!(pipeline.check_stream_rules("s1", "t6", None, &[]), Vec::<StreamRuleMatch>::new());
	}

	#[test]
	fn stream_rule_same_name_replaces_and_keeps_last_fired() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(StreamRule {
			name:            "r".to_string(),
			matcher_digest:  None,
			matcher_entries: vec!["a".to_string()],
			injection:       "first".to_string(),
			repeat_gap:      None,
		});
		let hit = pipeline.check_stream_rules("s1", "t1", None, &["a".to_string()]);
		assert_eq!(hit.len(), 1);
		assert_eq!(hit[0].injection, "first");
		// Re-registering the same name replaces in place: still one rule,
		// new matcher/injection, and the fired state carries over.
		pipeline.add_stream_rule(StreamRule {
			name:            "r".to_string(),
			matcher_digest:  None,
			matcher_entries: vec!["b".to_string()],
			injection:       "second".to_string(),
			repeat_gap:      None,
		});
		assert_eq!(pipeline.stream_rules.len(), 1, "same-name registration replaces");
		assert!(
			pipeline
				.check_stream_rules("s1", "t1", None, &["b".to_string()])
				.is_empty()
		);
		assert!(
			pipeline
				.check_stream_rules("s1", "t1", None, &["a".to_string()])
				.is_empty()
		);
		pipeline.reset_session("s1");
		let hit = pipeline.check_stream_rules("s1", "t2", None, &["b".to_string()]);
		assert_eq!(hit.len(), 1);
		assert_eq!(hit[0].injection, "second", "replacement rule fires with new injection");
	}

	#[test]
	fn stream_rules_once_default_does_not_refire_next_turn() {
		// OMP `ttsr-repeat-mode.test.ts` "1000": `once` fires on the
		// first probing turn only, across four turns (each turn ends
		// via `on_turn_end`, which advances the counter but must not
		// forget the fired rule).
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(stream_rule("entries-rule", None, &["needle"]));
		pipeline.add_stream_rule(stream_rule("digest-rule", Some("d1"), &[]));
		let entries = vec!["needle".to_string()];
		let both = vec![stream_match("entries-rule"), stream_match("digest-rule")];

		assert_eq!(pipeline.check_stream_rules("s1", "t1", Some("d1"), &entries), both);
		// Same turn again: consumed.
		assert!(
			pipeline
				.check_stream_rules("s1", "t1", Some("d1"), &entries)
				.is_empty()
		);
		for (ended_turn, probing_turn) in [("t1", "t2"), ("t2", "t3"), ("t3", "t4")] {
			end_turn(&pipeline, "s1", ended_turn);
			assert!(
				pipeline
					.check_stream_rules("s1", probing_turn, Some("d1"), &entries)
					.is_empty(),
				"once rule must not refire on {probing_turn}"
			);
		}
	}

	#[test]
	fn empty_pipeline_predicates_and_noop_dispatch() {
		let mut pipeline = HookPipeline::new();
		assert!(pipeline.is_empty());
		assert!(!pipeline.has_tool_hooks());
		assert!(HookPipeline::default().is_empty());

		let mut arguments = json!({ "path": "a.rs" });
		let mut call = BeforeToolCall {
			session_id: "s1",
			turn_id:    "t1",
			call_id:    "c1",
			tool:       "read",
			arguments:  &mut arguments,
			subjects:   Vec::new(),
		};
		assert_eq!(pipeline.before_tool_call(&mut call), HookDecision::Continue);
		assert!(
			pipeline
				.check_stream_rules("s1", "t1", Some("d1"), &[])
				.is_empty()
		);
		pipeline.on_turn_start(&TurnStartEvent {
			session_id: "s1",
			turn_id:    "t1",
			model:      "m1",
		});

		// Observers alone are not tool hooks; stream rules alone
		// are not either.
		pipeline.add_observer(Arc::new(NoopObserver));
		assert!(!pipeline.is_empty());
		assert!(!pipeline.has_tool_hooks());

		let mut rules_only = HookPipeline::new();
		rules_only.add_stream_rule(stream_rule("digest-rule", Some("d1"), &[]));
		assert!(!rules_only.is_empty());
		assert!(!rules_only.has_tool_hooks());

		// Default-method mutators/gates still count as tool hooks.
		rules_only.add_mutator(Arc::new(NoopMutator));
		assert!(rules_only.has_tool_hooks());

		let mut gate_only = HookPipeline::new();
		gate_only.add_gate(Arc::new(NoopGate));
		assert!(gate_only.has_tool_hooks());
	}

	#[test]
	fn stream_rules_after_gap_refires_after_gap_completed_turns() {
		// OMP `ttsr-repeat-mode.test.ts` "1001": `after-gap` with
		// gap 3 fires on probing turns 1 and 4 only — the counter
		// must advance 3 completed turns since the first fire.
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(StreamRule {
			repeat_gap: Some(3),
			..stream_rule("entries-rule", None, &["needle"])
		});
		let entries = vec!["needle".to_string()];
		let fired = vec![stream_match("entries-rule")];

		assert_eq!(pipeline.check_stream_rules("s1", "t1", None, &entries), fired);
		// Same turn: at most once per turn.
		assert!(
			pipeline
				.check_stream_rules("s1", "t1", None, &entries)
				.is_empty()
		);
		end_turn(&pipeline, "s1", "t1");
		assert!(
			pipeline
				.check_stream_rules("s1", "t2", None, &entries)
				.is_empty()
		);
		end_turn(&pipeline, "s1", "t2");
		assert!(
			pipeline
				.check_stream_rules("s1", "t3", None, &entries)
				.is_empty()
		);
		end_turn(&pipeline, "s1", "t3");
		assert_eq!(pipeline.check_stream_rules("s1", "t4", None, &entries), fired);
		assert!(
			pipeline
				.check_stream_rules("s1", "t4", None, &entries)
				.is_empty()
		);
	}

	#[test]
	fn stream_rules_are_isolated_per_session() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(StreamRule {
			repeat_gap: Some(2),
			..stream_rule("entries-rule", None, &["needle"])
		});
		let entries = vec!["needle".to_string()];
		let fired = vec![stream_match("entries-rule")];

		assert_eq!(pipeline.check_stream_rules("s1", "t1", None, &entries), fired);
		// A second session has its own counter and fired record.
		assert_eq!(pipeline.check_stream_rules("s2", "t1", None, &entries), fired);
		// Only s1's turns complete: s1 refires after its gap while s2
		// (no completed turns since firing) stays suppressed.
		end_turn(&pipeline, "s1", "t1");
		assert!(
			pipeline
				.check_stream_rules("s1", "t2", None, &entries)
				.is_empty()
		);
		end_turn(&pipeline, "s1", "t2");
		assert_eq!(pipeline.check_stream_rules("s1", "t3", None, &entries), fired);
		assert!(
			pipeline
				.check_stream_rules("s2", "t2", None, &entries)
				.is_empty()
		);
	}

	#[test]
	fn stream_rules_reset_session_clears_only_that_session() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(stream_rule("once-rule", None, &["needle"]));
		pipeline.add_stream_rule(StreamRule {
			repeat_gap: Some(3),
			..stream_rule("gap-rule", None, &["needle"])
		});
		let entries = vec!["needle".to_string()];
		let both = vec![stream_match("once-rule"), stream_match("gap-rule")];

		assert_eq!(pipeline.check_stream_rules("s1", "t1", None, &entries), both);
		assert_eq!(pipeline.check_stream_rules("s2", "t1", None, &entries), both);
		// `reset_buffer` is a documented no-op here: repeat state stays.
		pipeline.reset_buffer();
		assert!(
			pipeline
				.check_stream_rules("s1", "t1", None, &entries)
				.is_empty()
		);
		// Resetting an unknown session is harmless.
		pipeline.reset_session("s9");
		pipeline.reset_session("s1");
		assert_eq!(pipeline.check_stream_rules("s1", "t1", None, &entries), both);
		// s2's fired record is untouched by s1's reset.
		assert!(
			pipeline
				.check_stream_rules("s2", "t1", None, &entries)
				.is_empty()
		);
	}

	#[test]
	fn stream_rules_session_state_evicts_oldest_session_beyond_cap() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(stream_rule("entries-rule", None, &["needle"]));
		let entries = vec!["needle".to_string()];

		// One more session than the cap, with no turn-end notifications.
		for index in 0..=MAX_STREAM_SESSIONS {
			let session_id = format!("s{index}");
			assert_eq!(
				pipeline.check_stream_rules(&session_id, "t1", None, &entries),
				vec![stream_match("entries-rule")],
				"session {session_id} must fire once"
			);
		}
		let newest = format!("s{MAX_STREAM_SESSIONS}");
		assert!(
			pipeline
				.check_stream_rules(&newest, "t1", None, &entries)
				.is_empty(),
			"newest session stays consumed"
		);
		// The oldest session was evicted by the cap, so it refires.
		assert_eq!(pipeline.check_stream_rules("s0", "t1", None, &entries), vec![stream_match(
			"entries-rule"
		)]);
	}
}
