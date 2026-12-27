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
//!   `(session_id, turn_id)` — in-memory only, scoped to this pipeline instance
//!   (the limit resets when the pipeline is dropped). The fired-set is
//!   bounded: a turn's entries drop at `on_turn_end`, and at most the most
//!   recent 64 session-turn keys are retained when an end is missed.
//!   PR 2.4 wires the durable
//!   `ttsr_injection` journaling into `turn_loop.rs`; this module does not
//!   journal yet.
//!
//! An empty pipeline is a no-op everywhere (`before_tool_call`
//! returns [`HookDecision::Continue`]). Portable by construction:
//! `std` plus `crate::domain`/`crate::ports` types only — no Android,
//! JNI, HTTP, SQLite, `fastproot`, or `pi-agent` dependencies.

use std::{
	collections::{HashSet, VecDeque},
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
	pub request:    &'a mut ModelRequest<'static>,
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
/// unique within a pipeline — the once-per-`(session_id,
/// turn_id)` limit is keyed by name. `injection` is handed back in
/// the [`StreamRuleMatch`] for the caller to insert; PR 2.4
/// journals it as `ttsr_injection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRule {
	pub name:            String,
	pub matcher_digest:  Option<String>,
	pub matcher_entries: Vec<String>,
	pub injection:       String,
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
/// fired-set is a `Mutex`, so a pipeline can be shared across
/// sessions/turns. The L3 once-limit is per pipeline instance and
/// in-memory only (see the module docs).
#[derive(Default)]
pub struct HookPipeline {
	observers:          Vec<Arc<dyn ObserverHook>>,
	mutators:           Vec<Arc<dyn MutatorHook>>,
	gates:              Vec<Arc<dyn GateHook>>,
	stream_rules:       Vec<StreamRule>,
	fired_stream_rules: Mutex<FiredStreamRules>,
}

/// Hard cap on `(session_id, turn_id)` keys retained in the L3
/// fired-set: entries for a turn are dropped at `on_turn_end`, and
/// the cap bounds the set when an end notification is missed.
const MAX_FIRED_STREAM_TURNS: usize = 64;

/// Bounded L3 fired-set: fired `(session, turn, rule)` entries plus
/// the insertion-ordered session-turn keys backing the cap, so the
/// oldest turn's entries evict first.
#[derive(Default)]
struct FiredStreamRules {
	entries: HashSet<(String, String, String)>,
	turns:   VecDeque<(String, String)>,
}

impl FiredStreamRules {
	fn record_turn(&mut self, session_id: &str, turn_id: &str) {
		let key = (session_id.to_owned(), turn_id.to_owned());
		if self.turns.iter().any(|turn| turn == &key) {
			return;
		}
		self.turns.push_back(key);
		while self.turns.len() > MAX_FIRED_STREAM_TURNS {
			let Some(evicted) = self.turns.pop_front() else {
				break;
			};
			self.entries
				.retain(|(session, turn, _)| (session, turn) != (&evicted.0, &evicted.1));
		}
	}

	fn forget_turn(&mut self, session_id: &str, turn_id: &str) {
		self.turns.retain(|(session, turn)| session != session_id || turn != turn_id);
		self.entries.retain(|(session, turn, _)| session != session_id || turn != turn_id);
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

	pub fn add_stream_rule(&mut self, rule: StreamRule) {
		self.stream_rules.push(rule);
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
		// Drop this turn's fired-set entries so the bounded set only
		// retains live turns (plus the hard cap for missed ends).
		self.fired_stream_rules
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.forget_turn(event.session_id, event.turn_id);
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

	/// Mutators revise `call.arguments` in order, then gates judge
	/// the final arguments in order; the first `Block` wins and
	/// later gates are not consulted.
	pub fn before_tool_call(&self, call: &mut BeforeToolCall<'_>) -> HookDecision {
		for mutator in &self.mutators {
			mutator.before_tool_call(call);
		}
		let event = ToolGateEvent {
			session_id: call.session_id,
			turn_id:    call.turn_id,
			call_id:    call.call_id,
			tool:       call.tool,
			arguments:  &*call.arguments,
		};
		for gate in &self.gates {
			let decision = gate.before_tool_call(&event);
			if matches!(decision, HookDecision::Block { .. }) {
				return decision;
			}
		}
		HookDecision::Continue
	}

	pub fn after_tool_call(&self, call: &mut AfterToolCall<'_>) {
		for mutator in &self.mutators {
			mutator.after_tool_call(call);
		}
	}

	/// L3 check for one streamed unit: a rule matches when
	/// `matcher_digest` equals the rule's digest (both `Some`) or
	/// any provided entry equals one of the rule's entries. Each
	/// matching rule fires at most once per `(session_id,
	/// turn_id)` — repeat checks in the same turn return nothing
	/// for that rule, while a new turn or session refires it. The
	/// fired-set is in-memory and per pipeline instance; PR 2.4
	/// adds `ttsr_injection` journaling on top of the matches.
	/// Results are in rule registration order.
	pub fn check_stream_rules(
		&self,
		session_id: &str,
		turn_id: &str,
		matcher_digest: Option<&str>,
		matcher_entries: &[String],
	) -> Vec<StreamRuleMatch> {
		if self.stream_rules.is_empty() {
			return Vec::new();
		}
		let mut fired = self
			.fired_stream_rules
			.lock()
			.unwrap_or_else(PoisonError::into_inner);
		let mut matches = Vec::new();
		let mut inserted = false;
		for rule in &self.stream_rules {
			if !stream_rule_matches(rule, matcher_digest, matcher_entries) {
				continue;
			}
			let key = (session_id.to_owned(), turn_id.to_owned(), rule.name.clone());
			if fired.entries.insert(key) {
				inserted = true;
				matches.push(StreamRuleMatch {
					rule:      rule.name.clone(),
					injection: rule.injection.clone(),
				});
			}
		}
		if inserted {
			fired.record_turn(session_id, turn_id);
		}
		matches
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

	fn test_request() -> ModelRequest<'static> {
		ModelRequest {
			model:               "orig-model".to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![Message::user("hi")]),
			first_user_override: None,
			tools:               Cow::Borrowed(&[]),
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
		}
	}

	fn stream_match(rule: &str) -> StreamRuleMatch {
		StreamRuleMatch { rule: rule.to_string(), injection: format!("inject-{rule}") }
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
		};
		assert_eq!(pipeline.before_tool_call(&mut call), HookDecision::Continue);
		assert_eq!(arguments["path"], json!("mutated"));
		assert_eq!(*log.lock().unwrap(), vec!["gate-a:mutated".to_string()]);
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
		// ...or on an entry alone.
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
	fn stream_rules_fire_once_per_rule_per_session_and_turn() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(stream_rule("entries-rule", None, &["needle"]));
		pipeline.add_stream_rule(stream_rule("digest-rule", Some("d1"), &[]));
		let entries = vec!["needle".to_string()];
		let both = vec![stream_match("entries-rule"), stream_match("digest-rule")];

		assert_eq!(pipeline.check_stream_rules("s1", "t1", Some("d1"), &entries), both);
		// Same rule, same (session, turn): consumed.
		assert_eq!(
			pipeline.check_stream_rules("s1", "t1", Some("d1"), &entries),
			Vec::<StreamRuleMatch>::new()
		);
		// A new turn refires; a new session refires.
		assert_eq!(pipeline.check_stream_rules("s1", "t2", Some("d1"), &entries), both);
		assert_eq!(pipeline.check_stream_rules("s2", "t1", Some("d1"), &entries), both);
		assert_eq!(
			pipeline.check_stream_rules("s2", "t1", Some("d1"), &entries),
			Vec::<StreamRuleMatch>::new()
		);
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
	fn stream_rules_refire_after_turn_end_clears_fired_set() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(stream_rule("entries-rule", None, &["needle"]));
		let entries = vec!["needle".to_string()];

		assert_eq!(pipeline.check_stream_rules("s1", "t1", None, &entries), vec![stream_match(
			"entries-rule"
		)]);
		assert!(pipeline.check_stream_rules("s1", "t1", None, &entries).is_empty());
		// Turn end drops the turn's entries: the same (session, turn)
		// fires again instead of staying consumed forever.
		pipeline.on_turn_end(&TurnEndEvent {
			session_id: "s1",
			turn_id:    "t1",
			status:     TurnStatus::Completed,
			error:      None,
			reason:     None,
		});
		assert_eq!(pipeline.check_stream_rules("s1", "t1", None, &entries), vec![stream_match(
			"entries-rule"
		)]);
	}

	#[test]
	fn stream_rules_fired_set_evicts_oldest_turn_beyond_cap() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(stream_rule("entries-rule", None, &["needle"]));
		let entries = vec!["needle".to_string()];

		// One more turn than the cap, with no turn-end notifications.
		for index in 0..=MAX_FIRED_STREAM_TURNS {
			let turn_id = format!("t{index}");
			assert_eq!(
				pipeline.check_stream_rules("s1", &turn_id, None, &entries),
				vec![stream_match("entries-rule")],
				"turn {turn_id} must fire once"
			);
		}
		let newest = format!("t{}", MAX_FIRED_STREAM_TURNS);
		assert!(
			pipeline.check_stream_rules("s1", &newest, None, &entries).is_empty(),
			"newest turn stays consumed"
		);
		// The oldest turn was evicted by the cap, so it refires.
		assert_eq!(pipeline.check_stream_rules("s1", "t0", None, &entries), vec![stream_match(
			"entries-rule"
		)]);
	}
}
