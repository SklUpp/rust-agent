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
	collections::{HashMap, HashSet, VecDeque},
	sync::{
		Arc, Mutex, PoisonError,
		atomic::{AtomicBool, Ordering},
	},
	time::Duration,
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value, json};
use sha2::{Digest, Sha256};

use crate::{
	config::AppConfig,
	domain::{ApiError, ApprovalPrompt, ApprovalTier, Message, ModelRequest, TurnStatus},
	ports::{
		ApprovalDecision, ApprovalPort, CancelSignal, Shell, ShellOutput, ToolExecution, Workspace,
	},
	secrets::redact_json_value,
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
	/// Notified right before a compaction computes its cut, while the
	/// single-flight [`crate::compaction::CompactionGuard`] is held.
	fn on_pre_compact(&self, _event: &PreCompactEvent<'_>) {}
}

/// Cleanup hook invoked when a session's transient state is re-armed
/// (compaction, rewind, or explicit reset). Project-hook runtime state
/// clears through the same fan-out as the L3 stream-rule state.
pub trait SessionResetter: Send + Sync {
	fn reset_session(&self, _session_id: &str) {}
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
	pub session_id:  &'a str,
	pub turn_id:     &'a str,
	pub status:      TurnStatus,
	pub error:       Option<&'a ApiError>,
	/// Human-readable stop cause when the engine has one (cancellation,
	/// max steps, ...), or `None` when the status alone names it.
	pub stop_reason: Option<&'a str>,
}

/// Payload for [`ObserverHook::on_pre_compact`].
#[derive(Debug)]
pub struct PreCompactEvent<'a> {
	pub session_id: &'a str,
	pub turn_id:    &'a str,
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
pub struct HookPipeline {
	observers:          Vec<Arc<dyn ObserverHook>>,
	mutators:           Vec<Arc<dyn MutatorHook>>,
	gates:              Vec<Arc<dyn GateHook>>,
	stream_rules:       Vec<StreamRule>,
	fired_stream_rules: Mutex<FiredStreamRules>,
	resetters:          Vec<Arc<dyn SessionResetter>>,
	enabled:            AtomicBool,
	project:            Option<Arc<ProjectHooks>>,
}

impl Default for HookPipeline {
	fn default() -> Self {
		Self {
			observers:          Vec::new(),
			mutators:           Vec::new(),
			gates:              Vec::new(),
			stream_rules:       Vec::new(),
			fired_stream_rules: Mutex::new(FiredStreamRules::default()),
			resetters:          Vec::new(),
			enabled:            AtomicBool::new(true),
			project:            None,
		}
	}
}

/// Hard cap on sessions retained in the L3 per-session state: the
/// oldest-inserted session's state evicts first beyond the cap.
const MAX_STREAM_SESSIONS: usize = 64;

/// Per-session L3 repeat state: completed-turn counter (advanced by
/// `on_turn_end`) plus, per rule name, the counter value at its last
/// fire.
#[derive(Default, Clone)]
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
#[derive(Default, Clone)]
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

	/// Register a session-rearm callback invoked by [`Self::reset_session`].
	pub fn add_session_resetter(&mut self, resetter: Arc<dyn SessionResetter>) {
		self.resetters.push(resetter);
	}

	/// Emergency kill-switch: when `false` every hook layer (observers,
	/// mutators, gates, stream rules, project hooks) is skipped while
	/// counters/reset state keep updating so re-enable is consistent.
	pub fn set_enabled(&self, enabled: bool) {
		self.enabled.store(enabled, Ordering::SeqCst);
	}

	#[must_use]
	pub fn is_enabled(&self) -> bool {
		self.enabled.load(Ordering::SeqCst)
	}

	#[must_use]
	pub fn has_project_hooks(&self) -> bool {
		self.project.is_some()
	}

	/// Compose an agent pipeline with a project-hook runtime. Agent
	/// hooks stay first; project stream rules register after them so
	/// `add_stream_rule`'s replace-by-name lets an agent rule shadow a
	/// project rule of the same name.
	#[must_use]
	pub fn compose_with_project(&self, project: Arc<ProjectHooks>) -> Self {
		let mut merged = Self {
			observers:          self.observers.clone(),
			mutators:           self.mutators.clone(),
			gates:              self.gates.clone(),
			stream_rules:       self.stream_rules.clone(),
			fired_stream_rules: Mutex::new(FiredStreamRules::default()),
			resetters:          self.resetters.clone(),
			enabled:            AtomicBool::new(self.is_enabled()),
			project:            None,
		};
		for rule in project.stream_rules() {
			// Agent rules registered first keep precedence: a project
			// rule with the same name is skipped rather than replacing
			// the agent rule.
			if merged
				.stream_rules
				.iter()
				.any(|existing| existing.name == rule.name)
			{
				continue;
			}
			merged.add_stream_rule(rule);
		}
		merged.add_session_resetter(Arc::clone(&project) as Arc<dyn SessionResetter>);
		merged.project = Some(project);
		merged
	}

	/// Per-session fork: same executors/rules, but a fresh enabled
	/// flag and fresh L3 fired-state, so one session's kill-switch
	/// (`hooks.set_enabled`) or stream-rule consumption never leaks
	/// into another session sharing the base pipeline.
	#[must_use]
	pub fn forked_for_session(&self) -> Self {
		Self {
			observers:          self.observers.clone(),
			mutators:           self.mutators.clone(),
			gates:              self.gates.clone(),
			stream_rules:       self.stream_rules.clone(),
			fired_stream_rules: Mutex::new(FiredStreamRules::default()),
			resetters:          self.resetters.clone(),
			enabled:            AtomicBool::new(self.is_enabled()),
			project:            self.project.clone(),
		}
	}

	/// Fork of `new_base` preserving this pipeline's per-session
	/// state (composed project hooks, enabled kill-switch, fired
	/// stream-rule state). Used when the host installs a new base
	/// pipeline after sessions opened: children spawned afterwards
	/// see the new base without losing the parent's composition.
	pub fn reforked_on(&self, new_base: &HookPipeline) -> Self {
		// Project composition merges rules/resetters INTO the
		// vectors (compose_with_project), so re-forking the new
		// base plain would silently drop them: recompose instead.
		let mut fresh = match &self.project {
			Some(project) => new_base.compose_with_project(Arc::clone(project)),
			None => new_base.forked_for_session(),
		};
		fresh.enabled = AtomicBool::new(self.is_enabled());
		fresh.fired_stream_rules = Mutex::new(
			self
				.fired_stream_rules
				.lock()
				.unwrap_or_else(std::sync::PoisonError::into_inner)
				.clone(),
		);
		fresh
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
			&& self.project.is_none()
	}

	/// Any mutators or gates registered (observers and stream
	/// rules do not count). The engine uses this to skip the
	/// pre-dispatch hook pass entirely on the hot path.
	#[must_use]
	pub fn has_tool_hooks(&self) -> bool {
		!self.mutators.is_empty() || !self.gates.is_empty()
	}

	pub fn on_turn_start(&self, event: &TurnStartEvent<'_>) {
		if !self.is_enabled() {
			return;
		}
		if let Some(project) = &self.project {
			project.on_turn_start(event.session_id);
		}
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
		if let Some(project) = &self.project {
			project.reset_turn_reminds(event.session_id);
		}
		if !self.is_enabled() {
			return;
		}
		for observer in &self.observers {
			observer.on_turn_end(event);
		}
	}

	pub fn on_tool_result(&self, event: &ToolResultEvent<'_>) {
		if !self.is_enabled() {
			return;
		}
		for observer in &self.observers {
			observer.on_tool_result(event);
		}
	}

	/// L0 pre-compaction notification (called under the compaction guard,
	/// before the cut is computed).
	pub fn on_pre_compact(&self, event: &PreCompactEvent<'_>) {
		if !self.is_enabled() {
			return;
		}
		for observer in &self.observers {
			observer.on_pre_compact(event);
		}
	}

	pub fn before_model_call(&self, call: &mut BeforeModelCall<'_>) {
		if !self.is_enabled() {
			return;
		}
		for mutator in &self.mutators {
			mutator.before_model_call(call);
		}
	}

	/// L1 only: run every mutator in registration order on
	/// `call.arguments` (each sees the previous mutators' revisions).
	/// Split from gates so parallel `Shared` batches can interleave
	/// `prepare_*_call`/`Policy` between mutation and gating.
	pub fn run_before_mutators(&self, call: &mut BeforeToolCall<'_>) {
		if !self.is_enabled() {
			return;
		}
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
		if !self.is_enabled() {
			return HookDecision::Continue;
		}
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
		if !self.is_enabled() {
			return;
		}
		for mutator in &self.mutators {
			mutator.after_tool_call(call);
		}
	}

	/// Async project-hook PreToolUse evaluation. Runs after the agent
	/// sync layers (agent before project); returns `Block` for deny/
	/// deny_glob/ask-denied/shell-exit-2 unless `soft_mode` downgraded
	/// it to a tail hint.
	pub async fn project_pre_tool(
		&self,
		session_id: &str,
		turn_id: &str,
		call_id: &str,
		tool: &str,
		arguments: &Value,
		cancel: &CancelSignal,
	) -> HookDecision {
		if !self.is_enabled() {
			return HookDecision::Continue;
		}
		let Some(project) = &self.project else {
			return HookDecision::Continue;
		};
		project
			.pre_tool(session_id, turn_id, call_id, tool, arguments, cancel)
			.await
	}

	/// Async project-hook PostToolUse evaluation: appends inject/shell
	/// hints to the tail of the tool result (never messages[0]).
	pub async fn project_post_tool(
		&self,
		session_id: &str,
		turn_id: &str,
		call_id: &str,
		tool: &str,
		arguments: &Value,
		execution: &mut ToolExecution,
		cancel: &CancelSignal,
	) {
		if !self.is_enabled() {
			return;
		}
		if let Some(project) = &self.project {
			project
				.post_tool(session_id, turn_id, call_id, tool, arguments, execution, cancel)
				.await;
		}
	}

	/// Drop queued PreToolUse pending hints for one call without
	/// firing PostToolUse (used when the call never executed).
	pub fn project_drain_pending_hints(&self, session_id: &str, call_id: &str) {
		if let Some(project) = &self.project {
			project.drain_pending_hints(session_id, call_id);
		}
	}

	/// Fire project `Stop` rules at turn end (non-blocking hints/warns).
	pub async fn project_stop(
		&self,
		session_id: &str,
		turn_id: &str,
		stop_reason: Option<&str>,
		cancel: &CancelSignal,
	) {
		if !self.is_enabled() {
			return;
		}
		if let Some(project) = &self.project {
			project.stop(session_id, turn_id, stop_reason, cancel).await;
		}
	}

	/// Fire project `PreCompact` rules under the compaction guard.
	pub async fn project_pre_compact(&self, session_id: &str, turn_id: &str, cancel: &CancelSignal) {
		if !self.is_enabled() {
			return;
		}
		if let Some(project) = &self.project {
			project.pre_compact(session_id, turn_id, cancel).await;
		}
	}

	/// Append queued project hint injections (`Stop`/`PreCompact`/soft
	/// hints) to the tail of the model request messages, never to
	/// `messages[0]`.
	pub fn project_prepare_request(&self, session_id: &str, request: &mut ModelRequest) {
		if !self.is_enabled() {
			return;
		}
		if let Some(project) = &self.project {
			project.prepare_request(session_id, request);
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
		if !self.is_enabled() || self.stream_rules.is_empty() {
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
		for resetter in &self.resetters {
			resetter.reset_session(session_id);
		}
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

/// Declarative project hooks file schema (`.aragent/hooks/hooks.json`, v1).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookFileConfig {
	#[serde(default = "default_hooks_version")]
	pub version: u32,
	#[serde(default)]
	pub hooks:   Vec<HookEntry>,
}

fn default_hooks_version() -> u32 {
	1
}

/// One project hook rule. `action` is required for event rules and absent
/// for `StreamRule` entries (which carry the stream-rule fields directly).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookEntry {
	pub event:           String,
	#[serde(default)]
	pub name:            Option<String>,
	#[serde(default)]
	pub matcher:         Option<HookMatcher>,
	#[serde(default)]
	pub action:          Option<HookAction>,
	#[serde(default)]
	pub matcher_digest:  Option<String>,
	#[serde(default)]
	pub matcher_entries: Vec<String>,
	#[serde(default)]
	pub injection:       Option<String>,
	#[serde(default)]
	pub repeat_gap:      Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HookMatcher {
	#[serde(default)]
	pub tool: Option<ToolMatcher>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ToolMatcher {
	One(String),
	Many(Vec<String>),
}

impl ToolMatcher {
	fn matches(&self, tool: &str) -> bool {
		match self {
			Self::One(name) => name == "*" || name == tool,
			Self::Many(names) => names.iter().any(|name| name == "*" || name == tool),
		}
	}
}

/// v1 project-hook actions. `rewrite_args` is deliberately absent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HookAction {
	Allow,
	Deny {
		#[serde(default)]
		reason: Option<String>,
	},
	DenyGlob {
		#[serde(default, alias = "globs")]
		paths:  Vec<String>,
		#[serde(default)]
		reason: Option<String>,
	},
	Ask {
		#[serde(default)]
		reason: Option<String>,
	},
	Inject {
		#[serde(default)]
		text: String,
	},
	Shell {
		command:    String,
		#[serde(default)]
		timeout_ms: Option<u64>,
		#[serde(default)]
		on_error:   Option<String>,
	},
}

/// Visible project-hook diagnostic (untrusted/broken file or shell warning).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookWarning {
	pub code:    String,
	pub message: String,
}

impl HookWarning {
	#[must_use]
	pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
		Self { code: code.into(), message: message.into() }
	}
}

/// Outcome of the host-side project-hook load/trust check.
#[derive(Debug, Clone)]
pub struct ProjectHooksLoad {
	/// `None` when the file is absent, broken, or untrusted (whole-file
	/// block incl. declarative inject). `Some` only for a trusted parse.
	pub project:       Option<HookFileConfig>,
	pub warnings:      Vec<HookWarning>,
	/// Full-file SHA-256 over hooks.json + local script bytes, used to
	/// surface the non-persistent `NextSession` pending marker.
	pub snapshot_hash: Option<String>,
}

/// Host port that reads `.aragent/hooks/hooks.json` through the
/// [`Workspace`] port, verifies SHA-256 trust in host `local_state`, and
/// reports visible warnings. The engine never touches the filesystem.
#[async_trait]
pub trait ProjectHooksLoader: Send + Sync {
	async fn load_project_hooks(
		&self,
		workspace: &Arc<dyn Workspace>,
		config: &AppConfig,
	) -> ProjectHooksLoad;

	/// Whether the current hooks snapshot differs from `snapshot_hash`
	/// (non-persistent `NextSession` badge probe).
	async fn project_hooks_changed(
		&self,
		_workspace: &Arc<dyn Workspace>,
		_snapshot_hash: &str,
	) -> bool {
		false
	}

	/// Persist an explicit user trust approval for the snapshot the
	/// session displayed (`expected_hash`, the hash shown in the
	/// untrusted warning). Returns true only when the current valid,
	/// unbroken snapshot still hashes to `expected_hash` and the
	/// record was written; hosts without trust storage keep the
	/// default `false`.
	async fn trust_project_hooks(
		&self,
		_workspace: &Arc<dyn Workspace>,
		_config: &AppConfig,
		_expected_hash: &str,
	) -> bool {
		false
	}
}

/// Parse and validate a v1 hooks.json document.
pub fn parse_hook_file(bytes: &[u8]) -> Result<HookFileConfig, String> {
	let config: HookFileConfig =
		serde_json::from_slice(bytes).map_err(|error| format!("invalid hooks.json: {error}"))?;
	if config.version != 1 {
		return Err(format!("unsupported hooks.json version {} (expected 1)", config.version));
	}
	for (index, entry) in config.hooks.iter().enumerate() {
		let event = entry.event.trim();
		match event {
			"StreamRule" => {
				if entry
					.name
					.as_deref()
					.is_none_or(|name| name.trim().is_empty())
				{
					return Err(format!("hook[{index}] StreamRule requires a name"));
				}
				if entry
					.injection
					.as_deref()
					.is_none_or(|text| text.trim().is_empty())
				{
					return Err(format!("hook[{index}] StreamRule requires an injection"));
				}
			},
			"PreToolUse" | "PostToolUse" | "Stop" | "PreCompact" => {
				let Some(action) = &entry.action else {
					return Err(format!("hook[{index}] ({event}) requires an action"));
				};
				match action {
					HookAction::DenyGlob { paths, .. } if paths.is_empty() => {
						return Err(format!("hook[{index}] deny_glob requires paths"));
					},
					HookAction::Shell { command, .. } if command.trim().is_empty() => {
						return Err(format!("hook[{index}] shell requires a command"));
					},
					HookAction::Inject { text } if text.trim().is_empty() => {
						return Err(format!("hook[{index}] inject requires text"));
					},
					_ => {},
				}
			},
			_ => return Err(format!("hook[{index}] unknown event '{event}'")),
		}
	}
	Ok(config)
}

/// Workspace-relative local script paths referenced by shell actions.
///
/// Tokenization is deliberately permissive (the trust hash must
/// cover every script the shell may read, at the cost of hashing a
/// few extra files): split on whitespace and shell separators
/// (`;|&()<>`), trim quotes and `$`/`{}` wrappers, strip leading
/// `./`, `$PWD/` and `${PWD}/`, then take any token containing
/// `.aragent/hooks/` from that substring on. Workspace-relative
/// script tokens OUTSIDE the hooks dir (`scripts/check.sh`,
/// `tools/lint.py`) are collected too: otherwise a trusted hooks.json
/// invoking them would keep its trust after the agent rewrites the
/// script. Bare script filenames (`check.sh`) are also collected
/// when the command references the hooks directory at all
/// (`cd .aragent/hooks && sh check.sh`). `..` segments and absolute
/// paths are rejected (host paths outside the workspace are not
/// agent-writable). Scripts that in turn source other files are a
/// documented residual: only direct references hash.
#[must_use]
pub fn local_script_paths(config: &HookFileConfig) -> Vec<String> {
	const HOOKS_DIR: &str = ".aragent/hooks";
	const PREFIX: &str = ".aragent/hooks/";
	const SCRIPT_EXTS: [&str; 8] = ["sh", "bash", "zsh", "py", "js", "rb", "pl", "php"];
	let is_script = |token: &str| -> bool {
		token.rsplit_once('.').is_some_and(|(stem, ext)| {
			!stem.is_empty()
				&& SCRIPT_EXTS
					.iter()
					.any(|allowed| ext.eq_ignore_ascii_case(allowed))
		})
	};
	let mut paths: Vec<String> = Vec::new();
	let mut push = |candidate: &str| {
		let candidate = candidate.trim_start_matches("./");
		if candidate.is_empty()
			|| candidate.starts_with('/')
			|| candidate.starts_with('~')
			|| candidate.contains("://")
		{
			return;
		}
		// Normalize `./` and `//` segments instead of rejecting them:
		// `scripts/./check.sh` and `.aragent/hooks//check.sh` must
		// still hash-cover the script they name.
		let normalized: Vec<&str> = candidate
			.split('/')
			.filter(|segment| !segment.is_empty() && *segment != ".")
			.collect();
		if normalized.is_empty() || normalized.iter().any(|segment| *segment == "..") {
			return;
		}
		let candidate = normalized.join("/");
		if paths.iter().any(|seen| seen == &candidate) {
			return;
		}
		paths.push(candidate);
	};
	for entry in &config.hooks {
		let Some(HookAction::Shell { command, .. }) = &entry.action else {
			continue;
		};
		// Token separators include shell control operators, subshell
		// parentheses and backtick command substitution. Quotes are
		// trimmed per token so `sh ".aragent/hooks/a.sh"` enumerates
		// the same path as the unquoted form.
		let is_separator = |ch: char| {
			ch.is_whitespace() || matches!(ch, ';' | '|' | '&' | '(' | ')' | '<' | '>' | '`')
		};
		let tokens: Vec<&str> = command
			.split(is_separator)
			.map(normalize_script_token)
			.filter(|token| !token.is_empty())
			.collect();
		// A bare script after `cd .aragent/hooks && sh check.sh` is
		// only attributable to the hooks dir when a token names that
		// directory itself (`.aragent/hooks`, with or without a
		// trailing slash), not merely a path with that substring.
		let mentions_hooks_dir = tokens
			.iter()
			.any(|token| *token == HOOKS_DIR || token.starts_with(PREFIX));
		for token in tokens {
			if let Some(pos) = token.find(PREFIX) {
				push(&token[pos..]);
				continue;
			}
			if !is_script(token) {
				continue;
			}
			if token.contains('/') {
				push(token);
			} else if mentions_hooks_dir {
				push(&format!("{PREFIX}{token}"));
			}
		}
	}
	paths.sort();
	paths
}

/// Strip shell quoting/prefix wrappers from one whitespace-split token
/// without allocating: surrounding quotes/backticks, leading `./`,
/// `$PWD/` / `${PWD}/`, and `$`/`{`/`}` parameter punctuation.
fn normalize_script_token(raw: &str) -> &str {
	let mut token = raw.trim_matches(|ch| matches!(ch, '\'' | '"' | '`'));
	loop {
		if let Some(rest) = token.strip_prefix("./") {
			token = rest;
		} else if let Some(rest) = token.strip_prefix("$PWD/") {
			token = rest;
		} else if let Some(rest) = token.strip_prefix("${PWD}/") {
			token = rest;
		} else {
			break;
		}
	}
	token.trim_matches(|ch| matches!(ch, '$' | '{' | '}'))
}

/// Full-file SHA-256 trust hash over the hooks.json bytes plus every
/// referenced local script's bytes (path + length-prefixed payload).
#[must_use]
pub fn hook_trust_hash(hooks_json: &[u8], scripts: &[(String, Vec<u8>)]) -> String {
	let mut hasher = Sha256::new();
	hasher.update(b"aragent.hooks.v1\0");
	hasher.update((hooks_json.len() as u64).to_le_bytes());
	hasher.update(hooks_json);
	let mut sorted: Vec<&(String, Vec<u8>)> = scripts.iter().collect();
	sorted.sort_by(|left, right| left.0.cmp(&right.0));
	for (path, bytes) in sorted {
		hasher.update(path.as_bytes());
		hasher.update([0u8]);
		hasher.update((bytes.len() as u64).to_le_bytes());
		hasher.update(bytes);
	}
	hasher
		.finalize()
		.iter()
		.map(|byte| format!("{byte:02x}"))
		.collect()
}

/// RAII cleanup for a staged hook payload file: normal path calls
/// [`Self::cleanup`] right after the shell finishes; a panic or early
/// return between staging and cleanup still reaches [`Drop`], which
/// spawns the best-effort async removal.
struct StagedPayloadGuard {
	workspace: Arc<dyn Workspace>,
	path:      String,
	cleaned:   bool,
}

impl StagedPayloadGuard {
	fn new(workspace: Arc<dyn Workspace>, path: String) -> Self {
		Self { workspace, path, cleaned: false }
	}

	async fn cleanup(&mut self) {
		if !self.cleaned {
			self.cleaned = true;
			let _ = self.workspace.remove_private_file(&self.path).await;
		}
	}
}

impl Drop for StagedPayloadGuard {
	fn drop(&mut self) {
		if self.cleaned {
			return;
		}
		let workspace = Arc::clone(&self.workspace);
		let path = std::mem::take(&mut self.path);
		if let Ok(handle) = tokio::runtime::Handle::try_current() {
			handle.spawn(async move {
				let _ = workspace.remove_private_file(&path).await;
			});
		}
	}
}

#[derive(Default)]
struct ProjectHookState {
	pending_hints: HashMap<String, Vec<String>>,
	session_hints: HashMap<String, Vec<String>>,
	soft_fired:    HashSet<String>,
	// Per-turn double-remind counts (only used when
	// `soft_double_remind` is on): keyed by
	// `session\0rule-part\0target-or-empty`.
	soft_reminds:  HashMap<String, SoftRemindState>,
}

/// Per-turn reminder state for one soft-hook rule+target:
/// reminders emitted this turn, the canonical target file
/// (`None` for non-file calls), whether a later successful
/// write touched that target, and the call whose result
/// delivered the latest reminder (its own execution predates
/// delivery, so it never counts as touching).
#[derive(Debug, Clone)]
struct SoftRemindState {
	count:        u8,
	target:       Option<String>,
	touched:      bool,
	last_call_id: String,
}

/// Hard cap on soft reminders per target/rule per turn when
/// `hooks.soft_double_remind` is enabled.
const MAX_SOFT_REMINDS: u8 = 2;

fn call_key(session_id: &str, call_id: &str) -> String {
	format!("{session_id}\0{call_id}")
}

fn push_pending_hint(state: &mut ProjectHookState, session_id: &str, call_id: &str, hint: String) {
	if hint.trim().is_empty() {
		return;
	}
	state
		.pending_hints
		.entry(call_key(session_id, call_id))
		.or_default()
		.push(hint);
}

fn push_session_hint(state: &mut ProjectHookState, session_id: &str, hint: String) {
	if hint.trim().is_empty() {
		return;
	}
	state
		.session_hints
		.entry(session_id.to_string())
		.or_default()
		.push(hint);
}

enum ShellHookOutcome {
	Continue { inject: Option<String> },
	Block(String),
	Warn(String),
}

/// Compiled project hooks runtime: declarative rules plus host-gated
/// shell execution through the [`Shell`] port (private host-cache
/// 0600 payload file outside the workspace, delivered via process env
/// — never argv — over a one-shot isolated exec) with bounded timeout
/// and cancellation.
pub struct ProjectHooks {
	config:             HookFileConfig,
	shell:              Arc<dyn Shell>,
	workspace:          Arc<dyn Workspace>,
	approval:           Arc<dyn ApprovalPort>,
	soft_mode:          bool,
	soft_double_remind: bool,
	shell_timeout_ms:   u64,
	state:              Mutex<ProjectHookState>,
}

impl ProjectHooks {
	#[must_use]
	pub fn new(
		config: HookFileConfig,
		shell: Arc<dyn Shell>,
		workspace: Arc<dyn Workspace>,
		approval: Arc<dyn ApprovalPort>,
		soft_mode: bool,
		soft_double_remind: bool,
		shell_timeout_ms: u64,
	) -> Self {
		Self {
			config,
			shell,
			workspace,
			approval,
			soft_mode,
			soft_double_remind,
			shell_timeout_ms: shell_timeout_ms.clamp(100, 30_000),
			state: Mutex::new(ProjectHookState::default()),
		}
	}

	#[must_use]
	pub fn stream_rules(&self) -> Vec<StreamRule> {
		self
			.config
			.hooks
			.iter()
			.filter(|entry| entry.event.trim() == "StreamRule")
			.map(|entry| StreamRule {
				name:            entry.name.clone().unwrap_or_default(),
				matcher_digest:  entry.matcher_digest.clone(),
				matcher_entries: entry.matcher_entries.clone(),
				injection:       entry.injection.clone().unwrap_or_default(),
				repeat_gap:      entry.repeat_gap,
			})
			.collect()
	}

	fn entry_tool_matches(entry: &HookEntry, tool: &str) -> bool {
		entry
			.matcher
			.as_ref()
			.and_then(|matcher| matcher.tool.as_ref())
			.is_none_or(|matcher| matcher.matches(tool))
	}

	fn rule_key(entry: &HookEntry, index: usize, event: &str) -> String {
		entry
			.name
			.clone()
			.filter(|name| !name.trim().is_empty())
			.unwrap_or_else(|| format!("{event}#{index}"))
	}

	/// Primary file target of a call: the first FsRead/FsWrite
	/// subject's canonical path. `None` for missing/non-file
	/// targets (bash/exec, meta tools, scheme-less paths).
	fn soft_target(tool: &str, arguments: &Value) -> Option<String> {
		crate::policy::call_subjects(tool, arguments)
			.into_iter()
			.find_map(|subject| {
				let file_capability = matches!(
					subject.capability,
					crate::policy::Capability::FsRead | crate::policy::Capability::FsWrite
				);
				if file_capability {
					subject.canonical_path.filter(|path| !path.is_empty())
				} else {
					None
				}
			})
	}

	/// Canonical paths a call successfully writes (FsWrite
	/// subjects); used for untouched-target detection.
	fn written_paths(tool: &str, arguments: &Value) -> Vec<String> {
		crate::policy::call_subjects(tool, arguments)
			.into_iter()
			.filter_map(|subject| {
				if subject.capability == crate::policy::Capability::FsWrite {
					subject.canonical_path.filter(|path| !path.is_empty())
				} else {
					None
				}
			})
			.collect()
	}

	fn soft_remind_key(session_id: &str, rule_part: &str, target: Option<&str>) -> String {
		format!("{session_id}\0{rule_part}\0{}", target.unwrap_or(""))
	}

	/// Record one double-remind emission attempt for a
	/// rule+target in the current turn. Returns `true` when a
	/// reminder may be emitted (count below the cap and the
	/// target not touched since the previous reminder).
	fn try_soft_remind(
		state: &mut ProjectHookState,
		session_id: &str,
		rule_part: &str,
		target: Option<String>,
		call_id: &str,
	) -> bool {
		let key = Self::soft_remind_key(session_id, rule_part, target.as_deref());
		let entry = state
			.soft_reminds
			.entry(key)
			.or_insert_with(|| SoftRemindState {
				count:        0,
				target:       target.clone(),
				touched:      false,
				last_call_id: String::new(),
			});
		if entry.touched || entry.count >= MAX_SOFT_REMINDS {
			return false;
		}
		entry.count += 1;
		entry.last_call_id = call_id.to_string();
		true
	}

	/// Drop this session's per-turn double-remind counts so the
	/// next turn may remind again. Legacy single-shot state
	/// (`soft_fired`) is untouched: it re-arms only via
	/// [`SessionResetter::reset_session`].
	pub fn on_turn_start(&self, session_id: &str) {
		self.reset_turn_reminds(session_id);
	}

	fn reset_turn_reminds(&self, session_id: &str) {
		if !self.soft_mode || !self.soft_double_remind {
			return;
		}
		let prefix = format!("{session_id}\0");
		self
			.state
			.lock()
			.unwrap_or_else(PoisonError::into_inner)
			.soft_reminds
			.retain(|key, _| !key.starts_with(&prefix));
	}

	/// Mark tracked remind targets touched by a successful
	/// later write in this turn. The call that delivered the
	/// latest reminder is skipped: its execution predates
	/// delivery of the hint in its tool result.
	fn mark_soft_reminds_touched(
		&self,
		session_id: &str,
		call_id: &str,
		tool: &str,
		arguments: &Value,
	) {
		if !self.soft_mode || !self.soft_double_remind {
			return;
		}
		let written = Self::written_paths(tool, arguments);
		if written.is_empty() {
			return;
		}
		let prefix = format!("{session_id}\0");
		let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
		for (key, remind) in &mut state.soft_reminds {
			if !key.starts_with(&prefix) || remind.last_call_id == call_id {
				continue;
			}
			if remind
				.target
				.as_ref()
				.is_some_and(|target| written.contains(target))
			{
				remind.touched = true;
			}
		}
	}

	fn block_or_soft(
		&self,
		session_id: &str,
		call_id: &str,
		rule_key: &str,
		reason: String,
		tool: &str,
		arguments: &Value,
	) -> HookDecision {
		if !self.soft_mode {
			return HookDecision::Block { reason };
		}
		let hint = format!("[hook hint] {reason}");
		let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
		if self.soft_double_remind {
			let target = Self::soft_target(tool, arguments);
			if Self::try_soft_remind(&mut state, session_id, rule_key, target, call_id) {
				push_pending_hint(&mut state, session_id, call_id, hint);
			}
			return HookDecision::Continue;
		}
		let soft_key = format!("{session_id}\0{rule_key}");
		if state.soft_fired.insert(soft_key) {
			push_pending_hint(&mut state, session_id, call_id, hint);
		}
		HookDecision::Continue
	}

	fn session_soft_hint(&self, session_id: &str, event: &str, rule_key: &str, hint: String) {
		let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
		if self.soft_mode {
			if self.soft_double_remind {
				let rule_part = format!("{event}\0{rule_key}");
				// Session hints carry no call id and no file
				// target: the empty call id never matches a
				// delivering call, so touched detection stays
				// inert for the None target.
				if !Self::try_soft_remind(&mut state, session_id, &rule_part, None, "") {
					return;
				}
			} else {
				let soft_key = format!("{session_id}\0{event}\0{rule_key}");
				if !state.soft_fired.insert(soft_key) {
					return;
				}
			}
		}
		push_session_hint(&mut state, session_id, hint);
	}

	fn glob_hit(paths: &[String], tool: &str, arguments: &Value) -> bool {
		let subjects = crate::policy::call_subjects(tool, arguments);
		subjects.iter().any(|subject| {
			subject.canonical_path.as_deref().is_some_and(|path| {
				paths
					.iter()
					.any(|pattern| crate::policy::glob_matches(pattern, path))
			})
		})
	}

	fn shell_payload(
		event: &str,
		session_id: &str,
		turn_id: &str,
		call_id: &str,
		tool: &str,
		arguments: &Value,
		execution: Option<&ToolExecution>,
	) -> Value {
		let mut map = JsonMap::new();
		map.insert("event".to_string(), json!(event));
		map.insert("session_id".to_string(), json!(session_id));
		map.insert("turn_id".to_string(), json!(turn_id));
		map.insert("call_id".to_string(), json!(call_id));
		map.insert("tool".to_string(), json!(tool));
		map.insert("arguments".to_string(), arguments.clone());
		if let Some(execution) = execution {
			map.insert("ok".to_string(), json!(execution.ok));
			if let Some(content) = &execution.content {
				map.insert("content".to_string(), json!(content));
			}
		}
		redact_json_value(Value::Object(map))
	}

	async fn run_shell_action(
		&self,
		payload: Value,
		command: &str,
		timeout_ms: Option<u64>,
		on_error: Option<&str>,
		cancel: &CancelSignal,
	) -> ShellHookOutcome {
		let payload_text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
		// The payload never lands inside the agent-writable workspace:
		// the host stages it exclusively (0600) in its private cache
		// dir. A staging failure respects on_error (block closes the
		// gate; everything else warns).
		let payload_name = format!("hook-payload-{}.json", crate::unique_id("h"));
		let staged = match self
			.workspace
			.stage_private_file(&payload_name, &payload_text)
			.await
		{
			Ok(path) => path,
			Err(error) => {
				let message = format!("hook payload staging failed: {}", error.message);
				return if matches!(on_error, Some("block")) {
					ShellHookOutcome::Block(message)
				} else {
					ShellHookOutcome::Warn(message)
				};
			},
		};
		let mut guard = StagedPayloadGuard::new(Arc::clone(&self.workspace), staged.clone());
		let timeout = Duration::from_millis(
			timeout_ms
				.unwrap_or(self.shell_timeout_ms)
				.clamp(100, 30_000),
		);
		let cwd = self
			.workspace
			.root()
			.map(|root| root.to_string_lossy().into_owned());
		// Process environment (not a command prefix): `cmd1 && cmd2`
		// sees ARAGENT_HOOK_PAYLOAD_FILE for the whole command, and
		// the one-shot isolated exec never touches the model's
		// persistent shell session.
		let env = [("ARAGENT_HOOK_PAYLOAD_FILE".to_string(), staged)];
		let result = self
			.shell
			.exec_isolated(command, cwd.as_deref(), &env, Some(timeout), cancel.clone())
			.await;
		guard.cleanup().await;
		let output = match result {
			Ok(output) => output,
			Err(error) => {
				let message = if error.code == crate::domain::ErrorCode::Cancelled {
					"hook cancelled".to_string()
				} else {
					format!("hook shell failed: {}", error.message)
				};
				return if matches!(on_error, Some("block")) {
					ShellHookOutcome::Block(message)
				} else {
					ShellHookOutcome::Warn(message)
				};
			},
		};
		Self::interpret_shell_output(output, on_error)
	}

	fn interpret_shell_output(output: ShellOutput, on_error: Option<&str>) -> ShellHookOutcome {
		if output.cancelled {
			return ShellHookOutcome::Warn("hook cancelled".to_string());
		}
		if output.timed_out {
			let message = "hook timed out".to_string();
			return if matches!(on_error, Some("block")) {
				ShellHookOutcome::Block(message)
			} else {
				ShellHookOutcome::Warn(message)
			};
		}
		let stdout = output.stdout.trim();
		let stderr = output.stderr.trim();
		match output.exit_code {
			Some(0) => {
				if !stdout.is_empty()
					&& let Ok(Value::Object(object)) = serde_json::from_str::<Value>(stdout)
				{
					if let Some(decision) = object.get("decision").and_then(Value::as_str) {
						match decision {
							"block" | "deny" => {
								let reason = object
									.get("reason")
									.and_then(Value::as_str)
									.filter(|reason| !reason.trim().is_empty())
									.unwrap_or("blocked by hook");
								return ShellHookOutcome::Block(reason.to_string());
							},
							"allow" | "continue" | "approve" => {
								return ShellHookOutcome::Continue { inject: None };
							},
							_ => {},
						}
					}
					if let Some(inject) = object
						.get("inject")
						.and_then(Value::as_str)
						.or_else(|| object.get("additionalContext").and_then(Value::as_str))
						.or_else(|| object.get("text").and_then(Value::as_str))
					{
						return ShellHookOutcome::Continue { inject: Some(inject.to_string()) };
					}
				}
				ShellHookOutcome::Continue { inject: None }
			},
			Some(2) => {
				let reason = if !stderr.is_empty() {
					stderr.to_string()
				} else if !stdout.is_empty() {
					stdout.to_string()
				} else {
					"blocked by hook".to_string()
				};
				ShellHookOutcome::Block(reason)
			},
			other => {
				let message = if !stderr.is_empty() {
					stderr.to_string()
				} else if !stdout.is_empty() {
					stdout.to_string()
				} else {
					format!(
						"hook exited with code {}",
						other.map_or_else(|| "unknown".to_string(), |code| code.to_string())
					)
				};
				if matches!(on_error, Some("block")) {
					ShellHookOutcome::Block(message)
				} else {
					ShellHookOutcome::Warn(message)
				}
			},
		}
	}

	async fn pre_tool(
		&self,
		session_id: &str,
		turn_id: &str,
		call_id: &str,
		tool: &str,
		arguments: &Value,
		cancel: &CancelSignal,
	) -> HookDecision {
		for (index, entry) in self.config.hooks.iter().enumerate() {
			if entry.event.trim() != "PreToolUse" || !Self::entry_tool_matches(entry, tool) {
				continue;
			}
			let Some(action) = &entry.action else {
				continue;
			};
			let rule_key = Self::rule_key(entry, index, "PreToolUse");
			match action {
				HookAction::Allow => {},
				HookAction::Deny { reason } => {
					let reason = reason
						.clone()
						.filter(|reason| !reason.trim().is_empty())
						.unwrap_or_else(|| "blocked by project hook".to_string());
					let decision =
						self.block_or_soft(session_id, call_id, &rule_key, reason, tool, arguments);
					if matches!(decision, HookDecision::Block { .. }) {
						return decision;
					}
				},
				HookAction::DenyGlob { paths, reason } => {
					if Self::glob_hit(paths, tool, arguments) {
						let reason = reason
							.clone()
							.filter(|reason| !reason.trim().is_empty())
							.unwrap_or_else(|| "path matches project hook deny_glob".to_string());
						let decision =
							self.block_or_soft(session_id, call_id, &rule_key, reason, tool, arguments);
						if matches!(decision, HookDecision::Block { .. }) {
							return decision;
						}
					}
				},
				HookAction::Ask { reason } => {
					let reason = reason
						.clone()
						.filter(|reason| !reason.trim().is_empty())
						.unwrap_or_else(|| format!("project hook requires approval for {tool}"));
					if self.soft_mode {
						let decision =
							self.block_or_soft(session_id, call_id, &rule_key, reason, tool, arguments);
						if matches!(decision, HookDecision::Block { .. }) {
							return decision;
						}
						continue;
					}
					let prompt = ApprovalPrompt {
						session_id:      session_id.to_string(),
						call_id:         call_id.to_string(),
						tool:            tool.to_string(),
						summary:         reason,
						arguments:       arguments.clone(),
						always_patterns: Vec::new(),
						origin:          None,
						tier:            ApprovalTier::Routine,
					};
					match self.approval.request(prompt, cancel.clone()).await {
						ApprovalDecision::Allow | ApprovalDecision::AllowAlways { .. } => {},
						ApprovalDecision::Deny => {
							let decision = self.block_or_soft(
								session_id,
								call_id,
								&rule_key,
								"approval denied by project hook".to_string(),
								tool,
								arguments,
							);
							if matches!(decision, HookDecision::Block { .. }) {
								return decision;
							}
						},
						ApprovalDecision::DenyWithFeedback { reason } => {
							let decision = self.block_or_soft(
								session_id,
								call_id,
								&rule_key,
								format!("approval denied: {reason}"),
								tool,
								arguments,
							);
							if matches!(decision, HookDecision::Block { .. }) {
								return decision;
							}
						},
						ApprovalDecision::Cancelled => {
							return HookDecision::Block { reason: "hook approval cancelled".to_string() };
						},
					}
				},
				HookAction::Inject { text } => {
					let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
					push_pending_hint(&mut state, session_id, call_id, text.clone());
				},
				HookAction::Shell { command, timeout_ms, on_error } => {
					let payload = Self::shell_payload(
						"PreToolUse",
						session_id,
						turn_id,
						call_id,
						tool,
						arguments,
						None,
					);
					let outcome = self
						.run_shell_action(payload, command, *timeout_ms, on_error.as_deref(), cancel)
						.await;
					match outcome {
						ShellHookOutcome::Continue { inject } => {
							if let Some(inject) = inject {
								let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
								push_pending_hint(&mut state, session_id, call_id, inject);
							}
						},
						ShellHookOutcome::Block(reason) => {
							let decision =
								self.block_or_soft(session_id, call_id, &rule_key, reason, tool, arguments);
							if matches!(decision, HookDecision::Block { .. }) {
								return decision;
							}
						},
						ShellHookOutcome::Warn(message) => {
							tracing::warn!(
								ev = "hook.shell_warn",
								sid = %session_id,
								tool = %tool,
								message = %message,
							);
							let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
							push_pending_hint(
								&mut state,
								session_id,
								call_id,
								format!("[hook warning] {message}"),
							);
						},
					}
				},
			}
		}
		HookDecision::Continue
	}

	/// Remove pending PreToolUse hints queued for one call (the call
	/// was blocked before execution, so no PostToolUse pass drains
	/// them).
	fn drain_pending_hints(&self, session_id: &str, call_id: &str) {
		let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
		state.pending_hints.remove(&call_key(session_id, call_id));
	}

	async fn post_tool(
		&self,
		session_id: &str,
		turn_id: &str,
		call_id: &str,
		tool: &str,
		arguments: &Value,
		execution: &mut ToolExecution,
		cancel: &CancelSignal,
	) {
		let mut hints = {
			let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
			state
				.pending_hints
				.remove(&call_key(session_id, call_id))
				.unwrap_or_default()
		};
		if execution.ok {
			self.mark_soft_reminds_touched(session_id, call_id, tool, arguments);
		}
		for (index, entry) in self.config.hooks.iter().enumerate() {
			if entry.event.trim() != "PostToolUse" || !Self::entry_tool_matches(entry, tool) {
				continue;
			}
			let Some(action) = &entry.action else {
				continue;
			};
			let rule_key = Self::rule_key(entry, index, "PostToolUse");
			match action {
				HookAction::Inject { text } => {
					if !text.trim().is_empty() {
						hints.push(text.clone());
					}
				},
				HookAction::Shell { command, timeout_ms, on_error } => {
					let payload = Self::shell_payload(
						"PostToolUse",
						session_id,
						turn_id,
						call_id,
						tool,
						arguments,
						Some(execution),
					);
					let outcome = self
						.run_shell_action(payload, command, *timeout_ms, on_error.as_deref(), cancel)
						.await;
					match outcome {
						ShellHookOutcome::Continue { inject } => {
							if let Some(inject) = inject {
								hints.push(inject);
							}
						},
						ShellHookOutcome::Block(reason) => {
							// Soft+double hints go through the shared
							// `try_soft_remind` gate (per-turn cap and
							// untouched-target checks), exactly like the
							// PreToolUse paths: push only when it allows.
							// Every other mode keeps the legacy
							// unconditional PostToolUse hint (and the
							// legacy single-shot bookkeeping in soft mode).
							if self.soft_mode && self.soft_double_remind {
								let target = Self::soft_target(tool, arguments);
								let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
								if Self::try_soft_remind(&mut state, session_id, &rule_key, target, call_id)
								{
									hints.push(format!("[hook blocked] {reason}"));
								}
							} else {
								hints.push(format!("[hook blocked] {reason}"));
								if self.soft_mode {
									let mut state =
										self.state.lock().unwrap_or_else(PoisonError::into_inner);
									state.soft_fired.insert(format!("{session_id}\0{rule_key}"));
								}
							}
						},
						ShellHookOutcome::Warn(message) => {
							tracing::warn!(
								ev = "hook.shell_warn",
								sid = %session_id,
								tool = %tool,
								message = %message,
							);
							hints.push(format!("[hook warning] {message}"));
						},
					}
				},
				_ => {},
			}
		}
		if !hints.is_empty() {
			let suffix = hints.join("\n\n");
			match execution.content.as_mut() {
				Some(content) => {
					if !content.is_empty() {
						content.push_str("\n\n");
					}
					content.push_str(&suffix);
				},
				None => execution.content = Some(suffix),
			}
		}
	}

	async fn stop(
		&self,
		session_id: &str,
		turn_id: &str,
		stop_reason: Option<&str>,
		cancel: &CancelSignal,
	) {
		self
			.fire_session_rules("Stop", session_id, turn_id, stop_reason, cancel)
			.await;
	}

	async fn pre_compact(&self, session_id: &str, turn_id: &str, cancel: &CancelSignal) {
		self
			.fire_session_rules("PreCompact", session_id, turn_id, Some("pre_compact"), cancel)
			.await;
	}

	async fn fire_session_rules(
		&self,
		event: &str,
		session_id: &str,
		turn_id: &str,
		detail: Option<&str>,
		cancel: &CancelSignal,
	) {
		for (index, entry) in self.config.hooks.iter().enumerate() {
			if entry.event.trim() != event || !Self::entry_tool_matches(entry, "") {
				continue;
			}
			let Some(action) = &entry.action else {
				continue;
			};
			let rule_key = Self::rule_key(entry, index, event);
			match action {
				HookAction::Inject { text } => {
					self.session_soft_hint(session_id, event, &rule_key, format!("[hook hint] {text}"));
				},
				HookAction::Shell { command, timeout_ms, on_error } => {
					let mut map = JsonMap::new();
					map.insert("event".to_string(), json!(event));
					map.insert("session_id".to_string(), json!(session_id));
					map.insert("turn_id".to_string(), json!(turn_id));
					if let Some(detail) = detail {
						map.insert("stop_reason".to_string(), json!(detail));
					}
					let payload = redact_json_value(Value::Object(map));
					let outcome = self
						.run_shell_action(payload, command, *timeout_ms, on_error.as_deref(), cancel)
						.await;
					match outcome {
						ShellHookOutcome::Continue { inject } => {
							if let Some(inject) = inject {
								self.session_soft_hint(
									session_id,
									event,
									&rule_key,
									format!("[hook hint] {inject}"),
								);
							}
						},
						ShellHookOutcome::Block(reason) => {
							self.session_soft_hint(
								session_id,
								event,
								&rule_key,
								format!("[hook blocked] {reason}"),
							);
						},
						ShellHookOutcome::Warn(message) => {
							tracing::warn!(
								ev = "hook.shell_warn",
								sid = %session_id,
								event = %event,
								message = %message,
							);
							self.session_soft_hint(
								session_id,
								event,
								&rule_key,
								format!("[hook warning] {message}"),
							);
						},
					}
				},
				_ => {},
			}
		}
	}

	fn prepare_request(&self, session_id: &str, request: &mut ModelRequest) {
		let hints = {
			let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
			state.session_hints.remove(session_id).unwrap_or_default()
		};
		if hints.is_empty() {
			return;
		}
		let hint_text = hints.join("\n\n");
		let messages = Arc::make_mut(&mut request.messages);
		if messages.is_empty() {
			return;
		}
		// Never mutate messages[0] (system/first context): append to the
		// last message tail, or push a new trailing message when only one
		// message exists.
		if messages.len() == 1 {
			messages.push(Message::user(hint_text));
			return;
		}
		if let Some(last) = messages.last_mut() {
			if !last.text.is_empty() {
				last.text.push_str("\n\n");
			}
			last.text.push_str(&hint_text);
		}
	}
}

impl SessionResetter for ProjectHooks {
	fn reset_session(&self, session_id: &str) {
		let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
		// Queued session hints (PreCompact/Stop injects) survive the
		// reset: compaction resets right after PreCompact queues its
		// hints, and clearing here would silently discard them. They
		// are removed only when consumed in prepare_request.
		let call_prefix = format!("{session_id}\0");
		state
			.pending_hints
			.retain(|key, _| !key.starts_with(&call_prefix));
		let soft_prefix = format!("{session_id}\0");
		state
			.soft_fired
			.retain(|key| !key.starts_with(&soft_prefix));
		state
			.soft_reminds
			.retain(|key, _| !key.starts_with(&soft_prefix));
	}
}

#[cfg(test)]
mod tests {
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
			stop_reason: None,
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
			session_id:  "s1",
			turn_id:     "t1",
			status:      TurnStatus::Failed,
			error:       Some(&error),
			stop_reason: Some("nope"),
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
	fn check_buffer_matches_digest_or_entries_exactly_and_respects_enabled() {
		let mut pipeline = HookPipeline::new();
		pipeline.add_stream_rule(stream_rule("digest-rule", Some("whole-buffer"), &[]));
		pipeline.add_stream_rule(stream_rule("entries-rule", None, &["needle"]));
		// Slice hot path matches both configured entries and digests by
		// exact equality, with the same once-per-session gating.
		assert_eq!(pipeline.check_buffer("s1", "t1", "whole-buffer"), vec![stream_match(
			"digest-rule"
		)]);
		assert_eq!(pipeline.check_buffer("s1", "t1", "needle"), vec![stream_match("entries-rule")]);
		// Partial/prefix/suffix buffers must not false-positive.
		assert!(
			pipeline
				.check_buffer("s1", "t2", "needle plus trailing")
				.is_empty()
		);
		assert!(
			pipeline
				.check_buffer("s1", "t2", "prefix needle")
				.is_empty()
		);
		// Fired rules stay consumed per session.
		assert!(pipeline.check_buffer("s1", "t2", "needle").is_empty());
		assert_eq!(pipeline.check_buffer("s2", "t1", "needle"), vec![stream_match("entries-rule")]);

		let mut disabled = HookPipeline::new();
		disabled.add_stream_rule(stream_rule("disabled-rule", Some("buffer"), &["buffer"]));
		disabled.set_enabled(false);
		assert!(disabled.check_buffer("s1", "t1", "buffer").is_empty());
		disabled.set_enabled(true);
		assert_eq!(disabled.check_buffer("s1", "t1", "buffer"), vec![stream_match("disabled-rule")]);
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

	#[derive(Default)]
	struct FakeWorkspace {
		files:         Mutex<HashMap<String, String>>,
		written:       Mutex<Vec<(String, Option<u32>)>>,
		write_modes:   Mutex<HashMap<String, Option<u32>>>,
		privates:      Mutex<HashMap<String, String>>,
		private_modes: Mutex<Vec<(String, Option<u32>)>>,
		stage_fails:   bool,
	}

	#[async_trait::async_trait]
	impl Workspace for FakeWorkspace {
		async fn read_text(
			&self,
			path: &str,
			_offset: Option<i64>,
			_limit: Option<usize>,
		) -> crate::domain::Result<String> {
			self
				.files
				.lock()
				.unwrap()
				.get(path)
				.cloned()
				.ok_or_else(|| ApiError::new(crate::domain::ErrorCode::NotFound, "not found"))
		}

		async fn write_text(&self, path: &str, content: &str) -> crate::domain::Result<()> {
			self.write_text_with_mode(path, content, None).await
		}

		async fn write_text_with_mode(
			&self,
			path: &str,
			content: &str,
			mode: Option<u32>,
		) -> crate::domain::Result<()> {
			self
				.files
				.lock()
				.unwrap()
				.insert(path.to_string(), content.to_string());
			self.written.lock().unwrap().push((path.to_string(), mode));
			self
				.write_modes
				.lock()
				.unwrap()
				.insert(path.to_string(), mode);
			Ok(())
		}

		async fn edit_text(&self, path: &str, old: &str, new: &str) -> crate::domain::Result<()> {
			let mut files = self.files.lock().unwrap();
			let text = files
				.get_mut(path)
				.ok_or_else(|| ApiError::new(crate::domain::ErrorCode::NotFound, "not found"))?;
			*text = text.replacen(old, new, 1);
			Ok(())
		}

		async fn remove_file(&self, rel: &str) -> crate::domain::Result<()> {
			self.files.lock().unwrap().remove(rel);
			self.write_modes.lock().unwrap().remove(rel);
			Ok(())
		}

		async fn stage_private_file(
			&self,
			name: &str,
			content: &str,
		) -> crate::domain::Result<String> {
			if self.stage_fails {
				return Err(ApiError::invalid_request("staging dir not writable"));
			}
			let path = format!("/host-cache/{name}");
			let mut privates = self.privates.lock().unwrap();
			if privates.contains_key(&path) {
				return Err(ApiError::invalid_request("private staging file already exists"));
			}
			privates.insert(path.clone(), content.to_string());
			self
				.private_modes
				.lock()
				.unwrap()
				.push((path.clone(), Some(0o600)));
			Ok(path)
		}

		async fn remove_private_file(&self, abs_path: &str) -> crate::domain::Result<()> {
			self.privates.lock().unwrap().remove(abs_path);
			Ok(())
		}
	}

	struct FakeShell {
		commands:  Mutex<Vec<String>>,
		isolated:  Mutex<Vec<(String, Option<String>, Vec<(String, String)>)>>,
		exit_code: i32,
		stdout:    String,
		stderr:    String,
	}

	impl FakeShell {
		fn with_exit(exit_code: i32, stdout: impl AsRef<str>, stderr: impl AsRef<str>) -> Self {
			Self {
				commands: Mutex::new(Vec::new()),
				isolated: Mutex::new(Vec::new()),
				exit_code,
				stdout: stdout.as_ref().to_string(),
				stderr: stderr.as_ref().to_string(),
			}
		}
	}

	#[async_trait::async_trait]
	impl Shell for FakeShell {
		async fn exec(
			&self,
			command: &str,
			_timeout: Option<Duration>,
			_cancel: CancelSignal,
		) -> crate::domain::Result<ShellOutput> {
			self.commands.lock().unwrap().push(command.to_string());
			Ok(ShellOutput {
				stdout:    self.stdout.clone(),
				stderr:    self.stderr.clone(),
				exit_code: Some(self.exit_code),
				truncated: false,
				timed_out: false,
				cancelled: false,
			})
		}

		async fn exec_isolated(
			&self,
			command: &str,
			cwd: Option<&str>,
			env: &[(String, String)],
			_timeout: Option<Duration>,
			_cancel: CancelSignal,
		) -> crate::domain::Result<ShellOutput> {
			self.commands.lock().unwrap().push(command.to_string());
			self.isolated.lock().unwrap().push((
				command.to_string(),
				cwd.map(str::to_string),
				env.to_vec(),
			));
			Ok(ShellOutput {
				stdout:    self.stdout.clone(),
				stderr:    self.stderr.clone(),
				exit_code: Some(self.exit_code),
				truncated: false,
				timed_out: false,
				cancelled: false,
			})
		}
	}

	struct AllowApproval;

	#[async_trait::async_trait]
	impl ApprovalPort for AllowApproval {
		async fn request(&self, _prompt: ApprovalPrompt, _cancel: CancelSignal) -> ApprovalDecision {
			ApprovalDecision::Allow
		}

		fn respond(
			&self,
			_request_id: &str,
			_decision: ApprovalDecision,
		) -> crate::domain::Result<()> {
			Ok(())
		}

		fn set_foreground(&self, _active: bool) {}
	}

	fn project_from_json(
		value: Value,
		soft_mode: bool,
		shell: Arc<FakeShell>,
		workspace: Arc<FakeWorkspace>,
	) -> Arc<ProjectHooks> {
		project_from_json_with_double(value, soft_mode, false, shell, workspace)
	}

	fn project_from_json_with_double(
		value: Value,
		soft_mode: bool,
		soft_double_remind: bool,
		shell: Arc<FakeShell>,
		workspace: Arc<FakeWorkspace>,
	) -> Arc<ProjectHooks> {
		let bytes = serde_json::to_vec(&value).expect("hooks json");
		let config = parse_hook_file(&bytes).expect("valid hooks");
		Arc::new(ProjectHooks::new(
			config,
			shell,
			workspace,
			Arc::new(AllowApproval),
			soft_mode,
			soft_double_remind,
			5_000,
		))
	}

	async fn soft_call_content(
		pipeline: &HookPipeline,
		session_id: &str,
		turn_id: &str,
		call_id: &str,
		tool: &str,
		arguments: &Value,
		cancel: &CancelSignal,
	) -> String {
		assert_eq!(
			pipeline
				.project_pre_tool(session_id, turn_id, call_id, tool, arguments, cancel)
				.await,
			HookDecision::Continue,
			"soft mode never blocks"
		);
		let mut execution = ToolExecution::success("ok".to_string(), false);
		pipeline
			.project_post_tool(session_id, turn_id, call_id, tool, arguments, &mut execution, cancel)
			.await;
		execution.content.unwrap_or_default()
	}

	fn deny_write_hooks() -> Value {
		json!({
			"version": 1,
			"hooks": [{
				"event": "PreToolUse",
				"name": "no-write",
				"matcher": { "tool": "write" },
				"action": { "type": "deny", "reason": "write is forbidden" }
			}]
		})
	}

	#[tokio::test]
	async fn project_hooks_declarative_deny_blocks_pre_tool() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let hooks = project_from_json(deny_write_hooks(), false, shell, workspace);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let decision = hooks
			.pre_tool("s1", "t1", "c1", "write", &json!({"path": "a.txt"}), &cancel)
			.await;
		assert_eq!(decision, HookDecision::Block { reason: "write is forbidden".to_string() });
		let allowed = hooks
			.pre_tool("s1", "t1", "c2", "read", &json!({"path": "a.txt"}), &cancel)
			.await;
		assert_eq!(allowed, HookDecision::Continue);
	}

	#[tokio::test]
	async fn project_hooks_inject_appends_to_tail_never_first_message() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let config = json!({
			"version": 1,
			"hooks": [
				{ "event": "PreToolUse", "matcher": {"tool": "*"}, "action": {"type": "inject", "text": "pre-hint"} },
				{ "event": "PostToolUse", "matcher": {"tool": "*"}, "action": {"type": "inject", "text": "post-hint"} },
				{ "event": "Stop", "action": {"type": "inject", "text": "stop-hint"} }
			]
		});
		let hooks = project_from_json(config, false, shell, workspace);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let arguments = json!({"path": "a.txt"});
		assert_eq!(
			hooks
				.pre_tool("s1", "t1", "c1", "read", &arguments, &cancel)
				.await,
			HookDecision::Continue
		);
		let mut execution = ToolExecution::success("body".to_string(), false);
		hooks
			.post_tool("s1", "t1", "c1", "read", &arguments, &mut execution, &cancel)
			.await;
		let content = execution.content.expect("content");
		assert!(content.starts_with("body"), "content: {content}");
		assert!(content.ends_with("post-hint"), "content: {content}");
		assert!(content.contains("pre-hint"), "content: {content}");

		let request = || ModelRequest {
			model:               "m".to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![
				Message::user("first"),
				Message::assistant("last", Vec::new()),
			]),
			first_user_override: None,
			tools:               Arc::default(),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		};
		hooks.stop("s1", "t1", Some("completed"), &cancel).await;
		let mut req = request();
		hooks.prepare_request("s1", &mut req);
		assert_eq!(req.messages[0].text, "first");
		assert!(req.messages.last().unwrap().text.ends_with("stop-hint"));
		// Single-message request: messages[0] stays byte-identical and a
		// trailing message carries the hint.
		hooks.stop("s1", "t1", Some("completed"), &cancel).await;
		let mut one = request();
		one.messages = Arc::new(vec![Message::user("only")]);
		hooks.prepare_request("s1", &mut one);
		assert_eq!(one.messages[0].text, "only");
		assert_eq!(one.messages.len(), 2);
		assert!(one.messages[1].text.contains("stop-hint"));
	}

	#[tokio::test]
	async fn project_hooks_pre_compact_inject_appends_to_tail() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let hooks = project_from_json(
			json!({
				"version": 1,
				"hooks": [{ "event": "PreCompact", "action": {"type": "inject", "text": "compact-hint"} }]
			}),
			false,
			shell,
			workspace,
		);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		hooks.pre_compact("s1", "t1", &cancel).await;
		let mut request = ModelRequest {
			model:               "m".to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![
				Message::user("first"),
				Message::assistant("last", Vec::new()),
			]),
			first_user_override: None,
			tools:               Arc::default(),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		};
		hooks.prepare_request("s1", &mut request);
		assert_eq!(request.messages[0].text, "first");
		assert!(
			request
				.messages
				.last()
				.unwrap()
				.text
				.ends_with("compact-hint")
		);
	}

	#[tokio::test]
	async fn shell_hook_exit_two_blocks_exit_one_warns() {
		let workspace = Arc::new(FakeWorkspace::default());
		let block_shell =
			Arc::new(FakeShell::with_exit(2, String::new(), "blocked by script".to_string()));
		let blocking = project_from_json(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"matcher": {"tool": "write"},
					"action": {"type": "shell", "command": "sh .aragent/hooks/check.sh"}
				}]
			}),
			false,
			block_shell,
			workspace,
		);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let arguments = json!({"path": "a.txt"});
		let decision = blocking
			.pre_tool("s1", "t1", "c1", "write", &arguments, &cancel)
			.await;
		assert_eq!(decision, HookDecision::Block { reason: "blocked by script".to_string() });

		let workspace = Arc::new(FakeWorkspace::default());
		let warn_shell =
			Arc::new(FakeShell::with_exit(1, String::new(), "script warning".to_string()));
		let warning = project_from_json(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"matcher": {"tool": "write"},
					"action": {"type": "shell", "command": "sh .aragent/hooks/check.sh"}
				}]
			}),
			false,
			warn_shell,
			workspace,
		);
		let decision = warning
			.pre_tool("s1", "t1", "c2", "write", &arguments, &cancel)
			.await;
		assert_eq!(decision, HookDecision::Continue);
		let mut execution = ToolExecution::success("ok".to_string(), false);
		warning
			.post_tool("s1", "t1", "c2", "write", &arguments, &mut execution, &cancel)
			.await;
		assert!(
			execution
				.content
				.as_deref()
				.unwrap_or_default()
				.contains("script warning")
		);
	}

	#[tokio::test]
	async fn shell_hook_payload_never_in_argv_private_0600_cleaned() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, "", ""));
		let hooks = project_from_json(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"matcher": {"tool": "read"},
					"action": {"type": "shell", "command": "sh .aragent/hooks/check.sh"}
				}]
			}),
			false,
			Arc::clone(&shell),
			Arc::clone(&workspace),
		);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let _ = hooks
			.pre_tool(
				"s1",
				"t1",
				"c1",
				"read",
				&json!({"path": "secret-token-file.txt", "token": "sk-secret-value"}),
				&cancel,
			)
			.await;
		let commands = shell.commands.lock().unwrap();
		assert_eq!(commands.len(), 1);
		assert_eq!(commands[0], "sh .aragent/hooks/check.sh");
		assert!(!commands[0].contains("secret-token-file"));
		assert!(!commands[0].contains("sk-secret-value"));
		assert!(
			!commands[0].contains("ARAGENT_HOOK_PAYLOAD_FILE="),
			"env goes through process env, never a command prefix: {}",
			commands[0]
		);
		drop(commands);
		let isolated = shell.isolated.lock().unwrap();
		assert_eq!(isolated.len(), 1, "hook runs through one-shot isolated exec");
		let (_, _, env) = &isolated[0];
		let payload_path = env
			.iter()
			.find(|(key, _)| key == "ARAGENT_HOOK_PAYLOAD_FILE")
			.map(|(_, value)| value.clone())
			.expect("payload env variable");
		assert!(
			payload_path.starts_with("/host-cache/hook-payload-"),
			"payload staged outside workspace: {payload_path}"
		);
		drop(isolated);
		assert!(workspace.files.lock().unwrap().is_empty(), "nothing staged inside workspace");
		let modes = workspace.private_modes.lock().unwrap();
		assert_eq!(modes.len(), 1);
		assert_eq!(modes[0].1, Some(0o600));
		assert!(workspace.privates.lock().unwrap().is_empty(), "private payload cleaned up");
	}

	#[tokio::test]
	async fn hook_command_runs_isolated_with_env_for_whole_command() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, "", ""));
		let hooks = project_from_json(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"matcher": {"tool": "write"},
					"action": {"type": "shell", "command": "cd .aragent/hooks && sh check.sh && echo done"}
				}]
			}),
			false,
			Arc::clone(&shell),
			Arc::clone(&workspace),
		);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let decision = hooks
			.pre_tool("s1", "t1", "c1", "write", &json!({"path": "a.txt"}), &cancel)
			.await;
		assert_eq!(decision, HookDecision::Continue);
		let isolated = shell.isolated.lock().unwrap();
		assert_eq!(isolated.len(), 1);
		// Command text untouched: `cmd1 && cmd2` sees the env variable
		// because it arrives via the process environment, not a prefix.
		assert_eq!(isolated[0].0, "cd .aragent/hooks && sh check.sh && echo done");
		assert!(
			isolated[0]
				.2
				.iter()
				.any(|(key, value)| key == "ARAGENT_HOOK_PAYLOAD_FILE"
					&& value.starts_with("/host-cache/hook-payload-"))
		);
	}

	#[tokio::test]
	async fn hook_payload_staging_failure_respects_on_error_block() {
		let workspace = Arc::new(FakeWorkspace { stage_fails: true, ..FakeWorkspace::default() });
		let shell = Arc::new(FakeShell::with_exit(0, "", ""));
		let hooks = project_from_json(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"matcher": {"tool": "write"},
					"action": {
						"type": "shell",
						"command": "sh .aragent/hooks/check.sh",
						"on_error": "block"
					}
				}]
			}),
			false,
			Arc::clone(&shell),
			workspace,
		);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let decision = hooks
			.pre_tool("s1", "t1", "c1", "write", &json!({"path": "a.txt"}), &cancel)
			.await;
		match decision {
			HookDecision::Block { reason } => {
				assert!(reason.contains("hook payload staging failed"), "reason: {reason}");
			},
			other => panic!("on_error=block must block on staging failure, got {other:?}"),
		}
		assert!(shell.commands.lock().unwrap().is_empty(), "shell never runs without a payload");
	}

	#[tokio::test]
	async fn soft_mode_hint_is_single_shot_and_rearmed_by_reset() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let project = project_from_json(deny_write_hooks(), true, shell, workspace);
		let pipeline = HookPipeline::new().compose_with_project(project);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let arguments = json!({"path": "a.txt"});
		for call_id in ["c1", "c2"] {
			assert_eq!(
				pipeline
					.project_pre_tool("s1", "t1", call_id, "write", &arguments, &cancel)
					.await,
				HookDecision::Continue,
				"soft mode never blocks"
			);
			let mut execution = ToolExecution::success("ok".to_string(), false);
			pipeline
				.project_post_tool("s1", "t1", call_id, "write", &arguments, &mut execution, &cancel)
				.await;
			if call_id == "c1" {
				assert!(
					execution
						.content
						.as_deref()
						.unwrap_or_default()
						.contains("[hook hint] write is forbidden")
				);
			} else {
				assert_eq!(execution.content.as_deref(), Some("ok"), "one-shot per series");
			}
		}
		// Reset (compaction/rewind) re-arms the soft hint.
		pipeline.reset_session("s1");
		assert_eq!(
			pipeline
				.project_pre_tool("s1", "t1", "c3", "write", &arguments, &cancel)
				.await,
			HookDecision::Continue
		);
		let mut execution = ToolExecution::success("ok".to_string(), false);
		pipeline
			.project_post_tool("s1", "t1", "c3", "write", &arguments, &mut execution, &cancel)
			.await;
		assert!(
			execution
				.content
				.as_deref()
				.unwrap_or_default()
				.contains("[hook hint] write is forbidden")
		);
	}

	#[tokio::test]
	async fn soft_double_remind_twice_max_per_turn_and_resets_on_turn_start() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let project = project_from_json_with_double(deny_write_hooks(), true, true, shell, workspace);
		let pipeline = HookPipeline::new().compose_with_project(project);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let arguments = json!({"path": "a.txt"});
		for call_id in ["c1", "c2"] {
			let content =
				soft_call_content(&pipeline, "s1", "t1", call_id, "write", &arguments, &cancel).await;
			assert!(content.contains("[hook hint] write is forbidden"), "{call_id}: {content}");
		}
		// Third attempt in the same turn stays silent (max_reminds = 2).
		let content =
			soft_call_content(&pipeline, "s1", "t1", "c3", "write", &arguments, &cancel).await;
		assert_eq!(content, "ok");
		// Per-turn state resets at the next turn start.
		pipeline.on_turn_start(&TurnStartEvent {
			session_id: "s1",
			turn_id:    "t2",
			model:      "m",
		});
		let content =
			soft_call_content(&pipeline, "s1", "t2", "c4", "write", &arguments, &cancel).await;
		assert!(content.contains("[hook hint] write is forbidden"), "{content}");
		// Session reset (compaction/rewind) still re-arms as well.
		pipeline.reset_session("s1");
		let content =
			soft_call_content(&pipeline, "s1", "t2", "c5", "write", &arguments, &cancel).await;
		assert!(content.contains("[hook hint] write is forbidden"), "{content}");
	}

	#[tokio::test]
	async fn soft_double_remind_suppressed_after_target_touched() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let project = project_from_json_with_double(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"name": "no-read",
					"matcher": {"tool": "read"},
					"action": {"type": "deny", "reason": "read is forbidden"}
				}]
			}),
			true,
			true,
			shell,
			workspace,
		);
		let pipeline = HookPipeline::new().compose_with_project(project);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let read_args = json!({"path": "a.txt"});
		let first = soft_call_content(&pipeline, "s1", "t1", "c1", "read", &read_args, &cancel).await;
		assert!(first.contains("[hook hint] read is forbidden"), "{first}");
		// A later successful write touches the untouched target.
		let write =
			soft_call_content(&pipeline, "s1", "t1", "c2", "write", &read_args, &cancel).await;
		assert_eq!(write, "ok");
		let second =
			soft_call_content(&pipeline, "s1", "t1", "c3", "read", &read_args, &cancel).await;
		assert_eq!(second, "ok", "touched target gets no second reminder");
	}

	#[tokio::test]
	async fn soft_double_remind_non_file_target_falls_back_to_rule() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let project = project_from_json_with_double(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"name": "no-bash",
					"matcher": {"tool": "bash"},
					"action": {"type": "deny", "reason": "bash is forbidden"}
				}]
			}),
			true,
			true,
			shell,
			workspace,
		);
		let pipeline = HookPipeline::new().compose_with_project(project);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let arguments = json!({"command": "ls"});
		for call_id in ["c1", "c2"] {
			let content =
				soft_call_content(&pipeline, "s1", "t1", call_id, "bash", &arguments, &cancel).await;
			assert!(content.contains("[hook hint] bash is forbidden"), "{call_id}: {content}");
		}
		let third = soft_call_content(&pipeline, "s1", "t1", "c3", "bash", &arguments, &cancel).await;
		assert_eq!(third, "ok");
	}

	#[tokio::test]
	async fn soft_double_remind_covers_shell_exit_and_ask_paths() {
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let arguments = json!({"path": "a.txt"});
		// Shell exit 2 downgraded by soft mode.
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(2, String::new(), "blocked by script".to_string()));
		let project = project_from_json_with_double(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"name": "shell-guard",
					"matcher": {"tool": "read"},
					"action": {"type": "shell", "command": "sh .aragent/hooks/check.sh"}
				}]
			}),
			true,
			true,
			shell,
			workspace,
		);
		let pipeline = HookPipeline::new().compose_with_project(project);
		for call_id in ["c1", "c2"] {
			let content =
				soft_call_content(&pipeline, "s1", "t1", call_id, "read", &arguments, &cancel).await;
			assert!(content.contains("[hook hint] blocked by script"), "{call_id}: {content}");
		}
		let third = soft_call_content(&pipeline, "s1", "t1", "c3", "read", &arguments, &cancel).await;
		assert_eq!(third, "ok");
		// Ask in soft mode hints without consulting approval.
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let project = project_from_json_with_double(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"name": "ask-read",
					"matcher": {"tool": "read"},
					"action": {"type": "ask", "reason": "needs approval"}
				}]
			}),
			true,
			true,
			shell,
			workspace,
		);
		let pipeline = HookPipeline::new().compose_with_project(project);
		for call_id in ["c1", "c2"] {
			let content =
				soft_call_content(&pipeline, "s1", "t1", call_id, "read", &arguments, &cancel).await;
			assert!(content.contains("[hook hint] needs approval"), "{call_id}: {content}");
		}
		let third = soft_call_content(&pipeline, "s1", "t1", "c3", "read", &arguments, &cancel).await;
		assert_eq!(third, "ok");
	}

	#[tokio::test]
	async fn post_tool_shell_block_double_remind_caps_hints_per_turn() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(2, String::new(), "blocked by script".to_string()));
		let project = project_from_json_with_double(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PostToolUse",
					"name": "post-guard",
					"matcher": {"tool": "write"},
					"action": {"type": "shell", "command": "sh .aragent/hooks/check.sh"}
				}]
			}),
			true,
			true,
			shell,
			workspace,
		);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let arguments = json!({"path": "a.txt"});
		// Failed executions isolate the per-turn cap from touched-target
		// tracking (a successful write to the same target marks it
		// touched and suppresses the second reminder by design).
		for (call_id, expect_hint) in [("c1", true), ("c2", true), ("c3", false)] {
			let mut execution = ToolExecution::failed(ApiError::new(
				crate::domain::ErrorCode::Internal,
				"write failed",
			));
			project
				.post_tool("s1", "t1", call_id, "write", &arguments, &mut execution, &cancel)
				.await;
			let content = execution.content.unwrap_or_default();
			assert_eq!(
				content.contains("[hook blocked] blocked by script"),
				expect_hint,
				"{call_id}: {content}"
			);
		}
		// The cap is per turn: after turn start the reminder fires again.
		project.on_turn_start("s1");
		let mut execution =
			ToolExecution::failed(ApiError::new(crate::domain::ErrorCode::Internal, "write failed"));
		project
			.post_tool("s1", "t2", "c4", "write", &arguments, &mut execution, &cancel)
			.await;
		let content = execution.content.unwrap_or_default();
		assert!(content.contains("[hook blocked] blocked by script"), "{content}");
	}

	#[tokio::test]
	async fn post_tool_shell_block_without_double_remind_keeps_legacy_hints() {
		// Flag-off legacy: with `soft_double_remind` disabled the
		// PostToolUse shell-block hint stays unconditional on every call
		// (soft mode only keeps its single-shot bookkeeping).
		for soft_mode in [true, false] {
			let workspace = Arc::new(FakeWorkspace::default());
			let shell =
				Arc::new(FakeShell::with_exit(2, String::new(), "blocked by script".to_string()));
			let project = project_from_json_with_double(
				json!({
					"version": 1,
					"hooks": [{
						"event": "PostToolUse",
						"name": "post-guard",
						"matcher": {"tool": "write"},
						"action": {"type": "shell", "command": "sh .aragent/hooks/check.sh"}
					}]
				}),
				soft_mode,
				false,
				shell,
				workspace,
			);
			let (_tx, cancel) = tokio::sync::watch::channel(false);
			let arguments = json!({"path": "a.txt"});
			for call_id in ["c1", "c2", "c3"] {
				let mut execution = ToolExecution::success("ok".to_string(), false);
				project
					.post_tool("s1", "t1", call_id, "write", &arguments, &mut execution, &cancel)
					.await;
				let content = execution.content.unwrap_or_default();
				assert!(
					content.contains("[hook blocked] blocked by script"),
					"soft={soft_mode} {call_id}: {content}"
				);
			}
		}
	}

	#[tokio::test]
	async fn soft_double_remind_second_attempt_after_drained_denied_call() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let project = project_from_json_with_double(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"name": "no-read",
					"matcher": {"tool": "read"},
					"action": {"type": "deny", "reason": "read is forbidden"}
				}]
			}),
			true,
			true,
			shell,
			workspace,
		);
		let pipeline = HookPipeline::new().compose_with_project(project);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let arguments = json!({"path": "a.txt"});
		// First attempt is denied downstream: its pending hint is
		// drained without PostToolUse, consuming reminder one.
		assert_eq!(
			pipeline
				.project_pre_tool("s1", "t1", "c1", "read", &arguments, &cancel)
				.await,
			HookDecision::Continue
		);
		pipeline.project_drain_pending_hints("s1", "c1");
		let second =
			soft_call_content(&pipeline, "s1", "t1", "c2", "read", &arguments, &cancel).await;
		assert!(second.contains("[hook hint] read is forbidden"), "{second}");
		let third = soft_call_content(&pipeline, "s1", "t1", "c3", "read", &arguments, &cancel).await;
		assert_eq!(third, "ok");
	}

	#[tokio::test]
	async fn soft_double_remind_session_hint_twice_per_turn() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let project = project_from_json_with_double(
			json!({
				"version": 1,
				"hooks": [{ "event": "Stop", "action": {"type": "inject", "text": "stop-hint"} }]
			}),
			true,
			true,
			shell,
			workspace,
		);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		let request = || ModelRequest {
			model:               "m".to_string(),
			system_messages:     Vec::new(),
			messages:            Arc::new(vec![
				Message::user("first"),
				Message::assistant("last", Vec::new()),
			]),
			first_user_override: None,
			tools:               Arc::default(),
			roster_fingerprint:  0,
			thinking_level:      None,
			max_output_tokens:   None,
		};
		for _ in 0..3 {
			project.stop("s1", "t1", Some("completed"), &cancel).await;
		}
		let mut req = request();
		project.prepare_request("s1", &mut req);
		assert_eq!(req.messages[0].text, "first");
		assert_eq!(
			req.messages
				.last()
				.unwrap()
				.text
				.matches("stop-hint")
				.count(),
			2,
			"at most two reminders per turn"
		);
		project.on_turn_start("s1");
		project.stop("s1", "t2", Some("completed"), &cancel).await;
		let mut req = request();
		project.prepare_request("s1", &mut req);
		assert_eq!(
			req.messages
				.last()
				.unwrap()
				.text
				.matches("stop-hint")
				.count(),
			1,
			"turn start re-arms the session hint"
		);
	}

	#[tokio::test]
	async fn set_enabled_false_disables_hooks_and_project_shell() {
		let workspace = Arc::new(FakeWorkspace::default());
		let shell = Arc::new(FakeShell::with_exit(0, String::new(), String::new()));
		let project = project_from_json(
			json!({
				"version": 1,
				"hooks": [{
					"event": "PreToolUse",
					"matcher": {"tool": "write"},
					"action": {"type": "shell", "command": "sh .aragent/hooks/check.sh"}
				}]
			}),
			false,
			Arc::clone(&shell),
			workspace,
		);
		let pipeline = HookPipeline::new().compose_with_project(project);
		pipeline.set_enabled(false);
		let (_tx, cancel) = tokio::sync::watch::channel(false);
		assert_eq!(
			pipeline
				.project_pre_tool("s1", "t1", "c1", "write", &json!({"path": "a"}), &cancel)
				.await,
			HookDecision::Continue
		);
		assert!(shell.commands.lock().unwrap().is_empty(), "shell skipped when disabled");
		pipeline.set_enabled(true);
		assert_eq!(
			pipeline
				.project_pre_tool("s1", "t1", "c2", "write", &json!({"path": "a"}), &cancel)
				.await,
			HookDecision::Continue
		);
		assert_eq!(shell.commands.lock().unwrap().len(), 1);
	}

	#[test]
	fn pre_compact_and_turn_end_stop_reason_reach_observers() {
		struct Recorder(Arc<Mutex<Vec<String>>>);
		impl ObserverHook for Recorder {
			fn on_turn_end(&self, event: &TurnEndEvent<'_>) {
				self
					.0
					.lock()
					.unwrap()
					.push(format!("end:{}", event.stop_reason.unwrap_or("none")));
			}

			fn on_pre_compact(&self, event: &PreCompactEvent<'_>) {
				self
					.0
					.lock()
					.unwrap()
					.push(format!("compact:{}:{}", event.session_id, event.turn_id));
			}
		}
		let log = Arc::new(Mutex::new(Vec::new()));
		let mut pipeline = HookPipeline::new();
		pipeline.add_observer(Arc::new(Recorder(Arc::clone(&log))));
		pipeline.on_pre_compact(&PreCompactEvent { session_id: "s1", turn_id: "t1" });
		pipeline.on_turn_end(&TurnEndEvent {
			session_id:  "s1",
			turn_id:     "t1",
			status:      TurnStatus::Cancelled,
			error:       None,
			stop_reason: Some("cancelled"),
		});
		assert_eq!(*log.lock().unwrap(), vec![
			"compact:s1:t1".to_string(),
			"end:cancelled".to_string(),
		]);
	}

	#[test]
	fn local_script_paths_normalizes_forms_and_covers_external_scripts() {
		let bytes = br#"{
			"version": 1,
			"hooks": [
				{
					"event": "PreToolUse",
					"action": {
						"type": "shell",
						"command": "sh $PWD/scripts/check.sh && sh ./scripts/./lint.sh"
					}
				},
				{
					"event": "PostToolUse",
					"action": {
						"type": "shell",
						"command": "sh .aragent/hooks//guard.sh ; sh ../escape.sh"
					}
				}
			]
		}"#;
		let config = parse_hook_file(bytes).expect("valid hooks");
		let paths = local_script_paths(&config);
		assert_eq!(paths, vec![
			".aragent/hooks/guard.sh".to_string(),
			"scripts/check.sh".to_string(),
			"scripts/lint.sh".to_string(),
		]);
	}

	#[test]
	fn local_script_paths_covers_hooks_dir_cd_quotes_and_subshells() {
		let bytes = br#"{
			"version": 1,
			"hooks": [
				{
					"event": "PreToolUse",
					"action": {
						"type": "shell",
						"command": "cd .aragent/hooks && sh check.sh"
					}
				},
				{
					"event": "PreToolUse",
					"action": {
						"type": "shell",
						"command": "sh `.aragent/hooks/backtick.sh` ; sh $(echo ${PWD}/scripts/subbed.sh)"
					}
				}
			]
		}"#;
		let config = parse_hook_file(bytes).expect("valid hooks");
		let paths = local_script_paths(&config);
		assert_eq!(paths, vec![
			".aragent/hooks/backtick.sh".to_string(),
			".aragent/hooks/check.sh".to_string(),
			"scripts/subbed.sh".to_string(),
		]);
		// Absolute and parent-escaping paths stay rejected.
		let rejected = br#"{
			"version": 1,
			"hooks": [{
				"event": "PreToolUse",
				"action": {"type": "shell", "command": "sh /etc/evil.sh ; sh ../escape.sh ; sh .aragent/hooks/../up.sh"}
			}]
		}"#;
		let config = parse_hook_file(rejected).expect("valid hooks");
		assert!(local_script_paths(&config).is_empty());
	}

	#[test]
	fn trust_hash_covers_hooks_bytes_and_local_scripts() {
		let base = hook_trust_hash(b"{\"version\":1}", &[]);
		let changed_hooks = hook_trust_hash(b"{\"version\":1} ", &[]);
		assert_ne!(base, changed_hooks);
		let script_a = vec![(".aragent/hooks/a.sh".to_string(), b"echo a".to_vec())];
		let script_b = vec![(".aragent/hooks/a.sh".to_string(), b"echo b".to_vec())];
		assert_ne!(
			hook_trust_hash(b"{\"version\":1}", &script_a),
			hook_trust_hash(b"{\"version\":1}", &script_b)
		);
		assert_ne!(base, hook_trust_hash(b"{\"version\":1}", &script_a));
	}
}
