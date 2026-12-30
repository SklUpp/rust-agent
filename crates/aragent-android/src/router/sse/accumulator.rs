//! Stream accumulation: folds parsed chunks (content, reasoning,
//! refusal, usage, tool-call deltas) into the final `ModelResponse`.

use std::collections::HashSet;

use aragent_engine::{
	ApiError, DeltaCallback, ErrorCode, ModelDelta, ModelResponse, ModelUsage, Result, ToolCall,
	json_serialized_len,
};
use serde_json::{Value, json};

use super::{
	MAX_SSE_ACCUMULATED_BYTES, StopReason, StreamChunk, ToolCallDelta,
	usage::{attach_usage_to_error, has_usage, is_benign_empty_stop},
};

#[derive(Debug, Default)]
struct ToolCallAccumulator {
	stream_index:      Option<usize>,
	fallback_index:    Option<usize>,
	id:                String,
	name:              String,
	arguments:         String,
	/// Deep-merged object-form argument fragments (OMP
	/// `openai-completions.ts:389+` `mergeStreamingArgumentObjects`):
	/// serialized once by `finish()`, never re-concatenated per chunk.
	object_args:       Option<Value>,
	/// True once a string-form fragment landed on this slot; mixing
	/// string fragments with object fragments on one slot is Protocol.
	has_string_args:   bool,
	/// Identity bytes already charged against the accumulated-size cap,
	/// so repeated id/name deltas for one slot are charged once, not
	/// once per delta.
	charged_id:        usize,
	charged_name:      usize,
	thought_signature: Option<String>,
}

fn id_compatible(current: &str, incoming: Option<&str>) -> bool {
	let Some(incoming) = incoming.filter(|id| !id.is_empty()) else {
		return true;
	};
	current.is_empty()
		|| current == incoming
		|| incoming.starts_with(current)
		|| current.starts_with(incoming)
}

fn complete_tool_call(call: &ToolCallAccumulator) -> bool {
	if call.name.trim().is_empty() {
		return false;
	}
	if let Some(object_args) = &call.object_args {
		return object_args.is_object();
	}
	!call.arguments.trim().is_empty() && serde_json::from_str::<Value>(&call.arguments).is_ok()
}

/// Deep-merge one object-form argument fragment into the accumulated
/// value: nested objects merge by key, later keys win (OMP
/// `openai-completions.ts:389+`).
fn merge_argument_objects(accumulated: &mut Value, fragment: Value) {
	match (accumulated, fragment) {
		(Value::Object(target), Value::Object(source)) => {
			for (key, value) in source {
				match target.get_mut(&key) {
					Some(existing) => merge_argument_objects(existing, value),
					None => {
						target.insert(key, value);
					},
				}
			}
		},
		(target, source) => {
			*target = source;
		},
	}
}

/// Decide whether an incoming id delta belongs to an existing accumulator.
/// Repeated ids always match. A finished call with a different id starts a new
/// call even when the provider reused the same index (including prefix ids
/// such as `call-1` / `call-10`). An unfinished call with an explicit index may
/// still be receiving a fragmented id and accepts any non-empty id delta.
fn slot_accepts_id(call: &ToolCallAccumulator, incoming: Option<&str>, indexed: bool) -> bool {
	let Some(incoming) = incoming.filter(|id| !id.is_empty()) else {
		return true;
	};
	if call.id.is_empty() || call.id == incoming {
		return true;
	}
	if complete_tool_call(call) {
		return false;
	}
	indexed || id_compatible(&call.id, Some(incoming))
}

/// Merge a repeated or fragmented id/name delta. Providers commonly repeat the
/// full id/name in every delta (which must deduplicate, never become
/// `readread`), send a cumulative prefix (`re` -> `read`), or split a value
/// across deltas (`re` + `ad`).
fn merge_identity(current: &mut String, incoming: Option<&str>) {
	let Some(incoming) = incoming.filter(|value| !value.is_empty()) else {
		return;
	};
	if current.is_empty() {
		current.push_str(incoming);
		return;
	}
	if current == incoming {
		return;
	}
	if incoming.starts_with(current.as_str()) {
		*current = incoming.to_string();
		return;
	}
	if current.starts_with(incoming) {
		return;
	}
	current.push_str(incoming);
}

fn safe_reason_detail(reason: &str) -> String {
	let chars = reason.chars().count();
	if chars <= 200 {
		reason.to_string()
	} else {
		format!("<omitted: {chars} chars>")
	}
}

/// Per-field usage merge across frames of one response: a `Some`
/// counter overwrites, a `None` keeps the earlier value. Hosts that
/// split usage across frames (Anthropic-style `message_start` carries
/// input/cache, `message_delta` only the growing output) would lose
/// every earlier counter under a whole-snapshot replace.
fn merge_usage(slot: &mut Option<ModelUsage>, incoming: ModelUsage) {
	match slot {
		None => *slot = Some(incoming),
		Some(slot) => {
			if incoming.input_tokens.is_some() {
				slot.input_tokens = incoming.input_tokens;
			}
			if incoming.output_tokens.is_some() {
				slot.output_tokens = incoming.output_tokens;
			}
			if incoming.cache_read_tokens.is_some() {
				slot.cache_read_tokens = incoming.cache_read_tokens;
			}
			if incoming.reasoning_tokens.is_some() {
				slot.reasoning_tokens = incoming.reasoning_tokens;
			}
			if incoming.ttft_ms.is_some() {
				slot.ttft_ms = incoming.ttft_ms;
			}
			if incoming.duration_ms.is_some() {
				slot.duration_ms = incoming.duration_ms;
			}
			if incoming.generation_ms.is_some() {
				slot.generation_ms = incoming.generation_ms;
			}
			if incoming.cost.is_some() {
				slot.cost = incoming.cost;
			}
			if incoming.premium_requests.is_some() {
				slot.premium_requests = incoming.premium_requests;
			}
		},
	}
}

/// Accumulates router stream deltas into the final [`ModelResponse`].
///
/// Tool calls are joined by explicit `index` (or id/array position when the
/// provider omits `index`), repeated ids/names and split names are merged
/// deterministically, ids/names must be present, duplicate ids and
/// non-object/invalid argument JSON are rejected, and an empty final response
/// is a protocol error with finish-reason diagnostics.
#[derive(Debug, Default)]
pub(crate) struct StreamAccumulator {
	text:                 String,
	reasoning:            String,
	usage:                Option<ModelUsage>,
	native_generation_ms: Option<u64>,
	tool_calls:           Vec<ToolCallAccumulator>,
	last_slot:            Option<usize>,
	had_reasoning:        bool,
	had_refusal:          bool,
	finish_reason:        Option<String>,
	done_seen:            bool,
	accumulated:          usize,
}

impl StreamAccumulator {
	fn add_accumulated(&mut self, bytes: usize) -> Result<()> {
		self.accumulated = self.accumulated.saturating_add(bytes);
		if self.accumulated > MAX_SSE_ACCUMULATED_BYTES {
			return Err(ApiError::new(ErrorCode::Protocol, "router response is too large"));
		}
		Ok(())
	}

	fn new_slot(&mut self, stream_index: Option<usize>, fallback_index: Option<usize>) -> usize {
		let slot = self.tool_calls.len();
		self.tool_calls.push(ToolCallAccumulator {
			stream_index,
			fallback_index,
			..ToolCallAccumulator::default()
		});
		slot
	}

	fn resolve_tool_slot(&mut self, delta: &ToolCallDelta) -> usize {
		let incoming_id = delta.id.as_deref().filter(|id| !id.is_empty());

		if let Some(index) = delta.index {
			let mut matched = None;
			for (slot, call) in self.tool_calls.iter().enumerate().rev() {
				if call.stream_index == Some(index) && slot_accepts_id(call, incoming_id, true) {
					matched = Some((slot, false));
					break;
				}
			}
			if matched.is_none() {
				for (slot, call) in self.tool_calls.iter().enumerate().rev() {
					if call.stream_index.is_none()
						&& call.fallback_index == Some(index)
						&& slot_accepts_id(call, incoming_id, true)
					{
						matched = Some((slot, true));
						break;
					}
				}
			}
			if let Some((slot, bind_index)) = matched {
				if bind_index {
					let call = &mut self.tool_calls[slot];
					call.stream_index = Some(index);
					call.fallback_index = None;
				}
				return slot;
			}
			return self.new_slot(Some(index), None);
		}

		if let Some(id) = incoming_id {
			if let Some(slot) = self.tool_calls.iter().rposition(|call| call.id == id) {
				return slot;
			}
			if let Some(slot) = self
				.tool_calls
				.iter()
				.rposition(|call| !call.id.is_empty() && slot_accepts_id(call, Some(id), false))
			{
				return slot;
			}
		}

		if let Some(fallback) = delta.fallback_index {
			let mut matched = None;
			for (slot, call) in self.tool_calls.iter().enumerate().rev() {
				if call.stream_index.is_none()
					&& call.fallback_index == Some(fallback)
					&& slot_accepts_id(call, incoming_id, true)
				{
					matched = Some(slot);
					break;
				}
			}
			if matched.is_none() {
				for (slot, call) in self.tool_calls.iter().enumerate().rev() {
					if call.fallback_index.is_none()
						&& call.stream_index == Some(fallback)
						&& slot_accepts_id(call, incoming_id, true)
					{
						matched = Some(slot);
						break;
					}
				}
			}
			if let Some(slot) = matched {
				return slot;
			}
			return self.new_slot(None, Some(fallback));
		}

		if incoming_id.is_some()
			&& let Some(slot) = self.last_slot
			&& self.tool_calls[slot].id.is_empty()
		{
			return slot;
		}

		if incoming_id.is_none()
			&& let Some(slot) = self.last_slot
		{
			let (name_conflict, current_args_complete) = {
				let call = &self.tool_calls[slot];
				let name_conflict = match (call.name.as_str(), delta.name.as_deref()) {
					(current, Some(incoming)) if !current.is_empty() && !incoming.is_empty() => {
						let incoming = incoming.trim();
						current != incoming
							&& !incoming.starts_with(current)
							&& !current.starts_with(incoming)
					},
					_ => false,
				};
				let current_args_complete = complete_tool_call(call);
				(name_conflict, current_args_complete)
			};
			if name_conflict
				&& current_args_complete
				&& (delta.arguments_delta.is_some() || delta.arguments_object.is_some())
			{
				return self.new_slot(None, None);
			}
			return slot;
		}
		self.new_slot(None, None)
	}

	/// Apply one tool-call delta; returns the slot and the bytes to
	/// charge against the accumulated cap (identity growth since the
	/// last charge for this slot — repeated id/name deltas charge
	/// nothing further — plus this fragment).
	fn push_tool_delta(&mut self, delta: ToolCallDelta) -> Result<(usize, usize)> {
		let slot = self.resolve_tool_slot(&delta);
		let mut charged = 0usize;
		{
			let entry = &mut self.tool_calls[slot];
			if delta.arguments_object.is_some() && entry.has_string_args {
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"tool call arguments mix string and object fragments",
				));
			}
			if delta
				.arguments_delta
				.as_deref()
				.is_some_and(|text| !text.is_empty())
				&& entry.object_args.is_some()
			{
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"tool call arguments mix string and object fragments",
				));
			}
			merge_identity(&mut entry.id, delta.id.as_deref());
			merge_identity(&mut entry.name, delta.name.as_deref());
			if let Some(signature) = delta.thought_signature.as_deref().filter(|s| !s.is_empty()) {
				entry.thought_signature = Some(signature.to_string());
			}
			charged += entry.id.len().saturating_sub(entry.charged_id);
			entry.charged_id = entry.id.len();
			charged += entry.name.len().saturating_sub(entry.charged_name);
			entry.charged_name = entry.name.len();
			if let Some(arguments) = delta
				.arguments_delta
				.as_ref()
				.filter(|text| !text.is_empty())
			{
				entry.has_string_args = true;
				entry.arguments.push_str(arguments);
				charged += arguments.len();
			}
			if let Some(fragment) = delta.arguments_object {
				charged += json_serialized_len(&fragment);
				match &mut entry.object_args {
					Some(accumulated) => merge_argument_objects(accumulated, fragment),
					None => entry.object_args = Some(fragment),
				}
			}
		}
		self.last_slot = Some(slot);
		Ok((slot, charged))
	}

	/// Whether any chunk carried a `finish_reason` (drives the router's
	/// post-finish grace window in `consume_stream_chunks`).
	pub(crate) fn finish_reason_seen(&self) -> bool {
		self.finish_reason.is_some()
	}

	pub(crate) fn usage_snapshot(&self) -> Option<ModelUsage> {
		let mut usage = self.usage.clone();
		if let Some(generation_ms) = self.native_generation_ms {
			usage.get_or_insert_with(ModelUsage::default).generation_ms = Some(generation_ms);
		}
		usage
	}

	/// Fold one parsed chunk into the accumulated response.
	///
	/// Content, reasoning, usage and tool deltas of the chunk are
	/// applied first — including live delta emission — and only then is
	/// a deferred error raised (embedded provider error, or an
	/// error-valued `finish_reason`): the final delta of an error frame
	/// must not be dropped (OMP `openai-completions.ts:1159+` processes
	/// the delta before throwing at `:1395+`). `finish_reason="error"`
	/// (and the capacity wording `insufficient_system_resource`) maps to
	/// retryable `Unavailable`; other error reasons stay `Protocol`.
	pub(crate) fn push(&mut self, chunk: StreamChunk, on_delta: &DeltaCallback) -> Result<()> {
		let StreamChunk {
			content,
			reasoning,
			refusal,
			tool_call_deltas,
			usage,
			native_generation_ms,
			is_done,
			stop_reason,
			finish_reason,
			error_message,
			embedded_error,
		} = chunk;
		if let Some(reason) = finish_reason {
			self.finish_reason = Some(reason);
		}
		if is_done {
			self.done_seen = true;
		}
		let finish_is_unavailable = self.finish_reason.as_deref().is_some_and(|reason| {
			reason.eq_ignore_ascii_case("error")
				|| reason.eq_ignore_ascii_case("insufficient_system_resource")
		});
		let mut deferred_error = embedded_error;
		if deferred_error.is_none()
			&& let Some(message) = error_message
		{
			let code = if finish_is_unavailable {
				ErrorCode::Unavailable
			} else {
				ErrorCode::Protocol
			};
			let mut error = ApiError::new(code, message);
			error.details = Some(json!({
				"finish_reason": self.finish_reason.as_deref().map(safe_reason_detail),
			}));
			deferred_error = Some(error);
		}
		if deferred_error.is_none() && stop_reason == Some(StopReason::Error) {
			let code = if finish_is_unavailable {
				ErrorCode::Unavailable
			} else {
				ErrorCode::Protocol
			};
			let mut error = ApiError::new(code, "router stream reported an error finish_reason");
			error.details = Some(json!({
				"finish_reason": self.finish_reason.as_deref().map(safe_reason_detail),
			}));
			deferred_error = Some(error);
		}
		if let Some(usage) = usage
			&& has_usage(&usage)
		{
			merge_usage(&mut self.usage, usage);
		}
		if native_generation_ms.is_some() {
			self.native_generation_ms = native_generation_ms;
		}
		if let Some(reasoning) = reasoning
			&& !reasoning.is_empty()
		{
			// Cumulative hosts resend the growing reasoning text each
			// chunk: when the incoming text has everything accumulated
			// so far as a prefix it replaces the accumulation (only the
			// new suffix is emitted/charged); otherwise it is a plain
			// delta and appends (OMP `openai-completions.ts:980-1002`
			// `appendThinkingDelta` cumulative handling).
			let suffix: String =
				if !self.reasoning.is_empty() && reasoning.starts_with(self.reasoning.as_str()) {
					let suffix = reasoning[self.reasoning.len()..].to_string();
					self.reasoning = reasoning;
					suffix
				} else {
					self.reasoning.push_str(&reasoning);
					reasoning
				};
			if !suffix.is_empty() {
				self.add_accumulated(suffix.len())?;
				self.had_reasoning = true;
				on_delta(ModelDelta::Reasoning(suffix));
			}
		}
		if let Some(refusal) = refusal
			&& !refusal.is_empty()
		{
			self.add_accumulated(refusal.len())?;
			self.had_refusal = true;
		}
		if let Some(content) = content
			&& !content.is_empty()
		{
			self.add_accumulated(content.len())?;
			self.text.push_str(&content);
			on_delta(ModelDelta::Text(content));
		}
		for delta in tool_call_deltas {
			// Capture the raw fragment before the merge consumes the
			// delta, then surface the *resolved* slot identity so
			// consumers can key the ephemeral preview without
			// re-implementing slot resolution. Object-form fragments
			// emit no per-chunk preview text (concatenating their JSON
			// would be invalid); `finish()` serializes the merged
			// object once (OMP `openai-completions.ts:858-876`).
			let arguments_delta = delta.arguments_delta.clone().unwrap_or_default();
			let has_object_fragment = delta.arguments_object.is_some();
			let (slot, charged) = self.push_tool_delta(delta)?;
			self.add_accumulated(charged)?;
			let (id, name) = {
				let entry = &self.tool_calls[slot];
				(
					(!entry.id.is_empty()).then(|| entry.id.clone()),
					(!entry.name.is_empty()).then(|| entry.name.clone()),
				)
			};
			if (!arguments_delta.is_empty() && !has_object_fragment) || id.is_some() {
				on_delta(ModelDelta::ToolArguments { slot, id, name, arguments_delta });
			}
		}
		match deferred_error {
			Some(error) => {
				let usage = self.usage_snapshot();
				Err(attach_usage_to_error(error, usage.as_ref()))
			},
			None => Ok(()),
		}
	}

	/// Validate accumulated calls and produce the final response.
	pub(crate) fn finish(self) -> Result<ModelResponse> {
		let mut usage = self.usage;
		if let Some(generation_ms) = self.native_generation_ms {
			usage.get_or_insert_with(ModelUsage::default).generation_ms = Some(generation_ms);
		}
		let mut calls = Vec::with_capacity(self.tool_calls.len());
		let mut seen = HashSet::new();
		let truncated = self.finish_reason.as_deref().is_some_and(|reason| {
			reason.eq_ignore_ascii_case("length") || reason.eq_ignore_ascii_case("max_tokens")
		});
		for (ordinal, mut accumulator) in self.tool_calls.into_iter().enumerate() {
			if accumulator.id.trim().is_empty() || accumulator.name.trim().is_empty() {
				return Err(ApiError::new(
					ErrorCode::Protocol,
					"router returned a tool call without id or name",
				));
			}
			if !seen.insert(accumulator.id.clone()) {
				return Err(ApiError::new(ErrorCode::Protocol, "duplicate tool call id"));
			}
			// Object fragments were deep-merged as fragments arrived;
			// the merged value is authoritative here (serialized once,
			// never re-parsed from a concatenation).
			let mut arguments: Value = if let Some(object_args) = accumulator.object_args.take() {
				object_args
			} else if accumulator.arguments.trim().is_empty() {
				Value::Object(serde_json::Map::new())
			} else {
				match serde_json::from_str(&accumulator.arguments) {
					Ok(parsed) => parsed,
					Err(_) if truncated => Value::Object(serde_json::Map::new()),
					Err(_) => {
						return Err(ApiError::new(
							ErrorCode::Protocol,
							"invalid tool call arguments JSON",
						));
					},
				}
			};
			if !arguments.is_object() {
				if truncated {
					arguments = Value::Object(serde_json::Map::new());
				} else {
					return Err(ApiError::new(
						ErrorCode::Protocol,
						"tool call arguments must be an object",
					));
				}
			}
			// Providers may interleave indexed tool-call deltas in any arrival
			// order; emit explicit/fallback indexes in index order and keep
			// index-less calls in stable arrival order after them.
			let order = match accumulator.stream_index.or(accumulator.fallback_index) {
				Some(index) => (0usize, index, ordinal),
				None => (1usize, ordinal, ordinal),
			};
			accumulator.arguments.clear();
			calls.push((order, ToolCall {
				id: accumulator.id,
				name: accumulator.name,
				arguments,
				thought_signature: accumulator.thought_signature,
			}));
		}
		calls.sort_by_key(|(order, _)| *order);
		let tool_calls = calls.into_iter().map(|(_, call)| call).collect::<Vec<_>>();
		if self.text.trim().is_empty() && tool_calls.is_empty() {
			// `[DONE]` without any `finish_reason` finalizes as a stop
			// (OMP `openai-completions.ts:1355-1368` maps a null reason
			// to stop): an empty/reasoning-only body then flows to the
			// engine's empty-stop handling instead of dying here as a
			// non-retryable Protocol error.
			if is_benign_empty_stop(self.done_seen, self.finish_reason.as_deref()) && !self.had_refusal
			{
				return Ok(ModelResponse {
					text: self.text,
					tool_calls,
					reasoning: self.reasoning,
					usage,
					finish_reason: self.finish_reason.clone(),
				});
			}
			let finish_reason = self.finish_reason.clone();
			let suffix = finish_reason.as_deref().map_or_else(
				|| " (finish_reason absent)".to_string(),
				|reason| format!(" (finish_reason={reason})"),
			);
			let limit_stop = finish_reason.as_deref().is_some_and(|reason| {
				reason.eq_ignore_ascii_case("length") || reason.eq_ignore_ascii_case("max_tokens")
			});
			let message = if self.had_reasoning {
				format!("router returned reasoning without visible text or tool calls{suffix}")
			} else if self.had_refusal {
				format!("provider refused to complete the response{suffix}")
			} else if limit_stop {
				format!(
					"router returned an empty response{suffix}: output token limit reached before \
					 content"
				)
			} else {
				format!("router returned an empty response{suffix}")
			};
			let details = json!({
				"finish_reason": finish_reason.as_deref().map(safe_reason_detail),
				"has_reasoning": self.had_reasoning,
				"has_refusal": self.had_refusal,
				"text_chars": self.text.chars().count(),
				"tool_calls": 0,
			});
			return Err(ApiError {
				code: ErrorCode::Protocol,
				message,
				details: Some(details),
				retry_after_ms: None,
			});
		}
		Ok(ModelResponse {
			text: self.text,
			tool_calls,
			reasoning: self.reasoning,
			usage,
			finish_reason: self.finish_reason.clone(),
		})
	}
}
